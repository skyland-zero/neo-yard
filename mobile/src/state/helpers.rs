//! Pure helper functions and small trackers shared across `state` submodules.

use super::*;

pub(super) fn model_catalog_key(host_id: &str, kind: AgentCliKind) -> String {
    format!("{host_id}\u{1f}{kind:?}")
}

/// Deterministic per-host seed so retries from different hosts do not lockstep.
pub(super) fn host_seed(host_id: &str) -> u64 {
    host_id.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Fallback display name derived from a host address (`vps.example.com` -> `vps`).
pub(super) fn default_host_name(host: &str) -> String {
    let host = host.trim();
    if host.is_empty() {
        return String::new();
    }
    if host.parse::<std::net::IpAddr>().is_ok() {
        host.to_owned()
    } else {
        host.split('.').next().unwrap_or(host).trim().to_owned()
    }
}


/// Parse `expected <fp>, got <fp>` from a TOFU host-key mismatch error string.
pub fn parse_tofu_mismatch(err: &str) -> Option<(String, String)> {
    let lower = err.to_ascii_lowercase();
    if !(lower.contains("mismatch") || (lower.contains("expected") && lower.contains("got"))) {
        return None;
    }
    fn token_after(err: &str, label: &str) -> Option<String> {
        let lower = err.to_ascii_lowercase();
        let mut search_from = 0usize;
        while let Some(found) = lower[search_from..].find(label) {
            let index = search_from + found;
            let before_ok = index == 0
                || lower[..index]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !c.is_ascii_alphanumeric());
            let after_label = index + label.len();
            if before_ok {
                let rest = err[after_label..].trim_start_matches(|c: char| {
                    c == ':' || c == '=' || c == ' ' || c == '\t'
                });
                let rest = rest
                    .strip_prefix('"')
                    .or_else(|| rest.strip_prefix('\''))
                    .unwrap_or(rest);
                if !rest.is_empty() {
                    let end = rest
                        .find(|c: char| {
                            c == ','
                                || c == ';'
                                || c == ')'
                                || c == '，'
                                || c == '；'
                                || c.is_whitespace()
                        })
                        .unwrap_or(rest.len());
                    let token = rest[..end]
                        .trim_matches(|c: char| c == '"' || c == '\'' || c == '`')
                        .trim();
                    if !token.is_empty() {
                        return Some(token.to_owned());
                    }
                }
            }
            search_from = index + label.len();
            if search_from >= lower.len() {
                break;
            }
        }
        None
    }
    let expected = token_after(err, "expected");
    let actual = token_after(err, "got").or_else(|| token_after(err, "actual"));
    match (&expected, &actual) {
        (Some(expected), Some(actual)) => Some((expected.clone(), actual.clone())),
        _ if lower.contains("mismatch") => Some((
            expected.unwrap_or_else(|| "未知".to_owned()),
            actual.unwrap_or_else(|| "未知".to_owned()),
        )),
        _ => None,
    }
}

/// Map a UI key + Ctrl/Alt latches to `keys.json` syntax used by `hc terminal.keys`.
pub fn hc_key_name(key: &str, ctrl_latched: bool, alt_latched: bool) -> String {
    let mut ctrl = ctrl_latched;
    let mut alt = alt_latched;
    let mut base = key.trim().to_owned();
    loop {
        let lower = base.to_ascii_lowercase();
        if lower.starts_with("ctrl+") {
            ctrl = true;
            base = base[5..].to_owned();
        } else if lower.starts_with("alt+") {
            alt = true;
            base = base[4..].to_owned();
        } else {
            break;
        }
    }
    let base_norm = match base.as_str() {
        "^C" | "^c" => {
            ctrl = true;
            "c".to_owned()
        }
        "Esc" | "esc" | "escape" | "Escape" => "escape".to_owned(),
        "Tab" | "tab" => "tab".to_owned(),
        "Enter" | "enter" | "Return" => "enter".to_owned(),
        "Backspace" | "backspace" => "backspace".to_owned(),
        "↑" | "Up" | "up" | "ArrowUp" => "up".to_owned(),
        "↓" | "Down" | "down" | "ArrowDown" => "down".to_owned(),
        "←" | "Left" | "left" | "ArrowLeft" => "left".to_owned(),
        "→" | "Right" | "right" | "ArrowRight" => "right".to_owned(),
        other => other.to_ascii_lowercase(),
    };
    let mut out = String::new();
    if ctrl {
        out.push_str("ctrl+");
    }
    if alt {
        out.push_str("alt+");
    }
    out.push_str(&base_norm);
    out
}

