//! Drawing a row's paint on a canvas: background runs, text placed by
//! cell, decorations, and box drawing and block elements as shapes so they
//! join across cells and rows at any font and line height.

use nsh_core::canvas::{CanvasFont, CanvasOp, CanvasTextAlign, CanvasTextBaseline};
use nsh_core::prelude::*;

use crate::native::paint::{RowPaint, Rgb, UnderlineKind};

pub fn hsla(c: Rgb, alpha: f32) -> Hsla {
    let rgba: Rgba = nsh_core::color::rgb(((c.r as u32) << 16) | ((c.g as u32) << 8) | c.b as u32);
    let mut h: Hsla = rgba.into();
    h.a *= alpha;
    h
}

/// Whether `c` belongs to CJK / Kana / Hangul / fullwidth scripts that should
/// prefer the user-configured fallback font (e.g. Microsoft YaHei) in canvas rendering.
pub fn needs_fallback_font(c: char) -> bool {
    matches!(
        c as u32,
        0x2E80..=0x2EFF
            | 0x3000..=0x30FF
            | 0x3100..=0x312F
            | 0x3130..=0x318F
            | 0x3200..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE6F
            | 0xFF00..=0xFFEF
            | 0x20000..=0x3134F
    )
}

/// Font metrics a row is drawn with.
#[derive(Debug, Clone, PartialEq)]
pub struct Metrics {
    pub font: String,
    pub bold: String,
    pub italic: String,
    pub bold_italic: String,
    pub font_parsed: Option<CanvasFont>,
    pub bold_parsed: Option<CanvasFont>,
    pub italic_parsed: Option<CanvasFont>,
    pub bold_italic_parsed: Option<CanvasFont>,
    pub fb_font: Option<String>,
    pub fb_bold: Option<String>,
    pub fb_italic: Option<String>,
    pub fb_bold_italic: Option<String>,
    pub fb_font_parsed: Option<CanvasFont>,
    pub fb_bold_parsed: Option<CanvasFont>,
    pub fb_italic_parsed: Option<CanvasFont>,
    pub fb_bold_italic_parsed: Option<CanvasFont>,
    /// Full CSS comma-separated stack (primary + fallback + generic) for native `text(...)` overlays (IME).
    pub stack_family: String,
    pub cell_w: f32,
    /// The font's own advance per character; `cell_w` differs from it by
    /// the character spacing setting and by rounding to whole device pixels.
    pub advance: f32,
    pub line_h: f32,
    /// The baseline, from the row's top.
    pub baseline: f32,
    pub font_size: f32,
}

impl Metrics {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        font: String,
        bold: String,
        italic: String,
        bold_italic: String,
        cell_w: f32,
        advance: f32,
        line_h: f32,
        baseline: f32,
        font_size: f32,
    ) -> Self {
        let font_parsed = CanvasFont::parse(&font);
        let bold_parsed = CanvasFont::parse(&bold);
        let italic_parsed = CanvasFont::parse(&italic);
        let bold_italic_parsed = CanvasFont::parse(&bold_italic);
        let stack_family = font
            .split_once(' ')
            .map(|(_, f)| f.to_owned())
            .unwrap_or_default();
        Self {
            font,
            bold,
            italic,
            bold_italic,
            font_parsed,
            bold_parsed,
            italic_parsed,
            bold_italic_parsed,
            fb_font: None,
            fb_bold: None,
            fb_italic: None,
            fb_bold_italic: None,
            fb_font_parsed: None,
            fb_bold_parsed: None,
            fb_italic_parsed: None,
            fb_bold_italic_parsed: None,
            stack_family,
            cell_w,
            advance,
            line_h,
            baseline,
            font_size,
        }
    }

    pub fn with_fallback(
        mut self,
        fb_font: String,
        fb_bold: String,
        fb_italic: String,
        fb_bold_italic: String,
        stack_family: String,
    ) -> Self {
        self.fb_font_parsed = CanvasFont::parse(&fb_font);
        self.fb_bold_parsed = CanvasFont::parse(&fb_bold);
        self.fb_italic_parsed = CanvasFont::parse(&fb_italic);
        self.fb_bold_italic_parsed = CanvasFont::parse(&fb_bold_italic);
        self.fb_font = Some(fb_font);
        self.fb_bold = Some(fb_bold);
        self.fb_italic = Some(fb_italic);
        self.fb_bold_italic = Some(fb_bold_italic);
        self.stack_family = stack_family;
        self
    }

    pub fn with_stack_family(mut self, stack_family: String) -> Self {
        self.stack_family = stack_family;
        self
    }

    pub fn font_for(&self, bold: bool, italic: bool) -> &str {
        match (bold, italic) {
            (false, false) => &self.font,
            (true, false) => &self.bold,
            (false, true) => &self.italic,
            (true, true) => &self.bold_italic,
        }
    }

    pub fn font_for_text(&self, text: &str, bold: bool, italic: bool) -> &str {
        if self.fb_font.is_some() && text.chars().any(needs_fallback_font) {
            let chosen = match (bold, italic) {
                (false, false) => self.fb_font.as_deref(),
                (true, false) => self.fb_bold.as_deref(),
                (false, true) => self.fb_italic.as_deref(),
                (true, true) => self.fb_bold_italic.as_deref(),
            };
            if let Some(f) = chosen {
                return f;
            }
        }
        self.font_for(bold, italic)
    }

    pub fn parsed_font_for(&self, bold: bool, italic: bool) -> Option<&CanvasFont> {
        match (bold, italic) {
            (false, false) => self.font_parsed.as_ref(),
            (true, false) => self.bold_parsed.as_ref(),
            (false, true) => self.italic_parsed.as_ref(),
            (true, true) => self.bold_italic_parsed.as_ref(),
        }
    }

    pub fn parsed_fallback_font_for(&self, bold: bool, italic: bool) -> Option<&CanvasFont> {
        match (bold, italic) {
            (false, false) => self.fb_font_parsed.as_ref(),
            (true, false) => self.fb_bold_parsed.as_ref(),
            (false, true) => self.fb_italic_parsed.as_ref(),
            (true, true) => self.fb_bold_italic_parsed.as_ref(),
        }
    }
}

