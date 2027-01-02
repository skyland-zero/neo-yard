//! Chat transcript: iMessage-blue user bubbles, collapsible thinking pills,
//! tool call cards with diff stats and expandable output, and assistant text.

use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;
use nsh_core::{LayoutAnimation, LayoutTransition};

use crate::images::{
    MAX_IMAGES_PER_ROW, extract_image_paths_from_markdown, extract_image_paths_from_text,
    extract_image_paths_from_tool, format_image_meta, image_filename, thumbnail_display_size,
};
use crate::models::{
    AgentStatus, ChatItem, MobileTab, PanelMode, SessionDisplayMode, ToolStatus, TranscriptStatus,
};
use crate::state::{AppState, ImageThumbState, image_cache_key};
use crate::theme::{
    FONT_MONO, HOVER_MS, allow_box_shadows, motion_enabled, radius, rgba_u8, scaled_ms,
    spring_for, with_alpha,
};
use crate::ui::icons::{IconName, icon};
use crate::ui::status_indicator::{working_card_glow, working_shimmer_line};
use crate::ui::{CardRim, PillTone, action_pill, box_shadow, content_card, press_fx};

/// Continuous chat indicators only animate while the Chat pane is actually
/// visible (phone Agent tab or tablet split).
fn chat_indicator_visible(state: &AppState) -> impl Fn() -> bool + 'static {
    let st = state.clone();
    move || {
        st.panel_mode.get() == PanelMode::Chat
            && (st.active_tab.get() == MobileTab::Agent || window().width.0 >= 700.0)
    }
}

fn enter_animation(state: &AppState, en: View) -> View {
    let mode = state.motion_mode.get_untracked();
    if !motion_enabled(mode) {
        return en;
    }
    let shown = animated_value(0.0);
    let _ = shown.spring(1.0, spring_for(mode, "gentle"));
    en.bind_opacity(&shown)
        .bind_translate_y(&shown.interpolate(&[0.0, 1.0], &[8.0, 0.0]))
}

/// Spring-driven expand/collapse reveal shared by tool groups and thought
/// pills. Takes `initial` untracked so the enclosing list row `dynamic(...)`
/// never subscribes to the expansion map (which would destroy and recreate the
/// row on every toggle instead of animating it). Keeps the content mounted
/// through its collapse spring and triggers `animate_layout` on the exact frame
/// the body mounts or unmounts. Returns `progress` (`0.0` closed .. `1.0` open)
/// so the header chevron rotates smoothly in lockstep.
fn collapsible_reveal(
    state: &AppState,
    initial: bool,
    is_open: impl Fn() -> bool + 'static,
    render_body: impl Fn() -> View + 'static,
) -> (AnimatedValue, AnyElement) {
    let progress = animated_value(if initial { 1.0 } else { 0.0 });
    let mounted = signal(initial);
    {
        let st = state.clone();
        let p = progress.clone();
        let m = mounted;
        let seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
        let initialized = std::rc::Rc::new(std::cell::Cell::new(false));
        effect(move || {
            let open = is_open();
            if !initialized.replace(true) {
                return;
            }
            let mode = st.motion_mode.get_untracked();
            let anim = motion_enabled(mode);
            let g = seq.get().wrapping_add(1);
            seq.set(g);
            let seq_ref = seq.clone();
            let p_run = p.clone();
            let st_layout = st.clone();
            spawn(async move {
                if seq_ref.get() != g {
                    return;
                }
                if open {
                    let was = m.get_untracked();
                    if !was {
                        if anim && st_layout.runtime_available {
                            animate_layout(LayoutAnimation {
                                create: None,
                                update: Some(LayoutTransition::spring(spring_for(mode, "liquid"))),
                                delete: None,
                            });
                        }
                        m.set(true);
                    }
                    if anim {
                        if !was {
                            p_run.set(0.0);
                        }
                        let _ = p_run.spring(1.0, spring_for(mode, "liquid"));
                    } else {
                        p_run.set(1.0);
                    }
                } else if anim {
                    let _ = p_run.spring(0.0, spring_for(mode, "snappy"));
                    timer(std::time::Duration::from_millis(180)).await;
                    if seq_ref.get() == g {
                        if st_layout.runtime_available
                            && motion_enabled(st_layout.motion_mode.get_untracked())
                        {
                            animate_layout(LayoutAnimation {
                                create: None,
                                update: Some(LayoutTransition::spring(spring_for(
                                    st_layout.motion_mode.get_untracked(),
                                    "gentle",
                                ))),
                                delete: None,
                            });
                        }
                        m.set(false);
                    }
                } else {
                    p_run.set(0.0);
                    m.set(false);
                }
            });
        });
    }
    let progress_body = progress.clone();
    let body_el = dynamic(move || {
        if !mounted.get() {
            return None;
        }
        Some(
            view()
                .w(relative(1.0))
                .overflow_hidden()
                .bind_opacity(&progress_body)
                .bind_translate_y(&progress_body.interpolate(&[0.0, 1.0], &[-6.0, 0.0]))
                .bind_scale(&progress_body.interpolate(&[0.0, 1.0], &[0.98, 1.0]))
                .child(render_body()),
        )
    })
    .into_element();
    (progress, body_el)
}

