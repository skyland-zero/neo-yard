//! Shared transcript parser types and the thin adapter contract.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;
use yard_core::{ChatItemKind, ContextUsage, TranscriptCandidate};

pub(crate) type CandidateMap = HashMap<String, TranscriptCandidate>;

pub(crate) struct ItemDraft {
    pub(crate) id: String,
    pub(crate) ts_ms: Option<u64>,
    pub(crate) kind: ChatItemKind,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ToolMeta {
    pub(crate) name: String,
    pub(crate) summary: String,
    pub(crate) input_preview: Option<String>,
    pub(crate) file_path: Option<String>,
    pub(crate) diff_stats: Option<(u32, u32)>,
    pub(crate) diff: Option<String>,
}

/// Parser state shared by every source (currently only the latest observed
/// context usage).
#[derive(Default)]
pub(crate) struct CommonState {
    pub(crate) latest_usage: Option<ContextUsage>,
}

/// Per-record context passed to an adapter's `parse_record`.
pub(crate) struct RecordCtx<'a> {
    pub(crate) seed: &'a str,
    pub(crate) ts_ms: Option<u64>,
    pub(crate) common: &'a mut CommonState,
}

/// Paths discovered once per candidate scan and handed to each adapter.
pub(crate) struct DiscoveryCtx<'a> {
    pub(crate) cwd: &'a str,
    pub(crate) app_hint: Option<&'a str>,
    pub(crate) pid_hint: Option<u32>,
    pub(crate) start_ts_ms: Option<u64>,
    pub(crate) claude_projects: Option<&'a Path>,
    pub(crate) codex_sessions: Option<&'a Path>,
    pub(crate) pi_sessions: Option<&'a Path>,
    pub(crate) agy_roots: &'a [PathBuf],
    pub(crate) opencode_db: Option<&'a Path>,
}

/// Thin per-agent JSONL adapter. Common tail/cursor/discovery logic lives in
/// the shared modules; adapters only translate their own record format.
pub(crate) trait JsonlAdapter {
    type State: Default;

    fn collect_candidates(&self, ctx: &DiscoveryCtx<'_>, out: &mut CandidateMap);

    fn parse_record(
        &self,
        value: &Value,
        ctx: &mut RecordCtx<'_>,
        state: &mut Self::State,
    ) -> Vec<ItemDraft>;

    /// Optional hook to reconstruct cross-chunk parser state when a tail
    /// starts mid-stream (used by Antigravity's pending tool queue).
    fn restore_state(
        &self,
        _path: &Path,
        _path_label: &str,
        _offset: u64,
        _state: &mut Self::State,
    ) {
    }

    fn needs_restore(&self, _state: &Self::State) -> bool {
        false
    }
}
