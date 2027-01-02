//! Non-invasive Agent CLI model switch sheet.
//!
//! It only reads each CLI's official model catalog (`pi --list-models`,
//! `opencode models`, `agy models`, `codex debug models --bundled`) and sends
//! official CLI slash commands (`/model`, `/models`) to the active terminal
//! through `terminal.send`; it never edits agent config files, environment
//! variables, transcripts, or chat state.

use nsh_core::element::input;
use nsh_core::prelude::*;

use crate::models::{
    AgentCliKind, AgentModelOption, build_direct_model_command,
};
use crate::state::AppState;
use crate::theme::{
    FONT_MONO, HOVER_MS, motion_enabled, radius, scaled_ms, with_alpha,
};
use crate::ui::icons::{IconName, icon};
use crate::ui::{CardRim, PillTone, action_pill, content_card, press_fx};

fn info_card(state: &AppState, kind: AgentCliKind, title: &str) -> View {
    let st_title = state.clone();
    let st_kind = state.clone();
    let st_sub = state.clone();
    content_card(
        state,
        CardRim::Default,
        view()
            .p(px(12.0))
            .gap(px(4.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(title.to_owned())
                            .font_weight(FontWeight::SEMIBOLD)
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(13.0))
                            .number_of_lines(1)
                            .text_color(move || st_title.palette.get().foreground),
                    )
                    .child(
                        text(kind.display_name())
                            .font_family(FONT_MONO)
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(10.5))
                            .text_color(move || st_kind.palette.get().primary),
                    ),
            )
            .child(
                text("只发送 Agent CLI 自带命令，不改配置、不改写会话日志、不重启终端。")
                    .text_size(px(11.5))
                    .line_height(px(16.0))
                    .text_color(move || st_sub.palette.get().fg_muted),
            ),
    )
}

fn model_provider(model: &AgentModelOption) -> Option<&str> {
    let (provider, _) = model.id.split_once('/')?;
    let provider = provider.trim();
    if provider.is_empty() {
        None
    } else {
        Some(provider)
    }
}

fn provider_options(models: &[AgentModelOption]) -> Vec<String> {
    let mut providers: Vec<String> = Vec::new();
    for model in models {
        if let Some(provider) = model_provider(model)
            && !providers.iter().any(|item| item == provider)
        {
            providers.push(provider.to_owned());
        }
    }
    providers
}

fn model_row(state: &AppState, kind: AgentCliKind, model: &AgentModelOption) -> View {
    let st_press = state.clone();
    let st_label = state.clone();
    let st_detail = state.clone();
    let st_tail = state.clone();
    let model_id = model.id.clone();
    let label = model.label.clone();
    let detail = model.detail.clone();
    let direct = kind.supports_direct_model();
    let tail_text = if direct { "切换" } else { "选择器" };
    let accessibility = if direct {
        format!("切换到模型 {}", model.id)
    } else {
        format!("打开选择器选择模型 {}", model.id)
    };
    let row = view()
        .role(AccessibilityRole::Button)
        .label(accessibility)
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(9.0))
        .on_press(move || {
            if direct {
                let Some(cmd) = build_direct_model_command(kind, &model_id) else {
                    st_press.show_toast("无法生成模型切换命令");
                    return;
                };
                st_press.send_cli_slash_command(&cmd);
            } else {
                st_press.send_cli_slash_command(kind.picker_command());
            }
        })
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(2.0))
                .child(
                    text(label)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(13.0))
                        .number_of_lines(1)
                        .text_color(move || st_label.palette.get().foreground),
                )
                .child(
                    text(detail)
                        .font_family(FONT_MONO)
                        .text_size(px(10.5))
                        .number_of_lines(1)
                        .text_color(move || st_detail.palette.get().fg_muted),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .flex_shrink_0()
                .child(
                    text(tail_text)
                        .text_size(px(11.5))
                        .text_color(move || st_tail.palette.get().primary),
                )
                .child(icon(IconName::ChevronRight, 13.0, move || {
                    st_tail.palette.get().primary
                })),
        );
    press_fx(row, state, 0.985, 0.86)
}

