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

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

struct WatchState {
    path: String,
    cursor: Option<TranscriptCursor>,
    max_items: usize,
    last_sig: Option<(u64, Option<SystemTime>)>,
    last_poll: Instant,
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
            last_poll: Instant::now() - Duration::from_secs(1),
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
        if self.is_opencode() {
            if self.last_poll.elapsed() < Duration::from_millis(OPENCODE_POLL_MS) {
                return false;
            }
            self.last_poll = Instant::now();
            return true;
        }
        let sig = fs::metadata(&self.path)
            .map(|m| (m.len(), m.modified().ok()))
            .unwrap_or((u64::MAX, None));
        if self.drain {
            // Keep draining a partially consumed file even when its metadata
            // signature is unchanged (for example a >1MB line or a batch that
            // hit max_items before EOF).
            self.last_sig = Some(sig);
            self.last_poll = Instant::now();
            return true;
        }
        if self.last_sig == Some(sig) {
            return false;
        }
        self.last_sig = Some(sig);
        self.last_poll = Instant::now();
        true
    }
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
        let timeout = if watch.is_some() {
            Duration::from_millis(JSONL_POLL_MS)
        } else {
            Duration::from_millis(200)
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
                let usage_changed = tail.context_usage != w.last_usage;
                let should_send = !tail.items.is_empty()
                    || tail.truncated_reset
                    || usage_changed
                    || !w.initial_sent;
                let advanced = prev_offset != Some(tail.cursor.offset);
                let opencode = w.is_opencode();
                w.cursor = Some(tail.cursor.clone());
                w.last_usage = tail.context_usage.clone();
                w.last_error = None;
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
                if should_send && !send(&mut out, &TranscriptWatchEvent::Delta(tail)) {
                    break;
                }
            }
            Err(err) => {
                w.drain = false;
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
            if let Some(w) = watch.as_mut() {
                w.cursor = Some(cursor);
                w.drain = true;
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
