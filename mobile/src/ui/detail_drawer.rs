//! Right-side slide-out Liquid Glass inspector drawer for Chat tool calls
//! (`Edit` diffs, `Bash` shell commands, `Read` outputs, etc.) so inspecting
//! files or command output never jumps away from the active conversation.
//!
//! Supports 1:1 finger-tracked horizontal swipe-right to dismiss via NSH's
//! native `TouchClaim::on_pan(PanActivation::horizontal(...).direction(Right))`.

use nsh_core::element::{ResponderEvent, TouchClaim};
use nsh_core::prelude::*;
use nsh_core::{PanActivation, PanDirection};

use crate::anim::Anim;
use crate::models::ToolStatus;
use crate::state::{AppState, ToolDetailTab};
use crate::theme::{FONT_MONO, motion_enabled, radius, rgba_u8, spring_for, white_a, with_alpha};
use crate::ui::icons::{IconName, icon};
use crate::ui::{
    CardRim, GlassOpts, PillTone, action_pill, action_pill_icon, content_card, glass_surface,
    press_fx,
};
use crate::views::code_diff::diff_row;

pub const DETAIL_OPEN_DISTANCE: f32 = 460.0;

pub fn drawer_width() -> f32 {
    (window().width.0 * 0.90).clamp(320.0, 440.0)
}

fn close_circle(state: &AppState, on_press: impl Fn() + 'static) -> View {
    let st_bg = state.clone();
    let st_fg = state.clone();
    press_fx(
        view()
            .role(AccessibilityRole::Button)
            .label("关闭详情")
            .items_center()
            .justify_center()
            .w(px(30.0))
            .h(px(30.0))
            .rounded_full()
            .on_press(move || on_press())
            .style_with(move |s| {
                let p = st_bg.palette.get();
                let bg = if p.dark {
                    rgba_u8(255, 255, 255, 0.12)
                } else {
                    rgba_u8(120, 120, 128, 0.14)
                };
                s.bg(bg).border(px(0.0))
            })
            .child(icon(IconName::Close, 15.0, move || {
                st_fg.palette.get().fg_secondary
            })),
        state,
        0.9,
        0.8,
    )
}

