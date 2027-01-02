//! Shared transcript parsing helpers used by every adapter.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use yard_core::ContextUsage;

use super::types::{CommonState, ToolMeta};

pub(crate) const MAX_READ_BYTES: usize = 1024 * 1024;

pub(crate) const MAX_FIRST_LINE_BYTES: u64 = 16 * 1024;

pub(crate) const SNIFF_BYTES: u64 = 64 * 1024;

pub(crate) const MAX_PREVIEW_CHARS: usize = 2000;

pub(crate) const MAX_SCAN_FILES: usize = 2000;

pub(crate) const MAX_DIFF_CHARS: usize = 16_384;

pub(crate) fn system_time_ms(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

pub(crate) fn now_ms() -> u64 {
    system_time_ms(SystemTime::now())
}

pub(crate) fn env_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| {
            let drive = std::env::var_os("HOMEDRIVE")?;
            let path = std::env::var_os("HOMEPATH")?;
            Some(PathBuf::from(drive).join(path))
        })
}

pub(crate) fn normalize_cwd(cwd: &str) -> String {
    let trimmed = cwd.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // Unify path separators and normalize Windows drive letter case (`C:\foo\`
    // and `c:/foo` compare equal), while preserving root paths like `c:/` or `/`.
    let looks_windows = trimmed.as_bytes().get(1) == Some(&b':')
        || trimmed.starts_with(r"\\")
        || trimmed.contains('\\');
    if looks_windows {
        let mut s = trimmed.replace('\\', "/");
        if s.as_bytes().get(1) == Some(&b':') {
            let first = s.as_bytes()[0].to_ascii_lowercase() as char;
            s.replace_range(0..1, &first.to_string());
        }
        while s.len() > 3 && s.ends_with('/') {
            s.pop();
        }
        if s.len() == 2 && s.as_bytes()[1] == b':' {
            s.push('/');
        }
        s
    } else if trimmed.len() > 1 {
        let stripped = trimmed.trim_end_matches('/');
        if stripped.is_empty() {
            "/".to_owned()
        } else {
            stripped.to_owned()
        }
    } else {
        trimmed.to_owned()
    }
}

pub(crate) fn is_jsonl_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
}

