//! `yard-agent --watch`: streaming transcript watcher over a dedicated SSH exec
//! channel. Reads control frames from stdin and writes line-delimited
//! `TranscriptWatchEvent` frames to stdout.

use std::fs;
use std::io::{self, BufRead, BufWriter, Write};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use yard_backend::transcript::{TailState, tail_events_with_state};
use yard_core::{ContextUsage, TranscriptCursor, TranscriptWatchEvent, TranscriptWatchRequest};

const JSONL_POLL_MS: u64 = 35;
const OPENCODE_POLL_MS: u64 = 250;
const HEARTBEAT_MS: u64 = 1000;
const DEFAULT_MAX_ITEMS: usize = 200;

type FileSig = (u64, Option<SystemTime>, u64);

fn file_sig(path: &str) -> Option<FileSig> {
    let meta = fs::metadata(path).ok()?;
    let id_hash = {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            meta.dev().wrapping_mul(31) ^ meta.ino()
        }
        #[cfg(not(unix))]
        {
            meta.created()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0)
        }
    };
    Some((meta.len(), meta.modified().ok(), id_hash))
}

fn opencode_db_sig(virtual_path: &str) -> Option<(Option<FileSig>, Option<FileSig>, Option<FileSig>)> {
    let rest = virtual_path.strip_prefix("opencode-db://")?;
    let (db_path, _) = rest.rsplit_once('#')?;
    Some((
        file_sig(db_path),
        file_sig(&format!("{db_path}-wal")),
        file_sig(&format!("{db_path}-shm")),
    ))
}

struct WatchState {
    path: String,
    cursor: Option<TranscriptCursor>,
    max_items: usize,
    last_sig: Option<FileSig>,
    last_opencode_sig: Option<(Option<FileSig>, Option<FileSig>, Option<FileSig>)>,
    last_poll: Instant,
    next_retry_at: Option<Instant>,
    err_streak: u32,
    last_usage: Option<ContextUsage>,
    last_error: Option<String>,
    initial_sent: bool,
    drain: bool,
    tail_state: TailState,
}

impl WatchState {
    fn new(path: String, cursor: Option<TranscriptCursor>, max_items: Option<usize>) -> Self {
        Self {
            path,
            cursor,
            max_items: max_items.unwrap_or(DEFAULT_MAX_ITEMS).clamp(1, 500),
            last_sig: None,
            last_opencode_sig: None,
            last_poll: Instant::now() - Duration::from_secs(1),
            next_retry_at: None,
            err_streak: 0,
            last_usage: None,
            last_error: None,
            initial_sent: false,
            drain: true,
            tail_state: TailState::default(),
        }
    }

    fn is_opencode(&self) -> bool {
        self.path.starts_with("opencode-db://")
    }

