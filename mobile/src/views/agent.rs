//! Agent focus panel: full-bleed Chat/Terminal content layers underneath
//! floating Liquid Glass overlays (top bar, quick tab strip, and a unified
//! mode-isolated bottom dock hosting ApprovalBar + status capsule + ComposeBar
//! in Chat, or slash suggestions + status capsule + KeyStrip in Terminal).

use nsh_core::prelude::*;
use nsh_core::{PanActivation, PanDirection};

use crate::anim::{Anim, drawer_should_settle_open, settle_drawer};
use crate::models::{
    AgentCliKind, AgentStatus, MobileTab, PanelMode, SessionDisplayState, format_tokens_compact,
    project_tabs_for_session, short_tab_label, single_line_session_status_text,
};
use crate::state::AppState;
use crate::theme::{
    FONT_MONO, HOVER_MS, Palette, bottom_offset, keyboard_lift, motion_enabled, radius, rgb_a,
    rgba_u8, scaled_ms, spring_for, with_alpha,
};
use crate::ui::compose::{approval_bar, compose_bar, key_strip};
use crate::ui::icons::{IconName, icon};
use crate::ui::status_indicator::display_indicator;
use crate::ui::{
    EdgeSide, GlassOpts, GlassTint, PillTone, action_pill, edge_scrim, glass_button_gated,
    glass_surface, is_tablet, overlay_open, press_fx, project_badge,
};
use crate::views::chat::chat_view;
use crate::views::terminal::{terminal_slash_suggestions, terminal_view};

/// The other side of the Chat <-> Terminal toggle.
fn toggled_panel_mode(mode: PanelMode) -> PanelMode {
    match mode {
        PanelMode::Chat => PanelMode::Terminal,
        PanelMode::Terminal => PanelMode::Chat,
    }
}

/// Bottom padding for the edge-to-edge Chat pane: zero while the software
/// keyboard is hidden so transcript rows continue beneath the floating composer
/// and home/nav indicator; once the keyboard rises above `safe_bottom`, clears
/// the full keyboard height in lockstep with `bottom_overlay` along NSH's
/// native `LayoutCurve::Keyboard` curve. Hidden panes stay at zero.
fn chat_keyboard_padding(visible: bool, keyboard: f32, safe_bottom: f32) -> f32 {
    if visible && keyboard > safe_bottom + 0.5 {
        keyboard
    } else {
        0.0
    }
}

/// Bottom offset for the floating bottom dock overlay in an edge-to-edge
/// window: sits above the home/nav indicator while idle, and hugs the top edge
/// of the software keyboard while open.
fn dock_bottom_offset(visible: bool, tablet: bool, keyboard: f32, safe_bottom: f32) -> f32 {
    if tablet {
        if visible {
            keyboard_lift(keyboard, safe_bottom)
        } else {
            0.0
        }
    } else if visible {
        bottom_offset(keyboard, safe_bottom)
    } else {
        safe_bottom.max(0.0)
    }
}

