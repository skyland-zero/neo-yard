//! Machines: device Ed25519 public key banner, real core-saved hosts plus
//! demo preview hosts, TOFU mismatch reset, hc update pill and connection
//! lifecycle actions (connect / reconnect / disconnect / delete).

use nsh_core::prelude::*;

use crate::models::{Machine, PanelMode};
use crate::state::{AppState, short_pubkey};
use crate::theme::{FONT_MONO, radius, with_alpha};
use crate::ui::icons::{IconName, icon};
use crate::ui::{
    CardRim, GlassOpts, PillTone, action_pill, action_pill_icon, content_card, glass_surface,
    overlay_open, press_fx,
};

fn hc_version_label(version: &str) -> String {
    if version.trim().is_empty() || version == "—" {
        "hc 未检测".to_owned()
    } else {
        format!("hc v{version}")
    }
}

fn agent_version_label(version: &str) -> String {
    if version.trim().is_empty() || version == "—" {
        "yard-agent 未检测".to_owned()
    } else {
        format!("yard-agent {version}")
    }
}

fn armed_delete_pill(state: &AppState, host_id: String) -> View {
    let armed = signal(false);
    let seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
    let st = state.clone();
    let st_style = state.clone();
    let st_txt = state.clone();
    let st_motion = state.clone();
    let pill = view()
        .role(AccessibilityRole::Button)
        .label("删除主机")
        .flex_row()
        .items_center()
        .justify_center()
        .px(px(10.0))
        .h(px(28.0))
        .rounded_full()
        .border_1()
        .style_with(move |s| {
            let p = st_style.palette.get();
            if armed.get() {
                s.bg(p.error).border_color(p.error)
            } else {
                s.bg(with_alpha(p.error, if p.dark { 0.16 } else { 0.10 }))
                    .border_color(with_alpha(p.error, 0.36))
            }
        })
        .transition()
        .duration(move || crate::theme::scaled_ms(st_motion.motion_mode.get(), crate::theme::HOVER_MS))
        .ease_bezier(0.22, 1.0, 0.36, 1.0)
        .on_press(move || {
            if armed.get_untracked() {
                armed.set(false);
                st.delete_host(&host_id);
            } else {
                armed.set(true);
                let g = seq.get().wrapping_add(1);
                seq.set(g);
                let seq_ref = seq.clone();
                spawn(async move {
                    timer(std::time::Duration::from_secs(3)).await;
                    if seq_ref.get() == g {
                        armed.set(false);
                    }
                });
            }
        })
        .child(
            text(move || if armed.get() { "确认删除" } else { "删除" })
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(11.5))
                .text_color(move || {
                    let p = st_txt.palette.get();
                    if armed.get() { p.primary_fg } else { p.error }
                }),
        );
    press_fx(pill, state, 0.94, 0.92)
}

