//! Pure helpers for standalone image preview, SVG Preview/Source mode, and image Git Diff.

/// View mode for SVG tabs (`Preview` = rendered vector image, `Source` = editable XML).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageMode {
    #[default]
    Preview,
    Source,
}

/// Comparison layout for image Git diffs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageDiffMode {
    #[default]
    SideBySide,
    Swipe,
    Toggle,
}

/// Backdrop style behind transparent images.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageBgMode {
    #[default]
    Checker,
    Dark,
    Light,
}

/// Returns the borrowed file extension without the leading dot, zero heap allocation.
#[inline]
fn raw_ext(path_or_name: &str) -> Option<&str> {
    let base = path_or_name
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("");
    let (_, ext) = base.rsplit_once('.')?;
    if ext.is_empty() { None } else { Some(ext) }
}

/// Returns `true` for binary raster image extensions rendered via `read_file_bytes`.
#[inline]
pub fn is_raster_image_path(path_or_name: &str) -> bool {
    raw_ext(path_or_name).is_some_and(|ext| {
        [
            "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "avif", "tif", "tiff",
        ]
        .iter()
        .any(|c| ext.eq_ignore_ascii_case(c))
    })
}

/// Returns `true` for editable SVG vector image files.
#[inline]
pub fn is_svg_path(path_or_name: &str) -> bool {
    raw_ext(path_or_name).is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
}

/// Returns `true` for any supported image format (raster or SVG).
#[inline]
pub fn is_image_path(path_or_name: &str) -> bool {
    is_raster_image_path(path_or_name) || is_svg_path(path_or_name)
}

/// MIME type for standalone image data URIs.
pub fn mime_for_image_path(path_or_name: &str) -> Option<&'static str> {
    let ext = raw_ext(path_or_name)?;
    if ext.eq_ignore_ascii_case("png") {
        Some("image/png")
    } else if ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg") {
        Some("image/jpeg")
    } else if ext.eq_ignore_ascii_case("gif") {
        Some("image/gif")
    } else if ext.eq_ignore_ascii_case("webp") {
        Some("image/webp")
    } else if ext.eq_ignore_ascii_case("bmp") {
        Some("image/bmp")
    } else if ext.eq_ignore_ascii_case("ico") {
        Some("image/x-icon")
    } else if ext.eq_ignore_ascii_case("svg") {
        Some("image/svg+xml")
    } else if ext.eq_ignore_ascii_case("avif") {
        Some("image/avif")
    } else if ext.eq_ignore_ascii_case("tif") || ext.eq_ignore_ascii_case("tiff") {
        Some("image/tiff")
    } else {
        None
    }
}

/// Short uppercase display label for status bars and metadata pills.
pub fn image_format_label(path_or_name: &str) -> &'static str {
    let Some(ext) = raw_ext(path_or_name) else {
        return "IMG";
    };
    if ext.eq_ignore_ascii_case("png") {
        "PNG"
    } else if ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg") {
        "JPEG"
    } else if ext.eq_ignore_ascii_case("gif") {
        "GIF"
    } else if ext.eq_ignore_ascii_case("webp") {
        "WEBP"
    } else if ext.eq_ignore_ascii_case("bmp") {
        "BMP"
    } else if ext.eq_ignore_ascii_case("ico") {
        "ICO"
    } else if ext.eq_ignore_ascii_case("svg") {
        "SVG"
    } else if ext.eq_ignore_ascii_case("avif") {
        "AVIF"
    } else if ext.eq_ignore_ascii_case("tif") || ext.eq_ignore_ascii_case("tiff") {
        "TIFF"
    } else {
        "IMG"
    }
}

/// Build an inline `data:` URI from a MIME type and already-encoded standard base64 payload.
pub fn build_data_uri(mime: &str, base64_body: &str) -> String {
    format!("data:{mime};base64,{base64_body}")
}

/// Encode raw SVG XML text as an inline `data:image/svg+xml;base64,...` URI.
pub fn svg_data_uri(svg_text: &str) -> String {
    let encoded = yard_backend::encode_base64_standard(svg_text.as_bytes());
    build_data_uri("image/svg+xml", &encoded)
}

/// Format a byte count for human display (`842 B`, `42.3 KB`, `1.84 MB`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.2} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

/// Format size comparison for image diffs (`42.3 KB → 38.1 KB (-9.9%)`).
pub fn format_size_delta(old_size: u64, new_size: u64) -> String {
    let old_s = format_bytes(old_size);
    let new_s = format_bytes(new_size);
    if old_size == 0 {
        return format!("{old_s} → {new_s}");
    }
    let pct = ((new_size as f64 - old_size as f64) / old_size as f64) * 100.0;
    if pct.abs() < 0.05 {
        format!("{old_s} → {new_s} (0%)")
    } else {
        format!("{old_s} → {new_s} ({pct:+.1}%)")
    }
}

/// Clamp and step zoom factor within practical inspection bounds (`10%` to `1600%`).
pub fn step_zoom(current: f32, zoom_in: bool) -> f32 {
    const STOPS: &[f32] = &[
        0.1, 0.25, 0.33, 0.5, 0.67, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0,
    ];
    if zoom_in {
        STOPS
            .iter()
            .copied()
            .find(|&s| s > current + 0.01)
            .unwrap_or(16.0)
    } else {
        STOPS
            .iter()
            .rev()
            .copied()
            .find(|&s| s < current - 0.01)
            .unwrap_or(0.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_raster_and_svg_paths() {
        assert!(is_raster_image_path("assets/logo.PNG"));
        assert!(is_raster_image_path(r"C:\repo\shot.webp"));
        assert!(is_raster_image_path("icon.avif"));
        assert!(!is_raster_image_path("icon.svg"));
        assert!(is_svg_path("assets/mark.SVG"));
        assert!(is_image_path("assets/mark.svg"));
        assert!(is_image_path("assets/logo.png"));
        assert!(!is_image_path("src/main.rs"));
        assert!(!is_image_path("dir.png/README.md"));
        assert_eq!(mime_for_image_path("a.JPG"), Some("image/jpeg"));
        assert_eq!(mime_for_image_path("a.svg"), Some("image/svg+xml"));
        assert_eq!(image_format_label("a.tiff"), "TIFF");
    }

    #[test]
    fn formats_bytes_deltas_and_zoom_stops() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.00 MB");
        assert_eq!(format_size_delta(1000, 900), "1000 B → 900 B (-10.0%)");
        assert_eq!(format_size_delta(1024, 1024), "1.0 KB → 1.0 KB (0%)");
        assert!((step_zoom(1.0, true) - 1.25).abs() < 0.001);
        assert!((step_zoom(1.0, false) - 0.75).abs() < 0.001);
        assert!((step_zoom(16.0, true) - 16.0).abs() < 0.001);
        assert!((step_zoom(0.1, false) - 0.1).abs() < 0.001);
    }

    #[test]
    fn encodes_svg_data_uri() {
        let uri = svg_data_uri("<svg/>");
        assert!(uri.starts_with("data:image/svg+xml;base64,"));
        assert_eq!(uri, "data:image/svg+xml;base64,PHN2Zy8+");
    }
}
