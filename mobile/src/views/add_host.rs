//! Add Host bottom sheet: real Ed25519 public key from `yard-mobile-core`,
//! SSH target parsing, persisted host creation and TOFU explanation.

use nsh_core::element::input;
use nsh_core::prelude::*;

use crate::state::{AppState, apply_ssh_target_input};
use crate::theme::{
    FONT_MONO, allow_box_shadows, radius, rgba_u8, with_alpha,
};
use crate::ui::icons::{IconName, icon};
use crate::ui::{
    CardRim, PillTone, action_pill, box_shadow, collapsible_section,
    content_card, press_fx,
};

pub fn add_host_sheet(state: &AppState, progress: AnimatedValue) -> View {
    let address = signal(String::new());
    let port = signal("22".to_owned());
    let username = signal("root".to_owned());
    let alias = signal(String::new());
    let advanced_open = signal(false);

    // Reset form state whenever the sheet closes so stale inputs never bleed
    // into a future "Add Host" flow.
    {
        let st_reset = state.clone();
        let seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
        effect(move || {
            if !st_reset.add_host_open.get() {
                let g = seq.get().wrapping_add(1);
                seq.set(g);
                let seq_ref = seq.clone();
                spawn(async move {
                    if seq_ref.get() == g {
                        address.set(String::new());
                        port.set("22".to_owned());
                        username.set("root".to_owned());
                        alias.set(String::new());
                        advanced_open.set(false);
                    }
                });
            }
        });
    }

    let submit_host: std::rc::Rc<dyn Fn()> = {
        let st_sub = state.clone();
        std::rc::Rc::new(move || {
            let raw_port = port.get_untracked();
            let trimmed_port = raw_port.trim();
            let port_num = if trimmed_port.is_empty() {
                22
            } else {
                match trimmed_port.parse::<u16>() {
                    Ok(p) if p > 0 => p,
                    _ => {
                        st_sub.show_toast("端口需为 1–65535 之间的有效数字");
                        return;
                    }
                }
            };
            st_sub.add_host(
                &address.get_untracked(),
                port_num,
                &username.get_untracked(),
                &alias.get_untracked(),
            );
        })
    };

    // --- Device Ed25519 public key card ---
    let st_title = state.clone();
    let st_sub = state.clone();
    let st_key = state.clone();
    let st_fp = state.clone();
    let storage_label = state.core_status.storage_label.clone();
    let st_copy = state.clone();
    let st_key_box = state.clone();

    let key_card = content_card(
        state,
        CardRim::Primary,
        view()
            .p(px(14.0))
            .gap(px(10.0))
            .child(
                view()
                    .gap(px(2.0))
                    .child(
                        text("本机 SSH 公钥 (Ed25519)")
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(13.5))
                            .text_color(move || st_title.palette.get().foreground),
                    )
                    .child(
                        text("复制到目标主机的 ~/.ssh/authorized_keys · 更换密钥请前往 设置 → SSH 身份密钥")
                            .text_size(px(11.5))
                            .text_color(move || st_sub.palette.get().fg_muted),
                    ),
            )
            .child(
                view()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(radius::FIELD))
                    .bg(move || st_key_box.palette.get().field_bg)
                    .border_1()
                    .border_color(move || st_key_box.palette.get().glass_border)
                    .child(
                        text(move || st_key.device_pub_key.get())
                            .font_family(FONT_MONO)
                            .text_size(px(11.5))
                            .line_height(px(16.0))
                            .text_color(move || st_key.palette.get().fg_secondary),
                    ),
            )
            .child(
                view().flex_row().items_center().gap(px(10.0)).child(
                    view().flex_1().child(action_pill(
                        state,
                        "复制公钥",
                        PillTone::Primary,
                        false,
                        true,
                        move || st_copy.copy_pub_key(),
                    )),
                ),
            )
            .child(
                text(move || {
                    format!(
                        "{} · {}",
                        st_fp.device_fingerprint.get(),
                        storage_label
                    )
                })
                .font_family(FONT_MONO)
                .text_size(px(10.5))
                .number_of_lines(1)
                .text_color(move || st_fp.palette.get().fg_dim),
            ),
    );

    // --- SSH address ---
    let st_addr_label = state.clone();
    let st_addr_box = state.clone();
    let st_addr_input = state.clone();
    let address_field = view()
        .gap(px(6.0))
        .child(
            text("SSH 地址（IP / 域名 / Tailscale）")
                .text_size(px(12.0))
                .text_color(move || st_addr_label.palette.get().fg_muted),
        )
        .child(
            view()
                .px(px(12.0))
                .h(px(44.0))
                .justify_center()
                .rounded(px(radius::FIELD))
                .bg(move || st_addr_box.palette.get().field_bg)
                .border_1()
                .border_color(move || st_addr_box.palette.get().glass_border)
                .child(
                    input()
                        .value(move || address.get())
                        .placeholder("vps.example.com 或 root@100.64.0.2:22")
                        .placeholder_color(move || st_addr_input.palette.get().fg_dim)
                        .caret_color(move || st_addr_input.palette.get().primary)
                        .selection_color(move || st_addr_input.palette.get().primary)
                        .auto_capitalize(AutoCapitalize::None)
                        .auto_correct(false)
                        .on_change(move |value: &str| {
                            apply_ssh_target_input(&address, &port, &username, value)
                        })
                        .on_submit({
                            let submit = submit_host.clone();
                            move |_: &str| submit()
                        })
                        .text_size(px(14.0))
                        .text_color(move || st_addr_input.palette.get().foreground)
                        .bg(transparent_black())
                        .p(px(0.0)),
                ),
        );

    // --- Host display name ---
    let st_name_label = state.clone();
    let st_name_box = state.clone();
    let st_name_input = state.clone();
    let name_field = view()
        .gap(px(6.0))
        .child(
            text("主机名称（可选）")
                .text_size(px(12.0))
                .text_color(move || st_name_label.palette.get().fg_muted),
        )
        .child(
            view()
                .px(px(12.0))
                .h(px(44.0))
                .justify_center()
                .rounded(px(radius::FIELD))
                .bg(move || st_name_box.palette.get().field_bg)
                .border_1()
                .border_color(move || st_name_box.palette.get().glass_border)
                .child(
                    input()
                        .value(move || alias.get())
                        .placeholder("显示名称，如：开发机（默认取主机名）")
                        .placeholder_color(move || st_name_input.palette.get().fg_dim)
                        .caret_color(move || st_name_input.palette.get().primary)
                        .selection_color(move || st_name_input.palette.get().primary)
                        .auto_capitalize(AutoCapitalize::None)
                        .auto_correct(false)
                        .on_change(move |v: &str| alias.set(v.to_owned()))
                        .on_submit({
                            let submit = submit_host.clone();
                            move |_: &str| submit()
                        })
                        .text_size(px(14.0))
                        .text_color(move || st_name_input.palette.get().foreground)
                        .bg(transparent_black())
                        .p(px(0.0)),
                ),
        );

    // --- Port + username ---
    let st_port_label = state.clone();
    let st_port_box = state.clone();
    let st_port_input = state.clone();
    let port_col = view()
        .w(relative(0.34))
        .gap(px(6.0))
        .child(
            text("端口")
                .text_size(px(12.0))
                .text_color(move || st_port_label.palette.get().fg_muted),
        )
        .child(
            view()
                .px(px(12.0))
                .h(px(44.0))
                .justify_center()
                .rounded(px(radius::FIELD))
                .bg(move || st_port_box.palette.get().field_bg)
                .border_1()
                .border_color(move || st_port_box.palette.get().glass_border)
                .child(
                    input()
                        .value(move || port.get())
                        .placeholder("22")
                        .placeholder_color(move || st_port_input.palette.get().fg_dim)
                        .caret_color(move || st_port_input.palette.get().primary)
                        .selection_color(move || st_port_input.palette.get().primary)
                        .keyboard_type(KeyboardType::Number)
                        .on_change(move |v: &str| {
                            let digits: String =
                                v.chars().filter(|c| c.is_ascii_digit()).collect();
                            port.set(digits);
                        })
                        .text_size(px(14.0))
                        .text_color(move || st_port_input.palette.get().foreground)
                        .bg(transparent_black())
                        .p(px(0.0)),
                ),
        );

    let st_user_label = state.clone();
    let st_user_box = state.clone();
    let st_user_input = state.clone();
    let user_col = view()
        .flex_1()
        .gap(px(6.0))
        .child(
            text("用户名")
                .text_size(px(12.0))
                .text_color(move || st_user_label.palette.get().fg_muted),
        )
        .child(
            view()
                .px(px(12.0))
                .h(px(44.0))
                .justify_center()
                .rounded(px(radius::FIELD))
                .bg(move || st_user_box.palette.get().field_bg)
                .border_1()
                .border_color(move || st_user_box.palette.get().glass_border)
                .child(
                    input()
                        .value(move || username.get())
                        .placeholder("root")
                        .placeholder_color(move || st_user_input.palette.get().fg_dim)
                        .caret_color(move || st_user_input.palette.get().primary)
                        .selection_color(move || st_user_input.palette.get().primary)
                        .auto_capitalize(AutoCapitalize::None)
                        .auto_correct(false)
                        .on_change(move |v: &str| username.set(v.to_owned()))
                        .on_submit({
                            let submit = submit_host.clone();
                            move |_: &str| submit()
                        })
                        .text_size(px(14.0))
                        .text_color(move || st_user_input.palette.get().foreground)
                        .bg(transparent_black())
                        .p(px(0.0)),
                ),
        );

    // --- Advanced TOFU row ---
    let st_adv_label = state.clone();
    let st_adv_arrow = state.clone();
    let st_note = state.clone();
    let (adv_progress, adv_body) = collapsible_section(
        state,
        false,
        move || advanced_open.get(),
        move || {
            view()
                .pt(px(4.0))
                .gap(px(8.0))
                .child(
                    text("添加后将自动发起 SSH 握手并探测远端 hc / yard-agent；首次连接记录主机 SHA-256 指纹（TOFU），后续变更会强警告阻断。")
                        .text_size(px(11.5))
                        .text_color(move || st_note.palette.get().fg_dim),
                )
        },
    );
    let advanced_section = view()
        .gap(px(4.0))
        .child(
            press_fx(
                view()
                    .role(AccessibilityRole::Button)
                    .on_press(move || advanced_open.update(|v| *v = !*v))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .py(px(4.0))
                    .child(
                        text("高级选项 · 主机指纹 (TOFU)")
                            .text_size(px(12.5))
                            .text_color(move || st_adv_label.palette.get().fg_secondary),
                    )
                    .child(
                        view()
                            .items_center()
                            .justify_center()
                            .bind_rotate(&adv_progress.interpolate(&[0.0, 1.0], &[0.0, 90.0]))
                            .child(icon(IconName::ChevronRight, 14.0, move || {
                                st_adv_arrow.palette.get().fg_dim
                            })),
                    ),
                state,
                0.98,
                0.9,
            ),
        )
        .child(adv_body);

    // --- Primary CTA ---
    let st_cta_style = state.clone();
    let submit_cta = submit_host.clone();
    let st_cta_lbl = state.clone();
    let st_sheet_title = state.clone();
    let cta = press_fx(
        view()
            .role(AccessibilityRole::Button)
            .label(move || st_cta_lbl.t("addHost.submit"))
            .on_press(move || submit_cta())
            .mt(px(4.0))
            .h(px(46.0))
            .items_center()
            .justify_center()
            .rounded_full()
            .style_with(move |s| {
                let p = st_cta_style.palette.get();
                let mut out = s.bg(p.primary);
                if allow_box_shadows() {
                    out = out.shadow(vec![box_shadow(
                        0.0,
                        6.0,
                        20.0,
                        0.0,
                        with_alpha(p.primary, 0.38),
                        false,
                    )]);
                }
                out
            })
            .child(
                text({
                    let st = st_cta_style.clone();
                    move || st.t("addHost.submit")
                })
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(15.0))
                    .text_color(move || st_cta_style.palette.get().primary_fg),
            ),
        state,
        0.97,
        0.92,
    );

    let st_footer = state.clone();
    let content = view()
        .gap(px(14.0))
        .child(key_card)
        .child(address_field)
        .child(name_field)
        .child(view().flex_row().gap(px(10.0)).child(port_col).child(user_col))
        .child(advanced_section)
        .child(cta)
        .child(
            view().items_center().child(
                text("直连目标主机，不经过第三方中转 · 自动 SSH 握手、TOFU 指纹校验与远端工具探测")
                    .text_size(px(11.5))
                    .text_color(move || st_footer.palette.get().fg_muted),
            ),
        );

    crate::ui::bottom_sheet_sized_dyn(
        state,
        state.add_host_open,
        progress,
        move || st_sheet_title.t("addHost.title"),
        0.78,
        content,
    )
}

#[allow(dead_code)]
fn _rgba() -> Hsla {
    rgba_u8(0, 0, 0, 0.0)
}
