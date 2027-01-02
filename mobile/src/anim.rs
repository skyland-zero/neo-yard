//! Native Liquid Glass motion drivers: every transition is an `AnimatedValue`
//! driven by the shared spring tokens (`liquid_spring` / `snappy_spring` /
//! `gentle_spring`) through `motion_enabled` / `spring_for`.

use std::cell::Cell;
use std::rc::Rc;

use nsh_core::prelude::*;

use crate::models::{CodeMode, MainTab, MobileTab, PanelMode};
use crate::state::AppState;
use crate::theme::{motion_enabled, spring_for};

pub const DRAWER_W: f32 = 308.0;
pub const DRAWER_OPEN_DISTANCE: f32 = DRAWER_W;
const DRAWER_SWIPE_DISTANCE: f32 = 72.0;
const DRAWER_SWIPE_VELOCITY: f32 = 320.0;
const DRAWER_MAX_SPRING_VELOCITY: f32 = 2400.0;

#[derive(Clone, Copy)]
pub struct Anim {
    pub peer_x: [AnimatedValue; 3],
    pub peer_y: [AnimatedValue; 3],
    pub peer_s: [AnimatedValue; 3],
    pub peer_o: [AnimatedValue; 3],

    pub tabbar_y: AnimatedValue,
    pub tabbar_s: AnimatedValue,
    pub tabbar_o: AnimatedValue,

    pub archive_page: AnimatedValue,

    pub agent_y: AnimatedValue,
    pub agent_s: AnimatedValue,
    pub agent_o: AnimatedValue,
    pub agent_visible: AnimatedValue,
    /// Native UI-thread vertical offset (`-keyboard_lift`) for the Terminal
    /// KeyStrip dock.
    pub keyboard_y: AnimatedValue,

    /// 0 = chat, 1 = terminal.
    pub panel_mode: AnimatedValue,
    /// 0 = chat, 1 = terminal (Aa button reveal).
    pub aa: AnimatedValue,
    pub approval: AnimatedValue,
    /// 0 = Files, 1 = Diff.
    pub code_mode: AnimatedValue,

    /// Native UI-thread drawer offset in points (`0.0` = closed, `DRAWER_W` = open).
    pub drawer_x: AnimatedValue,
    /// Keeps the drawer session list mounted during drag-open and close spring.
    pub drawer_keep_mounted: Signal<bool>,
    /// One-shot `(token, target_open, velocity_x)` carried from pan release into the drawer effect.
    drawer_gesture_vel: Signal<Option<(u64, bool, f32)>>,
    drawer_gesture_seq: Signal<u64>,
    /// Native UI-thread right detail drawer offset in points (`0.0` = open, `detail_drawer_width()` = closed).
    pub detail_x: AnimatedValue,
    /// Keeps the detail drawer content mounted during the close spring.
    pub detail_keep_mounted: Signal<bool>,
    detail_gesture_vel: Signal<Option<(u64, bool, f32)>>,
    detail_gesture_seq: Signal<u64>,
    pub add_sheet: AnimatedValue,
    pub rename_sheet: AnimatedValue,
    pub tab_action_sheet: AnimatedValue,
    pub new_session_sheet: AnimatedValue,
    pub settings_sheet: AnimatedValue,
    pub model_sheet: AnimatedValue,
    pub context_sheet: AnimatedValue,
    pub term_compose: AnimatedValue,
    pub commit_sheet: AnimatedValue,
    pub regen_confirm: AnimatedValue,
    pub toast: AnimatedValue,

    pub tabbar_pill_x: AnimatedValue,
    pub tabbar_track_w: Signal<f32>,

    pub side_x: [AnimatedValue; 3],
    pub side_o: [AnimatedValue; 3],
    pub side_pill_x: AnimatedValue,
    pub side_track_w: Signal<f32>,
}

fn spring_with_velocity(mode: crate::models::MotionMode, kind: &str, velocity: Option<f32>) -> Spring {
    let mut sp = spring_for(mode, kind);
    sp.velocity = velocity;
    sp
}