/// Opaque-enough surface fill for floating quick-tab chips so scrolled chat
/// text underneath never bleeds through and collides with the chip label.
fn quick_tab_chip_bg(p: &Palette, selected: bool) -> Hsla {
    match (selected, p.dark) {
        (true, true) => rgb_a(0x12263f, 0.95),
        (true, false) => rgb_a(0xdceeff, 0.96),
        (false, true) => rgba_u8(24, 30, 40, 0.94),
        (false, false) => rgba_u8(255, 255, 255, 0.94),
    }
}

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
        // Hide the redundant tab strip when the active project only has one tab
        // to reclaim vertical reading height on phones.
        if tabs.len() <= 1 {
            return view();
        }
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
                .overflow_hidden()
                .rounded_full()
                .border_1()
                .flex_shrink_0()
                .on_press(move || st_press.switch_project_tab(&id_press))
                .on_long_press(move || st_long.open_tab_actions(&id_long))
                .long_press_delay(360.0)
                .style_with(move |s| {
                    let p = st_style.palette.get();
                    let border = if selected {
                        with_alpha(p.primary, 0.50)
                    } else {
                        p.glass_border
                    };
                    s.bg(quick_tab_chip_bg(&p, selected)).border_color(border)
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
                        .truncate()
                        .flex_shrink_1()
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
        let st_pp_lbl = st_plus_press.clone();
        let add_btn = press_fx(
            view()
                .role(AccessibilityRole::Button)
                .label(move || st_pp_lbl.t("agent.newProjectTab"))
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
                    s.bg(quick_tab_chip_bg(&p, false))
                        .border_color(p.glass_border)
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
        .top(move || px(if tablet { 54.0 } else { safe_area().top.0 + 52.0 }))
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

/// Single-source-of-truth status capsule docked directly above `ComposeBar`
/// (Chat) or `KeyStrip` (Terminal). Only renders while `show_strip()` is true.
fn docked_status_pill(
    state: &AppState,
    tablet: bool,
    mode: PanelMode,
    pad_bottom: f32,
) -> AnyElement {
    let st_display = state.clone();
    let display_state =
        computed(move || crate::session_status::active_dock_display(&st_display, mode));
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
            let visible = st.panel_mode.get() == mode
                && current
                    .as_ref()
                    .is_some_and(SessionDisplayState::show_strip);
            let motion = st.motion_mode.get_untracked();
            let anim = motion_enabled(motion);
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
                                sp_run.spring(1.0, spring_for(motion, "snappy"));
                            } else {
                                sp_run.set(1.0);
                            }
                        } else if anim {
                            // Re-shown while the hide spring was still running:
                            // drive opacity back to 1.0 instead of leaving it
                            // stuck at 0.
                            sp_run.spring(1.0, spring_for(motion, "snappy"));
                        } else {
                            sp_run.set(1.0);
                        }
                    }
                } else if anim {
                    sp_run.spring(0.0, spring_for(motion, "snappy"));
                    timer(std::time::Duration::from_millis(160)).await;
                    if gen_ref.get() == g
                        && (st.panel_mode.get_untracked() != mode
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
    dynamic(move || {
        if !mounted.get() {
            return None;
        }
        let display = snapshot.get()?;
        let st_bg = st_slot.clone();
        let st_fg = st_slot.clone();
        let st_sum = st_slot.clone();
        let st_gate = st_slot.clone();
        let st_row_motion = st_slot.clone();
        let is_warn = matches!(
            display,
            SessionDisplayState::OfflineCached { .. }
                | SessionDisplayState::TranscriptError { .. }
                | SessionDisplayState::Reconnecting { .. }
        );
        let warn_is_error = matches!(display, SessionDisplayState::TranscriptError { .. });
        let display_for_txt = display.clone();
        let marker = display_indicator(&st_slot, display.clone(), 7.0, move || {
            st_gate.panel_mode.get() == mode
                && (tablet || st_gate.active_tab.get() == MobileTab::Agent)
        });

        // Always render as a compact, high-opacity pill rather than bare
        // full-width transparent text so scrolled chat lines never bleed
        // illegibly behind the status caption.
        let mut row = view()
            .flex_row()
            .items_center()
            .gap(px(7.0))
            .h(px(30.0))
            .px(px(10.0))
            .max_w(relative(1.0))
            .rounded_full()
            .border_1()
            .style_with(move |s| {
                let p = st_bg.palette.get();
                if is_warn {
                    let accent = if warn_is_error { p.error } else { p.blocked };
                    s.bg(with_alpha(p.solid_card, 0.95))
                        .border_color(with_alpha(accent, if p.dark { 0.42 } else { 0.34 }))
                } else {
                    s.bg(with_alpha(p.solid_card, 0.94))
                        .border_color(p.glass_border)
                }
            })
            .transition()
            .duration(move || scaled_ms(st_row_motion.motion_mode.get(), HOVER_MS))
            .ease_bezier(0.22, 1.0, 0.36, 1.0);
        row = row.child(marker);
        let status_text = text(move || {
            st_sum
                .active_agent
                .with(|opt| match opt.as_ref() {
                    Some(agent) => single_line_session_status_text(
                        &display_for_txt,
                        &agent.chat,
                        Some(&agent.summary),
                    ),
                    None => single_line_session_status_text(&display_for_txt, &[], None),
                })
        })
        .flex_shrink_1()
        .min_w(px(0.0))
        .text_size(px(11.5))
        .line_height(px(15.0))
        .number_of_lines(1)
        .text_color(move || {
            let p = st_fg.palette.get();
            if is_warn { p.fg_secondary } else { p.fg_muted }
        });
        row = row.child(status_text);

        if let SessionDisplayState::OfflineCached { machine_id, .. } = display {
            let st_act = st_slot.clone();
            row = row.child(action_pill(
                &st_slot,
                "重连",
                PillTone::Primary,
                true,
                true,
                move || st_act.reconnect_machine(&machine_id),
            ));
        } else if let SessionDisplayState::Reconnecting { machine_id, .. } = display {
            let st_act = st_slot.clone();
            let mid = machine_id.clone();
            if mode == PanelMode::Terminal || !mid.is_empty() {
                row = row.child(action_pill(
                    &st_slot,
                    "重试",
                    PillTone::Primary,
                    true,
                    false,
                    move || {
                        if mode == PanelMode::Terminal {
                            st_act.retry_terminal();
                        } else {
                            st_act.reconnect_machine(&mid);
                        }
                    },
                ));
            }
        } else if matches!(
            display,
            SessionDisplayState::WaitingTranscript | SessionDisplayState::TranscriptError { .. }
        ) && mode == PanelMode::Chat
        {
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
                .items_start()
                .pb(px(pad_bottom))
                .pointer_events(PointerEvents::BoxNone)
                .bind_opacity(&progress_view)
                .bind_translate_y(&progress_view.interpolate(&[0.0, 1.0], &[6.0, 0.0]))
                .child(row),
        )
    })
    .into_element()
}

fn format_unread_badge(count: u32) -> Option<String> {
    match count {
        0 => None,
        1..=99 => Some(count.to_string()),
        _ => Some("99+".to_owned()),
    }
}

/// Right-aligned Liquid Glass jump-to-bottom pill sharing the status row above
/// `ComposeBar`. Appears only when scrolled up away from the newest message,
/// and displays a compact unread counter when new messages arrive while detached.
fn chat_scroll_bottom_pill(state: &AppState) -> AnyElement {
    let progress = animated_value(0.0);
    let mounted = signal(false);

    {
        let st = state.clone();
        let sp = progress.clone();
        let sm = mounted;
        let seq_gen = std::rc::Rc::new(std::cell::Cell::new(0u64));
        effect(move || {
            let visible = st.panel_mode.get() == PanelMode::Chat && st.chat_can_jump_bottom.get();
            let motion = st.motion_mode.get_untracked();
            let anim = motion_enabled(motion);
            let g = seq_gen.get().wrapping_add(1);
            seq_gen.set(g);
            let gen_ref = seq_gen.clone();
            let sp_run = sp.clone();
            spawn(async move {
                if gen_ref.get() != g {
                    return;
                }
                if visible {
                    let was_mounted = sm.get_untracked();
                    sm.set(true);
                    if !was_mounted {
                        if anim {
                            sp_run.set(0.0);
                            sp_run.spring(1.0, spring_for(motion, "snappy"));
                        } else {
                            sp_run.set(1.0);
                        }
                    } else if anim {
                        sp_run.spring(1.0, spring_for(motion, "snappy"));
                    } else {
                        sp_run.set(1.0);
                    }
                } else if anim {
                    sp_run.spring(0.0, spring_for(motion, "snappy"));
                    timer(std::time::Duration::from_millis(160)).await;
                    if gen_ref.get() == g
                        && !(st.panel_mode.get_untracked() == PanelMode::Chat
                            && st.chat_can_jump_bottom.get_untracked())
                    {
                        sm.set(false);
                    }
                } else {
                    sp_run.set(0.0);
                    sm.set(false);
                }
            });
        });
    }

    let st_slot = state.clone();
    let progress_view = progress.clone();
    dynamic(move || {
        if !mounted.get() {
            return None;
        }
        let st_press = st_slot.clone();
        let st_lbl = st_slot.clone();
        let st_body = st_slot.clone();
        let st_motion = st_slot.clone();
        let pill = glass_surface(
            &st_slot,
            GlassOpts::new(radius::FULL).strong().interactive(),
            dynamic(move || {
                let badge = format_unread_badge(st_body.chat_unread_count.get());
                let st_badge = st_body.clone();
                let st_ico = st_body.clone();
                let mut inner = view()
                    .h(px(30.0))
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(5.0))
                    .pointer_events(PointerEvents::None);
                if let Some(count_text) = badge {
                    inner = inner
                        .pl(px(6.0))
                        .pr(px(8.0))
                        .child(
                            view()
                                .min_w(px(18.0))
                                .h(px(18.0))
                                .px(px(5.0))
                                .rounded_full()
                                .items_center()
                                .justify_center()
                                .bg(move || st_badge.palette.get().primary)
                                .child(
                                    text(count_text)
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgba_u8(255, 255, 255, 1.0)),
                                ),
                        )
                        .child(icon(IconName::ChevronDown, 13.0, move || {
                            st_ico.palette.get().fg_secondary
                        }));
                } else {
                    inner = inner.w(px(30.0)).child(icon(
                        IconName::ChevronDown,
                        14.0,
                        move || st_ico.palette.get().fg_secondary,
                    ));
                }
                inner
            }),
        )
        .role(AccessibilityRole::Button)
        .label(move || st_lbl.t("chat.scrollToBottom"))
        .h(px(30.0))
        .flex_shrink_0()
        .transition()
        .duration(move || scaled_ms(st_motion.motion_mode.get(), HOVER_MS))
        .active(|s| s.scale(0.92))
        .on_press(move || {
            st_press.chat_follow_mode.set(true);
            st_press.chat_unread_count.set(0);
            st_press.chat_can_jump_bottom.set(false);
            st_press.chat_scroll_next_animated.set(true);
            st_press
                .chat_scroll_to_end_seq
                .update(|n| *n = n.wrapping_add(1));
        });

        Some(
            view()
                .flex_shrink_0()
                .pb(px(6.0))
                .pointer_events(PointerEvents::BoxNone)
                .bind_opacity(&progress_view)
                .bind_scale(&progress_view.interpolate(&[0.0, 1.0], &[0.86, 1.0]))
                .bind_translate_y(&progress_view.interpolate(&[0.0, 1.0], &[6.0, 0.0]))
                .child(pill),
        )
    })
    .into_element()
}

