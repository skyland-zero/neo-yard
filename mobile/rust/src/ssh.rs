//! Direct `russh` SSH transport, synchronous channel bridge and connection pool.
//!
//! A shared background Tokio runtime drives russh and the per-channel pump
//! tasks, so callers such as `HcClient::from_io` / `StdioAgentBackend::from_io`
//! can keep using ordinary blocking `Read + Send` / `Write + Send` handles.

use crate::hosts::{HostConfig, DEFAULT_SSH_PORT, DEFAULT_SSH_USER};
use crate::keys::DeviceKeyManager;
use crate::tofu::{TofuStatus, TofuStore};
use russh::client::{DisconnectReason, Handler};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::io::{self, Read, Write};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex as StdMutex, mpsc as std_mpsc};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::runtime::{Handle as TokioHandle, Runtime};
use tokio::sync::mpsc as tokio_mpsc;
use tokio::sync::{Semaphore, oneshot, watch};
use tokio::task::JoinHandle;
use std::task::{Context, Poll};

/// Default remote command used to attach `yard-hc`.
pub const DEFAULT_HC_COMMAND: &str = "hc connect";

/// POSIX command that also finds `hc` in common non-login PATH locations
/// (Homebrew, Cargo, `~/.local/bin`); used with a plain-command fallback for
/// Windows hosts or unusual shells.
pub const DEFAULT_HC_COMMAND_POSIX: &str = r#"sh -c 'PATH="$HOME/.local/bin:$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"; if command -v hc >/dev/null 2>&1; then exec hc connect; fi; if [ -x "$HOME/.local/bin/hc" ]; then exec "$HOME/.local/bin/hc" connect; fi; printf "%s\n" "hc not found" >&2; exit 127'"#;

/// Default remote command that resolves and launches `yard-agent` on POSIX hosts.
///
/// Prepends common user tool directories (Homebrew, Cargo, `~/.local/bin`)
/// because SSH exec channels do not run a login shell and therefore miss them.
pub const DEFAULT_REMOTE_AGENT_COMMAND: &str = r#"sh -c 'PATH="$HOME/.local/bin:$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"; p=$(command -v yard-agent 2>/dev/null || true); if [ -z "$p" ] && [ -x "$HOME/.local/share/neo-yard/yard-agent" ]; then p="$HOME/.local/share/neo-yard/yard-agent"; fi; if [ -z "$p" ]; then printf "%s\n" "yard-agent not found" >&2; exit 127; fi; exec "$p"'"#;

/// Read-only POSIX probe for `hc` and `yard-agent` paths/versions.
///
/// It only runs `command -v`, `[ -x ... ]`, `--version` and `printf`; nothing
/// is written or modified on the remote host.
pub const REMOTE_PROBE_COMMAND: &str = r#"sh -c 'PATH="$HOME/.local/bin:$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"; p=$(command -v hc 2>/dev/null || true); printf "HC_PATH=%s\n" "$p"; if [ -n "$p" ]; then v=$("$p" --version 2>/dev/null </dev/null | head -n 1); printf "HC_VERSION=%s\n" "$v"; fi; p=$(command -v yard-agent 2>/dev/null || true); if [ -z "$p" ] && [ -x "$HOME/.local/share/neo-yard/yard-agent" ]; then p="$HOME/.local/share/neo-yard/yard-agent"; fi; printf "AGENT_PATH=%s\n" "$p"'"#;

/// PowerShell script body of the Windows probe (see [`remote_probe_command_win`]).
const REMOTE_PROBE_SCRIPT_WIN: &str = "$ProgressPreference='SilentlyContinue'; 'IS_WINDOWS=1'; $h=Get-Command hc -ErrorAction SilentlyContinue; if($h){ 'HC_PATH='+$h.Source; $v=(& $h.Source --version 2>$null | Select-Object -First 1); 'HC_VERSION='+$v } else { 'HC_PATH=' }; $a=Get-Command yard-agent -ErrorAction SilentlyContinue; $p1=if($env:LOCALAPPDATA){Join-Path $env:LOCALAPPDATA 'neo-yard\\yard-agent.exe'}else{''}; $p2=Join-Path $env:USERPROFILE '.local\\share\\neo-yard\\yard-agent.exe'; if($a){ 'AGENT_PATH='+$a.Source } elseif($p1 -and (Test-Path -LiteralPath $p1)){ 'AGENT_PATH='+$p1 } elseif(Test-Path -LiteralPath $p2){ 'AGENT_PATH='+$p2 } else { 'AGENT_PATH=' }";

/// Read-only Windows PowerShell fallback probe for `hc` and `yard-agent`.
///
/// Uses `-EncodedCommand` so it behaves identically whether the OpenSSH
/// `DefaultShell` is `cmd.exe`, `powershell.exe` or `pwsh.exe` (an outer
/// PowerShell would otherwise expand `$h`/`$p` inside a double-quoted string).
pub fn remote_probe_command_win() -> String {
    yard_backend::ps_encoded_remote_command(REMOTE_PROBE_SCRIPT_WIN)
}

/// Base delay for [`backoff_delay`].
pub const BACKOFF_BASE_MS: u64 = 500;
/// Maximum delay for [`backoff_delay`].
pub const BACKOFF_MAX_MS: u64 = 30_000;
/// Handshake timeout for [`SshConnection::connect`].
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Timeout for SSH publickey authentication after the transport handshake.
pub const AUTH_TIMEOUT: Duration = Duration::from_secs(15);
/// Timeout for opening/exec'ing a remote SSH channel.
pub const CHANNEL_OPEN_TIMEOUT: Duration = Duration::from_secs(10);

static NEXT_CONNECTION_ID: AtomicU64 = AtomicU64::new(1);

/// Upper bound for one captured remote command's stdout (noisy rc files or
/// runaway CLIs must not OOM the mobile process).
const MAX_EXEC_CAPTURE_BYTES: u64 = 8 * 1024 * 1024;

/// Run a blocking transport handshake/RPC with a watchdog that closes `io` if
/// it does not finish within `timeout`, unblocking reads/writes immediately.
pub fn run_with_channel_timeout<T>(
    io: &ChannelIo,
    timeout: Duration,
    label: &str,
    work: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let timed_out = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&timed_out);
    let io_watch = io.clone();
    let (cancel_tx, cancel_rx) = std_mpsc::channel::<()>();
    let watcher = std::thread::Builder::new()
        .name("yard-transport-timeout".into())
        .spawn(move || {
            if cancel_rx.recv_timeout(timeout).is_err() {
                flag.store(true, Ordering::SeqCst);
                io_watch.close();
            }
        })
        .ok();
    let result = work();
    let _ = cancel_tx.send(());
    if let Some(watcher) = watcher {
        let _ = watcher.join();
    }
    if timed_out.load(Ordering::SeqCst) {
        Err(format!("{label} timed out after {}s", timeout.as_secs()))
    } else {
        result
    }
}

/// Whether an error message indicates an SSH / `hc` channel or stream is gone
/// (as opposed to a slow RPC, remote command or protocol problem).
///
/// This includes both whole-SSH loss and single-channel failures; use
/// [`is_ssh_transport_lost_error`] when deciding whether the cached SSH
/// connection itself must be discarded.
pub fn is_connection_lost_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    // A missing remote binary is a host configuration problem, not a broken
    // SSH transport: reconnecting would loop forever without fixing it.
    if lower.contains("yard-agent not found") || lower.contains("hc not found") {
        return false;
    }
    // Wrapped attach failures (`yard-agent unavailable ...`) are retried by
    // `backend_for` with a cooldown and must not be mistaken for an SSH loss.
    // Raw `yard-agent` pipe/channel failures are channel-level losses: the
    // cached backend must be pruned and reattached while SSH stays alive.
    if lower.contains("yard-agent unavailable") {
        return SSH_TRANSPORT_PATTERNS
            .iter()
            .any(|pattern| lower.contains(pattern));
    }
    if SSH_TRANSPORT_PATTERNS
        .iter()
        .any(|pattern| lower.contains(pattern))
    {
        return true;
    }
    [
        "no active ssh connection",
        "ssh connection is closed",
        "hc connection lost",
        "hc connection closed",
        "hc writer closed",
        "channel is closed",
        "channel closed",
        "channel writer closed",
        "yard-agent connection closed",
        "yard-agent closed stdout",
        "yard-agent read failed",
        "yard-agent write failed",
        "yard-agent pipe closed",
        "broken pipe",
        "connection reset",
        "connection aborted",
        "connection is closed",
        "connection closed",
        "connection lost",
        "not connected",
        "unexpected eof",
        "closed stdout during hello",
    ]
    .iter()
    .any(|pattern| lower.contains(pattern))
}

/// Whether an error proves the underlying SSH session itself is gone.
///
/// Channel-level failures (a dead `hc` / `yard-agent` exec channel, a closed
/// event/terminal stream, or a half-open socket that has not failed keepalive
/// yet) intentionally do not match here: those can be recovered by rebuilding
/// only the affected channel on the same SSH connection.
pub fn is_ssh_transport_lost_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    SSH_TRANSPORT_PATTERNS
        .iter()
        .any(|pattern| lower.contains(pattern))
}

