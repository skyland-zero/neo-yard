//! Unified Liquid Glass popup menus powered by `nsh_base::{context_menu, menu, submenu}`.
//!
//! - Uses 100% opaque `overlay_bg` on Windows so terminal `Canvas` / `Editor` layers never bleed through.
//! - Applies `scaled_ms(motion_mode, ...)` reactively so Settings motion changes take effect live.
//! - Mirrors Apple Liquid Glass concentric corners (`12px` outer / `5px` pad / `7px` item radius).

use nsh_base::{
    ContextMenuEvents, MenuEvent, MenuPresentation, context_menu, menu, menu_item, menu_separator,
};
use nsh_core::element::StyleRefinement;
use nsh_core::prelude::*;

use crate::state::store::AppState;
use crate::state::types::AppearanceMode;
use crate::ui::glass::{hover_surface_bg, overlay_bg, overlay_shadow};
use crate::ui::icons::{IconName, icon};
use crate::ui::tokens::{
    HOVER_MS, POP_MS, RADIUS_PANEL, color_alpha, motion_enabled, scaled_ms, slate_a, tok, white_a,
};

pub fn glass_menu_popup_style(
    s: StyleRefinement,
    state: AppState,
    min_w: f32,
) -> StyleRefinement {
    // `nsh-macros` invokes `popup_style` synchronously while constructing `menu()` /
    // `context_menu()`. Keep static snapshot reads inside `untracked` and bind reactive
    // properties as closures so callers inside `dynamic(...)` (e.g. `content_area`) never
    // subscribe to theme/glass/motion/tokens/reduce_motion and tear down live panes.
    let (init_app, init_glass) =
        untracked(|| (state.appearance.get(), state.glass_on.get()));
    s.min_w(px(min_w))
        .max_h(px(420.0))
        .p(px(5.0))
        .rounded(px(RADIUS_PANEL))
        .border_curve(BorderCurve::Continuous)
        .bg(move || overlay_bg(state.appearance.get(), state.glass_on.get(), false))
        .border_1()
        .border_color(move || {
            let app = state.appearance.get();
            let glass = state.glass_on.get();
            if !glass {
                tok(app, "border")
            } else if app == AppearanceMode::Dark {
                white_a(0.14)
            } else {
                slate_a(0.11)
            }
        })
        .shadow(overlay_shadow(init_app, init_glass, false))
        .flex_col()
        .transition_all()
        .duration(move || scaled_ms(state.motion_mode.get(), POP_MS))
        .ease_out()
}

pub fn glass_menu_starting_style(
    s: StyleRefinement,
    state: AppState,
    from_bottom: bool,
) -> StyleRefinement {
    if untracked(|| motion_enabled(state.motion_mode.get())) {
        s.opacity(0.0)
            .scale(0.95)
            .translate_y(px(if from_bottom { 4.0 } else { -4.0 }))
    } else {
        s
    }
}

pub fn glass_menu_ending_style(
    s: StyleRefinement,
    state: AppState,
    from_bottom: bool,
) -> StyleRefinement {
    if untracked(|| motion_enabled(state.motion_mode.get())) {
        s.opacity(0.0)
            .scale(0.96)
            .translate_y(px(if from_bottom { 2.0 } else { -2.0 }))
    } else {
        s
    }
}

pub fn glass_menu_separator(state: AppState) -> impl IntoElement {
    menu_separator()
        .h(px(1.0))
        .mx(px(6.0))
        .my(px(4.0))
        .bg(move || {
            if state.appearance.get() == AppearanceMode::Dark {
                white_a(0.09)
            } else {
                slate_a(0.08)
            }
        })
}

