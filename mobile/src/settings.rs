//! Lightweight mobile settings persistence under `<data_dir>/settings.json`.
//!
//! Only user-facing preferences that are meaningful across restarts live here:
//! theme, motion style, agent status animation style and Claude Hooks toggle.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::models::{
    AgentAnim, BgStyle, ComposeSendMode, InterfaceStyle, LocalePref, MotionMode,
    SessionDisplayMode, ThemePref,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MobileSettings {
    pub theme_pref: ThemePref,
    pub locale_pref: LocalePref,
    pub interface_style: InterfaceStyle,
    pub bg_style: BgStyle,
    pub glass_blur_px: f32,
    pub glass_opacity: f32,
    pub motion_mode: MotionMode,
    pub agent_anim: AgentAnim,
    pub compose_send_mode: ComposeSendMode,
    pub session_display_mode: SessionDisplayMode,
    pub render_markdown: bool,
    pub claude_hooks_enabled: bool,
    pub skipped_update_version: Option<String>,
    pub last_update_check_ts: Option<i64>,
}

impl Default for MobileSettings {
    fn default() -> Self {
        Self {
            theme_pref: ThemePref::Light,
            locale_pref: LocalePref::System,
            interface_style: InterfaceStyle::Glass,
            bg_style: BgStyle::Native,
            glass_blur_px: 26.0,
            glass_opacity: 68.0,
            motion_mode: MotionMode::Fluid,
            agent_anim: AgentAnim::Arc,
            compose_send_mode: ComposeSendMode::Steer,
            session_display_mode: SessionDisplayMode::Balanced,
            render_markdown: true,
            claude_hooks_enabled: false,
            skipped_update_version: None,
            last_update_check_ts: None,
        }
    }
}

pub fn settings_path(data_dir: &Path) -> PathBuf {
    data_dir.join("settings.json")
}

pub fn load(data_dir: &Path) -> MobileSettings {
    let Ok(text) = std::fs::read_to_string(settings_path(data_dir)) else {
        return MobileSettings::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn save(data_dir: &Path, settings: &MobileSettings) -> Result<(), String> {
    let path = settings_path(data_dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create settings dir: {err}"))?;
    }
    let mut data = serde_json::to_vec_pretty(settings)
        .map_err(|err| format!("failed to serialize mobile settings: {err}"))?;
    data.push(b'\n');
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    std::fs::write(&tmp, &data)
        .map_err(|err| format!("failed to write settings temp file: {err}"))?;
    match std::fs::rename(&tmp, &path) {
        Ok(()) => Ok(()),
        Err(first) => {
            let _ = std::fs::remove_file(&path);
            match std::fs::rename(&tmp, &path) {
                Ok(()) => Ok(()),
                Err(second) => {
                    let _ = std::fs::remove_file(&tmp);
                    Err(format!(
                        "failed to replace settings file: {first}; retry: {second}"
                    ))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_and_defaults_for_legacy_json() {
        let legacy: MobileSettings = serde_json::from_str(r#"{"themePref":"dark"}"#).unwrap();
        assert_eq!(legacy.theme_pref, ThemePref::Dark);
        assert_eq!(legacy.locale_pref, LocalePref::System);
        assert_eq!(legacy.interface_style, InterfaceStyle::Glass);
        assert_eq!(legacy.bg_style, BgStyle::Native);
        assert_eq!(legacy.glass_blur_px, 26.0);
        assert_eq!(legacy.glass_opacity, 68.0);
        assert_eq!(legacy.motion_mode, MotionMode::Fluid);
        assert_eq!(legacy.agent_anim, AgentAnim::Arc);
        assert_eq!(legacy.compose_send_mode, ComposeSendMode::Steer);
        assert_eq!(legacy.session_display_mode, SessionDisplayMode::Balanced);
        assert!(legacy.render_markdown);
        assert!(!legacy.claude_hooks_enabled);
        assert_eq!(legacy.skipped_update_version, None);
        assert_eq!(legacy.last_update_check_ts, None);

        let dir = std::env::temp_dir().join(format!(
            "yard-mobile-settings-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = MobileSettings::default();
        s.theme_pref = ThemePref::Dark;
        s.locale_pref = LocalePref::En;
        s.interface_style = InterfaceStyle::Classic;
        s.bg_style = BgStyle::Aurora;
        s.glass_blur_px = 18.0;
        s.glass_opacity = 55.0;
        s.motion_mode = MotionMode::Snappy;
        s.agent_anim = AgentAnim::Dots;
        s.compose_send_mode = ComposeSendMode::Queue;
        s.session_display_mode = SessionDisplayMode::Detailed;
        s.render_markdown = false;
        s.claude_hooks_enabled = true;
        s.skipped_update_version = Some("0.0.32".into());
        s.last_update_check_ts = Some(1_700_000_000);
        save(&dir, &s).expect("save settings");
        let loaded = load(&dir);
        assert_eq!(loaded.theme_pref, ThemePref::Dark);
        assert_eq!(loaded.locale_pref, LocalePref::En);
        assert_eq!(loaded.interface_style, InterfaceStyle::Classic);
        assert_eq!(loaded.bg_style, BgStyle::Aurora);
        assert_eq!(loaded.glass_blur_px, 18.0);
        assert_eq!(loaded.glass_opacity, 55.0);
        assert_eq!(loaded.motion_mode, MotionMode::Snappy);
        assert_eq!(loaded.agent_anim, AgentAnim::Dots);
        assert_eq!(loaded.compose_send_mode, ComposeSendMode::Queue);
        assert_eq!(loaded.session_display_mode, SessionDisplayMode::Detailed);
        assert!(!loaded.render_markdown);
        assert!(loaded.claude_hooks_enabled);
        assert_eq!(loaded.skipped_update_version.as_deref(), Some("0.0.32"));
        assert_eq!(loaded.last_update_check_ts, Some(1_700_000_000));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
