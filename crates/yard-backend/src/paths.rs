//! Unified Windows / remote-Windows / POSIX path utilities shared by local and SSH workspaces.

/// Normalize backslashes to forward slashes.
pub fn normalize_slashes(path: &str) -> String {
    path.replace('\\', "/")
}

/// Return true if `path` uses Windows semantics (or is a local path on Windows).
pub fn is_windows_path(path: &str, is_local_windows: bool) -> bool {
    let bytes = path.as_bytes();
    is_local_windows
        || path.contains('\\')
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
}

/// Return the parent directory of `path`, preserving POSIX root `/` and Windows drive roots (`C:/`).
pub fn parent_path(path: &str) -> String {
    let norm = normalize_slashes(path);
    let trimmed = norm.trim_end_matches('/');
    let Some(idx) = trimmed.rfind('/') else {
        return if path.starts_with('/') {
            "/".to_owned()
        } else {
            path.to_owned()
        };
    };
    if idx == 0 {
        return if path.starts_with('/') {
            "/".to_owned()
        } else {
            path.to_owned()
        };
    }
    let sub = &trimmed[..idx];
    let b = sub.as_bytes();
    if b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        format!("{sub}/")
    } else {
        sub.to_owned()
    }
}

/// Join a child name onto `parent_dir` using `\` for Windows paths and `/` for POSIX paths.
pub fn join_child_path(parent_dir: &str, name: &str, is_local_windows: bool) -> String {
    let cleaned = parent_dir.trim_end_matches(['/', '\\']);
    if is_windows_path(parent_dir, is_local_windows) {
        format!("{}\\{}", cleaned.replace('/', "\\"), name)
    } else {
        format!("{cleaned}/{name}")
    }
}

/// Compute a slash-normalized relative path of `path` inside `root` (or `path` if outside).
pub fn relative_path_in_root(root: &str, path: &str) -> String {
    let r = normalize_slashes(root);
    let r = r.trim_end_matches('/');
    let p = normalize_slashes(path);
    let prefix = format!("{r}/");
    if let Some(rest) = p.strip_prefix(&prefix) {
        rest.to_owned()
    } else {
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_and_parents_for_windows_and_posix() {
        assert_eq!(
            join_child_path(r"C:\work\neo-yard", "App.tsx", true),
            r"C:\work\neo-yard\App.tsx"
        );
        assert_eq!(
            join_child_path(r"C:\Users\alice\repo\", "main.rs", false),
            r"C:\Users\alice\repo\main.rs"
        );
        assert_eq!(
            join_child_path(r"\\server\share\proj", "a.txt", false),
            r"\\server\share\proj\a.txt"
        );
        assert_eq!(
            join_child_path("/home/alice/repo/", "src", false),
            "/home/alice/repo/src"
        );
        assert_eq!(parent_path(r"C:\foo.rs"), "C:/");
        assert_eq!(parent_path(r"C:\work\neo-yard\App.tsx"), "C:/work/neo-yard");
        assert_eq!(parent_path("/home/alice/file.txt"), "/home/alice");
        assert_eq!(parent_path("/file.txt"), "/");
        assert_eq!(
            relative_path_in_root(r"C:\work\neo-yard\", r"C:\work\neo-yard\src\lib.rs"),
            "src/lib.rs"
        );
    }
}
