//! OpenCode v2 SQLite transcript adapter (read-only via Python sqlite3).

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use serde_json::Value;
use yard_core::{
    ChatItem, ChatItemKind, ContextUsage, ToolStatus, TranscriptCandidate, TranscriptCursor,
    TranscriptSource, TranscriptTailResult,
};

use super::super::discovery::*;
use super::super::shared::*;
use super::super::types::*;

pub(crate) struct OpenCodeAdapter;

impl OpenCodeAdapter {
    pub(crate) fn collect_candidates(&self, ctx: &DiscoveryCtx<'_>, out: &mut CandidateMap) {
        if let Some(db) = ctx.opencode_db {
            collect_opencode_candidates(
                db,
                ctx.cwd,
                ctx.app_hint,
                ctx.pid_hint,
                ctx.start_ts_ms,
                out,
            );
        }
    }
}

pub(crate) const OPENCODE_DB_PREFIX: &str = "opencode-db://";

pub(crate) fn parse_opencode_virtual_path(path: &str) -> Option<(&str, &str)> {
    let rest = path.strip_prefix(OPENCODE_DB_PREFIX)?;
    let (db_path, session_id) = rest.rsplit_once('#')?;
    if db_path.is_empty() || session_id.is_empty() {
        return None;
    }
    Some((db_path, session_id))
}

static PYTHON_BIN: OnceLock<Option<&'static str>> = OnceLock::new();

fn resolve_python_bin() -> Option<&'static str> {
    *PYTHON_BIN.get_or_init(|| {
        for bin in ["python3", "python"] {
            let mut cmd = std::process::Command::new(bin);
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000);
            }
            cmd.arg("--version");
            if cmd.output().is_ok_and(|out| out.status.success()) {
                return Some(bin);
            }
        }
        None
    })
}

