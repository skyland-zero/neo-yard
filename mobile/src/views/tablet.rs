//! Tablet layout (width >= 700pt): left frosted glass sidebar with cross-
//! sliding Inbox/Code/Machines panes + bottom lens tab bar, and the right
//! opaque island hosting AgentPanel with ComposeBar frosted.

use nsh_core::prelude::*;

use crate::anim::Anim;
use crate::models::{MainTab, MobileTab};
use crate::state::AppState;
use crate::theme::{
    allow_box_shadows, black_a, radius, rgba_u8, white_a, with_alpha,
};
use crate::ui::{
    GlassOpts, box_shadow, glass_surface, press_fx,
};
use crate::views::agent::agent_panel;
use crate::views::code_diff::code_diff;
use crate::views::inbox::inbox;
use crate::views::machines::machines;

const SIDE_TABS: [(MainTab, &str); 3] = [
    (MainTab::Inbox, "收件箱"),
    (MainTab::Code, "代码"),
    (MainTab::Machines, "主机"),
];

fn side_pane(
    state: &AppState,
    anim: Anim,
    idx: usize,
    content: impl IntoElement,
) -> View {
    let st_pe = state.clone();
    view()
        .absolute()
        .inset_0()
        .bind_opacity(&anim.side_o[idx])
        .bind_translate_x(&anim.side_x[idx])
        .pointer_events(move || {
            let side_idx = match st_pe.active_tab.get() {
                MobileTab::Code => 1usize,
                MobileTab::Machines => 2usize,
                _ => 0usize,
            };
            if side_idx == idx {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .child(content)
}

pub fn tablet_layout(state: &AppState, anim: Anim) -> View {
    let panes = view()
        .flex_1()
        .relative()
        .overflow_hidden()
        .min_h(px(0.0))
        .child(side_pane(state, anim, 0, inbox(state, true)))
        .child(side_pane(state, anim, 1, code_diff(state, anim)))
        .child(side_pane(state, anim, 2, machines(state)));

    let track_w = anim.side_track_w;
    let st_thumb = state.clone();
    let thumb = view()
        .absolute()
        .left(px(2.0))
        .top(px(2.0))
        .h(px(32.0))
        .rounded_full()
        .border_1()
        .pointer_events(PointerEvents::None)
        .w(move || px(((track_w.get() - 4.0) / 3.0).max(48.0)))
        .bind_translate_x(&anim.side_pill_x)
        .style_with(move |s| {
            let p = st_thumb.palette.get();
            let bg = if p.dark {
                with_alpha(p.primary, 0.24)
            } else {
                rgba_u8(255, 255, 255, 0.92)
            };
            let border = if p.dark {
                with_alpha(p.primary, 0.42)
            } else {
                rgba_u8(255, 255, 255, 1.0)
            };
            let shadow = if !p.dark && allow_box_shadows() {
                vec![box_shadow(0.0, 1.0, 4.0, 0.0, black_a(0.10), false)]
            } else {
                Vec::new()
            };
            s.bg(bg).border_color(border).shadow(shadow)
        });

    let mut tab_views: Vec<View> = Vec::with_capacity(3);
    for (main, label) in SIDE_TABS {
        let st_style = state.clone();
        let st_text = state.clone();
        let st_press = state.clone();
        let tab_btn = view()
            .role(AccessibilityRole::Button)
            .label(label)
            .flex_1()
            .items_center()
            .justify_center()
            .h(px(32.0))
            .rounded_full()
            .on_press(move || st_press.switch_main_tab(main))
            .child(
                text(label)
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(12.0))
                    .text_color(move || {
                        let p = st_text.palette.get();
                        let on = match st_style.active_tab.get() {
                            MobileTab::Code => main == MainTab::Code,
                            MobileTab::Machines => main == MainTab::Machines,
                            _ => main == MainTab::Inbox,
                        };
                        if on { p.primary } else { p.fg_muted }
                    }),
            );
        tab_views.push(press_fx(tab_btn, state, 0.96, 1.0));
    }

    let side_tab_bar = glass_surface(
        state,
        GlassOpts::new(radius::FULL),
        view()
            .relative()
            .flex_row()
            .items_center()
            .p(px(2.0))
            .h(px(38.0))
            .child(thumb)
            .children(tab_views),
    )
    .on_layout(move |frame: &Bounds<Points>| {
        if frame.size.width.0 > 120.0 {
            track_w.set(frame.size.width.0);
        }
    });

    let sidebar = glass_surface(
        state,
        GlassOpts::new(22.0).strong(),
        view()
            .flex_1()
            .flex_col()
            .min_h(px(0.0))
            .child(panes)
            .child(
                view()
                    .p(px(10.0))
                    .pt(px(4.0))
                    .child(side_tab_bar),
            ),
    )
    .w(px(292.0))
    .flex_col()
    .overflow_hidden();

    let st_island = state.clone();
    let island = view()
        .flex_1()
        .overflow_hidden()
        .rounded(px(22.0))
        .border_1()
        .style_with(move |s| {
            let p = st_island.palette.get();
            let shadow = if !allow_box_shadows() {
                Vec::new()
            } else if p.dark {
                vec![
                    box_shadow(0.0, 1.0, 0.0, 0.0, white_a(0.12), true),
                    box_shadow(0.0, 10.0, 28.0, 0.0, black_a(0.34), false),
                ]
            } else {
                vec![
                    box_shadow(0.0, 1.0, 0.0, 0.0, white_a(0.95), true),
                    box_shadow(0.0, 8.0, 24.0, 0.0, rgba_u8(15, 23, 42, 0.06), false),
                ]
            };
            s.bg(p.island).border_color(p.glass_border).shadow(shadow)
        })
        .child(agent_panel(state, anim, true));

    view()
        .flex_1()
        .flex_row()
        .gap(px(12.0))
        .p(px(12.0))
        .child(sidebar)
        .child(island)
}
