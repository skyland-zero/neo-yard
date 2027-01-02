//! Multi-platform `yard-agent` binary discovery, OS/shell detection, atomic SSH deployment, and probe.

use serde_json::{Value as JsonValue, json};
use yard_backend::{HostBackend, StdioAgentBackend};
use yard_core::HostId;

use crate::native::remote;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteAgentSpec {
    LinuxX86_64,
    WindowsX86_64,
}

impl RemoteAgentSpec {
    pub fn target_os(self) -> yard_backend::RemoteTargetOs {
        match self {
            Self::LinuxX86_64 => yard_backend::RemoteTargetOs::Posix,
            Self::WindowsX86_64 => yard_backend::RemoteTargetOs::Windows,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LinuxX86_64 => "linux-x86_64",
            Self::WindowsX86_64 => "windows-x86_64",
        }
    }
}

pub fn silent_ssh_cmd() -> std::process::Command {
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut cmd = std::process::Command::new("ssh");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.args([
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=5",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=4",
    ]);
    cmd
}

/// [`silent_ssh_cmd`] with canonical `[user@]host[:port]` resolved into
/// OpenSSH's `-p` argument (OpenSSH itself does not parse `host:port`).
pub fn ssh_cmd_for(target: &str) -> std::process::Command {
    let mut cmd = silent_ssh_cmd();
    let (dest, port) = yard_core::split_ssh_target(target);
    if let Some(port) = port {
        cmd.arg("-p").arg(port.to_string());
    }
    // `--` prevents a host starting with `-` from being parsed as an option.
    cmd.arg("--").arg(dest);
    cmd
}

fn scp_cmd_for(target: &str, local: &std::path::Path, remote: &str) -> std::process::Command {
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut cmd = std::process::Command::new("scp");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.args([
        "-q",
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=5",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=4",
    ]);
    let (dest, port) = yard_core::split_ssh_target(target);
    if let Some(port) = port {
        cmd.arg("-P").arg(port.to_string());
    }
    // `split_ssh_target` keeps IPv6 literals bracketed when they came in that
    // form; a bare IPv6 literal must be bracketed for scp's host:path syntax.
    let dest = if dest.contains(':')
        && !dest
            .rsplit_once('@')
            .map_or(dest.as_str(), |(_, host)| host)
            .starts_with('[')
    {
        match dest.rsplit_once('@') {
            Some((user, host)) => format!("{user}@[{host}]"),
            None => format!("[{dest}]"),
        }
    } else {
        dest
    };
    // Stage paths never contain spaces (callers use %ProgramData%); still pass
    // `--` so neither argument can be parsed as an scp option.
    cmd.arg("--")
        .arg(local)
        .arg(format!("{dest}:{remote}"));
    cmd
}

fn ps_remote_output(target: &str, script: &str) -> Result<String, String> {
    let cmd = yard_backend::ps_encoded_remote_command(script);
    let out = ssh_cmd_for(target)
        .arg(&cmd)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("ssh spawn failed: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(format!("remote command failed: {err}"));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .trim()
        .trim_start_matches('\u{feff}')
        .trim()
        .to_owned())
}

