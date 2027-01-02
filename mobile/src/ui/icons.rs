//! Embedded Lucide-style SVG icons mirroring desktop `src/ui/icons.rs`.
//!
//! Each glyph is rasterized once per `(IconName, stroke_width)` in white and
//! tinted dynamically via `tint_color(...)` (zero re-rasterization on theme or
//! selection changes, full alpha preservation for dark-mode secondary tones).

use std::cell::RefCell;
use std::collections::HashMap;

use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconName {
    Sidebar,
    Inbox,
    Terminal,
    Code,
    Server,
    Refresh,
    Settings,
    Plus,
    Close,
    ChevronLeft,
    ChevronRight,
    ChevronDown,
    ArrowUp,
    Pin,
    Alert,
    Check,
    More,
    Sparkles,
    Command,
    Gauge,
    Stop,
    Trash,
    Pencil,
    Folder,
    Search,
    Chat,
    Download,
    Shield,
    Image,
    Clipboard,
}

fn svg_path(name: IconName) -> &'static str {
    match name {
        // Paths copied verbatim from desktop `src/ui/icons.rs`.
        IconName::Sidebar => r#"<rect width="18" height="18" x="3" y="3" rx="3"/><path d="M9 3v18"/>"#,
        IconName::Terminal => r#"<path d="m4 17 6-6-6-6"/><path d="M12 19h8"/>"#,
        IconName::Code => r#"<path d="m16 18 6-6-6-6"/><path d="m8 6-6 6 6 6"/>"#,
        IconName::Server => r#"<rect width="20" height="8" x="2" y="3" rx="2"/><rect width="20" height="8" x="2" y="13" rx="2"/><path d="M6 7h.01"/><path d="M6 17h.01"/>"#,
        IconName::Refresh => r#"<path d="M21 12a9 9 0 0 0-9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/><path d="M3 12a9 9 0 0 0 9 9 9.75 9.75 0 0 0 6.74-2.74L21 16"/><path d="M16 16h5v5"/>"#,
        IconName::Settings => r#"<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.6.85 1 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1Z"/>"#,
        IconName::Plus => r#"<path d="M5 12h14"/><path d="M12 5v14"/>"#,
        IconName::Close => r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#,
        IconName::ChevronRight => r#"<path d="m9 18 6-6-6-6"/>"#,
        IconName::ChevronDown => r#"<path d="m6 9 6 6 6-6"/>"#,
        IconName::Pin => r#"<path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>"#,
        IconName::Alert => r#"<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3Z"/><path d="M12 9v4"/><path d="M12 17h.01"/>"#,
        IconName::Check => r#"<path d="M20 6 9 17l-5-5"/>"#,
        IconName::More => r#"<circle cx="12" cy="12" r="1.2"/><circle cx="19" cy="12" r="1.2"/><circle cx="5" cy="12" r="1.2"/>"#,
        IconName::Sparkles => r#"<path d="M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9L12 3Z"/>"#,
        IconName::Command => r#"<path d="M15 6v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3V6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3"/>"#,
        IconName::Trash => r#"<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/>"#,
        // Mobile-specific Lucide 24x24 glyphs in matching stroke style.
        IconName::Inbox => r#"<polyline points="22 12 16 12 14 15 10 15 8 12 2 12"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/>"#,
        IconName::ArrowUp => r#"<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>"#,
        IconName::ChevronLeft => r#"<path d="m15 18-6-6 6-6"/>"#,
        IconName::Gauge => r#"<path d="m12 14 4-4"/><path d="M3.34 19a10 10 0 1 1 17.32 0"/>"#,
        IconName::Stop => r#"<rect x="6" y="6" width="12" height="12" rx="2.5"/>"#,
        IconName::Folder => r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#,
        IconName::Pencil => r#"<path d="M17 3a2.85 2.83 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5Z"/><path d="m15 5 4 4"/>"#,
        IconName::Search => r#"<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>"#,
        IconName::Chat => r#"<path d="M7.9 20A9 9 0 1 0 4 16.1L2 22Z"/>"#,
        IconName::Download => r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" x2="12" y1="15" y2="3"/>"#,
        IconName::Shield => r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/>"#,
        IconName::Image => r#"<rect width="18" height="18" x="3" y="3" rx="2" ry="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/>"#,
        IconName::Clipboard => r#"<rect width="8" height="4" x="8" y="2" rx="1" ry="1"/><path d="M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2"/>"#,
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

fn svg_markup(name: IconName, stroke_width: f32) -> String {
    let body = svg_path(name);
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#FFFFFF" stroke-width="{stroke_width}" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"##
    )
}

