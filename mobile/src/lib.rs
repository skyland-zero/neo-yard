//! Yard Mobile — pure-Rust NSH 0.11.1 native app.
//!
//! 1:1 port of the TS/TSX iOS 26 Liquid Glass mobile UI with direct,
//! zero-serialization `yard-mobile-core` integration.

pub mod anim;
pub mod cache;
pub mod core;
pub mod i18n;
pub mod images;
pub mod models;
pub mod session_status;
pub mod settings;
pub mod state;
pub mod theme;
pub mod ui;
pub mod updater;
pub mod views;

use nsh_core::prelude::*;

use crate::anim::Anim;
use crate::models::{MobileTab, ThemePref};
use crate::state::AppState;
use crate::theme::{ambient_base, ambient_blobs};
use crate::ui::{tab_bar, toast};
use crate::views::{
    add_host_sheet, agent_panel, commit_sheet, context_sheet, image_viewer_sheet,
    model_switch_sheet, new_session_sheet, regen_key_confirm_dialog, rename_host_sheet,
    settings_sheet, tab_action_sheet, tablet_layout, update_sheet,
};
use crate::views::machines::machine_action_sheet;
use crate::views::code_diff::code_diff;
use crate::views::inbox::inbox;
use crate::views::machines::machines;
use crate::ui::detail_drawer::detail_drawer;
use crate::ui::drawer::session_drawer;

#[native_module("yard/mobile")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}

fn ambient_layer(state: &AppState) -> AnyElement {
    let st = state.clone();
    dynamic(move || {
        let p = st.palette.get();
        let glass = st.glass_on.get();
        let style = st.bg_style.get();
        let base = ambient_base(style, glass, p.dark);
        let blobs = ambient_blobs(style, glass, p.dark);
        let layer = match base {
            Some(base) => {
                let blob_views: Vec<View> = blobs
                    .into_iter()
                    .map(|b| {
                        let left = (b.cx * 100.0 - 35.0).clamp(-35.0, 65.0);
                        let top = (b.cy * 100.0 - 35.0).clamp(-35.0, 65.0);
                        view()
                            .absolute()
                            .left(percentage(left / 100.0))
                            .top(percentage(top / 100.0))
                            .w(percentage(0.7))
                            .h(percentage(0.7))
                            .rounded_full()
                            .pointer_events(PointerEvents::None)
                            .bg_radial()
                            .gradient_from(b.color)
                            .gradient_via(crate::theme::with_alpha(b.color, b.color.a * 0.35))
                            .gradient_to(crate::theme::with_alpha(b.color, 0.0))
                            .gradient_from_position(percentage(0.0))
                            .gradient_via_position(percentage(0.45))
                            .gradient_to_position(percentage(0.72))
                    })
                    .collect();
                view()
                    .absolute()
                    .inset_0()
                    .pointer_events(PointerEvents::None)
                    .bg_linear(deg(base.deg))
                    .gradient_from(base.stops[0].0)
                    .gradient_via(base.stops[1].0)
                    .gradient_to(base.stops[2].0)
                    .gradient_from_position(percentage(base.stops[0].1))
                    .gradient_via_position(percentage(base.stops[1].1))
                    .gradient_to_position(percentage(base.stops[2].1))
                    .children(blob_views)
            }
            None => view()
                .absolute()
                .inset_0()
                .pointer_events(PointerEvents::None),
        };
        layer.into_element()
    })
}

