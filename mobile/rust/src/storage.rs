//! Small filesystem helpers shared by the JSON-persisted stores.

use serde::Serialize;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Serialize `value` as pretty JSON and atomically replace `path`.
pub(crate) fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let mut data =
        serde_json::to_vec_pretty(value).map_err(|e| format!("failed to serialize JSON: {e}"))?;
    data.push(b'\n');
    write_bytes_atomic(path, &data, false)
}

/// Durably and atomically replace `path` with `data`:
/// unique temp file -> `write_all` -> `sync_all` -> rename -> fsync parent dir.
///
/// A crash or power loss can therefore never leave a truncated / empty file at
/// `path` (an empty `known_hosts.json` would otherwise silently drop every
/// pinned host key). `private` creates the temp file with `0600` on Unix.
pub(crate) fn write_bytes_atomic(path: &Path, data: &[u8], private: bool) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "failed to create directory `{}`: {e}",
                    parent.display()
                )
            })?;
        }
    }

    let tmp = temp_path(path);
    let write_result = (|| -> std::io::Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = private;
        let mut file = options.open(&tmp)?;
        file.write_all(data)?;
        file.sync_all()
    })();
    if let Err(e) = write_result {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "failed to write temporary file `{}`: {e}",
            tmp.display()
        ));
    }

    // `std::fs::rename` replaces an existing destination on every platform
    // (MoveFileExW + MOVEFILE_REPLACE_EXISTING on Windows), so the old file is
    // never deleted before the new one is in place.
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "failed to persist `{}` (rename failed: {err})",
            path.display()
        ));
    }
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        let dir = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        if let Ok(dir) = fs::File::open(dir) {
            let _ = dir.sync_all();
        }
    }
    Ok(())
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(format!(
        ".tmp-{}-{}",
        std::process::id(),
        TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    path.with_file_name(name)
}
