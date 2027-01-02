//! Multi-session live terminal component (YardTerminal) backed by libghostty-vt 1.1.0
//! and herdr-core (hc connect), ported directly into the pure-Rust Neo Yard app.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use nsh_base::input;
use nsh_core::JsonValue;
use nsh_core::animation::{Easing, Keyframe, KeyframeTiming, StepPosition};
use nsh_core::keymap::Modifiers;
use nsh_core::canvas::{CanvasTextAlign, CanvasTextBaseline};
use nsh_core::prelude::*;
use yard_vt::ghostty_vt::key::{self as gkey, Mods};
use yard_vt::ghostty_vt::mouse;
use yard_vt::ghostty_vt::paste;
use yard_vt::ghostty_vt::selection::FormatOptions;
use yard_vt::ghostty_vt::selection::gesture::{
    DragEvent, Gesture, Geometry as GestureGeometry, PressEvent as GPress, ReleaseEvent,
};
use yard_vt::ghostty_vt::terminal::{Mode, Point as GPoint, PointCoordinate};

use crate::native::draw::{self, Metrics};
use crate::native::keys::{self, Binding, MouseGeometry};
use crate::native::paint::Theme;
use crate::native::store::{LiveTerm, RowSlot, hc_hub};
use crate::ui::tokens::{
    SCROLL_PIXELS_PER_LINE, SCROLL_SPRING_LONGEST_SECS, SCROLL_SPRING_OMEGA,
    SCROLL_SPRING_SETTLE_PX,
};

#[derive(Clone, PartialEq, Props)]
pub struct YardTerminalProps {
    /// Stable session key inside `HcHub`'s terminal pool.
    pub session_id: Prop<SharedString>,
    /// Existing `herdr-core` terminal address (e.g. `"t4t"` or `"remote-host/t16"`) to attach without killing on close.
    pub address: Prop<Option<SharedString>>,
    /// Remote `herdr-core` machine name (for spawning a new shell on another host).
    pub on_host: Prop<Option<SharedString>>,
    /// Automatically connect/attach on mount (default `true`).
    #[prop(default = true)]
    pub auto_connect: Prop<bool>,
    /// Working directory when spawning a new shell session.
    pub cwd: Prop<Option<SharedString>>,
    /// Font family override (primary family name or CSS list). Defaults to platform monospace (`Cascadia Mono`, `SF Mono`, ...).
    pub font_family: Prop<Option<SharedString>>,
    /// Fallback font family for CJK / wide characters (e.g. `Microsoft YaHei`).
    pub fallback_font_family: Prop<Option<SharedString>>,
    /// Font size in logical points (default 13.0).
    #[prop(default = 13.0)]
    pub font_size: Prop<f64>,
    /// Line height multiplier (default 1.5).
    #[prop(default = 1.5)]
    pub line_height: Prop<f64>,
    /// Normal text font weight (default 400).
    #[prop(default = 400.0)]
    pub font_weight: Prop<f64>,
    /// Optional theme overrides (`{ foreground, background, cursor, ansi, ... }`).
    pub theme: Prop<JsonValue>,
    /// Encode keys with `libghostty-vt 1.1.0` `win32-input-mode` (default `false`).
    #[prop(default = false)]
    pub win32_input: Prop<bool>,
    /// Smoothly glide discrete mouse-wheel and page scrollback jumps (default `true`).
    #[prop(default = true)]
    pub smooth_scroll: Prop<bool>,
    /// Spring response duration in ms for cursor gliding (`0` disables; default `100.0`).
    #[prop(default = 100.0)]
    pub cursor_glide_ms: Prop<f64>,
    /// Blink the cursor while focused and idle (solid while typing; default `true`).
    #[prop(default = true)]
    pub cursor_blink: Prop<bool>,
    /// Render rounded corners on block/bar/underline cursors (default `true`).
    #[prop(default = true)]
    pub cursor_rounded: Prop<bool>,
    /// Accessibility label.
    pub accessibility_label: Prop<Option<SharedString>>,
}

/// Events emitted by [`YardTerminal`].
#[derive(Clone, Debug, PartialEq, Event)]
pub enum YardTerminalEvent {
    /// Emitted when text is submitted by the hidden IME input (for diagnostics).
    #[args(text)]
    Input(String),
    /// Emitted when selected text is copied to the clipboard.
    #[args(text)]
    Copy(SharedString),
    /// Emitted when a link (`https://...`, `hc:<addr>`, or `file:<path[:line[:col]]>`) is clicked.
    #[args(url)]
    OpenLink(SharedString),
}

fn default_family() -> &'static str {
    crate::ui::tokens::default_mono_family()
}

const SCROLLBAR_HIT_WIDTH: f32 = 14.0;
const SCROLLBAR_MIN_THUMB_PX: f32 = 24.0;
const SCROLLBAR_TRACK_INSET_Y: f32 = 4.0;

/// Normalized initial kinematics for a glide segment (`velocity / distance`, `accel / distance`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct RelMotion {
    rate: f32,
    accel: f32,
}

/// Evaluates a 3-stage critically damped lag `left(t) = (1 + bt + ct^2) * exp(-ωt)`
/// at `t` seconds, returning `(remaining_fraction, next_rel_motion)`.
fn critical_lag_step(motion: RelMotion, t: f32) -> (f32, RelMotion) {
    let w = SCROLL_SPRING_OMEGA;
    let b = w - motion.rate;
    let c = 0.5 * (w * w - 2.0 * w * motion.rate - motion.accel);
    let decay = (-w * t).exp();
    let p = 1.0 + (b + c * t) * t;
    let dp = b + 2.0 * c * t;
    let left = p * decay;
    let d_left = (dp - w * p) * decay;
    let dd_left = (2.0 * c - 2.0 * w * dp + w * w * p) * decay;
    (
        left,
        RelMotion {
            rate: -d_left,
            accel: -dd_left,
        },
    )
}

