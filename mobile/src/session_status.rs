//! Session display-state resolver shared by the Agent panel, Inbox cards,
//! drawer, top bar and compose bar.
//!
//! Connection / sync states take priority over the last-known agent status:
//! while reconnecting or showing an offline cache we cannot know whether the
//! agent is actually working, so `Working` only appears once the session is
//! connected and its transcript is attached.

use crate::models::{
    AgentSession, AgentStatus, Machine, PanelMode, SessionDisplayState, TerminalStatus,
    TranscriptStatus,
};
use crate::state::AppState;

pub fn machine_for_agent<'a>(
    machines: &'a [Machine],
    agent: &AgentSession,
) -> Option<&'a Machine> {
    agent
        .machine_id
        .as_deref()
        .and_then(|id| machines.iter().find(|m| m.id == id))
}

pub fn resolve(agent: &AgentSession, machine: Option<&Machine>) -> SessionDisplayState {
    if !agent.is_live {
        return SessionDisplayState::from_agent_status(agent.status);
    }
    let host = machine.map(|m| m.name.clone()).unwrap_or_default();
    let machine_id = machine.map(|m| m.id.clone()).unwrap_or_default();
    if let Some(m) = machine {
        if m.connecting {
            return SessionDisplayState::Reconnecting {
                machine_id,
                host: m.name.clone(),
            };
        }
    }
    // Offline machines always show their cached sessions read-only, whether
    // or not the per-session `stale` flag was set (matches `resolve_summary`).
    if let Some(m) = machine {
        if !m.online {
            return SessionDisplayState::OfflineCached {
                machine_id,
                host: m.name.clone(),
                error: m.last_error.clone(),
            };
        }
    }
    if agent.stale {
        return SessionDisplayState::Reconnecting { machine_id, host };
    }
    if !agent.cache_hydrated {
        return SessionDisplayState::LoadingCache;
    }
    match &agent.transcript_status {
        // A session that has not attempted transcript matching yet is a
        // normal live session: show its real agent status instead of a
        // perpetual spinner.
        TranscriptStatus::Pending => SessionDisplayState::from_agent_status(agent.status),
        TranscriptStatus::Found => SessionDisplayState::from_agent_status(agent.status),
        // Agents such as `pi` do not create their `.jsonl` file until the
        // first message is sent. Only spin the "waiting for transcript"
        // capsule while the agent is actually working/blocked; an idle
        // session with no transcript yet should look like a normal empty
        // session instead of a perpetual sync spinner.
        TranscriptStatus::Waiting => match agent.status {
            AgentStatus::Working | AgentStatus::Blocked => {
                SessionDisplayState::WaitingTranscript
            }
            _ => SessionDisplayState::from_agent_status(agent.status),
        },
        TranscriptStatus::Unavailable(err) => SessionDisplayState::TranscriptError {
            title: "远端 yard-agent 不可用".to_owned(),
            detail: format!(
                "{} · 自动重试中，已降级读取终端实时文本。",
                short_reason(err)
            ),
        },
        TranscriptStatus::TransportLost(_) => {
            SessionDisplayState::Reconnecting { machine_id, host }
        }
        TranscriptStatus::ReadFailed(err) => SessionDisplayState::TranscriptError {
            title: "读取对话日志失败，重试中".to_owned(),
            detail: format!("已保留上次同步的内容 · {}", short_reason(err)),
        },
    }
}

