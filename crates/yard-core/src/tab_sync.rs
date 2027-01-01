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
pub const HERDR_TAB_LABEL: &str = "herdr.tab";
/// Shared active-session marker (LWW register across live terminals).
///
/// Value format: `<lamport-seq>:<client>` (e.g. `"42:desktop"`). The terminal
/// with the lexicographically highest `(seq, client, address)` wins, so
/// switching sessions only needs one atomic `terminal.label` write and no
/// wall-clock assumptions between desktop, mobile, and Herdr.
pub const ACTIVE_LABEL: &str = "neo-yard.active";
pub const ACTIVE_CLIENT_DESKTOP: &str = "desktop";
pub const ACTIVE_CLIENT_MOBILE: &str = "mobile";
pub const ACTIVE_CLIENT_HERDR: &str = "herdr";
/// herdr-app's per-machine shared layout document.
pub const HERDR_APP_DOC: &str = "herdr-app";

/// Project metadata stamped onto synced terminal/agent tabs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabProjectMeta {
    pub cwd: String,
    pub name: String,
    pub code: String,
    pub accent: String,
}

/// One client's shared active-session stamp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveStamp {
    pub seq: u64,
    pub client: String,
}

impl ActiveStamp {
    pub fn new(seq: u64, client: impl Into<String>) -> Self {
        Self {
            seq,
            client: client.into().trim().to_owned(),
        }
    }

    pub fn encode(&self) -> String {
        format!("{}:{}", self.seq, self.client)
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        let (seq, client) = raw.split_once(':')?;
        let seq = seq.trim().parse::<u64>().ok()?;
        Some(Self {
            seq,
            client: client.trim().to_owned(),
        })
    }

    pub fn rank(&self) -> (u64, &str) {
        (self.seq, self.client.as_str())
    }
}

/// Read a terminal record's shared active stamp.
pub fn active_stamp(record: &Value) -> Option<ActiveStamp> {
    label_str(record, ACTIVE_LABEL).and_then(ActiveStamp::parse)
}

/// Build the label patch that publishes `seq` for `client`.
pub fn active_label_patch(seq: u64, client: &str) -> Value {
    let mut map = Map::new();
    map.insert(
        ACTIVE_LABEL.to_owned(),
        Value::String(ActiveStamp::new(seq, client).encode()),
    );
    Value::Object(map)
}

/// Highest active sequence seen on any record (including hidden/dead ones), so
/// the next publish always moves the shared clock forward.
pub fn max_active_seq(records: &[Value]) -> u64 {
    records
        .iter()
        .filter_map(active_stamp)
        .map(|stamp| stamp.seq)
        .max()
        .unwrap_or(0)
}

/// A live, non-tunnel terminal record (the base eligibility for active sync).
pub fn is_live_terminal_record(record: &Value) -> bool {
    let state = record["state"].as_str().unwrap_or("live");
    !matches!(state, "finished" | "exited" | "dead") && !is_port_tunnel_record(record)
}

/// Pick the shared active terminal among eligible records. Ties are resolved
/// deterministically by `(seq, client, address)`.
pub fn pick_active_terminal<'a>(
    records: &'a [Value],
    eligible: impl Fn(&Value) -> bool,
) -> Option<(String, ActiveStamp)> {
    let mut best: Option<(String, ActiveStamp)> = None;
    for record in records {
        if !eligible(record) {
            continue;
        }
        let Some(address) = record["address"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(stamp) = active_stamp(record) else {
            continue;
        };
        let replace = match &best {
            None => true,
            Some((best_addr, best_stamp)) => {
                (stamp.seq, stamp.client.as_str(), address)
                    > (best_stamp.seq, best_stamp.client.as_str(), best_addr.as_str())
            }
        };
        if replace {
            best = Some((address.to_owned(), stamp));
        }
    }
    best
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

/// Add a `herdr.space` label to a `terminal.run` label object.
pub fn with_herdr_space_label(mut labels: Value, space_id: &str) -> Value {
    let space_id = space_id.trim();
    if !space_id.is_empty()
        && let Some(map) = labels.as_object_mut()
    {
        map.insert(
            HERDR_SPACE_LABEL.to_owned(),
            Value::String(space_id.to_owned()),
        );
    }
    labels
}

fn fnv1a64(bytes: &[u8], seed: u64) -> u64 {
    let mut hash = seed;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Stable fallback space id when herdr-app has no existing space for a project.
pub fn stable_herdr_space_id(host_id: &str, cwd: &str, name: &str) -> String {
    let key = format!(
        "{}|{}|{}",
        host_id.trim(),
        project_key_for_compare(cwd),
        name.trim()
    );
    let a = fnv1a64(key.as_bytes(), 0xcbf2_9ce4_8422_2325);
    let b = fnv1a64(key.as_bytes(), 0x8422_2325_cbf2_9ce4);
    format!("sp{a:016x}{b:016x}")
}

/// Find an existing herdr-app space matching a project folder or name.
pub fn herdr_app_space_id_from_doc(doc: &Value, folder: &str, name: &str) -> Option<String> {
    let spaces = doc.get("spaces")?.as_array()?;
    let folder_key = project_key_for_compare(folder);
    if !folder_key.is_empty() {
        for space in spaces {
            let Some(space_folder) = space.get("folder").and_then(Value::as_str) else {
                continue;
            };
            if !space_folder.trim().is_empty()
                && project_key_for_compare(space_folder) == folder_key
                && let Some(id) = space
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
            {
                return Some(id.to_owned());
            }
        }
    }
    let name = name.trim();
    if !name.is_empty() {
        for space in spaces {
            if space.get("name").and_then(Value::as_str).map(str::trim) == Some(name)
                && let Some(id) = space
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
            {
                return Some(id.to_owned());
            }
        }
    }
    None
}

fn collect_herdr_node_terminals(node: &Value, out: &mut Vec<String>) {
    if let Some(terminal) = node
        .pointer("/content/terminal")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push(terminal.to_owned());
    }
    for child in node
        .get("children")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        collect_herdr_node_terminals(child, out);
    }
    for floating in node
        .get("floating")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(pane) = floating.get("pane") {
            collect_herdr_node_terminals(pane, out);
        }
    }
}

