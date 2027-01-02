//! Framed client for unmodified `herdr-core` via `hc connect`.
//!
//! Protocol (matching `refs/herdr-app/src/hc.rs`, Apache-2.0):
//! 1. Send line-delimited JSON `{"jsonrpc":"2.0","id":0,"method":"hello","params":{"framed":true}}\n`.
//! 2. Read one line-delimited JSON `hello` reply.
//! 3. Switch to binary frames: `[channel: u32 LE][kind: u8][len: u32 LE][payload: len bytes]`.
//!    Channel 0 carries JSON-RPC 2.0 requests and replies; other channels carry
//!    multiplexed terminal byte streams (assigned by the core) with credit flow control.

use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const AGENT_SINCE: &str = "agent_since";

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Maximum accepted payload of one framed message. A corrupt or desynced
/// stream must fail the connection instead of allocating up to 4 GiB.
pub const MAX_FRAME_LEN: usize = 16 * 1024 * 1024;

/// Timeout for the initial `hello` handshake so a hung `hc connect` or
/// half-open SSH channel cannot block a caller forever.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// Extract the OSC 7501 status word from a `status` field (object `{ "state": ... }` or plain string).
pub fn status_word(report: &Value) -> Option<&str> {
    report
        .get("state")
        .and_then(Value::as_str)
        .or_else(|| report.as_str())
        .filter(|s| !s.is_empty())
}

/// Epoch milliseconds when a terminal's agent state last changed.
pub fn agent_since(record: &Value) -> Option<u64> {
    record[AGENT_SINCE]
        .as_u64()
        .or_else(|| record["status_ms"].as_u64())
        .filter(|&ms| ms > 0)
}

/// Read a non-empty string field from a terminal record's `status` object (e.g. `app`, `title`, `msg`, `kind`).
pub fn status_str<'a>(record: &'a Value, key: &str) -> Option<&'a str> {
    record
        .get("status")
        .and_then(|st| st.get(key))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Read a clamped `0..=100` numeric progress value from `status.progress`.
pub fn status_progress(record: &Value) -> Option<u8> {
    record
        .get("status")
        .and_then(|st| st.get("progress"))
        .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f.round().max(0.0) as u64)))
        .map(|n| n.min(100) as u8)
}

/// Parse the shared `herdr.seen` turn counter from terminal labels.
/// Missing, empty, or invalid values return `None` (never `0`).
pub fn seen_turn(record: &Value) -> Option<u64> {
    record
        .pointer("/labels/herdr.seen")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<u64>().ok())
}

/// Returns `true` when the shared `herdr.pinned` terminal label is present and non-empty.
pub fn is_pinned_label(record: &Value) -> bool {
    record
        .pointer("/labels/herdr.pinned")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
}

/// Machine-readable error kind from an `HcClient` error string.
///
/// JSON-RPC errors carry `data.kind` (e.g. `unavailable`, `finished`,
/// `not_found`); the CLI prints `kind` at the top level. Non-JSON transport
/// errors have no kind.
pub fn error_kind(err: &str) -> Option<String> {
    let value: Value = serde_json::from_str(err.trim()).ok()?;
    value
        .pointer("/data/kind")
        .and_then(Value::as_str)
        .or_else(|| value.get("kind").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub const FRAME_HEADER_LEN: usize = 9;
pub const FRAME_DATA: u8 = 0;
pub const FRAME_CREDIT: u8 = 1;
pub const FRAME_CLOSE: u8 = 2;
pub const FRAME_RESIZE: u8 = 3;
pub const FRAME_FOCUS: u8 = 4;
pub const FRAME_FACTS: u8 = 5;
pub const FRAME_AUTOMATIC_INPUT: u8 = 6;

/// Encode a single `hc connect` frame.
pub fn encode_frame(channel: u32, kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(FRAME_HEADER_LEN + payload.len());
    out.extend_from_slice(&channel.to_le_bytes());
    out.push(kind);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// Read a single `hc connect` frame from `r`.
pub fn read_frame(r: &mut impl Read) -> std::io::Result<(u32, u8, Vec<u8>)> {
    let mut header = [0u8; FRAME_HEADER_LEN];
    r.read_exact(&mut header)?;
    let channel = u32::from_le_bytes(header[0..4].try_into().expect("4 bytes"));
    let kind = header[4];
    let len = u32::from_le_bytes(header[5..9].try_into().expect("4 bytes")) as usize;
    if len > MAX_FRAME_LEN {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("hc frame payload too large: {len} bytes (max {MAX_FRAME_LEN})"),
        ));
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload)?;
    Ok((channel, kind, payload))
}

/// Incoming events delivered on a multiplexed stream channel.
#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    Data(Vec<u8>),
    Closed(Value),
    Lost,
}

/// Metadata returned by `terminal.attach`.
pub struct Attached {
    pub channel: u32,
    pub terminal: Value,
    pub stream: Receiver<StreamEvent>,
}

/// Changes reported when pushing bytes into [`EventLines`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EventPushed {
    pub docs: bool,
    pub terminals: bool,
}

/// Incremental parser for `herdr-core` `events.subscribe` newline-delimited
/// JSON notifications (`missed` and `event`, matching `refs/herdr-app/src/hc.rs`).
#[derive(Debug, Default)]
pub struct EventLines {
    pending: Vec<u8>,
    seq: u64,
    terminals: Vec<Value>,
    /// Highest `herdr.seen` observed per terminal since the last `take_seen`.
    seen: HashMap<String, u64>,
    resynced: bool,
}

impl EventLines {
    pub fn from_snapshot(snapshot: &Value) -> Self {
        let mut terminals = snapshot["terminals"].as_array().cloned().unwrap_or_default();
        for t in &mut terminals {
            if let Some(ms) = t["status_ms"].as_u64().filter(|&ms| ms > 0) {
                t[AGENT_SINCE] = ms.into();
            }
        }
        Self {
            pending: Vec::new(),
            seq: snapshot["seq"].as_u64().unwrap_or(0),
            terminals,
            seen: HashMap::new(),
            resynced: false,
        }
    }

    pub fn take_seen(&mut self) -> (HashMap<String, u64>, bool) {
        (std::mem::take(&mut self.seen), std::mem::take(&mut self.resynced))
    }

