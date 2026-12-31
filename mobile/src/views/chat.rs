//! Chat transcript: iMessage-blue user bubbles, collapsible thinking pills,
//! tool call cards with diff stats and expandable output, and assistant text.

use nsh_core::prelude::*;

use crate::models::{ChatItem, PanelMode, ToolStatus, TranscriptStatus};
use crate::state::AppState;
use crate::theme::{
    FONT_MONO, HOVER_MS, allow_box_shadows, motion_enabled, radius, rgba_u8, scaled_ms,
    with_alpha,
};
use crate::ui::icons::{IconName, icon, icon_dyn};
use crate::ui::{CardRim, PillTone, action_pill, box_shadow, content_card};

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

fn chat_block(state: &AppState, item: &ChatItem, animate: bool) -> View {
    match item {
        ChatItem::User {
            text: user_text,
            time,
            ..
        } => {
            let st_bubble = state.clone();
            let bubble = view()
                .max_w(relative(0.84))
                .rounded(px(20.0))
                .rounded_br(px(6.0))
                .px(px(14.0))
                .py(px(10.0))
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
                )
                .child(
                    text(time.clone())
                        .font_family(FONT_MONO)
                        .self_end()
                        .text_size(px(10.0))
                        .text_color(rgba_u8(255, 255, 255, 0.76)),
                );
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
            let st_pill = state.clone();
            let st_press = state.clone();
            let st_text_color = state.clone();
            let st_arrow_char = state.clone();
            let st_arrow_color = state.clone();
            let st_motion = state.clone();

            let open_styles = {
                let id = id_owned.clone();
                let st = state.clone();
                move || st.expanded_thoughts.get().contains(&id)
            };
            let open_char = {
                let id = id_owned.clone();
                let st = state.clone();
                move || st.expanded_thoughts.get().contains(&id)
            };
            let open_body = {
                let id = id_owned.clone();
                let st = state.clone();
                move || st.expanded_thoughts.get().contains(&id)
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
                .on_press(move || st_press.toggle_thought(&id_owned))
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
                    text(format!("思考过程 · {duration}"))
                        .text_size(px(12.0))
                        .text_color(move || st_text_color.palette.get().fg_secondary),
                );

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
            let id_owned = id.clone();
            let st_open = state.clone();
            let st_summary = state.clone();
            let st_diff_bg = state.clone();
            let st_diff_add = state.clone();
            let st_diff_del = state.clone();
            let st_status = state.clone();
            let st_chevron = state.clone();

            let diff_stats = *diff_stats;
            let status = *status;
            let output_str = output.clone().unwrap_or_default();

            let name_owned: String = name.to_owned();
            let summary_owned: String = summary.to_owned();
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

            let mut header_right_children: Vec<AnyElement> = Vec::new();
            if let Some((add, del)) = diff_stats {
                let st_link = state.clone();
                let id_b = id_owned.clone();
                let name_b = name_owned.clone();
                let sum_b = summary_owned.clone();
                let out_b = output_str.clone();
                let fid_b = file_id.clone();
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
            header_right_children.push(
                icon(
                    match status {
                        ToolStatus::Running => IconName::More,
                        ToolStatus::Error => IconName::Alert,
                        ToolStatus::Done => IconName::Check,
                    },
                    13.0,
                    move || {
                        let p = st_status.palette.get();
                        match status {
                            ToolStatus::Running => p.primary,
                            ToolStatus::Error => p.error,
                            ToolStatus::Done => p.done,
                        }
                    },
                )
                .into_element(),
            );
            header_right_children.push(
                icon(IconName::ChevronRight, 14.0, move || {
                    st_chevron.palette.get().fg_dim
                })
                .into_element(),
            );

            let id_card = id_owned;
            let name_card = name_owned.clone();
            let sum_card = summary_owned.clone();
            let out_card = output_str;
            let fid_card = file_id.clone();

            let card = content_card(
                state,
                CardRim::Default,
                view()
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
                    ),
            )
            .px(px(14.0))
            .py(px(11.0))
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

            wrap_enter(state, card, animate)
        }
        ChatItem::Assistant {
            text: assistant_text,
            ..
        } => {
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
        ChatItem::SystemNote {
            text: note_text,
            ..
        } => {
            let st_note = state.clone();
            wrap_enter(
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
                            .text_color(move || st_note.palette.get().fg_dim),
                    ),
                animate,
            )
        }
        ChatItem::RawFallback {
            text: raw_text,
            ..
        } => {
            let st_box = state.clone();
            let st_text = state.clone();
            wrap_enter(
                state,
                view()
                    .w(relative(1.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(radius::KEYCAP))
                    .border_1()
                    .style_with(move |s| {
                        let p = st_box.palette.get();
                        s.bg(p.island).border_color(p.glass_border)
                    })
                    .child(
                        text(raw_text.clone())
                            .font_family(FONT_MONO)
                            .text_size(px(11.5))
                            .line_height(px(16.0))
                            .text_color(move || st_text.palette.get().fg_muted),
                    ),
                animate,
            )
        }
    }
}

