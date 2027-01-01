//! Lightweight HTML external-open pill and PDF metadata card (zero WebView dependency).
//! Keeps local and SSH remote workflows identical: remote files are cached into `%TEMP%`
//! on demand when opened in the OS browser / PDF reader.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

use nsh_core::prelude::*;

use crate::state::image::format_bytes;
use crate::state::store::AppState;
use crate::state::types::{AppearanceMode, TabItem};
use crate::ui::glass::{card_surface_layer, hover_surface_bg, overlay_bg, overlay_shadow};
use crate::ui::icons::{IconName, icon};
use crate::ui::tokens::{HOVER_MS, color_alpha, scaled_ms, slate_a, tok, white_a};

/// Write a temporary preview copy (used when opening remote SSH files in external OS apps).
pub fn write_preview_cache_file(
    cache_key: &str,
    file_name: &str,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    let mut hasher = DefaultHasher::new();
    cache_key.hash(&mut hasher);
    let hash = hasher.finish();
    let safe_name: String = file_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let dir = std::env::temp_dir().join("neo-yard-preview");
    std::fs::create_dir_all(&dir).map_err(|e| format!("create preview cache dir failed: {e}"))?;
    let target = dir.join(format!("{hash:016x}_{safe_name}"));
    std::fs::write(&target, bytes).map_err(|e| format!("write preview cache failed: {e}"))?;
    Ok(target)
}

/// Floating "Open External" pill for HTML files (keeps source editing lightweight with zero WebView).
pub fn html_open_pill(state: AppState, tab: &TabItem) -> impl IntoElement {
    let tid_ext = tab.id.clone();
    let right_offset = move || {
        let base = if state.editor_minimap.get() {
            crate::views::minimap::MINIMAP_W + 10.0
        } else {
            12.0
        };
        let shift = if state.find_open.get() { 340.0 } else { 0.0 };
        px(base + shift)
    };
    let hovered = signal(false);
    view()
        .absolute()
        .top(px(8.0))
        .right(right_offset)
        .z_index(18)
        .role(AccessibilityRole::Button)
        .h(px(24.0))
        .px(px(10.0))
        .rounded_full()
        .relative()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(card_surface_layer(
            999.0,
            move || overlay_bg(state.appearance.get(), state.glass_on.get(), false),
            move || overlay_shadow(state.appearance.get(), state.glass_on.get(), false),
        ))
        .child(
            view()
                .absolute()
                .inset_0()
                .rounded_full()
                .pointer_events(PointerEvents::None)
                .bg(move || {
                    if hovered.get() {
                        hover_surface_bg(state.appearance.get(), state.glass_on.get())
                    } else {
                        nsh_core::prelude::Hsla::transparent_black()
                    }
                })
                .transition()
                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS)),
        )
        .active(|s| s.scale(0.95))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .on_press(move || state.open_tab_externally(&tid_ext))
        .child(icon(IconName::ExternalLink, 11.0, state.appearance, "primary"))
        .child(
            text(move || state.t("html.openBrowser"))
                .text_size(move || px(state.ui_caption_px()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || tok(state.appearance.get(), "foreground")),
        )
}

/// Lightweight PDF card (metadata + Open External + Inspect as Hex), unified for local and SSH.
pub fn pdf_preview_pane(state: AppState, tab: TabItem) -> impl IntoElement {
    let tab_id_close = tab.id.clone();
    let tab_id_ext = tab.id.clone();
    let tab_id_hex = tab.id.clone();
    let title = tab.title.clone();
    let path_label = tab.path.clone().unwrap_or_else(|| tab.title.clone());
    let size_bytes = tab.image_size;
    let is_remote = state
        .project_by_id(&tab.project_id)
        .is_some_and(|p| p.host_id != "local");

    view()
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .items_center()
        .justify_center()
        .p(px(24.0))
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
        .child(
            view()
                .w(px(360.0))
                .p(px(22.0))
                .rounded(px(14.0))
                .flex_col()
                .items_center()
                .gap(px(12.0))
                .border_1()
                .border_color(move || {
                    if state.appearance.get() == AppearanceMode::Dark {
                        white_a(0.08)
                    } else {
                        slate_a(0.10)
                    }
                })
                .bg(move || {
                    if state.appearance.get() == AppearanceMode::Dark {
                        white_a(0.03)
                    } else {
                        slate_a(0.03)
                    }
                })
                .child(
                    view()
                        .w(px(44.0))
                        .h(px(44.0))
                        .rounded(px(12.0))
                        .items_center()
                        .justify_center()
                        .bg(move || color_alpha(tok(state.appearance.get(), "git-del"), 0.14))
                        .child(icon(IconName::FilePdf, 22.0, state.appearance, "git-del")),
                )
                .child(
                    text(title)
                        .text_size(move || px(state.ui_title_px()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || tok(state.appearance.get(), "foreground"))
                        .number_of_lines(1),
                )
                .child(
                    text(format!(
                        "PDF · {} · {}",
                        format_bytes(size_bytes),
                        if is_remote { "SSH" } else { "Local" }
                    ))
                    .text_size(move || px(state.ui_small_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
                )
                .child(
                    text(path_label)
                        .text_size(move || px(state.ui_caption_px()))
                        .text_color(move || tok(state.appearance.get(), "fg-dim"))
                        .number_of_lines(2),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .mt(px(4.0))
                        .child(
                            view()
                                .role(AccessibilityRole::Button)
                                .h(px(28.0))
                                .px(px(14.0))
                                .rounded_full()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .bg(move || tok(state.appearance.get(), "primary"))
                                .transition()
                                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                .active(|s| s.scale(0.95))
                                .on_press(move || state.open_tab_externally(&tab_id_ext))
                                .child(icon(
                                    IconName::ExternalLink,
                                    12.0,
                                    state.appearance,
                                    "primary-foreground",
                                ))
                                .child(
                                    text(move || state.t("pdf.openExternal"))
                                        .text_size(move || px(state.ui_small_px()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || {
                                            tok(state.appearance.get(), "primary-foreground")
                                        }),
                                ),
                        )
                        .child(
                            view()
                                .role(AccessibilityRole::Button)
                                .h(px(28.0))
                                .px(px(12.0))
                                .rounded_full()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .border_1()
                                .border_color(move || {
                                    if state.appearance.get() == AppearanceMode::Dark {
                                        white_a(0.12)
                                    } else {
                                        slate_a(0.12)
                                    }
                                })
                                .transition()
                                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                .hover(move |s| {
                                    s.bg(hover_surface_bg(
                                        state.appearance.get_untracked(),
                                        state.glass_on.get_untracked(),
                                    ))
                                })
                                .active(|s| s.scale(0.95))
                                .on_press(move || state.switch_tab_to_hex(&tab_id_hex))
                                .child(icon(IconName::Hex, 12.0, state.appearance, "fg-secondary"))
                                .child(
                                    text(move || state.t("pdf.viewHex"))
                                        .text_size(move || px(state.ui_small_px()))
                                        .text_color(move || {
                                            tok(state.appearance.get(), "fg-secondary")
                                        }),
                                ),
                        ),
                ),
        )
}