/// Lower-case substrings that prove the SSH session itself is gone, including
/// the literal `Display` strings of `russh::Error` (`Disconnected`,
/// `Channel send error`, ...) and errors wrapped by `yard-agent unavailable`.
const SSH_TRANSPORT_PATTERNS: &[&str] = &[
    "no active ssh connection",
    "ssh connection is closed",
    "ssh connection closed",
    "ssh transport",
    "ssh handshake with",
    ": disconnected",
    "channel send error",
    "connection closed by the remote side",
    "keepalive timeout",
];

/// Whether an error is a channel/stream failure while the SSH session itself
/// may still be usable.
pub fn is_channel_lost_error(message: &str) -> bool {
    is_connection_lost_error(message) && !is_ssh_transport_lost_error(message)
}

/// Whether an error is a deadline timeout (a slow/hung operation rather than
/// proof that the underlying connection is dead).
pub fn is_timeout_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("timed out") || lower.contains("timeout")
}

/// Exponential reconnect delay: `base * 2^attempt`, capped at [`BACKOFF_MAX_MS`].
pub fn backoff_delay(attempt: u32) -> Duration {
    let exponent = attempt.min(20);
    let factor = 1u64 << exponent;
    let millis = BACKOFF_BASE_MS
        .saturating_mul(factor)
        .min(BACKOFF_MAX_MS);
    Duration::from_millis(millis)
}

/// Jittered exponential reconnect delay (±20%) so several offline hosts do
/// not retry in lockstep.
pub fn backoff_delay_jittered(attempt: u32, seed: u64) -> Duration {
    let base = backoff_delay(attempt).as_millis() as u64;
    let mut x = seed.wrapping_add(u64::from(attempt).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    let pct = 80 + (x % 41) as u64; // 80..=120
    let millis = (base.saturating_mul(pct) / 100).min(BACKOFF_MAX_MS);
    Duration::from_millis(millis.max(1))
}

/// Resolve the stable pool key for a host configuration.
pub fn connection_key(host_cfg: &HostConfig) -> String {
    let id = host_cfg.id.trim();
    if !id.is_empty() {
        return id.to_owned();
    }
    let host = host_cfg.host.trim();
    let host_part = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let user = if host_cfg.user.trim().is_empty() {
        DEFAULT_SSH_USER
    } else {
        host_cfg.user.trim()
    };
    let port = if host_cfg.port == 0 {
        DEFAULT_SSH_PORT
    } else {
        host_cfg.port
    };
    format!("{user}@{host_part}:{port}")
}

// ---------------------------------------------------------------------------
// Synchronous channel bridge
// ---------------------------------------------------------------------------

enum ReadEvent {
    Data(Vec<u8>),
    Eof,
}

enum WriteCmd {
    Data(Vec<u8>),
    Close,
}

/// Bound queued outbound bytes so a stalled network cannot grow memory without
/// limit; writers block until the pump catches up or the channel closes.
const MAX_QUEUED_WRITE_BYTES: usize = 4 * 1024 * 1024;

/// Maximum bytes buffered between the async SSH reader and a blocking
/// [`ChannelReader`]; the pump stops reading (so SSH window flow control
/// applies back-pressure to the remote) once this budget is exhausted.
const MAX_QUEUED_READ_BYTES: usize = 4 * 1024 * 1024;

/// How long `close()` lets the writer pump flush queued frames (for example
/// `Unwatch` / `FRAME_CLOSE`) and send SSH EOF before aborting it.
const CLOSE_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);

struct WriteQueue {
    bytes: usize,
}

struct ChannelShared {
    closed: AtomicBool,
    reader_done: AtomicBool,
    runtime: TokioHandle,
    read_budget: Arc<Semaphore>,
    read_tx: StdMutex<std_mpsc::Sender<ReadEvent>>,
    write_tx: tokio_mpsc::UnboundedSender<WriteCmd>,
    write_queue: StdMutex<WriteQueue>,
    write_ready: Condvar,
    tasks: StdMutex<Vec<JoinHandle<()>>>,
    reader_task: StdMutex<Option<JoinHandle<()>>>,
    /// Bounded stderr snippet captured from SSH extended-data frames.
    stderr: Arc<StdMutex<Vec<u8>>>,
    /// Remote exit status reported before channel close, if any.
    exit_status: Arc<StdMutex<Option<u32>>>,
}

/// Maximum stderr bytes retained for diagnostics (never unbounded).
const MAX_EXEC_STDERR_BYTES: usize = 64 * 1024;

/// Async stream adapter fed by an SSH exec channel's message pump.
struct ExecStream {
    read_rx: tokio_mpsc::Receiver<Vec<u8>>,
    read_buf: Vec<u8>,
    read_pos: usize,
    write_tx: Option<tokio_mpsc::UnboundedSender<Vec<u8>>>,
}

impl AsyncRead for ExecStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        loop {
            if self.read_pos < self.read_buf.len() {
                let n = (self.read_buf.len() - self.read_pos).min(buf.remaining());
                if n == 0 {
                    return Poll::Ready(Ok(()));
                }
                buf.put_slice(&self.read_buf[self.read_pos..self.read_pos + n]);
                self.read_pos += n;
                if self.read_pos >= self.read_buf.len() {
                    self.read_buf.clear();
                    self.read_pos = 0;
                }
                return Poll::Ready(Ok(()));
            }
            match self.read_rx.poll_recv(cx) {
                Poll::Ready(Some(data)) => {
                    self.read_buf = data;
                    self.read_pos = 0;
                }
                Poll::Ready(None) => return Poll::Ready(Ok(())),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

impl AsyncWrite for ExecStream {
    fn poll_write(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let Some(tx) = self.write_tx.as_ref() else {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "channel closed",
            )));
        };
        match tx.send(buf.to_vec()) {
            Ok(()) => Poll::Ready(Ok(buf.len())),
            Err(_) => Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "channel closed",
            ))),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        // Dropping the sender ends the writer task, which sends SSH EOF.
        self.write_tx.take();
        Poll::Ready(Ok(()))
    }
}

impl ChannelShared {
    fn notify_write_ready(&self) {
        let state = self
            .write_queue
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        self.write_ready.notify_all();
        drop(state);
    }

    fn close(&self) {
        let was_closed = self.closed.swap(true, Ordering::SeqCst);
        if was_closed {
            return;
        }
        if let Ok(sender) = self.read_tx.lock() {
            let _ = sender.send(ReadEvent::Eof);
        }
        let _ = self.write_tx.send(WriteCmd::Close);
        self.notify_write_ready();
        self.read_budget.close();
        if let Ok(mut reader) = self.reader_task.lock() {
            if let Some(task) = reader.take() {
                task.abort();
            }
        }
        // Give the writer pump a short bounded window to flush frames that
        // were queued right before `close()` and to send SSH EOF, then abort
        // it so a stalled network can never leak the task.
        let tasks: Vec<JoinHandle<()>> = self
            .tasks
            .lock()
            .map(|mut tasks| tasks.drain(..).collect())
            .unwrap_or_default();
        if !tasks.is_empty() {
            self.runtime.spawn(async move {
                for mut task in tasks {
                    if tokio::time::timeout(CLOSE_DRAIN_TIMEOUT, &mut task)
                        .await
                        .is_err()
                    {
                        task.abort();
                    }
                }
            });
        }
    }

    /// Writer pump failed: the channel is dead. Unblock readers/writers and
    /// stop the reader task; the writer task returns on its own right after.
    fn fail_from_writer(&self) {
        let was_closed = self.closed.swap(true, Ordering::SeqCst);
        if !was_closed {
            if let Ok(sender) = self.read_tx.lock() {
                let _ = sender.send(ReadEvent::Eof);
            }
        }
        self.notify_write_ready();
        if let Ok(mut reader) = self.reader_task.lock() {
            if let Some(task) = reader.take() {
                task.abort();
            }
        }
    }
}

impl Drop for ChannelShared {
    fn drop(&mut self) {
        self.close();
    }
}

/// Blocking readable half of a bridged async channel (`Read + Send`).
pub struct ChannelReader {
    shared: Arc<ChannelShared>,
    rx: std_mpsc::Receiver<ReadEvent>,
    pending: Vec<u8>,
    pending_pos: usize,
    eof: bool,
}

impl Read for ChannelReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.shared.closed.load(Ordering::SeqCst) || self.eof {
            return Ok(0);
        }

        if self.pending_pos >= self.pending.len() {
            self.pending.clear();
            self.pending_pos = 0;
            loop {
                if self.shared.closed.load(Ordering::SeqCst) {
                    return Ok(0);
                }
                match self.rx.recv() {
                    Ok(ReadEvent::Data(chunk)) => {
                        self.shared.read_budget.add_permits(chunk.len());
                        if self.shared.closed.load(Ordering::SeqCst) {
                            return Ok(0);
                        }
                        self.pending = chunk;
                        break;
                    }
                    Ok(ReadEvent::Eof) | Err(_) => {
                        self.eof = true;
                        return Ok(0);
                    }
                }
            }
        }

        if self.pending_pos >= self.pending.len() {
            return Ok(0);
        }
        let remaining = self.pending.len() - self.pending_pos;
        let n = remaining.min(buf.len());
        buf[..n].copy_from_slice(&self.pending[self.pending_pos..self.pending_pos + n]);
        self.pending_pos += n;
        if self.pending_pos >= self.pending.len() {
            self.pending.clear();
            self.pending_pos = 0;
        }
        Ok(n)
    }
}