/// Floating Terminal dock contents (slash suggestions above the measured
/// status capsule + KeyStrip). Laid out in normal column flow inside the
/// shared `bottom_overlay` so hit-testing always matches the rendered frame
/// and suggestions never alter `key_wrap_h` or trigger PTY resize RPCs.
fn terminal_dock_content(
    state: &AppState,
    anim: Anim,
    tablet: bool,
    key_wrap_h: Signal<f32>,
) -> View {
    let st_key_pe = state.clone();
    let st_key_measure = key_wrap_h;
    let measured_strip = view()
        .w(relative(1.0))
        .flex_col()
        .gap(px(6.0))
        .pointer_events(PointerEvents::BoxNone)
        .on_layout(move |frame: &Bounds<Points>| {
            let h = frame.size.height.0;
            if h > 10.0 && (st_key_measure.get_untracked() - h).abs() > 1.0 {
                st_key_measure.set(h);
            }
        })
        .child(docked_status_pill(state, tablet, PanelMode::Terminal, 0.0))
        .child(key_strip(state));

    view()
        .w(relative(1.0))
        .flex_col()
        .pointer_events(move || {
            if st_key_pe.panel_mode.get() == PanelMode::Terminal {
                PointerEvents::BoxNone
            } else {
                PointerEvents::None
            }
        })
        .bind_opacity(&anim.panel_mode.interpolate(&[0.0, 1.0], &[0.0, 1.0]))
        .bind_translate_y(&anim.panel_mode.interpolate(&[0.0, 1.0], &[14.0, 0.0]))
        .bind_scale(&anim.panel_mode.interpolate(&[0.0, 1.0], &[0.96, 1.0]))
        .child(terminal_slash_suggestions(state))
        .child(measured_strip)
}

