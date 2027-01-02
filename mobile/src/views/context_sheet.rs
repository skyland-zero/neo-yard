//! Non-invasive Agent CLI Context & Compact bottom sheet.
//!
//! Displays the active session's latest context window usage parsed by
//! `yard-agent` (when available) and sends official CLI slash commands
//! (`/context`, `/compact`, `/cost`, `/status`, `/clear`, `/new`) via
//! `terminal.send` without editing config files or transcripts.

use nsh_core::element::input;
use nsh_core::prelude::*;

use crate::models::{
    AgentCliKind, CliCommandSpec, build_compact_command, format_tokens_compact,
};
use crate::state::AppState;
use crate::theme::{FONT_MONO, HOVER_MS, radius, scaled_ms, with_alpha};
use crate::ui::icons::{IconName, icon};
use crate::ui::{CardRim, PillTone, action_pill, content_card, press_fx};

fn format_tokens_grouped(tokens: u64) -> String {
    let digits = tokens.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

fn usage_card(
    state: &AppState,
    kind: AgentCliKind,
    title: &str,
    usage: Option<&yard_core::ContextUsage>,
) -> View {
    let st_title = state.clone();
    let st_badge_bg = state.clone();
    let st_badge_fg = state.clone();
    let st_sub = state.clone();
    let st_track = state.clone();
    let st_fill = state.clone();

    let pct = usage.and_then(yard_core::ContextUsage::percent);
    let badge_text = match (pct, usage) {
        (Some(p), _) => format!("{p}%"),
        (None, Some(u)) if u.used_tokens > 0 => format_tokens_compact(u.used_tokens),
        _ => "暂未上报".to_owned(),
    };

    let subtitle = match usage {
        Some(u) if u.used_tokens > 0 => {
            let model_suffix = u
                .model
                .as_deref()
                .filter(|m| !m.trim().is_empty())
                .map(|m| format!(" · {m}"))
                .unwrap_or_default();
            if let Some(window) = u.window_tokens.filter(|&w| w > 0) {
                format!(
                    "{} / {} tokens{model_suffix}",
                    format_tokens_grouped(u.used_tokens),
                    format_tokens_grouped(window)
                )
            } else {
                format!(
                    "已使用 {} tokens（模型窗口未知）{model_suffix}",
                    format_tokens_grouped(u.used_tokens)
                )
            }
        }
        _ => {
            if kind == AgentCliKind::Claude {
                "暂未读取到 token 用量；可点击下方「上下文详情」在终端查询 /context。".to_owned()
            } else if kind == AgentCliKind::Codex {
                "暂未读取到 token_count；可点击下方「会话状态」在终端查询 /status。".to_owned()
            } else {
                "当前日志暂未提供实时上下文用量；发出下一轮对话后会自动刷新。".to_owned()
            }
        }
    };

    let mut body = view()
        .p(px(14.0))
        .gap(px(10.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            text("上下文占用")
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(13.5))
                                .text_color(move || st_title.palette.get().foreground),
                        )
                        .child(
                            text(format!("{title} · {}", kind.display_name()))
                                .font_family(FONT_MONO)
                                .text_size(px(10.5))
                                .number_of_lines(1)
                                .text_color(move || st_sub.palette.get().fg_muted),
                        ),
                )
                .child(
                    view()
                        .px(px(9.0))
                        .h(px(24.0))
                        .rounded_full()
                        .border_1()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .style_with(move |s| {
                            let p = st_badge_bg.palette.get();
                            let col = match pct {
                                Some(v) if v >= 80 => p.error,
                                Some(v) if v >= 60 => p.blocked,
                                Some(_) => p.primary,
                                None => p.fg_muted,
                            };
                            s.bg(with_alpha(col, 0.14))
                                .border_color(with_alpha(col, 0.36))
                        })
                        .child(
                            text(badge_text)
                                .font_family(FONT_MONO)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(11.5))
                                .text_color(move || {
                                    let p = st_badge_fg.palette.get();
                                    match pct {
                                        Some(v) if v >= 80 => p.error,
                                        Some(v) if v >= 60 => p.blocked,
                                        Some(_) => p.primary,
                                        None => p.fg_muted,
                                    }
                                }),
                        ),
                ),
        );

    if let Some(p_val) = pct {
        let ratio = (f32::from(p_val) / 100.0).clamp(0.02, 1.0);
        body = body.child(
            view()
                .w(relative(1.0))
                .h(px(6.0))
                .rounded_full()
                .overflow_hidden()
                .style_with(move |s| {
                    let p = st_track.palette.get();
                    s.bg(p.field_bg)
                })
                .child(
                    view()
                        .h(relative(1.0))
                        .w(relative(ratio))
                        .rounded_full()
                        .style_with(move |s| {
                            let p = st_fill.palette.get();
                            let col = if p_val >= 80 {
                                p.error
                            } else if p_val >= 60 {
                                p.blocked
                            } else {
                                p.primary
                            };
                            s.bg(col)
                        }),
                ),
        );
    }

    let st_note = state.clone();
    body = body.child(
        text(subtitle)
            .text_size(px(11.5))
            .line_height(px(16.0))
            .text_color(move || st_note.palette.get().fg_muted),
    );

    let rim = match pct {
        Some(v) if v >= 60 => CardRim::Blocked,
        Some(_) => CardRim::Primary,
        None => CardRim::Default,
    };
    content_card(state, rim, body)
}