fn terminal_record_cwd(record: &Value) -> Option<String> {
    record
        .pointer("/foreground/cwd")
        .and_then(Value::as_str)
        .or_else(|| record.get("cwd").and_then(Value::as_str))
        .or_else(|| record.pointer("/status/cwd").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| record_project_cwd(record))
}

/// Match an existing herdr-app space by the live terminals it contains, even
/// when the space's stored folder is an ancestor of the project (e.g. a space
/// created in `D:/Coding` holding terminals in `D:/Coding/neo-yard`).
pub fn herdr_app_space_id_matching_records(
    doc: &Value,
    folder: &str,
    host: &str,
    records: &[Value],
) -> Option<String> {
    let folder_key = project_key_for_compare(folder);
    if folder_key.is_empty() {
        return None;
    }
    let spaces = doc.get("spaces")?.as_array()?;
    for space in spaces {
        let mut addresses = Vec::new();
        for tab in space
            .get("tabs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(root) = tab.get("root") {
                collect_herdr_node_terminals(root, &mut addresses);
            }
            for floating in tab
                .get("floating")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(pane) = floating.get("pane") {
                    collect_herdr_node_terminals(pane, &mut addresses);
                }
            }
        }
        for doc_addr in &addresses {
            let local = split_hc_address(doc_addr).1;
            for record in records {
                let Some(rec_addr) = record.get("address").and_then(Value::as_str) else {
                    continue;
                };
                let (rec_host, rec_local) = split_hc_address(rec_addr);
                if rec_local != local {
                    continue;
                }
                if host != "local"
                    && rec_host != "local"
                    && !rec_host.eq_ignore_ascii_case(host)
                {
                    continue;
                }
                if let Some(cwd) = terminal_record_cwd(record)
                    && project_key_for_compare(&cwd) == folder_key
                    && let Some(id) = space
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|id| !id.is_empty())
                {
                    return Some(id.to_owned());
                }
            }
        }
    }
    None
}

/// Decode herdr-app's local `view.json` into `(machine, space_id, pane_id)`
/// for the currently shown space/tab/pane. IDs are stripped of machine prefixes.
pub fn herdr_view_active_pane(view: &Value) -> Option<(Option<String>, String, String)> {
    let active_space = view
        .get("active")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let tab = view
        .get("spaces")
        .and_then(|spaces| spaces.get(active_space))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let pane = view
        .get("tabs")
        .and_then(|tabs| tabs.get(tab))
        .and_then(|tab| tab.get("focused"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let (space_machine, space_local) = split_hc_address(active_space);
    let (tab_machine, _) = split_hc_address(tab);
    let (pane_machine, pane_local) = split_hc_address(pane);
    let machine = [space_machine, tab_machine, pane_machine]
        .into_iter()
        .find(|m| *m != "local")
        .map(str::to_owned);
    Some((machine, space_local.to_owned(), pane_local.to_owned()))
}

fn herdr_node_terminal(node: &Value, pane_id: &str) -> Option<String> {
    if node.get("id").and_then(Value::as_str) == Some(pane_id) {
        if let Some(terminal) = node
            .pointer("/content/terminal")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(terminal.to_owned());
        }
    }
    for child in node
        .get("children")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(found) = herdr_node_terminal(child, pane_id) {
            return Some(found);
        }
    }
    for floating in node
        .get("floating")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(pane) = floating.get("pane")
            && let Some(found) = herdr_node_terminal(pane, pane_id)
        {
            return Some(found);
        }
    }
    None
}

