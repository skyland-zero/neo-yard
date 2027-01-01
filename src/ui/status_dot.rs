//! Animated agent status indicator.
//!
//! `working` follows the `AgentAnim` preference (Settings → Agent activity
//! animation): rotating arc (`Arc`), staggered three-dot wave (`Dots`), fast
//! breathing (`Pulse`), plus the expressive presets `Halo`, `Orbit`, `Liquid`,
//! `Chase`, `Beat`, `Ripple`, `Turbo` and `Scan`. `blocked` = ping ring,
//! `done` / `idle` = steady dots.
//!
//! Continuous keyframes only mount while `active()` is true, motion is enabled
//! (`motion_mode` + system reduce-motion) and the window is not minimized.

use std::f32::consts::TAU;

use nsh_core::animation::{Easing, Keyframe, KeyframeTiming};
use nsh_core::prelude::*;

use crate::state::types::{AgentAnim, AgentStatus, AppearanceMode, MotionMode};
use crate::ui::tokens::{
    AGENT_ARC_SPIN_MS, AGENT_BEAT_MS, AGENT_BLOCKED_PING_MS, AGENT_CHASE_MS,
    AGENT_DOTS_PERIOD_MS, AGENT_DOTS_STAGGER_MS, AGENT_HALO_MS, AGENT_LIQUID_MS,
    AGENT_ORBIT_MS, AGENT_ORBIT_PULSE_MS, AGENT_PULSE_MS, AGENT_RIPPLE_MS, AGENT_SCAN_MS,
    AGENT_SOLAR_HALO_MS, AGENT_SOLAR_INNER_MS, AGENT_SOLAR_MOON_MS, AGENT_SOLAR_OUTER_MS,
    AGENT_SOLAR_SUN_MS, AGENT_TURBO_INNER_MS, AGENT_TURBO_OUTER_MS, agent_color_name,
    color_alpha, motion_enabled, scaled_ms, tok,
};

/// Opacity keyframes ease (CSS `ease-in-out`) so waves read smooth, not linear.
const PULSE_EASE: [f32; 4] = [0.4, 0.0, 0.6, 1.0];
const SCAN_EASE: [f32; 4] = [0.55, 0.0, 0.35, 1.0];

fn centered_overlay(child: View) -> View {
    view()
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .pointer_events(PointerEvents::None)
        .child(child)
}

/// Build native elliptical-orbit keyframes for one solar-system planet.
/// Returns `(x, y, scale, opacity)` animated values; the depth channel makes
/// planets slightly larger/brighter on the near side of the orbit.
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
    let timing = KeyframeTiming::new(dur_ms).infinite().frame_rate(30.0);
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

pub fn status_dot(
    status: AgentStatus,
    size: f32,
    style: Signal<AgentAnim>,
    appearance: Memo<AppearanceMode>,
    motion_mode: Signal<MotionMode>,
    window_minimized: Signal<bool>,
) -> impl IntoElement {
    status_dot_active(status, size, style, appearance, motion_mode, window_minimized, || true)
}

