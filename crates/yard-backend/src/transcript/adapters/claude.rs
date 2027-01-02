//! Claude Code transcript adapter.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::Path;

use serde_json::Value;
use yard_core::{ChatItemKind, ContextUsage, ToolStatus, TranscriptCandidate, TranscriptSource};

use super::super::discovery::*;
use super::super::shared::*;
use super::super::types::*;

const MAX_CLAUDE_TOOL_CACHE: usize = 256;
const MAX_CLAUDE_BLOCK_UUIDS: usize = 256;

#[derive(Default)]
pub(crate) struct ClaudeState {
    pub(crate) tools: HashMap<String, ToolMeta>,
    pub(crate) tool_order: VecDeque<String>,
    pub(crate) msg_block_uuids: HashMap<(String, u8, usize), String>,
    pub(crate) msg_block_order: VecDeque<(String, u8, usize)>,
}

impl ClaudeState {
    fn remember_tool(&mut self, key: String, meta: ToolMeta) {
        if !self.tools.contains_key(&key) {
            self.tool_order.push_back(key.clone());
            while self.tool_order.len() > MAX_CLAUDE_TOOL_CACHE {
                if let Some(oldest) = self.tool_order.pop_front() {
                    self.tools.remove(&oldest);
                }
            }
        }
        self.tools.insert(key, meta);
    }

    fn disambiguate_block_id(
        &mut self,
        base: &str,
        kind_tag: u8,
        kind_name: &str,
        index: usize,
        uuid: Option<&str>,
    ) -> String {
        let Some(uuid) = uuid.filter(|s| !s.is_empty()) else {
            return format!("claude:msg:{base}:{index}:{kind_name}");
        };
        let key = (base.to_owned(), kind_tag, index);
        if let Some(first_uuid) = self.msg_block_uuids.get(&key) {
            if first_uuid == uuid {
                format!("claude:msg:{base}:{index}:{kind_name}")
            } else {
                format!("claude:msg:{base}:{uuid}:{index}:{kind_name}")
            }
        } else {
            self.msg_block_order.push_back(key.clone());
            self.msg_block_uuids.insert(key, uuid.to_owned());
            while self.msg_block_order.len() > MAX_CLAUDE_BLOCK_UUIDS {
                if let Some(oldest) = self.msg_block_order.pop_front() {
                    self.msg_block_uuids.remove(&oldest);
                }
            }
            format!("claude:msg:{base}:{index}:{kind_name}")
        }
    }
}

pub(crate) struct ClaudeAdapter;

impl JsonlAdapter for ClaudeAdapter {
    type State = ClaudeState;

    fn collect_candidates(&self, ctx: &DiscoveryCtx<'_>, out: &mut CandidateMap) {
        if let Some(projects) = ctx.claude_projects {
            collect_claude_candidates(projects, ctx, out);
        }
    }

    fn parse_record(
        &self,
        value: &Value,
        ctx: &mut RecordCtx<'_>,
        state: &mut Self::State,
    ) -> Vec<ItemDraft> {
        parse_claude_record(value, state, ctx.common, ctx.seed, ctx.ts_ms)
    }
}

fn collect_claude_candidates(projects: &Path, ctx: &DiscoveryCtx<'_>, out: &mut CandidateMap) {
    let mut encoded_dirs = vec![
        encode_claude_dir_slash(ctx.cwd),
        encode_claude_dir_alnum(ctx.cwd),
    ];
    if let Ok(canon) = fs::canonicalize(ctx.cwd) {
        let canon_str = canon.to_string_lossy();
        let stripped = canon_str.strip_prefix(r"\\?\").unwrap_or(&canon_str);
        encoded_dirs.push(encode_claude_dir_slash(stripped));
        encoded_dirs.push(encode_claude_dir_alnum(stripped));
    }
    encoded_dirs.sort();
    encoded_dirs.dedup();
    for encoded in encoded_dirs {
        let dir = projects.join(encoded);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !is_jsonl_file(&path) {
                continue;
            }
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let mtime_ms = meta.modified().ok().map(system_time_ms);
            let (score, reason) = heuristic_score(
                TranscriptSource::Claude,
                mtime_ms,
                ctx.start_ts_ms,
                ctx.app_hint,
                true,
            );
            upsert_candidate(
                out,
                TranscriptCandidate {
                    path: path.to_string_lossy().into_owned(),
                    source: TranscriptSource::Claude,
                    mtime_ms,
                    session_start_ms: None,
                    score,
                    reason,
                    size_bytes: meta.len(),
                },
            );
        }
    }
}

