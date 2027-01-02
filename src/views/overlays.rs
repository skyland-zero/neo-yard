//! Modals, popovers, command palette, quick open, symbols, symbol hits,
//! Settings, Add Project / SSH deploy & probe, toasts, and Winc truncated filename hover pill.

use nsh_base::input;
use nsh_core::prelude::*;
use serde_json::Value as JsonValue;
use yard_backend::symbols::{JumpCandidate, JumpRole};

use crate::native::deploy::{deploy_agent_blocking, probe_agent_blocking};
use crate::native::ssh_hosts::{
    compose_ssh_target, discover_local_ssh_hosts, ensure_ssh_key_auth, machine_name_for_host,
    register_hc_machine,
};
use crate::native::fonts::{installed_families, installed_monospaced_families};
use crate::native::ports::parse_port;
use crate::state::i18n::{Locale, status_label};
use crate::state::persist::settings_path_string;
use crate::state::store::AppState;
use crate::state::types::{
    AgentAnim, AgentStatus, AppearanceMode, DefaultShell, FileKind, FileNode,
    HcMachineUpdateState, HcUpdateState, InterfaceStyle, MotionMode, OverlayKind, PhaseMode,
    SidebarView, SplitDir, ThemePref, ToastItem, UpdateState,
};
use crate::ui::glass::{
    card_surface_layer, card_surface_layer_curved, hover_surface_bg, overlay_bg, overlay_shadow,
    selected_pill_bg, selected_pill_shadow, shadow_overlay,
};
use crate::ui::icons::{IconName, icon};
use crate::ui::project_badge::project_badge;
use crate::ui::sliding_pill::SlidingPillTrack;
use crate::ui::status_dot::{status_dot, status_dot_active};
use crate::ui::themes::{DARK_THEMES, LIGHT_THEMES, ThemeSpec, all_themes};
use crate::ui::tooltip::glass_tooltip;
use crate::views::dir_browser::{BrowseTarget, DirBrowser, dir_browser_view};
use crate::ui::tokens::{
    HOVER_MS, agent_color_name, black_a, color_alpha, motion_enabled, parse_hex, rgba_u8,
    scaled_ms, slate_a, spring_for, tok, white_a,
};

fn glass_hairline(state: AppState) -> Hsla {
    if state.appearance.get() == AppearanceMode::Dark {
        white_a(0.08)
    } else {
        slate_a(0.08)
    }
}

fn input_bg(app: AppearanceMode) -> Hsla {
    if app == AppearanceMode::Dark {
        black_a(0.30)
    } else {
        slate_a(0.05)
    }
}

fn confirm_close_tabs_modal(
    state: AppState,
    group_id: String,
    tab_ids: Vec<String>,
    dirty_titles: Vec<String>,
    record_closed: bool,
) -> impl IntoElement {
    let files_summary = dirty_titles.join(", ");
    let gid_save = group_id.clone();
    let ids_save = tab_ids.clone();
    let gid_disc = group_id;
    let ids_disc = tab_ids;
    backdrop(
        state,
        "center",
        view()
            .w(px(380.0))
            .p(px(18.0))
            .rounded(px(14.0))
            .border_curve(BorderCurve::Continuous)
            .relative()
            .flex_col()
            .gap(px(12.0))
            .child(card_surface_layer_curved(
                14.0,
                BorderCurve::Continuous,
                move || overlay_bg(state.appearance.get(), state.glass_on.get(), false),
                move || overlay_shadow(state.appearance.get(), state.glass_on.get(), false),
            ))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon(IconName::Alert, 16.0, state.appearance, "status-blocked"))
                    .child(
                        text(move || state.t("tab.confirmClose.title"))
                            .text_size(move || px(state.ui_title_px()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || tok(state.appearance.get(), "foreground")),
                    ),
            )
            .child(
                text(move || {
                    state.tf("tab.confirmClose.body", &[("files", &files_summary)])
                })
                .text_size(move || px(state.ui_text_px()))
                .text_color(move || tok(state.appearance.get(), "fg-secondary")),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .pt(px(4.0))
                    .child(
                        view()
                            .role(AccessibilityRole::Button)
                            .h(px(28.0))
                            .px(px(12.0))
                            .rounded_full()
                            .items_center()
                            .justify_center()
                            .bg(move || {
                                if state.appearance.get() == AppearanceMode::Dark {
                                    white_a(0.08)
                                } else {
                                    slate_a(0.07)
                                }
                            })
                            .hover(|s| s.opacity(0.88))
                            .transition()
                            .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                            .active(|s| s.scale(0.95))
                            .on_press(move || state.overlay.set(OverlayKind::None))
                            .child(
                                text(move || state.t("common.cancel"))
                                    .text_size(move || px(state.ui_text_px()))
                                    .text_color(move || tok(state.appearance.get(), "foreground")),
                            ),
                    )
                    .child(
                        view()
                            .role(AccessibilityRole::Button)
                            .h(px(28.0))
                            .px(px(12.0))
                            .rounded_full()
                            .items_center()
                            .justify_center()
                            .border_1()
                            .border_color(move || rgba_u8(239, 68, 68, 0.35))
                            .bg(move || rgba_u8(239, 68, 68, 0.14))
                            .hover(|s| s.opacity(0.9))
                            .transition()
                            .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                            .active(|s| s.scale(0.95))
                            .on_press(move || {
                                state.close_tabs_confirmed(&gid_disc, &ids_disc, false, record_closed)
                            })
                            .child(
                                text(move || state.t("tab.confirmClose.discard"))
                                    .text_size(move || px(state.ui_text_px()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(move || tok(state.appearance.get(), "foreground")),
                            ),
                    )
                    .child(
                        view()
                            .role(AccessibilityRole::Button)
                            .h(px(28.0))
                            .px(px(14.0))
                            .rounded_full()
                            .items_center()
                            .justify_center()
                            .bg(move || tok(state.appearance.get(), "primary"))
                            .hover(|s| s.opacity(0.92))
                            .transition()
                            .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                            .active(|s| s.scale(0.95))
                            .on_press(move || {
                                state.close_tabs_confirmed(&gid_save, &ids_save, true, record_closed)
                            })
                            .child(
                                text(move || state.t("tab.confirmClose.saveAndClose"))
                                    .text_size(move || px(state.ui_text_px()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(move || tok(state.appearance.get(), "primary-foreground")),
                            ),
                    ),
            ),
    )
}

#[derive(Clone)]
struct OverlayMotion {
    progress: AnimatedValue,
}

fn backdrop(
    state: AppState,
    align: &'static str,
    child: impl IntoElement,
) -> impl IntoElement {
    let anchored = align == "bottomLeft" || align == "bottomHost";
    let motion = use_context::<OverlayMotion>();
    let mut wrap = view()
        .absolute()
        .inset_0()
        .z_index(40)
        .on_press(move || state.overlay.set(OverlayKind::None));

    if !anchored {
        let mut scrim = view()
            .absolute()
            .inset_0()
            .pointer_events(PointerEvents::None)
            .bg(move || tok(state.appearance.get(), "scrim"));
        if let Some(ref m) = motion {
            scrim = scrim.bind_opacity(&m.progress);
        }
        wrap = wrap.child(scrim);
    }

    wrap = match align {
        "top" => wrap.items_center().pt(px(64.0)),
        "bottomLeft" => wrap.items_start().justify_end().pl(px(96.0)).pb(px(36.0)),
        "bottomHost" => wrap.items_start().justify_end().pl(px(10.0)).pb(px(36.0)),
        _ => wrap.items_center().justify_center(),
    };

    let mut panel = view().on_press(|| {}).child(child);
    if let Some(m) = motion {
        let scale = m.progress.interpolate(&[0.0, 1.0], &[0.94, 1.0]);
        let ty = m
            .progress
            .interpolate(&[0.0, 1.0], &[if anchored { 10.0 } else { 8.0 }, 0.0]);
        panel = panel
            .bind_opacity(&m.progress)
            .bind_scale(&scale)
            .bind_translate_y(&ty);
    }
    wrap.child(panel)
}

fn seg_option(
    state: AppState,
    label: impl IntoReactive<SharedString> + 'static,
    active: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    view()
        .role(AccessibilityRole::Button)
        .h(px(24.0))
        .px(px(12.0))
        .rounded_full()
        .items_center()
        .justify_center()
        .bg(move || {
            if active() {
                selected_pill_bg(state.appearance.get(), state.glass_on.get())
            } else {
                black_a(0.0)
            }
        })
        .child(shadow_overlay(999.0, move || {
            if active() {
                selected_pill_shadow(state.appearance.get(), state.glass_on.get())
            } else {
                Vec::new()
            }
        }))
        .transition()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .active(|s| s.scale(0.94))
        .on_press(move || on_press())
        .child(
            text(label)
                .text_size(move || px(state.ui_small_px()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if active() {
                        tok(state.appearance.get(), "foreground")
                    } else {
                        tok(state.appearance.get(), "fg-muted")
                    }
                }),
        )
}

type SegItem = (SharedString, Box<dyn Fn() + 'static>);

fn sliding_seg_group(
    state: AppState,
    active_idx: impl Fn() -> usize + 'static,
    items: Vec<SegItem>,
) -> impl IntoElement {
    let active_rc: std::rc::Rc<dyn Fn() -> usize> = std::rc::Rc::new(active_idx);
    let track = SlidingPillTrack::new(state, 2.0);
    {
        let a_bind = active_rc.clone();
        track.bind_active(move || Some(a_bind().to_string()), || true);
    }
    let mut wrap = view()
        .element_ref(track.container_ref())
        .relative()
        .p(px(2.0))
        .rounded_full()
        .flex_row()
        .flex_shrink_0()
        .bg(move || {
            if state.appearance.get() == AppearanceMode::Dark {
                white_a(0.06)
            } else {
                slate_a(0.06)
            }
        })
        .child(track.indicator());
    for (idx, (label, on_press)) in items.into_iter().enumerate() {
        let el_ref = track.register(idx.to_string());
        let a_fg = active_rc.clone();
        wrap = wrap.child(
            view()
                .element_ref(&el_ref)
                .role(AccessibilityRole::Button)
                .h(px(24.0))
                .px(px(12.0))
                .rounded_full()
                .items_center()
                .justify_center()
                .transition()
                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                .active(|s| s.scale(0.94))
                .on_press(move || on_press())
                .child(
                    text(label)
                        .text_size(move || px(state.ui_small_px()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            if a_fg() == idx {
                                tok(state.appearance.get(), "foreground")
                            } else {
                                tok(state.appearance.get(), "fg-muted")
                            }
                        })
                        .pointer_events(PointerEvents::None),
                ),
        );
    }
    wrap
}

fn command_palette(state: AppState) -> impl IntoElement {
    let query = signal(String::new());
    struct Cmd {
        label: String,
        hint: Option<String>,
        shortcut: Option<&'static str>,
        ico: IconName,
        run: Box<dyn Fn()>,
    }

    let build = move || -> Vec<Cmd> {
        let mut v = vec![
            Cmd {
                label: state.t("palette.openProjects").to_owned(),
                hint: None,
                shortcut: Some("Ctrl+Shift+O"),
                ico: IconName::Grid,
                run: Box::new(move || {
                    state.sidebar_open.set(true);
                    state
                        .sidebar_view
                        .set(crate::state::types::SidebarView::Projects);
                }),
            },
            Cmd {
                label: state.t("palette.splitH").to_owned(),
                hint: None,
                shortcut: None,
                ico: IconName::SplitH,
                run: Box::new(move || state.toggle_split(SplitDir::Horizontal)),
            },
            Cmd {
                label: state.t("palette.splitV").to_owned(),
                hint: None,
                shortcut: None,
                ico: IconName::SplitV,
                run: Box::new(move || state.toggle_split(SplitDir::Vertical)),
            },
            Cmd {
                label: state.t("palette.toggleGlass").to_owned(),
                hint: Some(
                    if state.interface_style.get_untracked() == InterfaceStyle::Glass {
                        state.t("statusBar.glass")
                    } else {
                        state.t("statusBar.classic")
                    }
                    .to_owned(),
                ),
                shortcut: None,
                ico: IconName::Sparkles,
                run: Box::new(move || {
                    state.interface_style.update(|s| {
                        *s = if *s == InterfaceStyle::Glass {
                            InterfaceStyle::Classic
                        } else {
                            InterfaceStyle::Glass
                        };
                    });
                }),
            },
            Cmd {
                label: state.t("palette.toggleTheme").to_owned(),
                hint: Some(
                    if state.appearance.get_untracked() == AppearanceMode::Dark {
                        state.t("settings.dark")
                    } else {
                        state.t("settings.light")
                    }
                    .to_owned(),
                ),
                shortcut: None,
                ico: IconName::Eye,
                run: Box::new(move || {
                    let next = if state.appearance.get_untracked() == AppearanceMode::Dark {
                        ThemePref::Light
                    } else {
                        ThemePref::Dark
                    };
                    state.theme_pref.set(next);
                }),
            },
            Cmd {
                label: state.t("palette.toggleLanguage").to_owned(),
                hint: Some(
                    if state.locale.get_untracked() == Locale::ZhCn {
                        "简体中文"
                    } else {
                        "English"
                    }
                    .to_owned(),
                ),
                shortcut: None,
                ico: IconName::Sparkles,
                run: Box::new(move || {
                    state.locale.update(|l| {
                        *l = if *l == Locale::ZhCn {
                            Locale::En
                        } else {
                            Locale::ZhCn
                        };
                    });
                    state.flash_status(state.t("msg.languageChanged"));
                }),
            },
            Cmd {
                label: state.t("palette.cycleMotion").to_owned(),
                hint: Some(
                    match state.motion_mode.get_untracked() {
                        MotionMode::Fluid => state.t("settings.motionFluid"),
                        MotionMode::Snappy => state.t("settings.motionSnappy"),
                        MotionMode::Off => state.t("settings.motionOff"),
                    }
                    .to_owned(),
                ),
                shortcut: None,
                ico: IconName::Sparkles,
                run: Box::new(move || {
                    let next = match state.motion_mode.get_untracked() {
                        MotionMode::Fluid => MotionMode::Snappy,
                        MotionMode::Snappy => MotionMode::Off,
                        MotionMode::Off => MotionMode::Fluid,
                    };
                    state.motion_mode.set(next);
                    let m = match next {
                        MotionMode::Fluid => state.t("settings.motionFluid"),
                        MotionMode::Snappy => state.t("settings.motionSnappy"),
                        MotionMode::Off => state.t("settings.motionOff"),
                    };
                    state.flash_status(state.tf("msg.motionChanged", &[("mode", m)]));
                }),
            },
            Cmd {
                label: state.t("palette.cycleAgentAnim").to_owned(),
                hint: Some(
                    state.t(state.agent_anim.get_untracked().label_key()).to_owned(),
                ),
                shortcut: None,
                ico: IconName::Sparkles,
                run: Box::new(move || {
                    let next = state.agent_anim.get_untracked().next();
                    state.agent_anim.set(next);
                    let m = state.t(next.label_key());
                    state.flash_status(state.tf("msg.agentAnimChanged", &[("style", m)]));
                }),
            },
            Cmd {
                label: state.t("palette.toggleSidebar").to_owned(),
                hint: None,
                shortcut: Some("Ctrl+B"),
                ico: IconName::Sidebar,
                run: Box::new(move || state.sidebar_open.update(|b| *b = !*b)),
            },
            Cmd {
                label: state.t("palette.toggleRightDock").to_owned(),
                hint: Some(
                    if state.agents_dock_right.get_untracked() {
                        state.t("common.on")
                    } else {
                        state.t("common.off")
                    }
                    .to_owned(),
                ),
                shortcut: None,
                ico: IconName::DockRight,
                run: Box::new(move || state.agents_dock_right.update(|b| *b = !*b)),
            },
            Cmd {
                label: state.t("palette.toggleMinimap").to_owned(),
                hint: Some(
                    if state.editor_minimap.get_untracked() {
                        state.t("common.on")
                    } else {
                        state.t("common.off")
                    }
                    .to_owned(),
                ),
                shortcut: None,
                ico: IconName::Outline,
                run: Box::new(move || state.editor_minimap.update(|b| *b = !*b)),
            },
            Cmd {
                label: state.t("palette.saveFile").to_owned(),
                hint: None,
                shortcut: Some("Ctrl+S"),
                ico: IconName::File,
                run: Box::new(move || state.save_tab()),
            },
            Cmd {
                label: state.t("palette.goToDefinition").to_owned(),
                hint: None,
                shortcut: Some("F12"),
                ico: IconName::Code,
                run: Box::new(move || state.jump_to_symbol_at_cursor(JumpRole::Def)),
            },
            Cmd {
                label: state.t("palette.goToImplementation").to_owned(),
                hint: None,
                shortcut: Some("Ctrl+F12"),
                ico: IconName::Sparkles,
                run: Box::new(move || state.jump_to_symbol_at_cursor(JumpRole::Impl)),
            },
            Cmd {
                label: state.t("palette.goToSymbol").to_owned(),
                hint: None,
                shortcut: Some("Ctrl+Shift+."),
                ico: IconName::Outline,
                run: Box::new(move || state.overlay.set(OverlayKind::Symbols)),
            },
            Cmd {
                label: state.t("palette.navBack").to_owned(),
                hint: None,
                shortcut: Some("Alt+Left"),
                ico: IconName::ChevronRight,
                run: Box::new(move || state.nav_back()),
            },
            Cmd {
                label: state.t("palette.navForward").to_owned(),
                hint: None,
                shortcut: Some("Alt+Right"),
                ico: IconName::ChevronRight,
                run: Box::new(move || state.nav_forward()),
            },
            Cmd {
                label: state.t("palette.reopenTab").to_owned(),
                hint: None,
                shortcut: Some("Ctrl+Shift+T"),
                ico: IconName::Undo,
                run: Box::new(move || state.reopen_closed_tab()),
            },
            Cmd {
                label: state.t("palette.openSettings").to_owned(),
                hint: None,
                shortcut: Some("Ctrl+,"),
                ico: IconName::Settings,
                run: Box::new(move || state.overlay.set(OverlayKind::Settings)),
            },
        ];
        for spec in all_themes() {
            let name = state.t(spec.name_key);
            let label = state.tf("palette.themePrefix", &[("theme", name)]);
            let kind_hint = if spec.dark {
                state.t("settings.dark")
            } else {
                state.t("settings.light")
            };
            let is_selected = if spec.dark {
                state.dark_theme.get_untracked() == spec.id
            } else {
                state.light_theme.get_untracked() == spec.id
            };
            let hint = if is_selected {
                format!("{kind_hint} · ✓")
            } else {
                kind_hint.to_owned()
            };
            let id = spec.id;
            v.push(Cmd {
                label,
                hint: Some(hint),
                shortcut: None,
                ico: IconName::Sparkles,
                run: Box::new(move || state.set_theme_id(id)),
            });
        }
        for cmd in crate::native::ext_bridge::commands().get() {
            let id = cmd.id.clone();
            v.push(Cmd {
                label: cmd.title,
                hint: Some(state.t("common.extension").to_owned()),
                shortcut: None,
                ico: IconName::Sparkles,
                run: Box::new(move || crate::native::ext_bridge::run_command(&id)),
            });
        }
        let q = query.get().trim().to_lowercase();
        if !q.is_empty() {
            v.retain(|i| i.label.to_lowercase().contains(&q));
        }
        v
    };

    backdrop(
        state,
        "top",
        view()
            .w(px(460.0))
            .rounded(px(12.0))
            .border_curve(BorderCurve::Continuous)
            .relative()
            .flex_col()
            .child(card_surface_layer_curved(
                12.0,
                BorderCurve::Continuous,
                move || overlay_bg(state.appearance.get(), state.glass_on.get(), false),
                move || overlay_shadow(state.appearance.get(), state.glass_on.get(), false),
            ))
            .child(
                view()
                    .rounded(px(12.0))
                    .overflow_hidden()
                    .flex_col()
                    .child(
                        view()
                            .h(px(42.0))
                            .px(px(14.0))
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .border_b_1()
                            .border_color(move || glass_hairline(state))
                            .child(icon(IconName::Command, 14.0, state.appearance, "fg-muted"))
                            .child(
                                input()
                                    .flex_1()
                                    .text_size(move || px(state.ui_text_px()))
                                    .text_color(move || tok(state.appearance.get(), "foreground"))
                                    .bg(black_a(0.0))
                                    .placeholder(move || state.t("palette.placeholder"))
                                    .value(move || query.get())
                                    .auto_focus(true)
                                    .on_change(move |v: &str| query.set(v.to_owned())),
                            ),
                    )
                    .child(
                        scroll()
                            .max_h(px(300.0))
                            .p(px(6.0))
                            .child(dynamic(move || {
                                let mut col = view().flex_col();
                                for item in build() {
                                    let run = item.run;
                            col = col.child(
                                view()
                                    .role(AccessibilityRole::Button)
                                    .h(px(32.0))
                                    .px(px(10.0))
                                    .rounded(px(8.0))
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .transition()
                                    .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                    .hover(move |s| {
                                        s.bg(hover_surface_bg(
                                            state.appearance.get_untracked(),
                                            state.glass_on.get_untracked(),
                                        ))
                                    })
                                    .on_press(move || {
                                        state.overlay.set(OverlayKind::None);
                                        run();
                                    })
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(10.0))
                                            .child(icon(
                                                item.ico,
                                                13.0,
                                                state.appearance,
                                                "fg-secondary",
                                            ))
                                            .child(
                                                text(item.label)
                                                    .text_size(move || px(state.ui_text_px()))
                                                    .text_color(move || {
                                                        tok(state.appearance.get(), "foreground")
                                                    }),
                                            ),
                                    )
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .when_some(item.hint, |v, h| {
                                                v.child(
                                                    text(h)
                                                        .text_size(move || px(state.ui_small_px()))
                                                        .text_color(move || {
                                                            tok(state.appearance.get(), "fg-dim")
                                                        }),
                                                )
                                            })
                                            .when_some(item.shortcut, |v, sc| {
                                                v.child(
                                                    view()
                                                        .px(px(6.0))
                                                        .py(px(2.0))
                                                        .rounded(px(5.0))
                                                        .bg(move || {
                                                            if state.appearance.get()
                                                                == AppearanceMode::Dark
                                                            {
                                                                white_a(0.07)
                                                            } else {
                                                                slate_a(0.06)
                                                            }
                                                        })
                                                        .child(
                                                            text(sc)
                                                                .text_size(move || px(state.ui_caption_px()))
                                                                .text_color(move || {
                                                                    tok(
                                                                        state.appearance.get(),
                                                                        "fg-muted",
                                                                    )
                                                                }),
                                                        ),
                                                )
                                            }),
                                    ),
                            );
                        }
                        col.into_element()
                    })),
            ),
            ),
    )
}

fn quick_open(state: AppState) -> impl IntoElement {
    let query = signal(String::new());
    backdrop(
        state,
        "top",
        view()
            .w(px(460.0))
            .rounded(px(12.0))
            .border_curve(BorderCurve::Continuous)
            .relative()
            .flex_col()
            .child(card_surface_layer_curved(
                12.0,
                BorderCurve::Continuous,
                move || overlay_bg(state.appearance.get(), state.glass_on.get(), false),
                move || overlay_shadow(state.appearance.get(), state.glass_on.get(), false),
            ))
            .child(
                view()
                    .rounded(px(12.0))
                    .overflow_hidden()
                    .flex_col()
                    .child(
                        view()
                            .h(px(42.0))
                            .px(px(14.0))
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .border_b_1()
                            .border_color(move || glass_hairline(state))
                            .child(icon(IconName::Search, 14.0, state.appearance, "fg-muted"))
                            .child(
                                input()
                                    .flex_1()
                                    .text_size(move || px(state.ui_text_px()))
                                    .text_color(move || tok(state.appearance.get(), "foreground"))
                                    .bg(black_a(0.0))
                                    .placeholder(move || state.t("quickOpen.placeholder"))
                                    .value(move || query.get())
                                    .auto_focus(true)
                                    .on_change(move |v: &str| query.set(v.to_owned())),
                            ),
                    )
                    .child(
                        scroll()
                            .max_h(px(320.0))
                            .p(px(6.0))
                            .child(dynamic(move || {
                        let q = query.get().trim().to_lowercase();
                        let mut col = view().flex_col();
                        for tab in state.tabs.get() {
                            let p = state.project_by_id(&tab.project_id);
                            let sub = format!(
                                "{} · {}",
                                match tab.kind {
                                    crate::state::types::TabKind::Terminal => state.t("common.terminal"),
                                    crate::state::types::TabKind::Diff => state.t("common.diff"),
                                    crate::state::types::TabKind::Extension => state.t("common.extension"),
                                    crate::state::types::TabKind::Editor => state.t("common.file"),
                                },
                                p.as_ref().map(|x| x.name.as_str()).unwrap_or("")
                            );
                            if !q.is_empty()
                                && !tab.title.to_lowercase().contains(&q)
                                && !sub.to_lowercase().contains(&q)
                            {
                                continue;
                            }
                            let tid = tab.id.clone();
                            col = col.child(
                                view()
                                    .role(AccessibilityRole::Button)
                                    .h(px(32.0))
                                    .px(px(10.0))
                                    .rounded(px(8.0))
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .transition()
                                    .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                    .hover(move |s| {
                                        s.bg(hover_surface_bg(
                                            state.appearance.get_untracked(),
                                            state.glass_on.get_untracked(),
                                        ))
                                    })
                                    .on_press(move || {
                                        state.overlay.set(OverlayKind::None);
                                        state.focus_or_attach_tab(&tid);
                                    })
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .min_w(px(0.0))
                                            .flex_1()
                                            .when_some(p, |v, pr| {
                                                v.child(project_badge(
                                                    pr.code,
                                                    pr.accent,
                                                    false,
                                                    state.appearance,
                                                    state.ui_font_size,
                                                ))
                                            })
                                            .child(
                                                text(tab.title)
                                                    .text_size(move || px(state.ui_text_px()))
                                                    .text_color(move || {
                                                        tok(state.appearance.get(), "foreground")
                                                    })
                                                    .number_of_lines(1),
                                            ),
                                    )
                                    .child(
                                        text(sub)
                                            .text_size(move || px(state.ui_small_px()))
                                            .text_color(move || tok(state.appearance.get(), "fg-dim"))
                                            .flex_shrink_0(),
                                    ),
                            );
                        }
                        // Also include up to 60 indexed files
                        let mut file_count = 0usize;
                        fn walk(nodes: &[FileNode], out: &mut Vec<(String, String)>) {
                            for n in nodes {
                                if out.len() >= 60 {
                                    return;
                                }
                                if n.kind == FileKind::File {
                                    out.push((n.name.clone(), n.path.clone()));
                                } else if let Some(ch) = &n.children {
                                    walk(ch, out);
                                }
                            }
                        }
                        for p in state.projects.get() {
                            if file_count >= 60 {
                                break;
                            }
                            let mut files = Vec::new();
                            walk(&p.files, &mut files);
                            for (name, path) in files {
                                if file_count >= 60 {
                                    break;
                                }
                                let sub = format!("{} · {}", state.t("common.file"), p.name);
                                if !q.is_empty()
                                    && !name.to_lowercase().contains(&q)
                                    && !sub.to_lowercase().contains(&q)
                                {
                                    continue;
                                }
                                file_count += 1;
                                let pid = p.id.clone();
                                let code = p.code.clone();
                                let acc = p.accent;
                                col = col.child(
                                    view()
                                        .role(AccessibilityRole::Button)
                                        .h(px(32.0))
                                        .px(px(10.0))
                                        .rounded(px(8.0))
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .transition()
                                        .duration(move || {
                                            scaled_ms(state.motion_mode.get(), HOVER_MS)
                                        })
                                        .hover(move |s| {
                                            s.bg(hover_surface_bg(
                                                state.appearance.get_untracked(),
                                                state.glass_on.get_untracked(),
                                            ))
                                        })
                                        .on_press(move || {
                                            state.overlay.set(OverlayKind::None);
                                            state.open_file(&path, None, Some(pid.clone()), true);
                                        })
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(8.0))
                                                .min_w(px(0.0))
                                                .flex_1()
                                                .child(project_badge(
                                                    code,
                                                    acc,
                                                    false,
                                                    state.appearance,
                                                    state.ui_font_size,
                                                ))
                                                .child(
                                                    text(name)
                                                        .text_size(move || px(state.ui_text_px()))
                                                        .text_color(move || {
                                                            tok(state.appearance.get(), "foreground")
                                                        })
                                                        .number_of_lines(1),
                                                ),
                                        )
                                        .child(
                                            text(sub)
                                                .text_size(move || px(state.ui_small_px()))
                                                .text_color(move || {
                                                    tok(state.appearance.get(), "fg-dim")
                                                })
                                                .flex_shrink_0(),
                                        ),
                                );
                            }
                        }
                        col.into_element()
                    })),
            ),
            ),
    )
}

