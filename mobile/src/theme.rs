//! iOS 26 two-layer theme tokens, palette, wallpapers and Liquid Glass motion
//! tokens (1:1 port of `mobile/src/theme/tokens.ts`).

use nsh_core::prelude::*;

use crate::models::{AgentStatus, BgStyle, MotionMode};

pub const FONT_SANS: &str =
    "Segoe UI Variable Text, Segoe UI, SF Pro Text, system-ui, sans-serif";
pub const FONT_MONO: &str =
    "Cascadia Code, Cascadia Mono, JetBrains Mono, SF Mono, Consolas, monospace";

pub mod radius {
    pub const SHEET: f32 = 28.0;
    pub const COMPOSE: f32 = 22.0;
    pub const CARD: f32 = 18.0;
    pub const FIELD: f32 = 12.0;
    pub const KEYCAP: f32 = 10.0;
    pub const FULL: f32 = 999.0;
}

pub const HOVER_MS: f32 = 140.0;
pub const POP_MS: f32 = 220.0;
pub const SHEET_MS: f32 = 260.0;

/// Apple Liquid Glass motion presets.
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

/// Motion is enabled for `mode` unless the user disabled it or the system asks
/// for reduced motion.
pub fn motion_enabled(mode: MotionMode) -> bool {
    if mode == MotionMode::Off {
        return false;
    }
    // `reduce_motion()` reads the core's environment; only the live engine
    // has one (pure unit tests run without it and default to motion on).
    if nsh_core::element::try_os().is_some() {
        !reduce_motion()
    } else {
        true
    }
}

/// Scale a duration in ms according to the motion style (`snappy` = 72%).
pub fn scaled_ms(mode: MotionMode, ms: f32) -> f32 {
    if !motion_enabled(mode) {
        0.0
    } else if mode == MotionMode::Snappy {
        (ms * 0.72).round()
    } else {
        ms
    }
}

/// The spring to use for a motion style; `snappy` mode uses the snappy token
/// for every transition, `fluid` maps named kinds onto their token.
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

fn current_os_name() -> &'static str {
    nsh_core::element::try_os()
        .map(|os| os.name())
        .unwrap_or("")
}

pub fn is_android() -> bool {
    current_os_name() == "android"
}

pub fn is_apple_glass_platform() -> bool {
    matches!(current_os_name(), "ios" | "macos")
}

/// The material the platform can draw behind a floating surface, per the NSH
/// Liquid Glass design guide (see `AGENTS.md` §4):
///
/// * `Liquid`: iOS 26+ / macOS 26+ and Android 13+ (API 33+) — native glass
///   material with refraction and its own rim, plus a `backdropFilter` fallback.
/// * `Blur`: older Apple systems and Android 12 (API 31–32) — `backdropFilter`
///   blur only, with a translucent fill capped at 0.8.
/// * `Opaque`: Android < 12 (API < 31) and platforms that blur nothing —
///   opaque fill only; never a 50% translucent wash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlassPlatform {
    Liquid,
    Blur,
    Opaque,
}

/// Classifies a platform by name and version (Android: API level; iOS/macOS:
/// major version), so tests can check every branch without an engine.
pub fn glass_platform(os_name: &str, version: u16) -> GlassPlatform {
    match os_name {
        "ios" | "macos" => {
            if version >= 26 {
                GlassPlatform::Liquid
            } else {
                GlassPlatform::Blur
            }
        }
        "android" => {
            if version >= 33 {
                GlassPlatform::Liquid
            } else if version >= 31 {
                GlassPlatform::Blur
            } else {
                GlassPlatform::Opaque
            }
        }
        _ => GlassPlatform::Opaque,
    }
}

pub fn current_glass_platform() -> GlassPlatform {
    let os = current_os_name();
    let version = if matches!(os, "ios" | "macos" | "android") {
        nsh_core::element::os_version().0
    } else {
        0
    };
    glass_platform(os, version)
}

pub fn supports_native_glass() -> bool {
    current_glass_platform() == GlassPlatform::Liquid
}