/// Computes how long (seconds) a glide of `distance_rows` takes to settle within `settle_rows`.
fn critical_lag_duration(distance_rows: f32, motion: RelMotion, settle_rows: f32) -> f32 {
    let dist = distance_rows.abs();
    if dist <= settle_rows {
        return 0.0;
    }
    let close = |t: f32| critical_lag_step(motion, t).0 * dist <= settle_rows;
    if close(0.0) {
        return 0.0;
    }
    if !close(SCROLL_SPRING_LONGEST_SECS) {
        return SCROLL_SPRING_LONGEST_SECS;
    }
    let (mut lo, mut hi) = (0.0f32, SCROLL_SPRING_LONGEST_SECS);
    for _ in 0..24 {
        let mid = 0.5 * (lo + hi);
        if close(mid) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    hi
}

/// Converts discrete wheel lines into terminal scrollback rows matching `SCROLL_PIXELS_PER_LINE`.
fn wheel_lines_to_rows(lines_y: f32, line_h: f32) -> f32 {
    -lines_y * (SCROLL_PIXELS_PER_LINE / line_h.max(1.0))
}

/// Pure analytic state for a single active 3-stage critically damped wheel glide (in rows).
#[derive(Clone, Copy, Debug)]
struct GlideSegment {
    from: f32,
    to: f32,
    start: Instant,
    duration: f32,
    motion: RelMotion,
}

impl GlideSegment {
    fn new(from: f32, to: f32, vel: f32, accel: f32, start: Instant, settle_rows: f32) -> Self {
        let dist = to - from;
        let motion = if dist.abs() > f32::EPSILON && vel * dist > 0.0 {
            RelMotion {
                rate: vel / dist,
                accel: accel / dist,
            }
        } else {
            RelMotion::default()
        };
        let duration = critical_lag_duration(dist, motion, settle_rows);
        Self {
            from,
            to,
            start,
            duration,
            motion,
        }
    }

    /// Returns `(pos_rows, vel_rows_per_s, accel_rows_per_s2, finished)` at `now`.
    fn sample(&self, now: Instant) -> (f32, f32, f32, bool) {
        let t = now.saturating_duration_since(self.start).as_secs_f32();
        if t >= self.duration || self.duration <= 0.0 {
            return (self.to, 0.0, 0.0, true);
        }
        let dist = self.to - self.from;
        let (left, m) = critical_lag_step(self.motion, t);
        if left <= 0.0 {
            return (self.to, 0.0, 0.0, true);
        }
        let progress = (1.0 - left).clamp(0.0, 1.0);
        (
            self.from + dist * progress,
            m.rate * dist,
            m.accel * dist,
            false,
        )
    }

    /// Computes the next glide segment after adding `delta_rows` at `now`, keeping
    /// unconsumed travel and momentum on same-direction ticks and dropping them on reversal.
    fn retarget(
        current: Option<&Self>,
        painted_pos: f32,
        delta_rows: f32,
        max_rows: f32,
        now: Instant,
        settle_rows: f32,
    ) -> Option<Self> {
        let (from, to, vel, accel) = match current {
            Some(seg) => {
                let travel = seg.to - seg.from;
                let reversing = travel * delta_rows < 0.0;
                if reversing {
                    let next_to = (painted_pos + delta_rows).clamp(0.0, max_rows);
                    (painted_pos, next_to, 0.0, 0.0)
                } else {
                    let next_to = (seg.to + delta_rows).clamp(0.0, max_rows);
                    let (est_pos, est_vel, est_accel, done) = seg.sample(now);
                    let lo = painted_pos.min(next_to);
                    let hi = painted_pos.max(next_to);
                    let start_pos = est_pos.clamp(lo, hi);
                    let (v, a) = if !done && est_vel * (next_to - start_pos) > 0.0 {
                        (est_vel, est_accel)
                    } else {
                        (0.0, 0.0)
                    };
                    (start_pos, next_to, v, a)
                }
            }
            None => {
                let next_to = (painted_pos + delta_rows).clamp(0.0, max_rows);
                (painted_pos, next_to, 0.0, 0.0)
            }
        };
        if (to - from).abs() <= settle_rows {
            return None;
        }
        Some(Self::new(from, to, vel, accel, now, settle_rows))
    }
}

fn mods_of(m: &Modifiers) -> Mods {
    let mut out = Mods::empty();
    if m.shift {
        out |= Mods::SHIFT;
    }
    if m.alt {
        out |= Mods::ALT;
    }
    if m.ctrl {
        out |= Mods::CTRL;
    }
    if m.cmd {
        out |= Mods::SUPER;
    }
    out
}

/// Scrollbar thumb `(top_px, height_px)` inside a terminal view of height `view_h`.
fn scrollbar_thumb(offset: usize, history: usize, rows: usize, view_h: f32) -> Option<(f32, f32)> {
    if history == 0 || view_h <= SCROLLBAR_TRACK_INSET_Y * 2.0 + 1.0 {
        return None;
    }
    let track_h = view_h - SCROLLBAR_TRACK_INSET_Y * 2.0;
    let total = (history + rows.max(1)) as f32;
    let thumb_h = ((rows.max(1) as f32 / total) * track_h)
        .max(SCROLLBAR_MIN_THUMB_PX.min(track_h))
        .min(track_h);
    let travel = (track_h - thumb_h).max(0.0);
    let progress = (history.saturating_sub(offset.min(history))) as f32 / history as f32;
    let top = SCROLLBAR_TRACK_INSET_Y + progress * travel;
    Some((top, thumb_h))
}

/// Target scrollback top row (`0` = top of history, `history` = live bottom) for
/// a dragged thumb whose top edge is at `thumb_top_px`.
fn scrollbar_row_for_top(thumb_top_px: f32, thumb_h: f32, history: usize, view_h: f32) -> usize {
    if history == 0 {
        return 0;
    }
    let track_h = (view_h - SCROLLBAR_TRACK_INSET_Y * 2.0).max(1.0);
    let travel = (track_h - thumb_h).max(0.0);
    if travel <= 0.0 {
        return history;
    }
    let progress = ((thumb_top_px - SCROLLBAR_TRACK_INSET_Y) / travel).clamp(0.0, 1.0);
    (progress * history as f32).round() as usize
}

/// Sub-line + 3-stage critically damped discrete wheel smooth scroller (0% idle CPU).
struct SmoothScroll {
    term: Rc<LiveTerm>,
    metrics: Memo<Metrics>,
    sub_y: Signal<f32>,
    /// Current painted position in rows from the live bottom (`0.0` = bottom).
    pos: Cell<f32>,
    /// Active glide segment (`None` when settled or idle).
    glide: Cell<Option<GlideSegment>>,
    /// Active animation generation (incrementing cancels any previous loop).
    anim_gen: Cell<u64>,
    /// True strictly while a `next_frame()` glide loop for `anim_gen` is running.
    animating: Cell<bool>,
    /// Latest scrollbar-drag target row waiting for the next frame flush.
    pending_drag_row: Cell<Option<usize>>,
    drag_flush_pending: Cell<bool>,
    /// Remainder accumulator for TUI mouse-wheel / alt-screen arrow reporting.
    report_acc: Cell<f32>,
}

impl SmoothScroll {
    fn new(term: Rc<LiveTerm>, metrics: Memo<Metrics>) -> Rc<Self> {
        Rc::new(Self {
            term,
            metrics,
            sub_y: signal(0.0),
            pos: Cell::new(0.0),
            glide: Cell::new(None),
            anim_gen: Cell::new(0),
            animating: Cell::new(false),
            pending_drag_row: Cell::new(None),
            drag_flush_pending: Cell::new(false),
            report_acc: Cell::new(0.0),
        })
    }

    fn settle_rows(&self) -> f32 {
        SCROLL_SPRING_SETTLE_PX / self.metrics.get_untracked().line_h.max(1.0)
    }

    fn apply_pos(&self, pos: f32, history: usize) {
        let clamped = pos.clamp(0.0, history as f32);
        self.pos.set(clamped);
        let whole = clamped.round().clamp(0.0, history as f32) as usize;
        let frac = clamped - whole as f32;
        let lh = self.metrics.get_untracked().line_h.max(1.0);
        let sub = frac * lh;
        batch(|| {
            if (self.sub_y.get_untracked() - sub).abs() > 0.01 {
                self.sub_y.set(sub);
            }
            if self.term.scroll_to_offset(whole) {
                self.term.sync_frame(false);
            }
        });
    }

    fn apply_settled(&self, target: f32, history: usize) {
        let clamped = target.clamp(0.0, history as f32);
        self.pos.set(clamped);
        let settled_off = clamped.round().clamp(0.0, history as f32) as usize;
        let settled_frac = clamped - settled_off as f32;
        let lh = self.metrics.get_untracked().line_h.max(1.0);
        let sub = if (settled_frac * lh).abs() < SCROLL_SPRING_SETTLE_PX {
            0.0
        } else {
            settled_frac * lh
        };
        batch(|| {
            if (self.sub_y.get_untracked() - sub).abs() > 0.01
                || (sub == 0.0 && self.sub_y.get_untracked() != 0.0)
            {
                self.sub_y.set(sub);
            }
            if self.term.scroll_to_offset(settled_off) {
                self.term.sync_frame(false);
            }
        });
    }

    fn cancel_anim(&self) {
        self.anim_gen.set(self.anim_gen.get().wrapping_add(1));
        self.animating.set(false);
        self.glide.set(None);
    }

    fn cancel_to_bottom(&self) {
        self.cancel_anim();
        self.pos.set(0.0);
        self.report_acc.set(0.0);
        batch(|| {
            if self.sub_y.get_untracked() != 0.0 {
                self.sub_y.set(0.0);
            }
            if self.term.scroll_to_offset(0) {
                self.term.sync_frame(false);
            }
        });
    }

    fn jump_to_row(&self, row: usize) {
        self.cancel_anim();
        self.pending_drag_row.set(None);
        let history = self.term.emu.borrow().history();
        let clamped_row = row.min(history);
        let off = history.saturating_sub(clamped_row) as f32;
        self.pos.set(off);
        if self.sub_y.get_untracked() != 0.0 {
            self.sub_y.set(0.0);
        }
        self.term.scroll_to_row_sync(clamped_row);
    }

    fn schedule_drag_row(self: &Rc<Self>, row: usize) {
        self.cancel_anim();
        self.pending_drag_row.set(Some(row));
        if self.drag_flush_pending.replace(true) {
            return;
        }
        let me = Rc::clone(self);
        spawn(async move {
            next_frame().await;
            me.drag_flush_pending.set(false);
            if let Some(target_row) = me.pending_drag_row.take() {
                me.jump_to_row(target_row);
            }
        });
    }

    fn flush_drag_row(&self) {
        if let Some(target_row) = self.pending_drag_row.take() {
            self.jump_to_row(target_row);
        }
    }

    /// Scroll by `delta_from_bottom` rows (positive = up into older history).
    /// When `animate` is true and `reduce_motion()` is off, glides with a 3-stage
    /// critically damped spring on `next_frame()`.
    fn scroll_by(self: &Rc<Self>, delta_from_bottom: f32, animate: bool) {
        let (history, actual_off) = {
            let emu = self.term.emu.borrow();
            (emu.history(), emu.display_offset())
        };
        if history == 0 {
            self.cancel_to_bottom();
            return;
        }
        let max_rows = history as f32;
        // Keep in sync if external output or reset changed `display_offset`.
        if (self.pos.get() - actual_off as f32).abs() > 1.5 {
            self.pos.set(actual_off as f32);
            self.glide.set(None);
        }
        let painted = self.pos.get().clamp(0.0, max_rows);

        if !animate || reduce_motion() {
            let next_target = (painted + delta_from_bottom).clamp(0.0, max_rows);
            self.cancel_anim();
            self.apply_settled(next_target, history);
            return;
        }

        let now = Instant::now();
        let prev = self.glide.get();
        let Some(next_seg) = GlideSegment::retarget(
            prev.as_ref(),
            painted,
            delta_from_bottom,
            max_rows,
            now,
            self.settle_rows(),
        ) else {
            let next_target = match prev {
                Some(seg) if (seg.to - seg.from) * delta_from_bottom >= 0.0 => {
                    (seg.to + delta_from_bottom).clamp(0.0, max_rows)
                }
                _ => (painted + delta_from_bottom).clamp(0.0, max_rows),
            };
            self.cancel_anim();
            self.apply_settled(next_target, history);
            return;
        };
        self.glide.set(Some(next_seg));

        // Start a fresh `next_frame()` glide loop only if one isn't already running.
        if self.animating.get() {
            return;
        }
        let my_gen = self.anim_gen.get().wrapping_add(1);
        self.anim_gen.set(my_gen);
        self.animating.set(true);
        let me = Rc::clone(self);
        spawn(async move {
            loop {
                next_frame().await;
                if me.anim_gen.get() != my_gen {
                    break;
                }
                let (history, alt) = {
                    let emu = me.term.emu.borrow();
                    (emu.history(), emu.alt_screen())
                };
                if alt || history == 0 {
                    me.cancel_to_bottom();
                    break;
                }
                let Some(mut seg) = me.glide.get() else {
                    me.animating.set(false);
                    break;
                };
                let max_rows = history as f32;
                let now = Instant::now();
                let clamped_to = seg.to.clamp(0.0, max_rows);
                if (clamped_to - seg.to).abs() > f32::EPSILON {
                    let (est_pos, est_vel, est_accel, _) = seg.sample(now);
                    seg = GlideSegment::new(
                        est_pos.clamp(0.0, max_rows),
                        clamped_to,
                        est_vel,
                        est_accel,
                        now,
                        me.settle_rows(),
                    );
                    me.glide.set(Some(seg));
                }
                let (next_pos, _, _, done) = seg.sample(now);
                if done || (seg.to - next_pos).abs() <= me.settle_rows() {
                    me.animating.set(false);
                    me.glide.set(None);
                    me.apply_settled(seg.to, history);
                    break;
                }
                me.apply_pos(next_pos, history);
            }
        });
    }
}

struct ActiveSbDrag {
    id: u64,
    on_move: Box<dyn Fn(f32)>,
    on_end: Box<dyn FnOnce()>,
}

thread_local! {
    static ACTIVE_SB_DRAG: RefCell<Option<ActiveSbDrag>> = const { RefCell::new(None) };
}

static NEXT_TERM_DRAG_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Forward root-window pointer movement to an active terminal scrollbar drag so it
/// keeps tracking 1:1 even when the pointer drifts outside the terminal pane.
pub fn handle_global_mouse_move(page_y: f32, pressed: bool) {
    if !pressed {
        handle_global_mouse_up();
        return;
    }
    ACTIVE_SB_DRAG.with(|slot| {
        if let Some(drag) = slot.borrow().as_ref() {
            (drag.on_move)(page_y);
        }
    });
}

pub fn handle_global_mouse_up() {
    let cb = ACTIVE_SB_DRAG.with(|slot| slot.borrow_mut().take());
    if let Some(drag) = cb {
        (drag.on_end)();
    }
}

fn clear_active_sb_if(id: u64) {
    ACTIVE_SB_DRAG.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.as_ref().is_some_and(|d| d.id == id) {
            slot.take();
        }
    });
}

#[derive(Clone, Copy, PartialEq)]
enum DragKind {
    Select,
    Report(mouse::Button),
    Scrollbar { grab_offset: f32, thumb_h: f32 },
}

#[derive(Debug, Clone, PartialEq)]
struct LinkHit {
    target: String,
    plain_click: bool,
}

fn viewport_point(col: u16, row: u16) -> GPoint {
    GPoint::Viewport(PointCoordinate { x: col, y: row as u32 })
}

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3000}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}')
}

fn is_link_boundary(c: char) -> bool {
    c.is_whitespace() || "<>\"'`|()[]{}“”‘’".contains(c) || is_cjk(c)
}

fn is_code_or_doc_ext(token: &str) -> bool {
    const EXTS: &[&str] = &[
        ".rs", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".json", ".toml", ".md",
        ".py", ".go", ".zig", ".css", ".html", ".txt", ".yaml", ".yml", ".wgsl",
        ".sh", ".ps1", ".lock", ".c", ".h", ".cpp", ".hpp",
    ];
    let lower = token.to_ascii_lowercase();
    EXTS.iter().any(|ext| lower.ends_with(ext))
}

