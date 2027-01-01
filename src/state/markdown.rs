//! Pure helpers for Markdown editing modes, safety guards, callout detection,
//! and local/relative image path resolution.

use std::path::{Path, PathBuf};

/// Editing mode for Markdown tabs (`Live` = inline WYSIWYG, `Source` = raw text, `Reader` = full read-only Markdown + RaTeX math).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MarkdownMode {
    #[default]
    Live,
    Source,
    Reader,
}

/// Splits optional leading YAML frontmatter (`---\n...\n---`) from Markdown body without mutating bytes.
pub fn split_yaml_frontmatter(text: &str) -> (Option<&str>, &str) {
    let s = text.strip_prefix('\u{feff}').unwrap_or(text);
    let prefix_len = if s.starts_with("---\r\n") {
        5
    } else if s.starts_with("---\n") {
        4
    } else {
        return (None, text);
    };
    let rest = &s[prefix_len..];
    let mut offset = 0usize;
    for chunk in rest.split_inclusive('\n') {
        let trimmed = chunk.trim_end_matches(['\r', '\n']);
        if trimmed == "---" || trimmed == "..." {
            let fm = &rest[..offset];
            let body = &rest[offset + chunk.len()..];
            return (Some(fm.trim_end()), body);
        }
        offset += chunk.len();
    }
    (None, text)
}

/// Checks whether a Markdown document contains LaTeX math delimiters (`$$` or inline `$x$`).
pub fn has_latex_math(text: &str) -> bool {
    let mut in_fence = false;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if t.contains("$$") {
            return true;
        }
    }
    false
}

/// Returns `true` for Markdown document extensions supported by Live WYSIWYG editing.
pub fn is_markdown_path(path_or_name: &str) -> bool {
    let lower = path_or_name.trim().to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown") || lower.ends_with(".mdx")
}

/// Checks whether a Markdown document starts with YAML frontmatter (`---\n...\n---`).
pub fn has_yaml_frontmatter(text: &str) -> bool {
    let s = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(rest) = s
        .strip_prefix("---\r\n")
        .or_else(|| s.strip_prefix("---\n"))
    else {
        return false;
    };
    for line in rest.lines() {
        let t = line.trim_end_matches('\r');
        if t == "---" || t == "..." {
            return true;
        }
    }
    false
}

/// Checks for raw block-level HTML tags outside fenced code blocks that `MarkdownFormat`
/// could normalize or strip on round-trip.
pub fn has_complex_raw_html(text: &str) -> bool {
    let mut in_fence = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let low = trimmed.to_ascii_lowercase();
        for tag in [
            "<div", "<script", "<style", "<iframe", "<svg", "<picture", "<video", "<audio",
            "<form", "<!--",
        ] {
            if low.starts_with(tag) {
                return true;
            }
        }
    }
    false
}

/// Returns a short reason key if opening `text` directly in `Live` mode should safely
/// fall back to `Reader` (for frontmatter/math) or `Source` mode.
pub fn force_source_reason(text: &str, truncated: bool) -> Option<&'static str> {
    if truncated {
        return Some("md.fallback.truncated");
    }
    if has_yaml_frontmatter(text) {
        return Some("md.fallback.frontmatter");
    }
    if has_complex_raw_html(text) {
        return Some("md.fallback.html");
    }
    None
}

/// A Markdown heading for the right-hand document outline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdHeading {
    /// 1 (largest) to 6.
    pub level: u8,
    /// Heading text with inline Markdown markers stripped.
    pub title: String,
    /// 1-based source line.
    pub line: usize,
}

