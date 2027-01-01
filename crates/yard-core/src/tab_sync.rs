//! Shared desktop ↔ mobile terminal/agent tab synchronization contract.
//!
//! Uses unmodified `herdr-core` terminal `labels` (field-level atomic per
//! terminal) so desktop and mobile stay converged on open terminal/agent tabs
//! without touching editor/diff/extension tabs or adding any relay server.

use serde_json::{Map, Value};

pub const TAB_LABEL: &str = "neo-yard.tab";
pub const TAB_OPEN: &str = "1";
pub const TAB_CLOSED: &str = "0";
pub const SOURCE_LABEL: &str = "neo-yard.source";
pub const SESSION_LABEL: &str = "neo-yard.session";
pub const PROJECT_CWD_LABEL: &str = "neo-yard.project_cwd";
pub const PROJECT_NAME_LABEL: &str = "neo-yard.project_name";
pub const PROJECT_CODE_LABEL: &str = "neo-yard.project_code";
pub const PROJECT_ACCENT_LABEL: &str = "neo-yard.project_accent";
pub const TAB_TITLE_LABEL: &str = "neo-yard.tab_title";
pub const PORT_LABEL: &str = "neo-yard.port";
pub const HERDR_PORT_LABEL: &str = "herdr.port";
pub const HERDR_SPACE_LABEL: &str = "herdr.space";
pub const HERDR_SEEN_LABEL: &str = "herdr.seen";

/// Project metadata stamped onto synced terminal/agent tabs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabProjectMeta {
    pub cwd: String,
    pub name: String,
    pub code: String,
    pub accent: String,
}

impl TabProjectMeta {
    pub fn normalized(cwd: &str, name: &str, code: &str, accent: &str) -> Self {
        Self {
            cwd: normalize_project_cwd(cwd),
            name: name.trim().to_owned(),
            code: code.trim().to_owned(),
            accent: accent.trim().to_owned(),
        }
    }

    /// Build the full label object for `terminal.run`.
    pub fn build_labels(
        &self,
        source: &str,
        session_id: Option<&str>,
        tab_title: Option<&str>,
        include_seen_zero: bool,
    ) -> Value {
        let mut map = Map::new();
        map.insert(TAB_LABEL.to_owned(), Value::String(TAB_OPEN.to_owned()));
        if !source.trim().is_empty() {
            map.insert(SOURCE_LABEL.to_owned(), Value::String(source.trim().to_owned()));
        }
        if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
            map.insert(SESSION_LABEL.to_owned(), Value::String(sid.to_owned()));
            map.insert("title".to_owned(), Value::String(sid.to_owned()));
        }
        if include_seen_zero {
            map.insert(HERDR_SEEN_LABEL.to_owned(), Value::String("0".to_owned()));
        }
        self.insert_project_fields(&mut map);
        if let Some(title) = tab_title.map(str::trim).filter(|s| !s.is_empty()) {
            map.insert(TAB_TITLE_LABEL.to_owned(), Value::String(title.to_owned()));
        }
        Value::Object(map)
    }

    /// Build a label patch for backfilling an already-live desktop terminal tab.
    pub fn backfill_patch(&self, tab_title: Option<&str>) -> Value {
        let mut map = Map::new();
        map.insert(TAB_LABEL.to_owned(), Value::String(TAB_OPEN.to_owned()));
        map.insert(SOURCE_LABEL.to_owned(), Value::String("desktop".to_owned()));
        self.insert_project_fields(&mut map);
        if let Some(title) = tab_title.map(str::trim).filter(|s| !s.is_empty()) {
            map.insert(TAB_TITLE_LABEL.to_owned(), Value::String(title.to_owned()));
        }
        Value::Object(map)
    }

    fn insert_project_fields(&self, map: &mut Map<String, Value>) {
        let norm_cwd = normalize_project_cwd(&self.cwd);
        if !norm_cwd.is_empty() {
            map.insert(PROJECT_CWD_LABEL.to_owned(), Value::String(norm_cwd));
        }
        if !self.name.trim().is_empty() {
            map.insert(
                PROJECT_NAME_LABEL.to_owned(),
                Value::String(self.name.trim().to_owned()),
            );
        }
        if !self.code.trim().is_empty() {
            map.insert(
                PROJECT_CODE_LABEL.to_owned(),
                Value::String(self.code.trim().to_owned()),
            );
        }
        if !self.accent.trim().is_empty() {
            map.insert(
                PROJECT_ACCENT_LABEL.to_owned(),
                Value::String(self.accent.trim().to_owned()),
            );
        }
    }
}