/// Uploads `bytes` to a Windows OpenSSH host with `scp` instead of piping them
/// through a remote PowerShell script's stdin (Console stream reads stall on
/// binary input over sshd). Returns the normalized remote path.
fn scp_upload_windows(
    target: &str,
    bytes: &[u8],
    resolve_remote_path: &str,
) -> Result<String, String> {
    let remote = ps_remote_output(target, resolve_remote_path)?;
    if remote.is_empty() {
        return Err("could not resolve remote upload path".to_owned());
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let local = std::env::temp_dir().join(format!(
        "neo-yard-upload-{}-{stamp}",
        std::process::id()
    ));
    std::fs::write(&local, bytes).map_err(|e| format!("write temp upload: {e}"))?;
    let status = scp_cmd_for(target, &local, &remote).status();
    let _ = std::fs::remove_file(&local);
    match status {
        Ok(s) if s.success() => Ok(remote),
        Ok(s) => Err(format!("scp upload failed ({s})")),
        Err(e) => Err(format!("scp spawn failed: {e}")),
    }
}

pub fn find_agent_binary(spec: RemoteAgentSpec) -> Option<std::path::PathBuf> {
    let mut candidates = Vec::new();
    let bundled_name = match spec {
        RemoteAgentSpec::LinuxX86_64 => "yard-agent-linux-x86_64",
        RemoteAgentSpec::WindowsX86_64 => "yard-agent-windows-x86_64.exe",
    };
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        // Packaged layout (nsh.json `windows.assets`: agents land in `nsh/assets/agents`,
        // where NSH's updater replaces them together with the rest of `nsh/`).
        candidates.push(dir.join("nsh").join("assets").join("agents").join(bundled_name));
        #[cfg(target_os = "macos")]
        if let Some(contents) = dir.parent().and_then(|macos| macos.parent()) {
            candidates.push(contents.join("Resources").join("nsh").join("assets").join("agents").join(bundled_name));
        }
        // Legacy zip layout: agents beside the executable.
        candidates.push(dir.join("agents").join(bundled_name));
        candidates.push(dir.join(bundled_name));
    }
    if let Ok(cwd) = std::env::current_dir() {
        match spec {
            RemoteAgentSpec::LinuxX86_64 => {
                candidates.push(
                    cwd.join("crates")
                        .join("target")
                        .join("x86_64-unknown-linux-musl")
                        .join("release")
                        .join("yard-agent"),
                );
            }
            RemoteAgentSpec::WindowsX86_64 => {
                candidates.push(cwd.join("crates").join("target").join("release").join("yard-agent.exe"));
                candidates.push(
                    cwd.join("crates")
                        .join("target")
                        .join("x86_64-pc-windows-msvc")
                        .join("release")
                        .join("yard-agent.exe"),
                );
            }
        }
        candidates.push(cwd.join("agents").join(bundled_name));
        candidates.push(cwd.join("assets").join("agents").join(bundled_name));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Copy a bundled agent binary into `dest` atomically (preserving +x on POSIX).
fn stage_agent_file(bundled: &std::path::Path, dest: &std::path::Path) -> Result<bool, String> {
    let bytes = std::fs::read(bundled)
        .map_err(|e| format!("read `{}` failed: {e}", bundled.display()))?;
    if let Ok(existing) = std::fs::read(dest)
        && existing == bytes
    {
        return Ok(false);
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create `{}` failed: {e}", parent.display()))?;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("yard-agent");
    let tmp = dest.with_file_name(format!("{file_name}.{}-{stamp}.new", std::process::id()));
    std::fs::write(&tmp, &bytes)
        .map_err(|e| format!("write `{}` failed: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(err) = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("chmod `{}` failed: {err}", tmp.display()));
        }
    }
    if let Err(first) = std::fs::rename(&tmp, dest) {
        // A running yard-agent on Windows can briefly block replacement; try
        // removing the old file once, then surface the original error.
        let _ = std::fs::remove_file(dest);
        if let Err(second) = std::fs::rename(&tmp, dest) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!(
                "replace `{}` failed: {first}; retry: {second}",
                dest.display()
            ));
        }
    }
    Ok(true)
}

/// Stage the bundled `yard-agent` for this OS into the canonical path the
/// mobile app probes, so installing/updating Yard makes this machine ready for
/// phone connections without manual deployment:
/// - Windows: `%LOCALAPPDATA%\neo-yard\yard-agent.exe`
/// - Linux: `~/.local/share/neo-yard/yard-agent`
pub fn ensure_local_yard_agent() -> Option<String> {
    #[cfg(target_os = "windows")]
    let (spec, dest) = (
        RemoteAgentSpec::WindowsX86_64,
        std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("neo-yard")
            .join("yard-agent.exe"),
    );
    #[cfg(target_os = "linux")]
    let (spec, dest) = (
        RemoteAgentSpec::LinuxX86_64,
        std::path::PathBuf::from(std::env::var_os("HOME")?)
            .join(".local")
            .join("share")
            .join("neo-yard")
            .join("yard-agent"),
    );
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        return None;
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let bundled = find_agent_binary(spec)?;
        match stage_agent_file(&bundled, &dest) {
            Ok(changed) => {
                if changed {
                    log::info!("staged local yard-agent: {}", dest.display());
                }
                Some(dest.to_string_lossy().into_owned())
            }
            Err(err) => {
                log::warn!("failed to stage local yard-agent: {err}");
                dest.is_file().then(|| dest.to_string_lossy().into_owned())
            }
        }
    }
}

pub fn detect_remote_spec(target: &str) -> Result<RemoteAgentSpec, String> {
    let last_err = match ssh_cmd_for(target).arg("uname -sm").output() {
        Ok(out) if out.status.success() => {
            let info = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if info.contains("Linux") && (info.contains("x86_64") || info.contains("amd64")) {
                return Ok(RemoteAgentSpec::LinuxX86_64);
            }
            if info.contains("MINGW") || info.contains("MSYS") || info.contains("CYGWIN") {
                return Ok(RemoteAgentSpec::WindowsX86_64);
            }
            format!("unsupported POSIX target `{info}`")
        }
        Ok(out) => String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        Err(e) => return Err(format!("ssh spawn failed: {e}")),
    };

    let probe = yard_backend::windows_probe_command();
    match ssh_cmd_for(target).arg(&probe).output() {
        Ok(out) if out.status.success() => {
            let info = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            let upper = info.to_ascii_uppercase();
            if upper.contains("WINDOWS")
                && (upper.contains("AMD64") || upper.contains("X64") || upper.contains("X86_64"))
            {
                return Ok(RemoteAgentSpec::WindowsX86_64);
            }
            Err(format!(
                "unsupported remote target `{info}` (expected Linux x86_64 or Windows x86_64)"
            ))
        }
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            let detail = if err.is_empty() { last_err } else { err };
            Err(format!("remote OS probe failed: {detail}"))
        }
        Err(e) => Err(format!("ssh probe spawn failed: {e}")),
    }
}

