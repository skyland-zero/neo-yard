//! Typora / Orca-style inline WYSIWYG Markdown editor powered by `nsh_base::rich_editor`.
//!
//! Features:
//! - Pure-Rust ProseMirror/Tiptap kernel (`starter_kit` + `table_kit` + `details_kit`
//!   + `codeBlockHighlight` + `markdown` shortcuts/paste/copy)
//! - Non-destructive open (only serializes back to `AppState` on actual document edits)
//! - Custom `NodeView`s: `codeBlock` (language pill + Copy button), `blockquote` (GFM Callouts:
//!   `[!NOTE]`, `[!TIP]`, `[!IMPORTANT]`, `[!WARNING]`, `[!CAUTION]`), `image` (local relative
//!   path loader + direct URL + remote/missing placeholder)
//! - `/` slash insert menu via `extensions::suggestion`
//! - Live `Ctrl+F` search via `extensions::search`
//! - Dynamic theming synced with all 8 Neo Yard built-in dark & light themes

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use futures_channel::mpsc;
use futures_util::StreamExt;
use nsh_base::rich_editor::{
    extensions::{
        extension::ExtensionManager,
        kit,
        markdown::{MarkdownOptions, markdown as markdown_plugins},
        search::{
            SearchOptions, SearchQuery, find_next as search_find_next,
            find_prev as search_find_prev, get_search_state, search as search_plugin,
            set_search_state_command,
        },
        suggestion::{
            SuggestionOptions, SuggestionRange, SuggestionTrigger, exit_suggestion,
            replace_suggestion, suggestion as suggestion_plugin, suggestion_state,
        },
    },
    formats::{DocFormat, MarkdownFormat, MarkdownNames},
    model::{Attrs, Fragment, Node, Schema},
    state::{EditorState, EditorStateConfig},
    view::{
        EditorSession, NodeView, NodeViewCx, NodeViews, PartStyles, RichEditor, RichEditorApi,
        RichEditorScrollOptions, RichEditorStyles, SubscriptionId, rich_editor,
    },
};
use nsh_base::text_view::{PartStyle, TextView, TextViewApi, TextViewRange};
use nsh_core::element::{Style, StyleRefinement};
use nsh_core::prelude::*;
use serde_json::json;

use yard_backend::{HostBackend, LocalBackend};

use crate::native::remote;
use crate::state::markdown::{
    CalloutKind, is_direct_image_uri, mime_for_image_ext, parse_callout_kind,
    resolve_local_image_path,
};
use crate::state::store::AppState;
use crate::state::types::{AppearanceMode, FindState, TabItem};
use crate::ui::glass::{
    card_surface_layer_curved, hover_surface_bg, overlay_bg, overlay_shadow,
};
use crate::ui::icons::{IconName, icon};
use crate::ui::tokens::{
    HOVER_MS, black_a, color_alpha, motion_enabled, scaled_ms, slate_a, tok, white_a,
};

const MAX_LOCAL_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
const SLASH_KEY: &str = "slash";

/// Width of the right-hand Markdown outline column.
pub const MD_TOC_W: f32 = 208.0;
/// Pane width below which the outline column auto-hides (like the minimap).
pub const MD_TOC_MIN_PANE_W: f32 = 720.0;
/// Max width of the centered Markdown content column (padding included).
pub const MD_CONTENT_MAX_W: f32 = 860.0;
/// Top lane kept clear in the outline column for the floating mode / find pills.
const MD_TOC_TOP_LANE: f32 = 44.0;

/// One entry of the right-hand Markdown outline.
#[derive(Clone, PartialEq, Eq)]
struct MdTocEntry {
    /// 1 (largest) to 6.
    level: u8,
    title: String,
    /// Jump target: ProseMirror doc position (Live) or UTF-16 offset in the
    /// reader's plain text (Read).
    target: u32,
    /// End of the target range (Read); same as `target` for Live.
    target_end: u32,
}

fn md_toc_panel(
    state: AppState,
    entries: Vec<MdTocEntry>,
    active: Signal<Option<usize>>,
    on_pick: Rc<dyn Fn(u32, u32)>,
) -> impl IntoElement {
    let mut list = view().flex_col().gap(px(1.0)).pb(px(24.0));
    for (i, entry) in entries.into_iter().enumerate() {
        let indent = ((entry.level.saturating_sub(1)) as f32 * 10.0).min(40.0);
        let label = entry.title.clone();
        let title = entry.title;
        let target = entry.target;
        let target_end = entry.target_end;
        let pick = Rc::clone(&on_pick);
        list = list.child(
            view()
                .role(AccessibilityRole::Button)
                .label(SharedString::from(label))
                .w_full()
                .min_w(px(0.0))
                .h(px(26.0))
                .pl(px(8.0 + indent))
                .pr(px(6.0))
                .rounded(px(6.0))
                .flex_row()
                .items_center()
                .overflow_hidden()
                .bg(move || {
                    if active.get() == Some(i) {
                        color_alpha(tok(state.appearance.get(), "primary"), 0.14)
                    } else {
                        black_a(0.0)
                    }
                })
                .transition()
                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                .hover(move |s| {
                    s.bg(hover_surface_bg(
                        state.appearance.get_untracked(),
                        state.glass_on.get_untracked(),
                    ))
                })
                .active(|s| s.scale(0.98))
                .on_press(move || {
                    active.set(Some(i));
                    pick(target, target_end);
                })
                .child(
                    text(title)
                        .text_size(move || px(state.ui_small_px()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            if active.get() == Some(i) {
                                tok(state.appearance.get(), "primary")
                            } else {
                                tok(state.appearance.get(), "fg-secondary")
                            }
                        })
                        .transition()
                        .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                        .number_of_lines(1)
                        .pointer_events(PointerEvents::None),
                ),
        );
    }
    view()
        .w(px(MD_TOC_W))
        .h_full()
        .min_h(px(0.0))
        .flex_shrink_0()
        .flex_col()
        .border_l_1()
        .border_color(move || {
            if state.appearance.get() == AppearanceMode::Dark {
                white_a(0.055)
            } else {
                slate_a(0.065)
            }
        })
        .pt(px(MD_TOC_TOP_LANE))
        .pb(px(12.0))
        .child(
            text(move || state.t("md.toc.title"))
                .text_size(move || px(state.ui_caption_px()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || tok(state.appearance.get(), "fg-muted"))
                .px(px(18.0))
                .pb(px(6.0)),
        )
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .scrollbar(nsh_core::ScrollbarSetting::Hidden)
                .child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .flex_col()
                        .px(px(8.0))
                        .child(list),
                ),
        )
}

/// A mounted Live-mode editor: its session and the last Markdown text already
/// synced to `AppState` (mount-time normalization baseline).
struct LiveMdEntry {
    session: EditorSession,
    baseline: Rc<RefCell<Option<String>>>,
}

