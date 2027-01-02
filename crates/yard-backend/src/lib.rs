//! Unified `HostBackend` abstraction keeping file/Search/Git/LSP traffic off
//! `herdr-core`'s PTY stream.
//!
//! - [`LocalBackend`] runs directly in-process.
//! - [`StdioAgentBackend`] connects to `yard-agent` over a dedicated stdio pipe
//!   (directly for testing, or wrapped in `ssh <target> <remote_bin>` for SSH hosts).

pub mod drives;
pub mod files;
pub mod paths;
pub mod search;
pub mod symbols;
pub mod transcript;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Detected remote SSH target OS family (cached per SSH target to avoid redundant probes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteTargetOs {
    Posix,
    Windows,
}

fn remote_os_cache() -> &'static Mutex<HashMap<String, RemoteTargetOs>> {
    static CACHE: OnceLock<Mutex<HashMap<String, RemoteTargetOs>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn set_remote_target_os(ssh_target: &str, os: RemoteTargetOs) {
    if let Ok(mut map) = remote_os_cache().lock() {
        map.insert(ssh_target.trim().to_owned(), os);
    }
}

pub fn remote_target_os(ssh_target: &str) -> Option<RemoteTargetOs> {
    remote_os_cache()
        .lock()
        .ok()
        .and_then(|map| map.get(ssh_target.trim()).copied())
}

/// Standard Base64 encoder (RFC 4648) with zero extra crate dependencies.
pub fn encode_base64_standard(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Standard Base64 decoder (RFC 4648) ignoring ASCII whitespace, zero extra dependencies.
pub fn decode_base64_standard(input: &str) -> Result<Vec<u8>, String> {
    fn val(b: u8) -> Result<u8, String> {
        match b {
            b'A'..=b'Z' => Ok(b - b'A'),
            b'a'..=b'z' => Ok(b - b'a' + 26),
            b'0'..=b'9' => Ok(b - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(format!("invalid base64 byte: {b:#x}")),
        }
    }
    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    if clean.len() % 4 != 0 {
        return Err("invalid base64 length".to_owned());
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.chunks_exact(4) {
        let b0 = val(chunk[0])?;
        let b1 = val(chunk[1])?;
        let p2 = chunk[2] == b'=';
        let p3 = chunk[3] == b'=';
        let b2 = if p2 { 0 } else { val(chunk[2])? };
        let b3 = if p3 { 0 } else { val(chunk[3])? };
        out.push((b0 << 2) | (b1 >> 4));
        if !p2 {
            out.push((b1 << 4) | (b2 >> 2));
        }
        if !p3 {
            out.push((b2 << 6) | b3);
        }
    }
    Ok(out)
}

/// Encode a PowerShell script as UTF-16LE Base64 for `-EncodedCommand`.
/// The output uses only `[A-Za-z0-9+/=]`, so it passes verbatim through
/// `cmd.exe`, `powershell.exe`, `pwsh.exe`, `nu.exe` (Nushell), and POSIX shells.
pub fn encode_ps_utf16le(script: &str) -> String {
    let mut bytes = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    encode_base64_standard(&bytes)
}

/// Escape a string for single-quoted PowerShell literals.
pub fn ps_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Return true if a custom remote agent path looks like a Windows path.
pub fn is_windows_remote_path(path: &str) -> bool {
    let p = path.trim();
    let bytes = p.as_bytes();
    p.contains('\\')
        || p.to_ascii_lowercase().ends_with(".exe")
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
}

/// Shell-agnostic remote command line launching PowerShell with `-EncodedCommand`.
pub fn ps_encoded_remote_command(script: &str) -> String {
    format!(
        "powershell -NoProfile -NonInteractive -EncodedCommand {}",
        encode_ps_utf16le(script)
    )
}

/// Shell-agnostic POSIX command (works under `sh`, `bash`, `zsh`, `fish`, and Linux `nu`).
pub fn posix_default_agent_command() -> &'static str {
    "sh -c 'exec \"$HOME/.local/share/neo-yard/yard-agent\"'"
}

/// Shell-agnostic POSIX atomic upload command (works under `sh`, `bash`, `zsh`, `fish`, and Linux `nu`).
///
/// The upload is staged in a unique `*.new.$$` file, its byte count is verified
/// against `expected_len` before `chmod`/`mv`, and a trap cleans it up on
/// failure — an interrupted SSH session can never replace the installed binary
/// with a truncated upload.
pub fn posix_deploy_command(remote_agent_path: Option<&str>, expected_len: usize) -> String {
    let target = match remote_agent_path.map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => {
            // Double-quote inside outer single-quoted `sh -c '...'` (escaping `$`, `` ` ``, `\`, `"`, `'`).
            let dq = custom
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('$', "\\$")
                .replace('`', "\\`")
                .replace('\'', "'\\''");
            format!("p=\"{dq}\"")
        }
        None => "p=\"$HOME/.local/share/neo-yard/yard-agent\"".to_owned(),
    };
    format!(
        "sh -c 'set -e; {target}; d=$(dirname \"$p\"); mkdir -p \"$d\"; tmp=\"$p.new.$$\"; trap \"rm -f \\\"$tmp\\\"\" EXIT INT TERM HUP; cat > \"$tmp\"; n=$(wc -c < \"$tmp\" | tr -d \" \"); if [ \"$n\" != \"{expected_len}\" ]; then echo \"incomplete upload: $n/{expected_len} bytes\" >&2; exit 1; fi; chmod +x \"$tmp\"; mv -f \"$tmp\" \"$p\"; trap - EXIT'"
    )
}

/// Shell-agnostic Windows OS/arch probe (prints e.g. `Windows AMD64`).
pub fn windows_probe_command() -> String {
    ps_encoded_remote_command(
        "$a=$env:PROCESSOR_ARCHITEW6432;if(-not $a){$a=$env:PROCESSOR_ARCHITECTURE};[Console]::Out.WriteLine(\"Windows $a\")",
    )
}

/// Shell-agnostic Windows atomic binary upload command reading exact raw bytes from stdin.
///
/// Verifies the uploaded byte count before replacing the target, uses a unique
/// staging name, and retries the replace after stopping a running
/// `yard-agent.exe` that locks the destination executable.
pub fn windows_deploy_command(remote_agent_path: Option<&str>, expected_len: usize) -> String {
    let target_expr = match remote_agent_path.map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => ps_single_quote(custom),
        None => {
            "$(if($env:LOCALAPPDATA){Join-Path $env:LOCALAPPDATA 'neo-yard\\yard-agent.exe'}else{Join-Path $env:USERPROFILE '.local\\share\\neo-yard\\yard-agent.exe'})"
                .to_owned()
        }
    };
    let script = format!(
        "$ErrorActionPreference='Stop';$t={target_expr};$d=Split-Path -Parent $t;if($d){{New-Item -ItemType Directory -Force -Path $d|Out-Null}};$tmp=$t+'.new.'+$PID;$in=[Console]::OpenStandardInput();$fs=[IO.File]::Open($tmp,[IO.FileMode]::Create,[IO.FileAccess]::Write);try{{$in.CopyTo($fs)}}finally{{$fs.Dispose();$in.Dispose()}};$len=(Get-Item -LiteralPath $tmp).Length;if($len -ne {expected_len}){{Remove-Item -Force -LiteralPath $tmp -ErrorAction SilentlyContinue;throw \"incomplete upload: $len/{expected_len} bytes\"}};try{{Move-Item -Force -Path $tmp -Destination $t}}catch{{Get-Process -Name 'yard-agent' -ErrorAction SilentlyContinue|Stop-Process -Force -ErrorAction SilentlyContinue;Start-Sleep -Milliseconds 350;Move-Item -Force -Path $tmp -Destination $t}}"
    );
    ps_encoded_remote_command(&script)
}

/// Shell-agnostic Windows `yard-agent.exe` launcher for `cmd`, `powershell`, `pwsh`, and `nu`.
pub fn windows_agent_launch_command(remote_agent_path: Option<&str>) -> String {
    let script = match remote_agent_path.map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => format!(
            "$p={};if(-not(Test-Path -LiteralPath $p)){{[Console]::Error.WriteLine('yard-agent not found');exit 127}};& $p",
            ps_single_quote(custom)
        ),
        None => {
            // Same search order as the mobile probe: `PATH`, then
            // `%LOCALAPPDATA%`, then `%USERPROFILE%\.local\share`.
            "$c=Get-Command yard-agent -ErrorAction SilentlyContinue;if($c){$p=$c.Source}else{$p=if($env:LOCALAPPDATA){Join-Path $env:LOCALAPPDATA 'neo-yard\\yard-agent.exe'}else{''};if((-not $p)-or(-not(Test-Path -LiteralPath $p))){$p=Join-Path $env:USERPROFILE '.local\\share\\neo-yard\\yard-agent.exe'}};if(-not(Test-Path -LiteralPath $p)){[Console]::Error.WriteLine('yard-agent not found');exit 127};& $p"
                .to_owned()
        }
    };
    ps_encoded_remote_command(&script)
}

