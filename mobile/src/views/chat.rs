//! Chat transcript: iMessage-blue user bubbles, collapsible thinking pills,
//! tool call cards with diff stats and expandable output, and assistant text.

use std::collections::HashSet;

use nsh_core::prelude::*;

use crate::models::{
    AgentStatus, ChatItem, MobileTab, PanelMode, SessionDisplayMode, SessionDisplayState,
    ToolStatus,
};
use crate::state::AppState;
use crate::theme::{
    FONT_MONO, HOVER_MS, allow_box_shadows, motion_enabled, radius, rgba_u8, scaled_ms,
    spring_for, with_alpha,
};
use crate::ui::icons::{IconName, icon, icon_dyn};
use crate::ui::status_indicator::{
    display_indicator, status_indicator, working_card_glow, working_dots, working_shimmer_line,
};
use crate::ui::{CardRim, PillTone, action_pill, box_shadow, content_card};

/// Continuous chat indicators only animate while the Chat pane is actually
/// visible (phone Agent tab or tablet split).
fn chat_indicator_visible(state: &AppState) -> impl Fn() -> bool + 'static {
    let st = state.clone();
    move || {
        st.panel_mode.get() == PanelMode::Chat
            && (st.active_tab.get() == MobileTab::Agent || window().width.0 >= 700.0)
    }
}

fn enter_animation(state: &AppState, en: View) -> View {
    let mode = state.motion_mode.get_untracked();
    if !motion_enabled(mode) {
        return en;
    }
    let shown = animated_value(0.0);
    let _ = shown.timing(1.0, scaled_ms(mode, 260.0), Easing::EaseOut);
    en.bind_opacity(&shown)
        .bind_translate_y(&shown.interpolate(&[0.0, 1.0], &[10.0, 0.0]))
}

fn wrap_enter(state: &AppState, en: View, animate: bool) -> View {
    if animate {
        enter_animation(state, en)
    } else {
        en
    }
}

#[derive(Clone, PartialEq)]
enum ChatRow {
    Item(ChatItem),
    CollapsedSteps {
        key: String,
        count: usize,
        expanded: bool,
        items: Vec<ChatItem>,
    },
}

impl ChatRow {
    fn key(&self) -> String {
        match self {
            Self::Item(item) => item.id().to_owned(),
            Self::CollapsedSteps { key, .. } => key.clone(),
        }
    }
}

fn flush_step_group(
    pending: &mut Vec<ChatItem>,
    out: &mut Vec<ChatRow>,
    expanded: &HashSet<String>,
) {
    if pending.is_empty() {
        return;
    }
    let first_id = pending[0].id().to_owned();
    let key = format!("steps:{first_id}");
    let count = pending.len();
    let items = std::mem::take(pending);
    let is_expanded = expanded.contains(&key);
    out.push(ChatRow::CollapsedSteps {
        key,
        count,
        expanded: is_expanded,
        items,
    });
}

fn build_chat_rows(
    items: Vec<ChatItem>,
    mode: SessionDisplayMode,
    expanded: &HashSet<String>,
) -> Vec<ChatRow> {
    if mode != SessionDisplayMode::Minimal {
        return items.into_iter().map(ChatRow::Item).collect();
    }
    let mut out = Vec::new();
    let mut pending: Vec<ChatItem> = Vec::new();
    for item in items {
        match &item {
            ChatItem::Thought { .. } => pending.push(item),
            ChatItem::Tool { status, .. } if *status != ToolStatus::Error => pending.push(item),
            ChatItem::Tool { .. } => {
                flush_step_group(&mut pending, &mut out, expanded);
                out.push(ChatRow::Item(item));
            }
            ChatItem::SystemNote { text, .. } => {
                let lower = text.to_lowercase();
                if text.contains("失败") || text.contains("错误") || lower.contains("error") {
                    flush_step_group(&mut pending, &mut out, expanded);
                    out.push(ChatRow::Item(item));
                }
            }
            ChatItem::RawFallback { .. } => {}
            _ => {
                flush_step_group(&mut pending, &mut out, expanded);
                out.push(ChatRow::Item(item));
            }
        }
    }
    flush_step_group(&mut pending, &mut out, expanded);
    out
}

fn output_preview(text: &str, max_lines: usize) -> String {
    let mut lines: Vec<&str> = text.lines().collect();
    let truncated = lines.len() > max_lines;
    lines.truncate(max_lines);
    let mut out = lines.join("\n");
    if truncated {
        out.push_str("\n…");
    }
    out
}