pub fn detail_drawer(state: &AppState, anim: Anim) -> View {

    let st_root = state.clone();
    let st_scrim = state.clone();
    let st_scrim_blur = state.clone();
    let st_scrim_press = state.clone();

    let scrim = view()
        .absolute()
        .inset_0()
        .bg(move || st_scrim.palette.get().scrim)
        .bind_opacity(&anim.detail_drawer)
        .style_with(move |s| {
            if st_scrim_blur.detail_drawer_open.get() && st_scrim_blur.glass_blur_px.get() > 0.0 {
                let r = (st_scrim_blur.glass_blur_px.get() * 0.35).round().max(2.0);
                s.backdrop_blur(px(r))
            } else {
                s
            }
        })
        .on_press(move || {
            st_scrim_press.close_detail_drawer();
        });

    let st_handle = state.clone();
    let grab_handle = view()
        .w(px(14.0))
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .child(
            view()
                .w(px(4.0))
                .h(px(40.0))
                .rounded_full()
                .bg(move || {
                    let p = st_handle.palette.get();
                    if p.dark {
                        white_a(0.30)
                    } else {
                        rgba_u8(15, 23, 42, 0.20)
                    }
                }),
        );

    let st_body = state.clone();
    let body = dynamic(move || {
        let Some(item) = st_body.detail_drawer_item.get() else {
            return view().flex_1();
        };

        let status_label = match item.status {
            ToolStatus::Running => "运行中",
            ToolStatus::Error => "出错",
            ToolStatus::Done => "已完成",
        };
        let st_dot = st_body.clone();
        let st_title = st_body.clone();
        let st_status_bg = st_body.clone();
        let st_status_txt = st_body.clone();
        let st_close = st_body.clone();
        let st_sep = st_body.clone();
        let tool_name = item.name.clone();
        let tool_status = item.status;
        let summary_text = item.summary.clone();

        let header = view()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        view()
                            .w(px(8.0))
                            .h(px(8.0))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(move || {
                                let p = st_dot.palette.get();
                                match tool_name.as_str() {
                                    "Edit" => p.blocked,
                                    "Bash" => p.done,
                                    _ => p.primary,
                                }
                            }),
                    )
                    .child(
                        text(item.name.clone())
                            .font_family(FONT_MONO)
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(16.0))
                            .flex_shrink_0()
                            .text_color(move || st_title.palette.get().foreground),
                    )
                    .child(
                        view()
                            .px(px(8.0))
                            .h(px(20.0))
                            .rounded_full()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .style_with(move |s| {
                                let p = st_status_bg.palette.get();
                                let col = match tool_status {
                                    ToolStatus::Running => p.primary,
                                    ToolStatus::Error => p.error,
                                    ToolStatus::Done => p.done,
                                };
                                s.bg(with_alpha(col, 0.14))
                            })
                            .child(
                                text(status_label)
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(move || {
                                        let p = st_status_txt.palette.get();
                                        match tool_status {
                                            ToolStatus::Running => p.primary,
                                            ToolStatus::Error => p.error,
                                            ToolStatus::Done => p.done,
                                        }
                                    }),
                            ),
                    ),
            )
            .child(close_circle(&st_body, move || {
                st_close.close_detail_drawer();
            }));

        let st_sum = st_body.clone();
        let st_sum_bg = st_body.clone();
        let summary_block = view()
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(radius::FIELD))
            .style_with(move |s| {
                let p = st_sum_bg.palette.get();
                s.bg(if p.dark {
                    rgba_u8(28, 28, 32, 0.72)
                } else {
                    rgba_u8(255, 255, 255, 0.74)
                })
            })
            .child(
                text(summary_text)
                    .font_family(FONT_MONO)
                    .text_size(px(12.0))
                    .line_height(px(18.0))
                    .text_color(move || st_sum.palette.get().foreground),
            );

        let matched_file = item.file_id.as_ref().and_then(|fid| {
            st_body
                .changed_files
                .get()
                .into_iter()
                .find(|f| f.id == *fid)
        });

        let mut children: Vec<AnyElement> = vec![header.into_element(), summary_block.into_element()];

        if matched_file.is_some() {
            let st_track = st_body.clone();
            let active_tab = item.tab;
            let mut seg_btns: Vec<View> = Vec::with_capacity(2);
            for (tab, label) in [(ToolDetailTab::Diff, "Diff"), (ToolDetailTab::Output, "输出")] {
                let on = active_tab == tab;
                let st_b = st_body.clone();
                let st_t = st_body.clone();
                let st_p = st_body.clone();
                seg_btns.push(press_fx(
                    view()
                        .role(AccessibilityRole::Button)
                        .label(label)
                        .flex_1()
                        .h(px(30.0))
                        .rounded_full()
                        .items_center()
                        .justify_center()
                        .on_press(move || st_p.set_detail_tab(tab))
                        .style_with(move |s| {
                            let p = st_b.palette.get();
                            if on {
                                s.bg(if p.dark {
                                    rgba_u8(255, 255, 255, 0.16)
                                } else {
                                    rgba_u8(255, 255, 255, 0.94)
                                })
                            } else {
                                s.bg(transparent_black())
                            }
                        })
                        .child(
                            text(label)
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(12.5))
                                .text_color(move || {
                                    let p = st_t.palette.get();
                                    if on { p.primary } else { p.fg_muted }
                                }),
                        ),
                    &st_body,
                    0.96,
                    1.0,
                ));
            }
            children.push(
                view()
                    .flex_row()
                    .p(px(3.0))
                    .rounded_full()
                    .style_with(move |s| {
                        let p = st_track.palette.get();
                        s.bg(if p.dark {
                            rgba_u8(28, 28, 32, 0.66)
                        } else {
                            rgba_u8(255, 255, 255, 0.56)
                        })
                    })
                    .children(seg_btns)
                    .into_element(),
            );
        }

        children.push(
            view()
                .h(px(1.0))
                .bg(move || st_sep.palette.get().separator)
                .into_element(),
        );

        let show_diff = matched_file.is_some() && item.tab == ToolDetailTab::Diff;
        if show_diff && let Some(file) = matched_file {
            let st_path = st_body.clone();
            let st_add = st_body.clone();
            let st_del = st_body.clone();
            let st_stage = st_body.clone();
            let st_discard = st_body.clone();
            let st_open_code = st_body.clone();
            let fid_stage = file.id.clone();
            let fid_discard = file.id.clone();
            let fid_code = file.id.clone();
            let stage_label = if file.staged { "取消暂存" } else { "暂存" };
            let rows: Vec<View> = file
                .lines
                .iter()
                .map(|line| diff_row(&st_body, line))
                .collect();

            let diff_card = content_card(
                &st_body,
                CardRim::Default,
                view()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .px(px(12.0))
                            .py(px(8.0))
                            .child(
                                text(file.path.clone())
                                    .font_family(FONT_MONO)
                                    .text_size(px(11.5))
                                    .flex_1()
                                    .number_of_lines(1)
                                    .text_color(move || st_path.palette.get().fg_secondary),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .flex_shrink_0()
                                    .child(
                                        text(format!("+{}", file.added))
                                            .font_family(FONT_MONO)
                                            .text_size(px(11.0))
                                            .text_color(move || st_add.palette.get().git_add),
                                    )
                                    .child(
                                        text(format!("-{}", file.removed))
                                            .font_family(FONT_MONO)
                                            .text_size(px(11.0))
                                            .text_color(move || st_del.palette.get().git_del),
                                    ),
                            ),
                    )
                    .child(
                        scroll()
                            .flex_1()
                            .min_h(px(0.0))
                            .scrollbar(false)
                            .child(
                                scroll()
                                    .horizontal()
                                    .scrollbar(false)
                                    .child(view().py(px(6.0)).children(rows)),
                            ),
                    ),
            )
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden();

            let footer = view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(action_pill(
                            &st_body,
                            stage_label,
                            PillTone::Green,
                            true,
                            false,
                            move || st_stage.toggle_stage_file(&fid_stage),
                        ))
                        .child(action_pill(
                            &st_body,
                            "丢弃",
                            PillTone::Danger,
                            true,
                            false,
                            move || {
                                st_discard.discard_file(&fid_discard);
                                st_discard.close_detail_drawer();
                            },
                        )),
                )
                .child(action_pill_icon(
                    &st_body,
                    "代码页",
                    IconName::ChevronRight,
                    true,
                    PillTone::Neutral,
                    true,
                    false,
                    move || st_open_code.open_diff_file(&fid_code),
                ));

            children.push(diff_card.into_element());
            children.push(footer.into_element());
        } else {
            let output_text = if item.output.trim().is_empty() {
                "(暂无输出)".to_owned()
            } else {
                item.output.clone()
            };
            let copy_payload = if item.output.trim().is_empty() {
                item.summary.clone()
            } else {
                format!("$ {}\n{}", item.summary, item.output)
            };
            let st_out = st_body.clone();
            let st_copy = st_body.clone();
            let out_card = content_card(
                &st_body,
                CardRim::Default,
                scroll()
                    .flex_1()
                    .min_h(px(0.0))
                    .scrollbar(false)
                    .child(
                        view().p(px(12.0)).child(
                            text(output_text)
                                .font_family(FONT_MONO)
                                .text_size(px(12.0))
                                .line_height(px(19.0))
                                .text_color(move || st_out.palette.get().foreground),
                        ),
                    ),
            )
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden();

            let footer = view()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .child(action_pill(
                    &st_body,
                    "复制内容",
                    PillTone::Primary,
                    true,
                    true,
                    move || {
                        let _ = set_clipboard_text(copy_payload.clone());
                        st_copy.show_toast("已复制到剪贴板");
                    },
                ));

            children.push(out_card.into_element());
            children.push(footer.into_element());
        }

        view().flex_1().min_h(px(0.0)).gap(px(10.0)).children(children)
    });

    let st_pad_top = state.clone();
    let st_pad_bottom = state.clone();
    let inner = view()
        .flex_1()
        .flex_row()
        .items_stretch()
        .pr(px(14.0))
        .pl(px(4.0))
        .pt(move || {
            let _ = &st_pad_top;
            px((safe_area().top.0 + 10.0).max(16.0))
        })
        .pb(move || {
            let _ = &st_pad_bottom;
            px((safe_area().bottom.0 + 14.0).max(20.0))
        })
        .child(grab_handle)
        .child(body);

    let st_frost = state.clone();
    let glass = glass_surface(
        state,
        GlassOpts::new(28.0)
            .strong()
            .left_only()
            .native_glass()
            .frosted(move || st_frost.detail_drawer_open.get()),
        inner,
    )
    .w(relative(1.0))
    .h(relative(1.0));

    let st_rel = state.clone();
    let st_term = state.clone();
    let anim_move = anim;
    let anim_rel = anim;
    let anim_term = anim;
    let panel = view()
        .relative()
        .z_index(2)
        .w(move || px(drawer_width()))
        .h(relative(1.0))
        .bind_translate_x(
            &anim
                .detail_drawer
                .interpolate(&[0.0, 1.0], &[DETAIL_OPEN_DISTANCE, 0.0]),
        )
        .bind_opacity(&anim.detail_drawer.interpolate(&[0.0, 1.0], &[0.88, 1.0]))
        .claim_touches(TouchClaim::on_pan(
            PanActivation::horizontal(px(10.0), px(12.0)).direction(PanDirection::Right),
        ))
        .on_responder_move(move |e: &ResponderEvent| {
            // 1:1 instant finger tracking — progress follows the finger directly.
            let dx = e.gesture.delta.x.0.max(0.0);
            let progress = (1.0 - dx / DETAIL_OPEN_DISTANCE).clamp(0.0, 1.0);
            anim_move.detail_drawer.set(progress);
        })
        .on_responder_release(move |e: &ResponderEvent| {
            let dx = e.gesture.delta.x.0;
            let vx = e.gesture.vx;
            let mode = st_rel.motion_mode.get_untracked();
            if dx > 90.0 || vx > 450.0 {
                st_rel.close_detail_drawer();
            } else if motion_enabled(mode) {
                let _ = anim_rel.detail_drawer.spring(1.0, spring_for(mode, "liquid"));
            } else {
                anim_rel.detail_drawer.set(1.0);
            }
        })
        .on_responder_terminate(move |_: &ResponderEvent| {
            let mode = st_term.motion_mode.get_untracked();
            if motion_enabled(mode) {
                let _ = anim_term.detail_drawer.spring(1.0, spring_for(mode, "liquid"));
            } else {
                anim_term.detail_drawer.set(1.0);
            }
        })
        .child(glass);

    view()
        .absolute()
        .inset_0()
        .flex_row()
        .justify_end()
        .z_index(62)
        .pointer_events(move || {
            if st_root.detail_drawer_open.get() {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .child(scrim)
        .child(panel)
}
