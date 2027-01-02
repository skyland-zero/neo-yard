//! Left slide-out Liquid Glass session drawer: filters, session switching,
//! footer navigation shortcuts and the add-host CTA.

use nsh_core::prelude::*;
use nsh_core::{PanActivation, PanDirection};

use crate::anim::{Anim, DRAWER_W, drawer_should_settle_open, settle_drawer};
use crate::models::{
    AgentCliKind, AgentSession, AgentStatus, InboxFilter, MainTab, SESSION_PAGE_SIZE,
    now_epoch_ms, sort_agent_sessions, split_sessions_active_archived,
};
use crate::state::AppState;
use crate::theme::{FONT_MONO, allow_box_shadows, rgba_u8, white_a, with_alpha};
use crate::ui::icons::{IconName, icon};
use crate::ui::status_indicator::display_indicator;
use crate::ui::{
    PillTone, action_pill, box_shadow, press_fx, project_badge,
};

pub const DRAWER_OPEN_DISTANCE: f32 = DRAWER_W;

fn drawer_circle_button(
    state: &AppState,
    label: &'static str,
    icon_name: IconName,
    icon_size: f32,
    on_press: impl Fn() + 'static,
) -> View {
    let st_style = state.clone();
    let st_icon = state.clone();
    press_fx(
        view()
            .role(AccessibilityRole::Button)
            .label(label)
            .items_center()
            .justify_center()
            .w(px(30.0))
            .h(px(30.0))
            .rounded_full()
            .border_1()
            .on_press(move || on_press())
            .style_with(move |s| {
                let p = st_style.palette.get();
                let bg = if p.dark {
                    rgba_u8(255, 255, 255, 0.08)
                } else {
                    rgba_u8(15, 23, 42, 0.06)
                };
                s.bg(bg).border_color(p.glass_border)
            })
            .child(icon(icon_name, icon_size, move || {
                st_icon.palette.get().fg_secondary
            })),
        state,
        0.9,
        1.0,
    )
}