use yard_core::{
    AGENT_PROTOCOL_VERSION, AgentEnvelope, AgentReply, AgentRequest, AgentResponse, DirEntry,
    DriveEntry, FileBytesMeta, FileChunkMeta, FileContentMeta, GitBinaryDiff, GitFileDiff,
    GitStatusInfo, HostId, PingInfo, SaveFileResult, SearchResponse, TranscriptCandidate,
    TranscriptCursor, TranscriptTailResult,
};

/// Host-agnostic backend interface shared by local and remote SSH hosts.
pub trait HostBackend: Send + Sync {
    fn host_id(&self) -> &HostId;
    fn ping(&self) -> Result<PingInfo, String>;
    fn list_dir(&self, path: &str) -> Result<Vec<DirEntry>, String>;
    /// Drives / filesystem roots for the directory browser (empty when the
    /// backend cannot enumerate them).
    fn list_drives(&self) -> Result<Vec<DriveEntry>, String> {
        Ok(Vec::new())
    }
    fn read_file_meta(&self, path: &str) -> Result<FileContentMeta, String>;
    fn read_file_meta_with_encoding(
        &self,
        path: &str,
        encoding: Option<&str>,
    ) -> Result<FileContentMeta, String>;
    fn read_file_bytes(&self, path: &str, max_bytes: u64) -> Result<FileBytesMeta, String>;
    fn read_image_thumbnail(
        &self,
        path: &str,
        max_edge: u32,
    ) -> Result<yard_core::ImageThumbnailMeta, String> {
        let _ = (path, max_edge);
        Err("image thumbnail unsupported by backend".to_owned())
    }
    fn write_uploaded_file(
        &self,
        filename: &str,
        content_base64: &str,
    ) -> Result<yard_core::UploadedFileMeta, String> {
        let _ = (filename, content_base64);
        Err("image upload unsupported by backend".to_owned())
    }
    fn read_file_chunk(&self, path: &str, offset: u64, len: u64) -> Result<FileChunkMeta, String>;
    fn write_file(
        &self,
        path: &str,
        content: &str,
        eol: &str,
        encoding: &str,
        bom: bool,
    ) -> Result<SaveFileResult, String>;
    fn search(
        &self,
        root: &str,
        query: &str,
        case_sensitive: bool,
        use_regex: bool,
        include_glob: Option<&str>,
        max_results: Option<usize>,
    ) -> Result<SearchResponse, String>;
    fn git_status(&self, path: &str) -> Result<GitStatusInfo, String>;
    fn git_diff_file(&self, repo_path: &str, rel_path: &str) -> Result<GitFileDiff, String>;
    fn git_diff_binary_file(
        &self,
        repo_path: &str,
        rel_path: &str,
        max_bytes: u64,
    ) -> Result<GitBinaryDiff, String>;
    fn create_file(&self, path: &str) -> Result<(), String>;
    fn create_dir(&self, path: &str) -> Result<(), String>;
    fn rename_path(&self, from: &str, to: &str) -> Result<(), String>;
    fn delete_path(&self, path: &str) -> Result<(), String>;
    fn git_stage(&self, repo_path: &str, path: &str) -> Result<(), String>;
    fn git_unstage(&self, repo_path: &str, path: &str) -> Result<(), String>;
    fn git_discard(&self, repo_path: &str, path: &str) -> Result<(), String>;
    fn git_commit(&self, repo_path: &str, message: &str) -> Result<String, String>;
}

