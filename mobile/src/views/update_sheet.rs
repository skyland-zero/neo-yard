//! Localized Liquid Glass bottom sheet for checking, downloading (with live
//! progress bar, speed, resume and mirror -> GitHub fallback), verifying,
//! granting Android install permission, and launching the package installer.

use nsh_core::prelude::*;

use crate::models::{AgentStatus, UpdateChannel, UpdateFailureStage, UpdateState};
use crate::state::AppState;
use crate::theme::{FONT_MONO, HOVER_MS, radius, scaled_ms, white_a, with_alpha};
use crate::ui::icons::{IconName, icon};
use crate::ui::status_indicator::status_indicator;
use crate::ui::{CardRim, PillTone, bottom_sheet_sized_dyn, content_card, press_fx};
use crate::updater::{format_bytes, format_relative_time, format_speed, progress_fraction, progress_percent};

fn channel_label(state: &AppState, ch: UpdateChannel) -> &'static str {
    match ch {
        UpdateChannel::Mirror => state.t("update.channelMirror"),
        UpdateChannel::GitHub => state.t("update.channelGitHub"),
    }
}

fn pill_btn(
    state: &AppState,
    label: impl Fn() -> &'static str + 'static,
    tone: PillTone,
    primary_fill: bool,
    on_press: impl Fn() + 'static,
) -> View {
    let st_bg = state.clone();
    let st_fg = state.clone();
    let st_motion = state.clone();
    press_fx(
        view()
            .role(AccessibilityRole::Button)
            .flex_row()
            .items_center()
            .justify_center()
            .h(px(38.0))
            .px(px(16.0))
            .rounded_full()
            .border_curve(BorderCurve::Circular)
            .border_1()
            .style_with(move |s| {
                let p = st_bg.palette.get();
                let (bg, border) = if primary_fill {
                    match tone {
                        PillTone::Primary => (p.primary, with_alpha(p.primary, 0.8)),
                        PillTone::Amber => (p.blocked, with_alpha(p.blocked, 0.8)),
                        PillTone::Green => (p.done, with_alpha(p.done, 0.8)),
                        PillTone::Danger => (p.error, with_alpha(p.error, 0.8)),
                        PillTone::Neutral => (p.foreground, p.foreground),
                    }
                } else {
                    match tone {
                        PillTone::Primary => (
                            with_alpha(p.primary, if p.dark { 0.20 } else { 0.13 }),
                            with_alpha(p.primary, 0.45),
                        ),
                        PillTone::Amber => (
                            with_alpha(p.blocked, if p.dark { 0.20 } else { 0.13 }),
                            with_alpha(p.blocked, 0.45),
                        ),
                        PillTone::Green => (
                            with_alpha(p.done, if p.dark { 0.18 } else { 0.12 }),
                            with_alpha(p.done, 0.42),
                        ),
                        PillTone::Danger => (
                            with_alpha(p.error, if p.dark { 0.18 } else { 0.11 }),
                            with_alpha(p.error, 0.38),
                        ),
                        PillTone::Neutral => (
                            if p.dark { white_a(0.08) } else { p.field_bg },
                            p.glass_border,
                        ),
                    }
                };
                s.bg(bg).border_color(border)
            })
            .transition()
            .duration(move || scaled_ms(st_motion.motion_mode.get(), HOVER_MS))
            .ease_bezier(0.22, 1.0, 0.36, 1.0)
            .on_press(move || on_press())
            .child(
                text(label)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(13.0))
                    .text_color(move || {
                        let p = st_fg.palette.get();
                        if primary_fill {
                            if tone == PillTone::Neutral && p.dark {
                                p.ground
                            } else {
                                white_a(1.0)
                            }
                        } else {
                            match tone {
                                PillTone::Primary => p.primary,
                                PillTone::Amber => p.blocked,
                                PillTone::Green => p.done,
                                PillTone::Danger => p.error,
                                PillTone::Neutral => p.fg_secondary,
                            }
                        }
                    }),
            ),
        state,
        0.95,
        0.90,
    )
}

