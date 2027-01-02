//! Neo Yard — pure-Rust NSH desktop workbench with a thin `App.tsx` shell for
//! verified `.nshpkg` extensions.

pub mod native;
pub mod state;
pub mod ui;
pub mod views;

use nsh_core::desktop::WindowMode;
use nsh_core::prelude::*;
use yard_backend::symbols::JumpRole;

use crate::state::resize::{DEFAULT_RIGHT_DOCK_W, DEFAULT_SIDEBAR_W, ResizeKind, ResizeTarget};
use crate::state::store::AppState;
use crate::state::types::{OverlayKind, PhaseMode, SidebarView};
use crate::ui::glass::ground_bg;
use crate::ui::splitter::splitter;
use crate::ui::tokens::{GAP, INSET};
use crate::views::{content::content_area, overlays::overlays, sidebar::right_agents_dock, sidebar::sidebar, status_bar::status_bar};

/// Best-effort cleanup of background child processes/connections when the app
/// exits (pooled remote `yard-agent` SSH pipes and the local `hc connect` hub).
pub fn shutdown_background_services() {
    crate::native::remote::disconnect_all_remotes();
    crate::native::store::hc_hub().shutdown();
}

#[native_module("neo-yard")]
fn neo_yard_native(registry: &mut Registry) {
    registry
        .register::<App>()
        .module::<crate::native::ext_bridge::YardHost>();
}

fn bind_shortcuts(state: AppState) {
    let mod_key = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    fn bind_key(combo: &str, f: impl Fn() + 'static) {
        let mut opts = KeyOptions::default();
        opts.when = nsh_core::keymap::When::Always;
        opts.over_focused = nsh_core::keymap::OverFocused::Always;
        on_key_with(combo, opts, move |_| f());
    }

    bind_key(&format!("{mod_key}+b"), move || {
        state.sidebar_open.update(|b| *b = !*b);
    });
    bind_key(&format!("{mod_key}+shift+p"), move || {
        state.overlay.set(OverlayKind::Palette);
    });
    bind_key(&format!("{mod_key}+k"), move || {
        state.overlay.set(OverlayKind::Palette);
    });
    bind_key(&format!("{mod_key}+p"), move || {
        state.overlay.set(OverlayKind::QuickOpen);
    });
    bind_key(&format!("{mod_key}+,"), move || {
        state.overlay.set(OverlayKind::Settings);
    });
    bind_key(&format!("{mod_key}+s"), move || {
        state.save_tab();
    });
    bind_key(&format!("{mod_key}+shift+m"), move || {
        state.toggle_md_mode();
    });
    bind_key(&format!("{mod_key}+shift+t"), move || {
        state.reopen_closed_tab();
    });
    bind_key(&format!("{mod_key}+f12"), move || {
        state.jump_to_symbol_at_cursor(JumpRole::Impl);
    });
    bind_key(&format!("{mod_key}+shift+."), move || {
        state.overlay.set(OverlayKind::Symbols);
    });
    bind_key("alt+left", move || state.nav_back());
    bind_key("alt+right", move || state.nav_forward());
    bind_key(&format!("{mod_key}+f"), move || {
        state.find_open.update(|b| *b = !*b);
    });
    bind_key(&format!("{mod_key}+shift+o"), move || {
        state.sidebar_open.set(true);
        state.sidebar_view.set(SidebarView::Projects);
    });
    bind_key(&format!("{mod_key}+shift+e"), move || {
        if state.phase_mode.get_untracked() == PhaseMode::Phase2 {
            state.sidebar_open.set(true);
            state.sidebar_view.set(SidebarView::Files);
        }
    });
    bind_key(&format!("{mod_key}+1"), move || {
        if let Some(p) = state.projects.get_untracked().first() {
            state.select_project(&p.id);
        }
    });
    bind_key(&format!("{mod_key}+2"), move || {
        if let Some(p) = state.projects.get_untracked().get(1) {
            state.select_project(&p.id);
        }
    });
    bind_key(&format!("{mod_key}+3"), move || {
        if let Some(p) = state.projects.get_untracked().get(2) {
            state.select_project(&p.id);
        }
    });
    bind_key("ctrl+tab", move || state.cycle_active_pane_tab());
    bind_key("ctrl+shift+tab", move || state.cycle_active_pane_tab_by(-1));
    bind_key(&format!("{mod_key}+shift+w"), move || {
        let gid = state.active_group_id.get_untracked();
        if let Some(g) = state
            .groups
            .get_untracked()
            .into_iter()
            .find(|g| g.id == gid)
            && !g.active_tab_id.is_empty()
        {
            if !state
                .tab_by_id(&g.active_tab_id)
                .is_some_and(|t| t.pinned)
            {
                state.close_tab_guarded(&gid, &g.active_tab_id, true);
            }
        }
    });
    let mut esc_opts = KeyOptions::default();
    esc_opts.when = nsh_core::keymap::When::Always;
    esc_opts.over_focused = nsh_core::keymap::OverFocused::Always;
    // `OverFocused::Always` puts this binding above the focused terminal's
    // Escape binding, so it is always matched first. It must stay *consumed*
    // (no `pass_through`): handing the key back to the platform lets a focused
    // hidden IME input treat Escape as "leave the field", blurring the terminal
    // instead of delivering ESC to the program. When nothing app-level was
    // dismissed we call `pass_on()` below, which runs the bindings underneath
    // (the focused terminal's Escape) so agents (pi/Claude Code/etc.) receive
    // their cancel/interrupt key while the input keeps focus.
    let esc_slot: std::rc::Rc<std::cell::RefCell<Option<nsh_core::element::KeyBindingHandle>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let esc_slot_in_handler = std::rc::Rc::clone(&esc_slot);
    let esc_handle = nsh_core::element::on_key_with_handle("escape", esc_opts, move |_| {
        let mut dismissed = true;
        if state.overlay.get_untracked() != OverlayKind::None {
            state.overlay.set(OverlayKind::None);
        } else if state.hc_host_confirm_remove.get_untracked().is_some() {
            state.hc_host_confirm_remove.set(None);
        } else if state.tab_editing_id.get_untracked().is_some() {
            state.tab_editing_id.set(None);
        } else if crate::views::content::cancel_tab_drag(state) {
            // Pending or active tab drag cancelled.
        } else if crate::state::file_drag::cancel_file_drag() {
            // Pending or active sidebar file drag cancelled.
        } else if state.tree_create.get_untracked().is_some() {
            state.tree_create.set(None);
        } else if state.tree_rename.get_untracked().is_some() {
            state.tree_rename.set(None);
        } else if state.tree_confirm_delete.get_untracked().is_some() {
            state.tree_confirm_delete.set(None);
        } else if state.git_confirm_discard.get_untracked().is_some() {
            state.git_confirm_discard.set(None);
        } else if state.find_open.get_untracked() {
            state.find_open.set(false);
        } else {
            dismissed = false;
        }
        if !dismissed {
            if let Some(handle) = esc_slot_in_handler.borrow().as_ref() {
                handle.pass_on();
            }
        }
    });
    *esc_slot.borrow_mut() = Some(esc_handle);
}

