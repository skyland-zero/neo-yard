//! Remote directory picker for the mobile New Session sheet.
//!
//! Reuses the same `yard-agent` `ListDir` / `ListDrives` capability as the
//! desktop Add Project folder browser: breadcrumb navigation, parent, refresh,
//! Windows drive roots and a "use this directory" confirm action.

use std::cell::Cell;
use std::rc::Rc;

use nsh_core::prelude::*;
use yard_core::{DirEntry, DriveEntry};

use crate::state::AppState;
use crate::theme::{FONT_MONO, radius, with_alpha};
use crate::ui::icons::{IconName, icon};
use crate::ui::{CardRim, PillTone, action_pill, action_pill_icon, content_card, press_fx};

fn dirs_only(mut entries: Vec<DirEntry>) -> Vec<DirEntry> {
    entries.retain(|entry| entry.is_dir);
    entries.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    entries
}

fn looks_windows_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    drive || path.starts_with("\\\\") || (path.contains('\\') && !path.contains('/'))
}

fn normalize_win_path(path: &str) -> String {
    let p = path.trim().replace('/', "\\");
    let trimmed = p.trim_end_matches('\\');
    if trimmed.len() == 2 && trimmed.ends_with(':') && trimmed.as_bytes()[0].is_ascii_alphabetic() {
        return format!("{trimmed}\\");
    }
    if trimmed.is_empty() {
        return p;
    }
    trimmed.to_owned()
}

fn is_win_root(path: &str) -> bool {
    let p = normalize_win_path(path);
    let b = p.as_bytes();
    if b.len() == 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' {
        return true;
    }
    if let Some(rest) = p.strip_prefix("\\\\") {
        let mut parts = rest.split('\\').filter(|s| !s.is_empty());
        return parts.next().is_some() && parts.next().is_some() && parts.next().is_none();
    }
    false
}

fn parent_of(path: &str, win: bool) -> Option<String> {
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    if win {
        let p = normalize_win_path(path);
        if is_win_root(&p) {
            return None;
        }
        if let Some(rest) = p.strip_prefix("\\\\") {
            let mut parts: Vec<&str> = rest.split('\\').filter(|s| !s.is_empty()).collect();
            if parts.len() <= 2 {
                return None;
            }
            parts.pop();
            return Some(format!("\\\\{}", parts.join("\\")));
        }
        let (parent, _) = p.rsplit_once('\\')?;
        return Some(normalize_win_path(parent));
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.rsplit_once('/') {
        Some((up, _)) if up.is_empty() => Some("/".to_owned()),
        Some((up, _)) => Some(up.to_owned()),
        None => None,
    }
}

fn breadcrumb(path: &str, win: bool) -> Vec<(String, String)> {
    let path = path.trim();
    if win {
        let mut out = vec![("此电脑".to_owned(), String::new())];
        if path.is_empty() {
            return out;
        }
        let p = normalize_win_path(path);
        if let Some(rest) = p.strip_prefix("\\\\") {
            let mut parts = rest.split('\\').filter(|s| !s.is_empty());
            let server = parts.next().unwrap_or("");
            let share = parts.next().unwrap_or("");
            let root = format!("\\\\{server}\\{share}");
            out.push((root.clone(), root.clone()));
            let mut acc = root;
            for part in parts {
                acc.push('\\');
                acc.push_str(part);
                out.push((part.to_owned(), acc.clone()));
            }
            return out;
        }
        let bytes = p.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            let drive = p[..2].to_owned();
            let root = format!("{drive}\\");
            out.push((drive, root.clone()));
            let mut acc = root;
            let rest = p[2..].trim_start_matches('\\');
            for part in rest.split('\\').filter(|s| !s.is_empty()) {
                acc.push_str(part);
                out.push((part.to_owned(), acc.clone()));
                acc.push('\\');
            }
        }
        return out;
    }
    let mut out = vec![("/".to_owned(), "/".to_owned())];
    let mut acc = String::new();
    for part in path.split('/').filter(|s| !s.is_empty()) {
        acc.push('/');
        acc.push_str(part);
        out.push((part.to_owned(), acc.clone()));
    }
    out
}

struct RemoteListing {
    path: String,
    entries: Vec<DirEntry>,
    drives: Vec<DriveEntry>,
    drives_root: bool,
    win: bool,
}

