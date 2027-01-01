//! Native Windows 11 caption buttons (Minimize / Maximize / Restore / Close).

use nsh_core::desktop::WindowControl;
use nsh_core::prelude::*;

use crate::state::types::{AppearanceMode, MotionMode};
use crate::ui::glass::{
    glass_close_hover_shadow, glass_hover_pill_bg, glass_hover_pill_shadow, shadow_overlay,
};
use crate::ui::icons::{IconName, icon_uri};
use crate::ui::tokens::{HOVER_MS, black_a, rgba_u8, scaled_ms, tok_hex};

fn control_btn(
    ctrl: WindowControl,
    icon_name: IconName,
    label: &'static str,
    height: f32,
    appearance: Memo<AppearanceMode>,
    glass_on: Memo<bool>,
    motion_mode: Signal<MotionMode>,
) -> impl IntoElement {
    let hovered = signal(false);
    let is_close = matches!(ctrl, WindowControl::Close);
    let icon_size = if is_close { 13.0 } else { 12.0 };
    view()
        .role(AccessibilityRole::Button)
        .label(label)
        .window_control(ctrl)
        .w(px(46.0))
        .h(px(height))
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .transition()
        .duration(move || scaled_ms(motion_mode.get(), HOVER_MS))
        .active(|s| s.scale(0.94))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .child(
            view()
                .w(px(34.0))
                .h(px(24.0))
                .rounded_full()
                .relative()
                .flex_row()
                .items_center()
                .justify_center()
                .pointer_events(PointerEvents::None)
                .bg(move || {
                    if !hovered.get() {
                        black_a(0.0)
                    } else if is_close {
                        rgba_u8(216, 59, 44, if glass_on.get() { 0.92 } else { 1.0 })
                    } else {
                        glass_hover_pill_bg(appearance.get(), glass_on.get())
                    }
                })
                .transition()
                .duration(move || scaled_ms(motion_mode.get(), HOVER_MS))
                .child(shadow_overlay(999.0, move || {
                    if !hovered.get() {
                        Vec::new()
                    } else if is_close {
                        glass_close_hover_shadow(glass_on.get())
                    } else {
                        glass_hover_pill_shadow(appearance.get(), glass_on.get())
                    }
                }))
                .child(
                    view()
                        .w(px(icon_size))
                        .h(px(icon_size))
                        .items_center()
                        .justify_center()
                        .pointer_events(PointerEvents::None)
                        .child(
                            image(move || {
                                let tone = if !hovered.get() {
                                    "fg-secondary"
                                } else if is_close {
                                    "danger-foreground"
                                } else {
                                    "foreground"
                                };
                                icon_uri(icon_name, &tok_hex(appearance.get(), tone), 1.6)
                            })
                            .w(px(icon_size))
                            .h(px(icon_size)),
                        ),
                ),
        )
}

pub fn window_controls(
    maximized: Signal<bool>,
    height: f32,
    appearance: Memo<AppearanceMode>,
    glass_on: Memo<bool>,
    motion_mode: Signal<MotionMode>,
) -> impl IntoElement {
    view()
        .h(px(height))
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .child(control_btn(
            WindowControl::Minimize,
            IconName::Minus,
            "Minimize",
            height,
            appearance,
            glass_on,
            motion_mode,
        ))
        .child(dynamic(move || {
            let max = maximized.get();
            control_btn(
                WindowControl::Maximize,
                if max {
                    IconName::Restore
                } else {
                    IconName::Maximize
                },
                if max { "Restore" } else { "Maximize" },
                height,
                appearance,
                glass_on,
                motion_mode,
            )
            .into_element()
        }))
        .child(control_btn(
            WindowControl::Close,
            IconName::Close,
            "Close",
            height,
            appearance,
            glass_on,
            motion_mode,
        ))
}
