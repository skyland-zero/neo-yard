//! Main workspace panes: floating 36px cross-project capsule tabs, split H/V,
//! `YardTerminal` live terminal pane (with optional diagnostics bar + `Ctrl+F` search highlights),
//! `nsh_base::editor` pane (find, go-to-line, reload, definition/implementation jump),
//! and `nsh_base::diff_view` pane (split/unified toggle + stats).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use nsh_base::{
    DiffIndicators, DiffInline, DiffLayout, DiffStats, EditorCommand, EditorSearch,
    EditorSearchResult, EditorSelection, diff_view, editor,
    editor::{EditorDefinitionRequest, EditorFoldRange},
};
use nsh_base::input;
use nsh_core::prelude::*;
use serde_json::Value as JsonValue;
use yard_backend::symbols::{JumpRole, slice_symbol_from_range};

use crate::native::store::hc_hub;
use crate::native::terminal::yard_terminal;
use crate::state::file_types::{FileViewMode, is_html_path, is_tabular_path};
use crate::state::image::{ImageBgMode, ImageDiffMode, ImageMode, format_size_delta, is_svg_path};
use crate::state::markdown::{MarkdownMode, is_markdown_path};
use crate::state::resize::{DEFAULT_SPLIT_RATIO, ResizeKind, ResizeTarget};
use crate::state::store::AppState;
use crate::state::title::resolve_terminal_title;
use crate::state::types::{
    AgentStatus, AppearanceMode, FindState, SplitDir, TabDragState, TabItem, TabKind,
};
use crate::views::csv_viewer::{csv_mode_pill, csv_table_pane};
use crate::views::hex_viewer::hex_chunk_pane;
use crate::views::image_viewer::{
    image_diff_mode_controls, image_diff_pane_body, image_preview_pane, svg_mode_pill,
};
use crate::views::markdown_editor::{markdown_live_pane, markdown_reader_pane};
use crate::views::web_preview::{html_open_pill, pdf_preview_pane};
use crate::ui::glass::{
    card_surface_layer, card_surface_layer_curved, glass_hover_pill_bg, glass_hover_pill_shadow,
    hover_surface_bg, overlay_bg, overlay_shadow, pane_bg, pane_glass_edge, selected_pill_bg,
    selected_pill_shadow, sh, shadow_overlay,
};
use crate::ui::icons::{IconName, icon, icon_uri};
use crate::ui::programs::resolve_program;
use crate::ui::project_badge::project_badge;
use crate::ui::sliding_pill::SlidingPillTrack;
use crate::ui::splitter::splitter;
use crate::ui::status_dot::status_dot_active;
use crate::ui::themes::active_theme;
use crate::ui::glass_menu::{
    glass_context_menu, glass_dropdown_menu, glass_dropdown_menu_on_open, glass_menu_agent_item,
    glass_menu_item, glass_menu_item_checked, glass_menu_section_label, glass_menu_separator,
};
use crate::ui::tokens::{
    GAP, HOVER_MS, TOP_BAR_H, agent_color_name, animate_panel_scoped, black_a,
    color_alpha, motion_enabled, rgba_u8, scaled_ms, slate_a, spring_for, tok, tok_hex, white_a,
};
use crate::ui::tooltip::glass_tooltip;
use crate::ui::window_controls::window_controls;
use crate::views::editor_caret::EditorCaretController;
use crate::views::minimap::{EditorScrollState, MIN_EDITOR_WIDTH, editor_minimap};

const STRESS_CMD: &str = "Write-Host ([char]27 + \"[1;36m=== Neo Yard: libghostty-vt 1.1.0 + hc ===$([char]27)[0m\"); \
Write-Host \"┌────────────────────┬────────────────────┬──────────────┐\"; \
Write-Host \"│ 中文对齐测试 1234  │ Box Drawing ══╬══  │ PowerShell   │\"; \
Write-Host \"└────────────────────┴────────────────────┴──────────────┘\"; \
1..18 | ForEach-Object { $r = $_ * 13; $g = 220 - $_ * 9; $b = 120 + $_ * 7; \
Write-Host (\"$([char]27)[38;2;$r;$g;$b\" + \"m[frame {0:D2}]$([char]27)[0m 彩色流 / 脏行刷新 / 液态玻璃叠层测试 ████████\" -f $_) }\r";

fn terminal_theme(app: AppearanceMode, dark_id: &str, light_id: &str) -> JsonValue {
    active_theme(app, dark_id, light_id).terminal_json()
}

fn action_chip(
    state: AppState,
    label: impl IntoReactive<SharedString> + 'static,
    active: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let hovered = signal(false);
    view()
        .role(AccessibilityRole::Button)
        .h(px(20.0))
        .px(px(8.0))
        .rounded_full()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .border_1()
        .bg(move || {
            let app = state.appearance.get();
            let dark = app == AppearanceMode::Dark;
            if active() {
                color_alpha(tok(app, "primary"), if dark { 0.22 } else { 0.14 })
            } else if hovered.get() {
                hover_surface_bg(app, state.glass_on.get())
            } else if dark {
                white_a(0.05)
            } else {
                slate_a(0.04)
            }
        })
        .border_color(move || {
            let app = state.appearance.get();
            let dark = app == AppearanceMode::Dark;
            if active() {
                color_alpha(tok(app, "primary"), if dark { 0.45 } else { 0.35 })
            } else if dark {
                white_a(0.09)
            } else {
                slate_a(0.10)
            }
        })
        .transition()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .active(|s| s.scale(0.94))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .on_press(move || on_press())
        .child(
            text(label)
                .text_size(move || px(state.ui_caption_px()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if active() {
                        tok(state.appearance.get(), "primary")
                    } else {
                        tok(state.appearance.get(), "fg-secondary")
                    }
                })
                .pointer_events(PointerEvents::None),
        )
}

fn extension_pane(state: AppState, group_id: String, tab: TabItem) -> impl IntoElement {
    let slot_ref = element_ref();
    let layout_gen = signal(0u64);
    let rect = signal(None::<(f32, f32, f32, f32)>);
    let tab_cleanup = tab.id.clone();
    cleanup(move || {
        crate::native::ext_bridge::clear_slot_for_tab(&tab_cleanup);
    });
    {
        let r = slot_ref;
        effect(move || {
            let _ = layout_gen.get();
            spawn(async move {
                if let Some(m) = r.measure().await {
                    let w = m.frame.size.width.0;
                    let h = m.frame.size.height.0;
                    if w > 1.0 && h > 1.0 {
                        let next = (m.page.x.0, m.page.y.0, w, h);
                        if rect.get_untracked() != Some(next) {
                            rect.set(Some(next));
                        }
                    }
                }
            });
        });
    }
    {
        let tab = tab.clone();
        let gid = group_id.clone();
        effect(move || {
            let active_group = state.active_group_id.get() == gid;
            let active_tab = state
                .groups
                .get()
                .into_iter()
                .find(|g| g.id == gid)
                .is_some_and(|g| g.active_tab_id == tab.id);
            if !(active_group && active_tab) {
                return;
            }
            let r = rect.get();
            let occluded = state.overlay.get() != crate::state::types::OverlayKind::None
                || state.open_menus.get() > 0
                || state.tab_drag.get().is_some_and(|d| d.active)
                || state.find_open.get()
                || state.tab_editing_id.get().is_some()
                || crate::state::file_drag::drag_overlay().is_some();
            let info = r.map(|(x, y, width, height)| crate::native::ext_bridge::ExtSlotInfo {
                tab_id: tab.id.clone(),
                ext_id: tab.ext_id.clone().unwrap_or_default(),
                panel_id: tab.ext_panel_id.clone().unwrap_or_default(),
                project_id: tab.project_id.clone(),
                x,
                y,
                width,
                height,
                occluded,
            });
            spawn(async move {
                crate::native::ext_bridge::set_slot(info);
            });
        });
    }
    view()
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .element_ref(&slot_ref)
        .on_layout(move |_: &Bounds<Points>| {
            layout_gen.update(|n| *n = n.wrapping_add(1));
        })
}

