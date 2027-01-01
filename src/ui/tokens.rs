//! Theme tokens (reactively backed by `nsh_core::element::tokens()`), layout constants,
//! and Liquid Glass motion helpers.

use nsh_core::prelude::*;
use nsh_core::{LayoutAnimation, LayoutCurve, LayoutTransition};

use crate::state::types::{AgentStatus, AppearanceMode, MotionMode};
use crate::ui::themes::default_theme_for;

pub const TOP_BAR_H: f32 = 36.0;
pub const STATUS_BAR_H: f32 = 28.0;
pub const GAP: f32 = 6.0;
pub const INSET: f32 = 6.0;

// Typography defaults (Option A: aligned with Winc defaults, integer pixel offsets for sharpness).
pub const DEFAULT_UI_FONT_SIZE: f32 = 13.0;
pub const MIN_UI_FONT_SIZE: f32 = 10.0;
pub const MAX_UI_FONT_SIZE: f32 = 18.0;
pub const DEFAULT_EDITOR_FONT_SIZE: f32 = 13.0;
pub const MIN_EDITOR_FONT_SIZE: f32 = 10.0;
pub const MAX_EDITOR_FONT_SIZE: f32 = 28.0;
pub const DEFAULT_EDITOR_LINE_HEIGHT: f32 = 1.5;
pub const MIN_EDITOR_LINE_HEIGHT: f32 = 1.1;
pub const MAX_EDITOR_LINE_HEIGHT: f32 = 2.2;
pub const DEFAULT_TERM_FONT_SIZE: f32 = 13.0;
pub const MIN_TERM_FONT_SIZE: f32 = 10.0;
pub const MAX_TERM_FONT_SIZE: f32 = 24.0;
pub const DEFAULT_TERM_LINE_HEIGHT: f32 = 1.5;
pub const MIN_TERM_LINE_HEIGHT: f32 = 1.0;
pub const MAX_TERM_LINE_HEIGHT: f32 = 2.5;
pub const DEFAULT_TERM_FONT_WEIGHT: u16 = 400;

/// Primary UI text (file tree, tab labels, status bar, primary labels).
pub fn ui_font_size(ui: f32) -> f32 {
    ui
}

/// Secondary UI text (paths, descriptions, outline labels, keycaps, controls).
pub fn ui_small_font_size(ui: f32) -> f32 {
    (ui - 1.0).max(9.0)
}

/// Compact tertiary text (section micro-labels, counters, diff pills).
pub fn ui_caption_font_size(ui: f32) -> f32 {
    (ui - 2.0).max(9.0)
}

/// Project monogram badge text (`[NY]`, `[AS]`).
pub fn ui_badge_font_size(ui: f32) -> f32 {
    (ui - 3.0).max(8.0)
}

/// Modal / empty-state title text.
pub fn ui_title_font_size(ui: f32) -> f32 {
    ui + 1.0
}

/// Integer-snapped line height in logical points for crisp baselines.
pub fn snapped_line_height(size: f32, ratio: f32) -> f32 {
    (size * ratio).round().max(12.0)
}

/// File tree row height synced with the UI font size (24px at 13px UI font).
pub fn tree_row_height(ui: f32) -> f32 {
    (ui + 11.0).round().max(24.0)
}

/// Preferred monospaced primary font (Nerd Font, same as Windows Terminal's
/// font face): used as the default mono family when it is installed here.
pub const PREFERRED_MONO_FONT: &str = "MesloLGM Nerd Font";
/// Default CJK fallback font on Windows.
pub const WINDOWS_FALLBACK_FONT: &str = "Microsoft YaHei";

/// Whether a font family is installed on this machine (cached; the family list
/// is enumerated once). Matches case-insensitively.
pub fn font_family_installed(name: &str) -> bool {
    static FAMILIES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    let list = FAMILIES.get_or_init(crate::native::fonts::installed_families);
    list.iter().any(|f| f.eq_ignore_ascii_case(name))
}

/// Default single monospaced family name for the current platform.
///
/// Prefers `MesloLGM Nerd Font` when installed; otherwise falls back to the
/// system's default monospace (`Cascadia Mono`, `SF Mono`, ...).
pub fn default_mono_family() -> &'static str {
    if font_family_installed(PREFERRED_MONO_FONT) {
        return PREFERRED_MONO_FONT;
    }
    if cfg!(windows) {
        "Cascadia Mono"
    } else if cfg!(target_os = "macos") {
        "SF Mono"
    } else {
        "monospace"
    }
}

