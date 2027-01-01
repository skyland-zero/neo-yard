//! Liquid Glass material helpers for NSH 0.12 pure Rust, following the NSH
//! design guide (`AGENTS.md` §4): Windows 11 native Mica Alt
//! (`Backdrop::Sidebar`) + one hairline and one soft shadow + opaque L1
//! islands. Glass only goes on small floating chrome; cards, panes and reading
//! or editing areas stay opaque.

use nsh_core::prelude::*;

use crate::state::types::AppearanceMode;
use crate::ui::tokens::{black_a, color_alpha, rgba_u8, slate_a, tok, white_a};

pub fn sh(x: f32, y: f32, blur: f32, spread: f32, color: Hsla, inset: bool) -> BoxShadow {
    BoxShadow {
        offset_x: px(x),
        offset_y: px(y),
        blur: px(blur),
        spread: px(spread),
        color: color.into(),
        inset,
    }
}

pub fn ground_bg(app: AppearanceMode, glass: bool, focused: bool) -> Hsla {
    let chrome = tok(app, "chrome");
    if !glass {
        return chrome;
    }
    let alpha = match (app, focused) {
        (AppearanceMode::Dark, true) => 0.44,
        (AppearanceMode::Dark, false) => 0.62,
        (AppearanceMode::Light, true) => 0.42,
        (AppearanceMode::Light, false) => 0.58,
    };
    color_alpha(chrome, alpha)
}

pub fn sidebar_bg(app: AppearanceMode, glass: bool) -> Hsla {
    if !glass {
        return tok(app, "sidebar");
    }
    // A thin wash on the window's own material (~0.25–0.30): the sidebar and
    // the content island read as one continuous glass, not two grey slabs.
    match app {
        AppearanceMode::Dark => white_a(0.038),
        AppearanceMode::Light => white_a(0.30),
    }
}

pub fn sidebar_shadow(app: AppearanceMode, glass: bool) -> Vec<BoxShadow> {
    if !glass {
        return Vec::new();
    }
    match app {
        AppearanceMode::Dark => vec![
            sh(0.0, 1.0, 0.0, 0.0, white_a(0.20), true),
            sh(0.0, -1.0, 0.0, 0.0, white_a(0.07), true),
            sh(0.0, 0.0, 0.0, 1.0, white_a(0.055), true),
            sh(0.0, 0.0, 0.0, 0.5, black_a(0.42), false),
            sh(0.0, 4.0, 16.0, 0.0, black_a(0.18), false),
        ],
        AppearanceMode::Light => vec![
            sh(0.0, 1.0, 0.0, 0.0, white_a(0.95), true),
            sh(0.0, -1.0, 0.0, 0.0, white_a(0.55), true),
            sh(0.0, 0.0, 0.0, 0.5, slate_a(0.055), false),
            sh(0.0, 4.0, 14.0, 0.0, slate_a(0.03), false),
        ],
    }
}

pub fn pane_glass_edge(app: AppearanceMode, glow: bool) -> Vec<BoxShadow> {
    match app {
        AppearanceMode::Dark => {
            let mut v = vec![
                sh(0.0, 1.0, 0.0, 0.0, white_a(0.10), true),
                sh(0.0, -1.0, 0.0, 0.0, white_a(0.14), true),
                sh(0.0, 0.0, 0.0, 1.0, white_a(0.04), true),
                sh(0.0, 0.0, 0.0, 1.0, black_a(0.40), false),
            ];
            if glow {
                v.push(sh(0.0, 8.0, 8.0, -8.0, white_a(0.09), true));
                v.push(sh(0.0, -8.0, 8.0, -8.0, white_a(0.12), true));
            }
            v
        }
        AppearanceMode::Light => vec![
            sh(0.0, 1.0, 0.0, 0.0, white_a(0.75), true),
            sh(0.0, -1.0, 0.0, 0.0, white_a(0.50), true),
            sh(0.0, 0.0, 0.0, 0.5, slate_a(0.065), false),
        ],
    }
}

pub fn pane_bg(app: AppearanceMode, focused: bool) -> Hsla {
    if focused {
        tok(app, "pane")
    } else {
        tok(app, "pane-inactive")
    }
}

pub fn selected_pill_bg(app: AppearanceMode, glass: bool) -> Hsla {
    if !glass {
        return tok(app, "secondary");
    }
    // Tints stay at or below 0.8: above that the surface turns into a flat
    // color instead of glass.
    match app {
        AppearanceMode::Dark => white_a(0.10),
        AppearanceMode::Light => white_a(0.78),
    }
}