/// Blocking writable half of a bridged async channel (`Write + Send`).
pub struct ChannelWriter {
    shared: Arc<ChannelShared>,
}

impl Drop for ChannelWriter {
    /// Dropping the writer half-closes the channel: queued frames are flushed
    /// and SSH EOF reaches the remote stdin while the read side stays open.
    fn drop(&mut self) {
        let _ = self.shared.write_tx.send(WriteCmd::Close);
    }
}

impl Write for ChannelWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.shared.closed.load(Ordering::SeqCst)
            || self.shared.reader_done.load(Ordering::SeqCst)
        {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "channel closed"));
        }
        if buf.is_empty() {
            return Ok(0);
        }
        {
            let mut queue = self
                .shared
                .write_queue
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            while queue.bytes >= MAX_QUEUED_WRITE_BYTES
                && !self.shared.closed.load(Ordering::SeqCst)
                && !self.shared.reader_done.load(Ordering::SeqCst)
            {
                queue = self
                    .shared
                    .write_ready
                    .wait(queue)
                    .unwrap_or_else(|err| err.into_inner());
            }
            if self.shared.closed.load(Ordering::SeqCst)
                || self.shared.reader_done.load(Ordering::SeqCst)
            {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "channel closed"));
            }
            queue.bytes = queue.bytes.saturating_add(buf.len());
        }
        if self
            .shared
            .write_tx
            .send(WriteCmd::Data(buf.to_vec()))
            .is_err()
        {
            let mut queue = self
                .shared
                .write_queue
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            queue.bytes = queue.bytes.saturating_sub(buf.len());
            drop(queue);
            self.shared.notify_write_ready();
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "channel writer closed"));
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.shared.closed.load(Ordering::SeqCst)
            || self.shared.reader_done.load(Ordering::SeqCst)
        {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "channel closed"));
        }
        // Every queued chunk is flushed by the writer task; nothing else to wait on.
        Ok(())
    }
}

/// Control handle for a bridged channel. Calling [`ChannelIo::close`] immediately
/// wakes any thread blocked in [`ChannelReader::read`] and aborts pump tasks.
#[derive(Clone)]
pub struct ChannelIo {
    shared: Arc<ChannelShared>,
}

impl ChannelIo {
    /// Bridge an async stream into a blocking `(reader, writer, handle)` triple.
    pub fn from_stream<S>(stream: S, runtime: &TokioHandle) -> (ChannelReader, ChannelWriter, Self)
    where
        S: AsyncRead + AsyncWrite + Send + 'static,
    {
        Self::from_stream_meta(
            stream,
            runtime,
            Arc::new(StdMutex::new(Vec::new())),
            Arc::new(StdMutex::new(None)),
        )
    }

    fn from_stream_meta<S>(
        stream: S,
        runtime: &TokioHandle,
        stderr: Arc<StdMutex<Vec<u8>>>,
        exit_status: Arc<StdMutex<Option<u32>>>,
    ) -> (ChannelReader, ChannelWriter, Self)
    where
        S: AsyncRead + AsyncWrite + Send + 'static,
    {
        let (mut read_half, mut write_half) = tokio::io::split(Box::pin(stream));
        let (read_tx, read_rx) = std_mpsc::channel::<ReadEvent>();
        let (write_tx, mut write_rx) = tokio_mpsc::unbounded_channel::<WriteCmd>();

        let shared = Arc::new(ChannelShared {
            closed: AtomicBool::new(false),
            reader_done: AtomicBool::new(false),
            runtime: runtime.clone(),
            read_budget: Arc::new(Semaphore::new(MAX_QUEUED_READ_BYTES)),
            read_tx: StdMutex::new(read_tx.clone()),
            write_tx: write_tx.clone(),
            write_queue: StdMutex::new(WriteQueue { bytes: 0 }),
            write_ready: Condvar::new(),
            tasks: StdMutex::new(Vec::new()),
            reader_task: StdMutex::new(None),
            stderr,
            exit_status,
        });

        let reader_weak = Arc::downgrade(&shared);
        let reader_budget = Arc::clone(&shared.read_budget);
        let reader_task = runtime.spawn(async move {
            let mut buf = vec![0u8; 32 * 1024];
            loop {
                match read_half.read(&mut buf).await {
                    Ok(0) => {
                        if let Some(shared) = reader_weak.upgrade() {
                            shared.reader_done.store(true, Ordering::SeqCst);
                            shared.notify_write_ready();
                        }
                        let _ = read_tx.send(ReadEvent::Eof);
                        break;
                    }
                    Ok(n) => {
                        match reader_budget.acquire_many(n as u32).await {
                            Ok(permit) => permit.forget(),
                            Err(_) => break,
                        }
                        if read_tx.send(ReadEvent::Data(buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                    Err(_) => {
                        if let Some(shared) = reader_weak.upgrade() {
                            shared.reader_done.store(true, Ordering::SeqCst);
                            shared.notify_write_ready();
                        }
                        let _ = read_tx.send(ReadEvent::Eof);
                        break;
                    }
                }
            }
        });

        let writer_weak = Arc::downgrade(&shared);
        let writer_task = runtime.spawn(async move {
            let mut failed = false;
            while let Some(cmd) = write_rx.recv().await {
                match cmd {
                    WriteCmd::Data(bytes) => {
                        let result = async {
                            write_half.write_all(&bytes).await?;
                            write_half.flush().await
                        }
                        .await;
                        if let Some(shared) = writer_weak.upgrade() {
                            let mut queue = shared
                                .write_queue
                                .lock()
                                .unwrap_or_else(|err| err.into_inner());
                            queue.bytes = queue.bytes.saturating_sub(bytes.len());
                            drop(queue);
                            shared.notify_write_ready();
                        }
                        if result.is_err() {
                            failed = true;
                            break;
                        }
                    }
                    WriteCmd::Close => break,
                }
            }
            let _ = write_half.shutdown().await;
            if failed {
                if let Some(shared) = writer_weak.upgrade() {
                    shared.fail_from_writer();
                }
            }
        });
        if let Ok(mut reader) = shared.reader_task.lock() {
            *reader = Some(reader_task);
        }
        if let Ok(mut tasks) = shared.tasks.lock() {
            tasks.push(writer_task);
        }

        let reader = ChannelReader {
            shared: Arc::clone(&shared),
            rx: read_rx,
            pending: Vec::new(),
            pending_pos: 0,
            eof: false,
        };
        let writer = ChannelWriter {
            shared: Arc::clone(&shared),
        };
        let handle = Self { shared };
        (reader, writer, handle)
    }

    /// Bridge an SSH exec [`russh::Channel`] while also capturing stderr
    /// (extended data) and the remote exit status instead of dropping them.
    pub fn from_exec_channel(
        channel: russh::Channel<russh::client::Msg>,
        runtime: &TokioHandle,
    ) -> (ChannelReader, ChannelWriter, Self) {
        let (mut read_half, write_half) = channel.split();
        let (data_tx, data_rx) = tokio_mpsc::channel::<Vec<u8>>(32);
        let (write_tx, mut write_rx) = tokio_mpsc::unbounded_channel::<Vec<u8>>();
        let stderr = Arc::new(StdMutex::new(Vec::new()));
        let exit_status = Arc::new(StdMutex::new(None));

        let reader_stderr = Arc::clone(&stderr);
        let reader_exit = Arc::clone(&exit_status);
        runtime.spawn(async move {
            let mut eof_deadline: Option<tokio::time::Instant> = None;
            loop {
                let msg = match eof_deadline {
                    Some(deadline) => match tokio::time::timeout_at(deadline, read_half.wait()).await
                    {
                        Ok(msg) => msg,
                        Err(_) => break,
                    },
                    None => read_half.wait().await,
                };
                match msg {
                    Some(russh::ChannelMsg::Data { data }) => {
                        if data_tx.send(data.to_vec()).await.is_err() {
                            break;
                        }
                    }
                    Some(russh::ChannelMsg::ExtendedData { data, .. }) => {
                        let mut guard = reader_stderr
                            .lock()
                            .unwrap_or_else(|err| err.into_inner());
                        let remaining = MAX_EXEC_STDERR_BYTES.saturating_sub(guard.len());
                        if remaining > 0 {
                            let n = data.len().min(remaining);
                            guard.extend_from_slice(&data[..n]);
                        }
                    }
                    Some(russh::ChannelMsg::ExitStatus { exit_status }) => {
                        *reader_exit.lock().unwrap_or_else(|err| err.into_inner()) =
                            Some(exit_status);
                        if eof_deadline.is_some() {
                            break;
                        }
                    }
                    Some(russh::ChannelMsg::Eof) => {
                        let has_status = reader_exit
                            .lock()
                            .map(|guard| guard.is_some())
                            .unwrap_or(false);
                        if has_status {
                            break;
                        }
                        // Usually exit-status precedes EOF, but tolerate a
                        // server that sends it right after EOF (short grace).
                        eof_deadline =
                            Some(tokio::time::Instant::now() + Duration::from_millis(200));
                    }
                    Some(russh::ChannelMsg::Close) | None => break,
                    Some(_) => {}
                }
            }
            drop(data_tx);
        });

        let writer_task = runtime.spawn(async move {
            let mut writer = write_half.make_writer();
            while let Some(chunk) = write_rx.recv().await {
                if writer.write_all(&chunk).await.is_err() {
                    break;
                }
                let _ = writer.flush().await;
            }
            let _ = writer.shutdown().await;
        });

        let stream = ExecStream {
            read_rx: data_rx,
            read_buf: Vec::new(),
            read_pos: 0,
            write_tx: Some(write_tx),
        };
        let (reader, writer, io) =
            Self::from_stream_meta(stream, runtime, stderr, exit_status);
        if let Ok(mut tasks) = io.shared.tasks.lock() {
            tasks.push(writer_task);
        }
        (reader, writer, io)
    }

    /// Remote exit status reported by SSH, if it arrived before close.
    pub fn exit_status(&self) -> Option<u32> {
        self.shared
            .exit_status
            .lock()
            .map(|guard| *guard)
            .unwrap_or(None)
    }

    /// Captured stderr snippet (bounded) from SSH extended-data frames.
    pub fn stderr_text(&self) -> String {
        self.shared
            .stderr
            .lock()
            .map(|guard| String::from_utf8_lossy(&guard).into_owned())
            .unwrap_or_default()
    }

    /// Close the channel, unblocking all blocking reads/writes immediately.
    pub fn close(&self) {
        self.shared.close();
    }

    /// Whether the channel was closed, the writer failed, or the remote side
    /// reached EOF.
    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::SeqCst)
            || self.shared.reader_done.load(Ordering::SeqCst)
    }
}

// ---------------------------------------------------------------------------
// TOFU-aware russh handler
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct TofuHandlerError(String);

impl fmt::Display for TofuHandlerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TofuHandlerError {}

impl From<russh::Error> for TofuHandlerError {
    fn from(err: russh::Error) -> Self {
        Self(err.to_string())
    }
}

struct TofuClientHandler {
    host: String,
    port: u16,
    tofu: TofuStore,
    status: Arc<StdMutex<Option<TofuStatus>>>,
    /// Flipped to `false` the moment russh reports the session ended, so
    /// liveness checks are lock-free and never report a dead session as up.
    alive: Arc<AtomicBool>,
}

impl Handler for TofuClientHandler {
    type Error = TofuHandlerError;

