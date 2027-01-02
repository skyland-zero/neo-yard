//! Right-side slide-out inspector drawer for Chat tool calls (`Edit` diffs,
//! `Bash` output, `Read` files, etc.).
//!
//! Optimized for reading code on mobile:
//! - Crisp solid reading surface (no full-screen scrim blur, no panel glass
//!   shader or alpha saveLayer during drags);
//! - Native UI-thread `pan_values` right-swipe dismissal with spring velocity
//!   handoff on the whole overlay (panel + scrim);
//! - Real unified diffs rendered via `diff_row_with_num_width`, with automatic
//!   JSON/patch fallback for legacy `yard-agent` payloads and cached sessions.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use nsh_core::prelude::*;
use nsh_core::{PanActivation, PanDirection};

use crate::anim::{
    Anim, detail_drawer_width, detail_should_settle_open, settle_detail_drawer,
};
use crate::models::{DiffLine, DiffLineKind, ToolStatus};
use crate::state::{AppState, ToolDetailItem, ToolDetailTab};
use crate::theme::{
    FONT_MONO, motion_enabled, radius, rgba_u8, spring_for, white_a, with_alpha,
};
use crate::ui::icons::{IconName, icon};
use crate::ui::{PillTone, action_pill, action_pill_icon, press_fx};
use crate::views::code_diff::diff_row_with_num_width;

const INITIAL_DIFF_LINE_LIMIT: usize = 250;

fn path_basename(raw: &str) -> String {
    raw.split(['/', '\\'])
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .next_back()
        .unwrap_or(raw)
        .to_owned()
}