/// Compact status for list surfaces (Inbox cards, session drawer, section
/// headers). Connection state still wins, but per-session transcript sync
/// states (pending/waiting/read errors) never turn an old session into a
/// perpetual spinner — only an actually Working agent spins.
pub fn resolve_summary(agent: &AgentSession, machine: Option<&Machine>) -> SessionDisplayState {
    if !agent.is_live {
        return SessionDisplayState::from_agent_status(agent.status);
    }
    let host = machine.map(|m| m.name.clone()).unwrap_or_default();
    let machine_id = machine.map(|m| m.id.clone()).unwrap_or_default();
    if let Some(m) = machine {
        if m.connecting {
            return SessionDisplayState::Reconnecting {
                machine_id,
                host: m.name.clone(),
            };
        }
        if !m.online {
            return SessionDisplayState::OfflineCached {
                machine_id,
                host: m.name.clone(),
                error: m.last_error.clone(),
            };
        }
    }
    if agent.stale {
        return SessionDisplayState::Reconnecting { machine_id, host };
    }
    SessionDisplayState::from_agent_status(agent.status)
}

/// Reactive read of the currently active session's display state.
pub fn active_session_display(state: &AppState) -> Option<SessionDisplayState> {
    let agent = state.active_agent.get()?;
    let machines = state.machines.get();
    let machine = machine_for_agent(&machines, &agent);
    Some(resolve(&agent, machine))
}

/// Resolves the single status shown in the docked capsule for `mode`.
/// In Terminal mode, `TerminalStatus::Reconnecting` surfaces here so there is
/// no separate floating pill at the top of the terminal, while Chat-only
/// transcript sync errors stay hidden.
pub fn active_dock_display(state: &AppState, mode: PanelMode) -> Option<SessionDisplayState> {
    let agent = state.active_agent.get()?;
    let machines = state.machines.get();
    let machine = machine_for_agent(&machines, &agent);
    let display = resolve(&agent, machine);
    match mode {
        PanelMode::Chat => {
            let connection_state = matches!(
                display,
                SessionDisplayState::Reconnecting { .. }
                    | SessionDisplayState::OfflineCached { .. }
                    | SessionDisplayState::LoadingCache
            );
            // A blocked approval prompt only replaces the normal agent status;
            // it must never hide an offline/reconnecting capsule (which also
            // carries the reconnect action).
            if !connection_state
                && agent.status == crate::models::AgentStatus::Blocked
                && agent.blocked_prompt.is_some()
            {
                None
            } else if !connection_state
                && !matches!(
                    display,
                    SessionDisplayState::WaitingTranscript
                        | SessionDisplayState::TranscriptError { .. }
                )
                && state.is_chat_syncing(&agent.id)
            {
                Some(SessionDisplayState::SyncingChat)
            } else {
                Some(display)
            }
        }
        PanelMode::Terminal => {
            if matches!(display, SessionDisplayState::OfflineCached { .. }) {
                return Some(display);
            }
            if agent.is_live && matches!(state.terminal_status.get(), TerminalStatus::Reconnecting)
            {
                let machine_id = machine.map(|m| m.id.clone()).unwrap_or_default();
                let host = machine.map(|m| m.name.clone()).unwrap_or_default();
                return Some(SessionDisplayState::Reconnecting { machine_id, host });
            }
            if matches!(
                display,
                SessionDisplayState::WaitingTranscript
                    | SessionDisplayState::TranscriptError { .. }
            ) {
                None
            } else {
                Some(display)
            }
        }
    }
}

