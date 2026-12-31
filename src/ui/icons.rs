//! Embedded Lucide-style SVG icons rendered as data-URI images (matches `src/ui/icons.tsx` 1:1).

use std::cell::RefCell;
use std::collections::HashMap;

use nsh_core::prelude::*;

use crate::state::types::AppearanceMode;
use crate::ui::tokens::tok_hex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconName {
    Sidebar,
    Files,
    Grid,
    Agents,
    Ports,
    Search,
    Git,
    Terminal,
    Code,
    Diff,
    Plus,
    Close,
    Minus,
    Maximize,
    Restore,
    ChevronRight,
    ChevronDown,
    ChevronUp,
    Refresh,
    FilePlus,
    FolderPlus,
    Trash,
    Edit,
    Copy,
    Undo,
    Server,
    Laptop,
    Command,
    Settings,
    SplitH,
    SplitV,
    Alert,
    Check,
    Folder,
    FolderOpen,
    File,
    Outline,
    GitBranch,
    Filter,
    DockRight,
    Sparkles,
    Eye,
    ExternalLink,
    Pin,
    PinOff,
    Bell,
    More,
    Image,
    FileCode,
    FileJson,
    FileText,
    FileTable,
    FileArchive,
    FileBinary,
    FileMedia,
    FileGlobe,
    FilePdf,
    Table,
    Hex,
}

