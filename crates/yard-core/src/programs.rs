//! Built-in program table and installed Agent CLI probe helpers.
//!
//! Sourced from Apache-2.0 `refs/herdr-app` (`programs.rs` / `remote_shell.rs`).

use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// Built-in program definitions shared with the desktop UI.
pub const PROGRAMS_JSON: &str = include_str!("programs.json");

/// Agents people pick most, first in menus; the rest follow by key.
pub const AGENTS_FIRST: &[&str] = &[
    "claude",
    "codex",
    "pi",
    "opencode",
    "antigravity",
    "cursor",
    "copilot",
    "amp",
    "gemini",
    "grok",
];

/// An agent entry that can be launched from the program table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartableAgent {
    pub key: String,
    pub name: String,
    pub icon: String,
    pub tint: bool,
    pub tile: String,
    pub color: String,
    pub run: Vec<String>,
    pub aliases: Vec<String>,
}

/// A startable agent annotated with whether its CLI is installed on a host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedAgent {
    pub key: String,
    pub name: String,
    pub icon: String,
    pub tint: bool,
    pub tile: String,
    pub color: String,
    pub run: Vec<String>,
    pub installed: bool,
}

#[derive(Deserialize)]
struct RawTable {
    #[serde(default)]
    programs: BTreeMap<String, RawEntry>,
}

#[derive(Deserialize)]
struct RawEntry {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    tint: Option<bool>,
    #[serde(default)]
    tile: Option<String>,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    run: Vec<String>,
    #[serde(default, rename = "match")]
    aliases: Vec<String>,
}

fn order_rank(key: &str) -> usize {
    AGENTS_FIRST
        .iter()
        .position(|first| *first == key)
        .unwrap_or(AGENTS_FIRST.len())
}

/// Every agent the table can start (entries with non-empty `run`), ordered by
/// [`AGENTS_FIRST`] then alphabetically by key.
pub fn startable_agents() -> Vec<StartableAgent> {
    static AGENTS: OnceLock<Vec<StartableAgent>> = OnceLock::new();
    AGENTS
        .get_or_init(|| {
            let table: RawTable =
                serde_json::from_str(PROGRAMS_JSON).expect("valid programs.json");
            let mut agents: Vec<StartableAgent> = table
                .programs
                .into_iter()
                .filter(|(_, entry)| !entry.run.is_empty())
                .map(|(key, entry)| StartableAgent {
                    name: entry.name.unwrap_or_else(|| key.clone()),
                    icon: entry.icon.unwrap_or_default(),
                    tint: entry.tint.unwrap_or(true),
                    tile: entry.tile.unwrap_or_default(),
                    color: entry.color.unwrap_or_default(),
                    run: entry.run,
                    aliases: entry.aliases,
                    key,
                })
                .collect();
            agents.sort_by(|a, b| {
                (order_rank(&a.key), a.key.as_str())
                    .cmp(&(order_rank(&b.key), b.key.as_str()))
            });
            agents
        })
        .clone()
}

/// Deduplicated `run[0]` command names from [`startable_agents`], preserving order.
pub fn startable_commands() -> Vec<String> {
    let mut commands = Vec::new();
    for agent in startable_agents() {
        let Some(command) = agent.run.first() else {
            continue;
        };
        if !command.is_empty() && !commands.contains(command) {
            commands.push(command.clone());
        }
    }
    commands
}

fn escape_posix_single_quoted(value: &str) -> String {
    value.replace('\'', "'\\''")
}

fn quote_posix_word(value: &str) -> String {
    format!("'{}'", escape_posix_single_quoted(value))
}

const POSIX_CHECK_SCRIPT: &str = r#"for c; do unalias -- "$c" 2>/dev/null; command -v "$c" >/dev/null 2>&1 && printf 'herdr-has:%s\n' "$c"; done; printf '\nherdr-check-complete\n'"#;
const FISH_CHECK_SCRIPT: &str = r#"for c in $argv[2..]; command -v $c >/dev/null 2>&1; and printf 'herdr-has:%s\n' $c; end; printf '\nherdr-check-complete\n'"#;
const POSIX_LAUNCH_SCRIPT: &str = r#""$@"; exec "$0" -li"#;
const FISH_LAUNCH_SCRIPT: &str = r#"command $argv[2..]; exec $argv[1] -li"#;
const POSIX_LAUNCH_FALLBACK: &str = r#""$@"; exec "${SHELL:-sh}" -i"#;