fn compact_card(
    state: &AppState,
    spec: &'static CliCommandSpec,
    pct: Option<u8>,
    focus_input: Signal<String>,
) -> View {
    let high = pct.is_some_and(|v| v >= 75);
    let st_title = state.clone();
    let st_desc = state.clone();
    let st_send = state.clone();
    let st_btn = state.clone();
    let st_btn_txt = state.clone();

    let mut inner = view()
        .p(px(14.0))
        .gap(px(10.0))
        .child(
            view()
                .gap(px(2.0))
                .child(
                    text(if high {
                        "压缩会话（建议）"
                    } else {
                        "压缩会话"
                    })
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(13.5))
                    .text_color(move || {
                        let p = st_title.palette.get();
                        if high { p.blocked } else { p.foreground }
                    }),
                )
                .child(
                    text(format!("{} · 发送 {}", spec.description, spec.command))
                        .text_size(px(11.5))
                        .line_height(px(16.0))
                        .text_color(move || st_desc.palette.get().fg_muted),
                ),
        );

    if spec.accepts_arg {
        let st_field = state.clone();
        let st_ph = state.clone();
        let st_caret = state.clone();
        let st_fg = state.clone();
        inner = inner.child(
            view()
                .px(px(11.0))
                .h(px(38.0))
                .justify_center()
                .rounded(px(radius::FIELD))
                .border_1()
                .style_with(move |s| {
                    let p = st_field.palette.get();
                    s.bg(p.field_bg).border_color(p.glass_border)
                })
                .child(
                    input()
                        .value(move || focus_input.get())
                        .placeholder("保留重点（可选），如：保留当前 Diff 与测试结论")
                        .placeholder_color(move || st_ph.palette.get().fg_dim)
                        .caret_color(move || st_caret.palette.get().primary)
                        .selection_color(move || st_caret.palette.get().primary)
                        .on_change(move |v: &str| focus_input.set(v.to_owned()))
                        .text_size(px(12.5))
                        .text_color(move || st_fg.palette.get().foreground)
                        .bg(transparent_black())
                        .p(px(0.0)),
                ),
        );
    }

    let cta = press_fx(
        view()
            .role(AccessibilityRole::Button)
            .label("压缩会话")
            .h(px(40.0))
            .rounded_full()
            .items_center()
            .justify_center()
            .on_press(move || {
                let focus = focus_input.get_untracked();
                let Some(cmd) = build_compact_command(spec, &focus) else {
                    st_send.show_toast("压缩参数包含无效字符");
                    return;
                };
                if st_send.send_cli_slash_command_opts(&cmd, spec.reveals_terminal) {
                    focus_input.set(String::new());
                }
            })
            .style_with(move |s| {
                let p = st_btn.palette.get();
                s.bg(if high { p.blocked } else { p.primary })
            })
            .child(
                text(format!("执行 {}", spec.command))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(13.5))
                    .text_color(move || st_btn_txt.palette.get().primary_fg),
            ),
        state,
        0.97,
        0.9,
    );
    inner = inner.child(cta);

    content_card(
        state,
        if high {
            CardRim::Blocked
        } else {
            CardRim::Default
        },
        inner,
    )
}

