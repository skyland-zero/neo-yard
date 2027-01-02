//! Engine-thread `herdr-core` hub (`events.subscribe` real-time push) and
//! multi-session terminal pool backed by `libghostty-vt` 1.1.0.
//!
//! - One shared `HcClient` connection drives machine/terminal state updates and
//!   multiplexes all terminal byte streams.
//! - New terminals are created with `keep: true` (like `herdr-app`) so their
//!   machine's core recovers them in place after a core restart/loss.
//! - Owned sessions (spawned by Neo Yard) keep running in `herdr-core` when a
//!   tab is closed or the app exits; only an explicit `kill_session` ends them.
//! - Attached sessions (existing `hc` agents/shells) are ONLY detached on close
//!   and are never killed.
//! - Lost/closed streams and transient attach failures retry automatically when
//!   the core reconnects, a remote machine reconnects, or the terminal is live.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use futures_channel::mpsc;
use futures_util::StreamExt;
use nsh_core::prelude::*;
use serde::Serialize;
use serde_json::{Value, json};
use yard_hc::{EventLines, HcClient, StreamEvent};
use yard_vt::ghostty_vt::search::{Scroll as GScroll, Search as GSearch};
use yard_vt::ghostty_vt::terminal::{PointSpace, ScrollViewport};
use yard_vt::{EmuEvent, Emulator};

use crate::native::paint::{CursorPaint, Highlights, Renderer, RowPaint, Theme};
use crate::native::rows::{Drawn, place};

/// Scrollback lines retained per live terminal session.
pub const SCROLLBACK: usize = 5_000;

/// Live `herdr-core` cluster snapshot pushed to TSX via `events.subscribe`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HcSnapshot {
    pub connected: bool,
    pub connecting: bool,
    pub error: Option<String>,
    pub core: Value,
    pub machines: Vec<Value>,
    pub terminals: Vec<Value>,
    pub seq: u64,
}

/// Live per-session telemetry exposed to TSX.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStats {
    pub session_id: String,
    pub state: String,
    pub address: Option<String>,
    pub owned: bool,
    pub cols: u16,
    pub rows: u16,
    pub bytes_rx: u64,
    pub frames: u64,
    pub last_dirty_rows: u32,
    pub win32_input_mode: bool,
    pub alt_screen: bool,
    pub cursor_x: u16,
    pub cursor_y: u16,
    pub error: Option<String>,
}

/// Whether a terminal stream close reason means the program ended for good.
/// Other reasons (`lost`, `restarted`, `server_stop`, …) are recoverable for
/// kept terminals and should be reattached.
fn close_reason_is_final(reason: &str) -> bool {
    let r = reason.strip_prefix("closed:").unwrap_or("");
    matches!(r, "exited" | "killed" | "finished")
}

/// Bounded absolute-scrollback `RowPaint` cache for scrubbing history without
/// re-iterating `libghostty-vt` cells on revisited lines.
const MAX_SCROLL_CACHE_ROWS: usize = 1024;
/// Bounded parked `RowSlot` canvas cache keyed by absolute scrollback row.
/// Because `nsh-platform-windows` skips bitmap rasterization for text canvases
/// (`ID2D1CommandList` only, ~2–4 KB each), parking up to 256 recently scrolled
/// row canvases keeps fast history scrubbing at pure GPU composite speed with
/// zero DirectWrite `CreateTextFormat` / `CreateTextLayout` calls.
const MAX_SLOT_CACHE_ROWS: usize = 256;

struct ScrollRowCache {
    key: Option<(u64, u16, u16, usize)>,
    map: HashMap<usize, Drawn>,
    order: VecDeque<usize>,
}