pub(super) fn is_permanent_connect_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("host key mismatch")
        || lower.contains("publickey authentication rejected")
        || lower.contains("authentication rejected")
        || lower.contains("permission denied (publickey")
}

/// Tracks DEC private mode 2004 (bracketed paste) from terminal output.
#[derive(Debug, Default)]
pub struct BracketedPasteTracker {
    tail: Vec<u8>,
    pub enabled: bool,
}

impl BracketedPasteTracker {
    const ON: &'static [u8] = b"\x1b[?2004h";
    const OFF: &'static [u8] = b"\x1b[?2004l";

    pub fn reset(&mut self) {
        self.tail.clear();
        self.enabled = false;
    }

    /// Feed a chunk of program output; sequences split across chunks work
    /// because the last bytes of the previous chunk are kept.
    pub fn feed(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut combined = std::mem::take(&mut self.tail);
        combined.extend_from_slice(bytes);
        let mut latest: Option<(usize, bool)> = None;
        let on = Self::ON;
        let off = Self::OFF;
        for index in 0..combined.len() {
            if combined[index..].starts_with(on) {
                latest = Some((index, true));
            } else if combined[index..].starts_with(off) {
                latest = Some((index, false));
            }
        }
        if let Some((_, enabled)) = latest {
            self.enabled = enabled;
        }
        let keep = on.len().saturating_sub(1);
        let cut = combined.len().saturating_sub(keep);
        self.tail = combined[cut..].to_vec();
    }
}

/// Update the shadow terminal input line from user-typed bytes so inline
/// slash-command suggestions can track `/prefix` without touching the VT
/// emulator. Escape sequences invalidate the line (cursor movement, arrows,
/// bracketed paste), as do Enter and control keys.
pub(super) fn advance_terminal_line_draft(draft: &mut String, input: &str) {
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\x1b' => {
                match chars.next() {
                    Some('[') => {
                        for c in chars.by_ref() {
                            if ('@'..='~').contains(&c) {
                                break;
                            }
                        }
                    }
                    Some('O') => {
                        chars.next();
                    }
                    _ => {}
                }
                draft.clear();
            }
            '\r' | '\n' | '\x03' | '\x15' => draft.clear(),
            '\x7f' | '\x08' => {
                draft.pop();
            }
            c if c.is_control() => {}
            c => {
                if draft.chars().count() < 256 {
                    draft.push(c);
                }
            }
        }
    }
}

/// Apply pending Ctrl/Alt latches to raw terminal input bytes.
///
/// ASCII control characters map the way a terminal expects (`Ctrl+C` → 0x03,
/// `Ctrl+?` → 0x7f); Alt prefixes the sequence with ESC. Non-ASCII input is
/// forwarded unchanged (still with Alt's ESC prefix when latched).
pub fn apply_terminal_latches(data: &[u8], ctrl: bool, alt: bool) -> Vec<u8> {
    if !ctrl && !alt {
        return data.to_vec();
    }
    let mut out = Vec::with_capacity(data.len() + 1);
    let mut rest = data;
    let mut ctrl_byte = None;
    if ctrl
        && let Some((&first, tail)) = rest.split_first()
    {
        let control = if first.is_ascii_lowercase() || (b'@'..=b'_').contains(&first) {
            Some(first.to_ascii_uppercase() & 0x1f)
        } else if first == b'?' {
            Some(0x7f)
        } else {
            None
        };
        if let Some(byte) = control {
            ctrl_byte = Some(byte);
            rest = tail;
        }
    }
    if alt {
        out.push(0x1b);
    }
    if let Some(byte) = ctrl_byte {
        out.push(byte);
    }
    out.extend_from_slice(rest);
    out
}

pub(super) fn terminal_session_key(host_id: &str, address: &str) -> String {
    format!("{host_id}\0{address}")
}