fn wrap_enter(state: &AppState, en: View, animate: bool) -> View {
    if animate {
        enter_animation(state, en)
    } else {
        en
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolGroupKind {
    Read,
    Search,
    Bash,
    Other,
    EditWrite,
}

fn tool_group_kind(name: &str) -> ToolGroupKind {
    match name.trim().to_ascii_lowercase().as_str() {
        "read" | "read_file" | "view_file" => ToolGroupKind::Read,
        "search" | "grep" | "glob" | "search_web" | "find_files" => ToolGroupKind::Search,
        "bash" | "shell" | "run_command" | "exec" | "exec_command" => ToolGroupKind::Bash,
        "edit"
        | "edit_file"
        | "replace_file_content"
        | "apply_patch"
        | "write"
        | "write_file"
        | "write_to_file" => ToolGroupKind::EditWrite,
        _ => ToolGroupKind::Other,
    }
}

fn group_icon(kind: ToolGroupKind) -> IconName {
    match kind {
        ToolGroupKind::Read => IconName::Code,
        ToolGroupKind::Search => IconName::Search,
        ToolGroupKind::Bash => IconName::Terminal,
        ToolGroupKind::Other => IconName::More,
        ToolGroupKind::EditWrite => IconName::Pencil,
    }
}

fn split_path_parts(raw: &str) -> Vec<&str> {
    raw.split(['/', '\\'])
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .collect()
}

fn extract_tool_raw_path(name: &str, file_id: Option<&str>, summary: &str) -> Option<String> {
    if let Some(p) = file_id.map(str::trim).filter(|p| !p.is_empty()) {
        return Some(p.to_owned());
    }
    if !matches!(
        tool_group_kind(name),
        ToolGroupKind::Read | ToolGroupKind::EditWrite
    ) {
        return None;
    }
    let s = summary.trim();
    if s.is_empty() || s.contains('\n') {
        return None;
    }
    for tok in s.split_whitespace() {
        let cleaned = tok.trim_matches(|c: char| matches!(c, '\'' | '"' | '`' | ',' | ';' | '(' | ')'));
        if cleaned.contains('/') || cleaned.contains('\\') {
            return Some(cleaned.to_owned());
        }
    }
    if !s.contains(' ') {
        let cleaned = s.trim_matches(|c: char| matches!(c, '\'' | '"' | '`' | ',' | ';'));
        if cleaned.contains('.')
            && !cleaned.starts_with('.')
            && !cleaned.ends_with("...")
            && !cleaned.ends_with('…')
        {
            return Some(cleaned.to_owned());
        }
    }
    None
}

/// Builds shortest unambiguous path suffixes across `paths` (basename by
/// default, promoting parent directories only when distinct paths collide).
fn short_path_labels(paths: &[String]) -> Vec<String> {
    let parts: Vec<Vec<&str>> = paths.iter().map(|p| split_path_parts(p)).collect();
    let keys: Vec<String> = parts.iter().map(|p| p.join("/")).collect();
    let mut depths: Vec<usize> = parts.iter().map(|p| usize::from(!p.is_empty())).collect();

    let label_at = |i: usize, depths: &[usize]| -> String {
        let ps = &parts[i];
        if ps.is_empty() {
            paths[i].trim().to_owned()
        } else {
            let d = depths[i].min(ps.len()).max(1);
            ps[ps.len() - d..].join("/")
        }
    };

    for _ in 0..16 {
        let labels: Vec<String> = (0..paths.len()).map(|i| label_at(i, &depths)).collect();
        let mut changed = false;
        let mut bump = vec![false; paths.len()];
        for i in 0..paths.len() {
            for j in (i + 1)..paths.len() {
                if keys[i] != keys[j] && labels[i] == labels[j] {
                    if depths[i] < parts[i].len() {
                        bump[i] = true;
                    }
                    if depths[j] < parts[j].len() {
                        bump[j] = true;
                    }
                }
            }
        }
        for i in 0..paths.len() {
            if bump[i] {
                depths[i] += 1;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    (0..paths.len()).map(|i| label_at(i, &depths)).collect()
}

fn single_line_summary(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .to_owned()
}

fn tool_display_target(name: &str, file_id: Option<&str>, summary: &str) -> String {
    if let Some(raw) = extract_tool_raw_path(name, file_id, summary) {
        let parts = split_path_parts(&raw);
        if let Some(base) = parts.last() {
            return (*base).to_owned();
        }
    }
    let line = single_line_summary(summary);
    if line.is_empty() {
        name.trim().to_owned()
    } else {
        line
    }
}

fn resolve_item_display_labels(kind: ToolGroupKind, items: &[ChatItem]) -> Vec<String> {
    let raw_paths: Vec<Option<String>> = items
        .iter()
        .map(|item| match item {
            ChatItem::Tool {
                name,
                summary,
                file_id,
                ..
            } if matches!(
                kind,
                ToolGroupKind::Read | ToolGroupKind::EditWrite | ToolGroupKind::Other
            ) =>
            {
                extract_tool_raw_path(name, file_id.as_deref(), summary)
            }
            _ => None,
        })
        .collect();
    let path_indices: Vec<usize> = raw_paths
        .iter()
        .enumerate()
        .filter_map(|(idx, p)| p.as_ref().map(|_| idx))
        .collect();
    let path_values: Vec<String> = path_indices
        .iter()
        .filter_map(|&idx| raw_paths[idx].clone())
        .collect();
    let disambiguated = short_path_labels(&path_values);
    let mut out: Vec<String> = items
        .iter()
        .map(|item| match item {
            ChatItem::Tool { name, summary, .. } => {
                let line = single_line_summary(summary);
                if line.is_empty() {
                    name.trim().to_owned()
                } else {
                    line
                }
            }
            ChatItem::Thought { duration, .. } => {
                let dur = duration.trim();
                if dur.is_empty() || dur == "—" {
                    "思考".to_owned()
                } else {
                    format!("思考 · {dur}")
                }
            }
            _ => String::new(),
        })
        .collect();
    for (slot, &idx) in path_indices.iter().enumerate() {
        out[idx] = disambiguated[slot].clone();
    }
    out
}

fn format_minimal_summary(items: &[ChatItem]) -> String {
    let mut read = 0usize;
    let mut search = 0usize;
    let mut edit = 0usize;
    let mut bash = 0usize;
    let mut other = 0usize;
    let mut thought = 0usize;
    let mut add = 0u32;
    let mut del = 0u32;
    for item in items {
        match item {
            ChatItem::Thought { .. } => thought += 1,
            ChatItem::Tool {
                name, diff_stats, ..
            } => {
                match tool_group_kind(name) {
                    ToolGroupKind::Read => read += 1,
                    ToolGroupKind::Search => search += 1,
                    ToolGroupKind::EditWrite => edit += 1,
                    ToolGroupKind::Bash => bash += 1,
                    _ => other += 1,
                }
                if let Some((a, d)) = diff_stats {
                    add = add.saturating_add(*a);
                    del = del.saturating_add(*d);
                }
            }
            _ => other += 1,
        }
    }
    let mut parts: Vec<String> = Vec::new();
    if read > 0 {
        parts.push(format!("读 {read}"));
    }
    if search > 0 {
        parts.push(format!("搜 {search}"));
    }
    if edit > 0 {
        parts.push(format!("改 {edit}"));
    }
    if bash > 0 {
        parts.push(format!("命令 {bash}"));
    }
    if other > 0 {
        parts.push(format!("其他 {other}"));
    }
    if parts.is_empty() && thought > 0 {
        parts.push(format!("思考 {thought}"));
    }
    if parts.is_empty() {
        return format!("已执行 {} 个步骤", items.len());
    }
    let mut summary = parts.join(" · ");
    if add > 0 || del > 0 {
        summary.push_str(&format!("  +{add} -{del}"));
    }
    summary
}

/// Empty assistant messages (tool-call-only messages in some transcripts)
/// render nothing and act as transparent bridges: they neither break a
/// consecutive same-kind tool run nor separate tool rows.
fn is_transparent_chat_item(item: &ChatItem) -> bool {
    match item {
        ChatItem::Assistant { text, .. } => text.trim().is_empty(),
        _ => false,
    }
}

fn group_key_tag(kind: ToolGroupKind) -> &'static str {
    match kind {
        ToolGroupKind::Read => "read",
        ToolGroupKind::Search => "search",
        ToolGroupKind::Bash => "bash",
        ToolGroupKind::Other => "other",
        ToolGroupKind::EditWrite => "edit",
    }
}

fn normalize_path_key(raw: &str) -> String {
    split_path_parts(raw).join("/")
}

/// Merge key for consecutive edits/writes to the same file. Status is not
/// part of the key so a Running edit that finishes/fails stays in the same
/// row instead of splitting after completion.
fn edit_merge_key(item: &ChatItem) -> Option<String> {
    let ChatItem::Tool {
        name,
        summary,
        file_id,
        ..
    } = item
    else {
        return None;
    };
    if tool_group_kind(name) != ToolGroupKind::EditWrite {
        return None;
    }
    if let Some(raw) = extract_tool_raw_path(name, file_id.as_deref(), summary) {
        Some(normalize_path_key(&raw))
    } else {
        let s = single_line_summary(summary);
        (!s.is_empty()).then_some(s)
    }
}

fn add_diff_stats(a: Option<(u32, u32)>, b: Option<(u32, u32)>) -> Option<(u32, u32)> {
    match (a, b) {
        (Some((a1, d1)), Some((a2, d2))) => Some((a1.saturating_add(a2), d1.saturating_add(d2))),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

/// agy-style merged read header parts: whether any read is still Running and
/// the unique basename list (first three inline, `等 N 个文件` for the rest).
fn agy_read_parts(items: &[ChatItem]) -> (bool, bool, String) {
    let running = items.iter().any(|item| {
        matches!(
            item,
            ChatItem::Tool {
                status: ToolStatus::Running,
                ..
            }
        )
    });
    let any_error = items.iter().any(|item| {
        matches!(
            item,
            ChatItem::Tool {
                status: ToolStatus::Error,
                ..
            }
        )
    });
    let mut names: Vec<String> = Vec::new();
    for item in items {
        if let ChatItem::Tool {
            name,
            summary,
            file_id,
            ..
        } = item
        {
            let target = tool_display_target(name, file_id.as_deref(), summary);
            if !target.is_empty() && !names.iter().any(|existing| existing == &target) {
                names.push(target);
            }
        }
    }
    if names.is_empty() {
        return (running, any_error, String::new());
    }
    let total = names.len();
    let shown = names.into_iter().take(3).collect::<Vec<_>>().join(", ");
    let target = if total > 3 {
        format!("{shown} 等 {total} 个文件")
    } else {
        shown
    };
    (running, any_error, target)
}

fn format_agy_read_summary(items: &[ChatItem]) -> String {
    let (running, any_error, target) = agy_read_parts(items);
    let total = items.len();
    let error_count = items
        .iter()
        .filter(|item| {
            matches!(
                item,
                ChatItem::Tool {
                    status: ToolStatus::Error,
                    ..
                }
            )
        })
        .count();
    let verb = if running {
        "正在读取"
    } else if any_error && error_count == total {
        "读取失败"
    } else {
        "已读取"
    };
    let mut label = if target.is_empty() {
        verb.to_owned()
    } else {
        format!("{verb} {target}")
    };
    if any_error && !running && error_count < total {
        label.push_str(&format!(" · {error_count} 失败"));
    }
    label
}

fn is_error_system_note(text: &str) -> bool {
    let lower = text.to_lowercase();
    text.contains("失败") || text.contains("错误") || lower.contains("error")
}

#[derive(Clone, PartialEq)]
enum ChatRow {
    Item(ChatItem),
    MinimalGroup {
        key: String,
        items: Vec<ChatItem>,
    },
    /// Contiguous same-kind tools rendered as one stable group row from the
    /// first Running frame: Read runs use the compact capsule; other kinds use
    /// one card with compact rows. Key = `<kind>:<first_item_id>`.
    ToolGroup {
        key: String,
        kind: ToolGroupKind,
        items: Vec<ChatItem>,
    },
}

impl ChatRow {
    fn key(&self) -> String {
        match self {
            Self::Item(item) => item.id().to_owned(),
            Self::MinimalGroup { key, .. } | Self::ToolGroup { key, .. } => key.clone(),
        }
    }

    /// Underlying `ChatItem` ids represented by this row so a streaming row
    /// whose membership grows does not replay a fresh entrance bounce.
    fn member_ids(&self) -> Vec<String> {
        match self {
            Self::Item(item) => vec![item.id().to_owned()],
            Self::MinimalGroup { items, .. } | Self::ToolGroup { items, .. } => {
                items.iter().map(|i| i.id().to_owned()).collect()
            }
        }
    }
}

fn flush_minimal_group(pending: &mut Vec<ChatItem>, out: &mut Vec<ChatRow>) {
    if pending.is_empty() {
        return;
    }
    let key = format!("steps:{}", pending[0].id());
    let items = std::mem::take(pending);
    out.push(ChatRow::MinimalGroup { key, items });
}

fn flush_tool_group(
    kind: &mut Option<ToolGroupKind>,
    items: &mut Vec<ChatItem>,
    out: &mut Vec<ChatRow>,
) {
    let Some(current_kind) = kind.take() else {
        return;
    };
    if items.is_empty() {
        return;
    }
    let drained = std::mem::take(items);
    let key = format!("{}:{}", group_key_tag(current_kind), drained[0].id());
    out.push(ChatRow::ToolGroup {
        key,
        kind: current_kind,
        items: drained,
    });
}

fn build_chat_rows(items: Vec<ChatItem>, mode: SessionDisplayMode) -> Vec<ChatRow> {
    if mode == SessionDisplayMode::Detailed {
        return items.into_iter().map(ChatRow::Item).collect();
    }
    let mut out = Vec::new();
    let mut pending: Vec<ChatItem> = Vec::new();
    if mode == SessionDisplayMode::Minimal {
        for item in items {
            match &item {
                ChatItem::Thought { .. } => pending.push(item),
                ChatItem::Tool { status, .. } if *status != ToolStatus::Error => {
                    pending.push(item)
                }
                ChatItem::Tool { .. } => {
                    flush_minimal_group(&mut pending, &mut out);
                    out.push(ChatRow::Item(item));
                }
                ChatItem::SystemNote { text, .. } if is_error_system_note(text) => {
                    flush_minimal_group(&mut pending, &mut out);
                    out.push(ChatRow::Item(item));
                }
                // Drop non-error SystemNote and RawFallback completely so no
                // blank list slots or extra row gaps remain.
                ChatItem::SystemNote { .. } | ChatItem::RawFallback { .. } => {}
                _ => {
                    flush_minimal_group(&mut pending, &mut out);
                    out.push(ChatRow::Item(item));
                }
            }
        }
        flush_minimal_group(&mut pending, &mut out);
        return out;
    }

    // Balanced: contiguous same-kind tools form one stable ToolGroup from the
    // first Running frame (no status-based folding, no bucket reordering).
    // Only consecutive runs merge; any different kind, message or thought
    // flushes the current group. Empty assistant messages are transparent.
    let mut group_kind: Option<ToolGroupKind> = None;
    let mut group_items: Vec<ChatItem> = Vec::new();
    for item in items {
        if is_transparent_chat_item(&item) {
            continue;
        }
        if let ChatItem::Tool { name, .. } = &item {
            let kind = tool_group_kind(name);
            if group_kind == Some(kind) {
                group_items.push(item);
            } else {
                flush_tool_group(&mut group_kind, &mut group_items, &mut out);
                group_kind = Some(kind);
                group_items.push(item);
            }
            continue;
        }
        flush_tool_group(&mut group_kind, &mut group_items, &mut out);
        out.push(ChatRow::Item(item));
    }
    flush_tool_group(&mut group_kind, &mut group_items, &mut out);
    out
}

fn output_preview(text: &str, max_lines: usize) -> String {
    let mut lines: Vec<&str> = text.lines().collect();
    let truncated = lines.len() > max_lines;
    lines.truncate(max_lines);
    let mut out = lines.join("\n");
    if truncated {
        out.push_str("\n…");
    }
    out
}

fn output_preview_tail(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max_lines {
        return lines.join("\n");
    }
    let start = lines.len() - max_lines;
    format!("…\n{}", lines[start..].join("\n"))
}

fn open_tool_detail(state: &AppState, item: &ChatItem) {
    if let ChatItem::Tool {
        id,
        name,
        summary,
        output,
        status,
        diff_stats,
        file_id,
        diff,
    } = item
    {
        let prefer_diff = file_id.is_some()
            || diff.as_deref().is_some_and(|d| !d.trim().is_empty())
            || diff_stats.is_some();
        state.open_detail_tool(
            id.clone(),
            name.clone(),
            summary.clone(),
            output.clone().unwrap_or_default(),
            *status,
            *diff_stats,
            file_id.clone(),
            diff.clone(),
            prefer_diff,
        );
    }
}

fn compact_group_pill_row(
    state: &AppState,
    kind: Option<ToolGroupKind>,
    label: String,
    expand_progress: Option<&AnimatedValue>,
    running: bool,
    error: bool,
    on_press: impl Fn() + 'static,
) -> View {
    let st_style = state.clone();
    let st_icon = state.clone();
    let st_text = state.clone();
    let st_chevron = state.clone();
    let st_motion = state.clone();
    let lead_icon = kind.map(group_icon).unwrap_or(IconName::More);
    let chevron_icon = icon(IconName::ChevronRight, 11.5, move || {
        st_chevron.palette.get().fg_dim
    });
    let chevron: AnyElement = if let Some(progress) = expand_progress {
        view()
            .items_center()
            .justify_center()
            .bind_rotate(&progress.interpolate(&[0.0, 1.0], &[0.0, 90.0]))
            .child(chevron_icon)
            .into_element()
    } else {
        chevron_icon.into_element()
    };
    view()
        .role(AccessibilityRole::Button)
        .label(label.clone())
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(10.0))
        .h(px(28.0))
        .max_w(relative(1.0))
        .rounded_full()
        .border_1()
        .on_press(on_press)
        .style_with(move |s| {
            let p = st_style.palette.get();
            let bg = if error {
                with_alpha(p.error, 0.08)
            } else if running {
                with_alpha(p.working, 0.08)
            } else if p.dark {
                rgba_u8(255, 255, 255, 0.04)
            } else {
                rgba_u8(15, 23, 42, 0.035)
            };
            let border = if error {
                with_alpha(p.error, 0.38)
            } else if running {
                with_alpha(p.working, 0.32)
            } else {
                p.separator
            };
            s.bg(bg).border_color(border)
        })
        .transition()
        .duration(move || scaled_ms(st_motion.motion_mode.get(), HOVER_MS))
        .ease_bezier(0.22, 1.0, 0.36, 1.0)
        .active(|s| s.scale(0.97))
        .child(icon(lead_icon, 11.5, move || {
            let p = st_icon.palette.get();
            if error {
                p.error
            } else if running {
                p.working
            } else {
                p.fg_muted
            }
        }))
        .child(
            text(label)
                .text_size(px(11.5))
                .line_height(px(15.0))
                .number_of_lines(1)
                .flex_shrink_1()
                .min_w(px(0.0))
                .text_color(move || {
                    let p = st_text.palette.get();
                    if error {
                        p.error
                    } else {
                        p.fg_secondary
                    }
                }),
        )
        .child(chevron)
}

fn compact_expanded_items(
    state: &AppState,
    kind: Option<ToolGroupKind>,
    items: &[ChatItem],
) -> View {
    let labels = resolve_item_display_labels(kind.unwrap_or(ToolGroupKind::Other), items);
    let mut col = view()
        .w(relative(1.0))
        .pl(px(10.0))
        .gap(px(4.0));
    for (idx, item) in items.iter().enumerate() {
        match item {
            ChatItem::Thought {
                text: thought_text,
                duration,
                ..
            } => {
                let st_bg = state.clone();
                let st_meta = state.clone();
                let st_body = state.clone();
                let dur = duration.trim().to_owned();
                let mut inner = view().flex_col().gap(px(3.0));
                if !dur.is_empty() && dur != "—" {
                    inner = inner.child(
                        text(format!("思考 · {dur}"))
                            .font_family(FONT_MONO)
                            .text_size(px(10.0))
                            .text_color(move || st_meta.palette.get().fg_dim),
                    );
                }
                inner = inner.child(
                    text(thought_text.clone())
                        .text_size(px(11.5))
                        .line_height(px(17.0))
                        .text_color(move || st_body.palette.get().fg_muted),
                );
                col = col.child(
                    view()
                        .w(relative(1.0))
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(radius::FIELD))
                        .border_1()
                        .style_with(move |s| {
                            let p = st_bg.palette.get();
                            s.bg(p.field_bg).border_color(p.separator)
                        })
                        .child(inner),
                );
            }
            ChatItem::Tool {
                name,
                summary,
                status,
                diff_stats,
                ..
            } => {
                let st_press = state.clone();
                let st_row_bg = state.clone();
                let st_ico = state.clone();
                let st_lbl = state.clone();
                let st_add = state.clone();
                let st_del = state.clone();
                let st_chev = state.clone();
                let item_owned = item.clone();
                let item_kind = tool_group_kind(name);
                let target = labels
                    .get(idx)
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .unwrap_or_else(|| tool_display_target(name, None, summary));
                let status = *status;
                let mut row = view()
                    .role(AccessibilityRole::Button)
                    .label(target.clone())
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(px(radius::KEYCAP))
                    .border_1()
                    .on_press(move || open_tool_detail(&st_press, &item_owned))
                    .style_with(move |s| {
                        let p = st_row_bg.palette.get();
                        let bg = if p.dark {
                            rgba_u8(255, 255, 255, 0.035)
                        } else {
                            rgba_u8(15, 23, 42, 0.03)
                        };
                        s.bg(bg).border_color(p.separator)
                    })
                    .child(icon(group_icon(item_kind), 11.5, move || {
                        let p = st_ico.palette.get();
                        if status == ToolStatus::Error {
                            p.error
                        } else if item_kind == ToolGroupKind::EditWrite {
                            p.blocked
                        } else if item_kind == ToolGroupKind::Bash {
                            p.done
                        } else {
                            p.fg_muted
                        }
                    }))
                    .child(
                        text(target)
                            .font_family(FONT_MONO)
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(11.5))
                            .number_of_lines(1)
                            .text_color(move || {
                                let p = st_lbl.palette.get();
                                if status == ToolStatus::Error {
                                    p.error
                                } else {
                                    p.fg_secondary
                                }
                            }),
                    );
                if let Some((add, del)) = *diff_stats {
                    row = row
                        .child(
                            text(format!("+{add}"))
                                .font_family(FONT_MONO)
                                .text_size(px(10.5))
                                .text_color(move || st_add.palette.get().git_add),
                        )
                        .child(
                            text(format!("-{del}"))
                                .font_family(FONT_MONO)
                                .text_size(px(10.5))
                                .text_color(move || st_del.palette.get().git_del),
                        );
                }
                row = row.child(icon(IconName::ChevronRight, 11.5, move || {
                    st_chev.palette.get().fg_dim
                }));
                col = col.child(row);
            }
            _ => {}
        }
    }
    col
}

fn minimal_group_block(
    state: &AppState,
    key: &str,
    items: &[ChatItem],
    animate: bool,
) -> View {
    let st_press = state.clone();
    let st_open = state.clone();
    let st_body = state.clone();
    let key_toggle = key.to_owned();
    let key_open = key.to_owned();
    let items_body = items.to_vec();
    let label = format_minimal_summary(items);
    let initial_open = state.minimal_group_is_open_untracked(key);
    let (progress, body) = collapsible_reveal(
        state,
        initial_open,
        move || st_open.minimal_group_is_open(&key_open),
        move || view().pt(px(6.0)).child(compact_expanded_items(&st_body, None, &items_body)),
    );
    let header = compact_group_pill_row(
        state,
        None,
        label,
        Some(&progress),
        false,
        false,
        move || st_press.toggle_minimal_group(&key_toggle),
    );
    let col = view()
        .w(relative(1.0))
        .items_start()
        .child(header)
        .child(body);
    wrap_enter(state, col, animate)
}

struct ToolGroupRow {
    item: ChatItem,
    count: usize,
    diff_stats: Option<(u32, u32)>,
}

/// Builds the rows inside a same-kind tool group card. Non-edit tools stay
/// one row per call; consecutive Edit/Write calls to the same file merge into
/// one row (`×N`, summed diff) from Running onward.
fn build_tool_group_rows(kind: ToolGroupKind, items: &[ChatItem]) -> Vec<ToolGroupRow> {
    let mut rows: Vec<ToolGroupRow> = Vec::new();
    for item in items {
        let diff_stats = match item {
            ChatItem::Tool { diff_stats, .. } => *diff_stats,
            _ => None,
        };
        if kind == ToolGroupKind::EditWrite {
            let incoming_key = edit_merge_key(item);
            if let Some(last) = rows.last_mut()
                && incoming_key.is_some()
                && edit_merge_key(&last.item) == incoming_key
            {
                let total = add_diff_stats(last.diff_stats, diff_stats);
                last.count += 1;
                last.diff_stats = total;
                if let (
                    ChatItem::Tool {
                        status: prev_status,
                        output: prev_out,
                        diff_stats: prev_diff,
                        diff: prev_raw_diff,
                        ..
                    },
                    ChatItem::Tool {
                        status: new_status,
                        output: new_out,
                        diff: new_raw_diff,
                        ..
                    },
                ) = (&mut last.item, item)
                {
                    *prev_status = *new_status;
                    if new_out.as_deref().is_some_and(|s| !s.trim().is_empty()) {
                        *prev_out = new_out.clone();
                    }
                    if let Some(nd) = new_raw_diff
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        *prev_raw_diff = Some(match prev_raw_diff.as_deref() {
                            Some(pd) if !pd.trim().is_empty() && pd != nd => {
                                format!("{pd}\n{nd}")
                            }
                            _ => nd.to_owned(),
                        });
                    }
                    *prev_diff = total;
                }
                continue;
            }
        }
        rows.push(ToolGroupRow {
            item: item.clone(),
            count: 1,
            diff_stats,
        });
    }
    rows
}

/// One compact row inside a same-kind tool card: the previous Balanced tool
/// card header (dot + tool name + summary + diff pill + status icon + chevron)
/// without the outer card padding, so a single-row group looks like the old
/// single-line tool card and additional same-kind calls append below it.
fn tool_group_card_row(state: &AppState, row: &ToolGroupRow) -> View {
    let ChatItem::Tool {
        name,
        summary,
        status,
        file_id,
        ..
    } = &row.item
    else {
        return view();
    };
    let status = *status;
    let name_owned = name.clone();
    let summary_owned = summary.clone();
    let display_summary = if matches!(
        tool_group_kind(name),
        ToolGroupKind::Read | ToolGroupKind::EditWrite
    ) {
        tool_display_target(name, file_id.as_deref(), summary)
    } else {
        summary_owned
    };
    let st_summary = state.clone();
    let dot_bg = {
        let st = state.clone();
        let tool_name = name_owned.clone();
        move || {
            let p = st.palette.get();
            match tool_name.as_str() {
                "Edit" => p.blocked,
                "Bash" => p.done,
                _ => p.primary,
            }
        }
    };
    let dot_fg = {
        let st = state.clone();
        let tool_name = name_owned.clone();
        move || {
            let p = st.palette.get();
            match tool_name.as_str() {
                "Edit" => p.blocked,
                "Bash" => p.done,
                _ => p.primary,
            }
        }
    };
    let st_diff_bg = state.clone();
    let st_diff_add = state.clone();
    let st_diff_del = state.clone();
    let st_status = state.clone();
    let st_chevron = state.clone();
    let st_motion = state.clone();
    let mut right: Vec<AnyElement> = Vec::new();
    if row.count > 1 {
        let st_count = state.clone();
        right.push(
            text(format!("×{}", row.count))
                .font_family(FONT_MONO)
                .text_size(px(10.5))
                .text_color(move || st_count.palette.get().fg_muted)
                .into_element(),
        );
    }
    if let Some((add, del)) = row.diff_stats {
        right.push(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .px(px(8.0))
                .h(px(20.0))
                .rounded_full()
                .border_1()
                .style_with(move |s| {
                    let p = st_diff_bg.palette.get();
                    s.bg(with_alpha(p.done, 0.16))
                        .border_color(with_alpha(p.done, 0.36))
                })
                .child(
                    text(format!("+{add}"))
                        .font_family(FONT_MONO)
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(10.5))
                        .text_color(move || st_diff_add.palette.get().git_add),
                )
                .child(
                    text(format!("-{del}"))
                        .font_family(FONT_MONO)
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(10.5))
                        .text_color(move || st_diff_del.palette.get().git_del),
                )
                .into_element(),
        );
    }
    if status != ToolStatus::Running {
        right.push(
            icon(
                match status {
                    ToolStatus::Error => IconName::Alert,
                    _ => IconName::Check,
                },
                13.0,
                move || {
                    let p = st_status.palette.get();
                    match status {
                        ToolStatus::Error => p.error,
                        _ => p.done,
                    }
                },
            )
            .into_element(),
        );
    }
    right.push(
        icon(IconName::ChevronRight, 14.0, move || {
            st_chevron.palette.get().fg_dim
        })
        .into_element(),
    );

    let st_open = state.clone();
    let item_owned = row.item.clone();
    view()
        .role(AccessibilityRole::Button)
        .label(display_summary.clone())
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .h(px(36.0))
        .px(px(14.0))
        .w(relative(1.0))
        .on_press(move || open_tool_detail(&st_open, &item_owned))
        .transition()
        .duration(move || scaled_ms(st_motion.motion_mode.get(), HOVER_MS))
        .ease_bezier(0.22, 1.0, 0.36, 1.0)
        .active(|s| s.opacity(0.72))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .flex_1()
                .min_w(px(0.0))
                .child(
                    view()
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(dot_bg),
                )
                .child(
                    text(name_owned)
                        .font_family(FONT_MONO)
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex_shrink_0()
                        .text_size(px(12.0))
                        .text_color(dot_fg),
                )
                .child(
                    text(display_summary)
                        .font_family(FONT_MONO)
                        .flex_1()
                        .min_w(px(0.0))
                        .number_of_lines(1)
                        .text_size(px(12.0))
                        .text_color(move || st_summary.palette.get().fg_secondary),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .children(right),
        )
}

