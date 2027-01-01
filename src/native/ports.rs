//! SSH port-forwarding tunnel manager backed by `herdr-core` background terminals.
//!
//! Ported from `refs/herdr-app/defaults/mods/ports/main.js` (including commit `4b03e30`):
//! - Isolated from `herdr-app`: rules live in `%APPDATA%\neo-yard\ports.json` and
//!   tunnels carry label `neo-yard.port=<id>`, so `herdr-app`'s orphan cleaner never kills them.
//! - Tunnels listen on `localhost` (not `127.0.0.1`) for dual-stack loopback and
//!   IIS/`http.sys` `Host: localhost:<port>` compatibility.
//! - Manually stopped `auto: true` rules are held until restarted (or a new tunnel address appears).
//! - Removing a rule immediately kills & removes its tunnel, and orphaned `neo-yard.port`
//!   tunnels with no matching rule are cleaned up after `ORPHAN_MS`.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::state::types::{HcMachine, PortPhase, PortRule, PortRuntime};

pub const PORT_LABEL: &str = "neo-yard.port";
pub const HERDR_PORT_LABEL: &str = "herdr.port";
pub const SETTLE_MS: u64 = 3_000;
pub const ORPHAN_MS: u64 = 6_000;
const WAITING_RETRY_GUARD_MS: u64 = 20_000;

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Returns `true` if a `herdr-core` terminal record is a Neo Yard or Herdr port tunnel
/// (used to hide tunnels from the Agents list and status-bar counts).
pub fn is_port_tunnel(term: &Value) -> bool {
    let Some(labels) = term.get("labels").and_then(Value::as_object) else {
        return false;
    };
    [PORT_LABEL, HERDR_PORT_LABEL].iter().any(|key| {
        labels
            .get(*key)
            .and_then(Value::as_str)
            .is_some_and(|v| !v.is_empty())
    })
}

/// Returns the isolated Neo Yard rule id for a tunnel record, ignoring `herdr.port` tunnels.
pub fn port_label_id(term: &Value) -> Option<&str> {
    term.get("labels")
        .and_then(Value::as_object)
        .and_then(|l| l.get(PORT_LABEL))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

/// Collects live `neo-yard.port` tunnels as `rule_id -> address`.
pub fn live_tunnels(terminals: &[Value]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for term in terminals {
        if let (Some(id), Some(addr)) = (
            port_label_id(term),
            term.get("address").and_then(Value::as_str),
        ) && !addr.is_empty()
        {
            out.insert(id.to_owned(), addr.to_owned());
        }
    }
    out
}

pub fn parse_port(text: &str) -> Option<u16> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    t.parse::<u16>().ok().filter(|&n| n > 0)
}

/// Turns an `hc machine ls` target (`alias`, `user@host`, `user@host:port`, `[ipv6]:port`)
/// into `ssh` destination arguments (`-p <port>` placed before the target).
pub fn target_args(target: &str) -> Option<Vec<String>> {
    let s = target.trim();
    if s.is_empty() || s.chars().any(char::is_whitespace) {
        return None;
    }
    let (user, host_port) = match s.rsplit_once('@') {
        Some((u, rest)) if !u.is_empty() => (Some(u), rest),
        Some(_) => return None,
        None => (None, s),
    };
    let (host, port) = if let Some(rest) = host_port.strip_prefix('[') {
        let (h, after) = rest.split_once(']')?;
        if h.is_empty() {
            return None;
        }
        let p = if after.is_empty() {
            None
        } else {
            let digits = after.strip_prefix(':')?;
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some(digits)
        };
        (format!("[{h}]"), p)
    } else if let Some((h, digits)) = host_port.rsplit_once(':') {
        if h.is_empty()
            || h.contains(':')
            || digits.is_empty()
            || !digits.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        (h.to_owned(), Some(digits))
    } else {
        (host_port.to_owned(), None)
    };
    if host.is_empty() {
        return None;
    }
    let mut args = Vec::with_capacity(3);
    if let Some(p) = port {
        args.push("-p".to_owned());
        args.push(p.to_owned());
    }
    args.push(match user {
        Some(u) => format!("{u}@{host}"),
        None => host,
    });
    Some(args)
}