/// A painter that skips fill styles equal to the current one, and sets
/// fonts from parsed ones. What it draws is what the plain painter draws.
struct Pen {
    p: Painter,
    fill: Option<Hsla>,
}

impl Pen {
    fn with(&mut self, f: impl FnOnce(Painter) -> Painter) {
        self.p = f(std::mem::take(&mut self.p));
    }

    fn fill(&mut self, color: Hsla) {
        if self.fill != Some(color) {
            self.fill = Some(color);
            self.with(|p| p.fill_color(color));
        }
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.with(|p| p.fill_rect(px(x), px(y), px(w), px(h)));
    }

    /// Set a pre-parsed font without hitting a thread-local cache or parser.
    fn font(&mut self, parsed: Option<&CanvasFont>) {
        if let Some(f) = parsed {
            self.with(|p| p.op(CanvasOp::Font(f.clone())));
        }
    }
}

/// Marks that join the character before them instead of taking a cell:
/// combining diacritics, joiners and variation selectors.
fn zero_width(c: char) -> bool {
    matches!(c as u32,
        0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x0610..=0x061A | 0x064B..=0x065F
        | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x200B..=0x200F | 0x20D0..=0x20FF
        | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F | 0xE0100..=0xE01EF)
}

/// Maximum cumulative horizontal drift (in points) allowed inside one
/// `fill_text` chunk when `cell_w` differs from the font's own advance.
const MAX_RUN_DRIFT_PT: f32 = 0.35;

/// Counts grapheme clusters (a base char plus following zero-width marks).
fn cluster_count(text: &str) -> usize {
    let mut n = 0usize;
    for c in text.chars() {
        if n == 0 || !zero_width(c) {
            n += 1;
        }
    }
    n
}

/// Emits `text` starting at `start_col`, splitting into zero-allocation slices
/// only where cumulative cell-grid drift exceeds [`MAX_RUN_DRIFT_PT`].
fn draw_text_run(
    pen: &mut Pen,
    text: &str,
    start_col: u16,
    cells: u16,
    cw: f32,
    advance: f32,
    baseline: f32,
) {
    let drift = (cw - advance).abs();
    if cells <= 1
        || drift <= 0.01
        || drift * (cells.saturating_sub(1) as f32) <= MAX_RUN_DRIFT_PT
        || cluster_count(text) != cells as usize
    {
        pen.with(|p| p.fill_text(text, px(start_col as f32 * cw), px(baseline)));
        return;
    }
    let mut chunk_byte = 0usize;
    let mut chunk_cell = 0usize;
    let mut chunk_cells = 0usize;
    let mut total_cells = 0usize;
    for (idx, c) in text.char_indices() {
        if total_cells == 0 {
            total_cells = 1;
            chunk_cells = 1;
            continue;
        }
        if zero_width(c) {
            continue;
        }
        if (chunk_cells as f32) * drift > MAX_RUN_DRIFT_PT {
            let x = (start_col as usize + chunk_cell) as f32 * cw;
            pen.with(|p| p.fill_text(&text[chunk_byte..idx], px(x), px(baseline)));
            chunk_byte = idx;
            chunk_cell = total_cells;
            chunk_cells = 0;
        }
        total_cells += 1;
        chunk_cells += 1;
    }
    if chunk_byte < text.len() {
        let x = (start_col as usize + chunk_cell) as f32 * cw;
        pen.with(|p| p.fill_text(&text[chunk_byte..], px(x), px(baseline)));
    }
}