fn short_reason(err: &str) -> String {
    let trimmed = err.trim();
    let mut out: String = trimmed.chars().take(120).collect();
    if trimmed.chars().count() > 120 {
        out.push('…');
    }
    out
}

fn live_transcript_hint(
    state: &AppState,
    status: &TranscriptStatus,
    stale: bool,
    hydrating_cache: bool,
) -> View {
    let st_title = state.clone();
    let st_body = state.clone();
    let st_switch = state.clone();
    let (title, body): (String, String) = if hydrating_cache {
        (
            "正在载入缓存对话…".to_owned(),
            "正在读取本地缓存的聊天记录与终端快照。".to_owned(),
        )
    } else if stale {
        (
            "离线缓存 · 正在重连".to_owned(),
            "当前显示上次同步的会话内容；主机恢复后会自动刷新并可继续操作。".to_owned(),
        )
    } else {
        match status {
            TranscriptStatus::Found => (
                "正在刷新会话".to_owned(),
                "已连接远端对话流。".to_owned(),
            ),
            TranscriptStatus::Pending | TranscriptStatus::Waiting => (
                "正在等待远端 .jsonl 对话日志".to_owned(),
                "尚未匹配到会话日志（新会话可能还没写出首条记录），会自动重试；暂以终端实时文本降级。".to_owned(),
            ),
            TranscriptStatus::Unavailable(err) => (
                "远端 yard-agent 不可用".to_owned(),
                format!(
                    "{} · 自动重试中，已降级读取终端实时文本。",
                    short_reason(err)
                ),
            ),
            TranscriptStatus::TransportLost(_) => (
                "连接已断开，正在重连".to_owned(),
                "重连成功后会自动恢复对话流；当前保留已缓存内容。".to_owned(),
            ),
            TranscriptStatus::ReadFailed(err) => (
                "读取对话日志失败，重试中".to_owned(),
                format!("已保留上次同步的内容 · {}", short_reason(err)),
            ),
        }
    };
    content_card(
        state,
        CardRim::Default,
        view()
            .gap(px(6.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_1()
                            .gap(px(2.0))
                            .child(
                                text(title)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(12.5))
                                    .text_color(move || st_title.palette.get().foreground),
                            )
                            .child(
                                text(body)
                                    .text_size(px(11.5))
                                    .line_height(px(16.0))
                                    .text_color(move || st_body.palette.get().fg_muted),
                            ),
                    )
                    .child(action_pill(
                        state,
                        "切到终端",
                        PillTone::Primary,
                        true,
                        false,
                        move || st_switch.set_panel_mode(PanelMode::Terminal),
                    )),
            ),
    )
    .px(px(12.0))
    .py(px(10.0))
}