    async fn disconnected(
        &mut self,
        reason: DisconnectReason<Self::Error>,
    ) -> Result<(), Self::Error> {
        self.alive.store(false, Ordering::SeqCst);
        match reason {
            DisconnectReason::ReceivedDisconnect(_) => Ok(()),
            DisconnectReason::Error(err) => Err(err),
        }
    }

    async fn check_server_key(
        &mut self,
        server_public_key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let public_key = server_public_key.public_key();
        let fingerprint = public_key.fingerprint(HashAlg::Sha256).to_string();
        // TOFU verification reads/writes `known_hosts.json`; keep blocking file
        // I/O off the two shared SSH runtime worker threads.
        let tofu = self.tofu.clone();
        let host = self.host.clone();
        let port = self.port;
        let verdict =
            tokio::task::spawn_blocking(move || tofu.verify_or_trust(&host, port, &fingerprint))
                .await
                .map_err(|err| TofuHandlerError(format!("TOFU verification task failed: {err}")))?;
        match verdict {
            Ok(TofuStatus::Mismatch { expected, actual }) => Err(TofuHandlerError(format!(
                "SSH host key mismatch for {}:{}: expected {expected}, got {actual}; connection rejected (reset TOFU trust explicitly to accept a new key)",
                self.host, self.port
            ))),
            Ok(status) => {
                let accepted = status.is_accepted();
                if let Ok(mut guard) = self.status.lock() {
                    *guard = Some(status);
                }
                Ok(accepted)
            }
            Err(err) => Err(TofuHandlerError(format!(
                "TOFU verification failed for {}:{}: {err}",
                self.host, self.port
            ))),
        }
    }
}

// ---------------------------------------------------------------------------
// Remote tool probing
// ---------------------------------------------------------------------------

/// Path and version of one remote tool.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteToolInfo {
    pub path: Option<String>,
    pub version: Option<String>,
}

/// Result of probing remote `hc` and `yard-agent`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteToolProbe {
    pub hc: RemoteToolInfo,
    pub yard_agent: RemoteToolInfo,
    #[serde(default)]
    pub is_windows: bool,
}

/// Parse key=value lines emitted by [`REMOTE_PROBE_COMMAND`] or
/// [`REMOTE_PROBE_COMMAND_WIN`].
pub fn parse_probe_output(output: &str) -> RemoteToolProbe {
    let mut probe = RemoteToolProbe::default();
    for line in output.lines() {
        let line = line.trim();
        if line == "IS_WINDOWS=1" {
            probe.is_windows = true;
        } else if let Some(value) = line.strip_prefix("HC_PATH=") {
            let value = value.trim();
            if !value.is_empty() {
                probe.hc.path = Some(value.to_owned());
            }
        } else if let Some(value) = line.strip_prefix("HC_VERSION=") {
            let value = value.trim();
            if !value.is_empty() {
                probe.hc.version = Some(value.to_owned());
            }
        } else if let Some(value) = line.strip_prefix("AGENT_PATH=") {
            let value = value.trim();
            if !value.is_empty() {
                probe.yard_agent.path = Some(value.to_owned());
            }
        } else if let Some(value) = line.strip_prefix("AGENT_VERSION=") {
            let value = value.trim();
            if !value.is_empty() {
                probe.yard_agent.version = Some(value.to_owned());
            }
        }
    }
    probe
}

fn shell_quote_single(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', "'\\''"))
}

// ---------------------------------------------------------------------------
// SSH connection
// ---------------------------------------------------------------------------

fn build_runtime() -> Result<Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("yard-mobile-ssh")
        .enable_all()
        .build()
        .map_err(|err| format!("failed to build SSH Tokio runtime: {err}"))
}

/// Poll `fut` but resolve to `None` as soon as `cancel` observes a change.
async fn race_cancel<T>(
    fut: impl std::future::Future<Output = T>,
    mut cancel: watch::Receiver<u64>,
) -> Option<T> {
    use std::future::Future;
    use std::task::Poll;
    let mut fut = Box::pin(fut);
    let mut changed = Box::pin(async move {
        if cancel.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    });
    std::future::poll_fn(move |cx| {
        if let Poll::Ready(value) = fut.as_mut().poll(cx) {
            return Poll::Ready(Some(value));
        }
        if let Poll::Ready(()) = changed.as_mut().poll(cx) {
            return Poll::Ready(None);
        }
        Poll::Pending
    })
    .await
}

/// Resolve `host:port` and race TCP connects, staggering subsequent attempts
/// by 250ms (RFC 8305 style Happy Eyeballs). Returns the first stream that
/// connects and aborts the remaining attempts.
async fn connect_tcp_happy_eyeballs(
    host: &str,
    port: u16,
) -> Result<tokio::net::TcpStream, String> {
    use std::collections::VecDeque;
    use tokio::net::TcpStream;
    use tokio::task::JoinSet;

    let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|err| format!("SSH DNS resolution for {host} failed: {err}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("SSH DNS resolution for {host} returned no addresses"));
    }
    let mut pending: VecDeque<std::net::SocketAddr> = addrs.into_iter().collect();
    let mut set: JoinSet<Result<TcpStream, String>> = JoinSet::new();
    let mut last_err = format!("SSH TCP connect to {host}:{port} failed");
    if let Some(addr) = pending.pop_front() {
        set.spawn(async move {
            TcpStream::connect(addr)
                .await
                .map_err(|err| format!("SSH TCP connect to {addr} failed: {err}"))
        });
    }
    loop {
        if set.is_empty() {
            let Some(addr) = pending.pop_front() else {
                return Err(last_err);
            };
            set.spawn(async move {
                TcpStream::connect(addr)
                    .await
                    .map_err(|err| format!("SSH TCP connect to {addr} failed: {err}"))
            });
            continue;
        }
        let joined = if pending.is_empty() {
            set.join_next().await
        } else {
            tokio::select! {
                joined = set.join_next() => joined,
                _ = tokio::time::sleep(Duration::from_millis(250)) => {
                    if let Some(addr) = pending.pop_front() {
                        set.spawn(async move {
                            TcpStream::connect(addr)
                                .await
                                .map_err(|err| format!("SSH TCP connect to {addr} failed: {err}"))
                        });
                    }
                    continue;
                }
            }
        };
        match joined {
            Some(Ok(Ok(stream))) => {
                set.abort_all();
                return Ok(stream);
            }
            Some(Ok(Err(err))) => last_err = err,
            Some(Err(err)) => last_err = format!("SSH connect task failed: {err}"),
            None => {}
        }
    }
}

