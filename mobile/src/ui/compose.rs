//! Agent dock controls: ComposeBar, floating ApprovalBar and the terminal
//! KeyStrip.

use nsh_core::element::input;
use nsh_core::prelude::*;

use crate::models::{
    AgentCliKind, CliCommandSpec, PanelMode, SessionDisplayState, slash_command_fill_text,
    slash_command_suggestions,
};
use crate::session_status;
use crate::state::AppState;
use crate::theme::{
    FONT_MONO, HOVER_MS, allow_box_shadows, motion_enabled, radius, rgba_u8, scaled_ms,
    spring_for, with_alpha,
};
use crate::ui::icons::{IconName, icon};
use crate::ui::{
    GlassOpts, GlassTint, PillTone, Tint, action_pill, box_shadow, glass_surface, is_tablet,
    overlay_open, press_fx,
};

/// Inline slash-command suggestions shared by Chat compose, Terminal compose
/// and direct Terminal input. Filters against the draft's first token and
/// animates in/out using the Liquid Glass tokens.
pub fn slash_suggestion_bar(
    state: &AppState,
    draft: impl Fn() -> String + 'static,
    on_pick: impl Fn(CliCommandSpec) + 'static,
) -> View {
    let st_kind = state.clone();
    let progress = animated_value(0.0);
    let mounted = signal(false);
    let specs_sig: Signal<Vec<CliCommandSpec>> = signal(Vec::new());
    {
        let st = state.clone();
        let p = progress.clone();
        let m = mounted;
        let snap = specs_sig;
        let seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
        effect(move || {
            let text = draft();
            let trimmed = text.trim_start();
            let wanted = if trimmed.starts_with('/') {
                let kind = st.active_agent.with(|agent| {
                    agent
                        .as_ref()
                        .and_then(|a| AgentCliKind::from_hint(a.app_hint.as_deref()))
                });
                slash_command_suggestions(kind, &text)
            } else {
                Vec::new()
            };
            if wanted.is_empty() && !m.get_untracked() {
                return;
            }
            let mode = st_kind.motion_mode.get_untracked();
            let anim = motion_enabled(mode);
            let g = seq.get().wrapping_add(1);
            seq.set(g);
            let seq_ref = seq.clone();
            let p_run = p.clone();
            spawn(async move {
                if seq_ref.get() != g {
                    return;
                }
                if !wanted.is_empty() {
                    let was = m.get_untracked();
                    snap.set(wanted);
                    m.set(true);
                    if !was {
                        if anim {
                            p_run.set(0.0);
                            p_run.spring(1.0, spring_for(mode, "snappy"));
                        } else {
                            p_run.set(1.0);
                        }
                    } else if anim {
                        // Re-shown during the hide animation: restore target opacity.
                        p_run.spring(1.0, spring_for(mode, "snappy"));
                    } else {
                        p_run.set(1.0);
                    }
                } else if anim {
                    p_run.spring(0.0, spring_for(mode, "snappy"));
                    timer(std::time::Duration::from_millis(140)).await;
                    if seq_ref.get() == g {
                        m.set(false);
                        snap.set(Vec::new());
                    }
                } else {
                    p_run.set(0.0);
                    m.set(false);
                    snap.set(Vec::new());
                }
            });
        });
    }
    let st_bg = state.clone();
    let st_cmd = state.clone();
    let st_lbl = state.clone();
    let st_act = state.clone();
    let on_pick = std::rc::Rc::new(on_pick);
    let bar = dynamic(move || -> AnyElement {
        if !mounted.get() {
            return view().into_element();
        }
        let specs = specs_sig.get();
        if specs.is_empty() {
            return view().into_element();
        }
        let mut row = view().flex_row().items_center().gap(px(6.0));
        for spec in specs {
            let st_chip = st_bg.clone();
            let st_command = st_cmd.clone();
            let st_label = st_lbl.clone();
            let st_press = st_act.clone();
            let pick = on_pick.clone();
            let chip = view()
                .role(AccessibilityRole::Button)
                .label(format!("{} {}", spec.command, spec.label))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .h(px(30.0))
                .px(px(10.0))
                .rounded_full()
                .border_1()
                .on_press(move || pick(spec))
                .style_with(move |s| {
                    let p = st_chip.palette.get();
                    s.bg(p.solid_card)
                        .border_color(with_alpha(p.primary, 0.34))
                })
                .transition()
                .duration(move || scaled_ms(st_press.motion_mode.get(), HOVER_MS))
                .ease_bezier(0.22, 1.0, 0.36, 1.0)
                .active(|s| s.scale(0.94).opacity(0.9))
                .child(
                    text(spec.command)
                        .font_family(FONT_MONO)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(11.5))
                        .text_color(move || st_command.palette.get().primary),
                )
                .child(
                    text(spec.label)
                        .text_size(px(11.0))
                        .text_color(move || st_label.palette.get().fg_muted),
                );
            row = row.child(chip);
        }
        view()
            .pb(px(6.0))
            .child(
                scroll()
                    .horizontal()
                    .scrollbar(false)
                    .keyboard_taps(KeyboardTaps::Handled)
                    .child(row),
            )
            .into_element()
    });
    view()
        .w(relative(1.0))
        .flex_shrink_0()
        .bind_opacity(&progress)
        .bind_translate_y(&progress.interpolate(&[0.0, 1.0], &[6.0, 0.0]))
        .child(bar)
}

