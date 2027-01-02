//! Antigravity / agy transcript adapter.
//!
//! Agy stores tool arguments as JSON-encoded strings, truncates large fields
//! with `<truncated N bytes>`, and emits tool results as `GENERIC` records
//! without call ids. This module owns all of those quirks.

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;
use yard_core::{ChatItemKind, ContextUsage, ToolStatus, TranscriptCandidate, TranscriptSource};

use super::super::discovery::*;
use super::super::shared::*;
use super::super::types::*;

#[derive(Default)]
pub(crate) struct AgyState {
    pub(crate) pending_agy_tools: VecDeque<(String, ToolMeta)>,
}

pub(crate) struct AgyAdapter;

impl JsonlAdapter for AgyAdapter {
    type State = AgyState;

    fn collect_candidates(&self, ctx: &DiscoveryCtx<'_>, out: &mut CandidateMap) {
        if !ctx.agy_roots.is_empty() {
            collect_agy_candidates(ctx.agy_roots, ctx.app_hint, ctx.start_ts_ms, out);
        }
    }

    fn parse_record(
        &self,
        value: &Value,
        ctx: &mut RecordCtx<'_>,
        state: &mut Self::State,
    ) -> Vec<ItemDraft> {
        if let Some(usage) = extract_agy_usage(value, ctx.ts_ms) {
            record_usage(ctx.common, usage);
        }
        parse_agy_record(value, state, ctx.seed, ctx.ts_ms)
    }

    fn restore_state(&self, path: &Path, path_label: &str, offset: u64, state: &mut Self::State) {
        restore_agy_pending_tools(path, path_label, offset, state);
    }

    fn needs_restore(&self, state: &Self::State) -> bool {
        state.pending_agy_tools.is_empty()
    }
}

pub(crate) fn collect_agy_candidates(
    brain_roots: &[PathBuf],
    app_hint: Option<&str>,
    start_ts_ms: Option<u64>,
    map: &mut HashMap<String, TranscriptCandidate>,
) {
    let mut dirs: Vec<(PathBuf, u64)> = Vec::new();
    for root in brain_roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir_mtime = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .map(system_time_ms)
                .unwrap_or(0);
            dirs.push((entry.path(), dir_mtime));
        }
    }
    dirs.sort_by(|a, b| b.1.cmp(&a.1));
    let mut budget = MAX_SCAN_FILES;
    for (dir, _) in dirs {
        if budget == 0 {
            break;
        }
        budget = budget.saturating_sub(1);
        let path = dir
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let mtime_ms = meta.modified().ok().map(system_time_ms);
        let (score, reason) = heuristic_score(
            TranscriptSource::Antigravity,
            mtime_ms,
            start_ts_ms,
            app_hint,
            false,
        );
        upsert_candidate(
            map,
            TranscriptCandidate {
                path: path.to_string_lossy().into_owned(),
                source: TranscriptSource::Antigravity,
                mtime_ms,
                session_start_ms: None,
                score,
                reason,
                size_bytes: meta.len(),
            },
        );
    }
}

pub(crate) fn strip_user_request_tags(raw: &str) -> String {
    let mut text = raw.trim();
    if let Some(after) = text.split_once("<USER_REQUEST>").map(|(_, r)| r) {
        if let Some((inner, _)) = after.split_once("</USER_REQUEST>") {
            text = inner.trim();
        } else {
            text = after.trim();
        }
    } else if let Some((before, _)) = text.split_once("<ADDITIONAL_METADATA>") {
        text = before.trim();
    }
    text.to_owned()
}

pub(crate) fn strip_agy_tool_timestamps(raw: &str) -> &str {
    let mut rest = raw.trim_start();
    loop {
        if let Some(after) = rest
            .strip_prefix("Created At:")
            .or_else(|| rest.strip_prefix("Completed At:"))
        {
            match after.find('\n') {
                Some(nl) => {
                    rest = after[nl + 1..].trim_start();
                    continue;
                }
                None => return "",
            }
        }
        break;
    }
    rest.trim()
}

/// Decode one Antigravity argument value. Agy serializes most argument
/// values as JSON-encoded strings (for example `"Path": "\"D:\\\\repo\""`),
/// and truncates very large payloads mid-string with a `<truncated N bytes>`
/// marker. Accept both the valid JSON form and the truncated fragment.
pub(crate) fn agy_unescape_fragment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('/') => out.push('/'),
            Some('b') => out.push('\u{8}'),
            Some('f') => out.push('\u{c}'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                if hex.len() == 4
                    && let Ok(code) = u32::from_str_radix(&hex, 16)
                    && let Some(ch) = char::from_u32(code)
                {
                    out.push(ch);
                } else {
                    out.push_str("\\u");
                    out.push_str(&hex);
                }
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

pub(crate) fn decode_agy_string(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with('"') {
        if let Ok(Value::String(decoded)) = serde_json::from_str::<Value>(trimmed) {
            return decoded;
        }
        let body = trimmed.strip_prefix('"').unwrap_or(trimmed);
        let body = body.strip_suffix('"').unwrap_or(body);
        return agy_unescape_fragment(body);
    }
    raw.to_owned()
}

pub(crate) fn strip_agy_truncation_suffix(raw: &str) -> String {
    if let Some(idx) = raw.rfind("<truncated ") {
        if raw[idx..].trim_end().ends_with("bytes>") {
            return raw[..idx].trim_end_matches(['\r', '\n']).to_owned();
        }
    }
    raw.to_owned()
}

pub(crate) fn decode_agy_arg_value(value: &Value) -> Value {
    let Value::String(s) = value else {
        return value.clone();
    };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Value::String(String::new());
    }
    if trimmed.starts_with('"') {
        return Value::String(decode_agy_string(trimmed));
    }
    if trimmed.starts_with('[') || trimmed.starts_with('{') {
        if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
            return parsed;
        }
        return Value::String(s.clone());
    }
    if trimmed.eq_ignore_ascii_case("true") {
        return Value::Bool(true);
    }
    if trimmed.eq_ignore_ascii_case("false") {
        return Value::Bool(false);
    }
    if trimmed == "null" {
        return Value::Null;
    }
    if let Ok(n) = trimmed.parse::<i64>() {
        return Value::from(n);
    }
    if let Ok(f) = trimmed.parse::<f64>() {
        return Value::from(f);
    }
    Value::String(s.clone())
}

