//! Device-specific Ed25519 key generation and storage abstraction.
//!
//! The private key is always kept in the standard OpenSSH private-key PEM
//! format (`-----BEGIN OPENSSH PRIVATE KEY----- ...`) when crossing the
//! [`KeyStore`] boundary. Android can later wrap that blob with Keystore and
//! iOS with Keychain without changing [`DeviceKeyManager`].

use russh::keys::key::safe_rng;
use russh::keys::ssh_key::LineEnding;
use russh::keys::{Algorithm, HashAlg, PrivateKey, PublicKeyBase64};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

/// Default OpenSSH comment attached to device keys.
pub const DEFAULT_KEY_COMMENT: &str = "yard@android";

/// Persistence backend for the device's OpenSSH-encoded Ed25519 private key.
pub trait KeyStore: Send + Sync {
    /// Load the stored OpenSSH private key, or `None` when nothing is stored yet.
    fn load_private_openssh(&self) -> Result<Option<String>, String>;
    /// Persist the OpenSSH private key, replacing any previous value.
    fn save_private_openssh(&self, pem: &str) -> Result<(), String>;
    /// Remove the stored private key if present.
    fn clear(&self) -> Result<(), String>;
}

/// In-memory store used by tests and ephemeral sessions.
#[derive(Debug, Default)]
pub struct MemoryKeyStore {
    pem: Mutex<Option<String>>,
}

impl MemoryKeyStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Return a copy of the currently stored OpenSSH private key.
    pub fn snapshot(&self) -> Option<String> {
        self.pem.lock().ok().and_then(|guard| guard.clone())
    }
}

impl KeyStore for MemoryKeyStore {
    fn load_private_openssh(&self) -> Result<Option<String>, String> {
        self.pem
            .lock()
            .map(|guard| guard.clone())
            .map_err(|_| "memory key store lock poisoned".to_owned())
    }

    fn save_private_openssh(&self, pem: &str) -> Result<(), String> {
        let mut guard = self
            .pem
            .lock()
            .map_err(|_| "memory key store lock poisoned".to_owned())?;
        *guard = Some(pem.to_owned());
        Ok(())
    }

    fn clear(&self) -> Result<(), String> {
        let mut guard = self
            .pem
            .lock()
            .map_err(|_| "memory key store lock poisoned".to_owned())?;
        *guard = None;
        Ok(())
    }
}

/// Plain-file store for desktop development and local integration tests.
///
/// The file contains exactly the OpenSSH private-key PEM emitted by
/// `PrivateKey::to_openssh(LineEnding::LF)`. On Unix the file is created with
/// `0600` permissions and loading refuses group/world-readable files.
#[derive(Debug, Clone)]
pub struct FileKeyStore {
    path: PathBuf,
}

impl FileKeyStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl KeyStore for FileKeyStore {
    fn load_private_openssh(&self) -> Result<Option<String>, String> {
        match std::fs::read_to_string(&self.path) {
            Ok(contents) => {
                #[cfg(unix)]
                check_private_permissions(&self.path)?;
                if contents.trim().is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(contents))
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(format!(
                "failed to read private key `{}`: {err}",
                self.path.display()
            )),
        }
    }

    fn save_private_openssh(&self, pem: &str) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|err| {
                    format!(
                        "failed to create key directory `{}`: {err}",
                        parent.display()
                    )
                })?;
            }
        }

        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&self.path)
                .map_err(|err| {
                    format!(
                        "failed to open private key `{}` for writing: {err}",
                        self.path.display()
                    )
                })?;
            // Tighten permissions even when replacing an existing file.
            std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600))
                .map_err(|err| {
                    format!(
                        "failed to set 0600 on private key `{}`: {err}",
                        self.path.display()
                    )
                })?;
            file.write_all(pem.as_bytes()).map_err(|err| {
                format!(
                    "failed to write private key `{}`: {err}",
                    self.path.display()
                )
            })?;
            file.sync_all().map_err(|err| {
                format!(
                    "failed to sync private key `{}`: {err}",
                    self.path.display()
                )
            })?;
        }

        #[cfg(not(unix))]
        {
            std::fs::write(&self.path, pem.as_bytes()).map_err(|err| {
                format!(
                    "failed to write private key `{}`: {err}",
                    self.path.display()
                )
            })?;
        }

        Ok(())
    }

    fn clear(&self) -> Result<(), String> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(format!(
                "failed to remove private key `{}`: {err}",
                self.path.display()
            )),
        }
    }
}

