//! Toast notifications and persisted mobile preferences.

use super::*;

impl AppState {
    pub fn show_toast(&self, msg: impl Into<String>) {
        self.toast_msg.set(Some(msg.into()));
        let generation = self.toast_gen.get().wrapping_add(1);
        self.toast_gen.set(generation);
        if !self.runtime_available {
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            timer(Duration::from_millis(2200)).await;
            if st.toast_gen.get() == generation {
                st.toast_msg.set(None);
            }
        });
    }

    pub fn apply_theme_pref(&self, pref: ThemePref) {
        self.theme_pref.set(pref);
        set_color_scheme(match pref {
            ThemePref::Dark => Appearance::Dark,
            ThemePref::Light => Appearance::Light,
            ThemePref::System => Appearance::System,
        });
        self.save_settings();
    }

    pub fn set_motion_mode(&self, mode: MotionMode) {
        self.motion_mode.set(mode);
        self.save_settings();
    }

    pub fn set_agent_anim(&self, anim: AgentAnim) {
        self.agent_anim.set(anim);
        self.save_settings();
    }

    pub fn set_compose_send_mode(&self, mode: ComposeSendMode) {
        self.compose_send_mode.set(mode);
        self.save_settings();
    }

    pub fn set_session_display_mode(&self, mode: SessionDisplayMode) {
        self.session_display_mode.set(mode);
        self.save_settings();
    }

    pub fn set_render_markdown(&self, on: bool) {
        self.render_markdown.set(on);
        self.save_settings();
    }

    pub fn set_claude_hooks_enabled(&self, on: bool) {
        self.claude_hooks_enabled.set(on);
        self.save_settings();
    }

    pub fn set_interface_style(&self, style: InterfaceStyle) {
        self.interface_style.set(style);
        self.save_settings();
    }

    pub fn set_bg_style(&self, style: BgStyle) {
        self.bg_style.set(style);
        self.save_settings();
    }

    pub fn set_glass_blur_px(&self, blur: f32) {
        self.glass_blur_px.set(blur.clamp(8.0, 44.0));
        self.save_settings();
    }

    pub fn set_glass_opacity(&self, opacity: f32) {
        self.glass_opacity.set(opacity.clamp(25.0, 95.0));
        self.save_settings();
    }

    pub fn save_settings(&self) {
        let Some(dir) = self.data_dir.clone() else {
            return;
        };
        let settings = crate::settings::MobileSettings {
            theme_pref: self.theme_pref.get_untracked(),
            locale_pref: self.locale_pref.get_untracked(),
            interface_style: self.interface_style.get_untracked(),
            bg_style: self.bg_style.get_untracked(),
            glass_blur_px: self.glass_blur_px.get_untracked(),
            glass_opacity: self.glass_opacity.get_untracked(),
            motion_mode: self.motion_mode.get_untracked(),
            agent_anim: self.agent_anim.get_untracked(),
            compose_send_mode: self.compose_send_mode.get_untracked(),
            session_display_mode: self.session_display_mode.get_untracked(),
            render_markdown: self.render_markdown.get_untracked(),
            claude_hooks_enabled: self.claude_hooks_enabled.get_untracked(),
            skipped_update_version: self.skipped_update_version.get_untracked(),
            last_update_check_ts: self.last_update_check_ts.get_untracked(),
        };
        if self.runtime_available {
            self.spawn_app(async move {
                let _ = blocking(move || crate::settings::save(&dir, &settings)).await;
            });
        } else {
            let _ = crate::settings::save(&dir, &settings);
        }
    }

}