    fn should_poll(&mut self) -> bool {
        if let Some(retry_at) = self.next_retry_at {
            if Instant::now() < retry_at {
                return false;
            }
            self.next_retry_at = None;
        }
        if self.is_opencode() {
            if !self.drain && self.last_poll.elapsed() < Duration::from_millis(OPENCODE_POLL_MS) {
                return false;
            }
            let sig = opencode_db_sig(&self.path);
            if !self.drain && self.initial_sent && sig.is_some() && self.last_opencode_sig == sig {
                self.last_poll = Instant::now();
                return false;
            }
            self.last_opencode_sig = sig;
            self.last_poll = Instant::now();
            return true;
        }
        if !self.drain && self.last_poll.elapsed() < Duration::from_millis(JSONL_POLL_MS) {
            return false;
        }
        let sig = file_sig(&self.path);
        if self.drain {
            // Keep draining a partially consumed file even when its metadata
            // signature is unchanged (for example a >1MB line or a batch that
            // hit max_items before EOF).
            self.last_sig = sig;
            self.last_poll = Instant::now();
            return true;
        }
        if sig.is_some() && self.last_sig == sig {
            return false;
        }
        self.last_sig = sig;
        self.last_poll = Instant::now();
        true
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

fn send(out: &mut BufWriter<io::StdoutLock<'_>>, event: &TranscriptWatchEvent) -> bool {
    let Ok(json) = serde_json::to_string(event) else {
        return false;
    };
    writeln!(out, "{json}").is_ok() && out.flush().is_ok()
}

pub fn run() {
    let (tx, rx) = mpsc::channel::<TranscriptWatchRequest>();
    thread::Builder::new()
        .name("yard-agent-watch-stdin".into())
        .spawn(move || {
            let stdin = io::stdin();
            for line in stdin.lock().lines() {
                let Ok(line) = line else {
                    break;
                };
                if line.trim().is_empty() {
                    continue;
                }
                if let Ok(req) = serde_json::from_str::<TranscriptWatchRequest>(&line)
                    && tx.send(req).is_err()
                {
                    break;
                }
            }
        })
        .ok();

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    let mut watch: Option<WatchState> = None;
    let mut last_heartbeat = Instant::now();

    loop {
        // Sleep only until the next deadline (poll interval, retry backoff or
        // heartbeat) instead of waking every 35ms while the file is idle.
        let now = Instant::now();
        let heartbeat_due = last_heartbeat + Duration::from_millis(HEARTBEAT_MS);
        let timeout = match watch.as_ref() {
            Some(w) if w.drain => Duration::ZERO,
            Some(w) => {
                let poll_ms = if w.is_opencode() {
                    OPENCODE_POLL_MS
                } else {
                    JSONL_POLL_MS
                };
                let poll_due = w.last_poll + Duration::from_millis(poll_ms);
                let mut due = poll_due.min(heartbeat_due);
                if let Some(retry_at) = w.next_retry_at {
                    due = due.min(retry_at);
                }
                due.saturating_duration_since(now)
            }
            None => heartbeat_due.saturating_duration_since(now).min(Duration::from_millis(200)),
        };
        let mut disconnected = false;
        match rx.recv_timeout(timeout) {
            Ok(req) => handle_control(req, &mut watch, &mut out, &mut last_heartbeat),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => disconnected = true,
        }
        if disconnected {
            break;
        }
        while let Ok(req) = rx.try_recv() {
            handle_control(req, &mut watch, &mut out, &mut last_heartbeat);
        }
        if last_heartbeat.elapsed() >= Duration::from_millis(HEARTBEAT_MS) {
            last_heartbeat = Instant::now();
            if !send(
                &mut out,
                &TranscriptWatchEvent::Heartbeat { ts_ms: now_ms() },
            ) {
                break;
            }
        }
        let Some(w) = watch.as_mut() else {
            continue;
        };
        if !w.should_poll() {
            continue;
        }
        let path = w.path.clone();
        let cursor = w.cursor.clone();
        let prev_offset = cursor.as_ref().map(|c| c.offset);
        match tail_events_with_state(&path, cursor.as_ref(), w.max_items, &mut w.tail_state) {
            Ok(tail) => {
                // Only treat usage as changed when a new usage value arrives
                // or a truncated_reset explicitly cleared it — never emit a
                // spurious empty Delta when a stateless adapter (OpenCode)
                // returns `context_usage: None` on an idle poll.
                let usage_changed = match (&tail.context_usage, tail.truncated_reset) {
                    (Some(_), _) => tail.context_usage != w.last_usage,
                    (None, true) => w.last_usage.is_some(),
                    (None, false) => false,
                };
                let should_send = !tail.items.is_empty()
                    || tail.truncated_reset
                    || usage_changed
                    || !w.initial_sent;
                let advanced = prev_offset != Some(tail.cursor.offset);
                let opencode = w.is_opencode();
                w.cursor = Some(tail.cursor.clone());
                if tail.context_usage.is_some() || tail.truncated_reset {
                    w.last_usage = tail.context_usage.clone();
                }
                w.last_error = None;
                w.err_streak = 0;
                w.next_retry_at = None;
                w.initial_sent = true;
                w.drain = if opencode {
                    tail.items.len() >= w.max_items
                } else {
                    let file_len = fs::metadata(&w.path)
                        .map(|m| m.len())
                        .unwrap_or(tail.cursor.offset);
                    // Only keep draining when bytes remain AND this call made
                    // progress. A trailing partial line leaves the cursor
                    // unchanged; polling stops until metadata changes again.
                    tail.cursor.offset < file_len && (advanced || !tail.items.is_empty())
                };
                if should_send {
                    last_heartbeat = Instant::now();
                    if !send(&mut out, &TranscriptWatchEvent::Delta(tail)) {
                        break;
                    }
                }
            }
            Err(err) => {
                // Clear `last_sig` so transient read/sharing errors (e.g.
                // Windows ERROR_SHARING_VIOLATION) automatically retry after a
                // short backoff instead of permanently stalling the watch.
                w.drain = false;
                w.last_sig = None;
                w.last_opencode_sig = None;
                let backoff_ms = (50u64 << w.err_streak.min(4)).min(500);
                w.err_streak = w.err_streak.saturating_add(1);
                w.next_retry_at = Some(Instant::now() + Duration::from_millis(backoff_ms));
                if w.last_error.as_deref() != Some(err.as_str()) {
                    w.last_error = Some(err.clone());
                    if !send(
                        &mut out,
                        &TranscriptWatchEvent::Error {
                            message: err,
                            fatal: false,
                        },
                    ) {
                        break;
                    }
                }
            }
        }
    }
}

fn handle_control(
    req: TranscriptWatchRequest,
    watch: &mut Option<WatchState>,
    out: &mut BufWriter<io::StdoutLock<'_>>,
    last_heartbeat: &mut Instant,
) {
    match req {
        TranscriptWatchRequest::Watch {
            path,
            cursor,
            max_items,
        } => {
            *watch = Some(WatchState::new(path, cursor, max_items));
        }
        TranscriptWatchRequest::UpdateCursor { cursor } => {
            if let Some(w) = watch.as_mut()
                && (cursor.path.is_empty() || cursor.path == w.path)
            {
                w.cursor = Some(cursor);
                w.drain = true;
                w.last_sig = None;
                w.last_opencode_sig = None;
                w.last_usage = None;
                w.last_error = None;
                w.next_retry_at = None;
                w.tail_state.reset();
            }
        }
        TranscriptWatchRequest::Unwatch => {
            *watch = None;
        }
        TranscriptWatchRequest::Ping => {
            *last_heartbeat = Instant::now();
            let _ = send(out, &TranscriptWatchEvent::Heartbeat { ts_ms: now_ms() });
        }
    }
}
