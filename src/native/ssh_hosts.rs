//! Local SSH host discovery (`~/.ssh/config` + `~/.ssh/known_hosts`) plus
//! password bootstrap and `herdr-core` machine registration for hosts that
//! were never added to `hc` beforehand.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// One SSH host discovered on this machine, ready to be selected in the
/// Add Project / SSH modal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalSshHost {
    /// Stable picker / machine name (`devbox`, `10.0.0.10`, ...).
    pub name: String,
    /// Canonical SSH target `[user@]host[:port]` or an `~/.ssh/config` alias.
    pub target: String,
    /// Human-readable `user@host:port` detail.
    pub detail: String,
    /// `"config"` or `"known_hosts"`.
    pub source: &'static str,
}

fn ssh_dir() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)?;
    Some(home.join(".ssh"))
}

/// `~/.ssh/config` aliases first, then hosts from `~/.ssh/known_hosts` that
/// were connected before (newest first, common public git hosts skipped).
pub fn discover_local_ssh_hosts() -> Vec<LocalSshHost> {
    let Some(dir) = ssh_dir() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut used_names: HashSet<String> = HashSet::new();
    let mut known_hosts: HashSet<String> = HashSet::new();

    if let Ok(text) = std::fs::read_to_string(dir.join("config")) {
        for host in parse_ssh_config(&text) {
            let key = host.name.to_ascii_lowercase();
            if !used_names.insert(key) {
                continue;
            }
            // Also remember the resolved host (`user@10.0.0.10` -> `10.0.0.10`)
            // so `known_hosts` does not list the same machine twice.
            let resolved = host
                .detail
                .rsplit('@')
                .next()
                .unwrap_or(&host.detail)
                .to_ascii_lowercase();
            if !resolved.is_empty() {
                known_hosts.insert(resolved);
            }
            out.push(host);
        }
    }

    if let Ok(text) = std::fs::read_to_string(dir.join("known_hosts")) {
        for host in parse_known_hosts(&text) {
            let lower = host.name.to_ascii_lowercase();
            if known_hosts.contains(&lower) || !used_names.insert(lower) {
                continue;
            }
            out.push(host);
        }
    }
    out
}

struct ConfigHost {
    aliases: Vec<String>,
    hostname: Option<String>,
    user: Option<String>,
    port: Option<u16>,
}

impl ConfigHost {
    fn into_local(self) -> LocalSshHost {
        let alias = self.aliases.first().cloned().unwrap_or_default();
        let target = alias.clone();
        let detail = match (self.user.as_deref(), self.hostname.as_deref()) {
            (_, Some(host)) => {
                let user = self.user.as_deref().map(|u| format!("{u}@")).unwrap_or_default();
                match self.port {
                    Some(p) if p != 22 => format!("{user}{host}:{p}"),
                    _ => format!("{user}{host}"),
                }
            }
            _ => alias.clone(),
        };
        LocalSshHost {
            name: alias,
            target,
            detail,
            source: "config",
        }
    }
}

fn directive(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let idx = line.find(|c: char| c.is_whitespace() || c == '=')?;
    let key = &line[..idx];
    let value = line[idx..].trim_start_matches(|c: char| c.is_whitespace() || c == '=');
    Some((key, value.trim()))
}

