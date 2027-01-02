//! Codex CLI rollout transcript adapter.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use yard_core::{ChatItemKind, ContextUsage, ToolStatus, TranscriptCandidate, TranscriptSource};

use super::super::discovery::*;
use super::super::shared::*;
use super::super::types::*;

const MAX_CODEX_TOOL_CACHE: usize = 256;
const MAX_CODEX_RECENT_TEXT: usize = 4;
const MAX_CODEX_CWD_PROBES: usize = 128;

#[derive(Default)]
pub(crate) struct CodexState {
    pub(crate) tools: HashMap<String, ToolMeta>,
    pub(crate) tool_order: VecDeque<String>,
    pub(crate) recent_codex_text: Vec<u64>,
    pub(crate) last_model: Option<String>,
}

impl CodexState {
    fn remember_tool(&mut self, key: String, meta: ToolMeta) {
        if !self.tools.contains_key(&key) {
            self.tool_order.push_back(key.clone());
            while self.tool_order.len() > MAX_CODEX_TOOL_CACHE {
                if let Some(oldest) = self.tool_order.pop_front() {
                    self.tools.remove(&oldest);
                }
            }
        }
        self.tools.insert(key, meta);
    }

    /// Returns true when this text should be emitted (not an adjacent
    /// cross-channel duplicate between `response_item` and `event_msg`).
    fn is_new_codex_text(&mut self, tag: u8, text: &str) -> bool {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return true;
        }
        let fingerprint = fnv1a_tagged(tag, trimmed.as_bytes());
        if self
            .recent_codex_text
            .iter()
            .any(|seen| *seen == fingerprint)
        {
            return false;
        }
        self.recent_codex_text.push(fingerprint);
        if self.recent_codex_text.len() > MAX_CODEX_RECENT_TEXT {
            self.recent_codex_text.remove(0);
        }
        true
    }
}

pub(crate) struct CodexAdapter;

impl JsonlAdapter for CodexAdapter {
    type State = CodexState;

    fn collect_candidates(&self, ctx: &DiscoveryCtx<'_>, out: &mut CandidateMap) {
        let Some(sessions) = ctx.codex_sessions else {
            return;
        };
        let normalized_cwd = normalize_cwd(ctx.cwd);
        let mut files = Vec::new();
        let mut budget = MAX_SCAN_FILES;
        collect_codex_rollouts(sessions, 0, &mut files, &mut budget);
        let mut entries: Vec<(PathBuf, Option<u64>, u64)> = files
            .into_iter()
            .filter_map(|path| {
                let meta = fs::metadata(&path).ok()?;
                if !meta.is_file() {
                    return None;
                }
                let mtime_ms = meta.modified().ok().map(system_time_ms);
                Some((path, mtime_ms, meta.len()))
            })
            .collect();
        entries.sort_by(|a, b| b.1.unwrap_or(0).cmp(&a.1.unwrap_or(0)));
        for (idx, (path, mtime_ms, size_bytes)) in entries.into_iter().enumerate() {
            let cwd_match =
                idx < MAX_CODEX_CWD_PROBES && codex_session_cwd_matches(&path, &normalized_cwd);
            let (score, reason) = heuristic_score(
                TranscriptSource::Codex,
                mtime_ms,
                ctx.start_ts_ms,
                ctx.app_hint,
                cwd_match,
            );
            upsert_candidate(
                out,
                TranscriptCandidate {
                    path: path.to_string_lossy().into_owned(),
                    source: TranscriptSource::Codex,
                    mtime_ms,
                    session_start_ms: None,
                    score,
                    reason,
                    size_bytes,
                },
            );
        }
    }

    fn parse_record(
        &self,
        value: &Value,
        ctx: &mut RecordCtx<'_>,
        state: &mut Self::State,
    ) -> Vec<ItemDraft> {
        parse_codex_record(value, state, ctx.common, ctx.seed, ctx.ts_ms)
    }
}

pub(crate) fn is_codex_rollout_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("rollout-") && n.ends_with(".jsonl"))
}

pub(crate) fn collect_codex_rollouts(
    dir: &Path,
    depth: usize,
    out: &mut Vec<PathBuf>,
    budget: &mut usize,
) {
    if depth > 6 || *budget == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    for entry in entries {
        if *budget == 0 {
            break;
        }
        *budget = budget.saturating_sub(1);
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            collect_codex_rollouts(&path, depth + 1, out, budget);
        } else if (ft.is_file() || ft.is_symlink()) && is_codex_rollout_file(&path) {
            out.push(path);
        }
    }
}

pub(crate) fn codex_session_cwd_matches(path: &Path, normalized_cwd: &str) -> bool {
    if normalized_cwd.is_empty() {
        return false;
    }
    let Ok(Some(line)) = read_first_line_bounded(path, 64 * 1024) else {
        return false;
    };
    let Ok(value) = serde_json::from_slice::<Value>(&line) else {
        return false;
    };
    let cwd = value
        .pointer("/payload/cwd")
        .and_then(Value::as_str)
        .or_else(|| value.get("cwd").and_then(Value::as_str));
    cwd.is_some_and(|c| normalize_cwd(c) == normalized_cwd)
}