    fn note_seen(&mut self, record: &Value) {
        if let (Some(addr), Some(turn)) = (record["address"].as_str(), seen_turn(record)) {
            let entry = self.seen.entry(addr.to_owned()).or_insert(turn);
            if turn > *entry {
                *entry = turn;
            }
        }
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    pub fn terminals(&self) -> &[Value] {
        &self.terminals
    }

    pub fn live_terminals(&self) -> Vec<Value> {
        self.terminals
            .iter()
            .filter(|t| t["state"] == "live")
            .cloned()
            .collect()
    }

    pub fn push(&mut self, bytes: &[u8]) -> EventPushed {
        self.pending.extend_from_slice(bytes);
        let mut consumed = 0usize;
        let mut lines = Vec::new();
        for (i, b) in self.pending.iter().enumerate() {
            if *b == b'\n' {
                if let Ok(val) = serde_json::from_slice::<Value>(&self.pending[consumed..i]) {
                    lines.push(val);
                }
                consumed = i + 1;
            }
        }
        self.pending.drain(..consumed);

        let mut pushed = EventPushed::default();
        for line in lines {
            let p = &line["params"];
            match line["method"].as_str() {
                Some("missed") => {
                    let mut terminals = p["terminals"].as_array().cloned().unwrap_or_default();
                    for t in &mut terminals {
                        if let Some(ms) = t["status_ms"].as_u64().filter(|&ms| ms > 0) {
                            t[AGENT_SINCE] = ms.into();
                        }
                    }
                    self.terminals = terminals;
                    self.seq = p["seq"].as_u64().unwrap_or(self.seq);
                    self.seen.clear();
                    self.resynced = true;
                    pushed.docs = true;
                    pushed.terminals = true;
                }
                Some("event") if p["seq"].as_u64().is_none_or(|s| s > self.seq) => {
                    self.seq = p["seq"].as_u64().unwrap_or(self.seq);
                    if p["type"] == "doc" {
                        pushed.docs = true;
                    } else {
                        pushed.terminals |= self.apply_event(p);
                    }
                }
                _ => {}
            }
        }
        pushed
    }

    fn apply_event(&mut self, p: &Value) -> bool {
        let kind = p["type"].as_str().unwrap_or_default();
        let address = &p["terminal"];
        let data = &p["data"];
        let at = self.terminals.iter().position(|t| &t["address"] == address);

        let whole = match kind {
            "created" | "restarted" => Some(data),
            "labels" => data.get("record"),
            _ => None,
        };
        if let Some(record) = whole {
            let mut rec = record.clone();
            if let Some(i) = at {
                let prev = &self.terminals[i];
                if let Some(ms) = rec["status_ms"].as_u64().filter(|&ms| ms > 0) {
                    rec[AGENT_SINCE] = ms.into();
                } else if status_word(&prev["status"]) == status_word(&rec["status"])
                    && let Some(prev_ms) = prev[AGENT_SINCE].as_u64().filter(|&ms| ms > 0)
                {
                    rec[AGENT_SINCE] = prev_ms.into();
                }
                self.terminals[i] = rec;
                self.note_seen(&self.terminals[i].clone());
            } else {
                if let Some(ms) = rec["status_ms"].as_u64().filter(|&ms| ms > 0) {
                    rec[AGENT_SINCE] = ms.into();
                }
                self.note_seen(&rec);
                self.terminals.push(rec);
            }
            return true;
        }
        let Some(i) = at else { return false };
        if kind == "removed" {
            self.terminals.remove(i);
            return true;
        }
        let mut updated_seen = None;
        let t = &mut self.terminals[i];
        if kind == "status" {
            let changed = status_word(&t["status"]) != status_word(&data["status"]);
            if let Some(ms) = data["status_ms"].as_u64().filter(|&ms| ms > 0) {
                t[AGENT_SINCE] = ms.into();
            } else if changed {
                t[AGENT_SINCE] = now_ms().into();
            }
        }
        let mut copy_fields = |keys: &[&str]| {
            for k in keys {
                t[*k] = data[*k].clone();
            }
        };
        match kind {
            "finished" | "lost" => {
                copy_fields(&["reason", "exit_code", "signal", "finished_ms"]);
                t["state"] = if kind == "lost" { "live" } else { "finished" }.into();
                if kind == "lost" {
                    t["pid"] = Value::Null;
                }
                if let Some(obj) = t.as_object_mut() {
                    obj.remove("foreground");
                }
            }
            "status" => {
                copy_fields(&["status", "records", "reported", "status_ms"]);
            }
            "turn" => copy_fields(&["turn"]),
            "title" => copy_fields(&["title"]),
            "labels" => {
                copy_fields(&["labels"]);
                updated_seen = Some(t.clone());
            }
            "keep" => copy_fields(&["keep"]),
            "size" => copy_fields(&["cols", "rows"]),
            "foreground" => t["foreground"] = data.clone(),
            _ => return false,
        }
        if let Some(rec) = updated_seen {
            self.note_seen(&rec);
        }
        true
    }
}

/// Bounded buffer for frames that arrive between a channel's RPC reply and
/// the registration of its stream.
const EARLY_MAX_BYTES: usize = 4 * 1024 * 1024;
const EARLY_MAX_EVENTS: usize = 512;

#[derive(Default)]
struct Routes {
    closed: bool,
    replies: HashMap<u64, Sender<Result<Value, String>>>,
    streams: HashMap<u32, Sender<StreamEvent>>,
    /// Frames that arrived for a channel before its attach/subscribe reply registered it.
    early: HashMap<u32, Vec<StreamEvent>>,
    early_bytes: usize,
    early_events: usize,
    /// Channels whose early buffer overflowed; registering them yields `Lost`.
    early_overflow: HashSet<u32>,
    /// Channels detached/closed; late frames for them are dropped instead of
    /// accumulating forever in `early`.
    closed_streams: HashSet<u32>,
    /// FIFO order of `closed_streams` for bounded eviction (oldest closed id
    /// is evicted first, unlike `clear()` which could immediately misroute a
    /// late frame to a freshly registered channel).
    closed_order: std::collections::VecDeque<u32>,
    automatic_input: HashSet<u32>,
}

impl Routes {
    fn mark_stream_closed(&mut self, channel: u32) {
        self.streams.remove(&channel);
        self.automatic_input.remove(&channel);
        if let Some(dropped) = self.early.remove(&channel) {
            let bytes: usize = dropped
                .iter()
                .map(|event| match event {
                    StreamEvent::Data(data) => data.len(),
                    _ => 0,
                })
                .sum();
            self.early_bytes = self.early_bytes.saturating_sub(bytes);
            self.early_events = self.early_events.saturating_sub(dropped.len());
        }
        if self.closed_streams.insert(channel) {
            self.closed_order.push_back(channel);
            while self.closed_order.len() > 4096 {
                if let Some(old) = self.closed_order.pop_front() {
                    self.closed_streams.remove(&old);
                }
            }
        }
    }

