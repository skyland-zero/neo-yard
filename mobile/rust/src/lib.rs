//! `yard-mobile-core` — pure-Rust core shared by Android and iOS adapters.
//!
//! It has no NSH/JNI/C-FFI host coupling; a platform shell can call the typed
//! Rust API directly or dispatch JSON commands through
//! [`MobileCore::handle_command_json`].
//!
//! JSON envelope:
//!
//! ```json
//! { "ok": true, "data": { ... } }
//! { "ok": false, "error": { "code": "...", "message": "..." } }
//! ```

pub mod backend;
pub mod events;
pub mod hc_client;
pub mod hosts;
pub mod keys;
pub mod ssh;
pub mod terminal;
pub mod tofu;
pub mod transcript_watch;

mod storage;

pub use backend::MobileAgentBackend;
pub use events::{EventStreamState, MobileEventSession};
pub use hc_client::MobileHcClient;
pub use terminal::{MobileTerminalSession, TerminalStreamState};
pub use transcript_watch::{MobileTranscriptWatch, TranscriptWatchState};
pub use hosts::{
    DEFAULT_SSH_PORT, DEFAULT_SSH_USER, HostConfig, HostStore, ParsedSshTarget, parse_ssh_target,
};
pub use keys::{
    DEFAULT_KEY_COMMENT, DeviceKeyManager, FileKeyStore, KeyStore, MemoryKeyStore,
};
pub use ssh::{
    BACKOFF_BASE_MS, BACKOFF_MAX_MS, ChannelIo, ChannelReader, ChannelWriter,
    DEFAULT_HC_COMMAND, DEFAULT_REMOTE_AGENT_COMMAND, REMOTE_PROBE_COMMAND, RemoteToolInfo,
    RemoteToolProbe, SshConnection, SshPool, backoff_delay, backoff_delay_jittered,
    connection_key, is_channel_lost_error, is_connection_lost_error,
    is_ssh_transport_lost_error, is_timeout_error, parse_probe_output,
};
pub use tofu::{KnownHost, TofuStatus, TofuStore};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use yard_core::{
    TranscriptCandidate, TranscriptCursor, TranscriptTailResult,
};

/// Public device-key information returned by `keys.get` / `keys.regenerate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyInfo {
    pub public_key: String,
    pub fingerprint: String,
    pub comment: String,
}

/// Connection summary returned by `ssh.connect`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshConnectInfo {
    pub host_id: String,
    pub endpoint: String,
    pub fingerprint: String,
    pub host_key_status: String,
    pub connected: bool,
    pub connection_id: u64,
}

struct CmdError {
    code: &'static str,
    message: String,
}

impl CmdError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn invalid_params(message: impl Into<String>) -> Self {
        Self::new("invalid_params", message)
    }

    fn not_connected(message: impl Into<String>) -> Self {
        Self::new("not_connected", message)
    }
}

#[derive(Debug, Deserialize)]
struct CommandRequest {
    #[serde(alias = "command", alias = "method")]
    cmd: Option<String>,
    #[serde(default)]
    params: Value,
}

/// Unified mobile core facade aggregating keys, TOFU, hosts and SSH.
pub struct MobileCore {
    keys: DeviceKeyManager,
    tofu: TofuStore,
    hosts: HostStore,
    ssh: SshPool,
    active_host: Mutex<Option<String>>,
    hc_clients: Mutex<HashMap<String, Arc<MobileHcClient>>>,
    hc_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Weak registries so closing a terminal/event stream never races a newer
    /// attach for the same target; disconnect cleanup upgrades and detaches.
    terminal_sessions: Mutex<Vec<(String, Weak<MobileTerminalSession>)>>,
    event_sessions: Mutex<HashMap<String, Arc<MobileEventSession>>>,
    backends: Mutex<HashMap<String, Arc<MobileAgentBackend>>>,
    backend_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    windows_hosts: Mutex<HashSet<String>>,
    /// Last failed `yard-agent` attach per host, retried after a short cooldown.
    backend_attach_errors: Mutex<HashMap<String, (Instant, String)>>,
}