/// Draws `paint` with `m`.
pub fn draw(paint: &RowPaint, m: &Metrics) -> Painter {
    let mut pen = Pen { p: Painter::new(), fill: None };
    let (cw, lh) = (m.cell_w, m.line_h);
    // The last colour converted: runs and cells repeat colours.
    let mut last: Option<(Rgb, f32, Hsla)> = None;
    let mut color = |c: Rgb, a: f32| match last {
        Some((lc, la, h)) if lc == c && la == a => h,
        _ => {
            let h = hsla(c, a);
            last = Some((c, a, h));
            h
        }
    };
    for (col, n, c) in &paint.bgs {
        // Snap to whole points so neighbouring cells meet without seams.
        let x0 = (*col as f32 * cw).floor();
        let x1 = ((*col + *n) as f32 * cw).ceil();
        pen.fill(color(*c, 1.0));
        pen.rect(x0, 0.0, x1 - x0, lh);
    }
    pen.with(|p| p.text_baseline(CanvasTextBaseline::Alphabetic));
    let mut current_font = (false, false, false);
    let mut has_font = false;
    let mut current_align = None;
    for r in &paint.texts {
        let use_fb = r.centred
            && m.fb_font_parsed.is_some()
            && r.text.chars().any(needs_fallback_font);
        let font_key = (r.bold, r.italic, use_fb);
        if !has_font || font_key != current_font {
            let parsed = if use_fb {
                m.parsed_fallback_font_for(r.bold, r.italic)
                    .or_else(|| m.parsed_font_for(r.bold, r.italic))
            } else {
                m.parsed_font_for(r.bold, r.italic)
            };
            pen.font(parsed);
            current_font = font_key;
            has_font = true;
        }
        let align = if r.centred { CanvasTextAlign::Center } else { CanvasTextAlign::Left };
        if current_align != Some(align) {
            pen.with(|p| p.text_align(align));
            current_align = Some(align);
        }
        pen.fill(color(r.fg, r.alpha));
        if r.centred {
            let x = r.col as f32 * cw + r.cells as f32 * cw / 2.0;
            pen.with(|p| p.fill_text(&r.text, px(x), px(m.baseline)));
        } else {
            draw_text_run(&mut pen, &r.text, r.col, r.cells, cw, m.advance, m.baseline);
        }
    }
    let thin = (m.font_size / 12.0).max(1.0).round();
    for d in &paint.decorations {
        let x = d.col as f32 * cw;
        let w = d.cells as f32 * cw;
        let dc = color(d.color, 1.0);
        pen.fill(dc);
        match d.underline {
            None if d.overline => pen.rect(x, 1.0, w, thin),
            None => {
                let y = (m.baseline - m.font_size * 0.3).round();
                pen.rect(x, y, w, thin);
            }
            Some(kind) => {
                let y = (m.baseline + (lh - m.baseline) * 0.45).round().min(lh - thin);
                match kind {
                    UnderlineKind::Single => pen.rect(x, y, w, thin),
                    UnderlineKind::Double => {
                        pen.rect(x, y - thin, w, thin);
                        pen.rect(x, y + thin, w, thin);
                    }
                    UnderlineKind::Dotted => {
                        let mut xx = x;
                        while xx < x + w {
                            pen.rect(xx, y, thin, thin);
                            xx += thin * 2.0;
                        }
                    }
                    UnderlineKind::Dashed => {
                        let dash = (cw * 0.5).max(2.0);
                        let mut xx = x;
                        while xx < x + w {
                            pen.rect(xx, y, dash.min(x + w - xx), thin);
                            xx += dash * 2.0;
                        }
                    }
                    UnderlineKind::Curl => {
                        let amp = thin * 1.2;
                        let period = cw.max(4.0);
                        pen.with(|p| {
                            let mut path = p.begin_path().move_to(px(x), px(y));
                            let mut xx = x;
                            let mut up = true;
                            while xx < x + w {
                                let next = (xx + period / 2.0).min(x + w);
                                let cy = if up { y - amp * 2.0 } else { y + amp * 2.0 };
                                path = path.quadratic_curve_to(point(px((xx + next) / 2.0), px(cy)), point(px(next), px(y)));
                                xx = next;
                                up = !up;
                            }
                            path.stroke_color(dc).line_width(px(thin)).stroke()
                        });
                    }
                }
            }
        }
    }
    for b in &paint.boxes {
        let c = color(b.color, 1.0);
        draw_box(&mut pen, b.c, b.col as f32 * cw, cw, lh, c, thin);
    }
    pen.p
}