    fn fail_all(&mut self, reason: &str) {
        self.closed = true;
        for (_, waiter) in self.replies.drain() {
            let _ = waiter.send(Err(reason.to_owned()));
        }
        for (_, stream) in self.streams.drain() {
            let _ = stream.send(StreamEvent::Lost);
        }
        self.early.clear();
        self.early_bytes = 0;
        self.early_events = 0;
        self.early_overflow.clear();
        self.closed_streams.clear();
        self.closed_order.clear();
        self.automatic_input.clear();
    }

    fn push_early(&mut self, channel: u32, event: StreamEvent) {
        let bytes = match &event {
            StreamEvent::Data(data) => data.len(),
            _ => 0,
        };
        let events = 1usize;
        if self.early_bytes.saturating_add(bytes) > EARLY_MAX_BYTES
            || self.early_events.saturating_add(events) > EARLY_MAX_EVENTS
        {
            if let Some(dropped) = self.early.remove(&channel) {
                let dropped_bytes: usize = dropped
                    .iter()
                    .map(|item| match item {
                        StreamEvent::Data(data) => data.len(),
                        _ => 0,
                    })
                    .sum();
                self.early_bytes = self.early_bytes.saturating_sub(dropped_bytes);
                self.early_events = self.early_events.saturating_sub(dropped.len());
            }
            if self.early_overflow.len() >= 4096 {
                self.early_overflow.clear();
            }
            self.early_overflow.insert(channel);
            return;
        }
        self.early_bytes = self.early_bytes.saturating_add(bytes);
        self.early_events = self.early_events.saturating_add(events);
        self.early.entry(channel).or_default().push(event);
    }
}

/// Full parameter set for `terminal.run` launches (shell, agent argv, or line).
#[derive(Debug, Clone, Default)]
pub struct TerminalRunSpec {
    pub argv: Vec<String>,
    pub line: Option<String>,
    pub cwd: Option<String>,
    pub labels: Value,
    pub on: Option<String>,
    pub size: Option<(u16, u16)>,
    pub keep: bool,
    pub display: Option<Value>,
    pub name: Option<String>,
    pub no_parent: bool,
}

/// Active connection to `herdr-core` via `hc connect`.
pub struct HcClient {
    hello: Value,
    tx: Arc<Mutex<Option<Sender<Vec<u8>>>>>,
    routes: Arc<Mutex<Routes>>,
    next_id: AtomicU64,
    child: Mutex<Option<Child>>,
}

fn kill_child(child: Option<Child>) {
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl HcClient {
    /// Spawn `hc connect` (default binary name `"hc"`), complete the framed
    /// `hello` handshake, and start reader/writer threads.
    pub fn connect(hc_bin: Option<&str>) -> Result<Arc<Self>, String> {
        let bin = hc_bin.unwrap_or("hc");
        #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
        let mut cmd = Command::new(bin);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd
            .arg("connect")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("failed to spawn `{bin} connect`: {e}"))?;

        let stdin = match child.stdin.take() {
            Some(stdin) => stdin,
            None => {
                kill_child(Some(child));
                return Err("hc connect stdin unavailable".to_owned());
            }
        };
        let stdout = match child.stdout.take() {
            Some(stdout) => stdout,
            None => {
                kill_child(Some(child));
                return Err("hc connect stdout unavailable".to_owned());
            }
        };
        Self::from_io_inner(stdout, stdin, Some(child))
    }

    /// Build a framed client over an injected byte transport (for example a
    /// `russh` exec channel running `hc connect`), completing the same JSON
    /// `hello` handshake as [`Self::connect`].
    pub fn from_io<R, W>(reader: R, writer: W) -> Result<Arc<Self>, String>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        Self::from_io_inner(reader, writer, None)
    }

    fn from_io_inner<R, W>(
        reader: R,
        mut writer: W,
        child: Option<Child>,
    ) -> Result<Arc<Self>, String>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        let reader = BufReader::new(reader);
        let write_res = (|| -> Result<(), String> {
            writer
                .write_all(
                    b"{\"jsonrpc\":\"2.0\",\"id\":0,\"method\":\"hello\",\"params\":{\"framed\":true}}\n",
                )
                .map_err(|e| format!("hc hello write failed: {e}"))?;
            writer
                .flush()
                .map_err(|e| format!("hc hello flush failed: {e}"))?;
            Ok(())
        })();
        if let Err(e) = write_res {
            kill_child(child);
            return Err(e);
        }

