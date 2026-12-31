//! Read-only paginated Hex and text-chunk viewer for binary files and oversized text/log files.
//! Uses `HostBackend::read_file_chunk` so local and remote SSH files behave identically.

use nsh_base::input;
use nsh_core::prelude::*;
use yard_backend::{HostBackend, LocalBackend, decode_base64_standard};

use crate::native::remote;
use crate::state::file_types::ChunkViewMode;
use crate::state::image::format_bytes;
use crate::state::store::AppState;
use crate::state::types::{AppearanceMode, TabItem};
use crate::ui::glass::{
    hover_surface_bg, selected_pill_bg, selected_pill_shadow, shadow_overlay,
};
use crate::ui::icons::{IconName, icon};
use crate::ui::tokens::{HOVER_MS, black_a, color_alpha, scaled_ms, slate_a, tok, white_a};

const CHUNK_PAGE_BYTES: u64 = 4096;
const BYTES_PER_ROW: usize = 16;

fn format_hex_line(base_offset: u64, row: &[u8]) -> (String, String, String) {
    let off = format!("{base_offset:08X}");
    let mut hex = String::with_capacity(BYTES_PER_ROW * 3 + 1);
    let mut ascii = String::with_capacity(BYTES_PER_ROW);
    for idx in 0..BYTES_PER_ROW {
        if idx == 8 {
            hex.push(' ');
        }
        if let Some(&b) = row.get(idx) {
            hex.push_str(&format!("{b:02X} "));
            if (0x20..=0x7E).contains(&b) {
                ascii.push(b as char);
            } else {
                ascii.push('.');
            }
        } else {
            hex.push_str("   ");
            ascii.push(' ');
        }
    }
    (off, hex, ascii)
}

fn parse_offset_input(raw: &str, max_size: u64) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let val = if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(h.trim(), 16).ok()?
    } else if s.chars().any(|c| matches!(c, 'a'..='f' | 'A'..='F')) {
        u64::from_str_radix(s, 16).ok()?
    } else {
        s.parse::<u64>().ok()?
    };
    Some(val.min(max_size.saturating_sub(1)))
}

fn mode_btn(
    state: AppState,
    label_key: &'static str,
    active: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let f = std::rc::Rc::new(active);
    let f_bg = f.clone();
    let f_sh = f.clone();
    let f_fg = f;
    view()
        .role(AccessibilityRole::Button)
        .h(px(20.0))
        .px(px(8.0))
        .rounded_full()
        .items_center()
        .justify_center()
        .bg(move || {
            if f_bg() {
                selected_pill_bg(state.appearance.get(), state.glass_on.get())
            } else {
                black_a(0.0)
            }
        })
        .child(shadow_overlay(999.0, move || {
            if f_sh() {
                selected_pill_shadow(state.appearance.get(), state.glass_on.get())
            } else {
                Vec::new()
            }
        }))
        .transition_colors()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .active(|s| s.scale(0.95))
        .on_press(on_press)
        .child(
            text(move || state.t(label_key))
                .text_size(move || px(state.ui_caption_px()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if f_fg() {
                        tok(state.appearance.get(), "foreground")
                    } else {
                        tok(state.appearance.get(), "fg-muted")
                    }
                }),
        )
}

fn nav_btn(state: AppState, label_key: &'static str, on_press: impl Fn() + 'static) -> impl IntoElement {
    view()
        .role(AccessibilityRole::Button)
        .h(px(20.0))
        .px(px(8.0))
        .rounded_full()
        .items_center()
        .justify_center()
        .transition_colors()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .hover(move |s| {
            s.bg(hover_surface_bg(
                state.appearance.get_untracked(),
                state.glass_on.get_untracked(),
            ))
        })
        .active(|s| s.scale(0.95))
        .on_press(on_press)
        .child(
            text(move || state.t(label_key))
                .text_size(move || px(state.ui_caption_px()))
                .text_color(move || tok(state.appearance.get(), "fg-secondary")),
        )
}

