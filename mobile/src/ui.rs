//! Shared iOS 26 / Liquid Glass UI primitives: surfaces, cards, pills, dots
//! and the bottom sheet.

pub mod compose;
pub mod detail_drawer;
pub mod drawer;
pub mod icons;
pub mod status_indicator;
pub mod tab_bar;
pub mod toast;

use nsh_core::element::{ResponderEvent, TouchClaim};
use nsh_core::prelude::*;
use nsh_core::{Glass, GlassEffect, PanActivation, PanDirection};

use crate::state::AppState;
use crate::theme::{
    FONT_MONO, GlassPlatform, HOVER_MS, Palette, black_a, current_glass_platform, is_android,
    motion_enabled, radius, rgba_u8, scaled_ms, spring_for, white_a, with_alpha,
};

/// Edge anchored by [`edge_scrim`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeSide {
    Top,
    Bottom,
}

/// Soft Liquid Glass scroll-edge scrim placed between full-bleed content and
/// floating chrome (status bar / top glass bar, or bottom gesture indicator /
/// navigation bar). Never draws a border, shadow or `glassEffect` so floating
/// glass controls keep crisp single-layer optics.
///
/// When `blur` is enabled on platforms supporting `backdropFilter`
/// (iOS/macOS, Android 12+), draws a masked progressive blur plus a light tint
/// fade; elsewhere (Android < 12, Linux, or Terminal mode) falls back to a
/// smooth solid-color fade.
pub fn edge_scrim(
    state: &AppState,
    side: EdgeSide,
    use_island: bool,
    blur: bool,
    height_fn: impl Fn() -> f32 + 'static,
    visible: impl Fn() -> bool + 'static,
) -> View {
    let st_tint = state.clone();
    let st_blur = state.clone();
    let angle = match side {
        EdgeSide::Top => deg(180.0),
        EdgeSide::Bottom => deg(0.0),
    };
    let blur_px = match side {
        EdgeSide::Top => 14.0,
        EdgeSide::Bottom => 12.0,
    };
    let blur_solid_stop = match side {
        EdgeSide::Top => 0.48,
        EdgeSide::Bottom => 0.52,
    };
    let blur_layer = dynamic(move || -> Option<View> {
        let allow = blur
            && st_blur.glass_on.get()
            && current_glass_platform() != GlassPlatform::Opaque;
        if !allow {
            return None;
        }
        Some(
            view()
                .absolute()
                .inset_0()
                .pointer_events(PointerEvents::None)
                .backdrop_blur(px(blur_px))
                .mask_linear(
                    angle,
                    vec![
                        ColorStop {
                            color: crate::theme::black_a(1.0).into(),
                            position: Some(percentage(0.0).into()),
                        },
                        ColorStop {
                            color: crate::theme::black_a(1.0).into(),
                            position: Some(percentage(blur_solid_stop).into()),
                        },
                        ColorStop {
                            color: transparent_black().into(),
                            position: Some(percentage(1.0).into()),
                        },
                    ],
                ),
        )
    });
    let tint_layer = view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::None)
        .style_with(move |s| {
            let p = st_tint.palette.get();
            let base = if use_island { p.island } else { p.ground };
            let frosted = blur
                && st_tint.glass_on.get()
                && current_glass_platform() != GlassPlatform::Opaque;
            let (a0, a1) = match (side, frosted, use_island) {
                (EdgeSide::Top, true, _) => (0.58, 0.28),
                (EdgeSide::Bottom, true, _) => (0.72, 0.34),
                (EdgeSide::Top, false, true) => (0.95, 0.70),
                (EdgeSide::Top, false, false) => (0.92, 0.64),
                (EdgeSide::Bottom, false, _) => (0.88, 0.56),
            };
            s.bg_linear(angle)
                .gradient_from(with_alpha(base, a0))
                .gradient_via(with_alpha(base, a1))
                .gradient_to(with_alpha(base, 0.0))
                .gradient_from_position(percentage(0.0))
                .gradient_via_position(percentage(0.50))
                .gradient_to_position(percentage(1.0))
        });

    let mut shell = view()
        .absolute()
        .left_0()
        .right_0()
        .pointer_events(PointerEvents::None)
        .h(move || px(height_fn().max(0.0)))
        .opacity(move || if visible() { 1.0_f32 } else { 0.0_f32 })
        .child(blur_layer)
        .child(tint_layer);
    shell = match side {
        EdgeSide::Top => shell.top_0(),
        EdgeSide::Bottom => shell.bottom_0(),
    };
    shell
}

pub fn box_shadow(
    x: f32,
    y: f32,
    blur: f32,
    spread: f32,
    color: Hsla,
    inset: bool,
) -> BoxShadow {
    BoxShadow {
        offset_x: px(x),
        offset_y: px(y),
        blur: px(blur),
        spread: px(spread),
        color: color.into(),
        inset,
    }
}

/// Palette-derived tint for GlassSurface borders / glows.
#[derive(Debug, Clone, Copy)]
pub enum Tint {
    None,
    Blocked(f32),
    Primary(f32),
    Custom(Hsla),
    PrimaryShade { dark: f32, light: f32 },
}