pub fn probe_agent_blocking(ssh_target: &str, remote_dir: &str, remote_agent_path: Option<&str>) -> JsonValue {
    let started = std::time::Instant::now();
    let backend = match StdioAgentBackend::connect_ssh(
        HostId::new(ssh_target.to_owned()),
        ssh_target,
        remote_agent_path,
    ) {
        Ok(b) => b,
        Err(err) => {
            return json!({
                "ok": false,
                "latencyMs": started.elapsed().as_millis() as u64,
                "error": err,
            });
        }
    };
    let ping = match backend.ping() {
        Ok(info) => {
            let os = if info.os.eq_ignore_ascii_case("windows") {
                yard_backend::RemoteTargetOs::Windows
            } else {
                yard_backend::RemoteTargetOs::Posix
            };
            yard_backend::set_remote_target_os(ssh_target, os);
            info
        }
        Err(err) => {
            return json!({
                "ok": false,
                "latencyMs": started.elapsed().as_millis() as u64,
                "error": err,
            });
        }
    };
    match backend.list_dir(remote_dir) {
        Ok(entries) => json!({
            "ok": true,
            "latencyMs": started.elapsed().as_millis() as u64,
            "info": ping,
            "entriesCount": entries.len(),
        }),
        Err(err) => json!({
            "ok": true,
            "latencyMs": started.elapsed().as_millis() as u64,
            "info": ping,
            "entriesError": err,
        }),
    }
}

pub fn deploy_agent_blocking(ssh_target: &str, remote_agent_path: Option<&str>) -> JsonValue {
    use std::io::Write;
    use std::process::Stdio;

    let started = std::time::Instant::now();
    let target = ssh_target.trim();
    if target.is_empty() {
        return json!({ "ok": false, "error": "empty SSH target" });
    }
    let spec = match detect_remote_spec(target) {
        Ok(s) => s,
        Err(error) => return json!({ "ok": false, "error": error }),
    };
    let Some(local_bin) = find_agent_binary(spec) else {
        return json!({
            "ok": false,
            "error": format!("local {} binary not found (build crates/yard-agent for {})", spec.label(), spec.label()),
        });
    };
    let bytes = match std::fs::read(&local_bin) {
        Ok(b) => b,
        Err(e) => {
            return json!({
                "ok": false,
                "error": format!("read `{}` failed: {e}", local_bin.display()),
            });
        }
    };

    remote::disconnect_remote(target);
    yard_backend::set_remote_target_os(target, spec.target_os());

    if spec == RemoteAgentSpec::WindowsX86_64 {
        // Binary stdin through a remote PowerShell script stalls on Windows
        // sshd (~1 MB), so upload the executable with scp instead. Stage under
        // %ProgramData% so the scp path never contains spaces.
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let resolve = "$d=Join-Path $env:ProgramData 'neo-yard';New-Item -ItemType Directory -Force -Path $d|Out-Null;$tmp=Join-Path $d 'yard-agent-__STAMP__.exe.new';[Console]::Out.Write(($tmp -replace '\\\\','/'))".replace("__STAMP__", &stamp.to_string());
        if let Err(e) = scp_upload_windows(target, &bytes, &resolve) {
            return json!({ "ok": false, "error": format!("upload failed: {e}") });
        }
        let target_expr = match remote_agent_path.map(str::trim).filter(|s| !s.is_empty()) {
            Some(custom) => yard_backend::ps_single_quote(custom),
            None => "$(if($env:LOCALAPPDATA){Join-Path $env:LOCALAPPDATA 'neo-yard\\yard-agent.exe'}else{Join-Path $env:USERPROFILE '.local\\share\\neo-yard\\yard-agent.exe'})".to_owned(),
        };
        let expected_len = bytes.len();
        let move_script = format!(
            "$ErrorActionPreference='Stop';$t={target_expr};$d=Split-Path -Parent $t;if($d){{New-Item -ItemType Directory -Force -Path $d|Out-Null}};$tmp=Join-Path (Join-Path $env:ProgramData 'neo-yard') 'yard-agent-__STAMP__.exe.new';if(-not(Test-Path -LiteralPath $tmp)){{throw 'uploaded file missing'}};$len=(Get-Item -LiteralPath $tmp).Length;if($len -ne {expected_len}){{Remove-Item -Force -LiteralPath $tmp -ErrorAction SilentlyContinue;throw \"incomplete upload: $len/{expected_len} bytes\"}};try{{Move-Item -Force -Path $tmp -Destination $t}}catch{{Get-Process -Name 'yard-agent' -ErrorAction SilentlyContinue|Stop-Process -Force -ErrorAction SilentlyContinue;Start-Sleep -Milliseconds 350;Move-Item -Force -Path $tmp -Destination $t}};Write-Output 'neo-yard-ok'"
        )
        .replace("__STAMP__", &stamp.to_string());
        if let Err(e) = ps_remote_output(target, &move_script) {
            return json!({ "ok": false, "error": format!("remote install failed: {e}") });
        }
    } else {
        let remote_cmd = yard_backend::posix_deploy_command(remote_agent_path, bytes.len());
        let mut child = match ssh_cmd_for(target)
            .arg(&remote_cmd)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => return json!({ "ok": false, "error": format!("upload spawn failed: {e}") }),
        };
        if let Some(mut stdin) = child.stdin.take()
            && let Err(e) = stdin.write_all(&bytes)
        {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            return json!({ "ok": false, "error": format!("upload write failed: {e}") });
        }
        let out = match child.wait_with_output() {
            Ok(o) => o,
            Err(e) => return json!({ "ok": false, "error": format!("upload wait failed: {e}") }),
        };
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            return json!({ "ok": false, "error": format!("remote install failed: {err}") });
        }
    }

    match StdioAgentBackend::connect_ssh(HostId::new(target.to_owned()), target, remote_agent_path)
        .and_then(|b| b.ping())
    {
        Ok(info) => {
            let hc = ensure_remote_herdr_core(target, spec, false);
            json!({
                "ok": true,
                "target": spec.label(),
                "bytes": bytes.len(),
                "latencyMs": started.elapsed().as_millis() as u64,
                "info": info,
                "hc": hc,
            })
        }
        Err(err) => json!({
            "ok": false,
            "target": spec.label(),
            "bytes": bytes.len(),
            "error": format!("deployed but handshake failed: {err}"),
        }),
    }
}