thread_local! {
    /// Live-mode editor sessions by tab id. Lets `AppState::tab_content` read
    /// the latest edits synchronously (before the 200 ms serialize debounce),
    /// so switching modes, switching tabs or saving never drops the tail of
    /// what was just typed.
    static LIVE_MD_SESSIONS: RefCell<HashMap<String, LiveMdEntry>> = RefCell::new(HashMap::new());
}

/// Serialized Markdown of a tab's Live-mode editor when it has edits not yet
/// flushed to `AppState`; `None` when untouched (keeps non-destructive open)
/// or when no Live editor is mounted for the tab.
pub fn live_markdown_snapshot(tab_id: &str) -> Option<String> {
    LIVE_MD_SESSIONS.with(|m| {
        let map = m.borrow();
        let entry = map.get(tab_id)?;
        let md = MarkdownFormat::new(MarkdownNames::default())
            .serialize(&entry.session.state().doc())
            .ok()?;
        let base = entry.baseline.borrow();
        if base.as_deref() == Some(md.as_str()) {
            None
        } else {
            Some(md)
        }
    })
}

#[derive(Clone, Copy)]
enum SlashKind {
    H1,
    H2,
    H3,
    Bullet,
    Ordered,
    Task,
    Quote,
    Callout(CalloutKind),
    Code,
    Table,
    Hr,
    Details,
}

struct SlashEntry {
    label_key: &'static str,
    keywords: &'static str,
    ico: IconName,
    kind: SlashKind,
}

const SLASH_ENTRIES: &[SlashEntry] = &[
    SlashEntry { label_key: "md.slash.h1", keywords: "h1 heading title 标题", ico: IconName::Outline, kind: SlashKind::H1 },
    SlashEntry { label_key: "md.slash.h2", keywords: "h2 heading subtitle 标题", ico: IconName::Outline, kind: SlashKind::H2 },
    SlashEntry { label_key: "md.slash.h3", keywords: "h3 heading 标题", ico: IconName::Outline, kind: SlashKind::H3 },
    SlashEntry { label_key: "md.slash.bullet", keywords: "ul bullet list 列表", ico: IconName::Outline, kind: SlashKind::Bullet },
    SlashEntry { label_key: "md.slash.ordered", keywords: "ol ordered number list 有序", ico: IconName::Outline, kind: SlashKind::Ordered },
    SlashEntry { label_key: "md.slash.task", keywords: "task todo checkbox 任务", ico: IconName::Check, kind: SlashKind::Task },
    SlashEntry { label_key: "md.slash.quote", keywords: "quote blockquote 引用", ico: IconName::Outline, kind: SlashKind::Quote },
    SlashEntry { label_key: "md.slash.note", keywords: "callout note info 提示", ico: IconName::Sparkles, kind: SlashKind::Callout(CalloutKind::Note) },
    SlashEntry { label_key: "md.slash.tip", keywords: "callout tip 技巧", ico: IconName::Sparkles, kind: SlashKind::Callout(CalloutKind::Tip) },
    SlashEntry { label_key: "md.slash.warning", keywords: "callout warning warn 警告", ico: IconName::Alert, kind: SlashKind::Callout(CalloutKind::Warning) },
    SlashEntry { label_key: "md.slash.code", keywords: "code fence 代码", ico: IconName::Code, kind: SlashKind::Code },
    SlashEntry { label_key: "md.slash.table", keywords: "table grid 表格", ico: IconName::Grid, kind: SlashKind::Table },
    SlashEntry { label_key: "md.slash.hr", keywords: "hr divider line 分割线", ico: IconName::Minus, kind: SlashKind::Hr },
    SlashEntry { label_key: "md.slash.details", keywords: "details fold collapse 折叠", ico: IconName::ChevronRight, kind: SlashKind::Details },
];

fn build_slash_fragment(schema: &Schema, kind: SlashKind) -> Option<Fragment> {
    let para = |txt: &str| {
        let mut content = Vec::new();
        if !txt.is_empty() {
            content.push(schema.text(txt, vec![]));
        }
        schema.node("paragraph", None, Fragment::from(content), vec![]).ok()
    };
    let node = match kind {
        SlashKind::H1 => schema.node("heading", Some(Attrs::from([("level".into(), json!(1))])), Fragment::empty(), vec![]).ok()?,
        SlashKind::H2 => schema.node("heading", Some(Attrs::from([("level".into(), json!(2))])), Fragment::empty(), vec![]).ok()?,
        SlashKind::H3 => schema.node("heading", Some(Attrs::from([("level".into(), json!(3))])), Fragment::empty(), vec![]).ok()?,
        SlashKind::Bullet => {
            let li = schema.node("listItem", None, Fragment::from(vec![para("")?]), vec![]).ok()?;
            schema.node("bulletList", None, Fragment::from(vec![li]), vec![]).ok()?
        }
        SlashKind::Ordered => {
            let li = schema.node("listItem", None, Fragment::from(vec![para("")?]), vec![]).ok()?;
            schema.node("orderedList", None, Fragment::from(vec![li]), vec![]).ok()?
        }
        SlashKind::Task => {
            let ti = schema
                .node(
                    "taskItem",
                    Some(Attrs::from([("checked".into(), json!(false))])),
                    Fragment::from(vec![para("")?]),
                    vec![],
                )
                .ok()?;
            schema.node("taskList", None, Fragment::from(vec![ti]), vec![]).ok()?
        }
        SlashKind::Quote => schema.node("blockquote", None, Fragment::from(vec![para("")?]), vec![]).ok()?,
        SlashKind::Callout(ck) => {
            let p = para(&format!("[!{}]", ck.label()))?;
            let body = para("")?;
            schema.node("blockquote", None, Fragment::from(vec![p, body]), vec![]).ok()?
        }
        SlashKind::Code => schema
            .node(
                "codeBlock",
                Some(Attrs::from([("language".into(), json!(""))])),
                Fragment::empty(),
                vec![],
            )
            .ok()?,
        SlashKind::Table => {
            let hdr_cell = || schema.node("tableHeader", None, Fragment::from(vec![para("").unwrap()]), vec![]).ok();
            let cell = || schema.node("tableCell", None, Fragment::from(vec![para("").unwrap()]), vec![]).ok();
            let hdr_row = schema
                .node("tableRow", None, Fragment::from(vec![hdr_cell()?, hdr_cell()?, hdr_cell()?]), vec![])
                .ok()?;
            let body_row = || {
                schema
                    .node("tableRow", None, Fragment::from(vec![cell()?, cell()?, cell()?]), vec![])
                    .ok()
            };
            schema
                .node("table", None, Fragment::from(vec![hdr_row, body_row()?, body_row()?]), vec![])
                .ok()?
        }
        SlashKind::Hr => schema.node("horizontalRule", None, Fragment::empty(), vec![]).ok()?,
        SlashKind::Details => {
            let summary = schema.node("detailsSummary", None, Fragment::from(vec![schema.text("Details", vec![])]), vec![]).ok()?;
            let content = schema.node("detailsContent", None, Fragment::from(vec![para("")?]), vec![]).ok()?;
            schema.node("details", None, Fragment::from(vec![summary, content]), vec![]).ok()?
        }
    };
    Some(Fragment::from(vec![node]))
}

