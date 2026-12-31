//! Directory browser backend for the in-app folder picker: local machine and
//! SSH hosts (via `yard-agent`), with drive enumeration on Windows.

use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use yard_backend::{HostBackend, LocalBackend, StdioAgentBackend};
use yard_core::{DirEntry, DriveEntry, HostId};

/// One directory listing (or drive list) for the folder picker.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BrowseListing {
    pub ok: bool,
    /// Remote/local `os` string: `"windows"`, `"linux"`, `"macos"`, …
    pub os: String,
    /// Current directory; empty when `drives_root` (Windows drive list).
    pub path: String,
    /// Sub-directories only, sorted by name.
    pub entries: Vec<DirEntry>,
    pub drives: Vec<DriveEntry>,
    pub error: Option<String>,
    /// Showing the virtual "This PC" drive list (Windows only).
    pub drives_root: bool,
}

impl BrowseListing {
    fn failed(os: &str, path: &str, error: String) -> Self {
        Self {
            ok: false,
            os: os.to_owned(),
            path: path.to_owned(),
            error: Some(error),
            ..Default::default()
        }
    }
}

/// List a local directory (or the drive list when `path` is empty on Windows).
pub fn browse_local(path: &str) -> BrowseListing {
    let backend = LocalBackend::new();
    listing(&backend, std::env::consts::OS, path)
}

/// A cached SSH → `yard-agent` connection used by the directory browser.
///
/// Navigating the remote tree costs one `ListDir` round-trip per step instead
/// of a fresh SSH handshake + ping every time.
pub struct RemoteBrowseSession {
    target: String,
    backend: Arc<StdioAgentBackend>,
    os: String,
}

impl RemoteBrowseSession {
    fn open(ssh_target: &str) -> Result<Self, String> {
        let target = ssh_target.trim().to_owned();
        if target.is_empty() {
            return Err("empty SSH target".to_owned());
        }
        let backend = StdioAgentBackend::connect_ssh(HostId::new(target.clone()), &target, None)?;
        let info = backend.ping()?;
        Ok(Self {
            target,
            backend: Arc::new(backend),
            os: info.os,
        })
    }

    fn browse(&self, path: &str) -> BrowseListing {
        let win = is_windows(&self.os);
        let requested = path.trim();
        // A start directory that belongs to the other OS family (`/home` on a
        // Windows server, `C:\` on Linux) falls back to that host's root
        // instead of showing a dead end.
        let effective = if requested.is_empty() {
            ""
        } else if win && requested.starts_with('/') {
            ""
        } else if !win && looks_windows_path(requested) {
            "/"
        } else {
            requested
        };
        listing(&*self.backend, &self.os, effective)
    }
}

/// Transport-level failures (dead ssh channel) — as opposed to an application
/// error like “permission denied” — warrant a reconnect.
fn is_transport_error(message: &str) -> bool {
    message.starts_with("yard-agent ") || message.starts_with("bad yard-agent")
}

/// List a directory on an SSH host via `yard-agent`, reusing the session cached
/// in `slot` when it targets the same host (reconnecting only when the channel
/// died).
pub fn browse_remote_cached(
    slot: &Mutex<Option<Arc<RemoteBrowseSession>>>,
    ssh_target: &str,
    path: &str,
) -> BrowseListing {
    let target = ssh_target.trim();
    let cached = slot.lock().ok().and_then(|guard| guard.clone());
    if let Some(session) = cached {
        if session.target == target {
            let listing = session.browse(path);
            let dead = listing.error.as_deref().is_some_and(is_transport_error);
            if !dead {
                return listing;
            }
        }
        if let Ok(mut guard) = slot.lock() {
            *guard = None;
        }
    }
    match RemoteBrowseSession::open(target) {
        Ok(session) => {
            let listing = session.browse(path);
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(Arc::new(session));
            }
            listing
        }
        Err(err) => BrowseListing::failed("", path, err),
    }
}

/// List a directory on an SSH host via `yard-agent` (or its drive list when
/// the host runs Windows and `path` is empty). Opens a fresh connection; the
/// directory browser uses [`browse_remote_cached`] instead.
pub fn browse_remote(ssh_target: &str, path: &str) -> BrowseListing {
    match RemoteBrowseSession::open(ssh_target) {
        Ok(session) => session.browse(path),
        Err(err) => BrowseListing::failed("", path, err),
    }
}

