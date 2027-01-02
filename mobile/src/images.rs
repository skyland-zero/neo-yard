//! Pure image path extraction, base64 helpers, formatting, and Android
//! clipboard image reader for Chat inline thumbnails and uploads.

pub const MAX_CHAT_IMAGE_THUMB_EDGE: u32 = 480;
pub const MAX_CHAT_IMAGE_FULL_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_UPLOAD_IMAGE_BYTES: usize = 20 * 1024 * 1024;
pub const MAX_PENDING_UPLOADS: usize = 4;
pub const MAX_IMAGES_PER_ROW: usize = 4;

/// Whether `raw` ends with a supported raster/vector image extension
/// (ignoring query strings, fragments, and surrounding quotes).
pub fn is_image_path(raw: &str) -> bool {
    let trimmed = raw
        .trim()
        .trim_matches(|c| matches!(c, '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';'));
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("data:") {
        return false;
    }
    let clean = lower
        .split(['?', '#'])
        .next()
        .unwrap_or(&lower)
        .trim_end_matches('.');
    matches!(
        clean.rsplit_once('.').map(|(_, ext)| ext),
        Some("png" | "jpg" | "jpeg" | "webp" | "gif" | "svg")
    )
}

pub fn image_filename(path: &str) -> String {
    path.trim()
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("image")
        .to_owned()
}

pub fn format_bytes_short(bytes: u64) -> String {
    if bytes == 0 {
        return String::new();
    }
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub fn format_image_meta(orig_w: u32, orig_h: u32, size_bytes: u64) -> String {
    let sz = format_bytes_short(size_bytes);
    match (orig_w > 0 && orig_h > 0, !sz.is_empty()) {
        (true, true) => format!("{orig_w}×{orig_h} · {sz}"),
        (true, false) => format!("{orig_w}×{orig_h}"),
        (false, true) => sz,
        (false, false) => String::new(),
    }
}

/// Compute a stable thumbnail card size `(width, height)` inside `max_w` × `[72, max_h]`
/// preserving aspect ratio whenever dimensions are known.
pub fn thumbnail_display_size(
    orig_w: u32,
    orig_h: u32,
    max_w: f32,
    max_h: f32,
) -> (f32, f32) {
    if orig_w == 0 || orig_h == 0 {
        return (max_w.min(200.0), 124.0);
    }
    let ratio = orig_w as f32 / orig_h as f32;
    let mut w = max_w;
    let mut h = w / ratio;
    if h > max_h {
        h = max_h;
        w = h * ratio;
    }
    if h < 72.0 {
        h = 72.0;
        w = (h * ratio).min(max_w);
    }
    if w < 72.0 {
        w = 72.0;
    }
    (w.round(), h.round())
}

pub fn build_data_uri(mime: &str, base64: &str) -> String {
    format!("data:{mime};base64,{base64}")
}

/// RFC 4648 standard Base64 encoder (zero extra crate dependencies).
pub fn encode_base64_standard(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn ext_for_mime(mime: &str) -> &'static str {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/svg+xml" => "svg",
        _ => "png",
    }
}

fn clean_candidate_path(raw: &str) -> Option<String> {
    let s = raw
        .trim()
        .trim_matches(|c| matches!(c, '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';'));
    let s = s.strip_prefix("file://").unwrap_or(s);
    if !is_image_path(s) {
        return None;
    }
    // Require an absolute path (POSIX `/` or Windows `X:\` / `X:/`) or explicit relative `./`
    let is_abs_posix = s.starts_with('/');
    let is_abs_win = s.len() >= 3
        && s.as_bytes()[0].is_ascii_alphabetic()
        && s.as_bytes()[1] == b':'
        && matches!(s.as_bytes()[2], b'\\' | b'/');
    let is_rel_dot = s.starts_with("./") || s.starts_with("../");
    if is_abs_posix || is_abs_win || is_rel_dot {
        Some(s.to_owned())
    } else {
        None
    }
}

fn push_unique_image(out: &mut Vec<String>, candidate: String) {
    if out.len() >= MAX_IMAGES_PER_ROW {
        return;
    }
    if !out.iter().any(|existing| existing == &candidate) {
        out.push(candidate);
    }
}

/// Extract local/remote image paths from Markdown `![alt](path)` syntax.
pub fn extract_image_paths_from_markdown(md: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = md;
    while let Some(idx) = rest.find("![") {
        let after_bang = &rest[idx + 2..];
        let Some(close_alt) = after_bang.find("](") else {
            break;
        };
        let after_open = &after_bang[close_alt + 2..];
        let Some(close_paren) = after_open.find(')') else {
            break;
        };
        let target = after_open[..close_paren].trim();
        let path_part = target
            .split_once(" \"")
            .map(|(p, _)| p)
            .unwrap_or(target)
            .trim();
        if let Some(clean) = clean_candidate_path(path_part) {
            push_unique_image(&mut out, clean);
        }
        rest = &after_open[close_paren + 1..];
        if out.len() >= MAX_IMAGES_PER_ROW {
            break;
        }
    }
    out
}

/// Scan free text (tool summary/output or user message) for image file paths.
pub fn extract_image_paths_from_text(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for path in extract_image_paths_from_markdown(text) {
        push_unique_image(&mut out, path);
    }
    // Check quoted segments first so paths containing spaces survive intact.
    for quote in ['"', '\'', '`'] {
        let parts: Vec<&str> = text.split(quote).collect();
        for (i, part) in parts.iter().enumerate() {
            if i % 2 == 1
                && let Some(clean) = clean_candidate_path(part)
            {
                push_unique_image(&mut out, clean);
            }
        }
    }
    // Check whitespace-delimited tokens.
    for token in text.split_whitespace() {
        if let Some(clean) = clean_candidate_path(token) {
            push_unique_image(&mut out, clean);
        }
        if out.len() >= MAX_IMAGES_PER_ROW {
            break;
        }
    }
    out
}

/// Collect image paths referenced by a normalized chat tool call.
pub fn extract_image_paths_from_tool(
    file_id: Option<&str>,
    summary: &str,
    output: Option<&str>,
) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(fid) = file_id
        && is_image_path(fid)
    {
        push_unique_image(&mut out, fid.trim().to_owned());
    }
    for path in extract_image_paths_from_text(summary) {
        push_unique_image(&mut out, path);
    }
    if let Some(out_text) = output {
        for path in extract_image_paths_from_text(out_text) {
            push_unique_image(&mut out, path);
        }
    }
    out
}

/// Format a prompt text accompanied by uploaded remote image paths so all CLIs
/// (`agy`, `claude`, `codex`, `pi`, `opencode`) can read them directly.
pub fn append_uploaded_images_to_prompt(prompt: &str, remote_paths: &[String]) -> String {
    let trimmed = prompt.trim();
    if remote_paths.is_empty() {
        return trimmed.to_owned();
    }
    let mut out = String::new();
    if !trimmed.is_empty() {
        out.push_str(trimmed);
        out.push_str("\n\n");
    }
    out.push_str("[Attached images]\n");
    for p in remote_paths {
        out.push_str("- ");
        out.push_str(p);
        out.push('\n');
    }
    out.trim_end().to_owned()
}

/// Read an image URI from the Android clipboard via `ClipboardManager` +
/// `ContentResolver` (since NSH v0.12.0's `clipboard_image()` returns `None`
/// on Android). Returns `Ok(Some((filename, mime, bytes)))`, `Ok(None)` if
/// the clipboard has no image, or `Err(...)` on read/size failure.
#[cfg(target_os = "android")]
pub fn read_android_clipboard_image() -> Result<Option<(String, String, Vec<u8>)>, String> {
    use jni::objects::{JObject, JString, JValue};
    use jni::{JNIEnv, JavaVM};
    use std::time::{SystemTime, UNIX_EPOCH};

    let ctx = ndk_context::android_context();
    let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) }
        .map_err(|e| format!("failed to attach JavaVM: {e}"))?;
    let mut env = vm
        .attach_current_thread()
        .map_err(|e| format!("failed to attach JNI thread: {e}"))?;
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };

    let service_name = env
        .new_string("clipboard")
        .map_err(|e| format!("new_string failed: {e}"))?;
    let cm = env
        .call_method(
            &activity,
            "getSystemService",
            "(Ljava/lang/String;)Ljava/lang/Object;",
            &[JValue::Object(&service_name)],
        )
        .map_err(|e| format!("getSystemService failed: {e}"))?
        .l()
        .map_err(|e| format!("clipboard manager cast failed: {e}"))?;
    if cm.is_null() {
        return Ok(None);
    }

    let has_clip = env
        .call_method(&cm, "hasPrimaryClip", "()Z", &[])
        .map_err(|e| format!("hasPrimaryClip failed: {e}"))?
        .z()
        .unwrap_or(false);
    if !has_clip {
        return Ok(None);
    }

    let clip = env
        .call_method(
            &cm,
            "getPrimaryClip",
            "()Landroid/content/ClipData;",
            &[],
        )
        .map_err(|e| format!("getPrimaryClip failed: {e}"))?
        .l()
        .map_err(|e| format!("ClipData cast failed: {e}"))?;
    if clip.is_null() {
        return Ok(None);
    }
    let count = env
        .call_method(&clip, "getItemCount", "()I", &[])
        .map_err(|e| format!("getItemCount failed: {e}"))?
        .i()
        .unwrap_or(0);
    if count <= 0 {
        return Ok(None);
    }

    let item = env
        .call_method(
            &clip,
            "getItemAt",
            "(I)Landroid/content/ClipData$Item;",
            &[JValue::Int(0)],
        )
        .map_err(|e| format!("getItemAt failed: {e}"))?
        .l()
        .map_err(|e| format!("ClipData.Item cast failed: {e}"))?;
    if item.is_null() {
        return Ok(None);
    }

    let uri = env
        .call_method(&item, "getUri", "()Landroid/net/Uri;", &[])
        .map_err(|e| format!("getUri failed: {e}"))?
        .l()
        .map_err(|e| format!("Uri cast failed: {e}"))?;
    if uri.is_null() {
        return Ok(None);
    }

    let resolver = env
        .call_method(
            &activity,
            "getContentResolver",
            "()Landroid/content/ContentResolver;",
            &[],
        )
        .map_err(|e| format!("getContentResolver failed: {e}"))?
        .l()
        .map_err(|e| format!("ContentResolver cast failed: {e}"))?;
    if resolver.is_null() {
        return Err("ContentResolver unavailable".to_owned());
    }

    let mime_obj = match env.call_method(
        &resolver,
        "getType",
        "(Landroid/net/Uri;)Ljava/lang/String;",
        &[JValue::Object(&uri)],
    ) {
        Ok(v) => v.l().ok().filter(|o| !o.is_null()),
        Err(_) => None,
    };
    let mime = if let Some(obj) = mime_obj {
        let jstr = JString::from(obj);
        env.get_string(&jstr)
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        String::new()
    };
    if !mime.is_empty() && !mime.to_ascii_lowercase().starts_with("image/") {
        return Ok(None);
    }
    let resolved_mime = if mime.is_empty() {
        "image/png".to_owned()
    } else {
        mime
    };

    let stream = env
        .call_method(
            &resolver,
            "openInputStream",
            "(Landroid/net/Uri;)Ljava/io/InputStream;",
            &[JValue::Object(&uri)],
        )
        .map_err(|e| format!("openInputStream failed: {e}"))?
        .l()
        .map_err(|e| format!("InputStream cast failed: {e}"))?;
    if stream.is_null() {
        return Ok(None);
    }

    let read_res = (|env: &mut JNIEnv<'_>| -> Result<Vec<u8>, String> {
        let buf_len = 16 * 1024;
        let jbuf = env
            .new_byte_array(buf_len)
            .map_err(|e| format!("new_byte_array failed: {e}"))?;
        let mut out = Vec::new();
        loop {
            let n = env
                .call_method(&stream, "read", "([B)I", &[JValue::Object(&jbuf)])
                .map_err(|e| format!("InputStream.read failed: {e}"))?
                .i()
                .map_err(|e| format!("read count cast failed: {e}"))?;
            if n <= 0 {
                break;
            }
            if out.len().saturating_add(n as usize) > MAX_UPLOAD_IMAGE_BYTES {
                return Err("image exceeds 20 MB limit".to_owned());
            }
            let mut chunk = vec![0i8; n as usize];
            env.get_byte_array_region(&jbuf, 0, &mut chunk)
                .map_err(|e| format!("get_byte_array_region failed: {e}"))?;
            out.extend(chunk.into_iter().map(|b| b as u8));
        }
        Ok(out)
    })(&mut env);
    let _ = env.call_method(&stream, "close", "()V", &[]);

    let bytes = read_res?;
    if bytes.is_empty() {
        return Ok(None);
    }
    let ext = ext_for_mime(&resolved_mime);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    Ok(Some((format!("clipboard-{ts}.{ext}"), resolved_mime, bytes)))
}