fn host_lock(
    locks: &Mutex<HashMap<String, Arc<Mutex<()>>>>,
    host_id: &str,
) -> Arc<Mutex<()>> {
    if let Ok(mut map) = locks.lock() {
        return Arc::clone(
            map.entry(host_id.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        );
    }
    Arc::new(Mutex::new(()))
}

impl MobileCore {
    /// Open persistent stores under `data_dir` and load/create the device key.
    pub fn open(data_dir: impl AsRef<Path>) -> Result<Self, String> {
        let dir = data_dir.as_ref();
        std::fs::create_dir_all(dir).map_err(|err| {
            format!(
                "failed to create mobile data directory `{}`: {err}",
                dir.display()
            )
        })?;
        let key_dir = dir.join("keys");
        std::fs::create_dir_all(&key_dir).map_err(|err| {
            format!(
                "failed to create mobile key directory `{}`: {err}",
                key_dir.display()
            )
        })?;
        let key_store = Arc::new(FileKeyStore::new(key_dir.join("id_ed25519")));
        let keys = DeviceKeyManager::load_or_create(key_store)?;
        let tofu = TofuStore::open(dir.join("known_hosts.json"))?;
        let hosts = HostStore::open(dir.join("hosts.json"))?;
        let ssh = SshPool::new()?;
        Ok(Self::with_parts(keys, tofu, hosts, ssh))
    }

    /// Create an ephemeral core backed only by memory (intended for tests).
    pub fn in_memory() -> Result<Self, String> {
        let keys = DeviceKeyManager::load_or_create(Arc::new(MemoryKeyStore::new()))?;
        let ssh = SshPool::new()?;
        Ok(Self::with_parts(
            keys,
            TofuStore::in_memory(),
            HostStore::in_memory(),
            ssh,
        ))
    }

    /// Assemble a core from pre-built components.
    pub fn with_parts(
        keys: DeviceKeyManager,
        tofu: TofuStore,
        hosts: HostStore,
        ssh: SshPool,
    ) -> Self {
        Self {
            keys,
            tofu,
            hosts,
            ssh,
            active_host: Mutex::new(None),
            hc_clients: Mutex::new(HashMap::new()),
            hc_locks: Mutex::new(HashMap::new()),
            terminal_sessions: Mutex::new(Vec::new()),
            event_sessions: Mutex::new(HashMap::new()),
            backends: Mutex::new(HashMap::new()),
            backend_locks: Mutex::new(HashMap::new()),
            windows_hosts: Mutex::new(HashSet::new()),
            backend_attach_errors: Mutex::new(HashMap::new()),
        }
    }

    pub fn keys(&self) -> &DeviceKeyManager {
        &self.keys
    }

    pub fn tofu(&self) -> &TofuStore {
        &self.tofu
    }

    pub fn hosts(&self) -> &HostStore {
        &self.hosts
    }

    pub fn ssh(&self) -> &SshPool {
        &self.ssh
    }

    /// Snapshot of the device public key and its fingerprint.
    pub fn key_info(&self) -> KeyInfo {
        KeyInfo {
            public_key: self.keys.public_key_openssh(),
            fingerprint: self.keys.fingerprint_sha256(),
            comment: self.keys.comment(),
        }
    }

    /// Regenerate the device key (default comment `yard@android`).
    pub fn regenerate_key(&self, comment: Option<&str>) -> Result<KeyInfo, String> {
        match comment.map(str::trim).filter(|value| !value.is_empty()) {
            Some(comment) => self.keys.regenerate_with_comment(comment)?,
            None => self.keys.regenerate()?,
        }
        Ok(self.key_info())
    }

    pub fn hosts_list(&self) -> Vec<HostConfig> {
        self.hosts.list()
    }

    pub fn hosts_add(&self, config: HostConfig) -> Result<HostConfig, String> {
        self.hosts.add(config)
    }

    /// Forget cached remote-OS detection for a host (call when its endpoint
    /// changes so the next probe re-detects POSIX vs Windows).
    pub fn clear_windows_host_cache(&self, host_id: &str) {
        if let Ok(mut set) = self.windows_hosts.lock() {
            set.remove(host_id);
        }
    }

    pub fn hosts_remove(&self, id: &str) -> Result<bool, String> {
        // A removed host must not leave a live (or still-connecting) SSH
        // session, cached attachments or platform flags behind.
        self.disconnect_host(Some(id));
        if let Ok(mut set) = self.windows_hosts.lock() {
            set.remove(id);
        }
        if let Ok(mut map) = self.hc_locks.lock() {
            map.remove(id);
        }
        if let Ok(mut map) = self.backend_locks.lock() {
            map.remove(id);
        }
        self.hosts.remove(id)
    }

    pub fn tofu_list(&self) -> Vec<KnownHost> {
        self.tofu.list()
    }

    pub fn tofu_reset(&self, host: &str, port: u16) -> Result<bool, String> {
        self.tofu.reset(host, port)
    }

    /// Connect to `config`, cache the connection and make it the active host.
    pub fn connect_host(&self, config: &HostConfig) -> Result<SshConnectInfo, String> {
        let mut normalized = config.clone();
        normalized.normalize()?;
        let pool_key = crate::ssh::connection_key(&normalized);
        let _ = pool_key;
        let connection = self.ssh.connect(&normalized, &self.keys, &self.tofu)?;
        let host_id = connection.host_id().to_owned();

        // Reusing a live connection keeps its hc/agent/event/terminal channels
        // attached; only attachments that belong to a *different* (older) SSH
        // instance are dropped. Scoping by instance id means a concurrent
        // attach to this very connection is never torn down.
        self.clear_attachments_except(&host_id, connection.instance_id());

        if let Some(mut stored) = self.hosts.get(&host_id) {
            stored.fingerprint = connection.fingerprint().to_owned();
            if let Err(err) = self.hosts.update(stored) {
                return Err(format!("SSH connected but failed to update host record: {err}"));
            }
        }
        if let Ok(mut active) = self.active_host.lock() {
            *active = Some(host_id.clone());
        }
        Ok(SshConnectInfo {
            host_id,
            endpoint: connection.endpoint().to_owned(),
            fingerprint: connection.fingerprint().to_owned(),
            host_key_status: connection.host_key_status().status_name().to_owned(),
            connected: connection.is_connected(),
            connection_id: connection.instance_id(),
        })
    }

    /// Disconnect one host (or all hosts when `host_id` is `None`).
    pub fn disconnect_host(&self, host_id: Option<&str>) -> bool {
        match host_id.map(str::trim).filter(|id| !id.is_empty()) {
            Some(id) => {
                let existed = self.ssh.disconnect(id);
                self.clear_attachments(id);
                if let Ok(mut active) = self.active_host.lock() {
                    if active.as_deref() == Some(id) {
                        *active = None;
                    }
                }
                existed
            }
            None => {
                let count = self.ssh.disconnect_all();
                let sessions: Vec<Arc<MobileTerminalSession>> = self
                    .terminal_sessions
                    .lock()
                    .map(|mut list| {
                        list.drain(..)
                            .filter_map(|(_, session)| session.upgrade())
                            .collect()
                    })
                    .unwrap_or_default();
                for session in sessions {
                    session.detach();
                }
                let events: Vec<Arc<MobileEventSession>> = self
                    .event_sessions
                    .lock()
                    .map(|mut map| map.drain().map(|(_, session)| session).collect())
                    .unwrap_or_default();
                for session in events {
                    session.detach();
                }
                let clients: Vec<Arc<MobileHcClient>> = self
                    .hc_clients
                    .lock()
                    .map(|mut map| map.drain().map(|(_, client)| client).collect())
                    .unwrap_or_default();
                for client in clients {
                    client.close();
                }
                let backends: Vec<Arc<MobileAgentBackend>> = self
                    .backends
                    .lock()
                    .map(|mut map| map.drain().map(|(_, backend)| backend).collect())
                    .unwrap_or_default();
                for backend in backends {
                    backend.close();
                }
                if let Ok(mut set) = self.windows_hosts.lock() {
                    set.clear();
                }
                if let Ok(mut map) = self.backend_attach_errors.lock() {
                    map.clear();
                }
                if let Ok(mut active) = self.active_host.lock() {
                    *active = None;
                }
                count > 0
            }
        }
    }

    /// Probe remote `hc` / `yard-agent` paths and versions.
    pub fn probe_host(&self, host_id: Option<&str>) -> Result<RemoteToolProbe, String> {
        let (resolved_id, connection) = self.connection_for(host_id)?;
        let conn_id = connection.instance_id();
        let probe = match connection.probe_remote_tools() {
            Ok(probe) => probe,
            Err(err) => {
                self.note_transport_error(&resolved_id, Some(conn_id), &err);
                return Err(err);
            }
        };
        if let Ok(mut set) = self.windows_hosts.lock() {
            if probe.is_windows {
                set.insert(resolved_id);
            } else {
                set.remove(&resolved_id);
            }
        }
        Ok(probe)
    }

    /// Whether the connected host was detected as Windows (no POSIX `sh`).
    pub fn is_windows_host(&self, host_id: Option<&str>) -> bool {
        let resolved = match host_id.map(str::trim).filter(|id| !id.is_empty()) {
            Some(id) => id.to_owned(),
            None => match self
                .active_host
                .lock()
                .ok()
                .and_then(|active| active.clone())
            {
                Some(id) => id,
                None => return false,
            },
        };
        self.windows_hosts
            .lock()
            .ok()
            .is_some_and(|set| set.contains(&resolved))
    }

    /// Probe installed Agent CLIs on a connected host and merge the built-in table.
    /// Falls back to PowerShell `-EncodedCommand` on Windows hosts without `sh`.
    pub fn probe_agents(
        &self,
        host_id: Option<&str>,
    ) -> Result<Vec<yard_core::programs::DetectedAgent>, String> {
        let (resolved_id, connection) = self.connection_for(host_id)?;
        let commands = yard_core::programs::startable_commands();
        let is_win = self.is_windows_host(Some(&resolved_id));
        if !is_win {
            let command = yard_core::programs::remote_check_posix_command(&commands);
            match connection.run_exec_capture(&command) {
                Ok(output) => {
                    if let Ok(installed) =
                        yard_core::programs::parse_installed_output(&commands, &output)
                    {
                        return Ok(yard_core::programs::merge_detected(&installed));
                    }
                }
                // Do not burn another timeout on PowerShell when the SSH
                // session/channel is the thing that failed.
                Err(err) if is_connection_lost_error(&err) || is_timeout_error(&err) => {
                    self.note_transport_error(&resolved_id, Some(connection.instance_id()), &err);
                    return Err(err);
                }
                Err(_) => {}
            }
        }
        let ps_args = yard_core::programs::remote_check_ps_args(&commands);
        let encoded = encode_powershell_command(&ps_args[2]);
        let ps_cmd = format!("powershell.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand {encoded}");
        let output = match connection.run_exec_capture(&ps_cmd) {
            Ok(output) => output,
            Err(err) => {
                self.note_transport_error(&resolved_id, Some(connection.instance_id()), &err);
                return Err(err);
            }
        };
        let installed = yard_core::programs::parse_installed_output(&commands, &output)?;
        if let Ok(mut set) = self.windows_hosts.lock() {
            set.insert(resolved_id);
        }
        Ok(yard_core::programs::merge_detected(&installed))
    }

    /// List `hc` templates for the attached host core.
    pub fn list_templates(&self, host_id: Option<&str>) -> Result<Value, String> {
        let id = self.resolve_host_id(host_id)?;
        let client = self.hc_client_for(Some(&id))?;
        match client.templates_list() {
            Ok(value) => Ok(value),
            Err(err) => {
                self.note_transport_error(&id, client.connection_id(), &err);
                Err(err)
            }
        }
    }

    /// Create a terminal or agent session on the attached host core.
    pub fn create_terminal(
        &self,
        host_id: Option<&str>,
        spec: &yard_hc::TerminalRunSpec,
    ) -> Result<Value, String> {
        let id = self.resolve_host_id(host_id)?;
        let client = self.hc_client_for(Some(&id))?;
        match client.run_spec(spec) {
            Ok(value) => Ok(value),
            Err(err) => {
                self.note_transport_error(&id, client.connection_id(), &err);
                Err(err)
            }
        }
    }

    /// Resolve the herdr-app space id for a project on `host_id` (reusing an
    /// existing herdr-app space, or a deterministic fallback id).
    pub fn herdr_space_id(&self, host_id: Option<&str>, folder: &str, name: &str) -> String {
        let fallback_host = host_id.unwrap_or("local");
        let Ok(id) = self.resolve_host_id(host_id) else {
            return yard_core::tab_sync::stable_herdr_space_id(fallback_host, folder, name);
        };
        match self.hc_client_for(Some(&id)) {
            Ok(client) => client
                .inner()
                .herdr_app_space_id(None, folder, name, fallback_host),
            Err(_) => yard_core::tab_sync::stable_herdr_space_id(fallback_host, folder, name),
        }
    }

    /// Attach (or reuse) the `hc connect` client for a connected host.
    ///
    /// A cached client whose framed connection or SSH channel has closed is
    /// discarded and re-attached instead of being handed out forever.
    pub fn hc_client_for(&self, host_id: Option<&str>) -> Result<Arc<MobileHcClient>, String> {
        let (resolved_id, _) = self.connection_for(host_id)?;
        let lock = host_lock(&self.hc_locks, &resolved_id);
        let _guard = lock
            .lock()
            .map_err(|_| "hc attach lock poisoned".to_owned())?;
        // Re-resolve under the per-host lock: the connection may have been
        // replaced while we waited.
        let (resolved_id, connection) = self.connection_for(Some(&resolved_id))?;
        let conn_id = connection.instance_id();
        let cached = self
            .hc_clients
            .lock()
            .ok()
            .and_then(|map| map.get(&resolved_id).cloned());
        if let Some(client) = cached {
            if !client.is_closed() && client.connection_id() == Some(conn_id) {
                return Ok(client);
            }
            if let Ok(mut map) = self.hc_clients.lock() {
                if map
                    .get(&resolved_id)
                    .is_some_and(|current| Arc::ptr_eq(current, &client))
                {
                    map.remove(&resolved_id);
                }
            }
            client.close();
        }
        let primary_command = if self.is_windows_host(Some(&resolved_id)) {
            DEFAULT_HC_COMMAND
        } else {
            ssh::DEFAULT_HC_COMMAND_POSIX
        };
        let mut attach_result =
            MobileHcClient::attach_ssh(&connection, Some(primary_command));
        if attach_result.is_err()
            && primary_command != DEFAULT_HC_COMMAND
            && !attach_result
                .as_ref()
                .err()
                .is_some_and(|err| is_connection_lost_error(err) || is_timeout_error(err))
        {
            // Non-transport failure (e.g. `sh` unavailable on a Windows host
            // not yet probed): retry with the plain shell-agnostic command.
            attach_result = MobileHcClient::attach_ssh(&connection, Some(DEFAULT_HC_COMMAND));
        }
        let client = match attach_result {
            Ok(client) => Arc::new(client),
            Err(err) => {
                self.note_transport_error(&resolved_id, Some(conn_id), &err);
                return Err(err);
            }
        };
        // The SSH session may have been torn down while `hc connect` attached
        // (5-18s): never cache a client bound to a dead/replaced connection.
        if !self.connection_is_current(&resolved_id, conn_id) {
            client.close();
            return Err(format!(
                "SSH connection is closed while attaching hc for host `{resolved_id}`"
            ));
        }
        if let Ok(mut map) = self.hc_clients.lock() {
            map.insert(resolved_id, Arc::clone(&client));
        }
        Ok(client)
    }

    /// Attach a live terminal stream for `address` and cache it for the UI.
    ///
    /// Replaces any existing attachment for the same host/address. The
    /// previous session is detached after the new stream is registered.
    pub fn terminal_attach(
        &self,
        host_id: Option<&str>,
        address: &str,
        cols: u16,
        rows: u16,
        history: u32,
        display: Value,
    ) -> Result<Arc<MobileTerminalSession>, String> {
        let host = self.resolve_host_id(host_id)?;
        let address = address.trim();
        if address.is_empty() {
            return Err("terminal address must not be empty".to_owned());
        }
        let client = self.hc_client_for(Some(&host))?;
        let conn_id = client.connection_id();
        let session = match MobileTerminalSession::attach(
            Arc::clone(&client),
            address,
            cols,
            rows,
            history,
            display,
        ) {
            Ok(session) => session,
            Err(err) => {
                self.note_transport_error(&host, conn_id, &err);
                return Err(err);
            }
        };
        if let Some(conn_id) = conn_id
            && !self.connection_is_current(&host, conn_id)
        {
            session.detach();
            return Err(format!(
                "SSH connection is closed while attaching terminal for host `{host}`"
            ));
        }
        let key = terminal_session_key(&host, address);
        // Replace (not stack) any previous attachment for the same target so
        // its reader thread and remote stream are released.
        let previous: Vec<Arc<MobileTerminalSession>> = self
            .terminal_sessions
            .lock()
            .map(|mut list| {
                list.retain(|(_, session)| session.strong_count() > 0);
                let previous = list
                    .iter()
                    .filter(|(entry_key, _)| *entry_key == key)
                    .filter_map(|(_, session)| session.upgrade())
                    .collect();
                list.push((key, Arc::downgrade(&session)));
                previous
            })
            .unwrap_or_default();
        for old in previous {
            if !Arc::ptr_eq(&old, &session) {
                old.detach();
            }
        }
        Ok(session)
    }

    /// Look up the newest live attachment for `address` on a host.
    pub fn terminal_session(
        &self,
        host_id: Option<&str>,
        address: &str,
    ) -> Option<Arc<MobileTerminalSession>> {
        let host = self.resolve_host_id(host_id).ok()?;
        let key = terminal_session_key(&host, address.trim());
        self.terminal_sessions.lock().ok().and_then(|list| {
            list.iter()
                .rev()
                .find(|(entry_key, _)| entry_key == &key)
                .and_then(|(_, session)| session.upgrade())
        })
    }

    /// Detach and forget cached attachments for `address` on a host.
    pub fn terminal_detach(&self, host_id: Option<&str>, address: &str) -> bool {
        let host = match self.resolve_host_id(host_id) {
            Ok(host) => host,
            Err(_) => return false,
        };
        let key = terminal_session_key(&host, address.trim());
        let sessions: Vec<Arc<MobileTerminalSession>> = self
            .terminal_sessions
            .lock()
            .map(|mut list| {
                let mut matched = Vec::new();
                list.retain(|(entry_key, session)| {
                    if entry_key == &key {
                        if let Some(session) = session.upgrade() {
                            matched.push(session);
                        }
                        false
                    } else {
                        session.strong_count() > 0
                    }
                });
                matched
            })
            .unwrap_or_default();
        let found = !sessions.is_empty();
        for session in sessions {
            session.detach();
        }
        found
    }

    /// Attach (or replace) the live `events.subscribe` stream for a host.
    pub fn events_attach(
        &self,
        host_id: Option<&str>,
    ) -> Result<Arc<MobileEventSession>, String> {
        let host = self.resolve_host_id(host_id)?;
        let client = self.hc_client_for(Some(&host))?;
        let conn_id = client.connection_id();
        let session = match MobileEventSession::attach(Arc::clone(&client)) {
            Ok(session) => session,
            Err(err) => {
                self.note_transport_error(&host, conn_id, &err);
                return Err(err);
            }
        };
        let previous = self
            .event_sessions
            .lock()
            .ok()
            .and_then(|mut map| map.insert(host, Arc::clone(&session)));
        if let Some(previous) = previous {
            previous.detach();
        }
        Ok(session)
    }

    /// Cached event subscription for a host.
    pub fn events_session(&self, host_id: Option<&str>) -> Option<Arc<MobileEventSession>> {
        let host = self.resolve_host_id(host_id).ok()?;
        self.event_sessions
            .lock()
            .ok()
            .and_then(|map| map.get(&host).cloned())
    }

    /// Detach and forget the event subscription for a host.
    pub fn events_detach(&self, host_id: Option<&str>) -> bool {
        let host = match self.resolve_host_id(host_id) {
            Ok(host) => host,
            Err(_) => return false,
        };
        let session = self
            .event_sessions
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&host));
        if let Some(session) = session {
            session.detach();
            true
        } else {
            false
        }
    }

    /// Attach (or reuse) the `yard-agent` backend for a connected host.
    ///
    /// Failed attaches are retried after a short cooldown rather than
    /// permanently disabling the backend until a manual reconnect.
    pub fn backend_for(&self, host_id: Option<&str>) -> Result<Arc<MobileAgentBackend>, String> {
        const ATTACH_RETRY_COOLDOWN: Duration = Duration::from_secs(2);
        let (resolved_id, _) = self.connection_for(host_id)?;
        let lock = host_lock(&self.backend_locks, &resolved_id);
        let _guard = lock
            .lock()
            .map_err(|_| "backend attach lock poisoned".to_owned())?;
        let (resolved_id, connection) = self.connection_for(Some(&resolved_id))?;
        let conn_id = connection.instance_id();
        let cached = self
            .backends
            .lock()
            .ok()
            .and_then(|map| map.get(&resolved_id).cloned());
        if let Some(backend) = cached {
            if !backend.is_closed() && backend.connection_id() == Some(conn_id) {
                return Ok(backend);
            }
            if let Ok(mut map) = self.backends.lock() {
                if map
                    .get(&resolved_id)
                    .is_some_and(|current| Arc::ptr_eq(current, &backend))
                {
                    map.remove(&resolved_id);
                }
            }
            backend.close();
        }
        if let Ok(errors) = self.backend_attach_errors.lock() {
            if let Some((at, err)) = errors.get(&resolved_id) {
                if at.elapsed() < ATTACH_RETRY_COOLDOWN {
                    return Err(format!(
                        "yard-agent unavailable on host `{resolved_id}`: {err}"
                    ));
                }
            }
        }
        let windows_command = self
            .is_windows_host(Some(&resolved_id))
            .then(|| yard_backend::windows_agent_launch_command(None));
        let attached = match MobileAgentBackend::attach_ssh(&connection, windows_command.as_deref()) {
            Ok(backend) => backend,
            Err(err) => {
                // Channel-level attach failures mean the backend pipe died on
                // a still-live SSH session; prune closed attachments and retry
                // shortly instead of showing a transcript read error.
                if is_connection_lost_error(&err) || is_timeout_error(&err) {
                    self.note_transport_error(&resolved_id, Some(conn_id), &err);
                }
                if let Ok(mut errors) = self.backend_attach_errors.lock() {
                    errors.insert(resolved_id.clone(), (Instant::now(), err.clone()));
                }
                return Err(format!(
                    "yard-agent unavailable on host `{resolved_id}`: {err}"
                ));
            }
        };
        let backend = Arc::new(attached);
        if !self.connection_is_current(&resolved_id, conn_id) {
            backend.close();
            return Err(format!(
                "yard-agent unavailable on host `{resolved_id}`: SSH connection is closed"
            ));
        }
        if let Ok(mut errors) = self.backend_attach_errors.lock() {
            errors.remove(&resolved_id);
        }
        if let Ok(mut map) = self.backends.lock() {
            map.insert(resolved_id, Arc::clone(&backend));
        }
        Ok(backend)
    }

    /// Forward a raw `herdr-core` JSON-RPC call to the attached `hc` client.
    pub fn hc_call(
        &self,
        host_id: Option<&str>,
        method: &str,
        params: Value,
        timeout: Option<Duration>,
    ) -> Result<Value, String> {
        let id = self.resolve_host_id(host_id)?;
        let client = self.hc_client_for(Some(&id))?;
        let result = match timeout {
            Some(timeout) => client.call_with_timeout(method, params, timeout),
            None => client.call(method, params),
        };
        if let Err(err) = &result {
            self.note_transport_error(&id, client.connection_id(), err);
        }
        result
    }

    /// List one remote directory via the attached `yard-agent` backend.
    /// Used by the mobile New Session folder picker.
    pub fn list_dir(
        &self,
        host_id: Option<&str>,
        path: &str,
    ) -> Result<Vec<yard_core::DirEntry>, String> {
        let id = self.resolve_host_id(host_id)?;
        let backend = self.backend_for(Some(&id))?;
        match backend.list_dir(path) {
            Ok(entries) => Ok(entries),
            Err(err) => {
                self.note_transport_error(&id, backend.connection_id(), &err);
                Err(err)
            }
        }
    }

    /// List drives / filesystem roots on a connected host via `yard-agent`.
    pub fn list_drives(
        &self,
        host_id: Option<&str>,
    ) -> Result<Vec<yard_core::DriveEntry>, String> {
        let id = self.resolve_host_id(host_id)?;
        let backend = self.backend_for(Some(&id))?;
        match backend.list_drives() {
            Ok(drives) => Ok(drives),
            Err(err) => {
                self.note_transport_error(&id, backend.connection_id(), &err);
                Err(err)
            }
        }
    }

    /// Run a fixed read-only Agent CLI command (for example
    /// `pi --list-models` or `opencode models`) on a connected host over the
    /// existing SSH connection and return its stdout. Never opens a terminal
    /// and never touches agent config or transcripts.
    pub fn capture_agent_cli(
        &self,
        host_id: Option<&str>,
        argv: &[String],
    ) -> Result<String, String> {
        let (resolved_id, connection) = self.connection_for(host_id)?;
        let conn_id = connection.instance_id();
        if argv.is_empty() {
            return Err("empty agent CLI command".to_owned());
        }
        if self.is_windows_host(Some(&resolved_id)) {
            return Err("Windows 主机暂不支持自动读取模型列表".to_owned());
        }
        let command = yard_core::programs::remote_capture_posix_command(argv);
        // Network catalog commands such as `agy models` can take ~10s on a
        // cold cache; allow 30s without blocking the UI thread.
        match connection.run_exec_capture_with_timeout(&command, Duration::from_secs(30)) {
            Ok(out) => Ok(out),
            Err(err) => {
                self.note_transport_error(&resolved_id, Some(conn_id), &err);
                Err(err)
            }
        }
    }

    /// Forward `transcript.match` to the attached `yard-agent` backend.
    pub fn transcript_match(
        &self,
        host_id: Option<&str>,
        cwd: &str,
        app_hint: Option<&str>,
        pid_hint: Option<u32>,
        start_ts_ms: Option<u64>,
    ) -> Result<Vec<TranscriptCandidate>, String> {
        let id = self.resolve_host_id(host_id)?;
        let backend = self.backend_for(Some(&id))?;
        match backend.transcript_match(cwd, app_hint, pid_hint, start_ts_ms) {
            Ok(candidates) => Ok(candidates),
            Err(err) => {
                self.note_transport_error(&id, backend.connection_id(), &err);
                Err(err)
            }
        }
    }

    /// Forward `transcript.tail` to the attached `yard-agent` backend.
    pub fn transcript_tail(
        &self,
        host_id: Option<&str>,
        path: &str,
        cursor: Option<&TranscriptCursor>,
        max_items: Option<usize>,
    ) -> Result<TranscriptTailResult, String> {
        let id = self.resolve_host_id(host_id)?;
        let backend = self.backend_for(Some(&id))?;
        match backend.transcript_tail(path, cursor, max_items) {
            Ok(result) => Ok(result),
            Err(err) => {
                self.note_transport_error(&id, backend.connection_id(), &err);
                Err(err)
            }
        }
    }

    /// Query whether the attached `yard-agent` advertises `transcript_watch`.
    /// Returns `Err` for transient attach/ping failures so callers do not
    /// permanently cache "unsupported" after a network hiccup.
    pub fn transcript_watch_capability(&self, host_id: Option<&str>) -> Result<bool, String> {
        let id = self.resolve_host_id(host_id)?;
        let backend = self.backend_for(Some(&id))?;
        match backend.ping() {
            Ok(info) => Ok(info
                .features
                .iter()
                .any(|f| f == yard_core::FEATURE_TRANSCRIPT_WATCH)),
            Err(err) => {
                self.note_transport_error(&id, backend.connection_id(), &err);
                Err(err)
            }
        }
    }

    /// Whether the attached `yard-agent` advertises `transcript_watch`.
    pub fn supports_transcript_watch(&self, host_id: Option<&str>) -> bool {
        self.transcript_watch_capability(host_id).unwrap_or(false)
    }

    /// Return `(supports_image_thumbnail, supports_upload_bytes)` for `host_id`.
    pub fn image_capabilities(&self, host_id: Option<&str>) -> Result<(bool, bool), String> {
        let id = self.resolve_host_id(host_id)?;
        let backend = self.backend_for(Some(&id))?;
        match backend.ping() {
            Ok(info) => Ok((
                info.features
                    .iter()
                    .any(|f| f == yard_core::FEATURE_IMAGE_THUMBNAIL),
                info.features
                    .iter()
                    .any(|f| f == yard_core::FEATURE_UPLOAD_BYTES),
            )),
            Err(err) => {
                self.note_transport_error(&id, backend.connection_id(), &err);
                Err(err)
            }
        }
    }

    /// Fetch a resized thumbnail preview from the remote `yard-agent`.
    pub fn read_image_thumbnail(
        &self,
        host_id: Option<&str>,
        path: &str,
        max_edge: u32,
    ) -> Result<yard_core::ImageThumbnailMeta, String> {
        let id = self.resolve_host_id(host_id)?;
        let backend = self.backend_for(Some(&id))?;
        match backend.read_image_thumbnail(path, max_edge) {
            Ok(thumb) => Ok(thumb),
            Err(err) => {
                self.note_transport_error(&id, backend.connection_id(), &err);
                Err(err)
            }
        }
    }

    /// Fetch raw file bytes (base64) from the remote `yard-agent`.
    pub fn read_file_bytes(
        &self,
        host_id: Option<&str>,
        path: &str,
        max_bytes: u64,
    ) -> Result<yard_core::FileBytesMeta, String> {
        let id = self.resolve_host_id(host_id)?;
        let backend = self.backend_for(Some(&id))?;
        match backend.read_file_bytes(path, max_bytes) {
            Ok(meta) => Ok(meta),
            Err(err) => {
                self.note_transport_error(&id, backend.connection_id(), &err);
                Err(err)
            }
        }
    }

    /// Upload an image payload to the remote host's Neo Yard upload cache.
    pub fn write_uploaded_file(
        &self,
        host_id: Option<&str>,
        filename: &str,
        content_base64: &str,
    ) -> Result<yard_core::UploadedFileMeta, String> {
        let id = self.resolve_host_id(host_id)?;
        let backend = self.backend_for(Some(&id))?;
        match backend.write_uploaded_file(filename, content_base64) {
            Ok(meta) => Ok(meta),
            Err(err) => {
                self.note_transport_error(&id, backend.connection_id(), &err);
                Err(err)
            }
        }
    }

    /// Open a dedicated `yard-agent --watch` SSH channel for `path`.
    pub fn open_transcript_watch(
        &self,
        host_id: Option<&str>,
        path: &str,
        cursor: Option<&TranscriptCursor>,
        max_items: Option<usize>,
    ) -> Result<Arc<MobileTranscriptWatch>, String> {
        let (id, connection) = self.connection_for(host_id)?;
        let windows = self.is_windows_host(Some(&id));
        match MobileTranscriptWatch::attach_ssh(
            &connection,
            path,
            cursor,
            max_items,
            windows,
        ) {
            Ok(watch) => Ok(watch),
            Err(err) => {
                self.note_transport_error(&id, Some(connection.instance_id()), &err);
                Err(err)
            }
        }
    }

    fn resolve_host_id(&self, host_id: Option<&str>) -> Result<String, String> {
        match host_id.map(str::trim).filter(|id| !id.is_empty()) {
            Some(id) => Ok(id.to_owned()),
            None => self
                .active_host
                .lock()
                .ok()
                .and_then(|active| active.clone())
                .ok_or_else(|| "no active SSH connection".to_owned()),
        }
    }

    fn connection_for(
        &self,
        host_id: Option<&str>,
    ) -> Result<(String, Arc<SshConnection>), String> {
        let resolved = self.resolve_host_id(host_id)?;
        let connection = self
            .ssh
            .get(&resolved)
            .filter(|connection| connection.is_connected())
            .ok_or_else(|| format!("no active SSH connection for host `{resolved}`"))?;
        Ok((resolved, connection))
    }

    /// Drop the SSH connection and cached attachments for a host so the next
    /// call has to reconnect from scratch.
    pub fn invalidate_host(&self, host_id: Option<&str>) -> bool {
        self.disconnect_host(host_id)
    }

    /// Current SSH connection instance id for a host, if any.
    pub fn connection_instance_id(&self, host_id: &str) -> Option<u64> {
        self.ssh.get(host_id).map(|connection| connection.instance_id())
    }

    /// Whether the pooled SSH session for a host is still open.
    pub fn is_host_connected(&self, host_id: &str) -> bool {
        self.ssh.is_connected(host_id)
    }

    /// Whether a cached `hc connect` channel for a host is still open.
    pub fn has_open_hc_client(&self, host_id: &str) -> bool {
        self.hc_clients
            .lock()
            .ok()
            .and_then(|map| map.get(host_id).cloned())
            .is_some_and(|client| !client.is_closed())
    }

    /// Direct SSH transport liveness check (independent of `hc` channels).
    pub fn ping_host_transport(&self, host_id: &str, timeout: Duration) -> Result<(), String> {
        let (_, connection) = self.connection_for(Some(host_id))?;
        connection.ping_transport(timeout)
    }

    /// Drop and close the cached `hc connect` channel for a host while keeping
    /// the SSH session itself alive. The next hc/event/terminal attach opens a
    /// fresh framed channel on the same SSH connection.
    pub fn reset_hc_client(&self, host_id: &str) -> bool {
        let removed = self
            .hc_clients
            .lock()
            .ok()
            .and_then(|mut map| map.remove(host_id));
        match removed {
            Some(client) => {
                client.close();
                true
            }
            None => false,
        }
    }

    /// Invalidate a host only if it still points at `instance_id`, so a late
    /// cleanup task cannot tear down a newer connection established meanwhile.
    pub fn invalidate_host_instance(&self, host_id: &str, instance_id: Option<u64>) -> bool {
        let Some(instance_id) = instance_id else {
            // No known instance: only clean up when the host is truly gone.
            // A newer connection's attachments must never be wiped by a late
            // cleanup that raced a fast reconnect.
            self.cleanup_after_disconnect(host_id);
            return false;
        };
        if !self.ssh.disconnect_if(host_id, instance_id) {
            return false;
        }
        self.cleanup_after_disconnect(host_id);
        true
    }

    /// Whether `conn_id` is still the live pooled SSH instance for `host_id`.
    fn connection_is_current(&self, host_id: &str, conn_id: u64) -> bool {
        self.ssh
            .get(host_id)
            .is_some_and(|conn| conn.instance_id() == conn_id && conn.is_connected())
    }

    /// After a disconnect: if a newer live connection already replaced the old
    /// one only drop attachments bound to other instances; otherwise drop
    /// everything and forget the active host.
    fn cleanup_after_disconnect(&self, host_id: &str) {
        match self.ssh.get(host_id) {
            Some(conn) if conn.is_connected() => {
                self.clear_attachments_except(host_id, conn.instance_id());
            }
            _ => {
                self.clear_attachments(host_id);
                if let Ok(mut active) = self.active_host.lock() {
                    if active.as_deref() == Some(host_id) {
                        *active = None;
                    }
                }
            }
        }
    }

    /// Mark a transport error as fatal only when the SSH session itself is
    /// gone and the error came from the current connection instance.
    ///
    /// `hc connect`, `yard-agent`, event streams and terminal streams are all
    /// independent channels on one SSH session. A dead channel is recoverable
    /// by rebuilding that channel on the same SSH connection, so it must only
    /// prune the closed attachment instead of tearing down every stream.
    /// Single RPC timeouts are not transport loss and never invalidate here.
    fn note_transport_error(&self, host_id: &str, connection_id: Option<u64>, err: &str) -> bool {
        if !is_connection_lost_error(err) {
            return false;
        }
        let current = self.ssh.get(host_id);
        let Some(connection_id) = connection_id else {
            if current.as_ref().is_some_and(|conn| conn.is_connected()) {
                self.prune_closed_attachments(host_id);
                return false;
            }
            let _ = self.disconnect_host(Some(host_id));
            return true;
        };
        let Some(current) = current else {
            self.prune_closed_attachments(host_id);
            return false;
        };
        if current.instance_id() != connection_id {
            // Stale error from an older connection: never touch the newer one.
            return false;
        }
        if current.is_connected() {
            self.prune_closed_attachments(host_id);
            return false;
        }
        let removed = self.ssh.disconnect_if(host_id, connection_id);
        if !removed {
            return false;
        }
        self.cleanup_after_disconnect(host_id);
        true
    }

    /// Drop only attachments whose underlying channel/stream has closed.
    /// Live terminal/event streams on the same SSH session stay attached.
    fn prune_closed_attachments(&self, host_id: &str) {
        let sessions: Vec<Arc<MobileTerminalSession>> = self
            .terminal_sessions
            .lock()
            .map(|mut list| {
                let mut closed = Vec::new();
                list.retain(|(key, session)| {
                    if terminal_session_host(key) != host_id {
                        return session.strong_count() > 0;
                    }
                    let Some(session) = session.upgrade() else {
                        return false;
                    };
                    if session.is_closed() {
                        closed.push(session);
                        false
                    } else {
                        true
                    }
                });
                closed
            })
            .unwrap_or_default();
        for session in sessions {
            session.detach();
        }
        let closed_events = self.event_sessions.lock().ok().and_then(|mut map| {
            if map.get(host_id).is_some_and(|session| session.is_closed()) {
                map.remove(host_id)
            } else {
                None
            }
        });
        if let Some(events) = closed_events {
            events.detach();
        }
        let closed_client = self.hc_clients.lock().ok().and_then(|mut map| {
            if map.get(host_id).is_some_and(|client| client.is_closed()) {
                map.remove(host_id)
            } else {
                None
            }
        });
        if let Some(client) = closed_client {
            client.close();
        }
        let closed_backend = self.backends.lock().ok().and_then(|mut map| {
            if map.get(host_id).is_some_and(|backend| backend.is_closed()) {
                map.remove(host_id)
            } else {
                None
            }
        });
        if let Some(backend) = closed_backend {
            backend.close();
        }
    }

    /// Drop attachments of `host_id` that are NOT bound to SSH instance `keep`.
    /// Attachments on the kept live connection (including one being attached
    /// concurrently) are left untouched.
    fn clear_attachments_except(&self, host_id: &str, keep: u64) {
        let hc_on_keep = self
            .hc_clients
            .lock()
            .ok()
            .and_then(|map| map.get(host_id).cloned())
            .is_some_and(|client| !client.is_closed() && client.connection_id() == Some(keep));
        let backend_on_keep = self
            .backends
            .lock()
            .ok()
            .and_then(|map| map.get(host_id).cloned())
            .is_some_and(|backend| !backend.is_closed() && backend.connection_id() == Some(keep));
        if hc_on_keep && backend_on_keep {
            return;
        }
        if !hc_on_keep {
            // Terminal/event streams ride on the hc channel: without an hc
            // client on the live connection they are dead.
            let sessions: Vec<Arc<MobileTerminalSession>> = self
                .terminal_sessions
                .lock()
                .map(|mut list| {
                    let mut matched = Vec::new();
                    list.retain(|(key, session)| {
                        if terminal_session_host(key) == host_id {
                            if let Some(session) = session.upgrade() {
                                matched.push(session);
                            }
                            false
                        } else {
                            session.strong_count() > 0
                        }
                    });
                    matched
                })
                .unwrap_or_default();
            for session in sessions {
                session.detach();
            }
            let events = self
                .event_sessions
                .lock()
                .ok()
                .and_then(|mut map| map.remove(host_id));
            if let Some(events) = events {
                events.detach();
            }
            let client = self
                .hc_clients
                .lock()
                .ok()
                .and_then(|mut map| map.remove(host_id));
            if let Some(client) = client {
                client.close();
            }
        }
        if !backend_on_keep {
            let backend = self
                .backends
                .lock()
                .ok()
                .and_then(|mut map| map.remove(host_id));
            if let Some(backend) = backend {
                backend.close();
            }
        }
        if let Ok(mut map) = self.backend_attach_errors.lock() {
            map.remove(host_id);
        }
    }

    /// Drop all attachments of a host. Platform detection (`windows_hosts`)
    /// intentionally survives: a transient reconnect must not make the next
    /// POSIX-vs-Windows decision wrong before the 1.5s re-probe.
    fn clear_attachments(&self, host_id: &str) {
        let sessions: Vec<Arc<MobileTerminalSession>> = self
            .terminal_sessions
            .lock()
            .map(|mut list| {
                let mut matched = Vec::new();
                list.retain(|(key, session)| {
                    if terminal_session_host(key) == host_id {
                        if let Some(session) = session.upgrade() {
                            matched.push(session);
                        }
                        false
                    } else {
                        session.strong_count() > 0
                    }
                });
                matched
            })
            .unwrap_or_default();
        for session in sessions {
            session.detach();
        }
        let events = self
            .event_sessions
            .lock()
            .ok()
            .and_then(|mut map| map.remove(host_id));
        if let Some(events) = events {
            events.detach();
        }
        let client = self
            .hc_clients
            .lock()
            .ok()
            .and_then(|mut map| map.remove(host_id));
        let backend = self
            .backends
            .lock()
            .ok()
            .and_then(|mut map| map.remove(host_id));
        if let Ok(mut map) = self.backend_attach_errors.lock() {
            map.remove(host_id);
        }
        if let Some(client) = client {
            client.close();
        }
        if let Some(backend) = backend {
            backend.close();
        }
    }

    /// Parse and dispatch one JSON command request.
    ///
    /// Supported commands: `keys.get`, `keys.regenerate`, `hosts.list`,
    /// `hosts.parse`, `hosts.add`, `hosts.remove`, `tofu.list`, `tofu.reset`,
    /// `ssh.connect`, `ssh.disconnect`, `ssh.probe`, `agents.probe`,
    /// `hc.templates`, `hc.run`, `transcript.match`, `transcript.tail`,
    /// `hc.call`.
    pub fn handle_command_json(&self, json_req: &str) -> String {
        let request: CommandRequest = match serde_json::from_str(json_req) {
            Ok(request) => request,
            Err(err) => {
                return error_json("invalid_request", &format!("invalid JSON request: {err}"));
            }
        };
        let Some(cmd) = request
            .cmd
            .as_deref()
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty())
        else {
            return error_json("invalid_request", "request is missing a `cmd` field");
        };
        let params = if request.params.is_null() {
            json!({})
        } else {
            request.params
        };
        match self.dispatch(cmd, &params) {
            Ok(data) => ok_json(data),
            Err(err) => error_json(err.code, &err.message),
        }
    }

    fn dispatch(&self, cmd: &str, params: &Value) -> Result<Value, CmdError> {
        match cmd {
            "keys.get" => to_json(self.key_info()),
            "keys.regenerate" => {
                let comment = param_string(params, &["comment"]);
                let info = self
                    .regenerate_key(comment.as_deref())
                    .map_err(|err| CmdError::new("keys_error", err))?;
                let mut value = to_json(info)?;
                if let Some(object) = value.as_object_mut() {
                    object.insert("regenerated".into(), json!(true));
                }
                Ok(value)
            }
            "hosts.list" => to_json(self.hosts_list()),
            "hosts.parse" => {
                let target = param_string(params, &["target", "raw", "address"])
                    .or_else(|| param_string(params, &["ssh_target", "sshTarget"]))
                    .ok_or_else(|| {
                        CmdError::invalid_params(
                            "missing required string parameter `target`",
                        )
                    })?;
                let parsed =
                    parse_ssh_target(&target).map_err(|err| CmdError::new("invalid_target", err))?;
                to_json(parsed)
            }
            "hosts.add" => {
                let config = host_config_from_params(params)?;
                let saved = self
                    .hosts_add(config)
                    .map_err(|err| CmdError::new("hosts_error", err))?;
                to_json(saved)
            }
            "hosts.remove" => {
                let id = require_string(params, "id")?;
                let removed = self
                    .hosts_remove(&id)
                    .map_err(|err| CmdError::new("hosts_error", err))?;
                Ok(json!({ "removed": removed }))
            }
            "tofu.list" => to_json(self.tofu_list()),
            "tofu.reset" => {
                let host = require_string(params, "host")?;
                let port = optional_port(params, "port", DEFAULT_SSH_PORT)?;
                let removed = self
                    .tofu_reset(&host, port)
                    .map_err(|err| CmdError::new("tofu_error", err))?;
                Ok(json!({ "removed": removed }))
            }
            "ssh.connect" => {
                let config = self.resolve_connect_config(params)?;
                match self.connect_host(&config) {
                    Ok(info) => to_json(info),
                    Err(err) => {
                        if err.contains("host key mismatch") {
                            Err(CmdError::new("host_key_mismatch", err))
                        } else {
                            Err(CmdError::new("ssh_error", err))
                        }
                    }
                }
            }
            "ssh.disconnect" => {
                let host_id = param_string(params, &["id", "host_id", "hostId"]);
                let disconnected = self.disconnect_host(host_id.as_deref());
                Ok(json!({ "disconnected": disconnected }))
            }
            "ssh.probe" => {
                let host_id = param_string(params, &["id", "host_id", "hostId"]);
                match self.probe_host(host_id.as_deref()) {
                    Ok(probe) => to_json(probe),
                    Err(err) => Err(map_connection_error(err, "probe_error")),
                }
            }
            "agents.probe" => {
                let host_id = param_string(params, &["id", "host_id", "hostId"]);
                let agents = self
                    .probe_agents(host_id.as_deref())
                    .map_err(|err| map_connection_error(err, "probe_error"))?;
                to_json(agents)
            }
            "hc.templates" => {
                let host_id = param_string(params, &["id", "host_id", "hostId"]);
                self.list_templates(host_id.as_deref())
                    .map_err(|err| map_connection_error(err, "hc_error"))
            }
            "hc.run" => {
                let host_id = param_string(params, &["id", "host_id", "hostId"]);
                let spec = terminal_run_spec_from_params(params)?;
                self.create_terminal(host_id.as_deref(), &spec)
                    .map_err(|err| map_connection_error(err, "hc_error"))
            }
            "transcript.match" => {
                let cwd = require_string(params, "cwd")?;
                let app_hint = param_string(params, &["app_hint", "appHint"]);
                let pid_hint = optional_u64(params, &["pid_hint", "pidHint"])?
                    .map(|value| {
                        u32::try_from(value).map_err(|_| {
                            CmdError::invalid_params("parameter `pid_hint` is out of range")
                        })
                    })
                    .transpose()?;
                let start_ts_ms =
                    optional_u64(params, &["start_ts_ms", "startTsMs"])?;
                let host_id = param_string(params, &["host_id", "hostId", "id"]);
                let candidates = self
                    .transcript_match(
                        host_id.as_deref(),
                        &cwd,
                        app_hint.as_deref(),
                        pid_hint,
                        start_ts_ms,
                    )
                    .map_err(|err| map_connection_error(err, "backend_error"))?;
                to_json(candidates)
            }
            "transcript.tail" => {
                let path = require_string(params, "path")?;
                let cursor = match params.get("cursor") {
                    Some(Value::Null) | None => None,
                    Some(value) => Some(
                        serde_json::from_value::<TranscriptCursor>(value.clone()).map_err(
                            |err| {
                                CmdError::invalid_params(format!(
                                    "parameter `cursor` is invalid: {err}"
                                ))
                            },
                        )?,
                    ),
                };
                let max_items = optional_u64(params, &["max_items", "maxItems"])?
                    .map(|value| {
                        usize::try_from(value).map_err(|_| {
                            CmdError::invalid_params("parameter `max_items` is out of range")
                        })
                    })
                    .transpose()?;
                let host_id = param_string(params, &["host_id", "hostId", "id"]);
                let result = self
                    .transcript_tail(
                        host_id.as_deref(),
                        &path,
                        cursor.as_ref(),
                        max_items,
                    )
                    .map_err(|err| map_connection_error(err, "backend_error"))?;
                to_json(result)
            }
            "hc.call" => {
                let method = require_string(params, "method")?;
                let call_params = match params.get("params") {
                    Some(Value::Null) | None => json!({}),
                    Some(value) => value.clone(),
                };
                let timeout_ms =
                    optional_u64(params, &["timeout_ms", "timeoutMs"])?.unwrap_or(5_000);
                let host_id = param_string(params, &["host_id", "hostId", "id"]);
                self.hc_call(
                    host_id.as_deref(),
                    &method,
                    call_params,
                    Some(Duration::from_millis(timeout_ms)),
                )
                .map_err(|err| map_connection_error(err, "hc_error"))
            }
            other => Err(CmdError::new(
                "unknown_command",
                format!("unknown command `{other}`"),
            )),
        }
    }

    fn resolve_connect_config(&self, params: &Value) -> Result<HostConfig, CmdError> {
        let id = param_string(params, &["id", "host_id", "hostId"]);
        if let Some(id) = id {
            if let Some(stored) = self.hosts.get(&id) {
                return Ok(stored);
            }
            let has_inline_host = params.get("host").is_some()
                || params.get("config").is_some()
                || param_string(params, &["target", "raw", "address"]).is_some();
            if has_inline_host {
                let mut config = host_config_from_params(params)?;
                config.id = id;
                return Ok(config);
            }
            return Err(CmdError::new(
                "not_found",
                format!("host `{id}` not found"),
            ));
        }
        host_config_from_params(params)
    }
}

