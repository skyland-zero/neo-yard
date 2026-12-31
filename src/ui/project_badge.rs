//! OpenCode-style compact project monogram badges (`[NY]`, `[DT]`, `[DO]`).

use nsh_core::prelude::*;

use crate::state::types::{AppearanceMode, ProjectAccent};
use crate::ui::tokens::rgba_u8;

#[derive(Clone, Copy)]
pub struct AccentPalette {
    pub bg: Hsla,
    pub border: Hsla,
    pub fg: Hsla,
}

pub fn accent_palette(app: AppearanceMode, accent: ProjectAccent, active: bool) -> AccentPalette {
    let dark = app == AppearanceMode::Dark;
    match (accent, dark) {
        (ProjectAccent::Amber, true) => AccentPalette {
            bg: rgba_u8(245, 158, 11, if active { 0.28 } else { 0.20 }),
            border: rgba_u8(251, 191, 36, if active { 0.52 } else { 0.36 }),
            fg: rgba_u8(252, 211, 77, 1.0),
        },
        (ProjectAccent::Amber, false) => AccentPalette {
            bg: rgba_u8(194, 112, 0, if active { 0.16 } else { 0.11 }),
            border: rgba_u8(194, 112, 0, if active { 0.40 } else { 0.26 }),
            fg: rgba_u8(180, 83, 9, 1.0),
        },
        (ProjectAccent::Green, true) => AccentPalette {
            bg: rgba_u8(34, 197, 94, if active { 0.26 } else { 0.18 }),
            border: rgba_u8(74, 222, 128, if active { 0.48 } else { 0.34 }),
            fg: rgba_u8(134, 239, 172, 1.0),
        },
        (ProjectAccent::Green, false) => AccentPalette {
            bg: rgba_u8(21, 128, 61, if active { 0.15 } else { 0.10 }),
            border: rgba_u8(21, 128, 61, if active { 0.38 } else { 0.24 }),
            fg: rgba_u8(21, 128, 61, 1.0),
        },
        (ProjectAccent::Violet, true) => AccentPalette {
            bg: rgba_u8(167, 139, 250, if active { 0.28 } else { 0.19 }),
            border: rgba_u8(196, 181, 253, if active { 0.48 } else { 0.34 }),
            fg: rgba_u8(196, 181, 253, 1.0),
        },
        (ProjectAccent::Violet, false) => AccentPalette {
            bg: rgba_u8(109, 40, 217, if active { 0.14 } else { 0.09 }),
            border: rgba_u8(109, 40, 217, if active { 0.35 } else { 0.22 }),
            fg: rgba_u8(109, 40, 217, 1.0),
        },
        (ProjectAccent::Blue, true) => AccentPalette {
            bg: rgba_u8(76, 154, 255, if active { 0.28 } else { 0.20 }),
            border: rgba_u8(125, 186, 255, if active { 0.52 } else { 0.36 }),
            fg: rgba_u8(147, 197, 253, 1.0),
        },
        (ProjectAccent::Blue, false) => AccentPalette {
            bg: rgba_u8(9, 105, 218, if active { 0.15 } else { 0.10 }),
            border: rgba_u8(9, 105, 218, if active { 0.38 } else { 0.24 }),
            fg: rgba_u8(9, 105, 218, 1.0),
        },
    }
}

pub fn project_badge(
    code: String,
    accent: ProjectAccent,
    active: bool,
    appearance: Memo<AppearanceMode>,
    ui_font_size: Signal<f32>,
) -> impl IntoElement {
    view()
        .h(move || px((ui_font_size.get() + 4.0).round().max(17.0)))
        .min_w(move || px((ui_font_size.get() + 8.0).round().max(21.0)))
        .px(px(4.0))
        .rounded(px(4.0))
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .border_1()
        .bg(move || accent_palette(appearance.get(), accent, active).bg)
        .border_color(move || accent_palette(appearance.get(), accent, active).border)
        .pointer_events(PointerEvents::None)
        .child(
            text(code)
                .text_size(move || px(crate::ui::tokens::ui_badge_font_size(ui_font_size.get())))
                .font_weight(FontWeight::BOLD)
                .text_color(move || accent_palette(appearance.get(), accent, active).fg)
                .number_of_lines(1)
                .pointer_events(PointerEvents::None),
        )
}