fn tool_group_card_block(
    state: &AppState,
    kind: ToolGroupKind,
    items: &[ChatItem],
    animate: bool,
) -> View {
    let rows = build_tool_group_rows(kind, items);
    let any_running = rows.iter().any(|row| {
        matches!(
            &row.item,
            ChatItem::Tool {
                status: ToolStatus::Running,
                ..
            }
        )
    });
    let mut col = view().flex_col().w(relative(1.0));
    for (idx, row) in rows.iter().enumerate() {
        if idx > 0 {
            let st_sep = state.clone();
            col = col.child(
                view()
                    .w(relative(1.0))
                    .h(px(1.0))
                    .mx(px(14.0))
                    .bg(move || st_sep.palette.get().separator),
            );
        }
        col = col.child(tool_group_card_row(state, row));
    }
    let mut card = content_card(
        state,
        if any_running {
            CardRim::Working
        } else {
            CardRim::Default
        },
        col,
    )
    .w(relative(1.0));
    if any_running {
        card = card
            .relative()
            .child(working_card_glow(state, chat_indicator_visible(state)))
            .child(working_shimmer_line(state, chat_indicator_visible(state)));
    }
    wrap_enter(state, card, animate)
}

fn read_group_block(
    state: &AppState,
    key: &str,
    items: &[ChatItem],
    animate: bool,
) -> View {
    let (running, any_error, _) = agy_read_parts(items);
    let label = format_agy_read_summary(items);
    if items.len() == 1 {
        let st_open = state.clone();
        let single = items[0].clone();
        let pill = compact_group_pill_row(
            state,
            Some(ToolGroupKind::Read),
            label,
            None,
            running,
            any_error,
            move || open_tool_detail(&st_open, &single),
        );
        return wrap_enter(
            state,
            view().w(relative(1.0)).items_start().child(pill),
            animate,
        );
    }
    let st_press = state.clone();
    let st_open = state.clone();
    let st_body = state.clone();
    let key_toggle = key.to_owned();
    let key_open = key.to_owned();
    let items_body = items.to_vec();
    let initial_open = state.minimal_group_is_open_untracked(key);
    let (progress, body) = collapsible_reveal(
        state,
        initial_open,
        move || st_open.minimal_group_is_open(&key_open),
        move || {
            view()
                .pt(px(6.0))
                .child(compact_expanded_items(
                    &st_body,
                    Some(ToolGroupKind::Read),
                    &items_body,
                ))
        },
    );
    let header = compact_group_pill_row(
        state,
        Some(ToolGroupKind::Read),
        label,
        Some(&progress),
        running,
        any_error,
        move || st_press.toggle_minimal_group(&key_toggle),
    );
    let col = view()
        .w(relative(1.0))
        .items_start()
        .child(header)
        .child(body);
    wrap_enter(state, col, animate)
}

