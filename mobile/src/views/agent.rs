//! Agent focus panel: floating Liquid Glass top bar (back ‹, session pill with
//! ≡ drawer trigger, [对话|终端] sliding lens, animated Aa font pill), cross-
//! sliding Chat/Terminal panes and the bottom dock with floating ApprovalBar /
//! KeyStrip above a non-jumping ComposeBar.

use nsh_core::element::{ResponderEvent, TouchClaim};
use nsh_core::prelude::*;
use nsh_core::PanActivation;

use crate::anim::Anim;
use crate::models::{
    AgentCliKind, AgentStatus, MobileTab, PanelMode, SessionDisplayState, format_tokens_compact,
    project_tabs_for_session, short_tab_label, single_line_status_text,
};
use crate::state::AppState;
use crate::theme::{
    FONT_MONO, HOVER_MS, allow_box_shadows, motion_enabled, radius, rgba_u8, scaled_ms,
    spring_for, with_alpha,
};
use crate::ui::compose::{approval_bar, compose_bar, key_strip};
use crate::ui::detail_drawer::DETAIL_OPEN_DISTANCE;
use crate::ui::drawer::DRAWER_OPEN_DISTANCE;
use crate::ui::icons::{IconName, icon};
use crate::ui::status_indicator::{display_indicator, working_dots};
use crate::ui::{
    GlassFill, GlassOpts, PillTone, action_pill, box_shadow, glass_button, glass_surface,
    overlay_open, press_fx, project_badge,
};
use crate::views::chat::chat_view;
use crate::views::terminal::terminal_view;