/// Same visual indicator as [`status_dot`], but only mounts the continuous
/// animation while `active()` is `true` and the window is not minimized.
/// Animations remain active while unfocused so agents stay visually alive on side monitors.
pub fn status_dot_active(
    status: AgentStatus,
    size: f32,
    style: Signal<AgentAnim>,
    appearance: Memo<AppearanceMode>,
    motion_mode: Signal<MotionMode>,
    window_minimized: Signal<bool>,
    active: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let color_fn = move || tok(appearance.get(), agent_color_name(status));
    let animate =
        move || motion_enabled(motion_mode.get()) && !window_minimized.get() && active();
    // Shared cell for every state/style so switching never reflows the row; the
    // arc ring (1.6x the dot diameter) is the widest shape.
    let cell = size * 1.6;
    let dot = move || -> View {
        view()
            .w(px(size))
            .h(px(size))
            .rounded_full()
            .bg(color_fn)
    };

    view()
        .w(px(cell))
        .h(px(cell))
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .child(dynamic(move || match status {
            AgentStatus::Idle => dot().opacity(0.48).into_element(),
            AgentStatus::Done => dot().into_element(),
            AgentStatus::Blocked => {
                if !animate() {
                    return dot().into_element();
                }
                let dur = scaled_ms(motion_mode.get(), AGENT_BLOCKED_PING_MS);
                view()
                    .w(px(cell))
                    .h(px(cell))
                    .items_center()
                    .justify_center()
                    .relative()
                    .child(
                        view()
                            .absolute()
                            .w(px(size))
                            .h(px(size))
                            .rounded_full()
                            .bg(color_fn)
                            .opacity(0.55)
                            .pointer_events(PointerEvents::None)
                            .animation(
                                KeyframeAnimation::new(Keyframes::Ping).duration(dur),
                            ),
                    )
                    .child(dot())
                    .into_element()
            }
            AgentStatus::Working => {
                if !animate() {
                    return dot().into_element();
                }
                let mode = motion_mode.get();
                let tempo = move |ms: f32| scaled_ms(mode, ms);
                match style.get() {
                    AgentAnim::Arc => {
                        let stroke = (size * 0.2).max(1.25);
                        view()
                            .w(px(cell))
                            .h(px(cell))
                            .rounded_full()
                            .pointer_events(PointerEvents::None)
                            .border(px(stroke))
                            // Track on all four sides, then brighten three of them into
                            // a ~270° arc that spins inside the cell.
                            .border_color(move || color_alpha(color_fn(), 0.20))
                            .border_t_color(move || color_fn())
                            .border_r_color(move || color_fn())
                            .border_b_color(move || color_fn())
                            .animation(
                                KeyframeAnimation::new(Keyframes::Spin)
                                    .duration(tempo(AGENT_ARC_SPIN_MS)),
                            )
                            .into_element()
                    }
                    AgentAnim::Dots => {
                        let d = (size * 0.5).max(2.0);
                        let gap = (size * 0.16).max(1.0);
                        let period = tempo(AGENT_DOTS_PERIOD_MS);
                        let stagger = tempo(AGENT_DOTS_STAGGER_MS);
                        let mut row = view()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(gap))
                            .pointer_events(PointerEvents::None);
                        for i in 0..3u32 {
                            row = row.child(
                                view()
                                    .w(px(d))
                                    .h(px(d))
                                    .rounded_full()
                                    .bg(color_fn)
                                    .animation(
                                        KeyframeAnimation::new(Keyframes::Pulse)
                                            .duration(period)
                                            .delay(stagger * i as f32)
                                            .easing(PULSE_EASE),
                                    ),
                            );
                        }
                        row.into_element()
                    }
                    AgentAnim::Pulse => dot()
                        .pointer_events(PointerEvents::None)
                        .animation(
                            KeyframeAnimation::new(Keyframes::Pulse)
                                .duration(tempo(AGENT_PULSE_MS))
                                .easing(PULSE_EASE),
                        )
                        .into_element(),
                    AgentAnim::Halo => {
                        let halo = (size * 0.78).max(2.5);
                        let core = (size * 0.56).max(2.0);
                        view()
                            .w(px(cell))
                            .h(px(cell))
                            .relative()
                            .items_center()
                            .justify_center()
                            .child(centered_overlay(
                                view()
                                    .w(px(halo))
                                    .h(px(halo))
                                    .rounded_full()
                                    .bg(color_fn)
                                    .opacity(0.45)
                                    .pointer_events(PointerEvents::None)
                                    .animation(
                                        KeyframeAnimation::new(Keyframes::Ping)
                                            .duration(tempo(AGENT_HALO_MS))
                                            .easing(PULSE_EASE),
                                    ),
                            ))
                            .child(
                                view()
                                    .w(px(core))
                                    .h(px(core))
                                    .rounded_full()
                                    .bg(color_fn)
                                    .pointer_events(PointerEvents::None)
                                    .animation(
                                        KeyframeAnimation::new(Keyframes::Pulse)
                                            .duration(tempo(AGENT_PULSE_MS))
                                            .easing(PULSE_EASE),
                                    ),
                            )
                            .into_element()
                    }
                    AgentAnim::Orbit => {
                        let stroke = (size * 0.18).max(1.25);
                        let core = (size * 0.46).max(2.0);
                        view()
                            .w(px(cell))
                            .h(px(cell))
                            .relative()
                            .items_center()
                            .justify_center()
                            .child(centered_overlay(
                                view()
                                    .w(px(cell))
                                    .h(px(cell))
                                    .rounded_full()
                                    .border(px(stroke))
                                    .border_color(move || color_alpha(color_fn(), 0.16))
                                    .border_t_color(move || color_fn())
                                    .border_r_color(move || color_fn())
                                    .border_b_color(move || color_fn())
                                    .pointer_events(PointerEvents::None)
                                    .animation(
                                        KeyframeAnimation::new(Keyframes::Spin)
                                            .duration(tempo(AGENT_ORBIT_MS)),
                                    ),
                            ))
                            .child(
                                view()
                                    .w(px(core))
                                    .h(px(core))
                                    .rounded_full()
                                    .bg(color_fn)
                                    .pointer_events(PointerEvents::None)
                                    .animation(
                                        KeyframeAnimation::new(Keyframes::Pulse)
                                            .duration(tempo(AGENT_ORBIT_PULSE_MS))
                                            .easing(PULSE_EASE),
                                    ),
                            )
                            .into_element()
                    }
                    AgentAnim::Liquid => {
                        let d = (size * 0.52).max(2.5);
                        let reach = (size * 0.34).max(1.8);
                        let dur = tempo(AGENT_LIQUID_MS);
                        let timing = KeyframeTiming::new(dur)
                            .infinite()
                            .frame_rate(30.0);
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
                        view()
                            .w(px(cell))
                            .h(px(cell))
                            .relative()
                            .items_center()
                            .justify_center()
                            .child(centered_overlay(
                                view()
                                    .w(px(d))
                                    .h(px(d))
                                    .rounded_full()
                                    .bg(color_fn)
                                    .pointer_events(PointerEvents::None)
                                    .bind_translate_x(&left_x)
                                    .bind_scale(&scale),
                            ))
                            .child(centered_overlay(
                                view()
                                    .w(px(d))
                                    .h(px(d))
                                    .rounded_full()
                                    .bg(color_fn)
                                    .pointer_events(PointerEvents::None)
                                    .bind_translate_x(&right_x)
                                    .bind_scale(&scale),
                            ))
                            .into_element()
                    }
                    AgentAnim::Chase => {
                        let d = (size * 0.44).max(2.0);
                        let spin = KeyframeAnimation::new(Keyframes::Spin)
                            .duration(tempo(AGENT_CHASE_MS));
                        view()
                            .w(px(cell))
                            .h(px(cell))
                            .relative()
                            .items_center()
                            .justify_center()
                            .child(
                                view()
                                    .w(px(cell))
                                    .h(px(cell))
                                    .flex_col()
                                    .items_center()
                                    .justify_between()
                                    .pointer_events(PointerEvents::None)
                                    .animation(spin)
                                    .child(
                                        view()
                                            .w(px(d))
                                            .h(px(d))
                                            .rounded_full()
                                            .bg(color_fn),
                                    )
                                    .child(
                                        view()
                                            .w(px(d))
                                            .h(px(d))
                                            .rounded_full()
                                            .bg(color_fn)
                                            .opacity(0.45),
                                    ),
                            )
                            .child(centered_overlay(
                                view()
                                    .w(px((size * 0.22).max(1.5)))
                                    .h(px((size * 0.22).max(1.5)))
                                    .rounded_full()
                                    .bg(color_fn)
                                    .opacity(0.32),
                            ))
                            .into_element()
                    }
                    AgentAnim::Beat => {
                        let d = (size * 0.56).max(2.2);
                        let dur = tempo(AGENT_BEAT_MS);
                        let timing = KeyframeTiming::new(dur)
                            .infinite()
                            .frame_rate(30.0);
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
                        view()
                            .w(px(cell))
                            .h(px(cell))
                            .relative()
                            .items_center()
                            .justify_center()
                            .child(centered_overlay(
                                view()
                                    .w(px((size * 0.82).max(3.0)))
                                    .h(px((size * 0.82).max(3.0)))
                                    .rounded_full()
                                    .border(px((size * 0.16).max(1.1)))
                                    .border_color(move || color_alpha(color_fn(), 0.50))
                                    .pointer_events(PointerEvents::None)
                                    .animation(
                                        KeyframeAnimation::new(Keyframes::Ping)
                                            .duration(dur)
                                            .easing(PULSE_EASE),
                                    ),
                            ))
                            .child(
                                view()
                                    .w(px(d))
                                    .h(px(d))
                                    .rounded_full()
                                    .bg(color_fn)
                                    .pointer_events(PointerEvents::None)
                                    .bind_scale(&scale)
                                    .bind_opacity(&opacity),
                            )
                            .into_element()
                    }
                    AgentAnim::Ripple => {
                        let d = (size * 0.46).max(2.0);
                        let ring = (size * 0.8).max(3.0);
                        let stroke = (size * 0.16).max(1.1);
                        let period = tempo(AGENT_RIPPLE_MS);
                        let ring_view = move |delay: f32| {
                            view()
                                .w(px(ring))
                                .h(px(ring))
                                .rounded_full()
                                .border(px(stroke))
                                .border_color(move || color_alpha(color_fn(), 0.55))
                                .pointer_events(PointerEvents::None)
                                .animation(
                                    KeyframeAnimation::new(Keyframes::Ping)
                                        .duration(period)
                                        .delay(delay)
                                        .easing(PULSE_EASE),
                                )
                        };
                        view()
                            .w(px(cell))
                            .h(px(cell))
                            .relative()
                            .items_center()
                            .justify_center()
                            .child(centered_overlay(ring_view(0.0)))
                            .child(centered_overlay(ring_view(period * 0.5)))
                            .child(
                                view()
                                    .w(px(d))
                                    .h(px(d))
                                    .rounded_full()
                                    .bg(color_fn)
                                    .pointer_events(PointerEvents::None)
                                    .animation(
                                        KeyframeAnimation::new(Keyframes::Pulse)
                                            .duration(tempo(AGENT_PULSE_MS))
                                            .easing(PULSE_EASE),
                                    ),
                            )
                            .into_element()
                    }
                    AgentAnim::Turbo => {
                        let stroke = (size * 0.17).max(1.15);
                        let inner = cell * 0.68;
                        view()
                            .w(px(cell))
                            .h(px(cell))
                            .relative()
                            .items_center()
                            .justify_center()
                            .child(centered_overlay(
                                view()
                                    .w(px(cell))
                                    .h(px(cell))
                                    .rounded_full()
                                    .border(px(stroke))
                                    .border_color(move || color_alpha(color_fn(), 0.12))
                                    .border_t_color(move || color_fn())
                                    .border_r_color(move || color_fn())
                                    .pointer_events(PointerEvents::None)
                                    .animation(
                                        KeyframeAnimation::new(Keyframes::Spin)
                                            .duration(tempo(AGENT_TURBO_OUTER_MS)),
                                    ),
                            ))
                            .child(centered_overlay(
                                view()
                                    .w(px(inner))
                                    .h(px(inner))
                                    .rounded_full()
                                    .border(px(stroke * 0.9))
                                    .border_color(move || color_alpha(color_fn(), 0.10))
                                    .border_b_color(move || color_fn())
                                    .border_l_color(move || color_fn())
                                    .scale_x(-1.0)
                                    .pointer_events(PointerEvents::None)
                                    .animation(
                                        KeyframeAnimation::new(Keyframes::Spin)
                                            .duration(tempo(AGENT_TURBO_INNER_MS)),
                                    ),
                            ))
                            .child(
                                view()
                                    .w(px((size * 0.36).max(2.0)))
                                    .h(px((size * 0.36).max(2.0)))
                                    .rounded_full()
                                    .bg(color_fn)
                                    .pointer_events(PointerEvents::None)
                                    .animation(
                                        KeyframeAnimation::new(Keyframes::Pulse)
                                            .duration(tempo(AGENT_PULSE_MS))
                                            .easing(PULSE_EASE),
                                    ),
                            )
                            .into_element()
                    }
                    AgentAnim::Scan => {
                        let stroke = (size * 0.17).max(1.15);
                        let d = (size * 0.4).max(2.0);
                        view()
                            .w(px(cell))
                            .h(px(cell))
                            .relative()
                            .items_center()
                            .justify_center()
                            .child(centered_overlay(
                                view()
                                    .w(px(cell))
                                    .h(px(cell))
                                    .rounded_full()
                                    .border(px(stroke))
                                    .border_color(move || color_alpha(color_fn(), 0.12))
                                    .border_t_color(move || color_fn())
                                    .border_r_color(move || color_alpha(color_fn(), 0.35))
                                    .pointer_events(PointerEvents::None)
                                    .animation(
                                        KeyframeAnimation::new(Keyframes::Spin)
                                            .duration(tempo(AGENT_SCAN_MS))
                                            .easing(SCAN_EASE),
                                    ),
                            ))
                            .child(
                                view()
                                    .w(px(d))
                                    .h(px(d))
                                    .rounded_full()
                                    .bg(color_fn)
                                    .pointer_events(PointerEvents::None)
                                    .animation(
                                        KeyframeAnimation::new(Keyframes::Pulse)
                                            .duration(tempo(AGENT_PULSE_MS * 0.8))
                                            .easing(PULSE_EASE),
                                    ),
                            )
                            .into_element()
                    }
                    AgentAnim::Solar => {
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
                            tempo(AGENT_SOLAR_INNER_MS),
                        );
                        let (ox, oy, os, oo) = solar_orbit_values(
                            outer_rx,
                            outer_ry,
                            -22.0,
                            1.0,
                            2.1,
                            tempo(AGENT_SOLAR_OUTER_MS),
                        );
                        let (mx, my, _, _) = solar_orbit_values(
                            size * 0.26,
                            size * 0.26,
                            0.0,
                            -1.0,
                            0.0,
                            tempo(AGENT_SOLAR_MOON_MS),
                        );
                        let inner_planet = centered_overlay(
                            view()
                                .w(px(inner_d))
                                .h(px(inner_d))
                                .rounded_full()
                                .bg(color_fn)
                                .pointer_events(PointerEvents::None)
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
                                        .bg(color_fn),
                                )
                                .child(centered_overlay(
                                    view()
                                        .w(px(moon_d))
                                        .h(px(moon_d))
                                        .rounded_full()
                                        .bg(color_fn)
                                        .opacity(0.85)
                                        .pointer_events(PointerEvents::None)
                                        .bind_translate_x(&mx)
                                        .bind_translate_y(&my),
                                )),
                        );
                        let ring_color = move || color_alpha(color_fn(), 0.12);
                        let outer_ring_color = move || color_alpha(color_fn(), 0.09);
                        view()
                            .w(px(cell))
                            .h(px(cell))
                            .relative()
                            .items_center()
                            .justify_center()
                            .child(centered_overlay(
                                view()
                                    .w(px(outer_rx * 2.0))
                                    .h(px(outer_ry * 2.0))
                                    .rounded_full()
                                    .border(px(ring_stroke))
                                    .border_color(outer_ring_color)
                                    .rotate(deg(-22.0))
                                    .pointer_events(PointerEvents::None),
                            ))
                            .child(centered_overlay(
                                view()
                                    .w(px(inner_rx * 2.0))
                                    .h(px(inner_ry * 2.0))
                                    .rounded_full()
                                    .border(px(ring_stroke))
                                    .border_color(ring_color)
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
                                    .bg(color_fn)
                                    .opacity(0.28)
                                    .pointer_events(PointerEvents::None)
                                    .animation(
                                        KeyframeAnimation::new(Keyframes::Ping)
                                            .duration(tempo(AGENT_SOLAR_HALO_MS))
                                            .easing(PULSE_EASE),
                                    ),
                            ))
                            .child(
                                view()
                                    .w(px(sun_d))
                                    .h(px(sun_d))
                                    .rounded_full()
                                    .bg(color_fn)
                                    .pointer_events(PointerEvents::None)
                                    .animation(
                                        KeyframeAnimation::new(Keyframes::Pulse)
                                            .duration(tempo(AGENT_SOLAR_SUN_MS))
                                            .easing(PULSE_EASE),
                                    ),
                            )
                            .into_element()
                    }
                }
            }
        }))
}
