//! RFC 4180 CSV/TSV table preview with sorting, filtering, pagination, and Table/Source toggle.

use std::cmp::Ordering;
use std::sync::Arc;

use nsh_base::input;
use nsh_core::prelude::*;

use crate::state::file_types::{FileViewMode, is_tsv_path};
use crate::state::store::AppState;
use crate::state::types::{AppearanceMode, TabItem};
use crate::ui::glass::{
    card_surface_layer, hover_surface_bg, overlay_bg, overlay_shadow, selected_pill_bg,
    selected_pill_shadow, shadow_overlay,
};
use crate::ui::icons::{IconName, icon};
use crate::ui::sliding_pill::SlidingPillTrack;
use crate::ui::tokens::{HOVER_MS, black_a, scaled_ms, slate_a, tok, white_a};

const ROWS_PER_PAGE: usize = 200;

#[derive(Debug, Clone)]
pub struct ParsedTable {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub delimiter: char,
}

fn detect_delimiter(content: &str, force_tsv: bool) -> char {
    if force_tsv {
        return '\t';
    }
    let first_line = content.lines().next().unwrap_or("");
    let commas = first_line.matches(',').count();
    let tabs = first_line.matches('\t').count();
    let semis = first_line.matches(';').count();
    if tabs > commas && tabs >= semis {
        '\t'
    } else if semis > commas && semis > tabs {
        ';'
    } else {
        ','
    }
}