pub fn selected_pill_shadow(app: AppearanceMode, glass: bool) -> Vec<BoxShadow> {
    if !glass {
        return Vec::new();
    }
    match app {
        AppearanceMode::Dark => vec![
            sh(0.0, 1.0, 0.0, 0.0, white_a(0.24), true),
            sh(0.0, -1.0, 0.0, 0.0, white_a(0.18), true),
            sh(0.0, 0.0, 0.0, 0.5, black_a(0.40), false),
            sh(0.0, 1.0, 4.0, 0.0, black_a(0.24), false),
        ],
        AppearanceMode::Light => vec![
            sh(0.0, 1.0, 0.0, 0.0, white_a(0.95), true),
            sh(0.0, 0.0, 0.0, 0.5, black_a(0.08), false),
            sh(0.0, 1.0, 3.0, 0.0, black_a(0.06), false),
        ],
    }
}

pub fn status_bar_bg(app: AppearanceMode, glass: bool) -> Hsla {
    if !glass {
        return tok(app, "chrome");
    }
    // Melt silently into the L0 Mica Alt / ground chrome (Winc + Liquid Glass peripheral chrome).
    black_a(0.0)
}

pub fn status_bar_border(app: AppearanceMode, glass: bool) -> Hsla {
    if !glass {
        return color_alpha(tok(app, "border"), 0.35);
    }
    black_a(0.0)
}

pub fn overlay_bg(app: AppearanceMode, glass: bool, dialog: bool) -> Hsla {
    let panel = tok(app, "panel");
    if !glass || cfg!(target_os = "windows") {
        // Keep floating modals/popovers opaque on Windows so native Canvas/Editor layers
        // never bleed through behind semi-transparent surfaces.
        let _ = dialog;
        return panel;
    }
    color_alpha(panel, if dialog { 0.96 } else { 0.98 })
}

pub fn shadow_overlay(
    radius: f32,
    layers: impl Fn() -> Vec<BoxShadow> + 'static,
) -> impl IntoElement {
    // Only emit inset specular rims & hairline border on the transparent overlay so
    // Direct2D never paints an outer shadow rectangle across the interior of siblings.
    dynamic(move || {
        let l: Vec<BoxShadow> = layers().into_iter().filter(|b| b.inset).collect();
        if l.is_empty() {
            return view().into_element();
        }
        view()
            .absolute()
            .inset_0()
            .rounded(px(radius))
            .pointer_events(PointerEvents::None)
            .shadow(l)
            .into_element()
    })
}

pub fn card_surface_layer(
    radius: f32,
    bg_fn: impl Fn() -> Hsla + 'static,
    layers: impl Fn() -> Vec<BoxShadow> + 'static,
) -> impl IntoElement {
    card_surface_layer_curved(radius, BorderCurve::Circular, bg_fn, layers)
}

/// Like [`card_surface_layer`], with an explicit corner curve: cards, menus,
/// dialogs and sheets use [`BorderCurve::Continuous`]; pills stay circular.
pub fn card_surface_layer_curved(
    radius: f32,
    curve: BorderCurve,
    bg_fn: impl Fn() -> Hsla + 'static,
    layers: impl Fn() -> Vec<BoxShadow> + 'static,
) -> impl IntoElement {
    dynamic(move || {
        let mut v = view()
            .absolute()
            .inset_0()
            .rounded(px(radius))
            .border_curve(curve)
            .pointer_events(PointerEvents::None)
            .bg(bg_fn());
        let l = layers();
        if !l.is_empty() {
            v = v.shadow(l);
        }
        v.into_element()
    })
}

pub fn overlay_shadow(app: AppearanceMode, glass: bool, toast: bool) -> Vec<BoxShadow> {
    if !glass {
        return vec![sh(0.0, 6.0, 20.0, 0.0, black_a(0.28), false)];
    }
    if toast {
        return pane_glass_edge(app, true);
    }
    // One hairline + one soft `0 6px 20px` shadow (light ~0.10, dark ~0.42).
    // In dark mode the light line is `inset`: an outer light line is refracted
    // by the glass into bright smears inside the menu.
    match app {
        AppearanceMode::Dark => vec![
            sh(0.0, 0.0, 0.0, 0.5, white_a(0.14), true),
            sh(0.0, 0.0, 0.0, 0.5, black_a(0.48), false),
            sh(0.0, 6.0, 20.0, 0.0, black_a(0.42), false),
        ],
        AppearanceMode::Light => vec![
            sh(0.0, 0.0, 0.0, 0.5, black_a(0.16), false),
            sh(0.0, 6.0, 20.0, 0.0, black_a(0.10), false),
        ],
    }
}

