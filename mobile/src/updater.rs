//! Mobile self-update engine backed by `nsh-updater` and Android's
//! `UpdateApkProvider` via JNI (`ndk-context`).
//!
//! Why not `nsh_core::runtime::prompt_for_update`? In NSH v0.12.0,
//! `prompt_for_update` gates `set_update_presenter` behind `is_desktop()`, so
//! Android always falls back to an English alert dialog with an empty progress
//! callback (`|_, _| {}`). Driving `nsh-updater` directly gives us real-time
//! byte progress, speed, resumable downloads, mirror -> GitHub fallback,
//! localized release notes, and full i18n UI while keeping the exact same
//! Ed25519 manifest signature check and read-only `UpdateApkProvider` staging.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
#[cfg(target_os = "android")]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64};
#[cfg(target_os = "android")]
use std::sync::atomic::Ordering;

use nsh_updater::{Available, Config, Download};

use crate::i18n::{Locale, tr, tr_fmt};
use crate::models::{UpdateChannel, UpdateFailureStage};

pub const MIRROR_CHANNEL: &str = "mirror";
#[allow(dead_code)]
const CONFIG_ASSET: &str = "nsh/assets/nsh-updater.json";
#[allow(dead_code)]
const PROVIDER_CLASS: &str = "com.longbridge.nsh.UpdateApkProvider";
#[allow(dead_code)]
const STAGING_SUBDIR: &str = "nsh-updater-apks";
#[allow(dead_code)]
const DOWNLOAD_SUBDIR: &str = "nsh-updater-downloads";
#[allow(dead_code)]
const APK_MIME: &str = "application/vnd.android.package-archive";
#[allow(dead_code)]
const MAX_MANIFEST_BYTES: usize = 1 << 20;

/// Verified update entry returned by `check_for_update`.
#[derive(Debug, Clone)]
pub struct PendingUpdate {
    pub version: String,
    pub notes: String,
    pub url: String,
    pub sha256: Option<String>,
    pub size: Option<u64>,
    pub channel: UpdateChannel,
    pub can_install: bool,
}

#[derive(Debug, Clone)]
pub enum CheckOutcome {
    Unavailable,
    UpToDate { channel: UpdateChannel },
    Available(PendingUpdate),
}

#[derive(Debug, Clone)]
pub enum InstallOutcome {
    Launched,
    PermissionRequired,
}

#[derive(Debug, Clone)]
pub struct UpdateError {
    pub stage: UpdateFailureStage,
    pub raw: String,
    pub retryable: bool,
}

impl UpdateError {
    pub fn new(stage: UpdateFailureStage, raw: impl Into<String>, retryable: bool) -> Self {
        Self {
            stage,
            raw: raw.into(),
            retryable,
        }
    }
}

/// Shared lock-free progress snapshot read by the UI ticker every ~120 ms.
#[derive(Default)]
pub struct DownloadProgress {
    pub received: AtomicU64,
    pub total: AtomicU64,
    pub resuming: AtomicBool,
    pub verifying: AtomicBool,
    pub fallback_to_github: AtomicBool,
    pub cancel: Arc<AtomicBool>,
    pub done: AtomicBool,
}

impl DownloadProgress {
    pub fn with_cancel(cancel: Arc<AtomicBool>, size: Option<u64>) -> Self {
        Self {
            received: AtomicU64::new(0),
            total: AtomicU64::new(size.unwrap_or(0)),
            resuming: AtomicBool::new(false),
            verifying: AtomicBool::new(false),
            fallback_to_github: AtomicBool::new(false),
            cancel,
            done: AtomicBool::new(false),
        }
    }
}