fn format_replace_diff_fallback(old: &str, new: &str) -> Option<String> {
    if old == new {
        return None;
    }
    let old_lines: Vec<&str> = if old.is_empty() {
        Vec::new()
    } else {
        old.lines().collect()
    };
    let new_lines: Vec<&str> = if new.is_empty() {
        Vec::new()
    } else {
        new.lines().collect()
    };
    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < (old_lines.len() - prefix)
        && suffix < (new_lines.len() - prefix)
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let ctx_pre = prefix.min(2);
    let ctx_post = suffix.min(2);
    let old_start = prefix - ctx_pre;
    let old_end = old_lines.len() - suffix + ctx_post;
    let new_end = new_lines.len() - suffix + ctx_post;
    let mut out = format!(
        "@@ -{},{} +{},{} @@\n",
        old_start + 1,
        old_end - old_start,
        old_start + 1,
        new_end - old_start,
    );
    for line in &old_lines[old_start..prefix] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    for line in &old_lines[prefix..old_lines.len() - suffix] {
        out.push('-');
        out.push_str(line);
        out.push('\n');
    }
    for line in &new_lines[prefix..new_lines.len() - suffix] {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    for line in &old_lines[old_lines.len() - suffix..old_end] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    Some(out.trim_end_matches('\n').to_owned())
}

fn diff_from_json_value(val: &serde_json::Value) -> Option<String> {
    let obj = val.as_object()?;
    for key in ["patch", "diff", "unified_diff"] {
        if let Some(s) = obj.get(key).and_then(serde_json::Value::as_str)
            && looks_like_unified_diff(s)
        {
            return Some(s.trim_matches('\n').to_owned());
        }
    }
    let old = ["old_string", "oldString", "oldText", "Target", "TargetContent"]
        .into_iter()
        .find_map(|k| obj.get(k).and_then(serde_json::Value::as_str));
    let new = [
        "new_string",
        "newString",
        "newText",
        "Replacement",
        "ReplacementContent",
    ]
    .into_iter()
    .find_map(|k| obj.get(k).and_then(serde_json::Value::as_str));
    if let (Some(o), Some(n)) = (old, new) {
        return format_replace_diff_fallback(o, n);
    }
    if let Some(edits) = obj.get("edits").and_then(serde_json::Value::as_array) {
        let mut chunks = Vec::new();
        for edit in edits {
            if let Some(d) = diff_from_json_value(edit) {
                chunks.push(d);
            }
        }
        if !chunks.is_empty() {
            return Some(chunks.join("\n"));
        }
    }
    if let Some(content) = ["content", "Content", "CodeContent"]
        .into_iter()
        .find_map(|k| obj.get(k).and_then(serde_json::Value::as_str))
        && !content.is_empty()
    {
        let lines: Vec<&str> = content.lines().collect();
        let mut out = format!("@@ -0,0 +1,{} @@\n", lines.len());
        for line in lines {
            out.push('+');
            out.push_str(line);
            out.push('\n');
        }
        return Some(out.trim_end_matches('\n').to_owned());
    }
    None
}

fn looks_like_unified_diff(raw: &str) -> bool {
    let mut has_marker = false;
    for line in raw.lines() {
        let t = line.trim_start();
        if t.starts_with("@@ ") || t.starts_with("*** Update File:") || t.starts_with("*** Add File:")
        {
            return true;
        }
        if (t.starts_with("+++ ") || t.starts_with("--- ")) && raw.lines().count() >= 2 {
            has_marker = true;
        }
    }
    has_marker
}

/// Extracts a code diff from a legacy tool payload (either raw unified diff
/// text or an LLM JSON argument blob appended after `\n\n`).
pub fn extract_diff_from_tool_payload(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if looks_like_unified_diff(trimmed) {
        return Some(trimmed.to_owned());
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        if let Some(diff) = diff_from_json_value(&val) {
            return Some(diff);
        }
    }
    // Older `mobile/src/core.rs` concatenated `"{output}\n\n{input_json}"`.
    if let Some(idx) = trimmed.rfind("\n\n{") {
        let json_part = trimmed[idx + 2..].trim();
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(json_part)
            && let Some(diff) = diff_from_json_value(&val)
        {
            return Some(diff);
        }
    }
    None
}

/// Strips a trailing raw LLM JSON argument object appended to legacy cached
/// tool output so the Output tab only displays human-readable tool output.
pub fn clean_tool_output_text(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(idx) = trimmed.rfind("\n\n{") {
        let tail = trimmed[idx + 2..].trim();
        if serde_json::from_str::<serde_json::Value>(tail).is_ok() {
            let head = trimmed[..idx].trim();
            if !head.is_empty() {
                return head.to_owned();
            }
        }
    }
    trimmed.to_owned()
}

fn parse_hunk_start(header: &str) -> Option<(u32, u32)> {
    let rest = header.strip_prefix("@@ ")?;
    let (range, _) = rest.split_once(" @@")?;
    let mut parts = range.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let old_start = old_part
        .split(',')
        .next()?
        .parse::<u32>()
        .ok()?;
    let new_start = new_part
        .split(',')
        .next()?
        .parse::<u32>()
        .ok()?;
    Some((old_start, new_start))
}

/// Parses a unified diff or Codex `apply_patch` string into `DiffLine` rows.
pub fn parse_unified_diff_lines(raw: &str) -> Vec<DiffLine> {
    let mut lines = Vec::new();
    let mut old_no = 1u32;
    let mut new_no = 1u32;
    let mut saw_hunk = false;
    for line in raw.lines() {
        if line.starts_with("*** Begin Patch")
            || line.starts_with("*** End Patch")
            || line.starts_with("*** Update File:")
            || line.starts_with("*** Add File:")
            || line.starts_with("*** Delete File:")
            || line.starts_with("diff --git ")
            || line.starts_with("index ")
            || line.starts_with("--- ")
            || line.starts_with("+++ ")
            || line.starts_with("\\ No newline")
        {
            continue;
        }
        if line.starts_with("@@ ") {
            if let Some((o, n)) = parse_hunk_start(line) {
                old_no = o;
                new_no = n;
                saw_hunk = true;
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix('+') {
            let cur_new = if saw_hunk { Some(new_no) } else { None };
            new_no = new_no.saturating_add(1);
            lines.push(DiffLine {
                old_no: None,
                new_no: cur_new,
                kind: DiffLineKind::Add,
                text: rest.to_owned(),
            });
        } else if let Some(rest) = line.strip_prefix('-') {
            let cur_old = if saw_hunk { Some(old_no) } else { None };
            old_no = old_no.saturating_add(1);
            lines.push(DiffLine {
                old_no: cur_old,
                new_no: None,
                kind: DiffLineKind::Del,
                text: rest.to_owned(),
            });
        } else {
            let rest = line.strip_prefix(' ').unwrap_or(line);
            let (cur_old, cur_new) = if saw_hunk {
                (Some(old_no), Some(new_no))
            } else {
                (None, None)
            };
            old_no = old_no.saturating_add(1);
            new_no = new_no.saturating_add(1);
            lines.push(DiffLine {
                old_no: cur_old,
                new_no: cur_new,
                kind: DiffLineKind::Ctx,
                text: rest.to_owned(),
            });
        }
    }
    lines
}

fn diff_num_width(lines: &[DiffLine]) -> f32 {
    let max_no = lines
        .iter()
        .filter_map(|l| l.new_no.or(l.old_no))
        .max()
        .unwrap_or(99);
    let digits = max_no.to_string().len().clamp(2, 5) as f32;
    (digits * 7.2 + 8.0).round()
}

fn count_diff_stats(lines: &[DiffLine]) -> (u32, u32) {
    let mut add = 0u32;
    let mut del = 0u32;
    for line in lines {
        match line.kind {
            DiffLineKind::Add => add = add.saturating_add(1),
            DiffLineKind::Del => del = del.saturating_add(1),
            DiffLineKind::Ctx => {}
        }
    }
    (add, del)
}

fn close_circle(state: &AppState, on_press: impl Fn() + 'static) -> View {
    let st_bg = state.clone();
    let st_fg = state.clone();
    press_fx(
        view()
            .role(AccessibilityRole::Button)
            .label("关闭详情")
            .items_center()
            .justify_center()
            .w(px(30.0))
            .h(px(30.0))
            .rounded_full()
            .on_press(move || on_press())
            .style_with(move |s| {
                let p = st_bg.palette.get();
                let bg = if p.dark {
                    rgba_u8(255, 255, 255, 0.12)
                } else {
                    rgba_u8(15, 23, 42, 0.08)
                };
                s.bg(bg).border(px(0.0))
            })
            .child(icon(IconName::Close, 15.0, move || {
                st_fg.palette.get().fg_secondary
            })),
        state,
        0.9,
        0.8,
    )
}

fn resolve_inline_diff(item: &ToolDetailItem) -> Option<String> {
    if let Some(d) = item.diff.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return Some(d.to_owned());
    }
    extract_diff_from_tool_payload(&item.output)
}

fn detail_header(state: &AppState, item: &ToolDetailItem, has_diff: bool, add_del: Option<(u32, u32)>) -> View {
    let st_dot = state.clone();
    let st_title = state.clone();
    let st_status_bg = state.clone();
    let st_status_txt = state.clone();
    let st_close = state.clone();
    let st_add = state.clone();
    let st_del = state.clone();
    let st_path = state.clone();
    let st_copy_path = state.clone();

    let tool_name = item.name.clone();
    let tool_status = item.status;
    let status_label = match item.status {
        ToolStatus::Running => "运行中",
        ToolStatus::Error => "出错",
        ToolStatus::Done => "已完成",
    };

    let full_path = item
        .file_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let title_text = if let Some(ref fp) = full_path {
        format!("{} · {}", item.name, path_basename(fp))
    } else if has_diff && !item.summary.trim().is_empty() {
        format!("{} · {}", item.name, path_basename(&item.summary))
    } else {
        item.name.clone()
    };

    let top = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(14.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .flex_1()
                .min_w(px(0.0))
                .child(
                    view()
                        .w(px(8.0))
                        .h(px(8.0))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(move || {
                            let p = st_dot.palette.get();
                            match tool_name.as_str() {
                                "Edit" | "Write" => p.blocked,
                                "Bash" => p.done,
                                _ => p.primary,
                            }
                        }),
                )
                .child(
                    text(title_text)
                        .font_family(FONT_MONO)
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(14.5))
                        .flex_shrink_1()
                        .min_w(px(0.0))
                        .number_of_lines(1)
                        .text_color(move || st_title.palette.get().foreground),
                )
                .child(
                    view()
                        .px(px(7.0))
                        .h(px(19.0))
                        .rounded_full()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .style_with(move |s| {
                            let p = st_status_bg.palette.get();
                            let col = match tool_status {
                                ToolStatus::Running => p.primary,
                                ToolStatus::Error => p.error,
                                ToolStatus::Done => p.done,
                            };
                            s.bg(with_alpha(col, 0.14))
                        })
                        .child(
                            text(status_label)
                                .text_size(px(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || {
                                    let p = st_status_txt.palette.get();
                                    match tool_status {
                                        ToolStatus::Running => p.primary,
                                        ToolStatus::Error => p.error,
                                        ToolStatus::Done => p.done,
                                    }
                                }),
                        ),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .flex_shrink_0()
                .children(add_del.map(|(add, del)| {
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            text(format!("+{add}"))
                                .font_family(FONT_MONO)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(11.0))
                                .text_color(move || st_add.palette.get().git_add),
                        )
                        .child(
                            text(format!("-{del}"))
                                .font_family(FONT_MONO)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(11.0))
                                .text_color(move || st_del.palette.get().git_del),
                        )
                }))
                .child(close_circle(state, move || {
                    st_close.close_detail_drawer();
                })),
        );

    let mut head_col = view().flex_col().gap(px(6.0)).child(top);
    if let Some(fp) = full_path {
        if fp != path_basename(&fp) {
            let fp_copy = fp.clone();
            head_col = head_col.child(
                view()
                    .role(AccessibilityRole::Button)
                    .label("复制文件路径")
                    .px(px(14.0))
                    .on_press(move || {
                        let _ = set_clipboard_text(fp_copy.clone());
                        st_copy_path.show_toast("已复制路径");
                    })
                    .child(
                        text(fp)
                            .font_family(FONT_MONO)
                            .text_size(px(11.0))
                            .number_of_lines(1)
                            .text_color(move || st_path.palette.get().fg_muted),
                    ),
            );
        }
    } else if !item.summary.trim().is_empty() && !has_diff {
        let st_sum = state.clone();
        let st_sum_bg = state.clone();
        head_col = head_col.child(
            view()
                .mx(px(14.0))
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(radius::FIELD))
                .style_with(move |s| {
                    let p = st_sum_bg.palette.get();
                    s.bg(p.field_bg)
                })
                .child(
                    text(item.summary.clone())
                        .font_family(FONT_MONO)
                        .text_size(px(11.5))
                        .line_height(px(17.0))
                        .number_of_lines(3)
                        .text_color(move || st_sum.palette.get().foreground),
                ),
        );
    }
    head_col
}

