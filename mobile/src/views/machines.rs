//! Machines: compact device SSH key card (expanded onboarding when empty),
//! unified host alias display, clean primary actions (`终端` / `新建` / `···`),
//! and a dedicated `machine_action_sheet` that guards destructive disconnect /
//! delete actions behind two-step confirmation.

use nsh_core::prelude::*;

use crate::models::{Machine, PanelMode};
use crate::state::{AppState, short_pubkey};
use crate::theme::{FONT_MONO, HOVER_MS, radius, scaled_ms, with_alpha};
use crate::ui::icons::{IconName, icon};
use crate::ui::{
    CardRim, GlassOpts, PillTone, action_pill, action_pill_icon, bottom_sheet_sized_dyn,
    content_card, glass_surface, overlay_open, press_fx,
};

fn hc_version_label(state: &AppState, version: &str) -> String {
    if version.trim().is_empty() || version == "—" {
        state.t("machines.hcMissing").to_owned()
    } else {
        format!("hc v{version}")
    }
}

fn agent_version_label(state: &AppState, version: &str) -> String {
    if version.trim().is_empty() || version == "—" {
        state.t("machines.agentMissing").to_owned()
    } else {
        format!("yard-agent {version}")
    }
}

/// Prefer the hostname/alias learned from live `hc` sessions when `m.name`
/// is empty or literally identical to the raw IP/host string, keeping Inbox
/// and Hosts consistent.
pub(crate) fn display_host_title(state: &AppState, m: &Machine) -> String {
    let name = m.name.trim();
    if !name.is_empty() && name != m.host.trim() {
        return name.to_owned();
    }
    let from_agent = state.agents.with(|list| {
        list.iter()
            .find(|a| a.machine_id.as_deref() == Some(m.id.as_str()))
            .map(|a| a.machine_name.trim().to_owned())
            .filter(|n| !n.is_empty() && n != m.host.trim())
    });
    from_agent.unwrap_or_else(|| {
        if !name.is_empty() {
            name.to_owned()
        } else {
            m.host.clone()
        }
    })
}

fn more_button(state: &AppState, host_id: String) -> View {
    let st_bg = state.clone();
    let st_ic = state.clone();
    let st_lbl = state.clone();
    let st_press = state.clone();
    press_fx(
        view()
            .role(AccessibilityRole::Button)
            .label(move || st_lbl.t("common.more"))
            .w(px(34.0))
            .h(px(32.0))
            .rounded_full()
            .border_1()
            .items_center()
            .justify_center()
            .style_with(move |s| {
                let p = st_bg.palette.get();
                s.bg(p.field_bg).border_color(p.glass_border)
            })
            .on_press(move || st_press.open_machine_actions(&host_id))
            .child(icon(IconName::More, 16.0, move || {
                st_ic.palette.get().fg_secondary
            })),
        state,
        0.92,
        0.82,
    )
}