pub(crate) fn decode_agy_args(args: &Value) -> Value {
    match args {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), decode_agy_arg_value(value)))
                .collect(),
        ),
        Value::String(s) => {
            if let Ok(parsed) = serde_json::from_str::<Value>(s.trim()) {
                decode_agy_args(&parsed)
            } else {
                Value::String(s.clone())
            }
        }
        other => other.clone(),
    }
}

pub(crate) fn agy_arg<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let obj = args.as_object()?;
    for key in keys {
        if let Some(value) = obj.get(*key) {
            return Some(value);
        }
    }
    for (key, value) in obj {
        if keys.iter().any(|want| want.eq_ignore_ascii_case(key)) {
            return Some(value);
        }
    }
    None
}

pub(crate) fn agy_arg_str<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    agy_arg(args, keys)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(crate) fn extract_complete_json_objects(raw: &str) -> Vec<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::new();
    let mut index = 0usize;
    let mut depth = 0usize;
    let mut start = None;
    let mut in_string = false;
    let mut escaped = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' => {
                if depth == 0 {
                    start = Some(index);
                }
                depth += 1;
            }
            b'}' => {
                if depth > 0 {
                    depth -= 1;
                    if depth == 0
                        && let Some(begin) = start.take()
                        && let Ok(text) = std::str::from_utf8(&bytes[begin..=index])
                    {
                        out.push(text.to_owned());
                    }
                }
            }
            _ => {}
        }
        index += 1;
    }
    out
}

pub(crate) fn agy_edit_pair_from_value(value: &Value) -> Option<(String, String)> {
    let obj = value.as_object()?;
    let old = [
        "Target",
        "old_string",
        "oldString",
        "oldText",
        "TargetContent",
    ]
    .iter()
    .find_map(|key| obj.get(*key).and_then(Value::as_str))?;
    let new = [
        "Replacement",
        "new_string",
        "newString",
        "newText",
        "ReplacementContent",
    ]
    .iter()
    .find_map(|key| obj.get(*key).and_then(Value::as_str))?;
    Some((old.to_owned(), new.to_owned()))
}

pub(crate) fn agy_edit_pairs(args: &Value) -> Vec<(String, String)> {
    if let Some(edits) = agy_arg(args, &["Edits", "edits"]) {
        match edits {
            Value::Array(items) => {
                let pairs: Vec<(String, String)> =
                    items.iter().filter_map(agy_edit_pair_from_value).collect();
                if !pairs.is_empty() {
                    return pairs;
                }
            }
            Value::String(raw) => {
                let trimmed = raw.trim();
                if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(trimmed) {
                    let pairs: Vec<(String, String)> =
                        items.iter().filter_map(agy_edit_pair_from_value).collect();
                    if !pairs.is_empty() {
                        return pairs;
                    }
                }
                let pairs: Vec<(String, String)> = extract_complete_json_objects(trimmed)
                    .into_iter()
                    .filter_map(|text| serde_json::from_str::<Value>(&text).ok())
                    .filter_map(|value| agy_edit_pair_from_value(&value))
                    .collect();
                if !pairs.is_empty() {
                    return pairs;
                }
            }
            _ => {}
        }
    }
    let old = agy_arg_str(
        args,
        &[
            "Target",
            "old_string",
            "oldString",
            "oldText",
            "TargetContent",
        ],
    );
    let new = agy_arg_str(
        args,
        &[
            "Replacement",
            "new_string",
            "newString",
            "newText",
            "ReplacementContent",
        ],
    );
    match (old, new) {
        (Some(old), Some(new)) => vec![(old.to_owned(), new.to_owned())],
        _ => Vec::new(),
    }
}

pub(crate) fn line_diff_counts(old: &str, new: &str) -> (u32, u32) {
    if old == new {
        return (0, 0);
    }
    let old_lines: Vec<&str> = if old.is_empty() {
        Vec::new()
    } else {
        old.lines().collect()
    };
    let new_lines: Vec<&str> = if new.is_empty() {
        Vec::new()
    } else {
        new.lines().collect()
    };
    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < (old_lines.len() - prefix)
        && suffix < (new_lines.len() - prefix)
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let added = new_lines.len().saturating_sub(prefix + suffix) as u32;
    let removed = old_lines.len().saturating_sub(prefix + suffix) as u32;
    (added, removed)
}