/// Pure-Rust RFC 4180 CSV/TSV parser handling quoted fields, escaped quotes (`""`), and CRLF.
pub fn parse_delimited(content: &str, force_tsv: bool) -> ParsedTable {
    let delimiter = detect_delimiter(content, force_tsv);
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = content.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        match ch {
            '"' if field.is_empty() => in_quotes = true,
            c if c == delimiter => {
                row.push(std::mem::take(&mut field));
            }
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut field));
                if !(row.len() == 1 && row[0].is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            '\n' => {
                row.push(std::mem::take(&mut field));
                if !(row.len() == 1 && row[0].is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            _ => field.push(ch),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        if !(row.len() == 1 && row[0].is_empty()) {
            rows.push(row);
        }
    }

    if rows.is_empty() {
        return ParsedTable {
            headers: Vec::new(),
            rows: Vec::new(),
            delimiter,
        };
    }
    let headers = rows.remove(0);
    let col_count = headers
        .len()
        .max(rows.iter().map(|r| r.len()).max().unwrap_or(0));
    let mut norm_headers = headers;
    while norm_headers.len() < col_count {
        norm_headers.push(format!("Col {}", norm_headers.len() + 1));
    }
    ParsedTable {
        headers: norm_headers,
        rows,
        delimiter,
    }
}

fn cell_matches(cell: &str, needle_lower: &str) -> bool {
    if cell.is_ascii() && needle_lower.is_ascii() {
        let h = cell.as_bytes();
        let n = needle_lower.as_bytes();
        if n.is_empty() {
            return true;
        }
        if n.len() > h.len() {
            return false;
        }
        return h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    }
    cell.to_lowercase().contains(needle_lower)
}

fn cmp_cell(a: &str, b: &str) -> Ordering {
    match (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
        (Ok(na), Ok(nb)) => na.partial_cmp(&nb).unwrap_or(Ordering::Equal),
        _ => a.to_lowercase().cmp(&b.to_lowercase()),
    }
}

fn seg_btn(
    state: AppState,
    label_key: &'static str,
    active: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let f = std::rc::Rc::new(active);
    let fb = f.clone();
    let fs = f.clone();
    let ff = f;
    view()
        .role(AccessibilityRole::Button)
        .h(px(20.0))
        .px(px(9.0))
        .rounded_full()
        .items_center()
        .justify_center()
        .bg(move || {
            if fb() {
                selected_pill_bg(state.appearance.get(), state.glass_on.get())
            } else {
                black_a(0.0)
            }
        })
        .child(shadow_overlay(999.0, move || {
            if fs() {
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
                    if ff() {
                        tok(state.appearance.get(), "foreground")
                    } else {
                        tok(state.appearance.get(), "fg-muted")
                    }
                }),
        )
}

/// Floating Table/Source capsule shown when editing CSV/TSV in Source mode.
pub fn csv_mode_pill(state: AppState, tab: &TabItem) -> impl IntoElement {
    let t1 = tab.id.clone();
    let t2 = tab.id.clone();
    let tc1 = tab.id.clone();
    let tc2 = tab.id.clone();
    let tr = tab.id.clone();
    let right_offset = move || {
        let mode = state
            .tabs
            .get()
            .iter()
            .find(|t| t.id == tr)
            .map(|t| t.view_mode)
            .unwrap_or(FileViewMode::Source);
        let base = if mode == FileViewMode::Source && state.editor_minimap.get() {
            crate::views::minimap::MINIMAP_W + 10.0
        } else {
            12.0
        };
        let shift = if state.find_open.get() && mode == FileViewMode::Source {
            340.0
        } else {
            0.0
        };
        px(base + shift)
    };
    let track = SlidingPillTrack::new(state, 2.0);
    let tr_track = tc1.clone();
    track.bind_active(
        move || {
            let mode = state
                .tabs
                .get()
                .iter()
                .find(|t| t.id == tr_track)
                .map(|t| t.view_mode)
                .unwrap_or(FileViewMode::Source);
            Some(match mode {
                FileViewMode::Preview => "table".to_owned(),
                FileViewMode::Source => "source".to_owned(),
            })
        },
        || true,
    );
    let tbl_ref = track.register("table");
    let src_ref = track.register("source");
    view()
        .element_ref(track.container_ref())
        .absolute()
        .top(px(8.0))
        .right(right_offset)
        .z_index(18)
        .h(px(24.0))
        .p(px(2.0))
        .rounded_full()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .child(card_surface_layer(
            999.0,
            move || overlay_bg(state.appearance.get(), state.glass_on.get(), false),
            move || overlay_shadow(state.appearance.get(), state.glass_on.get(), false),
        ))
        .child(track.indicator())
        .child(
            view()
                .element_ref(&tbl_ref)
                .role(AccessibilityRole::Button)
                .h(px(20.0))
                .px(px(9.0))
                .rounded_full()
                .items_center()
                .justify_center()
                .transition_colors()
                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                .active(|s| s.scale(0.95))
                .on_press(move || state.set_file_view_mode(&t1, FileViewMode::Preview))
                .child(
                    text(move || state.t("csv.mode.table"))
                        .text_size(move || px(state.ui_caption_px()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            let active = state
                                .tabs
                                .get()
                                .iter()
                                .find(|t| t.id == tc1)
                                .is_some_and(|t| t.view_mode == FileViewMode::Preview);
                            tok(
                                state.appearance.get(),
                                if active { "foreground" } else { "fg-muted" },
                            )
                        })
                        .pointer_events(PointerEvents::None),
                ),
        )
        .child(
            view()
                .element_ref(&src_ref)
                .role(AccessibilityRole::Button)
                .h(px(20.0))
                .px(px(9.0))
                .rounded_full()
                .items_center()
                .justify_center()
                .transition_colors()
                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                .active(|s| s.scale(0.95))
                .on_press(move || state.set_file_view_mode(&t2, FileViewMode::Source))
                .child(
                    text(move || state.t("csv.mode.source"))
                        .text_size(move || px(state.ui_caption_px()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            let active = state
                                .tabs
                                .get()
                                .iter()
                                .find(|t| t.id == tc2)
                                .is_some_and(|t| t.view_mode == FileViewMode::Source);
                            tok(
                                state.appearance.get(),
                                if active { "foreground" } else { "fg-muted" },
                            )
                        })
                        .pointer_events(PointerEvents::None),
                ),
        )
}

/// Interactive sortable/filterable CSV/TSV table view.
pub fn csv_table_pane(state: AppState, tab: TabItem) -> impl IntoElement {
    let tab_id_close = tab.id.clone();
    let t_prev = tab.id.clone();
    let t_src = tab.id.clone();
    let tc1 = tab.id.clone();
    let tc2 = tab.id.clone();
    let path = tab.path.as_deref().unwrap_or(&tab.title);
    let content = state
        .tab_content(&tab.id)
        .or_else(|| tab.content.clone())
        .unwrap_or_default();
    let parsed = parse_delimited(&content, is_tsv_path(path));
    let total_cols = parsed.headers.len();
    let headers = parsed.headers;
    let all_rows = parsed.rows;
    let delim_badge = match parsed.delimiter {
        '\t' => "TSV",
        ';' => "CSV ;",
        _ => "CSV",
    };

    let filter_sig = signal(String::new());
    let sort_sig = signal::<Option<(usize, bool)>>(None);
    let page_sig = signal(0_usize);
    let col_width = 160.0_f32;
    let row_num_w = 52.0_f32;

    let headers_memo = headers.clone();
    let rows_arc: Arc<Vec<Vec<String>>> = Arc::new(all_rows);
    let rows_for_memo = Arc::clone(&rows_arc);
    let filtered_indices = computed(move || -> Arc<Vec<usize>> {
        let q = filter_sig.get().trim().to_lowercase();
        let mut idx: Vec<usize> = if q.is_empty() {
            (0..rows_for_memo.len()).collect()
        } else {
            rows_for_memo
                .iter()
                .enumerate()
                .filter(|(_, r)| r.iter().any(|c| cell_matches(c, &q)))
                .map(|(i, _)| i)
                .collect()
        };
        if let Some((col, asc)) = sort_sig.get() {
            idx.sort_by(|&ia, &ib| {
                let va = rows_for_memo[ia].get(col).map(String::as_str).unwrap_or("");
                let vb = rows_for_memo[ib].get(col).map(String::as_str).unwrap_or("");
                let ord = cmp_cell(va, vb);
                if asc { ord } else { ord.reverse() }
            });
        }
        Arc::new(idx)
    });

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
        // Top toolbar (32px)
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
                        .child(icon(IconName::Table, 12.0, state.appearance, "fg-muted"))
                        .child(
                            text(move || {
                                let r = filtered_indices.get().len().to_string();
                                let c = total_cols.to_string();
                                format!(
                                    "{delim_badge} · {}",
                                    state.tf("csv.stats", &[("rows", &r), ("cols", &c)])
                                )
                            })
                            .text_size(move || px(state.ui_small_px()))
                            .text_color(move || tok(state.appearance.get(), "fg-secondary")),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            input()
                                .w(px(180.0))
                                .h(px(22.0))
                                .px(px(9.0))
                                .rounded_full()
                                .text_size(move || px(state.ui_caption_px()))
                                .text_color(move || tok(state.appearance.get(), "foreground"))
                                .bg(move || {
                                    if state.appearance.get() == AppearanceMode::Dark {
                                        white_a(0.06)
                                    } else {
                                        slate_a(0.06)
                                    }
                                })
                                .placeholder(move || state.t("csv.filterPlaceholder").to_owned())
                                .value(move || filter_sig.get())
                                .on_change(move |v: &str| {
                                    filter_sig.set(v.to_owned());
                                    page_sig.set(0);
                                }),
                        )
                        .child(dynamic(move || {
                            let total = filtered_indices.get().len();
                            let pages = total.div_ceil(ROWS_PER_PAGE).max(1);
                            if pages <= 1 {
                                return view().into_element();
                            }
                            let cur = page_sig.get().min(pages - 1);
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    view()
                                        .role(AccessibilityRole::Button)
                                        .px(px(6.0))
                                        .h(px(20.0))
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
                                        .on_press(move || {
                                            page_sig.set(page_sig.get_untracked().saturating_sub(1));
                                        })
                                        .child(
                                            text("‹")
                                                .text_size(px(13.0))
                                                .text_color(move || tok(state.appearance.get(), "fg-secondary")),
                                        ),
                                )
                                .child(
                                    text(format!("{}/{}", cur + 1, pages))
                                        .text_size(move || px(state.ui_caption_px()))
                                        .text_color(move || tok(state.appearance.get(), "fg-muted")),
                                )
                                .child(
                                    view()
                                        .role(AccessibilityRole::Button)
                                        .px(px(6.0))
                                        .h(px(20.0))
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
                                        .on_press(move || {
                                            let next = (page_sig.get_untracked() + 1).min(pages - 1);
                                            page_sig.set(next);
                                        })
                                        .child(
                                            text("›")
                                                .text_size(px(13.0))
                                                .text_color(move || tok(state.appearance.get(), "fg-secondary")),
                                        ),
                                )
                                .into_element()
                        }))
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
                                .child(seg_btn(
                                    state,
                                    "csv.mode.table",
                                    move || {
                                        state
                                            .tabs
                                            .get()
                                            .iter()
                                            .find(|t| t.id == tc1)
                                            .is_some_and(|t| t.view_mode == FileViewMode::Preview)
                                    },
                                    move || state.set_file_view_mode(&t_prev, FileViewMode::Preview),
                                ))
                                .child(seg_btn(
                                    state,
                                    "csv.mode.source",
                                    move || {
                                        state
                                            .tabs
                                            .get()
                                            .iter()
                                            .find(|t| t.id == tc2)
                                            .is_some_and(|t| t.view_mode == FileViewMode::Source)
                                    },
                                    move || state.set_file_view_mode(&t_src, FileViewMode::Source),
                                )),
                        ),
                ),
        )
        // Table body (horizontal scroll wrapping header + vertical rows)
        .child(
            scroll()
                .horizontal()
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .child(
                    view()
                        .flex_col()
                        .min_h(px(0.0))
                        .w(px(row_num_w + col_width * total_cols as f32))
                        // Header row (sticky at top of horizontal container)
                        .child({
                            let mut hrow = view()
                                .h(px(28.0))
                                .flex_row()
                                .items_center()
                                .flex_shrink_0()
                                .border_b_1()
                                .border_color(move || {
                                    if state.appearance.get() == AppearanceMode::Dark {
                                        white_a(0.10)
                                    } else {
                                        slate_a(0.12)
                                    }
                                })
                                .bg(move || {
                                    if state.appearance.get() == AppearanceMode::Dark {
                                        white_a(0.04)
                                    } else {
                                        slate_a(0.04)
                                    }
                                })
                                .child(
                                    view()
                                        .w(px(row_num_w))
                                        .h_full()
                                        .px(px(8.0))
                                        .justify_center()
                                        .border_r_1()
                                        .border_color(move || {
                                            if state.appearance.get() == AppearanceMode::Dark {
                                                white_a(0.06)
                                            } else {
                                                slate_a(0.07)
                                            }
                                        })
                                        .child(
                                            text("#")
                                                .text_size(move || px(state.ui_caption_px()))
                                                .text_color(move || tok(state.appearance.get(), "fg-dim")),
                                        ),
                                );
                            for (ci, h_label) in headers_memo.into_iter().enumerate() {
                                hrow = hrow.child(
                                    view()
                                        .role(AccessibilityRole::Button)
                                        .w(px(col_width))
                                        .h_full()
                                        .px(px(10.0))
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(4.0))
                                        .border_r_1()
                                        .border_color(move || {
                                            if state.appearance.get() == AppearanceMode::Dark {
                                                white_a(0.06)
                                            } else {
                                                slate_a(0.07)
                                            }
                                        })
                                        .transition_colors()
                                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                        .hover(move |s| {
                                            s.bg(hover_surface_bg(
                                                state.appearance.get_untracked(),
                                                state.glass_on.get_untracked(),
                                            ))
                                        })
                                        .on_press(move || {
                                            let next = match sort_sig.get_untracked() {
                                                Some((c, true)) if c == ci => Some((ci, false)),
                                                Some((c, false)) if c == ci => None,
                                                _ => Some((ci, true)),
                                            };
                                            sort_sig.set(next);
                                            page_sig.set(0);
                                        })
                                        .child(
                                            text(h_label)
                                                .text_size(move || px(state.ui_small_px()))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(move || {
                                                    tok(state.appearance.get(), "foreground")
                                                })
                                                .number_of_lines(1),
                                        )
                                        .child(
                                            text(move || match sort_sig.get() {
                                                Some((c, true)) if c == ci => "▲",
                                                Some((c, false)) if c == ci => "▼",
                                                _ => "",
                                            })
                                            .text_size(px(9.0))
                                            .text_color(move || tok(state.appearance.get(), "primary")),
                                        ),
                                );
                            }
                            hrow
                        })
                        // Rows viewport
                        .child(
                            scroll()
                                .flex_1()
                                .min_h(px(0.0))
                                .child(dynamic(move || {
                                    let indices = filtered_indices.get();
                                    if indices.is_empty() {
                                        return view()
                                            .p(px(24.0))
                                            .items_center()
                                            .child(
                                                text(move || state.t("csv.empty"))
                                                    .text_size(move || px(state.ui_text_px()))
                                                    .text_color(move || {
                                                        tok(state.appearance.get(), "fg-muted")
                                                    }),
                                            )
                                            .into_element();
                                    }
                                    let pages = indices.len().div_ceil(ROWS_PER_PAGE).max(1);
                                    let cur = page_sig.get().min(pages - 1);
                                    let start = cur * ROWS_PER_PAGE;
                                    let end = (start + ROWS_PER_PAGE).min(indices.len());
                                    let mut body = view().flex_col();
                                    for (idx, &row_idx) in indices[start..end].iter().enumerate() {
                                        let r = &rows_arc[row_idx];
                                        let row_no = start + idx + 1;
                                        let zebra = idx % 2 == 1;
                                        let mut rv = view()
                                            .h(px(25.0))
                                            .flex_row()
                                            .items_center()
                                            .border_b_1()
                                            .border_color(move || {
                                                if state.appearance.get() == AppearanceMode::Dark {
                                                    white_a(0.04)
                                                } else {
                                                    slate_a(0.05)
                                                }
                                            })
                                            .when(zebra, |v| {
                                                v.bg(move || {
                                                    if state.appearance.get()
                                                        == AppearanceMode::Dark
                                                    {
                                                        white_a(0.018)
                                                    } else {
                                                        slate_a(0.022)
                                                    }
                                                })
                                            })
                                            .child(
                                                view()
                                                    .w(px(row_num_w))
                                                    .h_full()
                                                    .px(px(8.0))
                                                    .justify_center()
                                                    .border_r_1()
                                                    .border_color(move || {
                                                        if state.appearance.get()
                                                            == AppearanceMode::Dark
                                                        {
                                                            white_a(0.04)
                                                        } else {
                                                            slate_a(0.05)
                                                        }
                                                    })
                                                    .child(
                                                        text(row_no.to_string())
                                                            .text_size(move || {
                                                                px(state.ui_caption_px())
                                                            })
                                                            .text_color(move || {
                                                                tok(
                                                                    state.appearance.get(),
                                                                    "fg-dim",
                                                                )
                                                            }),
                                                    ),
                                            );
                                        for ci in 0..total_cols {
                                            let val = r.get(ci).cloned().unwrap_or_default();
                                            rv = rv.child(
                                                view()
                                                    .w(px(col_width))
                                                    .h_full()
                                                    .px(px(10.0))
                                                    .justify_center()
                                                    .border_r_1()
                                                    .border_color(move || {
                                                        if state.appearance.get()
                                                            == AppearanceMode::Dark
                                                        {
                                                            white_a(0.04)
                                                        } else {
                                                            slate_a(0.05)
                                                        }
                                                    })
                                                    .child(
                                                        text(val)
                                                            .text_size(move || {
                                                                px(state.ui_small_px())
                                                            })
                                                            .text_color(move || {
                                                                tok(
                                                                    state.appearance.get(),
                                                                    "foreground",
                                                                )
                                                            })
                                                            .number_of_lines(1),
                                                    ),
                                            );
                                        }
                                        body = body.child(rv);
                                    }
                                    body.into_element()
                                })),
                        ),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rfc4180_csv_and_tsv() {
        let csv = "name,score,note\r\n\"Alice, A.\",10,\"say \"\"hi\"\"\"\r\nBob,2,plain\r\n";
        let t = parse_delimited(csv, false);
        assert_eq!(t.delimiter, ',');
        assert_eq!(t.headers, vec!["name", "score", "note"]);
        assert_eq!(t.rows.len(), 2);
        assert_eq!(t.rows[0], vec!["Alice, A.", "10", "say \"hi\""]);
        assert_eq!(t.rows[1], vec!["Bob", "2", "plain"]);

        let tsv = "k\tv\na\t1\nb\t2\n";
        let tt = parse_delimited(tsv, true);
        assert_eq!(tt.delimiter, '\t');
        assert_eq!(tt.rows.len(), 2);
    }
}
