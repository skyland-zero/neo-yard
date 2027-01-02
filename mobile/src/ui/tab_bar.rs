//! Floating Liquid Glass tab bar: iOS 26 floating capsule with a sliding lens
//! pill, project-aware tabs and the blocked badge on Inbox.

use nsh_core::prelude::*;

use crate::anim::Anim;
use crate::models::{MainTab, MobileTab};
use crate::state::AppState;
use crate::theme::{radius, rgba_u8, with_alpha};
use crate::ui::icons::{IconName, icon};
use crate::ui::{GlassOpts, glass_surface, overlay_open, press_fx};

const ITEMS: [(MainTab, IconName, &str); 3] = [
    (MainTab::Inbox, IconName::Inbox, "tab.inbox"),
    (MainTab::Code, IconName::Code, "tab.code"),
    (MainTab::Machines, IconName::Server, "tab.machines"),
];

fn is_tab_selected(state: &AppState, main: MainTab) -> bool {
    match state.active_tab.get() {
        MobileTab::Agent => state.last_main_tab.get() == main,
        tab => tab == main.to_mobile(),
    }
}

pub fn floating_tab_bar(state: &AppState, anim: Anim) -> View {
    let track_w = anim.tabbar_track_w;

    let st_frost = state.clone();
    let glass_opts = GlassOpts::new(radius::FULL)
        .strong()
        .frosted(move || {
            let tab = st_frost.active_tab.get();
            tab != MobileTab::Agent
                && !(tab == MobileTab::Inbox && st_frost.inbox_more_open.get())
                && !overlay_open(&st_frost)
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
        .w(move || px(crate::anim::tabbar_pill_width(track_w.get())))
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
    for (main, icon_name, label_key) in ITEMS {
        let st_press = state.clone();
        let st_text = state.clone();
        let st_label = state.clone();
        let st_label_t = state.clone();
        let st_a11y = state.clone();
        let st_badge = state.clone();
        let st_badge_paint = state.clone();

        let item = view()
            .role(AccessibilityRole::Button)
            .label(move || st_a11y.t(label_key))
            .flex_1()
            .items_center()
            .justify_center()
            .relative()
            .h(px(52.0))
            .rounded_full()
            .on_press(move || {
                st_press.switch_main_tab(main);
            })
            .child(
                view()
                    .relative()
                    .items_center()
                    .justify_center()
                    .child(icon(icon_name, 19.0, move || {
                        let p = st_text.palette.get();
                        if is_tab_selected(&st_text, main) {
                            p.primary
                        } else {
                            p.fg_secondary
                        }
                    }))
                    .child(when(
                        move || {
                            main == MainTab::Inbox
                                && st_badge.active_tab.get() != MobileTab::Agent
                                && st_badge.counts.get().blocked > 0
                        },
                        move || {
                            view()
                                .absolute()
                                .w(px(7.0))
                                .h(px(7.0))
                                .right(px(-5.0))
                                .top(px(-2.0))
                                .rounded_full()
                                .bg(move || st_badge_paint.palette.get().blocked)
                        },
                    )),
            )
            .child(
                text(move || st_label_t.t(label_key))
                    .font_weight(FontWeight::MEDIUM)
                    .mt(px(2.0))
                    .text_size(px(10.5))
                    .text_color(move || {
                        let p = st_label.palette.get();
                        if is_tab_selected(&st_label, main) {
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
