//! Live interactive terminal (Terminal mode) and its secondary compose sheet.
//!
//! Terminal mode uses `nsh-base`'s real terminal component (VT emulator,
//! cursor, scrollback, selection, keyboard/IME) fed by a live
//! `terminal.attach` stream from `yard-mobile-core`. Terminal output text never
//! animates; only the cursor and panel transitions do.

use std::cell::Cell;
use std::rc::Rc;

use nsh_base::{
    Terminal, TerminalApi, TerminalCursor, TerminalEmulator, TerminalEmulatorEvent,
    TerminalEmulatorFactory, TerminalEvent, TerminalLine, TerminalModes, TerminalPalette,
    TerminalSize, VtEmulator, terminal,
};
use nsh_core::element::input;
use nsh_core::prelude::*;

use crate::models::{
    AgentSession, MobileTab, PanelMode, SessionDisplayState, TerminalStatus, TermTone,
    slash_command_fill_text,
};
use crate::state::{AppState, live_target};
use crate::theme::{FONT_MONO, motion_enabled, radius, with_alpha};
use crate::ui::compose::slash_suggestion_bar;
use crate::ui::status_indicator::display_indicator;
use crate::ui::{
    GlassOpts, PillTone, action_pill, bottom_sheet_sized, glass_surface, press_fx,
};

/// Wraps NSH's VT emulator so query replies (DA/DSR/color queries) are sent
/// as automatic input directly instead of surfacing through `TerminalEvent::Data`
/// where they would be indistinguishable from user typing (and would consume
/// Ctrl/Alt latches or be wrapped as legacy user input).
struct AutomaticInputEmulator {
    inner: VtEmulator,
    state: AppState,
}

impl TerminalEmulator for AutomaticInputEmulator {
    fn feed(&mut self, bytes: &[u8]) {
        self.inner.feed(bytes);
    }

    fn resize(&mut self, size: TerminalSize) {
        self.inner.resize(size);
    }

    fn line_count(&self) -> usize {
        self.inner.line_count()
    }

    fn line(&self, index: usize) -> TerminalLine {
        self.inner.line(index)
    }

    fn screen_size(&self) -> Option<TerminalSize> {
        self.inner.screen_size()
    }

    fn cursor(&self) -> Option<TerminalCursor> {
        self.inner.cursor()
    }

    fn cursor_position(&self) -> TerminalCursor {
        self.inner.cursor_position()
    }

    fn take_events(&mut self) -> Vec<TerminalEmulatorEvent> {
        let events = self.inner.take_events();
        let mut out = Vec::with_capacity(events.len());
        for event in events {
            match event {
                TerminalEmulatorEvent::Reply(bytes) => {
                    self.state.send_terminal_automatic_input(&bytes);
                }
                other => out.push(other),
            }
        }
        out
    }

    fn modes(&self) -> TerminalModes {
        self.inner.modes()
    }
}

/// Provide the automatic-input-aware emulator factory at the app root.
pub fn install_terminal_emulator(state: &AppState) {
    let st = state.clone();
    provide_context(TerminalEmulatorFactory::new(move |size, scrollback| {
        Box::new(AutomaticInputEmulator {
            inner: VtEmulator::new(size, scrollback),
            state: st.clone(),
        })
    }));
}

fn line_color(p: &crate::theme::Palette, tone: TermTone) -> Hsla {
    match tone {
        TermTone::Green => p.git_add,
        TermTone::Blue => p.primary,
        TermTone::Cyan => {
            if p.dark {
                crate::theme::rgb_a(0x54d0da, 1.0)
            } else {
                crate::theme::rgb_a(0x0b727a, 1.0)
            }
        }
        TermTone::Amber => p.blocked,
        TermTone::Red => p.error,
        TermTone::Muted => p.fg_muted,
        TermTone::Default => p.foreground,
    }
}

