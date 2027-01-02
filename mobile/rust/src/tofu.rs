//! Trust-on-first-use (TOFU) SSH host fingerprint verification.
//!
//! The store keys entries by normalized `host:port` (IPv6 hosts are written
//! as `[addr]:port` in persistence) and either lives in memory or persists to
//! an explicit JSON file:
//!
//! ```json
//! {
//!   "entries": [
//!     { "host": "vps.example.com", "port": 22, "fingerprint": "SHA256:..." }
//!   ]
//! }
//! ```

use crate::storage::write_json_atomic;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Result of checking a server key against the TOFU store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TofuStatus {
    /// No previous record existed; the fingerprint has now been persisted.
    TrustedFirstUse { fingerprint: String },
    /// The fingerprint matches the previously recorded value.
    Matched { fingerprint: String },
    /// The server presented a different key. Callers MUST reject the connection.
    Mismatch { expected: String, actual: String },
}

impl TofuStatus {
    /// Fingerprint accepted by the store, if any.
    pub fn fingerprint(&self) -> Option<&str> {
        match self {
            Self::TrustedFirstUse { fingerprint } | Self::Matched { fingerprint } => {
                Some(fingerprint)
            }
            Self::Mismatch { .. } => None,
        }
    }

    /// Whether this status should allow the connection to proceed.
    pub fn is_accepted(&self) -> bool {
        matches!(self, Self::TrustedFirstUse { .. } | Self::Matched { .. })
    }

    /// Stable machine-readable status label.
    pub fn status_name(&self) -> &'static str {
        match self {
            Self::TrustedFirstUse { .. } => "trusted_first_use",
            Self::Matched { .. } => "matched",
            Self::Mismatch { .. } => "mismatch",
        }
    }
}

/// Persisted record for one host key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownHost {
    pub host: String,
    pub port: u16,
    pub fingerprint: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct TofuFile {
    #[serde(default)]
    entries: Vec<KnownHost>,
}

struct TofuState {
    entries: BTreeMap<String, KnownHost>,
}

/// Thread-safe TOFU host fingerprint store with optional JSON persistence.
#[derive(Clone)]
pub struct TofuStore {
    inner: Arc<Mutex<TofuState>>,
    path: Option<PathBuf>,
}

impl TofuStore {
    /// Create an ephemeral in-memory TOFU store.
    pub fn in_memory() -> Self {
        Self {
            inner: Arc::new(Mutex::new(TofuState {
                entries: BTreeMap::new(),
            })),
            path: None,
        }
    }

    /// Open (or lazily create on first trust) a JSON-backed TOFU store.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, String> {
        let path = path.into();
        let entries = load_tofu_file(&path)?;
        Ok(Self {
            inner: Arc::new(Mutex::new(TofuState { entries })),
            path: Some(path),
        })
    }

    /// Backing file path, if this store is persistent.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Verify `fingerprint_sha256` for `host:port`.
    ///
    /// * First connection: records the fingerprint and returns
    ///   [`TofuStatus::TrustedFirstUse`].
    /// * Later matching connection: returns [`TofuStatus::Matched`].
    /// * Changed fingerprint: leaves the stored value untouched and returns
    ///   [`TofuStatus::Mismatch`]; callers must hard-reject the connection.
    pub fn verify_or_trust(
        &self,
        host: &str,
        port: u16,
        fingerprint_sha256: &str,
    ) -> Result<TofuStatus, String> {
        let host = host.trim();
        if host.is_empty() {
            return Err("host must not be empty".to_owned());
        }
        if port == 0 {
            return Err("port must be between 1 and 65535".to_owned());
        }
        let fingerprint = fingerprint_sha256.trim();
        if fingerprint.is_empty() {
            return Err("fingerprint must not be empty".to_owned());
        }

        let key = endpoint_key(host, port);
        let mut state = self
            .inner
            .lock()
            .map_err(|_| "TOFU store lock poisoned".to_owned())?;
        if let Some(existing) = state.entries.get(&key) {
            if existing.fingerprint == fingerprint {
                return Ok(TofuStatus::Matched {
                    fingerprint: existing.fingerprint.clone(),
                });
            }
            return Ok(TofuStatus::Mismatch {
                expected: existing.fingerprint.clone(),
                actual: fingerprint.to_owned(),
            });
        }

        let entry = KnownHost {
            host: host.to_owned(),
            port,
            fingerprint: fingerprint.to_owned(),
        };
        state.entries.insert(key.clone(), entry);
        if let Some(path) = &self.path {
            if let Err(err) = persist_entries(&state.entries, path) {
                state.entries.remove(&key);
                return Err(err);
            }
        }
        Ok(TofuStatus::TrustedFirstUse {
            fingerprint: fingerprint.to_owned(),
        })
    }

    /// Forget the stored host key for `host:port`. Returns whether an entry existed.
    pub fn reset(&self, host: &str, port: u16) -> Result<bool, String> {
        let host = host.trim();
        if host.is_empty() {
            return Err("host must not be empty".to_owned());
        }
        if port == 0 {
            return Err("port must be between 1 and 65535".to_owned());
        }
        let key = endpoint_key(host, port);
        let mut state = self
            .inner
            .lock()
            .map_err(|_| "TOFU store lock poisoned".to_owned())?;
        let removed = state.entries.remove(&key);
        let Some(entry) = removed else {
            return Ok(false);
        };
        if let Some(path) = &self.path {
            if let Err(err) = persist_entries(&state.entries, path) {
                state.entries.insert(key, entry);
                return Err(err);
            }
        }
        Ok(true)
    }

    /// Look up a stored host key.
    pub fn get(&self, host: &str, port: u16) -> Option<KnownHost> {
        let key = endpoint_key(host, port);
        self.inner
            .lock()
            .ok()
            .and_then(|state| state.entries.get(&key).cloned())
    }

    /// List all stored host keys, sorted by endpoint.
    pub fn list(&self) -> Vec<KnownHost> {
        self.inner
            .lock()
            .map(|state| state.entries.values().cloned().collect())
            .unwrap_or_default()
    }
}