pub const TABBAR_TAB_COUNT: f32 = 3.0;

pub fn tabbar_pill_width(track_w: f32) -> f32 {
    ((track_w - 8.0) / TABBAR_TAB_COUNT).max(60.0)
}

pub fn tabbar_pill_offset(tab: MobileTab, last_main: MainTab, track_w: f32) -> f32 {
    let idx = match tab {
        MobileTab::Inbox => 0.0,
        MobileTab::Code => 1.0,
        MobileTab::Machines => 2.0,
        MobileTab::Agent => match last_main {
            MainTab::Inbox => 0.0,
            MainTab::Code => 1.0,
            MainTab::Machines => 2.0,
        },
    };
    idx * tabbar_pill_width(track_w)
}

/// Decides whether a released drawer drag should settle open or closed.
pub fn drawer_should_settle_open(
    from_open: bool,
    x: f32,
    velocity_x: f32,
    cancelled: bool,
) -> bool {
    if cancelled {
        return from_open;
    }
    let clamped = x.clamp(0.0, DRAWER_W);
    if from_open {
        let dragged_closed = DRAWER_W - clamped;
        !(dragged_closed > DRAWER_SWIPE_DISTANCE
            || (velocity_x < -DRAWER_SWIPE_VELOCITY && dragged_closed > 12.0))
    } else {
        clamped > DRAWER_SWIPE_DISTANCE || (velocity_x > DRAWER_SWIPE_VELOCITY && clamped > 12.0)
    }
}

/// Returns the spring initial velocity (points/s) for settling `drawer_x` to
/// `target` without adding invisible overshoot past the clamped bounds.
pub fn drawer_spring_velocity(x: f32, target: f32, velocity_x: f32) -> f32 {
    if !velocity_x.is_finite() {
        return 0.0;
    }
    if target >= DRAWER_W && x >= DRAWER_W {
        return 0.0;
    }
    if target <= 0.0 && x <= 0.0 {
        return 0.0;
    }
    velocity_x.clamp(-DRAWER_MAX_SPRING_VELOCITY, DRAWER_MAX_SPRING_VELOCITY)
}

fn animate_drawer_to(
    state: &AppState,
    anim: Anim,
    is_open: bool,
    mode: crate::models::MotionMode,
    velocity: Option<f32>,
) {
    let target = if is_open { DRAWER_W } else { 0.0 };
    if motion_enabled(mode) {
        let end = anim
            .drawer_x
            .spring(target, spring_with_velocity(mode, "liquid", velocity));
        if is_open {
            spawn(async move {
                if !anim.drawer_keep_mounted.get_untracked() {
                    anim.drawer_keep_mounted.set(true);
                }
            });
        } else {
            let st = state.clone();
            spawn(async move {
                if end.await && !st.drawer_open.get_untracked() {
                    anim.drawer_keep_mounted.set(false);
                }
            });
        }
    } else {
        anim.drawer_x.set(target);
        spawn(async move {
            anim.drawer_keep_mounted.set(is_open);
        });
    }
}

/// Settles the left session drawer after a native pan ends, carrying gesture
/// velocity into the spring without restarting the animation on state flip.
pub fn settle_drawer(
    state: &AppState,
    anim: Anim,
    open: bool,
    current_x: f32,
    velocity_x: f32,
) {
    let target = if open { DRAWER_W } else { 0.0 };
    let vx = drawer_spring_velocity(current_x, target, velocity_x);
    let was_open = state.drawer_open.get_untracked();
    if open != was_open {
        let next_tok = anim.drawer_gesture_seq.get_untracked().wrapping_add(1);
        anim.drawer_gesture_seq.set(next_tok);
        anim.drawer_gesture_vel.set(Some((next_tok, open, vx)));
        state.drawer_open.set(open);
    } else {
        let mode = state.motion_mode.get_untracked();
        animate_drawer_to(state, anim, open, mode, Some(vx));
    }
}

pub fn detail_drawer_width() -> f32 {
    (window().width.0 * 0.94).clamp(320.0, 520.0)
}

