//! Persistent transcript watch over a dedicated SSH exec channel running
//! `yard-agent --watch`.
//!
//! The reader thread drains line-delimited `TranscriptWatchEvent` frames into a
//! queue; the mobile state loop drains the queue and merges deltas. Control
//! frames (`UpdateCursor`, `Unwatch`, `Ping`) are written back on the same
//! channel.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use yard_core::{
    TranscriptCursor, TranscriptWatchEvent, TranscriptWatchRequest,
};

use crate::ssh::{ChannelIo, ChannelReader, ChannelWriter, SshConnection};

/// POSIX command that probes `yard-agent` and starts watch mode.
pub const DEFAULT_REMOTE_AGENT_WATCH_COMMAND: &str = r#"sh -c 'p=$(command -v yard-agent 2>/dev/null || true); if [ -z "$p" ] && [ -x "$HOME/.local/share/neo-yard/yard-agent" ]; then p="$HOME/.local/share/neo-yard/yard-agent"; fi; exec "$p" --watch'"#;

fn windows_watch_command() -> String {
    let script = "$p=if($env:LOCALAPPDATA){Join-Path $env:LOCALAPPDATA 'neo-yard\\yard-agent.exe'}else{''};if((-not $p)-or(-not(Test-Path -LiteralPath $p))){$p=Join-Path $env:USERPROFILE '.local\\share\\neo-yard\\yard-agent.exe'};if(-not(Test-Path -LiteralPath $p)){[Console]::Error.WriteLine('yard-agent not found');exit 127};& $p --watch";
    yard_backend::ps_encoded_remote_command(script)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptWatchState {
    Open,
    Closed { reason: String },
    Lost,
    Detached,
}

struct Shared {
    events: VecDeque<TranscriptWatchEvent>,
    state: TranscriptWatchState,
    version: u64,
}

pub struct MobileTranscriptWatch {
    writer: Mutex<Option<ChannelWriter>>,
    channel: ChannelIo,
    shared: Arc<(Mutex<Shared>, Condvar)>,
}

impl MobileTranscriptWatch {
    pub fn attach_ssh(
        ssh: &SshConnection,
        path: &str,
        cursor: Option<&TranscriptCursor>,
        max_items: Option<usize>,
        windows: bool,
    ) -> Result<Arc<Self>, String> {
        let command = if windows {
            windows_watch_command()
        } else {
            DEFAULT_REMOTE_AGENT_WATCH_COMMAND.to_owned()
        };
        let (reader, writer, channel) = ssh.open_exec_io(&command)?;
        let shared = Arc::new((
            Mutex::new(Shared {
                events: VecDeque::new(),
                state: TranscriptWatchState::Open,
                version: 1,
            }),
            Condvar::new(),
        ));
        let writer_slot = Mutex::new(Some(writer));
        let initial = TranscriptWatchRequest::Watch {
            path: path.to_owned(),
            cursor: cursor.cloned(),
            max_items,
        };
        if !send_request(&writer_slot, &initial) {
            channel.close();
            return Err("failed to send transcript watch request".to_owned());
        }
        let thread_shared = Arc::clone(&shared);
        let spawned = thread::Builder::new()
            .name("yard-transcript-watch".into())
            .spawn(move || reader_loop(reader, thread_shared));
        if let Err(err) = spawned {
            channel.close();
            return Err(format!("failed to start transcript watch reader: {err}"));
        }
        Ok(Arc::new(Self {
            writer: writer_slot,
            channel,
            shared,
        }))
    }

    pub fn state(&self) -> TranscriptWatchState {
        let (lock, _) = &*self.shared;
        lock.lock()
            .unwrap_or_else(|err| err.into_inner())
            .state
            .clone()
    }

    pub fn is_closed(&self) -> bool {
        !matches!(self.state(), TranscriptWatchState::Open)
    }

    pub fn version(&self) -> u64 {
        let (lock, _) = &*self.shared;
        lock.lock()
            .unwrap_or_else(|err| err.into_inner())
            .version
    }

    pub fn drain_events(&self) -> Vec<TranscriptWatchEvent> {
        let (lock, _) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
        guard.events.drain(..).collect()
    }

    pub fn update_cursor(&self, cursor: TranscriptCursor) -> bool {
        if self.is_closed() {
            return false;
        }
        let ok = send_request(&self.writer, &TranscriptWatchRequest::UpdateCursor { cursor });
        if !ok {
            self.mark_lost();
        }
        ok
    }

    pub fn ping(&self) -> bool {
        if self.is_closed() {
            return false;
        }
        let ok = send_request(&self.writer, &TranscriptWatchRequest::Ping);
        if !ok {
            self.mark_lost();
        }
        ok
    }

    pub fn close(&self) {
        {
            let (lock, cv) = &*self.shared;
            let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
            if guard.state != TranscriptWatchState::Open {
                return;
            }
            guard.state = TranscriptWatchState::Detached;
            guard.version = guard.version.wrapping_add(1);
            cv.notify_all();
        }
        let _ = send_request(&self.writer, &TranscriptWatchRequest::Unwatch);
        if let Ok(mut guard) = self.writer.lock() {
            *guard = None;
        }
        self.channel.close();
    }

    fn mark_lost(&self) {
        let (lock, cv) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
        if guard.state == TranscriptWatchState::Open {
            guard.state = TranscriptWatchState::Lost;
            guard.version = guard.version.wrapping_add(1);
            cv.notify_all();
        }
    }
}

impl Drop for MobileTranscriptWatch {
    fn drop(&mut self) {
        self.channel.close();
    }
}

fn send_request(writer: &Mutex<Option<ChannelWriter>>, req: &TranscriptWatchRequest) -> bool {
    let Ok(mut guard) = writer.lock() else {
        return false;
    };
    let Some(writer) = guard.as_mut() else {
        return false;
    };
    let Ok(mut line) = serde_json::to_string(req) else {
        return false;
    };
    line.push('\n');
    writer.write_all(line.as_bytes()).is_ok() && writer.flush().is_ok()
}

fn reader_loop(reader: ChannelReader, shared: Arc<(Mutex<Shared>, Condvar)>) {
    let mut buffered = BufReader::new(reader);
    let mut line = String::new();
    loop {
        line.clear();
        match buffered.read_line(&mut line) {
            Ok(0) => {
                let (lock, cv) = &*shared;
                let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
                if guard.state == TranscriptWatchState::Open {
                    guard.state = TranscriptWatchState::Lost;
                    guard.version = guard.version.wrapping_add(1);
                    cv.notify_all();
                }
                break;
            }
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(event) = serde_json::from_str::<TranscriptWatchEvent>(trimmed) else {
                    continue;
                };
                let (lock, cv) = &*shared;
                let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
                if guard.state != TranscriptWatchState::Open {
                    break;
                }
                guard.events.push_back(event);
                guard.version = guard.version.wrapping_add(1);
                cv.notify_all();
            }
            Err(err) => {
                let (lock, cv) = &*shared;
                let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
                if guard.state == TranscriptWatchState::Open {
                    guard.state = TranscriptWatchState::Closed {
                        reason: err.to_string(),
                    };
                    guard.version = guard.version.wrapping_add(1);
                    cv.notify_all();
                }
                break;
            }
        }
    }
}