/// Bind address passed to `ssh -L`: defaults to `localhost` (not `127.0.0.1`) so both
/// IPv4/IPv6 loopback stacks listen and `Host: localhost:<port>` matches IIS/`http.sys`.
pub fn listen_host(bind: &str) -> &str {
    match bind.trim() {
        "0.0.0.0" => "0.0.0.0",
        "::" => "::",
        _ => "localhost",
    }
}

pub fn forward_spec(rule: &PortRule) -> String {
    let remote_host = rule.host.trim();
    let host_fmt = if remote_host.is_empty() {
        "127.0.0.1".to_owned()
    } else if remote_host.contains(':') && !remote_host.starts_with('[') {
        format!("[{remote_host}]")
    } else {
        remote_host.to_owned()
    };
    format!(
        "{}:{}:{}:{}",
        listen_host(&rule.bind),
        rule.local,
        host_fmt,
        rule.remote
    )
}

pub fn tunnel_args(rule: &PortRule, target: &str) -> Option<Vec<String>> {
    let to = target_args(target)?;
    let mut args = vec![
        "-N".to_owned(),
        "-o".to_owned(),
        "ExitOnForwardFailure=yes".to_owned(),
        "-o".to_owned(),
        "ConnectTimeout=10".to_owned(),
        "-o".to_owned(),
        "ServerAliveInterval=30".to_owned(),
        "-o".to_owned(),
        "ServerAliveCountMax=3".to_owned(),
        "-L".to_owned(),
        forward_spec(rule),
    ];
    args.extend(to);
    Some(args)
}

pub fn rule_url(rule: &PortRule) -> String {
    format!("http://localhost:{}", rule.local)
}

pub fn rule_bind_label(rule: &PortRule) -> String {
    format!("{}:{}", listen_host(&rule.bind), rule.local)
}

pub fn ssh_command_line(rule: &PortRule, target: &str) -> String {
    let mut parts = vec!["ssh".to_owned()];
    if let Some(args) = tunnel_args(rule, target) {
        parts.extend(args);
    } else {
        parts.push(target.to_owned());
    }
    parts.join(" ")
}

/// Generates a unique `herdr-core` terminal name (`1..=32` chars of `[a-z0-9-]`).
pub fn new_port_id(seed: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let clean: String = seed
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .take(12)
        .collect();
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let suffix = format!("{:x}{:02x}", (nanos ^ (seq as u32).wrapping_mul(2654435761)) & 0xFFFF, seq & 0xFF);
    let id = if clean.is_empty() {
        format!("port-{suffix}")
    } else {
        format!("port-{clean}-{suffix}")
    };
    id.chars().take(32).collect()
}

pub fn classify_screen(text: &str) -> Option<(PortPhase, String)> {
    let tail = text.trim_end();
    if tail.is_empty() {
        return None;
    }
    let last = tail.lines().last().unwrap_or("").trim();
    let last_low = last.to_ascii_lowercase();
    let tail_low = tail.to_ascii_lowercase();
    let is_prompt = (last_low.contains("password") && last_low.ends_with(':'))
        || (last_low.contains("passphrase") && last_low.ends_with(':'))
        || last_low.ends_with("(yes/no)?")
        || last_low.ends_with("(yes/no/[fingerprint])?");
    if is_prompt {
        return Some((PortPhase::Waiting, last.to_owned()));
    }
    const ERR_PATTERNS: &[&str] = &[
        "permission denied",
        "could not resolve",
        "connection refused",
        "no route to host",
        "bind: address already in use",
        "cannot listen to port",
        "remote port forwarding failed",
        "administratively prohibited",
        "network is unreachable",
    ];
    if ERR_PATTERNS.iter().any(|p| tail_low.contains(p)) {
        return Some((PortPhase::Waiting, last.to_owned()));
    }
    None
}

#[derive(Debug, Clone)]
pub struct EntryInfo {
    pub phase: PortPhase,
    pub address: Option<String>,
    pub at_ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, Default)]
