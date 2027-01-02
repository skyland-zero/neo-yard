//! Pi coding agent transcript adapter.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;
use yard_core::{ChatItemKind, ContextUsage, ToolStatus, TranscriptCandidate, TranscriptSource};

use super::super::discovery::*;
use super::super::shared::*;
use super::super::types::*;

const MAX_PI_TOOL_CACHE: usize = 256;
const PI_CATALOG_CHECK_INTERVAL: Duration = Duration::from_secs(5);
const MAX_PI_CWD_PROBES: usize = 128;

#[derive(Default)]
pub(crate) struct PiState {
    pub(crate) tools: HashMap<String, ToolMeta>,
    pub(crate) tool_order: VecDeque<String>,
    pub(crate) last_model: Option<(Option<String>, String)>,
}

impl PiState {
    fn remember_tool(&mut self, key: String, meta: ToolMeta) {
        if !self.tools.contains_key(&key) {
            self.tool_order.push_back(key.clone());
            while self.tool_order.len() > MAX_PI_TOOL_CACHE {
                if let Some(oldest) = self.tool_order.pop_front() {
                    self.tools.remove(&oldest);
                }
            }
        }
        self.tools.insert(key, meta);
    }
}

pub(crate) struct PiAdapter;

impl JsonlAdapter for PiAdapter {
    type State = PiState;

    fn collect_candidates(&self, ctx: &DiscoveryCtx<'_>, out: &mut CandidateMap) {
        if let Some(dir) = ctx.pi_sessions {
            collect_pi_candidates(dir, ctx.cwd, ctx.app_hint, ctx.start_ts_ms, out);
        }
    }

    fn parse_record(
        &self,
        value: &Value,
        ctx: &mut RecordCtx<'_>,
        state: &mut Self::State,
    ) -> Vec<ItemDraft> {
        parse_pi_record(value, state, ctx.common, ctx.seed, ctx.ts_ms)
    }
}

#[derive(Default)]
struct PiCatalogCache {
    last_checked: Option<Instant>,
    signature: Vec<(PathBuf, Option<(u64, Option<SystemTime>)>)>,
    by_provider: HashMap<(String, String), u64>,
    by_model: HashMap<String, u64>,
}

static PI_CATALOG_CACHE: OnceLock<Mutex<PiCatalogCache>> = OnceLock::new();

fn pi_catalog_paths() -> Vec<PathBuf> {
    let root = std::env::var_os("PI_CODING_AGENT_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| env_home().map(|home| home.join(".pi").join("agent")));
    root.into_iter()
        .flat_map(|root| {
            [
                root.join("models-store.json"),
                root.join("models.json"),
            ]
        })
        .collect()
}

fn context_window_number(value: &Value) -> Option<u64> {
    let parsed = value
        .as_u64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<u64>().ok()))?;
    (parsed > 0).then_some(parsed)
}

