//! Chat transcript: iMessage-blue user bubbles, collapsible thinking pills,
//! tool call cards with diff stats and expandable output, and assistant text.

use nsh_core::prelude::*;
use nsh_core::{LayoutAnimation, LayoutTransition};

use crate::models::{
    AgentStatus, ChatItem, MobileTab, PanelMode, SessionDisplayMode, ToolStatus, TranscriptStatus,
};
use crate::state::AppState;
use crate::theme::{
    FONT_MONO, HOVER_MS, allow_box_shadows, motion_enabled, radius, rgba_u8, scaled_ms,
    spring_for, with_alpha,
};
use crate::ui::icons::{IconName, icon};
use crate::ui::status_indicator::{
    INDICATOR_FPS, PULSE_EASE, PULSE_MS, working_card_glow, working_shimmer_line,
};
use crate::ui::{CardRim, PillTone, action_pill, box_shadow, content_card};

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

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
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
/// consecutive `read` run nor separate two agy tool rows.
fn is_transparent_chat_item(item: &ChatItem) -> bool {
    match item {
        ChatItem::Assistant { text, .. } => text.trim().is_empty(),
        _ => false,
    }
}

/// A read that can join the agy merged-read run: any non-error read
/// (including Running) is mergeable from its first frame, so completing it
/// never folds a standalone row into a group.
fn is_mergeable_read(item: &ChatItem) -> bool {
    matches!(
        item,
        ChatItem::Tool { name, status, .. }
            if tool_group_kind(name) == ToolGroupKind::Read && *status != ToolStatus::Error
    )
}

fn is_write_tool(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "write" | "write_file" | "write_to_file"
    )
}