struct RetryState {
    n: u32,
    at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartPlan {
    Launch {
        rule_id: String,
        args: Vec<String>,
    },
    Failed(String),
}

#[derive(Debug, Default)]
pub struct PortManager {
    info: HashMap<String, EntryInfo>,
    tries: HashMap<String, RetryState>,
    held: HashMap<String, String>,
    orphans: HashMap<String, u64>,
    reading: HashSet<String>,
}

impl PortManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn runtime_map(&self, rules: &[PortRule], live: &HashMap<String, String>) -> HashMap<String, PortRuntime> {
        let mut out = HashMap::with_capacity(rules.len());
        for rule in rules {
            let info = self.info.get(&rule.id);
            let live_addr = live.get(&rule.id);
            let phase = if self.held.contains_key(&rule.id) {
                PortPhase::Stopped
            } else if live_addr.is_some() {
                match info.map(|i| i.phase) {
                    Some(PortPhase::Waiting) => PortPhase::Waiting,
                    Some(PortPhase::Up) => PortPhase::Up,
                    _ => PortPhase::Starting,
                }
            } else {
                match info.map(|i| i.phase) {
                    Some(PortPhase::Failed | PortPhase::Waiting | PortPhase::Starting) => {
                        PortPhase::Failed
                    }
                    _ => PortPhase::Stopped,
                }
            };
            out.insert(
                rule.id.clone(),
                PortRuntime {
                    phase,
                    address: live_addr
                        .cloned()
                        .or_else(|| info.and_then(|i| i.address.clone())),
                    error: if phase == PortPhase::Up {
                        None
                    } else {
                        info.and_then(|i| i.error.clone())
                    },
                },
            );
        }
        out
    }

    pub fn plan_start(
        &mut self,
        rule: &PortRule,
        rules: &[PortRule],
        machines: &[HcMachine],
        live: &HashMap<String, String>,
        now: u64,
    ) -> StartPlan {
        self.held.remove(&rule.id);
        let fail = |this: &mut Self, why: String| {
            this.info.insert(
                rule.id.clone(),
                EntryInfo {
                    phase: PortPhase::Failed,
                    address: None,
                    at_ms: now,
                    error: Some(why.clone()),
                },
            );
            StartPlan::Failed(why)
        };
        let Some(m) = machines.iter().find(|m| m.name == rule.machine) else {
            return fail(self, format!("找不到主机 {}", rule.machine));
        };
        if m.via {
            return fail(
                self,
                format!("{} 通过自定义命令连接，不支持 SSH 端口转发", m.display_name),
            );
        }
        let Some(args) = tunnel_args(rule, &m.target) else {
            return fail(self, format!("无法解析 SSH 目标 \"{}\"", m.target));
        };
        // Two ssh -L tunnels on the same local port both bind on Windows and the second
        // silently takes over; prevent clashes before spawning.
        if let Some(clash) = rules.iter().find(|r| {
            r.id != rule.id
                && listen_host(&r.bind) == listen_host(&rule.bind)
                && r.local == rule.local
                && live.contains_key(&r.id)
        }) {
            let clash_label = machines
                .iter()
                .find(|m| m.name == clash.machine)
                .map(|m| m.display_name.as_str())
                .unwrap_or(&clash.machine);
            return fail(
                self,
                format!(
                    "{}:{} 已被 {} 占用转发",
                    listen_host(&rule.bind),
                    rule.local,
                    clash_label
                ),
            );
        }
        self.info.insert(
            rule.id.clone(),
            EntryInfo {
                phase: PortPhase::Starting,
                address: live.get(&rule.id).cloned(),
                at_ms: now,
                error: None,
            },
        );
        StartPlan::Launch {
            rule_id: rule.id.clone(),
            args,
        }
    }

    pub fn is_held(&self, rule_id: &str) -> bool {
        self.held.contains_key(rule_id)
    }

    pub fn on_started(&mut self, rule_id: &str, address: String, now: u64) {
        self.info.insert(
            rule_id.to_owned(),
            EntryInfo {
                phase: PortPhase::Starting,
                address: Some(address),
                at_ms: now,
                error: None,
            },
        );
    }

    pub fn on_start_failed(&mut self, rule_id: &str, error: String, now: u64) {
        self.info.insert(
            rule_id.to_owned(),
            EntryInfo {
                phase: PortPhase::Failed,
                address: self.info.get(rule_id).and_then(|i| i.address.clone()),
                at_ms: now,
                error: Some(error),
            },
        );
    }