fn segmented_tab_bar(state: &AppState, tab_anim: AnimatedValue, track_w: Signal<f32>) -> View {
    let st_track_bg = state.clone();
    let st_thumb_bg = state.clone();
    let pill = view()
        .absolute()
        .top(px(3.0))
        .bottom(px(3.0))
        .left(px(3.0))
        .w(move || px(((track_w.get() - 6.0) * 0.5).max(60.0)))
        .rounded_full()
        .pointer_events(PointerEvents::None)
        .bind_translate_x(&tab_anim)
        .style_with(move |s| {
            let p = st_thumb_bg.palette.get();
            s.bg(if p.dark {
                rgba_u8(255, 255, 255, 0.16)
            } else {
                rgba_u8(255, 255, 255, 0.96)
            })
        });

    let mut btns = Vec::with_capacity(2);
    for (tab, label) in [(ToolDetailTab::Diff, "Diff"), (ToolDetailTab::Output, "输出")] {
        let st_t = state.clone();
        let st_p = state.clone();
        btns.push(press_fx(
            view()
                .role(AccessibilityRole::Button)
                .label(label)
                .flex_1()
                .h(px(28.0))
                .rounded_full()
                .items_center()
                .justify_center()
                .on_press(move || st_p.set_detail_tab(tab))
                .child(
                    text(label)
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(12.0))
                        .text_color(move || {
                            let p = st_t.palette.get();
                            let active = st_t
                                .detail_drawer_item
                                .with(|opt| opt.as_ref().is_some_and(|i| i.tab == tab));
                            if active { p.primary } else { p.fg_muted }
                        }),
                ),
            state,
            0.96,
            1.0,
        ));
    }

    view()
        .mx(px(14.0))
        .relative()
        .flex_row()
        .p(px(3.0))
        .rounded_full()
        .on_layout(move |frame: &Bounds<Points>| {
            let w = frame.size.width.0;
            if w > 10.0 && (track_w.get_untracked() - w).abs() > 1.0 {
                track_w.set(w);
            }
        })
        .style_with(move |s| {
            let p = st_track_bg.palette.get();
            s.bg(if p.dark {
                rgba_u8(255, 255, 255, 0.06)
            } else {
                rgba_u8(15, 23, 42, 0.06)
            })
        })
        .child(pill)
        .children(btns)
}

