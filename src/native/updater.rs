//! NSH built-in self-update glue (`nsh-updater` crate + `nsh update-manifest`).
//!
//! A packaged install ships `nsh/assets/nsh-updater.json` (written by
//! `nsh package` from `nsh.json` `"updater"`). This module brings the HTTP
//! transport (ureq) and drives `nsh_updater`: verify the signed manifest,
//! download and verify the archive (or a zstd delta from the installed
//! version), then hand it to `nsh_updater::install::Installation`, which swaps
//! the installed app in place on Windows.
//!
//! Development runs (`nsh dev` / `cargo run`) have no packaged config beside
//! the executable: [`shipped_config`] returns `None` and the UI shows updates
//! as unavailable.

use std::cell::RefCell;
use std::fs;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use nsh_updater::install::Installation;
use nsh_updater::{Available, Config, Download};

/// Path of the update config inside an installed app, relative to the exe dir.
const CONFIG_REL_PATH: &str = "nsh/assets/nsh-updater.json";
/// Primary mirror channel declared in `nsh.json` `"updater.channels"`.
const MIRROR_CHANNEL: &str = "mirror";

/// The packaged update configuration and the exact bytes it was read from
/// (`Installation::current` compares those bytes with the shipped asset).
pub struct ShippedConfig {
    pub config: Config,
    pub raw: Vec<u8>,
}

thread_local! {
    /// The update offered by the last successful check (`Available` is not a
    /// UI type; it lives here until downloaded or replaced).
    static PENDING: RefCell<Option<Available>> = const { RefCell::new(None) };
    /// The verified archive (or patched `.tar`) waiting to be installed.
    static ARCHIVE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

pub fn set_pending(available: Option<Available>) {
    PENDING.with(|p| *p.borrow_mut() = available);
}

pub fn take_pending() -> Option<Available> {
    PENDING.with(|p| p.borrow_mut().take())
}

pub fn set_archive(path: Option<PathBuf>) {
    ARCHIVE.with(|a| *a.borrow_mut() = path);
}

pub fn take_archive() -> Option<PathBuf> {
    ARCHIVE.with(|a| a.borrow_mut().take())
}

/// The version shown in Settings: the packaged config's version when
/// installed, the crate version in a dev run.
pub fn display_version() -> String {
    shipped_config()
        .map(|s| s.config.version)
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned())
}

/// Reads the packaged update config next to the running executable.
/// `None` when this is not a packaged install (dev run) or the file is invalid.
pub fn shipped_config() -> Option<ShippedConfig> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let raw = fs::read(dir.join(CONFIG_REL_PATH)).ok()?;
    let config = Config::parse(&raw).ok()?;
    Some(ShippedConfig { config, raw })
}

/// The installation this process runs from, if it is the packaged app.
pub fn current_installation(shipped: &ShippedConfig) -> Option<Installation> {
    Installation::current(&shipped.config.id, &shipped.raw)
}

/// Cleans what an earlier update could not remove (Windows: the old executable,
/// in use until the app exited). Call once at startup.
pub fn remove_leftovers() {
    if let Some(shipped) = shipped_config()
        && let Some(installation) = current_installation(&shipped)
    {
        installation.remove_leftovers();
    }
}

fn agent_with_timeouts(connect_secs: u64, recv_secs: u64, body_secs: u64) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = if cfg!(any(target_os = "macos", windows)) {
        TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
    } else {
        TlsConfig::builder().provider(TlsProvider::Rustls)
    };
    ureq::Agent::config_builder()
        .tls_config(tls.build())
        .timeout_connect(Some(Duration::from_secs(connect_secs)))
        .timeout_recv_response(Some(Duration::from_secs(recv_secs)))
        .timeout_recv_body(Some(Duration::from_secs(body_secs)))
        .build()
        .into()
}

fn agent() -> ureq::Agent {
    agent_with_timeouts(30, 60, 600)
}

pub(crate) fn http_get_bytes(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    http_get_bytes_with(&agent(), url, limit)
}

fn http_get_bytes_with(client: &ureq::Agent, url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let response = client
        .get(url)
        .call()
        .map_err(|e| format!("{url}: {e}"))?;
    let mut bytes = Vec::new();
    response
        .into_body()
        .with_config()
        .limit(limit)
        .reader()
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}

/// Ordered update channels: fast `mirror` channel first (when configured),
/// followed by the permanent default source (GitHub Releases).
fn candidate_configs(base: &Config) -> Vec<(bool, Config)> {
    let mut out = Vec::with_capacity(2);
    if let Ok(mirror) = base.channel(MIRROR_CHANNEL) {
        out.push((true, mirror));
    }
    if !base.manifest_url().is_empty() {
        out.push((false, base.clone()));
    }
    out
}

