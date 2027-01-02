//! Transcript matching, chat delta merging, and blocking SSH refresh workers.

use super::*;

#[derive(Clone)]
pub(super) struct ActiveChatPrefetch {
    pub(super) agent_id: String,
    pub(super) transcript_path: String,
    pub(super) transcript_cursor: Option<TranscriptCursor>,
    pub(super) transcript_started_ms: Option<u64>,
}

pub(super) enum ConnectResult {
    Connected {
        latency_ms: u32,
        fingerprint: String,
        connection_id: u64,
        sessions: Vec<AgentSession>,
        sync_error: Option<String>,
        prefetched_chat: Option<LiveRefreshResult>,
    },
    TofuMismatch {
        expected: String,
        actual: String,
    },
    Failed(String),
}

#[derive(Clone)]
pub(super) struct LiveRefreshRequest {
    pub(super) agent_id: String,
    pub(super) host_id: String,
    pub(super) host_epoch: u64,
    pub(super) cwd: String,
    pub(super) app_hint: Option<String>,
    pub(super) pid_hint: Option<u32>,
    pub(super) start_ts_ms: Option<u64>,
    pub(super) activity_ts_ms: Option<u64>,
    pub(super) transcript_path: Option<String>,
    pub(super) transcript_cursor: Option<TranscriptCursor>,
    pub(super) transcript_started_ms: Option<u64>,
    /// Transcript paths already owned by other live sessions on the same host.
    pub(super) claimed_paths: HashSet<String>,
    pub(super) allow_match: bool,
    /// When `transcript_path` is already known and terminal activity advanced,
    /// run `transcript_tail` first and only fall back to `transcript_match` if
    /// the tail returned no new items (e.g. after `/new` rotated files).
    pub(super) recheck_match_if_empty: bool,
}

#[derive(Debug, Clone)]
pub(super) enum TranscriptFailure {
    Transport(String),
    Unavailable(String),
    NoMatch,
    ReadFailed(String),
}

pub(super) struct LiveRefreshResult {
    pub(super) agent_id: String,
    pub(super) host_id: String,
    pub(super) host_epoch: u64,
    pub(super) transcript_path: Option<String>,
    pub(super) transcript_started_ms: Option<u64>,
    pub(super) tail: Option<TranscriptTailResult>,
    pub(super) transcript_failure: Option<TranscriptFailure>,
    pub(super) terminal_text: Option<String>,
    pub(super) terminal_err: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HostFailureKind {
    /// The SSH transport itself is closed or stopped answering pings.
    Transport,
    /// SSH is alive; only an hc/agent/event/terminal channel failed.
    Channel,
}

/// Classify a host RPC/channel error from a background thread. When the error
/// is channel-level or a timeout, a direct SSH keepalive ping distinguishes a
/// dead/half-open socket from a healthy SSH session with a stuck hc channel.
pub(super) fn classify_host_failure(core: &MobileCore, host_id: &str, err: &str) -> HostFailureKind {
    if is_ssh_transport_lost_error(err) || !core.is_host_connected(host_id) {
        return HostFailureKind::Transport;
    }
    if core
        .ping_host_transport(host_id, Duration::from_secs(3))
        .is_err()
    {
        return HostFailureKind::Transport;
    }
    HostFailureKind::Channel
}


pub(super) fn is_stale_transcript_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("transcript metadata")
        || lower.contains("not a file")
        || lower.contains("no such file")
        || lower.contains("cannot find")
        || lower.contains("does not exist")
}

/// Backend/transport failures while fetching a transcript (dead `yard-agent`
/// pipe, attach cooldown, SSH channel timeout, ...) are transient and must not
/// be counted as file read failures that surface the retry error strip.
/// Genuine transcript file/DB errors are returned by `yard-agent` itself.
pub(super) fn is_transient_transcript_error(err: &str) -> bool {
    let trimmed = err.trim_start();
    let lower = trimmed.to_ascii_lowercase();
    // Errors produced by `yard-agent` itself while reading the transcript file
    // or OpenCode DB are real read failures even if the path happens to
    // contain words like "yard-agent" or "connection closed".
    if lower.starts_with("transcript ") || lower.starts_with("opencode ") {
        return false;
    }
    if lower.contains("protocol mismatch") {
        return false;
    }
    if is_connection_lost_error(err) || is_timeout_error(err) {
        return true;
    }
    lower.starts_with("yard-agent")
        || lower.starts_with("bad yard-agent")
        || lower.contains("failed to start yard-agent")
        || lower.contains("ssh session channel")
        || lower.contains("failed to exec remote command")
        || lower.contains("opening ssh channel")
        || lower.contains("agent io lock poisoned")
        || lower.contains("backend attach lock")
        || lower.contains("unexpected response to transcript")
}

