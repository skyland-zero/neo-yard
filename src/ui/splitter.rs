//! Draggable panel gap handles with instant 1:1 tracking and Liquid Glass hover pill.

use nsh_core::prelude::*;

use crate::state::resize::{ResizeKind, ResizeState};
use crate::state::types::{AppearanceMode, MotionMode};
use crate::ui::tokens::{HOVER_MS, black_a, scaled_ms, slate_a, tok, white_a};

pub fn splitter(
    vertical: bool,
    size: f32,
    kind: ResizeKind,
    resize: ResizeState,
    appearance: Memo<AppearanceMode>,
    motion_mode: Signal<MotionMode>,
    on_start: impl Fn(f32, f32) + 'static,
    on_double_click: impl Fn() + 'static,
) -> impl IntoElement {
    let hovered = signal(false);
    let dragging = move || resize.active.get().is_some_and(|t| t.kind == kind);
    let last_click: std::rc::Rc<std::cell::Cell<Option<std::time::Instant>>> =
        std::rc::Rc::new(std::cell::Cell::new(None));
    let last_click_press = last_click.clone();

    let pill_color = move || {
        let app = appearance.get();
        if dragging() {
            tok(app, "primary")
        } else if hovered.get() {
            if app == AppearanceMode::Dark {
                white_a(0.28)
            } else {
                slate_a(0.22)
            }
        } else {
            black_a(0.0)
        }
    };

    let mut handle = view()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .cursor(if vertical {
            Cursor::ColResize
        } else {
            Cursor::RowResize
        })
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .on_press_down(move |e: &PressEvent| {
            on_start(e.page_position.x.0, e.page_position.y.0);
        })
        .on_press(move || {
            let now = std::time::Instant::now();
            if let Some(prev) = last_click_press.get() {
                if now.duration_since(prev).as_millis() < 350 {
                    last_click_press.set(None);
                    on_double_click();
                    return;
                }
            }
            last_click_press.set(Some(now));
        })
        .on_pan_end(move |e: &PanEvent| {
            if !e.cancelled {
                resize.apply_delta(e.translation.x.0, e.translation.y.0);
            }
            resize.end();
        });

    if vertical {
        handle = handle.w(px(size)).h_full();
    } else {
        handle = handle.h(px(size)).w_full();
    }

    let pill = if vertical {
        view()
            .rounded_full()
            .w(move || px(if dragging() { 3.0 } else { 2.0 }))
            .h(move || {
                percentage(if hovered.get() || dragging() {
                    0.42
                } else {
                    0.24
                })
            })
            .min_w(px(2.0))
            .min_h(px(24.0))
            .bg(pill_color)
            .pointer_events(PointerEvents::None)
            .transition_colors()
            .duration(move || scaled_ms(motion_mode.get(), HOVER_MS))
    } else {
        view()
            .rounded_full()
            .h(move || px(if dragging() { 3.0 } else { 2.0 }))
            .w(move || {
                percentage(if hovered.get() || dragging() {
                    0.42
                } else {
                    0.24
                })
            })
            .min_h(px(2.0))
            .min_w(px(24.0))
            .bg(pill_color)
            .pointer_events(PointerEvents::None)
            .transition_colors()
            .duration(move || scaled_ms(motion_mode.get(), HOVER_MS))
    };

    handle.child(pill)
}
