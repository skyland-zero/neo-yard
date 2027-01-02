//! Live terminal attachment backed by a framed `hc connect` stream.
//!
//! `terminal.attach` multiplexes PTY output over its own channel. A reader
//! thread drains that channel into a bounded pending buffer; the UI takes the
//! buffer and returns `CREDIT` for exactly the bytes it consumed, mirroring
//! herdr-app's flow control. Input, resize and focus frames go back on the same
//! channel so the remote program sees a real terminal.

use std::collections::VecDeque;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use serde_json::Value;
use yard_hc::{Attached, StreamEvent};

use crate::hc_client::MobileHcClient;

/// Keep at most this many unread bytes between the socket reader and the UI.
/// The reader stops draining the stream while the buffer is full; once the UI
/// consumes bytes it sends credit, so the core cannot outrun slow rendering.
pub const MAX_PENDING_BYTES: usize = 2 * 1024 * 1024;

/// Lifecycle of one attached terminal stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalStreamState {
    Open,
    Closed { reason: String },
    Lost,
    Detached,
}

struct Shared {
    pending: VecDeque<u8>,
    state: TerminalStreamState,
}

/// One live view of a remote terminal.
pub struct MobileTerminalSession {
    client: Arc<MobileHcClient>,
    channel: u32,
    terminal: Value,
    shared: Arc<(Mutex<Shared>, Condvar)>,
    /// Last grid size sent to the core; identical resizes are not re-sent
    /// (each one is a `SIGWINCH` that makes remote TUIs redraw).
    last_size: Mutex<(u16, u16)>,
}

impl Drop for MobileTerminalSession {
    fn drop(&mut self) {
        self.detach();
    }
}

impl MobileTerminalSession {
    /// Attach to `terminal` and start draining its stream on a background thread.
    pub fn attach(
        client: Arc<MobileHcClient>,
        terminal: &str,
        cols: u16,
        rows: u16,
        history: u32,
        display: Value,
    ) -> Result<Arc<Self>, String> {
        let cols = cols.max(1);
        let rows = rows.max(1);
        let attached = client.attach(terminal, cols, rows, history, display)?;
        let Attached {
            channel,
            terminal: info,
            stream,
        } = attached;
        let shared = Arc::new((
            Mutex::new(Shared {
                pending: VecDeque::new(),
                state: TerminalStreamState::Open,
            }),
            Condvar::new(),
        ));
        let thread_shared = Arc::clone(&shared);
        let spawned = thread::Builder::new()
            .name(format!("yard-term-{channel}"))
            .spawn(move || reader_loop(stream, thread_shared));
        if let Err(err) = spawned {
            client.inner().close_stream(channel);
            return Err(format!("failed to start terminal reader: {err}"));
        }
        // Grant the initial flow-control window, mirroring the desktop
        // attachment path. Without it a terminal whose first paint is empty
        // never receives live output after another client types or an agent
        // streams.
        if !client.inner().send_credit(channel, 1024 * 1024) {
            client.inner().close_stream(channel);
            return Err("failed to grant initial terminal stream credit".to_owned());
        }
        Ok(Arc::new(Self {
            client,
            channel,
            terminal: info,
            shared,
            last_size: Mutex::new((cols, rows)),
        }))
    }

    /// Metadata returned by `terminal.attach`.
    pub fn terminal_info(&self) -> &Value {
        &self.terminal
    }

    /// Current stream lifecycle.
    pub fn state(&self) -> TerminalStreamState {
        let (lock, _) = &*self.shared;
        lock.lock()
            .unwrap_or_else(|err| err.into_inner())
            .state
            .clone()
    }

    /// Whether the remote side has closed the stream or the connection dropped.
    pub fn is_closed(&self) -> bool {
        !matches!(self.state(), TerminalStreamState::Open)
    }

    /// Number of unread output bytes waiting for the UI.
    pub fn pending_len(&self) -> usize {
        let (lock, _) = &*self.shared;
        lock.lock()
            .unwrap_or_else(|err| err.into_inner())
            .pending
            .len()
    }

    /// One-lock snapshot of unread byte count and stream state for the feed
    /// pump (avoids locking the shared state twice per frame).
    pub fn poll_snapshot(&self) -> (usize, TerminalStreamState) {
        let (lock, _) = &*self.shared;
        let guard = lock.lock().unwrap_or_else(|err| err.into_inner());
        (guard.pending.len(), guard.state.clone())
    }

    fn mark_lost(&self) {
        let (lock, cv) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
        if matches!(guard.state, TerminalStreamState::Open) {
            guard.state = TerminalStreamState::Lost;
        }
        cv.notify_all();
    }

