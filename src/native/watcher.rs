//! Zero-JS-polling local workspace file/Git watcher running on a quiet background thread.
//!
//! Sleeps on a `Condvar` while unfocused or watching a remote SSH project (0% CPU and
//! zero QuickJS timer wakeups), and emits a reactive [`FileSyncEvent`] ONLY when
//! `.git` metadata, root directory entries, or an open editor file actually changes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, UNIX_EPOCH};

use futures_channel::mpsc;
use futures_util::StreamExt;
use nsh_core::prelude::*;
use serde::Serialize;

const POLL_INTERVAL: Duration = Duration::from_millis(2500);

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSyncEvent {
    pub seq: u64,
    pub root: String,
    pub git_changed: bool,
    pub dir_changed: bool,
    pub changed_files: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct WatchConfig {
    root: String,
    file_paths: Vec<String>,
    active: bool,
    generation: u64,
}

struct SharedWatch {
    cfg: Mutex<WatchConfig>,
    cv: Condvar,
}

struct Fingerprint {
    git_sig: String,
    dir_sig: String,
    file_sigs: HashMap<String, String>,
}

fn meta_sig(p: &Path) -> String {
    match std::fs::metadata(p) {
        Ok(m) => {
            let ts = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            format!("{ts}:{}", m.len())
        }
        Err(_) => "-".to_owned(),
    }
}

fn compute_fingerprint(root: &str, file_paths: &[String]) -> Fingerprint {
    let root_p = Path::new(root);
    let git_dir = root_p.join(".git");
    let git_sig = format!(
        "{}|{}|{}",
        meta_sig(&git_dir.join("HEAD")),
        meta_sig(&git_dir.join("index")),
        meta_sig(&git_dir.join("packed-refs")),
    );
    let mut dir_parts = Vec::new();
    if let Ok(rd) = std::fs::read_dir(root_p) {
        for item in rd.flatten().take(400) {
            let name = item.file_name().to_string_lossy().into_owned();
            let sig = meta_sig(&item.path());
            dir_parts.push(format!("{name}={sig}"));
        }
    }
    dir_parts.sort();
    let dir_sig = dir_parts.join(";");
    let mut file_sigs = HashMap::with_capacity(file_paths.len());
    for fp in file_paths {
        file_sigs.insert(fp.clone(), meta_sig(Path::new(fp)));
    }
    Fingerprint {
        git_sig,
        dir_sig,
        file_sigs,
    }
}

fn shared_watch() -> &'static Arc<SharedWatch> {
    static SHARED: OnceLock<Arc<SharedWatch>> = OnceLock::new();
    SHARED.get_or_init(|| {
        Arc::new(SharedWatch {
            cfg: Mutex::new(WatchConfig::default()),
            cv: Condvar::new(),
        })
    })
}

pub struct FileSyncHub {
    pub state: Signal<FileSyncEvent>,
    started: RefCell<bool>,
    _owner: Owner,
}

thread_local! {
    static HUB: RefCell<Option<Rc<FileSyncHub>>> = const { RefCell::new(None) };
}

pub fn file_sync_hub() -> Rc<FileSyncHub> {
    HUB.with(|slot| {
        if let Some(h) = slot.borrow().as_ref() {
            return Rc::clone(h);
        }
        let owner = Owner::detached();
        let hub = owner.run(|| {
            Rc::new(FileSyncHub {
                state: signal(FileSyncEvent::default()),
                started: RefCell::new(false),
                _owner: owner,
            })
        });
        hub.ensure_started();
        *slot.borrow_mut() = Some(Rc::clone(&hub));
        hub
    })
}

impl FileSyncHub {
    fn ensure_started(self: &Rc<Self>) {
        if *self.started.borrow() {
            return;
        }
        *self.started.borrow_mut() = true;

        let (tx, mut rx) = mpsc::unbounded::<FileSyncEvent>();
        let me = Rc::clone(self);
        self._owner.run(|| {
            spawn(async move {
                while let Some(ev) = rx.next().await {
                    me.state.set(ev);
                }
            });
        });

        let shared = Arc::clone(shared_watch());
        std::thread::Builder::new()
            .name("yard-file-watch".into())
            .spawn(move || {
                let mut prev_root = String::new();
                let mut prev_git = String::new();
                let mut prev_dir = String::new();
                let mut prev_files: HashMap<String, String> = HashMap::new();
                let mut last_gen = 0u64;
                let mut seq = 0u64;

                loop {
                    let cfg = {
                        let mut guard = match shared.cfg.lock() {
                            Ok(g) => g,
                            Err(_) => break,
                        };
                        while !guard.active || guard.root.is_empty() {
                            guard = match shared.cv.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        if guard.generation == last_gen {
                            let (g, _) = match shared.cv.wait_timeout(guard, POLL_INTERVAL) {
                                Ok(res) => res,
                                Err(_) => return,
                            };
                            guard = g;
                        }
                        last_gen = guard.generation;
                        guard.clone()
                    };

                    if !cfg.active || cfg.root.is_empty() {
                        continue;
                    }

                    let fp = compute_fingerprint(&cfg.root, &cfg.file_paths);
                    if prev_root != cfg.root {
                        prev_root = cfg.root;
                        prev_git = fp.git_sig;
                        prev_dir = fp.dir_sig;
                        prev_files = fp.file_sigs;
                        continue;
                    }

                    let git_changed = fp.git_sig != prev_git;
                    let dir_changed = fp.dir_sig != prev_dir;
                    let mut changed_files = Vec::new();
                    for (path, next_sig) in &fp.file_sigs {
                        if let Some(old_sig) = prev_files.get(path)
                            && next_sig != "-"
                            && old_sig != next_sig
                        {
                            changed_files.push(path.clone());
                        }
                    }

                    prev_git = fp.git_sig;
                    prev_dir = fp.dir_sig;
                    prev_files = fp.file_sigs;

                    if git_changed || dir_changed || !changed_files.is_empty() {
                        seq += 1;
                        let ev = FileSyncEvent {
                            seq,
                            root: prev_root.clone(),
                            git_changed,
                            dir_changed,
                            changed_files,
                        };
                        if tx.unbounded_send(ev).is_err() {
                            break;
                        }
                    }
                }
            })
            .ok();
    }
}

pub fn set_watch_target(root: String, file_paths: Vec<String>, active: bool) {
    // Ensure the reactive hub & background thread exist before signaling the condvar.
    let _ = file_sync_hub();
    let shared = shared_watch();
    if let Ok(mut guard) = shared.cfg.lock() {
        let changed = guard.root != root || guard.file_paths != file_paths || guard.active != active;
        if changed {
            guard.root = root;
            guard.file_paths = file_paths;
            guard.active = active;
            guard.generation = guard.generation.wrapping_add(1);
            shared.cv.notify_all();
        }
    }
}