pub(super) fn transcript_candidate_is_definitive(candidate: &TranscriptCandidate) -> bool {
    let reason = candidate.reason.to_ascii_lowercase();
    // An open `.jsonl` file descriptor on the process (or an explicit
    // `opencode -s` session id) identifies the transcript even for a resumed
    // session whose file predates this terminal.
    reason.contains("open .jsonl fd") || reason.contains("opencode cmdline -s")
}

pub(super) fn transcript_candidate_is_strong(candidate: &TranscriptCandidate) -> bool {
    use yard_core::TranscriptSource;
    let reason = candidate.reason.to_ascii_lowercase();
    reason.contains("session cwd matches")
        || transcript_candidate_is_definitive(candidate)
        || matches!(
            candidate.source,
            TranscriptSource::Antigravity | TranscriptSource::Unknown
        )
}

/// Parse a UTC transcript start timestamp embedded in common agent transcript
/// filenames (e.g. Pi: `2026-12-09T14-31-27-661Z_...jsonl`). Filenames without
/// an explicit `Z` suffix (such as Codex local-time rollouts) are skipped so
/// non-UTC timezones never shift an older file hours into the future.
pub(super) fn parse_transcript_path_start_ms(path: &str) -> Option<u64> {
    let base = path.rsplit(['/', '\\']).next()?;
    let bytes = base.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    for start in 0..=bytes.len() - 20 {
        let Some(slice) = base.get(start..start + 19) else {
            continue;
        };
        let b = slice.as_bytes();
        if b[4] != b'-'
            || b[7] != b'-'
            || !matches!(b[10], b'T' | b't')
            || !matches!(b[13], b'-' | b':')
            || !matches!(b[16], b'-' | b':')
        {
            continue;
        }
        let num = |range: std::ops::Range<usize>| -> Option<u32> {
            let text = slice.get(range)?;
            if !text.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            text.parse::<u32>().ok()
        };
        let Some(year) = num(0..4) else { continue };
        let Some(month) = num(5..7) else { continue };
        let Some(day) = num(8..10) else { continue };
        let Some(hour) = num(11..13) else { continue };
        let Some(minute) = num(14..16) else { continue };
        let Some(second) = num(17..19) else { continue };
        let mut millis = 0u32;
        let mut rest = start + 19;
        if bytes
            .get(rest)
            .is_some_and(|&c| c == b'.' || c == b'-' || c == b'_')
        {
            let frac = base.get(rest + 1..rest + 4)?;
            if frac.bytes().all(|c| c.is_ascii_digit()) {
                millis = frac.parse::<u32>().ok()?;
                rest += 4;
            }
        }
        // Require an explicit UTC `Z`/`z` suffix so local-time filenames are
        // never treated as UTC.
        if !bytes.get(rest).is_some_and(|&c| matches!(c, b'Z' | b'z')) {
            continue;
        }
        if bytes
            .get(rest + 1)
            .is_some_and(|&c| c.is_ascii_alphanumeric())
        {
            continue;
        }
        let date = chrono::NaiveDate::from_ymd_opt(year as i32, month, day)?;
        let dt = date.and_hms_milli_opt(hour, minute, second, millis)?;
        return Some(dt.and_utc().timestamp_millis().max(0) as u64);
    }
    None
}

pub(super) fn transcript_candidate_start_ms(candidate: &TranscriptCandidate) -> Option<u64> {
    candidate
        .session_start_ms
        .or_else(|| parse_transcript_path_start_ms(&candidate.path))
}

pub(super) fn transcript_candidate_distance(
    candidate: &TranscriptCandidate,
    start_ts_ms: Option<u64>,
) -> Option<u64> {
    let start = start_ts_ms.filter(|&s| s > 0)?;
    let candidate_start = transcript_candidate_start_ms(candidate)?;
    Some(candidate_start.abs_diff(start))
}