/// Shared local filesystem listing reused by both `LocalBackend` and `yard-agent`.
pub fn read_dir_entries(path: &str) -> Result<Vec<DirEntry>, String> {
    let dir = Path::new(path);
    let rd = std::fs::read_dir(dir).map_err(|e| format!("read_dir `{path}` failed: {e}"))?;
    let mut entries = Vec::new();
    for item in rd {
        let Ok(entry) = item else {
            continue;
        };
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        entries.push(DirEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: entry.path().to_string_lossy().into_owned(),
            is_dir: meta.is_dir(),
            size: if meta.is_file() { meta.len() } else { 0 },
        });
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    Ok(entries)
}

/// In-process backend for the local machine.
#[derive(Debug, Clone)]
pub struct LocalBackend {
    host: HostId,
}

impl Default for LocalBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalBackend {
    pub fn new() -> Self {
        Self {
            host: HostId::local(),
        }
    }
}

impl HostBackend for LocalBackend {
    fn host_id(&self) -> &HostId {
        &self.host
    }

    fn ping(&self) -> Result<PingInfo, String> {
        Ok(PingInfo {
            protocol_version: AGENT_PROTOCOL_VERSION,
            agent_version: env!("CARGO_PKG_VERSION").to_owned(),
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            hostname: std::env::var("COMPUTERNAME")
                .or_else(|_| std::env::var("HOSTNAME"))
                .ok(),
            features: vec![
                yard_core::FEATURE_IMAGE_THUMBNAIL.to_owned(),
                yard_core::FEATURE_UPLOAD_BYTES.to_owned(),
            ],
        })
    }

    fn list_dir(&self, path: &str) -> Result<Vec<DirEntry>, String> {
        read_dir_entries(path)
    }

    fn list_drives(&self) -> Result<Vec<DriveEntry>, String> {
        Ok(drives::local_drives())
    }

    fn read_file_meta(&self, path: &str) -> Result<FileContentMeta, String> {
        files::read_file_meta_local(path)
    }

    fn read_file_meta_with_encoding(
        &self,
        path: &str,
        encoding: Option<&str>,
    ) -> Result<FileContentMeta, String> {
        files::read_file_meta_with_encoding_local(path, encoding)
    }

    fn read_file_bytes(&self, path: &str, max_bytes: u64) -> Result<FileBytesMeta, String> {
        files::read_file_bytes_local(path, max_bytes)
    }

    fn read_image_thumbnail(
        &self,
        path: &str,
        max_edge: u32,
    ) -> Result<yard_core::ImageThumbnailMeta, String> {
        files::read_image_thumbnail_local(path, max_edge)
    }

    fn write_uploaded_file(
        &self,
        filename: &str,
        content_base64: &str,
    ) -> Result<yard_core::UploadedFileMeta, String> {
        files::write_uploaded_file_local(filename, content_base64)
    }

    fn read_file_chunk(&self, path: &str, offset: u64, len: u64) -> Result<FileChunkMeta, String> {
        files::read_file_chunk_local(path, offset, len)
    }

    fn write_file(
        &self,
        path: &str,
        content: &str,
        eol: &str,
        encoding: &str,
        bom: bool,
    ) -> Result<SaveFileResult, String> {
        files::write_file_local(path, content, eol, encoding, bom)
    }

    fn search(
        &self,
        root: &str,
        query: &str,
        case_sensitive: bool,
        use_regex: bool,
        include_glob: Option<&str>,
        max_results: Option<usize>,
    ) -> Result<SearchResponse, String> {
        search::search_local(root, query, case_sensitive, use_regex, include_glob, max_results)
    }

    fn git_status(&self, path: &str) -> Result<GitStatusInfo, String> {
        Ok(files::git_status_local(path))
    }

    fn git_diff_file(&self, repo_path: &str, rel_path: &str) -> Result<GitFileDiff, String> {
        files::git_diff_file_local(repo_path, rel_path)
    }

    fn git_diff_binary_file(
        &self,
        repo_path: &str,
        rel_path: &str,
        max_bytes: u64,
    ) -> Result<GitBinaryDiff, String> {
        files::git_diff_binary_file_local(repo_path, rel_path, max_bytes)
    }

    fn create_file(&self, path: &str) -> Result<(), String> {
        files::create_file_local(path)
    }

    fn create_dir(&self, path: &str) -> Result<(), String> {
        files::create_dir_local(path)
    }