pub fn glass_menu_item(
    state: AppState,
    ico: Option<IconName>,
    label: String,
    disabled: bool,
    destructive: bool,
    on_select: impl Fn() + 'static,
) -> impl IntoElement {
    let icon_tone = if destructive && !disabled {
        "destructive"
    } else if disabled {
        "fg-muted"
    } else {
        "fg-secondary"
    };
    let item_hover = move || {
        let app = state.appearance.get_untracked();
        let glass = state.glass_on.get_untracked();
        let dark = app == AppearanceMode::Dark;
        if destructive {
            color_alpha(tok(app, "destructive"), if dark { 0.16 } else { 0.10 })
        } else {
            hover_surface_bg(app, glass)
        }
    };
    menu_item()
        .accessibility_label(label.clone())
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(7.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .disabled(disabled)
        .destructive(destructive)
        .opacity(if disabled { 0.42 } else { 1.0 })
        .transition()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .when(!disabled, |v| {
            v.hover(move |s| s.bg(item_hover()))
                .focus(move |s| s.bg(item_hover()))
                .active(|s| s.scale(0.985))
        })
        .on_select(move || {
            if !disabled {
                on_select();
            }
        })
        .child(
            view()
                .w(px(14.0))
                .h(px(14.0))
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .pointer_events(PointerEvents::None)
                .when_some(ico, |v, i| v.child(icon(i, 13.0, state.appearance, icon_tone))),
        )
        .child(
            text(label)
                .flex_1()
                .min_w(px(0.0))
                .text_size(move || px(state.ui_text_px()))
                .text_color(move || {
                    let app = state.appearance.get();
                    if disabled {
                        tok(app, "fg-muted")
                    } else if destructive {
                        tok(app, "destructive")
                    } else {
                        tok(app, "foreground")
                    }
                })
                .number_of_lines(1)
                .pointer_events(PointerEvents::None),
        )
}

pub fn glass_menu_item_checked(
    state: AppState,
    checked: bool,
    label: String,
    trailing: Option<String>,
    on_select: impl Fn() + 'static,
) -> impl IntoElement {
    let item_hover = move || {
        hover_surface_bg(state.appearance.get_untracked(), state.glass_on.get_untracked())
    };
    menu_item()
        .accessibility_label(label.clone())
        .h(px(27.0))
        .px(px(8.0))
        .rounded(px(7.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .transition()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .hover(move |s| s.bg(item_hover()))
        .focus(move |s| s.bg(item_hover()))
        .active(|s| s.scale(0.985))
        .on_select(move || on_select())
        .child(
            view()
                .w(px(14.0))
                .h(px(14.0))
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .pointer_events(PointerEvents::None)
                .when(checked, |v| {
                    v.child(icon(IconName::Check, 12.0, state.appearance, "primary"))
                }),
        )
        .child(
            text(label)
                .flex_1()
                .min_w(px(0.0))
                .text_size(move || px(state.ui_text_px()))
                .font_weight(if checked {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(move || tok(state.appearance.get(), "foreground"))
                .number_of_lines(1)
                .pointer_events(PointerEvents::None),
        )
        .when_some(trailing, |v, tag| {
            v.child(
                text(tag)
                    .text_size(move || px(state.ui_caption_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-muted"))
                    .flex_shrink_0()
                    .pointer_events(PointerEvents::None),
            )
        })
}

pub fn glass_submenu_trigger(state: AppState, ico: Option<IconName>, label: String) -> impl IntoElement {
    let item_hover = move || {
        hover_surface_bg(state.appearance.get_untracked(), state.glass_on.get_untracked())
    };
    view()
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(7.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .transition()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .hover(move |s| s.bg(item_hover()))
        .focus(move |s| s.bg(item_hover()))
        .child(
            view()
                .w(px(14.0))
                .h(px(14.0))
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .pointer_events(PointerEvents::None)
                .when_some(ico, |v, i| {
                    v.child(icon(i, 13.0, state.appearance, "fg-secondary"))
                }),
        )
        .child(
            text(label)
                .flex_1()
                .min_w(px(0.0))
                .text_size(move || px(state.ui_text_px()))
                .text_color(move || tok(state.appearance.get(), "foreground"))
                .number_of_lines(1)
                .pointer_events(PointerEvents::None),
        )
        .child(icon(IconName::ChevronRight, 11.5, state.appearance, "fg-muted"))
}

pub fn glass_context_menu(
    state: AppState,
    min_w: f32,
    trigger: impl IntoElement,
    on_open: Option<impl Fn() + 'static>,
    children_fn: impl Fn() -> AnyElement + 'static,
) -> impl IntoElement {
    let is_open = std::rc::Rc::new(std::cell::Cell::new(false));
    let is_open_cb = is_open.clone();
    let is_open_cleanup = is_open.clone();
    cleanup(move || {
        if is_open_cleanup.replace(false) {
            state.open_menus.update(|n| *n = n.saturating_sub(1));
        }
    });
    context_menu()
        .presentation(MenuPresentation::Popover)
        .offset(px(4.0))
        .margin(px(8.0))
        .popup_style(move |s| glass_menu_popup_style(s, state, min_w))
        .popup_starting_style(move |s| glass_menu_starting_style(s, state, false))
        .popup_ending_style(move |s| glass_menu_ending_style(s, state, false))
        .on_open_change(move |e: &ContextMenuEvents| {
            let open = matches!(e, ContextMenuEvents::OpenChange(true, _));
            let was = is_open_cb.replace(open);
            if open && !was {
                state.open_menus.update(|n| *n = n.saturating_add(1));
                if let Some(cb) = &on_open {
                    cb();
                }
            } else if !open && was {
                state.open_menus.update(|n| *n = n.saturating_sub(1));
            }
        })
        .trigger(trigger)
        .child(dynamic(children_fn))
}

pub fn glass_menu_section_label(state: AppState, label: String) -> impl IntoElement {
    view()
        .px(px(8.0))
        .pt(px(6.0))
        .pb(px(3.0))
        .pointer_events(PointerEvents::None)
        .child(
            text(label)
                .text_size(move || px(state.ui_caption_px()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || tok(state.appearance.get(), "fg-muted"))
                .number_of_lines(1),
        )
}

pub fn glass_menu_agent_item(
    state: AppState,
    monogram: String,
    tile_hex: String,
    glyph_hex: String,
    label: String,
    trailing: Option<String>,
    disabled: bool,
    on_select: impl Fn() + 'static,
) -> impl IntoElement {
    let parse_hex = |hex: &str, fallback: Hsla| -> Hsla {
        let s = hex.trim().trim_start_matches('#');
        if s.len() != 6 {
            return fallback;
        }
        let r = u8::from_str_radix(&s[0..2], 16).ok();
        let g = u8::from_str_radix(&s[2..4], 16).ok();
        let b = u8::from_str_radix(&s[4..6], 16).ok();
        match (r, g, b) {
            (Some(r), Some(g), Some(b)) => crate::ui::tokens::rgba_u8(r, g, b, 1.0),
            _ => fallback,
        }
    };
    let tile_bg = parse_hex(&tile_hex, crate::ui::tokens::rgba_u8(28, 29, 33, 1.0));
    let glyph_fg = parse_hex(&glyph_hex, crate::ui::tokens::rgba_u8(255, 255, 255, 1.0));
    let item_hover = move || {
        hover_surface_bg(state.appearance.get_untracked(), state.glass_on.get_untracked())
    };
    menu_item()
        .accessibility_label(label.clone())
        .h(px(31.0))
        .px(px(8.0))
        .rounded(px(7.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .disabled(disabled)
        .opacity(if disabled { 0.44 } else { 1.0 })
        .transition()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .when(!disabled, |v| {
            v.hover(move |s| s.bg(item_hover()))
                .focus(move |s| s.bg(item_hover()))
                .active(|s| s.scale(0.985))
        })
        .on_select(move || {
            if !disabled {
                on_select();
            }
        })
        .child(
            view()
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(5.0))
                .bg(tile_bg)
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .pointer_events(PointerEvents::None)
                .child(
                    text(monogram)
                        .font_family("monospace")
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(9.5))
                        .text_color(glyph_fg),
                ),
        )
        .child(
            text(label)
                .flex_1()
                .min_w(px(0.0))
                .text_size(move || px(state.ui_text_px()))
                .text_color(move || {
                    let app = state.appearance.get();
                    if disabled {
                        tok(app, "fg-muted")
                    } else {
                        tok(app, "foreground")
                    }
                })
                .number_of_lines(1)
                .pointer_events(PointerEvents::None),
        )
        .when_some(trailing, |v, tag| {
            v.child(
                text(tag)
                    .font_family("monospace")
                    .text_size(move || px(state.ui_caption_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-muted"))
                    .flex_shrink_0()
                    .pointer_events(PointerEvents::None),
            )
        })
}

pub fn glass_dropdown_menu(
    state: AppState,
    min_w: f32,
    placement: Placement,
    align: Align,
    from_bottom: bool,
    trigger: impl IntoElement,
    children_fn: impl Fn() -> AnyElement + 'static,
) -> impl IntoElement {
    glass_dropdown_menu_on_open(
        state,
        min_w,
        placement,
        align,
        from_bottom,
        trigger,
        || {},
        children_fn,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn glass_dropdown_menu_on_open(
    state: AppState,
    min_w: f32,
    placement: Placement,
    align: Align,
    from_bottom: bool,
    trigger: impl IntoElement,
    on_open: impl Fn() + 'static,
    children_fn: impl Fn() -> AnyElement + 'static,
) -> impl IntoElement {
    let is_open = std::rc::Rc::new(std::cell::Cell::new(false));
    let is_open_cb = is_open.clone();
    let is_open_cleanup = is_open.clone();
    cleanup(move || {
        if is_open_cleanup.replace(false) {
            state.open_menus.update(|n| *n = n.saturating_sub(1));
        }
    });
    menu()
        .presentation(MenuPresentation::Popover)
        .placement(placement)
        .align(align)
        .offset(px(5.0))
        .margin(px(8.0))
        .popup_style(move |s| glass_menu_popup_style(s, state, min_w))
        .popup_starting_style(move |s| glass_menu_starting_style(s, state, from_bottom))
        .popup_ending_style(move |s| glass_menu_ending_style(s, state, from_bottom))
        .on_open_change(move |e: &MenuEvent| {
            let open = matches!(e, MenuEvent::OpenChange(true, _));
            let was = is_open_cb.replace(open);
            if open && !was {
                state.open_menus.update(|n| *n = n.saturating_add(1));
                on_open();
            } else if !open && was {
                state.open_menus.update(|n| *n = n.saturating_sub(1));
            }
        })
        .trigger(trigger)
        .child(dynamic(children_fn))
}