fn machine_card(state: &AppState, m: &Machine, compact: bool) -> View {
    let id = m.id.clone();
    let title = display_host_title(state, m);
    let host_label = format!("{}@{}:{}", m.user, m.host, m.port);
    let online = m.online;
    let connecting = m.connecting;
    let saved = m.saved;
    let hc_outdated = m.hc_outdated;
    let hc_label = hc_version_label(state, &m.hc_version);
    let agent_label = agent_version_label(state, &m.agent_version);
    let active_agents = m.active_agents;
    let latency_ms = m.latency_ms;
    let online_error = m.last_error.clone();
    let last_error = m
        .last_error
        .clone()
        .unwrap_or_else(|| state.t("machines.offline").to_owned());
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
        header_right = Some(action_pill(
            state,
            state.t("machines.updateHc"),
            PillTone::Neutral,
            true,
            false,
            move || st_update.update_machine_hc(&update_id),
        ));
    }

    let status_label = if connecting {
        state.t("machines.connecting")
    } else if online {
        state.t("machines.online")
    } else {
        state.t("machines.offline")
    };
    let mut name_row = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            text(title.clone())
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(16.0))
                .number_of_lines(1)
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
                    s.bg(p.field_bg).border_color(p.glass_border)
                })
                .child(
                    text(state.t("machines.demoBadge"))
                        .text_size(px(10.0))
                        .text_color(move || st_demo_text.palette.get().fg_muted),
                ),
        );
    }
    name_row = name_row.child(
        view()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .flex_shrink_0()
            .child(
                view()
                    .w(px(7.0))
                    .h(px(7.0))
                    .rounded_full()
                    .bg(move || {
                        let p = st_dot.palette.get();
                        if connecting {
                            p.working
                        } else if online {
                            p.done
                        } else {
                            p.fg_dim
                        }
                    }),
            )
            .child(
                text(status_label)
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(11.5))
                    .text_color(move || {
                        let p = st_status.palette.get();
                        if connecting {
                            p.working
                        } else if online {
                            p.done
                        } else {
                            p.fg_dim
                        }
                    }),
            ),
    );

    let mut top_row = view()
        .flex_row()
        .items_start()
        .justify_between()
        .gap(px(10.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(2.0))
                .child(name_row)
                .child(
                    text(host_label)
                        .font_family(FONT_MONO)
                        .text_size(px(12.0))
                        .number_of_lines(1)
                        .text_color(move || st_addr.palette.get().fg_muted),
                ),
        );
    if let Some(btn) = header_right {
        top_row = top_row.child(btn);
    }
    children.push(top_row.into_element());

    // Version pills
    let pills = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .px(px(9.0))
                .h(px(24.0))
                .rounded_full()
                .border_1()
                .style_with(move |s| {
                    let p = st_hc_pill.palette.get();
                    if hc_outdated {
                        s.bg(with_alpha(p.blocked, 0.14))
                            .border_color(with_alpha(p.blocked, 0.36))
                    } else if online {
                        s.bg(with_alpha(p.done, 0.12))
                            .border_color(with_alpha(p.done, 0.30))
                    } else {
                        s.bg(p.field_bg).border_color(p.glass_border)
                    }
                })
                .child(
                    view()
                        .w(px(5.0))
                        .h(px(5.0))
                        .rounded_full()
                        .bg(move || {
                            let p = st_hc_dot.palette.get();
                            if hc_outdated {
                                p.blocked
                            } else if online {
                                p.done
                            } else {
                                p.fg_dim
                            }
                        }),
                )
                .child(
                    text(hc_label)
                        .font_family(FONT_MONO)
                        .text_size(px(11.0))
                        .text_color(move || {
                            let p = st_hc_text.palette.get();
                            if hc_outdated {
                                p.blocked
                            } else if online {
                                p.done
                            } else {
                                p.fg_dim
                            }
                        }),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .px(px(9.0))
                .h(px(24.0))
                .rounded_full()
                .border_1()
                .style_with(move |s| {
                    let p = st_agent_pill.palette.get();
                    if online {
                        s.bg(with_alpha(p.primary, 0.12))
                            .border_color(with_alpha(p.primary, 0.32))
                    } else {
                        s.bg(p.field_bg).border_color(p.glass_border)
                    }
                })
                .child(
                    view()
                        .w(px(5.0))
                        .h(px(5.0))
                        .rounded_full()
                        .bg(move || {
                            let p = st_agent_dot.palette.get();
                            if online { p.primary } else { p.fg_dim }
                        }),
                )
                .child(
                    text(agent_label)
                        .font_family(FONT_MONO)
                        .text_size(px(11.0))
                        .text_color(move || {
                            let p = st_agent_text.palette.get();
                            if online { p.primary } else { p.fg_dim }
                        }),
                ),
        );
    children.push(pills.into_element());

    // TOFU mismatch alert box
    if let Some((expected, actual)) = tofu_mismatch {
        let st_box = state.clone();
        let st_title = state.clone();
        let st_sub = state.clone();
        let st_fp = state.clone();
        let st_trust = state.clone();
        let trust_id = id.clone();
        children.push(
            view()
                .p(px(10.0))
                .gap(px(6.0))
                .rounded(px(radius::FIELD))
                .border_1()
                .style_with(move |s| {
                    let p = st_box.palette.get();
                    s.bg(with_alpha(p.blocked, 0.12))
                        .border_color(with_alpha(p.blocked, 0.42))
                })
                .child(
                    text(state.t("machines.tofuMismatchTitle"))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(12.5))
                        .text_color(move || st_title.palette.get().blocked),
                )
                .child(
                    text(state.t("machines.tofuMismatchSub"))
                        .text_size(px(11.5))
                        .text_color(move || st_sub.palette.get().fg_secondary),
                )
                .child(
                    text(format!("OLD: {expected}\nNEW: {actual}"))
                        .font_family(FONT_MONO)
                        .text_size(px(10.5))
                        .text_color(move || st_fp.palette.get().fg_muted),
                )
                .child(
                    view().flex_row().pt(px(2.0)).child(action_pill(
                        state,
                        state.t("machines.tofuTrustNew"),
                        PillTone::Amber,
                        true,
                        false,
                        move || st_trust.reset_machine_fingerprint(&trust_id),
                    )),
                )
                .into_element(),
        );
    }

    if online {
        let agents_text =
            state.tf("machines.agentsCount", &[("n", &active_agents.to_string())]);
        let meta_text = match latency_ms {
            Some(ms) => format!("{agents_text} · {ms}ms"),
            None => agents_text,
        };
        let st_term = state.clone();
        let st_term_toast = state.clone();
        let term_id = id.clone();
        let term_name = title.clone();
        let st_new = state.clone();
        let new_id = id.clone();
        let mut action_row = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(action_pill(
                state,
                state.t("machines.terminal"),
                PillTone::Neutral,
                true,
                false,
                move || {
                    let now_ms = crate::models::now_epoch_ms();
                    let all = st_term.agents.get_untracked();
                    let (active_sessions, _) =
                        crate::models::split_sessions_active_archived(all, now_ms);
                    let found = active_sessions.into_iter().find(|a| {
                        !a.stale
                            && (a.machine_id.as_deref() == Some(term_id.as_str())
                                || a.machine_name == term_name)
                    });
                    if let Some(a) = found {
                        st_term.open_agent(&a.id, PanelMode::Terminal);
                    } else {
                        st_term_toast.show_toast(st_term_toast.t_untracked("inbox.emptyAllTitle"));
                    }
                },
            ))
            .child(action_pill(
                state,
                state.t("machines.newSession"),
                PillTone::Primary,
                true,
                false,
                move || st_new.open_new_session(Some(&new_id)),
            ));
        if saved {
            action_row = action_row.child(more_button(state, id.clone()));
        }
        children.push(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .pt(px(2.0))
                .child(
                    text(meta_text)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .number_of_lines(1)
                        .text_color(move || st_meta.palette.get().fg_muted),
                )
                .child(action_row)
                .into_element(),
        );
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
    } else {
        let st_connect = state.clone();
        let connect_id = id.clone();
        let mut actions = view().flex_row().items_center().gap(px(6.0));
        if !has_mismatch {
            actions = actions.child(action_pill(
                state,
                if saved {
                    state.t("common.connect")
                } else {
                    state.t("common.reconnect")
                },
                if saved {
                    PillTone::Primary
                } else {
                    PillTone::Neutral
                },
                true,
                false,
                move || st_connect.reconnect_machine(&connect_id),
            ));
        }
        if saved {
            actions = actions.child(more_button(state, id.clone()));
        }
        children.push(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .pt(px(2.0))
                .child(
                    text(last_error)
                        .flex_1()
                        .min_w(px(if compact { 100.0 } else { 0.0 }))
                        .text_size(px(12.0))
                        .number_of_lines(2)
                        .text_color(move || st_err.palette.get().fg_dim),
                )
                .child(actions)
                .into_element(),
        );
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

fn key_banner(state: &AppState, expanded: bool) -> View {
    let st_key_title = state.clone();
    let st_key_title_t = state.clone();
    let st_key_sub = state.clone();
    let st_key = state.clone();
    let st_copy = state.clone();
    let st_copy_t = state.clone();
    let st_copy_bg = state.clone();
    let st_copy_fg = state.clone();
    if expanded {
        content_card(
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
                            text(move || st_key_title_t.t("machines.keyTitle"))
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
                .child(press_fx(
                    view()
                        .role(AccessibilityRole::Button)
                        .h(px(28.0))
                        .px(px(11.0))
                        .rounded_full()
                        .border_1()
                        .items_center()
                        .justify_center()
                        .style_with(move |s| {
                            let p = st_copy_bg.palette.get();
                            s.bg(p.field_bg).border_color(p.glass_border)
                        })
                        .on_press(move || st_copy.copy_pub_key())
                        .child(
                            text(move || st_copy_t.t("common.copy"))
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(12.0))
                                .text_color(move || st_copy_fg.palette.get().fg_secondary),
                        ),
                    state,
                    0.94,
                    0.85,
                )),
        )
        .px(px(14.0))
        .py(px(12.0))
    } else {
        content_card(
            state,
            CardRim::Default,
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    text(move || {
                        format!(
                            "{} · {}",
                            st_key_title_t.t("machines.keyCompact"),
                            short_pubkey(&st_key.device_pub_key.get())
                        )
                    })
                    .font_family(FONT_MONO)
                    .text_size(px(11.0))
                    .flex_1()
                    .min_w(px(0.0))
                    .number_of_lines(1)
                    .text_color(move || st_key_sub.palette.get().fg_muted),
                )
                .child(press_fx(
                    view()
                        .role(AccessibilityRole::Button)
                        .h(px(26.0))
                        .px(px(10.0))
                        .rounded_full()
                        .border_1()
                        .items_center()
                        .justify_center()
                        .style_with(move |s| {
                            let p = st_copy_bg.palette.get();
                            s.bg(p.field_bg).border_color(p.glass_border)
                        })
                        .on_press(move || st_copy.copy_pub_key())
                        .child(
                            text(move || st_copy_t.t("common.copy"))
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(11.5))
                                .text_color(move || st_copy_fg.palette.get().fg_secondary),
                        ),
                    state,
                    0.94,
                    0.85,
                )),
        )
        .px(px(12.0))
        .py(px(8.0))
    }
}

