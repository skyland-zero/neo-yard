//! Independent updater for the shared `herdr-core` (`hc`) binary.
//!
//! Mirrors `herdr-app`: checks `<HERDR_CORE_RELEASES_URL>/core/latest.json`
//! (default `https://releases.herdr.dev`), updates the shared local install via
//! `hc update --json` (terminals keep running), and updates registered remote
//! machines via `hc machine update <name> --json`.

use std::path::Path;
use std::process::{Command, Stdio};

use serde::Deserialize;
use serde_json::Value as JsonValue;

use crate::native::deploy::{ensure_local_herdr_core, verify_hc_binary};
use crate::native::updater::http_get_bytes;

pub const HC_GENERATION: u64 = 1;

#[derive(Debug, Clone, Deserialize)]
pub struct HcCoreRelease {
    pub version: String,
    pub generation: Option<u64>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct HcCheckInfo {
    pub current: Option<String>,
    pub latest: String,
    pub same_generation: bool,
    pub update_available: bool,
    pub notes: String,
    pub bin_path: Option<String>,
}

pub fn core_releases_url() -> String {
    std::env::var("HERDR_CORE_RELEASES_URL")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "https://releases.herdr.dev".to_owned())
}

fn hc_command(bin: &Path) -> Command {
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut cmd = Command::new(bin);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.stdin(Stdio::null());
    cmd
}

/// Resolves the shared local `herdr-core` binary path and reads its version.
pub fn probe_local() -> (Option<String>, Option<String>) {
    let Some(path) = ensure_local_herdr_core() else {
        return (None, None);
    };
    let ver = verify_hc_binary(Path::new(&path));
    (Some(path), ver)
}

fn parse_semver(raw: &str) -> Option<(u64, u64, u64, bool, String)> {
    let trimmed = raw
        .trim()
        .strip_prefix("hc ")
        .unwrap_or(raw.trim())
        .trim_start_matches('v');
    let without_build = trimmed.split('+').next().unwrap_or(trimmed);
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((
        major,
        minor,
        patch,
        pre.is_none(),
        pre.unwrap_or("").to_owned(),
    ))
}

/// Returns `true` if `candidate` is strictly newer than `current`.
pub fn newer(candidate: &str, current: &str) -> bool {
    let (Some(a), Some(b)) = (parse_semver(candidate), parse_semver(current)) else {
        return false;
    };
    match (a.0, a.1, a.2).cmp(&(b.0, b.1, b.2)) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => match (a.3, b.3) {
            (true, false) => true,
            (false, true) => false,
            (false, false) => a.4 > b.4,
            (true, true) => false,
        },
    }
}

pub fn parse_core_release(raw: &[u8]) -> Result<HcCoreRelease, String> {
    serde_json::from_slice::<HcCoreRelease>(raw).map_err(|e| format!("core/latest.json: {e}"))
}

pub fn check_latest() -> Result<HcCheckInfo, String> {
    let (bin_path, current) = probe_local();
    let url = format!("{}/core/latest.json", core_releases_url());
    let body = http_get_bytes(&url, 512 * 1024)?;
    let release = parse_core_release(&body)?;
    let same_generation = release.generation == Some(HC_GENERATION);
    let update_available = match current.as_deref() {
        Some(have) => same_generation && newer(&release.version, have),
        None => false,
    };
    Ok(HcCheckInfo {
        current,
        latest: release.version,
        same_generation,
        update_available,
        notes: release.notes.unwrap_or_default(),
        bin_path,
    })
}

fn parse_hc_update_now(stdout: &[u8]) -> Option<String> {
    let val: JsonValue = serde_json::from_slice(stdout).ok()?;
    let raw = val
        .get("now")
        .or_else(|| val.get("version"))
        .or_else(|| val.get("to"))
        .and_then(|v| v.as_str())?;
    let clean = raw.trim().strip_prefix("hc ").unwrap_or(raw.trim()).trim();
    (!clean.is_empty()).then(|| clean.to_owned())
}