/// Renders the Neo Yard workbench content; the outer window chrome and the
/// extension pane slot live in `App.tsx`.
#[component]
pub fn App() -> impl IntoElement {
    // Must run before any child process is spawned (`herdr-core`, terminals, probes):
    // a long-running `explorer.exe` hands us a stale `PATH` that hides newly installed CLIs.
    crate::native::env_refresh::refresh_path_from_registry();
    // Stage the bundled companion agent into the canonical path the mobile
    // app probes (`%LOCALAPPDATA%\neo-yard\yard-agent.exe` / POSIX path), so
    // installing or updating Yard keeps phone connections ready.
    let _ = crate::native::deploy::ensure_local_yard_agent();
    let state = AppState::new();
    crate::state::file_drag::init_file_drag();
    crate::native::ext_bridge::install_state(state);
    let win = nsh_core::element::desktop::current_window();
    win.on_focus_change(move |focused| state.window_focused.set(focused));
    win.on_mode_change(move |mode, minimized| {
        state.window_maximized.set(mode == WindowMode::Maximized);
        state.window_minimized.set(minimized);
    });

    // Keep native window chrome (DWM Mica Alt dark/light) and nsh/base Editor/DiffView
    // synchronized with Neo Yard's persisted theme preference and built-in color theme pair.
    effect(move || {
        let a = match state.theme_pref.get() {
            crate::state::types::ThemePref::Dark => Appearance::Dark,
            crate::state::types::ThemePref::Light => Appearance::Light,
            crate::state::types::ThemePref::Auto => Appearance::System,
        };
        set_color_scheme(a);
    });
    effect(move || {
        let dark_id = state.dark_theme.get();
        let light_id = state.light_theme.get();
        crate::ui::themes::apply_theme_pair(&dark_id, &light_id);
    });

    bind_shortcuts(state);
    state.start_persistence();
    state.start_file_sync_watcher();
    state.start_ports_monitor();
    state.start_terminal_sync();
    state.start_shared_active_sync();

    let sb_slot_ref = element_ref();
            let sb_initial_open = state.sidebar_open.get_untracked();
            let sb_slot_open = signal(sb_initial_open);
            let sb_mounted = signal(sb_initial_open);
            let sb_progress = animated_value(if sb_initial_open { 1.0 } else { 0.0 });
            let sb_prev_open = std::rc::Rc::new(std::cell::Cell::new(sb_initial_open));
            let sb_anim_gen = std::rc::Rc::new(std::cell::Cell::new(0u64));
            {
                let sb_progress = sb_progress.clone();
                let sb_prev_open = sb_prev_open.clone();
                let sb_anim_gen = sb_anim_gen.clone();
                effect(move || {
                    let open = state.sidebar_open.get();
                    if open == sb_prev_open.get() {
                        return;
                    }
                    sb_prev_open.set(open);
                    let g = sb_anim_gen.get().wrapping_add(1);
                    sb_anim_gen.set(g);
                    let mode = state.motion_mode.get_untracked();
                    let anim = crate::ui::tokens::motion_enabled(mode);
                    let fade_spring = crate::ui::tokens::spring_for(
                        mode,
                        if open { "liquid" } else { "snappy" },
                    );
                    let hp = sb_progress.clone();
                    let gen_ref = sb_anim_gen.clone();
                    spawn(async move {
                        if gen_ref.get() != g {
                            return;
                        }
                        if !anim {
                            if !open {
                                state.file_hover.set(None);
                            }
                            sb_mounted.set(open);
                            sb_slot_open.set(open);
                            hp.set(if open { 1.0 } else { 0.0 });
                            return;
                        }
                        if open {
                            if !sb_mounted.get_untracked() {
                                hp.set(0.0);
                                sb_mounted.set(true);
                                // Wait one frame so the freshly mounted sidebar lays out at full
                                // width inside the 0px clip slot before animating the slot open.
                                next_frame().await;
                                if gen_ref.get() != g {
                                    return;
                                }
                            }
                            crate::ui::tokens::animate_panel_scoped(&sb_slot_ref, mode);
                            sb_slot_open.set(true);
                            hp.spring(1.0, fade_spring);
                        } else {
                            state.file_hover.set(None);
                            crate::ui::tokens::animate_panel_scoped(&sb_slot_ref, mode);
                            sb_slot_open.set(false);
                            let _ = hp.spring(0.0, fade_spring).await;
                            if gen_ref.get() == g {
                                sb_mounted.set(false);
                            }
                        }
                    });
                });
            }

            let rd_slot_ref = element_ref();
            let rd_initial_open = state.agents_dock_right.get_untracked();
            let rd_slot_open = signal(rd_initial_open);
            let rd_mounted = signal(rd_initial_open);
            let rd_progress = animated_value(if rd_initial_open { 1.0 } else { 0.0 });
            let rd_prev_open = std::rc::Rc::new(std::cell::Cell::new(rd_initial_open));
            let rd_anim_gen = std::rc::Rc::new(std::cell::Cell::new(0u64));
            {
                let rd_progress = rd_progress.clone();
                let rd_prev_open = rd_prev_open.clone();
                let rd_anim_gen = rd_anim_gen.clone();
                effect(move || {
                    let open = state.agents_dock_right.get();
                    if open == rd_prev_open.get() {
                        return;
                    }
                    rd_prev_open.set(open);
                    let g = rd_anim_gen.get().wrapping_add(1);
                    rd_anim_gen.set(g);
                    let mode = state.motion_mode.get_untracked();
                    let anim = crate::ui::tokens::motion_enabled(mode);
                    let fade_spring = crate::ui::tokens::spring_for(
                        mode,
                        if open { "liquid" } else { "snappy" },
                    );
                    let hp = rd_progress.clone();
                    let gen_ref = rd_anim_gen.clone();
                    spawn(async move {
                        if gen_ref.get() != g {
                            return;
                        }
                        if !anim {
                            rd_mounted.set(open);
                            rd_slot_open.set(open);
                            hp.set(if open { 1.0 } else { 0.0 });
                            return;
                        }
                        if open {
                            if !rd_mounted.get_untracked() {
                                hp.set(0.0);
                                rd_mounted.set(true);
                                next_frame().await;
                                if gen_ref.get() != g {
                                    return;
                                }
                            }
                            crate::ui::tokens::animate_panel_scoped(&rd_slot_ref, mode);
                            rd_slot_open.set(true);
                            hp.spring(1.0, fade_spring);
                        } else {
                            crate::ui::tokens::animate_panel_scoped(&rd_slot_ref, mode);
                            rd_slot_open.set(false);
                            let _ = hp.spring(0.0, fade_spring).await;
                            if gen_ref.get() == g {
                                rd_mounted.set(false);
                            }
                        }
                    });
                });
            }

            view()
                .flex_1()
                .flex_col()
                .relative()
                .font_family(move || state.ui_font_stack())
                .text_size(move || px(state.ui_text_px()))
                .bg(move || {
                    ground_bg(
                        state.appearance.get(),
                        state.glass_on.get(),
                        state.window_focused.get(),
                    )
                })
                .on_mouse_move(move |e: &MouseEvent| {
                    state
                        .resize
                        .handle_move(e.page_position.x.0, e.page_position.y.0);
                    crate::views::minimap::handle_global_mouse_move(e.page_position.y.0);
                    crate::native::terminal::handle_global_mouse_move(
                        e.page_position.y.0,
                        e.pressed_button.is_some(),
                    );
                    crate::views::image_viewer::handle_global_image_mouse_move(
                        e.page_position.x.0,
                        e.page_position.y.0,
                    );
                    crate::views::content::handle_tab_drag_move(
                        state,
                        e.page_position.x.0,
                        e.page_position.y.0,
                    );
                    crate::state::file_drag::handle_file_drag_move(
                        state,
                        e.page_position.x.0,
                        e.page_position.y.0,
                    );
                })
                .on_mouse_up(move |_: &MouseEvent| {
                    state.resize.end();
                    crate::views::minimap::handle_global_mouse_up();
                    crate::views::image_viewer::handle_global_image_mouse_up();
                    crate::native::terminal::handle_global_mouse_up();
                    crate::views::content::handle_tab_drag_up(state);
                    crate::state::file_drag::handle_file_drag_up(state);
                })
                .child(
                    view()
                        .flex_1()
                        .flex_row()
                        .min_h(px(0.0))
                        .min_w(px(0.0))
                        .pl(px(INSET))
                        .pr(px(INSET))
                        .pb(px(0.0))
                        .child(
                            view()
                                .element_ref(&sb_slot_ref)
                                .h_full()
                                .flex_row()
                                .justify_end()
                                .flex_shrink_0()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .pointer_events(move || {
                                    if state.sidebar_open.get() {
                                        PointerEvents::Auto
                                    } else {
                                        PointerEvents::None
                                    }
                                })
                                .w(move || {
                                    if sb_slot_open.get() {
                                        px(state.resize.sidebar_width.get() + GAP)
                                    } else {
                                        px(0.0)
                                    }
                                })
                                .child(dynamic(move || {
                                    if !sb_mounted.get() {
                                        return view().into_element();
                                    }
                                    view()
                                        .flex_row()
                                        .h_full()
                                        .flex_shrink_0()
                                        .w(move || px(state.resize.sidebar_width.get() + GAP))
                                        .bind_opacity(&sb_progress)
                                        .child(sidebar(state))
                                        .child(splitter(
                                            true,
                                            GAP,
                                            ResizeKind::Sidebar,
                                            state.resize,
                                            state.appearance,
                                            state.motion_mode,
                                            move |x, _| {
                                                state.file_hover.set(None);
                                                state.resize.start(ResizeTarget {
                                                    kind: ResizeKind::Sidebar,
                                                    start_pos: x,
                                                    start_val: state
                                                        .resize
                                                        .sidebar_width
                                                        .get_untracked(),
                                                    container_size: 0.0,
                                                });
                                            },
                                            move || {
                                                state.resize.sidebar_width.set(DEFAULT_SIDEBAR_W)
                                            },
                                        ))
                                        .into_element()
                                })),
                        )
                        .child(content_area(state))
                        .child(
                            view()
                                .element_ref(&rd_slot_ref)
                                .h_full()
                                .flex_row()
                                .justify_start()
                                .flex_shrink_0()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .pointer_events(move || {
                                    if state.agents_dock_right.get() {
                                        PointerEvents::Auto
                                    } else {
                                        PointerEvents::None
                                    }
                                })
                                .w(move || {
                                    if rd_slot_open.get() {
                                        px(state.resize.right_dock_width.get() + GAP)
                                    } else {
                                        px(0.0)
                                    }
                                })
                                .child(dynamic(move || {
                                    if !rd_mounted.get() {
                                        return view().into_element();
                                    }
                                    view()
                                        .flex_row()
                                        .h_full()
                                        .flex_shrink_0()
                                        .w(move || px(state.resize.right_dock_width.get() + GAP))
                                        .bind_opacity(&rd_progress)
                                        .child(splitter(
                                            true,
                                            GAP,
                                            ResizeKind::RightDock,
                                            state.resize,
                                            state.appearance,
                                            state.motion_mode,
                                            move |x, _| {
                                                state.resize.start(ResizeTarget {
                                                    kind: ResizeKind::RightDock,
                                                    start_pos: x,
                                                    start_val: state
                                                        .resize
                                                        .right_dock_width
                                                        .get_untracked(),
                                                    container_size: 0.0,
                                                });
                                            },
                                            move || {
                                                state
                                                    .resize
                                                    .right_dock_width
                                                    .set(DEFAULT_RIGHT_DOCK_W)
                                            },
                                        ))
                                        .child(right_agents_dock(state))
                                        .into_element()
                                })),
                        )
                )
                .child(status_bar(state))
                .child(overlays(state))
}