/// How far a candidate's file mtime is from the terminal's last observed
/// activity. The active transcript of a live terminal is the file being
/// written around that time; a stale same-cwd session file is days off.
pub(super) fn transcript_candidate_activity_distance(
    candidate: &TranscriptCandidate,
    activity_ts_ms: Option<u64>,
) -> Option<u64> {
    let activity = activity_ts_ms.filter(|&s| s > 0)?;
    let mtime = candidate.mtime_ms?;
    Some(mtime.abs_diff(activity))
}

/// Small backward tolerance between `hc` terminal `created_ms` and the
/// transcript's first record / file timestamp on the same host (covers 1s
/// filesystem mtime granularity without letting a new session borrow a prior
/// conversation from minutes earlier).
pub(super) const TRANSCRIPT_PRE_START_TOLERANCE_MS: u64 = 5_000;
/// A candidate whose file has not been written for this long before the
/// terminal's last activity cannot be the transcript currently driving it.
pub(super) const TRANSCRIPT_ACTIVITY_STALE_MS: u64 = 15 * 60_000;
/// Within this window of the terminal's last activity a candidate counts as
/// freshly written (used to allow switching from an old `/new`-replaced file).
pub(super) const TRANSCRIPT_ACTIVITY_MATCH_MS: u64 = 5 * 60_000;
/// A candidate whose start is within this distance of the terminal creation
/// time is trusted as the initial transcript binding.
pub(super) const TRANSCRIPT_START_TRUST_MS: u64 = 10 * 60_000;

pub(super) fn transcript_candidate_activity_bucket(
    candidate: &TranscriptCandidate,
    activity_ts_ms: Option<u64>,
) -> u8 {
    match transcript_candidate_activity_distance(candidate, activity_ts_ms) {
        Some(ms) if ms <= TRANSCRIPT_ACTIVITY_MATCH_MS => 0,
        Some(ms) if ms <= 60 * 60_000 => 1,
        Some(_) => 2,
        None => 3,
    }
}