fn chat_block(
    state: &AppState,
    item: &ChatItem,
    animate: bool,
    mode: SessionDisplayMode,
    latest_thought_id: Option<&str>,
) -> View {
    match item {
        ChatItem::User {
            text: user_text,
            time,
            ..
        } => {
            let minimal = mode == SessionDisplayMode::Minimal;
            let st_bubble = state.clone();
            let mut bubble = view()
                .max_w(relative(if minimal { 0.88 } else { 0.84 }))
                .rounded(px(if minimal { 18.0 } else { 20.0 }))
                .rounded_br(px(6.0))
                .px(px(if minimal { 12.0 } else { 14.0 }))
                .py(px(if minimal { 8.0 } else { 10.0 }))
                .gap(px(4.0))
                .style_with(move |s| {
                    let p = st_bubble.palette.get();
                    let shadow = if p.dark || !allow_box_shadows() {
                        Vec::new()
                    } else {
                        vec![box_shadow(
                            0.0,
                            2.0,
                            8.0,
                            0.0,
                            with_alpha(p.primary, 0.20),
                            false,
                        )]
                    };
                    s.bg(p.primary).shadow(shadow)
                })
                .child(
                    text(user_text.clone())
                        .text_size(px(14.0))
                        .line_height(px(20.0))
                        .text_color(rgba_u8(255, 255, 255, 1.0)),
                );
            if !minimal {
                bubble = bubble.child(
                    text(time.clone())
                        .font_family(FONT_MONO)
                        .self_end()
                        .text_size(px(10.0))
                        .text_color(rgba_u8(255, 255, 255, 0.76)),
                );
            }
            wrap_enter(
                state,
                view().w(relative(1.0)).items_end().child(bubble),
                animate,
            )
        }
        ChatItem::Thought {
            id,
            text: thought_text,
            duration,
        } => {
            let id_owned = id.clone();
            let default_open = mode == SessionDisplayMode::Detailed
                && latest_thought_id == Some(id_owned.as_str());
            let st_pill = state.clone();
            let st_press = state.clone();
            let st_text_color = state.clone();
            let st_arrow_char = state.clone();
            let st_arrow_color = state.clone();
            let st_motion = state.clone();

            let open_styles = {
                let id = id_owned.clone();
                let st = state.clone();
                move || st.thought_is_open(&id, default_open)
            };
            let open_body = {
                let id = id_owned.clone();
                let st = state.clone();
                move || st.thought_is_open(&id, default_open)
            };

            let thought_text_owned = thought_text.clone();
            let st_thought_card = state.clone();
            let st_thought_text = state.clone();
            let initial_open = state.thought_is_open_untracked(&id_owned, default_open);
            let (progress, thought_body) = collapsible_reveal(
                state,
                initial_open,
                open_body,
                move || {
                    let st_card = st_thought_card.clone();
                    let st_text = st_thought_text.clone();
                    let body_text = thought_text_owned.clone();
                    view().pt(px(6.0)).w(relative(1.0)).child(
                        content_card(
                            &st_card,
                            CardRim::Default,
                            text(body_text)
                                .text_size(px(12.0))
                                .line_height(px(18.0))
                                .text_color(move || st_text.palette.get().fg_muted),
                        )
                        .px(px(12.0))
                        .py(px(8.0))
                        .w(relative(1.0)),
                    )
                },
            );

            let pill = view()
                .role(AccessibilityRole::Button)
                .label("思考过程")
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px(px(12.0))
                .h(px(28.0))
                .rounded_full()
                .border_1()
                .on_press(move || st_press.toggle_thought(&id_owned, default_open))
                .style_with(move |s| {
                    let p = st_pill.palette.get();
                    let open = open_styles();
                    let border = if open {
                        with_alpha(p.primary, 0.35)
                    } else {
                        p.separator
                    };
                    s.bg(p.solid_card).border_color(border)
                })
                .transition()
                .duration(move || scaled_ms(st_motion.motion_mode.get(), HOVER_MS))
                .ease_bezier(0.22, 1.0, 0.36, 1.0)
                .active(|s| s.scale(0.96))
                .child(
                    view()
                        .items_center()
                        .justify_center()
                        .bind_rotate(&progress.interpolate(&[0.0, 1.0], &[0.0, 90.0]))
                        .child(icon(IconName::ChevronRight, 12.5, move || {
                            st_arrow_char.palette.get().fg_muted
                        })),
                )
                .child(
                    text(if duration.is_empty() || duration == "—" {
                        "思考过程".to_owned()
                    } else {
                        format!("思考过程 · {duration}")
                    })
                    .text_size(px(12.0))
                    .text_color(move || st_text_color.palette.get().fg_secondary),
                );

            let _ = (st_arrow_color, st_text_color);
            wrap_enter(
                state,
                view()
                    .w(relative(1.0))
                    .items_start()
                    .child(pill)
                    .child(thought_body),
                animate,
            )
        }
        ChatItem::Tool {
            id,
            name,
            summary,
            output,
            status,
            diff_stats,
            file_id,
            diff,
        } => {
            let minimal = mode == SessionDisplayMode::Minimal;
            let detailed = mode == SessionDisplayMode::Detailed;
            let id_owned = id.clone();
            let diff_stats = *diff_stats;
            let status = *status;
            let output_str = output.clone().unwrap_or_default();
            let diff_owned = diff.clone();
            let name_owned: String = name.to_owned();
            let summary_owned: String = summary.to_owned();
            let display_summary = if matches!(
                tool_group_kind(&name_owned),
                ToolGroupKind::Read | ToolGroupKind::EditWrite
            ) {
                tool_display_target(&name_owned, file_id.as_deref(), &summary_owned)
            } else {
                summary_owned.clone()
            };

            if minimal {
                if status != ToolStatus::Error {
                    return view();
                }
                let st_open_err = state.clone();
                let st_err_icon = state.clone();
                let st_err_name = state.clone();
                let st_err_sum = state.clone();
                let st_err_chev = state.clone();
                let file_id_owned = file_id.clone();
                let err_card = content_card(
                    state,
                    CardRim::Blocked,
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(icon(IconName::Alert, 12.5, move || {
                            st_err_icon.palette.get().error
                        }))
                        .child(
                            text(format!("{name_owned} 失败"))
                                .font_family(FONT_MONO)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(11.5))
                                .text_color(move || st_err_name.palette.get().error),
                        )
                        .child(
                            text(summary_owned.clone())
                                .font_family(FONT_MONO)
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(11.5))
                                .number_of_lines(1)
                                .text_color(move || st_err_sum.palette.get().fg_muted),
                        )
                        .child(icon(IconName::ChevronRight, 13.0, move || {
                            st_err_chev.palette.get().fg_dim
                        })),
                )
                .px(px(10.0))
                .py(px(7.0))
                .role(AccessibilityRole::Button)
                .on_press(move || {
                    st_open_err.open_detail_tool(
                        id_owned.clone(),
                        name_owned.clone(),
                        summary_owned.clone(),
                        output_str.clone(),
                        status,
                        diff_stats,
                        file_id_owned.clone(),
                        diff_owned.clone(),
                        file_id_owned.is_some() || diff_owned.is_some(),
                    );
                });
                return wrap_enter(state, err_card, animate);
            }

            let st_open = state.clone();
            let st_summary = state.clone();
            let st_diff_bg = state.clone();
            let st_diff_add = state.clone();
            let st_diff_del = state.clone();
            let st_status = state.clone();
            let st_chevron = state.clone();
            let dot_color = {
                let st = state.clone();
                let tool_name = name_owned.clone();
                move || {
                    let p = st.palette.get();
                    match tool_name.as_str() {
                        "Edit" => p.blocked,
                        "Bash" => p.done,
                        _ => p.primary,
                    }
                }
            };

            let id_card = id_owned;
            let name_card = name_owned.clone();
            let sum_card = summary_owned.clone();
            let out_card = output_str;
            let fid_card = file_id.clone();
            let diff_card = diff_owned.clone();

            let mut header_right_children: Vec<AnyElement> = Vec::new();
            if let Some((add, del)) = diff_stats {
                let st_link = state.clone();
                let id_b = id_card.clone();
                let name_b = name_card.clone();
                let sum_b = sum_card.clone();
                let out_b = out_card.clone();
                let fid_b = fid_card.clone();
                let diff_b = diff_card.clone();
                header_right_children.push(
                    view()
                        .role(AccessibilityRole::Button)
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .px(px(8.0))
                        .h(px(20.0))
                        .rounded_full()
                        .border_1()
                        .style_with(move |s| {
                            let p = st_diff_bg.palette.get();
                            s.bg(with_alpha(p.done, 0.16))
                                .border_color(with_alpha(p.done, 0.36))
                        })
                        .on_press(move || {
                            st_link.open_detail_tool(
                                id_b.clone(),
                                name_b.clone(),
                                sum_b.clone(),
                                out_b.clone(),
                                status,
                                diff_stats,
                                fid_b.clone(),
                                diff_b.clone(),
                                true,
                            );
                        })
                        .child(
                            text(format!("+{add}"))
                                .font_family(FONT_MONO)
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(10.5))
                                .text_color(move || st_diff_add.palette.get().git_add),
                        )
                        .child(
                            text(format!("-{del}"))
                                .font_family(FONT_MONO)
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(10.5))
                                .text_color(move || st_diff_del.palette.get().git_del),
                        )
                        .into_element(),
                );
            }
            if detailed {
                let st_status_text = state.clone();
                let label = match status {
                    ToolStatus::Running => "运行中",
                    ToolStatus::Error => "出错",
                    ToolStatus::Done => "已完成",
                };
                header_right_children.push(
                    text(label)
                        .font_family(FONT_MONO)
                        .text_size(px(10.0))
                        .text_color(move || {
                            let p = st_status_text.palette.get();
                            match status {
                                ToolStatus::Running => p.working,
                                ToolStatus::Error => p.error,
                                ToolStatus::Done => p.done,
                            }
                        })
                        .into_element(),
                );
            }
            if status != ToolStatus::Running {
                header_right_children.push(
                    icon(
                        match status {
                            ToolStatus::Error => IconName::Alert,
                            _ => IconName::Check,
                        },
                        13.0,
                        move || {
                            let p = st_status.palette.get();
                            match status {
                                ToolStatus::Error => p.error,
                                _ => p.done,
                            }
                        },
                    )
                    .into_element(),
                );
            }
            header_right_children.push(
                icon(IconName::ChevronRight, 14.0, move || {
                    st_chevron.palette.get().fg_dim
                })
                .into_element(),
            );

            let header_row = view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            view()
                                .w(px(7.0))
                                .h(px(7.0))
                                .rounded_full()
                                .flex_shrink_0()
                                .bg(dot_color.clone()),
                        )
                        .child(
                            text(name_owned)
                                .font_family(FONT_MONO)
                                .font_weight(FontWeight::SEMIBOLD)
                                .flex_shrink_0()
                                .text_size(px(12.0))
                                .text_color(dot_color),
                        )
                        .child(
                            text(display_summary.clone())
                                .font_family(FONT_MONO)
                                .flex_1()
                                .text_size(px(12.0))
                                .number_of_lines(1)
                                .text_color(move || st_summary.palette.get().fg_secondary),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .children(header_right_children),
                );

            let mut body = view().flex_col().gap(px(8.0)).child(header_row);
            if detailed {
                let trimmed = out_card.trim();
                if !trimmed.is_empty() {
                    let preview = if status == ToolStatus::Error {
                        output_preview_tail(trimmed, 6)
                    } else {
                        output_preview(trimmed, 6)
                    };
                    let st_out_bg = state.clone();
                    let st_out_text = state.clone();
                    body = body.child(
                        view()
                            .w(relative(1.0))
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(radius::FIELD))
                            .border_1()
                            .style_with(move |s| {
                                let p = st_out_bg.palette.get();
                                s.bg(p.field_bg).border_color(p.glass_border)
                            })
                            .child(
                                text(preview)
                                    .font_family(FONT_MONO)
                                    .text_size(px(11.0))
                                    .line_height(px(15.0))
                                    .text_color(move || st_out_text.palette.get().fg_muted),
                            ),
                    );
                }
            }

            let mut card = content_card(
                state,
                if status == ToolStatus::Running {
                    CardRim::Working
                } else {
                    CardRim::Default
                },
                body,
            )
            .px(px(14.0))
            .py(px(if detailed { 12.0 } else { 11.0 }))
            .role(AccessibilityRole::Button)
            .on_press(move || {
                // Open the right-side Liquid Glass inspector drawer inside the
                // active session instead of jumping away to the Code tab.
                st_open.open_detail_tool(
                    id_card.clone(),
                    name_card.clone(),
                    sum_card.clone(),
                    out_card.clone(),
                    status,
                    diff_stats,
                    fid_card.clone(),
                    diff_card.clone(),
                    fid_card.is_some() || diff_card.is_some() || diff_stats.is_some(),
                );
            });
            if status == ToolStatus::Running {
                card = card
                    .relative()
                    .child(working_card_glow(state, chat_indicator_visible(state)))
                    .child(working_shimmer_line(state, chat_indicator_visible(state)));
            }

            wrap_enter(state, card, animate)
        }
        ChatItem::Assistant {
            text: assistant_text,
            ..
        } => {
            if state.render_markdown.get() {
                let streaming = state
                    .active_agent
                    .get()
                    .is_some_and(|a| a.status == AgentStatus::Working);
                let st_styles = state.clone();
                let md_styles = move || {
                    use nsh_base::text_view::PartStyle;
                    use nsh_core::element::StyleRefinement;
                    let p = st_styles.palette.get();
                    let root = PartStyle(
                        StyleRefinement::default()
                            .text_size(px(14.0))
                            .line_height(px(22.0))
                            .text_color(p.foreground)
                            .into(),
                    );
                    let h1 = PartStyle(
                        StyleRefinement::default()
                            .text_size(px(17.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.foreground)
                            .into(),
                    );
                    let h2 = PartStyle(
                        StyleRefinement::default()
                            .text_size(px(16.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.foreground)
                            .into(),
                    );
                    let h3 = PartStyle(
                        StyleRefinement::default()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.foreground)
                            .into(),
                    );
                    let code = PartStyle(
                        StyleRefinement::default()
                            .text_color(p.primary)
                            .bg(p.field_bg)
                            .rounded(px(4.0))
                            .into(),
                    );
                    let code_block = PartStyle(
                        StyleRefinement::default()
                            .bg(p.field_bg)
                            .rounded(px(radius::FIELD))
                            .into(),
                    );
                    let code_block_code = PartStyle(
                        StyleRefinement::default()
                            .text_size(px(12.0))
                            .line_height(px(18.0))
                            .text_color(p.foreground)
                            .into(),
                    );
                    let link = PartStyle(
                        StyleRefinement::default().text_color(p.primary).into(),
                    );
                    let blockquote = PartStyle(
                        StyleRefinement::default().text_color(p.fg_muted).into(),
                    );
                    let table_cell = PartStyle(
                        StyleRefinement::default()
                            .text_size(px(12.5))
                            .text_color(p.foreground)
                            .into(),
                    );
                    nsh_base::TextViewStyles {
                        root: Some(root),
                        heading1: Some(h1),
                        heading2: Some(h2),
                        heading3: Some(h3),
                        code: Some(code),
                        code_block: Some(code_block),
                        code_block_code: Some(code_block_code),
                        link: Some(link),
                        blockquote: Some(blockquote),
                        table_cell: Some(table_cell),
                        ..Default::default()
                    }
                };
                let markdown = nsh_base::text_view()
                    .markdown(Some(SharedString::from(assistant_text.clone())))
                    .options(nsh_base::MarkdownOptions {
                        streaming,
                        preserve_line_breaks: true,
                        ..nsh_base::MarkdownOptions::default()
                    })
                    .styles(md_styles)
                    .selectable(true)
                    .links(nsh_base::TextViewLinks::Open)
                    .code_block_actions(vec![nsh_base::TextViewCodeAction::new("copy")
                        .with_label("复制代码")])
                    .w_full();
                wrap_enter(
                    state,
                    view()
                        .w(relative(1.0))
                        .px(px(4.0))
                        .py(px(2.0))
                        .child(markdown),
                    animate,
                )
            } else {
                let st_text = state.clone();
                wrap_enter(
                    state,
                    view().px(px(4.0)).py(px(2.0)).child(
                        text(assistant_text.clone())
                            .text_size(px(14.0))
                            .line_height(px(22.0))
                            .text_color(move || st_text.palette.get().foreground),
                    ),
                    animate,
                )
            }
        }
        ChatItem::SystemNote {
            text: note_text,
            ..
        } => {
            let st_note = state.clone();
            if mode == SessionDisplayMode::Minimal {
                let st_err = state.clone();
                return wrap_enter(
                    state,
                    view()
                        .w(relative(1.0))
                        .items_center()
                        .px(px(6.0))
                        .py(px(2.0))
                        .child(
                            text(note_text.clone())
                                .font_family(FONT_MONO)
                                .text_size(px(11.0))
                                .line_height(px(16.0))
                                .text_color(move || st_err.palette.get().error),
                        ),
                    animate,
                );
            }
            let note_value = if mode == SessionDisplayMode::Detailed {
                format!("系统 · {note_text}")
            } else {
                note_text.clone()
            };
            wrap_enter(
                state,
                view()
                    .w(relative(1.0))
                    .items_center()
                    .px(px(6.0))
                    .py(px(2.0))
                    .child(
                        text(note_value)
                            .font_family(FONT_MONO)
                            .text_size(px(11.0))
                            .line_height(px(16.0))
                            .text_color(move || st_note.palette.get().fg_dim),
                    ),
                animate,
            )
        }
        ChatItem::RawFallback {
            text: raw_text,
            ..
        } => {
            if mode == SessionDisplayMode::Minimal {
                return view();
            }
            let collapsed = mode == SessionDisplayMode::Balanced;
            let st_box = state.clone();
            let st_text = state.clone();
            let mut raw = text(raw_text.clone())
                .font_family(FONT_MONO)
                .text_size(px(11.5))
                .line_height(px(16.0))
                .text_color(move || st_text.palette.get().fg_muted);
            if collapsed {
                raw = raw.number_of_lines(1);
            }
            wrap_enter(
                state,
                view()
                    .w(relative(1.0))
                    .px(px(10.0))
                    .py(px(if collapsed { 6.0 } else { 8.0 }))
                    .rounded(px(radius::KEYCAP))
                    .border_1()
                    .style_with(move |s| {
                        let p = st_box.palette.get();
                        s.bg(p.island).border_color(p.glass_border)
                    })
                    .child(raw),
                animate,
            )
        }
    }
}

