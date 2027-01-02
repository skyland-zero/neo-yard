//! Settings bottom sheet: wallpapers, glass blur/opacity, theme/material/
//! motion styles and Claude Hooks toggle.

use std::rc::Rc;

use nsh_base::{SliderValue, slider};
use nsh_core::prelude::*;

use crate::models::{
    AgentAnim, AgentStatus, BgStyle, ComposeSendMode, InterfaceStyle, MotionMode,
    SessionDisplayMode, ThemePref,
};
use crate::state::{AppState, short_pubkey};
use crate::theme::{
    FONT_MONO, HOVER_MS, WALLPAPERS, SwatchPaint, allow_box_shadows, black_a, radius, scaled_ms,
    wallpaper_swatch_paint, white_a, with_alpha,
};
use crate::ui::status_indicator::status_indicator;
use crate::ui::{
    CardRim, PillTone, action_pill, bottom_sheet, box_shadow, collapsible_section, confirm_dialog,
    content_card, press_fx,
};

fn seg_row<T: Copy + PartialEq + 'static>(
    state: &AppState,
    label: &'static str,
    value: Signal<T>,
    options: &'static [(&'static str, T)],
    on_select: impl Fn(T) + 'static,
) -> View {
    let st_label = state.clone();
    let st_track = state.clone();
    let action: Rc<dyn Fn(T)> = Rc::new(on_select);
    let st_row = state.clone();

    let pills: Vec<View> = options
        .iter()
        .map(|&(opt_label, opt_val)| {
            let action = Rc::clone(&action);
            let st_style = st_row.clone();
            let st_text = st_row.clone();
            let st_motion = st_row.clone();
            press_fx(
                view()
                    .role(AccessibilityRole::Button)
                    .label(opt_label)
                    .on_press(move || action(opt_val))
                    .px(px(10.0))
                    .h(px(28.0))
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .style_with(move |s| {
                        let p = st_style.palette.get();
                        let on = value.get() == opt_val;
                        let bg = if on {
                            if p.dark {
                                white_a(0.18)
                            } else {
                                white_a(1.0)
                            }
                        } else {
                            transparent_black()
                        };
                        let mut out = s.bg(bg);
                        if on && !p.dark && allow_box_shadows() {
                            out = out
                                .shadow(vec![box_shadow(0.0, 1.0, 3.0, 0.0, black_a(0.10), false)]);
                        }
                        out
                    })
                    .transition()
                    .duration(move || scaled_ms(st_motion.motion_mode.get(), HOVER_MS))
                    .ease_bezier(0.22, 1.0, 0.36, 1.0)
                    .child(
                        text(opt_label)
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(12.0))
                            .text_color(move || {
                                let p = st_text.palette.get();
                                if value.get() == opt_val {
                                    p.foreground
                                } else {
                                    p.fg_muted
                                }
                            }),
                    ),
                state,
                0.94,
                1.0,
            )
        })
        .collect();

    view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            text(label)
                .text_size(px(13.5))
                .text_color(move || st_label.palette.get().foreground),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .p(px(2.0))
                .rounded_full()
                .bg(move || st_track.palette.get().field_bg)
                .children(pills),
        )
}