/// Extracts ATX (`# Title`) and setext (`Title` underlined with `===`/`---`)
/// headings in document order, skipping YAML frontmatter and fenced code blocks.
pub fn extract_headings(text: &str) -> Vec<MdHeading> {
    let s = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (_, body) = split_yaml_frontmatter(s);
    let start_line = if body.len() < s.len() {
        s[..s.len() - body.len()].matches('\n').count()
    } else {
        0
    };
    let lines: Vec<&str> = s
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let mut out = Vec::new();
    let mut fence: Option<(u8, usize)> = None;
    let mut i = start_line;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start_matches(' ');
        let indent = line.len() - trimmed.len();
        if let Some((ch, n)) = fence {
            if indent <= 3 {
                let t = trimmed.trim_end();
                let count = t.bytes().take_while(|b| *b == ch).count();
                if count >= n && t[count..].trim().is_empty() {
                    fence = None;
                }
            }
            i += 1;
            continue;
        }
        if indent <= 3 && (trimmed.starts_with("```") || trimmed.starts_with("~~~")) {
            let ch = trimmed.as_bytes()[0];
            let count = trimmed.bytes().take_while(|b| *b == ch).count();
            if count >= 3 {
                fence = Some((ch, count));
                i += 1;
                continue;
            }
        }
        if let Some((level, title)) = parse_atx_heading(line) {
            out.push(MdHeading {
                level,
                title,
                line: i + 1,
            });
            i += 1;
            continue;
        }
        // Setext heading: a paragraph line underlined with `===` or `---`.
        if !trimmed.is_empty()
            && setext_level(trimmed).is_none()
            && !trimmed.starts_with(['#', '>', '|', '<'])
            && !trimmed.starts_with("- ")
            && !trimmed.starts_with("* ")
            && !trimmed.starts_with("+ ")
            && let Some(level) = lines.get(i + 1).and_then(|next| setext_level(next))
        {
            let title = plain_inline_heading(trimmed);
            if !title.is_empty() {
                out.push(MdHeading {
                    level,
                    title,
                    line: i + 1,
                });
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    out
}

fn parse_atx_heading(line: &str) -> Option<(u8, String)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    let mut title = rest.trim();
    let without_closing = title.trim_end_matches('#');
    if without_closing.len() != title.len()
        && (without_closing.is_empty() || without_closing.ends_with([' ', '\t']))
    {
        title = without_closing.trim_end();
    }
    let title = plain_inline_heading(title);
    (!title.is_empty()).then_some((hashes as u8, title))
}

fn setext_level(line: &str) -> Option<u8> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let t = trimmed.trim_end();
    if t.is_empty() {
        return None;
    }
    if t.bytes().all(|b| b == b'=') {
        Some(1)
    } else if t.bytes().all(|b| b == b'-') {
        Some(2)
    } else {
        None
    }
}

