//! Unified animated session / agent status indicator for mobile.
//!
//! The indicator is driven by `SessionDisplayState` (resolved from connection,
//! cache and transcript state first, then the last-known agent status):
//! - Working: rotating arc / three-dot wave / breathing dot (AgentAnim setting);
//! - Reconnecting / LoadingCache / WaitingTranscript: spinning sync ring;
//! - OfflineCached / TranscriptError: static warning ring;
//! - Blocked: ping ring; Done / Idle / Error: steady dots.
//!
//! Continuous animations only mount while motion is enabled, the app is active
//! and the caller's `active()` visibility gate is true.

use nsh_core::prelude::*;

use crate::models::{AgentAnim, AgentStatus, MotionMode, SessionDisplayState};
use crate::state::AppState;
use crate::theme::{motion_enabled, radius, scaled_ms, status_color, with_alpha};

pub const ARC_SPIN_MS: f32 = 700.0;
pub const PULSE_MS: f32 = 700.0;
pub const BLOCKED_PING_MS: f32 = 1100.0;
pub const DOTS_PERIOD_MS: f32 = 780.0;
pub const DOTS_STAGGER_MS: f32 = 130.0;
pub const CARD_GLOW_MS: f32 = 1700.0;
pub const SHIMMER_MS: f32 = 1400.0;
pub const INDICATOR_FPS: f32 = 30.0;
pub const PULSE_EASE: [f32; 4] = [0.4, 0.0, 0.6, 1.0];

fn dot(size: f32, col: Hsla, opacity: f32) -> View {
    view()
        .w(px(size))
        .h(px(size))
        .rounded_full()
        .bg(col)
        .opacity(opacity)
}

/// Centers an overlay on top of its parent (parent must be `relative()`),
/// so indicator rings and their center dot never stack vertically.
fn centered_overlay(child: View) -> View {
    view()
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .pointer_events(PointerEvents::None)
        .child(child)
}

fn arc_ring(cell: f32, stroke: f32, col: Hsla, mode: MotionMode, animate: bool) -> View {
    let mut ring = view()
        .w(px(cell))
        .h(px(cell))
        .rounded_full()
        .pointer_events(PointerEvents::None)
        .border(px(stroke))
        .border_color(with_alpha(col, 0.20))
        .border_t_color(col)
        .border_r_color(col)
        .border_b_color(col);
    if animate {
        ring = ring.animation(
            KeyframeAnimation::new(Keyframes::Spin)
                .duration(scaled_ms(mode, ARC_SPIN_MS))
                .frame_rate(INDICATOR_FPS),
        );
    }
    ring
}

/// Agent status indicator (kept for callers that only have an `AgentStatus`).
pub fn status_indicator(
    state: &AppState,
    status: AgentStatus,
    size: f32,
    active: impl Fn() -> bool + 'static,
) -> AnyElement {
    display_indicator(
        state,
        SessionDisplayState::from_agent_status(status),
        size,
        active,
    )
}