/// Find the terminal address shown by a pane in herdr-app's `herdr-app` doc.
pub fn herdr_doc_active_terminal(doc: &Value, space_local_id: &str, pane_local_id: &str) -> Option<String> {
    let spaces = doc.get("spaces")?.as_array()?;
    for space in spaces {
        let Some(id) = space.get("id").and_then(Value::as_str) else {
            continue;
        };
        if split_hc_address(id).1 != space_local_id {
            continue;
        }
        for tab in space
            .get("tabs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(root) = tab.get("root")
                && let Some(terminal) = herdr_node_terminal(root, pane_local_id)
            {
                return Some(terminal);
            }
            for floating in tab
                .get("floating")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(pane) = floating.get("pane")
                    && let Some(terminal) = herdr_node_terminal(pane, pane_local_id)
                {
                    return Some(terminal);
                }
            }
        }
    }
    None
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
    #[test]
    fn active_stamp_roundtrips_and_picks_latest_deterministically() {
        let stamp = ActiveStamp::new(7, "desktop");
        assert_eq!(stamp.encode(), "7:desktop");
        assert_eq!(ActiveStamp::parse(" 7:desktop "), Some(stamp.clone()));
        assert_eq!(ActiveStamp::parse("bad"), None);
        assert_eq!(ActiveStamp::parse("7:"), Some(ActiveStamp::new(7, "")));

        let records = vec![
            json!({ "address": "t1", "state": "live", "labels": { ACTIVE_LABEL: "4:mobile" } }),
            json!({ "address": "t2", "state": "live", "labels": { ACTIVE_LABEL: "9:desktop" } }),
            json!({ "address": "t3", "state": "live", "labels": { ACTIVE_LABEL: "9:desktop" } }),
            json!({ "address": "t4", "state": "live", "labels": { ACTIVE_LABEL: "12:mobile" } }),
            json!({ "address": "t5", "state": "finished", "labels": { ACTIVE_LABEL: "99:desktop" } }),
        ];
        assert_eq!(max_active_seq(&records), 99);
        let picked = pick_active_terminal(&records, is_live_terminal_record).unwrap();
        // t4 is live and has the highest live sequence (99 is on a dead terminal).
        assert_eq!(picked.0, "t4");
        assert_eq!(picked.1, ActiveStamp::new(12, "mobile"));
        let tie = pick_active_terminal(&records[1..3], is_live_terminal_record).unwrap();
        assert_eq!(tie.0, "t3");
    }

    #[test]
    fn maps_herdr_app_view_and_doc_to_active_terminal() {
        let view = json!({
            "active": "gatewayvm/sp1",
            "spaces": { "gatewayvm/sp1": "gatewayvm/tb1" },
            "tabs": { "gatewayvm/tb1": { "focused": "gatewayvm/p2" } }
        });
        assert_eq!(
            herdr_view_active_pane(&view),
            Some((Some("gatewayvm".to_owned()), "sp1".to_owned(), "p2".to_owned()))
        );
        let doc = json!({
            "spaces": [{
                "id": "sp1",
                "folder": "/home",
                "tabs": [{
                    "id": "tb1",
                    "root": {
                        "id": "tb1", "type": "row",
                        "children": [
                            { "id": "p1", "type": "block", "content": { "terminal": "t16" } },
                            { "id": "p2", "type": "block", "content": { "terminal": "t17" } }
                        ]
                    }
                }]
            }]
        });
        assert_eq!(
            herdr_doc_active_terminal(&doc, "sp1", "p2").as_deref(),
            Some("t17")
        );
        assert_eq!(herdr_doc_active_terminal(&doc, "sp1", "missing"), None);
    }

    #[test]
    fn reuses_existing_herdr_space_or_builds_stable_id() {
        let doc = json!({
            "spaces": [
                { "id": "spa", "name": "other", "folder": "/other" },
                { "id": "spb", "name": "neo-yard", "folder": "D:/Coding/neo-yard" }
            ]
        });
        assert_eq!(
            herdr_app_space_id_from_doc(&doc, "d:/coding/neo-yard", "neo-yard").as_deref(),
            Some("spb")
        );
        assert_eq!(
            herdr_app_space_id_from_doc(&doc, "/nope", "neo-yard").as_deref(),
            Some("spb")
        );
        assert_eq!(herdr_app_space_id_from_doc(&doc, "/nope", "missing"), None);
        let ancestor_doc = json!({
            "spaces": [{
                "id": "sp-ancestor", "name": "", "folder": "D:/Coding",
                "tabs": [{ "id": "tb1", "root": {
                    "id": "tb1", "type": "row",
                    "children": [{ "id": "p1", "type": "block", "content": { "terminal": "t56" } }]
                }}]
            }]
        });
        let records = vec![json!({
            "address": "t56", "state": "live",
            "foreground": { "cwd": "D:/Coding/neo-yard" }
        })];
        assert_eq!(
            herdr_app_space_id_matching_records(&ancestor_doc, "D:/Coding/neo-yard", "local", &records)
                .as_deref(),
            Some("sp-ancestor")
        );
        assert_eq!(
            herdr_app_space_id_matching_records(&ancestor_doc, "D:/Coding/other", "local", &records),
            None
        );
        let id1 = stable_herdr_space_id("local", "D:/Coding/neo-yard", "neo-yard");
        let id2 = stable_herdr_space_id("local", "d:/coding/neo-yard", "neo-yard");
        assert_eq!(id1, id2);
        assert!(id1.starts_with("sp") && id1.len() == 34);
        assert_ne!(id1, stable_herdr_space_id("gatewayvm", "/home", "neo-yard"));
    }

}