        // Read the hello reply on a helper thread so a hung pipe/remote cannot
        // block the caller forever. On timeout the writer (and owned child) is
        // dropped/killed, which unblocks the helper thread's read.
        let (hello_tx, hello_rx) = mpsc::channel::<Result<(BufReader<R>, String), String>>();
        let spawned = thread::Builder::new()
            .name("yard-hc-hello".into())
            .spawn(move || {
                let mut reader = reader;
                let mut line = String::new();
                let res = match reader.read_line(&mut line) {
                    Ok(0) => Err("hc connect closed stdout during hello".to_owned()),
                    Ok(_) => Ok((reader, line)),
                    Err(e) => Err(format!("hc hello read failed: {e}")),
                };
                let _ = hello_tx.send(res);
            });
        if let Err(e) = spawned {
            kill_child(child);
            return Err(format!("failed to start hc hello reader: {e}"));
        }
        let (mut reader, line) = match hello_rx.recv_timeout(HELLO_TIMEOUT) {
            Ok(Ok(value)) => value,
            Ok(Err(e)) => {
                kill_child(child);
                return Err(e);
            }
            Err(_) => {
                drop(writer);
                kill_child(child);
                return Err(format!(
                    "hc hello timed out after {}s",
                    HELLO_TIMEOUT.as_secs()
                ));
            }
        };
        let hello_msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                kill_child(child);
                return Err(format!("bad hc hello reply: {e}"));
            }
        };
        if let Some(err) = hello_msg.get("error") {
            kill_child(child);
            return Err(format!("hc refused hello: {err}"));
        }
        let hello = hello_msg.get("result").cloned().unwrap_or(Value::Null);

        // Unbounded frame queue like herdr-app's client: the transport's own
        // bounded write queue applies backpressure, while bursts of credits /
        // input frames must never fail the shared hc connection.
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let tx_slot = Arc::new(Mutex::new(Some(tx)));
        let routes = Arc::new(Mutex::new(Routes::default()));

        let writer_slot = Arc::clone(&tx_slot);
        let writer_routes = Arc::clone(&routes);
        if let Err(e) = thread::Builder::new()
            .name("yard-hc-writer".into())
            .spawn(move || {
                let mut failed = false;
                for frame in rx {
                    if writer.write_all(&frame).is_err() || writer.flush().is_err() {
                        failed = true;
                        break;
                    }
                }
                if failed {
                    if let Ok(mut slot) = writer_slot.lock() {
                        slot.take();
                    }
                    if let Ok(mut routes) = writer_routes.lock() {
                        routes.fail_all("hc writer closed");
                    }
                }
            })
        {
            kill_child(child);
            return Err(e.to_string());
        }

        let reader_routes = Arc::clone(&routes);
        if let Err(e) = thread::Builder::new()
            .name("yard-hc-reader".into())
            .spawn(move || {
                while let Ok((channel, kind, payload)) = read_frame(&mut reader) {
                    if channel == 0 {
                        if let Ok(msg) = serde_json::from_slice::<Value>(&payload)
                            && let Some(id) = msg["id"].as_u64()
                        {
                            let reply = if let Some(err) = msg.get("error") {
                                Err(err.to_string())
                            } else {
                                Ok(msg.get("result").cloned().unwrap_or(Value::Null))
                            };
                            if let Some(waiter) =
                                reader_routes.lock().unwrap_or_else(|err| err.into_inner()).replies.remove(&id)
                            {
                                let _ = waiter.send(reply);
                            }
                        }
                        continue;
                    }
                    let (ev, closing) = match kind {
                        FRAME_DATA => (StreamEvent::Data(payload), false),
                        FRAME_CLOSE => {
                            let info = serde_json::from_slice(&payload).unwrap_or(Value::Null);
                            (StreamEvent::Closed(info), true)
                        }
                        _ => continue,
                    };
                    let mut guard = reader_routes.lock().unwrap_or_else(|err| err.into_inner());
                    if guard.closed || guard.closed_streams.contains(&channel) {
                        continue;
                    }
                    if let Some(st) = guard.streams.get(&channel).cloned() {
                        let delivered = st.send(ev).is_ok();
                        if closing || !delivered {
                            guard.mark_stream_closed(channel);
                        }
                    } else {
                        guard.push_early(channel, ev);
                    }
                }
                let mut guard = reader_routes.lock().unwrap_or_else(|err| err.into_inner());
                guard.fail_all("hc connection lost");
            })
        {
            kill_child(child);
            return Err(e.to_string());
        }

        Ok(Arc::new(Self {
            hello,
            tx: tx_slot,
            routes,
            next_id: AtomicU64::new(1),
            child: Mutex::new(child),
        }))
    }

    fn fail_writer(&self) {
        if let Ok(mut guard) = self.tx.lock() {
            guard.take();
        }
        if let Ok(mut routes) = self.routes.lock() {
            routes.fail_all("hc writer closed");
        }
    }

    fn send_frame(&self, frame: Vec<u8>) -> bool {
        let outcome = match self.tx.lock() {
            Ok(guard) => guard.as_ref().map(|tx| tx.send(frame)),
            Err(_) => None,
        };
        match outcome {
            Some(Ok(())) => true,
            Some(Err(_)) | None => {
                self.fail_writer();
                false
            }
        }
    }

    /// Close the client, fail pending RPCs/streams, stop the writer thread, and
    /// terminate an owned child process (when constructed via [`Self::connect`]).
    pub fn close(&self) {
        if let Ok(mut guard) = self.routes.lock() {
            guard.fail_all("hc connection closed");
            guard.closed_streams.clear();
            guard.closed_order.clear();
            guard.early_overflow.clear();
        }
        if let Ok(mut guard) = self.tx.lock() {
            guard.take();
        }
        if let Ok(mut guard) = self.child.lock() {
            kill_child(guard.take());
        }
    }

    pub fn hello(&self) -> &Value {
        &self.hello
    }

    /// Whether the reader or writer side has closed (or been closed explicitly).
    pub fn is_closed(&self) -> bool {
        if let Ok(routes) = self.routes.lock() {
            if routes.closed {
                return true;
            }
        }
        self.tx
            .lock()
            .map(|guard| guard.is_none())
            .unwrap_or(true)
    }

    pub fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (rtx, rrx) = mpsc::channel();
        {
            let mut guard = self.routes.lock().unwrap_or_else(|err| err.into_inner());
            if guard.closed {
                return Err(format!("hc RPC `{method}`: connection closed"));
            }
            guard.replies.insert(id, rtx);
        }

        let body = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let frame = encode_frame(0, FRAME_DATA, body.to_string().as_bytes());
        if !self.send_frame(frame) {
            self.routes.lock().unwrap_or_else(|err| err.into_inner()).replies.remove(&id);
            return Err("hc writer closed".into());
        }
        match rrx.recv_timeout(timeout) {
            Ok(res) => res,
            Err(_) => {
                self.routes.lock().unwrap_or_else(|err| err.into_inner()).replies.remove(&id);
                Err(format!("hc RPC `{method}` timed out"))
            }
        }
    }

    fn register_stream(&self, channel: u32, automatic_input: bool) -> Receiver<StreamEvent> {
        let (stx, srx) = mpsc::channel();
        let mut guard = self.routes.lock().unwrap_or_else(|err| err.into_inner());
        if guard.closed || guard.closed_streams.contains(&channel) {
            let _ = stx.send(StreamEvent::Lost);
            return srx;
        }
        if guard.early_overflow.remove(&channel) {
            guard.mark_stream_closed(channel);
            let _ = stx.send(StreamEvent::Lost);
            return srx;
        }
        if let Some(early) = guard.early.remove(&channel) {
            let bytes: usize = early
                .iter()
                .map(|event| match event {
                    StreamEvent::Data(data) => data.len(),
                    _ => 0,
                })
                .sum();
            guard.early_bytes = guard.early_bytes.saturating_sub(bytes);
            guard.early_events = guard.early_events.saturating_sub(early.len());
            for item in early {
                if stx.send(item).is_err() {
                    guard.mark_stream_closed(channel);
                    let _ = stx.send(StreamEvent::Lost);
                    return srx;
                }
            }
        }
        guard.streams.insert(channel, stx);
        if automatic_input
            && self.hello["features"]
                .as_array()
                .is_some_and(|fs| fs.iter().any(|f| f == "automatic_input"))
        {
            guard.automatic_input.insert(channel);
        }
        srx
    }

    pub fn send_data(&self, channel: u32, bytes: &[u8]) -> bool {
        if bytes.is_empty() {
            return true;
        }
        self.send_frame(encode_frame(channel, FRAME_DATA, bytes))
    }

    pub fn send_automatic_input(&self, channel: u32, bytes: &[u8]) -> bool {
        if bytes.is_empty() {
            return true;
        }
        let kind = if self.routes.lock().unwrap_or_else(|err| err.into_inner()).automatic_input.contains(&channel) {
            FRAME_AUTOMATIC_INPUT
        } else {
            FRAME_DATA
        };
        self.send_frame(encode_frame(channel, kind, bytes))
    }

    pub fn send_credit(&self, channel: u32, n: usize) -> bool {
        self.send_frame(encode_frame(
            channel,
            FRAME_CREDIT,
            &(n as u32).to_le_bytes(),
        ))
    }

    pub fn send_resize(&self, channel: u32, cols: u16, rows: u16) -> bool {
        let mut p = [0u8; 4];
        p[0..2].copy_from_slice(&cols.to_le_bytes());
        p[2..4].copy_from_slice(&rows.to_le_bytes());
        self.send_frame(encode_frame(channel, FRAME_RESIZE, &p))
    }

    pub fn send_focus(&self, channel: u32, focused: bool) -> bool {
        self.send_frame(encode_frame(channel, FRAME_FOCUS, &[u8::from(focused)]))
    }

    pub fn send_facts(&self, channel: u32, display: &Value) -> bool {
        self.send_frame(encode_frame(
            channel,
            FRAME_FACTS,
            display.to_string().as_bytes(),
        ))
    }

    pub fn close_stream(&self, channel: u32) {
        {
            let mut guard = self.routes.lock().unwrap_or_else(|err| err.into_inner());
            guard.mark_stream_closed(channel);
        }
        let _ = self.send_frame(encode_frame(channel, FRAME_CLOSE, &[]));
    }

    pub fn server_status(&self) -> Result<Value, String> {
        self.call("server.status", json!({}), Duration::from_secs(5))
    }

    pub fn machine_list(&self) -> Result<Value, String> {
        self.call("machine.list", json!({}), Duration::from_secs(5))
    }

    pub fn machine_connect(&self, machine: &str) -> Result<Value, String> {
        self.call(
            "machine.connect",
            json!({ "machine": machine }),
            Duration::from_secs(10),
        )
    }

    /// Forgets a registered SSH machine (`hc machine rm <name>`). The
    /// machine's own herdr-core and its terminals keep running remotely.
    pub fn machine_remove(&self, machine: &str) -> Result<Value, String> {
        self.call(
            "machine.rm",
            json!({ "machine": machine }),
            Duration::from_secs(10),
        )
    }

    pub fn terminal_list(&self) -> Result<Value, String> {
        self.call("terminal.list", json!({}), Duration::from_secs(5))
    }

    pub fn templates_list(&self) -> Result<Value, String> {
        self.call("templates.list", json!({}), Duration::from_secs(5))
    }

    pub fn doc_get(&self, name: &str) -> Result<Value, String> {
        self.doc_get_on(name, None)
    }

    /// Read an opaque core document from this core or another machine.
    pub fn doc_get_on(&self, name: &str, on: Option<&str>) -> Result<Value, String> {
        let mut params = json!({ "name": name });
        if let Some(machine) = on.map(str::trim).filter(|m| !m.is_empty()) {
            params["on"] = Value::String(machine.to_owned());
        }
        self.call("doc.get", params, Duration::from_secs(5))
    }

    pub fn doc_set(&self, name: &str, value: Value) -> Result<Value, String> {
        let current = self.doc_get(name)?;
        let version = current["version"].as_u64().unwrap_or(0);
        self.doc_set_on(name, None, value, version)
    }

    /// CAS-write an opaque core document on this core or another machine.
    pub fn doc_set_on(
        &self,
        name: &str,
        on: Option<&str>,
        value: Value,
        version: u64,
    ) -> Result<Value, String> {
        let mut params = json!({ "name": name, "value": value, "version": version });
        if let Some(machine) = on.map(str::trim).filter(|m| !m.is_empty()) {
            params["on"] = Value::String(machine.to_owned());
        }
        self.call("doc.set", params, Duration::from_secs(5))
    }

    /// Resolve the herdr-app shared space id for a project, reusing an existing
    /// space with the same folder/name when possible, else a deterministic id.
    pub fn herdr_app_space_id(
        &self,
        on: Option<&str>,
        folder: &str,
        name: &str,
        fallback_host: &str,
    ) -> String {
        let doc = self
            .doc_get_on(yard_core::tab_sync::HERDR_APP_DOC, on)
            .ok()
            .map(|result| result.get("value").cloned().unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
        if let Some(id) = yard_core::tab_sync::herdr_app_space_id_from_doc(&doc, folder, name) {
            return id;
        }
        if let Ok(list) = self.terminal_list()
            && let Some(records) = list.get("terminals").and_then(Value::as_array)
            && let Some(id) = yard_core::tab_sync::herdr_app_space_id_matching_records(
                &doc,
                folder,
                fallback_host,
                records,
            )
        {
            return id;
        }
        yard_core::tab_sync::stable_herdr_space_id(fallback_host, folder, name)
    }

    pub fn terminal_keep(&self, address: &str, keep: bool) -> Result<Value, String> {
        self.call(
            "terminal.keep",
            json!({ "terminal": address, "keep": keep }),
            Duration::from_secs(5),
        )
    }

    pub fn events_subscribe(&self) -> Result<(u32, Value, Receiver<StreamEvent>), String> {
        let snapshot = self.call("events.subscribe", json!({}), Duration::from_secs(5))?;
        let channel = snapshot["channel"]
            .as_u64()
            .ok_or_else(|| format!("events.subscribe returned no channel: {snapshot}"))?
            as u32;
        let rx = self.register_stream(channel, false);
        self.send_credit(channel, 1024 * 1024);
        Ok((channel, snapshot, rx))
    }

    pub fn terminal_run(
        &self,
        argv: Vec<String>,
        cwd: Option<String>,
        labels: Value,
        on: Option<&str>,
        size: Option<(u16, u16)>,
        keep: bool,
        display: Value,
    ) -> Result<String, String> {
        self.terminal_run_named(argv, cwd, labels, on, size, keep, display, None, false)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn terminal_run_named(
        &self,
        argv: Vec<String>,
        cwd: Option<String>,
        labels: Value,
        on: Option<&str>,
        size: Option<(u16, u16)>,
        keep: bool,
        display: Value,
        name: Option<&str>,
        no_parent: bool,
    ) -> Result<String, String> {
        let env = json!({
            "TERM": "xterm-256color",
            "COLORTERM": "truecolor",
            "TERM_PROGRAM": "neo-yard",
        });
        let mut params = json!({
            "argv": argv,
            "cwd": cwd,
            "env": env,
            "labels": labels,
            "on": on,
            "keep": keep,
            "display": display,
        });
        if let Some((cols, rows)) = size {
            params["size"] = json!({ "cols": cols, "rows": rows });
        }
        if let Some(n) = name {
            params["name"] = json!(n);
        }
        if no_parent {
            params["no_parent"] = json!(true);
        }
        let res = self.call("terminal.run", params, Duration::from_secs(10))?;
        res.get("address")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| format!("terminal.run returned no address: {res}"))
    }

    /// Launch a terminal from a full [`TerminalRunSpec`], returning the raw
    /// `terminal.run` `RunResult` object.
    pub fn terminal_run_spec(&self, spec: &TerminalRunSpec) -> Result<Value, String> {
        let env = json!({
            "TERM": "xterm-256color",
            "COLORTERM": "truecolor",
            "TERM_PROGRAM": "neo-yard",
        });
        let labels = if spec.labels.is_object() {
            spec.labels.clone()
        } else {
            json!({})
        };
        let mut params = json!({
            "env": env,
            "labels": labels,
            "keep": spec.keep,
        });
        if !spec.argv.is_empty() {
            params["argv"] = json!(spec.argv.clone());
        }
        if let Some(line) = &spec.line {
            params["line"] = json!(line);
        }
        if let Some(cwd) = &spec.cwd {
            params["cwd"] = json!(cwd);
        }
        if let Some(on) = &spec.on {
            params["on"] = json!(on);
        }
        if let Some((cols, rows)) = spec.size {
            params["size"] = json!({ "cols": cols, "rows": rows });
        }
        if let Some(display) = &spec.display {
            params["display"] = display.clone();
        }
        if let Some(name) = &spec.name {
            params["name"] = json!(name);
        }
        if spec.no_parent {
            params["no_parent"] = json!(true);
        }
        self.call("terminal.run", params, Duration::from_secs(10))
    }

    pub fn terminal_attach(
        &self,
        terminal: &str,
        cols: u16,
        rows: u16,
        history: u32,
        display: Value,
    ) -> Result<Attached, String> {
        let res = self.call(
            "terminal.attach",
            json!({
                "terminal": terminal,
                "cols": cols,
                "rows": rows,
                "history": history,
                "display": display,
            }),
            Duration::from_secs(5),
        )?;
        let channel = res["channel"]
            .as_u64()
            .ok_or_else(|| format!("terminal.attach returned no channel: {res}"))?
            as u32;
        let auto = res["automatic_input"] == true;
        let stream = self.register_stream(channel, auto);
        Ok(Attached {
            channel,
            terminal: res["terminal"].clone(),
            stream,
        })
    }

    pub fn terminal_get(&self, address: &str) -> Result<Value, String> {
        self.call("terminal.get", json!({ "terminal": address }), Duration::from_secs(5))
    }

    pub fn terminal_read(&self, address: &str) -> Result<Value, String> {
        self.call("terminal.read", json!({ "terminal": address }), Duration::from_secs(5))
    }

    pub fn terminal_label(&self, address: &str, labels: Value) -> Result<Value, String> {
        self.call(
            "terminal.label",
            json!({ "terminal": address, "labels": labels }),
            Duration::from_secs(5),
        )
    }

    pub fn terminal_kill(&self, address: &str) -> Result<Value, String> {
        self.call("terminal.kill", json!({ "terminal": address }), Duration::from_secs(5))
    }

    pub fn terminal_rm(&self, address: &str) -> Result<Value, String> {
        self.call("terminal.rm", json!({ "terminal": address }), Duration::from_secs(5))
    }
}