pub(super) fn pick_transcript_candidate<'a>(
    candidates: &'a [TranscriptCandidate],
    app_hint: Option<&str>,
    start_ts_ms: Option<u64>,
    activity_ts_ms: Option<u64>,
    claimed_paths: &HashSet<String>,
) -> Option<&'a TranscriptCandidate> {
    use yard_core::TranscriptSource;

    let hint = normalize_agent_hint(app_hint);
    let cwd_scoped = matches!(
        hint.as_str(),
        "claude" | "codex" | "pi" | "opencode"
    );
    let too_old_for_session = |candidate: &TranscriptCandidate| -> bool {
        if transcript_candidate_is_definitive(candidate) {
            return false;
        }
        // Prefer the transcript's own first-record timestamp (or a UTC
        // filename timestamp when an older yard-agent omits it): an older
        // active session keeps rewriting its file, so a recent mtime alone
        // would let a brand-new session in the same cwd borrow its chat.
        // Apply to every non-definitive source (including Antigravity and
        // sessions whose `app_hint` has not settled yet) so a newly created
        // session never inherits an earlier conversation.
        let reference_ms = transcript_candidate_start_ms(candidate).or(candidate.mtime_ms);
        match (start_ts_ms, reference_ms) {
            (Some(start), Some(ts)) if start > 0 => {
                ts.saturating_add(TRANSCRIPT_PRE_START_TOLERANCE_MS) < start
            }
            _ => false,
        }
    };
    let stale_for_activity = |candidate: &TranscriptCandidate| -> bool {
        if transcript_candidate_is_definitive(candidate) {
            return false;
        }
        match (
            activity_ts_ms.filter(|&a| a > 0),
            candidate.mtime_ms,
        ) {
            (Some(activity), Some(mtime)) => {
                mtime.saturating_add(TRANSCRIPT_ACTIVITY_STALE_MS) < activity
            }
            _ => false,
        }
    };
    let mut best_definitive: Option<&TranscriptCandidate> = None;
    let mut best_strong: Option<&TranscriptCandidate> = None;
    let mut best_any: Option<&TranscriptCandidate> = None;
    for candidate in candidates {
        let path = candidate.path.trim();
        if path.is_empty() || claimed_paths.contains(path) {
            continue;
        }
        if transcript_candidate_is_definitive(candidate) {
            if best_definitive.is_none_or(|current| candidate.score > current.score) {
                best_definitive = Some(candidate);
            }
            continue;
        }
        if too_old_for_session(candidate) || stale_for_activity(candidate) {
            continue;
        }
        let candidate_cwd_scoped = matches!(
            candidate.source,
            TranscriptSource::Claude
                | TranscriptSource::Codex
                | TranscriptSource::Pi
                | TranscriptSource::OpenCode
        );
        if !candidate_cwd_scoped && best_any.is_none_or(|current| candidate.score > current.score)
        {
            best_any = Some(candidate);
        }
        if !transcript_candidate_is_strong(candidate) {
            continue;
        }
        let better = match best_strong {
            None => true,
            Some(current) => {
                let (new_bucket, cur_bucket) = (
                    transcript_candidate_activity_bucket(candidate, activity_ts_ms),
                    transcript_candidate_activity_bucket(current, activity_ts_ms),
                );
                if new_bucket != cur_bucket {
                    new_bucket < cur_bucket
                } else if new_bucket <= 1 {
                    // Fresh file: closest to the terminal's last activity wins,
                    // then the closest session start.
                    match (
                        transcript_candidate_activity_distance(candidate, activity_ts_ms),
                        transcript_candidate_activity_distance(current, activity_ts_ms),
                    ) {
                        (Some(a), Some(b)) if a != b => a < b,
                        _ => match (
                            transcript_candidate_distance(candidate, start_ts_ms),
                            transcript_candidate_distance(current, start_ts_ms),
                        ) {
                            (Some(a), Some(b)) => {
                                a < b || (a == b && candidate.score > current.score)
                            }
                            (Some(_), None) => true,
                            (None, Some(_)) => false,
                            (None, None) => candidate.score > current.score,
                        },
                    }
                } else {
                    // Stale/no activity metadata: fall back to start proximity.
                    match (
                        transcript_candidate_distance(candidate, start_ts_ms),
                        transcript_candidate_distance(current, start_ts_ms),
                    ) {
                        (Some(a), Some(b)) => a < b || (a == b && candidate.score > current.score),
                        (Some(_), None) => true,
                        (None, Some(_)) => false,
                        (None, None) => {
                            candidate.score > current.score
                                || (candidate.score == current.score
                                    && candidate.mtime_ms.unwrap_or(0)
                                        > current.mtime_ms.unwrap_or(0))
                        }
                    }
                }
            }
        };
        if better {
            best_strong = Some(candidate);
        }
    }
    // Never attach another directory's cwd-scoped conversation, a transcript
    // already claimed by another session, or any conversation created before
    // this terminal existed: a new session shows the waiting hint until its
    // own transcript file exists.
    if best_definitive.is_some() {
        best_definitive
    } else if best_strong.is_some() {
        best_strong
    } else if cwd_scoped {
        None
    } else {
        best_any
    }
}

