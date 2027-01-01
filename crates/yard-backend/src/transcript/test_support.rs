//! Shared temp-file helpers for transcript adapter tests.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use yard_core::{TranscriptCursor, TranscriptTailResult};

use super::tail::tail_events;

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

pub(crate) struct TempDir {
    pub(crate) path: PathBuf,
}

impl TempDir {
    pub(crate) fn new(tag: &str) -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "neo-yard-transcript-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    pub(crate) fn path_for(&self, relative: &str) -> PathBuf {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        path
    }

    pub(crate) fn write(&self, relative: &str, content: &str) -> PathBuf {
        let path = self.path_for(relative);
        fs::write(&path, content).expect("write temp file");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub(crate) fn append(path: &Path, content: &str) {
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(path)
        .expect("open append");
    file.write_all(content.as_bytes()).expect("append");
}

pub(crate) fn tail(
    path: &Path,
    cursor: Option<&TranscriptCursor>,
    max_items: usize,
) -> TranscriptTailResult {
    tail_events(&path.to_string_lossy(), cursor, max_items).expect("tail_events")
}

pub(crate) fn set_mtime(path: &Path, ms: u64) {
    let time = UNIX_EPOCH + Duration::from_millis(ms);
    let file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open for mtime");
    file.set_modified(time).expect("set mtime");
}