impl Tint {
    pub fn resolve(self, p: &Palette) -> Option<Hsla> {
        match self {
            Tint::None => None,
            Tint::Blocked(alpha) => Some(with_alpha(p.blocked, alpha)),
            Tint::Primary(alpha) => Some(with_alpha(p.primary, alpha)),
            Tint::Custom(color) => Some(color),
            Tint::PrimaryShade { dark, light } => {
                Some(with_alpha(p.primary, if p.dark { dark } else { light }))
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum GlassFill {
    Auto,
    Trough,
    PrimaryShade { dark: f32, light: f32 },
}

/// Starting tint for a native glass surface, from the NSH Liquid Glass design
/// guide table (`AGENTS.md` §4). The color is carried by `glassTintColor`,
/// never by a `backgroundColor` drawn over the material.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GlassTint {
    /// Menus, notifications and small floating chrome: white 0.34 light /
    /// dark surface 0.42.
    Auto,
    /// Composer or toolbar with muted text: white 0.32 (0.50 typing) light /
    /// 0.58 (0.64 typing) dark.
    Composer { typing: bool },
    /// Secondary button: white 0.56 light / white 0.08 dark.
    Secondary,
    /// Recessed trough behind a glass thumb.
    Trough,
    /// Row-heavy surfaces (sheets, drawers, terminal key strips): ~0.8 wash
    /// over blur so rows stay readable.
    Wash,
    /// The one main action on a surface (black glass, white in dark): 0.88.
    PrimaryAction,
    /// Colored button with text in the same color.
    Colored { dark: f32, light: f32 },
}

impl GlassTint {
    pub fn resolve(self, p: &Palette) -> Hsla {
        match self {
            GlassTint::Auto => {
                if p.dark {
                    rgba_u8(14, 18, 24, 0.42)
                } else {
                    white_a(0.34)
                }
            }
            GlassTint::Composer { typing } => {
                if p.dark {
                    rgba_u8(14, 18, 24, if typing { 0.64 } else { 0.58 })
                } else {
                    white_a(if typing { 0.50 } else { 0.32 })
                }
            }
            GlassTint::Secondary => {
                if p.dark {
                    white_a(0.08)
                } else {
                    white_a(0.56)
                }
            }
            GlassTint::Trough => {
                if p.dark {
                    white_a(0.08)
                } else {
                    rgba_u8(120, 120, 128, 0.16)
                }
            }
            GlassTint::Wash => {
                if p.dark {
                    rgba_u8(18, 22, 29, 0.78)
                } else {
                    white_a(0.78)
                }
            }
            GlassTint::PrimaryAction => {
                if p.dark {
                    white_a(0.88)
                } else {
                    rgba_u8(0, 0, 0, 0.88)
                }
            }
            GlassTint::Colored { dark, light } => {
                with_alpha(p.primary, if p.dark { dark } else { light })
            }
        }
    }
}

/// Options for [`glass_surface`].
pub struct GlassOpts {
    pub strong: bool,
    pub interactive: bool,
    pub radius: f32,
    pub top_only: bool,
    pub right_only: bool,
    pub left_only: bool,
    pub rim: Tint,
    pub glow: Tint,
    pub fill: GlassFill,
    pub frosted: Option<Box<dyn Fn() -> bool>>,
    pub tint: Option<Box<dyn Fn() -> GlassTint>>,
}

impl GlassOpts {
    pub fn new(radius: f32) -> Self {
        Self {
            strong: false,
            interactive: false,
            radius,
            top_only: false,
            right_only: false,
            left_only: false,
            rim: Tint::None,
            glow: Tint::None,
            fill: GlassFill::Auto,
            frosted: None,
            tint: None,
        }
    }

    pub fn strong(mut self) -> Self {
        self.strong = true;
        self
    }

    pub fn interactive(mut self) -> Self {
        self.interactive = true;
        self
    }

    pub fn top_only(mut self) -> Self {
        self.top_only = true;
        self
    }

    pub fn right_only(mut self) -> Self {
        self.right_only = true;
        self
    }

    pub fn left_only(mut self) -> Self {
        self.left_only = true;
        self
    }

    pub fn rim(mut self, rim: Tint) -> Self {
        self.rim = rim;
        self
    }

    pub fn glow(mut self, glow: Tint) -> Self {
        self.glow = glow;
        self
    }

    pub fn fill(mut self, fill: GlassFill) -> Self {
        self.fill = fill;
        self
    }

    pub fn frosted(mut self, f: impl Fn() -> bool + 'static) -> Self {
        self.frosted = Some(Box::new(f));
        self
    }

    /// Sets a fixed `glassTintColor` source for the material.
    pub fn tint(mut self, tint: GlassTint) -> Self {
        self.tint = Some(Box::new(move || tint));
        self
    }

    /// Sets a reactive `glassTintColor` source for the material.
    pub fn tint_with(mut self, f: impl Fn() -> GlassTint + 'static) -> Self {
        self.tint = Some(Box::new(f));
        self
    }
}

/// Liquid Glass surface following the NSH design guide (`AGENTS.md` §4):
///
/// * Liquid platforms (iOS/macOS 26+, Android 13+) draw `glassEffect` with a
///   transparent background and `glassTintColor`; Android 12 and older Apple
///   systems fall back to `backdropFilter` blur with a fill ≤ 0.8; platforms
///   that blur nothing (Android < 12, Linux) use an opaque fill.
/// * `backdropFilter` is always kept next to `glassEffect` as the fallback.
/// * The surface draws its own edge: one 0.5px hairline plus one soft
///   `0 6px 20px` shadow (light ~0.10 / dark ~0.42); the dark-mode light line
///   is `inset` so the glass never refracts it into bright smears.
pub fn glass_surface(state: &AppState, opts: GlassOpts, content: impl IntoElement) -> View {
    let st = state.clone();
    let strong = opts.strong;
    let interactive = opts.interactive;
    let radius = opts.radius;
    let top_only = opts.top_only;
    let right_only = opts.right_only;
    let left_only = opts.left_only;
    let rim = opts.rim;
    let glow = opts.glow;
    let fill_override = opts.fill;
    let frosted = opts.frosted;
    let tint_fn = opts.tint;

    view()
        .border_curve(if radius >= crate::theme::radius::FULL {
            BorderCurve::Circular
        } else {
            BorderCurve::Continuous
        })
        .style_with(move |s| {
            let p = st.palette.get();
            let glass = st.glass_on.get();
            let is_frosted = frosted.as_ref().map_or(glass, |f| f());
            let platform = current_glass_platform();
            let android = is_android();
            let op = (st.glass_opacity.get() / 100.0).clamp(0.2, 0.96);
            let blur = st.glass_blur_px.get().round().max(0.0);
            let strong_blur = if blur == 0.0 {
                0.0
            } else {
                (blur + 4.0).min(48.0)
            };
            let effective_blur = if strong { strong_blur } else { blur };

            // Liquid glass only exists on iOS/macOS 26+ and Android 13+; every
            // glass surface uses it when the material is active.
            let use_native_glass = glass && is_frosted && platform == GlassPlatform::Liquid;
            // Blur fallback for older Apple systems and Android 12 (API 31–32).
            let allow_blur = glass && is_frosted && platform != GlassPlatform::Opaque;

            let tint = tint_fn.as_ref().map(|f| f()).unwrap_or(match fill_override {
                GlassFill::PrimaryShade { dark, light } => GlassTint::Colored { dark, light },
                GlassFill::Trough => GlassTint::Trough,
                GlassFill::Auto => GlassTint::Auto,
            });

            // Fallback fills: blur keeps a translucent wash capped at 0.8
            // (above that the glass turns into a flat color); platforms that
            // blur nothing get an opaque surface, never a 50% wash.
            let blur_fill_alpha = (op + 0.08).clamp(0.62, 0.78);
            let fill = match fill_override {
                GlassFill::PrimaryShade { dark, light } => {
                    with_alpha(p.primary, if p.dark { dark } else { light })
                }
                GlassFill::Trough => {
                    if platform == GlassPlatform::Opaque {
                        p.solid_card
                    } else if p.dark {
                        rgba_u8(36, 36, 42, 0.52)
                    } else {
                        rgba_u8(224, 230, 240, 0.44)
                    }
                }
                GlassFill::Auto => match platform {
                    GlassPlatform::Opaque => {
                        if strong { p.solid_popover } else { p.solid_card }
                    }
                    _ if glass => {
                        if p.dark {
                            rgba_u8(18, 22, 29, blur_fill_alpha)
                        } else {
                            rgba_u8(255, 255, 255, blur_fill_alpha)
                        }
                    }
                    _ => {
                        if strong { p.solid_popover } else { p.solid_card }
                    }
                },
            };

            let sheen_on = allow_blur && !use_native_glass && !android;
            let rim_color = rim.resolve(&p).unwrap_or(if p.dark {
                p.glass_border
            } else if android && !is_frosted {
                black_a(0.08)
            } else {
                p.glass_border
            });
            let glow_color = glow.resolve(&p);

            let mut out = s;
            if top_only {
                out = out
                    .rounded_tl(px(radius))
                    .rounded_tr(px(radius))
                    .rounded_bl(px(0.0))
                    .rounded_br(px(0.0));
                if !use_native_glass {
                    out = out.border_1().border_b(px(0.0));
                }
            } else if right_only {
                out = out
                    .rounded_tr(px(radius))
                    .rounded_br(px(radius))
                    .rounded_tl(px(0.0))
                    .rounded_bl(px(0.0));
                if !use_native_glass {
                    out = out.border_1().border_l(px(0.0));
                }
            } else if left_only {
                out = out
                    .rounded_tl(px(radius))
                    .rounded_bl(px(radius))
                    .rounded_tr(px(0.0))
                    .rounded_br(px(0.0));
                if !use_native_glass {
                    out = out.border_1().border_r(px(0.0));
                }
            } else {
                out = out.rounded(px(radius));
                if !use_native_glass {
                    out = out.border_1();
                }
            }
            if use_native_glass {
                // Transparent background: a fill drawn over the material would
                // flatten it. The color lives in `glassTintColor`.
                out = out.bg(transparent_black()).border(px(0.0));
            } else {
                out = out.bg(fill).border_color(rim_color);
            }

            if sheen_on {
                let (from, to) = if p.dark {
                    (white_a(0.10), white_a(0.03))
                } else {
                    (white_a(0.58), white_a(0.18))
                };
                out = out
                    .bg_linear(deg(155.0))
                    .gradient_from(from)
                    .gradient_to(to);
            }

            let soft_shadow = if let Some(g) = glow_color {
                box_shadow(0.0, 6.0, 20.0, 0.0, g, false)
            } else {
                box_shadow(
                    0.0,
                    6.0,
                    20.0,
                    0.0,
                    if p.dark { black_a(0.42) } else { black_a(0.10) },
                    false,
                )
            };
            let layers: Vec<BoxShadow> = if use_native_glass {
                // The Android material draws its own rim and inner highlight;
                // Apple's material has no edge, so draw the hairline there.
                let mut layers = Vec::new();
                if !android {
                    if p.dark {
                        layers.push(box_shadow(0.0, 0.0, 0.0, 0.5, white_a(0.14), true));
                    } else {
                        layers.push(box_shadow(0.0, 0.0, 0.0, 0.5, black_a(0.16), false));
                    }
                }
                layers.push(soft_shadow);
                layers
            } else if allow_blur {
                // Blur fallback: one hairline + one soft shadow; the dark-mode
                // light line stays inset.
                let mut layers = Vec::new();
                if p.dark {
                    layers.push(box_shadow(0.0, 0.0, 0.0, 0.5, white_a(0.14), true));
                } else {
                    layers.push(box_shadow(0.0, 0.0, 0.0, 0.5, black_a(0.16), false));
                }
                layers.push(soft_shadow);
                layers
            } else if glass && is_frosted {
                // Opaque platforms: just a hairline so surfaces stay crisp.
                if p.dark {
                    vec![box_shadow(0.0, 0.0, 0.0, 0.5, white_a(0.14), true)]
                } else {
                    vec![box_shadow(0.0, 0.0, 0.0, 0.5, black_a(0.16), false)]
                }
            } else {
                Vec::new()
            };
            if !layers.is_empty() {
                out = out.shadow(layers);
            }

            if use_native_glass {
                out = out
                    .glass_effect(Glass {
                        effect: GlassEffect::Regular,
                        interactive,
                    })
                    .glass_tint_color(Some(AdaptiveColor::from(tint.resolve(&p))));
            }
            if allow_blur && effective_blur > 0.0 {
                // Kept alongside `glassEffect` as the fallback older systems
                // draw (Android 12, iOS/macOS < 26).
                out = out
                    .backdrop_blur(px(effective_blur))
                    .backdrop_saturate(1.6);
            }
            out
        })
        .child(content)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardRim {
    Default,
    Blocked,
    Primary,
    Working,
}

/// Apple iOS 26 HIG content-layer surface: crisp solid grouped card (never
/// Liquid Glass, keeping text contrast high and navigation glass distinct).
pub fn content_card(state: &AppState, rim: CardRim, content: impl IntoElement) -> View {
    let st = state.clone();
    view()
        .rounded(px(radius::CARD))
        .border_curve(BorderCurve::Continuous)
        .border_1()
        .style_with(move |s| {
            let p = st.palette.get();
            let border = match rim {
                CardRim::Default => {
                    if p.dark {
                        p.separator
                    } else {
                        black_a(0.06)
                    }
                }
                CardRim::Blocked => with_alpha(p.blocked, 0.36),
                CardRim::Primary => with_alpha(p.primary, 0.44),
                CardRim::Working => with_alpha(p.working, 0.34),
            };
            s.bg(p.solid_card).border_color(border)
        })
        .child(content)
}

/// Press feedback (scale + opacity) using the Liquid Glass hover timing and
/// the shared ease-out curve, disabled when motion is off / reduced.
pub fn press_fx(el: View, state: &AppState, scale: f32, opacity: f32) -> View {
    let mode = state.motion_mode;
    el.transition()
        .duration(move || scaled_ms(mode.get(), HOVER_MS))
        .ease_bezier(0.22, 1.0, 0.36, 1.0)
        .active(move |s| s.scale(scale).opacity(opacity))
}

pub fn project_badge(label: &str, color: Hsla) -> View {
    view()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .min_w(px(22.0))
        .px(px(5.0))
        .h(px(18.0))
        .rounded(px(5.0))
        .border_1()
        .bg(with_alpha(color, 0.16))
        .border_color(with_alpha(color, 0.34))
        .child(
            text(label.to_owned())
                .font_family(FONT_MONO)
                .font_weight(FontWeight::BOLD)
                .text_size(px(10.0))
                .text_color(color)
                .letter_spacing(px(0.2)),
        )
}

pub fn badge_color_from_hex(hex: &str) -> Hsla {
    crate::theme::parse_hex_color(hex)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillTone {
    Neutral,
    Primary,
    Amber,
    Green,
    Danger,
}

pub fn action_pill(
    state: &AppState,
    label: impl Into<String>,
    tone: PillTone,
    compact: bool,
    active: bool,
    on_press: impl Fn() + 'static,
) -> View {
    let label: String = label.into();
    let st = state.clone();
    let st_style = state.clone();
    let height = if compact { 28.0 } else { 32.0 };
    let px_h = if compact { 10.0 } else { 13.0 };
    let font_size = if compact { 12.0 } else { 12.5 };

    let root = view()
        .role(AccessibilityRole::Button)
        .label(label.clone())
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .h(px(height))
        .pl(px(px_h))
        .pr(px(px_h))
        .rounded_full()
        .border_1()
        .style_with(move |s| {
            let p = st_style.palette.get();
            let (bg, border, _) = pill_tone_colors(&p, tone, active);
            s.bg(bg).border_color(border)
        })
        .child(
            text(label.clone())
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(font_size))
                .text_color(move || {
                    let p = st.palette.get();
                    pill_tone_colors(&p, tone, active).2
                }),
        );
    let mode = state.motion_mode;
    root.on_press(move || on_press())
        .transition()
        .duration(move || scaled_ms(mode.get(), HOVER_MS))
        .ease_bezier(0.22, 1.0, 0.36, 1.0)
        .active(|s| s.scale(0.94).opacity(0.88))
}

pub fn action_pill_icon(
    state: &AppState,
    label: impl Into<String>,
    icon_name: icons::IconName,
    trailing: bool,
    tone: PillTone,
    compact: bool,
    active: bool,
    on_press: impl Fn() + 'static,
) -> View {
    let label: String = label.into();
    let st_style = state.clone();
    let st_text = state.clone();
    let st_icon = state.clone();
    let height = if compact { 28.0 } else { 32.0 };
    let px_h = if compact { 10.0 } else { 13.0 };
    let font_size = if compact { 12.0 } else { 12.5 };
    let icon_size = if compact { 12.5 } else { 13.5 };

    let icon_el = icons::icon(icon_name, icon_size, move || {
        let p = st_icon.palette.get();
        pill_tone_colors(&p, tone, active).2
    });
    let text_el = text(label.clone())
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(font_size))
        .text_color(move || {
            let p = st_text.palette.get();
            pill_tone_colors(&p, tone, active).2
        });

    let mut root = view()
        .role(AccessibilityRole::Button)
        .label(label)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .flex_shrink_0()
        .h(px(height))
        .pl(px(px_h))
        .pr(px(px_h))
        .rounded_full()
        .border_1()
        .style_with(move |s| {
            let p = st_style.palette.get();
            let (bg, border, _) = pill_tone_colors(&p, tone, active);
            s.bg(bg).border_color(border)
        });
    root = if trailing {
        root.child(text_el).child(icon_el)
    } else {
        root.child(icon_el).child(text_el)
    };
    let mode = state.motion_mode;
    root.on_press(move || on_press())
        .transition()
        .duration(move || scaled_ms(mode.get(), HOVER_MS))
        .ease_bezier(0.22, 1.0, 0.36, 1.0)
        .active(|s| s.scale(0.94).opacity(0.88))
}

fn pill_tone_colors(p: &Palette, tone: PillTone, active: bool) -> (Hsla, Hsla, Hsla) {
    match tone {
        PillTone::Primary => (
            with_alpha(p.primary, if p.dark { 0.22 } else { 0.14 }),
            with_alpha(p.primary, 0.45),
            if active {
                if p.dark { rgba_u8(232, 242, 255, 1.0) } else { p.primary }
            } else {
                p.foreground
            },
        ),
        PillTone::Amber => (
            with_alpha(p.blocked, if p.dark { 0.20 } else { 0.13 }),
            with_alpha(p.blocked, 0.45),
            p.blocked,
        ),
        PillTone::Green => (
            with_alpha(p.done, if p.dark { 0.18 } else { 0.12 }),
            with_alpha(p.done, 0.42),
            p.done,
        ),
        PillTone::Danger => (
            with_alpha(p.error, if p.dark { 0.18 } else { 0.11 }),
            with_alpha(p.error, 0.38),
            p.error,
        ),
        PillTone::Neutral => (
            if p.dark {
                white_a(0.07)
            } else {
                white_a(0.72)
            },
            p.glass_border,
            p.fg_secondary,
        ),
    }
}

pub fn section_header(state: &AppState, label_key: &'static str) -> View {
    let st = state.clone();
    let st_t = state.clone();
    view()
        .px(px(4.0))
        .pt(px(2.0))
        .child(
            text(move || st_t.t(label_key))
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(11.5))
                .letter_spacing(px(0.3))
                .text_color(move || st.palette.get().fg_muted),
        )
}

/// A bottom sheet with a fading scrim and a spring-sliding glass panel.
/// `progress` is animated by the caller's effect (0 closed … 1 open).
pub fn bottom_sheet(
    state: &AppState,
    open: Signal<bool>,
    progress: AnimatedValue,
    title: &'static str,
    content: impl IntoElement,
) -> View {
    bottom_sheet_sized(state, open, progress, title, 0.78, content)
}

/// Bottom sheet with a reactive title closure (supports live locale switching).
pub fn bottom_sheet_dyn(
    state: &AppState,
    open: Signal<bool>,
    progress: AnimatedValue,
    title: impl Fn() -> &'static str + 'static,
    content: impl IntoElement,
) -> View {
    bottom_sheet_sized_dyn(state, open, progress, title, 0.78, content)
}

/// Bottom sheet with an explicit viewport-height fraction so nested scroll
/// containers never collapse to zero height on Android flexbox.
pub fn bottom_sheet_sized(
    state: &AppState,
    open: Signal<bool>,
    progress: AnimatedValue,
    title: &'static str,
    height_frac: f32,
    content: impl IntoElement,
) -> View {
    bottom_sheet_sized_dyn(state, open, progress, move || title, height_frac, content)
}

/// Reactive-title variant of [`bottom_sheet_sized`].
pub fn bottom_sheet_sized_dyn(
    state: &AppState,
    open: Signal<bool>,
    progress: AnimatedValue,
    title: impl Fn() -> &'static str + 'static,
    height_frac: f32,
    content: impl IntoElement,
) -> View {
    let st_scrim = state.clone();
    let st_blur = state.clone();
    let close_scrim = {
        let open = open;
        move || open.set(false)
    };
    let close_button = {
        let open = open;
        move || open.set(false)
    };
    let st_pointer = state.clone();

    let scrim = view()
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .top(px(0.0))
        .bottom(px(0.0))
        .bg(move || st_scrim.palette.get().scrim)
        .bind_opacity(&progress)
        .style_with(move |s| {
            let blur = st_blur.glass_blur_px.get();
            if open.get() && blur > 0.0 {
                let raduis = (blur * 0.28).round().max(2.0);
                s.backdrop_blur(px(raduis))
            } else {
                s
            }
        })
        .on_press(move || close_scrim());

    let st_grab = state.clone();
    let st_title = state.clone();
    let st_close = state.clone();
    let st_close_active = state.clone();
    let st_close_lbl = state.clone();
    let close_press = {
        let open = open;
        move || open.set(false)
    };
    let st_drag_rel = state.clone();
    let st_drag_term = state.clone();
    let progress_move = progress.clone();
    let progress_rel = progress.clone();
    let progress_term = progress.clone();
    let open_rel = open;

    // Pull-down drag handle: the grabber + title row drags the whole sheet
    // 1:1 with the finger; content below keeps vertical scrolling.
    let drag_header = view()
        .flex_col()
        .claim_touches(TouchClaim::on_pan(
            PanActivation::vertical(px(10.0), px(12.0)).direction(PanDirection::Down),
        ))
        .on_responder_move(move |e: &ResponderEvent| {
            let dy = e.gesture.delta.y.0.max(0.0);
            progress_move.set((1.0 - dy / 820.0).clamp(0.0, 1.0));
        })
        .on_responder_release(move |e: &ResponderEvent| {
            let dy = e.gesture.delta.y.0;
            let vy = e.gesture.vy;
            let mode = st_drag_rel.motion_mode.get_untracked();
            if dy > 90.0 || vy > 500.0 {
                open_rel.set(false);
            } else if motion_enabled(mode) {
                let _ = progress_rel.spring(1.0, spring_for(mode, "liquid"));
            } else {
                progress_rel.set(1.0);
            }
        })
        .on_responder_terminate(move |_: &ResponderEvent| {
            let mode = st_drag_term.motion_mode.get_untracked();
            if motion_enabled(mode) {
                let _ = progress_term.spring(1.0, spring_for(mode, "liquid"));
            } else {
                progress_term.set(1.0);
            }
        })
        .child(
            view().items_center().pt(px(10.0)).pb(px(4.0)).child(
                view()
                    .w(px(38.0))
                    .h(px(4.0))
                    .rounded_full()
                    .bg(move || {
                        let p = st_grab.palette.get();
                        if p.dark {
                            white_a(0.32)
                        } else {
                            rgba_u8(15, 23, 42, 0.18)
                        }
                    }),
            ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(20.0))
                .pb(px(12.0))
                .pt(px(4.0))
                .child(
                    text(title)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(17.0))
                        .text_color(move || st_title.palette.get().foreground),
                )
                .child(
                    press_fx(
                        view()
                            .role(AccessibilityRole::Button)
                            .label(move || st_close_lbl.t("common.close"))
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .w(px(30.0))
                            .h(px(30.0))
                            .border_1()
                            .style_with(move |s| {
                                let p = st_close.palette.get();
                                let bg = if p.dark {
                                    white_a(0.10)
                                } else {
                                    rgba_u8(15, 23, 42, 0.06)
                                };
                                s.bg(bg).border_color(p.glass_border)
                            })
                            .on_press(move || close_press())
                            .child(icons::icon(icons::IconName::Close, 15.0, move || {
                                st_close_active.palette.get().fg_secondary
                            })),
                        state,
                        0.9,
                        1.0,
                    ),
                ),
        );

    // Soft solid-fade backing strip strictly over Android's 3-button nav bar
    // (>= 32pt bottom inset) so scrolled sheet toggles never visually collide
    // with the system triangle / circle / square buttons.
    let st_nav_bg = state.clone();
    let st_nav_vis = state.clone();
    let nav_guard = dynamic(move || {
        let sb = safe_area().bottom.0;
        if sb < 32.0 {
            return None;
        }
        let st_c = st_nav_bg.clone();
        let _ = &st_nav_vis;
        Some(
            view()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(sb + 12.0))
                .z_index(5)
                .pointer_events(PointerEvents::None)
                .style_with(move |s| {
                    let p = st_c.palette.get();
                    s.bg_linear(deg(180.0))
                        .gradient_from(with_alpha(p.ground, 0.0))
                        .gradient_via(with_alpha(p.ground, 0.88))
                        .gradient_to(with_alpha(p.ground, 0.98))
                        .gradient_from_position(percentage(0.0))
                        .gradient_via_position(percentage(0.28))
                        .gradient_to_position(percentage(1.0))
                }),
        )
    });