pub(crate) fn agents_popover_panel(
    state: AppState,
    on_dismiss: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    let sidebar_hovered = signal(false);
    let summary_text = move || {
        let list = state.agents.get();
        let total = list.len();
        let blocked = list
            .iter()
            .filter(|a| a.status == AgentStatus::Blocked)
            .count();
        if blocked > 0 {
            let b = blocked.to_string();
            let t = total.to_string();
            format!(
                "{} · {}",
                state.tf("agentsPopover.blockedCount", &[("count", &b)]),
                state.tf("agentsPopover.count", &[("count", &t)])
            )
        } else {
            let t = total.to_string();
            state.tf("agentsPopover.count", &[("count", &t)])
        }
    };

    view()
        .w(px(332.0))
        .flex_col()
        .gap(px(4.0))
        .child(
            view()
                .px(px(8.0))
                .py(px(4.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .child(
                            text(move || state.t("agentsPopover.title"))
                                .text_size(move || px(state.ui_small_px()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || tok(state.appearance.get(), "foreground")),
                        )
                        .child(
                            text(summary_text)
                                .text_size(move || px(state.ui_caption_px()))
                                .text_color(move || {
                                    if state.agent_counts.get().1 > 0 {
                                        tok(state.appearance.get(), "status-blocked")
                                    } else {
                                        tok(state.appearance.get(), "fg-muted")
                                    }
                                })
                                .number_of_lines(1),
                        ),
                )
                .child(
                    view()
                        .role(AccessibilityRole::Button)
                        .label(move || state.t("agentsPopover.openSidebar"))
                        .w(px(22.0))
                        .h(px(22.0))
                        .rounded(px(6.0))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .bg(move || {
                            if sidebar_hovered.get() {
                                hover_surface_bg(state.appearance.get(), state.glass_on.get())
                            } else {
                                black_a(0.0)
                            }
                        })
                        .transition()
                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                        .active(|s| s.scale(0.92))
                        .on_mouse_enter(move |_: &MouseEvent| sidebar_hovered.set(true))
                        .on_mouse_leave(move |_: &MouseEvent| sidebar_hovered.set(false))
                        .on_press(move || {
                            on_dismiss();
                            state.sidebar_open.set(true);
                            state.sidebar_view.set(SidebarView::Agents);
                        })
                        .tooltip(glass_tooltip(state).child(
                            text(move || state.t("agentsPopover.openSidebar"))
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "foreground"))
                                .number_of_lines(1),
                        ))
                        .child(dynamic(move || {
                            let tone = if sidebar_hovered.get() {
                                "foreground"
                            } else {
                                "fg-muted"
                            };
                            icon(IconName::Sidebar, 12.0, state.appearance, tone).into_element()
                        })),
                ),
        )
        .child(view().h(px(1.0)).mx(px(4.0)).bg(move || glass_hairline(state)))
        .child(
            scroll()
                .w_full()
                .max_h(px(340.0))
                .min_h(px(0.0))
                .child(dynamic(move || {
                    let list = state.agents.get();
                    if list.is_empty() {
                        return view()
                            .px(px(10.0))
                            .py(px(18.0))
                            .items_center()
                            .child(
                                text(move || state.t("sidebar.noAgents"))
                                    .text_size(move || px(state.ui_small_px()))
                                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
                            )
                            .into_element();
                    }
                    let active_tab_id = state.active_tab.get().map(|t| t.id);
                    let mut col = view().flex_col().gap(px(2.0)).p(px(1.0));
                    for a in list {
                        let p = state.project_by_id(&a.project_id);
                        let is_current = active_tab_id.is_some()
                            && a.tab_id.is_some()
                            && active_tab_id.as_deref() == a.tab_id.as_deref();
                        let is_blocked = a.status == AgentStatus::Blocked;
                        let is_attach = a.tab_id.is_none() && a.hc_address.is_some();
                        let is_pinned = a.pinned;
                        let disable_unread = matches!(
                            a.status,
                            AgentStatus::Working | AgentStatus::Blocked
                        );
                        let ac = a.clone();
                        let pin_addr = a.hc_address.clone();
                        let unread_addr = a.hc_address.clone();
                        let turn = a.turn;
                        let status_key = match a.status {
                            AgentStatus::Working => "working",
                            AgentStatus::Blocked => "blocked",
                            AgentStatus::Done => "done",
                            AgentStatus::Idle => "idle",
                        };
                        let blocked_kind = a.blocked_kind.clone();
                        let show_prog = !a.program_name.eq_ignore_ascii_case(&a.session_title)
                            && !a.program_name.eq_ignore_ascii_case("Program");
                        let prog_label = a.program_name.clone();
                        let hovered = signal(false);

                        let row_card = view()
                            .role(AccessibilityRole::Button)
                            .px(px(9.0))
                            .py(px(7.0))
                            .rounded(px(8.0))
                            .border_1()
                            .flex_col()
                            .gap(px(2.5))
                            .bg(move || {
                                let app = state.appearance.get();
                                let dark = app == AppearanceMode::Dark;
                                if hovered.get() {
                                    hover_surface_bg(app, state.glass_on.get())
                                } else if is_blocked {
                                    if dark {
                                        rgba_u8(245, 158, 11, 0.09)
                                    } else {
                                        rgba_u8(194, 112, 0, 0.08)
                                    }
                                } else if is_current {
                                    color_alpha(
                                        tok(app, "primary"),
                                        if dark { 0.12 } else { 0.08 },
                                    )
                                } else {
                                    black_a(0.0)
                                }
                            })
                            .border_color(move || {
                                let app = state.appearance.get();
                                let dark = app == AppearanceMode::Dark;
                                if is_current {
                                    color_alpha(
                                        tok(app, "primary"),
                                        if dark { 0.36 } else { 0.28 },
                                    )
                                } else {
                                    black_a(0.0)
                                }
                            })
                            .transition()
                            .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                            .active(|s| s.scale(0.985))
                            .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
                            .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
                            .on_press(move || {
                                on_dismiss();
                                state.jump_to_agent(&ac);
                            })
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.0))
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(5.5))
                                            .min_w(px(0.0))
                                            .flex_1()
                                            .when_some(p, |v, pr| {
                                                v.child(project_badge(
                                                    pr.code,
                                                    pr.accent,
                                                    false,
                                                    state.appearance,
                                                    state.ui_font_size,
                                                ))
                                            })
                                            .when(is_pinned, |v| {
                                                v.child(icon(
                                                    IconName::Pin,
                                                    9.5,
                                                    state.appearance,
                                                    "primary",
                                                ))
                                            })
                                            .child(status_dot(
                                                a.status,
                                                6.5,
                                                state.agent_anim,
                                                state.appearance,
                                                state.motion_mode,
                                                state.window_minimized,
                                            ))
                                            .child(
                                                text(a.name)
                                                    .flex_1()
                                                    .min_w(px(0.0))
                                                    .text_size(move || px(state.ui_text_px()))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(move || {
                                                        tok(state.appearance.get(), "foreground")
                                                    })
                                                    .number_of_lines(1),
                                            ),
                                    )
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(4.0))
                                            .flex_shrink_0()
                                            .when_some(pin_addr, |v, addr| {
                                                v.child(dynamic(move || {
                                                    if !hovered.get() && !is_pinned {
                                                        return view().into_element();
                                                    }
                                                    let addr_c = addr.clone();
                                                    let act_hover = signal(false);
                                                    view()
                                                        .role(AccessibilityRole::Button)
                                                        .label(move || {
                                                            state.t(if is_pinned {
                                                                "agent.unpin"
                                                            } else {
                                                                "agent.pin"
                                                            })
                                                        })
                                                        .w(px(18.0))
                                                        .h(px(18.0))
                                                        .rounded(px(5.0))
                                                        .items_center()
                                                        .justify_center()
                                                        .bg(move || {
                                                            if act_hover.get() {
                                                                hover_surface_bg(
                                                                    state.appearance.get(),
                                                                    state.glass_on.get(),
                                                                )
                                                            } else {
                                                                black_a(0.0)
                                                            }
                                                        })
                                                        .transition()
                                                        .duration(move || {
                                                            scaled_ms(
                                                                state.motion_mode.get(),
                                                                HOVER_MS,
                                                            )
                                                        })
                                                        .active(|s| s.scale(0.90))
                                                        .on_mouse_enter(move |_: &MouseEvent| {
                                                            act_hover.set(true)
                                                        })
                                                        .on_mouse_leave(move |_: &MouseEvent| {
                                                            act_hover.set(false)
                                                        })
                                                        .on_press(move || {
                                                            state.pin_agent(&addr_c, !is_pinned)
                                                        })
                                                        .child(icon(
                                                            if is_pinned {
                                                                IconName::PinOff
                                                            } else {
                                                                IconName::Pin
                                                            },
                                                            10.0,
                                                            state.appearance,
                                                            "fg-muted",
                                                        ))
                                                        .into_element()
                                                }))
                                            })
                                            .when_some(
                                                if disable_unread { None } else { unread_addr },
                                                |v, addr| {
                                                    v.child(dynamic(move || {
                                                        if !hovered.get() {
                                                            return view().into_element();
                                                        }
                                                        let addr_c = addr.clone();
                                                        let act_hover = signal(false);
                                                        view()
                                                            .role(AccessibilityRole::Button)
                                                            .label(move || {
                                                                state.t("agent.markUnread")
                                                            })
                                                            .w(px(18.0))
                                                            .h(px(18.0))
                                                            .rounded(px(5.0))
                                                            .items_center()
                                                            .justify_center()
                                                            .bg(move || {
                                                                if act_hover.get() {
                                                                    hover_surface_bg(
                                                                        state.appearance.get(),
                                                                        state.glass_on.get(),
                                                                    )
                                                                } else {
                                                                    black_a(0.0)
                                                                }
                                                            })
                                                            .transition()
                                                            .duration(move || {
                                                                scaled_ms(
                                                                    state.motion_mode.get(),
                                                                    HOVER_MS,
                                                                )
                                                            })
                                                            .active(|s| s.scale(0.90))
                                                            .on_mouse_enter(
                                                                move |_: &MouseEvent| {
                                                                    act_hover.set(true)
                                                                },
                                                            )
                                                            .on_mouse_leave(
                                                                move |_: &MouseEvent| {
                                                                    act_hover.set(false)
                                                                },
                                                            )
                                                            .on_press(move || {
                                                                state.mark_agent_unread(
                                                                    &addr_c, turn,
                                                                )
                                                            })
                                                            .child(icon(
                                                                IconName::Bell,
                                                                10.0,
                                                                state.appearance,
                                                                "fg-muted",
                                                            ))
                                                            .into_element()
                                                    }))
                                                },
                                            )
                                            .child(if is_attach {
                                                view()
                                                    .px(px(6.0))
                                                    .py(px(1.5))
                                                    .rounded_full()
                                                    .bg(move || {
                                                        color_alpha(
                                                            tok(state.appearance.get(), "primary"),
                                                            0.14,
                                                        )
                                                    })
                                                    .child(
                                                        text(move || state.t("sidebar.attach"))
                                                            .text_size(move || {
                                                                px(state.ui_badge_px())
                                                            })
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(move || {
                                                                tok(
                                                                    state.appearance.get(),
                                                                    "primary",
                                                                )
                                                            }),
                                                    )
                                                    .into_element()
                                            } else if is_current {
                                                view()
                                                    .px(px(5.5))
                                                    .py(px(1.0))
                                                    .rounded_full()
                                                    .bg(move || {
                                                        color_alpha(
                                                            tok(state.appearance.get(), "primary"),
                                                            0.15,
                                                        )
                                                    })
                                                    .child(
                                                        text(move || {
                                                            state.t("agentsPopover.current")
                                                        })
                                                        .text_size(move || px(state.ui_badge_px()))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(move || {
                                                            tok(state.appearance.get(), "primary")
                                                        }),
                                                    )
                                                    .into_element()
                                            } else {
                                                text(move || {
                                                    let base =
                                                        status_label(state.locale.get(), status_key);
                                                    if let Some(ref bk) = blocked_kind
                                                        && a.status == AgentStatus::Blocked
                                                    {
                                                        let k = match bk.as_str() {
                                                            "permission" => {
                                                                state.t("agent.blocked.permission")
                                                            }
                                                            "question" => {
                                                                state.t("agent.blocked.question")
                                                            }
                                                            "auth" => state.t("agent.blocked.auth"),
                                                            _ => bk.as_str(),
                                                        };
                                                        format!("{base} · {k}")
                                                    } else {
                                                        base.to_owned()
                                                    }
                                                })
                                                .text_size(move || px(state.ui_caption_px()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(move || {
                                                    tok(
                                                        state.appearance.get(),
                                                        agent_color_name(a.status),
                                                    )
                                                })
                                                .into_element()
                                            }),
                                    ),
                            )
                            .when(show_prog || !a.task.is_empty() || !a.elapsed.is_empty(), |v| {
                                v.child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .child(
                                            text(if !a.task.is_empty() {
                                                a.task
                                            } else if show_prog {
                                                prog_label.clone()
                                            } else {
                                                String::new()
                                            })
                                            .text_size(move || px(state.ui_small_px()))
                                            .text_color(move || {
                                                tok(state.appearance.get(), "fg-secondary")
                                            })
                                            .number_of_lines(1)
                                            .flex_1()
                                            .min_w(px(0.0)),
                                        )
                                        .when(!a.elapsed.is_empty(), |row| {
                                            row.child(
                                                text(a.elapsed)
                                                    .text_size(move || px(state.ui_caption_px()))
                                                    .text_color(move || {
                                                        tok(state.appearance.get(), "fg-dim")
                                                    })
                                                    .flex_shrink_0(),
                                            )
                                        }),
                                )
                            });
                        col = col.child(row_card);
                    }
                    col.into_element()
                })),
        )
}

fn agents_popover(state: AppState) -> impl IntoElement {
    backdrop(
        state,
        "bottomLeft",
        view()
            .rounded(px(12.0))
            .border_curve(BorderCurve::Continuous)
            .p(px(5.0))
            .relative()
            .child(card_surface_layer_curved(
                12.0,
                BorderCurve::Continuous,
                move || overlay_bg(state.appearance.get(), state.glass_on.get(), false),
                move || overlay_shadow(state.appearance.get(), state.glass_on.get(), false),
            ))
            .child(agents_popover_panel(state, move || {
                state.overlay.set(OverlayKind::None);
            })),
    )
}

fn settings_row(
    state: AppState,
    title_key: &'static str,
    desc_key: &'static str,
    control: impl IntoElement,
) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .child(
                    text(move || state.t(title_key))
                        .text_size(move || px(state.ui_text_px()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || tok(state.appearance.get(), "foreground")),
                )
                .child(
                    text(move || state.t(desc_key))
                        .text_size(move || px(state.ui_small_px()))
                        .text_color(move || tok(state.appearance.get(), "fg-muted")),
                ),
        )
        .child(control)
}

fn agent_anim_picker(state: AppState) -> impl IntoElement {
    let mut grid = view().flex_row().flex_wrap().gap(px(6.0));
    for anim in AgentAnim::ALL {
        let st_press = state.clone();
        let st_style = state.clone();
        let st_text = state.clone();
        let st_motion = state.clone();
        grid = grid.child(
            view()
                .role(AccessibilityRole::Button)
                .label(state.t(anim.label_key()))
                .h(px(24.0))
                .px(px(9.0))
                .rounded_full()
                .border_1()
                .items_center()
                .justify_center()
                .transition()
                .duration(move || scaled_ms(st_motion.motion_mode.get(), HOVER_MS))
                .active(|s| s.scale(0.94))
                .on_press(move || st_press.agent_anim.set(anim))
                .style_with(move |s| {
                    let app = st_style.appearance.get();
                    let selected = st_style.agent_anim.get() == anim;
                    if selected {
                        s.bg(color_alpha(
                            tok(app, "primary"),
                            if app == AppearanceMode::Dark { 0.18 } else { 0.12 },
                        ))
                        .border_color(color_alpha(
                            tok(app, "primary"),
                            if app == AppearanceMode::Dark { 0.55 } else { 0.45 },
                        ))
                    } else {
                        s.bg(if app == AppearanceMode::Dark {
                            white_a(0.04)
                        } else {
                            slate_a(0.04)
                        })
                        .border_color(if app == AppearanceMode::Dark {
                            white_a(0.10)
                        } else {
                            slate_a(0.10)
                        })
                    }
                })
                .child(
                    text(move || st_text.t(anim.label_key()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(move || px(st_text.ui_small_px()))
                        .text_color(move || {
                            let app = st_text.appearance.get();
                            if st_text.agent_anim.get() == anim {
                                tok(app, "foreground")
                            } else {
                                tok(app, "fg-muted")
                            }
                        }),
                ),
        );
    }
    let st_title = state.clone();
    let st_desc = state.clone();
    let st_preview = state.clone();
    view()
        .flex_col()
        .gap(px(8.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            text(move || st_title.t("settings.agentAnim"))
                                .text_size(move || px(st_title.ui_text_px()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || tok(st_title.appearance.get(), "foreground")),
                        )
                        .child(
                            text(move || st_desc.t("settings.agentAnimDesc"))
                                .text_size(move || px(st_desc.ui_small_px()))
                                .text_color(move || tok(st_desc.appearance.get(), "fg-muted")),
                        ),
                )
                .child(
                    view()
                        .tooltip(glass_tooltip(state.clone()).child(
                            text(move || state.t("settings.agentAnimPreview"))
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "foreground"))
                                .number_of_lines(1),
                        ))
                        .child(status_dot_active(
                            AgentStatus::Working,
                            7.0,
                            st_preview.agent_anim,
                            st_preview.appearance,
                            st_preview.motion_mode,
                            st_preview.window_minimized,
                            || true,
                        )),
                ),
        )
        .child(grid)
}