fn action_row(
    state: &AppState,
    title: &'static str,
    subtitle: String,
    icon_name: IconName,
    destructive: bool,
    armed: bool,
    on_press: impl Fn() + 'static,
) -> View {
    let st_ico = state.clone();
    let st_title = state.clone();
    let st_sub = state.clone();
    let st_tail = state.clone();
    let st_motion = state.clone();

    let row = view()
        .role(AccessibilityRole::Button)
        .label(title)
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(10.0))
        .on_press(move || on_press())
        .transition()
        .duration(move || scaled_ms(st_motion.motion_mode.get(), HOVER_MS))
        .ease_bezier(0.22, 1.0, 0.36, 1.0)
        .active(|s| s.opacity(0.76))
        .child(icon(icon_name, 16.0, move || {
            let p = st_ico.palette.get();
            if destructive {
                p.error
            } else {
                p.primary
            }
        }))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(1.0))
                .child(
                    text(if armed { "再次点击确认" } else { title })
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(13.0))
                        .text_color(move || {
                            let p = st_title.palette.get();
                            if destructive {
                                p.error
                            } else {
                                p.foreground
                            }
                        }),
                )
                .child(
                    text(subtitle)
                        .font_family(FONT_MONO)
                        .text_size(px(10.5))
                        .number_of_lines(1)
                        .text_color(move || st_sub.palette.get().fg_muted),
                ),
        )
        .child(icon(IconName::ChevronRight, 14.0, move || {
            let p = st_tail.palette.get();
            if destructive && armed {
                p.error
            } else {
                p.fg_dim
            }
        }));
    row
}

fn quick_actions_card(
    state: &AppState,
    kind: AgentCliKind,
    armed_destructive: Signal<Option<&'static str>>,
) -> View {
    let mut rows: Vec<AnyElement> = Vec::new();
    let push_sep = |rows: &mut Vec<AnyElement>, st: &AppState| {
        if !rows.is_empty() {
            let sep = st.clone();
            rows.push(
                view()
                    .h(px(1.0))
                    .mx(px(12.0))
                    .bg(move || sep.palette.get().separator)
                    .into_element(),
            );
        }
    };

    let current_armed = armed_destructive.get();

    // Non-compact commands (context / status / cost).
    for spec in kind
        .quick_commands()
        .iter()
        .filter(|c| c.id != "compact" && !c.destructive)
    {
        push_sep(&mut rows, state);
        let st_press = state.clone();
        rows.push(
            action_row(
                state,
                spec.label,
                format!("{} · {}", spec.command, spec.description),
                IconName::Gauge,
                false,
                false,
                move || {
                    armed_destructive.set(None);
                    st_press.send_cli_slash_command_opts(spec.command, spec.reveals_terminal);
                },
            )
            .into_element(),
        );
    }

    // Direct jump to the existing Model Switch sheet.
    push_sep(&mut rows, state);
    let st_model = state.clone();
    rows.push(
        action_row(
            state,
            "切换模型",
            format!("打开模型列表（{}）", kind.picker_command()),
            IconName::Sparkles,
            false,
            false,
            move || {
                armed_destructive.set(None);
                st_model.open_model_switch();
            },
        )
        .into_element(),
    );

    // Destructive commands (/clear, /new) behind a two-tap confirmation.
    for spec in kind.quick_commands().iter().filter(|c| c.destructive) {
        push_sep(&mut rows, state);
        let is_armed = current_armed == Some(spec.id);
        let st_press = state.clone();
        rows.push(
            action_row(
                state,
                spec.label,
                if is_armed {
                    format!("确认向终端发送 {}", spec.command)
                } else {
                    format!("{} · {}", spec.command, spec.description)
                },
                IconName::Trash,
                true,
                is_armed,
                move || {
                    if is_armed {
                        armed_destructive.set(None);
                        st_press.send_cli_slash_command_opts(spec.command, spec.reveals_terminal);
                    } else {
                        armed_destructive.set(Some(spec.id));
                    }
                },
            )
            .into_element(),
        );
    }

    content_card(state, CardRim::Default, view().children(rows))
}