pub(crate) fn trim_ascii(mut bytes: &[u8]) -> &[u8] {
    while let Some((&last, rest)) = bytes.split_last() {
        if matches!(last, b'\n' | b'\r' | b' ' | b'\t') {
            bytes = rest;
        } else {
            break;
        }
    }
    while let Some((&first, rest)) = bytes.split_first() {
        if matches!(first, b' ' | b'\t' | b'\r') {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

pub(crate) fn read_first_line_bounded(path: &Path, limit: u64) -> std::io::Result<Option<Vec<u8>>> {
    let file = File::open(path)?;
    let mut reader = BufReader::new(file.take(limit));
    let mut line = Vec::new();
    let n = reader.read_until(b'\n', &mut line)?;
    if n == 0 {
        return Ok(None);
    }
    let trimmed = trim_ascii(&line);
    if trimmed.is_empty() {
        return Ok(Some(Vec::new()));
    }
    Ok(Some(trimmed.to_vec()))
}

pub(crate) fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub(crate) fn fnv1a_tagged(tag: u8, bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    hash ^= tag as u64;
    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub(crate) fn hash_hex(s: &str) -> String {
    format!("{:016x}", fnv1a(s.as_bytes()))
}

pub(crate) fn read_first_line_hash_from_file(file: &mut File) -> std::io::Result<Option<String>> {
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(0))?;
    let mut reader = BufReader::new(file.take(MAX_FIRST_LINE_BYTES));
    let mut line = Vec::new();
    let n = reader.read_until(b'\n', &mut line)?;
    if n == 0 {
        return Ok(None);
    }
    let trimmed = trim_ascii(&line);
    if trimmed.is_empty() {
        return Ok(None);
    }
    Ok(Some(format!("{:016x}", fnv1a(trimmed))))
}

pub(crate) fn file_identity_from_file(file: &File, meta: &fs::Metadata) -> Option<String> {
    #[cfg(unix)]
    {
        let _ = file;
        file_identity(meta)
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
        };
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
        if ok != 0 {
            return Some(format!(
                "win:{:x}:{:x}:{:x}",
                info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
            ));
        }
        file_identity(meta)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = file;
        file_identity(meta)
    }
}

pub(crate) fn file_identity(meta: &fs::Metadata) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(format!("{}:{}", meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        meta.created()
            .ok()
            .map(|t| format!("ctime:{}", system_time_ms(t)))
    }
}

pub(crate) fn infer_context_window(model: Option<&str>) -> Option<u64> {
    let lower = model?.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    if lower.contains("claude") {
        if lower.contains("[1m]") || lower.ends_with("-1m") || lower.contains(":1m") {
            Some(1_000_000)
        } else {
            Some(200_000)
        }
    } else {
        None
    }
}

pub(crate) fn record_usage(state: &mut CommonState, usage: ContextUsage) {
    if usage.used_tokens > 0 {
        state.latest_usage = Some(usage);
    }
}

pub(crate) fn json_u64(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

pub(crate) fn truncate_chars(s: &str, max_chars: usize) -> String {
    match s.char_indices().nth(max_chars) {
        None => s.to_owned(),
        Some((idx, _)) => {
            let mut out = String::with_capacity(idx + 3);
            out.push_str(&s[..idx]);
            out.push('…');
            out
        }
    }
}

/// Serialize a `serde_json::Value` into a preview string capped at `max_chars`
/// without allocating a multi-megabyte full JSON serialization first.
pub(crate) fn bounded_json_preview(value: &Value, max_chars: usize) -> String {
    if let Value::String(s) = value {
        return truncate_chars(s.trim(), max_chars);
    }
    struct BoundedWriter {
        buf: String,
        chars: usize,
        limit: usize,
        truncated: bool,
    }
    impl std::io::Write for BoundedWriter {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            if self.truncated {
                return Err(std::io::Error::other("preview limit reached"));
            }
            let s = std::str::from_utf8(data).unwrap_or("");
            for ch in s.chars() {
                if self.chars >= self.limit {
                    self.truncated = true;
                    return Err(std::io::Error::other("preview limit reached"));
                }
                self.buf.push(ch);
                self.chars += 1;
            }
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = BoundedWriter {
        buf: String::with_capacity(max_chars.min(512)),
        chars: 0,
        limit: max_chars,
        truncated: false,
    };
    let _ = serde_json::to_writer(&mut writer, value);
    if writer.truncated {
        writer.buf.push('…');
    }
    writer.buf
}

pub(crate) fn first_line_preview(s: &str, max_chars: usize) -> Option<String> {
    s.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| truncate_chars(line, max_chars))
}

pub(crate) fn years_to_days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub(crate) fn parse_iso8601_ms(s: &str) -> Option<u64> {
    let bytes = s.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    let parse_digits = |slice: &[u8]| -> Option<u32> {
        if slice.is_empty() || !slice.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(slice).ok()?.parse().ok()
    };
    let year = parse_digits(&bytes[0..4])? as i64;
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let month = parse_digits(&bytes[5..7])?;
    let day = parse_digits(&bytes[8..10])?;
    if !matches!(bytes[10], b'T' | b't' | b' ') {
        return None;
    }
    let hour = parse_digits(&bytes[11..13])?;
    if bytes[13] != b':' {
        return None;
    }
    let minute = parse_digits(&bytes[14..16])?;
    if bytes[16] != b':' {
        return None;
    }
    let second = parse_digits(&bytes[17..19])?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut index = 19usize;
    let mut millis = 0u64;
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        let frac = &s[start..index];
        if frac.is_empty() {
            return None;
        }
        let mut value = 0u64;
        let mut digits = 0u32;
        for b in frac.bytes().take(3) {
            value = value * 10 + (b - b'0') as u64;
            digits += 1;
        }
        while digits < 3 {
            value *= 10;
            digits += 1;
        }
        millis = value;
    }
    let mut offset_minutes: i64 = 0;
    if index < bytes.len() {
        match bytes[index] {
            b'Z' | b'z' => {
                index += 1;
            }
            b'+' | b'-' => {
                let sign = if bytes[index] == b'-' { -1 } else { 1 };
                index += 1;
                if index + 2 > bytes.len() {
                    return None;
                }
                let oh = parse_digits(&bytes[index..index + 2])? as i64;
                index += 2;
                let minutes: i64 = if index < bytes.len() && bytes[index] == b':' {
                    index += 1;
                    if index + 2 > bytes.len() {
                        return None;
                    }
                    let m = parse_digits(&bytes[index..index + 2])? as i64;
                    index += 2;
                    m
                } else if index + 2 <= bytes.len() {
                    let m = parse_digits(&bytes[index..index + 2])? as i64;
                    index += 2;
                    m
                } else {
                    0
                };
                if oh > 23 || minutes > 59 {
                    return None;
                }
                offset_minutes = sign * (oh * 60 + minutes);
            }
            _ => return None,
        }
    }
    if index != bytes.len() {
        return None;
    }
    let days = years_to_days(year, month as i64, day as i64);
    let total_secs = days * 86_400 + hour as i64 * 3600 + minute as i64 * 60 + second as i64
        - offset_minutes * 60;
    if total_secs < 0 {
        return None;
    }
    Some(total_secs as u64 * 1000 + millis)
}

fn normalize_epoch_u64(n: u64) -> u64 {
    if n >= 100_000_000_000_000_000 {
        // Nanoseconds -> ms
        n / 1_000_000
    } else if n >= 100_000_000_000_000 {
        // Microseconds -> ms
        n / 1_000
    } else if n >= 100_000_000_000 {
        // Milliseconds
        n
    } else {
        // Seconds -> ms
        n.saturating_mul(1_000)
    }
}

pub(crate) fn parse_timestamp_ms(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    if let Some(n) = value.as_u64() {
        return Some(normalize_epoch_u64(n));
    }
    if let Some(n) = value.as_i64()
        && n >= 0
    {
        return Some(normalize_epoch_u64(n as u64));
    }
    if let Some(f) = value.as_f64()
        && f.is_finite()
        && f >= 0.0
    {
        if f >= 100_000_000_000.0 {
            return Some(normalize_epoch_u64(f.round() as u64));
        } else {
            return Some((f * 1000.0).round() as u64);
        }
    }
    let s = value.as_str()?.trim();
    if s.is_empty() {
        return None;
    }
    parse_iso8601_ms(s)
}

pub(crate) fn content_to_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let mut parts = Vec::new();
            for item in items {
                match item {
                    Value::String(s) => parts.push(s.clone()),
                    Value::Object(obj) => {
                        let typ = obj.get("type").and_then(Value::as_str).unwrap_or("");
                        if matches!(typ, "text" | "input_text" | "output_text" | "summary_text")
                            && let Some(text) = obj.get("text").and_then(Value::as_str)
                        {
                            parts.push(text.to_owned());
                        } else if matches!(typ, "image" | "input_image") {
                            parts.push("[image]".to_owned());
                        } else if let Some(text) = obj.get("text").and_then(Value::as_str) {
                            parts.push(text.to_owned());
                        } else {
                            parts.push(item.to_string());
                        }
                    }
                    other => parts.push(other.to_string()),
                }
            }
            parts.join("\n")
        }
        Value::Object(obj) => {
            if let Some(text) = obj.get("text").and_then(Value::as_str) {
                text.to_owned()
            } else if let Some(output) = obj.get("output").and_then(Value::as_str) {
                output.to_owned()
            } else {
                value.to_string()
            }
        }
        other => other.to_string(),
    }
}