fn drawer_item(state: &AppState, a: &AgentSession) -> View {
    let id = a.id.clone();
    let (title, project_name) = a.card_title_and_project();
    let machine_name = a.machine_name.trim().to_owned();
    let summary = a.meaningful_summary();
    let badge = a.project_badge.clone();
    let badge_color = crate::ui::badge_color_from_hex(&a.badge_color);
    let status = a.status;
    let display = state.machines.with(|machines| {
        let machine = crate::session_status::machine_for_agent(machines, a);
        crate::session_status::resolve_summary(a, machine)
    });

    let st_press = state.clone();
    let st_long = state.clone();
    let st_style = state.clone();
    let st_title = state.clone();
    let st_proj = state.clone();
    let st_sep = state.clone();
    let st_machine = state.clone();
    let st_summary = state.clone();

    let selected_closure = {
        let id = id.clone();
        move || {
            st_style.active_agent_id.get() == id
                && st_style.active_tab.get() == crate::models::MobileTab::Agent
        }
    };
    let selected_closure2 = selected_closure.clone();
    let selected_closure3 = selected_closure.clone();

    let id_long = id.clone();
    let card = view()
        .role(AccessibilityRole::Button)
        .px(px(12.0))
        .py(px(10.0))
        .gap(px(4.0))
        .rounded(px(14.0))
        .border_1()
        .on_press(move || {
            // Chat is the primary surface; Terminal stays one tap away.
            st_press.open_agent(&id, crate::models::PanelMode::Chat);
            st_press.drawer_open.set(false);
        })
        .on_long_press(move || {
            st_long.open_tab_actions(&id_long);
        })
        .long_press_delay(360.0)
        .style_with(move |s| {
            let p = st_style.palette.get();
            let on = selected_closure();
            let bg = if on {
                with_alpha(p.primary, if p.dark { 0.22 } else { 0.14 })
            } else if p.dark {
                rgba_u8(255, 255, 255, 0.04)
            } else {
                rgba_u8(255, 255, 255, 0.48)
            };
            let border = if on {
                with_alpha(p.primary, 0.45)
            } else if p.dark {
                rgba_u8(255, 255, 255, 0.08)
            } else {
                rgba_u8(255, 255, 255, 0.75)
            };
            let shadow = if on && allow_box_shadows() {
                if p.dark {
                    vec![
                        box_shadow(0.0, 1.0, 0.0, 0.0, white_a(0.22), true),
                        box_shadow(
                            0.0,
                            4.0,
                            12.0,
                            0.0,
                            with_alpha(p.primary, 0.2),
                            false,
                        ),
                    ]
                } else {
                    vec![
                        box_shadow(0.0, 1.0, 0.0, 0.0, white_a(0.95), true),
                        box_shadow(
                            0.0,
                            3.0,
                            10.0,
                            0.0,
                            rgba_u8(10, 102, 224, 0.10),
                            false,
                        ),
                    ]
                }
            } else {
                Vec::new()
            };
            s.bg(bg).border_color(border).shadow(shadow)
        })
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(display_indicator(state, display, 8.0, {
                    let st = state.clone();
                    move || st.drawer_open.get()
                }))
                .child(project_badge(&badge, badge_color))
                .child(
                    text(title)
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(13.0))
                        .truncate()
                        .text_color(move || st_title.palette.get().foreground),
                ),
        )
        .when(project_name.is_some() || !machine_name.is_empty(), |v| {
            let mut meta: Vec<AnyElement> = Vec::new();
            if let Some(proj) = project_name {
                meta.push(
                    text(proj)
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(11.0))
                        .number_of_lines(1)
                        .flex_shrink_1()
                        .min_w(px(0.0))
                        .text_color(move || st_proj.palette.get().fg_secondary)
                        .into_element(),
                );
            }
            if !meta.is_empty() && !machine_name.is_empty() {
                meta.push(
                    text("·")
                        .flex_shrink_0()
                        .text_size(px(10.5))
                        .text_color(move || st_sep.palette.get().fg_dim)
                        .into_element(),
                );
            }
            if !machine_name.is_empty() {
                meta.push(
                    text(machine_name)
                        .font_family(FONT_MONO)
                        .flex_shrink_0()
                        .text_size(px(10.5))
                        .number_of_lines(1)
                        .text_color(move || st_machine.palette.get().fg_dim)
                        .into_element(),
                );
            }
            v.child(view().flex_row().items_center().gap(px(5.0)).children(meta))
        })
        .when_some(summary, |v, summary_text| {
            v.child(
                text(summary_text)
                    .text_size(px(11.5))
                    .truncate()
                    .text_color(move || {
                        let p = st_summary.palette.get();
                        match status {
                            AgentStatus::Blocked => p.blocked,
                            AgentStatus::Done => p.done,
                            AgentStatus::Error => p.error,
                            _ => p.fg_muted,
                        }
                    }),
            )
        });
    let _ = selected_closure2;
    let _ = selected_closure3;

    press_fx(card, state, 0.97, 0.9)
}