fn custom_command_section(state: &AppState, custom_cmd: Signal<String>) -> View {
    let st_lbl = state.clone();
    let st_field = state.clone();
    let st_ph = state.clone();
    let st_caret = state.clone();
    let st_fg = state.clone();
    let st_send = state.clone();

    view()
        .gap(px(6.0))
        .child(
            text("发送自定义斜杠命令")
                .text_size(px(11.5))
                .text_color(move || st_lbl.palette.get().fg_muted),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .px(px(11.0))
                        .h(px(38.0))
                        .justify_center()
                        .rounded(px(radius::FIELD))
                        .border_1()
                        .style_with(move |s| {
                            let p = st_field.palette.get();
                            s.bg(p.field_bg).border_color(p.glass_border)
                        })
                        .child(
                            input()
                                .value(move || custom_cmd.get())
                                .placeholder("/help 或其他 CLI 命令")
                                .placeholder_color(move || st_ph.palette.get().fg_dim)
                                .caret_color(move || st_caret.palette.get().primary)
                                .selection_color(move || st_caret.palette.get().primary)
                                .auto_capitalize(AutoCapitalize::None)
                                .auto_correct(false)
                                .on_change(move |v: &str| custom_cmd.set(v.to_owned()))
                                .font_family(FONT_MONO)
                                .text_size(px(12.5))
                                .text_color(move || st_fg.palette.get().foreground)
                                .bg(transparent_black())
                                .p(px(0.0)),
                        ),
                )
                .child(action_pill(
                    state,
                    "发送",
                    PillTone::Primary,
                    false,
                    false,
                    move || {
                        let raw = custom_cmd.get_untracked();
                        let trimmed = raw.trim();
                        if trimmed.is_empty() {
                            st_send.show_toast("请输入以 / 开头的命令");
                            return;
                        }
                        let cmd = if trimmed.starts_with('/') {
                            trimmed.to_owned()
                        } else {
                            format!("/{trimmed}")
                        };
                        if st_send.send_cli_slash_command_opts(&cmd, true) {
                            custom_cmd.set(String::new());
                        }
                    },
                )),
        )
}

pub fn context_sheet(state: &AppState, progress: AnimatedValue) -> View {
    let focus_input = signal(String::new());
    let custom_cmd = signal(String::new());
    let armed_destructive = signal(None::<&'static str>);

    // Disarm any pending destructive command confirmation when the sheet closes.
    {
        let st_open = state.clone();
        effect(move || {
            if !st_open.context_sheet_open.get() {
                spawn(async move {
                    if armed_destructive.get_untracked().is_some() {
                        armed_destructive.set(None);
                    }
                });
            }
        });
    }

    let st_info = state.clone();
    let info = computed(move || {
        let agent = st_info.active_agent.get()?;
        if !agent.is_live {
            return None;
        }
        let kind = AgentCliKind::from_hint(agent.app_hint.as_deref())?;
        Some((kind, agent.title.clone(), agent.context_usage.clone()))
    });

    let st_body = state.clone();
    let body = dynamic(move || {
        let st = st_body.clone();
        let Some((kind, title, usage)) = info.get() else {
            let st_t = st.clone();
            let st_b = st.clone();
            return Some(content_card(
                &st,
                CardRim::Default,
                view()
                    .p(px(14.0))
                    .gap(px(6.0))
                    .child(
                        text("当前会话未识别到受支持的 Agent CLI")
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(13.0))
                            .text_color(move || st_t.palette.get().foreground),
                    )
                    .child(
                        text("仅实时连接的 Claude Code / Codex / Pi / OpenCode / Antigravity 会话支持上下文面板。")
                            .text_size(px(11.5))
                            .line_height(px(16.0))
                            .text_color(move || st_b.palette.get().fg_muted),
                    ),
            ));
        };

        let pct = usage.as_ref().and_then(yard_core::ContextUsage::percent);
        let mut children: Vec<AnyElement> = vec![
            usage_card(&st, kind, &title, usage.as_ref()).into_element(),
        ];
        if let Some(compact) = kind.compact_command() {
            children.push(compact_card(&st, compact, pct, focus_input).into_element());
        }
        children.push(quick_actions_card(&st, kind, armed_destructive).into_element());
        children.push(custom_command_section(&st, custom_cmd).into_element());

        let st_foot = st.clone();
        children.push(
            text("仅发送官方 CLI 斜杠命令；不会修改配置文件、环境变量或会话日志。")
                .text_size(px(11.0))
                .line_height(px(15.0))
                .text_color(move || st_foot.palette.get().fg_dim)
                .into_element(),
        );

        Some(view().gap(px(12.0)).children(children))
    });

    let st_sheet_title = state.clone();
    crate::ui::bottom_sheet_sized_dyn(
        state,
        state.context_sheet_open,
        progress,
        move || st_sheet_title.t("context.title"),
        0.74,
        body,
    )
}