fn live_terminal_pane(state: AppState, group_id: String, tab: TabItem) -> impl IntoElement {
    let sid = tab.live_session_id.clone().unwrap_or_else(|| tab.id.clone());
    let sid_term = sid.clone();
    let sid_drop = sid.clone();
    let sid_highlight = sid.clone();
    let sid_stats = sid.clone();
    let sid_err = sid.clone();
    let sid_stress = sid.clone();
    let sid_toggle = sid.clone();
    // When this terminal's pane becomes the active group (split-pane focus
    // change) move keyboard focus back to its hidden IME input. On normal tab
    // activation `live_terminal_pane` is remounted and finds this effect on its
    // first run; the YardTerminal side also focuses on mount.
    {
        let gid_focus_term = group_id.clone();
        let sid_focus_term = sid.clone();
        effect(move || {
            if state.active_group_id.get() == gid_focus_term {
                let sid = sid_focus_term.clone();
                spawn(async move {
                    hc_hub()
                        .session(&sid)
                        .focus_seq
                        .update(|v| *v = v.wrapping_add(1));
                });
            }
        });
    }
    let addr = tab.hc_address.clone();
    let on_host = tab.hc_on_host.clone();
    let proj_id = tab.project_id.clone();
    let proj_cwd = state
        .project_by_id(&tab.project_id)
        .map(|p| p.cwd)
        .filter(|_| addr.is_none());

    let probe = signal(0_u8); // 0=off, 1=safe, 2=translucent, 3=blur
    let last_input = signal(String::new());
    let term_stats = hc_hub().session(&sid_stats).stats;
    let addr_poll = addr.clone();
    let term_state = move || term_stats.get().state;
    let term_err = move || term_stats.get().error;
    let stats_line = std::rc::Rc::new(move || {
        let st = term_stats.get();
        let addr_s = st
            .address
            .as_deref()
            .map(|s| format!(" {s}"))
            .unwrap_or_default();
        let kind = if addr_poll.is_some() {
            format!(" · {}", state.t("term.attached"))
        } else {
            String::new()
        };
        let typed = {
            let s = last_input.get();
            if s.is_empty() {
                String::new()
            } else {
                format!(" · in:{}", s.chars().take(6).collect::<String>())
            }
        };
        format!(
            "vt {} · hc:{}{addr_s}{kind} · {}×{} · f{}(d{}) · m9001:{}{typed}",
            yard_vt::vt_version().unwrap_or("err"),
            st.state,
            st.cols,
            st.rows,
            st.frames,
            st.last_dirty_rows,
            if st.win32_input_mode { "1" } else { "0" },
        )
    });

    let is_local_pwsh = cfg!(windows) && addr.is_none() && on_host.is_none();
    let cwd_retry = proj_cwd.clone();
    let addr_retry = addr.clone();
    let on_host_retry = on_host.clone();
    let cwd_toggle = proj_cwd.clone();
    let addr_toggle = addr.clone();
    let on_host_toggle = on_host.clone();
    let addr_diag = addr.clone();
    let term_title = tab.title.clone();
    let term_link_pid = proj_id.clone();
    let drop_host_id = on_host
        .clone()
        .or_else(|| {
            addr.as_deref()
                .and_then(|a| a.split_once('/').map(|(h, _)| h.to_owned()))
        })
        .or_else(|| state.project_by_id(&proj_id).map(|p| p.host_id))
        .unwrap_or_else(|| "local".to_owned());
    let drop_is_posix = drop_host_id != "local" || !cfg!(windows);
    let drop_zone_ref = element_ref();
    let drop_zone_key = format!("{group_id}:{sid_drop}");
    let drop_zone_cleanup_key = drop_zone_key.clone();
    crate::state::file_drag::register_terminal_drop_zone(
        drop_zone_key,
        group_id,
        sid_drop,
        drop_host_id,
        drop_is_posix,
        drop_zone_ref,
    );
    cleanup(move || {
        crate::state::file_drag::unregister_terminal_drop_zone(&drop_zone_cleanup_key);
    });

    let term_el = yard_terminal()
        .flex_1()
        .w_full()
        .h_full()
        .session_id(sid_term)
        .address(addr.map(SharedString::from))
        .on_host(on_host.map(SharedString::from))
        .auto_connect(true)
        .cwd(proj_cwd.map(SharedString::from))
        .font_family(move || {
            let f = state.term_font_family.get();
            if f.is_empty() { None } else { Some(SharedString::from(f)) }
        })
        .fallback_font_family(move || {
            let f = state.term_fallback_font_family.get();
            if f.is_empty() { None } else { Some(SharedString::from(f)) }
        })
        .font_size(move || state.term_font_size.get() as f64)
        .line_height(move || state.term_line_height.get() as f64)
        .font_weight(move || state.term_font_weight.get() as f64)
        .theme(move || {
            terminal_theme(
                state.appearance.get(),
                &state.dark_theme.get(),
                &state.light_theme.get(),
            )
        })
        .win32_input(move || state.term_win32_input.get())
        .smooth_scroll(move || state.term_smooth_scroll.get())
        .cursor_glide_ms(move || {
            if state.term_cursor_glide.get() {
                scaled_ms(state.motion_mode.get(), 100.0) as f64
            } else {
                0.0
            }
        })
        .cursor_blink(move || {
            state.term_cursor_blink.get() && motion_enabled(state.motion_mode.get())
        })
        .cursor_rounded(move || state.term_cursor_rounded.get())
        .accessibility_label(Some(SharedString::from(term_title)))
        .on_input(move |s: &String| last_input.set(s.clone()))
        .on_copy(move |s: &SharedString| {
            let c = s.chars().count().to_string();
            state.flash_status(state.tf("msg.copiedChars", &[("count", &c)]));
        })
        .on_open_link(move |raw: &SharedString| {
            let raw_s = raw.as_ref();
            if let Some(a) = raw_s.strip_prefix("hc:") {
                state.attach_hc_terminal(a);
            } else if let Some(spec) = raw_s.strip_prefix("file:") {
                let (path, line) = parse_file_link_spec(spec);
                state.open_file(&path, line, Some(term_link_pid.clone()), true);
            } else {
                let url = raw_s.to_owned();
                let url_msg = url.clone();
                spawn(async move {
                    let _ = open_url(&url).await;
                });
                state.flash_status(state.tf("msg.openedUrl", &[("url", &url_msg)]));
            }
        });

    view()
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .relative()
        .flex_col()
        // Optional diagnostics bar
        .child(dynamic(move || {
            if !state.term_show_debug_bar.get() {
                return view().into_element();
            }
            let st_str_btn = sid_stress.clone();
            let st_tgl_btn = sid_toggle.clone();
            let c_tgl = cwd_toggle.clone();
            let a_tgl = addr_toggle.clone();
            let h_tgl = on_host_toggle.clone();
            let attached = addr_diag.is_some();

            view()
                .h(px(30.0))
                .px(px(12.0))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .flex_shrink_0()
                .border_b_1()
                .bg(move || {
                    if state.appearance.get() == AppearanceMode::Dark {
                        white_a(0.025)
                    } else {
                        slate_a(0.025)
                    }
                })
                .border_color(move || {
                    if state.appearance.get() == AppearanceMode::Dark {
                        white_a(0.07)
                    } else {
                        slate_a(0.08)
                    }
                })
                .child(
                    view()
                        .flex_1()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .child(view().w(px(7.0)).h(px(7.0)).rounded_full().flex_shrink_0().bg(
                            move || match term_state().as_str() {
                                "live" => tok(state.appearance.get(), "term-green"),
                                "connecting" => tok(state.appearance.get(), "term-yellow"),
                                "error" => tok(state.appearance.get(), "term-red"),
                                _ => tok(state.appearance.get(), "fg-muted"),
                            },
                        ))
                        .child(
                            text({
                                let sl = stats_line.clone();
                                move || sl()
                            })
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(move || px(state.ui_small_px()))
                                .font_family("monospace")
                                .text_color(move || tok(state.appearance.get(), "fg-secondary"))
                                .number_of_lines(1),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .when(is_local_pwsh, |v| {
                            v.child(action_chip(
                                state,
                                move || state.t("term.test").to_owned(),
                                || false,
                                move || hc_hub().session(&st_str_btn).send_input(STRESS_CMD.as_bytes()),
                            ))
                        })
                        .child(action_chip(
                            state,
                            move || {
                                format!(
                                    "win32:{}",
                                    if state.term_win32_input.get() { "on" } else { "off" }
                                )
                            },
                            move || state.term_win32_input.get(),
                            move || state.term_win32_input.update(|b| *b = !*b),
                        ))
                        .child(action_chip(
                            state,
                            move || {
                                let name = match probe.get() {
                                    1 => "safe",
                                    2 => "translucent",
                                    3 => "blur",
                                    _ => "off",
                                };
                                format!("Probe:{name}")
                            },
                            move || probe.get() != 0,
                            move || probe.update(|p| *p = (*p + 1) % 4),
                        ))
                        .child(action_chip(
                            state,
                            move || {
                                if term_state() == "live" {
                                    if attached {
                                        state.t("term.detach").to_owned()
                                    } else {
                                        state.t("term.stop").to_owned()
                                    }
                                } else {
                                    state.t("term.start").to_owned()
                                }
                            },
                            || false,
                            move || {
                                if term_state() == "live" {
                                    if attached {
                                        hc_hub().close_session(&st_tgl_btn);
                                    } else {
                                        hc_hub().kill_session(&st_tgl_btn);
                                    }
                                } else {
                                    hc_hub().session(&st_tgl_btn).start(
                                        100,
                                        30,
                                        c_tgl.clone(),
                                        h_tgl.clone(),
                                        a_tgl.clone(),
                                    );
                                }
                            },
                        )),
                )
                .into_element()
        }))
        // Error banner
        .child(dynamic(move || {
            let Some(err) = term_err() else {
                return view().into_element();
            };
            if term_state() != "error" {
                return view().into_element();
            }
            let sid_r = sid_err.clone();
            let c_r = cwd_retry.clone();
            let a_r = addr_retry.clone();
            let h_r = on_host_retry.clone();
            view()
                .px(px(12.0))
                .py(px(6.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .flex_shrink_0()
                .bg(move || {
                    if state.appearance.get() == AppearanceMode::Dark {
                        rgba_u8(248, 81, 73, 0.14)
                    } else {
                        rgba_u8(207, 34, 46, 0.10)
                    }
                })
                .child(
                    text(err)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(move || px(state.ui_small_px()))
                        .font_family("monospace")
                        .text_color(move || tok(state.appearance.get(), "git-del"))
                        .number_of_lines(2),
                )
                .child(action_chip(
                    state,
                    move || state.t("common.retry").to_owned(),
                    || false,
                    move || {
                        hc_hub().session(&sid_r).start(
                            100,
                            30,
                            c_r.clone(),
                            h_r.clone(),
                            a_r.clone(),
                        );
                    },
                ))
                .into_element()
        }))
        // Terminal surface
        .child(
            view()
                .element_ref(&drop_zone_ref)
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .relative()
                .child(term_el)
                .child(dynamic(move || {
                    if !crate::state::file_drag::is_drop_target(&sid_highlight) {
                        return view().into_element();
                    }
                    view()
                        .absolute()
                        .inset_0()
                        .pointer_events(PointerEvents::None)
                        .flex_row()
                        .items_end()
                        .justify_center()
                        .pb(px(14.0))
                        .bg(move || color_alpha(tok(state.appearance.get(), "primary"), 0.08))
                        .border_2()
                        .border_color(move || {
                            color_alpha(tok(state.appearance.get(), "primary"), 0.42)
                        })
                        .child(
                            view()
                                .h(px(24.0))
                                .px(px(10.0))
                                .rounded_full()
                                .items_center()
                                .justify_center()
                                .bg(move || {
                                    overlay_bg(state.appearance.get(), state.glass_on.get(), false)
                                })
                                .border_1()
                                .border_color(move || {
                                    color_alpha(tok(state.appearance.get(), "primary"), 0.35)
                                })
                                .child(
                                    text("释放插入路径")
                                        .text_size(move || px(state.ui_small_px()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || tok(state.appearance.get(), "primary")),
                                ),
                        )
                        .into_element()
                })),
        )
}

fn parse_file_link_spec(spec: &str) -> (String, Option<usize>) {
    // Handle Windows drive prefix `C:\...` or POSIX paths with optional `:line[:col]`.
    let bytes = spec.as_bytes();
    let start_search = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        2
    } else {
        0
    };
    let rest = &spec[start_search..];
    let parts: Vec<&str> = rest.split(':').collect();
    if parts.len() >= 2 {
        if let Ok(line) = parts[1].parse::<usize>() {
            let path = format!("{}{}", &spec[..start_search], parts[0]);
            return (path, Some(line));
        }
    }
    (spec.to_owned(), None)
}

fn editor_pane(state: AppState, tab: TabItem) -> impl IntoElement {
    let tab_id = tab.id.clone();
    let tab_id_change = tab_id.clone();
    let tab_id_def = tab_id.clone();
    let tab_id_proj = tab.project_id.clone();
    let initial = tab.content.clone().unwrap_or_default();
    let initial_lines = initial.split('\n').count().max(1) as f32;
    let lang = tab.title.clone();
    let minimap_title = tab.title.clone();
    let minimap_tab_id = tab.id.clone();
    let read_only = tab.truncated;
    let ed_ref = component_ref::<nsh_base::Editor>();
    let caret_ctl = EditorCaretController::new(state, ed_ref);
    let caret_styles = caret_ctl.clone();
    let caret_focus = caret_ctl.clone();
    let caret_blur = caret_ctl.clone();
    let caret_change = caret_ctl.clone();
    let caret_scroll = caret_ctl.clone();
    let caret_sel = caret_ctl.clone();
    let caret_overlay = caret_ctl.overlay();

    let content_sig = signal(initial.clone());
    let scroll_sig = signal(EditorScrollState {
        scroll_y: 0.0,
        content_h: initial_lines * state.editor_line_height_px_untracked(),
        viewport_h: 600.0,
    });
    let folds_sig = signal::<Vec<EditorFoldRange>>(Vec::new());
    let pane_w = signal(800.0_f32);

    let last_reveal = signal(0_u64);
    let last_find = signal(0_u64);
    let last_reload = signal(tab.reload_seq);

    effect(move || {
        if let Some(req) = state.editor_reveal.get() {
            if req.tab_id == tab_id && req.seq != last_reveal.get_untracked() {
                last_reveal.set(req.seq);
                if let Some(api) = ed_ref.api::<nsh_base::EditorApi>() {
                    api.go_to_line(req.line.saturating_sub(1) as u32);
                }
            }
        }
    });

    let tab_id_rel = tab.id.clone();
    effect(move || {
        let cur = state.tabs.get().into_iter().find(|t| t.id == tab_id_rel);
        if let Some(t) = cur {
            if t.reload_seq != last_reload.get_untracked() {
                last_reload.set(t.reload_seq);
                let next_val = t.content.unwrap_or_default();
                content_sig.set(next_val.clone());
                if let Some(api) = ed_ref.api::<nsh_base::EditorApi>() {
                    api.set_value(next_val);
                }
            }
        }
    });

    let tab_id_nav = tab.id.clone();
    effect(move || {
        let nav = state.find_nav.get();
        if nav.seq == 0 || nav.seq == last_find.get_untracked() {
            return;
        }
        let focused_tab = state.active_tab.get_untracked().map(|t| t.id);
        if focused_tab.as_deref() != Some(tab_id_nav.as_str()) {
            return;
        }
        last_find.set(nav.seq);
        if let Some(api) = ed_ref.api::<nsh_base::EditorApi>() {
            api.run(if nav.dir == "next" {
                EditorCommand::FindNext
            } else {
                EditorCommand::FindPrevious
            });
        }
    });

    let tab_id_close = tab.id.clone();
    view()
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .flex_col()
        .relative()
        .on_key_down(move |e: &KeyEvent| {
            let cmd = if cfg!(target_os = "macos") {
                e.modifiers.cmd
            } else {
                e.modifiers.ctrl
            };
            if cmd && !e.modifiers.shift && !e.modifiers.alt && e.key.eq_ignore_ascii_case("w") {
                let groups = state.groups.get_untracked();
                if let Some(g) = groups.iter().find(|g| g.tab_ids.iter().any(|id| id == &tab_id_close))
                    && !state.tab_by_id(&tab_id_close).is_some_and(|t| t.pinned)
                {
                    state.close_tab_guarded(&g.id, &tab_id_close, true);
                }
            }
        })
        .on_layout(move |b: &Bounds<Points>| {
            let w = b.size.width.0;
            if w > 4.0 && (w - pane_w.get_untracked()).abs() > 1.0 {
                pane_w.set(w);
            }
        })
        .when(read_only, |v| {
            v.child(
                view()
                    .h(px(26.0))
                    .px(px(12.0))
                    .flex_row()
                    .items_center()
                    .flex_shrink_0()
                    .border_b_1()
                    .bg(move || rgba_u8(245, 158, 11, 0.12))
                    .border_color(move || rgba_u8(245, 158, 11, 0.24))
                    .child(
                        text(move || state.t("pane.readOnlyTruncated"))
                            .text_size(move || px(state.ui_small_px()))
                            .text_color(move || tok(state.appearance.get(), "status-blocked")),
                    ),
            )
        })
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .flex_row()
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(0.0))
                        .relative()
                        .overflow_hidden()
                        .child(
                            editor()
                                .component_ref(&ed_ref)
                                .flex_1()
                                .w_full()
                                .min_w(px(0.0))
                                .h_full()
                                .min_h(px(0.0))
                                .styles(move || caret_styles.styles())
                                .default_value(Some(SharedString::from(initial)))
                                .language({
                                    let lang_tid = tab.id.clone();
                                    let lang_default = lang.clone();
                                    move || {
                                        let chosen = state
                                            .tabs
                                            .get()
                                            .into_iter()
                                            .find(|t| t.id == lang_tid)
                                            .and_then(|t| t.language_override)
                                            .unwrap_or_else(|| lang_default.clone());
                                        Some(SharedString::from(chosen))
                                    }
                                })
                                .read_only(read_only)
                                .line_numbers(true)
                                .folding(true)
                                .active_line(true)
                                .font_family(move || {
                                    Some(SharedString::from(state.editor_font_stack()))
                                })
                                .font_size(move || px(state.editor_font_size.get()))
                                .line_height(move || px(state.editor_line_height_px()))
                                .search(move || {
                                    if state.find_open.get() {
                                        let q = state.find_query.get();
                                        if !q.is_empty() {
                                            let mut es = EditorSearch::new(q);
                                            es.case_sensitive = state.find_case.get();
                                            es.regex = state.find_regex.get();
                                            return Some(es);
                                        }
                                    }
                                    None
                                })
                                .on_focus(move || caret_focus.on_focus())
                                .on_blur(move || caret_blur.on_blur())
                                .on_change(move |ev: &nsh_base::editor::EditorChange| {
                                    let val = ev.value.to_string();
                                    content_sig.set(val.clone());
                                    state.update_tab_content(&tab_id_change, val);
                                    caret_change.on_text_change();
                                })
                                .on_scroll(move |ev: &nsh_base::editor::EditorEvent| {
                                    if let nsh_base::editor::EditorEvent::Scroll(
                                        offset,
                                        content_size,
                                        size,
                                    ) = ev
                                    {
                                        caret_scroll.on_scroll(size.width.0, size.height.0);
                                        let next = EditorScrollState {
                                            scroll_y: offset.y.0,
                                            content_h: content_size.height.0,
                                            viewport_h: size.height.0,
                                        };
                                        let prev = scroll_sig.get_untracked();
                                        if (next.scroll_y - prev.scroll_y).abs() >= 0.25
                                            || (next.content_h - prev.content_h).abs() >= 0.5
                                            || (next.viewport_h - prev.viewport_h).abs() >= 0.5
                                        {
                                            scroll_sig.set(next);
                                        }
                                    }
                                })
                                .on_fold_change(move |folds: &Vec<EditorFoldRange>| {
                                    folds_sig.set(folds.clone());
                                })
                                .on_search_change(move |res: &EditorSearchResult| {
                                    state.find_result.set(FindState {
                                        count: res.count as usize,
                                        current: res.current.map(|c| c as usize),
                                        error: res.error.as_ref().map(|s| s.to_string()),
                                    });
                                })
                                .on_selection_change(move |sels: &Vec<EditorSelection>| {
                                    if let Some(EditorSelection { head, .. }) = sels.last() {
                                        state.editor_cursor.set(crate::state::types::EditorCursor {
                                            line: head.line as usize + 1,
                                            col: head.column as usize + 1,
                                        });
                                    }
                                    caret_sel.on_selection_change(sels);
                                })
                                .on_definition_request(move |req: &EditorDefinitionRequest| {
                                    if matches!(
                                        req.trigger,
                                        nsh_base::editor::EditorDefinitionTrigger::Hover
                                    ) {
                                        if let Some(api) = ed_ref.api::<nsh_base::EditorApi>() {
                                            api.present_definition_link(req.id, req.range);
                                        }
                                        return;
                                    }
                                    if let Some(content) = state.tab_content(&tab_id_def) {
                                        let sym = slice_symbol_from_range(
                                            &content,
                                            req.range.start.line as usize,
                                            req.range.start.column as usize,
                                            req.range.end.line as usize,
                                            req.range.end.column as usize,
                                        );
                                        if !sym.is_empty() {
                                            state.jump_to_symbol(
                                                sym,
                                                JumpRole::Def,
                                                Some(tab_id_proj.clone()),
                                            );
                                        }
                                    }
                                }),
                        )
                        .child(caret_overlay),
                )
                .child(dynamic(move || {
                    if !state.editor_minimap.get() || pane_w.get() < MIN_EDITOR_WIDTH {
                        return view().into_element();
                    }
                    editor_minimap(
                        state,
                        minimap_tab_id.clone(),
                        ed_ref,
                        content_sig,
                        minimap_title.clone(),
                        scroll_sig,
                        folds_sig,
                    )
                    .into_element()
                })),
        )
}