/// One authenticated SSH connection with TOFU-checked host key.
pub struct SshConnection {
    runtime: Arc<Runtime>,
    /// `Handle` methods used here (`channel_open_session`, `send_ping`,
    /// `disconnect`) all take `&self`, so no mutex serializes them.
    handle: Arc<russh::client::Handle<TofuClientHandler>>,
    alive: Arc<AtomicBool>,
    instance_id: u64,
    host_id: String,
    endpoint: String,
    fingerprint: String,
    host_key_status: TofuStatus,
    connected: AtomicBool,
    channels: StdMutex<Vec<ChannelIo>>,
}

impl SshConnection {
    /// Create a connection with its own background runtime.
    pub fn connect(
        host_cfg: &HostConfig,
        key_mgr: &DeviceKeyManager,
        tofu: &TofuStore,
    ) -> Result<Arc<Self>, String> {
        let runtime = Arc::new(build_runtime()?);
        Self::connect_with_runtime(runtime, host_cfg, key_mgr, tofu, None)
    }

    fn connect_with_runtime(
        runtime: Arc<Runtime>,
        host_cfg: &HostConfig,
        key_mgr: &DeviceKeyManager,
        tofu: &TofuStore,
        cancel: Option<watch::Receiver<u64>>,
    ) -> Result<Arc<Self>, String> {
        let host = host_cfg.host.trim().to_owned();
        if host.is_empty() {
            return Err("SSH host must not be empty".to_owned());
        }
        if host_cfg.port == 0 {
            return Err("SSH port must be between 1 and 65535".to_owned());
        }
        let port = host_cfg.port;
        let user = if host_cfg.user.trim().is_empty() {
            DEFAULT_SSH_USER.to_owned()
        } else {
            host_cfg.user.trim().to_owned()
        };
        let host_id = connection_key(host_cfg);
        let endpoint = if host.contains(':') {
            format!("{user}@[{host}]:{port}")
        } else {
            format!("{user}@{host}:{port}")
        };

        let status_slot = Arc::new(StdMutex::new(None));
        let alive = Arc::new(AtomicBool::new(true));
        let handler = TofuClientHandler {
            host: host.clone(),
            port,
            tofu: tofu.clone(),
            status: Arc::clone(&status_slot),
            alive: Arc::clone(&alive),
        };
        let config = Arc::new(russh::client::Config {
            inactivity_timeout: None,
            // Match herdr-core's OpenSSH remote link (ServerAliveInterval=15,
            // ServerAliveCountMax=4): tolerate brief Wi-Fi power-save/roaming
            // gaps without tearing down the whole SSH session. Foreground and
            // network transitions still trigger an immediate liveness check.
            keepalive_interval: Some(Duration::from_secs(15)),
            keepalive_max: 3,
            nodelay: true,
            ..Default::default()
        });

        let private_key = key_mgr.private_key();
        let handshake = async move {
            // Happy Eyeballs: resolve all addresses and stagger IPv4/IPv6
            // attempts by 250ms so an unreachable IPv6 route does not stall
            // the connection for the full handshake timeout.
            let tcp = match tokio::time::timeout(
                CONNECT_TIMEOUT,
                connect_tcp_happy_eyeballs(host.as_str(), port),
            )
            .await
            {
                Ok(Ok(stream)) => stream,
                Ok(Err(err)) => return Err(err),
                Err(_) => {
                    return Err(format!("SSH handshake with {host}:{port} timed out"));
                }
            };
            let _ = tcp.set_nodelay(true);
            let connect_fut =
                russh::client::connect_stream(Arc::clone(&config), tcp, handler);
            let handle = match tokio::time::timeout(CONNECT_TIMEOUT, connect_fut).await {
                Ok(Ok(handle)) => handle,
                Ok(Err(err)) => {
                    return Err(format!("SSH handshake with {host}:{port} failed: {err}"));
                }
                Err(_) => {
                    return Err(format!("SSH handshake with {host}:{port} timed out"));
                }
            };
            let mut handle = handle;
            let auth = tokio::time::timeout(
                AUTH_TIMEOUT,
                handle.authenticate_publickey(
                    user,
                    PrivateKeyWithHashAlg::new(private_key, None),
                ),
            )
            .await;
            let auth = match auth {
                Ok(Ok(auth)) => auth,
                Ok(Err(err)) => {
                    return Err(format!("SSH publickey authentication failed: {err}"));
                }
                Err(_) => {
                    return Err(format!(
                        "SSH publickey authentication timed out after {}s",
                        AUTH_TIMEOUT.as_secs()
                    ));
                }
            };
            if !auth.success() {
                return Err(
                    "SSH publickey authentication rejected; authorize the device public key on the remote host"
                        .to_owned(),
                );
            }
            Ok::<_, String>(handle)
        };
        let handle = runtime.block_on(async move {
            match cancel {
                Some(cancel) => race_cancel(handshake, cancel)
                    .await
                    .unwrap_or_else(|| Err("SSH connect cancelled: superseded by a newer request".to_owned())),
                None => handshake.await,
            }
        })?;

        let host_key_status = status_slot
            .lock()
            .map_err(|_| "TOFU status lock poisoned".to_owned())?
            .clone()
            .ok_or_else(|| "TOFU status missing after SSH handshake".to_owned())?;
        let fingerprint = host_key_status
            .fingerprint()
            .unwrap_or_default()
            .to_owned();

        Ok(Arc::new(Self {
            runtime,
            handle: Arc::new(handle),
            alive,
            instance_id: NEXT_CONNECTION_ID.fetch_add(1, Ordering::Relaxed),
            host_id,
            endpoint,
            fingerprint,
            host_key_status,
            connected: AtomicBool::new(true),
            channels: StdMutex::new(Vec::new()),
        }))
    }

    /// Stable host id used by [`SshPool`].
    pub fn host_id(&self) -> &str {
        &self.host_id
    }

    /// Unique id for this concrete SSH session (used to reject stale errors
    /// from an older connection that must not invalidate a newer one).
    pub fn instance_id(&self) -> u64 {
        self.instance_id
    }

    /// Human-readable endpoint (`user@host:port`).
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// Verified server key fingerprint (`SHA256:...`).
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Whether the key was trusted on first use or matched an existing record.
    pub fn host_key_status(&self) -> &TofuStatus {
        &self.host_key_status
    }

    /// Whether this connection has not been explicitly disconnected and the
    /// underlying russh session handle has not been closed by keepalive/EOF.
    pub fn is_connected(&self) -> bool {
        if !self.connected.load(Ordering::SeqCst) {
            return false;
        }
        // Lock-free: `alive` is flipped by `Handler::disconnected` and
        // `Handle::is_closed` reads the session channel state directly.
        let alive = self.alive.load(Ordering::SeqCst) && !self.handle.is_closed();
        if !alive {
            self.connected.store(false, Ordering::SeqCst);
        }
        alive
    }

