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
    FONT_MONO, HOVER_MS, Palette, black_a, is_android, is_apple_glass_platform, motion_enabled,
    radius, rgba_u8, scaled_ms, spring_for, white_a, with_alpha,
};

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
    pub native_glass: bool,
    pub frosted: Option<Box<dyn Fn() -> bool>>,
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
            native_glass: false,
            frosted: None,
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

    pub fn native_glass(mut self) -> Self {
        self.native_glass = true;
        self
    }

    pub fn frosted(mut self, f: impl Fn() -> bool + 'static) -> Self {
        self.frosted = Some(Box::new(f));
        self
    }
}

/// Liquid Glass surface: a two-layer material that adapts to the theme, glass
/// opacity/blur settings and platform rules:
///
/// * iOS / macOS frosted surfaces use native `glassEffect` only (no backdrop
///   filter); Android uses lightweight `backdropFilter` only, and skips heavy
///   multi-layer shadows so animations stay at 120 FPS.
/// * Callers keep at most one frosted surface visible at a time.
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
    let native_glass = opts.native_glass;
    let frosted = opts.frosted;

    view()
        .border_curve(BorderCurve::Continuous)
        .style_with(move |s| {
            let p = st.palette.get();
            let glass = st.glass_on.get();
            let is_frosted = frosted.as_ref().is_some_and(|f| f());
            let android = is_android();
            let op = (st.glass_opacity.get() / 100.0).clamp(0.2, 0.96);
            let strong_op = (op + 0.14).min(0.96);
            let pill_op = if is_frosted {
                if strong { strong_op } else { op }
            } else if android {
                (op + 0.08).clamp(0.62, 0.78)
            } else {
                (strong_op + 0.08).min(0.96)
            };
            let blur = st.glass_blur_px.get().round().max(0.0);
            let strong_blur = if blur == 0.0 {
                0.0
            } else {
                (blur + 4.0).min(48.0)
            };
            let effective_blur = if strong { strong_blur } else { blur };

            let fill = match fill_override {
                GlassFill::PrimaryShade { dark, light } => {
                    with_alpha(p.primary, if p.dark { dark } else { light })
                }
                GlassFill::Trough => {
                    if glass {
                        if p.dark {
                            rgba_u8(36, 36, 42, 0.52)
                        } else {
                            rgba_u8(224, 230, 240, 0.44)
                        }
                    } else if p.dark {
                        rgba_u8(32, 32, 36, 0.92)
                    } else {
                        rgba_u8(232, 236, 242, 0.92)
                    }
                }
                GlassFill::Auto => {
                    if glass {
                        if p.dark {
                            rgba_u8(42, 42, 46, pill_op)
                        } else {
                            rgba_u8(255, 255, 255, pill_op)
                        }
                    } else if strong {
                        p.solid_popover
                    } else {
                        p.solid_card
                    }
                }
            };

            let android = is_android();
            let sheen_on = glass && (!android || is_frosted);
            let use_full_shadow = !android;

            let inner_rim = if p.dark { white_a(0.22) } else { white_a(0.96) };
            let rim_color = rim.resolve(&p).unwrap_or(if p.dark {
                p.glass_border
            } else if android && !is_frosted {
                black_a(0.08)
            } else {
                p.glass_border
            });
            let glow_color = glow.resolve(&p);

            let drop = if p.dark {
                if let Some(g) = glow_color {
                    vec![box_shadow(0.0, 8.0, 20.0, 0.0, g, false)]
                } else {
                    vec![box_shadow(0.0, 6.0, 18.0, 0.0, black_a(0.34), false)]
                }
            } else if let Some(g) = glow_color {
                vec![box_shadow(0.0, 8.0, 20.0, 0.0, g, false)]
            } else if strong {
                vec![box_shadow(0.0, 6.0, 18.0, 0.0, black_a(0.09), false)]
            } else {
                vec![box_shadow(0.0, 3.0, 10.0, 0.0, black_a(0.05), false)]
            };

            let use_native_glass =
                glass && is_frosted && (is_apple_glass_platform() || native_glass);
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
                // Leave fill transparent and border off so Android's AGSL
                // `Glass.java` shader (refraction, chromatic rim, inner
                // highlight, press swell) renders unobstructed instead of
                // being painted over by Decor.java.
                out = out.bg(transparent_black()).border(px(0.0));
            } else {
                out = out.bg(fill).border_color(rim_color);
            }

            if sheen_on && !use_native_glass {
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

            let layers: Vec<BoxShadow> = if use_native_glass {
                // On Android, skip the moving 22px drop-shadow pass while keeping
                // the live AGSL Glass shader rim and highlight intact.
                if android {
                    Vec::new()
                } else if p.dark {
                    vec![box_shadow(0.0, 8.0, 22.0, 0.0, black_a(0.38), false)]
                } else {
                    vec![box_shadow(0.0, 8.0, 22.0, 0.0, black_a(0.11), false)]
                }
            } else if use_full_shadow {
                let mut layers = Vec::new();
                if glass {
                    layers.push(box_shadow(0.0, 1.0, 0.0, 0.0, inner_rim, true));
                }
                layers.extend(drop);
                layers
            } else if is_frosted && strong {
                if p.dark {
                    vec![box_shadow(0.0, 4.0, 12.0, 0.0, black_a(0.36), false)]
                } else {
                    vec![box_shadow(0.0, 4.0, 12.0, 0.0, black_a(0.08), false)]
                }
            } else {
                Vec::new()
            };
            if !layers.is_empty() {
                out = out.shadow(layers);
            }

            if glass && is_frosted {
                if use_native_glass {
                    let tint = match fill_override {
                        GlassFill::PrimaryShade { dark, light } => {
                            Some(AdaptiveColor::from(with_alpha(
                                p.primary,
                                if p.dark { dark } else { light },
                            )))
                        }
                        _ => None,
                    };
                    out = out
                        .glass_effect(Glass {
                            effect: GlassEffect::Regular,
                            interactive,
                        })
                        .glass_tint_color(tint);
                } else if !android || effective_blur > 0.0 {
                    if effective_blur > 0.0 {
                        out = out
                            .backdrop_blur(px(effective_blur))
                            .backdrop_saturate(1.6);
                    }
                }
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
        .px(px(6.0))
        .h(px(18.0))
        .rounded(px(6.0))
        .border_1()
        .bg(with_alpha(color, 0.16))
        .border_color(with_alpha(color, 0.34))
        .child(
            text(format!("[{label}]"))
                .font_family(FONT_MONO)
                .font_weight(FontWeight::SEMIBOLD)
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
                            .label("关闭")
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

    let panel_content = view()
        .flex_1()
        .min_h(px(0.0))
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
                        .pb(move || px((safe_area().bottom.0 + 18.0).max(28.0)))
                        .child(content),
                ),
        );

    let sheet = glass_surface(
        state,
        GlassOpts::new(radius::SHEET).strong().top_only(),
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
        .mb_keyboard()
        .z_index(2)
        .h(move || {
            let visible = (window().height.0 - keyboard_height().0).max(240.0);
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
    let st_scrim = state.clone();
    let st_blur = state.clone();
    let st_badge_bg = state.clone();
    let st_badge_text = state.clone();
    let st_title = state.clone();
    let st_msg = state.clone();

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
                .child(view().flex_1().child(action_pill(
                    state,
                    cancel_label,
                    PillTone::Neutral,
                    false,
                    false,
                    move || open.set(false),
                )))
                .child(view().flex_1().child(action_pill(
                    state,
                    confirm_label,
                    confirm_tone,
                    false,
                    false,
                    confirm_press,
                ))),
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
                GlassOpts::new(radius::CARD).strong(),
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
        || state.settings_open.get()
        || state.regen_key_confirm_open.get()
        || state.model_switch_open.get()
        || state.context_sheet_open.get()
        || state.commit_open.get()
        || state.terminal_compose_open.get()
}

/// A frosted glass circle/pill button with press feedback.
pub fn glass_button(
    state: &AppState,
    label: &'static str,
    size: f32,
    on_press: impl Fn() + 'static,
    content: impl IntoElement,
) -> View {
    let glass = glass_surface(
        state,
        GlassOpts::new(radius::FULL).strong().interactive(),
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