fn agent_anim_picker(state: &AppState) -> View {
    let st_title = state.clone();
    let mut grid = view().flex_row().flex_wrap().gap(px(6.0));
    for anim in AgentAnim::ALL {
        let st_press = state.clone();
        let st_style = state.clone();
        let st_text = state.clone();
        let st_motion = state.clone();
        grid = grid.child(press_fx(
            view()
                .role(AccessibilityRole::Button)
                .label(anim.label())
                .px(px(10.0))
                .h(px(28.0))
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .on_press(move || st_press.set_agent_anim(anim))
                .style_with(move |s| {
                    let p = st_style.palette.get();
                    let on = st_style.agent_anim.get() == anim;
                    if on {
                        s.bg(with_alpha(p.primary, if p.dark { 0.18 } else { 0.12 }))
                            .border_color(with_alpha(
                                p.primary,
                                if p.dark { 0.55 } else { 0.45 },
                            ))
                    } else {
                        s.bg(p.field_bg).border_color(p.glass_border)
                    }
                })
                .transition()
                .duration(move || scaled_ms(st_motion.motion_mode.get(), HOVER_MS))
                .ease_bezier(0.22, 1.0, 0.36, 1.0)
                .child(
                    text(anim.label())
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(12.0))
                        .text_color(move || {
                            let p = st_text.palette.get();
                            if st_text.agent_anim.get() == anim {
                                p.foreground
                            } else {
                                p.fg_muted
                            }
                        }),
                ),
            state,
            0.94,
            1.0,
        ));
    }
    view()
        .flex_col()
        .gap(px(8.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    text("Agent 状态动画")
                        .text_size(px(13.5))
                        .text_color(move || st_title.palette.get().foreground),
                )
                .child(status_indicator(state, AgentStatus::Working, 7.0, {
                    let st_vis = state.clone();
                    move || st_vis.settings_open.get()
                })),
        )
        .child(grid)
}

fn slider_row(
    state: &AppState,
    label: &'static str,
    value: Signal<f32>,
    unit: &'static str,
    min: f64,
    max: f64,
    step: f64,
    on_change: impl Fn(f32) + 'static,
) -> View {
    let st_label = state.clone();
    let st_value = state.clone();
    let st_ind = state.clone();
    let st_range = state.clone();

    view()
        .gap(px(6.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(label)
                        .text_size(px(13.5))
                        .text_color(move || st_label.palette.get().foreground),
                )
                .child(
                    text(move || format!("{}{}", value.get().round() as i32, unit))
                        .font_family(crate::theme::FONT_MONO)
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(12.0))
                        .text_color(move || st_value.palette.get().primary),
                ),
        )
        .child(
            slider()
                .value(move || Some(SliderValue::Single(value.get() as f64)))
                .min(min)
                .max(max)
                .step(step)
                .accessibility_label(label)
                .on_change(move |v: &SliderValue| on_change(v.start().round() as f32))
                .track_style(|s| s.h(px(28.0)).justify_center())
                .indicator_style(move |s| {
                    let st = st_ind.clone();
                    s.h(px(6.0))
                        .rounded_full()
                        .bg(move || st.palette.get().field_bg)
                })
                .range_style(move |s| {
                    let st = st_range.clone();
                    s.rounded_full().bg(move || st.palette.get().primary)
                })
                .thumb_style(|s| {
                    let mut out = s
                        .w(px(22.0))
                        .h(px(22.0))
                        .rounded_full()
                        .bg(white_a(1.0))
                        .border(px(0.5))
                        .border_color(black_a(0.12));
                    if allow_box_shadows() {
                        out = out.shadow(vec![box_shadow(
                            0.0,
                            2.0,
                            6.0,
                            0.0,
                            black_a(0.18),
                            false,
                        )]);
                    }
                    out
                }),
        )
}