pub(crate) fn encode_claude_dir_slash(cwd: &str) -> String {
    normalize_cwd(cwd)
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':') {
                '-'
            } else {
                c
            }
        })
        .collect()
}

pub(crate) fn encode_claude_dir_alnum(cwd: &str) -> String {
    normalize_cwd(cwd)
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

pub(crate) fn extract_claude_usage(value: &Value, ts_ms: Option<u64>) -> Option<ContextUsage> {
    if value.get("isSidechain") == Some(&Value::Bool(true)) {
        return None;
    }
    let message = value.get("message")?;
    let usage = message.get("usage")?;
    let model = message
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    if model.as_deref() == Some("<synthetic>") {
        return None;
    }
    let used_tokens = json_u64(usage, "input_tokens")
        .saturating_add(json_u64(usage, "cache_creation_input_tokens"))
        .saturating_add(json_u64(usage, "cache_read_input_tokens"))
        .saturating_add(json_u64(usage, "output_tokens"));
    if used_tokens == 0 {
        return None;
    }
    let window_tokens = infer_context_window(model.as_deref());
    Some(ContextUsage {
        used_tokens,
        window_tokens,
        model,
        ts_ms,
    })
}

pub(crate) fn parse_claude_user(
    value: &Value,
    state: &mut ClaudeState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    let uuid = value.get("uuid").and_then(Value::as_str);
    let message_id = uuid
        .map(|u| format!("claude:user:{u}"))
        .unwrap_or_else(|| format!("claude:user:{seed}"));
    let content = value
        .pointer("/message/content")
        .or_else(|| value.get("content"));
    let mut texts = Vec::new();
    let mut attachments = Vec::new();
    let mut drafts = Vec::new();
    match content {
        Some(Value::String(text)) => texts.push(text.clone()),
        Some(Value::Array(blocks)) => {
            for (index, block) in blocks.iter().enumerate() {
                match block {
                    Value::String(text) => texts.push(text.clone()),
                    Value::Object(_) => {
                        let block_type = block.get("type").and_then(Value::as_str).unwrap_or("");
                        match block_type {
                            "text" => {
                                if let Some(text) = block.get("text").and_then(Value::as_str) {
                                    texts.push(text.to_owned());
                                }
                            }
                            "tool_result" => drafts.push(parse_claude_tool_result(
                                block, value, state, seed, index, ts_ms,
                            )),
                            "image" | "document" | "audio" => {
                                attachments.push(describe_attachment(block, block_type));
                            }
                            _ => drafts.push(ItemDraft {
                                id: format!("claude:raw:{seed}:{index}"),
                                ts_ms,
                                kind: ChatItemKind::RawFallback {
                                    text: bounded_json_preview(block, MAX_PREVIEW_CHARS),
                                },
                            }),
                        }
                    }
                    other => drafts.push(ItemDraft {
                        id: format!("claude:raw:{seed}:{index}"),
                        ts_ms,
                        kind: ChatItemKind::RawFallback {
                            text: bounded_json_preview(other, MAX_PREVIEW_CHARS),
                        },
                    }),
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
    if !text.trim().is_empty() || !attachments.is_empty() {
        drafts.insert(
            0,
            ItemDraft {
                id: message_id,
                ts_ms,
                kind: ChatItemKind::UserMessage {
                    text: text.trim().to_owned(),
                    attachments,
                },
            },
        );
    }
    drafts
}

pub(crate) fn parse_claude_tool_use(
    block: &Value,
    state: &mut ClaudeState,
    seed: &str,
    index: usize,
    ts_ms: Option<u64>,
) -> ItemDraft {
    let raw_id = block.get("id").and_then(Value::as_str).unwrap_or("");
    let key = if raw_id.is_empty() {
        format!("{seed}:{index}")
    } else {
        raw_id.to_owned()
    };
    let name = block
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Tool")
        .to_owned();
    let input = block.get("input").cloned().unwrap_or(Value::Null);
    let file_path = extract_file_path(&input);
    let diff_stats = tool_input_diff_stats(&name, &input);
    let diff = tool_input_diff(&name, &input);
    let summary = summarize_tool_input(&name, &input, file_path.as_deref());
    let input_preview = if input.is_null() || input.as_object().is_some_and(|obj| obj.is_empty()) {
        None
    } else {
        Some(bounded_json_preview(&input, MAX_PREVIEW_CHARS))
    };
    state.remember_tool(
        key.clone(),
        ToolMeta {
            name: name.clone(),
            summary: summary.clone(),
            input_preview: input_preview.clone(),
            file_path: file_path.clone(),
            diff_stats,
            diff: diff.clone(),
        },
    );
    ItemDraft {
        id: format!("claude:tool:{key}"),
        ts_ms,
        kind: ChatItemKind::ToolCall {
            name,
            summary,
            input_preview,
            output_preview: None,
            status: ToolStatus::Running,
            diff_stats,
            file_path,
            diff,
        },
    }
}

pub(crate) fn parse_claude_tool_result(
    block: &Value,
    record: &Value,
    state: &mut ClaudeState,
    seed: &str,
    index: usize,
    ts_ms: Option<u64>,
) -> ItemDraft {
    let raw_id = block
        .get("tool_use_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    let key = if raw_id.is_empty() {
        format!("{seed}:result:{index}")
    } else {
        raw_id.to_owned()
    };
    let context = state.tools.get(&key).cloned();
    let output = content_to_text(block.get("content").unwrap_or(&Value::Null));
    let is_error = block
        .get("is_error")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let status = if is_error {
        ToolStatus::Error
    } else {
        ToolStatus::Done
    };
    let tool_result = record.get("toolUseResult");
    let file_path = tool_result
        .and_then(extract_file_path)
        .or_else(|| context.as_ref().and_then(|c| c.file_path.clone()));
    let diff_stats = tool_result
        .and_then(tool_result_diff_stats)
        .or_else(|| context.as_ref().and_then(|c| c.diff_stats));
    let diff = tool_result
        .and_then(tool_result_diff)
        .or_else(|| context.as_ref().and_then(|c| c.diff.clone()));
    let name = context
        .as_ref()
        .map(|c| c.name.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Tool".to_owned());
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
    ItemDraft {
        id: format!("claude:tool:{key}"),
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
    }
}

pub(crate) fn parse_claude_assistant(
    value: &Value,
    state: &mut ClaudeState,
    common: &mut CommonState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    if let Some(usage) = extract_claude_usage(value, ts_ms) {
        record_usage(common, usage);
    }
    let message = value.get("message");
    let record_uuid = value.get("uuid").and_then(Value::as_str);
    let base = message
        .and_then(|m| m.get("id"))
        .and_then(Value::as_str)
        .or(record_uuid)
        .map(str::to_owned)
        .unwrap_or_else(|| seed.to_owned());
    let content = message
        .and_then(|m| m.get("content"))
        .or_else(|| value.get("content"));
    let mut drafts = Vec::new();
    match content {
        Some(Value::String(text)) => {
            if !text.trim().is_empty() {
                let id = state.disambiguate_block_id(&base, 1, "text", 0, record_uuid);
                drafts.push(ItemDraft {
                    id,
                    ts_ms,
                    kind: ChatItemKind::AssistantText {
                        markdown: text.clone(),
                        streaming: false,
                    },
                });
            }
        }
        Some(Value::Array(blocks)) => {
            for (index, block) in blocks.iter().enumerate() {
                let block_type = block.get("type").and_then(Value::as_str).unwrap_or("");
                match block_type {
                    "text" => {
                        let text = block.get("text").and_then(Value::as_str).unwrap_or("");
                        if !text.trim().is_empty() {
                            let id =
                                state.disambiguate_block_id(&base, 1, "text", index, record_uuid);
                            drafts.push(ItemDraft {
                                id,
                                ts_ms,
                                kind: ChatItemKind::AssistantText {
                                    markdown: text.to_owned(),
                                    streaming: false,
                                },
                            });
                        }
                    }
                    "thinking" => {
                        let text = block
                            .get("thinking")
                            .and_then(Value::as_str)
                            .or_else(|| block.get("text").and_then(Value::as_str))
                            .unwrap_or("");
                        if !text.trim().is_empty() {
                            let id = state.disambiguate_block_id(
                                &base,
                                2,
                                "thinking",
                                index,
                                record_uuid,
                            );
                            drafts.push(ItemDraft {
                                id,
                                ts_ms,
                                kind: ChatItemKind::Thought {
                                    text: text.to_owned(),
                                    duration_ms: None,
                                },
                            });
                        }
                    }
                    "tool_use" => {
                        drafts.push(parse_claude_tool_use(block, state, seed, index, ts_ms))
                    }
                    _ => drafts.push(ItemDraft {
                        id: format!("claude:raw:{seed}:{index}"),
                        ts_ms,
                        kind: ChatItemKind::RawFallback {
                            text: bounded_json_preview(block, MAX_PREVIEW_CHARS),
                        },
                    }),
                }
            }
        }
        Some(other) => {
            let text = content_to_text(other);
            if !text.trim().is_empty() {
                let id = state.disambiguate_block_id(&base, 1, "text", 0, record_uuid);
                drafts.push(ItemDraft {
                    id,
                    ts_ms,
                    kind: ChatItemKind::AssistantText {
                        markdown: text,
                        streaming: false,
                    },
                });
            }
        }
        None => {}
    }
    drafts
}

pub(crate) fn parse_claude_system(value: &Value, seed: &str, ts_ms: Option<u64>) -> Vec<ItemDraft> {
    let uuid = value.get("uuid").and_then(Value::as_str);
    let id = uuid
        .map(|u| format!("claude:system:{u}"))
        .unwrap_or_else(|| format!("claude:system:{seed}"));
    let text = value
        .get("content")
        .and_then(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Array(_) | Value::Object(_) => Some(content_to_text(v)),
            _ => None,
        })
        .or_else(|| {
            value
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .or_else(|| {
            value
                .get("subtype")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default();
    if text.trim().is_empty() {
        return Vec::new();
    }
    vec![ItemDraft {
        id,
        ts_ms,
        kind: ChatItemKind::SystemNote {
            text: text.trim().to_owned(),
        },
    }]
}

pub(crate) fn parse_claude_record(
    value: &Value,
    state: &mut ClaudeState,
    common: &mut CommonState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    match value.get("type").and_then(Value::as_str).unwrap_or("") {
        "user" => parse_claude_user(value, state, seed, ts_ms),
        "assistant" => parse_claude_assistant(value, state, common, seed, ts_ms),
        "system" => parse_claude_system(value, seed, ts_ms),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::test_support::*;
    use serde_json::json;
    use yard_core::{ChatItemKind, ToolStatus};

    #[test]
    fn claude_streaming_tool_blocks_and_unknown_fallback() {
        let tmp = TempDir::new("claude");
        let lines = [
            json!({
                "type": "user",
                "uuid": "u1",
                "timestamp": "2026-12-30T10:00:00.000Z",
                "sessionId": "s1",
                "message": { "role": "user", "content": "Fix the bug" }
            })
            .to_string(),
            json!({
                "type": "assistant",
                "uuid": "a1",
                "timestamp": "2026-12-30T10:00:01.500Z",
                "message": {
                    "id": "msg_1",
                    "role": "assistant",
                    "content": [
                        { "type": "thinking", "thinking": "Let me check the file" },
                        { "type": "text", "text": "I will edit it." },
                        {
                            "type": "tool_use",
                            "id": "toolu_1",
                            "name": "Edit",
                            "input": {
                                "file_path": "src/main.rs",
                                "old_string": "a\nb",
                                "new_string": "a\nc\nd"
                            }
                        }
                    ]
                }
            })
            .to_string(),
            json!({
                "type": "user",
                "uuid": "u2",
                "timestamp": "2026-12-30T10:00:02.000Z",
                "message": {
                    "role": "user",
                    "content": [
                        {
                            "type": "tool_result",
                            "tool_use_id": "toolu_1",
                            "content": "Updated",
                            "is_error": false
                        }
                    ]
                },
                "toolUseResult": {
                    "filePath": "src/main.rs",
                    "structuredPatch": [
                        { "lines": [" ctx", "-old", "+new1", "+new2"] }
                    ]
                }
            })
            .to_string(),
            json!({
                "type": "assistant",
                "uuid": "a2",
                "timestamp": "2026-12-30T10:00:03.000Z",
                "message": {
                    "id": "msg_2",
                    "role": "assistant",
                    "content": [{ "type": "mystery_block", "foo": 1 }]
                }
            })
            .to_string(),
            json!({
                "type": "system",
                "uuid": "sys1",
                "timestamp": "2026-12-30T10:00:04.000Z",
                "content": "Conversation compacted"
            })
            .to_string(),
        ];
        let path = tmp.write("claude-session.jsonl", &(lines.join("\n") + "\n"));

        let result = tail(&path, None, 200);
        assert_eq!(result.source, TranscriptSource::Claude);
        assert!(!result.truncated_reset);
        assert_eq!(result.items.len(), 7);
        for (index, item) in result.items.iter().enumerate() {
            assert_eq!(item.seq, index as u64 + 1);
            assert!(item.ts_ms.is_some());
        }
        assert_eq!(
            result.items[0].kind,
            ChatItemKind::UserMessage {
                text: "Fix the bug".into(),
                attachments: vec![],
            }
        );
        assert!(matches!(
            &result.items[1].kind,
            ChatItemKind::Thought { text, .. } if text == "Let me check the file"
        ));
        assert!(matches!(
            &result.items[2].kind,
            ChatItemKind::AssistantText { markdown, streaming: false } if markdown == "I will edit it."
        ));
        match &result.items[3].kind {
            ChatItemKind::ToolCall {
                name,
                summary,
                status,
                diff_stats,
                file_path,
                ..
            } => {
                assert_eq!(name, "Edit");
                assert_eq!(summary, "src/main.rs");
                assert_eq!(*status, ToolStatus::Running);
                assert_eq!(*diff_stats, Some((3, 2)));
                assert_eq!(file_path.as_deref(), Some("src/main.rs"));
            }
            other => panic!("unexpected item 3: {other:?}"),
        }
        let tool_use_id = result.items[3].id.clone();
        match &result.items[4].kind {
            ChatItemKind::ToolCall {
                name,
                status,
                output_preview,
                diff_stats,
                file_path,
                ..
            } => {
                assert_eq!(name, "Edit");
                assert_eq!(*status, ToolStatus::Done);
                assert_eq!(output_preview.as_deref(), Some("Updated"));
                assert_eq!(*diff_stats, Some((2, 1)));
                assert_eq!(file_path.as_deref(), Some("src/main.rs"));
            }
            other => panic!("unexpected item 4: {other:?}"),
        }
        assert_eq!(result.items[4].id, tool_use_id);
        assert!(matches!(
            &result.items[5].kind,
            ChatItemKind::RawFallback { text } if text.contains("mystery_block")
        ));
        assert!(matches!(
            &result.items[6].kind,
            ChatItemKind::SystemNote { text } if text == "Conversation compacted"
        ));
        assert_eq!(result.cursor.offset, fs::metadata(&path).unwrap().len());
        assert_eq!(result.cursor.next_seq, 8);
        assert!(result.cursor.first_line_hash.is_some());

        let again = tail(&path, Some(&result.cursor), 200);
        assert!(again.items.is_empty());
        assert!(!again.truncated_reset);
        assert_eq!(again.cursor.offset, result.cursor.offset);
        assert_eq!(again.cursor.next_seq, 8);
    }

    #[test]
    fn claude_multiline_same_message_id_disambiguates_and_ignores_sidechain_usage() {
        let tmp = TempDir::new("claude-multiline");
        let lines = [
            json!({
                "type": "assistant",
                "uuid": "u_a",
                "timestamp": "2026-12-30T10:00:01.000Z",
                "message": {
                    "id": "msg_shared",
                    "model": "claude-sonnet-4-5",
                    "usage": { "input_tokens": 1000, "output_tokens": 50 },
                    "content": [{ "type": "text", "text": "Part one." }]
                }
            })
            .to_string(),
            json!({
                "type": "assistant",
                "uuid": "u_b",
                "timestamp": "2026-12-30T10:00:02.000Z",
                "message": {
                    "id": "msg_shared",
                    "model": "claude-sonnet-4-5",
                    "content": [{ "type": "text", "text": "Part two." }]
                }
            })
            .to_string(),
            json!({
                "type": "assistant",
                "uuid": "u_side",
                "isSidechain": true,
                "timestamp": "2026-12-30T10:00:03.000Z",
                "message": {
                    "id": "msg_side",
                    "model": "claude-haiku-4-5",
                    "usage": { "input_tokens": 99999, "output_tokens": 1 },
                    "content": []
                }
            })
            .to_string(),
        ];
        let path = tmp.write("claude-multi.jsonl", &(lines.join("\n") + "\n"));
        let res = tail(&path, None, 100);
        assert_eq!(res.items.len(), 2);
        assert_ne!(res.items[0].id, res.items[1].id);
        let usage = res.context_usage.expect("main usage kept");
        assert_eq!(usage.used_tokens, 1050);
    }
}
