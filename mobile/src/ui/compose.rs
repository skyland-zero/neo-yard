//! Agent dock controls: ComposeBar, floating ApprovalBar and the terminal
//! KeyStrip.

use nsh_core::element::input;
use nsh_core::prelude::*;

use crate::models::PanelMode;
use crate::state::AppState;
use crate::theme::{
    FONT_MONO, HOVER_MS, allow_box_shadows, radius, rgba_u8, scaled_ms, with_alpha,
};
use crate::ui::icons::{IconName, icon};
use crate::ui::{
    GlassOpts, PillTone, Tint, action_pill, box_shadow, glass_surface, is_tablet, overlay_open,
    press_fx,
};

pub fn compose_bar(state: &AppState) -> View {
    let st_input = state.clone();
    let st_placeholder = state.clone();
    let st_caret = state.clone();
    let st_disabled = state.clone();
    let st_frost = state.clone();
    let st_send_style = state.clone();
    let st_send_press = state.clone();

    let input_el = input()
        .multiline(true)
        .value(move || st_input.compose_draft.get())
        .placeholder("输入指令或回复 Agent…")
        .placeholder_color(move || st_placeholder.palette.get().fg_dim)
        .caret_color(move || st_caret.palette.get().primary)
        .selection_color(move || st_caret.palette.get().primary)
        .submit_behavior(SubmitBehavior::Newline)
        .disabled(move || overlay_open(&st_disabled))
        .on_change(move |v: &str| st_input.compose_draft.set(v.to_owned()))
        .max_h(px(96.0))
        .text_size(px(14.0))
        .line_height(px(20.0))
        .text_color(move || st_input.palette.get().foreground)
        .bg(transparent_black())
        .p(px(0.0));

    let send = press_fx(
        view()
            .role(AccessibilityRole::Button)
            .label("发送")
            .items_center()
            .justify_center()
            .w(px(36.0))
            .h(px(36.0))
            .rounded_full()
            .on_press(move || {
                let draft = st_send_press.compose_draft.get_untracked();
                if !draft.trim().is_empty() {
                    st_send_press.send_message(&draft);
                }
            })
            .style_with(move |s| {
                let p = st_send_style.palette.get();
                let can_send = !st_send_style.compose_draft.get().trim().is_empty();
                let bg = if can_send {
                    p.primary
                } else {
                    with_alpha(p.primary, 0.35)
                };
                let shadow = if can_send && allow_box_shadows() {
                    vec![box_shadow(
                        0.0,
                        4.0,
                        16.0,
                        0.0,
                        with_alpha(p.primary, 0.45),
                        false,
                    )]
                } else {
                    Vec::new()
                };
                s.bg(bg).shadow(shadow)
            })
            .child(icon(IconName::ArrowUp, 17.0, move || {
                st_send_style.palette.get().primary_fg
            })),
        state,
        0.91,
        1.0,
    );

    let opts = GlassOpts::new(radius::COMPOSE)
        .strong()
        .interactive()
        .native_glass()
        .frosted(move || {
            (st_frost.active_tab.get() == crate::models::MobileTab::Agent
                || is_tablet())
                && !overlay_open(&st_frost)
        });

    glass_surface(
        state,
        opts,
        view()
            .flex_row()
            .items_end()
            .gap(px(10.0))
            // Multiline inputs top-align their text, so center the input box
            // itself in a 36px single-line row; the send button stays bottom
            // aligned once the draft grows.
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .min_h(px(36.0))
                    .justify_center()
                    .child(input_el),
            )
            .child(send),
    )
    .px(px(14.0))
    .py(px(10.0))
}