    fn rename_path(&self, from: &str, to: &str) -> Result<(), String> {
        files::rename_path_local(from, to)
    }

    fn delete_path(&self, path: &str) -> Result<(), String> {
        files::delete_path_local(path)
    }

    fn git_stage(&self, repo_path: &str, path: &str) -> Result<(), String> {
        files::git_stage_local(repo_path, path)
    }

    fn git_unstage(&self, repo_path: &str, path: &str) -> Result<(), String> {
        files::git_unstage_local(repo_path, path)
    }

    fn git_discard(&self, repo_path: &str, path: &str) -> Result<(), String> {
        files::git_discard_local(repo_path, path)
    }

    fn git_commit(&self, repo_path: &str, message: &str) -> Result<String, String> {
        files::git_commit_local(repo_path, message)
    }
}

/// Deadline for one `yard-agent` request/response round trip (including the
/// initial ping handshake). A timed-out backend is marked closed instead of
/// blocking every later call on the same stuck pipe.
const AGENT_RPC_TIMEOUT: Duration = Duration::from_secs(10);

struct AgentIo {
    stdin: Box<dyn Write + Send>,
    lines: Receiver<Result<String, String>>,
}

/// Backend speaking line-delimited JSON-RPC to `yard-agent` over a dedicated
/// stdio channel (never multiplexed over PTY).
pub struct StdioAgentBackend {
    host: HostId,
    child: Mutex<Option<Child>>,
    io: Mutex<AgentIo>,
    next_id: AtomicU64,
    poisoned: std::sync::Arc<AtomicBool>,
}