pub(crate) fn run_readonly_sqlite_python(script: &str, args: &[&str]) -> Result<String, String> {
    let bin = resolve_python_bin()
        .ok_or_else(|| "opencode sqlite reader unavailable: python not found".to_owned())?;
    let mut cmd = std::process::Command::new(bin);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.arg("-c").arg(script).args(args);
    match cmd.output() {
        Ok(out) if out.status.success() => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
        Ok(out) => Err(format!(
            "opencode sqlite reader failed: {bin} exited {}: {}",
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).trim()
        )),
        Err(err) => Err(format!(
            "opencode sqlite reader unavailable: {bin} launch failed: {err}"
        )),
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn scan_opencode_cmdline_sessions(pid: u32) -> Vec<(u32, String)> {
    use std::path::PathBuf;

    let mut pids = vec![pid];
    let mut idx = 0usize;
    while idx < pids.len() && pids.len() < 64 {
        let cur = pids[idx];
        idx += 1;
        let task_dir = PathBuf::from(format!("/proc/{cur}/task"));
        if let Ok(tasks) = fs::read_dir(task_dir) {
            for task in tasks.flatten() {
                if let Ok(text) = fs::read_to_string(task.path().join("children")) {
                    for tok in text.split_whitespace() {
                        if let Ok(child) = tok.parse::<u32>()
                            && !pids.contains(&child)
                        {
                            pids.push(child);
                        }
                    }
                }
            }
        }
    }
    let mut found = Vec::new();
    for proc_pid in pids {
        let Ok(bytes) = fs::read(format!("/proc/{proc_pid}/cmdline")) else {
            continue;
        };
        let args: Vec<String> = bytes
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect();
        let is_opencode = args.iter().any(|a| a.contains("opencode"));
        if !is_opencode {
            continue;
        }
        let mut i = 0usize;
        while i < args.len() {
            if matches!(args[i].as_str(), "-s" | "--session")
                && let Some(sid) = args.get(i + 1)
                && sid.starts_with("ses_")
            {
                found.push((proc_pid, sid.clone()));
                break;
            }
            if let Some(sid) = args[i].strip_prefix("--session=")
                && sid.starts_with("ses_")
            {
                found.push((proc_pid, sid.to_owned()));
                break;
            }
            i += 1;
        }
    }
    found
}

pub(crate) fn collect_opencode_candidates(
    db_path: &Path,
    cwd: &str,
    app_hint: Option<&str>,
    pid_hint: Option<u32>,
    start_ts_ms: Option<u64>,
    map: &mut HashMap<String, TranscriptCandidate>,
) {
    let db_str = db_path.to_string_lossy();
    let db_size = fs::metadata(db_path).map(|m| m.len()).unwrap_or(0);

    #[cfg(target_os = "linux")]
    if let Some(pid) = pid_hint {
        for (found_pid, sid) in scan_opencode_cmdline_sessions(pid) {
            let vpath = format!("{OPENCODE_DB_PREFIX}{db_str}#{sid}");
            upsert_candidate(
                map,
                TranscriptCandidate {
                    path: vpath,
                    source: TranscriptSource::OpenCode,
                    mtime_ms: None,
                    session_start_ms: None,
                    score: 1000,
                    reason: format!("opencode cmdline -s {sid} on pid {found_pid}"),
                    size_bytes: db_size,
                },
            );
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = pid_hint;

    let norm_cwd = normalize_cwd(cwd);
    const LIST_SCRIPT: &str = r#"import sys, sqlite3, json, urllib.parse
db, cwd = sys.argv[1], sys.argv[2]
uri = "file:" + urllib.parse.quote(db, safe="/:\\") + "?mode=ro"
con = sqlite3.connect(uri, uri=True, timeout=2.0)
try:
    rows = con.execute("SELECT id, directory, time_updated, time_created FROM session_v2 WHERE directory = ? ORDER BY time_updated DESC LIMIT 10", (cwd,)).fetchall()
    if not rows:
        rows = con.execute("SELECT id, directory, time_updated, time_created FROM session_v2 ORDER BY time_updated DESC LIMIT 5").fetchall()
    out = [{"id": r[0], "dir": r[1] or "", "ts": r[2], "created": r[3]} for r in rows]
except Exception:
    rows = con.execute("SELECT id, directory, time_updated FROM session_v2 WHERE directory = ? ORDER BY time_updated DESC LIMIT 10", (cwd,)).fetchall()
    if not rows:
        rows = con.execute("SELECT id, directory, time_updated FROM session_v2 ORDER BY time_updated DESC LIMIT 5").fetchall()
    out = [{"id": r[0], "dir": r[1] or "", "ts": r[2]} for r in rows]
print(json.dumps(out))
con.close()"#;

    let Ok(stdout) = run_readonly_sqlite_python(LIST_SCRIPT, &[&db_str, &norm_cwd]) else {
        return;
    };
    let Ok(rows) = serde_json::from_str::<Vec<Value>>(&stdout) else {
        return;
    };
    for row in rows {
        let Some(sid) = row
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let dir = row.get("dir").and_then(Value::as_str).unwrap_or("");
        let cwd_match = !norm_cwd.is_empty() && normalize_cwd(dir) == norm_cwd;
        let mtime_ms = parse_timestamp_ms(row.get("ts"));
        let session_start_ms = parse_timestamp_ms(row.get("created"));
        let (score, reason) = heuristic_score(
            TranscriptSource::OpenCode,
            mtime_ms,
            start_ts_ms,
            app_hint,
            cwd_match,
        );
        let vpath = format!("{OPENCODE_DB_PREFIX}{db_str}#{sid}");
        upsert_candidate(
            map,
            TranscriptCandidate {
                path: vpath,
                source: TranscriptSource::OpenCode,
                mtime_ms,
                session_start_ms,
                score,
                reason,
                size_bytes: db_size,
            },
        );
    }
}

pub(crate) fn extract_opencode_usage(data: &Value, ts_ms: Option<u64>) -> Option<ContextUsage> {
    let tokens = data.get("tokens")?;
    let cache = tokens.get("cache");
    let used_tokens = json_u64(tokens, "input")
        .saturating_add(json_u64(tokens, "output"))
        .saturating_add(json_u64(tokens, "reasoning"))
        .saturating_add(cache.map(|c| json_u64(c, "read")).unwrap_or(0))
        .saturating_add(cache.map(|c| json_u64(c, "write")).unwrap_or(0));
    if used_tokens == 0 {
        return None;
    }
    let model = data
        .get("modelID")
        .or_else(|| data.pointer("/model/modelID"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    let window_tokens = infer_context_window(model.as_deref());
    Some(ContextUsage {
        used_tokens,
        window_tokens,
        model,
        ts_ms,
    })
}

pub(crate) fn parse_opencode_messages_json(
    session_id: &str,
    rows: &[Value],
    after_seq: u64,
) -> (Vec<ItemDraft>, u64, Option<ContextUsage>) {
    let mut drafts = Vec::new();
    let mut max_seq = after_seq;
    let mut latest_usage = None;

    for row in rows {
        let seq = row.get("seq").and_then(Value::as_u64).unwrap_or(0);
        if seq > max_seq {
            max_seq = seq;
        }
        let msg_id = row
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("msg");
        let msg_type = row.get("type").and_then(Value::as_str).unwrap_or("");
        let ts_ms = parse_timestamp_ms(row.get("ts"));
        let data = row.get("data").unwrap_or(&Value::Null);

        match msg_type {
            "user" => {
                let text = data
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let attachments: Vec<String> = data
                    .get("files")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|f| {
                                f.get("name")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                    .or_else(|| {
                                        f.get("path")
                                            .and_then(Value::as_str)
                                            .filter(|s| !s.is_empty())
                                    })
                                    .or_else(|| f.as_str().filter(|s| !s.is_empty()))
                                    .map(str::to_owned)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if !text.is_empty() || !attachments.is_empty() {
                    drafts.push(ItemDraft {
                        id: format!("oc:{session_id}:user:{msg_id}"),
                        ts_ms,
                        kind: ChatItemKind::UserMessage {
                            text: text.to_owned(),
                            attachments,
                        },
                    });
                }
            }
            "assistant" => {
                if let Some(usage) = extract_opencode_usage(data, ts_ms) {
                    latest_usage = Some(usage);
                }
                if let Some(parts) = row.get("parts").and_then(Value::as_array) {
                    for part in parts {
                        let ordinal = part.get("ordinal").and_then(Value::as_u64).unwrap_or(0);
                        let pdata = part.get("data").unwrap_or(&Value::Null);
                        let ptype = part
                            .get("type")
                            .and_then(Value::as_str)
                            .or_else(|| pdata.get("type").and_then(Value::as_str))
                            .unwrap_or("");
                        match ptype {
                            "reasoning" => {
                                let text = pdata
                                    .get("text")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .trim();
                                let duration_ms = pdata
                                    .pointer("/time/created")
                                    .and_then(Value::as_u64)
                                    .zip(pdata.pointer("/time/completed").and_then(Value::as_u64))
                                    .map(|(s, e)| e.saturating_sub(s));
                                if !text.is_empty() {
                                    drafts.push(ItemDraft {
                                        id: format!("oc:{session_id}:thought:{msg_id}:{ordinal}"),
                                        ts_ms,
                                        kind: ChatItemKind::Thought {
                                            text: truncate_chars(text, MAX_PREVIEW_CHARS),
                                            duration_ms,
                                        },
                                    });
                                }
                            }
                            "text" => {
                                let text = pdata
                                    .get("text")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .trim();
                                if !text.is_empty() {
                                    drafts.push(ItemDraft {
                                        id: format!("oc:{session_id}:msg:{msg_id}:{ordinal}"),
                                        ts_ms,
                                        kind: ChatItemKind::AssistantText {
                                            markdown: text.to_owned(),
                                            streaming: false,
                                        },
                                    });
                                }
                            }
                            "tool" => {
                                let raw_name =
                                    pdata.get("name").and_then(Value::as_str).unwrap_or("Tool");
                                let call_id = pdata
                                    .get("id")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                    .or_else(|| {
                                        part.get("call_id")
                                            .and_then(Value::as_str)
                                            .filter(|s| !s.is_empty())
                                    })
                                    .map(str::to_owned)
                                    .unwrap_or_else(|| format!("{msg_id}:{ordinal}"));
                                let state_obj = pdata.get("state").unwrap_or(&Value::Null);
                                let input_obj = state_obj.get("input").unwrap_or(&Value::Null);
                                let meta = build_generic_tool_meta(raw_name, input_obj);
                                let status = match state_obj
                                    .get("status")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                {
                                    "completed" => ToolStatus::Done,
                                    "error" => ToolStatus::Error,
                                    _ => ToolStatus::Running,
                                };
                                let output_preview = state_obj
                                    .get("content")
                                    .map(content_to_text)
                                    .filter(|s| !s.trim().is_empty())
                                    .or_else(|| {
                                        state_obj
                                            .get("output")
                                            .and_then(Value::as_str)
                                            .filter(|s| !s.trim().is_empty())
                                            .map(str::to_owned)
                                    })
                                    .or_else(|| {
                                        state_obj
                                            .get("error")
                                            .and_then(Value::as_str)
                                            .filter(|s| !s.trim().is_empty())
                                            .map(str::to_owned)
                                    })
                                    .map(|s| truncate_chars(s.trim(), MAX_PREVIEW_CHARS));
                                drafts.push(ItemDraft {
                                    id: format!("oc:{session_id}:tool:{call_id}"),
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
                                });
                            }
                            _ => {}
                        }
                    }
                }
            }
            "system" => {
                let text = data
                    .get("text")
                    .or_else(|| data.get("description"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if !text.is_empty() {
                    drafts.push(ItemDraft {
                        id: format!("oc:{session_id}:sys:{msg_id}"),
                        ts_ms,
                        kind: ChatItemKind::SystemNote {
                            text: truncate_chars(text, MAX_PREVIEW_CHARS),
                        },
                    });
                }
            }
            "compaction" => {
                if let Some(summary) = data
                    .get("summary")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    drafts.push(ItemDraft {
                        id: format!("oc:{session_id}:compact:{msg_id}"),
                        ts_ms,
                        kind: ChatItemKind::SystemNote {
                            text: format!("上下文已压缩：{}", truncate_chars(summary, 280)),
                        },
                    });
                }
            }
            _ => {}
        }
    }

    (drafts, max_seq, latest_usage)
}

pub(crate) fn tail_opencode_db(
    virtual_path: &str,
    db_path: &str,
    session_id: &str,
    cursor: Option<&TranscriptCursor>,
    max_items: usize,
) -> Result<TranscriptTailResult, String> {
    if !Path::new(db_path).is_file() {
        return Err(format!("opencode db not found: `{db_path}`"));
    }
    let mut cur = match cursor {
        Some(existing) if existing.path == virtual_path || existing.path.is_empty() => {
            TranscriptCursor {
                path: virtual_path.to_owned(),
                ..existing.clone()
            }
        }
        _ => TranscriptCursor::new(virtual_path),
    };
    let initial = cur.next_seq == 0;
    let after_seq = cur.offset;
    let limit = max_items.clamp(1, 500);

    const TAIL_SCRIPT: &str = r#"import sys, sqlite3, json, urllib.parse
db, sid, after_seq, limit, initial = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), sys.argv[5] == "1"
uri = "file:" + urllib.parse.quote(db, safe="/:\\") + "?mode=ro"
con = sqlite3.connect(uri, uri=True, timeout=2.0)
if initial:
    msgs = con.execute("SELECT id, type, seq, time_created, data FROM (SELECT id, type, seq, time_created, data FROM session_message WHERE session_id = ? ORDER BY seq DESC LIMIT ?) ORDER BY seq ASC", (sid, limit)).fetchall()
else:
    msgs = con.execute("SELECT id, type, seq, time_created, data FROM session_message WHERE session_id = ? AND seq >= ? ORDER BY seq ASC LIMIT ?", (sid, after_seq, limit)).fetchall()
mids = [r[0] for r in msgs if r[1] == "assistant"]
parts_by_mid = {}
if mids:
    placeholders = ",".join("?" for _ in mids)
    for mid, pord, ptype, cid, praw in con.execute(f"SELECT message_id, ordinal, type, call_id, data FROM session_part WHERE message_id IN ({placeholders}) ORDER BY message_id ASC, ordinal ASC", mids).fetchall():
        parts_by_mid.setdefault(mid, []).append({"ordinal": pord, "type": ptype, "call_id": cid, "data": json.loads(praw) if praw else {}})
out = []
for mid, mtype, seq, ts, raw in msgs:
    data = json.loads(raw) if raw else {}
    out.append({"id": mid, "type": mtype, "seq": seq, "ts": ts, "data": data, "parts": parts_by_mid.get(mid, [])})
print(json.dumps(out, ensure_ascii=False))
con.close()"#;

    let stdout = run_readonly_sqlite_python(
        TAIL_SCRIPT,
        &[
            db_path,
            session_id,
            &after_seq.to_string(),
            &limit.to_string(),
            if initial { "1" } else { "0" },
        ],
    )?;
    let fingerprint = hash_hex(stdout.trim());
    let rows: Vec<Value> = serde_json::from_str(&stdout)
        .map_err(|e| format!("opencode sqlite output parse failed: {e}"))?;
    let (drafts, new_offset, context_usage) =
        parse_opencode_messages_json(session_id, &rows, after_seq);

    if !initial
        && new_offset == after_seq
        && cur.first_line_hash.as_deref() == Some(fingerprint.as_str())
    {
        cur.path = virtual_path.to_owned();
        return Ok(TranscriptTailResult {
            items: Vec::new(),
            cursor: cur,
            truncated_reset: false,
            source: TranscriptSource::OpenCode,
            context_usage: None,
        });
    }

    let skip = drafts.len().saturating_sub(limit);
    let mut items = Vec::with_capacity(drafts.len() - skip);
    for draft in drafts.into_iter().skip(skip) {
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
    if !rows.is_empty() && cur.next_seq == 0 {
        cur.next_seq = 1;
    }
    cur.offset = new_offset;
    cur.first_line_hash = Some(fingerprint);
    cur.path = virtual_path.to_owned();

    Ok(TranscriptTailResult {
        items,
        cursor: cur,
        truncated_reset: false,
        source: TranscriptSource::OpenCode,
        context_usage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use yard_core::{ChatItemKind, ToolStatus};

    #[test]
    fn opencode_messages_json_parses_user_reasoning_text_and_tools() {
        let rows = vec![
            json!({"id":"m1","type":"user","seq":4,"ts":1798645200000u64,"data":{"text":"check status","files":[{"name":"a.rs"}]}}),
            json!({"id":"m2","type":"assistant","seq":5,"ts":1798645201000u64,"data":{},"parts":[
                {"ordinal":0,"type":"reasoning","call_id":null,"data":{"type":"reasoning","text":"checking","time":{"created":100,"completed":350}}},
                {"ordinal":1,"type":"text","call_id":null,"data":{"type":"text","text":"All green."}},
                {"ordinal":2,"type":"tool","call_id":"call_1","data":{"type":"tool","id":"call_1","name":"bash","state":{"status":"completed","input":{"command":"ls -la"},"content":[{"type":"text","text":"ok\n"}]}}}
            ]}),
            json!({"id":"m3","type":"idle","seq":6,"ts":1798645202000u64,"data":{"outcome":"completed"}}),
        ];
        let (drafts, max_seq, usage) = parse_opencode_messages_json("ses_123", &rows, 0);
        assert_eq!(max_seq, 6);
        assert_eq!(drafts.len(), 4);
        assert!(usage.is_none());
        assert!(
            matches!(&drafts[0].kind, ChatItemKind::UserMessage { text, attachments } if text == "check status" && attachments == &vec!["a.rs".to_owned()])
        );
        assert!(
            matches!(&drafts[1].kind, ChatItemKind::Thought { text, duration_ms: Some(250) } if text == "checking")
        );
        assert!(
            matches!(&drafts[2].kind, ChatItemKind::AssistantText { markdown, .. } if markdown == "All green.")
        );
        assert!(
            matches!(&drafts[3].kind, ChatItemKind::ToolCall { name, summary, output_preview: Some(out), status: ToolStatus::Done, .. } if name == "Bash" && summary == "ls -la" && out == "ok")
        );
    }

    #[test]
    fn opencode_null_call_id_fallback_and_nested_model_id_usage() {
        let rows = vec![json!({
            "id": "m2",
            "type": "assistant",
            "seq": 0,
            "ts": 1798645201000u64,
            "data": {
                "model": { "modelID": "claude-sonnet-4-5" },
                "tokens": { "input": 500, "output": 100 }
            },
            "parts": [
                {
                    "ordinal": 0,
                    "type": "tool",
                    "call_id": "call_from_part",
                    "data": {
                        "type": "tool",
                        "id": null,
                        "name": "read",
                        "state": { "status": "running", "input": { "path": "a.rs" } }
                    }
                }
            ]
        })];
        let (drafts, max_seq, usage) = parse_opencode_messages_json("ses_1", &rows, 0);
        assert_eq!(max_seq, 0);
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].id, "oc:ses_1:tool:call_from_part");
        let usage = usage.expect("nested modelID usage extracted");
        assert_eq!(usage.used_tokens, 600);
        assert_eq!(usage.model.as_deref(), Some("claude-sonnet-4-5"));
        assert!(usage.window_tokens.is_some());
    }
}