pub fn approval_bar(state: &AppState, prompt: &str) -> View {
    let prompt = prompt.to_owned();
    let st_title = state.clone();
    let st_allow = state.clone();
    let st_term = state.clone();
    let st_reject = state.clone();

    glass_surface(
        state,
        GlassOpts::new(radius::CARD)
            .strong()
            .rim(Tint::Blocked(0.58))
            .glow(Tint::Blocked(0.16)),
        view()
            .gap(px(8.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        view()
                            .w(px(8.0))
                            .h(px(8.0))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(move || st_title.palette.get().blocked),
                    )
                    .child(
                        text(format!("等待确认 · {prompt}"))
                            .font_weight(FontWeight::MEDIUM)
                            .flex_1()
                            .text_size(px(12.5))
                            .number_of_lines(1)
                            .text_color(move || st_title.palette.get().blocked),
                    ),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        view().flex_1().child(action_pill(
                            state,
                            "拒绝 (n)",
                            PillTone::Neutral,
                            true,
                            false,
                            move || st_reject.respond_approval(false),
                        )),
                    )
                    .child(
                        view().flex_1().child(action_pill(
                            state,
                            "允许 (y)",
                            PillTone::Amber,
                            true,
                            false,
                            move || st_allow.respond_approval(true),
                        )),
                    )
                    .child(
                        view().flex_1().child(action_pill(
                            state,
                            "切到终端",
                            PillTone::Neutral,
                            true,
                            false,
                            move || st_term.set_panel_mode(PanelMode::Terminal),
                        )),
                    ),
            ),
    )
    .px(px(12.0))
    .py(px(10.0))
}

const KEYS: [&str; 11] = [
    "输入", "Esc", "Ctrl", "Alt", "Tab", "↑", "↓", "←", "→", "^C", "粘贴",
];

pub fn key_strip(state: &AppState) -> View {
    let mut keys: Vec<View> = Vec::with_capacity(KEYS.len());
    for key in KEYS {
        let min_w = if key.chars().count() > 2 { 42.0 } else { 34.0 };
        let st_press = state.clone();
        let st_style = state.clone();
        let st_text = state.clone();
        let st_text_style = state.clone();
        let st_motion = state.clone();

        let keycap = view()
            .role(AccessibilityRole::Button)
            .label(key)
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .min_w(px(min_w))
            .h(px(30.0))
            .pl(px(8.0))
            .pr(px(8.0))
            .rounded(px(radius::KEYCAP))
            .border_1()
            .on_press(move || st_press.send_special_key(key))
            .style_with(move |s| {
                let p = st_style.palette.get();
                let active = (key == "Ctrl" && st_style.ctrl_latched.get())
                    || (key == "Alt" && st_style.alt_latched.get());
                let bg = if active {
                    with_alpha(p.primary, 0.28)
                } else if p.dark {
                    rgba_u8(255, 255, 255, 0.08)
                } else {
                    rgba_u8(255, 255, 255, 0.78)
                };
                let border = if active {
                    with_alpha(p.primary, 0.55)
                } else {
                    p.glass_border
                };
                let _ = &st_motion;
                s.bg(bg).border_color(border)
            })
            .transition()
            .duration(move || scaled_ms(st_text_style.motion_mode.get(), HOVER_MS))
            .ease_bezier(0.22, 1.0, 0.36, 1.0)
            .active(|s| s.scale(0.92))
            .child(
                text(key)
                    .font_family(FONT_MONO)
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(12.0))
                    .text_color(move || {
                        let p = st_text.palette.get();
                        let active = (key == "Ctrl" && st_text.ctrl_latched.get())
                            || (key == "Alt" && st_text.alt_latched.get());
                        if active { p.primary } else { p.foreground }
                    }),
            );
        keys.push(keycap);
    }

    glass_surface(
        state,
        GlassOpts::new(radius::FULL).strong(),
        scroll()
            .horizontal()
            .scrollbar(false)
            .keyboard_taps(KeyboardTaps::Handled)
            .child(view().flex_row().items_center().gap(px(6.0)).children(keys)),
    )
    .px(px(6.0))
    .py(px(4.0))
}
