//! Generic incremental JSONL tail engine shared by all line-based adapters.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use serde_json::Value;
use yard_core::{ChatItem, ChatItemKind, TranscriptCursor, TranscriptSource, TranscriptTailResult};

use super::adapters::{self, SourceRuntime};
use super::discovery::sniff_source_file;
use super::shared::*;
use super::types::{CommonState, ItemDraft, RecordCtx};

/// Largest single JSONL line buffered and parsed. Lines above this are
/// skipped with a compact placeholder so the cursor always advances.
const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
/// Files up to this size are parsed from the beginning so small sessions keep
/// their complete history.
const FULL_READ_LIMIT: u64 = 2 * 1024 * 1024;
/// A cursor lagging further than this behind EOF jumps to the recent tail
/// window instead of replaying megabytes of stale history. Kept above
/// `MAX_LINE_BYTES` (8 MiB) so a single large valid JSONL line (e.g. base64
/// payload) never causes a false `truncated_reset`.
const MAX_CATCHUP_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum bytes scanned backward to build the recent-tail window.
const TAIL_WINDOW_MAX_BYTES: u64 = 8 * 1024 * 1024;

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

enum LineRead {
    Eof,
    Partial,
    Complete {
        bytes: Vec<u8>,
        total_len: u64,
        oversized: bool,
    },
}

/// Read one newline-terminated line with a bounded buffer. A trailing partial
/// line at EOF is left unread so the next call can pick it up after append.
fn read_line_bounded(
    reader: &mut BufReader<File>,
    max_bytes: usize,
    line_start: u64,
) -> std::io::Result<LineRead> {
    let mut out = Vec::new();
    let mut total = 0u64;
    let mut oversized = false;
    let mut saw_any = false;
    loop {
        let mut eof = false;
        let (chunk_len, has_newline) = {
            let buf = loop {
                match reader.fill_buf() {
                    Ok(buf) => break buf,
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(err) => return Err(err),
                }
            };
            if buf.is_empty() {
                eof = true;
                (0usize, false)
            } else {
                saw_any = true;
                let (chunk_len, has_newline) = match buf.iter().position(|&b| b == b'\n') {
                    Some(index) => (index + 1, true),
                    None => (buf.len(), false),
                };
                if !oversized {
                    if out.len().saturating_add(chunk_len) > max_bytes {
                        oversized = true;
                        out.clear();
                    } else {
                        out.extend_from_slice(&buf[..chunk_len]);
                    }
                }
                total = total.saturating_add(chunk_len as u64);
                (chunk_len, has_newline)
            }
        };
        if eof {
            if !saw_any {
                return Ok(LineRead::Eof);
            }
            reader.seek(SeekFrom::Start(line_start))?;
            return Ok(LineRead::Partial);
        }
        reader.consume(chunk_len);
        if has_newline {
            return Ok(LineRead::Complete {
                bytes: out,
                total_len: total,
                oversized,
            });
        }
    }
}

enum TailWindowStart {
    /// Clean line boundary to start parsing from.
    Offset(u64),
    /// A single >`TAIL_WINDOW_MAX_BYTES` line is currently mid-write at EOF
    /// (no trailing `\n` yet): keep the caller's cursor intact until `\n` lands.
    IncompleteOversizedLine,
    /// A single complete >`TAIL_WINDOW_MAX_BYTES` line ended at `file_len`.
    CompletedOversizedLine { line_start: u64, total_len: u64 },
}

/// Find a line boundary near EOF so a large initial/catch-up read only parses
/// the most recent records instead of the whole conversation.
fn tail_window_start(
    file: &mut File,
    file_len: u64,
    target_lines: u64,
) -> std::io::Result<TailWindowStart> {
    if file_len == 0 {
        return Ok(TailWindowStart::Offset(0));
    }
    let min_start = file_len.saturating_sub(TAIL_WINDOW_MAX_BYTES);
    let mut buf = vec![0u8; 64 * 1024];
    let mut pos = file_len;
    let mut newlines = 0u64;
    let mut ends_with_newline = false;
    let mut checked_last_byte = false;
    while pos > min_start {
        let read_len = (pos - min_start).min(buf.len() as u64) as usize;
        pos -= read_len as u64;
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut buf[..read_len])?;
        if !checked_last_byte && read_len > 0 {
            checked_last_byte = true;
            ends_with_newline = buf[read_len - 1] == b'\n';
        }
        for index in (0..read_len).rev() {
            if buf[index] == b'\n' {
                newlines += 1;
                if newlines > target_lines {
                    return Ok(TailWindowStart::Offset(pos + index as u64 + 1));
                }
            }
        }
    }
    if min_start == 0 {
        return Ok(TailWindowStart::Offset(0));
    }
    // Cap reached: skip the partial line at min_start so parsing starts clean.
    file.seek(SeekFrom::Start(min_start))?;
    let mut offset = min_start;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(TailWindowStart::IncompleteOversizedLine);
        }
        if let Some(index) = buf[..n].iter().position(|&b| b == b'\n') {
            let next = offset + index as u64 + 1;
            if next >= file_len {
                if ends_with_newline {
                    return Ok(TailWindowStart::CompletedOversizedLine {
                        line_start: min_start,
                        total_len: file_len.saturating_sub(min_start),
                    });
                }
                return Ok(TailWindowStart::IncompleteOversizedLine);
            }
            return Ok(TailWindowStart::Offset(next));
        }
        offset += n as u64;
    }
}