impl Drop for MobileCore {
    fn drop(&mut self) {
        let _ = self.disconnect_host(None);
    }
}

fn terminal_session_key(host_id: &str, address: &str) -> String {
    format!("{host_id}\0{address}")
}

fn terminal_session_host(key: &str) -> &str {
    key.split_once('\0').map(|(host, _)| host).unwrap_or(key)
}

/// Encode a PowerShell script as UTF-16LE base64 for `-EncodedCommand`.
fn encode_powershell_command(script: &str) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bytes = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
        let b2 = chunk.get(2).copied().unwrap_or(0) as usize;
        out.push(TABLE[b0 >> 2] as char);
        out.push(TABLE[((b0 & 0x03) << 4) | (b1 >> 4)] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((b1 & 0x0f) << 2) | (b2 >> 6)] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[b2 & 0x3f] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn host_config_from_params(params: &Value) -> Result<HostConfig, CmdError> {
    let nested = params
        .get("config")
        .filter(|value| value.is_object())
        .or_else(|| params.get("host").filter(|value| value.is_object()));
    if let Some(object) = nested {
        let mut config: HostConfig = serde_json::from_value(object.clone())
            .map_err(|err| CmdError::invalid_params(format!("invalid host config: {err}")))?;
        config
            .normalize()
            .map_err(|err| CmdError::invalid_params(err))?;
        return Ok(config);
    }

    let mut config = HostConfig::default();
    if let Some(id) = param_string(params, &["id"]) {
        config.id = id;
    }
    if let Some(name) = param_string(params, &["name", "alias"]) {
        config.name = name;
    }
    if let Some(user) = param_string(params, &["user", "username"]) {
        config.user = user;
    }
    if let Some(fingerprint) = param_string(params, &["fingerprint"]) {
        config.fingerprint = fingerprint;
    }
    if let Some(version) = param_string(params, &["hc_version", "hcVersion"]) {
        config.hc_version = version;
    }
    if let Some(version) = param_string(params, &["agent_version", "agentVersion"]) {
        config.agent_version = version;
    }
    if let Some(seen) = param_string(params, &["last_seen", "lastSeen"]) {
        config.last_seen = seen;
    }

    let host_field = params
        .get("host")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|host| !host.is_empty());
    let target = param_string(params, &["target", "raw", "address"])
        .or_else(|| param_string(params, &["ssh_target", "sshTarget"]));
    if let Some(host) = host_field {
        config.host = host.to_owned();
    } else if let Some(target) = target {
        let parsed =
            parse_ssh_target(&target).map_err(|err| CmdError::new("invalid_target", err))?;
        config.host = parsed.host;
        config.port = parsed.port;
        if let Some(user) = parsed.user {
            if params.get("user").is_none() && params.get("username").is_none() {
                config.user = user;
            }
        }
    } else {
        return Err(CmdError::invalid_params(
            "missing required `host` or `target` parameter",
        ));
    }

    if let Some(port) = params.get("port").filter(|value| !value.is_null()) {
        config.port = parse_port_value(port)?;
    }
    config
        .normalize()
        .map_err(|err| CmdError::invalid_params(err))?;
    Ok(config)
}

