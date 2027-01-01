//! Read-only transcript discovery and incremental normalization.
//!
//! Shared tail/discovery logic lives in `tail` and `discovery`; each agent
//! format is isolated in its own adapter under `adapters/`:
//! - Claude Code (`~/.claude/projects/<encoded-cwd>/*.jsonl`)
//! - Codex CLI (`$CODEX_HOME/sessions/**/rollout-*.jsonl`)
//! - Pi (`~/.pi/agent/sessions/**/*.jsonl`)
//! - Antigravity (`~/.gemini/antigravity-cli/brain/*/.system_generated/logs/transcript.jsonl`)
//! - OpenCode v2 (`~/.local/share/opencode/opencode.db`, read-only SQLite via
//!   `python3`/`python` with no C cross-compile dependency)
//!
//! This module never writes to agent configuration or session files.

pub(crate) mod adapters;
pub(crate) mod discovery;
pub(crate) mod shared;
pub(crate) mod tail;
pub(crate) mod types;

pub use discovery::{list_candidates, match_candidates};
pub use tail::{TailState, tail_events, tail_events_with_state};

#[cfg(test)]
mod test_support;