fn is_windows(os: &str) -> bool {
    os.eq_ignore_ascii_case("windows")
}

fn looks_windows_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    drive || path.starts_with("\\\\") || (path.contains('\\') && !path.contains('/'))
}

/// Shared listing logic for local and remote backends.
fn listing(backend: &dyn HostBackend, os: &str, path: &str) -> BrowseListing {
    let win = is_windows(os);
    if path.trim().is_empty() {
        if win {
            return match backend.list_drives() {
                Ok(drives) => BrowseListing {
                    ok: true,
                    os: os.to_owned(),
                    path: String::new(),
                    entries: Vec::new(),
                    drives,
                    error: None,
                    drives_root: true,
                },
                Err(err) => BrowseListing::failed(os, "", err),
            };
        }
        return dir_listing(backend, os, "/");
    }
    let cur = if win {
        normalize_win_path(path)
    } else {
        path.trim().to_owned()
    };
    dir_listing(backend, os, &cur)
}

fn dir_listing(backend: &dyn HostBackend, os: &str, path: &str) -> BrowseListing {
    match backend.list_dir(path) {
        Ok(entries) => {
            let mut entries: Vec<DirEntry> = entries.into_iter().filter(|e| e.is_dir).collect();
            entries.sort_by(|a, b| {
                a.name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then_with(|| a.name.cmp(&b.name))
            });
            BrowseListing {
                ok: true,
                os: os.to_owned(),
                path: path.to_owned(),
                entries,
                drives: Vec::new(),
                error: None,
                drives_root: false,
            }
        }
        Err(err) => BrowseListing::failed(os, path, err),
    }
}

/// Normalize a Windows path for display and `ListDir`: forward slashes become
/// backslashes and a bare drive root gains its trailing backslash (`c:` →
/// `c:\`, so it never resolves relative to the drive's current directory).
pub fn normalize_win_path(path: &str) -> String {
    let p = path.trim().replace('/', "\\");
    let trimmed = p.trim_end_matches('\\');
    if trimmed.len() == 2 && trimmed.ends_with(':') && trimmed.as_bytes()[0].is_ascii_alphabetic() {
        return format!("{trimmed}\\");
    }
    if trimmed.is_empty() {
        return p;
    }
    trimmed.to_owned()
}

/// True when `path` is a drive root (`C:\`) or a UNC share root
/// (`\\server\share`).
fn is_win_root(path: &str) -> bool {
    let p = normalize_win_path(path);
    let b = p.as_bytes();
    let drive_root = b.len() == 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    if drive_root {
        return true;
    }
    if let Some(rest) = p.strip_prefix("\\\\") {
        let mut parts = rest.split('\\').filter(|s| !s.is_empty());
        return parts.next().is_some() && parts.next().is_some() && parts.next().is_none();
    }
    false
}

/// Parent directory for the "up" button. `None` at the top: on Windows that
/// means "show the drive list"; on POSIX the current directory is already `/`.
pub fn parent_of(path: &str, win: bool) -> Option<String> {
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    if win {
        let p = normalize_win_path(path);
        if is_win_root(&p) {
            return None;
        }
        if let Some(rest) = p.strip_prefix("\\\\") {
            // UNC: keep `\\server\share` as the root; go up inside it.
            let mut parts: Vec<&str> = rest.split('\\').filter(|s| !s.is_empty()).collect();
            if parts.len() <= 2 {
                return None;
            }
            parts.pop();
            return Some(format!("\\\\{}", parts.join("\\")));
        }
        let (parent, _) = p.rsplit_once('\\')?;
        return Some(normalize_win_path(parent));
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None; // "/" is the top.
    }
    match trimmed.rsplit_once('/') {
        Some((up, _)) if up.is_empty() => Some("/".to_owned()),
        Some((up, _)) => Some(up.to_owned()),
        None => None,
    }
}