fn parse_port_value(value: &Value) -> Result<u16, CmdError> {
    let port = match value {
        Value::Number(number) => number
            .as_u64()
            .filter(|port| (1..=u64::from(u16::MAX)).contains(port))
            .map(|port| port as u16),
        Value::String(text) => text
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|port| (1..=u32::from(u16::MAX)).contains(port))
            .map(|port| port as u16),
        _ => None,
    };
    port.ok_or_else(|| {
        CmdError::invalid_params("parameter `port` must be an integer in 1..=65535")
    })
}

fn optional_port(params: &Value, key: &str, default: u16) -> Result<u16, CmdError> {
    match params.get(key) {
        Some(Value::Null) | None => Ok(default),
        Some(value) => parse_port_value(value),
    }
}

fn param_string(params: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(text) = params.get(*key).and_then(Value::as_str) {
            let text = text.trim();
            if !text.is_empty() {
                return Some(text.to_owned());
            }
        }
    }
    None
}

fn require_string(params: &Value, key: &str) -> Result<String, CmdError> {
    match params.get(key) {
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(text.trim().to_owned()),
        Some(Value::Null) | None => Err(CmdError::invalid_params(format!(
            "missing required parameter `{key}`"
        ))),
        Some(_) => Err(CmdError::invalid_params(format!(
            "parameter `{key}` must be a non-empty string"
        ))),
    }
}