/// Select the remote `$SHELL` and load login/interactive profiles before
/// running a fixed script. Only our fixed scripts become shell source; the
/// command arguments stay literal in separate argv entries.
fn in_shell(posix: &str, fish: &str, fallback: &str, args: Vec<String>) -> Vec<String> {
    let script = format!(
        r#"shell=${{SHELL:-/bin/sh}}
case "${{shell##*/}}" in
  fish) exec "$shell" -lic '{}' "$shell" "$@" ;;
  sh|bash|zsh|dash|ksh) exec "$shell" -lic '{}' "$shell" "$@" ;;
  *) exec sh -c '{}' sh "$@" ;;
esac"#,
        escape_posix_single_quoted(fish),
        escape_posix_single_quoted(posix),
        escape_posix_single_quoted(fallback),
    );
    // Keep commands at argv[4..]: the Windows fallback reads them there when
    // sh is unavailable. Passing them separately also preserves literal arguments.
    let mut argv = vec!["sh".into(), "-c".into(), script, "sh".into()];
    argv.extend(args);
    argv
}

/// Single POSIX `sh -c '...'` command string that checks installed commands
/// via the remote login/interactive shell (falling back to `sh -c`).
pub fn remote_check_posix_command(commands: &[String]) -> String {
    let argv = remote_check_posix_argv(commands);
    let mut command = format!("sh -c {} sh", quote_posix_word(&argv[2]));
    for command_arg in &argv[4..] {
        command.push(' ');
        command.push_str(&quote_posix_word(command_arg));
    }
    command
}

/// Argv form of the POSIX check matching `herdr-app`'s
/// `remote_shell::check`: `["sh", "-c", script, "sh", cmd1, ...]`.
pub fn remote_check_posix_argv(commands: &[String]) -> Vec<String> {
    in_shell(
        POSIX_CHECK_SCRIPT,
        FISH_CHECK_SCRIPT,
        POSIX_CHECK_SCRIPT,
        commands.to_vec(),
    )
}

const POSIX_CAPTURE_SCRIPT: &str = r#""$@""#;
const FISH_CAPTURE_SCRIPT: &str = r#"command $argv[2..]"#;

/// Single POSIX `sh -c '...'` command that runs a fixed CLI command in the
/// remote user's login/interactive shell (so user-installed agents are on
/// `PATH`) and captures its stdout without opening a terminal.
pub fn remote_capture_posix_command(argv: &[String]) -> String {
    let argv = in_shell(
        POSIX_CAPTURE_SCRIPT,
        FISH_CAPTURE_SCRIPT,
        POSIX_CAPTURE_SCRIPT,
        argv.to_vec(),
    );
    let mut command = format!("sh -c {} sh", quote_posix_word(&argv[2]));
    for command_arg in &argv[4..] {
        command.push(' ');
        command.push_str(&quote_posix_word(command_arg));
    }
    command
}

/// PowerShell's single quotes, including curly variants.
const PS_QUOTES: [char; 5] = ['\'', '\u{2018}', '\u{2019}', '\u{201A}', '\u{201B}'];

fn powershell_quote(word: &str) -> String {
    let mut out = String::from("'");
    for ch in word.chars() {
        if PS_QUOTES.contains(&ch) {
            out.push(ch);
        }
        out.push(ch);
    }
    out.push('\'');
    out
}

/// Windows PowerShell inherits the launching process's `PATH`. When the app was
/// started from a long-running `explorer.exe`, that copy can be stale (CLIs
/// installed or added to `PATH` afterwards are missing), so rebuild `PATH`
/// from the registry (`Machine`, then `User`) before probing while keeping any
/// inherited entries as a fallback.
const PS_REFRESH_PATH: &str = "$__rp=(('Machine','User')|ForEach-Object{[Environment]::GetEnvironmentVariable('Path',$_)}|Where-Object{$_})-join';';if($__rp){$env:Path=$__rp+';'+$env:Path};";

/// `powershell.exe` arguments that report installed commands as
/// `herdr-has:<cmd>` lines followed by `herdr-check-complete`.
pub fn remote_check_ps_args(commands: &[String]) -> Vec<String> {
    let list = commands
        .iter()
        .map(|command| powershell_quote(command))
        .collect::<Vec<_>>()
        .join(",");
    let script = format!(
        "{PS_REFRESH_PATH}[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); foreach($c in @({list})){{ if(Get-Command $c -ErrorAction SilentlyContinue){{ \"herdr-has:$c\" }} }}; \"herdr-check-complete\""
    );
    // Never load the user's `$PROFILE` and never wait for interactive input:
    // a chatty profile can pollute the probe output and slow/hang every probe.
    vec![
        "-NoLogo".into(),
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-Command".into(),
        script,
    ]
}