/// Normalize a project directory path for cross-OS label storage:
/// backslashes become `/`, and trailing slashes are removed except for `/` or `C:/`.
pub fn normalize_project_cwd(raw: &str) -> String {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed == "/" {
        return "/".to_owned();
    }
    let without_trailing = trimmed.trim_end_matches('/');
    if without_trailing.is_empty() {
        return "/".to_owned();
    }
    let bytes = without_trailing.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return format!("{without_trailing}/");
    }
    without_trailing.to_owned()
}

/// Canonical comparison key for matching a terminal's owning project directory.
/// Lowercases Windows drive-letter paths (`D:/...`) so case differences never
/// split one project into two groups.
pub fn project_key_for_compare(raw: &str) -> String {
    let norm = normalize_project_cwd(raw);
    let bytes = norm.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/' {
        norm.to_ascii_lowercase()
    } else {
        norm
    }
}

/// Split a `herdr-core` terminal address into `(host_id, local_address)`.
/// Local terminals (`"t4t"`) return `("local", "t4t")`; remote terminals
/// (`"devbox/t9"`) return `("devbox", "t9")`.
pub fn split_hc_address(address: &str) -> (&str, &str) {
    match address.trim().split_once('/') {
        Some((host, local)) if !host.is_empty() && !local.is_empty() => (host, local),
        _ => ("local", address.trim()),
    }
}

/// Map a desktop `ProjectAccent` name (or pass through a `#rrggbb` hex string)
/// into the hex color used by mobile badges.
pub fn accent_to_hex(accent: &str) -> Option<&'static str> {
    match accent.trim().to_ascii_lowercase().as_str() {
        "blue" => Some("#4d9bff"),
        "amber" => Some("#f0a43b"),
        "green" => Some("#34c772"),
        "violet" => Some("#a78bfa"),
        _ => None,
    }
}

/// Read a non-empty trimmed string value from `record["labels"][key]`.
pub fn label_str<'a>(record: &'a Value, key: &str) -> Option<&'a str> {
    record
        .get("labels")
        .and_then(|labels| labels.get(key))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Read a raw string value from `record["labels"][key]` (preserving `""` so
/// callers can distinguish an explicitly cleared label from an absent one).
pub fn label_raw<'a>(record: &'a Value, key: &str) -> Option<&'a str> {
    record
        .get("labels")
        .and_then(|labels| labels.get(key))
        .and_then(Value::as_str)
}

/// True when `record` represents a Neo Yard or Herdr SSH port-forwarding tunnel.
pub fn is_port_tunnel_record(record: &Value) -> bool {
    label_str(record, PORT_LABEL).is_some() || label_str(record, HERDR_PORT_LABEL).is_some()
}

/// Extract owning project cwd from a terminal record's labels, ignoring `cd` changes.
pub fn record_project_cwd(record: &Value) -> Option<String> {
    label_str(record, PROJECT_CWD_LABEL).map(normalize_project_cwd)
}

/// Whether a terminal record is explicitly marked open (`neo-yard.tab == "1"`).
pub fn is_explicitly_open_tab(record: &Value) -> bool {
    let state = record["state"].as_str().unwrap_or("live");
    if matches!(state, "finished" | "exited" | "dead") {
        return false;
    }
    if is_port_tunnel_record(record) {
        return false;
    }
    label_raw(record, TAB_LABEL).is_some_and(|v| v.trim() == TAB_OPEN)
}