fn optional_u64(params: &Value, keys: &[&str]) -> Result<Option<u64>, CmdError> {
    for key in keys {
        match params.get(*key) {
            None | Some(Value::Null) => {}
            Some(value) => {
                let number = value.as_u64().ok_or_else(|| {
                    CmdError::invalid_params(format!(
                        "parameter `{key}` must be a non-negative integer"
                    ))
                })?;
                return Ok(Some(number));
            }
        }
    }
    Ok(None)
}

fn optional_bool(params: &Value, keys: &[&str]) -> Result<Option<bool>, CmdError> {
    for key in keys {
        match params.get(*key) {
            None | Some(Value::Null) => {}
            Some(value) => {
                let Some(flag) = value.as_bool() else {
                    return Err(CmdError::invalid_params(format!(
                        "parameter `{key}` must be a boolean"
                    )));
                };
                return Ok(Some(flag));
            }
        }
    }
    Ok(None)
}

fn terminal_run_spec_from_params(
    params: &Value,
) -> Result<yard_hc::TerminalRunSpec, CmdError> {
    let argv = match params.get("argv") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str().map(str::to_owned).ok_or_else(|| {
                    CmdError::invalid_params("parameter `argv` must be an array of strings")
                })
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => {
            return Err(CmdError::invalid_params(
                "parameter `argv` must be an array of strings",
            ));
        }
    };
    let size = match params.get("size") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let cols = value
                .get("cols")
                .and_then(Value::as_u64)
                .or_else(|| value.get(0).and_then(Value::as_u64));
            let rows = value
                .get("rows")
                .and_then(Value::as_u64)
                .or_else(|| value.get(1).and_then(Value::as_u64));
            let (Some(cols), Some(rows)) = (cols, rows) else {
                return Err(CmdError::invalid_params(
                    "parameter `size` must contain `cols` and `rows`",
                ));
            };
            let cols = u16::try_from(cols)
                .map_err(|_| CmdError::invalid_params("parameter `size.cols` is out of range"))?;
            let rows = u16::try_from(rows)
                .map_err(|_| CmdError::invalid_params("parameter `size.rows` is out of range"))?;
            Some((cols, rows))
        }
    };
    let labels = match params.get("labels") {
        Some(value) if value.is_object() => value.clone(),
        _ => json!({}),
    };
    Ok(yard_hc::TerminalRunSpec {
        argv,
        line: param_string(params, &["line"]),
        cwd: param_string(params, &["cwd"]),
        labels,
        on: param_string(params, &["on", "machine"]),
        size,
        keep: optional_bool(params, &["keep"])?.unwrap_or(false),
        display: params
            .get("display")
            .filter(|value| !value.is_null())
            .cloned(),
        name: param_string(params, &["name"]),
        no_parent: optional_bool(params, &["no_parent", "noParent"])?.unwrap_or(false),
    })
}