/// Session-aware status indicator. Connection / sync states never show a
/// working animation; Working only appears when the session is connected and
/// its transcript is attached.
pub fn display_indicator(
    state: &AppState,
    display: SessionDisplayState,
    size: f32,
    active: impl Fn() -> bool + 'static,
) -> AnyElement {
    let st = state.clone();
    let cell = size * 1.6;
    dynamic(move || {
        let p = st.palette.get();
        let mode = st.motion_mode.get();
        let animate = motion_enabled(mode) && st.app_active.get() && active();
        let root = view()
            .w(px(cell))
            .h(px(cell))
            .items_center()
            .justify_center()
            .relative()
            .flex_shrink_0();
        let dot_size = (size * 0.42).max(2.5);
        let stroke = (size * 0.22).max(1.5);
        match display {
            SessionDisplayState::Idle => root
                .child(dot(size * 0.72, status_color(&p, AgentStatus::Idle), 0.48))
                .into_element(),
            SessionDisplayState::Done => root
                .child(dot(size * 0.72, status_color(&p, AgentStatus::Done), 1.0))
                .into_element(),
            SessionDisplayState::Error => root
                .child(dot(dot_size, status_color(&p, AgentStatus::Error), 1.0))
                .into_element(),
            SessionDisplayState::Blocked => {
                let col = status_color(&p, AgentStatus::Blocked);
                if animate {
                    let ping = view()
                        .w(px(size))
                        .h(px(size))
                        .rounded_full()
                        .bg(col)
                        .opacity(0.55)
                        .pointer_events(PointerEvents::None)
                        .animation(
                            KeyframeAnimation::new(Keyframes::Ping)
                                .duration(scaled_ms(mode, BLOCKED_PING_MS))
                                .frame_rate(INDICATOR_FPS),
                        );
                    root.child(centered_overlay(ping))
                        .child(dot(dot_size, col, 1.0))
                        .into_element()
                } else {
                    root.child(dot(dot_size, col, 1.0)).into_element()
                }
            }
            SessionDisplayState::Working => {
                let col = status_color(&p, AgentStatus::Working);
                match st.agent_anim.get() {
                    AgentAnim::Arc => root
                        .child(arc_ring(cell, stroke, col, mode, animate))
                        .child(centered_overlay(dot(dot_size, col, 1.0)))
                        .into_element(),
                    AgentAnim::Dots => {
                        let d = dot_size;
                        let gap = (size * 0.16).max(1.2);
                        let mut row = view()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(gap))
                            .pointer_events(PointerEvents::None);
                        for i in 0..3u32 {
                            let mut dv = dot(d, col, 1.0);
                            if animate {
                                dv = dv.animation(
                                    KeyframeAnimation::new(Keyframes::Pulse)
                                        .duration(scaled_ms(mode, DOTS_PERIOD_MS))
                                        .delay(scaled_ms(mode, DOTS_STAGGER_MS) * i as f32)
                                        .easing(PULSE_EASE)
                                        .frame_rate(INDICATOR_FPS),
                                );
                            } else {
                                dv = dv.opacity(if i == 1 { 1.0 } else { 0.6 });
                            }
                            row = row.child(dv);
                        }
                        root.child(row).into_element()
                    }
                    AgentAnim::Pulse => {
                        let mut pulse = dot(size * 0.72, col, 1.0);
                        if animate {
                            pulse = pulse.animation(
                                KeyframeAnimation::new(Keyframes::Pulse)
                                    .duration(scaled_ms(mode, PULSE_MS))
                                    .easing(PULSE_EASE)
                                    .frame_rate(INDICATOR_FPS),
                            );
                        }
                        root.child(pulse).into_element()
                    }
                }
            }
            SessionDisplayState::Reconnecting { .. } => {
                let col = p.blocked;
                root.child(arc_ring(cell, stroke, col, mode, animate))
                    .child(centered_overlay(dot(dot_size, col, 1.0)))
                    .into_element()
            }
            SessionDisplayState::LoadingCache | SessionDisplayState::WaitingTranscript => {
                let col = p.working;
                root.child(arc_ring(cell, stroke, col, mode, animate))
                    .child(centered_overlay(dot(dot_size, col, 1.0)))
                    .into_element()
            }
            SessionDisplayState::OfflineCached { .. } => {
                let col = p.blocked;
                root.child(
                    view()
                        .w(px(cell))
                        .h(px(cell))
                        .rounded_full()
                        .border(px(stroke))
                        .border_color(with_alpha(col, 0.45))
                        .pointer_events(PointerEvents::None),
                )
                .child(centered_overlay(dot(dot_size, col, 1.0)))
                .into_element()
            }
            SessionDisplayState::TranscriptError { .. } => {
                let col = p.error;
                root.child(
                    view()
                        .w(px(cell))
                        .h(px(cell))
                        .rounded_full()
                        .border(px(stroke))
                        .border_color(with_alpha(col, 0.45))
                        .pointer_events(PointerEvents::None),
                )
                .child(centered_overlay(dot(dot_size, col, 1.0)))
                .into_element()
            }
        }
    })
    .into_element()
}

