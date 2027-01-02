//! New Session bottom sheet (iOS 26 Liquid Glass): choose an online SSH host,
//! pick a recent working directory, open a remote Shell terminal, launch an
//! installed Agent CLI (`claude`, `codex`, `pi`, `opencode`, `agy`, ...), or
//! expand advanced options (`hc` templates, custom shell line, name, `keep`).

use nsh_core::element::input;
use nsh_core::prelude::*;
use yard_core::programs::{DetectedAgent, startable_agents};

use crate::state::AppState;
use crate::theme::{FONT_MONO, parse_hex_color, radius, rgba_u8, with_alpha};
use crate::ui::icons::{IconName, icon, icon_static};
use crate::ui::{
    CardRim, PillTone, action_pill, action_pill_icon, content_card, press_fx,
};
use crate::views::dir_picker::{RemoteDirPicker, remote_dir_picker_view};

fn cwd_label(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() || trimmed == "~" {
        return "默认目录".to_owned();
    }
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_owned()
}

fn agent_monogram(key: &str, name: &str) -> String {
    match key {
        "claude" => "C".to_owned(),
        "codex" => "X".to_owned(),
        "pi" => "π".to_owned(),
        "antigravity" => "A".to_owned(),
        "copilot" => "G".to_owned(),
        _ => name
            .chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_ascii_uppercase().to_string())
            .unwrap_or_else(|| "●".to_owned()),
    }
}

fn agent_glyph_icon(key: &str) -> Option<IconName> {
    match key {
        "opencode" => Some(IconName::Terminal),
        "gemini" => Some(IconName::Sparkles),
        "cursor" => Some(IconName::Command),
        _ => None,
    }
}

fn agent_row(
    state: &AppState,
    agent: &DetectedAgent,
    enabled: bool,
    on_press: impl Fn() + 'static,
) -> View {
    let st_name = state.clone();
    let st_cmd = state.clone();
    let st_tail = state.clone();
    let tile_color = parse_hex_color(&agent.tile);
    let glyph_color = parse_hex_color(&agent.color);
    let cmd_preview = agent.run.join(" ");
    let tile_glyph: AnyElement = match agent_glyph_icon(&agent.key) {
        Some(ico) => icon_static(ico, 16.0, glyph_color).into_element(),
        None => text(agent_monogram(&agent.key, &agent.name))
            .font_family(FONT_MONO)
            .font_weight(FontWeight::BOLD)
            .text_size(px(12.5))
            .text_color(glyph_color)
            .into_element(),
    };
    let name = agent.name.clone();

    let row = view()
        .role(AccessibilityRole::Button)
        .label(format!("启动 {name}"))
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .px(px(12.0))
        .h(px(50.0))
        .opacity(if enabled { 1.0 } else { 0.48 })
        .child(
            view()
                .w(px(30.0))
                .h(px(30.0))
                .rounded(px(9.0))
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .bg(tile_color)
                .child(tile_glyph),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(1.0))
                .child(
                    text(name)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(13.5))
                        .number_of_lines(1)
                        .text_color(move || st_name.palette.get().foreground),
                )
                .child(
                    text(cmd_preview)
                        .font_family(FONT_MONO)
                        .text_size(px(11.0))
                        .number_of_lines(1)
                        .text_color(move || st_cmd.palette.get().fg_dim),
                ),
        )
        .child(if enabled {
            icon(IconName::ChevronRight, 15.0, move || {
                st_tail.palette.get().fg_muted
            })
            .into_element()
        } else {
            text("未安装")
                .text_size(px(11.0))
                .flex_shrink_0()
                .text_color(move || st_tail.palette.get().fg_muted)
                .into_element()
        });

    if enabled {
        press_fx(row.on_press(move || on_press()), state, 0.985, 0.88)
    } else {
        row
    }
}

