//! Live `events.subscribe` stream for a mobile host.
//!
//! The reader thread applies newline-delimited `herdr-core` event frames into
//! an [`EventLines`] snapshot and returns `CREDIT` for every consumed byte so
//! the stream keeps flowing without an unbounded client-side queue. The UI
//! reads the authoritative live terminal list whenever `version()` changes.

use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::Value;
use yard_hc::{EventLines, StreamEvent};

use crate::hc_client::MobileHcClient;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventStreamState {
    Open,
    Closed { reason: String },
    Lost,
    Detached,
}

struct Shared {
    lines: EventLines,
    state: EventStreamState,
    version: u64,
}

/// One live `events.subscribe` subscription for a host.
pub struct MobileEventSession {
    client: Arc<MobileHcClient>,
    channel: u32,
    shared: Arc<Mutex<Shared>>,
}

impl Drop for MobileEventSession {
    fn drop(&mut self) {
        self.detach();
    }
}

impl MobileEventSession {
    pub fn attach(client: Arc<MobileHcClient>) -> Result<Arc<Self>, String> {
        let (channel, snapshot, stream) = client.events()?;
        let shared = Arc::new(Mutex::new(Shared {
            lines: EventLines::from_snapshot(&snapshot),
            state: EventStreamState::Open,
            version: 1,
        }));
        let thread_shared = Arc::clone(&shared);
        let thread_client = Arc::clone(&client);
        let spawned = thread::Builder::new()
            .name(format!("yard-events-{channel}"))
            .spawn(move || reader_loop(thread_client, channel, stream, thread_shared));
        if let Err(err) = spawned {
            client.inner().close_stream(channel);
            return Err(format!("failed to start events reader: {err}"));
        }
        Ok(Arc::new(Self {
            client,
            channel,
            shared,
        }))
    }

    pub fn state(&self) -> EventStreamState {
        self.shared
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .state
            .clone()
    }

    pub fn is_closed(&self) -> bool {
        !matches!(self.state(), EventStreamState::Open)
    }

    /// Monotonic revision bumped whenever the live terminal list changes.
    pub fn version(&self) -> u64 {
        self.shared
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .version
    }

    pub fn seq(&self) -> u64 {
        self.shared
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .lines
            .seq()
    }

    /// Current live terminal records (authoritative snapshot after every
    /// change; replacing the local list avoids replay/dedup mistakes).
    pub fn live_terminals(&self) -> Vec<Value> {
        self.shared
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .lines
            .live_terminals()
    }