/// Horizontal 1-tap quick switcher for tabs in the active project (no duplicate
/// project badge — the top bar already displays it). Long-pressing a chip opens
/// Rename / Detach / Kill; tapping `+` starts a new tab in the same project.
fn quick_tab_strip(state: &AppState, anim: Anim, tablet: bool) -> View {
    let st_tabs = state.clone();
    let st_plus_bg = state.clone();
    let st_plus_ico = state.clone();
    let st_plus_press = state.clone();
    let st_plus_motion = state.clone();

    let project_tabs = computed(move || {
        if !tablet && st_tabs.active_tab.get() != MobileTab::Agent {
            return (String::new(), Vec::new());
        }
        let active_id = st_tabs.active_agent_id.get();
        st_tabs.agents.with(|all| {
            let active = all
                .iter()
                .find(|a| a.id == active_id)
                .or_else(|| all.first());
            match active {
                Some(a) => (a.id.clone(), project_tabs_for_session(all, a)),
                None => (String::new(), Vec::new()),
            }
        })
    });

    let st_row = state.clone();
    let chips = dynamic(move || {
        let (active_id, tabs) = project_tabs.get();
        let mut items: Vec<AnyElement> = Vec::with_capacity(tabs.len() + 1);
        for tab in tabs {
            let id = tab.id.clone();
            let id_press = id.clone();
            let id_long = id.clone();
            let selected = id == active_id;
            let label = short_tab_label(&tab);
            let display = st_row.machines.with(|machines| {
                let machine = crate::session_status::machine_for_agent(machines, &tab);
                crate::session_status::resolve_summary(&tab, machine)
            });
            let st_press = st_row.clone();
            let st_long = st_row.clone();
            let st_style = st_row.clone();
            let st_text = st_row.clone();
            let st_motion = st_row.clone();
            let st_gate = st_row.clone();

            let chip = view()
                .role(AccessibilityRole::Button)
                .label(format!("切换 Tab {label}"))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .h(px(28.0))
                .px(px(10.0))
                .max_w(px(140.0))
                .rounded_full()
                .border_1()
                .flex_shrink_0()
                .on_press(move || st_press.switch_project_tab(&id_press))
                .on_long_press(move || st_long.open_tab_actions(&id_long))
                .style_with(move |s| {
                    let p = st_style.palette.get();
                    if selected {
                        s.bg(with_alpha(p.primary, if p.dark { 0.24 } else { 0.14 }))
                            .border_color(with_alpha(p.primary, 0.50))
                    } else {
                        let bg = if p.dark {
                            rgba_u8(20, 26, 36, 0.84)
                        } else {
                            rgba_u8(255, 255, 255, 0.84)
                        };
                        s.bg(bg).border_color(p.glass_border)
                    }
                })
                .transition()
                .duration(move || scaled_ms(st_motion.motion_mode.get(), HOVER_MS))
                .ease_bezier(0.22, 1.0, 0.36, 1.0)
                .active(|s| s.scale(0.94))
                .child(display_indicator(&st_row, display, 7.0, move || {
                    tablet || st_gate.active_tab.get() == MobileTab::Agent
                }))
                .child(
                    text(label)
                        .font_weight(if selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_size(px(11.5))
                        .number_of_lines(1)
                        .min_w(px(0.0))
                        .text_color(move || {
                            let p = st_text.palette.get();
                            if selected { p.primary } else { p.fg_secondary }
                        }),
                );
            items.push(chip.into_element());
        }

        let st_pb = st_plus_bg.clone();
        let st_pi = st_plus_ico.clone();
        let st_pp = st_plus_press.clone();
        let st_pm = st_plus_motion.clone();
        let add_btn = press_fx(
            view()
                .role(AccessibilityRole::Button)
                .label("在当前项目新建 Tab")
                .w(px(28.0))
                .h(px(28.0))
                .rounded_full()
                .border_1()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .on_press(move || st_pp.open_new_session_for_active_project())
                .style_with(move |s| {
                    let p = st_pb.palette.get();
                    let bg = if p.dark {
                        rgba_u8(20, 26, 36, 0.84)
                    } else {
                        rgba_u8(255, 255, 255, 0.84)
                    };
                    s.bg(bg).border_color(p.glass_border)
                })
                .child(icon(IconName::Plus, 14.0, move || {
                    st_pi.palette.get().fg_secondary
                })),
            &st_pm,
            0.90,
            0.80,
        );
        items.push(add_btn.into_element());

        view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .children(items)
    });

    view()
        .absolute()
        .left_0()
        .right_0()
        .top(px(if tablet { 54.0 } else { 52.0 }))
        .h(px(30.0))
        .z_index(19)
        .pl(px(if tablet { 12.0 } else { 14.0 }))
        .pr(px(if tablet { 12.0 } else { 14.0 }))
        .pointer_events(PointerEvents::BoxNone)
        .bind_opacity(&anim.agent_visible)
        .bind_translate_y(&anim.agent_visible.interpolate(&[0.0, 1.0], &[-10.0, 0.0]))
        .child(
            scroll()
                .horizontal()
                .scrollbar(false)
                .keyboard_taps(KeyboardTaps::Handled)
                .child(chips),
        )
}

/// Compact single-line status capsule docked directly above `ComposeBar`.
/// Only renders in Chat mode while `SessionDisplayState::show_strip()` is true.
fn docked_status_pill(state: &AppState, tablet: bool) -> View {
    let st_display = state.clone();
    let display_state = computed(move || crate::session_status::active_session_display(&st_display));
    let progress = animated_value(0.0);
    let mounted = signal(false);
    let snapshot: Signal<Option<SessionDisplayState>> = signal(None);

    {
        let st = state.clone();
        let sp = progress.clone();
        let sm = mounted;
        let ss = snapshot;
        let seq_gen = std::rc::Rc::new(std::cell::Cell::new(0u64));
        effect(move || {
            let current = display_state.get();
            let visible = st.panel_mode.get() == PanelMode::Chat
                && current
                    .as_ref()
                    .is_some_and(SessionDisplayState::show_strip);
            let mode = st.motion_mode.get_untracked();
            let anim = motion_enabled(mode);
            let g = seq_gen.get().wrapping_add(1);
            seq_gen.set(g);
            let gen_ref = seq_gen.clone();
            let sp_run = sp.clone();
            spawn(async move {
                if gen_ref.get() != g {
                    return;
                }
                if visible {
                    if let Some(display) = current {
                        let was_mounted = sm.get_untracked();
                        ss.set(Some(display));
                        sm.set(true);
                        if !was_mounted {
                            if anim {
                                sp_run.set(0.0);
                                sp_run.spring(1.0, spring_for(mode, "snappy"));
                            } else {
                                sp_run.set(1.0);
                            }
                        } else if !anim {
                            sp_run.set(1.0);
                        }
                    }
                } else if anim {
                    sp_run.spring(0.0, spring_for(mode, "snappy"));
                    timer(std::time::Duration::from_millis(160)).await;
                    if gen_ref.get() == g
                        && (st.panel_mode.get_untracked() != PanelMode::Chat
                            || display_state
                                .get_untracked()
                                .as_ref()
                                .is_none_or(|d| !d.show_strip()))
                    {
                        sm.set(false);
                        ss.set(None);
                    }
                } else {
                    sp_run.set(0.0);
                    sm.set(false);
                    ss.set(None);
                }
            });
        });
    }

    let st_slot = state.clone();
    let progress_view = progress.clone();
    let slot = dynamic(move || {
        if !mounted.get() {
            return None;
        }
        let display = snapshot.get()?;
        let st_bg = st_slot.clone();
        let st_fg = st_slot.clone();
        let st_sum = st_slot.clone();
        let st_gate = st_slot.clone();
        let is_working = matches!(display, SessionDisplayState::Working);
        let is_warn = matches!(
            display,
            SessionDisplayState::OfflineCached { .. }
                | SessionDisplayState::TranscriptError { .. }
                | SessionDisplayState::Reconnecting { .. }
        );
        let display_for_txt = display.clone();
        let marker = display_indicator(&st_slot, display.clone(), 7.0, move || {
            st_gate.panel_mode.get() == PanelMode::Chat
                && (tablet || st_gate.active_tab.get() == MobileTab::Agent)
        });

        let mut row = view()
            .flex_row()
            .items_center()
            .gap(px(7.0))
            .h(px(30.0))
            .px(px(10.0))
            .rounded_full()
            .border_1()
            .style_with(move |s| {
                let p = st_bg.palette.get();
                let accent = if is_warn { p.blocked } else { p.working };
                s.bg(p.solid_card)
                    .border_color(with_alpha(accent, if p.dark { 0.36 } else { 0.28 }))
            })
            .child(marker)
            .child(
                text(move || {
                    let summary = st_sum
                        .active_agent
                        .with(|opt| opt.as_ref().map(|a| a.summary.clone()));
                    single_line_status_text(&display_for_txt, summary.as_deref())
                })
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .line_height(px(15.0))
                .number_of_lines(1)
                .text_color(move || st_fg.palette.get().foreground),
            );

        if is_working {
            let st_dots = st_slot.clone();
            let st_dg = st_slot.clone();
            row = row.child(working_dots(&st_dots, 2.5, move || {
                st_dg.panel_mode.get() == PanelMode::Chat
                    && (tablet || st_dg.active_tab.get() == MobileTab::Agent)
            }));
        } else if let SessionDisplayState::OfflineCached { machine_id, .. } = display {
            let st_act = st_slot.clone();
            row = row.child(action_pill(
                &st_slot,
                "重连",
                PillTone::Primary,
                true,
                true,
                move || st_act.reconnect_machine(&machine_id),
            ));
        } else if matches!(
            display,
            SessionDisplayState::WaitingTranscript | SessionDisplayState::TranscriptError { .. }
        ) {
            let st_act = st_slot.clone();
            row = row.child(action_pill(
                &st_slot,
                "切到终端",
                PillTone::Primary,
                true,
                false,
                move || st_act.set_panel_mode(PanelMode::Terminal),
            ));
        }

        Some(
            view()
                .w(relative(1.0))
                .bind_opacity(&progress_view)
                .bind_translate_y(&progress_view.interpolate(&[0.0, 1.0], &[6.0, 0.0]))
                .child(row),
        )
    });

    view().w(relative(1.0)).child(slot)
}

pub fn agent_panel(state: &AppState, anim: Anim, tablet: bool) -> View {
    // Trigger one background transcript/terminal fetch whenever a live session
    // enters the AgentPanel (the state action also starts the adaptive poll loop).
    {
        let st = state.clone();
        let last_key = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
        effect(move || {
            if st.active_tab.get() != crate::models::MobileTab::Agent {
                *last_key.borrow_mut() = String::new();
                return;
            }
            let id = st.active_agent_id.get();
            if id.is_empty() || *last_key.borrow() == id {
                return;
            }
            let is_live = st
                .agents
                .get_untracked()
                .iter()
                .any(|agent| agent.id == id && agent.is_live);
            *last_key.borrow_mut() = id.clone();
            if is_live {
                st.hydrate_cached_session(&id);
            }
            if is_live && st.runtime_available {
                st.refresh_live_agent(&id, true);
            }
        });
    }

    // --- Top floating bar ---
    let st_back = state.clone();
    let st_back_text = state.clone();
    let st_pill_press = state.clone();
    let st_drawer_glyph = state.clone();
    let st_detail = state.clone();
    let st_ctx_press = state.clone();
    let st_ctx_zone = state.clone();
    let st_ctx_sep = state.clone();
    let st_arrow = state.clone();

    let drawer_glyph = icon(IconName::Sidebar, 15.0, move || {
        st_drawer_glyph.palette.get().fg_muted
    });

    // Context badge is shown ONLY in Chat mode for recognized live Agent CLIs;
    // in Terminal mode it hides completely (neither percentage nor icon shows).
    let show_context_badge = computed(move || {
        if st_ctx_zone.panel_mode.get() != PanelMode::Chat {
            return None;
        }
        let agent = st_ctx_zone.active_agent.get()?;
        if !agent.is_live {
            return None;
        }
        AgentCliKind::from_hint(agent.app_hint.as_deref())?;
        Some(agent.context_usage)
    });

    let agent_details = dynamic(move || {
        let st = st_detail.clone();
        let has_ctx = show_context_badge.get().is_some();
        if let Some(agent) = st.active_agent.get() {
            let badge_color = crate::ui::badge_color_from_hex(&agent.badge_color);
            let badge = agent.project_badge.clone();
            let title = agent.title.clone();
            let display = {
                let machines = st.machines.get();
                let machine = crate::session_status::machine_for_agent(&machines, &agent);
                crate::session_status::resolve(&agent, machine)
            };
            let badge_label = match &display {
                SessionDisplayState::OfflineCached { .. } => Some("离线缓存"),
                SessionDisplayState::Reconnecting { .. } => Some("重连中"),
                _ => None,
            };
            let mut row = view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .flex_1()
                .min_w(px(0.0))
                .child(display_indicator(&st, display, 10.0, {
                    let st_act = st.clone();
                    move || {
                        tablet || st_act.active_tab.get() == crate::models::MobileTab::Agent
                    }
                }))
                .child(project_badge(&badge, badge_color))
                .child(
                    text(title)
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.5))
                        .number_of_lines(1)
                        .text_color(move || st_arrow.palette.get().foreground),
                );
            if let Some(label) = badge_label {
                row = row.child(
                    text(label)
                        .font_family(FONT_MONO)
                        .text_size(px(10.0))
                        .text_color(move || st_arrow.palette.get().fg_dim),
                );
            }
            if !has_ctx {
                row = row.child(icon(IconName::ChevronDown, 13.0, move || {
                    st_arrow.palette.get().fg_dim
                }));
            }
            row.into_element()
        } else {
            view().into_element()
        }
    });

    let st_badge_paint = state.clone();
    let st_badge_text = state.clone();
    let st_badge_ico = state.clone();
    let st_badge_motion = state.clone();
    let context_badge_zone = dynamic(move || {
        let usage = show_context_badge.get()?;
        let pct = usage.as_ref().and_then(yard_core::ContextUsage::percent);
        let label = match (pct, usage.as_ref()) {
            (Some(p), _) => Some(format!("{p}%")),
            (None, Some(u)) if u.used_tokens > 0 => Some(format_tokens_compact(u.used_tokens)),
            _ => None,
        };
        let st_press = st_ctx_press.clone();
        let st_sep = st_ctx_sep.clone();
        let st_bg = st_badge_paint.clone();
        let st_fg = st_badge_text.clone();
        let st_ico = st_badge_ico.clone();
        let animate = motion_enabled(st_badge_motion.motion_mode.get());
        let pulse = pct.is_some_and(|v| v >= 85) && animate;

        let badge_content: AnyElement = match label {
            Some(txt) => {
                let mut pill = view()
                    .px(px(6.0))
                    .h(px(22.0))
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .style_with(move |s| {
                        let p = st_bg.palette.get();
                        match pct {
                            Some(v) if v >= 80 => s
                                .bg(with_alpha(p.error, 0.16))
                                .border_1()
                                .border_color(with_alpha(p.error, 0.40)),
                            Some(v) if v >= 60 => s
                                .bg(with_alpha(p.blocked, 0.16))
                                .border_1()
                                .border_color(with_alpha(p.blocked, 0.38)),
                            _ => s.bg(transparent_black()).border(px(0.0)),
                        }
                    })
                    .child(
                        text(txt)
                            .font_family(FONT_MONO)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(11.0))
                            .text_color(move || {
                                let p = st_fg.palette.get();
                                match pct {
                                    Some(v) if v >= 80 => p.error,
                                    Some(v) if v >= 60 => p.blocked,
                                    _ => p.fg_secondary,
                                }
                            }),
                    );
                if pulse {
                    pill = pill.animate_pulse();
                }
                pill.into_element()
            }
            None => icon(IconName::Gauge, 14.5, move || {
                st_ico.palette.get().fg_secondary
            })
            .into_element(),
        };

        Some(
            view()
                .flex_row()
                .items_center()
                .h(px(38.0))
                .flex_shrink_0()
                .child(
                    view()
                        .w(px(1.0))
                        .h(px(16.0))
                        .bg(move || st_sep.palette.get().glass_border),
                )
                .child(press_fx(
                    view()
                        .role(AccessibilityRole::Button)
                        .label("上下文与压缩")
                        .h(px(38.0))
                        .min_w(px(40.0))
                        .pl(px(7.0))
                        .pr(px(10.0))
                        .items_center()
                        .justify_center()
                        .on_press(move || st_press.open_context_sheet())
                        .child(badge_content),
                    &st_badge_motion,
                    0.92,
                    0.78,
                ))
                .into_element(),
        )
    });

    let drawer_zone = press_fx(
        view()
            .role(AccessibilityRole::Button)
            .label("打开会话抽屉")
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .pl(px(12.0))
            .pr(move || {
                if show_context_badge.get().is_some() {
                    px(8.0)
                } else {
                    px(12.0)
                }
            })
            .h(px(38.0))
            .flex_1()
            .min_w(px(0.0))
            .on_press(move || st_pill_press.drawer_open.set(true))
            .child(drawer_glyph)
            .child(agent_details),
        state,
        0.97,
        0.86,
    );

    let session_pill = glass_surface(
        state,
        GlassOpts::new(radius::FULL).strong().interactive(),
        view()
            .flex_row()
            .items_center()
            .h(px(38.0))
            .flex_1()
            .min_w(px(0.0))
            .child(drawer_zone)
            .child(context_badge_zone),
    )
    .flex_1()
    .min_w(px(0.0))
    .flex_row()
    .items_center();

    // [对话 | 终端] segmented lens (recessed glass track + elevated centered thumb)
    let st_lens = state.clone();
    let lens_thumb = view()
        .absolute()
        .left_0()
        .top_0()
        .w(px(44.0))
        .h(px(32.0))
        .rounded_full()
        .pointer_events(PointerEvents::None)
        .bind_translate_x(&anim.panel_mode.interpolate(&[0.0, 1.0], &[0.0, 44.0]))
        .style_with(move |s| {
            let p = st_lens.palette.get();
            let glass = st_lens.glass_on.get();
            let bg = if p.dark {
                rgba_u8(255, 255, 255, 0.20)
            } else if glass {
                rgba_u8(255, 255, 255, 0.94)
            } else {
                p.solid_card
            };
            let border = if p.dark {
                rgba_u8(255, 255, 255, 0.16)
            } else {
                rgba_u8(15, 23, 42, 0.08)
            };
            let shadow = if allow_box_shadows() {
                vec![box_shadow(
                    0.0,
                    1.0,
                    4.0,
                    0.0,
                    rgba_u8(0, 0, 0, if p.dark { 0.28 } else { 0.12 }),
                    false,
                )]
            } else {
                Vec::new()
            };
            s.bg(bg).border_1().border_color(border).shadow(shadow)
        });

    let st_chat_press = state.clone();
    let st_chat_text = state.clone();
    let st_term_press = state.clone();
    let st_term_text = state.clone();

    let chat_btn = press_fx(
        view()
            .role(AccessibilityRole::Button)
            .label("对话")
            .items_center()
            .justify_center()
            .w(px(44.0))
            .h(px(32.0))
            .rounded_full()
            .on_press(move || st_chat_press.set_panel_mode(PanelMode::Chat))
            .child(
                text("对话")
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(12.0))
                    .line_height(px(16.0))
                    .text_color(move || {
                        let p = st_chat_text.palette.get();
                        if st_chat_text.panel_mode.get() == PanelMode::Chat {
                            p.primary
                        } else {
                            p.fg_muted
                        }
                    }),
            ),
        state,
        0.95,
        1.0,
    );
    let term_btn = press_fx(
        view()
            .role(AccessibilityRole::Button)
            .label("终端")
            .items_center()
            .justify_center()
            .w(px(44.0))
            .h(px(32.0))
            .rounded_full()
            .on_press(move || st_term_press.set_panel_mode(PanelMode::Terminal))
            .child(
                text("终端")
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(12.0))
                    .line_height(px(16.0))
                    .text_color(move || {
                        let p = st_term_text.palette.get();
                        if st_term_text.panel_mode.get() == PanelMode::Terminal {
                            p.primary
                        } else {
                            p.fg_muted
                        }
                    }),
            ),
        state,
        0.95,
        1.0,
    );

    let segmented = glass_surface(
        state,
        GlassOpts::new(radius::FULL)
            .strong()
            .interactive()
            .fill(GlassFill::Trough),
        view()
            .relative()
            .w(px(88.0))
            .h(px(32.0))
            .flex_row()
            .items_center()
            .child(lens_thumb)
            .child(chat_btn)
            .child(term_btn),
    )
    .w(px(94.0))
    .h(px(38.0))
    .p(px(3.0))
    .items_center()
    .justify_center()
    .flex_shrink_0();

    // Animated Aa font-size pill (width animates via animate_layout).
    let st_aa_width = state.clone();
    let st_aa_press = state.clone();
    let st_aa_text = state.clone();
    let aa_pill = view()
        .h(px(34.0))
        .overflow_hidden()
        .bind_opacity(&anim.aa)
        .bind_scale(&anim.aa.interpolate(&[0.0, 1.0], &[0.55, 1.0]))
        .w(move || {
            if st_aa_width.panel_mode.get() == PanelMode::Terminal {
                px(34.0)
            } else {
                px(0.0)
            }
        })
        .ml(move || {
            if st_aa_width.panel_mode.get() == PanelMode::Terminal {
                px(0.0)
            } else {
                px(-8.0)
            }
        })
        .pointer_events(move || {
            if st_aa_width.panel_mode.get() == PanelMode::Terminal {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .child(glass_button(
            state,
            "切换字号",
            34.0,
            move || {
                st_aa_press
                    .term_font_size
                    .update(|s| *s = if *s >= 14.0 { 11.0 } else { *s + 1.0 });
            },
            text("Aa")
                .font_family(FONT_MONO)
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(11.0))
                .text_color(move || st_aa_text.palette.get().fg_secondary),
        ));

    let mut top_row_children: Vec<AnyElement> = Vec::new();
    if !tablet {
        top_row_children.push(
            glass_button(
                state,
                "返回",
                38.0,
                move || st_back.exit_agent(),
                icon(IconName::ChevronLeft, 20.0, move || {
                    st_back_text.palette.get().foreground
                }),
            )
            .into_element(),
        );
    }
    top_row_children.push(session_pill.into_element());
    top_row_children.push(segmented.into_element());
    top_row_children.push(aa_pill.into_element());

    let top_bar = view()
        .absolute()
        .left_0()
        .right_0()
        .top_0()
        .z_index(20)
        .pt(px(if tablet { 10.0 } else { 8.0 }))
        .pl(px(if tablet { 12.0 } else { 14.0 }))
        .pr(px(if tablet { 12.0 } else { 14.0 }))
        .pointer_events(PointerEvents::BoxNone)
        .bind_opacity(&anim.agent_visible)
        .bind_translate_y(&anim.agent_visible.interpolate(&[0.0, 1.0], &[-16.0, 0.0]))
        .child(
            view()
                .flex_row()
                .items_center()
                .h(px(38.0))
                .gap(px(8.0))
                .children(top_row_children),
        );

    // --- Chat / Terminal panes ---
    let st_chat_pe = state.clone();
    let chat_pane = view()
        .absolute()
        .inset_0()
        .mb_keyboard()
        .bind_opacity(&anim.panel_mode.interpolate(&[0.0, 1.0], &[1.0, 0.0]))
        .bind_translate_x(&anim.panel_mode.interpolate(&[0.0, 1.0], &[0.0, -28.0]))
        .bind_scale(&anim.panel_mode.interpolate(&[0.0, 1.0], &[1.0, 0.985]))
        .pointer_events(move || {
            if st_chat_pe.panel_mode.get() == PanelMode::Chat {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .child(chat_view(state));

    // Terminal mode has no persistent ComposeBar: the card ends just above
    // the terminal KeyStrip (which itself sits above the software keyboard).
    let key_wrap_h = signal(46.0_f32);
    let st_term_pb_key = key_wrap_h;

    let st_term_pe = state.clone();
    // The terminal island fills the whole panel (floating top bar sits over
    // its background). Its content stops above the key strip + IME inset.
    let terminal_pane = view()
        .absolute()
        .inset_0()
        .pb(move || px(st_term_pb_key.get() + 10.0 + keyboard_height().0))
        .bind_opacity(&anim.panel_mode.interpolate(&[0.0, 1.0], &[0.0, 1.0]))
        .bind_translate_x(&anim.panel_mode.interpolate(&[0.0, 1.0], &[28.0, 0.0]))
        .bind_scale(&anim.panel_mode.interpolate(&[0.0, 1.0], &[0.985, 1.0]))
        .pointer_events(move || {
            if st_term_pe.panel_mode.get() == PanelMode::Terminal {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .child(terminal_view(state, tablet));

    // --- Bottom floating dock ---
    let st_key_pe = state.clone();
    let st_key_measure = key_wrap_h;
    let key_wrap = view()
        .absolute()
        .left_0()
        .right_0()
        .bottom(relative(1.0))
        .pb(px(8.0))
        .pointer_events(move || {
            if st_key_pe.panel_mode.get() == PanelMode::Terminal {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .bind_opacity(&anim.panel_mode.interpolate(&[0.0, 1.0], &[0.0, 1.0]))
        .bind_translate_y(&anim.panel_mode.interpolate(&[0.0, 1.0], &[14.0, 0.0]))
        .bind_scale(&anim.panel_mode.interpolate(&[0.0, 1.0], &[0.96, 1.0]))
        .on_layout(move |frame: &Bounds<Points>| {
            let h = frame.size.height.0;
            if (st_key_measure.get_untracked() - h).abs() > 0.01 {
                st_key_measure.set(h);
            }
        })
        .child(key_strip(state));

    let st_compose_mode = state.clone();
    let st_dock_measure = state.agent_dock_h;
    let chat_dock = dynamic(move || {
        if st_compose_mode.panel_mode.get() != PanelMode::Chat {
            return None;
        }
        let st_m = st_dock_measure;
        let st_approval_content = st_compose_mode.clone();
        let approval_wrap = dynamic(move || {
            let st = st_approval_content.clone();
            let prompt = st
                .active_agent
                .get()
                .filter(|a| a.status == AgentStatus::Blocked)
                .and_then(|a| a.blocked_prompt)?;
            Some(
                view()
                    .w(relative(1.0))
                    .bind_opacity(&anim.approval)
                    .bind_translate_y(&anim.approval.interpolate(&[0.0, 1.0], &[10.0, 0.0]))
                    .bind_scale(&anim.approval.interpolate(&[0.0, 1.0], &[0.97, 1.0]))
                    .child(approval_bar(&st, &prompt)),
            )
        });
        let status_pill_wrap = docked_status_pill(&st_compose_mode, tablet);
        Some(
            view()
                .flex_col()
                .gap(px(6.0))
                .pointer_events(PointerEvents::BoxNone)
                .on_layout(move |frame: &Bounds<Points>| {
                    let h = frame.size.height.0;
                    if h > 10.0 && (st_m.get_untracked() - h).abs() > 0.5 {
                        st_m.set(h);
                    }
                })
                .child(approval_wrap)
                .child(status_pill_wrap)
                .child(compose_bar(&st_compose_mode)),
        )
    });
    let bottom_dock = view()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .mb_keyboard()
        .px(px(14.0))
        .pb(px(10.0))
        .z_index(20)
        .pointer_events(PointerEvents::BoxNone)
        .bind_opacity(&anim.agent_visible)
        .bind_translate_y(&anim.agent_visible.interpolate(&[0.0, 1.0], &[26.0, 0.0]))
        .child(
            view()
                .relative()
                .pointer_events(PointerEvents::BoxNone)
                .child(key_wrap)
                .child(chat_dock),
        );

    let st_swipe_move = state.clone();
    let st_swipe_rel = state.clone();
    let st_swipe_term = state.clone();
    let anim_move = anim;
    let anim_rel = anim;
    let anim_term = anim;
    view()
        .flex_1()
        .relative()
        .overflow_hidden()
        .claim_touches(TouchClaim::on_pan(PanActivation::horizontal(
            px(10.0),
            px(12.0),
        )))
        .on_responder_move(move |e: &ResponderEvent| {
            if overlay_open(&st_swipe_move) {
                return;
            }
            let dx = e.gesture.delta.x.0;
            if dx > 0.0 {
                // Left session drawer opens 1:1 with the finger.
                let p = (dx / DRAWER_OPEN_DISTANCE).clamp(0.0, 1.0);
                anim_move.drawer.set(p);
                anim_move.detail_drawer.set(0.0);
            } else if dx < 0.0 && st_swipe_move.detail_drawer_item.get_untracked().is_some() {
                // Right detail drawer opens 1:1 when a tool detail is available.
                let p = (-dx / DETAIL_OPEN_DISTANCE).clamp(0.0, 1.0);
                anim_move.detail_drawer.set(p);
                anim_move.drawer.set(0.0);
            }
        })
        .on_responder_release(move |e: &ResponderEvent| {
            if overlay_open(&st_swipe_rel) {
                return;
            }
            let dx = e.gesture.delta.x.0;
            let vx = e.gesture.vx;
            let mode = st_swipe_rel.motion_mode.get_untracked();
            let cancel = |anim: Anim, mode: crate::models::MotionMode| {
                if motion_enabled(mode) {
                    let _ = anim.drawer.spring(0.0, crate::theme::spring_for(mode, "liquid"));
                    let _ = anim
                        .detail_drawer
                        .spring(0.0, crate::theme::spring_for(mode, "liquid"));
                } else {
                    anim.drawer.set(0.0);
                    anim.detail_drawer.set(0.0);
                }
            };
            if dx > 72.0 || (dx > 0.0 && vx > 380.0) {
                st_swipe_rel.drawer_open.set(true);
            } else if dx < -72.0 || (dx < 0.0 && vx < -380.0) {
                if st_swipe_rel.detail_drawer_item.get_untracked().is_some() {
                    st_swipe_rel.detail_drawer_open.set(true);
                } else {
                    cancel(anim_rel, mode);
                }
            } else {
                cancel(anim_rel, mode);
            }
        })
        .on_responder_terminate(move |_: &ResponderEvent| {
            let mode = st_swipe_term.motion_mode.get_untracked();
            if motion_enabled(mode) {
                let _ = anim_term.drawer.spring(0.0, crate::theme::spring_for(mode, "liquid"));
                let _ = anim_term
                    .detail_drawer
                    .spring(0.0, crate::theme::spring_for(mode, "liquid"));
            } else {
                anim_term.drawer.set(0.0);
                anim_term.detail_drawer.set(0.0);
            }
        })
        .child(chat_pane)
        .child(terminal_pane)
        .child(top_bar)
        .child(quick_tab_strip(state, anim, tablet))
        .child(bottom_dock)
}