fn theme_swatch_card(state: AppState, spec: &'static ThemeSpec) -> impl IntoElement {
    let hovered = signal(false);
    let id = spec.id;
    let is_dark = spec.dark;
    let is_selected = move || {
        if is_dark {
            state.dark_theme.get() == id
        } else {
            state.light_theme.get() == id
        }
    };
    let is_active_now = move || {
        is_selected() && (state.appearance.get() == AppearanceMode::Dark) == is_dark
    };
    let chrome = parse_hex(spec.chrome);
    let sidebar = parse_hex(spec.sidebar);
    let pane = parse_hex(spec.pane);
    let border = parse_hex(spec.border);
    let primary = parse_hex(spec.primary);
    let kw = parse_hex(spec.syntax.keyword);
    let str_c = parse_hex(spec.syntax.string);
    let title_c = parse_hex(spec.syntax.title);
    let fg = parse_hex(spec.foreground);

    view()
        .role(AccessibilityRole::Button)
        .flex_1()
        .min_w(px(0.0))
        .p(px(6.0))
        .rounded(px(8.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .border_1()
        .bg(move || {
            let app = state.appearance.get();
            if is_active_now() {
                color_alpha(tok(app, "primary"), if app == AppearanceMode::Dark { 0.16 } else { 0.10 })
            } else if is_selected() {
                color_alpha(primary, if app == AppearanceMode::Dark { 0.08 } else { 0.06 })
            } else if hovered.get() {
                if app == AppearanceMode::Dark {
                    white_a(0.07)
                } else {
                    slate_a(0.06)
                }
            } else if app == AppearanceMode::Dark {
                white_a(0.03)
            } else {
                slate_a(0.03)
            }
        })
        .border_color(move || {
            let app = state.appearance.get();
            if is_active_now() {
                color_alpha(tok(app, "primary"), if app == AppearanceMode::Dark { 0.65 } else { 0.55 })
            } else if is_selected() {
                color_alpha(primary, if app == AppearanceMode::Dark { 0.36 } else { 0.32 })
            } else if hovered.get() {
                if app == AppearanceMode::Dark {
                    white_a(0.14)
                } else {
                    slate_a(0.14)
                }
            } else {
                glass_hairline(state)
            }
        })
        .transition()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .active(|s| s.scale(0.96))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .on_press(move || state.set_theme_id(id))
        // Mini window preview chip (chrome + sidebar + pane island + syntax dots)
        .child(
            view()
                .w(px(40.0))
                .h(px(26.0))
                .rounded(px(5.0))
                .p(px(2.5))
                .flex_row()
                .gap(px(2.0))
                .flex_shrink_0()
                .border_1()
                .bg(chrome)
                .border_color(border)
                .pointer_events(PointerEvents::None)
                .child(view().w(px(8.0)).h_full().rounded(px(2.5)).bg(sidebar))
                .child(
                    view()
                        .flex_1()
                        .h_full()
                        .rounded(px(2.5))
                        .p(px(3.0))
                        .flex_col()
                        .justify_between()
                        .bg(pane)
                        .child(
                            view()
                                .w(px(14.0))
                                .h(px(3.0))
                                .rounded_full()
                                .bg(primary),
                        )
                        .child(
                            view()
                                .flex_row()
                                .gap(px(2.5))
                                .child(view().w(px(5.0)).h(px(2.5)).rounded_full().bg(kw))
                                .child(view().w(px(6.0)).h(px(2.5)).rounded_full().bg(str_c))
                                .child(view().w(px(5.0)).h(px(2.5)).rounded_full().bg(title_c)),
                        ),
                ),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .pointer_events(PointerEvents::None)
                .child(
                    text(move || state.t(spec.name_key))
                        .text_size(move || px(state.ui_small_px()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || tok(state.appearance.get(), "foreground"))
                        .number_of_lines(1),
                )
                .child(dynamic(move || {
                    if is_selected() {
                        view()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded_full()
                            .flex_shrink_0()
                            .opacity(if is_active_now() { 1.0 } else { 0.6 })
                            .transition_opacity()
                            .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                            .bg(primary)
                            .into_element()
                    } else {
                        view()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded_full()
                            .flex_shrink_0()
                            .opacity(0.0)
                            .bg(fg)
                            .into_element()
                    }
                })),
        )
}

fn theme_picker_group(
    state: AppState,
    title_key: &'static str,
    dark_group: bool,
    themes: &'static [&'static ThemeSpec; 4],
) -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(6.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(move || state.t(title_key))
                        .text_size(move || px(state.ui_small_px()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || tok(state.appearance.get(), "fg-secondary")),
                )
                .child(
                    text(move || {
                        let active_now =
                            (state.appearance.get() == AppearanceMode::Dark) == dark_group;
                        if active_now {
                            state.t("settings.themeActive")
                        } else if dark_group {
                            state.t("settings.themeWhenDark")
                        } else {
                            state.t("settings.themeWhenLight")
                        }
                    })
                    .text_size(move || px(state.ui_caption_px()))
                    .text_color(move || {
                        let active_now =
                            (state.appearance.get() == AppearanceMode::Dark) == dark_group;
                        if active_now {
                            tok(state.appearance.get(), "primary")
                        } else {
                            tok(state.appearance.get(), "fg-dim")
                        }
                    }),
                ),
        )
        .child(
            view()
                .flex_col()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_row()
                        .gap(px(6.0))
                        .child(theme_swatch_card(state, themes[0]))
                        .child(theme_swatch_card(state, themes[1])),
                )
                .child(
                    view()
                        .flex_row()
                        .gap(px(6.0))
                        .child(theme_swatch_card(state, themes[2]))
                        .child(theme_swatch_card(state, themes[3])),
                ),
        )
}

fn theme_picker_card(state: AppState) -> impl IntoElement {
    view()
        .rounded(px(10.0))
        .px(px(12.0))
        .py(px(10.0))
        .flex_col()
        .gap(px(10.0))
        .border_1()
        .bg(move || {
            if state.appearance.get() == AppearanceMode::Dark {
                white_a(0.04)
            } else {
                slate_a(0.04)
            }
        })
        .border_color(move || glass_hairline(state))
        .child(
            view()
                .flex_col()
                .gap(px(1.0))
                .child(
                    text(move || state.t("settings.themes"))
                        .text_size(move || px(state.ui_small_px()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || tok(state.appearance.get(), "foreground")),
                )
                .child(
                    text(move || state.t("settings.themesDesc"))
                        .text_size(move || px(state.ui_caption_px()))
                        .text_color(move || tok(state.appearance.get(), "fg-muted")),
                ),
        )
        .child(theme_picker_group(
            state,
            "settings.darkThemes",
            true,
            &DARK_THEMES,
        ))
        .child(theme_picker_group(
            state,
            "settings.lightThemes",
            false,
            &LIGHT_THEMES,
        ))
}

fn promote_favorite_fonts(mut fonts: Vec<String>, favorites: &[&str]) -> Vec<String> {
    let mut head = Vec::new();
    let mut tail = Vec::new();
    for fav in favorites {
        if let Some(pos) = fonts.iter().position(|f| f.eq_ignore_ascii_case(fav)) {
            head.push(fonts.remove(pos));
        }
    }
    tail.append(&mut fonts);
    head.extend(tail);
    head
}

fn settings_panel(state: AppState, inner: impl IntoElement) -> impl IntoElement {
    view()
        .rounded(px(10.0))
        .px(px(12.0))
        .py(px(10.0))
        .flex_col()
        .gap(px(10.0))
        .border_1()
        .bg(move || {
            if state.appearance.get() == AppearanceMode::Dark {
                white_a(0.04)
            } else {
                slate_a(0.04)
            }
        })
        .border_color(move || glass_hairline(state))
        .child(inner)
}

fn settings_card(
    state: AppState,
    title_key: &'static str,
    inner: impl IntoElement,
) -> impl IntoElement {
    settings_panel(
        state,
        view()
            .flex_col()
            .gap(px(10.0))
            .child(
                text(move || state.t(title_key))
                    .text_size(move || px(state.ui_text_px()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || tok(state.appearance.get(), "foreground")),
            )
            .child(inner),
    )
}

fn settings_inline_row(
    state: AppState,
    label_key: &'static str,
    control: impl IntoElement,
) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            text(move || state.t(label_key))
                .text_size(move || px(state.ui_small_px()))
                .text_color(move || tok(state.appearance.get(), "fg-secondary")),
        )
        .child(control)
}

fn format_update_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

fn update_status_text(state: AppState) -> String {
    match state.update_state.get() {
        UpdateState::Unavailable => state.t("settings.updateDev").to_owned(),
        UpdateState::Idle => state.t("settings.updateIdle").to_owned(),
        UpdateState::Checking => state.t("settings.updateChecking").to_owned(),
        UpdateState::UpToDate => state.t("settings.updateUpToDate").to_owned(),
        UpdateState::Available { version, notes } => {
            let base = state.tf("settings.updateAvailable", &[("ver", &version)]);
            let notes = notes.trim();
            if notes.is_empty() {
                base
            } else {
                format!("{base}\n{notes}")
            }
        }
        UpdateState::Downloading {
            version,
            received,
            total,
        } => {
            let pct = if total > 0 {
                (received.saturating_mul(100) / total).min(100)
            } else {
                0
            };
            let pct_s = pct.to_string();
            let received_s = format_update_mb(received);
            let total_s = format_update_mb(total);
            state.tf(
                "settings.updateDownloading",
                &[
                    ("ver", &version),
                    ("pct", &pct_s),
                    ("received", &received_s),
                    ("total", &total_s),
                ],
            )
        }
        UpdateState::Ready { version } => state.tf("settings.updateReady", &[("ver", &version)]),
        UpdateState::Installing { version } => {
            state.tf("settings.updateInstalling", &[("ver", &version)])
        }
        UpdateState::Failed(err) => state.tf("settings.updateFailed", &[("err", &err)]),
    }
}

fn update_action_button(state: AppState) -> impl IntoElement {
    view()
        .role(AccessibilityRole::Button)
        .h(px(30.0))
        .px(px(12.0))
        .rounded(px(8.0))
        .items_center()
        .justify_center()
        .border_1()
        .bg(move || color_alpha(tok(state.appearance.get(), "primary"), 0.14))
        .border_color(move || color_alpha(tok(state.appearance.get(), "primary"), 0.32))
        .transition()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .active(|s| s.scale(0.96))
        .on_press(move || match state.update_state.get_untracked() {
            UpdateState::Available { .. } => state.download_update(),
            UpdateState::Ready { .. } => state.install_update(),
            UpdateState::Checking
            | UpdateState::Downloading { .. }
            | UpdateState::Installing { .. }
            | UpdateState::Unavailable => {}
            _ => state.check_update(),
        })
        .child(
            text(move || match state.update_state.get() {
                UpdateState::Available { .. } => state.t("settings.updateDownload"),
                UpdateState::Ready { .. } => state.t("settings.updateInstall"),
                UpdateState::Checking => state.t("settings.updateChecking"),
                UpdateState::Downloading { .. } => state.t("settings.updateDownloadingShort"),
                UpdateState::Installing { .. } => state.t("settings.updateInstallingShort"),
                _ => state.t("settings.updateCheck"),
            })
            .text_size(move || px(state.ui_small_px()))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || tok(state.appearance.get(), "foreground")),
        )
}

fn hc_local_status_text(state: AppState) -> String {
    match state.hc_update_state.get() {
        HcUpdateState::Idle { current, .. } => {
            let ver = current
                .as_deref()
                .map(|v| state.tf("settings.hcVersion", &[("ver", v)]))
                .unwrap_or_else(|| state.t("settings.hcMissing").to_owned());
            format!("{ver} · {}", state.t("settings.hcIdle"))
        }
        HcUpdateState::Checking { current, .. } => {
            let ver = current
                .as_deref()
                .map(|v| state.tf("settings.hcVersion", &[("ver", v)]))
                .unwrap_or_else(|| state.t("settings.hcMissing").to_owned());
            format!("{ver} · {}", state.t("settings.hcChecking"))
        }
        HcUpdateState::UpToDate { current, .. } => {
            let ver = current
                .as_deref()
                .map(|v| state.tf("settings.hcVersion", &[("ver", v)]))
                .unwrap_or_else(|| state.t("settings.hcMissing").to_owned());
            format!("{ver} · {}", state.t("settings.hcUpToDate"))
        }
        HcUpdateState::Available {
            current,
            latest,
            notes,
            ..
        } => {
            let ver = current
                .as_deref()
                .map(|v| state.tf("settings.hcVersion", &[("ver", v)]))
                .unwrap_or_else(|| state.t("settings.hcMissing").to_owned());
            let base = format!(
                "{ver} · {}",
                state.tf("settings.hcAvailable", &[("ver", &latest)])
            );
            let notes = notes.trim();
            if notes.is_empty() {
                base
            } else {
                format!("{base}\n{notes}")
            }
        }
        HcUpdateState::Updating { current, .. } => {
            let ver = current
                .as_deref()
                .map(|v| state.tf("settings.hcVersion", &[("ver", v)]))
                .unwrap_or_else(|| state.t("settings.hcMissing").to_owned());
            format!("{ver} · {}", state.t("settings.hcUpdating"))
        }
        HcUpdateState::Failed { current, error, .. } => {
            let ver = current
                .as_deref()
                .map(|v| state.tf("settings.hcVersion", &[("ver", v)]))
                .unwrap_or_else(|| state.t("settings.hcMissing").to_owned());
            format!(
                "{ver} · {}",
                state.tf("settings.hcFailed", &[("err", &error)])
            )
        }
    }
}

fn hc_local_current_version(state: AppState) -> Option<String> {
    match state.hc_update_state.get() {
        HcUpdateState::Idle { current, .. }
        | HcUpdateState::Checking { current, .. }
        | HcUpdateState::UpToDate { current, .. }
        | HcUpdateState::Available { current, .. }
        | HcUpdateState::Updating { current, .. }
        | HcUpdateState::Failed { current, .. } => current,
    }
}

fn hc_local_path(state: AppState) -> Option<String> {
    match state.hc_update_state.get() {
        HcUpdateState::Idle { path, .. }
        | HcUpdateState::Checking { path, .. }
        | HcUpdateState::UpToDate { path, .. }
        | HcUpdateState::Available { path, .. }
        | HcUpdateState::Updating { path, .. }
        | HcUpdateState::Failed { path, .. } => path,
    }
}