    /// Send an SSH-level keepalive ping and wait for the server's global
    /// request reply. Used to distinguish a dead/half-open SSH socket from a
    /// healthy SSH session whose `hc`/agent channel merely broke.
    pub fn ping_transport(&self, timeout: Duration) -> Result<(), String> {
        if !self.is_connected() {
            return Err("SSH connection is closed".to_owned());
        }
        let handle = Arc::clone(&self.handle);
        let outcome = self.runtime.block_on(async move {
            match tokio::time::timeout(timeout, handle.send_ping()).await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(err)) => Err(format!("SSH keepalive ping failed: {err}")),
                Err(_) => Err(format!(
                    "SSH keepalive ping timed out after {}s",
                    timeout.as_secs()
                )),
            }
        });
        // russh's `send_ping` swallows the reply-channel error, so a session
        // that died mid-ping still returns `Ok(())`; re-check liveness.
        if outcome.is_ok() && !self.is_connected() {
            return Err("SSH connection is closed during keepalive ping".to_owned());
        }
        if outcome.is_err() && !self.is_connected() {
            self.connected.store(false, Ordering::SeqCst);
        }
        outcome
    }

    /// Open an SSH exec channel and bridge it into blocking IO handles.
    pub fn open_exec_io(
        &self,
        command: &str,
    ) -> Result<(ChannelReader, ChannelWriter, ChannelIo), String> {
        if !self.is_connected() {
            return Err("SSH connection is closed".to_owned());
        }
        let command = command.trim();
        if command.is_empty() {
            return Err("remote command must not be empty".to_owned());
        }
        let handle = Arc::clone(&self.handle);
        let exec_bytes = command.as_bytes().to_vec();
        let (tx, rx) = oneshot::channel::<Result<_, String>>();
        // Run open+exec in its own task: if the caller times out, a late
        // success is dropped here (closing the channel) instead of leaking a
        // session slot against the server's `MaxSessions` limit.
        self.runtime.spawn(async move {
            let result: Result<russh::Channel<russh::client::Msg>, String> = async {
                let channel = handle
                    .channel_open_session()
                    .await
                    .map_err(|err| format!("failed to open SSH session channel: {err}"))?;
                if let Err(err) = channel.exec(true, exec_bytes).await {
                    let _ = channel.close().await;
                    return Err(format!("failed to exec remote command: {err}"));
                }
                Ok(channel)
            }
            .await;
            let _ = tx.send(result);
        });
        let channel = match self.runtime.block_on(async {
            match tokio::time::timeout(CHANNEL_OPEN_TIMEOUT, rx).await {
                Ok(Ok(result)) => result,
                Ok(Err(_)) => Err("SSH channel open task ended unexpectedly".to_owned()),
                Err(_) => Err(format!(
                    "opening SSH channel timed out after {}s",
                    CHANNEL_OPEN_TIMEOUT.as_secs()
                )),
            }
        }) {
            Ok(channel) => channel,
            Err(err) => {
                // A channel-open timeout is a soft failure on a slow network:
                // it must not poison the still-usable SSH session. Only mark
                // the connection dead when the SSH transport itself is closed.
                if is_ssh_transport_lost_error(&err) {
                    self.connected.store(false, Ordering::SeqCst);
                } else if !self.is_connected() {
                    self.connected.store(false, Ordering::SeqCst);
                    return Err(format!("SSH connection is closed: {err}"));
                }
                return Err(err);
            }
        };

        let (reader, writer, io) =
            ChannelIo::from_exec_channel(channel, &self.runtime.handle());
        if let Ok(mut channels) = self.channels.lock() {
            channels.retain(|channel| !channel.is_closed());
            channels.push(io.clone());
        }
        Ok((reader, writer, io))
    }

    /// Open an exec channel, read its stdout to EOF, and return it as lossy
    /// UTF-8. Closes the channel after `timeout` so a hanging rc file never
    /// freezes the caller.
    pub fn run_exec_capture(&self, command: &str) -> Result<String, String> {
        const EXEC_CAPTURE_TIMEOUT: Duration = Duration::from_secs(15);
        self.run_exec_capture_with_timeout(command, EXEC_CAPTURE_TIMEOUT)
    }

    /// Like [`Self::run_exec_capture`] with an explicit timeout for read-only
    /// CLI queries whose network catalog refresh can take longer.
    pub fn run_exec_capture_with_timeout(
        &self,
        command: &str,
        timeout: Duration,
    ) -> Result<String, String> {
        let (mut reader, writer, io) = self.open_exec_io(command)?;
        drop(writer);
        let timed_out = Arc::new(AtomicBool::new(false));
        let timed_out_flag = Arc::clone(&timed_out);
        let io_watch = io.clone();
        let (cancel_tx, cancel_rx) = std_mpsc::channel::<()>();
        let watcher = std::thread::Builder::new()
            .name("yard-ssh-exec-timeout".into())
            .spawn(move || {
                if cancel_rx.recv_timeout(timeout).is_err() {
                    timed_out_flag.store(true, Ordering::SeqCst);
                    io_watch.close();
                }
            })
            .ok();
        let mut out = Vec::new();
        let result = reader
            .by_ref()
            .take(MAX_EXEC_CAPTURE_BYTES + 1)
            .read_to_end(&mut out);
        let _ = cancel_tx.send(());
        if let Some(watcher) = watcher {
            let _ = watcher.join();
        }
        io.close();
        if timed_out.load(Ordering::SeqCst) {
            return Err(format!(
                "remote command timed out after {}s",
                timeout.as_secs()
            ));
        }
        result.map_err(|err| format!("failed to read remote command output: {err}"))?;
        if out.len() as u64 > MAX_EXEC_CAPTURE_BYTES {
            return Err(format!(
                "remote command output exceeded {} MiB",
                MAX_EXEC_CAPTURE_BYTES / (1024 * 1024)
            ));
        }
        if let Some(code) = io.exit_status()
            && code != 0
        {
            let detail = io.stderr_text();
            let detail = detail.trim();
            return Err(if detail.is_empty() {
                format!("remote command exited with status {code}")
            } else {
                format!("remote command exited with status {code}: {detail}")
            });
        }
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    /// Probe remote `hc` and `yard-agent` paths/versions with read-only commands.
    /// Falls back to PowerShell when the host does not provide POSIX `sh`.
    pub fn probe_remote_tools(&self) -> Result<RemoteToolProbe, String> {
        let mut probe = match self.run_exec_capture(REMOTE_PROBE_COMMAND) {
            Ok(output) if output.contains("HC_PATH=") => parse_probe_output(&output),
            // A dead/slow SSH session must not waste another 15s on the
            // PowerShell fallback: surface the transport/timeout error.
            Err(err) if is_connection_lost_error(&err) || is_timeout_error(&err) => {
                return Err(err);
            }
            _ => {
                let win_out = self.run_exec_capture(&remote_probe_command_win())?;
                parse_probe_output(&win_out)
            }
        };
        if !probe.is_windows && let Some(agent_path) = probe.yard_agent.path.clone() {
            let command = shell_quote_single(&agent_path);
            if let Ok((reader, writer, io)) = self.open_exec_io(&command) {
                let version = match yard_backend::StdioAgentBackend::from_io(
                    yard_core::HostId::new("probe"),
                    reader,
                    writer,
                ) {
                    Ok(backend) => {
                        use yard_backend::HostBackend;
                        let version = backend.ping().ok().map(|info| info.agent_version);
                        drop(backend);
                        version
                    }
                    Err(_) => None,
                };
                io.close();
                if let Some(version) = version.filter(|value| !value.trim().is_empty()) {
                    probe.yard_agent.version = Some(version);
                }
            }
        }
        Ok(probe)
    }

    /// Close every active exec channel and disconnect the SSH session.
    pub fn disconnect(&self) {
        let was_connected = self.connected.swap(false, Ordering::SeqCst);
        if let Ok(mut channels) = self.channels.lock() {
            for channel in channels.drain(..) {
                channel.close();
            }
        }
        if was_connected {
            self.alive.store(false, Ordering::SeqCst);
            let handle = Arc::clone(&self.handle);
            let work = async move {
                let _ = tokio::time::timeout(
                    Duration::from_secs(1),
                    handle.disconnect(
                        russh::Disconnect::ByApplication,
                        "yard-mobile-core disconnect",
                        "en",
                    ),
                )
                .await;
            };
            // `block_on` panics inside a Tokio worker (e.g. when the last
            // `Arc<SshConnection>` is dropped there), so fall back to a
            // best-effort detached task in that case.
            if TokioHandle::try_current().is_ok() {
                self.runtime.spawn(work);
            } else {
                self.runtime.block_on(work);
            }
        }
    }
}

impl Drop for SshConnection {
    fn drop(&mut self) {
        self.disconnect();
    }
}

// ---------------------------------------------------------------------------
// Connection pool
// ---------------------------------------------------------------------------

/// Pool of authenticated [`SshConnection`]s sharing one background runtime.
pub struct SshPool {
    runtime: Arc<Runtime>,
    connections: StdMutex<HashMap<String, Arc<SshConnection>>>,
    connect_locks: StdMutex<HashMap<String, Arc<StdMutex<()>>>>,
    /// Per-host cancellation signal: bumped by `disconnect*` so an in-flight
    /// handshake on a dead route is abandoned immediately (releasing the
    /// connect lock) instead of stalling the replacement connect for 30s or
    /// inserting a zombie connection afterwards.
    cancels: StdMutex<HashMap<String, Arc<watch::Sender<u64>>>>,
}

impl SshPool {
    pub fn new() -> Result<Self, String> {
        let runtime = Arc::new(build_runtime()?);
        Ok(Self {
            runtime,
            connections: StdMutex::new(HashMap::new()),
            connect_locks: StdMutex::new(HashMap::new()),
            cancels: StdMutex::new(HashMap::new()),
        })
    }

    fn cancel_sender(&self, key: &str) -> Arc<watch::Sender<u64>> {
        match self.cancels.lock() {
            Ok(mut map) => Arc::clone(
                map.entry(key.to_owned())
                    .or_insert_with(|| Arc::new(watch::channel(0u64).0)),
            ),
            Err(_) => Arc::new(watch::channel(0u64).0),
        }
    }

    /// Abort any in-flight connect for `key`.
    fn cancel_pending_connect(&self, key: &str) {
        self.cancel_sender(key)
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }

    fn connect_lock(&self, key: &str) -> Arc<StdMutex<()>> {
        if let Ok(mut locks) = self.connect_locks.lock() {
            return Arc::clone(
                locks
                    .entry(key.to_owned())
                    .or_insert_with(|| Arc::new(StdMutex::new(()))),
            );
        }
        Arc::new(StdMutex::new(()))
    }