fn parse_hc_address(tok: &str) -> Option<String> {
    let check_id = |s: &str| {
        s.starts_with('t')
            && (2..=6).contains(&s.len())
            && s[1..].bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && s[1..].bytes().any(|b| b.is_ascii_digit())
    };
    if let Some((machine, id)) = tok.split_once('/') {
        if !machine.is_empty()
            && machine.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
            && !id.contains('/')
            && check_id(id)
        {
            return Some(format!("hc:{machine}/{id}"));
        }
        return None;
    }
    check_id(tok).then(|| format!("hc:{tok}"))
}

fn parse_file_link(tok: &str) -> Option<String> {
    if tok.contains("://") || tok.contains('@') || tok.len() < 3 {
        return None;
    }
    let clean = tok.trim_end_matches([',', ';', '.', ')', ']']);
    // Split optional trailing `:line` or `:line:col` without breaking Windows `C:\...`.
    let (body, suffix) = if let Some(rest) = clean.strip_prefix(|c: char| c.is_ascii_alphabetic())
        && (rest.starts_with(":\\") || rest.starts_with(":/"))
    {
        let tail_start = 3 + clean[3..].find(':').unwrap_or(clean.len() - 3);
        if tail_start < clean.len() {
            (&clean[..tail_start], &clean[tail_start..])
        } else {
            (clean, "")
        }
    } else if let Some(idx) = clean.find(':') {
        (&clean[..idx], &clean[idx..])
    } else {
        (clean, "")
    };
    let valid_suffix = if suffix.is_empty() {
        true
    } else {
        let mut parts = suffix[1..].split(':');
        matches!(parts.next(), Some(l) if !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit()))
            && parts.next().is_none_or(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()))
            && parts.next().is_none()
    };
    if !valid_suffix || body.len() < 2 {
        return None;
    }
    let has_drive = body.len() >= 3
        && body.as_bytes()[0].is_ascii_alphabetic()
        && body.as_bytes()[1] == b':'
        && matches!(body.as_bytes()[2], b'/' | b'\\');
    let has_sep = body.contains('/') || body.contains('\\');
    if !has_drive && !is_code_or_doc_ext(body) && !(has_sep && body.contains('.')) {
        return None;
    }
    if body.starts_with("//") || body.starts_with('/') && !has_drive && !body.contains('.') && suffix.is_empty() {
        return None;
    }
    Some(format!("file:{clean}"))
}

fn find_link(text: &str, at: usize) -> Option<LinkHit> {
    const SCHEMES: [&str; 5] = ["https://", "http://", "ftp://", "mailto:", "file://"];
    let mut best_url = None;
    for scheme in SCHEMES {
        let mut from = 0;
        while let Some(i) = text[from..].find(scheme) {
            let start = from + i;
            let end = text[start..]
                .find(|c: char| c.is_whitespace() || "<>\"'`|“”‘’".contains(c) || is_cjk(c))
                .map(|e| start + e)
                .unwrap_or(text.len());
            let mut url = &text[start..end];
            while url.ends_with(['.', ',', ';', ':', ')', ']', '}', '!', '?']) {
                if url.ends_with(')') && url.matches('(').count() >= url.matches(')').count() {
                    break;
                }
                url = &url[..url.len() - 1];
            }
            if at >= start && at < start + url.len() && url.len() > scheme.len() {
                best_url = Some(LinkHit {
                    target: url.to_owned(),
                    plain_click: scheme == "https://" || scheme == "http://",
                });
            }
            from = end.max(start + 1);
            if from >= text.len() {
                break;
            }
        }
    }
    if best_url.is_some() {
        return best_url;
    }
    if at >= text.len() {
        return None;
    }
    let start = text[..at]
        .rfind(is_link_boundary)
        .map(|i| i + text[i..].chars().next().map_or(1, char::len_utf8))
        .unwrap_or(0);
    let end = text[at..]
        .find(is_link_boundary)
        .map(|i| at + i)
        .unwrap_or(text.len());
    if start >= end {
        return None;
    }
    let raw = text[start..end].trim_matches([',', ';', '.']);
    let tok = raw.trim_end_matches(':');
    if let Some(hc) = parse_hc_address(tok) {
        return Some(LinkHit {
            target: hc,
            plain_click: false,
        });
    }
    parse_file_link(tok).map(|target| LinkHit {
        target,
        plain_click: false,
    })
}

fn row_text(term: &LiveTerm, row: u16) -> String {
    let paint = term.row(row as usize);
    let mut chars: Vec<char> = vec![' '; term.cols.get_untracked().max(1) as usize];
    for r in &paint.texts {
        if r.centred {
            if let (Some(slot), Some(c)) = (chars.get_mut(r.col as usize), r.text.chars().next()) {
                *slot = c;
            }
            continue;
        }
        for (i, c) in r.text.chars().enumerate() {
            if let Some(slot) = chars.get_mut(r.col as usize + i) {
                *slot = c;
            }
        }
    }
    chars.iter().collect()
}

fn link_at(term: &LiveTerm, col: u16, row: u16, buf: &mut Vec<u8>) -> Option<LinkHit> {
    {
        let emu = term.emu.borrow();
        if let Ok(grid) = emu.terminal().grid_ref(viewport_point(col, row)) {
            if buf.len() < 4096 {
                buf.resize(4096, 0);
            }
            if let Ok(n) = grid.hyperlink_uri(buf)
                && n > 0
            {
                let url = String::from_utf8_lossy(&buf[..n.min(buf.len())]).into_owned();
                let plain_click = url.starts_with("https://") || url.starts_with("http://");
                return Some(LinkHit {
                    target: url,
                    plain_click,
                });
            }
        }
    }
    let wraps = |y: u16| {
        term.emu
            .borrow()
            .terminal()
            .grid_ref(viewport_point(0, y))
            .and_then(|g| g.row())
            .and_then(|r| r.is_wrapped())
            .unwrap_or(false)
    };
    let rows = term.emu.borrow().rows();
    let mut first = row;
    while first > 0 && wraps(first - 1) {
        first -= 1;
    }
    let mut last = row;
    while last + 1 < rows && wraps(last) {
        last += 1;
    }
    let mut text = String::new();
    let mut at = 0;
    for y in first..=last {
        let line = row_text(term, y);
        if y == row {
            at = text.len()
                + line
                    .char_indices()
                    .nth(col as usize)
                    .map(|(i, _)| i)
                    .unwrap_or(0);
        }
        text.push_str(&line);
    }
    find_link(&text, at)
}

fn selection_text(term: &LiveTerm) -> String {
    let emu = term.emu.borrow();
    emu.terminal()
        .format_selection_alloc(FormatOptions::new())
        .ok()
        .flatten()
        .map(|b| String::from_utf8_lossy(&b).trim_end_matches('\n').to_owned())
        .unwrap_or_default()
}

fn clear_selection(term: &Rc<LiveTerm>) {
    let _ = term.emu.borrow().terminal().set_selection(None);
    term.invalidate(true);
}

pub(crate) fn paste_text(term: &Rc<LiveTerm>, text: &str) {
    let bracketed = term.emu.borrow().mode(Mode::BRACKETED_PASTE);
    let mut data = text.replace("\r\n", "\r").replace('\n', "\r").into_bytes();
    let mut buf = vec![0u8; data.len() * 2 + 32];
    match paste::encode(&mut data, bracketed, &mut buf) {
        Ok(n) => term.send_input(&buf[..n]),
        Err(_) => term.send_input(text.as_bytes()),
    }
}

/// Returns the current text selection in a mounted live terminal session, if any.
pub(crate) fn session_selection_text(session_id: &str) -> String {
    let Some(term) = hc_hub().existing_session(session_id) else {
        return String::new();
    };
    selection_text(&term)
}

/// Pastes `text` into an already-mounted live terminal session using bracketed-paste
/// encoding and requests focus on its hidden IME input. Returns `false` if the session
/// is not present.
pub fn paste_to_session(session_id: &str, text: &str) -> bool {
    let Some(term) = hc_hub().existing_session(session_id) else {
        return false;
    };
    paste_text(&term, text);
    term.focus_seq.update(|v| *v = v.wrapping_add(1));
    true
}

fn copy_selection(term: &Rc<LiveTerm>, cx: &Scope<YardTerminalEvent>, clear: bool) -> bool {
    let text = selection_text(term);
    if text.is_empty() {
        return false;
    }
    let _ = set_clipboard_text(text.clone());
    if clear {
        clear_selection(term);
    }
    cx.emit(YardTerminalEvent::Copy(text.into()));
    true
}

const CURSOR_HIDDEN_LIMIT: Duration = Duration::from_millis(250);
const CURSOR_BLINK_PERIOD_MS: f32 = 530.0;
const CURSOR_SOLID_AFTER_TYPE_MS: f32 = 500.0;

#[derive(Clone, Copy, PartialEq, Debug)]
struct CursorCell {
    col: u16,
    row: u16,
    grid: (f32, f32, f32, f32), // (cell_w, line_h, pad_l, pad_t)
}

impl CursorCell {
    fn corner(&self, ratio: f32) -> (f32, f32) {
        let (w, h, left, top) = self.grid;
        let r = ratio.max(1.0);
        let snap = |v: f32| (v * r).round() / r;
        (snap(left + self.col as f32 * w), snap(top + self.row as f32 * h))
    }

    fn glides_from(&self, from: Option<&CursorCell>, hidden: Duration, used: bool) -> bool {
        used && from.is_some_and(|f| f.grid == self.grid) && hidden <= CURSOR_HIDDEN_LIMIT
    }
}

#[derive(Clone)]
struct Glide {
    x: AnimatedValue,
    y: AnimatedValue,
    to_x: AnimatedValue,
    to_y: AnimatedValue,
}

fn cursor_char_at(row: &crate::native::paint::RowPaint, col: u16) -> Option<(String, bool, bool)> {
    let mut ch = None;
    let mut wide = false;
    let mut bold = false;
    for r in &row.texts {
        if r.centred && r.col == col {
            ch = Some(r.text.clone());
            wide = r.cells == 2;
            bold = r.bold;
        } else if !r.centred && col >= r.col && col < r.col + r.cells {
            ch = r.text.chars().nth((col - r.col) as usize).map(|x| x.to_string());
            bold = r.bold;
        }
    }
    ch.filter(|s| !s.trim().is_empty()).map(|s| (s, wide, bold))
}

fn row_view(slot: RowSlot, m: Memo<Metrics>, cols: Signal<u16>) -> impl IntoElement {
    canvas(move || draw::draw(&slot.paint.get(), &m.get()))
        .absolute()
        .left_0()
        .top(px(0.0))
        .bind_translate_y(&slot.y_av)
        .w(move || Length::from(px(cols.get().max(1) as f32 * m.with(|m| m.cell_w) + 2.0)))
        .h(move || Length::from(px(m.with(|m| m.line_h))))
        .pointer_events(PointerEvents::None)
}

