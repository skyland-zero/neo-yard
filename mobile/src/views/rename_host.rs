//! Edit Host bottom sheet: updates the saved host display name and SSH
//! endpoint (host / port / user) in `hosts.json`, refreshing machine and agent
//! labels immediately and reconnecting when the endpoint changed.

use nsh_core::element::input;
use nsh_core::prelude::*;

use crate::state::{AppState, apply_ssh_target_input};
use crate::theme::{FONT_MONO, radius};
use crate::ui::{PillTone, action_pill, bottom_sheet_sized_dyn};

fn field_box(
    state: &AppState,
    value: impl Fn() -> String + 'static,
    placeholder: &'static str,
    on_change: impl Fn(&str) + 'static,
    on_submit: impl Fn() + 'static,
    numeric: bool,
) -> View {
    let st_box = state.clone();
    let st_ph = state.clone();
    let st_caret = state.clone();
    let st_sel = state.clone();
    let st_text = state.clone();
    let mut inp = input()
        .value(value)
        .placeholder(placeholder)
        .placeholder_color(move || st_ph.palette.get().fg_dim)
        .caret_color(move || st_caret.palette.get().primary)
        .selection_color(move || st_sel.palette.get().primary)
        .auto_capitalize(AutoCapitalize::None)
        .auto_correct(false)
        .on_change(move |v: &str| on_change(v))
        .on_submit(move |_: &str| on_submit())
        .text_size(px(14.0))
        .text_color(move || st_text.palette.get().foreground)
        .bg(transparent_black())
        .p(px(0.0));
    if numeric {
        inp = inp.keyboard_type(KeyboardType::Number);
    }
    view()
        .px(px(12.0))
        .h(px(44.0))
        .justify_center()
        .rounded(px(radius::FIELD))
        .bg(move || st_box.palette.get().field_bg)
        .border_1()
        .border_color(move || st_box.palette.get().glass_border)
        .child(inp)
}

pub fn rename_host_sheet(state: &AppState, progress: AnimatedValue) -> View {
    let st_desc = state.clone();
    let st_cancel = state.clone();
    let st_save = state.clone();

    let st_name_label = state.clone();
    let st_name_input = state.clone();
    let name_field = view()
        .gap(px(6.0))
        .child(
            text("主机名称（留空恢复默认）")
                .text_size(px(12.0))
                .text_color(move || st_name_label.palette.get().fg_muted),
        )
        .child(field_box(
            state,
            move || st_name_input.rename_host_name.get(),
            "显示名称，如：开发机",
            move |v| st_name_input.rename_host_name.set(v.to_owned()),
            {
                let st_s = state.clone();
                move || st_s.save_host_rename()
            },
            false,
        ));

    let st_addr_label = state.clone();
    let st_addr_input = state.clone();
    let st_addr_parse = state.clone();
    let addr_field = view()
        .gap(px(6.0))
        .child(
            text("SSH 地址（IP / 域名 / Tailscale）")
                .text_size(px(12.0))
                .text_color(move || st_addr_label.palette.get().fg_muted),
        )
        .child(field_box(
            state,
            move || st_addr_input.rename_host_host.get(),
            "vps.example.com 或 root@host:22",
            move |v| {
                apply_ssh_target_input(
                    &st_addr_parse.rename_host_host,
                    &st_addr_parse.rename_host_port,
                    &st_addr_parse.rename_host_user,
                    v,
                )
            },
            {
                let st_s = state.clone();
                move || st_s.save_host_rename()
            },
            false,
        ));

    let st_port_label = state.clone();
    let st_port_input = state.clone();
    let port_field = view()
        .w(relative(0.36))
        .gap(px(6.0))
        .child(
            text("端口")
                .text_size(px(12.0))
                .text_color(move || st_port_label.palette.get().fg_muted),
        )
        .child(field_box(
            state,
            move || st_port_input.rename_host_port.get(),
            "22",
            move |v| {
                let digits: String = v.chars().filter(|c| c.is_ascii_digit()).collect();
                st_port_input.rename_host_port.set(digits);
            },
            {
                let st_s = state.clone();
                move || st_s.save_host_rename()
            },
            true,
        ));

    let st_user_label = state.clone();
    let st_user_input = state.clone();
    let user_field = view()
        .flex_1()
        .gap(px(6.0))
        .child(
            text("用户名")
                .text_size(px(12.0))
                .text_color(move || st_user_label.palette.get().fg_muted),
        )
        .child(field_box(
            state,
            move || st_user_input.rename_host_user.get(),
            "root",
            move |v| st_user_input.rename_host_user.set(v.to_owned()),
            {
                let st_s = state.clone();
                move || st_s.save_host_rename()
            },
            false,
        ));

    let content = view()
        .gap(px(12.0))
        .child(
            text(move || {
                let id = st_desc.rename_host_id.get();
                if id.is_empty() {
                    "编辑主机名称与 SSH 连接信息".to_owned()
                } else {
                    format!("机器标识：{id}")
                }
            })
            .font_family(FONT_MONO)
            .text_size(px(11.5))
            .text_color(move || st_desc.palette.get().fg_muted),
        )
        .child(name_field)
        .child(addr_field)
        .child(view().flex_row().gap(px(10.0)).child(port_field).child(user_field))
        .child(
            text("修改 SSH 地址、端口或用户名后，会自动断开旧连接并按新地址重连。")
                .text_size(px(11.0))
                .text_color(move || st_desc.palette.get().fg_dim),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .child(action_pill(
                    state,
                    state.t_untracked("common.cancel"),
                    PillTone::Neutral,
                    true,
                    false,
                    move || st_cancel.rename_host_open.set(false),
                ))
                .child(action_pill(
                    state,
                    state.t_untracked("common.save"),
                    PillTone::Primary,
                    true,
                    true,
                    move || st_save.save_host_rename(),
                )),
        );

    let st_sheet_title = state.clone();
    bottom_sheet_sized_dyn(
        state,
        state.rename_host_open,
        progress,
        move || st_sheet_title.t("renameHost.title"),
        0.64,
        content,
    )
}