pub fn settings_sheet(state: &AppState, progress: AnimatedValue) -> View {
    // --- Wallpapers card ---
    let st_title = state.clone();
    let st_mode = state.clone();
    let st_swatch = state.clone();
    let wallpaper_choices: Vec<View> = WALLPAPERS
        .iter()
        .map(|wp| {
            let style_id = wp.id;
            let st_on = st_swatch.clone();
            let st_paint = st_swatch.clone();
            let st_wp_motion = st_swatch.clone();
            press_fx(
                view()
                    .role(AccessibilityRole::Button)
                    .label(format!("壁纸 {}", wp.label))
                    .on_press(move || st_on.set_bg_style(style_id))
                    .flex_1()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        view()
                            .w(relative(1.0))
                            .h(px(46.0))
                            .rounded(px(12.0))
                            .style_with(move |s| {
                                let p = st_paint.palette.get();
                                let on = st_paint.bg_style.get() == style_id;
                                let paint = wallpaper_swatch_paint(style_id, p.dark);
                                let mut out = match paint {
                                    SwatchPaint::Solid(c) => s.bg(c),
                                    SwatchPaint::Gradient { deg: angle_deg, stops } => s
                                        .bg_linear(deg(angle_deg))
                                        .gradient_from(stops[0].0)
                                        .gradient_via(stops[1].0)
                                        .gradient_to(stops[2].0)
                                        .gradient_from_position(percentage(stops[0].1))
                                        .gradient_via_position(percentage(stops[1].1))
                                        .gradient_to_position(percentage(stops[2].1)),
                                };
                                out = out
                                    .border(if on { px(2.0) } else { px(1.0) })
                                    .border_color(if on { p.primary } else { p.separator });
                                if on && allow_box_shadows() {
                                    out = out.shadow(vec![box_shadow(
                                        0.0,
                                        2.0,
                                        8.0,
                                        0.0,
                                        with_alpha(p.primary, 0.28),
                                        false,
                                    )]);
                                }
                                out
                            })
                            .transition()
                            .duration(move || scaled_ms(st_wp_motion.motion_mode.get(), HOVER_MS))
                            .ease_bezier(0.22, 1.0, 0.36, 1.0),
                    )
                    .child(
                        text(wp.label)
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(11.0))
                            .text_color(move || {
                                let p = st_paint.palette.get();
                                if st_paint.bg_style.get() == style_id {
                                    p.primary
                                } else {
                                    p.fg_muted
                                }
                            }),
                    ),
                state,
                0.94,
                0.94,
            )
        })
        .collect();

    let wallpapers_card = content_card(
        state,
        CardRim::Default,
        view()
            .p(px(14.0))
            .gap(px(10.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text("背景壁纸")
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(13.5))
                            .text_color(move || st_title.palette.get().foreground),
                    )
                    .child(
                        text(move || {
                            if st_mode.bg_style.get() == BgStyle::Native {
                                "iOS 原生纯色"
                            } else {
                                "氛围渐变"
                            }
                        })
                        .text_size(px(11.5))
                        .text_color(move || st_mode.palette.get().fg_muted),
                    ),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .children(wallpaper_choices),
            ),
    );

    // --- Blur & opacity card (smoothly collapses when Classic solid mode is chosen) ---
    let st_sliders_open = state.clone();
    let st_sliders_body = state.clone();
    let (_, sliders_card) = collapsible_section(
        state,
        state.interface_style.get_untracked() == InterfaceStyle::Glass,
        move || st_sliders_open.interface_style.get() == InterfaceStyle::Glass,
        move || {
            let st_sep = st_sliders_body.clone();
            let st_blur = st_sliders_body.clone();
            let st_op = st_sliders_body.clone();
            content_card(
                &st_sliders_body,
                CardRim::Default,
                view()
                    .p(px(14.0))
                    .gap(px(12.0))
                    .child(slider_row(
                        &st_sliders_body,
                        "玻璃模糊度",
                        st_sliders_body.glass_blur_px,
                        "px",
                        8.0,
                        44.0,
                        2.0,
                        move |v| st_blur.set_glass_blur_px(v),
                    ))
                    .child(
                        view()
                            .h(px(1.0))
                            .bg(move || st_sep.palette.get().separator),
                    )
                    .child(slider_row(
                        &st_sliders_body,
                        "回退模糊不透明度",
                        st_sliders_body.glass_opacity,
                        "%",
                        25.0,
                        95.0,
                        1.0,
                        move |v| st_op.set_glass_opacity(v),
                    )),
            )
        },
    );

    // --- Theme / material / motion card ---
    let st_theme = state.clone();
    let theme_row = seg_row(
        state,
        "主题",
        state.theme_pref,
        &[
            ("深色", ThemePref::Dark),
            ("浅色", ThemePref::Light),
            ("自动", ThemePref::System),
        ],
        move |v| st_theme.apply_theme_pref(v),
    );
    let st_iface = state.clone();
    let interface_row = seg_row(
        state,
        "控制层材质",
        state.interface_style,
        &[
            ("液态玻璃", InterfaceStyle::Glass),
            ("纯色", InterfaceStyle::Classic),
        ],
        move |v| st_iface.set_interface_style(v),
    );
    let st_motion = state.clone();
    let motion_row = seg_row(
        state,
        "动效风格",
        state.motion_mode,
        &[
            ("流畅", MotionMode::Fluid),
            ("轻快", MotionMode::Snappy),
            ("关闭", MotionMode::Off),
        ],
        move |v| st_motion.set_motion_mode(v),
    );
    let agent_anim_row = agent_anim_picker(state);
    let st_send_mode = state.clone();
    let send_mode_row = seg_row(
        state,
        "工作中发送",
        state.compose_send_mode,
        &[
            ("引导", ComposeSendMode::Steer),
            ("排队", ComposeSendMode::Queue),
        ],
        move |v| st_send_mode.set_compose_send_mode(v),
    );
    let st_display_mode = state.clone();
    let display_mode_row = seg_row(
        state,
        "会话显示",
        state.session_display_mode,
        &[
            ("极简", SessionDisplayMode::Minimal),
            ("适中", SessionDisplayMode::Balanced),
            ("详细", SessionDisplayMode::Detailed),
        ],
        move |v| st_display_mode.set_session_display_mode(v),
    );
    let st_md_label = state.clone();
    let st_md_sub = state.clone();
    let st_md_btn = state.clone();
    let st_md_btn_text = state.clone();
    let md_row = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_1()
                .gap(px(2.0))
                .child(
                    text("Markdown 渲染")
                        .text_size(px(13.5))
                        .text_color(move || st_md_label.palette.get().foreground),
                )
                .child(
                    text("关闭后显示原始 Markdown 源码")
                        .text_size(px(11.5))
                        .text_color(move || st_md_sub.palette.get().fg_muted),
                ),
        )
        .child(press_fx(
            view()
                .role(AccessibilityRole::Button)
                .on_press(move || {
                    let next = !st_md_btn.render_markdown.get_untracked();
                    st_md_btn.set_render_markdown(next);
                    st_md_btn.show_toast(if next {
                        "已开启 Markdown 渲染"
                    } else {
                        "已关闭 Markdown 渲染，显示源码"
                    });
                })
                .px(px(12.0))
                .h(px(28.0))
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .style_with(move |s| {
                    let p = st_md_btn_text.palette.get();
                    let on = st_md_btn_text.render_markdown.get();
                    let bg = if on {
                        with_alpha(p.primary, 0.16)
                    } else {
                        p.field_bg
                    };
                    let border = if on {
                        with_alpha(p.primary, 0.45)
                    } else {
                        p.separator
                    };
                    s.bg(bg).border_color(border)
                })
                .transition()
                .duration({
                    let st_m = state.clone();
                    move || scaled_ms(st_m.motion_mode.get(), HOVER_MS)
                })
                .ease_bezier(0.22, 1.0, 0.36, 1.0)
                .child(
                    text(move || {
                        if st_md_btn_text.render_markdown.get() {
                            "已开启"
                        } else {
                            "已关闭"
                        }
                    })
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(12.0))
                    .text_color(move || {
                        let p = st_md_btn_text.palette.get();
                        if st_md_btn_text.render_markdown.get() {
                            p.primary
                        } else {
                            p.fg_muted
                        }
                    }),
                ),
            state,
            0.94,
            1.0,
        ));
    let style_card = content_card(
        state,
        CardRim::Default,
        view()
            .p(px(14.0))
            .gap(px(12.0))
            .child(theme_row)
            .child(interface_row)
            .child(motion_row)
            .child(agent_anim_row)
            .child(send_mode_row)
            .child(display_mode_row)
            .child(md_row),
    );

    // --- Claude hooks card ---
    let st_hooks_text = state.clone();
    let st_hooks_sub = state.clone();
    let st_hooks_btn = state.clone();
    let st_hooks_btn_text = state.clone();
    let toggle_open = state.clone();
    let hooks_card = content_card(
        state,
        CardRim::Default,
        view()
            .p(px(14.0))
            .gap(px(8.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        view()
                            .flex_1()
                            .gap(px(2.0))
                            .child(
                                text("Claude Hooks 结构化审批")
                                    .text_size(px(13.5))
                                    .text_color(move || st_hooks_text.palette.get().foreground),
                            )
                            .child(
                                text("默认关闭（零侵入）。开启后可显示完整权限卡片。")
                                    .text_size(px(11.5))
                                    .text_color(move || st_hooks_sub.palette.get().fg_muted),
                            ),
                    )
                    .child(press_fx(
                        view()
                            .role(AccessibilityRole::Button)
                            .on_press(move || {
                                let on = !toggle_open.claude_hooks_enabled.get_untracked();
                                toggle_open.set_claude_hooks_enabled(on);
                                toggle_open.show_toast(if on {
                                    "已开启 Claude Hooks 结构化审批"
                                } else {
                                    "已关闭，恢复零侵入模式"
                                });
                            })
                            .px(px(12.0))
                            .h(px(28.0))
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_1()
                            .style_with(move |s| {
                                let p = st_hooks_btn.palette.get();
                                let on = st_hooks_btn.claude_hooks_enabled.get();
                                let bg = if on {
                                    with_alpha(p.primary, 0.16)
                                } else {
                                    p.field_bg
                                };
                                let border = if on {
                                    with_alpha(p.primary, 0.45)
                                } else {
                                    p.separator
                                };
                                s.bg(bg).border_color(border)
                            })
                            .transition()
                            .duration({
                                let st_m = state.clone();
                                move || scaled_ms(st_m.motion_mode.get(), HOVER_MS)
                            })
                            .ease_bezier(0.22, 1.0, 0.36, 1.0)
                            .child(
                                text(move || {
                                    if st_hooks_btn_text.claude_hooks_enabled.get() {
                                        "已开启"
                                    } else {
                                        "已关闭"
                                    }
                                })
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(12.0))
                                .text_color(move || {
                                    let p = st_hooks_btn_text.palette.get();
                                    if st_hooks_btn_text.claude_hooks_enabled.get() {
                                        p.primary
                                    } else {
                                        p.fg_muted
                                    }
                                }),
                            ),
                        state,
                        0.94,
                        1.0,
                    )),
            ),
    );

    // --- SSH identity key card (destructive regenerate lives here, behind confirm) ---
    let st_key_title = state.clone();
    let st_key_sub = state.clone();
    let st_key_box = state.clone();
    let st_key_value = state.clone();
    let st_key_fp = state.clone();
    let st_key_copy = state.clone();
    let st_key_regen = state.clone();
    let ssh_key_card = content_card(
        state,
        CardRim::Default,
        view()
            .p(px(14.0))
            .gap(px(10.0))
            .child(
                view()
                    .gap(px(2.0))
                    .child(
                        text("SSH 身份密钥")
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(13.5))
                            .text_color(move || st_key_title.palette.get().foreground),
                    )
                    .child(
                        text("设备专属 Ed25519 密钥；更换后需把新公钥重新加入各服务器的 ~/.ssh/authorized_keys。")
                            .text_size(px(11.5))
                            .text_color(move || st_key_sub.palette.get().fg_muted),
                    ),
            )
            .child(
                view()
                    .px(px(12.0))
                    .py(px(8.0))
                    .gap(px(2.0))
                    .rounded(px(radius::FIELD))
                    .border_1()
                    .style_with(move |s| {
                        let p = st_key_box.palette.get();
                        s.bg(p.field_bg).border_color(p.glass_border)
                    })
                    .child(
                        text(move || short_pubkey(&st_key_value.device_pub_key.get()))
                            .font_family(FONT_MONO)
                            .text_size(px(11.5))
                            .number_of_lines(1)
                            .text_color(move || st_key_value.palette.get().fg_secondary),
                    )
                    .child(
                        text(move || st_key_fp.device_fingerprint.get())
                            .font_family(FONT_MONO)
                            .text_size(px(10.5))
                            .number_of_lines(1)
                            .text_color(move || st_key_fp.palette.get().fg_dim),
                    ),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(view().flex_1().child(action_pill(
                        state,
                        "复制公钥",
                        PillTone::Neutral,
                        false,
                        false,
                        move || st_key_copy.copy_pub_key(),
                    )))
                    .child(view().flex_1().child(action_pill(
                        state,
                        "重新生成…",
                        PillTone::Danger,
                        false,
                        false,
                        move || st_key_regen.request_regenerate_pub_key(),
                    ))),
            ),
    );

    // --- App update card (NSH built-in updater + UpdateApkProvider) ---
    let st_upd_title = state.clone();
    let st_upd_sub = state.clone();
    let st_upd_btn = state.clone();
    let st_upd_btn_text = state.clone();
    let st_upd_tap = state.clone();
    let update_card = content_card(
        state,
        CardRim::Default,
        view()
            .p(px(14.0))
            .gap(px(8.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        view()
                            .flex_1()
                            .gap(px(2.0))
                            .child(
                                text("应用更新")
                                    .text_size(px(13.5))
                                    .text_color(move || st_upd_title.palette.get().foreground),
                            )
                            .child(
                                text(concat!("当前版本 v", env!("CARGO_PKG_VERSION")))
                                    .text_size(px(11.5))
                                    .text_color(move || st_upd_sub.palette.get().fg_muted),
                            ),
                    )
                    .child(press_fx(
                        view()
                            .role(AccessibilityRole::Button)
                            .on_press(move || st_upd_tap.check_for_update())
                            .px(px(12.0))
                            .h(px(28.0))
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_1()
                            .style_with(move |s| {
                                let p = st_upd_btn.palette.get();
                                let busy = st_upd_btn.update_checking.get();
                                let bg = if busy {
                                    p.field_bg
                                } else {
                                    with_alpha(p.primary, 0.16)
                                };
                                let border = if busy {
                                    p.separator
                                } else {
                                    with_alpha(p.primary, 0.45)
                                };
                                s.bg(bg).border_color(border)
                            })
                            .child(
                                text(move || {
                                    if st_upd_btn_text.update_checking.get() {
                                        "检查中…"
                                    } else {
                                        "检查更新"
                                    }
                                })
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(12.0))
                                .text_color(move || {
                                    let p = st_upd_btn_text.palette.get();
                                    if st_upd_btn_text.update_checking.get() {
                                        p.fg_muted
                                    } else {
                                        p.primary
                                    }
                                }),
                            ),
                        state,
                        0.94,
                        1.0,
                    )),
            ),
    );

    let content = view()
        .gap(px(14.0))
        .child(wallpapers_card)
        .child(sliders_card)
        .child(style_card)
        .child(hooks_card)
        .child(ssh_key_card)
        .child(update_card);

    bottom_sheet(state, state.settings_open, progress, "设置", content)
}

/// Secondary confirmation before replacing the device SSH identity key.
pub fn regen_key_confirm_dialog(state: &AppState, progress: AnimatedValue) -> View {
    let st_confirm = state.clone();
    confirm_dialog(
        state,
        state.regen_key_confirm_open,
        progress,
        "重新生成 SSH 密钥？",
        "这会替换本机 Ed25519 密钥对。已添加的 SSH 主机将无法再使用旧公钥登录，需要把新公钥重新加入各服务器的 ~/.ssh/authorized_keys。此操作无法撤销。",
        "确认重新生成",
        "取消",
        PillTone::Danger,
        move || st_confirm.confirm_regenerate_pub_key(),
    )
}