pub fn new_session_sheet(state: &AppState, progress: AnimatedValue) -> View {
    let selected_cwd = state.new_session_cwd;
    let show_uninstalled = signal(false);
    let advanced_open = signal(false);
    let custom_line = signal(String::new());
    let session_name = signal(String::new());
    let keep_alive = signal(true);
    let launching = std::rc::Rc::new(std::cell::Cell::new(false));
    let launch_seq = std::rc::Rc::new(std::cell::Cell::new(0u64));

    let try_begin_launch = {
        let launching = launching.clone();
        let launch_seq = launch_seq.clone();
        let st_l = state.clone();
        std::rc::Rc::new(move || -> bool {
            if launching.replace(true) {
                return false;
            }
            let g = launch_seq.get().wrapping_add(1);
            launch_seq.set(g);
            if st_l.runtime_available {
                let launching_ref = launching.clone();
                let seq_ref = launch_seq.clone();
                spawn(async move {
                    timer(std::time::Duration::from_secs(4)).await;
                    if seq_ref.get() == g {
                        launching_ref.set(false);
                    }
                });
            }
            true
        })
    };

    // --- Host picker row ---
    let st_hosts = state.clone();
    let host_row = dynamic(move || {
        let hosts = st_hosts.online_real_machines();
        let active_id = st_hosts.new_session_host_id.get();
        let mut pills: Vec<View> = Vec::new();
        for m in hosts {
            let id = m.id.clone();
            let id_press = m.id.clone();
            let st_sel = st_hosts.clone();
            let st_sel_style = st_hosts.clone();
            let st_dot = st_hosts.clone();
            let st_txt = st_hosts.clone();
            let on = id == active_id;
            let pill = view()
                .role(AccessibilityRole::Button)
                .label(format!("主机 {}", m.name))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px(px(12.0))
                .h(px(32.0))
                .flex_shrink_0()
                .rounded_full()
                .border_1()
                .on_press(move || {
                    selected_cwd.set(String::new());
                    st_sel.new_session_project.set(None);
                    st_sel.select_new_session_host(&id_press);
                })
                .style_with(move |s| {
                    let p = st_sel_style.palette.get();
                    if on {
                        s.bg(with_alpha(p.primary, if p.dark { 0.24 } else { 0.14 }))
                            .border_color(with_alpha(p.primary, 0.52))
                    } else {
                        s.bg(p.field_bg).border_color(p.glass_border)
                    }
                })
                .child(
                    view()
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded_full()
                        .bg(move || st_dot.palette.get().done),
                )
                .child(
                    text(m.name)
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(12.5))
                        .text_color(move || {
                            let p = st_txt.palette.get();
                            if on { p.primary } else { p.fg_secondary }
                        }),
                );
            pills.push(press_fx(pill, &st_hosts, 0.94, 1.0));
        }
        let st_add = st_hosts.clone();
        pills.push(action_pill_icon(
            &st_hosts,
            "主机",
            IconName::Plus,
            false,
            PillTone::Neutral,
            true,
            false,
            move || {
                st_add.new_session_open.set(false);
                st_add.add_host_open.set(true);
            },
        ));
        scroll()
            .horizontal()
            .scrollbar(false)
            .child(view().flex_row().items_center().gap(px(8.0)).children(pills))
    });

    // --- Working directory: recent pills + remote folder browser ---
    let picker = RemoteDirPicker::new(state.new_session_dir_picker_open);
    {
        let st_sheet = state.clone();
        let picker_close = picker.clone();
        let launching_reset = launching.clone();
        let seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
        effect(move || {
            let sheet_open = st_sheet.new_session_open.get();
            let picker_open = st_sheet.new_session_dir_picker_open.get();
            if !sheet_open || !picker_open {
                let g = seq.get().wrapping_add(1);
                seq.set(g);
                let seq_ref = seq.clone();
                let picker = picker_close.clone();
                let launching_ref = launching_reset.clone();
                spawn(async move {
                    if seq_ref.get() != g {
                        return;
                    }
                    if !picker_open || !sheet_open {
                        picker.close();
                    }
                    if !sheet_open {
                        launching_ref.set(false);
                        show_uninstalled.set(false);
                        advanced_open.set(false);
                        custom_line.set(String::new());
                        session_name.set(String::new());
                        keep_alive.set(true);
                    }
                });
            }
        });
    }
    let st_cwd_label = state.clone();
    let st_pick_host = state.clone();
    let st_pick_toast = state.clone();
    let picker_open = picker.clone();
    let st_cwd_path = state.clone();
    let st_cwds = state.clone();
    let cwd_section = view()
        .gap(px(6.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text("工作目录")
                        .text_size(px(12.0))
                        .text_color(move || st_cwd_label.palette.get().fg_muted),
                )
                .child(action_pill_icon(
                    state,
                    "选择目录",
                    IconName::Folder,
                    false,
                    PillTone::Neutral,
                    true,
                    false,
                    move || {
                        let host_id = st_pick_host.new_session_host_id.get_untracked();
                        if host_id.trim().is_empty() {
                            st_pick_toast.show_toast("请先选择一台在线主机");
                            return;
                        }
                        let mut start = selected_cwd.get_untracked();
                        if start.trim().is_empty()
                            && let Some(first) = st_pick_host
                                .recent_cwds_for_host(&host_id)
                                .into_iter()
                                .next()
                        {
                            start = first;
                        }
                        picker_open.open_for(&host_id, &start);
                    },
                )),
        )
        .child(dynamic(move || {
            let cur = selected_cwd.get();
            let text_value = if cur.trim().is_empty() {
                "默认 $HOME".to_owned()
            } else {
                cur
            };
            view()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(radius::FIELD))
                .border_1()
                .bg(move || st_cwd_path.palette.get().field_bg)
                .border_color(move || st_cwd_path.palette.get().glass_border)
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(icon(IconName::Folder, 14.0, move || {
                    st_cwd_path.palette.get().fg_muted
                }))
                .child(
                    text(text_value)
                        .font_family(FONT_MONO)
                        .text_size(px(11.5))
                        .line_height(px(16.0))
                        .number_of_lines(2)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_color(move || st_cwd_path.palette.get().fg_secondary),
                )
                .into_element()
        }))
        .child(dynamic(move || {
            let host_id = st_cwds.new_session_host_id.get();
            let cwds = st_cwds.recent_cwds_for_host(&host_id);
            let cur = selected_cwd.get();
            let mut pills: Vec<View> = Vec::new();
            let st_def = st_cwds.clone();
            let st_def_txt = st_cwds.clone();
            let def_on = cur.is_empty();
            pills.push(press_fx(
                view()
                    .role(AccessibilityRole::Button)
                    .label("默认目录")
                    .px(px(11.0))
                    .h(px(28.0))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .on_press(move || selected_cwd.set(String::new()))
                    .style_with(move |s| {
                        let p = st_def.palette.get();
                        if def_on {
                            s.bg(p.primary).border_color(with_alpha(p.primary, 0.85))
                        } else {
                            s.bg(p.field_bg).border_color(p.glass_border)
                        }
                    })
                    .child(
                        text("默认 $HOME")
                            .font_family(FONT_MONO)
                            .text_size(px(11.5))
                            .text_color(move || {
                                let p = st_def_txt.palette.get();
                                if def_on { p.primary_fg } else { p.fg_secondary }
                            }),
                    ),
                &st_cwds,
                0.94,
                1.0,
            ));
            if !cur.is_empty() && !cwds.iter().any(|p| p == &cur) {
                let st_c = st_cwds.clone();
                let st_ct = st_cwds.clone();
                let cur_press = cur.clone();
                let cur_label = cwd_label(&cur);
                pills.push(press_fx(
                    view()
                        .role(AccessibilityRole::Button)
                        .label(cur.clone())
                        .px(px(11.0))
                        .h(px(28.0))
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .border_1()
                        .on_press(move || selected_cwd.set(cur_press.clone()))
                        .style_with(move |s| {
                            let p = st_c.palette.get();
                            s.bg(p.primary).border_color(with_alpha(p.primary, 0.85))
                        })
                        .child(
                            text(cur_label)
                                .font_family(FONT_MONO)
                                .text_size(px(11.5))
                                .text_color(move || st_ct.palette.get().primary_fg),
                        ),
                    &st_cwds,
                    0.94,
                    1.0,
                ));
            }
            for path in cwds {
                let on = cur == path;
                let path_set = path.clone();
                let st_p = st_cwds.clone();
                let st_pt = st_cwds.clone();
                let pill = view()
                    .role(AccessibilityRole::Button)
                    .label(path.clone())
                    .px(px(11.0))
                    .h(px(28.0))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .on_press(move || selected_cwd.set(path_set.clone()))
                    .style_with(move |s| {
                        let p = st_p.palette.get();
                        if on {
                            s.bg(p.primary).border_color(with_alpha(p.primary, 0.85))
                        } else {
                            s.bg(p.field_bg).border_color(p.glass_border)
                        }
                    })
                    .child(
                        text(cwd_label(&path))
                            .font_family(FONT_MONO)
                            .text_size(px(11.5))
                            .text_color(move || {
                                let p = st_pt.palette.get();
                                if on { p.primary_fg } else { p.fg_secondary }
                            }),
                    );
                pills.push(press_fx(pill, &st_cwds, 0.94, 1.0));
            }
            scroll()
                .horizontal()
                .scrollbar(false)
                .child(view().flex_row().items_center().gap(px(6.0)).children(pills))
        }));

    // --- Hero Terminal button ---
    let st_term_press = state.clone();
    let st_term_title = state.clone();
    let st_term_sub = state.clone();
    let st_term_tail = state.clone();
    let terminal_card = press_fx(
        content_card(
            state,
            CardRim::Primary,
            view()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .px(px(14.0))
                .py(px(12.0))
                .child(
                    view()
                        .w(px(36.0))
                        .h(px(36.0))
                        .rounded(px(10.0))
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .bg(rgba_u8(22, 36, 26, 1.0))
                        .child(icon_static(
                            IconName::Terminal,
                            18.0,
                            rgba_u8(78, 201, 95, 1.0),
                        )),
                )
                .child(
                    view()
                        .flex_1()
                        .gap(px(1.0))
                        .child(
                            text("打开终端")
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(15.0))
                                .text_color(move || st_term_title.palette.get().foreground),
                        )
                        .child(
                            text("启动远端默认交互式 Shell")
                                .text_size(px(12.0))
                                .text_color(move || st_term_sub.palette.get().fg_muted),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .child(
                            text("Shell")
                                .font_family(FONT_MONO)
                                .text_size(px(12.0))
                                .text_color(move || st_term_tail.palette.get().primary),
                        )
                        .child(icon(IconName::ChevronRight, 13.0, move || {
                            st_term_tail.palette.get().primary
                        })),
                ),
        )
        .role(AccessibilityRole::Button)
        .label("打开终端")
        .on_press({
            let guard = try_begin_launch.clone();
            move || {
                if !guard() {
                    return;
                }
                let host_id = st_term_press.new_session_host_id.get_untracked();
                let cwd = Some(selected_cwd.get_untracked()).filter(|s| !s.is_empty());
                let name = Some(session_name.get_untracked()).filter(|s| !s.trim().is_empty());
                st_term_press.create_remote_session(
                    &host_id,
                    Vec::new(),
                    None,
                    cwd,
                    name,
                    keep_alive.get_untracked(),
                    "Shell",
                    true,
                    false,
                );
            }
        }),
        state,
        0.98,
        0.92,
    );

    // --- hc templates (shown only when host defines templates) ---
    let st_tpl = state.clone();
    let tpl_guard = try_begin_launch.clone();
    let templates_section = dynamic(move || {
        let host_id = st_tpl.new_session_host_id.get();
        let list = st_tpl
            .templates_by_host
            .get()
            .get(&host_id)
            .cloned()
            .unwrap_or_default();
        if list.is_empty() {
            return view();
        }
        let st_h = st_tpl.clone();
        let st_sep = st_tpl.clone();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (idx, (name, desc)) in list.into_iter().enumerate() {
            if idx > 0 {
                let s2 = st_sep.clone();
                rows.push(
                    view()
                        .h(px(1.0))
                        .mx(px(12.0))
                        .bg(move || s2.palette.get().separator)
                        .into_element(),
                );
            }
            let st_p = st_tpl.clone();
            let st_t = st_tpl.clone();
            let st_d = st_tpl.clone();
            let st_arrow = st_tpl.clone();
            let name_launch = name.clone();
            let host_launch = host_id.clone();
            rows.push(
                press_fx(
                    view()
                        .role(AccessibilityRole::Button)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .px(px(12.0))
                        .h(px(46.0))
                        .on_press({
                            let guard = tpl_guard.clone();
                            move || {
                                if !guard() {
                                    return;
                                }
                                let cwd =
                                    Some(selected_cwd.get_untracked()).filter(|s| !s.is_empty());
                                let sname = Some(session_name.get_untracked())
                                    .filter(|s| !s.trim().is_empty());
                                st_p.create_remote_session(
                                    &host_launch,
                                    vec![name_launch.clone()],
                                    None,
                                    cwd,
                                    sname,
                                    keep_alive.get_untracked(),
                                    &name_launch,
                                    false,
                                    true,
                                );
                            }
                        })
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .child(
                                    text(name)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(px(13.5))
                                        .text_color(move || st_t.palette.get().foreground),
                                )
                                .child(
                                    text(if desc.is_empty() {
                                        "hc 模板".to_owned()
                                    } else {
                                        desc
                                    })
                                    .text_size(px(11.0))
                                    .number_of_lines(1)
                                    .text_color(move || st_d.palette.get().fg_muted),
                                ),
                        )
                        .child(icon(IconName::ChevronRight, 15.0, move || {
                            st_arrow.palette.get().fg_muted
                        })),
                    &st_tpl,
                    0.985,
                    0.88,
                )
                .into_element(),
            );
        }
        view()
            .gap(px(6.0))
            .child(
                text("hc 模板")
                    .text_size(px(12.0))
                    .text_color(move || st_h.palette.get().fg_muted),
            )
            .child(content_card(&st_tpl, CardRim::Default, view().children(rows)))
    });

    // --- Installed Agent CLIs (cached immediately + refreshed in background) ---
    let st_agents = state.clone();
    let agents_guard = try_begin_launch.clone();
    let agents_section = dynamic(move || {
        let host_id = st_agents.new_session_host_id.get();
        let probing = st_agents.agents_probing_host.get().as_deref() == Some(host_id.as_str());
        let probe_err = st_agents
            .agents_probe_error_by_host
            .get()
            .get(&host_id)
            .cloned();
        let detected = st_agents.detected_agents_by_host.get().get(&host_id).cloned();

        let (installed, uninstalled): (Vec<DetectedAgent>, Vec<DetectedAgent>) = match detected {
            Some(list) => list.into_iter().partition(|a| a.installed),
            None => {
                // Before the first probe finishes, show the common defaults as
                // tap-ready so users are never stuck on an empty screen.
                let fallback: Vec<DetectedAgent> = startable_agents()
                    .into_iter()
                    .take(5)
                    .map(|a| DetectedAgent {
                        key: a.key,
                        name: a.name,
                        icon: a.icon,
                        tint: a.tint,
                        tile: a.tile,
                        color: a.color,
                        run: a.run,
                        installed: true,
                    })
                    .collect();
                (fallback, Vec::new())
            }
        };

        let st_h = st_agents.clone();
        let st_status = st_agents.clone();
        let st_recheck = st_agents.clone();
        let host_recheck = host_id.clone();

        let mut rows: Vec<AnyElement> = Vec::new();
        for (idx, a) in installed.iter().enumerate() {
            if idx > 0 {
                let s2 = st_agents.clone();
                rows.push(
                    view()
                        .h(px(1.0))
                        .mx(px(12.0))
                        .bg(move || s2.palette.get().separator)
                        .into_element(),
                );
            }
            let st_launch = st_agents.clone();
            let host_launch = host_id.clone();
            let argv = a.run.clone();
            let label = a.name.clone();
            rows.push(
                agent_row(&st_agents, a, true, {
                    let guard = agents_guard.clone();
                    move || {
                        if !guard() {
                            return;
                        }
                        let cwd = Some(selected_cwd.get_untracked()).filter(|s| !s.is_empty());
                        let sname =
                            Some(session_name.get_untracked()).filter(|s| !s.trim().is_empty());
                        st_launch.create_remote_session(
                            &host_launch,
                            argv.clone(),
                            None,
                            cwd,
                            sname,
                            keep_alive.get_untracked(),
                            &label,
                            false,
                            false,
                        );
                    }
                })
                .into_element(),
            );
        }

        if installed.is_empty() && !probing {
            let st_empty = st_agents.clone();
            rows.push(
                view()
                    .px(px(14.0))
                    .py(px(12.0))
                    .child(
                        text(if probe_err.is_some() {
                            "无法检测远端已安装 CLI，可展开「更多选项」输入自定义命令。"
                        } else {
                            "未检测到常见 Agent CLI，可点击「重新检测」或使用自定义命令。"
                        })
                        .text_size(px(12.0))
                        .line_height(px(17.0))
                        .text_color(move || st_empty.palette.get().fg_muted),
                    )
                    .into_element(),
            );
        }

        let mut container = view()
            .gap(px(6.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text("启动 Agent")
                            .text_size(px(12.0))
                            .text_color(move || st_h.palette.get().fg_muted),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                text(if probing {
                                    "正在检测…".to_owned()
                                } else if probe_err.is_some() {
                                    "检测失败".to_owned()
                                } else {
                                    "已自动检测".to_owned()
                                })
                                .text_size(px(11.0))
                                .text_color(move || {
                                    let p = st_status.palette.get();
                                    if probe_err.is_some() {
                                        p.blocked
                                    } else {
                                        p.fg_dim
                                    }
                                }),
                            )
                            .child(action_pill(
                                &st_agents,
                                "重检",
                                PillTone::Neutral,
                                true,
                                false,
                                move || st_recheck.probe_host_agents(&host_recheck),
                            )),
                    ),
            )
            .child(content_card(&st_agents, CardRim::Default, view().children(rows)));

        if !uninstalled.is_empty() {
            let count = uninstalled.len();
            let st_tog = st_agents.clone();
            let st_tog_ico = st_agents.clone();
            let st_uninst_body = st_agents.clone();
            let initial_open = show_uninstalled.get_untracked();
            let (uninst_progress, uninst_body) = crate::ui::collapsible_section(
                &st_agents,
                initial_open,
                move || show_uninstalled.get(),
                move || {
                    let mut urows: Vec<AnyElement> = Vec::new();
                    for (idx, a) in uninstalled.iter().enumerate() {
                        if idx > 0 {
                            let s2 = st_uninst_body.clone();
                            urows.push(
                                view()
                                    .h(px(1.0))
                                    .mx(px(12.0))
                                    .bg(move || s2.palette.get().separator)
                                    .into_element(),
                            );
                        }
                        urows.push(agent_row(&st_uninst_body, a, false, || {}).into_element());
                    }
                    view()
                        .pt(px(4.0))
                        .child(content_card(&st_uninst_body, CardRim::Default, view().children(urows)))
                },
            );
            container = container
                .child(press_fx(
                    view()
                        .role(AccessibilityRole::Button)
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .px(px(6.0))
                        .py(px(4.0))
                        .on_press(move || show_uninstalled.update(|v| *v = !*v))
                        .child(
                            view()
                                .items_center()
                                .justify_center()
                                .bind_rotate(&uninst_progress.interpolate(&[0.0, 1.0], &[0.0, 90.0]))
                                .child(icon(IconName::ChevronRight, 13.0, move || {
                                    st_tog_ico.palette.get().fg_muted
                                })),
                        )
                        .child(
                            text(format!("未安装（{count}）"))
                                .text_size(px(12.0))
                                .text_color(move || st_tog.palette.get().fg_muted),
                        ),
                    &st_agents,
                    0.97,
                    0.85,
                ))
                .child(uninst_body);
        }
        container
    });

    // --- Collapsible Advanced Options ---
    let st_adv_tog = state.clone();
    let st_adv_ico = state.clone();
    let st_adv_body = state.clone();
    let custom_guard = try_begin_launch.clone();
    let (adv_progress, adv_body) = crate::ui::collapsible_section(
        state,
        false,
        move || advanced_open.get(),
        move || {
            let st_cmd_lbl = st_adv_body.clone();
            let st_cmd_box = st_adv_body.clone();
            let st_cmd_in = st_adv_body.clone();
            let st_name_lbl = st_adv_body.clone();
            let st_name_box = st_adv_body.clone();
            let st_name_in = st_adv_body.clone();
            let st_keep_lbl = st_adv_body.clone();
            let st_keep_sub = st_adv_body.clone();
            let st_keep_btn = st_adv_body.clone();
            let st_keep_txt = st_adv_body.clone();
            let st_run_custom = st_adv_body.clone();
            let guard_custom = custom_guard.clone();

            view().pt(px(4.0)).child(content_card(
                &st_adv_body,
                CardRim::Default,
                view()
                    .p(px(12.0))
                    .gap(px(12.0))
                    .child(
                        view()
                            .gap(px(6.0))
                            .child(
                                text("自定义命令（可选，走远端 Shell）")
                                    .text_size(px(11.5))
                                    .text_color(move || st_cmd_lbl.palette.get().fg_muted),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        view()
                                            .flex_1()
                                            .px(px(10.0))
                                            .h(px(38.0))
                                            .justify_center()
                                            .rounded(px(radius::FIELD))
                                            .bg(move || st_cmd_box.palette.get().field_bg)
                                            .border_1()
                                            .border_color(move || {
                                                st_cmd_box.palette.get().glass_border
                                            })
                                            .child(
                                                input()
                                                    .value(move || custom_line.get())
                                                    .placeholder("如：pi --model sonnet")
                                                    .placeholder_color(move || {
                                                        st_cmd_in.palette.get().fg_dim
                                                    })
                                                    .caret_color(move || {
                                                        st_cmd_in.palette.get().primary
                                                    })
                                                    .auto_capitalize(AutoCapitalize::None)
                                                    .auto_correct(false)
                                                    .on_change(move |v: &str| {
                                                        custom_line.set(v.to_owned())
                                                    })
                                                    .font_family(FONT_MONO)
                                                    .text_size(px(12.5))
                                                    .text_color(move || {
                                                        st_cmd_in.palette.get().foreground
                                                    })
                                                    .bg(transparent_black())
                                                    .p(px(0.0)),
                                            ),
                                    )
                                    .child(action_pill(
                                        &st_adv_body,
                                        "启动",
                                        PillTone::Primary,
                                        false,
                                        true,
                                        move || {
                                            let cmd = custom_line.get_untracked().trim().to_owned();
                                            if cmd.is_empty() {
                                                st_run_custom.show_toast("请输入自定义命令");
                                                return;
                                            }
                                            if !guard_custom() {
                                                return;
                                            }
                                            let host_id =
                                                st_run_custom.new_session_host_id.get_untracked();
                                            let cwd = Some(selected_cwd.get_untracked())
                                                .filter(|s| !s.is_empty());
                                            let sname = Some(session_name.get_untracked())
                                                .filter(|s| !s.trim().is_empty());
                                            st_run_custom.create_remote_session(
                                                &host_id,
                                                Vec::new(),
                                                Some(cmd.clone()),
                                                cwd,
                                                sname,
                                                keep_alive.get_untracked(),
                                                &cmd,
                                                true,
                                                false,
                                            );
                                        },
                                    )),
                            ),
                    )
                    .child(
                        view()
                            .gap(px(6.0))
                            .child(
                                text("会话名称（可选，1–32 位 a-z 0-9 - _ .）")
                                    .text_size(px(11.5))
                                    .text_color(move || st_name_lbl.palette.get().fg_muted),
                            )
                            .child(
                                view()
                                    .px(px(10.0))
                                    .h(px(38.0))
                                    .justify_center()
                                    .rounded(px(radius::FIELD))
                                    .bg(move || st_name_box.palette.get().field_bg)
                                    .border_1()
                                    .border_color(move || st_name_box.palette.get().glass_border)
                                    .child(
                                        input()
                                            .value(move || session_name.get())
                                            .placeholder("留空自动分配（如 t7）")
                                            .placeholder_color(move || {
                                                st_name_in.palette.get().fg_dim
                                            })
                                            .caret_color(move || st_name_in.palette.get().primary)
                                            .auto_capitalize(AutoCapitalize::None)
                                            .auto_correct(false)
                                            .on_change(move |v: &str| {
                                                session_name.set(v.to_owned())
                                            })
                                            .font_family(FONT_MONO)
                                            .text_size(px(12.5))
                                            .text_color(move || {
                                                st_name_in.palette.get().foreground
                                            })
                                            .bg(transparent_black())
                                            .p(px(0.0)),
                                    ),
                            ),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                view()
                                    .flex_1()
                                    .gap(px(1.0))
                                    .child(
                                        text("断线可恢复（keep）")
                                            .text_size(px(13.0))
                                            .text_color(move || {
                                                st_keep_lbl.palette.get().foreground
                                            }),
                                    )
                                    .child(
                                        text("弱网重连后按 OSC 7577 或 Shell 恢复会话")
                                            .text_size(px(11.0))
                                            .text_color(move || st_keep_sub.palette.get().fg_muted),
                                    ),
                            )
                            .child(press_fx(
                                view()
                                    .role(AccessibilityRole::Button)
                                    .px(px(12.0))
                                    .h(px(28.0))
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .border_1()
                                    .on_press(move || keep_alive.update(|v| *v = !*v))
                                    .style_with(move |s| {
                                        let p = st_keep_btn.palette.get();
                                        let on = keep_alive.get();
                                        s.bg(if on {
                                            with_alpha(p.primary, 0.16)
                                        } else {
                                            p.field_bg
                                        })
                                        .border_color(if on {
                                            with_alpha(p.primary, 0.45)
                                        } else {
                                            p.separator
                                        })
                                    })
                                    .child(
                                        text(move || {
                                            if keep_alive.get() { "已开启" } else { "已关闭" }
                                        })
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || {
                                            let p = st_keep_txt.palette.get();
                                            if keep_alive.get() {
                                                p.primary
                                            } else {
                                                p.fg_muted
                                            }
                                        }),
                                    ),
                                &st_adv_body,
                                0.94,
                                1.0,
                            )),
                    ),
            ))
        },
    );
    let advanced_section = view()
        .gap(px(4.0))
        .child(press_fx(
            view()
                .role(AccessibilityRole::Button)
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .px(px(6.0))
                .py(px(4.0))
                .on_press(move || advanced_open.update(|v| *v = !*v))
                .child(
                    view()
                        .items_center()
                        .justify_center()
                        .bind_rotate(&adv_progress.interpolate(&[0.0, 1.0], &[0.0, 90.0]))
                        .child(icon(IconName::ChevronRight, 13.0, move || {
                            st_adv_ico.palette.get().fg_muted
                        })),
                )
                .child(
                    text("更多选项（自定义命令 / 名称 / 断线恢复）")
                        .text_size(px(12.0))
                        .text_color(move || st_adv_tog.palette.get().fg_muted),
                ),
            state,
            0.97,
            0.85,
        ))
        .child(adv_body);

    let picker_anim = animated_value(0.0);
    {
        let st_p = state.clone();
        let pa = picker_anim.clone();
        effect(move || {
            let open = st_p.new_session_dir_picker_open.get();
            let mode = st_p.motion_mode.get_untracked();
            if crate::theme::motion_enabled(mode) {
                let _ = pa.spring(
                    if open { 1.0 } else { 0.0 },
                    crate::theme::spring_for(mode, "snappy"),
                );
            } else {
                pa.set(if open { 1.0 } else { 0.0 });
            }
        });
    }
    let st_main_hide = state.clone();
    let st_picker_show = state.clone();
    let main_content = view()
        .gap(px(14.0))
        .bind_opacity(&picker_anim.interpolate(&[0.0, 1.0], &[1.0, 0.0]))
        .bind_translate_x(&picker_anim.interpolate(&[0.0, 1.0], &[0.0, -14.0]))
        .child(host_row)
        .child(cwd_section)
        .child(terminal_card)
        .child(templates_section)
        .child(agents_section)
        .child(advanced_section)
        .style_with(move |s| {
            if st_main_hide.new_session_dir_picker_open.get() {
                s.hidden()
            } else {
                s
            }
        });
    let picker_content = view()
        .bind_opacity(&picker_anim)
        .bind_translate_x(&picker_anim.interpolate(&[0.0, 1.0], &[14.0, 0.0]))
        .style_with(move |s| {
            if st_picker_show.new_session_dir_picker_open.get() {
                s
            } else {
                s.hidden()
            }
        })
        .child(remote_dir_picker_view(state, picker, selected_cwd));

    let st_sheet_title = state.clone();
    crate::ui::bottom_sheet_sized_dyn(
        state,
        state.new_session_open,
        progress,
        move || st_sheet_title.t("newSession.title"),
        0.80,
        view().child(main_content).child(picker_content),
    )
}