fn herdr_core_bundle_roots() -> Vec<std::path::PathBuf> {
    let mut roots = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        roots.push(dir.join("nsh").join("assets").join("herdr-core"));
        #[cfg(target_os = "macos")]
        if let Some(contents) = dir.parent().and_then(|macos| macos.parent()) {
            roots.push(
                contents
                    .join("Resources")
                    .join("nsh")
                    .join("assets")
                    .join("herdr-core"),
            );
        }
        roots.push(dir.join("herdr-core"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd.join("herdr-core"));
    }
    roots
}

/// Locates the bundled unmodified `herdr-core` binary (Linux) or directory (Windows,
/// containing `herdr-core.exe` + `conpty/`).
pub fn find_bundled_herdr_core(spec: RemoteAgentSpec) -> Option<std::path::PathBuf> {
    for root in herdr_core_bundle_roots() {
        match spec {
            RemoteAgentSpec::LinuxX86_64 => {
                let p = root.join("linux-x86_64").join("herdr-core");
                if p.is_file() {
                    return Some(p);
                }
            }
            RemoteAgentSpec::WindowsX86_64 => {
                let d = root.join("windows-x86_64");
                if d.join("herdr-core.exe").is_file()
                    && d.join("conpty").join("conpty.dll").is_file()
                {
                    return Some(d);
                }
            }
        }
    }
    None
}

fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| format!("mkdir `{}`: {e}", dst.display()))?;
    for entry in
        std::fs::read_dir(src).map_err(|e| format!("readdir `{}`: {e}", src.display()))?
    {
        let entry = entry.map_err(|e| e.to_string())?;
        let sp = entry.path();
        let dp = dst.join(entry.file_name());
        let ty = entry.file_type().map_err(|e| e.to_string())?;
        if ty.is_dir() {
            copy_dir_recursive(&sp, &dp)?;
        } else if ty.is_file() {
            std::fs::copy(&sp, &dp)
                .map_err(|e| format!("copy `{}` -> `{}`: {e}", sp.display(), dp.display()))?;
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn install_bundled_windows_herdr_core(
    bundle_dir: &std::path::Path,
    install_dir: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    std::fs::create_dir_all(install_dir)
        .map_err(|e| format!("mkdir `{}`: {e}", install_dir.display()))?;
    let exe_dst = install_dir.join("herdr-core.exe");
    let tmp_exe = install_dir.join("herdr-core.exe.new");
    std::fs::copy(bundle_dir.join("herdr-core.exe"), &tmp_exe)
        .map_err(|e| format!("copy herdr-core.exe: {e}"))?;
    std::fs::rename(&tmp_exe, &exe_dst).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_exe);
        format!("install herdr-core.exe: {e}")
    })?;
    copy_dir_recursive(&bundle_dir.join("conpty"), &install_dir.join("conpty"))?;
    for extra in ["LICENSE", "THIRD-PARTY-NOTICES"] {
        let src = bundle_dir.join(extra);
        if src.is_file() {
            let _ = std::fs::copy(&src, install_dir.join(extra));
        }
    }
    let hc_link = install_dir.join("hc.exe");
    if !hc_link.exists() {
        let _ = std::fs::hard_link(&exe_dst, &hc_link);
    }
    Ok(exe_dst)
}