/// Bottom padding reserved by the Chat list for the floating bottom dock
/// (`agent_dock_h` excludes the dock overlay's `pb(10.0)`), leaving ~20pt of
/// breathing room above the glass composer. The pane itself already clears the
/// software keyboard via `pb(kb_lift)`.
fn chat_list_bottom_padding(dock_h: f32, safe_bottom_extra: f32) -> f32 {
    (dock_h + 30.0).max(108.0) + safe_bottom_extra.max(0.0)
}

/// Bottom padding for the centered empty-chat card so it stays balanced above
/// the floating dock (and home/nav indicator while the keyboard is closed).
fn chat_empty_bottom_padding(dock_h: f32, safe_bottom_extra: f32) -> f32 {
    (dock_h + 34.0).max(116.0) + safe_bottom_extra.max(0.0)
}

/// Hysteresis thresholds (in logical points) for auto-following the newest
/// chat message. Scrolling past `FOLLOW_DETACH_PX` detaches so history reading
/// is never interrupted; scrolling or coasting back within `FOLLOW_REATTACH_PX`
/// resumes auto-follow automatically.
const FOLLOW_DETACH_PX: f32 = 140.0;
const FOLLOW_REATTACH_PX: f32 = 96.0;

/// Compact snapshot of the active chat list's tail so streaming text growth
/// and same-group tool appends trigger auto-follow even when `rows.len()` stays
/// unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct ChatTailSig {
    row_count: usize,
    last_key: String,
    last_members: usize,
    last_content_len: usize,
}

fn item_content_len(item: &ChatItem) -> usize {
    match item {
        ChatItem::User { text, time, .. } => text.len() + time.len(),
        ChatItem::Thought { text, duration, .. } => text.len() + duration.len(),
        ChatItem::Tool {
            name,
            summary,
            output,
            diff,
            ..
        } => {
            name.len()
                + summary.len()
                + output.as_deref().map_or(0, str::len)
                + diff.as_deref().map_or(0, str::len)
        }
        ChatItem::Assistant { text, .. }
        | ChatItem::SystemNote { text, .. }
        | ChatItem::RawFallback { text, .. } => text.len(),
    }
}

fn chat_tail_sig(rows: &[ChatRow]) -> ChatTailSig {
    let Some(last) = rows.last() else {
        return ChatTailSig::default();
    };
    let (last_members, last_content_len) = match last {
        ChatRow::Item(item) => (1, item_content_len(item)),
        ChatRow::MinimalGroup { items, .. } | ChatRow::ToolGroup { items, .. } => {
            (items.len(), items.iter().map(item_content_len).sum())
        }
    };
    ChatTailSig {
        row_count: rows.len(),
        last_key: last.key(),
        last_members,
        last_content_len,
    }
}

fn distance_from_end(offset_y: f32, viewport_h: f32, content_h: f32) -> f32 {
    (content_h - viewport_h - offset_y).max(0.0)
}

fn next_follow_state(currently_following: bool, distance: f32, user_scroll: bool) -> bool {
    if distance <= FOLLOW_REATTACH_PX {
        true
    } else if currently_following && user_scroll && distance > FOLLOW_DETACH_PX {
        false
    } else {
        currently_following
    }
}

/// How many new messages arrived between two tail snapshots while detached.
fn unread_delta(prev: &ChatTailSig, next: &ChatTailSig, current_unread: u32) -> u32 {
    if next.row_count > prev.row_count {
        (next.row_count - prev.row_count) as u32
    } else if next.row_count == prev.row_count && next.last_members > prev.last_members {
        (next.last_members - prev.last_members) as u32
    } else if next.last_key != prev.last_key || next.last_content_len > prev.last_content_len {
        u32::from(current_unread == 0)
    } else {
        0
    }
}

/// Whether the chat list should explicitly jump to the end when the floating
/// dock grows (`ApprovalBar`, status capsule, multiline composer, queue row).
/// Only fires while the user was already anchored near the end so reading
/// earlier history is never interrupted.
fn should_follow_dock_growth(old_h: f32, new_h: f32, near_end: bool) -> bool {
    near_end && new_h > old_h + 1.0
}

fn resolve_image_path(cwd: Option<&str>, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let is_abs_posix = trimmed.starts_with('/');
    let is_abs_win = trimmed.len() >= 3
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':'
        && matches!(trimmed.as_bytes()[2], b'\\' | b'/');
    if is_abs_posix || is_abs_win {
        return trimmed.to_owned();
    }
    let Some(base) = cwd.map(str::trim).filter(|s| !s.is_empty()) else {
        return trimmed.to_owned();
    };
    let use_backslash = base.contains('\\') && !base.contains('/');
    let sep = if use_backslash { '\\' } else { '/' };
    let mut base_clean = base.trim_end_matches(['/', '\\']).to_owned();
    let mut stack: Vec<String> = Vec::new();
    let prefix = if use_backslash && base_clean.len() >= 2 && base_clean.as_bytes()[1] == b':' {
        let p = base_clean[..2].to_owned();
        base_clean = base_clean[2..].trim_start_matches(['/', '\\']).to_owned();
        p
    } else if base_clean.starts_with('/') {
        base_clean = base_clean.trim_start_matches('/').to_owned();
        "/".to_owned()
    } else {
        String::new()
    };
    for part in base_clean
        .split(['/', '\\'])
        .chain(trimmed.split(['/', '\\']))
    {
        match part {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            seg => stack.push(seg.to_owned()),
        }
    }
    if prefix == "/" {
        format!("/{}", stack.join("/"))
    } else if !prefix.is_empty() {
        if stack.is_empty() {
            format!("{prefix}{sep}")
        } else {
            format!("{prefix}{sep}{}", stack.join(&sep.to_string()))
        }
    } else {
        stack.join(&sep.to_string())
    }
}

fn push_resolved_unique(out: &mut Vec<String>, cwd: Option<&str>, raw: &str) {
    if out.len() >= MAX_IMAGES_PER_ROW {
        return;
    }
    let resolved = resolve_image_path(cwd, raw);
    if !resolved.is_empty() && !out.iter().any(|existing| existing == &resolved) {
        out.push(resolved);
    }
}

fn collect_item_image_paths(item: &ChatItem, cwd: Option<&str>, out: &mut Vec<String>) {
    if out.len() >= MAX_IMAGES_PER_ROW {
        return;
    }
    match item {
        ChatItem::User { text, .. } => {
            for p in extract_image_paths_from_text(text) {
                push_resolved_unique(out, cwd, &p);
            }
        }
        ChatItem::Assistant { text, .. } => {
            for p in extract_image_paths_from_markdown(text) {
                push_resolved_unique(out, cwd, &p);
            }
            for p in extract_image_paths_from_text(text) {
                push_resolved_unique(out, cwd, &p);
            }
        }
        ChatItem::Tool {
            summary,
            output,
            file_id,
            ..
        } => {
            for p in extract_image_paths_from_tool(file_id.as_deref(), summary, output.as_deref()) {
                push_resolved_unique(out, cwd, &p);
            }
        }
        ChatItem::Thought { .. } | ChatItem::SystemNote { .. } | ChatItem::RawFallback { .. } => {}
    }
}

fn extract_image_paths_from_row(row: &ChatRow, cwd: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    match row {
        ChatRow::Item(item) => collect_item_image_paths(item, cwd, &mut out),
        ChatRow::MinimalGroup { items, .. } | ChatRow::ToolGroup { items, .. } => {
            for item in items {
                collect_item_image_paths(item, cwd, &mut out);
                if out.len() >= MAX_IMAGES_PER_ROW {
                    break;
                }
            }
        }
    }
    out
}

fn chat_image_chip(
    state: &AppState,
    host_id: String,
    path: String,
    icon_name: IconName,
    subtitle_key: &'static str,
    is_error: bool,
) -> AnyElement {
    let name = image_filename(&path);
    let st_open = state.clone();
    let st_box = state.clone();
    let st_ico = state.clone();
    let st_name = state.clone();
    let st_sub = state.clone();
    let host_tap = host_id;
    let path_tap = path;
    press_fx(
        view()
            .role(AccessibilityRole::Button)
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .px(px(11.0))
            .py(px(8.0))
            .max_w(px(236.0))
            .rounded(px(12.0))
            .border_curve(BorderCurve::Continuous)
            .border_1()
            .style_with(move |s| {
                let p = st_box.palette.get();
                s.bg(p.island).border_color(if is_error {
                    with_alpha(p.error, 0.35)
                } else {
                    p.glass_border
                })
            })
            .on_press(move || st_open.open_image_viewer(&host_tap, &path_tap))
            .child(icon(icon_name, 16.0, move || {
                let p = st_ico.palette.get();
                if is_error { p.error } else { p.primary }
            }))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_col()
                    .gap(px(1.5))
                    .child(
                        text(name)
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .number_of_lines(1)
                            .text_color(move || st_name.palette.get().foreground),
                    )
                    .child({
                        let st_sub_c = st_sub.clone();
                        text(move || st_sub.t(subtitle_key))
                            .text_size(px(10.5))
                            .number_of_lines(1)
                            .text_color(move || st_sub_c.palette.get().fg_muted)
                    }),
            ),
        state,
        0.96,
        1.0,
    )
    .into_element()
}