/// Collapse a shell command to one line, like agy's `compactCommand`.
fn compact_agy_command(raw: &str) -> String {
    let mut text = raw
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ; ");
    // Strip noisy leading `cd dir &&` / `chdir dir;` prefixes (best effort).
    for _ in 0..4 {
        let lower = text.to_ascii_lowercase();
        let rest = if lower.starts_with("cd ") || lower.starts_with("chdir ") {
            text.find("&&")
                .map(|i| text[i + 2..].trim())
                .or_else(|| text.find(';').map(|i| text[i + 1..].trim()))
        } else {
            None
        };
        match rest {
            Some(next) if !next.is_empty() && next != text => text = next.to_owned(),
            _ => break,
        }
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Last-line error summary in agy style (`exit 1 · reason` or the last error
/// line). Used as the compact suffix on a failed collapsed row.
fn compact_agy_error(raw: &str) -> String {
    let lines: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let Some(last) = lines.last().copied() else {
        return String::new();
    };
    let code = last
        .strip_prefix("Command exited with code ")
        .or_else(|| last.strip_prefix("Command exited with exit code "))
        .or_else(|| last.strip_prefix("Process exited with code "))
        .and_then(|rest| {
            rest.trim_end_matches('.')
                .split_whitespace()
                .next()
                .filter(|token| token.chars().all(|c| c.is_ascii_digit()))
        });
    let out = if let Some(code) = code {
        let reason = lines
            .get(lines.len().saturating_sub(2))
            .copied()
            .filter(|line| !line.eq_ignore_ascii_case(last));
        match reason {
            Some(reason) => format!("exit {code} · {reason}"),
            None => format!("exit {code}"),
        }
    } else {
        last.to_owned()
    };
    truncate_chars(out.trim(), 80)
}

fn agy_error_detail(item: &ChatItem) -> Option<String> {
    let ChatItem::Tool {
        status: ToolStatus::Error,
        output,
        summary,
        ..
    } = item
    else {
        return None;
    };
    let raw = output
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(summary.as_str());
    let detail = compact_agy_error(raw);
    (!detail.is_empty()).then_some(detail)
}

fn agy_tool_verb(name: &str, status: ToolStatus) -> &'static str {
    match tool_group_kind(name) {
        ToolGroupKind::Read => match status {
            ToolStatus::Running => "正在读取",
            ToolStatus::Error => "读取失败",
            ToolStatus::Done => "已读取",
        },
        ToolGroupKind::Search => match status {
            ToolStatus::Running => "正在搜索",
            ToolStatus::Error => "搜索失败",
            ToolStatus::Done => "已搜索",
        },
        ToolGroupKind::Bash => match status {
            ToolStatus::Running => "正在运行",
            ToolStatus::Error => "运行失败",
            ToolStatus::Done => "已运行",
        },
        ToolGroupKind::EditWrite => {
            if is_write_tool(name) {
                match status {
                    ToolStatus::Running => "正在创建",
                    ToolStatus::Error => "创建失败",
                    ToolStatus::Done => "已创建",
                }
            } else {
                match status {
                    ToolStatus::Running => "正在编辑",
                    ToolStatus::Error => "编辑失败",
                    ToolStatus::Done => "已编辑",
                }
            }
        }
        ToolGroupKind::Other => match status {
            ToolStatus::Running => "正在执行",
            ToolStatus::Error => "执行失败",
            ToolStatus::Done => "已执行",
        },
    }
}

fn agy_tool_target(name: &str, file_id: Option<&str>, summary: &str) -> String {
    match tool_group_kind(name) {
        ToolGroupKind::Read | ToolGroupKind::EditWrite => {
            tool_display_target(name, file_id, summary)
        }
        ToolGroupKind::Bash => {
            let compact = compact_agy_command(summary);
            if compact.is_empty() {
                "shell".to_owned()
            } else {
                compact
            }
        }
        ToolGroupKind::Other => {
            let line = single_line_summary(summary);
            let trimmed_name = name.trim();
            if line.is_empty() {
                if trimmed_name.is_empty() {
                    "工具".to_owned()
                } else {
                    trimmed_name.to_owned()
                }
            } else if !trimmed_name.is_empty()
                && !trimmed_name.eq_ignore_ascii_case("Tool")
                && !line.eq_ignore_ascii_case(trimmed_name)
            {
                format!("{trimmed_name} {line}")
            } else {
                line
            }
        }
        _ => {
            let line = single_line_summary(summary);
            if line.is_empty() {
                name.trim().to_owned()
            } else {
                line
            }
        }
    }
}

/// agy-style merged read header parts: whether any read is still Running and
/// the unique basename list (first three inline, `等 N 个文件` for the rest).
fn agy_read_parts(items: &[ChatItem]) -> (bool, String) {
    let running = items.iter().any(|item| {
        matches!(
            item,
            ChatItem::Tool {
                status: ToolStatus::Running,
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
        return (running, String::new());
    }
    let total = names.len();
    let shown = names.into_iter().take(3).collect::<Vec<_>>().join(", ");
    let target = if total > 3 {
        format!("{shown} 等 {total} 个文件")
    } else {
        shown
    };
    (running, target)
}

fn format_agy_read_summary(items: &[ChatItem]) -> String {
    let (running, target) = agy_read_parts(items);
    let verb = if running { "正在读取" } else { "已读取" };
    if target.is_empty() {
        verb.to_owned()
    } else {
        format!("{verb} {target}")
    }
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
    /// Consecutive mergeable `read` calls rendered as one agy-style timeline
    /// row (head key = first read item id). Membership only appends at the
    /// tail as streaming progresses, so the row key/height stay stable from
    /// Running to Done.
    ReadGroup {
        key: String,
        items: Vec<ChatItem>,
    },
}

impl ChatRow {
    fn key(&self) -> String {
        match self {
            Self::Item(item) => item.id().to_owned(),
            Self::MinimalGroup { key, .. } | Self::ReadGroup { key, .. } => key.clone(),
        }
    }

    /// Underlying `ChatItem` ids represented by this row so a streaming row
    /// whose membership grows does not replay a fresh entrance bounce.
    fn member_ids(&self) -> Vec<String> {
        match self {
            Self::Item(item) => vec![item.id().to_owned()],
            Self::MinimalGroup { items, .. } | Self::ReadGroup { items, .. } => {
                items.iter().map(|i| i.id().to_owned()).collect()
            }
        }
    }

    /// Tool timeline rows (`Tool` item or merged read run) are tightened
    /// together in Balanced mode like agy's tool block.
    fn is_agy_tool_row(&self) -> bool {
        matches!(
            self,
            Self::ReadGroup { .. } | Self::Item(ChatItem::Tool { .. })
        )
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

fn flush_read_group(run: &mut Vec<ChatItem>, out: &mut Vec<ChatRow>) {
    if run.is_empty() {
        return;
    }
    let key = format!("read:{}", run[0].id());
    let items = std::mem::take(run);
    out.push(ChatRow::ReadGroup { key, items });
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

    // Balanced follows pi-copilot-style's `agy` timeline:
    // - every tool call stays its own stable row (Running -> Done/Error only
    //   updates marker/verb in place, never folds into a group);
    // - only consecutive mergeable `read` calls merge into one ReadGroup row,
    //   starting from their first Running frame;
    // - chronological order is preserved (no bucket reordering);
    // - empty assistant messages are transparent bridges and render nothing.
    let mut read_run: Vec<ChatItem> = Vec::new();
    for item in items {
        if is_transparent_chat_item(&item) {
            continue;
        }
        if is_mergeable_read(&item) {
            read_run.push(item);
            continue;
        }
        flush_read_group(&mut read_run, &mut out);
        out.push(ChatRow::Item(item));
    }
    flush_read_group(&mut read_run, &mut out);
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
            let bg = if p.dark {
                rgba_u8(255, 255, 255, 0.04)
            } else {
                rgba_u8(15, 23, 42, 0.035)
            };
            s.bg(bg).border_color(p.separator)
        })
        .transition()
        .duration(move || scaled_ms(st_motion.motion_mode.get(), HOVER_MS))
        .ease_bezier(0.22, 1.0, 0.36, 1.0)
        .active(|s| s.scale(0.97))
        .child(icon(lead_icon, 11.5, move || {
            st_icon.palette.get().fg_muted
        }))
        .child(
            text(label)
                .text_size(px(11.5))
                .line_height(px(15.0))
                .number_of_lines(1)
                .flex_shrink_1()
                .min_w(px(0.0))
                .text_color(move || st_text.palette.get().fg_secondary),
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
    let header = compact_group_pill_row(state, None, label, Some(&progress), move || {
        st_press.toggle_minimal_group(&key_toggle);
    });
    let col = view()
        .w(relative(1.0))
        .items_start()
        .child(header)
        .child(body);
    wrap_enter(state, col, animate)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AgyMarker {
    Done,
    Running,
    Error,
}

impl AgyMarker {
    fn glyph(self) -> &'static str {
        match self {
            Self::Done => "•",
            Self::Running => "◦",
            Self::Error => "✗",
        }
    }
}

/// Fixed-width agy timeline marker column (done dim dot / running accent dot
/// with subtle pulse / error cross). Keeping the column width constant means
/// status transitions never shift the row text or height.
fn agy_marker_view(state: &AppState, marker: AgyMarker) -> AnyElement {
    let st = state.clone();
    dynamic(move || {
        let p = st.palette.get();
        let mode = st.motion_mode.get();
        let visible = st.panel_mode.get() == PanelMode::Chat
            && (st.active_tab.get() == MobileTab::Agent || window().width.0 >= 700.0);
        let animate = motion_enabled(mode) && st.app_active.get() && visible;
        let color = match marker {
            AgyMarker::Done => p.fg_dim,
            AgyMarker::Running => p.working,
            AgyMarker::Error => p.error,
        };
        let mut marker_el = view()
            .w(px(14.0))
            .items_center()
            .justify_center()
            .child(
                text(marker.glyph())
                    .font_family(FONT_MONO)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(12.0))
                    .text_color(color),
            );
        if marker == AgyMarker::Running && animate {
            marker_el = marker_el.animation(
                KeyframeAnimation::new(Keyframes::Pulse)
                    .duration(PULSE_MS)
                    .easing(PULSE_EASE)
                    .frame_rate(INDICATOR_FPS),
            );
        }
        marker_el.into_element()
    })
    .into_element()
}

/// One agy-style timeline row: fixed 32px height, borderless, `marker + verb +
/// target + diff stats + optional error suffix + chevron`. Running/Done/Error
/// only swap marker/verb/color in place, never the row type or height.
#[allow(clippy::too_many_arguments)]
fn agy_row_view(
    state: &AppState,
    marker: AgyMarker,
    verb: &str,
    target: &str,
    diff_stats: Option<(u32, u32)>,
    error_suffix: Option<&str>,
    expand_progress: Option<&AnimatedValue>,
    indent: f32,
    label: String,
    on_press: impl Fn() + 'static,
) -> View {
    let st_verb = state.clone();
    let st_target = state.clone();
    let st_diff_add = state.clone();
    let st_diff_del = state.clone();
    let st_err = state.clone();
    let st_chev = state.clone();
    let st_motion = state.clone();
    let verb_owned = verb.to_owned();
    let target_owned = target.to_owned();
    let error_owned = error_suffix.map(str::to_owned);
    let chevron_icon = icon(IconName::ChevronRight, 11.5, move || {
        st_chev.palette.get().fg_dim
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
    let mut row = view()
        .role(AccessibilityRole::Button)
        .label(label)
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .h(px(32.0))
        .w(relative(1.0))
        .pl(px(indent))
        .pr(px(4.0))
        .on_press(on_press)
        .transition()
        .duration(move || scaled_ms(st_motion.motion_mode.get(), HOVER_MS))
        .ease_bezier(0.22, 1.0, 0.36, 1.0)
        .active(|s| s.opacity(0.72))
        .child(agy_marker_view(state, marker))
        .child(
            text(verb_owned)
                .font_family(FONT_MONO)
                .font_weight(FontWeight::MEDIUM)
                .flex_shrink_0()
                .text_size(px(12.0))
                .text_color(move || st_verb.palette.get().fg_secondary),
        )
        .child(
            text(target_owned)
                .font_family(FONT_MONO)
                .flex_1()
                .min_w(px(0.0))
                .number_of_lines(1)
                .text_size(px(12.0))
                .text_color(move || st_target.palette.get().fg_muted),
        );
    if let Some((add, del)) = diff_stats {
        if add > 0 {
            row = row.child(
                text(format!("+{add}"))
                    .font_family(FONT_MONO)
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(move || st_diff_add.palette.get().git_add),
            );
        }
        if del > 0 {
            row = row.child(
                text(format!("-{del}"))
                    .font_family(FONT_MONO)
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(move || st_diff_del.palette.get().git_del),
            );
        }
    }
    if let Some(detail) = error_owned {
        row = row.child(
            text(format!("({detail})"))
                .font_family(FONT_MONO)
                .flex_shrink_1()
                .min_w(px(0.0))
                .number_of_lines(1)
                .text_size(px(11.0))
                .text_color(move || st_err.palette.get().error),
        );
    }
    row.child(chevron)
}

fn agy_tool_row(
    state: &AppState,
    item: &ChatItem,
    indent: f32,
    animate: bool,
) -> View {
    let ChatItem::Tool {
        name,
        summary,
        status,
        diff_stats,
        file_id,
        ..
    } = item
    else {
        return view();
    };
    let status = *status;
    let marker = match status {
        ToolStatus::Running => AgyMarker::Running,
        ToolStatus::Error => AgyMarker::Error,
        ToolStatus::Done => AgyMarker::Done,
    };
    let verb = agy_tool_verb(name, status);
    let target = agy_tool_target(name, file_id.as_deref(), summary);
    let detail = agy_error_detail(item);
    let label = match &detail {
        Some(detail) => format!("{verb} {target} ({detail})"),
        None => format!("{verb} {target}"),
    };
    let st_open = state.clone();
    let item_owned = item.clone();
    let row = agy_row_view(
        state,
        marker,
        verb,
        &target,
        *diff_stats,
        detail.as_deref(),
        None,
        indent,
        label,
        move || open_tool_detail(&st_open, &item_owned),
    );
    wrap_enter(state, row, animate)
}

/// Balanced-mode thought row in agy style: a single muted `思考中… / 思考 · 3s`
/// line (no pill/card), still tappable to expand the reasoning text.
fn agy_thought_row(
    state: &AppState,
    id: &str,
    thought_text: &str,
    duration: &str,
    latest: bool,
    animate: bool,
) -> View {
    let id_owned = id.to_owned();
    let st_open = state.clone();
    let open_id = id_owned.clone();
    let st_body = state.clone();
    let thought_body_text = thought_text.to_owned();
    let initial_open = state.thought_is_open_untracked(&id_owned, false);
    let (progress, body) = collapsible_reveal(
        state,
        initial_open,
        move || st_open.thought_is_open(&open_id, false),
        move || {
            let st_text = st_body.clone();
            let text_value = thought_body_text.clone();
            view()
                .w(relative(1.0))
                .pl(px(18.0))
                .pr(px(4.0))
                .pb(px(6.0))
                .pt(px(2.0))
                .child(
                    text(text_value)
                        .text_size(px(12.0))
                        .line_height(px(18.0))
                        .text_color(move || st_text.palette.get().fg_muted),
                )
        },
    );
    let dur = duration.trim();
    let label = if !dur.is_empty() && dur != "—" {
        format!("思考 · {dur}")
    } else if latest {
        "思考中…".to_owned()
    } else {
        "思考".to_owned()
    };
    let st_press = state.clone();
    let key_toggle = id_owned.clone();
    let st_chev = state.clone();
    let st_text = state.clone();
    let st_motion = state.clone();
    let row = view()
        .role(AccessibilityRole::Button)
        .label("思考过程")
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .h(px(32.0))
        .w(relative(1.0))
        .pl(px(2.0))
        .pr(px(4.0))
        .on_press(move || st_press.toggle_thought(&key_toggle, false))
        .transition()
        .duration(move || scaled_ms(st_motion.motion_mode.get(), HOVER_MS))
        .ease_bezier(0.22, 1.0, 0.36, 1.0)
        .active(|s| s.opacity(0.72))
        .child(
            view()
                .w(px(14.0))
                .items_center()
                .justify_center()
                .bind_rotate(&progress.interpolate(&[0.0, 1.0], &[0.0, 90.0]))
                .child(icon(IconName::ChevronRight, 11.5, move || {
                    st_chev.palette.get().fg_dim
                })),
        )
        .child(
            text(label)
                .flex_1()
                .min_w(px(0.0))
                .number_of_lines(1)
                .text_size(px(12.0))
                .text_color(move || st_text.palette.get().fg_muted),
        );
    wrap_enter(
        state,
        view()
            .w(relative(1.0))
            .items_start()
            .child(row)
            .child(body),
        animate,
    )
}

fn read_group_block(
    state: &AppState,
    key: &str,
    items: &[ChatItem],
    animate: bool,
) -> View {
    if items.len() == 1 {
        // A single read stays the same agy tool row; when a second consecutive
        // read arrives it extends this same `read:<first_id>` row in place.
        return agy_tool_row(state, &items[0], 2.0, animate);
    }
    let (running, target) = agy_read_parts(items);
    let verb = if running { "正在读取" } else { "已读取" };
    let label = format_agy_read_summary(items);
    let marker = if running {
        AgyMarker::Running
    } else {
        AgyMarker::Done
    };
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
            let st = st_body.clone();
            let mut col = view()
                .w(relative(1.0))
                .flex_col()
                .gap(px(2.0))
                .pt(px(2.0))
                .pl(px(8.0));
            for item in &items_body {
                col = col.child(agy_tool_row(&st, item, 6.0, false));
            }
            col
        },
    );
    let header = agy_row_view(
        state,
        marker,
        verb,
        &target,
        None,
        None,
        Some(&progress),
        2.0,
        label,
        move || st_press.toggle_minimal_group(&key_toggle),
    );
    wrap_enter(
        state,
        view()
            .w(relative(1.0))
            .items_start()
            .child(header)
            .child(body),
        animate,
    )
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
            if mode == SessionDisplayMode::Balanced {
                return agy_thought_row(
                    state,
                    id,
                    thought_text,
                    duration,
                    latest_thought_id == Some(id.as_str()),
                    animate,
                );
            }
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
            if mode == SessionDisplayMode::Balanced {
                return agy_tool_row(state, item, 2.0, animate);
            }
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

pub fn chat_view(state: &AppState) -> AnyElement {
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
    let rows = nsh_core::element::list(
        move || chat_rows.with(|(_, _, _, _, rows)| rows.len()),
        move |at: Position| {
            let st = st_list.clone();
            let row = computed(move || {
                chat_rows.with(|(agent_id, mode, render_md, latest_thought_id, rows)| {
                    let current = rows.get(at.index()).cloned();
                    // agy-style tool blocks are tight (4px); any boundary
                    // involving a message/thought keeps the normal 12px gap.
                    let top_gap = if *mode == SessionDisplayMode::Balanced {
                        match at.index().checked_sub(1).and_then(|i| rows.get(i)) {
                            None => 0.0,
                            Some(prev) => {
                                let cur_tool =
                                    current.as_ref().is_some_and(ChatRow::is_agy_tool_row);
                                if prev.is_agy_tool_row() && cur_tool {
                                    4.0
                                } else {
                                    12.0
                                }
                            }
                        }
                    } else {
                        0.0
                    };
                    (
                        agent_id.clone(),
                        *mode,
                        *render_md,
                        latest_thought_id.clone(),
                        current,
                        top_gap,
                    )
                })
            });
            dynamic(move || {
                let (agent_id, mode, _render_md, latest_thought_id, row, top_gap) = row.get();
                let row = row?;
                // Only rows with previously unseen items play the entrance
                // animation: stable row keys mean Running -> Done updates and
                // newly appended read-run members never replay an entrance.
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
                let content: AnyElement = match row {
                    ChatRow::Item(item) => {
                        chat_block(&st, &item, animate, mode, latest_thought_id.as_deref())
                            .into_element()
                    }
                    ChatRow::MinimalGroup { key, items } => {
                        minimal_group_block(&st, &key, &items, animate).into_element()
                    }
                    ChatRow::ReadGroup { key, items } => {
                        read_group_block(&st, &key, &items, animate).into_element()
                    }
                };
                Some(if mode == SessionDisplayMode::Balanced && top_gap > 0.0 {
                    view()
                        .w(relative(1.0))
                        .pt(px(top_gap))
                        .child(content)
                        .into_element()
                } else {
                    content
                })
            })
        },
    )
    .key_at(move |index| {
        chat_rows.with(|(_, _, _, _, rows)| rows.get(index).map(ChatRow::key).unwrap_or_default())
    })
    .estimated_item_size(px(96.0))
    .initial_scroll_at_end()
    // Follow content growth immediately (no animated catch-up, which made
    // streaming output visibly slide back to earlier rows) and keep rows
    // scrolling underneath the floating top bar and quick tab strip.
    .follow_end(px(96.0))
    .scrollbar(false)
    .flex_1()
    .content_inset(EdgeInsets {
        // Top bar (38pt) + gap (6pt) + quick tab strip (30pt) + breathing room.
        top: px(if window().width.0 >= 700.0 { 88.0 } else { 86.0 }),
        right: px(0.0),
        bottom: px(0.0),
        left: px(0.0),
    })
    .content_padding_top(px(0.0))
    .content_padding_bottom(move || {
        // Reserve room for the floating dock (`bottom_dock`'s `pb(10.0)` +
        // `chat_dock` including status pill + breathing room) plus the
        // debounced keyboard lift so IME animations never relayout the list.
        px((st_dock_pb.agent_dock_h.get() + st_dock_pb.settled_keyboard_lift.get() + 34.0)
            .max(116.0))
    })
    .content_padding_x(px(0.0))
    .row_gap(move || {
        let st = st_gap.clone();
        px(match st.session_display_mode.get() {
            SessionDisplayMode::Minimal => 8.0,
            // Balanced rows carry their own agy top gap (tight 4px inside a
            // tool block, 12px across message/thought boundaries).
            SessionDisplayMode::Balanced => 0.0,
            SessionDisplayMode::Detailed => 14.0,
        })
    })
    .keyboard_dismiss_mode(KeyboardDismissMode::Interactive)
    .element_ref(&list_ref);

    // Jump to the newest message when switching sessions or when the active
    // session's transcript first loads. Also keep following the bottom briefly
    // after entering so an asynchronously mounted status pill (`Working` /
    // `WaitingTranscript`) that grows `agent_dock_h` never covers the last
    // message.
    let settle_until = std::rc::Rc::new(std::cell::Cell::new(None::<std::time::Instant>));
    {
        let last_scroll = std::rc::Rc::new(std::cell::RefCell::new((String::new(), 0usize)));
        let scroll_seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
        let settle_ref = settle_until.clone();
        effect(move || {
            let (id, len) = chat_rows.with(|(id, _, _, _, rows)| (id.clone(), rows.len()));
            let mut last = last_scroll.borrow_mut();
            let switched = last.0 != id;
            let populated = last.1 == 0 && len > 0;
            *last = (id.clone(), len);
            drop(last);
            if switched || populated {
                settle_ref.set(Some(
                    std::time::Instant::now() + std::time::Duration::from_millis(800),
                ));
                list_ref.scroll_to_end(false);
                if len > 0 {
                    let g = scroll_seq.get().wrapping_add(1);
                    scroll_seq.set(g);
                    let seq_ref = scroll_seq.clone();
                    spawn(async move {
                        timer(std::time::Duration::from_millis(40)).await;
                        if seq_ref.get() == g {
                            list_ref.scroll_to_end(false);
                        }
                    });
                }
            }
        });
    }

    // Re-settle to the bottom when `agent_dock_h` grows right after entering a
    // session (e.g. a Working status capsule mounting) or when the software
    // keyboard finishes opening.
    {
        let st_dock = state.clone();
        let prev_dock = std::rc::Rc::new(std::cell::Cell::new(
            st_dock.agent_dock_h.get_untracked(),
        ));
        let prev_kb = std::rc::Rc::new(std::cell::Cell::new(
            st_dock.settled_keyboard_lift.get_untracked(),
        ));
        let settle_ref = settle_until.clone();
        effect(move || {
            let dock_h = st_dock.agent_dock_h.get();
            let kb = st_dock.settled_keyboard_lift.get();
            let old_dock = prev_dock.replace(dock_h);
            let old_kb = prev_kb.replace(kb);
            let visible = st_dock.panel_mode.get_untracked() == PanelMode::Chat
                && (st_dock.active_tab.get_untracked() == MobileTab::Agent
                    || window().width.0 >= 700.0);
            if !visible {
                return;
            }
            let kb_opened = kb > old_kb + 1.0;
            let dock_grew_on_enter = dock_h > old_dock + 1.0
                && settle_ref
                    .get()
                    .is_some_and(|until| std::time::Instant::now() <= until);
            if kb_opened || dock_grew_on_enter {
                list_ref.scroll_to_end(false);
            }
        });
    }

    // Explicitly jump past the newly inserted message whenever the user sends
    // one (even if previously scrolled up). The updated dock height is
    // followed by `follow_end` once the list rests at its end.
    {
        let st_send = state.clone();
        let last_seq = std::rc::Rc::new(std::cell::Cell::new(
            st_send.chat_scroll_to_end_seq.get_untracked(),
        ));
        effect(move || {
            let seq = st_send.chat_scroll_to_end_seq.get();
            if seq == last_seq.get() {
                return;
            }
            last_seq.set(seq);
            let visible = st_send.panel_mode.get_untracked() == PanelMode::Chat
                && (st_send.active_tab.get_untracked() == MobileTab::Agent
                    || window().width.0 >= 700.0);
            if !visible {
                return;
            }
            list_ref.scroll_to_end(false);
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
                "暂时无法读取对话日志",
                "可切到终端查看实时输出，稍后会自动重试。",
                true,
            ));
        }
        if matches!(status, AgentStatus::Working | AgentStatus::Blocked) {
            return Some((
                "正在等待对话日志…",
                "Agent 正在处理，日志生成后会自动显示在这里。",
                true,
            ));
        }
        if !is_live {
            return Some((
                "暂无对话记录",
                "这个缓存会话没有可显示的对话内容。",
                false,
            ));
        }
        Some((
            "还没有对话记录",
            "在下方发送消息，或切到终端继续操作，对话会自动同步到这里。",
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
        .pt(px(86.0))
        .pb(move || {
            px((st_empty_pb.agent_dock_h.get()
                + st_empty_pb.settled_keyboard_lift.get()
                + 34.0)
                .max(116.0))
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
                    "切到终端",
                    PillTone::Primary,
                    true,
                    false,
                    move || st_btn.set_panel_mode(PanelMode::Terminal),
                ));
            }
            Some(content_card(&st_empty_ui, CardRim::Default, card).max_w(px(300.0)))
        }));

    view()
        .relative()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .px(px(12.0))
        .child(rows)
        .child(empty_overlay)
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
    fn balanced_uses_agy_timeline_and_merges_only_consecutive_reads() {
        let items = vec![
            named_tool("r1", "Read", "Read drawer.rs", Some("mobile/src/ui/drawer.rs"), ToolStatus::Done, None),
            named_tool("s1", "Search", "DRAWER_W", None, ToolStatus::Done, None),
            named_tool("r2", "Read", "Read anim.rs", Some("mobile/src/anim.rs"), ToolStatus::Done, None),
            named_tool("r3", "Read", "Read lib.rs", Some("mobile/src/lib.rs"), ToolStatus::Running, None),
            named_tool("e1", "Edit", "mobile/src/ui/drawer.rs", Some("mobile/src/ui/drawer.rs"), ToolStatus::Done, Some((10, 4))),
            named_tool("e2", "Edit", "mobile/src/ui/drawer.rs", Some("mobile/src/ui/drawer.rs"), ToolStatus::Done, Some((5, 2))),
            named_tool("b1", "Bash", "cd /tmp && cargo test", None, ToolStatus::Done, None),
        ];
        let rows = build_chat_rows(items, SessionDisplayMode::Balanced);
        let keys: Vec<String> = rows.iter().map(ChatRow::key).collect();
        assert_eq!(
            keys,
            vec!["read:r1", "s1", "read:r2", "e1", "e2", "b1"]
        );
        assert!(matches!(&rows[0], ChatRow::ReadGroup { items, .. } if items.len() == 1));
        assert!(matches!(&rows[1], ChatRow::Item(ChatItem::Tool { id, .. }) if id == "s1"));
        assert!(matches!(&rows[2], ChatRow::ReadGroup { items, .. } if items.len() == 2));
        assert!(matches!(&rows[3], ChatRow::Item(ChatItem::Tool { id, .. }) if id == "e1"));
        assert!(matches!(&rows[4], ChatRow::Item(ChatItem::Tool { id, .. }) if id == "e2"));
        assert!(matches!(&rows[5], ChatRow::Item(ChatItem::Tool { id, .. }) if id == "b1"));

        let ChatRow::ReadGroup { items, .. } = &rows[2] else {
            unreachable!()
        };
        assert_eq!(format_agy_read_summary(items), "正在读取 anim.rs, lib.rs");
        assert_eq!(format_agy_read_summary(&[items[0].clone()]), "已读取 anim.rs");

        assert_eq!(agy_tool_verb("Bash", ToolStatus::Done), "已运行");
        assert_eq!(agy_tool_verb("Edit", ToolStatus::Done), "已编辑");
        assert_eq!(agy_tool_verb("Write", ToolStatus::Done), "已创建");
        assert_eq!(agy_tool_verb("Bash", ToolStatus::Running), "正在运行");
        assert_eq!(agy_tool_verb("Read", ToolStatus::Error), "读取失败");
        assert_eq!(
            agy_tool_target("Bash", None, "cd /tmp && cargo test"),
            "cargo test"
        );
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
        assert_eq!(keys_before, vec!["read:r1", "b1", "read:r2"]);
        assert_eq!(keys_before, keys_after);
        assert!(matches!(&before[0], ChatRow::ReadGroup { .. }));
        assert!(matches!(&after[0], ChatRow::ReadGroup { .. }));
        assert!(matches!(&before[1], ChatRow::Item(ChatItem::Tool { .. })));
        assert!(matches!(&after[1], ChatRow::Item(ChatItem::Tool { .. })));
        assert!(matches!(&before[2], ChatRow::ReadGroup { .. }));
        assert!(matches!(&after[2], ChatRow::ReadGroup { .. }));

        // Consecutive reads grow in place: same head key before and after
        // completion, and an empty assistant message is a transparent bridge.
        let before_reads = build_chat_rows(
            vec![
                named_tool("r1", "Read", "a.rs", Some("src/a.rs"), ToolStatus::Running, None),
                named_tool("r2", "Read", "b.rs", Some("src/b.rs"), ToolStatus::Running, None),
            ],
            SessionDisplayMode::Balanced,
        );
        let after_reads = build_chat_rows(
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
        assert_eq!(before_reads.len(), 1);
        assert_eq!(after_reads.len(), 1);
        assert_eq!(before_reads[0].key(), "read:r1");
        assert_eq!(after_reads[0].key(), "read:r1");
        assert!(matches!(&after_reads[0], ChatRow::ReadGroup { items, .. } if items.len() == 2));
    }

    #[test]
    fn agy_error_detail_compacts_exit_code_and_last_line() {
        let mut item = named_tool("b1", "Bash", "npm build", None, ToolStatus::Error, None);
        if let ChatItem::Tool { output, .. } = &mut item {
            *output = Some("src/a.ts(1,1): error TS2322
Command exited with code 1.".to_owned());
        }
        assert_eq!(
            agy_error_detail(&item).as_deref(),
            Some("exit 1 · src/a.ts(1,1): error TS2322")
        );
    }

    #[test]
    fn agy_read_summary_dedupes_and_minimal_summary_counts() {
        let items = vec![
            named_tool("r1", "Read", "src/lib.rs", Some("src/lib.rs"), ToolStatus::Done, None),
            named_tool("r2", "Read", "mobile/src/lib.rs", Some("mobile/src/lib.rs"), ToolStatus::Done, None),
            named_tool("r3", "Read", "mobile/src/lib.rs", Some("mobile/src/lib.rs"), ToolStatus::Done, None),
        ];
        assert_eq!(format_agy_read_summary(&items), "已读取 lib.rs");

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
}