fn loading_card(state: &AppState, kind: AgentCliKind) -> View {
    let st_text = state.clone();
    let st_cmd = state.clone();
    let st_dot = state.clone();
    let dot = dynamic(move || {
        let p = st_dot.palette.get();
        let animate = motion_enabled(st_dot.motion_mode.get());
        let dot = view().w(px(7.0)).h(px(7.0)).rounded_full().bg(p.primary);
        (if animate { dot.animate_pulse() } else { dot }).into_element()
    });
    content_card(
        state,
        CardRim::Default,
        view()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .p(px(12.0))
            .child(dot)
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(2.0))
                    .child(
                        text(format!("正在读取 {} 模型列表…", kind.display_name()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(12.5))
                            .text_color(move || st_text.palette.get().foreground),
                    )
                    .child(
                        text(
                            kind.models_command()
                                .map(|parts| parts.join(" "))
                                .unwrap_or_default(),
                        )
                        .font_family(FONT_MONO)
                        .text_size(px(10.5))
                        .number_of_lines(1)
                        .text_color(move || st_cmd.palette.get().fg_muted),
                    ),
            ),
    )
}

fn error_card(state: &AppState, message: &str, retryable: bool) -> View {
    let st_msg = state.clone();
    let st_retry = state.clone();
    let mut card = view()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .p(px(12.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .child(
                    text(message.to_owned())
                        .text_size(px(12.0))
                        .line_height(px(17.0))
                        .text_color(move || st_msg.palette.get().fg_secondary),
                ),
        );
    if retryable {
        card = card.child(action_pill(
            state,
            "重试",
            PillTone::Neutral,
            true,
            false,
            move || st_retry.refresh_model_list(),
        ));
    }
    content_card(state, CardRim::Default, card)
}

fn models_section(
    state: &AppState,
    agent_id: String,
    kind: AgentCliKind,
    provider_filter: Signal<String>,
) -> AnyElement {
    let st_models = state.clone();
    dynamic(move || {
        let list_state = st_models.model_list.get();
        // Guard against showing a previous session/CLI's cached models while
        // the newly selected session's list is still loading.
        if list_state.agent_id != agent_id || list_state.kind != Some(kind) {
            return loading_card(&st_models, kind).into_element();
        }
        let models = list_state.models;
        let loading = list_state.loading;
        let error = list_state.error;

        if loading && models.is_empty() {
            return loading_card(&st_models, kind).into_element();
        }
        if models.is_empty() {
            let retryable = kind.models_command().is_some();
            let message = error.unwrap_or_else(|| {
                format!("{} 未返回可用模型", kind.display_name())
            });
            return error_card(&st_models, &message, retryable).into_element();
        }

        let providers = provider_options(&models);

        let st_title = st_models.clone();
        let st_count = st_models.clone();
        let mut header = view()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        text("可用模型")
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(12.5))
                            .text_color(move || st_title.palette.get().foreground),
                    )
                    .child(
                        text(if loading {
                            "刷新中…".to_owned()
                        } else {
                            format!("{} 个", models.len())
                        })
                        .font_family(FONT_MONO)
                        .text_size(px(10.5))
                        .text_color(move || st_count.palette.get().fg_muted),
                    ),
            );
        if kind.models_command().is_some() {
            let st_refresh = st_models.clone();
            header = header.child(action_pill(
                &st_models,
                "刷新",
                PillTone::Neutral,
                true,
                false,
                move || {
                    if !st_refresh.model_list.get_untracked().loading {
                        st_refresh.refresh_model_list();
                    }
                },
            ));
        }

        let caption = match kind {
            AgentCliKind::Claude => {
                "Claude Code 未提供独立列表命令，以下为官方别名；完整账号模型请用下方选择器。"
            }
            AgentCliKind::OpenCode => {
                "来自 opencode models 的只读列表；OpenCode 仅支持在 /models 选择器中切换，点按模型会打开选择器。"
            }
            _ => "来自 CLI 官方只读列表；点按模型即向终端发送 /model <模型> 切换。",
        };
        let st_caption = st_models.clone();
        let mut section = view().gap(px(8.0)).child(header).child(
            text(caption)
                .text_size(px(11.0))
                .line_height(px(15.0))
                .text_color(move || st_caption.palette.get().fg_muted),
        );

        // Read `provider_filter` inside each chip and inside the row list
        // `dynamic` instead of here, so tapping a provider chip keeps the chip
        // bar mounted (preserving scroll position and smooth color transitions).
        if providers.len() > 1 {
            let mut chips: Vec<View> = Vec::new();
            let all_options = std::iter::once(String::new())
                .chain(providers.iter().cloned())
                .collect::<Vec<_>>();
            for provider in all_options {
                let is_all = provider.is_empty();
                let label = if is_all {
                    "全部".to_owned()
                } else {
                    provider.clone()
                };
                let provider_set = provider.clone();
                let provider_style = provider.clone();
                let provider_text = provider.clone();
                let providers_s = providers.clone();
                let providers_t = providers.clone();
                let st_chip_style = st_models.clone();
                let st_chip_text = st_models.clone();
                let st_chip_motion = st_models.clone();
                let chip = view()
                    .role(AccessibilityRole::Button)
                    .label(format!("筛选模型提供方 {label}"))
                    .px(px(11.0))
                    .h(px(28.0))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .on_press(move || provider_filter.set(provider_set.clone()))
                    .style_with(move |s| {
                        let p = st_chip_style.palette.get();
                        let raw = provider_filter.get();
                        let selected = if providers_s.iter().any(|x| x == &raw) {
                            raw
                        } else {
                            String::new()
                        };
                        if selected == provider_style {
                            s.bg(p.primary).border_color(with_alpha(p.primary, 0.85))
                        } else {
                            s.bg(p.field_bg).border_color(p.glass_border)
                        }
                    })
                    .transition()
                    .duration(move || scaled_ms(st_chip_motion.motion_mode.get(), HOVER_MS))
                    .ease_bezier(0.22, 1.0, 0.36, 1.0)
                    .child(
                        text(label)
                            .font_family(FONT_MONO)
                            .text_size(px(11.0))
                            .text_color(move || {
                                let p = st_chip_text.palette.get();
                                let raw = provider_filter.get();
                                let selected = if providers_t.iter().any(|x| x == &raw) {
                                    raw
                                } else {
                                    String::new()
                                };
                                if selected == provider_text {
                                    p.primary_fg
                                } else {
                                    p.fg_secondary
                                }
                            }),
                    );
                chips.push(press_fx(chip, &st_models, 0.94, 1.0));
            }
            section = section.child(
                scroll()
                    .horizontal()
                    .scrollbar(false)
                    .child(view().flex_row().items_center().gap(px(6.0)).children(chips)),
            );
        }

        // Let `bottom_sheet_sized`'s own vertical scroll handle the list
        // directly (no nested vertical `scroll()`, avoiding touch contention).
        let st_rows = st_models.clone();
        let providers_list = providers.clone();
        let models_list = models.clone();
        let list_card = dynamic(move || {
            let raw = provider_filter.get();
            let selected = if providers_list.iter().any(|item| item == &raw) {
                raw
            } else {
                String::new()
            };
            let visible: Vec<&AgentModelOption> = models_list
                .iter()
                .filter(|model| {
                    selected.is_empty()
                        || model_provider(model).is_some_and(|provider| provider == selected)
                })
                .collect();
            let st_sep = st_rows.clone();
            let mut rows: Vec<AnyElement> = Vec::with_capacity(visible.len() * 2);
            for (index, model) in visible.iter().enumerate() {
                if index > 0 {
                    let sep = st_sep.clone();
                    rows.push(
                        view()
                            .h(px(1.0))
                            .mx(px(12.0))
                            .bg(move || sep.palette.get().separator)
                            .into_element(),
                    );
                }
                rows.push(model_row(&st_rows, kind, model).into_element());
            }
            content_card(&st_rows, CardRim::Default, view().children(rows))
        });
        section = section.child(list_card);
        section.into_element()
    })
}