fn tag_chip(state: &AppState, label: String, accent: bool) -> View {
    let st_bg = state.clone();
    let st_fg = state.clone();
    view()
        .h(px(22.0))
        .px(px(8.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_curve(BorderCurve::Circular)
        .border_1()
        .style_with(move |s| {
            let p = st_bg.palette.get();
            if accent {
                s.bg(with_alpha(p.primary, if p.dark { 0.18 } else { 0.12 }))
                    .border_color(with_alpha(p.primary, 0.36))
            } else {
                s.bg(p.field_bg).border_color(p.glass_border)
            }
        })
        .child(
            text(label)
                .font_family(FONT_MONO)
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(10.5))
                .text_color(move || {
                    let p = st_fg.palette.get();
                    if accent { p.primary } else { p.fg_muted }
                }),
        )
}

fn icon_badge(state: &AppState, icon_name: IconName, tone: PillTone) -> View {
    let st_bg = state.clone();
    let st_ic = state.clone();
    view()
        .w(px(40.0))
        .h(px(40.0))
        .rounded_full()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .border_1()
        .style_with(move |s| {
            let p = st_bg.palette.get();
            let c = match tone {
                PillTone::Primary => p.primary,
                PillTone::Amber => p.blocked,
                PillTone::Green => p.done,
                PillTone::Danger => p.error,
                PillTone::Neutral => p.fg_muted,
            };
            s.bg(with_alpha(c, if p.dark { 0.20 } else { 0.12 }))
                .border_color(with_alpha(c, 0.36))
        })
        .child(icon(icon_name, 19.0, move || {
            let p = st_ic.palette.get();
            match tone {
                PillTone::Primary => p.primary,
                PillTone::Amber => p.blocked,
                PillTone::Green => p.done,
                PillTone::Danger => p.error,
                PillTone::Neutral => p.fg_secondary,
            }
        }))
}

/// Lightweight release notes cleanup: strips `**` Markdown bold markers and
/// collapses redundant blank lines so GitHub-generated changelog text reads
/// cleanly inside a plain mobile card.
pub(crate) fn format_release_notes(raw: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut last_blank = true;
    for line in raw.lines() {
        let mut s = line.trim().replace("**", "");
        if let Some(rest) = s.strip_prefix("### ") {
            s = rest.trim().to_owned();
        } else if let Some(rest) = s.strip_prefix("## ") {
            s = rest.trim().to_owned();
        } else if let Some(rest) = s.strip_prefix("# ") {
            s = rest.trim().to_owned();
        } else if let Some(rest) = s.strip_prefix("* ") {
            s = format!("• {}", rest.trim());
        } else if let Some(rest) = s.strip_prefix("- ") {
            s = format!("• {}", rest.trim());
        }
        if s.is_empty() {
            if !last_blank {
                lines.push(String::new());
                last_blank = true;
            }
        } else {
            lines.push(s);
            last_blank = false;
        }
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

fn status_card(
    state: &AppState,
    rim: CardRim,
    icon_name: IconName,
    tone: PillTone,
    title: String,
    desc: String,
    extra: Option<View>,
) -> View {
    let st_t = state.clone();
    let st_d = state.clone();
    let mut inner = view().p(px(16.0)).gap(px(10.0)).child(
        view()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .child(icon_badge(state, icon_name, tone))
            .child(
                view()
                    .flex_1()
                    .gap(px(2.0))
                    .child(
                        text(title)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.0))
                            .text_color(move || st_t.palette.get().foreground),
                    )
                    .child(
                        text(desc)
                            .text_size(px(12.0))
                            .line_height(px(18.0))
                            .text_color(move || st_d.palette.get().fg_muted),
                    ),
            ),
    );
    if let Some(ex) = extra {
        inner = inner.child(ex);
    }
    content_card(state, rim, inner)
}

fn notes_card(state: &AppState, notes: &str) -> View {
    let st_title = state.clone();
    let st_body = state.clone();
    let cleaned = format_release_notes(notes);
    let body = if cleaned.is_empty() {
        state.t_untracked("update.noReleaseNotes").to_owned()
    } else {
        cleaned
    };
    content_card(
        state,
        CardRim::Default,
        view()
            .p(px(14.0))
            .gap(px(6.0))
            .child(
                text({
                    let st = state.clone();
                    move || st.t("update.releaseNotes")
                })
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(12.5))
                .text_color(move || st_title.palette.get().foreground),
            )
            .child(
                text(body)
                    .text_size(px(12.5))
                    .line_height(px(19.0))
                    .text_color(move || st_body.palette.get().fg_secondary),
            ),
    )
}

