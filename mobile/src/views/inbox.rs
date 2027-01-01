//! Inbox: floating iOS 26 large-title header with Liquid Glass orbs, filter
//! pills and grouped agent session cards.

use nsh_core::prelude::*;

use crate::models::{
    AgentSession, AgentStatus, InboxFilter, MobileTab, SESSION_PAGE_SIZE, SessionDisplayState,
    now_epoch_ms, sort_agent_sessions, split_sessions_active_archived,
};
use crate::state::AppState;
use crate::theme::{FONT_MONO, rgba_u8, status_color, with_alpha};
use crate::ui::icons::{IconName, icon};
use crate::ui::status_indicator::{
    display_indicator, status_indicator, working_card_glow, working_dots,
};
use crate::ui::{
    CardRim, GlassOpts, PillTone, action_pill, action_pill_icon, content_card, glass_surface,
    overlay_open, press_fx, project_badge,
};

fn inbox_visible(state: &AppState, compact: bool) -> impl Fn() -> bool + 'static {
    let st = state.clone();
    move || {
        let tab = st.active_tab.get();
        tab == MobileTab::Inbox
            || (compact && tab != MobileTab::Code && tab != MobileTab::Machines)
    }
}

fn agent_card(state: &AppState, a: &AgentSession, compact: bool) -> View {
    let id = a.id.clone();
    let title = a.title.clone();
    let summary = a.summary.clone();
    let machine_name = a.machine_name.clone();
    let machine_label = machine_name.clone();
    let updated_at = a.updated_at.clone();
    let stale = a.stale;
    let display = state.machines.with(|machines| {
        let machine = crate::session_status::machine_for_agent(machines, a);
        crate::session_status::resolve_summary(a, machine)
    });
    let is_working = matches!(display, SessionDisplayState::Working);
    let is_offline = matches!(
        display,
        SessionDisplayState::OfflineCached { .. }
            | SessionDisplayState::TranscriptError { .. }
    );
    let trailing_label = match &display {
        SessionDisplayState::Reconnecting { .. } => {
            if compact {
                format!("{machine_name} · 重连中")
            } else {
                "重连中".to_owned()
            }
        }
        SessionDisplayState::OfflineCached { .. } => {
            if compact {
                format!("{machine_name} · 离线缓存")
            } else {
                "离线缓存".to_owned()
            }
        }
        _ => {
            if compact {
                if stale {
                    format!("{machine_name} · 缓存")
                } else {
                    machine_name.clone()
                }
            } else if stale {
                format!("缓存 · {updated_at}")
            } else {
                updated_at.clone()
            }
        }
    };
    let badge = a.project_badge.clone();
    let badge_color = crate::ui::badge_color_from_hex(&a.badge_color);
    let status = a.status;
    let pinned = a.pinned;

    let is_blocked = matches!(status, AgentStatus::Blocked | AgentStatus::Error);

    let st_press = state.clone();
    let st_long = state.clone();
    let st_selected = state.clone();
    let st_title = state.clone();
    let st_summary = state.clone();
    let st_time = state.clone();
    let st_pin = state.clone();
    let st_machine_pill = state.clone();
    let st_machine_text = state.clone();

    let rim = if is_offline {
        CardRim::Blocked
    } else if is_working {
        CardRim::Working
    } else if is_blocked {
        CardRim::Blocked
    } else if compact && st_selected.active_agent_id.get_untracked() == id {
        CardRim::Primary
    } else {
        CardRim::Default
    };

    // Assemble header row separately so the pin/machine elements sit inline.
    let mut header_children: Vec<AnyElement> = Vec::new();
    header_children.push(display_indicator(
        state,
        display,
        10.0,
        inbox_visible(state, compact),
    ));
    header_children.push(project_badge(&badge, badge_color).into_element());
    header_children.push(
        text(title)
            .font_weight(FontWeight::SEMIBOLD)
            .flex_1()
            .text_size(px(if compact { 13.0 } else { 14.0 }))
            .number_of_lines(1)
            .text_color(move || st_title.palette.get().foreground)
            .into_element(),
    );
    if pinned {
        header_children.push(
            icon(IconName::Pin, 12.0, move || st_pin.palette.get().fg_muted).into_element(),
        );
    }
    if !compact {
        header_children.push(
            view()
                .px(px(8.0))
                .items_center()
                .justify_center()
                .h(px(20.0))
                .rounded_full()
                .border_1()
                .style_with(move |s| {
                    let p = st_machine_pill.palette.get();
                    let bg = if p.dark {
                        rgba_u8(255, 255, 255, 0.08)
                    } else {
                        rgba_u8(15, 23, 42, 0.06)
                    };
                    s.bg(bg).border_color(p.glass_border)
                })
                .child(
                    text(machine_label.clone())
                        .font_family(FONT_MONO)
                        .text_size(px(10.5))
                        .text_color(move || st_machine_text.palette.get().fg_secondary),
                )
                .into_element(),
        );
    }

    let card_body = view()
        .gap(if compact { px(6.0) } else { px(8.0) })
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .children(header_children),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(summary)
                        .flex_1()
                        .text_size(px(12.5))
                        .number_of_lines(1)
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
                .when(is_working, |v| {
                    let st_dots = state.clone();
                    v.child(working_dots(&st_dots, 3.0, inbox_visible(state, compact)))
                })
                .child(
                    text(trailing_label)
                    .font_family(FONT_MONO)
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .text_color(move || st_time.palette.get().fg_dim),
                ),
        );

    let id_press = id.clone();
    let id_long = id.clone();
    let mut card = content_card(state, rim, card_body)
        .role(AccessibilityRole::Button)
        .on_press(move || {
            st_press.open_agent(&id_press, crate::models::PanelMode::Chat)
        })
        .on_long_press(move || {
            if status == AgentStatus::Done {
                st_long.toggle_pin_agent(&id_long);
            } else {
                st_long.mark_agent_unread(&id_long);
            }
        });
    if is_working {
        card = card
            .relative()
            .child(working_card_glow(state, inbox_visible(state, compact)));
    }

    let padded = if compact {
        press_fx(card, state, 0.985, 0.92).px(px(12.0)).py(px(10.0))
    } else {
        press_fx(card, state, 0.985, 0.92).px(px(14.0)).py(px(12.0))
    };
    padded
}