/// Interactive multi-session terminal surface: per-row recycled dirty `Canvas` rows,
/// independent cursor overlay view, IME composition popup, and shared `hc 0.1.23` stream pool.
#[component]
pub fn YardTerminal(props: YardTerminalProps, cx: Scope<YardTerminalEvent>) -> impl IntoElement {
    let session_key = props.session_id.get_untracked().to_string();
    let term = hc_hub().session(&session_key);
    term.attach_redraw_loop();
    let pad = (10.0f32, 8.0f32);
    let focused = signal(false);
    let composition = signal::<Option<String>>(None);
    let composing = Rc::new(Cell::new(false));
    let sink = element_ref();
    let encoder = Rc::new(std::cell::RefCell::new(
        gkey::Encoder::new().expect("key encoder"),
    ));
    let mouse_encoder = Rc::new(RefCell::new(
        mouse::Encoder::new().expect("mouse encoder"),
    ));
    let gesture = Rc::new(RefCell::new(Gesture::new().expect("selection gesture")));
    let drag = Rc::new(Cell::new(None::<DragKind>));
    let last_cell = Rc::new(Cell::new((u16::MAX, u16::MAX)));
    let pressed_link = Rc::new(RefCell::new(None::<LinkHit>));
    let link_buf = Rc::new(RefCell::new(vec![0u8; 4096]));
    let hover_link_cache = Rc::new(Cell::new(None::<(u16, u16, u64, bool, bool, bool)>));
    let epoch = Instant::now();
    let view_size = Rc::new(Cell::new((0.0f32, 0.0f32)));
    let view_h = signal(0.0f32);
    let sb_hover = signal(false);
    let sb_drag = signal::<Option<(f32, f32)>>(None);
    let sb_drag_id = NEXT_TERM_DRAG_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let thumb_y_av = animated_value(0.0);
    let strip_y_av = animated_value(0.0);
    let pane_cursor = signal(Cursor::Text);
    cleanup(move || clear_active_sb_if(sb_drag_id));
    let typed_seen = Rc::new(Cell::new(false));
    let blink_opacity = animated_value(1.0);
    let restart_blink: Rc<dyn Fn()> = {
        let blink_opacity = blink_opacity.clone();
        let blink_prop = props.cursor_blink;
        Rc::new(move || {
            blink_opacity.stop();
            blink_opacity.set(1.0);
            if !focused.get_untracked() || !blink_prop.get_untracked() || reduce_motion() {
                return;
            }
            // Hard on/off blink runs natively on the platform animation graph:
            // solid dwell (delay) -> on for half a cycle -> off for half a cycle.
            let frames = [
                Keyframe::at(0.0, 1.0).ease(Easing::Steps(1, StepPosition::JumpEnd)),
                Keyframe::at(0.5, 0.0),
            ];
            let timing = KeyframeTiming::new(CURSOR_BLINK_PERIOD_MS * 2.0)
                .delay(CURSOR_SOLID_AFTER_TYPE_MS)
                .infinite();
            blink_opacity.keyframes(frames, timing);
        })
    };
    {
        let restart = Rc::clone(&restart_blink);
        let blink_prop = props.cursor_blink;
        effect(move || {
            let _ = focused.get();
            let _ = blink_prop.get();
            untracked(|| restart());
        });
    }
    let note_typed: Rc<dyn Fn()> = {
        let typed_seen = Rc::clone(&typed_seen);
        let restart = Rc::clone(&restart_blink);
        Rc::new(move || {
            typed_seen.set(true);
            restart();
        })
    };

    let metrics = computed(move || {
        let raw_primary = props
            .font_family
            .get()
            .map(|f| f.to_string())
            .unwrap_or_default();
        let raw_fallback = props
            .fallback_font_family
            .get()
            .map(|f| f.to_string())
            .unwrap_or_default();
        // DirectWrite canvas `CreateTextFormat` accepts a single unquoted family name,
        // so pass the primary and fallback as distinct single-family `CanvasFont`s while
        // keeping the full comma-separated stack for native `text(...)` overlays (IME).
        let primary = crate::ui::tokens::first_font_family(&raw_primary)
            .unwrap_or_else(|| default_family().to_owned());
        let fallback = crate::ui::tokens::first_font_family(&raw_fallback)
            .or_else(|| {
                let fb = crate::ui::tokens::default_fallback_family();
                (!fb.is_empty()).then(|| fb.to_owned())
            })
            .filter(|fb| !fb.eq_ignore_ascii_case(&primary));
        let stack_family = crate::ui::tokens::compose_font_stack(
            &raw_primary,
            &raw_fallback,
            default_family(),
            crate::ui::tokens::default_fallback_family(),
            "monospace",
        );

        let size = props.font_size.get().clamp(8.0, 48.0) as f32;
        let base_w = (props.font_weight.get().round() as u16).clamp(300, 700);
        let bold_w = (base_w + 200).clamp(600, 700);
        let make_shorthand = |weight: u16, italic: bool, fam: &str| {
            let it = if italic { "italic " } else { "" };
            if weight == 400 {
                format!("{it}{size}px {fam}")
            } else {
                format!("{it}{weight} {size}px {fam}")
            }
        };
        let font = make_shorthand(base_w, false, &primary);
        let bold = make_shorthand(bold_w, false, &primary);
        let italic = make_shorthand(base_w, true, &primary);
        let bold_italic = make_shorthand(bold_w, true, &primary);

        let tm = text_metrics(&font, "0000000000");
        let advance = (tm.width.0 / 10.0).max(4.0);
        let r = pixel_ratio().max(1.0);
        // Keep `cell_w` equal to the font's exact `advance` (`drift = 0`) so
        // `draw_text_run` emits one `fill_text` op per styled run instead of
        // slicing every line into 3–4 char chunks (which explodes DirectWrite
        // `CreateTextFormat`/`CreateTextLayout` allocations during fast scrolling).
        // Cell backgrounds and box-drawing borders already snap edges to whole
        // points (`floor`/`ceil`) in `draw.rs`, preventing inter-cell seams.
        let cell_w = advance.max(4.0);
        // Snap line height to whole device pixels so block elements (`█`) and
        // box-drawing borders join seamlessly at 125%/150%/175% Windows DPI.
        let line_h = ((size * props.line_height.get().clamp(1.0, 2.5) as f32 * r).round() / r)
            .max(10.0);
        let baseline = ((line_h - (tm.ascent.0 + tm.descent.0)) / 2.0 + tm.ascent.0).round();
        let out = Metrics::new(
            font,
            bold,
            italic,
            bold_italic,
            cell_w,
            advance,
            line_h,
            baseline,
            size,
        );
        if let Some(fb) = fallback {
            out.with_fallback(
                make_shorthand(base_w, false, &fb),
                make_shorthand(bold_w, false, &fb),
                make_shorthand(base_w, true, &fb),
                make_shorthand(bold_w, true, &fb),
                stack_family,
            )
        } else {
            out.with_stack_family(stack_family)
        }
    });

    let theme = computed(move || Rc::new(Theme::from_json(&props.theme.get())));
    let smooth = SmoothScroll::new(Rc::clone(&term), metrics);

    // Track `sub_y` directly so fractional smooth-scroll frames shift via GPU
    // `translate_y` without waiting on a redundant `sync_frame` / `rev` bump.
    let shift = {
        let sub_y = smooth.sub_y;
        computed(move || {
            let ratio = pixel_ratio().max(1.0);
            (sub_y.get() * ratio).round() / ratio
        })
    };

    let scrollbar_state = {
        let term = Rc::clone(&term);
        let view_size = Rc::clone(&view_size);
        move || -> Option<(usize, usize, usize, f32)> {
            if term.emu.borrow().alt_screen() {
                return None;
            }
            let (offset, history, rows) = term.scroll_info.get_untracked();
            let h = view_size.get().1;
            if history == 0 || h <= 0.0 {
                return None;
            }
            Some((offset, history, rows, h))
        }
    };
    let in_scrollbar_track = {
        let view_size = Rc::clone(&view_size);
        move |pos: Point<Points>| {
            let w = view_size.get().0;
            w > 0.0 && pos.x.0 >= w - SCROLLBAR_HIT_WIDTH
        }
    };
    let drag_scrollbar_to = {
        let scrollbar_state = scrollbar_state.clone();
        let smooth = Rc::clone(&smooth);
        let thumb_y_av = thumb_y_av.clone();
        move |thumb_top_px: f32, thumb_h: f32, immediate: bool| {
            let Some((_, history, _, h)) = scrollbar_state() else {
                return;
            };
            let track_h = (h - SCROLLBAR_TRACK_INSET_Y * 2.0).max(1.0);
            let max_top = SCROLLBAR_TRACK_INSET_Y + (track_h - thumb_h).max(0.0);
            let clamped_top = thumb_top_px.clamp(SCROLLBAR_TRACK_INSET_Y, max_top);
            // Lock thumb 1:1 on GPU immediately with zero layout pass or VT wait.
            thumb_y_av.set(clamped_top);
            let row = scrollbar_row_for_top(clamped_top, thumb_h, history, h);
            if immediate {
                smooth.jump_to_row(row);
            } else {
                smooth.schedule_drag_row(row);
            }
        }
    };

    // Push theme & font cell-size changes to the live emulator.
    {
        let term = Rc::clone(&term);
        effect(move || {
            term.set_theme(theme.get());
        });
    }
    {
        let term = Rc::clone(&term);
        effect(move || {
            let m = metrics.get();
            let r = pixel_ratio().max(1.0);
            term.set_cell_size((m.cell_w * r).round() as u16, (m.line_h * r).round() as u16);
            term.set_line_h(m.line_h);
        });
    }
    // Drive the scrolling row strip strictly on GPU `translate_y`.
    {
        let top = term.top;
        let strip_y_av = strip_y_av.clone();
        effect(move || {
            let lh = metrics.with(|m| m.line_h);
            strip_y_av.set(shift.get() - top.get() as f32 * lh);
        });
    }

    // Bind terminal keys while the hidden input has keyboard focus so the
    // native text input never swallows Enter, Backspace, Tab, Arrows, or Ctrl+*.
    // Mirrors `refs/nex/ext/nex-native/src/terminal.rs`.
    {
        let term = Rc::clone(&term);
        let encoder = Rc::clone(&encoder);
        let smooth = Rc::clone(&smooth);
        let copy_cx = cx.clone();
        let win32_prop = props.win32_input;
        let note_keys = Rc::clone(&note_typed);
        effect(move || {
            if !focused.get() {
                return;
            }
            let opts = KeyOptions {
                when: nsh_core::keymap::When::Always,
                repeat: true,
                for_focus: true,
                ..Default::default()
            };
            let option_as_alt = keys::macos_us_keyboard_layout();
            for (stroke, binding) in keys::bindings(apple_keys(), option_as_alt) {
                // Keep Ctrl+V free on Windows/Linux so native paste triggers `on_paste`.
                if !cfg!(target_os = "macos") && stroke == "ctrl+v" {
                    continue;
                }
                let Ok(parsed) =
                    nsh_core::keymap::Keystroke::parse_with(&stroke, apple_keys())
                else {
                    continue;
                };
                if parsed.reserved(os()).is_some() {
                    continue;
                }
                let term = Rc::clone(&term);
                let encoder = Rc::clone(&encoder);
                let smooth = Rc::clone(&smooth);
                let copy_cx = copy_cx.clone();
                let note_key = Rc::clone(&note_keys);
                let is_ctrl_c = !cfg!(target_os = "macos") && stroke == "ctrl+c";
                on_key_with(&stroke, opts, move |_| {
                    if is_ctrl_c && copy_selection(&term, &copy_cx, true) {
                        return;
                    }
                    note_key();
                    smooth.cancel_to_bottom();
                    let use_win32 = win32_prop.get_untracked();
                    let bytes = {
                        let emu = term.emu.borrow();
                        keys::encode_with_win32(
                            &mut encoder.borrow_mut(),
                            emu.terminal(),
                            &binding,
                            use_win32,
                        )
                    };
                    if !bytes.is_empty() {
                        term.send_input(&bytes);
                    }
                });
            }
            if !cfg!(target_os = "macos") {
                let copy_term = Rc::clone(&term);
                let copy_cx = copy_cx.clone();
                on_key_with("ctrl+shift+c", opts, move |_| {
                    copy_selection(&copy_term, &copy_cx, false);
                });
            }
            let up_smooth = Rc::clone(&smooth);
            let up_term = Rc::clone(&term);
            let up_anim = props.smooth_scroll;
            on_key_with("shift+pageup", opts, move |_| {
                let rows = up_term.emu.borrow().rows() as f32;
                up_smooth.scroll_by((rows - 1.0).max(1.0), up_anim.get_untracked());
            });
            let down_smooth = Rc::clone(&smooth);
            let down_term = Rc::clone(&term);
            let down_anim = props.smooth_scroll;
            on_key_with("shift+pagedown", opts, move |_| {
                let rows = down_term.emu.borrow().rows() as f32;
                down_smooth.scroll_by(-(rows - 1.0).max(1.0), down_anim.get_untracked());
            });
        });
    }

    // Seed initial diagnostic banner so the surface is immediately readable before `hc` attaches.
    if term.stats.get_untracked().bytes_rx == 0 {
        let ver = yard_vt::vt_version().unwrap_or("unknown");
        let banner = match props.address.get_untracked() {
            Some(addr) => format!(
                "\x1b[1;36mYard\x1b[0m  (libghostty-vt {ver} · attach {addr})\r\n\
                 \x1b[90m正在接入现有 herdr-core 会话 {addr}（关闭 Tab 仅分离，不会结束任务）…\x1b[0m\r\n"
            ),
            None => format!(
                "\x1b[1;36mYard\x1b[0m  (libghostty-vt {ver} · Zig 0.17.1 · MSVC static)\r\n\
                 \x1b[90m正在连接 herdr-core (hc 0.1.23) 并启动会话…\x1b[0m\r\n"
            ),
        };
        term.feed_local_banner(banner.as_bytes());
    }

    let on_layout = {
        let term = Rc::clone(&term);
        let auto = props.auto_connect;
        let cwd = props.cwd;
        let on_host = props.on_host;
        let address = props.address;
        let view_size = Rc::clone(&view_size);
        // Layout changes happen on every resize; auto-start must only launch
        // once (failures are retried by `schedule_retry`, not by re-running
        // `terminal.run` on every layout pass).
        let auto_started = Rc::new(std::cell::Cell::new(false));
        move |b: &Bounds<Points>| {
            view_size.set((b.size.width.0, b.size.height.0));
            if (view_h.get_untracked() - b.size.height.0).abs() > 0.5 {
                view_h.set(b.size.height.0);
            }
            let m = metrics.get_untracked();
            let w = (b.size.width.0 - pad.0 * 2.0).max(40.0);
            let h = (b.size.height.0 - pad.1 * 2.0).max(40.0);
            let cols = (w / m.cell_w).floor().clamp(20.0, 400.0) as u16;
            let rows = (h / m.line_h).floor().clamp(4.0, 200.0) as u16;
            term.resize(cols, rows);
            if auto.get_untracked() && !auto_started.get() {
                auto_started.set(true);
                let dir = cwd.get_untracked().map(|s| s.to_string());
                let host = on_host.get_untracked().map(|s| s.to_string());
                let addr = address.get_untracked().map(|s| s.to_string());
                term.start(cols, rows, dir, host, addr);
            }
        }
    };

    let rows_strip = {
        let cols = term.cols;
        let slots = term.slots;
        view()
            .absolute()
            .inset_0()
            .bind_translate_y(&strip_y_av)
            .pointer_events(PointerEvents::None)
            .child(each(
                move || slots.get(),
                |s| s.id,
                move |s, _| row_view(s.get_untracked(), metrics, cols),
            ))
    };

    let cursor_sig = term.cursor;
    let rev_sig = term.rev;
    let glide = Glide {
        x: animated_value(pad.0),
        y: animated_value(pad.1),
        to_x: animated_value(pad.0),
        to_y: animated_value(pad.1),
    };
    {
        let glide = glide.clone();
        let glide_ms_prop = props.cursor_glide_ms;
        let typed_seen = Rc::clone(&typed_seen);
        let cell_sig = computed(move || {
            let c = cursor_sig.get();
            c.visible.then(|| {
                let (cell_w, line_h) = metrics.with(|m| (m.cell_w, m.line_h));
                CursorCell {
                    col: c.x,
                    row: c.y,
                    grid: (cell_w, line_h, pad.0, pad.1),
                }
            })
        });
        let last_cell = Cell::new(None::<CursorCell>);
        let hidden_at = Cell::new(None::<Instant>);
        effect(move || {
            let ratio = pixel_ratio();
            let Some(to) = cell_sig.get() else {
                hidden_at.set(Some(Instant::now()));
                return;
            };
            let hidden = hidden_at.take().map_or(Duration::ZERO, |at| at.elapsed());
            let from = last_cell.replace(Some(to));
            let (x, y) = to.corner(ratio);
            glide.to_x.set(x);
            glide.to_y.set(y);
            let ms = untracked(|| {
                if focused.get() && !reduce_motion() {
                    glide_ms_prop.get() as f32
                } else {
                    0.0
                }
            });
            if ms > 0.0 && to.glides_from(from.as_ref(), hidden, typed_seen.get()) {
                let spring = Spring::new(ms);
                glide.x.spring(x, spring);
                glide.y.spring(y, spring);
            } else {
                glide.x.set(x);
                glide.y.set(y);
            }
        });
    }

    let cursor_view = {
        let term_glyph = Rc::clone(&term);
        let rounded_prop = props.cursor_rounded;
        let comp_hidden = composition;
        let glide_outer = glide.clone();
        let glide_char = glide;
        let place = computed(move || {
            let _ = rev_sig.get();
            let c = cursor_sig.get();
            if !c.visible {
                return None;
            }
            let row = term_glyph.row(c.y as usize);
            let glyph = cursor_char_at(&row, c.x);
            Some((c, glyph))
        });

        when(
            move || place.with(Option::is_some) && comp_hidden.with(Option::is_none),
            move || {
                let width = move || {
                    let wide = place.with(|p| {
                        p.as_ref()
                            .and_then(|(_, g)| g.as_ref())
                            .is_some_and(|(_, w, _)| *w)
                    });
                    metrics.with(|m| m.cell_w) * if wide { 2.0 } else { 1.0 }
                };
                let body = canvas(move || {
                    let Some((c, _)) = place.get() else {
                        return Painter::new();
                    };
                    let (w, h) = (width(), metrics.with(|m| m.line_h));
                    let has_focus = focused.get();
                    let color = draw::hsla(
                        c.color
                            .unwrap_or_else(|| theme.get().palette.cursor.into()),
                        1.0,
                    );
                    let thickness = 2.0_f32;
                    let rounded = rounded_prop.get();
                    let block_r = if rounded {
                        (w.min(h) * 0.25).min(3.0)
                    } else {
                        0.0
                    };
                    let bar_r = if rounded { thickness * 0.5 } else { 0.0 };
                    let outline = |p: Painter| {
                        let lw = 1.5_f32;
                        let inset = lw * 0.5;
                        let rect = Bounds::new(
                            point(px(inset), px(inset)),
                            size(px((w - lw).max(1.0)), px((h - lw).max(1.0))),
                        );
                        if block_r > 0.0 {
                            p.stroke_color(color)
                                .line_width(px(lw))
                                .begin_path()
                                .round_rect(rect, px(block_r))
                                .stroke()
                        } else {
                            p.stroke_color(color).line_width(px(lw)).stroke_rect(rect)
                        }
                    };
                    let fill_box = |p: Painter, x: f32, y: f32, bw: f32, bh: f32, r: f32| {
                        if r > 0.0 {
                            p.fill_color(color)
                                .begin_path()
                                .round_rect(
                                    Bounds::new(point(px(x), px(y)), size(px(bw), px(bh))),
                                    px(r),
                                )
                                .fill()
                        } else {
                            p.fill_color(color).fill_rect(px(x), px(y), px(bw), px(bh))
                        }
                    };
                    let p = Painter::new();
                    if !has_focus {
                        return outline(p);
                    }
                    match c.style {
                        "bar" => fill_box(p, 0.0, 0.0, thickness.min(w), h, bar_r),
                        "underline" => fill_box(
                            p,
                            0.0,
                            (h - thickness).max(0.0),
                            w,
                            thickness.min(h),
                            bar_r,
                        ),
                        "hollow" => outline(p),
                        _ => fill_box(p, 0.0, 0.0, w, h, block_r),
                    }
                })
                .absolute()
                .inset_0();

                // Stationary inverted glyph clipped inside the gliding block cursor (Nex MIT).
                let character = canvas(move || {
                    let Some((c, Some((ch, _, bold)))) = place.get() else {
                        return Painter::new();
                    };
                    if !focused.get() || c.style != "block" {
                        return Painter::new();
                    }
                    let m = metrics.get();
                    Painter::new()
                        .font(m.font_for_text(&ch, bold, false))
                        .text_baseline(CanvasTextBaseline::Alphabetic)
                        .text_align(CanvasTextAlign::Center)
                        .fill_color(draw::hsla(theme.get().cursor_text, 1.0))
                        .fill_text(&ch, px(width() / 2.0), px(m.baseline))
                })
                .absolute()
                .inset_0()
                .bind_translate_x(&glide_char.to_x.sub(&glide_char.x))
                .bind_translate_y(&glide_char.to_y.sub(&glide_char.y));

                view()
                    .absolute()
                    .left_0()
                    .top_0()
                    .w(move || Length::from(px(width())))
                    .h(move || Length::from(px(metrics.with(|m| m.line_h))))
                    .overflow_hidden()
                    .bind_translate_x(&glide_outer.x)
                    .bind_translate_y(&glide_outer.y)
                    .bind_opacity(&blink_opacity)
                    .pointer_events(PointerEvents::None)
                    .child(body)
                    .child(character)
            },
        )
    };

    let comp_view = {
        let comp = composition;
        when(
            move || comp.with(|c| c.as_ref().is_some_and(|t| !t.is_empty())),
            move || {
                view()
                    .absolute()
                    .left(move || Length::from(px(pad.0 + cursor_sig.get().x as f32 * metrics.with(|m| m.cell_w))))
                    .top(move || Length::from(px(pad.1 + cursor_sig.get().y as f32 * metrics.with(|m| m.line_h))))
                    .h(move || Length::from(px(metrics.with(|m| m.line_h))))
                    .justify_center()
                    .bg(move || draw::hsla(theme.get().bg(), 1.0))
                    .pointer_events(PointerEvents::None)
                    .child(
                        text(move || SharedString::from(comp.get().unwrap_or_default()))
                            .underline()
                            .font_family(move || SharedString::from(metrics.with(|m| m.stack_family.clone())))
                            .text_size(move || Length::from(px(metrics.with(|m| m.font_size))))
                            .text_color(move || draw::hsla(theme.get().fg(), 1.0)),
                    )
            },
        )
    };

    let sink_sent = Rc::new(std::cell::RefCell::new(String::new()));
    let sink_latest = Rc::new(std::cell::RefCell::new(String::new()));
    let send_typed: Rc<dyn Fn(&str)> = {
        let term = Rc::clone(&term);
        let smooth = Rc::clone(&smooth);
        let composing = Rc::clone(&composing);
        let sink_sent = Rc::clone(&sink_sent);
        let sink_latest = Rc::clone(&sink_latest);
        let emit_cx = cx.clone();
        let sink_clear = sink.clone();
        let note_inp = Rc::clone(&note_typed);
        Rc::new(move |text: &str| {
            *sink_latest.borrow_mut() = text.to_owned();
            // While composing, hold text until composition ends (commit arrives first).
            if composing.get() {
                return;
            }
            let typed = {
                let mut sent = sink_sent.borrow_mut();
                let delta = if text.starts_with(sent.as_str()) {
                    text[sent.len()..].to_owned()
                } else if sent.starts_with(text) {
                    "\x7f".repeat(sent[text.len()..].chars().count())
                } else {
                    let shared: usize = sent
                        .chars()
                        .zip(text.chars())
                        .take_while(|(a, b)| a == b)
                        .map(|(a, _)| a.len_utf8())
                        .sum();
                    text[shared..].to_owned()
                };
                *sent = text.to_owned();
                delta
            };
            if !typed.is_empty() {
                note_inp();
                smooth.cancel_to_bottom();
                term.send_input(typed.as_bytes());
                emit_cx.emit(YardTerminalEvent::Input(typed));
            }
            if text.len() > 256 {
                sink_sent.borrow_mut().clear();
                sink_latest.borrow_mut().clear();
                sink_clear.set_selection(0, text.encode_utf16().count() as u32);
                sink_clear.insert_text("");
            }
        })
    };

    let ime_sink = {
        let sink_changed = Rc::clone(&send_typed);
        let sink_flush = Rc::clone(&send_typed);
        let term_paste = Rc::clone(&term);
        let term_submit = Rc::clone(&term);
        let composing_c = Rc::clone(&composing);
        let sink_sent_submit = Rc::clone(&sink_sent);
        let sink_latest_c = Rc::clone(&sink_latest);
        let sink_latest_submit = Rc::clone(&sink_latest);
        let sink_ref = sink.clone();
        let sink_submit_clear = sink.clone();
        let comp_sig = composition;
        let term_focus = Rc::clone(&term);
        let term_blur = Rc::clone(&term);
        input()
            .element_ref(&sink_ref)
            .absolute()
            .left(move || Length::from(px(pad.0 + cursor_sig.get().x as f32 * metrics.with(|m| m.cell_w))))
            .top(move || Length::from(px(pad.1 + cursor_sig.get().y as f32 * metrics.with(|m| m.line_h))))
            .w(px(1.0))
            .h(move || Length::from(px(metrics.with(|m| m.line_h))))
            .pointer_events(PointerEvents::None)
            .p_0()
            .border(px(0.0))
            .bg(AdaptiveColor::TRANSPARENT)
            .text_color(AdaptiveColor::TRANSPARENT)
            .opacity(0.02)
            .caret(false)
            .auto_correct(false)
            .auto_capitalize(AutoCapitalize::None)
            .paste_behavior(PasteBehavior::Report)
            .submit_behavior(SubmitBehavior::Submit)
            .value(String::new())
            .label(move || {
                props
                    .accessibility_label
                    .get()
                    .unwrap_or_else(|| "Terminal".into())
            })
            .on_change(move |text: &str| sink_changed(text))
            .on_composition_change(move |c: &Composition| {
                let ended = composing_c.get() && !c.composing;
                composing_c.set(c.composing);
                comp_sig.set(c.composing.then(|| c.text.clone()));
                // Flush the committed text held while `composing` was true.
                if ended {
                    let committed = sink_latest_c.borrow().clone();
                    sink_flush(&committed);
                }
            })
            .on_paste({
                let note_paste = Rc::clone(&note_typed);
                move |p: &PasteEvent| {
                    note_paste();
                    if !p.text.is_empty() {
                        paste_text(&term_paste, &p.text);
                    } else {
                        // Empty text on paste (e.g. clipboard holds an image): forward Ctrl+V.
                        term_paste.send_input(&[0x16]);
                    }
                }
            })
            .on_submit({
                let note_sub = Rc::clone(&note_typed);
                move |text: &str| {
                    note_sub();
                    term_submit.send_input(b"\r");
                    let len = text.encode_utf16().count() as u32;
                    sink_sent_submit.borrow_mut().clear();
                    sink_latest_submit.borrow_mut().clear();
                    if len > 0 {
                        sink_submit_clear.set_selection(0, len);
                        sink_submit_clear.insert_text("");
                    }
                }
            })
            .on_focus(move || {
                focused.set(true);
                term_focus.send_focus(true);
            })
            .on_blur(move || {
                focused.set(false);
                term_blur.send_focus(false);
            })
    };

    let scrollbar = {
        let term = Rc::clone(&term);
        let thumb_y_effect = thumb_y_av.clone();
        let geom = computed(move || {
            if term.emu.borrow().alt_screen() {
                return None;
            }
            let (offset, history, rows) = term.scroll_info.get();
            if history == 0 || (offset == 0 && !sb_hover.get() && sb_drag.get().is_none()) {
                return None;
            }
            scrollbar_thumb(offset, history, rows, view_h.get())
        });
        let thumb_h_memo = computed(move || geom.get().map(|g| g.1).unwrap_or(0.0));
        effect(move || {
            if let Some((top, _)) = geom.get()
                && sb_drag.get_untracked().is_none()
            {
                thumb_y_effect.set(top);
            }
        });
        when(
            move || geom.get().is_some(),
            move || {
                view()
                    .absolute()
                    .top(px(0.0))
                    .bind_translate_y(&thumb_y_av)
                    .right(move || {
                        Length::from(px(if sb_hover.get() || sb_drag.get().is_some() {
                            2.0
                        } else {
                            3.0
                        }))
                    })
                    .w(move || {
                        Length::from(px(if sb_hover.get() || sb_drag.get().is_some() {
                            7.0
                        } else {
                            5.0
                        }))
                    })
                    .rounded_full()
                    .h(move || Length::from(px(thumb_h_memo.get())))
                    .bg(move || {
                        let a = if sb_drag.get().is_some() {
                            0.68
                        } else if sb_hover.get() {
                            0.50
                        } else {
                            0.32
                        };
                        draw::hsla(theme.get().fg(), a)
                    })
                    .pointer_events(PointerEvents::None)
            },
        )
    };

    let cell_at = {
        let term = Rc::clone(&term);
        let sub_y = smooth.sub_y;
        move |pos: Point<Points>| -> (u16, u16) {
            let m = metrics.get_untracked();
            let emu = term.emu.borrow();
            let (cols, rows) = (emu.cols(), emu.rows());
            let x = (pos.x.0 - pad.0).max(0.0);
            let y = (pos.y.0 - pad.1 - sub_y.get_untracked()).max(0.0);
            let col = ((x / m.cell_w) as u16).min(cols.saturating_sub(1));
            let row = ((y / m.line_h) as u16).min(rows.saturating_sub(1));
            (col, row)
        }
    };
    let mouse_geom = {
        let view_size = Rc::clone(&view_size);
        move || -> MouseGeometry {
            let m = metrics.get_untracked();
            let (w, h) = view_size.get();
            let r = pixel_ratio().max(1.0);
            MouseGeometry {
                width: w * r,
                height: h * r,
                cell_w: m.cell_w * r,
                cell_h: m.line_h * r,
                pad_x: pad.0 * r,
                pad_y: pad.1 * r,
            }
        }
    };
    let gesture_geom = {
        let term = Rc::clone(&term);
        let view_size = Rc::clone(&view_size);
        move || -> GestureGeometry {
            let m = metrics.get_untracked();
            let (_, h) = view_size.get();
            let cols = term.emu.borrow().cols() as u32;
            GestureGeometry {
                columns: cols.max(1),
                cell_width: keys::whole_cell(m.cell_w) as u32,
                padding_left: pad.0 as u32,
                screen_height: (h as u32).max(1),
            }
        }
    };
    let gesture_pos = move |pos: Point<Points>| -> (f64, f64) {
        (
            keys::in_whole_cells(pos.x.0, pad.0, metrics.get_untracked().cell_w) as f64,
            pos.y.0 as f64,
        )
    };
    let report_mouse = {
        let term = Rc::clone(&term);
        let mouse_encoder = Rc::clone(&mouse_encoder);
        let mouse_geom = mouse_geom.clone();
        move |action: mouse::Action, button: Option<mouse::Button>, mods: &Modifiers, pos: Point<Points>| {
            let r = pixel_ratio().max(1.0);
            let bytes = {
                let emu = term.emu.borrow();
                keys::mouse_report(
                    &mut mouse_encoder.borrow_mut(),
                    emu.terminal(),
                    mouse_geom(),
                    action,
                    button,
                    mods_of(mods),
                    pos.x.0 * r,
                    pos.y.0 * r,
                )
            };
            if let Some(b) = bytes {
                term.send_input(&b);
            }
        }
    };

    let press_sink = sink.clone();
    let down_term = Rc::clone(&term);
    let down_gesture = Rc::clone(&gesture);
    let down_drag = Rc::clone(&drag);
    let down_last_cell = Rc::clone(&last_cell);
    let down_pressed_link = Rc::clone(&pressed_link);
    let down_link_buf = Rc::clone(&link_buf);
    let down_cell_at = cell_at.clone();
    let down_g_geom = gesture_geom.clone();
    let down_g_pos = gesture_pos;
    let down_report = report_mouse.clone();
    let down_cx = cx.clone();
    let down_in_sb = in_scrollbar_track.clone();
    let down_sb_state = scrollbar_state.clone();
    let down_drag_sb = drag_scrollbar_to.clone();
    let down_smooth = Rc::clone(&smooth);
    let down_thumb_y = thumb_y_av.clone();

    {
        let focus_seq_sig = term.focus_seq;
        let last_focus_seq = Cell::new(focus_seq_sig.get_untracked());
        // Focus the hidden IME input on mount too: switching tabs remounts the
        // terminal component and drops the previously focused input, so without
        // this the freshly shown tab would ignore every keystroke (including Esc)
        // until the user clicks inside it.
        let first_run = Cell::new(true);
        let focus_sink = sink.clone();
        effect(move || {
            let seq = focus_seq_sig.get();
            if first_run.replace(false) || seq != last_focus_seq.get() {
                last_focus_seq.set(seq);
                focus_sink.focus();
            }
        });
        // The first effect run can happen before the element ref is bound to the
        // mounted input; retry once on the next frame (cancelled on unmount).
        let focus_after_mount = sink.clone();
        spawn(async move {
            next_frame().await;
            focus_after_mount.focus();
        });
    }

    let mv_term = Rc::clone(&term);
    let mv_gesture = Rc::clone(&gesture);
    let mv_drag = Rc::clone(&drag);
    let mv_link_buf = Rc::clone(&link_buf);
    let mv_hover_cache = Rc::clone(&hover_link_cache);
    let mv_last_cell = Rc::clone(&last_cell);
    let mv_cell_at = cell_at.clone();
    let mv_g_geom = gesture_geom;
    let mv_g_pos = gesture_pos;
    let mv_report = report_mouse.clone();
    let mv_in_sb = in_scrollbar_track.clone();
    let mv_sb_state = scrollbar_state.clone();
    let mv_smooth = Rc::clone(&smooth);
    let mv_thumb_y = thumb_y_av.clone();

    let up_term = Rc::clone(&term);
    let up_gesture = Rc::clone(&gesture);
    let up_drag = Rc::clone(&drag);
    let up_pressed_link = Rc::clone(&pressed_link);
    let up_link_buf = Rc::clone(&link_buf);
    let up_cell_at = cell_at;
    let up_report = report_mouse;
    let up_cx = cx.clone();
    let up_in_sb = in_scrollbar_track.clone();
    let up_sb_state = scrollbar_state.clone();
    let up_smooth = Rc::clone(&smooth);
    let up_thumb_y = thumb_y_av.clone();

    let wheel_term = Rc::clone(&term);
    let wheel_smooth = Rc::clone(&smooth);
    let wheel_mouse_enc = Rc::clone(&mouse_encoder);
    let wheel_key_enc = Rc::clone(&encoder);
    let wheel_mouse_geom = mouse_geom;
    let wheel_win32 = props.win32_input;
    let wheel_smooth_prop = props.smooth_scroll;

    view()
        .relative()
        .w_full()
        .h_full()
        .overflow_hidden()
        .focusable(false)
        .cursor(move || pane_cursor.get())
        .bg(move || draw::hsla(theme.get().bg(), 1.0))
        .on_layout(on_layout)
        .on_press_down(move |e: &PressEvent| {
            press_sink.focus();
            if down_in_sb(e.position)
                && let Some((offset, history, rows, h)) = down_sb_state()
                && let Some((top, thumb_h)) = scrollbar_thumb(offset, history, rows, h)
            {
                let y = e.position.y.0;
                let (grab_offset, thumb_top0) = if y >= top && y <= top + thumb_h {
                    (y - top, top)
                } else {
                    let centered = thumb_h * 0.5;
                    let desired_top = y - centered;
                    down_drag_sb(desired_top, thumb_h, true);
                    let track_h = (h - SCROLLBAR_TRACK_INSET_Y * 2.0).max(1.0);
                    let max_top = SCROLLBAR_TRACK_INSET_Y + (track_h - thumb_h).max(0.0);
                    let clamped_top = desired_top.clamp(SCROLLBAR_TRACK_INSET_Y, max_top);
                    (y - clamped_top, clamped_top)
                };
                let anchor_page_y = e.page_position.y.0;
                down_drag.set(Some(DragKind::Scrollbar { grab_offset, thumb_h }));
                sb_drag.set(Some((grab_offset, thumb_h)));
                sb_hover.set(true);
                pane_cursor.set(Cursor::Default);
                // Register window-wide move/up so dragging stays locked to the pointer even
                // after it drifts outside the terminal pane, and never leaves the drag stuck.
                let move_drag_sb = down_drag_sb.clone();
                let end_drag = Rc::clone(&down_drag);
                let end_smooth = Rc::clone(&down_smooth);
                let end_sb_state = down_sb_state.clone();
                let end_thumb_y = down_thumb_y.clone();
                ACTIVE_SB_DRAG.with(|slot| {
                    *slot.borrow_mut() = Some(ActiveSbDrag {
                        id: sb_drag_id,
                        on_move: Box::new(move |page_y: f32| {
                            let thumb_top = thumb_top0 + (page_y - anchor_page_y);
                            move_drag_sb(thumb_top, thumb_h, false);
                        }),
                        on_end: Box::new(move || {
                            if matches!(end_drag.get(), Some(DragKind::Scrollbar { .. })) {
                                end_drag.set(None);
                            }
                            end_smooth.flush_drag_row();
                            sb_drag.set(None);
                            sb_hover.set(false);
                            if let Some((offset, history, rows, h)) = end_sb_state()
                                && let Some((top, _)) = scrollbar_thumb(offset, history, rows, h)
                            {
                                end_thumb_y.set(top);
                            }
                            pane_cursor.set(Cursor::Text);
                        }),
                    });
                });
                return;
            }
            let mods = e.modifiers;
            let (col, row) = down_cell_at(e.position);
            down_pressed_link.take();
            if e.clicks <= 1 {
                let hit = link_at(&down_term, col, row, &mut down_link_buf.borrow_mut());
                if mods.ctrl || mods.cmd {
                    if let Some(h) = hit {
                        down_cx.emit(YardTerminalEvent::OpenLink(h.target.into()));
                        return;
                    }
                } else if let Some(h) = hit
                    && h.plain_click
                    && !mods.shift
                    && !mods.alt
                {
                    *down_pressed_link.borrow_mut() = Some(h);
                }
            }
            let tracking = down_term
                .emu
                .borrow()
                .terminal()
                .is_mouse_tracking()
                .unwrap_or(false);
            if tracking && !mods.shift {
                if down_term
                    .emu
                    .borrow()
                    .terminal()
                    .selection()
                    .ok()
                    .flatten()
                    .is_some()
                {
                    clear_selection(&down_term);
                }
                down_drag.set(Some(DragKind::Report(mouse::Button::Left)));
                down_last_cell.set((col, row));
                down_report(mouse::Action::Press, Some(mouse::Button::Left), &mods, e.position);
                return;
            }
            let (gx, gy) = down_g_pos(e.position);
            {
                let emu = down_term.emu.borrow();
                let t = emu.terminal();
                let Ok(grid) = t.grid_ref(viewport_point(col, row)) else {
                    return;
                };
                if mods.shift && e.clicks <= 1 && t.selection().ok().flatten().is_some() {
                    if let Ok(mut d) = DragEvent::new() {
                        let _ = d.set_position(gx, gy);
                        if let Ok(Some(sel)) =
                            d.apply(&mut down_gesture.borrow_mut(), t, grid, down_g_geom())
                        {
                            let _ = t.set_selection(Some(&sel));
                        }
                    }
                } else if let Ok(mut press) = GPress::new() {
                    let _ = press.set_position(gx, gy);
                    let _ = press.set_time(epoch.elapsed());
                    let _ = press.set_repeat_interval(Duration::from_millis(500));
                    let _ = press.set_repeat_distance(6.0);
                    match press.apply(&mut down_gesture.borrow_mut(), t, grid) {
                        Ok(Some(sel)) => {
                            let _ = t.set_selection(Some(&sel));
                        }
                        _ => {
                            let _ = t.set_selection(None);
                        }
                    }
                }
            }
            down_drag.set(Some(DragKind::Select));
            down_term.invalidate(true);
        })
        .on_mouse_move(move |e: &MouseEvent| {
            if matches!(mv_drag.get(), Some(DragKind::Scrollbar { .. })) {
                if e.pressed_button.is_none() {
                    // Button was released outside capture (e.g. non-client edge): end drag cleanly.
                    mv_drag.set(None);
                    clear_active_sb_if(sb_drag_id);
                    mv_smooth.flush_drag_row();
                    sb_drag.set(None);
                    if let Some((offset, history, rows, h)) = mv_sb_state()
                        && let Some((top, _)) = scrollbar_thumb(offset, history, rows, h)
                    {
                        mv_thumb_y.set(top);
                    }
                    let over_sb = mv_sb_state().is_some() && mv_in_sb(e.position);
                    sb_hover.set(over_sb);
                    pane_cursor.set(if over_sb { Cursor::Default } else { Cursor::Text });
                    return;
                }
                // Position updates come from the root-window global move handler, so
                // dragging keeps working after the pointer leaves the terminal pane.
                if pane_cursor.get_untracked() != Cursor::Default {
                    pane_cursor.set(Cursor::Default);
                }
                return;
            }
            let over_sb = e.pressed_button.is_none()
                && mv_sb_state().is_some()
                && mv_in_sb(e.position);
            if sb_hover.get_untracked() != over_sb {
                sb_hover.set(over_sb);
            }
            let (col, row) = mv_cell_at(e.position);
            let tracking = mv_term
                .emu
                .borrow()
                .terminal()
                .is_mouse_tracking()
                .unwrap_or(false);
            let ctrl_or_cmd = e.modifiers.ctrl || e.modifiers.cmd;
            // In mouse-tracking TUIs (tmux/vim/pi), skip URL scanning unless Ctrl/Cmd is held.
            let link_cursor = if e.pressed_button.is_none() && !over_sb && (ctrl_or_cmd || !tracking) {
                let rev = mv_term.rev.get_untracked();
                let key = (col, row, rev, ctrl_or_cmd, tracking);
                match mv_hover_cache.get() {
                    Some((cc, cr, crev, cctrl, ctrack, cached))
                        if (cc, cr, crev, cctrl, ctrack) == key =>
                    {
                        cached
                    }
                    _ => {
                        let res = match link_at(&mv_term, col, row, &mut mv_link_buf.borrow_mut()) {
                            Some(h) => ctrl_or_cmd || (!tracking && h.plain_click),
                            None => false,
                        };
                        mv_hover_cache.set(Some((col, row, rev, ctrl_or_cmd, tracking, res)));
                        res
                    }
                }
            } else {
                false
            };
            let want = if over_sb {
                Cursor::Default
            } else if link_cursor {
                Cursor::Pointer
            } else {
                Cursor::Text
            };
            if pane_cursor.get_untracked() != want {
                pane_cursor.set(want);
            }
            match mv_drag.get() {
                Some(DragKind::Select) if e.pressed_button.is_some() => {
                    let m = metrics.get_untracked();
                    let rows = mv_term.emu.borrow().rows() as f32;
                    let y = e.position.y.0 - pad.1;
                    if y < 0.0 {
                        mv_term.scroll(-1);
                    } else if y > rows * m.line_h {
                        mv_term.scroll(1);
                    }
                    let (gx, gy) = mv_g_pos(e.position);
                    {
                        let emu = mv_term.emu.borrow();
                        let t = emu.terminal();
                        if let (Ok(grid), Ok(mut d)) =
                            (t.grid_ref(viewport_point(col, row)), DragEvent::new())
                        {
                            let _ = d.set_position(gx, gy);
                            let _ = d.set_rectangle(e.modifiers.alt);
                            if let Ok(Some(sel)) =
                                d.apply(&mut mv_gesture.borrow_mut(), t, grid, mv_g_geom())
                            {
                                let _ = t.set_selection(Some(&sel));
                            }
                        }
                    }
                    mv_term.invalidate(true);
                }
                Some(DragKind::Report(button)) => {
                    if mv_last_cell.get() != (col, row) {
                        mv_last_cell.set((col, row));
                        mv_report(mouse::Action::Motion, Some(button), &e.modifiers, e.position);
                    }
                }
                _ => {
                    if tracking && mv_last_cell.get() != (col, row) {
                        mv_last_cell.set((col, row));
                        mv_report(mouse::Action::Motion, None, &e.modifiers, e.position);
                    }
                }
            }
        })
        .on_mouse_up(move |e: &MouseEvent| {
            match up_drag.take() {
                Some(DragKind::Scrollbar { .. }) => {
                    clear_active_sb_if(sb_drag_id);
                    up_smooth.flush_drag_row();
                    sb_drag.set(None);
                    if let Some((offset, history, rows, h)) = up_sb_state()
                        && let Some((top, _)) = scrollbar_thumb(offset, history, rows, h)
                    {
                        up_thumb_y.set(top);
                    }
                    let over_sb = up_sb_state().is_some() && up_in_sb(e.position);
                    sb_hover.set(over_sb);
                    pane_cursor.set(if over_sb { Cursor::Default } else { Cursor::Text });
                }
                Some(DragKind::Report(button)) => {
                    up_report(mouse::Action::Release, Some(button), &e.modifiers, e.position);
                }
                Some(DragKind::Select) => {
                    let (col, row) = up_cell_at(e.position);
                    {
                        let emu = up_term.emu.borrow();
                        let t = emu.terminal();
                        if let Ok(mut rel) = ReleaseEvent::new() {
                            let _ = rel.apply(
                                &mut up_gesture.borrow_mut(),
                                t,
                                t.grid_ref(viewport_point(col, row)).ok(),
                            );
                        }
                    }
                    up_term.invalidate(true);
                    let sel = selection_text(&up_term);
                    let pressed = up_pressed_link.take();
                    if sel.is_empty()
                        && let Some(hit) = pressed
                        && link_at(&up_term, col, row, &mut up_link_buf.borrow_mut()).as_ref().map(|h| &h.target)
                            == Some(&hit.target)
                    {
                        up_cx.emit(YardTerminalEvent::OpenLink(hit.target.into()));
                    }
                }
                None => {}
            }
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            if sb_drag.get_untracked().is_none() {
                sb_hover.set(false);
                if pane_cursor.get_untracked() != Cursor::Text {
                    pane_cursor.set(Cursor::Text);
                }
            }
        })
        .on_wheel(move |e: &WheelEvent| {
            let lh = metrics.get_untracked().line_h.max(1.0);
            // Positive values scroll up toward older history. Keep raw line counts for
            // TUI mouse/alt-screen reporting, and scale discrete scrollback notches to
            // match `SCROLL_PIXELS_PER_LINE` (100 px per 3-line Windows notch).
            let (raw_lines, scroll_rows, discrete) = match e.delta {
                // `nsh_core::WheelDelta::Lines` is already expressed in lines
                // (Windows `nsh-platform-windows` divides `lines_per_notch() * 16.0` by `16.0`).
                WheelDelta::Lines(p) => (-p.y, wheel_lines_to_rows(p.y, lh), true),
                WheelDelta::Points(p) => (-p.y.0 / lh, -p.y.0 / lh, false),
            };
            if raw_lines == 0.0 {
                return;
            }
            let (tracking, alt, alt_scroll) = {
                let emu = wheel_term.emu.borrow();
                let t = emu.terminal();
                (
                    t.is_mouse_tracking().unwrap_or(false) && !e.modifiers.shift,
                    emu.alt_screen(),
                    emu.mode(Mode::ALT_SCROLL),
                )
            };
            if tracking || (alt && alt_scroll && !e.modifiers.shift) {
                let acc = wheel_smooth.report_acc.get() + raw_lines;
                let whole = acc.trunc();
                wheel_smooth.report_acc.set(acc - whole);
                let n = whole as i32;
                if n == 0 {
                    return;
                }
                if tracking {
                    let button = if n > 0 {
                        mouse::Button::Four
                    } else {
                        mouse::Button::Five
                    };
                    let geom = wheel_mouse_geom();
                    let r = pixel_ratio().max(1.0);
                    let mods = mods_of(&e.modifiers);
                    let px_x = e.position.x.0 * r;
                    let px_y = e.position.y.0 * r;
                    for _ in 0..n.unsigned_abs().min(10) {
                        let report = {
                            let emu = wheel_term.emu.borrow();
                            keys::mouse_report(
                                &mut wheel_mouse_enc.borrow_mut(),
                                emu.terminal(),
                                geom,
                                mouse::Action::Press,
                                Some(button),
                                mods,
                                px_x,
                                px_y,
                            )
                        };
                        if let Some(bytes) = report {
                            wheel_term.send_input(&bytes);
                        }
                    }
                } else {
                    let b = Binding {
                        key: if n > 0 {
                            gkey::Key::ArrowUp
                        } else {
                            gkey::Key::ArrowDown
                        },
                        mods: gkey::Mods::empty(),
                        codepoint: None,
                    };
                    let use_win32 = wheel_win32.get_untracked();
                    for _ in 0..n.unsigned_abs().min(20) {
                        let bytes = {
                            let emu = wheel_term.emu.borrow();
                            keys::encode_with_win32(
                                &mut wheel_key_enc.borrow_mut(),
                                emu.terminal(),
                                &b,
                                use_win32,
                            )
                        };
                        if !bytes.is_empty() {
                            wheel_term.send_input(&bytes);
                        }
                    }
                }
                return;
            }
            wheel_smooth.scroll_by(scroll_rows, discrete && wheel_smooth_prop.get_untracked());
        })
        .child(
            view()
                .absolute()
                .left(px(pad.0))
                .top(px(pad.1))
                .right(px(pad.0))
                .bottom(px(pad.1))
                .overflow_hidden()
                .pointer_events(PointerEvents::None)
                .child(rows_strip),
        )
        .child(
            view()
                .absolute()
                .inset_0()
                .translate_y(move || DefiniteLength::from(px(shift.get())))
                .pointer_events(PointerEvents::None)
                .child(cursor_view),
        )
        .child(comp_view)
        .child(ime_sink)
        .child(scrollbar)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_link_detects_urls_hc_addresses_and_files() {
        let u = "see https://example.com/a?b=1). ok";
        assert_eq!(
            find_link(u, 10),
            Some(LinkHit {
                target: "https://example.com/a?b=1".into(),
                plain_click: true,
            })
        );

        let h1 = "attached remote-host/t16 ready";
        assert_eq!(
            find_link(h1, 14),
            Some(LinkHit {
                target: "hc:remote-host/t16".into(),
                plain_click: false,
            })
        );

        let h2 = "check t52 now";
        assert_eq!(
            find_link(h2, 7),
            Some(LinkHit {
                target: "hc:t52".into(),
                plain_click: false,
            })
        );
        assert_eq!(find_link("to true test", 1), None);

        let f1 = "error at crates/yard-hc/src/lib.rs:28:5:";
        assert_eq!(
            find_link(f1, 20),
            Some(LinkHit {
                target: "file:crates/yard-hc/src/lib.rs:28:5".into(),
                plain_click: false,
            })
        );

        let f2 = r"open C:\work\neo-yard\App.tsx:12";
        assert_eq!(
            find_link(f2, 12),
            Some(LinkHit {
                target: r"file:C:\work\neo-yard\App.tsx:12".into(),
                plain_click: false,
            })
        );

        assert_eq!(
            find_link("read README.md please", 8),
            Some(LinkHit {
                target: "file:README.md".into(),
                plain_click: false,
            })
        );
    }

    #[test]
    fn cursor_glides_only_on_same_grid_after_typing() {
        let at = CursorCell {
            col: 3,
            row: 2,
            grid: (8.0, 17.0, 10.0, 8.0),
        };
        let next = CursorCell { col: 4, ..at };
        assert!(next.glides_from(Some(&at), Duration::ZERO, true));
        assert!(next.glides_from(Some(&at), Duration::from_millis(16), true));
        assert!(!next.glides_from(Some(&at), Duration::from_secs(2), true));
        assert!(!next.glides_from(None, Duration::ZERO, true));
        assert!(!CursorCell {
            grid: (9.0, 20.0, 10.0, 8.0),
            ..next
        }
        .glides_from(Some(&at), Duration::ZERO, true));
        assert!(!next.glides_from(Some(&at), Duration::ZERO, false));
        assert_eq!(at.corner(1.25), (34.4, 42.4));
    }

    #[test]
    fn wheel_notch_matches_100px_argus_curve() {
        let lh = 19.5f32;
        let notch_rows = wheel_lines_to_rows(-3.0, lh);
        assert!((notch_rows * lh - 100.0).abs() < 0.01);

        let settle_rows = SCROLL_SPRING_SETTLE_PX / lh;
        let t0 = Instant::now();
        let seg = GlideSegment::new(0.0, notch_rows, 0.0, 0.0, t0, settle_rows);
        // Settles near ~170 ms (within 0.5 px) and never overshoots.
        assert!(seg.duration > 0.15 && seg.duration < 0.19, "dur={}", seg.duration);

        let (p16, _, _, done16) = seg.sample(t0 + Duration::from_millis(16));
        assert!(!done16);
        assert!((p16 * lh - 6.0).abs() < 0.5, "p16_px={}", p16 * lh);

        let (_, v_peak, _, _) = seg.sample(t0 + Duration::from_micros(36_364));
        assert!(
            (v_peak * lh - 1489.0).abs() < 20.0,
            "v_peak_px_s={}",
            v_peak * lh
        );

        let (p_end, _, _, done_end) = seg.sample(t0 + Duration::from_secs_f32(seg.duration));
        assert!(done_end);
        assert_eq!(p_end, notch_rows);

        // Huge jump is capped cleanly at SCROLL_SPRING_LONGEST_SECS.
        let huge = GlideSegment::new(0.0, 100_000.0 / lh, 0.0, 0.0, t0, settle_rows);
        assert!(huge.duration <= SCROLL_SPRING_LONGEST_SECS);
    }

    #[test]
    fn glide_retarget_carries_motion_and_reverses_without_whip() {
        let lh = 19.5f32;
        let notch = wheel_lines_to_rows(-3.0, lh);
        let settle = SCROLL_SPRING_SETTLE_PX / lh;
        let t0 = Instant::now();

        // Build unconsumed upward wind-up over several rapid ticks.
        let mut seg = GlideSegment::new(0.0, notch, 0.0, 0.0, t0, settle);
        let mut painted = 0.0;
        for step in 1..=5 {
            let now = t0 + Duration::from_millis(step * 12);
            let (pos, vel, _, _) = seg.sample(now);
            painted = pos;
            assert!(vel > 0.0);
            let next = GlideSegment::retarget(Some(&seg), painted, notch, 500.0, now, settle)
                .expect("same-direction tick extends glide");
            assert!(next.to > seg.to);
            assert!(next.motion.rate > 0.0, "expected carried velocity");
            seg = next;
        }
        assert!(seg.to > painted + notch * 2.0);

        // Reverse downward mid-glide: wind-up and momentum drop immediately.
        let turn = t0 + Duration::from_millis(72);
        let (at_turn, _, _, _) = seg.sample(turn);
        let rev = GlideSegment::retarget(Some(&seg), at_turn, -notch, 500.0, turn, settle)
            .expect("reversal starts immediately");
        assert!((rev.to - (at_turn - notch)).abs() < 0.001);
        assert_eq!(rev.motion.rate, 0.0);
        assert_eq!(rev.motion.accel, 0.0);

        let mut prev = at_turn;
        for step in 1..=20 {
            let (y, _, _, done) = rev.sample(turn + Duration::from_millis(step * 10));
            assert!(y <= prev + 0.0001 && y >= rev.to - 0.0001);
            prev = y;
            if done {
                break;
            }
        }
        assert!((prev - rev.to).abs() < 0.0001);
    }
}
