//! SSH host configuration storage and target parsing.
//!
//! [`HostConfig`] serializes with camelCase keys (`hcVersion`, `agentVersion`,
//! `lastSeen`, ...) so it is directly compatible with the `Machine` fields in
//! `mobile/src/bridge/types.ts`.

use crate::storage::write_json_atomic;
use serde::{Deserialize, Serialize};
use std::net::Ipv6Addr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Default SSH port when the target omits one.
pub const DEFAULT_SSH_PORT: u16 = 22;
/// Default SSH user when the caller does not specify one.
pub const DEFAULT_SSH_USER: &str = "root";

/// Result of parsing a pasted SSH target such as `user@host:port`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedSshTarget {
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
}

/// Parse `host`, `user@host`, `host:port`, `user@host:port` and
/// `[ipv6]:port` (also `user@[ipv6]:port` and bare IPv6 addresses).
pub fn parse_ssh_target(raw: &str) -> Result<ParsedSshTarget, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("SSH target must not be empty".to_owned());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err("SSH target must not contain whitespace".to_owned());
    }

    let (user, host_port) = match trimmed.rsplit_once('@') {
        Some((user, rest)) => {
            if user.contains('@') {
                return Err("SSH target contains more than one '@'".to_owned());
            }
            if user.is_empty() {
                return Err("SSH user must not be empty before '@'".to_owned());
            }
            if rest.is_empty() {
                return Err("SSH host must not be empty after '@'".to_owned());
            }
            (Some(user.to_owned()), rest)
        }
        None => (None, trimmed),
    };

    let (host, port) = parse_host_port(host_port)?;
    Ok(ParsedSshTarget { host, port, user })
}

fn parse_host_port(input: &str) -> Result<(String, u16), String> {
    if input.is_empty() {
        return Err("SSH host must not be empty".to_owned());
    }

    if let Some(rest) = input.strip_prefix('[') {
        let Some(close) = rest.find(']') else {
            return Err("unmatched '[' in SSH target (expected `[ipv6]:port`)".to_owned());
        };
        let host = &rest[..close];
        let after = &rest[close + 1..];
        if host.is_empty() {
            return Err("IPv6 host must not be empty".to_owned());
        }
        let canonical = host
            .parse::<Ipv6Addr>()
            .map_err(|_| format!("invalid IPv6 address `{host}`"))?
            .to_string();
        let port = if after.is_empty() {
            DEFAULT_SSH_PORT
        } else if let Some(port_str) = after.strip_prefix(':') {
            parse_port(port_str)?
        } else {
            return Err(format!(
                "unexpected characters `{after}` after IPv6 address; expected `:port`"
            ));
        };
        return Ok((canonical, port));
    }

    if input.contains('[') || input.contains(']') {
        return Err("unmatched bracket in SSH target".to_owned());
    }

    let colon_count = input.matches(':').count();
    if colon_count > 1 {
        if let Ok(addr) = input.parse::<Ipv6Addr>() {
            return Ok((addr.to_string(), DEFAULT_SSH_PORT));
        }
        return Err(format!(
            "invalid SSH target `{input}`: IPv6 addresses with a port must use `[addr]:port`"
        ));
    }

    if colon_count == 1 {
        let Some((host, port_str)) = input.split_once(':') else {
            return Err("invalid SSH target".to_owned());
        };
        if host.is_empty() {
            return Err("SSH host must not be empty".to_owned());
        }
        let port = parse_port(port_str)?;
        return Ok((host.to_owned(), port));
    }

    Ok((input.to_owned(), DEFAULT_SSH_PORT))
}

fn parse_port(raw: &str) -> Result<u16, String> {
    if raw.is_empty() {
        return Err("invalid SSH port: port is missing after ':'".to_owned());
    }
    if !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!(
            "invalid SSH port `{raw}`: expected a number in 1..=65535"
        ));
    }
    let port: u32 = raw
        .parse()
        .map_err(|_| format!("invalid SSH port `{raw}`: expected a number in 1..=65535"))?;
    if port == 0 || port > u16::MAX as u32 {
        return Err(format!(
            "invalid SSH port `{port}`: expected a number in 1..=65535"
        ));
    }
    Ok(port as u16)
}

fn default_ssh_port() -> u16 {
    DEFAULT_SSH_PORT
}

fn default_ssh_user() -> String {
    DEFAULT_SSH_USER.to_owned()
}