struct CodeBlockView {
    state: AppState,
}

impl NodeView for CodeBlockView {
    fn editable_content_slot(&self) -> bool {
        true
    }

    fn update(&self, node: &Node, _decorations: &[nsh_base::rich_editor::state::Decoration]) -> bool {
        node.ty().name() == "codeBlock"
    }

    fn create(&self, cx: &NodeViewCx, _node: &Node) -> AnyElement {
        let state = self.state;
        let node_sig = cx.node();
        let copied = signal(false);
        let content = cx.take_content().unwrap_or_else(|| view().into_element());

        view()
            .my(px(8.0))
            .rounded(px(9.0))
            .overflow_hidden()
            .flex_col()
            .border_1()
            .border_color(move || {
                if state.appearance.get() == AppearanceMode::Dark {
                    white_a(0.08)
                } else {
                    slate_a(0.10)
                }
            })
            .bg(move || {
                if state.appearance.get() == AppearanceMode::Dark {
                    black_a(0.28)
                } else {
                    slate_a(0.045)
                }
            })
            .child(
                view()
                    .h(px(26.0))
                    .px(px(10.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(move || {
                        if state.appearance.get() == AppearanceMode::Dark {
                            white_a(0.06)
                        } else {
                            slate_a(0.07)
                        }
                    })
                    .child(
                        text(move || {
                            let n = node_sig.get();
                            n.attrs()
                                .get("language")
                                .and_then(|v| v.as_str())
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or("code")
                                .to_owned()
                        })
                        .font_family("monospace")
                        .text_size(move || px(state.ui_caption_px()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || tok(state.appearance.get(), "fg-muted")),
                    )
                    .child(
                        view()
                            .role(AccessibilityRole::Button)
                            .h(px(20.0))
                            .px(px(7.0))
                            .rounded(px(5.0))
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .transition()
                            .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                            .hover(move |s| {
                                s.bg(hover_surface_bg(
                                    state.appearance.get_untracked(),
                                    state.glass_on.get_untracked(),
                                ))
                            })
                            .active(|s| s.scale(0.94))
                            .on_press(move || {
                                let code_txt = node_sig.get_untracked().text_content();
                                copied.set(true);
                                spawn(async move {
                                    let _ = set_clipboard_text(code_txt).await;
                                    timer(Duration::from_millis(1600)).await;
                                    copied.set(false);
                                });
                            })
                            .child(dynamic(move || {
                                if copied.get() {
                                    icon(IconName::Check, 10.5, state.appearance, "git-add")
                                        .into_element()
                                } else {
                                    icon(IconName::Copy, 10.5, state.appearance, "fg-muted")
                                        .into_element()
                                }
                            }))
                            .child(
                                text(move || {
                                    if copied.get() {
                                        state.t("md.code.copied")
                                    } else {
                                        state.t("md.code.copy")
                                    }
                                })
                                .text_size(move || px(state.ui_caption_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-muted")),
                            ),
                    ),
            )
            .child(
                view()
                    .px(px(12.0))
                    .py(px(10.0))
                    .font_family("monospace")
                    .child(content),
            )
            .into_element()
    }
}

struct BlockquoteView {
    state: AppState,
}

impl NodeView for BlockquoteView {
    fn editable_content_slot(&self) -> bool {
        true
    }

    fn update(&self, node: &Node, _decorations: &[nsh_base::rich_editor::state::Decoration]) -> bool {
        node.ty().name() == "blockquote"
    }

    fn create(&self, cx: &NodeViewCx, _node: &Node) -> AnyElement {
        let state = self.state;
        let node_sig = cx.node();
        let content = cx.take_content().unwrap_or_else(|| view().into_element());
        let callout = computed(move || {
            let n = node_sig.get();
            let first = n.text_content();
            parse_callout_kind(&first)
        });

        view()
            .my(px(6.0))
            .pl(px(12.0))
            .pr(px(12.0))
            .py(px(8.0))
            .rounded(px(8.0))
            .border_l(px(3.0))
            .border_color(move || {
                let app = state.appearance.get();
                match callout.get() {
                    Some(k) => tok(app, k.token_name()),
                    None => {
                        if app == AppearanceMode::Dark {
                            white_a(0.22)
                        } else {
                            slate_a(0.24)
                        }
                    }
                }
            })
            .bg(move || {
                let app = state.appearance.get();
                match callout.get() {
                    Some(k) => color_alpha(tok(app, k.token_name()), if app == AppearanceMode::Dark { 0.10 } else { 0.08 }),
                    None => {
                        if app == AppearanceMode::Dark {
                            white_a(0.03)
                        } else {
                            slate_a(0.035)
                        }
                    }
                }
            })
            .flex_col()
            .gap(px(4.0))
            .child(dynamic(move || {
                let Some(k) = callout.get() else {
                    return view().into_element();
                };
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(icon(
                        match k {
                            CalloutKind::Warning | CalloutKind::Caution => IconName::Alert,
                            _ => IconName::Sparkles,
                        },
                        11.5,
                        state.appearance,
                        k.token_name(),
                    ))
                    .child(
                        text(k.label())
                            .text_size(move || px(state.ui_caption_px()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || tok(state.appearance.get(), k.token_name())),
                    )
                    .into_element()
            }))
            .child(content)
            .into_element()
    }
}

struct LocalImageView {
    state: AppState,
    doc_path: Option<String>,
    host_id: String,
    ssh_target: String,
}

impl NodeView for LocalImageView {
    fn update(&self, node: &Node, _decorations: &[nsh_base::rich_editor::state::Decoration]) -> bool {
        node.ty().name() == "image"
    }

    fn create(&self, cx: &NodeViewCx, _node: &Node) -> AnyElement {
        let state = self.state;
        let doc_path = self.doc_path.clone();
        let host_id = self.host_id.clone();
        let ssh_target = self.ssh_target.clone();
        let node_sig = cx.node();
        let is_local_msg = host_id == "local";
        let resolved_uri = signal::<Option<String>>(None);
        let load_failed = signal(false);

        effect(move || {
            let n = node_sig.get();
            let raw_src = n
                .attrs()
                .get("src")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_owned();
            if raw_src.is_empty() {
                spawn(async move {
                    resolved_uri.set(None);
                    load_failed.set(true);
                });
                return;
            }
            if is_direct_image_uri(&raw_src) {
                spawn(async move {
                    resolved_uri.set(Some(raw_src));
                    load_failed.set(false);
                });
                return;
            }
            let dp = doc_path.clone();
            let hid = host_id.clone();
            let ssh = ssh_target.clone();
            spawn(async move {
                let res = blocking(move || -> Option<String> {
                    if hid == "local" {
                        let path = resolve_local_image_path(dp.as_deref(), &raw_src)?;
                        let mime = mime_for_image_ext(&path)?;
                        let p_str = path.to_string_lossy().into_owned();
                        let meta = LocalBackend::new()
                            .read_file_bytes(&p_str, MAX_LOCAL_IMAGE_BYTES)
                            .ok()?;
                        if meta.truncated || meta.content_base64.is_empty() {
                            return None;
                        }
                        Some(format!("data:{mime};base64,{}", meta.content_base64))
                    } else {
                        let clean = raw_src
                            .strip_prefix("file:///")
                            .or_else(|| raw_src.strip_prefix("file://"))
                            .unwrap_or(&raw_src);
                        let remote_path = if clean.starts_with('/') {
                            clean.to_owned()
                        } else {
                            let base = dp.as_deref()?;
                            let parent = yard_backend::paths::parent_path(base);
                            yard_backend::paths::join_child_path(&parent, clean, false)
                        };
                        let mime = crate::state::image::mime_for_image_path(&remote_path)?;
                        let meta = remote::call_remote(&ssh, |b| {
                            b.read_file_bytes(&remote_path, MAX_LOCAL_IMAGE_BYTES)
                        })
                        .ok()?;
                        if meta.truncated || meta.content_base64.is_empty() {
                            return None;
                        }
                        Some(format!("data:{mime};base64,{}", meta.content_base64))
                    }
                })
                .await;
                match res {
                    Ok(Some(uri)) => {
                        resolved_uri.set(Some(uri));
                        load_failed.set(false);
                    }
                    _ => {
                        resolved_uri.set(None);
                        load_failed.set(true);
                    }
                }
            });
        });

        view()
            .my(px(8.0))
            .flex_col()
            .gap(px(4.0))
            .child(dynamic(move || {
                let n = node_sig.get();
                let alt = n
                    .attrs()
                    .get("alt")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned();
                let raw_src = n
                    .attrs()
                    .get("src")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned();
                if let Some(uri) = resolved_uri.get() {
                    let mut col = view().flex_col().gap(px(4.0)).child(
                        view()
                            .rounded(px(8.0))
                            .overflow_hidden()
                            .border_1()
                            .border_color(move || {
                                if state.appearance.get() == AppearanceMode::Dark {
                                    white_a(0.08)
                                } else {
                                    slate_a(0.10)
                                }
                            })
                            .child(image(uri).w_full().max_h(px(420.0)).object_fit(ResizeMode::Contain)),
                    );
                    if !alt.is_empty() {
                        col = col.child(
                            text(alt)
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-muted")),
                        );
                    }
                    col.into_element()
                } else {
                    let msg_key = if !is_local_msg && !is_direct_image_uri(&raw_src) && load_failed.get() {
                        "md.image.missing"
                    } else if !is_local_msg && !is_direct_image_uri(&raw_src) {
                        "md.image.remote"
                    } else if load_failed.get() {
                        "md.image.missing"
                    } else {
                        "md.image.remote"
                    };
                    let label = if alt.is_empty() { raw_src } else { format!("{alt} ({raw_src})") };
                    view()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .border_1()
                        .border_color(move || {
                            if state.appearance.get() == AppearanceMode::Dark {
                                white_a(0.08)
                            } else {
                                slate_a(0.08)
                            }
                        })
                        .bg(move || {
                            if state.appearance.get() == AppearanceMode::Dark {
                                white_a(0.03)
                            } else {
                                slate_a(0.03)
                            }
                        })
                        .child(icon(IconName::Eye, 12.0, state.appearance, "fg-muted"))
                        .child(
                            text(move || format!("{}: {label}", state.t(msg_key)))
                                .text_size(move || px(state.ui_small_px()))
                                .text_color(move || tok(state.appearance.get(), "fg-muted"))
                                .number_of_lines(1),
                        )
                        .into_element()
                }
            }))
            .into_element()
    }
}

fn st() -> StyleRefinement {
    StyleRefinement::default()
}

fn build_editor_styles(
    app: AppearanceMode,
    ui_font: String,
    code_font: String,
    editor_size: f32,
    editor_lh_ratio: f32,
) -> RichEditorStyles {
    let fg = tok(app, "foreground");
    let fg2 = tok(app, "fg-secondary");
    let muted = tok(app, "fg-muted");
    let primary = tok(app, "primary");
    let is_dark = app == AppearanceMode::Dark;
    let code_bg = if is_dark { white_a(0.08) } else { slate_a(0.065) };
    let border = if is_dark { white_a(0.10) } else { slate_a(0.12) };
    let sel_bg = color_alpha(primary, if is_dark { 0.28 } else { 0.20 });
    let p_size = (editor_size + 1.0).round();
    let p_lh = crate::ui::tokens::snapped_line_height(p_size, editor_lh_ratio.max(1.45));

    let mut nodes = BTreeMap::new();
    nodes.insert(
        "heading[level=1]".to_owned(),
        Style::from(st().font_family(ui_font.clone()).text_size(px((p_size + 12.0).round())).font_weight(FontWeight::BOLD).text_color(fg).mt(px(14.0)).mb(px(8.0))),
    );
    nodes.insert(
        "heading[level=2]".to_owned(),
        Style::from(st().font_family(ui_font.clone()).text_size(px((p_size + 6.0).round())).font_weight(FontWeight::SEMIBOLD).text_color(fg).mt(px(14.0)).mb(px(6.0))),
    );
    nodes.insert(
        "heading[level=3]".to_owned(),
        Style::from(st().font_family(ui_font.clone()).text_size(px((p_size + 3.0).round())).font_weight(FontWeight::SEMIBOLD).text_color(fg).mt(px(10.0)).mb(px(4.0))),
    );
    nodes.insert(
        "heading[level=4]".to_owned(),
        Style::from(st().font_family(ui_font.clone()).text_size(px((p_size + 1.0).round())).font_weight(FontWeight::SEMIBOLD).text_color(fg).mt(px(8.0)).mb(px(4.0))),
    );
    nodes.insert(
        "paragraph".to_owned(),
        Style::from(st().font_family(ui_font.clone()).text_size(px(p_size)).line_height(px(p_lh)).text_color(fg).my(px(4.0))),
    );
    nodes.insert(
        "bulletList".to_owned(),
        Style::from(st().pl(px(20.0)).my(px(4.0))),
    );
    nodes.insert(
        "orderedList".to_owned(),
        Style::from(st().pl(px(22.0)).my(px(4.0))),
    );
    nodes.insert(
        "taskList".to_owned(),
        Style::from(st().pl(px(6.0)).my(px(4.0))),
    );
    nodes.insert(
        "listItem".to_owned(),
        Style::from(st().my(px(2.0))),
    );
    nodes.insert(
        "horizontalRule".to_owned(),
        Style::from(st().h(px(1.0)).my(px(14.0)).bg(border)),
    );
    nodes.insert(
        "table".to_owned(),
        Style::from(st().my(px(8.0)).border_1().border_color(border).rounded(px(6.0))),
    );
    nodes.insert(
        "tableHeader".to_owned(),
        Style::from(st().px(px(10.0)).py(px(6.0)).font_weight(FontWeight::SEMIBOLD).bg(code_bg).border_1().border_color(border)),
    );
    nodes.insert(
        "tableCell".to_owned(),
        Style::from(st().px(px(10.0)).py(px(6.0)).border_1().border_color(border)),
    );
    nodes.insert(
        "taskItem".to_owned(),
        Style::from(st().my(px(3.0)).gap(px(8.0)).items_start()),
    );

    let mut marks = BTreeMap::new();
    marks.insert("bold".to_owned(), Style::from(st().font_weight(FontWeight::BOLD)));
    marks.insert("italic".to_owned(), Style::from(st().italic()));
    marks.insert("code".to_owned(), Style::from(st().font_family(code_font).text_size(px(editor_size)).bg(code_bg).px(px(4.0)).rounded(px(4.0))));
    marks.insert("link".to_owned(), Style::from(st().text_color(primary)));
    marks.insert("highlight".to_owned(), Style::from(st().bg(color_alpha(tok(app, "status-blocked"), 0.25))));

    let mut out = RichEditorStyles::default();
    out.root = Some(PartStyle(Style::from(st().flex_1().bg(black_a(0.0)))));
    out.content = Some(PartStyle(Style::from(
        st().w_full()
            .max_w(px(MD_CONTENT_MAX_W))
            .self_center()
            .px(px(32.0))
            .py(px(28.0))
            .pb(px(96.0)),
    )));
    out.caret = Some(PartStyle(Style::from(st().bg(primary))));
    out.selection = Some(PartStyle(Style::from(st().bg(sel_bg))));
    out.placeholder = Some(PartStyle(Style::from(st().text_color(muted))));
    out.bullet_marker = Some(PartStyle(Style::from(st().text_color(fg2).text_size(px((p_size - 1.0).max(11.0))).mt(px(4.0)))));
    out.ordered_marker = Some(PartStyle(Style::from(st().text_color(fg2).text_size(px((p_size - 1.0).max(11.0))).mt(px(3.0)))));
    out.task_checkbox = Some(PartStyle(Style::from(
        st().w(px(15.0))
            .h(px(15.0))
            .mt(px(6.0))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(border)
            .rounded(px(4.0)),
    )));
    out.task_checkmark = Some(PartStyle(Style::from(st().text_color(primary).text_size(px((p_size - 3.0).max(10.0))))));
    out.selected_cell = Some(PartStyle(Style::from(st().bg(sel_bg))));
    out.nodes = Some(PartStyles(nodes));
    out.marks = Some(PartStyles(marks));
    out
}

fn create_markdown_session(
    state: AppState,
    initial_md: &str,
    doc_path: Option<String>,
    host_id: String,
    ssh_target: String,
) -> (EditorSession, Arc<Schema>) {
    let mut exts: Vec<_> = kit::starter_kit_extensions()
        .into_iter()
        .map(|(_, e)| e)
        .collect();
    exts.push(kit::table_kit());
    exts.push(kit::details_kit());
    let mgr = ExtensionManager::new(exts).expect("starter+table+details extensions");
    let schema = Arc::new(mgr.schema().clone());
    let mut plugins = mgr.plugins();
    plugins.extend(markdown_plugins(MarkdownOptions::default()));
    plugins.push(search_plugin(SearchOptions::default()));
    let mut trigger = SuggestionTrigger::default();
    trigger.char = "/".into();
    trigger.allow_spaces = false;
    trigger.allow_to_include_char = false;
    trigger.allowed_prefixes = Some(vec![" ".into()]);
    trigger.start_of_line = true;
    let mut sug_opts = SuggestionOptions::default();
    sug_opts.key = SLASH_KEY.into();
    sug_opts.trigger = trigger;
    sug_opts.capture_keys = vec![
        "ArrowUp".into(),
        "ArrowDown".into(),
        "Enter".into(),
        "Tab".into(),
    ];
    plugins.push(suggestion_plugin(sug_opts));

    let fmt = MarkdownFormat::new(MarkdownNames::default());
    let doc = fmt
        .parse(&schema, initial_md)
        .ok()
        .or_else(|| schema.top_node_type().create_and_fill(None, Fragment::empty(), vec![]));

    let mut cfg = EditorStateConfig::new((*schema).clone());
    cfg.doc = doc;
    cfg.plugins = plugins;
    let editor_state = EditorState::create(cfg).expect("markdown EditorState");

    let mut node_views = NodeViews::new();
    node_views.insert("codeBlock", Arc::new(CodeBlockView { state }));
    node_views.insert("blockquote", Arc::new(BlockquoteView { state }));
    node_views.insert(
        "image",
        Arc::new(LocalImageView {
            state,
            doc_path,
            host_id,
            ssh_target,
        }),
    );

    (EditorSession::new(editor_state, node_views), schema)
}

/// Renders the Typora/Orca-style inline WYSIWYG Markdown editor pane (`Live` mode).
pub fn markdown_live_pane(state: AppState, tab: TabItem) -> impl IntoElement {
    let tab_id = tab.id.clone();
    let tab_id_ser = tab.id.clone();
    let initial = state
        .tab_content(&tab.id)
        .or_else(|| tab.content.clone())
        .unwrap_or_default();
    let host_id = state
        .project_by_id(&tab.project_id)
        .map(|p| p.host_id)
        .unwrap_or_else(|| "local".to_owned());
    let ssh_target = state.ssh_target_for_host(&host_id);
    let (session, schema) =
        create_markdown_session(state, &initial, tab.path.clone(), host_id, ssh_target);
    let session_rc = Rc::new(session);
    let schema_slash = Arc::clone(&schema);
    let schema_key = Arc::clone(&schema);
    let re_ref = component_ref::<RichEditor>();

    let rev_sig = signal(0_u64);
    let last_reload = signal(tab.reload_seq);
    let last_find = signal(0_u64);
    let last_slash_key_count = signal(0_u64);
    let slash_idx = signal(0_usize);
    let ser_gen = Rc::new(std::cell::Cell::new(0_u64));

    // Subscribe to session changes via an event-driven unbounded channel (0 wakeups while idle!).
    // Compare against `baseline_md` AND keep a 350ms settle window so mount-time plugin
    // normalization (e.g. trailingNode) never falsely marks an unopened file dirty.
    struct UnsubGuard(EditorSession, SubscriptionId);
    impl Drop for UnsubGuard {
        fn drop(&mut self) {
            self.0.unsubscribe(self.1);
        }
    }
    enum MdSubEvent {
        RevBump,
        DocChanged(Node),
    }

    let (ev_tx, mut ev_rx) = mpsc::unbounded::<MdSubEvent>();
    let last_doc = Arc::new(std::sync::Mutex::new(session_rc.state().doc().clone()));
    let sub_id = session_rc.subscribe(Arc::new(move |new_state| {
        let cur_doc = new_state.doc();
        let doc_changed = {
            let mut guard = last_doc.lock().unwrap();
            if cur_doc.ptr_eq(&guard) {
                false
            } else {
                *guard = cur_doc.clone();
                true
            }
        };
        let ev = if doc_changed {
            MdSubEvent::DocChanged(cur_doc.clone())
        } else {
            MdSubEvent::RevBump
        };
        let _ = ev_tx.unbounded_send(ev);
    }));
    let unsub_guard = Rc::new(UnsubGuard((*session_rc).clone(), sub_id));

    let baseline_md = MarkdownFormat::new(MarkdownNames::default())
        .serialize(&session_rc.state().doc())
        .ok();
    let cur_baseline = Rc::new(RefCell::new(baseline_md));
    {
        let tid = tab_id.clone();
        let sess = (*session_rc).clone();
        LIVE_MD_SESSIONS.with(|m| {
            m.borrow_mut().insert(
                tid.clone(),
                LiveMdEntry {
                    session: sess.clone(),
                    baseline: Rc::clone(&cur_baseline),
                },
            );
        });
        let flush_base = Rc::clone(&cur_baseline);
        cleanup(move || {
            LIVE_MD_SESSIONS.with(|m| {
                let mut map = m.borrow_mut();
                if map.get(&tid).is_some_and(|e| e.session == sess) {
                    map.remove(&tid);
                }
            });
            // The pump's tasks go with the view's owner: flush edits still
            // waiting behind the 200 ms debounce so tab switches, relayouts or
            // mode switches keep the tail of what was typed.
            if state.tab_by_id(&tid).is_none() {
                return;
            }
            if let Ok(md) = MarkdownFormat::new(MarkdownNames::default())
                .serialize(&sess.state().doc())
                && flush_base.borrow().as_deref() != Some(md.as_str())
            {
                state.update_tab_content(&tid, md);
            }
        });
    }
    let mounted_at = std::time::Instant::now();
    let pump_ser_gen = Rc::clone(&ser_gen);
    let pump_tid = tab_id_ser.clone();
    let pump_baseline = Rc::clone(&cur_baseline);
    spawn(async move {
        let mut rev = 0_u64;
        let cur_baseline = pump_baseline;
        while let Some(ev) = ev_rx.next().await {
            let mut latest_doc: Option<Node> = match ev {
                MdSubEvent::RevBump => None,
                MdSubEvent::DocChanged(d) => Some(d),
            };
            while let Ok(more) = ev_rx.try_recv() {
                if let MdSubEvent::DocChanged(d) = more {
                    latest_doc = Some(d);
                }
            }
            rev = rev.wrapping_add(1);
            rev_sig.set(rev);
            if let Some(doc) = latest_doc {
                let g = pump_ser_gen.get().wrapping_add(1);
                pump_ser_gen.set(g);
                let sg = Rc::clone(&pump_ser_gen);
                let cb = Rc::clone(&cur_baseline);
                let tid = pump_tid.clone();
                spawn(async move {
                    timer(Duration::from_millis(200)).await;
                    if sg.get() != g {
                        return;
                    }
                    if let Ok(md) = MarkdownFormat::new(MarkdownNames::default()).serialize(&doc) {
                        if mounted_at.elapsed() < Duration::from_millis(350) {
                            *cb.borrow_mut() = Some(md);
                            return;
                        }
                        if cb.borrow().as_deref() == Some(md.as_str()) {
                            return;
                        }
                        *cb.borrow_mut() = Some(md.clone());
                        state.update_tab_content(&tid, md);
                    }
                });
            }
        }
    });

    // Reload when external watcher updates the file on disk.
    let reload_sess = Rc::clone(&session_rc);
    let reload_schema = Arc::clone(&schema);
    let tab_id_rel = tab_id.clone();
    effect(move || {
        if let Some(t) = state.tabs.get().into_iter().find(|t| t.id == tab_id_rel)
            && t.reload_seq != last_reload.get_untracked()
        {
            last_reload.set(t.reload_seq);
            let next_md = t.content.unwrap_or_default();
            if let Ok(doc) = MarkdownFormat::new(MarkdownNames::default()).parse(&reload_schema, &next_md) {
                let mut tr = reload_sess.state().tr();
                let end = reload_sess.state().doc().content().size();
                let _ = tr.replace_with(0, end, doc.content().clone());
                let _ = reload_sess.dispatch(tr);
            }
        }
    });

    // Live Ctrl+F search sync (gated so closed find bar incurs zero work per keystroke).
    let search_sess = Rc::clone(&session_rc);
    let search_cleared = Rc::new(std::cell::Cell::new(true));
    effect(move || {
        let open = state.find_open.get();
        let q = state.find_query.get();
        let case_s = state.find_case.get();
        let use_re = state.find_regex.get();
        if !open || q.is_empty() {
            if !search_cleared.replace(true) {
                let _ = search_sess.run(&set_search_state_command(SearchQuery::new(""), None));
                spawn(async move {
                    state.find_result.set(FindState {
                        count: 0,
                        current: None,
                        error: None,
                    });
                });
            }
            return;
        }
        let _rev = rev_sig.get();
        search_cleared.set(false);
        let query = SearchQuery::new(q).case_sensitive(case_s).regexp(use_re);
        let err = query.error();
        let _ = search_sess.run(&set_search_state_command(query, None));
        let count = get_search_state(&search_sess.state())
            .map(|s| s.matches.len())
            .unwrap_or(0);
        spawn(async move {
            state.find_result.set(FindState {
                count,
                current: if count > 0 { Some(0) } else { None },
                error: err,
            });
        });
    });

    let nav_sess = Rc::clone(&session_rc);
    let tab_id_nav = tab_id.clone();
    effect(move || {
        let nav = state.find_nav.get();
        if nav.seq == 0 || nav.seq == last_find.get_untracked() {
            return;
        }
        if state.active_tab.get_untracked().map(|t| t.id).as_deref() != Some(tab_id_nav.as_str()) {
            return;
        }
        last_find.set(nav.seq);
        let cmd = if nav.dir == "next" {
            search_find_next()
        } else {
            search_find_prev()
        };
        let _ = nav_sess.run(&cmd);
    });

    // Keyboard navigation for the `/` slash insert menu (captured by `suggestion` plugin).
    let key_sess = Rc::clone(&session_rc);
    effect(move || {
        let _ = rev_sig.get();
        let Some(sug) = suggestion_state(&key_sess.state(), SLASH_KEY) else {
            return;
        };
        if !sug.active {
            return;
        }
        if sug.key_count == last_slash_key_count.get_untracked() {
            return;
        }
        let kc = sug.key_count;
        let q = sug.query.as_deref().unwrap_or("").to_ascii_lowercase();
        let matches: Vec<&SlashEntry> = SLASH_ENTRIES
            .iter()
            .filter(|e| {
                q.is_empty()
                    || e.keywords.to_ascii_lowercase().contains(&q)
                    || state.t(e.label_key).to_ascii_lowercase().contains(&q)
            })
            .collect();
        let len = matches.len().max(1);
        let cur = slash_idx.get_untracked().min(len - 1);
        let selected_kind = matches.get(cur).map(|e| e.kind);
        let last_key = sug.last_key.clone().unwrap_or_default();
        let range = sug.range;
        let schema_c = Arc::clone(&schema_key);
        let sess_c = Rc::clone(&key_sess);
        spawn(async move {
            last_slash_key_count.set(kc);
            match last_key.as_str() {
                "ArrowDown" => slash_idx.set((cur + 1) % len),
                "ArrowUp" => slash_idx.set((cur + len - 1) % len),
                "Enter" | "Tab" => {
                    if let Some(kind) = selected_kind
                        && let Some(frag) = build_slash_fragment(&schema_c, kind)
                    {
                        let _ = sess_c.run(&replace_suggestion(SLASH_KEY, frag));
                        let _ = range;
                    } else {
                        let _ = sess_c.run(&exit_suggestion(SLASH_KEY));
                    }
                    slash_idx.set(0);
                }
                _ => {}
            }
        });
    });

    let slash_sess = Rc::clone(&session_rc);
    let slash_sess_view = Rc::clone(&session_rc);
    let styles = move || {
        build_editor_styles(
            state.appearance.get(),
            state.ui_font_stack(),
            state.editor_font_stack(),
            state.editor_font_size.get(),
            state.editor_line_height.get(),
        )
    };
    let editor_session_prop = (*session_rc).clone();
    let placeholder_text = move || SharedString::from(state.t("md.placeholder"));
    let tab_id_close = tab_id;

    let pane_w = signal(0.0_f32);
    let toc_active = signal(None::<usize>);
    let toc_items = computed(move || {
        let _ = rev_sig.get();
        let st = session_rc.state();
        let doc = st.doc();
        let mut out = Vec::new();
        doc.descendants(&mut |node, pos, _, _| {
            if node.ty().name() == "heading" {
                let level = node
                    .attrs()
                    .get("level")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1)
                    .clamp(1, 6) as u8;
                let title = node.text_content().trim().to_owned();
                if !title.is_empty() {
                    out.push(MdTocEntry {
                        level,
                        title,
                        target: pos as u32,
                        target_end: pos as u32,
                    });
                }
            }
            true
        });
        out
    });
    let toc_pick_ref = re_ref;
    let toc_pick: Rc<dyn Fn(u32, u32)> = Rc::new(move |target, _| {
        if let Some(api) = toc_pick_ref.api::<RichEditorApi>() {
            let mode = state.motion_mode.get_untracked();
            let mut options = RichEditorScrollOptions::default();
            options.block = Some(ScrollAlignment::Center);
            options.animated = Some(motion_enabled(mode));
            api.scroll_to_position(target, Some(options));
        }
    });

    view()
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .flex_row()
        .on_layout(move |b: &Bounds<Points>| {
            let w = b.size.width.0;
            if w > 4.0 && (w - pane_w.get_untracked()).abs() > 1.0 {
                pane_w.set(w);
            }
        })
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .relative()
                .flex_col()
                .on_key_down(move |e: &KeyEvent| {
                    let _keep_sub = &unsub_guard;
                    let cmd = if cfg!(target_os = "macos") {
                        e.modifiers.cmd
                    } else {
                        e.modifiers.ctrl
                    };
                    if cmd && !e.modifiers.shift && !e.modifiers.alt && e.key.eq_ignore_ascii_case("w") {
                        let groups = state.groups.get_untracked();
                        if let Some(g) = groups.iter().find(|g| g.tab_ids.iter().any(|id| id == &tab_id_close))
                            && !state.tab_by_id(&tab_id_close).is_some_and(|t| t.pinned)
                        {
                            state.close_tab_guarded(&g.id, &tab_id_close, true);
                        }
                    }
                })
                .child(
                    rich_editor()
                        .component_ref(&re_ref)
                        .flex_1()
                        .min_h(px(0.0))
                        .min_w(px(0.0))
                        .editor(Some(editor_session_prop))
                        .editable(true)
                        .placeholder(move || Some(placeholder_text()))
                        .styles(styles),
                )
                // Floating `/` slash insert palette
                .child(dynamic(move || {
                    let _ = rev_sig.get();
                    let Some(sug) = suggestion_state(&slash_sess_view.state(), SLASH_KEY) else {
                        return view().into_element();
                    };
                    if !sug.active {
                        return view().into_element();
                    }
                    let q = sug.query.as_deref().unwrap_or("").to_ascii_lowercase();
                    let items: Vec<&'static SlashEntry> = SLASH_ENTRIES
                        .iter()
                        .filter(|e| {
                            q.is_empty()
                                || e.keywords.to_ascii_lowercase().contains(&q)
                                || state.t(e.label_key).to_ascii_lowercase().contains(&q)
                        })
                        .collect();
                    if items.is_empty() {
                        return view().into_element();
                    }
                    let sel = slash_idx.get().min(items.len() - 1);
                    let range: SuggestionRange = sug.range;
                    let mut list = view().flex_col().gap(px(2.0));
                    for (i, &entry) in items.iter().enumerate() {
                        let kind = entry.kind;
                        let sess_pick = Rc::clone(&slash_sess);
                        let schema_pick = Arc::clone(&schema_slash);
                        let active_row = i == sel;
                        list = list.child(
                            view()
                                .role(AccessibilityRole::Button)
                                .h(px(28.0))
                                .px(px(8.0))
                                .rounded(px(7.0))
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .bg(move || {
                                    if active_row {
                                        color_alpha(tok(state.appearance.get(), "primary"), 0.16)
                                    } else {
                                        black_a(0.0)
                                    }
                                })
                                .transition()
                                .duration(move || scaled_ms(state.motion_mode.get(), HOVER_MS))
                                .hover(move |s| {
                                    s.bg(hover_surface_bg(
                                        state.appearance.get_untracked(),
                                        state.glass_on.get_untracked(),
                                    ))
                                })
                                .on_press(move || {
                                    if let Some(frag) = build_slash_fragment(&schema_pick, kind) {
                                        let _ = sess_pick.run(&replace_suggestion(SLASH_KEY, frag));
                                    } else {
                                        let _ = sess_pick.run(&exit_suggestion(SLASH_KEY));
                                    }
                                    let _ = range;
                                    slash_idx.set(0);
                                    if let Some(api) = re_ref.api::<RichEditorApi>() {
                                        api.focus();
                                    }
                                })
                                .child(icon(
                                    entry.ico,
                                    12.5,
                                    state.appearance,
                                    if active_row { "primary" } else { "fg-muted" },
                                ))
                                .child(
                                    text(move || state.t(entry.label_key))
                                        .text_size(move || px(state.ui_text_px()))
                                        .font_weight(if active_row {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(move || tok(state.appearance.get(), "foreground")),
                                ),
                        );
                    }
                    view()
                        .absolute()
                        .left(px(28.0))
                        .top(px(44.0))
                        .w(px(220.0))
                        .p(px(6.0))
                        .z_index(30)
                        .rounded(px(11.0))
                        .border_curve(BorderCurve::Continuous)
                        .child(card_surface_layer_curved(
                            11.0,
                            BorderCurve::Continuous,
                            move || overlay_bg(state.appearance.get(), state.glass_on.get(), false),
                            move || overlay_shadow(state.appearance.get(), state.glass_on.get(), false),
                        ))
                        .child(
                            text(move || state.t("md.slash.title"))
                                .text_size(move || px(state.ui_caption_px()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || tok(state.appearance.get(), "fg-muted"))
                                .px(px(8.0))
                                .py(px(3.0)),
                        )
                        .child(list)
                        .into_element()
                }))
        )
        .child(dynamic(move || {
            if pane_w.get() < MD_TOC_MIN_PANE_W {
                return view().into_element();
            }
            let entries = toc_items.get();
            if entries.is_empty() {
                return view().into_element();
            }
            md_toc_panel(state, entries, toc_active, Rc::clone(&toc_pick)).into_element()
        }))
}

/// Outline entries of a rendered Markdown body, with UTF-16 ranges into the
/// plain text `TextView` lays out so `TextViewApi::reveal_range` can reveal
/// the heading's block.
fn reader_toc_entries(body: &str) -> Vec<MdTocEntry> {
    let headings = crate::state::markdown::extract_headings(body);
    if headings.is_empty() {
        return Vec::new();
    }
    let document = TextView::parse(body.to_owned(), None, None);
    let plain = TextView::plain_text(document);
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(headings.len());
    for h in headings {
        let Some(rel) = plain.get(cursor..).and_then(|rest| rest.find(&h.title)) else {
            continue;
        };
        let start_byte = cursor + rel;
        let start = plain[..start_byte].encode_utf16().count() as u32;
        let end = start + h.title.encode_utf16().count() as u32;
        cursor = start_byte + h.title.len();
        out.push(MdTocEntry {
            level: h.level,
            title: h.title,
            target: start,
            target_end: end,
        });
    }
    out
}

/// Read-only Markdown reader powered by `nsh_base::text_view` (GFM, HTML, and native RaTeX math).
/// Displays optional leading YAML frontmatter in a crisp metadata card without mutating source bytes.
pub fn markdown_reader_pane(state: AppState, tab: TabItem) -> impl IntoElement {
    let tab_id_close = tab.id.clone();
    let raw = state
        .tab_content(&tab.id)
        .or_else(|| tab.content.clone())
        .unwrap_or_default();
    let (frontmatter, body) = crate::state::markdown::split_yaml_frontmatter(&raw);
    let fm_owned = frontmatter.map(str::to_owned);
    let body_owned = body.to_owned();

    // Outline entries with UTF-16 plain-text ranges for `TextViewApi::reveal_range`.
    let toc_entries: Vec<MdTocEntry> = reader_toc_entries(body);

    let pane_w = signal(0.0_f32);
    let toc_active = signal(None::<usize>);
    let tv_ref = component_ref::<TextView>();
    let toc_pick: Rc<dyn Fn(u32, u32)> = Rc::new(move |start, end| {
        if let Some(api) = tv_ref.api::<TextViewApi>() {
            api.reveal_range(TextViewRange::new(start, end));
        }
    });
    let toc_entries = Rc::new(toc_entries);

    view()
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .flex_row()
        .on_layout(move |b: &Bounds<Points>| {
            let w = b.size.width.0;
            if w > 4.0 && (w - pane_w.get_untracked()).abs() > 1.0 {
                pane_w.set(w);
            }
        })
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
            }
        })
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .items_center()
                        .child(
                            view()
                                .w_full()
                                .max_w(px(MD_CONTENT_MAX_W))
                                .px(px(28.0))
                                .py(px(24.0))
                                .flex_col()
                                .gap(px(14.0))
                                .when_some(fm_owned, |v, fm| {
                                    v.child(
                                        view()
                                            .rounded(px(8.0))
                                            .px(px(12.0))
                                            .py(px(9.0))
                                            .flex_col()
                                            .gap(px(4.0))
                                            .border_1()
                                            .border_color(move || {
                                                if state.appearance.get() == AppearanceMode::Dark {
                                                    white_a(0.09)
                                                } else {
                                                    slate_a(0.10)
                                                }
                                            })
                                            .bg(move || {
                                                if state.appearance.get() == AppearanceMode::Dark {
                                                    white_a(0.035)
                                                } else {
                                                    slate_a(0.035)
                                                }
                                            })
                                            .child(
                                                text(move || state.t("md.frontmatter"))
                                                    .text_size(move || px(state.ui_caption_px()))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(move || {
                                                        tok(state.appearance.get(), "primary")
                                                    }),
                                            )
                                            .child(
                                                text(fm)
                                                    .font_family(move || {
                                                        SharedString::from(state.editor_font_stack())
                                                    })
                                                    .text_size(move || px(state.ui_small_px()))
                                                    .text_color(move || {
                                                        tok(state.appearance.get(), "fg-secondary")
                                                    }),
                                            ),
                                    )
                                })
                                .child(
                                    nsh_base::text_view()
                                        .component_ref(&tv_ref)
                                        .markdown(Some(SharedString::from(body_owned)))
                                        .selectable(true)
                                        .w_full(),
                                ),
                        ),
                ),
        )
        .child(dynamic(move || {
            if pane_w.get() < MD_TOC_MIN_PANE_W {
                return view().into_element();
            }
            if toc_entries.is_empty() {
                return view().into_element();
            }
            md_toc_panel(
                state,
                (*toc_entries).clone(),
                toc_active,
                Rc::clone(&toc_pick),
            )
            .into_element()
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_outline_ranges_point_at_rendered_headings() {
        let md = "# 标题 A\n\n段落\n\n## **Bold** `code`\n\n正文\n\n### Third\n";
        let entries = reader_toc_entries(md);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].level, 1);
        assert_eq!(entries[0].title, "标题 A");
        assert_eq!(entries[1].title, "Bold code");
        assert_eq!(entries[2].title, "Third");
        let document = TextView::parse(md.to_owned(), None, None);
        let plain = TextView::plain_text(document);
        let units: Vec<u16> = plain.encode_utf16().collect();
        for e in &entries {
            let slice =
                String::from_utf16(&units[e.target as usize..e.target_end as usize]).unwrap();
            assert_eq!(slice, e.title);
        }
    }

    #[test]
    fn live_outline_collects_heading_positions() {
        let mut exts: Vec<_> = kit::starter_kit_extensions()
            .into_iter()
            .map(|(_, e)| e)
            .collect();
        exts.push(kit::table_kit());
        exts.push(kit::details_kit());
        let mgr = ExtensionManager::new(exts).expect("extensions");
        let schema = Arc::new(mgr.schema().clone());
        let doc = MarkdownFormat::new(MarkdownNames::default())
            .parse(&schema, "# One\n\ntext\n\n## Two\n")
            .unwrap();
        let mut got = Vec::new();
        doc.descendants(&mut |node, pos, _, _| {
            if node.ty().name() == "heading" {
                let level = node
                    .attrs()
                    .get("level")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1) as u8;
                got.push((level, node.text_content().trim().to_owned(), pos));
            }
            true
        });
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].0, got[0].1.as_str()), (1, "One"));
        assert_eq!((got[1].0, got[1].1.as_str()), (2, "Two"));
        assert!(got[0].2 < got[1].2);
    }
}