/// Wrap a command for a remote Windows terminal so exiting the program drops
/// into an interactive PowerShell instead of closing the terminal (the
/// PowerShell equivalent of [`remote_launch_posix_argv`]).
pub fn remote_launch_windows_argv(command: &[String]) -> Vec<String> {
    if command.is_empty() {
        return Vec::new();
    }
    let quoted = command
        .iter()
        .map(|arg| powershell_quote(arg))
        .collect::<Vec<_>>()
        .join(" ");
    vec![
        "powershell.exe".into(),
        "-NoLogo".into(),
        "-NoProfile".into(),
        "-NoExit".into(),
        "-Command".into(),
        format!("& {quoted}"),
    ]
}

/// Wrap a command so exiting the program drops into an interactive login shell
/// (POSIX `"$@"; exec "$0" -li`, fish `command $argv[2..]; exec $argv[1] -li`).
pub fn remote_launch_posix_argv(command: &[String]) -> Vec<String> {
    in_shell(
        POSIX_LAUNCH_SCRIPT,
        FISH_LAUNCH_SCRIPT,
        POSIX_LAUNCH_FALLBACK,
        command.to_vec(),
    )
}

/// Parse `herdr-has:<cmd>` tokens from a completed probe output.
///
/// Fails with a clear error when the `herdr-check-complete` marker line is
/// missing. Tokens are extracted even when an interactive rc file printed a
/// greeting without a trailing newline; output order follows `commands`.
pub fn parse_installed_output(commands: &[String], stdout: &str) -> Result<Vec<String>, String> {
    if !stdout.lines().any(|line| line == "herdr-check-complete") {
        return Err(
            "could not check installed agents: missing `herdr-check-complete` marker".to_owned(),
        );
    }
    let found: HashSet<&str> = stdout
        .split("herdr-has:")
        .skip(1)
        .filter_map(|chunk| chunk.split_whitespace().next())
        .collect();
    Ok(commands
        .iter()
        .filter(|command| found.contains(command.as_str()))
        .cloned()
        .collect())
}