pub fn hover_surface_bg(app: AppearanceMode, glass: bool) -> Hsla {
    if !glass {
        return match app {
            AppearanceMode::Dark => white_a(0.08),
            AppearanceMode::Light => slate_a(0.075),
        };
    }
    match app {
        AppearanceMode::Dark => white_a(0.095),
        AppearanceMode::Light => slate_a(0.075),
    }
}

pub fn glass_hover_pill_bg(app: AppearanceMode, glass: bool) -> Hsla {
    if !glass {
        return match app {
            AppearanceMode::Dark => white_a(0.08),
            AppearanceMode::Light => slate_a(0.07),
        };
    }
    // Hover and press on glass are low-alpha foreground washes: an opaque
    // color block would read as a sticker pasted over the material.
    match app {
        AppearanceMode::Dark => white_a(0.095),
        AppearanceMode::Light => slate_a(0.075),
    }
}

pub fn glass_hover_pill_shadow(app: AppearanceMode, glass: bool) -> Vec<BoxShadow> {
    if !glass {
        return Vec::new();
    }
    match app {
        AppearanceMode::Dark => vec![
            sh(0.0, 1.0, 0.0, 0.0, white_a(0.24), true),
            sh(0.0, -1.0, 0.0, 0.0, white_a(0.10), true),
            sh(0.0, 0.0, 0.0, 0.5, white_a(0.12), true),
        ],
        AppearanceMode::Light => vec![
            sh(0.0, 1.0, 0.0, 0.0, white_a(0.95), true),
            sh(0.0, -1.0, 0.0, 0.0, white_a(0.45), true),
            sh(0.0, 0.0, 0.0, 0.5, slate_a(0.12), true),
        ],
    }
}

pub fn glass_close_hover_shadow(glass: bool) -> Vec<BoxShadow> {
    if !glass {
        return Vec::new();
    }
    vec![
        sh(0.0, 1.0, 0.0, 0.0, white_a(0.32), true),
        sh(0.0, -1.0, 0.0, 0.0, black_a(0.18), true),
        sh(0.0, 0.0, 0.0, 0.5, rgba_u8(255, 255, 255, 0.16), true),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_shadow_is_one_hairline_and_one_soft_shadow() {
        let dark = overlay_shadow(AppearanceMode::Dark, true, false);
        assert!(
            dark.iter().any(|s| s.inset && !s.color.is_transparent()),
            "dark light line stays inset"
        );
        let soft = dark
            .iter()
            .find(|s| !s.inset && s.offset_y.0 == 6.0 && s.blur.0 == 20.0)
            .expect("dark soft 0 6px 20px shadow");
        assert_eq!(soft.color, black_a(0.42).into());
        assert!(!dark.iter().any(|s| s.blur.0 > 20.0), "no heavy shadow");

        let light = overlay_shadow(AppearanceMode::Light, true, false);
        assert!(light.iter().all(|s| !s.inset), "light hairline is drawn outside");
        assert!(light.iter().any(|s| s.blur.0 == 0.0 && s.spread.0 == 0.5));
        let soft = light
            .iter()
            .find(|s| s.blur.0 == 20.0)
            .expect("light soft shadow");
        assert_eq!(soft.color, black_a(0.10).into());

        let solid = overlay_shadow(AppearanceMode::Dark, false, false);
        assert_eq!(solid.len(), 1);
        assert_eq!((solid[0].offset_y.0, solid[0].blur.0), (6.0, 20.0));
    }

    #[test]
    fn glass_hover_is_a_low_alpha_wash() {
        for app in [AppearanceMode::Dark, AppearanceMode::Light] {
            let bg = glass_hover_pill_bg(app, true);
            assert!(bg.a <= 0.12, "{app:?} glass hover too opaque: {}", bg.a);
        }
    }

    #[test]
    fn glass_tints_stay_below_the_flat_color_cap() {
        for app in [AppearanceMode::Dark, AppearanceMode::Light] {
            assert!(selected_pill_bg(app, true).a <= 0.8);
        }
    }

    #[test]
    fn overlay_bg_is_opaque_on_windows_or_classic() {
        for app in [AppearanceMode::Dark, AppearanceMode::Light] {
            assert_eq!(overlay_bg(app, false, false).a, 1.0);
            if cfg!(target_os = "windows") {
                assert_eq!(overlay_bg(app, true, true).a, 1.0);
            }
        }
    }
}