fn parse_ssh_config(text: &str) -> Vec<LocalSshHost> {
    let base = ssh_dir().unwrap_or_default();
    let expanded = expand_ssh_includes(text, &base, 0);
    let mut out = Vec::new();
    let mut cur: Option<ConfigHost> = None;
    let flush = |cur: &mut Option<ConfigHost>, out: &mut Vec<LocalSshHost>| {
        let Some(host) = cur.take() else { return };
        // Emit one picker entry per non-wildcard alias (`Host a b`).
        for alias in host.aliases {
            let mut one = ConfigHost {
                aliases: vec![alias],
                hostname: host.hostname.clone(),
                user: host.user.clone(),
                port: host.port,
            };
            let _ = &mut one;
            out.push(one.into_local());
        }
    };
    for line in expanded.lines() {
        let Some((key, value)) = directive(line) else {
            continue;
        };
        match key.to_ascii_lowercase().as_str() {
            "host" => {
                flush(&mut cur, &mut out);
                let aliases: Vec<String> = value
                    .split_whitespace()
                    .filter(|a| {
                        !a.is_empty()
                            && !a.starts_with('!')
                            && !a.contains('*')
                            && !a.contains('?')
                    })
                    .map(str::to_owned)
                    .collect();
                cur = Some(ConfigHost {
                    aliases,
                    hostname: None,
                    user: None,
                    port: None,
                });
            }
            // A Match block ends the previous Host section; its options must
            // not leak into the preceding host.
            "match" => {
                flush(&mut cur, &mut out);
                cur = None;
            }
            "hostname" => {
                if let Some(h) = cur.as_mut() {
                    h.hostname = Some(value.to_owned());
                }
            }
            "user" => {
                if let Some(h) = cur.as_mut() {
                    h.user = Some(value.to_owned());
                }
            }
            "port" => {
                if let Some(h) = cur.as_mut() {
                    h.port = value.parse::<u16>().ok();
                }
            }
            _ => {}
        }
    }
    flush(&mut cur, &mut out);
    out
}

/// Expand `Include` directives in an ssh_config stream (recursively, with a
/// depth cap). Supports `~`, relative paths (resolved against the including
/// file's directory), whitespace-separated patterns, and simple `*`/`?` globs.
fn expand_ssh_includes(text: &str, base_dir: &Path, depth: usize) -> String {
    if depth > 8 {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let Some((key, value)) = directive(line) else {
            out.push_str(line);
            out.push('\n');
            continue;
        };
        if key.eq_ignore_ascii_case("include") {
            for pattern in value.split_whitespace() {
                for path in expand_ssh_include_pattern(pattern, base_dir) {
                    if let Ok(included) = std::fs::read_to_string(&path) {
                        let next_base = path.parent().unwrap_or(base_dir);
                        out.push_str(&expand_ssh_includes(&included, next_base, depth + 1));
                        if !out.ends_with('\n') {
                            out.push('\n');
                        }
                    }
                }
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn expand_ssh_include_pattern(pattern: &str, base_dir: &Path) -> Vec<PathBuf> {
    let expanded = if let Some(rest) = pattern.strip_prefix("~/") {
        ssh_dir()
            .map(|dir| dir.join(rest))
            .unwrap_or_else(|| PathBuf::from(pattern))
    } else if Path::new(pattern).is_absolute() {
        PathBuf::from(pattern)
    } else {
        base_dir.join(pattern)
    };
    let raw = expanded.to_string_lossy().into_owned();
    if !raw.contains('*') && !raw.contains('?') {
        return vec![expanded];
    }
    let dir = expanded.parent().unwrap_or(base_dir);
    let file_pat = expanded
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut matches: Vec<PathBuf> = rd
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .map(|name| glob_match(&file_pat, &name.to_string_lossy()))
                .unwrap_or(false)
        })
        .collect();
    matches.sort();
    matches
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = Some(pi);
            pi += 1;
            mark = ti;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

const PUBLIC_HOST_SKIP: &[&str] = &[
    "github.com",
    "ssh.github.com",
    "gitlab.com",
    "bitbucket.org",
    "gitee.com",
    "codeberg.org",
];

fn parse_known_hosts(text: &str) -> Vec<LocalSshHost> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    // Newest connections tend to be appended at the end; show them first.
    for line in text.lines().rev() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(token) = line.split_whitespace().next() else {
            continue;
        };
        // Marker lines (`@cert-authority`, `@revoked`) are not host entries;
        // hashed entries (`|1|...`) cannot be listed.
        if token.starts_with('|') || token.starts_with('@') {
            continue;
        }
        for host in token.split(',') {
            let host = host.trim();
            if host.is_empty()
                || host.starts_with('!')
                || host.contains('*')
                || host.contains('?')
            {
                continue;
            }
            let (hostname, port) = if let Some(rest) = host.strip_prefix('[') {
                let Some((h, tail)) = rest.split_once(']') else {
                    continue;
                };
                let port = tail
                    .strip_prefix(':')
                    .and_then(|p| p.parse::<u16>().ok())
                    .unwrap_or(22);
                (h.to_owned(), port)
            } else {
                (host.to_owned(), 22)
            };
            let lower = hostname.to_ascii_lowercase();
            if PUBLIC_HOST_SKIP.contains(&lower.as_str()) {
                continue;
            }
            let id = if port == 22 {
                lower.clone()
            } else {
                format!("{lower}:{port}")
            };
            if !seen.insert(id) {
                continue;
            }
            let bracketed = if hostname.contains(':') {
                format!("[{hostname}]")
            } else {
                hostname.clone()
            };
            let name = if port == 22 {
                hostname.clone()
            } else {
                format!("{bracketed}:{port}")
            };
            let target = if port == 22 {
                hostname.clone()
            } else {
                format!("{bracketed}:{port}")
            };
            let detail = if port == 22 {
                hostname.clone()
            } else {
                format!("{bracketed}:{port}")
            };
            out.push(LocalSshHost {
                name,
                target,
                detail,
                source: "known_hosts",
            });
        }
    }
    out
}

/// `[user@]host[:port]` for typed fields; defaults to port 22 and omits it
/// from the target, leaving the username empty when not given.
pub fn compose_ssh_target(host: &str, port: &str, user: &str) -> String {
    let host = host.trim();
    if host.is_empty() {
        return String::new();
    }
    let user = user.trim();
    let dest = if user.is_empty() {
        host.to_owned()
    } else if host.contains('@') {
        host.to_owned()
    } else if host.starts_with('[') {
        format!("{user}@{}", host)
    } else {
        format!("{user}@{host}")
    };
    let port = port.trim();
    if port.is_empty() || port == "22" {
        dest
    } else {
        // `user@host` or bare host: bracket an IPv6 literal before appending
        // the port (`user@[2001:db8::1]:2222`), leave existing brackets alone.
        let (user, host) = match dest.rsplit_once('@') {
            Some((u, h)) => (Some(u), h),
            None => (None, dest.as_str()),
        };
        let host = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]")
        } else {
            host.to_owned()
        };
        match user {
            Some(u) => format!("{u}@{host}:{port}"),
            None => format!("{host}:{port}"),
        }
    }
}