    pub fn detach(&self) {
        {
            let mut guard = self
                .shared
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            if guard.state != EventStreamState::Open {
                return;
            }
            guard.state = EventStreamState::Detached;
            guard.version = guard.version.wrapping_add(1);
        }
        self.client.inner().close_stream(self.channel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh::ChannelIo;
    use serde_json::json;
    use std::time::{Duration, Instant};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    #[test]
    fn event_stream_applies_snapshot_and_events_with_credit() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .expect("build test runtime");
        let (client_stream, server_stream) = tokio::io::duplex(64 * 1024);
        let (reader, writer, io) = ChannelIo::from_stream(client_stream, runtime.handle());
        let credits = Arc::new(Mutex::new(Vec::<u32>::new()));
        let server_credits = Arc::clone(&credits);
        let server_task = runtime.spawn(async move {
            let (read_half, mut write_half) = tokio::io::split(server_stream);
            let mut buffered = BufReader::new(read_half);
            let mut hello_line = String::new();
            buffered.read_line(&mut hello_line).await.unwrap();
            write_half
                .write_all(
                    b"{\"jsonrpc\":\"2.0\",\"id\":0,\"result\":{\"server\":\"hc-test\"}}\n",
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
                    if kind == yard_hc::FRAME_CREDIT && payload.len() >= 4 {
                        server_credits
                            .lock()
                            .unwrap()
                            .push(u32::from_le_bytes(payload[..4].try_into().unwrap()));
                    }
                    continue;
                }
                let request: Value = serde_json::from_slice(&payload).unwrap();
                if request["method"] == "events.subscribe" {
                    let reply = json!({
                        "jsonrpc": "2.0",
                        "id": request["id"],
                        "result": {
                            "channel": 5,
                            "seq": 1,
                            "terminals": [{
                                "address": "t1",
                                "state": "live",
                                "status": { "state": "working" },
                                "labels": {}
                            }]
                        }
                    });
                    let frame = yard_hc::encode_frame(
                        0,
                        yard_hc::FRAME_DATA,
                        reply.to_string().as_bytes(),
                    );
                    write_half.write_all(&frame).await.unwrap();
                    let line = serde_json::to_vec(&json!({
                        "method": "event",
                        "params": {
                            "seq": 2,
                            "type": "status",
                            "terminal": "t1",
                            "data": {
                                "status": { "state": "blocked" },
                                "status_ms": 1234
                            }
                        }
                    }))
                    .unwrap();
                    let mut payload = line;
                    payload.push(b'\n');
                    let frame = yard_hc::encode_frame(5, yard_hc::FRAME_DATA, &payload);
                    write_half.write_all(&frame).await.unwrap();
                    write_half.flush().await.unwrap();
                }
            }
        });

        let client = Arc::new(MobileHcClient::from_io(reader, writer).expect("from_io"));
        let session = MobileEventSession::attach(Arc::clone(&client)).expect("events attach");
        assert_eq!(session.live_terminals()[0]["address"], "t1");
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let terminals = session.live_terminals();
            if terminals
                .first()
                .and_then(|t| t.pointer("/status/state"))
                .and_then(Value::as_str)
                == Some("blocked")
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            session.live_terminals()[0]
                .pointer("/status/state")
                .and_then(Value::as_str),
            Some("blocked")
        );
        assert_eq!(session.state(), EventStreamState::Open);
        let deadline = Instant::now() + Duration::from_secs(2);
        while credits.lock().unwrap().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(credits.lock().unwrap().iter().any(|n| *n > 0));
        session.detach();
        assert_eq!(session.state(), EventStreamState::Detached);
        client.close();
        io.close();
        runtime.block_on(async {
            let _ = tokio::time::timeout(Duration::from_secs(2), server_task).await;
        });
    }
}

fn reader_loop(
    client: Arc<MobileHcClient>,
    channel: u32,
    stream: Receiver<StreamEvent>,
    shared: Arc<Mutex<Shared>>,
) {
    loop {
        match stream.recv() {
            Ok(StreamEvent::Data(bytes)) => {
                let len = bytes.len();
                let changed = {
                    let mut guard = shared.lock().unwrap_or_else(|err| err.into_inner());
                    if guard.state != EventStreamState::Open {
                        break;
                    }
                    let pushed = guard.lines.push(&bytes);
                    if pushed.terminals {
                        guard.version = guard.version.wrapping_add(1);
                    }
                    pushed.terminals
                };
                let _ = changed;
                if len > 0 && !client.inner().send_credit(channel, len) {
                    let mut guard = shared.lock().unwrap_or_else(|err| err.into_inner());
                    if guard.state == EventStreamState::Open {
                        guard.state = EventStreamState::Lost;
                        guard.version = guard.version.wrapping_add(1);
                    }
                    break;
                }
            }
            Ok(StreamEvent::Closed(info)) => {
                let reason = info
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|reason| !reason.is_empty())
                    .unwrap_or("ended")
                    .to_owned();
                let mut guard = shared.lock().unwrap_or_else(|err| err.into_inner());
                if guard.state == EventStreamState::Open {
                    guard.state = EventStreamState::Closed { reason };
                    guard.version = guard.version.wrapping_add(1);
                }
                break;
            }
            Ok(StreamEvent::Lost) | Err(_) => {
                let mut guard = shared.lock().unwrap_or_else(|err| err.into_inner());
                if guard.state == EventStreamState::Open {
                    guard.state = EventStreamState::Lost;
                    guard.version = guard.version.wrapping_add(1);
                }
                break;
            }
        }
    }
}
