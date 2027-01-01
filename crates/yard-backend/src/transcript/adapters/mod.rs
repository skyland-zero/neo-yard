//! Per-agent transcript adapters and static runtime dispatch.

pub(crate) mod agy;
pub(crate) mod claude;
pub(crate) mod codex;
pub(crate) mod opencode;
pub(crate) mod pi;

use std::path::Path;

use serde_json::Value;
use yard_core::{TranscriptCursor, TranscriptSource, TranscriptTailResult};

use super::types::{ItemDraft, JsonlAdapter, RecordCtx};
use agy::{AgyAdapter, AgyState};
use claude::{ClaudeAdapter, ClaudeState};
use codex::{CodexAdapter, CodexState};
use pi::{PiAdapter, PiState};

pub(crate) enum SourceRuntime {
    Claude(ClaudeAdapter, ClaudeState),
    Codex(CodexAdapter, CodexState),
    Pi(PiAdapter, PiState),
    Agy(AgyAdapter, AgyState),
}

impl SourceRuntime {
    pub(crate) fn new(source: TranscriptSource) -> Option<Self> {
        match source {
            TranscriptSource::Claude => Some(Self::Claude(ClaudeAdapter, ClaudeState::default())),
            TranscriptSource::Codex => Some(Self::Codex(CodexAdapter, CodexState::default())),
            TranscriptSource::Pi => Some(Self::Pi(PiAdapter, PiState::default())),
            TranscriptSource::Antigravity => Some(Self::Agy(AgyAdapter, AgyState::default())),
            TranscriptSource::OpenCode | TranscriptSource::Unknown => None,
        }
    }

    pub(crate) fn parse_record(
        &mut self,
        value: &Value,
        ctx: &mut RecordCtx<'_>,
    ) -> Vec<ItemDraft> {
        match self {
            Self::Claude(adapter, state) => adapter.parse_record(value, ctx, state),
            Self::Codex(adapter, state) => adapter.parse_record(value, ctx, state),
            Self::Pi(adapter, state) => adapter.parse_record(value, ctx, state),
            Self::Agy(adapter, state) => adapter.parse_record(value, ctx, state),
        }
    }

    pub(crate) fn restore_state(&mut self, path: &Path, path_label: &str, offset: u64) {
        match self {
            Self::Claude(adapter, state) => adapter.restore_state(path, path_label, offset, state),
            Self::Codex(adapter, state) => adapter.restore_state(path, path_label, offset, state),
            Self::Pi(adapter, state) => adapter.restore_state(path, path_label, offset, state),
            Self::Agy(adapter, state) => adapter.restore_state(path, path_label, offset, state),
        }
    }

    pub(crate) fn needs_restore(&self) -> bool {
        match self {
            Self::Claude(adapter, state) => adapter.needs_restore(state),
            Self::Codex(adapter, state) => adapter.needs_restore(state),
            Self::Pi(adapter, state) => adapter.needs_restore(state),
            Self::Agy(adapter, state) => adapter.needs_restore(state),
        }
    }
}

pub(crate) fn source_from_path(path: &Path) -> TranscriptSource {
    let full = path.to_string_lossy().replace('\\', "/");
    if full.starts_with(opencode::OPENCODE_DB_PREFIX) {
        TranscriptSource::OpenCode
    } else if full.contains("/.claude/") {
        TranscriptSource::Claude
    } else if full.contains("/.codex/") || codex::is_codex_rollout_file(path) {
        TranscriptSource::Codex
    } else if full.contains("/.pi/agent/sessions/") || full.contains("/pi/agent/sessions/") {
        TranscriptSource::Pi
    } else if full.contains("/.gemini/antigravity-cli/brain/")
        || full.contains("/.gemini/antigravity/brain/")
    {
        TranscriptSource::Antigravity
    } else {
        TranscriptSource::Unknown
    }
}

pub(crate) fn detect_record_source(value: &Value) -> Option<TranscriptSource> {
    let typ = value.get("type").and_then(Value::as_str).unwrap_or("");
    if typ == "session" && value.get("cwd").is_some() && value.get("version").is_some() {
        return Some(TranscriptSource::Pi);
    }
    if matches!(typ, "model_change" | "thinking_level_change") {
        return Some(TranscriptSource::Pi);
    }
    if typ == "message"
        && matches!(
            value.pointer("/message/role").and_then(Value::as_str),
            Some("toolResult" | "system" | "user" | "assistant")
        )
        && value.get("role").is_none()
    {
        return Some(TranscriptSource::Pi);
    }
    if value.get("step_index").is_some()
        && value.get("source").is_some()
        && matches!(
            typ,
            "USER_INPUT"
                | "PLANNER_RESPONSE"
                | "GENERIC"
                | "ERROR_MESSAGE"
                | "CHECKPOINT"
                | "SYSTEM_MESSAGE"
        )
    {
        return Some(TranscriptSource::Antigravity);
    }
    if matches!(
        typ,
        "session_meta" | "response_item" | "event_msg" | "turn_context"
    ) {
        return Some(TranscriptSource::Codex);
    }
    if typ == "message" && value.get("role").is_some() && value.get("content").is_some() {
        return Some(TranscriptSource::Codex);
    }
    if matches!(
        typ,
        "function_call"
            | "custom_tool_call"
            | "function_call_output"
            | "custom_tool_call_output"
            | "reasoning"
    ) {
        return Some(TranscriptSource::Codex);
    }
    if matches!(typ, "user" | "assistant" | "system") {
        return Some(TranscriptSource::Claude);
    }
    if value.get("payload").is_some() {
        return Some(TranscriptSource::Codex);
    }
    if value
        .pointer("/message/role")
        .and_then(Value::as_str)
        .is_some()
    {
        return Some(TranscriptSource::Claude);
    }
    None
}

pub(crate) fn tail_opencode_virtual(
    path: &str,
    cursor: Option<&TranscriptCursor>,
    max_items: usize,
) -> Option<Result<TranscriptTailResult, String>> {
    let (db_path, session_id) = opencode::parse_opencode_virtual_path(path)?;
    Some(opencode::tail_opencode_db(
        path, db_path, session_id, cursor, max_items,
    ))
}