pub fn compose_bar(state: &AppState) -> View {
    let st_input = state.clone();
    let st_input_value = state.clone();
    let st_input_change = state.clone();
    let st_placeholder = state.clone();
    let st_caret = state.clone();
    let st_disabled = state.clone();
    let st_frost = state.clone();
    let st_send_style = state.clone();
    let st_send_block = state.clone();
    let st_send_press = state.clone();
    let st_send_long = state.clone();
    let st_send_icon = state.clone();
    let st_send_icon_fg = state.clone();
    let st_send_icon_stop = state.clone();

    let input_ref = element_ref();
    let input_el = input()
        .multiline(true)
        .element_ref(&input_ref)
        .value(move || st_input_value.active_compose_draft())
        .placeholder({
            let st = st_placeholder.clone();
            move || st.t("compose.placeholder")
        })
        .placeholder_color(move || st_placeholder.palette.get().fg_dim)
        .caret_color(move || st_caret.palette.get().primary)
        .selection_color(move || st_caret.palette.get().primary)
        .submit_behavior(SubmitBehavior::Newline)
        .disabled(move || {
            overlay_open(&st_disabled)
                || session_status::active_session_display(&st_disabled)
                    .is_some_and(|d| d.blocks_compose())
        })
        .on_change(move |v: &str| st_input_change.set_active_compose_draft(v))
        .max_h(px(96.0))
        .text_size(px(14.0))
        .line_height(px(20.0))
        .text_color(move || st_input.palette.get().foreground)
        .bg(transparent_black())
        .p(px(0.0));

    let st_send_lbl = state.clone();
    let send = press_fx(
        view()
            .role(AccessibilityRole::Button)
            .label(move || st_send_lbl.t("compose.send"))
            .items_center()
            .justify_center()
            .w(px(36.0))
            .h(px(36.0))
            .rounded_full()
            .on_press(move || {
                let working = session_status::active_session_display(&st_send_press)
                    .is_some_and(|d| matches!(d, SessionDisplayState::Working));
                let draft = st_send_press.active_compose_draft_now();
                let has_images = !st_send_press
                    .pending_chat_images
                    .with_untracked(Vec::is_empty);
                if working && draft.trim().is_empty() && !has_images {
                    st_send_press.stop_active_agent();
                    return;
                }
                st_send_press.submit_composer(&draft, false);
            })
            .on_long_press(move || {
                let working = session_status::active_session_display(&st_send_long)
                    .is_some_and(|d| matches!(d, SessionDisplayState::Working));
                let draft = st_send_long.active_compose_draft_now();
                let has_images = !st_send_long
                    .pending_chat_images
                    .with_untracked(Vec::is_empty);
                if working && draft.trim().is_empty() && !has_images {
                    st_send_long.stop_active_agent();
                } else if !draft.trim().is_empty() || has_images {
                    st_send_long.submit_composer(&draft, true);
                }
            })
            .style_with(move |s| {
                let p = st_send_style.palette.get();
                let display = session_status::active_session_display(&st_send_block);
                let working = display
                    .as_ref()
                    .is_some_and(|d| matches!(d, SessionDisplayState::Working));
                let blocked = display.as_ref().is_some_and(|d| d.blocks_compose());
                let uploading = st_send_style.uploading_chat_images.get();
                let has_images = !st_send_style.pending_chat_images.with(Vec::is_empty);
                let empty = st_send_style.active_compose_draft().trim().is_empty() && !has_images;
                let stop_mode = working && empty;
                let can_send = !empty && !blocked && !uploading;
                let bg = if stop_mode {
                    p.foreground
                } else if can_send {
                    p.primary
                } else {
                    with_alpha(p.primary, 0.35)
                };
                let shadow = if can_send && !stop_mode && allow_box_shadows() {
                    vec![box_shadow(
                        0.0,
                        4.0,
                        16.0,
                        0.0,
                        with_alpha(p.primary, 0.45),
                        false,
                    )]
                } else {
                    Vec::new()
                };
                s.bg(bg).shadow(shadow)
            })
            .child(dynamic(move || {
                let working = session_status::active_session_display(&st_send_icon)
                    .is_some_and(|d| matches!(d, SessionDisplayState::Working));
                let has_images = !st_send_icon.pending_chat_images.with(Vec::is_empty);
                let empty = st_send_icon.active_compose_draft().trim().is_empty() && !has_images;
                if working && empty {
                    icon(IconName::Stop, 14.0, move || {
                        st_send_icon_stop.palette.get().ground
                    })
                    .into_element()
                } else {
                    icon(IconName::ArrowUp, 17.0, move || {
                        st_send_icon_fg.palette.get().primary_fg
                    })
                    .into_element()
                }
            })),
        state,
        0.91,
        1.0,
    );

    // Queued follow-up prompts shown above the composer (only for the active
    // session). Tap 立即发送 to steer now, or × to remove.
    let st_queue = state.clone();
    let queue_row = dynamic(move || {
        let Some(agent) = st_queue.active_agent.get() else {
            return view().into_element();
        };
        let list = st_queue
            .queued_prompts
            .get()
            .get(&agent.id)
            .cloned()
            .unwrap_or_default();
        if list.is_empty() {
            return view().into_element();
        }
        let mut col = view().flex_col().gap(px(4.0)).pb(px(6.0));
        for prompt in list {
            let preview = if prompt.text.chars().count() > 40 {
                let mut s: String = prompt.text.chars().take(40).collect();
                s.push('…');
                s
            } else {
                prompt.text.clone()
            };
            let agent_now = agent.id.clone();
            let pid_now = prompt.id.clone();
            let agent_remove = agent.id.clone();
            let pid_remove = prompt.id.clone();
            let st_now = st_queue.clone();
            let st_remove = st_queue.clone();
            let st_remove_icon = st_queue.clone();
            let st_chip_bg = st_queue.clone();
            let st_chip_text = st_queue.clone();
            let st_tag = st_queue.clone();
            let st_action = st_queue.clone();
            col = col.child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .h(px(26.0))
                    .rounded(px(8.0))
                    .border_1()
                    .style_with(move |s| {
                        let p = st_chip_bg.palette.get();
                        s.bg(p.field_bg).border_color(p.glass_border)
                    })
                    .child(
                        text("排队")
                            .font_family(FONT_MONO)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(9.5))
                            .text_color(move || st_tag.palette.get().fg_dim),
                    )
                    .child(
                        text(preview)
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(11.5))
                            .number_of_lines(1)
                            .text_color(move || st_chip_text.palette.get().fg_secondary),
                    )
                    .child(action_pill(
                        &st_action,
                        "立即发送",
                        PillTone::Primary,
                        true,
                        false,
                        move || st_now.send_queued_prompt_now(&agent_now, &pid_now),
                    ))
                    .child(
                        view()
                            .role(AccessibilityRole::Button)
                            .label("删除排队消息")
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded_full()
                            .items_center()
                            .justify_center()
                            .on_press(move || {
                                st_remove.remove_queued_prompt(&agent_remove, &pid_remove)
                            })
                            .child(icon(IconName::Close, 10.0, move || {
                                st_remove_icon.palette.get().fg_muted
                            })),
                    ),
            );
        }
        col.into_element()
    });

    let st_sugg = state.clone();
    let st_sugg_pick = state.clone();
    let suggestion_row = slash_suggestion_bar(
        state,
        move || st_sugg.active_compose_draft(),
        move |spec| {
            st_sugg_pick.set_active_compose_draft(&slash_command_fill_text(&spec));
            input_ref.focus();
        },
    );

    let st_pick = state.clone();
    let st_pick_lbl = state.clone();
    let st_pick_ico = state.clone();
    let pick_btn = press_fx(
        view()
            .role(AccessibilityRole::Button)
            .label(move || st_pick_lbl.t("image.pick"))
            .w(px(30.0))
            .h(px(34.0))
            .rounded_full()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .on_press(move || st_pick.pick_chat_images())
            .child(icon(IconName::Image, 16.0, move || {
                st_pick_ico.palette.get().fg_muted
            })),
        state,
        0.90,
        1.0,
    );

    let st_paste = state.clone();
    let st_paste_lbl = state.clone();
    let st_paste_ico = state.clone();
    let paste_btn = press_fx(
        view()
            .role(AccessibilityRole::Button)
            .label(move || st_paste_lbl.t("image.paste"))
            .w(px(28.0))
            .h(px(34.0))
            .rounded_full()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .on_press(move || st_paste.paste_chat_image())
            .child(icon(IconName::Clipboard, 15.0, move || {
                st_paste_ico.palette.get().fg_muted
            })),
        state,
        0.90,
        1.0,
    );

    let st_pending = state.clone();
    let pending_images_row = dynamic(move || {
        let items = st_pending.pending_chat_images.get();
        if items.is_empty() {
            return view().into_element();
        }
        let mut strip = view()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .pt(px(6.0))
            .pr(px(6.0))
            .pb(px(8.0));
        for img in items {
            let st_rm = st_pending.clone();
            let st_rm_lbl = st_pending.clone();
            let st_border = st_pending.clone();
            let id_rm = img.id.clone();
            strip = strip.child(
                view()
                    .relative()
                    .w(px(56.0))
                    .h(px(56.0))
                    .flex_shrink_0()
                    .child(
                        image(nsh_core::element::ImageSrc::from(img.preview_uri))
                            .w(px(56.0))
                            .h(px(56.0))
                            .rounded(px(10.0))
                            .border_curve(BorderCurve::Continuous)
                            .object_fit(nsh_core::ResizeMode::Cover)
                            .border_1()
                            .border_color(move || st_border.palette.get().glass_border),
                    )
                    .child(
                        view()
                            .role(AccessibilityRole::Button)
                            .label(move || st_rm_lbl.t("image.removePending"))
                            .absolute()
                            .top(px(-5.0))
                            .right(px(-5.0))
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded_full()
                            .items_center()
                            .justify_center()
                            .bg(rgba_u8(15, 23, 42, 0.86))
                            .border_1()
                            .border_color(rgba_u8(255, 255, 255, 0.25))
                            .on_press(move || st_rm.remove_pending_chat_image(&id_rm))
                            .child(icon(IconName::Close, 10.0, || rgba_u8(255, 255, 255, 1.0))),
                    ),
            );
        }
        scroll()
            .horizontal()
            .scrollbar(false)
            .keyboard_taps(KeyboardTaps::Handled)
            .child(strip)
            .into_element()
    });

    let st_typing = state.clone();
    let opts = GlassOpts::new(radius::COMPOSE)
        .strong()
        .interactive()
        .tint_with(move || GlassTint::Composer {
            typing: !st_typing.active_compose_draft().trim().is_empty()
                || !st_typing.pending_chat_images.with(Vec::is_empty),
        })
        .frosted(move || {
            // Keep the native Liquid Glass material mounted while the software
            // keyboard is open as well: toggling the glass mode on IME show
            // used to both drop the glass effect and recreate the surface,
            // which made the focused input lose focus.
            (st_frost.active_tab.get() == crate::models::MobileTab::Agent
                || is_tablet())
                && !overlay_open(&st_frost)
        });

    glass_surface(
        state,
        opts,
        view()
            .flex_col()
            .child(suggestion_row)
            .child(queue_row)
            .child(pending_images_row)
            .child(
                view()
                    .flex_row()
                    .items_end()
                    .gap(px(6.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(2.0))
                            .flex_shrink_0()
                            .child(pick_btn)
                            .child(paste_btn),
                    )
                    // Multiline inputs top-align their text, so center the input box
                    // itself in a 36px single-line row; the send button stays bottom
                    // aligned once the draft grows.
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .min_h(px(36.0))
                            .justify_center()
                            .child(input_el),
                    )
                    .child(send),
            ),
    )
    // Make the whole composer surface capture taps and focus the input:
    // a non-pressable Box lets taps in the glass padding/row gaps fall
    // through to the chat ScrollBox behind, whose keyboardShouldPersistTaps
    // handling then dismisses the IME instead of focusing/keeping the input.
    .on_press(move || input_ref.focus())
    .px(px(14.0))
    .py(px(10.0))
}