/// Runs `<bin> --version` quietly and returns the stripped version (e.g. `"0.1.23"`)
/// if and only if stdout starts with `"hc "`. Prevents unrelated `hc` binaries on PATH
/// from hijacking `herdr-core`.
pub fn verify_hc_binary(bin: &std::path::Path) -> Option<String> {
    use std::process::Stdio;
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut cmd = std::process::Command::new(bin);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().next()?.trim();
    let ver = line.strip_prefix("hc ")?.trim();
    (!ver.is_empty()).then(|| ver.to_owned())
}

fn find_all_in_path(names: &[&str]) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let Some(path_var) = std::env::var_os("PATH") else {
        return found;
    };
    for dir in std::env::split_paths(&path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for name in names {
            let cand = dir.join(name);
            if cand.is_file() {
                found.push(cand);
            }
        }
    }
    found
}

fn usual_herdr_core_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(std::path::PathBuf::from(local).join("Programs").join("herdr-core"));
        }
        if let Some(home) = std::env::var_os("USERPROFILE") {
            let h = std::path::PathBuf::from(home);
            if std::env::var_os("LOCALAPPDATA").is_none() {
                dirs.push(h.join("AppData").join("Local").join("Programs").join("herdr-core"));
            }
            dirs.push(h.join(".cargo").join("bin"));
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(home) = std::env::var_os("HOME") {
            let h = std::path::PathBuf::from(home);
            dirs.push(h.join(".local").join("bin"));
            dirs.push(std::path::PathBuf::from("/opt/homebrew/bin"));
            dirs.push(std::path::PathBuf::from("/usr/local/bin"));
            dirs.push(h.join(".local").join("share").join("mise").join("shims"));
            dirs.push(h.join(".nix-profile").join("bin"));
            dirs.push(std::path::PathBuf::from("/run/current-system/sw/bin"));
            dirs.push(h.join(".cargo").join("bin"));
            #[cfg(target_os = "macos")]
            {
                dirs.push(h.join(".local/share/herdr-core/current/Contents/MacOS"));
                dirs.push(h.join(".local/share/herdr-core/Herdr Core.app/Contents/MacOS"));
            }
        }
    }
    dirs
}

/// Resolves the shared local `hc` / `herdr-core` binary path (matching `herdr-app`).
///
/// Always prefers an existing user install (`PATH` or the canonical install dirs used
/// by `herdr-app` / `herdr-core`), verifying `--version` starts with `"hc "`.
/// Only if none exists and a bundled copy is shipped in `nsh/assets/herdr-core`,
/// stages it into the canonical shared directory so both apps share one copy and
/// running terminals survive Yard updates and uninstallation.
pub fn ensure_local_herdr_core() -> Option<String> {
    let exe_names: &[&str] = if cfg!(target_os = "windows") {
        &["herdr-core.exe", "hc.exe", "hc.cmd", "hc.bat"]
    } else {
        &["herdr-core", "hc"]
    };
    let mut candidates = find_all_in_path(exe_names);
    for dir in usual_herdr_core_dirs() {
        for name in exe_names {
            let p = dir.join(name);
            if p.is_file() {
                candidates.push(p);
            }
        }
    }
    for cand in candidates {
        if verify_hc_binary(&cand).is_some() {
            return Some(cand.to_string_lossy().into_owned());
        }
    }

    #[cfg(target_os = "windows")]
    {
        let install_dir = std::env::var_os("LOCALAPPDATA")
            .map(|base| std::path::PathBuf::from(base).join("Programs").join("herdr-core"));
        let bundle = find_bundled_herdr_core(RemoteAgentSpec::WindowsX86_64)?;
        if let Some(ref dir) = install_dir {
            match install_bundled_windows_herdr_core(&bundle, dir) {
                Ok(exe) => return Some(exe.to_string_lossy().into_owned()),
                Err(err) => {
                    log::warn!("failed to stage bundled herdr-core to {}: {err}", dir.display());
                }
            }
        }
        return Some(bundle.join("herdr-core.exe").to_string_lossy().into_owned());
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(home) = std::env::var_os("HOME") {
            let bin = std::path::PathBuf::from(home).join(".local").join("bin");
            let exe = bin.join("herdr-core");
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            if let Some(bundled) = find_bundled_herdr_core(RemoteAgentSpec::LinuxX86_64) {
                use std::os::unix::fs::PermissionsExt;
                if std::fs::create_dir_all(&bin).is_ok() {
                    let tmp = bin.join("herdr-core.new");
                    if std::fs::copy(&bundled, &tmp).is_ok()
                        && std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))
                            .is_ok()
                        && std::fs::rename(&tmp, &exe).is_ok()
                    {
                        let hc = bin.join("hc");
                        if !hc.exists() {
                            let _ = std::os::unix::fs::symlink("herdr-core", &hc);
                        }
                        return Some(exe.to_string_lossy().into_owned());
                    }
                    let _ = std::fs::remove_file(&tmp);
                }
                return Some(bundled.to_string_lossy().into_owned());
            }
            let _ = exe;
        }
        None
    }
}