fn collect_pi_provider_models(
    provider_name: &str,
    provider: &Value,
    by_provider: &mut HashMap<(String, String), u64>,
    by_model: &mut HashMap<String, u64>,
) {
    let Some(models) = provider.get("models").and_then(Value::as_array) else {
        return;
    };
    for model in models {
        let Some(id) = model
            .get("id")
            .or_else(|| model.get("model"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        let window = model
            .get("contextWindow")
            .or_else(|| model.get("context_window"))
            .and_then(context_window_number);
        let Some(window) = window else {
            continue;
        };
        let provider = model
            .get("provider")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|provider| !provider.is_empty())
            .unwrap_or(provider_name);
        by_provider
            .entry((provider.to_ascii_lowercase(), id.to_ascii_lowercase()))
            .or_insert(window);
        by_model
            .entry(id.to_ascii_lowercase())
            .or_insert(window);
    }
}

fn load_pi_catalog(paths: &[PathBuf]) -> (HashMap<(String, String), u64>, HashMap<String, u64>) {
    let mut by_provider = HashMap::new();
    let mut by_model = HashMap::new();
    for path in paths {
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if let Some(providers) = value.get("providers").and_then(Value::as_object) {
            for (provider_name, provider) in providers {
                collect_pi_provider_models(
                    provider_name,
                    provider,
                    &mut by_provider,
                    &mut by_model,
                );
            }
        } else if let Some(providers) = value.as_object() {
            for (provider_name, provider) in providers {
                if provider.is_object() {
                    collect_pi_provider_models(
                        provider_name,
                        provider,
                        &mut by_provider,
                        &mut by_model,
                    );
                }
            }
        }
    }
    (by_provider, by_model)
}

/// Resolve the model context window from Pi's read-only model config/cache
/// files (`models-store.json` / `models.json`). This works on every host OS
/// without spawning the CLI and gives exact windows for custom provider aliases.
fn pi_model_context_window(provider: Option<&str>, model: Option<&str>) -> Option<u64> {
    let model = model?.trim();
    if model.is_empty() {
        return None;
    }
    let cache = PI_CATALOG_CACHE.get_or_init(|| Mutex::new(PiCatalogCache::default()));
    let mut guard = cache.lock().unwrap_or_else(|err| err.into_inner());
    let needs_refresh = guard
        .last_checked
        .is_none_or(|t| t.elapsed() >= PI_CATALOG_CHECK_INTERVAL);
    if needs_refresh {
        let paths = pi_catalog_paths();
        let signature: Vec<_> = paths
            .iter()
            .map(|path| {
                let meta = fs::metadata(path).ok();
                (
                    path.clone(),
                    meta.map(|meta| (meta.len(), meta.modified().ok())),
                )
            })
            .collect();
        if guard.signature != signature {
            let (by_provider, by_model) = load_pi_catalog(&paths);
            guard.signature = signature;
            guard.by_provider = by_provider;
            guard.by_model = by_model;
        }
        guard.last_checked = Some(Instant::now());
    }
    let model_lower = model.to_ascii_lowercase();
    if let Some(provider) = provider.map(str::trim).filter(|provider| !provider.is_empty())
        && let Some(window) = guard
            .by_provider
            .get(&(provider.to_ascii_lowercase(), model_lower.clone()))
    {
        return Some(*window);
    }
    guard.by_model.get(&model_lower).copied()
}

pub(crate) fn extract_pi_usage(
    msg: &Value,
    fallback_model: Option<&(Option<String>, String)>,
    ts_ms: Option<u64>,
) -> Option<ContextUsage> {
    let usage = msg.get("usage")?;
    let total = json_u64(usage, "totalTokens");
    let used_tokens = if total > 0 {
        total
    } else {
        json_u64(usage, "input")
            .saturating_add(json_u64(usage, "cacheRead"))
            .saturating_add(json_u64(usage, "cacheWrite"))
            .saturating_add(json_u64(usage, "output"))
    };
    if used_tokens == 0 {
        return None;
    }
    let provider = msg
        .get("provider")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|provider| !provider.is_empty())
        .or_else(|| fallback_model.and_then(|(p, _)| p.as_deref()));
    let model = msg
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| fallback_model.map(|(_, m)| m.clone()));
    let window_tokens = pi_model_context_window(provider, model.as_deref())
        .or_else(|| infer_context_window(model.as_deref()));
    Some(ContextUsage {
        used_tokens,
        window_tokens,
        model,
        ts_ms,
    })
}

pub(crate) fn encode_pi_dir(cwd: &str) -> String {
    let norm = normalize_cwd(cwd);
    let trimmed = norm.trim_matches(['/', '\\']);
    let body: String = trimmed
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':') {
                '-'
            } else {
                c
            }
        })
        .collect();
    format!("--{body}--")
}

pub(crate) fn pi_session_cwd_matches(path: &Path, normalized_cwd: &str) -> bool {
    let Ok(Some(line)) = read_first_line_bounded(path, MAX_FIRST_LINE_BYTES) else {
        return false;
    };
    let Ok(value) = serde_json::from_slice::<Value>(&line) else {
        return false;
    };
    value
        .get("cwd")
        .and_then(Value::as_str)
        .is_some_and(|c| normalize_cwd(c) == normalized_cwd)
}

