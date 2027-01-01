//! Generic incremental JSONL tail engine shared by all line-based adapters.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};

use serde_json::Value;
use yard_core::{ChatItem, ChatItemKind, TranscriptCursor, TranscriptSource, TranscriptTailResult};

use super::adapters::{self, SourceRuntime};
use super::discovery::sniff_source_file;
use super::shared::*;
use super::types::{CommonState, ItemDraft, RecordCtx};

/// Reusable incremental parser state for a streaming transcript watch.
/// Keeps cross-chunk state (source + per-adapter parser state + usage).
pub struct TailState {
    path: String,
    source: TranscriptSource,
    runtime: Option<SourceRuntime>,
    common: CommonState,
}

impl Default for TailState {
    fn default() -> Self {
        Self {
            path: String::new(),
            source: TranscriptSource::Unknown,
            runtime: None,
            common: CommonState::default(),
        }
    }
}

impl TailState {
    pub fn reset(&mut self) {
        self.path.clear();
        self.source = TranscriptSource::Unknown;
        self.runtime = None;
        self.common = CommonState::default();
    }

    fn reset_parse(&mut self) {
        self.source = TranscriptSource::Unknown;
        self.runtime = None;
        self.common = CommonState::default();
    }

    fn ensure_source(&mut self, source: TranscriptSource) {
        if self.source != source
            || (self.runtime.is_none()
                && !matches!(
                    source,
                    TranscriptSource::OpenCode | TranscriptSource::Unknown
                ))
        {
            self.source = source;
            self.runtime = SourceRuntime::new(source);
        }
    }

    fn parse_record(&mut self, value: &Value, seed: &str, ts_ms: Option<u64>) -> Vec<ItemDraft> {
        let runtime = &mut self.runtime;
        let common = &mut self.common;
        let mut ctx = RecordCtx {
            seed,
            ts_ms,
            common,
        };
        match runtime.as_mut() {
            Some(runtime) => runtime.parse_record(value, &mut ctx),
            None => Vec::new(),
        }
    }

    fn restore_state(&mut self, path: &std::path::Path, path_label: &str, offset: u64) {
        if let Some(runtime) = self.runtime.as_mut() {
            runtime.restore_state(path, path_label, offset);
        }
    }

    fn needs_restore(&self) -> bool {
        self.runtime
            .as_ref()
            .is_some_and(|runtime| runtime.needs_restore())
    }
}

fn parse_line(
    line_bytes: &[u8],
    line_offset: u64,
    path: &str,
    state: &mut TailState,
) -> Vec<ItemDraft> {
    let seed = format!("{}:{}", hash_hex(path), line_offset);
    let value: Value = match serde_json::from_slice(line_bytes) {
        Ok(value) => value,
        Err(_) => {
            let text = String::from_utf8_lossy(line_bytes);
            return vec![ItemDraft {
                id: format!("raw:{seed}"),
                ts_ms: None,
                kind: ChatItemKind::RawFallback {
                    text: truncate_chars(text.trim(), MAX_PREVIEW_CHARS),
                },
            }];
        }
    };
    if state.source == TranscriptSource::Unknown
        && let Some(detected) = adapters::detect_record_source(&value)
    {
        state.ensure_source(detected);
    }
    let ts_ms = parse_timestamp_ms(value.get("timestamp").or_else(|| value.get("created_at")));
    state.parse_record(&value, &seed, ts_ms)
}

pub fn tail_events(
    path: &str,
    cursor: Option<&TranscriptCursor>,
    max_items: usize,
) -> Result<TranscriptTailResult, String> {
    let mut state = TailState::default();
    tail_events_with_state(path, cursor, max_items, &mut state)
}