impl Drop for HcClient {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn frame_encode_decode_roundtrip() {
        let encoded = encode_frame(42, FRAME_DATA, b"hello hc");
        let mut cursor = Cursor::new(encoded);
        let (ch, kind, payload) = read_frame(&mut cursor).expect("read frame");
        assert_eq!(ch, 42);
        assert_eq!(kind, FRAME_DATA);
        assert_eq!(payload, b"hello hc");
    }

    #[test]
    fn event_lines_handles_split_chunks_and_status_updates() {
        let snap = json!({ "seq": 10, "terminals": [] });
        let mut lines = EventLines::from_snapshot(&snap);
        let chunk1 = br#"{"jsonrpc":"2.0","method":"event","params":{"seq":11,"type":"created","terminal":"t1","data":{"address":"t1","state":"live","agent":"antigravity"}}}"#;
        let p1 = lines.push(chunk1);
        assert!(!p1.terminals);
        let p2 = lines.push(b"\n");
        assert!(p2.terminals);
        assert_eq!(lines.live_terminals().len(), 1);
        assert_eq!(lines.seq(), 11);

        let st = br#"{"jsonrpc":"2.0","method":"event","params":{"seq":12,"type":"status","terminal":"t1","data":{"status":{"app":"antigravity","state":"working","title":"hi"}}}}"#;
        assert!(lines.push(&[st.as_slice(), b"\n"].concat()).terminals);
        assert_eq!(lines.live_terminals()[0]["status"]["state"], "working");

        let fin = br#"{"jsonrpc":"2.0","method":"event","params":{"seq":13,"type":"finished","terminal":"t1","data":{"exit_code":0}}}"#;
        assert!(lines.push(&[fin.as_slice(), b"\n"].concat()).terminals);
        assert!(lines.live_terminals().is_empty());

        let missed = br#"{"jsonrpc":"2.0","method":"missed","params":{"seq":20,"terminals":[{"address":"t2","state":"live","status_ms":777}]}}"#;
        let pm = lines.push(&[missed.as_slice(), b"\n"].concat());
        assert!(pm.docs && pm.terminals);
        assert_eq!(lines.seq(), 20);
        assert_eq!(lines.live_terminals()[0]["address"], "t2");
        assert_eq!(agent_since(&lines.live_terminals()[0]), Some(777));
        let (_, resynced) = lines.take_seen();
        assert!(resynced);
    }

