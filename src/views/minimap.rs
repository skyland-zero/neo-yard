//! VS Code–style code minimap scrollbar for `nsh_base::Editor`.
//!
//! Architecture:
//! - Lower layer: single `nsh_core::canvas` rendering crisp miniature syntax-colored horizontal
//!   token bars (theme-synced via `syntax-*` tokens). Rebuilds only on debounced content/fold
//!   changes, theme switches, resize, or when the minimap itself scrolls.
//! - Upper layer: independent lightweight viewport slider `view()` driven directly by
//!   `Editor::on_scroll` (zero canvas redraw while scrolling inside short files) plus
//!   full-track search hit markers (`Ctrl+F`) and current cursor line indicator.
//! - Interaction: click-to-jump, 1:1 window-wide slider drag (zero spring lag per AGENTS.md),
//!   mouse wheel forwarding, auto-hide on narrow splits, and automatic sampling for huge files.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use nsh_base::editor::EditorFoldRange;
use nsh_core::prelude::*;

use crate::state::store::AppState;
use crate::state::types::AppearanceMode;
use crate::ui::tokens::{HOVER_MS, color_alpha, scaled_ms, slate_a, tok, white_a};

pub const MINIMAP_W: f32 = 88.0;
pub const MIN_EDITOR_WIDTH: f32 = 440.0;
pub const EDITOR_LINE_H: f32 = 20.0;

const MINIMAP_PAD_X: f32 = 6.0;
const MINIMAP_PAD_Y: f32 = 4.0;
const ROW_STEP: f32 = 3.0;
const BAR_H: f32 = 2.0;
const CHUNK_ROWS: usize = 128;
const CHUNK_H: f32 = CHUNK_ROWS as f32 * ROW_STEP;
const MAX_COLS: usize = 96;
const MAX_SAMPLED_LINES: usize = 8_000;
const MAX_SEARCH_HITS: usize = 600;
const MIN_SLIDER_H: f32 = 24.0;
const TAB_WIDTH: usize = 4;

static NEXT_DRAG_ID: AtomicU64 = AtomicU64::new(1);

struct ActiveMinimapDrag {
    id: u64,
    on_move: Box<dyn Fn(f32)>,
    on_end: Box<dyn Fn()>,
}

thread_local! {
    static MINIMAP_DRAG: RefCell<Option<ActiveMinimapDrag>> = const { RefCell::new(None) };
}

pub fn handle_global_mouse_move(page_y: f32) {
    MINIMAP_DRAG.with(|slot| {
        if let Some(drag) = slot.borrow().as_ref() {
            (drag.on_move)(page_y);
        }
    });
}

pub fn handle_global_mouse_up() {
    let drag = MINIMAP_DRAG.with(|slot| slot.borrow_mut().take());
    if let Some(drag) = drag {
        (drag.on_end)();
    }
}