fn parse_hc_version(raw: &str) -> String {
    let line = raw.lines().next().unwrap_or("").trim();
    line.strip_prefix("hc ").unwrap_or(line).trim().to_owned()
}

fn probe_remote_herdr_core(target: &str, spec: RemoteAgentSpec) -> Option<String> {
    let cmd = match spec {
        RemoteAgentSpec::LinuxX86_64 => {
            "sh -c 'if command -v hc >/dev/null 2>&1; then hc --version; elif [ -x \"$HOME/.local/bin/herdr-core\" ]; then \"$HOME/.local/bin/herdr-core\" --version; elif command -v herdr-core >/dev/null 2>&1; then herdr-core --version; else exit 127; fi'"
                .to_owned()
        }
        RemoteAgentSpec::WindowsX86_64 => yard_backend::ps_encoded_remote_command(
            "$c=Get-Command hc -ErrorAction SilentlyContinue;if($c){& $c.Source --version;exit 0};$c=Get-Command herdr-core -ErrorAction SilentlyContinue;if($c){& $c.Source --version;exit 0};$p=if($env:LOCALAPPDATA){Join-Path $env:LOCALAPPDATA 'Programs\\herdr-core\\herdr-core.exe'}else{''};if($p -and (Test-Path -LiteralPath $p)){& $p --version;exit 0};exit 127",
        ),
    };
    let out = ssh_cmd_for(target).arg(&cmd).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let ver = parse_hc_version(&String::from_utf8_lossy(&out.stdout));
    if ver.is_empty() { None } else { Some(ver) }
}

fn write_octal(field: &mut [u8], value: u64) {
    let width = field.len();
    let max_digits = width.saturating_sub(1);
    let s = format!("{value:0max_digits$o}");
    let bytes = s.as_bytes();
    let start = max_digits.saturating_sub(bytes.len());
    for b in field.iter_mut() {
        *b = b'0';
    }
    field[start..start + bytes.len()].copy_from_slice(&bytes[..bytes.len().min(max_digits)]);
    field[width - 1] = 0;
}

/// Builds an uncompressed POSIX ustar archive from `(slash_path, bytes)` entries.
fn build_ustar_archive(entries: &[(&str, &[u8])]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    for (path, data) in entries {
        let mut hdr = [0u8; 512];
        let norm = path.replace('\\', "/");
        if norm.len() <= 100 {
            hdr[..norm.len()].copy_from_slice(norm.as_bytes());
        } else if let Some(pos) = norm.rfind('/')
            && pos <= 155
            && norm.len() - pos - 1 <= 100
        {
            hdr[..norm.len() - pos - 1].copy_from_slice(&norm.as_bytes()[pos + 1..]);
            hdr[345..345 + pos].copy_from_slice(&norm.as_bytes()[..pos]);
        } else {
            return Err(format!("tar entry path too long: {norm}"));
        }
        let mode = if norm.ends_with(".exe") { 0o755 } else { 0o644 };
        write_octal(&mut hdr[100..108], mode);
        write_octal(&mut hdr[108..116], 0);
        write_octal(&mut hdr[116..124], 0);
        write_octal(&mut hdr[124..136], data.len() as u64);
        write_octal(&mut hdr[136..148], 0);
        hdr[148..156].fill(b' ');
        hdr[156] = b'0';
        hdr[257..263].copy_from_slice(b"ustar\0");
        hdr[263..265].copy_from_slice(b"00");
        let sum: u32 = hdr.iter().map(|&b| b as u32).sum();
        let sum_s = format!("{sum:06o}\0 ");
        hdr[148..156].copy_from_slice(sum_s.as_bytes());
        out.extend_from_slice(&hdr);
        out.extend_from_slice(data);
        let pad = (512 - (data.len() % 512)) % 512;
        if pad > 0 {
            out.resize(out.len() + pad, 0);
        }
    }
    out.resize(out.len() + 1024, 0);
    Ok(out)
}

fn collect_tar_entries(
    base: &std::path::Path,
    dir: &std::path::Path,
    out: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| format!("readdir `{}`: {e}", dir.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let p = entry.path();
        let ty = entry.file_type().map_err(|e| e.to_string())?;
        if ty.is_dir() {
            collect_tar_entries(base, &p, out)?;
        } else if ty.is_file() {
            let rel = p
                .strip_prefix(base)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            let data = std::fs::read(&p).map_err(|e| format!("read `{}`: {e}", p.display()))?;
            out.push((rel, data));
        }
    }
    Ok(())
}