pub fn icon_src(name: IconName, stroke_width: f32) -> ImageSrc {
    thread_local! {
        static CACHE: RefCell<HashMap<(IconName, u32), ImageSrc>> =
            RefCell::new(HashMap::new());
    }
    let key = (name, stroke_width.to_bits());
    CACHE.with(|cache| {
        if let Some(hit) = cache.borrow().get(&key) {
            return hit.clone();
        }
        let src = ImageSrc::svg_markup(&svg_markup(name, stroke_width));
        cache.borrow_mut().insert(key, src.clone());
        src
    })
}

pub fn icon(name: IconName, size: f32, color: impl Fn() -> Hsla + 'static) -> View {
    icon_sw(name, size, stroke_for(size), color)
}

pub fn icon_sw(
    name: IconName,
    size: f32,
    sw: f32,
    color: impl Fn() -> Hsla + 'static,
) -> View {
    view()
        .w(px(size))
        .h(px(size))
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .pointer_events(PointerEvents::None)
        .child(
            image(icon_src(name, sw))
                .w(px(size))
                .h(px(size))
                .tint_color(move || AdaptiveColor::from(color())),
        )
}

pub fn icon_dyn(
    name: impl Fn() -> IconName + 'static,
    size: f32,
    color: impl Fn() -> Hsla + 'static,
) -> View {
    let sw = stroke_for(size);
    view()
        .w(px(size))
        .h(px(size))
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .pointer_events(PointerEvents::None)
        .child(
            image(move || icon_src(name(), sw))
                .w(px(size))
                .h(px(size))
                .tint_color(move || AdaptiveColor::from(color())),
        )
}

pub fn icon_static(name: IconName, size: f32, color: Hsla) -> View {
    icon_static_sw(name, size, stroke_for(size), color)
}

pub fn icon_static_sw(name: IconName, size: f32, sw: f32, color: Hsla) -> View {
    view()
        .w(px(size))
        .h(px(size))
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .pointer_events(PointerEvents::None)
        .child(
            image(icon_src(name, sw))
                .w(px(size))
                .h(px(size))
                .tint_color(AdaptiveColor::from(color)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_ICONS: [IconName; 27] = [
        IconName::Sidebar,
        IconName::Inbox,
        IconName::Terminal,
        IconName::Code,
        IconName::Server,
        IconName::Refresh,
        IconName::Settings,
        IconName::Plus,
        IconName::Close,
        IconName::ChevronLeft,
        IconName::ChevronRight,
        IconName::ChevronDown,
        IconName::ArrowUp,
        IconName::Pin,
        IconName::Alert,
        IconName::Check,
        IconName::More,
        IconName::Sparkles,
        IconName::Command,
        IconName::Gauge,
        IconName::Trash,
        IconName::Pencil,
        IconName::Folder,
        IconName::Search,
        IconName::Chat,
        IconName::Image,
        IconName::Clipboard,
    ];

    #[test]
    fn all_icons_produce_valid_svg_data_uris() {
        for name in ALL_ICONS {
            let xml = svg_markup(name, stroke_for(18.0));
            assert!(xml.starts_with(r#"<svg xmlns="http://www.w3.org/2000/svg""#));
            assert!(xml.ends_with("</svg>"));
            assert!(xml.contains(r##"stroke="#FFFFFF""##));
            assert!(!icon_src(name, stroke_for(18.0)).is_empty());
        }
    }

    #[test]
    fn stroke_scales_like_desktop() {
        assert_eq!(stroke_for(12.0), 2.2);
        assert_eq!(stroke_for(14.0), 1.95);
        assert_eq!(stroke_for(18.0), 1.75);
    }
}