/// Default fallback family for editor / terminal text: `Microsoft YaHei` on
/// Windows when installed; empty elsewhere (the system's own glyph fallback
/// handles CJK).
pub fn default_fallback_family() -> &'static str {
    if cfg!(windows)
        && (font_family_installed(WINDOWS_FALLBACK_FONT) || font_family_installed("微软雅黑"))
    {
        WINDOWS_FALLBACK_FONT
    } else {
        ""
    }
}

/// Extracts the first unquoted font family name from a user value (which may be quoted or a list).
pub fn first_font_family(raw: &str) -> Option<String> {
    raw.split(',')
        .map(|s| s.trim().trim_matches(|c| c == '"' || c == '\''))
        .find(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Composes a comma-separated CSS `font-family` stack (primary, optional fallbacks, generic).
/// Passed to `nsh` (`View`, `Text`, `Editor`, `DiffView`, `RichEditor`), which chains each
/// installed family through DirectWrite / CoreText fallback automatically.
pub fn compose_font_stack(
    primary: &str,
    fallback: &str,
    default_primary: &str,
    default_fallback: &str,
    generic: &str,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    let push_unique = |list: &mut Vec<String>, name: &str| {
        let cleaned = name.trim().trim_matches(|c| c == '"' || c == '\'');
        if cleaned.is_empty() {
            return;
        }
        if !list.iter().any(|existing| existing.eq_ignore_ascii_case(cleaned)) {
            list.push(cleaned.to_owned());
        }
    };

    let mut had_primary = false;
    for part in primary.split(',') {
        let before = parts.len();
        push_unique(&mut parts, part);
        if parts.len() > before {
            had_primary = true;
        }
    }
    if !had_primary && !default_primary.is_empty() {
        push_unique(&mut parts, default_primary);
    }
    let mut had_fallback = false;
    for part in fallback.split(',') {
        let before = parts.len();
        push_unique(&mut parts, part);
        if parts.len() > before {
            had_fallback = true;
        }
    }
    if !had_fallback && !default_fallback.is_empty() {
        push_unique(&mut parts, default_fallback);
    }
    if !generic.is_empty() {
        push_unique(&mut parts, generic);
    }
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_stack_keeps_primary_fallback_and_generic_without_dupes() {
        assert_eq!(
            compose_font_stack("JetBrains Mono", "Microsoft YaHei", "Cascadia Mono", "", "monospace"),
            "JetBrains Mono, Microsoft YaHei, monospace"
        );
        assert_eq!(
            compose_font_stack("", "Microsoft YaHei, Noto Sans SC", "Cascadia Mono", "", "monospace"),
            "Cascadia Mono, Microsoft YaHei, Noto Sans SC, monospace"
        );
        assert_eq!(
            compose_font_stack("\"Segoe UI\"", "Microsoft YaHei, Segoe UI", "system-ui", "", "sans-serif"),
            "Segoe UI, Microsoft YaHei, sans-serif"
        );
        assert_eq!(
            compose_font_stack("", "", "system-ui", "", "sans-serif"),
            "system-ui, sans-serif"
        );
    }

    #[test]
    fn font_stack_uses_default_fallback_only_when_user_fallback_is_empty() {
        assert_eq!(
            compose_font_stack("", "", "MesloLGM Nerd Font", "Microsoft YaHei", "monospace"),
            "MesloLGM Nerd Font, Microsoft YaHei, monospace"
        );
        assert_eq!(
            compose_font_stack("", "JetBrains Mono", "MesloLGM Nerd Font", "Microsoft YaHei", "monospace"),
            "MesloLGM Nerd Font, JetBrains Mono, monospace"
        );
    }

    #[test]
    fn first_family_unquotes_and_picks_head() {
        assert_eq!(
            first_font_family(" \"Cascadia Mono\", \"Microsoft YaHei\", monospace "),
            Some("Cascadia Mono".to_owned())
        );
        assert_eq!(first_font_family("   "), None);
    }

    #[test]
    fn ui_font_offsets_stay_integer_and_bounded() {
        assert_eq!(ui_font_size(13.0), 13.0);
        assert_eq!(ui_small_font_size(13.0), 12.0);
        assert_eq!(ui_caption_font_size(13.0), 11.0);
        assert_eq!(ui_badge_font_size(13.0), 10.0);
        assert_eq!(ui_title_font_size(13.0), 14.0);
        assert_eq!(tree_row_height(13.0), 24.0);
        assert_eq!(tree_row_height(15.0), 26.0);
        assert_eq!(snapped_line_height(13.0, 1.5), 20.0);
        assert_eq!(ui_badge_font_size(10.0), 8.0);
    }
}

pub const RADIUS_FIELD: f32 = 6.0;
pub const RADIUS_ROW: f32 = 8.0;
pub const RADIUS_PANE: f32 = 10.0;
pub const RADIUS_PANEL: f32 = 12.0;
pub const RADIUS_FULL: f32 = 999.0;

pub const HOVER_MS: f32 = 120.0;
pub const POP_MS: f32 = 180.0;
pub const TOAST_MS: f32 = 240.0;

/// Agent status animation tempos (ms per cycle, before `scaled_ms`).
/// The built-in `animate_pulse()` 1s cycle read as sluggish on the tab strip;
/// these keep the "alive" read fast without becoming noisy.
pub const AGENT_ARC_SPIN_MS: f32 = 700.0;
pub const AGENT_DOTS_PERIOD_MS: f32 = 780.0;
pub const AGENT_DOTS_STAGGER_MS: f32 = 130.0;
pub const AGENT_PULSE_MS: f32 = 700.0;
pub const AGENT_BLOCKED_PING_MS: f32 = 1100.0;
pub const AGENT_HALO_MS: f32 = 900.0;
pub const AGENT_ORBIT_MS: f32 = 620.0;
pub const AGENT_ORBIT_PULSE_MS: f32 = 520.0;
pub const AGENT_LIQUID_MS: f32 = 900.0;
pub const AGENT_CHASE_MS: f32 = 720.0;
pub const AGENT_BEAT_MS: f32 = 720.0;
pub const AGENT_RIPPLE_MS: f32 = 1100.0;
pub const AGENT_TURBO_OUTER_MS: f32 = 650.0;
pub const AGENT_TURBO_INNER_MS: f32 = 950.0;
pub const AGENT_SCAN_MS: f32 = 620.0;
pub const AGENT_SOLAR_INNER_MS: f32 = 650.0;
pub const AGENT_SOLAR_OUTER_MS: f32 = 1050.0;
pub const AGENT_SOLAR_MOON_MS: f32 = 420.0;
pub const AGENT_SOLAR_SUN_MS: f32 = 1100.0;
pub const AGENT_SOLAR_HALO_MS: f32 = 1400.0;

/// Wheel scroll distance per reported line (100 px per 3-line notch on Windows,
/// matching Chromium's `kScrollbarPixelsPerLine` and Argus's scroll feel).
pub const SCROLL_PIXELS_PER_LINE: f32 = 100.0 / 3.0;
/// Angular rate (1/s) for each stage of the 3-stage critically damped wheel glide
/// (`1/ω ≈ 18.2 ms` per lag; peaks at `2/ω ≈ 36 ms`, settles in ~170 ms for 100 px).
pub const SCROLL_SPRING_OMEGA: f32 = 55.0;
/// Remaining distance threshold (px) below which a wheel glide snaps onto its target.
pub const SCROLL_SPRING_SETTLE_PX: f32 = 0.5;
/// Maximum duration (seconds) allowed for any single wheel glide segment.
pub const SCROLL_SPRING_LONGEST_SECS: f32 = 0.4;

pub fn liquid_spring() -> Spring {
    Spring {
        stiffness: 480.0,
        damping: 34.0,
        mass: 1.0,
        velocity: None,
        frame_rate: None,
    }
}

pub fn snappy_spring() -> Spring {
    Spring {
        stiffness: 660.0,
        damping: 40.0,
        mass: 1.0,
        velocity: None,
        frame_rate: None,
    }
}

pub fn gentle_spring() -> Spring {
    Spring {
        stiffness: 380.0,
        damping: 32.0,
        mass: 1.0,
        velocity: None,
        frame_rate: None,
    }
}

pub fn motion_enabled(mode: MotionMode) -> bool {
    mode != MotionMode::Off && !reduce_motion()
}

pub fn scaled_ms(mode: MotionMode, ms: f32) -> f32 {
    if !motion_enabled(mode) {
        0.0
    } else if mode == MotionMode::Snappy {
        (ms * 0.72).round()
    } else {
        ms
    }
}

pub fn spring_for(mode: MotionMode, kind: &str) -> Spring {
    if mode == MotionMode::Snappy {
        return snappy_spring();
    }
    match kind {
        "snappy" => snappy_spring(),
        "gentle" => gentle_spring(),
        _ => liquid_spring(),
    }
}

/// Animates expand / collapse layout changes for the Outline section,
/// respecting both system `reduce_motion()` and Settings `motion_mode`.
pub fn animate_tree_layout(mode: MotionMode) {
    if !motion_enabled(mode) {
        return;
    }
    let spring = spring_for(mode, "gentle");
    let tr = LayoutTransition::spring(spring);
    animate_layout(LayoutAnimation {
        create: Some(tr),
        update: Some(tr),
        delete: Some(LayoutTransition::new(
            LayoutCurve::EaseOut,
            scaled_ms(mode, 140.0),
        )),
    });
}

/// Scopes panel open / close layout animation (sidebar, dock) strictly to `target`
/// and its row siblings using `gentle_spring()`, keeping overlays untouched and
/// avoiding spring lag during manual resize drags.
pub fn animate_panel_scoped(target: &ElementRef, mode: MotionMode) {
    if !motion_enabled(mode) {
        return;
    }
    let spring = spring_for(mode, "gentle");
    target.animate_layout(LayoutTransition::spring(spring));
}

pub fn parse_hex(hex: &str) -> Hsla {
    let s = hex.trim().trim_start_matches('#');
    let (r, g, b, a) = match s.len() {
        6 => (
            u8::from_str_radix(&s[0..2], 16).unwrap_or(0),
            u8::from_str_radix(&s[2..4], 16).unwrap_or(0),
            u8::from_str_radix(&s[4..6], 16).unwrap_or(0),
            255u8,
        ),
        8 => (
            u8::from_str_radix(&s[0..2], 16).unwrap_or(0),
            u8::from_str_radix(&s[2..4], 16).unwrap_or(0),
            u8::from_str_radix(&s[4..6], 16).unwrap_or(0),
            u8::from_str_radix(&s[6..8], 16).unwrap_or(255),
        ),
        _ => (0, 0, 0, 255),
    };
    let rgba: Rgba = nsh_core::color::rgb(((r as u32) << 16) | ((g as u32) << 8) | (b as u32));
    let mut h: Hsla = rgba.into();
    h.a = a as f32 / 255.0;
    h
}

pub fn color_to_hex(color: Hsla) -> String {
    let rgba = color.to_rgb();
    let r = (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{r:02x}{g:02x}{b:02x}")
}

pub fn rgba_u8(r: u8, g: u8, b: u8, a: f32) -> Hsla {
    let rgba: Rgba = nsh_core::color::rgb(((r as u32) << 16) | ((g as u32) << 8) | (b as u32));
    let mut h: Hsla = rgba.into();
    h.a = a.clamp(0.0, 1.0);
    h
}

pub fn white_a(a: f32) -> Hsla {
    rgba_u8(255, 255, 255, a)
}

pub fn black_a(a: f32) -> Hsla {
    rgba_u8(0, 0, 0, a)
}

pub fn slate_a(a: f32) -> Hsla {
    rgba_u8(15, 23, 42, a)
}

pub fn color_alpha(c: Hsla, a: f32) -> Hsla {
    let mut out = c;
    out.a = (c.a * a).clamp(0.0, 1.0);
    out
}

pub fn tok(app: AppearanceMode, name: &str) -> Hsla {
    if nsh_core::element::try_os().is_some() {
        let tokens = nsh_core::element::tokens();
        if let Some(c) = tokens.color(name) {
            return match app {
                AppearanceMode::Dark => c.dark,
                AppearanceMode::Light => c.light,
            };
        }
    }
    parse_hex(default_theme_for(app).token_hex(name))
}

pub fn tok_hex(app: AppearanceMode, name: &str) -> String {
    if nsh_core::element::try_os().is_some() {
        let tokens = nsh_core::element::tokens();
        if let Some(c) = tokens.color(name) {
            let color = match app {
                AppearanceMode::Dark => c.dark,
                AppearanceMode::Light => c.light,
            };
            return color_to_hex(color);
        }
    }
    default_theme_for(app).token_hex(name).to_owned()
}

pub fn agent_color_name(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Working => "status-working",
        AgentStatus::Blocked => "status-blocked",
        AgentStatus::Done => "status-done",
        AgentStatus::Idle => "status-idle",
    }
}