fn machine_card(state: &AppState, m: &Machine, compact: bool) -> View {
    let id = m.id.clone();
    let name = m.name.clone();
    let host_label = format!("{}@{}:{}", m.user, m.host, m.port);
    let online = m.online;
    let connecting = m.connecting;
    let saved = m.saved;
    let hc_outdated = m.hc_outdated;
    let hc_updating = m.hc_updating;
    let hc_label = hc_version_label(&m.hc_version);
    let agent_label = agent_version_label(&m.agent_version);
    let active_agents = m.active_agents;
    let latency_ms = m.latency_ms;
    let online_error = m.last_error.clone();
    let last_error = m
        .last_error
        .clone()
        .unwrap_or_else(|| "主机离线".to_owned());
    let tofu_mismatch = m.tofu_mismatch.clone();
    let has_mismatch = tofu_mismatch.is_some();

    let st_name = state.clone();
    let st_demo_bg = state.clone();
    let st_demo_text = state.clone();
    let st_dot = state.clone();
    let st_status = state.clone();
    let st_addr = state.clone();
    let st_hc_pill = state.clone();
    let st_hc_dot = state.clone();
    let st_hc_text = state.clone();
    let st_agent_pill = state.clone();
    let st_agent_dot = state.clone();
    let st_agent_text = state.clone();
    let st_meta = state.clone();
    let st_err = state.clone();

    let mut children: Vec<AnyElement> = Vec::new();

    let mut header_right: Option<View> = None;
    if online && !connecting && hc_outdated {
        let st_update = state.clone();
        let update_id = id.clone();
        let label = if hc_updating { "更新中…" } else { "更新 hc" };
        header_right = Some(action_pill(
            state,
            label,
            PillTone::Amber,
            true,
            false,
            move || {
                if !hc_updating {
                    st_update.update_machine_hc(&update_id);
                }
            },
        ));
    }

    let status_label = if connecting {
        "连接中…"
    } else if online {
        "在线"
    } else {
        "离线"
    };
    let mut name_row = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            text(name.clone())
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(16.0))
                .text_color(move || st_name.palette.get().foreground),
        );
    if !saved {
        name_row = name_row.child(
            view()
                .px(px(6.0))
                .h(px(18.0))
                .rounded(px(6.0))
                .border_1()
                .items_center()
                .justify_center()
                .style_with(move |s| {
                    let p = st_demo_bg.palette.get();
                    s.bg(with_alpha(p.fg_muted, 0.10))
                        .border_color(with_alpha(p.fg_muted, 0.28))
                })
                .child(
                    text("演示")
                        .font_family(FONT_MONO)
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(10.0))
                        .text_color(move || st_demo_text.palette.get().fg_muted),
                ),
        );
    }
    name_row = name_row
        .child(dynamic({
            let st_d = st_dot.clone();
            move || {
                let p = st_d.palette.get();
                let color = if connecting {
                    p.blocked
                } else if online {
                    p.done
                } else {
                    p.idle
                };
                let dot = view().w(px(7.0)).h(px(7.0)).rounded_full().bg(color);
                if connecting
                    && st_d.app_active.get()
                    && crate::theme::motion_enabled(st_d.motion_mode.get())
                {
                    dot.animate_pulse().into_element()
                } else {
                    dot.into_element()
                }
            }
        }))
        .child(
            text(status_label)
                .text_size(px(12.0))
                .text_color(move || {
                    let p = st_status.palette.get();
                    if connecting {
                        p.blocked
                    } else if online {
                        p.done
                    } else {
                        p.fg_muted
                    }
                }),
        );

    let mut header = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            view()
                .gap(px(2.0))
                .flex_1()
                .min_w(px(0.0))
                .child(name_row)
                .child(
                    text(host_label)
                        .font_family(FONT_MONO)
                        .text_size(px(12.0))
                        .text_color(move || st_addr.palette.get().fg_muted),
                ),
        );
    if let Some(right) = header_right {
        header = header.child(right);
    }
    children.push(header.into_element());

    if let Some((expected, actual)) = tofu_mismatch {
        let st_warn_bg = state.clone();
        let st_warn_title = state.clone();
        let st_warn_line = state.clone();
        let st_warn_line2 = state.clone();
        let st_reset = state.clone();
        let reset_id = id.clone();
        children.push(
            view()
                .gap(px(4.0))
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(radius::FIELD))
                .border_1()
                .style_with(move |s| {
                    let p = st_warn_bg.palette.get();
                    s.bg(with_alpha(p.error, 0.10))
                        .border_color(with_alpha(p.error, 0.36))
                })
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(icon(IconName::Alert, 13.5, move || {
                            st_warn_title.palette.get().error
                        }))
                        .child(
                            text("主机指纹已变更，连接被拒绝")
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(12.0))
                                .text_color(move || st_warn_title.palette.get().error),
                        ),
                )
                .child(
                    text(format!("原指纹：{expected}"))
                        .font_family(FONT_MONO)
                        .text_size(px(10.5))
                        .number_of_lines(1)
                        .text_color(move || st_warn_line.palette.get().fg_muted),
                )
                .child(
                    text(format!("新指纹：{actual}"))
                        .font_family(FONT_MONO)
                        .text_size(px(10.5))
                        .number_of_lines(1)
                        .text_color(move || st_warn_line2.palette.get().fg_muted),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .mt(px(2.0))
                        .child(action_pill(
                            state,
                            "重置指纹",
                            PillTone::Danger,
                            true,
                            false,
                            move || st_reset.reset_machine_fingerprint(&reset_id),
                        )),
                )
                .into_element(),
        );
    }

    if connecting {
        let st_conn = state.clone();
        let del_id = id.clone();
        let mut row = view()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .pt(px(2.0))
            .child(
                text("连接中…")
                    .text_size(px(12.0))
                    .text_color(move || st_conn.palette.get().blocked),
            );
        if saved {
            let st_conn_rename = state.clone();
            let rename_id = id.clone();
            row = row.child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(action_pill(
                        state,
                        "编辑",
                        PillTone::Neutral,
                        true,
                        false,
                        move || st_conn_rename.open_rename_host(&rename_id),
                    ))
                    .child(armed_delete_pill(state, del_id)),
            );
        }
        children.push(row.into_element());
    } else if online {
        let pills_row = view()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(10.0))
                    .h(px(24.0))
                    .rounded_full()
                    .border_1()
                    .style_with(move |s| {
                        let p = st_hc_pill.palette.get();
                        let (bg, border) = if hc_outdated {
                            (with_alpha(p.blocked, 0.14), with_alpha(p.blocked, 0.42))
                        } else {
                            (with_alpha(p.done, 0.14), with_alpha(p.done, 0.36))
                        };
                        s.bg(bg).border_color(border)
                    })
                    .child(
                        view()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded_full()
                            .bg(move || {
                                let p = st_hc_dot.palette.get();
                                if hc_outdated { p.blocked } else { p.done }
                            }),
                    )
                    .child(
                        text(hc_label)
                            .font_family(FONT_MONO)
                            .text_size(px(11.0))
                            .text_color(move || {
                                let p = st_hc_text.palette.get();
                                if hc_outdated { p.blocked } else { p.done }
                            }),
                    ),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(10.0))
                    .h(px(24.0))
                    .rounded_full()
                    .border_1()
                    .style_with(move |s| {
                        let p = st_agent_pill.palette.get();
                        s.bg(with_alpha(p.primary, 0.14))
                            .border_color(with_alpha(p.primary, 0.34))
                    })
                    .child(
                        view()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded_full()
                            .bg(move || st_agent_dot.palette.get().primary),
                    )
                    .child(
                        text(agent_label)
                            .font_family(FONT_MONO)
                            .text_size(px(11.0))
                            .text_color(move || st_agent_text.palette.get().primary),
                    ),
            );
        children.push(pills_row.into_element());

        let st_open_agent = state.clone();
        let st_open_toast = state.clone();
        let st_new_session = state.clone();
        let machine_name = name.clone();
        let machine_id = id.clone();
        let new_session_id = id.clone();
        let terminal_pill = action_pill(
            state,
            "终端",
            PillTone::Neutral,
            true,
            false,
            move || {
                let now_ms = crate::models::now_epoch_ms();
                let all = st_open_agent.agents.get_untracked();
                let (active_sessions, _) =
                    crate::models::split_sessions_active_archived(all, now_ms);
                let found = active_sessions.into_iter().find(|a| {
                    !a.stale
                        && (a.machine_id.as_deref() == Some(machine_id.as_str())
                            || a.machine_name == machine_name)
                });
                if let Some(a) = found {
                    st_open_agent.open_agent(&a.id, PanelMode::Terminal);
                } else {
                    st_open_toast.show_toast(format!("{machine_name} 暂无可用活跃终端会话"));
                }
            },
        );
        let mut action_row = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(terminal_pill);
        if saved {
            action_row = action_row.child(action_pill(
                state,
                "新建",
                PillTone::Primary,
                true,
                true,
                move || st_new_session.open_new_session(Some(&new_session_id)),
            ));
        }
        let meta_text = match latency_ms {
            Some(ms) => format!("{active_agents} 个活跃 Agent · {ms}ms"),
            None => format!("{active_agents} 个活跃 Agent"),
        };
        children.push(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .pt(px(2.0))
                .child(
                    text(meta_text)
                        .text_size(px(12.0))
                        .text_color(move || st_meta.palette.get().fg_muted),
                )
                .child(action_row)
                .into_element(),
        );
        // Channel-level sync failures keep the host online; surface the error
        // here instead of hiding it until the whole host goes offline.
        if let Some(err) = online_error {
            let st_online_err = state.clone();
            children.push(
                text(err)
                    .text_size(px(12.0))
                    .number_of_lines(2)
                    .text_color(move || st_online_err.palette.get().blocked)
                    .into_element(),
            );
        }

        if saved {
            let st_rename = state.clone();
            let rename_id = id.clone();
            let st_reconnect = state.clone();
            let reconnect_id = id.clone();
            let st_disconnect = state.clone();
            let disconnect_id = id.clone();
            let delete_id = id.clone();
            children.push(
                view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .child(action_pill(
                        state,
                        "编辑",
                        PillTone::Neutral,
                        true,
                        false,
                        move || st_rename.open_rename_host(&rename_id),
                    ))
                    .child(action_pill(
                        state,
                        "重连",
                        PillTone::Neutral,
                        true,
                        false,
                        move || st_reconnect.reconnect_machine(&reconnect_id),
                    ))
                    .child(action_pill(
                        state,
                        "断开",
                        PillTone::Amber,
                        true,
                        false,
                        move || st_disconnect.disconnect_machine(&disconnect_id),
                    ))
                    .child(armed_delete_pill(state, delete_id))
                    .into_element(),
            );
        }
    } else {
        let st_connect = state.clone();
        let connect_id = id.clone();
        let offline_delete_id = id.clone();
        let st_demo_reconnect = state.clone();
        let demo_reconnect_id = id.clone();
        let mut offline_row = view()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .pt(px(2.0))
            .child(
                text(last_error)
                    .flex_1()
                    .min_w(px(if compact { 120.0 } else { 0.0 }))
                    .text_size(px(12.0))
                    .number_of_lines(2)
                    .text_color(move || st_err.palette.get().fg_dim),
            );
        if saved {
            let st_offline_rename = state.clone();
            let rename_id = id.clone();
            let mut actions = view().flex_row().flex_wrap().items_center().gap(px(6.0));
            if !has_mismatch {
                actions = actions.child(action_pill(
                    state,
                    "连接",
                    PillTone::Primary,
                    true,
                    false,
                    move || st_connect.reconnect_machine(&connect_id),
                ));
            }
            actions = actions
                .child(action_pill(
                    state,
                    "编辑",
                    PillTone::Neutral,
                    true,
                    false,
                    move || st_offline_rename.open_rename_host(&rename_id),
                ))
                .child(armed_delete_pill(state, offline_delete_id));
            offline_row = offline_row.child(actions);
        } else {
            offline_row = offline_row.child(action_pill(
                state,
                "重连",
                PillTone::Neutral,
                true,
                false,
                move || st_demo_reconnect.reconnect_machine(&demo_reconnect_id),
            ));
        }
        children.push(offline_row.into_element());
    }

    content_card(
        state,
        if has_mismatch {
            CardRim::Blocked
        } else {
            CardRim::Default
        },
        view().gap(px(10.0)).children(children),
    )
    .p(px(14.0))
}

