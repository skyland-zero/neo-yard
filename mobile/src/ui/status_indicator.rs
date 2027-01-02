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

use std::f32::consts::TAU;

use nsh_core::prelude::*;

use crate::models::{AgentAnim, AgentStatus, MotionMode, SessionDisplayState};
use crate::state::AppState;
use crate::theme::{motion_enabled, radius, status_color, with_alpha};

pub const ARC_SPIN_MS: f32 = 1050.0;
pub const PULSE_MS: f32 = 1150.0;
pub const BLOCKED_PING_MS: f32 = 1300.0;
pub const DOTS_PERIOD_MS: f32 = 1100.0;
pub const DOTS_STAGGER_MS: f32 = 180.0;
pub const HALO_MS: f32 = 1250.0;
pub const ORBIT_MS: f32 = 960.0;
pub const ORBIT_PULSE_MS: f32 = 880.0;
pub const LIQUID_MS: f32 = 1250.0;
pub const CHASE_MS: f32 = 1050.0;
pub const BEAT_MS: f32 = 1050.0;
pub const RIPPLE_MS: f32 = 1400.0;
pub const TURBO_OUTER_MS: f32 = 980.0;
pub const TURBO_INNER_MS: f32 = 1350.0;
pub const SCAN_MS: f32 = 960.0;
pub const SOLAR_INNER_MS: f32 = 1000.0;
pub const SOLAR_OUTER_MS: f32 = 1500.0;
pub const SOLAR_MOON_MS: f32 = 680.0;
pub const SOLAR_SUN_MS: f32 = 1450.0;
pub const SOLAR_HALO_MS: f32 = 1750.0;
pub const CARD_GLOW_MS: f32 = 2300.0;
pub const SHIMMER_MS: f32 = 2000.0;
pub const INDICATOR_FPS: f32 = 30.0;
pub const PULSE_EASE: [f32; 4] = [0.4, 0.0, 0.6, 1.0];
pub const SCAN_EASE: [f32; 4] = [0.55, 0.0, 0.35, 1.0];

/// Ambient looping indicators keep a poised cadence even in `Snappy` mode
/// (90% instead of 72%) so working spinners and tool shimmers never feel frantic.
fn ambient_ms(mode: MotionMode, ms: f32) -> f32 {
    if !motion_enabled(mode) {
        0.0
    } else if mode == MotionMode::Snappy {
        (ms * 0.90).round()
    } else {
        ms
    }
}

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
                .duration(ambient_ms(mode, ARC_SPIN_MS))
                .frame_rate(INDICATOR_FPS),
        );
    }
    ring
}