fn push_draft(
    items: &mut Vec<ChatItem>,
    cur: &mut TranscriptCursor,
    draft: ItemDraft,
) {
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

fn skipped_line_draft(path_hash: &str, line_offset: u64, total_len: u64) -> ItemDraft {
    let seed = format!("{path_hash}:{line_offset}");
    ItemDraft {
        id: format!("raw:{seed}"),
        ts_ms: None,
        kind: ChatItemKind::RawFallback {
            text: format!("[日志行过大，已跳过 {total_len} 字节]"),
        },
    }
}

fn parse_line(
    line_bytes: &[u8],
    line_offset: u64,
    path_hash: &str,
    state: &mut TailState,
) -> Vec<ItemDraft> {
    let seed = format!("{path_hash}:{line_offset}");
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
    let file_path = Path::new(path);
    let mut file =
        File::open(file_path).map_err(|e| format!("transcript open `{path}` failed: {e}"))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("transcript metadata `{path}` failed: {e}"))?;
    if !meta.is_file() {
        return Err(format!("transcript path is not a file: `{path}`"));
    }
    let file_len = meta.len();
    let file_id = file_identity_from_file(&file, &meta);
    let mut cur = match cursor {
        Some(existing) if existing.path == path || existing.path.is_empty() => TranscriptCursor {
            path: path.to_owned(),
            ..existing.clone()
        },
        _ => TranscriptCursor::new(path),
    };

    // Fast path: on a hot incremental append where the open handle's file
    // identity matches `cur.inode_or_id` and `file_len > cur.offset`, skip
    // re-reading line 1 from offset 0. Only hash line 1 on initial read,
    // size shrink/equal, or identity change/absence.
    let skip_first_line_check = cur.offset > 0
        && file_len > cur.offset
        && cur.first_line_hash.is_some()
        && cur.inode_or_id.is_some()
        && cur.inode_or_id == file_id;
    let first_line_hash = if skip_first_line_check {
        cur.first_line_hash.clone()
    } else {
        read_first_line_hash_from_file(&mut file)
            .map_err(|e| format!("transcript first line `{path}` failed: {e}"))?
    };
    let sniffed = if state.source == TranscriptSource::Unknown {
        sniff_source_file(file_path)
    } else {
        state.source
    };
    if state.source == TranscriptSource::Unknown && sniffed != TranscriptSource::Unknown {
        state.ensure_source(sniffed);
    }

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
        if cur.first_line_hash.is_some() && cur.first_line_hash != first_line_hash {
            reset = true;
        }
    }
    if reset {
        cur.offset = 0;
        cur.next_seq = 0;
        truncated_reset = true;
        state.reset_parse();
        if sniffed != TranscriptSource::Unknown {
            state.ensure_source(sniffed);
        }
    }
    cur.path = path.to_owned();
    cur.inode_or_id = file_id;
    cur.first_line_hash = first_line_hash;
    if cur.offset > file_len {
        cur.offset = file_len;
    }

    let path_hash = hash_hex(path);
    let limit = max_items.max(1);
    let backlog = file_len.saturating_sub(cur.offset);

    // Large files (or a cursor far behind EOF after a long offline period)
    // jump straight to the most recent window. The phone cache only keeps the
    // newest ~200 items anyway; replaying a 100MB+ history over SSH is what
    // made large-context sessions slow and stalled context usage updates.
    if file_len > FULL_READ_LIMIT && (cur.offset == 0 || backlog > MAX_CATCHUP_BYTES) {
        let mut target_lines = limit.saturating_add(32).clamp(64, 600) as u64;
        let start = match tail_window_start(&mut file, file_len, target_lines)
            .map_err(|e| format!("transcript seek `{path}` failed: {e}"))?
        {
            TailWindowStart::Offset(off) => off,
            TailWindowStart::IncompleteOversizedLine => {
                // Hold cursor intact until the trailing `\n` arrives so we
                // never wipe the UI or advance mid-line.
                return Ok(TranscriptTailResult {
                    items: Vec::new(),
                    cursor: cur,
                    truncated_reset: false,
                    source: state.source,
                    context_usage: state.common.latest_usage.clone(),
                });
            }
            TailWindowStart::CompletedOversizedLine {
                line_start,
                total_len,
            } => {
                let mut items = Vec::with_capacity(1);
                push_draft(
                    &mut items,
                    &mut cur,
                    skipped_line_draft(&path_hash, line_start, total_len),
                );
                cur.offset = file_len;
                return Ok(TranscriptTailResult {
                    items,
                    cursor: cur,
                    truncated_reset,
                    source: state.source,
                    context_usage: state.common.latest_usage.clone(),
                });
            }
        };
        let source = if state.source != TranscriptSource::Unknown {
            state.source
        } else {
            sniffed
        };
        let mut active_start = start;
        let mut drafts: Vec<ItemDraft>;
        let mut consumed: u64;
        loop {
            state.reset_parse();
            if source != TranscriptSource::Unknown {
                state.ensure_source(source);
            }
            file.seek(SeekFrom::Start(active_start))
                .map_err(|e| format!("transcript seek `{path}` failed: {e}"))?;
            let mut reader = BufReader::new(
                file.try_clone()
                    .map_err(|e| format!("transcript clone `{path}` failed: {e}"))?,
            );
            drafts = Vec::new();
            consumed = 0u64;
            let mut needs_restore = state.source == TranscriptSource::Antigravity
                && active_start > 0
                && state.needs_restore();
            loop {
                let line_start = active_start.saturating_add(consumed);
                match read_line_bounded(&mut reader, MAX_LINE_BYTES, line_start)
                    .map_err(|e| format!("transcript read `{path}` failed: {e}"))?
                {
                    LineRead::Eof | LineRead::Partial => break,
                    LineRead::Complete {
                        bytes,
                        total_len,
                        oversized,
                    } => {
                        consumed = consumed.saturating_add(total_len);
                        let trimmed = trim_ascii(&bytes);
                        if needs_restore {
                            if trimmed.windows(9).any(|w| w == b"\"GENERIC\"") {
                                state.restore_state(file_path, path, line_start);
                                needs_restore = false;
                            } else if trimmed
                                .windows(18)
                                .any(|w| w == b"\"PLANNER_RESPONSE\"")
                            {
                                needs_restore = false;
                            }
                        }
                        if oversized {
                            drafts.push(skipped_line_draft(&path_hash, line_start, total_len));
                        } else if !trimmed.is_empty() {
                            drafts.extend(parse_line(trimmed, line_start, &path_hash, state));
                        }
                    }
                }
            }
            // If a burst of >600 non-rendering records (e.g. Claude `progress`
            // or `file-history-snapshot`) produced 0 items, expand once to the
            // full 8 MiB tail window so we don't blank the chat.
            if drafts.is_empty() && active_start > file_len.saturating_sub(TAIL_WINDOW_MAX_BYTES)
                && target_lines < 8_000
            {
                target_lines = 8_000;
                if let Ok(TailWindowStart::Offset(wider)) =
                    tail_window_start(&mut file, file_len, target_lines)
                    && wider < active_start
                {
                    active_start = wider;
                    continue;
                }
            }
            break;
        }
        if drafts.len() > limit {
            let drop_n = drafts.len() - limit;
            drafts.drain(..drop_n);
        }
        let mut items = Vec::with_capacity(drafts.len());
        cur.next_seq = 0;
        for draft in drafts {
            push_draft(&mut items, &mut cur, draft);
        }
        cur.offset = active_start.saturating_add(consumed);
        return Ok(TranscriptTailResult {
            items,
            cursor: cur,
            truncated_reset: true,
            source: state.source,
            context_usage: state.common.latest_usage.clone(),
        });
    }

    let mut items = Vec::new();
    let mut consumed = 0u64;
    if cur.offset < file_len {
        file.seek(SeekFrom::Start(cur.offset))
            .map_err(|e| format!("transcript seek `{path}` failed: {e}"))?;
        let mut reader = BufReader::new(file);
        let mut needs_restore = state.source == TranscriptSource::Antigravity
            && cur.offset > 0
            && state.needs_restore();
        loop {
            let line_start = cur.offset.saturating_add(consumed);
            match read_line_bounded(&mut reader, MAX_LINE_BYTES, line_start)
                .map_err(|e| format!("transcript read `{path}` failed: {e}"))?
            {
                LineRead::Eof | LineRead::Partial => break,
                LineRead::Complete {
                    bytes,
                    total_len,
                    oversized,
                } => {
                    consumed = consumed.saturating_add(total_len);
                    let trimmed = trim_ascii(&bytes);
                    if needs_restore {
                        if trimmed.windows(9).any(|w| w == b"\"GENERIC\"") {
                            state.restore_state(file_path, path, line_start);
                            needs_restore = false;
                        } else if trimmed
                            .windows(18)
                            .any(|w| w == b"\"PLANNER_RESPONSE\"")
                        {
                            needs_restore = false;
                        }
                    }
                    if oversized {
                        let draft = skipped_line_draft(&path_hash, line_start, total_len);
                        push_draft(&mut items, &mut cur, draft);
                    } else if !trimmed.is_empty() {
                        for draft in parse_line(trimmed, line_start, &path_hash, state) {
                            push_draft(&mut items, &mut cur, draft);
                        }
                    }
                    if items.len() >= limit || consumed >= MAX_READ_BYTES as u64 {
                        break;
                    }
                }
            }
        }
        cur.offset = cur.offset.saturating_add(consumed);
    }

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
    use std::fs;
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
    #[test]
    fn huge_line_over_one_megabyte_does_not_stall_cursor() {
        let tmp = TempDir::new("huge-line");
        let huge = "x".repeat(1_100_000);
        let first = json!({
            "type": "assistant",
            "uuid": "a1",
            "message": {
                "id": "m1",
                "role": "assistant",
                "content": [{ "type": "text", "text": huge }]
            }
        })
        .to_string();
        let second = json!({
            "type": "user",
            "uuid": "u1",
            "message": { "role": "user", "content": "after huge line" }
        })
        .to_string();
        let path = tmp.write("huge.jsonl", &format!("{first}\n{second}\n"));
        let len = fs::metadata(&path).unwrap().len();

        let first_result = tail(&path, None, 100);
        assert_eq!(first_result.items.len(), 1);
        assert!(first_result.cursor.offset > 1_100_000);
        assert!(!first_result.truncated_reset);
        // The oversized line consumed the per-call byte budget, but the
        // cursor advanced; the next call immediately picks up the next line.
        let result = tail(&path, Some(&first_result.cursor), 100);
        assert_eq!(result.items.len(), 1);
        assert!(matches!(
            &result.items[0].kind,
            ChatItemKind::UserMessage { text, .. } if text == "after huge line"
        ));
        assert_eq!(result.cursor.offset, len);
        assert!(!result.truncated_reset);

        let third = json!({
            "type": "user",
            "uuid": "u2",
            "message": { "role": "user", "content": "incremental after huge" }
        })
        .to_string();
        append(&path, &format!("{third}\n"));
        let next = tail(&path, Some(&result.cursor), 100);
        assert_eq!(next.items.len(), 1);
        assert!(matches!(
            &next.items[0].kind,
            ChatItemKind::UserMessage { text, .. } if text == "incremental after huge"
        ));
    }

    #[test]
    fn large_file_initial_tail_returns_recent_items_and_context_usage() {
        let tmp = TempDir::new("tail-window");
        let filler = "y".repeat(100_000);
        let mut lines = Vec::new();
        for index in 0..25 {
            lines.push(
                json!({
                    "type": "user",
                    "uuid": format!("u{index}"),
                    "message": { "role": "user", "content": format!("msg-{index} {filler}") }
                })
                .to_string(),
            );
        }
        lines.push(
            json!({
                "type": "assistant",
                "uuid": "a-last",
                "timestamp": "2026-12-31T10:00:00Z",
                "message": {
                    "id": "m-last",
                    "model": "claude-sonnet-4-5-20250929",
                    "role": "assistant",
                    "usage": {
                        "input_tokens": 2000,
                        "cache_creation_input_tokens": 1000,
                        "cache_read_input_tokens": 9000,
                        "output_tokens": 1000
                    },
                    "content": [{ "type": "text", "text": "latest reply" }]
                }
            })
            .to_string(),
        );
        let path = tmp.write("large.jsonl", &(lines.join("\n") + "\n"));
        assert!(fs::metadata(&path).unwrap().len() > 2 * 1024 * 1024);

        let result = tail(&path, None, 5);
        assert!(result.truncated_reset);
        assert_eq!(result.items.len(), 5);
        assert!(matches!(
            &result.items[4].kind,
            ChatItemKind::AssistantText { markdown, .. } if markdown == "latest reply"
        ));
        assert_eq!(result.cursor.offset, fs::metadata(&path).unwrap().len());
        let usage = result.context_usage.expect("usage from recent tail");
        assert_eq!(usage.used_tokens, 13_000);
        assert_eq!(usage.percent(), Some(7));

        // Cursor is at EOF, so a follow-up tail is empty and does not reset.
        let again = tail(&path, Some(&result.cursor), 5);
        assert!(again.items.is_empty());
        assert!(!again.truncated_reset);
    }

}
