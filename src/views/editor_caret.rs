//! Apple-style smooth editor caret overlay (`UITextCursorView` / `NSTextInsertionIndicator`).
//!
//! - Uses `EditorStyles.caret` (`display: None`) to hide `nsh_base::Editor`'s hard-blinking
//!   native caret during single-caret editing, while falling back to native carets automatically
//!   for multi-cursor selections (`selections.len() > 1`).
//! - Places the overlay directly via `EditorApi::caret_bounds()` (exact glyph/ligature/CJK/fold/
//!   soft-wrap coordinates) and clips against the measured text origin so horizontal scrolling
//!   never draws the caret over the line-number gutter.
//! - Follows Apple's insertion indicator motion model:
//!   - Smooth opacity fade blink when idle (`~500ms` solid dwell, fade out `200ms`, dim `180ms`,
//!     fade in `180ms`, solid `420ms`).
//!   - Immediately cancels blink and holds solid (`1.0`) on focus, typing, or cursor movement.
//!   - Short spring glide (`snappy_spring`) for local cursor moves; instant 1:1 tracking while
//!     scrolling, on initial placement, or on large jumps.
//!   - Respects `motion_enabled(mode)` (`MotionMode::Off` and OS `reduce_motion()`): snaps with
//!     zero glide and holds a non-blinking solid caret.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use nsh_base::editor::{EditorPosition, EditorRange, EditorSelection, EditorStyles};
use nsh_base::text_view::PartStyle;
use nsh_core::animation::Easing;
use nsh_core::element::{Style, StyleRefinement};
use nsh_core::prelude::*;

use crate::state::store::AppState;
use crate::ui::tokens::{motion_enabled, spring_for, tok};

const CARET_W: f32 = 2.0;
const GLIDE_MAX_DX: f32 = 260.0;
const GLIDE_MAX_DY: f32 = 240.0;
const BLINK_INITIAL_DWELL_MS: u64 = 500;
const BLINK_FADE_OUT_MS: f32 = 200.0;
const BLINK_OFF_DWELL_MS: u64 = 180;
const BLINK_FADE_IN_MS: f32 = 180.0;
const BLINK_ON_DWELL_MS: u64 = 420;

/// Returns whether a caret transition from `prev` to `next` should smoothly glide
/// instead of snapping immediately.
pub fn should_glide(
    prev: Option<(f32, f32)>,
    next: (f32, f32),
    is_scroll: bool,
    motion_on: bool,
) -> bool {
    if !motion_on || is_scroll {
        return false;
    }
    let Some((px, py)) = prev else {
        return false;
    };
    let dx = (next.0 - px).abs();
    let dy = (next.1 - py).abs();
    if dx < 0.25 && dy < 0.25 {
        return false;
    }
    dx <= GLIDE_MAX_DX && dy <= GLIDE_MAX_DY
}

/// Checks whether the caret box lies inside the visible text area (excluding the gutter).
pub fn caret_in_viewport(
    x: f32,
    y: f32,
    h: f32,
    min_text_x: f32,
    vp_w: f32,
    vp_h: f32,
) -> bool {
    x >= min_text_x && x <= vp_w + 1.0 && y + h > 0.0 && y < vp_h
}

#[derive(Clone)]
pub struct EditorCaretController {
    state: AppState,
    ed_ref: ComponentRef<nsh_base::Editor>,
    x_av: AnimatedValue,
    y_av: AnimatedValue,
    opacity_av: AnimatedValue,
    caret_h: Signal<f32>,
    ready: Signal<bool>,
    multi_cursor: Signal<bool>,
    focused: Rc<Cell<bool>>,
    alive: Rc<Cell<bool>>,
    in_view: Rc<Cell<bool>>,
    last_pos: Rc<Cell<Option<(f32, f32)>>>,
    min_text_x: Rc<Cell<f32>>,
    viewport: Rc<Cell<(f32, f32)>>,
    blink_gen: Rc<Cell<u64>>,
    sync_gen: Rc<Cell<u64>>,
}

impl EditorCaretController {
    pub fn new(state: AppState, ed_ref: ComponentRef<nsh_base::Editor>) -> Self {
        let alive = Rc::new(Cell::new(true));
        let alive_drop = alive.clone();
        let blink_gen = Rc::new(Cell::new(0u64));
        let blink_drop = blink_gen.clone();
        cleanup(move || {
            alive_drop.set(false);
            blink_drop.set(blink_drop.get().wrapping_add(1));
        });

        let initial_h = state.editor_line_height_px_untracked().max(12.0);
        Self {
            state,
            ed_ref,
            x_av: animated_value(0.0),
            y_av: animated_value(0.0),
            opacity_av: animated_value(0.0),
            caret_h: signal(initial_h),
            ready: signal(false),
            multi_cursor: signal(false),
            focused: Rc::new(Cell::new(false)),
            alive,
            in_view: Rc::new(Cell::new(false)),
            last_pos: Rc::new(Cell::new(None)),
            min_text_x: Rc::new(Cell::new(0.0)),
            viewport: Rc::new(Cell::new((800.0, 600.0))),
            blink_gen,
            sync_gen: Rc::new(Cell::new(0)),
        }
    }