    #[test]
    fn error_kind_reads_rpc_data_and_top_level_kind() {
        let rpc = json!({
            "code": -32000,
            "message": "machine is connecting",
            "data": { "kind": "unavailable" }
        });
        assert_eq!(error_kind(&rpc.to_string()).as_deref(), Some("unavailable"));
        assert_eq!(
            error_kind(r#"{"kind":"not_found","message":"no terminal"}"#).as_deref(),
            Some("not_found")
        );
        assert_eq!(error_kind("hc connection lost"), None);
        assert_eq!(error_kind(r#"{"data":{"kind":""}}"#), None);
    }

    #[test]
    fn status_helpers_and_seen_high_water_mark() {
        let obj = json!({
            "address": "t9",
            "status": { "state": "blocked", "app": "claude-code", "title": "Fix bug", "msg": "Approve bash", "kind": "permission", "progress": 65 },
            "status_ms": 1234,
            "labels": { "herdr.seen": "4", "herdr.pinned": "1" }
        });
        assert_eq!(status_word(&obj["status"]), Some("blocked"));
        assert_eq!(status_word(&json!("working")), Some("working"));
        assert_eq!(status_word(&Value::Null), None);
        assert_eq!(status_str(&obj, "app"), Some("claude-code"));
        assert_eq!(status_str(&obj, "title"), Some("Fix bug"));
        assert_eq!(status_str(&obj, "msg"), Some("Approve bash"));
        assert_eq!(status_str(&obj, "kind"), Some("permission"));
        assert_eq!(status_progress(&obj), Some(65));
        assert_eq!(agent_since(&obj), Some(1234));
        assert_eq!(seen_turn(&obj), Some(4));
        assert!(is_pinned_label(&obj));

        let bare = json!({ "address": "t10", "labels": { "herdr.seen": "", "herdr.pinned": "" } });
        assert_eq!(seen_turn(&bare), None);
        assert!(!is_pinned_label(&bare));

        let snap = json!({ "seq": 1, "terminals": [{ "address": "t1", "state": "live", "status": { "state": "working" }, "status_ms": 500 }] });
        let mut lines = EventLines::from_snapshot(&snap);
        let l1 = br#"{"jsonrpc":"2.0","method":"event","params":{"seq":2,"type":"labels","terminal":"t1","data":{"record":{"address":"t1","state":"live","status":{"state":"working"},"labels":{"herdr.seen":"5"}}}}}"#;
        let l2 = br#"{"jsonrpc":"2.0","method":"event","params":{"seq":3,"type":"labels","terminal":"t1","data":{"labels":{"herdr.seen":"3"}}}}"#;
        assert!(lines.push(&[l1.as_slice(), b"\n", l2.as_slice(), b"\n"].concat()).terminals);
        let (seen, resynced) = lines.take_seen();
        assert!(!resynced);
        assert_eq!(seen.get("t1"), Some(&5));
        assert_eq!(agent_since(&lines.live_terminals()[0]), Some(500));

        let st = br#"{"jsonrpc":"2.0","method":"event","params":{"seq":4,"type":"status","terminal":"t1","data":{"status":{"state":"idle"}}}}"#;
        assert!(lines.push(&[st.as_slice(), b"\n"].concat()).terminals);
        assert!(agent_since(&lines.live_terminals()[0]).unwrap() >= 500);
    }

    #[test]
    fn from_io_hello_and_binary_frame_roundtrip() {
        let (client_to_server_reader, client_to_server_writer) =
            std::io::pipe().expect("c2s pipe");
        let (server_to_client_reader, server_to_client_writer) =
            std::io::pipe().expect("s2c pipe");

        let server = thread::spawn(move || {
            let mut reader = BufReader::new(client_to_server_reader);
            let mut writer = server_to_client_writer;

            let mut hello_line = String::new();
            let n = reader.read_line(&mut hello_line).expect("read hello line");
            assert!(n > 0);
            let hello: Value = serde_json::from_str(&hello_line).expect("parse hello");
            assert_eq!(hello["method"], "hello");
            assert_eq!(hello["params"]["framed"], true);

            writer
                .write_all(
                    b"{\"jsonrpc\":\"2.0\",\"id\":0,\"result\":{\"server\":\"hc-test\",\"features\":[\"automatic_input\"]}}\n",
                )
                .expect("write hello reply");
            writer.flush().expect("flush hello reply");

            let (channel, kind, payload) = read_frame(&mut reader).expect("read request frame");
            assert_eq!(channel, 0);
            assert_eq!(kind, FRAME_DATA);
            let req: Value = serde_json::from_slice(&payload).expect("parse request");
            assert_eq!(req["method"], "machine.list");

            let reply = json!({
                "jsonrpc": "2.0",
                "id": req["id"],
                "result": { "machines": ["local"] }
            });
            let frame = encode_frame(0, FRAME_DATA, reply.to_string().as_bytes());
            writer.write_all(&frame).expect("write reply frame");
            writer.flush().expect("flush reply frame");

            let mut sink = [0u8; 64];
            let _ = reader.read(&mut sink);
        });

        let client = HcClient::from_io(server_to_client_reader, client_to_server_writer)
            .expect("from_io handshake");
        assert_eq!(client.hello()["server"], "hc-test");
        let res = client.machine_list().expect("machine.list");
        assert_eq!(res["machines"][0], "local");
        client.close();
        server.join().expect("server thread");
    }

    #[test]
    fn from_io_templates_list_and_terminal_run_spec() {
        let (client_to_server_reader, client_to_server_writer) =
            std::io::pipe().expect("c2s pipe");
        let (server_to_client_reader, server_to_client_writer) =
            std::io::pipe().expect("s2c pipe");

        let server = thread::spawn(move || {
            let mut reader = BufReader::new(client_to_server_reader);
            let mut writer = server_to_client_writer;

            let mut hello_line = String::new();
            let n = reader.read_line(&mut hello_line).expect("read hello line");
            assert!(n > 0);
            writer
                .write_all(
                    b"{\"jsonrpc\":\"2.0\",\"id\":0,\"result\":{\"server\":\"hc-test\"}}\n",
                )
                .expect("write hello reply");
            writer.flush().expect("flush hello reply");

            let mut seen = Vec::new();
            while let Ok((channel, kind, payload)) = read_frame(&mut reader) {
                if channel != 0 || kind != FRAME_DATA {
                    continue;
                }
                let req: Value = serde_json::from_slice(&payload).expect("parse request");
                let method = req["method"].as_str().unwrap_or_default().to_owned();
                let params = req["params"].clone();
                seen.push((method.clone(), params));
                let result = match method.as_str() {
                    "templates.list" => json!({
                        "templates": [{ "name": "reviewer", "description": "Review changes", "command": "codex" }]
                    }),
                    "terminal.run" => json!({
                        "address": "t1",
                        "argv": [],
                        "labels": {},
                        "cwd": "/tmp",
                        "state": "live",
                        "created_ms": 1,
                        "screen": "exact",
                        "cols": 80,
                        "rows": 24,
                    }),
                    _ => json!({}),
                };
                let reply = json!({ "jsonrpc": "2.0", "id": req["id"], "result": result });
                let frame = encode_frame(0, FRAME_DATA, reply.to_string().as_bytes());
                writer.write_all(&frame).expect("write reply frame");
                writer.flush().expect("flush reply frame");
            }
            seen
        });

        let client = HcClient::from_io(server_to_client_reader, client_to_server_writer)
            .expect("from_io handshake");
        let templates = client.templates_list().expect("templates.list");
        assert_eq!(templates["templates"][0]["name"], "reviewer");

        let shell = TerminalRunSpec {
            keep: true,
            ..TerminalRunSpec::default()
        };
        let shell_run = client.terminal_run_spec(&shell).expect("shell terminal.run");
        assert_eq!(shell_run["address"], "t1");

        let agent = TerminalRunSpec {
            argv: vec!["claude".into(), "--flag".into()],
            cwd: Some("/work".into()),
            labels: json!({ "neo-yard.source": "test" }),
            on: Some("vps".into()),
            size: Some((100, 30)),
            keep: false,
            display: Some(json!({ "fg": "#ffffff" })),
            ..TerminalRunSpec::default()
        };
        client.terminal_run_spec(&agent).expect("agent terminal.run");

        let line = TerminalRunSpec {
            line: Some("echo hi".into()),
            labels: Value::Null,
            name: Some("t7".into()),
            keep: true,
            no_parent: true,
            ..TerminalRunSpec::default()
        };
        client.terminal_run_spec(&line).expect("line terminal.run");

        client.close();
        let seen = server.join().expect("server thread");
        assert_eq!(seen.len(), 4);

        assert_eq!(seen[0].0, "templates.list");
        assert_eq!(seen[0].1, json!({}));

        let (_, shell_params) = &seen[1];
        assert!(shell_params.get("argv").is_none());
        assert_eq!(shell_params["labels"], json!({}));
        assert_eq!(shell_params["keep"], true);
        assert_eq!(shell_params["env"]["TERM"], "xterm-256color");
        assert_eq!(shell_params["env"]["COLORTERM"], "truecolor");
        assert_eq!(shell_params["env"]["TERM_PROGRAM"], "neo-yard");
        assert!(shell_params.get("cwd").is_none());
        assert!(shell_params.get("line").is_none());
        assert!(shell_params.get("name").is_none());
        assert!(shell_params.get("no_parent").is_none());

        let (_, agent_params) = &seen[2];
        assert_eq!(agent_params["argv"], json!(["claude", "--flag"]));
        assert_eq!(agent_params["cwd"], "/work");
        assert_eq!(agent_params["labels"]["neo-yard.source"], "test");
        assert_eq!(agent_params["on"], "vps");
        assert_eq!(agent_params["size"], json!({ "cols": 100, "rows": 30 }));
        assert_eq!(agent_params["display"]["fg"], "#ffffff");
        assert_eq!(agent_params["keep"], false);

        let (_, line_params) = &seen[3];
        assert_eq!(line_params["line"], "echo hi");
        assert_eq!(line_params["labels"], json!({}));
        assert_eq!(line_params["name"], "t7");
        assert_eq!(line_params["keep"], true);
        assert_eq!(line_params["no_parent"], true);
        assert!(line_params.get("argv").is_none());
    }
    #[test]
    fn stream_burst_over_old_queue_cap_is_not_dropped() {
        let (c2s_reader, c2s_writer) = std::io::pipe().expect("c2s pipe");
        let (s2c_reader, mut s2c_writer) = std::io::pipe().expect("s2c pipe");

        let server = thread::spawn(move || {
            let mut reader = BufReader::new(c2s_reader);
            let mut hello = String::new();
            reader.read_line(&mut hello).expect("read hello");
            s2c_writer
                .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":0,\"result\":{\"server\":\"hc-test\"}}\n")
                .expect("hello reply");
            s2c_writer.flush().expect("flush hello");
            let (channel, kind, payload) = read_frame(&mut reader).expect("attach request");
            assert_eq!(channel, 0);
            assert_eq!(kind, FRAME_DATA);
            let req: Value = serde_json::from_slice(&payload).expect("request json");
            assert_eq!(req["method"], "terminal.attach");
            let reply = json!({
                "jsonrpc": "2.0",
                "id": req["id"],
                "result": { "channel": 5, "terminal": { "address": "t1" } }
            });
            s2c_writer
                .write_all(&encode_frame(0, FRAME_DATA, reply.to_string().as_bytes()))
                .expect("attach reply");
            // 300 frames exceed the old 128-slot stream queue while the
            // client is still processing the attach reply.
            for index in 0..300u32 {
                let payload = index.to_le_bytes();
                s2c_writer
                    .write_all(&encode_frame(5, FRAME_DATA, &payload))
                    .expect("stream frame");
            }
            s2c_writer.flush().expect("flush frames");
            let mut sink = [0u8; 1];
            let _ = reader.read(&mut sink);
        });

        let client = HcClient::from_io(s2c_reader, c2s_writer).expect("from_io");
        let attached = client
            .terminal_attach("t1", 80, 24, 0, json!({}))
            .expect("terminal_attach");
        let mut received = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while received.len() < 300 && std::time::Instant::now() < deadline {
            match attached.stream.recv_timeout(Duration::from_millis(50)) {
                Ok(StreamEvent::Data(bytes)) => received.push(bytes),
                Ok(other) => panic!("unexpected stream event: {other:?}"),
                Err(_) => {}
            }
        }
        assert_eq!(received.len(), 300);
        assert_eq!(received[0], 0u32.to_le_bytes());
        assert_eq!(received[299], 299u32.to_le_bytes());
        assert!(!client.is_closed());
        client.close();
        server.join().expect("server thread");
    }

    #[test]
    fn outbound_frame_burst_does_not_fail_shared_connection() {
        struct SlowWriter {
            hello_done: bool,
            blocked: Sender<()>,
            release: Receiver<()>,
            open: bool,
        }
        impl Write for SlowWriter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                if !self.hello_done {
                    self.hello_done = true;
                    return Ok(buf.len());
                }
                if !self.open {
                    let _ = self.blocked.send(());
                    let _ = self.release.recv();
                    self.open = true;
                }
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let (reader, mut hello_writer) = std::io::pipe().expect("s2c pipe");
        hello_writer
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":0,\"result\":{\"server\":\"hc-test\"}}\n")
            .expect("hello reply");
        hello_writer.flush().expect("flush hello");
        let (blocked_tx, blocked_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let client = HcClient::from_io(
            reader,
            SlowWriter {
                hello_done: false,
                blocked: blocked_tx,
                release: release_rx,
                open: false,
            },
        )
        .expect("from_io");
        // First frame stalls the writer thread, then a burst far beyond the
        // old 512-frame queue must still be accepted without closing hc.
        assert!(client.send_credit(1, 1));
        blocked_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("writer blocked");
        for _ in 0..600 {
            assert!(client.send_credit(1, 1));
        }
        assert!(!client.is_closed());
        let _ = release_tx.send(());
        thread::sleep(Duration::from_millis(20));
        assert!(!client.is_closed());
        client.close();
        drop(hello_writer);
    }

}