    /// Connect to `host_cfg` (or return the cached live connection) and cache it.
    ///
    /// Concurrent connects for the same host are serialized so two callers
    /// cannot race and disconnect each other's freshly established session.
    pub fn connect(
        &self,
        host_cfg: &HostConfig,
        key_mgr: &DeviceKeyManager,
        tofu: &TofuStore,
    ) -> Result<Arc<SshConnection>, String> {
        let key = connection_key(host_cfg);
        // Subscribe BEFORE waiting for the lock so a `disconnect(key)` issued
        // while we queue (or while the previous attempt handshakes) is seen.
        let cancel_rx = self.cancel_sender(&key).subscribe();
        let lock = self.connect_lock(&key);
        let _guard = lock
            .lock()
            .map_err(|_| "SSH connect lock poisoned".to_owned())?;
        if cancel_rx.has_changed().unwrap_or(false) {
            return Err("SSH connect cancelled: superseded by a newer request".to_owned());
        }
        if let Ok(guard) = self.connections.lock() {
            if let Some(existing) = guard.get(&key) {
                if existing.is_connected() {
                    return Ok(Arc::clone(existing));
                }
            }
        }

        let connection = SshConnection::connect_with_runtime(
            Arc::clone(&self.runtime),
            host_cfg,
            key_mgr,
            tofu,
            Some(cancel_rx.clone()),
        )?;
        if cancel_rx.has_changed().unwrap_or(false) {
            connection.disconnect();
            return Err("SSH connect cancelled: superseded by a newer request".to_owned());
        }
        let old = {
            let mut guard = self
                .connections
                .lock()
                .map_err(|_| "SSH pool lock poisoned".to_owned())?;
            guard.insert(key, Arc::clone(&connection))
        };
        if let Some(old) = old {
            old.disconnect();
        }
        Ok(connection)
    }

    /// Disconnect `host_id` only if the cached connection is still the
    /// instance `connection_id` (stale errors must not tear down a newer one).
    pub fn disconnect_if(&self, host_id: &str, connection_id: u64) -> bool {
        let removed = self
            .connections
            .lock()
            .ok()
            .and_then(|mut guard| {
                if guard
                    .get(host_id)
                    .is_some_and(|connection| connection.instance_id() == connection_id)
                {
                    guard.remove(host_id)
                } else {
                    None
                }
            });
        match removed {
            Some(connection) => {
                connection.disconnect();
                true
            }
            None => false,
        }
    }

    /// Get a cached connection by host id / [`connection_key`].
    pub fn get(&self, host_id: &str) -> Option<Arc<SshConnection>> {
        self.connections
            .lock()
            .ok()
            .and_then(|guard| guard.get(host_id).cloned())
    }

    /// Whether a cached live connection exists for `host_id`.
    pub fn is_connected(&self, host_id: &str) -> bool {
        self.get(host_id)
            .is_some_and(|connection| connection.is_connected())
    }

    /// Disconnect and remove one cached connection. Returns whether it existed.
    pub fn disconnect(&self, host_id: &str) -> bool {
        self.cancel_pending_connect(host_id);
        let removed = self
            .connections
            .lock()
            .ok()
            .and_then(|mut guard| guard.remove(host_id));
        match removed {
            Some(connection) => {
                connection.disconnect();
                true
            }
            None => false,
        }
    }

    /// Disconnect and remove all cached connections. Returns how many were removed.
    pub fn disconnect_all(&self) -> usize {
        let keys: Vec<String> = self
            .cancels
            .lock()
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default();
        for key in keys {
            self.cancel_pending_connect(&key);
        }
        let connections: Vec<Arc<SshConnection>> = self
            .connections
            .lock()
            .map(|mut guard| guard.drain().map(|(_, connection)| connection).collect())
            .unwrap_or_default();
        let count = connections.len();
        for connection in connections {
            connection.disconnect();
        }
        count
    }

    /// List cached host ids.
    pub fn list_connected(&self) -> Vec<String> {
        self.connections
            .lock()
            .map(|guard| guard.keys().cloned().collect())
            .unwrap_or_default()
    }
}

impl Drop for SshPool {
    fn drop(&mut self) {
        let _ = self.disconnect_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::MemoryKeyStore;
    use yard_backend::HostBackend;

    fn test_runtime() -> Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .expect("build test runtime")
    }

    #[test]
    fn backoff_delay_is_exponential_and_capped() {
        assert_eq!(backoff_delay(0), Duration::from_millis(BACKOFF_BASE_MS));
        assert_eq!(backoff_delay(1), Duration::from_millis(1_000));
        assert_eq!(backoff_delay(2), Duration::from_millis(2_000));
        assert_eq!(backoff_delay(3), Duration::from_millis(4_000));
        assert_eq!(
            backoff_delay(6),
            Duration::from_millis(BACKOFF_MAX_MS)
        );
        assert_eq!(
            backoff_delay(100),
            Duration::from_millis(BACKOFF_MAX_MS)
        );
        assert_eq!(
            backoff_delay(u32::MAX),
            Duration::from_millis(BACKOFF_MAX_MS)
        );

        let mut previous = Duration::ZERO;
        for attempt in 0..25 {
            let delay = backoff_delay(attempt);
            assert!(delay >= previous);
            assert!(delay <= Duration::from_millis(BACKOFF_MAX_MS));
            previous = delay;
        }
    }

    #[test]
    fn transport_and_channel_error_classification() {
        assert!(is_ssh_transport_lost_error("SSH connection is closed"));
        assert!(is_ssh_transport_lost_error(
            "no active SSH connection for host `vps`"
        ));
        assert!(!is_ssh_transport_lost_error("hc writer closed"));
        assert!(!is_ssh_transport_lost_error("channel closed"));
        assert!(!is_ssh_transport_lost_error(
            "opening SSH channel timed out after 10s"
        ));

        assert!(is_connection_lost_error("hc writer closed"));
        assert!(is_channel_lost_error("hc writer closed"));
        assert!(is_channel_lost_error("channel writer closed"));
        assert!(is_connection_lost_error("yard-agent connection closed"));
        assert!(is_channel_lost_error("yard-agent connection closed"));
        assert!(is_connection_lost_error("yard-agent closed stdout"));
        assert!(is_connection_lost_error("yard-agent read failed: eof"));
        assert!(is_connection_lost_error("yard-agent write failed: broken pipe"));
        assert!(!is_ssh_transport_lost_error("yard-agent connection closed"));
        assert!(!is_connection_lost_error(
            "yard-agent unavailable on host `vps`: yard-agent connection closed"
        ));
        assert!(!is_connection_lost_error(
            "yard-agent unavailable on host `vps`: protocol mismatch"
        ));
        assert!(!is_channel_lost_error("SSH connection is closed"));
        assert!(!is_channel_lost_error("no active SSH connection"));
        assert!(!is_channel_lost_error("opening SSH channel timed out after 10s"));
    }

    #[test]
    fn parse_probe_output_extracts_paths_and_versions() {
        let output = "HC_PATH=/usr/local/bin/hc\nHC_VERSION=hc 0.5.1\nAGENT_PATH=/home/u/.local/share/neo-yard/yard-agent\nAGENT_VERSION=\n";
        let probe = parse_probe_output(output);
        assert_eq!(probe.hc.path.as_deref(), Some("/usr/local/bin/hc"));
        assert_eq!(probe.hc.version.as_deref(), Some("hc 0.5.1"));
        assert_eq!(
            probe.yard_agent.path.as_deref(),
            Some("/home/u/.local/share/neo-yard/yard-agent")
        );
        assert_eq!(probe.yard_agent.version, None);

        let empty = parse_probe_output("HC_PATH=\nAGENT_PATH=\n");
        assert!(empty.hc.path.is_none());
        assert!(empty.yard_agent.path.is_none());
        assert!(empty.hc.version.is_none());
        assert!(empty.yard_agent.version.is_none());
        assert!(!empty.is_windows);

        let win = parse_probe_output("IS_WINDOWS=1\r\nHC_PATH=C:\\bin\\hc.exe\r\nHC_VERSION=hc 0.1.23\r\nAGENT_PATH=\r\n");
        assert!(win.is_windows);
        assert_eq!(win.hc.path.as_deref(), Some("C:\\bin\\hc.exe"));
        assert_eq!(win.hc.version.as_deref(), Some("hc 0.1.23"));
        assert!(win.yard_agent.path.is_none());
    }

    #[test]
    fn connection_key_prefers_id_and_formats_ipv6() {
        let with_id = HostConfig::new("vps-1", "VPS", "example.com", 22, "root");
        assert_eq!(connection_key(&with_id), "vps-1");

        let mut inline = HostConfig::new("", "", "2001:db8::1", 2222, "alice");
        inline.id.clear();
        assert_eq!(connection_key(&inline), "alice@[2001:db8::1]:2222");

        let mut default_user = HostConfig::new("", "", "example.com", 22, "");
        default_user.id.clear();
        assert_eq!(connection_key(&default_user), "root@example.com:22");
    }