fn collapsed_steps_block(
    state: &AppState,
    key: &str,
    count: usize,
    expanded: bool,
    items: &[ChatItem],
    animate: bool,
) -> View {
    let st_press = state.clone();
    let st_style = state.clone();
    let st_icon = state.clone();
    let st_text = state.clone();
    let st_chevron = state.clone();
    let key_toggle = key.to_owned();
    let label = format!("已执行 {count} 个步骤");
    let header = view()
        .role(AccessibilityRole::Button)
        .label(label.clone())
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(10.0))
        .h(px(28.0))
        .rounded_full()
        .border_1()
        .on_press(move || st_press.toggle_minimal_group(&key_toggle))
        .style_with(move |s| {
            let p = st_style.palette.get();
            s.bg(p.solid_card).border_color(p.separator)
        })
        .child(icon(IconName::More, 12.0, move || {
            st_icon.palette.get().fg_muted
        }))
        .child(
            text(label)
                .text_size(px(11.5))
                .text_color(move || st_text.palette.get().fg_secondary),
        )
        .child(icon(
            if expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            },
            12.0,
            move || st_chevron.palette.get().fg_muted,
        ));
    let mut col = view().items_start().gap(px(6.0)).child(header);
    if expanded {
        for item in items {
            col = col.child(chat_block(
                state,
                item,
                false,
                SessionDisplayMode::Balanced,
            ));
        }
    }
    wrap_enter(state, col, animate)
}

