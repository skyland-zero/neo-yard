//! Bottom 28px Liquid Glass status bar — floating micro-capsule layout.
//!
//! - Top row drops `pb(INSET)` so the entire bottom band stays a compact `28px`,
//!   keeping `20px` capsules optically centered (`4px` above / `4px` below) and
//!   horizontally aligned with the `6px` window inset.
//! - Uses whisper-light translucent glass capsules matching the top tab strip's
//!   capsule language while staying visually recessed beneath the opaque L1 islands.
//! - Status-by-exception: idle agents and healthy `hc` render nothing; anomalies
//!   (`blocked > 0`, local `hc` disconnect, port failures, unsaved edits) surface
//!   inside a soft amber micro-capsule.

use std::cell::Cell;
use std::rc::Rc;

use nsh_base::{PopoverEvent, popover, submenu};
use nsh_core::prelude::*;

use crate::native::store::hc_hub;
use crate::state::store::AppState;
use crate::state::types::{
    AgentItem, AgentStatus, AppearanceMode, OverlayKind, PhaseMode, PortPhase, SidebarView,
    TabKind,
};
use crate::ui::glass::{card_surface_layer, hover_surface_bg, sh, status_bar_bg};
use crate::ui::glass_menu::{
    glass_dropdown_menu, glass_menu_ending_style, glass_menu_item_checked, glass_menu_popup_style,
    glass_menu_starting_style, glass_submenu_trigger,
};
use crate::ui::icons::{IconName, icon};
use crate::ui::status_dot::status_dot_active;
use crate::ui::tokens::{
    HOVER_MS, INSET, STATUS_BAR_H, black_a, color_alpha, rgba_u8, scaled_ms, slate_a, tok, white_a,
};
use crate::ui::tooltip::glass_tooltip;
use crate::views::overlays::agents_popover_panel;

const CAPSULE_H: f32 = 20.0;

fn capsule_bg(app: AppearanceMode, glass: bool, alert: bool) -> Hsla {
    let dark = app == AppearanceMode::Dark;
    if alert {
        return if dark {
            rgba_u8(245, 158, 11, 0.14)
        } else {
            rgba_u8(194, 112, 0, 0.11)
        };
    }
    if !glass {
        return color_alpha(tok(app, "panel"), 0.78);
    }
    if dark {
        white_a(0.048)
    } else {
        white_a(0.46)
    }
}

fn capsule_shadow(app: AppearanceMode, glass: bool, alert: bool) -> Vec<BoxShadow> {
    let dark = app == AppearanceMode::Dark;
    if alert {
        let rim = if dark {
            rgba_u8(245, 158, 11, 0.30)
        } else {
            rgba_u8(194, 112, 0, 0.22)
        };
        return vec![sh(0.0, 0.0, 0.0, 0.5, rim, false)];
    }
    if !glass {
        return vec![sh(0.0, 0.0, 0.0, 0.5, color_alpha(tok(app, "border"), 0.75), false)];
    }
    if dark {
        vec![
            sh(0.0, 1.0, 0.0, 0.0, white_a(0.11), true),
            sh(0.0, 0.0, 0.0, 0.5, black_a(0.32), false),
        ]
    } else {
        vec![
            sh(0.0, 1.0, 0.0, 0.0, white_a(0.84), true),
            sh(0.0, 0.0, 0.0, 0.5, slate_a(0.065), false),
            sh(0.0, 1.0, 2.5, 0.0, slate_a(0.025), false),
        ]
    }
}

fn micro_capsule(
    state: AppState,
    pad_x: f32,
    alert: impl Fn() -> bool + 'static,
    content: impl IntoElement,
) -> impl IntoElement {
    let alert_rc = Rc::new(alert);
    let alert_bg = alert_rc.clone();
    let alert_sh = alert_rc;
    view()
        .h(px(CAPSULE_H))
        .rounded_full()
        .relative()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .child(card_surface_layer(
            999.0,
            move || capsule_bg(state.appearance.get(), state.glass_on.get(), alert_bg()),
            move || capsule_shadow(state.appearance.get(), state.glass_on.get(), alert_sh()),
        ))
        .child(
            view()
                .h_full()
                .px(px(pad_x))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(content),
        )
}

fn segment_btn(
    state: AppState,
    on_press: impl Fn() + 'static,
    content: impl IntoElement,
) -> impl IntoElement {
    let hovered = signal(false);
    view()
        .role(AccessibilityRole::Button)
        .h(px(CAPSULE_H - 4.0))
        .px(px(5.0))
        .rounded_full()
        .flex_row()
        .items_center()
        .gap(px(3.5))
        .flex_shrink_0()
        .bg(move || {
            if hovered.get() {
                hover_surface_bg(state.appearance.get(), state.glass_on.get())
            } else {
                black_a(0.0)
            }
        })
        .transition()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .active(|s| s.scale(0.95))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .on_press(move || on_press())
        .child(content)
}