    pub fn mark_stopped(&mut self, rule_id: &str, live: &HashMap<String, String>, now: u64) {
        let addr = live.get(rule_id).cloned().unwrap_or_default();
        self.held.insert(rule_id.to_owned(), addr.clone());
        let fallback_addr = if addr.is_empty() {
            self.info.get(rule_id).and_then(|i| i.address.clone())
        } else {
            Some(addr)
        };
        self.info.insert(
            rule_id.to_owned(),
            EntryInfo {
                phase: PortPhase::Stopped,
                address: fallback_addr,
                at_ms: now,
                error: None,
            },
        );
    }

    pub fn mark_removed(&mut self, rule_id: &str) {
        self.held.remove(rule_id);
        self.info.remove(rule_id);
        self.tries.remove(rule_id);
    }

    /// Evaluates tunnel lifecycle and returns:
    /// - `orphans_to_end`: `neo-yard.port` rule ids whose rule has been absent past `ORPHAN_MS`
    /// - `screens_to_read`: `(rule_id, address_or_id, is_dead)` to inspect via `terminal.read`
    pub fn check_tick(
        &mut self,
        rules: &[PortRule],
        live: &HashMap<String, String>,
        now: u64,
    ) -> (Vec<String>, Vec<(String, String, bool)>) {
        let known: HashSet<&str> = rules.iter().map(|r| r.id.as_str()).collect();
        self.orphans.retain(|id, _| live.contains_key(id));
        let mut orphans_to_end = Vec::new();
        for id in live.keys() {
            if known.contains(id.as_str()) {
                continue;
            }
            let first = *self.orphans.entry(id.clone()).or_insert(now);
            if now.saturating_sub(first) >= ORPHAN_MS {
                orphans_to_end.push(id.clone());
            }
        }
        for id in &orphans_to_end {
            self.orphans.remove(id);
        }

        let mut screens_to_read = Vec::new();
        for rule in rules {
            let live_addr = live.get(&rule.id);
            if let Some(addr) = live_addr
                && let Some(held_addr) = self.held.get(&rule.id)
                && held_addr != addr
            {
                self.held.remove(&rule.id);
            }
            let entry = self.info.entry(rule.id.clone()).or_insert(EntryInfo {
                phase: PortPhase::Stopped,
                address: None,
                at_ms: 0,
                error: None,
            });
            let Some(addr) = live_addr else {
                if matches!(
                    entry.phase,
                    PortPhase::Up | PortPhase::Waiting | PortPhase::Starting
                ) {
                    entry.phase = PortPhase::Stopped;
                    let target = entry
                        .address
                        .clone()
                        .unwrap_or_else(|| rule.id.clone());
                    if self.reading.insert(target.clone()) {
                        screens_to_read.push((rule.id.clone(), target, true));
                    }
                }
                continue;
            };
            if entry.address.as_deref() != Some(addr.as_str()) {
                entry.address = Some(addr.clone());
                entry.at_ms = now;
                entry.phase = PortPhase::Starting;
                entry.error = None;
            }
            if matches!(entry.phase, PortPhase::Up | PortPhase::Waiting) {
                continue;
            }
            if now.saturating_sub(entry.at_ms) < 900 {
                continue;
            }
            if self.reading.insert(addr.clone()) {
                screens_to_read.push((rule.id.clone(), addr.clone(), false));
            }
        }

        (orphans_to_end, screens_to_read)
    }

    pub fn apply_screen_result(
        &mut self,
        rule_id: &str,
        target: &str,
        is_dead: bool,
        text: Option<&str>,
        now: u64,
    ) {
        self.reading.remove(target);
        let Some(entry) = self.info.get_mut(rule_id) else {
            return;
        };
        if is_dead {
            if let Some(line) = text
                .and_then(|t| t.lines().map(str::trim).rfind(|l| !l.is_empty()))
            {
                entry.error = Some(line.to_owned());
            }
            return;
        }
        if let Some(t) = text
            && let Some((phase, msg)) = classify_screen(t)
        {
            entry.phase = phase;
            entry.error = Some(msg);
        } else if now.saturating_sub(entry.at_ms) >= SETTLE_MS {
            entry.phase = PortPhase::Up;
            entry.error = None;
            self.tries.remove(rule_id);
        }
    }