/// Floating Chat dock contents (approval bar + status capsule + composer).
/// Laid out in normal column flow inside the shared `bottom_overlay` while
/// reporting its height to `state.agent_dock_h` for transcript clearance.
fn chat_dock_content(state: &AppState, anim: Anim, tablet: bool) -> View {
    let st_dock_measure = state.agent_dock_h;
    let st_approval_content = state.clone();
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
                .pb(px(6.0))
                .bind_opacity(&anim.approval)
                .bind_translate_y(&anim.approval.interpolate(&[0.0, 1.0], &[10.0, 0.0]))
                .bind_scale(&anim.approval.interpolate(&[0.0, 1.0], &[0.97, 1.0]))
                .child(approval_bar(&st, &prompt)),
        )
    });
    let st_chat_pe = state.clone();
    let status_pill_wrap = docked_status_pill(state, tablet, PanelMode::Chat, 6.0);
    let jump_pill_wrap = chat_scroll_bottom_pill(state);
    let status_and_jump_row = view()
        .w(relative(1.0))
        .flex_row()
        .items_end()
        .justify_between()
        .gap(px(8.0))
        .pointer_events(PointerEvents::BoxNone)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .items_start()
                .pointer_events(PointerEvents::BoxNone)
                .child(status_pill_wrap),
        )
        .child(jump_pill_wrap);
    view()
        .w(relative(1.0))
        .flex_col()
        .pointer_events(move || {
            if st_chat_pe.panel_mode.get() == PanelMode::Chat {
                PointerEvents::BoxNone
            } else {
                PointerEvents::None
            }
        })
        .bind_opacity(&anim.panel_mode.interpolate(&[0.0, 1.0], &[1.0, 0.0]))
        .bind_translate_y(&anim.panel_mode.interpolate(&[0.0, 1.0], &[0.0, 12.0]))
        .on_layout(move |frame: &Bounds<Points>| {
            let h = frame.size.height.0;
            if h > 10.0 && (st_dock_measure.get_untracked() - h).abs() > 1.0 {
                st_dock_measure.set(h);
            }
        })
        .child(approval_wrap)
        .child(status_and_jump_row)
        .child(compose_bar(state))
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

    // Debounce keyboard height for terminal PTY resize and the terminal compose
    // sheet so IME animation frames never churn resize RPCs. Chat and the
    // floating bottom overlay use the live keyboard lift (NSH animates styles
    // derived from `keyboard_height()` with the native keyboard curve).
    {
        let st_kb = state.clone();
        let kb_seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
        effect(move || {
            let raw = keyboard_lift(keyboard_height().0, safe_area().bottom.0);
            let g = kb_seq.get().wrapping_add(1);
            kb_seq.set(g);
            let seq_ref = kb_seq.clone();
            let st = st_kb.clone();
            if raw <= 0.5 {
                spawn(async move {
                    if seq_ref.get() == g && st.settled_keyboard_lift.get_untracked() != 0.0 {
                        st.settled_keyboard_lift.set(0.0);
                    }
                });
            } else {
                spawn(async move {
                    timer(std::time::Duration::from_millis(180)).await;
                    if seq_ref.get() == g
                        && (st.settled_keyboard_lift.get_untracked() - raw).abs() > 0.5
                    {
                        st.settled_keyboard_lift.set(raw);
                    }
                });
            }
        });
    }

    // --- Top floating bar ---
    let st_back = state.clone();
    let st_back_text = state.clone();
    let st_pill_press = state.clone();
    let st_pill_long = state.clone();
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
            // Session status lives solely in the bottom docked capsule (and
            // tab strip dots for background tabs), keeping the top bar clean.
            let mut row = view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .child(project_badge(&badge, badge_color))
                .child(
                    text(title)
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.5))
                        .truncate()
                        .text_color(move || st_arrow.palette.get().foreground),
                );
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
                if pulse && st_fg.app_active.get() {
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
            .on_long_press(move || {
                let id = st_pill_long.active_agent_id.get_untracked();
                if !id.is_empty() {
                    st_pill_long.open_tab_actions(&id);
                }
            })
            .long_press_delay(360.0)
            .child(drawer_glyph)
            .child(agent_details),
        state,
        0.97,
        0.86,
    );

    let st_frost_pill = state.clone();
    let session_pill = glass_surface(
        state,
        GlassOpts::new(radius::FULL)
            .strong()
            .interactive()
            .frosted(move || {
                (st_frost_pill.active_tab.get() == crate::models::MobileTab::Agent
                    || is_tablet())
                    && !overlay_open(&st_frost_pill)
            }),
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

    // Single glass toggle button: the icon shows the mode a tap switches to
    // (terminal while in Chat, chat bubble while in Terminal), saving ~56pt in
    // the top bar compared with the old [对话 | 终端] segmented capsule.
    let st_mode_press = state.clone();
    let st_mode_label = state.clone();
    let st_frost_mode = state.clone();
    let st_icon_term = state.clone();
    let st_icon_chat = state.clone();
    let mode_icon = 17.0;
    let mode_button = glass_surface(
        state,
        GlassOpts::new(radius::FULL)
            .strong()
            .interactive()
            .tint(GlassTint::Secondary)
            .frosted(move || {
                (st_frost_mode.active_tab.get() == crate::models::MobileTab::Agent
                    || is_tablet())
                    && !overlay_open(&st_frost_mode)
            }),
        view()
            .relative()
            .w(px(38.0))
            .h(px(38.0))
            .items_center()
            .justify_center()
            .child(
                view()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .justify_center()
                    .pointer_events(PointerEvents::None)
                    .bind_opacity(&anim.panel_mode.interpolate(&[0.0, 1.0], &[1.0, 0.0]))
                    .bind_scale(&anim.panel_mode.interpolate(&[0.0, 1.0], &[1.0, 0.72]))
                    .bind_translate_x(&anim.panel_mode.interpolate(&[0.0, 1.0], &[0.0, -6.0]))
                    .child(icon(IconName::Terminal, mode_icon, move || {
                        st_icon_term.palette.get().foreground
                    })),
            )
            .child(
                view()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .justify_center()
                    .pointer_events(PointerEvents::None)
                    .bind_opacity(&anim.panel_mode.interpolate(&[0.0, 1.0], &[0.0, 1.0]))
                    .bind_scale(&anim.panel_mode.interpolate(&[0.0, 1.0], &[0.72, 1.0]))
                    .bind_translate_x(&anim.panel_mode.interpolate(&[0.0, 1.0], &[6.0, 0.0]))
                    .child(icon(IconName::Chat, mode_icon, move || {
                        st_icon_chat.palette.get().foreground
                    })),
            ),
    )
    .w(px(38.0))
    .h(px(38.0))
    .flex_shrink_0()
    .role(AccessibilityRole::Button)
    .label(move || {
        if st_mode_label.panel_mode.get() == PanelMode::Chat {
            "切换到终端"
        } else {
            "切换到对话"
        }
    })
    .on_press(move || {
        let next = toggled_panel_mode(st_mode_press.panel_mode.get_untracked());
        st_mode_press.set_panel_mode(next);
    });
    let mode_button = press_fx(mode_button, state, 0.92, 1.0);

    // Animated Aa font-size pill (width animates via animate_layout).
    let st_aa_width = state.clone();
    let st_aa_frost = state.clone();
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
        .child(glass_button_gated(
            state,
            state.t_untracked("agent.fontSize"),
            34.0,
            move || {
                st_aa_frost.panel_mode.get() == PanelMode::Terminal
                    && (st_aa_frost.active_tab.get() == MobileTab::Agent || is_tablet())
                    && !overlay_open(&st_aa_frost)
            },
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
        let st_back_frost = state.clone();
        top_row_children.push(
            glass_button_gated(
                state,
                state.t_untracked("agent.back"),
                38.0,
                move || {
                    st_back_frost.active_tab.get() == MobileTab::Agent
                        && !overlay_open(&st_back_frost)
                },
                move || st_back.exit_agent(),
                icon(IconName::ChevronLeft, 20.0, move || {
                    st_back_text.palette.get().foreground
                }),
            )
            .into_element(),
        );
    }
    top_row_children.push(session_pill.into_element());
    top_row_children.push(mode_button.into_element());
    top_row_children.push(aa_pill.into_element());

    let top_bar = view()
        .absolute()
        .left_0()
        .right_0()
        .top_0()
        .z_index(20)
        .pt(move || px(if tablet { 10.0 } else { safe_area().top.0 + 8.0 }))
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

    // --- Content layers (full-bleed beneath floating glass overlays) ---
    // The Chat transcript extends under the floating top bar, quick tab strip
    // and bottom glass dock so Liquid Glass always samples live rows. Only the
    // opaque software keyboard shrinks the pane bottom via live `pb(kb_lift)`,
    // moving in lockstep with the floating `bottom_overlay`'s `bottom(kb_lift)`
    // along NSH's native `LayoutCurve::Keyboard` curve.
    let st_chat_pe = state.clone();
    let st_chat_kb = state.clone();
    let chat_pane = view()
        .absolute()
        .inset_0()
        .flex_col()
        .min_h(px(0.0))
        .pb(move || {
            let visible = st_chat_kb.panel_mode.get() == PanelMode::Chat
                && (st_chat_kb.active_tab.get() == MobileTab::Agent
                    || window().width.0 >= 700.0);
            let kb = keyboard_height().0;
            let safe_bottom = safe_area().bottom.0;
            if tablet {
                px(if visible {
                    keyboard_lift(kb, safe_bottom)
                } else {
                    0.0
                })
            } else {
                px(chat_keyboard_padding(visible, kb, safe_bottom))
            }
        })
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
        .child(chat_view(state, tablet));

    // Terminal keeps its `island` surface full-bleed underneath the floating
    // top bar and KeyStrip glass; only the inner PTY grid clears `key_wrap_h`
    // and the debounced keyboard height so IME animations never spam SSH
    // resize RPCs.
    let key_wrap_h = signal(46.0_f32);
    let st_term_pe = state.clone();
    let terminal_pane = view()
        .absolute()
        .inset_0()
        .flex_col()
        .min_h(px(0.0))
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
        .child(terminal_view(state, tablet, key_wrap_h));

    // --- Unified floating bottom overlay (mode-isolated) ---
    // Mount only the active mode's dock so Terminal's KeyStrip can never leak
    // over or block Chat's composer. Positioning via live `bottom(kb_lift)`
    // moves the real native frame with the keyboard so Android hit-testing
    // always lands on the send button and composer padding.
    let st_dock_mode = state.clone();
    let active_dock = dynamic(move || match st_dock_mode.panel_mode.get() {
        PanelMode::Chat => Some(chat_dock_content(&st_dock_mode, anim, tablet)),
        PanelMode::Terminal => Some(terminal_dock_content(
            &st_dock_mode,
            anim,
            tablet,
            key_wrap_h,
        )),
    });
    let st_kb_overlay = state.clone();
    let bottom_overlay = view()
        .absolute()
        .left_0()
        .right_0()
        .bottom(move || {
            let visible = st_kb_overlay.active_tab.get() == MobileTab::Agent
                || window().width.0 >= 700.0;
            px(dock_bottom_offset(
                visible,
                tablet,
                keyboard_height().0,
                safe_area().bottom.0,
            ))
        })
        .px(px(14.0))
        .pb(px(10.0))
        .z_index(20)
        .pointer_events(PointerEvents::BoxNone)
        .bind_opacity(&anim.agent_visible)
        .child(
            view()
                .relative()
                .w(relative(1.0))
                .pointer_events(PointerEvents::BoxNone)
                .bind_translate_y(&anim.agent_visible.interpolate(&[0.0, 1.0], &[26.0, 0.0]))
                .child(active_dock),
        );

    // Edge-to-edge soft scroll-edge scrims (phone only): sit between full-bleed
    // content and floating glass chrome so status bar / home indicator stay
    // legible without stacking glass-on-glass. Chat uses a masked progressive
    // blur with fallback; Terminal uses a crisp solid `island` fade.
    let top_scrim = if tablet {
        None
    } else {
        let st_ts = state.clone();
        Some(
            dynamic(move || {
                let is_term = st_ts.panel_mode.get() == PanelMode::Terminal;
                let st_vis = st_ts.clone();
                edge_scrim(
                    &st_ts,
                    EdgeSide::Top,
                    is_term,
                    !is_term,
                    || safe_area().top.0 + 52.0,
                    move || st_vis.active_tab.get() == MobileTab::Agent,
                )
                .z_index(18)
            }),
        )
    };
    let bottom_scrim = if tablet {
        None
    } else {
        let st_bs = state.clone();
        Some(
            dynamic(move || {
                let is_term = st_bs.panel_mode.get() == PanelMode::Terminal;
                let st_vis = st_bs.clone();
                edge_scrim(
                    &st_bs,
                    EdgeSide::Bottom,
                    is_term,
                    !is_term,
                    || safe_area().bottom.0 + 24.0,
                    move || {
                        st_vis.active_tab.get() == MobileTab::Agent
                            && keyboard_lift(keyboard_height().0, safe_area().bottom.0) <= 0.5
                    },
                )
                .z_index(18)
            }),
        )
    };

    let st_drawer_en = state.clone();
    let st_drawer_start = state.clone();
    let st_drawer_end = state.clone();
    // Single native UI-thread pan drives the left session drawer (zero
    // per-frame engine round-trips). Right detail drawer opens explicitly by
    // tapping a tool card / Diff badge to avoid accidental blind left-swipes.
    view()
        .flex_1()
        .relative()
        .overflow_hidden()
        .pan_values(Some(&anim.drawer_x), None)
        .pan_activation(
            PanActivation::horizontal(px(8.0), px(14.0)).direction(PanDirection::Right),
        )
        .pan_enabled(move || !overlay_open(&st_drawer_en))
        .on_pan_start(move |_: &PanEvent| {
            if !overlay_open(&st_drawer_start) && !anim.drawer_keep_mounted.get_untracked() {
                anim.drawer_keep_mounted.set(true);
            }
        })
        .on_pan_end(move |e: &PanEvent| {
            let x = e.value_x.unwrap_or(e.translation.x.0);
            let open = drawer_should_settle_open(false, x, e.velocity_x, e.cancelled);
            settle_drawer(&st_drawer_end, anim, open, x, e.velocity_x);
        })
        .child(chat_pane)
        .child(terminal_pane)
        .children(top_scrim)
        .children(bottom_scrim)
        .child(top_bar)
        .child(quick_tab_strip(state, anim, tablet))
        .child(bottom_overlay)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unread_badge_formats_bounds() {
        assert_eq!(format_unread_badge(0), None);
        assert_eq!(format_unread_badge(3), Some("3".to_owned()));
        assert_eq!(format_unread_badge(99), Some("99".to_owned()));
        assert_eq!(format_unread_badge(120), Some("99+".to_owned()));
    }

    #[test]
    fn mode_toggle_switches_between_chat_and_terminal() {
        assert_eq!(toggled_panel_mode(PanelMode::Chat), PanelMode::Terminal);
        assert_eq!(toggled_panel_mode(PanelMode::Terminal), PanelMode::Chat);
    }

    #[test]
    fn chat_keyboard_padding_only_applies_when_chat_visible() {
        assert_eq!(chat_keyboard_padding(false, 300.0, 24.0), 0.0);
        assert_eq!(chat_keyboard_padding(true, 300.0, 24.0), 300.0);
        assert_eq!(chat_keyboard_padding(true, 24.0, 24.0), 0.0);
        assert_eq!(chat_keyboard_padding(true, 10.0, 24.0), 0.0);
        assert_eq!(dock_bottom_offset(true, false, 0.0, 24.0), 24.0);
        assert_eq!(dock_bottom_offset(true, false, 300.0, 24.0), 300.0);
        assert_eq!(dock_bottom_offset(false, false, 300.0, 24.0), 24.0);
        assert_eq!(dock_bottom_offset(true, true, 300.0, 24.0), 276.0);
        assert_eq!(dock_bottom_offset(true, true, 0.0, 24.0), 0.0);
    }

    #[test]
    fn quick_tab_chip_bg_stays_legible_over_scrolled_text() {
        let light = crate::theme::get_palette(false);
        let dark = crate::theme::get_palette(true);
        for (p, selected) in [
            (&light, true),
            (&light, false),
            (&dark, true),
            (&dark, false),
        ] {
            assert!(quick_tab_chip_bg(p, selected).a >= 0.94);
        }
    }
}