fn terminal_palette(palette: &crate::theme::Palette) -> TerminalPalette {
    let mut out = TerminalPalette::default();
    out.foreground = Some(palette.foreground);
    out.background = Some(palette.island);
    out
}

/// Non-live/demo sessions keep the old read-only transcript preview.
fn legacy_transcript(state: &AppState, agent: &AgentSession) -> View {
    let st_line = state.clone();
    let st_size = state.clone();
    let st_lh = state.clone();
    let st_dollar = state.clone();
    let st_cursor = state.clone();

    let mut lines: Vec<AnyElement> = Vec::with_capacity(agent.terminal.len() + 1);
    for line in &agent.terminal {
        let value = if line.text.is_empty() {
            " ".to_owned()
        } else {
            line.text.clone()
        };
        let tone = line.tone;
        lines.push(
            text(value)
                .font_family(FONT_MONO)
                .text_size(move || px(st_size.term_font_size.get()))
                .line_height(move || px((st_lh.term_font_size.get() * 1.55).round()))
                .text_color(move || line_color(&st_line.palette.get(), tone))
                .into_element(),
        );
    }
    let cursor = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .mt(px(4.0))
        .child(
            text("$")
                .font_family(FONT_MONO)
                .text_size(move || px(st_dollar.term_font_size.get()))
                .text_color(move || st_dollar.palette.get().git_add),
        )
        .child(
            view()
                .w(px(8.0))
                .rounded(px(2.0))
                .h(move || px((st_cursor.term_font_size.get() * 1.25).round()))
                .bg(move || st_cursor.palette.get().primary),
        );

    let st_bg = state.clone();
    view()
        .absolute()
        .inset_0()
        .gap(px(2.0))
        .px(px(0.0))
        .pt(px(46.0))
        .pb(px(4.0))
        .style_with(move |s| s.bg(st_bg.palette.get().island))
        .child(
            scroll()
                .flex_1()
                .scrollbar(false)
                .child(
                    scroll()
                        .horizontal()
                        .scrollbar(false)
                        .child(view().gap(px(2.0)).children(lines).child(cursor)),
                ),
        )
}

fn status_overlay(
    state: &AppState,
    message: &str,
    detail: Option<String>,
    allow_retry: bool,
) -> View {
    let st_bg = state.clone();
    let st_title = state.clone();
    let st_detail = state.clone();
    let st_icon = state.clone();
    let st_retry = state.clone();
    let mut card = view()
        .gap(px(8.0))
        .items_center()
        .justify_center()
        .px(px(18.0))
        .py(px(16.0))
        .max_w(px(320.0));
    card = card.child(
        crate::ui::icons::icon(crate::ui::icons::IconName::Terminal, 20.0, move || {
            st_icon.palette.get().fg_muted
        }),
    );
    card = card.child(
        text(message.to_owned())
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(13.5))
            .text_color(move || st_title.palette.get().foreground),
    );
    if let Some(detail) = detail {
        card = card.child(
            text(detail)
                .text_size(px(11.5))
                .line_height(px(16.0))
                .number_of_lines(4)
                .text_color(move || st_detail.palette.get().fg_muted),
        );
    }
    if allow_retry {
        card = card.child(
            view().mt(px(4.0)).child(action_pill(
                state,
                "重新连接",
                PillTone::Primary,
                false,
                true,
                move || st_retry.retry_terminal(),
            )),
        );
    }
    view()
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .bg(move || with_alpha(st_bg.palette.get().island, 0.94))
        .child(card)
}

/// Small non-blocking pill shown while a live terminal silently reconnects.
/// The last rendered screen stays visible underneath; tapping retries now.
fn reconnecting_pill(state: &AppState) -> View {
    let st_press = state.clone();
    let st_text = state.clone();
    let inner = view()
        .role(AccessibilityRole::Button)
        .label("正在重连，点击立即重试")
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(10.0))
        .h(px(28.0))
        .on_press(move || st_press.retry_terminal())
        .child(display_indicator(
            state,
            SessionDisplayState::Reconnecting {
                machine_id: String::new(),
                host: String::new(),
            },
            8.0,
            || true,
        ))
        .child(
            text("正在重连 · 点击重试")
                .text_size(px(11.5))
                .text_color(move || st_text.palette.get().fg_secondary),
        );
    press_fx(
        glass_surface(state, GlassOpts::new(radius::FULL).strong(), inner),
        state,
        0.96,
        0.9,
    )
}