/// Three-dot wave used for the unified working strip, working card summary and
/// active thinking pill. Platform keyframes only (opacity), 30fps.
pub fn working_dots(
    state: &AppState,
    size: f32,
    active: impl Fn() -> bool + 'static,
) -> AnyElement {
    let st = state.clone();
    dynamic(move || {
        let p = st.palette.get();
        let col = p.working;
        let mode = st.motion_mode.get();
        let animate = motion_enabled(mode) && st.app_active.get() && active();
        let gap = (size * 0.6).max(1.5);
        let mut row = view()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(gap))
            .pointer_events(PointerEvents::None);
        for i in 0..3u32 {
            let mut d = dot(size, col, 1.0);
            if animate {
                d = d.animation(
                    KeyframeAnimation::new(Keyframes::Pulse)
                        .duration(scaled_ms(mode, DOTS_PERIOD_MS))
                        .delay(scaled_ms(mode, DOTS_STAGGER_MS) * i as f32)
                        .easing(PULSE_EASE)
                        .frame_rate(INDICATOR_FPS),
                );
            } else {
                d = d.opacity(if i == 1 { 1.0 } else { 0.6 });
            }
            row = row.child(d);
        }
        row.into_element()
    })
    .into_element()
}

/// Top-edge sheen used on Running Tool cards (activity shimmer, no progress).
/// Parent must be `relative()`.
pub fn working_shimmer_line(
    state: &AppState,
    active: impl Fn() -> bool + 'static,
) -> AnyElement {
    let st = state.clone();
    dynamic(move || {
        let p = st.palette.get();
        let mode = st.motion_mode.get();
        let animate = motion_enabled(mode) && st.app_active.get() && active();
        let mut line = view()
            .absolute()
            .left(px(14.0))
            .right(px(14.0))
            .top_0()
            .h(px(2.0))
            .rounded_full()
            .pointer_events(PointerEvents::None)
            .bg_linear(deg(90.0))
            .gradient_from(with_alpha(p.working, 0.0))
            .gradient_via(with_alpha(p.working, 0.55))
            .gradient_to(with_alpha(p.working, 0.0))
            .gradient_from_position(percentage(0.0))
            .gradient_via_position(percentage(0.5))
            .gradient_to_position(percentage(1.0));
        if animate {
            line = line.animation(
                KeyframeAnimation::new(Keyframes::Pulse)
                    .duration(scaled_ms(mode, SHIMMER_MS))
                    .easing(PULSE_EASE)
                    .frame_rate(INDICATOR_FPS),
            );
        }
        line.into_element()
    })
    .into_element()
}

/// Subtle breathing working rim overlay for a `radius::CARD` card. Parent must
/// be `relative()`.
pub fn working_card_glow(
    state: &AppState,
    active: impl Fn() -> bool + 'static,
) -> AnyElement {
    let st = state.clone();
    dynamic(move || {
        let p = st.palette.get();
        let mode = st.motion_mode.get();
        let animate = motion_enabled(mode) && st.app_active.get() && active();
        let mut glow = view()
            .absolute()
            .inset_0()
            .rounded(px(radius::CARD))
            .border_1()
            .border_color(with_alpha(p.working, 0.42))
            .pointer_events(PointerEvents::None);
        if animate {
            glow = glow.animation(
                KeyframeAnimation::new(Keyframes::Pulse)
                    .duration(scaled_ms(mode, CARD_GLOW_MS))
                    .easing(PULSE_EASE)
                    .frame_rate(INDICATOR_FPS),
            );
        }
        glow.into_element()
    })
    .into_element()
}