fn map_connection_error(message: String, fallback_code: &'static str) -> CmdError {
    if is_connection_lost_error(&message) || is_ssh_transport_lost_error(&message) {
        CmdError::not_connected(message)
    } else {
        CmdError::new(fallback_code, message)
    }
}

fn to_json<T: Serialize>(value: T) -> Result<Value, CmdError> {
    serde_json::to_value(value)
        .map_err(|err| CmdError::new("serialization_error", format!("{err}")))
}

fn ok_json(data: Value) -> String {
    json!({ "ok": true, "data": data }).to_string()
}

fn error_json(code: &str, message: &str) -> String {
    json!({
        "ok": false,
        "error": {
            "code": code,
            "message": message
        }
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "yard-mobile-core-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn response(core: &MobileCore, request: &str) -> Value {
        let text = core.handle_command_json(request);
        serde_json::from_str(&text).unwrap_or_else(|err| {
            panic!("response was not valid JSON ({err}): {text}");
        })
    }

    #[test]
    fn keys_commands_roundtrip() {
        let core = MobileCore::in_memory().expect("in-memory core");
        let got = response(&core, r#"{"cmd":"keys.get"}"#);
        assert_eq!(got["ok"], true);
        assert!(got["data"]["publicKey"]
            .as_str()
            .unwrap()
            .starts_with("ssh-ed25519 "));
        assert!(got["data"]["fingerprint"]
            .as_str()
            .unwrap()
            .starts_with("SHA256:"));
        assert_eq!(got["data"]["comment"], "yard@android");
        let first_public = got["data"]["publicKey"].as_str().unwrap().to_owned();
        let first_fp = got["data"]["fingerprint"].as_str().unwrap().to_owned();

        let regen = response(
            &core,
            r#"{"cmd":"keys.regenerate","params":{"comment":"yard@test"}}"#,
        );
        assert_eq!(regen["ok"], true);
        assert_eq!(regen["data"]["regenerated"], true);
        assert_eq!(regen["data"]["comment"], "yard@test");
        let second_public = regen["data"]["publicKey"].as_str().unwrap();
        let second_fp = regen["data"]["fingerprint"].as_str().unwrap();
        assert_ne!(second_public, first_public);
        assert_ne!(second_fp, first_fp);
        assert!(second_public.ends_with(" yard@test"));

        let got_again = response(&core, r#"{"cmd":"keys.get"}"#);
        assert_eq!(got_again["data"]["publicKey"], second_public);
        assert_eq!(got_again["data"]["fingerprint"], second_fp);
    }

    #[test]
    fn hosts_commands_roundtrip() {
        let core = MobileCore::in_memory().expect("in-memory core");
        let parsed = response(
            &core,
            r#"{"cmd":"hosts.parse","params":{"target":"alice@example.com:2222"}}"#,
        );
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["data"]["host"], "example.com");
        assert_eq!(parsed["data"]["port"], 2222);
        assert_eq!(parsed["data"]["user"], "alice");

        let bad = response(
            &core,
            r#"{"cmd":"hosts.parse","params":{"target":"example.com:abc"}}"#,
        );
        assert_eq!(bad["ok"], false);
        assert_eq!(bad["error"]["code"], "invalid_target");
        assert!(bad["error"]["message"]
            .as_str()
            .unwrap()
            .contains("port"));

        let added = response(
            &core,
            r#"{"cmd":"hosts.add","params":{"id":"vps","name":"VPS","host":"example.com","port":2222,"user":"alice"}}"#,
        );
        assert_eq!(added["ok"], true);
        assert_eq!(added["data"]["id"], "vps");
        assert_eq!(added["data"]["hcVersion"], "");

        let added_target = response(
            &core,
            r#"{"cmd":"hosts.add","params":{"name":"Tailscale","target":"bob@[2001:db8::1]:2200"}}"#,
        );
        assert_eq!(added_target["ok"], true);
        assert_eq!(added_target["data"]["host"], "2001:db8::1");
        assert_eq!(added_target["data"]["port"], 2200);
        assert_eq!(added_target["data"]["user"], "bob");
        assert_eq!(added_target["data"]["id"], "tailscale");

        let listed = response(&core, r#"{"cmd":"hosts.list"}"#);
        assert_eq!(listed["ok"], true);
        assert_eq!(listed["data"].as_array().unwrap().len(), 2);

        let duplicate = response(
            &core,
            r#"{"cmd":"hosts.add","params":{"id":"vps","host":"other.example.com"}}"#,
        );
        assert_eq!(duplicate["ok"], false);
        assert_eq!(duplicate["error"]["code"], "hosts_error");

        let missing = response(
            &core,
            r#"{"cmd":"hosts.add","params":{"id":"nope"}}"#,
        );
        assert_eq!(missing["ok"], false);
        assert_eq!(missing["error"]["code"], "invalid_params");

        let removed = response(
            &core,
            r#"{"cmd":"hosts.remove","params":{"id":"vps"}}"#,
        );
        assert_eq!(removed["ok"], true);
        assert_eq!(removed["data"]["removed"], true);
        let removed_again = response(
            &core,
            r#"{"cmd":"hosts.remove","params":{"id":"vps"}}"#,
        );
        assert_eq!(removed_again["data"]["removed"], false);

        let listed_after = response(&core, r#"{"cmd":"hosts.list"}"#);
        assert_eq!(listed_after["data"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn tofu_commands_roundtrip() {
        let core = MobileCore::in_memory().expect("in-memory core");
        let empty = response(&core, r#"{"cmd":"tofu.list"}"#);
        assert_eq!(empty["ok"], true);
        assert_eq!(empty["data"].as_array().unwrap().len(), 0);

        let fp = "SHA256:commandtest";
        let status = core
            .tofu()
            .verify_or_trust("example.com", 22, fp)
            .expect("trust");
        assert!(matches!(status, TofuStatus::TrustedFirstUse { .. }));

        let listed = response(&core, r#"{"cmd":"tofu.list"}"#);
        assert_eq!(listed["data"].as_array().unwrap().len(), 1);
        assert_eq!(listed["data"][0]["host"], "example.com");
        assert_eq!(listed["data"][0]["port"], 22);
        assert_eq!(listed["data"][0]["fingerprint"], fp);

        let reset = response(
            &core,
            r#"{"cmd":"tofu.reset","params":{"host":"example.com"}}"#,
        );
        assert_eq!(reset["ok"], true);
        assert_eq!(reset["data"]["removed"], true);
        let reset_again = response(
            &core,
            r#"{"cmd":"tofu.reset","params":{"host":"example.com","port":22}}"#,
        );
        assert_eq!(reset_again["data"]["removed"], false);
        let bad_port = response(
            &core,
            r#"{"cmd":"tofu.reset","params":{"host":"example.com","port":70000}}"#,
        );
        assert_eq!(bad_port["ok"], false);
        assert_eq!(bad_port["error"]["code"], "invalid_params");
    }

    #[test]
    fn disconnected_and_unknown_commands_return_structured_errors() {
        let core = MobileCore::in_memory().expect("in-memory core");

        let hc = response(
            &core,
            r#"{"cmd":"hc.call","params":{"method":"server.status"}}"#,
        );
        assert_eq!(hc["ok"], false);
        assert_eq!(hc["error"]["code"], "not_connected");

        let transcript_match = response(
            &core,
            r#"{"cmd":"transcript.match","params":{"cwd":"/tmp"}}"#,
        );
        assert_eq!(transcript_match["ok"], false);
        assert_eq!(transcript_match["error"]["code"], "not_connected");

        let transcript_tail = response(
            &core,
            r#"{"cmd":"transcript.tail","params":{"path":"/tmp/a.jsonl"}}"#,
        );
        assert_eq!(transcript_tail["ok"], false);
        assert_eq!(transcript_tail["error"]["code"], "not_connected");

        let probe = response(&core, r#"{"cmd":"ssh.probe"}"#);
        assert_eq!(probe["ok"], false);
        assert_eq!(probe["error"]["code"], "not_connected");

        let agents_probe = response(&core, r#"{"cmd":"agents.probe"}"#);
        assert_eq!(agents_probe["ok"], false);
        assert_eq!(agents_probe["error"]["code"], "not_connected");

        let templates = response(&core, r#"{"cmd":"hc.templates"}"#);
        assert_eq!(templates["ok"], false);
        assert_eq!(templates["error"]["code"], "not_connected");

        let run = response(
            &core,
            r#"{"cmd":"hc.run","params":{"argv":["claude"],"keep":true,"no_parent":true}}"#,
        );
        assert_eq!(run["ok"], false);
        assert_eq!(run["error"]["code"], "not_connected");

        let disconnect = response(&core, r#"{"cmd":"ssh.disconnect"}"#);
        assert_eq!(disconnect["ok"], true);
        assert_eq!(disconnect["data"]["disconnected"], false);

        let unknown = response(&core, r#"{"cmd":"nope.nope"}"#);
        assert_eq!(unknown["ok"], false);
        assert_eq!(unknown["error"]["code"], "unknown_command");

        let invalid = response(&core, "not json");
        assert_eq!(invalid["ok"], false);
        assert_eq!(invalid["error"]["code"], "invalid_request");

        let missing_cmd = response(&core, r#"{"params":{}}"#);
        assert_eq!(missing_cmd["ok"], false);
        assert_eq!(missing_cmd["error"]["code"], "invalid_request");

        let missing_method = response(&core, r#"{"cmd":"hc.call"}"#);
        assert_eq!(missing_method["ok"], false);
        assert_eq!(missing_method["error"]["code"], "invalid_params");

        let alias_cmd = response(&core, r#"{"command":"keys.get"}"#);
        assert_eq!(alias_cmd["ok"], true);
    }

    #[test]
    fn file_backed_core_persists_keys_hosts_and_tofu() {
        let dir = temp_dir("persist");
        let first_public;
        let first_fp;
        {
            let core = MobileCore::open(&dir).expect("open core");
            let keys = response(&core, r#"{"cmd":"keys.get"}"#);
            first_public = keys["data"]["publicKey"].as_str().unwrap().to_owned();
            first_fp = keys["data"]["fingerprint"].as_str().unwrap().to_owned();

            let added = response(
                &core,
                r#"{"cmd":"hosts.add","params":{"id":"h1","name":"H1","host":"example.com","port":22,"user":"root"}}"#,
            );
            assert_eq!(added["ok"], true);
            core.tofu()
                .verify_or_trust("example.com", 22, "SHA256:persisted")
                .expect("trust persisted");
        }

        assert!(dir.join("keys").join("id_ed25519").is_file());
        assert!(dir.join("hosts.json").is_file());
        assert!(dir.join("known_hosts.json").is_file());

        {
            let core = MobileCore::open(&dir).expect("reopen core");
            let keys = response(&core, r#"{"cmd":"keys.get"}"#);
            assert_eq!(keys["data"]["publicKey"], first_public);
            assert_eq!(keys["data"]["fingerprint"], first_fp);

            let hosts = response(&core, r#"{"cmd":"hosts.list"}"#);
            assert_eq!(hosts["data"].as_array().unwrap().len(), 1);
            assert_eq!(hosts["data"][0]["id"], "h1");

            let tofu = response(&core, r#"{"cmd":"tofu.list"}"#);
            assert_eq!(tofu["data"].as_array().unwrap().len(), 1);
            assert_eq!(tofu["data"][0]["fingerprint"], "SHA256:persisted");

            let mismatch = core
                .tofu()
                .verify_or_trust("example.com", 22, "SHA256:changed")
                .expect("mismatch result");
            assert!(matches!(mismatch, TofuStatus::Mismatch { .. }));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn powershell_encoded_command_and_connection_error_classification() {
        // UTF-16LE base64 of "hi" -> "aABpAA==" and "a" -> "YQA="
        assert_eq!(encode_powershell_command("hi"), "aABpAA==");
        assert_eq!(encode_powershell_command("a"), "YQA=");
        assert!(is_connection_lost_error(
            "hc RPC `terminal.list`: connection closed"
        ));
        assert!(is_connection_lost_error("hc connection lost"));
        assert!(!is_connection_lost_error(
            "hc RPC `terminal.list` timed out"
        ));
        assert!(is_timeout_error("hc RPC `terminal.list` timed out"));
        assert!(is_connection_lost_error(
            "no active SSH connection for host `vps`"
        ));
        assert!(is_connection_lost_error("channel writer closed"));
        assert!(!is_connection_lost_error(
            "yard-agent unavailable on host `vps`: protocol mismatch"
        ));
        assert!(!is_connection_lost_error(
            "yard-agent unavailable on host `vps`: yard-agent closed stdout"
        ));
        assert!(!is_connection_lost_error("invalid params"));
    }
}