pub(crate) fn collect_pi_candidates(
    sessions_root: &Path,
    cwd: &str,
    app_hint: Option<&str>,
    start_ts_ms: Option<u64>,
    map: &mut HashMap<String, TranscriptCandidate>,
) {
    let normalized_cwd = normalize_cwd(cwd);
    let encoded_dir = encode_pi_dir(&normalized_cwd);
    let dirs: Vec<PathBuf> = if sessions_root.join(&encoded_dir).is_dir() {
        vec![sessions_root.join(&encoded_dir)]
    } else {
        fs::read_dir(sessions_root)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect()
    };

    let mut budget = MAX_SCAN_FILES;
    let mut found: Vec<(PathBuf, bool, Option<u64>, u64)> = Vec::new();
    for dir in dirs {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let dir_matches = dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == encoded_dir);
        for entry in entries.flatten() {
            if budget == 0 {
                break;
            }
            budget = budget.saturating_sub(1);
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
            found.push((path, dir_matches, mtime_ms, meta.len()));
        }
        if budget == 0 {
            break;
        }
    }
    found.sort_by(|a, b| b.2.unwrap_or(0).cmp(&a.2.unwrap_or(0)));
    let mut probes = 0usize;
    for (path, dir_matches, mtime_ms, size_bytes) in found {
        let cwd_match = if dir_matches {
            true
        } else if probes < MAX_PI_CWD_PROBES {
            probes += 1;
            pi_session_cwd_matches(&path, &normalized_cwd)
        } else {
            false
        };
        let (score, reason) = heuristic_score(
            TranscriptSource::Pi,
            mtime_ms,
            start_ts_ms,
            app_hint,
            cwd_match,
        );
        upsert_candidate(
            map,
            TranscriptCandidate {
                path: path.to_string_lossy().into_owned(),
                source: TranscriptSource::Pi,
                mtime_ms,
                session_start_ms: None,
                score,
                reason,
                size_bytes,
            },
        );
    }
}

