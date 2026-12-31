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
}

impl RemoteAgentPool {
    fn new() -> Self {
        Self {
            conns: Mutex::new(HashMap::new()),
        }
    }

    fn get_or_connect(&self, host: &str) -> Result<Arc<StdioAgentBackend>, String> {
        {
            let guard = self.conns.lock().map_err(|_| "remote pool lock poisoned".to_owned())?;
            if let Some(existing) = guard.get(host) {
                return Ok(Arc::clone(existing));
            }
        }
        // Connect outside the lock so slow/unreachable hosts never block other hosts.
        let conn = Arc::new(StdioAgentBackend::connect_ssh(
            HostId::new(host.to_owned()),
            host,
            None,
        )?);
        let mut guard = self.conns.lock().map_err(|_| "remote pool lock poisoned".to_owned())?;
        let slot = guard
            .entry(host.to_owned())
            .or_insert_with(|| Arc::clone(&conn));
        Ok(Arc::clone(slot))
    }

    fn evict_if_same(&self, host: &str, conn: &Arc<StdioAgentBackend>) {
        if let Ok(mut guard) = self.conns.lock()
            && guard.get(host).is_some_and(|c| Arc::ptr_eq(c, conn))
        {
            guard.remove(host);
        }
    }

    fn disconnect(&self, host: &str) {
        if let Ok(mut guard) = self.conns.lock() {
            guard.remove(host);
        }
    }

    fn call<T, F>(&self, host: &str, mut op: F) -> Result<T, String>
    where
        F: FnMut(&dyn HostBackend) -> Result<T, String>,
    {
        let conn = self.get_or_connect(host)?;
        match op(conn.as_ref()) {
            Ok(val) => Ok(val),
            Err(err) if is_transport_error(&err) => {
                self.evict_if_same(host, &conn);
                let fresh = self.get_or_connect(host)?;
                op(fresh.as_ref()).inspect_err(|retry_err| {
                    if is_transport_error(retry_err) {
                        self.evict_if_same(host, &fresh);
                    }
                })
            }
            Err(err) => Err(err),
        }
    }
}

fn is_transport_error(err: &str) -> bool {
    err.contains("yard-agent closed stdout")
        || err.contains("yard-agent write failed")
        || err.contains("yard-agent read failed")
        || err.contains("reply id mismatch")
}

fn pool() -> &'static RemoteAgentPool {
    static POOL: OnceLock<RemoteAgentPool> = OnceLock::new();
    POOL.get_or_init(RemoteAgentPool::new)
}

pub fn call_remote<T, F>(host: &str, op: F) -> Result<T, String>
where
    F: FnMut(&dyn HostBackend) -> Result<T, String>,
{
    let host = host.trim();
    if host.is_empty() || host == HostId::LOCAL {
        return Err("invalid remote SSH host".into());
    }
    pool().call(host, op)
}

pub fn disconnect_remote(host: &str) {
    pool().disconnect(host.trim());
}