/// Clickable breadcrumb segments `(label, target_path)` for `path`.
/// On Windows the first segment is always `("此电脑", "")` (drive list).
pub fn breadcrumb(path: &str, win: bool) -> Vec<(String, String)> {
    let path = path.trim();
    if win {
        let mut out = vec![("此电脑".to_owned(), String::new())];
        if path.is_empty() {
            return out;
        }
        let p = normalize_win_path(path);
        if let Some(rest) = p.strip_prefix("\\\\") {
            let mut parts = rest.split('\\').filter(|s| !s.is_empty());
            let server = parts.next().unwrap_or("");
            let share = parts.next().unwrap_or("");
            let root = format!("\\\\{server}\\{share}");
            out.push((root.clone(), root.clone()));
            let mut acc = root;
            for part in parts {
                acc.push('\\');
                acc.push_str(part);
                out.push((part.to_owned(), acc.clone()));
            }
            return out;
        }
        let bytes = p.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            let drive = p[..2].to_owned();
            let root = format!("{drive}\\");
            out.push((drive, root.clone()));
            let mut acc = root;
            let rest = p[2..].trim_start_matches('\\');
            for part in rest.split('\\').filter(|s| !s.is_empty()) {
                acc.push_str(part);
                out.push((part.to_owned(), acc.clone()));
                acc.push('\\');
            }
        }
        return out;
    }
    // POSIX
    let mut out = vec![("/".to_owned(), "/".to_owned())];
    let mut acc = String::new();
    for part in path.split('/').filter(|s| !s.is_empty()) {
        acc.push('/');
        acc.push_str(part);
        out.push((part.to_owned(), acc.clone()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_parents_and_roots() {
        assert_eq!(normalize_win_path("c:"), "c:\\");
        assert_eq!(normalize_win_path("C:/Users/alice/"), "C:\\Users\\alice");
        assert_eq!(
            parent_of("C:\\Users\\alice", true).as_deref(),
            Some("C:\\Users")
        );
        assert_eq!(parent_of("C:\\Users", true).as_deref(), Some("C:\\"));
        assert_eq!(parent_of("C:\\", true), None);
        assert_eq!(parent_of("\\\\server\\share", true), None);
        assert_eq!(
            parent_of("\\\\server\\share\\dir\\sub", true).as_deref(),
            Some("\\\\server\\share\\dir")
        );
    }

    #[test]
    fn posix_parents_stop_at_root() {
        assert_eq!(parent_of("/", false), None);
        assert_eq!(parent_of("/home", false).as_deref(), Some("/"));
        assert_eq!(parent_of("/home/sky", false).as_deref(), Some("/home"));
    }

    #[test]
    fn breadcrumbs_walk_down_from_the_root() {
        let win = breadcrumb("D:\\work\\neo-yard", true);
        let labels: Vec<&str> = win.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, vec!["此电脑", "D:", "work", "neo-yard"]);
        assert_eq!(win[0].1, "");
        assert_eq!(win[1].1, "D:\\");
        assert_eq!(win[2].1, "D:\\work");
        assert_eq!(win[3].1, "D:\\work\\neo-yard");

        let drives = breadcrumb("", true);
        assert_eq!(drives, vec![("此电脑".to_owned(), String::new())]);

        let posix = breadcrumb("/home/sky", false);
        let labels: Vec<&str> = posix.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, vec!["/", "home", "sky"]);
        assert_eq!(posix[0].1, "/");
        assert_eq!(posix[2].1, "/home/sky");
    }

    #[test]
    fn other_os_start_paths_are_detected() {
        assert!(looks_windows_path("C:\\Users"));
        assert!(looks_windows_path("\\\\server\\share"));
        assert!(!looks_windows_path("/home"));
        assert!(looks_windows_path("D:"));
    }

    #[test]
    fn local_root_listing_works() {
        let root = browse_local("");
        assert!(root.ok, "root listing failed: {:?}", root.error);
        if cfg!(target_os = "windows") {
            assert!(root.drives_root, "Windows local root should be the drive list");
            assert!(!root.drives.is_empty(), "expected drives on Windows");
            // Navigating into the first ready drive lists sub-directories only.
            let drive = root
                .drives
                .iter()
                .find(|d| d.ready)
                .expect("a ready drive");
            let inside = browse_local(&format!("{}\\", drive.name));
            assert!(inside.drives_root == false);
            assert!(inside.entries.iter().all(|e| e.is_dir));
        } else {
            assert_eq!(root.path, "/");
        }
    }
}