fn section_group(
    state: &AppState,
    title: &str,
    color: Hsla,
    items: &[AgentSession],
    compact: bool,
) -> Option<View> {
    if items.is_empty() {
        return None;
    }
    let st_count = state.clone();
    let cards: Vec<View> = items
        .iter()
        .map(|a| agent_card(state, a, compact))
        .collect();
    let working_live = title == "工作中"
        && state.machines.with(|machines| {
            items.iter().any(|a| {
                let machine = crate::session_status::machine_for_agent(machines, a);
                matches!(
                    crate::session_status::resolve_summary(a, machine),
                    SessionDisplayState::Working
                )
            })
        });
    let marker: AnyElement = if working_live {
        status_indicator(
            state,
            AgentStatus::Working,
            8.0,
            inbox_visible(state, compact),
        )
    } else {
        view()
            .w(px(7.0))
            .h(px(7.0))
            .rounded_full()
            .bg(color)
            .into_element()
    };
    Some(
        view()
            .gap(px(8.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(4.0))
                    .child(marker)
                    .child(
                        text(format!("{title} · {}", items.len()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(12.0))
                            .text_color(move || st_count.palette.get().fg_secondary),
                    ),
            )
            .child(view().gap(px(10.0)).children(cards)),
    )
}

fn sorted(list: Vec<AgentSession>) -> Vec<AgentSession> {
    sort_agent_sessions(list)
}

pub fn inbox(state: &AppState, compact: bool) -> View {
    let items = dynamic({
        let st = state.clone();
        move || {
            let tab = st.active_tab.get();
            let visible = if compact {
                !matches!(tab, MobileTab::Code | MobileTab::Machines)
            } else {
                tab == MobileTab::Inbox
            };
            if !visible {
                return view();
            }
            let p = st.palette.get();
            let f = st.inbox_filter.get();
            // Cards only need metadata; cloning full chat/terminal histories
            // for every session on each agents update is very expensive.
            let list: Vec<AgentSession> =
                st.agents.with(|all| all.iter().map(AgentSession::metadata_clone).collect());
            let filtered: Vec<AgentSession> = match f {
                InboxFilter::Blocked => list
                    .into_iter()
                    .filter(|a| {
                        matches!(a.status, AgentStatus::Blocked | AgentStatus::Error)
                    })
                    .collect(),
                InboxFilter::Done => list
                    .into_iter()
                    .filter(|a| a.status == AgentStatus::Done)
                    .collect(),
                InboxFilter::Working => list
                    .into_iter()
                    .filter(|a| a.status == AgentStatus::Working)
                    .collect(),
                InboxFilter::All => list,
            };

            // Newest activity first; sessions inactive for >7 days go to the
            // collapsed "更多" archive. Both lists paginate to avoid rendering
            // hundreds of terminals at once.
            let now_ms = now_epoch_ms();
            let (active, archived) = split_sessions_active_archived(filtered, now_ms);
            let visible_limit = st.inbox_visible_limit.get().max(SESSION_PAGE_SIZE);
            let visible: Vec<AgentSession> = active.iter().take(visible_limit).cloned().collect();

            let blocked = sorted(
                visible
                    .iter()
                    .filter(|a| {
                        matches!(a.status, AgentStatus::Blocked | AgentStatus::Error)
                    })
                    .cloned()
                    .collect(),
            );
            let done = sorted(
                visible
                    .iter()
                    .filter(|a| a.status == AgentStatus::Done)
                    .cloned()
                    .collect(),
            );
            let working = sorted(
                visible
                    .iter()
                    .filter(|a| a.status == AgentStatus::Working)
                    .cloned()
                    .collect(),
            );
            let idle = sorted(
                visible
                    .iter()
                    .filter(|a| a.status == AgentStatus::Idle)
                    .cloned()
                    .collect(),
            );

            let mut children: Vec<AnyElement> = Vec::new();
            for group in [
                section_group(
                    &st,
                    "需要处理",
                    status_color(&p, AgentStatus::Blocked),
                    &blocked,
                    compact,
                ),
                section_group(
                    &st,
                    "已完成",
                    status_color(&p, AgentStatus::Done),
                    &done,
                    compact,
                ),
                section_group(
                    &st,
                    "工作中",
                    status_color(&p, AgentStatus::Working),
                    &working,
                    compact,
                ),
                section_group(
                    &st,
                    "空闲",
                    status_color(&p, AgentStatus::Idle),
                    &idle,
                    compact,
                ),
            ]
            .into_iter()
            .flatten()
            {
                children.push(group.into_element());
            }

            if active.len() > visible.len() {
                let remaining = active.len() - visible.len();
                let st_more = st.clone();
                children.push(
                    view()
                        .items_center()
                        .child(action_pill(
                            &st,
                            format!("加载更多 · 还有 {remaining} 个"),
                            PillTone::Neutral,
                            false,
                            false,
                            move || st_more.show_more_inbox(),
                        ))
                        .into_element(),
                );
            }

            if !archived.is_empty() {
                let open = st.inbox_more_open.get();
                let st_toggle = st.clone();
                let st_fg = st.clone();
                let st_muted = st.clone();
                let st_link = st.clone();
                let archived_count = archived.len();
                let more_header = content_card(
                    &st,
                    CardRim::Default,
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .px(px(14.0))
                        .py(px(12.0))
                        .child(
                            view()
                                .gap(px(2.0))
                                .flex_1()
                                .min_w(px(0.0))
                                .child(
                                    text(format!("归档 · {archived_count}"))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(px(14.0))
                                        .text_color(move || st_fg.palette.get().foreground),
                                )
                                .child(
                                    text("非当前打开 Tab 或超过 7 天无活动")
                                        .text_size(px(11.5))
                                        .text_color(move || st_muted.palette.get().fg_muted),
                                ),
                        )
                        .child(
                            text(if open { "收起" } else { "展开" })
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(12.0))
                                .text_color(move || st_link.palette.get().primary),
                        ),
                )
                .role(AccessibilityRole::Button)
                .label("归档会话")
                .on_press(move || st_toggle.toggle_inbox_more());
                children.push(press_fx(more_header, &st, 0.985, 0.94).into_element());

                if open {
                    let more_limit = st.inbox_more_limit.get().max(SESSION_PAGE_SIZE);
                    let archived_visible: Vec<AgentSession> =
                        archived.iter().take(more_limit).cloned().collect();
                    let cards: Vec<View> = archived_visible
                        .iter()
                        .map(|a| agent_card(&st, a, compact))
                        .collect();
                    if !cards.is_empty() {
                        children.push(view().gap(px(10.0)).children(cards).into_element());
                    }
                    if archived.len() > archived_visible.len() {
                        let remaining = archived.len() - archived_visible.len();
                        let st_more = st.clone();
                        children.push(
                            view()
                                .items_center()
                                .child(action_pill(
                                    &st,
                                    format!("加载更多 · 还有 {remaining} 个"),
                                    PillTone::Neutral,
                                    false,
                                    false,
                                    move || st_more.show_more_archived(),
                                ))
                                .into_element(),
                        );
                    }
                }
            }

            if children.is_empty() {
                let has_machines = st.machines.with(|m| !m.is_empty());
                let has_any_agents = st.agents.with(|a| !a.is_empty());
                let st_t = st.clone();
                let st_d = st.clone();
                let (title, desc, cta_label, cta_action): (&str, &str, &str, Box<dyn Fn()>) =
                    if !has_machines {
                        let st_go = st.clone();
                        (
                            "欢迎使用 Yard",
                            "还没有添加 SSH 主机。前往「主机」复制本机 Ed25519 公钥并连接你的电脑或服务器。",
                            "添加 SSH 主机",
                            Box::new(move || {
                                st_go.switch_main_tab(crate::models::MainTab::Machines);
                                st_go.add_host_open.set(true);
                            }),
                        )
                    } else if !has_any_agents {
                        let st_new = st.clone();
                        (
                            "暂无活跃会话",
                            "主机已添加，点击下方按钮新建终端 / Agent 会话，或点右上角刷新。",
                            "新建会话",
                            Box::new(move || st_new.open_new_session(None)),
                        )
                    } else {
                        let st_all = st.clone();
                        (
                            "当前筛选暂无会话",
                            "切换筛选条件或点击「全部」查看所有会话。",
                            "查看全部",
                            Box::new(move || st_all.set_inbox_filter(InboxFilter::All)),
                        )
                    };
                return content_card(
                    &st,
                    CardRim::Default,
                    view()
                        .gap(px(10.0))
                        .items_center()
                        .py(px(26.0))
                        .px(px(18.0))
                        .child(
                            text(title)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(16.0))
                                .text_color(move || st_t.palette.get().foreground),
                        )
                        .child(
                            text(desc)
                                .text_size(px(12.5))
                                .text_center()
                                .text_color(move || st_d.palette.get().fg_muted),
                        )
                        .child(if cta_label == "新建会话" {
                            action_pill_icon(
                                &st,
                                cta_label,
                                IconName::Plus,
                                false,
                                PillTone::Primary,
                                true,
                                false,
                                move || cta_action(),
                            )
                        } else {
                            action_pill(
                                &st,
                                cta_label,
                                PillTone::Primary,
                                true,
                                false,
                                move || cta_action(),
                            )
                        }),
                );
            }

            view().gap(px(16.0)).children(children)
        }
    });

    let body = scroll()
        .flex_1()
        .scrollbar(false)
        .child(
            view()
                .pt(px(if compact { 116.0 } else { 128.0 }))
                .pb(px(if compact { 16.0 } else { 96.0 }))
                .px(px(if compact { 12.0 } else { 14.0 }))
                .child(items),
        );

    // Floating header
    let st_hdr_bg = state.clone();
    let st_title = state.clone();
    let st_sub = state.clone();
    let st_sub_text = state.clone();
    let st_settings = state.clone();
    let st_settings_text = state.clone();
    let st_refresh = state.clone();
    let st_refresh_text = state.clone();
    let st_add = state.clone();

    let filters: [(InboxFilter, &str); 4] = [
        (InboxFilter::All, "全部"),
        (InboxFilter::Blocked, "待处理"),
        (InboxFilter::Done, "已完成"),
        (InboxFilter::Working, "工作中"),
    ];
    let mut filter_views: Vec<View> = Vec::with_capacity(4);
    for (fid, label) in filters {
        let st_style = state.clone();
        let st_text = state.clone();
        let st_count = state.clone();
        let st_press = state.clone();
        let pill = view()
            .role(AccessibilityRole::Button)
            .label(label)
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .px(px(12.0))
            .flex_shrink_0()
            .h(px(32.0))
            .rounded_full()
            .border_1()
            .on_press(move || st_press.set_inbox_filter(fid))
            .style_with(move |s| {
                let p = st_style.palette.get();
                let on = st_style.inbox_filter.get() == fid;
                let bg = if on { p.primary } else { p.glass_strong };
                let border = if on {
                    with_alpha(p.primary, 0.85)
                } else {
                    p.glass_border
                };
                s.bg(bg).border_color(border).shadow(Vec::new())
            })
            .child(
                text(label)
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(12.5))
                    .text_color(move || {
                        let p = st_text.palette.get();
                        if st_text.inbox_filter.get() == fid {
                            p.primary_fg
                        } else {
                            p.fg_secondary
                        }
                    }),
            )
            .child(
                text(move || {
                    let c = st_count.counts.get();
                    let n = match fid {
                        InboxFilter::All => c.all,
                        InboxFilter::Blocked => c.blocked,
                        InboxFilter::Done => c.done,
                        InboxFilter::Working => c.working,
                    };
                    n.to_string()
                })
                .font_family(FONT_MONO)
                .text_size(px(11.0))
                .text_color(move || {
                    let p = st_count.palette.get();
                    if st_count.inbox_filter.get() == fid {
                        rgba_u8(255, 255, 255, 0.82)
                    } else {
                        p.fg_dim
                    }
                }),
            );
        filter_views.push(press_fx(pill, state, 0.94, 1.0));
    }

    let header = view()
        .absolute()
        .left_0()
        .right_0()
        .top_0()
        .gap(px(10.0))
        .pb(px(12.0))
        .z_index(20)
        .pointer_events(PointerEvents::BoxNone)
        .style_with(move |s| {
            let _ = &st_hdr_bg;
            // Keep top strip unobstructed so scrolled content refracts cleanly
            // beneath the grouped iOS 26 Liquid Glass toolbar capsule.
            s
        })
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .pt(px(10.0))
                .px(px(if compact { 14.0 } else { 16.0 }))
                .child(
                    view()
                        .gap(px(2.0))
                        .child(
                            text(if compact { "收件箱" } else { "收件箱" })
                                .font_weight(FontWeight::BOLD)
                                .text_size(px(if compact { 24.0 } else { 30.0 }))
                                .letter_spacing(px(-0.4))
                                .text_color(move || st_title.palette.get().foreground),
                        )
                        .child(
                            text(move || {
                                let _ = &st_sub;
                                format!("{} 台主机在线", st_sub.counts.get().online_machines)
                            })
                            .text_size(px(12.0))
                            .text_color(move || st_sub_text.palette.get().fg_muted),
                        ),
                )
                .child({
                    // iOS 26 grouped toolbar capsule: shares a single real AGSL
                    // Liquid Glass backdrop across [↻ ⚙ +] (keeps live
                    // backdrops <= 2 per screen for zero jank).
                    let st_frost = state.clone();
                    let st_add_text = st_add.clone();
                    let opts = GlassOpts::new(crate::theme::radius::FULL)
                        .strong()
                        .interactive()
                        .native_glass()
                        .frosted(move || {
                            !compact
                                && st_frost.active_tab.get() == crate::models::MobileTab::Inbox
                                && !overlay_open(&st_frost)
                        });
                    glass_surface(
                        state,
                        opts,
                        view()
                            .flex_row()
                            .items_center()
                            .h(px(40.0))
                            .px(px(4.0))
                            .child(press_fx(
                                view()
                                    .role(AccessibilityRole::Button)
                                    .label("刷新会话")
                                    .w(px(36.0))
                                    .h(px(34.0))
                                    .rounded_full()
                                    .items_center()
                                    .justify_center()
                                    .on_press(move || st_refresh.refresh_live_hosts())
                                    .child(icon(IconName::Refresh, 17.0, move || {
                                        st_refresh_text.palette.get().foreground
                                    })),
                                state,
                                0.88,
                                0.72,
                            ))
                            .child(press_fx(
                                view()
                                    .role(AccessibilityRole::Button)
                                    .label("设置")
                                    .w(px(36.0))
                                    .h(px(34.0))
                                    .rounded_full()
                                    .items_center()
                                    .justify_center()
                                    .on_press(move || st_settings.settings_open.set(true))
                                    .child(icon(IconName::Settings, 17.0, move || {
                                        st_settings_text.palette.get().foreground
                                    })),
                                state,
                                0.88,
                                0.72,
                            ))
                            .child(press_fx(
                                view()
                                    .role(AccessibilityRole::Button)
                                    .label("新建会话")
                                    .w(px(36.0))
                                    .h(px(34.0))
                                    .rounded_full()
                                    .items_center()
                                    .justify_center()
                                    .on_press(move || st_add.open_new_session(None))
                                    .child(icon(IconName::Plus, 19.0, move || {
                                        st_add_text.palette.get().primary
                                    })),
                                state,
                                0.88,
                                0.72,
                            )),
                    )
                }),
        )
        .child(
            scroll()
                .horizontal()
                .scrollbar(false)
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(if compact { 12.0 } else { 14.0 }))
                        .children(filter_views),
                ),
        );

    view()
        .flex_1()
        .relative()
        .child(body)
        .child(header)
}