fn diff_pane(state: AppState, tab: TabItem) -> impl IntoElement {
    let layout_mode = signal(DiffLayout::Split);
    let stats = signal((0_u32, 0_u32, 0_u32));
    let tab_id = tab.id.clone();
    let path = tab.path.clone().unwrap_or_default();
    let path_open = path.clone();
    let pid_open = tab.project_id.clone();
    let old_val = tab.diff_old.clone().unwrap_or_default();
    let new_val = tab.diff_new.clone().unwrap_or_default();
    let old_eol = tab.diff_old_eol.clone();
    let new_eol = tab.diff_new_eol.clone();
    let has_head = tab.diff_has_head;
    let exists_working = tab.diff_exists_working;
    let is_binary = tab.diff_binary;
    let is_truncated = tab.diff_truncated;
    let is_raster_diff = tab.is_image && (tab.diff_old_image_uri.is_some() || tab.diff_new_image_uri.is_some() || is_binary);
    let is_svg_diff = !tab.is_image
        && is_svg_path(&path)
        && !is_binary
        && (tab.diff_old_image_uri.is_some() || tab.diff_new_image_uri.is_some());
    let has_visual_diff = is_raster_diff || is_svg_diff;
    let img_diff_mode = signal(ImageDiffMode::SideBySide);
    let img_bg_mode = signal(ImageBgMode::Checker);
    let svg_diff_mode = signal(ImageMode::Preview);
    let can_compare_both = has_head && exists_working;
    let delta_label = if has_visual_diff {
        format_size_delta(tab.diff_old_size, tab.diff_new_size)
    } else {
        String::new()
    };
    let tab_img_body = tab.clone();
    let lang = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("text")
        .to_owned();
    let eol_changed = old_eol.is_some()
        && new_eol.is_some()
        && old_eol != new_eol
        && has_head
        && exists_working;
    let same_text = old_val == new_val;

    let tab_id_close = tab.id.clone();
    view()
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .flex_col()
        .on_key_down(move |e: &KeyEvent| {
            let cmd = if cfg!(target_os = "macos") {
                e.modifiers.cmd
            } else {
                e.modifiers.ctrl
            };
            if cmd && !e.modifiers.shift && !e.modifiers.alt && e.key.eq_ignore_ascii_case("w") {
                let groups = state.groups.get_untracked();
                if let Some(g) = groups.iter().find(|g| g.tab_ids.iter().any(|id| id == &tab_id_close))
                    && !state.tab_by_id(&tab_id_close).is_some_and(|t| t.pinned)
                {
                    state.close_tab_guarded(&g.id, &tab_id_close, true);
                }
            }
        })
        // Header bar
        .child(
            view()
                .h(px(30.0))
                .px(px(12.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .flex_shrink_0()
                .border_b_1()
                .border_color(move || {
                    if state.appearance.get() == AppearanceMode::Dark {
                        white_a(0.06)
                    } else {
                        slate_a(0.07)
                    }
                })
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .child(icon(IconName::Diff, 12.0, state.appearance, "fg-muted"))
                        .child(
                            text(path)
                                .text_size(move || px(state.ui_small_px()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || tok(state.appearance.get(), "foreground"))
                                .number_of_lines(1),
                        )
                        .when(!has_head && exists_working, |v| {
                            v.child(
                                view()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded_full()
                                    .bg(rgba_u8(63, 185, 80, 0.16))
                                    .child(
                                        text(move || state.t("pane.diffNewFile"))
                                            .text_size(move || px(state.ui_caption_px()))
                                            .text_color(move || {
                                                tok(state.appearance.get(), "git-add")
                                            }),
                                    ),
                            )
                        })
                        .when(has_head && !exists_working, |v| {
                            v.child(
                                view()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded_full()
                                    .bg(rgba_u8(248, 81, 73, 0.16))
                                    .child(
                                        text(move || state.t("pane.diffDeleted"))
                                            .text_size(move || px(state.ui_caption_px()))
                                            .text_color(move || {
                                                tok(state.appearance.get(), "git-del")
                                            }),
                                    ),
                            )
                        }),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .when(has_visual_diff, |v| {
                            let d_lbl = delta_label.clone();
                            v.child(dynamic(move || {
                                let show_img = is_raster_diff
                                    || (is_svg_diff && svg_diff_mode.get() == ImageMode::Preview);
                                if show_img {
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            text(d_lbl.clone())
                                                .text_size(move || px(state.ui_caption_px()))
                                                .text_color(move || tok(state.appearance.get(), "fg-dim")),
                                        )
                                        .child(image_diff_mode_controls(
                                            state,
                                            img_diff_mode,
                                            img_bg_mode,
                                            can_compare_both,
                                        ))
                                        .into_element()
                                } else {
                                    view().into_element()
                                }
                            }))
                        })
                        .when(!is_binary && (!is_svg_diff || true), |v| {
                            v.child(dynamic(move || {
                                if is_svg_diff && svg_diff_mode.get() == ImageMode::Preview {
                                    return view().into_element();
                                }
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .mr(px(4.0))
                                    .child(
                                        text(move || format!("+{}", stats.get().0))
                                            .text_size(move || px(state.ui_caption_px()))
                                            .text_color(move || {
                                                tok(state.appearance.get(), "git-add")
                                            }),
                                    )
                                    .child(
                                        text(move || format!("-{}", stats.get().1))
                                            .text_size(move || px(state.ui_caption_px()))
                                            .text_color(move || {
                                                tok(state.appearance.get(), "git-del")
                                            }),
                                    )
                                    .child(
                                        text(move || {
                                            let h = stats.get().2.to_string();
                                            state.tf("pane.diffHunks", &[("count", &h)])
                                        })
                                        .text_size(move || px(state.ui_caption_px()))
                                        .text_color(move || tok(state.appearance.get(), "fg-dim")),
                                    )
                                    .into_element()
                            }))
                        })
                        .when(is_svg_diff, |v| {
                            v.child(
                                view()
                                    .flex_row()
                                    .rounded_full()
                                    .p(px(1.0))
                                    .bg(move || {
                                        if state.appearance.get() == AppearanceMode::Dark {
                                            white_a(0.06)
                                        } else {
                                            slate_a(0.06)
                                        }
                                    })
                                    .child(
                                        view()
                                            .role(AccessibilityRole::Button)
                                            .h(px(20.0))
                                            .px(px(8.0))
                                            .rounded_full()
                                            .items_center()
                                            .justify_center()
                                            .bg(move || {
                                                if svg_diff_mode.get() == ImageMode::Preview {
                                                    selected_pill_bg(
                                                        state.appearance.get(),
                                                        state.glass_on.get(),
                                                    )
                                                } else {
                                                    black_a(0.0)
                                                }
                                            })
                                            .child(shadow_overlay(999.0, move || {
                                                if svg_diff_mode.get() == ImageMode::Preview {
                                                    selected_pill_shadow(
                                                        state.appearance.get(),
                                                        state.glass_on.get(),
                                                    )
                                                } else {
                                                    Vec::new()
                                                }
                                            }))
                                            .on_press(move || svg_diff_mode.set(ImageMode::Preview))
                                            .child(
                                                text(move || state.t("image.mode.preview"))
                                                    .text_size(move || px(state.ui_caption_px()))
                                                    .text_color(move || {
                                                        if svg_diff_mode.get() == ImageMode::Preview {
                                                            tok(state.appearance.get(), "foreground")
                                                        } else {
                                                            tok(state.appearance.get(), "fg-muted")
                                                        }
                                                    }),
                                            ),
                                    )
                                    .child(
                                        view()
                                            .role(AccessibilityRole::Button)
                                            .h(px(20.0))
                                            .px(px(8.0))
                                            .rounded_full()
                                            .items_center()
                                            .justify_center()
                                            .bg(move || {
                                                if svg_diff_mode.get() == ImageMode::Source {
                                                    selected_pill_bg(
                                                        state.appearance.get(),
                                                        state.glass_on.get(),
                                                    )
                                                } else {
                                                    black_a(0.0)
                                                }
                                            })
                                            .child(shadow_overlay(999.0, move || {
                                                if svg_diff_mode.get() == ImageMode::Source {
                                                    selected_pill_shadow(
                                                        state.appearance.get(),
                                                        state.glass_on.get(),
                                                    )
                                                } else {
                                                    Vec::new()
                                                }
                                            }))
                                            .on_press(move || svg_diff_mode.set(ImageMode::Source))
                                            .child(
                                                text(move || state.t("image.mode.source"))
                                                    .text_size(move || px(state.ui_caption_px()))
                                                    .text_color(move || {
                                                        if svg_diff_mode.get() == ImageMode::Source {
                                                            tok(state.appearance.get(), "foreground")
                                                        } else {
                                                            tok(state.appearance.get(), "fg-muted")
                                                        }
                                                    }),
                                            ),
                                    ),
                            )
                        })
                        .when(!is_raster_diff && (!is_svg_diff || true), |v| {
                            v.child(dynamic(move || {
                                if is_svg_diff && svg_diff_mode.get() == ImageMode::Preview {
                                    return view().into_element();
                                }
                                view()
                                    .flex_row()
                                    .rounded_full()
                                    .p(px(1.0))
                                    .bg(move || {
                                        if state.appearance.get() == AppearanceMode::Dark {
                                            white_a(0.06)
                                        } else {
                                            slate_a(0.06)
                                        }
                                    })
                                    .child(
                                        view()
                                            .role(AccessibilityRole::Button)
                                            .h(px(20.0))
                                            .px(px(8.0))
                                            .rounded_full()
                                            .items_center()
                                            .justify_center()
                                            .bg(move || {
                                                if layout_mode.get() == DiffLayout::Split {
                                                    selected_pill_bg(
                                                        state.appearance.get(),
                                                        state.glass_on.get(),
                                                    )
                                                } else {
                                                    black_a(0.0)
                                                }
                                            })
                                            .child(shadow_overlay(999.0, move || {
                                                if layout_mode.get() == DiffLayout::Split {
                                                    selected_pill_shadow(
                                                        state.appearance.get(),
                                                        state.glass_on.get(),
                                                    )
                                                } else {
                                                    Vec::new()
                                                }
                                            }))
                                            .on_press(move || layout_mode.set(DiffLayout::Split))
                                            .child(
                                                text(move || state.t("pane.diffSplit"))
                                                    .text_size(move || px(state.ui_caption_px()))
                                                    .text_color(move || {
                                                        if layout_mode.get() == DiffLayout::Split {
                                                            tok(state.appearance.get(), "foreground")
                                                        } else {
                                                            tok(state.appearance.get(), "fg-muted")
                                                        }
                                                    }),
                                            ),
                                    )
                                    .child(
                                        view()
                                            .role(AccessibilityRole::Button)
                                            .h(px(20.0))
                                            .px(px(8.0))
                                            .rounded_full()
                                            .items_center()
                                            .justify_center()
                                            .bg(move || {
                                                if layout_mode.get() == DiffLayout::Unified {
                                                    selected_pill_bg(
                                                        state.appearance.get(),
                                                        state.glass_on.get(),
                                                    )
                                                } else {
                                                    black_a(0.0)
                                                }
                                            })
                                            .child(shadow_overlay(999.0, move || {
                                                if layout_mode.get() == DiffLayout::Unified {
                                                    selected_pill_shadow(
                                                        state.appearance.get(),
                                                        state.glass_on.get(),
                                                    )
                                                } else {
                                                    Vec::new()
                                                }
                                            }))
                                            .on_press(move || layout_mode.set(DiffLayout::Unified))
                                            .child(
                                                text(move || state.t("pane.diffUnified"))
                                                    .text_size(move || px(state.ui_caption_px()))
                                                    .text_color(move || {
                                                        if layout_mode.get() == DiffLayout::Unified {
                                                            tok(state.appearance.get(), "foreground")
                                                        } else {
                                                            tok(state.appearance.get(), "fg-muted")
                                                        }
                                                    }),
                                            ),
                                    )
                                    .into_element()
                            }))
                        })
                        .when(exists_working && !path_open.is_empty(), |v| {
                            v.child(
                                view()
                                    .role(AccessibilityRole::Button)
                                    .h(px(20.0))
                                    .px(px(8.0))
                                    .rounded_full()
                                    .items_center()
                                    .justify_center()
                                    .transition()
                                    .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                    .hover(move |s| {
                                        s.bg(hover_surface_bg(
                                            state.appearance.get_untracked(),
                                            state.glass_on.get_untracked(),
                                        ))
                                    })
                                    .active(|s| s.scale(0.95))
                                    .on_press(move || {
                                        state.open_file(
                                            &path_open,
                                            None,
                                            Some(pid_open.clone()),
                                            true,
                                        );
                                    })
                                    .child(
                                        text(move || state.t("pane.diffOpenFile"))
                                            .text_size(move || px(state.ui_caption_px()))
                                            .text_color(move || {
                                                tok(state.appearance.get(), "fg-secondary")
                                            }),
                                    ),
                            )
                        }),
                ),
        )
        .when(is_truncated && !has_visual_diff, |v| {
            v.child(
                view()
                    .h(px(24.0))
                    .px(px(12.0))
                    .flex_row()
                    .items_center()
                    .flex_shrink_0()
                    .bg(rgba_u8(245, 158, 11, 0.12))
                    .child(
                        text(move || state.t("pane.diffTruncated"))
                            .text_size(move || px(state.ui_caption_px()))
                            .text_color(move || tok(state.appearance.get(), "status-blocked")),
                    ),
            )
        })
        .child(if is_raster_diff {
            image_diff_pane_body(state, &tab_img_body, img_diff_mode, img_bg_mode).into_element()
        } else if is_svg_diff {
            let old_val = old_val.clone();
            let new_val = new_val.clone();
            let lang = lang.clone();
            let tab_svg = tab_img_body.clone();
            view()
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .flex_col()
                .child(dynamic(move || {
                    if svg_diff_mode.get() == ImageMode::Preview {
                        image_diff_pane_body(state, &tab_svg, img_diff_mode, img_bg_mode)
                            .into_element()
                    } else if same_text {
                        let from = old_eol.clone().unwrap_or_else(|| "LF".to_owned());
                        let to = new_eol.clone().unwrap_or_else(|| "LF".to_owned());
                        view()
                            .flex_1()
                            .items_center()
                            .justify_center()
                            .px(px(24.0))
                            .child(
                                text(move || {
                                    if eol_changed {
                                        state.tf("pane.diffEolOnly", &[("from", &from), ("to", &to)])
                                    } else {
                                        state.t("pane.diffNoTextChange").to_owned()
                                    }
                                })
                                .text_size(move || px(state.ui_text_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-muted")),
                            )
                            .into_element()
                    } else {
                        diff_view()
                            .flex_1()
                            .w_full()
                            .h_full()
                            .min_h(px(0.0))
                            .old_value(Some(SharedString::from(old_val.clone())))
                            .new_value(Some(SharedString::from(new_val.clone())))
                            .language(Some(SharedString::from(lang.clone())))
                            .layout(move || layout_mode.get())
                            .inline(DiffInline::WordAlt)
                            .indicators(DiffIndicators::Bars)
                            .context_lines(3)
                            .font_family(move || Some(SharedString::from(state.editor_font_stack())))
                            .font_size(move || px(state.editor_font_size.get()))
                            .line_height(move || px(state.editor_line_height_px()))
                            .on_stats_change(move |s: &DiffStats| stats.set((s.added, s.deleted, s.hunks)))
                            .into_element()
                    }
                }))
                .into_element()
        } else if is_binary {
            view()
                .flex_1()
                .items_center()
                .justify_center()
                .child(
                    text(move || state.t("pane.diffBinary"))
                        .text_size(move || px(state.ui_text_px()))
                        .text_color(move || tok(state.appearance.get(), "fg-muted")),
                )
                .into_element()
        } else if same_text {
            let from = old_eol.unwrap_or_else(|| "LF".to_owned());
            let to = new_eol.unwrap_or_else(|| "LF".to_owned());
            view()
                .flex_1()
                .items_center()
                .justify_center()
                .px(px(24.0))
                .child(
                    text(move || {
                        if eol_changed {
                            state.tf("pane.diffEolOnly", &[("from", &from), ("to", &to)])
                        } else {
                            state.t("pane.diffNoTextChange").to_owned()
                        }
                    })
                    .text_size(move || px(state.ui_text_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
                )
                .into_element()
        } else {
            let _ = tab_id;
            diff_view()
                .flex_1()
                .w_full()
                .h_full()
                .min_h(px(0.0))
                .old_value(Some(SharedString::from(old_val)))
                .new_value(Some(SharedString::from(new_val)))
                .language(Some(SharedString::from(lang)))
                .layout(move || layout_mode.get())
                .inline(DiffInline::WordAlt)
                .indicators(DiffIndicators::Bars)
                .context_lines(3)
                .font_family(move || Some(SharedString::from(state.editor_font_stack())))
                .font_size(move || px(state.editor_font_size.get()))
                .line_height(move || px(state.editor_line_height_px()))
                .on_stats_change(move |s: &DiffStats| stats.set((s.added, s.deleted, s.hunks)))
                .into_element()
        })
}

fn md_mode_pill(state: AppState, tab: &TabItem) -> impl IntoElement {
    let tid_live = tab.id.clone();
    let tid_src = tab.id.clone();
    let tid_read = tab.id.clone();
    let tid_check1 = tab.id.clone();
    let tid_check2 = tab.id.clone();
    let tid_check3 = tab.id.clone();
    let tid_right = tab.id.clone();
    let right_offset = move || {
        let mode = state
            .tabs
            .get()
            .iter()
            .find(|t| t.id == tid_right)
            .map(|t| t.md_mode)
            .unwrap_or(MarkdownMode::Source);
        let base = if mode == MarkdownMode::Source && state.editor_minimap.get() {
            crate::views::minimap::MINIMAP_W + 10.0
        } else {
            12.0
        };
        let shift = if state.find_open.get() && mode != MarkdownMode::Reader {
            340.0
        } else {
            0.0
        };
        px(base + shift)
    };
    let pill_track = SlidingPillTrack::new(state, 2.0);
    let tid_track = tid_check1.clone();
    pill_track.bind_active(
        move || {
            let mode = state
                .tabs
                .get()
                .iter()
                .find(|t| t.id == tid_track)
                .map(|t| t.md_mode)
                .unwrap_or(MarkdownMode::Source);
            Some(match mode {
                MarkdownMode::Live => "live".to_owned(),
                MarkdownMode::Source => "source".to_owned(),
                MarkdownMode::Reader => "reader".to_owned(),
            })
        },
        || true,
    );
    let md_bar_ref = pill_track.container_ref();
    let prev_find_open = std::rc::Rc::new(Cell::new(state.find_open.get_untracked()));
    {
        let bar_ref = *md_bar_ref;
        let prev = prev_find_open.clone();
        effect(move || {
            let f_open = state.find_open.get();
            if f_open != prev.get() {
                prev.set(f_open);
                let mode = state.motion_mode.get_untracked();
                if motion_enabled(mode) {
                    bar_ref.animate_layout(nsh_core::LayoutTransition::spring(spring_for(
                        mode, "liquid",
                    )));
                }
            }
        });
    }
    let live_ref = pill_track.register("live");
    let src_ref = pill_track.register("source");
    let read_ref = pill_track.register("reader");

    view()
        .element_ref(md_bar_ref)
        .absolute()
        .top(px(8.0))
        .right(right_offset)
        .z_index(18)
        .h(px(24.0))
        .p(px(2.0))
        .rounded_full()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .child(card_surface_layer(
            999.0,
            move || overlay_bg(state.appearance.get(), state.glass_on.get(), false),
            move || overlay_shadow(state.appearance.get(), state.glass_on.get(), false),
        ))
        .child(pill_track.indicator())
        .child(
            view()
                .element_ref(&live_ref)
                .role(AccessibilityRole::Button)
                .h(px(20.0))
                .px(px(9.0))
                .rounded_full()
                .items_center()
                .justify_center()
                .transition()
                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                .active(|s| s.scale(0.95))
                .on_press(move || state.set_md_mode(&tid_live, MarkdownMode::Live))
                .child(
                    text(move || state.t("md.mode.live"))
                        .text_size(move || px(state.ui_caption_px()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            let active = state
                                .tabs
                                .get()
                                .iter()
                                .find(|t| t.id == tid_check1)
                                .is_some_and(|t| t.md_mode == MarkdownMode::Live);
                            tok(
                                state.appearance.get(),
                                if active { "foreground" } else { "fg-muted" },
                            )
                        })
                        .pointer_events(PointerEvents::None),
                ),
        )
        .child(
            view()
                .element_ref(&src_ref)
                .role(AccessibilityRole::Button)
                .h(px(20.0))
                .px(px(9.0))
                .rounded_full()
                .items_center()
                .justify_center()
                .transition()
                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                .active(|s| s.scale(0.95))
                .on_press(move || state.set_md_mode(&tid_src, MarkdownMode::Source))
                .child(
                    text(move || state.t("md.mode.source"))
                        .text_size(move || px(state.ui_caption_px()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            let active = state
                                .tabs
                                .get()
                                .iter()
                                .find(|t| t.id == tid_check2)
                                .is_some_and(|t| t.md_mode == MarkdownMode::Source);
                            tok(
                                state.appearance.get(),
                                if active { "foreground" } else { "fg-muted" },
                            )
                        })
                        .pointer_events(PointerEvents::None),
                ),
        )
        .child(
            view()
                .element_ref(&read_ref)
                .role(AccessibilityRole::Button)
                .h(px(20.0))
                .px(px(9.0))
                .rounded_full()
                .items_center()
                .justify_center()
                .transition()
                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                .active(|s| s.scale(0.95))
                .on_press(move || state.set_md_mode(&tid_read, MarkdownMode::Reader))
                .child(
                    text(move || state.t("md.mode.reader"))
                        .text_size(move || px(state.ui_caption_px()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            let active = state
                                .tabs
                                .get()
                                .iter()
                                .find(|t| t.id == tid_check3)
                                .is_some_and(|t| t.md_mode == MarkdownMode::Reader);
                            tok(
                                state.appearance.get(),
                                if active { "foreground" } else { "fg-muted" },
                            )
                        })
                        .pointer_events(PointerEvents::None),
                ),
        )
}

fn editor_body_wrapper(state: AppState, tab: TabItem) -> impl IntoElement {
    let path_or_title = tab.path.as_deref().unwrap_or(&tab.title);
    if tab.is_image {
        return image_preview_pane(state, tab, false).into_element();
    }
    if tab.is_pdf {
        return pdf_preview_pane(state, tab).into_element();
    }
    if tab.is_hex {
        return hex_chunk_pane(state, tab).into_element();
    }
    if is_svg_path(path_or_title) {
        let tid_mode = tab.id.clone();
        let tab_pill = tab.clone();
        let tab_fallback = tab;
        return view()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .relative()
            .flex_col()
            .child(dynamic(move || {
                let mode = state
                    .tabs
                    .get()
                    .iter()
                    .find(|t| t.id == tid_mode)
                    .map(|t| t.image_mode)
                    .unwrap_or(ImageMode::Preview);
                let fresh = state.tab_by_id(&tid_mode).unwrap_or_else(|| tab_fallback.clone());
                if mode == ImageMode::Preview {
                    image_preview_pane(state, fresh, true).into_element()
                } else {
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .min_w(px(0.0))
                        .relative()
                        .flex_col()
                        .child(editor_pane(state, fresh))
                        .child(svg_mode_pill(state, &tab_pill))
                        .into_element()
                }
            }))
            .into_element();
    }
    if is_tabular_path(path_or_title) {
        let tid_mode = tab.id.clone();
        let tab_pill = tab.clone();
        let tab_fallback = tab;
        return view()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .relative()
            .flex_col()
            .child(dynamic(move || {
                let mode = state
                    .tabs
                    .get()
                    .iter()
                    .find(|t| t.id == tid_mode)
                    .map(|t| t.view_mode)
                    .unwrap_or(FileViewMode::Preview);
                let fresh = state.tab_by_id(&tid_mode).unwrap_or_else(|| tab_fallback.clone());
                if mode == FileViewMode::Preview {
                    csv_table_pane(state, fresh).into_element()
                } else {
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .min_w(px(0.0))
                        .relative()
                        .flex_col()
                        .child(editor_pane(state, fresh))
                        .child(csv_mode_pill(state, &tab_pill))
                        .into_element()
                }
            }))
            .into_element();
    }
    if is_html_path(path_or_title) {
        let tab_pill = tab.clone();
        return view()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .relative()
            .flex_col()
            .child(editor_pane(state, tab))
            .child(html_open_pill(state, &tab_pill))
            .into_element();
    }
    let is_md = is_markdown_path(path_or_title);
    if !is_md {
        return editor_pane(state, tab).into_element();
    }
    let tid_mode = tab.id.clone();
    let tid_memo = tab.id.clone();
    let tab_pill = tab.clone();
    let tab_fallback = tab;
    // Only the mode (not the whole `tabs` signal) may rebuild the pane: the
    // Live editor owns a rich-editor session whose subscription, pump task
    // and node views are bound to the view that was made with it. Rebuilding
    // it on every `tabs` update (dirty flag flips, other tabs opening…) would
    // leave the visible editor on a dead session and silently stop syncing
    // edits, search, reload and the `/` menu.
    let mode_memo = computed(move || {
        state
            .tabs
            .get()
            .iter()
            .find(|t| t.id == tid_memo)
            .map(|t| {
                // Live keeps its rich-editor session across external reloads
                // (the pane dispatches them in place); Read rebuilds to show
                // the reloaded text and its outline.
                let reload = if t.md_mode == MarkdownMode::Reader {
                    t.reload_seq
                } else {
                    0
                };
                (t.md_mode, reload)
            })
            .unwrap_or((MarkdownMode::Source, 0))
    });
    view()
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .relative()
        .flex_col()
        .child(dynamic(move || {
            let (mode, _) = mode_memo.get();
            let fresh = state.tab_by_id(&tid_mode).unwrap_or_else(|| tab_fallback.clone());
            match mode {
                MarkdownMode::Live => markdown_live_pane(state, fresh).into_element(),
                MarkdownMode::Source => editor_pane(state, fresh).into_element(),
                MarkdownMode::Reader => markdown_reader_pane(state, fresh).into_element(),
            }
        }))
        .child(md_mode_pill(state, &tab_pill))
        .into_element()
}

fn find_pill(state: AppState, tab: Option<TabItem>) -> impl IntoElement {
    let is_live_term = tab
        .as_ref()
        .is_some_and(|t| t.kind == TabKind::Terminal && t.live_session_id.is_some());
    let term_sid = tab
        .as_ref()
        .and_then(|t| t.live_session_id.clone())
        .unwrap_or_default();

    let sid_effect = term_sid.clone();
    if is_live_term {
        effect(move || {
            let q = state.find_query.get();
            let sid = sid_effect.clone();
            spawn(async move {
                let (count, current) = hc_hub().session(&sid).search(&q, None);
                state.find_result.set(FindState {
                    count,
                    current,
                    error: None,
                });
            });
        });
        let sid_clean = term_sid.clone();
        cleanup(move || {
            hc_hub().session(&sid_clean).search("", None);
        });
    }

    let sid_prev = term_sid.clone();
    let sid_next = term_sid;
    let step_prev = move || {
        if is_live_term {
            let q = state.find_query.get_untracked();
            let (count, current) = hc_hub().session(&sid_prev).search(&q, Some("prev"));
            state.find_result.set(FindState {
                count,
                current,
                error: None,
            });
        } else {
            state.trigger_find_prev();
        }
    };
    let step_next = std::rc::Rc::new(move || {
        if is_live_term {
            let q = state.find_query.get_untracked();
            let (count, current) = hc_hub().session(&sid_next).search(&q, Some("next"));
            state.find_result.set(FindState {
                count,
                current,
                error: None,
            });
        } else {
            state.trigger_find_next();
        }
    });
    let step_next_sub = step_next.clone();

    let is_editor_with_minimap = tab
        .as_ref()
        .is_some_and(|t| {
            t.kind == TabKind::Editor
                && !(is_markdown_path(t.path.as_deref().unwrap_or(&t.title))
                    && t.md_mode == MarkdownMode::Live)
        })
        && state.editor_minimap.get();
    let find_right = if is_editor_with_minimap {
        crate::views::minimap::MINIMAP_W + 10.0
    } else {
        8.0
    };

    view()
        .absolute()
        .top(px(8.0))
        .right(px(find_right))
        .z_index(20)
        .h(px(32.0))
        .px(px(10.0))
        .rounded_full()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(card_surface_layer(
            999.0,
            move || overlay_bg(state.appearance.get(), state.glass_on.get(), false),
            move || overlay_shadow(state.appearance.get(), state.glass_on.get(), false),
        ))
        .child(icon(IconName::Search, 11.5, state.appearance, "fg-muted"))
        .child(
            input()
                .w(px(150.0))
                .text_size(move || px(state.ui_text_px()))
                .text_color(move || tok(state.appearance.get(), "foreground"))
                .bg(black_a(0.0))
                .placeholder(move || {
                    if is_live_term {
                        state.t("pane.findTermPlaceholder")
                    } else {
                        state.t("pane.findPlaceholder")
                    }
                })
                .value(move || state.find_query.get())
                .auto_focus(true)
                .on_change(move |v: &str| state.find_query.set(v.to_owned()))
                .on_submit(move |_: &str| step_next_sub()),
        )
        .when(!is_live_term, |v| {
            v.child(
                view()
                    .role(AccessibilityRole::Button)
                    .h(px(20.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .items_center()
                    .justify_center()
                    .border_1()
                    .bg(move || {
                        if state.find_case.get() {
                            color_alpha(tok(state.appearance.get(), "primary"), 0.22)
                        } else {
                            black_a(0.0)
                        }
                    })
                    .border_color(move || {
                        if state.find_case.get() {
                            color_alpha(tok(state.appearance.get(), "primary"), 0.45)
                        } else {
                            black_a(0.0)
                        }
                    })
                    .on_press(move || state.find_case.update(|b| *b = !*b))
                    .child(
                        text("Aa")
                            .font_family("monospace")
                            .text_size(move || px(state.ui_caption_px()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || tok(state.appearance.get(), "fg-secondary")),
                    ),
            )
            .child(
                view()
                    .role(AccessibilityRole::Button)
                    .h(px(20.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .items_center()
                    .justify_center()
                    .border_1()
                    .bg(move || {
                        if state.find_regex.get() {
                            color_alpha(tok(state.appearance.get(), "primary"), 0.22)
                        } else {
                            black_a(0.0)
                        }
                    })
                    .border_color(move || {
                        if state.find_regex.get() {
                            color_alpha(tok(state.appearance.get(), "primary"), 0.45)
                        } else {
                            black_a(0.0)
                        }
                    })
                    .on_press(move || state.find_regex.update(|b| *b = !*b))
                    .child(
                        text(".*")
                            .font_family("monospace")
                            .text_size(move || px(state.ui_caption_px()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || tok(state.appearance.get(), "fg-secondary")),
                    ),
            )
        })
        .child(
            text(move || {
                if state.find_query.get().is_empty() {
                    return String::new();
                }
                let r = state.find_result.get();
                if r.error.is_some() {
                    return "!".to_owned();
                }
                if r.count == 0 {
                    state.t("pane.findNoMatch").to_owned()
                } else if let Some(cur) = r.current {
                    format!("{}/{}", cur + 1, r.count)
                } else {
                    r.count.to_string()
                }
            })
            .font_family("monospace")
            .text_size(move || px(state.ui_caption_px()))
            .text_color(move || tok(state.appearance.get(), "fg-dim"))
            .min_w(px(32.0))
            .px(px(4.0))
            .flex_shrink_0(),
        )
        .child(
            view()
                .role(AccessibilityRole::Button)
                .w(px(20.0))
                .h(px(20.0))
                .rounded_full()
                .items_center()
                .justify_center()
                .transition()
                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                .hover(move |s| {
                    s.bg(hover_surface_bg(
                        state.appearance.get_untracked(),
                        state.glass_on.get_untracked(),
                    ))
                })
                .active(|s| s.scale(0.88))
                .on_press(move || step_prev())
                .child(icon(IconName::ChevronUp, 11.0, state.appearance, "fg-muted")),
        )
        .child(
            view()
                .role(AccessibilityRole::Button)
                .w(px(20.0))
                .h(px(20.0))
                .rounded_full()
                .items_center()
                .justify_center()
                .transition()
                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                .hover(move |s| {
                    s.bg(hover_surface_bg(
                        state.appearance.get_untracked(),
                        state.glass_on.get_untracked(),
                    ))
                })
                .active(|s| s.scale(0.88))
                .on_press(move || step_next())
                .child(icon(IconName::ChevronDown, 11.0, state.appearance, "fg-muted")),
        )
        .child(
            view()
                .role(AccessibilityRole::Button)
                .w(px(18.0))
                .h(px(18.0))
                .rounded_full()
                .items_center()
                .justify_center()
                .transition()
                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                .hover(move |s| {
                    s.bg(hover_surface_bg(
                        state.appearance.get_untracked(),
                        state.glass_on.get_untracked(),
                    ))
                })
                .active(|s| s.scale(0.88))
                .on_press(move || state.find_open.set(false))
                .child(icon(IconName::Close, 10.0, state.appearance, "fg-muted")),
        )
}

#[derive(Clone, Default)]
struct TabDragSnapshot {
    bars: Vec<(String, f32, f32, f32, f32)>,
    pills: Vec<(String, String, f32, f32, f32, f32)>,
}

#[derive(Clone, Debug, PartialEq)]
struct TabRenameArm {
    tab_id: String,
    x: f32,
    y: f32,
}

const RENAME_DBLCLICK_MAX_DIST: f32 = 8.0;

fn arm_rename_on_first_click(
    armed: &mut Option<TabRenameArm>,
    tab_id: &str,
    was_already_active: bool,
    pinned: bool,
    x: f32,
    y: f32,
) {
    if was_already_active && !pinned {
        *armed = Some(TabRenameArm {
            tab_id: tab_id.to_owned(),
            x,
            y,
        });
    } else {
        *armed = None;
    }
}

fn should_trigger_rename_on_double_click(
    armed: &mut Option<TabRenameArm>,
    tab_id: &str,
    is_active: bool,
    pinned: bool,
    clicks: u32,
    x: f32,
    y: f32,
) -> bool {
    let prev = armed.take();
    if clicks != 2 || !is_active || pinned {
        return false;
    }
    let Some(prev) = prev else {
        return false;
    };
    prev.tab_id == tab_id && (x - prev.x).hypot(y - prev.y) <= RENAME_DBLCLICK_MAX_DIST
}

thread_local! {
    static TAB_REFS: RefCell<HashMap<String, (String, ElementRef)>> = RefCell::new(HashMap::new());
    static BAR_REFS: RefCell<HashMap<String, ElementRef>> = RefCell::new(HashMap::new());
    static DRAG_SNAP: RefCell<TabDragSnapshot> = RefCell::new(TabDragSnapshot::default());
    // Keep pre-threshold drag state out of reactive signals so on_press_down never rebuilds
    // the tab strip before mouse-up (which would swallow on_press on normal clicks).
    static PENDING_TAB_DRAG: RefCell<Option<TabDragState>> = const { RefCell::new(None) };
    static RENAME_ARM: RefCell<Option<TabRenameArm>> = const { RefCell::new(None) };
    static DRAG_SUPPRESS_PRESS: Cell<bool> = const { Cell::new(false) };
}

pub fn cancel_tab_drag(state: AppState) -> bool {
    let had_pending = PENDING_TAB_DRAG.with(|d| d.borrow_mut().take().is_some());
    RENAME_ARM.with(|a| *a.borrow_mut() = None);
    let had_active = state.tab_drag.get_untracked().is_some();
    if had_active {
        state.tab_drag.set(None);
    }
    had_pending || had_active
}

fn capture_drag_snapshot() {
    let bars: Vec<(String, ElementRef)> = BAR_REFS.with(|b| {
        b.borrow()
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect()
    });
    let pills: Vec<(String, String, ElementRef)> = TAB_REFS.with(|p| {
        p.borrow()
            .iter()
            .map(|(tid, (gid, r))| (gid.clone(), tid.clone(), *r))
            .collect()
    });
    spawn(async move {
        let mut snap = TabDragSnapshot::default();
        for (gid, r) in bars {
            if let Some(m) = r.measure().await {
                snap.bars.push((
                    gid,
                    m.page.x.0,
                    m.page.y.0,
                    m.frame.size.width.0,
                    m.frame.size.height.0,
                ));
            }
        }
        for (gid, tid, r) in pills {
            if let Some(m) = r.measure().await {
                snap.pills.push((
                    gid,
                    tid,
                    m.page.x.0,
                    m.page.y.0,
                    m.frame.size.width.0,
                    m.frame.size.height.0,
                ));
            }
        }
        DRAG_SNAP.with(|s| *s.borrow_mut() = snap);
    });
}

pub fn handle_tab_drag_move(state: AppState, x: f32, y: f32) {
    let mut drag = if let Some(active_drag) = state.tab_drag.get_untracked() {
        active_drag
    } else {
        let promoted = PENDING_TAB_DRAG.with(|slot| {
            let mut slot = slot.borrow_mut();
            let pending = slot.as_mut()?;
            pending.cur_x = x;
            pending.cur_y = y;
            if (x - pending.start_x).hypot(y - pending.start_y) >= 6.0 {
                let mut d = slot.take().unwrap();
                d.active = true;
                Some(d)
            } else {
                None
            }
        });
        let Some(d) = promoted else {
            return;
        };
        RENAME_ARM.with(|a| *a.borrow_mut() = None);
        d
    };
    drag.cur_x = x;
    drag.cur_y = y;

    let groups = state.groups.get_untracked();
    let all_tabs = state.tabs.get_untracked();
    let moving_pinned = all_tabs.iter().any(|t| t.id == drag.tab_id && t.pinned);

    let (drop_gid, drop_idx) = DRAG_SNAP.with(|s| {
        let snap = s.borrow();
        let target_bar = snap
            .bars
            .iter()
            .filter(|(_, bx, by, bw, bh)| {
                x >= bx - 24.0 && x <= bx + bw + 24.0 && y >= by - 36.0 && y <= by + bh + 44.0
            })
            .min_by(|a, b| {
                let da = (y - (a.2 + a.4 * 0.5)).abs() + (x - (a.1 + a.3 * 0.5)).abs() * 0.15;
                let db = (y - (b.2 + b.4 * 0.5)).abs() + (x - (b.1 + b.3 * 0.5)).abs() * 0.15;
                da.total_cmp(&db)
            })
            .map(|b| b.0.clone())
            .or_else(|| Some(drag.from_group_id.clone()));
        let Some(dg) = target_bar else {
            return (None, None);
        };
        let Some(g) = groups.iter().find(|g| g.id == dg) else {
            return (None, None);
        };
        let ordered_ids: Vec<&String> = g.tab_ids.iter().filter(|id| *id != &drag.tab_id).collect();
        let mut idx = ordered_ids.len();
        for (pos, tid) in ordered_ids.iter().enumerate() {
            if let Some((_, _, px, _, pw, _)) =
                snap.pills.iter().find(|(pg, pt, ..)| pg == &dg && pt == *tid)
                && x < px + pw * 0.5
            {
                idx = pos;
                break;
            }
        }
        let pinned_len = ordered_ids
            .iter()
            .filter(|id| all_tabs.iter().any(|t| &t.id == **id && t.pinned))
            .count();
        let clamped = if moving_pinned {
            idx.min(pinned_len)
        } else {
            idx.max(pinned_len).min(ordered_ids.len())
        };
        (Some(dg), Some(clamped))
    });

    if drag.drop_group_id != drop_gid || drag.drop_index != drop_idx {
        drag.drop_group_id = drop_gid;
        drag.drop_index = drop_idx;
        state.tab_drag.set(Some(drag));
    }
}

pub fn handle_tab_drag_up(state: AppState) {
    PENDING_TAB_DRAG.with(|slot| *slot.borrow_mut() = None);
    let Some(drag) = state.tab_drag.get_untracked() else {
        return;
    };
    state.tab_drag.set(None);
    if drag.active {
        DRAG_SUPPRESS_PRESS.with(|f| f.set(true));
        if let (Some(dg), Some(idx)) = (drag.drop_group_id, drag.drop_index) {
            state.move_tab(&drag.from_group_id, &drag.tab_id, &dg, idx);
        }
        spawn(async move {
            timer(std::time::Duration::from_millis(80)).await;
            DRAG_SUPPRESS_PRESS.with(|f| f.set(false));
        });
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Middle-truncate a long path so both the root prefix and the file name stay visible.
fn truncate_middle_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars || max_chars < 5 {
        return s.to_owned();
    }
    let keep_head = (max_chars - 1) / 3;
    let keep_tail = max_chars - 1 - keep_head;
    let head: String = s.chars().take(keep_head).collect();
    let tail: String = s.chars().skip(count - keep_tail).collect();
    format!("{head}…{tail}")
}

/// Concise tooltip detail for file-like tabs: project-relative path when possible.
fn tab_path_detail(state: AppState, project_id: &str, path: &str, title: &str) -> String {
    let rel = state
        .project_by_id(project_id)
        .map(|p| p.cwd)
        .filter(|cwd| !cwd.trim().is_empty())
        .map(|cwd| yard_backend::paths::relative_path_in_root(&cwd, path))
        .unwrap_or_else(|| yard_backend::paths::normalize_slashes(path));
    let rel = rel.trim();
    if rel.is_empty() || rel.eq_ignore_ascii_case(title) {
        String::new()
    } else {
        truncate_middle_chars(rel, 48)
    }
}

#[derive(Clone, PartialEq, Eq)]
struct LiveTabMeta {
    status: Option<AgentStatus>,
    display_title: String,
    tooltip_title: String,
    tooltip_detail: String,
    dirty: bool,
    pinned: bool,
    has_copy_target: bool,
}

fn resolve_tab_live_meta(state: AppState, tab: &TabItem) -> LiveTabMeta {
    let fresh = state
        .tabs
        .get()
        .into_iter()
        .find(|t| t.id == tab.id)
        .unwrap_or_else(|| tab.clone());
    let pinned = fresh.pinned;
    let named = fresh.named;
    let dirty = fresh.dirty;
    let has_copy_target = fresh.path.is_some() || fresh.hc_address.is_some();

    if fresh.kind != TabKind::Terminal {
        let title = fresh.title.clone();
        let detail = fresh
            .path
            .as_deref()
            .map(|p| tab_path_detail(state, &fresh.project_id, p, &title))
            .unwrap_or_default();
        return LiveTabMeta {
            status: None,
            display_title: title.clone(),
            tooltip_title: title,
            tooltip_detail: detail,
            dirty,
            pinned,
            has_copy_target,
        };
    }

    let snap = hc_hub().state.get();
    let agents = state.agents.get();
    let session_opt = fresh
        .live_session_id
        .as_deref()
        .and_then(|sid| hc_hub().existing_session(sid));
    let vt_title = session_opt
        .as_ref()
        .map(|s| s.live_title.get())
        .filter(|s| !s.is_empty());
    let term_rec = fresh
        .hc_address
        .as_deref()
        .and_then(|addr| {
            snap.terminals
                .iter()
                .find(|t| t.get("address").and_then(|v| v.as_str()) == Some(addr))
        });
    let ag = fresh
        .hc_address
        .as_deref()
        .and_then(|addr| agents.iter().find(|a| a.hc_address.as_deref() == Some(addr)));

    let status_app = term_rec.and_then(|t| yard_hc::status_str(t, "app"));
    let status_title = term_rec.and_then(|t| yard_hc::status_str(t, "title"));
    let hc_title = term_rec
        .and_then(|t| t.get("title"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let fg_name = term_rec.and_then(|t| {
        t.pointer("/foreground/name")
            .and_then(|v| v.as_str())
            .or_else(|| t.pointer("/foreground/argv/0").and_then(|v| v.as_str()))
            .or_else(|| t.get("foreground").and_then(|v| v.as_str()))
    });
    let prog = resolve_program(status_app, fg_name, None, fresh.shell.as_deref());
    let display_title = resolve_terminal_title(
        named,
        &fresh.title,
        status_title,
        vt_title.as_deref().or(hc_title),
        fresh.hc_address.as_deref(),
        Some(&prog.name),
        Some(&prog.key),
    );
    let has_status_report = term_rec
        .and_then(|t| yard_hc::status_word(&t["status"]))
        .is_some();
    let status = if has_status_report || prog.is_agent {
        ag.map(|a| a.status)
    } else {
        None
    };
    // Concise secondary line: only metadata that adds to the full title, with
    // the task capped so the bubble stays compact (the full task remains in the
    // Agents sidebar).
    let mut detail_parts: Vec<String> = Vec::new();
    if let Some(a) = ag {
        if let Some(st) = status {
            let st_word = match st {
                AgentStatus::Working => "working",
                AgentStatus::Blocked => "blocked",
                AgentStatus::Done => "done",
                AgentStatus::Idle => "idle",
            };
            let label = crate::state::i18n::status_label(state.locale.get(), st_word);
            if st == AgentStatus::Blocked
                && let Some(bk) = a.blocked_kind.as_deref()
            {
                detail_parts.push(format!("{label} ({bk})"));
            } else {
                detail_parts.push(label.to_owned());
            }
        }
        let task = a.task.trim();
        if !task.is_empty() && !task.eq_ignore_ascii_case(&display_title) {
            detail_parts.push(truncate_chars(task, 32));
        }
    }
    if !prog.name.trim().is_empty()
        && !prog.name.eq_ignore_ascii_case(&display_title)
        && !prog.name.eq_ignore_ascii_case("Program")
    {
        detail_parts.push(prog.name.clone());
    }
    if let Some(addr) = &fresh.hc_address {
        detail_parts.push(addr.clone());
    }
    LiveTabMeta {
        status,
        display_title: display_title.clone(),
        tooltip_title: display_title,
        tooltip_detail: detail_parts.join(" · "),
        dirty,
        pinned,
        has_copy_target,
    }
}

fn build_tab_context_menu(
    state: AppState,
    group_id: String,
    tab: TabItem,
    is_terminal: bool,
    can_close: bool,
) -> impl IntoElement {
    let tab_id = tab.id.clone();
    let meta = resolve_tab_live_meta(state, &tab);
    let pinned = meta.pinned;
    let has_copy_target = meta.has_copy_target;
    let display_title = meta.display_title;

    let groups = state.groups.get_untracked();
    let all_tabs = state.tabs.get_untracked();
    let g_ids = groups
        .iter()
        .find(|g| g.id == group_id)
        .map(|g| g.tab_ids.clone())
        .unwrap_or_default();
    let tab_of = |id: &str| all_tabs.iter().find(|t| t.id == id);
    let has_unpinned_others = g_ids
        .iter()
        .any(|id| id != &tab_id && !tab_of(id).is_some_and(|t| t.pinned));
    let has_unpinned_right = g_ids
        .iter()
        .position(|id| id == &tab_id)
        .is_some_and(|pos| g_ids[pos + 1..].iter().any(|id| !tab_of(id).is_some_and(|t| t.pinned)));
    let has_saved = g_ids
        .iter()
        .any(|id| tab_of(id).is_some_and(|t| !t.pinned && !t.dirty));
    let has_closable_all = g_ids
        .iter()
        .filter(|id| !tab_of(id).is_some_and(|t| t.pinned))
        .count()
        > usize::from(groups.len() == 1);

    let (g1, t1) = (group_id.clone(), tab_id.clone());
    let t_ren = tab_id.clone();
    let (g_dup, t_dup) = (group_id.clone(), tab_id.clone());
    let t_cp = tab_id.clone();
    let (g_sr, t_sr) = (group_id.clone(), tab_id.clone());
    let (g_sd, t_sd) = (group_id.clone(), tab_id.clone());
    let (g_cl, t_cl) = (group_id.clone(), tab_id.clone());
    let (g_co, t_co) = (group_id.clone(), tab_id.clone());
    let (g_cr, t_cr) = (group_id.clone(), tab_id.clone());
    let g_cs = group_id.clone();
    let g_ca = group_id;

    view()
        .flex_col()
        .gap(px(1.0))
        .child(glass_menu_item(
            state,
            Some(if pinned { IconName::PinOff } else { IconName::Pin }),
            state
                .t(if pinned {
                    "tab.menu.unpin"
                } else {
                    "tab.menu.pin"
                })
                .to_owned(),
            false,
            false,
            move || state.toggle_pin_tab(&g1, &t1),
        ))
        .child(glass_menu_item(
            state,
            Some(IconName::Edit),
            state.t("tab.menu.rename").to_owned(),
            false,
            false,
            move || state.begin_tab_rename(&t_ren, display_title.clone()),
        ))
        .child(glass_menu_item(
            state,
            Some(IconName::FilePlus),
            state.t("tab.menu.duplicate").to_owned(),
            false,
            false,
            move || state.duplicate_tab(&g_dup, &t_dup),
        ))
        .child(glass_menu_item(
            state,
            Some(IconName::Copy),
            state
                .t(if is_terminal {
                    "tab.menu.copyAddress"
                } else {
                    "tab.menu.copyPath"
                })
                .to_owned(),
            !has_copy_target,
            false,
            move || state.copy_tab_location(&t_cp),
        ))
        .child(glass_menu_separator(state))
        .child(glass_menu_item(
            state,
            Some(IconName::SplitH),
            state.t("tab.menu.splitRight").to_owned(),
            false,
            false,
            move || state.move_tab_to_split(&g_sr, &t_sr, SplitDir::Horizontal),
        ))
        .child(glass_menu_item(
            state,
            Some(IconName::SplitV),
            state.t("tab.menu.splitDown").to_owned(),
            false,
            false,
            move || state.move_tab_to_split(&g_sd, &t_sd, SplitDir::Vertical),
        ))
        .child(glass_menu_separator(state))
        .child(glass_menu_item(
            state,
            Some(IconName::Close),
            state.t("tab.menu.close").to_owned(),
            pinned || !can_close,
            false,
            move || state.close_tab_guarded(&g_cl, &t_cl, true),
        ))
        .child(glass_menu_item(
            state,
            Some(IconName::Minus),
            state.t("tab.menu.closeOthers").to_owned(),
            !has_unpinned_others,
            false,
            move || state.close_other_tabs(&g_co, &t_co),
        ))
        .child(glass_menu_item(
            state,
            Some(IconName::ChevronRight),
            state.t("tab.menu.closeRight").to_owned(),
            !has_unpinned_right,
            false,
            move || state.close_tabs_to_right(&g_cr, &t_cr),
        ))
        .child(glass_menu_item(
            state,
            Some(IconName::Check),
            state.t("tab.menu.closeSaved").to_owned(),
            !has_saved,
            false,
            move || state.close_saved_tabs(&g_cs),
        ))
        .child(glass_menu_item(
            state,
            Some(IconName::Trash),
            state.t("tab.menu.closeAll").to_owned(),
            !has_closable_all,
            has_closable_all,
            move || state.close_all_tabs(&g_ca),
        ))
}

#[derive(Clone, PartialEq, Eq)]
struct TabStripKey {
    tab_ids: Vec<String>,
    can_close: bool,
    drop_index: Option<usize>,
    moving_tid: Option<String>,
}

fn reveal_tab_in_scroll(
    scroll_ref: ElementRef,
    strip_ref: ElementRef,
    item_ref: ElementRef,
    animate: bool,
) {
    spawn(async move {
        let sf = scroll_ref.measure();
        let cf = strip_ref.measure();
        let item_f = item_ref.measure();
        let (Some(sm), Some(cm), Some(im)) = (sf.await, cf.await, item_f.await) else {
            return;
        };
        let view_w = sm.frame.size.width.0;
        let content_w = cm.frame.size.width.0;
        if view_w <= 1.0 || content_w <= view_w + 0.5 {
            return;
        }
        let max_x = (content_w - view_w).max(0.0);
        let cur_x = (sm.page.x.0 - cm.page.x.0).clamp(0.0, max_x);
        let tab_left = im.page.x.0 - cm.page.x.0;
        let tab_right = tab_left + im.frame.size.width.0;
        let pad = 10.0_f32;
        let target_x = if tab_left < cur_x + pad {
            (tab_left - pad).max(0.0)
        } else if tab_right > cur_x + view_w - pad {
            (tab_right - view_w + pad).min(max_x)
        } else {
            return;
        };
        if (target_x - cur_x).abs() > 0.5 {
            scroll_ref.scroll_to(point(px(target_x), px(0.0)), animate);
        }
    });
}

fn pane_tab_pill(
    state: AppState,
    tab_track: &SlidingPillTrack,
    group_id: String,
    tab: TabItem,
    can_close: bool,
) -> impl IntoElement {
    let hovered = signal(false);
    // Hovering the right-hand slot (status animation / dirty dot / close button)
    // is what swaps it for the close button; the pill's own hover does not.
    let slot_hovered = signal(false);
    let pill_ref = tab_track.register(tab.id.clone());
    let tab_track_bg = tab_track.clone();
    let tab_track_sh = tab_track.clone();
    TAB_REFS.with(|m| {
        m.borrow_mut()
            .insert(tab.id.clone(), (group_id.clone(), pill_ref));
    });

    let gid_act = group_id.clone();
    let tid_act = tab.id.clone();
    let is_active = computed(move || {
        state
            .groups
            .get()
            .iter()
            .any(|g| g.id == gid_act && g.active_tab_id == tid_act)
    });

    let gid_sel = group_id.clone();
    let tid_sel = tab.id.clone();
    let gid_down = group_id.clone();
    let tid_down = tab.id.clone();
    let gid_mid = group_id.clone();
    let tid_mid = tab.id.clone();
    let gid_menu = group_id.clone();
    let gid_cls = group_id.clone();
    let tid_cls = tab.id.clone();
    let tid_meta = tab.id.clone();
    let tid_drag = tab.id.clone();
    let tid_edit = tab.id.clone();
    let tab_base = tab.clone();
    let tab_press = tab.clone();
    let tab_menu = tab.clone();
    let meta_memo = computed(move || resolve_tab_live_meta(state, &tab_base));
    let proj = state.project_by_id(&tab.project_id);
    let is_terminal = tab.kind == TabKind::Terminal;
    let tab_kind = tab.kind;

    let pill = view()
        .role(AccessibilityRole::Button)
        .window_drag(false)
        .relative()
        .overflow_hidden()
        .h(px(25.0))
        .px(px(6.0))
        .rounded_full()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .flex_shrink_0()
        .bg(move || {
            let dragging_me = state
                .tab_drag
                .get()
                .is_some_and(|d| d.active && d.tab_id == tid_drag);
            if dragging_me {
                color_alpha(tok(state.appearance.get(), "primary"), 0.14)
            } else if is_active.get() {
                if tab_track_bg.ready_value() {
                    black_a(0.0)
                } else {
                    selected_pill_bg(state.appearance.get(), state.glass_on.get())
                }
            } else if hovered.get() {
                hover_surface_bg(state.appearance.get(), state.glass_on.get())
            } else {
                black_a(0.0)
            }
        })
        .opacity(move || {
            if state
                .tab_drag
                .get()
                .is_some_and(|d| d.active && d.tab_id == tab.id)
            {
                0.55
            } else {
                1.0_f32
            }
        })
        .child(shadow_overlay(999.0, move || {
            if is_active.get() && !tab_track_sh.ready_value() {
                selected_pill_shadow(state.appearance.get(), state.glass_on.get())
            } else {
                Vec::new()
            }
        }))
        .transition()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .active(|s| s.scale(0.955))
        .tooltip(glass_tooltip(state).child(dynamic(move || {
            let meta = meta_memo.get();
            let mut col = view().flex_col().gap(px(1.0)).min_w(px(0.0));
            let mut head = view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .min_w(px(0.0));
            if meta.pinned {
                head = head.child(
                    view()
                        .flex_shrink_0()
                        .pointer_events(PointerEvents::None)
                        .child(icon(IconName::Pin, 10.0, state.appearance, "primary")),
                );
            }
            if let Some(st) = meta.status {
                head = head.child(
                    view()
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded_full()
                        .flex_shrink_0()
                        .pointer_events(PointerEvents::None)
                        .bg(move || {
                            tok(state.appearance.get(), agent_color_name(st))
                        }),
                );
            }
            head = head.child(
                text(meta.tooltip_title)
                    .min_w(px(0.0))
                    .text_size(move || px(state.ui_small_px()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || tok(state.appearance.get(), "foreground"))
                    .number_of_lines(1)
                    .pointer_events(PointerEvents::None),
            );
            col = col.child(head);
            if !meta.tooltip_detail.is_empty() {
                col = col.child(
                    text(meta.tooltip_detail)
                        .text_size(move || px(state.ui_caption_px()))
                        .text_color(move || tok(state.appearance.get(), "fg-muted"))
                        .number_of_lines(2)
                        .pointer_events(PointerEvents::None),
                );
            }
            col.into_element()
        })))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .on_press_down(move |e: &PressEvent| {
            if state.tab_editing_id.get_untracked().as_deref() == Some(tid_down.as_str()) {
                return;
            }
            if e.clicks == 1 {
                DRAG_SUPPRESS_PRESS.with(|f| f.set(false));
                let pinned = meta_memo.get_untracked().pinned;
                let active_now = is_active.get_untracked();
                RENAME_ARM.with(|a| {
                    arm_rename_on_first_click(
                        &mut a.borrow_mut(),
                        &tid_down,
                        active_now,
                        pinned,
                        e.page_position.x.0,
                        e.page_position.y.0,
                    );
                });
                PENDING_TAB_DRAG.with(|slot| {
                    *slot.borrow_mut() = Some(TabDragState {
                        from_group_id: gid_down.clone(),
                        tab_id: tid_down.clone(),
                        start_x: e.page_position.x.0,
                        start_y: e.page_position.y.0,
                        cur_x: e.page_position.x.0,
                        cur_y: e.page_position.y.0,
                        active: false,
                        drop_group_id: None,
                        drop_index: None,
                    });
                });
                capture_drag_snapshot();
            } else {
                PENDING_TAB_DRAG.with(|slot| *slot.borrow_mut() = None);
            }
        })
        .on_mouse_up(move |e: &MouseEvent| {
            if e.button == Some(MouseButton::Middle) {
                PENDING_TAB_DRAG.with(|slot| *slot.borrow_mut() = None);
                RENAME_ARM.with(|a| *a.borrow_mut() = None);
                if state.tab_drag.get_untracked().is_some() {
                    state.tab_drag.set(None);
                }
                let pinned = state
                    .tab_by_id(&tid_mid)
                    .is_some_and(|t| t.pinned);
                if !pinned {
                    state.close_tab_guarded(&gid_mid, &tid_mid, true);
                }
            }
        })
        .on_press(move |e: &PressEvent| {
            if DRAG_SUPPRESS_PRESS.with(|f| f.replace(false)) {
                RENAME_ARM.with(|a| *a.borrow_mut() = None);
                return;
            }
            if state.tab_editing_id.get_untracked().as_deref() == Some(tid_sel.as_str()) {
                return;
            }
            if e.clicks == 2 {
                let meta = resolve_tab_live_meta(state, &tab_press);
                let active_now = is_active.get_untracked();
                let should_rename = RENAME_ARM.with(|a| {
                    should_trigger_rename_on_double_click(
                        &mut a.borrow_mut(),
                        &tid_sel,
                        active_now,
                        meta.pinned,
                        e.clicks,
                        e.page_position.x.0,
                        e.page_position.y.0,
                    )
                });
                if should_rename {
                    state.begin_tab_rename(&tid_sel, meta.display_title);
                    return;
                }
            }
            state.select_tab(&gid_sel, &tid_sel);
        })
        .when_some(proj, |v, p| {
            v.child(
                view()
                    .flex_shrink_0()
                    .pointer_events(PointerEvents::None)
                    .opacity(move || if is_active.get() { 1.0_f32 } else { 0.72_f32 })
                    .transition_opacity()
                    .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                    .child(project_badge(
                        p.code,
                        p.accent,
                        true,
                        state.appearance,
                        state.ui_font_size,
                    )),
            )
        })
        .child(dynamic(move || {
            let meta = meta_memo.get();
            let is_editing = state.tab_editing_id.get().as_deref() == Some(tid_edit.as_str());
            let mut row = view().flex_row().items_center().gap(px(5.0)).flex_shrink_0();

            // Leading icon (the agent status animation lives in the right-hand slot)
            if tab_kind == TabKind::Terminal {
                row = row.child(
                    view()
                        .flex_shrink_0()
                        .pointer_events(PointerEvents::None)
                        .opacity(move || if is_active.get() { 1.0_f32 } else { 0.68_f32 })
                        .transition_opacity()
                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                        .child(icon(
                            IconName::Terminal,
                            11.5,
                            state.appearance,
                            "foreground",
                        )),
                );
            } else if tab_kind == TabKind::Diff {
                row = row.child(
                    view()
                        .flex_shrink_0()
                        .pointer_events(PointerEvents::None)
                        .opacity(move || if is_active.get() { 1.0_f32 } else { 0.68_f32 })
                        .transition_opacity()
                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                        .child(icon(IconName::Diff, 11.5, state.appearance, "foreground")),
                );
            } else if tab_kind == TabKind::Extension {
                row = row.child(
                    view()
                        .flex_shrink_0()
                        .pointer_events(PointerEvents::None)
                        .opacity(move || if is_active.get() { 1.0_f32 } else { 0.68_f32 })
                        .transition_opacity()
                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                        .child(icon(IconName::Sparkles, 11.5, state.appearance, "foreground")),
                );
            } else if tab.is_hex {
                row = row.child(
                    view()
                        .flex_shrink_0()
                        .pointer_events(PointerEvents::None)
                        .opacity(move || if is_active.get() { 1.0_f32 } else { 0.68_f32 })
                        .transition_opacity()
                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                        .child(icon(IconName::Hex, 11.5, state.appearance, "foreground")),
                );
            } else {
                let path_str = tab.path.as_deref().unwrap_or(&tab.title).to_owned();
                let mono_tone = crate::ui::icons::file_icon_for_path(&path_str).1;
                row = row.child(
                    view()
                        .flex_shrink_0()
                        .pointer_events(PointerEvents::None)
                        .opacity(move || if is_active.get() { 1.0_f32 } else { 0.72_f32 })
                        .transition_opacity()
                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                        .child(crate::ui::file_icons::file_type_icon(
                            path_str,
                            13.0,
                            state.appearance,
                            state.file_icon_style,
                            mono_tone,
                            1.0,
                        )),
                );
            }

            if is_editing {
                let tid_sub = tid_meta.clone();
                let tid_blur = tid_meta.clone();
                row = row.child(
                    input()
                        .w(px(120.0))
                        .h(px(22.0))
                        .px(px(4.0))
                        .rounded(px(4.0))
                        .text_size(move || px(state.ui_small_px()))
                        .text_color(move || tok(state.appearance.get(), "foreground"))
                        .bg(move || {
                            if state.appearance.get() == AppearanceMode::Dark {
                                black_a(0.35)
                            } else {
                                slate_a(0.08)
                            }
                        })
                        .placeholder(move || state.t("tab.renamePlaceholder"))
                        .value(move || state.tab_editing_buf.get())
                        .auto_focus(true)
                        .on_change(move |v: &str| state.tab_editing_buf.set(v.to_owned()))
                        .on_submit(move |_: &str| {
                            state.commit_tab_rename(&tid_sub, false);
                        })
                        .on_blur(move || {
                            state.commit_tab_rename(&tid_blur, true);
                        })
                        .on_key_down(move |e: &KeyEvent| {
                            if e.key == "Escape" {
                                state.tab_editing_id.set(None);
                            }
                        }),
                );
            } else if meta.pinned {
                row = row.child(icon(IconName::Pin, 9.5, state.appearance, "primary"));
            } else {
                let shown_label = truncate_chars(&meta.display_title, 22);
                row = row.child(
                    text(shown_label)
                        .text_size(move || px(state.ui_text_px()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            if is_active.get() {
                                tok(state.appearance.get(), "foreground")
                            } else {
                                tok(state.appearance.get(), "fg-secondary")
                            }
                        })
                        .transition()
                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                        .number_of_lines(1)
                        .pointer_events(PointerEvents::None),
                );
            }

            // Right slot: agent activity animation / dirty dot at rest; hovering the
            // slot itself swaps it for the close button (X never shows by default).
            if !meta.pinned && !is_editing {
                let gid_c = gid_cls.clone();
                let tid_c = tid_cls.clone();
                let close_label = state.tf("pane.closeTab", &[("title", &meta.display_title)]);
                let mut slot = view()
                    .w(px(15.0))
                    .h(px(15.0))
                    .items_center()
                    .justify_center()
                    .relative()
                    .flex_shrink_0()
                    .on_mouse_enter(move |_: &MouseEvent| slot_hovered.set(true))
                    .on_mouse_leave(move |_: &MouseEvent| slot_hovered.set(false));
                let agent_status = if tab_kind == TabKind::Terminal {
                    meta.status
                } else {
                    None
                };
                if let Some(st) = agent_status {
                    slot = slot.child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .pointer_events(PointerEvents::None)
                            .opacity(move || {
                                if slot_hovered.get() && can_close { 0.0_f32 } else { 1.0_f32 }
                            })
                            .transition_opacity()
                            .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                            .child(status_dot_active(
                                st,
                                7.0,
                                state.agent_anim,
                                state.appearance,
                                state.motion_mode,
                                state.window_minimized,
                                move || !slot_hovered.get(),
                            )),
                    );
                } else if meta.dirty {
                    slot = slot.child(
                        view()
                            .w(px(5.5))
                            .h(px(5.5))
                            .rounded_full()
                            .pointer_events(PointerEvents::None)
                            .bg(move || tok(state.appearance.get(), "primary"))
                            .opacity(move || {
                                if slot_hovered.get() && can_close { 0.0_f32 } else { 1.0_f32 }
                            })
                            .transition_opacity()
                            .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS)),
                    );
                }
                if can_close {
                    slot = slot.child(
                        view()
                            .role(AccessibilityRole::Button)
                            .label(close_label)
                            .window_drag(false)
                            .absolute()
                            .inset_0()
                            .rounded_full()
                            .items_center()
                            .justify_center()
                            .opacity(move || if slot_hovered.get() { 1.0_f32 } else { 0.0_f32 })
                            .scale(move || if slot_hovered.get() { 1.0_f32 } else { 0.82_f32 })
                            .transition()
                            .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                            .hover(move |s| {
                                s.bg(hover_surface_bg(
                                    state.appearance.get_untracked(),
                                    state.glass_on.get_untracked(),
                                ))
                            })
                            .active(|s| s.scale(0.88))
                            .on_press_down(|_: &PressEvent| {
                                PENDING_TAB_DRAG.with(|slot| *slot.borrow_mut() = None);
                                RENAME_ARM.with(|a| *a.borrow_mut() = None);
                            })
                            .on_press(move || state.close_tab_guarded(&gid_c, &tid_c, true))
                            .child(icon(IconName::Close, 9.5, state.appearance, "fg-muted")),
                    );
                }
                row = row.child(slot);
            }

            row.into_element()
        }));

    view()
        .element_ref(&pill_ref)
        .flex_shrink_0()
        .child(glass_context_menu(
            state,
            212.0,
            pill,
            Some(move || {
                PENDING_TAB_DRAG.with(|slot| *slot.borrow_mut() = None);
                RENAME_ARM.with(|a| *a.borrow_mut() = None);
            }),
            move || {
                build_tab_context_menu(
                    state,
                    gid_menu.clone(),
                    tab_menu.clone(),
                    is_terminal,
                    can_close,
                )
                .into_element()
            },
        ))
}

fn top_bar_icon_btn(
    state: AppState,
    ico: IconName,
    icon_size: f32,
    label_key: &'static str,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let hovered = signal(false);
    view()
        .role(AccessibilityRole::Button)
        .label(move || state.t(label_key))
        .window_drag(false)
        .w(px(24.0))
        .h(px(24.0))
        .rounded_full()
        .relative()
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .bg(move || {
            if hovered.get() {
                glass_hover_pill_bg(state.appearance.get(), state.glass_on.get())
            } else {
                black_a(0.0)
            }
        })
        .transition()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .active(|s| s.scale(0.90))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .on_press(move || on_press())
        .child(shadow_overlay(999.0, move || {
            if hovered.get() {
                glass_hover_pill_shadow(state.appearance.get(), state.glass_on.get())
            } else {
                Vec::new()
            }
        }))
        .child(
            view()
                .w(px(icon_size))
                .h(px(icon_size))
                .items_center()
                .justify_center()
                .pointer_events(PointerEvents::None)
                .child(
                    image(move || {
                        let tone = if hovered.get() {
                            "foreground"
                        } else {
                            "fg-secondary"
                        };
                        icon_uri(ico, &tok_hex(state.appearance.get(), tone), 1.75)
                    })
                    .w(px(icon_size))
                    .h(px(icon_size)),
                ),
        )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PaneFlex {
    Full,
    First,
    Second,
}

fn pane_island(
    state: AppState,
    group_id: String,
    is_top_row: bool,
    show_sidebar_toggle: bool,
    show_window_controls: bool,
    flex: PaneFlex,
) -> impl IntoElement {
    let gid = group_id;
    let gid_press = gid.clone();
    let gid_focus = gid.clone();
    let gid_new = gid.clone();
    let gid_tabs = gid.clone();
    let gid_bar = gid.clone();
    let gid_bar_hl = gid.clone();
    let gid_ovf = gid.clone();
    let bar_ref = element_ref();
    BAR_REFS.with(|m| {
        m.borrow_mut().insert(gid_bar.clone(), bar_ref);
    });
    let header_h = if is_top_row { TOP_BAR_H } else { 30.0_f32 };
    let win_controls_here = show_window_controls && !cfg!(target_os = "macos");
    let island_h = signal(720.0_f32);
    let tab_scroll_ref = element_ref();
    let tab_track = SlidingPillTrack::new(state, 0.0);
    let last_revealed_tid: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let gid_tabs_key = gid_tabs.clone();
    let strip_key = computed(move || {
        let all_groups = state.groups.get();
        let Some(cur_g) = all_groups.iter().find(|g| g.id == gid_tabs_key) else {
            return None;
        };
        let all_tabs = state.tabs.get();
        let tab_ids: Vec<String> = cur_g
            .tab_ids
            .iter()
            .filter(|tid| all_tabs.iter().any(|x| &x.id == *tid))
            .cloned()
            .collect();
        let can_close = tab_ids.len() > 1 || all_groups.len() > 1;
        let drag_info = state.tab_drag.get();
        let drop_index = drag_info.as_ref().and_then(|d| {
            if d.active && d.drop_group_id.as_deref() == Some(gid_tabs_key.as_str()) {
                d.drop_index
            } else {
                None
            }
        });
        let moving_tid = drag_info.as_ref().map(|d| d.tab_id.clone());
        Some(TabStripKey {
            tab_ids,
            can_close,
            drop_index,
            moving_tid,
        })
    });
    let strip_ref_reveal = *tab_track.container_ref();
    {
        let gid_track = gid.clone();
        let tt = tab_track.clone();
        let last_revealed = last_revealed_tid.clone();
        effect(move || {
            let dragging = state.tab_drag.get().is_some_and(|d| d.active);
            let cur_g = state.groups.get().into_iter().find(|g| g.id == gid_track);
            let active_tid = cur_g.as_ref().map(|g| g.active_tab_id.clone());
            let _count = cur_g.as_ref().map(|g| g.tab_ids.len()).unwrap_or(0);
            let _titles: usize = state
                .tabs
                .get()
                .iter()
                .map(|t| t.title.len() + usize::from(t.dirty) + usize::from(t.pinned))
                .sum();
            let _editing = state.tab_editing_id.get().is_some();
            if let Some(ref g) = cur_g {
                tt.retain_keys(&g.tab_ids);
            }
            if dragging {
                tt.move_to(None, false);
                return;
            }
            let mode = state.motion_mode.get_untracked();
            tt.move_to(active_tid.clone(), true);
            if let Some(ref tid) = active_tid
                && last_revealed.borrow().as_deref() != Some(tid.as_str())
                && let Some(item_ref) = TAB_REFS.with(|m| {
                    m.borrow()
                        .get(tid)
                        .filter(|(g, _)| g == &gid_track)
                        .map(|(_, r)| *r)
                })
            {
                *last_revealed.borrow_mut() = Some(tid.clone());
                reveal_tab_in_scroll(
                    tab_scroll_ref,
                    strip_ref_reveal,
                    item_ref,
                    motion_enabled(mode),
                );
            }
        });
    }

    let tab_bar = view()
        .element_ref(&bar_ref)
        .h(px(header_h))
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .bg(move || {
            let over_me = state.tab_drag.get().is_some_and(|d| {
                d.active
                    && d.from_group_id != gid_bar_hl
                    && d.drop_group_id.as_deref() == Some(gid_bar_hl.as_str())
            });
            if over_me {
                color_alpha(tok(state.appearance.get(), "primary"), 0.10)
            } else {
                black_a(0.0)
            }
        })
        .when(!is_top_row, |v| {
            v.pl(px(8.0)).pr(px(8.0)).border_b_1().border_color(move || {
                if state.appearance.get() == AppearanceMode::Dark {
                    white_a(0.06)
                } else {
                    slate_a(0.065)
                }
            })
        })
        .window_drag(is_top_row)
        // Pinned sidebar toggle when collapsed
        .when(show_sidebar_toggle, |v| {
            v.child(
                view()
                    .mr(px(6.0))
                    .flex_shrink_0()
                    .child(top_bar_icon_btn(
                        state,
                        IconName::Sidebar,
                        13.5,
                        "sidebar.show",
                        move || state.sidebar_open.set(true),
                    )),
            )
        })
        // Scrollable tab strip + '+' + draggable spacer
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex_row()
                .items_center()
                .overflow_hidden()
                .child(
                    scroll()
                        .element_ref(&tab_scroll_ref)
                        .horizontal()
                        .scrollbar(nsh_core::ScrollbarSetting::Hidden)
                        .min_w(px(0.0))
                        .flex_shrink_1()
                        .overflow_hidden()
                        .h_full()
                        .window_drag(false)
                        .child(
                            view()
                                .h_full()
                                .flex_row()
                                .items_center()
                                .flex_shrink_0()
                                .window_drag(false)
                                .child({
                                    let tt_dyn = tab_track.clone();
                                    let last_revealed_dyn = last_revealed_tid.clone();
                                    view()
                                        .element_ref(tab_track.container_ref())
                                        .relative()
                                        .h(px(25.0))
                                        .flex_row()
                                        .items_center()
                                        .rounded_full()
                                        .flex_shrink_0()
                                        .window_drag(false)
                                        .bg(move || {
                                            if is_top_row
                                                && strip_key
                                                    .get()
                                                    .is_some_and(|k| k.tab_ids.len() > 1)
                                            {
                                                if state.appearance.get() == AppearanceMode::Dark {
                                                    white_a(0.055)
                                                } else {
                                                    slate_a(0.055)
                                                }
                                            } else {
                                                black_a(0.0)
                                            }
                                        })
                                        .child(tab_track.indicator())
                                        .child(dynamic(move || {
                                            let Some(key) = strip_key.get() else {
                                                return view().into_element();
                                            };
                                            let all_tabs = state.tabs.get_untracked();
                                            let drop_idx_here = key.drop_index;
                                            let moving_tid = key.moving_tid.as_deref();
                                            // Refresh this group's measured pill registry on structural rebuild.
                                            TAB_REFS.with(|m| {
                                                m.borrow_mut().retain(|_, (g, _)| g != &gid_tabs);
                                            });
                                            let drop_bar = move || {
                                                view()
                                                    .w(px(2.0))
                                                    .h(px(18.0))
                                                    .rounded_full()
                                                    .flex_shrink_0()
                                                    .bg(move || {
                                                        tok(state.appearance.get(), "primary")
                                                    })
                                            };
                                            let mut row = view()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(4.0))
                                                .flex_shrink_0()
                                                .window_drag(false);
                                            let mut non_drag_pos = 0usize;
                                            for tid in &key.tab_ids {
                                                let Some(t) =
                                                    all_tabs.iter().find(|x| &x.id == tid)
                                                else {
                                                    continue;
                                                };
                                                let is_moving =
                                                    moving_tid == Some(t.id.as_str());
                                                if !is_moving && drop_idx_here == Some(non_drag_pos)
                                                {
                                                    row = row.child(drop_bar());
                                                }
                                                row = row.child(pane_tab_pill(
                                                    state,
                                                    &tt_dyn,
                                                    gid_tabs.clone(),
                                                    t.clone(),
                                                    key.can_close,
                                                ));
                                                if !is_moving {
                                                    non_drag_pos += 1;
                                                }
                                            }
                                            if drop_idx_here == Some(non_drag_pos) {
                                                row = row.child(drop_bar());
                                            }
                                            // Ensure newly mounted or reordered active tab glides and scrolls into view.
                                            let dragging = state
                                                .tab_drag
                                                .get_untracked()
                                                .is_some_and(|d| d.active);
                                            if !dragging {
                                                let cur_active = state
                                                    .groups
                                                    .get_untracked()
                                                    .into_iter()
                                                    .find(|g| g.id == gid_tabs)
                                                    .map(|g| g.active_tab_id);
                                                tt_dyn.move_to(cur_active.clone(), true);
                                                if let Some(ref tid) = cur_active
                                                    && last_revealed_dyn.borrow().as_deref()
                                                        != Some(tid.as_str())
                                                    && let Some(item_ref) = TAB_REFS.with(|m| {
                                                        m.borrow()
                                                            .get(tid)
                                                            .filter(|(g, _)| g == &gid_tabs)
                                                            .map(|(_, r)| *r)
                                                    })
                                                {
                                                    *last_revealed_dyn.borrow_mut() =
                                                        Some(tid.clone());
                                                    let mode = state.motion_mode.get_untracked();
                                                    reveal_tab_in_scroll(
                                                        tab_scroll_ref,
                                                        strip_ref_reveal,
                                                        item_ref,
                                                        motion_enabled(mode),
                                                    );
                                                }
                                            }
                                            row.into_element()
                                        }))
                                }),
                        ),
                )
                .child({
                    let plus_hover = signal(false);
                    let gid_menu = gid_new.clone();
                    let gid_probe = gid_new.clone();
                    let trigger = view()
                        .role(AccessibilityRole::Button)
                        .label(move || state.t("pane.newTerminal"))
                        .window_drag(false)
                        .w(px(24.0))
                        .h(px(24.0))
                        .ml(px(4.0))
                        .rounded_full()
                        .relative()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .bg(move || {
                            if plus_hover.get() {
                                glass_hover_pill_bg(state.appearance.get(), state.glass_on.get())
                            } else {
                                black_a(0.0)
                            }
                        })
                        .transition()
                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                        .active(|s| s.scale(0.90))
                        .on_mouse_enter(move |_: &MouseEvent| plus_hover.set(true))
                        .on_mouse_leave(move |_: &MouseEvent| plus_hover.set(false))
                        .child(shadow_overlay(999.0, move || {
                            if plus_hover.get() {
                                glass_hover_pill_shadow(state.appearance.get(), state.glass_on.get())
                            } else {
                                Vec::new()
                            }
                        }))
                        .child(icon(IconName::Plus, 12.0, state.appearance, "fg-secondary"));

                    let host_for_group = move |gid: &str| -> (Option<String>, String, Option<String>) {
                        let pid = state
                            .groups
                            .get_untracked()
                            .into_iter()
                            .find(|g| g.id == gid)
                            .and_then(|g| {
                                state
                                    .tabs
                                    .get_untracked()
                                    .into_iter()
                                    .find(|t| t.id == g.active_tab_id)
                                    .map(|t| t.project_id)
                            })
                            .unwrap_or_else(|| state.active_project_id.get_untracked());
                        if let Some(proj) = state.project_by_id(&pid) {
                            let remote = if proj.host_id == "local" {
                                None
                            } else {
                                Some(proj.host_id.clone())
                            };
                            let label = if proj.host_id == "local" {
                                "本机".to_owned()
                            } else {
                                state.host_display_name(&proj.host_id)
                            };
                            (remote, label, Some(proj.id))
                        } else {
                            (None, "本机".to_owned(), None)
                        }
                    };

                    glass_dropdown_menu_on_open(
                        state,
                        236.0,
                        Placement::Bottom,
                        Align::End,
                        false,
                        trigger,
                        move || {
                            let (remote, _, _) = host_for_group(&gid_probe);
                            state.probe_agents_for_host(remote);
                        },
                        move || {
                            let (remote, host_label, pid_opt) = host_for_group(&gid_menu);
                            let cache_key = remote.clone().unwrap_or_else(|| "local".to_owned());
                            let detected = state
                                .detected_agents_by_host
                                .get()
                                .get(&cache_key)
                                .cloned();
                            let probing = state.agents_probing_host.get().as_deref()
                                == Some(cache_key.as_str());
                            let probe_err = state
                                .agents_probe_error_by_host
                                .get()
                                .get(&cache_key)
                                .cloned();

                            let (installed, uninstalled): (
                                Vec<yard_core::programs::DetectedAgent>,
                                Vec<yard_core::programs::DetectedAgent>,
                            ) = match detected {
                                Some(list) => list.into_iter().partition(|a| a.installed),
                                None => (Vec::new(), Vec::new()),
                            };
                            let mut choices: Vec<yard_core::programs::DetectedAgent> =
                                installed.clone();
                            if probe_err.is_none() {
                                choices.extend(uninstalled.into_iter().take(2));
                            }

                            let monogram_for = |key: &str, name: &str| -> String {
                                match key {
                                    "claude" => "C".to_owned(),
                                    "codex" => "X".to_owned(),
                                    "pi" => "π".to_owned(),
                                    "opencode" => ">_".to_owned(),
                                    "antigravity" => "A".to_owned(),
                                    "gemini" => "✦".to_owned(),
                                    "cursor" => "⌘".to_owned(),
                                    "copilot" => "⊕".to_owned(),
                                    _ => name
                                        .chars()
                                        .find(|c| c.is_alphanumeric())
                                        .map(|c| c.to_ascii_uppercase().to_string())
                                        .unwrap_or_else(|| "●".to_owned()),
                                }
                            };

                            let gid_shell = gid_menu.clone();
                            let pid_shell = pid_opt.clone();
                            let mut col = view().flex_col().gap(px(1.0)).child(glass_menu_item(
                                state,
                                Some(IconName::Terminal),
                                state.t("launcher.terminal").to_owned(),
                                false,
                                false,
                                move || {
                                    state.new_terminal_tab(
                                        Some(&gid_shell),
                                        pid_shell.as_deref(),
                                    )
                                },
                            ));

                            col = col
                                .child(glass_menu_separator(state))
                                .child(glass_menu_section_label(
                                    state,
                                    format!("{} · {host_label}", state.t("launcher.startAgent")),
                                ));

                            for (idx, a) in choices.iter().enumerate() {
                                let hint = if a.installed {
                                    if idx < 9 {
                                        Some((idx + 1).to_string())
                                    } else {
                                        None
                                    }
                                } else {
                                    Some(state.t("launcher.notInstalled").to_owned())
                                };
                                let gid_a = gid_menu.clone();
                                let pid_a = pid_opt.clone();
                                let title_a = a.name.clone();
                                let argv_a = a.run.clone();
                                let mono = monogram_for(&a.key, &a.name);
                                col = col.child(glass_menu_agent_item(
                                    state,
                                    mono,
                                    a.tile.clone(),
                                    a.color.clone(),
                                    a.name.clone(),
                                    hint,
                                    !a.installed,
                                    move || {
                                        state.new_agent_tab(
                                            Some(&gid_a),
                                            pid_a.as_deref(),
                                            &title_a,
                                            argv_a.clone(),
                                        )
                                    },
                                ));
                            }

                            if choices.is_empty() || probe_err.is_some() {
                                let msg = if probing {
                                    state.t("launcher.checking").to_owned()
                                } else if probe_err.is_some() {
                                    state.t("launcher.probeFailed").to_owned()
                                } else {
                                    state.t("launcher.noneInstalled").to_owned()
                                };
                                col = col.child(
                                    view()
                                        .px(px(8.0))
                                        .py(px(5.0))
                                        .child(
                                            text(msg)
                                                .text_size(move || px(state.ui_small_px()))
                                                .text_color(move || {
                                                    tok(state.appearance.get(), "fg-muted")
                                                }),
                                        ),
                                );
                            }
                            if probe_err.is_some() {
                                let remote_re = remote.clone();
                                col = col.child(glass_menu_item(
                                    state,
                                    Some(IconName::Refresh),
                                    state.t("launcher.refresh").to_owned(),
                                    false,
                                    false,
                                    move || state.probe_agents_for_host(remote_re.clone()),
                                ));
                            }

                            let plugin_panels = crate::native::ext_bridge::panels().get();
                            if !plugin_panels.is_empty() {
                                col = col
                                    .child(glass_menu_separator(state))
                                    .child(glass_menu_section_label(
                                        state,
                                        state.t("launcher.extensions").to_owned(),
                                    ));
                                for panel in plugin_panels {
                                    let gid_p = gid_menu.clone();
                                    let pid_p = pid_opt.clone();
                                    let ext_id = panel.ext_id.clone();
                                    let panel_id = panel.panel_id.clone();
                                    let title = panel.title.clone();
                                    col = col.child(glass_menu_item(
                                        state,
                                        Some(IconName::Sparkles),
                                        panel.title.clone(),
                                        false,
                                        false,
                                        move || {
                                            state.open_extension_panel(
                                                Some(&gid_p),
                                                pid_p.as_deref(),
                                                &ext_id,
                                                &panel_id,
                                                &title,
                                            );
                                        },
                                    ));
                                }
                            }

                            let gid_kb = gid_menu.clone();
                            let pid_kb = pid_opt.clone();
                            let installed_kb = installed;
                            col.on_key_down(move |e: &KeyEvent| {
                                if e.modifiers.ctrl || e.modifiers.cmd || e.modifiers.alt {
                                    return;
                                }
                                let k = e.key.as_str();
                                if k.len() == 1
                                    && let Some(d) = k.chars().next().and_then(|c| c.to_digit(10))
                                    && (1..=9).contains(&d)
                                    && let Some(agent) = installed_kb.get((d - 1) as usize)
                                {
                                    state.new_agent_tab(
                                        Some(&gid_kb),
                                        pid_kb.as_deref(),
                                        &agent.name,
                                        agent.run.clone(),
                                    );
                                }
                            })
                            .into_element()
                        },
                    )
                })
                .child({
                    let ovf_hover = signal(false);
                    let trigger = view()
                        .role(AccessibilityRole::Button)
                        .label(move || state.t("tab.overflow"))
                        .window_drag(false)
                        .w(px(22.0))
                        .h(px(24.0))
                        .ml(px(1.0))
                        .rounded_full()
                        .relative()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .bg(move || {
                            if ovf_hover.get() {
                                glass_hover_pill_bg(state.appearance.get(), state.glass_on.get())
                            } else {
                                black_a(0.0)
                            }
                        })
                        .transition()
                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                        .active(|s| s.scale(0.90))
                        .on_mouse_enter(move |_: &MouseEvent| ovf_hover.set(true))
                        .on_mouse_leave(move |_: &MouseEvent| ovf_hover.set(false))
                        .child(shadow_overlay(999.0, move || {
                            if ovf_hover.get() {
                                glass_hover_pill_shadow(state.appearance.get(), state.glass_on.get())
                            } else {
                                Vec::new()
                            }
                        }))
                        .child(icon(IconName::ChevronDown, 11.0, state.appearance, "fg-secondary"));

                    glass_dropdown_menu(
                        state,
                        240.0,
                        Placement::Bottom,
                        Align::End,
                        false,
                        trigger,
                        move || {
                            let all_groups = state.groups.get_untracked();
                            let Some(g) = all_groups.iter().find(|g| g.id == gid_ovf) else {
                                return view().into_element();
                            };
                            let all_tabs = state.tabs.get_untracked();
                            let agents = state.agents.get_untracked();
                            let mut col = view().flex_col().gap(px(1.0));
                            for tid in &g.tab_ids {
                                let Some(t) = all_tabs.iter().find(|x| &x.id == tid) else {
                                    continue;
                                };
                                let proj_code = state
                                    .project_by_id(&t.project_id)
                                    .map(|p| p.code)
                                    .unwrap_or_default();
                                let st_tag = t
                                    .hc_address
                                    .as_deref()
                                    .and_then(|addr| {
                                        agents
                                            .iter()
                                            .find(|a| a.hc_address.as_deref() == Some(addr))
                                    })
                                    .map(|a| match a.status {
                                        AgentStatus::Blocked => "[!] ",
                                        AgentStatus::Working => "[~] ",
                                        AgentStatus::Done => "[✓] ",
                                        AgentStatus::Idle => "",
                                    })
                                    .unwrap_or("");
                                let dirty_tag = if t.dirty { " •" } else { "" };
                                let trailing = match (proj_code.is_empty(), t.pinned) {
                                    (true, true) => Some("★".to_owned()),
                                    (true, false) => None,
                                    (false, true) => Some(format!("{proj_code} ★")),
                                    (false, false) => Some(proj_code),
                                };
                                let label = format!("{st_tag}{}{dirty_tag}", t.title);
                                let checked = t.id == g.active_tab_id;
                                let g_sel = g.id.clone();
                                let t_sel = t.id.clone();
                                col = col.child(glass_menu_item_checked(
                                    state,
                                    checked,
                                    label,
                                    trailing,
                                    move || state.select_tab(&g_sel, &t_sel),
                                ));
                            }
                            col.into_element()
                        },
                    )
                })
                .child(view().flex_1().min_w(px(8.0)).h_full().window_drag(is_top_row)),
        )
        // Split buttons
        .child(
            view()
                .h_full()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .pr(px(4.0))
                .flex_shrink_0()
                .window_drag(false)
                .child(top_bar_icon_btn(
                    state,
                    IconName::SplitH,
                    13.0,
                    "pane.splitH",
                    move || state.toggle_split(SplitDir::Horizontal),
                ))
                .child(top_bar_icon_btn(
                    state,
                    IconName::SplitV,
                    13.0,
                    "pane.splitV",
                    move || state.toggle_split(SplitDir::Vertical),
                )),
        )
        .when(win_controls_here, |v| {
            v.child(window_controls(
                state.window_maximized,
                header_h,
                state.appearance,
                state.glass_on,
                state.motion_mode,
            ))
        });

    let gid_body = gid.clone();
    let gid_find = gid.clone();
    let displayed_find: Signal<Option<TabItem>> = signal(None);
    let find_progress = animated_value(0.0);
    let find_scale = find_progress.interpolate(&[0.0, 1.0], &[0.94, 1.0]);
    let find_ty = find_progress.interpolate(&[0.0, 1.0], &[-6.0, 0.0]);
    let find_gen = std::rc::Rc::new(Cell::new(0u64));
    {
        let gf = gid_find.clone();
        let fp = find_progress.clone();
        let fg = find_gen.clone();
        effect(move || {
            let show = state.find_open.get() && state.active_group_id.get() == gf;
            let cur_tab = if show {
                state
                    .groups
                    .get()
                    .into_iter()
                    .find(|g| g.id == gf)
                    .and_then(|g| {
                        state
                            .tabs
                            .get()
                            .into_iter()
                            .find(|t| t.id == g.active_tab_id)
                    })
                    .filter(|t| {
                        let p = t.path.as_deref().unwrap_or(&t.title);
                        !(t.is_image
                            || t.is_pdf
                            || t.is_hex
                            || (t.kind == TabKind::Editor
                                && ((is_svg_path(p) && t.image_mode == ImageMode::Preview)
                                    || (is_tabular_path(p) && t.view_mode == FileViewMode::Preview)
                                    || (is_markdown_path(p) && t.md_mode == MarkdownMode::Reader))))
                    })
            } else {
                None
            };
            let g = fg.get().wrapping_add(1);
            fg.set(g);
            let mode = state.motion_mode.get_untracked();
            let anim = motion_enabled(mode);
            let gen_ref = fg.clone();
            let hp = fp.clone();
            spawn(async move {
                if gen_ref.get() != g {
                    return;
                }
                match cur_tab {
                    Some(t) => {
                        let was_hidden = displayed_find.get_untracked().is_none();
                        displayed_find.set(Some(t));
                        if anim {
                            if was_hidden {
                                hp.set(0.0);
                            }
                            hp.spring(1.0, spring_for(mode, "snappy"));
                        } else {
                            hp.set(1.0);
                        }
                    }
                    None => {
                        if displayed_find.get_untracked().is_none() {
                            hp.set(0.0);
                            return;
                        }
                        if anim {
                            let _ = hp.spring(0.0, spring_for(mode, "snappy")).await;
                            if gen_ref.get() == g {
                                displayed_find.set(None);
                            }
                        } else {
                            hp.set(0.0);
                            displayed_find.set(None);
                        }
                    }
                }
            });
        });
    }

    let body = view()
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .relative()
        .flex_col()
        .child(dynamic(move || {
            let Some(cur_tab) = displayed_find.get() else {
                return view().into_element();
            };
            view()
                .absolute()
                .inset_0()
                .z_index(20)
                .pointer_events(move || {
                    if state.find_open.get() {
                        PointerEvents::BoxNone
                    } else {
                        PointerEvents::None
                    }
                })
                .bind_opacity(&find_progress)
                .bind_scale(&find_scale)
                .bind_translate_y(&find_ty)
                .child(find_pill(state, Some(cur_tab)))
                .into_element()
        }))
        .child({
            let gid_body_term = gid_body.clone();
            let active_tid_memo = computed(move || {
                state
                    .groups
                    .get()
                    .into_iter()
                    .find(|g| g.id == gid_body)
                    .map(|g| g.active_tab_id)
            });
            dynamic(move || {
                let Some(tid) = active_tid_memo.get() else {
                    return view().flex_1().into_element();
                };
                let Some(tab) = state.tabs.get_untracked().into_iter().find(|t| t.id == tid) else {
                    return view().flex_1().into_element();
                };
                match tab.kind {
                    TabKind::Editor => editor_body_wrapper(state, tab).into_element(),
                    TabKind::Diff => diff_pane(state, tab).into_element(),
                    TabKind::Extension => {
                        extension_pane(state, gid_body_term.clone(), tab).into_element()
                    }
                    TabKind::Terminal => {
                        live_terminal_pane(state, gid_body_term.clone(), tab).into_element()
                    }
                }
            })
        });

    let mut outer = if is_top_row {
        view()
            .flex_col()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .on_press(move || state.select_group(&gid_press))
            .child(tab_bar)
            .child(
                view()
                    .flex_1()
                    .rounded(px(10.0))
                    .border_curve(BorderCurve::Continuous)
                    .flex_col()
                    .relative()
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .child(card_surface_layer_curved(
                        10.0,
                        BorderCurve::Continuous,
                        {
                            let gf = gid_focus.clone();
                            move || {
                                pane_bg(state.appearance.get(), state.active_group_id.get() == gf)
                            }
                        },
                        {
                            let gf = gid_focus.clone();
                            move || {
                                let focused = state.active_group_id.get() == gf;
                                let mut edge = pane_glass_edge(state.appearance.get(), focused);
                                if island_h.get() > 160.0 && focused {
                                    edge.push(sh(0.0, 0.0, 0.0, 0.5, white_a(0.04), true));
                                }
                                edge
                            }
                        },
                    ))
                    .on_layout(move |b: &Bounds<Points>| {
                        let h = b.size.height.0;
                        if h > 4.0 && (h - island_h.get_untracked()).abs() > 2.0 {
                            island_h.set(h);
                        }
                    })
                    .child(
                        view()
                            .flex_1()
                            .min_h(px(0.0))
                            .min_w(px(0.0))
                            .rounded(px(10.0))
                            .overflow_hidden()
                            .flex_col()
                            .child(body),
                    ),
            )
    } else {
        view()
            .rounded(px(10.0))
            .border_curve(BorderCurve::Continuous)
            .flex_col()
            .relative()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .child(card_surface_layer_curved(
                10.0,
                BorderCurve::Continuous,
                {
                    let gf = gid_focus.clone();
                    move || pane_bg(state.appearance.get(), state.active_group_id.get() == gf)
                },
                {
                    let gf = gid_focus;
                    move || {
                        pane_glass_edge(
                            state.appearance.get(),
                            state.active_group_id.get() == gf,
                        )
                    }
                },
            ))
            .on_press(move || state.select_group(&gid_press))
            .child(
                view()
                    .flex_1()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .rounded(px(10.0))
                    .overflow_hidden()
                    .flex_col()
                    .child(tab_bar)
                    .child(body),
            )
    };

    outer = match flex {
        PaneFlex::Full => outer.flex_1(),
        PaneFlex::First => outer
            .flex_grow(move || state.resize.split_ratio.get())
            .flex_shrink(1.0),
        PaneFlex::Second => outer
            .flex_grow(move || 1.0 - state.resize.split_ratio.get())
            .flex_shrink(1.0),
    };
    outer
}

pub fn content_area(state: AppState) -> impl IntoElement {
    let box_w = signal(960.0_f32);
    let box_h = signal(720.0_f32);
    let area_ref = element_ref();
    let prev_topo = std::rc::Rc::new(Cell::new((
        state.groups.get_untracked().len(),
        state.split_dir.get_untracked(),
    )));
    {
        let prev_topo = prev_topo.clone();
        effect(move || {
            let topo = (state.groups.get().len(), state.split_dir.get());
            if topo != prev_topo.get() {
                prev_topo.set(topo);
                animate_panel_scoped(&area_ref, state.motion_mode.get_untracked());
            }
        });
    }
    effect(move || {
        let is_ext = state
            .active_tab
            .get()
            .is_some_and(|t| t.kind == TabKind::Extension);
        if !is_ext {
            spawn(async move {
                crate::native::ext_bridge::set_slot(None);
            });
        }
    });

    let layout_key = computed(move || {
        let group_ids: Vec<String> = state.groups.get().into_iter().map(|g| g.id).collect();
        let split_dir = if group_ids.len() > 1 {
            Some(state.split_dir.get())
        } else {
            None
        };
        (
            group_ids,
            split_dir,
            state.sidebar_open.get(),
            !state.agents_dock_right.get(),
        )
    });

    view()
        .element_ref(&area_ref)
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .on_layout(move |b: &Bounds<Points>| {
            let w = b.size.width.0;
            let h = b.size.height.0;
            if (w - box_w.get_untracked()).abs() > 0.5 {
                box_w.set(w);
            }
            if (h - box_h.get_untracked()).abs() > 0.5 {
                box_h.set(h);
            }
        })
        .child(dynamic(move || {
            let (group_ids, split_dir, sb_open, need_win_controls) = layout_key.get();
            if group_ids.is_empty() {
                return view().flex_1().into_element();
            }
            if group_ids.len() == 1 {
                return pane_island(
                    state,
                    group_ids[0].clone(),
                    true,
                    !sb_open,
                    need_win_controls,
                    PaneFlex::Full,
                )
                .into_element();
            }
            let dir = split_dir.unwrap_or(SplitDir::Horizontal);
            let vertical_split = dir == SplitDir::Vertical;
            let mut container = view().flex_1().min_w(px(0.0)).min_h(px(0.0));
            if vertical_split {
                container = container.flex_col();
            } else {
                container = container.flex_row();
            }
            container
                .child(pane_island(
                    state,
                    group_ids[0].clone(),
                    true,
                    !sb_open,
                    vertical_split && need_win_controls,
                    PaneFlex::First,
                ))
                .child(splitter(
                    !vertical_split,
                    GAP,
                    if vertical_split {
                        ResizeKind::SplitV
                    } else {
                        ResizeKind::SplitH
                    },
                    state.resize,
                    state.appearance,
                    state.motion_mode,
                    move |x, y| {
                        let container_size = if vertical_split {
                            box_h.get_untracked() - GAP
                        } else {
                            box_w.get_untracked() - GAP
                        };
                        state.resize.start(ResizeTarget {
                            kind: if vertical_split {
                                ResizeKind::SplitV
                            } else {
                                ResizeKind::SplitH
                            },
                            start_pos: if vertical_split { y } else { x },
                            start_val: state.resize.split_ratio.get_untracked(),
                            container_size,
                        });
                    },
                    move || state.resize.split_ratio.set(DEFAULT_SPLIT_RATIO),
                ))
                .child(pane_island(
                    state,
                    group_ids[1].clone(),
                    !vertical_split,
                    false,
                    !vertical_split && need_win_controls,
                    PaneFlex::Second,
                ))
                .into_element()
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_middle_chars_keeps_root_and_file_name() {
        let long = "D:/Coding/neo-yard/crates/yard-backend/src/very/long/file.rs";
        let out = truncate_middle_chars(long, 32);
        assert_eq!(out.chars().count(), 32);
        assert!(out.starts_with("D:/"));
        assert!(out.ends_with("file.rs"));
        assert!(out.contains('…'));
        assert_eq!(truncate_middle_chars("src/lib.rs", 32), "src/lib.rs");
    }

    #[test]
    fn double_click_rename_requires_already_active_unpinned_same_spot() {
        let mut armed = None;

        // First click on an inactive tab switches it; clicking again rapidly must not rename.
        arm_rename_on_first_click(&mut armed, "tab-b", false, false, 100.0, 20.0);
        assert!(!should_trigger_rename_on_double_click(
            &mut armed, "tab-b", true, false, 2, 100.0, 20.0
        ));

        // Double-click on an already-active unpinned tab at the same spot triggers rename once.
        arm_rename_on_first_click(&mut armed, "tab-b", true, false, 100.0, 20.0);
        assert!(should_trigger_rename_on_double_click(
            &mut armed, "tab-b", true, false, 2, 104.0, 22.0
        ));
        // Consumed after triggering.
        assert!(!should_trigger_rename_on_double_click(
            &mut armed, "tab-b", true, false, 2, 104.0, 22.0
        ));

        // Pinned tabs, triple clicks, other tabs, and drifted clicks never trigger rename.
        arm_rename_on_first_click(&mut armed, "tab-p", true, true, 50.0, 20.0);
        assert!(!should_trigger_rename_on_double_click(
            &mut armed, "tab-p", true, true, 2, 50.0, 20.0
        ));
        arm_rename_on_first_click(&mut armed, "tab-b", true, false, 100.0, 20.0);
        assert!(!should_trigger_rename_on_double_click(
            &mut armed, "tab-b", true, false, 3, 100.0, 20.0
        ));
        arm_rename_on_first_click(&mut armed, "tab-b", true, false, 100.0, 20.0);
        assert!(!should_trigger_rename_on_double_click(
            &mut armed, "tab-c", true, false, 2, 100.0, 20.0
        ));
        arm_rename_on_first_click(&mut armed, "tab-b", true, false, 100.0, 20.0);
        assert!(!should_trigger_rename_on_double_click(
            &mut armed, "tab-b", true, false, 2, 112.0, 20.0
        ));
    }
}