pub(crate) fn describe_attachment(block: &Value, kind: &str) -> String {
    if let Some(url) = block
        .pointer("/source/url")
        .and_then(Value::as_str)
        .or_else(|| block.get("image_url").and_then(Value::as_str))
        .or_else(|| block.get("url").and_then(Value::as_str))
        .or_else(|| block.get("path").and_then(Value::as_str))
    {
        return truncate_chars(url, 500);
    }
    if let Some(media_type) = block
        .pointer("/source/media_type")
        .and_then(Value::as_str)
        .or_else(|| block.get("media_type").and_then(Value::as_str))
    {
        return format!("{kind}:{media_type}");
    }
    kind.to_owned()
}

pub(crate) fn extract_attachments(value: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };
    items
        .iter()
        .map(|item| match item {
            Value::String(s) => truncate_chars(s, 500),
            _ => describe_attachment(item, "image"),
        })
        .collect()
}

pub(crate) fn extract_file_path(value: &Value) -> Option<String> {
    let obj = value.as_object()?;
    for key in [
        "file_path",
        "filePath",
        "FilePath",
        "path",
        "Path",
        "file",
        "File",
        "notebook_path",
        "target_file",
        "TargetFile",
    ] {
        if let Some(path) = obj
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(path.to_owned());
        }
    }
    obj.get("toolUseResult").and_then(extract_file_path)
}

pub(crate) fn diff_stats_from_unified_diff(text: &str) -> Option<(u32, u32)> {
    let mut added = 0u32;
    let mut removed = 0u32;
    for line in text.lines() {
        if line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        if line.starts_with('+') {
            added = added.saturating_add(1);
        } else if line.starts_with('-') {
            removed = removed.saturating_add(1);
        }
    }
    (added > 0 || removed > 0).then_some((added, removed))
}