fn clear_drag_if(id: u64) {
    MINIMAP_DRAG.with(|slot| {
        let matches = slot.borrow().as_ref().is_some_and(|d| d.id == id);
        if matches {
            slot.borrow_mut().take();
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokKind {
    Plain,
    Comment,
    String,
    Keyword,
    Number,
    Title,
    TypeName,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MinimapSeg {
    pub col: u8,
    pub len: u8,
    pub kind: TokKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MinimapModel {
    /// Logical 0-based line indices represented by each row in `rows` (after fold skipping/sampling).
    pub line_numbers: Vec<usize>,
    /// Tokenized horizontal bars per row.
    pub rows: Vec<Vec<MinimapSeg>>,
    /// Total unfolded visible lines in the full document (before sampling).
    pub total_visible_lines: usize,
    /// Map from 0-based logical line number to unfolded visible row index (`None` if hidden inside a fold).
    pub line_to_visible_row: Vec<Option<usize>>,
}

impl Default for MinimapModel {
    fn default() -> Self {
        Self {
            line_numbers: Vec::new(),
            rows: Vec::new(),
            total_visible_lines: 1,
            line_to_visible_row: vec![Some(0)],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditorScrollState {
    pub scroll_y: f32,
    pub content_h: f32,
    pub viewport_h: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MinimapMetrics {
    pub track_h: f32,
    pub doc_map_h: f32,
    pub max_scroll: f32,
    pub scroll_ratio: f32,
    pub map_scroll_y: f32,
    pub slider_top: f32,
    pub slider_h: f32,
    pub slider_travel: f32,
    pub overflows: bool,
}

/// Computes dual-scale VS Code minimap geometry:
/// - Short documents (`doc_map_h <= track_h`) sit 1:1 at the top.
/// - Tall documents scroll the minimap in lockstep with `scroll_ratio` so rows stay crisp.
pub fn compute_metrics(rendered_rows: usize, line_h: f32, scroll: EditorScrollState) -> MinimapMetrics {
    let viewport_h = scroll.viewport_h.max(1.0);
    let line_h = line_h.max(1.0);
    let track_h = (viewport_h - MINIMAP_PAD_Y * 2.0).max(1.0);
    let doc_map_h = (rendered_rows.max(1) as f32) * ROW_STEP;
    let max_scroll = (scroll.content_h - viewport_h).max(0.0);
    let scroll_ratio = if max_scroll > 0.0 {
        (scroll.scroll_y / max_scroll).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let vis_rows = (viewport_h / line_h).max(1.0);
    let slider_h = (vis_rows * ROW_STEP).clamp(MIN_SLIDER_H.min(track_h), track_h);
    let overflows = doc_map_h > track_h;

    if overflows {
        let map_scroll_range = (doc_map_h - track_h).max(0.0);
        let slider_travel = (track_h - slider_h).max(0.0);
        MinimapMetrics {
            track_h,
            doc_map_h,
            max_scroll,
            scroll_ratio,
            map_scroll_y: scroll_ratio * map_scroll_range,
            slider_top: scroll_ratio * slider_travel,
            slider_h,
            slider_travel,
            overflows: true,
        }
    } else {
        let clamped_slider = slider_h.min(doc_map_h);
        let doc_travel = (doc_map_h - clamped_slider).max(0.0);
        let raw_top = (scroll.scroll_y / line_h) * ROW_STEP;
        let slider_travel = doc_travel.max(0.0);
        MinimapMetrics {
            track_h,
            doc_map_h,
            max_scroll,
            scroll_ratio,
            map_scroll_y: 0.0,
            slider_top: raw_top.clamp(0.0, slider_travel),
            slider_h: clamped_slider,
            slider_travel,
            overflows: false,
        }
    }
}

/// Maps a pointer `local_y` (in minimap coordinates) and slider `grab_offset` to editor `scroll_y`.
pub fn scroll_y_for_pointer(
    m: &MinimapMetrics,
    line_h: f32,
    local_y: f32,
    grab_offset: f32,
) -> f32 {
    if m.max_scroll <= 0.0 || m.slider_travel <= 0.0 {
        return 0.0;
    }
    let target_top = (local_y - MINIMAP_PAD_Y - grab_offset).clamp(0.0, m.slider_travel);
    if m.overflows {
        (target_top / m.slider_travel) * m.max_scroll
    } else {
        ((target_top / ROW_STEP) * line_h.max(1.0)).clamp(0.0, m.max_scroll)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LangStyle {
    Slash,
    Hash,
    Sql,
    Markdown,
    Html,
    Plain,
}

fn lang_style_for(title: &str) -> LangStyle {
    let lower = title.to_ascii_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or("");
    match ext {
        "rs" | "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "go" | "c" | "h" | "cpp"
        | "cc" | "hpp" | "hh" | "cs" | "java" | "kt" | "kts" | "swift" | "zig" | "css"
        | "scss" | "sass" | "less" | "jsonc" | "json5" | "proto" | "dart" | "scala"
        | "php" | "prisma" | "sol" | "wgsl" | "glsl" => LangStyle::Slash,
        "py" | "pyi" | "sh" | "bash" | "zsh" | "fish" | "ps1" | "psm1" | "toml" | "yaml"
        | "yml" | "rb" | "pl" | "r" | "nix" | "cfg" | "ini" | "conf" | "env" | "graphql"
        | "gql" | "tf" | "tfvars" | "hcl" | "cmake" | "jl" | "ex" | "exs" => LangStyle::Hash,
        "sql" | "lua" | "hs" => LangStyle::Sql,
        "md" | "markdown" | "mdx" => LangStyle::Markdown,
        "html" | "htm" | "xml" | "svg" | "vue" | "svelte" | "astro" => LangStyle::Html,
        _ if lower.ends_with("makefile")
            || lower.ends_with("dockerfile")
            || lower.ends_with("justfile")
            || lower.ends_with("cmakelists.txt") =>
        {
            LangStyle::Hash
        }
        _ => LangStyle::Plain,
    }
}

fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "fn" | "pub" | "let" | "mut" | "const" | "static" | "struct" | "enum" | "trait"
            | "impl" | "mod" | "use" | "match" | "if" | "else" | "for" | "while" | "loop"
            | "return" | "break" | "continue" | "async" | "await" | "move" | "where" | "type"
            | "unsafe" | "extern" | "crate" | "super" | "self" | "Self" | "true" | "false"
            | "def" | "class" | "import" | "from" | "export" | "default" | "function"
            | "var" | "switch" | "case" | "new" | "try" | "catch" | "finally" | "throw"
            | "func" | "package" | "defer" | "chan" | "select" | "interface" | "extends"
            | "implements" | "None" | "Some" | "Ok" | "Err" | "null" | "undefined"
            | "lambda" | "pass" | "with" | "as" | "in" | "is" | "not" | "and" | "or"
            | "local" | "then" | "end" | "do" | "param" | "begin" | "process" | "foreach"
    )
}

fn push_seg(segs: &mut Vec<MinimapSeg>, col: usize, len: usize, kind: TokKind) {
    if len == 0 || col >= MAX_COLS {
        return;
    }
    let clamped_len = len.min(MAX_COLS - col);
    if let Some(last) = segs.last_mut()
        && last.kind == kind
        && (last.col as usize) + (last.len as usize) == col
    {
        last.len = ((last.len as usize) + clamped_len).min(MAX_COLS - last.col as usize) as u8;
        return;
    }
    segs.push(MinimapSeg {
        col: col as u8,
        len: clamped_len as u8,
        kind,
    });
}

fn tokenize_line(line: &str, style: LangStyle, in_block_comment: &mut bool) -> Vec<MinimapSeg> {
    let mut segs = Vec::new();
    let trimmed_start = line.trim_start();
    if trimmed_start.is_empty() {
        return segs;
    }

    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut col = 0usize;
    let mut in_quote: Option<u8> = None;
    let mut line_comment = false;

    if style == LangStyle::Markdown && trimmed_start.starts_with('#') {
        let mut c = 0usize;
        for ch in line.chars() {
            if c >= MAX_COLS {
                break;
            }
            if ch == '\t' {
                c = ((c / TAB_WIDTH) + 1) * TAB_WIDTH;
            } else {
                if !ch.is_whitespace() {
                    push_seg(&mut segs, c, 1, TokKind::Title);
                }
                c += if ch.is_ascii() { 1 } else { 2 };
            }
        }
        return segs;
    }

    while i < bytes.len() && col < MAX_COLS {
        let b = bytes[i];
        if b == b'\t' {
            col = ((col / TAB_WIDTH) + 1) * TAB_WIDTH;
            i += 1;
            continue;
        }
        if b == b' ' {
            col += 1;
            i += 1;
            continue;
        }
        if b == b'\r' {
            i += 1;
            continue;
        }

        // End or continue multi-line comments
        if *in_block_comment {
            if style == LangStyle::Slash && b == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/'
            {
                push_seg(&mut segs, col, 2, TokKind::Comment);
                col += 2;
                i += 2;
                *in_block_comment = false;
                continue;
            }
            if style == LangStyle::Html && bytes[i..].starts_with(b"-->") {
                push_seg(&mut segs, col, 3, TokKind::Comment);
                col += 3;
                i += 3;
                *in_block_comment = false;
                continue;
            }
            let step = char_step(bytes, i);
            push_seg(&mut segs, col, step.1, TokKind::Comment);
            i += step.0;
            col += step.1;
            continue;
        }

        if line_comment {
            let step = char_step(bytes, i);
            push_seg(&mut segs, col, step.1, TokKind::Comment);
            i += step.0;
            col += step.1;
            continue;
        }

        if let Some(q) = in_quote {
            let step = char_step(bytes, i);
            push_seg(&mut segs, col, step.1, TokKind::String);
            if b == b'\\' && i + 1 < bytes.len() {
                let next = char_step(bytes, i + 1);
                push_seg(&mut segs, col + step.1, next.1, TokKind::String);
                i += 1 + next.0;
                col += step.1 + next.1;
                continue;
            }
            if b == q {
                in_quote = None;
            }
            i += step.0;
            col += step.1;
            continue;
        }

        // Start comments
        if style == LangStyle::Slash && b == b'/' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'/' {
                line_comment = true;
                push_seg(&mut segs, col, 2, TokKind::Comment);
                i += 2;
                col += 2;
                continue;
            }
            if bytes[i + 1] == b'*' {
                *in_block_comment = true;
                push_seg(&mut segs, col, 2, TokKind::Comment);
                i += 2;
                col += 2;
                continue;
            }
        }
        if style == LangStyle::Sql && b == b'-' && i + 1 < bytes.len() && bytes[i + 1] == b'-' {
            line_comment = true;
            push_seg(&mut segs, col, 2, TokKind::Comment);
            i += 2;
            col += 2;
            continue;
        }
        if style == LangStyle::Hash && b == b'#' {
            line_comment = true;
            push_seg(&mut segs, col, 1, TokKind::Comment);
            i += 1;
            col += 1;
            continue;
        }
        if style == LangStyle::Html && bytes[i..].starts_with(b"<!--") {
            *in_block_comment = true;
            push_seg(&mut segs, col, 4, TokKind::Comment);
            i += 4;
            col += 4;
            continue;
        }

        // Strings & backticks
        if b == b'"' || b == b'\'' || (style == LangStyle::Markdown && b == b'`') {
            in_quote = Some(b);
            push_seg(&mut segs, col, 1, TokKind::String);
            i += 1;
            col += 1;
            continue;
        }

        // Numbers
        if b.is_ascii_digit() {
            let start_col = col;
            while i < bytes.len()
                && col < MAX_COLS
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.')
            {
                i += 1;
                col += 1;
            }
            push_seg(&mut segs, start_col, col - start_col, TokKind::Number);
            continue;
        }

        // Identifiers / keywords / types
        if b.is_ascii_alphabetic() || b == b'_' {
            let start_i = i;
            let start_col = col;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
                col += 1;
            }
            let word = &line[start_i..i];
            let kind = if is_keyword(word) {
                TokKind::Keyword
            } else if word.len() >= 2
                && word.as_bytes()[0].is_ascii_uppercase()
                && word.bytes().any(|c| c.is_ascii_lowercase())
            {
                TokKind::TypeName
            } else {
                TokKind::Plain
            };
            push_seg(&mut segs, start_col, col - start_col, kind);
            continue;
        }

        let step = char_step(bytes, i);
        let kind = if style == LangStyle::Markdown && (b == b'*' || b == b'`') {
            TokKind::Keyword
        } else {
            TokKind::Plain
        };
        push_seg(&mut segs, col, step.1, kind);
        i += step.0;
        col += step.1;
    }

    segs
}

/// Returns `(utf8_byte_len, display_col_width)` for the character starting at `i`.
fn char_step(bytes: &[u8], i: usize) -> (usize, usize) {
    let b = bytes[i];
    if b < 0x80 {
        return (1, 1);
    }
    let byte_len = if b & 0xE0 == 0xC0 {
        2
    } else if b & 0xF0 == 0xE0 {
        3
    } else if b & 0xF8 == 0xF0 {
        4
    } else {
        1
    };
    let safe_len = byte_len.min(bytes.len() - i);
    // Treat CJK / emoji multi-byte chars as 2 columns visually.
    (safe_len, if safe_len >= 3 { 2 } else { 1 })
}

/// Builds a compact list of hidden line ranges `(start_line + 1..=end_line)` from active folds.
fn is_line_hidden(line_idx: usize, sorted_folds: &[(usize, usize)]) -> bool {
    for &(start, end) in sorted_folds {
        if line_idx <= start {
            return false;
        }
        if line_idx <= end {
            return true;
        }
    }
    false
}

pub fn build_minimap_model(content: &str, title: &str, folds: &[EditorFoldRange]) -> MinimapModel {
    let sorted_folds: Vec<(usize, usize)> = folds
        .iter()
        .map(|f| (f.start_line as usize, f.end_line as usize))
        .collect();
    build_minimap_model_ranges(content, title, sorted_folds)
}

fn build_minimap_model_ranges(
    content: &str,
    title: &str,
    mut sorted_folds: Vec<(usize, usize)>,
) -> MinimapModel {
    let style = lang_style_for(title);
    sorted_folds.sort_unstable();

    let raw_lines: Vec<&str> = if content.is_empty() {
        vec![""]
    } else {
        content.split('\n').collect()
    };

    let mut line_to_visible_row = Vec::with_capacity(raw_lines.len());
    let mut visible_indices = Vec::with_capacity(raw_lines.len());
    let mut vis_count = 0usize;
    for idx in 0..raw_lines.len() {
        if is_line_hidden(idx, &sorted_folds) {
            line_to_visible_row.push(None);
        } else {
            line_to_visible_row.push(Some(vis_count));
            visible_indices.push(idx);
            vis_count += 1;
        }
    }
    if visible_indices.is_empty() {
        visible_indices.push(0);
        vis_count = 1;
    }

    let stride = visible_indices.len().div_ceil(MAX_SAMPLED_LINES).max(1);
    let mut line_numbers = Vec::with_capacity(visible_indices.len().min(MAX_SAMPLED_LINES));
    let mut rows = Vec::with_capacity(visible_indices.len().min(MAX_SAMPLED_LINES));
    let mut in_block_comment = false;

    for (raw_idx, line) in raw_lines.iter().enumerate() {
        let mut segs = tokenize_line(line, style, &mut in_block_comment);
        if let Some(vis_pos) = line_to_visible_row[raw_idx]
            && vis_pos % stride == 0
        {
            segs.shrink_to_fit();
            line_numbers.push(raw_idx);
            rows.push(segs);
        }
    }

    if rows.is_empty() {
        line_numbers.push(0);
        rows.push(Vec::new());
    }

    MinimapModel {
        line_numbers,
        rows,
        total_visible_lines: vis_count,
        line_to_visible_row,
    }
}

fn color_for_kind(app: AppearanceMode, kind: TokKind) -> Hsla {
    let dark = app == AppearanceMode::Dark;
    let alpha = if dark { 0.68 } else { 0.60 };
    match kind {
        TokKind::Comment => color_alpha(tok(app, "syntax-comment"), if dark { 0.56 } else { 0.50 }),
        TokKind::String => color_alpha(tok(app, "syntax-string"), alpha),
        TokKind::Keyword => color_alpha(tok(app, "syntax-keyword"), alpha),
        TokKind::Number => color_alpha(tok(app, "syntax-number"), alpha),
        TokKind::Title => color_alpha(tok(app, "syntax-title"), if dark { 0.78 } else { 0.70 }),
        TokKind::TypeName => color_alpha(tok(app, "syntax-type"), alpha),
        TokKind::Plain => color_alpha(tok(app, "fg-secondary"), if dark { 0.44 } else { 0.42 }),
    }
}

fn tok_kind_idx(kind: TokKind) -> usize {
    match kind {
        TokKind::Plain => 0,
        TokKind::Comment => 1,
        TokKind::String => 2,
        TokKind::Keyword => 3,
        TokKind::Number => 4,
        TokKind::Title => 5,
        TokKind::TypeName => 6,
    }
}

const TOK_KINDS: [TokKind; 7] = [
    TokKind::Plain,
    TokKind::Comment,
    TokKind::String,
    TokKind::Keyword,
    TokKind::Number,
    TokKind::Title,
    TokKind::TypeName,
];

/// Renders one static chunk `[chunk_idx * CHUNK_ROWS ..]` into its own cached canvas,
/// batching rectangles by `TokKind` so `fill_color` switches at most 7 times per chunk.
fn draw_minimap_chunk(model: &MinimapModel, chunk_idx: usize, app: AppearanceMode) -> Painter {
    let mut p = Painter::new();
    let start_row = chunk_idx.saturating_mul(CHUNK_ROWS);
    let end_row = (start_row + CHUNK_ROWS).min(model.rows.len());
    if start_row >= end_row {
        return p;
    }
    let inner_w = (MINIMAP_W - MINIMAP_PAD_X * 2.0).max(1.0);
    let col_w = inner_w / MAX_COLS as f32;
    let mut buckets: [Vec<(f32, f32, f32)>; 7] = Default::default();
    for row_idx in start_row..end_row {
        let y = ((row_idx - start_row) as f32) * ROW_STEP;
        for seg in &model.rows[row_idx] {
            let x = MINIMAP_PAD_X + (seg.col as f32) * col_w;
            let w = ((seg.len as f32) * col_w).max(1.0);
            buckets[tok_kind_idx(seg.kind)].push((x, y, w));
        }
    }
    for (idx, kind) in TOK_KINDS.into_iter().enumerate() {
        let list = &buckets[idx];
        if list.is_empty() {
            continue;
        }
        p = p.fill_color(color_for_kind(app, kind));
        for &(x, y, w) in list {
            p = p.fill_rect(px(x), px(y), px(w), px(BAR_H));
        }
    }
    p
}

/// Renders only full-track search hit markers (zero rebuild on scroll).
fn draw_search_markers(
    model: &MinimapModel,
    viewport_h: f32,
    app: AppearanceMode,
    search_hits: &[usize],
) -> Painter {
    let mut p = Painter::new();
    if search_hits.is_empty() {
        return p;
    }
    let total_vis = model.total_visible_lines.max(1) as f32;
    let track_h = (viewport_h - MINIMAP_PAD_Y * 2.0).max(1.0);
    p = p.fill_color(color_alpha(tok(app, "status-blocked"), 0.85));
    let mut last_bucket = i32::MIN;
    for &line_idx in search_hits {
        let Some(Some(vis_idx)) = model.line_to_visible_row.get(line_idx) else {
            continue;
        };
        let y = MINIMAP_PAD_Y + ((*vis_idx as f32) / total_vis) * track_h;
        let bucket = (y / 2.0).round() as i32;
        if bucket == last_bucket {
            continue;
        }
        last_bucket = bucket;
        p = p.fill_rect(px(MINIMAP_W - 12.0), px(y), px(10.0), px(2.0));
    }
    p
}

pub fn editor_minimap(
    state: AppState,
    tab_id: String,
    ed_ref: ComponentRef<nsh_base::Editor>,
    content_sig: Signal<String>,
    title: String,
    scroll_sig: Signal<EditorScrollState>,
    folds_sig: Signal<Vec<EditorFoldRange>>,
) -> impl IntoElement {
    // Defer initial tokenization to the next frame off the engine thread, and
    // debounce subsequent content/fold edits so mount and typing stay smooth.
    let model = signal(Arc::new(MinimapModel::default()));
    let model_gen = signal(0u64);
    let hovered = signal(false);
    let dragging = signal(false);
    let drag_id = NEXT_DRAG_ID.fetch_add(1, Ordering::Relaxed);

    // GPU-driven transform channels: zero layout pass & zero chunk canvas redraw while scrolling.
    let slider_y_av = animated_value(0.0);
    let neg_map_scroll_av = animated_value(0.0);
    let cursor_y_av = animated_value(0.0);
    let chunk_window = signal((0usize, 0usize));
    let last_applied_y = Rc::new(std::cell::Cell::new(-1.0f32));
    let pending_page_y = Rc::new(std::cell::Cell::new(None::<f32>));
    let flush_queued = Rc::new(std::cell::Cell::new(false));
    let active_drag_flag = Rc::new(std::cell::Cell::new(false));

    let rebuild_gen = Rc::new(std::cell::Cell::new(0u64));
    let initial_mount = Rc::new(std::cell::Cell::new(true));
    let title_rc = Rc::new(title);
    {
        let rg = rebuild_gen.clone();
        let im = initial_mount;
        let t_rc = title_rc.clone();
        effect(move || {
            let text = content_sig.get();
            let fold_ranges: Vec<(usize, usize)> = folds_sig
                .get()
                .iter()
                .map(|f| (f.start_line as usize, f.end_line as usize))
                .collect();
            let is_initial = im.replace(false);
            let g = rg.get().wrapping_add(1);
            rg.set(g);
            let rg_async = rg.clone();
            let t_name = (*t_rc).clone();
            spawn(async move {
                if is_initial {
                    next_frame().await;
                } else {
                    timer(Duration::from_millis(160)).await;
                }
                if rg_async.get() != g {
                    return;
                }
                if let Ok(built) =
                    blocking(move || build_minimap_model_ranges(&text, &t_name, fold_ranges)).await
                    && rg_async.get() == g
                {
                    model.set(Arc::new(built));
                    model_gen.update(|v| *v = v.wrapping_add(1));
                }
            });
        });
    }

    cleanup(move || clear_drag_if(drag_id));

    let metrics = computed(move || {
        let rows = model.with(|m| m.rows.len());
        compute_metrics(rows, state.editor_line_height_px(), scroll_sig.get())
    });

    let slider_h_memo = computed(move || metrics.get().slider_h);

    let update_chunk_window = {
        let last_win = Rc::new(std::cell::Cell::new((usize::MAX, usize::MAX)));
        move |map_scroll_y: f32, viewport_h: f32, row_count: usize| {
            let total_chunks = row_count.max(1).div_ceil(CHUNK_ROWS);
            let first = (map_scroll_y / CHUNK_H).floor().max(0.0) as usize;
            let last = ((map_scroll_y + viewport_h.max(1.0)) / CHUNK_H)
                .ceil()
                .max(0.0) as usize;
            let lo = first.saturating_sub(1).min(total_chunks.saturating_sub(1));
            let hi = (last + 1).min(total_chunks.saturating_sub(1));
            if last_win.get() != (lo, hi) {
                last_win.set((lo, hi));
                chunk_window.set((lo, hi));
            }
        }
    };

    // Keep GPU transforms synchronized with external editor scrolls (wheel, keyboard, jump),
    // ignoring stale echoed scroll offsets while the user is actively dragging the slider.
    {
        let slider_y_av = slider_y_av.clone();
        let neg_map_scroll_av = neg_map_scroll_av.clone();
        let active_drag_flag = active_drag_flag.clone();
        let update_win = update_chunk_window.clone();
        effect(move || {
            let m = metrics.get();
            let row_count = model.with(|mdl| mdl.rows.len());
            let vp_h = scroll_sig.get().viewport_h.max(1.0);
            if !active_drag_flag.get() {
                slider_y_av.set(m.slider_top);
                neg_map_scroll_av.set(-m.map_scroll_y);
                let uw = update_win.clone();
                spawn(async move {
                    uw(m.map_scroll_y, vp_h, row_count);
                });
            }
        });
    }

    // Drive active cursor line overview tick strictly on GPU `translate_y`.
    // Short files align 1:1 with minimap rows; overflowing files use the full-track
    // overview-ruler scale (matching `draw_search_markers`).
    {
        let cursor_y_av = cursor_y_av.clone();
        effect(move || {
            let cur_line = state.editor_cursor.get().line.saturating_sub(1);
            let vp_h = scroll_sig.get().viewport_h.max(1.0);
            let track_h = (vp_h - MINIMAP_PAD_Y * 2.0).max(1.0);
            let y = model.with(|m| {
                let Some(Some(vis_idx)) = m.line_to_visible_row.get(cur_line).copied() else {
                    return -100.0;
                };
                let doc_map_h = (m.rows.len().max(1) as f32) * ROW_STEP;
                if doc_map_h <= track_h {
                    (vis_idx as f32 * ROW_STEP).min((track_h - 2.0).max(0.0))
                } else {
                    let denom = m.total_visible_lines.saturating_sub(1).max(1) as f32;
                    ((vis_idx as f32 / denom) * (track_h - 2.0).max(0.0))
                        .clamp(0.0, (track_h - 2.0).max(0.0))
                }
            });
            cursor_y_av.set(y);
        });
    }

    let chunk_keys = computed(move || {
        let g = model_gen.get();
        let (lo, hi) = chunk_window.get();
        let total_chunks = model.with(|m| m.rows.len()).max(1).div_ceil(CHUNK_ROWS);
        if total_chunks == 0 {
            return Vec::new();
        }
        let end = hi.min(total_chunks - 1);
        let start = lo.min(end);
        (start..=end).map(|idx| (g, idx)).collect::<Vec<_>>()
    });

    // Match active `Ctrl+F` query against current buffer for overview hit bars.
    let search_hits = computed(move || -> Arc<Vec<usize>> {
        if !state.find_open.get() {
            return Arc::new(Vec::new());
        }
        let active_id = state.active_tab.get().map(|t| t.id);
        if active_id.as_deref() != Some(tab_id.as_str()) {
            return Arc::new(Vec::new());
        }
        let q = state.find_query.get();
        if q.is_empty() {
            return Arc::new(Vec::new());
        }
        let text = content_sig.get();
        let cs = state.find_case.get();
        let rx = state.find_regex.get();
        Arc::new(yard_backend::search::match_line_indices(
            &text,
            &q,
            cs,
            rx,
            MAX_SEARCH_HITS,
        ))
    });

    let apply_scroll = {
        let slider_y_av = slider_y_av.clone();
        let neg_map_scroll_av = neg_map_scroll_av.clone();
        let last_applied_y = last_applied_y.clone();
        let update_win = update_chunk_window;
        move |local_y: f32, grab_offset: f32| {
            let cur_scroll = scroll_sig.get_untracked();
            let row_count = model.with_untracked(|mdl| mdl.rows.len());
            let lh = state.editor_line_height_px_untracked();
            let m = compute_metrics(row_count, lh, cur_scroll);
            let target_y = scroll_y_for_pointer(&m, lh, local_y, grab_offset);

            // Optimistically update slider + chunk strip directly on GPU for 1:1 lockstep feel.
            let opt_m = compute_metrics(
                row_count,
                lh,
                EditorScrollState {
                    scroll_y: target_y,
                    ..cur_scroll
                },
            );
            slider_y_av.set(opt_m.slider_top);
            neg_map_scroll_av.set(-opt_m.map_scroll_y);
            update_win(opt_m.map_scroll_y, cur_scroll.viewport_h, row_count);

            if (target_y - last_applied_y.get()).abs() >= 0.5
                && let Some(api) = ed_ref.api::<nsh_base::EditorApi>()
            {
                last_applied_y.set(target_y);
                let cur = api.scroll_offset();
                api.set_scroll_offset(Point::new(cur.x, px(target_y)));
            }
        }
    };

    view()
        .w(px(MINIMAP_W))
        .h_full()
        .relative()
        .overflow_hidden()
        .flex_shrink_0()
        .border_l_1()
        .border_color(move || {
            if state.appearance.get() == AppearanceMode::Dark {
                white_a(0.055)
            } else {
                slate_a(0.065)
            }
        })
        .bg(move || tok(state.appearance.get(), "pane"))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .on_press_down({
            let active_drag_flag = active_drag_flag.clone();
            move |e: &PressEvent| {
                let m = metrics.get_untracked();
                let local_y = e.position.y.0;
                let anchor_page_y = e.page_position.y.0;
                let slider_y0 = MINIMAP_PAD_Y + m.slider_top;
                let slider_y1 = slider_y0 + m.slider_h;
                last_applied_y.set(-1.0);
                let grab_offset = if local_y >= slider_y0 && local_y <= slider_y1 {
                    local_y - slider_y0
                } else {
                    // Click outside the slider: jump immediately so the slider centers at the click.
                    let half = m.slider_h * 0.5;
                    apply_scroll(local_y, half);
                    half
                };
                active_drag_flag.set(true);
                dragging.set(true);
                let pending = pending_page_y.clone();
                let queued = flush_queued.clone();
                let apply_move = apply_scroll.clone();
                let move_flag = active_drag_flag.clone();
                let end_flag = active_drag_flag.clone();
                let end_pending = pending_page_y.clone();
                let end_queued = flush_queued.clone();
                let end_apply = apply_scroll.clone();
                let end_slider = slider_y_av.clone();
                let end_map = neg_map_scroll_av.clone();
                MINIMAP_DRAG.with(|slot| {
                    *slot.borrow_mut() = Some(ActiveMinimapDrag {
                        id: drag_id,
                        on_move: Box::new(move |cur_page_y: f32| {
                            pending.set(Some(cur_page_y));
                            if queued.replace(true) {
                                return;
                            }
                            let pending_inner = pending.clone();
                            let queued_inner = queued.clone();
                            let apply_inner = apply_move.clone();
                            let flag_inner = move_flag.clone();
                            spawn(async move {
                                next_frame().await;
                                queued_inner.set(false);
                                if !flag_inner.get() {
                                    return;
                                }
                                if let Some(py) = pending_inner.take() {
                                    let next_local_y = local_y + (py - anchor_page_y);
                                    apply_inner(next_local_y, grab_offset);
                                }
                            });
                        }),
                        on_end: Box::new(move || {
                            let tail = end_pending.take();
                            end_queued.set(false);
                            if let Some(py) = tail {
                                let next_local_y = local_y + (py - anchor_page_y);
                                end_apply(next_local_y, grab_offset);
                            }
                            end_flag.set(false);
                            dragging.set(false);
                            let m = metrics.get_untracked();
                            end_slider.set(m.slider_top);
                            end_map.set(-m.map_scroll_y);
                        }),
                    });
                });
            }
        })
        .on_mouse_up({
            let active_drag_flag = active_drag_flag.clone();
            move |_: &MouseEvent| {
                handle_global_mouse_up();
                active_drag_flag.set(false);
                dragging.set(false);
            }
        })
        .on_pan_end({
            let active_drag_flag = active_drag_flag.clone();
            move |_: &PanEvent| {
                handle_global_mouse_up();
                active_drag_flag.set(false);
                dragging.set(false);
            }
        })
        .on_wheel(move |e: &WheelEvent| {
            let dy = match e.delta {
                WheelDelta::Lines(p) => -p.y * state.editor_line_height_px_untracked(),
                WheelDelta::Points(p) => -p.y.0,
            };
            if dy != 0.0 {
                let m = metrics.get_untracked();
                if let Some(api) = ed_ref.api::<nsh_base::EditorApi>() {
                    let cur = api.scroll_offset();
                    let next_y = (cur.y.0 + dy).clamp(0.0, m.max_scroll);
                    api.set_scroll_offset(Point::new(cur.x, px(next_y)));
                }
            }
        })
        // Lower layer: chunked static syntax canvases translated strictly on GPU.
        .child(
            view()
                .absolute()
                .left_0()
                .right_0()
                .top(px(MINIMAP_PAD_Y))
                .pointer_events(PointerEvents::None)
                .bind_translate_y(&neg_map_scroll_av)
                .child(each(
                    move || chunk_keys.get(),
                    |k| *k,
                    move |k_sig, _| {
                        let (_gen, chunk_idx) = k_sig.get_untracked();
                        canvas(move || {
                            let m_arc = model.get();
                            let app = state.appearance.get();
                            draw_minimap_chunk(&m_arc, chunk_idx, app)
                        })
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(chunk_idx as f32 * CHUNK_H))
                        .h(px(CHUNK_H))
                        .pointer_events(PointerEvents::None)
                    },
                )),
        )
        // Overview search hit markers (only mounted when `Ctrl+F` matches exist; zero scroll churn).
        .child(when(
            move || !search_hits.get().is_empty(),
            move || {
                canvas(move || {
                    let m_arc = model.get();
                    let vp_h = scroll_sig.get().viewport_h.max(1.0);
                    let app = state.appearance.get();
                    let hits = search_hits.get();
                    draw_search_markers(&m_arc, vp_h, app, &hits)
                })
                .absolute()
                .inset_0()
                .pointer_events(PointerEvents::None)
            },
        ))
        // Subtle right-edge cursor line tick (3px overview marker, never crosses code).
        .child(
            view()
                .absolute()
                .right(px(1.0))
                .top(px(MINIMAP_PAD_Y))
                .w(px(3.0))
                .h(px(2.0))
                .rounded_full()
                .pointer_events(PointerEvents::None)
                .bind_translate_y(&cursor_y_av)
                .bg(move || {
                    let app = state.appearance.get();
                    let alpha = if app == AppearanceMode::Dark {
                        0.55
                    } else {
                        0.45
                    };
                    color_alpha(tok(app, "primary"), alpha)
                }),
        )
        // Upper layer: viewport slider lens (GPU translate_y, 1:1 live drag tracking).
        .child(
            view()
                .absolute()
                .left_0()
                .right_0()
                .top(px(MINIMAP_PAD_Y))
                .h(move || px(slider_h_memo.get()))
                .bind_translate_y(&slider_y_av)
                .pointer_events(PointerEvents::None)
                .border_t_1()
                .border_b_1()
                .bg(move || {
                    let app = state.appearance.get();
                    let dark = app == AppearanceMode::Dark;
                    if dragging.get() {
                        if dark { white_a(0.16) } else { slate_a(0.13) }
                    } else if hovered.get() {
                        if dark { white_a(0.11) } else { slate_a(0.09) }
                    } else if dark {
                        white_a(0.065)
                    } else {
                        slate_a(0.055)
                    }
                })
                .border_color(move || {
                    let app = state.appearance.get();
                    let dark = app == AppearanceMode::Dark;
                    if dragging.get() {
                        color_alpha(tok(app, "primary"), 0.55)
                    } else if hovered.get() {
                        if dark { white_a(0.16) } else { slate_a(0.14) }
                    } else if dark {
                        white_a(0.08)
                    } else {
                        slate_a(0.07)
                    }
                })
                .transition_colors()
                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_file_sits_at_top_and_clamps_slider() {
        let m = compute_metrics(
            20,
            20.0,
            EditorScrollState {
                scroll_y: 0.0,
                content_h: 400.0,
                viewport_h: 600.0,
            },
        );
        assert!(!m.overflows);
        assert_eq!(m.map_scroll_y, 0.0);
        assert_eq!(m.slider_top, 0.0);
        assert_eq!(m.slider_h, 60.0);
        assert_eq!(m.slider_travel, 0.0);
        assert_eq!(scroll_y_for_pointer(&m, 20.0, 120.0, 30.0), 0.0);
    }

    #[test]
    fn long_file_maps_scroll_and_pointer_bidirectionally() {
        let m0 = compute_metrics(
            2000,
            20.0,
            EditorScrollState {
                scroll_y: 0.0,
                content_h: 40_000.0,
                viewport_h: 600.0,
            },
        );
        assert!(m0.overflows);
        assert_eq!(m0.slider_top, 0.0);
        assert_eq!(m0.map_scroll_y, 0.0);
        assert_eq!(m0.slider_h, 90.0);

        let m_mid = compute_metrics(
            2000,
            20.0,
            EditorScrollState {
                scroll_y: (40_000.0 - 600.0) * 0.5,
                content_h: 40_000.0,
                viewport_h: 600.0,
            },
        );
        assert!((m_mid.scroll_ratio - 0.5).abs() < 1e-4);
        assert!((m_mid.slider_top - m_mid.slider_travel * 0.5).abs() < 0.01);

        let ptr_mid = MINIMAP_PAD_Y + m_mid.slider_top + m_mid.slider_h * 0.5;
        let back = scroll_y_for_pointer(&m_mid, 20.0, ptr_mid, m_mid.slider_h * 0.5);
        assert!((back - (40_000.0 - 600.0) * 0.5).abs() < 1.0);

        let top = scroll_y_for_pointer(&m_mid, 20.0, -50.0, 0.0);
        assert_eq!(top, 0.0);
        let bot = scroll_y_for_pointer(&m_mid, 20.0, 9999.0, 0.0);
        assert!((bot - m_mid.max_scroll).abs() < 0.01);
    }

    #[test]
    fn tokenize_merges_segments_expands_tabs_and_respects_comments() {
        let mut bc = false;
        let segs = tokenize_line("\tlet x = 42; // hi", LangStyle::Slash, &mut bc);
        assert!(!bc);
        assert!(segs.iter().any(|s| s.col == 4 && s.kind == TokKind::Keyword));
        assert!(segs.iter().any(|s| s.kind == TokKind::Number));
        assert!(segs.iter().any(|s| s.kind == TokKind::Comment));

        let _ = tokenize_line("/* start", LangStyle::Slash, &mut bc);
        assert!(bc);
        let mid = tokenize_line("still comment", LangStyle::Slash, &mut bc);
        assert!(bc);
        assert!(mid.iter().all(|s| s.kind == TokKind::Comment));
        let _ = tokenize_line("done */ let y = 1;", LangStyle::Slash, &mut bc);
        assert!(!bc);
    }

    #[test]
    fn folds_hide_lines_and_large_files_sample() {
        let sample = (0..10).map(|i| format!("let v{i} = {i};")).collect::<Vec<_>>().join("\n");
        let folds = vec![EditorFoldRange::new(2, 5)];
        let m = build_minimap_model(&sample, "main.rs", &folds);
        // Fold (2, 5) keeps line 2 visible and hides lines 3, 4, 5 -> 7 visible lines.
        assert_eq!(m.total_visible_lines, 7);
        assert_eq!(m.line_to_visible_row[3], None);
        assert_eq!(m.line_to_visible_row[6], Some(3));

        let huge = (0..12_000).map(|_| "fn a() {}").collect::<Vec<_>>().join("\n");
        let mh = build_minimap_model(&huge, "huge.rs", &[]);
        assert_eq!(mh.total_visible_lines, 12_000);
        assert!(mh.rows.len() <= MAX_SAMPLED_LINES);
    }
}