#[cfg(unix)]
fn check_private_permissions(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let metadata = std::fs::metadata(path)
        .map_err(|err| format!("failed to stat private key `{}`: {err}", path.display()))?;
    let mode = metadata.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(format!(
            "private key `{}` has insecure permissions {mode:o}; expected 0600",
            path.display()
        ));
    }
    Ok(())
}

/// Loads (or lazily creates) the device Ed25519 key through a [`KeyStore`].
pub struct DeviceKeyManager {
    store: Arc<dyn KeyStore>,
    key: RwLock<Arc<PrivateKey>>,
}

impl DeviceKeyManager {
    /// Load the stored key or generate a fresh one with [`DEFAULT_KEY_COMMENT`].
    pub fn load_or_create(store: Arc<dyn KeyStore>) -> Result<Self, String> {
        Self::load_or_create_with_comment(store, DEFAULT_KEY_COMMENT)
    }

    /// Load the stored key or generate a fresh one with an explicit comment.
    pub fn load_or_create_with_comment(
        store: Arc<dyn KeyStore>,
        comment: &str,
    ) -> Result<Self, String> {
        if let Some(pem) = store.load_private_openssh()? {
            if !pem.trim().is_empty() {
                let key = PrivateKey::from_openssh(pem.trim()).map_err(|err| {
                    format!("invalid stored OpenSSH private key: {err}")
                })?;
                if key.algorithm() != Algorithm::Ed25519 {
                    return Err(format!(
                        "stored key is not an Ed25519 key: {}",
                        key.algorithm()
                    ));
                }
                return Ok(Self {
                    store,
                    key: RwLock::new(Arc::new(key)),
                });
            }
        }

        let key = generate_ed25519(comment)?;
        let pem = encode_private_openssh(&key)?;
        store.save_private_openssh(&pem)?;
        Ok(Self {
            store,
            key: RwLock::new(Arc::new(key)),
        })
    }

    /// Generate a new Ed25519 key pair with [`DEFAULT_KEY_COMMENT`] and overwrite storage.
    pub fn regenerate(&self) -> Result<(), String> {
        self.regenerate_with_comment(DEFAULT_KEY_COMMENT)
    }

    /// Generate a new Ed25519 key pair with `comment` and overwrite storage.
    pub fn regenerate_with_comment(&self, comment: &str) -> Result<(), String> {
        let key = generate_ed25519(comment)?;
        let pem = encode_private_openssh(&key)?;
        self.store.save_private_openssh(&pem)?;
        let mut guard = self
            .key
            .write()
            .map_err(|_| "device key lock poisoned".to_owned())?;
        *guard = Arc::new(key);
        Ok(())
    }

    /// Private key handle suitable for `russh` public-key authentication.
    pub fn private_key(&self) -> Arc<PrivateKey> {
        match self.key.read() {
            Ok(guard) => Arc::clone(&guard),
            Err(poisoned) => Arc::clone(&poisoned.into_inner()),
        }
    }

    /// OpenSSH public key line, e.g. `ssh-ed25519 AAAA... yard@android`.
    pub fn public_key_openssh(&self) -> String {
        let key = self.private_key();
        let public = key.public_key();
        let raw_comment = public.comment().as_str_lossy();
        let comment = if raw_comment.trim().is_empty() {
            DEFAULT_KEY_COMMENT
        } else {
            raw_comment
        };
        format!(
            "{} {} {}",
            public.algorithm(),
            public.public_key_base64(),
            comment
        )
    }

    /// Standard `SHA256:...` fingerprint of the device public key.
    pub fn fingerprint_sha256(&self) -> String {
        self.private_key()
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string()
    }

    /// Comment currently attached to the device key.
    pub fn comment(&self) -> String {
        let key = self.private_key();
        let comment = key.comment().as_str_lossy();
        if comment.trim().is_empty() {
            DEFAULT_KEY_COMMENT.to_owned()
        } else {
            comment.to_owned()
        }
    }

    /// Underlying key store (useful for Keystore/Keychain adapters and tests).
    pub fn key_store(&self) -> Arc<dyn KeyStore> {
        Arc::clone(&self.store)
    }
}

fn generate_ed25519(comment: &str) -> Result<PrivateKey, String> {
    let mut rng = safe_rng();
    let mut key = PrivateKey::random(&mut rng, Algorithm::Ed25519)
        .map_err(|err| format!("failed to generate Ed25519 key: {err}"))?;
    key.set_comment(comment);
    Ok(key)
}