impl ScrollRowCache {
    fn new() -> Self {
        Self {
            key: None,
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn clear(&mut self) {
        self.key = None;
        self.map.clear();
        self.order.clear();
    }

    fn sync_key(&mut self, key: (u64, u16, u16, usize)) {
        if self.key != Some(key) {
            self.map.clear();
            self.order.clear();
            self.key = Some(key);
        }
    }

    fn get(&self, abs_y: usize) -> Option<Drawn> {
        self.map.get(&abs_y).cloned()
    }

    fn insert(&mut self, abs_y: usize, drawn: Drawn) {
        if self.map.contains_key(&abs_y) {
            self.map.insert(abs_y, drawn);
            return;
        }
        while self.order.len() >= MAX_SCROLL_CACHE_ROWS {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
        self.order.push_back(abs_y);
        self.map.insert(abs_y, drawn);
    }
}

struct SlotCache {
    key: Option<(u64, u16, u16, usize)>,
    map: HashMap<usize, (Drawn, RowSlot)>,
    order: VecDeque<usize>,
}

impl SlotCache {
    fn new() -> Self {
        Self {
            key: None,
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn clear_into(&mut self, spare: &mut Vec<RowSlot>) {
        self.key = None;
        self.order.clear();
        for (_, (_, s)) in self.map.drain() {
            s.park();
            spare.push(s);
        }
    }

    fn sync_key(&mut self, key: (u64, u16, u16, usize), spare: &mut Vec<RowSlot>) {
        if self.key != Some(key) {
            self.clear_into(spare);
            self.key = Some(key);
        }
    }

    fn take(&mut self, abs_y: usize) -> Option<(Drawn, RowSlot)> {
        let hit = self.map.remove(&abs_y)?;
        if let Some(pos) = self.order.iter().position(|&k| k == abs_y) {
            self.order.remove(pos);
        }
        Some(hit)
    }

    fn park(&mut self, abs_y: usize, drawn: Drawn, slot: RowSlot, spare: &mut Vec<RowSlot>) {
        slot.park();
        if let Some((_, prev)) = self.map.insert(abs_y, (drawn, slot)) {
            prev.park();
            spare.push(prev);
            if let Some(pos) = self.order.iter().position(|&k| k == abs_y) {
                self.order.remove(pos);
            }
            self.order.push_back(abs_y);
            return;
        }
        while self.map.len() > MAX_SLOT_CACHE_ROWS {
            if let Some(old_key) = self.order.pop_front()
                && let Some((_, old_slot)) = self.map.remove(&old_key)
            {
                old_slot.park();
                spare.push(old_slot);
            } else if self.order.is_empty() {
                break;
            }
        }
        self.order.push_back(abs_y);
    }
}

/// One row canvas slot on the recycling strip (GPU-positioned via `y_av`).
#[derive(Clone)]
pub struct RowSlot {
    pub id: u64,
    pub paint: Signal<Rc<RowPaint>>,
    pub at: Rc<Cell<i32>>,
    pub y_av: AnimatedValue,
}

impl PartialEq for RowSlot {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl RowSlot {
    fn new(paint: Rc<RowPaint>, at: i32, line_h: f32) -> Self {
        thread_local! {
            static NEXT: Cell<u64> = const { Cell::new(1) };
        }
        let id = NEXT.replace(NEXT.get() + 1);
        RowSlot {
            id,
            paint: signal(paint),
            at: Rc::new(Cell::new(at)),
            y_av: animated_value(at as f32 * line_h),
        }
    }

    fn set_at(&self, at: i32, line_h: f32) {
        if self.at.get() != at {
            self.at.set(at);
            self.y_av.set(at as f32 * line_h);
        }
    }

    fn park(&self) {
        if self.at.get() != -10_000 {
            self.at.set(-10_000);
            self.y_av.set(-10_000.0);
        }
    }
}

enum HubEvent {
    Connected {
        generation: u64,
        client: Arc<HcClient>,
        machines: Vec<Value>,
        event_rx: std::sync::mpsc::Receiver<StreamEvent>,
        event_ch: u32,
        snapshot: Value,
    },
    ConnectFailed {
        generation: u64,
        error: String,
    },
    EventBytes {
        generation: u64,
        bytes: Vec<u8>,
    },
    MachinesUpdated {
        generation: u64,
        machines: Vec<Value>,
    },
    Lost {
        generation: u64,
        reason: String,
    },
}

pub struct HcHub {
    pub state: Signal<HcSnapshot>,
    pub notify_event: Signal<Option<(u64, String, String, String)>>,
    pub bound_address_event: Signal<Option<(u64, String, String)>>,
    notify_seq: Cell<u64>,
    bound_seq: Cell<u64>,
    seen_high: RefCell<HashMap<String, u64>>,
    locally_closed: RefCell<HashSet<String>>,
    last_synced_titles: RefCell<HashMap<String, Option<String>>>,
    backfilled_addrs: RefCell<HashSet<String>>,
    client: RefCell<Option<Arc<HcClient>>>,
    events: RefCell<EventLines>,
    sessions: RefCell<HashMap<String, Rc<LiveTerm>>>,
    started: Cell<bool>,
    reconnect_pending: Cell<bool>,
    machine_poll_gen: Cell<u64>,
    /// Generation of the current hub connection attempt/instance. Events from
    /// an older connection (late `Lost`/`EventBytes`/`Connected`) are ignored
    /// so they can never tear down or corrupt a newer connection.
    connection_gen: Cell<u64>,
    owner: Owner,
}

impl HcHub {
    fn new() -> Rc<Self> {
        let owner = Owner::detached();
        owner.run(|| {
            Rc::new(Self {
                state: signal(HcSnapshot::default()),
                notify_event: signal(None),
                bound_address_event: signal(None),
                notify_seq: Cell::new(0),
                bound_seq: Cell::new(0),
                seen_high: RefCell::new(HashMap::new()),
                locally_closed: RefCell::new(HashSet::new()),
                last_synced_titles: RefCell::new(HashMap::new()),
                backfilled_addrs: RefCell::new(HashSet::new()),
                client: RefCell::new(None),
                events: RefCell::new(EventLines::default()),
                sessions: RefCell::new(HashMap::new()),
                started: Cell::new(false),
                reconnect_pending: Cell::new(false),
                machine_poll_gen: Cell::new(0),
                connection_gen: Cell::new(0),
                owner,
            })
        })
    }

    pub fn push_notification(&self, session_id: String, title: String, body: String) {
        let seq = self.notify_seq.get().wrapping_add(1).max(1);
        self.notify_seq.set(seq);
        self.notify_event.set(Some((seq, session_id, title, body)));
    }

    pub fn note_session_address(&self, session_id: String, address: String) {
        let seq = self.bound_seq.get().wrapping_add(1).max(1);
        self.bound_seq.set(seq);
        self.bound_address_event
            .set(Some((seq, session_id, address)));
    }

    pub fn seen_high_water(&self, addr: &str) -> Option<u64> {
        self.seen_high.borrow().get(addr).copied()
    }

    pub fn mark_tab_locally_closed(&self, addr: &str) {
        self.locally_closed.borrow_mut().insert(addr.to_owned());
        self.backfilled_addrs.borrow_mut().remove(addr);
    }

    pub fn clear_tab_locally_closed(&self, addr: &str) {
        self.locally_closed.borrow_mut().remove(addr);
    }

    pub fn is_tab_locally_closed(&self, addr: &str) -> bool {
        self.locally_closed.borrow().contains(addr)
    }

    pub fn locally_closed_snapshot(&self) -> Vec<String> {
        self.locally_closed.borrow().iter().cloned().collect()
    }

    pub fn synced_title(&self, addr: &str) -> Option<Option<String>> {
        self.last_synced_titles.borrow().get(addr).cloned()
    }

    pub fn synced_title_keys(&self) -> Vec<String> {
        self.last_synced_titles.borrow().keys().cloned().collect()
    }

    pub fn set_synced_title(&self, addr: &str, title: Option<String>) {
        self.last_synced_titles
            .borrow_mut()
            .insert(addr.to_owned(), title);
    }

    pub fn remove_synced_title(&self, addr: &str) {
        self.last_synced_titles.borrow_mut().remove(addr);
    }

    pub fn mark_backfilled(&self, addr: &str) -> bool {
        self.backfilled_addrs.borrow_mut().insert(addr.to_owned())
    }

    pub fn reset_sync_tracking(&self) {
        self.backfilled_addrs.borrow_mut().clear();
    }

    pub fn ensure_started(self: &Rc<Self>) {
        if self.started.get() || self.client.borrow().is_some() {
            return;
        }
        self.started.set(true);
        let my_gen = self.connection_gen.get().wrapping_add(1);
        self.connection_gen.set(my_gen);
        self.owner.run(|| {
            let mut s = self.state.get_untracked();
            s.connecting = true;
            s.error = None;
            self.state.set(s);
        });

        let (tx, mut rx) = mpsc::unbounded::<HubEvent>();
        let me = Rc::clone(self);
        self.owner.run(|| {
            spawn(async move {
                while let Some(ev) = rx.next().await {
                    me.handle_hub_event(ev);
                }
            });
        });

        let tx_conn = tx.clone();
        std::thread::Builder::new()
            .name("yard-hc-connect".into())
            .spawn(move || {
                let res = (|| -> Result<HubEvent, String> {
                    let hc_bin = crate::native::deploy::ensure_local_herdr_core();
                    let client = HcClient::connect(hc_bin.as_deref())?;
                    let machines_val = client
                        .machine_list()
                        .unwrap_or_else(|_| json!({ "machines": [] }));
                    let machines = machines_val["machines"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    let (event_ch, snapshot, event_rx) = client.events_subscribe()?;
                    Ok(HubEvent::Connected {
                        generation: my_gen,
                        client,
                        machines,
                        event_rx,
                        event_ch,
                        snapshot,
                    })
                })();
                match res {
                    Ok(connected) => {
                        let _ = tx_conn.unbounded_send(connected);
                    }
                    Err(err) => {
                        let _ = tx_conn.unbounded_send(HubEvent::ConnectFailed {
                            generation: my_gen,
                            error: err,
                        });
                    }
                }
            })
            .ok();

        // Keep event pump alive via stored receiver task above; forwarder thread starts in Connected.
        let _ = tx;
    }

    /// Close the current connection (if any) and stop reconnecting. Used on
    /// application exit so the `hc connect` child process is not orphaned.
    pub fn shutdown(self: &Rc<Self>) {
        self.connection_gen
            .set(self.connection_gen.get().wrapping_add(1));
        self.started.set(false);
        self.reconnect_pending.set(false);
        self.machine_poll_gen
            .set(self.machine_poll_gen.get().wrapping_add(1));
        if let Some(old) = self.client.borrow_mut().take() {
            old.close();
        }
    }

    pub fn reconnect(self: &Rc<Self>) {
        // Bump the generation immediately so any in-flight connect or event
        // thread from the previous connection becomes stale, and close the
        // old client so its reader/event threads terminate instead of leaking.
        self.connection_gen
            .set(self.connection_gen.get().wrapping_add(1));
        self.started.set(false);
        self.reconnect_pending.set(false);
        self.machine_poll_gen
            .set(self.machine_poll_gen.get().wrapping_add(1));
        if let Some(old) = self.client.borrow_mut().take() {
            old.close();
        }
        self.ensure_started();
    }

    pub fn reconnect_machine(self: &Rc<Self>, name: &str) -> Result<(), String> {
        let Some(client) = self.client() else {
            return Err("herdr-core is not connected".to_owned());
        };
        let res = client.machine_connect(name);
        self.refresh_machines();
        res.map(|_| ())
    }

    pub fn refresh_machines(self: &Rc<Self>) {
        let Some(client) = self.client() else {
            return;
        };
        let generation = self.connection_gen.get();
        let me = Rc::clone(self);
        self.owner.run(|| {
            spawn(async move {
                let res = blocking(move || {
                    let val = client
                        .machine_list()
                        .unwrap_or_else(|_| json!({ "machines": [] }));
                    val["machines"].as_array().cloned().unwrap_or_default()
                })
                .await;
                if let Ok(machines) = res {
                    me.handle_hub_event(HubEvent::MachinesUpdated { generation, machines });
                }
            });
        });
    }

    fn start_machine_poll(self: &Rc<Self>) {
        let my_gen = self.machine_poll_gen.get().wrapping_add(1);
        self.machine_poll_gen.set(my_gen);
        let me = Rc::clone(self);
        self.owner.run(|| {
            spawn(async move {
                loop {
                    timer(Duration::from_secs(15)).await;
                    if me.machine_poll_gen.get() != my_gen || me.client().is_none() {
                        break;
                    }
                    me.refresh_machines();
                }
            });
        });
    }

    fn schedule_reconnect(self: &Rc<Self>) {
        if self.reconnect_pending.replace(true) {
            return;
        }
        let generation = self.connection_gen.get();
        let me = Rc::clone(self);
        self.owner.run(|| {
            spawn(async move {
                timer(Duration::from_secs(3)).await;
                me.reconnect_pending.set(false);
                // Ignore this timer if a manual reconnect or a newer
                // connection attempt has already superseded the generation.
                if me.connection_gen.get() != generation || me.client().is_some() {
                    return;
                }
                me.started.set(false);
                me.ensure_started();
            });
        });
    }

    fn handle_hub_event(self: &Rc<Self>, ev: HubEvent) {
        let ev_gen = match &ev {
            HubEvent::Connected { generation, .. }
            | HubEvent::ConnectFailed { generation, .. }
            | HubEvent::EventBytes { generation, .. }
            | HubEvent::MachinesUpdated { generation, .. }
            | HubEvent::Lost { generation, .. } => *generation,
        };
        if ev_gen != self.connection_gen.get() {
            // Stale event from an older connection/attempt: ignore.
            if let HubEvent::Connected { client, .. } = ev {
                client.close();
            }
            return;
        }
        match ev {
            HubEvent::Connected {
                generation: _,
                client,
                machines,
                event_rx,
                event_ch,
                snapshot,
            } => {
                if let Some(old) = self.client.borrow_mut().replace(Arc::clone(&client)) {
                    old.close();
                }
                self.reset_sync_tracking();
                let lines = EventLines::from_snapshot(&snapshot);
                let terminals = lines.live_terminals();
                let seq = lines.seq();
                *self.events.borrow_mut() = lines;
                let core = client.hello().get("core").cloned().unwrap_or(Value::Null);
                self.state.set(HcSnapshot {
                    connected: true,
                    connecting: false,
                    error: None,
                    core,
                    machines,
                    terminals,
                    seq,
                });

                // Forward `events.subscribe` stream frames into the engine thread.
                let (ev_tx, mut ev_rx) = mpsc::unbounded::<HubEvent>();
                let me = Rc::clone(self);
                self.owner.run(|| {
                    spawn(async move {
                        while let Some(item) = ev_rx.next().await {
                            me.handle_hub_event(item);
                            while let Ok(more) = ev_rx.try_recv() {
                                me.handle_hub_event(more);
                            }
                        }
                    });
                });

                let reader_client = Arc::clone(&client);
                let event_gen = self.connection_gen.get();
                std::thread::Builder::new()
                    .name("yard-hc-events".into())
                    .spawn(move || {
                        let mut reported_lost = false;
                        for item in event_rx {
                            match item {
                                StreamEvent::Data(bytes) => {
                                    let len = bytes.len();
                                    if ev_tx
                                        .unbounded_send(HubEvent::EventBytes {
                                            generation: event_gen,
                                            bytes,
                                        })
                                        .is_err()
                                    {
                                        reported_lost = true;
                                        break;
                                    }
                                    reader_client.send_credit(event_ch, len);
                                }
                                StreamEvent::Closed(info) => {
                                    let _ = ev_tx.unbounded_send(HubEvent::Lost {
                                        generation: event_gen,
                                        reason: format!("events stream closed: {info}"),
                                    });
                                    reported_lost = true;
                                    break;
                                }
                                StreamEvent::Lost => {
                                    let _ = ev_tx.unbounded_send(HubEvent::Lost {
                                        generation: event_gen,
                                        reason: "herdr-core connection lost".into(),
                                    });
                                    reported_lost = true;
                                    break;
                                }
                            }
                        }
                        if !reported_lost {
                            // The bounded stream queue overflowed/lost its
                            // sender; tell the hub so it reconnects and
                            // resynchronizes from a fresh snapshot.
                            let _ = ev_tx.unbounded_send(HubEvent::Lost {
                                generation: event_gen,
                                reason: "events stream ended".into(),
                            });
                        }
                    })
                    .ok();

                // Kick sessions waiting for a client connection and reattach
                // streams that were lost with the previous connection.
                self.retry_sessions_on_connect();

                // Refresh `machine.list` periodically (events.subscribe only pushes terminals/docs).
                self.start_machine_poll();
            }
            HubEvent::ConnectFailed { generation: _, error } => {
                self.started.set(false);
                let mut s = self.state.get_untracked();
                s.connected = false;
                s.connecting = false;
                s.error = Some(error);
                self.state.set(s);
                self.schedule_reconnect();
            }
            HubEvent::EventBytes { generation: _, bytes } => {
                let (changed, missed, terminals, seq, seen_delta, resynced) = {
                    let mut lines = self.events.borrow_mut();
                    let p = lines.push(&bytes);
                    let (seen_delta, resynced) = lines.take_seen();
                    if p.terminals {
                        (
                            true,
                            p.docs,
                            lines.live_terminals(),
                            lines.seq(),
                            seen_delta,
                            resynced,
                        )
                    } else {
                        (false, p.docs, Vec::new(), lines.seq(), seen_delta, resynced)
                    }
                };
                if resynced {
                    self.seen_high.borrow_mut().clear();
                    self.reset_sync_tracking();
                }
                if !seen_delta.is_empty() {
                    let mut map = self.seen_high.borrow_mut();
                    for (addr, turn) in seen_delta {
                        let entry = map.entry(addr).or_insert(turn);
                        if turn > *entry {
                            *entry = turn;
                        }
                    }
                }
                if changed {
                    let live_addrs: HashSet<String> = terminals
                        .iter()
                        .filter_map(|t| {
                            t.get("address")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                        })
                        .collect();
                    let mut s = self.state.get_untracked();
                    s.terminals = terminals;
                    s.seq = seq;
                    self.state.set(s);
                    self.retry_sessions_for_live(&live_addrs);
                }
                if missed {
                    self.refresh_machines();
                }
            }
            HubEvent::MachinesUpdated { generation: _, machines } => {
                let mut s = self.state.get_untracked();
                if s.machines != machines {
                    s.machines = machines;
                    self.state.set(s);
                    self.retry_sessions_after_machines();
                }
            }
            HubEvent::Lost { generation: _, reason } => {
                self.machine_poll_gen
                    .set(self.machine_poll_gen.get().wrapping_add(1));
                if let Some(old) = self.client.borrow_mut().take() {
                    old.close();
                }
                let mut s = self.state.get_untracked();
                s.connected = false;
                s.connecting = false;
                s.error = Some(reason);
                self.state.set(s);
                self.schedule_reconnect();
            }
        }
    }

    fn retry_sessions_on_connect(&self) {
        let sessions: Vec<Rc<LiveTerm>> = self.sessions.borrow().values().cloned().collect();
        for t in sessions {
            t.on_hub_connected();
        }
    }

    fn retry_sessions_for_live(&self, live: &HashSet<String>) {
        if live.is_empty() {
            return;
        }
        let sessions: Vec<Rc<LiveTerm>> = self.sessions.borrow().values().cloned().collect();
        for t in sessions {
            t.retry_if_address_live(live);
        }
    }

    fn retry_sessions_after_machines(&self) {
        let sessions: Vec<Rc<LiveTerm>> = self.sessions.borrow().values().cloned().collect();
        for t in sessions {
            t.retry_attach_now();
        }
    }

    pub fn client(&self) -> Option<Arc<HcClient>> {
        self.client.borrow().clone()
    }

    pub fn session(self: &Rc<Self>, id: &str) -> Rc<LiveTerm> {
        if let Some(existing) = self.sessions.borrow().get(id) {
            return Rc::clone(existing);
        }
        let term = LiveTerm::new(id.to_owned(), self.owner.clone());
        self.sessions.borrow_mut().insert(id.to_owned(), Rc::clone(&term));
        term
    }

    /// Detach a session from this Yard window while leaving its process alive
    /// in `herdr-core` (the terminal keeps `keep: true`).
    pub fn close_session(self: &Rc<Self>, id: &str) {
        if let Some(term) = self.sessions.borrow_mut().remove(id) {
            term.teardown(false);
        }
    }

    /// Explicitly end a session's process (`terminal.kill`) and detach it.
    pub fn kill_session(self: &Rc<Self>, id: &str) {
        if let Some(term) = self.sessions.borrow_mut().remove(id) {
            term.teardown(true);
        }
    }

    pub fn existing_session(&self, id: &str) -> Option<Rc<LiveTerm>> {
        self.sessions.borrow().get(id).cloned()
    }

    /// Runs an async task on the hub's detached owner so closing a modal or
    /// switching sidebar tabs never cancels persistence or port-tunnel RPCs.
    pub fn spawn_bg(&self, fut: impl std::future::Future<Output = ()> + 'static) {
        self.owner.run(|| spawn(fut));
    }
}

pub struct LiveTerm {
    session_id: String,
    search: RefCell<Option<GSearch>>,
    pub emu: RefCell<Emulator>,
    renderer: RefCell<Renderer>,
    rows: RefCell<Vec<(Drawn, RowSlot)>>,
    spare: RefCell<Vec<RowSlot>>,
    pub slots: Signal<Vec<RowSlot>>,
    pub top: Signal<i32>,
    pub cols: Signal<u16>,
    pub cursor: Signal<CursorPaint>,
    pub rev: Signal<u64>,
    pub scroll_info: Signal<(usize, usize, usize)>,
    pub theme: RefCell<Rc<Theme>>,
    pub stats: Signal<SessionStats>,
    pub live_title: Signal<String>,
    pub live_pwd: Signal<String>,
    pub live_progress: Signal<Option<u8>>,
    pub bell_seq: Signal<u64>,
    pub focus_seq: Signal<u64>,
    client: RefCell<Option<Arc<HcClient>>>,
    channel: Cell<Option<u32>>,
    address: RefCell<Option<String>>,
    owned: Cell<bool>,
    pending_start: RefCell<
        Option<(
            u16,
            u16,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<Vec<String>>,
            bool,
        )>,
    >,
    launch_argv: RefCell<Option<Vec<String>>>,
    /// Default local shell command chosen in Settings (e.g. `pwsh.exe`, `nu.exe`, `bash`).
    shell: RefCell<Option<String>>,
    /// Owning project metadata stamped onto `neo-yard.*` labels at `terminal.run`.
    project_meta: RefCell<Option<yard_core::tab_sync::TabProjectMeta>>,
    cell_px: Cell<(u16, u16)>,
    line_h: Cell<f32>,
    prev_cursor_visible: Cell<bool>,
    scroll_cache: RefCell<ScrollRowCache>,
    slot_cache: RefCell<SlotCache>,
    pending_full: Cell<bool>,
    frame_pending: Cell<bool>,
    redraw_tx: RefCell<Option<mpsc::UnboundedSender<bool>>>,
    bytes_rx: Cell<u64>,
    frames: Cell<u64>,
    content_gen: Cell<u64>,
    /// `(scroll_top_row, history, cols, rows, content_gen)` of the last clean frame,
    /// enabling O(|delta|) row-paint reuse during pure scrollback scrolling.
    last_scroll: Cell<Option<(usize, usize, u16, u16, u64)>>,
    starting: Cell<bool>,
    stopped: Cell<bool>,
    /// Explicit kill (`kill_session`): owned terminals are killed. Normal tab
    /// close and app exit leave this false so terminals keep running in core.
    close_requested: Cell<bool>,
    /// The terminal is gone for good (`finished` / `not_found`): no auto retry.
    ended: Cell<bool>,
    retry_gen: Cell<u64>,
    retry_attempt: Cell<u32>,
    /// Generation of the current launch/attach attempt. Teardown or a newer
    /// attempt bumps it so a late `terminal.attach`/`terminal.run` reply can
    /// never overwrite the newer channel/client state.
    attach_gen: Cell<u64>,
    owner: Owner,
}

impl LiveTerm {
    fn new(session_id: String, owner: Owner) -> Rc<Self> {
        owner.run(|| {
            let emu = Emulator::new(80, 24, SCROLLBACK);
            let theme = Rc::new(Theme::default());
            let initial_stats = SessionStats {
                session_id: session_id.clone(),
                state: "idle".into(),
                cols: 80,
                rows: 24,
                ..Default::default()
            };
            let term = Rc::new(Self {
                session_id,
                search: RefCell::new(None),
                emu: RefCell::new(emu),
                renderer: RefCell::new(Renderer::new()),
                rows: RefCell::new(Vec::new()),
                spare: RefCell::new(Vec::new()),
                slots: signal(Vec::new()),
                top: signal(0),
                cols: signal(80),
                cursor: signal(CursorPaint::default()),
                rev: signal(0),
                scroll_info: signal((0, 0, 24)),
                theme: RefCell::new(theme),
                stats: signal(initial_stats),
                live_title: signal(String::new()),
                live_pwd: signal(String::new()),
                live_progress: signal(None),
                bell_seq: signal(0),
                focus_seq: signal(0),
                client: RefCell::new(None),
                channel: Cell::new(None),
                address: RefCell::new(None),
                owned: Cell::new(false),
                pending_start: RefCell::new(None),
                launch_argv: RefCell::new(None),
                shell: RefCell::new(None),
                project_meta: RefCell::new(None),
                cell_px: Cell::new((8, 16)),
                line_h: Cell::new(19.5),
                prev_cursor_visible: Cell::new(false),
                scroll_cache: RefCell::new(ScrollRowCache::new()),
                slot_cache: RefCell::new(SlotCache::new()),
                pending_full: Cell::new(true),
                frame_pending: Cell::new(false),
                redraw_tx: RefCell::new(None),
                bytes_rx: Cell::new(0),
                frames: Cell::new(0),
                content_gen: Cell::new(0),
                last_scroll: Cell::new(None),
                starting: Cell::new(false),
                stopped: Cell::new(false),
                close_requested: Cell::new(false),
                ended: Cell::new(false),
                retry_gen: Cell::new(0),
                retry_attempt: Cell::new(0),
                attach_gen: Cell::new(0),
                owner,
            });
            term.invalidate(true);
            term
        })
    }

    /// Install a redraw wakeup loop running inside a live component reactive runtime
    /// so non-reactive module calls (such as `session_search`) can trigger `sync_frame`
    /// immediately without hitting `"no reactive runtime"`.
    pub fn attach_redraw_loop(self: &Rc<Self>) {
        if self.redraw_tx.borrow().as_ref().is_some_and(|tx| !tx.is_closed()) {
            return;
        }
        let (tx, mut rx) = mpsc::unbounded::<bool>();
        *self.redraw_tx.borrow_mut() = Some(tx);
        let weak = Rc::downgrade(self);
        // Owned by the hub, not by whichever terminal component mounted first:
        // an unmounting tab must not dispose the redraw loop (or any row slots
        // it creates while syncing frames).
        self.owner.run(|| {
            spawn(async move {
                while let Some(full) = rx.next().await {
                    let mut do_full = full;
                    while let Ok(more) = rx.try_recv() {
                        do_full |= more;
                    }
                    let Some(me) = weak.upgrade() else { break };
                    me.sync_frame(do_full);
                }
            });
        });
    }

    pub fn request_redraw(self: &Rc<Self>, full: bool) {
        if let Some(tx) = self.redraw_tx.borrow().as_ref()
            && tx.unbounded_send(full).is_ok()
        {
            return;
        }
        self.invalidate(full);
    }

    pub fn invalidate(self: &Rc<Self>, full: bool) {
        if full {
            self.pending_full.set(true);
        }
        if self.frame_pending.replace(true) {
            return;
        }
        let me = Rc::clone(self);
        self.owner.run(|| {
            spawn(async move {
                next_frame().await;
                me.frame_pending.set(false);
                me.sync_frame(false);
            });
        });
    }

    pub fn set_theme(self: &Rc<Self>, theme: Rc<Theme>) {
        if **self.theme.borrow() == *theme {
            return;
        }
        *self.theme.borrow_mut() = theme.clone();
        self.emu.borrow_mut().set_palette(theme.palette.clone());
        self.content_gen.set(self.content_gen.get().wrapping_add(1));
        self.invalidate(true);
    }

    pub fn set_cell_size(&self, w: u16, h: u16) {
        let next = (w.max(4), h.max(8));
        if self.cell_px.get() != next {
            self.cell_px.set(next);
            self.emu.borrow_mut().set_cell_size(next.0, next.1);
        }
    }

    pub fn set_line_h(&self, line_h: f32) {
        let next = line_h.max(1.0);
        if (self.line_h.get() - next).abs() > 0.01 {
            self.line_h.set(next);
            let rows = self.rows.borrow();
            for (_, s) in rows.iter() {
                let at = s.at.get();
                if at != -10_000 {
                    s.y_av.set(at as f32 * next);
                }
            }
        }
    }

    pub fn resize(self: &Rc<Self>, cols: u16, rows: u16) {
        let (cols, rows) = (cols.clamp(10, 400), rows.clamp(2, 200));
        let changed = {
            let mut emu = self.emu.borrow_mut();
            let same = emu.cols() == cols && emu.rows() == rows;
            if !same {
                emu.resize(cols, rows);
            }
            !same
        };
        if changed {
            self.content_gen.set(self.content_gen.get().wrapping_add(1));
            if let (Some(c), Some(ch)) = (self.client.borrow().as_ref(), self.channel.get()) {
                c.send_resize(ch, cols, rows);
            }
            self.invalidate(true);
        }
    }

    pub fn send_input(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        if let (Some(c), Some(ch)) = (self.client.borrow().as_ref(), self.channel.get()) {
            c.send_data(ch, bytes);
        }
    }

    pub fn send_focus(&self, focused: bool) {
        if let (Some(c), Some(ch)) = (self.client.borrow().as_ref(), self.channel.get()) {
            c.send_focus(ch, focused);
        }
    }

    pub fn scroll(self: &Rc<Self>, delta: isize) {
        self.emu.borrow_mut().scroll(ScrollViewport::Delta(delta));
        self.invalidate(false);
    }

    /// Updates the viewport scrollback offset and returns `true` only when the
    /// whole-row offset actually changed (callers sync the frame atomically with
    /// sub-pixel `sub_y` so fractional smooth-scroll frames do zero row rebuilds).
    pub fn scroll_to_offset(self: &Rc<Self>, offset_from_bottom: usize) -> bool {
        let mut emu = self.emu.borrow_mut();
        let history = emu.history();
        let clamped = offset_from_bottom.min(history);
        let changed = emu.display_offset() != clamped;
        if changed {
            let target = if clamped == 0 {
                ScrollViewport::Bottom
            } else {
                ScrollViewport::Row(history.saturating_sub(clamped))
            };
            emu.scroll(target);
        }
        changed
    }

    pub fn scroll_to_row(self: &Rc<Self>, row: usize) {
        let mut emu = self.emu.borrow_mut();
        let history = emu.history();
        let target = if row >= history {
            ScrollViewport::Bottom
        } else {
            ScrollViewport::Row(row)
        };
        let before = emu.display_offset();
        emu.scroll(target);
        let changed = emu.display_offset() != before;
        drop(emu);
        if changed {
            self.invalidate(false);
        }
    }

    /// Updates viewport row and syncs the frame immediately (used by the
    /// `next_frame()`-coalesced scrollbar drag flush to avoid an extra frame of lag).
    pub fn scroll_to_row_sync(self: &Rc<Self>, row: usize) {
        let changed = {
            let mut emu = self.emu.borrow_mut();
            let history = emu.history();
            let target = if row >= history {
                ScrollViewport::Bottom
            } else {
                ScrollViewport::Row(row)
            };
            let before = emu.display_offset();
            emu.scroll(target);
            emu.display_offset() != before
        };
        if changed {
            self.sync_frame(false);
        }
    }

    /// Search active screen and scrollback via `libghostty-vt 1.1.0`'s native `Search`.
    /// Passing an empty query clears the highlight and releases the search handle.
    pub fn search(self: &Rc<Self>, query: &str, direction: Option<&str>) -> (usize, Option<usize>) {
        let mut search_slot = self.search.borrow_mut();
        let emu = self.emu.borrow();
        let t = emu.terminal();
        if query.is_empty() {
            if let Some(mut s) = search_slot.take() {
                let _ = s.set_needle(t, None);
            }
            drop(emu);
            drop(search_slot);
            self.request_redraw(true);
            return (0, None);
        }
        let s = match search_slot.as_mut() {
            Some(existing) => existing,
            None => match GSearch::new(t) {
                Ok(created) => {
                    *search_slot = Some(created);
                    search_slot.as_mut().unwrap()
                }
                Err(_) => return (0, None),
            },
        };
        let prev_needle = s.needle().ok().flatten().map(str::to_owned);
        let needle_changed = prev_needle.as_deref() != Some(query);
        let _ = s.set_needle(t, Some(query));
        let _ = s.set_select_scroll(Some(GScroll::IfNeeded));
        let _ = s.run(t);
        let total = s.total_matches().unwrap_or(0);
        if total == 0 {
            drop(emu);
            drop(search_slot);
            self.request_redraw(true);
            return (0, None);
        }
        match direction {
            Some("prev") => {
                let _ = s.select_prev(t);
            }
            Some("next") => {
                let _ = s.select_next(t);
            }
            _ if needle_changed || s.selected_index().ok().flatten().is_none() => {
                let _ = s.select_next(t);
            }
            _ => {}
        }
        let cur = s.selected_index().ok().flatten();
        drop(emu);
        drop(search_slot);
        self.request_redraw(true);
        (total, cur)
    }

    pub fn feed_local_banner(self: &Rc<Self>, bytes: &[u8]) {
        self.emu.borrow_mut().feed(bytes);
        self.content_gen.set(self.content_gen.get().wrapping_add(1));
        self.bytes_rx.set(self.bytes_rx.get() + bytes.len() as u64);
        self.invalidate(false);
    }

    pub fn row(&self, y: usize) -> Rc<RowPaint> {
        self.rows
            .borrow()
            .get(y)
            .map(|(d, _)| d.paint.clone())
            .unwrap_or_else(|| Rc::new(RowPaint::default()))
    }

    fn retry_if_waiting(self: &Rc<Self>) {
        let req = self.pending_start.borrow_mut().take();
        let Some((cols, rows, cwd, on_host, address, argv, keep)) = req else {
            return;
        };
        self.start_with_argv(cols, rows, cwd, on_host, address, argv, keep);
    }

    fn display_facts(&self) -> Value {
        let (cell_w, cell_h) = self.cell_px.get();
        let pal = self.theme.borrow().palette.clone();
        let hex = |(r, g, b): (u8, u8, u8)| format!("#{r:02x}{g:02x}{b:02x}");
        json!({
            "bg": hex(pal.background),
            "fg": hex(pal.foreground),
            "cursor": hex(pal.cursor),
            "cell": [cell_w, cell_h],
        })
    }

    /// Whether starting with `address` attaches to a terminal we do not own, or
    /// reuses an address this session already created/attached.
    fn resolve_start_mode(&self, address: Option<String>) -> (Option<String>, bool) {
        let existing = self.address.borrow().clone();
        match address {
            Some(addr) => {
                let ours = self.owned.get() && existing.as_deref() == Some(addr.as_str());
                (Some(addr), ours)
            }
            None => match existing {
                Some(addr) => (Some(addr), self.owned.get()),
                None => (None, true),
            },
        }
    }

    fn set_stats_connecting(&self, address: Option<String>) {
        self.owner.run(|| {
            let mut s = self.stats.get_untracked();
            s.state = "connecting".into();
            s.owned = self.owned.get();
            s.address = address;
            s.error = None;
            self.stats.set(s);
        });
    }

    /// Store the program command to launch on the next [`Self::start`] call.
    pub fn set_launch_argv(&self, argv: Option<Vec<String>>) {
        *self.launch_argv.borrow_mut() = argv;
    }

    /// Store the default local shell command used when no explicit argv is set.
    pub fn set_shell(&self, shell: Option<String>) {
        *self.shell.borrow_mut() = shell;
    }

    /// Store owning project metadata stamped onto `herdr-core` labels on launch.
    pub fn set_project_meta(&self, meta: Option<yard_core::tab_sync::TabProjectMeta>) {
        *self.project_meta.borrow_mut() = meta;
    }

    /// Start or attach this session over the shared `HcHub` connection.
    /// - When `address` is `Some(addr)`, attaches without ownership (never kills on close).
    /// - When `address` is `None`, spawns a `keep: true` shell in `cwd` on optional `on_host`.
    pub fn start(
        self: &Rc<Self>,
        cols: u16,
        rows: u16,
        cwd: Option<String>,
        on_host: Option<String>,
        address: Option<String>,
    ) {
        let launch_argv = self.launch_argv.borrow().clone();
        self.start_with_argv(cols, rows, cwd, on_host, address, launch_argv, true);
    }

    /// Like [`Self::start`], but launches an optional program `argv` with `keep`.
    /// - On POSIX/remote machines, agent commands are wrapped with
    ///   [`yard_core::programs::remote_launch_posix_argv`] so exiting drops into
    ///   an interactive login shell.
    /// - On local Windows, `argv` is passed directly with `no_parent: true`.
    #[allow(clippy::too_many_arguments)]
    pub fn start_with_argv(
        self: &Rc<Self>,
        cols: u16,
        rows: u16,
        cwd: Option<String>,
        on_host: Option<String>,
        address: Option<String>,
        argv: Option<Vec<String>>,
        keep: bool,
    ) {
        if self.starting.get() || self.channel.get().is_some() {
            return;
        }
        self.stopped.set(false);
        self.close_requested.set(false);
        self.ended.set(false);
        self.retry_attempt.set(0);
        self.retry_gen.set(self.retry_gen.get().wrapping_add(1));
        let (cols, rows) = (cols.clamp(20, 400), rows.clamp(4, 200));
        self.resize(cols, rows);

        let (resolved_addr, owned) = self.resolve_start_mode(address);
        self.owned.set(owned);

        let hub = hc_hub();
        hub.ensure_started();
        let Some(client) = hub.client() else {
            *self.pending_start.borrow_mut() =
                Some((cols, rows, cwd, on_host, resolved_addr.clone(), argv, keep));
            self.set_stats_connecting(resolved_addr);
            return;
        };

        match resolved_addr {
            Some(addr) => self.attach_to_address(client, addr),
            None => self.launch_new(client, cols, rows, cwd, on_host, argv, keep),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn launch_new(
        self: &Rc<Self>,
        client: Arc<HcClient>,
        cols: u16,
        rows: u16,
        cwd: Option<String>,
        on_host: Option<String>,
        argv: Option<Vec<String>>,
        keep: bool,
    ) {
        if self.starting.replace(true) {
            return;
        }
        let my_attach = self.attach_gen.get().wrapping_add(1);
        self.attach_gen.set(my_attach);
        self.owned.set(true);
        self.set_stats_connecting(None);
        let display = self.display_facts();
        let session_label = self.session_id.clone();
        let stored_shell = self.shell.borrow().clone();
        let project_meta = self.project_meta.borrow().clone();
        let me = Rc::clone(self);
        self.owner.run(|| {
            spawn(async move {
                let c_work = Arc::clone(&client);
                let res = blocking(move || -> Result<String, String> {
                    let shell = if let Some(host) = on_host.as_deref() {
                        let target = crate::native::ssh_hosts::remembered_ssh_target(host)
                            .unwrap_or_else(|| host.to_owned());
                        if matches!(
                            yard_backend::remote_target_os(&target),
                            Some(yard_backend::RemoteTargetOs::Windows)
                        ) {
                            "pwsh.exe".to_owned()
                        } else {
                            "sh".to_owned()
                        }
                    } else if let Some(shell) =
                        stored_shell.clone().filter(|s| !s.trim().is_empty())
                    {
                        shell
                    } else if cfg!(windows) {
                        "pwsh.exe".to_owned()
                    } else {
                        "sh".to_owned()
                    };
                    let labels = match project_meta {
                        Some(meta) => {
                            let host = on_host.as_deref().unwrap_or("local");
                            let space = c_work.herdr_app_space_id(
                                on_host.as_deref(),
                                &meta.cwd,
                                &meta.name,
                                host,
                            );
                            yard_core::tab_sync::with_herdr_space_label(
                                meta.build_labels("desktop", Some(&session_label), None, true),
                                &space,
                            )
                        }
                        None => json!({
                            yard_core::tab_sync::TAB_LABEL: yard_core::tab_sync::TAB_OPEN,
                            yard_core::tab_sync::SOURCE_LABEL: "desktop",
                            yard_core::tab_sync::SESSION_LABEL: session_label,
                            "title": session_label,
                            yard_core::tab_sync::HERDR_SEEN_LABEL: "0",
                        }),
                    };
                    let local_windows = on_host.is_none() && cfg!(windows);
                    let remote_windows = on_host.as_deref().is_some_and(|host| {
                        let target = crate::native::ssh_hosts::remembered_ssh_target(host)
                            .unwrap_or_else(|| host.to_owned());
                        matches!(
                            yard_backend::remote_target_os(&target),
                            Some(yard_backend::RemoteTargetOs::Windows)
                        )
                    });
                    let (launch_argv, no_parent) = match argv.filter(|cmd| !cmd.is_empty()) {
                        Some(cmd) if local_windows => (cmd, true),
                        Some(cmd) if remote_windows => (
                            yard_core::programs::remote_launch_windows_argv(&cmd),
                            false,
                        ),
                        Some(cmd) => {
                            (yard_core::programs::remote_launch_posix_argv(&cmd), false)
                        }
                        None => (vec![shell], false),
                    };
                    let spec = yard_hc::TerminalRunSpec {
                        argv: launch_argv,
                        line: None,
                        cwd,
                        labels,
                        on: on_host,
                        size: Some((cols, rows)),
                        keep,
                        display: Some(display.clone()),
                        name: None,
                        no_parent,
                    };
                    let run = c_work.terminal_run_spec(&spec)?;
                    run.get("address")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .ok_or_else(|| format!("terminal.run returned no address: {run}"))
                })
                .await;

                let stale = me.attach_gen.get() != my_attach;
                me.starting.set(false);
                match res {
                    Ok(Ok(addr)) => {
                        if stale || me.stopped.get() {
                            if me.owned.get() && (stale || me.close_requested.get()) {
                                let c = Arc::clone(&client);
                                let a = addr.clone();
                                std::thread::spawn(move || {
                                    let _ = c.terminal_kill(&a);
                                });
                            }
                            return;
                        }
                        *me.address.borrow_mut() = Some(addr.clone());
                        let mut s = me.stats.get_untracked();
                        s.address = Some(addr.clone());
                        me.stats.set(s);
                        hc_hub().note_session_address(me.session_id.clone(), addr.clone());
                        if let Some(client) = hc_hub().client() {
                            me.attach_to_address(client, addr);
                        } else {
                            me.retry_attach_now();
                        }
                    }
                    Ok(Err(err)) => {
                        if !stale {
                            me.handle_attach_error(err);
                        }
                    }
                    Err(err) => {
                        if !stale {
                            me.handle_attach_error(err.to_string());
                        }
                    }
                }
            });
        });
    }

    fn attach_to_address(self: &Rc<Self>, client: Arc<HcClient>, addr: String) {
        if self.starting.replace(true) {
            return;
        }
        let my_attach = self.attach_gen.get().wrapping_add(1);
        self.attach_gen.set(my_attach);
        self.retry_gen.set(self.retry_gen.get().wrapping_add(1));
        self.set_stats_connecting(Some(addr.clone()));
        let (cols, rows) = {
            let emu = self.emu.borrow();
            (emu.cols(), emu.rows())
        };
        let display = self.display_facts();
        let me = Rc::clone(self);
        self.owner.run(|| {
            spawn(async move {
                let res = {
                    let c = Arc::clone(&client);
                    let a = addr.clone();
                    blocking(move || c.terminal_attach(&a, cols, rows, 800, display)).await
                };
                let stale = me.attach_gen.get() != my_attach || me.stopped.get();
                me.starting.set(false);
                match res {
                    Ok(Ok(attached)) => {
                        if stale {
                            let c = Arc::clone(&client);
                            let ch = attached.channel;
                            std::thread::spawn(move || {
                                c.close_stream(ch);
                            });
                            return;
                        }
                        me.finish_attach(client, addr, attached);
                    }
                    Ok(Err(err)) => {
                        if !stale {
                            me.handle_attach_error(err);
                        }
                    }
                    Err(err) => {
                        if !stale {
                            me.handle_attach_error(err.to_string());
                        }
                    }
                }
            });
        });
    }

    fn finish_attach(self: &Rc<Self>, client: Arc<HcClient>, addr: String, attached: yard_hc::Attached) {
        if self.stopped.get() {
            let kill = self.close_requested.get() && self.owned.get();
            let c = Arc::clone(&client);
            let a = addr.clone();
            let ch = attached.channel;
            std::thread::spawn(move || {
                c.close_stream(ch);
                if kill {
                    let _ = c.terminal_kill(&a);
                }
            });
            return;
        }
        // Close the previous stream (if any) so its reader thread/remote
        // subscription is released instead of lingering after reattach.
        let old_channel = self.channel.take();
        let old_client = self.client.borrow().clone();
        if let (Some(old_client), Some(old_channel)) = (old_client, old_channel)
            && old_channel != attached.channel
        {
            std::thread::spawn(move || old_client.close_stream(old_channel));
        }
        self.reset_for_attach();
        *self.client.borrow_mut() = Some(Arc::clone(&client));
        self.channel.set(Some(attached.channel));
        *self.address.borrow_mut() = Some(addr.clone());
        self.retry_attempt.set(0);

        if attached.terminal.get("keep").and_then(Value::as_bool) != Some(true) {
            let c = Arc::clone(&client);
            let a = addr.clone();
            hc_hub().spawn_bg(async move {
                let _ = blocking(move || c.terminal_keep(&a, true)).await;
            });
        }

        client.send_credit(attached.channel, 1024 * 1024);
        let stream_rx = attached.stream;
        let (tx, mut rx) = mpsc::unbounded::<Vec<u8>>();
        let (closed_tx, mut closed_rx) = mpsc::unbounded::<String>();

        std::thread::Builder::new()
            .name(format!("yard-rx-{}", self.session_id))
            .spawn(move || {
                let mut reported = false;
                for ev in stream_rx {
                    match ev {
                        StreamEvent::Data(bytes) => {
                            if tx.unbounded_send(bytes).is_err() {
                                reported = true;
                                break;
                            }
                        }
                        StreamEvent::Closed(info) => {
                            let reason = info
                                .get("reason")
                                .and_then(Value::as_str)
                                .unwrap_or("ended");
                            let _ = closed_tx.unbounded_send(format!("closed:{reason}"));
                            reported = true;
                            break;
                        }
                        StreamEvent::Lost => {
                            let _ = closed_tx.unbounded_send("hc connection lost".into());
                            reported = true;
                            break;
                        }
                    }
                }
                if !reported {
                    let _ = closed_tx.unbounded_send("terminal stream ended".into());
                }
            })
            .ok();

        let mut s = self.stats.get_untracked();
        s.state = "live".into();
        s.address = Some(addr.clone());
        s.owned = self.owned.get();
        s.error = None;
        self.stats.set(s);
        hc_hub().note_session_address(self.session_id.clone(), addr.clone());

        let me_rx = Rc::clone(self);
        let me_closed = Rc::clone(self);
        self.owner.run(|| {
            spawn(async move {
                while let Some(chunk) = rx.next().await {
                    let mut total = chunk.len() as u64;
                    {
                        let mut emu = me_rx.emu.borrow_mut();
                        emu.feed(&chunk);
                        while let Ok(more) = rx.try_recv() {
                            total += more.len() as u64;
                            emu.feed(&more);
                        }
                        let events = emu.take_events();
                        let reply_client = me_rx.client.borrow().clone();
                        let reply_ch = me_rx.channel.get();
                        // Return flow-control credit only after the emulator
                        // consumed the bytes, so a fast producer cannot grow
                        // the unbounded channel without bound.
                        if let (Some(c), Some(channel)) = (reply_client.as_ref(), reply_ch) {
                            c.send_credit(channel, total as usize);
                        }
                        for ev in events {
                            match ev {
                                EmuEvent::Reply(reply) => {
                                    if let (Some(c), Some(channel)) =
                                        (reply_client.as_ref(), reply_ch)
                                    {
                                        c.send_automatic_input(channel, &reply);
                                    }
                                }
                                EmuEvent::Title(title) => {
                                    if me_rx.live_title.get_untracked() != title {
                                        me_rx.live_title.set(title);
                                    }
                                }
                                EmuEvent::Pwd(pwd) => {
                                    if me_rx.live_pwd.get_untracked() != pwd {
                                        me_rx.live_pwd.set(pwd);
                                    }
                                }
                                EmuEvent::Progress(progress) => {
                                    if me_rx.live_progress.get_untracked() != progress {
                                        me_rx.live_progress.set(progress);
                                    }
                                }
                                EmuEvent::Notify { title, body } => {
                                    hc_hub().push_notification(
                                        me_rx.session_id.clone(),
                                        title,
                                        body,
                                    );
                                }
                                EmuEvent::Bell => {
                                    me_rx.bell_seq.set(
                                        me_rx.bell_seq.get_untracked().wrapping_add(1),
                                    );
                                }
                                EmuEvent::Clipboard(_) => {}
                            }
                        }
                    }
                    me_rx.content_gen.set(me_rx.content_gen.get().wrapping_add(1));
                    me_rx.bytes_rx.set(me_rx.bytes_rx.get() + total);
                    me_rx.invalidate(false);
                }
            });

            spawn(async move {
                if let Some(reason) = closed_rx.next().await {
                    me_closed.channel.set(None);
                    *me_closed.client.borrow_mut() = None;
                    let final_end = close_reason_is_final(&reason);
                    let mut s = me_closed.stats.get_untracked();
                    s.state = "closed".into();
                    s.error = Some(reason);
                    me_closed.stats.set(s);
                    if !final_end {
                        me_closed.schedule_retry(Duration::from_millis(500));
                    }
                }
            });
        });
    }

    /// Rebuild the emulator before replaying a fresh attach snapshot so a
    /// reattach never duplicates scrollback.
    fn reset_for_attach(self: &Rc<Self>) {
        let (cols, rows) = {
            let emu = self.emu.borrow();
            (emu.cols(), emu.rows())
        };
        let theme = self.theme.borrow().clone();
        let cell = self.cell_px.get();
        let mut emu = Emulator::new(cols.max(1), rows.max(1), SCROLLBACK);
        emu.set_palette(theme.palette.clone());
        emu.set_cell_size(cell.0, cell.1);
        *self.emu.borrow_mut() = emu;
        self.scroll_cache.borrow_mut().clear();
        let mut spare = self.spare.borrow_mut();
        self.slot_cache.borrow_mut().clear_into(&mut spare);
        self.last_scroll.set(None);
        self.prev_cursor_visible.set(false);
        self.pending_full.set(true);
        self.content_gen.set(self.content_gen.get().wrapping_add(1));
        self.invalidate(true);
    }

    fn handle_attach_error(self: &Rc<Self>, err: String) {
        let kind = yard_hc::error_kind(&err);
        let permanent = matches!(
            kind.as_deref(),
            Some("finished" | "not_found" | "machine_unknown")
        );
        if permanent {
            self.ended.set(true);
        }
        let can_retry = !permanent && self.address.borrow().is_some();
        let mut s = self.stats.get_untracked();
        s.error = Some(err);
        s.state = if can_retry { "connecting".into() } else { "error".into() };
        self.stats.set(s);
        if can_retry {
            let attempt = self.retry_attempt.get().saturating_add(1);
            self.retry_attempt.set(attempt);
            let ms = match attempt {
                1 => 800,
                2 => 1500,
                3 => 3000,
                _ => 5000,
            };
            self.schedule_retry(Duration::from_millis(ms));
        }
    }

    fn schedule_retry(self: &Rc<Self>, delay: Duration) {
        if self.stopped.get()
            || self.ended.get()
            || self.close_requested.get()
            || self.starting.get()
            || self.channel.get().is_some()
            || self.address.borrow().is_none()
        {
            return;
        }
        let my_gen = self.retry_gen.get().wrapping_add(1);
        self.retry_gen.set(my_gen);
        let me = Rc::clone(self);
        self.owner.run(|| {
            spawn(async move {
                timer(delay).await;
                if me.retry_gen.get() != my_gen
                    || me.stopped.get()
                    || me.ended.get()
                    || me.close_requested.get()
                    || me.starting.get()
                    || me.channel.get().is_some()
                {
                    return;
                }
                me.retry_attach_now();
            });
        });
    }

    /// Reattach to this session's existing address when the core connection or
    /// remote machine is available again.
    pub fn retry_attach_now(self: &Rc<Self>) {
        if self.stopped.get()
            || self.ended.get()
            || self.close_requested.get()
            || self.starting.get()
            || self.channel.get().is_some()
        {
            return;
        }
        let Some(addr) = self.address.borrow().clone() else {
            return;
        };
        let Some(client) = hc_hub().client() else {
            self.schedule_retry(Duration::from_millis(1000));
            return;
        };
        if let Some((machine, _)) = addr.split_once('/') {
            let machines = hc_hub().state.get_untracked().machines;
            let state = machines
                .iter()
                .find(|m| m.get("name").and_then(Value::as_str) == Some(machine))
                .and_then(|m| m.get("state").and_then(Value::as_str));
            if matches!(state, Some("unreachable" | "needs_login")) {
                self.schedule_retry(Duration::from_secs(5));
                return;
            }
        }
        self.attach_to_address(client, addr);
    }

    pub fn on_hub_connected(self: &Rc<Self>) {
        if self.stopped.get() || self.close_requested.get() {
            return;
        }
        if self.pending_start.borrow().is_some() {
            self.retry_if_waiting();
            return;
        }
        if self.ended.get() || self.starting.get() || self.channel.get().is_some() {
            return;
        }
        if self.address.borrow().is_some() {
            self.retry_attach_now();
        }
    }

    pub fn retry_if_address_live(self: &Rc<Self>, live: &HashSet<String>) {
        if self.stopped.get()
            || self.ended.get()
            || self.close_requested.get()
            || self.starting.get()
            || self.channel.get().is_some()
        {
            return;
        }
        let Some(addr) = self.address.borrow().clone() else {
            return;
        };
        if live.contains(&addr) {
            self.retry_attach_now();
        }
    }

    /// Pure IO teardown with zero reactive signal access (safe inside `Drop`).
    /// `kill_owned` is true only for an explicit `kill_session`; tab close and
    /// app exit only detach the stream and leave the core process running.
    fn teardown(&self, kill_owned: bool) {
        if kill_owned {
            self.close_requested.set(true);
        }
        self.stopped.set(true);
        self.starting.set(false);
        self.attach_gen.set(self.attach_gen.get().wrapping_add(1));
        self.retry_gen.set(self.retry_gen.get().wrapping_add(1));
        self.pending_start.borrow_mut().take();
        let ch = self.channel.take();
        let addr = self.address.borrow_mut().take();
        let owned = self.owned.get();
        let kill = kill_owned && owned && addr.is_some();
        let client = self.client.borrow_mut().take().or_else(|| {
            // If the stream was never attached (still connecting / hub had no
            // client), fall back to the current hub client so an explicit kill
            // still reaches the remote terminal.
            if kill { hc_hub().client() } else { None }
        });
        if let Some(client) = client {
            std::thread::spawn(move || {
                if let Some(ch) = ch {
                    client.close_stream(ch);
                }
                if kill && let Some(addr) = addr {
                    let _ = client.terminal_kill(&addr);
                }
            });
        }
    }

    /// Syncs the terminal frame. Row slots (`Signal<Rc<RowPaint>>` and their
    /// `AnimatedValue` transforms) outlive terminal components because a tab
    /// can be unmounted and remounted while its `LiveTerm` stays in the hub, so
    /// everything this creates or writes must belong to the hub's detached
    /// owner rather than to the component/task driving the frame (wheel glide,
    /// redraw loop, scrollbar drag). Otherwise switching tabs disposes those
    /// signals and the next render/scroll panics with "a signal read or written
    /// after its owner was disposed".
    pub fn sync_frame(&self, force_full: bool) {
        self.owner.run(|| self.sync_frame_inner(force_full));
    }

    fn sync_frame_inner(&self, force_full: bool) {
        let full = force_full || self.pending_full.replace(false);
        let theme = self.theme.borrow().clone();
        let gen_now = self.content_gen.get();
        let line_h = self.line_h.get().max(1.0);
        let (
            frame,
            cached_rows,
            prev_scroll_top,
            cols,
            rows,
            win32_mode,
            alt,
            offset,
            history,
            scroll_shift,
            big_jump,
            has_sel,
            has_hl,
            scroll_top,
        ) = {
            let emu = self.emu.borrow();
            let t = emu.terminal();
            let c = emu.cols();
            let r = emu.rows();
            let alt = emu.alt_screen();
            let offset = emu.display_offset();
            let history = emu.history();
            let scroll_top = t.scrollbar().map(|s| s.offset as usize).unwrap_or(0);
            let has_sel = t.selection().ok().flatten().is_some();
            let hl = match self.search.borrow_mut().as_mut() {
                Some(s) => search_highlights(t, s, c, r),
                None => Vec::new(),
            };
            let has_hl = !hl.is_empty();
            let old_len = self.rows.borrow().len();
            let clean_scroll = !full && !alt && !has_sel && !has_hl;
            let same_meta = if clean_scroll
                && old_len == r as usize
                && let Some((prev_top, prev_hist, prev_c, prev_r, prev_gen)) =
                    self.last_scroll.get()
                && prev_hist == history
                && prev_c == c
                && prev_r == r
                && prev_gen == gen_now
            {
                Some(prev_top)
            } else {
                None
            };
            let fast_delta = same_meta.and_then(|prev_top| {
                let d = scroll_top as isize - prev_top as isize;
                (d != 0 && d.unsigned_abs() < r as usize).then_some(d)
            });
            let big_jump = same_meta.is_some_and(|prev_top| {
                let d = scroll_top as isize - prev_top as isize;
                d.unsigned_abs() >= r as usize
            });

            if clean_scroll {
                let mut spare = self.spare.borrow_mut();
                self.scroll_cache.borrow_mut().sync_key((gen_now, c, r, history));
                self.slot_cache
                    .borrow_mut()
                    .sync_key((gen_now, c, r, history), &mut spare);
            } else {
                let mut spare = self.spare.borrow_mut();
                self.scroll_cache.borrow_mut().clear();
                self.slot_cache.borrow_mut().clear_into(&mut spare);
            }

            let mut cached_hits: Vec<(u16, Drawn)> = Vec::new();
            let f = if let Some(d) = fast_delta {
                let k = d.unsigned_abs() as u16;
                let range = if d < 0 { 0..k } else { (r - k)..r };
                let mut mask = vec![false; r as usize];
                let mut any_miss = false;
                {
                    let cache = self.scroll_cache.borrow();
                    let slot_cache = self.slot_cache.borrow();
                    for y in range {
                        let abs_y = scroll_top + y as usize;
                        if let Some((hit, _)) = slot_cache.map.get(&abs_y) {
                            cached_hits.push((y, hit.clone()));
                        } else if let Some(hit) = cache.get(abs_y) {
                            cached_hits.push((y, hit));
                        } else {
                            mask[y as usize] = true;
                            any_miss = true;
                        }
                    }
                }
                if any_miss {
                    self.renderer.borrow_mut().frame_masked(t, &theme, &hl, &mask)
                } else {
                    self.renderer.borrow_mut().frame_only(t, &theme, &hl, 0..0)
                }
            } else if big_jump {
                let mut mask = vec![false; r as usize];
                let mut any_miss = false;
                {
                    let cache = self.scroll_cache.borrow();
                    let slot_cache = self.slot_cache.borrow();
                    for y in 0..r {
                        let abs_y = scroll_top + y as usize;
                        if let Some((hit, _)) = slot_cache.map.get(&abs_y) {
                            cached_hits.push((y, hit.clone()));
                        } else if let Some(hit) = cache.get(abs_y) {
                            cached_hits.push((y, hit));
                        } else {
                            mask[y as usize] = true;
                            any_miss = true;
                        }
                    }
                }
                if any_miss {
                    self.renderer.borrow_mut().frame_masked(t, &theme, &hl, &mask)
                } else {
                    self.renderer.borrow_mut().frame_only(t, &theme, &hl, 0..0)
                }
            } else {
                self.renderer.borrow_mut().frame(t, &theme, &hl, full)
            };

            self.last_scroll.set(if !alt && !has_sel && !has_hl {
                Some((scroll_top, history, c, r, gen_now))
            } else {
                None
            });
            (
                f,
                cached_hits,
                same_meta,
                c,
                r,
                emu.win32_input_mode(),
                alt,
                offset,
                history,
                fast_delta,
                big_jump,
                has_sel,
                has_hl,
                scroll_top,
            )
        };
        let clean_scroll = !full && !alt && !has_sel && !has_hl;
        let dirty_rows = (frame.changed.len() + cached_rows.len()) as u32;
        batch(|| {
            if (scroll_shift.is_some() || big_jump)
                && let Some(prev_top) = prev_scroll_top
            {
                // Unified zero-DirectWrite scrollback path:
                // 1) Reuse still-visible slots in-place (zero paint, just GPU `y_av`).
                // 2) Reuse parked `SlotCache` canvases by absolute row (zero DirectWrite!).
                // 3) Park evicted rows into `SlotCache` (bounded 256 command lists).
                // 4) Only paint misses using `ScrollRowCache` / `frame_masked`.
                let n = rows as usize;
                let mut old = self.rows.borrow_mut();
                let mut spare = self.spare.borrow_mut();
                let mut slot_cache = self.slot_cache.borrow_mut();
                let mut cache = self.scroll_cache.borrow_mut();
                let mut all_slots = self.slots.get_untracked();
                let mut pool_changed = false;

                let mut old_by_abs: HashMap<usize, (Drawn, RowSlot)> =
                    HashMap::with_capacity(old.len());
                for (y, entry) in old.drain(..).enumerate() {
                    old_by_abs.insert(prev_top + y, entry);
                }

                let mut fresh_map: Vec<Option<Drawn>> = vec![None; n];
                for (y, hit) in cached_rows {
                    if (y as usize) < n {
                        fresh_map[y as usize] = Some(hit);
                    }
                }
                for (y, paint) in frame.changed {
                    if (y as usize) < n {
                        let d_row = Drawn::new(Rc::new(paint));
                        if clean_scroll {
                            cache.insert(scroll_top + y as usize, d_row.clone());
                        }
                        fresh_map[y as usize] = Some(d_row);
                    }
                }

                let mut new_top = self.top.get_untracked() + (scroll_top as i32 - prev_top as i32);
                let reindex = big_jump || new_top.abs() > 16_000;
                if reindex {
                    new_top = 0;
                }

                let blank = Drawn::new(Rc::new(RowPaint {
                    cols,
                    ..RowPaint::default()
                }));
                let mut next_rows: Vec<(Drawn, RowSlot)> = Vec::with_capacity(n);
                let mut pending_paint: Vec<(usize, usize, Drawn)> = Vec::new();
                for y in 0..n {
                    let abs_y = scroll_top + y;
                    if let Some((d_row, s)) = old_by_abs.remove(&abs_y) {
                        if reindex {
                            s.set_at(new_top + y as i32, line_h);
                        }
                        next_rows.push((d_row, s));
                    } else if let Some((d_row, s)) = slot_cache.take(abs_y) {
                        s.set_at(new_top + y as i32, line_h);
                        next_rows.push((d_row, s));
                    } else {
                        let d_row = fresh_map[y].take().unwrap_or_else(|| blank.clone());
                        let placeholder = next_rows.len();
                        pending_paint.push((placeholder, y, d_row));
                        // Push temporary marker slot replaced immediately below after parking.
                        next_rows.push((blank.clone(), RowSlot {
                            id: 0,
                            paint: signal(blank.paint.clone()),
                            at: Rc::new(Cell::new(-10_000)),
                            y_av: animated_value(-10_000.0),
                        }));
                    }
                }

                // Park all evicted rows into `slot_cache` (oldest overflow into `spare`).
                for (evicted_abs, (ev_d, ev_s)) in old_by_abs {
                    slot_cache.park(evicted_abs, ev_d, ev_s, &mut spare);
                }

                // Paint only true cache misses into spare slots (or grow pool once).
                for (idx, y, d_row) in pending_paint {
                    let at = new_top + y as i32;
                    let s = spare.pop().unwrap_or_else(|| {
                        let s = RowSlot::new(d_row.paint.clone(), at, line_h);
                        all_slots.push(s.clone());
                        pool_changed = true;
                        s
                    });
                    s.paint.set(d_row.paint.clone());
                    s.set_at(at, line_h);
                    next_rows[idx] = (d_row, s);
                }

                *old = next_rows;
                if self.top.get_untracked() != new_top {
                    self.top.set(new_top);
                }
                if pool_changed {
                    self.slots.set(all_slots);
                }
            } else if full || dirty_rows > 0 {
                let mut old = self.rows.borrow_mut();
                let mut new_drawn: Vec<Drawn> = Vec::with_capacity(rows as usize);
                if old.len() == rows as usize && !full {
                    new_drawn.extend(old.iter().map(|(d, _)| d.clone()));
                } else {
                    let blank = Rc::new(RowPaint {
                        cols,
                        ..RowPaint::default()
                    });
                    new_drawn.resize_with(rows as usize, || Drawn::new(blank.clone()));
                }
                {
                    let mut cache = self.scroll_cache.borrow_mut();
                    for (y, paint) in frame.changed {
                        if let Some(slot) = new_drawn.get_mut(y as usize) {
                            let d_row = Drawn::new(Rc::new(paint));
                            if clean_scroll {
                                cache.insert(scroll_top + y as usize, d_row.clone());
                            }
                            *slot = d_row;
                        }
                    }
                }

                let old_drawn: Vec<Drawn> = old.iter().map(|(d, _)| d.clone()).collect();
                let placement = place(&old_drawn, &new_drawn);
                let old_slots: Vec<Option<RowSlot>> = old.iter().map(|(_, s)| Some(s.clone())).collect();
                let mut used = vec![false; old_slots.len()];
                let mut pool_changed = false;
                let mut new_top = self.top.get_untracked() + placement.shift as i32;
                if new_top.abs() > 16_000 {
                    new_top = 0;
                }
                let mut next_rows: Vec<(Drawn, RowSlot)> = Vec::with_capacity(new_drawn.len());
                let mut spare = self.spare.borrow_mut();
                let mut all_slots = self.slots.get_untracked();

                for (y, drawn) in new_drawn.into_iter().enumerate() {
                    let target_at = new_top + y as i32;
                    let slot = match placement.from[y] {
                        Some(i) if i < old_slots.len() => {
                            used[i] = true;
                            let s = old_slots[i].clone().unwrap();
                            if !old_drawn[i].same(&drawn) {
                                s.paint.set(drawn.paint.clone());
                            }
                            s.set_at(target_at, line_h);
                            s
                        }
                        _ => {
                            let s = spare.pop().unwrap_or_else(|| {
                                let s = RowSlot::new(drawn.paint.clone(), target_at, line_h);
                                all_slots.push(s.clone());
                                pool_changed = true;
                                s
                            });
                            s.paint.set(drawn.paint.clone());
                            s.set_at(target_at, line_h);
                            s
                        }
                    };
                    next_rows.push((drawn, slot));
                }
                for (i, was_used) in used.into_iter().enumerate() {
                    if !was_used && let Some(s) = &old_slots[i] {
                        s.park();
                        spare.push(s.clone());
                    }
                }
                *old = next_rows;
                if self.top.get_untracked() != new_top {
                    self.top.set(new_top);
                }
                if pool_changed {
                    self.slots.set(all_slots);
                }
            }

            let cur = frame.cursor.clone();
            let prev_cur_vis = self.prev_cursor_visible.replace(cur.visible);
            if self.cursor.get_untracked() != frame.cursor {
                self.cursor.set(frame.cursor);
            }
            if self.cols.get_untracked() != cols {
                self.cols.set(cols);
            }
            let next_scroll = (offset, history, rows as usize);
            if self.scroll_info.get_untracked() != next_scroll {
                self.scroll_info.set(next_scroll);
            }
            // Skip waking the cursor overlay while scrubbing pure scrollback with no cursor on screen.
            if full || cur.visible || prev_cur_vis || has_sel || has_hl {
                self.rev.set(self.rev.get_untracked().wrapping_add(1));
            }
            self.frames.set(self.frames.get() + 1);
            let mut s = self.stats.get_untracked();
            s.cols = cols;
            s.rows = rows;
            s.bytes_rx = self.bytes_rx.get();
            s.frames = self.frames.get();
            s.last_dirty_rows = dirty_rows;
            s.win32_input_mode = win32_mode;
            s.alt_screen = alt;
            s.cursor_x = cur.x;
            s.cursor_y = cur.y;
            self.stats.set(s);
        });
    }
}

impl Drop for LiveTerm {
    fn drop(&mut self) {
        // App exit / hub teardown must never kill terminals: like herdr-app,
        // closing Yard only detaches, and the core keeps them running.
        self.teardown(false);
    }
}

/// Converts `libghostty-vt`'s active viewport search matches into `(row, start_col, end_col, current)`
/// spans consumed by `paint::Renderer`. Non-current matches get `match_bg`; the selected match gets
/// `current_match_bg`. Leaves the terminal's own user text selection untouched.
fn search_highlights(
    t: &yard_vt::ghostty_vt::Terminal,
    s: &mut GSearch,
    cols: u16,
    rows: u16,
) -> Highlights {
    let mut out = Vec::new();
    let _ = s.run(t);
    let selected = s.selected_match(t).ok().flatten();
    let Ok(matches) = s.viewport_matches(t) else {
        return out;
    };
    let max_row = rows as u32;
    let last_col = cols.saturating_sub(1);
    for m in matches {
        let is_cur = selected
            .as_ref()
            .is_some_and(|cur| cur.equals(t, &m).unwrap_or(false));
        let (Some(a), Some(b)) = (
            t.point_from_grid_ref(&m.start(), PointSpace::Viewport).ok().flatten(),
            t.point_from_grid_ref(&m.end(), PointSpace::Viewport).ok().flatten(),
        ) else {
            continue;
        };
        let ((r0, c0), (r1, c1)) = if (a.y, a.x) <= (b.y, b.x) {
            ((a.y, a.x), (b.y, b.x))
        } else {
            ((b.y, b.x), (a.y, a.x))
        };
        for r in r0..=r1 {
            if r >= max_row {
                break;
            }
            let sc = if r == r0 { c0 } else { 0 };
            let ec = if r == r1 { c1 } else { last_col };
            out.push((r as u16, sc, ec, is_cur));
        }
    }
    out
}

thread_local! {
    static HUB: RefCell<Option<Rc<HcHub>>> = const { RefCell::new(None) };
}

#[cfg(test)]
mod search_tests {
    use super::*;

    #[test]
    fn stream_close_reasons_distinguish_final_exits_from_recoverable_loss() {
        assert!(close_reason_is_final("closed:exited"));
        assert!(close_reason_is_final("closed:killed"));
        assert!(close_reason_is_final("closed:finished"));
        assert!(!close_reason_is_final("closed:lost"));
        assert!(!close_reason_is_final("closed:restarted"));
        assert!(!close_reason_is_final("closed:server_stop"));
        assert!(!close_reason_is_final("hc connection lost"));
    }

    #[test]
    fn search_highlights_cover_current_and_other_matches() {
        let mut emu = Emulator::new(80, 24, 200);
        // Push history into scrollback just like a real PowerShell session.
        for i in 0..30 {
            emu.feed(format!("line {i}\r\n").as_bytes());
        }
        emu.feed(b"FIND_TOKEN_AAA\r\nmiddle\r\nFIND_TOKEN_AAA\r\nPS D:\\> ");
        let t = emu.terminal();
        let mut s = GSearch::new(t).unwrap();
        s.set_needle(t, Some("find_token_aaa")).unwrap();
        s.set_select_scroll(Some(GScroll::IfNeeded)).unwrap();
        s.run(t).unwrap();
        let total = s.total_matches().unwrap();
        let ok_sel = s.select_next(t).unwrap();
        let sel = s.selected_match(t).unwrap();
        let vp = s.viewport_matches(t).unwrap();
        let all = s.matches(t).unwrap();
        let hl = search_highlights(t, &mut s, emu.cols(), emu.rows());
        let mut renderer = Renderer::new();
        let theme = Theme::default();
        let f1 = renderer.frame(t, &theme, &Vec::new(), true);
        let f2 = renderer.frame(t, &theme, &hl, true);
        let hl_bgs: Vec<_> = f2
            .changed
            .iter()
            .filter(|(_, p)| !p.bgs.is_empty())
            .map(|(y, p)| (*y, p.bgs.clone()))
            .collect();
        eprintln!(
            "history={} total={total} ok_sel={ok_sel} sel_idx={:?} sel_some={} vp_len={} all_len={} hl={hl:?}",
            emu.history(),
            s.selected_index(),
            sel.is_some(),
            vp.len(),
            all.len()
        );
        eprintln!("f1_changed={} f2_changed={} hl_bgs={hl_bgs:?}", f1.changed.len(), f2.changed.len());
        assert_eq!(total, 2);
        assert!(!hl.is_empty(), "expected non-empty highlights");
        assert!(hl.iter().any(|h| h.3), "expected one current highlight");
        assert!(!hl_bgs.is_empty(), "expected highlight backgrounds in frame");
    }

    #[test]
    fn scroll_fast_path_matches_full_repaint() {
        let mut emu = Emulator::new(80, 12, 200);
        let mut data = String::new();
        for i in 0..40 {
            data.push_str(&format!(
                "\x1b[38;2;{};180;220mRow {i:02}\x1b[0m content\r\n",
                (i * 5) % 255
            ));
        }
        emu.feed(data.as_bytes());
        let theme = Theme::default();
        let mut r = Renderer::new();
        let base = r.frame(emu.terminal(), &theme, &Vec::new(), true);
        let mut cache: Vec<RowPaint> = base.changed.into_iter().map(|(_, p)| p).collect();
        assert_eq!(cache.len(), 12);

        let verify = |label: &str, emu: &mut Emulator, r: &mut Renderer, cache: &mut Vec<RowPaint>, target_off: usize| {
            let old_top = emu.terminal().scrollbar().unwrap().offset as isize;
            let history = emu.history();
            let target = if target_off == 0 {
                ScrollViewport::Bottom
            } else {
                ScrollViewport::Row(history.saturating_sub(target_off))
            };
            emu.scroll(target);
            let new_top = emu.terminal().scrollbar().unwrap().offset as isize;
            let d = new_top - old_top;
            let k = d.unsigned_abs();
            let range = if d < 0 { 0..(k as u16) } else { (12 - k as u16)..12 };
            let f = r.frame_only(emu.terminal(), &theme, &Vec::new(), range);
            assert_eq!(f.changed.len(), k, "{label}: only |delta| rows painted");
            if d < 0 {
                cache.truncate(12 - k);
                let mut next = vec![RowPaint::default(); k];
                for (y, p) in f.changed {
                    next[y as usize] = p;
                }
                next.append(cache);
                *cache = next;
            } else {
                cache.drain(..k);
                cache.resize_with(12, RowPaint::default);
                for (y, p) in f.changed {
                    cache[y as usize] = p;
                }
            }
            let mut ref_r = Renderer::new();
            let exp = ref_r.frame(emu.terminal(), &theme, &Vec::new(), true);
            for (y, exp_paint) in exp.changed {
                assert_eq!(&cache[y as usize], &exp_paint, "{label}: row {y} mismatch");
            }
        };

        verify("up 3", &mut emu, &mut r, &mut cache, 3);
        verify("up 5", &mut emu, &mut r, &mut cache, 8);
        verify("down 4", &mut emu, &mut r, &mut cache, 4);
        verify("bottom", &mut emu, &mut r, &mut cache, 0);
    }
}

pub fn hc_hub() -> Rc<HcHub> {
    HUB.with(|cell| {
        if let Some(h) = cell.borrow().as_ref() {
            return Rc::clone(h);
        }
        let h = HcHub::new();
        *cell.borrow_mut() = Some(Rc::clone(&h));
        h
    })
}