fn peer_pane(
    state: &AppState,
    anim: Anim,
    idx: usize,
    tab: MobileTab,
    content: impl IntoElement,
) -> View {
    let st_pe = state.clone();
    let st_z = state.clone();
    view()
        .absolute()
        .inset_0()
        .bind_opacity(&anim.peer_o[idx])
        .bind_translate_x(&anim.peer_x[idx])
        .bind_translate_y(&anim.peer_y[idx])
        .bind_scale(&anim.peer_s[idx])
        .z_index(move || {
            if st_z.active_tab.get() == tab {
                10
            } else {
                1
            }
        })
        .pointer_events(move || {
            if st_pe.active_tab.get() == tab {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .child(content)
}

fn phone_layout(state: &AppState, anim: Anim) -> View {
    let inbox_pane = peer_pane(state, anim, 0, MobileTab::Inbox, inbox(state, anim, false));
    let code_pane = peer_pane(state, anim, 1, MobileTab::Code, code_diff(state, anim, false));
    let machines_pane =
        peer_pane(state, anim, 2, MobileTab::Machines, machines(state, false));

    let st_tabbar_pe = state.clone();
    let st_tabbar_z = state.clone();
    let st_tabbar_bottom = state.clone();
    let tabbar = view()
        .absolute()
        .left_0()
        .right_0()
        .bottom(move || {
            let _ = &st_tabbar_bottom;
            px(safe_area().bottom.0)
        })
        .h(px(80.0))
        .bind_opacity(&anim.tabbar_o)
        .bind_translate_y(&anim.tabbar_y)
        .bind_scale(&anim.tabbar_s)
        .z_index(move || {
            let tab = st_tabbar_z.active_tab.get();
            if tab == MobileTab::Agent
                || (tab == MobileTab::Inbox && st_tabbar_z.inbox_more_open.get())
            {
                5
            } else {
                25
            }
        })
        .pointer_events(move || {
            let tab = st_tabbar_pe.active_tab.get();
            if tab == MobileTab::Agent
                || (tab == MobileTab::Inbox && st_tabbar_pe.inbox_more_open.get())
            {
                PointerEvents::None
            } else {
                PointerEvents::Auto
            }
        })
        .child(tab_bar::floating_tab_bar(state, anim));

    let st_home_bot_vis = state.clone();
    let home_bottom_scrim = crate::ui::edge_scrim(
        state,
        crate::ui::EdgeSide::Bottom,
        false,
        true,
        || safe_area().bottom.0 + 24.0,
        move || {
            let tab = st_home_bot_vis.active_tab.get();
            tab != MobileTab::Agent
                && !(tab == MobileTab::Inbox && st_home_bot_vis.inbox_more_open.get())
        },
    )
    .z_index(24);

    let st_agent_pe = state.clone();
    let st_agent_z = state.clone();
    let agent_pane = view()
        .absolute()
        .inset_0()
        .bind_opacity(&anim.agent_o)
        .bind_translate_y(&anim.agent_y)
        .bind_scale(&anim.agent_s)
        .z_index(move || {
            if st_agent_z.active_tab.get() == MobileTab::Agent {
                30
            } else {
                0
            }
        })
        .pointer_events(move || {
            let in_agent = st_agent_pe.active_tab.get() == MobileTab::Agent;
            let overlay = crate::ui::overlay_open(&st_agent_pe);
            if in_agent && !overlay {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .child(agent_panel(state, anim, false));

    view()
        .flex_1()
        .relative()
        .child(inbox_pane)
        .child(code_pane)
        .child(machines_pane)
        .child(home_bottom_scrim)
        .child(tabbar)
        .child(agent_pane)
}

/// Root Yard Mobile view: adaptive phone/tablet shell with Liquid Glass
/// navigation, agent focus panel, overlays and ambient wallpapers.
#[component]
pub fn App() -> impl IntoElement {
    let state = AppState::new();
    let anim = anim::install(&state);

    // App lifecycle / network path / wake transitions: pause work in the
    // background, revalidate and reconnect immediately on foreground or route
    // changes instead of waiting for keepalive/backoff timers.
    {
        let st = state.clone();
        effect(move || {
            let lifecycle = nsh_core::element::lifecycle();
            let network = nsh_core::element::network();
            let wake = nsh_core::element::wake_count();
            st.schedule_environment_update(lifecycle, network.online(), network.kind, wake);
        });
    }

    // Opening a drawer / sheet / dialog hides the IME so it never stays up
    // behind the overlay. Only on the closed -> open edge: inputs inside an
    // open sheet (terminal compose, add host, commit message…) must be able to
    // raise the keyboard again.
    {
        let st = state.clone();
        let was_open = std::rc::Rc::new(std::cell::Cell::new(false));
        let was_open_effect = was_open.clone();
        effect(move || {
            let open = crate::ui::overlay_open(&st);
            let was = was_open_effect.replace(open);
            if open
                && !was
                && nsh_core::element::try_os().is_some()
                && keyboard_height().0 > 0.0
            {
                dismiss_keyboard();
            }
        });
    }

    // Keep system color scheme (DWM Mica Alt + nsh/base editor/diff themes)
    // in sync with the theme preference.
    {
        let st = state.clone();
        effect(move || {
            let pref = st.theme_pref.get();
            set_color_scheme(match pref {
                ThemePref::Dark => Appearance::Dark,
                ThemePref::Light => Appearance::Light,
                ThemePref::System => Appearance::System,
            });
        });
    }

    // Restore real hosts/sessions on startup: connect every persisted host so
    // terminals opened on the desktop (or a previous mobile run) show up in the
    // Inbox automatically, and keep online hosts' session lists fresh.
    state.bootstrap_startup();

    // Android system back button / predictive back priority stack.
    {
        let st = state.clone();
        on_back_press(move || {
            if st.model_switch_open.get_untracked() {
                st.model_switch_open.set(false);
                return true;
            }
            if st.image_viewer_open.get_untracked() {
                st.close_image_viewer();
                return true;
            }
            if st.context_sheet_open.get_untracked() {
                st.context_sheet_open.set(false);
                return true;
            }
            if st.terminal_compose_open.get_untracked() {
                st.close_terminal_compose();
                return true;
            }
            if st.new_session_dir_picker_open.get_untracked() {
                st.new_session_dir_picker_open.set(false);
                return true;
            }
            if st.new_session_open.get_untracked() {
                st.new_session_open.set(false);
                return true;
            }
            if st.regen_key_confirm_open.get_untracked() {
                st.regen_key_confirm_open.set(false);
                return true;
            }
            if st.update_sheet_open.get_untracked() {
                st.update_sheet_open.set(false);
                return true;
            }
            if st.machine_action_open.get_untracked() {
                st.machine_action_open.set(false);
                return true;
            }
            if st.settings_open.get_untracked() {
                st.settings_open.set(false);
                return true;
            }
            if st.add_host_open.get_untracked() {
                st.add_host_open.set(false);
                return true;
            }
            if st.rename_host_open.get_untracked() {
                st.rename_host_open.set(false);
                return true;
            }
            if st.tab_action_open.get_untracked() {
                st.tab_action_open.set(false);
                return true;
            }
            if st.commit_open.get_untracked() {
                st.commit_open.set(false);
                return true;
            }
            if st.detail_drawer_open.get_untracked() {
                st.detail_drawer_open.set(false);
                return true;
            }
            if st.drawer_open.get_untracked() {
                st.drawer_open.set(false);
                return true;
            }
            if st.active_tab.get_untracked() == MobileTab::Agent {
                st.exit_agent();
                return true;
            }
            if st.active_tab.get_untracked() == MobileTab::Inbox
                && st.inbox_more_open.get_untracked()
            {
                st.close_archived_page();
                return true;
            }
            false
        });
    }

    let st_root = state.clone();
    let st_bg = state.clone();
    let st_pad_left = state.clone();
    let st_pad_right = state.clone();

    let st_layout = state.clone();
    let st_phone = state.clone();
    let layout = when(
        move || window().width.0 >= 700.0,
        move || tablet_layout(&st_layout, anim),
    )
    .otherwise(move || phone_layout(&st_phone, anim));

    let st_drawer = state.clone();
    let st_detail = state.clone();
    let st_add = state.clone();
    let st_rename = state.clone();
    let st_tab_action = state.clone();
    let st_new_session = state.clone();
    let st_settings = state.clone();
    let st_update = state.clone();
    let st_machine_action = state.clone();
    let st_model = state.clone();
    let st_context = state.clone();
    let st_term_compose = state.clone();
    let st_commit = state.clone();
    let st_regen_confirm = state.clone();
    let st_image_viewer = state.clone();
    let st_toast = state.clone();

    view()
        .flex_1()
        .relative()
        .overflow_hidden()
        .style_with(move |s| {
            let p = st_bg.palette.get();
            let _ = &st_root;
            s.bg(p.ground)
        })
        // Phone layouts run edge-to-edge under the status bar and home/nav
        // indicator; tablet keeps its outer safe-area insets inside `tablet_layout`.
        .pl(move || {
            let _ = &st_pad_left;
            px(safe_area().left.0)
        })
        .pr(move || {
            let _ = &st_pad_right;
            px(safe_area().right.0)
        })
        .child(ambient_layer(&state))
        .child(layout)
        .child(session_drawer(&st_drawer, anim))
        .child(detail_drawer(&st_detail, anim))
        .child(add_host_sheet(&st_add, anim.add_sheet))
        .child(rename_host_sheet(&st_rename, anim.rename_sheet))
        .child(tab_action_sheet(&st_tab_action, anim.tab_action_sheet))
        .child(new_session_sheet(&st_new_session, anim.new_session_sheet))
        .child(settings_sheet(&st_settings, anim.settings_sheet))
        .child(update_sheet(&st_update, anim.update_sheet))
        .child(machine_action_sheet(&st_machine_action, anim.machine_action_sheet))
        .child(model_switch_sheet(&st_model, anim.model_sheet))
        .child(context_sheet(&st_context, anim.context_sheet))
        .child(crate::views::terminal::terminal_compose_sheet(
            &st_term_compose,
            anim.term_compose,
        ))
        .child(commit_sheet(&st_commit, anim))
        .child(regen_key_confirm_dialog(&st_regen_confirm, anim.regen_confirm))
        .child(image_viewer_sheet(&st_image_viewer, anim.image_viewer))
        .child(toast::toast(&st_toast, anim))
}

#[cfg(test)]
mod tests {
    #[test]
    fn registry_registers_the_app_component() {
        let registry = crate::registry();
        let specs = registry.specs();
        assert!(
            specs.iter().any(|spec| spec.export == "App"),
            "registry exports: {:?}",
            specs.iter().map(|s| s.export.as_str()).collect::<Vec<_>>()
        );
    }
}