/// Decides whether a released right-drawer drag should settle open or closed.
///
/// `x` is the panel's rightward offset from its fully open position (`0.0` =
/// open, `width` = closed), matching native `pan_values` `+translation.x`.
pub fn detail_should_settle_open(
    from_open: bool,
    x: f32,
    width: f32,
    velocity_x: f32,
    cancelled: bool,
) -> bool {
    if cancelled {
        return from_open;
    }
    let w = width.max(1.0);
    let clamped = x.clamp(0.0, w);
    if from_open {
        let dragged_closed = clamped;
        !(dragged_closed > DRAWER_SWIPE_DISTANCE
            || (velocity_x > DRAWER_SWIPE_VELOCITY && dragged_closed > 12.0))
    } else {
        let dragged_open = w - clamped;
        dragged_open > DRAWER_SWIPE_DISTANCE
            || (velocity_x < -DRAWER_SWIPE_VELOCITY && dragged_open > 12.0)
    }
}

/// Returns the spring initial velocity for `detail_x` without overshoot past bounds.
pub fn detail_spring_velocity(x: f32, target: f32, width: f32, velocity_x: f32) -> f32 {
    if !velocity_x.is_finite() {
        return 0.0;
    }
    let w = width.max(1.0);
    if target >= w && x >= w {
        return 0.0;
    }
    if target <= 0.0 && x <= 0.0 {
        return 0.0;
    }
    velocity_x.clamp(-DRAWER_MAX_SPRING_VELOCITY, DRAWER_MAX_SPRING_VELOCITY)
}

fn animate_detail_to(
    state: &AppState,
    anim: Anim,
    is_open: bool,
    mode: crate::models::MotionMode,
    velocity: Option<f32>,
) {
    let w = detail_drawer_width();
    let target = if is_open { 0.0 } else { w };
    if motion_enabled(mode) {
        let end = anim
            .detail_x
            .spring(target, spring_with_velocity(mode, "liquid", velocity));
        if is_open {
            spawn(async move {
                if !anim.detail_keep_mounted.get_untracked() {
                    anim.detail_keep_mounted.set(true);
                }
            });
        } else {
            let st = state.clone();
            spawn(async move {
                if end.await && !st.detail_drawer_open.get_untracked() {
                    anim.detail_keep_mounted.set(false);
                }
            });
        }
    } else {
        anim.detail_x.set(target);
        spawn(async move {
            anim.detail_keep_mounted.set(is_open);
        });
    }
}

/// Settles the right detail drawer after a native pan ends.
pub fn settle_detail_drawer(
    state: &AppState,
    anim: Anim,
    open: bool,
    current_x: f32,
    width: f32,
    pan_velocity_x: f32,
) {
    let target = if open { 0.0 } else { width };
    // Right-swipe closing moves the finger right (+vx) and increases `detail_x` (0 -> width).
    let vx = detail_spring_velocity(current_x, target, width, pan_velocity_x);
    let was_open = state.detail_drawer_open.get_untracked();
    if open != was_open {
        let next_tok = anim.detail_gesture_seq.get_untracked().wrapping_add(1);
        anim.detail_gesture_seq.set(next_tok);
        anim.detail_gesture_vel.set(Some((next_tok, open, vx)));
        state.detail_drawer_open.set(open);
    } else {
        let mode = state.motion_mode.get_untracked();
        animate_detail_to(state, anim, open, mode, Some(vx));
    }
}

fn animate_to(_state: &AppState, value: &AnimatedValue, to: f32, mode: crate::models::MotionMode, kind: &str) {
    if motion_enabled(mode) {
        let _ = value.spring(to, spring_for(mode, kind));
    } else {
        value.set(to);
    }
}

fn bind_open(state: &AppState, open: Signal<bool>, value: AnimatedValue) {
    let st = state.clone();
    effect(move || {
        let is_open = open.get();
        let mode = st.motion_mode.get();
        animate_to(&st, &value, if is_open { 1.0 } else { 0.0 }, mode, "liquid");
    });
}