fn chat_block(
    state: &AppState,
    item: &ChatItem,
    animate: bool,
    mode: SessionDisplayMode,
) -> View {
    match item {
        ChatItem::User {
            text: user_text,
            time,
            ..
        } => {
            let minimal = mode == SessionDisplayMode::Minimal;
            let st_bubble = state.clone();
            let mut bubble = view()
                .max_w(relative(if minimal { 0.88 } else { 0.84 }))
                .rounded(px(if minimal { 18.0 } else { 20.0 }))
                .rounded_br(px(6.0))
                .px(px(if minimal { 12.0 } else { 14.0 }))
                .py(px(if minimal { 8.0 } else { 10.0 }))
                .gap(px(4.0))
                .style_with(move |s| {
                    let p = st_bubble.palette.get();
                    let shadow = if p.dark || !allow_box_shadows() {
                        Vec::new()
                    } else {
                        vec![box_shadow(
                            0.0,
                            2.0,
                            8.0,
                            0.0,
                            with_alpha(p.primary, 0.20),
                            false,
                        )]
                    };
                    s.bg(p.primary).shadow(shadow)
                })
                .child(
                    text(user_text.clone())
                        .text_size(px(14.0))
                        .line_height(px(20.0))
                        .text_color(rgba_u8(255, 255, 255, 1.0)),
                );
            if !minimal {
                bubble = bubble.child(
                    text(time.clone())
                        .font_family(FONT_MONO)
                        .self_end()
                        .text_size(px(10.0))
                        .text_color(rgba_u8(255, 255, 255, 0.76)),
                );
            }
            wrap_enter(
                state,
                view().w(relative(1.0)).items_end().child(bubble),
                animate,
            )
        }
        ChatItem::Thought {
            id,
            text: thought_text,
            duration,
        } => {
            let id_owned = id.clone();
            let default_open = mode == SessionDisplayMode::Detailed;
            let st_pill = state.clone();
            let st_press = state.clone();
            let st_text_color = state.clone();
            let st_arrow_char = state.clone();
            let st_arrow_color = state.clone();
            let st_motion = state.clone();

            let open_styles = {
                let id = id_owned.clone();
                let st = state.clone();
                move || st.thought_is_open(&id, default_open)
            };
            let open_char = {
                let id = id_owned.clone();
                let st = state.clone();
                move || st.thought_is_open(&id, default_open)
            };
            let open_body = {
                let id = id_owned.clone();
                let st = state.clone();
                move || st.thought_is_open(&id, default_open)
            };

            let pill = view()
                .role(AccessibilityRole::Button)
                .label("思考过程")
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px(px(12.0))
                .h(px(28.0))
                .rounded_full()
                .border_1()
                .on_press(move || st_press.toggle_thought(&id_owned, default_open))
                .style_with(move |s| {
                    let p = st_pill.palette.get();
                    let open = open_styles();
                    let border = if open {
                        with_alpha(p.primary, 0.35)
                    } else {
                        p.separator
                    };
                    s.bg(p.solid_card).border_color(border)
                })
                .transition()
                .duration(move || scaled_ms(st_motion.motion_mode.get(), HOVER_MS))
                .ease_bezier(0.22, 1.0, 0.36, 1.0)
                .active(|s| s.scale(0.96))
                .child(icon_dyn(
                    move || {
                        if open_char() {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        }
                    },
                    12.5,
                    move || st_arrow_char.palette.get().fg_muted,
                ))
                .child(
                    text(if duration.is_empty() || duration == "—" {
                        "思考过程".to_owned()
                    } else {
                        format!("思考过程 · {duration}")
                    })
                    .text_size(px(12.0))
                    .text_color(move || st_text_color.palette.get().fg_secondary),
                )
                .child(dynamic({
                    let st_status = state.clone();
                    move || {
                        let working = st_status
                            .active_agent
                            .get()
                            .is_some_and(|a| a.status == AgentStatus::Working);
                        if !working {
                            return view().into_element();
                        }
                        let st_dots = st_status.clone();
                        working_dots(&st_dots, 2.5, chat_indicator_visible(&st_dots))
                    }
                }));

            let thought_text_owned = thought_text.clone();
            let st_thought_card = state.clone();
            let st_thought_text = state.clone();
            let thought_body = when(open_body, move || {
                let st_card = st_thought_card.clone();
                let st_text = st_thought_text.clone();
                let body_text = thought_text_owned.clone();
                view().w(relative(1.0)).child(
                    content_card(
                        &st_card,
                        CardRim::Default,
                        text(body_text)
                            .text_size(px(12.0))
                            .line_height(px(18.0))
                            .text_color(move || st_text.palette.get().fg_muted),
                    )
                    .px(px(12.0))
                    .py(px(8.0))
                    .w(relative(1.0)),
                )
            });

            let _ = (st_arrow_char, st_arrow_color, st_text_color);
            wrap_enter(
                state,
                view()
                    .items_start()
                    .gap(px(6.0))
                    .child(pill)
                    .child(thought_body),
                animate,
            )
        }
        ChatItem::Tool {
            id,
            name,
            summary,
            output,
            status,
            diff_stats,
            file_id,
        } => {
            let minimal = mode == SessionDisplayMode::Minimal;
            let detailed = mode == SessionDisplayMode::Detailed;
            let id_owned = id.clone();
            let diff_stats = *diff_stats;
            let status = *status;
            let output_str = output.clone().unwrap_or_default();
            let name_owned: String = name.to_owned();
            let summary_owned: String = summary.to_owned();

            if minimal {
                if status != ToolStatus::Error {
                    return view();
                }
                let st_open_err = state.clone();
                let st_err_icon = state.clone();
                let st_err_name = state.clone();
                let st_err_sum = state.clone();
                let st_err_chev = state.clone();
                let file_id_owned = file_id.clone();
                let err_card = content_card(
                    state,
                    CardRim::Blocked,
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(icon(IconName::Alert, 12.5, move || {
                            st_err_icon.palette.get().error
                        }))
                        .child(
                            text(format!("{name_owned} 失败"))
                                .font_family(FONT_MONO)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(11.5))
                                .text_color(move || st_err_name.palette.get().error),
                        )
                        .child(
                            text(summary_owned.clone())
                                .font_family(FONT_MONO)
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(11.5))
                                .number_of_lines(1)
                                .text_color(move || st_err_sum.palette.get().fg_muted),
                        )
                        .child(icon(IconName::ChevronRight, 13.0, move || {
                            st_err_chev.palette.get().fg_dim
                        })),
                )
                .px(px(10.0))
                .py(px(7.0))
                .role(AccessibilityRole::Button)
                .on_press(move || {
                    st_open_err.open_detail_tool(
                        id_owned.clone(),
                        name_owned.clone(),
                        summary_owned.clone(),
                        output_str.clone(),
                        status,
                        diff_stats,
                        file_id_owned.clone(),
                        file_id_owned.is_some(),
                    );
                });
                return wrap_enter(state, err_card, animate);
            }

            let st_open = state.clone();
            let st_summary = state.clone();
            let st_diff_bg = state.clone();
            let st_diff_add = state.clone();
            let st_diff_del = state.clone();
            let st_status = state.clone();
            let st_chevron = state.clone();
            let dot_color = {
                let st = state.clone();
                let tool_name = name_owned.clone();
                move || {
                    let p = st.palette.get();
                    match tool_name.as_str() {
                        "Edit" => p.blocked,
                        "Bash" => p.done,
                        _ => p.primary,
                    }
                }
            };

            let id_card = id_owned;
            let name_card = name_owned.clone();
            let sum_card = summary_owned.clone();
            let out_card = output_str;
            let fid_card = file_id.clone();

            let mut header_right_children: Vec<AnyElement> = Vec::new();
            if let Some((add, del)) = diff_stats {
                let st_link = state.clone();
                let id_b = id_card.clone();
                let name_b = name_card.clone();
                let sum_b = sum_card.clone();
                let out_b = out_card.clone();
                let fid_b = fid_card.clone();
                header_right_children.push(
                    view()
                        .role(AccessibilityRole::Button)
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .px(px(8.0))
                        .h(px(20.0))
                        .rounded_full()
                        .border_1()
                        .style_with(move |s| {
                            let p = st_diff_bg.palette.get();
                            s.bg(with_alpha(p.done, 0.16))
                                .border_color(with_alpha(p.done, 0.36))
                        })
                        .on_press(move || {
                            st_link.open_detail_tool(
                                id_b.clone(),
                                name_b.clone(),
                                sum_b.clone(),
                                out_b.clone(),
                                status,
                                diff_stats,
                                fid_b.clone(),
                                true,
                            );
                        })
                        .child(
                            text(format!("+{add}"))
                                .font_family(FONT_MONO)
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(10.5))
                                .text_color(move || st_diff_add.palette.get().git_add),
                        )
                        .child(
                            text(format!("-{del}"))
                                .font_family(FONT_MONO)
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(10.5))
                                .text_color(move || st_diff_del.palette.get().git_del),
                        )
                        .into_element(),
                );
            }
            if detailed {
                let st_status_text = state.clone();
                let label = match status {
                    ToolStatus::Running => "运行中",
                    ToolStatus::Error => "出错",
                    ToolStatus::Done => "已完成",
                };
                header_right_children.push(
                    text(label)
                        .font_family(FONT_MONO)
                        .text_size(px(10.0))
                        .text_color(move || {
                            let p = st_status_text.palette.get();
                            match status {
                                ToolStatus::Running => p.working,
                                ToolStatus::Error => p.error,
                                ToolStatus::Done => p.done,
                            }
                        })
                        .into_element(),
                );
            }
            if status == ToolStatus::Running {
                header_right_children.push(status_indicator(
                    state,
                    AgentStatus::Working,
                    8.0,
                    chat_indicator_visible(state),
                ));
            } else {
                header_right_children.push(
                    icon(
                        match status {
                            ToolStatus::Error => IconName::Alert,
                            _ => IconName::Check,
                        },
                        13.0,
                        move || {
                            let p = st_status.palette.get();
                            match status {
                                ToolStatus::Error => p.error,
                                _ => p.done,
                            }
                        },
                    )
                    .into_element(),
                );
            }
            header_right_children.push(
                icon(IconName::ChevronRight, 14.0, move || {
                    st_chevron.palette.get().fg_dim
                })
                .into_element(),
            );

            let header_row = view()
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
                                .w(px(7.0))
                                .h(px(7.0))
                                .rounded_full()
                                .flex_shrink_0()
                                .bg(dot_color.clone()),
                        )
                        .child(
                            text(name_owned)
                                .font_family(FONT_MONO)
                                .font_weight(FontWeight::SEMIBOLD)
                                .flex_shrink_0()
                                .text_size(px(12.0))
                                .text_color(dot_color),
                        )
                        .child(
                            text(summary_owned)
                                .font_family(FONT_MONO)
                                .flex_1()
                                .text_size(px(12.0))
                                .number_of_lines(1)
                                .text_color(move || st_summary.palette.get().fg_secondary),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .children(header_right_children),
                );

            let mut body = view().flex_col().gap(px(8.0)).child(header_row);
            if detailed {
                let trimmed = out_card.trim();
                if !trimmed.is_empty() {
                    let preview = output_preview(trimmed, 6);
                    let st_out_bg = state.clone();
                    let st_out_text = state.clone();
                    body = body.child(
                        view()
                            .w(relative(1.0))
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(radius::FIELD))
                            .border_1()
                            .style_with(move |s| {
                                let p = st_out_bg.palette.get();
                                s.bg(p.field_bg).border_color(p.glass_border)
                            })
                            .child(
                                text(preview)
                                    .font_family(FONT_MONO)
                                    .text_size(px(11.0))
                                    .line_height(px(15.0))
                                    .text_color(move || st_out_text.palette.get().fg_muted),
                            ),
                    );
                }
            }

            let mut card = content_card(
                state,
                if status == ToolStatus::Running {
                    CardRim::Working
                } else {
                    CardRim::Default
                },
                body,
            )
            .px(px(14.0))
            .py(px(if detailed { 12.0 } else { 11.0 }))
            .role(AccessibilityRole::Button)
            .on_press(move || {
                // Open the right-side Liquid Glass inspector drawer inside the
                // active session instead of jumping away to the Code tab.
                st_open.open_detail_tool(
                    id_card.clone(),
                    name_card.clone(),
                    sum_card.clone(),
                    out_card.clone(),
                    status,
                    diff_stats,
                    fid_card.clone(),
                    fid_card.is_some(),
                );
            });
            if status == ToolStatus::Running {
                card = card
                    .relative()
                    .child(working_card_glow(state, chat_indicator_visible(state)))
                    .child(working_shimmer_line(state, chat_indicator_visible(state)));
            }

            wrap_enter(state, card, animate)
        }
        ChatItem::Assistant {
            text: assistant_text,
            ..
        } => {
            if state.render_markdown.get() {
                let streaming = state
                    .active_agent
                    .get()
                    .is_some_and(|a| a.status == AgentStatus::Working);
                let st_styles = state.clone();
                let md_styles = move || {
                    use nsh_base::text_view::PartStyle;
                    use nsh_core::element::StyleRefinement;
                    let p = st_styles.palette.get();
                    let root = PartStyle(
                        StyleRefinement::default()
                            .text_size(px(14.0))
                            .line_height(px(22.0))
                            .text_color(p.foreground)
                            .into(),
                    );
                    let h1 = PartStyle(
                        StyleRefinement::default()
                            .text_size(px(17.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.foreground)
                            .into(),
                    );
                    let h2 = PartStyle(
                        StyleRefinement::default()
                            .text_size(px(16.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.foreground)
                            .into(),
                    );
                    let h3 = PartStyle(
                        StyleRefinement::default()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.foreground)
                            .into(),
                    );
                    let code = PartStyle(
                        StyleRefinement::default()
                            .text_color(p.primary)
                            .bg(p.field_bg)
                            .rounded(px(4.0))
                            .into(),
                    );
                    let code_block = PartStyle(
                        StyleRefinement::default()
                            .bg(p.field_bg)
                            .rounded(px(radius::FIELD))
                            .into(),
                    );
                    let code_block_code = PartStyle(
                        StyleRefinement::default()
                            .text_size(px(12.0))
                            .line_height(px(18.0))
                            .text_color(p.foreground)
                            .into(),
                    );
                    let link = PartStyle(
                        StyleRefinement::default().text_color(p.primary).into(),
                    );
                    let blockquote = PartStyle(
                        StyleRefinement::default().text_color(p.fg_muted).into(),
                    );
                    let table_cell = PartStyle(
                        StyleRefinement::default()
                            .text_size(px(12.5))
                            .text_color(p.foreground)
                            .into(),
                    );
                    nsh_base::TextViewStyles {
                        root: Some(root),
                        heading1: Some(h1),
                        heading2: Some(h2),
                        heading3: Some(h3),
                        code: Some(code),
                        code_block: Some(code_block),
                        code_block_code: Some(code_block_code),
                        link: Some(link),
                        blockquote: Some(blockquote),
                        table_cell: Some(table_cell),
                        ..Default::default()
                    }
                };
                let markdown = nsh_base::text_view()
                    .markdown(Some(SharedString::from(assistant_text.clone())))
                    .options(nsh_base::MarkdownOptions {
                        streaming,
                        preserve_line_breaks: true,
                        ..nsh_base::MarkdownOptions::default()
                    })
                    .styles(md_styles)
                    .selectable(true)
                    .links(nsh_base::TextViewLinks::Open)
                    .code_block_actions(vec![nsh_base::TextViewCodeAction::new("copy")
                        .with_label("复制代码")])
                    .w_full();
                wrap_enter(
                    state,
                    view()
                        .w(relative(1.0))
                        .px(px(4.0))
                        .py(px(2.0))
                        .child(markdown),
                    animate,
                )
            } else {
                let st_text = state.clone();
                wrap_enter(
                    state,
                    view().px(px(4.0)).py(px(2.0)).child(
                        text(assistant_text.clone())
                            .text_size(px(14.0))
                            .line_height(px(22.0))
                            .text_color(move || st_text.palette.get().foreground),
                    ),
                    animate,
                )
            }
        }
        ChatItem::SystemNote {
            text: note_text,
            ..
        } => {
            let st_note = state.clone();
            if mode == SessionDisplayMode::Minimal {
                let st_err = state.clone();
                return wrap_enter(
                    state,
                    view()
                        .w(relative(1.0))
                        .items_center()
                        .px(px(6.0))
                        .py(px(2.0))
                        .child(
                            text(note_text.clone())
                                .font_family(FONT_MONO)
                                .text_size(px(11.0))
                                .line_height(px(16.0))
                                .text_color(move || st_err.palette.get().error),
                        ),
                    animate,
                );
            }
            let note_value = if mode == SessionDisplayMode::Detailed {
                format!("系统 · {note_text}")
            } else {
                note_text.clone()
            };
            wrap_enter(
                state,
                view()
                    .w(relative(1.0))
                    .items_center()
                    .px(px(6.0))
                    .py(px(2.0))
                    .child(
                        text(note_value)
                            .font_family(FONT_MONO)
                            .text_size(px(11.0))
                            .line_height(px(16.0))
                            .text_color(move || st_note.palette.get().fg_dim),
                    ),
                animate,
            )
        }
        ChatItem::RawFallback {
            text: raw_text,
            ..
        } => {
            if mode == SessionDisplayMode::Minimal {
                return view();
            }
            let collapsed = mode == SessionDisplayMode::Balanced;
            let st_box = state.clone();
            let st_text = state.clone();
            let mut raw = text(raw_text.clone())
                .font_family(FONT_MONO)
                .text_size(px(11.5))
                .line_height(px(16.0))
                .text_color(move || st_text.palette.get().fg_muted);
            if collapsed {
                raw = raw.number_of_lines(1);
            }
            wrap_enter(
                state,
                view()
                    .w(relative(1.0))
                    .px(px(10.0))
                    .py(px(if collapsed { 6.0 } else { 8.0 }))
                    .rounded(px(radius::KEYCAP))
                    .border_1()
                    .style_with(move |s| {
                        let p = st_box.palette.get();
                        s.bg(p.island).border_color(p.glass_border)
                    })
                    .child(raw),
                animate,
            )
        }
    }
}

