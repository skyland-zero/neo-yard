//! Liquid Glass material helpers for NSH 0.11.1 pure Rust:
//! Windows 11 native Mica Alt (`Backdrop::Sidebar`) + crisp specular rims + opaque L1 islands.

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
    match app {
        AppearanceMode::Dark => white_a(0.038),
        AppearanceMode::Light => white_a(0.32),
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
    match app {
        AppearanceMode::Dark => white_a(0.10),
        AppearanceMode::Light => white_a(0.82),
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
    dynamic(move || {
        let mut v = view()
            .absolute()
            .inset_0()
            .rounded(px(radius))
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
        return vec![sh(0.0, 10.0, 30.0, 0.0, black_a(0.28), false)];
    }
    if toast {
        return pane_glass_edge(app, true);
    }
    match app {
        AppearanceMode::Dark => vec![
            sh(0.0, 1.0, 0.0, 0.0, white_a(0.16), true),
            sh(0.0, -1.0, 0.0, 0.0, white_a(0.08), true),
            sh(0.0, 0.0, 0.0, 0.5, black_a(0.32), false),
            sh(0.0, 14.0, 42.0, 0.0, black_a(0.46), false),
        ],
        AppearanceMode::Light => vec![
            sh(0.0, 1.0, 0.0, 0.0, white_a(1.0), true),
            sh(0.0, 0.0, 0.0, 0.5, black_a(0.12), false),
            sh(0.0, 14.0, 40.0, 0.0, slate_a(0.16), false),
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
    match app {
        AppearanceMode::Dark => white_a(0.11),
        AppearanceMode::Light => white_a(0.68),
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