/// Reactive state for one remote directory picker session.
#[derive(Clone)]
pub struct RemoteDirPicker {
    open: Signal<bool>,
    host_id: Signal<String>,
    path: Signal<String>,
    entries: Signal<Vec<DirEntry>>,
    drives: Signal<Vec<DriveEntry>>,
    drives_root: Signal<bool>,
    win: Signal<bool>,
    loading: Signal<bool>,
    error: Signal<Option<String>>,
    generation: Rc<Cell<u64>>,
    /// Detached owner so navigation tasks survive `dynamic` subtree rebuilds.
    owner: Owner,
}

impl RemoteDirPicker {
    pub fn new(open: Signal<bool>) -> Self {
        Self {
            open,
            host_id: signal(String::new()),
            path: signal(String::new()),
            entries: signal(Vec::new()),
            drives: signal(Vec::new()),
            drives_root: signal(false),
            win: signal(false),
            loading: signal(false),
            error: signal(None),
            generation: Rc::new(Cell::new(0)),
            owner: Owner::detached(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.get()
    }

    pub fn open_for(&self, host_id: &str, start: &str) {
        self.host_id.set(host_id.to_owned());
        self.path.set(String::new());
        self.win.set(looks_windows_path(start));
        self.drives_root.set(false);
        self.entries.set(Vec::new());
        self.drives.set(Vec::new());
        self.error.set(None);
        self.open.set(true);
        self.fetch(start.trim().to_owned());
    }

    pub fn close(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.open.set(false);
        self.loading.set(false);
        self.error.set(None);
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
        match parent_of(&self.path.get_untracked(), win) {
            Some(parent) => self.fetch(parent),
            None if win => self.fetch(String::new()),
            None => {}
        }
    }

    pub fn can_go_up(&self) -> bool {
        if self.drives_root.get() {
            return false;
        }
        let p = self.path.get();
        if self.win.get() {
            !p.is_empty()
        } else {
            parent_of(&p, false).is_some()
        }
    }

    fn selectable_path(&self) -> Option<String> {
        if self.drives_root.get() || self.loading.get() || self.error.get().is_some() {
            return None;
        }
        let p = self.path.get();
        if p.trim().is_empty() { None } else { Some(p) }
    }

    fn selectable_path_untracked(&self) -> Option<String> {
        if self.drives_root.get_untracked()
            || self.loading.get_untracked()
            || self.error.get_untracked().is_some()
        {
            return None;
        }
        let p = self.path.get_untracked();
        if p.trim().is_empty() { None } else { Some(p) }
    }

    fn fetch(&self, path: String) {
        let host = self.host_id.get_untracked();
        if host.trim().is_empty() {
            return;
        }
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        self.loading.set(true);
        self.error.set(None);
        let Some(core) = crate::core::core() else {
            self.loading.set(false);
            self.error.set(Some("核心不可用，无法浏览远端目录".to_owned()));
            return;
        };
        let me = self.clone();
        let win_hint = self.win.get_untracked();
        self.owner.run(|| {
            spawn(async move {
                let host_work = host.clone();
                let path_work = path.clone();
                let res = blocking(move || -> Result<RemoteListing, String> {
                    let trimmed = path_work.trim();
                    if trimmed.is_empty() {
                        let drives = core.list_drives(Some(&host_work))?;
                        let is_win = drives.iter().any(|d| {
                            d.kind != "root"
                                || (d.name.len() == 2 && d.name.ends_with(':'))
                        });
                        if is_win {
                            return Ok(RemoteListing {
                                path: String::new(),
                                entries: Vec::new(),
                                drives,
                                drives_root: true,
                                win: true,
                            });
                        }
                        let entries = core.list_dir(Some(&host_work), "/")?;
                        return Ok(RemoteListing {
                            path: "/".to_owned(),
                            entries: dirs_only(entries),
                            drives: Vec::new(),
                            drives_root: false,
                            win: false,
                        });
                    }
                    let win = win_hint || looks_windows_path(trimmed);
                    let cur = if win {
                        normalize_win_path(trimmed)
                    } else {
                        trimmed.to_owned()
                    };
                    let entries = core.list_dir(Some(&host_work), &cur)?;
                    Ok(RemoteListing {
                        path: cur,
                        entries: dirs_only(entries),
                        drives: Vec::new(),
                        drives_root: false,
                        win,
                    })
                })
                .await;
                if me.generation.get() != generation {
                    return;
                }
                match res {
                    Ok(Ok(listing)) => me.apply(listing),
                    Ok(Err(err)) => {
                        me.loading.set(false);
                        me.error.set(Some(err));
                    }
                    Err(err) => {
                        me.loading.set(false);
                        me.error.set(Some(err.to_string()));
                    }
                }
            });
        });
    }

    fn apply(&self, listing: RemoteListing) {
        self.loading.set(false);
        self.win.set(listing.win);
        self.drives_root.set(listing.drives_root);
        self.path.set(listing.path);
        self.entries.set(listing.entries);
        self.drives.set(listing.drives);
        self.error.set(None);
    }
}

fn hairline(state: &AppState) -> Hsla {
    state.palette.get().glass_border
}

fn tool_button(
    state: &AppState,
    ico: IconName,
    label: &'static str,
    enabled: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> View {
    let st_icon = state.clone();
    let st_bg = state.clone();
    let enabled = Rc::new(enabled);
    let enabled_style = Rc::clone(&enabled);
    let enabled_press = enabled;
    let btn = view()
        .role(AccessibilityRole::Button)
        .label(label)
        .h(px(32.0))
        .w(px(32.0))
        .flex_shrink_0()
        .rounded(px(radius::KEYCAP))
        .items_center()
        .justify_center()
        .border_1()
        .border_color(move || hairline(&st_bg))
        .opacity(move || if enabled_style() { 1.0_f32 } else { 0.4_f32 })
        .on_press(move || {
            if enabled_press() {
                on_press();
            }
        })
        .child(icon(ico, 14.0, move || st_icon.palette.get().fg_secondary));
    press_fx(btn, state, 0.92, 1.0)
}

/// Directory browser body rendered inside the New Session bottom sheet.
pub fn remote_dir_picker_view(
    state: &AppState,
    picker: RemoteDirPicker,
    dest: Signal<String>,
) -> View {
    let b_back = picker.clone();
    let b_up = picker.clone();
    let b_up_enabled = b_up.clone();
    let b_up_press = b_up.clone();
    let b_crumb = picker.clone();
    let b_refresh = picker.clone();
    let b_list = picker.clone();
    let b_cancel = picker.clone();
    let b_confirm = picker.clone();
    let st_title = state.clone();

    let header = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(action_pill_icon(
            state,
            "返回",
            IconName::ChevronLeft,
            false,
            PillTone::Neutral,
            true,
            false,
            move || b_back.close(),
        ))
        .child(
            text("选择工作目录")
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(14.5))
                .text_color(move || st_title.palette.get().foreground),
        )
        .child(view().w(px(58.0)));

    let st_crumb = state.clone();
    let st_toolbar_border = state.clone();
    let toolbar = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(tool_button(
            state,
            IconName::ArrowUp,
            "上一级",
            move || b_up_enabled.can_go_up(),
            move || b_up_press.go_up(),
        ))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h(px(32.0))
                .px(px(8.0))
                .rounded(px(radius::KEYCAP))
                .border_1()
                .border_color(move || hairline(&st_toolbar_border))
                .flex_row()
                .items_center()
                .overflow_hidden()
                .child(
                    scroll()
                        .horizontal()
                        .scrollbar(false)
                        .child(dynamic(move || {
                            let path = b_crumb.path.get();
                            let win = b_crumb.win.get();
                            let drives_root = b_crumb.drives_root.get();
                            let crumbs = breadcrumb(
                                if drives_root { "" } else { path.as_str() },
                                win,
                            );
                            let last = crumbs.len().saturating_sub(1);
                            let mut row = view()
                                .flex_row()
                                .items_center()
                                .gap(px(1.0))
                                .flex_shrink_0();
                            for (i, (label, target)) in crumbs.into_iter().enumerate() {
                                let b_click = b_crumb.clone();
                                let is_last = i == last;
                                let crumb = view()
                                    .role(AccessibilityRole::Button)
                                    .h(px(24.0))
                                    .px(px(5.0))
                                    .rounded(px(5.0))
                                    .items_center()
                                    .justify_center()
                                    .on_press(move || {
                                        if !is_last {
                                            b_click.enter(target.clone());
                                        }
                                    })
                                    .child(
                                        text(label)
                                            .font_family(FONT_MONO)
                                            .text_size(px(11.0))
                                            .font_weight(if is_last {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .number_of_lines(1)
                                            .text_color(move || {
                                                let p = st_crumb.palette.get();
                                                if is_last {
                                                    p.foreground
                                                } else {
                                                    p.fg_muted
                                                }
                                            }),
                                    );
                                row = row.child(press_fx(crumb, &st_crumb, 0.96, 1.0));
                                if !is_last {
                                    let st_chev = st_crumb.clone();
                                    row = row.child(icon(
                                        IconName::ChevronRight,
                                        10.0,
                                        move || st_chev.palette.get().fg_dim,
                                    ));
                                }
                            }
                            row.into_element()
                        })),
                ),
        )
        .child(tool_button(
            state,
            IconName::Refresh,
            "刷新",
            || true,
            move || b_refresh.refresh(),
        ));

    let st_list = state.clone();
    let st_list_border = st_list.clone();
    let list = view()
        .h(px(300.0))
        .rounded(px(radius::FIELD))
        .border_1()
        .border_color(move || hairline(&st_list_border))
        .overflow_hidden()
        .child(
            scroll()
                .h_full()
                .scrollbar(false)
                .child(dynamic(move || {
                    let loading = b_list.loading.get();
                    let error = b_list.error.get();
                    let drives_root = b_list.drives_root.get();
                    let mut col = view().flex_col().gap(px(1.0)).p(px(6.0));

                    if loading {
                        col = col.child(
                            view().h(px(70.0)).items_center().justify_center().child(
                                text("正在读取目录…")
                                    .text_size(px(12.0))
                                    .text_color(move || st_list.palette.get().fg_muted),
                            ),
                        );
                        return col.into_element();
                    }

                    if let Some(err) = error {
                        col = col.child(
                            view()
                                .px(px(10.0))
                                .py(px(10.0))
                                .rounded(px(8.0))
                                .bg(move || {
                                    let p = st_list.palette.get();
                                    with_alpha(p.blocked, 0.12)
                                })
                                .child(
                                    text(err)
                                        .font_family(FONT_MONO)
                                        .text_size(px(11.0))
                                        .line_height(px(16.0))
                                        .number_of_lines(6)
                                        .text_color(move || st_list.palette.get().fg_secondary),
                                ),
                        );
                        return col.into_element();
                    }

                    if drives_root {
                        let drives = b_list.drives.get();
                        if drives.is_empty() {
                            col = col.child(
                                view().h(px(70.0)).items_center().justify_center().child(
                                    text("没有可用的磁盘")
                                        .text_size(px(12.0))
                                        .text_color(move || st_list.palette.get().fg_muted),
                                ),
                            );
                            return col.into_element();
                        }
                        for d in drives {
                            let b_click = b_list.clone();
                            let ready = d.ready;
                            let target = format!("{}\\", d.name.trim_end_matches('\\'));
                            let label = if d.label.trim().is_empty() {
                                String::new()
                            } else {
                                d.label.clone()
                            };
                            let row = view()
                                .role(AccessibilityRole::Button)
                                .label(format!("磁盘 {}", d.name))
                                .h(px(42.0))
                                .px(px(8.0))
                                .rounded(px(8.0))
                                .flex_row()
                                .items_center()
                                .gap(px(9.0))
                                .opacity(move || if ready { 1.0_f32 } else { 0.45_f32 })
                                .on_press(move || {
                                    if ready {
                                        b_click.enter(target.clone());
                                    }
                                })
                                .child(icon(
                                    IconName::Server,
                                    15.0,
                                    move || st_list.palette.get().fg_secondary,
                                ))
                                .child(
                                    text(d.name.clone())
                                        .font_family(FONT_MONO)
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_size(px(13.0))
                                        .text_color(move || st_list.palette.get().foreground),
                                )
                                .child(
                                    text(label)
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_size(px(11.5))
                                        .number_of_lines(1)
                                        .text_color(move || st_list.palette.get().fg_muted),
                                );
                            col = col.child(press_fx(row, &st_list, 0.985, 1.0));
                        }
                        return col.into_element();
                    }

                    let entries = b_list.entries.get();
                    if entries.is_empty() {
                        col = col.child(
                            view().h(px(70.0)).items_center().justify_center().child(
                                text("此目录下没有子目录")
                                    .text_size(px(12.0))
                                    .text_color(move || st_list.palette.get().fg_muted),
                            ),
                        );
                        return col.into_element();
                    }
                    for e in entries {
                        let b_click = b_list.clone();
                        let target = e.path.clone();
                        let row = view()
                            .role(AccessibilityRole::Button)
                            .label(format!("进入目录 {}", e.name))
                            .h(px(42.0))
                            .px(px(8.0))
                            .rounded(px(8.0))
                            .flex_row()
                            .items_center()
                            .gap(px(9.0))
                            .on_press(move || b_click.enter(target.clone()))
                            .child(icon(
                                IconName::Folder,
                                15.0,
                                move || st_list.palette.get().fg_secondary,
                            ))
                            .child(
                                text(e.name)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(13.0))
                                    .number_of_lines(1)
                                    .text_color(move || st_list.palette.get().foreground),
                            )
                            .child(icon(
                                IconName::ChevronRight,
                                13.0,
                                move || st_list.palette.get().fg_dim,
                            ));
                        col = col.child(press_fx(row, &st_list, 0.985, 1.0));
                    }
                    col.into_element()
                })),
        );

    let footer = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .pt(px(2.0))
        .child(action_pill(
            state,
            "取消",
            PillTone::Neutral,
            true,
            false,
            move || b_cancel.close(),
        ))
        .child({
            let b_can = b_confirm.clone();
            let can = Rc::new(move || b_can.selectable_path().is_some());
            let can_opacity = Rc::clone(&can);
            let can_style = Rc::clone(&can);
            let can_text = Rc::clone(&can);
            let st_confirm = state.clone();
            let st_confirm_text = state.clone();
            let btn = view()
                .role(AccessibilityRole::Button)
                .h(px(32.0))
                .px(px(14.0))
                .rounded_full()
                .border_1()
                .items_center()
                .justify_center()
                .opacity(move || if can_opacity() { 1.0_f32 } else { 0.5_f32 })
                .style_with(move |s| {
                    let p = st_confirm.palette.get();
                    if can_style() {
                        s.bg(with_alpha(p.primary, 0.22))
                            .border_color(with_alpha(p.primary, 0.50))
                    } else {
                        s.bg(p.field_bg).border_color(p.glass_border)
                    }
                })
                .on_press(move || {
                    if let Some(path) = b_confirm.selectable_path_untracked() {
                        dest.set(path);
                        b_confirm.close();
                    }
                })
                .child(
                    text("使用此目录")
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(12.5))
                        .text_color(move || {
                            let p = st_confirm_text.palette.get();
                            if can_text() { p.foreground } else { p.fg_muted }
                        }),
                );
            press_fx(btn, state, 0.96, 0.9)
        });

    view()
        .gap(px(10.0))
        .child(header)
        .child(toolbar)
        .child(content_card(state, CardRim::Default, list))
        .child(footer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_parents_and_roots() {
        assert_eq!(normalize_win_path("c:"), "c:\\");
        assert_eq!(normalize_win_path("C:/Users/alice/"), "C:\\Users\\alice");
        assert_eq!(
            parent_of("C:\\Users\\alice", true).as_deref(),
            Some("C:\\Users")
        );
        assert_eq!(parent_of("C:\\Users", true).as_deref(), Some("C:\\"));
        assert_eq!(parent_of("C:\\", true), None);
        assert_eq!(parent_of("\\\\server\\share", true), None);
        assert_eq!(
            parent_of("\\\\server\\share\\dir\\sub", true).as_deref(),
            Some("\\\\server\\share\\dir")
        );
    }

    #[test]
    fn posix_parents_stop_at_root() {
        assert_eq!(parent_of("/", false), None);
        assert_eq!(parent_of("/home", false).as_deref(), Some("/"));
        assert_eq!(parent_of("/home/sky", false).as_deref(), Some("/home"));
    }

    #[test]
    fn breadcrumbs_walk_down_from_the_root() {
        let win = breadcrumb("D:\\work\\neo-yard", true);
        let labels: Vec<&str> = win.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, vec!["此电脑", "D:", "work", "neo-yard"]);
        assert_eq!(win[0].1, "");
        assert_eq!(win[1].1, "D:\\");
        assert_eq!(win[2].1, "D:\\work");
        assert_eq!(win[3].1, "D:\\work\\neo-yard");

        let posix = breadcrumb("/home/sky", false);
        let labels: Vec<&str> = posix.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, vec!["/", "home", "sky"]);
        assert_eq!(posix[2].1, "/home/sky");
    }
}