fn capsule_icon_btn(
    state: AppState,
    ico: IconName,
    icon_size: f32,
    label: impl IntoReactive<SharedString> + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let hovered = signal(false);
    view()
        .role(AccessibilityRole::Button)
        .label(label)
        .w(px(20.0))
        .h(px(CAPSULE_H - 4.0))
        .rounded_full()
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .bg(move || {
            if hovered.get() {
                hover_surface_bg(state.appearance.get(), state.glass_on.get())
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
        .child(dynamic(move || {
            let tone = if hovered.get() {
                "foreground"
            } else {
                "fg-muted"
            };
            icon(ico, icon_size, state.appearance, tone).into_element()
        }))
}

fn quiet_menu_trigger(state: AppState, label: String) -> impl IntoElement {
    let hovered = signal(false);
    view()
        .role(AccessibilityRole::Button)
        .h(px(CAPSULE_H - 4.0))
        .px(px(4.5))
        .rounded_full()
        .flex_row()
        .items_center()
        .justify_center()
        .bg(move || {
            if hovered.get() {
                hover_surface_bg(state.appearance.get(), state.glass_on.get())
            } else {
                black_a(0.0)
            }
        })
        .transition()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .active(|s| s.scale(0.95))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .child(
            text(label)
                .text_size(move || px(state.ui_small_px()))
                .text_color(move || {
                    let app = state.appearance.get();
                    if hovered.get() {
                        tok(app, "foreground")
                    } else {
                        tok(app, "fg-muted")
                    }
                }),
        )
}

fn capsule_dot(state: AppState) -> impl IntoElement {
    view()
        .w(px(2.0))
        .h(px(2.0))
        .rounded_full()
        .flex_shrink_0()
        .bg(move || {
            if state.appearance.get() == AppearanceMode::Dark {
                white_a(0.22)
            } else {
                slate_a(0.20)
            }
        })
}

fn agent_status_breakdown(agents: &[AgentItem]) -> (usize, usize, usize, usize) {
    let mut working = 0usize;
    let mut blocked = 0usize;
    let mut done = 0usize;
    let mut idle = 0usize;
    for a in agents {
        match a.status {
            AgentStatus::Working => working += 1,
            AgentStatus::Blocked => blocked += 1,
            AgentStatus::Done => done += 1,
            AgentStatus::Idle => idle += 1,
        }
    }
    (working, blocked, done, idle)
}

fn format_agents_tooltip(state: AppState, counts: (usize, usize, usize, usize)) -> String {
    let (working, blocked, done, idle) = counts;
    let mut parts = vec!["Agents".to_owned()];
    if blocked > 0 {
        let c = blocked.to_string();
        parts.push(state.tf("agentsPopover.blockedCount", &[("count", &c)]));
    }
    if working > 0 {
        let c = working.to_string();
        parts.push(state.tf("agentsPopover.workingCount", &[("count", &c)]));
    }
    if done > 0 {
        let c = done.to_string();
        parts.push(state.tf("agentsPopover.doneCount", &[("count", &c)]));
    }
    if idle > 0 {
        let c = idle.to_string();
        parts.push(state.tf("agentsPopover.idleCount", &[("count", &c)]));
    }
    parts.join(" · ")
}

fn agents_status_capsule(state: AppState) -> impl IntoElement {
    let agents_open = signal(false);
    let has_agents = computed(move || !state.agents.get().is_empty());
    let breakdown = computed(move || agent_status_breakdown(&state.agents.get()));

    dynamic(move || {
        if !has_agents.get() {
            return view().into_element();
        }
        let hovered = signal(false);
        let counted = Rc::new(Cell::new(false));
        let counted_open = counted.clone();
        let counted_close = counted.clone();
        let counted_cleanup = counted.clone();
        cleanup(move || {
            if counted_cleanup.replace(false) {
                state.open_menus.update(|n| *n = n.saturating_sub(1));
            }
        });

        let trigger = view()
            .role(AccessibilityRole::Button)
            .label(move || format_agents_tooltip(state, breakdown.get()))
            .h(px(CAPSULE_H - 4.0))
            .px(px(5.5))
            .rounded_full()
            .flex_row()
            .items_center()
            .gap(px(4.5))
            .flex_shrink_0()
            .bg(move || {
                let app = state.appearance.get();
                let dark = app == AppearanceMode::Dark;
                if agents_open.get() {
                    if breakdown.get().1 > 0 {
                        if dark {
                            rgba_u8(245, 158, 11, 0.16)
                        } else {
                            rgba_u8(194, 112, 0, 0.13)
                        }
                    } else if dark {
                        white_a(0.11)
                    } else {
                        slate_a(0.085)
                    }
                } else if hovered.get() {
                    hover_surface_bg(app, state.glass_on.get())
                } else {
                    black_a(0.0)
                }
            })
            .transition()
            .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
            .active(|s| s.scale(0.95))
            .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
            .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
            .tooltip(glass_tooltip(state).child(
                text(move || format_agents_tooltip(state, breakdown.get()))
                    .text_size(move || px(state.ui_small_px()))
                    .text_color(move || tok(state.appearance.get(), "foreground"))
                    .number_of_lines(1),
            ))
            .child(dynamic(move || {
                let (working, blocked, done, idle) = breakdown.get();
                let open = agents_open.get();
                let hov = hovered.get();
                let ico_tone = if blocked > 0 {
                    "status-blocked"
                } else if open || hov {
                    "foreground"
                } else {
                    "fg-muted"
                };
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(icon(IconName::Agents, 11.0, state.appearance, ico_tone))
                    .when(working > 0, |v| {
                        v.child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(3.0))
                                .child(status_dot_active(
                                    AgentStatus::Working,
                                    5.5,
                                    state.agent_anim,
                                    state.appearance,
                                    state.motion_mode,
                                    state.window_minimized,
                                    || true,
                                ))
                                .child(
                                    text(working.to_string())
                                        .text_size(move || px(state.ui_small_px()))
                                        .text_color(move || {
                                            let app = state.appearance.get();
                                            if open || hov {
                                                tok(app, "foreground")
                                            } else {
                                                tok(app, "fg-muted")
                                            }
                                        }),
                                ),
                        )
                    })
                    .when(blocked > 0, |v| {
                        v.child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(3.0))
                                .child(status_dot_active(
                                    AgentStatus::Blocked,
                                    5.5,
                                    state.agent_anim,
                                    state.appearance,
                                    state.motion_mode,
                                    state.window_minimized,
                                    || true,
                                ))
                                .child(
                                    text(blocked.to_string())
                                        .text_size(move || px(state.ui_small_px()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || {
                                            tok(state.appearance.get(), "status-blocked")
                                        }),
                                ),
                        )
                    })
                    .when(done > 0, |v| {
                        v.child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(3.0))
                                .child(status_dot_active(
                                    AgentStatus::Done,
                                    5.5,
                                    state.agent_anim,
                                    state.appearance,
                                    state.motion_mode,
                                    state.window_minimized,
                                    || false,
                                ))
                                .child(
                                    text(done.to_string())
                                        .text_size(move || px(state.ui_small_px()))
                                        .text_color(move || {
                                            let app = state.appearance.get();
                                            if open || hov {
                                                tok(app, "foreground")
                                            } else {
                                                tok(app, "fg-muted")
                                            }
                                        }),
                                ),
                        )
                    })
                    .when(working == 0 && blocked == 0 && done == 0 && idle > 0, |v| {
                        v.child(
                            text(idle.to_string())
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || {
                                    let app = state.appearance.get();
                                    if open || hov {
                                        tok(app, "foreground")
                                    } else {
                                        tok(app, "fg-muted")
                                    }
                                }),
                        )
                    })
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .transition()
                            .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                            .rotate(move || deg(if agents_open.get() { 180.0 } else { 0.0 }))
                            .child(icon(
                                IconName::ChevronUp,
                                9.5,
                                state.appearance,
                                if open || hov {
                                    "foreground"
                                } else {
                                    "fg-muted"
                                },
                            )),
                    )
                    .into_element()
            }));

        micro_capsule(
            state,
            2.5,
            move || breakdown.get().1 > 0,
            popover()
                .open(move || Some(agents_open.get()))
                .placement(Placement::Top)
                .align(Align::Start)
                .offset(px(6.0))
                .margin(px(8.0))
                .popup_style(move |s| glass_menu_popup_style(s, state, 342.0))
                .popup_starting_style(move |s| glass_menu_starting_style(s, state, true))
                .popup_ending_style(move |s| glass_menu_ending_style(s, state, true))
                .on_open_change(move |e: &PopoverEvent| {
                    if let PopoverEvent::OpenChange(next, _) = e {
                        agents_open.set(*next);
                    }
                })
                .on_open(move || {
                    if !counted_open.replace(true) {
                        state.open_menus.update(|n| *n = n.saturating_add(1));
                    }
                })
                .on_close(move || {
                    if counted_close.replace(false) {
                        state.open_menus.update(|n| *n = n.saturating_sub(1));
                    }
                })
                .trigger(trigger)
                .child(agents_popover_panel(state, move || {
                    agents_open.set(false);
                })),
        )
        .into_element()
    })
}

