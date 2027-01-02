//! Code / Diff workspace: project summary bar with sliding [文件 | Diff] lens,
//! cross-sliding panes, horizontal no-wrap diff island, files tree, action
//! strip and the commit sheet.

use nsh_core::element::input;
use nsh_core::prelude::*;

use crate::anim::Anim;
use crate::models::{CodeMode, DiffLine, DiffLineKind};
use crate::state::AppState;
use crate::theme::{
    FONT_MONO, allow_box_shadows, black_a, radius, rgba_u8, with_alpha,
};
use crate::ui::icons::{IconName, icon};
use crate::ui::{
    CardRim, GlassOpts, PillTone, action_pill, bottom_sheet_dyn, box_shadow, content_card,
    glass_surface, overlay_open, press_fx, project_badge,
};

pub fn diff_row(state: &AppState, l: &DiffLine) -> View {
    diff_row_with_num_width(state, l, 32.0)
}

pub fn diff_row_with_num_width(state: &AppState, l: &DiffLine, num_w: f32) -> View {
    let kind = l.kind;
    let prefix = match kind {
        DiffLineKind::Add => "+",
        DiffLineKind::Del => "-",
        DiffLineKind::Ctx => " ",
    };
    let no = match kind {
        DiffLineKind::Del => l.old_no,
        _ => l.new_no.or(l.old_no),
    };
    let no_text = match no {
        Some(n) => format!("{n}"),
        None => String::new(),
    };
    let text_value = if l.text.is_empty() {
        " ".to_owned()
    } else {
        l.text.clone()
    };

    let st_style = state.clone();
    let st_num = state.clone();
    let st_pfx = state.clone();
    let st_txt = state.clone();
    let fg_for = move |p: &crate::theme::Palette| match kind {
        DiffLineKind::Add => p.git_add,
        DiffLineKind::Del => p.git_del,
        DiffLineKind::Ctx => p.fg_secondary,
    };
    view()
        .flex_row()
        .items_start()
        .px(px(8.0))
        .py(px(2.0))
        .gap(px(6.0))
        .style_with(move |s| {
            let p = st_style.palette.get();
            let bg = match kind {
                DiffLineKind::Add => {
                    with_alpha(p.git_add, if p.dark { 0.14 } else { 0.12 })
                }
                DiffLineKind::Del => {
                    with_alpha(p.git_del, if p.dark { 0.15 } else { 0.11 })
                }
                DiffLineKind::Ctx => transparent_black(),
            };
            s.bg(bg)
        })
        .child(
            view()
                .flex_shrink_0()
                .w(px(num_w))
                .items_end()
                .child(
                    text(no_text)
                        .font_family(FONT_MONO)
                        .text_size(px(10.5))
                        .line_height(px(18.0))
                        .text_color(move || {
                            let p = st_num.palette.get();
                            if kind == DiffLineKind::Ctx {
                                p.fg_dim
                            } else {
                                fg_for(&p)
                            }
                        }),
                ),
        )
        .child(
            text(prefix)
                .font_family(FONT_MONO)
                .flex_shrink_0()
                .w(px(10.0))
                .text_size(px(11.5))
                .line_height(px(18.0))
                .text_color(move || fg_for(&st_pfx.palette.get())),
        )
        .child(
            text(text_value)
                .font_family(FONT_MONO)
                .flex_shrink_0()
                .text_size(px(11.5))
                .line_height(px(18.0))
                .number_of_lines(1)
                .text_color(move || fg_for(&st_txt.palette.get())),
        )
}

