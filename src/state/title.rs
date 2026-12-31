//! Pure helpers for cleaning, filtering, and prioritizing terminal & agent session titles.
//!
//! Cleaning and filtering conventions adapted from `refs/herdr-app` (Apache-2.0):
//! `defaults/mods/agents/main.js` and `defaults/mods/tabs/main.js`.

/// Strip leading agent status glyphs, spinners, separators, and Codex `[ ! ] ` / `[ . ] ` markers.
/// Preserves legitimate leading brackets/quotes (e.g. `"[web] login"`) and word characters.
pub fn clean_agent_title(raw: &str) -> String {
    let mut s = raw.trim();
    loop {
        let before = s;
        if let Some(rest) = s
            .strip_prefix("[ ! ] ")
            .or_else(|| s.strip_prefix("[ . ] "))
            .or_else(|| s.strip_prefix("[!] "))
            .or_else(|| s.strip_prefix("[.] "))
        {
            s = rest.trim_start();
            continue;
        }
        // Strip common leading status emoji (with optional variation selector) followed by space.
        if let Some(rest) = s
            .strip_prefix('✋')
            .or_else(|| s.strip_prefix('⏳'))
            .or_else(|| s.strip_prefix('✦'))
            .or_else(|| s.strip_prefix('✳'))
            .or_else(|| s.strip_prefix('✶'))
            .or_else(|| s.strip_prefix('✻'))
            .or_else(|| s.strip_prefix('✽'))
            .or_else(|| s.strip_prefix('⏺'))
        {
            let rest = rest.trim_start_matches('\u{fe0f}');
            if rest.is_empty() || rest.starts_with(char::is_whitespace) || rest.starts_with(['-', '·', ':']) {
                s = rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '·' | ':'));
                continue;
            }
        }
        // Strip Braille spinner glyphs (U+2800..=U+28FF) and misc leading symbols/punctuation
        // except opening brackets/quotes and path prefixes (`~`, `/`) handled separately.
        if let Some(ch) = s.chars().next() {
            let is_braille = ('\u{2800}'..='\u{28ff}').contains(&ch);
            let is_opening_bracket_or_quote = matches!(
                ch,
                '(' | '[' | '{' | '"' | '\'' | '“' | '‘' | '「' | '『' | '【' | '《' | '（' | '［'
            );
            let is_emoji_picto = is_likely_non_status_emoji(ch);
            let is_leading_junk = is_braille
                || ch == '\u{fe0f}'
                || (!ch.is_alphanumeric()
                    && !is_opening_bracket_or_quote
                    && !is_emoji_picto
                    && !matches!(ch, '/' | '~' | '.'));
            let is_dot_sep = ch == '.' && s.chars().nth(1).is_some_and(char::is_whitespace);
            if is_leading_junk || is_dot_sep {
                s = s[ch.len_utf8()..].trim_start();
                continue;
            }
        }
        if s == before {
            break;
        }
    }
    s.trim().to_owned()
}

fn is_likely_non_status_emoji(ch: char) -> bool {
    matches!(
        ch as u32,
        0x1F300..=0x1FAFF
    )
}

fn looks_like_path(raw: &str) -> bool {
    let trimmed = raw
        .trim()
        .trim_start_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '~' | '/'));
    if trimmed.starts_with('~') || trimmed.starts_with('/') {
        return true;
    }
    let bytes = trimmed.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

/// Returns `true` when `cleaned` carries meaningful session information rather than
/// a bare path, `user@host`, terminal address, or exact program/shell name.
pub fn is_telling_title(
    cleaned: &str,
    raw: &str,
    address: Option<&str>,
    prog_name: Option<&str>,
    prog_key: Option<&str>,
) -> bool {
    if cleaned.is_empty() {
        return false;
    }
    if looks_like_path(raw) || looks_like_path(cleaned) {
        return false;
    }
    if cleaned.contains('@') {
        return false;
    }
    if let Some(addr) = address {
        let addr = addr.trim();
        let bare = addr.rsplit('/').next().unwrap_or(addr);
        if !addr.is_empty() && (cleaned == addr || cleaned == bare) {
            return false;
        }
    }
    if let Some(name) = prog_name
        && cleaned.eq_ignore_ascii_case(name.trim())
    {
        return false;
    }
    if let Some(key) = prog_key
        && cleaned.eq_ignore_ascii_case(key.trim())
    {
        return false;
    }
    // Plain shell prompts often echo only "pwsh", "powershell", "bash", "cmd.exe", etc.
    let lower = cleaned.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "pwsh"
            | "pwsh.exe"
            | "powershell"
            | "windows powershell"
            | "cmd"
            | "cmd.exe"
            | "bash"
            | "zsh"
            | "fish"
            | "sh"
            | "nu"
            | "terminal"
            | "shell"
    ) {
        return false;
    }
    true
}