    /// Reactive `EditorStyles` that hides the native hard-blinking caret only while
    /// our single-caret overlay is ready and active.
    pub fn styles(&self) -> EditorStyles {
        if self.ready.get() && !self.multi_cursor.get() {
            let mut s = EditorStyles::default();
            s.caret = Some(PartStyle(Style::from(
                StyleRefinement::default().hidden(),
            )));
            s
        } else {
            EditorStyles::default()
        }
    }

    /// GPU-driven caret overlay node; mount inside the editor's `relative().overflow_hidden()` wrapper.
    pub fn overlay(&self) -> impl IntoElement {
        let state = self.state;
        let caret_h = self.caret_h;
        let x_av = self.x_av.clone();
        let y_av = self.y_av.clone();
        let opacity_av = self.opacity_av.clone();
        view()
            .absolute()
            .left_0()
            .top_0()
            .w(px(CARET_W))
            .h(move || px(caret_h.get()))
            .rounded_full()
            .pointer_events(PointerEvents::None)
            .bind_translate_x(&x_av)
            .bind_translate_y(&y_av)
            .bind_opacity(&opacity_av)
            .bg(move || tok(state.appearance.get(), "foreground"))
    }

    pub fn on_focus(&self) {
        self.focused.set(true);
        self.sync_now(false, true);
        self.schedule_refetch(false);
    }

    pub fn on_blur(&self) {
        self.focused.set(false);
        self.stop_blink(0.0);
    }

    pub fn on_scroll(&self, vp_w: f32, vp_h: f32) {
        if vp_w > 1.0 && vp_h > 1.0 {
            self.viewport.set((vp_w, vp_h));
        }
        // Keep the caret glued 1:1 to scrolled text without gliding or resetting blink.
        self.sync_now(true, false);
    }

    pub fn on_text_change(&self) {
        self.sync_now(false, true);
        self.schedule_refetch(true);
    }

    pub fn on_selection_change(&self, sels: &[EditorSelection]) {
        let is_multi = sels.len() > 1;
        if self.multi_cursor.get_untracked() != is_multi {
            self.multi_cursor.set(is_multi);
        }
        if is_multi {
            self.in_view.set(false);
            self.stop_blink(0.0);
            return;
        }
        self.sync_now(false, true);
        self.schedule_refetch(false);
    }

    fn stop_blink(&self, target_opacity: f32) {
        self.blink_gen.set(self.blink_gen.get().wrapping_add(1));
        self.opacity_av.stop();
        self.opacity_av.set(target_opacity);
    }

    fn schedule_refetch(&self, restart_blink: bool) {
        let g = self.sync_gen.get().wrapping_add(1);
        self.sync_gen.set(g);
        let this = self.clone();
        spawn(async move {
            next_frame().await;
            if !this.alive.get() || this.sync_gen.get() != g {
                return;
            }
            this.sync_now(false, restart_blink);
        });
    }

