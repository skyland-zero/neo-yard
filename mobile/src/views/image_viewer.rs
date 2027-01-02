//! Full-screen Liquid Glass image viewer overlay.
//!
//! Opens immediately with the cached thumbnail so there is zero blank flash,
//! and only downloads the full-resolution original over SSH when the user
//! explicitly taps "查看原图".

use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use crate::images::{format_bytes_short, format_image_meta};
use crate::state::{AppState, ImageFullState, ImageThumbState, image_cache_key};
use crate::theme::{HOVER_MS, rgba_u8, scaled_ms, with_alpha};
use crate::ui::icons::{IconName, icon};
use crate::ui::{GlassOpts, GlassTint, glass_surface, press_fx};

pub fn image_viewer_sheet(state: &AppState, progress: AnimatedValue) -> AnyElement {
    let zoomed = signal(false);
    let mounted = signal(false);

    // Reset zoom on open and keep mounted during the close spring so there is
    // no abrupt hard-cut when dismissing.
    {
        let st_z = state.clone();
        let z = zoomed;
        let m = mounted;
        let seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
        effect(move || {
            let open = st_z.image_viewer_open.get();
            let anim_on = crate::theme::motion_enabled(st_z.motion_mode.get_untracked());
            let g = seq.get().wrapping_add(1);
            seq.set(g);
            let seq_ref = seq.clone();
            let st_check = st_z.clone();
            spawn(async move {
                if seq_ref.get() != g {
                    return;
                }
                if open {
                    z.set(false);
                    m.set(true);
                } else if anim_on {
                    timer(std::time::Duration::from_millis(220)).await;
                    if seq_ref.get() == g && !st_check.image_viewer_open.get_untracked() {
                        m.set(false);
                    }
                } else {
                    m.set(false);
                }
            });
        });
    }

    let st_render = state.clone();
    dynamic(move || {
        if !mounted.get() {
            return None;
        }
        Some(render_image_viewer_overlay(&st_render, &progress, zoomed))
    })
    .into_element()
}