    /// Picks at most one `auto: true` rule to restart with exponential backoff (`4s -> 60s`).
    pub fn pick_auto_start(
        &mut self,
        rules: &[PortRule],
        machines: &[HcMachine],
        live: &HashMap<String, String>,
        now: u64,
    ) -> Option<(PortRule, StartPlan)> {
        for rule in rules {
            if !rule.auto || live.contains_key(&rule.id) || self.held.contains_key(&rule.id) {
                continue;
            }
            if let Some(info) = self.info.get(&rule.id)
                && matches!(info.phase, PortPhase::Starting | PortPhase::Waiting)
                && now.saturating_sub(info.at_ms) < WAITING_RETRY_GUARD_MS
            {
                continue;
            }
            let Some(m) = machines.iter().find(|m| m.name == rule.machine) else {
                let why = format!("找不到主机 {}", rule.machine);
                let changed = self
                    .info
                    .get(&rule.id)
                    .and_then(|i| i.error.as_deref())
                    != Some(why.as_str());
                if changed {
                    self.info.insert(
                        rule.id.clone(),
                        EntryInfo {
                            phase: PortPhase::Failed,
                            address: None,
                            at_ms: now,
                            error: Some(why),
                        },
                    );
                }
                continue;
            };
            if m.state != "connected" {
                continue;
            }
            let tries = self.tries.entry(rule.id.clone()).or_default();
            let backoff = 60_000u64.min(4_000u64.saturating_mul(1u64 << tries.n.min(4)));
            if now.saturating_sub(tries.at_ms) < backoff {
                continue;
            }
            tries.at_ms = now;
            tries.n = tries.n.saturating_add(1);
            let plan = self.plan_start(rule, rules, machines, live, now);
            return Some((rule.clone(), plan));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_rule() -> PortRule {
        PortRule {
            id: "port-remote-aaaa".to_owned(),
            machine: "remote".to_owned(),
            host: "127.0.0.1".to_owned(),
            remote: 5000,
            local: 5000,
            bind: "127.0.0.1".to_owned(),
            auto: true,
        }
    }

    fn sample_machines() -> Vec<HcMachine> {
        vec![HcMachine {
            name: "remote".to_owned(),
            display_name: "remote".to_owned(),
            target: "remote".to_owned(),
            state: "connected".to_owned(),
            why: None,
            via: false,
            temporary: false,
            version: None,
        }]
    }

    #[test]
    fn target_args_parses_alias_user_port_and_ipv6() {
        assert_eq!(target_args("vps"), Some(vec!["vps".into()]));
        assert_eq!(
            target_args("root@10.0.0.2:2222"),
            Some(vec!["-p".into(), "2222".into(), "root@10.0.0.2".into()])
        );
        assert_eq!(
            target_args("root@[::1]:2200"),
            Some(vec!["-p".into(), "2200".into(), "root@[::1]".into()])
        );
        assert_eq!(target_args(""), None);
        assert_eq!(target_args("bad host"), None);
    }

    #[test]
    fn forward_spec_defaults_to_localhost_and_brackets_ipv6() {
        let mut r = sample_rule();
        assert_eq!(forward_spec(&r), "localhost:5000:127.0.0.1:5000");
        r.bind = "0.0.0.0".to_owned();
        r.host = "::1".to_owned();
        assert_eq!(forward_spec(&r), "0.0.0.0:5000:[::1]:5000");
    }

    #[test]
    fn filters_port_tunnels_from_agents_but_isolates_herdr_orphans() {
        let ours = json!({ "address": "t1", "labels": { PORT_LABEL: "port-a" } });
        let theirs = json!({ "address": "t2", "labels": { HERDR_PORT_LABEL: "port-b" } });
        let agent = json!({ "address": "t3", "labels": { "app": "claude" } });
        assert!(is_port_tunnel(&ours));
        assert!(is_port_tunnel(&theirs));
        assert!(!is_port_tunnel(&agent));
        let live = live_tunnels(&[ours, theirs, agent]);
        assert_eq!(live.len(), 1);
        assert_eq!(live.get("port-a").map(String::as_str), Some("t1"));
    }

    #[test]
    fn orphan_cleanup_waits_for_grace_period() {
        let mut mgr = PortManager::new();
        let live = HashMap::from([("port-orphan".to_owned(), "t9".to_owned())]);
        let (o1, _) = mgr.check_tick(&[], &live, 1_000);
        assert!(o1.is_empty());
        let (o2, _) = mgr.check_tick(&[], &live, 1_000 + ORPHAN_MS);
        assert_eq!(o2, vec!["port-orphan".to_owned()]);
    }

    #[test]
    fn stopped_auto_rule_stays_held_until_restart_or_new_address() {
        let rule = sample_rule();
        let machines = sample_machines();
        let mut mgr = PortManager::new();
        let live = HashMap::from([(rule.id.clone(), "t1".to_owned())]);
        mgr.mark_stopped(&rule.id, &live, 100);
        let empty = HashMap::new();
        assert!(mgr.pick_auto_start(&[rule.clone()], &machines, &empty, 100_000).is_none());
        assert_eq!(
            mgr.runtime_map(&[rule.clone()], &empty)[&rule.id].phase,
            PortPhase::Stopped
        );
        // External tunnel with new address releases hold.
        let external = HashMap::from([(rule.id.clone(), "t77".to_owned())]);
        mgr.check_tick(&[rule.clone()], &external, 101_000);
        assert!(!mgr.is_held(&rule.id));
        assert_eq!(
            mgr.runtime_map(&[rule], &external)[&"port-remote-aaaa".to_owned()].phase,
            PortPhase::Starting
        );
    }

    #[test]
    fn died_tunnel_auto_restarts_and_clashes_are_rejected() {
        let rule = sample_rule();
        let machines = sample_machines();
        let mut mgr = PortManager::new();
        let empty = HashMap::new();
        let picked = mgr.pick_auto_start(&[rule.clone()], &machines, &empty, 10_000);
        assert!(matches!(picked, Some((_, StartPlan::Launch { .. }))));
        mgr.on_started(&rule.id, "t1".to_owned(), 10_000);
        let live1 = HashMap::from([(rule.id.clone(), "t1".to_owned())]);
        mgr.check_tick(&[rule.clone()], &live1, 14_000);
        mgr.apply_screen_result(&rule.id, "t1", false, Some(""), 14_000);
        assert_eq!(mgr.runtime_map(&[rule.clone()], &live1)[&rule.id].phase, PortPhase::Up);
        // Clash check on Windows dual-bind.
        let clash_rule = PortRule {
            id: "port-other-bbbb".to_owned(),
            ..rule.clone()
        };
        let clash = mgr.plan_start(&clash_rule, &[rule.clone(), clash_rule.clone()], &machines, &live1, 15_000);
        assert!(matches!(clash, StartPlan::Failed(_)));
        // Tunnel dies by itself -> auto restarts after backoff.
        mgr.check_tick(&[rule.clone()], &empty, 20_000);
        let picked2 = mgr.pick_auto_start(&[rule], &machines, &empty, 25_000);
        assert!(matches!(picked2, Some((_, StartPlan::Launch { .. }))));
    }

    #[test]
    fn remove_clears_runtime_and_held_state() {
        let rule = sample_rule();
        let mut mgr = PortManager::new();
        let live = HashMap::from([(rule.id.clone(), "t9".to_owned())]);
        mgr.mark_stopped(&rule.id, &live, 1_000);
        mgr.mark_removed(&rule.id);
        assert!(!mgr.is_held(&rule.id));
        assert!(mgr.info.is_empty());
    }

    #[test]
    fn persisted_ports_roundtrip() {
        let p = crate::state::persist::PersistedPorts {
            version: 1,
            rules: vec![sample_rule()],
            folded_machines: vec!["secondary-host".to_owned()],
        };
        let val = serde_json::to_value(&p).expect("serialize");
        let back: crate::state::persist::PersistedPorts =
            serde_json::from_value(val).expect("deserialize");
        assert_eq!(back.rules, p.rules);
        assert_eq!(back.folded_machines, p.folded_machines);
    }
}
