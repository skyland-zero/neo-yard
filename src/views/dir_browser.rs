//! In-app directory browser shared by the Add Project modal for local
//! directories and SSH hosts. Windows hosts (local or remote) get a virtual
//! "此电脑" drive list for switching drive letters.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use nsh_core::prelude::*;
use yard_core::{DirEntry, DriveEntry};

use crate::native::browse::{self, BrowseListing, RemoteBrowseSession};
use crate::state::store::AppState;
use crate::state::types::AppearanceMode;
use crate::ui::glass::hover_surface_bg;
use crate::ui::icons::{IconName, icon};
use crate::ui::tokens::{HOVER_MS, color_alpha, rgba_u8, scaled_ms, slate_a, tok, white_a};

/// Where the browser is listing from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowseTarget {
    Local,
    Remote { host: String, target: String },
}

/// State + navigation for one directory browser session.
#[derive(Clone)]
pub struct DirBrowser {
    target: Signal<Option<BrowseTarget>>,
    win: Signal<bool>,
    drives_root: Signal<bool>,
    path: Signal<String>,
    entries: Signal<Vec<DirEntry>>,
    drives: Signal<Vec<DriveEntry>>,
    loading: Signal<bool>,
    error: Signal<Option<String>>,
    generation: Rc<Cell<u64>>,
    /// Detached owner for the async listing tasks: the buttons that start a
    /// load live inside `dynamic` subtrees that get disposed as soon as the
    /// view switches / reloads, and tasks spawned under their owner would be
    /// cancelled mid-flight (leaving the browser stuck on "loading").
    owner: Owner,
    /// Cached ssh → yard-agent session for the remote host being browsed, so
    /// entering each folder is one `ListDir` round-trip (not a fresh SSH
    /// handshake). Dropped when the browser closes.
    remote_session: Arc<Mutex<Option<Arc<RemoteBrowseSession>>>>,
}

impl DirBrowser {
    pub fn new() -> Self {
        Self {
            target: signal(None),
            win: signal(cfg!(target_os = "windows")),
            drives_root: signal(false),
            path: signal(String::new()),
            entries: signal(Vec::new()),
            drives: signal(Vec::new()),
            loading: signal(false),
            error: signal(None),
            generation: Rc::new(Cell::new(0)),
            owner: Owner::detached(),
            remote_session: Arc::new(Mutex::new(None)),
        }
    }

    /// Reactive read: the Add Project modal's `dynamic` switches to the
    /// browser view when this becomes `Some`.
    pub fn is_open(&self) -> bool {
        self.target.get().is_some()
    }

    /// Reactive read for the modal title / confirm destination.
    pub fn target_now(&self) -> Option<BrowseTarget> {
        self.target.get()
    }

    /// Open the browser for `target`, starting at `start` (empty = that
    /// host's root: the drive list on Windows, `/` on POSIX).
    pub fn open(&self, target: BrowseTarget, start: &str) {
        let win = cfg!(target_os = "windows") && matches!(target, BrowseTarget::Local);
        self.win.set(win);
        self.drives_root.set(false);
        self.entries.set(Vec::new());
        self.drives.set(Vec::new());
        self.error.set(None);
        self.target.set(Some(target));
        let start = start.trim().to_owned();
        if start.is_empty() && win {
            self.fetch(String::new());
        } else {
            self.fetch(start);
        }
    }

    pub fn close(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.target.set(None);
        self.loading.set(false);
        self.error.set(None);
        if let Ok(mut session) = self.remote_session.lock() {
            *session = None;
        }
    }

    pub fn refresh(&self) {
        if self.drives_root.get_untracked() {
            self.fetch(String::new());
        } else {
            self.fetch(self.path.get_untracked());
        }
    }

    pub fn enter(&self, path: String) {
        self.fetch(path);
    }

    pub fn go_up(&self) {
        if self.drives_root.get_untracked() {
            return;
        }
        let win = self.win.get_untracked();
        match browse::parent_of(&self.path.get_untracked(), win) {
            Some(parent) => self.fetch(parent),
            None if win => self.fetch(String::new()),
            None => {}
        }
    }

