//! Animated agent status indicator.
//!
//! `working` follows the `AgentAnim` preference (Settings → Agent activity
//! animation): rotating arc (`Arc`), staggered three-dot wave (`Dots`) or fast
//! breathing (`Pulse`). `blocked` = ping ring, `done` / `idle` = steady dots.
//!
//! Continuous keyframes only mount while `active()` is true, motion is enabled
//! (`motion_mode` + system reduce-motion) and the window is not minimized.

use nsh_core::prelude::*;

use crate::state::types::{AgentAnim, AgentStatus, AppearanceMode, MotionMode};
use crate::ui::tokens::{
    AGENT_ARC_SPIN_MS, AGENT_BLOCKED_PING_MS, AGENT_DOTS_PERIOD_MS, AGENT_DOTS_STAGGER_MS,
    AGENT_PULSE_MS, agent_color_name, color_alpha, motion_enabled, scaled_ms, tok,
};

/// Opacity keyframes ease (CSS `ease-in-out`) so waves read smooth, not linear.
const PULSE_EASE: [f32; 4] = [0.4, 0.0, 0.6, 1.0];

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
                }
            }
        }))
}