/// Terminal mode: a real `nsh-base` terminal bound to the live attach stream,
/// with a read-only legacy transcript fallback for non-live sessions.
pub fn terminal_view(state: &AppState, embedded: bool) -> View {
    // Provide the automatic-input-aware emulator to terminals built here.
    install_terminal_emulator(state);
    let st_fs = state.clone();
    let st_lh = state.clone();
    let st_pal = state.clone();
    let st_ro = state.clone();
    let st_blink = state.clone();
    let st_data = state.clone();
    let st_resize = state.clone();
    let st_composing = state.clone();

    let term_ref = component_ref::<Terminal>();
    let term_el = terminal()
        .component_ref(&term_ref)
        .accessibility_label("终端")
        .scrollback(2000)
        .font_family(FONT_MONO)
        .font_size(move || Points(st_fs.term_font_size.get().max(8.0)))
        .line_height(move || {
            Points((st_lh.term_font_size.get().max(8.0) * 1.55).round())
        })
        .cursor_blink(move || motion_enabled(st_blink.motion_mode.get()))
        // Slash-command prefix only: let an IME's composing letters reach the
        // terminal live so `/com` suggestions filter and clear cleanly. Once
        // whitespace is typed, switch back to commit-only composition so
        // Chinese pinyin input is not sent as raw letters.
        .send_composing(move || {
            let draft = st_composing.terminal_line_draft.get();
            let trimmed = draft.trim_start();
            trimmed.starts_with('/') && !trimmed.chars().any(char::is_whitespace)
        })
        .palette(move || Some(terminal_palette(&st_pal.palette.get())))
        .read_only(move || {
            !matches!(st_ro.terminal_status.get(), TerminalStatus::Attached)
        })
        .on_data(move |data: &SharedString| {
            st_data.send_terminal_input(data.as_bytes());
        })
        .on_resize(move |event: &TerminalEvent| {
            if let TerminalEvent::Resize(cols, rows) = event {
                st_resize.on_terminal_resized(*cols, *rows);
            }
        })
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0));

    // Sync edges: entering Terminal mode, switching session, resuming the
    // panel or changing layout conditions schedules a coalesced attach/detach
    // check. `ensure_terminal_attached` deduplicates an already-open target.
    {
        let st_sync = state.clone();
        effect(move || {
            let _ = st_sync.active_tab.get();
            let mode = st_sync.panel_mode.get();
            let want = if st_sync.terminal_surface_active() && mode == PanelMode::Terminal {
                st_sync
                    .active_agent
                    .get()
                    .filter(|agent| agent.is_live)
                    .and_then(|agent| live_target(&agent))
            } else {
                None
            };
            if want.is_some() {
                st_sync.request_terminal_sync();
            }
        });
    }

    // Theme / font changes alter cell size and palette facts queried by TUI
    // programs (CSI 14t, OSC color queries); push them to the core.
    {
        let st_facts = state.clone();
        effect(move || {
            let _ = st_facts.palette.get();
            let _ = st_facts.term_font_size.get();
            st_facts.sync_terminal_facts();
        });
    }

    // Output pump: the async feed loop bumps `terminal_feed_seq` when unread
    // bytes arrive; this effect runs on the engine thread and writes them into
    // the terminal emulator synchronously (the natural place for UI text).
    {
        let st_feed = state.clone();
        let reset_seen = Rc::new(Cell::new(0u64));
        let focus_seen = Rc::new(Cell::new(0u64));
        let clear_input_seen = Rc::new(Cell::new(0u64));
        effect(move || {
            let _feed = st_feed.terminal_feed_seq.get();
            let reset = st_feed.terminal_reset_seq.get();
            let focus = st_feed.terminal_focus_seq.get();
            let clear_input = st_feed.terminal_clear_input_seq.get();
            let Some(api) = term_ref.api::<TerminalApi>() else {
                return;
            };
            if reset != reset_seen.get() {
                reset_seen.set(reset);
                api.reset();
                api.clear_input();
                st_feed.terminal_clear_pending.set(false);
                st_feed.terminal_paste_mode.borrow_mut().reset();
            }
            if let Some(session) = st_feed.terminal_session.borrow().clone() {
                // Feed in bounded chunks and return credit only after the
                // emulator consumed them; the feed loop schedules the next
                // chunk when more bytes remain pending.
                let bytes = session.take_pending(64 * 1024);
                if !bytes.is_empty() {
                    if st_feed.terminal_clear_pending.replace(false) {
                        // Silent reattach: keep the old screen during the
                        // disconnect, then replace it in the same frame as the
                        // first replayed snapshot bytes.
                        api.reset();
                        st_feed.terminal_paste_mode.borrow_mut().reset();
                    }
                    st_feed.observe_terminal_output(&bytes);
                    api.write_bytes(&bytes);
                    session.credit(bytes.len());
                }
            }
            if clear_input != clear_input_seen.get() {
                clear_input_seen.set(clear_input);
                api.clear_input();
            }
            if focus != focus_seen.get() {
                focus_seen.set(focus);
                if st_feed.panel_mode.get_untracked() == PanelMode::Terminal
                    && st_feed.terminal_session.borrow().is_some()
                {
                    api.focus();
                }
            }
        });
    }

    let st_overlay = state.clone();
    let overlay = dynamic(move || -> Option<View> {
        let agent = st_overlay.active_agent.get()?;
        if !agent.is_live {
            return Some(legacy_transcript(&st_overlay, &agent));
        }
        match st_overlay.terminal_status.get() {
            TerminalStatus::Attached => None,
            TerminalStatus::Reconnecting => Some(
                view()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(52.0))
                    .items_center()
                    .pointer_events(PointerEvents::BoxNone)
                    .child(reconnecting_pill(&st_overlay)),
            ),
            TerminalStatus::Idle | TerminalStatus::Connecting => Some(status_overlay(
                &st_overlay,
                "正在连接终端…",
                None,
                false,
            )),
            TerminalStatus::Ended(reason) => Some(status_overlay(
                &st_overlay,
                "终端进程已结束",
                (!reason.is_empty() && reason != "ended").then_some(reason),
                false,
            )),
            TerminalStatus::Lost => Some(status_overlay(
                &st_overlay,
                "终端连接已断开",
                Some("点击重新连接会从当前页面重连主机并恢复终端。".to_owned()),
                true,
            )),
            TerminalStatus::Error(err) => Some(status_overlay(
                &st_overlay,
                "无法打开终端",
                Some(err),
                true,
            )),
        }
    });

    // Inline slash-command suggestions overlay above the key strip; the
    // terminal grid stays full-height (top bar floats over the island bg).
    let st_sugg_draft = state.clone();
    let st_sugg_pick = state.clone();
    let suggestions = view()
        .absolute()
        .left_0()
        .right_0()
        .bottom(px(8.0))
        .px(px(10.0))
        .z_index(5)
        .pointer_events(PointerEvents::BoxNone)
        .child(slash_suggestion_bar(
            state,
            move || {
                let visible = st_sugg_draft.panel_mode.get() == PanelMode::Terminal
                    && (st_sugg_draft.active_tab.get() == MobileTab::Agent
                        || window().width.0 >= 700.0);
                if !visible {
                    return String::new();
                }
                let draft = st_sugg_draft.terminal_line_draft.get();
                let trimmed = draft.trim_start();
                if trimmed.starts_with('/') {
                    draft
                } else if trimmed.is_empty() && keyboard_height().0 > 0.0 {
                    // While an IME is still composing `/com`, the terminal has
                    // not received the text yet: show all CLI commands so
                    // `/compact` is still one tap away.
                    "/".to_owned()
                } else {
                    String::new()
                }
            },
            move |spec| {
                st_sugg_pick.apply_terminal_suggestion(spec.command, spec.accepts_arg)
            },
        ));

    let st_bg = state.clone();
    let top_inset = if embedded { 48.0 } else { 46.0 };
    let container = view()
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .relative()
        .overflow_hidden()
        .flex_col()
        .style_with(move |s| {
            let p = st_bg.palette.get();
            s.bg(p.island)
        })
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .flex_col()
                .pt(px(top_inset))
                .child(term_el),
        )
        .child(suggestions)
        .child(overlay);

    container
}