/// Ensures `herdr-core` (`hc`) exists on `ssh_target`, uploading the bundled
/// binary over SSH if missing (or when `force` is true).
pub fn ensure_remote_herdr_core(ssh_target: &str, spec: RemoteAgentSpec, force: bool) -> JsonValue {
    use std::io::Write;
    use std::process::Stdio;

    let target = ssh_target.trim();
    if !force
        && let Some(ver) = probe_remote_herdr_core(target, spec)
    {
        return json!({
            "ok": true,
            "status": "present",
            "version": ver,
        });
    }
    let Some(bundled) = find_bundled_herdr_core(spec) else {
        return json!({
            "ok": false,
            "status": "missing_bundle",
            "error": format!("bundled herdr-core for {} not found", spec.label()),
        });
    };

    match spec {
        RemoteAgentSpec::LinuxX86_64 => {
            let bytes = match std::fs::read(&bundled) {
                Ok(b) => b,
                Err(e) => {
                    return json!({ "ok": false, "error": format!("read `{}`: {e}", bundled.display()) });
                }
            };
            let remote_cmd = format!(
                "sh -c 'set -e; bin=\"$HOME/.local/bin\"; mkdir -p \"$bin\"; tmp=\"$bin/herdr-core.new.$$\"; trap \"rm -f \\\"$tmp\\\"\" EXIT INT TERM HUP; cat > \"$tmp\"; n=$(wc -c < \"$tmp\" | tr -d \" \"); if [ \"$n\" != \"{}\" ]; then echo \"incomplete upload: $n/{} bytes\" >&2; exit 1; fi; chmod 755 \"$tmp\"; if [ -x \"$bin/herdr-core\" ]; then \"$bin/herdr-core\" update --from \"$tmp\" >/dev/null || mv -f \"$tmp\" \"$bin/herdr-core\"; else mv -f \"$tmp\" \"$bin/herdr-core\"; fi; if ! command -v hc >/dev/null 2>&1 && [ ! -e \"$bin/hc\" ]; then ln -s herdr-core \"$bin/hc\"; fi; \"$bin/herdr-core\" --version'",
                bytes.len(),
                bytes.len()
            );
            let mut child = match ssh_cmd_for(target)
                .arg(remote_cmd)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
            {
                Ok(c) => c,
                Err(e) => return json!({ "ok": false, "error": format!("hc upload spawn failed: {e}") }),
            };
            if let Some(mut stdin) = child.stdin.take()
                && let Err(e) = stdin.write_all(&bytes)
            {
                drop(stdin);
                let _ = child.kill();
                let _ = child.wait();
                return json!({ "ok": false, "error": format!("hc upload write failed: {e}") });
            }
            let out = match child.wait_with_output() {
                Ok(o) => o,
                Err(e) => return json!({ "ok": false, "error": format!("hc upload wait failed: {e}") }),
            };
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                return json!({ "ok": false, "error": format!("remote hc install failed: {err}") });
            }
            let ver = parse_hc_version(&String::from_utf8_lossy(&out.stdout));
            json!({
                "ok": true,
                "status": "installed",
                "version": ver,
                "bytes": bytes.len(),
            })
        }
        RemoteAgentSpec::WindowsX86_64 => {
            let mut owned_entries = Vec::new();
            if let Err(err) = collect_tar_entries(&bundled, &bundled, &mut owned_entries) {
                return json!({ "ok": false, "error": err });
            }
            owned_entries.sort_by(|a, b| a.0.cmp(&b.0));
            let refs: Vec<(&str, &[u8])> = owned_entries
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_slice()))
                .collect();
            let tar_bytes = match build_ustar_archive(&refs) {
                Ok(b) => b,
                Err(err) => return json!({ "ok": false, "error": err }),
            };
            // Upload the archive with scp (remote PowerShell stdin stalls on
            // binary data over Windows OpenSSH); the install script unpacks it.
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let resolve = "$d=Join-Path $env:ProgramData 'neo-yard';New-Item -ItemType Directory -Force -Path $d|Out-Null;$tmp=Join-Path $d 'hc-install-__STAMP__.tar';[Console]::Out.Write(($tmp -replace '\\\\','/'))".replace("__STAMP__", &stamp.to_string());
            if let Err(e) = scp_upload_windows(target, &tar_bytes, &resolve) {
                return json!({ "ok": false, "error": format!("hc upload failed: {e}") });
            }
            let script = "$ErrorActionPreference='Stop';$sd=Join-Path $env:ProgramData 'neo-yard';$arc=Join-Path $sd 'hc-install-__STAMP__.tar';if(-not(Test-Path -LiteralPath $arc)){throw 'uploaded archive missing'};if((Get-Item -LiteralPath $arc).Length -ne __BYTES__){throw 'incomplete archive upload'};$tmp=Join-Path ([IO.Path]::GetTempPath()) ('yard-hc-'+$PID);$ex=Join-Path $tmp 'x';New-Item -ItemType Directory -Force -Path $ex|Out-Null;try{& (Join-Path $env:SystemRoot 'System32\\tar.exe') -xf $arc -C $ex;if($LASTEXITCODE -ne 0){throw 'tar extract failed'};$d=if($env:LOCALAPPDATA){Join-Path $env:LOCALAPPDATA 'Programs\\herdr-core'}else{Join-Path $env:USERPROFILE '.local\\bin'};New-Item -ItemType Directory -Force -Path $d|Out-Null;$exe=Join-Path $d 'herdr-core.exe';if(Test-Path -LiteralPath $exe){& $exe update --from (Join-Path $ex 'herdr-core.exe')|Out-Null;if($LASTEXITCODE -ne 0){throw 'herdr-core update failed'}}else{Copy-Item -Force (Join-Path $ex 'herdr-core.exe') $exe;Copy-Item -Recurse -Force (Join-Path $ex 'conpty') $d};foreach($f in 'LICENSE','THIRD-PARTY-NOTICES'){$p=Join-Path $ex $f;if(Test-Path -LiteralPath $p){Copy-Item -Force $p $d}};if(-not(Get-Command hc -ErrorAction SilentlyContinue) -and -not(Test-Path -LiteralPath (Join-Path $d 'hc.exe'))){New-Item -ItemType HardLink -Path (Join-Path $d 'hc.exe') -Target $exe|Out-Null};& $exe --version}finally{Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue;Remove-Item -LiteralPath $arc -Force -ErrorAction SilentlyContinue}".replace("__STAMP__", &stamp.to_string())
                .replace("__BYTES__", &tar_bytes.len().to_string());
            let cmd = yard_backend::ps_encoded_remote_command(&script);
            let out = match ssh_cmd_for(target)
                .arg(&cmd)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output()
            {
                Ok(o) => o,
                Err(e) => return json!({ "ok": false, "error": format!("hc install spawn failed: {e}") }),
            };
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                return json!({ "ok": false, "error": format!("remote hc install failed: {err}") });
            }
            let ver = parse_hc_version(&String::from_utf8_lossy(&out.stdout));
            json!({
                "ok": true,
                "status": "installed",
                "version": ver,
                "bytes": tar_bytes.len(),
            })
        }
    }
}