fn render_image_viewer_overlay(
    state: &AppState,
    progress: &AnimatedValue,
    zoomed: Signal<bool>,
) -> AnyElement {
    let st_pe = state.clone();
    let st_top = state.clone();
    let st_stage = state.clone();
    let st_bottom = state.clone();

    view()
        .absolute()
        .inset_0()
        .z_index(120)
        .flex_col()
        .bg(rgba_u8(6, 8, 12, 0.96))
        .pointer_events(move || {
            if st_pe.image_viewer_open.get() {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .bind_opacity(progress)
        .child(dynamic(move || {
            let target = st_top.image_viewer_target.get()?;
            let key = image_cache_key(&target.host_id, &target.path);
            let thumb = st_top.chat_image_thumbs.with(|m| m.get(&key).cloned());
            let full = st_top.chat_image_fulls.with(|m| m.get(&key).cloned());
            let subtitle = match (full.as_ref(), thumb.as_ref()) {
                (
                    Some(ImageFullState::Ready { size, .. }),
                    Some(ImageThumbState::Ready {
                        orig_width,
                        orig_height,
                        ..
                    }),
                ) => format_image_meta(*orig_width, *orig_height, *size),
                (
                    _,
                    Some(ImageThumbState::Ready {
                        orig_width,
                        orig_height,
                        orig_size,
                        ..
                    }),
                ) => format_image_meta(*orig_width, *orig_height, *orig_size),
                (Some(ImageFullState::Ready { size, .. }), _) => format_bytes_short(*size),
                _ => String::new(),
            };
            let st_close = st_top.clone();
            let st_close_lbl = st_top.clone();
            Some(
                view()
                    .w(relative(1.0))
                    .pt(move || px(safe_area().top.0 + 10.0))
                    .pb(px(10.0))
                    .px(px(14.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_col()
                            .gap(px(1.5))
                            .child(
                                text(target.title)
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .number_of_lines(1)
                                    .text_color(rgba_u8(248, 250, 252, 0.96)),
                            )
                            .when(!subtitle.is_empty(), |col| {
                                col.child(
                                    text(subtitle)
                                        .text_size(px(11.5))
                                        .number_of_lines(1)
                                        .text_color(rgba_u8(203, 213, 225, 0.72)),
                                )
                            }),
                    )
                    .child(press_fx(
                        glass_surface(
                            &st_top,
                            GlassOpts::new(crate::theme::radius::FULL)
                                .interactive()
                                .tint_with(|| GlassTint::Colored {
                                    dark: 0.24,
                                    light: 0.24,
                                }),
                            icon(IconName::Close, 16.0, || rgba_u8(248, 250, 252, 0.96)),
                        )
                        .role(AccessibilityRole::Button)
                        .label(move || st_close_lbl.t("common.close"))
                        .w(px(36.0))
                        .h(px(36.0))
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .on_press(move || st_close.close_image_viewer()),
                        &st_top,
                        0.92,
                        1.0,
                    )),
            )
        }))
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w(relative(1.0))
                .items_center()
                .justify_center()
                .child(dynamic(move || {
                    let target = st_stage.image_viewer_target.get()?;
                    let key = image_cache_key(&target.host_id, &target.path);
                    let thumb = st_stage.chat_image_thumbs.with(|m| m.get(&key).cloned());
                    let full = st_stage.chat_image_fulls.with(|m| m.get(&key).cloned());
                    let active_uri = match full.as_ref() {
                        Some(ImageFullState::Ready { uri, .. }) => Some(uri.clone()),
                        _ => match thumb.as_ref() {
                            Some(ImageThumbState::Ready { uri, .. }) => Some(uri.clone()),
                            _ => None,
                        },
                    };
                    if let Some(uri) = active_uri {
                        let st_motion = st_stage.clone();
                        let img = image(ImageSrc::from(uri))
                            .object_fit(nsh_core::ResizeMode::Contain)
                            .w(move || {
                                let base = (window().width.0 - 16.0).max(200.0);
                                px(if zoomed.get() { base * 2.0 } else { base })
                            })
                            .h(move || {
                                let base = (window().height.0 - 180.0).max(240.0);
                                px(if zoomed.get() { base * 2.0 } else { base })
                            })
                            .transition()
                            .duration(move || scaled_ms(st_motion.motion_mode.get(), HOVER_MS));
                        return Some(
                            scroll()
                                .flex_1()
                                .w(relative(1.0))
                                .child(
                                    view()
                                        .role(AccessibilityRole::Button)
                                        .w(relative(1.0))
                                        .min_h(move || px((window().height.0 - 180.0).max(240.0)))
                                        .items_center()
                                        .justify_center()
                                        .on_press(move || zoomed.update(|v| *v = !*v))
                                        .child(img),
                                )
                                .into_element(),
                        );
                    }
                    let msg_key = match (full.as_ref(), thumb.as_ref()) {
                        (Some(ImageFullState::Loading), _) | (_, Some(ImageThumbState::Loading)) => {
                            "image.loading"
                        }
                        (Some(ImageFullState::Failed(_)), _) => "image.loadFailed",
                        (_, Some(ImageThumbState::Unsupported)) => "image.thumbUnsupported",
                        (_, Some(ImageThumbState::Failed(_))) => "image.loadFailed",
                        _ => "image.loading",
                    };
                    let st_msg = st_stage.clone();
                    let st_btn = st_stage.clone();
                    let host_dl = target.host_id.clone();
                    let path_dl = target.path.clone();
                    let show_btn = matches!(
                        (full.as_ref(), thumb.as_ref()),
                        (Some(ImageFullState::Failed(_)), _)
                            | (_, Some(ImageThumbState::Unsupported | ImageThumbState::Failed(_)))
                    );
                    Some(
                        view()
                            .px(px(28.0))
                            .py(px(22.0))
                            .rounded(px(16.0))
                            .border_curve(BorderCurve::Continuous)
                            .border_1()
                            .border_color(rgba_u8(255, 255, 255, 0.14))
                            .bg(rgba_u8(20, 24, 32, 0.92))
                            .items_center()
                            .gap(px(10.0))
                            .child(icon(IconName::Image, 28.0, || {
                                rgba_u8(148, 163, 184, 0.85)
                            }))
                            .child(
                                text(move || st_msg.t(msg_key))
                                    .text_size(px(13.0))
                                    .text_center()
                                    .text_color(rgba_u8(226, 232, 240, 0.90)),
                            )
                            .when(show_btn, |v| {
                                let st_btn_lbl = st_btn.clone();
                                v.child(
                                    view()
                                        .role(AccessibilityRole::Button)
                                        .h(px(34.0))
                                        .px(px(16.0))
                                        .rounded_full()
                                        .items_center()
                                        .justify_center()
                                        .bg({
                                            let st_btn_bg = st_btn.clone();
                                            move || st_btn_bg.palette.get().primary
                                        })
                                        .on_press(move || st_btn.load_full_image(&host_dl, &path_dl))
                                        .child(
                                            text(move || st_btn_lbl.t("image.viewOriginal"))
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(rgba_u8(255, 255, 255, 1.0)),
                                        ),
                                )
                            })
                            .into_element(),
                    )
                })),
        )
        .child(dynamic(move || {
            let target = st_bottom.image_viewer_target.get()?;
            let key = image_cache_key(&target.host_id, &target.path);
            let thumb = st_bottom.chat_image_thumbs.with(|m| m.get(&key).cloned());
            let full = st_bottom.chat_image_fulls.with(|m| m.get(&key).cloned());
            let orig_size = match thumb.as_ref() {
                Some(ImageThumbState::Ready { orig_size, .. }) => *orig_size,
                _ => 0,
            };
            let size_suffix = format_bytes_short(orig_size);
            let host_dl = target.host_id.clone();
            let path_dl = target.path.clone();
            let st_act = st_bottom.clone();
            let st_lbl = st_bottom.clone();

            let action_el = match full.as_ref() {
                Some(ImageFullState::Loading) => view()
                    .h(px(36.0))
                    .px(px(16.0))
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .bg(rgba_u8(255, 255, 255, 0.14))
                    .child(
                        text(move || st_lbl.t("image.loadingOriginal"))
                            .text_size(px(13.0))
                            .text_color(rgba_u8(226, 232, 240, 0.92)),
                    )
                    .into_element(),
                Some(ImageFullState::Ready { size, .. }) => {
                    let s = format_bytes_short(*size);
                    let zoom_lbl = if zoomed.get() {
                        st_lbl.t("image.fitScreen")
                    } else {
                        st_lbl.t("image.zoomIn")
                    };
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            view()
                                .h(px(32.0))
                                .px(px(12.0))
                                .rounded_full()
                                .items_center()
                                .justify_center()
                                .bg(with_alpha(st_lbl.palette.get().done, 0.22))
                                .border_1()
                                .border_color(with_alpha(st_lbl.palette.get().done, 0.45))
                                .child(
                                    text(if s.is_empty() {
                                        st_lbl.t("image.originalLoaded").to_owned()
                                    } else {
                                        format!("{} · {s}", st_lbl.t("image.originalLoaded"))
                                    })
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgba_u8(240, 253, 244, 0.96)),
                                ),
                        )
                        .child(
                            view()
                                .role(AccessibilityRole::Button)
                                .h(px(32.0))
                                .px(px(12.0))
                                .rounded_full()
                                .items_center()
                                .justify_center()
                                .bg(rgba_u8(255, 255, 255, 0.14))
                                .on_press(move || zoomed.update(|v| *v = !*v))
                                .child(
                                    text(zoom_lbl)
                                        .text_size(px(12.0))
                                        .text_color(rgba_u8(248, 250, 252, 0.92)),
                                ),
                        )
                        .into_element()
                }
                Some(ImageFullState::Failed(_)) => view()
                    .role(AccessibilityRole::Button)
                    .h(px(36.0))
                    .px(px(16.0))
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .bg(st_act.palette.get().error)
                    .on_press(move || st_act.load_full_image(&host_dl, &path_dl))
                    .child(
                        text(move || st_lbl.t("image.retryOriginal"))
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgba_u8(255, 255, 255, 1.0)),
                    )
                    .into_element(),
                None => {
                    let label = if size_suffix.is_empty() {
                        st_lbl.t("image.viewOriginal").to_owned()
                    } else {
                        format!("{} · {size_suffix}", st_lbl.t("image.viewOriginal"))
                    };
                    press_fx(
                        view()
                            .role(AccessibilityRole::Button)
                            .h(px(38.0))
                            .px(px(18.0))
                            .rounded_full()
                            .items_center()
                            .justify_center()
                            .bg(move || st_act.palette.get().primary)
                            .on_press(move || st_act.load_full_image(&host_dl, &path_dl))
                            .child(
                                text(label)
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgba_u8(255, 255, 255, 1.0)),
                            ),
                        &st_bottom,
                        0.94,
                        1.0,
                    )
                    .into_element()
                }
            };

            Some(
                view()
                    .w(relative(1.0))
                    .pt(px(10.0))
                    .pb(move || px(safe_area().bottom.0 + 16.0))
                    .px(px(16.0))
                    .items_center()
                    .justify_center()
                    .child(action_el),
            )
        }))
        .into_element()
}