/// How far a bottom-anchored overlay must rise from the physical bottom edge
/// in an edge-to-edge window: clears the navigation bar/home indicator when
/// the IME is closed, and hugs the top of the software keyboard when open.
pub fn bottom_offset(keyboard: f32, safe_bottom: f32) -> f32 {
    keyboard.max(safe_bottom).max(0.0)
}

/// Height of the software keyboard above the bottom safe area (0 when hidden
/// or no taller than the navigation bar).
pub fn keyboard_lift(keyboard: f32, safe_bottom: f32) -> f32 {
    (keyboard - safe_bottom).max(0.0)
}

/// Whether multi-layer box shadows (well, any boxShadow except the one hero
/// surface's single drop) are allowed. Android skips them to keep 120 FPS.
pub fn allow_box_shadows() -> bool {
    !is_android()
}

/// `#rrggbb` with an explicit alpha (CSS `rgba(r, g, b, a)`).
pub fn rgb_a(rgb_hex: u32, alpha: f32) -> Hsla {
    let mut color: Hsla = nsh_core::color::rgb(rgb_hex & 0x00ff_ffff).into();
    color.a = alpha.clamp(0.0, 1.0);
    color
}

pub fn rgba_u8(r: u8, g: u8, b: u8, a: f32) -> Hsla {
    rgb_a(((r as u32) << 16) | ((g as u32) << 8) | (b as u32), a)
}

pub fn white_a(alpha: f32) -> Hsla {
    rgba_u8(255, 255, 255, alpha)
}

pub fn black_a(alpha: f32) -> Hsla {
    rgba_u8(0, 0, 0, alpha)
}

/// Replaces the alpha channel (as `withAlpha(hex, alpha)` did in TS).
pub fn with_alpha(color: Hsla, alpha: f32) -> Hsla {
    let mut out = color;
    out.a = alpha.clamp(0.0, 1.0);
    out
}

pub fn color_alpha(color: Hsla, factor: f32) -> Hsla {
    let mut out = color;
    out.a = (color.a * factor).clamp(0.0, 1.0);
    out
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub ground: Hsla,
    pub island: Hsla,
    pub foreground: Hsla,
    pub fg_secondary: Hsla,
    pub fg_muted: Hsla,
    pub fg_dim: Hsla,
    pub primary: Hsla,
    pub primary_fg: Hsla,
    pub working: Hsla,
    pub blocked: Hsla,
    pub done: Hsla,
    pub idle: Hsla,
    pub error: Hsla,
    pub git_add: Hsla,
    pub git_mod: Hsla,
    pub git_del: Hsla,
    pub field_bg: Hsla,
    pub scrim: Hsla,
    pub glass_fill: Hsla,
    pub glass_strong: Hsla,
    pub glass_border: Hsla,
    pub glass_highlight: Hsla,
    pub separator: Hsla,
    pub solid_card: Hsla,
    pub solid_popover: Hsla,
}