/// Merge a transcript tail into a session's chat list. Returns
/// `(session_changed, chat_changed)`.
///
/// - On `truncated_reset`: preserves un-echoed local optimistic `u-*` user
///   bubbles and `err-*` system notes (reconciling any `u-*` already echoed in
///   `converted` by promoting its ID to the transcript ID).
/// - On incremental tool result updates: preserves richer call-side metadata
///   (`name`, `summary`, `diff_stats`, `file_id`, `diff`, `output`) whenever a
///   stateless/reconnected server emitted fallback fields.
/// - On optimistic `u-*` echo: promotes `u-*` to the real transcript ID so a
///   later identical message (e.g. `"ok"` / `"继续"`) is never silently dropped.
pub(super) fn merge_transcript_items(
    chat: &mut Vec<ChatItem>,
    converted: Vec<ChatItem>,
    truncated_reset: bool,
) -> (bool, bool) {
    if truncated_reset {
        // Keep local optimistic `u-*` and `err-*` items that are not yet
        // echoed in the reset snapshot so sending right around a >2MB reconnect
        // never wipes the user's bubble.
        let mut local_tail: Vec<ChatItem> = chat
            .iter()
            .filter(|item| {
                let id = item.id();
                id.starts_with("u-") || id.starts_with("err-")
            })
            .cloned()
            .collect();
        let mut next = converted;
        // Reconcile any local `u-*` already echoed by `next` (removing matched
        // local copies so they don't duplicate).
        for item in &next {
            if let ChatItem::User { text, .. } = item
                && let Some(pos) = local_tail.iter().position(|local| {
                    local.id().starts_with("u-")
                        && matches!(local, ChatItem::User { text: t, .. } if t == text)
                })
            {
                local_tail.remove(pos);
            }
        }
        next.extend(local_tail);
        if *chat == next {
            return (false, false);
        }
        *chat = next;
        return (true, true);
    }
    let mut changed = false;
    let mut chat_changed = false;
    for mut item in converted {
        let id = item.id().to_owned();
        if let Some(pos) = chat.iter().position(|existing| existing.id() == id) {
            // An incremental tool result from a stateless/reconnected backend
            // arrives without the original call's arguments (`name: "Tool"`,
            // fallback summary, or missing `diff_stats`/`file_id`/`diff`).
            // Preserve the richer call-side metadata already captured.
            if let ChatItem::Tool {
                name,
                summary,
                output,
                diff_stats,
                file_id,
                diff,
                ..
            } = &mut item
                && let Some(ChatItem::Tool {
                    name: old_name,
                    summary: old_summary,
                    output: old_output,
                    diff_stats: old_diff_stats,
                    file_id: old_file_id,
                    diff: old_diff,
                    ..
                }) = chat.get(pos)
            {
                let incoming_generic_tool = name == "Tool" && old_name != "Tool";
                if incoming_generic_tool {
                    *name = old_name.clone();
                }
                if (incoming_generic_tool || summary == name)
                    && !old_summary.trim().is_empty()
                    && old_summary != old_name
                {
                    *summary = old_summary.clone();
                }
                if diff_stats.is_none() && old_diff_stats.is_some() {
                    *diff_stats = *old_diff_stats;
                }
                if file_id.is_none() && old_file_id.is_some() {
                    *file_id = old_file_id.clone();
                }
                if diff.is_none() && old_diff.is_some() {
                    *diff = old_diff.clone();
                }
                if output.is_none() && old_output.is_some() {
                    *output = old_output.clone();
                }
            }
            if chat[pos] != item {
                chat[pos] = item;
                changed = true;
                chat_changed = true;
            }
            continue;
        }
        // A message sent from this device is shown optimistically with a
        // local `u-*` id before the transcript tail echoes it. Promote its id
        // to the real transcript id on echo so sending identical text again in
        // a later turn is never swallowed as a duplicate of turn 1.
        if let ChatItem::User { text, .. } = &item {
            let optimistic = chat.iter().position(|existing| {
                existing.id().starts_with("u-")
                    && matches!(existing, ChatItem::User { text: t, .. } if t == text)
            });
            if let Some(pos) = optimistic {
                if chat[pos] != item {
                    chat[pos] = item;
                    changed = true;
                    chat_changed = true;
                }
                continue;
            }
        }
        chat.push(item);
        changed = true;
        chat_changed = true;
    }
    (changed, chat_changed)
}

/// Keep the in-memory chat bounded so very long sessions do not make every
/// merge/render O(total history).
pub(super) fn trim_live_chat(chat: &mut Vec<ChatItem>) -> bool {
    if chat.len() <= MAX_LIVE_CHAT_ITEMS {
        return false;
    }
    let keep_from = chat.len() - MAX_LIVE_CHAT_ITEMS;
    chat.drain(..keep_from);
    true
}

/// Whether a tail cursor should replace the stored one. A stale poll response
/// from a slower RPC must not move the cursor backwards while the streaming
/// watch has already advanced past it — even when the slow RPC carried
/// `truncated_reset = true` for the exact same unchanged file.
pub(super) fn cursor_accepts(
    old: Option<&TranscriptCursor>,
    new: &TranscriptCursor,
    reset: bool,
) -> bool {
    let Some(old) = old else {
        return true;
    };
    if old.path != new.path {
        return true;
    }
    if reset {
        let same_unchanged_file = old.first_line_hash.is_some()
            && old.first_line_hash == new.first_line_hash
            && old.inode_or_id == new.inode_or_id;
        return !same_unchanged_file || new.offset >= old.offset;
    }
    new.offset > old.offset || (new.offset == old.offset && new.next_seq >= old.next_seq)
}