pub fn approval_bar(state: &AppState, prompt: &str) -> View {
    let prompt = prompt.to_owned();
    let st_title = state.clone();
    let st_allow = state.clone();
    let st_term = state.clone();
    let st_reject = state.clone();

    let st_frost = state.clone();
    glass_surface(
        state,
        GlassOpts::new(radius::CARD)
            .strong()
            .tint(GlassTint::Wash)
            .rim(Tint::Blocked(0.58))
            .glow(Tint::Blocked(0.16))
            .frosted(move || {
                st_frost.panel_mode.get() == PanelMode::Chat
                    && (st_frost.active_tab.get() == crate::models::MobileTab::Agent
                        || is_tablet())
                    && !overlay_open(&st_frost)
            }),
        view()
            .gap(px(8.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        view()
                            .w(px(8.0))
                            .h(px(8.0))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(move || st_title.palette.get().blocked),
                    )
                    .child(
                        text(format!("等待确认 · {prompt}"))
                            .font_weight(FontWeight::MEDIUM)
                            .flex_1()
                            .text_size(px(12.5))
                            .number_of_lines(1)
                            .text_color(move || st_title.palette.get().blocked),
                    ),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        view().flex_1().child(action_pill(
                            state,
                            "拒绝 (n)",
                            PillTone::Neutral,
                            true,
                            false,
                            move || st_reject.respond_approval(false),
                        )),
                    )
                    .child(
                        view().flex_1().child(action_pill(
                            state,
                            "允许 (y)",
                            PillTone::Amber,
                            true,
                            false,
                            move || st_allow.respond_approval(true),
                        )),
                    )
                    .child(
                        view().flex_1().child(action_pill(
                            state,
                            state.t_untracked("agent.switchTerminal"),
                            PillTone::Neutral,
                            true,
                            false,
                            move || st_term.set_panel_mode(PanelMode::Terminal),
                        )),
                    ),
            ),
    )
    .px(px(12.0))
    .py(px(10.0))
}