    fn fetch(&self, path: String) {
        let Some(target) = self.target.get_untracked() else {
            return;
        };
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        self.loading.set(true);
        self.error.set(None);
        let me = self.clone();
        let remote_session = self.remote_session.clone();
        self.owner.run(|| {
            spawn(async move {
                let res = blocking(move || match &target {
                    BrowseTarget::Local => browse::browse_local(&path),
                    BrowseTarget::Remote { target: ssh, .. } => {
                        browse::browse_remote_cached(&remote_session, ssh, &path)
                    }
                })
                .await;
                if me.generation.get() != generation {
                    return;
                }
                match res {
                    Ok(listing) => me.apply(listing),
                    Err(err) => {
                        me.loading.set(false);
                        me.error.set(Some(err.to_string()));
                    }
                }
            });
        });
    }

    fn apply(&self, listing: BrowseListing) {
        self.loading.set(false);
        self.win.set(listing.os.eq_ignore_ascii_case("windows"));
        self.drives_root.set(listing.drives_root);
        self.path.set(listing.path);
        self.entries.set(listing.entries);
        self.drives.set(listing.drives);
        self.error.set(listing.error);
    }

    /// The directory the confirm button picks; `None` on the drive list.
    fn selectable_path(&self) -> Option<String> {
        if self.drives_root.get_untracked() || self.loading.get_untracked() {
            return None;
        }
        let p = self.path.get_untracked();
        if p.trim().is_empty() { None } else { Some(p) }
    }
}

fn hairline(state: AppState) -> Hsla {
    if state.appearance.get() == AppearanceMode::Dark {
        white_a(0.08)
    } else {
        slate_a(0.08)
    }
}

fn tb_button(
    state: AppState,
    ico: IconName,
    label: &'static str,
    enabled: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    view()
        .role(AccessibilityRole::Button)
        .label(move || state.t(label))
        .h(px(26.0))
        .w(px(26.0))
        .flex_shrink_0()
        .rounded(px(7.0))
        .items_center()
        .justify_center()
        .border_1()
        .border_color(move || hairline(state))
        .opacity(move || if enabled() { 1.0_f32 } else { 0.4_f32 })
        .transition()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .hover(move |s| {
            s.bg(hover_surface_bg(
                state.appearance.get_untracked(),
                state.glass_on.get_untracked(),
            ))
        })
        .active(|s| s.scale(0.92))
        .on_press(move || {
            if enabled() {
                on_press();
            }
        })
        .child(icon(ico, 12.0, state.appearance, "fg-secondary"))
}

