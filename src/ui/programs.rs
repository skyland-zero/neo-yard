//! Built-in program recognition table sourced from `refs/herdr-app/defaults/programs.json` (Apache-2.0).

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramInfo {
    pub key: String,
    pub name: String,
    pub is_agent: bool,
    pub is_shell: bool,
}

#[derive(Deserialize)]
struct RawTable {
    #[serde(default)]
    shells: Vec<String>,
    #[serde(default)]
    interpreters: Vec<String>,
    #[serde(default)]
    programs: HashMap<String, RawEntry>,
}

#[derive(Deserialize)]
struct RawEntry {
    name: String,
    #[serde(default)]
    run: Option<Vec<String>>,
    #[serde(default, rename = "match")]
    aliases: Vec<String>,
}

struct ProgramTable {
    shells: HashSet<String>,
    interpreters: HashSet<String>,
    by_key: HashMap<String, ProgramInfo>,
    aliases: HashMap<String, String>,
}

fn normalize_bin(raw: &str) -> String {
    let base = raw.trim().rsplit(['/', '\\']).next().unwrap_or(raw.trim());
    let lower = base.to_ascii_lowercase();
    lower
        .strip_suffix(".exe")
        .or_else(|| lower.strip_suffix(".cmd"))
        .or_else(|| lower.strip_suffix(".bat"))
        .unwrap_or(&lower)
        .to_owned()
}

fn table() -> &'static ProgramTable {
    static TABLE: OnceLock<ProgramTable> = OnceLock::new();
    TABLE.get_or_init(|| {
        let raw: RawTable =
            serde_json::from_str(include_str!("programs.json")).expect("valid programs.json");
        let shells: HashSet<String> = raw.shells.into_iter().map(|s| normalize_bin(&s)).collect();
        let interpreters: HashSet<String> = raw
            .interpreters
            .into_iter()
            .map(|s| normalize_bin(&s))
            .collect();
        let mut by_key = HashMap::with_capacity(raw.programs.len());
        let mut aliases = HashMap::new();
        for (key, entry) in raw.programs {
            let key_low = key.to_ascii_lowercase();
            let is_agent = key_low == "agent" || entry.run.is_some();
            let is_shell = key_low == "shell";
            let info = ProgramInfo {
                key: key.clone(),
                name: entry.name,
                is_agent,
                is_shell,
            };
            aliases.insert(key_low.clone(), key.clone());
            for alias in entry.aliases {
                aliases.insert(normalize_bin(&alias), key.clone());
            }
            by_key.insert(key, info);
        }
        ProgramTable {
            shells,
            interpreters,
            by_key,
            aliases,
        }
    })
}

fn lookup_exact(raw: &str) -> Option<ProgramInfo> {
    let tbl = table();
    let norm = normalize_bin(raw);
    if norm.is_empty() {
        return None;
    }
    if let Some(key) = tbl.aliases.get(&norm)
        && let Some(info) = tbl.by_key.get(key)
    {
        return Some(info.clone());
    }
    if tbl.shells.contains(&norm) {
        return Some(ProgramInfo {
            key: norm.clone(),
            name: norm,
            is_agent: false,
            is_shell: true,
        });
    }
    None
}

/// Resolve program metadata from OSC 7501 `status.app`, foreground command, or shell name.
pub fn resolve_program(
    status_app: Option<&str>,
    foreground: Option<&str>,
    argv: Option<&[String]>,
    fallback_shell: Option<&str>,
) -> ProgramInfo {
    let tbl = table();
    if let Some(app) = status_app.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(mut info) = lookup_exact(app) {
            info.is_agent = true;
            return info;
        }
        return ProgramInfo {
            key: normalize_bin(app),
            name: app.to_owned(),
            is_agent: true,
            is_shell: false,
        };
    }

    if let Some(fg) = foreground.map(str::trim).filter(|s| !s.is_empty())
        && let Some(info) = lookup_exact(fg)
    {
        return info;
    }

    if let Some(args) = argv {
        for arg in args {
            let norm = normalize_bin(arg);
            if norm.is_empty() || norm.starts_with('-') {
                continue;
            }
            if tbl.interpreters.contains(&norm) {
                continue;
            }
            if let Some(info) = lookup_exact(arg) {
                return info;
            }
            break;
        }
    }

    if let Some(shell) = fallback_shell.map(str::trim).filter(|s| !s.is_empty())
        && let Some(info) = lookup_exact(shell)
    {
        return info;
    }

    if let Some(fg) = foreground.map(str::trim).filter(|s| !s.is_empty()) {
        let norm = normalize_bin(fg);
        return ProgramInfo {
            key: norm.clone(),
            name: if norm.is_empty() { fg.to_owned() } else { norm },
            is_agent: false,
            is_shell: false,
        };
    }

    ProgramInfo {
        key: "shell".to_owned(),
        name: fallback_shell.unwrap_or("Shell").to_owned(),
        is_agent: false,
        is_shell: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_agents_aliases_and_shells() {
        let claude = resolve_program(Some("claude-code"), None, None, Some("pwsh"));
        assert_eq!(claude.key, "claude");
        assert_eq!(claude.name, "Claude Code");
        assert!(claude.is_agent);

        let agy = resolve_program(Some("agy"), None, None, None);
        assert_eq!(agy.key, "antigravity");
        assert_eq!(agy.name, "Antigravity");
        assert!(agy.is_agent);

        let custom = resolve_program(Some("my-agent"), None, None, None);
        assert_eq!(custom.name, "my-agent");
        assert!(custom.is_agent);

        let shell = resolve_program(None, Some("pwsh.exe"), None, Some("pwsh"));
        assert!(shell.is_shell);
        assert!(!shell.is_agent);

        let via_argv = resolve_program(
            None,
            None,
            Some(&["node".into(), "codex".into()]),
            Some("sh"),
        );
        assert_eq!(via_argv.key, "codex");
        assert!(via_argv.is_agent);
    }
}