fn cli_body(
    state: &AppState,
    agent_id: String,
    kind: AgentCliKind,
    title: &str,
    model_input: Signal<String>,
    provider_filter: Signal<String>,
) -> View {
    let st_pick = state.clone();
    let st_pick_title = state.clone();
    let st_pick_sub = state.clone();
    let st_pick_arrow = state.clone();
    let picker = press_fx(
        content_card(
            state,
            CardRim::Primary,
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .p(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            text(format!("打开 {} 模型选择器", kind.display_name()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(13.0))
                                .text_color(move || st_pick_title.palette.get().foreground),
                        )
                        .child(
                            text(format!(
                                "发送 {} · 由 CLI 展示可用模型",
                                kind.picker_command()
                            ))
                            .font_family(FONT_MONO)
                            .text_size(px(11.0))
                            .text_color(move || st_pick_sub.palette.get().fg_muted),
                        ),
                )
                .child(icon(IconName::ChevronRight, 15.0, move || {
                    st_pick_arrow.palette.get().fg_dim
                })),
        )
        .role(AccessibilityRole::Button)
        .label(format!("打开 {} 模型选择器", kind.display_name()))
        .on_press(move || {
            st_pick.send_cli_slash_command(kind.picker_command());
        }),
        state,
        0.98,
        0.92,
    );

    let st_note = state.clone();
    let note = text(kind.behavior_note())
        .text_size(px(11.5))
        .line_height(px(16.0))
        .text_color(move || st_note.palette.get().fg_muted);

    let mut content = view()
        .gap(px(12.0))
        .child(info_card(state, kind, title))
        .child(models_section(state, agent_id, kind, provider_filter))
        .child(picker)
        .child(note);

    if kind.supports_direct_model() {
        let st_field = state.clone();
        let st_placeholder = state.clone();
        let st_caret = state.clone();
        let st_input_text = state.clone();
        let st_send = state.clone();
        let st_hint = state.clone();
        let submit_direct: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(move || {
            let value = model_input.get_untracked();
            let Some(cmd) = build_direct_model_command(kind, &value) else {
                st_send.show_toast("请输入模型名称或 ID");
                return;
            };
            if st_send.send_cli_slash_command(&cmd) {
                model_input.set(String::new());
            }
        });

        let field = view()
            .px(px(10.0))
            .h(px(40.0))
            .justify_center()
            .rounded(px(radius::FIELD))
            .border_1()
            .style_with(move |s| {
                let p = st_field.palette.get();
                s.bg(p.field_bg).border_color(p.glass_border)
            })
            .child(
                input()
                    .value(move || model_input.get())
                    .placeholder(kind.direct_placeholder())
                    .placeholder_color(move || st_placeholder.palette.get().fg_dim)
                    .caret_color(move || st_caret.palette.get().primary)
                    .selection_color(move || st_caret.palette.get().primary)
                    .auto_capitalize(AutoCapitalize::None)
                    .auto_correct(false)
                    .on_change(move |v: &str| model_input.set(v.to_owned()))
                    .on_submit({
                        let submit = submit_direct.clone();
                        move |_: &str| submit()
                    })
                    .font_family(FONT_MONO)
                    .text_size(px(12.5))
                    .text_color(move || st_input_text.palette.get().foreground)
                    .bg(transparent_black())
                    .p(px(0.0)),
            );

        let send = action_pill(
            state,
            "发送",
            PillTone::Primary,
            false,
            false,
            {
                let submit = submit_direct.clone();
                move || submit()
            },
        );

        content = content
            .child(
                text("直接指定模型（可选）")
                    .text_size(px(11.5))
                    .text_color(move || st_hint.palette.get().fg_muted),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(view().flex_1().min_w(px(0.0)).child(field))
                    .child(send),
            )
            .child(
                text(kind.direct_hint())
                    .text_size(px(11.0))
                    .line_height(px(15.0))
                    .text_color(move || st_hint.palette.get().fg_dim),
            );
    }

    content
}

