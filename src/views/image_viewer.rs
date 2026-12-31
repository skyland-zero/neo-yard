//! Standalone image preview pane, SVG Preview/Source wrapper, and Git image diff view
//! (Side by Side, Swipe curtain, and Blink toggle) with crisp canvas transparency checkerboards.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use nsh_core::prelude::*;

struct ActiveImageDrag {
    on_move: Box<dyn Fn(f32, f32)>,
}

thread_local! {
    static IMAGE_DRAG: RefCell<Option<ActiveImageDrag>> = const { RefCell::new(None) };
}

/// Forward root-window mouse movement to any active image pan or Swipe curtain drag.
pub fn handle_global_image_mouse_move(page_x: f32, page_y: f32) {
    IMAGE_DRAG.with(|slot| {
        if let Some(drag) = slot.borrow().as_ref() {
            (drag.on_move)(page_x, page_y);
        }
    });
}

/// Release any active image pan or Swipe curtain drag on global mouse up.
pub fn handle_global_image_mouse_up() {
    IMAGE_DRAG.with(|slot| {
        slot.borrow_mut().take();
    });
}

fn start_image_drag(on_move: impl Fn(f32, f32) + 'static) {
    IMAGE_DRAG.with(|slot| {
        *slot.borrow_mut() = Some(ActiveImageDrag {
            on_move: Box::new(on_move),
        });
    });
}

use crate::state::image::{
    ImageBgMode, ImageDiffMode, ImageMode, format_bytes, format_size_delta, image_format_label,
    step_zoom, svg_data_uri,
};
use crate::state::store::AppState;
use crate::state::types::{AppearanceMode, TabItem};
use crate::ui::glass::{
    card_surface_layer, hover_surface_bg, overlay_bg, overlay_shadow, selected_pill_bg,
    selected_pill_shadow, shadow_overlay,
};
use crate::ui::icons::{IconName, icon};
use crate::ui::sliding_pill::SlidingPillTrack;
use crate::ui::tokens::{
    HOVER_MS, black_a, color_alpha, motion_enabled, rgba_u8, scaled_ms, slate_a, spring_for, tok,
    white_a,
};

/// Draws a crisp pixel-aligned transparency checkerboard or solid backdrop.
fn draw_backdrop(w: f32, h: f32, bg_mode: ImageBgMode, app: AppearanceMode) -> Painter {
    let mut p = Painter::new();
    let rw = w.max(1.0);
    let rh = h.max(1.0);
    match bg_mode {
        ImageBgMode::Dark => {
            return p
                .fill_color(rgba_u8(17, 19, 24, 1.0))
                .fill_rect(px(0.0), px(0.0), px(rw), px(rh));
        }
        ImageBgMode::Light => {
            return p
                .fill_color(rgba_u8(245, 246, 248, 1.0))
                .fill_rect(px(0.0), px(0.0), px(rw), px(rh));
        }
        ImageBgMode::Checker => {}
    }
    let (c_a, c_b) = if app == AppearanceMode::Dark {
        (rgba_u8(34, 37, 43, 1.0), rgba_u8(46, 50, 58, 1.0))
    } else {
        (rgba_u8(232, 235, 240, 1.0), rgba_u8(250, 251, 253, 1.0))
    };
    p = p.fill_color(c_a).fill_rect(px(0.0), px(0.0), px(rw), px(rh));
    let cell = 12.0_f32;
    let cols = (rw / cell).ceil() as i32;
    let rows = (rh / cell).ceil() as i32;
    p = p.fill_color(c_b);
    for row in 0..rows {
        let y = row as f32 * cell;
        let ch = (rh - y).min(cell);
        let start_col = row % 2;
        let mut col = start_col;
        while col < cols {
            let x = col as f32 * cell;
            let cw = (rw - x).min(cell);
            p = p.fill_rect(px(x), px(y), px(cw), px(ch));
            col += 2;
        }
    }
    p
}

/// Computes `(display_w, display_h, effective_zoom)` keeping images crisp and un-stretched in Fit mode.
fn compute_display_size(
    nat_w: f32,
    nat_h: f32,
    vp_w: f32,
    vp_h: f32,
    fit: bool,
    zoom: f32,
) -> (f32, f32, f32) {
    let nw = nat_w.max(1.0);
    let nh = nat_h.max(1.0);
    let eff_zoom = if fit {
        let pad = 48.0_f32;
        let avail_w = (vp_w - pad).max(64.0);
        let avail_h = (vp_h - pad).max(64.0);
        (avail_w / nw).min(avail_h / nh).min(1.0).max(0.05)
    } else {
        zoom.clamp(0.1, 16.0)
    };
    ((nw * eff_zoom).max(1.0), (nh * eff_zoom).max(1.0), eff_zoom)
}