fn check_with_config(cfg: &Config, client: &ureq::Agent) -> Result<Option<Available>, String> {
    let url = cfg.manifest_url();
    if url.is_empty() {
        return Err("更新源未配置".to_owned());
    }
    let manifest = http_get_bytes_with(client, &url, 2 * 1024 * 1024)?;
    let signature = match cfg.signature_url() {
        Some(sig_url) => Some(http_get_bytes_with(client, &sig_url, 128)?),
        None => None,
    };
    cfg.check(&manifest, signature.as_deref(), &nsh_updater::platform())
        .map_err(|e| e.to_string())
}

/// Fetches the manifest (and its detached signature when the config pins a key)
/// trying the `mirror` channel first with a short timeout, then falling back
/// automatically to the permanent default source (GitHub Releases).
pub fn check() -> Result<Option<Available>, String> {
    let shipped = shipped_config().ok_or_else(|| "当前不是安装版，无法检查更新".to_owned())?;
    let candidates = candidate_configs(&shipped.config);
    if candidates.is_empty() {
        return Err("更新源未配置".to_owned());
    }
    let mut last_err = None;
    for (is_mirror, cfg) in candidates {
        let client = if is_mirror {
            agent_with_timeouts(8, 15, 60)
        } else {
            agent()
        };
        match check_with_config(&cfg, &client) {
            Ok(avail) => return Ok(avail),
            Err(err) => {
                if is_mirror {
                    log::warn!("updater mirror channel failed, falling back to default: {err}");
                }
                last_err = Some(err);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| "更新源未配置".to_owned()))
}

/// Where downloaded archives and delta parts are cached.
pub fn updates_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("neo-yard").join("updates")
}

/// Progress shared between the blocking download and the UI task.
#[derive(Default)]
pub struct DownloadProgress {
    pub received: AtomicU64,
    pub total: AtomicU64,
    pub done: AtomicBool,
}

/// Downloads the update archive (or a zstd patch from the installed version),
/// verifying SHA-256 as it goes. Falls back to the full archive when the delta
/// does not apply. Returns the verified archive path.
pub fn download(
    available: &Available,
    dir: &Path,
    progress: &DownloadProgress,
) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    if let Some(delta) = &available.delta
        && let Some(shipped) = shipped_config()
        && let Some(installation) = current_installation(&shipped)
    {
        match download_delta(&installation, delta, dir, progress) {
            Ok(path) => return Ok(path),
            Err(err) => log::warn!("update delta failed, downloading full archive: {err}"),
        }
    }
    match download_full(available, dir, progress) {
        Ok(path) => Ok(path),
        Err(err) => {
            // If the mirror URL failed mid-download, retry once via the default GitHub source.
            if !available.url.starts_with("https://github.com/")
                && let Some(shipped) = shipped_config()
                && shipped.config.github.is_some()
                && let Ok(Some(gh_avail)) = check_with_config(&shipped.config, &agent())
            {
                log::warn!("updater mirror download failed ({err}), retrying via GitHub");
                return download_full(&gh_avail, dir, progress);
            }
            Err(err)
        }
    }
}

fn download_delta(
    installation: &Installation,
    delta: &nsh_updater::Delta,
    dir: &Path,
    progress: &DownloadProgress,
) -> Result<PathBuf, String> {
    let base_path = dir.join("delta.base");
    {
        let file = fs::File::create(&base_path).map_err(|e| e.to_string())?;
        let base = installation
            .delta_base(BufWriter::new(file))
            .map_err(|e| e.to_string())?;
        if base != delta.base.to_ascii_lowercase() {
            return Err(format!(
                "installed app is not version {} as released",
                delta.from
            ));
        }
    }
    let patch_path = dir.join("delta.patch");
    let downloaded = download_verified(&delta.url, &delta.sha256, Some(delta.size), &patch_path, progress);
    if let Err(err) = downloaded {
        let _ = fs::remove_file(&base_path);
        return Err(err);
    }
    let base = fs::read(&base_path).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&base_path);
    let key: String = delta.result.chars().take(12).collect();
    let out_path = dir.join(format!("neo-yard-{key}.tar"));
    let applied = (|| -> Result<(), String> {
        let out = BufWriter::new(fs::File::create(&out_path).map_err(|e| e.to_string())?);
        let patch = fs::File::open(&patch_path).map_err(|e| e.to_string())?;
        nsh_updater::delta::apply(&base, patch, out, &delta.result).map_err(|e| e.to_string())
    })();
    let _ = fs::remove_file(&patch_path);
    if let Err(err) = applied {
        let _ = fs::remove_file(&out_path);
        return Err(err);
    }
    Ok(out_path)
}