/// Whether `new` usage is at least as recent as `old` (by transcript timestamp).
pub(super) fn usage_not_older(
    old: Option<&yard_core::ContextUsage>,
    new: &yard_core::ContextUsage,
) -> bool {
    match (old.and_then(|usage| usage.ts_ms), new.ts_ms) {
        (Some(old_ts), Some(new_ts)) => new_ts >= old_ts,
        _ => true,
    }
}

/// Merge a lazily loaded cache blob's older chat with items already in memory
/// (for example newer live transcript tail or an optimistic local message).
/// Cached items keep their original order; newer in-memory versions win when
/// ids collide; genuinely new in-memory items are appended.
pub(super) fn merge_cached_chat(cached: Vec<ChatItem>, current: &[ChatItem]) -> Vec<ChatItem> {
    let mut current_by_id: HashMap<&str, &ChatItem> = current
        .iter()
        .map(|item| (item.id(), item))
        .collect();
    let mut seen: HashSet<String> = HashSet::with_capacity(cached.len() + current.len());
    let mut out = Vec::with_capacity(cached.len() + current.len());
    for item in cached {
        let id = item.id().to_owned();
        if let Some(fresh) = current_by_id.remove(id.as_str()) {
            out.push(fresh.clone());
        } else {
            out.push(item);
        }
        seen.insert(id);
    }
    for item in current {
        if !seen.contains(item.id()) {
            out.push(item.clone());
        }
    }
    out
}

pub(super) fn sync_sessions_blocking(
    core: &MobileCore,
    host_id: &str,
    machine_name: &str,
) -> Result<Vec<AgentSession>, String> {
    let client = core.hc_client_for(Some(host_id))?;
    let list = client.list()?;
    Ok(core_io::map_hc_terminal_list(host_id, machine_name, &list))
}

pub(super) fn connect_worker(
    core: Arc<MobileCore>,
    host_id: &str,
    machine_name: &str,
    host_epoch: u64,
    force_fresh: bool,
    active_prefetch: Option<ActiveChatPrefetch>,
) -> ConnectResult {
    let Some(cfg) = core.hosts().get(host_id) else {
        return ConnectResult::Failed(format!("主机 `{host_id}` 配置不存在"));
    };
    if force_fresh {
        let _ = core.disconnect_host(Some(host_id));
    } else if core.is_host_connected(host_id) {
        // Reuse the live SSH session whenever it still answers; if only the
        // hc channel is stuck/closed, rebuild that channel on the same SSH
        // connection instead of dropping every stream and reconnecting SSH.
        let alive = core.has_open_hc_client(host_id)
            && core
                .hc_call(
                    Some(host_id),
                    "server.status",
                    serde_json::json!({}),
                    Some(Duration::from_secs(4)),
                )
                .is_ok();
        if !alive {
            let ssh_alive = core.is_host_connected(host_id)
                && core
                    .ping_host_transport(host_id, Duration::from_secs(3))
                    .is_ok();
            if ssh_alive {
                core.reset_hc_client(host_id);
            } else {
                let _ = core.disconnect_host(Some(host_id));
            }
        }
    }
    let started = Instant::now();
    let info = match core.connect_host(&cfg) {
        Ok(info) => info,
        Err(err) => {
            if let Some((expected, actual)) = parse_tofu_mismatch(&err) {
                return ConnectResult::TofuMismatch { expected, actual };
            }
            return ConnectResult::Failed(err);
        }
    };
    let latency_ms = started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;

    if let Some(mut stored) = core.hosts().get(host_id) {
        if !info.fingerprint.is_empty() {
            stored.fingerprint = info.fingerprint.clone();
        }
        stored.last_seen = "刚刚".to_owned();
        let _ = core.hosts().update(stored);
    }

    // Critical path is SSH auth -> hc terminal.list, run in parallel with an
    // opportunistic `transcript_tail` prefetch for the currently visible chat
    // session (uses a separate `yard-agent` channel) so fresh replies land on
    // the exact frame reconnection finishes.
    let (sync_res, prefetched_chat) = std::thread::scope(|scope| {
        let prefetch_handle = active_prefetch.map(|prefetch| {
            let core_tail = Arc::clone(&core);
            scope.spawn(move || {
                match core_tail.transcript_tail(
                    Some(host_id),
                    &prefetch.transcript_path,
                    prefetch.transcript_cursor.as_ref(),
                    Some(200),
                ) {
                    Ok(tail) => Some(LiveRefreshResult {
                        agent_id: prefetch.agent_id,
                        host_id: host_id.to_owned(),
                        host_epoch,
                        transcript_path: Some(prefetch.transcript_path),
                        transcript_started_ms: prefetch.transcript_started_ms,
                        tail: Some(tail),
                        transcript_failure: None,
                        terminal_text: None,
                        terminal_err: None,
                    }),
                    Err(_) => None,
                }
            })
        });
        let sync_res = sync_sessions_blocking(&core, host_id, machine_name);
        let prefetched = prefetch_handle.and_then(|h| h.join().ok().flatten());
        (sync_res, prefetched)
    });

    match sync_res {
        Ok(sessions) => ConnectResult::Connected {
            latency_ms,
            fingerprint: info.fingerprint,
            connection_id: info.connection_id,
            sessions,
            sync_error: None,
            prefetched_chat,
        },
        Err(err) => ConnectResult::Connected {
            latency_ms,
            fingerprint: info.fingerprint,
            connection_id: info.connection_id,
            sessions: Vec::new(),
            sync_error: Some(err),
            prefetched_chat: None,
        },
    }
}