fn seg_pill_btn(
    state: AppState,
    label_key: &'static str,
    is_active: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let active_fn: Rc<dyn Fn() -> bool> = Rc::new(is_active);
    let active_bg = active_fn.clone();
    let active_sh = active_fn.clone();
    let active_fg = active_fn;
    let el_ref = element_ref();
    view()
        .element_ref(&el_ref)
        .role(AccessibilityRole::Button)
        .h(px(20.0))
        .px(px(8.0))
        .rounded_full()
        .items_center()
        .justify_center()
        .bg(move || {
            if active_bg() {
                selected_pill_bg(state.appearance.get(), state.glass_on.get())
            } else {
                black_a(0.0)
            }
        })
        .child(shadow_overlay(999.0, move || {
            if active_sh() {
                selected_pill_shadow(state.appearance.get(), state.glass_on.get())
            } else {
                Vec::new()
            }
        }))
        .transition_colors()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .active(|s| s.scale(0.95))
        .on_press(move || {
            let mode = state.motion_mode.get_untracked();
            if motion_enabled(mode) {
                el_ref.animate_layout(nsh_core::LayoutTransition::spring(spring_for(
                    mode, "snappy",
                )));
            }
            on_press();
        })
        .child(
            text(move || state.t(label_key))
                .text_size(move || px(state.ui_caption_px()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if active_fg() {
                        tok(state.appearance.get(), "foreground")
                    } else {
                        tok(state.appearance.get(), "fg-muted")
                    }
                }),
        )
}

fn sliding_seg_item(
    state: AppState,
    track: &SlidingPillTrack,
    key: &'static str,
    label_key: &'static str,
    is_active: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let el_ref = track.register(key);
    view()
        .element_ref(&el_ref)
        .role(AccessibilityRole::Button)
        .h(px(20.0))
        .px(px(8.0))
        .rounded_full()
        .items_center()
        .justify_center()
        .transition_colors()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .active(|s| s.scale(0.95))
        .on_press(on_press)
        .child(
            text(move || state.t(label_key))
                .text_size(move || px(state.ui_caption_px()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if is_active() {
                        tok(state.appearance.get(), "foreground")
                    } else {
                        tok(state.appearance.get(), "fg-muted")
                    }
                })
                .pointer_events(PointerEvents::None),
        )
}

fn bg_mode_group(state: AppState, bg_mode: Signal<ImageBgMode>) -> impl IntoElement {
    let track = SlidingPillTrack::new(state, 1.0);
    track.bind_active(
        move || {
            Some(match bg_mode.get() {
                ImageBgMode::Checker => "checker".to_owned(),
                ImageBgMode::Dark => "dark".to_owned(),
                ImageBgMode::Light => "light".to_owned(),
            })
        },
        || true,
    );
    view()
        .element_ref(track.container_ref())
        .relative()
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
        .child(track.indicator())
        .child(sliding_seg_item(
            state,
            &track,
            "checker",
            "image.bg.checker",
            move || bg_mode.get() == ImageBgMode::Checker,
            move || bg_mode.set(ImageBgMode::Checker),
        ))
        .child(sliding_seg_item(
            state,
            &track,
            "dark",
            "image.bg.dark",
            move || bg_mode.get() == ImageBgMode::Dark,
            move || bg_mode.set(ImageBgMode::Dark),
        ))
        .child(sliding_seg_item(
            state,
            &track,
            "light",
            "image.bg.light",
            move || bg_mode.get() == ImageBgMode::Light,
            move || bg_mode.set(ImageBgMode::Light),
        ))
}

pub fn image_diff_mode_controls(
    state: AppState,
    diff_mode: Signal<ImageDiffMode>,
    bg_mode: Signal<ImageBgMode>,
    can_compare_both: bool,
) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .when(can_compare_both, |v| {
            let track = SlidingPillTrack::new(state, 1.0);
            track.bind_active(
                move || {
                    Some(match diff_mode.get() {
                        ImageDiffMode::SideBySide => "sbs".to_owned(),
                        ImageDiffMode::Swipe => "swipe".to_owned(),
                        ImageDiffMode::Toggle => "toggle".to_owned(),
                    })
                },
                || true,
            );
            v.child(
                view()
                    .element_ref(track.container_ref())
                    .relative()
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
                    .child(track.indicator())
                    .child(sliding_seg_item(
                        state,
                        &track,
                        "sbs",
                        "image.diff.sideBySide",
                        move || diff_mode.get() == ImageDiffMode::SideBySide,
                        move || diff_mode.set(ImageDiffMode::SideBySide),
                    ))
                    .child(sliding_seg_item(
                        state,
                        &track,
                        "swipe",
                        "image.diff.swipe",
                        move || diff_mode.get() == ImageDiffMode::Swipe,
                        move || diff_mode.set(ImageDiffMode::Swipe),
                    ))
                    .child(sliding_seg_item(
                        state,
                        &track,
                        "toggle",
                        "image.diff.toggle",
                        move || diff_mode.get() == ImageDiffMode::Toggle,
                        move || diff_mode.set(ImageDiffMode::Toggle),
                    )),
            )
        })
        .child(bg_mode_group(state, bg_mode))
}

fn toolbar_icon_btn(
    state: AppState,
    ico: IconName,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    view()
        .role(AccessibilityRole::Button)
        .w(px(22.0))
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
        .active(|s| s.scale(0.92))
        .on_press(on_press)
        .child(icon(ico, 11.0, state.appearance, "fg-secondary"))
}

