//! Settings bottom sheet: wallpapers, glass blur/opacity, theme/material/
//! motion styles and Claude Hooks toggle.

use std::rc::Rc;

use nsh_base::{SliderValue, slider};
use nsh_core::prelude::*;

use crate::models::{
    AgentAnim, AgentStatus, BgStyle, ComposeSendMode, InterfaceStyle, LocalePref, MotionMode,
    SessionDisplayMode, ThemePref, UpdateChannel, UpdateState,
};

fn wallpaper_label_key(style: BgStyle) -> &'static str {
    match style {
        BgStyle::Native => "settings.wpNative",
        BgStyle::Aurora => "settings.wpAurora",
        BgStyle::Ocean => "settings.wpOcean",
        BgStyle::Sunset => "settings.wpSunset",
        BgStyle::Graphite => "settings.wpGraphite",
    }
}

fn agent_anim_label_key(anim: AgentAnim) -> &'static str {
    match anim {
        AgentAnim::Arc => "settings.animArc",
        AgentAnim::Orbit => "settings.animOrbit",
        AgentAnim::Halo => "settings.animHalo",
        AgentAnim::Liquid => "settings.animLiquid",
        AgentAnim::Chase => "settings.animChase",
        AgentAnim::Beat => "settings.animBeat",
        AgentAnim::Ripple => "settings.animRipple",
        AgentAnim::Turbo => "settings.animTurbo",
        AgentAnim::Scan => "settings.animScan",
        AgentAnim::Solar => "settings.animSolar",
        AgentAnim::Dots => "settings.animDots",
        AgentAnim::Pulse => "settings.animPulse",
    }
}
use crate::state::{AppState, short_pubkey};
use crate::theme::{
    FONT_MONO, HOVER_MS, WALLPAPERS, SwatchPaint, allow_box_shadows, black_a, radius, scaled_ms,
    wallpaper_swatch_paint, white_a, with_alpha,
};
use crate::ui::status_indicator::status_indicator;
use crate::ui::{
    CardRim, PillTone, bottom_sheet_dyn, box_shadow, collapsible_section, confirm_dialog_dyn,
    content_card, press_fx, section_header,
};
use crate::updater::{format_bytes, format_relative_time, progress_fraction, progress_percent};