pub(crate) fn extract_codex_token_count(
    payload: &Value,
    fallback_model: Option<&str>,
    ts_ms: Option<u64>,
) -> Option<ContextUsage> {
    let info = payload.get("info")?;
    let last = info.get("last_token_usage")?;
    let total = json_u64(last, "total_tokens");
    // In Codex/OpenAI usage payloads `cached_input_tokens` is a subset of `input_tokens`.
    let used_tokens = if total > 0 {
        total
    } else {
        json_u64(last, "input_tokens").saturating_add(json_u64(last, "output_tokens"))
    };
    if used_tokens == 0 {
        return None;
    }
    let model = fallback_model
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let window_tokens = info
        .get("model_context_window")
        .and_then(Value::as_u64)
        .filter(|&w| w > 0)
        .or_else(|| infer_context_window(model.as_deref()));
    Some(ContextUsage {
        used_tokens,
        window_tokens,
        model,
        ts_ms,
    })
}

pub(crate) fn parse_maybe_json_string(value: &Value) -> Value {
    if let Some(s) = value.as_str() {
        let trimmed = s.trim();
        if (trimmed.starts_with('{') && trimmed.ends_with('}'))
            || (trimmed.starts_with('[') && trimmed.ends_with(']'))
        {
            if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                return parsed;
            }
        }
        return Value::String(s.to_owned());
    }
    value.clone()
}

pub(crate) fn normalize_codex_tool_name(raw: &str, input: &Value) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower == "apply_patch" || lower.contains("patch") || extract_patch_text(input).is_some() {
        return "Edit".to_owned();
    }
    if matches!(
        lower.as_str(),
        "shell"
            | "exec"
            | "exec_command"
            | "local_shell"
            | "local_shell_call"
            | "container.exec"
            | "bash"
    ) || lower.contains("shell")
    {
        return "Bash".to_owned();
    }
    if lower.contains("web_search") || lower == "websearch" || lower == "search" {
        return "Search".to_owned();
    }
    if lower.contains("read_file") || lower == "read" {
        return "Read".to_owned();
    }
    if lower.contains("write_file") {
        return "Write".to_owned();
    }
    raw.to_owned()
}

pub(crate) fn codex_reasoning_text(payload: &Value) -> String {
    let mut parts = Vec::new();
    let mut push_value = |value: &Value| match value {
        Value::String(s) => {
            if !s.trim().is_empty() {
                parts.push(s.clone());
            }
        }
        Value::Array(items) => {
            for item in items {
                if let Some(s) = item.as_str() {
                    if !s.trim().is_empty() {
                        parts.push(s.to_owned());
                    }
                } else if let Some(text) = item.get("text").and_then(Value::as_str) {
                    if !text.trim().is_empty() {
                        parts.push(text.to_owned());
                    }
                }
            }
        }
        Value::Object(obj) => {
            if let Some(text) = obj.get("text").and_then(Value::as_str) {
                if !text.trim().is_empty() {
                    parts.push(text.to_owned());
                }
            }
        }
        _ => {}
    };
    if let Some(summary) = payload.get("summary") {
        push_value(summary);
    }
    if let Some(content) = payload.get("content") {
        push_value(content);
    }
    if let Some(text) = payload.get("text") {
        push_value(text);
    }
    parts.join("\n").trim().to_owned()
}