pub fn get_palette(dark: bool) -> Palette {
    if dark {
        Palette {
            dark: true,
            ground: rgb_a(0x000000, 1.0),
            island: rgb_a(0x1c1c1e, 1.0),
            foreground: rgb_a(0xffffff, 1.0),
            fg_secondary: rgb_a(0xebebf5, 0.72),
            fg_muted: rgb_a(0xebebf5, 0.56),
            fg_dim: rgb_a(0xebebf5, 0.36),
            primary: rgb_a(0x0a84ff, 1.0),
            primary_fg: rgb_a(0xffffff, 1.0),
            working: rgb_a(0x0a84ff, 1.0),
            blocked: rgb_a(0xff9f0a, 1.0),
            done: rgb_a(0x30d158, 1.0),
            idle: rgb_a(0x8e8e93, 1.0),
            error: rgb_a(0xff453a, 1.0),
            git_add: rgb_a(0x30d158, 1.0),
            git_mod: rgb_a(0xff9f0a, 1.0),
            git_del: rgb_a(0xff453a, 1.0),
            field_bg: rgb_a(0x767680, 0.24),
            scrim: rgb_a(0x000000, 0.48),
            glass_fill: rgb_a(0x2c2c2e, 0.62),
            glass_strong: rgb_a(0x262628, 0.74),
            glass_border: rgb_a(0xffffff, 0.16),
            glass_highlight: rgb_a(0xffffff, 0.28),
            separator: rgb_a(0xffffff, 0.12),
            solid_card: rgb_a(0x1c1c1e, 1.0),
            solid_popover: rgb_a(0x2c2c2e, 1.0),
        }
    } else {
        Palette {
            dark: false,
            ground: rgb_a(0xf2f2f7, 1.0),
            island: rgb_a(0xffffff, 1.0),
            foreground: rgb_a(0x000000, 1.0),
            fg_secondary: rgb_a(0x3c3c43, 1.0),
            fg_muted: rgb_a(0x6e6e73, 1.0),
            fg_dim: rgb_a(0x8e8e93, 1.0),
            primary: rgb_a(0x007aff, 1.0),
            primary_fg: rgb_a(0xffffff, 1.0),
            working: rgb_a(0x007aff, 1.0),
            blocked: rgb_a(0xc96a00, 1.0),
            done: rgb_a(0x248a3d, 1.0),
            idle: rgb_a(0x8e8e93, 1.0),
            error: rgb_a(0xd70015, 1.0),
            git_add: rgb_a(0x1e7e34, 1.0),
            git_mod: rgb_a(0xb25e00, 1.0),
            git_del: rgb_a(0xd70015, 1.0),
            field_bg: rgb_a(0x767680, 0.12),
            scrim: rgb_a(0x000000, 0.18),
            glass_fill: rgb_a(0xffffff, 0.62),
            glass_strong: rgb_a(0xffffff, 0.76),
            glass_border: rgb_a(0xffffff, 0.85),
            glass_highlight: rgb_a(0xffffff, 0.98),
            separator: rgb_a(0x3c3c43, 0.14),
            solid_card: rgb_a(0xffffff, 1.0),
            solid_popover: rgb_a(0xffffff, 1.0),
        }
    }
}

pub fn status_color(p: &Palette, status: AgentStatus) -> Hsla {
    match status {
        AgentStatus::Blocked => p.blocked,
        AgentStatus::Done => p.done,
        AgentStatus::Working => p.working,
        AgentStatus::Error => p.error,
        AgentStatus::Idle => p.idle,
    }
}

pub fn parse_hex_color(hex: &str) -> Hsla {
    let s = hex.trim().trim_start_matches('#');
    let value = u32::from_str_radix(s, 16).unwrap_or(0);
    rgb_a(value, 1.0)
}

/// One of the five settings wallpapers (`纯净` / `晨雾` / `海雾` / `暖霞` / `素灰`).
#[derive(Debug, Clone, Copy)]
pub struct WallpaperPreset {
    pub id: BgStyle,
    pub label: &'static str,
}

pub const WALLPAPERS: [WallpaperPreset; 5] = [
    WallpaperPreset { id: BgStyle::Native, label: "纯净" },
    WallpaperPreset { id: BgStyle::Aurora, label: "晨雾" },
    WallpaperPreset { id: BgStyle::Ocean, label: "海雾" },
    WallpaperPreset { id: BgStyle::Sunset, label: "暖霞" },
    WallpaperPreset { id: BgStyle::Graphite, label: "素灰" },
];

pub fn wallpaper_preset(id: BgStyle) -> WallpaperPreset {
    WALLPAPERS
        .iter()
        .copied()
        .find(|p| p.id == id)
        .unwrap_or(WALLPAPERS[0])
}

/// Swatch appearance for the Settings sheet.
#[derive(Debug, Clone, PartialEq)]
pub enum SwatchPaint {
    Solid(Hsla),
    Gradient { deg: f32, stops: [(Hsla, f32); 3] },
}