fn seg_row_dyn<T: Copy + PartialEq + 'static>(
    state: &AppState,
    label_key: &'static str,
    value: Signal<T>,
    options: &'static [(&'static str, T)],
    on_select: impl Fn(T) + 'static,
) -> View {
    let st_label = state.clone();
    let st_label_c = state.clone();
    let st_track = state.clone();
    let action: Rc<dyn Fn(T)> = Rc::new(on_select);
    let st_row = state.clone();

    let pills: Vec<View> = options
        .iter()
        .map(|&(opt_key, opt_val)| {
            let action = Rc::clone(&action);
            let st_style = st_row.clone();
            let st_text = st_row.clone();
            let st_text_lbl = st_row.clone();
            let st_motion = st_row.clone();
            press_fx(
                view()
                    .role(AccessibilityRole::Button)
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
                        text(move || st_text_lbl.t(opt_key))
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
            text(move || st_label_c.t(label_key))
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
        let st_text_lbl = state.clone();
        let st_motion = state.clone();
        let anim_key = agent_anim_label_key(anim);
        grid = grid.child(press_fx(
            view()
                .role(AccessibilityRole::Button)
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
                    text(move || st_text_lbl.t(anim_key))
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
                    text({
                        let st = st_title.clone();
                        move || st.t("settings.agentAnim")
                    })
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

fn slider_row_dyn(
    state: &AppState,
    label_key: &'static str,
    value: Signal<f32>,
    unit: &'static str,
    min: f64,
    max: f64,
    step: f64,
    on_change: impl Fn(f32) + 'static,
) -> View {
    let st_label = state.clone();
    let st_label_t = state.clone();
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
                    text(move || st_label_t.t(label_key))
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
                .accessibility_label(state.t_untracked(label_key))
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
                        text({
                            let st_lbl = st_paint.clone();
                            let key = wallpaper_label_key(style_id);
                            move || st_lbl.t(key)
                        })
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
                        text({
                            let st = st_title.clone();
                            move || st.t("settings.wallpapers")
                        })
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(13.5))
                            .text_color(move || st_title.palette.get().foreground),
                    )
                    .child(
                        text({
                            let st = st_mode.clone();
                            move || {
                                if st.interface_style.get() == InterfaceStyle::Glass {
                                    st.t("settings.glassActive")
                                } else {
                                    st.t("settings.classicActive")
                                }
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
                    .child(slider_row_dyn(
                        &st_sliders_body,
                        "settings.blur",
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
                    .child(slider_row_dyn(
                        &st_sliders_body,
                        "settings.fallbackOpacity",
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
    let theme_row = seg_row_dyn(
        state,
        "settings.theme",
        state.theme_pref,
        &[
            ("settings.themeDark", ThemePref::Dark),
            ("settings.themeLight", ThemePref::Light),
            ("settings.themeSystem", ThemePref::System),
        ],
        move |v| st_theme.apply_theme_pref(v),
    );
    let st_lang = state.clone();
    let lang_row = seg_row_dyn(
        state,
        "settings.language",
        state.locale_pref,
        &[
            ("settings.langSystem", LocalePref::System),
            ("settings.langZh", LocalePref::ZhCn),
            ("settings.langEn", LocalePref::En),
        ],
        move |v| st_lang.set_locale_pref(v),
    );
    let st_iface = state.clone();
    let interface_row = seg_row_dyn(
        state,
        "settings.material",
        state.interface_style,
        &[
            ("settings.materialGlass", InterfaceStyle::Glass),
            ("settings.materialClassic", InterfaceStyle::Classic),
        ],
        move |v| st_iface.set_interface_style(v),
    );
    let st_motion = state.clone();
    let motion_row = seg_row_dyn(
        state,
        "settings.motion",
        state.motion_mode,
        &[
            ("settings.motionFluid", MotionMode::Fluid),
            ("settings.motionSnappy", MotionMode::Snappy),
            ("settings.motionOff", MotionMode::Off),
        ],
        move |v| st_motion.set_motion_mode(v),
    );
    let agent_anim_row = agent_anim_picker(state);
    let st_send_mode = state.clone();
    let send_mode_row = seg_row_dyn(
        state,
        "settings.sendMode",
        state.compose_send_mode,
        &[
            ("settings.sendSteer", ComposeSendMode::Steer),
            ("settings.sendQueue", ComposeSendMode::Queue),
        ],
        move |v| st_send_mode.set_compose_send_mode(v),
    );
    let st_display_mode = state.clone();
    let display_mode_row = seg_row_dyn(
        state,
        "settings.displayMode",
        state.session_display_mode,
        &[
            ("settings.displayMinimal", SessionDisplayMode::Minimal),
            ("settings.displayBalanced", SessionDisplayMode::Balanced),
            ("settings.displayDetailed", SessionDisplayMode::Detailed),
        ],
        move |v| st_display_mode.set_session_display_mode(v),
    );
    let st_md_label = state.clone();
    let st_md_label_t = state.clone();
    let st_md_sub = state.clone();
    let st_md_sub_t = state.clone();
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
                    text(move || st_md_label_t.t("settings.markdown"))
                        .text_size(px(13.5))
                        .text_color(move || st_md_label.palette.get().foreground),
                )
                .child(
                    text(move || st_md_sub_t.t("settings.markdownDesc"))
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
                    st_md_btn.show_toast(st_md_btn.t_untracked(if next {
                        "settings.mdEnabledToast"
                    } else {
                        "settings.mdDisabledToast"
                    }));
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
                    text({
                        let st = st_md_btn_text.clone();
                        move || {
                            if st.render_markdown.get() {
                                st.t("common.on")
                            } else {
                                st.t("common.off")
                            }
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
            .child(lang_row)
            .child(interface_row)
            .child(motion_row)
            .child(agent_anim_row)
            .child(send_mode_row)
            .child(display_mode_row)
            .child(md_row),
    );

    // --- Claude hooks card ---
    let st_hooks_text = state.clone();
    let st_hooks_text_t = state.clone();
    let st_hooks_sub = state.clone();
    let st_hooks_sub_t = state.clone();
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
                                text(move || st_hooks_text_t.t("settings.hooksTitle"))
                                    .text_size(px(13.5))
                                    .text_color(move || st_hooks_text.palette.get().foreground),
                            )
                            .child(
                                text(move || st_hooks_sub_t.t("settings.hooksDesc"))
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
                                toggle_open.show_toast(toggle_open.t_untracked(if on {
                                    "settings.hooksEnabledToast"
                                } else {
                                    "settings.hooksDisabledToast"
                                }));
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
                                text({
                                    let st = st_hooks_btn_text.clone();
                                    move || {
                                        if st.claude_hooks_enabled.get() {
                                            st.t("common.on")
                                        } else {
                                            st.t("common.off")
                                        }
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
    let st_key_title_t = state.clone();
    let st_key_sub = state.clone();
    let st_key_sub_t = state.clone();
    let st_key_box = state.clone();
    let st_key_value = state.clone();
    let st_key_fp = state.clone();
    let st_key_copy = state.clone();
    let st_key_copy_t = state.clone();
    let st_key_copy_bg = state.clone();
    let st_key_copy_fg = state.clone();
    let st_key_regen = state.clone();
    let st_key_regen_t = state.clone();
    let st_key_regen_bg = state.clone();
    let st_key_regen_fg = state.clone();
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
                        text(move || st_key_title_t.t("settings.sshKeyTitle"))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(13.5))
                            .text_color(move || st_key_title.palette.get().foreground),
                    )
                    .child(
                        text(move || st_key_sub_t.t("settings.sshKeyDesc"))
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
                    .child(view().flex_1().child(press_fx(
                        view()
                            .role(AccessibilityRole::Button)
                            .h(px(32.0))
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_1()
                            .style_with(move |s| {
                                let p = st_key_copy_bg.palette.get();
                                s.bg(if p.dark { white_a(0.08) } else { p.field_bg })
                                    .border_color(p.glass_border)
                            })
                            .on_press(move || st_key_copy.copy_pub_key())
                            .child(
                                text(move || st_key_copy_t.t("settings.sshKeyCopy"))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_size(px(12.5))
                                    .text_color(move || st_key_copy_fg.palette.get().fg_secondary),
                            ),
                        state,
                        0.94,
                        0.88,
                    )))
                    .child(view().flex_1().child(press_fx(
                        view()
                            .role(AccessibilityRole::Button)
                            .h(px(32.0))
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_1()
                            .style_with(move |s| {
                                let p = st_key_regen_bg.palette.get();
                                s.bg(with_alpha(p.error, if p.dark { 0.18 } else { 0.11 }))
                                    .border_color(with_alpha(p.error, 0.38))
                            })
                            .on_press(move || st_key_regen.request_regenerate_pub_key())
                            .child(
                                text(move || st_key_regen_t.t("settings.sshKeyRegen"))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_size(px(12.5))
                                    .text_color(move || st_key_regen_fg.palette.get().error),
                            ),
                        state,
                        0.94,
                        0.88,
                    ))),
            ),
    );

    // --- App update card (localized status, inline progress bar, channel badge) ---
    let st_upd_title = state.clone();
    let st_upd_title_t = state.clone();
    let st_upd_badge = state.clone();
    let st_upd_badge_c = state.clone();
    let st_upd_sub = state.clone();
    let st_upd_meta = state.clone();
    let st_upd_prog = state.clone();
    let st_upd_btn = state.clone();
    let st_upd_btn_text = state.clone();
    let st_upd_btn_color = state.clone();
    let st_upd_tap = state.clone();
    let st_upd_card_tap = state.clone();
    let update_card = content_card(
        state,
        CardRim::Default,
        view()
            .p(px(14.0))
            .gap(px(10.0))
            .on_press(move || {
                if !matches!(st_upd_card_tap.update_state.get_untracked(), UpdateState::Idle) {
                    st_upd_card_tap.update_sheet_open.set(true);
                }
            })
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        view()
                            .flex_1()
                            .gap(px(3.0))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        text(move || st_upd_title_t.t("update.title"))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(px(13.5))
                                            .text_color(move || st_upd_title.palette.get().foreground),
                                    )
                                    .child(dynamic(move || {
                                        if !st_upd_badge.update_state.get().has_attention_badge() {
                                            return None;
                                        }
                                        let st_dot = st_upd_badge_c.clone();
                                        Some(
                                            view()
                                                .w(px(7.0))
                                                .h(px(7.0))
                                                .rounded_full()
                                                .bg(move || {
                                                    let p = st_dot.palette.get();
                                                    match st_dot.update_state.get() {
                                                        UpdateState::PermissionRequired { .. } => p.blocked,
                                                        UpdateState::ReadyToInstall { .. } => p.done,
                                                        _ => p.primary,
                                                    }
                                                }),
                                        )
                                    })),
                            )
                            .child(
                                text({
                                    let st_upd_sub_t = st_upd_sub.clone();
                                    move || {
                                    let st = &st_upd_sub_t;
                                    match st.update_state.get() {
                                        UpdateState::Idle => st.tf(
                                            "update.currentVersion",
                                            &[("ver", crate::updater::display_version())],
                                        ),
                                        UpdateState::Unavailable => {
                                            st.t("update.unavailable").to_owned()
                                        }
                                        UpdateState::Checking { used_fallback } => {
                                            if used_fallback {
                                                st.t("update.checkingFallback").to_owned()
                                            } else {
                                                st.t("update.checking").to_owned()
                                            }
                                        }
                                        UpdateState::UpToDate { .. } => {
                                            format!(
                                                "v{} · {}",
                                                crate::updater::display_version(),
                                                st.t("update.upToDate")
                                            )
                                        }
                                        UpdateState::Available { version, .. } => st.tf(
                                            "update.availableSummary",
                                            &[("ver", &version)],
                                        ),
                                        UpdateState::Downloading {
                                            received, total, ..
                                        } => {
                                            if total > 0 {
                                                let pct = progress_percent(received, total).to_string();
                                                st.tf(
                                                    "update.downloadingCard",
                                                    &[
                                                        ("pct", &pct),
                                                        ("received", &format_bytes(received)),
                                                        ("total", &format_bytes(total)),
                                                    ],
                                                )
                                            } else {
                                                st.tf(
                                                    "update.downloadingCardUnknown",
                                                    &[("received", &format_bytes(received))],
                                                )
                                            }
                                        }
                                        UpdateState::Verifying { .. } => {
                                            st.t("update.verifying").to_owned()
                                        }
                                        UpdateState::Installing { .. } => {
                                            st.t("update.installing").to_owned()
                                        }
                                        UpdateState::ReadyToInstall { version, .. }
                                        | UpdateState::InstallerLaunched { version, .. } => st.tf(
                                            "update.readyTitle",
                                            &[("ver", &version)],
                                        ),
                                        UpdateState::PermissionRequired { version, .. } => st.tf(
                                            "update.permissionCardSummary",
                                            &[("ver", &version)],
                                        ),
                                        UpdateState::Failed { message, .. } => st.tf(
                                            "update.failedCardSummary",
                                            &[("err", &message)],
                                        ),
                                    }
                                    }
                                })
                                .text_size(px(11.5))
                                .number_of_lines(2)
                                .text_color(move || st_upd_sub.palette.get().fg_muted),
                            )
                            .child(dynamic(move || {
                                let st = &st_upd_meta;
                                let ts = st.last_update_check_ts.get();
                                let channel = match st.update_state.get() {
                                    UpdateState::UpToDate { channel }
                                    | UpdateState::Available { channel, .. }
                                    | UpdateState::Downloading { channel, .. }
                                    | UpdateState::ReadyToInstall { channel, .. }
                                    | UpdateState::PermissionRequired { channel, .. }
                                    | UpdateState::InstallerLaunched { channel, .. } => {
                                        Some(channel)
                                    }
                                    _ => None,
                                };
                                if ts.is_none() && channel.is_none() {
                                    return None;
                                }
                                let mut parts = Vec::new();
                                if let Some(ch) = channel {
                                    let key = match ch {
                                        UpdateChannel::Mirror => "update.channelMirror",
                                        UpdateChannel::GitHub => "update.channelGitHub",
                                    };
                                    parts.push(st.t(key).to_owned());
                                }
                                if let Some(t) = ts {
                                    let rel = format_relative_time(
                                        st.locale(),
                                        t,
                                        chrono::Utc::now().timestamp(),
                                    );
                                    parts.push(st.tf("update.lastChecked", &[("time", &rel)]));
                                }
                                let st_c = st.clone();
                                let skipped = st.skipped_update_version.get();
                                let st_skip_chip = st.clone();
                                let st_skip_btn = st.clone();
                                let st_skip_btn_t = st.clone();
                                let st_skip_go = st.clone();
                                let mut meta_col = view().gap(px(4.0)).child(
                                    text(parts.join(" · "))
                                        .font_family(FONT_MONO)
                                        .text_size(px(10.5))
                                        .text_color(move || st_c.palette.get().fg_dim),
                                );
                                if let Some(sv) = skipped {
                                    meta_col = meta_col.child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                text(st.tf("update.skippedBadge", &[("ver", &sv)]))
                                                    .font_family(FONT_MONO)
                                                    .text_size(px(10.5))
                                                    .text_color(move || st_skip_chip.palette.get().fg_muted),
                                            )
                                            .child(press_fx(
                                                view()
                                                    .role(AccessibilityRole::Button)
                                                    .on_press(move || st_skip_go.clear_skipped_update())
                                                    .child(
                                                        text(move || st_skip_btn_t.t("update.clearSkipped"))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_size(px(10.5))
                                                            .text_color(move || st_skip_btn.palette.get().primary),
                                                    ),
                                                st,
                                                0.94,
                                                0.75,
                                            )),
                                    );
                                }
                                Some(meta_col)
                            })),
                    )
                    .child(press_fx(
                        view()
                            .role(AccessibilityRole::Button)
                            .on_press(move || match st_upd_tap.update_state.get_untracked() {
                                UpdateState::Idle | UpdateState::UpToDate { .. } => {
                                    st_upd_tap.check_for_update(false);
                                }
                                _ => st_upd_tap.open_update_sheet_or_check(),
                            })
                            .px(px(12.0))
                            .h(px(28.0))
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_1()
                            .style_with(move |s| {
                                let p = st_upd_btn.palette.get();
                                let cur = st_upd_btn.update_state.get();
                                let (bg, border) = match cur {
                                    UpdateState::Checking { .. }
                                    | UpdateState::Downloading { .. }
                                    | UpdateState::Verifying { .. }
                                    | UpdateState::Installing { .. } => {
                                        (p.field_bg, p.separator)
                                    }
                                    UpdateState::PermissionRequired { .. } => (
                                        with_alpha(p.blocked, 0.16),
                                        with_alpha(p.blocked, 0.45),
                                    ),
                                    UpdateState::ReadyToInstall { .. }
                                    | UpdateState::InstallerLaunched { .. } => (
                                        with_alpha(p.done, 0.16),
                                        with_alpha(p.done, 0.45),
                                    ),
                                    UpdateState::Failed { .. } => (
                                        with_alpha(p.error, 0.14),
                                        with_alpha(p.error, 0.38),
                                    ),
                                    _ => (
                                        with_alpha(p.primary, 0.16),
                                        with_alpha(p.primary, 0.45),
                                    ),
                                };
                                s.bg(bg).border_color(border)
                            })
                            .child(
                                text(move || {
                                    let st = &st_upd_btn_text;
                                    match st.update_state.get() {
                                        UpdateState::Checking { .. } => st.t("update.checking"),
                                        UpdateState::Downloading { .. }
                                        | UpdateState::Verifying { .. }
                                        | UpdateState::Installing { .. } => {
                                            st.t("update.viewProgress")
                                        }
                                        UpdateState::Available { .. } => st.t("update.viewDetails"),
                                        UpdateState::ReadyToInstall { .. }
                                        | UpdateState::InstallerLaunched { .. } => {
                                            st.t("update.install")
                                        }
                                        UpdateState::PermissionRequired { .. } => {
                                            st.t("update.goAuthorize")
                                        }
                                        UpdateState::Failed { .. } => st.t("common.retry"),
                                        UpdateState::Idle
                                        | UpdateState::UpToDate { .. }
                                        | UpdateState::Unavailable => st.t("update.check"),
                                    }
                                })
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(12.0))
                                .text_color(move || {
                                    let p = st_upd_btn_color.palette.get();
                                    match st_upd_btn_color.update_state.get() {
                                        UpdateState::Checking { .. }
                                        | UpdateState::Downloading { .. }
                                        | UpdateState::Verifying { .. }
                                        | UpdateState::Installing { .. } => p.fg_muted,
                                        UpdateState::PermissionRequired { .. } => p.blocked,
                                        UpdateState::ReadyToInstall { .. }
                                        | UpdateState::InstallerLaunched { .. } => p.done,
                                        UpdateState::Failed { .. } => p.error,
                                        _ => p.primary,
                                    }
                                }),
                            ),
                        state,
                        0.94,
                        1.0,
                    )),
            )
            .child(dynamic(move || {
                let st = &st_upd_prog;
                let (frac, indeterminate) = match st.update_state.get() {
                    UpdateState::Downloading {
                        received, total, ..
                    } => (progress_fraction(received, total).clamp(0.02, 1.0), total == 0),
                    UpdateState::Verifying { .. } => (0.42, true),
                    _ => return None,
                };
                let st_track = st.clone();
                let st_fill = st.clone();
                let st_motion = st.clone();
                let w = if indeterminate { 0.42 } else { frac };
                Some(
                    view()
                        .w(relative(1.0))
                        .h(px(5.0))
                        .rounded_full()
                        .border_curve(BorderCurve::Circular)
                        .overflow_hidden()
                        .bg(move || st_track.palette.get().field_bg)
                        .child(
                            view()
                                .h(relative(1.0))
                                .w(relative(w))
                                .rounded_full()
                                .border_curve(BorderCurve::Circular)
                                .style_with(move |s| {
                                    let p = st_fill.palette.get();
                                    s.bg(if indeterminate {
                                        with_alpha(p.primary, 0.65)
                                    } else {
                                        p.primary
                                    })
                                })
                                .transition()
                                .duration(move || scaled_ms(st_motion.motion_mode.get(), 140.0))
                                .ease_bezier(0.22, 1.0, 0.36, 1.0),
                        ),
                )
            })),
    );

    let content = view()
        .gap(px(10.0))
        .child(section_header(state, "settings.secAppearance"))
        .child(wallpapers_card)
        .child(sliders_card)
        .child(style_card)
        .child(view().pt(px(6.0)).child(section_header(state, "settings.secSession")))
        .child(hooks_card)
        .child(view().pt(px(6.0)).child(section_header(state, "settings.secConnection")))
        .child(ssh_key_card)
        .child(view().pt(px(6.0)).child(section_header(state, "settings.secAbout")))
        .child(update_card);

    let st_sheet_title = state.clone();
    bottom_sheet_dyn(
        state,
        state.settings_open,
        progress,
        move || st_sheet_title.t("settings.title"),
        content,
    )
}

/// Secondary confirmation before replacing the device SSH identity key.
pub fn regen_key_confirm_dialog(state: &AppState, progress: AnimatedValue) -> View {
    let st_confirm = state.clone();
    let st_t = state.clone();
    let st_m = state.clone();
    let st_ok = state.clone();
    let st_cancel = state.clone();
    confirm_dialog_dyn(
        state,
        state.regen_key_confirm_open,
        progress,
        move || st_t.t("settings.regenTitle"),
        move || st_m.t("settings.regenMessage").to_owned(),
        move || st_ok.t("settings.regenConfirm"),
        move || st_cancel.t("common.cancel"),
        PillTone::Danger,
        move || st_confirm.confirm_regenerate_pub_key(),
    )
}