/// Resolve the display title for a terminal/agent tab using priority:
/// 1. User-locked manual title (`named == true`)
/// 2. Cleaned OSC 7501 `status.title` (when telling)
/// 3. Cleaned VT/core `title` (OSC 0/2, when telling)
/// 4. Friendly program name from `programs.json` (when not generic `"Program"`)
/// 5. Fallback `tab_title`
pub fn resolve_terminal_title(
    named: bool,
    tab_title: &str,
    status_title: Option<&str>,
    live_title: Option<&str>,
    address: Option<&str>,
    prog_name: Option<&str>,
    prog_key: Option<&str>,
) -> String {
    if named && !tab_title.trim().is_empty() {
        return tab_title.to_owned();
    }
    for candidate in [status_title, live_title].into_iter().flatten() {
        let cleaned = clean_agent_title(candidate);
        if is_telling_title(&cleaned, candidate, address, prog_name, prog_key) {
            return cleaned;
        }
    }
    if let Some(name) = prog_name
        && !name.trim().is_empty()
        && !name.eq_ignore_ascii_case("Program")
    {
        return name.to_owned();
    }
    tab_title.to_owned()
}

/// Resolve the concise title for an Agent sidebar/popover row.
pub fn resolve_agent_title(
    tab_named: bool,
    tab_title: Option<&str>,
    status_title: Option<&str>,
    hc_title: Option<&str>,
    address: &str,
    prog_name: &str,
    prog_key: &str,
) -> String {
    if tab_named
        && let Some(t) = tab_title
        && !t.trim().is_empty()
    {
        return t.to_owned();
    }
    for candidate in [status_title, hc_title].into_iter().flatten() {
        let cleaned = clean_agent_title(candidate);
        if is_telling_title(&cleaned, candidate, Some(address), Some(prog_name), Some(prog_key)) {
            return cleaned;
        }
    }
    if !prog_name.is_empty() && !prog_name.eq_ignore_ascii_case("Program") {
        prog_name.to_owned()
    } else {
        address.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_spinners_and_codex_prefixes_without_breaking_brackets_or_emoji() {
        assert_eq!(clean_agent_title("⠋ - Fixing login"), "Fixing login");
        assert_eq!(clean_agent_title("✦  Refactor tabs"), "Refactor tabs");
        assert_eq!(clean_agent_title("[ ! ] Approve command"), "Approve command");
        assert_eq!(clean_agent_title("[ . ] Thinking"), "Thinking");
        assert_eq!(clean_agent_title("✋ Needs permission"), "Needs permission");
        assert_eq!(clean_agent_title("⏳ Running tests"), "Running tests");
        assert_eq!(clean_agent_title("[web] login"), "[web] login");
        assert_eq!(clean_agent_title("🔴 deploy"), "🔴 deploy");
    }

    #[test]
    fn rejects_paths_user_host_addresses_and_bare_program_names() {
        assert!(!is_telling_title("~/code", "~/code", Some("t4t"), Some("Claude Code"), Some("claude")));
        assert!(!is_telling_title("Users/me", "/Users/me", Some("t4t"), None, None));
        assert!(!is_telling_title("D:\\Coding\\app", "D:\\Coding\\app", Some("t4t"), None, None));
        assert!(!is_telling_title("dev@remote-host", "dev@remote-host", Some("remote/t4"), None, None));
        assert!(!is_telling_title("t4t", "t4t", Some("t4t"), None, None));
        assert!(!is_telling_title("t4", "t4", Some("remote/t4"), None, None));
        assert!(!is_telling_title("claude", "claude", Some("t4t"), Some("Claude Code"), Some("claude")));
        assert!(!is_telling_title("Claude Code", "Claude Code", Some("t4t"), Some("Claude Code"), Some("claude")));
        assert!(!is_telling_title("pwsh", "pwsh", None, None, None));
        assert!(is_telling_title("Fix tab pinning", "⠋ Fix tab pinning", Some("t4t"), Some("Claude Code"), Some("claude")));
    }

    #[test]
    fn honors_manual_rename_then_status_title_then_vt_title_then_program() {
        assert_eq!(
            resolve_terminal_title(
                true,
                "My Session",
                Some("Ignored"),
                Some("Also ignored"),
                Some("t1"),
                Some("Claude Code"),
                Some("claude"),
            ),
            "My Session"
        );
        assert_eq!(
            resolve_terminal_title(
                false,
                "pwsh",
                Some("✦ Fix OAuth"),
                Some("D:\\repo"),
                Some("t1"),
                Some("Claude Code"),
                Some("claude"),
            ),
            "Fix OAuth"
        );
        assert_eq!(
            resolve_terminal_title(
                false,
                "pwsh",
                None,
                Some("⠋ Add unit tests"),
                Some("t1"),
                Some("Codex"),
                Some("codex"),
            ),
            "Add unit tests"
        );
        assert_eq!(
            resolve_terminal_title(
                false,
                "pwsh",
                None,
                Some("~/work"),
                Some("t1"),
                Some("Claude Code"),
                Some("claude"),
            ),
            "Claude Code"
        );
    }
}