/// Build native elliptical-orbit keyframes for one solar-system planet.
fn solar_orbit_values(
    rx: f32,
    ry: f32,
    tilt_deg: f32,
    direction: f32,
    phase: f32,
    dur_ms: f32,
) -> (AnimatedValue, AnimatedValue, AnimatedValue, AnimatedValue) {
    const SAMPLES: usize = 12;
    let tilt = tilt_deg.to_radians();
    let (sin_t, cos_t) = (tilt.sin(), tilt.cos());
    let mut xs = Vec::with_capacity(SAMPLES + 1);
    let mut ys = Vec::with_capacity(SAMPLES + 1);
    let mut ss = Vec::with_capacity(SAMPLES + 1);
    let mut os = Vec::with_capacity(SAMPLES + 1);
    let (mut x0, mut y0, mut s0, mut o0) = (0.0, 0.0, 1.0, 1.0);
    for i in 0..=SAMPLES {
        let t = i as f32 / SAMPLES as f32;
        let angle = phase + direction * t * TAU;
        let ex = rx * angle.cos();
        let ey = ry * angle.sin();
        let x = ex * cos_t - ey * sin_t;
        let y = ex * sin_t + ey * cos_t;
        let depth = ((angle.sin() + 1.0) * 0.5).clamp(0.0, 1.0);
        let scale = 0.78 + 0.37 * depth;
        let opacity = 0.55 + 0.45 * depth;
        if i == 0 {
            x0 = x;
            y0 = y;
            s0 = scale;
            o0 = opacity;
        }
        xs.push(Keyframe::at(t, x).ease(Easing::Linear));
        ys.push(Keyframe::at(t, y).ease(Easing::Linear));
        ss.push(Keyframe::at(t, scale).ease(Easing::Linear));
        os.push(Keyframe::at(t, opacity).ease(Easing::Linear));
    }
    let timing = KeyframeTiming::new(dur_ms)
        .infinite()
        .frame_rate(INDICATOR_FPS);
    let x_av = animated_value(x0);
    let _ = x_av.keyframes(xs, timing);
    let y_av = animated_value(y0);
    let _ = y_av.keyframes(ys, timing);
    let s_av = animated_value(s0);
    let _ = s_av.keyframes(ss, timing);
    let o_av = animated_value(o0);
    let _ = o_av.keyframes(os, timing);
    (x_av, y_av, s_av, o_av)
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
                                .duration(ambient_ms(mode, BLOCKED_PING_MS))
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
                                        .duration(ambient_ms(mode, DOTS_PERIOD_MS))
                                        .delay(ambient_ms(mode, DOTS_STAGGER_MS) * i as f32)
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
                                    .duration(ambient_ms(mode, PULSE_MS))
                                    .easing(PULSE_EASE)
                                    .frame_rate(INDICATOR_FPS),
                            );
                        }
                        root.child(pulse).into_element()
                    }
                    AgentAnim::Halo => {
                        if !animate {
                            return root.child(dot(size * 0.6, col, 1.0)).into_element();
                        }
                        let halo = (size * 0.78).max(2.5);
                        let core = (size * 0.56).max(2.0);
                        root.child(centered_overlay(
                            view()
                                .w(px(halo))
                                .h(px(halo))
                                .rounded_full()
                                .bg(col)
                                .opacity(0.45)
                                .pointer_events(PointerEvents::None)
                                .animation(
                                    KeyframeAnimation::new(Keyframes::Ping)
                                        .duration(ambient_ms(mode, HALO_MS))
                                        .easing(PULSE_EASE)
                                        .frame_rate(INDICATOR_FPS),
                                ),
                        ))
                        .child(
                            dot(core, col, 1.0).animation(
                                KeyframeAnimation::new(Keyframes::Pulse)
                                    .duration(ambient_ms(mode, PULSE_MS))
                                    .easing(PULSE_EASE)
                                    .frame_rate(INDICATOR_FPS),
                            ),
                        )
                        .into_element()
                    }
                    AgentAnim::Orbit => {
                        let stroke_o = (size * 0.18).max(1.25);
                        let core = (size * 0.46).max(2.0);
                        let mut ring = view()
                            .w(px(cell))
                            .h(px(cell))
                            .rounded_full()
                            .pointer_events(PointerEvents::None)
                            .border(px(stroke_o))
                            .border_color(with_alpha(col, 0.16))
                            .border_t_color(col)
                            .border_r_color(col)
                            .border_b_color(col);
                        if animate {
                            ring = ring.animation(
                                KeyframeAnimation::new(Keyframes::Spin)
                                    .duration(ambient_ms(mode, ORBIT_MS))
                                    .frame_rate(INDICATOR_FPS),
                            );
                        }
                        let mut core_dot = dot(core, col, 1.0);
                        if animate {
                            core_dot = core_dot.animation(
                                KeyframeAnimation::new(Keyframes::Pulse)
                                    .duration(ambient_ms(mode, ORBIT_PULSE_MS))
                                    .easing(PULSE_EASE)
                                    .frame_rate(INDICATOR_FPS),
                            );
                        }
                        root.child(centered_overlay(ring))
                            .child(centered_overlay(core_dot))
                            .into_element()
                    }
                    AgentAnim::Liquid => {
                        if !animate {
                            return root.child(dot(size * 0.6, col, 1.0)).into_element();
                        }
                        let d = (size * 0.52).max(2.5);
                        let reach = (size * 0.34).max(1.8);
                        let dur = ambient_ms(mode, LIQUID_MS);
                        let timing = KeyframeTiming::new(dur)
                            .infinite()
                            .frame_rate(INDICATOR_FPS);
                        let left_x = animated_value(-reach);
                        let _ = left_x.keyframes(
                            [
                                Keyframe::at(0.0, -reach).ease(Easing::EaseInOut),
                                Keyframe::at(0.45, -reach * 0.16).ease(Easing::EaseInOut),
                                Keyframe::at(0.55, -reach * 0.16).ease(Easing::EaseInOut),
                                Keyframe::at(1.0, -reach),
                            ],
                            timing,
                        );
                        let right_x = animated_value(reach);
                        let _ = right_x.keyframes(
                            [
                                Keyframe::at(0.0, reach).ease(Easing::EaseInOut),
                                Keyframe::at(0.45, reach * 0.16).ease(Easing::EaseInOut),
                                Keyframe::at(0.55, reach * 0.16).ease(Easing::EaseInOut),
                                Keyframe::at(1.0, reach),
                            ],
                            timing,
                        );
                        let scale = animated_value(1.0);
                        let _ = scale.keyframes(
                            [
                                Keyframe::at(0.0, 1.0).ease(Easing::EaseInOut),
                                Keyframe::at(0.45, 1.14).ease(Easing::EaseInOut),
                                Keyframe::at(0.55, 1.14).ease(Easing::EaseInOut),
                                Keyframe::at(1.0, 1.0),
                            ],
                            timing,
                        );
                        root.child(centered_overlay(
                            dot(d, col, 1.0)
                                .bind_translate_x(&left_x)
                                .bind_scale(&scale),
                        ))
                        .child(centered_overlay(
                            dot(d, col, 1.0)
                                .bind_translate_x(&right_x)
                                .bind_scale(&scale),
                        ))
                        .into_element()
                    }
                    AgentAnim::Chase => {
                        let d = (size * 0.44).max(2.0);
                        let mut chase = view()
                            .w(px(cell))
                            .h(px(cell))
                            .flex_col()
                            .items_center()
                            .justify_between()
                            .pointer_events(PointerEvents::None)
                            .child(dot(d, col, 1.0))
                            .child(dot(d, col, 0.45));
                        if animate {
                            chase = chase.animation(
                                KeyframeAnimation::new(Keyframes::Spin)
                                    .duration(ambient_ms(mode, CHASE_MS))
                                    .frame_rate(INDICATOR_FPS),
                            );
                        }
                        root.child(centered_overlay(chase))
                            .child(centered_overlay(dot(
                                (size * 0.22).max(1.5),
                                col,
                                0.32,
                            )))
                            .into_element()
                    }
                    AgentAnim::Beat => {
                        if !animate {
                            return root.child(dot(size * 0.6, col, 1.0)).into_element();
                        }
                        let d = (size * 0.56).max(2.2);
                        let dur = ambient_ms(mode, BEAT_MS);
                        let timing = KeyframeTiming::new(dur)
                            .infinite()
                            .frame_rate(INDICATOR_FPS);
                        let scale = animated_value(0.9);
                        let _ = scale.keyframes(
                            [
                                Keyframe::at(0.0, 0.9).ease(Easing::EaseIn),
                                Keyframe::at(0.14, 1.26).ease(Easing::EaseOut),
                                Keyframe::at(0.28, 1.0).ease(Easing::EaseIn),
                                Keyframe::at(0.42, 1.16).ease(Easing::EaseOut),
                                Keyframe::at(0.6, 0.9).ease(Easing::EaseInOut),
                                Keyframe::at(1.0, 0.9),
                            ],
                            timing,
                        );
                        let opacity = animated_value(0.72);
                        let _ = opacity.keyframes(
                            [
                                Keyframe::at(0.0, 0.72).ease(Easing::EaseIn),
                                Keyframe::at(0.14, 1.0).ease(Easing::EaseOut),
                                Keyframe::at(0.28, 0.86).ease(Easing::EaseIn),
                                Keyframe::at(0.42, 1.0).ease(Easing::EaseOut),
                                Keyframe::at(0.6, 0.72).ease(Easing::EaseInOut),
                                Keyframe::at(1.0, 0.72),
                            ],
                            timing,
                        );
                        root.child(centered_overlay(
                            view()
                                .w(px((size * 0.82).max(3.0)))
                                .h(px((size * 0.82).max(3.0)))
                                .rounded_full()
                                .border(px((size * 0.16).max(1.1)))
                                .border_color(with_alpha(col, 0.50))
                                .pointer_events(PointerEvents::None)
                                .animation(
                                    KeyframeAnimation::new(Keyframes::Ping)
                                        .duration(dur)
                                        .easing(PULSE_EASE)
                                        .frame_rate(INDICATOR_FPS),
                                ),
                        ))
                        .child(
                            dot(d, col, 1.0)
                                .bind_scale(&scale)
                                .bind_opacity(&opacity),
                        )
                        .into_element()
                    }
                    AgentAnim::Ripple => {
                        let d = (size * 0.46).max(2.0);
                        let ring = (size * 0.8).max(3.0);
                        let stroke_r = (size * 0.16).max(1.1);
                        let period = ambient_ms(mode, RIPPLE_MS);
                        let make_ring = |delay: f32| {
                            let mut r = view()
                                .w(px(ring))
                                .h(px(ring))
                                .rounded_full()
                                .border(px(stroke_r))
                                .border_color(with_alpha(col, 0.55))
                                .pointer_events(PointerEvents::None);
                            if animate {
                                r = r.animation(
                                    KeyframeAnimation::new(Keyframes::Ping)
                                        .duration(period)
                                        .delay(delay)
                                        .easing(PULSE_EASE)
                                        .frame_rate(INDICATOR_FPS),
                                );
                            }
                            r
                        };
                        root.child(centered_overlay(make_ring(0.0)))
                            .child(centered_overlay(make_ring(period * 0.5)))
                            .child({
                                let mut core = dot(d, col, 1.0);
                                if animate {
                                    core = core.animation(
                                        KeyframeAnimation::new(Keyframes::Pulse)
                                            .duration(ambient_ms(mode, PULSE_MS))
                                            .easing(PULSE_EASE)
                                            .frame_rate(INDICATOR_FPS),
                                    );
                                }
                                core
                            })
                            .into_element()
                    }
                    AgentAnim::Turbo => {
                        let stroke_t = (size * 0.17).max(1.15);
                        let inner = cell * 0.68;
                        let mut outer = view()
                            .w(px(cell))
                            .h(px(cell))
                            .rounded_full()
                            .pointer_events(PointerEvents::None)
                            .border(px(stroke_t))
                            .border_color(with_alpha(col, 0.12))
                            .border_t_color(col)
                            .border_r_color(col);
                        if animate {
                            outer = outer.animation(
                                KeyframeAnimation::new(Keyframes::Spin)
                                    .duration(ambient_ms(mode, TURBO_OUTER_MS))
                                    .frame_rate(INDICATOR_FPS),
                            );
                        }
                        let mut inner_ring = view()
                            .w(px(inner))
                            .h(px(inner))
                            .rounded_full()
                            .pointer_events(PointerEvents::None)
                            .border(px(stroke_t * 0.9))
                            .border_color(with_alpha(col, 0.10))
                            .border_b_color(col)
                            .border_l_color(col)
                            .scale_x(-1.0);
                        if animate {
                            inner_ring = inner_ring.animation(
                                KeyframeAnimation::new(Keyframes::Spin)
                                    .duration(ambient_ms(mode, TURBO_INNER_MS))
                                    .frame_rate(INDICATOR_FPS),
                            );
                        }
                        let mut core = dot((size * 0.36).max(2.0), col, 1.0);
                        if animate {
                            core = core.animation(
                                KeyframeAnimation::new(Keyframes::Pulse)
                                    .duration(ambient_ms(mode, PULSE_MS))
                                    .easing(PULSE_EASE)
                                    .frame_rate(INDICATOR_FPS),
                            );
                        }
                        root.child(centered_overlay(outer))
                            .child(centered_overlay(inner_ring))
                            .child(centered_overlay(core))
                            .into_element()
                    }
                    AgentAnim::Scan => {
                        let stroke_s = (size * 0.17).max(1.15);
                        let mut ring = view()
                            .w(px(cell))
                            .h(px(cell))
                            .rounded_full()
                            .pointer_events(PointerEvents::None)
                            .border(px(stroke_s))
                            .border_color(with_alpha(col, 0.12))
                            .border_t_color(col)
                            .border_r_color(with_alpha(col, 0.35));
                        if animate {
                            ring = ring.animation(
                                KeyframeAnimation::new(Keyframes::Spin)
                                    .duration(ambient_ms(mode, SCAN_MS))
                                    .easing(SCAN_EASE)
                                    .frame_rate(INDICATOR_FPS),
                            );
                        }
                        let mut core = dot((size * 0.4).max(2.0), col, 1.0);
                        if animate {
                            core = core.animation(
                                KeyframeAnimation::new(Keyframes::Pulse)
                                    .duration(ambient_ms(mode, PULSE_MS * 0.8))
                                    .easing(PULSE_EASE)
                                    .frame_rate(INDICATOR_FPS),
                            );
                        }
                        root.child(centered_overlay(ring))
                            .child(centered_overlay(core))
                            .into_element()
                    }
                    AgentAnim::Solar => {
                        if !animate {
                            return root.child(dot(size * 0.6, col, 1.0)).into_element();
                        }
                        let inner_rx = size * 0.48;
                        let inner_ry = size * 0.24;
                        let outer_rx = size * 0.70;
                        let outer_ry = size * 0.34;
                        let ring_stroke = (size * 0.10).max(0.75);
                        let inner_d = (size * 0.22).max(1.5);
                        let outer_d = (size * 0.18).max(1.3);
                        let moon_d = (size * 0.11).max(1.0);
                        let sun_d = (size * 0.42).max(2.0);
                        let halo_d = (size * 0.60).max(2.5);
                        let (ix, iy, is, io) = solar_orbit_values(
                            inner_rx,
                            inner_ry,
                            -18.0,
                            1.0,
                            0.0,
                            ambient_ms(mode, SOLAR_INNER_MS),
                        );
                        let (ox, oy, os, oo) = solar_orbit_values(
                            outer_rx,
                            outer_ry,
                            -22.0,
                            1.0,
                            2.1,
                            ambient_ms(mode, SOLAR_OUTER_MS),
                        );
                        let (mx, my, _, _) = solar_orbit_values(
                            size * 0.26,
                            size * 0.26,
                            0.0,
                            -1.0,
                            0.0,
                            ambient_ms(mode, SOLAR_MOON_MS),
                        );
                        let inner_planet = centered_overlay(
                            dot(inner_d, col, 1.0)
                                .bind_translate_x(&ix)
                                .bind_translate_y(&iy)
                                .bind_scale(&is)
                                .bind_opacity(&io),
                        );
                        let outer_planet = centered_overlay(
                            view()
                                .w(px(outer_d))
                                .h(px(outer_d))
                                .relative()
                                .pointer_events(PointerEvents::None)
                                .bind_translate_x(&ox)
                                .bind_translate_y(&oy)
                                .bind_scale(&os)
                                .bind_opacity(&oo)
                                .child(
                                    view()
                                        .absolute()
                                        .inset_0()
                                        .rounded_full()
                                        .bg(col),
                                )
                                .child(centered_overlay(
                                    dot(moon_d, col, 0.85)
                                        .bind_translate_x(&mx)
                                        .bind_translate_y(&my),
                                )),
                        );
                        root.child(centered_overlay(
                            view()
                                .w(px(outer_rx * 2.0))
                                .h(px(outer_ry * 2.0))
                                .rounded_full()
                                .border(px(ring_stroke))
                                .border_color(with_alpha(col, 0.09))
                                .rotate(deg(-22.0))
                                .pointer_events(PointerEvents::None),
                        ))
                        .child(centered_overlay(
                            view()
                                .w(px(inner_rx * 2.0))
                                .h(px(inner_ry * 2.0))
                                .rounded_full()
                                .border(px(ring_stroke))
                                .border_color(with_alpha(col, 0.12))
                                .rotate(deg(-18.0))
                                .pointer_events(PointerEvents::None),
                        ))
                        .child(inner_planet)
                        .child(outer_planet)
                        .child(centered_overlay(
                            view()
                                .w(px(halo_d))
                                .h(px(halo_d))
                                .rounded_full()
                                .bg(col)
                                .opacity(0.28)
                                .pointer_events(PointerEvents::None)
                                .animation(
                                    KeyframeAnimation::new(Keyframes::Ping)
                                        .duration(ambient_ms(mode, SOLAR_HALO_MS))
                                        .easing(PULSE_EASE)
                                        .frame_rate(INDICATOR_FPS),
                                ),
                        ))
                        .child(
                            dot(sun_d, col, 1.0).animation(
                                KeyframeAnimation::new(Keyframes::Pulse)
                                    .duration(ambient_ms(mode, SOLAR_SUN_MS))
                                    .easing(PULSE_EASE)
                                    .frame_rate(INDICATOR_FPS),
                            ),
                        )
                        .into_element()
                    }
                }
            }
            SessionDisplayState::Reconnecting { .. } => {
                let col = p.blocked;
                root.child(arc_ring(cell, stroke, col, mode, animate))
                    .child(centered_overlay(dot(dot_size, col, 1.0)))
                    .into_element()
            }
            SessionDisplayState::LoadingCache
            | SessionDisplayState::SyncingChat
            | SessionDisplayState::WaitingTranscript => {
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
                        .duration(ambient_ms(mode, DOTS_PERIOD_MS))
                        .delay(ambient_ms(mode, DOTS_STAGGER_MS) * i as f32)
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
                    .duration(ambient_ms(mode, SHIMMER_MS))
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
                    .duration(ambient_ms(mode, CARD_GLOW_MS))
                    .easing(PULSE_EASE)
                    .frame_rate(INDICATOR_FPS),
            );
        }
        glow.into_element()
    })
    .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambient_ms_keeps_poised_cadence_in_snappy_and_zero_when_off() {
        assert_eq!(ambient_ms(MotionMode::Off, SHIMMER_MS), 0.0);
        if motion_enabled(MotionMode::Fluid) {
            assert_eq!(ambient_ms(MotionMode::Fluid, SHIMMER_MS), SHIMMER_MS);
            assert_eq!(
                ambient_ms(MotionMode::Snappy, SHIMMER_MS),
                (SHIMMER_MS * 0.90).round()
            );
            assert!(ARC_SPIN_MS >= 1000.0);
            assert!(SHIMMER_MS >= 1800.0);
        }
    }
}