pub fn short_reason(err: &str) -> String {
    let trimmed = err.trim();
    let mut out: String = trimmed.chars().take(120).collect();
    if trimmed.chars().count() > 120 {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{AgentStatus, initial_agents, initial_machines};

    fn sample() -> (AgentSession, Machine) {
        let mut agent = initial_agents().into_iter().next().expect("agent");
        let mut machine = initial_machines().into_iter().next().expect("machine");
        agent.is_live = true;
        agent.cache_hydrated = true;
        agent.stale = false;
        agent.status = AgentStatus::Working;
        agent.transcript_status = TranscriptStatus::Found;
        agent.machine_id = Some(machine.id.clone());
        machine.connecting = false;
        machine.online = true;
        machine.saved = true;
        machine.last_error = None;
        (agent, machine)
    }

    #[test]
    fn reconnect_and_offline_override_last_known_working_status() {
        let (mut agent, mut machine) = sample();
        machine.connecting = true;
        assert!(matches!(
            resolve(&agent, Some(&machine)),
            SessionDisplayState::Reconnecting { .. }
        ));

        machine.connecting = false;
        machine.online = false;
        agent.stale = true;
        let offline = resolve(&agent, Some(&machine));
        assert!(matches!(offline, SessionDisplayState::OfflineCached { .. }));
        assert!(offline.blocks_compose());
        assert!(offline.show_strip());

        machine.online = true;
        assert!(matches!(
            resolve(&agent, Some(&machine)),
            SessionDisplayState::Reconnecting { .. }
        ));
    }

    #[test]
    fn pending_transcript_and_unhydrated_cache_do_not_spin() {
        let (mut agent, mut machine) = sample();
        agent.transcript_status = TranscriptStatus::Pending;
        assert_eq!(resolve(&agent, Some(&machine)), SessionDisplayState::Working);

        // Stale offline cache must resolve as offline (static ring), not
        // LoadingCache spinner, even before its blob is hydrated.
        agent.stale = true;
        agent.cache_hydrated = false;
        machine.online = false;
        assert!(matches!(
            resolve(&agent, Some(&machine)),
            SessionDisplayState::OfflineCached { .. }
        ));
        assert!(matches!(
            resolve_summary(&agent, Some(&machine)),
            SessionDisplayState::OfflineCached { .. }
        ));
    }

    #[test]
    fn summary_only_spins_for_actually_working_sessions() {
        let (mut agent, machine) = sample();
        agent.cache_hydrated = false;
        agent.transcript_status = TranscriptStatus::Waiting;
        agent.status = AgentStatus::Done;
        assert_eq!(
            resolve_summary(&agent, Some(&machine)),
            SessionDisplayState::Done
        );
        agent.status = AgentStatus::Idle;
        assert_eq!(
            resolve_summary(&agent, Some(&machine)),
            SessionDisplayState::Idle
        );
        agent.status = AgentStatus::Working;
        assert_eq!(
            resolve_summary(&agent, Some(&machine)),
            SessionDisplayState::Working
        );
        agent.status = AgentStatus::Blocked;
        assert_eq!(
            resolve_summary(&agent, Some(&machine)),
            SessionDisplayState::Blocked
        );
    }

    #[test]
    fn waiting_transcript_only_spins_while_agent_is_active() {
        let (mut agent, machine) = sample();
        agent.transcript_status = TranscriptStatus::Waiting;

        agent.status = AgentStatus::Idle;
        let idle = resolve(&agent, Some(&machine));
        assert_eq!(idle, SessionDisplayState::Idle);
        assert!(!idle.show_strip());

        agent.status = AgentStatus::Done;
        assert_eq!(resolve(&agent, Some(&machine)), SessionDisplayState::Done);

        agent.status = AgentStatus::Working;
        assert_eq!(
            resolve(&agent, Some(&machine)),
            SessionDisplayState::WaitingTranscript
        );

        agent.status = AgentStatus::Blocked;
        assert_eq!(
            resolve(&agent, Some(&machine)),
            SessionDisplayState::WaitingTranscript
        );
    }

    #[test]
    fn working_only_resolves_when_connected_and_transcript_found() {
        let (mut agent, machine) = sample();
        assert_eq!(resolve(&agent, Some(&machine)), SessionDisplayState::Working);

        agent.transcript_status = TranscriptStatus::Waiting;
        assert_eq!(
            resolve(&agent, Some(&machine)),
            SessionDisplayState::WaitingTranscript
        );
        assert!(!SessionDisplayState::WaitingTranscript.blocks_compose());
        assert!(SessionDisplayState::Working.show_strip());
        assert!(SessionDisplayState::SyncingChat.show_strip());
        assert!(!SessionDisplayState::SyncingChat.blocks_compose());
        assert_eq!(
            crate::models::single_line_status_text(&SessionDisplayState::SyncingChat, None),
            "正在同步最新消息…"
        );
    }
}