/// Saved SSH host configuration compatible with the mobile `Machine` model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostConfig {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    #[serde(default = "default_ssh_user")]
    pub user: String,
    /// TOFU `SHA256:...` fingerprint, filled after a successful connection.
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default, alias = "hc_version")]
    pub hc_version: String,
    #[serde(default, alias = "agent_version")]
    pub agent_version: String,
    #[serde(default, alias = "last_seen")]
    pub last_seen: String,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            host: String::new(),
            port: DEFAULT_SSH_PORT,
            user: DEFAULT_SSH_USER.to_owned(),
            fingerprint: String::new(),
            hc_version: String::new(),
            agent_version: String::new(),
            last_seen: String::new(),
        }
    }
}

impl HostConfig {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        host: impl Into<String>,
        port: u16,
        user: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            host: host.into(),
            port,
            user: user.into(),
            ..Self::default()
        }
    }

    /// Trim fields, apply defaults and validate the core SSH fields.
    pub fn normalize(&mut self) -> Result<(), String> {
        self.id = self.id.trim().to_owned();
        self.host = self.host.trim().to_owned();
        // Canonicalize IPv6 literals (strip optional brackets, compress
        // zero-runs) so the same host always maps to one pool/TOFU key.
        let bare = self
            .host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(&self.host)
            .to_owned();
        if let Ok(addr) = bare.parse::<Ipv6Addr>() {
            self.host = addr.to_string();
        } else if bare != self.host && !bare.is_empty() {
            self.host = bare;
        }
        self.name = self.name.trim().to_owned();
        self.user = self.user.trim().to_owned();
        self.fingerprint = self.fingerprint.trim().to_owned();
        self.hc_version = self.hc_version.trim().to_owned();
        self.agent_version = self.agent_version.trim().to_owned();
        self.last_seen = self.last_seen.trim().to_owned();

        if self.host.is_empty() {
            return Err("host must not be empty".to_owned());
        }
        if self.port == 0 {
            return Err("port must be between 1 and 65535".to_owned());
        }
        if self.user.is_empty() {
            self.user = DEFAULT_SSH_USER.to_owned();
        }
        if self.name.is_empty() {
            self.name = self.host.clone();
        }
        Ok(())
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct HostFile {
    #[serde(default)]
    hosts: Vec<HostConfig>,
}

struct HostState {
    hosts: Vec<HostConfig>,
}

/// Thread-safe host configuration store with optional JSON persistence.
#[derive(Clone)]
pub struct HostStore {
    inner: Arc<Mutex<HostState>>,
    path: Option<PathBuf>,
}

impl HostStore {
    /// Create an ephemeral in-memory host store.
    pub fn in_memory() -> Self {
        Self {
            inner: Arc::new(Mutex::new(HostState { hosts: Vec::new() })),
            path: None,
        }
    }

    /// Open (or lazily create on first add) a JSON-backed host store.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, String> {
        let path = path.into();
        let hosts = load_host_file(&path)?;
        Ok(Self {
            inner: Arc::new(Mutex::new(HostState { hosts })),
            path: Some(path),
        })
    }

    /// Backing file path, if this store is persistent.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Add a host. If `config.id` is empty a deterministic unique id is generated.
    pub fn add(&self, mut config: HostConfig) -> Result<HostConfig, String> {
        config.normalize()?;
        let mut state = self
            .inner
            .lock()
            .map_err(|_| "host store lock poisoned".to_owned())?;

        if config.id.is_empty() {
            config.id = generate_unique_id(&state.hosts, &config);
        }
        if state.hosts.iter().any(|host| host.id == config.id) {
            return Err(format!("host with id `{}` already exists", config.id));
        }

        state.hosts.push(config.clone());
        if let Some(path) = &self.path {
            if let Err(err) = persist_hosts(&state.hosts, path) {
                state.hosts.pop();
                return Err(err);
            }
        }
        Ok(config)
    }

    /// Replace an existing host (matched by `config.id`).
    pub fn update(&self, mut config: HostConfig) -> Result<HostConfig, String> {
        config.normalize()?;
        if config.id.is_empty() {
            return Err("host id must not be empty for update".to_owned());
        }
        let mut state = self
            .inner
            .lock()
            .map_err(|_| "host store lock poisoned".to_owned())?;
        let Some(index) = state
            .hosts
            .iter()
            .position(|host| host.id == config.id)
        else {
            return Err(format!("host with id `{}` not found", config.id));
        };
        let previous = std::mem::replace(&mut state.hosts[index], config.clone());
        if let Some(path) = &self.path {
            if let Err(err) = persist_hosts(&state.hosts, path) {
                state.hosts[index] = previous;
                return Err(err);
            }
        }
        Ok(config)
    }

    /// Remove a host by id. Returns `true` when a record was removed.
    pub fn remove(&self, id: &str) -> Result<bool, String> {
        let id = id.trim();
        if id.is_empty() {
            return Err("host id must not be empty".to_owned());
        }
        let mut state = self
            .inner
            .lock()
            .map_err(|_| "host store lock poisoned".to_owned())?;
        let Some(index) = state.hosts.iter().position(|host| host.id == id) else {
            return Ok(false);
        };
        let removed = state.hosts.remove(index);
        if let Some(path) = &self.path {
            if let Err(err) = persist_hosts(&state.hosts, path) {
                state.hosts.insert(index, removed);
                return Err(err);
            }
        }
        Ok(true)
    }

    /// List all hosts in insertion order.
    pub fn list(&self) -> Vec<HostConfig> {
        self.inner
            .lock()
            .map(|state| state.hosts.clone())
            .unwrap_or_default()
    }

    /// Look up a host by id.
    pub fn get(&self, id: &str) -> Option<HostConfig> {
        let id = id.trim();
        self.inner
            .lock()
            .ok()
            .and_then(|state| state.hosts.iter().find(|host| host.id == id).cloned())
    }
}