const KEYS: [&str; 11] = [
    "输入", "Esc", "Ctrl", "Alt", "Tab", "↑", "↓", "←", "→", "^C", "粘贴",
];

pub fn key_strip(state: &AppState) -> View {
    let mut keys: Vec<View> = Vec::with_capacity(KEYS.len());
    for key in KEYS {
        let min_w = if key.chars().count() > 2 { 42.0 } else { 34.0 };
        let st_press = state.clone();
        let st_style = state.clone();
        let st_text = state.clone();
        let st_text_style = state.clone();
        let st_motion = state.clone();

        let keycap = view()
            .role(AccessibilityRole::Button)
            .label(key)
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .min_w(px(min_w))
            .h(px(30.0))
            .pl(px(8.0))
            .pr(px(8.0))
            .rounded(px(radius::KEYCAP))
            .border_1()
            .on_press(move || st_press.send_special_key(key))
            .style_with(move |s| {
                let p = st_style.palette.get();
                let active = (key == "Ctrl" && st_style.ctrl_latched.get())
                    || (key == "Alt" && st_style.alt_latched.get());
                let bg = if active {
                    with_alpha(p.primary, 0.28)
                } else if p.dark {
                    rgba_u8(255, 255, 255, 0.08)
                } else {
                    rgba_u8(255, 255, 255, 0.78)
                };
                let border = if active {
                    with_alpha(p.primary, 0.55)
                } else {
                    p.glass_border
                };
                let _ = &st_motion;
                s.bg(bg).border_color(border)
            })
            .transition()
            .duration(move || scaled_ms(st_text_style.motion_mode.get(), HOVER_MS))
            .ease_bezier(0.22, 1.0, 0.36, 1.0)
            .active(|s| s.scale(0.92))
            .child(
                text(key)
                    .font_family(FONT_MONO)
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(12.0))
                    .text_color(move || {
                        let p = st_text.palette.get();
                        let active = (key == "Ctrl" && st_text.ctrl_latched.get())
                            || (key == "Alt" && st_text.alt_latched.get());
                        if active { p.primary } else { p.foreground }
                    }),
            );
        keys.push(keycap);
    }

    let st_key_frost = state.clone();
    glass_surface(
        state,
        GlassOpts::new(radius::FULL)
            .strong()
            .tint(GlassTint::Wash)
            .frosted(move || {
                // Only run the GPU glass shader while Terminal mode is visible;
                // keeping it active while hidden (`opacity = 0`) in Chat mode
                // adds a wasted AGSL pass on every keyboard frame.
                st_key_frost.panel_mode.get() == PanelMode::Terminal
                    && (st_key_frost.active_tab.get() == crate::models::MobileTab::Agent
                        || is_tablet())
                    && !overlay_open(&st_key_frost)
            }),
        scroll()
            .horizontal()
            .scrollbar(false)
            .keyboard_taps(KeyboardTaps::Handled)
            .child(view().flex_row().items_center().gap(px(6.0)).children(keys)),
    )
    .px(px(6.0))
    .py(px(4.0))
}