pub(super) fn live_refresh_worker(core: Arc<MobileCore>, request: LiveRefreshRequest) -> LiveRefreshResult {
    let mut result = LiveRefreshResult {
        agent_id: request.agent_id.clone(),
        host_id: request.host_id.clone(),
        host_epoch: request.host_epoch,
        transcript_path: None,
        transcript_started_ms: None,
        tail: None,
        transcript_failure: None,
        terminal_text: None,
        terminal_err: None,
    };

    let try_tail = |path: &str, cursor: Option<&TranscriptCursor>| {
        core.transcript_tail(Some(&request.host_id), path, cursor, Some(200))
    };
    let hint_norm = normalize_agent_hint(request.app_hint.as_deref());
    let is_shell = matches!(
        hint_norm.as_str(),
        "bash" | "sh" | "zsh" | "fish" | "pwsh" | "pwsh.exe" | "powershell" | "cmd" | "cmd.exe"
    );

    let existing_path = request
        .transcript_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_owned);
    // On first open (or for legacy cache entries without a verified session
    // start) re-run matching so a cached path can never keep another
    // session's conversation bound to this one.
    let need_match = existing_path.is_none() || request.allow_match;
    let mut chosen_path: Option<String> = existing_path.clone();
    let mut chosen_started_ms = request.transcript_started_ms;
    if need_match && is_shell {
        if existing_path.is_none() {
            result.transcript_failure = Some(TranscriptFailure::NoMatch);
        }
    } else if need_match {
        match core.transcript_match(
            Some(&request.host_id),
            &request.cwd,
            request.app_hint.as_deref(),
            request.pid_hint,
            request.start_ts_ms,
        ) {
            Ok(candidates) => {
                if let Some(candidate) = pick_transcript_candidate(
                    &candidates,
                    request.app_hint.as_deref(),
                    request.start_ts_ms,
                    request.activity_ts_ms,
                    &request.claimed_paths,
                ) {
                    let cand_path = candidate.path.trim().to_owned();
                    let same_as_existing = existing_path
                        .as_deref()
                        .is_some_and(|old| old == cand_path.as_str());
                    // Allow switching away from an old transcript file (for
                    // example after `/new` inside the same terminal) when the
                    // new candidate matches the terminal's latest activity or
                    // its start timestamp is close to terminal creation.
                    let trustworthy_switch = transcript_candidate_is_definitive(candidate)
                        || transcript_candidate_distance(candidate, request.start_ts_ms)
                            .is_some_and(|distance| distance <= TRANSCRIPT_START_TRUST_MS)
                        || transcript_candidate_activity_distance(
                            candidate,
                            request.activity_ts_ms,
                        )
                        .is_some_and(|distance| distance <= TRANSCRIPT_ACTIVITY_MATCH_MS);
                    if existing_path.is_none() || same_as_existing || trustworthy_switch {
                        chosen_path = Some(cand_path);
                        chosen_started_ms = candidate
                            .session_start_ms
                            .or_else(|| transcript_candidate_start_ms(candidate));
                    }
                } else if existing_path.is_none() {
                    result.transcript_failure = Some(TranscriptFailure::NoMatch);
                }
            }
            Err(err) => {
                if existing_path.is_none() {
                    result.transcript_failure = Some(if is_transient_transcript_error(&err) {
                        TranscriptFailure::Transport(err)
                    } else {
                        TranscriptFailure::Unavailable(err)
                    });
                }
            }
        }
    }
    if let Some(path) = chosen_path {
        let cursor = if existing_path.as_deref() == Some(path.as_str()) {
            request.transcript_cursor.as_ref()
        } else {
            None
        };
        match try_tail(&path, cursor) {
            Ok(tail) => {
                // Tail-first fast path: if we skipped pre-matching on a known
                // path and the tail returned nothing even though terminal
                // activity advanced, check once whether the agent switched to a
                // newer transcript file (for example after `/new`).
                let mut switched = false;
                if existing_path.as_deref() == Some(path.as_str())
                    && !need_match
                    && !is_shell
                    && request.recheck_match_if_empty
                    && tail.items.is_empty()
                    && !tail.truncated_reset
                    && let Ok(candidates) = core.transcript_match(
                        Some(&request.host_id),
                        &request.cwd,
                        request.app_hint.as_deref(),
                        request.pid_hint,
                        request.start_ts_ms,
                    )
                    && let Some(candidate) = pick_transcript_candidate(
                        &candidates,
                        request.app_hint.as_deref(),
                        request.start_ts_ms,
                        request.activity_ts_ms,
                        &request.claimed_paths,
                    )
                {
                    let cand_path = candidate.path.trim().to_owned();
                    let trustworthy_switch = transcript_candidate_is_definitive(candidate)
                        || transcript_candidate_distance(candidate, request.start_ts_ms)
                            .is_some_and(|distance| distance <= TRANSCRIPT_START_TRUST_MS)
                        || transcript_candidate_activity_distance(
                            candidate,
                            request.activity_ts_ms,
                        )
                        .is_some_and(|distance| distance <= TRANSCRIPT_ACTIVITY_MATCH_MS);
                    if cand_path != path
                        && trustworthy_switch
                        && let Ok(new_tail) = try_tail(&cand_path, None)
                    {
                        result.transcript_path = Some(cand_path);
                        result.transcript_started_ms = candidate
                            .session_start_ms
                            .or_else(|| transcript_candidate_start_ms(candidate));
                        result.tail = Some(new_tail);
                        switched = true;
                    }
                }
                if !switched {
                    result.transcript_path = Some(path);
                    result.transcript_started_ms = chosen_started_ms;
                    result.tail = Some(tail);
                }
            }
            Err(err) => {
                let mut recovered = false;
                // A cached/old binding can point at a rotated or deleted
                // transcript. Re-match once instead of surfacing a permanent
                // read error for the same dead path.
                if existing_path.as_deref() == Some(path.as_str())
                    && !is_transient_transcript_error(&err)
                    && let Ok(candidates) = core.transcript_match(
                        Some(&request.host_id),
                        &request.cwd,
                        request.app_hint.as_deref(),
                        request.pid_hint,
                        request.start_ts_ms,
                    )
                    && let Some(candidate) = pick_transcript_candidate(
                        &candidates,
                        request.app_hint.as_deref(),
                        request.start_ts_ms,
                        request.activity_ts_ms,
                        &request.claimed_paths,
                    )
                {
                    let cand_path = candidate.path.trim().to_owned();
                    if cand_path != path
                        && let Ok(tail) = try_tail(&cand_path, None)
                    {
                        result.transcript_path = Some(cand_path);
                        result.transcript_started_ms = candidate
                            .session_start_ms
                            .or_else(|| transcript_candidate_start_ms(candidate));
                        result.tail = Some(tail);
                        recovered = true;
                    }
                }
                if !recovered {
                    result.transcript_failure = Some(if is_transient_transcript_error(&err) {
                        TranscriptFailure::Transport(err)
                    } else if existing_path.is_none() && is_stale_transcript_error(&err) {
                        // The freshly matched candidate vanished before the
                        // tail read; retry matching instead of flashing an
                        // error on a brand-new session.
                        TranscriptFailure::NoMatch
                    } else {
                        TranscriptFailure::ReadFailed(err)
                    });
                }
            }
        }
    }

    result
}