/// Line weights of a box-drawing character's four arms: up, right, down,
/// left. 1 light, 2 heavy, 3 double.
fn arms(c: char) -> Option<[u8; 4]> {
    Some(match c {
        '─' => [0, 1, 0, 1],
        '━' => [0, 2, 0, 2],
        '│' => [1, 0, 1, 0],
        '┃' => [2, 0, 2, 0],
        '┌' => [0, 1, 1, 0],
        '┍' => [0, 2, 1, 0],
        '┎' => [0, 1, 2, 0],
        '┏' => [0, 2, 2, 0],
        '┐' => [0, 0, 1, 1],
        '┑' => [0, 0, 1, 2],
        '┒' => [0, 0, 2, 1],
        '┓' => [0, 0, 2, 2],
        '└' => [1, 1, 0, 0],
        '┕' => [1, 2, 0, 0],
        '┖' => [2, 1, 0, 0],
        '┗' => [2, 2, 0, 0],
        '┘' => [1, 0, 0, 1],
        '┙' => [1, 0, 0, 2],
        '┚' => [2, 0, 0, 1],
        '┛' => [2, 0, 0, 2],
        '├' => [1, 1, 1, 0],
        '┝' => [1, 2, 1, 0],
        '┠' => [2, 1, 2, 0],
        '┣' => [2, 2, 2, 0],
        '┤' => [1, 0, 1, 1],
        '┥' => [1, 0, 1, 2],
        '┨' => [2, 0, 2, 1],
        '┫' => [2, 0, 2, 2],
        '┬' => [0, 1, 1, 1],
        '┯' => [0, 2, 1, 2],
        '┰' => [0, 1, 2, 1],
        '┳' => [0, 2, 2, 2],
        '┴' => [1, 1, 0, 1],
        '┷' => [1, 2, 0, 2],
        '┸' => [2, 1, 0, 1],
        '┻' => [2, 2, 0, 2],
        '┼' => [1, 1, 1, 1],
        '┿' => [1, 2, 1, 2],
        '╂' => [2, 1, 2, 1],
        '╋' => [2, 2, 2, 2],
        '╴' => [0, 0, 0, 1],
        '╵' => [1, 0, 0, 0],
        '╶' => [0, 1, 0, 0],
        '╷' => [0, 0, 1, 0],
        '╸' => [0, 0, 0, 2],
        '╹' => [2, 0, 0, 0],
        '╺' => [0, 2, 0, 0],
        '╻' => [0, 0, 2, 0],
        '╼' => [0, 2, 0, 1],
        '╽' => [1, 0, 2, 0],
        '╾' => [0, 1, 0, 2],
        '╿' => [2, 0, 1, 0],
        '═' => [0, 3, 0, 3],
        '║' => [3, 0, 3, 0],
        '╔' => [0, 3, 3, 0],
        '╗' => [0, 0, 3, 3],
        '╚' => [3, 3, 0, 0],
        '╝' => [3, 0, 0, 3],
        '╠' => [3, 3, 3, 0],
        '╣' => [3, 0, 3, 3],
        '╦' => [0, 3, 3, 3],
        '╩' => [3, 3, 0, 3],
        '╬' => [3, 3, 3, 3],
        '╒' => [0, 3, 1, 0],
        '╓' => [0, 1, 3, 0],
        '╕' => [0, 0, 1, 3],
        '╖' => [0, 0, 3, 1],
        '╘' => [1, 3, 0, 0],
        '╙' => [3, 1, 0, 0],
        '╛' => [1, 0, 0, 3],
        '╜' => [3, 0, 0, 1],
        '╞' => [1, 3, 1, 0],
        '╟' => [3, 1, 3, 0],
        '╡' => [1, 0, 1, 3],
        '╢' => [3, 0, 3, 1],
        '╤' => [0, 3, 1, 3],
        '╥' => [0, 1, 3, 1],
        '╧' => [1, 3, 0, 3],
        '╨' => [3, 1, 0, 1],
        '╪' => [1, 3, 1, 3],
        '╫' => [3, 1, 3, 1],
        _ => return None,
    })
}