fn encode_private_openssh(key: &PrivateKey) -> Result<String, String> {
    let pem = key
        .to_openssh(LineEnding::LF)
        .map_err(|err| format!("failed to encode OpenSSH private key: {err}"))?;
    Ok(pem.as_str().to_owned())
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
            "yard-mobile-keys-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn ed25519_generation_openssh_and_fingerprint() {
        let store = Arc::new(MemoryKeyStore::new());
        let manager = DeviceKeyManager::load_or_create(store.clone()).expect("load or create");
        let public = manager.public_key_openssh();
        let mut parts = public.split_whitespace();
        assert_eq!(parts.next(), Some("ssh-ed25519"));
        let blob = parts.next().expect("key blob");
        assert!(!blob.is_empty());
        assert_eq!(parts.next(), Some("yard@android"));
        assert!(parts.next().is_none());

        let fingerprint = manager.fingerprint_sha256();
        assert!(fingerprint.starts_with("SHA256:"));
        assert!(fingerprint.len() > "SHA256:".len() + 10);
        assert_eq!(manager.private_key().algorithm(), Algorithm::Ed25519);
        assert!(store.snapshot().is_some());
    }

    #[test]
    fn memory_store_reload_is_stable_and_regenerate_changes_key() {
        let store = Arc::new(MemoryKeyStore::new());
        let first = DeviceKeyManager::load_or_create(store.clone()).expect("first");
        let first_public = first.public_key_openssh();
        let first_fp = first.fingerprint_sha256();

        let reloaded = DeviceKeyManager::load_or_create(store.clone()).expect("reload");
        assert_eq!(reloaded.public_key_openssh(), first_public);
        assert_eq!(reloaded.fingerprint_sha256(), first_fp);

        first
            .regenerate_with_comment("yard@phone")
            .expect("regenerate");
        let new_public = first.public_key_openssh();
        let new_fp = first.fingerprint_sha256();
        assert_ne!(new_public, first_public);
        assert_ne!(new_fp, first_fp);
        assert!(new_public.ends_with(" yard@phone"));

        let reloaded_again = DeviceKeyManager::load_or_create(store).expect("reload again");
        assert_eq!(reloaded_again.public_key_openssh(), new_public);
        assert_eq!(reloaded_again.fingerprint_sha256(), new_fp);
        assert_eq!(reloaded_again.comment(), "yard@phone");
    }

    #[test]
    fn file_store_roundtrip_clear_and_persistence() {
        let dir = temp_dir("file");
        let path = dir.join("device_ed25519");
        let store = Arc::new(FileKeyStore::new(&path));
        assert!(store.load_private_openssh().expect("missing").is_none());

        let manager = DeviceKeyManager::load_or_create(store.clone()).expect("create");
        let public = manager.public_key_openssh();
        let fingerprint = manager.fingerprint_sha256();
        let pem = store
            .load_private_openssh()
            .expect("load")
            .expect("stored pem");
        assert!(pem.contains("-----BEGIN OPENSSH PRIVATE KEY-----"));
        assert!(pem.contains("-----END OPENSSH PRIVATE KEY-----"));
        assert!(path.is_file());

        let reopened = DeviceKeyManager::load_or_create(Arc::new(FileKeyStore::new(&path)))
            .expect("reopen");
        assert_eq!(reopened.public_key_openssh(), public);
        assert_eq!(reopened.fingerprint_sha256(), fingerprint);

        store.clear().expect("clear");
        assert!(!path.exists());
        assert!(store.load_private_openssh().expect("load after clear").is_none());
        // clear is idempotent
        store.clear().expect("clear again");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn regenerate_default_comment_matches_requirement() {
        let store = Arc::new(MemoryKeyStore::new());
        let manager = DeviceKeyManager::load_or_create(store).expect("create");
        let before = manager.fingerprint_sha256();
        manager.regenerate().expect("regenerate default");
        assert_ne!(manager.fingerprint_sha256(), before);
        assert!(manager.public_key_openssh().ends_with(" yard@android"));
    }

    #[cfg(unix)]
    #[test]
    fn file_store_sets_0600_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("perms");
        let path = dir.join("device_ed25519");
        let store = FileKeyStore::new(&path);
        let manager = DeviceKeyManager::load_or_create(Arc::new(store.clone())).expect("create");
        assert!(manager.fingerprint_sha256().starts_with("SHA256:"));
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