pub(crate) fn agy_steps_summary(args: &Value) -> Option<String> {
    let steps = agy_arg(args, &["steps", "Steps"])?;
    let parsed = match steps {
        Value::Array(items) => Some(items.clone()),
        Value::String(raw) => match serde_json::from_str::<Value>(raw.trim()) {
            Ok(Value::Array(items)) => Some(items),
            _ => None,
        },
        _ => None,
    };
    let Some(items) = parsed else {
        return Some("更新步骤".to_owned());
    };
    let first_title = items
        .iter()
        .find_map(|item| item.get("title").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match first_title {
        Some(title) => Some(format!(
            "更新步骤 · {} 项 · {}",
            items.len(),
            truncate_chars(title, 80)
        )),
        None => Some(format!("更新步骤 · {} 项", items.len())),
    }
}

pub(crate) fn agy_task_summary(args: &Value) -> Option<String> {
    let action = agy_arg_str(args, &["Action", "action"]);
    let task_id = agy_arg_str(args, &["TaskId", "taskId", "task_id"]);
    let short_task = task_id.map(|id| id.rsplit('/').next().unwrap_or(id));
    match (action, short_task) {
        (Some(action), Some(task)) => Some(format!("任务 {action} · {task}")),
        (Some(action), None) => Some(format!("任务 · {action}")),
        (None, Some(task)) => Some(format!("任务 · {task}")),
        (None, None) => None,
    }
}

pub(crate) fn agy_args_preview(args: &Value) -> Option<String> {
    let obj = args.as_object()?;
    let mut parts: Vec<String> = Vec::new();
    for (key, value) in obj {
        if parts.len() >= 4 {
            break;
        }
        let text = match value {
            Value::String(s) => s.trim().replace(['\r', '\n'], " "),
            Value::Array(items) => format!("{} 项", items.len()),
            Value::Object(_) => continue,
            other => other.to_string(),
        };
        if text.is_empty() {
            continue;
        }
        parts.push(format!("{key}: {}", truncate_chars(text.trim(), 80)));
    }
    (!parts.is_empty()).then(|| truncate_chars(&parts.join(" · "), 400))
}

pub(crate) fn build_agy_tool_meta(raw_name: &str, args: &Value) -> ToolMeta {
    let lower = raw_name.trim().to_ascii_lowercase();
    let name = normalize_agent_tool_name(raw_name);
    let file_path = extract_file_path(args);
    let tool_summary =
        agy_arg_str(args, &["toolSummary", "description"]).and_then(|s| first_line_preview(s, 140));
    let command = agy_arg_str(args, &["CommandLine", "command", "cmd"]);
    let query = agy_arg_str(args, &["query", "Query", "pattern"]);
    let summary = match lower.as_str() {
        "read_file" | "edit_file" | "write_file" => file_path
            .clone()
            .or(tool_summary)
            .unwrap_or_else(|| name.clone()),
        "run_command" => tool_summary
            .or_else(|| command.map(|c| truncate_chars(c.trim(), 140)))
            .unwrap_or_else(|| name.clone()),
        "search_web" => query
            .and_then(|s| first_line_preview(s, 140))
            .or(tool_summary)
            .unwrap_or_else(|| name.clone()),
        "update_steps" => agy_steps_summary(args).unwrap_or_else(|| name.clone()),
        "manage_task" => agy_task_summary(args).unwrap_or_else(|| name.clone()),
        "schedule" => agy_arg_str(args, &["Prompt", "prompt"])
            .and_then(|s| first_line_preview(s, 140))
            .unwrap_or_else(|| name.clone()),
        "invoke_subagent" => agy_arg_str(
            args,
            &[
                "Role", "role", "TypeName", "Type", "type", "Prompt", "prompt",
            ],
        )
        .and_then(|s| first_line_preview(s, 140))
        .unwrap_or_else(|| name.clone()),
        "send_message" => match (
            agy_arg_str(args, &["Recipient", "recipient"]),
            agy_arg_str(args, &["Message", "message"]).and_then(|s| first_line_preview(s, 100)),
        ) {
            (Some(recipient), Some(message)) => format!("{recipient} · {message}"),
            (Some(recipient), None) => recipient.to_owned(),
            (None, Some(message)) => message,
            (None, None) => name.clone(),
        },
        "ask_question" => agy_arg(args, &["questions", "Questions"])
            .and_then(|value| {
                let Value::Array(items) = value else {
                    return None;
                };
                let n = items.len();
                let first = items
                    .first()
                    .and_then(|item| {
                        item.get("question")
                            .or_else(|| item.get("text"))
                            .or_else(|| item.get("prompt"))
                            .and_then(Value::as_str)
                    })
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                Some(match first {
                    Some(first) => format!("{} 个问题 · {}", n, truncate_chars(first, 80)),
                    None => format!("{n} 个问题"),
                })
            })
            .unwrap_or_else(|| name.clone()),
        "call_mcp_tool" => match (
            agy_arg_str(args, &["ServerName", "server", "server_name"]),
            agy_arg_str(args, &["ToolName", "tool", "tool_name"]),
        ) {
            (Some(server), Some(tool)) => format!("{server} · {tool}"),
            (None, Some(tool)) => tool.to_owned(),
            (Some(server), None) => server.to_owned(),
            (None, None) => name.clone(),
        },
        "generate_image" => agy_arg_str(args, &["Prompt", "ImageName", "prompt"])
            .and_then(|s| first_line_preview(s, 140))
            .unwrap_or_else(|| name.clone()),
        "enter_plan_mode" => agy_arg_str(args, &["reason", "Reason"])
            .and_then(|s| first_line_preview(s, 140))
            .unwrap_or_else(|| name.clone()),
        "exit_plan_mode" => agy_arg_str(args, &["plan", "Plan"])
            .and_then(|s| first_line_preview(s, 140))
            .unwrap_or_else(|| name.clone()),
        "update_focus" => agy_arg_str(args, &["focus", "Focus"])
            .and_then(|s| first_line_preview(s, 140))
            .unwrap_or_else(|| name.clone()),
        "manage_subagents" => agy_arg_str(args, &["Action", "action"])
            .map(|action| format!("子代理 · {action}"))
            .unwrap_or_else(|| name.clone()),
        _ => tool_summary
            .or_else(|| command.map(|c| truncate_chars(c.trim(), 140)))
            .or_else(|| query.and_then(|s| first_line_preview(s, 140)))
            .or_else(|| file_path.clone())
            .unwrap_or_else(|| name.clone()),
    };
    let summary = truncate_chars(summary.trim(), 200);

    let edits = agy_edit_pairs(args);
    let diff_stats = if !edits.is_empty() {
        let mut added = 0u32;
        let mut removed = 0u32;
        for (old, new) in &edits {
            let (add, rem) = line_diff_counts(old, new);
            added = added.saturating_add(add);
            removed = removed.saturating_add(rem);
        }
        Some((added, removed))
    } else if let Some(content) = agy_arg_str(args, &["Content", "content", "CodeContent"]) {
        let content = strip_agy_truncation_suffix(content);
        let lines = content.lines().count() as u32;
        (lines > 0).then_some((lines, 0))
    } else {
        None
    };
    let diff = if !edits.is_empty() {
        let mut chunks = Vec::new();
        for (old, new) in &edits {
            if let Some(chunk) = format_replace_diff(old, new) {
                chunks.push(chunk);
            }
        }
        if chunks.is_empty() {
            None
        } else {
            cap_diff(chunks.join("\n"))
        }
    } else if (lower.contains("write") || lower == "edit")
        && let Some(content) = agy_arg_str(args, &["Content", "content", "CodeContent"])
    {
        format_added_file_diff(&strip_agy_truncation_suffix(content))
    } else {
        None
    };
    let input_preview = if lower == "run_command" {
        command.map(|s| truncate_chars(s, MAX_PREVIEW_CHARS))
    } else if lower == "search_web" {
        query.map(|s| truncate_chars(s, MAX_PREVIEW_CHARS))
    } else if matches!(lower.as_str(), "read_file" | "edit_file" | "write_file") {
        None
    } else {
        agy_args_preview(args)
    };
    ToolMeta {
        name,
        summary,
        input_preview,
        file_path,
        diff_stats,
        diff,
    }
}

pub(crate) fn parse_agy_result_diff_stats(content: &str) -> Option<(u32, u32)> {
    let start = content.find("(+")? + 2;
    let rest = &content[start..];
    let (added, rest) = rest.split_once("/-")?;
    let added: u32 = added.trim().parse().ok()?;
    let removed: u32 = rest.split_once(" lines)")?.0.trim().parse().ok()?;
    Some((added, removed))
}

pub(crate) fn parse_agy_result_path(content: &str) -> Option<String> {
    let first_line = content.lines().next()?.trim();
    const KNOWN_PREFIXES: &[&str] = &[
        "Made ",
        "Applied ",
        "Created ",
        "Updated ",
        "Wrote ",
        "Edited ",
        "Showing ",
        "Deleted ",
    ];
    if !KNOWN_PREFIXES
        .iter()
        .any(|prefix| first_line.starts_with(prefix))
    {
        return None;
    }
    let start = first_line.find(" in ")? + 4;
    let rest = &first_line[start..];
    let end = rest
        .find(" starting at line")
        .or_else(|| rest.find(" (+"))
        .unwrap_or(rest.len());
    let path = rest[..end].trim().trim_end_matches('.');
    (!path.is_empty() && path.len() <= 512 && !path.contains('\n')).then(|| path.to_owned())
}

pub(crate) fn parse_agy_command_exit_failed(content: &str) -> bool {
    const PREFIX: &str = "Command exited with code ";
    let Some(idx) = content.find(PREFIX) else {
        return false;
    };
    let rest = content[idx + PREFIX.len()..].trim_start();
    let mut chars = rest.chars().peekable();
    let mut num = String::new();
    if matches!(chars.peek(), Some('-')) {
        num.push(chars.next().unwrap());
    }
    num.extend(chars.take_while(char::is_ascii_digit));
    num.parse::<i32>().is_ok_and(|code| code != 0)
}

pub(crate) fn strip_agy_read_header(content: &str) -> String {
    if let Some((first, rest)) = content.split_once('\n')
        && first.trim_start().starts_with("Showing lines ")
    {
        return rest.trim_start_matches(['\r', '\n']).to_owned();
    }
    content.to_owned()
}

/// Extract context window usage from an Antigravity `PLANNER_RESPONSE` record.
/// Uses the documented `input_tokens` + `cache_read_tokens` + `output_tokens`
/// fields already written to `transcript.jsonl` (matching the Claude adapter).
pub(crate) fn extract_agy_usage(value: &Value, ts_ms: Option<u64>) -> Option<ContextUsage> {
    if value.get("type").and_then(Value::as_str) != Some("PLANNER_RESPONSE") {
        return None;
    }
    let used_tokens = json_u64(value, "input_tokens")
        .saturating_add(json_u64(value, "cache_read_tokens"))
        .saturating_add(json_u64(value, "output_tokens"));
    if used_tokens == 0 {
        return None;
    }
    let model = value
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let window_tokens = infer_context_window(model.as_deref());
    Some(ContextUsage {
        used_tokens,
        window_tokens,
        model,
        ts_ms,
    })
}

pub(crate) fn parse_agy_record(
    value: &Value,
    state: &mut AgyState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    let typ = value.get("type").and_then(Value::as_str).unwrap_or("");
    let step = value
        .get("step_index")
        .and_then(Value::as_u64)
        .map(|s| s.to_string())
        .unwrap_or_else(|| seed.to_owned());
    let status_str = value.get("status").and_then(Value::as_str).unwrap_or("");
    let tool_status = match status_str {
        "ERROR" | "INVALID" => ToolStatus::Error,
        "RUNNING" => ToolStatus::Running,
        _ => ToolStatus::Done,
    };

    match typ {
        "USER_INPUT" => {
            state.pending_agy_tools.clear();
            let raw = value.get("content").and_then(Value::as_str).unwrap_or("");
            let text = strip_user_request_tags(raw);
            if text.is_empty() {
                return Vec::new();
            }
            vec![ItemDraft {
                id: format!("agy:user:{step}"),
                ts_ms,
                kind: ChatItemKind::UserMessage {
                    text,
                    attachments: Vec::new(),
                },
            }]
        }
        "PLANNER_RESPONSE" => {
            state.pending_agy_tools.clear();
            let mut drafts = Vec::new();
            if let Some(thinking) = value
                .get("thinking")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                drafts.push(ItemDraft {
                    id: format!("agy:thought:{step}"),
                    ts_ms,
                    kind: ChatItemKind::Thought {
                        text: truncate_chars(thinking, MAX_PREVIEW_CHARS),
                        duration_ms: None,
                    },
                });
            }
            if let Some(content) = value
                .get("content")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                drafts.push(ItemDraft {
                    id: format!("agy:msg:{step}"),
                    ts_ms,
                    kind: ChatItemKind::AssistantText {
                        markdown: content.to_owned(),
                        streaming: false,
                    },
                });
            }
            if let Some(calls) = value.get("tool_calls").and_then(Value::as_array) {
                let call_status = match status_str {
                    "ERROR" | "INVALID" => ToolStatus::Error,
                    _ => ToolStatus::Running,
                };
                for (idx, tc) in calls.iter().enumerate() {
                    let raw_name = tc.get("name").and_then(Value::as_str).unwrap_or("Tool");
                    let args = decode_agy_args(tc.get("args").unwrap_or(&Value::Null));
                    let meta = build_agy_tool_meta(raw_name, &args);
                    let id = format!("agy:tool:{step}:{idx}");
                    state
                        .pending_agy_tools
                        .push_back((id.clone(), meta.clone()));
                    drafts.push(ItemDraft {
                        id,
                        ts_ms,
                        kind: ChatItemKind::ToolCall {
                            name: meta.name,
                            summary: meta.summary,
                            input_preview: meta.input_preview,
                            output_preview: None,
                            status: call_status.clone(),
                            diff_stats: meta.diff_stats,
                            file_path: meta.file_path,
                            diff: meta.diff,
                        },
                    });
                }
            }
            drafts
        }
        "GENERIC" => {
            // In Antigravity logs `GENERIC` records are tool execution results
            // (prefixed with `Created At:` / `Completed At:`), never assistant prose.
            let Some((id, mut meta)) = state.pending_agy_tools.pop_front() else {
                return Vec::new();
            };
            let raw_content = value.get("content").and_then(Value::as_str).unwrap_or("");
            let cleaned_raw = strip_agy_tool_timestamps(raw_content);
            if meta.file_path.is_none() {
                meta.file_path = parse_agy_result_path(cleaned_raw);
            }
            if let Some(stats) = parse_agy_result_diff_stats(cleaned_raw) {
                meta.diff_stats = Some(stats);
            }
            let cleaned = strip_agy_read_header(cleaned_raw);
            let output_preview =
                (!cleaned.is_empty()).then(|| truncate_chars(&cleaned, MAX_PREVIEW_CHARS));
            let exit_failed = value
                .get("exit_code")
                .and_then(Value::as_i64)
                .is_some_and(|code| code != 0);
            let content_failed = meta.name != "Read"
                && (cleaned_raw.starts_with("Encountered error")
                    || cleaned_raw.starts_with("Error:")
                    || cleaned_raw.contains("no edits were applied")
                    || parse_agy_command_exit_failed(cleaned_raw));
            let status = if exit_failed || content_failed {
                ToolStatus::Error
            } else {
                tool_status
            };
            vec![ItemDraft {
                id,
                ts_ms,
                kind: ChatItemKind::ToolCall {
                    name: meta.name,
                    summary: meta.summary,
                    input_preview: meta.input_preview,
                    output_preview,
                    status,
                    diff_stats: meta.diff_stats,
                    file_path: meta.file_path,
                    diff: meta.diff,
                },
            }]
        }
        "ERROR_MESSAGE" => {
            let err = value
                .get("error")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    value
                        .get("content")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or("");
            if err.is_empty() {
                return Vec::new();
            }
            vec![ItemDraft {
                id: format!("agy:err:{step}"),
                ts_ms,
                kind: ChatItemKind::SystemNote {
                    text: truncate_chars(err, MAX_PREVIEW_CHARS),
                },
            }]
        }
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// OpenCode v2 (`~/.local/share/opencode/opencode.db`, read-only SQLite)
// ---------------------------------------------------------------------------

/// Incrementally read new complete JSONL lines from `path` after `cursor`.
///
/// Only complete lines (terminated by `\n`) are consumed; a trailing partial
/// line stays unread for the next call. At most one bounded read chunk is read
/// per call.
pub(crate) const AGY_BACKSCAN_START: u64 = 128 * 1024;

pub(crate) const AGY_BACKSCAN_MAX: u64 = 8 * 1024 * 1024;

/// Reconstruct Antigravity's pending tool-call queue just before `offset`.
/// `GENERIC` result records do not carry a call id; they match the preceding
/// `PLANNER_RESPONSE` tool calls in order. Stateless `transcript_tail` calls
/// and freshly opened watches can start mid-turn, so restore the queue by
/// scanning a bounded suffix of the transcript.
pub(crate) fn restore_agy_pending_tools(
    path: &Path,
    path_label: &str,
    offset: u64,
    state: &mut AgyState,
) {
    state.pending_agy_tools.clear();
    if offset == 0 {
        return;
    }
    let mut window = AGY_BACKSCAN_START.min(offset);
    loop {
        let start = offset.saturating_sub(window);
        let Ok(mut file) = File::open(path) else {
            return;
        };
        if file.seek(SeekFrom::Start(start)).is_err() {
            return;
        }
        let mut buf = Vec::with_capacity((offset - start) as usize);
        if file.take(offset - start).read_to_end(&mut buf).is_err() {
            return;
        }
        let mut begin = 0usize;
        if start > 0 {
            match buf.iter().position(|&b| b == b'\n') {
                Some(newline) => begin = newline + 1,
                None => {
                    if window < offset && window < AGY_BACKSCAN_MAX {
                        window = (window.saturating_mul(2)).min(offset).min(AGY_BACKSCAN_MAX);
                        continue;
                    }
                    return;
                }
            }
        }
        let mut pending: VecDeque<(String, ToolMeta)> = VecDeque::new();
        let mut saw_anchor = false;
        let mut pos = begin;
        while pos < buf.len() {
            let Some(relative_newline) = buf[pos..].iter().position(|&b| b == b'\n') else {
                break;
            };
            let line_end = pos + relative_newline;
            let trimmed = trim_ascii(&buf[pos..line_end]);
            if !trimmed.is_empty()
                && let Ok(value) = serde_json::from_slice::<Value>(trimmed)
            {
                let typ = value.get("type").and_then(Value::as_str).unwrap_or("");
                match typ {
                    "USER_INPUT" => {
                        pending.clear();
                        saw_anchor = true;
                    }
                    "PLANNER_RESPONSE" => {
                        pending.clear();
                        saw_anchor = true;
                        let line_offset = start + pos as u64;
                        let seed = format!("{}:{}", hash_hex(path_label), line_offset);
                        let step = value
                            .get("step_index")
                            .and_then(Value::as_u64)
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| seed.clone());
                        if let Some(calls) = value.get("tool_calls").and_then(Value::as_array) {
                            for (idx, tc) in calls.iter().enumerate() {
                                let raw_name =
                                    tc.get("name").and_then(Value::as_str).unwrap_or("Tool");
                                let args = decode_agy_args(tc.get("args").unwrap_or(&Value::Null));
                                let meta = build_agy_tool_meta(raw_name, &args);
                                pending.push_back((format!("agy:tool:{step}:{idx}"), meta));
                            }
                        }
                    }
                    "GENERIC" => {
                        pending.pop_front();
                    }
                    _ => {}
                }
            }
            pos = line_end + 1;
        }
        let reached_start = start == 0;
        let at_max = window >= offset || window >= AGY_BACKSCAN_MAX;
        if saw_anchor || reached_start || at_max {
            state.pending_agy_tools = pending;
            return;
        }
        window = (window.saturating_mul(2)).min(offset).min(AGY_BACKSCAN_MAX);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::tail::{TailState, tail_events_with_state};
    use crate::transcript::test_support::*;
    use serde_json::json;
    use std::collections::HashMap;
    use yard_core::{ChatItemKind, ToolStatus, TranscriptSource};

    #[test]
    fn agy_transcript_strips_tags_and_parses_planner_tools() {
        let tmp = TempDir::new("agy");
        let lines = [
            json!({"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","created_at":"2026-12-30T10:00:00Z","content":"<USER_REQUEST>\nhello agy\n</USER_REQUEST>\n<ADDITIONAL_METADATA>meta</ADDITIONAL_METADATA>"}).to_string(),
            json!({"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-30T10:00:05Z","thinking":"plan step","content":"Running check.","tool_calls":[{"name":"update_steps","args":{"steps":[]}},{"name":"run_command","args":{"CommandLine":"cargo test","toolSummary":"Run tests"}}]}).to_string(),
            json!({"step_index":2,"source":"MODEL","type":"GENERIC","status":"DONE","created_at":"2026-12-30T10:00:06Z","content":"Created At: 2027-01-01T15:12:41+08:00\nCompleted At: 2027-01-01T15:12:42+08:00\nOK"}).to_string(),
            json!({"step_index":3,"source":"MODEL","type":"GENERIC","status":"DONE","exit_code":1,"created_at":"2026-12-30T10:00:06Z","content":"Created At: 2027-01-01T15:12:42+08:00\nCompleted At: 2027-01-01T15:12:43+08:00\nCommand exited with code 1."}).to_string(),
            json!({"step_index":4,"source":"MODEL","type":"GENERIC","status":"DONE","created_at":"2026-12-30T10:00:06Z","content":"Created At: 2027-01-01T15:12:44+08:00\nCompleted At: 2027-01-01T15:12:45+08:00\norphan"}).to_string(),
            json!({"step_index":5,"source":"SYSTEM","type":"CHECKPOINT","status":"DONE","created_at":"2026-12-30T10:00:06Z"}).to_string(),
            json!({"step_index":6,"source":"SYSTEM","type":"ERROR_MESSAGE","status":"DONE","created_at":"2026-12-30T10:00:07Z","error":"quota low"}).to_string(),
        ]
        .join("\n")
            + "\n";
        let path = tmp.write(
            ".gemini/antigravity-cli/brain/abc/.system_generated/logs/transcript.jsonl",
            &lines,
        );
        let res = tail(&path, None, 100);
        assert_eq!(res.source, TranscriptSource::Antigravity);
        assert_eq!(res.items.len(), 8);
        assert!(
            matches!(&res.items[0].kind, ChatItemKind::UserMessage { text, .. } if text == "hello agy")
        );
        assert!(
            matches!(&res.items[1].kind, ChatItemKind::Thought { text, .. } if text == "plan step")
        );
        assert!(
            matches!(&res.items[2].kind, ChatItemKind::AssistantText { markdown, .. } if markdown == "Running check.")
        );
        assert!(
            matches!(&res.items[3].kind, ChatItemKind::ToolCall { name, .. } if name == "Plan")
        );
        assert!(
            matches!(&res.items[4].kind, ChatItemKind::ToolCall { name, summary, status: ToolStatus::Running, .. } if name == "Bash" && summary == "Run tests")
        );
        // GENERIC tool outputs attach to the matching tool call IDs with timestamps stripped; orphan is dropped.
        assert_eq!(res.items[5].id, res.items[3].id);
        assert!(
            matches!(&res.items[5].kind, ChatItemKind::ToolCall { output_preview, status: ToolStatus::Done, .. } if output_preview.as_deref() == Some("OK"))
        );
        assert_eq!(res.items[6].id, res.items[4].id);
        assert!(
            matches!(&res.items[6].kind, ChatItemKind::ToolCall { output_preview, status: ToolStatus::Error, .. } if output_preview.as_deref() == Some("Command exited with code 1."))
        );
        assert!(
            matches!(&res.items[7].kind, ChatItemKind::SystemNote { text } if text == "quota low")
        );

        let mut map = HashMap::new();
        collect_agy_candidates(
            &[tmp.path.join(".gemini/antigravity-cli/brain")],
            Some("agy"),
            None,
            &mut map,
        );
        assert_eq!(map.len(), 1);
        let cand = map.values().next().unwrap();
        assert_eq!(cand.source, TranscriptSource::Antigravity);
        assert!(cand.reason.contains("app hint matches"));
    }

    #[test]
    fn agy_decodes_encoded_args_and_parses_all_tool_metadata() {
        let tmp = TempDir::new("agy-encoded");
        let enc = |s: &str| serde_json::to_string(s).expect("encode agy arg");
        let truncated_edits =
            r#"[{"Target":"alpha\nbeta","Replacement":"alpha\ngamma"},{"Target":"cut"#;
        let lines = [
            json!({
                "step_index": 1,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2027-01-01T06:59:34Z",
                "tool_calls": [
                    {"name": "read_file", "args": {"Path": enc(r"D:\\repo\\src\\lib.rs"), "StartLine": "1", "EndLine": "20"}},
                    {"name": "run_command", "args": {"CommandLine": enc("cargo test"), "toolSummary": enc("Run tests")}},
                    {"name": "edit_file", "args": {"Path": enc(r"D:\\repo\\src\\lib.rs"), "Target": enc("old line"), "Replacement": enc("new line\nadded")}},
                    {"name": "edit_file", "args": {"Path": enc(r"D:\\repo\\src\\store.rs"), "Edits": truncated_edits}},
                    {"name": "update_steps", "args": {"steps": enc(r#"[{"status":"in_progress","title":"Inspect code"}]"#)}},
                    {"name": "search_web", "args": {"query": enc("rust lifetimes")}},
                ],
            })
            .to_string(),
            json!({
                "step_index": 2,
                "source": "MODEL",
                "type": "GENERIC",
                "status": "DONE",
                "content": "Created At: 2027-01-01T15:12:41+08:00\nCompleted At: 2027-01-01T15:12:42+08:00\nShowing lines 1-20 of 20\nfn main() {}\n"
            })
            .to_string(),
            json!({
                "step_index": 3,
                "source": "MODEL",
                "type": "GENERIC",
                "status": "DONE",
                "content": "Created At: 2027-01-01T15:12:41+08:00\nCompleted At: 2027-01-01T15:12:42+08:00\nCommand exited with code 0."
            })
            .to_string(),
            json!({
                "step_index": 4,
                "source": "MODEL",
                "type": "GENERIC",
                "status": "DONE",
                "content": "Created At: 2027-01-01T15:12:41+08:00\nCompleted At: 2027-01-01T15:12:42+08:00\nMade 1 replacement in D:\\repo\\src\\lib.rs starting at line 4 (+2/-1 lines)."
            })
            .to_string(),
            json!({
                "step_index": 5,
                "source": "MODEL",
                "type": "GENERIC",
                "status": "DONE",
                "content": "Created At: 2027-01-01T15:12:41+08:00\nCompleted At: 2027-01-01T15:12:42+08:00\nApplied 2 edits in D:\\repo\\src\\store.rs (+3/-2 lines)."
            })
            .to_string(),
            json!({
                "step_index": 6,
                "source": "MODEL",
                "type": "GENERIC",
                "status": "DONE",
                "content": "Created At: 2027-01-01T15:12:41+08:00\nCompleted At: 2027-01-01T15:12:42+08:00\nUpdated steps."
            })
            .to_string(),
            json!({
                "step_index": 7,
                "source": "MODEL",
                "type": "GENERIC",
                "status": "DONE",
                "content": "Created At: 2027-01-01T15:12:41+08:00\nCompleted At: 2027-01-01T15:12:42+08:00\nSearching..."
            })
            .to_string(),
        ]
        .join("\n")
            + "\n";
        let path = tmp.write(
            ".gemini/antigravity-cli/brain/abc/.system_generated/logs/transcript.jsonl",
            &lines,
        );
        let res = tail(&path, None, 100);
        let tools: Vec<_> = res
            .items
            .iter()
            .filter_map(|item| match &item.kind {
                ChatItemKind::ToolCall {
                    name,
                    summary,
                    input_preview,
                    output_preview,
                    status,
                    diff_stats,
                    file_path,
                    diff,
                } => Some((
                    name.as_str(),
                    summary.as_str(),
                    input_preview.as_deref(),
                    output_preview.as_deref(),
                    status,
                    *diff_stats,
                    file_path.as_deref(),
                    diff.as_deref(),
                )),
                _ => None,
            })
            .collect();
        let latest: HashMap<&str, _> = tools.iter().map(|tool| (tool.0, *tool)).collect();
        let read = latest.get("Read").expect("Read tool");
        assert_eq!(read.1, r"D:\\repo\\src\\lib.rs");
        assert_eq!(read.6, Some(r"D:\\repo\\src\\lib.rs"));
        assert_eq!(read.3, Some("fn main() {}"));
        let bash = latest.get("Bash").expect("Bash tool");
        assert_eq!(bash.1, "Run tests");
        assert_eq!(bash.2, Some("cargo test"));
        let edit = tools
            .iter()
            .find(|tool| tool.0 == "Edit" && tool.6 == Some(r"D:\\repo\\src\\lib.rs"))
            .expect("Edit tool");
        assert_eq!(edit.1, r"D:\\repo\\src\\lib.rs");
        assert_eq!(edit.5, Some((2, 1)));
        assert!(
            edit.7
                .is_some_and(|diff| diff.contains("-old line") && diff.contains("+new line"))
        );
        let truncated_edit = tools
            .iter()
            .rev()
            .find(|tool| tool.0 == "Edit" && tool.6 == Some(r"D:\\repo\\src\\store.rs"))
            .expect("truncated Edits tool");
        assert_eq!(truncated_edit.5, Some((3, 2)));
        assert!(
            truncated_edit
                .7
                .is_some_and(|diff| diff.contains("-beta") && diff.contains("+gamma"))
        );
        assert!(
            latest
                .get("Plan")
                .is_some_and(|plan| plan.1.contains("Inspect code"))
        );
        assert!(
            latest
                .get("Search")
                .is_some_and(|search| search.1 == "rust lifetimes")
        );
        for tool in &tools {
            assert!(
                !tool.1.starts_with('"'),
                "quoted summary leaked: {}",
                tool.1
            );
            assert!(
                !tool.2.unwrap_or("").trim_start().starts_with('{'),
                "raw JSON args leaked as input preview"
            );
        }
    }

    #[test]
    fn agy_tail_pairs_tool_results_across_incremental_calls() {
        let tmp = TempDir::new("agy-incremental");
        let enc = |s: &str| serde_json::to_string(s).expect("encode agy arg");
        let planner = json!({
            "step_index": 10,
            "source": "MODEL",
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "created_at": "2027-01-01T06:59:34Z",
            "tool_calls": [
                {"name": "read_file", "args": {"Path": enc(r"D:\\repo\\a.rs")}},
                {"name": "run_command", "args": {"CommandLine": enc("cargo check"), "toolSummary": enc("Check build")}}
            ],
        })
        .to_string();
        let path = tmp.write(
            ".gemini/antigravity-cli/brain/abc/.system_generated/logs/transcript.jsonl",
            &(planner + "\n"),
        );
        let first = tail(&path, None, 100);
        let tool_ids: Vec<String> = first
            .items
            .iter()
            .filter(|item| matches!(item.kind, ChatItemKind::ToolCall { .. }))
            .map(|item| item.id.clone())
            .collect();
        assert_eq!(tool_ids.len(), 2);
        assert!(first.items.iter().all(|item| matches!(
            &item.kind,
            ChatItemKind::ToolCall {
                output_preview: None,
                ..
            }
        )));

        let results = [
            json!({
                "step_index": 11,
                "source": "MODEL",
                "type": "GENERIC",
                "status": "DONE",
                "content": "Created At: 2027-01-01T15:12:41+08:00\nCompleted At: 2027-01-01T15:12:42+08:00\nShowing lines 1-1 of 1\nfn a() {}"
            })
            .to_string(),
            json!({
                "step_index": 12,
                "source": "MODEL",
                "type": "GENERIC",
                "status": "DONE",
                "content": "Created At: 2027-01-01T15:12:43+08:00\nCompleted At: 2027-01-01T15:12:44+08:00\nCommand exited with code 0."
            })
            .to_string(),
        ]
        .join("\n")
            + "\n";
        // Stateless tail starting at the GENERIC lines must reconstruct the
        // pending Antigravity tool queue from the preceding planner record.
        let stateless = tail(&path, Some(&first.cursor), 100);
        assert!(stateless.items.is_empty());
        append(&path, &results);
        let second = tail(&path, Some(&stateless.cursor), 100);
        assert_eq!(second.items.len(), 2);
        assert_eq!(second.items[0].id, tool_ids[0]);
        assert_eq!(second.items[1].id, tool_ids[1]);
        assert!(
            matches!(&second.items[0].kind, ChatItemKind::ToolCall { output_preview: Some(out), .. } if out == "fn a() {}")
        );
        assert!(
            matches!(&second.items[1].kind, ChatItemKind::ToolCall { output_preview: Some(out), .. } if out == "Command exited with code 0.")
        );
    }

    #[test]
    fn agy_stateful_tail_preserves_pending_queue() {
        let tmp = TempDir::new("agy-stateful");
        let enc = |s: &str| serde_json::to_string(s).expect("encode agy arg");
        let path = tmp.write(
            ".gemini/antigravity-cli/brain/abc/.system_generated/logs/transcript.jsonl",
            &(json!({
                "step_index": 1,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "tool_calls": [{"name": "read_file", "args": {"Path": enc(r"D:\\repo\\b.rs")}}],
            })
            .to_string()
                + "\n"),
        );
        let mut state = TailState::default();
        let first = tail_events_with_state(&path.to_string_lossy(), None, 100, &mut state)
            .expect("initial tail");
        assert_eq!(first.items.len(), 1);
        let call_id = first.items[0].id.clone();
        append(
            &path,
            &(json!({
                "step_index": 2,
                "source": "MODEL",
                "type": "GENERIC",
                "status": "DONE",
                "content": "Created At: 2027-01-01T15:12:41+08:00\nCompleted At: 2027-01-01T15:12:42+08:00\nShowing lines 1-1 of 1\nfn b() {}"
            })
            .to_string()
                + "\n"),
        );
        let second = tail_events_with_state(
            &path.to_string_lossy(),
            Some(&first.cursor),
            100,
            &mut state,
        )
        .expect("incremental tail");
        assert_eq!(second.items.len(), 1);
        assert_eq!(second.items[0].id, call_id);
        assert!(
            matches!(&second.items[0].kind, ChatItemKind::ToolCall { output_preview: Some(out), .. } if out == "fn b() {}")
        );
    }

    #[test]
    fn agy_result_path_and_read_error_heuristics_avoid_false_positives() {
        assert_eq!(
            parse_agy_result_path(
                "Made 1 replacement in D:\\repo\\src\\lib.rs starting at line 4 (+2/-1 lines)."
            )
            .as_deref(),
            Some("D:\\repo\\src\\lib.rs")
        );
        assert_eq!(
            parse_agy_result_path("Compiling neo-yard in D:\\repo\nFinished dev profile"),
            None
        );
        assert!(parse_agy_command_exit_failed("Command exited with code -1."));
        assert!(!parse_agy_command_exit_failed("Command exited with code 0."));

        // Reading a file whose first line starts with `Error:` must stay Done, not Error.
        let tmp = TempDir::new("agy-read-err");
        let enc = |s: &str| serde_json::to_string(s).unwrap();
        let lines = [
            json!({
                "step_index": 1,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "tool_calls": [{"name": "read_file", "args": {"Path": enc("notes.txt")}}],
            })
            .to_string(),
            json!({
                "step_index": 2,
                "source": "MODEL",
                "type": "GENERIC",
                "status": "DONE",
                "content": "Error: example text inside file"
            })
            .to_string(),
            json!({
                "step_index": 3,
                "source": "SYSTEM",
                "type": "ERROR_MESSAGE",
                "error": null,
                "content": "fallback message"
            })
            .to_string(),
        ]
        .join("\n")
            + "\n";
        let path = tmp.write(
            ".gemini/antigravity-cli/brain/abc/.system_generated/logs/transcript.jsonl",
            &lines,
        );
        let res = tail(&path, None, 100);
        assert!(matches!(
            &res.items[1].kind,
            ChatItemKind::ToolCall {
                name,
                status: ToolStatus::Done,
                ..
            } if name == "Read"
        ));
        assert!(matches!(
            &res.items[2].kind,
            ChatItemKind::SystemNote { text } if text == "fallback message"
        ));
    }

    #[test]
    fn agy_plan_response_extracts_context_usage_and_preserves_across_records() {
        let tmp = TempDir::new("agy-usage");
        let lines = [
            json!({
                "step_index": 1,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "model": "gemini-helium-xhigh",
                "input_tokens": 5412,
                "cache_read_tokens": 358063,
                "output_tokens": 700,
                "created_at": "2027-01-02T15:56:25Z",
                "content": "ok"
            })
            .to_string(),
            // Zero/missing tokens and non-planner records must not erase latest_usage.
            json!({
                "step_index": 2,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "content": "empty usage"
            })
            .to_string(),
            json!({
                "step_index": 3,
                "source": "MODEL",
                "type": "GENERIC",
                "status": "DONE",
                "content": "tool output"
            })
            .to_string(),
            json!({
                "step_index": 4,
                "source": "USER",
                "type": "USER_INPUT",
                "status": "DONE",
                "content": "<USER_REQUEST>next</USER_REQUEST>"
            })
            .to_string(),
        ]
        .join("\n")
            + "\n";
        let path = tmp.write(
            ".gemini/antigravity-cli/brain/usage/.system_generated/logs/transcript.jsonl",
            &lines,
        );
        let res = tail(&path, None, 100);
        let usage = res.context_usage.expect("agy context usage");
        assert_eq!(usage.used_tokens, 364_175);
        assert_eq!(usage.window_tokens, None);
        assert_eq!(usage.model.as_deref(), Some("gemini-helium-xhigh"));

        let claude_usage = extract_agy_usage(
            &json!({
                "type": "PLANNER_RESPONSE",
                "model": "claude-sonnet-4-5",
                "input_tokens": 10_000,
                "cache_read_tokens": 20_000,
                "output_tokens": 500
            }),
            Some(42),
        )
        .expect("claude-on-agy usage");
        assert_eq!(claude_usage.used_tokens, 30_500);
        assert_eq!(claude_usage.window_tokens, Some(200_000));
        assert_eq!(claude_usage.ts_ms, Some(42));
    }
}