pub fn wallpaper_swatch_paint(style: BgStyle, dark: bool) -> SwatchPaint {
    match (style, dark) {
        (BgStyle::Native, true) => SwatchPaint::Solid(rgb_a(0x000000, 1.0)),
        (BgStyle::Native, false) => SwatchPaint::Solid(rgb_a(0xf2f2f7, 1.0)),
        (BgStyle::Aurora, true) => SwatchPaint::Gradient {
            deg: 135.0,
            stops: [
                (rgb_a(0x16305c, 1.0), 0.0),
                (rgb_a(0x261b4f, 1.0), 0.55),
                (rgb_a(0x0f3a44, 1.0), 1.0),
            ],
        },
        (BgStyle::Aurora, false) => SwatchPaint::Gradient {
            deg: 135.0,
            stops: [
                (rgb_a(0xc2e0ff, 1.0), 0.0),
                (rgb_a(0xd8c8ff, 1.0), 0.5),
                (rgb_a(0xbceee8, 1.0), 1.0),
            ],
        },
        (BgStyle::Ocean, true) => SwatchPaint::Gradient {
            deg: 135.0,
            stops: [
                (rgb_a(0x0b3352, 1.0), 0.0),
                (rgb_a(0x0c3f4e, 1.0), 0.5),
                (rgb_a(0x0d4a49, 1.0), 1.0),
            ],
        },
        (BgStyle::Ocean, false) => SwatchPaint::Gradient {
            deg: 135.0,
            stops: [
                (rgb_a(0xbae6fd, 1.0), 0.0),
                (rgb_a(0xa9eef0, 1.0), 0.5),
                (rgb_a(0x99f6e4, 1.0), 1.0),
            ],
        },
        (BgStyle::Sunset, true) => SwatchPaint::Gradient {
            deg: 135.0,
            stops: [
                (rgb_a(0x4a2515, 1.0), 0.0),
                (rgb_a(0x4a2228, 1.0), 0.5),
                (rgb_a(0x4b1f3b, 1.0), 1.0),
            ],
        },
        (BgStyle::Sunset, false) => SwatchPaint::Gradient {
            deg: 135.0,
            stops: [
                (rgb_a(0xfed7aa, 1.0), 0.0),
                (rgb_a(0xfdd3c9, 1.0), 0.5),
                (rgb_a(0xfbcfe8, 1.0), 1.0),
            ],
        },
        (BgStyle::Graphite, true) => SwatchPaint::Gradient {
            deg: 135.0,
            stops: [
                (rgb_a(0x2c2c2e, 1.0), 0.0),
                (rgb_a(0x1b1b1d, 1.0), 0.5),
                (rgb_a(0x0a0a0c, 1.0), 1.0),
            ],
        },
        (BgStyle::Graphite, false) => SwatchPaint::Gradient {
            deg: 135.0,
            stops: [
                (rgb_a(0xf3f4f6, 1.0), 0.0),
                (rgb_a(0xe2e5eb, 1.0), 0.5),
                (rgb_a(0xd1d5db, 1.0), 1.0),
            ],
        },
    }
}

/// The base linear gradient of the glass ambient wallpaper.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WallpaperBase {
    pub deg: f32,
    pub stops: [(Hsla, f32); 3],
}

/// A radial glow orb (position and size as fractions of the screen).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WallpaperBlob {
    pub cx: f32,
    pub cy: f32,
    pub color: Hsla,
}

/// Base gradient for the ambient wallpaper, or `None` for the native
/// (pure colour) wallpaper / classic interface style.
pub fn ambient_base(style: BgStyle, glass: bool, dark: bool) -> Option<WallpaperBase> {
    if !glass || style == BgStyle::Native {
        return None;
    }
    let (deg, a, b, c) = match (style, dark) {
        (BgStyle::Aurora, true) => (165.0, 0x0c1220, 0x090e18, 0x0a1520),
        (BgStyle::Aurora, false) => (160.0, 0xf3f7ff, 0xe9f1fc, 0xeef5fb),
        (BgStyle::Ocean, true) => (170.0, 0x06131f, 0x091e2e, 0x071923),
        (BgStyle::Ocean, false) => (170.0, 0xecf8ff, 0xe1f2fb, 0xe9faf7),
        (BgStyle::Sunset, true) => (168.0, 0x1b0f18, 0x1c141d, 0x161015),
        (BgStyle::Sunset, false) => (168.0, 0xfff5ee, 0xfdf0f5, 0xf9f2fc),
        (BgStyle::Graphite, true) => (165.0, 0x1c1c1e, 0x111113, 0x000000),
        (BgStyle::Graphite, false) => (165.0, 0xf8f9fc, 0xe9ecf2, 0xdde2eb),
        (BgStyle::Native, _) => return None,
    };
    Some(WallpaperBase {
        deg,
        stops: [
            (rgb_a(a, 1.0), 0.0),
            (rgb_a(b, 1.0), 0.52),
            (rgb_a(c, 1.0), 1.0),
        ],
    })
}