fn unsupported(state: &AppState) -> View {
    let st_title = state.clone();
    let st_body = state.clone();
    content_card(
        state,
        CardRim::Default,
        view()
            .p(px(12.0))
            .gap(px(6.0))
            .child(
                text("当前会话未识别到受支持的 Agent CLI")
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(13.0))
                    .text_color(move || st_title.palette.get().foreground),
            )
            .child(
                text("目前支持 Claude Code / Codex / Pi / OpenCode / Antigravity。也可以切到终端手动输入 CLI 的 /model 命令。")
                    .text_size(px(11.5))
                    .line_height(px(16.0))
                    .text_color(move || st_body.palette.get().fg_muted),
            ),
    )
}

pub fn model_switch_sheet(state: &AppState, progress: AnimatedValue) -> View {
    let model_input = signal(String::new());
    let provider_filter = signal(String::new());
    {
        let st_reset = state.clone();
        let seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
        let last_agent = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
        effect(move || {
            let open = st_reset.model_switch_open.get();
            let active = st_reset.active_agent_id.get();
            let switched = *last_agent.borrow() != active;
            if switched {
                *last_agent.borrow_mut() = active;
            }
            if !open || switched {
                let g = seq.get().wrapping_add(1);
                seq.set(g);
                let seq_ref = seq.clone();
                spawn(async move {
                    if seq_ref.get() == g {
                        model_input.set(String::new());
                        provider_filter.set(String::new());
                    }
                });
            }
        });
    }
    let st_info = state.clone();
    let info = computed(move || {
        let agent = st_info.active_agent.get()?;
        let kind = AgentCliKind::from_hint(agent.app_hint.as_deref())?;
        Some((agent.id.clone(), kind, agent.title.clone(), agent.is_live))
    });

    let st_body = state.clone();
    let body = dynamic(move || {
        let st = st_body.clone();
        match info.get() {
            Some((agent_id, kind, title, true)) => {
                Some(cli_body(&st, agent_id, kind, &title, model_input, provider_filter))
            }
            _ => Some(unsupported(&st)),
        }
    });

    let st_sheet_title = state.clone();
    crate::ui::bottom_sheet_sized_dyn(
        state,
        state.model_switch_open,
        progress,
        move || st_sheet_title.t("modelSwitch.title"),
        0.78,
        body,
    )
}