fn draw_box(pen: &mut Pen, c: char, x: f32, cw: f32, lh: f32, color: Hsla, thin: f32) {
    pen.fill(color);
    let r = |pen: &mut Pen, x0: f32, y0: f32, w: f32, h: f32| pen.rect(x0, y0, w.max(0.0), h.max(0.0));
    // Block elements.
    let full = |pen: &mut Pen, fx0: f32, fy0: f32, fx1: f32, fy1: f32| {
        let x0 = (x + cw * fx0).floor();
        let x1 = (x + cw * fx1).ceil();
        let y0 = (lh * fy0).floor();
        let y1 = (lh * fy1).ceil();
        pen.rect(x0, y0, x1 - x0, y1 - y0)
    };
    if crate::native::paint::is_powerline(c) {
        return draw_powerline(pen, c, x, cw, lh, color, thin);
    }
    match c {
        '▀' => return full(pen, 0.0, 0.0, 1.0, 0.5),
        '▁' => return full(pen, 0.0, 7.0 / 8.0, 1.0, 1.0),
        '▂' => return full(pen, 0.0, 6.0 / 8.0, 1.0, 1.0),
        '▃' => return full(pen, 0.0, 5.0 / 8.0, 1.0, 1.0),
        '▄' => return full(pen, 0.0, 0.5, 1.0, 1.0),
        '▅' => return full(pen, 0.0, 3.0 / 8.0, 1.0, 1.0),
        '▆' => return full(pen, 0.0, 2.0 / 8.0, 1.0, 1.0),
        '▇' => return full(pen, 0.0, 1.0 / 8.0, 1.0, 1.0),
        '█' => return full(pen, 0.0, 0.0, 1.0, 1.0),
        '▉' => return full(pen, 0.0, 0.0, 7.0 / 8.0, 1.0),
        '▊' => return full(pen, 0.0, 0.0, 6.0 / 8.0, 1.0),
        '▋' => return full(pen, 0.0, 0.0, 5.0 / 8.0, 1.0),
        '▌' => return full(pen, 0.0, 0.0, 0.5, 1.0),
        '▍' => return full(pen, 0.0, 0.0, 3.0 / 8.0, 1.0),
        '▎' => return full(pen, 0.0, 0.0, 2.0 / 8.0, 1.0),
        '▏' => return full(pen, 0.0, 0.0, 1.0 / 8.0, 1.0),
        '▐' => return full(pen, 0.5, 0.0, 1.0, 1.0),
        '▔' => return full(pen, 0.0, 0.0, 1.0, 1.0 / 8.0),
        '▕' => return full(pen, 7.0 / 8.0, 0.0, 1.0, 1.0),
        '░' | '▒' | '▓' => {
            let a = match c {
                '░' => 0.25,
                '▒' => 0.5,
                _ => 0.75,
            };
            let mut faded = color;
            faded.a *= a;
            pen.fill(faded);
            return pen.rect(x, 0.0, cw, lh);
        }
        '▖' | '▗' | '▘' | '▙' | '▚' | '▛' | '▜' | '▝' | '▞' | '▟' => {
            // Quadrants: upper-left, upper-right, lower-left, lower-right.
            let q: [bool; 4] = match c {
                '▖' => [false, false, true, false],
                '▗' => [false, false, false, true],
                '▘' => [true, false, false, false],
                '▙' => [true, false, true, true],
                '▚' => [true, false, false, true],
                '▛' => [true, true, true, false],
                '▜' => [true, true, false, true],
                '▝' => [false, true, false, false],
                '▞' => [false, true, true, false],
                _ => [false, true, true, true],
            };
            for (i, on) in q.iter().enumerate() {
                if *on {
                    let (fx, fy) = ((i % 2) as f32 * 0.5, (i / 2) as f32 * 0.5);
                    full(pen, fx, fy, fx + 0.5, fy + 0.5);
                }
            }
            return;
        }
        _ => {}
    }
    // Rounded corners: two arms meeting in an arc.
    if matches!(c, '╭' | '╮' | '╯' | '╰') {
        let cx = (x + cw / 2.0).floor() + thin / 2.0;
        let cy = (lh / 2.0).floor() + thin / 2.0;
        let rad = (cw / 2.0).min(lh / 2.0);
        let (ex, ey) = match c {
            '╭' => (x + cw, lh),
            '╮' => (x, lh),
            '╯' => (x, 0.0),
            _ => (x + cw, 0.0),
        };
        // From the vertical edge to the centre, around, to the horizontal edge.
        let sx = if ex > cx { 1.0 } else { -1.0 };
        let sy = if ey > cy { 1.0 } else { -1.0 };
        return pen.with(|p| {
            p.begin_path()
                .move_to(px(cx), px(ey))
                .line_to(px(cx), px(cy + sy * rad))
                .quadratic_curve_to(point(px(cx), px(cy)), point(px(cx + sx * rad), px(cy)))
                .line_to(px(ex), px(cy))
                .stroke_color(color)
                .line_width(px(thin))
                .stroke()
        });
    }
    let Some([up, right, down, left]) = arms(c) else {
        // Dashed and diagonal lines: the font's glyph.
        let mut s = [0u8; 4];
        let s = c.encode_utf8(&mut s);
        return pen.with(|p| p.text_align(CanvasTextAlign::Center).fill_text(s, px(x + cw / 2.0), px(lh * 0.75)));
    };
    let heavy = thin * 2.0;
    let w = |k: u8| if k == 2 { heavy } else { thin };
    let cx = (x + cw / 2.0).floor();
    let cy = (lh / 2.0).floor();
    let gap = thin * 2.0; // between the strokes of a double line
    // Horizontal arms.
    for (k, from, to) in [(left, x, cx + w(up.max(down)).max(thin)), (right, cx, x + cw)] {
        if k == 0 {
            continue;
        }
        if k == 3 {
            r(pen, from, cy - gap / 2.0 - thin / 2.0, to - from, thin);
            r(pen, from, cy + gap / 2.0 - thin / 2.0 + thin / 2.0, to - from, thin);
        } else {
            let t = w(k);
            r(pen, from, cy - (t / 2.0).floor(), to - from, t);
        }
    }
    for (k, from, to) in [(up, 0.0, cy + w(left.max(right)).max(thin)), (down, cy, lh)] {
        if k == 0 {
            continue;
        }
        if k == 3 {
            r(pen, cx - gap / 2.0 - thin / 2.0, from, thin, to - from);
            r(pen, cx + gap / 2.0, from, thin, to - from);
        } else {
            let t = w(k);
            r(pen, cx - (t / 2.0).floor(), from, t, to - from);
        }
    }
}

