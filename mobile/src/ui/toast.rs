//! Floating glass toast pill.

use nsh_core::prelude::*;

use crate::anim::Anim;
use crate::state::AppState;
use crate::theme::radius;
use crate::ui::{GlassOpts, glass_surface};

pub fn toast(state: &AppState, anim: Anim) -> View {
    let st_top = state.clone();
    let st_text = state.clone();

    view()
        .absolute()
        .left(px(16.0))
        .right(px(16.0))
        .top(move || {
            let _ = &st_top;
            px((safe_area().top.0 + 12.0).max(52.0))
        })
        .z_index(80)
        .items_center()
        .pointer_events(PointerEvents::None)
        .bind_opacity(&anim.toast)
        .bind_translate_y(&anim.toast.interpolate(&[0.0, 1.0], &[-12.0, 0.0]))
        .bind_scale(&anim.toast.interpolate(&[0.0, 1.0], &[0.95, 1.0]))
        .child(
            glass_surface(
                state,
                GlassOpts::new(radius::FULL).strong(),
                text(move || st_text.toast_msg.get().unwrap_or_default())
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(12.5))
                    .text_color(move || st_text.palette.get().foreground),
            )
            .px(px(16.0))
            .py(px(8.0)),
        )
}