#[allow(dead_code)]
pub fn deploy_herdr_core_blocking(ssh_target: &str, force: bool) -> JsonValue {
    let target = ssh_target.trim();
    if target.is_empty() {
        return json!({ "ok": false, "error": "empty SSH target" });
    }
    let spec = match detect_remote_spec(target) {
        Ok(s) => s,
        Err(error) => return json!({ "ok": false, "error": error }),
    };
    ensure_remote_herdr_core(target, spec, force)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_hc_version_strips_prefix() {
        assert_eq!(parse_hc_version("hc 0.1.23\n"), "0.1.23");
        assert_eq!(parse_hc_version("0.1.23"), "0.1.23");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn ustar_archive_extracts_with_windows_tar() {
        let tmp = std::env::temp_dir().join(format!("yard-ustar-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let tar_path = tmp.join("test.tar");
        let out_dir = tmp.join("out");
        std::fs::create_dir_all(&out_dir).unwrap();

        let archive = build_ustar_archive(&[
            ("herdr-core.exe", b"MZ-dummy-exe"),
            ("conpty/x64/OpenConsole.exe", b"console-bytes"),
        ])
        .unwrap();
        std::fs::write(&tar_path, &archive).unwrap();

        let tar_exe = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32")
            .join("tar.exe");
        #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
        let mut tar_cmd = std::process::Command::new(tar_exe);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            tar_cmd.creation_flags(0x0800_0000);
        }
        let status = tar_cmd
            .args(["-xf"])
            .arg(&tar_path)
            .args(["-C"])
            .arg(&out_dir)
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(
            std::fs::read(out_dir.join("herdr-core.exe")).unwrap(),
            b"MZ-dummy-exe"
        );
        assert_eq!(
            std::fs::read(out_dir.join("conpty").join("x64").join("OpenConsole.exe")).unwrap(),
            b"console-bytes"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }
    #[test]
    fn stage_agent_file_copies_and_replaces_bytes() {
        let dir = std::env::temp_dir().join(format!(
            "yard-agent-stage-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let bundled = dir.join("bundled.exe");
        let dest = dir.join("nested").join("yard-agent.exe");
        std::fs::write(&bundled, b"v1").expect("write bundled");
        assert!(stage_agent_file(&bundled, &dest).unwrap());
        assert_eq!(std::fs::read(&dest).unwrap(), b"v1");
        assert!(!stage_agent_file(&bundled, &dest).unwrap());
        std::fs::write(&bundled, b"v2").expect("write bundled v2");
        assert!(stage_agent_file(&bundled, &dest).unwrap());
        assert_eq!(std::fs::read(&dest).unwrap(), b"v2");
        let _ = std::fs::remove_dir_all(&dir);
    }

}