/// A Powerline separator filling its cell: from the left edge to the
/// right one and from the row's top to its bottom, so it meets the
/// segments' backgrounds on both sides without a seam.
fn draw_powerline(pen: &mut Pen, c: char, x: f32, cw: f32, lh: f32, color: Hsla, thin: f32) {
    // Snapped as the backgrounds are, so the edges meet them exactly.
    let (l, r, mid) = (x.floor(), (x + cw).ceil(), lh / 2.0);
    let cw = r - l;
    // A half circle is drawn as a half ellipse: two quarter curves.
    let k = 0.5523;
    pen.with(|p| {
        let p = p.begin_path();
        match c {
            // Solid arrows.
            '\u{E0B0}' => p.move_to(px(l), px(0.0)).line_to(px(r), px(mid)).line_to(px(l), px(lh)).close_path().fill_color(color).fill(),
            '\u{E0B2}' => p.move_to(px(r), px(0.0)).line_to(px(l), px(mid)).line_to(px(r), px(lh)).close_path().fill_color(color).fill(),
            // Thin arrows.
            '\u{E0B1}' => p.move_to(px(l), px(0.0)).line_to(px(r - thin / 2.0), px(mid)).line_to(px(l), px(lh)).stroke_color(color).line_width(px(thin)).stroke(),
            '\u{E0B3}' => p.move_to(px(r), px(0.0)).line_to(px(l + thin / 2.0), px(mid)).line_to(px(r), px(lh)).stroke_color(color).line_width(px(thin)).stroke(),
            // Half circles, solid and outlined.
            '\u{E0B4}' | '\u{E0B5}' => {
                let p = p
                    .move_to(px(l), px(0.0))
                    .bezier_curve_to(point(px(l + cw * k), px(0.0)), point(px(r), px(mid - mid * k)), point(px(r), px(mid)))
                    .bezier_curve_to(point(px(r), px(mid + mid * k)), point(px(l + cw * k), px(lh)), point(px(l), px(lh)));
                if c == '\u{E0B4}' { p.close_path().fill_color(color).fill() } else { p.stroke_color(color).line_width(px(thin)).stroke() }
            }
            '\u{E0B6}' | '\u{E0B7}' => {
                let p = p
                    .move_to(px(r), px(0.0))
                    .bezier_curve_to(point(px(r - cw * k), px(0.0)), point(px(l), px(mid - mid * k)), point(px(l), px(mid)))
                    .bezier_curve_to(point(px(l), px(mid + mid * k)), point(px(r - cw * k), px(lh)), point(px(r), px(lh)));
                if c == '\u{E0B6}' { p.close_path().fill_color(color).fill() } else { p.stroke_color(color).line_width(px(thin)).stroke() }
            }
            // Solid triangles, named by the corner they fill.
            '\u{E0B8}' => p.move_to(px(l), px(0.0)).line_to(px(r), px(lh)).line_to(px(l), px(lh)).close_path().fill_color(color).fill(),
            '\u{E0BA}' => p.move_to(px(r), px(0.0)).line_to(px(r), px(lh)).line_to(px(l), px(lh)).close_path().fill_color(color).fill(),
            '\u{E0BC}' => p.move_to(px(l), px(0.0)).line_to(px(r), px(0.0)).line_to(px(l), px(lh)).close_path().fill_color(color).fill(),
            _ => p.move_to(px(l), px(0.0)).line_to(px(r), px(0.0)).line_to(px(r), px(lh)).close_path().fill_color(color).fill(),
        }
    });
    // The path set its own fill: the pen's cached one is stale.
    pen.fill = None;
}