fn svg_path(name: IconName) -> &'static str {
    match name {
        IconName::Sidebar => r#"<rect width="18" height="18" x="3" y="3" rx="3"/><path d="M9 3v18"/>"#,
        IconName::DockRight => r#"<rect width="18" height="18" x="3" y="3" rx="3"/><path d="M15 3v18"/>"#,
        IconName::Files => r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#,
        IconName::Grid => r#"<rect width="7" height="7" x="3" y="3" rx="1.5"/><rect width="7" height="7" x="14" y="3" rx="1.5"/><rect width="7" height="7" x="3" y="14" rx="1.5"/><rect width="7" height="7" x="14" y="14" rx="1.5"/>"#,
        IconName::Folder => r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#,
        IconName::FolderOpen => r#"<path d="m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2"/>"#,
        IconName::File => r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/>"#,
        IconName::Agents => r#"<path d="M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9L12 3Z"/><path d="M19 16l.8 2.2L22 19l-2.2.8L19 22l-.8-2.2L16 19l2.2-.8L19 16Z"/>"#,
        IconName::Ports => r#"<path d="M8 3 4 7l4 4"/><path d="M4 7h16"/><path d="m16 21 4-4-4-4"/><path d="M20 17H4"/>"#,
        IconName::ExternalLink => r#"<path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>"#,
        IconName::Sparkles => r#"<path d="M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9L12 3Z"/>"#,
        IconName::Search => r#"<circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/>"#,
        IconName::Git => r#"<circle cx="18" cy="18" r="3"/><circle cx="6" cy="6" r="3"/><path d="M6 21V9a9 9 0 0 0 9 9"/>"#,
        IconName::GitBranch => r#"<circle cx="6" cy="6" r="3"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M6 9v6"/><path d="M18 9a9 9 0 0 1-9 9"/>"#,
        IconName::Terminal => r#"<path d="m4 17 6-6-6-6"/><path d="M12 19h8"/>"#,
        IconName::Code => r#"<path d="m16 18 6-6-6-6"/><path d="m8 6-6 6 6 6"/>"#,
        IconName::Diff => r#"<path d="M12 3v14"/><path d="M5 10h14"/><path d="M5 21h14"/>"#,
        IconName::Plus => r#"<path d="M5 12h14"/><path d="M12 5v14"/>"#,
        IconName::Close => r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#,
        IconName::Minus => r#"<path d="M5 12h14"/>"#,
        IconName::Maximize => r#"<rect width="14" height="14" x="5" y="5" rx="2"/>"#,
        IconName::Restore => r#"<rect width="11" height="11" x="5" y="8" rx="1.5"/><path d="M8 8V6.5A1.5 1.5 0 0 1 9.5 5H18a1.5 1.5 0 0 1 1.5 1.5V15a1.5 1.5 0 0 1-1.5 1.5H16"/>"#,
        IconName::ChevronRight => r#"<path d="m9 18 6-6-6-6"/>"#,
        IconName::ChevronDown => r#"<path d="m6 9 6 6 6-6"/>"#,
        IconName::ChevronUp => r#"<path d="m18 15-6-6-6 6"/>"#,
        IconName::Refresh => r#"<path d="M21 12a9 9 0 0 0-9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/><path d="M3 12a9 9 0 0 0 9 9 9.75 9.75 0 0 0 6.74-2.74L21 16"/><path d="M16 16h5v5"/>"#,
        IconName::FilePlus => r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M9 15h6"/><path d="M12 18v-6"/>"#,
        IconName::FolderPlus => r#"<path d="M12 10v6"/><path d="M9 13h6"/><path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#,
        IconName::Trash => r#"<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/>"#,
        IconName::Edit => r#"<path d="M17 3a2.85 2.83 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5Z"/>"#,
        IconName::Copy => r#"<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>"#,
        IconName::Undo => r#"<path d="M3 7v6h6"/><path d="M21 17a9 9 0 0 0-9-9 9 9 0 0 0-6 2.3L3 13"/>"#,
        IconName::Server => r#"<rect width="20" height="8" x="2" y="3" rx="2"/><rect width="20" height="8" x="2" y="13" rx="2"/><path d="M6 7h.01"/><path d="M6 17h.01"/>"#,
        IconName::Laptop => r#"<path d="M20 16V7a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v9m16 0H4m16 0 1.28 2.55a1 1 0 0 1-.9 1.45H3.62a1 1 0 0 1-.9-1.45L4 16"/>"#,
        IconName::Command => r#"<path d="M15 6v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3V6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3"/>"#,
        IconName::Settings => r#"<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.6.85 1 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1Z"/>"#,
        IconName::SplitH => r#"<rect width="18" height="14" x="3" y="5" rx="2.5"/><path d="M12 5v14"/>"#,
        IconName::SplitV => r#"<rect width="18" height="14" x="3" y="5" rx="2.5"/><path d="M3 12h18"/>"#,
        IconName::Alert => r#"<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3Z"/><path d="M12 9v4"/><path d="M12 17h.01"/>"#,
        IconName::Check => r#"<path d="M20 6 9 17l-5-5"/>"#,
        IconName::Outline => r#"<path d="M4 6h16"/><path d="M8 12h12"/><path d="M8 18h8"/>"#,
        IconName::Eye => r#"<path d="M2 12s3-7 10-7 10 7 10 7-3 7-10 7-10-7-10-7Z"/><circle cx="12" cy="12" r="3"/>"#,
        IconName::Filter => r#"<polygon points="22 3 2 3 10 12.46 10 19 14 21 14 12.46 22 3"/>"#,
        IconName::Pin => r#"<path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>"#,
        IconName::PinOff => r#"<path d="M12 17v5"/><path d="M15 9.34V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H7.89"/><path d="m2 2 20 20"/><path d="M9 9v1.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h11"/>"#,
        IconName::Bell => r#"<path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9"/><path d="M10.3 21a1.94 1.94 0 0 0 3.4 0"/>"#,
        IconName::More => r#"<circle cx="12" cy="12" r="1.2"/><circle cx="19" cy="12" r="1.2"/><circle cx="5" cy="12" r="1.2"/>"#,
        IconName::Image => r#"<rect width="18" height="18" x="3" y="3" rx="2" ry="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/>"#,
        IconName::FileCode => r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="m10 13-2 2 2 2"/><path d="m14 17 2-2-2-2"/>"#,
        IconName::FileJson => r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M10 12a1 1 0 0 0-1 1v1a1 1 0 0 1-1 1 1 1 0 0 1 1 1v1a1 1 0 0 0 1 1"/><path d="M14 18a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1 1 1 0 0 1-1-1v-1a1 1 0 0 0-1-1"/>"#,
        IconName::FileText => r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M10 9H8"/><path d="M16 13H8"/><path d="M16 17H8"/>"#,
        IconName::FileTable => r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M8 13h8"/><path d="M8 17h8"/><path d="M12 11v8"/>"#,
        IconName::FileArchive => r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M10 12h.01"/><path d="M10 15h.01"/><path d="M10 18h.01"/><path d="M12 12v6"/>"#,
        IconName::FileBinary => r#"<rect x="6" y="14" width="4" height="6" rx="1"/><rect x="14" y="4" width="4" height="6" rx="1"/><path d="M6 10V4"/><path d="M14 20v-6"/><path d="M18 14v6"/><path d="M10 4v6"/>"#,
        IconName::FileMedia => r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><polygon points="10 11 15 14 10 17 10 11"/>"#,
        IconName::FileGlobe => r#"<circle cx="12" cy="12" r="9"/><path d="M3 12h18"/><path d="M12 3a14 14 0 0 1 0 18"/><path d="M12 3a14 14 0 0 0 0 18"/>"#,
        IconName::FilePdf => r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M8 15v-2h2a1 1 0 0 1 0 2H8Z"/><path d="M13 13v4"/>"#,
        IconName::Table => r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M3 9h18"/><path d="M3 15h18"/><path d="M9 3v18"/>"#,
        IconName::Hex => r#"<path d="M21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16z"/>"#,
    }
}