pub fn detail_drawer(state: &AppState, anim: Anim) -> View {
    let st_root = state.clone();
    let st_root_pan = state.clone();
    let st_root_end = state.clone();
    let st_scrim = state.clone();
    let st_scrim_press = state.clone();

    let w_now = detail_drawer_width();
    // `detail_x` runs `0.0` (fully open) -> `w_now` (fully closed), matching
    // native `pan_values` `+translation.x` on a right-swipe dismiss gesture.
    let progress = anim.detail_x.interpolate(&[0.0, w_now], &[1.0, 0.0]);

    // Pure opacity scrim (no per-frame Android backdrop blur re-recording).
    let scrim = view()
        .absolute()
        .inset_0()
        .bg(move || st_scrim.palette.get().scrim)
        .bind_opacity(&progress)
        .on_press(move || st_scrim_press.close_detail_drawer());

    let st_handle = state.clone();
    let grab_handle = view()
        .w(px(10.0))
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .child(
            view()
                .w(px(3.5))
                .h(px(36.0))
                .rounded_full()
                .bg(move || {
                    let p = st_handle.palette.get();
                    if p.dark {
                        white_a(0.28)
                    } else {
                        rgba_u8(15, 23, 42, 0.18)
                    }
                }),
        );

    let tab_slide_x = animated_value(0.0);
    let seg_track_w = signal((detail_drawer_width() - 10.0 - 28.0).max(160.0));
    let diff_expanded = signal(false);
    let output_wrap = signal(true);
    let discard_armed = signal(false);
    let discard_seq = Rc::new(Cell::new(0u64));
    let last_item_id = Rc::new(std::cell::RefCell::new(String::new()));

    // Keep the sliding segmented indicator synced smoothly without rebuilding the header.
    {
        let st_tab = state.clone();
        let tab_x = tab_slide_x.clone();
        effect(move || {
            let is_output = st_tab
                .detail_drawer_item
                .with(|opt| opt.as_ref().is_some_and(|i| i.tab == ToolDetailTab::Output));
            let mode = st_tab.motion_mode.get();
            let half = ((seg_track_w.get() - 6.0) * 0.5).max(60.0);
            let target = if is_output { half } else { 0.0 };
            if motion_enabled(mode) {
                let _ = tab_x.spring(target, spring_for(mode, "snappy"));
            } else {
                tab_x.set(target);
            }
        });
    }

    // Separate item identity from active tab so switching tabs doesn't rebuild the header.
    let st_item_sig = state.clone();
    let active_item = computed(move || {
        if !st_item_sig.detail_drawer_open.get() && !anim.detail_keep_mounted.get() {
            return None;
        }
        st_item_sig.detail_drawer_item.get().map(|i| {
            (
                i.id,
                i.name,
                i.summary,
                i.output,
                i.status,
                i.diff_stats,
                i.file_id,
                i.diff,
            )
        })
    });

    let st_header = state.clone();
    let st_seg = state.clone();
    let st_content = state.clone();
    let st_sep = state.clone();
    let st_discard_seq = discard_seq.clone();

    // Reset per-item expansion and destructive-arm state off the render pass
    // whenever the inspected item changes (never write signals synchronously
    // inside `dynamic` / `effect`).
    {
        let st_last = last_item_id.clone();
        let active_reset = active_item;
        let reset_seq = Rc::new(Cell::new(0u64));
        effect(move || {
            let next_id = active_reset.with(|opt| opt.as_ref().map(|t| t.0.clone()));
            let next = next_id.unwrap_or_default();
            if *st_last.borrow() != next {
                *st_last.borrow_mut() = next;
                let g = reset_seq.get().wrapping_add(1);
                reset_seq.set(g);
                let seq_ref = reset_seq.clone();
                spawn(async move {
                    if seq_ref.get() == g {
                        diff_expanded.set(false);
                        discard_armed.set(false);
                    }
                });
            }
        });
    }

    let header_slot = dynamic(move || {
        let (id, name, summary, output, status, diff_stats, file_id, diff) = active_item.get()?;
        let item = ToolDetailItem {
            id,
            name,
            summary,
            output,
            status,
            diff_stats,
            file_id,
            diff,
            tab: ToolDetailTab::Diff,
        };
        let matched_file = item.file_id.as_ref().and_then(|fid| {
            st_header
                .changed_files
                .get()
                .into_iter()
                .find(|f| f.id == *fid)
        });
        let inline_diff = resolve_inline_diff(&item);
        let add_del = if let Some(ref file) = matched_file {
            Some((file.added, file.removed))
        } else if let Some(ref d) = inline_diff {
            let parsed = parse_unified_diff_lines(d);
            let counts = count_diff_stats(&parsed);
            if counts.0 > 0 || counts.1 > 0 {
                Some(counts)
            } else {
                item.diff_stats
            }
        } else {
            item.diff_stats
        };
        let has_diff = matched_file.is_some() || inline_diff.is_some();
        Some(
            view()
                .flex_col()
                .gap(px(10.0))
                .child(detail_header(&st_header, &item, has_diff, add_del))
                .children(has_diff.then(|| segmented_tab_bar(&st_seg, tab_slide_x, seg_track_w))),
        )
    });

    let body_slot = dynamic(move || {
        let (id, name, summary, output, status, diff_stats, file_id, diff) = active_item.get()?;
        let active_tab = st_content
            .detail_drawer_item
            .with(|opt| opt.as_ref().map(|i| i.tab).unwrap_or(ToolDetailTab::Output));
        let item = ToolDetailItem {
            id,
            name,
            summary,
            output,
            status,
            diff_stats,
            file_id,
            diff,
            tab: active_tab,
        };
        let matched_file = item.file_id.as_ref().and_then(|fid| {
            st_content
                .changed_files
                .get()
                .into_iter()
                .find(|f| f.id == *fid)
        });
        let inline_diff = resolve_inline_diff(&item);
        let has_diff = matched_file.is_some() || inline_diff.is_some();
        let show_diff = has_diff && active_tab == ToolDetailTab::Diff;

        if show_diff {
            let (lines, raw_copy_diff, file_for_actions) = if let Some(file) = matched_file {
                let raw = file
                    .lines
                    .iter()
                    .map(|l| {
                        let pfx = match l.kind {
                            DiffLineKind::Add => '+',
                            DiffLineKind::Del => '-',
                            DiffLineKind::Ctx => ' ',
                        };
                        format!("{pfx}{}", l.text)
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                (file.lines.clone(), raw, Some(file))
            } else {
                let raw = inline_diff.unwrap_or_default();
                let parsed = parse_unified_diff_lines(&raw);
                (parsed, raw, None)
            };

            let total_lines = lines.len();
            let expanded = diff_expanded.get();
            let visible_count = if expanded {
                total_lines
            } else {
                total_lines.min(INITIAL_DIFF_LINE_LIMIT)
            };
            let num_w = diff_num_width(&lines[..visible_count]);
            let mut rows: Vec<View> = lines[..visible_count]
                .iter()
                .map(|line| diff_row_with_num_width(&st_content, line, num_w))
                .collect();
            if total_lines > visible_count {
                let remaining = total_lines - visible_count;
                let st_exp = st_content.clone();
                rows.push(
                    view()
                        .py(px(10.0))
                        .items_center()
                        .child(action_pill(
                            &st_exp,
                            format!("展开剩余 {remaining} 行"),
                            PillTone::Neutral,
                            true,
                            false,
                            move || diff_expanded.set(true),
                        )),
                );
            }

            let diff_scroll = if rows.is_empty() {
                let st_empty = st_content.clone();
                view()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(
                        text("暂无可渲染的代码差异")
                            .text_size(px(12.5))
                            .text_color(move || st_empty.palette.get().fg_muted),
                    )
            } else {
                view().flex_1().min_h(px(0.0)).child(
                    scroll()
                        .flex_1()
                        .min_h(px(0.0))
                        .scrollbar(false)
                        .child(
                            scroll()
                                .horizontal()
                                .scrollbar(false)
                                .child(view().py(px(6.0)).children(rows)),
                        ),
                )
            };

            let footer = if let Some(file) = file_for_actions {
                let st_stage = st_content.clone();
                let st_discard = st_content.clone();
                let st_open_code = st_content.clone();
                let fid_stage = file.id.clone();
                let fid_discard = file.id.clone();
                let fid_code = file.id.clone();
                let stage_label = if file.staged { "取消暂存" } else { "暂存" };
                let armed = discard_armed.get();
                let seq = st_discard_seq.clone();
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .px(px(14.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(action_pill(
                                &st_content,
                                stage_label,
                                PillTone::Green,
                                true,
                                false,
                                move || st_stage.toggle_stage_file(&fid_stage),
                            ))
                            .child(action_pill(
                                &st_content,
                                if armed { "确认丢弃？" } else { "丢弃" },
                                PillTone::Danger,
                                true,
                                armed,
                                move || {
                                    if discard_armed.get_untracked() {
                                        discard_armed.set(false);
                                        st_discard.discard_file(&fid_discard);
                                        st_discard.close_detail_drawer();
                                    } else {
                                        discard_armed.set(true);
                                        let g = seq.get().wrapping_add(1);
                                        seq.set(g);
                                        let seq_ref = seq.clone();
                                        spawn(async move {
                                            timer(Duration::from_secs(3)).await;
                                            if seq_ref.get() == g {
                                                discard_armed.set(false);
                                            }
                                        });
                                    }
                                },
                            )),
                    )
                    .child(action_pill_icon(
                        &st_content,
                        "代码页",
                        IconName::ChevronRight,
                        true,
                        PillTone::Neutral,
                        true,
                        false,
                        move || st_open_code.open_diff_file(&fid_code),
                    ))
            } else {
                let st_copy_d = st_content.clone();
                let st_copy_p = st_content.clone();
                let copy_path = item
                    .file_id
                    .clone()
                    .unwrap_or_else(|| item.summary.clone());
                let show_path_btn = !copy_path.trim().is_empty();
                let mut row = view()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .px(px(14.0));
                if show_path_btn {
                    row = row.child(action_pill(
                        &st_content,
                        "复制路径",
                        PillTone::Neutral,
                        true,
                        false,
                        move || {
                            let _ = set_clipboard_text(copy_path.clone());
                            st_copy_p.show_toast("已复制路径");
                        },
                    ));
                }
                row.child(action_pill(
                    &st_content,
                    "复制 Diff",
                    PillTone::Primary,
                    true,
                    true,
                    move || {
                        let _ = set_clipboard_text(raw_copy_diff.clone());
                        st_copy_d.show_toast("已复制 Diff");
                    },
                ))
            };

            Some(view()
                .flex_1()
                .min_h(px(0.0))
                .gap(px(10.0))
                .child(diff_scroll)
                .child(footer))
        } else {
            let cleaned = clean_tool_output_text(&item.output);
            let output_text = if cleaned.is_empty() {
                "(暂无输出)".to_owned()
            } else {
                cleaned.clone()
            };
            let copy_payload = if cleaned.is_empty() {
                item.summary.clone()
            } else {
                format!("$ {}\n{}", item.summary, cleaned)
            };
            let wrap = output_wrap.get();
            let st_out = st_content.clone();
            let st_copy = st_content.clone();
            let out_node = text(output_text)
                .font_family(FONT_MONO)
                .text_size(px(12.0))
                .line_height(px(19.0))
                .text_color(move || st_out.palette.get().foreground);

            let out_scroll = if wrap {
                scroll()
                    .flex_1()
                    .min_h(px(0.0))
                    .scrollbar(false)
                    .child(view().px(px(14.0)).py(px(10.0)).child(out_node))
            } else {
                scroll()
                    .flex_1()
                    .min_h(px(0.0))
                    .scrollbar(false)
                    .child(
                        scroll()
                            .horizontal()
                            .scrollbar(false)
                            .child(
                                view()
                                    .px(px(14.0))
                                    .py(px(10.0))
                                    .flex_shrink_0()
                                    .child(out_node.flex_shrink_0()),
                            ),
                    )
            };

            let footer = view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .px(px(14.0))
                .child(action_pill(
                    &st_content,
                    if wrap { "横滚" } else { "换行" },
                    PillTone::Neutral,
                    true,
                    !wrap,
                    move || output_wrap.update(|v| *v = !*v),
                ))
                .child(action_pill(
                    &st_content,
                    "复制内容",
                    PillTone::Primary,
                    true,
                    true,
                    move || {
                        let _ = set_clipboard_text(copy_payload.clone());
                        st_copy.show_toast("已复制到剪贴板");
                    },
                ));

            Some(view()
                .flex_1()
                .min_h(px(0.0))
                .gap(px(10.0))
                .child(out_scroll)
                .child(footer))
        }
    });

    let st_pad_top = state.clone();
    let st_pad_bottom = state.clone();
    let st_panel_bg = state.clone();
    let inner = view()
        .flex_1()
        .flex_row()
        .items_stretch()
        .pt(move || {
            let _ = &st_pad_top;
            px((safe_area().top.0 + 10.0).max(16.0))
        })
        .pb(move || {
            let _ = &st_pad_bottom;
            px((safe_area().bottom.0 + 14.0).max(20.0))
        })
        .child(grab_handle)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .gap(px(10.0))
                .child(header_slot)
                .child(
                    view()
                        .h(px(1.0))
                        .bg(move || st_sep.palette.get().separator),
                )
                .child(body_slot),
        );

    let panel = view()
        .relative()
        .z_index(2)
        .w(px(w_now))
        .h(relative(1.0))
        .rounded_tl(px(24.0))
        .rounded_bl(px(24.0))
        .border_l_1()
        .overflow_hidden()
        .style_with(move |s| {
            let p = st_panel_bg.palette.get();
            s.bg(p.island).border_l_color(p.glass_border)
        })
        .bind_translate_x(&anim.detail_x.interpolate(&[0.0, w_now], &[0.0, w_now + 2.0]))
        .child(inner);

    view()
        .absolute()
        .inset_0()
        .flex_row()
        .justify_end()
        .z_index(62)
        .pointer_events(move || {
            if st_root.detail_drawer_open.get() {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .pan_values(Some(&anim.detail_x), None)
        .pan_activation(
            PanActivation::horizontal(px(8.0), px(14.0)).direction(PanDirection::Right),
        )
        .pan_enabled(move || st_root_pan.detail_drawer_open.get())
        .on_pan_start(move |_: &PanEvent| {
            if !anim.detail_keep_mounted.get_untracked() {
                anim.detail_keep_mounted.set(true);
            }
        })
        .on_pan_end(move |e: &PanEvent| {
            let width = detail_drawer_width();
            let x = e.value_x.unwrap_or(e.translation.x.0);
            let open = detail_should_settle_open(true, x, width, e.velocity_x, e.cancelled);
            settle_detail_drawer(&st_root_end, anim, open, x, width, e.velocity_x);
        })
        .child(scrim)
        .child(panel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unified_diff_with_line_numbers_and_num_width() {
        let raw = "@@ -10,3 +12,4 @@\n ctx\n-old\n+new1\n+new2\n end";
        let lines = parse_unified_diff_lines(raw);
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0].old_no, Some(10));
        assert_eq!(lines[0].new_no, Some(12));
        assert_eq!(lines[1].kind, DiffLineKind::Del);
        assert_eq!(lines[1].old_no, Some(11));
        assert_eq!(lines[2].kind, DiffLineKind::Add);
        assert_eq!(lines[2].new_no, Some(13));
        assert_eq!(count_diff_stats(&lines), (2, 1));
        assert!(diff_num_width(&lines) >= 22.0);
    }

    #[test]
    fn extracts_fallback_diff_from_legacy_json_output_and_cleans_output() {
        let legacy = "The file was updated.\n\n{\"file_path\":\"src/a.rs\",\"old_string\":\"let x = 1;\",\"new_string\":\"let x = 2;\"}";
        let diff = extract_diff_from_tool_payload(legacy).expect("fallback diff");
        assert!(diff.contains("-let x = 1;"));
        assert!(diff.contains("+let x = 2;"));
        assert_eq!(clean_tool_output_text(legacy), "The file was updated.");
    }

    #[test]
    fn clean_output_preserves_plain_text() {
        assert_eq!(clean_tool_output_text("cargo test ok\n12 passed"), "cargo test ok\n12 passed");
    }
}