    #[test]
    fn tofu_handler_trusts_first_use_and_rejects_changed_key() {
        let runtime = test_runtime();
        let key_a = DeviceKeyManager::load_or_create(Arc::new(MemoryKeyStore::new()))
            .expect("key a");
        let key_b = DeviceKeyManager::load_or_create(Arc::new(MemoryKeyStore::new()))
            .expect("key b");
        let public_a =
            russh::keys::PublicKey::from_openssh(&key_a.public_key_openssh()).expect("parse a");
        let public_b =
            russh::keys::PublicKey::from_openssh(&key_b.public_key_openssh()).expect("parse b");

        let tofu = TofuStore::in_memory();
        let status = Arc::new(StdMutex::new(None));
        let mut handler = TofuClientHandler {
            host: "example.com".into(),
            port: 22,
            tofu: tofu.clone(),
            status: Arc::clone(&status),
            alive: Arc::new(AtomicBool::new(true)),
        };

        let public_a: russh::keys::PublicKeyOrCertificate = public_a.into();
        let public_b: russh::keys::PublicKeyOrCertificate = public_b.into();
        let first_ok = runtime
            .block_on(handler.check_server_key(&public_a))
            .expect("first check");
        assert!(first_ok);
        assert!(matches!(
            status.lock().unwrap().as_ref(),
            Some(TofuStatus::TrustedFirstUse { fingerprint }) if fingerprint.starts_with("SHA256:")
        ));

        let match_ok = runtime
            .block_on(handler.check_server_key(&public_a))
            .expect("match check");
        assert!(match_ok);

        let err = runtime
            .block_on(handler.check_server_key(&public_b))
            .expect_err("changed key must be rejected");
        assert!(err.0.contains("host key mismatch"));
        assert!(
            tofu.get("example.com", 22)
                .is_some_and(|entry| entry.fingerprint.starts_with("SHA256:"))
        );
    }

    #[test]
    fn channel_io_duplex_roundtrip() {
        let runtime = test_runtime();
        let (client, server) = tokio::io::duplex(64);
        let (mut reader, mut writer, io) = ChannelIo::from_stream(client, runtime.handle());

        let server_task = runtime.spawn(async move {
            let mut server = server;
            let mut hello = [0u8; 5];
            server.read_exact(&mut hello).await.expect("read hello");
            assert_eq!(&hello, b"hello");
            server.write_all(b"world").await.expect("write world");
            server.flush().await.expect("flush world");
            let mut sink = [0u8; 4];
            let _ = server.read(&mut sink).await;
        });

        writer.write_all(b"hello").expect("write hello");
        writer.flush().expect("flush hello");
        let mut reply = [0u8; 5];
        reader.read_exact(&mut reply).expect("read world");
        assert_eq!(&reply, b"world");

        io.close();
        assert!(io.is_closed());
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(2), server_task)
                .await
                .expect("server task should finish")
                .expect("server task join");
        });
    }

    #[test]
    fn channel_io_close_unblocks_blocking_read() {
        let runtime = test_runtime();
        let (client, _server) = tokio::io::duplex(64);
        let (mut reader, _writer, io) = ChannelIo::from_stream(client, runtime.handle());

        let (tx, rx) = std_mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut buf = [0u8; 16];
            let result = reader.read(&mut buf).map(|n| (n, buf[0]));
            let _ = tx.send(result);
        });

        std::thread::sleep(Duration::from_millis(80));
        io.close();
        let result = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("blocking read must unblock after close");
        match result {
            Ok((0, _)) => {}
            other => panic!("unexpected read result after close: {other:?}"),
        }
        thread.join().expect("reader thread joined");
    }

    #[test]
    fn channel_io_reader_eof_marks_closed() {
        let runtime = test_runtime();
        let (client, server) = tokio::io::duplex(64);
        let (mut reader, mut writer, io) = ChannelIo::from_stream(client, runtime.handle());
        drop(server);
        let mut bytes = Vec::new();
        let _ = reader.read_to_end(&mut bytes);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !io.is_closed() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(io.is_closed());
        assert!(writer.write(b"late").is_err());
    }

    #[test]
    fn channel_timeout_closes_stalled_work() {
        let runtime = test_runtime();
        let (client, _server) = tokio::io::duplex(64);
        let (mut reader, _writer, io) = ChannelIo::from_stream(client, runtime.handle());
        let result = run_with_channel_timeout(
            &io,
            Duration::from_millis(60),
            "stalled read",
            move || {
                let mut bytes = Vec::new();
                reader
                    .read_to_end(&mut bytes)
                    .map(|_| ())
                    .map_err(|err| format!("read failed: {err}"))
            },
        );
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("timed out"));
        assert!(io.is_closed());
    }

    #[test]
    fn hc_client_from_io_over_channel_io() {
        let runtime = test_runtime();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (reader, writer, io) = ChannelIo::from_stream(client, runtime.handle());

        let server_task = runtime.spawn(async move {
            use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
            let (read_half, mut write_half) = tokio::io::split(server);
            let mut buffered = BufReader::new(read_half);

            let mut hello_line = String::new();
            let n = buffered.read_line(&mut hello_line).await.expect("hello line");
            assert!(n > 0);
            let hello: serde_json::Value =
                serde_json::from_str(&hello_line).expect("hello json");
            assert_eq!(hello["method"], "hello");
            assert_eq!(hello["params"]["framed"], true);

            write_half
                .write_all(
                    b"{\"jsonrpc\":\"2.0\",\"id\":0,\"result\":{\"server\":\"hc-test\",\"features\":[\"automatic_input\"]}}\n",
                )
                .await
                .expect("hello reply");
            write_half.flush().await.expect("flush hello reply");

            let mut header = [0u8; yard_hc::FRAME_HEADER_LEN];
            buffered.read_exact(&mut header).await.expect("frame header");
            let channel = u32::from_le_bytes(header[0..4].try_into().expect("channel bytes"));
            let kind = header[4];
            let len = u32::from_le_bytes(header[5..9].try_into().expect("len bytes")) as usize;
            let mut payload = vec![0u8; len];
            buffered.read_exact(&mut payload).await.expect("frame payload");
            assert_eq!(channel, 0);
            assert_eq!(kind, yard_hc::FRAME_DATA);
            let request: serde_json::Value =
                serde_json::from_slice(&payload).expect("request json");
            assert_eq!(request["method"], "machine.list");

            let reply = serde_json::json!({
                "jsonrpc": "2.0",
                "id": request["id"],
                "result": { "machines": ["local"] }
            });
            let frame = yard_hc::encode_frame(0, yard_hc::FRAME_DATA, reply.to_string().as_bytes());
            write_half.write_all(&frame).await.expect("reply frame");
            write_half.flush().await.expect("flush reply frame");

            let mut sink = [0u8; 64];
            loop {
                match buffered.read(&mut sink).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        });

        let hc = yard_hc::HcClient::from_io(reader, writer).expect("hc from_io");
        assert_eq!(hc.hello()["server"], "hc-test");
        let machines = hc.machine_list().expect("machine.list");
        assert_eq!(machines["machines"][0], "local");
        hc.close();
        io.close();
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(2), server_task)
                .await
                .expect("hc server task should finish")
                .expect("hc server task join");
        });
    }

    #[test]
    fn stdio_agent_backend_from_io_over_channel_io() {
        let runtime = test_runtime();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (reader, writer, io) = ChannelIo::from_stream(client, runtime.handle());

        let server_task = runtime.spawn(async move {
            use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
            let (read_half, mut write_half) = tokio::io::split(server);
            let mut lines = BufReader::new(read_half).lines();
            while let Some(line) = lines.next_line().await.expect("next request line") {
                let envelope: yard_core::AgentEnvelope =
                    serde_json::from_str(&line).expect("agent envelope");
                let response = match envelope.request {
                    yard_core::AgentRequest::Ping => {
                        yard_core::AgentResponse::Pong(yard_core::PingInfo {
                            protocol_version: yard_core::AGENT_PROTOCOL_VERSION,
                            agent_version: "0.0.1-test".into(),
                            os: "linux".into(),
                            arch: "x86_64".into(),
                            hostname: Some("duplex".into()),
                            features: vec![],
                        })
                    }
                    other => panic!("unexpected agent request: {other:?}"),
                };
                let reply = yard_core::AgentReply {
                    id: envelope.id,
                    result: Ok(response),
                };
                let wire = format!(
                    "{}\n",
                    serde_json::to_string(&reply).expect("serialize reply")
                );
                write_half
                    .write_all(wire.as_bytes())
                    .await
                    .expect("write reply");
                write_half.flush().await.expect("flush reply");
            }
        });

        let backend = yard_backend::StdioAgentBackend::from_io(
            yard_core::HostId::new("duplex"),
            reader,
            writer,
        )
        .expect("agent from_io");
        let info = backend.ping().expect("ping");
        assert_eq!(info.agent_version, "0.0.1-test");
        assert_eq!(info.hostname.as_deref(), Some("duplex"));
        drop(backend);
        io.close();
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(2), server_task)
                .await
                .expect("agent server task should finish")
                .expect("agent server task join");
        });
    }
}