fn progress_bar(state: &AppState, frac: f32, indeterminate: bool) -> View {
    let st_track = state.clone();
    let st_fill = state.clone();
    let st_motion = state.clone();
    let pct = if indeterminate {
        0.42
    } else {
        frac.clamp(0.02, 1.0)
    };
    view()
        .w(relative(1.0))
        .h(px(7.0))
        .rounded_full()
        .border_curve(BorderCurve::Circular)
        .overflow_hidden()
        .bg(move || st_track.palette.get().field_bg)
        .child(
            view()
                .h(relative(1.0))
                .w(relative(pct))
                .rounded_full()
                .border_curve(BorderCurve::Circular)
                .style_with(move |s| {
                    let p = st_fill.palette.get();
                    s.bg(if indeterminate {
                        with_alpha(p.primary, 0.65)
                    } else {
                        p.primary
                    })
                })
                .transition()
                .duration(move || scaled_ms(st_motion.motion_mode.get(), 140.0))
                .ease_bezier(0.22, 1.0, 0.36, 1.0),
        )
}

fn hint_banner(state: &AppState, label: &'static str, amber: bool) -> View {
    let st_bg = state.clone();
    let st_fg = state.clone();
    view()
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(radius::FIELD))
        .border_curve(BorderCurve::Continuous)
        .border_1()
        .style_with(move |s| {
            let p = st_bg.palette.get();
            let c = if amber { p.blocked } else { p.primary };
            s.bg(with_alpha(c, if p.dark { 0.14 } else { 0.08 }))
                .border_color(with_alpha(c, 0.28))
        })
        .child(
            text(label)
                .text_size(px(11.5))
                .text_color(move || {
                    let p = st_fg.palette.get();
                    if amber { p.blocked } else { p.primary }
                }),
        )
}