#[derive(Clone)]
enum NoticeAction {
    None,
    Reconnect(String),
    SwitchTerminal,
}

/// Unified session status strip: shows connection / sync states and the
/// working state in one place. Working only appears after the session is
/// connected and its transcript is attached.
fn session_status_strip(
    state: &AppState,
    display: &SessionDisplayState,
    progress: &AnimatedValue,
) -> View {
    let st_title = state.clone();
    let st_body = state.clone();
    let rim = match display {
        SessionDisplayState::Working
        | SessionDisplayState::Reconnecting { .. }
        | SessionDisplayState::LoadingCache
        | SessionDisplayState::WaitingTranscript => CardRim::Working,
        _ => CardRim::Blocked,
    };
    let (title, body, action): (String, String, NoticeAction) = match display {
        SessionDisplayState::Working => (
            "正在工作".to_owned(),
            "Agent 正在执行任务".to_owned(),
            NoticeAction::None,
        ),
        SessionDisplayState::Reconnecting { host, .. } => (
            if host.trim().is_empty() {
                "连接已断开 · 正在重连".to_owned()
            } else {
                format!("正在重新连接 {host}…")
            },
            "正在恢复 SSH 与 herdr-core 会话，缓存内容仍可浏览。".to_owned(),
            NoticeAction::None,
        ),
        SessionDisplayState::OfflineCached {
            machine_id,
            host,
            error,
        } => (
            if host.trim().is_empty() {
                "主机离线 · 只读缓存".to_owned()
            } else {
                format!("{host} 离线 · 只读缓存")
            },
            error
                .clone()
                .unwrap_or_else(|| "连接恢复后会自动刷新会话；当前为只读缓存。".to_owned()),
            NoticeAction::Reconnect(machine_id.clone()),
        ),
        SessionDisplayState::LoadingCache => (
            "正在载入缓存对话…".to_owned(),
            "正在读取本地缓存的聊天记录与终端快照。".to_owned(),
            NoticeAction::None,
        ),
        SessionDisplayState::WaitingTranscript => (
            "正在等待远端对话日志".to_owned(),
            "尚未匹配到会话日志，会自动重试；暂以终端实时文本降级。".to_owned(),
            NoticeAction::SwitchTerminal,
        ),
        SessionDisplayState::TranscriptError { title, detail } => {
            (title.clone(), detail.clone(), NoticeAction::SwitchTerminal)
        }
        _ => (String::new(), String::new(), NoticeAction::None),
    };
    let marker = display_indicator(
        state,
        display.clone(),
        8.0,
        chat_indicator_visible(state),
    );
    let is_working = matches!(display, SessionDisplayState::Working);
    let mut row = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(marker)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(1.0))
                .child(
                    text(title)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(12.0))
                        .number_of_lines(1)
                        .text_color(move || st_title.palette.get().foreground),
                )
                .child(
                    text(body)
                        .text_size(px(11.0))
                        .line_height(px(15.0))
                        .number_of_lines(2)
                        .text_color(move || st_body.palette.get().fg_muted),
                ),
        );
    if is_working {
        let st_dots = state.clone();
        row = row.child(working_dots(
            &st_dots,
            3.0,
            chat_indicator_visible(&st_dots),
        ));
    }
    match action {
        NoticeAction::None => {}
        NoticeAction::Reconnect(id) => {
            let st_act = state.clone();
            row = row.child(action_pill(
                state,
                "重连",
                PillTone::Primary,
                true,
                true,
                move || {
                    st_act.reconnect_machine(&id);
                },
            ));
        }
        NoticeAction::SwitchTerminal => {
            let st_act = state.clone();
            row = row.child(action_pill(
                state,
                "切到终端",
                PillTone::Primary,
                true,
                false,
                move || {
                    st_act.set_panel_mode(PanelMode::Terminal);
                },
            ));
        }
    }
    view()
        .w(relative(1.0))
        .bind_opacity(progress)
        .bind_translate_y(&progress.interpolate(&[0.0, 1.0], &[-6.0, 0.0]))
        .child(content_card(state, rim, row).px(px(12.0)).py(px(9.0)))
}