/// Incremental variant of [`tail_events`] that preserves cross-call parser
/// state (notably Antigravity's pending tool-call queue) across polls.
pub fn tail_events_with_state(
    path: &str,
    cursor: Option<&TranscriptCursor>,
    max_items: usize,
    state: &mut TailState,
) -> Result<TranscriptTailResult, String> {
    if let Some(result) = adapters::tail_opencode_virtual(path, cursor, max_items) {
        return result;
    }
    if state.path != path {
        state.reset();
        state.path = path.to_owned();
    }
    let file_path = std::path::Path::new(path);
    let meta =
        fs::metadata(file_path).map_err(|e| format!("transcript metadata `{path}` failed: {e}"))?;
    if !meta.is_file() {
        return Err(format!("transcript path is not a file: `{path}`"));
    }
    let file_len = meta.len();
    let file_id = file_identity(&meta);
    let first_line_hash = read_first_line_hash(file_path)
        .map_err(|e| format!("transcript first line `{path}` failed: {e}"))?;
    let sniffed = sniff_source_file(file_path);
    if state.source == TranscriptSource::Unknown && sniffed != TranscriptSource::Unknown {
        state.ensure_source(sniffed);
    }
    let mut cur = match cursor {
        Some(existing) if existing.path == path || existing.path.is_empty() => TranscriptCursor {
            path: path.to_owned(),
            ..existing.clone()
        },
        _ => TranscriptCursor::new(path),
    };

    let mut truncated_reset = false;
    let mut reset = false;
    if cur.offset > 0 {
        if file_len < cur.offset {
            reset = true;
        }
        if let (Some(old), Some(new)) = (cur.inode_or_id.as_deref(), file_id.as_deref())
            && old != new
        {
            reset = true;
        }
        if let (Some(old), Some(new)) = (cur.first_line_hash.as_deref(), first_line_hash.as_deref())
            && old != new
        {
            reset = true;
        }
    }
    if reset {
        cur.offset = 0;
        cur.next_seq = 0;
        truncated_reset = true;
        state.reset_parse();
    }
    cur.path = path.to_owned();
    cur.inode_or_id = file_id;
    cur.first_line_hash = first_line_hash;
    if cur.offset > file_len {
        cur.offset = file_len;
    }

    let remaining = file_len.saturating_sub(cur.offset);
    let read_cap = remaining.min(MAX_READ_BYTES as u64) as usize;
    let mut buffer = vec![0u8; read_cap];
    let mut filled = 0usize;
    if read_cap > 0 {
        let mut file =
            File::open(file_path).map_err(|e| format!("transcript open `{path}` failed: {e}"))?;
        file.seek(SeekFrom::Start(cur.offset))
            .map_err(|e| format!("transcript seek `{path}` failed: {e}"))?;
        while filled < read_cap {
            match file.read(&mut buffer[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) => return Err(format!("transcript read `{path}` failed: {e}")),
            }
        }
    }
    buffer.truncate(filled);

    if state.source == TranscriptSource::Antigravity
        && cur.offset > 0
        && state.needs_restore()
        && buffer.windows(9).any(|window| window == b"\"GENERIC\"")
    {
        state.restore_state(file_path, path, cur.offset);
    }

    let limit = max_items.max(1);
    let mut items = Vec::new();
    let mut consumed = 0usize;
    let mut line_start = 0usize;
    while line_start < buffer.len() {
        let Some(relative_newline) = buffer[line_start..].iter().position(|&b| b == b'\n') else {
            break;
        };
        let line_end = line_start + relative_newline + 1;
        let line_offset = cur.offset + consumed as u64;
        let trimmed = trim_ascii(&buffer[line_start..line_start + relative_newline]);
        if !trimmed.is_empty() {
            let drafts = parse_line(trimmed, line_offset, path, state);
            for draft in drafts {
                if cur.next_seq == 0 {
                    cur.next_seq = 1;
                }
                items.push(ChatItem {
                    id: draft.id,
                    seq: cur.next_seq,
                    ts_ms: draft.ts_ms,
                    kind: draft.kind,
                });
                cur.next_seq += 1;
            }
        }
        consumed = line_end;
        line_start = line_end;
        if items.len() >= limit {
            break;
        }
    }
    cur.offset = cur.offset.saturating_add(consumed as u64);

    Ok(TranscriptTailResult {
        items,
        cursor: cur,
        truncated_reset,
        source: state.source,
        context_usage: state.common.latest_usage.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::test_support::*;
    use serde_json::json;
    use yard_core::{ChatItemKind, TranscriptSource};

    #[test]
    fn half_line_buffering_and_incremental_offsets() {
        let tmp = TempDir::new("incremental");
        let first = json!({
            "type": "user",
            "uuid": "u1",
            "message": { "role": "user", "content": "hi" }
        })
        .to_string();
        let second = json!({
            "type": "assistant",
            "uuid": "a1",
            "message": {
                "id": "m1",
                "role": "assistant",
                "content": [{ "type": "text", "text": "hello" }]
            }
        })
        .to_string();
        let split = second.len() / 2;
        let path = tmp.write("stream.jsonl", &format!("{first}\n{}", &second[..split]));

        let first_result = tail(&path, None, 100);
        assert_eq!(first_result.items.len(), 1);
        assert_eq!(first_result.cursor.offset as usize, first.len() + 1);
        assert_eq!(first_result.cursor.next_seq, 2);

        append(&path, &format!("{}\n", &second[split..]));
        let second_result = tail(&path, Some(&first_result.cursor), 100);
        assert_eq!(second_result.items.len(), 1);
        assert_eq!(second_result.items[0].seq, 2);
        assert_eq!(second_result.items[0].id, "claude:msg:m1:0:text");
        assert_eq!(
            second_result.cursor.offset,
            fs::metadata(&path).unwrap().len()
        );

        let third = json!({
            "type": "system",
            "uuid": "sys1",
            "content": "note"
        })
        .to_string();
        let fourth = json!({
            "type": "user",
            "uuid": "u2",
            "message": { "role": "user", "content": "next" }
        })
        .to_string();
        append(&path, &format!("{third}\n{fourth}\n"));

        let limited = tail(&path, Some(&second_result.cursor), 1);
        assert_eq!(limited.items.len(), 1);
        assert!(matches!(
            &limited.items[0].kind,
            ChatItemKind::SystemNote { .. }
        ));
        assert_eq!(limited.items[0].seq, 3);
        assert_eq!(limited.cursor.next_seq, 4);

        let rest = tail(&path, Some(&limited.cursor), 100);
        assert_eq!(rest.items.len(), 1);
        assert_eq!(rest.items[0].seq, 4);
        assert!(matches!(
            &rest.items[0].kind,
            ChatItemKind::UserMessage { text, .. } if text == "next"
        ));
    }

    #[test]
    fn truncation_and_first_line_change_signal_reset() {
        let tmp = TempDir::new("rotate");
        let line_a = json!({
            "type": "user",
            "uuid": "a",
            "message": { "role": "user", "content": "alpha" }
        })
        .to_string();
        let line_b = json!({
            "type": "assistant",
            "uuid": "b",
            "message": { "id": "b1", "role": "assistant", "content": [{ "type": "text", "text": "beta" }] }
        })
        .to_string();
        let path = tmp.write("rotate.jsonl", &format!("{line_a}\n{line_b}\n"));
        let first = tail(&path, None, 100);
        assert_eq!(first.items.len(), 2);
        assert_eq!(first.cursor.next_seq, 3);

        // Truncate to a shorter file with a different first line.
        let line_c = json!({
            "type": "user",
            "uuid": "c",
            "message": { "role": "user", "content": "gamma" }
        })
        .to_string();
        fs::write(&path, format!("{line_c}\n")).expect("overwrite shorter");
        let reset = tail(&path, Some(&first.cursor), 100);
        assert!(reset.truncated_reset);
        assert_eq!(reset.items.len(), 1);
        assert_eq!(reset.items[0].seq, 1);
        assert_eq!(
            reset.items[0].kind,
            ChatItemKind::UserMessage {
                text: "gamma".into(),
                attachments: vec![],
            }
        );

        // Same file length but different first line must also reset via hash.
        let line_d = json!({
            "type": "user",
            "uuid": "d",
            "message": { "role": "user", "content": "delta" }
        })
        .to_string();
        fs::write(&path, format!("{line_d}\n")).expect("overwrite same length");
        let hash_reset = tail(&path, Some(&reset.cursor), 100);
        assert!(hash_reset.truncated_reset);
        assert_eq!(hash_reset.items.len(), 1);
        assert!(matches!(
            &hash_reset.items[0].kind,
            ChatItemKind::UserMessage { text, .. } if text == "delta"
        ));
    }

    #[test]
    fn unknown_block_and_malformed_line_fall_back_to_raw() {
        let tmp = TempDir::new("fallback");
        let unknown = json!({
            "type": "assistant",
            "uuid": "u1",
            "message": {
                "id": "m1",
                "role": "assistant",
                "content": [{ "type": "future_block", "payload": { "x": 1 } }]
            }
        })
        .to_string();
        let path = tmp.write("fallback.jsonl", &format!("{unknown}\n{{not json\n"));
        let result = tail(&path, None, 100);
        assert_eq!(result.source, TranscriptSource::Claude);
        assert_eq!(result.items.len(), 2);
        assert!(matches!(
            &result.items[0].kind,
            ChatItemKind::RawFallback { text } if text.contains("future_block")
        ));
        assert!(matches!(
            &result.items[1].kind,
            ChatItemKind::RawFallback { text } if text.contains("not json")
        ));
    }
}
