//! Tab actions bottom sheet (long-press a quick tab chip):
//! - Rename tab (synced via `neo-yard.tab_title`)
//! - Detach tab from bar (`neo-yard.tab = "0"`, process keeps running)
//! - Close tab and kill process (`neo-yard.tab = "0"` + `terminal.kill`)

use nsh_core::element::input;
use nsh_core::prelude::*;

use crate::state::AppState;
use crate::theme::{FONT_MONO, HOVER_MS, radius, scaled_ms, with_alpha};
use crate::ui::icons::{IconName, icon};
use crate::ui::{CardRim, PillTone, action_pill, bottom_sheet_sized_dyn, content_card, press_fx};

pub fn tab_action_sheet(state: &AppState, progress: AnimatedValue) -> View {
    let kill_armed = signal(false);
    let kill_arm_seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
    {
        let st_open = state.clone();
        let seq = kill_arm_seq.clone();
        effect(move || {
            let open = st_open.tab_action_open.get();
            let _id = st_open.tab_action_agent_id.get();
            if !open || kill_armed.get_untracked() {
                let g = seq.get().wrapping_add(1);
                seq.set(g);
                let seq_ref = seq.clone();
                spawn(async move {
                    if seq_ref.get() == g && kill_armed.get_untracked() {
                        kill_armed.set(false);
                    }
                });
            }
        });
    }
    let st_desc = state.clone();
    let st_box = state.clone();
    let st_input = state.clone();
    let st_save = state.clone();
    let st_save_submit = state.clone();
    let st_reset = state.clone();
    let st_detach = state.clone();
    let st_kill = state.clone();
    let st_cancel = state.clone();
    let st_det_title = state.clone();
    let st_det_sub = state.clone();
    let st_det_ico = state.clone();
    let st_kill_title = state.clone();
    let st_kill_sub = state.clone();
    let st_kill_ico = state.clone();
    let st_sep = state.clone();
    let st_hint = state.clone();

    let field = view()
        .px(px(12.0))
        .h(px(42.0))
        .justify_center()
        .rounded(px(radius::FIELD))
        .bg(move || st_box.palette.get().field_bg)
        .border_1()
        .border_color(move || st_box.palette.get().glass_border)
        .child(
            input()
                .value(move || st_input.tab_action_title.get())
                .placeholder({
                    let st = st_input.clone();
                    move || st.t("tabActions.placeholder")
                })
                .placeholder_color(move || st_input.palette.get().fg_dim)
                .caret_color(move || st_input.palette.get().primary)
                .selection_color(move || st_input.palette.get().primary)
                .auto_capitalize(AutoCapitalize::None)
                .auto_correct(false)
                .on_change(move |v: &str| st_input.tab_action_title.set(v.to_owned()))
                .on_submit(move |_: &str| st_save_submit.save_tab_rename())
                .text_size(px(14.0))
                .text_color(move || st_input.palette.get().foreground)
                .bg(transparent_black())
                .p(px(0.0)),
        );

    let target_desc = text(move || {
        if !st_desc.tab_action_open.get() {
            return String::new();
        }
        let id = st_desc.tab_action_agent_id.get();
        let target = st_desc
            .agents
            .with(|list| list.iter().find(|a| a.id == id).map(|a| a.runtime_clone()));
        match target {
            Some(a) => {
                let addr = a.terminal_address.as_deref().unwrap_or("本地预览");
                format!("{} · {addr}", a.machine_name)
            }
            None => String::new(),
        }
    })
    .font_family(FONT_MONO)
    .text_size(px(11.5))
    .truncate()
    .text_color(move || st_desc.palette.get().fg_muted);

    let rename_actions = view()
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(8.0))
        .child(action_pill(
            state,
            state.t_untracked("tabActions.resetAuto"),
            PillTone::Neutral,
            true,
            false,
            move || st_reset.reset_tab_rename(),
        ))
        .child(action_pill(
            state,
            state.t_untracked("tabActions.saveName"),
            PillTone::Primary,
            true,
            true,
            move || st_save.save_tab_rename(),
        ));

    let detach_row = press_fx(
        view()
            .role(AccessibilityRole::Button)
            .label("仅移出 Tab（后台保留）")
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(12.0))
            .on_press(move || {
                let id = st_detach.tab_action_agent_id.get_untracked();
                st_detach.tab_action_open.set(false);
                st_detach.close_tab_session(&id, false);
            })
            .child(icon(IconName::Close, 16.0, move || {
                st_det_ico.palette.get().fg_secondary
            }))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(2.0))
                    .child(
                        text("仅移出 Tab")
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(13.5))
                            .text_color(move || st_det_title.palette.get().foreground),
                    )
                    .child(
                        text("双端隐藏该 Tab，远端进程继续在后台运行")
                            .text_size(px(11.5))
                            .text_color(move || st_det_sub.palette.get().fg_muted),
                    ),
            ),
        state,
        0.985,
        0.88,
    );

    let st_kill_bg = state.clone();
    let st_kill_motion = state.clone();
    let seq_kill = kill_arm_seq.clone();
    let kill_row = press_fx(
        view()
            .role(AccessibilityRole::Button)
            .label("关闭并结束进程")
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(12.0))
            .style_with(move |s| {
                let p = st_kill_bg.palette.get();
                if kill_armed.get() {
                    s.bg(with_alpha(p.error, if p.dark { 0.16 } else { 0.10 }))
                } else {
                    s.bg(transparent_black())
                }
            })
            .transition()
            .duration(move || scaled_ms(st_kill_motion.motion_mode.get(), HOVER_MS))
            .ease_bezier(0.22, 1.0, 0.36, 1.0)
            .on_press(move || {
                if kill_armed.get_untracked() {
                    kill_armed.set(false);
                    let id = st_kill.tab_action_agent_id.get_untracked();
                    st_kill.tab_action_open.set(false);
                    st_kill.close_tab_session(&id, true);
                } else {
                    kill_armed.set(true);
                    let g = seq_kill.get().wrapping_add(1);
                    seq_kill.set(g);
                    let seq_ref = seq_kill.clone();
                    spawn(async move {
                        timer(std::time::Duration::from_secs(3)).await;
                        if seq_ref.get() == g {
                            kill_armed.set(false);
                        }
                    });
                }
            })
            .child(icon(IconName::Trash, 16.0, move || {
                st_kill_ico.palette.get().error
            }))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(2.0))
                    .child(
                        text(move || {
                            if kill_armed.get() {
                                "再次点击确认结束进程"
                            } else {
                                "关闭并结束进程"
                            }
                        })
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(13.5))
                        .text_color(move || st_kill_title.palette.get().error),
                    )
                    .child(
                        text(move || {
                            if kill_armed.get() {
                                "3 秒内未确认将自动取消 · 将立即终止远端终端 / Agent"
                            } else {
                                "双端关闭该 Tab，并终止远端终端 / Agent"
                            }
                        })
                        .text_size(px(11.5))
                        .text_color(move || with_alpha(st_kill_sub.palette.get().error, 0.78)),
                    ),
            ),
        state,
        0.985,
        0.88,
    );

    let close_card = content_card(
        state,
        CardRim::Default,
        view()
            .child(detach_row)
            .child(
                view()
                    .h(px(1.0))
                    .mx(px(14.0))
                    .bg(move || st_sep.palette.get().separator),
            )
            .child(kill_row),
    );

    let st_copy = state.clone();
    let content = view()
        .gap(px(12.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(target_desc.flex_1().min_w(px(0.0)))
                .child(action_pill(
                    state,
                    "复制地址",
                    PillTone::Neutral,
                    true,
                    false,
                    move || {
                        let id = st_copy.tab_action_agent_id.get_untracked();
                        st_copy.copy_agent_address(&id);
                    },
                )),
        )
        .child(
            view()
                .gap(px(8.0))
                .child(
                    text("重命名（与电脑端实时同步）")
                        .text_size(px(12.0))
                        .text_color(move || st_hint.palette.get().fg_muted),
                )
                .child(field)
                .child(rename_actions),
        )
        .child(close_card)
        .child(
            view()
                .flex_row()
                .justify_end()
                .child(action_pill(
                    state,
                    state.t_untracked("common.cancel"),
                    PillTone::Neutral,
                    true,
                    false,
                    move || st_cancel.tab_action_open.set(false),
                )),
        );

    let st_sheet_title = state.clone();
    bottom_sheet_sized_dyn(
        state,
        state.tab_action_open,
        progress,
        move || st_sheet_title.t("tabActions.title"),
        0.58,
        content,
    )
}