/// Floating Preview/Source toggle pill used when editing SVG in Source mode.
pub fn svg_mode_pill(state: AppState, tab: &TabItem) -> impl IntoElement {
    let tid_prev = tab.id.clone();
    let tid_src = tab.id.clone();
    let tid_check1 = tab.id.clone();
    let tid_check2 = tab.id.clone();
    let tid_right = tab.id.clone();
    let right_offset = move || {
        let mode = state
            .tabs
            .get()
            .iter()
            .find(|t| t.id == tid_right)
            .map(|t| t.image_mode)
            .unwrap_or(ImageMode::Source);
        let base = if mode == ImageMode::Source && state.editor_minimap.get() {
            crate::views::minimap::MINIMAP_W + 10.0
        } else {
            12.0
        };
        let shift = if state.find_open.get() && mode == ImageMode::Source {
            340.0
        } else {
            0.0
        };
        px(base + shift)
    };
    let track = SlidingPillTrack::new(state, 2.0);
    let tid_track = tid_check1.clone();
    track.bind_active(
        move || {
            let mode = state
                .tabs
                .get()
                .iter()
                .find(|t| t.id == tid_track)
                .map(|t| t.image_mode)
                .unwrap_or(ImageMode::Source);
            Some(match mode {
                ImageMode::Preview => "preview".to_owned(),
                ImageMode::Source => "source".to_owned(),
            })
        },
        || true,
    );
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
        .child(sliding_seg_item(
            state,
            &track,
            "preview",
            "image.mode.preview",
            move || {
                state
                    .tabs
                    .get()
                    .iter()
                    .find(|t| t.id == tid_check1)
                    .is_some_and(|t| t.image_mode == ImageMode::Preview)
            },
            move || state.set_image_mode(&tid_prev, ImageMode::Preview),
        ))
        .child(sliding_seg_item(
            state,
            &track,
            "source",
            "image.mode.source",
            move || {
                state
                    .tabs
                    .get()
                    .iter()
                    .find(|t| t.id == tid_check2)
                    .is_some_and(|t| t.image_mode == ImageMode::Source)
            },
            move || state.set_image_mode(&tid_src, ImageMode::Source),
        ))
}