    fn sync_now(&self, is_scroll: bool, restart_blink: bool) {
        if !self.alive.get() {
            return;
        }
        let Some(api) = self.ed_ref.api::<nsh_base::EditorApi>() else {
            return;
        };
        let sels = api.selections();
        let is_multi = sels.len() > 1;
        if self.multi_cursor.get_untracked() != is_multi {
            self.multi_cursor.set(is_multi);
        }
        if is_multi {
            self.in_view.set(false);
            self.stop_blink(0.0);
            return;
        }
        let Some(cb) = api.caret_bounds() else {
            return;
        };
        if !self.ready.get_untracked() {
            self.ready.set(true);
        }

        // Recover exact left edge of the text column (gutter + content padding)
        // so horizontally scrolled carets never paint over line numbers.
        if !is_scroll || self.min_text_x.get() <= 0.0 {
            let line = sels.last().map(|s| s.head.line).unwrap_or(0);
            let scroll_x = api.scroll_offset().x.0;
            let p0 = EditorPosition::new(line, 0);
            if let Some(b0) = api
                .range_bounds(EditorRange::new(p0, p0))
                .into_iter()
                .next()
            {
                let text_left = (b0.bounds.origin.x.0 + scroll_x - CARET_W * 0.5).max(0.0);
                self.min_text_x.set(text_left);
            }
        }

        let next_x = cb.bounds.origin.x.0;
        let next_y = cb.bounds.origin.y.0;
        let next_h = cb.bounds.size.height.0.max(12.0);
        if (next_h - self.caret_h.get_untracked()).abs() > 0.5 {
            self.caret_h.set(next_h);
        }

        let (vp_w, vp_h) = self.viewport.get();
        let visible = caret_in_viewport(next_x, next_y, next_h, self.min_text_x.get(), vp_w, vp_h);
        let prev_visible = self.in_view.replace(visible);

        let mode = self.state.motion_mode.get_untracked();
        let motion_on = untracked(|| motion_enabled(mode));
        let prev = self.last_pos.get();
        self.last_pos.set(Some((next_x, next_y)));

        if should_glide(prev, (next_x, next_y), is_scroll, motion_on) && prev_visible && visible {
            let sp = spring_for(mode, "snappy");
            self.x_av.spring(next_x, sp);
            self.y_av.spring(next_y, sp);
        } else {
            self.x_av.stop();
            self.y_av.stop();
            self.x_av.set(next_x);
            self.y_av.set(next_y);
        }

        if !self.focused.get() || !visible {
            self.stop_blink(0.0);
            return;
        }
        if restart_blink || !prev_visible {
            self.restart_blink();
        }
    }

    fn restart_blink(&self) {
        let g = self.blink_gen.get().wrapping_add(1);
        self.blink_gen.set(g);
        self.opacity_av.stop();
        self.opacity_av.set(1.0);

        let mode = self.state.motion_mode.get_untracked();
        if !untracked(|| motion_enabled(mode)) {
            // Respect `MotionMode::Off` and OS `reduce_motion()` by staying solid.
            return;
        }

        let this = self.clone();
        spawn(async move {
            timer(Duration::from_millis(BLINK_INITIAL_DWELL_MS)).await;
            while this.alive.get()
                && this.blink_gen.get() == g
                && this.focused.get()
                && this.in_view.get()
                && !this.multi_cursor.get_untracked()
            {
                let cur_mode = this.state.motion_mode.get_untracked();
                if !untracked(|| motion_enabled(cur_mode)) {
                    this.opacity_av.stop();
                    this.opacity_av.set(1.0);
                    return;
                }
                this.opacity_av
                    .timing(0.0, BLINK_FADE_OUT_MS, Easing::EaseInOut);
                timer(Duration::from_millis(
                    BLINK_FADE_OUT_MS as u64 + BLINK_OFF_DWELL_MS,
                ))
                .await;
                if !this.alive.get() || this.blink_gen.get() != g {
                    return;
                }
                this.opacity_av
                    .timing(1.0, BLINK_FADE_IN_MS, Easing::EaseInOut);
                timer(Duration::from_millis(
                    BLINK_FADE_IN_MS as u64 + BLINK_ON_DWELL_MS,
                ))
                .await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glide_only_applies_to_local_non_scroll_moves_with_motion_on() {
        assert!(!should_glide(None, (10.0, 20.0), false, true));
        assert!(!should_glide(Some((10.0, 20.0)), (18.0, 20.0), true, true));
        assert!(!should_glide(Some((10.0, 20.0)), (18.0, 20.0), false, false));
        assert!(!should_glide(Some((10.0, 20.0)), (10.1, 20.0), false, true));
        assert!(should_glide(Some((10.0, 20.0)), (18.0, 20.0), false, true));
        assert!(should_glide(Some((10.0, 20.0)), (10.0, 60.0), false, true));
        assert!(!should_glide(Some((10.0, 20.0)), (10.0, 400.0), false, true));
        assert!(!should_glide(Some((10.0, 20.0)), (320.0, 20.0), false, true));
    }

    #[test]
    fn caret_clips_against_gutter_and_viewport_bounds() {
        assert!(caret_in_viewport(60.0, 0.0, 20.0, 59.0, 600.0, 400.0));
        assert!(!caret_in_viewport(50.0, 0.0, 20.0, 59.0, 600.0, 400.0));
        assert!(!caret_in_viewport(60.0, -20.0, 20.0, 59.0, 600.0, 400.0));
        assert!(!caret_in_viewport(60.0, 400.0, 20.0, 59.0, 600.0, 400.0));
        assert!(!caret_in_viewport(605.0, 0.0, 20.0, 59.0, 600.0, 400.0));
        assert!(caret_in_viewport(60.0, -10.0, 20.0, 59.0, 600.0, 400.0));
    }
}