fn normalize_host(host: &str) -> String {
    let trimmed = host.trim();
    let bare = trimmed
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(trimmed);
    if let Ok(addr) = bare.parse::<std::net::Ipv6Addr>() {
        return addr.to_string();
    }
    bare.to_ascii_lowercase()
}

fn endpoint_key(host: &str, port: u16) -> String {
    let host = normalize_host(host);
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn persist_entries(entries: &BTreeMap<String, KnownHost>, path: &Path) -> Result<(), String> {
    let file = TofuFile {
        entries: entries.values().cloned().collect(),
    };
    write_json_atomic(path, &file)
}

fn load_tofu_file(path: &Path) -> Result<BTreeMap<String, KnownHost>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Err(format!(
            // Writes are atomic + fsync'd and always contain JSON, so an empty
            // file means corruption. Silently treating it as "no pinned keys"
            // would downgrade every host to trust-on-first-use (MITM window).
            "TOFU store `{}` is empty or corrupted; refusing to forget pinned host keys \
             (restore or delete the file explicitly to re-trust hosts)",
            path.display()
        )),
        Ok(text) => {
            let file: TofuFile = serde_json::from_str(&text)
                .map_err(|err| format!("invalid TOFU store `{}`: {err}", path.display()))?;
            let mut entries = BTreeMap::new();
            for entry in file.entries {
                entries.insert(endpoint_key(&entry.host, entry.port), entry);
            }
            Ok(entries)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(err) => Err(format!(
            "failed to read TOFU store `{}`: {err}",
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
            "yard-mobile-tofu-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn first_use_then_match_then_mismatch_hard_reject() {
        let store = TofuStore::in_memory();
        let fp1 = "SHA256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let fp2 = "SHA256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

        let first = store
            .verify_or_trust("example.com", 22, fp1)
            .expect("first use");
        assert_eq!(
            first,
            TofuStatus::TrustedFirstUse {
                fingerprint: fp1.to_owned()
            }
        );
        assert!(first.is_accepted());

        let second = store
            .verify_or_trust("example.com", 22, fp1)
            .expect("matched");
        assert_eq!(
            second,
            TofuStatus::Matched {
                fingerprint: fp1.to_owned()
            }
        );
        assert!(second.is_accepted());

        let mismatch = store
            .verify_or_trust("example.com", 22, fp2)
            .expect("mismatch result");
        assert_eq!(
            mismatch,
            TofuStatus::Mismatch {
                expected: fp1.to_owned(),
                actual: fp2.to_owned(),
            }
        );
        assert!(!mismatch.is_accepted());
        assert_eq!(mismatch.fingerprint(), None);

        // Stored value must remain the original one after a mismatch.
        let stored = store.get("example.com", 22).expect("stored entry");
        assert_eq!(stored.fingerprint, fp1);
        assert_eq!(store.list().len(), 1);
    }

    #[test]
    fn reset_allows_trusting_new_fingerprint() {
        let store = TofuStore::in_memory();
        let fp1 = "SHA256:old";
        let fp2 = "SHA256:new";
        store
            .verify_or_trust("host", 2222, fp1)
            .expect("trust old");
        assert_eq!(
            store.verify_or_trust("host", 2222, fp2).unwrap(),
            TofuStatus::Mismatch {
                expected: fp1.to_owned(),
                actual: fp2.to_owned()
            }
        );

        assert!(store.reset("host", 2222).expect("reset"));
        assert!(!store.reset("host", 2222).expect("reset missing"));
        assert!(store.get("host", 2222).is_none());

        let fresh = store.verify_or_trust("host", 2222, fp2).expect("trust new");
        assert_eq!(
            fresh,
            TofuStatus::TrustedFirstUse {
                fingerprint: fp2.to_owned()
            }
        );
        assert_eq!(
            store.verify_or_trust("host", 2222, fp2).unwrap(),
            TofuStatus::Matched {
                fingerprint: fp2.to_owned()
            }
        );
    }

    #[test]
    fn ports_and_hosts_are_distinct_and_case_insensitive() {
        let store = TofuStore::in_memory();
        let fp_a = "SHA256:aaa";
        let fp_b = "SHA256:bbb";
        store.verify_or_trust("Host.Example", 22, fp_a).unwrap();
        assert_eq!(
            store.verify_or_trust("host.example", 22, fp_a).unwrap(),
            TofuStatus::Matched {
                fingerprint: fp_a.to_owned()
            }
        );
        assert_eq!(
            store.verify_or_trust("host.example", 2222, fp_b).unwrap(),
            TofuStatus::TrustedFirstUse {
                fingerprint: fp_b.to_owned()
            }
        );
        assert_eq!(store.list().len(), 2);
    }

    #[test]
    fn validates_host_port_and_fingerprint() {
        let store = TofuStore::in_memory();
        assert!(store.verify_or_trust("", 22, "SHA256:x").is_err());
        assert!(store.verify_or_trust("h", 0, "SHA256:x").is_err());
        assert!(store.verify_or_trust("h", 22, "   ").is_err());
        assert!(store.reset("", 22).is_err());
        assert!(store.reset("h", 0).is_err());
    }

    #[test]
    fn json_persistence_roundtrip_and_mismatch_after_reload() {
        let dir = temp_dir("persist");
        let path = dir.join("known_hosts.json");
        let fp1 = "SHA256:first";
        let fp2 = "SHA256:second";
        {
            let store = TofuStore::open(&path).expect("open");
            assert!(store.list().is_empty());
            assert!(!path.exists());
            store
                .verify_or_trust("vps.example.com", 22, fp1)
                .expect("trust");
            store
                .verify_or_trust("2001:db8::1", 2222, "SHA256:v6")
                .expect("trust v6");
            assert!(path.is_file());
        }

        let text = std::fs::read_to_string(&path).expect("read json");
        assert!(text.contains("\"host\": \"vps.example.com\""));
        assert!(text.contains("\"fingerprint\": \"SHA256:first\""));

        let reopened = TofuStore::open(&path).expect("reopen");
        assert_eq!(reopened.list().len(), 2);
        assert_eq!(
            reopened
                .verify_or_trust("vps.example.com", 22, fp1)
                .expect("matched"),
            TofuStatus::Matched {
                fingerprint: fp1.to_owned()
            }
        );
        assert_eq!(
            reopened
                .verify_or_trust("vps.example.com", 22, fp2)
                .expect("mismatch"),
            TofuStatus::Mismatch {
                expected: fp1.to_owned(),
                actual: fp2.to_owned()
            }
        );

        assert!(reopened.reset("vps.example.com", 22).expect("reset"));
        let reopened2 = TofuStore::open(&path).expect("reopen after reset");
        assert!(reopened2.get("vps.example.com", 22).is_none());
        assert!(reopened2.get("2001:db8::1", 2222).is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_json_file_reports_error() {
        let dir = temp_dir("badjson");
        let path = dir.join("known_hosts.json");
        std::fs::write(&path, "{not json").unwrap();
        let err = TofuStore::open(&path).err().expect("should fail");
        assert!(err.contains("invalid TOFU store"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