pub(crate) fn parse_pi_record(
    value: &Value,
    state: &mut PiState,
    common: &mut CommonState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    let typ = value.get("type").and_then(Value::as_str).unwrap_or("");
    if typ == "model_change" {
        if let Some(model) = value
            .get("modelId")
            .or_else(|| value.get("model"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let provider = value
                .get("provider")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            state.last_model = Some((provider, model.to_owned()));
        }
        return Vec::new();
    }
    if typ != "message" {
        return Vec::new();
    }
    let Some(msg) = value.get("message") else {
        return Vec::new();
    };
    let rec_id = value.get("id").and_then(Value::as_str).unwrap_or(seed);
    let msg_ts = parse_timestamp_ms(msg.get("timestamp")).or(ts_ms);
    let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
    match role {
        "system" => Vec::new(),
        "user" => {
            let text = msg.get("content").map(content_to_text).unwrap_or_default();
            if text.trim().is_empty() {
                return Vec::new();
            }
            vec![ItemDraft {
                id: format!("pi:user:{rec_id}"),
                ts_ms: msg_ts,
                kind: ChatItemKind::UserMessage {
                    text: text.trim().to_owned(),
                    attachments: Vec::new(),
                },
            }]
        }
        "assistant" => {
            if let Some(usage) = extract_pi_usage(msg, state.last_model.as_ref(), msg_ts) {
                record_usage(common, usage);
            }
            let mut drafts = Vec::new();
            match msg.get("content") {
                Some(Value::String(text)) => {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        drafts.push(ItemDraft {
                            id: format!("pi:msg:{rec_id}:0"),
                            ts_ms: msg_ts,
                            kind: ChatItemKind::AssistantText {
                                markdown: trimmed.to_owned(),
                                streaming: false,
                            },
                        });
                    }
                }
                Some(Value::Array(parts)) => {
                    for (idx, part) in parts.iter().enumerate() {
                        match part.get("type").and_then(Value::as_str).unwrap_or("") {
                            "thinking" => {
                                let text = part
                                    .get("thinking")
                                    .or_else(|| part.get("text"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .trim();
                                if !text.is_empty() {
                                    drafts.push(ItemDraft {
                                        id: format!("pi:thought:{rec_id}:{idx}"),
                                        ts_ms: msg_ts,
                                        kind: ChatItemKind::Thought {
                                            text: truncate_chars(text, MAX_PREVIEW_CHARS),
                                            duration_ms: None,
                                        },
                                    });
                                }
                            }
                            "text" => {
                                let text = part
                                    .get("text")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .trim();
                                if !text.is_empty() {
                                    drafts.push(ItemDraft {
                                        id: format!("pi:msg:{rec_id}:{idx}"),
                                        ts_ms: msg_ts,
                                        kind: ChatItemKind::AssistantText {
                                            markdown: text.to_owned(),
                                            streaming: false,
                                        },
                                    });
                                }
                            }
                            "toolCall" => {
                                let call_id = part
                                    .get("id")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_owned)
                                    .unwrap_or_else(|| format!("{rec_id}:{idx}"));
                                let raw_name =
                                    part.get("name").and_then(Value::as_str).unwrap_or("Tool");
                                let args = part.get("arguments").unwrap_or(&Value::Null);
                                let meta = build_generic_tool_meta(raw_name, args);
                                state.remember_tool(call_id.clone(), meta.clone());
                                drafts.push(ItemDraft {
                                    id: format!("pi:tool:{call_id}"),
                                    ts_ms: msg_ts,
                                    kind: ChatItemKind::ToolCall {
                                        name: meta.name,
                                        summary: meta.summary,
                                        input_preview: meta.input_preview,
                                        output_preview: None,
                                        status: ToolStatus::Running,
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
                _ => {}
            }
            drafts
        }
        "toolResult" => {
            let call_id = msg
                .get("toolCallId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(rec_id);
            let is_err = msg.get("isError").and_then(Value::as_bool).unwrap_or(false);
            let raw_name = msg
                .get("toolName")
                .and_then(Value::as_str)
                .unwrap_or("Tool");
            let cached = state
                .tools
                .get(call_id)
                .cloned()
                .unwrap_or_else(|| ToolMeta {
                    name: normalize_agent_tool_name(raw_name),
                    summary: normalize_agent_tool_name(raw_name),
                    ..ToolMeta::default()
                });
            let out_text = msg.get("content").map(content_to_text).unwrap_or_default();
            let output_preview = (!out_text.trim().is_empty())
                .then(|| truncate_chars(out_text.trim(), MAX_PREVIEW_CHARS));
            vec![ItemDraft {
                id: format!("pi:tool:{call_id}"),
                ts_ms: msg_ts,
                kind: ChatItemKind::ToolCall {
                    name: cached.name,
                    summary: cached.summary,
                    input_preview: cached.input_preview,
                    output_preview,
                    status: if is_err {
                        ToolStatus::Error
                    } else {
                        ToolStatus::Done
                    },
                    diff_stats: cached.diff_stats,
                    file_path: cached.file_path,
                    diff: cached.diff,
                },
            }]
        }
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// Antigravity / agy (`~/.gemini/antigravity-cli/brain/<id>/.system_generated/logs/transcript.jsonl`)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::test_support::*;
    use serde_json::json;
    use yard_core::{ChatItemKind, ToolStatus, TranscriptSource};

    #[test]
    fn pi_transcript_parses_user_thinking_tool_and_result() {
        let tmp = TempDir::new("pi");
        let cwd = "/home/demo";
        let encoded = encode_pi_dir(cwd);
        assert_eq!(encoded, "--home-demo--");
        let lines = [
            json!({"type":"session","version":1,"id":"s1","timestamp":"2026-12-30T10:00:00Z","cwd":cwd}).to_string(),
            json!({"type":"model_change","id":"m0","provider":"magpie","modelId":"group/dsf4.1"}).to_string(),
            json!({"type":"message","id":"sys1","message":{"role":"system","content":"big prompt"}}).to_string(),
            json!({"type":"message","id":"u1","message":{"role":"user","content":[{"type":"text","text":"fix bug"}],"timestamp":1798645200000u64}}).to_string(),
            json!({"type":"message","id":"a1","message":{"role":"assistant","content":[
                {"type":"thinking","thinking":"inspecting code"},
                {"type":"text","text":"Checking file."},
                {"type":"toolCall","id":"c1","name":"edit","arguments":{"path":"src/lib.rs","oldText":"a\n","newText":"b\nc\n"}}
            ],"timestamp":1798645201000u64}}).to_string(),
            json!({"type":"message","id":"tr1","message":{"role":"toolResult","toolCallId":"c1","toolName":"edit","isError":false,"content":[{"type":"text","text":"updated ok"}],"timestamp":1798645202000u64}}).to_string(),
        ]
        .join("\n")
            + "\n";
        let path = tmp.write(&format!(".pi/agent/sessions/{encoded}/ses.jsonl"), &lines);
        let res = tail(&path, None, 100);
        assert_eq!(res.source, TranscriptSource::Pi);
        assert_eq!(res.items.len(), 5);
        assert!(
            matches!(&res.items[0].kind, ChatItemKind::UserMessage { text, .. } if text == "fix bug")
        );
        assert!(
            matches!(&res.items[1].kind, ChatItemKind::Thought { text, .. } if text == "inspecting code")
        );
        assert!(
            matches!(&res.items[2].kind, ChatItemKind::AssistantText { markdown, .. } if markdown == "Checking file.")
        );
        assert!(
            matches!(&res.items[3].kind, ChatItemKind::ToolCall { name, status: ToolStatus::Running, diff_stats: Some((2, 1)), file_path: Some(fp), diff: Some(d), .. } if name == "Edit" && fp == "src/lib.rs" && d.contains("+") && d.contains("-"))
        );
        assert!(
            matches!(&res.items[4].kind, ChatItemKind::ToolCall { name, status: ToolStatus::Done, output_preview: Some(out), .. } if name == "Edit" && out == "updated ok")
        );
        assert_eq!(res.items[3].id, res.items[4].id);

        let mut map = HashMap::new();
        collect_pi_candidates(
            &tmp.path.join(".pi/agent/sessions"),
            cwd,
            Some("pi"),
            None,
            &mut map,
        );
        assert_eq!(map.len(), 1);
        let cand = map.values().next().unwrap();
        assert_eq!(cand.source, TranscriptSource::Pi);
        assert!(cand.reason.contains("session cwd matches"));
        assert!(cand.reason.contains("app hint matches"));
    }
    #[test]
    fn pi_model_catalog_reads_context_windows_from_store_and_config() {
        let tmp = TempDir::new("pi-catalog");
        let store = tmp.write(
            "models-store.json",
            &json!({
                "magpie": {
                    "models": [
                        { "id": "group/dsf4.1", "provider": "magpie", "contextWindow": 1_048_000 }
                    ]
                }
            })
            .to_string(),
        );
        let config = tmp.write(
            "models.json",
            &json!({
                "providers": {
                    "laputa": {
                        "models": [
                            { "id": "hy4-flash", "contextWindow": 1_048_576 }
                        ]
                    }
                }
            })
            .to_string(),
        );
        let (by_provider, by_model) = load_pi_catalog(&[store, config]);
        assert_eq!(
            by_provider.get(&("magpie".to_owned(), "group/dsf4.1".to_owned())),
            Some(&1_048_000)
        );
        assert_eq!(by_model.get("group/dsf4.1"), Some(&1_048_000));
        assert_eq!(
            by_provider.get(&("laputa".to_owned(), "hy4-flash".to_owned())),
            Some(&1_048_576)
        );
        assert_eq!(by_model.get("hy4-flash"), Some(&1_048_576));
    }

    #[test]
    fn pi_model_change_usage_fallback_and_string_assistant_content() {
        let tmp = TempDir::new("pi-string");
        let lines = [
            json!({"type":"session","version":1,"id":"s1","cwd":"/repo"}).to_string(),
            json!({"type":"model_change","id":"m0","provider":"anthropic","modelId":"claude-sonnet-4-5"}).to_string(),
            json!({"type":"message","id":"a1","message":{
                "role":"assistant",
                "content":"Plain assistant reply",
                "usage":{"input":1200,"output":300}
            }})
            .to_string(),
        ]
        .join("\n")
            + "\n";
        let path = tmp.write(".pi/agent/sessions/--repo--/ses.jsonl", &lines);
        let res = tail(&path, None, 100);
        assert_eq!(res.items.len(), 1);
        assert!(matches!(
            &res.items[0].kind,
            ChatItemKind::AssistantText { markdown, .. } if markdown == "Plain assistant reply"
        ));
        let usage = res.context_usage.expect("usage with fallback model");
        assert_eq!(usage.used_tokens, 1500);
        assert_eq!(usage.model.as_deref(), Some("claude-sonnet-4-5"));
        assert!(usage.window_tokens.is_some());
    }
}