pub fn session_drawer(state: &AppState, anim: Anim) -> View {
    let filter = signal(InboxFilter::All);
    let visible_limit = signal(SESSION_PAGE_SIZE);
    let more_open = signal(false);
    let more_limit = signal(SESSION_PAGE_SIZE);

    let st_root = state.clone();
    let st_root_pan = state.clone();
    let st_root_end = state.clone();
    let st_scrim = state.clone();
    let st_scrim_press = state.clone();
    let progress = anim.drawer_x.interpolate(&[0.0, DRAWER_W], &[0.0, 1.0]);

    // Opacity-only scrim: avoids per-frame full-screen Android backdrop blur
    // recording and the abrupt blur pop when `drawer_open` toggles on release.
    let scrim = view()
        .absolute()
        .inset_0()
        .bg(move || st_scrim.palette.get().scrim)
        .bind_opacity(&progress)
        .on_press(move || st_scrim_press.drawer_open.set(false));

    // Header
    let st_stats = state.clone();
    let st_title = state.clone();
    let st_sub = state.clone();
    let st_settings = state.clone();
    let st_close = state.clone();

    let header = view()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(4.0))
        .child(
            view()
                .gap(px(2.0))
                .child(
                    text({
                        let st = st_title.clone();
                        move || st.t("drawer.title")
                    })
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(19.0))
                        .text_color(move || st_title.palette.get().foreground),
                )
                .child(
                    text({
                        let st = st_sub.clone();
                        move || {
                            let c = st_stats.counts.get();
                            format!(
                                "{} · {}",
                                c.all,
                                st.tf("inbox.hostsOnline", &[("n", &c.online_machines.to_string())])
                            )
                        }
                    })
                    .text_size(px(11.5))
                    .text_color(move || st_sub.palette.get().fg_muted),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(drawer_circle_button(
                    state,
                    state.t_untracked("drawer.settings"),
                    IconName::Settings,
                    15.0,
                    move || {
                        st_settings.drawer_open.set(false);
                        st_settings.settings_open.set(true);
                    },
                ))
                .child(drawer_circle_button(
                    state,
                    state.t_untracked("common.close"),
                    IconName::Close,
                    15.0,
                    move || st_close.drawer_open.set(false),
                )),
        );

    // Active-session model switch entry (rare action, tucked in the drawer;
    // only shown for verified live Agent CLIs).
    let model_entry = dynamic({
        let st_entry = state.clone();
        move || {
            let agent = st_entry.active_agent.get()?;
            if !agent.is_live {
                return None;
            }
            let kind = AgentCliKind::from_hint(agent.app_hint.as_deref())?;
            let st_press = st_entry.clone();
            let st_style = st_entry.clone();
            let st_title = st_entry.clone();
            let st_sub = st_entry.clone();
            let st_arrow = st_entry.clone();
            Some(
                press_fx(
                    view()
                        .role(AccessibilityRole::Button)
                        .label("模型切换")
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(12.0))
                        .py(px(9.0))
                        .rounded(px(14.0))
                        .border_1()
                        .on_press(move || {
                            st_press.drawer_open.set(false);
                            st_press.open_model_switch();
                        })
                        .style_with(move |s| {
                            let p = st_style.palette.get();
                            let bg = if p.dark {
                                rgba_u8(255, 255, 255, 0.06)
                            } else {
                                rgba_u8(255, 255, 255, 0.58)
                            };
                            s.bg(bg).border_color(p.glass_border)
                        })
                        .child(
                            text("模型")
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(12.5))
                                .text_color(move || st_title.palette.get().foreground),
                        )
                        .child(
                            text(format!("{} · 选择模型", kind.display_name()))
                            .font_family(FONT_MONO)
                            .flex_1()
                            .text_size(px(10.5))
                            .number_of_lines(1)
                            .text_color(move || st_sub.palette.get().fg_muted),
                        )
                        .child(icon(IconName::ChevronRight, 15.0, move || {
                            st_arrow.palette.get().fg_dim
                        })),
                    &st_entry,
                    0.97,
                    0.9,
                )
                .into_element(),
            )
        }
    });

    // Filter pills (matches Inbox order and labels).
    let filters: [(InboxFilter, &str); 4] = [
        (InboxFilter::All, "inbox.filterAll"),
        (InboxFilter::Blocked, "inbox.filterBlocked"),
        (InboxFilter::Working, "inbox.filterWorking"),
        (InboxFilter::Done, "inbox.filterDone"),
    ];
    let mut filter_views: Vec<View> = Vec::with_capacity(4);
    for (fid, fkey) in filters {
        let st_style = state.clone();
        let st_text = state.clone();
        let st_lbl = state.clone();
        let st_a11y = state.clone();
        let pill = view()
            .role(AccessibilityRole::Button)
            .label(move || st_a11y.t(fkey))
            .px(px(10.0))
            .items_center()
            .justify_center()
            .rounded_full()
            .h(px(27.0))
            .border_1()
            .on_press(move || {
                filter.set(fid);
                visible_limit.set(SESSION_PAGE_SIZE);
                more_open.set(false);
                more_limit.set(SESSION_PAGE_SIZE);
            })
            .style_with(move |s| {
                let p = st_style.palette.get();
                let on = filter.get() == fid;
                let bg = if on {
                    with_alpha(p.primary, if p.dark { 0.26 } else { 0.16 })
                } else if p.dark {
                    rgba_u8(255, 255, 255, 0.06)
                } else {
                    rgba_u8(255, 255, 255, 0.52)
                };
                let border = if on {
                    with_alpha(p.primary, 0.48)
                } else {
                    p.glass_border
                };
                s.bg(bg).border_color(border)
            })
            .child(
                text(move || st_lbl.t(fkey))
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(11.5))
                    .text_color(move || {
                        let p = st_text.palette.get();
                        if filter.get() == fid {
                            p.primary
                        } else {
                            p.fg_secondary
                        }
                    }),
            );
        filter_views.push(press_fx(pill, state, 0.94, 1.0));
    }
    let filter_row = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(2.0))
        .children(filter_views);

    // Session list
    let st_list = state.clone();
    let list = scroll()
        .flex_1()
        .min_h(px(0.0))
        .scrollbar(false)
        .child(
            view().gap(px(8.0)).pb(px(8.0)).child(dynamic(move || {
                if !st_list.drawer_open.get() && !anim.drawer_keep_mounted.get() {
                    return view();
                }
                let f = filter.get();
                let all: Vec<AgentSession> = st_list
                    .agents
                    .with(|list| list.iter().map(AgentSession::metadata_clone).collect());
                let now_ms = now_epoch_ms();
                let (active_all, archived_all) = split_sessions_active_archived(all, now_ms);
                let active: Vec<AgentSession> = match f {
                    InboxFilter::Blocked => active_all
                        .into_iter()
                        .filter(|a| {
                            matches!(a.status, AgentStatus::Blocked | AgentStatus::Error)
                        })
                        .collect(),
                    InboxFilter::Working => active_all
                        .into_iter()
                        .filter(|a| a.status == AgentStatus::Working)
                        .collect(),
                    InboxFilter::Done => active_all
                        .into_iter()
                        .filter(|a| a.status == AgentStatus::Done)
                        .collect(),
                    InboxFilter::All => sort_agent_sessions(active_all),
                };
                let archived = if f == InboxFilter::All {
                    archived_all
                } else {
                    Vec::new()
                };
                let limit = visible_limit.get().max(SESSION_PAGE_SIZE);
                let active_visible: Vec<AgentSession> =
                    active.iter().take(limit).cloned().collect();
                let mut rows: Vec<View> = active_visible
                    .iter()
                    .map(|a| drawer_item(&st_list, a))
                    .collect();

                if active.len() > active_visible.len() {
                    let remaining = active.len() - active_visible.len();
                    rows.push(
                        view()
                            .items_center()
                            .child(action_pill(
                                &st_list,
                                format!("加载更多 · 还有 {remaining} 个"),
                                PillTone::Neutral,
                                true,
                                false,
                                move || {
                                    visible_limit.update(|limit| {
                                        *limit = limit.saturating_add(SESSION_PAGE_SIZE);
                                    });
                                },
                            )),
                    );
                }

                if !archived.is_empty() {
                    let open = more_open.get();
                    let st_anim = st_list.clone();
                    rows.push(
                        view()
                            .items_center()
                            .child(action_pill(
                                &st_list,
                                format!(
                                    "归档 · {} 个会话",
                                    archived.len()
                                ),
                                PillTone::Neutral,
                                true,
                                open,
                                move || {
                                    let mode = st_anim.motion_mode.get_untracked();
                                    if st_anim.runtime_available
                                        && crate::theme::motion_enabled(mode)
                                    {
                                        animate_layout(nsh_core::LayoutAnimation {
                                            create: None,
                                            update: Some(nsh_core::LayoutTransition::spring(
                                                crate::theme::spring_for(mode, "liquid"),
                                            )),
                                            delete: None,
                                        });
                                    }
                                    more_open.update(|v| *v = !*v);
                                },
                            )),
                    );
                    if open {
                        let more_limit_value = more_limit.get().max(SESSION_PAGE_SIZE);
                        let archived_visible: Vec<AgentSession> =
                            archived.iter().take(more_limit_value).cloned().collect();
                        rows.extend(
                            archived_visible
                                .iter()
                                .map(|a| drawer_item(&st_list, a)),
                        );
                        if archived.len() > archived_visible.len() {
                            let remaining = archived.len() - archived_visible.len();
                            rows.push(
                                view()
                                    .items_center()
                                    .child(action_pill(
                                        &st_list,
                                        format!("加载更多 · 还有 {remaining} 个"),
                                        PillTone::Neutral,
                                        true,
                                        false,
                                        move || {
                                            more_limit.update(|limit| {
                                                *limit =
                                                    limit.saturating_add(SESSION_PAGE_SIZE);
                                            });
                                        },
                                    )),
                            );
                        }
                    }
                }

                if rows.is_empty() {
                    let st_empty = st_list.clone();
                    return view()
                        .py(px(24.0))
                        .items_center()
                        .child(
                            text({
                                let st = st_empty.clone();
                                move || st.t("drawer.empty")
                            })
                                .text_size(px(12.5))
                                .text_color(move || st_empty.palette.get().fg_muted),
                        );
                }
                view().gap(px(8.0)).pb(px(8.0)).children(rows)
            })),
        );

    // Footer navigation
    let mut nav_views: Vec<View> = Vec::with_capacity(3);
    let navs = [
        (MainTab::Inbox, "tab.inbox"),
        (MainTab::Code, "tab.code"),
        (MainTab::Machines, "tab.machines"),
    ];
    for (main, label_key) in navs {
        let st_style = state.clone();
        let st_text = state.clone();
        let st_lbl = state.clone();
        let st_a11y = state.clone();
        let st_press = state.clone();
        let btn = view()
            .role(AccessibilityRole::Button)
            .label(move || st_a11y.t(label_key))
            .flex_1()
            .items_center()
            .justify_center()
            .h(px(32.0))
            .rounded_full()
            .border_1()
            .on_press(move || {
                st_press.switch_main_tab(main);
                st_press.drawer_open.set(false);
            })
            .style_with(move |s| {
                let p = st_style.palette.get();
                let bg = if p.dark {
                    rgba_u8(255, 255, 255, 0.07)
                } else {
                    rgba_u8(255, 255, 255, 0.64)
                };
                s.bg(bg).border_color(p.glass_border)
            })
            .child(
                text(move || st_lbl.t(label_key))
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(12.0))
                    .text_color(move || st_text.palette.get().fg_secondary),
            );
        nav_views.push(press_fx(btn, state, 0.94, 1.0));
    }

    let st_cta_style = state.clone();
    let st_cta_text = state.clone();
    let st_cta_press = state.clone();
    let st_host_btn = state.clone();
    let st_host_txt = state.clone();
    let add_cta = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(press_fx(
            view()
                .role(AccessibilityRole::Button)
                .label("新建会话")
                .flex_1()
                .items_center()
                .justify_center()
                .h(px(38.0))
                .rounded_full()
                .on_press(move || {
                    st_cta_press.drawer_open.set(false);
                    st_cta_press.open_new_session(None);
                })
                .style_with(move |s| {
                    let p = st_cta_style.palette.get();
                    let shadow = if allow_box_shadows() {
                        vec![box_shadow(
                            0.0,
                            6.0,
                            18.0,
                            0.0,
                            with_alpha(p.primary, 0.34),
                            false,
                        )]
                    } else {
                        Vec::new()
                    };
                    s.bg(p.primary).shadow(shadow)
                })
                .flex_row()
                .gap(px(5.0))
                .child(icon(IconName::Plus, 14.0, move || {
                    st_cta_style.palette.get().primary_fg
                }))
                .child(
                    text({
                        let st = st_cta_text.clone();
                        move || st.t("drawer.newSession")
                    })
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(13.0))
                        .text_color(move || st_cta_text.palette.get().primary_fg),
                ),
            state,
            0.96,
            1.0,
        ))
        .child(press_fx(
            view()
                .role(AccessibilityRole::Button)
                .label({
                    let st = st_host_btn.clone();
                    move || st.t("machines.addHost")
                })
                .px(px(12.0))
                .items_center()
                .justify_center()
                .h(px(38.0))
                .rounded_full()
                .border_1()
                .on_press(move || {
                    st_host_btn.drawer_open.set(false);
                    st_host_btn.add_host_open.set(true);
                })
                .style_with(move |s| {
                    let p = st_host_btn.palette.get();
                    let bg = if p.dark {
                        rgba_u8(255, 255, 255, 0.08)
                    } else {
                        rgba_u8(255, 255, 255, 0.68)
                    };
                    s.bg(bg).border_color(p.glass_border)
                })
                .flex_row()
                .gap(px(4.0))
                .child(icon(IconName::Plus, 13.0, move || {
                    st_host_btn.palette.get().fg_secondary
                }))
                .child(
                    text({
                        let st = st_host_txt.clone();
                        move || st.t("tab.machines")
                    })
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(12.0))
                        .text_color(move || st_host_txt.palette.get().fg_secondary),
                ),
            state,
            0.95,
            1.0,
        ));

    let st_border = state.clone();
    let footer = view()
        .pt(px(12.0))
        .gap(px(8.0))
        .border_t_1()
        .border_t_color(move || st_border.palette.get().glass_border)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .children(nav_views),
        )
        .child(add_cta);

    let st_pad_top = state.clone();
    let st_pad_bottom = state.clone();
    let inner = view()
        .flex_1()
        .px(px(14.0))
        .gap(px(12.0))
        .pt(move || {
            let _ = &st_pad_top;
            px((safe_area().top.0 + 10.0).max(16.0))
        })
        .pb(move || {
            let _ = &st_pad_bottom;
            px((safe_area().bottom.0 + 14.0).max(20.0))
        })
        .child(header)
        .child(model_entry)
        .child(filter_row)
        .child(list)
        .child(footer);

    // Solid full-height reading surface (per AGENTS.md §4: never use
    // pane-sized glass, keeping drawer drag at 120fps on Android).
    let st_panel_bg = state.clone();
    let panel = view()
        .relative()
        .z_index(2)
        .w(px(DRAWER_W))
        .h(relative(1.0))
        .rounded_tr(px(26.0))
        .rounded_br(px(26.0))
        .border_r_1()
        .overflow_hidden()
        .style_with(move |s| {
            let p = st_panel_bg.palette.get();
            s.bg(p.solid_card).border_r_color(p.glass_border)
        })
        .bind_translate_x(
            &anim
                .drawer_x
                .interpolate(&[0.0, DRAWER_W], &[-(DRAWER_W + 2.0), 0.0]),
        )
        .child(inner);

    view()
        .absolute()
        .inset_0()
        .flex_row()
        .z_index(60)
        .pointer_events(move || {
            if st_root.drawer_open.get() {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .pan_values(Some(&anim.drawer_x), None)
        .pan_activation(
            PanActivation::horizontal(px(8.0), px(14.0)).direction(PanDirection::Left),
        )
        .pan_enabled(move || st_root_pan.drawer_open.get())
        .on_pan_start(move |_: &PanEvent| {
            if !anim.drawer_keep_mounted.get_untracked() {
                anim.drawer_keep_mounted.set(true);
            }
        })
        .on_pan_end(move |e: &PanEvent| {
            let x = e.value_x.unwrap_or(DRAWER_W + e.translation.x.0);
            let open = drawer_should_settle_open(true, x, e.velocity_x, e.cancelled);
            settle_drawer(&st_root_end, anim, open, x, e.velocity_x);
        })
        .child(scrim)
        .child(panel)
}