pub fn status_bar(state: AppState) -> impl IntoElement {
    let open_projects = move || {
        state.sidebar_open.set(true);
        state.sidebar_view.set(SidebarView::Projects);
    };

    let left = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .flex_shrink_0()
        // Workspace capsule: project (+ remote host) & Git branch
        .child(dynamic(move || {
            let Some(proj) = state.active_project.get() else {
                return view().into_element();
            };
            let is_ssh = proj.host_id != "local";
            let proj_label = if is_ssh {
                // Lead with the working directory's name (like local projects);
                // keep the host as context, avoiding `host · host`. Fall back to
                // the active terminal's live cwd when the project root is `.`.
                let dir = crate::state::store::remote_dir_name(&proj.cwd)
                    .or_else(|| {
                        let tab = state.active_tab.get()?;
                        if tab.kind != TabKind::Terminal || tab.project_id != proj.id {
                            return None;
                        }
                        let sid = tab.live_session_id?;
                        crate::state::store::remote_dir_name(&hc_hub().session(&sid).live_pwd.get())
                    })
                    .or_else(|| {
                        let n = proj.name.trim();
                        (!n.is_empty() && !n.eq_ignore_ascii_case(&proj.host_id))
                            .then(|| n.to_owned())
                    });
                let host_display = state.host_display_name(&proj.host_id);
                match dir {
                    Some(d) if !d.eq_ignore_ascii_case(&proj.host_id) => {
                        format!("{d} · {host_display}")
                    }
                    _ => host_display,
                }
            } else {
                proj.name.clone()
            };
            let show_git =
                state.phase_mode.get() == PhaseMode::Phase2 && !proj.branch.is_empty();
            let dirty_star = if proj.git_changes.is_empty() {
                ""
            } else {
                "*"
            };
            let change_count = proj.git_changes.len();
            let branch_label = if change_count > 0 {
                format!("{}{dirty_star} {change_count}", proj.branch)
            } else {
                proj.branch.clone()
            };

            micro_capsule(
                state,
                3.0,
                || false,
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .child(segment_btn(
                        state,
                        open_projects,
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(3.5))
                            .when(is_ssh, |v| {
                                v.child(icon(IconName::Server, 10.5, state.appearance, "fg-muted"))
                            })
                            .child(
                                text(proj_label)
                                    .text_size(move || px(state.ui_small_px()))
                                    .text_color(move || tok(state.appearance.get(), "fg-muted"))
                                    .number_of_lines(1),
                            ),
                    ))
                    .when(show_git, |v| {
                        v.child(capsule_dot(state)).child(segment_btn(
                            state,
                            move || {
                                state.sidebar_open.set(true);
                                state.sidebar_view.set(SidebarView::Git);
                            },
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(3.5))
                                .child(icon(
                                    IconName::GitBranch,
                                    10.5,
                                    state.appearance,
                                    "fg-muted",
                                ))
                                .child(
                                    text(branch_label)
                                        .text_size(move || px(state.ui_small_px()))
                                        .text_color(move || {
                                            tok(state.appearance.get(), "fg-muted")
                                        }),
                                ),
                        ))
                    }),
            )
            .into_element()
        }))
        // Agents micro-capsule (shown whenever any session exists, incl. all-idle)
        .child(agents_status_capsule(state))
        // hc status micro-capsule (hidden when healthy; quiet for idle offline remotes)
        .child(dynamic(move || {
            let conn = state.hc_connected.get();
            let connecting = state.hc_connecting.get();
            let offline = state
                .hc_machines
                .get()
                .iter()
                .filter(|m| m.state != "connected")
                .count();
            if conn && offline == 0 {
                return view().into_element();
            }
            let is_local_alert = !conn;
            let label = if !conn {
                if connecting {
                    state.t("statusBar.hcDial").to_owned()
                } else {
                    state.t("statusBar.hcLost").to_owned()
                }
            } else {
                let c = offline.to_string();
                state.tf("statusBar.hcOffline", &[("count", &c)])
            };
            micro_capsule(
                state,
                3.0,
                move || is_local_alert,
                segment_btn(
                    state,
                    move || {
                        if state.hc_connected.get_untracked() {
                            open_projects();
                        } else {
                            hc_hub().refresh_machines();
                        }
                    },
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(view().w(px(5.0)).h(px(5.0)).rounded_full().bg(move || {
                            let dark = state.appearance.get() == AppearanceMode::Dark;
                            if !conn {
                                if connecting {
                                    rgba_u8(234, 179, 8, 0.85)
                                } else {
                                    rgba_u8(239, 68, 68, 0.85)
                                }
                            } else if dark {
                                white_a(0.32)
                            } else {
                                slate_a(0.28)
                            }
                        }))
                        .child(
                            text(label)
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-muted")),
                        ),
                ),
            )
            .into_element()
        }))
        // Port forwarding micro-capsule (only shown when rules exist)
        .child(dynamic(move || {
            let rules = state.port_rules.get();
            if rules.is_empty() {
                return view().into_element();
            }
            let rt = state.port_runtime.get();
            let up = rules
                .iter()
                .filter(|r| rt.get(&r.id).is_some_and(|i| i.phase == PortPhase::Up))
                .count();
            let has_err = rules.iter().any(|r| {
                rt.get(&r.id)
                    .is_some_and(|i| matches!(i.phase, PortPhase::Failed | PortPhase::Waiting))
            });
            let total = rules.len();
            micro_capsule(
                state,
                3.0,
                move || has_err,
                segment_btn(
                    state,
                    move || {
                        state.sidebar_open.set(true);
                        state.sidebar_view.set(SidebarView::Ports);
                    },
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(3.5))
                        .child(icon(IconName::Ports, 10.5, state.appearance, "fg-muted"))
                        .child(
                            text(format!("{up}/{total}"))
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-muted")),
                        ),
                ),
            )
            .into_element()
        }))
        // Quiet parent directory path (bare muted text immediately after left capsules)
        .child(dynamic(move || {
            let Some(tab) = state.active_tab.get() else {
                return view().into_element();
            };
            if !matches!(tab.kind, TabKind::Editor | TabKind::Diff) {
                return view().into_element();
            }
            let Some(raw_path) = tab.path.as_deref().filter(|s| !s.is_empty()) else {
                return view().into_element();
            };
            let Some(proj) = state.project_by_id(&tab.project_id) else {
                return view().into_element();
            };
            let Some(rel_dir) = relative_parent_dir(raw_path, &proj.cwd) else {
                return view().into_element();
            };
            let hovered = signal(false);
            let ancestors = ancestor_dirs_to_expand(raw_path, &proj.cwd);
            let proj_id = proj.id.clone();
            let tip_path = raw_path.to_owned();
            view()
                .role(AccessibilityRole::Button)
                .label(tip_path)
                .h(px(CAPSULE_H))
                .px(px(4.0))
                .max_w(px(260.0))
                .flex_row()
                .items_center()
                .flex_shrink_1()
                .min_w(px(0.0))
                .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
                .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
                .on_press(move || {
                    state.sidebar_open.set(true);
                    state.sidebar_view.set(SidebarView::Files);
                    if !ancestors.is_empty() {
                        state.expanded_dirs.update(|set| {
                            for d in &ancestors {
                                set.insert(crate::state::store::dir_key(d));
                            }
                        });
                        for d in &ancestors {
                            state.refresh_project_dir(&proj_id, d);
                        }
                    }
                })
                .child(
                    text(rel_dir)
                        .text_size(move || px(state.ui_small_px()))
                        .text_color(move || {
                            let app = state.appearance.get();
                            if hovered.get() {
                                tok(app, "foreground")
                            } else {
                                tok(app, "fg-muted")
                            }
                        })
                        .transition()
                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                        .number_of_lines(1),
                )
                .into_element()
        }));

    // Dynamic-island style transient message capsule (hidden when idle), docked
    // right next to the right-hand status capsules.
    let center = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .justify_end()
        .px(px(6.0))
        .child(dynamic(move || {
            let Some(msg) = state.status_msg.get().filter(|m| !m.is_empty()) else {
                return view().into_element();
            };
            micro_capsule(
                state,
                8.0,
                || false,
                text(msg)
                    .text_size(move || px(state.ui_small_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-muted"))
                    .number_of_lines(1),
            )
            .into_element()
        }));

    let right = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .flex_shrink_0()
        // Active pane micro-capsule
        .child(dynamic(move || {
            let Some(tab) = state.active_tab.get() else {
                return view().into_element();
            };
            match tab.kind {
                TabKind::Editor => {
                    if tab.is_pdf {
                        let info = format!(
                            "PDF · {}",
                            crate::state::image::format_bytes(tab.image_size)
                        );
                        return micro_capsule(
                            state,
                            8.0,
                            || false,
                            text(info)
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-muted")),
                        )
                        .into_element();
                    }
                    if tab.is_hex {
                        let kind = if tab.chunk_mode
                            == crate::state::file_types::ChunkViewMode::Text
                        {
                            "Large Text"
                        } else {
                            "Hex"
                        };
                        let info = format!(
                            "{kind} · {}",
                            crate::state::image::format_bytes(tab.image_size)
                        );
                        return micro_capsule(
                            state,
                            8.0,
                            || false,
                            text(info)
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-muted")),
                        )
                        .into_element();
                    }
                    if tab.is_image
                        || (crate::state::image::is_svg_path(
                            tab.path.as_deref().unwrap_or(&tab.title),
                        ) && tab.image_mode == crate::state::image::ImageMode::Preview)
                    {
                        let fmt = crate::state::image::image_format_label(
                            tab.path.as_deref().unwrap_or(&tab.title),
                        );
                        let dims = tab
                            .image_dims
                            .map(|(w, h)| format!("{w} × {h} · "))
                            .unwrap_or_default();
                        let size_str = crate::state::image::format_bytes(tab.image_size);
                        let info = format!("{dims}{size_str} · {fmt}");
                        return micro_capsule(
                            state,
                            8.0,
                            || false,
                            text(info)
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-muted")),
                        )
                        .into_element();
                    }
                    let cur = state.editor_cursor.get();
                    let enc = if tab.bom {
                        format!("{} BOM", tab.encoding)
                    } else {
                        tab.encoding.clone()
                    };
                    let eol_label = tab.eol.as_str().to_owned();
                    let lang = tab.language.clone().unwrap_or_else(|| {
                        crate::state::file_types::language_label_for_path(
                            tab.path.as_deref().unwrap_or(&tab.title),
                        )
                        .to_owned()
                    });
                    let tid_enc = tab.id.clone();
                    let tid_eol = tab.id.clone();
                    let tid_lang = tab.id.clone();
                    let cur_enc = tab.encoding.clone();
                    let cur_bom = tab.bom;
                    let cur_eol = tab.eol;
                    let cur_lang = lang.clone();
                    let pos_text = format!("{}:{}", cur.line, cur.col);

                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .when(tab.dirty, |v| {
                            v.child(micro_capsule(
                                state,
                                3.0,
                                || true,
                                segment_btn(
                                    state,
                                    move || state.save_tab(),
                                    text(move || state.t("pane.save"))
                                        .text_size(move || px(state.ui_small_px()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || {
                                            tok(state.appearance.get(), "status-blocked")
                                        }),
                                ),
                            ))
                        })
                        .child(micro_capsule(
                            state,
                            5.0,
                            || false,
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(2.0))
                                .child(
                                    view().px(px(4.0)).child(
                                        text(pos_text)
                                            .text_size(move || px(state.ui_small_px()))
                                            .text_color(move || {
                                                tok(state.appearance.get(), "fg-muted")
                                            }),
                                    ),
                                )
                                .child(capsule_dot(state))
                                // Clickable Encoding picker (Reopen with / Save with)
                                .child(glass_dropdown_menu(
                                    state,
                                    208.0,
                                    Placement::Top,
                                    Align::End,
                                    true,
                                    quiet_menu_trigger(state, enc),
                                    move || {
                                        let mut reopen_col = view().flex_col().gap(px(1.0));
                                        let mut save_col = view().flex_col().gap(px(1.0));
                                        for &(label, enc_id, bom_flag) in
                                            crate::state::file_types::SUPPORTED_ENCODINGS
                                        {
                                            let t1 = tid_enc.clone();
                                            let e_arg = if bom_flag && enc_id == "UTF-8" {
                                                "UTF-8-BOM"
                                            } else {
                                                enc_id
                                            };
                                            let checked = cur_enc.eq_ignore_ascii_case(enc_id)
                                                && cur_bom == bom_flag;
                                            reopen_col =
                                                reopen_col.child(glass_menu_item_checked(
                                                    state,
                                                    false,
                                                    label.to_owned(),
                                                    None,
                                                    move || {
                                                        state.reopen_tab_with_encoding(&t1, e_arg)
                                                    },
                                                ));
                                            let t2 = tid_enc.clone();
                                            save_col = save_col.child(glass_menu_item_checked(
                                                state,
                                                checked,
                                                label.to_owned(),
                                                None,
                                                move || {
                                                    state.set_tab_save_encoding(
                                                        &t2, enc_id, bom_flag,
                                                    )
                                                },
                                            ));
                                        }
                                        view()
                                            .flex_col()
                                            .gap(px(1.0))
                                            .child(
                                                submenu()
                                                    .offset(px(2.0))
                                                    .trigger(glass_submenu_trigger(
                                                        state,
                                                        Some(IconName::Refresh),
                                                        state.t("status.reopenEncoding").to_owned(),
                                                    ))
                                                    .child(reopen_col),
                                            )
                                            .child(
                                                submenu()
                                                    .offset(px(2.0))
                                                    .trigger(glass_submenu_trigger(
                                                        state,
                                                        Some(IconName::File),
                                                        state.t("status.saveEncoding").to_owned(),
                                                    ))
                                                    .child(save_col),
                                            )
                                            .into_element()
                                    },
                                ))
                                .child(capsule_dot(state))
                                // Clickable EOL picker
                                .child(glass_dropdown_menu(
                                    state,
                                    132.0,
                                    Placement::Top,
                                    Align::End,
                                    true,
                                    quiet_menu_trigger(state, eol_label),
                                    move || {
                                        let mut col = view().flex_col().gap(px(1.0));
                                        for eol_opt in [
                                            crate::state::types::Eol::Lf,
                                            crate::state::types::Eol::Crlf,
                                            crate::state::types::Eol::Cr,
                                        ] {
                                            let tid = tid_eol.clone();
                                            col = col.child(glass_menu_item_checked(
                                                state,
                                                cur_eol == eol_opt,
                                                eol_opt.as_str().to_owned(),
                                                None,
                                                move || state.set_tab_eol(&tid, eol_opt),
                                            ));
                                        }
                                        col.into_element()
                                    },
                                ))
                                .child(capsule_dot(state))
                                // Clickable Language mode picker
                                .child(glass_dropdown_menu(
                                    state,
                                    176.0,
                                    Placement::Top,
                                    Align::End,
                                    true,
                                    quiet_menu_trigger(state, lang),
                                    move || {
                                        let mut col = view().flex_col().gap(px(1.0));
                                        for &(label, hint) in
                                            crate::state::file_types::SUPPORTED_LANGUAGES
                                        {
                                            let tid = tid_lang.clone();
                                            col = col.child(glass_menu_item_checked(
                                                state,
                                                cur_lang == label,
                                                label.to_owned(),
                                                None,
                                                move || state.set_tab_language(&tid, label, hint),
                                            ));
                                        }
                                        col.into_element()
                                    },
                                )),
                        ))
                        .into_element()
                }
                TabKind::Diff => {
                    if tab.diff_old_image_uri.is_some() || tab.diff_new_image_uri.is_some() {
                        let fmt = crate::state::image::image_format_label(
                            tab.path.as_deref().unwrap_or(&tab.title),
                        );
                        let delta = crate::state::image::format_size_delta(
                            tab.diff_old_size,
                            tab.diff_new_size,
                        );
                        let info = format!("Diff · {delta} · {fmt}");
                        return micro_capsule(
                            state,
                            8.0,
                            || false,
                            text(info)
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-muted")),
                        )
                        .into_element();
                    }
                    let eol = tab
                        .diff_new_eol
                        .as_deref()
                        .or(tab.diff_old_eol.as_deref())
                        .unwrap_or("LF");
                    let info = format!("Diff · {} · {}", tab.encoding, eol);
                    micro_capsule(
                        state,
                        8.0,
                        || false,
                        text(info)
                            .text_size(move || px(state.ui_small_px()))
                            .text_color(move || tok(state.appearance.get(), "fg-muted")),
                    )
                    .into_element()
                }
                TabKind::Terminal => {
                    let shell = tab.shell.as_deref().unwrap_or("pwsh");
                    let info = format!("{shell} · {}", tab.size);
                    micro_capsule(
                        state,
                        8.0,
                        || false,
                        text(info)
                            .text_size(move || px(state.ui_small_px()))
                            .text_color(move || tok(state.appearance.get(), "fg-muted")),
                    )
                    .into_element()
                }
                TabKind::Extension => micro_capsule(
                    state,
                    8.0,
                    || false,
                    text(state.t("common.extension"))
                        .text_size(move || px(state.ui_small_px()))
                        .text_color(move || tok(state.appearance.get(), "fg-muted")),
                )
                .into_element(),
            }
        }))
        // Compact Liquid Glass action capsule (`⌘` + `⚙`; glass toggle lives in Settings & Palette)
        .child(micro_capsule(
            state,
            2.5,
            || false,
            view()
                .flex_row()
                .items_center()
                .gap(px(1.0))
                .child(capsule_icon_btn(
                    state,
                    IconName::Command,
                    11.0,
                    "命令面板 (Ctrl+K)",
                    move || state.overlay.set(OverlayKind::Palette),
                ))
                .child(capsule_icon_btn(
                    state,
                    IconName::Settings,
                    11.5,
                    move || state.t("settings.title"),
                    move || state.overlay.set(OverlayKind::Settings),
                )),
        ));

    view()
        .h(px(STATUS_BAR_H))
        .px(px(INSET))
        .flex_row()
        .items_center()
        .justify_between()
        .flex_shrink_0()
        .bg(move || status_bar_bg(state.appearance.get(), state.glass_on.get()))
        .child(left)
        .child(center)
        .child(right)
}

/// Returns the parent directory relative to `project_cwd` (normalized with `/`).
/// Files directly inside `project_cwd` return `None` to avoid redundant labels.
pub fn relative_parent_dir(file_path: &str, project_cwd: &str) -> Option<String> {
    let norm_file = file_path.replace('\\', "/");
    let (dir, _) = norm_file.rsplit_once('/')?;
    if dir.is_empty() {
        return None;
    }
    let norm_cwd = project_cwd.replace('\\', "/");
    let cwd_trimmed = norm_cwd.trim_end_matches('/');
    if !cwd_trimmed.is_empty() {
        let dir_cmp = if cfg!(windows) {
            dir.to_ascii_lowercase()
        } else {
            dir.to_owned()
        };
        let cwd_cmp = if cfg!(windows) {
            cwd_trimmed.to_ascii_lowercase()
        } else {
            cwd_trimmed.to_owned()
        };
        if dir_cmp == cwd_cmp {
            return None;
        }
        if dir_cmp.starts_with(&cwd_cmp) && dir.as_bytes().get(cwd_trimmed.len()) == Some(&b'/') {
            let rel = &dir[cwd_trimmed.len() + 1..];
            return (!rel.is_empty()).then(|| rel.to_owned());
        }
    }
    Some(dir.to_owned())
}

/// Returns ancestor directories between `project_cwd` (exclusive) and `file_path`'s parent (inclusive).
fn ancestor_dirs_to_expand(file_path: &str, project_cwd: &str) -> Vec<String> {
    let norm_file = file_path.replace('\\', "/");
    let Some((dir, _)) = norm_file.rsplit_once('/') else {
        return Vec::new();
    };
    let norm_cwd = project_cwd.replace('\\', "/");
    let cwd_trimmed = norm_cwd.trim_end_matches('/');
    if cwd_trimmed.is_empty() {
        return Vec::new();
    }
    let dir_cmp = if cfg!(windows) {
        dir.to_ascii_lowercase()
    } else {
        dir.to_owned()
    };
    let cwd_cmp = if cfg!(windows) {
        cwd_trimmed.to_ascii_lowercase()
    } else {
        cwd_trimmed.to_owned()
    };
    if !dir_cmp.starts_with(&cwd_cmp) || dir.as_bytes().get(cwd_trimmed.len()) != Some(&b'/') {
        return Vec::new();
    }
    let rel = &dir[cwd_trimmed.len() + 1..];
    let mut cur = cwd_trimmed.to_owned();
    let mut out = Vec::new();
    for part in rel.split('/').filter(|s| !s.is_empty()) {
        cur.push('/');
        cur.push_str(part);
        out.push(cur.clone());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_status_breakdown_counts_all_four_states() {
        let mk = |status: AgentStatus| AgentItem {
            id: "hc:a".to_owned(),
            project_id: "p1".to_owned(),
            name: "a".to_owned(),
            program_key: "pi".to_owned(),
            program_name: "pi".to_owned(),
            session_title: "a".to_owned(),
            status,
            blocked_kind: None,
            progress: None,
            task: String::new(),
            elapsed: String::new(),
            since_ms: None,
            turn: 0,
            seen_turn: None,
            pinned: false,
            tab_id: None,
            hc_address: None,
        };
        assert_eq!(agent_status_breakdown(&[]), (0, 0, 0, 0));
        assert_eq!(
            agent_status_breakdown(&[mk(AgentStatus::Idle), mk(AgentStatus::Idle)]),
            (0, 0, 0, 2)
        );
        assert_eq!(
            agent_status_breakdown(&[
                mk(AgentStatus::Working),
                mk(AgentStatus::Blocked),
                mk(AgentStatus::Done),
                mk(AgentStatus::Idle),
                mk(AgentStatus::Working),
            ]),
            (2, 1, 1, 1)
        );
    }

    #[test]
    fn relative_parent_dir_formats_nested_root_and_external_paths() {
        assert_eq!(
            relative_parent_dir("D:\\repo\\neo-yard\\src\\views\\status_bar.rs", "D:\\repo\\neo-yard"),
            Some("src/views".to_owned())
        );
        assert_eq!(
            relative_parent_dir("D:/repo/neo-yard/Cargo.toml", "D:/repo/neo-yard/"),
            None
        );
        assert_eq!(
            relative_parent_dir("/home/dev/app/pkg/mod.go", "/home/dev/app"),
            Some("pkg".to_owned())
        );
        assert_eq!(
            relative_parent_dir("C:/other/dir/note.md", "D:/repo/neo-yard"),
            Some("C:/other/dir".to_owned())
        );
        assert_eq!(
            ancestor_dirs_to_expand("D:\\repo\\neo-yard\\src\\views\\status_bar.rs", "D:/repo/neo-yard"),
            vec![
                "D:/repo/neo-yard/src".to_owned(),
                "D:/repo/neo-yard/src/views".to_owned(),
            ]
        );
        assert_eq!(
            ancestor_dirs_to_expand("D:/repo/neo-yard/Cargo.toml", "D:/repo/neo-yard"),
            Vec::<String>::new()
        );
    }
}