pub(crate) fn diff_stats_from_structured_patch(patch: &Value) -> Option<(u32, u32)> {
    match patch {
        Value::String(text) => diff_stats_from_unified_diff(text),
        Value::Array(hunks) => {
            let mut added = 0u32;
            let mut removed = 0u32;
            let mut saw_lines = false;
            for hunk in hunks {
                let Some(lines) = hunk.get("lines").and_then(Value::as_array) else {
                    continue;
                };
                saw_lines = true;
                for line in lines.iter().filter_map(Value::as_str) {
                    if line.starts_with("+++") || line.starts_with("---") {
                        continue;
                    }
                    if line.starts_with('+') {
                        added = added.saturating_add(1);
                    } else if line.starts_with('-') {
                        removed = removed.saturating_add(1);
                    }
                }
            }
            (saw_lines && (added > 0 || removed > 0)).then_some((added, removed))
        }
        Value::Object(obj) => obj
            .get("lines")
            .and_then(diff_stats_from_structured_patch)
            .or_else(|| {
                obj.get("unified_diff")
                    .and_then(Value::as_str)
                    .and_then(diff_stats_from_unified_diff)
            }),
        _ => None,
    }
}

pub(crate) fn strings_diff_stats(old: Option<&Value>, new: Option<&Value>) -> Option<(u32, u32)> {
    let old = old.and_then(Value::as_str);
    let new = new.and_then(Value::as_str);
    let count = |s: &str| -> u32 {
        if s.is_empty() {
            0
        } else {
            s.lines().count().min(u32::MAX as usize) as u32
        }
    };
    match (old, new) {
        (Some(o), Some(n)) => Some((count(n), count(o))),
        (Some(o), None) => Some((0, count(o))),
        (None, Some(n)) => Some((count(n), 0)),
        _ => None,
    }
}

pub(crate) fn tool_input_diff_stats(name: &str, input: &Value) -> Option<(u32, u32)> {
    if let Some(edits) = input.get("edits").and_then(Value::as_array) {
        let mut added = 0u32;
        let mut removed = 0u32;
        let mut any = false;
        for edit in edits {
            if let Some((a, r)) = strings_diff_stats(edit.get("old_string"), edit.get("new_string"))
            {
                added = added.saturating_add(a);
                removed = removed.saturating_add(r);
                any = true;
            }
        }
        if any {
            return Some((added, removed));
        }
    }
    if let Some(stats) = strings_diff_stats(input.get("old_string"), input.get("new_string")) {
        return Some(stats);
    }
    if let Some(content) = input.get("content").and_then(Value::as_str)
        && name.to_ascii_lowercase().contains("write")
    {
        let lines = if content.is_empty() {
            0
        } else {
            content.lines().count().min(u32::MAX as usize) as u32
        };
        return Some((lines, 0));
    }
    None
}

pub(crate) fn tool_result_diff_stats(result: &Value) -> Option<(u32, u32)> {
    if result.is_null() {
        return None;
    }
    if let Some(stats) = strings_diff_stats(result.get("oldString"), result.get("newString")) {
        return Some(stats);
    }
    if let Some(stats) = result
        .get("structuredPatch")
        .and_then(diff_stats_from_structured_patch)
    {
        return Some(stats);
    }
    if let Some(git_diff) = result.get("gitDiff") {
        if let Some(stats) = git_diff
            .get("patch")
            .and_then(Value::as_str)
            .and_then(diff_stats_from_unified_diff)
        {
            return Some(stats);
        }
        if let Some(stats) = git_diff.as_str().and_then(diff_stats_from_unified_diff) {
            return Some(stats);
        }
    }
    result
        .get("patch")
        .and_then(Value::as_str)
        .and_then(diff_stats_from_unified_diff)
}

pub(crate) fn file_from_patch(patch: &str) -> Option<String> {
    for line in patch.lines() {
        let trimmed = line.trim();
        if let Some(path) = trimmed
            .strip_prefix("*** Add File: ")
            .or_else(|| trimmed.strip_prefix("*** Update File: "))
            .or_else(|| trimmed.strip_prefix("*** Delete File: "))
            .or_else(|| trimmed.strip_prefix("+++ b/"))
        {
            let path = path.trim();
            if !path.is_empty() && path != "/dev/null" {
                return Some(path.to_owned());
            }
        }
    }
    None
}

pub(crate) fn diff_stats_from_patch_text(patch: &str) -> Option<(u32, u32)> {
    let mut added = 0u32;
    let mut removed = 0u32;
    for line in patch.lines() {
        if line.starts_with("***") || line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        if line.starts_with('+') {
            added = added.saturating_add(1);
        } else if line.starts_with('-') {
            removed = removed.saturating_add(1);
        }
    }
    (added > 0 || removed > 0).then_some((added, removed))
}