    /// Take up to `max_bytes` of pending output without returning credit yet.
    ///
    /// The caller must feed these bytes to the terminal emulator and then call
    /// [`Self::credit`] with the amount actually consumed, so the remote core
    /// can never outrun slow rendering.
    pub fn take_pending(&self, max_bytes: usize) -> Vec<u8> {
        if max_bytes == 0 {
            return Vec::new();
        }
        let (lock, cv) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
        let take = guard.pending.len().min(max_bytes);
        let bytes = guard.pending.drain(..take).collect::<Vec<_>>();
        if !bytes.is_empty() {
            cv.notify_all();
        }
        bytes
    }

    /// Return `CREDIT` for output bytes the emulator has consumed.
    pub fn credit(&self, bytes: usize) {
        if bytes == 0 || self.state() != TerminalStreamState::Open {
            return;
        }
        if !self.client.inner().send_credit(self.channel, bytes) {
            self.mark_lost();
        }
    }

    /// Send raw user input bytes to the remote PTY.
    pub fn write(&self, bytes: &[u8]) {
        if bytes.is_empty() || self.state() != TerminalStreamState::Open {
            return;
        }
        if !self.client.inner().send_data(self.channel, bytes) {
            self.mark_lost();
        }
    }

    /// Send bytes the terminal emulator generated itself (query replies).
    pub fn write_automatic(&self, bytes: &[u8]) {
        if bytes.is_empty() || self.state() != TerminalStreamState::Open {
            return;
        }
        if !self.client.inner().send_automatic_input(self.channel, bytes) {
            self.mark_lost();
        }
    }

    /// Tell the core the viewer's grid size changed.
    pub fn resize(&self, cols: u16, rows: u16) {
        if self.state() != TerminalStreamState::Open {
            return;
        }
        let size = (cols.max(1), rows.max(1));
        {
            let mut last = self.last_size.lock().unwrap_or_else(|err| err.into_inner());
            if *last == size {
                return;
            }
            *last = size;
        }
        if !self
            .client
            .inner()
            .send_resize(self.channel, size.0, size.1)
        {
            self.mark_lost();
        }
    }

    /// Tell the core whether this viewer currently has focus.
    pub fn focus(&self, focused: bool) {
        if self.state() != TerminalStreamState::Open {
            return;
        }
        if !self.client.inner().send_focus(self.channel, focused) {
            self.mark_lost();
        }
    }

    /// Push theme/cell facts for terminal queries (CSI 14t, OSC color queries).
    pub fn facts(&self, display: &Value) {
        if self.state() != TerminalStreamState::Open {
            return;
        }
        if !self.client.inner().send_facts(self.channel, display) {
            self.mark_lost();
        }
    }