pub(crate) fn parse_codex_message(
    payload: &Value,
    state: &mut CodexState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    let role = payload
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or("assistant");
    let mut texts = Vec::new();
    let mut attachments = Vec::new();
    let mut unknown_blocks = Vec::new();
    match payload.get("content") {
        Some(Value::String(text)) => texts.push(text.clone()),
        Some(Value::Array(blocks)) => {
            for block in blocks {
                match block {
                    Value::String(text) => texts.push(text.clone()),
                    _ => {
                        let block_type = block.get("type").and_then(Value::as_str).unwrap_or("");
                        match block_type {
                            "input_text" | "output_text" | "text" | "summary_text" => {
                                if let Some(text) = block.get("text").and_then(Value::as_str) {
                                    texts.push(text.to_owned());
                                }
                            }
                            "input_image" | "image" => {
                                attachments.push(describe_attachment(block, block_type));
                            }
                            _ => unknown_blocks.push(block.to_string()),
                        }
                    }
                }
            }
        }
        Some(other) => {
            let text = content_to_text(other);
            if !text.trim().is_empty() {
                texts.push(text);
            }
        }
        None => {}
    }
    let text = texts.join("\n");
    let base_id = payload
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| seed.to_owned());
    let mut drafts = Vec::new();
    match role {
        "user" => {
            if (!text.trim().is_empty() || !attachments.is_empty())
                && state.is_new_codex_text(1, &text)
            {
                drafts.push(ItemDraft {
                    id: format!("codex:msg:user:{base_id}"),
                    ts_ms,
                    kind: ChatItemKind::UserMessage {
                        text: text.trim().to_owned(),
                        attachments,
                    },
                });
            }
        }
        "assistant" => {
            if !text.trim().is_empty() && state.is_new_codex_text(2, &text) {
                drafts.push(ItemDraft {
                    id: format!("codex:msg:assistant:{base_id}"),
                    ts_ms,
                    kind: ChatItemKind::AssistantText {
                        markdown: text.trim().to_owned(),
                        streaming: false,
                    },
                });
            }
        }
        "system" | "developer" => {
            if !text.trim().is_empty() {
                drafts.push(ItemDraft {
                    id: format!("codex:sys:{base_id}"),
                    ts_ms,
                    kind: ChatItemKind::SystemNote {
                        text: text.trim().to_owned(),
                    },
                });
            }
        }
        other => {
            if !text.trim().is_empty() {
                drafts.push(ItemDraft {
                    id: format!("codex:msg:{other}:{base_id}"),
                    ts_ms,
                    kind: ChatItemKind::RawFallback {
                        text: truncate_chars(text.trim(), MAX_PREVIEW_CHARS),
                    },
                });
            }
        }
    }
    for (index, raw) in unknown_blocks.into_iter().enumerate() {
        drafts.push(ItemDraft {
            id: format!("codex:raw:{seed}:{index}"),
            ts_ms,
            kind: ChatItemKind::RawFallback {
                text: truncate_chars(&raw, MAX_PREVIEW_CHARS),
            },
        });
    }
    drafts
}

pub(crate) fn summarize_codex_input(name: &str, input: &Value, file_path: Option<&str>) -> String {
    if name == "Bash"
        && let Some(command) = extract_command_from_input(input)
    {
        return truncate_chars(command.trim(), 200);
    }
    if let Some(patch) = extract_patch_text(input)
        && let Some(path) = file_from_patch(&patch)
    {
        return truncate_chars(&path, 200);
    }
    summarize_tool_input(name, input, file_path)
}

pub(crate) fn parse_codex_tool_call(
    payload: &Value,
    state: &mut CodexState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    let payload_type = payload.get("type").and_then(Value::as_str).unwrap_or("");
    let raw_name = payload
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(match payload_type {
            "local_shell_call" => "shell",
            "web_search_call" => "web_search",
            _ => "tool",
        });
    let call_id = payload
        .get("call_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            payload
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| seed.to_owned());
    let raw_input = if let Some(args) = payload.get("arguments") {
        parse_maybe_json_string(args)
    } else if let Some(input) = payload.get("input") {
        parse_maybe_json_string(input)
    } else if payload_type == "local_shell_call" {
        payload
            .get("action")
            .cloned()
            .unwrap_or_else(|| payload.clone())
    } else {
        Value::Null
    };
    let name = normalize_codex_tool_name(raw_name, &raw_input);
    let patch_text = extract_patch_text(&raw_input);
    let file_path = patch_text
        .as_deref()
        .and_then(file_from_patch)
        .or_else(|| extract_file_path(&raw_input));
    let diff_stats = patch_text
        .as_deref()
        .and_then(diff_stats_from_patch_text)
        .or_else(|| tool_input_diff_stats(&name, &raw_input));
    let diff = patch_text
        .as_deref()
        .and_then(|s| cap_diff(s.to_owned()))
        .or_else(|| tool_input_diff(&name, &raw_input));
    let summary = if let Some(patch) = patch_text.as_deref() {
        file_from_patch(patch)
            .or_else(|| file_path.clone())
            .unwrap_or_else(|| format!("{} patch lines", patch.lines().count()))
    } else {
        summarize_codex_input(&name, &raw_input, file_path.as_deref())
    };
    let input_preview = if raw_input.is_null() {
        None
    } else {
        Some(bounded_json_preview(&raw_input, MAX_PREVIEW_CHARS))
    };
    state.remember_tool(
        call_id.clone(),
        ToolMeta {
            name: name.clone(),
            summary: summary.clone(),
            input_preview: input_preview.clone(),
            file_path: file_path.clone(),
            diff_stats,
            diff: diff.clone(),
        },
    );
    let status = if payload_type == "web_search_call" {
        ToolStatus::Done
    } else {
        ToolStatus::Running
    };
    vec![ItemDraft {
        id: format!("codex:tool:{call_id}"),
        ts_ms,
        kind: ChatItemKind::ToolCall {
            name,
            summary,
            input_preview,
            output_preview: None,
            status,
            diff_stats,
            file_path,
            diff,
        },
    }]
}