/// Standalone zoomable/pannable image preview pane (used for both raster files and SVG Preview mode).
pub fn image_preview_pane(state: AppState, tab: TabItem, is_svg: bool) -> impl IntoElement {
    let tab_id = tab.id.clone();
    let tab_id_close = tab.id.clone();
    let tab_id_dims = tab.id.clone();
    let tab_id_mode_prev = tab.id.clone();
    let tab_id_mode_src = tab.id.clone();
    let tab_id_mode_c1 = tab.id.clone();
    let tab_id_mode_c2 = tab.id.clone();
    let path_label = tab.path.clone().unwrap_or_else(|| tab.title.clone());
    let fmt = image_format_label(&path_label);
    let initial_dims = tab.image_dims.map(|(w, h)| (w as f32, h as f32));
    let file_size = tab.image_size;
    let is_truncated = tab.truncated;
    let initial_uri = if is_svg {
        let src_text = state.tab_content(&tab.id).or_else(|| tab.content.clone()).unwrap_or_default();
        Some(svg_data_uri(&src_text))
    } else {
        tab.image_uri.clone()
    };

    let uri_sig = signal(initial_uri);
    let nat_dims = signal(initial_dims);
    let load_failed = signal(false);
    let fit_mode = signal(true);
    let zoom_sig = signal(1.0_f32);
    let bg_mode = signal(ImageBgMode::Checker);
    let vp_size = signal((800.0_f32, 560.0_f32));
    let pan = signal((0.0_f32, 0.0_f32));

    let dragging = Rc::new(Cell::new(false));
    let last_click = Rc::new(Cell::new(Option::<std::time::Instant>::None));
    let cursor_vp = Rc::new(Cell::new(Option::<(f32, f32)>::None));
    let vp_origin = Rc::new(Cell::new((0.0_f32, 0.0_f32)));
    let tab_id_ext = tab.id.clone();

    // React to live external reload updates for raster tabs.
    let last_reload = Rc::new(Cell::new(tab.reload_seq));
    if !is_svg {
        let tid_rel = tab_id.clone();
        effect(move || {
            let cur = state.tabs.get().into_iter().find(|t| t.id == tid_rel);
            if let Some(t) = cur
                && t.reload_seq != last_reload.get()
            {
                last_reload.set(t.reload_seq);
                let next_uri = t.image_uri;
                spawn(async move {
                    uri_sig.set(next_uri);
                    load_failed.set(false);
                });
            }
        });
    }

    let apply_zoom = move |next: f32| {
        fit_mode.set(false);
        zoom_sig.set(next.clamp(0.1, 16.0));
    };

    let apply_zoom_at = {
        let cursor_vp = cursor_vp.clone();
        move |next: f32| {
            let (nw, nh) = nat_dims.get_untracked().unwrap_or((512.0, 512.0));
            let (vw, vh) = vp_size.get_untracked();
            let old_eff = compute_display_size(
                nw,
                nh,
                vw,
                vh,
                fit_mode.get_untracked(),
                zoom_sig.get_untracked(),
            )
            .2;
            let new_eff = next.clamp(0.1, 16.0);
            if let Some((mx, my)) = cursor_vp.get() {
                let (px_old, py_old) = pan.get_untracked();
                let rx = mx - vw * 0.5 - px_old;
                let ry = my - vh * 0.5 - py_old;
                let scale = new_eff / old_eff.max(0.001);
                pan.set((mx - vw * 0.5 - rx * scale, my - vh * 0.5 - ry * scale));
            }
            fit_mode.set(false);
            zoom_sig.set(new_eff);
        }
    };

    let vp_origin_layout = vp_origin.clone();
    let vp_origin_move = vp_origin.clone();
    let cursor_move = cursor_vp.clone();
    let drag_down = dragging.clone();
    let drag_up = dragging.clone();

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
            } else if cmd && (e.key == "=" || e.key == "+") {
                let cur = compute_display_size(
                    nat_dims.get_untracked().map(|d| d.0).unwrap_or(512.0),
                    nat_dims.get_untracked().map(|d| d.1).unwrap_or(512.0),
                    vp_size.get_untracked().0,
                    vp_size.get_untracked().1,
                    fit_mode.get_untracked(),
                    zoom_sig.get_untracked(),
                )
                .2;
                apply_zoom(step_zoom(cur, true));
            } else if cmd && e.key == "-" {
                let cur = compute_display_size(
                    nat_dims.get_untracked().map(|d| d.0).unwrap_or(512.0),
                    nat_dims.get_untracked().map(|d| d.1).unwrap_or(512.0),
                    vp_size.get_untracked().0,
                    vp_size.get_untracked().1,
                    fit_mode.get_untracked(),
                    zoom_sig.get_untracked(),
                )
                .2;
                apply_zoom(step_zoom(cur, false));
            } else if cmd && e.key == "0" {
                fit_mode.set(true);
                pan.set((0.0, 0.0));
            } else if cmd && e.key == "1" {
                fit_mode.set(false);
                zoom_sig.set(1.0);
                pan.set((0.0, 0.0));
            }
        })
        // Top metadata & controls bar (30px, matches diff_pane header bar)
        .child(
            view()
                .h(px(30.0))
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
                        .child(icon(IconName::Image, 12.0, state.appearance, "fg-muted"))
                        .child(
                            text(move || {
                                let dim = nat_dims
                                    .get()
                                    .map(|(w, h)| format!("{} × {}", w.round() as u32, h.round() as u32))
                                    .unwrap_or_default();
                                let sz = format_bytes(file_size);
                                if dim.is_empty() {
                                    format!("{fmt} · {sz}")
                                } else {
                                    format!("{fmt} · {dim} · {sz}")
                                }
                            })
                            .text_size(move || px(state.ui_small_px()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || tok(state.appearance.get(), "fg-secondary"))
                            .number_of_lines(1),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        // Zoom controls
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(2.0))
                                .rounded_full()
                                .p(px(1.0))
                                .bg(move || {
                                    if state.appearance.get() == AppearanceMode::Dark {
                                        white_a(0.06)
                                    } else {
                                        slate_a(0.06)
                                    }
                                })
                                .child(toolbar_icon_btn(state, IconName::Minus, move || {
                                    let (nw, nh) = nat_dims.get_untracked().unwrap_or((512.0, 512.0));
                                    let (vw, vh) = vp_size.get_untracked();
                                    let eff = compute_display_size(
                                        nw,
                                        nh,
                                        vw,
                                        vh,
                                        fit_mode.get_untracked(),
                                        zoom_sig.get_untracked(),
                                    )
                                    .2;
                                    apply_zoom(step_zoom(eff, false));
                                }))
                                .child(
                                    view()
                                        .min_w(px(40.0))
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            text(move || {
                                                let (nw, nh) = nat_dims.get().unwrap_or((512.0, 512.0));
                                                let (vw, vh) = vp_size.get();
                                                let eff = compute_display_size(
                                                    nw,
                                                    nh,
                                                    vw,
                                                    vh,
                                                    fit_mode.get(),
                                                    zoom_sig.get(),
                                                )
                                                .2;
                                                format!("{}%", (eff * 100.0).round() as i32)
                                            })
                                            .text_size(move || px(state.ui_caption_px()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || tok(state.appearance.get(), "foreground")),
                                        ),
                                )
                                .child(toolbar_icon_btn(state, IconName::Plus, move || {
                                    let (nw, nh) = nat_dims.get_untracked().unwrap_or((512.0, 512.0));
                                    let (vw, vh) = vp_size.get_untracked();
                                    let eff = compute_display_size(
                                        nw,
                                        nh,
                                        vw,
                                        vh,
                                        fit_mode.get_untracked(),
                                        zoom_sig.get_untracked(),
                                    )
                                    .2;
                                    apply_zoom(step_zoom(eff, true));
                                })),
                        )
                        // Fit / 1:1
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
                                .child(seg_pill_btn(
                                    state,
                                    "image.fit",
                                    move || fit_mode.get(),
                                    move || {
                                        fit_mode.set(true);
                                        pan.set((0.0, 0.0));
                                    },
                                ))
                                .child(seg_pill_btn(
                                    state,
                                    "image.actual",
                                    move || !fit_mode.get() && (zoom_sig.get() - 1.0).abs() < 0.01,
                                    move || {
                                        fit_mode.set(false);
                                        zoom_sig.set(1.0);
                                        pan.set((0.0, 0.0));
                                    },
                                )),
                        )
                        // Backdrop toggle
                        .child(bg_mode_group(state, bg_mode))
                        // Open externally (local directly; SSH downloads to temp cache first)
                        .child(
                            view()
                                .role(AccessibilityRole::Button)
                                .h(px(20.0))
                                .px(px(8.0))
                                .rounded_full()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .transition_colors()
                                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                .hover(move |s| {
                                    s.bg(hover_surface_bg(
                                        state.appearance.get_untracked(),
                                        state.glass_on.get_untracked(),
                                    ))
                                })
                                .active(|s| s.scale(0.95))
                                .on_press(move || state.open_tab_externally(&tab_id_ext))
                                .child(icon(IconName::ExternalLink, 10.5, state.appearance, "fg-secondary"))
                                .child(
                                    text(move || state.t("image.openExternal"))
                                        .text_size(move || px(state.ui_caption_px()))
                                        .text_color(move || tok(state.appearance.get(), "fg-secondary")),
                                ),
                        )
                        // SVG Preview / Source toggle
                        .when(is_svg, |v| {
                            v.child(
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
                                    .child(seg_pill_btn(
                                        state,
                                        "image.mode.preview",
                                        move || {
                                            state
                                                .tabs
                                                .get()
                                                .iter()
                                                .find(|t| t.id == tab_id_mode_c1)
                                                .is_some_and(|t| t.image_mode == ImageMode::Preview)
                                        },
                                        move || state.set_image_mode(&tab_id_mode_prev, ImageMode::Preview),
                                    ))
                                    .child(seg_pill_btn(
                                        state,
                                        "image.mode.source",
                                        move || {
                                            state
                                                .tabs
                                                .get()
                                                .iter()
                                                .find(|t| t.id == tab_id_mode_c2)
                                                .is_some_and(|t| t.image_mode == ImageMode::Source)
                                        },
                                        move || state.set_image_mode(&tab_id_mode_src, ImageMode::Source),
                                    )),
                            )
                        }),
                ),
        )
        // Main canvas viewport
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .relative()
                .overflow_hidden()
                .on_layout(move |b: &Bounds<Points>| {
                    let w = b.size.width.0;
                    let h = b.size.height.0;
                    vp_origin_layout.set((b.origin.x.0, b.origin.y.0));
                    if w > 4.0 && h > 4.0 {
                        let prev = vp_size.get_untracked();
                        if (w - prev.0).abs() > 1.0 || (h - prev.1).abs() > 1.0 {
                            vp_size.set((w, h));
                        }
                    }
                })
                .on_wheel(move |e: &WheelEvent| {
                    let dy = match e.delta {
                        WheelDelta::Lines(p) => p.y,
                        WheelDelta::Points(p) => p.y.0 / 32.0,
                    };
                    if dy.abs() < 0.001 {
                        return;
                    }
                    let (nw, nh) = nat_dims.get_untracked().unwrap_or((512.0, 512.0));
                    let (vw, vh) = vp_size.get_untracked();
                    let cur = compute_display_size(
                        nw,
                        nh,
                        vw,
                        vh,
                        fit_mode.get_untracked(),
                        zoom_sig.get_untracked(),
                    )
                    .2;
                    apply_zoom_at(step_zoom(cur, dy > 0.0));
                })
                .on_press_down(move |e: &PressEvent| {
                    if !fit_mode.get_untracked() {
                        drag_down.set(true);
                        let ax = e.page_position.x.0;
                        let ay = e.page_position.y.0;
                        let (p0x, p0y) = pan.get_untracked();
                        start_image_drag(move |mx, my| {
                            pan.set((p0x + (mx - ax), p0y + (my - ay)));
                        });
                    }
                    let now = std::time::Instant::now();
                    if let Some(prev) = last_click.get()
                        && now.duration_since(prev).as_millis() < 320
                    {
                        last_click.set(None);
                        if fit_mode.get_untracked() {
                            fit_mode.set(false);
                            zoom_sig.set(1.0);
                            pan.set((0.0, 0.0));
                        } else {
                            fit_mode.set(true);
                            pan.set((0.0, 0.0));
                        }
                        return;
                    }
                    last_click.set(Some(now));
                })
                .on_mouse_move(move |e: &MouseEvent| {
                    let (ox, oy) = vp_origin_move.get();
                    cursor_move.set(Some((e.page_position.x.0 - ox, e.page_position.y.0 - oy)));
                })
                .on_mouse_up(move |_: &MouseEvent| {
                    drag_up.set(false);
                    handle_global_image_mouse_up();
                })
                .child(dynamic(move || {
                    if is_truncated {
                        let sz = format_bytes(file_size);
                        return view()
                            .flex_1()
                            .w_full()
                            .h_full()
                            .items_center()
                            .justify_center()
                            .gap(px(8.0))
                            .child(icon(IconName::Alert, 20.0, state.appearance, "status-blocked"))
                            .child(
                                text(move || state.tf("image.tooLarge", &[("size", &sz)]))
                                    .text_size(move || px(state.ui_text_px()))
                                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
                            )
                            .into_element();
                    }
                    let Some(uri) = uri_sig.get() else {
                        return view()
                            .flex_1()
                            .w_full()
                            .h_full()
                            .items_center()
                            .justify_center()
                            .gap(px(8.0))
                            .child(icon(IconName::Alert, 20.0, state.appearance, "fg-muted"))
                            .child(
                                text(move || state.t("image.decodeFailed"))
                                    .text_size(move || px(state.ui_text_px()))
                                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
                            )
                            .into_element();
                    };
                    if load_failed.get() {
                        return view()
                            .flex_1()
                            .w_full()
                            .h_full()
                            .items_center()
                            .justify_center()
                            .gap(px(8.0))
                            .child(icon(IconName::Alert, 20.0, state.appearance, "fg-muted"))
                            .child(
                                text(move || state.t("image.decodeFailed"))
                                    .text_size(move || px(state.ui_text_px()))
                                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
                            )
                            .into_element();
                    }
                    let (vw, vh) = vp_size.get();
                    let (nw, nh) = nat_dims.get().unwrap_or((vw.min(640.0), vh.min(480.0)));
                    let (dw, dh, _) = compute_display_size(
                        nw,
                        nh,
                        vw,
                        vh,
                        fit_mode.get(),
                        zoom_sig.get(),
                    );
                    let (px_off, py_off) = pan.get();
                    let left = (vw - dw) * 0.5 + px_off;
                    let top = (vh - dh) * 0.5 + py_off;
                    let bg = bg_mode.get();
                    let tid_cb = tab_id_dims.clone();

                    view()
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(dw))
                        .h(px(dh))
                        .rounded(px(4.0))
                        .overflow_hidden()
                        .border_1()
                        .border_color(move || {
                            if state.appearance.get() == AppearanceMode::Dark {
                                white_a(0.10)
                            } else {
                                slate_a(0.12)
                            }
                        })
                        .child(
                            canvas(move || draw_backdrop(dw, dh, bg, state.appearance.get()))
                                .absolute()
                                .inset_0()
                                .pointer_events(PointerEvents::None),
                        )
                        .child(
                            image(uri)
                                .w(px(dw))
                                .h(px(dh))
                                .object_fit(ResizeMode::Contain)
                                .on_load(move |sz: &Size<DevicePixels>| {
                                    let w = sz.width.0.max(0) as u32;
                                    let h = sz.height.0.max(0) as u32;
                                    if w > 0 && h > 0 {
                                        let next = (w as f32, h as f32);
                                        if nat_dims.get_untracked() != Some(next) {
                                            nat_dims.set(Some(next));
                                        }
                                        state.set_tab_image_dims(&tid_cb, w, h);
                                    }
                                })
                                .on_error(move |_: &str| {
                                    load_failed.set(true);
                                }),
                        )
                        .into_element()
                })),
        )
}

