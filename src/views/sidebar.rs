//! Left glass sidebar (single 36px header + Files/Outline, Projects & SSH hosts, Agents, Search, Git)
//! and optional ultrawide right Agents dock (mirrors `src/workspace/Sidebar.tsx` 1:1).

use nsh_base::input;
use nsh_core::prelude::*;

use crate::native::ports::{rule_bind_label, rule_url, ssh_command_line};
use crate::state::i18n::status_label;
use crate::state::resize::{
    DEFAULT_OUTLINE_H, ResizeKind, ResizeTarget,
};
use crate::state::store::{AppState, dir_key};
use crate::state::types::{
    AgentItem, AgentStatus, AppearanceMode, FileHoverState, FileKind, FileNode, GitBadge,
    GitChange, OverlayKind, PhaseMode, PortPhase, PortRule, Project, SidebarView, TabKind,
    TreeCreateState, TreeDeleteState, TreeRenameState,
};
use crate::ui::glass::{
    card_surface_layer, glass_hover_pill_bg, glass_hover_pill_shadow, hover_surface_bg,
    shadow_overlay, sidebar_bg, sidebar_shadow,
};
use crate::ui::glass_menu::{glass_context_menu, glass_menu_item, glass_menu_separator};
use crate::ui::icons::{IconName, icon};
use crate::ui::project_badge::{accent_palette, project_badge};
use crate::ui::sliding_pill::SlidingPillTrack;
use crate::ui::splitter::splitter;
use crate::ui::status_dot::status_dot;
use crate::ui::tokens::{
    HOVER_MS, TOP_BAR_H, agent_color_name, animate_tree_layout, animate_tree_scoped, black_a,
    color_alpha, rgba_u8, scaled_ms, slate_a, tok, white_a,
};
use crate::ui::window_controls::window_controls;

fn glass_hairline(state: AppState) -> Hsla {
    if state.appearance.get() == AppearanceMode::Dark {
        white_a(0.065)
    } else {
        slate_a(0.07)
    }
}

fn input_box_bg(app: AppearanceMode) -> Hsla {
    if app == AppearanceMode::Dark {
        black_a(0.28)
    } else {
        slate_a(0.05)
    }
}

fn input_box_border(app: AppearanceMode) -> Hsla {
    if app == AppearanceMode::Dark {
        white_a(0.09)
    } else {
        slate_a(0.09)
    }
}

fn hover_bg(app: AppearanceMode) -> Hsla {
    if app == AppearanceMode::Dark {
        white_a(0.065)
    } else {
        slate_a(0.055)
    }
}

fn sidebar_view_key(v: SidebarView) -> &'static str {
    match v {
        SidebarView::Files => "files",
        SidebarView::Projects => "projects",
        SidebarView::Agents => "agents",
        SidebarView::Ports => "ports",
        SidebarView::Search => "search",
        SidebarView::Git => "git",
    }
}

fn view_tab(
    state: AppState,
    track: &SlidingPillTrack,
    id: SidebarView,
    ico: IconName,
    label_key: &'static str,
    enabled: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let hovered = signal(false);
    let active = move || state.sidebar_view.get() == id;
    let el_ref = track.register(sidebar_view_key(id));
    view()
        .element_ref(&el_ref)
        .role(AccessibilityRole::Button)
        .label(move || state.t(label_key))
        .window_drag(false)
        .w(px(23.0))
        .h(px(22.0))
        .rounded_full()
        .items_center()
        .justify_center()
        .opacity(move || if enabled() { 1.0_f32 } else { 0.35_f32 })
        .bg(move || {
            if !active() && hovered.get() && enabled() {
                hover_surface_bg(state.appearance.get(), state.glass_on.get())
            } else {
                black_a(0.0)
            }
        })
        .transition_colors()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .active(|s| s.scale(0.92))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .on_press(move || {
            if !enabled() {
                state.flash_status(state.t("sidebar.phase2Only"));
                return;
            }
            state.file_hover.set(None);
            state.sidebar_view.set(id);
        })
        .child(dynamic(move || {
            icon(
                ico,
                12.5,
                state.appearance,
                if active() { "foreground" } else { "fg-muted" },
            )
            .into_element()
        }))
}

fn mini_icon_btn(
    state: AppState,
    ico: IconName,
    label_key: &'static str,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let hovered = signal(false);
    view()
        .role(AccessibilityRole::Button)
        .label(move || state.t(label_key))
        .w(px(20.0))
        .h(px(20.0))
        .rounded_full()
        .items_center()
        .justify_center()
        .bg(move || {
            if hovered.get() {
                hover_surface_bg(state.appearance.get(), state.glass_on.get())
            } else {
                black_a(0.0)
            }
        })
        .transition_colors()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .active(|s| s.scale(0.90))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .on_press(move || on_press())
        .child(icon(ico, 11.0, state.appearance, "fg-muted"))
}