/// Strips inline Markdown markers from a heading's text so the outline shows
/// what the rendered heading reads (`**bold**` → `bold`, `[a](b)` → `a`).
fn plain_inline_heading(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '`' => {
                let mut n = 1;
                while i + n < chars.len() && chars[i + n] == '`' {
                    n += 1;
                }
                let mut j = i + n;
                let mut found = None;
                while j < chars.len() {
                    if chars[j] == '`' {
                        let m = chars[j..].iter().take_while(|c| **c == '`').count();
                        if m == n {
                            found = Some(j);
                            break;
                        }
                        j += m;
                    } else {
                        j += 1;
                    }
                }
                if let Some(end) = found {
                    out.extend(&chars[i + n..end]);
                    i = end + n;
                } else {
                    i += n;
                }
            }
            '!' if i + 1 < chars.len() && chars[i + 1] == '[' => {
                if let Some((text, next)) = parse_inline_link(&chars, i + 1) {
                    out.push_str(&plain_inline_heading(&text));
                    i = next;
                } else {
                    out.push('!');
                    i += 1;
                }
            }
            '[' => {
                if let Some((text, next)) = parse_inline_link(&chars, i) {
                    out.push_str(&plain_inline_heading(&text));
                    i = next;
                } else {
                    out.push('[');
                    i += 1;
                }
            }
            '<' => {
                if let Some(end) = chars[i..].iter().position(|c| *c == '>') {
                    i += end + 1;
                } else {
                    out.push('<');
                    i += 1;
                }
            }
            '*' | '~' => {
                let c = chars[i];
                while i < chars.len() && chars[i] == c {
                    i += 1;
                }
            }
            '_' => {
                let prev_alnum = i > 0 && chars[i - 1].is_alphanumeric();
                if prev_alnum {
                    out.push('_');
                    i += 1;
                } else {
                    while i < chars.len() && chars[i] == '_' {
                        i += 1;
                    }
                }
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_inline_link(chars: &[char], start: usize) -> Option<(String, usize)> {
    let mut depth = 0usize;
    let mut i = start;
    while i < chars.len() {
        match chars[i] {
            '[' => depth += 1,
            ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        i += 1;
    }
    if i >= chars.len() {
        return None;
    }
    let text: String = chars[start + 1..i].iter().collect();
    let mut j = i + 1;
    if j >= chars.len() || chars[j] != '(' {
        return None;
    }
    let mut paren = 0usize;
    while j < chars.len() {
        match chars[j] {
            '(' => paren += 1,
            ')' => {
                paren = paren.saturating_sub(1);
                if paren == 0 {
                    return Some((text, j + 1));
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// GFM alert/callout categories recognized at the start of a blockquote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalloutKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl CalloutKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Note => "NOTE",
            Self::Tip => "TIP",
            Self::Important => "IMPORTANT",
            Self::Warning => "WARNING",
            Self::Caution => "CAUTION",
        }
    }

    pub fn token_name(self) -> &'static str {
        match self {
            Self::Note => "primary",
            Self::Tip => "git-add",
            Self::Important => "status-done",
            Self::Warning => "status-blocked",
            Self::Caution => "git-del",
        }
    }
}

/// Detects a leading GitHub-style callout marker (`[!NOTE]`, `[!TIP]`, `[!IMPORTANT]`,
/// `[!WARNING]`, `[!CAUTION]`) inside a blockquote's first text paragraph.
pub fn parse_callout_kind(first_line: &str) -> Option<CalloutKind> {
    let t = first_line.trim_start();
    if t.starts_with("[!NOTE]") || t.starts_with("[!note]") {
        Some(CalloutKind::Note)
    } else if t.starts_with("[!TIP]") || t.starts_with("[!tip]") {
        Some(CalloutKind::Tip)
    } else if t.starts_with("[!IMPORTANT]") || t.starts_with("[!important]") {
        Some(CalloutKind::Important)
    } else if t.starts_with("[!WARNING]") || t.starts_with("[!warning]") {
        Some(CalloutKind::Warning)
    } else if t.starts_with("[!CAUTION]") || t.starts_with("[!caution]") {
        Some(CalloutKind::Caution)
    } else {
        None
    }
}

/// Returns `true` when an image `src` is already a network URL or inline data URI.
pub fn is_direct_image_uri(src: &str) -> bool {
    let s = src.trim().to_ascii_lowercase();
    s.starts_with("http://") || s.starts_with("https://") || s.starts_with("data:")
}

/// Resolves a relative image path against the Markdown file's parent directory.
pub fn resolve_local_image_path(doc_path: Option<&str>, raw_src: &str) -> Option<PathBuf> {
    let src = raw_src.trim();
    if src.is_empty() || is_direct_image_uri(src) {
        return None;
    }
    let clean = src
        .strip_prefix("file:///")
        .or_else(|| src.strip_prefix("file://"))
        .unwrap_or(src);
    let candidate = Path::new(clean);
    if candidate.is_absolute() {
        return Some(candidate.to_path_buf());
    }
    let base_dir = Path::new(doc_path?).parent()?;
    Some(base_dir.join(candidate))
}

/// MIME type lookup for embedded data-URI local image loading.
pub fn mime_for_image_ext(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        "svg" => Some("image/svg+xml"),
        "ico" => Some("image/x-icon"),
        _ => None,
    }
}

/// Standard base64 encoder (RFC 4648, zero external crate needed) for data-URI image previews.
pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_markdown_extensions() {
        assert!(is_markdown_path("README.md"));
        assert!(is_markdown_path("/docs/guide.MARKDOWN"));
        assert!(is_markdown_path("page.mdx"));
        assert!(!is_markdown_path("main.rs"));
    }

    #[test]
    fn detects_frontmatter_and_raw_html_outside_code_fences() {
        assert_eq!(
            force_source_reason("---\ntitle: Hello\n---\n# Body", false),
            Some("md.fallback.frontmatter")
        );
        assert_eq!(
            force_source_reason("<div>raw</div>", false),
            Some("md.fallback.html")
        );
        assert_eq!(
            force_source_reason("```html\n<div>safe inside fence</div>\n```", false),
            None
        );
        assert_eq!(
            force_source_reason("# Plain heading", true),
            Some("md.fallback.truncated")
        );
        assert_eq!(force_source_reason("# Normal\n\n- [x] task", false), None);
    }

    #[test]
    fn parses_gfm_callouts() {
        assert_eq!(parse_callout_kind("[!NOTE]\nDetails"), Some(CalloutKind::Note));
        assert_eq!(parse_callout_kind("[!WARNING] Watch out"), Some(CalloutKind::Warning));
        assert_eq!(parse_callout_kind("[!tip]"), Some(CalloutKind::Tip));
        assert_eq!(parse_callout_kind("Plain quote"), None);
    }

    #[test]
    fn resolves_relative_local_images_and_encodes_base64() {
        assert!(is_direct_image_uri("https://example.com/a.png"));
        assert!(is_direct_image_uri("data:image/png;base64,AAAA"));
        assert_eq!(
            resolve_local_image_path(Some("C:\\repo\\docs\\guide.md"), "./img/a.png"),
            Some(PathBuf::from("C:\\repo\\docs").join("./img/a.png"))
        );
        assert_eq!(base64_encode(b"Man"), "TWFu");
        assert_eq!(base64_encode(b"Ma"), "TWE=");
        assert_eq!(base64_encode(b"M"), "TQ==");
    }

    #[test]
    fn extracts_markdown_headings_for_outline() {
        let md = "---\ntitle: x\n---\n# Top\n\n## **Bold** `code` [link](http://x)\n\n```sh\n# not a heading\n```\n\nSetext One\n==========\n\n### Three ###\n\nSub\n---\n\n#tag not heading\n";
        let hs = extract_headings(md);
        let got: Vec<(u8, &str, usize)> = hs
            .iter()
            .map(|h| (h.level, h.title.as_str(), h.line))
            .collect();
        assert_eq!(
            got,
            vec![
                (1, "Top", 4),
                (2, "Bold code link", 6),
                (1, "Setext One", 12),
                (3, "Three", 15),
                (2, "Sub", 17),
            ]
        );
    }
}