pub fn machines(state: &AppState, compact: bool) -> View {
    let st_key_title = state.clone();
    let st_key_sub = state.clone();
    let st_key = state.clone();
    let st_copy = state.clone();

    let key_banner = content_card(
        state,
        CardRim::Primary,
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                view()
                    .gap(px(2.0))
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        text("本机 SSH 公钥 (Ed25519)")
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(13.5))
                            .text_color(move || st_key_title.palette.get().foreground),
                    )
                    .child(
                        text(move || short_pubkey(&st_key.device_pub_key.get()))
                            .font_family(FONT_MONO)
                            .text_size(px(11.5))
                            .number_of_lines(1)
                            .text_color(move || st_key_sub.palette.get().fg_muted),
                    ),
            )
            .child(action_pill(
                state,
                "复制",
                PillTone::Neutral,
                true,
                false,
                move || st_copy.copy_pub_key(),
            )),
    )
    .px(px(14.0))
    .py(px(12.0));

    let st_cards = state.clone();
    let cards = dynamic(move || {
        let list = st_cards.machines.get();
        if list.is_empty() {
            let st_title = st_cards.clone();
            let st_desc = st_cards.clone();
            let st_btn = st_cards.clone();
            return content_card(
                &st_cards,
                CardRim::Default,
                view()
                    .gap(px(10.0))
                    .items_center()
                    .py(px(22.0))
                    .px(px(16.0))
                    .child(
                        text("还没有添加 SSH 主机")
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.0))
                            .text_color(move || st_title.palette.get().foreground),
                    )
                    .child(
                        text("先复制上方 Ed25519 公钥并加入服务器 ~/.ssh/authorized_keys，再点击添加主机。")
                            .text_size(px(12.5))
                            .text_center()
                            .text_color(move || st_desc.palette.get().fg_muted),
                    )
                    .child(action_pill_icon(
                        &st_cards,
                        "添加 SSH 主机",
                        IconName::Plus,
                        false,
                        PillTone::Primary,
                        true,
                        false,
                        move || st_btn.add_host_open.set(true),
                    )),
            );
        }
        let views: Vec<View> = list
            .iter()
            .map(|m| machine_card(&st_cards, m, compact))
            .collect();
        view().gap(px(12.0)).children(views)
    });

    let body = scroll()
        .flex_1()
        .scrollbar(false)
        .child(
            view()
                .pt(move || px(if compact { 68.0 } else { safe_area().top.0 + 76.0 }))
                .pb(move || px(if compact { 16.0 } else { safe_area().bottom.0 + 92.0 }))
                .px(px(if compact { 10.0 } else { 14.0 }))
                .gap(px(12.0))
                .child(key_banner)
                .child(cards),
        );

    let st_hdr_bg = state.clone();
    let st_title = state.clone();
    let st_sub = state.clone();
    let st_sub_text = state.clone();
    let st_add = state.clone();
    let st_refresh = state.clone();

    let header = view()
        .absolute()
        .left_0()
        .right_0()
        .top_0()
        .px(px(if compact { 12.0 } else { 16.0 }))
        .pt(move || px(if compact { 10.0 } else { safe_area().top.0 + 10.0 }))
        .pb(px(12.0))
        .flex_row()
        .items_center()
        .justify_between()
        .z_index(20)
        .pointer_events(PointerEvents::BoxNone)
        .style_with(move |s| {
            let _ = &st_hdr_bg;
            s
        })
        .child(
            view()
                .gap(px(2.0))
                .child(
                    text("主机")
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(if compact { 24.0 } else { 30.0 }))
                        .letter_spacing(px(-0.4))
                        .text_color(move || st_title.palette.get().foreground),
                )
                .child(
                    text(move || {
                        let c = st_sub.counts.get();
                        format!("{} 台在线 · {} 台离线", c.online_machines, c.offline_machines)
                    })
                    .text_size(px(12.0))
                    .text_color(move || st_sub_text.palette.get().fg_muted),
                ),
        )
        .child({
            // iOS 26 grouped toolbar capsule: single native AGSL Glass surface
            // shared by [↻ + 添加] (total live backdrops <= 2).
            let st_frost = state.clone();
            let st_ref_txt = state.clone();
            let opts = GlassOpts::new(radius::FULL).strong().frosted(move || {
                !compact
                    && st_frost.active_tab.get() == crate::models::MobileTab::Machines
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
                            .label("刷新")
                            .w(px(36.0))
                            .h(px(34.0))
                            .rounded_full()
                            .items_center()
                            .justify_center()
                            .on_press(move || st_refresh.refresh_live_hosts())
                            .child(icon(IconName::Refresh, 17.0, move || {
                                st_ref_txt.palette.get().foreground
                            })),
                        state,
                        0.88,
                        0.72,
                    ))
                    .child(press_fx(
                        view()
                            .role(AccessibilityRole::Button)
                            .label("添加主机")
                            .flex_row()
                            .gap(px(4.0))
                            .h(px(34.0))
                            .px(px(12.0))
                            .rounded_full()
                            .items_center()
                            .justify_center()
                            .on_press(move || st_add.add_host_open.set(true))
                            .child(icon(IconName::Plus, 15.0, move || {
                                st_add.palette.get().primary
                            }))
                            .child(
                                text("添加")
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(13.5))
                                    .text_color(move || st_add.palette.get().primary),
                            ),
                        state,
                        0.92,
                        0.76,
                    )),
            )
        });

    let top_scrim = if compact {
        None
    } else {
        let st_ts = state.clone();
        Some(
            crate::ui::edge_scrim(
                state,
                crate::ui::EdgeSide::Top,
                false,
                true,
                || safe_area().top.0 + 48.0,
                move || st_ts.active_tab.get() == crate::models::MobileTab::Machines,
            )
            .z_index(19),
        )
    };

    view()
        .flex_1()
        .relative()
        .child(body)
        .children(top_scrim)
        .child(header)
}