pub(crate) fn codex_output_status(payload: &Value, output: &str) -> ToolStatus {
    if let Some(status) = payload.get("status").and_then(Value::as_str)
        && matches!(
            status.to_ascii_lowercase().as_str(),
            "failed" | "error" | "cancelled" | "canceled" | "declined"
        )
    {
        return ToolStatus::Error;
    }
    if let Some(success) = payload.get("success").and_then(Value::as_bool) {
        return if success {
            ToolStatus::Done
        } else {
            ToolStatus::Error
        };
    }
    if let Some(code) = payload.get("exit_code").and_then(Value::as_i64) {
        return if code == 0 {
            ToolStatus::Done
        } else {
            ToolStatus::Error
        };
    }
    let trimmed = output.trim();
    for marker in ["Process exited with code ", "Exit code: ", "exit code "] {
        if let Some(index) = trimmed.find(marker) {
            let rest = trimmed[index + marker.len()..].trim_start();
            let mut chars = rest.chars().peekable();
            let mut num = String::new();
            if matches!(chars.peek(), Some('-')) {
                num.push(chars.next().unwrap());
            }
            num.extend(chars.take_while(|c| c.is_ascii_digit()));
            if let Ok(code) = num.parse::<i64>()
                && code != 0
            {
                return ToolStatus::Error;
            }
        }
    }
    if trimmed.starts_with("Error")
        || trimmed.starts_with("error:")
        || trimmed.contains("Failed to apply patch")
        || trimmed.contains("failed to apply patch")
        || trimmed.contains("apply_patch verification failed")
    {
        return ToolStatus::Error;
    }
    ToolStatus::Done
}

pub(crate) fn infer_tool_name_from_output(output: &str) -> Option<String> {
    if output.contains("Updated the following files:")
        || output.contains("Success. Updated")
        || output.contains("Failed to apply patch")
        || output.contains("apply_patch")
    {
        Some("Edit".to_owned())
    } else {
        None
    }
}

pub(crate) fn file_from_patch_output(output: &str) -> Option<String> {
    let mut after_header = false;
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.contains("Updated the following files") {
            after_header = true;
            continue;
        }
        if !after_header || trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("M ")
            .or_else(|| trimmed.strip_prefix("A "))
            .or_else(|| trimmed.strip_prefix("D "))
        {
            let path = rest.trim();
            if !path.is_empty() {
                return Some(path.to_owned());
            }
        }
        break;
    }
    None
}

pub(crate) fn parse_codex_tool_output(
    payload: &Value,
    state: &mut CodexState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    let call_id = payload
        .get("call_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            payload
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| seed.to_owned());
    let raw_output = payload
        .get("output")
        .or_else(|| payload.get("result"))
        .unwrap_or(&Value::Null);
    let output = content_to_text(raw_output);
    let context = state.tools.get(&call_id).cloned();
    let name = context
        .as_ref()
        .map(|c| c.name.clone())
        .filter(|s| !s.is_empty())
        .or_else(|| infer_tool_name_from_output(&output))
        .unwrap_or_else(|| "Tool".to_owned());
    let file_path = context
        .as_ref()
        .and_then(|c| c.file_path.clone())
        .or_else(|| file_from_patch_output(&output));
    let diff_stats = context.as_ref().and_then(|c| c.diff_stats);
    let diff = context.as_ref().and_then(|c| c.diff.clone());
    let status = codex_output_status(payload, &output);
    let summary = context
        .as_ref()
        .map(|c| c.summary.clone())
        .filter(|s| !s.is_empty())
        .or_else(|| file_path.clone())
        .or_else(|| first_line_preview(&output, 120))
        .unwrap_or_else(|| name.clone());
    let input_preview = context.as_ref().and_then(|c| c.input_preview.clone());
    let output_preview = if output.trim().is_empty() {
        None
    } else {
        Some(truncate_chars(output.trim(), MAX_PREVIEW_CHARS))
    };
    vec![ItemDraft {
        id: format!("codex:tool:{call_id}"),
        ts_ms,
        kind: ChatItemKind::ToolCall {
            name,
            summary,
            input_preview,
            output_preview,
            status,
            diff_stats,
            file_path,
            diff,
        },
    }]
}

