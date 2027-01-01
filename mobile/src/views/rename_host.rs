//! Rename Host bottom sheet: updates the saved host display name in `hosts.json`
//! and refreshes machine / agent labels immediately.

use nsh_core::element::input;
use nsh_core::prelude::*;

use crate::state::AppState;
use crate::theme::{FONT_MONO, radius};
use crate::ui::{PillTone, action_pill, bottom_sheet_sized};

pub fn rename_host_sheet(state: &AppState, progress: AnimatedValue) -> View {
    let st_desc = state.clone();
    let st_box = state.clone();
    let st_input = state.clone();
    let st_cancel = state.clone();
    let st_save = state.clone();
    let st_save_submit = state.clone();

    let field = view()
        .px(px(12.0))
        .h(px(44.0))
        .justify_center()
        .rounded(px(radius::FIELD))
        .bg(move || st_box.palette.get().field_bg)
        .border_1()
        .border_color(move || st_box.palette.get().glass_border)
        .child(
            input()
                .value(move || st_input.rename_host_name.get())
                .placeholder("输入主机名称，留空恢复默认")
                .placeholder_color(move || st_input.palette.get().fg_dim)
                .caret_color(move || st_input.palette.get().primary)
                .selection_color(move || st_input.palette.get().primary)
                .auto_capitalize(AutoCapitalize::None)
                .auto_correct(false)
                .on_change(move |v: &str| st_input.rename_host_name.set(v.to_owned()))
                .on_submit(move |_: &str| st_save_submit.save_host_rename())
                .text_size(px(14.0))
                .text_color(move || st_input.palette.get().foreground)
                .bg(transparent_black())
                .p(px(0.0)),
        );

    let content = view()
        .gap(px(12.0))
        .child(
            text(move || {
                let id = st_desc.rename_host_id.get();
                if id.is_empty() {
                    "留空恢复默认名称".to_owned()
                } else {
                    format!("机器标识：{id} · 留空恢复默认名称")
                }
            })
            .font_family(FONT_MONO)
            .text_size(px(11.5))
            .text_color(move || st_desc.palette.get().fg_muted),
        )
        .child(field)
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .child(action_pill(
                    state,
                    "取消",
                    PillTone::Neutral,
                    true,
                    false,
                    move || st_cancel.rename_host_open.set(false),
                ))
                .child(action_pill(
                    state,
                    "保存",
                    PillTone::Primary,
                    true,
                    true,
                    move || st_save.save_host_rename(),
                )),
        );

    bottom_sheet_sized(
        state,
        state.rename_host_open,
        progress,
        "设置主机名称",
        0.46,
        content,
    )
}