/// Map [`startable_agents`] to [`DetectedAgent`] values, installed first,
/// followed by [`AGENTS_FIRST`] order and key.
pub fn merge_detected(installed_cmds: &[String]) -> Vec<DetectedAgent> {
    let mut agents: Vec<DetectedAgent> = startable_agents()
        .into_iter()
        .map(|agent| {
            let installed = agent
                .run
                .first()
                .is_some_and(|command| installed_cmds.iter().any(|installed| installed == command));
            DetectedAgent {
                key: agent.key,
                name: agent.name,
                icon: agent.icon,
                tint: agent.tint,
                tile: agent.tile,
                color: agent.color,
                run: agent.run,
                installed,
            }
        })
        .collect();
    agents.sort_by(|a, b| {
        (!a.installed, order_rank(&a.key), a.key.as_str()).cmp(&(
            !b.installed,
            order_rank(&b.key),
            b.key.as_str(),
        ))
    });
    agents
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startable_agents_include_expected_entries_in_order() {
        let agents = startable_agents();
        let keys: Vec<&str> = agents.iter().map(|agent| agent.key.as_str()).collect();
        assert_eq!(
            &keys[..5],
            &["claude", "codex", "pi", "opencode", "antigravity"]
        );
        assert!(agents.iter().all(|agent| !agent.run.is_empty()));
        let antigravity = agents
            .iter()
            .find(|agent| agent.key == "antigravity")
            .expect("antigravity entry");
        assert_eq!(antigravity.run, vec!["agy"]);
        let commands = startable_commands();
        assert!(commands.contains(&"agy".to_owned()));
        assert_eq!(
            commands.iter().collect::<HashSet<_>>().len(),
            commands.len()
        );
    }

    #[test]
    fn parse_installed_output_handles_greeting_noise_and_rejects_missing_marker() {
        let commands: Vec<String> = ["claude", "codex", "pi", "opencode", "agy"]
            .map(String::from)
            .to_vec();
        let noisy = "rc greeting without newlineherdr-has:claude\n\nherdr-has:agy\ngarbage herdr-has:pi extra\n\nherdr-check-complete\n";
        let found = parse_installed_output(&commands, noisy).expect("parse noisy output");
        assert_eq!(found, vec!["claude", "pi", "agy"]);

        let err = parse_installed_output(&commands, "herdr-has:claude\n").unwrap_err();
        assert!(err.contains("herdr-check-complete"));
        assert!(parse_installed_output(&commands, "herdr-check-complete\r\n").is_ok());
    }

    #[test]
    fn remote_check_posix_command_quotes_metacharacters() {
        let commands = vec!["claude".to_owned(), "evil'; rm -rf / #".to_owned()];
        let command = remote_check_posix_command(&commands);
        assert!(command.starts_with("sh -c '"));
        assert!(command.contains("unalias --"));
        assert!(command.contains("command -v"));
        assert!(command.contains("herdr-check-complete"));
        assert!(command.ends_with(" 'evil'\\''; rm -rf / #'"));
        assert_eq!(
            command.matches("'evil'\\''; rm -rf / #'").count(),
            1,
            "dangerous command must appear only as one literal quoted argument: {command}"
        );
    }

    #[test]
    fn remote_capture_posix_command_quotes_argv_and_uses_login_shell() {
        let argv = vec!["pi".to_owned(), "--list-models".to_owned()];
        let command = remote_capture_posix_command(&argv);
        assert!(command.starts_with("sh -c '"));
        assert!(command.contains("-lic"));
        assert!(command.contains(r#""$@""#));
        assert!(command.ends_with(" 'pi' '--list-models'"));
    }

    #[test]
    fn remote_check_posix_argv_and_ps_args_have_expected_shape() {
        let commands = vec!["claude".to_owned(), "a b".to_owned()];
        let argv = remote_check_posix_argv(&commands);
        assert_eq!(&argv[..2], ["sh", "-c"]);
        assert_eq!(argv[3], "sh");
        assert_eq!(&argv[4..], commands.as_slice());
        assert!(argv[2].contains("fish"));
        assert!(argv[2].contains("-lic"));
        assert!(argv[2].contains("sh|bash|zsh|dash|ksh"));
        assert!(argv[2].contains("herdr-check-complete"));

        let ps = remote_check_ps_args(&["claude".into(), "O’Brien".into()]);
        assert_eq!(&ps[..4], ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"]);
        assert!(ps[4].contains("Get-Command"));
        assert!(ps[4].contains("@('claude','O’’Brien')"));
        assert!(ps[4].contains("herdr-check-complete"));
        // A stale inherited PATH (e.g. from a long-running explorer.exe) must
        // not hide newly installed CLIs: refresh it from the registry first.
        assert!(ps[4].starts_with(PS_REFRESH_PATH));
        assert!(ps[4].contains("GetEnvironmentVariable('Path',$_)"));
    }

    #[test]
    fn remote_launch_windows_argv_uses_powershell_no_exit() {
        let argv = remote_launch_windows_argv(&["claude".into(), "fix it".into()]);
        assert_eq!(&argv[..5], ["powershell.exe", "-NoLogo", "-NoProfile", "-NoExit", "-Command"]);
        assert_eq!(argv[5], "& 'claude' 'fix it'");
    }

    #[test]
    fn remote_launch_posix_argv_wraps_agent_and_returns_to_login_shell() {
        let command = vec!["claude".to_owned(), "fix it".to_owned()];
        let argv = remote_launch_posix_argv(&command);
        assert_eq!(&argv[..2], ["sh", "-c"]);
        assert_eq!(argv[3], "sh");
        assert_eq!(&argv[4..], command.as_slice());
        assert!(argv[2].contains(r#""$@"; exec "$0" -li"#));
        assert!(argv[2].contains("command $argv[2..]; exec $argv[1] -li"));
    }

    #[test]
    fn merge_detected_puts_installed_first() {
        let merged = merge_detected(&["agy".into(), "claude".into()]);
        let first_uninstalled = merged
            .iter()
            .position(|agent| !agent.installed)
            .unwrap_or(merged.len());
        assert!(merged[..first_uninstalled].iter().all(|agent| agent.installed));
        assert!(merged[first_uninstalled..]
            .iter()
            .all(|agent| !agent.installed));
        assert_eq!(merged[0].key, "claude");
        assert_eq!(merged[1].key, "antigravity");
        let codex = merged.iter().find(|agent| agent.key == "codex").unwrap();
        assert!(!codex.installed);
    }
}
