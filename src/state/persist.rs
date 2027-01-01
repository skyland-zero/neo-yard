//! Atomic `settings.json` and `session.json` persistence in `%APPDATA%\neo-yard`
//! (100% compatible with existing Neo Yard user settings and workspace sessions).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::state::i18n::Locale;
use crate::state::types::{
    AgentAnim, FileIconStyle, InterfaceStyle, MotionMode, PhaseMode, PortRule, ProjectAccent,
    SidebarView, SplitDir, ThemePref,
};
use crate::ui::themes::{DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME};

pub fn app_config_file_path(file_name: &str) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("neo-yard").join(file_name);
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            return PathBuf::from(profile)
                .join(".config")
                .join("neo-yard")
                .join(file_name);
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("neo-yard")
                .join(file_name);
        }
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join("neo-yard").join(file_name);
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join(".config")
            .join("neo-yard")
            .join(file_name);
    }
    PathBuf::from(file_name)
}

fn load_json_object(path: &Path) -> JsonValue {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return serde_json::json!({});
    };
    serde_json::from_str::<JsonValue>(&raw)
        .ok()
        .filter(JsonValue::is_object)
        .unwrap_or_else(|| serde_json::json!({}))
}

fn save_json_object(path: &Path, value: &JsonValue) -> Result<(), String> {
    if !value.is_object() {
        return Err("payload must be a JSON object".into());
    }
    let parent = path
        .parent()
        .ok_or_else(|| "config path has no parent directory".to_owned())?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("create dir `{}` failed: {e}", parent.display()))?;
    let data = serde_json::to_string_pretty(value)
        .map_err(|e| format!("serialize json failed: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, data.as_bytes())
        .map_err(|e| format!("write temp `{}` failed: {e}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(path);
        std::fs::rename(&tmp, path).map_err(|_| {
            let _ = std::fs::remove_file(&tmp);
            format!("commit `{}` failed: {e}", path.display())
        })?;
    }
    Ok(())
}

fn default_true() -> bool {
    true
}

fn default_dark_theme() -> String {
    DEFAULT_DARK_THEME.to_owned()
}

fn default_light_theme() -> String {
    DEFAULT_LIGHT_THEME.to_owned()
}

fn default_ui_font_size() -> f32 {
    crate::ui::tokens::DEFAULT_UI_FONT_SIZE
}

fn default_editor_font_size() -> f32 {
    crate::ui::tokens::DEFAULT_EDITOR_FONT_SIZE
}

fn default_editor_line_height() -> f32 {
    crate::ui::tokens::DEFAULT_EDITOR_LINE_HEIGHT
}

fn default_term_font_weight() -> u16 {
    crate::ui::tokens::DEFAULT_TERM_FONT_WEIGHT
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PersistedSettings {
    pub version: u32,
    pub locale: Locale,
    pub interface_style: InterfaceStyle,
    pub theme_pref: ThemePref,
    #[serde(default = "default_dark_theme")]
    pub dark_theme: String,
    #[serde(default = "default_light_theme")]
    pub light_theme: String,
    pub motion_mode: MotionMode,
    pub agent_anim: AgentAnim,
    pub phase_mode: PhaseMode,
    #[serde(default)]
    pub last_project_dir: String,
    /// User-assigned display names for SSH hosts, keyed by herdr-core machine name.
    #[serde(default)]
    pub host_names: HashMap<String, String>,
    pub agents_dock_right: bool,
    pub sidebar_open: bool,
    pub sidebar_view: SidebarView,
    pub sidebar_width: f32,
    pub right_dock_width: f32,
    pub outline_height: f32,
    #[serde(default)]
    pub ui_font_family: String,
    #[serde(default)]
    pub ui_fallback_font_family: String,
    #[serde(default = "default_ui_font_size")]
    pub ui_font_size: f32,
    #[serde(default)]
    pub editor_font_family: String,
    #[serde(default)]
    pub editor_fallback_font_family: String,
    #[serde(default = "default_editor_font_size")]
    pub editor_font_size: f32,
    #[serde(default = "default_editor_line_height")]
    pub editor_line_height: f32,
    pub term_font_family: String,
    #[serde(default)]
    pub term_fallback_font_family: String,
    pub term_font_size: f32,
    pub term_line_height: f32,
    #[serde(default = "default_term_font_weight")]
    pub term_font_weight: u16,
    pub term_win32_input: bool,
    pub term_smooth_scroll: bool,
    #[serde(default)]
    pub term_default_shell: crate::state::types::DefaultShell,
    #[serde(default = "default_true")]
    pub term_cursor_glide: bool,
    #[serde(default = "default_true")]
    pub term_cursor_blink: bool,
    #[serde(default = "default_true")]
    pub term_cursor_rounded: bool,
    pub term_show_debug_bar: bool,
    #[serde(default = "default_true")]
    pub editor_minimap: bool,
    #[serde(default)]
    pub file_icon_style: FileIconStyle,
}

impl Default for PersistedSettings {
    fn default() -> Self {
        Self {
            version: 1,
            locale: Locale::ZhCn,
            interface_style: InterfaceStyle::Glass,
            theme_pref: ThemePref::Dark,
            dark_theme: default_dark_theme(),
            light_theme: default_light_theme(),
            motion_mode: MotionMode::Fluid,
            agent_anim: AgentAnim::Arc,
            phase_mode: PhaseMode::Phase2,
            last_project_dir: String::new(),
            host_names: HashMap::new(),
            agents_dock_right: false,
            sidebar_open: true,
            sidebar_view: SidebarView::Files,
            sidebar_width: 232.0,
            right_dock_width: 248.0,
            outline_height: 152.0,
            ui_font_family: String::new(),
            ui_fallback_font_family: String::new(),
            ui_font_size: default_ui_font_size(),
            editor_font_family: String::new(),
            editor_fallback_font_family: String::new(),
            editor_font_size: default_editor_font_size(),
            editor_line_height: default_editor_line_height(),
            term_font_family: String::new(),
            term_fallback_font_family: String::new(),
            term_font_size: crate::ui::tokens::DEFAULT_TERM_FONT_SIZE,
            term_line_height: crate::ui::tokens::DEFAULT_TERM_LINE_HEIGHT,
            term_font_weight: default_term_font_weight(),
            term_win32_input: false,
            term_smooth_scroll: true,
            term_default_shell: crate::state::types::DefaultShell::Auto,
            term_cursor_glide: true,
            term_cursor_blink: true,
            term_cursor_rounded: true,
            term_show_debug_bar: false,
            editor_minimap: true,
            file_icon_style: FileIconStyle::Color,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionProject {
    pub id: String,
    pub name: String,
    pub code: String,
    pub accent: ProjectAccent,
    pub host_id: String,
    pub cwd: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionOpenFile {
    pub path: String,
    pub project_id: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub named: bool,
    #[serde(default)]
    pub custom_title: Option<String>,
}

/// A terminal / agent tab saved so the next launch can re-attach to the
/// still-running `herdr-core` session at `hc_address`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionTerminalTab {
    pub project_id: String,
    pub hc_address: String,
    pub title: String,
    pub pinned: bool,
    pub named: bool,
}

impl Default for SessionTerminalTab {
    fn default() -> Self {
        Self {
            project_id: String::new(),
            hc_address: String::new(),
            title: String::new(),
            pinned: false,
            named: false,
        }
    }
}

/// A restored tab (terminal/agent via `hc_address`, or editor via `path`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionTab {
    pub id: String,
    pub project_id: String,
    /// `"terminal"` or `"editor"`.
    pub kind: String,
    pub hc_address: Option<String>,
    pub path: Option<String>,
    /// Terminal title or editor custom title.
    pub title: String,
    pub pinned: bool,
    pub named: bool,
}

impl Default for SessionTab {
    fn default() -> Self {
        Self {
            id: String::new(),
            project_id: String::new(),
            kind: String::new(),
            hc_address: None,
            path: None,
            title: String::new(),
            pinned: false,
            named: false,
        }
    }
}

/// A pane group (split-pane layout): tab order and active tab of one pane.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionGroup {
    pub id: String,
    pub tab_ids: Vec<String>,
    pub active_tab_id: String,
}

impl Default for SessionGroup {
    fn default() -> Self {
        Self {
            id: String::new(),
            tab_ids: Vec::new(),
            active_tab_id: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PersistedSession {
    pub version: u32,
    pub projects: Vec<SessionProject>,
    pub active_project_id: Option<String>,
    pub expanded_dirs: Vec<String>,
    pub open_files: Vec<SessionOpenFile>,
    pub active_file_path: Option<String>,
    pub split_dir: SplitDir,
    pub split_ratio: f32,
    /// Terminal / agent tabs (in order) to re-attach on the next launch.
    #[serde(default)]
    pub terminal_tabs: Vec<SessionTerminalTab>,
    /// `hc_address` of the terminal tab that was focused, if any.
    #[serde(default)]
    pub active_terminal: Option<String>,
    /// Unified tab list (terminals + editors) with stable ids for group restore.
    #[serde(default)]
    pub tabs: Vec<SessionTab>,
    /// Pane groups (split layout) in display order.
    #[serde(default)]
    pub groups: Vec<SessionGroup>,
    /// Focused pane group id.
    #[serde(default)]
    pub active_group_id: Option<String>,
}

impl Default for PersistedSession {
    fn default() -> Self {
        Self {
            version: 1,
            projects: Vec::new(),
            active_project_id: None,
            expanded_dirs: Vec::new(),
            open_files: Vec::new(),
            active_file_path: None,
            split_dir: SplitDir::Horizontal,
            split_ratio: 0.54,
            terminal_tabs: Vec::new(),
            active_terminal: None,
            tabs: Vec::new(),
            groups: Vec::new(),
            active_group_id: None,
        }
    }
}

pub fn settings_path_string() -> String {
    app_config_file_path("settings.json").to_string_lossy().into_owned()
}

pub fn load_settings() -> PersistedSettings {
    let raw = load_json_object(&app_config_file_path("settings.json"));
    serde_json::from_value(raw).unwrap_or_default()
}

pub fn save_settings(s: &PersistedSettings) {
    if let Ok(val) = serde_json::to_value(s) {
        let _ = save_json_object(&app_config_file_path("settings.json"), &val);
    }
}

pub fn load_session() -> PersistedSession {
    let raw = load_json_object(&app_config_file_path("session.json"));
    serde_json::from_value(raw).unwrap_or_default()
}

pub fn save_session(s: &PersistedSession) {
    if let Ok(val) = serde_json::to_value(s) {
        let _ = save_json_object(&app_config_file_path("session.json"), &val);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PersistedPorts {
    pub version: u32,
    pub rules: Vec<PortRule>,
    pub folded_machines: Vec<String>,
}

impl Default for PersistedPorts {
    fn default() -> Self {
        Self {
            version: 1,
            rules: Vec::new(),
            folded_machines: Vec::new(),
        }
    }
}

pub fn load_ports() -> PersistedPorts {
    let raw = load_json_object(&app_config_file_path("ports.json"));
    serde_json::from_value(raw).unwrap_or_default()
}

pub fn save_ports(p: &PersistedPorts) {
    if let Ok(val) = serde_json::to_value(p) {
        let _ = save_json_object(&app_config_file_path("ports.json"), &val);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_settings_hydrate_option_a_typography_defaults() {
        let s: PersistedSettings =
            serde_json::from_str(r#"{"version":1,"termFontSize":14.0}"#).expect("valid json");
        assert_eq!(s.ui_font_size, 13.0);
        assert_eq!(s.editor_font_size, 13.0);
        assert_eq!(s.editor_line_height, 1.5);
        assert_eq!(s.term_font_size, 14.0);
        assert_eq!(s.term_font_weight, 400);
        assert!(s.ui_font_family.is_empty());
        assert!(s.ui_fallback_font_family.is_empty());
        assert!(s.editor_font_family.is_empty());
        assert!(s.editor_fallback_font_family.is_empty());
        assert!(s.term_fallback_font_family.is_empty());

        let def = PersistedSettings::default();
        assert_eq!(def.term_font_size, 13.0);
        assert_eq!(def.term_line_height, 1.5);
    }

    #[test]
    fn host_names_roundtrip_and_default_for_legacy_settings() {
        let legacy: PersistedSettings =
            serde_json::from_str(r#"{"version":1}"#).expect("legacy json");
        assert!(legacy.host_names.is_empty());

        let mut s = PersistedSettings::default();
        s.host_names
            .insert("10.0.0.7".to_owned(), "开发机".to_owned());
        let wire = serde_json::to_string(&s).expect("serialize");
        let back: PersistedSettings = serde_json::from_str(&wire).expect("parse");
        assert_eq!(
            back.host_names.get("10.0.0.7").map(String::as_str),
            Some("开发机")
        );
    }

    #[test]
    fn session_roundtrips_terminal_tabs_and_defaults_for_legacy_json() {
        let legacy: PersistedSession =
            serde_json::from_str(r#"{"version":1}"#).expect("legacy session");
        assert!(legacy.terminal_tabs.is_empty());
        assert_eq!(legacy.active_terminal, None);

        let ses = PersistedSession {
            terminal_tabs: vec![SessionTerminalTab {
                project_id: "local:/work".into(),
                hc_address: "t4t".into(),
                title: "pi".into(),
                pinned: true,
                named: true,
            }],
            active_terminal: Some("t4t".into()),
            ..Default::default()
        };
        let wire = serde_json::to_string(&ses).unwrap();
        assert!(wire.contains("\"terminalTabs\""), "{wire}");
        let back: PersistedSession = serde_json::from_str(&wire).unwrap();
        assert_eq!(back.terminal_tabs.len(), 1);
        assert_eq!(back.terminal_tabs[0].hc_address, "t4t");
        assert_eq!(back.active_terminal.as_deref(), Some("t4t"));
    }

    #[test]
    fn session_roundtrips_tabs_and_split_groups() {
        let ses = PersistedSession {
            tabs: vec![
                SessionTab {
                    id: "t-1".into(),
                    project_id: "local:/work".into(),
                    kind: "terminal".into(),
                    hc_address: Some("t4t".into()),
                    path: None,
                    title: "pi".into(),
                    pinned: true,
                    named: true,
                },
                SessionTab {
                    id: "t-2".into(),
                    project_id: "local:/work".into(),
                    kind: "editor".into(),
                    hc_address: None,
                    path: Some("C:/work/a.rs".into()),
                    title: String::new(),
                    pinned: false,
                    named: false,
                },
            ],
            groups: vec![
                SessionGroup {
                    id: "g-main".into(),
                    tab_ids: vec!["t-1".into()],
                    active_tab_id: "t-1".into(),
                },
                SessionGroup {
                    id: "g-2".into(),
                    tab_ids: vec!["t-2".into()],
                    active_tab_id: "t-2".into(),
                },
            ],
            active_group_id: Some("g-2".into()),
            ..Default::default()
        };
        let wire = serde_json::to_string(&ses).unwrap();
        assert!(wire.contains("\"groups\""), "{wire}");
        assert!(wire.contains("\"activeGroupId\""), "{wire}");
        let back: PersistedSession = serde_json::from_str(&wire).unwrap();
        assert_eq!(back.tabs.len(), 2);
        assert_eq!(back.groups.len(), 2);
        assert_eq!(back.groups[1].tab_ids, vec!["t-2".to_string()]);
        assert_eq!(back.active_group_id.as_deref(), Some("g-2"));
    }
}