fn diff_image_card(
    state: AppState,
    label_key: &'static str,
    accent_token: &'static str,
    uri: Option<String>,
    size_bytes: u64,
    bg_mode: Signal<ImageBgMode>,
) -> impl IntoElement {
    let dims = signal::<Option<(u32, u32)>>(None);
    let failed = signal(false);
    let box_size = signal((320.0_f32, 320.0_f32));

    view()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .flex_col()
        .gap(px(6.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(6.0))
                .child(
                    view()
                        .px(px(7.0))
                        .py(px(1.0))
                        .rounded_full()
                        .bg(move || color_alpha(tok(state.appearance.get(), accent_token), 0.14))
                        .child(
                            text(move || state.t(label_key))
                                .text_size(move || px(state.ui_caption_px()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || tok(state.appearance.get(), accent_token)),
                        ),
                )
                .child(
                    text(move || {
                        let d = dims
                            .get()
                            .map(|(w, h)| format!("{w} × {h} · "))
                            .unwrap_or_default();
                        format!("{d}{}", format_bytes(size_bytes))
                    })
                    .text_size(move || px(state.ui_caption_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
                ),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .rounded(px(8.0))
                .overflow_hidden()
                .relative()
                .border_1()
                .border_color(move || {
                    if state.appearance.get() == AppearanceMode::Dark {
                        white_a(0.08)
                    } else {
                        slate_a(0.10)
                    }
                })
                .on_layout(move |b: &Bounds<Points>| {
                    let w = b.size.width.0;
                    let h = b.size.height.0;
                    if w > 4.0 && h > 4.0 {
                        let prev = box_size.get_untracked();
                        if (w - prev.0).abs() > 1.0 || (h - prev.1).abs() > 1.0 {
                            box_size.set((w, h));
                        }
                    }
                })
                .child(
                    canvas(move || {
                        let (w, h) = box_size.get();
                        draw_backdrop(w, h, bg_mode.get(), state.appearance.get())
                    })
                    .absolute()
                    .inset_0()
                    .pointer_events(PointerEvents::None),
                )
                .child(match uri {
                    Some(u) => view()
                        .flex_1()
                        .w_full()
                        .h_full()
                        .p(px(16.0))
                        .items_center()
                        .justify_center()
                        .child(dynamic(move || {
                            if failed.get() {
                                text(move || state.t("image.decodeFailed"))
                                    .text_size(move || px(state.ui_small_px()))
                                    .text_color(move || tok(state.appearance.get(), "fg-muted"))
                                    .into_element()
                            } else {
                                image(u.clone())
                                    .w_full()
                                    .h_full()
                                    .object_fit(ResizeMode::Contain)
                                    .on_load(move |sz: &Size<DevicePixels>| {
                                        let w = sz.width.0.max(0) as u32;
                                        let h = sz.height.0.max(0) as u32;
                                        if w > 0 && h > 0 {
                                            dims.set(Some((w, h)));
                                        }
                                    })
                                    .on_error(move |_: &str| failed.set(true))
                                    .into_element()
                            }
                        }))
                        .into_element(),
                    None => view()
                        .flex_1()
                        .w_full()
                        .h_full()
                        .items_center()
                        .justify_center()
                        .child(
                            text(move || state.t("image.decodeFailed"))
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-muted")),
                        )
                        .into_element(),
                }),
        )
}

/// Interactive body for image Git diffs (Side by Side, Swipe curtain, or Blink toggle).
pub fn image_diff_pane_body(
    state: AppState,
    tab: &TabItem,
    diff_mode: Signal<ImageDiffMode>,
    bg_mode: Signal<ImageBgMode>,
) -> impl IntoElement {
    let old_uri = tab.diff_old_image_uri.clone();
    let new_uri = tab.diff_new_image_uri.clone();
    let old_size = tab.diff_old_size;
    let new_size = tab.diff_new_size;
    let has_head = tab.diff_has_head;
    let exists_working = tab.diff_exists_working;
    let is_truncated = tab.diff_truncated;

    let swipe_ratio = signal(0.5_f32);
    let swipe_box = signal((640.0_f32, 420.0_f32));
    let show_after = signal(true);
    let swiping = Rc::new(Cell::new(false));

    if is_truncated && old_uri.is_none() && new_uri.is_none() {
        return view()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .child(icon(IconName::Alert, 20.0, state.appearance, "status-blocked"))
            .child(
                text(move || state.t("image.diff.tooLarge"))
                    .text_size(move || px(state.ui_text_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
            )
            .into_element();
    }

    // Added-only image
    if !has_head && exists_working {
        return view()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .p(px(14.0))
            .child(diff_image_card(
                state,
                "image.diff.added",
                "git-add",
                new_uri,
                new_size,
                bg_mode,
            ))
            .into_element();
    }

    // Deleted-only image
    if has_head && !exists_working {
        return view()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .p(px(14.0))
            .child(diff_image_card(
                state,
                "image.diff.removed",
                "git-del",
                old_uri,
                old_size,
                bg_mode,
            ))
            .into_element();
    }

    let delta_str = format_size_delta(old_size, new_size);
    let unchanged = old_uri.is_some() && old_uri == new_uri;

    view()
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .flex_col()
        .p(px(14.0))
        .gap(px(10.0))
        .when(unchanged, |v| {
            v.child(
                view().flex_row().items_center().child(
                    view()
                        .h(px(24.0))
                        .px(px(10.0))
                        .rounded(px(6.0))
                        .flex_row()
                        .items_center()
                        .bg(move || {
                            if state.appearance.get() == AppearanceMode::Dark {
                                white_a(0.05)
                            } else {
                                slate_a(0.05)
                            }
                        })
                        .child(
                            text(move || state.t("image.diff.noChange"))
                                .text_size(move || px(state.ui_caption_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-muted")),
                        ),
                ),
            )
        })
        .child(dynamic(move || {
            let mode = diff_mode.get();
            match mode {
                ImageDiffMode::SideBySide => view()
                    .flex_1()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .flex_row()
                    .gap(px(12.0))
                    .child(diff_image_card(
                        state,
                        "image.diff.head",
                        "git-del",
                        old_uri.clone(),
                        old_size,
                        bg_mode,
                    ))
                    .child(diff_image_card(
                        state,
                        "image.diff.working",
                        "git-add",
                        new_uri.clone(),
                        new_size,
                        bg_mode,
                    ))
                    .into_element(),
                ImageDiffMode::Swipe => {
                    let sw_down = swiping.clone();
                    let sw_up = swiping.clone();
                    let old_u = old_uri.clone();
                    let new_u = new_uri.clone();
                    let d_str = delta_str.clone();

                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .px(px(4.0))
                                .child(
                                    text(move || {
                                        format!("{}  ←  {}  →  {}", state.t("image.diff.head"), d_str, state.t("image.diff.working"))
                                    })
                                    .text_size(move || px(state.ui_caption_px()))
                                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
                                ),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_h(px(0.0))
                                .min_w(px(0.0))
                                .rounded(px(8.0))
                                .overflow_hidden()
                                .relative()
                                .cursor(Cursor::ColResize)
                                .border_1()
                                .border_color(move || {
                                    if state.appearance.get() == AppearanceMode::Dark {
                                        white_a(0.08)
                                    } else {
                                        slate_a(0.10)
                                    }
                                })
                                .on_layout(move |b: &Bounds<Points>| {
                                    let w = b.size.width.0;
                                    let h = b.size.height.0;
                                    if w > 8.0 && h > 8.0 {
                                        let prev = swipe_box.get_untracked();
                                        if (w - prev.0).abs() > 1.0 || (h - prev.1).abs() > 1.0 {
                                            swipe_box.set((w, h));
                                        }
                                    }
                                })
                                .on_press_down(move |e: &PressEvent| {
                                    sw_down.set(true);
                                    let ax = e.page_position.x.0;
                                    let ar = swipe_ratio.get_untracked();
                                    let w = swipe_box.get_untracked().0.max(1.0);
                                    start_image_drag(move |mx, _| {
                                        let next = (ar + (mx - ax) / w).clamp(0.02, 0.98);
                                        swipe_ratio.set(next);
                                    });
                                })
                                .on_mouse_up(move |_: &MouseEvent| {
                                    sw_up.set(false);
                                    handle_global_image_mouse_up();
                                })
                                .child(
                                    canvas(move || {
                                        let (w, h) = swipe_box.get();
                                        draw_backdrop(w, h, bg_mode.get(), state.appearance.get())
                                    })
                                    .absolute()
                                    .inset_0()
                                    .pointer_events(PointerEvents::None),
                                )
                                // New (Working) layer fills entire frame
                                .when_some(new_u, |v, u| {
                                    v.child(
                                        image(u)
                                            .absolute()
                                            .left(px(0.0))
                                            .top(px(0.0))
                                            .w(move || px(swipe_box.get().0))
                                            .h(move || px(swipe_box.get().1))
                                            .object_fit(ResizeMode::Contain)
                                            .pointer_events(PointerEvents::None),
                                    )
                                })
                                // Old (HEAD) layer clipped by left split width
                                .when_some(old_u, |v, u| {
                                    v.child(
                                        view()
                                            .absolute()
                                            .left(px(0.0))
                                            .top(px(0.0))
                                            .h_full()
                                            .overflow_hidden()
                                            .w(move || px(swipe_box.get().0 * swipe_ratio.get()))
                                            .pointer_events(PointerEvents::None)
                                            .child(
                                                image(u)
                                                    .absolute()
                                                    .left(px(0.0))
                                                    .top(px(0.0))
                                                    .w(move || px(swipe_box.get().0))
                                                    .h(move || px(swipe_box.get().1))
                                                    .object_fit(ResizeMode::Contain),
                                            ),
                                    )
                                })
                                // Crisp 1:1 divider line + handle knob
                                .child(
                                    view()
                                        .absolute()
                                        .top(px(0.0))
                                        .bottom(px(0.0))
                                        .w(px(2.0))
                                        .left(move || px(swipe_box.get().0 * swipe_ratio.get() - 1.0))
                                        .bg(move || tok(state.appearance.get(), "primary"))
                                        .pointer_events(PointerEvents::None)
                                        .child(
                                            view()
                                                .absolute()
                                                .w(px(22.0))
                                                .h(px(36.0))
                                                .left(px(-10.0))
                                                .top(move || px(swipe_box.get().1 * 0.5 - 18.0))
                                                .rounded_full()
                                                .items_center()
                                                .justify_center()
                                                .child(card_surface_layer(
                                                    999.0,
                                                    move || {
                                                        overlay_bg(
                                                            state.appearance.get(),
                                                            state.glass_on.get(),
                                                            false,
                                                        )
                                                    },
                                                    move || {
                                                        overlay_shadow(
                                                            state.appearance.get(),
                                                            state.glass_on.get(),
                                                            false,
                                                        )
                                                    },
                                                ))
                                                .child(
                                                    text("↔")
                                                        .text_size(px(11.0))
                                                        .text_color(move || {
                                                            tok(state.appearance.get(), "foreground")
                                                        }),
                                                ),
                                        ),
                                ),
                        )
                        .into_element()
                }
                ImageDiffMode::Toggle => {
                    let old_u = old_uri.clone();
                    let new_u = new_uri.clone();
                    let d_str = delta_str.clone();
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .px(px(4.0))
                                .child(
                                    view()
                                        .role(AccessibilityRole::Button)
                                        .px(px(10.0))
                                        .h(px(22.0))
                                        .rounded_full()
                                        .items_center()
                                        .justify_center()
                                        .bg(move || {
                                            let tok_name = if show_after.get() {
                                                "git-add"
                                            } else {
                                                "git-del"
                                            };
                                            color_alpha(tok(state.appearance.get(), tok_name), 0.16)
                                        })
                                        .on_press(move || show_after.set(!show_after.get_untracked()))
                                        .child(
                                            text(move || {
                                                if show_after.get() {
                                                    state.t("image.diff.showAfter")
                                                } else {
                                                    state.t("image.diff.showBefore")
                                                }
                                            })
                                            .text_size(move || px(state.ui_caption_px()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || {
                                                let tok_name = if show_after.get() {
                                                    "git-add"
                                                } else {
                                                    "git-del"
                                                };
                                                tok(state.appearance.get(), tok_name)
                                            }),
                                        ),
                                )
                                .child(
                                    text(d_str)
                                        .text_size(move || px(state.ui_caption_px()))
                                        .text_color(move || tok(state.appearance.get(), "fg-muted")),
                                ),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_h(px(0.0))
                                .min_w(px(0.0))
                                .rounded(px(8.0))
                                .overflow_hidden()
                                .relative()
                                .cursor(Cursor::Pointer)
                                .border_1()
                                .border_color(move || {
                                    if state.appearance.get() == AppearanceMode::Dark {
                                        white_a(0.08)
                                    } else {
                                        slate_a(0.10)
                                    }
                                })
                                .on_layout(move |b: &Bounds<Points>| {
                                    let w = b.size.width.0;
                                    let h = b.size.height.0;
                                    if w > 4.0 && h > 4.0 {
                                        let prev = swipe_box.get_untracked();
                                        if (w - prev.0).abs() > 1.0 || (h - prev.1).abs() > 1.0 {
                                            swipe_box.set((w, h));
                                        }
                                    }
                                })
                                .on_press(move || show_after.set(!show_after.get_untracked()))
                                .child(
                                    canvas(move || {
                                        let (w, h) = swipe_box.get();
                                        draw_backdrop(w, h, bg_mode.get(), state.appearance.get())
                                    })
                                    .absolute()
                                    .inset_0()
                                    .pointer_events(PointerEvents::None),
                                )
                                .child(dynamic(move || {
                                    let active_uri = if show_after.get() {
                                        new_u.clone()
                                    } else {
                                        old_u.clone()
                                    };
                                    match active_uri {
                                        Some(u) => view()
                                            .flex_1()
                                            .w_full()
                                            .h_full()
                                            .p(px(16.0))
                                            .items_center()
                                            .justify_center()
                                            .child(image(u).w_full().h_full().object_fit(ResizeMode::Contain))
                                            .into_element(),
                                        None => view().into_element(),
                                    }
                                })),
                        )
                        .into_element()
                }
            }
        }))
        .into_element()
}