pub(crate) fn diff_stats_from_change_value(change: &Value) -> Option<(u32, u32)> {
    match change {
        Value::String(text) => diff_stats_from_unified_diff(text),
        Value::Object(obj) => {
            for key in ["unified_diff", "diff", "patch"] {
                if let Some(stats) = obj
                    .get(key)
                    .and_then(Value::as_str)
                    .and_then(diff_stats_from_unified_diff)
                {
                    return Some(stats);
                }
            }
            if let Some(stats) = strings_diff_stats(obj.get("old_string"), obj.get("new_string")) {
                return Some(stats);
            }
            if let Some(stats) = strings_diff_stats(obj.get("old_content"), obj.get("new_content"))
            {
                return Some(stats);
            }
            if let Some(added) = obj
                .get("add")
                .and_then(|v| v.get("content"))
                .and_then(Value::as_str)
            {
                let lines = if added.is_empty() {
                    0
                } else {
                    added.lines().count().min(u32::MAX as usize) as u32
                };
                return Some((lines, 0));
            }
            if let Some(removed) = obj
                .get("delete")
                .and_then(|v| v.get("content"))
                .and_then(Value::as_str)
            {
                let lines = if removed.is_empty() {
                    0
                } else {
                    removed.lines().count().min(u32::MAX as usize) as u32
                };
                return Some((0, lines));
            }
            for key in ["update", "file", "value"] {
                if let Some(inner) = obj.get(key)
                    && let Some(stats) = diff_stats_from_change_value(inner)
                {
                    return Some(stats);
                }
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn codex_changes_info(
    changes: Option<&Value>,
) -> (
    Option<String>,
    Option<String>,
    Option<(u32, u32)>,
    Option<String>,
) {
    let Some(Value::Object(map)) = changes else {
        return (None, None, None, None);
    };
    if map.is_empty() {
        return (None, None, None, None);
    }
    let mut first_path = None;
    let mut added = 0u32;
    let mut removed = 0u32;
    let mut any_stats = false;
    let mut diff_chunks = Vec::new();
    for (path, change) in map {
        if first_path.is_none() {
            first_path = Some(path.clone());
        }
        if let Some((a, r)) = diff_stats_from_change_value(change) {
            added = added.saturating_add(a);
            removed = removed.saturating_add(r);
            any_stats = true;
        }
        if let Some(d) = extract_diff_from_change_value(change) {
            diff_chunks.push(d);
        }
    }
    let summary = match map.len() {
        1 => first_path.clone(),
        count => Some(format!(
            "{} ({} files)",
            first_path.clone().unwrap_or_default(),
            count
        )),
    };
    let diff = (!diff_chunks.is_empty())
        .then(|| cap_diff(diff_chunks.join("\n")))
        .flatten();
    (
        first_path,
        summary,
        any_stats.then_some((added, removed)),
        diff,
    )
}

pub(crate) fn parse_codex_patch_event(
    payload: &Value,
    state: &mut CodexState,
    seed: &str,
    ts_ms: Option<u64>,
    is_end: bool,
) -> Vec<ItemDraft> {
    let call_id = payload
        .get("call_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            payload
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| seed.to_owned());
    let changes = payload.get("changes");
    let (first_path, change_summary, change_stats, change_diff) = codex_changes_info(changes);
    let context = state.tools.get(&call_id).cloned();
    let file_path = first_path.or_else(|| context.as_ref().and_then(|c| c.file_path.clone()));
    let summary = change_summary
        .or_else(|| context.as_ref().map(|c| c.summary.clone()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if is_end {
                "patch applied".to_owned()
            } else {
                "patch".to_owned()
            }
        });
    let diff_stats = change_stats.or_else(|| context.as_ref().and_then(|c| c.diff_stats));
    let diff = change_diff.or_else(|| context.as_ref().and_then(|c| c.diff.clone()));
    if !is_end {
        state.remember_tool(
            call_id.clone(),
            ToolMeta {
                name: "Edit".to_owned(),
                summary: summary.clone(),
                input_preview: None,
                file_path: file_path.clone(),
                diff_stats,
                diff: diff.clone(),
            },
        );
        return vec![ItemDraft {
            id: format!("codex:tool:{call_id}"),
            ts_ms,
            kind: ChatItemKind::ToolCall {
                name: "Edit".to_owned(),
                summary,
                input_preview: None,
                output_preview: None,
                status: ToolStatus::Running,
                diff_stats,
                file_path,
                diff,
            },
        }];
    }
    let mut output_parts = Vec::new();
    for key in ["stdout", "stderr"] {
        if let Some(value) = payload.get(key) {
            let text = content_to_text(value);
            if !text.trim().is_empty() {
                output_parts.push(text);
            }
        }
    }
    let output = output_parts.join("\n");
    let status = codex_output_status(payload, &output);
    let input_preview = context.as_ref().and_then(|c| c.input_preview.clone());
    let output_preview = if output.trim().is_empty() {
        None
    } else {
        Some(truncate_chars(output.trim(), MAX_PREVIEW_CHARS))
    };
    vec![ItemDraft {
        id: format!("codex:tool:{call_id}"),
        ts_ms,
        kind: ChatItemKind::ToolCall {
            name: "Edit".to_owned(),
            summary,
            input_preview,
            output_preview,
            status,
            diff_stats,
            file_path,
            diff,
        },
    }]
}

pub(crate) fn parse_codex_event(
    payload: &Value,
    state: &mut CodexState,
    common: &mut CommonState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    let payload_type = payload.get("type").and_then(Value::as_str).unwrap_or("");
    match payload_type {
        "user_message" => {
            let text = payload
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| {
                    payload
                        .get("text")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .unwrap_or_default();
            let attachments = extract_attachments(payload.get("images"));
            if (text.trim().is_empty() && attachments.is_empty())
                || !state.is_new_codex_text(1, &text)
            {
                return Vec::new();
            }
            let base = payload.get("id").and_then(Value::as_str).unwrap_or(seed);
            vec![ItemDraft {
                id: format!("codex:msg:user:{base}"),
                ts_ms,
                kind: ChatItemKind::UserMessage {
                    text: text.trim().to_owned(),
                    attachments,
                },
            }]
        }
        "agent_message" => {
            let text = payload
                .get("message")
                .and_then(Value::as_str)
                .or_else(|| payload.get("text").and_then(Value::as_str))
                .unwrap_or("");
            if text.trim().is_empty() || !state.is_new_codex_text(2, text) {
                return Vec::new();
            }
            let base = payload.get("id").and_then(Value::as_str).unwrap_or(seed);
            vec![ItemDraft {
                id: format!("codex:msg:assistant:{base}"),
                ts_ms,
                kind: ChatItemKind::AssistantText {
                    markdown: text.trim().to_owned(),
                    streaming: false,
                },
            }]
        }
        "agent_reasoning" => {
            let text = payload
                .get("text")
                .and_then(Value::as_str)
                .or_else(|| payload.get("message").and_then(Value::as_str))
                .unwrap_or("");
            if text.trim().is_empty() || !state.is_new_codex_text(3, text) {
                return Vec::new();
            }
            let base = payload.get("id").and_then(Value::as_str).unwrap_or(seed);
            vec![ItemDraft {
                id: format!("codex:reason:{base}"),
                ts_ms,
                kind: ChatItemKind::Thought {
                    text: text.trim().to_owned(),
                    duration_ms: None,
                },
            }]
        }
        "exec_command_begin" => {
            let call_id = payload
                .get("call_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(seed)
                .to_owned();
            let command = payload
                .get("command")
                .map(command_to_string)
                .or_else(|| extract_command_from_input(payload))
                .unwrap_or_default();
            let summary = if command.trim().is_empty() {
                "command".to_owned()
            } else {
                truncate_chars(command.trim(), 200)
            };
            let input_preview = payload
                .get("command")
                .map(|c| bounded_json_preview(c, MAX_PREVIEW_CHARS));
            state.remember_tool(
                call_id.clone(),
                ToolMeta {
                    name: "Bash".to_owned(),
                    summary: summary.clone(),
                    input_preview: input_preview.clone(),
                    file_path: None,
                    diff_stats: None,
                    diff: None,
                },
            );
            vec![ItemDraft {
                id: format!("codex:tool:{call_id}"),
                ts_ms,
                kind: ChatItemKind::ToolCall {
                    name: "Bash".to_owned(),
                    summary,
                    input_preview,
                    output_preview: None,
                    status: ToolStatus::Running,
                    diff_stats: None,
                    file_path: None,
                    diff: None,
                },
            }]
        }
        "exec_command_end" => {
            let call_id = payload
                .get("call_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(seed)
                .to_owned();
            let mut parts = Vec::new();
            for key in ["stdout", "stderr", "aggregated_output"] {
                if let Some(value) = payload.get(key) {
                    let text = content_to_text(value);
                    if !text.trim().is_empty() {
                        parts.push(text);
                    }
                }
            }
            let output = parts.join("\n");
            let context = state.tools.get(&call_id).cloned();
            let status = codex_output_status(payload, &output);
            let summary = context
                .as_ref()
                .map(|c| c.summary.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "command".to_owned());
            let input_preview = context.as_ref().and_then(|c| c.input_preview.clone());
            let output_preview = if output.trim().is_empty() {
                None
            } else {
                Some(truncate_chars(output.trim(), MAX_PREVIEW_CHARS))
            };
            vec![ItemDraft {
                id: format!("codex:tool:{call_id}"),
                ts_ms,
                kind: ChatItemKind::ToolCall {
                    name: "Bash".to_owned(),
                    summary,
                    input_preview,
                    output_preview,
                    status,
                    diff_stats: None,
                    file_path: None,
                    diff: None,
                },
            }]
        }
        "patch_apply_begin" => parse_codex_patch_event(payload, state, seed, ts_ms, false),
        "patch_apply_end" => parse_codex_patch_event(payload, state, seed, ts_ms, true),
        "error" | "stream_error" => {
            let text = payload
                .get("message")
                .and_then(Value::as_str)
                .or_else(|| payload.get("error").and_then(Value::as_str))
                .unwrap_or("");
            if text.trim().is_empty() {
                return Vec::new();
            }
            let base = payload.get("id").and_then(Value::as_str).unwrap_or(seed);
            vec![ItemDraft {
                id: format!("codex:sys:{base}"),
                ts_ms,
                kind: ChatItemKind::SystemNote {
                    text: text.trim().to_owned(),
                },
            }]
        }
        "turn_aborted" => {
            let base = payload.get("id").and_then(Value::as_str).unwrap_or(seed);
            vec![ItemDraft {
                id: format!("codex:sys:{base}"),
                ts_ms,
                kind: ChatItemKind::SystemNote {
                    text: "Turn aborted".to_owned(),
                },
            }]
        }
        "token_count" => {
            if let Some(usage) =
                extract_codex_token_count(payload, state.last_model.as_deref(), ts_ms)
            {
                record_usage(common, usage);
            }
            Vec::new()
        }
        _ => Vec::new(),
    }
}

pub(crate) fn parse_codex_item(
    payload: &Value,
    state: &mut CodexState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    let payload_type = payload.get("type").and_then(Value::as_str).unwrap_or("");
    match payload_type {
        "message" => parse_codex_message(payload, state, seed, ts_ms),
        "reasoning" => {
            let text = codex_reasoning_text(payload);
            if text.is_empty() || !state.is_new_codex_text(3, &text) {
                return Vec::new();
            }
            let base = payload.get("id").and_then(Value::as_str).unwrap_or(seed);
            vec![ItemDraft {
                id: format!("codex:reason:{base}"),
                ts_ms,
                kind: ChatItemKind::Thought {
                    text,
                    duration_ms: None,
                },
            }]
        }
        "function_call" | "custom_tool_call" | "local_shell_call" | "web_search_call" => {
            parse_codex_tool_call(payload, state, seed, ts_ms)
        }
        "function_call_output" | "custom_tool_call_output" => {
            parse_codex_tool_output(payload, state, seed, ts_ms)
        }
        _ => {
            if payload.get("role").is_some() && payload.get("content").is_some() {
                parse_codex_message(payload, state, seed, ts_ms)
            } else {
                Vec::new()
            }
        }
    }
}

pub(crate) fn parse_codex_record(
    value: &Value,
    state: &mut CodexState,
    common: &mut CommonState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    let record_type = value.get("type").and_then(Value::as_str).unwrap_or("");
    match record_type {
        "session_meta" => Vec::new(),
        "turn_context" => {
            if let Some(model) = value
                .pointer("/payload/model")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                state.last_model = Some(model.to_owned());
            }
            Vec::new()
        }
        "response_item" => {
            let payload = value.get("payload").unwrap_or(value);
            parse_codex_item(payload, state, seed, ts_ms)
        }
        "event_msg" => {
            let payload = value.get("payload").unwrap_or(value);
            parse_codex_event(payload, state, common, seed, ts_ms)
        }
        _ => {
            if value.get("payload").is_some() {
                Vec::new()
            } else {
                parse_codex_item(value, state, seed, ts_ms)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::test_support::*;
    use serde_json::json;
    use yard_core::{ChatItemKind, ToolStatus};

    #[test]
    fn codex_rollout_messages_tools_and_patch() {
        let tmp = TempDir::new("codex");
        let lines = [
            json!({
                "timestamp": "2026-12-30T11:00:00.000Z",
                "type": "session_meta",
                "payload": { "id": "sess1", "cwd": "/repo", "originator": "codex_cli_rs" }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:01.000Z",
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": "user",
                    "content": [{ "type": "input_text", "text": "Add a patch" }]
                }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:01.100Z",
                "type": "event_msg",
                "payload": { "type": "user_message", "message": "Add a patch", "images": [] }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:02.000Z",
                "type": "response_item",
                "payload": {
                    "type": "reasoning",
                    "summary": [{ "type": "summary_text", "text": "Need to update file" }]
                }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:03.000Z",
                "type": "response_item",
                "payload": {
                    "type": "custom_tool_call",
                    "name": "apply_patch",
                    "call_id": "call_patch_1",
                    "input": "*** Begin Patch\n*** Update File: src/lib.rs\n@@\n-old\n+new\n+extra\n*** End Patch\n"
                }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:04.000Z",
                "type": "response_item",
                "payload": {
                    "type": "custom_tool_call_output",
                    "call_id": "call_patch_1",
                    "output": "Success. Updated the following files:\nM src/lib.rs\n"
                }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:05.000Z",
                "type": "response_item",
                "payload": {
                    "type": "function_call",
                    "name": "shell",
                    "call_id": "call_shell_1",
                    "arguments": "{\"command\":[\"bash\",\"-lc\",\"cargo test\"]}"
                }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:06.000Z",
                "type": "response_item",
                "payload": {
                    "type": "function_call_output",
                    "call_id": "call_shell_1",
                    "output": "Process exited with code 0\nOutput:\nok"
                }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:07.000Z",
                "type": "event_msg",
                "payload": {
                    "type": "patch_apply_begin",
                    "call_id": "call_patch_2",
                    "changes": {
                        "/repo/src/a.rs": {
                            "update": {
                                "unified_diff": "@@ -1 +1 @@\n-old\n+new\n"
                            }
                        }
                    }
                }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:08.000Z",
                "type": "event_msg",
                "payload": {
                    "type": "patch_apply_end",
                    "call_id": "call_patch_2",
                    "success": true,
                    "stdout": "Done",
                    "changes": {
                        "/repo/src/a.rs": {
                            "update": {
                                "unified_diff": "@@ -1 +1 @@\n-old\n+new\n"
                            }
                        }
                    }
                }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:09.000Z",
                "type": "event_msg",
                "payload": { "type": "agent_message", "message": "Done." }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:09.100Z",
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": "assistant",
                    "content": [{ "type": "output_text", "text": "Done." }]
                }
            })
            .to_string(),
        ];
        let path = tmp.write(
            "sessions/2026/12/30/rollout-2026-12-30T11-00-00-abc.jsonl",
            &(lines.join("\n") + "\n"),
        );

        let result = tail(&path, None, 200);
        assert_eq!(result.source, TranscriptSource::Codex);
        assert_eq!(result.items.len(), 9);
        assert_eq!(
            result.items[0].kind,
            ChatItemKind::UserMessage {
                text: "Add a patch".into(),
                attachments: vec![],
            }
        );
        assert!(matches!(
            &result.items[1].kind,
            ChatItemKind::Thought { text, .. } if text == "Need to update file"
        ));
        let patch_call_id = result.items[2].id.clone();
        match &result.items[2].kind {
            ChatItemKind::ToolCall {
                name,
                status,
                file_path,
                diff_stats,
                diff,
                ..
            } => {
                assert_eq!(name, "Edit");
                assert_eq!(*status, ToolStatus::Running);
                assert_eq!(file_path.as_deref(), Some("src/lib.rs"));
                assert_eq!(*diff_stats, Some((2, 1)));
                assert!(
                    diff.as_deref()
                        .is_some_and(|d| d.contains("+") && d.contains("-"))
                );
            }
            other => panic!("unexpected patch call: {other:?}"),
        }
        match &result.items[3].kind {
            ChatItemKind::ToolCall {
                name,
                status,
                output_preview,
                ..
            } => {
                assert_eq!(name, "Edit");
                assert_eq!(*status, ToolStatus::Done);
                assert!(output_preview.as_deref().unwrap().contains("Success"));
            }
            other => panic!("unexpected patch output: {other:?}"),
        }
        assert_eq!(result.items[3].id, patch_call_id);
        match &result.items[4].kind {
            ChatItemKind::ToolCall {
                name,
                summary,
                status,
                ..
            } => {
                assert_eq!(name, "Bash");
                assert!(summary.contains("cargo test"));
                assert_eq!(*status, ToolStatus::Running);
            }
            other => panic!("unexpected shell call: {other:?}"),
        }
        match &result.items[5].kind {
            ChatItemKind::ToolCall {
                name,
                status,
                output_preview,
                ..
            } => {
                assert_eq!(name, "Bash");
                assert_eq!(*status, ToolStatus::Done);
                assert!(
                    output_preview
                        .as_deref()
                        .unwrap()
                        .contains("exited with code 0")
                );
            }
            other => panic!("unexpected shell output: {other:?}"),
        }
        match &result.items[6].kind {
            ChatItemKind::ToolCall {
                name,
                status,
                file_path,
                diff_stats,
                ..
            } => {
                assert_eq!(name, "Edit");
                assert_eq!(*status, ToolStatus::Running);
                assert_eq!(file_path.as_deref(), Some("/repo/src/a.rs"));
                assert_eq!(*diff_stats, Some((1, 1)));
            }
            other => panic!("unexpected event patch begin: {other:?}"),
        }
        match &result.items[7].kind {
            ChatItemKind::ToolCall {
                name,
                status,
                output_preview,
                ..
            } => {
                assert_eq!(name, "Edit");
                assert_eq!(*status, ToolStatus::Done);
                assert_eq!(output_preview.as_deref(), Some("Done"));
            }
            other => panic!("unexpected event patch end: {other:?}"),
        }
        assert_eq!(
            result.items[8].kind,
            ChatItemKind::AssistantText {
                markdown: "Done.".into(),
                streaming: false,
            }
        );
    }

    #[test]
    fn codex_exit_code_zero_and_repeated_user_message_not_swallowed() {
        assert_eq!(
            codex_output_status(&json!({"exit_code": 0}), "Error: harmless log line"),
            ToolStatus::Done
        );
        assert_eq!(
            codex_output_status(&json!({}), "Process exited with code -1"),
            ToolStatus::Error
        );
        // Non-patch custom tool with an `input` field must NOT be misclassified as Edit.
        assert_eq!(
            normalize_codex_tool_name("mcp_query", &json!({"input": "select 1"})),
            "mcp_query"
        );
        // Repeated user message after >4 other messages is not swallowed.
        let mut state = CodexState::default();
        assert!(state.is_new_codex_text(1, "ok"));
        assert!(!state.is_new_codex_text(1, "ok")); // immediate cross-channel mirror deduped
        for i in 0..5 {
            assert!(state.is_new_codex_text(2, &format!("reply {i}")));
        }
        assert!(state.is_new_codex_text(1, "ok"));
    }
}