fn inline_tree_input(
    state: AppState,
    initial: String,
    ico: IconName,
    depth: usize,
    on_submit: impl Fn(String) + 'static,
    on_cancel: impl Fn() + 'static,
) -> impl IntoElement {
    let val = signal(initial);
    let submit_val = val;
    let on_cancel = std::rc::Rc::new(on_cancel);
    let on_cancel_sub = on_cancel.clone();
    view()
        .h(move || px(state.tree_row_px() + 2.0))
        .pr(px(6.0))
        .pl(px(8.0 + depth as f32 * 14.0))
        .my(px(2.0))
        .rounded(px(7.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .border_1()
        .bg(move || {
            if state.appearance.get() == AppearanceMode::Dark {
                black_a(0.34)
            } else {
                slate_a(0.06)
            }
        })
        .border_color(move || {
            let app = state.appearance.get();
            color_alpha(tok(app, "primary"), if app == AppearanceMode::Dark { 0.45 } else { 0.35 })
        })
        .child(icon(ico, 12.0, state.appearance, "primary"))
        .child(
            input()
                .flex_1()
                .min_w(px(0.0))
                .text_size(move || px(state.ui_small_px()))
                .text_color(move || tok(state.appearance.get(), "foreground"))
                .bg(black_a(0.0))
                .placeholder(move || state.t("files.namePlaceholder"))
                .value(move || val.get())
                .auto_focus(true)
                .on_change(move |v: &str| val.set(v.to_owned()))
                .on_submit(move |_: &str| {
                    let s = submit_val.get_untracked();
                    if s.trim().is_empty() {
                        on_cancel_sub();
                    } else {
                        on_submit(s);
                    }
                }),
        )
        .child(
            view()
                .role(AccessibilityRole::Button)
                .w(px(16.0))
                .h(px(16.0))
                .rounded_full()
                .items_center()
                .justify_center()
                .on_press(move || on_cancel())
                .child(icon(IconName::Close, 9.5, state.appearance, "fg-muted")),
        )
}

fn badge_color(app: AppearanceMode, badge: GitBadge) -> Hsla {
    match badge {
        GitBadge::A | GitBadge::U => tok(app, "git-add"),
        GitBadge::M => tok(app, "git-mod"),
        GitBadge::D => tok(app, "git-del"),
    }
}

#[derive(Clone, PartialEq, Eq)]
enum TreeRowKind {
    Node(FileNode),
    CreateInput { parent_dir: String, is_dir: bool },
    DeleteConfirm(FileNode),
}

#[derive(Clone, PartialEq, Eq)]
struct TreeListRow {
    key: String,
    depth: usize,
    kind: TreeRowKind,
}

fn flatten_tree_nodes(
    nodes: &[FileNode],
    depth: usize,
    expanded: &std::collections::HashSet<String>,
    project_id: &str,
    create: Option<&TreeCreateState>,
    confirm_del_id: Option<&str>,
    out: &mut Vec<TreeListRow>,
) {
    for n in nodes {
        let k = dir_key(&n.path);
        let mut flat = n.clone();
        let children_ref = n.children.as_deref();
        flat.children = None;
        out.push(TreeListRow {
            key: format!("n:{k}"),
            depth,
            kind: TreeRowKind::Node(flat),
        });
        if confirm_del_id.is_some_and(|id| id == n.id) {
            out.push(TreeListRow {
                key: format!("d:{k}"),
                depth,
                kind: TreeRowKind::DeleteConfirm(n.clone()),
            });
        }
        if n.kind == FileKind::Dir && expanded.contains(&k) {
            if let Some(c) = create
                && c.project_id == project_id
                && dir_key(&c.parent_dir) == k
            {
                out.push(TreeListRow {
                    key: format!("c:{k}"),
                    depth: depth + 1,
                    kind: TreeRowKind::CreateInput {
                        parent_dir: n.path.clone(),
                        is_dir: c.is_dir,
                    },
                });
            }
            if let Some(ch) = children_ref {
                flatten_tree_nodes(ch, depth + 1, expanded, project_id, create, confirm_del_id, out);
            }
        }
    }
}

fn delete_confirm_row(state: AppState, target: FileNode, depth: usize) -> AnyElement {
    let name = target.name.clone();
    view()
        .h(move || px(state.tree_row_px() + 2.0))
        .pr(px(8.0))
        .pl(px(10.0 + depth.min(12) as f32 * 14.0))
        .my(px(2.0))
        .rounded(px(6.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(4.0))
        .border_1()
        .bg(move || {
            if state.appearance.get() == AppearanceMode::Dark {
                rgba_u8(248, 81, 73, 0.14)
            } else {
                rgba_u8(207, 34, 46, 0.10)
            }
        })
        .border_color(move || {
            if state.appearance.get() == AppearanceMode::Dark {
                rgba_u8(248, 81, 73, 0.34)
            } else {
                rgba_u8(207, 34, 46, 0.28)
            }
        })
        .child(
            text(state.tf("files.confirmDelete", &[("name", &name)]))
                .text_size(move || px(state.ui_caption_px()))
                .text_color(move || tok(state.appearance.get(), "foreground"))
                .flex_1()
                .min_w(px(0.0))
                .number_of_lines(1),
        )
        .child(
            view()
                .role(AccessibilityRole::Button)
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .on_press(move || state.tree_confirm_delete.set(None))
                .child(
                    text(move || state.t("common.cancel"))
                        .text_size(move || px(state.ui_caption_px()))
                        .text_color(move || tok(state.appearance.get(), "fg-secondary")),
                ),
        )
        .child(
            view()
                .role(AccessibilityRole::Button)
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(move || {
                    if state.appearance.get() == AppearanceMode::Dark {
                        rgba_u8(248, 81, 73, 0.32)
                    } else {
                        rgba_u8(207, 34, 46, 0.22)
                    }
                })
                .on_press(move || state.delete_tree_entry(&target))
                .child(
                    text(move || state.t("files.confirm"))
                        .text_size(move || px(state.ui_caption_px()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || tok(state.appearance.get(), "foreground")),
                ),
        )
        .into_element()
}

fn flat_tree_row(
    state: AppState,
    row_sig: ReadSignal<TreeListRow>,
    tree_col_ref: ElementRef,
) -> AnyElement {
    let initial = row_sig.get_untracked();
    let depth = initial.depth;
    match initial.kind {
        TreeRowKind::CreateInput { parent_dir, is_dir } => inline_tree_input(
            state,
            String::new(),
            if is_dir {
                IconName::FolderPlus
            } else {
                IconName::FilePlus
            },
            depth.min(12),
            move |v| state.create_tree_entry(&parent_dir, &v, is_dir),
            move || state.tree_create.set(None),
        )
        .into_element(),
        TreeRowKind::DeleteConfirm(target) => delete_confirm_row(state, target, depth),
        TreeRowKind::Node(node) => {
            let hovered = signal(false);
            let row_el = element_ref();
            let label_el = element_ref();
            let is_dir = node.kind == FileKind::Dir;
            let node_path = node.path.clone();
            let node_id = node.id.clone();
            let node_name = node.name.clone();

            let node_for_rename_check = node_id.clone();
            let node_for_exp = node_path.clone();
            let node_for_menu = node.clone();
            let node_for_press = node_path.clone();
            let node_for_hover_enter = node_path.clone();
            let node_for_hover_leave = node_path.clone();
            let label_for_hover = node_name.clone();
            let node_for_rename = node.clone();
            let badge_sig = computed(move || match row_sig.get().kind {
                TreeRowKind::Node(n) => n.git_badge,
                _ => None,
            });
            let name_sig = computed(move || match row_sig.get().kind {
                TreeRowKind::Node(n) => n.name,
                _ => String::new(),
            });

            dynamic(move || {
                if state
                    .tree_rename
                    .get()
                    .is_some_and(|r| r.node.id == node_for_rename_check)
                {
                    let target = node_for_rename.clone();
                    return inline_tree_input(
                        state,
                        target.name.clone(),
                        if is_dir {
                            IconName::Folder
                        } else {
                            IconName::File
                        },
                        depth.min(12),
                        move |v| state.rename_tree_entry(&target, &v),
                        move || state.tree_rename.set(None),
                    )
                    .into_element();
                }

                let np_exp = node_for_exp.clone();
                let np_menu = node_for_menu.clone();
                let np_press = node_for_press.clone();
                let np_drag = node_for_press.clone();
                let drag_name = label_for_hover.clone();
                let np_enter = node_for_hover_enter.clone();
                let np_leave = node_for_hover_leave.clone();
                let lbl_hover = label_for_hover.clone();
                let row_ref = row_el;
                let lbl_ref = label_el;

                let mut r = view()
                    .element_ref(&row_ref)
                    .role(AccessibilityRole::Button)
                    .h(move || px(state.tree_row_px()))
                    .pr(px(8.0))
                    .pl(px(8.0 + depth.min(12) as f32 * 14.0))
                    .rounded(px(7.0))
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .bg(move || {
                        if hovered.get() {
                            hover_surface_bg(state.appearance.get(), state.glass_on.get())
                        } else {
                            black_a(0.0)
                        }
                    })
                    .transition_colors()
                    .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                    .on_mouse_enter(move |_: &MouseEvent| {
                        hovered.set(true);
                        let np = np_enter.clone();
                        let lbl = lbl_hover.clone();
                        let dark = state.appearance.get_untracked() == AppearanceMode::Dark;
                        let badge_now = badge_sig.get_untracked();
                        spawn(async move {
                            if let (Some(rm), Some(lm)) =
                                (row_ref.measure().await, lbl_ref.measure().await)
                            {
                                if !hovered.get_untracked() {
                                    return;
                                }
                                let ui = state.ui_font_size.get_untracked();
                                let font_css =
                                    format!("{ui}px {}", untracked(|| state.ui_font_stack()));
                                let measured_w = text_metrics(&font_css, &lbl).width.0;
                                if measured_w > lm.frame.size.width.0 + 1.5 {
                                    state.file_hover.set(Some(FileHoverState {
                                        path: np,
                                        label: lbl,
                                        x: lm.page.x.0 - 6.0,
                                        y: rm.page.y.0,
                                        w: measured_w + 16.0,
                                        h: rm.frame.size.height.0,
                                        bg: if dark {
                                            "#242a36".to_owned()
                                        } else {
                                            "#edf1f6".to_owned()
                                        },
                                        pad_right: 10.0,
                                        badge: badge_now,
                                    }));
                                }
                            }
                        });
                    })
                    .on_mouse_leave(move |_: &MouseEvent| {
                        hovered.set(false);
                        if state
                            .file_hover
                            .get_untracked()
                            .is_some_and(|h| h.path == np_leave)
                        {
                            state.file_hover.set(None);
                        }
                    })
                    .on_press_down(move |e: &PressEvent| {
                        let host_id = state
                            .active_project
                            .get_untracked()
                            .map(|p| p.host_id)
                            .unwrap_or_else(|| "local".to_owned());
                        crate::state::file_drag::begin_file_drag(
                            np_drag.clone(),
                            drag_name.clone(),
                            is_dir,
                            host_id,
                            e.page_position.x.0,
                            e.page_position.y.0,
                        );
                    })
                    .on_press(move || {
                        if crate::state::file_drag::consume_drag_press(&np_press) {
                            return;
                        }
                        state.file_hover.set(None);
                        if is_dir {
                            animate_tree_scoped(&tree_col_ref, state.motion_mode.get_untracked());
                            state.toggle_dir_scoped(&np_press);
                        } else {
                            state.open_file(&np_press, None, None, true);
                        }
                    });

                if is_dir {
                    let np1 = np_exp.clone();
                    r = r.child(
                        view()
                            .w(px(11.0))
                            .h(px(11.0))
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .rotate(move || deg(if state.is_dir_expanded(&np1) { 90.0 } else { 0.0 }))
                            .transition_transform()
                            .duration(move || scaled_ms(state.motion_mode.get(), 180.0))
                            .child(icon(
                                IconName::ChevronRight,
                                11.0,
                                state.appearance,
                                "fg-dim",
                            )),
                    );
                } else {
                    r = r.child(view().w(px(11.0)).flex_shrink_0());
                }

                let np2 = np_exp;
                let np_icon = np2.clone();
                r = r
                    .child(dynamic(move || {
                        let exp = state.is_dir_expanded(&np2);
                        if is_dir {
                            crate::ui::file_icons::folder_type_icon(
                                np_icon.clone(),
                                exp,
                                14.0,
                                state.appearance,
                                state.file_icon_style,
                            )
                            .into_element()
                        } else {
                            crate::ui::file_icons::file_type_icon(
                                np_icon.clone(),
                                14.0,
                                state.appearance,
                                state.file_icon_style,
                                crate::ui::icons::file_icon_for_path(&np_icon).1,
                                1.0,
                            )
                            .into_element()
                        }
                    }))
                    .child(
                        view()
                            .element_ref(&lbl_ref)
                            .flex_1()
                            .min_w(px(0.0))
                            .pointer_events(PointerEvents::None)
                            .child(
                                text(move || name_sig.get())
                                    .text_size(move || px(state.ui_text_px()))
                                    .text_color(move || tok(state.appearance.get(), "foreground"))
                                    .number_of_lines(1),
                            ),
                    )
                    .child(dynamic(move || match badge_sig.get() {
                        Some(badge) => text(badge.as_str())
                            .text_size(move || px(state.ui_caption_px()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .flex_shrink_0()
                            .text_color(move || badge_color(state.appearance.get(), badge))
                            .into_element(),
                        None => view().into_element(),
                    }));

                glass_context_menu(
                    state,
                    196.0,
                    r,
                    Some(move || state.file_hover.set(None)),
                    move || {
                        let pid = state.active_project_id.get_untracked();
                        let target = np_menu.clone();
                        let mut col = view().flex_col().gap(px(1.0));
                        if is_dir {
                            let tp = target.path.clone();
                            let pid1 = pid.clone();
                            let tp2 = target.path.clone();
                            let pid2 = pid.clone();
                            col = col
                                .child(glass_menu_item(
                                    state,
                                    Some(IconName::FilePlus),
                                    state.t("files.newFile").to_owned(),
                                    false,
                                    false,
                                    move || {
                                        animate_tree_scoped(
                                            &tree_col_ref,
                                            state.motion_mode.get_untracked(),
                                        );
                                        state.set_dir_expanded(&tp, true);
                                        state.tree_create.set(Some(TreeCreateState {
                                            project_id: pid1.clone(),
                                            parent_dir: tp.clone(),
                                            is_dir: false,
                                        }));
                                    },
                                ))
                                .child(glass_menu_item(
                                    state,
                                    Some(IconName::FolderPlus),
                                    state.t("files.newFolder").to_owned(),
                                    false,
                                    false,
                                    move || {
                                        animate_tree_scoped(
                                            &tree_col_ref,
                                            state.motion_mode.get_untracked(),
                                        );
                                        state.set_dir_expanded(&tp2, true);
                                        state.tree_create.set(Some(TreeCreateState {
                                            project_id: pid2.clone(),
                                            parent_dir: tp2.clone(),
                                            is_dir: true,
                                        }));
                                    },
                                ))
                                .child(glass_menu_separator(state));
                        }
                        let tr_target = target.clone();
                        let pid_r = pid.clone();
                        let cp = target.path.clone();
                        let td_target = target.clone();
                        let pid_d = pid;
                        col.child(glass_menu_item(
                            state,
                            Some(IconName::Edit),
                            state.t("files.rename").to_owned(),
                            false,
                            false,
                            move || {
                                state.tree_rename.set(Some(TreeRenameState {
                                    project_id: pid_r.clone(),
                                    node: tr_target.clone(),
                                }));
                            },
                        ))
                        .child(glass_menu_item(
                            state,
                            Some(IconName::Copy),
                            state.t("files.copyPath").to_owned(),
                            false,
                            false,
                            move || {
                                let cp_clip = cp.clone();
                                spawn(async move {
                                    let _ = set_clipboard_text(cp_clip).await;
                                });
                                state.flash_status(state.tf("msg.copiedPath", &[("path", &cp)]));
                            },
                        ))
                        .child(glass_menu_separator(state))
                        .child(glass_menu_item(
                            state,
                            Some(IconName::Trash),
                            state.t("files.delete").to_owned(),
                            false,
                            true,
                            move || {
                                state.tree_confirm_delete.set(Some(TreeDeleteState {
                                    project_id: pid_d.clone(),
                                    node: td_target.clone(),
                                }));
                            },
                        ))
                        .into_element()
                    },
                )
                .into_element()
            })
        }
    }
}

fn files_view(state: AppState) -> impl IntoElement {
    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .on_mouse_leave(move |_: &MouseEvent| state.file_hover.set(None))
        // Active project context strip
        .child(dynamic(move || {
            let Some(proj) = state.active_project.get() else {
                return view().into_element();
            };
            let is_ssh = proj.host_id != "local";
            let host_label = if is_ssh {
                format!("ssh://{}", state.host_display_name(&proj.host_id))
            } else {
                state.t("common.local").to_owned()
            };
            let pid1 = proj.id.clone();
            let cwd1 = proj.cwd.clone();
            let pid2 = proj.id.clone();
            let cwd2 = proj.cwd.clone();
            let pid3 = proj.id.clone();
            let cwd3 = proj.cwd.clone();
            let accent = proj.accent;

            view()
                .h(px(30.0))
                .px(px(10.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .flex_shrink_0()
                .border_b_1()
                .border_color(move || glass_hairline(state))
                .bg(move || {
                    if state.appearance.get() == AppearanceMode::Dark {
                        white_a(0.025)
                    } else {
                        slate_a(0.025)
                    }
                })
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .overflow_hidden()
                        .child(project_badge(
                            proj.code,
                            accent,
                            true,
                            state.appearance,
                            state.ui_font_size,
                        ))
                        .child(
                            text(proj.name)
                                .text_size(move || px(state.ui_text_px()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || tok(state.appearance.get(), "foreground"))
                                .number_of_lines(1),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .flex_shrink_0()
                        .when(is_ssh, |v| {
                            v.child(
                                view()
                                    .h(px(18.0))
                                    .px(px(6.0))
                                    .mr(px(2.0))
                                    .rounded_full()
                                    .items_center()
                                    .justify_center()
                                    .border_1()
                                    .bg(move || {
                                        accent_palette(state.appearance.get(), accent, true).bg
                                    })
                                    .border_color(move || {
                                        accent_palette(state.appearance.get(), accent, true).border
                                    })
                                    .child(
                                        text(host_label)
                                            .text_size(move || px(state.ui_caption_px()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || {
                                                accent_palette(state.appearance.get(), accent, true)
                                                    .fg
                                            }),
                                    ),
                            )
                        })
                        .child(mini_icon_btn(state, IconName::FilePlus, "files.newFile", move || {
                            state.tree_create.set(Some(TreeCreateState {
                                project_id: pid1.clone(),
                                parent_dir: cwd1.clone(),
                                is_dir: false,
                            }));
                        }))
                        .child(mini_icon_btn(
                            state,
                            IconName::FolderPlus,
                            "files.newFolder",
                            move || {
                                state.tree_create.set(Some(TreeCreateState {
                                    project_id: pid2.clone(),
                                    parent_dir: cwd2.clone(),
                                    is_dir: true,
                                }));
                            },
                        ))
                        .child(mini_icon_btn(state, IconName::Refresh, "files.refresh", move || {
                            state.refresh_project_dir(&pid3, &cwd3);
                        }))
                        .child(mini_icon_btn(
                            state,
                            IconName::Search,
                            "sidebar.quickOpen",
                            move || state.overlay.set(OverlayKind::QuickOpen),
                        )),
                )
                .into_element()
        }))
        // Scrollable flat keyed file tree (depth=1 container for reliable deep nesting + smooth list motion)
        .child({
            let flat_rows = computed(move || {
                let Some(proj) = state.active_project.get() else {
                    return Vec::new();
                };
                let expanded = state.expanded_dirs.get();
                let create = state.tree_create.get();
                let confirm_del = state.tree_confirm_delete.get().map(|d| d.node.id);
                let mut out = Vec::new();
                if let Some(c) = create.as_ref()
                    && c.project_id == proj.id
                    && dir_key(&c.parent_dir) == dir_key(&proj.cwd)
                {
                    out.push(TreeListRow {
                        key: format!("c:{}", dir_key(&proj.cwd)),
                        depth: 0,
                        kind: TreeRowKind::CreateInput {
                            parent_dir: proj.cwd.clone(),
                            is_dir: c.is_dir,
                        },
                    });
                }
                flatten_tree_nodes(
                    &proj.files,
                    0,
                    &expanded,
                    &proj.id,
                    create.as_ref(),
                    confirm_del.as_deref(),
                    &mut out,
                );
                out
            });
            let empty_remote = computed(move || {
                let Some(proj) = state.active_project.get() else {
                    return None;
                };
                if proj.host_id != "local" && proj.files.is_empty() {
                    let loading = state
                        .remote_loading
                        .get()
                        .get(&proj.id)
                        .copied()
                        .unwrap_or(false);
                    let err = state.remote_errors.get().get(&proj.id).cloned();
                    Some((loading, err))
                } else {
                    None
                }
            });
            let tree_col_ref = element_ref();
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .px(px(6.0))
                .py(px(6.0))
                .on_scroll(move |_: &ScrollEvent| state.file_hover.set(None))
                .child(dynamic(move || {
                    let Some((loading, err)) = empty_remote.get() else {
                        return view().into_element();
                    };
                    if loading {
                        return view()
                            .px(px(10.0))
                            .py(px(12.0))
                            .child(
                                text(move || state.t("sidebar.remoteLoading"))
                                    .text_size(move || px(state.ui_small_px()))
                                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
                            )
                            .into_element();
                    }
                    view()
                        .px(px(10.0))
                        .py(px(12.0))
                        .gap(px(4.0))
                        .child(
                            text(move || state.t("sidebar.remoteEmpty"))
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-muted")),
                        )
                        .when(err.is_some(), |v| {
                            v.child(
                                text(err.unwrap_or_default())
                                    .text_size(move || px(state.ui_caption_px()))
                                    .font_family("monospace")
                                    .text_color(move || tok(state.appearance.get(), "git-del"))
                                    .number_of_lines(3),
                            )
                        })
                        .into_element()
                }))
                .child(view().element_ref(&tree_col_ref).flex_col().child(each(
                    flat_rows,
                    |r| r.key.clone(),
                    move |row_sig, _| flat_tree_row(state, row_sig, tree_col_ref),
                )))
        })
        // Collapsible & vertically resizable Outline (default collapsed!)
        .child(dynamic(move || {
            let syms = state.active_outline.get();
            if syms.is_empty() {
                return view().into_element();
            }
            let expanded = state.outline_expanded.get();
            let count = syms.len();
            let mut section = view().flex_col().flex_shrink_0();
            if expanded {
                section = section.child(splitter(
                    false,
                    6.0,
                    ResizeKind::Outline,
                    state.resize,
                    state.appearance,
                    state.motion_mode,
                    move |_, y| {
                        state.file_hover.set(None);
                        state.resize.start(ResizeTarget {
                            kind: ResizeKind::Outline,
                            start_pos: y,
                            start_val: state.resize.outline_height.get_untracked(),
                            container_size: 0.0,
                        });
                    },
                    move || state.resize.outline_height.set(DEFAULT_OUTLINE_H),
                ));
            }
            let mut box_v = view()
                .px(px(8.0))
                .py(px(6.0))
                .flex_col()
                .border_t_1()
                .border_color(move || glass_hairline(state));
            if expanded {
                box_v = box_v.h(move || px(state.resize.outline_height.get()));
            }
            box_v = box_v.child(
                view()
                    .role(AccessibilityRole::Button)
                    .h(move || px(state.tree_row_px()))
                    .px(px(4.0))
                    .rounded(px(6.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .on_press(move || {
                        animate_tree_layout(state.motion_mode.get_untracked());
                        state.outline_expanded.update(|v| *v = !*v);
                    })
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                view()
                                    .w(px(11.0))
                                    .h(px(11.0))
                                    .items_center()
                                    .justify_center()
                                    .rotate(move || deg(if expanded { 90.0 } else { 0.0 }))
                                    .transition_transform()
                                    .duration(move || scaled_ms(state.motion_mode.get(), 180.0))
                                    .child(icon(
                                        IconName::ChevronRight,
                                        11.0,
                                        state.appearance,
                                        "fg-muted",
                                    )),
                            )
                            .child(
                                text(move || state.t("sidebar.outline"))
                                    .text_size(move || px(state.ui_small_px()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || tok(state.appearance.get(), "fg-secondary")),
                            ),
                    )
                    .child(
                        text(count.to_string())
                            .text_size(move || px(state.ui_caption_px()))
                            .text_color(move || tok(state.appearance.get(), "fg-dim")),
                    ),
            );
            if expanded {
                let mut list = view().flex_col().gap(px(2.0));
                for sym in syms {
                    let s_click = sym.clone();
                    let label = sym.name.clone();
                    let kind = format!("{:?}", sym.kind).to_lowercase();
                    let line = sym.line;
                    list = list.child(
                        view()
                            .role(AccessibilityRole::Button)
                            .h(move || px(state.tree_row_px()))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .transition_colors()
                            .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                            .hover(move |s| {
                                s.bg(hover_surface_bg(
                                    state.appearance.get_untracked(),
                                    state.glass_on.get_untracked(),
                                ))
                            })
                            .on_press(move || state.jump_to_outline_symbol(&s_click))
                            .child(
                                text(label)
                                    .text_size(move || px(state.ui_small_px()))
                                    .text_color(move || tok(state.appearance.get(), "fg-secondary"))
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .number_of_lines(1),
                            )
                            .child(
                                text(format!("{kind} · {line}"))
                                    .text_size(move || px(state.ui_badge_px()))
                                    .font_family("monospace")
                                    .text_color(move || tok(state.appearance.get(), "fg-dim"))
                                    .flex_shrink_0(),
                            ),
                    );
                }
                box_v = box_v.child(scroll().flex_1().min_h(px(0.0)).pt(px(2.0)).child(list));
            }
            section.child(box_v).into_element()
        }))
}

fn project_library_card(state: AppState, proj: Project, can_remove: bool) -> impl IntoElement {
    let pid = proj.id.clone();
    let pid_sel = pid.clone();
    let pid_new = pid.clone();
    let pid_rm = pid.clone();
    let pid_active = pid.clone();
    let pid_tabs = pid.clone();
    let accent = proj.accent;
    let host_display = if proj.host_id == "local" {
        state.t("common.local").to_owned()
    } else {
        state.host_display_name(&proj.host_id)
    };
    let host_label = if proj.host_id == "local" {
        host_display.clone()
    } else if host_display != proj.host_id || proj.name != proj.host_id {
        host_display.clone()
    } else {
        "SSH".to_owned()
    };
    let cwd_text = if proj.host_id == "local" {
        proj.cwd.clone()
    } else if proj.cwd.trim().is_empty() || proj.cwd.trim() == "." {
        format!("ssh://{host_display}")
    } else {
        format!("ssh://{host_display}:{}", proj.cwd)
    };
    let p_name = proj.name.clone();
    let p_code = proj.code.clone();

    view()
        .p(px(8.0))
        .rounded(px(9.0))
        .flex_col()
        .gap(px(6.0))
        .border_1()
        .bg(move || {
            let active = state.active_project_id.get() == pid_active;
            let dark = state.appearance.get() == AppearanceMode::Dark;
            if active {
                if dark { white_a(0.065) } else { slate_a(0.055) }
            } else if dark {
                white_a(0.025)
            } else {
                slate_a(0.025)
            }
        })
        .border_color(move || {
            if state.active_project_id.get() == pid {
                accent_palette(state.appearance.get(), accent, true).border
            } else {
                glass_hairline(state)
            }
        })
        .child(
            view()
                .role(AccessibilityRole::Button)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .active(|s| s.scale(0.97))
                .on_press(move || state.select_project(&pid_sel))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .child(project_badge(
                            p_code,
                            accent,
                            true,
                            state.appearance,
                            state.ui_font_size,
                        ))
                        .child(
                            text(p_name.clone())
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(move || px(state.ui_text_px()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || tok(state.appearance.get(), "foreground"))
                                .number_of_lines(1),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .flex_shrink_0()
                        .child(
                            text(host_label)
                                .text_size(move || px(state.ui_caption_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-muted"))
                                .mr(px(2.0)),
                        )
                        .child(mini_icon_btn(
                            state,
                            IconName::Plus,
                            "pane.newTerminal",
                            move || state.new_terminal_tab(None, Some(&pid_new)),
                        ))
                        .when(can_remove, |v| {
                            v.child(mini_icon_btn(
                                state,
                                IconName::Close,
                                "common.close",
                                move || state.remove_project(&pid_rm),
                            ))
                        }),
                ),
        )
        .child(
            text(cwd_text)
                .text_size(move || px(state.ui_caption_px()))
                .font_family("monospace")
                .text_color(move || tok(state.appearance.get(), "fg-dim"))
                .number_of_lines(1),
        )
        .child(dynamic(move || {
            let own: Vec<_> = state
                .tabs
                .get()
                .into_iter()
                .filter(|t| t.project_id == pid_tabs)
                .collect();
            let mut col = view().flex_col().gap(px(2.0));
            for tab in own {
                let tid = tab.id.clone();
                let tab_path = tab.path.clone().unwrap_or_else(|| tab.title.clone());
                let is_file_tab = tab.kind == TabKind::Editor && !tab.is_hex;
                let ico = match tab.kind {
                    TabKind::Terminal => IconName::Terminal,
                    TabKind::Diff => IconName::Diff,
                    TabKind::Extension => IconName::Sparkles,
                    TabKind::Editor => {
                        if tab.is_hex {
                            IconName::Hex
                        } else if tab.is_pdf {
                            IconName::FilePdf
                        } else if tab.is_image {
                            IconName::Image
                        } else {
                            crate::ui::icons::file_icon_for_path(&tab_path).0
                        }
                    }
                };
                col = col.child(
                    view()
                        .role(AccessibilityRole::Button)
                        .h(px(22.0))
                        .px(px(6.0))
                        .rounded(px(6.0))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .transition_colors()
                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                        .hover(move |s| {
                            s.bg(hover_surface_bg(
                                state.appearance.get_untracked(),
                                state.glass_on.get_untracked(),
                            ))
                        })
                        .active(|s| s.scale(0.97))
                        .on_press(move || state.focus_or_attach_tab(&tid))
                        .child(if is_file_tab {
                            crate::ui::file_icons::file_type_icon(
                                tab_path,
                                13.0,
                                state.appearance,
                                state.file_icon_style,
                                "fg-muted",
                                0.9,
                            )
                            .into_element()
                        } else {
                            icon(ico, 11.0, state.appearance, "fg-muted").into_element()
                        })
                        .child(
                            text(tab.title)
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-secondary"))
                                .flex_1()
                                .min_w(px(0.0))
                                .number_of_lines(1),
                        ),
                );
            }
            col.into_element()
        }))
}

fn projects_view(state: AppState) -> impl IntoElement {
    let add_hover = signal(false);
    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .child(
            view()
                .h(px(30.0))
                .px(px(10.0))
                .flex_row()
                .items_center()
                .justify_between()
                .flex_shrink_0()
                .border_b_1()
                .border_color(move || glass_hairline(state))
                .child(
                    text(move || state.t("sidebar.projectsAndHosts"))
                        .text_size(move || px(state.ui_small_px()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || tok(state.appearance.get(), "foreground")),
                )
                .child(
                    text(move || {
                        let c = state.projects.get().len().to_string();
                        state.tf("sidebar.spacesCount", &[("count", &c)])
                    })
                    .text_size(move || px(state.ui_caption_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
                ),
        )
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .p(px(8.0))
                .child(dynamic(move || {
                    let list = state.projects.get();
                    let can_rm = list.len() > 1;
                    let mut col = view().flex_col().gap(px(8.0));
                    for p in list {
                        col = col.child(project_library_card(state, p, can_rm));
                    }

                    let machines = state.hc_machines.get();
                    if !machines.is_empty() {
                        let mut mcol = view()
                            .mt(px(12.0))
                            .pt(px(10.0))
                            .flex_col()
                            .gap(px(6.0))
                            .border_t_1()
                            .border_color(move || glass_hairline(state))
                            .child(
                                view()
                                    .px(px(4.0))
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        text(move || state.t("sidebar.sshHosts"))
                                            .text_size(move || px(state.ui_caption_px()))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(move || {
                                                tok(state.appearance.get(), "fg-secondary")
                                            }),
                                    )
                                    .child(
                                        text(machines.len().to_string())
                                            .text_size(move || px(state.ui_caption_px()))
                                            .text_color(move || tok(state.appearance.get(), "fg-dim")),
                                    ),
                            );
                        for m in machines {
                            let online = m.state == "connected";
                            let m_name = m.name.clone();
                            let m_title = m.display_name.clone();
                            let m_open = m_name.clone();
                            let m_retry = m_name.clone();
                            let m_edit = m_name.clone();
                            let m_remove = m_name.clone();
                            let m_confirm = m_name.clone();
                            let dot_c = if online {
                                rgba_u8(34, 197, 94, 1.0)
                            } else if m.state == "connecting" || m.state == "needs_login" {
                                rgba_u8(234, 179, 8, 1.0)
                            } else {
                                rgba_u8(239, 68, 68, 1.0)
                            };
                            let state_txt = status_label(state.locale.get_untracked(), &m.state);
                            let identity = if m.display_name == m.name {
                                m.target.clone()
                            } else if m.target.is_empty() || m.target == m.name {
                                m.name.clone()
                            } else {
                                format!("{} · {}", m.name, m.target)
                            };
                            let foot = m.why.clone().unwrap_or(identity);
                            mcol = mcol.child(
                                view()
                                    .p(px(8.0))
                                    .rounded(px(8.0))
                                    .flex_col()
                                    .gap(px(4.0))
                                    .border_1()
                                    .bg(move || {
                                        if state.appearance.get() == AppearanceMode::Dark {
                                            white_a(0.025)
                                        } else {
                                            slate_a(0.025)
                                        }
                                    })
                                    .border_color(move || {
                                        if online {
                                            glass_hairline(state)
                                        } else {
                                            rgba_u8(239, 68, 68, 0.28)
                                        }
                                    })
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(6.0))
                                            .child(
                                                view()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .min_w(px(0.0))
                                                    .flex_1()
                                                    .child(view().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_c))
                                                    .child(
                                                        text(m_title)
                                                            .text_size(move || px(state.ui_small_px()))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(move || tok(state.appearance.get(), "foreground"))
                                                            .number_of_lines(1),
                                                    )
                                                    .child(
                                                        text(state_txt)
                                                            .text_size(move || px(state.ui_caption_px()))
                                                            .text_color(move || tok(state.appearance.get(), "fg-dim")),
                                                    ),
                                            )
                                            .child(
                                                view()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(2.0))
                                                    .flex_shrink_0()
                                                    .child(if online {
                                                        view()
                                                            .role(AccessibilityRole::Button)
                                                            .h(px(18.0))
                                                            .px(px(8.0))
                                                            .rounded_full()
                                                            .items_center()
                                                            .justify_center()
                                                            .bg(move || {
                                                                let app = state.appearance.get();
                                                                color_alpha(
                                                                    tok(app, "primary"),
                                                                    if app == AppearanceMode::Dark { 0.14 } else { 0.10 },
                                                                )
                                                            })
                                                            .active(|s| s.scale(0.92))
                                                            .on_press(move || state.add_ssh_project(&m_open, "."))
                                                            .child(
                                                                text(move || state.t("sidebar.shell"))
                                                                    .text_size(move || px(state.ui_badge_px()))
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .text_color(move || tok(state.appearance.get(), "primary")),
                                                            )
                                                    } else {
                                                        view()
                                                            .role(AccessibilityRole::Button)
                                                            .h(px(18.0))
                                                            .px(px(8.0))
                                                            .rounded_full()
                                                            .items_center()
                                                            .justify_center()
                                                            .bg(move || rgba_u8(245, 158, 11, 0.16))
                                                            .active(|s| s.scale(0.92))
                                                            .on_press(move || state.reconnect_machine(&m_retry))
                                                            .child(
                                                                text(move || state.t("common.retry"))
                                                                    .text_size(move || px(state.ui_badge_px()))
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .text_color(move || tok(state.appearance.get(), "status-blocked")),
                                                            )
                                                    })
                                                    .child(mini_icon_btn(
                                                        state,
                                                        IconName::Edit,
                                                        "sidebar.renameHost",
                                                        move || {
                                                            state.overlay.set(OverlayKind::RenameHost {
                                                                machine: m_edit.clone(),
                                                            })
                                                        },
                                                    ))
                                                    .child(mini_icon_btn(
                                                        state,
                                                        IconName::Trash,
                                                        "sidebar.removeHost",
                                                        move || {
                                                            state.hc_host_confirm_remove.set(Some(m_remove.clone()))
                                                        },
                                                    )),
                                            ),
                                    )
                                    .child(
                                        text(foot)
                                            .text_size(move || px(state.ui_badge_px()))
                                            .font_family("monospace")
                                            .text_color(move || tok(state.appearance.get(), "fg-dim"))
                                            .number_of_lines(2),
                                    )
                                    .child(dynamic(move || {
                                        let Some(pending) = state.hc_host_confirm_remove.get() else {
                                            return view().into_element();
                                        };
                                        if pending != m_confirm {
                                            return view().into_element();
                                        }
                                        let pending_disp = state.host_display_name(&pending);
                                        let n_go = m_confirm.clone();
                                        view()
                                            .mt(px(2.0))
                                            .p(px(6.0))
                                            .rounded(px(6.0))
                                            .flex_col()
                                            .gap(px(5.0))
                                            .bg(move || {
                                                if state.appearance.get() == AppearanceMode::Dark {
                                                    rgba_u8(248, 81, 73, 0.14)
                                                } else {
                                                    rgba_u8(207, 34, 46, 0.10)
                                                }
                                            })
                                            .border_1()
                                            .border_color(move || {
                                                if state.appearance.get() == AppearanceMode::Dark {
                                                    rgba_u8(248, 81, 73, 0.34)
                                                } else {
                                                    rgba_u8(207, 34, 46, 0.28)
                                                }
                                            })
                                            .child(
                                                text(state.tf(
                                                    "sidebar.confirmRemoveHost",
                                                    &[("name", &pending_disp)],
                                                ))
                                                .text_size(move || px(state.ui_caption_px()))
                                                .text_color(move || tok(state.appearance.get(), "foreground"))
                                                .number_of_lines(2),
                                            )
                                            .child(
                                                view()
                                                    .flex_row()
                                                    .items_center()
                                                    .justify_end()
                                                    .gap(px(4.0))
                                                    .child(
                                                        view()
                                                            .role(AccessibilityRole::Button)
                                                            .px(px(6.0))
                                                            .py(px(2.0))
                                                            .rounded(px(4.0))
                                                            .active(|s| s.scale(0.94))
                                                            .on_press(move || {
                                                                state.hc_host_confirm_remove.set(None);
                                                            })
                                                            .child(
                                                                text(move || state.t("common.cancel"))
                                                                    .text_size(move || px(state.ui_caption_px()))
                                                                    .text_color(move || {
                                                                        tok(state.appearance.get(), "fg-secondary")
                                                                    }),
                                                            ),
                                                    )
                                                    .child(
                                                        view()
                                                            .role(AccessibilityRole::Button)
                                                            .px(px(6.0))
                                                            .py(px(2.0))
                                                            .rounded(px(4.0))
                                                            .bg(move || {
                                                                if state.appearance.get() == AppearanceMode::Dark {
                                                                    rgba_u8(248, 81, 73, 0.32)
                                                                } else {
                                                                    rgba_u8(207, 34, 46, 0.22)
                                                                }
                                                            })
                                                            .active(|s| s.scale(0.94))
                                                            .on_press(move || {
                                                                state.hc_host_confirm_remove.set(None);
                                                                state.remove_machine(&n_go);
                                                            })
                                                            .child(
                                                                text(move || {
                                                                    state.t("sidebar.removeHostConfirm")
                                                                })
                                                                .text_size(move || px(state.ui_caption_px()))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(move || {
                                                                    tok(state.appearance.get(), "foreground")
                                                                }),
                                                            ),
                                                    ),
                                            )
                                            .into_element()
                                    })),
                            );
                        }
                        col = col.child(mcol);
                    }
                    col.into_element()
                })),
        )
        .child(
            view()
                .p(px(8.0))
                .flex_shrink_0()
                .border_t_1()
                .border_color(move || glass_hairline(state))
                .child(
                    view()
                        .role(AccessibilityRole::Button)
                        .h(px(30.0))
                        .rounded(px(8.0))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .border_1()
                        .bg(move || {
                            let app = state.appearance.get();
                            let dark = app == AppearanceMode::Dark;
                            let alpha = if add_hover.get() {
                                if dark { 0.22 } else { 0.14 }
                            } else if dark {
                                0.14
                            } else {
                                0.09
                            };
                            color_alpha(tok(app, "primary"), alpha)
                        })
                        .border_color(move || {
                            let app = state.appearance.get();
                            color_alpha(
                                tok(app, "primary"),
                                if app == AppearanceMode::Dark { 0.34 } else { 0.26 },
                            )
                        })
                        .transition_colors()
                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                        .active(|s| s.scale(0.96))
                        .on_mouse_enter(move |_: &MouseEvent| add_hover.set(true))
                        .on_mouse_leave(move |_: &MouseEvent| add_hover.set(false))
                        .on_press(move || state.overlay.set(OverlayKind::AddProject))
                        .child(icon(IconName::Plus, 12.0, state.appearance, "primary"))
                        .child(
                            text(move || state.t("sidebar.addProjectOrHost"))
                                .text_size(move || px(state.ui_small_px()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || tok(state.appearance.get(), "foreground")),
                        ),
                ),
        )
}

pub fn agent_card_row(state: AppState, ag: AgentItem) -> impl IntoElement {
    let hovered = signal(false);
    let is_blocked = ag.status == AgentStatus::Blocked;
    let is_attach = ag.tab_id.is_none() && ag.hc_address.is_some();
    let is_pinned = ag.pinned;
    let ag_click = ag.clone();
    let ag_menu = ag.clone();
    let ag_pin_addr = ag.hc_address.clone();
    let status_key = match ag.status {
        AgentStatus::Working => "working",
        AgentStatus::Blocked => "blocked",
        AgentStatus::Done => "done",
        AgentStatus::Idle => "idle",
    };
    let blocked_kind = ag.blocked_kind.clone();
    let show_prog = !ag.program_name.eq_ignore_ascii_case(&ag.session_title)
        && !ag.program_name.eq_ignore_ascii_case("Program");
    let prog_name = ag.program_name.clone();
    let proj = state.project_by_id(&ag.project_id);

    let card = view()
        .role(AccessibilityRole::Button)
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(9.0))
        .flex_col()
        .gap(px(4.0))
        .bg(move || {
            let app = state.appearance.get();
            let dark = app == AppearanceMode::Dark;
            if hovered.get() {
                hover_surface_bg(app, state.glass_on.get())
            } else if is_blocked {
                if dark { rgba_u8(245, 158, 11, 0.09) } else { rgba_u8(194, 112, 0, 0.08) }
            } else {
                black_a(0.0)
            }
        })
        .transition_colors()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .on_press(move || state.jump_to_agent(&ag_click))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .when(is_pinned, |v| {
                            v.child(icon(IconName::Pin, 10.0, state.appearance, "primary"))
                        })
                        .child(status_dot(
                            ag.status,
                            7.0,
                            state.agent_anim,
                            state.appearance,
                            state.motion_mode,
                            state.window_minimized,
                        ))
                        .child(
                            text(ag.name)
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(move || px(state.ui_text_px()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || tok(state.appearance.get(), "foreground"))
                                .number_of_lines(1),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .flex_shrink_0()
                        .when_some(ag_pin_addr, |v, addr| {
                            v.child(dynamic(move || {
                                if !hovered.get() && !is_pinned {
                                    return view().into_element();
                                }
                                let addr_c = addr.clone();
                                view()
                                    .role(AccessibilityRole::Button)
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .rounded(px(5.0))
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
                                    .on_press(move || state.pin_agent(&addr_c, !is_pinned))
                                    .child(icon(
                                        if is_pinned {
                                            IconName::PinOff
                                        } else {
                                            IconName::Pin
                                        },
                                        10.5,
                                        state.appearance,
                                        "fg-muted",
                                    ))
                                    .into_element()
                            }))
                        })
                        .child(if is_attach {
                            view()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded_full()
                                .bg(move || color_alpha(tok(state.appearance.get(), "primary"), 0.14))
                                .child(
                                    text(move || state.t("sidebar.attach"))
                                        .text_size(move || px(state.ui_badge_px()))
                                        .text_color(move || tok(state.appearance.get(), "primary")),
                                )
                                .into_element()
                        } else if let Some(p) = proj {
                            project_badge(
                                p.code,
                                p.accent,
                                false,
                                state.appearance,
                                state.ui_font_size,
                            )
                            .into_element()
                        } else {
                            view().into_element()
                        }),
                ),
        )
        .when(show_prog || !ag.task.is_empty(), |v| {
            v.child(
                text(if !ag.task.is_empty() {
                    ag.task
                } else {
                    prog_name
                })
                .text_size(move || px(state.ui_small_px()))
                .text_color(move || tok(state.appearance.get(), "fg-secondary"))
                .number_of_lines(2),
            )
        })
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(move || {
                        let base = status_label(state.locale.get(), status_key);
                        if let Some(ref bk) = blocked_kind
                            && ag.status == AgentStatus::Blocked
                        {
                            let k = match bk.as_str() {
                                "permission" => state.t("agent.blocked.permission"),
                                "question" => state.t("agent.blocked.question"),
                                "auth" => state.t("agent.blocked.auth"),
                                _ => bk.as_str(),
                            };
                            format!("{base} · {k}")
                        } else {
                            base.to_owned()
                        }
                    })
                    .text_size(move || px(state.ui_caption_px()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || tok(state.appearance.get(), agent_color_name(ag.status))),
                )
                .child(
                    text(ag.elapsed)
                        .text_size(move || px(state.ui_caption_px()))
                        .text_color(move || tok(state.appearance.get(), "fg-dim")),
                ),
        );

    if ag_menu.hc_address.is_none() {
        return card.into_element();
    }
    glass_context_menu(state, 188.0, card, None::<fn()>, move || {
        let Some(addr) = ag_menu.hc_address.clone() else {
            return view().into_element();
        };
        let addr_pin = addr.clone();
        let next_pin = !ag_menu.pinned;
        let addr_ur = addr;
        let turn = ag_menu.turn;
        let disable_unread = matches!(ag_menu.status, AgentStatus::Working | AgentStatus::Blocked);
        view()
            .flex_col()
            .gap(px(1.0))
            .child(glass_menu_item(
                state,
                Some(if next_pin { IconName::Pin } else { IconName::PinOff }),
                state
                    .t(if next_pin {
                        "agent.pin"
                    } else {
                        "agent.unpin"
                    })
                    .to_owned(),
                false,
                false,
                move || state.pin_agent(&addr_pin, next_pin),
            ))
            .child(glass_menu_item(
                state,
                Some(IconName::Bell),
                state.t("agent.markUnread").to_owned(),
                disable_unread,
                false,
                move || state.mark_agent_unread(&addr_ur, turn),
            ))
            .into_element()
    })
    .into_element()
}

fn port_dot_color(phase: PortPhase) -> Hsla {
    match phase {
        PortPhase::Up => rgba_u8(34, 197, 94, 1.0),
        PortPhase::Starting | PortPhase::Waiting => rgba_u8(234, 179, 8, 1.0),
        PortPhase::Failed => rgba_u8(239, 68, 68, 1.0),
        PortPhase::Stopped => rgba_u8(148, 163, 184, 0.55),
    }
}

fn port_rule_row(state: AppState, rule: PortRule) -> impl IntoElement {
    let hovered = signal(false);
    let r_press = rule.clone();
    let r_open = rule.clone();
    let r_menu = rule.clone();
    let rid_phase = rule.id.clone();
    let rid_dot = rule.id.clone();
    let rid_fg = rule.id.clone();
    let rid_actions = rule.id.clone();
    let rid_err = rule.id.clone();
    let bind_lbl = rule_bind_label(&rule);
    let host_trim = rule.host.trim();
    let dst_lbl = if host_trim.is_empty() || host_trim == "127.0.0.1" {
        format!("→ :{}", rule.remote)
    } else {
        format!("→ {}:{}", host_trim, rule.remote)
    };

    let row_btn = view()
        .role(AccessibilityRole::Button)
        .h(px(28.0))
        .pl(px(18.0))
        .pr(px(4.0))
        .rounded(px(7.0))
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .bg(move || {
            if hovered.get() {
                hover_surface_bg(state.appearance.get(), state.glass_on.get())
            } else {
                black_a(0.0)
            }
        })
        .transition_colors()
        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .on_press(move || {
            let phase = state
                .port_runtime
                .get_untracked()
                .get(&r_press.id)
                .map(|r| r.phase)
                .unwrap_or(PortPhase::Stopped);
            if phase == PortPhase::Up {
                state.open_port_url(&r_press);
            } else if phase != PortPhase::Starting {
                state.start_port_rule(&r_press.id);
            }
        })
        .child(view().w(px(6.5)).h(px(6.5)).rounded_full().flex_shrink_0().bg(move || {
                    let phase = state
                        .port_runtime
                        .get()
                        .get(&rid_dot)
                        .map(|r| r.phase)
                        .unwrap_or(PortPhase::Stopped);
                    port_dot_color(phase)
                }))
                .child(
                    text(bind_lbl)
                        .font_family("monospace")
                        .text_size(move || px(state.ui_small_px()))
                        .flex_shrink_0()
                        .text_color(move || {
                            let phase = state
                                .port_runtime
                                .get()
                                .get(&rid_fg)
                                .map(|r| r.phase)
                                .unwrap_or(PortPhase::Stopped);
                            if phase == PortPhase::Failed {
                                tok(state.appearance.get(), "fg-muted")
                            } else {
                                tok(state.appearance.get(), "foreground")
                            }
                        }),
                )
                .child(
                    text(dst_lbl)
                        .font_family("monospace")
                        .text_size(move || px(state.ui_caption_px()))
                        .flex_1()
                        .min_w(px(0.0))
                        .number_of_lines(1)
                        .text_color(move || tok(state.appearance.get(), "fg-dim")),
                )
                .child(dynamic(move || {
                    let rt = state.port_runtime.get().get(&rid_actions).cloned();
                    let phase = rt.as_ref().map(|r| r.phase).unwrap_or(PortPhase::Stopped);
                    let addr = rt.and_then(|r| r.address);
                    if !hovered.get() && phase != PortPhase::Up {
                        return view().into_element();
                    }
                    let ro = r_open.clone();
                    let id_stop = rid_phase.clone();
                    let mut bar = view().flex_row().items_center().gap(px(1.0)).flex_shrink_0();
                    if phase == PortPhase::Up {
                        bar = bar.child(mini_icon_btn(
                            state,
                            IconName::ExternalLink,
                            "ports.openBrowser",
                            move || state.open_port_url(&ro),
                        ));
                    }
                    if hovered.get()
                        && let Some(a) = addr
                    {
                        bar = bar.child(mini_icon_btn(
                            state,
                            IconName::Eye,
                            "ports.showLog",
                            move || state.attach_hc_terminal(&a),
                        ));
                    }
                    if hovered.get() && phase != PortPhase::Stopped {
                        bar = bar.child(mini_icon_btn(
                            state,
                            IconName::Close,
                            "ports.stop",
                            move || state.stop_port_rule(&id_stop),
                        ));
                    }
                    bar.into_element()
                }));

    view()
        .flex_col()
        .child(glass_context_menu(
            state,
            196.0,
            row_btn,
            None::<fn()>,
            move || {
                let rt = state.port_runtime.get_untracked().get(&r_menu.id).cloned();
                let phase = rt.as_ref().map(|r| r.phase).unwrap_or(PortPhase::Stopped);
                let addr = rt.and_then(|r| r.address);
                let target = state.ssh_target_for_host(&r_menu.machine);
                let mut col = view().flex_col().gap(px(1.0));
                if phase == PortPhase::Up {
                    let ro = r_menu.clone();
                    col = col.child(glass_menu_item(
                        state,
                        Some(IconName::ExternalLink),
                        state.t("ports.openBrowser").to_owned(),
                        false,
                        false,
                        move || state.open_port_url(&ro),
                    ));
                }
                if matches!(phase, PortPhase::Up | PortPhase::Waiting) {
                    let id = r_menu.id.clone();
                    col = col.child(glass_menu_item(
                        state,
                        Some(IconName::Refresh),
                        state.t("ports.restart").to_owned(),
                        false,
                        false,
                        move || state.start_port_rule(&id),
                    ));
                } else {
                    let id = r_menu.id.clone();
                    col = col.child(glass_menu_item(
                        state,
                        Some(IconName::Terminal),
                        state.t("ports.start").to_owned(),
                        false,
                        false,
                        move || state.start_port_rule(&id),
                    ));
                }
                if phase != PortPhase::Stopped {
                    let id = r_menu.id.clone();
                    col = col.child(glass_menu_item(
                        state,
                        Some(IconName::Close),
                        state.t("ports.stop").to_owned(),
                        false,
                        false,
                        move || state.stop_port_rule(&id),
                    ));
                }
                if let Some(address) = addr {
                    col = col.child(glass_menu_item(
                        state,
                        Some(IconName::Eye),
                        state.t("ports.showLog").to_owned(),
                        false,
                        false,
                        move || state.attach_hc_terminal(&address),
                    ));
                }
                let u = rule_url(&r_menu);
                let cmd = ssh_command_line(&r_menu, &target);
                let id_rm = r_menu.id.clone();
                col.child(glass_menu_separator(state))
                    .child(glass_menu_item(
                        state,
                        Some(IconName::Copy),
                        state.t("ports.copyUrl").to_owned(),
                        false,
                        false,
                        move || state.copy_port_text(u.clone(), "ports.msgCopiedUrl"),
                    ))
                    .child(glass_menu_item(
                        state,
                        Some(IconName::Copy),
                        state.t("ports.copySsh").to_owned(),
                        false,
                        false,
                        move || state.copy_port_text(cmd.clone(), "ports.msgCopiedSsh"),
                    ))
                    .child(glass_menu_separator(state))
                    .child(glass_menu_item(
                        state,
                        Some(IconName::Trash),
                        state.t("ports.remove").to_owned(),
                        false,
                        true,
                        move || state.remove_port_rule(&id_rm),
                    ))
                    .into_element()
            },
        ))
        .child(dynamic(move || {
            let rt = state.port_runtime.get().get(&rid_err).cloned();
            let Some(info) = rt else {
                return view().into_element();
            };
            let Some(err) = info.error else {
                return view().into_element();
            };
            if info.phase == PortPhase::Up {
                return view().into_element();
            }
            let first = err.lines().next().unwrap_or("").to_owned();
            if first.is_empty() {
                return view().into_element();
            }
            view()
                .pl(px(36.0))
                .pr(px(8.0))
                .pb(px(3.0))
                .child(
                    text(first)
                        .text_size(move || px(state.ui_caption_px()))
                        .text_color(move || tok(state.appearance.get(), "git-del"))
                        .number_of_lines(2),
                )
                .into_element()
        }))
}

fn ports_view(state: AppState) -> impl IntoElement {
    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .child(
            view()
                .h(px(30.0))
                .pl(px(10.0))
                .pr(px(6.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .flex_shrink_0()
                .border_b_1()
                .border_color(move || glass_hairline(state))
                .child(
                    text(move || state.t("ports.title"))
                        .text_size(move || px(state.ui_small_px()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || tok(state.appearance.get(), "foreground")),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .flex_shrink_0()
                        .child(
                            text(move || {
                                let rules = state.port_rules.get();
                                if rules.is_empty() {
                                    return state.t("ports.noneYet").to_owned();
                                }
                                let rt = state.port_runtime.get();
                                let up = rules
                                    .iter()
                                    .filter(|r| rt.get(&r.id).is_some_and(|i| i.phase == PortPhase::Up))
                                    .count();
                                state.tf(
                                    "ports.summary",
                                    &[("up", &up.to_string()), ("total", &rules.len().to_string())],
                                )
                            })
                            .text_size(move || px(state.ui_caption_px()))
                            .text_color(move || tok(state.appearance.get(), "fg-muted")),
                        )
                        .child(mini_icon_btn(state, IconName::Plus, "ports.addTitle", move || {
                            let default_m = state
                                .hc_machines
                                .get_untracked()
                                .into_iter()
                                .filter(|m| !m.temporary && !m.via)
                                .find(|m| m.state == "connected")
                                .or_else(|| {
                                    state
                                        .hc_machines
                                        .get_untracked()
                                        .into_iter()
                                        .find(|m| !m.temporary && !m.via)
                                })
                                .map(|m| m.name)
                                .unwrap_or_default();
                            state.overlay.set(OverlayKind::AddPort { machine: default_m });
                        })),
                ),
        )
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .p(px(6.0))
                .child(dynamic(move || {
                    let machines: Vec<_> = state
                        .hc_machines
                        .get()
                        .into_iter()
                        .filter(|m| !m.temporary)
                        .collect();
                    let rules = state.port_rules.get();
                    let rt = state.port_runtime.get();
                    let folded = state.port_folded.get();

                    let mut names: Vec<String> = machines.iter().map(|m| m.name.clone()).collect();
                    for r in &rules {
                        if !names.contains(&r.machine) {
                            names.push(r.machine.clone());
                        }
                    }

                    if names.is_empty() {
                        return view()
                            .px(px(10.0))
                            .py(px(16.0))
                            .items_center()
                            .child(
                                text(move || state.t("ports.noMachines"))
                                    .text_size(move || px(state.ui_small_px()))
                                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
                            )
                            .into_element();
                    }

                    let mut col = view().flex_col().gap(px(4.0));
                    for name in names {
                        let mine: Vec<_> = rules
                            .iter()
                            .filter(|r| r.machine == name)
                            .cloned()
                            .collect();
                        let up_cnt = mine
                            .iter()
                            .filter(|r| rt.get(&r.id).is_some_and(|i| i.phase == PortPhase::Up))
                            .count();
                        let is_online = machines
                            .iter()
                            .find(|m| m.name == name)
                            .is_some_and(|m| m.state == "connected");
                        let is_folded = folded.contains(&name);
                        let nm_fold = name.clone();
                        let nm_add = name.clone();
                        let nm_disp = state.host_display_name(&name);
                        let head_dot = if !is_online {
                            rgba_u8(239, 68, 68, 1.0)
                        } else if up_cnt > 0 {
                            rgba_u8(34, 197, 94, 1.0)
                        } else {
                            rgba_u8(148, 163, 184, 0.55)
                        };

                        col = col.child(
                            view()
                                .role(AccessibilityRole::Button)
                                .h(px(28.0))
                                .px(px(6.0))
                                .rounded(px(7.0))
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .transition_colors()
                                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                .hover(move |s| {
                                    s.bg(hover_surface_bg(
                                        state.appearance.get_untracked(),
                                        state.glass_on.get_untracked(),
                                    ))
                                })
                                .on_press(move || state.toggle_port_machine_fold(&nm_fold))
                                .child(icon(IconName::Server, 12.0, state.appearance, "fg-dim"))
                                .child(
                                    text(nm_disp)
                                        .text_size(move || px(state.ui_small_px()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || tok(state.appearance.get(), "fg-secondary"))
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .number_of_lines(1),
                                )
                                .when(!mine.is_empty(), |v| {
                                    v.child(
                                        text(mine.len().to_string())
                                            .text_size(move || px(state.ui_caption_px()))
                                            .text_color(move || tok(state.appearance.get(), "fg-dim")),
                                    )
                                })
                                .child(view().w(px(5.5)).h(px(5.5)).rounded_full().bg(head_dot).flex_shrink_0())
                                .child(mini_icon_btn(state, IconName::Plus, "ports.addTitle", move || {
                                    state.overlay.set(OverlayKind::AddPort {
                                        machine: nm_add.clone(),
                                    });
                                }))
                                .child(icon(
                                    if is_folded {
                                        IconName::ChevronRight
                                    } else {
                                        IconName::ChevronDown
                                    },
                                    11.0,
                                    state.appearance,
                                    "fg-dim",
                                )),
                        );

                        if is_folded {
                            continue;
                        }
                        if mine.is_empty() {
                            col = col.child(
                                view().h(px(24.0)).pl(px(26.0)).justify_center().child(
                                    text(move || state.t("ports.emptyHost"))
                                        .text_size(move || px(state.ui_caption_px()))
                                        .text_color(move || tok(state.appearance.get(), "fg-dim")),
                                ),
                            );
                        } else {
                            for rule in mine {
                                col = col.child(port_rule_row(state, rule));
                            }
                        }
                    }
                    col.into_element()
                })),
        )
}

fn agents_view(state: AppState) -> impl IntoElement {
    scroll()
        .flex_1()
        .min_h(px(0.0))
        .p(px(6.0))
        .child(dynamic(move || {
            let list = state.agents.get();
            if list.is_empty() {
                return view()
                    .px(px(10.0))
                    .py(px(16.0))
                    .items_center()
                    .child(
                        text(move || state.t("sidebar.noAgents"))
                            .text_size(move || px(state.ui_small_px()))
                            .text_color(move || tok(state.appearance.get(), "fg-muted")),
                    )
                    .into_element();
            }
            let mut col = view().flex_col().gap(px(4.0));
            for a in list {
                col = col.child(agent_card_row(state, a));
            }
            col.into_element()
        }))
}

fn search_toggle_chip(
    state: AppState,
    label: &'static str,
    title_key: &'static str,
    active: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    view()
        .role(AccessibilityRole::Button)
        .label(move || state.t(title_key))
        .h(px(20.0))
        .px(px(6.0))
        .rounded(px(5.0))
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .border_1()
        .bg(move || {
            if !active() {
                black_a(0.0)
            } else {
                let app = state.appearance.get();
                color_alpha(tok(app, "primary"), if app == AppearanceMode::Dark { 0.22 } else { 0.14 })
            }
        })
        .border_color(move || {
            if !active() {
                black_a(0.0)
            } else {
                let app = state.appearance.get();
                color_alpha(tok(app, "primary"), if app == AppearanceMode::Dark { 0.45 } else { 0.35 })
            }
        })
        .active(|s| s.scale(0.92))
        .on_press(move || on_press())
        .child(
            text(label)
                .font_family("monospace")
                .text_size(move || px(state.ui_caption_px()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || {
                    if active() {
                        tok(state.appearance.get(), "primary")
                    } else {
                        tok(state.appearance.get(), "fg-muted")
                    }
                }),
        )
}

fn search_view(state: AppState) -> impl IntoElement {
    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .px(px(8.0))
        .pt(px(8.0))
        .gap(px(6.0))
        // Query box
        .child(
            view()
                .h(px(28.0))
                .pl(px(8.0))
                .pr(px(4.0))
                .rounded(px(7.0))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .flex_shrink_0()
                .border_1()
                .bg(move || input_box_bg(state.appearance.get()))
                .border_color(move || input_box_border(state.appearance.get()))
                .child(icon(IconName::Search, 12.0, state.appearance, "fg-dim"))
                .child(
                    input()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(move || px(state.ui_text_px()))
                        .text_color(move || tok(state.appearance.get(), "foreground"))
                        .bg(black_a(0.0))
                        .placeholder(move || state.t("sidebar.searchPlaceholder"))
                        .value(move || state.ws_search_query.get())
                        .on_change(move |v: &str| {
                            state.ws_search_query.set(v.to_owned());
                            state.run_workspace_search(false);
                        })
                        .on_submit(move |_: &str| state.run_workspace_search(true)),
                )
                .child(dynamic(move || {
                    if state.ws_search_query.get().is_empty() {
                        return view().into_element();
                    }
                    mini_icon_btn(state, IconName::Close, "sidebar.searchClear", move || {
                        state.ws_search_query.set(String::new());
                        state.run_workspace_search(true);
                    })
                    .into_element()
                }))
                .child(search_toggle_chip(
                    state,
                    "Aa",
                    "sidebar.searchCase",
                    move || state.ws_search_case.get(),
                    move || {
                        state.ws_search_case.update(|b| *b = !*b);
                        state.run_workspace_search(true);
                    },
                ))
                .child(search_toggle_chip(
                    state,
                    ".*",
                    "sidebar.searchRegex",
                    move || state.ws_search_regex.get(),
                    move || {
                        state.ws_search_regex.update(|b| *b = !*b);
                        state.run_workspace_search(true);
                    },
                )),
        )
        // Glob filter
        .child(
            view()
                .h(move || px(state.tree_row_px()))
                .px(px(8.0))
                .rounded(px(6.0))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .border_1()
                .bg(move || input_box_bg(state.appearance.get()))
                .border_color(move || input_box_border(state.appearance.get()))
                .child(icon(IconName::Filter, 10.5, state.appearance, "fg-dim"))
                .child(
                    input()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(move || px(state.ui_small_px()))
                        .text_color(move || tok(state.appearance.get(), "foreground"))
                        .bg(black_a(0.0))
                        .placeholder(move || state.t("sidebar.searchGlobPlaceholder"))
                        .value(move || state.ws_search_glob.get())
                        .on_change(move |v: &str| {
                            state.ws_search_glob.set(v.to_owned());
                            state.run_workspace_search(false);
                        })
                        .on_submit(move |_: &str| state.run_workspace_search(true)),
                ),
        )
        // Summary strip
        .child(view().px(px(4.0)).min_h(px(16.0)).flex_shrink_0().child(dynamic(move || {
            if state.ws_search_running.get() {
                return text(move || state.t("sidebar.searching"))
                    .text_size(move || px(state.ui_caption_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-muted"))
                    .into_element();
            }
            if let Some(err) = state.ws_search_error.get() {
                return text(err)
                    .text_size(move || px(state.ui_caption_px()))
                    .text_color(move || tok(state.appearance.get(), "git-del"))
                    .number_of_lines(2)
                    .into_element();
            }
            let Some(res) = state.ws_search_result.get() else {
                return text(move || state.t("sidebar.searchHint"))
                    .text_size(move || px(state.ui_caption_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-dim"))
                    .into_element();
            };
            if res.total_matches == 0 {
                return text(move || state.t("sidebar.searchNoResults"))
                    .text_size(move || px(state.ui_caption_px()))
                    .text_color(move || tok(state.appearance.get(), "fg-muted"))
                    .into_element();
            }
            let f_s = res.files.len().to_string();
            let m_s = res.total_matches.to_string();
            let ms_s = res.duration_ms.to_string();
            let mut summary = state.tf(
                "sidebar.searchSummary",
                &[("files", &f_s), ("matches", &m_s), ("ms", &ms_s)],
            );
            if res.truncated {
                summary.push_str(state.t("sidebar.searchTruncated"));
            }
            text(summary)
                .text_size(move || px(state.ui_caption_px()))
                .text_color(move || tok(state.appearance.get(), "fg-muted"))
                .number_of_lines(1)
                .into_element()
        })))
        // Match list
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .pb(px(8.0))
                .child(dynamic(move || {
                    let Some(res) = state.ws_search_result.get() else {
                        return view().into_element();
                    };
                    let pid = state.active_project_id.get();
                    let mut col = view().flex_col().gap(px(8.0));
                    for g in res.files {
                        let mut gcol = view().flex_col().gap(px(2.0)).child(
                            view()
                                .px(px(4.0))
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(4.0))
                                .child(
                                    text(g.path.clone())
                                        .text_size(move || px(state.ui_small_px()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || {
                                            tok(state.appearance.get(), "fg-secondary")
                                        })
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .number_of_lines(1),
                                )
                                .child(
                                    text(g.matches.len().to_string())
                                        .text_size(move || px(state.ui_caption_px()))
                                        .text_color(move || tok(state.appearance.get(), "fg-dim")),
                                ),
                        );
                        for m in g.matches {
                            let gp = g.path.clone();
                            let pid_m = pid.clone();
                            let line = m.line as usize;
                            gcol = gcol.child(
                                view()
                                    .role(AccessibilityRole::Button)
                                    .px(px(6.0))
                                    .py(px(3.0))
                                    .rounded(px(6.0))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .transition_colors()
                                    .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                    .hover(move |s| {
                                        s.bg(hover_surface_bg(
                                            state.appearance.get_untracked(),
                                            state.glass_on.get_untracked(),
                                        ))
                                    })
                                    .active(|s| s.scale(0.98))
                                    .on_press(move || {
                                        state.open_file(&gp, Some(line), Some(pid_m.clone()), true);
                                    })
                                    .child(
                                        text(line.to_string())
                                            .text_size(move || px(state.ui_caption_px()))
                                            .text_color(move || {
                                                tok(state.appearance.get(), "fg-dim")
                                            })
                                            .w(px(28.0))
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        view()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .flex_row()
                                            .items_center()
                                            .overflow_hidden()
                                            .child(
                                                text(format!("{}{}{}", m.before, m.hit, m.after))
                                                    .font_family("monospace")
                                                    .text_size(move || px(state.ui_caption_px()))
                                                    .text_color(move || {
                                                        tok(state.appearance.get(), "fg-secondary")
                                                    })
                                                    .number_of_lines(1),
                                            ),
                                    ),
                            );
                        }
                        col = col.child(gcol);
                    }
                    col.into_element()
                })),
        )
}

fn git_change_row(state: AppState, ch: GitChange) -> impl IntoElement {
    let hovered = signal(false);
    let path_open = ch.path.clone();
    let path_stage = ch.path.clone();
    let path_disc = ch.path.clone();
    let path_disc_check = ch.path.clone();
    let path_disc_do = ch.path.clone();
    let trimmed = ch.path.trim_end_matches(['/', '\\']);
    let file_name = trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_owned();
    let file_name_display = if ch.path.ends_with('/') || ch.path.ends_with('\\') {
        format!("{file_name}/")
    } else {
        file_name.clone()
    };
    let file_name_confirm = file_name.clone();
    let staged = ch.staged;
    let status = ch.status;

    view()
        .flex_col()
        .child(
            view()
                .role(AccessibilityRole::Button)
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .bg(move || {
                    if hovered.get() {
                        hover_bg(state.appearance.get())
                    } else {
                        black_a(0.0)
                    }
                })
                .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
                .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
                .on_press(move || state.open_diff(&path_open, None))
                .child(
                    text(file_name_display)
                        .text_size(move || px(state.ui_small_px()))
                        .text_color(move || tok(state.appearance.get(), "foreground"))
                        .flex_1()
                        .min_w(px(0.0))
                        .number_of_lines(1),
                )
                .when(ch.additions > 0, |v| {
                    v.child(
                        text(format!("+{}", ch.additions))
                            .text_size(move || px(state.ui_caption_px()))
                            .text_color(move || tok(state.appearance.get(), "git-add"))
                            .flex_shrink_0(),
                    )
                })
                .when(ch.deletions > 0, |v| {
                    v.child(
                        text(format!("-{}", ch.deletions))
                            .text_size(move || px(state.ui_caption_px()))
                            .text_color(move || tok(state.appearance.get(), "git-del"))
                            .flex_shrink_0(),
                    )
                })
                .child(dynamic(move || {
                    if !hovered.get() {
                        return view().into_element();
                    }
                    let ps = path_stage.clone();
                    let pd = path_disc.clone();
                    if staged {
                        mini_icon_btn(state, IconName::Minus, "git.unstage", move || {
                            state.git_unstage(&ps);
                        })
                        .into_element()
                    } else {
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(2.0))
                            .flex_shrink_0()
                            .child(mini_icon_btn(
                                state,
                                IconName::Undo,
                                "git.discard",
                                move || state.git_confirm_discard.set(Some(pd.clone())),
                            ))
                            .child(mini_icon_btn(
                                state,
                                IconName::Plus,
                                "git.stage",
                                move || state.git_stage(&ps),
                            ))
                            .into_element()
                    }
                }))
                .child(
                    text(status.as_str())
                        .text_size(move || px(state.ui_caption_px()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .w(px(12.0))
                        .flex_shrink_0()
                        .text_color(move || badge_color(state.appearance.get(), status)),
                ),
        )
        .child(dynamic(move || {
            if staged
                || state.git_confirm_discard.get().as_deref() != Some(path_disc_check.as_str())
            {
                return view().into_element();
            }
            let pd = path_disc_do.clone();
            view()
                .h(move || px(state.tree_row_px()))
                .px(px(8.0))
                .my(px(2.0))
                .rounded(px(6.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .border_1()
                .bg(rgba_u8(248, 81, 73, 0.14))
                .border_color(rgba_u8(248, 81, 73, 0.34))
                .child(
                    text(state.tf("git.confirmDiscard", &[("name", &file_name_confirm)]))
                        .text_size(move || px(state.ui_caption_px()))
                        .text_color(move || tok(state.appearance.get(), "foreground"))
                        .flex_1()
                        .min_w(px(0.0))
                        .number_of_lines(1),
                )
                .child(
                    view()
                        .role(AccessibilityRole::Button)
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .on_press(move || state.git_confirm_discard.set(None))
                        .child(
                            text(move || state.t("common.cancel"))
                                .text_size(move || px(state.ui_badge_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-secondary")),
                        ),
                )
                .child(
                    view()
                        .role(AccessibilityRole::Button)
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(rgba_u8(248, 81, 73, 0.32))
                        .on_press(move || state.git_discard(&pd))
                        .child(
                            text(move || state.t("files.confirm"))
                                .text_size(move || px(state.ui_badge_px()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || tok(state.appearance.get(), "foreground")),
                        ),
                )
                .into_element()
        }))
}

fn git_view(state: AppState) -> impl IntoElement {
    let commit_msg = signal(String::new());
    let do_commit = move || {
        let msg = commit_msg.get_untracked();
        state.git_commit(msg, move || commit_msg.set(String::new()));
    };

    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        // Header
        .child(dynamic(move || {
            let proj = state.active_project.get();
            let branch = proj
                .as_ref()
                .map(|p| p.branch.clone())
                .unwrap_or_default();
            let count = proj.as_ref().map(|p| p.git_changes.len()).unwrap_or(0);
            let pid = proj.map(|p| p.id).unwrap_or_default();
            view()
                .px(px(10.0))
                .pt(px(8.0))
                .pb(px(6.0))
                .flex_row()
                .items_center()
                .justify_between()
                .flex_shrink_0()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .child(icon(
                            IconName::GitBranch,
                            12.0,
                            state.appearance,
                            "fg-secondary",
                        ))
                        .child(
                            text(if branch.is_empty() {
                                state.t("sidebar.noGitRepo").to_owned()
                            } else {
                                branch
                            })
                            .text_size(move || px(state.ui_small_px()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || tok(state.appearance.get(), "foreground"))
                            .number_of_lines(1),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .flex_shrink_0()
                        .child(
                            text(state.tf("sidebar.changedCount", &[("count", &count.to_string())]))
                                .text_size(move || px(state.ui_caption_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-muted")),
                        )
                        .child(mini_icon_btn(state, IconName::Refresh, "git.refresh", move || {
                            if !pid.is_empty() {
                                state.refresh_git_status(&pid);
                            }
                        })),
                )
                .into_element()
        }))
        // Commit bar
        .child(dynamic(move || {
            let has_branch = state
                .active_project
                .get()
                .is_some_and(|p| !p.branch.is_empty());
            if !has_branch {
                return view().into_element();
            }
            view()
                .px(px(8.0))
                .pb(px(8.0))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .child(
                    view()
                        .flex_1()
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .flex_row()
                        .items_center()
                        .border_1()
                        .bg(move || input_box_bg(state.appearance.get()))
                        .border_color(move || input_box_border(state.appearance.get()))
                        .child(
                            input()
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "foreground"))
                                .bg(black_a(0.0))
                                .placeholder(move || state.t("git.commitPlaceholder"))
                                .value(move || commit_msg.get())
                                .on_change(move |v: &str| commit_msg.set(v.to_owned()))
                                .on_submit(move |_: &str| do_commit()),
                        ),
                )
                .child(
                    view()
                        .role(AccessibilityRole::Button)
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded(px(7.0))
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .border_1()
                        .opacity(move || {
                            let has_staged = state
                                .active_project
                                .get()
                                .is_some_and(|p| p.git_changes.iter().any(|c| c.staged));
                            if has_staged && !commit_msg.get().trim().is_empty() {
                                1.0_f32
                            } else {
                                0.45_f32
                            }
                        })
                        .bg(move || {
                            let app = state.appearance.get();
                            color_alpha(tok(app, "primary"), if app == AppearanceMode::Dark { 0.22 } else { 0.14 })
                        })
                        .border_color(move || {
                            let app = state.appearance.get();
                            color_alpha(tok(app, "primary"), if app == AppearanceMode::Dark { 0.40 } else { 0.30 })
                        })
                        .active(|s| s.scale(0.95))
                        .on_press(move || do_commit())
                        .child(
                            text(move || state.t("git.commit"))
                                .text_size(move || px(state.ui_small_px()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || tok(state.appearance.get(), "foreground")),
                        ),
                )
                .into_element()
        }))
        // Changes list
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .px(px(8.0))
                .pb(px(8.0))
                .child(dynamic(move || {
                    let changes = state
                        .active_project
                        .get()
                        .map(|p| p.git_changes)
                        .unwrap_or_default();
                    if changes.is_empty() {
                        return view()
                            .px(px(4.0))
                            .py(px(12.0))
                            .child(
                                text(move || state.t("sidebar.workingTreeClean"))
                                    .text_size(move || px(state.ui_small_px()))
                                    .text_color(move || tok(state.appearance.get(), "fg-muted")),
                            )
                            .into_element();
                    }
                    let staged: Vec<_> = changes.iter().filter(|c| c.staged).cloned().collect();
                    let unstaged: Vec<_> = changes.iter().filter(|c| !c.staged).cloned().collect();
                    let mut col = view().flex_col().gap(px(8.0));
                    if !staged.is_empty() {
                        let mut scol = view().flex_col().gap(px(2.0)).child(
                            view()
                                .px(px(6.0))
                                .pb(px(2.0))
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    text(format!("{} ({})", state.t("git.staged"), staged.len()))
                                        .text_size(move || px(state.ui_caption_px()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || {
                                            tok(state.appearance.get(), "fg-secondary")
                                        }),
                                )
                                .child(mini_icon_btn(
                                    state,
                                    IconName::Minus,
                                    "git.unstageAll",
                                    move || state.git_unstage(""),
                                )),
                        );
                        for ch in staged {
                            scol = scol.child(git_change_row(state, ch));
                        }
                        col = col.child(scol);
                    }
                    if !unstaged.is_empty() {
                        let mut ucol = view().flex_col().gap(px(2.0)).child(
                            view()
                                .px(px(6.0))
                                .pb(px(2.0))
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    text(format!("{} ({})", state.t("git.changes"), unstaged.len()))
                                        .text_size(move || px(state.ui_caption_px()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || {
                                            tok(state.appearance.get(), "fg-secondary")
                                        }),
                                )
                                .child(mini_icon_btn(
                                    state,
                                    IconName::Plus,
                                    "git.stageAll",
                                    move || state.git_stage(""),
                                )),
                        );
                        for ch in unstaged {
                            ucol = ucol.child(git_change_row(state, ch));
                        }
                        col = col.child(ucol);
                    }
                    col.into_element()
                })),
        )
}

pub fn sidebar(state: AppState) -> impl IntoElement {
    let toggle_hover = signal(false);
    let is_p2 = move || state.phase_mode.get() == PhaseMode::Phase2;
    let nav_track = SlidingPillTrack::new(state, 2.0);
    nav_track.bind_active(
        move || Some(sidebar_view_key(state.sidebar_view.get()).to_owned()),
        || true,
    );

    view()
        .w(move || px(state.resize.sidebar_width.get()))
        .h_full()
        .flex_col()
        .flex_shrink_0()
        // Single 36px top row sitting outside the glass card, strictly aligned with pane tab bar
        .child(
            view()
                .h(px(TOP_BAR_H))
                .px(px(4.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .flex_shrink_0()
                .window_drag(true)
                .child(
                    view()
                        .role(AccessibilityRole::Button)
                        .label(move || state.t("sidebar.toggle"))
                        .window_drag(false)
                        .w(px(24.0))
                        .h(px(24.0))
                        .rounded_full()
                        .relative()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .bg(move || {
                            if toggle_hover.get() {
                                glass_hover_pill_bg(state.appearance.get(), state.glass_on.get())
                            } else {
                                black_a(0.0)
                            }
                        })
                        .transition_colors()
                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                        .active(|s| s.scale(0.92))
                        .on_mouse_enter(move |_: &MouseEvent| toggle_hover.set(true))
                        .on_mouse_leave(move |_: &MouseEvent| toggle_hover.set(false))
                        .on_press(move || {
                            state.file_hover.set(None);
                            state.sidebar_open.update(|b| *b = !*b);
                        })
                        .child(shadow_overlay(999.0, move || {
                            if toggle_hover.get() {
                                glass_hover_pill_shadow(state.appearance.get(), state.glass_on.get())
                            } else {
                                Vec::new()
                            }
                        }))
                        .child(icon(IconName::Sidebar, 13.5, state.appearance, "foreground")),
                )
                .child(
                    view()
                        .element_ref(nav_track.container_ref())
                        .relative()
                        .window_drag(false)
                        .p(px(2.0))
                        .rounded_full()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .bg(move || {
                            if state.appearance.get() == AppearanceMode::Dark {
                                white_a(0.06)
                            } else {
                                slate_a(0.06)
                            }
                        })
                        .child(nav_track.indicator())
                        .child(view_tab(state, &nav_track, SidebarView::Files, IconName::Files, "sidebar.files", is_p2))
                        .child(view_tab(state, &nav_track, SidebarView::Projects, IconName::Grid, "sidebar.projects", || true))
                        .child(view_tab(state, &nav_track, SidebarView::Agents, IconName::Agents, "sidebar.agents", || true))
                        .child(view_tab(state, &nav_track, SidebarView::Ports, IconName::Ports, "sidebar.ports", || true))
                        .child(view_tab(state, &nav_track, SidebarView::Search, IconName::Search, "sidebar.search", is_p2))
                        .child(view_tab(state, &nav_track, SidebarView::Git, IconName::Git, "sidebar.git", is_p2)),
                ),
        )
        // Rounded glass card aligned top-edge-to-top-edge with the center content island (Winc style)
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .relative()
                .rounded(px(10.0))
                .flex_col()
                .child(card_surface_layer(
                    10.0,
                    move || sidebar_bg(state.appearance.get(), state.glass_on.get()),
                    move || sidebar_shadow(state.appearance.get(), state.glass_on.get()),
                ))
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .rounded(px(10.0))
                        .overflow_hidden()
                        .flex_col()
                        .child(dynamic(move || match state.sidebar_view.get() {
                            SidebarView::Projects => projects_view(state).into_element(),
                            SidebarView::Agents => agents_view(state).into_element(),
                            SidebarView::Ports => ports_view(state).into_element(),
                            SidebarView::Search => search_view(state).into_element(),
                            SidebarView::Git => git_view(state).into_element(),
                            SidebarView::Files => files_view(state).into_element(),
                        })),
                ),
        )
}

pub fn right_agents_dock(state: AppState) -> impl IntoElement {
    view()
        .w(move || px(state.resize.right_dock_width.get()))
        .h_full()
        .flex_col()
        .flex_shrink_0()
        // Top 36px strip aligned with sidebar header & pane tab bar (hosts Win11 window controls)
        .child(
            view()
                .h(px(TOP_BAR_H))
                .pl(px(8.0))
                .flex_row()
                .items_center()
                .justify_between()
                .flex_shrink_0()
                .window_drag(true)
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .min_w(px(0.0))
                        .child(icon(IconName::Agents, 13.0, state.appearance, "fg-secondary"))
                        .child(
                            text(move || state.t("sidebar.agents"))
                                .text_size(move || px(state.ui_text_px()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || tok(state.appearance.get(), "foreground"))
                                .number_of_lines(1),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .flex_shrink_0()
                        .window_drag(false)
                        .child(mini_icon_btn(state, IconName::Close, "common.close", move || {
                            state.agents_dock_right.set(false);
                        }))
                        .when(!cfg!(target_os = "macos"), |v| {
                            v.child(window_controls(
                                state.window_maximized,
                                TOP_BAR_H,
                                state.appearance,
                                state.glass_on,
                                state.motion_mode,
                            ))
                        }),
                ),
        )
        // Glass card top-aligned with sidebar card and content island
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .relative()
                .rounded(px(10.0))
                .flex_col()
                .child(card_surface_layer(
                    10.0,
                    move || sidebar_bg(state.appearance.get(), state.glass_on.get()),
                    move || sidebar_shadow(state.appearance.get(), state.glass_on.get()),
                ))
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .rounded(px(10.0))
                        .overflow_hidden()
                        .flex_col()
                        .child(agents_view(state)),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(path: &str, children: Option<Vec<FileNode>>) -> FileNode {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned();
        FileNode {
            id: path.to_owned(),
            name,
            path: path.to_owned(),
            kind: FileKind::Dir,
            git_badge: None,
            children,
            language: None,
        }
    }

    fn file(path: &str) -> FileNode {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned();
        FileNode {
            id: path.to_owned(),
            name: name.clone(),
            path: path.to_owned(),
            kind: FileKind::File,
            git_badge: None,
            children: None,
            language: Some(name),
        }
    }

    #[test]
    fn flatten_tree_renders_five_levels_and_strips_children_for_row_diffing() {
        let tree = vec![dir(
            r"D:\repo\crates",
            Some(vec![dir(
                r"D:\repo\crates\vendor",
                Some(vec![dir(
                    r"D:\repo\crates\vendor\ghostty-vt",
                    Some(vec![
                        dir(
                            r"D:\repo\crates\vendor\ghostty-vt\examples",
                            Some(vec![file(r"D:\repo\crates\vendor\ghostty-vt\examples\demo.rs")]),
                        ),
                        dir(
                            r"D:\repo\crates\vendor\ghostty-vt\tests",
                            Some(vec![file(r"D:\repo\crates\vendor\ghostty-vt\tests\smoke.rs")]),
                        ),
                    ]),
                )]),
            )]),
        )];
        let expanded: std::collections::HashSet<String> = [
            "D:/repo/crates",
            "D:/repo/crates/vendor",
            "D:/repo/crates/vendor/ghostty-vt",
            "D:/repo/crates/vendor/ghostty-vt/examples",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();

        let mut out = Vec::new();
        flatten_tree_nodes(&tree, 0, &expanded, "p1", None, None, &mut out);
        let summary: Vec<(&str, usize)> = out
            .iter()
            .map(|r| match &r.kind {
                TreeRowKind::Node(n) => {
                    assert!(n.children.is_none(), "children must be stripped for row diffing");
                    (n.name.as_str(), r.depth)
                }
                _ => ("?", r.depth),
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                ("crates", 0),
                ("vendor", 1),
                ("ghostty-vt", 2),
                ("examples", 3),
                ("demo.rs", 4),
                ("tests", 3),
            ]
        );
    }
}