fn chat_image_strip(
    state: &AppState,
    host_id: String,
    paths: Vec<String>,
    align_end: bool,
) -> AnyElement {
    // Trigger thumbnail fetches asynchronously outside the render pass so we
    // never mutate reactive caches synchronously inside `dynamic(...)`.
    {
        let st_req = state.clone();
        let host_req = host_id.clone();
        let paths_req = paths.clone();
        spawn(async move {
            for p in &paths_req {
                st_req.ensure_image_thumbnail(&host_req, p);
            }
        });
    }

    let mut strip = view()
        .w(relative(1.0))
        .flex_row()
        .flex_wrap()
        .gap(px(8.0))
        .when(align_end, View::justify_end);

    for path in paths {
        let st_card = state.clone();
        let host_card = host_id.clone();
        let path_card = path.clone();
        let key = image_cache_key(&host_card, &path_card);
        strip = strip.child(dynamic(move || {
            let thumb = st_card
                .chat_image_thumbs
                .with(|map| map.get(&key).cloned());
            match thumb {
                Some(ImageThumbState::Ready {
                    uri,
                    orig_width,
                    orig_height,
                    orig_size,
                    ..
                }) => {
                    let (w, h) = thumbnail_display_size(orig_width, orig_height, 220.0, 220.0);
                    let meta = format_image_meta(orig_width, orig_height, orig_size);
                    let st_tap = st_card.clone();
                    let st_bd = st_card.clone();
                    let host_tap = host_card.clone();
                    let path_tap = path_card.clone();
                    let card_label = image_filename(&path_card);
                    press_fx(
                        view()
                            .role(AccessibilityRole::Button)
                            .label(card_label)
                            .relative()
                            .w(px(w))
                            .h(px(h))
                            .rounded(px(14.0))
                            .border_curve(BorderCurve::Continuous)
                            .overflow_hidden()
                            .border_1()
                            .border_color(move || st_bd.palette.get().glass_border)
                            .on_press(move || st_tap.open_image_viewer(&host_tap, &path_tap))
                            .child(
                                image(ImageSrc::from(uri))
                                    .object_fit(nsh_core::ResizeMode::Cover)
                                    .w(px(w))
                                    .h(px(h)),
                            )
                            .when(!meta.is_empty(), |v| {
                                v.child(
                                    view()
                                        .absolute()
                                        .right(px(6.0))
                                        .bottom(px(6.0))
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded_full()
                                        .bg(rgba_u8(12, 16, 22, 0.72))
                                        .pointer_events(PointerEvents::None)
                                        .child(
                                            text(meta)
                                                .text_size(px(9.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(rgba_u8(248, 250, 252, 0.94)),
                                        ),
                                )
                            }),
                        &st_card,
                        0.96,
                        1.0,
                    )
                    .into_element()
                }
                Some(ImageThumbState::Unsupported) => chat_image_chip(
                    &st_card,
                    host_card.clone(),
                    path_card.clone(),
                    IconName::Image,
                    "image.tapToView",
                    false,
                ),
                Some(ImageThumbState::Failed(_)) => chat_image_chip(
                    &st_card,
                    host_card.clone(),
                    path_card.clone(),
                    IconName::Alert,
                    "image.loadFailed",
                    true,
                ),
                Some(ImageThumbState::Loading) | None => chat_image_chip(
                    &st_card,
                    host_card.clone(),
                    path_card.clone(),
                    IconName::Image,
                    "image.loading",
                    false,
                ),
            }
        }));
    }

    strip.into_element()
}

pub fn chat_view(state: &AppState, tablet: bool) -> AnyElement {
    // One stable, virtualized list for the whole app lifetime. It only reacts
    // to the active session's chat items (not terminal text/status changes),
    // so polling never rebuilds or replays the whole transcript.
    let st_rows = state.clone();
    let chat_rows = computed(move || {
        let id = st_rows.active_agent_id.get();
        let mode = st_rows.session_display_mode.get();
        let render_md = st_rows.render_markdown.get();
        // On phone the chat pane stays mounted behind other tabs; skip
        // rebuilding/scanning the transcript while it is not visible.
        if st_rows.active_tab.get() != MobileTab::Agent && window().width.0 < 700.0 {
            return (String::new(), mode, render_md, None::<String>, Vec::new());
        }
        // Never fall back to another session's chat: an empty/missing active
        // id must render an empty transcript, not leak a different session.
        let (agent_id, items) = st_rows.agents.with(|list| {
            list.iter()
                .find(|a| a.id == id)
                .map(|a| (a.id.clone(), a.chat.clone()))
                .unwrap_or_default()
        });
        let latest_thought_id = items.iter().rev().find_map(|item| match item {
            ChatItem::Thought { id, .. } => Some(id.clone()),
            _ => None,
        });
        let rows = build_chat_rows(items, mode);
        (agent_id, mode, render_md, latest_thought_id, rows)
    });

    let st_list = state.clone();
    let st_gap = state.clone();
    let st_dock_pb = state.clone();
    let list_ref = element_ref();
    let follow_local = std::rc::Rc::new(std::cell::Cell::new(true));
    let dragging = std::rc::Rc::new(std::cell::Cell::new(false));
    let momentum = std::rc::Rc::new(std::cell::Cell::new(false));
    let scroll_seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
    let last_metrics = std::rc::Rc::new(std::cell::Cell::new((0.0f32, 0.0f32, 0.0f32)));
    let ignore_scroll_until =
        std::rc::Rc::new(std::cell::Cell::new(None::<std::time::Instant>));
    let last_auto_jump = std::rc::Rc::new(std::cell::Cell::new(None::<std::time::Instant>));

    let set_follow_flags = {
        let fl = follow_local.clone();
        let st_flags = state.clone();
        move |follow: bool, clear_unread: bool| {
            fl.set(follow);
            if st_flags.chat_follow_mode.get_untracked() != follow {
                st_flags.chat_follow_mode.set(follow);
            }
            let show_jump = !follow;
            if st_flags.chat_can_jump_bottom.get_untracked() != show_jump {
                st_flags.chat_can_jump_bottom.set(show_jump);
            }
            if clear_unread && st_flags.chat_unread_count.get_untracked() != 0 {
                st_flags.chat_unread_count.set(0);
            }
        }
    };
    let set_follow_scroll = set_follow_flags.clone();
    let set_follow_end = set_follow_flags.clone();
    let set_follow_momentum = set_follow_flags.clone();

    let drag_start = dragging.clone();
    let drag_end = dragging.clone();
    let drag_scroll = dragging.clone();
    let mom_start = momentum.clone();
    let mom_scroll = momentum.clone();
    let mom_end = momentum.clone();
    let mom_stop = momentum.clone();
    let metrics_scroll = last_metrics.clone();
    let metrics_end = last_metrics.clone();
    let metrics_momentum = last_metrics.clone();
    let ignore_drag = ignore_scroll_until.clone();
    let ignore_scroll = ignore_scroll_until.clone();
    let ignore_switch = ignore_scroll_until.clone();
    let ignore_send = ignore_scroll_until.clone();
    let ignore_dock = ignore_scroll_until.clone();
    let follow_scroll = follow_local.clone();
    let follow_end = follow_local.clone();
    let follow_momentum = follow_local.clone();
    let follow_switch = follow_local.clone();
    let follow_send = follow_local.clone();
    let follow_dock = follow_local.clone();
    let scroll_seq_drag = scroll_seq.clone();
    let scroll_seq_switch = scroll_seq.clone();
    let rows = nsh_core::element::list(
        move || chat_rows.with(|(_, _, _, _, rows)| rows.len()),
        move |at: Position| {
            let st = st_list.clone();
            let row = computed(move || {
                chat_rows.with(|(agent_id, mode, render_md, latest_thought_id, rows)| {
                    (
                        agent_id.clone(),
                        *mode,
                        *render_md,
                        latest_thought_id.clone(),
                        rows.get(at.index()).cloned(),
                    )
                })
            });
            dynamic(move || {
                let (agent_id, mode, _render_md, latest_thought_id, row) = row.get();
                let row = row?;
                // Only rows with previously unseen items play the entrance
                // animation: stable group keys mean Running -> Done updates
                // and appended same-kind tools never replay an entrance.
                let animate = {
                    let mut current = st.chat_anim_agent.borrow_mut();
                    if *current != agent_id {
                        *current = agent_id.clone();
                        st.chat_anim_seen.borrow_mut().clear();
                    }
                    let mut seen = st.chat_anim_seen.borrow_mut();
                    let row_new = seen.insert(row.key());
                    let mut any_member_new = false;
                    for mid in row.member_ids() {
                        if seen.insert(mid) {
                            any_member_new = true;
                        }
                    }
                    row_new && any_member_new
                };
                let (host_id, cwd) = st.agents.with_untracked(|list| {
                    list.iter()
                        .find(|a| a.id == agent_id)
                        .map(|a| {
                            (
                                a.machine_id.clone().unwrap_or_default(),
                                a.project_cwd.clone(),
                            )
                        })
                        .unwrap_or_default()
                });
                let img_paths = if host_id.is_empty() {
                    Vec::new()
                } else {
                    extract_image_paths_from_row(&row, cwd.as_deref())
                };
                let align_end = matches!(&row, ChatRow::Item(ChatItem::User { .. }));
                let block = match row {
                    ChatRow::Item(item) => {
                        chat_block(&st, &item, animate, mode, latest_thought_id.as_deref())
                            .into_element()
                    }
                    ChatRow::MinimalGroup { key, items } => {
                        minimal_group_block(&st, &key, &items, animate).into_element()
                    }
                    ChatRow::ToolGroup { key, kind, items } => {
                        if kind == ToolGroupKind::Read {
                            read_group_block(&st, &key, &items, animate).into_element()
                        } else {
                            tool_group_card_block(&st, kind, &items, animate).into_element()
                        }
                    }
                };
                Some(if img_paths.is_empty() {
                    block
                } else {
                    view()
                        .w(relative(1.0))
                        .flex_col()
                        .gap(px(6.0))
                        .child(block)
                        .child(chat_image_strip(&st, host_id, img_paths, align_end))
                        .into_element()
                })
            })
        },
    )
    .key_at(move |index| {
        chat_rows.with(|(_, _, _, _, rows)| rows.get(index).map(ChatRow::key).unwrap_or_default())
    })
    .estimated_item_size(px(96.0))
    .initial_scroll_at_end()
    // Follow content growth and viewport shrink immediately (no animated
    // catch-up, which made streaming output visibly slide back to earlier
    // rows). The list extends underneath the floating top bar, quick tab strip
    // and bottom glass dock so Liquid Glass always samples live transcript
    // rows. Keep `content_inset` at zero and reserve top/bottom chrome room
    // with `content_padding_*`: NSH v0.12.0's Android `ScrollBox.scrollToPx`
    // clamps `maxY` without `scroller.getPaddingTop()`, which left
    // `scroll_to_end()` short by `insetTop` (86pt) on initial open.
    .follow_end(px(160.0))
    .scrollbar(false)
    .flex_1()
    .content_padding_top(move || {
        px(if tablet {
            88.0
        } else {
            safe_area().top.0 + 86.0
        })
    })
    .content_padding_bottom(move || {
        let extra = if !tablet && keyboard_height().0 <= safe_area().bottom.0 + 0.5 {
            safe_area().bottom.0
        } else {
            0.0
        };
        px(chat_list_bottom_padding(st_dock_pb.agent_dock_h.get(), extra))
    })
    .content_padding_x(px(0.0))
    .row_gap(move || {
        let st = st_gap.clone();
        px(match st.session_display_mode.get() {
            SessionDisplayMode::Minimal => 8.0,
            SessionDisplayMode::Balanced => 12.0,
            SessionDisplayMode::Detailed => 14.0,
        })
    })
    .keyboard_dismiss_mode(KeyboardDismissMode::Interactive)
    .on_scroll_drag_start(move |_: &Point<Points>| {
        drag_start.set(true);
        mom_start.set(true);
        // The user's finger always wins: clear any programmatic ignore window
        // and cancel pending session-entry scroll settles immediately.
        ignore_drag.set(None);
        scroll_seq_drag.set(scroll_seq_drag.get().wrapping_add(1));
    })
    .on_scroll(move |e: &ScrollEvent| {
        let (off_y, view_h, content_h) = (e.offset.y.0, e.size.height.0, e.content_size.height.0);
        metrics_scroll.set((off_y, view_h, content_h));
        if content_h <= view_h + 1.0 {
            return;
        }
        let dist = distance_from_end(off_y, view_h, content_h);
        let suppressing = ignore_scroll
            .get()
            .is_some_and(|until| std::time::Instant::now() < until);
        let cur = follow_scroll.get();
        let user_scroll = !suppressing && (drag_scroll.get() || mom_scroll.get());
        let next = next_follow_state(cur, dist, user_scroll);
        if next != cur {
            set_follow_scroll(next, next);
        }
    })
    .on_momentum_end(move |_: &Point<Points>| {
        mom_end.set(false);
        let (off_y, view_h, content_h) = metrics_momentum.get();
        if content_h > view_h + 1.0 && distance_from_end(off_y, view_h, content_h) <= FOLLOW_REATTACH_PX {
            if !follow_momentum.get() {
                set_follow_momentum(true, true);
            }
        }
    })
    .on_scroll_end(move |_: &Point<Points>| {
        drag_end.set(false);
        mom_stop.set(false);
        let (off_y, view_h, content_h) = metrics_end.get();
        if content_h > view_h + 1.0 && distance_from_end(off_y, view_h, content_h) <= FOLLOW_REATTACH_PX {
            if !follow_end.get() {
                set_follow_end(true, true);
            }
        }
    })
    .element_ref(&list_ref);

    // Follow newest messages on session switch, initial load, Terminal -> Chat
    // return, new rows, streaming text growth, and same-group tool appends.
    // Signal writes are always deferred into `spawn(...)` so `effect(...)`
    // never mutates reactive state synchronously.
    {
        let st_scroll = state.clone();
        let last_state = std::rc::Rc::new(std::cell::RefCell::new((
            String::new(),
            ChatTailSig::default(),
            false,
        )));
        effect(move || {
            let (id, sig) =
                chat_rows.with(|(id, _, _, _, rows)| (id.clone(), chat_tail_sig(rows)));
            let in_chat = st_scroll.panel_mode.get() == PanelMode::Chat;
            let mut last = last_state.borrow_mut();
            let switched = last.0 != id;
            let populated = last.1.row_count == 0 && sig.row_count > 0;
            let returned_to_chat = in_chat && !last.2 && !switched && sig.row_count > 0;
            let tail_changed = !switched && !populated && last.1 != sig;
            let prev_sig = last.1.clone();
            *last = (id.clone(), sig.clone(), in_chat);
            drop(last);

            if id.is_empty() || !in_chat {
                scroll_seq_switch.set(scroll_seq_switch.get().wrapping_add(1));
                return;
            }
            if switched || populated {
                follow_switch.set(true);
                ignore_switch.set(Some(
                    std::time::Instant::now() + std::time::Duration::from_millis(320),
                ));
                list_ref.scroll_to_end(false);
                let st_reset = st_scroll.clone();
                spawn(async move {
                    if !st_reset.chat_follow_mode.get_untracked() {
                        st_reset.chat_follow_mode.set(true);
                    }
                    if st_reset.chat_can_jump_bottom.get_untracked() {
                        st_reset.chat_can_jump_bottom.set(false);
                    }
                    if st_reset.chat_unread_count.get_untracked() != 0 {
                        st_reset.chat_unread_count.set(0);
                    }
                });
                if sig.row_count > 0 {
                    let g = scroll_seq_switch.get().wrapping_add(1);
                    scroll_seq_switch.set(g);
                    let seq_ref = scroll_seq_switch.clone();
                    let fl_ref = follow_switch.clone();
                    let ign_ref = ignore_switch.clone();
                    spawn(async move {
                        for delay_ms in [40u64, 120, 260] {
                            timer(std::time::Duration::from_millis(delay_ms)).await;
                            if seq_ref.get() != g || !fl_ref.get() {
                                break;
                            }
                            ign_ref.set(Some(
                                std::time::Instant::now() + std::time::Duration::from_millis(220),
                            ));
                            list_ref.scroll_to_end(false);
                        }
                    });
                }
            } else if returned_to_chat && follow_switch.get() {
                ignore_switch.set(Some(
                    std::time::Instant::now() + std::time::Duration::from_millis(220),
                ));
                list_ref.scroll_to_end(false);
                let g = scroll_seq_switch.get().wrapping_add(1);
                scroll_seq_switch.set(g);
                let seq_ref = scroll_seq_switch.clone();
                let fl_ref = follow_switch.clone();
                spawn(async move {
                    timer(std::time::Duration::from_millis(80)).await;
                    if seq_ref.get() == g && fl_ref.get() {
                        list_ref.scroll_to_end(false);
                    }
                });
            } else if tail_changed {
                if follow_switch.get() {
                    let now = std::time::Instant::now();
                    let throttled = last_auto_jump
                        .get()
                        .is_some_and(|t| now.duration_since(t) < std::time::Duration::from_millis(70));
                    if !throttled {
                        last_auto_jump.set(Some(now));
                        ignore_switch.set(Some(now + std::time::Duration::from_millis(220)));
                        list_ref.scroll_to_end(false);
                    }
                    let g = scroll_seq_switch.get().wrapping_add(1);
                    scroll_seq_switch.set(g);
                    let seq_ref = scroll_seq_switch.clone();
                    let fl_ref = follow_switch.clone();
                    let ign_ref = ignore_switch.clone();
                    let jump_ref = last_auto_jump.clone();
                    spawn(async move {
                        timer(std::time::Duration::from_millis(80)).await;
                        if seq_ref.get() == g && fl_ref.get() {
                            let t = std::time::Instant::now();
                            jump_ref.set(Some(t));
                            ign_ref.set(Some(t + std::time::Duration::from_millis(220)));
                            list_ref.scroll_to_end(false);
                        }
                    });
                } else {
                    let st_unread = st_scroll.clone();
                    let prev_c = prev_sig;
                    let cur_c = sig;
                    spawn(async move {
                        let cur_n = st_unread.chat_unread_count.get_untracked();
                        let delta = unread_delta(&prev_c, &cur_c, cur_n);
                        if delta > 0 {
                            st_unread
                                .chat_unread_count
                                .set(cur_n.saturating_add(delta));
                        }
                    });
                }
            }
        });
    }

    // Explicitly jump past the newest message on send (instant) or when tapping
    // the jump-to-bottom pill (smooth animated).
    {
        let st_send = state.clone();
        let last_seq = std::rc::Rc::new(std::cell::Cell::new(
            st_send.chat_scroll_to_end_seq.get_untracked(),
        ));
        let follow_seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
        effect(move || {
            let seq = st_send.chat_scroll_to_end_seq.get();
            if seq == last_seq.get() {
                return;
            }
            last_seq.set(seq);
            let animated = st_send.chat_scroll_next_animated.replace(false);
            let visible = st_send.panel_mode.get_untracked() == PanelMode::Chat
                && (st_send.active_tab.get_untracked() == MobileTab::Agent
                    || window().width.0 >= 700.0);
            if !visible {
                return;
            }
            follow_send.set(true);
            ignore_send.set(Some(
                std::time::Instant::now()
                    + std::time::Duration::from_millis(if animated { 600 } else { 220 }),
            ));
            list_ref.scroll_to_end(animated);
            let st_reset = st_send.clone();
            spawn(async move {
                if !st_reset.chat_follow_mode.get_untracked() {
                    st_reset.chat_follow_mode.set(true);
                }
                if st_reset.chat_can_jump_bottom.get_untracked() {
                    st_reset.chat_can_jump_bottom.set(false);
                }
                if st_reset.chat_unread_count.get_untracked() != 0 {
                    st_reset.chat_unread_count.set(0);
                }
            });
            let g = follow_seq.get().wrapping_add(1);
            follow_seq.set(g);
            let seq_ref = follow_seq.clone();
            let fl_ref = follow_send.clone();
            let ign_ref = ignore_send.clone();
            spawn(async move {
                timer(std::time::Duration::from_millis(if animated { 320 } else { 80 })).await;
                if seq_ref.get() == g && fl_ref.get() {
                    ign_ref.set(Some(
                        std::time::Instant::now() + std::time::Duration::from_millis(220),
                    ));
                    list_ref.scroll_to_end(false);
                }
            });
        });
    }

    // Re-anchor to the newest row when the floating dock grows asynchronously
    // (via `on_layout`) while the user is already following the end.
    {
        let st_dock = state.clone();
        let prev_dock = std::rc::Rc::new(std::cell::Cell::new(
            st_dock.agent_dock_h.get_untracked(),
        ));
        effect(move || {
            let new_h = st_dock.agent_dock_h.get();
            let old_h = prev_dock.replace(new_h);
            let visible = st_dock.panel_mode.get_untracked() == PanelMode::Chat
                && (st_dock.active_tab.get_untracked() == MobileTab::Agent
                    || window().width.0 >= 700.0);
            if visible && should_follow_dock_growth(old_h, new_h, follow_dock.get()) {
                ignore_dock.set(Some(
                    std::time::Instant::now() + std::time::Duration::from_millis(220),
                ));
                list_ref.scroll_to_end(false);
            }
        });
    }

    // Empty-chat state: agents such as `pi` do not create a transcript file
    // until the first message is sent, so an idle session can legitimately
    // have no rows yet. Show an honest empty placeholder instead of leaving
    // the pane blank (and never keep a "waiting for logs" spinner on top).
    let st_empty = state.clone();
    let empty_state = computed(move || -> Option<(&'static str, &'static str, bool)> {
        let has_rows = chat_rows.with(|(agent_id, _, _, _, rows)| {
            !agent_id.is_empty() && !rows.is_empty()
        });
        if has_rows {
            return None;
        }
        let id = st_empty.active_agent_id.get();
        if id.is_empty() {
            return None;
        }
        let Some((status, transcript_status, is_live, cache_hydrated)) =
            st_empty.agents.with(|list| {
                list.iter().find(|a| a.id == id).map(|a| {
                    (
                        a.status,
                        a.transcript_status.clone(),
                        a.is_live,
                        a.cache_hydrated,
                    )
                })
            })
        else {
            return None;
        };
        if is_live && !cache_hydrated {
            return None;
        }
        if matches!(
            transcript_status,
            TranscriptStatus::Unavailable(_) | TranscriptStatus::ReadFailed(_)
        ) {
            return Some((
                st_empty.t("chat.readErrorTitle"),
                st_empty.t("chat.readErrorSub"),
                true,
            ));
        }
        if matches!(status, AgentStatus::Working | AgentStatus::Blocked) {
            return Some((
                st_empty.t("chat.waitingTitle"),
                st_empty.t("chat.waitingSub"),
                true,
            ));
        }
        if !is_live {
            return Some((
                st_empty.t("chat.emptyCacheTitle"),
                st_empty.t("chat.emptyCacheSub"),
                false,
            ));
        }
        Some((
            st_empty.t("chat.emptyLiveTitle"),
            st_empty.t("chat.emptyLiveSub"),
            true,
        ))
    });

    let empty_opacity = animated_value(0.0);
    {
        let st_anim = state.clone();
        let op = empty_opacity.clone();
        effect(move || {
            let show = empty_state.get().is_some()
                && st_anim.panel_mode.get() == PanelMode::Chat
                && (st_anim.active_tab.get() == MobileTab::Agent
                    || window().width.0 >= 700.0);
            let mode = st_anim.motion_mode.get_untracked();
            if motion_enabled(mode) {
                op.spring(if show { 1.0 } else { 0.0 }, spring_for(mode, "snappy"));
            } else {
                op.set(if show { 1.0 } else { 0.0 });
            }
        });
    }

    let st_empty_ui = state.clone();
    let st_empty_pe = state.clone();
    let st_empty_pb = state.clone();
    let empty_overlay = view()
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .pt(move || {
            px(if tablet {
                86.0
            } else {
                safe_area().top.0 + 86.0
            })
        })
        .pb(move || {
            let extra = if !tablet && keyboard_height().0 <= safe_area().bottom.0 + 0.5 {
                safe_area().bottom.0
            } else {
                0.0
            };
            px(chat_empty_bottom_padding(
                st_empty_pb.agent_dock_h.get(),
                extra,
            ))
        })
        .pointer_events(move || {
            if empty_state.get().is_some()
                && st_empty_pe.panel_mode.get() == PanelMode::Chat
                && (st_empty_pe.active_tab.get() == MobileTab::Agent
                    || window().width.0 >= 700.0)
            {
                PointerEvents::BoxNone
            } else {
                PointerEvents::None
            }
        })
        .bind_opacity(&empty_opacity)
        .child(dynamic(move || {
            let (title, desc, show_terminal) = empty_state.get()?;
            let st_title = st_empty_ui.clone();
            let st_desc = st_empty_ui.clone();
            let st_card = st_empty_ui.clone();
            let mut card = view()
                .items_center()
                .gap(px(8.0))
                .px(px(20.0))
                .py(px(18.0))
                .child(
                    text(title)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(15.0))
                        .text_color(move || st_title.palette.get().foreground),
                )
                .child(
                    text(desc)
                        .text_size(px(12.5))
                        .text_center()
                        .text_color(move || st_desc.palette.get().fg_muted),
                );
            if show_terminal {
                let st_btn = st_empty_ui.clone();
                card = card.child(action_pill(
                    &st_card,
                    st_empty_ui.t("agent.switchTerminal"),
                    PillTone::Primary,
                    true,
                    false,
                    move || st_btn.set_panel_mode(PanelMode::Terminal),
                ));
            }
            Some(content_card(&st_empty_ui, CardRim::Default, card).max_w(px(300.0)))
        }));

    // Subtle grounded context hint when a live session only has 1-2 short
    // messages (e.g. a lone `/rews` command), avoiding a bare black void.
    let st_few_ui = state.clone();
    let st_few_pe = state.clone();
    let st_few_pb = state.clone();
    let few_items_hint = dynamic(move || {
        let count = chat_rows.with(|(agent_id, _, _, _, rows)| {
            if agent_id.is_empty() { 0 } else { rows.len() }
        });
        if count == 0 || count > 2 {
            return None;
        }
        let active = st_few_ui.active_agent.get()?;
        if active.status == AgentStatus::Working {
            return None;
        }
        let heading = active
            .project_cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != ".")
            .map(str::to_owned)
            .or_else(|| active.display_project_name().filter(|s| !s.trim().is_empty() && s.trim() != "."));
        let st_t = st_few_ui.clone();
        let st_d = st_few_ui.clone();
        let st_btn = st_few_ui.clone();
        let _ = &st_few_pe;
        let extra = if !tablet && keyboard_height().0 <= safe_area().bottom.0 + 0.5 {
            safe_area().bottom.0
        } else {
            0.0
        };
        let pb = chat_empty_bottom_padding(st_few_pb.agent_dock_h.get(), extra);
        let mut inner = view().p(px(14.0)).gap(px(6.0)).items_center();
        if let Some(h) = heading {
            inner = inner.child(
                text(h)
                    .font_family(FONT_MONO)
                    .text_size(px(11.0))
                    .number_of_lines(1)
                    .text_color(move || st_t.palette.get().fg_secondary),
            );
        }
        Some(
            view()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(pb))
                .items_center()
                .px(px(24.0))
                .pointer_events(PointerEvents::BoxNone)
                .child(
                    content_card(
                        &st_few_ui,
                        CardRim::Default,
                        inner
                            .child(
                                text(st_few_ui.t("chat.fewItemsHint"))
                                    .text_size(px(12.0))
                                    .text_center()
                                    .text_color(move || st_d.palette.get().fg_muted),
                            )
                            .child(action_pill(
                                &st_few_ui,
                                st_few_ui.t("agent.switchTerminal"),
                                PillTone::Neutral,
                                true,
                                false,
                                move || st_btn.set_panel_mode(PanelMode::Terminal),
                            )),
                    )
                    .max_w(px(300.0)),
                ),
        )
    });

    view()
        .relative()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .px(px(12.0))
        .child(rows)
        .child(empty_overlay)
        .child(few_items_hint)
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(id: &str, status: ToolStatus) -> ChatItem {
        ChatItem::Tool {
            id: id.to_owned(),
            name: "Bash".to_owned(),
            summary: "ls".to_owned(),
            output: Some("out".to_owned()),
            status,
            diff_stats: None,
            file_id: None,
            diff: None,
        }
    }

    fn named_tool(
        id: &str,
        name: &str,
        summary: &str,
        file_id: Option<&str>,
        status: ToolStatus,
        diff_stats: Option<(u32, u32)>,
    ) -> ChatItem {
        ChatItem::Tool {
            id: id.to_owned(),
            name: name.to_owned(),
            summary: summary.to_owned(),
            output: Some("out".to_owned()),
            status,
            diff_stats,
            file_id: file_id.map(str::to_owned),
            diff: None,
        }
    }

    #[test]
    fn minimal_rows_collapse_steps_and_drop_non_errors() {
        let items = vec![
            ChatItem::Thought {
                id: "t1".to_owned(),
                text: "thinking".to_owned(),
                duration: "2s".to_owned(),
            },
            tool("a1", ToolStatus::Done),
            ChatItem::User {
                id: "u1".to_owned(),
                text: "hi".to_owned(),
                time: "10:00".to_owned(),
            },
            ChatItem::Assistant {
                id: "r1".to_owned(),
                text: "hello".to_owned(),
            },
            tool("a2", ToolStatus::Error),
            ChatItem::SystemNote {
                id: "s1".to_owned(),
                text: "普通提示".to_owned(),
            },
            ChatItem::SystemNote {
                id: "s2".to_owned(),
                text: "发送失败：boom".to_owned(),
            },
            ChatItem::RawFallback {
                id: "raw".to_owned(),
                text: "raw".to_owned(),
            },
        ];
        let rows = build_chat_rows(items, SessionDisplayMode::Minimal);
        assert!(matches!(
            &rows[0],
            ChatRow::MinimalGroup { key, items }
                if key == "steps:t1" && items.len() == 2
        ));
        assert!(matches!(&rows[1], ChatRow::Item(ChatItem::User { .. })));
        assert!(matches!(&rows[2], ChatRow::Item(ChatItem::Assistant { .. })));
        assert!(matches!(&rows[3], ChatRow::Item(ChatItem::Tool { status: ToolStatus::Error, .. })));
        assert!(matches!(&rows[4], ChatRow::Item(ChatItem::SystemNote { id, .. }) if id == "s2"));
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].member_ids(), vec!["t1", "a1"]);
    }

    #[test]
    fn balanced_groups_consecutive_same_kind_tools_and_merges_same_file_edits() {
        let items = vec![
            named_tool("r1", "Read", "Read drawer.rs", Some("mobile/src/ui/drawer.rs"), ToolStatus::Done, None),
            named_tool("s1", "Search", "DRAWER_W", None, ToolStatus::Done, None),
            named_tool("r2", "Read", "Read anim.rs", Some("mobile/src/anim.rs"), ToolStatus::Done, None),
            named_tool("r3", "Read", "Read lib.rs", Some("mobile/src/lib.rs"), ToolStatus::Running, None),
            named_tool("e1", "Edit", "mobile/src/ui/drawer.rs", Some("mobile/src/ui/drawer.rs"), ToolStatus::Done, Some((10, 4))),
            named_tool("e2", "Edit", "mobile/src/ui/drawer.rs", Some("mobile/src/ui/drawer.rs"), ToolStatus::Done, Some((5, 2))),
            named_tool("e3", "Edit", "mobile/src/anim.rs", Some("mobile/src/anim.rs"), ToolStatus::Done, Some((1, 1))),
            named_tool("b1", "Bash", "cargo test", None, ToolStatus::Done, None),
            named_tool("b2", "Bash", "cargo build", None, ToolStatus::Running, None),
        ];
        let rows = build_chat_rows(items, SessionDisplayMode::Balanced);
        let keys: Vec<String> = rows.iter().map(ChatRow::key).collect();
        assert_eq!(
            keys,
            vec!["read:r1", "search:s1", "read:r2", "edit:e1", "bash:b1"]
        );
        assert!(matches!(&rows[0], ChatRow::ToolGroup { kind: ToolGroupKind::Read, items, .. } if items.len() == 1));
        assert!(matches!(&rows[1], ChatRow::ToolGroup { kind: ToolGroupKind::Search, items, .. } if items.len() == 1));
        assert!(matches!(&rows[2], ChatRow::ToolGroup { kind: ToolGroupKind::Read, items, .. } if items.len() == 2));
        assert!(matches!(&rows[3], ChatRow::ToolGroup { kind: ToolGroupKind::EditWrite, items, .. } if items.len() == 3));
        assert!(matches!(&rows[4], ChatRow::ToolGroup { kind: ToolGroupKind::Bash, items, .. } if items.len() == 2));

        let ChatRow::ToolGroup { items: read_items, .. } = &rows[2] else {
            unreachable!()
        };
        assert_eq!(format_agy_read_summary(read_items), "正在读取 anim.rs, lib.rs");

        // Edit/Write rows inside the group card merge consecutive same-file
        // edits (from Running onward) and keep different files as separate rows.
        let ChatRow::ToolGroup { items: edit_items, .. } = &rows[3] else {
            unreachable!()
        };
        let edit_rows = build_tool_group_rows(ToolGroupKind::EditWrite, edit_items);
        assert_eq!(edit_rows.len(), 2);
        assert_eq!(edit_rows[0].count, 2);
        assert_eq!(edit_rows[0].diff_stats, Some((15, 6)));
        assert_eq!(edit_rows[1].count, 1);
        assert_eq!(edit_rows[1].diff_stats, Some((1, 1)));

        let ChatRow::ToolGroup { items: bash_items, .. } = &rows[4] else {
            unreachable!()
        };
        let bash_rows = build_tool_group_rows(ToolGroupKind::Bash, bash_items);
        assert_eq!(bash_rows.len(), 2);
        assert!(bash_rows.iter().all(|row| row.count == 1));
    }

    #[test]
    fn balanced_rows_keep_keys_and_order_while_tools_settle() {
        let running = vec![
            named_tool("r1", "Read", "a.rs", Some("src/a.rs"), ToolStatus::Running, None),
            named_tool("b1", "Bash", "cargo build", None, ToolStatus::Running, None),
            named_tool("r2", "Read", "b.rs", Some("src/b.rs"), ToolStatus::Running, None),
        ];
        let done = vec![
            named_tool("r1", "Read", "a.rs", Some("src/a.rs"), ToolStatus::Done, None),
            named_tool("b1", "Bash", "cargo build", None, ToolStatus::Done, None),
            named_tool("r2", "Read", "b.rs", Some("src/b.rs"), ToolStatus::Done, None),
        ];
        let before = build_chat_rows(running, SessionDisplayMode::Balanced);
        let after = build_chat_rows(done, SessionDisplayMode::Balanced);
        let keys_before: Vec<String> = before.iter().map(ChatRow::key).collect();
        let keys_after: Vec<String> = after.iter().map(ChatRow::key).collect();
        assert_eq!(keys_before, vec!["read:r1", "bash:b1", "read:r2"]);
        assert_eq!(keys_before, keys_after);
        for rows in [&before, &after] {
            assert!(matches!(&rows[0], ChatRow::ToolGroup { kind: ToolGroupKind::Read, .. }));
            assert!(matches!(&rows[1], ChatRow::ToolGroup { kind: ToolGroupKind::Bash, .. }));
            assert!(matches!(&rows[2], ChatRow::ToolGroup { kind: ToolGroupKind::Read, .. }));
        }

        // Consecutive same-kind tools grow in place: same group key before and
        // after completion, and an empty assistant message is a transparent
        // bridge that does not split the run.
        let before_group = build_chat_rows(
            vec![
                named_tool("r1", "Read", "a.rs", Some("src/a.rs"), ToolStatus::Running, None),
                named_tool("r2", "Read", "b.rs", Some("src/b.rs"), ToolStatus::Running, None),
            ],
            SessionDisplayMode::Balanced,
        );
        let after_group = build_chat_rows(
            vec![
                named_tool("r1", "Read", "a.rs", Some("src/a.rs"), ToolStatus::Done, None),
                ChatItem::Assistant {
                    id: "empty".to_owned(),
                    text: "  ".to_owned(),
                },
                named_tool("r2", "Read", "b.rs", Some("src/b.rs"), ToolStatus::Done, None),
            ],
            SessionDisplayMode::Balanced,
        );
        assert_eq!(before_group.len(), 1);
        assert_eq!(after_group.len(), 1);
        assert_eq!(before_group[0].key(), "read:r1");
        assert_eq!(after_group[0].key(), "read:r1");
        assert!(matches!(&after_group[0], ChatRow::ToolGroup { items, .. } if items.len() == 2));

        // Running -> Done edit keeps the same group key and merges into one row.
        let before_edit = build_chat_rows(
            vec![
                named_tool("e1", "Edit", "src/a.rs", Some("src/a.rs"), ToolStatus::Running, Some((2, 1))),
                named_tool("e2", "Edit", "src/a.rs", Some("src/a.rs"), ToolStatus::Running, Some((3, 0))),
            ],
            SessionDisplayMode::Balanced,
        );
        let after_edit = build_chat_rows(
            vec![
                named_tool("e1", "Edit", "src/a.rs", Some("src/a.rs"), ToolStatus::Done, Some((2, 1))),
                named_tool("e2", "Edit", "src/a.rs", Some("src/a.rs"), ToolStatus::Done, Some((3, 0))),
            ],
            SessionDisplayMode::Balanced,
        );
        assert_eq!(before_edit[0].key(), "edit:e1");
        assert_eq!(after_edit[0].key(), "edit:e1");
        let ChatRow::ToolGroup { items, .. } = &after_edit[0] else {
            unreachable!()
        };
        let rows = build_tool_group_rows(ToolGroupKind::EditWrite, items);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].count, 2);
        assert_eq!(rows[0].diff_stats, Some((5, 1)));
    }

    #[test]
    fn agy_read_summary_dedupes_and_minimal_summary_counts() {
        let items = vec![
            named_tool("r1", "Read", "src/lib.rs", Some("src/lib.rs"), ToolStatus::Done, None),
            named_tool("r2", "Read", "mobile/src/lib.rs", Some("mobile/src/lib.rs"), ToolStatus::Done, None),
            named_tool("r3", "Read", "mobile/src/lib.rs", Some("mobile/src/lib.rs"), ToolStatus::Done, None),
        ];
        assert_eq!(format_agy_read_summary(&items), "已读取 lib.rs");

        let mixed = vec![
            named_tool("r1", "Read", "a.rs", Some("a.rs"), ToolStatus::Done, None),
            named_tool("r2", "Read", "b.rs", Some("b.rs"), ToolStatus::Error, None),
        ];
        assert_eq!(format_agy_read_summary(&mixed), "已读取 a.rs, b.rs · 1 失败");
        let all_error = vec![
            named_tool("r1", "Read", "a.rs", Some("a.rs"), ToolStatus::Error, None),
        ];
        assert_eq!(format_agy_read_summary(&all_error), "读取失败 a.rs");

        let min_items = vec![
            named_tool("r1", "Read", "a.rs", Some("a.rs"), ToolStatus::Done, None),
            named_tool("e1", "Edit", "b.rs", Some("b.rs"), ToolStatus::Done, Some((12, 3))),
            named_tool("b1", "Bash", "cargo check", None, ToolStatus::Done, None),
        ];
        assert_eq!(format_minimal_summary(&min_items), "读 1 · 改 1 · 命令 1  +12 -3");
    }

    #[test]
    fn detailed_keeps_all_items_and_tail_preview_keeps_error_end() {
        let items = vec![
            tool("a1", ToolStatus::Done),
            ChatItem::RawFallback {
                id: "raw".to_owned(),
                text: "raw".to_owned(),
            },
        ];
        assert_eq!(build_chat_rows(items, SessionDisplayMode::Detailed).len(), 2);
        assert_eq!(
            output_preview_tail("l1\nl2\nl3\nl4\nl5\nl6\nl7\nerr!", 3),
            "…\nl6\nl7\nerr!"
        );
    }

    #[test]
    fn chat_follow_state_machine_and_tail_sig() {
        assert_eq!(distance_from_end(800.0, 600.0, 1400.0), 0.0);
        assert_eq!(distance_from_end(650.0, 600.0, 1400.0), 150.0);
        // Hysteresis: slight upward nudge stays anchored; real drag detaches;
        // coasting back inside reattach threshold automatically resumes.
        assert!(next_follow_state(true, 110.0, true));
        assert!(next_follow_state(true, 220.0, false));
        assert!(!next_follow_state(true, 150.0, true));
        assert!(!next_follow_state(false, 120.0, true));
        assert!(next_follow_state(false, 96.0, false));
        assert!(next_follow_state(false, 20.0, true));

        let rows_a = build_chat_rows(
            vec![ChatItem::Assistant {
                id: "a1".to_owned(),
                text: "hel".to_owned(),
            }],
            SessionDisplayMode::Balanced,
        );
        let rows_b = build_chat_rows(
            vec![ChatItem::Assistant {
                id: "a1".to_owned(),
                text: "hello world".to_owned(),
            }],
            SessionDisplayMode::Balanced,
        );
        let sig_a = chat_tail_sig(&rows_a);
        let sig_b = chat_tail_sig(&rows_b);
        assert_eq!(sig_a.row_count, sig_b.row_count);
        assert_eq!(sig_a.last_key, sig_b.last_key);
        assert_ne!(sig_a, sig_b);
        assert_eq!(unread_delta(&sig_a, &sig_b, 0), 1);
        assert_eq!(unread_delta(&sig_a, &sig_b, 2), 0);

        let rows_g1 = build_chat_rows(
            vec![named_tool("r1", "Read", "a.rs", Some("a.rs"), ToolStatus::Running, None)],
            SessionDisplayMode::Balanced,
        );
        let rows_g2 = build_chat_rows(
            vec![
                named_tool("r1", "Read", "a.rs", Some("a.rs"), ToolStatus::Done, None),
                named_tool("r2", "Read", "b.rs", Some("b.rs"), ToolStatus::Running, None),
            ],
            SessionDisplayMode::Balanced,
        );
        let sg1 = chat_tail_sig(&rows_g1);
        let sg2 = chat_tail_sig(&rows_g2);
        assert_eq!(sg1.row_count, sg2.row_count);
        assert_eq!(sg1.last_key, sg2.last_key);
        assert_eq!(unread_delta(&sg1, &sg2, 0), 1);
        assert_eq!(unread_delta(&sg1, &sg2, 3), 1);
    }

    #[test]
    fn dock_padding_and_follow_growth_helpers() {
        assert_eq!(chat_list_bottom_padding(0.0, 0.0), 108.0);
        assert_eq!(chat_list_bottom_padding(88.0, 0.0), 118.0);
        assert_eq!(chat_list_bottom_padding(88.0, 24.0), 142.0);
        assert_eq!(chat_empty_bottom_padding(0.0, 0.0), 116.0);
        assert_eq!(chat_empty_bottom_padding(120.0, 24.0), 178.0);
        assert!(should_follow_dock_growth(68.0, 108.0, true));
        assert!(!should_follow_dock_growth(68.0, 68.5, true));
        assert!(!should_follow_dock_growth(108.0, 68.0, true));
        assert!(!should_follow_dock_growth(68.0, 120.0, false));
    }

    #[test]
    fn resolves_and_extracts_row_image_paths() {
        assert_eq!(
            resolve_image_path(Some("/home/dev/app"), "./out/../shot.png"),
            "/home/dev/app/shot.png"
        );
        assert_eq!(
            resolve_image_path(Some("D:\\repo\\sub"), "..\\assets\\pic.webp"),
            "D:\\repo\\assets\\pic.webp"
        );
        assert_eq!(
            resolve_image_path(Some("/home/dev/app"), "/tmp/direct.png"),
            "/tmp/direct.png"
        );

        let row = ChatRow::Item(ChatItem::Tool {
            id: "t1".into(),
            name: "Read".into(),
            summary: "Read ./out/card.png".into(),
            output: None,
            status: ToolStatus::Done,
            diff_stats: None,
            file_id: Some("./out/card.png".into()),
            diff: None,
        });
        assert_eq!(
            extract_image_paths_from_row(&row, Some("/home/dev/app")),
            vec!["/home/dev/app/out/card.png".to_owned()]
        );

        let thought = ChatRow::Item(ChatItem::Thought {
            id: "th1".into(),
            text: "Maybe inspect /tmp/noise.png later".into(),
            duration: "1s".into(),
        });
        assert!(extract_image_paths_from_row(&thought, Some("/home/dev/app")).is_empty());
    }
}