    let panel_content = view()
        .flex_1()
        .min_h(px(0.0))
        .relative()
        .flex_col()
        .child(drag_header)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .scrollbar(false)
                .keyboard_taps(KeyboardTaps::Handled)
                .child(
                    view()
                        .px(px(20.0))
                        .gap(px(14.0))
                        .pb(move || px((safe_area().bottom.0 + 20.0).max(28.0)))
                        .child(content),
                ),
        )
        .child(nav_guard);

    let sheet = glass_surface(
        state,
        GlassOpts::new(radius::SHEET)
            .strong()
            .top_only()
            .tint(GlassTint::Wash)
            .frosted(move || open.get()),
        panel_content,
    )
    .flex_1()
    .min_h(px(0.0))
    .flex_col()
    .overflow_hidden();

    let panel = view()
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .bottom(px(0.0))
        // Gate keyboard subscriptions on `open.get()` so the 9 closed root
        // sheets never re-layout or trigger keyboard animations when the user
        // opens the IME in Chat / Terminal.
        .mb(move || {
            if open.get() {
                px(crate::theme::keyboard_lift(
                    keyboard_height().0,
                    safe_area().bottom.0,
                ))
            } else {
                px(0.0)
            }
        })
        .z_index(2)
        .h(move || {
            let kb = if open.get() {
                crate::theme::keyboard_lift(keyboard_height().0, safe_area().bottom.0)
            } else {
                0.0
            };
            let visible = (window().height.0 - kb).max(240.0);
            px((visible * height_frac).clamp(240.0, 740.0))
        })
        .max_h(relative(0.88))
        .flex_col()
        .bind_translate_y(&progress.interpolate(&[0.0, 1.0], &[820.0, 0.0]))
        .bind_opacity(&progress.interpolate(&[0.0, 1.0], &[0.85, 1.0]))
        .child(sheet);

    let _ = close_button;
    view()
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .top(px(0.0))
        .bottom(px(0.0))
        .z_index(50)
        .justify_end()
        .pointer_events(move || {
            if st_pointer_open(&st_pointer, open) {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .child(scrim)
        .child(panel)
}

/// A centered confirmation dialog with a fading scrim and spring pop-in.
/// `progress` is animated by the caller's effect (0 closed … 1 open).
pub fn confirm_dialog(
    state: &AppState,
    open: Signal<bool>,
    progress: AnimatedValue,
    title: &'static str,
    message: impl Into<String>,
    confirm_label: &'static str,
    cancel_label: &'static str,
    confirm_tone: PillTone,
    on_confirm: impl Fn() + 'static,
) -> View {
    let message: String = message.into();
    confirm_dialog_dyn(
        state,
        open,
        progress,
        move || title,
        move || message.clone(),
        move || confirm_label,
        move || cancel_label,
        confirm_tone,
        on_confirm,
    )
}

/// Reactive-copy variant of [`confirm_dialog`] for live locale switching.
pub fn confirm_dialog_dyn(
    state: &AppState,
    open: Signal<bool>,
    progress: AnimatedValue,
    title: impl Fn() -> &'static str + 'static,
    message: impl Fn() -> String + 'static,
    confirm_label: impl Fn() -> &'static str + 'static,
    cancel_label: impl Fn() -> &'static str + 'static,
    confirm_tone: PillTone,
    on_confirm: impl Fn() + 'static,
) -> View {
    let st_scrim = state.clone();
    let st_blur = state.clone();
    let st_badge_bg = state.clone();
    let st_badge_text = state.clone();
    let st_title = state.clone();
    let st_msg = state.clone();
    let st_cancel_bg = state.clone();
    let st_cancel_txt = state.clone();
    let st_confirm_bg = state.clone();
    let st_confirm_txt = state.clone();

    let scrim = view()
        .absolute()
        .inset_0()
        .bg(move || st_scrim.palette.get().scrim)
        .bind_opacity(&progress)
        .style_with(move |s| {
            let blur = st_blur.glass_blur_px.get();
            if open.get() && blur > 0.0 {
                let raduis = (blur * 0.28).round().max(2.0);
                s.backdrop_blur(px(raduis))
            } else {
                s
            }
        })
        .on_press(move || open.set(false));

    let badge = view()
        .w(px(34.0))
        .h(px(34.0))
        .rounded_full()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .border_1()
        .style_with(move |s| {
            let p = st_badge_bg.palette.get();
            s.bg(with_alpha(p.error, 0.14))
                .border_color(with_alpha(p.error, 0.36))
        })
        .child(icons::icon(icons::IconName::Alert, 17.0, move || {
            st_badge_text.palette.get().error
        }));

    let confirm_press = move || {
        open.set(false);
        on_confirm();
    };

    let cancel_btn = press_fx(
        view()
            .role(AccessibilityRole::Button)
            .flex_row()
            .items_center()
            .justify_center()
            .h(px(32.0))
            .px(px(13.0))
            .rounded_full()
            .border_1()
            .style_with(move |s| {
                let p = st_cancel_bg.palette.get();
                let (bg, border, _) = pill_tone_colors(&p, PillTone::Neutral, false);
                s.bg(bg).border_color(border)
            })
            .on_press(move || open.set(false))
            .child(
                text(cancel_label)
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(12.5))
                    .text_color(move || {
                        let p = st_cancel_txt.palette.get();
                        pill_tone_colors(&p, PillTone::Neutral, false).2
                    }),
            ),
        state,
        0.94,
        0.88,
    );

    let confirm_btn = press_fx(
        view()
            .role(AccessibilityRole::Button)
            .flex_row()
            .items_center()
            .justify_center()
            .h(px(32.0))
            .px(px(13.0))
            .rounded_full()
            .border_1()
            .style_with(move |s| {
                let p = st_confirm_bg.palette.get();
                let (bg, border, _) = pill_tone_colors(&p, confirm_tone, false);
                s.bg(bg).border_color(border)
            })
            .on_press(confirm_press)
            .child(
                text(confirm_label)
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(12.5))
                    .text_color(move || {
                        let p = st_confirm_txt.palette.get();
                        pill_tone_colors(&p, confirm_tone, false).2
                    }),
            ),
        state,
        0.94,
        0.88,
    );

    let panel_content = view()
        .p(px(18.0))
        .gap(px(14.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(badge)
                .child(
                    view().flex_1().child(
                        text(title)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(16.0))
                            .text_color(move || st_title.palette.get().foreground),
                    ),
                ),
        )
        .child(
            text(message)
                .text_size(px(12.5))
                .line_height(px(18.0))
                .text_color(move || st_msg.palette.get().fg_secondary),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(view().flex_1().child(cancel_btn))
                .child(view().flex_1().child(confirm_btn)),
        );

    let panel = view()
        .w(relative(0.86))
        .max_w(px(360.0))
        .bind_opacity(&progress)
        .bind_scale(&progress.interpolate(&[0.0, 1.0], &[0.92, 1.0]))
        .bind_translate_y(&progress.interpolate(&[0.0, 1.0], &[10.0, 0.0]))
        .child(
            glass_surface(
                state,
                GlassOpts::new(radius::CARD)
                    .strong()
                    .frosted(move || open.get()),
                panel_content,
            ),
        );

    view()
        .absolute()
        .inset_0()
        .z_index(70)
        .items_center()
        .justify_center()
        .pointer_events(move || {
            if open.get() {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .child(scrim)
        .child(panel)
}

fn st_pointer_open(_st: &AppState, open: Signal<bool>) -> bool {
    open.get()
}

/// Tablet breakpoint (width >= 700pt).
pub fn is_tablet() -> bool {
    window().width.0 >= 700.0
}

/// Whether any overlay (drawer / add-host / settings / commit sheet) is open.
/// Overlays own the single live blur surface while visible.
pub fn overlay_open(state: &AppState) -> bool {
    state.drawer_open.get()
        || state.detail_drawer_open.get()
        || state.add_host_open.get()
        || state.rename_host_open.get()
        || state.tab_action_open.get()
        || state.new_session_open.get()
        || state.new_session_dir_picker_open.get()
        || state.settings_open.get()
        || state.update_sheet_open.get()
        || state.machine_action_open.get()
        || state.image_viewer_open.get()
        || state.regen_key_confirm_open.get()
        || state.model_switch_open.get()
        || state.context_sheet_open.get()
        || state.commit_open.get()
        || state.terminal_compose_open.get()
}

/// Reusable spring-driven expand/collapse reveal for sheets and drawers.
/// Keeps content mounted through its collapse spring, triggers `animate_layout`
/// on the exact mount/unmount frame, and returns `progress` (`0.0..=1.0`) for
/// lockstep chevron rotation.
pub fn collapsible_section(
    state: &AppState,
    initial: bool,
    is_open: impl Fn() -> bool + 'static,
    render_body: impl Fn() -> View + 'static,
) -> (AnimatedValue, AnyElement) {
    let progress = animated_value(if initial { 1.0 } else { 0.0 });
    let mounted = signal(initial);
    {
        let st = state.clone();
        let p = progress.clone();
        let m = mounted;
        let seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
        let initialized = std::rc::Rc::new(std::cell::Cell::new(false));
        effect(move || {
            let open = is_open();
            if !initialized.replace(true) {
                return;
            }
            let mode = st.motion_mode.get_untracked();
            let anim = motion_enabled(mode);
            let g = seq.get().wrapping_add(1);
            seq.set(g);
            let seq_ref = seq.clone();
            let p_run = p.clone();
            let st_layout = st.clone();
            spawn(async move {
                if seq_ref.get() != g {
                    return;
                }
                if open {
                    let was = m.get_untracked();
                    if !was {
                        if anim && st_layout.runtime_available {
                            animate_layout(nsh_core::LayoutAnimation {
                                create: None,
                                update: Some(nsh_core::LayoutTransition::spring(
                                    crate::theme::spring_for(mode, "liquid"),
                                )),
                                delete: None,
                            });
                        }
                        m.set(true);
                    }
                    if anim {
                        if !was {
                            p_run.set(0.0);
                        }
                        let _ = p_run.spring(1.0, crate::theme::spring_for(mode, "liquid"));
                    } else {
                        p_run.set(1.0);
                    }
                } else if anim {
                    let _ = p_run.spring(0.0, crate::theme::spring_for(mode, "snappy"));
                    timer(std::time::Duration::from_millis(160)).await;
                    if seq_ref.get() == g {
                        if st_layout.runtime_available
                            && motion_enabled(st_layout.motion_mode.get_untracked())
                        {
                            animate_layout(nsh_core::LayoutAnimation {
                                create: None,
                                update: Some(nsh_core::LayoutTransition::spring(
                                    crate::theme::spring_for(
                                        st_layout.motion_mode.get_untracked(),
                                        "gentle",
                                    ),
                                )),
                                delete: None,
                            });
                        }
                        m.set(false);
                    }
                } else {
                    p_run.set(0.0);
                    m.set(false);
                }
            });
        });
    }
    let progress_body = progress.clone();
    let body_el = dynamic(move || {
        if !mounted.get() {
            return None;
        }
        Some(
            view()
                .w(relative(1.0))
                .overflow_hidden()
                .bind_opacity(&progress_body)
                .bind_translate_y(&progress_body.interpolate(&[0.0, 1.0], &[-6.0, 0.0]))
                .child(render_body()),
        )
    })
    .into_element();
    (progress, body_el)
}

/// A frosted glass circle/pill button with press feedback.
pub fn glass_button(
    state: &AppState,
    label: &'static str,
    size: f32,
    on_press: impl Fn() + 'static,
    content: impl IntoElement,
) -> View {
    let st_frost = state.clone();
    glass_button_gated(
        state,
        label,
        size,
        move || !overlay_open(&st_frost),
        on_press,
        content,
    )
}

/// A frosted glass circle/pill button whose live material is gated by `frosted`
/// so hidden or off-screen buttons never hold active GPU blur surfaces.
pub fn glass_button_gated(
    state: &AppState,
    label: &'static str,
    size: f32,
    frosted: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
    content: impl IntoElement,
) -> View {
    let glass = glass_surface(
        state,
        GlassOpts::new(radius::FULL)
            .strong()
            .interactive()
            .tint(GlassTint::Secondary)
            .frosted(frosted),
        view()
            .items_center()
            .justify_center()
            .w(px(size))
            .h(px(size))
            .child(content),
    )
    .role(AccessibilityRole::Button)
    .label(label)
    .on_press(move || on_press());
    press_fx(glass, state, 0.92, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::get_palette;

    #[test]
    fn glass_tints_follow_the_design_guide_table() {
        let light = get_palette(false);
        let dark = get_palette(true);
        // Menus / notifications: white 0.34 light, dark surface 0.42.
        assert!((GlassTint::Auto.resolve(&light).a - 0.34).abs() < 1e-4);
        assert!((GlassTint::Auto.resolve(&dark).a - 0.42).abs() < 1e-4);
        // Composer: white 0.32 -> 0.50 while typing, 0.58 -> 0.64 in dark.
        assert!((GlassTint::Composer { typing: false }.resolve(&light).a - 0.32).abs() < 1e-4);
        assert!((GlassTint::Composer { typing: true }.resolve(&light).a - 0.50).abs() < 1e-4);
        assert!((GlassTint::Composer { typing: false }.resolve(&dark).a - 0.58).abs() < 1e-4);
        assert!((GlassTint::Composer { typing: true }.resolve(&dark).a - 0.64).abs() < 1e-4);
        // Secondary button: white 0.56 light / white 0.08 dark.
        assert!((GlassTint::Secondary.resolve(&light).a - 0.56).abs() < 1e-4);
        assert!((GlassTint::Secondary.resolve(&dark).a - 0.08).abs() < 1e-4);
        // Row-heavy wash stays at ~0.8; the single main action may reach 0.88.
        assert!(GlassTint::Wash.resolve(&light).a <= 0.8);
        assert!(GlassTint::Wash.resolve(&dark).a <= 0.8);
        assert!((GlassTint::PrimaryAction.resolve(&light).a - 0.88).abs() < 1e-4);
        assert!((GlassTint::PrimaryAction.resolve(&dark).a - 0.88).abs() < 1e-4);
        // Every non-main-action tint is at or below the 0.8 flat-color cap.
        for tint in [
            GlassTint::Auto,
            GlassTint::Composer { typing: true },
            GlassTint::Secondary,
            GlassTint::Trough,
            GlassTint::Wash,
        ] {
            assert!(tint.resolve(&light).a <= 0.8, "{tint:?} light");
            assert!(tint.resolve(&dark).a <= 0.8, "{tint:?} dark");
        }
    }
}