impl StdioAgentBackend {
    /// Spawn a local `yard-agent` executable directly (useful for tests/WSL).
    pub fn spawn_command(host: HostId, mut cmd: Command) -> Result<Self, String> {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("failed to spawn yard-agent for `{}`: {e}", host.as_str()))?;
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("yard-agent stdin unavailable".to_owned());
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("yard-agent stdout unavailable".to_owned());
        };
        Self::from_io_with_child(host, stdout, stdin, Some(child))
    }

    /// Build a line-delimited JSON-RPC backend over an injected transport (for
    /// example a `russh` exec channel running `yard-agent`), performing the same
    /// `ping`/protocol handshake as [`Self::spawn_command`].
    pub fn from_io<R, W>(host: HostId, reader: R, writer: W) -> Result<Self, String>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        Self::from_io_with_child(host, reader, writer, None)
    }

    fn from_io_with_child<R, W>(
        host: HostId,
        reader: R,
        writer: W,
        child: Option<Child>,
    ) -> Result<Self, String>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        let (line_tx, line_rx) = mpsc::sync_channel::<Result<String, String>>(16);
        let poisoned = std::sync::Arc::new(AtomicBool::new(false));
        let reader_poisoned = std::sync::Arc::clone(&poisoned);
        let spawned = std::thread::Builder::new()
            .name("yard-agent-reader".into())
            .spawn(move || {
                let mut reader = BufReader::new(reader);
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) => {
                            reader_poisoned.store(true, Ordering::SeqCst);
                            let _ = line_tx.send(Err("yard-agent closed stdout".into()));
                            break;
                        }
                        Ok(_) => {
                            if line_tx.send(Ok(line)).is_err() {
                                reader_poisoned.store(true, Ordering::SeqCst);
                                break;
                            }
                        }
                        Err(err) => {
                            reader_poisoned.store(true, Ordering::SeqCst);
                            let _ = line_tx
                                .send(Err(format!("yard-agent read failed: {err}")));
                            break;
                        }
                    }
                }
            });
        if let Err(err) = spawned {
            if let Some(mut child) = child {
                let _ = child.kill();
                let _ = child.wait();
            }
            return Err(format!("failed to start yard-agent reader: {err}"));
        }
        let backend = Self {
            host,
            child: Mutex::new(child),
            io: Mutex::new(AgentIo {
                stdin: Box::new(writer),
                lines: line_rx,
            }),
            next_id: AtomicU64::new(1),
            poisoned,
        };
        let info = backend.ping()?;
        if info.protocol_version != AGENT_PROTOCOL_VERSION {
            return Err(format!(
                "yard-agent protocol mismatch: expected {AGENT_PROTOCOL_VERSION}, got {}",
                info.protocol_version
            ));
        }
        Ok(backend)
    }

    /// Whether this backend hit a transport/protocol error and must be
    /// reattached instead of reused.
    pub fn is_closed(&self) -> bool {
        self.poisoned.load(Ordering::SeqCst)
    }

    /// Mark the backend unusable and terminate its child process so a reader
    /// blocked on a half-open pipe unblocks and no zombie process is left.
    fn poison(&self) {
        self.poisoned.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.child.lock() {
            if let Some(mut child) = guard.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    fn ssh_command(ssh_target: &str, remote_cmd: &str) -> Command {
        #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
        let mut cmd = Command::new("ssh");
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let (dest, port) = yard_core::split_ssh_target(ssh_target);
        cmd.arg("-T").args([
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=5",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=4",
        ]);
        if let Some(port) = port {
            cmd.arg("-p").arg(port.to_string());
        }
        // `--` prevents a host beginning with `-` from being parsed as an option.
        cmd.arg("--").arg(dest).arg(remote_cmd);
        cmd
    }

    /// Connect to a remote host over a shell-agnostic SSH stdio pipe.
    ///
    /// Supports POSIX hosts (`sh`, `bash`, `zsh`, `fish`, Linux `nu`) and Windows
    /// OpenSSH hosts whose default shell is `cmd.exe`, `powershell.exe`, `pwsh.exe`,
    /// or `nu.exe` (Nushell). Caches the detected OS per target for 1-RTT reconnects.
    pub fn connect_ssh(
        host: HostId,
        ssh_target: &str,
        remote_agent_path: Option<&str>,
    ) -> Result<Self, String> {
        let custom = remote_agent_path.map(str::trim).filter(|s| !s.is_empty());
        if let Some(path) = custom {
            let cmd = if is_windows_remote_path(path) {
                windows_agent_launch_command(Some(path))
            } else {
                path.to_owned()
            };
            return Self::spawn_command(host, Self::ssh_command(ssh_target, &cmd));
        }

        let order = match remote_target_os(ssh_target) {
            Some(RemoteTargetOs::Windows) => [RemoteTargetOs::Windows, RemoteTargetOs::Posix],
            _ => [RemoteTargetOs::Posix, RemoteTargetOs::Windows],
        };

        let mut last_err = String::new();
        for os in order {
            let remote_cmd = match os {
                RemoteTargetOs::Posix => posix_default_agent_command().to_owned(),
                RemoteTargetOs::Windows => windows_agent_launch_command(None),
            };
            match Self::spawn_command(host.clone(), Self::ssh_command(ssh_target, &remote_cmd)) {
                Ok(backend) => {
                    set_remote_target_os(ssh_target, os);
                    return Ok(backend);
                }
                Err(err) => {
                    last_err = err;
                }
            }
        }
        Err(last_err)
    }

    fn call(&self, request: AgentRequest) -> Result<AgentResponse, String> {
        if self.is_closed() {
            return Err("yard-agent connection closed".into());
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let envelope = AgentEnvelope { id, request };
        let mut wire = serde_json::to_string(&envelope).map_err(|e| e.to_string())?;
        wire.push('\n');

        let mut io = self
            .io
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        // Re-check after acquiring the IO lock: a concurrent caller that timed
        // out while holding the lock already poisoned the backend, so queued
        // callers must fail fast instead of each waiting another full timeout.
        if self.is_closed() {
            return Err("yard-agent connection closed".into());
        }
        if let Err(err) = io
            .stdin
            .write_all(wire.as_bytes())
            .and_then(|_| io.stdin.flush())
        {
            drop(io);
            self.poison();
            return Err(format!("yard-agent write failed: {err}"));
        }

        let line = match io.lines.recv_timeout(AGENT_RPC_TIMEOUT) {
            Ok(Ok(line)) => line,
            Ok(Err(err)) => {
                drop(io);
                self.poison();
                return Err(err);
            }
            Err(RecvTimeoutError::Timeout) => {
                drop(io);
                self.poison();
                return Err(format!(
                    "yard-agent RPC timed out after {}s",
                    AGENT_RPC_TIMEOUT.as_secs()
                ));
            }
            Err(RecvTimeoutError::Disconnected) => {
                drop(io);
                self.poison();
                return Err("yard-agent connection closed".into());
            }
        };
        let reply: AgentReply = match serde_json::from_str(&line) {
            Ok(reply) => reply,
            Err(err) => {
                drop(io);
                self.poison();
                return Err(format!("bad yard-agent reply: {err}"));
            }
        };
        if reply.id != id {
            drop(io);
            if reply.id == 0 {
                // The agent rejected the request envelope before reading its
                // id; the stream is still aligned, so report the error without
                // poisoning the connection.
                return Err(reply
                    .result
                    .err()
                    .unwrap_or_else(|| "yard-agent rejected request".to_owned()));
            }
            self.poison();
            return Err(format!(
                "yard-agent reply id mismatch: expected {id}, got {}",
                reply.id
            ));
        }
        reply.result
    }

    /// Ask `yard-agent` for read-only transcript candidates for a terminal.
    pub fn transcript_match(
        &self,
        cwd: &str,
        app_hint: Option<&str>,
        pid_hint: Option<u32>,
        start_ts_ms: Option<u64>,
    ) -> Result<Vec<TranscriptCandidate>, String> {
        match self.call(AgentRequest::TranscriptMatch {
            cwd: cwd.to_owned(),
            app_hint: app_hint.map(str::to_owned),
            pid_hint,
            start_ts_ms,
        })? {
            AgentResponse::TranscriptCandidates { candidates } => Ok(candidates),
            other => Err(format!("unexpected response to transcript_match: {other:?}")),
        }
    }

    /// Incrementally tail a remote transcript file via `yard-agent`.
    pub fn transcript_tail(
        &self,
        path: &str,
        cursor: Option<&TranscriptCursor>,
        max_items: Option<usize>,
    ) -> Result<TranscriptTailResult, String> {
        match self.call(AgentRequest::TranscriptTail {
            path: path.to_owned(),
            cursor: cursor.cloned(),
            max_items,
        })? {
            AgentResponse::TranscriptTail(result) => Ok(result),
            other => Err(format!("unexpected response to transcript_tail: {other:?}")),
        }
    }
}

impl HostBackend for StdioAgentBackend {
    fn host_id(&self) -> &HostId {
        &self.host
    }

    fn ping(&self) -> Result<PingInfo, String> {
        match self.call(AgentRequest::Ping)? {
            AgentResponse::Pong(info) => Ok(info),
            other => Err(format!("unexpected response to ping: {other:?}")),
        }
    }

    fn list_dir(&self, path: &str) -> Result<Vec<DirEntry>, String> {
        match self.call(AgentRequest::ListDir {
            path: path.to_owned(),
        })? {
            AgentResponse::DirEntries { entries } => Ok(entries),
            other => Err(format!("unexpected response to list_dir: {other:?}")),
        }
    }

    fn list_drives(&self) -> Result<Vec<DriveEntry>, String> {
        match self.call(AgentRequest::ListDrives)? {
            AgentResponse::Drives { drives } => Ok(drives),
            other => Err(format!("unexpected response to list_drives: {other:?}")),
        }
    }

    fn read_file_meta(&self, path: &str) -> Result<FileContentMeta, String> {
        match self.call(AgentRequest::ReadFileMeta {
            path: path.to_owned(),
        })? {
            AgentResponse::FileMeta(meta) => Ok(meta),
            other => Err(format!("unexpected response to read_file_meta: {other:?}")),
        }
    }

    fn read_file_meta_with_encoding(
        &self,
        path: &str,
        encoding: Option<&str>,
    ) -> Result<FileContentMeta, String> {
        match self.call(AgentRequest::ReadFileMetaWithEncoding {
            path: path.to_owned(),
            encoding: encoding.map(str::to_owned),
        })? {
            AgentResponse::FileMeta(meta) => Ok(meta),
            other => Err(format!(
                "unexpected response to read_file_meta_with_encoding: {other:?}"
            )),
        }
    }

    fn read_file_bytes(&self, path: &str, max_bytes: u64) -> Result<FileBytesMeta, String> {
        match self.call(AgentRequest::ReadFileBytes {
            path: path.to_owned(),
            max_bytes,
        })? {
            AgentResponse::FileBytes(meta) => Ok(meta),
            other => Err(format!("unexpected response to read_file_bytes: {other:?}")),
        }
    }

    fn read_file_chunk(&self, path: &str, offset: u64, len: u64) -> Result<FileChunkMeta, String> {
        match self.call(AgentRequest::ReadFileChunk {
            path: path.to_owned(),
            offset,
            len,
        })? {
            AgentResponse::FileChunk(chunk) => Ok(chunk),
            other => Err(format!("unexpected response to read_file_chunk: {other:?}")),
        }
    }

    fn read_image_thumbnail(
        &self,
        path: &str,
        max_edge: u32,
    ) -> Result<yard_core::ImageThumbnailMeta, String> {
        match self.call(AgentRequest::ReadImageThumbnail {
            path: path.to_owned(),
            max_edge,
        })? {
            AgentResponse::ImageThumbnail(thumb) => Ok(thumb),
            other => Err(format!(
                "unexpected response to read_image_thumbnail: {other:?}"
            )),
        }
    }

    fn write_uploaded_file(
        &self,
        filename: &str,
        content_base64: &str,
    ) -> Result<yard_core::UploadedFileMeta, String> {
        match self.call(AgentRequest::WriteUploadedFile {
            filename: filename.to_owned(),
            content_base64: content_base64.to_owned(),
        })? {
            AgentResponse::UploadedFile(meta) => Ok(meta),
            other => Err(format!(
                "unexpected response to write_uploaded_file: {other:?}"
            )),
        }
    }

    fn write_file(
        &self,
        path: &str,
        content: &str,
        eol: &str,
        encoding: &str,
        bom: bool,
    ) -> Result<SaveFileResult, String> {
        match self.call(AgentRequest::WriteFile {
            path: path.to_owned(),
            content: content.to_owned(),
            eol: eol.to_owned(),
            encoding: encoding.to_owned(),
            bom,
        })? {
            AgentResponse::FileSaved(res) => Ok(res),
            other => Err(format!("unexpected response to write_file: {other:?}")),
        }
    }

    fn search(
        &self,
        root: &str,
        query: &str,
        case_sensitive: bool,
        use_regex: bool,
        include_glob: Option<&str>,
        max_results: Option<usize>,
    ) -> Result<SearchResponse, String> {
        match self.call(AgentRequest::Search {
            root: root.to_owned(),
            query: query.to_owned(),
            case_sensitive,
            use_regex,
            include_glob: include_glob.map(str::to_owned),
            max_results,
        })? {
            AgentResponse::SearchResults(res) => Ok(res),
            other => Err(format!("unexpected response to search: {other:?}")),
        }
    }

    fn git_status(&self, path: &str) -> Result<GitStatusInfo, String> {
        match self.call(AgentRequest::GitStatus {
            path: path.to_owned(),
        })? {
            AgentResponse::GitStatus(info) => Ok(info),
            other => Err(format!("unexpected response to git_status: {other:?}")),
        }
    }

    fn git_diff_file(&self, repo_path: &str, rel_path: &str) -> Result<GitFileDiff, String> {
        match self.call(AgentRequest::GitDiffFile {
            repo_path: repo_path.to_owned(),
            rel_path: rel_path.to_owned(),
        })? {
            AgentResponse::GitDiff(diff) => Ok(diff),
            other => Err(format!("unexpected response to git_diff_file: {other:?}")),
        }
    }

    fn git_diff_binary_file(
        &self,
        repo_path: &str,
        rel_path: &str,
        max_bytes: u64,
    ) -> Result<GitBinaryDiff, String> {
        match self.call(AgentRequest::GitBinaryDiffFile {
            repo_path: repo_path.to_owned(),
            rel_path: rel_path.to_owned(),
            max_bytes,
        })? {
            AgentResponse::GitBinaryDiff(diff) => Ok(diff),
            other => Err(format!(
                "unexpected response to git_diff_binary_file: {other:?}"
            )),
        }
    }

    fn create_file(&self, path: &str) -> Result<(), String> {
        match self.call(AgentRequest::CreateFile {
            path: path.to_owned(),
        })? {
            AgentResponse::Ack => Ok(()),
            other => Err(format!("unexpected response to create_file: {other:?}")),
        }
    }

    fn create_dir(&self, path: &str) -> Result<(), String> {
        match self.call(AgentRequest::CreateDir {
            path: path.to_owned(),
        })? {
            AgentResponse::Ack => Ok(()),
            other => Err(format!("unexpected response to create_dir: {other:?}")),
        }
    }

    fn rename_path(&self, from: &str, to: &str) -> Result<(), String> {
        match self.call(AgentRequest::RenamePath {
            from: from.to_owned(),
            to: to.to_owned(),
        })? {
            AgentResponse::Ack => Ok(()),
            other => Err(format!("unexpected response to rename_path: {other:?}")),
        }
    }

    fn delete_path(&self, path: &str) -> Result<(), String> {
        match self.call(AgentRequest::DeletePath {
            path: path.to_owned(),
        })? {
            AgentResponse::Ack => Ok(()),
            other => Err(format!("unexpected response to delete_path: {other:?}")),
        }
    }

    fn git_stage(&self, repo_path: &str, path: &str) -> Result<(), String> {
        match self.call(AgentRequest::GitStage {
            repo_path: repo_path.to_owned(),
            path: path.to_owned(),
        })? {
            AgentResponse::Ack => Ok(()),
            other => Err(format!("unexpected response to git_stage: {other:?}")),
        }
    }

    fn git_unstage(&self, repo_path: &str, path: &str) -> Result<(), String> {
        match self.call(AgentRequest::GitUnstage {
            repo_path: repo_path.to_owned(),
            path: path.to_owned(),
        })? {
            AgentResponse::Ack => Ok(()),
            other => Err(format!("unexpected response to git_unstage: {other:?}")),
        }
    }

    fn git_discard(&self, repo_path: &str, path: &str) -> Result<(), String> {
        match self.call(AgentRequest::GitDiscard {
            repo_path: repo_path.to_owned(),
            path: path.to_owned(),
        })? {
            AgentResponse::Ack => Ok(()),
            other => Err(format!("unexpected response to git_discard: {other:?}")),
        }
    }

    fn git_commit(&self, repo_path: &str, message: &str) -> Result<String, String> {
        match self.call(AgentRequest::GitCommit {
            repo_path: repo_path.to_owned(),
            message: message.to_owned(),
        })? {
            AgentResponse::Committed { hash } => Ok(hash),
            other => Err(format!("unexpected response to git_commit: {other:?}")),
        }
    }
}

impl Drop for StdioAgentBackend {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_backend_ping_and_list_dir() {
        let local = LocalBackend::new();
        assert!(local.host_id().is_local());
        let info = local.ping().expect("ping");
        assert_eq!(info.protocol_version, AGENT_PROTOCOL_VERSION);

        let entries = local.list_dir(".").expect("list_dir");
        assert!(!entries.is_empty());
        assert!(entries.iter().any(|e| e.name == "Cargo.toml"));
    }

    #[test]
    fn from_io_agent_handshake_and_ping() {
        use std::io::{BufRead, BufReader, Write};

        let (client_to_server_reader, client_to_server_writer) =
            std::io::pipe().expect("c2s pipe");
        let (server_to_client_reader, server_to_client_writer) =
            std::io::pipe().expect("s2c pipe");

        let server = std::thread::spawn(move || {
            let mut reader = BufReader::new(client_to_server_reader);
            let mut writer = server_to_client_writer;
            let mut line = String::new();
            loop {
                line.clear();
                let n = reader.read_line(&mut line).expect("read request");
                if n == 0 {
                    break;
                }
                let env: AgentEnvelope = serde_json::from_str(&line).expect("parse envelope");
                assert!(matches!(env.request, AgentRequest::Ping));
                let reply = AgentReply {
                    id: env.id,
                    result: Ok(AgentResponse::Pong(PingInfo {
                        protocol_version: AGENT_PROTOCOL_VERSION,
                        agent_version: "test".into(),
                        os: "linux".into(),
                        arch: "x86_64".into(),
                        hostname: Some("pipe".into()),
                        features: vec![
                yard_core::FEATURE_IMAGE_THUMBNAIL.to_owned(),
                yard_core::FEATURE_UPLOAD_BYTES.to_owned(),
            ],
                    })),
                };
                let wire = format!("{}\n", serde_json::to_string(&reply).unwrap());
                writer.write_all(wire.as_bytes()).expect("write reply");
                writer.flush().expect("flush reply");
            }
        });

        let backend = StdioAgentBackend::from_io(
            HostId::new("pipe"),
            server_to_client_reader,
            client_to_server_writer,
        )
        .expect("from_io handshake");
        let info = backend.ping().expect("ping over pipe");
        assert_eq!(info.hostname.as_deref(), Some("pipe"));
        drop(backend);
        server.join().expect("server thread");
    }

    #[test]
    fn from_io_marks_backend_closed_after_remote_exit() {
        use std::io::{BufRead, BufReader};

        let (client_to_server_reader, client_to_server_writer) =
            std::io::pipe().expect("c2s pipe");
        let (server_to_client_reader, server_to_client_writer) =
            std::io::pipe().expect("s2c pipe");

        let server = std::thread::spawn(move || {
            let mut reader = BufReader::new(client_to_server_reader);
            let mut writer = server_to_client_writer;
            let mut line = String::new();
            let n = reader.read_line(&mut line).expect("read handshake");
            assert!(n > 0);
            let env: AgentEnvelope = serde_json::from_str(&line).expect("parse envelope");
            let reply = AgentReply {
                id: env.id,
                result: Ok(AgentResponse::Pong(PingInfo {
                    protocol_version: AGENT_PROTOCOL_VERSION,
                    agent_version: "test".into(),
                    os: "linux".into(),
                    arch: "x86_64".into(),
                    hostname: Some("pipe".into()),
                    features: vec![
                yard_core::FEATURE_IMAGE_THUMBNAIL.to_owned(),
                yard_core::FEATURE_UPLOAD_BYTES.to_owned(),
            ],
                })),
            };
            writing_reply(&mut writer, &reply);
            // Return: both pipe ends close, simulating yard-agent exiting.
        });

        let backend = StdioAgentBackend::from_io(
            HostId::new("pipe"),
            server_to_client_reader,
            client_to_server_writer,
        )
        .expect("from_io handshake");
        server.join().expect("server thread");
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !backend.is_closed() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(backend.ping().is_err());
        assert!(backend.is_closed());
    }

    fn writing_reply(writer: &mut impl Write, reply: &AgentReply) {
        let wire = format!("{}\n", serde_json::to_string(reply).unwrap());
        writer.write_all(wire.as_bytes()).expect("write reply");
        writer.flush().expect("flush reply");
    }

    #[test]
    fn ps_encoded_command_is_shell_safe() {
        let cmd = windows_agent_launch_command(Some(r"C:\Users\John Doe\neo'yard\yard-agent.exe"));
        assert!(cmd.starts_with("powershell -NoProfile -NonInteractive -EncodedCommand "));
        let b64 = cmd.rsplit(' ').next().unwrap();
        assert!(!b64.is_empty());
        assert!(
            b64.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'=')
        );
        assert!(is_windows_remote_path(r"C:\tools\yard-agent.exe"));
        assert!(is_windows_remote_path(r"\\server\share\yard-agent.exe"));
        assert!(is_windows_remote_path("yard-agent.exe"));
        assert!(!is_windows_remote_path("/home/user/.local/share/neo-yard/yard-agent"));
        assert!(!is_windows_remote_path("~/.local/share/neo-yard/yard-agent"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_remote_commands_work_across_cmd_ps_pwsh_and_nu() {
        let exe = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("target")
            .join("release")
            .join("yard-agent.exe");
        if !exe.is_file() {
            eprintln!("skipping shell matrix test: build release yard-agent.exe first");
            return;
        }
        let orig_bytes = std::fs::read(&exe).expect("read yard-agent.exe");
        let tmp_dir = std::env::temp_dir().join(format!(
            "neo-yard shell test {}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let cn_file = tmp_dir.join("中文测试.txt");
        std::fs::write(&cn_file, "你好 Neo Yard\r\n").unwrap();

        let probe_cmd = windows_probe_command();
        let shells: [(&str, &[&str]); 4] = [
            ("cmd.exe", &["/C"]),
            ("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command"]),
            ("pwsh.exe", &["-NoProfile", "-NonInteractive", "-Command"]),
            ("nu.exe", &["-c"]),
        ];

        for (shell, prefix) in shells {
            // Skip shells not present on this machine.
            if Command::new(shell).arg("--version").output().is_err()
                && Command::new(shell).arg("/?").output().is_err()
            {
                eprintln!("shell not installed, skipping: {shell}");
                continue;
            }
            // 1. OS probe
            let out = Command::new(shell)
                .args(prefix)
                .arg(&probe_cmd)
                .output()
                .unwrap_or_else(|e| panic!("{shell} probe spawn failed: {e}"));
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success() && stdout.to_ascii_uppercase().contains("WINDOWS"),
                "{shell} probe failed: status={} stdout={stdout:?} stderr={}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            );

            // 2. Atomic binary upload (path contains spaces!)
            let dest = tmp_dir.join(format!("bin {shell}")).join("yard-agent.exe");
            let deploy_cmd = windows_deploy_command(Some(&dest.to_string_lossy()), orig_bytes.len());
            let mut up = Command::new(shell)
                .args(prefix)
                .arg(&deploy_cmd)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap_or_else(|e| panic!("{shell} deploy spawn failed: {e}"));
            up.stdin.take().unwrap().write_all(&orig_bytes).unwrap();
            let up_out = up.wait_with_output().unwrap();
            assert!(
                up_out.status.success(),
                "{shell} deploy failed: stderr={}",
                String::from_utf8_lossy(&up_out.stderr)
            );
            let uploaded = std::fs::read(&dest).expect("read uploaded binary");
            assert_eq!(
                uploaded.len(),
                orig_bytes.len(),
                "{shell} uploaded size mismatch"
            );
            assert_eq!(
                uploaded, orig_bytes,
                "{shell} uploaded bytes corrupted!"
            );

            // 3. Launch yard-agent via encoded command & verify ping + UTF-8 Chinese filename + file read
            let launch_cmd = windows_agent_launch_command(Some(&dest.to_string_lossy()));
            let mut c = Command::new(shell);
            c.args(prefix).arg(&launch_cmd);
            let backend = StdioAgentBackend::spawn_command(HostId::new(shell.to_owned()), c)
                .unwrap_or_else(|e| panic!("{shell} agent handshake failed: {e}"));
            let info = backend.ping().unwrap();
            assert_eq!(info.os, "windows", "{shell} unexpected os");
            assert_eq!(info.protocol_version, AGENT_PROTOCOL_VERSION);
            let entries = backend.list_dir(&tmp_dir.to_string_lossy()).unwrap();
            assert!(
                entries.iter().any(|e| e.name == "中文测试.txt"),
                "{shell} UTF-8 filename missing: {entries:?}"
            );
            let meta = backend.read_file_meta(&cn_file.to_string_lossy()).unwrap();
            assert_eq!(meta.content, "你好 Neo Yard\n");
            assert_eq!(meta.eol, "CRLF");
            drop(backend);
        }

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