pub fn update_sheet(state: &AppState, progress: AnimatedValue) -> View {
    let st_title = state.clone();
    let st_body = state.clone();

    let body = dynamic(move || {
        let st = &st_body;
        let locale = st.locale();
        let current = crate::updater::display_version();
        match st.update_state.get() {
            UpdateState::Checking { used_fallback } => {
                let st_t = st.clone();
                let st_s = st.clone();
                let header = content_card(
                    st,
                    CardRim::Default,
                    view()
                        .p(px(16.0))
                        .gap(px(12.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(12.0))
                                .child(status_indicator(st, AgentStatus::Working, 10.0, {
                                    let st_v = st.clone();
                                    move || st_v.update_sheet_open.get()
                                }))
                                .child(
                                    view()
                                        .flex_1()
                                        .gap(px(2.0))
                                        .child(
                                            text(if used_fallback {
                                                st.t("update.checkingFallback")
                                            } else {
                                                st.t("update.checking")
                                            })
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(px(14.5))
                                            .text_color(move || st_t.palette.get().foreground),
                                        )
                                        .child(
                                            text(st.tf("update.currentVersion", &[("ver", current)]))
                                                .text_size(px(12.0))
                                                .text_color(move || st_s.palette.get().fg_muted),
                                        ),
                                ),
                        )
                        .child(progress_bar(st, 0.35, true)),
                );
                view().gap(px(12.0)).child(header).into_element()
            }
            UpdateState::Available {
                version,
                notes,
                size,
                channel,
                can_install,
                download_url,
            } => {
                let st_t = st.clone();
                let st_m = st.clone();
                let st_ext = st.clone();
                let st_dl = st.clone();
                let st_later = st.clone();
                let st_skip = st.clone();
                let st_open = st.clone();
                let mut tags = view()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(6.0))
                    .child(tag_chip(
                        st,
                        st.tf("update.versionDiff", &[("from", current), ("to", &version)]),
                        true,
                    ))
                    .child(tag_chip(st, channel_label(st, channel).to_owned(), false));
                if let Some(sz) = size {
                    tags = tags.child(tag_chip(
                        st,
                        st.tf("update.packageSize", &[("size", &format_bytes(sz))]),
                        false,
                    ));
                }
                let header = content_card(
                    st,
                    CardRim::Primary,
                    view()
                        .p(px(16.0))
                        .gap(px(12.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(12.0))
                                .child(icon_badge(st, IconName::Download, PillTone::Primary))
                                .child(
                                    view()
                                        .flex_1()
                                        .gap(px(2.0))
                                        .child(
                                            text(st.tf("update.newVersionTitle", &[("ver", &version)]))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_size(px(15.0))
                                                .text_color(move || st_t.palette.get().foreground),
                                        )
                                        .child(
                                            text(st.tf("update.currentVersion", &[("ver", current)]))
                                                .text_size(px(11.5))
                                                .text_color(move || st_m.palette.get().fg_muted),
                                        ),
                                ),
                        )
                        .child(tags),
                );
                let mut col = view().gap(px(12.0)).child(header).child(notes_card(st, &notes));
                if !can_install {
                    col = col.child(
                        text(st.t("update.externalOnlyHint"))
                            .text_size(px(12.0))
                            .text_color(move || st_ext.palette.get().fg_muted),
                    );
                }
                let primary_action = if can_install {
                    let st_go = st_dl.clone();
                    pill_btn(
                        st,
                        move || st_dl.t("update.downloadAndInstall"),
                        PillTone::Primary,
                        true,
                        move || st_go.start_update_download(),
                    )
                } else {
                    let st_go = st_open.clone();
                    let url = download_url.clone();
                    pill_btn(
                        st,
                        move || st_open.t("update.openBrowser"),
                        PillTone::Primary,
                        true,
                        move || st_go.open_update_url(&url),
                    )
                };
                let st_later_go = st_later.clone();
                let st_skip_go = st_skip.clone();
                col.child(primary_action)
                    .child(
                        view()
                            .flex_row()
                            .gap(px(8.0))
                            .child(view().flex_1().child(pill_btn(
                                st,
                                move || st_later.t("common.later"),
                                PillTone::Neutral,
                                false,
                                move || st_later_go.remind_update_later(),
                            )))
                            .child(view().flex_1().child(pill_btn(
                                st,
                                move || st_skip.t("update.skipVersion"),
                                PillTone::Neutral,
                                false,
                                move || st_skip_go.skip_current_update(),
                            ))),
                    )
                    .into_element()
            }
            UpdateState::Downloading {
                version,
                received,
                total,
                speed_bps,
                channel,
                resuming,
                fallback_to_github,
            } => {
                let frac = progress_fraction(received, total);
                let pct = progress_percent(received, total);
                let st_t = st.clone();
                let st_p = st.clone();
                let st_sub = st.clone();
                let st_bg_btn = st.clone();
                let st_cancel_btn = st.clone();
                let speed_s = format_speed(speed_bps);
                let detail_line = if total > 0 {
                    st.tf(
                        "update.downloadingLine",
                        &[
                            ("received", &format_bytes(received)),
                            ("total", &format_bytes(total)),
                            ("speed", &speed_s),
                        ],
                    )
                } else {
                    st.tf(
                        "update.downloadingLineUnknown",
                        &[("received", &format_bytes(received)), ("speed", &speed_s)],
                    )
                };
                let mut card_body = view()
                    .p(px(16.0))
                    .gap(px(12.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                view()
                                    .flex_1()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(icon_badge(st, IconName::Download, PillTone::Primary))
                                    .child(
                                        view()
                                            .flex_1()
                                            .gap(px(2.0))
                                            .child(
                                                text(st.tf(
                                                    "update.downloadingTitle",
                                                    &[("ver", &version)],
                                                ))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_size(px(14.5))
                                                .text_color(move || st_t.palette.get().foreground),
                                            )
                                            .child(
                                                view().flex_row().child(tag_chip(
                                                    st,
                                                    channel_label(
                                                        st,
                                                        if fallback_to_github {
                                                            UpdateChannel::GitHub
                                                        } else {
                                                            channel
                                                        },
                                                    )
                                                    .to_owned(),
                                                    false,
                                                )),
                                            ),
                                    ),
                            )
                            .child(
                                text(if total > 0 {
                                    format!("{pct}%")
                                } else {
                                    "…".to_owned()
                                })
                                .font_family(FONT_MONO)
                                .font_weight(FontWeight::BOLD)
                                .text_size(px(18.0))
                                .text_color(move || st_p.palette.get().primary),
                            ),
                    )
                    .child(progress_bar(st, frac, total == 0))
                    .child(
                        text(detail_line)
                            .font_family(FONT_MONO)
                            .text_size(px(11.5))
                            .text_color(move || st_sub.palette.get().fg_muted),
                    );
                if fallback_to_github {
                    card_body =
                        card_body.child(hint_banner(st, st.t("update.fallbackHint"), true));
                } else if resuming {
                    card_body =
                        card_body.child(hint_banner(st, st.t("update.resumingHint"), false));
                }
                let st_bg_go = st_bg_btn.clone();
                let st_cancel_go = st_cancel_btn.clone();
                view()
                    .gap(px(12.0))
                    .child(content_card(st, CardRim::Primary, card_body))
                    .child(
                        view()
                            .flex_row()
                            .gap(px(8.0))
                            .child(view().flex_1().child(pill_btn(
                                st,
                                move || st_bg_btn.t("update.downloadInBackground"),
                                PillTone::Primary,
                                false,
                                move || st_bg_go.update_sheet_open.set(false),
                            )))
                            .child(view().flex_1().child(pill_btn(
                                st,
                                move || st_cancel_btn.t("update.cancelDownload"),
                                PillTone::Danger,
                                false,
                                move || st_cancel_go.cancel_update_download(),
                            ))),
                    )
                    .into_element()
            }
            UpdateState::Verifying { .. } | UpdateState::Installing { .. } => {
                let is_verifying = matches!(st.update_state.get_untracked(), UpdateState::Verifying { .. });
                let st_t = st.clone();
                let st_s = st.clone();
                content_card(
                    st,
                    CardRim::Primary,
                    view()
                        .p(px(16.0))
                        .gap(px(12.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(12.0))
                                .child(status_indicator(st, AgentStatus::Working, 10.0, {
                                    let st_v = st.clone();
                                    move || st_v.update_sheet_open.get()
                                }))
                                .child(
                                    view()
                                        .flex_1()
                                        .gap(px(2.0))
                                        .child(
                                            text(if is_verifying {
                                                st.t("update.verifying")
                                            } else {
                                                st.t("update.installing")
                                            })
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(px(14.5))
                                            .text_color(move || st_t.palette.get().foreground),
                                        )
                                        .child(
                                            text(st.t("update.verifyingHint"))
                                                .text_size(px(12.0))
                                                .text_color(move || st_s.palette.get().fg_muted),
                                        ),
                                ),
                        )
                        .child(progress_bar(st, 1.0, is_verifying)),
                )
                .into_element()
            }
            UpdateState::ReadyToInstall { version, notes, .. } => {
                let st_install = st.clone();
                let st_install_go = st.clone();
                let st_close = st.clone();
                let st_close_go = st.clone();
                view()
                    .gap(px(12.0))
                    .child(status_card(
                        st,
                        CardRim::Default,
                        IconName::Check,
                        PillTone::Green,
                        st.tf("update.readyTitle", &[("ver", &version)]),
                        st.t("update.readyDesc").to_owned(),
                        None,
                    ))
                    .child(notes_card(st, &notes))
                    .child(pill_btn(
                        st,
                        move || st_install.t("update.installNow"),
                        PillTone::Green,
                        true,
                        move || st_install_go.install_staged_update(),
                    ))
                    .child(pill_btn(
                        st,
                        move || st_close.t("common.close"),
                        PillTone::Neutral,
                        false,
                        move || st_close_go.update_sheet_open.set(false),
                    ))
                    .into_element()
            }
            UpdateState::InstallerLaunched { version, notes, .. } => {
                let st_reopen = st.clone();
                let st_reopen_go = st.clone();
                let st_close = st.clone();
                let st_close_go = st.clone();
                view()
                    .gap(px(12.0))
                    .child(status_card(
                        st,
                        CardRim::Default,
                        IconName::Check,
                        PillTone::Green,
                        st.t("update.installerLaunchedTitle").to_owned(),
                        st.tf("update.installerLaunchedDesc", &[("ver", &version)]),
                        None,
                    ))
                    .child(notes_card(st, &notes))
                    .child(pill_btn(
                        st,
                        move || st_reopen.t("update.reopenInstaller"),
                        PillTone::Primary,
                        true,
                        move || st_reopen_go.install_staged_update(),
                    ))
                    .child(pill_btn(
                        st,
                        move || st_close.t("common.close"),
                        PillTone::Neutral,
                        false,
                        move || st_close_go.update_sheet_open.set(false),
                    ))
                    .into_element()
            }
            UpdateState::PermissionRequired { .. } => {
                let st_set = st.clone();
                let st_set_go = st.clone();
                let st_recheck = st.clone();
                let st_recheck_go = st.clone();
                view()
                    .gap(px(12.0))
                    .child(status_card(
                        st,
                        CardRim::Blocked,
                        IconName::Shield,
                        PillTone::Amber,
                        st.t("update.permissionTitle").to_owned(),
                        st.t("update.permissionDesc").to_owned(),
                        None,
                    ))
                    .child(pill_btn(
                        st,
                        move || st_set.t("update.permissionOpenSettings"),
                        PillTone::Amber,
                        true,
                        move || st_set_go.open_install_permission_settings(),
                    ))
                    .child(pill_btn(
                        st,
                        move || st_recheck.t("update.permissionRecheck"),
                        PillTone::Neutral,
                        false,
                        move || st_recheck_go.recheck_install_permission_and_install(),
                    ))
                    .into_element()
            }
            UpdateState::Failed {
                stage,
                message,
                retryable,
                download_url,
            } => {
                let title_key = match stage {
                    UpdateFailureStage::Check => "update.failedCheck",
                    UpdateFailureStage::Download => "update.failedDownload",
                    UpdateFailureStage::Verify => "update.failedVerify",
                    UpdateFailureStage::Install => "update.failedInstall",
                };
                let st_retry = st.clone();
                let st_retry_go = st.clone();
                let st_close = st.clone();
                let st_close_go = st.clone();
                let mut col = view().gap(px(12.0)).child(status_card(
                    st,
                    CardRim::Default,
                    IconName::Alert,
                    PillTone::Danger,
                    st.t(title_key).to_owned(),
                    message,
                    None,
                ));
                if retryable {
                    col = col.child(pill_btn(
                        st,
                        move || st_retry.t("common.retry"),
                        PillTone::Primary,
                        true,
                        move || st_retry_go.retry_update_stage(stage),
                    ));
                }
                if let Some(url) = download_url {
                    let st_br = st.clone();
                    let st_br_go = st.clone();
                    col = col.child(pill_btn(
                        st,
                        move || st_br.t("update.openBrowser"),
                        PillTone::Neutral,
                        false,
                        move || st_br_go.open_update_url(&url),
                    ));
                }
                col.child(pill_btn(
                    st,
                    move || st_close.t("common.close"),
                    PillTone::Neutral,
                    false,
                    move || st_close_go.update_sheet_open.set(false),
                ))
                .into_element()
            }
            UpdateState::UpToDate { channel } => {
                let st_t = st.clone();
                let st_d = st.clone();
                let st_check = st.clone();
                let st_check_go = st.clone();
                let st_close = st.clone();
                let st_close_go = st.clone();
                let checked_line = st
                    .last_update_check_ts
                    .get()
                    .map(|ts| {
                        let rel = format_relative_time(locale, ts, chrono::Utc::now().timestamp());
                        st.tf("update.lastChecked", &[("time", &rel)])
                    })
                    .unwrap_or_else(|| st.t("update.neverChecked").to_owned());
                view()
                    .gap(px(12.0))
                    .child(content_card(
                        st,
                        CardRim::Default,
                        view()
                            .p(px(16.0))
                            .gap(px(10.0))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(12.0))
                                    .child(icon_badge(st, IconName::Check, PillTone::Green))
                                    .child(
                                        view()
                                            .flex_1()
                                            .gap(px(2.0))
                                            .child(
                                                text(st.t("update.upToDate"))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_size(px(15.0))
                                                    .text_color(move || st_t.palette.get().foreground),
                                            )
                                            .child(
                                                text(format!(
                                                    "{} · {}",
                                                    st.tf(
                                                        "update.currentVersion",
                                                        &[("ver", current)],
                                                    ),
                                                    checked_line
                                                ))
                                                .text_size(px(12.0))
                                                .text_color(move || st_d.palette.get().fg_muted),
                                            ),
                                    ),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .child(tag_chip(st, channel_label(st, channel).to_owned(), false)),
                            ),
                    ))
                    .child(
                        view()
                            .flex_row()
                            .gap(px(8.0))
                            .child(view().flex_1().child(pill_btn(
                                st,
                                move || st_check.t("update.check"),
                                PillTone::Neutral,
                                false,
                                move || st_check_go.check_for_update(false),
                            )))
                            .child(view().flex_1().child(pill_btn(
                                st,
                                move || st_close.t("common.close"),
                                PillTone::Primary,
                                true,
                                move || st_close_go.update_sheet_open.set(false),
                            ))),
                    )
                    .into_element()
            }
            UpdateState::Idle | UpdateState::Unavailable => {
                let st_t = st.clone();
                let st_d = st.clone();
                let st_check = st.clone();
                let st_check_go = st.clone();
                let st_close = st.clone();
                let st_close_go = st.clone();
                let is_unavail = matches!(st.update_state.get_untracked(), UpdateState::Unavailable);
                view()
                    .gap(px(12.0))
                    .child(content_card(
                        st,
                        CardRim::Default,
                        view()
                            .p(px(16.0))
                            .gap(px(6.0))
                            .child(
                                text(st.tf("update.currentVersion", &[("ver", current)]))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(15.0))
                                    .text_color(move || st_t.palette.get().foreground),
                            )
                            .child(
                                text(if is_unavail {
                                    st.t("update.unavailable")
                                } else {
                                    st.t("update.neverChecked")
                                })
                                .text_size(px(12.0))
                                .text_color(move || st_d.palette.get().fg_muted),
                            ),
                    ))
                    .child(
                        view()
                            .flex_row()
                            .gap(px(8.0))
                            .child(view().flex_1().child(pill_btn(
                                st,
                                move || st_check.t("update.check"),
                                PillTone::Primary,
                                true,
                                move || st_check_go.check_for_update(false),
                            )))
                            .child(view().flex_1().child(pill_btn(
                                st,
                                move || st_close.t("common.close"),
                                PillTone::Neutral,
                                false,
                                move || st_close_go.update_sheet_open.set(false),
                            ))),
                    )
                    .into_element()
            }
        }
    });

    bottom_sheet_sized_dyn(
        state,
        state.update_sheet_open,
        progress,
        move || st_title.t("update.sheetTitle"),
        0.42,
        body,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_notes_formatter_cleans_markdown_markers() {
        let raw = "## What's New\n\n**Full Changelog**: https://example.com\n- Fix progress\n* Add i18n\n\n\nDone";
        let out = format_release_notes(raw);
        assert_eq!(
            out,
            "What's New\n\nFull Changelog: https://example.com\n• Fix progress\n• Add i18n\n\nDone"
        );
    }
}