/// Radial glow orbs for the ambient wallpaper (at most five).
pub fn ambient_blobs(style: BgStyle, glass: bool, dark: bool) -> Vec<WallpaperBlob> {
    if !glass || style == BgStyle::Native {
        return Vec::new();
    }
    match (style, dark) {
        (BgStyle::Aurora, true) => vec![
            WallpaperBlob { cx: 0.88, cy: 0.08, color: rgb_a(0x388aff, 0.42) },
            WallpaperBlob { cx: 0.12, cy: 0.28, color: rgb_a(0x7c5cff, 0.30) },
            WallpaperBlob { cx: 0.84, cy: 0.58, color: rgb_a(0x24c6da, 0.24) },
            WallpaperBlob { cx: 0.18, cy: 0.88, color: rgb_a(0x34c772, 0.24) },
        ],
        (BgStyle::Aurora, false) => vec![
            WallpaperBlob { cx: 0.86, cy: 0.06, color: rgb_a(0x5caaff, 0.56) },
            WallpaperBlob { cx: 0.10, cy: 0.18, color: rgb_a(0xb298ff, 0.46) },
            WallpaperBlob { cx: 0.88, cy: 0.52, color: rgb_a(0x60e0d8, 0.44) },
            WallpaperBlob { cx: 0.14, cy: 0.86, color: rgb_a(0xffc29e, 0.42) },
            WallpaperBlob { cx: 0.72, cy: 0.92, color: rgb_a(0x84c0ff, 0.48) },
        ],
        (BgStyle::Ocean, true) => vec![
            WallpaperBlob { cx: 0.80, cy: 0.10, color: rgb_a(0x0ea5e9, 0.44) },
            WallpaperBlob { cx: 0.18, cy: 0.72, color: rgb_a(0x14b8a6, 0.34) },
        ],
        (BgStyle::Ocean, false) => vec![
            WallpaperBlob { cx: 0.82, cy: 0.08, color: rgb_a(0x38bdf8, 0.48) },
            WallpaperBlob { cx: 0.15, cy: 0.68, color: rgb_a(0x2dd4bf, 0.38) },
        ],
        (BgStyle::Sunset, true) => vec![
            WallpaperBlob { cx: 0.84, cy: 0.12, color: rgb_a(0xfb923c, 0.40) },
            WallpaperBlob { cx: 0.20, cy: 0.78, color: rgb_a(0xf472b6, 0.34) },
        ],
        (BgStyle::Sunset, false) => vec![
            WallpaperBlob { cx: 0.82, cy: 0.10, color: rgb_a(0xffb684, 0.54) },
            WallpaperBlob { cx: 0.18, cy: 0.72, color: rgb_a(0xf9a8d4, 0.42) },
        ],
        (BgStyle::Graphite, _) | (BgStyle::Native, _) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn palette_matches_ios26_light_and_dark_tokens() {
        let light = get_palette(false);
        let dark = get_palette(true);
        let g = light.ground.to_rgb();
        assert!(approx(g.r, 242.0 / 255.0) && approx(g.g, 242.0 / 255.0) && approx(g.b, 247.0 / 255.0));
        let c = light.solid_card.to_rgb();
        assert!(approx(c.r, 1.0) && approx(c.g, 1.0) && approx(c.b, 1.0));
        let pr = light.primary.to_rgb();
        assert!(approx(pr.r, 0.0) && approx(pr.g, 122.0 / 255.0) && approx(pr.b, 1.0));
        let dg = dark.ground.to_rgb();
        assert!(approx(dg.r, 0.0) && approx(dg.g, 0.0) && approx(dg.b, 0.0));
        let dc = dark.solid_card.to_rgb();
        assert!(approx(dc.r, 28.0 / 255.0) && approx(dc.g, 28.0 / 255.0) && approx(dc.b, 30.0 / 255.0));
        assert_eq!(status_color(&light, AgentStatus::Blocked), light.blocked);
        assert_eq!(status_color(&dark, AgentStatus::Done), dark.done);
    }

    #[test]
    fn wallpaper_presets_have_the_five_labels_and_layers() {
        let labels: Vec<&str> = WALLPAPERS.iter().map(|w| w.label).collect();
        assert_eq!(labels, ["纯净", "晨雾", "海雾", "暖霞", "素灰"]);
        assert_eq!(wallpaper_preset(BgStyle::Ocean).label, "海雾");
        assert!(ambient_base(BgStyle::Native, true, false).is_none());
        assert!(ambient_blobs(BgStyle::Aurora, false, false).is_empty());
        let base = ambient_base(BgStyle::Aurora, true, false).expect("aurora base");
        assert!((base.deg - 160.0).abs() < 0.01);
        assert_eq!(ambient_blobs(BgStyle::Aurora, true, false).len(), 5);
        assert_eq!(ambient_blobs(BgStyle::Aurora, true, true).len(), 4);
        assert_eq!(ambient_blobs(BgStyle::Ocean, true, false).len(), 2);
        assert!(ambient_blobs(BgStyle::Graphite, true, false).is_empty());
        assert!(matches!(
            wallpaper_swatch_paint(BgStyle::Native, false),
            SwatchPaint::Solid(_)
        ));
    }

    #[test]
    fn motion_tokens_and_scaling() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let l = liquid_spring();
        assert_eq!((l.stiffness, l.damping, l.mass), (480.0, 34.0, 1.0));
        let s = snappy_spring();
        assert_eq!((s.stiffness, s.damping, s.mass), (660.0, 40.0, 1.0));
        let g = gentle_spring();
        assert_eq!((g.stiffness, g.damping, g.mass), (380.0, 32.0, 1.0));

        assert!(!motion_enabled(MotionMode::Off));
        assert_eq!(scaled_ms(MotionMode::Off, 340.0), 0.0);
        assert!(motion_enabled(MotionMode::Fluid));
        assert_eq!(scaled_ms(MotionMode::Fluid, 340.0), 340.0);
        assert_eq!(scaled_ms(MotionMode::Snappy, 340.0), 245.0);
        assert_eq!(spring_for(MotionMode::Fluid, "gentle").stiffness, 380.0);
        assert_eq!(spring_for(MotionMode::Fluid, "snappy").stiffness, 660.0);
        assert_eq!(spring_for(MotionMode::Snappy, "liquid").stiffness, 660.0);
    }

    #[test]
    fn glass_platform_follows_nsh_design_guide() {
        use GlassPlatform::*;
        assert_eq!(glass_platform("ios", 26), Liquid);
        assert_eq!(glass_platform("macos", 26), Liquid);
        assert_eq!(glass_platform("ios", 18), Blur);
        assert_eq!(glass_platform("android", 33), Liquid);
        assert_eq!(glass_platform("android", 31), Blur);
        assert_eq!(glass_platform("android", 30), Opaque);
        assert_eq!(glass_platform("android", 26), Opaque);
        assert_eq!(glass_platform("linux", 0), Opaque);
        assert_eq!(glass_platform("", 0), Opaque);
    }

    #[test]
    fn keyboard_lift_discounts_the_safe_area_once() {
        assert_eq!(keyboard_lift(0.0, 24.0), 0.0);
        assert_eq!(keyboard_lift(300.0, 24.0), 276.0);
        assert_eq!(keyboard_lift(24.0, 24.0), 0.0);
        assert_eq!(keyboard_lift(10.0, 24.0), 0.0);
        assert_eq!(bottom_offset(0.0, 24.0), 24.0);
        assert_eq!(bottom_offset(10.0, 24.0), 24.0);
        assert_eq!(bottom_offset(300.0, 24.0), 300.0);
        assert_eq!(bottom_offset(0.0, 0.0), 0.0);
    }
}