fn generate_unique_id(hosts: &[HostConfig], config: &HostConfig) -> String {
    let seed = if !config.name.is_empty() {
        &config.name
    } else {
        &config.host
    };
    let mut base = String::new();
    let mut last_dash = true;
    for ch in seed.chars() {
        if ch.is_ascii_alphanumeric() {
            base.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            base.push('-');
            last_dash = true;
        }
    }
    while base.ends_with('-') {
        base.pop();
    }
    if base.is_empty() {
        base.push_str("host");
    }

    if !hosts.iter().any(|host| host.id == base) {
        return base;
    }
    let mut suffix = 2u32;
    loop {
        let candidate = format!("{base}-{suffix}");
        if !hosts.iter().any(|host| host.id == candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

fn persist_hosts(hosts: &[HostConfig], path: &Path) -> Result<(), String> {
    let file = HostFile {
        hosts: hosts.to_vec(),
    };
    write_json_atomic(path, &file)
}

fn load_host_file(path: &Path) -> Result<Vec<HostConfig>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(Vec::new()),
        Ok(text) => {
            let file: HostFile = serde_json::from_str(&text)
                .map_err(|err| format!("invalid host store `{}`: {err}", path.display()))?;
            Ok(file.hosts)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(format!(
            "failed to read host store `{}`: {err}",
            path.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "yard-mobile-hosts-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn parse_ssh_target_formats() {
        assert_eq!(
            parse_ssh_target("example.com").unwrap(),
            ParsedSshTarget {
                host: "example.com".into(),
                port: 22,
                user: None
            }
        );
        assert_eq!(
            parse_ssh_target("alice@example.com").unwrap(),
            ParsedSshTarget {
                host: "example.com".into(),
                port: 22,
                user: Some("alice".into())
            }
        );
        assert_eq!(
            parse_ssh_target("example.com:2222").unwrap(),
            ParsedSshTarget {
                host: "example.com".into(),
                port: 2222,
                user: None
            }
        );
        assert_eq!(
            parse_ssh_target("alice@example.com:2200").unwrap(),
            ParsedSshTarget {
                host: "example.com".into(),
                port: 2200,
                user: Some("alice".into())
            }
        );
        assert_eq!(
            parse_ssh_target("  bob@example.com:2200  ").unwrap(),
            ParsedSshTarget {
                host: "example.com".into(),
                port: 2200,
                user: Some("bob".into())
            }
        );
    }

    #[test]
    fn parse_ssh_target_ipv6() {
        assert_eq!(
            parse_ssh_target("[2001:db8::1]:2200").unwrap(),
            ParsedSshTarget {
                host: "2001:db8::1".into(),
                port: 2200,
                user: None
            }
        );
        assert_eq!(
            parse_ssh_target("alice@[2001:db8::1]:2200").unwrap(),
            ParsedSshTarget {
                host: "2001:db8::1".into(),
                port: 2200,
                user: Some("alice".into())
            }
        );
        assert_eq!(
            parse_ssh_target("[::1]").unwrap(),
            ParsedSshTarget {
                host: "::1".into(),
                port: 22,
                user: None
            }
        );
        assert_eq!(
            parse_ssh_target("::1").unwrap(),
            ParsedSshTarget {
                host: "::1".into(),
                port: 22,
                user: None
            }
        );
    }

    #[test]
    fn parse_ssh_target_rejects_invalid_inputs() {
        for raw in ["", "   ", "host name", "host:abc", "host:0", "host:65536", "host:", "host:-1"] {
            let err = parse_ssh_target(raw).expect_err(raw);
            assert!(!err.is_empty());
        }
        let port_err = parse_ssh_target("host:abc").unwrap_err();
        assert!(port_err.contains("port"), "unexpected error: {port_err}");
        let port_zero = parse_ssh_target("host:0").unwrap_err();
        assert!(port_zero.contains("port"), "unexpected error: {port_zero}");
        let max_err = parse_ssh_target("host:65536").unwrap_err();
        assert!(max_err.contains("port"), "unexpected error: {max_err}");
        assert!(parse_ssh_target("user@").is_err());
        assert!(parse_ssh_target("@host").is_err());
        assert!(parse_ssh_target("a@b@host").is_err());
        assert!(parse_ssh_target("[::1").is_err());
        assert!(parse_ssh_target("[::1]:99999").is_err());
        assert!(parse_ssh_target("[not-ipv6]:22").is_err());
        assert!(parse_ssh_target("::zz").is_err());
    }

    #[test]
    fn host_store_crud_and_normalization() {
        let store = HostStore::in_memory();
        assert!(store.list().is_empty());

        let added = store
            .add(HostConfig::new("", "", " example.com ", 22, ""))
            .expect("add");
        assert_eq!(added.id, "example-com");
        assert_eq!(added.host, "example.com");
        assert_eq!(added.name, "example.com");
        assert_eq!(added.user, "root");
        assert_eq!(store.get("example-com"), Some(added.clone()));

        let second = store
            .add(HostConfig::new("", "example.com", "other.example.com", 2222, "alice"))
            .expect("add second");
        assert_eq!(second.id, "example-com-2");

        let duplicate = store.add(HostConfig::new("example-com", "dup", "dup.example.com", 22, "root"));
        assert!(duplicate.is_err());

        let invalid = store.add(HostConfig::new("bad", "bad", " ", 22, "root"));
        assert!(invalid.is_err());
        let invalid_port = store.add(HostConfig::new("bad-port", "bad", "h", 0, "root"));
        assert!(invalid_port.is_err());

        let mut updated = added.clone();
        updated.name = "Primary".into();
        updated.hc_version = "1.2.3".into();
        updated.agent_version = "0.4.0".into();
        updated.last_seen = "2026-12-30T00:00:00Z".into();
        updated.fingerprint = "SHA256:abc".into();
        let saved = store.update(updated.clone()).expect("update");
        assert_eq!(saved.name, "Primary");
        assert_eq!(store.get("example-com").unwrap().hc_version, "1.2.3");
        assert!(store.update(HostConfig::new("missing", "x", "h", 22, "root")).is_err());

        assert!(store.remove("example-com").expect("remove"));
        assert!(!store.remove("example-com").expect("remove missing"));
        assert_eq!(store.list().len(), 1);
    }

    #[test]
    fn host_config_machine_camel_case_roundtrip() {
        let mut cfg = HostConfig::new("vps", "VPS", "vps.example.com", 22, "root");
        cfg.hc_version = "1.0".into();
        cfg.agent_version = "0.2".into();
        cfg.last_seen = "now".into();
        let json = serde_json::to_value(&cfg).expect("serialize");
        assert_eq!(json["hcVersion"], "1.0");
        assert_eq!(json["agentVersion"], "0.2");
        assert_eq!(json["lastSeen"], "now");
        let decoded: HostConfig = serde_json::from_value(json).expect("deserialize");
        assert_eq!(decoded, cfg);
    }

    #[test]
    fn host_store_json_persistence() {
        let dir = temp_dir("persist");
        let path = dir.join("hosts.json");
        {
            let store = HostStore::open(&path).expect("open");
            assert!(store.list().is_empty());
            let mut cfg = HostConfig::new("vps", "VPS", "vps.example.com", 2222, "root");
            cfg.hc_version = "1.0.0".into();
            store.add(cfg).expect("add");
        }
        let text = std::fs::read_to_string(&path).expect("read json");
        assert!(text.contains("\"hcVersion\": \"1.0.0\""));
        assert!(text.contains("\"host\": \"vps.example.com\""));

        let reopened = HostStore::open(&path).expect("reopen");
        let list = reopened.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "vps");
        assert_eq!(list[0].port, 2222);

        let mut updated = list[0].clone();
        updated.name = "Renamed".into();
        reopened.update(updated).expect("update");
        assert!(reopened.remove("vps").expect("remove"));

        let reopened2 = HostStore::open(&path).expect("reopen2");
        assert!(reopened2.list().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