#[cfg(not(target_os = "android"))]
pub fn read_android_clipboard_image() -> Result<Option<(String, String, Vec<u8>)>, String> {
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_path_detection_and_extraction_cover_cli_outputs() {
        assert!(is_image_path("/home/dev/out/shot.png"));
        assert!(is_image_path("D:\\repo\\preview.WEBP"));
        assert!(is_image_path("assets/logo.svg?v=1"));
        assert!(!is_image_path("https://example.com/a.png"));
        assert!(!is_image_path("src/main.rs"));

        let from_tool = extract_image_paths_from_tool(
            Some("/tmp/gen/hero.png"),
            "Generated /tmp/gen/hero.png",
            Some("Saved image to \"/home/user/my shots/final.jpg\"\nIgnore https://x.com/i.png"),
        );
        assert_eq!(
            from_tool,
            vec![
                "/tmp/gen/hero.png".to_owned(),
                "/home/user/my shots/final.jpg".to_owned(),
            ]
        );

        let from_md = extract_image_paths_from_markdown(
            "Here is the render:\n![preview](/tmp/render.webp \"title\")\n![web](https://a.com/b.png)",
        );
        assert_eq!(from_md, vec!["/tmp/render.webp".to_owned()]);
    }

    #[test]
    fn thumbnail_sizing_and_prompt_attachment_formatting() {
        assert_eq!(thumbnail_display_size(1200, 600, 220.0, 220.0), (220.0, 110.0));
        assert_eq!(thumbnail_display_size(600, 1800, 220.0, 220.0), (73.0, 220.0));
        assert_eq!(thumbnail_display_size(0, 0, 220.0, 220.0), (200.0, 124.0));
        assert_eq!(format_image_meta(1920, 1080, 2_097_152), "1920×1080 · 2.0 MB");

        assert_eq!(encode_base64_standard(b"hi!"), "aGkh");
        assert_eq!(
            append_uploaded_images_to_prompt("看看这个报错", &["/tmp/a.png".to_owned()]),
            "看看这个报错\n\n[Attached images]\n- /tmp/a.png"
        );
        assert_eq!(
            append_uploaded_images_to_prompt("  ", &["/tmp/a.png".to_owned()]),
            "[Attached images]\n- /tmp/a.png"
        );
    }
}