/// Paginated Hex / raw-text viewer backed by `read_file_chunk` (works identically on local & SSH).
pub fn hex_chunk_pane(state: AppState, tab: TabItem) -> impl IntoElement {
    let tab_id = tab.id.clone();
    let tab_id_close = tab.id.clone();
    let tab_id_reopen = tab.id.clone();
    let tab_id_ext = tab.id.clone();
    let path = tab.path.clone().unwrap_or_default();
    let host_id = state
        .project_by_id(&tab.project_id)
        .map(|p| p.host_id)
        .unwrap_or_else(|| "local".to_owned());
    let ssh_target = state.ssh_target_for_host(&host_id);

    let mode_sig = signal(tab.chunk_mode);
    let offset_sig = signal(0_u64);
    let size_sig = signal(tab.image_size);
    let bytes_sig = signal::<Vec<u8>>(Vec::new());
    let loading_sig = signal(false);
    let error_sig = signal::<Option<String>>(None);
    let jump_input = signal(String::new());
    let is_large_text = tab.chunk_mode == ChunkViewMode::Text;

    let load_page = {
        let path = path.clone();
        let host_id = host_id.clone();
        let ssh_target = ssh_target.clone();
        move |req_offset: u64| {
            let aligned = (req_offset / BYTES_PER_ROW as u64) * BYTES_PER_ROW as u64;
            let p = path.clone();
            let hid = host_id.clone();
            let ssh = ssh_target.clone();
            loading_sig.set(true);
            error_sig.set(None);
            spawn(async move {
                let res = blocking(move || -> Result<(u64, u64, Vec<u8>), String> {
                    let meta = if hid == "local" {
                        LocalBackend::new().read_file_chunk(&p, aligned, CHUNK_PAGE_BYTES)?
                    } else {
                        remote::call_remote(&ssh, |b| {
                            b.read_file_chunk(&p, aligned, CHUNK_PAGE_BYTES)
                        })?
                    };
                    let raw = decode_base64_standard(&meta.content_base64)?;
                    Ok((meta.offset, meta.size, raw))
                })
                .await;
                loading_sig.set(false);
                match res {
                    Ok(Ok((off, sz, raw))) => {
                        offset_sig.set(off);
                        size_sig.set(sz);
                        bytes_sig.set(raw);
                    }
                    Ok(Err(e)) => error_sig.set(Some(e)),
                    Err(e) => error_sig.set(Some(e.to_string())),
                }
            });
        }
    };

    // Initial page load (run once outside synchronous effect writes).
    let lp_init = load_page.clone();
    spawn(async move {
        lp_init(0);
    });

    let lp_start = load_page.clone();
    let lp_prev = load_page.clone();
    let lp_next = load_page.clone();
    let lp_end = load_page.clone();
    let lp_jump = load_page.clone();
    let lp_jump_sub = load_page;

    let _ = tab_id;

    view()
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .flex_col()
        .on_key_down(move |e: &KeyEvent| {
            let cmd = if cfg!(target_os = "macos") {
                e.modifiers.cmd
            } else {
                e.modifiers.ctrl
            };
            if cmd && !e.modifiers.shift && !e.modifiers.alt && e.key.eq_ignore_ascii_case("w") {
                let groups = state.groups.get_untracked();
                if let Some(g) = groups
                    .iter()
                    .find(|g| g.tab_ids.iter().any(|id| id == &tab_id_close))
                    && !state.tab_by_id(&tab_id_close).is_some_and(|t| t.pinned)
                {
                    state.close_tab_guarded(&g.id, &tab_id_close, true);
                }
            }
        })
        // Header toolbar (32px)
        .child(
            view()
                .h(px(32.0))
                .px(px(12.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .flex_shrink_0()
                .border_b_1()
                .border_color(move || {
                    if state.appearance.get() == AppearanceMode::Dark {
                        white_a(0.06)
                    } else {
                        slate_a(0.07)
                    }
                })
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .child(icon(IconName::Hex, 12.0, state.appearance, "fg-muted"))
                        .child(
                            text(move || {
                                let off = offset_sig.get();
                                let sz = size_sig.get();
                                let len = bytes_sig.get().len() as u64;
                                let end = off + len;
                                format!(
                                    "0x{off:X}–0x{end:X} / {} ({})",
                                    format_bytes(sz),
                                    if sz == 0 {
                                        0
                                    } else {
                                        ((end * 100) / sz).min(100)
                                    }
                                    .to_string()
                                        + "%"
                                )
                            })
                            .text_size(move || px(state.ui_small_px()))
                            .text_color(move || tok(state.appearance.get(), "fg-secondary"))
                            .number_of_lines(1),
                        )
                        .when(is_large_text, |v| {
                            v.child(
                                view()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded_full()
                                    .bg(move || color_alpha(tok(state.appearance.get(), "status-blocked"), 0.14))
                                    .child(
                                        text(move || state.t("hex.largeFileHint"))
                                            .text_size(move || px(state.ui_caption_px()))
                                            .text_color(move || tok(state.appearance.get(), "status-blocked")),
                                    ),
                            )
                        }),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .child(
                            view()
                                .flex_row()
                                .rounded_full()
                                .p(px(1.0))
                                .bg(move || {
                                    if state.appearance.get() == AppearanceMode::Dark {
                                        white_a(0.06)
                                    } else {
                                        slate_a(0.06)
                                    }
                                })
                                .child(mode_btn(
                                    state,
                                    "hex.mode.hex",
                                    move || mode_sig.get() == ChunkViewMode::Hex,
                                    move || mode_sig.set(ChunkViewMode::Hex),
                                ))
                                .child(mode_btn(
                                    state,
                                    "hex.mode.text",
                                    move || mode_sig.get() == ChunkViewMode::Text,
                                    move || mode_sig.set(ChunkViewMode::Text),
                                )),
                        )
                        .child(nav_btn(state, "hex.start", move || lp_start(0)))
                        .child(nav_btn(state, "hex.prev", move || {
                            lp_prev(offset_sig.get_untracked().saturating_sub(CHUNK_PAGE_BYTES));
                        }))
                        .child(nav_btn(state, "hex.next", move || {
                            let sz = size_sig.get_untracked();
                            let next = (offset_sig.get_untracked() + CHUNK_PAGE_BYTES)
                                .min(sz.saturating_sub(CHUNK_PAGE_BYTES));
                            lp_next(next);
                        }))
                        .child(nav_btn(state, "hex.end", move || {
                            let sz = size_sig.get_untracked();
                            lp_end(sz.saturating_sub(CHUNK_PAGE_BYTES));
                        }))
                        .child(
                            input()
                                .w(px(96.0))
                                .h(px(20.0))
                                .px(px(7.0))
                                .rounded_full()
                                .font_family(move || SharedString::from(state.editor_font_stack()))
                                .text_size(move || px(state.ui_caption_px()))
                                .text_color(move || tok(state.appearance.get(), "foreground"))
                                .bg(move || {
                                    if state.appearance.get() == AppearanceMode::Dark {
                                        white_a(0.06)
                                    } else {
                                        slate_a(0.06)
                                    }
                                })
                                .placeholder(move || state.t("hex.jumpPlaceholder").to_owned())
                                .value(move || jump_input.get())
                                .on_change(move |v: &str| jump_input.set(v.to_owned()))
                                .on_submit(move |_: &str| {
                                    if let Some(off) = parse_offset_input(
                                        &jump_input.get_untracked(),
                                        size_sig.get_untracked(),
                                    ) {
                                        lp_jump_sub(off);
                                    }
                                }),
                        )
                        .child(nav_btn(state, "hex.jump", move || {
                            if let Some(off) = parse_offset_input(
                                &jump_input.get_untracked(),
                                size_sig.get_untracked(),
                            ) {
                                lp_jump(off);
                            }
                        }))
                        .child(nav_btn(state, "hex.openAsText", move || {
                            state.reopen_tab_with_encoding(&tab_id_reopen, "UTF-8");
                        }))
                        .child(nav_btn(state, "image.openExternal", move || {
                            state.open_tab_externally(&tab_id_ext);
                        })),
                ),
        )
        // Body viewport
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .child(dynamic(move || {
                    if let Some(err) = error_sig.get() {
                        return view()
                            .p(px(24.0))
                            .items_center()
                            .justify_center()
                            .child(
                                text(err)
                                    .text_size(move || px(state.ui_text_px()))
                                    .text_color(move || tok(state.appearance.get(), "git-del")),
                            )
                            .into_element();
                    }
                    if loading_sig.get() && bytes_sig.get().is_empty() {
                        return view()
                            .p(px(24.0))
                            .items_center()
                            .justify_center()
                            .child(
                                text("…")
                                    .text_size(move || px(state.ui_text_px()))
                                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
                            )
                            .into_element();
                    }
                    let raw = bytes_sig.get();
                    let base = offset_sig.get();
                    if mode_sig.get() == ChunkViewMode::Text {
                        let txt = String::from_utf8_lossy(&raw).into_owned();
                        return view()
                            .p(px(12.0))
                            .child(
                                text(txt)
                                    .font_family(move || {
                                        SharedString::from(state.editor_font_stack())
                                    })
                                    .text_size(move || px(state.editor_font_size.get()))
                                    .line_height(move || px(state.editor_line_height_px()))
                                    .text_color(move || tok(state.appearance.get(), "foreground")),
                            )
                            .into_element();
                    }
                    let mut col = view().p(px(12.0)).flex_col().gap(px(2.0));
                    // Column header
                    col = col.child(
                        view()
                            .flex_row()
                            .gap(px(14.0))
                            .pb(px(4.0))
                            .mb(px(4.0))
                            .border_b_1()
                            .border_color(move || {
                                if state.appearance.get() == AppearanceMode::Dark {
                                    white_a(0.08)
                                } else {
                                    slate_a(0.09)
                                }
                            })
                            .child(
                                text("OFFSET  ")
                                    .font_family(move || SharedString::from(state.editor_font_stack()))
                                    .text_size(move || px(state.editor_font_size.get() - 1.0))
                                    .text_color(move || tok(state.appearance.get(), "fg-dim")),
                            )
                            .child(
                                text("00 01 02 03 04 05 06 07  08 09 0A 0B 0C 0D 0E 0F")
                                    .font_family(move || SharedString::from(state.editor_font_stack()))
                                    .text_size(move || px(state.editor_font_size.get() - 1.0))
                                    .text_color(move || tok(state.appearance.get(), "fg-dim")),
                            )
                            .child(
                                text("ASCII")
                                    .font_family(move || SharedString::from(state.editor_font_stack()))
                                    .text_size(move || px(state.editor_font_size.get() - 1.0))
                                    .text_color(move || tok(state.appearance.get(), "fg-dim")),
                            ),
                    );
                    for (idx, chunk) in raw.chunks(BYTES_PER_ROW).enumerate() {
                        let (off_s, hex_s, asc_s) =
                            format_hex_line(base + (idx * BYTES_PER_ROW) as u64, chunk);
                        col = col.child(
                            view()
                                .flex_row()
                                .gap(px(14.0))
                                .child(
                                    text(off_s)
                                        .font_family(move || {
                                            SharedString::from(state.editor_font_stack())
                                        })
                                        .text_size(move || px(state.editor_font_size.get() - 1.0))
                                        .text_color(move || tok(state.appearance.get(), "primary")),
                                )
                                .child(
                                    text(hex_s)
                                        .font_family(move || {
                                            SharedString::from(state.editor_font_stack())
                                        })
                                        .text_size(move || px(state.editor_font_size.get() - 1.0))
                                        .text_color(move || tok(state.appearance.get(), "foreground")),
                                )
                                .child(
                                    text(asc_s)
                                        .font_family(move || {
                                            SharedString::from(state.editor_font_stack())
                                        })
                                        .text_size(move || px(state.editor_font_size.get() - 1.0))
                                        .text_color(move || tok(state.appearance.get(), "fg-muted")),
                                ),
                        );
                    }
                    col.into_element()
                })),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_hex_lines_and_parses_offsets() {
        let (off, hex, asc) = format_hex_line(0x10, b"Hello\x00World!");
        assert_eq!(off, "00000010");
        assert!(hex.starts_with("48 65 6C 6C 6F 00 57 6F  72 6C 64 21"));
        assert_eq!(asc.trim_end(), "Hello.World!");
        assert_eq!(parse_offset_input("0x100", 1024), Some(256));
        assert_eq!(parse_offset_input("256", 1024), Some(256));
        assert_eq!(parse_offset_input("99999", 1024), Some(1023));
        assert_eq!(parse_offset_input("", 1024), None);
    }
}