pub fn machines(state: &AppState, compact: bool) -> View {
    let st_cards = state.clone();
    let cards = dynamic(move || {
        let list = st_cards.machines.get();
        let is_empty = list.is_empty();
        let banner = key_banner(&st_cards, is_empty);
        if is_empty {
            let st_title = st_cards.clone();
            let st_desc = st_cards.clone();
            let st_btn = st_cards.clone();
            return view().gap(px(12.0)).child(banner).child(
                content_card(
                    &st_cards,
                    CardRim::Default,
                    view()
                        .gap(px(10.0))
                        .items_center()
                        .py(px(22.0))
                        .px(px(16.0))
                        .child(
                            text(st_cards.t("machines.emptyTitle"))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(15.0))
                                .text_color(move || st_title.palette.get().foreground),
                        )
                        .child(
                            text(st_cards.t("machines.emptySub"))
                                .text_size(px(12.5))
                                .text_center()
                                .text_color(move || st_desc.palette.get().fg_muted),
                        )
                        .child(action_pill_icon(
                            &st_cards,
                            st_cards.t("machines.addHost"),
                            IconName::Plus,
                            false,
                            PillTone::Primary,
                            true,
                            false,
                            move || st_btn.add_host_open.set(true),
                        )),
                ),
            );
        }
        let views: Vec<View> = list
            .iter()
            .map(|m| machine_card(&st_cards, m, compact))
            .collect();
        view().gap(px(12.0)).child(banner).children(views)
    });

    let body = scroll()
        .flex_1()
        .scrollbar(false)
        .child(
            view()
                .pt(move || px(if compact { 68.0 } else { safe_area().top.0 + 76.0 }))
                .pb(move || px(if compact { 16.0 } else { safe_area().bottom.0 + 92.0 }))
                .px(px(if compact { 10.0 } else { 14.0 }))
                .child(cards),
        );

    let st_title = state.clone();
    let st_title_t = state.clone();
    let st_sub = state.clone();
    let st_sub_text = state.clone();
    let st_add = state.clone();
    let st_add_lbl = state.clone();
    let st_add_t = state.clone();
    let st_refresh = state.clone();
    let st_ref_lbl = state.clone();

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
        .child(
            view()
                .gap(px(2.0))
                .child(
                    text(move || st_title_t.t("machines.title"))
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(if compact { 24.0 } else { 30.0 }))
                        .letter_spacing(px(-0.4))
                        .text_color(move || st_title.palette.get().foreground),
                )
                .child(
                    text(move || {
                        let c = st_sub.counts.get();
                        st_sub.tf(
                            "machines.summary",
                            &[
                                ("on", &c.online_machines.to_string()),
                                ("off", &c.offline_machines.to_string()),
                            ],
                        )
                    })
                    .text_size(px(12.0))
                    .text_color(move || st_sub_text.palette.get().fg_muted),
                ),
        )
        .child({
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
                    .h(px(44.0))
                    .px(px(4.0))
                    .child(press_fx(
                        view()
                            .role(AccessibilityRole::Button)
                            .label(move || st_ref_lbl.t("common.refresh"))
                            .w(px(40.0))
                            .h(px(38.0))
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
                            .label(move || st_add_lbl.t("machines.addHost"))
                            .flex_row()
                            .gap(px(4.0))
                            .h(px(38.0))
                            .px(px(13.0))
                            .rounded_full()
                            .items_center()
                            .justify_center()
                            .on_press(move || st_add.add_host_open.set(true))
                            .child(icon(IconName::Plus, 15.0, move || {
                                st_add.palette.get().primary
                            }))
                            .child(
                                text(move || st_add_t.t("common.add"))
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

fn action_row_item(
    state: &AppState,
    icon_name: IconName,
    label: impl Fn() -> &'static str + 'static,
    color_kind: PillTone,
    on_press: impl Fn() + 'static,
) -> View {
    let st_ic = state.clone();
    let st_fg = state.clone();
    let st_motion = state.clone();
    press_fx(
        view()
            .role(AccessibilityRole::Button)
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .px(px(14.0))
            .h(px(48.0))
            .on_press(move || on_press())
            .transition()
            .duration(move || scaled_ms(st_motion.motion_mode.get(), HOVER_MS))
            .ease_bezier(0.22, 1.0, 0.36, 1.0)
            .child(icon(icon_name, 17.0, move || {
                let p = st_ic.palette.get();
                match color_kind {
                    PillTone::Danger => p.error,
                    PillTone::Amber => p.blocked,
                    PillTone::Primary => p.primary,
                    _ => p.fg_secondary,
                }
            }))
            .child(
                text(label)
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(14.5))
                    .text_color(move || {
                        let p = st_fg.palette.get();
                        match color_kind {
                            PillTone::Danger => p.error,
                            PillTone::Amber => p.blocked,
                            PillTone::Primary => p.primary,
                            _ => p.foreground,
                        }
                    }),
            ),
        state,
        0.98,
        0.78,
    )
}

/// Secondary action sheet for a host (`···`), keeping destructive Disconnect /
/// Delete actions behind explicit two-step confirmation instead of inline thumb traps.
pub fn machine_action_sheet(state: &AppState, progress: AnimatedValue) -> View {
    let delete_armed = signal(false);
    let disconnect_armed = signal(false);
    {
        let st_open = state.clone();
        let seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
        effect(move || {
            let _open = st_open.machine_action_open.get();
            let _id = st_open.machine_action_id.get();
            let g = seq.get().wrapping_add(1);
            seq.set(g);
            let seq_ref = seq.clone();
            spawn(async move {
                if seq_ref.get() == g {
                    delete_armed.set(false);
                    disconnect_armed.set(false);
                }
            });
        });
    }

    let st_title = state.clone();
    let st_body = state.clone();
    let body = dynamic(move || {
        let st = &st_body;
        let host_id = st.machine_action_id.get();
        let host = st
            .machines
            .with(|list| list.iter().find(|m| m.id == host_id).cloned());
        let Some(m) = host else {
            return view().into_element();
        };
        let title = display_host_title(st, &m);
        let subtitle = format!("{}@{}:{}", m.user, m.host, m.port);
        let online = m.online;
        let id_edit = m.id.clone();
        let id_reconn = m.id.clone();
        let id_disc = m.id.clone();
        let id_del = m.id.clone();
        let st_h1 = st.clone();
        let st_h2 = st.clone();
        let st_sep1 = st.clone();
        let st_sep2 = st.clone();
        let st_edit = st.clone();
        let st_edit_go = st.clone();
        let st_reconn = st.clone();
        let st_reconn_go = st.clone();
        let st_disc = st.clone();
        let st_disc_go = st.clone();
        let st_del = st.clone();
        let st_del_go = st.clone();

        let mut rows = view()
            .child(action_row_item(
                st,
                IconName::Pencil,
                move || st_edit.t("common.edit"),
                PillTone::Neutral,
                move || {
                    st_edit_go.machine_action_open.set(false);
                    st_edit_go.open_rename_host(&id_edit);
                },
            ))
            .child(view().h(px(1.0)).mx(px(14.0)).bg(move || st_sep1.palette.get().separator))
            .child(action_row_item(
                st,
                IconName::Refresh,
                move || st_reconn.t(if online { "common.reconnect" } else { "common.connect" }),
                PillTone::Primary,
                move || {
                    st_reconn_go.machine_action_open.set(false);
                    st_reconn_go.reconnect_machine(&id_reconn);
                },
            ));

        if online {
            rows = rows
                .child(view().h(px(1.0)).mx(px(14.0)).bg(move || st_sep2.palette.get().separator))
                .child(action_row_item(
                    st,
                    IconName::Close,
                    move || {
                        st_disc.t(if disconnect_armed.get() {
                            "common.confirmDisconnect"
                        } else {
                            "common.disconnect"
                        })
                    },
                    PillTone::Amber,
                    move || {
                        if disconnect_armed.get_untracked() {
                            disconnect_armed.set(false);
                            st_disc_go.machine_action_open.set(false);
                            st_disc_go.disconnect_machine(&id_disc);
                        } else {
                            delete_armed.set(false);
                            disconnect_armed.set(true);
                        }
                    },
                ));
        }

        let st_sep3 = st.clone();
        rows = rows
            .child(view().h(px(1.0)).mx(px(14.0)).bg(move || st_sep3.palette.get().separator))
            .child(action_row_item(
                st,
                IconName::Trash,
                move || {
                    st_del.t(if delete_armed.get() {
                        "common.confirmDelete"
                    } else {
                        "common.delete"
                    })
                },
                PillTone::Danger,
                move || {
                    if delete_armed.get_untracked() {
                        delete_armed.set(false);
                        st_del_go.machine_action_open.set(false);
                        st_del_go.delete_host(&id_del);
                    } else {
                        disconnect_armed.set(false);
                        delete_armed.set(true);
                    }
                },
            ));

        view()
            .gap(px(12.0))
            .child(
                view()
                    .px(px(4.0))
                    .gap(px(2.0))
                    .child(
                        text(title.clone())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.0))
                            .text_color(move || st_h1.palette.get().foreground),
                    )
                    .child(
                        text(subtitle)
                            .font_family(FONT_MONO)
                            .text_size(px(11.5))
                            .text_color(move || st_h2.palette.get().fg_muted),
                    ),
            )
            .child(content_card(st, CardRim::Default, rows))
            .into_element()
    });

    bottom_sheet_sized_dyn(
        state,
        state.machine_action_open,
        progress,
        move || st_title.t("machines.actionsTitle"),
        0.44,
        body,
    )
}