pub(crate) fn cap_diff(diff: String) -> Option<String> {
    let trimmed = diff.trim_matches('\n');
    if trimmed.is_empty() {
        return None;
    }
    Some(truncate_chars(trimmed, MAX_DIFF_CHARS))
}

/// Builds a compact unified-diff hunk comparing `old` and `new` with up to 2
/// lines of unchanged leading/trailing context.
pub(crate) fn format_replace_diff(old: &str, new: &str) -> Option<String> {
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
    let new_start = prefix - ctx_pre;
    let old_end = old_lines.len() - suffix + ctx_post;
    let new_end = new_lines.len() - suffix + ctx_post;
    let mut out = String::new();
    out.push_str(&format!(
        "@@ -{},{} +{},{} @@\n",
        old_start + 1,
        old_end - old_start,
        new_start + 1,
        new_end - new_start,
    ));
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
    cap_diff(out)
}

pub(crate) fn format_added_file_diff(content: &str) -> Option<String> {
    if content.is_empty() {
        return None;
    }
    let lines: Vec<&str> = content.lines().collect();
    let mut out = format!("@@ -0,0 +1,{} @@\n", lines.len());
    for line in lines {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    cap_diff(out)
}

pub(crate) fn extract_diff_from_structured_patch(patch: &Value) -> Option<String> {
    match patch {
        Value::String(text) => cap_diff(text.clone()),
        Value::Array(hunks) => {
            let mut out = String::new();
            for hunk in hunks {
                let Some(lines) = hunk.get("lines").and_then(Value::as_array) else {
                    continue;
                };
                let old_s = hunk.get("oldStart").and_then(Value::as_u64).unwrap_or(1);
                let old_l = hunk.get("oldLines").and_then(Value::as_u64).unwrap_or(0);
                let new_s = hunk.get("newStart").and_then(Value::as_u64).unwrap_or(1);
                let new_l = hunk.get("newLines").and_then(Value::as_u64).unwrap_or(0);
                out.push_str(&format!("@@ -{old_s},{old_l} +{new_s},{new_l} @@\n"));
                for line in lines.iter().filter_map(Value::as_str) {
                    out.push_str(line);
                    out.push('\n');
                }
            }
            cap_diff(out)
        }
        Value::Object(obj) => obj
            .get("unified_diff")
            .and_then(Value::as_str)
            .and_then(|s| cap_diff(s.to_owned()))
            .or_else(|| {
                obj.get("lines")
                    .and_then(extract_diff_from_structured_patch)
            }),
        _ => None,
    }
}

pub(crate) fn tool_input_diff(name: &str, input: &Value) -> Option<String> {
    if let Some(edits) = input.get("edits").and_then(Value::as_array) {
        let mut chunks = Vec::new();
        for edit in edits {
            if let (Some(o), Some(n)) = (
                edit.get("old_string").and_then(Value::as_str),
                edit.get("new_string").and_then(Value::as_str),
            ) && let Some(d) = format_replace_diff(o, n)
            {
                chunks.push(d);
            }
        }
        if !chunks.is_empty() {
            return cap_diff(chunks.join("\n"));
        }
    }
    if let (Some(o), Some(n)) = (
        input.get("old_string").and_then(Value::as_str),
        input.get("new_string").and_then(Value::as_str),
    ) {
        return format_replace_diff(o, n);
    }
    if name.to_ascii_lowercase().contains("write")
        && let Some(content) = input.get("content").and_then(Value::as_str)
    {
        return format_added_file_diff(content);
    }
    None
}

pub(crate) fn tool_result_diff(result: &Value) -> Option<String> {
    if result.is_null() {
        return None;
    }
    if let Some(diff) = result
        .get("structuredPatch")
        .and_then(extract_diff_from_structured_patch)
    {
        return Some(diff);
    }
    if let Some(git_diff) = result.get("gitDiff") {
        if let Some(diff) = git_diff
            .get("patch")
            .and_then(Value::as_str)
            .and_then(|s| cap_diff(s.to_owned()))
        {
            return Some(diff);
        }
        if let Some(diff) = git_diff.as_str().and_then(|s| cap_diff(s.to_owned())) {
            return Some(diff);
        }
    }
    if let Some(diff) = result
        .get("patch")
        .and_then(Value::as_str)
        .and_then(|s| cap_diff(s.to_owned()))
    {
        return Some(diff);
    }
    if let (Some(o), Some(n)) = (
        result.get("oldString").and_then(Value::as_str),
        result.get("newString").and_then(Value::as_str),
    ) {
        return format_replace_diff(o, n);
    }
    None
}

pub(crate) fn extract_diff_from_change_value(change: &Value) -> Option<String> {
    match change {
        Value::String(text) => cap_diff(text.clone()),
        Value::Object(obj) => {
            for key in ["unified_diff", "diff", "patch"] {
                if let Some(d) = obj
                    .get(key)
                    .and_then(Value::as_str)
                    .and_then(|s| cap_diff(s.to_owned()))
                {
                    return Some(d);
                }
            }
            if let (Some(o), Some(n)) = (
                obj.get("old_string").and_then(Value::as_str),
                obj.get("new_string").and_then(Value::as_str),
            ) {
                return format_replace_diff(o, n);
            }
            if let (Some(o), Some(n)) = (
                obj.get("old_content").and_then(Value::as_str),
                obj.get("new_content").and_then(Value::as_str),
            ) {
                return format_replace_diff(o, n);
            }
            if let Some(added) = obj
                .get("add")
                .and_then(|v| v.get("content"))
                .and_then(Value::as_str)
            {
                return format_added_file_diff(added);
            }
            if let Some(removed) = obj
                .get("delete")
                .and_then(|v| v.get("content"))
                .and_then(Value::as_str)
            {
                return format_replace_diff(removed, "");
            }
            for key in ["update", "file", "value"] {
                if let Some(inner) = obj.get(key)
                    && let Some(d) = extract_diff_from_change_value(inner)
                {
                    return Some(d);
                }
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn generic_input_diff(name: &str, args: &Value) -> Option<String> {
    for key in ["patch", "diff", "unified_diff"] {
        if let Some(s) = args.get(key).and_then(Value::as_str)
            && let Some(d) = cap_diff(s.to_owned())
        {
            return Some(d);
        }
    }
    let old = args
        .get("oldString")
        .or_else(|| args.get("old_string"))
        .or_else(|| args.get("oldText"))
        .or_else(|| args.get("Target"))
        .or_else(|| args.get("TargetContent"))
        .and_then(Value::as_str);
    let new = args
        .get("newString")
        .or_else(|| args.get("new_string"))
        .or_else(|| args.get("newText"))
        .or_else(|| args.get("Replacement"))
        .or_else(|| args.get("ReplacementContent"))
        .and_then(Value::as_str);
    if let (Some(o), Some(n)) = (old, new) {
        return format_replace_diff(o, n);
    }
    let lower = name.to_ascii_lowercase();
    if (lower.contains("write") || lower == "edit")
        && let Some(content) = args
            .get("content")
            .or_else(|| args.get("Content"))
            .or_else(|| args.get("CodeContent"))
            .and_then(Value::as_str)
    {
        return format_added_file_diff(content);
    }
    None
}

pub(crate) fn command_to_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect::<Vec<_>>()
            .join(" "),
        other => other.to_string(),
    }
}

pub(crate) fn extract_command_from_input(input: &Value) -> Option<String> {
    if let Some(command) = input.get("command").or_else(|| input.get("cmd")) {
        let text = command_to_string(command);
        if !text.trim().is_empty() {
            return Some(text);
        }
    }
    if let Some(command) = input
        .pointer("/action/exec/command")
        .or_else(|| input.pointer("/action/command"))
    {
        let text = command_to_string(command);
        if !text.trim().is_empty() {
            return Some(text);
        }
    }
    if let Some(s) = input.as_str()
        && !s.trim().is_empty()
    {
        return Some(s.to_owned());
    }
    None
}

pub(crate) fn summarize_tool_input(name: &str, input: &Value, file_path: Option<&str>) -> String {
    let lower = name.to_ascii_lowercase();
    if matches!(lower.as_str(), "bash" | "shell" | "exec")
        || lower.contains("exec")
        || lower.contains("shell")
    {
        if let Some(command) = extract_command_from_input(input) {
            return truncate_chars(command.trim(), 200);
        }
    }
    if lower.contains("patch") || lower == "edit" {
        if let Some(patch) = extract_patch_text(input)
            && let Some(path) = file_from_patch(&patch)
        {
            return truncate_chars(&path, 200);
        }
    }
    if lower.contains("grep")
        || lower.contains("glob")
        || lower.contains("search")
        || lower.contains("find")
    {
        let pattern = input
            .get("pattern")
            .and_then(Value::as_str)
            .or_else(|| input.get("query").and_then(Value::as_str));
        let path = input.get("path").and_then(Value::as_str);
        let mut summary = String::new();
        if let Some(pattern) = pattern {
            summary.push_str(pattern);
        }
        if let Some(path) = path {
            if !summary.is_empty() {
                summary.push(' ');
            }
            summary.push_str(path);
        }
        if !summary.is_empty() {
            return truncate_chars(&summary, 200);
        }
    }
    if lower.starts_with("web") {
        if let Some(text) = input
            .get("url")
            .and_then(Value::as_str)
            .or_else(|| input.get("query").and_then(Value::as_str))
        {
            return truncate_chars(text, 200);
        }
    }
    if let Some(description) = input.get("description").and_then(Value::as_str)
        && !description.trim().is_empty()
    {
        return truncate_chars(description.trim(), 200);
    }
    if let Some(path) = file_path {
        return truncate_chars(path, 200);
    }
    if input.is_null() {
        return name.to_owned();
    }
    let compact = match input {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    if compact.trim().is_empty() || compact == "{}" {
        name.to_owned()
    } else {
        truncate_chars(compact.trim(), 200)
    }
}

pub(crate) fn extract_patch_text(value: &Value) -> Option<String> {
    let looks_like_patch = |s: &str| {
        s.contains("*** Begin Patch")
            || s.contains("*** Update File:")
            || s.contains("*** Add File:")
            || s.contains("*** Delete File:")
    };
    match value {
        Value::String(s) => looks_like_patch(s).then(|| s.clone()),
        Value::Object(obj) => {
            for key in ["input", "patch", "raw", "content"] {
                if let Some(s) = obj.get(key).and_then(Value::as_str)
                    && looks_like_patch(s)
                {
                    return Some(s.to_owned());
                }
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn normalize_agent_tool_name(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "bash" | "shell" | "run_command" | "execute_command" | "exec" | "exec_command" => {
            "Bash".to_owned()
        }
        "read" | "read_file" | "view_file" => "Read".to_owned(),
        "edit" | "edit_file" | "replace_file_content" | "apply_patch" => "Edit".to_owned(),
        "write" | "write_file" | "write_to_file" => "Write".to_owned(),
        "grep" | "glob" | "search" | "search_web" | "web_search" | "grep_search" | "find_files"
        | "find_by_name" => "Search".to_owned(),
        "update_steps" | "enter_plan_mode" | "exit_plan_mode" => "Plan".to_owned(),
        "manage_task" => "Task".to_owned(),
        "schedule" => "Schedule".to_owned(),
        "invoke_subagent" | "manage_subagents" => "Subagent".to_owned(),
        "send_message" => "Message".to_owned(),
        "generate_image" => "Image".to_owned(),
        "ask_question" => "Question".to_owned(),
        "update_focus" => "Focus".to_owned(),
        "call_mcp_tool" => "MCP".to_owned(),
        _ if raw.trim().is_empty() => "Tool".to_owned(),
        _ => raw.trim().to_owned(),
    }
}

pub(crate) fn line_delta_stats(old_text: &str, new_text: &str) -> Option<(u32, u32)> {
    let added = new_text.lines().count() as u32;
    let removed = old_text.lines().count() as u32;
    (added > 0 || removed > 0).then_some((added, removed))
}

pub(crate) fn build_generic_tool_meta(raw_name: &str, args: &Value) -> ToolMeta {
    let name = normalize_agent_tool_name(raw_name);
    let file_path = extract_file_path(args);
    let summary = args
        .get("toolSummary")
        .or_else(|| args.get("description"))
        .or_else(|| args.get("command"))
        .or_else(|| args.get("CommandLine"))
        .or_else(|| args.get("pattern"))
        .or_else(|| args.get("query"))
        .and_then(Value::as_str)
        .and_then(|s| first_line_preview(s, 140))
        .or_else(|| file_path.clone())
        .unwrap_or_else(|| name.clone());
    let input_preview = args
        .get("command")
        .or_else(|| args.get("CommandLine"))
        .and_then(Value::as_str)
        .map(|s| truncate_chars(s, MAX_PREVIEW_CHARS))
        .or_else(|| {
            if args.is_object() {
                Some(bounded_json_preview(args, MAX_PREVIEW_CHARS))
            } else {
                None
            }
        });
    let diff_stats = args
        .get("oldString")
        .or_else(|| args.get("old_string"))
        .or_else(|| args.get("oldText"))
        .or_else(|| args.get("Target"))
        .and_then(Value::as_str)
        .zip(
            args.get("newString")
                .or_else(|| args.get("new_string"))
                .or_else(|| args.get("newText"))
                .or_else(|| args.get("Replacement"))
                .and_then(Value::as_str),
        )
        .and_then(|(old_s, new_s)| line_delta_stats(old_s, new_s))
        .or_else(|| {
            args.get("content")
                .or_else(|| args.get("Content"))
                .and_then(Value::as_str)
                .map(|c| (c.lines().count() as u32, 0))
                .filter(|(a, _)| *a > 0)
        });
    let diff = generic_input_diff(&name, args);
    ToolMeta {
        name,
        summary,
        input_preview,
        file_path,
        diff_stats,
        diff,
    }
}

#[cfg(test)]
mod tests {
    use crate::transcript::adapters::opencode::parse_opencode_messages_json;
    use crate::transcript::test_support::*;
    use serde_json::json;

    #[test]
    fn context_usage_extracted_for_claude_codex_pi_and_opencode() {
        let dir = TempDir::new("context-usage");

        // Claude Code: input + cache_creation + cache_read + output, inferred 200k window.
        let claude = dir.write(
            "claude.jsonl",
            &format!(
                "{}\n{}\n",
                json!({
                    "type": "assistant",
                    "timestamp": "2026-12-31T10:00:00Z",
                    "message": {
                        "id": "m1",
                        "model": "claude-sonnet-4-5-20250929",
                        "usage": {
                            "input_tokens": 2000,
                            "cache_creation_input_tokens": 12000,
                            "cache_read_input_tokens": 68000,
                            "output_tokens": 2000
                        },
                        "content": [{ "type": "text", "text": "Hi" }]
                    }
                }),
                // Trailing record without usage must not erase latest_usage.
                json!({
                    "type": "user",
                    "message": { "role": "user", "content": "next" }
                })
            ),
        );
        let res = tail(&claude, None, 50);
        let usage = res.context_usage.expect("claude usage");
        assert_eq!(usage.used_tokens, 84_000);
        assert_eq!(usage.window_tokens, Some(200_000));
        assert_eq!(usage.percent(), Some(42));
        assert_eq!(usage.model.as_deref(), Some("claude-sonnet-4-5-20250929"));

        // Codex CLI: turn_context supplies model, token_count supplies last_token_usage + window.
        let codex = dir.write(
            "rollout-ctx.jsonl",
            &format!(
                "{}\n{}\n",
                json!({
                    "type": "turn_context",
                    "payload": { "model": "gpt-5.4" }
                }),
                json!({
                    "type": "event_msg",
                    "timestamp": "2026-12-31T10:01:00Z",
                    "payload": {
                        "type": "token_count",
                        "info": {
                            "last_token_usage": {
                                "input_tokens": 48000,
                                "cached_input_tokens": 40000,
                                "output_tokens": 2000,
                                "total_tokens": 50000
                            },
                            "model_context_window": 200000
                        }
                    }
                })
            ),
        );
        let res = tail(&codex, None, 50);
        let usage = res.context_usage.expect("codex usage");
        assert_eq!(usage.used_tokens, 50_000);
        assert_eq!(usage.window_tokens, Some(200_000));
        assert_eq!(usage.percent(), Some(25));
        assert_eq!(usage.model.as_deref(), Some("gpt-5.4"));

        // Pi: totalTokens + unknown window => percent() is None.
        let pi = dir.write(
            "pi.jsonl",
            &format!(
                "{}\n",
                json!({
                    "type": "message",
                    "id": "p1",
                    "message": {
                        "role": "assistant",
                        "model": "openai/gpt-4o",
                        "usage": {
                            "input": 1000,
                            "cacheRead": 5000,
                            "cacheWrite": 0,
                            "output": 500,
                            "totalTokens": 6500
                        },
                        "content": [{ "type": "text", "text": "ok" }]
                    }
                })
            ),
        );
        let res = tail(&pi, None, 50);
        let usage = res.context_usage.expect("pi usage");
        assert_eq!(usage.used_tokens, 6_500);
        assert_eq!(usage.window_tokens, None);
        assert_eq!(usage.percent(), None);

        // OpenCode: assistant row data.tokens + modelID.
        let rows = vec![json!({
            "id": "m_oc",
            "type": "assistant",
            "seq": 1,
            "ts": 1798645201000u64,
            "data": {
                "modelID": "claude-sonnet-4-5",
                "tokens": {
                    "input": 10000,
                    "output": 1000,
                    "reasoning": 500,
                    "cache": { "read": 48500, "write": 0 }
                }
            },
            "parts": []
        })];
        let (_, _, usage) = parse_opencode_messages_json("ses_oc", &rows, 0);
        let usage = usage.expect("opencode usage");
        assert_eq!(usage.used_tokens, 60_000);
        assert_eq!(usage.window_tokens, Some(200_000));
        assert_eq!(usage.percent(), Some(30));
    }
}