fn herdr_core_settings_card(state: AppState) -> impl IntoElement {
    state.refresh_hc_info();
    settings_card(
        state,
        "settings.hcTitle",
        view()
            .flex_col()
            .gap(px(8.0))
            .child(
                text(move || state.t("settings.hcDesc"))
                    .text_size(move || px(state.ui_small_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
            )
            .child(
                text(move || hc_local_status_text(state))
                    .text_size(move || px(state.ui_small_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-secondary")),
            )
            .child(dynamic(move || {
                let Some(path) = hc_local_path(state) else {
                    return view().into_element();
                };
                text(path)
                    .font_family("monospace")
                    .text_size(move || px(state.ui_caption_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-dim"))
                    .number_of_lines(1)
                    .into_element()
            }))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .child(
                        view()
                            .role(AccessibilityRole::Button)
                            .h(px(30.0))
                            .px(px(12.0))
                            .rounded(px(8.0))
                            .items_center()
                            .justify_center()
                            .border_1()
                            .bg(move || {
                                color_alpha(tok(state.appearance.get(), "primary"), 0.14)
                            })
                            .border_color(move || {
                                color_alpha(tok(state.appearance.get(), "primary"), 0.32)
                            })
                            .transition()
                            .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                            .active(|s| s.scale(0.96))
                            .on_press(move || match state.hc_update_state.get_untracked() {
                                HcUpdateState::Available { .. } => state.update_local_hc(),
                                HcUpdateState::Failed { .. } => state.check_hc_update(),
                                HcUpdateState::Checking { .. }
                                | HcUpdateState::Updating { .. } => {}
                                _ => state.check_hc_update(),
                            })
                            .child(
                                text(move || match state.hc_update_state.get() {
                                    HcUpdateState::Available { .. } => {
                                        state.t("settings.hcUpdate")
                                    }
                                    HcUpdateState::Checking { .. } => {
                                        state.t("settings.hcChecking")
                                    }
                                    HcUpdateState::Updating { .. } => {
                                        state.t("settings.hcRemoteUpdating")
                                    }
                                    HcUpdateState::Failed { .. } => state.t("settings.hcRetry"),
                                    _ => state.t("settings.hcCheck"),
                                })
                                .text_size(move || px(state.ui_small_px()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || tok(state.appearance.get(), "foreground")),
                            ),
                    ),
            )
            .child(dynamic(move || {
                let machines = state.hc_machines.get();
                if machines.is_empty() {
                    return view().into_element();
                }
                let local_ver = hc_local_current_version(state);
                let updates = state.hc_machine_updates.get();
                let mut rows = view()
                    .flex_col()
                    .gap(px(6.0))
                    .pt(px(8.0))
                    .mt(px(4.0))
                    .border_t_1()
                    .border_color(move || glass_hairline(state))
                    .child(
                        text(move || state.t("settings.hcRemoteTitle"))
                            .text_size(move || px(state.ui_caption_px()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || tok(state.appearance.get(), "fg-muted")),
                    );
                for m in machines {
                    let online = m.state == "connected";
                    let remote_ver = m.version.clone();
                    let behind = match (local_ver.as_deref(), remote_ver.as_deref()) {
                        (Some(loc), Some(rem)) => crate::native::hc_updater::newer(loc, rem),
                        (Some(_), None) => true,
                        _ => false,
                    };
                    let u_state = updates.get(&m.name).cloned();
                    let m_name_btn = m.name.clone();
                    let m_disp = m.display_name.clone();
                    let m_ident = (m.display_name != m.name).then(|| m.name.clone());
                    let err_msg = match &u_state {
                        Some(HcMachineUpdateState::Failed(e)) => Some(e.clone()),
                        _ => None,
                    };
                    let row_item = view()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(7.0))
                                        .min_w_0()
                                        .child(
                                            view().w(px(6.0)).h(px(6.0)).rounded_full().bg(
                                                if online {
                                                    tok(state.appearance.get(), "status-done")
                                                } else {
                                                    tok(state.appearance.get(), "fg-dim")
                                                },
                                            ),
                                        )
                                        .child(
                                            text(m_disp)
                                                .text_size(move || px(state.ui_small_px()))
                                                .text_color(move || {
                                                    tok(state.appearance.get(), "foreground")
                                                })
                                                .number_of_lines(1),
                                        )
                                        .when_some(m_ident, |v, ident| {
                                            v.child(
                                                text(ident)
                                                    .font_family("monospace")
                                                    .text_size(move || px(state.ui_caption_px()))
                                                    .text_color(move || {
                                                        tok(state.appearance.get(), "fg-dim")
                                                    })
                                                    .number_of_lines(1),
                                            )
                                        })
                                        .child(
                                            text(
                                                remote_ver
                                                    .map(|v| format!("v{v}"))
                                                    .unwrap_or_else(|| "v?".to_owned()),
                                            )
                                            .font_family("monospace")
                                            .text_size(move || px(state.ui_caption_px()))
                                            .text_color(move || {
                                                if behind && online {
                                                    tok(state.appearance.get(), "status-blocked")
                                                } else {
                                                    tok(state.appearance.get(), "fg-dim")
                                                }
                                            }),
                                        ),
                                )
                                .child(if !online {
                                    text(move || state.t("settings.hcRemoteOffline"))
                                        .text_size(move || px(state.ui_caption_px()))
                                        .text_color(move || tok(state.appearance.get(), "fg-dim"))
                                        .into_element()
                                } else if matches!(
                                    u_state,
                                    Some(HcMachineUpdateState::Updating)
                                ) {
                                    text(move || state.t("settings.hcRemoteUpdating"))
                                        .text_size(move || px(state.ui_caption_px()))
                                        .text_color(move || tok(state.appearance.get(), "fg-muted"))
                                        .into_element()
                                } else if behind
                                    || matches!(u_state, Some(HcMachineUpdateState::Failed(_)))
                                {
                                    let is_retry =
                                        matches!(u_state, Some(HcMachineUpdateState::Failed(_)));
                                    view()
                                        .role(AccessibilityRole::Button)
                                        .h(px(24.0))
                                        .px(px(9.0))
                                        .rounded(px(6.0))
                                        .items_center()
                                        .justify_center()
                                        .border_1()
                                        .bg(move || {
                                            color_alpha(tok(state.appearance.get(), "primary"), 0.12)
                                        })
                                        .border_color(move || {
                                            color_alpha(tok(state.appearance.get(), "primary"), 0.30)
                                        })
                                        .transition()
                                        .duration(move || {
                                            scaled_ms(state.motion_mode.get(), HOVER_MS)
                                        })
                                        .active(|s| s.scale(0.96))
                                        .on_press(move || {
                                            state.update_remote_hc(m_name_btn.clone())
                                        })
                                        .child(
                                            text(move || {
                                                if is_retry {
                                                    state.t("settings.hcRetry")
                                                } else {
                                                    state.t("settings.hcRemoteUpdate")
                                                }
                                            })
                                            .text_size(move || px(state.ui_caption_px()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || {
                                                tok(state.appearance.get(), "foreground")
                                            }),
                                        )
                                        .into_element()
                                } else if let Some(HcMachineUpdateState::Updated(v)) = u_state {
                                    text(state.tf("settings.hcRemoteUpdated", &[("ver", &v)]))
                                        .text_size(move || px(state.ui_caption_px()))
                                        .text_color(move || tok(state.appearance.get(), "status-done"))
                                        .into_element()
                                } else {
                                    text(move || state.t("settings.hcRemoteSynced"))
                                        .text_size(move || px(state.ui_caption_px()))
                                        .text_color(move || tok(state.appearance.get(), "fg-muted"))
                                        .into_element()
                                }),
                        );
                    let row_item = if let Some(err) = err_msg {
                        row_item.child(
                            text(err)
                                .text_size(move || px(state.ui_caption_px()))
                                .text_color(move || tok(state.appearance.get(), "status-error"))
                                .number_of_lines(2),
                        )
                    } else {
                        row_item
                    };
                    rows = rows.child(row_item);
                }
                rows.into_element()
            })),
    )
}

fn ext_state_label(state: AppState, state_id: &str) -> &'static str {
    match state_id {
        "running" => state.t("settings.extRunning"),
        "trial" => state.t("settings.extTrial"),
        "disabled" => state.t("settings.extDisabled"),
        "incompatible" => state.t("settings.extIncompatible"),
        _ => state.t("settings.extFailed"),
    }
}

fn extensions_settings_card(state: AppState) -> impl IntoElement {
    settings_card(
        state,
        "settings.extensions",
        view()
            .flex_col()
            .gap(px(8.0))
            .child(
                text(move || state.t("settings.extensionsDesc"))
                    .text_size(move || px(state.ui_small_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
            )
            .child(dynamic(move || {
                let list = crate::native::ext_bridge::extensions().get();
                if list.is_empty() {
                    return text(move || state.t("settings.extensionsEmpty"))
                        .text_size(move || px(state.ui_small_px()))
                        .text_color(move || tok(state.appearance.get(), "fg-muted"))
                        .into_element();
                }
                let panels = crate::native::ext_bridge::panels().get();
                let mut col = view().flex_col().gap(px(8.0));
                for ext in list {
                    let id_disable = ext.id.clone();
                    let id_uninstall = ext.id.clone();
                    let disabled = ext.state == "disabled";
                    let state_text = ext_state_label(state, &ext.state).to_owned();
                    let meta = format!("v{} · build {}", ext.version, ext.build);
                    let mut row = view()
                        .flex_col()
                        .gap(px(6.0))
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(move || glass_hairline(state))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    view()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .child(
                                            text(ext.id.clone())
                                                .font_family("monospace")
                                                .text_size(move || px(state.ui_small_px()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(move || {
                                                    tok(state.appearance.get(), "foreground")
                                                })
                                                .number_of_lines(1),
                                        )
                                        .child(
                                            text(format!("{meta} · {state_text}"))
                                                .text_size(move || px(state.ui_caption_px()))
                                                .text_color(move || {
                                                    tok(state.appearance.get(), "fg-muted")
                                                })
                                                .number_of_lines(1),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            view()
                                                .role(AccessibilityRole::Button)
                                                .h(px(24.0))
                                                .px(px(10.0))
                                                .rounded(px(6.0))
                                                .items_center()
                                                .justify_center()
                                                .border_1()
                                                .border_color(move || glass_hairline(state))
                                                .bg(move || {
                                                    hover_surface_bg(
                                                        state.appearance.get_untracked(),
                                                        state.glass_on.get_untracked(),
                                                    )
                                                })
                                                .transition()
                                                .duration(move || {
                                                    scaled_ms(state.motion_mode.get(), HOVER_MS)
                                                })
                                                .active(|s| s.scale(0.96))
                                                .on_press(move || {
                                                    let action = if disabled {
                                                        format!("enable:{id_disable}")
                                                    } else {
                                                        format!("disable:{id_disable}")
                                                    };
                                                    crate::native::ext_bridge::request_extension_action(
                                                        &action,
                                                    );
                                                })
                                                .child(
                                                    text(move || {
                                                        if disabled {
                                                            state.t("settings.extEnable")
                                                        } else {
                                                            state.t("settings.extDisable")
                                                        }
                                                    })
                                                    .text_size(move || {
                                                        px(state.ui_small_px())
                                                    })
                                                    .text_color(move || {
                                                        tok(state.appearance.get(), "foreground")
                                                    }),
                                                ),
                                        )
                                        .child(
                                            view()
                                                .role(AccessibilityRole::Button)
                                                .h(px(24.0))
                                                .px(px(10.0))
                                                .rounded(px(6.0))
                                                .items_center()
                                                .justify_center()
                                                .border_1()
                                                .border_color(move || glass_hairline(state))
                                                .transition()
                                                .duration(move || {
                                                    scaled_ms(state.motion_mode.get(), HOVER_MS)
                                                })
                                                .active(|s| s.scale(0.96))
                                                .on_press(move || {
                                                    let action = format!("uninstall:{id_uninstall}");
                                                    crate::native::ext_bridge::request_extension_action(
                                                        &action,
                                                    );
                                                })
                                                .child(
                                                    text(move || state.t("settings.extUninstall"))
                                                        .text_size(move || {
                                                            px(state.ui_small_px())
                                                        })
                                                        .text_color(move || {
                                                            tok(state.appearance.get(), "destructive")
                                                        }),
                                                ),
                                        ),
                                ),
                        );
                    for p in panels.iter().filter(|p| p.ext_id == ext.id) {
                        let ext_id = p.ext_id.clone();
                        let panel_id = p.panel_id.clone();
                        let title = p.title.clone();
                        row = row.child(
                            view()
                                .role(AccessibilityRole::Button)
                                .h(px(24.0))
                                .px(px(8.0))
                                .rounded(px(6.0))
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .transition()
                                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                .hover(move |s| {
                                    s.bg(hover_surface_bg(
                                        state.appearance.get_untracked(),
                                        state.glass_on.get_untracked(),
                                    ))
                                })
                                .on_press(move || {
                                    state.open_extension_panel(
                                        None,
                                        None,
                                        &ext_id,
                                        &panel_id,
                                        &title,
                                    );
                                    state.overlay.set(OverlayKind::None);
                                })
                                .child(icon(
                                    IconName::Sparkles,
                                    11.0,
                                    state.appearance,
                                    "fg-secondary",
                                ))
                                .child(
                                    text(p.title.clone())
                                        .text_size(move || px(state.ui_small_px()))
                                        .text_color(move || {
                                            tok(state.appearance.get(), "fg-secondary")
                                        }),
                                ),
                        );
                    }
                    col = col.child(row);
                }
                col.into_element()
            })),
    )
}

fn update_settings_card(state: AppState) -> impl IntoElement {
    settings_card(
        state,
        "settings.update",
        view()
            .flex_col()
            .gap(px(8.0))
            .child(
                text(move || state.t("settings.updateDesc"))
                    .text_size(move || px(state.ui_small_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
            )
            .child(
                text(move || {
                    let version = crate::native::updater::display_version();
                    format!(
                        "{} · {}",
                        state.tf("settings.updateVersion", &[("ver", &version)]),
                        update_status_text(state)
                    )
                })
                .text_size(move || px(state.ui_small_px()))
                .text_color(move || tok(state.appearance.get(), "fg-secondary")),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(update_action_button(state)),
            ),
    )
}

fn font_picker_row(
    state: AppState,
    picker_id: &'static str,
    open_picker: Signal<Option<&'static str>>,
    label_key: &'static str,
    auto_key: &'static str,
    value: Signal<String>,
    fonts: std::rc::Rc<Vec<String>>,
    is_mono_preview: bool,
) -> impl IntoElement {
    let is_open = move || open_picker.get() == Some(picker_id);
    let query = signal(String::new());
    let hovered = signal(false);
    let fonts_list = fonts.clone();
    // What the empty value shows: the actual default family for this machine
    // (e.g. `MesloLGM Nerd Font` / `Microsoft YaHei` on Windows when installed).
    let auto_label = move || -> String {
        match auto_key {
            "settings.fontAutoMono" => state.tf(
                "settings.fontAutoNamed",
                &[("name", crate::ui::tokens::default_mono_family())],
            ),
            "settings.fallbackNone" => {
                let fb = crate::ui::tokens::default_fallback_family();
                if fb.is_empty() {
                    state.t("settings.fallbackNone").to_owned()
                } else {
                    state.tf("settings.fallbackDefaultNamed", &[("name", fb)])
                }
            }
            _ => state.t(auto_key).to_owned(),
        }
    };

    view()
        .flex_col()
        .gap(px(6.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(move || state.t(label_key))
                        .text_size(move || px(state.ui_small_px()))
                        .text_color(move || tok(state.appearance.get(), "fg-secondary"))
                        .flex_shrink_0(),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            view()
                                .role(AccessibilityRole::Button)
                                .h(px(26.0))
                                .w(px(210.0))
                                .px(px(10.0))
                                .rounded(px(7.0))
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .border_1()
                                .bg(move || {
                                    let dark = state.appearance.get() == AppearanceMode::Dark;
                                    if is_open() {
                                        if dark { white_a(0.10) } else { slate_a(0.08) }
                                    } else if hovered.get() {
                                        if dark { white_a(0.08) } else { slate_a(0.06) }
                                    } else if dark {
                                        white_a(0.05)
                                    } else {
                                        slate_a(0.04)
                                    }
                                })
                                .border_color(move || {
                                    let app = state.appearance.get();
                                    if is_open() {
                                        color_alpha(
                                            tok(app, "primary"),
                                            if app == AppearanceMode::Dark { 0.55 } else { 0.45 },
                                        )
                                    } else {
                                        glass_hairline(state)
                                    }
                                })
                                .transition()
                                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                .active(|s| s.scale(0.97))
                                .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
                                .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
                                .on_press(move || {
                                    if open_picker.get_untracked() == Some(picker_id) {
                                        open_picker.set(None);
                                    } else {
                                        query.set(String::new());
                                        open_picker.set(Some(picker_id));
                                    }
                                })
                                .child(
                                    text(move || {
                                        let v = value.get();
                                        if v.trim().is_empty() {
                                            auto_label()
                                        } else {
                                            v
                                        }
                                    })
                                    .font_family(move || {
                                        let v = value.get();
                                        if v.trim().is_empty() {
                                            if is_mono_preview {
                                                "monospace".to_owned()
                                            } else {
                                                state.ui_font_stack()
                                            }
                                        } else {
                                            format!("{v}, {}", state.ui_font_stack())
                                        }
                                    })
                                    .text_size(move || px(state.ui_small_px()))
                                    .text_color(move || {
                                        if value.get().trim().is_empty() {
                                            tok(state.appearance.get(), "fg-muted")
                                        } else {
                                            tok(state.appearance.get(), "foreground")
                                        }
                                    })
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .number_of_lines(1),
                                )
                                .child(dynamic(move || {
                                    icon(
                                        if is_open() {
                                            IconName::ChevronDown
                                        } else {
                                            IconName::ChevronRight
                                        },
                                        11.0,
                                        state.appearance,
                                        "fg-muted",
                                    )
                                    .into_element()
                                })),
                        )
                        .child(dynamic(move || {
                            if value.get().trim().is_empty() {
                                return view().into_element();
                            }
                            view()
                                .role(AccessibilityRole::Button)
                                .label(move || state.t("settings.fontReset"))
                                .w(px(24.0))
                                .h(px(24.0))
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
                                .active(|s| s.scale(0.90))
                                .on_press(move || value.set(String::new()))
                                .child(icon(IconName::Close, 10.5, state.appearance, "fg-muted"))
                                .into_element()
                        })),
                ),
        )
        .child({
            let dd_mounted = signal(false);
            let dd_progress = animated_value(0.0);
            let dd_scale = dd_progress.interpolate(&[0.0, 1.0], &[0.98, 1.0]);
            let dd_ty = dd_progress.interpolate(&[0.0, 1.0], &[-4.0, 0.0]);
            let dd_gen = std::rc::Rc::new(std::cell::Cell::new(0u64));
            let prev_dd = std::rc::Rc::new(std::cell::Cell::new(false));
            {
                let dp = dd_progress.clone();
                let dg = dd_gen.clone();
                let pd = prev_dd.clone();
                effect(move || {
                    let open = is_open();
                    if open == pd.get() {
                        return;
                    }
                    pd.set(open);
                    let g = dg.get().wrapping_add(1);
                    dg.set(g);
                    let mode = state.motion_mode.get_untracked();
                    let anim = motion_enabled(mode);
                    let gen_ref = dg.clone();
                    let hp = dp.clone();
                    spawn(async move {
                        if gen_ref.get() != g {
                            return;
                        }
                        if open {
                            dd_mounted.set(true);
                            if anim {
                                hp.set(0.0);
                                hp.spring(1.0, spring_for(mode, "snappy"));
                            } else {
                                hp.set(1.0);
                            }
                        } else if anim {
                            let _ = hp.spring(0.0, spring_for(mode, "snappy")).await;
                            if gen_ref.get() == g {
                                dd_mounted.set(false);
                            }
                        } else {
                            hp.set(0.0);
                            dd_mounted.set(false);
                        }
                    });
                });
            }
            let dp_bind = dd_progress;
            let ds_bind = dd_scale;
            let dt_bind = dd_ty;
            dynamic(move || {
                if !dd_mounted.get() {
                    return view().into_element();
                }
                let list_src = fonts_list.clone();
                view()
                    .bind_opacity(&dp_bind)
                    .bind_scale(&ds_bind)
                    .bind_translate_y(&dt_bind)
                    .rounded(px(8.0))
                    .p(px(6.0))
                    .flex_col()
                    .gap(px(6.0))
                    .border_1()
                    .bg(move || {
                    if state.appearance.get() == AppearanceMode::Dark {
                        black_a(0.28)
                    } else {
                        slate_a(0.04)
                    }
                })
                .border_color(move || glass_hairline(state))
                .child(
                    input()
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(move || glass_hairline(state))
                        .bg(move || {
                            if state.appearance.get() == AppearanceMode::Dark {
                                white_a(0.05)
                            } else {
                                white_a(0.75)
                            }
                        })
                        .text_size(move || px(state.ui_small_px()))
                        .text_color(move || tok(state.appearance.get(), "foreground"))
                        .placeholder(move || state.t("settings.fontSearchPlaceholder"))
                        .value(move || query.get())
                        .auto_focus(true)
                        .on_change(move |v: &str| query.set(v.to_owned()))
                        .on_submit(move |_: &str| {
                            let typed = query.get_untracked().trim().to_owned();
                            if !typed.is_empty() {
                                value.set(typed);
                            }
                            open_picker.set(None);
                        })
                        .on_key_down(move |e: &KeyEvent| {
                            if e.key == "Escape" {
                                open_picker.set(None);
                            }
                        }),
                )
                .child(
                    scroll().h(px(176.0)).child(dynamic(move || {
                        let q = query.get().trim().to_lowercase();
                        let cur = value.get();
                        let mut col = view().flex_col().gap(px(1.0));

                        // Default / Reset row
                        let is_def = cur.trim().is_empty();
                        col = col.child(
                            view()
                                .role(AccessibilityRole::Button)
                                .h(px(26.0))
                                .px(px(8.0))
                                .rounded(px(6.0))
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .bg(move || {
                                    if is_def {
                                        color_alpha(tok(state.appearance.get(), "primary"), 0.14)
                                    } else {
                                        black_a(0.0)
                                    }
                                })
                                .transition()
                                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                .hover(move |s| {
                                    s.bg(hover_surface_bg(
                                        state.appearance.get_untracked(),
                                        state.glass_on.get_untracked(),
                                    ))
                                })
                                .on_press(move || {
                                    value.set(String::new());
                                    open_picker.set(None);
                                })
                                .child(
                                    text(move || auto_label())
                                        .text_size(move || px(state.ui_small_px()))
                                        .font_weight(if is_def {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(move || {
                                            if is_def {
                                                tok(state.appearance.get(), "primary")
                                            } else {
                                                tok(state.appearance.get(), "fg-secondary")
                                            }
                                        }),
                                )
                                .child(
                                    text(move || state.t("settings.fontReset"))
                                        .text_size(move || px(state.ui_caption_px()))
                                        .text_color(move || tok(state.appearance.get(), "fg-dim")),
                                ),
                        );

                        let mut matched = 0usize;
                        for name in list_src.iter() {
                            if !q.is_empty() && !name.to_lowercase().contains(&q) {
                                continue;
                            }
                            matched += 1;
                            if matched > 80 {
                                break;
                            }
                            let selected = cur.eq_ignore_ascii_case(name);
                            let pick_name = name.clone();
                            let disp_name = name.clone();
                            let preview_fam = name.clone();
                            col = col.child(
                                view()
                                    .role(AccessibilityRole::Button)
                                    .h(px(26.0))
                                    .px(px(8.0))
                                    .rounded(px(6.0))
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .bg(move || {
                                        if selected {
                                            color_alpha(
                                                tok(state.appearance.get(), "primary"),
                                                0.16,
                                            )
                                        } else {
                                            black_a(0.0)
                                        }
                                    })
                                    .transition()
                                    .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                    .hover(move |s| {
                                        s.bg(hover_surface_bg(
                                            state.appearance.get_untracked(),
                                            state.glass_on.get_untracked(),
                                        ))
                                    })
                                    .on_press(move || {
                                        value.set(pick_name.clone());
                                        open_picker.set(None);
                                    })
                                    .child(
                                        text(disp_name)
                                            .font_family(move || {
                                                format!("{preview_fam}, {}", state.ui_font_stack())
                                            })
                                            .text_size(move || px(state.ui_small_px()))
                                            .font_weight(if selected {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(move || {
                                                if selected {
                                                    tok(state.appearance.get(), "primary")
                                                } else {
                                                    tok(state.appearance.get(), "foreground")
                                                }
                                            })
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .number_of_lines(1),
                                    ),
                            );
                        }
                        if matched == 0 {
                            col = col.child(
                                view().px(px(8.0)).py(px(10.0)).child(
                                    text(move || state.t("settings.fontNoMatch"))
                                        .text_size(move || px(state.ui_small_px()))
                                        .text_color(move || tok(state.appearance.get(), "fg-dim")),
                                ),
                            );
                        }
                        col.into_element()
                    })),
                )
                .into_element()
            })
        })
}

fn size_stepper_row(
    state: AppState,
    label_key: &'static str,
    value: Signal<f32>,
    step: f32,
    min: f32,
    max: f32,
    suffix_note: impl Fn() -> String + 'static,
) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    text(move || state.t(label_key))
                        .text_size(move || px(state.ui_small_px()))
                        .text_color(move || tok(state.appearance.get(), "fg-secondary")),
                )
                .child(
                    text(suffix_note)
                        .text_size(move || px(state.ui_caption_px()))
                        .text_color(move || tok(state.appearance.get(), "fg-dim")),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(seg_option(state, "−", || false, move || {
                    value.update(|s| {
                        *s = ((*s - step) * 10.0).round() / 10.0;
                        *s = s.max(min);
                    });
                }))
                .child(
                    view()
                        .min_w(px(36.0))
                        .items_center()
                        .justify_center()
                        .child(
                            text(move || {
                                let v = value.get();
                                if (v.fract()).abs() < 0.01 {
                                    format!("{v:.0}")
                                } else {
                                    format!("{v:.1}")
                                }
                            })
                            .font_family("monospace")
                            .text_size(move || px(state.ui_small_px()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || tok(state.appearance.get(), "foreground")),
                        ),
                )
                .child(seg_option(state, "+", || false, move || {
                    value.update(|s| {
                        *s = ((*s + step) * 10.0).round() / 10.0;
                        *s = s.min(max);
                    });
                })),
        )
}

fn line_height_row(
    state: AppState,
    value: Signal<f32>,
    presets: &'static [(&'static str, f32)],
) -> impl IntoElement {
    let mut group = view().flex_row().gap(px(4.0));
    for &(label, ratio) in presets {
        group = group.child(seg_option(
            state,
            label,
            move || (value.get() - ratio).abs() < 0.01,
            move || value.set(ratio),
        ));
    }
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            text(move || state.t("settings.lineHeight"))
                .text_size(move || px(state.ui_small_px()))
                .text_color(move || tok(state.appearance.get(), "fg-secondary")),
        )
        .child(group)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsCategory {
    General,
    Appearance,
    Motion,
    Workspace,
    Editor,
    Terminal,
    Updates,
    Extensions,
}

impl SettingsCategory {
    const ALL: [Self; 8] = [
        Self::General,
        Self::Appearance,
        Self::Motion,
        Self::Workspace,
        Self::Editor,
        Self::Terminal,
        Self::Updates,
        Self::Extensions,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Appearance => "appearance",
            Self::Motion => "motion",
            Self::Workspace => "workspace",
            Self::Editor => "editor",
            Self::Terminal => "terminal",
            Self::Updates => "updates",
            Self::Extensions => "extensions",
        }
    }

    fn title_key(self) -> &'static str {
        match self {
            Self::General => "settings.cat.general",
            Self::Appearance => "settings.cat.appearance",
            Self::Motion => "settings.cat.motion",
            Self::Workspace => "settings.cat.workspace",
            Self::Editor => "settings.cat.editor",
            Self::Terminal => "settings.cat.terminal",
            Self::Updates => "settings.cat.updates",
            Self::Extensions => "settings.cat.extensions",
        }
    }

    fn desc_key(self) -> &'static str {
        match self {
            Self::General => "settings.cat.generalDesc",
            Self::Appearance => "settings.cat.appearanceDesc",
            Self::Motion => "settings.cat.motionDesc",
            Self::Workspace => "settings.cat.workspaceDesc",
            Self::Editor => "settings.cat.editorDesc",
            Self::Terminal => "settings.cat.terminalDesc",
            Self::Updates => "settings.cat.updatesDesc",
            Self::Extensions => "settings.cat.extensionsDesc",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::General => IconName::Settings,
            Self::Appearance => IconName::Eye,
            Self::Motion => IconName::Sparkles,
            Self::Workspace => IconName::DockRight,
            Self::Editor => IconName::Code,
            Self::Terminal => IconName::Terminal,
            Self::Updates => IconName::Refresh,
            Self::Extensions => IconName::Grid,
        }
    }
}

struct SettingsEntry {
    cat: SettingsCategory,
    card: Option<&'static str>,
    full_card: bool,
    search_text: String,
    render: Box<dyn Fn() -> AnyElement>,
}

fn make_setting_entry(
    cat: SettingsCategory,
    card: Option<&'static str>,
    title_key: &'static str,
    desc_key: Option<&'static str>,
    keywords: &[&str],
    full_card: bool,
    render: impl Fn() -> AnyElement + 'static,
) -> SettingsEntry {
    let mut parts = vec![
        crate::state::i18n::tr(Locale::ZhCn, title_key).to_lowercase(),
        crate::state::i18n::tr(Locale::En, title_key).to_lowercase(),
        crate::state::i18n::tr(Locale::ZhCn, cat.title_key()).to_lowercase(),
        crate::state::i18n::tr(Locale::En, cat.title_key()).to_lowercase(),
    ];
    if let Some(d) = desc_key {
        parts.push(crate::state::i18n::tr(Locale::ZhCn, d).to_lowercase());
        parts.push(crate::state::i18n::tr(Locale::En, d).to_lowercase());
    }
    for kw in keywords {
        parts.push(kw.to_lowercase());
    }
    SettingsEntry {
        cat,
        card,
        full_card,
        search_text: parts.join("\n"),
        render: Box::new(render),
    }
}

fn render_settings_category(
    state: AppState,
    cat: SettingsCategory,
    entries: &[SettingsEntry],
) -> AnyElement {
    let mut col = view().flex_col().gap(px(14.0));
    let mut i = 0;
    while i < entries.len() {
        let entry = &entries[i];
        if entry.cat != cat {
            i += 1;
            continue;
        }
        if entry.card.is_some() {
            let group = entry.card;
            let mut inner = view().flex_col().gap(px(10.0));
            while i < entries.len() && entries[i].cat == cat && entries[i].card == group {
                inner = inner.child((entries[i].render)());
                i += 1;
            }
            col = col.child(settings_panel(state, inner));
        } else {
            col = col.child((entry.render)());
            i += 1;
        }
    }
    col.into_element()
}

fn settings_search_empty(state: AppState, query: Signal<String>) -> impl IntoElement {
    view()
        .py(px(48.0))
        .w_full()
        .flex_col()
        .items_center()
        .gap(px(8.0))
        .child(icon(IconName::Search, 24.0, state.appearance, "fg-dim"))
        .child(
            text(move || state.t("settings.searchEmpty"))
                .text_size(move || px(state.ui_text_px()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || tok(state.appearance.get(), "foreground")),
        )
        .child(
            text(move || state.t("settings.searchEmptyHint"))
                .text_size(move || px(state.ui_small_px()))
                .text_color(move || tok(state.appearance.get(), "fg-muted")),
        )
        .child(
            view()
                .role(AccessibilityRole::Button)
                .h(px(28.0))
                .px(px(12.0))
                .rounded_full()
                .items_center()
                .justify_center()
                .border_1()
                .bg(move || color_alpha(tok(state.appearance.get(), "primary"), 0.12))
                .border_color(move || color_alpha(tok(state.appearance.get(), "primary"), 0.35))
                .transition()
                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                .active(|s| s.scale(0.96))
                .on_press(move || query.set(String::new()))
                .child(
                    text(move || state.t("settings.clearSearch"))
                        .text_size(move || px(state.ui_small_px()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || tok(state.appearance.get(), "foreground")),
                ),
        )
}

fn render_settings_search(
    state: AppState,
    query: &str,
    query_sig: Signal<String>,
    entries: &[SettingsEntry],
) -> AnyElement {
    let q = query.trim();
    let q_lower = q.to_lowercase();
    let mut total = 0usize;
    let mut sections: Vec<(SettingsCategory, Vec<&SettingsEntry>)> = Vec::new();
    for cat in SettingsCategory::ALL {
        let matched: Vec<&SettingsEntry> = entries
            .iter()
            .filter(|e| e.cat == cat && e.search_text.contains(&q_lower))
            .collect();
        if !matched.is_empty() {
            total += matched.len();
            sections.push((cat, matched));
        }
    }
    let count_s = total.to_string();
    let mut col = view().flex_col().gap(px(14.0)).child(
        text(state.tf(
            "settings.searchSummary",
            &[("query", q), ("count", &count_s)],
        ))
        .text_size(move || px(state.ui_title_px()))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(move || tok(state.appearance.get(), "foreground"))
        .number_of_lines(1),
    );
    if total == 0 {
        col = col.child(settings_search_empty(state, query_sig));
        return col.into_element();
    }
    for (cat, matched) in sections {
        let mut blocks = view().flex_col().gap(px(10.0));
        let mut normal = view().flex_col().gap(px(10.0));
        let mut has_normal = false;
        for e in matched {
            if e.full_card {
                if has_normal {
                    let flushed = std::mem::replace(&mut normal, view().flex_col().gap(px(10.0)));
                    blocks = blocks.child(settings_panel(state, flushed));
                    has_normal = false;
                }
                blocks = blocks.child((e.render)());
            } else {
                normal = normal.child((e.render)());
                has_normal = true;
            }
        }
        if has_normal {
            blocks = blocks.child(settings_panel(state, normal));
        }
        col = col.child(
            view()
                .flex_col()
                .gap(px(6.0))
                .child(
                    text(move || state.t(cat.title_key()))
                        .text_size(move || px(state.ui_caption_px()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || tok(state.appearance.get(), "fg-muted")),
                )
                .child(blocks),
        );
    }
    col.into_element()
}

fn settings_entries(
    state: AppState,
    open_picker: Signal<Option<&'static str>>,
    mono_fonts: std::rc::Rc<Vec<String>>,
    all_fonts: std::rc::Rc<Vec<String>>,
) -> Vec<SettingsEntry> {
    let mut entries = Vec::new();
    let all_fonts_ui_primary = all_fonts.clone();
    let all_fonts_ui_fallback = all_fonts.clone();
    let mono_fonts_editor = mono_fonts.clone();
    let all_fonts_editor_fallback = all_fonts.clone();
    let mono_fonts_term = mono_fonts.clone();
    let all_fonts_term_fallback = all_fonts.clone();

    // ---- 通用 ----
    entries.push(make_setting_entry(
        SettingsCategory::General,
        None,
        "settings.language",
        Some("settings.languageDesc"),
        &["语言", "language", "locale", "中文", "english", "界面语言"],
        false,
        move || {
            settings_row(
                state,
                "settings.language",
                "settings.languageDesc",
                sliding_seg_group(
                    state,
                    move || usize::from(state.locale.get() == Locale::En),
                    vec![
                        (
                            SharedString::from("简体中文"),
                            Box::new(move || {
                                state.locale.set(Locale::ZhCn);
                                state.flash_status(state.t("msg.languageChanged"));
                            }),
                        ),
                        (
                            SharedString::from("English"),
                            Box::new(move || {
                                state.locale.set(Locale::En);
                                state.flash_status(state.t("msg.languageChanged"));
                            }),
                        ),
                    ],
                ),
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::General,
        None,
        "settings.configPath",
        Some("settings.configPathDesc"),
        &["配置", "config", "settings.json", "路径", "path"],
        false,
        move || {
            view()
                .flex_col()
                .gap(px(2.0))
                .child(
                    text(move || state.t("settings.configPath"))
                        .text_size(move || px(state.ui_text_px()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || tok(state.appearance.get(), "foreground")),
                )
                .child(
                    text(move || state.t("settings.configPathDesc"))
                        .text_size(move || px(state.ui_small_px()))
                        .text_color(move || tok(state.appearance.get(), "fg-muted")),
                )
                .child(
                    text(settings_path_string())
                        .font_family("monospace")
                        .text_size(move || px(state.ui_caption_px()))
                        .text_color(move || tok(state.appearance.get(), "fg-dim"))
                        .number_of_lines(1),
                )
                .into_element()
        },
    ));

    // ---- 外观 ----
    entries.push(make_setting_entry(
        SettingsCategory::Appearance,
        None,
        "settings.material",
        Some("settings.materialDesc"),
        &["材质", "material", "mica", "glass", "classic", "云母", "经典", "玻璃"],
        false,
        move || {
            settings_row(
                state,
                "settings.material",
                "settings.materialDesc",
                sliding_seg_group(
                    state,
                    move || usize::from(!state.glass_on.get()),
                    vec![
                        (
                            SharedString::from(state.t("settings.mica")),
                            Box::new(move || state.interface_style.set(InterfaceStyle::Glass)),
                        ),
                        (
                            SharedString::from(state.t("settings.classic")),
                            Box::new(move || state.interface_style.set(InterfaceStyle::Classic)),
                        ),
                    ],
                ),
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Appearance,
        None,
        "settings.colorScheme",
        Some("settings.colorSchemeDesc"),
        &["配色", "颜色", "scheme", "dark", "light", "auto", "深色", "浅色", "自动"],
        false,
        move || {
            settings_row(
                state,
                "settings.colorScheme",
                "settings.colorSchemeDesc",
                sliding_seg_group(
                    state,
                    move || match state.theme_pref.get() {
                        ThemePref::Dark => 0,
                        ThemePref::Light => 1,
                        ThemePref::Auto => 2,
                    },
                    vec![
                        (
                            SharedString::from(state.t("settings.dark")),
                            Box::new(move || state.theme_pref.set(ThemePref::Dark)),
                        ),
                        (
                            SharedString::from(state.t("settings.light")),
                            Box::new(move || state.theme_pref.set(ThemePref::Light)),
                        ),
                        (
                            SharedString::from(state.t("common.auto")),
                            Box::new(move || state.theme_pref.set(ThemePref::Auto)),
                        ),
                    ],
                ),
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Appearance,
        None,
        "settings.fileIcons",
        Some("settings.fileIconsDesc"),
        &["文件图标", "icons", "file icon", "catppuccin", "彩色", "单色", "mono"],
        false,
        move || {
            settings_row(
                state,
                "settings.fileIcons",
                "settings.fileIconsDesc",
                sliding_seg_group(
                    state,
                    move || {
                        usize::from(
                            state.file_icon_style.get()
                                == crate::state::types::FileIconStyle::Mono,
                        )
                    },
                    vec![
                        (
                            SharedString::from(state.t("settings.fileIconsColor")),
                            Box::new(move || {
                                state
                                    .file_icon_style
                                    .set(crate::state::types::FileIconStyle::Color)
                            }),
                        ),
                        (
                            SharedString::from(state.t("settings.fileIconsMono")),
                            Box::new(move || {
                                state
                                    .file_icon_style
                                    .set(crate::state::types::FileIconStyle::Mono)
                            }),
                        ),
                    ],
                ),
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Appearance,
        None,
        "settings.themes",
        Some("settings.themesDesc"),
        &["主题", "theme", "配色", "color", "dark", "light", "夜间", "日间"],
        true,
        move || theme_picker_card(state).into_element(),
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Appearance,
        Some("settings.uiSection"),
        "settings.primaryFont",
        None,
        &["界面", "ui", "字体", "font", "默认字体", "primary"],
        false,
        move || {
            let fonts = all_fonts_ui_primary.clone();
            font_picker_row(
                state,
                "ui.primary",
                open_picker,
                "settings.primaryFont",
                "settings.fontAutoUi",
                state.ui_font_family,
                fonts,
                false,
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Appearance,
        Some("settings.uiSection"),
        "settings.fallbackFont",
        None,
        &["界面", "ui", "字体", "font", "fallback", "回退"],
        false,
        move || {
            let fonts = all_fonts_ui_fallback.clone();
            font_picker_row(
                state,
                "ui.fallback",
                open_picker,
                "settings.fallbackFont",
                "settings.fallbackNone",
                state.ui_fallback_font_family,
                fonts,
                false,
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Appearance,
        Some("settings.uiSection"),
        "settings.fontSize",
        None,
        &["字号", "大小", "size", "字体", "font", "界面", "ui"],
        false,
        move || {
            view()
                .flex_col()
                .gap(px(10.0))
                .child(size_stepper_row(
                    state,
                    "settings.fontSize",
                    state.ui_font_size,
                    1.0,
                    crate::ui::tokens::MIN_UI_FONT_SIZE,
                    crate::ui::tokens::MAX_UI_FONT_SIZE,
                    move || {
                        format!(
                            "{} / {}",
                            state.ui_small_px() as u32,
                            state.ui_badge_px() as u32
                        )
                    },
                ))
                .child(
                    view()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(move || {
                            if state.appearance.get() == AppearanceMode::Dark {
                                black_a(0.22)
                            } else {
                                slate_a(0.035)
                            }
                        })
                        .child(
                            text(move || state.t("settings.fontPreviewUi"))
                                .font_family(move || state.ui_font_stack())
                                .text_size(move || px(state.ui_text_px()))
                                .text_color(move || tok(state.appearance.get(), "foreground"))
                                .number_of_lines(1),
                        ),
                )
                .into_element()
        },
    ));

    // ---- 动效 ----
    entries.push(make_setting_entry(
        SettingsCategory::Motion,
        None,
        "settings.motion",
        Some("settings.motionDesc"),
        &["动效", "动画", "motion", "animation", "流畅", "轻快", "关闭"],
        false,
        move || {
            settings_row(
                state,
                "settings.motion",
                "settings.motionDesc",
                sliding_seg_group(
                    state,
                    move || match state.motion_mode.get() {
                        MotionMode::Fluid => 0,
                        MotionMode::Snappy => 1,
                        MotionMode::Off => 2,
                    },
                    vec![
                        (
                            SharedString::from(state.t("settings.motionFluid")),
                            Box::new(move || state.motion_mode.set(MotionMode::Fluid)),
                        ),
                        (
                            SharedString::from(state.t("settings.motionSnappy")),
                            Box::new(move || state.motion_mode.set(MotionMode::Snappy)),
                        ),
                        (
                            SharedString::from(state.t("settings.motionOff")),
                            Box::new(move || state.motion_mode.set(MotionMode::Off)),
                        ),
                    ],
                ),
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Motion,
        None,
        "settings.agentAnim",
        Some("settings.agentAnimDesc"),
        &["agent", "状态", "动画", "animation", "弧线", "三点", "呼吸", "arc", "dots", "pulse"],
        false,
        move || agent_anim_picker(state.clone()).into_element(),
    ));

    // ---- 工作区 ----
    entries.push(make_setting_entry(
        SettingsCategory::Workspace,
        None,
        "settings.roadmap",
        Some("settings.roadmapDesc"),
        &["阶段", "phase", "预览", "roadmap", "编辑器", "终端"],
        false,
        move || {
            settings_row(
                state,
                "settings.roadmap",
                "settings.roadmapDesc",
                sliding_seg_group(
                    state,
                    move || usize::from(state.phase_mode.get() == PhaseMode::Phase2),
                    vec![
                        (
                            SharedString::from("Phase 1"),
                            Box::new(move || state.phase_mode.set(PhaseMode::Phase1)),
                        ),
                        (
                            SharedString::from("Phase 2"),
                            Box::new(move || state.phase_mode.set(PhaseMode::Phase2)),
                        ),
                    ],
                ),
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Workspace,
        None,
        "settings.rightDock",
        Some("settings.rightDockDesc"),
        &["右侧", "dock", "agents", "停靠栏", "布局", "layout"],
        false,
        move || {
            settings_row(
                state,
                "settings.rightDock",
                "settings.rightDockDesc",
                sliding_seg_group(
                    state,
                    move || usize::from(!state.agents_dock_right.get()),
                    vec![
                        (
                            SharedString::from(state.t("common.on")),
                            Box::new(move || state.agents_dock_right.set(true)),
                        ),
                        (
                            SharedString::from(state.t("common.off")),
                            Box::new(move || state.agents_dock_right.set(false)),
                        ),
                    ],
                ),
            )
            .into_element()
        },
    ));

    // ---- 编辑器 ----
    entries.push(make_setting_entry(
        SettingsCategory::Editor,
        Some("settings.editorSection"),
        "settings.primaryFont",
        None,
        &["编辑器", "editor", "字体", "font", "等宽", "mono", "默认字体"],
        false,
        move || {
            let fonts = mono_fonts_editor.clone();
            font_picker_row(
                state,
                "editor.primary",
                open_picker,
                "settings.primaryFont",
                "settings.fontAutoMono",
                state.editor_font_family,
                fonts,
                true,
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Editor,
        Some("settings.editorSection"),
        "settings.fallbackFont",
        None,
        &["编辑器", "editor", "字体", "font", "fallback", "回退"],
        false,
        move || {
            let fonts = all_fonts_editor_fallback.clone();
            font_picker_row(
                state,
                "editor.fallback",
                open_picker,
                "settings.fallbackFont",
                "settings.fallbackNone",
                state.editor_fallback_font_family,
                fonts,
                false,
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Editor,
        Some("settings.editorSection"),
        "settings.fontSize",
        None,
        &["编辑器", "editor", "字号", "大小", "size", "字体", "font"],
        false,
        move || {
            size_stepper_row(
                state,
                "settings.fontSize",
                state.editor_font_size,
                0.5,
                crate::ui::tokens::MIN_EDITOR_FONT_SIZE,
                crate::ui::tokens::MAX_EDITOR_FONT_SIZE,
                move || format!("{}px", state.editor_line_height_px() as u32),
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Editor,
        Some("settings.editorSection"),
        "settings.lineHeight",
        None,
        &["编辑器", "editor", "行高", "line height", "间距", "排版"],
        false,
        move || {
            view()
                .flex_col()
                .gap(px(10.0))
                .child(line_height_row(
                    state,
                    state.editor_line_height,
                    &[("1.3", 1.3), ("1.4", 1.4), ("1.5", 1.5), ("1.65", 1.65)],
                ))
                .child(
                    view()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(move || {
                            if state.appearance.get() == AppearanceMode::Dark {
                                black_a(0.22)
                            } else {
                                slate_a(0.035)
                            }
                        })
                        .child(
                            text(move || state.t("settings.fontPreviewCode"))
                                .font_family(move || state.editor_font_stack())
                                .text_size(move || px(state.editor_font_size.get()))
                                .text_color(move || tok(state.appearance.get(), "foreground"))
                                .number_of_lines(1),
                        ),
                )
                .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Editor,
        Some("settings.editorSection"),
        "settings.minimap",
        Some("settings.minimapDesc"),
        &["缩略图", "minimap", "编辑器", "editor", "滚动", "概览"],
        false,
        move || {
            settings_row(
                state,
                "settings.minimap",
                "settings.minimapDesc",
                sliding_seg_group(
                    state,
                    move || usize::from(!state.editor_minimap.get()),
                    vec![
                        (
                            SharedString::from(state.t("common.on")),
                            Box::new(move || state.editor_minimap.set(true)),
                        ),
                        (
                            SharedString::from(state.t("common.off")),
                            Box::new(move || state.editor_minimap.set(false)),
                        ),
                    ],
                ),
            )
            .into_element()
        },
    ));

    // ---- 终端 ----
    entries.push(make_setting_entry(
        SettingsCategory::Terminal,
        Some("settings.terminal"),
        "settings.defaultShell",
        Some("settings.defaultShellDesc"),
        &["终端", "terminal", "shell", "pwsh", "powershell", "bash", "zsh", "默认终端"],
        false,
        move || {
            view()
                .flex_col()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            text(move || state.t("settings.defaultShell"))
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-secondary")),
                        )
                        .child(
                            text(move || state.t("settings.defaultShellDesc"))
                                .text_size(move || px(state.ui_caption_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-muted")),
                        ),
                )
                .child(sliding_seg_group(
                    state,
                    move || {
                        let cur = state.term_default_shell.get();
                        DefaultShell::platform_options()
                            .iter()
                            .position(|o| *o == cur)
                            .unwrap_or(0)
                    },
                    DefaultShell::platform_options()
                        .iter()
                        .map(|opt| {
                            let opt = *opt;
                            let label = if opt == DefaultShell::Auto {
                                SharedString::from(state.t("common.auto"))
                            } else {
                                SharedString::from(opt.display_name())
                            };
                            (
                                label,
                                Box::new(move || {
                                    state.term_default_shell.set(opt);
                                    state.flash_status(state.tf(
                                        "msg.shellChanged",
                                        &[("shell", opt.display_name())],
                                    ));
                                }) as Box<dyn Fn()>,
                            )
                        })
                        .collect(),
                ))
                .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Terminal,
        Some("settings.terminal"),
        "settings.primaryFont",
        None,
        &["终端", "terminal", "字体", "font", "等宽", "mono", "默认字体"],
        false,
        move || {
            let fonts = mono_fonts_term.clone();
            font_picker_row(
                state,
                "term.primary",
                open_picker,
                "settings.primaryFont",
                "settings.fontAutoMono",
                state.term_font_family,
                fonts,
                true,
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Terminal,
        Some("settings.terminal"),
        "settings.fallbackFont",
        None,
        &["终端", "terminal", "字体", "font", "fallback", "回退"],
        false,
        move || {
            let fonts = all_fonts_term_fallback.clone();
            font_picker_row(
                state,
                "term.fallback",
                open_picker,
                "settings.fallbackFont",
                "settings.fallbackNone",
                state.term_fallback_font_family,
                fonts,
                false,
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Terminal,
        Some("settings.terminal"),
        "settings.fontSize",
        None,
        &["终端", "terminal", "字号", "大小", "size", "字体", "font"],
        false,
        move || {
            size_stepper_row(
                state,
                "settings.fontSize",
                state.term_font_size,
                0.5,
                crate::ui::tokens::MIN_TERM_FONT_SIZE,
                crate::ui::tokens::MAX_TERM_FONT_SIZE,
                move || {
                    let lh = crate::ui::tokens::snapped_line_height(
                        state.term_font_size.get(),
                        state.term_line_height.get(),
                    );
                    format!("{}px", lh as u32)
                },
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Terminal,
        Some("settings.terminal"),
        "settings.lineHeight",
        None,
        &["终端", "terminal", "行高", "line height", "间距", "排版"],
        false,
        move || {
            line_height_row(
                state,
                state.term_line_height,
                &[("1.2", 1.2), ("1.36", 1.36), ("1.5", 1.5), ("1.65", 1.65)],
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Terminal,
        Some("settings.terminal"),
        "settings.fontWeight",
        None,
        &["终端", "terminal", "字重", "weight", "字体", "font"],
        false,
        move || {
            settings_inline_row(
                state,
                "settings.fontWeight",
                sliding_seg_group(
                    state,
                    move || {
                        let w = state.term_font_weight.get();
                        if w <= 450 {
                            0
                        } else if w < 550 {
                            1
                        } else {
                            2
                        }
                    },
                    vec![
                        (
                            SharedString::from(state.t("settings.weightRegular")),
                            Box::new(move || state.term_font_weight.set(400)),
                        ),
                        (
                            SharedString::from(state.t("settings.weightMedium")),
                            Box::new(move || state.term_font_weight.set(500)),
                        ),
                        (
                            SharedString::from(state.t("settings.weightSemiBold")),
                            Box::new(move || state.term_font_weight.set(600)),
                        ),
                    ],
                ),
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Terminal,
        Some("settings.terminal"),
        "settings.scrolling",
        None,
        &["终端", "terminal", "滚轮", "滚动", "scrolling", "平滑", "即时"],
        false,
        move || {
            settings_inline_row(
                state,
                "settings.scrolling",
                sliding_seg_group(
                    state,
                    move || usize::from(!state.term_smooth_scroll.get()),
                    vec![
                        (
                            SharedString::from(state.t("settings.scrollSmooth")),
                            Box::new(move || state.term_smooth_scroll.set(true)),
                        ),
                        (
                            SharedString::from(state.t("settings.scrollInstant")),
                            Box::new(move || state.term_smooth_scroll.set(false)),
                        ),
                    ],
                ),
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Terminal,
        Some("settings.terminal"),
        "settings.cursorGlide",
        None,
        &["终端", "terminal", "光标", "cursor", "滑行", "glide"],
        false,
        move || {
            settings_inline_row(
                state,
                "settings.cursorGlide",
                sliding_seg_group(
                    state,
                    move || usize::from(!state.term_cursor_glide.get()),
                    vec![
                        (
                            SharedString::from(state.t("common.on")),
                            Box::new(move || state.term_cursor_glide.set(true)),
                        ),
                        (
                            SharedString::from(state.t("common.off")),
                            Box::new(move || state.term_cursor_glide.set(false)),
                        ),
                    ],
                ),
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Terminal,
        Some("settings.terminal"),
        "settings.cursorBlink",
        None,
        &["终端", "terminal", "光标", "cursor", "闪烁", "blink"],
        false,
        move || {
            settings_inline_row(
                state,
                "settings.cursorBlink",
                sliding_seg_group(
                    state,
                    move || usize::from(!state.term_cursor_blink.get()),
                    vec![
                        (
                            SharedString::from(state.t("common.on")),
                            Box::new(move || state.term_cursor_blink.set(true)),
                        ),
                        (
                            SharedString::from(state.t("common.off")),
                            Box::new(move || state.term_cursor_blink.set(false)),
                        ),
                    ],
                ),
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Terminal,
        Some("settings.terminal"),
        "settings.cursorRounded",
        None,
        &["终端", "terminal", "光标", "cursor", "圆角", "rounded"],
        false,
        move || {
            settings_inline_row(
                state,
                "settings.cursorRounded",
                sliding_seg_group(
                    state,
                    move || usize::from(!state.term_cursor_rounded.get()),
                    vec![
                        (
                            SharedString::from(state.t("common.on")),
                            Box::new(move || state.term_cursor_rounded.set(true)),
                        ),
                        (
                            SharedString::from(state.t("common.off")),
                            Box::new(move || state.term_cursor_rounded.set(false)),
                        ),
                    ],
                ),
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Terminal,
        Some("settings.terminal"),
        "settings.win32Input",
        None,
        &["终端", "terminal", "win32", "input", "输入", "win32-input-mode"],
        false,
        move || {
            settings_inline_row(
                state,
                "settings.win32Input",
                sliding_seg_group(
                    state,
                    move || usize::from(state.term_win32_input.get()),
                    vec![
                        (
                            SharedString::from(state.t("common.off")),
                            Box::new(move || state.term_win32_input.set(false)),
                        ),
                        (
                            SharedString::from(state.t("common.on")),
                            Box::new(move || state.term_win32_input.set(true)),
                        ),
                    ],
                ),
            )
            .into_element()
        },
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Terminal,
        Some("settings.terminal"),
        "settings.diagnosticsBar",
        None,
        &["终端", "terminal", "诊断", "diagnostics", "状态栏", "debug"],
        false,
        move || {
            settings_inline_row(
                state,
                "settings.diagnosticsBar",
                sliding_seg_group(
                    state,
                    move || usize::from(state.term_show_debug_bar.get()),
                    vec![
                        (
                            SharedString::from(state.t("settings.hidden")),
                            Box::new(move || state.term_show_debug_bar.set(false)),
                        ),
                        (
                            SharedString::from(state.t("common.show")),
                            Box::new(move || state.term_show_debug_bar.set(true)),
                        ),
                    ],
                ),
            )
            .into_element()
        },
    ));

    // ---- 更新 ----
    entries.push(make_setting_entry(
        SettingsCategory::Updates,
        None,
        "settings.update",
        Some("settings.updateDesc"),
        &["更新", "update", "版本", "version", "升级"],
        true,
        move || update_settings_card(state).into_element(),
    ));
    entries.push(make_setting_entry(
        SettingsCategory::Updates,
        None,
        "settings.hcTitle",
        Some("settings.hcDesc"),
        &["herdr", "hc", "herdr-core", "更新", "update", "远程", "remote", "主机"],
        true,
        move || herdr_core_settings_card(state).into_element(),
    ));

    // ---- 扩展 ----
    entries.push(make_setting_entry(
        SettingsCategory::Extensions,
        None,
        "settings.extensions",
        Some("settings.extensionsDesc"),
        &["插件", "扩展", "extension", "plugin", "nshpkg"],
        true,
        move || extensions_settings_card(state).into_element(),
    ));

    entries
}

fn settings_modal(state: AppState) -> impl IntoElement {
    let mono_favs = [
        "Cascadia Mono",
        "Cascadia Code",
        "JetBrains Mono",
        "Fira Code",
        "Hack",
        "Iosevka",
        "Source Code Pro",
        "MesloLGS NF",
        "Consolas",
        "SF Mono",
        "Menlo",
    ];
    let cjk_ui_favs = [
        "Microsoft YaHei",
        "Microsoft YaHei UI",
        "PingFang SC",
        "Noto Sans SC",
        "Source Han Sans SC",
        "HarmonyOS Sans SC",
        "MiSans",
        "Segoe UI",
        "Inter",
        "SimHei",
        "SimSun",
    ];
    let mono_fonts = std::rc::Rc::new(promote_favorite_fonts(
        installed_monospaced_families(),
        &mono_favs,
    ));
    let all_fonts = std::rc::Rc::new(promote_favorite_fonts(
        installed_families(),
        &cjk_ui_favs,
    ));
    let open_picker: Signal<Option<&'static str>> = signal(None);
    let category: Signal<SettingsCategory> = signal(SettingsCategory::Appearance);
    let query: Signal<String> = signal(String::new());
    let entries = std::rc::Rc::new(settings_entries(state, open_picker, mono_fonts, all_fonts));

    // Container pads 8px; the vertical pill spans the same content width as the items.
    let nav_track = SlidingPillTrack::new_vertical(state, 8.0);
    nav_track.bind_active(move || Some(category.get().id().to_owned()), || true);

    // Subtle fade/slide when switching category or entering/leaving search results.
    let content_progress = animated_value(1.0);
    let content_ty = content_progress.interpolate(&[0.0, 1.0], &[4.0, 0.0]);
    {
        let cp = content_progress.clone();
        let seq_gen = std::rc::Rc::new(std::cell::Cell::new(0u64));
        let prev_key =
            std::rc::Rc::new(std::cell::Cell::new(SettingsCategory::Appearance.id()));
        effect(move || {
            let q = query.get();
            let cat = category.get();
            let key = if q.trim().is_empty() {
                cat.id()
            } else {
                "search"
            };
            if prev_key.get() == key {
                return;
            }
            prev_key.set(key);
            let mode = state.motion_mode.get_untracked();
            let anim = motion_enabled(mode);
            let g = seq_gen.get().wrapping_add(1);
            seq_gen.set(g);
            let gen_ref = seq_gen.clone();
            let hp = cp.clone();
            spawn(async move {
                if gen_ref.get() != g {
                    return;
                }
                if anim {
                    hp.set(0.0);
                    hp.spring(1.0, spring_for(mode, "snappy"));
                } else {
                    hp.set(1.0);
                }
            });
        });
    }

    let content_scroll_ref = element_ref();
    {
        let scroll_ref = content_scroll_ref.clone();
        effect(move || {
            let _ = query.get();
            let _ = category.get();
            let mode = state.motion_mode.get_untracked();
            let anim = motion_enabled(mode);
            let scroll_ref = scroll_ref.clone();
            spawn(async move {
                scroll_ref.scroll_to(point(px(0.0), px(0.0)), anim);
            });
        });
    }

    let entries_nav = entries.clone();
    let mut nav = view()
        .flex_1()
        .min_h(px(0.0))
        .p(px(8.0))
        .relative()
        .flex_col()
        .gap(px(2.0))
        .element_ref(nav_track.container_ref())
        .child(nav_track.indicator());
    for cat in SettingsCategory::ALL {
        let item_ref = nav_track.register(cat.id());
        let is_active = computed(move || category.get() == cat);
        let entries_q = entries_nav.clone();
        let has_match = move || {
            let q = query.get().trim().to_lowercase();
            q.is_empty()
                || entries_q
                    .iter()
                    .any(|e| e.cat == cat && e.search_text.contains(&q))
        };
        nav = nav.child(
            view()
                .element_ref(&item_ref)
                .role(AccessibilityRole::Button)
                .h(px(32.0))
                .px(px(10.0))
                .rounded_full()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .opacity(move || if has_match() { 1.0_f32 } else { 0.42_f32 })
                .transition()
                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                .hover(move |s| {
                    s.bg(move || {
                        if is_active.get() {
                            black_a(0.0)
                        } else {
                            hover_surface_bg(state.appearance.get(), state.glass_on.get())
                        }
                    })
                })
                .active(|s| s.scale(0.98))
                .on_press(move || {
                    if category.get_untracked() != cat {
                        category.set(cat);
                    }
                    if !query.get_untracked().is_empty() {
                        query.set(String::new());
                    }
                    open_picker.set(None);
                })
                .child(dynamic(move || {
                    icon(
                        cat.icon(),
                        13.5,
                        state.appearance,
                        if is_active.get() { "primary" } else { "fg-muted" },
                    )
                    .into_element()
                }))
                .child(
                    text(move || state.t(cat.title_key()))
                        .text_size(move || px(state.ui_small_px()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            tok(
                                state.appearance.get(),
                                if is_active.get() {
                                    "foreground"
                                } else {
                                    "fg-secondary"
                                },
                            )
                        })
                        .transition()
                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                        .pointer_events(PointerEvents::None),
                ),
        );
    }

    let sidebar = view()
        .w(px(176.0))
        .h_full()
        .flex_shrink_0()
        .flex_col()
        .border_r_1()
        .border_color(move || glass_hairline(state))
        .bg(move || {
            if state.appearance.get() == AppearanceMode::Dark {
                white_a(0.03)
            } else {
                slate_a(0.03)
            }
        })
        .child(nav)
        .child(
            view().px(px(14.0)).py(px(10.0)).flex_shrink_0().child(
                text(format!("v{}", crate::native::updater::display_version()))
                    .text_size(move || px(state.ui_caption_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-dim")),
            ),
        );

    let search_box = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .h(px(28.0))
        .w(px(230.0))
        .px(px(9.0))
        .rounded_full()
        .border_1()
        .bg(move || input_bg(state.appearance.get()))
        .border_color(move || {
            if query.get().trim().is_empty() {
                glass_hairline(state)
            } else {
                color_alpha(
                    tok(state.appearance.get(), "primary"),
                    if state.appearance.get() == AppearanceMode::Dark {
                        0.55
                    } else {
                        0.45
                    },
                )
            }
        })
        .transition()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .child(icon(IconName::Search, 12.0, state.appearance, "fg-muted"))
        .child(
            input()
                .flex_1()
                .min_w(px(0.0))
                .text_size(move || px(state.ui_small_px()))
                .text_color(move || tok(state.appearance.get(), "foreground"))
                .bg(black_a(0.0))
                .placeholder(move || state.t("settings.searchPlaceholder"))
                .value(move || query.get())
                .on_change(move |v: &str| {
                    query.set(v.to_owned());
                    open_picker.set(None);
                }),
        )
        .child(dynamic(move || {
            if query.get().trim().is_empty() {
                return view().into_element();
            }
            view()
                .role(AccessibilityRole::Button)
                .label(move || state.t("settings.clearSearch"))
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
                .active(|s| s.scale(0.90))
                .on_press(move || {
                    query.set(String::new());
                    open_picker.set(None);
                })
                .child(icon(IconName::Close, 9.5, state.appearance, "fg-muted"))
                .into_element()
        }));

    let close_button = view()
        .role(AccessibilityRole::Button)
        .w(px(24.0))
        .h(px(24.0))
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
        .on_press(move || state.overlay.set(OverlayKind::None))
        .child(icon(IconName::Close, 12.0, state.appearance, "fg-muted"));

    let header = view()
        .h(px(42.0))
        .px(px(16.0))
        .flex_row()
        .items_center()
        .justify_between()
        .flex_shrink_0()
        .border_b_1()
        .border_color(move || glass_hairline(state))
        .child(
            text(move || state.t("settings.title"))
                .text_size(move || px(state.ui_title_px()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || tok(state.appearance.get(), "foreground")),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(search_box)
                .child(close_button),
        );

    let entries_dyn = entries.clone();
    let right = view().flex_1().min_w(px(0.0)).min_h(px(0.0)).child(
        scroll()
            .element_ref(&content_scroll_ref)
            .w_full()
            .h_full()
            .child(
            view()
                .p(px(18.0))
                .w_full()
                .flex_col()
                .bind_opacity(&content_progress)
                .bind_translate_y(&content_ty)
                .child(dynamic(move || {
                    let q = query.get();
                    let cat = category.get();
                    if q.trim().is_empty() {
                        view()
                            .flex_col()
                            .gap(px(14.0))
                            .child(
                                view()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        text(move || state.t(cat.title_key()))
                                            .text_size(move || px(state.ui_title_px()))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(move || {
                                                tok(state.appearance.get(), "foreground")
                                            }),
                                    )
                                    .child(
                                        text(move || state.t(cat.desc_key()))
                                            .text_size(move || px(state.ui_small_px()))
                                            .text_color(move || {
                                                tok(state.appearance.get(), "fg-muted")
                                            }),
                                    ),
                            )
                            .child(render_settings_category(state, cat, &entries_dyn))
                            .into_element()
                    } else {
                        render_settings_search(state, &q, query, &entries_dyn)
                    }
                })),
        ),
    );

    backdrop(
        state,
        "center",
        view()
            .w(px(780.0))
            .h(px(640.0))
            .rounded(px(14.0))
            .border_curve(BorderCurve::Continuous)
            .relative()
            .flex_col()
            .child(card_surface_layer_curved(
                14.0,
                BorderCurve::Continuous,
                move || overlay_bg(state.appearance.get(), state.glass_on.get(), true),
                move || overlay_shadow(state.appearance.get(), state.glass_on.get(), false),
            ))
            .child(
                view()
                    .flex_1()
                    .min_h(px(0.0))
                    .rounded(px(14.0))
                    .overflow_hidden()
                    .flex_col()
                    .child(header)
                    .child(
                        view()
                            .flex_1()
                            .min_h(px(0.0))
                            .flex_row()
                            .child(sidebar)
                            .child(right),
                    ),
            ),
    )
}

/// Chosen-directory row for the Add Project modal: the whole row opens the
/// in-app directory browser; shows the picked path or a muted placeholder.
fn dir_picker_field(
    state: AppState,
    path: Signal<String>,
    placeholder_key: &'static str,
    on_choose: impl Fn() + 'static,
) -> impl IntoElement {
    view()
        .role(AccessibilityRole::Button)
        .h(px(34.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .flex_row()
        .items_center()
        .gap(px(7.0))
        .border_1()
        .bg(move || input_bg(state.appearance.get()))
        .border_color(move || glass_hairline(state))
        .transition()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .hover(move |s| {
            s.bg(hover_surface_bg(
                state.appearance.get_untracked(),
                state.glass_on.get_untracked(),
            ))
        })
        .active(|s| s.scale(0.99))
        .on_press(move || on_choose())
        .child(icon(IconName::Folder, 13.0, state.appearance, "fg-secondary"))
        .child(
            text(move || {
                let p = path.get();
                if p.trim().is_empty() {
                    state.t(placeholder_key).to_owned()
                } else {
                    p
                }
            })
            .flex_1()
            .min_w(px(0.0))
            .text_size(move || px(state.ui_text_px()))
            .text_color(move || {
                if path.get().trim().is_empty() {
                    tok(state.appearance.get(), "fg-muted")
                } else {
                    tok(state.appearance.get(), "foreground")
                }
            })
            .number_of_lines(1),
        )
        .child(
            view()
                .h(px(24.0))
                .px(px(10.0))
                .rounded(px(6.0))
                .items_center()
                .justify_center()
                .border_1()
                .bg(move || color_alpha(tok(state.appearance.get(), "primary"), 0.10))
                .border_color(move || color_alpha(tok(state.appearance.get(), "primary"), 0.30))
                .pointer_events(PointerEvents::None)
                .child(
                    text(move || {
                        if path.get().trim().is_empty() {
                            state.t("addProject.chooseDir")
                        } else {
                            state.t("addProject.changeDir")
                        }
                    })
                    .text_size(move || px(state.ui_small_px()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || tok(state.appearance.get(), "foreground")),
                ),
        )
}

fn ssh_host_pill(
    state: AppState,
    key: String,
    name: String,
    detail: String,
    dot: Hsla,
    selected_host: Signal<String>,
    probe_msg: Signal<Option<(bool, String)>>,
) -> impl IntoElement {
    let k_sel = key.clone();
    let k_border = key.clone();
    let k_click = key;
    view()
        .role(AccessibilityRole::Button)
        .h(px(26.0))
        .px(px(10.0))
        .rounded_full()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .border_1()
        .bg(move || {
            let app = state.appearance.get();
            if selected_host.get() == k_sel {
                color_alpha(tok(app, "primary"), 0.20)
            } else if app == AppearanceMode::Dark {
                white_a(0.06)
            } else {
                slate_a(0.05)
            }
        })
        .border_color(move || {
            if selected_host.get() == k_border {
                color_alpha(tok(state.appearance.get(), "primary"), 0.45)
            } else {
                black_a(0.0)
            }
        })
        .transition()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .active(|s| s.scale(0.96))
        .on_press(move || {
            selected_host.set(k_click.clone());
            probe_msg.set(None);
        })
        .child(view().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot))
        .child(
            text(name)
                .text_size(move || px(state.ui_small_px()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || tok(state.appearance.get(), "foreground"))
                .number_of_lines(1),
        )
        .child(
            text(detail)
                .text_size(move || px(state.ui_caption_px()))
                .text_color(move || tok(state.appearance.get(), "fg-dim"))
                .number_of_lines(1),
        )
}

fn ssh_input_field(
    state: AppState,
    value: Signal<String>,
    placeholder_key: &'static str,
    masked: bool,
) -> impl IntoElement {
    view()
        .flex_1()
        .min_w(px(0.0))
        .h(px(30.0))
        .px(px(8.0))
        .rounded(px(8.0))
        .border_1()
        .flex_row()
        .items_center()
        .bg(move || input_bg(state.appearance.get()))
        .border_color(move || glass_hairline(state))
        .child(
            input()
                .flex_1()
                .min_w(px(0.0))
                .text_size(move || px(state.ui_small_px()))
                .text_color(move || tok(state.appearance.get(), "foreground"))
                .bg(black_a(0.0))
                .placeholder(move || state.t(placeholder_key))
                .masked(masked)
                .value(move || value.get())
                .on_change(move |v: &str| value.set(v.to_owned())),
        )
}

fn add_project_modal(state: AppState) -> impl IntoElement {
    let is_ssh = signal(false);
    let browser = DirBrowser::new();
    let browser_title = browser.clone();
    let browser_body = browser.clone();
    let browser_local = browser.clone();
    let browser_remote = browser.clone();
    // Chosen via the in-app directory browser; empty = nothing picked yet.
    let local_path = signal(String::new());
    let local_hosts = std::rc::Rc::new(discover_local_ssh_hosts());
    let first_pick = state
        .hc_machines
        .get_untracked()
        .into_iter()
        .find(|m| m.state == "connected")
        .or_else(|| state.hc_machines.get_untracked().into_iter().next())
        .map(|m| format!("hc:{}", m.name))
        .or_else(|| local_hosts.first().map(|h| format!("local:{}", h.name)))
        .unwrap_or_else(|| "manual".to_owned());
    let selected_host = signal(first_pick);
    let manual_name = signal(String::new());
    let manual_host = signal(String::new());
    let manual_port = signal("22".to_owned());
    let manual_user = signal(String::new());
    let manual_pass = signal(String::new());
    let remote_cwd = signal(String::new());
    let probing = signal(false);
    let deploying = signal(false);
    let opening = signal(false);
    let probe_msg = signal(None::<(bool, String)>);

    // Resolves the current picker selection into `(machine_name, ssh_target, password)`.
    let resolve_target: std::rc::Rc<dyn Fn() -> Result<(String, String, String), String>> =
        std::rc::Rc::new({
        let local_hosts = local_hosts.clone();
        move || -> Result<(String, String, String), String> {
            let sel = selected_host.get_untracked();
            if sel == "manual" {
                let host = manual_host.get_untracked();
                if host.trim().is_empty() {
                    return Err(state.t("addProject.manualHostEmpty").to_owned());
                }
                let port = manual_port.get_untracked();
                let port_str = port.trim();
                let port_norm = if port_str.is_empty() {
                    "22".to_owned()
                } else {
                    port_str
                        .parse::<u16>()
                        .map_err(|_| state.t("addProject.invalidPort").to_owned())?
                        .to_string()
                };
                let user = manual_user.get_untracked();
                let target = compose_ssh_target(&host, &port_norm, &user);
                let name = machine_name_for_host(&host, &port_norm);
                Ok((name, target, manual_pass.get_untracked()))
            } else if let Some(name) = sel.strip_prefix("hc:") {
                let target = state
                    .hc_machines
                    .get_untracked()
                    .into_iter()
                    .find(|m| m.name == name)
                    .map(|m| m.target)
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| name.to_owned());
                Ok((name.to_owned(), target, String::new()))
            } else if let Some(name) = sel.strip_prefix("local:") {
                local_hosts
                    .iter()
                    .find(|h| h.name == name)
                    .map(|h| (h.name.clone(), h.target.clone(), String::new()))
                    .ok_or_else(|| state.t("addProject.selectHostFirst").to_owned())
            } else {
                Err(state.t("addProject.selectHostFirst").to_owned())
            }
        }
    });

    let run_probe: std::rc::Rc<dyn Fn()> = std::rc::Rc::new({
        let resolve = resolve_target.clone();
        move || {
            let (_name, target, password) = match resolve() {
                Ok(v) => v,
                Err(e) => {
                    probe_msg.set(Some((false, e)));
                    return;
                }
            };
            let cwd = remote_cwd.get_untracked();
            let cwd_eff = if cwd.trim().is_empty() {
                ".".to_owned()
            } else {
                cwd.trim().to_owned()
            };
            probing.set(true);
            probe_msg.set(None);
            spawn(async move {
                let res: JsonValue = blocking(move || {
                    if !password.trim().is_empty()
                        && let Err(e) = ensure_ssh_key_auth(&target, &password)
                    {
                        return serde_json::json!({"ok": false, "error": e});
                    }
                    probe_agent_blocking(&target, &cwd_eff, None)
                })
                .await
                .unwrap_or_else(|e| serde_json::json!({"ok": false, "error": e.to_string()}));
                probing.set(false);
            let ok = res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
            if ok {
                let info = res.get("info");
                let ver = info
                    .and_then(|i| i.get("agent_version"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("?");
                let os = info.and_then(|i| i.get("os")).and_then(|v| v.as_str()).unwrap_or("");
                let arch = info
                    .and_then(|i| i.get("arch"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let meta = format!("v{ver} {os}/{arch}");
                let ms = res
                    .get("latencyMs")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0)
                    .to_string();
                let dir = if let Some(e) = res.get("entriesError").and_then(|v| v.as_str()) {
                    state.tf("addProject.dirErr", &[("err", e)])
                } else {
                    let c = res
                        .get("entriesCount")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0)
                        .to_string();
                    state.tf("addProject.entriesCount", &[("count", &c)])
                };
                probe_msg.set(Some((
                    true,
                    state.tf(
                        "addProject.probePong",
                        &[("ms", &ms), ("meta", &meta), ("dir", &dir)],
                    ),
                )));
            } else {
                let err = res
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or_else(|| state.t("addProject.probeFailed"));
                probe_msg.set(Some((false, err.to_owned())));
            }
        });
        }
    });

    let run_deploy: std::rc::Rc<dyn Fn()> = std::rc::Rc::new({
        let resolve = resolve_target.clone();
        move || {
            let (name, target, password) = match resolve() {
                Ok(v) => v,
                Err(e) => {
                    probe_msg.set(Some((false, e)));
                    return;
                }
            };
            let display_name = if selected_host.get_untracked() == "manual" {
                manual_name.get_untracked().trim().to_owned()
            } else {
                String::new()
            };
            let name_disp = name.clone();
            let client = crate::native::store::hc_hub().client();
            deploying.set(true);
            probe_msg.set(None);
            spawn(async move {
                let name_projects = name.clone();
                let res: JsonValue = blocking(move || {
                    if !password.trim().is_empty()
                        && let Err(e) = ensure_ssh_key_auth(&target, &password)
                    {
                        return serde_json::json!({"ok": false, "error": e});
                    }
                    let mut res = deploy_agent_blocking(&target, None);
                    if res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
                        match register_hc_machine(&name, &target) {
                            Ok(()) => {
                                if let Some(client) = client {
                                    let _ = client.machine_connect(&name);
                                }
                                res["hcRegistered"] = serde_json::json!(true);
                            }
                            Err(e) => {
                                res["hcRegistered"] = serde_json::json!(false);
                                res["hcRegisterError"] = serde_json::json!(e);
                            }
                        }
                    }
                    res
                })
                .await
                .unwrap_or_else(|e| serde_json::json!({"ok": false, "error": e.to_string()}));
                crate::native::store::hc_hub().refresh_machines();
                deploying.set(false);
            let ok = res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
            if ok {
                if res.get("hcRegistered").and_then(|v| v.as_bool()) == Some(true) {
                    state.set_host_name(&name_disp, &display_name);
                }
                let bytes = res.get("bytes").and_then(|v| v.as_u64()).unwrap_or(0) as f64;
                let mb = format!("{:.2}", bytes / (1024.0 * 1024.0));
                let ms = res
                    .get("latencyMs")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0)
                    .to_string();
                let info = res.get("info");
                let ver = info
                    .and_then(|i| i.get("agent_version"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("?");
                let proto = info
                    .and_then(|i| i.get("protocol_version"))
                    .and_then(|v| v.as_u64())
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| "?".to_owned());
                let mut msg = state.tf(
                    "addProject.deployOk",
                    &[("ver", ver), ("proto", &proto), ("mb", &mb), ("ms", &ms)],
                );
                if let Some(hc) = res.get("hc") {
                    let hc_ok = hc.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
                    if hc_ok {
                        let hc_ver = hc.get("version").and_then(|v| v.as_str()).unwrap_or("?");
                        let hc_status = hc.get("status").and_then(|v| v.as_str()).unwrap_or("");
                        if hc_status == "installed" {
                            msg.push_str(&format!(" · hc v{hc_ver} ✓"));
                        } else {
                            msg.push_str(&format!(" · hc v{hc_ver}"));
                        }
                    } else if let Some(hc_err) = hc.get("error").and_then(|v| v.as_str()) {
                        msg.push_str(&format!(" · hc: {hc_err}"));
                    }
                }
                match res.get("hcRegistered").and_then(|v| v.as_bool()) {
                    Some(true) => {
                        let ok_txt = state.t("addProject.hcRegistered").to_owned();
                        msg.push_str(" · ");
                        msg.push_str(&ok_txt);
                    }
                    Some(false) => {
                        let e = res
                            .get("hcRegisterError")
                            .and_then(|v| v.as_str())
                            .unwrap_or("?");
                        let fail = state.tf("addProject.hcRegisterFail", &[("err", e)]);
                        msg.push_str(" · ");
                        msg.push_str(&fail);
                    }
                    None => {}
                }
                probe_msg.set(Some((true, msg)));
                for p in state.projects.get_untracked() {
                    if p.host_id == name_projects {
                        state.refresh_remote_root(&p.id);
                    }
                }
            } else {
                let err = res
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or_else(|| state.t("addProject.deployFailed"));
                probe_msg.set(Some((false, err.to_owned())));
            }
        });
        }
    });

    let run_open: std::rc::Rc<dyn Fn()> = std::rc::Rc::new({
        let resolve = resolve_target.clone();
        move || {
            let (name, target, password) = match resolve() {
                Ok(v) => v,
                Err(e) => {
                    probe_msg.set(Some((false, e)));
                    return;
                }
            };
            let display_name = if selected_host.get_untracked() == "manual" {
                manual_name.get_untracked().trim().to_owned()
            } else {
                String::new()
            };
            let cwd = remote_cwd.get_untracked();
            let client = crate::native::store::hc_hub().client();
            opening.set(true);
            probe_msg.set(None);
            spawn(async move {
                let n = name.clone();
                let n_disp = name.clone();
                let res = blocking(move || -> Result<(), String> {
                    if !password.trim().is_empty() {
                        ensure_ssh_key_auth(&target, &password)?;
                    }
                    register_hc_machine(&name, &target)?;
                    if let Some(client) = client {
                        let _ = client.machine_connect(&name);
                    }
                    Ok(())
                })
                .await;
                crate::native::store::hc_hub().refresh_machines();
                opening.set(false);
                match res {
                    Ok(Ok(())) => {
                        state.set_host_name(&n_disp, &display_name);
                        state.add_ssh_project(&n, &cwd)
                    }
                    Ok(Err(e)) => probe_msg.set(Some((false, e))),
                    Err(e) => probe_msg.set(Some((false, e.to_string()))),
                }
            });
        }
    });

    backdrop(
        state,
        "center",
        view()
            .w(px(460.0))
            .rounded(px(14.0))
            .border_curve(BorderCurve::Continuous)
            .p(px(16.0))
            .relative()
            .flex_col()
            .gap(px(12.0))
            .child(card_surface_layer_curved(
                14.0,
                BorderCurve::Continuous,
                move || overlay_bg(state.appearance.get(), state.glass_on.get(), false),
                move || overlay_shadow(state.appearance.get(), state.glass_on.get(), false),
            ))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(move || {
                            let b = browser_title.clone();
                            match b.target_now() {
                                Some(BrowseTarget::Local) => state.t("dirBrowser.titleLocal"),
                                Some(BrowseTarget::Remote { .. }) => state.t("dirBrowser.titleRemote"),
                                None => state.t("addProject.title"),
                            }
                        })
                            .text_size(move || px(state.ui_title_px()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || tok(state.appearance.get(), "foreground")),
                    )
                    .child(
                        view()
                            .role(AccessibilityRole::Button)
                            .w(px(24.0))
                            .h(px(24.0))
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
                            .on_press(move || state.overlay.set(OverlayKind::None))
                            .child(icon(IconName::Close, 12.0, state.appearance, "fg-muted")),
                    ),
            )
            .child(dynamic(move || {
                if browser_body.is_open() {
                    let dest = match browser_body.target_now() {
                        Some(BrowseTarget::Remote { .. }) => remote_cwd,
                        _ => local_path,
                    };
                    return dir_browser_view(state, browser_body.clone(), dest).into_element();
                }
                let browser_local = browser_local.clone();
                let browser_remote = browser_remote.clone();
                view()
                    .flex_col()
                    .gap(px(12.0))
                    // Mode switch
                    .child(
                view()
                    .p(px(2.0))
                    .rounded_full()
                    .flex_row()
                    .gap(px(4.0))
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
                            .flex_1()
                            .h(px(28.0))
                            .rounded_full()
                            .items_center()
                            .justify_center()
                            .bg(move || {
                                if !is_ssh.get() {
                                    selected_pill_bg(state.appearance.get(), state.glass_on.get())
                                } else {
                                    black_a(0.0)
                                }
                            })
                            .on_press(move || {
                                is_ssh.set(false);
                                probe_msg.set(None);
                            })
                            .child(
                                text(move || state.t("addProject.localTab"))
                                    .text_size(move || px(state.ui_small_px()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(move || {
                                        if !is_ssh.get() {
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
                            .flex_1()
                            .h(px(28.0))
                            .rounded_full()
                            .items_center()
                            .justify_center()
                            .bg(move || {
                                if is_ssh.get() {
                                    selected_pill_bg(state.appearance.get(), state.glass_on.get())
                                } else {
                                    black_a(0.0)
                                }
                            })
                            .on_press(move || {
                                is_ssh.set(true);
                                probe_msg.set(None);
                            })
                            .child(
                                text(move || state.t("addProject.sshTab"))
                                    .text_size(move || px(state.ui_small_px()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(move || {
                                        if is_ssh.get() {
                                            tok(state.appearance.get(), "foreground")
                                        } else {
                                            tok(state.appearance.get(), "fg-muted")
                                        }
                                    }),
                            ),
                    ),
            )
            .child({
                let run_probe = run_probe.clone();
                let run_deploy = run_deploy.clone();
                let run_open = run_open.clone();
                let resolve_target = resolve_target.clone();
                let local_hosts = local_hosts.clone();
                dynamic(move || {
                if !is_ssh.get() {
                    let b_local = browser_local.clone();
                    view()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            text(move || state.t("addProject.dirLabel"))
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-secondary")),
                        )
                        .child(dir_picker_field(
                            state,
                            local_path,
                            "addProject.dirPlaceholder",
                            move || {
                                let cur = local_path.get_untracked();
                                let start = if cur.trim().is_empty() {
                                    state.last_project_dir.get_untracked()
                                } else {
                                    cur
                                };
                                b_local.clone().open(BrowseTarget::Local, &start);
                            },
                        ))
                        .child(
                            view()
                                .flex_row()
                                .justify_end()
                                .gap(px(8.0))
                                .pt(px(4.0))
                                .child(
                                    view()
                                        .role(AccessibilityRole::Button)
                                        .h(px(30.0))
                                        .px(px(12.0))
                                        .rounded(px(8.0))
                                        .items_center()
                                        .justify_center()
                                        .transition()
                                        .duration(move || {
                                            scaled_ms(state.motion_mode.get(), HOVER_MS)
                                        })
                                        .hover(move |s| {
                                            s.bg(hover_surface_bg(
                                                state.appearance.get_untracked(),
                                                state.glass_on.get_untracked(),
                                            ))
                                        })
                                        .on_press(move || state.overlay.set(OverlayKind::None))
                                        .child(
                                            text(move || state.t("common.cancel"))
                                                .text_size(move || px(state.ui_text_px()))
                                                .text_color(move || {
                                                    tok(state.appearance.get(), "fg-secondary")
                                                }),
                                        ),
                                )
                                .child(
                                    view()
                                        .role(AccessibilityRole::Button)
                                        .h(px(30.0))
                                        .px(px(14.0))
                                        .rounded(px(8.0))
                                        .items_center()
                                        .justify_center()
                                        .border_1()
                                        .bg(move || {
                                            color_alpha(
                                                tok(state.appearance.get(), "primary"),
                                                if local_path.get().trim().is_empty() {
                                                    0.10
                                                } else {
                                                    0.22
                                                },
                                            )
                                        })
                                        .border_color(move || {
                                            color_alpha(
                                                tok(state.appearance.get(), "primary"),
                                                if local_path.get().trim().is_empty() {
                                                    0.16
                                                } else {
                                                    0.40
                                                },
                                            )
                                        })
                                        .opacity(move || {
                                            if local_path.get().trim().is_empty() {
                                                0.55_f32
                                            } else {
                                                1.0_f32
                                            }
                                        })
                                        .transition()
                                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                        .active(|s| s.scale(0.96))
                                        .on_press(move || {
                                            let p = local_path.get_untracked();
                                            if !p.trim().is_empty() {
                                                state.add_local_project(&p);
                                            }
                                        })
                                        .child(
                                            text(move || state.t("addProject.addAndOpen"))
                                                .text_size(move || px(state.ui_text_px()))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(move || {
                                                    tok(state.appearance.get(), "foreground")
                                                }),
                                        ),
                                ),
                        )
                        .into_element()
                } else {
                    let b_remote = browser_remote.clone();
                    let local_hosts_ui = local_hosts.clone();
                    let resolve_browse = resolve_target.clone();
                    let run_probe_btn = run_probe.clone();
                    let run_deploy_btn = run_deploy.clone();
                    let run_open_btn = run_open.clone();
                    view()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            text(move || state.t("addProject.selectMachine"))
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-secondary")),
                        )
                        .child(dynamic(move || {
                            let ms = state.hc_machines.get();
                            let mut col = view().flex_col().gap(px(6.0));
                            if ms.is_empty() && local_hosts_ui.is_empty() {
                                col = col.child(
                                    text(move || state.t("addProject.noMachines"))
                                        .text_size(move || px(state.ui_small_px()))
                                        .text_color(move || tok(state.appearance.get(), "fg-muted")),
                                );
                            }
                            let mut row = view().flex_row().flex_wrap().gap(px(6.0));
                            for m in &ms {
                                let dot = if m.state == "connected" {
                                    rgba_u8(34, 197, 94, 1.0)
                                } else if m.state == "connecting" {
                                    rgba_u8(234, 179, 8, 1.0)
                                } else {
                                    rgba_u8(239, 68, 68, 1.0)
                                };
                                let s_lbl = status_label(state.locale.get_untracked(), &m.state);
                                let detail = if m.display_name != m.name {
                                    format!("{} · {}", m.name, s_lbl)
                                } else {
                                    s_lbl.to_owned()
                                };
                                row = row.child(ssh_host_pill(
                                    state,
                                    format!("hc:{}", m.name),
                                    m.display_name.clone(),
                                    detail,
                                    dot,
                                    selected_host,
                                    probe_msg,
                                ));
                            }
                            for h in local_hosts_ui.iter() {
                                // Already registered in hc: the hc pill above covers it
                                // (with live connection state), skip the duplicate.
                                if ms.iter().any(|m| m.name == h.name || m.target == h.target) {
                                    continue;
                                }
                                let detail = if h.detail == h.name {
                                    state.t("addProject.localHost").to_owned()
                                } else {
                                    h.detail.clone()
                                };
                                row = row.child(ssh_host_pill(
                                    state,
                                    format!("local:{}", h.name),
                                    h.name.clone(),
                                    detail,
                                    rgba_u8(99, 102, 241, 1.0),
                                    selected_host,
                                    probe_msg,
                                ));
                            }
                            row = row.child(ssh_host_pill(
                                state,
                                "manual".to_owned(),
                                state.t("addProject.manualHost").to_owned(),
                                state.t("addProject.manualHostHint").to_owned(),
                                rgba_u8(148, 163, 184, 1.0),
                                selected_host,
                                probe_msg,
                            ));
                            col = col.child(row);
                            col.into_element()
                        }))
                        .child(dynamic(move || {
                            if selected_host.get() != "manual" {
                                return view().into_element();
                            }
                            view()
                                .flex_col()
                                .gap(px(6.0))
                                .child(ssh_input_field(
                                    state,
                                    manual_name,
                                    "addProject.hostNamePlaceholder",
                                    false,
                                ))
                                .child(
                                    view()
                                        .flex_row()
                                        .gap(px(6.0))
                                        .child(ssh_input_field(
                                            state,
                                            manual_host,
                                            "addProject.hostIp",
                                            false,
                                        ))
                                        .child(
                                            view().w(px(72.0)).flex_shrink_0().child(ssh_input_field(
                                                state,
                                                manual_port,
                                                "addProject.portPlaceholder",
                                                false,
                                            )),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .gap(px(6.0))
                                        .child(ssh_input_field(
                                            state,
                                            manual_user,
                                            "addProject.userPlaceholder",
                                            false,
                                        ))
                                        .child(ssh_input_field(
                                            state,
                                            manual_pass,
                                            "addProject.passwordPlaceholder",
                                            true,
                                        )),
                                )
                                .into_element()
                        }))
                        .child(
                            text(move || state.t("addProject.remoteCwd"))
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-secondary")),
                        )
                        .child(dir_picker_field(
                            state,
                            remote_cwd,
                            "addProject.remoteDirPlaceholder",
                            move || {
                                let (name, target, password) = match resolve_browse() {
                                    Ok(v) => v,
                                    Err(e) => {
                                        probe_msg.set(Some((false, e)));
                                        return;
                                    }
                                };
                                let start = remote_cwd.get_untracked();
                                if password.trim().is_empty() {
                                    b_remote.clone().open(
                                        BrowseTarget::Remote { host: name, target },
                                        &start,
                                    );
                                } else {
                                    let target_auth = target.clone();
                                    let target_browse = target;
                                    let b = b_remote.clone();
                                    spawn(async move {
                                        let res = blocking(move || {
                                            ensure_ssh_key_auth(&target_auth, &password)
                                        })
                                        .await;
                                        match res {
                                            Ok(Ok(())) => {
                                                b.open(
                                                    BrowseTarget::Remote {
                                                        host: name,
                                                        target: target_browse,
                                                    },
                                                    &start,
                                                );
                                            }
                                            Ok(Err(e)) => probe_msg.set(Some((false, e))),
                                            Err(e) => {
                                                probe_msg.set(Some((false, e.to_string())))
                                            }
                                        }
                                    });
                                }
                            },
                        ))
                        .child(dynamic(move || {
                            let Some((ok, msg)) = probe_msg.get() else {
                                return view().into_element();
                            };
                            view()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(px(8.0))
                                .bg(if ok {
                                    rgba_u8(34, 197, 94, 0.12)
                                } else {
                                    rgba_u8(245, 158, 11, 0.12)
                                })
                                .child(
                                    text(msg)
                                        .font_family("monospace")
                                        .text_size(move || px(state.ui_caption_px()))
                                        .text_color(move || {
                                            tok(state.appearance.get(), "fg-secondary")
                                        })
                                        .number_of_lines(3),
                                )
                                .into_element()
                        }))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .pt(px(4.0))
                                .child(
                                    view()
                                        .flex_row()
                                        .gap(px(6.0))
                                        .child(
                                            view()
                                                .role(AccessibilityRole::Button)
                                                .h(px(30.0))
                                                .px(px(10.0))
                                                .rounded(px(8.0))
                                                .items_center()
                                                .justify_center()
                                                .border_1()
                                                .border_color(move || glass_hairline(state))
                                                .transition()
                                                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                                .active(|s| s.scale(0.96))
                                                .on_press(move || run_probe_btn())
                                                .child(
                                                    text(move || {
                                                        if probing.get() {
                                                            state.t("addProject.probing")
                                                        } else {
                                                            state.t("addProject.probe")
                                                        }
                                                    })
                                                    .text_size(move || px(state.ui_small_px()))
                                                    .text_color(move || {
                                                        tok(state.appearance.get(), "fg-secondary")
                                                    }),
                                                ),
                                        )
                                        .child(
                                            view()
                                                .role(AccessibilityRole::Button)
                                                .h(px(30.0))
                                                .px(px(10.0))
                                                .rounded(px(8.0))
                                                .items_center()
                                                .justify_center()
                                                .border_1()
                                                .bg(move || {
                                                    color_alpha(tok(state.appearance.get(), "primary"), 0.10)
                                                })
                                                .border_color(move || {
                                                    color_alpha(tok(state.appearance.get(), "primary"), 0.30)
                                                })
                                                .transition()
                                                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                                .active(|s| s.scale(0.96))
                                                .on_press(move || run_deploy_btn())
                                                .child(
                                                    text(move || {
                                                        if deploying.get() {
                                                            state.t("addProject.deploying")
                                                        } else {
                                                            state.t("addProject.deploy")
                                                        }
                                                    })
                                                    .text_size(move || px(state.ui_small_px()))
                                                    .text_color(move || {
                                                        tok(state.appearance.get(), "foreground")
                                                    }),
                                                ),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .gap(px(6.0))
                                        .child(
                                            view()
                                                .role(AccessibilityRole::Button)
                                                .h(px(30.0))
                                                .px(px(12.0))
                                                .rounded(px(8.0))
                                                .items_center()
                                                .justify_center()
                                                .transition()
                                                .duration(move || {
                                                    scaled_ms(state.motion_mode.get(), HOVER_MS)
                                                })
                                                .hover(move |s| {
                                                    s.bg(hover_surface_bg(
                                                        state.appearance.get_untracked(),
                                                        state.glass_on.get_untracked(),
                                                    ))
                                                })
                                                .on_press(move || {
                                                    state.overlay.set(OverlayKind::None)
                                                })
                                                .child(
                                                    text(move || state.t("common.cancel"))
                                                        .text_size(move || px(state.ui_text_px()))
                                                        .text_color(move || {
                                                            tok(
                                                                state.appearance.get(),
                                                                "fg-secondary",
                                                            )
                                                        }),
                                                ),
                                        )
                                        .child(
                                            view()
                                                .role(AccessibilityRole::Button)
                                                .h(px(30.0))
                                                .px(px(14.0))
                                                .rounded(px(8.0))
                                                .items_center()
                                                .justify_center()
                                                .border_1()
                                                .bg(move || {
                                                    color_alpha(tok(state.appearance.get(), "primary"), 0.22)
                                                })
                                                .border_color(move || {
                                                    color_alpha(tok(state.appearance.get(), "primary"), 0.40)
                                                })
                                                .transition()
                                                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                                .active(|s| s.scale(0.96))
                                                .on_press(move || run_open_btn())
                                                .child(
                                                    text(move || {
                                                        if opening.get() {
                                                            state.t("addProject.connecting")
                                                        } else {
                                                            state.t("addProject.openSsh")
                                                        }
                                                    })
                                                        .text_size(move || px(state.ui_text_px()))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(move || {
                                                            tok(
                                                                state.appearance.get(),
                                                                "foreground",
                                                            )
                                                        }),
                                                ),
                                        ),
                                ),
                        )
                        .into_element()
                }
                })
            })
                    .into_element()
            })),
    )
}

fn symbols_modal(state: AppState) -> impl IntoElement {
    let query = signal(String::new());
    backdrop(
        state,
        "top",
        view()
            .w(px(460.0))
            .h(px(400.0))
            .relative()
            .flex_col()
            .rounded(px(12.0))
            .border_curve(BorderCurve::Continuous)
            .child(card_surface_layer_curved(
                12.0,
                BorderCurve::Continuous,
                move || overlay_bg(state.appearance.get(), state.glass_on.get(), false),
                move || overlay_shadow(state.appearance.get(), state.glass_on.get(), false),
            ))
            .child(
                view()
                    .flex_1()
                    .min_h(px(0.0))
                    .rounded(px(12.0))
                    .overflow_hidden()
                    .flex_col()
                    .child(
                        view()
                            .h(px(42.0))
                            .px(px(14.0))
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .flex_shrink_0()
                            .border_b_1()
                            .border_color(move || glass_hairline(state))
                            .child(icon(IconName::Outline, 14.0, state.appearance, "fg-muted"))
                    .child(
                        input()
                            .flex_1()
                            .text_size(move || px(state.ui_text_px()))
                            .text_color(move || tok(state.appearance.get(), "foreground"))
                            .bg(black_a(0.0))
                            .placeholder(move || state.t("symbols.placeholder"))
                            .value(move || query.get())
                            .auto_focus(true)
                            .on_change(move |v: &str| query.set(v.to_owned())),
                    )
                    .child(
                        text(move || {
                            let q = query.get().trim().to_lowercase();
                            state
                                .active_outline
                                .get()
                                .iter()
                                .filter(|s| {
                                    q.is_empty()
                                        || s.name.to_lowercase().contains(&q)
                                        || format!("{:?}", s.kind).to_lowercase().contains(&q)
                                })
                                .count()
                                .to_string()
                        })
                        .text_size(move || px(state.ui_caption_px()))
                        .text_color(move || tok(state.appearance.get(), "fg-dim")),
                    ),
            )
            .child(
                scroll()
                    .flex_1()
                    .min_h(px(0.0))
                    .p(px(6.0))
                    .child(dynamic(move || {
                        let q = query.get().trim().to_lowercase();
                        let list: Vec<_> = state
                            .active_outline
                            .get()
                            .into_iter()
                            .filter(|s| {
                                q.is_empty()
                                    || s.name.to_lowercase().contains(&q)
                                    || format!("{:?}", s.kind).to_lowercase().contains(&q)
                            })
                            .collect();
                        if list.is_empty() {
                            return view()
                                .py(px(32.0))
                                .items_center()
                                .child(
                                    text(move || state.t("symbols.empty"))
                                        .text_size(move || px(state.ui_text_px()))
                                        .text_color(move || {
                                            tok(state.appearance.get(), "fg-muted")
                                        }),
                                )
                                .into_element();
                        }
                        let mut col = view().flex_col();
                        for sym in list {
                            let s_click = sym.clone();
                            col = col.child(
                                view()
                                    .role(AccessibilityRole::Button)
                                    .h(px(30.0))
                                    .px(px(10.0))
                                    .rounded(px(8.0))
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .transition()
                                    .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                    .hover(move |s| {
                                        s.bg(hover_surface_bg(
                                            state.appearance.get_untracked(),
                                            state.glass_on.get_untracked(),
                                        ))
                                    })
                                    .on_press(move || {
                                        state.overlay.set(OverlayKind::None);
                                        state.jump_to_outline_symbol(&s_click);
                                    })
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .min_w(px(0.0))
                                            .flex_1()
                                            .child(
                                                text(format!("{:?}", sym.kind).to_lowercase())
                                                    .font_family("monospace")
                                                    .text_size(move || px(state.ui_caption_px()))
                                                    .text_color(move || {
                                                        tok(state.appearance.get(), "primary")
                                                    })
                                                    .w(px(44.0))
                                                    .flex_shrink_0(),
                                            )
                                            .child(
                                                text(sym.name)
                                                    .text_size(move || px(state.ui_text_px()))
                                                    .text_color(move || {
                                                        tok(state.appearance.get(), "foreground")
                                                    })
                                                    .flex_1()
                                                    .min_w(px(0.0))
                                                    .number_of_lines(1),
                                            ),
                                    )
                                    .child(
                                        text(format!(":{}", sym.line))
                                            .font_family("monospace")
                                            .text_size(move || px(state.ui_caption_px()))
                                            .text_color(move || {
                                                tok(state.appearance.get(), "fg-dim")
                                            })
                                            .flex_shrink_0(),
                                    ),
                            );
                        }
                        col.into_element()
                    })),
            ),
            ),
    )
}

fn symbol_hits_modal(
    state: AppState,
    symbol: String,
    mode: JumpRole,
    hits: Vec<JumpCandidate>,
    loading: bool,
    project_id: String,
    error: Option<String>,
) -> impl IntoElement {
    let filter = signal(if mode == JumpRole::Impl {
        Some(JumpRole::Impl)
    } else {
        None
    });
    let title = if mode == JumpRole::Impl {
        state.tf("symbolHits.titleImpl", &[("sym", &symbol)])
    } else {
        state.tf("symbolHits.titleDef", &[("sym", &symbol)])
    };
    let all_count = hits.len();
    let def_count = hits.iter().filter(|h| h.role == JumpRole::Def).count();
    let impl_count = hits.iter().filter(|h| h.role == JumpRole::Impl).count();
    let ref_count = hits.iter().filter(|h| h.role == JumpRole::Ref).count();
    let hits_for_list = hits;
    let sym_for_empty = symbol;

    let chip = move |role: Option<JumpRole>, label: String| {
        view()
            .role(AccessibilityRole::Button)
            .h(px(22.0))
            .px(px(8.0))
            .rounded_full()
            .items_center()
            .justify_center()
            .bg(move || {
                if filter.get() == role {
                    selected_pill_bg(state.appearance.get(), state.glass_on.get())
                } else {
                    black_a(0.0)
                }
            })
            .on_press(move || filter.set(role))
            .child(
                text(label)
                    .text_size(move || px(state.ui_caption_px()))
                    .text_color(move || {
                        if filter.get() == role {
                            tok(state.appearance.get(), "foreground")
                        } else {
                            tok(state.appearance.get(), "fg-muted")
                        }
                    }),
            )
    };

    backdrop(
        state,
        "top",
        view()
            .w(px(560.0))
            .h(px(420.0))
            .relative()
            .flex_col()
            .rounded(px(12.0))
            .border_curve(BorderCurve::Continuous)
            .child(card_surface_layer_curved(
                12.0,
                BorderCurve::Continuous,
                move || overlay_bg(state.appearance.get(), state.glass_on.get(), false),
                move || overlay_shadow(state.appearance.get(), state.glass_on.get(), false),
            ))
            .child(
                view()
                    .flex_1()
                    .min_h(px(0.0))
                    .rounded(px(12.0))
                    .overflow_hidden()
                    .flex_col()
                    .child(
                        view()
                            .h(px(42.0))
                            .px(px(14.0))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .flex_shrink_0()
                            .border_b_1()
                            .border_color(move || glass_hairline(state))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .min_w(px(0.0))
                                    .flex_1()
                                    .child(icon(IconName::Code, 14.0, state.appearance, "fg-muted"))
                            .child(
                                text(title)
                                    .text_size(move || px(state.ui_text_px()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || tok(state.appearance.get(), "foreground"))
                                    .number_of_lines(1),
                            ),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .flex_shrink_0()
                            .child(chip(None, format!("{} {all_count}", state.t("symbolHits.all"))))
                            .child(chip(
                                Some(JumpRole::Def),
                                format!("{} {def_count}", state.t("symbolHits.def")),
                            ))
                            .child(chip(
                                Some(JumpRole::Impl),
                                format!("{} {impl_count}", state.t("symbolHits.impl")),
                            ))
                            .child(chip(
                                Some(JumpRole::Ref),
                                format!("{} {ref_count}", state.t("symbolHits.ref")),
                            )),
                    ),
            )
            .when_some(error, |v, err| {
                v.child(
                    view().px(px(14.0)).py(px(8.0)).flex_shrink_0().child(
                        text(err)
                            .text_size(move || px(state.ui_small_px()))
                            .text_color(move || tok(state.appearance.get(), "git-del")),
                    ),
                )
            })
            .child(
                scroll()
                    .flex_1()
                    .min_h(px(0.0))
                    .p(px(6.0))
                    .child(dynamic(move || {
                        let f = filter.get();
                        let list: Vec<_> = hits_for_list
                            .iter()
                            .filter(|h| f.is_none_or(|role| h.role == role))
                            .cloned()
                            .collect();
                        if list.is_empty() {
                            let msg = if loading {
                                state.tf("symbolHits.searching", &[("sym", &sym_for_empty)])
                            } else {
                                state.tf("symbolHits.none", &[("sym", &sym_for_empty)])
                            };
                            return view()
                                .py(px(32.0))
                                .items_center()
                                .child(
                                    text(msg)
                                        .text_size(move || px(state.ui_text_px()))
                                        .text_color(move || {
                                            tok(state.appearance.get(), "fg-muted")
                                        }),
                                )
                                .into_element();
                        }
                        let mut col = view().flex_col();
                        for hit in list {
                            let hc = hit.clone();
                            let pid = project_id.clone();
                            let r_lbl = match hit.role {
                                JumpRole::Def => state.t("symbolHits.def"),
                                JumpRole::Impl => state.t("symbolHits.impl"),
                                JumpRole::Ref => state.t("symbolHits.ref"),
                            };
                            let r_role = hit.role;
                            col = col.child(
                                view()
                                    .role(AccessibilityRole::Button)
                                    .px(px(10.0))
                                    .py(px(6.0))
                                    .rounded(px(8.0))
                                    .flex_col()
                                    .gap(px(2.0))
                                    .transition()
                                    .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                    .hover(move |s| {
                                        s.bg(hover_surface_bg(
                                            state.appearance.get_untracked(),
                                            state.glass_on.get_untracked(),
                                        ))
                                    })
                                    .on_press(move || {
                                        state.overlay.set(OverlayKind::None);
                                        state.jump_to_candidate(&hc, &pid);
                                    })
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.0))
                                            .child(
                                                view()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .min_w(px(0.0))
                                                    .flex_1()
                                                    .child(
                                                        text(r_lbl)
                                                            .text_size(move || px(state.ui_caption_px()))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(move || match r_role {
                                                                JumpRole::Def => {
                                                                    tok(state.appearance.get(), "git-add")
                                                                }
                                                                JumpRole::Impl => {
                                                                    tok(state.appearance.get(), "primary")
                                                                }
                                                                JumpRole::Ref => {
                                                                    tok(state.appearance.get(), "fg-muted")
                                                                }
                                                            })
                                                            .flex_shrink_0(),
                                                    )
                                                    .child(
                                                        text(format!("{}:{}", hit.path, hit.line))
                                                            .text_size(move || px(state.ui_small_px()))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(move || {
                                                                tok(
                                                                    state.appearance.get(),
                                                                    "fg-secondary",
                                                                )
                                                            })
                                                            .flex_1()
                                                            .min_w(px(0.0))
                                                            .number_of_lines(1),
                                                    ),
                                            )
                                            .when(hit.current_file.unwrap_or(false), |v| {
                                                v.child(
                                                    text(move || state.t("symbolHits.current"))
                                                        .text_size(move || px(state.ui_badge_px()))
                                                        .text_color(move || {
                                                            tok(state.appearance.get(), "fg-dim")
                                                        })
                                                        .flex_shrink_0(),
                                                )
                                            }),
                                    )
                                    .child(
                                        text(hit.preview)
                                            .font_family("monospace")
                                            .text_size(move || px(state.ui_small_px()))
                                            .text_color(move || {
                                                tok(state.appearance.get(), "foreground")
                                            })
                                            .number_of_lines(1),
                                    ),
                            );
                        }
                        col.into_element()
                    })),
            ),
            ),
    )
}

fn toast_card(state: AppState, t: ToastItem) -> impl IntoElement {
    let mode = state.motion_mode.get_untracked();
    let anim = motion_enabled(mode);
    let progress = animated_value(if anim { 0.0 } else { 1.0 });
    let tx = progress.interpolate(&[0.0, 1.0], &[24.0, 0.0]);
    if anim {
        let p = progress.clone();
        spawn(async move {
            p.spring(1.0, spring_for(mode, "liquid"));
        });
    }
    view()
        .w(px(290.0))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(10.0))
        .border_curve(BorderCurve::Continuous)
        .relative()
        .flex_col()
        .gap(px(2.0))
        .bind_opacity(&progress)
        .bind_translate_x(&tx)
        .child(card_surface_layer_curved(
            10.0,
            BorderCurve::Continuous,
            move || overlay_bg(state.appearance.get(), state.glass_on.get(), false),
            move || overlay_shadow(state.appearance.get(), state.glass_on.get(), true),
        ))
        .child(
            text(t.title)
                .text_size(move || px(state.ui_text_px()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || tok(state.appearance.get(), "foreground")),
        )
        .when_some(t.body, |v, b| {
            v.child(
                text(b)
                    .text_size(move || px(state.ui_small_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-secondary")),
            )
        })
}

fn rename_host_modal(state: AppState, machine: String) -> impl IntoElement {
    let initial = state
        .host_names
        .get_untracked()
        .get(&machine)
        .cloned()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| machine.clone());
    let value = signal(initial);
    let machine_desc = machine.clone();
    let machine_save = machine;
    let save: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(move || {
        let label = value.get_untracked().trim().to_owned();
        state.set_host_name(&machine_save, &label);
        let shown = state.host_display_name_untracked(&machine_save);
        state.overlay.set(OverlayKind::None);
        state.flash_status(state.tf("msg.hostRenamed", &[("name", &shown)]));
    });
    let save_click = save.clone();
    let save_submit = save;
    let cancel = move || state.overlay.set(OverlayKind::None);
    backdrop(
        state,
        "center",
        view()
            .w(px(380.0))
            .p(px(18.0))
            .rounded(px(12.0))
            .border_curve(BorderCurve::Continuous)
            .relative()
            .flex_col()
            .gap(px(12.0))
            .child(card_surface_layer_curved(
                12.0,
                BorderCurve::Continuous,
                move || overlay_bg(state.appearance.get(), state.glass_on.get(), false),
                move || overlay_shadow(state.appearance.get(), state.glass_on.get(), false),
            ))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(move || state.t("hostRename.title"))
                            .text_size(move || px(state.ui_title_px()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || tok(state.appearance.get(), "foreground")),
                    )
                    .child(
                        view()
                            .role(AccessibilityRole::Button)
                            .w(px(24.0))
                            .h(px(24.0))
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
                            .on_press(move || state.overlay.set(OverlayKind::None))
                            .child(icon(IconName::Close, 12.0, state.appearance, "fg-muted")),
                    ),
            )
            .child(
                text(move || state.tf("hostRename.desc", &[("machine", &machine_desc)]))
                    .text_size(move || px(state.ui_small_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-muted"))
                    .number_of_lines(2),
            )
            .child(
                view()
                    .h(px(34.0))
                    .px(px(10.0))
                    .rounded(px(8.0))
                    .flex_row()
                    .items_center()
                    .border_1()
                    .bg(move || input_bg(state.appearance.get()))
                    .border_color(move || glass_hairline(state))
                    .child(
                        input()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(move || px(state.ui_text_px()))
                            .text_color(move || tok(state.appearance.get(), "foreground"))
                            .bg(black_a(0.0))
                            .placeholder(move || state.t("hostRename.placeholder"))
                            .value(move || value.get())
                            .auto_focus(true)
                            .on_change(move |v: &str| value.set(v.to_owned()))
                            .on_submit(move |_: &str| save_submit()),
                    ),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        view()
                            .role(AccessibilityRole::Button)
                            .h(px(30.0))
                            .px(px(12.0))
                            .rounded(px(8.0))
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
                            .on_press(move || cancel())
                            .child(
                                text(move || state.t("common.cancel"))
                                    .text_size(move || px(state.ui_text_px()))
                                    .text_color(move || {
                                        tok(state.appearance.get(), "fg-secondary")
                                    }),
                            ),
                    )
                    .child(
                        view()
                            .role(AccessibilityRole::Button)
                            .h(px(30.0))
                            .px(px(14.0))
                            .rounded(px(8.0))
                            .items_center()
                            .justify_center()
                            .border_1()
                            .bg(move || color_alpha(tok(state.appearance.get(), "primary"), 0.22))
                            .border_color(move || {
                                color_alpha(tok(state.appearance.get(), "primary"), 0.40)
                            })
                            .transition()
                            .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                            .active(|s| s.scale(0.96))
                            .on_press(move || save_click())
                            .child(
                                text(move || state.t("hostRename.save"))
                                    .text_size(move || px(state.ui_text_px()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || {
                                        tok(state.appearance.get(), "foreground")
                                    }),
                            ),
                    ),
            ),
    )
}

fn add_port_modal(state: AppState, initial_machine: String) -> impl IntoElement {
    let default_m = if !initial_machine.is_empty() {
        initial_machine
    } else {
        state
            .hc_machines
            .get_untracked()
            .into_iter()
            .filter(|m| !m.temporary && !m.via)
            .find(|m| m.state == "connected")
            .or_else(|| {
                state
                    .hc_machines
                    .get_untracked()
                    .into_iter()
                    .find(|m| !m.temporary && !m.via)
            })
            .map(|m| m.name)
            .unwrap_or_default()
    };
    let machine = signal(default_m);
    let remote_text = signal(String::new());
    let local_text = signal(String::new());
    let host_text = signal("127.0.0.1".to_owned());
    let auto_keep = signal(true);
    let error = signal(String::new());

    let submit = move || {
        let m_name = machine.get_untracked();
        if m_name.is_empty() {
            error.set(state.t("ports.errPickMachine").to_owned());
            return;
        }
        let Some(remote_port) = parse_port(&remote_text.get_untracked()) else {
            error.set(state.t("ports.errBadRemote").to_owned());
            return;
        };
        let local_raw = local_text.get_untracked();
        let local_port = if local_raw.trim().is_empty() {
            remote_port
        } else {
            match parse_port(&local_raw) {
                Some(p) => p,
                None => {
                    error.set(state.t("ports.errBadLocal").to_owned());
                    return;
                }
            }
        };
        match state.add_port_rule(
            m_name,
            host_text.get_untracked(),
            remote_port,
            local_port,
            auto_keep.get_untracked(),
        ) {
            Ok(_) => {
                state.sidebar_open.set(true);
                state.sidebar_view.set(crate::state::types::SidebarView::Ports);
                state.overlay.set(OverlayKind::None);
            }
            Err(msg) => error.set(msg),
        }
    };

    let port_field = move |label_key: &'static str,
                           hint_key: &'static str,
                           val: Signal<String>,
                           ph: &'static str,
                           focus: bool| {
        view()
            .flex_1()
            .min_w(px(0.0))
            .flex_col()
            .gap(px(5.0))
            .child(
                text(move || state.t(label_key))
                    .text_size(move || px(state.ui_small_px()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || tok(state.appearance.get(), "fg-secondary")),
            )
            .child(
                view()
                    .h(px(34.0))
                    .px(px(10.0))
                    .rounded(px(8.0))
                    .flex_row()
                    .items_center()
                    .border_1()
                    .bg(move || input_bg(state.appearance.get()))
                    .border_color(move || glass_hairline(state))
                    .child(
                        input()
                            .flex_1()
                            .font_family("monospace")
                            .text_size(move || px(state.ui_text_px()))
                            .text_color(move || tok(state.appearance.get(), "foreground"))
                            .bg(black_a(0.0))
                            .placeholder(ph)
                            .value(move || val.get())
                            .auto_focus(focus)
                            .on_change(move |v: &str| {
                                error.set(String::new());
                                val.set(v.to_owned());
                            })
                            .on_submit(move |_: &str| submit()),
                    ),
            )
            .child(
                text(move || state.t(hint_key))
                    .text_size(move || px(state.ui_caption_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-dim")),
            )
    };

    backdrop(
        state,
        "center",
        view()
            .w(px(440.0))
            .p(px(18.0))
            .rounded(px(12.0))
            .border_curve(BorderCurve::Continuous)
            .relative()
            .flex_col()
            .gap(px(12.0))
            .child(card_surface_layer_curved(
                12.0,
                BorderCurve::Continuous,
                move || overlay_bg(state.appearance.get(), state.glass_on.get(), false),
                move || overlay_shadow(state.appearance.get(), state.glass_on.get(), false),
            ))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(move || state.t("ports.addTitle"))
                            .text_size(move || px(state.ui_title_px()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || tok(state.appearance.get(), "foreground")),
                    )
                    .child(
                        view()
                            .role(AccessibilityRole::Button)
                            .w(px(24.0))
                            .h(px(24.0))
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
                            .on_press(move || state.overlay.set(OverlayKind::None))
                            .child(icon(IconName::Close, 12.0, state.appearance, "fg-muted")),
                    ),
            )
            .child(
                text(move || {
                    let m = machine.get();
                    let m_disp = if m.is_empty() {
                        "…".to_owned()
                    } else {
                        state.host_display_name(&m)
                    };
                    let lp = parse_port(&local_text.get())
                        .or_else(|| parse_port(&remote_text.get()))
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| "…".to_owned());
                    state.tf("ports.addDesc", &[("machine", &m_disp), ("port", &lp)])
                })
                .text_size(move || px(state.ui_small_px()))
                .text_color(move || tok(state.appearance.get(), "fg-muted")),
            )
            // Machine chips
            .child(
                view()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        text(move || state.t("ports.machine"))
                            .text_size(move || px(state.ui_small_px()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || tok(state.appearance.get(), "fg-secondary")),
                    )
                    .child(dynamic(move || {
                        let list: Vec<_> = state
                            .hc_machines
                            .get()
                            .into_iter()
                            .filter(|m| !m.temporary)
                            .collect();
                        if list.is_empty() {
                            return text(move || state.t("ports.noMachines"))
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-dim"))
                                .into_element();
                        }
                        let mut row = view().flex_row().flex_wrap().gap(px(6.0));
                        for m in list {
                            let m_name = m.name.clone();
                            let m_sel = m_name.clone();
                            let m_active = m_name.clone();
                            let online = m.state == "connected";
                            let disabled = m.via;
                            row = row.child(
                                view()
                                    .role(AccessibilityRole::Button)
                                    .h(px(28.0))
                                    .px(px(10.0))
                                    .rounded(px(7.0))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .border_1()
                                    .opacity(if disabled { 0.45_f32 } else { 1.0_f32 })
                                    .transition()
                                    .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                    .bg(move || {
                                        let on = machine.get() == m_active;
                                        let app = state.appearance.get();
                                        let dark = app == AppearanceMode::Dark;
                                        if on {
                                            color_alpha(tok(app, "primary"), if dark { 0.22 } else { 0.14 })
                                        } else if dark {
                                            white_a(0.05)
                                        } else {
                                            slate_a(0.04)
                                        }
                                    })
                                    .border_color(move || {
                                        if machine.get() == m_sel {
                                            color_alpha(tok(state.appearance.get(), "primary"), 0.65)
                                        } else {
                                            glass_hairline(state)
                                        }
                                    })
                                    .on_press(move || {
                                        if !disabled {
                                            error.set(String::new());
                                            machine.set(m_name.clone());
                                        }
                                    })
                                    .child(view().w(px(6.0)).h(px(6.0)).rounded_full().bg(if online {
                                        rgba_u8(34, 197, 94, 1.0)
                                    } else {
                                        rgba_u8(239, 68, 68, 1.0)
                                    }))
                                    .child(
                                        text(m.display_name.clone())
                                            .text_size(move || px(state.ui_small_px()))
                                            .text_color(move || {
                                                tok(state.appearance.get(), "foreground")
                                            }),
                                    ),
                            );
                        }
                        row.into_element()
                    })),
            )
            // Remote / local ports
            .child(
                view()
                    .flex_row()
                    .gap(px(10.0))
                    .child(port_field(
                        "ports.remotePort",
                        "ports.remotePortHint",
                        remote_text,
                        "5000",
                        true,
                    ))
                    .child(port_field(
                        "ports.localPort",
                        "ports.localPortHint",
                        local_text,
                        "5000",
                        false,
                    )),
            )
            // Remote host
            .child(port_field(
                "ports.remoteHost",
                "ports.remoteHostHint",
                host_text,
                "127.0.0.1",
                false,
            ))
            // Auto keep toggle
            .child(
                view()
                    .role(AccessibilityRole::Button)
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .on_press(move || auto_keep.update(|v| *v = !*v))
                    .child(
                        view()
                            .w(px(15.0))
                            .h(px(15.0))
                            .rounded(px(4.0))
                            .border_1()
                            .items_center()
                            .justify_center()
                            .bg(move || {
                                if auto_keep.get() {
                                    color_alpha(tok(state.appearance.get(), "primary"), 0.90)
                                } else {
                                    black_a(0.0)
                                }
                            })
                            .border_color(move || {
                                if auto_keep.get() {
                                    color_alpha(tok(state.appearance.get(), "primary"), 0.90)
                                } else {
                                    glass_hairline(state)
                                }
                            })
                            .child(dynamic(move || {
                                if auto_keep.get() {
                                    icon(IconName::Check, 10.0, state.appearance, "primary-foreground")
                                        .into_element()
                                } else {
                                    view().into_element()
                                }
                            })),
                    )
                    .child(
                        text(move || state.t("ports.autoKeep"))
                            .text_size(move || px(state.ui_small_px()))
                            .text_color(move || tok(state.appearance.get(), "foreground")),
                    )
                    .child(
                        text(move || state.t("ports.autoKeepHint"))
                            .text_size(move || px(state.ui_caption_px()))
                            .text_color(move || tok(state.appearance.get(), "fg-dim")),
                    ),
            )
            // Inline error
            .child(dynamic(move || {
                let err = error.get();
                if err.is_empty() {
                    return view().into_element();
                }
                text(err)
                    .text_size(move || px(state.ui_small_px()))
                    .text_color(move || tok(state.appearance.get(), "git-del"))
                    .into_element()
            }))
            // Buttons
            .child(
                view()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .pt(px(4.0))
                    .child(
                        view()
                            .role(AccessibilityRole::Button)
                            .h(px(30.0))
                            .px(px(12.0))
                            .rounded(px(8.0))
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
                            .on_press(move || state.overlay.set(OverlayKind::None))
                            .child(
                                text(move || state.t("common.cancel"))
                                    .text_size(move || px(state.ui_text_px()))
                                    .text_color(move || tok(state.appearance.get(), "fg-secondary")),
                            ),
                    )
                    .child(
                        view()
                            .role(AccessibilityRole::Button)
                            .h(px(30.0))
                            .px(px(14.0))
                            .rounded(px(8.0))
                            .items_center()
                            .justify_center()
                            .border_1()
                            .bg(move || {
                                color_alpha(tok(state.appearance.get(), "primary"), 0.22)
                            })
                            .border_color(move || {
                                color_alpha(tok(state.appearance.get(), "primary"), 0.40)
                            })
                            .transition()
                            .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                            .active(|s| s.scale(0.96))
                            .on_press(move || submit())
                            .child(
                                text(move || match parse_port(&remote_text.get()) {
                                    Some(p) => state.tf("ports.submitPort", &[("port", &p.to_string())]),
                                    None => state.t("ports.submit").to_owned(),
                                })
                                .text_size(move || px(state.ui_text_px()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || tok(state.appearance.get(), "foreground")),
                            ),
                    ),
            ),
    )
}

pub fn overlays(state: AppState) -> impl IntoElement {
    let displayed_hover: Signal<Option<crate::state::types::FileHoverState>> = signal(None);
    let hover_progress = animated_value(0.0);
    let hover_scale = hover_progress.interpolate(&[0.0, 1.0], &[0.96, 1.0]);
    let hover_tx = hover_progress.interpolate(&[0.0, 1.0], &[-4.0, 0.0]);
    let hover_gen = std::rc::Rc::new(std::cell::Cell::new(0u64));
    {
        let hover_progress = hover_progress.clone();
        let hover_gen = hover_gen.clone();
        effect(move || {
            let next = if state.sidebar_open.get() && state.overlay.get() == OverlayKind::None {
                state.file_hover.get()
            } else {
                None
            };
            let mode = state.motion_mode.get_untracked();
            let anim = motion_enabled(mode);
            let g = hover_gen.get().wrapping_add(1);
            hover_gen.set(g);
            let gen_ref = hover_gen.clone();
            let hp = hover_progress.clone();
            spawn(async move {
                if gen_ref.get() != g {
                    return;
                }
                match next {
                    Some(fh) => {
                        let was_hidden = displayed_hover.get_untracked().is_none();
                        displayed_hover.set(Some(fh));
                        if anim {
                            if was_hidden {
                                hp.set(0.0);
                            } else {
                                hp.set(0.76);
                            }
                            hp.spring(1.0, spring_for(mode, "snappy"));
                        } else {
                            hp.set(1.0);
                        }
                    }
                    None => {
                        if displayed_hover.get_untracked().is_none() {
                            hp.set(0.0);
                            return;
                        }
                        if anim {
                            let _ = hp.spring(0.0, spring_for(mode, "snappy")).await;
                            if gen_ref.get() == g {
                                displayed_hover.set(None);
                            }
                        } else {
                            hp.set(0.0);
                            displayed_hover.set(None);
                        }
                    }
                }
            });
        });
    }

    let overlay_progress = animated_value(0.0);
    let overlay_closing = signal(false);
    let overlay_snapshot: Signal<Option<OverlayKind>> = signal(None);
    let overlay_gen = std::rc::Rc::new(std::cell::Cell::new(0u64));
    let overlay_was_open = std::rc::Rc::new(std::cell::Cell::new(false));
    provide_context(OverlayMotion {
        progress: overlay_progress.clone(),
    });
    {
        let op = overlay_progress.clone();
        let og = overlay_gen.clone();
        let was_open = overlay_was_open.clone();
        effect(move || {
            let cur = state.overlay.get();
            let is_open = !matches!(cur, OverlayKind::None);
            let prev_open = was_open.get();
            if is_open {
                let g = og.get().wrapping_add(1);
                og.set(g);
                was_open.set(true);
                let mode = state.motion_mode.get_untracked();
                let anim = motion_enabled(mode);
                let hp = op.clone();
                let gen_ref = og.clone();
                spawn(async move {
                    if gen_ref.get() != g {
                        return;
                    }
                    overlay_snapshot.set(Some(cur));
                    if overlay_closing.get_untracked() {
                        overlay_closing.set(false);
                    }
                    if !prev_open {
                        if anim {
                            hp.set(0.0);
                            hp.spring(1.0, spring_for(mode, "liquid"));
                        } else {
                            hp.set(1.0);
                        }
                    } else if !anim {
                        hp.set(1.0);
                    }
                });
            } else if prev_open {
                let g = og.get().wrapping_add(1);
                og.set(g);
                was_open.set(false);
                let mode = state.motion_mode.get_untracked();
                let anim = motion_enabled(mode);
                let hp = op.clone();
                let gen_ref = og.clone();
                spawn(async move {
                    if gen_ref.get() != g {
                        return;
                    }
                    if anim {
                        overlay_closing.set(true);
                        let _ = hp.spring(0.0, spring_for(mode, "snappy")).await;
                        if gen_ref.get() == g {
                            overlay_closing.set(false);
                            overlay_snapshot.set(None);
                        }
                    } else {
                        hp.set(0.0);
                        overlay_closing.set(false);
                        overlay_snapshot.set(None);
                    }
                });
            }
        });
    }

    view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::BoxNone)
        // Winc truncated filename hover pill (opacity + scale 0.96->1 + subtle slide-in)
        .child(dynamic(move || {
            let Some(fh) = displayed_hover.get() else {
                return view().into_element();
            };
            view()
                .absolute()
                .left(px(fh.x))
                .top(px(fh.y))
                .h(px(fh.h))
                .pl(px(6.0))
                .pr(px(fh.pad_right))
                .rounded_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .pointer_events(PointerEvents::None)
                .z_index(30)
                .bind_opacity(&hover_progress)
                .bind_scale(&hover_scale)
                .bind_translate_x(&hover_tx)
                .child(card_surface_layer(
                    999.0,
                    move || tok(state.appearance.get(), "popover"),
                    move || overlay_shadow(state.appearance.get(), state.glass_on.get(), true),
                ))
                .child(
                    text(fh.label)
                        .text_size(move || px(state.ui_text_px()))
                        .text_color(move || tok(state.appearance.get(), "foreground"))
                        .number_of_lines(1),
                )
                .when_some(fh.badge, |v, b| {
                    v.child(
                        text(b.as_str())
                            .text_size(move || px(state.ui_caption_px()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || match b {
                                crate::state::types::GitBadge::A
                                | crate::state::types::GitBadge::U => {
                                    tok(state.appearance.get(), "git-add")
                                }
                                crate::state::types::GitBadge::M => {
                                    tok(state.appearance.get(), "git-mod")
                                }
                                crate::state::types::GitBadge::D => {
                                    tok(state.appearance.get(), "git-del")
                                }
                            }),
                    )
                })
                .into_element()
        }))
        // Active modal / popover (with animated enter/exit + live content updates while open)
        .child(dynamic(move || {
            let live = state.overlay.get();
            let active_ov = if !matches!(live, OverlayKind::None) {
                live
            } else if overlay_closing.get() {
                overlay_snapshot.get().unwrap_or(OverlayKind::None)
            } else {
                OverlayKind::None
            };
            if matches!(active_ov, OverlayKind::None) {
                return view().into_element();
            }
            let inner = match active_ov {
                OverlayKind::None => view().into_element(),
                OverlayKind::Palette => command_palette(state).into_element(),
                OverlayKind::QuickOpen => quick_open(state).into_element(),
                OverlayKind::Symbols => symbols_modal(state).into_element(),
                OverlayKind::SymbolHits {
                    symbol,
                    mode,
                    hits,
                    loading,
                    project_id,
                    error,
                } => symbol_hits_modal(state, symbol, mode, hits, loading, project_id, error)
                    .into_element(),
                OverlayKind::Agents => agents_popover(state).into_element(),
                OverlayKind::Hosts => backdrop(
                    state,
                    "bottomHost",
                    view()
                        .w(px(280.0))
                        .p(px(8.0))
                        .rounded(px(12.0))
                        .border_curve(BorderCurve::Continuous)
                        .relative()
                        .child(card_surface_layer_curved(
                            12.0,
                            BorderCurve::Continuous,
                            move || overlay_bg(state.appearance.get(), state.glass_on.get(), false),
                            move || {
                                overlay_shadow(state.appearance.get(), state.glass_on.get(), false)
                            },
                        ))
                        .child(
                            text(move || state.t("hostPopover.title"))
                                .text_size(move || px(state.ui_small_px()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || tok(state.appearance.get(), "foreground")),
                        ),
                )
                .into_element(),
                OverlayKind::Settings => settings_modal(state).into_element(),
                OverlayKind::AddProject => add_project_modal(state).into_element(),
                OverlayKind::AddPort { machine } => add_port_modal(state, machine).into_element(),
                OverlayKind::RenameHost { machine } => {
                    rename_host_modal(state, machine).into_element()
                }
                OverlayKind::ConfirmCloseTabs {
                    group_id,
                    tab_ids,
                    dirty_titles,
                    record_closed,
                } => confirm_close_tabs_modal(state, group_id, tab_ids, dirty_titles, record_closed)
                    .into_element(),
            };
            view()
                .absolute()
                .inset_0()
                .z_index(40)
                .pointer_events(move || {
                    if overlay_closing.get() {
                        PointerEvents::None
                    } else {
                        PointerEvents::BoxNone
                    }
                })
                .child(inner)
                .into_element()
        }))
        // Floating toasts above status bar
        .child(
            view()
                .absolute()
                .right(px(12.0))
                .bottom(px(38.0))
                .z_index(50)
                .flex_col()
                .gap(px(8.0))
                .pointer_events(PointerEvents::None)
                .child(dynamic(move || {
                    let mut col = view().flex_col().gap(px(8.0));
                    for t in state.toasts.get() {
                        col = col.child(toast_card(state, t));
                    }
                    col.into_element()
                })),
        )
        // Floating file/directory drag ghost capsule (1:1 pointer tracking)
        .child(dynamic(move || {
            let Some(drag) = crate::state::file_drag::drag_overlay() else {
                return view().into_element();
            };
            let app = state.appearance.get();
            let glass = state.glass_on.get();
            let over = drag.over_terminal;
            view()
                .absolute()
                .left(px(drag.x + 12.0))
                .top(px(drag.y + 10.0))
                .z_index(60)
                .h(px(26.0))
                .px(px(9.0))
                .max_w(px(280.0))
                .rounded_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .pointer_events(PointerEvents::None)
                .bg(overlay_bg(app, glass, false))
                .border_1()
                .border_color(if over {
                    color_alpha(tok(app, "primary"), 0.55)
                } else if app == AppearanceMode::Dark {
                    white_a(0.14)
                } else {
                    slate_a(0.12)
                })
                .shadow(overlay_shadow(app, glass, false))
                .opacity(if over { 0.96 } else { 0.78 })
                .transition()
                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                .child(if drag.is_dir {
                    crate::ui::file_icons::folder_type_icon(
                        drag.path.clone(),
                        false,
                        13.5,
                        state.appearance,
                        state.file_icon_style,
                    )
                    .into_element()
                } else {
                    crate::ui::file_icons::file_type_icon(
                        drag.path.clone(),
                        13.5,
                        state.appearance,
                        state.file_icon_style,
                        crate::ui::icons::file_icon_for_path(&drag.path).1,
                        1.0,
                    )
                    .into_element()
                })
                .child(
                    text(drag.name)
                        .text_size(move || px(state.ui_small_px()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if over {
                            tok(app, "primary")
                        } else {
                            tok(app, "foreground")
                        })
                        .number_of_lines(1),
                )
                .into_element()
        }))
}