fn download_full(
    available: &Available,
    dir: &Path,
    progress: &DownloadProgress,
) -> Result<PathBuf, String> {
    let sha = available
        .sha256
        .clone()
        .ok_or_else(|| "该更新没有可下载的安装包".to_owned())?;
    let dest = dir.join(format!("neo-yard-{}.pkg", available.version));
    download_verified(&available.url, &sha, available.size, &dest, progress)?;
    Ok(dest)
}

fn download_verified(
    url: &str,
    sha256: &str,
    size: Option<u64>,
    dest: &Path,
    progress: &DownloadProgress,
) -> Result<(), String> {
    let part = dest.with_extension("part");
    let _ = fs::remove_file(&part);
    progress.received.store(0, Ordering::Relaxed);
    progress.total.store(size.unwrap_or(0), Ordering::Relaxed);
    let response = agent().get(url).call().map_err(|e| format!("{url}: {e}"))?;
    let mut check = Download::new(sha256, size);
    let mut file = BufWriter::new(fs::File::create(&part).map_err(|e| e.to_string())?);
    let mut reader = response.into_body().into_reader();
    let mut buf = [0u8; 64 * 1024];
    let result = (|| -> Result<(), String> {
        loop {
            let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            let received = check.update(&buf[..n]).map_err(|e| e.to_string())?;
            file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            progress.received.store(received, Ordering::Relaxed);
        }
        file.flush().map_err(|e| e.to_string())?;
        check.finish().map_err(|e| e.to_string())?;
        Ok(())
    })();
    drop(file);
    if let Err(err) = result {
        let _ = fs::remove_file(&part);
        return Err(err);
    }
    let _ = fs::remove_file(dest);
    fs::rename(&part, dest).map_err(|e| e.to_string())?;
    Ok(())
}

/// Replaces the installed app with the verified archive and returns the new
/// executable's path. The caller restarts with
/// `nsh_core::element::desktop::restart()`.
pub fn install(archive: &Path) -> Result<PathBuf, String> {
    let shipped = shipped_config().ok_or_else(|| "当前不是安装版，无法安装更新".to_owned())?;
    let installation = current_installation(&shipped)
        .ok_or_else(|| "当前不是安装版，无法安装更新".to_owned())?;
    if !installation.can_install() {
        return Err("安装目录不可写".to_owned());
    }
    let exe = installation.install(archive).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(archive);
    Ok(exe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_dir_is_under_local_app_data_or_cache() {
        let dir = updates_dir();
        assert!(dir.ends_with("neo-yard/updates") || dir.ends_with("neo-yard\\updates"));
    }

    #[test]
    fn shipped_config_is_none_in_dev() {
        // Unit tests run from target/debug/deps, with no nsh/assets beside the exe.
        assert!(shipped_config().is_none());
        assert!(check().is_err());
    }

    #[test]
    fn candidate_configs_prefers_mirror_then_github() {
        let raw = br#"{
            "id": "com.skyland.neoyard.app",
            "version": "0.0.8",
            "github": "skyland-zero/neo-yard",
            "channels": { "mirror": "https://dl.skyland.bond/latest.json" },
            "publicKey": "C9vXiJdI3Ab1MHPvyUde/MuZf+88Lr/hByc7rWpw2SU="
        }"#;
        let cfg = Config::parse(raw).expect("parse dual-channel updater config");
        let list = candidate_configs(&cfg);
        assert_eq!(list.len(), 2);
        assert!(list[0].0);
        assert_eq!(list[0].1.manifest_url(), "https://dl.skyland.bond/latest.json");
        assert!(!list[1].0);
        assert_eq!(
            list[1].1.manifest_url(),
            "https://github.com/skyland-zero/neo-yard/releases/latest/download/latest.json"
        );

        let single = Config::parse(br#"{
            "id": "com.skyland.neoyard.app",
            "version": "0.0.8",
            "github": "skyland-zero/neo-yard",
            "publicKey": "C9vXiJdI3Ab1MHPvyUde/MuZf+88Lr/hByc7rWpw2SU="
        }"#).expect("parse single-channel updater config");
        let list = candidate_configs(&single);
        assert_eq!(list.len(), 1);
        assert!(!list[0].0);
    }
}