pub fn install(state: &AppState) -> Anim {
    let tabbar_track_w = signal(396.0);
    let side_track_w = signal(272.0);

    let anim = Anim {
        peer_x: [
            animated_value(0.0),
            animated_value(28.0),
            animated_value(28.0),
        ],
        peer_y: [animated_value(0.0), animated_value(0.0), animated_value(0.0)],
        peer_s: [animated_value(1.0), animated_value(0.97), animated_value(0.97)],
        peer_o: [animated_value(1.0), animated_value(0.0), animated_value(0.0)],
        tabbar_y: animated_value(0.0),
        tabbar_s: animated_value(1.0),
        tabbar_o: animated_value(1.0),
        archive_page: animated_value(0.0),
        agent_y: animated_value(52.0),
        agent_s: animated_value(0.95),
        agent_o: animated_value(0.0),
        agent_visible: animated_value(0.0),
        keyboard_y: animated_value(0.0),
        panel_mode: animated_value(0.0),
        aa: animated_value(0.0),
        approval: animated_value(0.0),
        code_mode: animated_value(1.0),
        drawer_x: animated_value(0.0),
        drawer_keep_mounted: signal(false),
        drawer_gesture_vel: signal(None),
        drawer_gesture_seq: signal(0),
        detail_x: animated_value(detail_drawer_width()),
        detail_keep_mounted: signal(false),
        detail_gesture_vel: signal(None),
        detail_gesture_seq: signal(0),
        add_sheet: animated_value(0.0),
        rename_sheet: animated_value(0.0),
        tab_action_sheet: animated_value(0.0),
        new_session_sheet: animated_value(0.0),
        settings_sheet: animated_value(0.0),
        model_sheet: animated_value(0.0),
        context_sheet: animated_value(0.0),
        term_compose: animated_value(0.0),
        commit_sheet: animated_value(0.0),
        regen_confirm: animated_value(0.0),
        toast: animated_value(0.0),
        tabbar_pill_x: animated_value(0.0),
        tabbar_track_w,
        side_x: [animated_value(0.0), animated_value(20.0), animated_value(20.0)],
        side_o: [animated_value(1.0), animated_value(0.0), animated_value(0.0)],
        side_pill_x: animated_value(0.0),
        side_track_w,
    };

    // Main peer tabs: parallax cross-slide among Inbox / Code / Machines, and
    // a subtle recede (translateY + scale 0.935) under the Agent zoom-rise.
    {
        let st = state.clone();
        effect(move || {
            let tab = st.active_tab.get();
            let mode = st.motion_mode.get();
            let in_agent = tab == MobileTab::Agent;
            let peer_idx = match tab {
                MobileTab::Code => 1,
                MobileTab::Machines => 2,
                _ => 0,
            };
            for (idx, peer_tab) in [
                MobileTab::Inbox,
                MobileTab::Code,
                MobileTab::Machines,
            ]
            .into_iter()
            .enumerate()
            {
                let active = tab == peer_tab;
                let (tx, ty, ts, to) = if active {
                    (0.0, 0.0, 1.0, 1.0)
                } else if in_agent {
                    (0.0, -10.0, 0.935, 0.0)
                } else {
                    let dir = if idx < peer_idx {
                        -28.0
                    } else if idx > peer_idx {
                        28.0
                    } else {
                        0.0
                    };
                    (dir, 0.0, 0.97, 0.0)
                };
                animate_to(&st, &anim.peer_x[idx], tx, mode, "gentle");
                animate_to(&st, &anim.peer_y[idx], ty, mode, "gentle");
                animate_to(&st, &anim.peer_s[idx], ts, mode, "gentle");
                animate_to(&st, &anim.peer_o[idx], to, mode, "gentle");
            }
        });
    }

    // Tab bar drops/fades away while entering the Agent focus view or the
    // dedicated Inbox archive subpage.
    {
        let st = state.clone();
        effect(move || {
            let tab = st.active_tab.get();
            let hide_tabbar = tab == MobileTab::Agent
                || (tab == MobileTab::Inbox && st.inbox_more_open.get());
            let mode = st.motion_mode.get();
            animate_to(
                &st,
                &anim.tabbar_y,
                if hide_tabbar { 96.0 } else { 0.0 },
                mode,
                "gentle",
            );
            animate_to(
                &st,
                &anim.tabbar_s,
                if hide_tabbar { 0.92 } else { 1.0 },
                mode,
                "gentle",
            );
            animate_to(
                &st,
                &anim.tabbar_o,
                if hide_tabbar { 0.0 } else { 1.0 },
                mode,
                "gentle",
            );
        });
    }

    // Hero zoom-rise focus layer for Chat / Terminal.
    {
        let st = state.clone();
        effect(move || {
            let in_agent = st.active_tab.get() == MobileTab::Agent;
            let mode = st.motion_mode.get();
            animate_to(
                &st,
                &anim.agent_y,
                if in_agent { 0.0 } else { 52.0 },
                mode,
                "gentle",
            );
            animate_to(
                &st,
                &anim.agent_s,
                if in_agent { 1.0 } else { 0.95 },
                mode,
                "gentle",
            );
            animate_to(
                &st,
                &anim.agent_o,
                if in_agent { 1.0 } else { 0.0 },
                mode,
                "gentle",
            );
        });
    }

    // Native UI-thread keyboard avoidance for the Terminal KeyStrip dock: when
    // the platform delivers a target height with `keyboard_duration() > 0`,
    // animate smoothly on the UI thread; when Android `WindowInsetsAnimation`
    // streams per-frame heights (`duration == 0`), track each frame via GPU
    // transform with zero Taffy layout passes. The Chat transcript/dock use
    // the live keyboard lift in flex layout instead.
    {
        let st = state.clone();
        effect(move || {
            let active = st.active_tab.get() == MobileTab::Agent || window().width.0 >= 700.0;
            let target = if active {
                -crate::theme::keyboard_lift(keyboard_height().0, safe_area().bottom.0)
            } else {
                0.0
            };
            let dur = keyboard_duration();
            let mode = st.motion_mode.get();
            if motion_enabled(mode) && dur > 1.0 {
                let _ = anim.keyboard_y.timing(target, dur, Easing::EaseOut);
            } else {
                anim.keyboard_y.set(target);
            }
        });
    }

    // AgentPanel top/bottom chrome staggered arrival.
    {
        let st = state.clone();
        effect(move || {
            let tablet = window().width.0 >= 700.0;
            let visible = tablet || st.active_tab.get() == MobileTab::Agent;
            let mode = st.motion_mode.get();
            animate_to(
                &st,
                &anim.agent_visible,
                if visible { 1.0 } else { 0.0 },
                mode,
                "gentle",
            );
        });
    }

    // Chat <-> Terminal cross-slide and the Aa font pill reveal.
    {
        let st = state.clone();
        effect(move || {
            let terminal = st.panel_mode.get() == PanelMode::Terminal;
            let mode = st.motion_mode.get();
            animate_to(
                &st,
                &anim.panel_mode,
                if terminal { 1.0 } else { 0.0 },
                mode,
                "liquid",
            );
            animate_to(
                &st,
                &anim.aa,
                if terminal { 1.0 } else { 0.0 },
                mode,
                "snappy",
            );
        });
    }

    // Floating ApprovalBar appears above ComposeBar without moving it.
    {
        let st = state.clone();
        effect(move || {
            let show = st.panel_mode.get() == PanelMode::Chat
                && st
                    .active_agent
                    .get()
                    .is_some_and(|a| a.status == crate::models::AgentStatus::Blocked && a.blocked_prompt.is_some());
            let mode = st.motion_mode.get();
            animate_to(
                &st,
                &anim.approval,
                if show { 1.0 } else { 0.0 },
                mode,
                "liquid",
            );
        });
    }

    // Code [Files | Diff] panes cross-slide.
    {
        let st = state.clone();
        effect(move || {
            let diff = st.code_mode.get() == CodeMode::Diff;
            let mode = st.motion_mode.get();
            animate_to(
                &st,
                &anim.code_mode,
                if diff { 1.0 } else { 0.0 },
                mode,
                "liquid",
            );
        });
    }

    // Overlays: left drawer + right detail drawer + four sheets + toast.
    {
        let st = state.clone();
        let last_consumed = Rc::new(Cell::new(0u64));
        effect(move || {
            let is_open = st.drawer_open.get();
            let mode = st.motion_mode.get();
            let vel = anim
                .drawer_gesture_vel
                .get_untracked()
                .and_then(|(tok, target_open, vx)| {
                    if tok != last_consumed.get() && target_open == is_open {
                        last_consumed.set(tok);
                        Some(vx)
                    } else {
                        None
                    }
                });
            animate_drawer_to(&st, anim, is_open, mode, vel);
        });
    }
    {
        let st = state.clone();
        let last_consumed = Rc::new(Cell::new(0u64));
        effect(move || {
            let is_open = st.detail_drawer_open.get();
            let mode = st.motion_mode.get();
            let vel = anim
                .detail_gesture_vel
                .get_untracked()
                .and_then(|(tok, target_open, vx)| {
                    if tok != last_consumed.get() && target_open == is_open {
                        last_consumed.set(tok);
                        Some(vx)
                    } else {
                        None
                    }
                });
            animate_detail_to(&st, anim, is_open, mode, vel);
        });
    }
    bind_open(state, state.inbox_more_open, anim.archive_page);
    bind_open(state, state.add_host_open, anim.add_sheet);
    bind_open(state, state.rename_host_open, anim.rename_sheet);
    bind_open(state, state.tab_action_open, anim.tab_action_sheet);
    bind_open(state, state.new_session_open, anim.new_session_sheet);
    bind_open(state, state.settings_open, anim.settings_sheet);
    bind_open(state, state.model_switch_open, anim.model_sheet);
    bind_open(state, state.context_sheet_open, anim.context_sheet);
    bind_open(state, state.terminal_compose_open, anim.term_compose);
    bind_open(state, state.commit_open, anim.commit_sheet);
    bind_open(state, state.regen_key_confirm_open, anim.regen_confirm);
    {
        let st = state.clone();
        effect(move || {
            let show = st.toast_msg.with(Option::is_some);
            let mode = st.motion_mode.get();
            animate_to(
                &st,
                &anim.toast,
                if show { 1.0 } else { 0.0 },
                mode,
                "liquid",
            );
        });
    }

    // Floating tab bar sliding lens capsule (3 top-level tabs: Inbox / Code / Machines).
    {
        let st = state.clone();
        effect(move || {
            let tab = st.active_tab.get();
            let last_main = st.last_main_tab.get();
            let track = anim.tabbar_track_w.get();
            let mode = st.motion_mode.get();
            let target_x = tabbar_pill_offset(tab, last_main, track);
            animate_to(&st, &anim.tabbar_pill_x, target_x, mode, "liquid");
        });
    }

    // Tablet sidebar cross-slide + bottom lens.
    {
        let st = state.clone();
        effect(move || {
            let tab = st.active_tab.get();
            let last_main = st.last_main_tab.get();
            let track = anim.side_track_w.get();
            let mode = st.motion_mode.get();
            let effective = match tab {
                MobileTab::Agent => last_main,
                MobileTab::Code => MainTab::Code,
                MobileTab::Machines => MainTab::Machines,
                MobileTab::Inbox => MainTab::Inbox,
            };
            let side_idx = match effective {
                MainTab::Inbox => 0usize,
                MainTab::Code => 1usize,
                MainTab::Machines => 2usize,
            };
            for idx in 0..3usize {
                let active = idx == side_idx;
                let x = if active {
                    0.0
                } else if idx < side_idx {
                    -20.0
                } else {
                    20.0
                };
                animate_to(&st, &anim.side_x[idx], x, mode, "liquid");
                animate_to(
                    &st,
                    &anim.side_o[idx],
                    if active { 1.0 } else { 0.0 },
                    mode,
                    "liquid",
                );
            }
            let pill_w = ((track - 4.0) / 3.0).max(48.0);
            animate_to(
                &st,
                &anim.side_pill_x,
                side_idx as f32 * pill_w,
                mode,
                "liquid",
            );
        });
    }

    anim
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawer_settle_thresholds_are_symmetric() {
        assert!(!drawer_should_settle_open(false, 40.0, 0.0, false));
        assert!(drawer_should_settle_open(false, 80.0, 0.0, false));
        assert!(drawer_should_settle_open(false, 24.0, 400.0, false));
        assert!(!drawer_should_settle_open(false, 6.0, 400.0, false));
        assert!(!drawer_should_settle_open(false, 180.0, 800.0, true));

        assert!(drawer_should_settle_open(true, DRAWER_W - 40.0, 0.0, false));
        assert!(!drawer_should_settle_open(true, DRAWER_W - 80.0, 0.0, false));
        assert!(!drawer_should_settle_open(true, DRAWER_W - 24.0, -400.0, false));
        assert!(drawer_should_settle_open(true, DRAWER_W - 6.0, -400.0, false));
        assert!(drawer_should_settle_open(true, 100.0, -800.0, true));
    }

    #[test]
    fn drawer_spring_velocity_clamps_and_avoids_bound_overshoot() {
        assert_eq!(drawer_spring_velocity(120.0, DRAWER_W, 900.0), 900.0);
        assert_eq!(drawer_spring_velocity(120.0, DRAWER_W, 9000.0), 2400.0);
        assert_eq!(drawer_spring_velocity(120.0, 0.0, -9000.0), -2400.0);
        assert_eq!(drawer_spring_velocity(DRAWER_W + 20.0, DRAWER_W, 900.0), 0.0);
        assert_eq!(drawer_spring_velocity(-20.0, 0.0, -900.0), 0.0);
        assert_eq!(drawer_spring_velocity(100.0, DRAWER_W, f32::NAN), 0.0);
    }

    #[test]
    fn detail_drawer_settle_and_velocity_bounds() {
        let w = 380.0;
        // `x` is rightward offset from open (`0.0` = open, `w` = closed).
        assert!(detail_should_settle_open(true, 40.0, w, 0.0, false));
        assert!(!detail_should_settle_open(true, 90.0, w, 0.0, false));
        assert!(!detail_should_settle_open(true, 20.0, w, 400.0, false));
        assert!(detail_should_settle_open(true, 100.0, w, 800.0, true));
        assert!(detail_should_settle_open(false, w - 90.0, w, 0.0, false));
        assert!(!detail_should_settle_open(false, w - 40.0, w, 0.0, false));
        assert_eq!(detail_spring_velocity(w + 10.0, w, w, 600.0), 0.0);
        assert_eq!(detail_spring_velocity(-5.0, 0.0, w, -600.0), 0.0);
    }

    #[test]
    fn tabbar_pill_tracks_three_main_tabs_and_holds_position_in_agent() {
        let track_w = 368.0; // (368 - 8) / 3 = 120
        assert_eq!(tabbar_pill_width(track_w), 120.0);
        assert_eq!(tabbar_pill_offset(MobileTab::Inbox, MainTab::Inbox, track_w), 0.0);
        assert_eq!(tabbar_pill_offset(MobileTab::Code, MainTab::Code, track_w), 120.0);
        assert_eq!(
            tabbar_pill_offset(MobileTab::Machines, MainTab::Machines, track_w),
            240.0
        );
        // Entering the full-screen Agent view keeps the sliding lens anchored on
        // the tab it came from while the tab bar fades out.
        assert_eq!(
            tabbar_pill_offset(MobileTab::Agent, MainTab::Machines, track_w),
            240.0
        );
        assert_eq!(
            tabbar_pill_offset(MobileTab::Agent, MainTab::Code, track_w),
            120.0
        );
    }
}