fn parse_hc_json_error(stderr: &[u8], stdout: &[u8]) -> String {
    for slice in [stderr, stdout] {
        if let Ok(val) = serde_json::from_slice::<JsonValue>(slice)
            && let Some(msg) = val.pointer("/error/message").and_then(|v| v.as_str())
        {
            let hint = val
                .pointer("/error/hint")
                .and_then(|v| v.as_str())
                .map(|h| format!(" ({h})"))
                .unwrap_or_default();
            return format!("{msg}{hint}");
        }
    }
    let err = String::from_utf8_lossy(stderr).trim().to_owned();
    if !err.is_empty() {
        return err;
    }
    let out = String::from_utf8_lossy(stdout).trim().to_owned();
    if !out.is_empty() {
        return out;
    }
    "hc command failed".to_owned()
}

/// Runs `hc update --json` on the shared local `herdr-core` binary.
/// Running terminals survive the swap.
pub fn update_local() -> Result<(String, String), String> {
    let Some(path) = ensure_local_herdr_core() else {
        return Err("未找到 herdr-core (hc)".to_owned());
    };
    let out = hc_command(Path::new(&path))
        .args(["update", "--json"])
        .output()
        .map_err(|e| format!("无法执行 hc update: {e}"))?;
    if out.status.success() {
        let ver = parse_hc_update_now(&out.stdout)
            .or_else(|| verify_hc_binary(Path::new(&path)))
            .unwrap_or_else(|| "latest".to_owned());
        return Ok((path, ver));
    }
    Err(parse_hc_json_error(&out.stderr, &out.stdout))
}

/// Runs `hc machine update <name> --json` to push the local shared `hc` to a remote machine.
/// Running terminals on the remote machine survive the swap.
pub fn update_remote_machine(machine_name: &str) -> Result<String, String> {
    let name = machine_name.trim();
    if name.is_empty() {
        return Err("无效的远程主机名".to_owned());
    }
    let Some(path) = ensure_local_herdr_core() else {
        return Err("未找到 herdr-core (hc)".to_owned());
    };
    let out = hc_command(Path::new(&path))
        .args(["machine", "update", name, "--json"])
        .output()
        .map_err(|e| format!("无法执行 hc machine update: {e}"))?;
    if out.status.success() {
        let ver = parse_hc_update_now(&out.stdout)
            .or_else(|| verify_hc_binary(Path::new(&path)))
            .unwrap_or_else(|| "ok".to_owned());
        return Ok(ver);
    }
    Err(parse_hc_json_error(&out.stderr, &out.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_compares_semver_cleanly() {
        assert!(newer("0.1.24", "0.1.23"));
        assert!(newer("v0.2.0", "hc 0.1.99"));
        assert!(newer("1.0.0", "0.9.9"));
        assert!(newer("0.1.23", "0.1.23-rc.1"));
        assert!(!newer("0.1.23", "0.1.23"));
        assert!(!newer("0.1.22", "0.1.23"));
        assert!(!newer("0.1.23-rc.1", "0.1.23"));
        assert!(!newer("invalid", "0.1.23"));
    }

    #[test]
    fn parse_release_and_error_json() {
        let rel = parse_core_release(br#"{"version":"0.1.24","generation":1,"notes":"fix"}"#)
            .expect("parse release");
        assert_eq!(rel.version, "0.1.24");
        assert_eq!(rel.generation, Some(1));
        assert_eq!(rel.notes.as_deref(), Some("fix"));

        assert_eq!(
            parse_hc_update_now(br#"{"now":"hc 0.1.24","updated":true}"#).as_deref(),
            Some("0.1.24")
        );
        assert_eq!(
            parse_hc_json_error(
                br#"{"error":{"message":"belongs to Homebrew","hint":"brew upgrade herdr-core"}}"#,
                b""
            ),
            "belongs to Homebrew (brew upgrade herdr-core)"
        );
    }
}
