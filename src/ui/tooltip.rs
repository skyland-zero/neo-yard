//! Liquid Glass tooltip bubble powered by `nsh_base::Tooltip`.
//!
//! - Opaque `overlay_bg` on Windows (same as menus/popovers) + reactive rim and
//!   drop shadow via `card_surface_layer` so terminal/editor layers never bleed through.
//! - Entrance/exit `opacity` + `scale` transitions gated by `motion_enabled` /
//!   `scaled_ms` (Settings motion mode + system reduce-motion).

use nsh_base::{TooltipElement, tooltip};
use nsh_core::prelude::*;

use crate::state::store::AppState;
use crate::state::types::AppearanceMode;
use crate::ui::glass::{card_surface_layer_curved, overlay_bg, overlay_shadow};
use crate::ui::tokens::{
    POP_MS, RADIUS_PANE, motion_enabled, scaled_ms, slate_a, tok, white_a,
};

/// Maximum width of a tooltip bubble; longer text wraps/ellipsizes instead of
/// stretching across the tab strip.
pub const TOOLTIP_MAX_W: f32 = 320.0;

/// A Liquid Glass tooltip bubble. Callers add content with `.child(...)`.
pub fn glass_tooltip(state: AppState) -> TooltipElement {
    // `tooltip()` builds its style synchronously; keep this read untracked so
    // callers inside `dynamic(...)` never subscribe and tear down live panes.
    let animate = untracked(|| motion_enabled(state.motion_mode.get()));
    let mut tip = tooltip()
        .placement(Placement::Top)
        .align(Align::Center)
        .offset(px(6.0))
        .margin(px(8.0))
        .relative()
        .max_w(px(TOOLTIP_MAX_W))
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(RADIUS_PANE))
        .border_curve(BorderCurve::Continuous)
        .border_1()
        .border_color(move || {
            let app = state.appearance.get();
            if !state.glass_on.get() {
                tok(app, "border")
            } else if app == AppearanceMode::Dark {
                white_a(0.14)
            } else {
                slate_a(0.11)
            }
        })
        .transition()
        .duration(move || scaled_ms(state.motion_mode.get(), POP_MS))
        .ease_out()
        .child(card_surface_layer_curved(
            RADIUS_PANE,
            BorderCurve::Continuous,
            move || overlay_bg(state.appearance.get(), state.glass_on.get(), false),
            move || overlay_shadow(state.appearance.get(), state.glass_on.get(), false),
        ));
    if animate {
        tip = tip
            .starting_style(|s| s.opacity(0.0).scale(0.94))
            .ending_style(|s| s.opacity(0.0).scale(0.97));
    }
    tip
}
