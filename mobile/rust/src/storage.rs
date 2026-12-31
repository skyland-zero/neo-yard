//! Small filesystem helpers shared by the JSON-persisted stores.

use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

/// Serialize `value` as pretty JSON and atomically replace `path`.
pub(crate) fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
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

    let mut data =
        serde_json::to_vec_pretty(value).map_err(|e| format!("failed to serialize JSON: {e}"))?;
    data.push(b'\n');

    let tmp = temp_path(path);
    fs::write(&tmp, &data)
        .map_err(|e| format!("failed to write temporary file `{}`: {e}", tmp.display()))?;

    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(first) => {
            // Windows can refuse to replace an existing file in some states; retry once.
            let _ = fs::remove_file(path);
            match fs::rename(&tmp, path) {
                Ok(()) => Ok(()),
                Err(second) => {
                    let _ = fs::remove_file(&tmp);
                    Err(format!(
                        "failed to persist `{}` (rename failed: {first}; retry failed: {second})",
                        path.display()
                    ))
                }
            }
        }
    }
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(format!(".tmp-{}", std::process::id()));
    path.with_file_name(name)
}