fn stroke_for(size: f32) -> f32 {
    if size <= 12.0 {
        2.2
    } else if size <= 15.0 {
        1.95
    } else {
        1.75
    }
}

fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn icon_uri(name: IconName, stroke_hex: &str, stroke_width: f32) -> String {
    thread_local! {
        static CACHE: RefCell<HashMap<(IconName, String, u32), String>> =
            RefCell::new(HashMap::new());
    }
    let key = (name, stroke_hex.to_owned(), stroke_width.to_bits());
    CACHE.with(|cache| {
        if let Some(hit) = cache.borrow().get(&key) {
            return hit.clone();
        }
        let body = svg_path(name).replace("currentColor", stroke_hex);
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="{stroke_hex}" stroke-width="{stroke_width}" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"#
        );
        let uri = format!("data:image/svg+xml,{}", encode_uri_component(&svg));
        cache.borrow_mut().insert(key, uri.clone());
        uri
    })
}

pub fn icon(
    name: IconName,
    size: f32,
    appearance: Memo<AppearanceMode>,
    tone: &'static str,
) -> impl IntoElement {
    icon_sw(name, size, appearance, tone, stroke_for(size))
}

pub fn icon_sw(
    name: IconName,
    size: f32,
    appearance: Memo<AppearanceMode>,
    tone: &'static str,
    sw: f32,
) -> impl IntoElement {
    view()
        .w(px(size))
        .h(px(size))
        .items_center()
        .justify_center()
        .pointer_events(PointerEvents::None)
        .child(
            image(move || icon_uri(name, &tok_hex(appearance.get(), tone), sw))
                .w(px(size))
                .h(px(size)),
        )
}

pub fn icon_color(name: IconName, size: f32, stroke_hex: &'static str) -> impl IntoElement {
    let sw = stroke_for(size);
    view()
        .w(px(size))
        .h(px(size))
        .items_center()
        .justify_center()
        .pointer_events(PointerEvents::None)
        .child(image(icon_uri(name, stroke_hex, sw)).w(px(size)).h(px(size)))
}

/// Resolves the icon and subtle semantic theme token for a file name or path.
pub fn file_icon_for_path(path_or_name: &str) -> (IconName, &'static str) {
    use crate::state::file_types::{FileIconCategory, file_icon_category};
    match file_icon_category(path_or_name) {
        FileIconCategory::Rust => (IconName::FileCode, "status-blocked"),
        FileIconCategory::Code => (IconName::FileCode, "primary"),
        FileIconCategory::Config => (IconName::FileJson, "fg-secondary"),
        FileIconCategory::Markdown => (IconName::FileText, "primary"),
        FileIconCategory::Image => (IconName::Image, "status-done"),
        FileIconCategory::Table => (IconName::FileTable, "git-add"),
        FileIconCategory::Web => (IconName::FileGlobe, "primary"),
        FileIconCategory::Pdf => (IconName::FilePdf, "git-del"),
        FileIconCategory::Archive => (IconName::FileArchive, "status-blocked"),
        FileIconCategory::Media => (IconName::FileMedia, "status-done"),
        FileIconCategory::Binary => (IconName::FileBinary, "fg-muted"),
        FileIconCategory::Text => (IconName::File, "fg-muted"),
    }
}
