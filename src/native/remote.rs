//! Pooled dedicated SSH stdio connections to remote `yard-agent` companions.
//!
//! Keeps one long-lived `ssh -T <host> ~/.local/share/neo-yard/yard-agent` pipe
//! per host (strictly separate from `herdr-core` PTY streams), and transparently
//! evicts + reconnects once if a pipe breaks.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use yard_backend::{HostBackend, StdioAgentBackend};
use yard_core::HostId;

struct RemoteAgentPool {
    conns: Mutex<HashMap<String, Arc<StdioAgentBackend>>>,
    /// Per-host connect locks so concurrent callers for the same host share a
    /// single SSH/agent handshake instead of racing and spawning duplicates.
    connect_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl RemoteAgentPool {
    fn new() -> Self {
        Self {
            conns: Mutex::new(HashMap::new()),
            connect_locks: Mutex::new(HashMap::new()),
        }
    }

    fn connect_lock(&self, host: &str) -> Arc<Mutex<()>> {
        let mut guard = self
            .connect_locks
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        Arc::clone(
            guard
                .entry(host.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    fn take_live(&self, host: &str) -> Option<Arc<StdioAgentBackend>> {
        let mut guard = self
            .conns
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        match guard.get(host) {
            Some(existing) if !existing.is_closed() => Some(Arc::clone(existing)),
            Some(_) => guard.remove(host),
            None => None,
        }
    }

    fn get_or_connect(&self, host: &str) -> Result<Arc<StdioAgentBackend>, String> {
        if let Some(existing) = self.take_live(host) {
            return Ok(existing);
        }
        // Serialize connects per host (other hosts stay independent) and
        // double-check after acquiring the lock so N concurrent callers share
        // one connection instead of spawning N ssh processes.
        let lock = self.connect_lock(host);
        let _guard = lock.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(existing) = self.take_live(host) {
            return Ok(existing);
        }
        let conn = Arc::new(StdioAgentBackend::connect_ssh(
            HostId::new(host.to_owned()),
            host,
            None,
        )?);
        let mut guard = self
            .conns
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let slot = guard
            .entry(host.to_owned())
            .or_insert_with(|| Arc::clone(&conn));
        Ok(Arc::clone(slot))
    }

    fn evict_if_same(&self, host: &str, conn: &Arc<StdioAgentBackend>) {
        let removed = {
            let mut guard = self
                .conns
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            if guard.get(host).is_some_and(|c| Arc::ptr_eq(c, conn)) {
                guard.remove(host)
            } else {
                None
            }
        };
        // Dropping the evicted backend closes/kills its ssh child process.
        drop(removed);
    }

    fn disconnect(&self, host: &str) {
        let removed = self
            .conns
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .remove(host);
        drop(removed);
    }

    fn disconnect_all(&self) -> usize {
        let drained: Vec<Arc<StdioAgentBackend>> = {
            let mut guard = self
                .conns
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            guard.drain().map(|(_, conn)| conn).collect()
        };
        let count = drained.len();
        drop(drained);
        count
    }

    fn call<T, F>(&self, host: &str, retry: bool, mut op: F) -> Result<T, String>
    where
        F: FnMut(&dyn HostBackend) -> Result<T, String>,
    {
        let mut conn = self.get_or_connect(host)?;
        if conn.is_closed() {
            self.evict_if_same(host, &conn);
            conn = self.get_or_connect(host)?;
        }
        match op(conn.as_ref()) {
            Ok(val) => Ok(val),
            Err(err) if conn.is_closed() || is_transport_error(&err) => {
                self.evict_if_same(host, &conn);
                if !retry {
                    return Err(err);
                }
                let fresh = self.get_or_connect(host)?;
                op(fresh.as_ref()).inspect_err(|retry_err| {
                    if fresh.is_closed() || is_transport_error(retry_err) {
                        self.evict_if_same(host, &fresh);
                    }
                })
            }
            Err(err) => Err(err),
        }
    }
}

fn is_transport_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    [
        "yard-agent closed stdout",
        "yard-agent write failed",
        "yard-agent read failed",
        "yard-agent connection closed",
        "yard-agent rpc timed out",
        "yard-agent reply id mismatch",
        "bad yard-agent reply",
        "broken pipe",
        "connection reset",
        "connection aborted",
    ]
    .iter()
    .any(|pattern| lower.contains(pattern))
}

fn pool() -> &'static RemoteAgentPool {
    static POOL: OnceLock<RemoteAgentPool> = OnceLock::new();
    POOL.get_or_init(RemoteAgentPool::new)
}

fn validate_host(host: &str) -> Result<&str, String> {
    let host = host.trim();
    if host.is_empty() || host == HostId::LOCAL {
        return Err("invalid remote SSH host".into());
    }
    Ok(host)
}

/// Call a read-only/idempotent remote operation, reconnecting once if the
/// pooled `yard-agent` pipe is broken.
pub fn call_remote<T, F>(host: &str, op: F) -> Result<T, String>
where
    F: FnMut(&dyn HostBackend) -> Result<T, String>,
{
    let host = validate_host(host)?;
    pool().call(host, true, op)
}

/// Call a mutating remote operation (write/delete/rename/git commit). A
/// transport error evicts the dead connection but is NOT retried, because the
/// first attempt may already have been applied before the reply was lost.
pub fn call_remote_once<T, F>(host: &str, op: F) -> Result<T, String>
where
    F: FnMut(&dyn HostBackend) -> Result<T, String>,
{
    let host = validate_host(host)?;
    pool().call(host, false, op)
}

pub fn disconnect_remote(host: &str) {
    pool().disconnect(host.trim());
}

/// Close every pooled remote `yard-agent` SSH connection (used on app exit).
pub fn disconnect_all_remotes() -> usize {
    pool().disconnect_all()
}
