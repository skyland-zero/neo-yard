//! Floating Liquid Glass tab bar: iOS 26 floating capsule with a sliding lens
//! pill, project-aware tabs and the blocked badge on Inbox.

use nsh_core::prelude::*;

use crate::anim::Anim;
use crate::models::{MainTab, MobileTab};
use crate::state::AppState;
use crate::theme::{FONT_MONO, radius, rgba_u8, with_alpha};
use crate::ui::{GlassOpts, glass_surface, overlay_open, press_fx};

const ITEMS: [(MobileTab, &str, &str); 4] = [
    (MobileTab::Inbox, "▣", "收件箱"),
    (MobileTab::Agent, "▸_", "终端"),
    (MobileTab::Code, "</>", "代码"),
    (MobileTab::Machines, "☰", "主机"),
];

pub fn floating_tab_bar(state: &AppState, anim: Anim) -> View {
    let track_w = anim.tabbar_track_w;

    let st_frost = state.clone();
    let glass_opts = GlassOpts::new(radius::FULL)
        .strong()
        .interactive()
        .native_glass()
        .frosted(move || {
            st_frost.active_tab.get() != MobileTab::Agent && !overlay_open(&st_frost)
        });

    // Sliding Liquid Glass lens droplet matching iOS 26 TabView: subtle
    // translucent tint inside the unobstructed AGSL Liquid Glass capsule.
    let st_lens = state.clone();
    let lens = view()
        .absolute()
        .left(px(4.0))
        .top(px(4.0))
        .h(px(52.0))
        .rounded_full()
        .pointer_events(PointerEvents::None)
        .w(move || px(((track_w.get() - 8.0) / 4.0).max(60.0)))
        .bind_translate_x(&anim.tabbar_pill_x)
        .style_with(move |s| {
            let p = st_lens.palette.get();
            let glass = st_lens.glass_on.get();
            let bg = if p.dark {
                rgba_u8(255, 255, 255, 0.16)
            } else if glass {
                rgba_u8(120, 120, 128, 0.14)
            } else {
                with_alpha(p.primary, 0.14)
            };
            s.bg(bg).border(px(0.0)).shadow(Vec::new())
        });

    let mut item_views: Vec<View> = Vec::with_capacity(ITEMS.len());
    for (tab, glyph, label) in ITEMS {
        let st_press = state.clone();
        let st_text = state.clone();
        let st_label = state.clone();
        let st_badge = state.clone();
        let st_badge_paint = state.clone();

        let item = view()
            .role(AccessibilityRole::Button)
            .label(label)
            .flex_1()
            .items_center()
            .justify_center()
            .relative()
            .h(px(52.0))
            .rounded_full()
            .on_press(move || {
                if let Some(main) = MainTab::from_mobile(tab) {
                    st_press.switch_main_tab(main);
                } else {
                    st_press.active_tab.set(tab);
                }
            })
            .child(
                view()
                    .relative()
                    .items_center()
                    .justify_center()
                    .child(
                        text(glyph)
                            .font_family(FONT_MONO)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(13.0))
                            .text_color(move || {
                                let p = st_text.palette.get();
                                if st_text.active_tab.get() == tab {
                                    p.primary
                                } else {
                                    p.fg_secondary
                                }
                            }),
                    )
                    .child(when(
                        move || {
                            tab == MobileTab::Inbox
                                && st_badge.active_tab.get() != MobileTab::Agent
                                && st_badge.counts.get().blocked > 0
                        },
                        move || {
                            view()
                                .absolute()
                                .w(px(7.0))
                                .h(px(7.0))
                                .right(px(-7.0))
                                .top(px(-2.0))
                                .rounded_full()
                                .bg(move || st_badge_paint.palette.get().blocked)
                        },
                    )),
            )
            .child(
                text(label)
                    .font_weight(FontWeight::MEDIUM)
                    .mt(px(2.0))
                    .text_size(px(10.5))
                    .text_color(move || {
                        let p = st_label.palette.get();
                        if st_label.active_tab.get() == tab {
                            p.primary
                        } else {
                            p.fg_secondary
                        }
                    }),
            );

        item_views.push(press_fx(item, state, 0.92, 1.0));
    }

    let st_layout = state.clone();
    let glass = glass_surface(
        state,
        glass_opts,
        view()
            .relative()
            .flex_row()
            .items_center()
            .p(px(4.0))
            .h(px(60.0))
            .child(lens)
            .children(item_views),
    )
    .h(px(60.0))
    .on_layout(move |frame: &Bounds<Points>| {
        if frame.size.width.0 > 120.0 {
            let _ = &st_layout;
            track_w.set(frame.size.width.0);
        }
    });

    view()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .px(px(14.0))
        .pb(px(10.0))
        .pt(px(10.0))
        .z_index(25)
        .pointer_events(PointerEvents::BoxNone)
        .child(glass)
}
