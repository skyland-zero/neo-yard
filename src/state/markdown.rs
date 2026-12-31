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
}