    /// Detach from the terminal stream and release its channel.
    pub fn detach(&self) {
        {
            let (lock, cv) = &*self.shared;
            let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
            if guard.state != TerminalStreamState::Open {
                return;
            }
            guard.state = TerminalStreamState::Detached;
            cv.notify_all();
        }
        self.client.inner().close_stream(self.channel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hc_client::MobileHcClient;
    use crate::ssh::ChannelIo;
    use serde_json::json;
    use std::time::{Duration, Instant};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    #[test]
    fn attach_streams_data_and_forwards_input_resize_and_credit() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .expect("build test runtime");
        let (client_stream, server_stream) = tokio::io::duplex(64 * 1024);
        let (reader, writer, io) = ChannelIo::from_stream(client_stream, runtime.handle());
        let frames = Arc::new(Mutex::new(Vec::<(u32, u8, Vec<u8>)>::new()));
        let server_frames = Arc::clone(&frames);
        let server_task = runtime.spawn(async move {
            let (read_half, mut write_half) = tokio::io::split(server_stream);
            let mut buffered = BufReader::new(read_half);
            let mut hello_line = String::new();
            buffered.read_line(&mut hello_line).await.unwrap();
            write_half
                .write_all(
                    b"{\"jsonrpc\":\"2.0\",\"id\":0,\"result\":{\"server\":\"hc-test\",\"features\":[\"automatic_input\"]}}\n",
                )
                .await
                .unwrap();
            write_half.flush().await.unwrap();
            loop {
                let mut header = [0u8; yard_hc::FRAME_HEADER_LEN];
                if buffered.read_exact(&mut header).await.is_err() {
                    break;
                }
                let channel = u32::from_le_bytes(header[0..4].try_into().unwrap());
                let kind = header[4];
                let len = u32::from_le_bytes(header[5..9].try_into().unwrap()) as usize;
                let mut payload = vec![0u8; len];
                buffered.read_exact(&mut payload).await.unwrap();
                if channel != 0 {
                    server_frames
                        .lock()
                        .unwrap()
                        .push((channel, kind, payload));
                    continue;
                }
                let request: Value = serde_json::from_slice(&payload).unwrap();
                if request["method"] == "terminal.attach" {
                    let reply = json!({
                        "jsonrpc": "2.0",
                        "id": request["id"],
                        "result": {
                            "channel": 5,
                            "terminal": { "address": "t1" },
                            "automatic_input": true,
                        }
                    });
                    let frame = yard_hc::encode_frame(
                        0,
                        yard_hc::FRAME_DATA,
                        reply.to_string().as_bytes(),
                    );
                    write_half.write_all(&frame).await.unwrap();
                    write_half.flush().await.unwrap();
                    for chunk in [b"hello ".as_slice(), b"world".as_slice()] {
                        let data = yard_hc::encode_frame(5, yard_hc::FRAME_DATA, chunk);
                        write_half.write_all(&data).await.unwrap();
                    }
                    write_half.flush().await.unwrap();
                }
            }
        });

        let client = Arc::new(MobileHcClient::from_io(reader, writer).expect("from_io"));
        let session = MobileTerminalSession::attach(
            Arc::clone(&client),
            "t1",
            80,
            24,
            100,
            json!({ "fg": "#ffffff" }),
        )
        .expect("attach");
        assert_eq!(session.terminal_info()["address"], "t1");
        let deadline = Instant::now() + Duration::from_secs(2);
        while session.pending_len() < 11 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(session.take_pending(5), b"hello");
        session.credit(5);
        assert_eq!(session.take_pending(usize::MAX), b" world");
        session.credit(6);
        assert_eq!(session.state(), TerminalStreamState::Open);
        session.write(b"ls\r");
        session.resize(100, 30);
        session.focus(true);
        session.facts(&json!({ "cell": [8, 16] }));
        session.write_automatic(b"\x1b[1;1R");
        let deadline = Instant::now() + Duration::from_secs(2);
        while frames.lock().unwrap().len() < 6 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let recorded = frames.lock().unwrap().clone();
        assert!(recorded.iter().any(|(ch, kind, data)| {
            *ch == 5 && *kind == yard_hc::FRAME_DATA && data.as_slice() == b"ls\r"
        }));
        // Initial window (1 MiB) plus credits for the bytes actually consumed
        // (5 + 6).
        let credit_total: u32 = recorded
            .iter()
            .filter(|(ch, kind, _)| *ch == 5 && *kind == yard_hc::FRAME_CREDIT)
            .map(|(_, _, data)| u32::from_le_bytes(data[..4].try_into().unwrap()))
            .sum();
        assert_eq!(credit_total, 1024 * 1024 + 11);
        assert!(recorded.iter().any(|(ch, kind, data)| {
            *ch == 5
                && *kind == yard_hc::FRAME_RESIZE
                && data.as_slice() == [100u8, 0, 30, 0]
        }));
        assert!(recorded.iter().any(|(ch, kind, data)| {
            *ch == 5 && *kind == yard_hc::FRAME_FOCUS && data.as_slice() == [1]
        }));
        assert!(recorded.iter().any(|(ch, kind, _)| {
            *ch == 5 && *kind == yard_hc::FRAME_FACTS
        }));
        assert!(recorded.iter().any(|(ch, kind, data)| {
            *ch == 5
                && *kind == yard_hc::FRAME_AUTOMATIC_INPUT
                && data.as_slice() == b"\x1b[1;1R"
        }));
        session.detach();
        assert_eq!(session.state(), TerminalStreamState::Detached);
        assert!(session.take_pending(usize::MAX).is_empty());
        client.close();
        io.close();
        runtime.block_on(async {
            let _ = tokio::time::timeout(Duration::from_secs(2), server_task).await;
        });
    }
}

fn reader_loop(stream: Receiver<StreamEvent>, shared: Arc<(Mutex<Shared>, Condvar)>) {
    let (lock, cv) = &*shared;
    loop {
        {
            let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
            while matches!(guard.state, TerminalStreamState::Open)
                && guard.pending.len() >= MAX_PENDING_BYTES
            {
                guard = cv.wait(guard).unwrap_or_else(|err| err.into_inner());
            }
            if !matches!(guard.state, TerminalStreamState::Open) {
                break;
            }
        }
        match stream.recv() {
            Ok(StreamEvent::Data(bytes)) => {
                if bytes.is_empty() {
                    continue;
                }
                let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
                if !matches!(guard.state, TerminalStreamState::Open) {
                    break;
                }
                guard.pending.extend(bytes);
                cv.notify_all();
            }
            Ok(StreamEvent::Closed(info)) => {
                let reason = info
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|reason| !reason.is_empty())
                    .unwrap_or("ended")
                    .to_owned();
                let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
                if matches!(guard.state, TerminalStreamState::Open) {
                    guard.state = TerminalStreamState::Closed { reason };
                }
                cv.notify_all();
                break;
            }
            Ok(StreamEvent::Lost) => {
                let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
                if matches!(guard.state, TerminalStreamState::Open) {
                    guard.state = TerminalStreamState::Lost;
                }
                cv.notify_all();
                break;
            }
            Err(_) => {
                let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
                if matches!(guard.state, TerminalStreamState::Open) {
                    guard.state = TerminalStreamState::Lost;
                }
                cv.notify_all();
                break;
            }
        }
    }
}