/// Whether a terminal record should appear in the mobile session/tab list.
///
/// Precedence:
/// 1. Dead/finished terminals and SSH port tunnels are always hidden.
/// 2. Explicit `neo-yard.tab = "0"` hides closed/detached tabs; `"1"` shows them.
/// 3. Legacy `herdr.space` follows `herdr-app`'s parked rule.
/// 4. Mobile-created sessions (`neo-yard.source = mobile`) stay visible.
/// 5. Legacy desktop sessions (`neo-yard.session`) and unlabeled terminals follow `keep`.
pub fn terminal_is_tab_visible(record: &Value) -> bool {
    let state = record["state"].as_str().unwrap_or("live");
    if matches!(state, "finished" | "exited" | "dead") {
        return false;
    }
    if is_port_tunnel_record(record) {
        return false;
    }
    if let Some(tab) = label_raw(record, TAB_LABEL).map(str::trim) {
        if tab == TAB_CLOSED {
            return false;
        }
        if tab == TAB_OPEN {
            return true;
        }
    }
    let keep = record["keep"].as_bool().unwrap_or(true);
    if let Some(space) = label_raw(record, HERDR_SPACE_LABEL) {
        return !space.trim().is_empty();
    }
    if label_str(record, SOURCE_LABEL).is_some_and(|s| s.eq_ignore_ascii_case("mobile")) {
        return true;
    }
    if label_str(record, SESSION_LABEL).is_some() {
        return keep;
    }
    keep
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizes_paths_and_keys_across_windows_and_posix() {
        assert_eq!(normalize_project_cwd(r"D:\Coding\neo-yard\"), "D:/Coding/neo-yard");
        assert_eq!(normalize_project_cwd("D:\\"), "D:/");
        assert_eq!(normalize_project_cwd("/home/u/app///"), "/home/u/app");
        assert_eq!(normalize_project_cwd("/"), "/");
        assert_eq!(normalize_project_cwd("  "), "");

        assert_eq!(
            project_key_for_compare(r"D:\Coding\Neo-Yard\"),
            project_key_for_compare("d:/coding/neo-yard")
        );
        assert_ne!(
            project_key_for_compare("/home/u/App"),
            project_key_for_compare("/home/u/app")
        );
    }

    #[test]
    fn splits_local_and_remote_hc_addresses() {
        assert_eq!(split_hc_address("t4t"), ("local", "t4t"));
        assert_eq!(split_hc_address("devbox/t9"), ("devbox", "t9"));
        assert_eq!(split_hc_address("  vps/t1  "), ("vps", "t1"));
    }

    #[test]
    fn visibility_filters_tunnels_closed_tabs_and_preserves_legacy_rules() {
        let port_ours = json!({ "address": "t1", "state": "live", "keep": true, "labels": { "neo-yard.port": "r1", "neo-yard.tab": "1" } });
        let port_herdr = json!({ "address": "t2", "state": "live", "keep": true, "labels": { "herdr.port": "r2" } });
        let closed_tab = json!({ "address": "t3", "state": "live", "keep": true, "labels": { "neo-yard.tab": "0", "neo-yard.source": "mobile" } });
        let open_tab = json!({ "address": "t4", "state": "live", "keep": false, "labels": { "neo-yard.tab": "1" } });
        let parked_space = json!({ "address": "t5", "state": "live", "keep": true, "labels": { "herdr.space": "" } });
        let legacy_dead = json!({ "address": "t6", "state": "live", "keep": false, "labels": { "neo-yard.session": "sess-1" } });
        let legacy_live = json!({ "address": "t7", "state": "live", "keep": true, "labels": { "neo-yard.session": "sess-2" } });
        let mobile_legacy = json!({ "address": "t8", "state": "live", "keep": false, "labels": { "neo-yard.source": "mobile" } });
        let finished = json!({ "address": "t9", "state": "finished", "keep": true, "labels": { "neo-yard.tab": "1" } });

        assert!(!terminal_is_tab_visible(&port_ours));
        assert!(!terminal_is_tab_visible(&port_herdr));
        assert!(!terminal_is_tab_visible(&closed_tab));
        assert!(terminal_is_tab_visible(&open_tab));
        assert!(is_explicitly_open_tab(&open_tab));
        assert!(!terminal_is_tab_visible(&parked_space));
        assert!(!terminal_is_tab_visible(&legacy_dead));
        assert!(terminal_is_tab_visible(&legacy_live));
        assert!(terminal_is_tab_visible(&mobile_legacy));
        assert!(!terminal_is_tab_visible(&finished));
        assert!(!is_explicitly_open_tab(&legacy_live));
    }

    #[test]
    fn builds_sync_labels_and_backfill_patch() {
        let meta = TabProjectMeta::normalized(r"D:\Coding\neo-yard\", "neo-yard", "NY", "blue");
        let labels = meta.build_labels("desktop", Some("sess-1"), Some("Fix bugs"), true);
        assert_eq!(labels[TAB_LABEL], "1");
        assert_eq!(labels[SOURCE_LABEL], "desktop");
        assert_eq!(labels[SESSION_LABEL], "sess-1");
        assert_eq!(labels["title"], "sess-1");
        assert_eq!(labels[HERDR_SEEN_LABEL], "0");
        assert_eq!(labels[PROJECT_CWD_LABEL], "D:/Coding/neo-yard");
        assert_eq!(labels[PROJECT_NAME_LABEL], "neo-yard");
        assert_eq!(labels[PROJECT_CODE_LABEL], "NY");
        assert_eq!(labels[PROJECT_ACCENT_LABEL], "blue");
        assert_eq!(labels[TAB_TITLE_LABEL], "Fix bugs");

        let patch = meta.backfill_patch(None);
        assert_eq!(patch[TAB_LABEL], "1");
        assert!(patch.get(SESSION_LABEL).is_none());
        assert!(patch.get(TAB_TITLE_LABEL).is_none());

        assert_eq!(accent_to_hex("blue"), Some("#4d9bff"));
        assert_eq!(accent_to_hex("Amber"), Some("#f0a43b"));
        assert_eq!(accent_to_hex("green"), Some("#34c772"));
        assert_eq!(accent_to_hex("violet"), Some("#a78bfa"));
        assert_eq!(accent_to_hex("unknown"), None);
    }
}