pub fn chat_view(state: &AppState) -> AnyElement {
    // One stable, virtualized list for the whole app lifetime. It only reacts
    // to the active session's chat items (not terminal text/status changes),
    // so polling never rebuilds or replays the whole transcript.
    let st_rows = state.clone();
    let chat_rows = computed(move || {
        let id = st_rows.active_agent_id.get();
        let mode = st_rows.session_display_mode.get();
        let render_md = st_rows.render_markdown.get();
        // On phone the chat pane stays mounted behind other tabs; skip
        // rebuilding/scanning the transcript while it is not visible.
        if st_rows.active_tab.get() != MobileTab::Agent && window().width.0 < 700.0 {
            return (String::new(), mode, render_md, Vec::new());
        }
        // Never fall back to another session's chat: an empty/missing active
        // id must render an empty transcript, not leak a different session.
        let (agent_id, items) = st_rows.agents.with(|list| {
            list.iter()
                .find(|a| a.id == id)
                .map(|a| (a.id.clone(), a.chat.clone()))
                .unwrap_or_default()
        });
        let prefix = format!("{agent_id}\u{1f}");
        let expanded: HashSet<String> = st_rows
            .minimal_expanded_groups
            .with(|set| {
                set.iter()
                    .filter_map(|key| key.strip_prefix(&prefix).map(str::to_owned))
                    .collect()
            });
        let rows = build_chat_rows(items, mode, &expanded);
        (agent_id, mode, render_md, rows)
    });

    // Unified session status strip (reconnecting / offline / sync / working).
    let st_display = state.clone();
    let display_state = computed(move || crate::session_status::active_session_display(&st_display));
    let strip_progress = animated_value(0.0);
    let strip_mounted = signal(false);
    let strip_snapshot: Signal<Option<SessionDisplayState>> = signal(None);
    {
        let st = state.clone();
        let sp = strip_progress.clone();
        let sm = strip_mounted;
        let ss = strip_snapshot;
        let seq_gen = std::rc::Rc::new(std::cell::Cell::new(0u64));
        effect(move || {
            let current = display_state.get();
            let visible = current
                .as_ref()
                .is_some_and(SessionDisplayState::show_strip);
            let mode = st.motion_mode.get_untracked();
            let anim = motion_enabled(mode);
            let g = seq_gen.get().wrapping_add(1);
            seq_gen.set(g);
            let gen_ref = seq_gen.clone();
            let sp_run = sp.clone();
            spawn(async move {
                if gen_ref.get() != g {
                    return;
                }
                if visible {
                    if let Some(display) = current {
                        let was_mounted = sm.get_untracked();
                        ss.set(Some(display));
                        sm.set(true);
                        if !was_mounted {
                            if anim {
                                sp_run.set(0.0);
                                sp_run.spring(1.0, spring_for(mode, "snappy"));
                            } else {
                                sp_run.set(1.0);
                            }
                        } else if !anim {
                            sp_run.set(1.0);
                        }
                    }
                } else if anim {
                    sp_run.spring(0.0, spring_for(mode, "snappy"));
                    timer(std::time::Duration::from_millis(160)).await;
                    if gen_ref.get() == g
                        && display_state
                            .get_untracked()
                            .as_ref()
                            .is_none_or(|d| !d.show_strip())
                    {
                        sm.set(false);
                        ss.set(None);
                    }
                } else {
                    sp_run.set(0.0);
                    sm.set(false);
                    ss.set(None);
                }
            });
        });
    }
    let st_strip = state.clone();
    let strip_progress_view = strip_progress.clone();
    let strip_slot = dynamic(move || {
        if !strip_mounted.get() {
            return view().into_element();
        }
        let Some(display) = strip_snapshot.get() else {
            return view().into_element();
        };
        view()
            .px(px(12.0))
            .pb(px(6.0))
            .child(session_status_strip(&st_strip, &display, &strip_progress_view))
            .into_element()
    });

    let st_list = state.clone();
    let st_gap = state.clone();
    let list_ref = element_ref();
    let rows = nsh_core::element::list(
        move || chat_rows.with(|(_, _, _, rows)| rows.len()),
        move |at: Position| {
            let st = st_list.clone();
            let row = computed(move || {
                chat_rows.with(|(agent_id, mode, render_md, rows)| {
                    (
                        agent_id.clone(),
                        *mode,
                        *render_md,
                        rows.get(at.index()).cloned(),
                    )
                })
            });
            dynamic(move || {
                let (agent_id, mode, _render_md, row) = row.get();
                let row = row?;
                // Only rows rendered for the first time play the entrance
                // animation; streaming updates to an existing item update in
                // place without replaying it.
                let animate = {
                    let mut current = st.chat_anim_agent.borrow_mut();
                    if *current != agent_id {
                        *current = agent_id.clone();
                        st.chat_anim_seen.borrow_mut().clear();
                    }
                    st.chat_anim_seen.borrow_mut().insert(row.key())
                };
                Some(match row {
                    ChatRow::Item(item) => {
                        chat_block(&st, &item, animate, mode).into_element()
                    }
                    ChatRow::CollapsedSteps {
                        key,
                        count,
                        expanded,
                        items,
                    } => collapsed_steps_block(&st, &key, count, expanded, &items, animate)
                        .into_element(),
                })
            })
        },
    )
    .key_at(move |index| {
        chat_rows.with(|(_, _, _, rows)| rows.get(index).map(ChatRow::key).unwrap_or_default())
    })
    .estimated_item_size(px(96.0))
    .initial_scroll_at_end()
    // Follow content growth immediately (no animated catch-up, which made
    // streaming output visibly slide back to earlier rows) and keep rows
    // scrolling underneath the floating top bar.
    .follow_end(px(96.0))
    .scrollbar(false)
    .flex_1()
    .content_inset(EdgeInsets {
        // Top bar is 8pt (phone) / 10pt (tablet) + 38pt tall; content starts
        // right under it and scrolls underneath the floating bar.
        top: px(if window().width.0 >= 700.0 { 48.0 } else { 46.0 }),
        right: px(0.0),
        bottom: px(0.0),
        left: px(0.0),
    })
    .content_padding_top(px(0.0))
    .content_padding_bottom(px(230.0))
    .content_padding_x(px(0.0))
    .row_gap(move || {
        let st = st_gap.clone();
        px(match st.session_display_mode.get() {
            SessionDisplayMode::Minimal => 8.0,
            SessionDisplayMode::Balanced => 12.0,
            SessionDisplayMode::Detailed => 14.0,
        })
    })
    .keyboard_dismiss_mode(KeyboardDismissMode::Interactive)
    .header(strip_slot)
    .element_ref(&list_ref);

    // Jump to the newest message when switching sessions or when the active
    // session's transcript first loads; while staying in a session, `follow_end`
    // smoothly follows new rows unless the user scrolled up to read history.
    let last_scroll = std::rc::Rc::new(std::cell::RefCell::new((String::new(), 0usize)));
    effect(move || {
        let (id, len) = chat_rows.with(|(id, _, _, rows)| (id.clone(), rows.len()));
        let mut last = last_scroll.borrow_mut();
        let switched = last.0 != id;
        let populated = last.1 == 0 && len > 0;
        *last = (id, len);
        drop(last);
        if switched || populated {
            list_ref.scroll_to_end(false);
        }
    });

    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .child(rows)
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(id: &str, status: ToolStatus) -> ChatItem {
        ChatItem::Tool {
            id: id.to_owned(),
            name: "Bash".to_owned(),
            summary: "ls".to_owned(),
            output: Some("out".to_owned()),
            status,
            diff_stats: None,
            file_id: None,
        }
    }

    #[test]
    fn minimal_rows_collapse_steps_and_keep_errors() {
        let items = vec![
            ChatItem::Thought {
                id: "t1".to_owned(),
                text: "thinking".to_owned(),
                duration: "2s".to_owned(),
            },
            tool("a1", ToolStatus::Done),
            ChatItem::User {
                id: "u1".to_owned(),
                text: "hi".to_owned(),
                time: "10:00".to_owned(),
            },
            ChatItem::Assistant {
                id: "r1".to_owned(),
                text: "hello".to_owned(),
            },
            tool("a2", ToolStatus::Error),
            ChatItem::SystemNote {
                id: "s1".to_owned(),
                text: "普通提示".to_owned(),
            },
            ChatItem::SystemNote {
                id: "s2".to_owned(),
                text: "发送失败：boom".to_owned(),
            },
            ChatItem::RawFallback {
                id: "raw".to_owned(),
                text: "raw".to_owned(),
            },
        ];
        let expanded = HashSet::new();
        let rows = build_chat_rows(items, SessionDisplayMode::Minimal, &expanded);
        assert!(matches!(
            &rows[0],
            ChatRow::CollapsedSteps { count: 2, expanded: false, .. }
        ));
        assert!(matches!(&rows[1], ChatRow::Item(ChatItem::User { .. })));
        assert!(matches!(&rows[2], ChatRow::Item(ChatItem::Assistant { .. })));
        assert!(matches!(&rows[3], ChatRow::Item(ChatItem::Tool { status: ToolStatus::Error, .. })));
        assert!(matches!(&rows[4], ChatRow::Item(ChatItem::SystemNote { id, .. }) if id == "s2"));
        assert_eq!(rows.len(), 5);

        let mut expanded = HashSet::new();
        expanded.insert("steps:t1".to_owned());
        let rows = build_chat_rows(
            vec![
                ChatItem::Thought {
                    id: "t1".to_owned(),
                    text: "thinking".to_owned(),
                    duration: "2s".to_owned(),
                },
            ],
            SessionDisplayMode::Minimal,
            &expanded,
        );
        assert!(matches!(
            &rows[0],
            ChatRow::CollapsedSteps { expanded: true, .. }
        ));
    }

    #[test]
    fn balanced_and_detailed_keep_all_items() {
        let items = vec![
            tool("a1", ToolStatus::Done),
            ChatItem::RawFallback {
                id: "raw".to_owned(),
                text: "raw".to_owned(),
            },
        ];
        let expanded = HashSet::new();
        assert_eq!(build_chat_rows(items.clone(), SessionDisplayMode::Balanced, &expanded).len(), 2);
        assert_eq!(build_chat_rows(items, SessionDisplayMode::Detailed, &expanded).len(), 2);
    }
}
