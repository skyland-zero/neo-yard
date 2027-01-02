//! Locale resolution and reactive translation helpers.

use super::*;

impl AppState {
    pub fn locale(&self) -> crate::i18n::Locale {
        let pref = self.locale_pref.get();
        let sys_tag = if self.runtime_available {
            nsh_core::element::locale_settings()
                .languages
                .first()
                .as_str()
                .to_owned()
        } else {
            String::new()
        };
        crate::i18n::resolve_locale(pref, &sys_tag)
    }

    pub fn locale_untracked(&self) -> crate::i18n::Locale {
        let pref = self.locale_pref.get_untracked();
        let sys_tag = if self.runtime_available {
            nsh_core::element::locale_settings()
                .languages
                .first()
                .as_str()
                .to_owned()
        } else {
            String::new()
        };
        crate::i18n::resolve_locale(pref, &sys_tag)
    }

    pub fn t(&self, key: &'static str) -> &'static str {
        crate::i18n::tr(self.locale(), key)
    }

    pub fn t_untracked(&self, key: &'static str) -> &'static str {
        crate::i18n::tr(self.locale_untracked(), key)
    }

    pub fn tf(&self, key: &'static str, args: &[(&str, &str)]) -> String {
        crate::i18n::tr_fmt(self.locale(), key, args)
    }

    pub fn tf_untracked(&self, key: &'static str, args: &[(&str, &str)]) -> String {
        crate::i18n::tr_fmt(self.locale_untracked(), key, args)
    }

    pub fn set_locale_pref(&self, pref: LocalePref) {
        if self.locale_pref.get_untracked() == pref {
            return;
        }
        self.locale_pref.set(pref);
        self.save_settings();
        self.show_toast(self.t_untracked("msg.languageChanged"));
    }

}