pub fn chat_view(state: &AppState) -> AnyElement {
    // One stable, virtualized list for the whole app lifetime. It only reacts
    // to the active session's chat items (not terminal text/status changes),
    // so polling never rebuilds or replays the whole transcript.
    let st_rows = state.clone();
    let chat_items = computed(move || {
        let id = st_rows.active_agent_id.get();
        let list = st_rows.agents.get();
        let agent = list.iter().find(|a| a.id == id).or_else(|| list.first());
        let agent_id = agent.map(|a| a.id.clone()).unwrap_or_default();
        let items = agent.map(|a| a.chat.clone()).unwrap_or_default();
        (agent_id, items)
    });

    let st_hint = state.clone();
    let hint_state = computed(move || {
        let id = st_hint.active_agent_id.get();
        let list = st_hint.agents.get();
        let agent = list.iter().find(|a| a.id == id).or_else(|| list.first())?;
        if !agent.is_live {
            return None;
        }
        if !agent.cache_hydrated {
            return Some((agent.transcript_status.clone(), agent.stale, true));
        }
        if agent.stale {
            return Some((TranscriptStatus::TransportLost(String::new()), true, false));
        }
        if agent.transcript_status.is_found() {
            return None;
        }
        Some((agent.transcript_status.clone(), false, false))
    });
    let st_hint_view = state.clone();
    let header = dynamic(move || {
        hint_state
            .get()
            .map(|(status, stale, hydrating)| {
                live_transcript_hint(&st_hint_view, &status, stale, hydrating).into_element()
            })
    });

    let st_list = state.clone();
    let list_ref = element_ref();
    let st_follow = state.clone();
    let rows = nsh_core::element::list(
        move || chat_items.with(|(_, items)| items.len()),
        move |at: Position| {
            let st = st_list.clone();
            let item = computed(move || {
                chat_items.with(|(agent_id, items)| {
                    (agent_id.clone(), items.get(at.index()).cloned())
                })
            });
            dynamic(move || {
                let (agent_id, item) = item.get();
                let item = item?;
                // Only items rendered for the first time play the entrance
                // animation; streaming updates to an existing item update in
                // place without replaying it.
                let animate = {
                    let mut current = st.chat_anim_agent.borrow_mut();
                    if *current != agent_id {
                        *current = agent_id.clone();
                        st.chat_anim_seen.borrow_mut().clear();
                    }
                    st.chat_anim_seen.borrow_mut().insert(item.id().to_owned())
                };
                Some(chat_block(&st, &item, animate).into_element())
            })
        },
    )
    .key_at(move |index| {
        chat_items.with(|(_, items)| {
            items
                .get(index)
                .map(|item| item.id().to_owned())
                .unwrap_or_default()
        })
    })
    .estimated_item_size(px(96.0))
    .initial_scroll_at_end()
    .follow_end(px(48.0))
    .follow_end_animated(move || motion_enabled(st_follow.motion_mode.get()))
    .scrollbar(false)
    .flex_1()
    .content_padding_top(px(64.0))
    .content_padding_bottom(px(230.0))
    .content_padding_x(px(14.0))
    .row_gap(px(12.0))
    .keyboard_dismiss_mode(KeyboardDismissMode::Interactive)
    .header(header)
    .element_ref(&list_ref);

    // Jump to the newest message when switching sessions or when the active
    // session's transcript first loads; while staying in a session, `follow_end`
    // smoothly follows new rows unless the user scrolled up to read history.
    let last_scroll = std::rc::Rc::new(std::cell::RefCell::new((String::new(), 0usize)));
    effect(move || {
        let (id, len) = chat_items.with(|(id, items)| (id.clone(), items.len()));
        let mut last = last_scroll.borrow_mut();
        let switched = last.0 != id;
        let populated = last.1 == 0 && len > 0;
        *last = (id, len);
        drop(last);
        if switched || populated {
            list_ref.scroll_to_end(false);
        }
    });

    rows.into_element()
}