pub fn code_diff(state: &AppState, anim: Anim, compact: bool) -> View {
    let st_totals_add = state.clone();
    let st_totals_del = state.clone();
    let st_badge = state.clone();
    let st_title = state.clone();
    let st_main = state.clone();
    let st_add = state.clone();
    let st_del = state.clone();
    let st_lens = state.clone();
    let st_files_press = state.clone();
    let st_diff_press = state.clone();
    let st_files_text = state.clone();
    let st_diff_text = state.clone();

    let lens_thumb = view()
        .absolute()
        .left_0()
        .top_0()
        .w(px(52.0))
        .h(px(30.0))
        .rounded_full()
        .border_1()
        .pointer_events(PointerEvents::None)
        .bind_translate_x(&anim.code_mode.interpolate(&[0.0, 1.0], &[0.0, 52.0]))
        .style_with(move |s| {
            let p = st_lens.palette.get();
            let bg = if p.dark {
                rgba_u8(255, 255, 255, 0.20)
            } else {
                rgba_u8(255, 255, 255, 0.94)
            };
            let border = if p.dark {
                rgba_u8(255, 255, 255, 0.16)
            } else {
                rgba_u8(15, 23, 42, 0.08)
            };
            let shadow = if allow_box_shadows() {
                vec![box_shadow(
                    0.0,
                    1.0,
                    4.0,
                    0.0,
                    black_a(if p.dark { 0.28 } else { 0.12 }),
                    false,
                )]
            } else {
                Vec::new()
            };
            s.bg(bg).border_color(border).shadow(shadow)
        });

    let st_files_lbl = state.clone();
    let st_files_a11y = state.clone();
    let st_files_color = state.clone();
    let files_btn = press_fx(
        view()
            .role(AccessibilityRole::Button)
            .label(move || st_files_a11y.t("code.files"))
            .items_center()
            .justify_center()
            .w(px(52.0))
            .h(px(30.0))
            .rounded_full()
            .on_press(move || st_files_press.code_mode.set(CodeMode::Files))
            .child(
                text(move || st_files_lbl.t("code.files"))
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(12.5))
                    .line_height(px(16.0))
                    .text_color(move || {
                        let p = st_files_color.palette.get();
                        if st_files_color.code_mode.get() == CodeMode::Files {
                            if p.dark { p.foreground } else { p.primary }
                        } else {
                            p.fg_muted
                        }
                    }),
            ),
        state,
        0.95,
        1.0,
    );
    let st_diff_lbl = state.clone();
    let st_diff_a11y = state.clone();
    let st_diff_color = state.clone();
    let diff_btn = press_fx(
        view()
            .role(AccessibilityRole::Button)
            .label(move || st_diff_a11y.t("code.diff"))
            .items_center()
            .justify_center()
            .w(px(52.0))
            .h(px(30.0))
            .rounded_full()
            .on_press(move || st_diff_press.code_mode.set(CodeMode::Diff))
            .child(
                text(move || st_diff_lbl.t("code.diff"))
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(12.5))
                    .line_height(px(16.0))
                    .text_color(move || {
                        let p = st_diff_color.palette.get();
                        if st_diff_color.code_mode.get() == CodeMode::Diff {
                            if p.dark { p.foreground } else { p.primary }
                        } else {
                            p.fg_muted
                        }
                    }),
            ),
        state,
        0.95,
        1.0,
    );

    // Unified iOS 26 floating glass segmented capsule matching Inbox / Hosts top bars.
    let st_frost_seg = state.clone();
    let lens = glass_surface(
        state,
        GlassOpts::new(radius::FULL).strong().frosted(move || {
            !compact
                && st_frost_seg.active_tab.get() == crate::models::MobileTab::Code
                && !overlay_open(&st_frost_seg)
        }),
        view()
            .relative()
            .w(px(104.0))
            .h(px(30.0))
            .flex_row()
            .items_center()
            .child(lens_thumb)
            .child(files_btn)
            .child(diff_btn),
    )
    .h(px(38.0))
    .w(px(112.0))
    .p(px(4.0))
    .items_center()
    .justify_center()
    .flex_shrink_0();

    let st_top_title = state.clone();
    let st_top_title_t = state.clone();
    let top_bar = view()
        .absolute()
        .left_0()
        .right_0()
        .top_0()
        .z_index(20)
        .px(px(if compact { 12.0 } else { 16.0 }))
        .pt(move || px(if compact { 10.0 } else { safe_area().top.0 + 10.0 }))
        .pb(px(12.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .pointer_events(PointerEvents::BoxNone)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(2.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            text(move || st_top_title_t.t("code.title"))
                                .font_weight(FontWeight::BOLD)
                                .text_size(px(if compact { 24.0 } else { 30.0 }))
                                .letter_spacing(px(-0.4))
                                .text_color(move || st_top_title.palette.get().foreground),
                        )
                        .child(view().flex_shrink_0().child(dynamic({
                            let st_b = st_badge.clone();
                            move || -> Option<AnyElement> {
                                let agent = st_b.active_agent.get()?;
                                let color =
                                    crate::ui::badge_color_from_hex(&agent.badge_color);
                                Some(project_badge(&agent.project_badge, color).into_element())
                            }
                        }))),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            text({
                                let st = st_main.clone();
                                move || {
                                    if st.changed_files.get().is_empty() {
                                        st.t("code.noRemoteChanges")
                                    } else {
                                        st.t("code.remoteChanges")
                                    }
                                }
                            })
                            .text_size(px(12.0))
                            .text_color(move || {
                                let p = st_main.palette.get();
                                if st_main.changed_files.get().is_empty() {
                                    p.fg_muted
                                } else {
                                    p.blocked
                                }
                            }),
                        )
                        .child(
                            text(move || {
                                let total: u32 = st_totals_add
                                    .changed_files
                                    .get()
                                    .iter()
                                    .map(|f| f.added)
                                    .sum();
                                format!("+{total}")
                            })
                            .font_family(FONT_MONO)
                            .text_size(px(11.0))
                            .text_color(move || st_add.palette.get().git_add),
                        )
                        .child(
                            text(move || {
                                let total: u32 = st_totals_del
                                    .changed_files
                                    .get()
                                    .iter()
                                    .map(|f| f.removed)
                                    .sum();
                                format!("-{total}")
                            })
                            .font_family(FONT_MONO)
                            .text_size(px(11.0))
                            .text_color(move || st_del.palette.get().git_del),
                        ),
                ),
        )
        .child(lens);
    let _ = st_title;

    // --- Diff pane ---
    let st_pills = state.clone();
    let file_pills = dynamic(move || {
        let list = st_pills.changed_files.get();
        let _p = st_pills.palette.get();
        let views: Vec<View> = list
            .iter()
            .map(|f| {
                let fid_press = f.id.clone();
                let fid_style = f.id.clone();
                let fid_name = f.id.clone();
                let name = f.name.clone();
                let status = f.status;
                let staged = f.staged;
                let st_press = st_pills.clone();
                let st_style = st_pills.clone();
                let st_name = st_pills.clone();
                let st_badge = st_pills.clone();
                let pill = view()
                    .role(AccessibilityRole::Button)
                    .label(f.name.clone())
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(12.0))
                    .flex_shrink_0()
                    .h(px(30.0))
                    .rounded_full()
                    .border_1()
                    .on_press(move || st_press.active_diff_file_id.set(fid_press.clone()))
                    .style_with(move |s| {
                        let p = st_style.palette.get();
                        let on = st_style.active_diff_file_id.get() == fid_style;
                        let bg = if on {
                            with_alpha(p.primary, if p.dark { 0.22 } else { 0.14 })
                        } else {
                            p.glass_fill
                        };
                        let border = if on {
                            with_alpha(p.primary, 0.48)
                        } else {
                            p.glass_border
                        };
                        s.bg(bg).border_color(border)
                    })
                    .child(
                        text(name)
                            .font_family(FONT_MONO)
                            .text_size(px(11.5))
                            .text_color(move || {
                                let p = st_name.palette.get();
                                if st_name.active_diff_file_id.get() == fid_name {
                                    p.foreground
                                } else {
                                    p.fg_secondary
                                }
                            }),
                    )
                    .child(
                        text(status.to_string())
                            .font_family(FONT_MONO)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(10.5))
                            .text_color(move || {
                                let p = st_badge.palette.get();
                                match status {
                                    'A' => p.git_add,
                                    'D' => p.git_del,
                                    _ => p.git_mod,
                                }
                            }),
                    );
                let pill = if staged {
                    pill.child(icon(IconName::Check, 11.0, move || {
                        st_badge.palette.get().git_add
                    }))
                } else {
                    pill
                };
                press_fx(pill, &st_pills, 0.94, 1.0)
            })
            .collect();
        view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .px(px(14.0))
            .children(views)
    });

    let st_island = state.clone();
    let island = dynamic(move || {
        let Some(file) = st_island.active_diff_file.get() else {
            let st_t = st_island.clone();
            let st_d = st_island.clone();
            let st_files_go = st_island.clone();
            let st_inbox_go = st_island.clone();
            return view().px(px(14.0)).child(
                content_card(
                    &st_island,
                    CardRim::Default,
                    view()
                        .gap(px(10.0))
                        .items_center()
                        .py(px(28.0))
                        .px(px(18.0))
                        .child(
                            text(st_island.t("code.emptyDiffTitle"))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(15.0))
                                .text_color(move || st_t.palette.get().foreground),
                        )
                        .child(
                            text(st_island.t("code.emptyDiffSub"))
                                .text_size(px(12.5))
                                .text_center()
                                .text_color(move || st_d.palette.get().fg_muted),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .pt(px(4.0))
                                .child(action_pill(
                                    &st_island,
                                    st_island.t("code.viewFiles"),
                                    PillTone::Neutral,
                                    true,
                                    false,
                                    move || st_files_go.code_mode.set(CodeMode::Files),
                                ))
                                .child(action_pill(
                                    &st_island,
                                    st_island.t("code.goInbox"),
                                    PillTone::Primary,
                                    true,
                                    false,
                                    move || st_inbox_go.switch_main_tab(crate::models::MainTab::Inbox),
                                )),
                        ),
                ),
            );
        };
        {
            let st_path = st_island.clone();
            let st_lang = st_island.clone();
            let st_lang_box = st_island.clone();
            let rows: Vec<View> = file
                .lines
                .iter()
                .map(|l| diff_row(&st_island, l))
                .collect();
            let st_island_bg = st_island.clone();
            let st_island_border = st_island.clone();
            let st_lang_text = st_island.clone();
            let st_lang_bg = st_island.clone();
            let header = view()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(14.0))
                .py(px(10.0))
                .style_with(move |s| {
                    let p = st_path.palette.get();
                    s.border_b(px(1.0)).border_b_color(p.glass_border)
                })
                .child(
                    text(file.path.clone())
                        .font_family(FONT_MONO)
                        .flex_1()
                        .text_size(px(12.0))
                        .number_of_lines(1)
                        .text_color(move || st_lang.palette.get().foreground),
                )
                .child(
                    view()
                        .px(px(8.0))
                        .h(px(20.0))
                        .justify_center()
                        .rounded(px(6.0))
                        .style_with(move |s| {
                            let p = st_lang_bg.palette.get();
                            let bg = if p.dark {
                                rgba_u8(255, 255, 255, 0.08)
                            } else {
                                rgba_u8(15, 23, 42, 0.06)
                            };
                            s.bg(bg)
                        })
                        .child(
                            text(file.lang.clone())
                                .font_family(FONT_MONO)
                                .text_size(px(10.5))
                                .text_color(move || st_lang_text.palette.get().fg_muted),
                        ),
                );
            let _ = (st_lang_box, st_island_border);

            view()
                .flex_1()
                .mx(px(14.0))
                .overflow_hidden()
                .rounded(px(radius::CARD))
                .border_1()
                .style_with(move |s| {
                    let p = st_island_bg.palette.get();
                    s.bg(p.island).border_color(p.glass_border)
                })
                .child(header)
                .child(
                    scroll()
                        .flex_1()
                        .scrollbar(false)
                        .child(
                            scroll()
                                .horizontal()
                                .scrollbar(false)
                                .child(
                                    view().py(px(8.0)).children(rows),
                                ),
                        ),
                )
        }
    });

    let st_actions = state.clone();
    let discard_armed: Signal<Option<String>> = signal(None);
    let discard_seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
    let action_strip = dynamic(move || {
        let Some(active) = st_actions.active_diff_file.get() else {
            return view();
        };
        let active_id = active.id.clone();
        let staged = active.staged;
        let stage_label = if staged {
            st_actions.t("code.unstage")
        } else {
            st_actions.t("code.stage")
        };
        let st_stage = st_actions.clone();
        let st_commit = st_actions.clone();
        let st_discard = st_actions.clone();
        let st_frost = st_actions.clone();
        let seq_dis = discard_seq.clone();
        let armed_now = discard_armed.get().as_deref() == Some(active_id.as_str());
        view()
            .items_center()
            .px(px(if compact { 10.0 } else { 14.0 }))
            .pb(move || px(if compact { 12.0 } else { safe_area().bottom.0 + 78.0 }))
            .child(
                glass_surface(
                    &st_actions,
                    GlassOpts::new(radius::FULL).strong().frosted(move || {
                        !compact
                            && st_frost.active_tab.get() == crate::models::MobileTab::Code
                            && st_frost.code_mode.get() == CodeMode::Diff
                            && !overlay_open(&st_frost)
                    }),
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(action_pill(
                            &st_actions,
                            stage_label,
                            PillTone::Green,
                            true,
                            false,
                            move || {
                                if let Some(f) = st_stage.active_diff_file.get_untracked() {
                                    st_stage.toggle_stage_file(&f.id);
                                }
                            },
                        ))
                        .child(action_pill(
                            &st_actions,
                            st_actions.t("code.commit"),
                            PillTone::Primary,
                            true,
                            false,
                            move || st_commit.commit_open.set(true),
                        ))
                        .child(action_pill(
                            &st_actions,
                            if armed_now {
                                st_actions.t("code.confirmDiscard")
                            } else {
                                st_actions.t("code.discard")
                            },
                            PillTone::Danger,
                            true,
                            armed_now,
                            move || {
                                let Some(f) = st_discard.active_diff_file.get_untracked() else {
                                    return;
                                };
                                if discard_armed.get_untracked().as_deref() == Some(f.id.as_str()) {
                                    discard_armed.set(None);
                                    st_discard.discard_file(&f.id);
                                } else {
                                    discard_armed.set(Some(f.id.clone()));
                                    let g = seq_dis.get().wrapping_add(1);
                                    seq_dis.set(g);
                                    let seq_ref = seq_dis.clone();
                                    spawn(async move {
                                        timer(std::time::Duration::from_secs(3)).await;
                                        if seq_ref.get() == g {
                                            discard_armed.set(None);
                                        }
                                    });
                                }
                            },
                        )),
                )
                .px(px(8.0))
                .py(px(6.0)),
            )
    });

    let st_diff_pe = state.clone();
    let diff_pane = view()
        .absolute()
        .inset_0()
        .pt(move || px(if compact { 68.0 } else { safe_area().top.0 + 78.0 }))
        .gap(px(10.0))
        .bind_opacity(&anim.code_mode)
        .bind_translate_x(&anim.code_mode.interpolate(&[0.0, 1.0], &[26.0, 0.0]))
        .bind_scale(&anim.code_mode.interpolate(&[0.0, 1.0], &[0.985, 1.0]))
        .pointer_events(move || {
            if st_diff_pe.code_mode.get() == CodeMode::Diff {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .child(
            scroll()
                .horizontal()
                .scrollbar(false)
                .child(file_pills),
        )
        .child(island)
        .child(action_strip);

    // --- Files pane ---
    let st_files_list = state.clone();
    let files_pane_bg = state.clone();
    let st_files_pe = state.clone();
    let files_pane = view()
        .absolute()
        .inset_0()
        .bind_opacity(&anim.code_mode.interpolate(&[0.0, 1.0], &[1.0, 0.0]))
        .bind_translate_x(&anim.code_mode.interpolate(&[0.0, 1.0], &[0.0, -26.0]))
        .bind_scale(&anim.code_mode.interpolate(&[0.0, 1.0], &[1.0, 0.985]))
        .pointer_events(move || {
            if st_files_pe.code_mode.get() == CodeMode::Files {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .child(
            scroll()
                .flex_1()
                .scrollbar(false)
                .child(
                    view()
                        .pt(move || px(if compact { 68.0 } else { safe_area().top.0 + 78.0 }))
                        .px(px(if compact { 10.0 } else { 14.0 }))
                        .pb(move || px(if compact { 14.0 } else { safe_area().bottom.0 + 84.0 }))
                        .child(dynamic(move || {
                    let files = st_files_list.changed_files.get();
                    if files.is_empty() {
                        let st_t = st_files_list.clone();
                        let st_d = st_files_list.clone();
                        return content_card(
                            &st_files_list,
                            CardRim::Default,
                            view()
                                .gap(px(8.0))
                                .items_center()
                                .py(px(28.0))
                                .px(px(18.0))
                                .child(
                                    text(st_files_list.t("code.emptyFilesTitle"))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(px(15.0))
                                        .text_color(move || st_t.palette.get().foreground),
                                )
                                .child(
                                    text(st_files_list.t("code.emptyFilesSub"))
                                        .text_size(px(12.5))
                                        .text_center()
                                        .text_color(move || st_d.palette.get().fg_muted),
                                ),
                        );
                    }
                    let mut file_rows: Vec<View> = Vec::with_capacity(files.len());
                    for f in files {
                        let fid = f.id.clone();
                        let path = f.path.clone();
                        let status = f.status;
                        let st_press = st_files_list.clone();
                        let st_text = st_files_list.clone();
                        let st_status = st_files_list.clone();
                        let row = view()
                            .role(AccessibilityRole::Button)
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .py(px(8.0))
                            .px(px(14.0))
                            .on_press(move || {
                                st_press.active_diff_file_id.set(fid.clone());
                                st_press.code_mode.set(CodeMode::Diff);
                            })
                            .child(
                                text(path)
                                    .font_family(FONT_MONO)
                                    .text_size(px(12.5))
                                    .flex_1()
                                    .number_of_lines(1)
                                    .text_color(move || st_text.palette.get().foreground),
                            )
                            .child(
                                text(status.to_string())
                                    .font_family(FONT_MONO)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(11.0))
                                    .text_color(move || {
                                        let p = st_status.palette.get();
                                        if status == 'A' {
                                            p.git_add
                                        } else if status == 'D' {
                                            p.git_del
                                        } else {
                                            p.git_mod
                                        }
                                    }),
                            );
                        file_rows.push(press_fx(row, &st_files_list, 1.0, 0.72));
                    }
                    let bg_st = files_pane_bg.clone();
                    content_card(
                        &st_files_list,
                        CardRim::Default,
                        view().py(px(8.0)).children(file_rows),
                    )
                    .style_with(move |s| {
                        let p = bg_st.palette.get();
                        s.bg(p.solid_card)
                    })
                }))),
        );

    let _ = [st_files_press, st_diff_press, st_files_text, st_diff_text];

    let top_scrim = if compact {
        None
    } else {
        let st_ts = state.clone();
        Some(
            crate::ui::edge_scrim(
                state,
                crate::ui::EdgeSide::Top,
                false,
                true,
                || safe_area().top.0 + 48.0,
                move || st_ts.active_tab.get() == crate::models::MobileTab::Code,
            )
            .z_index(19),
        )
    };

    view()
        .flex_1()
        .relative()
        .child(
            view()
                .flex_1()
                .relative()
                .overflow_hidden()
                .child(diff_pane)
                .child(files_pane),
        )
        .children(top_scrim)
        .child(top_bar)
}

pub fn commit_sheet(state: &AppState, anim: Anim) -> View {
    let commit_msg = signal(String::new());
    {
        let st_reset = state.clone();
        let seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
        effect(move || {
            if !st_reset.commit_open.get() {
                let g = seq.get().wrapping_add(1);
                seq.set(g);
                let seq_ref = seq.clone();
                spawn(async move {
                    if seq_ref.get() == g && !commit_msg.get_untracked().is_empty() {
                        commit_msg.set(String::new());
                    }
                });
            }
        });
    }
    let st_input = state.clone();
    let st_placeholder = state.clone();
    let st_caret = state.clone();
    let st_field = state.clone();
    let st_btn_style = state.clone();
    let st_btn_text = state.clone();
    let st_press = state.clone();

    let field = view()
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(radius::FIELD))
        .border_1()
        .style_with(move |s| {
            let p = st_field.palette.get();
            s.bg(p.field_bg).border_color(p.glass_border)
        })
        .child(
            input()
                .multiline(true)
                .value(move || commit_msg.get())
                .placeholder({
                    let st = st_placeholder.clone();
                    move || st.t("code.commitPlaceholder")
                })
                .placeholder_color(move || st_placeholder.palette.get().fg_dim)
                .caret_color(move || st_caret.palette.get().primary)
                .selection_color(move || st_caret.palette.get().primary)
                .on_change(move |v: &str| commit_msg.set(v.to_owned()))
                .min_h(px(68.0))
                .text_size(px(13.5))
                .text_color(move || st_input.palette.get().foreground)
                .bg(transparent_black())
                .p(px(0.0)),
        );

    let st_sub_lbl = state.clone();
    let st_sub_a11y = state.clone();
    let st_sheet_title = state.clone();
    let button = press_fx(
        view()
            .role(AccessibilityRole::Button)
            .label(move || st_sub_a11y.t("code.commitSubmit"))
            .items_center()
            .justify_center()
            .h(px(44.0))
            .rounded_full()
            .on_press(move || {
                let msg = commit_msg.get_untracked();
                if st_press.commit_staged(&msg) {
                    commit_msg.set(String::new());
                }
            })
            .style_with(move |s| {
                let p = st_btn_style.palette.get();
                s.bg(p.primary)
            })
            .child(
                text(move || st_sub_lbl.t("code.commitSubmit"))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(14.0))
                    .text_color(move || st_btn_text.palette.get().primary_fg),
            ),
        state,
        0.97,
        1.0,
    );

    bottom_sheet_dyn(
        state,
        state.commit_open,
        anim.commit_sheet,
        move || st_sheet_title.t("code.commitTitle"),
        view().gap(px(12.0)).child(field).child(button),
    )
}