#[cfg(test)]
#[path = "draw_reference.rs"]
pub(crate) mod reference;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::paint::{BoxGlyph, Decoration, TextRun};

    /// Replays a drawing's state changes and lists what it paints, each
    /// with the fill, font and alignment it is painted with: two drawings
    /// that list alike paint alike.
    fn painted(p: Painter) -> Vec<String> {
        let mut fill = String::new();
        let mut font = String::new();
        let mut align = String::new();
        let mut out = Vec::new();
        for op in p.finish().ops {
            match op {
                CanvasOp::FillStyle(paint) => fill = format!("{paint:?}"),
                CanvasOp::Font(f) => font = format!("{f:?}"),
                CanvasOp::TextAlign(a) => align = format!("{a:?}"),
                CanvasOp::FillRect(_) => out.push(format!("{op:?} fill={fill}")),
                CanvasOp::FillText { .. } => out.push(format!("{op:?} fill={fill} font={font} align={align}")),
                other => out.push(format!("{other:?}")),
            }
        }
        out
    }

    fn metrics() -> Metrics {
        Metrics::new(
            "14px monospace".into(),
            "bold 14px monospace".into(),
            "italic 14px monospace".into(),
            "italic bold 14px monospace".into(),
            8.4,
            8.4,
            18.0,
            14.0,
            14.0,
        )
    }

    #[test]
    fn draws_what_the_reference_draws() {
        let red = Rgb { r: 200, g: 10, b: 10 };
        let blue = Rgb { r: 10, g: 10, b: 200 };
        let run = |col, text: &str, fg, bold, italic, centred, alpha| TextRun {
            col,
            cells: if centred { 2 } else { text.len() as u16 },
            text: text.into(),
            fg,
            bold,
            italic,
            centred,
            alpha,
        };
        let mut paint = RowPaint {
            cols: 120,
            bgs: vec![(0, 3, red), (3, 2, red), (8, 4, blue)],
            texts: vec![
                run(0, "abc", red, false, false, false, 1.0),
                run(4, "def", red, false, false, false, 1.0),
                run(8, "bold", blue, true, false, false, 1.0),
                run(13, "中", blue, true, false, true, 1.0),
                run(16, "it", blue, false, true, false, 0.66),
                run(19, "bi", red, true, true, false, 1.0),
            ],
            decorations: [
                Some(UnderlineKind::Single),
                Some(UnderlineKind::Double),
                Some(UnderlineKind::Curl),
                Some(UnderlineKind::Dotted),
                Some(UnderlineKind::Dashed),
                None,
            ]
            .into_iter()
            .enumerate()
            .map(|(i, u)| Decoration { col: i as u16 * 3, cells: 3, color: if i % 2 == 0 { red } else { blue }, underline: u, overline: false })
            .chain([Decoration { col: 30, cells: 2, color: blue, underline: None, overline: true }])
            .collect(),
            boxes: Vec::new(),
        };
        let glyphs: Vec<char> = (0x2500u32..=0x259F).filter_map(char::from_u32).collect();
        paint.boxes = glyphs
            .iter()
            .enumerate()
            .map(|(i, &c)| BoxGlyph { col: 40 + (i % 80) as u16, c, color: if i % 7 < 4 { red } else { blue } })
            .collect();
        let m = metrics();
        let new = painted(draw(&paint, &m));
        let old = painted(reference::draw(&paint, &m));
        assert_eq!(new, old);
        // Fewer operations for the same picture.
        assert!(draw(&paint, &m).finish().ops.len() < reference::draw(&paint, &m).finish().ops.len());
    }

    #[test]
    fn character_spacing_puts_each_character_on_its_cell() {
        use nsh_core::canvas::Num;
        let fg = Rgb { r: 200, g: 200, b: 200 };
        let paint = RowPaint {
            cols: 20,
            bgs: Vec::new(),
            texts: vec![TextRun { col: 2, cells: 3, text: "ae\u{301}b".into(), fg, bold: false, italic: false, centred: false, alpha: 1.0 }],
            decorations: Vec::new(),
            boxes: Vec::new(),
        };
        let texts = |m: &Metrics| -> Vec<(String, f32)> {
            draw(&paint, m)
                .finish()
                .ops
                .into_iter()
                .filter_map(|op| match op {
                    CanvasOp::FillText { text, x: Num::Const(x), .. } => Some((text.to_string(), x)),
                    _ => None,
                })
                .collect()
        };
        // At the font's own advance the run is drawn whole.
        assert_eq!(texts(&metrics()), vec![("ae\u{301}b".to_string(), 2.0 * 8.4)]);
        // Wider cells: one draw per cell, the accent kept with its letter.
        let wide = Metrics { cell_w: 9.0, ..metrics() };
        assert_eq!(texts(&wide), vec![("a".to_string(), 18.0), ("e\u{301}".to_string(), 27.0), ("b".to_string(), 36.0)]);
        // A run whose characters do not match its cells stays whole.
        assert_eq!(cluster_count("abc"), 3);
        assert_ne!(cluster_count("abc"), 2);
        // Small drift across a long run splits into multi-cell chunks rather than 1 char each.
        let slight = Metrics { cell_w: 8.52, ..metrics() }; // drift 0.12 -> 3 cells (0.36 > 0.35)
        let long_paint = RowPaint {
            cols: 20,
            bgs: Vec::new(),
            texts: vec![TextRun { col: 0, cells: 8, text: "abcdefgh".into(), fg, bold: false, italic: false, centred: false, alpha: 1.0 }],
            decorations: Vec::new(),
            boxes: Vec::new(),
        };
        let chunks = draw(&long_paint, &slight)
            .finish()
            .ops
            .into_iter()
            .filter_map(|op| match op {
                CanvasOp::FillText { text, .. } => Some(text.to_string()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(chunks, vec!["abc", "def", "gh"]);
    }

    #[test]
    fn fallback_font_applies_to_cjk_only_and_leaves_ascii_on_primary() {
        assert!(!needs_fallback_font('A'));
        assert!(!needs_fallback_font('0'));
        assert!(needs_fallback_font('中'));
        assert!(needs_fallback_font('，'));
        assert!(needs_fallback_font('あ'));

        let m = Metrics::new(
            "13px Cascadia Mono".into(),
            "600 13px Cascadia Mono".into(),
            "italic 13px Cascadia Mono".into(),
            "italic 600 13px Cascadia Mono".into(),
            8.0,
            8.0,
            20.0,
            15.0,
            13.0,
        )
        .with_fallback(
            "13px Microsoft YaHei".into(),
            "600 13px Microsoft YaHei".into(),
            "italic 13px Microsoft YaHei".into(),
            "italic 600 13px Microsoft YaHei".into(),
            "Cascadia Mono, Microsoft YaHei, monospace".into(),
        );
        assert_eq!(m.font_for_text("hello", false, false), "13px Cascadia Mono");
        assert_eq!(m.font_for_text("你好", false, false), "13px Microsoft YaHei");
        assert_eq!(m.font_for_text("中", true, false), "600 13px Microsoft YaHei");
        assert_eq!(m.stack_family, "Cascadia Mono, Microsoft YaHei, monospace");

        let paint = RowPaint {
            cols: 12,
            bgs: Vec::new(),
            texts: vec![
                TextRun { col: 0, cells: 2, text: "hi".into(), fg: Rgb { r: 220, g: 220, b: 220 }, bold: false, italic: false, centred: false, alpha: 1.0 },
                TextRun { col: 3, cells: 2, text: "中".into(), fg: Rgb { r: 220, g: 220, b: 220 }, bold: false, italic: false, centred: true, alpha: 1.0 },
            ],
            decorations: Vec::new(),
            boxes: Vec::new(),
        };
        let fonts: Vec<Option<String>> = draw(&paint, &m)
            .finish()
            .ops
            .into_iter()
            .filter_map(|op| match op {
                CanvasOp::Font(f) => Some(f.family.map(|s| s.to_string())),
                _ => None,
            })
            .collect();
        assert_eq!(
            fonts,
            vec![
                Some("Cascadia Mono".to_owned()),
                Some("Microsoft YaHei".to_owned()),
            ]
        );
    }
}