/// The browser body: toolbar (up / breadcrumb / refresh), list, footer.
///
/// `dest` receives the chosen directory when「选择此目录」is pressed.
pub fn dir_browser_view(state: AppState, browser: DirBrowser, dest: Signal<String>) -> impl IntoElement {
    let b_up = browser.clone();
    let b_crumb = browser.clone();
    let b_refresh = browser.clone();
    let b_list = browser.clone();
    let b_footer = browser.clone();
    let b_confirm = browser.clone();

    view()
        .flex_col()
        .gap(px(10.0))
        // Toolbar: up · breadcrumb · refresh
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(tb_button(
                    state,
                    IconName::ChevronUp,
                    "dirBrowser.up",
                    move || {
                        if b_up.drives_root.get() {
                            return false;
                        }
                        let p = b_up.path.get();
                        if b_up.win.get() {
                            !p.is_empty()
                        } else {
                            browse::parent_of(&p, false).is_some()
                        }
                    },
                    move || b_up.go_up(),
                ))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .border_1()
                        .border_color(move || hairline(state))
                        .flex_row()
                        .items_center()
                        .overflow_hidden()
                        .child(dynamic(move || {
                            let path = b_crumb.path.get();
                            let win = b_crumb.win.get();
                            let drives_root = b_crumb.drives_root.get();
                            let crumbs =
                                browse::breadcrumb(if drives_root { "" } else { path.as_str() }, win);
                            let mut row = view()
                                .flex_row()
                                .items_center()
                                .gap(px(2.0))
                                .flex_shrink_0();
                            let last = crumbs.len().saturating_sub(1);
                            for (i, (label, target)) in crumbs.into_iter().enumerate() {
                                let b_click = b_crumb.clone();
                                let is_last = i == last;
                                row = row.child(
                                    view()
                                        .role(AccessibilityRole::Button)
                                        .h(px(20.0))
                                        .px(px(5.0))
                                        .rounded(px(5.0))
                                        .items_center()
                                        .justify_center()
                                        .transition()
                                        .duration(move || {
                                            scaled_ms(state.motion_mode.get(), HOVER_MS)
                                        })
                                        .hover(move |s| {
                                            s.bg(hover_surface_bg(
                                                state.appearance.get_untracked(),
                                                state.glass_on.get_untracked(),
                                            ))
                                        })
                                        .on_press(move || {
                                            if !is_last {
                                                b_click.enter(target.clone());
                                            }
                                        })
                                        .child(
                                            text(label)
                                                .text_size(move || px(state.ui_small_px()))
                                                .font_weight(if is_last {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(move || {
                                                    if is_last {
                                                        tok(state.appearance.get(), "foreground")
                                                    } else {
                                                        tok(state.appearance.get(), "fg-muted")
                                                    }
                                                })
                                                .number_of_lines(1),
                                        ),
                                );
                                if !is_last {
                                    row = row.child(icon(
                                        IconName::ChevronRight,
                                        8.0,
                                        state.appearance,
                                        "fg-dim",
                                    ));
                                }
                            }
                            row.into_element()
                        })),
                )
                .child(tb_button(
                    state,
                    IconName::Refresh,
                    "dirBrowser.refresh",
                    || true,
                    move || b_refresh.refresh(),
                )),
        )
        // List area
        .child(
            view()
                .h(px(250.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(move || hairline(state))
                .overflow_hidden()
                .child(scroll().h_full().child(dynamic(move || {
                    let loading = b_list.loading.get();
                    let error = b_list.error.get();
                    let drives_root = b_list.drives_root.get();
                    let mut col = view().flex_col().gap(px(1.0)).p(px(4.0));

                    if loading {
                        col = col.child(
                            view().h(px(60.0)).items_center().justify_center().child(
                                text(move || state.t("dirBrowser.loading"))
                                    .text_size(move || px(state.ui_small_px()))
                                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
                            ),
                        );
                        return col.into_element();
                    }

                    if let Some(err) = error {
                        col = col.child(
                            view()
                                .px(px(8.0))
                                .py(px(8.0))
                                .rounded(px(6.0))
                                .bg(rgba_u8(245, 158, 11, 0.12))
                                .child(
                                    text(err)
                                        .font_family("monospace")
                                        .text_size(move || px(state.ui_caption_px()))
                                        .text_color(move || tok(state.appearance.get(), "fg-secondary"))
                                        .number_of_lines(5),
                                ),
                        );
                        return col.into_element();
                    }

                    if drives_root {
                        let drives = b_list.drives.get();
                        if drives.is_empty() {
                            col = col.child(
                                view().h(px(60.0)).items_center().justify_center().child(
                                    text(move || state.t("dirBrowser.noDrives"))
                                        .text_size(move || px(state.ui_small_px()))
                                        .text_color(move || tok(state.appearance.get(), "fg-muted")),
                                ),
                            );
                            return col.into_element();
                        }
                        for d in drives {
                            let b_click = b_list.clone();
                            let ready = d.ready;
                            let target = format!("{}\\", d.name);
                            let kind_label = drive_kind_label(state, &d.kind);
                            col = col.child(
                                view()
                                    .role(AccessibilityRole::Button)
                                    .h(px(28.0))
                                    .px(px(8.0))
                                    .rounded(px(6.0))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(7.0))
                                    .opacity(move || if ready { 1.0_f32 } else { 0.45_f32 })
                                    .transition()
                                    .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                    .hover(move |s| {
                                        s.bg(hover_surface_bg(
                                            state.appearance.get_untracked(),
                                            state.glass_on.get_untracked(),
                                        ))
                                    })
                                    .active(|s| s.scale(0.985))
                                    .on_press(move || {
                                        if ready {
                                            b_click.enter(target.clone());
                                        }
                                    })
                                    .child(icon(
                                        if d.kind == "network" {
                                            IconName::Server
                                        } else {
                                            IconName::Laptop
                                        },
                                        13.0,
                                        state.appearance,
                                        "fg-secondary",
                                    ))
                                    .child(
                                        text(d.name)
                                            .text_size(move || px(state.ui_text_px()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || tok(state.appearance.get(), "foreground")),
                                    )
                                    .child(
                                        text(d.label)
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .text_size(move || px(state.ui_small_px()))
                                            .text_color(move || tok(state.appearance.get(), "fg-muted"))
                                            .number_of_lines(1),
                                    )
                                    .child(
                                        text(kind_label)
                                            .text_size(move || px(state.ui_caption_px()))
                                            .text_color(move || tok(state.appearance.get(), "fg-dim")),
                                    ),
                            );
                        }
                        return col.into_element();
                    }

                    let entries = b_list.entries.get();
                    if entries.is_empty() {
                        col = col.child(
                            view().h(px(60.0)).items_center().justify_center().child(
                                text(move || state.t("dirBrowser.empty"))
                                    .text_size(move || px(state.ui_small_px()))
                                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
                            ),
                        );
                        return col.into_element();
                    }
                    for e in entries {
                        let b_click = b_list.clone();
                        let target = e.path.clone();
                        col = col.child(
                            view()
                                .role(AccessibilityRole::Button)
                                .h(px(28.0))
                                .px(px(8.0))
                                .rounded(px(6.0))
                                .flex_row()
                                .items_center()
                                .gap(px(7.0))
                                .transition()
                                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                .hover(move |s| {
                                    s.bg(hover_surface_bg(
                                        state.appearance.get_untracked(),
                                        state.glass_on.get_untracked(),
                                    ))
                                })
                                .active(|s| s.scale(0.985))
                                .on_press(move || b_click.enter(target.clone()))
                                .child(icon(
                                    IconName::Folder,
                                    13.0,
                                    state.appearance,
                                    "fg-secondary",
                                ))
                                .child(
                                    text(e.name)
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_size(move || px(state.ui_text_px()))
                                        .text_color(move || tok(state.appearance.get(), "foreground"))
                                        .number_of_lines(1),
                                ),
                        );
                    }
                    col.into_element()
                }))),
        )
        // Footer: cancel · select current directory
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .pt(px(2.0))
                .child(
                    view()
                        .role(AccessibilityRole::Button)
                        .h(px(30.0))
                        .px(px(12.0))
                        .rounded(px(8.0))
                        .items_center()
                        .justify_center()
                        .transition()
                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                        .hover(move |s| {
                            s.bg(hover_surface_bg(
                                state.appearance.get_untracked(),
                                state.glass_on.get_untracked(),
                            ))
                        })
                        .on_press(move || b_footer.close())
                        .child(
                            text(move || state.t("common.cancel"))
                                .text_size(move || px(state.ui_text_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-secondary")),
                        ),
                )
                .child({
                    let can = move || {
                        !b_confirm.drives_root.get()
                            && !b_confirm.loading.get()
                            && !b_confirm.path.get().trim().is_empty()
                    };
                    view()
                        .role(AccessibilityRole::Button)
                        .h(px(30.0))
                        .px(px(14.0))
                        .rounded(px(8.0))
                        .items_center()
                        .justify_center()
                        .border_1()
                        .bg(move || {
                            color_alpha(tok(state.appearance.get(), "primary"), if can() { 0.22 } else { 0.08 })
                        })
                        .border_color(move || {
                            color_alpha(tok(state.appearance.get(), "primary"), if can() { 0.40 } else { 0.14 })
                        })
                        .opacity(move || if can() { 1.0_f32 } else { 0.55_f32 })
                        .transition()
                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                        .active(|s| s.scale(0.96))
                        .on_press(move || {
                            if let Some(p) = b_confirm.selectable_path() {
                                dest.set(p);
                                b_confirm.close();
                            }
                        })
                        .child(
                            text(move || state.t("dirBrowser.select"))
                                .text_size(move || px(state.ui_text_px()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || {
                                    if can() {
                                        tok(state.appearance.get(), "foreground")
                                    } else {
                                        tok(state.appearance.get(), "fg-muted")
                                    }
                                }),
                        )
                }),
        )
}

fn drive_kind_label(state: AppState, kind: &str) -> &'static str {
    match kind {
        "fixed" => state.t("dirBrowser.driveFixed"),
        "removable" => state.t("dirBrowser.driveRemovable"),
        "network" => state.t("dirBrowser.driveNetwork"),
        "cdrom" => state.t("dirBrowser.driveCdrom"),
        "ram" => state.t("dirBrowser.driveRam"),
        _ => "",
    }
}