/// Secondary compose sheet for Terminal mode: long replies are sent as one
/// paste + Enter via `hc terminal.send`. Chat mode keeps its own ComposeBar.
pub fn terminal_compose_sheet(state: &AppState, progress: AnimatedValue) -> View {
    let st_input = state.clone();
    let st_input_value = state.clone();
    let st_ph = state.clone();
    let st_caret = state.clone();
    let st_fg = state.clone();
    let st_field = state.clone();
    let st_send = state.clone();
    let st_close = state.clone();
    let st_hint = state.clone();
    let st_sugg = state.clone();
    let st_sugg_pick = state.clone();
    let input_ref = element_ref();

    let input_el = input()
        .multiline(true)
        .element_ref(&input_ref)
        .value(move || st_input_value.active_terminal_compose_draft())
        .placeholder("输入要发送到当前终端的内容…")
        .placeholder_color(move || st_ph.palette.get().fg_dim)
        .caret_color(move || st_caret.palette.get().primary)
        .selection_color(move || st_caret.palette.get().primary)
        .submit_behavior(SubmitBehavior::Newline)
        .max_h(px(180.0))
        .min_h(px(96.0))
        .text_size(px(14.0))
        .line_height(px(20.0))
        .text_color(move || st_fg.palette.get().foreground)
        .bg(transparent_black())
        .p(px(0.0))
        .on_change(move |value: &str| {
            st_input.set_active_terminal_compose_draft(value);
        });

    let field = view()
        .w(relative(1.0))
        .min_h(px(110.0))
        .p(px(12.0))
        .rounded(px(radius::FIELD))
        .border_1()
        .style_with(move |s| {
            let p = st_field.palette.get();
            s.bg(p.field_bg).border_color(p.glass_border)
        })
        .child(input_el);

    let suggestion_row = slash_suggestion_bar(
        state,
        move || st_sugg.active_terminal_compose_draft(),
        move |spec| {
            st_sugg_pick.set_active_terminal_compose_draft(&slash_command_fill_text(&spec));
            input_ref.focus();
        },
    );

    let hint = text("整段文字会作为一次粘贴，再按 Enter 送入终端；不会写入 Chat 记录。")
        .text_size(px(11.5))
        .line_height(px(16.0))
        .text_color(move || st_hint.palette.get().fg_muted);

    let actions = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(view().flex_1().child(action_pill(
            state,
            "取消",
            PillTone::Neutral,
            false,
            false,
            move || st_close.close_terminal_compose(),
        )))
        .child(view().flex_1().child(action_pill(
            state,
            "发送到终端",
            PillTone::Primary,
            false,
            true,
            move || {
                let draft = st_send.active_terminal_compose_draft_now();
                st_send.send_terminal_compose(&draft);
            },
        )));

    bottom_sheet_sized(
        state,
        state.terminal_compose_open,
        progress,
        "输入到终端",
        0.52,
        view()
            .gap(px(12.0))
            .child(suggestion_row)
            .child(field)
            .child(hint)
            .child(actions),
    )
}
