//! Native Liquid Glass motion drivers: every transition is an `AnimatedValue`
//! driven by the shared spring tokens (`liquid_spring` / `snappy_spring` /
//! `gentle_spring`) through `motion_enabled` / `spring_for`.

use nsh_core::prelude::*;

use crate::models::{CodeMode, MobileTab, PanelMode};
use crate::state::AppState;
use crate::theme::{motion_enabled, spring_for};

#[derive(Clone, Copy)]
pub struct Anim {
    pub peer_x: [AnimatedValue; 3],
    pub peer_y: [AnimatedValue; 3],
    pub peer_s: [AnimatedValue; 3],
    pub peer_o: [AnimatedValue; 3],

    pub tabbar_y: AnimatedValue,
    pub tabbar_s: AnimatedValue,
    pub tabbar_o: AnimatedValue,

    pub agent_y: AnimatedValue,
    pub agent_s: AnimatedValue,
    pub agent_o: AnimatedValue,
    pub agent_visible: AnimatedValue,

    /// 0 = chat, 1 = terminal.
    pub panel_mode: AnimatedValue,
    /// 0 = chat, 1 = terminal (Aa button reveal).
    pub aa: AnimatedValue,
    pub approval: AnimatedValue,
    /// 0 = Files, 1 = Diff.
    pub code_mode: AnimatedValue,

    pub drawer: AnimatedValue,
    pub detail_drawer: AnimatedValue,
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
        agent_y: animated_value(52.0),
        agent_s: animated_value(0.95),
        agent_o: animated_value(0.0),
        agent_visible: animated_value(0.0),
        panel_mode: animated_value(0.0),
        aa: animated_value(0.0),
        approval: animated_value(0.0),
        code_mode: animated_value(1.0),
        drawer: animated_value(0.0),
        detail_drawer: animated_value(0.0),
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

    // Tab bar drops/fades away while entering the Agent focus view.
    {
        let st = state.clone();
        effect(move || {
            let in_agent = st.active_tab.get() == MobileTab::Agent;
            let mode = st.motion_mode.get();
            animate_to(
                &st,
                &anim.tabbar_y,
                if in_agent { 96.0 } else { 0.0 },
                mode,
                "gentle",
            );
            animate_to(
                &st,
                &anim.tabbar_s,
                if in_agent { 0.92 } else { 1.0 },
                mode,
                "gentle",
            );
            animate_to(
                &st,
                &anim.tabbar_o,
                if in_agent { 0.0 } else { 1.0 },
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
    bind_open(state, state.drawer_open, anim.drawer);
    bind_open(state, state.detail_drawer_open, anim.detail_drawer);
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

    // Floating tab bar sliding lens capsule.
    {
        let st = state.clone();
        effect(move || {
            let tab = st.active_tab.get();
            let track = anim.tabbar_track_w.get();
            let mode = st.motion_mode.get();
            let idx = match tab {
                MobileTab::Inbox => 0.0,
                MobileTab::Agent => 1.0,
                MobileTab::Code => 2.0,
                MobileTab::Machines => 3.0,
            };
            let pill_w = ((track - 8.0) / 4.0).max(60.0);
            animate_to(&st, &anim.tabbar_pill_x, idx * pill_w, mode, "liquid");
        });
    }

    // Tablet sidebar cross-slide + bottom lens.
    {
        let st = state.clone();
        effect(move || {
            let tab = st.active_tab.get();
            let track = anim.side_track_w.get();
            let mode = st.motion_mode.get();
            let side_idx = match tab {
                MobileTab::Code => 1usize,
                MobileTab::Machines => 2usize,
                _ => 0usize,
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