/// Default `herdr-core` machine name for a typed SSH target: host part with
/// optional `:port` for non-default ports (no `user@`).
pub fn machine_name_for_host(host: &str, port: &str) -> String {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let port = port.trim();
    if port.is_empty() || port == "22" {
        host.to_owned()
    } else if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

static SSH_TARGETS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

fn target_overrides() -> &'static Mutex<HashMap<String, String>> {
    SSH_TARGETS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Remembers the SSH target used for a machine name, so projects opened right
/// after registration resolve the right `user@host:port` even before
/// `herdr-core`'s machine list refresh lands in the UI.
pub fn remember_ssh_target(name: &str, target: &str) {
    if let Ok(mut map) = target_overrides().lock() {
        map.insert(name.to_owned(), target.to_owned());
    }
}

pub fn remembered_ssh_target(name: &str) -> Option<String> {
    target_overrides()
        .lock()
        .ok()
        .and_then(|map| map.get(name).cloned())
}

fn windowless(cmd: &mut Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
}

fn ssh_with_password(
    target: &str,
    remote_cmd: &str,
    askpass: &Path,
) -> Result<std::process::Output, String> {
    let (dest, port) = yard_core::split_ssh_target(target);
    let mut cmd = Command::new("ssh");
    windowless(&mut cmd);
    cmd.arg("-T").args([
        "-o",
        "StrictHostKeyChecking=accept-new",
        "-o",
        "PreferredAuthentications=password,keyboard-interactive",
        "-o",
        "NumberOfPasswordPrompts=1",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=4",
    ]);
    if let Some(port) = port {
        cmd.arg("-p").arg(port.to_string());
    }
    cmd.arg("--").arg(dest)
        .arg(remote_cmd)
        .env("SSH_ASKPASS", askpass)
        .env("SSH_ASKPASS_REQUIRE", "force")
        // OpenSSH < 8.4 ignores `SSH_ASKPASS_REQUIRE=force` and only uses
        // askpass when DISPLAY is set; a dummy non-empty value keeps both old
        // and new OpenSSH on the askpass path.
        .env("DISPLAY", "neo-yard:0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd.output().map_err(|e| format!("ssh spawn failed: {e}"))
}

fn key_auth_works(target: &str) -> bool {
    let Ok(out) = crate::native::deploy::ssh_cmd_for(target)
        .arg("echo neo-yard-ok")
        .stdin(Stdio::null())
        .output()
    else {
        return false;
    };
    out.status.success() && String::from_utf8_lossy(&out.stdout).contains("neo-yard-ok")
}

fn sanitize_pubkey(raw: &str) -> Option<String> {
    let mut parts = raw.split_whitespace();
    let kind = parts.next()?;
    let key = parts.next()?;
    let valid_kind = kind.starts_with("ssh-")
        || kind.starts_with("ecdsa-sha2-")
        || kind.starts_with("sk-");
    let valid_key = key.len() >= 32
        && key.len() <= 4096
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
    if !valid_kind || !valid_key {
        return None;
    }
    Some(format!("{kind} {key} neo-yard"))
}

fn load_or_create_pubkey() -> Result<String, String> {
    let dir = ssh_dir().ok_or_else(|| "cannot find user home for ~/.ssh".to_owned())?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    for name in ["id_ed25519.pub", "id_rsa.pub"] {
        let path = dir.join(name);
        if let Ok(raw) = std::fs::read_to_string(&path)
            && let Some(key) = sanitize_pubkey(&raw)
        {
            return Ok(key);
        }
    }
    let key_path = dir.join("id_ed25519");
    let mut cmd = Command::new("ssh-keygen");
    windowless(&mut cmd);
    let out = cmd
        .args(["-t", "ed25519", "-N", "", "-C", "neo-yard", "-f"])
        .arg(&key_path)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("ssh-keygen spawn failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "ssh-keygen failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let raw = std::fs::read_to_string(key_path.with_extension("pub"))
        .map_err(|e| format!("read generated public key: {e}"))?;
    sanitize_pubkey(&raw).ok_or_else(|| "generated public key is empty".to_owned())
}

fn base64_utf16le(text: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = text
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        out.push(TABLE[(b[0] >> 2) as usize] as char);
        out.push(TABLE[(((b[0] & 0x03) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(((b[1] & 0x0f) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(b[2] & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Installs the local SSH public key on `target` using `password` (via
/// OpenSSH's `SSH_ASKPASS`), so every later non-interactive `ssh` — yard-agent,
/// deploy, `hc machine add`, terminals — works with key auth. The password is
/// only kept for this call in a temporary file that is deleted right after.
pub fn ensure_ssh_key_auth(target: &str, password: &str) -> Result<(), String> {
    let target = target.trim();
    if target.is_empty() || password.is_empty() {
        return Ok(());
    }
    if key_auth_works(target) {
        return Ok(());
    }
    let pubkey = load_or_create_pubkey()?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "neo-yard-askpass-{}-{stamp}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).map_err(|e| format!("create askpass dir: {e}"))?;
    let _guard = TempDir(dir.clone());
    let askpass = if cfg!(windows) {
        let path = dir.join("askpass.cmd");
        std::fs::write(&path, "@type \"%~dp0pass.txt\"\r\n").map_err(|e| e.to_string())?;
        path
    } else {
        // Unix OpenSSH execs SSH_ASKPASS directly: it must be an executable
        // shell script with a shebang, not a `.cmd` file.
        let path = dir.join("askpass.sh");
        std::fs::write(&path, "#!/bin/sh\nexec cat \"$(dirname \"$0\")/pass.txt\"\n")
            .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
        }
        path
    };
    let mut pass_bytes = password.as_bytes().to_vec();
    pass_bytes.extend_from_slice(b"\r\n");
    let pass_path = dir.join("pass.txt");
    std::fs::write(&pass_path, &pass_bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&pass_path, std::fs::Permissions::from_mode(0o600));
    }

    let posix = format!(
        "sh -c 'umask 077; mkdir -p \"$HOME/.ssh\" && chmod 700 \"$HOME/.ssh\" && (grep -qF \"{pubkey}\" \"$HOME/.ssh/authorized_keys\" 2>/dev/null || printf \"%s\\n\" \"{pubkey}\" >> \"$HOME/.ssh/authorized_keys\") && chmod 600 \"$HOME/.ssh/authorized_keys\" && echo neo-yard-ok'"
    );
    let first = ssh_with_password(target, &posix, &askpass)?;
    if !(first.status.success() && String::from_utf8_lossy(&first.stdout).contains("neo-yard-ok"))
    {
        let err = String::from_utf8_lossy(&first.stderr).trim().to_owned();
        let denied = err.contains("Permission denied")
            || err.contains("Authentication failed")
            || err.contains("too many authentication failures");
        if denied {
            return Err(format!("SSH 认证失败: {err}"));
        }
        // Windows OpenSSH remotes run cmd/powershell as their default shell.
        // Administrator accounts authenticate against
        // `%ProgramData%\ssh\administrators_authorized_keys` (created here
        // when missing, with the SYSTEM/Administrators-only ACL sshd requires).
        let script = format!(
            "$ErrorActionPreference='Stop';$k='{pubkey}';$d=Join-Path $env:USERPROFILE '.ssh';New-Item -ItemType Directory -Force -Path $d|Out-Null;$f=Join-Path $d 'authorized_keys';$lines=@();if(Test-Path -LiteralPath $f){{$lines=@(Get-Content -LiteralPath $f)}};if(-not($lines|Where-Object{{$_.Trim() -eq $k}})){{Add-Content -LiteralPath $f -Value $k}};$isAdmin=([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator);if($isAdmin){{$sd=Join-Path $env:ProgramData 'ssh';New-Item -ItemType Directory -Force -Path $sd|Out-Null;$adm=Join-Path $sd 'administrators_authorized_keys';$al=@();if(Test-Path -LiteralPath $adm){{$al=@(Get-Content -LiteralPath $adm)}};if(-not($al|Where-Object{{$_.Trim() -eq $k}})){{Add-Content -LiteralPath $adm -Value $k}};icacls $adm /inheritance:r /grant '*S-1-5-18:(F)' /grant '*S-1-5-32-544:(F)'|Out-Null}};Write-Output 'neo-yard-ok'"
        );
        let cmd = format!(
            "powershell.exe -NoProfile -NonInteractive -EncodedCommand {}",
            base64_utf16le(&script)
        );
        let second = ssh_with_password(target, &cmd, &askpass)?;
        if !(second.status.success()
            && String::from_utf8_lossy(&second.stdout).contains("neo-yard-ok"))
        {
            let err2 = String::from_utf8_lossy(&second.stderr).trim().to_owned();
            return Err(format!(
                "密码登录成功但安装公钥失败: {}",
                if err2.is_empty() { err } else { err2 }
            ));
        }
    }
    if key_auth_works(target) {
        return Ok(());
    }
    Err("已写入公钥但密钥登录验证失败（Windows 管理员账号可能需要写入 administrators_authorized_keys）".to_owned())
}

/// Registers `target` in the local `herdr-core` as machine `name` (running
/// `hc machine add <target> --name <name> --install --json`), installing the
/// remote `hc` when missing. Existing machines with the same name are kept.
pub fn register_hc_machine(name: &str, target: &str) -> Result<(), String> {
    let name = name.trim();
    let target = target.trim();
    if name.is_empty() || target.is_empty() {
        return Err("empty machine name/target".to_owned());
    }
    remember_ssh_target(name, target);
    let Some(bin) = crate::native::deploy::ensure_local_herdr_core() else {
        return Err("未找到本地 herdr-core (hc)".to_owned());
    };
    let mut ls = Command::new(&bin);
    windowless(&mut ls);
    if let Ok(out) = ls.args(["machine", "ls", "--json"]).output()
        && let Ok(value) = serde_json::from_slice::<serde_json::Value>(&out.stdout)
    {
        let machines = value
            .get("machines")
            .and_then(|v| v.as_array())
            .or_else(|| value.as_array());
        for machine in machines.into_iter().flatten() {
            let (existing_name, existing_target) = if let Some(name) = machine.as_str() {
                (name, name)
            } else {
                (
                    machine.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                    machine.get("target").and_then(|v| v.as_str()).unwrap_or(""),
                )
            };
            if existing_name.eq_ignore_ascii_case(name)
                || (!existing_target.is_empty() && existing_target == target)
            {
                if !existing_name.is_empty() {
                    remember_ssh_target(existing_name, target);
                    if existing_name != name {
                        remember_ssh_target(name, target);
                    }
                }
                return Ok(());
            }
        }
    }
    let mut add = Command::new(&bin);
    windowless(&mut add);
    let out = add
        .args(["machine", "add", target, "--name", name, "--install", "--json"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("run `hc machine add`: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let msg = if !stderr.is_empty() { stderr } else { stdout };
        let lower = msg.to_ascii_lowercase();
        if lower.contains("already exist") || lower.contains("exists") {
            Ok(())
        } else {
            Err(format!("hc machine add 失败: {msg}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_config_aliases_with_details() {
        let cfg = r#"
Host devbox
  HostName 10.0.0.10
  User alice
  Port 22
  IdentityFile ~/.ssh/id_ed25519

Host nas
  HostName frp.example.com
  Port 27933
  User root

Host *
  ServerAliveInterval 30

Host remote-cf remote.example.com
  HostName remote.example.com
  User dev
"#;
        let hosts = parse_ssh_config(cfg);
        // Multi-alias `Host remote-cf remote.example.com` yields one picker
        // entry per alias instead of dropping the second alias.
        assert_eq!(hosts.len(), 4);
        assert_eq!(hosts[0].name, "devbox");
        assert_eq!(hosts[0].target, "devbox");
        assert_eq!(hosts[0].detail, "alice@10.0.0.10");
        assert_eq!(hosts[1].detail, "root@frp.example.com:27933");
        assert_eq!(hosts[2].name, "remote-cf");
        assert_eq!(hosts[2].detail, "dev@remote.example.com");
        assert_eq!(hosts[3].name, "remote.example.com");
        assert_eq!(hosts[3].detail, "dev@remote.example.com");
    }

    #[test]
    fn match_block_does_not_leak_into_previous_host() {
        let cfg = "Host a\n  HostName 10.0.0.1\n  User alice\nMatch exec true\n  HostName 10.0.0.9\n  User mallory\n";
        let hosts = parse_ssh_config(cfg);
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].name, "a");
        assert_eq!(hosts[0].detail, "alice@10.0.0.1");
    }

    #[test]
    fn known_hosts_skips_markers_negation_and_brackets_ipv6_port() {
        let known = "\
@cert-authority *.example.com ssh-ed25519 AAAA
@revoked 10.0.0.9 ssh-ed25519 AAAA
!bad.example.com,10.0.0.8 ssh-ed25519 AAAA
[2001:db8::1]:2222 ssh-ed25519 AAAA
";
        let hosts = parse_known_hosts(known);
        assert_eq!(hosts.len(), 2);
        assert_eq!(hosts[0].name, "[2001:db8::1]:2222");
        assert_eq!(hosts[1].name, "10.0.0.8");
    }

    #[test]
    fn known_hosts_skips_hashed_and_public_hosts_and_splits_ports() {
        let known = "\
|1|abc|def ssh-ed25519 AAAA
github.com ssh-ed25519 AAAA
10.0.0.5 ssh-ed25519 AAAA
[10.0.0.7]:2222 ssh-ed25519 AAAA
10.0.0.5 ssh-rsa BBBB
";
        let hosts = parse_known_hosts(known);
        assert_eq!(hosts.len(), 2);
        // Newest entries (bottom of known_hosts) come first.
        assert_eq!(hosts[0].name, "10.0.0.5");
        assert_eq!(hosts[1].name, "10.0.0.7:2222");
        assert_eq!(hosts[1].target, "10.0.0.7:2222");
    }

    #[test]
    fn composes_target_and_machine_name() {
        assert_eq!(compose_ssh_target("10.0.0.7", "2222", "can"), "can@10.0.0.7:2222");
        assert_eq!(compose_ssh_target("10.0.0.7", "22", ""), "10.0.0.7");
        assert_eq!(machine_name_for_host("10.0.0.7", "2222"), "10.0.0.7:2222");
        assert_eq!(machine_name_for_host("can@10.0.0.7", "22"), "10.0.0.7");
    }
}