/// Return `(host_id, terminal_address)` only for real live sessions.
pub fn live_target(session: &AgentSession) -> Option<(String, String)> {
    if !session.is_live {
        return None;
    }
    let host_id = session
        .machine_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    let address = session
        .terminal_address
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    Some((host_id.to_owned(), address.to_owned()))
}

pub(super) fn clean_tool_version(raw: Option<&str>, prefixes: &[&str]) -> String {
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return String::new();
    };
    let mut line = raw.lines().next().unwrap_or(raw).trim();
    for prefix in prefixes {
        if let Some(rest) = line.strip_prefix(prefix) {
            line = rest.trim();
            break;
        }
    }
    if let Some(rest) = line.strip_prefix('v').or_else(|| line.strip_prefix('V'))
        && rest.chars().next().is_some_and(|c| c.is_ascii_digit())
    {
        line = rest;
    }
    line.to_owned()
}


/// Normalize an `app`/program hint the same way `yard-backend` does so the
/// mobile picker and the remote matcher agree on agent families.
pub(crate) fn normalize_agent_hint(hint: Option<&str>) -> String {
    let lower = hint.unwrap_or("").trim().to_ascii_lowercase();
    if lower.contains("codex") {
        "codex".to_owned()
    } else if lower.contains("claude") {
        "claude".to_owned()
    } else if lower.contains("opencode") {
        "opencode".to_owned()
    } else if lower.contains("antigravity") || lower == "agy" || lower.contains("agy ") {
        "antigravity".to_owned()
    } else if lower == "pi"
        || lower == "pi.exe"
        || lower.starts_with("pi ")
        || lower.contains("pi-coding")
    {
        "pi".to_owned()
    } else {
        lower
    }
}


/// Hides the software keyboard when it is up and an engine exists to ask.
pub(super) fn dismiss_ime_if_visible() {
    if nsh_core::element::try_os().is_some() && keyboard_height().0 > 0.0 {
        dismiss_keyboard();
    }
}


/// Whether a raw SSH target contains an explicit `:port` (so a bare host/user
/// does not overwrite a port the user typed by hand).
pub fn target_has_explicit_port(raw: &str) -> bool {
    let s = raw.trim();
    let after_at = s.rsplit_once('@').map(|(_, rest)| rest).unwrap_or(s);
    if after_at.starts_with('[') {
        after_at
            .find(']')
            .is_some_and(|i| after_at[i + 1..].starts_with(':'))
    } else {
        after_at.matches(':').count() == 1
    }
}

/// Handle typing / pasting `user@host:port` in the Add Host address field.
pub fn apply_ssh_target_input(
    address: &Signal<String>,
    port: &Signal<String>,
    username: &Signal<String>,
    value: &str,
) {
    let trimmed = value.trim();
    let looks_like_target = value.contains('@')
        || trimmed
            .rsplit_once(':')
            .is_some_and(|(_, p)| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
    if !looks_like_target {
        address.set(value.to_owned());
        return;
    }
    match parse_ssh_target(value) {
        Ok(parsed) => {
            address.set(parsed.host);
            if let Some(user) = parsed.user {
                username.set(user);
            }
            if target_has_explicit_port(value) {
                port.set(parsed.port.to_string());
            }
        }
        Err(_) => address.set(value.to_owned()),
    }
}

/// Turn `hc terminal.run` RPC errors into concise Chinese messages.
pub fn format_create_session_error(err: &str) -> String {
    let lower = err.to_ascii_lowercase();
    if lower.contains("spawn_failed") {
        format!("启动失败：远端未找到命令或无执行权限（{err}）")
    } else if lower.contains("name_taken") {
        "会话名称已被占用，请换一个名称".to_owned()
    } else if lower.contains("not_found") {
        format!("目录或模板不存在（{err}）")
    } else if lower.contains("invalid_params") {
        format!("参数不合法（会话名限 1–32 位 a-z 0-9 - _ .）：{err}")
    } else {
        format!("新建会话失败：{err}")
    }
}

/// Format the public key shown in the Machines banner.
pub fn short_pubkey(key: &str) -> String {
    let prefix: String = key.chars().take(20).collect();
    let comment = key.split_whitespace().nth(2).unwrap_or("yard@android");
    format!("{prefix}… {comment}")
}