/// Ordered candidate channels: fast `mirror` first when configured, then the
/// default source (GitHub Releases / primary `url`).
pub fn select_channels(config: &Config) -> Vec<(UpdateChannel, Config)> {
    let mut out = Vec::with_capacity(2);
    if let Ok(mirror) = config.channel(MIRROR_CHANNEL) {
        out.push((UpdateChannel::Mirror, mirror));
    }
    if !config.manifest_url().is_empty() {
        out.push((UpdateChannel::GitHub, config.clone()));
    }
    out
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GB", b / GB)
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MB", b / MB)
    } else if bytes >= 1024 {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_speed(bps: u64) -> String {
    if bps == 0 {
        "—".to_owned()
    } else {
        format!("{}/s", format_bytes(bps))
    }
}

pub fn progress_fraction(received: u64, total: u64) -> f32 {
    if total == 0 {
        return 0.0;
    }
    ((received as f64) / (total as f64)).clamp(0.0, 1.0) as f32
}

pub fn progress_percent(received: u64, total: u64) -> u32 {
    (progress_fraction(received, total) * 100.0).round() as u32
}

pub fn format_relative_time(locale: Locale, ts_secs: i64, now_secs: i64) -> String {
    let diff = (now_secs - ts_secs).max(0);
    if diff < 60 {
        tr(locale, "update.timeJustNow").to_owned()
    } else if diff < 3600 {
        let mins = (diff / 60).to_string();
        tr_fmt(locale, "update.timeMinutesAgo", &[("n", &mins)])
    } else if diff < 86_400 {
        let hours = (diff / 3600).to_string();
        tr_fmt(locale, "update.timeHoursAgo", &[("n", &hours)])
    } else {
        let days = (diff / 86_400).to_string();
        tr_fmt(locale, "update.timeDaysAgo", &[("n", &days)])
    }
}

/// Maps raw NSH / HTTP / Android error strings into concise localized copy.
pub fn localize_error(locale: Locale, raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if let Some(code) = extract_http_code(&lower) {
        return tr_fmt(locale, "update.errHttp", &[("code", &code.to_string())]);
    }
    if lower.contains("signature") || lower.contains("unsigned") || lower.contains("public key") {
        tr(locale, "update.errSignature").to_owned()
    } else if lower.contains("sha-256")
        || lower.contains("sha256")
        || lower.contains("digest")
        || lower.contains("checksum")
        || lower.contains("hash")
        || lower.contains("mismatch") && !lower.contains("package")
    {
        tr(locale, "update.errChecksum").to_owned()
    } else if lower.contains("package does not match") || lower.contains("package mismatch") {
        tr(locale, "update.errPackageMismatch").to_owned()
    } else if lower.contains("valid zip")
        || lower.contains("central directory")
        || lower.contains("truncated")
        || lower.contains("apk is empty")
    {
        tr(locale, "update.errInvalidApk").to_owned()
    } else if lower.contains("no compatible")
        || lower.contains("no asset")
        || lower.contains("no update archive")
    {
        tr(locale, "update.errNoAsset").to_owned()
    } else if lower.contains("updateapkprovider")
        || lower.contains("request_install_packages")
    {
        tr(locale, "update.errProviderMissing").to_owned()
    } else if lower.contains("no android package installer")
        || lower.contains("activitynotfound")
    {
        tr(locale, "update.errInstallerMissing").to_owned()
    } else if lower.contains("no space")
        || lower.contains("enospc")
        || lower.contains("disk full")
    {
        tr(locale, "update.errNoSpace").to_owned()
    } else if lower.contains("timeout")
        || lower.contains("timed out")
        || lower.contains("sockettimeout")
    {
        tr(locale, "update.errTimeout").to_owned()
    } else if lower.contains("unknownhost")
        || lower.contains("connect")
        || lower.contains("network")
        || lower.contains("ioexception")
        || lower.contains("reset")
        || lower.contains("eof")
        || lower.contains("ssl")
        || lower.contains("tls")
        || lower.contains("broken pipe")
    {
        tr(locale, "update.errNetwork").to_owned()
    } else {
        tr(locale, "update.errUnknown").to_owned()
    }
}

fn extract_http_code(lower: &str) -> Option<u16> {
    let idx = lower.find("http ")?;
    let rest = &lower[idx + 5..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.len() == 3 {
        digits.parse::<u16>().ok()
    } else {
        None
    }
}

pub fn parse_content_range_start(header: &str) -> Option<u64> {
    let rest = header.trim().strip_prefix("bytes ")?;
    let range_part = rest.split('/').next()?;
    let start = range_part.split('-').next()?.trim();
    start.parse::<u64>().ok()
}

pub fn parse_content_range_total(header: &str) -> Option<u64> {
    let total = header.trim().rsplit('/').next()?.trim();
    if total == "*" {
        None
    } else {
        total.parse::<u64>().ok()
    }
}

pub fn part_path_for(download_dir: &Path, sha256: &str) -> PathBuf {
    let key: String = if !sha256.is_empty()
        && sha256.len() <= 64
        && sha256.bytes().all(|b| b.is_ascii_hexdigit())
    {
        sha256.to_ascii_lowercase()
    } else {
        nsh_updater::sha256(sha256.as_bytes())
    };
    download_dir.join(format!("update-{key}.part"))
}

pub fn cleanup_old_parts(download_dir: &Path, keep: Option<&Path>) {
    let keep_name = keep.and_then(Path::file_name);
    let Ok(entries) = fs::read_dir(download_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if keep_name.is_some_and(|k| k == name.as_os_str()) {
            continue;
        }
        if name
            .to_str()
            .is_some_and(|s| s.starts_with("update-") && s.ends_with(".part"))
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn check_single_channel(
    cfg: &Config,
    channel: UpdateChannel,
    locale_tag: &str,
    can_install_apk: bool,
    arch: &str,
    fetch_all: &mut impl FnMut(UpdateChannel, &str) -> Result<Vec<u8>, String>,
) -> Result<CheckOutcome, String> {
    let url = cfg.manifest_url();
    if url.is_empty() {
        return Err("empty manifest url".to_owned());
    }
    let manifest = fetch_all(channel, &url)?;
    let signature = match cfg.signature_url() {
        Some(sig_url) => Some(fetch_all(channel, &sig_url)?),
        None => None,
    };
    let available = cfg
        .check_android(
            &manifest,
            signature.as_deref(),
            can_install_apk.then_some(arch),
        )
        .map_err(|e| e.to_string())?;
    let Some(mut avail) = available else {
        return Ok(CheckOutcome::UpToDate { channel });
    };
    if let Some(file) = nsh_updater::notes_for(&avail.localized_notes, locale_tag) {
        if let Ok(bytes) = fetch_all(channel, &file.url) {
            if let Ok(notes) = nsh_updater::open_notes(file, bytes) {
                avail.notes = Some(notes);
            }
        }
    }
    Ok(available_to_pending(avail, channel, can_install_apk))
}

fn available_to_pending(
    avail: Available,
    channel: UpdateChannel,
    can_install_apk: bool,
) -> CheckOutcome {
    let can_install = can_install_apk && avail.sha256.is_some();
    CheckOutcome::Available(PendingUpdate {
        version: avail.version,
        notes: avail.notes.unwrap_or_default().trim().to_owned(),
        url: avail.url,
        sha256: avail.sha256,
        size: avail.size,
        channel,
        can_install,
    })
}

/// Checks `mirror` first (when configured) and automatically falls back to
/// GitHub Releases on any error, signaling `on_fallback` before trying GitHub.
pub fn check_with_fetcher(
    base_config: &Config,
    locale_tag: &str,
    can_install_apk: bool,
    arch: &str,
    mut fetch_all: impl FnMut(UpdateChannel, &str) -> Result<Vec<u8>, String>,
    mut on_fallback: impl FnMut(),
) -> Result<CheckOutcome, UpdateError> {
    let candidates = select_channels(base_config);
    if candidates.is_empty() {
        return Err(UpdateError::new(
            UpdateFailureStage::Check,
            "no update source configured",
            false,
        ));
    }
    let mut last_err = None;
    for (idx, (channel, cfg)) in candidates.iter().enumerate() {
        if idx > 0 {
            on_fallback();
        }
        match check_single_channel(
            cfg,
            *channel,
            locale_tag,
            can_install_apk,
            arch,
            &mut fetch_all,
        ) {
            Ok(outcome) => return Ok(outcome),
            Err(err) => {
                log::warn!("mobile updater check on {channel:?} failed: {err}");
                last_err = Some(err);
            }
        }
    }
    Err(UpdateError::new(
        UpdateFailureStage::Check,
        last_err.unwrap_or_else(|| "no update source configured".to_owned()),
        true,
    ))
}

#[allow(dead_code)]
fn open_or_resume_part(
    part: &Path,
    sha256: &str,
    size: Option<u64>,
) -> Result<(fs::File, Download, u64), String> {
    if let Ok(mut file) = fs::OpenOptions::new().read(true).write(true).open(part) {
        let mut check = Download::new(sha256, size);
        let mut received = 0u64;
        let mut buf = [0u8; 32 * 1024];
        let ok = loop {
            match file.read(&mut buf) {
                Ok(0) => break true,
                Ok(n) => match check.update(&buf[..n]) {
                    Ok(total) => received = total,
                    Err(_) => break false,
                },
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break false,
            }
        };
        if ok && file.seek(SeekFrom::Start(received)).is_ok() {
            let _ = file.set_len(received);
            return Ok((file, check, received));
        }
        drop(file);
        let _ = fs::remove_file(part);
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(part)
        .map_err(|e| e.to_string())?;
    Ok((file, Download::new(sha256, size), 0))
}

/// Display version matching desktop `native::updater::display_version()`:
/// reads the packaged `nsh-updater.json` version on Android (cached once),
/// falling back to `CARGO_PKG_VERSION` in dev/tests.
pub fn display_version() -> &'static str {
    #[cfg(target_os = "android")]
    {
        static VER: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        VER.get_or_init(|| {
            android::shipped_version().unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned())
        })
        .as_str()
    }
    #[cfg(not(target_os = "android"))]
    {
        env!("CARGO_PKG_VERSION")
    }
}

/// Checks whether a newer release is available on Android (`Unavailable` elsewhere).
pub fn check_for_update(
    locale_tag: &str,
    fallback_flag: &Arc<AtomicBool>,
) -> Result<CheckOutcome, UpdateError> {
    #[cfg(target_os = "android")]
    {
        android::check_for_update(locale_tag, fallback_flag)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (locale_tag, fallback_flag);
        Ok(CheckOutcome::Unavailable)
    }
}

/// Downloads, verifies (SHA-256 + ZIP/EOCD), and stages the APK for `UpdateApkProvider`.
/// Returns `Ok(None)` if cancelled by `progress.cancel`.
pub fn download_and_stage(
    pending: &PendingUpdate,
    locale_tag: &str,
    progress: &DownloadProgress,
) -> Result<Option<PathBuf>, UpdateError> {
    #[cfg(target_os = "android")]
    {
        android::download_and_stage(pending, locale_tag, progress)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (pending, locale_tag, progress);
        Err(UpdateError::new(
            UpdateFailureStage::Download,
            "not running on Android",
            false,
        ))
    }
}

/// Launches Android's system package installer for a staged APK, or signals
/// `PermissionRequired` when "Install unknown apps" is not granted yet.
pub fn launch_installer(staged_path: &Path) -> Result<InstallOutcome, UpdateError> {
    #[cfg(target_os = "android")]
    {
        android::launch_installer(staged_path)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = staged_path;
        Err(UpdateError::new(
            UpdateFailureStage::Install,
            "not running on Android",
            false,
        ))
    }
}

/// Checks whether the app currently holds Android's `REQUEST_INSTALL_PACKAGES` grant.
pub fn can_request_package_installs() -> bool {
    #[cfg(target_os = "android")]
    {
        android::can_request_package_installs()
    }
    #[cfg(not(target_os = "android"))]
    {
        false
    }
}

/// Opens Android's "Install unknown apps" settings page for this app.
pub fn open_install_permission_settings() -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        android::open_install_permission_settings()
    }
    #[cfg(not(target_os = "android"))]
    {
        Err("not running on Android".to_owned())
    }
}

#[cfg(target_os = "android")]
mod android {
    use super::*;
    use jni::JNIEnv;
    use jni::JavaVM;
    use jni::objects::{JByteArray, JObject, JString, JValue};

    const FLAG_GRANT_READ_URI_PERMISSION: i32 = 1;
    const FLAG_ACTIVITY_NEW_TASK: i32 = 0x1000_0000;
    const MAX_REDIRECTS: usize = 6;
    const MIRROR_CONNECT_MS: i32 = 6_000;
    const MIRROR_READ_MS: i32 = 12_000;
    const GITHUB_CONNECT_MS: i32 = 15_000;
    const GITHUB_READ_MS: i32 = 45_000;
    const DOWNLOAD_CONNECT_MS: i32 = 15_000;
    const DOWNLOAD_READ_MS: i32 = 30_000;

    fn with_android<R>(
        f: impl FnOnce(&mut JNIEnv<'_>, &JObject<'_>) -> Result<R, String>,
    ) -> Result<R, String> {
        let ctx = ndk_context::android_context();
        let vm_ptr = ctx.vm();
        let app_ptr = ctx.context();
        if vm_ptr.is_null() || app_ptr.is_null() {
            return Err("Android context is unavailable".to_owned());
        }
        // SAFETY: NSH initializes `ndk_context` once with process-lived JavaVM
        // and application Context global ref before app code runs.
        let vm = unsafe { JavaVM::from_raw(vm_ptr.cast()) }.map_err(|e| e.to_string())?;
        let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
        let app_obj = std::mem::ManuallyDrop::new(unsafe { JObject::from_raw(app_ptr.cast()) });
        let out = f(&mut env, &app_obj);
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_describe();
            let _ = env.exception_clear();
        }
        out
    }

    fn take_java_err(env: &mut JNIEnv<'_>, prefix: &str, err: jni::errors::Error) -> String {
        let mut detail = String::new();
        if env.exception_check().unwrap_or(false) {
            if let Ok(throwable) = env.exception_occurred() {
                let _ = env.exception_clear();
                if let Ok(msg_val) = env.call_method(&throwable, "toString", "()Ljava/lang/String;", &[]) {
                    if let Ok(obj) = msg_val.l() {
                        if !obj.is_null() {
                            if let Ok(s) = env.get_string(&JString::from(obj)) {
                                detail = String::from(s);
                            }
                        }
                    }
                }
            } else {
                let _ = env.exception_clear();
            }
        }
        if detail.is_empty() {
            format!("{prefix}: {err}")
        } else {
            format!("{prefix}: {detail}")
        }
    }

    fn jobj_to_string(env: &mut JNIEnv<'_>, obj: JObject<'_>) -> Option<String> {
        if obj.is_null() {
            return None;
        }
        let jstr = JString::from(obj);
        env.get_string(&jstr).ok().map(String::from)
    }

    fn get_string_method(
        env: &mut JNIEnv<'_>,
        obj: &JObject<'_>,
        name: &str,
    ) -> Result<String, String> {
        let val = env
            .call_method(obj, name, "()Ljava/lang/String;", &[])
            .map_err(|e| take_java_err(env, name, e))?
            .l()
            .map_err(|e| e.to_string())?;
        if val.is_null() {
            return Err(format!("{name} returned null"));
        }
        let jstr = JString::from(val);
        let s = env.get_string(&jstr).map_err(|e| e.to_string())?;
        Ok(String::from(s))
    }

    fn shipped_config() -> Result<Config, String> {
        let raw = with_android(|env, context| {
            let assets = env
                .call_method(context, "getAssets", "()Landroid/content/res/AssetManager;", &[])
                .map_err(|e| take_java_err(env, "getAssets", e))?
                .l()
                .map_err(|e| e.to_string())?;
            let path = env.new_string(CONFIG_ASSET).map_err(|e| e.to_string())?;
            let stream = env
                .call_method(
                    &assets,
                    "open",
                    "(Ljava/lang/String;)Ljava/io/InputStream;",
                    &[JValue::Object(&path)],
                )
                .map_err(|e| take_java_err(env, "assets.open", e))?
                .l()
                .map_err(|e| e.to_string())?;
            let bytes = read_java_stream_all(env, &stream, MAX_MANIFEST_BYTES);
            let _ = env.call_method(&stream, "close", "()V", &[]);
            bytes
        })?;
        Config::parse(&raw).map_err(|e| e.to_string())
    }

    pub(super) fn shipped_version() -> Option<String> {
        shipped_config().ok().map(|c| c.version)
    }

    fn cache_root() -> Result<PathBuf, String> {
        let path = with_android(|env, context| {
            let dir = env
                .call_method(context, "getCacheDir", "()Ljava/io/File;", &[])
                .map_err(|e| take_java_err(env, "getCacheDir", e))?
                .l()
                .map_err(|e| e.to_string())?;
            get_string_method(env, &dir, "getAbsolutePath")
        })?;
        Ok(PathBuf::from(path))
    }

    fn app_package_name(env: &mut JNIEnv<'_>, context: &JObject<'_>) -> Result<String, String> {
        get_string_method(env, context, "getPackageName")
    }

    fn check_provider_registered(env: &mut JNIEnv<'_>, context: &JObject<'_>) -> bool {
        let pkg = match app_package_name(env, context) {
            Ok(p) => p,
            Err(_) => return false,
        };
        let authority = format!("{pkg}.nsh-updater");
        let Ok(pm) = env
            .call_method(
                context,
                "getPackageManager",
                "()Landroid/content/pm/PackageManager;",
                &[],
            )
            .and_then(|v| v.l())
        else {
            return false;
        };
        let Ok(auth_j) = env.new_string(&authority) else {
            return false;
        };
        let Ok(info) = env
            .call_method(
                &pm,
                "resolveContentProvider",
                "(Ljava/lang/String;I)Landroid/content/pm/ProviderInfo;",
                &[JValue::Object(&auth_j), JValue::Int(0)],
            )
            .and_then(|v| v.l())
        else {
            let _ = env.exception_clear();
            return false;
        };
        if info.is_null() {
            return false;
        }
        let name = env
            .get_field(&info, "name", "Ljava/lang/String;")
            .and_then(|v| v.l())
            .ok()
            .and_then(|o| jobj_to_string(env, o))
            .unwrap_or_default();
        let exported = env
            .get_field(&info, "exported", "Z")
            .and_then(|v| v.z())
            .unwrap_or(true);
        let grant_uri = env
            .get_field(&info, "grantUriPermissions", "Z")
            .and_then(|v| v.z())
            .unwrap_or(false);
        name == PROVIDER_CLASS && !exported && grant_uri
    }

    pub fn can_request_package_installs() -> bool {
        with_android(|env, context| {
            let pm = env
                .call_method(
                    context,
                    "getPackageManager",
                    "()Landroid/content/pm/PackageManager;",
                    &[],
                )
                .map_err(|e| take_java_err(env, "getPackageManager", e))?
                .l()
                .map_err(|e| e.to_string())?;
            let allowed = env
                .call_method(&pm, "canRequestPackageInstalls", "()Z", &[])
                .map_err(|e| take_java_err(env, "canRequestPackageInstalls", e))?
                .z()
                .map_err(|e| e.to_string())?;
            Ok(allowed)
        })
        .unwrap_or(false)
    }

    fn read_java_stream_all(
        env: &mut JNIEnv<'_>,
        stream: &JObject<'_>,
        limit: usize,
    ) -> Result<Vec<u8>, String> {
        let jbuf: JByteArray<'_> = env.new_byte_array(16 * 1024).map_err(|e| e.to_string())?;
        let mut scratch = vec![0i8; 16 * 1024];
        let mut out = Vec::new();
        loop {
            let n = env
                .call_method(stream, "read", "([B)I", &[JValue::Object(&jbuf)])
                .map_err(|e| take_java_err(env, "stream.read", e))?
                .i()
                .map_err(|e| e.to_string())?;
            if n <= 0 {
                break;
            }
            let count = n as usize;
            if out.len() + count > limit {
                return Err("response exceeds size limit".to_owned());
            }
            env.get_byte_array_region(&jbuf, 0, &mut scratch[..count])
                .map_err(|e| e.to_string())?;
            // SAFETY: `i8` and `u8` have identical layout and alignment.
            let bytes = unsafe { std::slice::from_raw_parts(scratch.as_ptr().cast::<u8>(), count) };
            out.extend_from_slice(bytes);
        }
        Ok(out)
    }

    fn http_open<'local>(
        env: &mut JNIEnv<'local>,
        initial_url: &str,
        from_offset: u64,
        connect_ms: i32,
        read_ms: i32,
        cancel: Option<&AtomicBool>,
    ) -> Result<(JObject<'local>, i32, Option<u64>, Option<u64>), String> {
        let mut current = initial_url.to_owned();
        for _ in 0..=MAX_REDIRECTS {
            if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                return Err("CANCELLED".to_owned());
            }
            let url_str = env.new_string(&current).map_err(|e| e.to_string())?;
            let url_obj = env
                .new_object("java/net/URL", "(Ljava/lang/String;)V", &[JValue::Object(&url_str)])
                .map_err(|e| take_java_err(env, "new URL", e))?;
            let conn = env
                .call_method(&url_obj, "openConnection", "()Ljava/net/URLConnection;", &[])
                .map_err(|e| take_java_err(env, "openConnection", e))?
                .l()
                .map_err(|e| e.to_string())?;
            let method = env.new_string("GET").map_err(|e| e.to_string())?;
            let _ = env.call_method(
                &conn,
                "setRequestMethod",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&method)],
            );
            let _ = env.call_method(&conn, "setConnectTimeout", "(I)V", &[JValue::Int(connect_ms)]);
            let _ = env.call_method(&conn, "setReadTimeout", "(I)V", &[JValue::Int(read_ms)]);
            let _ = env.call_method(&conn, "setInstanceFollowRedirects", "(Z)V", &[JValue::Bool(0)]);
            let _ = env.call_method(&conn, "setUseCaches", "(Z)V", &[JValue::Bool(0)]);
            let ae_k = env.new_string("Accept-Encoding").map_err(|e| e.to_string())?;
            let ae_v = env.new_string("identity").map_err(|e| e.to_string())?;
            let _ = env.call_method(
                &conn,
                "setRequestProperty",
                "(Ljava/lang/String;Ljava/lang/String;)V",
                &[JValue::Object(&ae_k), JValue::Object(&ae_v)],
            );
            let ua_k = env.new_string("User-Agent").map_err(|e| e.to_string())?;
            let ua_v = env
                .new_string(concat!("Yard-Mobile/", env!("CARGO_PKG_VERSION")))
                .map_err(|e| e.to_string())?;
            let _ = env.call_method(
                &conn,
                "setRequestProperty",
                "(Ljava/lang/String;Ljava/lang/String;)V",
                &[JValue::Object(&ua_k), JValue::Object(&ua_v)],
            );
            if from_offset > 0 {
                let rk = env.new_string("Range").map_err(|e| e.to_string())?;
                let rv = env
                    .new_string(format!("bytes={from_offset}-"))
                    .map_err(|e| e.to_string())?;
                let _ = env.call_method(
                    &conn,
                    "setRequestProperty",
                    "(Ljava/lang/String;Ljava/lang/String;)V",
                    &[JValue::Object(&rk), JValue::Object(&rv)],
                );
            }
            let code = env
                .call_method(&conn, "getResponseCode", "()I", &[])
                .map_err(|e| take_java_err(env, "getResponseCode", e))?
                .i()
                .map_err(|e| e.to_string())?;
            if matches!(code, 301 | 302 | 303 | 307 | 308) {
                let loc_k = env.new_string("Location").map_err(|e| e.to_string())?;
                let loc_obj = env
                    .call_method(
                        &conn,
                        "getHeaderField",
                        "(Ljava/lang/String;)Ljava/lang/String;",
                        &[JValue::Object(&loc_k)],
                    )
                    .map_err(|e| take_java_err(env, "getHeaderField", e))?
                    .l()
                    .map_err(|e| e.to_string())?;
                let _ = env.call_method(&conn, "disconnect", "()V", &[]);
                if loc_obj.is_null() {
                    return Err(format!("HTTP {code} without Location"));
                }
                let loc_str = String::from(
                    env.get_string(&JString::from(loc_obj))
                        .map_err(|e| e.to_string())?,
                );
                let loc_j = env.new_string(&loc_str).map_err(|e| e.to_string())?;
                let resolved = env
                    .new_object(
                        "java/net/URL",
                        "(Ljava/net/URL;Ljava/lang/String;)V",
                        &[JValue::Object(&url_obj), JValue::Object(&loc_j)],
                    )
                    .map_err(|e| take_java_err(env, "resolve redirect URL", e))?;
                current = get_string_method(env, &resolved, "toString")?;
                continue;
            }
            if code == 416 {
                let _ = env.call_method(&conn, "disconnect", "()V", &[]);
                return Err("HTTP 416".to_owned());
            }
            if !(200..300).contains(&code) {
                let _ = env.call_method(&conn, "disconnect", "()V", &[]);
                return Err(format!("HTTP {code}"));
            }
            let (start, total) = if code == 206 {
                let cr_k = env.new_string("Content-Range").map_err(|e| e.to_string())?;
                let cr_obj = env
                    .call_method(
                        &conn,
                        "getHeaderField",
                        "(Ljava/lang/String;)Ljava/lang/String;",
                        &[JValue::Object(&cr_k)],
                    )
                    .ok()
                    .and_then(|v| v.l().ok())
                    .filter(|o| !o.is_null());
                let cr_str = cr_obj.and_then(|o| jobj_to_string(env, o));
                let start = cr_str.as_deref().and_then(parse_content_range_start);
                let total = cr_str.as_deref().and_then(parse_content_range_total);
                (start, total)
            } else {
                let len = env
                    .call_method(&conn, "getContentLengthLong", "()J", &[])
                    .ok()
                    .and_then(|v| v.j().ok())
                    .filter(|&l| l > 0)
                    .map(|l| l as u64);
                (Some(0), len)
            };
            return Ok((conn, code, start, total));
        }
        Err("too many HTTP redirects".to_owned())
    }

    fn http_get_all(channel: UpdateChannel, url: &str) -> Result<Vec<u8>, String> {
        let (connect_ms, read_ms) = match channel {
            UpdateChannel::Mirror => (MIRROR_CONNECT_MS, MIRROR_READ_MS),
            UpdateChannel::GitHub => (GITHUB_CONNECT_MS, GITHUB_READ_MS),
        };
        with_android(|env, _context| {
            let (conn, _code, _start, _total) =
                http_open(env, url, 0, connect_ms, read_ms, None)?;
            let stream = env
                .call_method(&conn, "getInputStream", "()Ljava/io/InputStream;", &[])
                .map_err(|e| take_java_err(env, "getInputStream", e))?
                .l()
                .map_err(|e| e.to_string())?;
            let bytes = read_java_stream_all(env, &stream, MAX_MANIFEST_BYTES);
            let _ = env.call_method(&stream, "close", "()V", &[]);
            let _ = env.call_method(&conn, "disconnect", "()V", &[]);
            bytes
        })
    }

    pub fn check_for_update(
        locale_tag: &str,
        fallback_flag: &Arc<AtomicBool>,
    ) -> Result<CheckOutcome, UpdateError> {
        let Ok(config) = shipped_config() else {
            return Ok(CheckOutcome::Unavailable);
        };
        let can_install_apk = with_android(|env, context| Ok(check_provider_registered(env, context)))
            .unwrap_or(false);
        check_with_fetcher(
            &config,
            locale_tag,
            can_install_apk,
            std::env::consts::ARCH,
            http_get_all,
            || fallback_flag.store(true, Ordering::Release),
        )
    }

    fn stream_download_once(
        url: &str,
        sha256: &str,
        size: Option<u64>,
        part: &Path,
        progress: &DownloadProgress,
    ) -> Result<(), UpdateError> {
        let (mut file, mut check, mut offset) = open_or_resume_part(part, sha256, size)
            .map_err(|e| UpdateError::new(UpdateFailureStage::Download, e, false))?;
        if offset > 0 {
            progress.resuming.store(true, Ordering::Release);
            progress.received.store(offset, Ordering::Release);
        } else {
            progress.resuming.store(false, Ordering::Release);
            progress.received.store(0, Ordering::Release);
        }
        if let Some(s) = size {
            progress.total.store(s, Ordering::Release);
        }

        let transfer = with_android(|env, _context| {
            let open = http_open(
                env,
                url,
                offset,
                DOWNLOAD_CONNECT_MS,
                DOWNLOAD_READ_MS,
                Some(&progress.cancel),
            );
            let (conn, code, start, server_total) = match open {
                Ok(v) => v,
                Err(err) if err == "HTTP 416" && offset > 0 => {
                    // Partial file might already be complete (when manifest omitted size).
                    let _ = file.flush();
                    let finished = check.finish().is_ok();
                    if finished {
                        return Ok(());
                    }
                    let _ = fs::remove_file(part);
                    return Err("RESTART_FRESH".to_owned());
                }
                Err(err) => return Err(err),
            };
            if code == 200 && offset > 0 {
                // Server ignored Range header; restart from byte 0.
                file.set_len(0).map_err(|e| e.to_string())?;
                file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
                check = Download::new(sha256, size);
                offset = 0;
                progress.resuming.store(false, Ordering::Release);
                progress.received.store(0, Ordering::Release);
            } else if code == 206 {
                if let Some(s) = start {
                    if s != offset {
                        let _ = env.call_method(&conn, "disconnect", "()V", &[]);
                        return Err("unexpected Content-Range offset".to_owned());
                    }
                }
            }
            if size.is_none() {
                if let Some(total) = server_total {
                    progress.total.store(total, Ordering::Release);
                }
            }

            let stream = env
                .call_method(&conn, "getInputStream", "()Ljava/io/InputStream;", &[])
                .map_err(|e| take_java_err(env, "getInputStream", e))?
                .l()
                .map_err(|e| e.to_string())?;
            let jbuf: JByteArray<'_> = env.new_byte_array(64 * 1024).map_err(|e| e.to_string())?;
            let mut scratch = vec![0i8; 64 * 1024];

            let loop_res = loop {
                if progress.cancel.load(Ordering::Acquire) {
                    break Err("CANCELLED".to_owned());
                }
                let n = env
                    .call_method(&stream, "read", "([B)I", &[JValue::Object(&jbuf)])
                    .map_err(|e| take_java_err(env, "stream.read", e))?
                    .i()
                    .map_err(|e| e.to_string())?;
                if n <= 0 {
                    break Ok(());
                }
                let count = n as usize;
                env.get_byte_array_region(&jbuf, 0, &mut scratch[..count])
                    .map_err(|e| e.to_string())?;
                // SAFETY: `i8` and `u8` have identical layout and alignment.
                let chunk = unsafe { std::slice::from_raw_parts(scratch.as_ptr().cast::<u8>(), count) };
                let received = check.update(chunk).map_err(|e| e.to_string())?;
                file.write_all(chunk).map_err(|e| e.to_string())?;
                progress.received.store(received, Ordering::Release);
            };
            let _ = env.call_method(&stream, "close", "()V", &[]);
            let _ = env.call_method(&conn, "disconnect", "()V", &[]);
            let _ = file.flush();
            loop_res?;
            check.finish().map_err(|e| format!("SHA-256: {e}"))?;
            Ok(())
        });

        drop(file);
        match transfer {
            Ok(()) => Ok(()),
            Err(err) if err == "CANCELLED" => {
                Err(UpdateError::new(UpdateFailureStage::Download, err, true))
            }
            Err(err) if err == "RESTART_FRESH" => {
                stream_download_once(url, sha256, size, part, progress)
            }
            Err(err) => {
                let is_verify = err.contains("SHA-256") || err.contains("digest");
                if is_verify {
                    let _ = fs::remove_file(part);
                }
                Err(UpdateError::new(
                    if is_verify {
                        UpdateFailureStage::Verify
                    } else {
                        UpdateFailureStage::Download
                    },
                    err,
                    true,
                ))
            }
        }
    }

    pub fn download_and_stage(
        pending: &PendingUpdate,
        locale_tag: &str,
        progress: &DownloadProgress,
    ) -> Result<Option<PathBuf>, UpdateError> {
        let sha = pending
            .sha256
            .as_deref()
            .ok_or_else(|| UpdateError::new(UpdateFailureStage::Download, "no update archive", false))?;
        let root = cache_root().map_err(|e| UpdateError::new(UpdateFailureStage::Download, e, false))?;
        let dl_dir = root.join(DOWNLOAD_SUBDIR);
        let staging_dir = root.join(STAGING_SUBDIR);
        fs::create_dir_all(&dl_dir)
            .map_err(|e| UpdateError::new(UpdateFailureStage::Download, e.to_string(), false))?;
        let part = part_path_for(&dl_dir, sha);
        cleanup_old_parts(&dl_dir, Some(&part));

        let mut dl_res = stream_download_once(&pending.url, sha, pending.size, &part, progress);
        if let Err(ref err) = dl_res {
            if progress.cancel.load(Ordering::Acquire) || err.raw == "CANCELLED" {
                return Ok(None);
            }
            // If downloading from mirror failed, retry once from GitHub Releases.
            if pending.channel == UpdateChannel::Mirror {
                if let Ok(config) = shipped_config() {
                    if !config.manifest_url().is_empty() {
                        progress.fallback_to_github.store(true, Ordering::Release);
                        if let Ok(CheckOutcome::Available(gh)) = check_single_channel(
                            &config,
                            UpdateChannel::GitHub,
                            locale_tag,
                            true,
                            std::env::consts::ARCH,
                            &mut http_get_all,
                        ) {
                            if let Some(gh_sha) = gh.sha256.as_deref() {
                                let gh_part = part_path_for(&dl_dir, gh_sha);
                                dl_res = stream_download_once(
                                    &gh.url,
                                    gh_sha,
                                    gh.size,
                                    &gh_part,
                                    progress,
                                );
                                if dl_res.is_ok() {
                                    return finalize_staged(
                                        &gh_part,
                                        &staging_dir,
                                        gh_sha,
                                        gh.size,
                                        progress,
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }

        if progress.cancel.load(Ordering::Acquire) {
            return Ok(None);
        }
        dl_res?;
        finalize_staged(&part, &staging_dir, sha, pending.size, progress)
    }

    fn finalize_staged(
        part: &Path,
        staging_dir: &Path,
        sha256: &str,
        size: Option<u64>,
        progress: &DownloadProgress,
    ) -> Result<Option<PathBuf>, UpdateError> {
        progress.verifying.store(true, Ordering::Release);
        let staged = nsh_updater::apk::stage_apk(part, staging_dir, sha256, size).map_err(|e| {
            let _ = fs::remove_file(part);
            UpdateError::new(UpdateFailureStage::Verify, e.to_string(), true)
        })?;
        nsh_updater::apk::prune_staged_apks(staging_dir, Some(&staged));
        let _ = fs::remove_file(part);
        Ok(Some(staged))
    }

    pub fn launch_installer(staged_path: &Path) -> Result<InstallOutcome, UpdateError> {
        let path_str = staged_path
            .to_str()
            .ok_or_else(|| UpdateError::new(UpdateFailureStage::Install, "invalid APK path", false))?
            .to_owned();
        let file_name = staged_path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| UpdateError::new(UpdateFailureStage::Install, "invalid APK name", false))?
            .to_owned();
        with_android(|env, context| {
            if !check_provider_registered(env, context) {
                return Err("UpdateApkProvider is not registered".to_owned());
            }
            let pkg = app_package_name(env, context)?;
            let pm = env
                .call_method(
                    context,
                    "getPackageManager",
                    "()Landroid/content/pm/PackageManager;",
                    &[],
                )
                .map_err(|e| take_java_err(env, "getPackageManager", e))?
                .l()
                .map_err(|e| e.to_string())?;
            let path_j = env.new_string(&path_str).map_err(|e| e.to_string())?;
            let archive = env
                .call_method(
                    &pm,
                    "getPackageArchiveInfo",
                    "(Ljava/lang/String;I)Landroid/content/pm/PackageInfo;",
                    &[JValue::Object(&path_j), JValue::Int(0)],
                )
                .map_err(|e| take_java_err(env, "getPackageArchiveInfo", e))?
                .l()
                .map_err(|e| e.to_string())?;
            if archive.is_null() {
                return Err("downloaded APK is not a valid ZIP archive".to_owned());
            }
            let archive_pkg = env
                .get_field(&archive, "packageName", "Ljava/lang/String;")
                .and_then(|v| v.l())
                .ok()
                .and_then(|o| jobj_to_string(env, o))
                .unwrap_or_default();
            if archive_pkg != pkg {
                return Err("downloaded APK package does not match this app".to_owned());
            }
            let allowed = env
                .call_method(&pm, "canRequestPackageInstalls", "()Z", &[])
                .map_err(|e| take_java_err(env, "canRequestPackageInstalls", e))?
                .z()
                .map_err(|e| e.to_string())?;
            if !allowed {
                return Ok(InstallOutcome::PermissionRequired);
            }
            let builder = env
                .new_object("android/net/Uri$Builder", "()V", &[])
                .map_err(|e| take_java_err(env, "new Uri.Builder", e))?;
            let scheme = env.new_string("content").map_err(|e| e.to_string())?;
            let auth = env
                .new_string(format!("{pkg}.nsh-updater"))
                .map_err(|e| e.to_string())?;
            let fname = env.new_string(&file_name).map_err(|e| e.to_string())?;
            let builder = env
                .call_method(
                    &builder,
                    "scheme",
                    "(Ljava/lang/String;)Landroid/net/Uri$Builder;",
                    &[JValue::Object(&scheme)],
                )
                .and_then(|v| v.l())
                .map_err(|e| take_java_err(env, "scheme", e))?;
            let builder = env
                .call_method(
                    &builder,
                    "authority",
                    "(Ljava/lang/String;)Landroid/net/Uri$Builder;",
                    &[JValue::Object(&auth)],
                )
                .and_then(|v| v.l())
                .map_err(|e| take_java_err(env, "authority", e))?;
            let builder = env
                .call_method(
                    &builder,
                    "appendPath",
                    "(Ljava/lang/String;)Landroid/net/Uri$Builder;",
                    &[JValue::Object(&fname)],
                )
                .and_then(|v| v.l())
                .map_err(|e| take_java_err(env, "appendPath", e))?;
            let uri = env
                .call_method(&builder, "build", "()Landroid/net/Uri;", &[])
                .and_then(|v| v.l())
                .map_err(|e| take_java_err(env, "uri.build", e))?;
            let action = env
                .new_string("android.intent.action.VIEW")
                .map_err(|e| e.to_string())?;
            let intent = env
                .new_object(
                    "android/content/Intent",
                    "(Ljava/lang/String;)V",
                    &[JValue::Object(&action)],
                )
                .map_err(|e| take_java_err(env, "new Intent", e))?;
            let mime = env.new_string(APK_MIME).map_err(|e| e.to_string())?;
            let _ = env
                .call_method(
                    &intent,
                    "setDataAndType",
                    "(Landroid/net/Uri;Ljava/lang/String;)Landroid/content/Intent;",
                    &[JValue::Object(&uri), JValue::Object(&mime)],
                )
                .map_err(|e| take_java_err(env, "setDataAndType", e))?;
            let clip = env
                .call_static_method(
                    "android/content/ClipData",
                    "newRawUri",
                    "(Ljava/lang/CharSequence;Landroid/net/Uri;)Landroid/content/ClipData;",
                    &[JValue::Object(&JObject::null()), JValue::Object(&uri)],
                )
                .and_then(|v| v.l())
                .map_err(|e| take_java_err(env, "ClipData.newRawUri", e))?;
            let _ = env.call_method(
                &intent,
                "setClipData",
                "(Landroid/content/ClipData;)V",
                &[JValue::Object(&clip)],
            );
            let _ = env.call_method(
                &intent,
                "addFlags",
                "(I)Landroid/content/Intent;",
                &[JValue::Int(FLAG_GRANT_READ_URI_PERMISSION | FLAG_ACTIVITY_NEW_TASK)],
            );
            env.call_method(
                context,
                "startActivity",
                "(Landroid/content/Intent;)V",
                &[JValue::Object(&intent)],
            )
            .map_err(|e| take_java_err(env, "startActivity", e))?;
            Ok(InstallOutcome::Launched)
        })
        .map_err(|e| UpdateError::new(UpdateFailureStage::Install, e, true))
    }

    pub fn open_install_permission_settings() -> Result<(), String> {
        with_android(|env, context| {
            let pkg = app_package_name(env, context)?;
            let scheme = env.new_string("package").map_err(|e| e.to_string())?;
            let ssp = env.new_string(&pkg).map_err(|e| e.to_string())?;
            let uri = env
                .call_static_method(
                    "android/net/Uri",
                    "fromParts",
                    "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Landroid/net/Uri;",
                    &[
                        JValue::Object(&scheme),
                        JValue::Object(&ssp),
                        JValue::Object(&JObject::null()),
                    ],
                )
                .and_then(|v| v.l())
                .map_err(|e| take_java_err(env, "Uri.fromParts", e))?;
            let try_action = |env: &mut JNIEnv<'_>, action_name: &str| -> Result<(), String> {
                let action = env.new_string(action_name).map_err(|e| e.to_string())?;
                let intent = env
                    .new_object(
                        "android/content/Intent",
                        "(Ljava/lang/String;Landroid/net/Uri;)V",
                        &[JValue::Object(&action), JValue::Object(&uri)],
                    )
                    .map_err(|e| take_java_err(env, "new Intent", e))?;
                let _ = env.call_method(
                    &intent,
                    "addFlags",
                    "(I)Landroid/content/Intent;",
                    &[JValue::Int(FLAG_ACTIVITY_NEW_TASK)],
                );
                env.call_method(
                    context,
                    "startActivity",
                    "(Landroid/content/Intent;)V",
                    &[JValue::Object(&intent)],
                )
                .map_err(|e| take_java_err(env, "startActivity", e))?;
                Ok(())
            };
            if try_action(env, "android.settings.MANAGE_UNKNOWN_APP_SOURCES").is_err() {
                try_action(env, "android.settings.APPLICATION_DETAILS_SETTINGS")?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_speed_and_progress_formatting() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(15 * 1024 * 1024 + 300_000), "15.3 MB");
        assert_eq!(format_speed(0), "—");
        assert_eq!(format_speed(2 * 1024 * 1024), "2.0 MB/s");
        assert_eq!(progress_fraction(0, 0), 0.0);
        assert_eq!(progress_fraction(50, 100), 0.5);
        assert_eq!(progress_fraction(120, 100), 1.0);
        assert_eq!(progress_percent(42, 100), 42);
    }

    #[test]
    fn relative_time_localizes_both_languages() {
        assert_eq!(format_relative_time(Locale::ZhCn, 100, 120), "刚刚");
        assert_eq!(format_relative_time(Locale::En, 100, 120), "just now");
        assert_eq!(format_relative_time(Locale::ZhCn, 100, 400), "5 分钟前");
        assert_eq!(format_relative_time(Locale::En, 100, 400), "5 min ago");
        assert_eq!(format_relative_time(Locale::ZhCn, 0, 7200), "2 小时前");
        assert_eq!(format_relative_time(Locale::En, 0, 172_800), "2 d ago");
    }

    #[test]
    fn error_localization_maps_common_failures() {
        assert_eq!(
            localize_error(Locale::ZhCn, "HTTP 502"),
            "服务器返回异常（HTTP 502）"
        );
        assert_eq!(
            localize_error(Locale::En, "HTTP 404"),
            "Server error (HTTP 404)"
        );
        assert_eq!(
            localize_error(Locale::ZhCn, "SocketTimeoutException: timed out"),
            "连接更新服务器超时，请稍后重试"
        );
        assert_eq!(
            localize_error(Locale::En, "manifest signature invalid"),
            "Manifest signature verification failed; update aborted"
        );
        assert_eq!(
            localize_error(Locale::ZhCn, "SHA-256 digest mismatch"),
            "安装包 SHA-256 校验失败，请重新下载"
        );
        assert_eq!(
            localize_error(Locale::En, "downloaded APK package does not match this app"),
            "APK package ID does not match this app"
        );
    }

    #[test]
    fn parses_content_range_headers() {
        assert_eq!(parse_content_range_start("bytes 1024-4095/8192"), Some(1024));
        assert_eq!(parse_content_range_total("bytes 1024-4095/8192"), Some(8192));
        assert_eq!(parse_content_range_total("bytes 1024-4095/*"), None);
        assert_eq!(parse_content_range_start("invalid"), None);
    }

    #[test]
    fn select_channels_prefers_mirror_then_github() {
        let raw = br#"{
            "id": "com.skyland.neoyard.mobile",
            "version": "0.0.32",
            "github": "skyland-zero/neo-yard",
            "channels": { "mirror": "https://dl.skyland.bond/latest.json" },
            "publicKey": "C9vXiJdI3Ab1MHPvyUde/MuZf+88Lr/hByc7rWpw2SU="
        }"#;
        let cfg = Config::parse(raw).expect("parse updater config");
        let list = select_channels(&cfg);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].0, UpdateChannel::Mirror);
        assert_eq!(list[1].0, UpdateChannel::GitHub);
    }

    #[test]
    fn check_with_fetcher_falls_back_from_mirror_to_github() {
        let raw = br#"{
            "id": "com.skyland.neoyard.mobile",
            "version": "0.0.32",
            "github": "skyland-zero/neo-yard",
            "channels": { "mirror": "https://dl.skyland.bond/latest.json" },
            "publicKey": "C9vXiJdI3Ab1MHPvyUde/MuZf+88Lr/hByc7rWpw2SU="
        }"#;
        let cfg = Config::parse(raw).expect("parse dual-channel config");
        let mut fallback_called = false;
        let mut seen_urls = Vec::new();
        let err = check_with_fetcher(
            &cfg,
            "zh-CN",
            true,
            "x86_64",
            |channel, url| {
                seen_urls.push((channel, url.to_owned()));
                match channel {
                    UpdateChannel::Mirror => Err("timed out".to_owned()),
                    UpdateChannel::GitHub => Ok(b"{\"id\":\"com.skyland.neoyard.mobile\"}".to_vec()),
                }
            },
            || fallback_called = true,
        )
        .expect_err("unsigned GitHub response fails signature check after fallback");
        assert!(fallback_called);
        assert_eq!(seen_urls[0].0, UpdateChannel::Mirror);
        assert!(seen_urls.iter().any(|(ch, url)| {
            *ch == UpdateChannel::GitHub && url.contains("github.com/skyland-zero/neo-yard")
        }));
        assert_eq!(err.stage, UpdateFailureStage::Check);
    }

    #[test]
    fn resume_part_reuses_existing_bytes_and_cleans_stale() {
        let dir = std::env::temp_dir().join(format!(
            "yard-mobile-updater-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let keep = part_path_for(&dir, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        let stale = part_path_for(&dir, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
        fs::write(&keep, b"hello").unwrap();
        fs::write(&stale, b"old").unwrap();
        cleanup_old_parts(&dir, Some(&keep));
        assert!(keep.exists());
        assert!(!stale.exists());

        let sha = nsh_updater::sha256(b"hello world");
        let (_file, _dl, offset) = open_or_resume_part(&keep, &sha, Some(11)).unwrap();
        assert_eq!(offset, 5);
        let _ = fs::remove_dir_all(&dir);
    }
}
