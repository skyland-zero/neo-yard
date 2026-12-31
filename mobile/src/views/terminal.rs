//! Terminal transcript. Terminal text never animates (only the cursor pulses).

use nsh_core::prelude::*;

use crate::models::{AgentSession, TermTone};
use crate::state::AppState;
use crate::theme::{FONT_MONO, motion_enabled, radius, rgb_a};

fn line_color(p: &crate::theme::Palette, tone: TermTone) -> Hsla {
    match tone {
        TermTone::Green => p.git_add,
        TermTone::Blue => p.primary,
        TermTone::Cyan => {
            if p.dark {
                rgb_a(0x54d0da, 1.0)
            } else {
                rgb_a(0x0b727a, 1.0)
            }
        }
        TermTone::Amber => p.blocked,
        TermTone::Red => p.error,
        TermTone::Muted => p.fg_muted,
        TermTone::Default => p.foreground,
    }
}

pub fn terminal_view(state: &AppState, agent: AgentSession, embedded: bool) -> View {
    let st_bg = state.clone();
    let st_border = state.clone();
    let st_cursor = state.clone();
    let st_cursor_motion = state.clone();
    let st_dollar = state.clone();

    let mut lines: Vec<AnyElement> = Vec::with_capacity(agent.terminal.len() + 1);
    for line in &agent.terminal {
        let text_value = if line.text.is_empty() {
            " ".to_owned()
        } else {
            line.text.clone()
        };
        let tone = line.tone;
        let st_size = state.clone();
        let st_line = state.clone();
        let st_lh = state.clone();
        lines.push(
            text(text_value)
                .font_family(FONT_MONO)
                .text_size(move || px(st_size.term_font_size.get()))
                .line_height(move || {
                    px((st_lh.term_font_size.get() * 1.55).round())
                })
                .text_color(move || line_color(&st_line.palette.get(), tone))
                .into_element(),
        );
    }

    let cursor = dynamic(move || {
        let animate = motion_enabled(st_cursor_motion.motion_mode.get());
        let mut cursor = view()
            .w(px(8.0))
            .rounded(px(2.0))
            .h(move || px((st_cursor.term_font_size.get() * 1.25).round()))
            .bg(move || st_cursor.palette.get().primary);
        if animate {
            cursor = cursor.animate_pulse();
        }
        view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .mt(px(4.0))
            .child(
                text("$")
                    .font_family(FONT_MONO)
                    .text_size(move || px(st_dollar.term_font_size.get()))
                    .text_color(move || st_dollar.palette.get().git_add),
            )
            .child(cursor)
    });

    let inner = view()
        .p(px(14.0))
        .gap(px(2.0))
        .children(lines)
        .child(cursor);

    let mut container = view()
        .flex_1()
        .overflow_hidden()
        .style_with(move |s| {
            let p = st_bg.palette.get();
            if embedded {
                s.bg(p.island)
            } else {
                s.bg(p.island)
                    .rounded(px(radius::CARD))
                    .border_1()
                    .border_color(st_border.palette.get().glass_border)
                    .shadow(Vec::new())
            }
        })
        .child(
            scroll()
                .flex_1()
                .scrollbar(false)
                .child(scroll().horizontal().scrollbar(false).child(inner)),
        );

    if !embedded {
        container = container.mx(px(14.0));
    }

    container
}
