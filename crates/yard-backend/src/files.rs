//! Lossless file reading/saving (EOL + encoding + BOM) and Git status/diff helpers
//! shared by `LocalBackend` and remote `yard-agent`.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

fn silent_cmd(program: &str) -> Command {
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut cmd = Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

use encoding_rs::{BIG5, EUC_KR, Encoding, GB18030, GBK, SHIFT_JIS, UTF_16BE, UTF_16LE, WINDOWS_1252};
use yard_core::{
    FileBytesMeta, FileChunkMeta, FileContentMeta, GitBinaryDiff, GitChange, GitFileDiff,
    GitStatusInfo, ImageThumbnailMeta, SaveFileResult, UploadedFileMeta,
};

/// Maximum text file size loaded for full editing / diffing (8 MiB).
pub const MAX_EDIT_BYTES: u64 = 8 * 1024 * 1024;
/// Maximum binary image / PDF payload transferred for inline preview or image diff (32 MiB).
pub const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum binary upload payload accepted by `write_uploaded_file` (20 MiB).
pub const MAX_UPLOAD_BYTES: u64 = 20 * 1024 * 1024;
/// Maximum decoded image dimension accepted by `read_image_thumbnail` (bomb guard).
const MAX_THUMB_SOURCE_DIM: u32 = 8192;
/// Maximum decoder allocation allowed by `read_image_thumbnail` (64 MiB).
const MAX_THUMB_DECODE_ALLOC: u64 = 64 * 1024 * 1024;
/// Maximum byte length returned by a single `read_file_chunk` call (512 KiB).
pub const MAX_CHUNK_BYTES: u64 = 512 * 1024;

#[derive(Debug)]
enum DecodeError {
    Binary,
}

/// Detect dominant line ending and normalize `\r\n` / `\r` to `\n`.
pub fn normalize_eol(text: &str) -> (String, &'static str) {
    let bytes = text.as_bytes();
    let mut crlf = 0usize;
    let mut lf = 0usize;
    let mut cr = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    crlf += 1;
                    i += 2;
                } else {
                    cr += 1;
                    i += 1;
                }
            }
            b'\n' => {
                lf += 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    let eol = if crlf > 0 && crlf >= lf && crlf >= cr {
        "CRLF"
    } else if cr > 0 && cr > lf {
        "CR"
    } else {
        "LF"
    };
    if crlf == 0 && cr == 0 {
        return (text.to_owned(), eol);
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    (out, eol)
}

/// Convert normalized `\n` text back to the requested EOL (`"CRLF"`, `"CR"`, or `"LF"`).
pub fn apply_eol(text: &str, eol: &str) -> String {
    let (normalized, _) = normalize_eol(text);
    match eol {
        "CRLF" => normalized.replace('\n', "\r\n"),
        "CR" => normalized.replace('\n', "\r"),
        _ => normalized,
    }
}

/// Decode raw file bytes as text (BOM, strict UTF-8, GBK, or Windows-1252), returning `None` for binary files.
pub fn decode_text_bytes(bytes: &[u8]) -> Option<(String, &'static str, bool)> {
    decode_bytes(bytes).ok()
}

/// Detect BOM-less UTF-16LE / UTF-16BE by checking null-byte lane asymmetry on sampled bytes.
fn detect_utf16_no_bom(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() < 4 || bytes.len() % 2 != 0 {
        return None;
    }
    let sample = &bytes[..bytes.len().min(4096)];
    let pairs = sample.len() / 2;
    if pairs < 2 {
        return None;
    }
    let mut even_zeros = 0usize;
    let mut odd_zeros = 0usize;
    for chunk in sample.chunks_exact(2) {
        if chunk[0] == 0 {
            even_zeros += 1;
        }
        if chunk[1] == 0 {
            odd_zeros += 1;
        }
    }
    // High zero-byte rate in one lane only strongly indicates UTF-16 text (not arbitrary binary).
    let odd_rate = odd_zeros as f32 / pairs as f32;
    let even_rate = even_zeros as f32 / pairs as f32;
    if odd_rate >= 0.55 && even_rate <= 0.05 {
        return Some("UTF-16LE");
    }
    if even_rate >= 0.55 && odd_rate <= 0.05 {
        return Some("UTF-16BE");
    }
    None
}

/// Heuristic naturalness score for valid multi-byte CJK encodings (higher is more likely).
fn score_decoded_text(bytes: &[u8], text: &str, enc_label: &str) -> i64 {
    let mut score = 0i64;
    let mut kana_count = 0i64;
    let mut hangul_count = 0i64;
    for ch in text.chars() {
        match ch {
            '\u{FFFD}' => score -= 1000,
            '\0'..='\x08' | '\x0B'..='\x0C' | '\x0E'..='\x1F' | '\x7F' => score -= 200,
            '\t' | '\n' | '\r' | ' '..='~' => score += 2,
            // Common CJK Unified Ideographs
            '\u{4E00}'..='\u{9FFF}' => score += 4,
            // Japanese Kana
            '\u{3040}'..='\u{30FF}' => {
                kana_count += 1;
                score += if enc_label == "Shift_JIS" { 7 } else { 1 };
            }
            // Korean Hangul Syllables / Jamo
            '\u{AC00}'..='\u{D7AF}' | '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}' => {
                hangul_count += 1;
                score += if enc_label == "EUC-KR" { 3 } else { 1 };
            }
            // CJK punctuation / fullwidth forms
            '\u{3000}'..='\u{303F}' | '\u{FF00}'..='\u{FFEF}' => score += 3,
            // Extended CJK / rare planes (GB18030 can map arbitrary 4-byte noise here)
            '\u{3400}'..='\u{4DBF}' | '\u{20000}'..='\u{3134F}' => score += 1,
            // Half-width katakana often appears accidentally when mis-decoding GBK as Shift_JIS
            '\u{0080}'..='\u{00FF}' => score -= 1,
            _ => {}
        }
    }
    // Bonus when all non-ASCII double-byte pairs fall inside the high-frequency GB2312 area
    // (0xA1..=0xF7, 0xA1..=0xFE), preventing short Simplified Chinese GBK text from colliding
    // with arbitrary Hangul syllables in EUC-KR.
    if enc_label == "GBK" || enc_label == "GB18030" {
        let mut i = 0usize;
        let mut gb2312_pairs = 0i64;
        let mut all_gb2312 = true;
        while i < bytes.len() {
            let b = bytes[i];
            if b < 0x80 {
                i += 1;
            } else if i + 1 < bytes.len()
                && (0xA1..=0xF7).contains(&b)
                && (0xA1..=0xFE).contains(&bytes[i + 1])
            {
                gb2312_pairs += 1;
                i += 2;
            } else {
                all_gb2312 = false;
                break;
            }
        }
        if all_gb2312 && gb2312_pairs > 0 {
            score += gb2312_pairs * 4;
        }
    }
    if enc_label == "Shift_JIS" && kana_count >= 2 {
        score += 12;
    }
    if enc_label == "EUC-KR" && hangul_count >= 2 {
        score += 2;
    }
    // Slight preference for widely used encodings on exact ties.
    match enc_label {
        "GBK" => score + 3,
        "GB18030" => score + 2,
        "Big5" => score + 1,
        "Shift_JIS" => score + 1,
        "EUC-KR" => score + 1,
        _ => score,
    }
}

fn decode_bytes(bytes: &[u8]) -> Result<(String, &'static str, bool), DecodeError> {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let body = &bytes[3..];
        let text = match std::str::from_utf8(body) {
            Ok(s) => s.to_owned(),
            Err(_) => String::from_utf8_lossy(body).into_owned(),
        };
        return Ok((text, "UTF-8", true));
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (cow, _) = UTF_16LE.decode_without_bom_handling(&bytes[2..]);
        return Ok((cow.into_owned(), "UTF-16LE", true));
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (cow, _) = UTF_16BE.decode_without_bom_handling(&bytes[2..]);
        return Ok((cow.into_owned(), "UTF-16BE", true));
    }
    if let Some(utf16_label) = detect_utf16_no_bom(bytes) {
        let (cow, _, had_errors) = if utf16_label == "UTF-16LE" {
            UTF_16LE.decode_without_bom_handling_and_without_replacement(bytes)
                .map(|c| (c, utf16_label, false))
                .unwrap_or_else(|| (std::borrow::Cow::Owned(String::new()), utf16_label, true))
        } else {
            UTF_16BE.decode_without_bom_handling_and_without_replacement(bytes)
                .map(|c| (c, utf16_label, false))
                .unwrap_or_else(|| (std::borrow::Cow::Owned(String::new()), utf16_label, true))
        };
        if !had_errors && !cow.contains('\0') {
            return Ok((cow.into_owned(), utf16_label, false));
        }
    }
    if bytes.iter().take(8192).any(|&b| b == 0) {
        return Err(DecodeError::Binary);
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Ok((s.to_owned(), "UTF-8", false));
    }
    let mut best: Option<(i64, String, &'static str)> = None;
    for (enc, label) in [
        (GBK, "GBK"),
        (GB18030, "GB18030"),
        (BIG5, "Big5"),
        (SHIFT_JIS, "Shift_JIS"),
        (EUC_KR, "EUC-KR"),
    ] {
        if let Some(cow) = enc.decode_without_bom_handling_and_without_replacement(bytes) {
            let s = score_decoded_text(bytes, &cow, label);
            if best.as_ref().is_none_or(|(bs, _, _)| s > *bs) {
                best = Some((s, cow.into_owned(), label));
            }
        }
    }
    if let Some((_, text, label)) = best {
        return Ok((text, label, false));
    }
    let (cow, _) = WINDOWS_1252.decode_without_bom_handling(bytes);
    Ok((cow.into_owned(), "windows-1252", false))
}

fn decode_bytes_forced(bytes: &[u8], encoding: &str) -> Result<(String, String, bool), String> {
    let label = encoding.trim().to_ascii_uppercase();
    let (stripped, bom) = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) && label.starts_with("UTF-8") {
        (&bytes[3..], true)
    } else if bytes.starts_with(&[0xFF, 0xFE]) && label.replace('-', "") == "UTF16LE" {
        (&bytes[2..], true)
    } else if bytes.starts_with(&[0xFE, 0xFF]) && label.replace('-', "") == "UTF16BE" {
        (&bytes[2..], true)
    } else {
        (bytes, false)
    };
    let canon = canonical_encoding(encoding);
    let upper = canon.to_ascii_uppercase();
    let text = match upper.as_str() {
        "UTF-8" => String::from_utf8_lossy(stripped).into_owned(),
        "UTF-16LE" => UTF_16LE.decode_without_bom_handling(stripped).0.into_owned(),
        "UTF-16BE" => UTF_16BE.decode_without_bom_handling(stripped).0.into_owned(),
        _ => {
            let Some(enc) = Encoding::for_label(canon.as_bytes()) else {
                return Err(format!("unsupported encoding `{encoding}`"));
            };
            enc.decode_without_bom_handling(stripped).0.into_owned()
        }
    };
    Ok((text, canon, bom || label == "UTF-8-BOM"))
}

fn encode_text(text: &str, encoding: &str, bom: bool) -> Result<Vec<u8>, String> {
    let label = encoding.trim().to_ascii_uppercase();
    match label.as_str() {
        "UTF-8" | "UTF8" | "" => {
            let mut out = Vec::with_capacity(text.len() + if bom { 3 } else { 0 });
            if bom {
                out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            }
            out.extend_from_slice(text.as_bytes());
            Ok(out)
        }
        "UTF-16LE" | "UTF16LE" => {
            let mut out = Vec::with_capacity(text.len() * 2 + if bom { 2 } else { 0 });
            if bom {
                out.extend_from_slice(&[0xFF, 0xFE]);
            }
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            Ok(out)
        }
        "UTF-16BE" | "UTF16BE" => {
            let mut out = Vec::with_capacity(text.len() * 2 + if bom { 2 } else { 0 });
            if bom {
                out.extend_from_slice(&[0xFE, 0xFF]);
            }
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_be_bytes());
            }
            Ok(out)
        }
        _ => {
            let Some(enc) = Encoding::for_label(encoding.trim().as_bytes()) else {
                return Err(format!("unsupported encoding `{encoding}`"));
            };
            let (cow, _, had_errors) = enc.encode(text);
            if had_errors {
                return Err(format!(
                    "content contains characters that cannot be encoded losslessly as {encoding}"
                ));
            }
            Ok(cow.into_owned())
        }
    }
}

fn canonical_eol(eol: &str) -> &'static str {
    match eol.trim().to_ascii_uppercase().as_str() {
        "CRLF" => "CRLF",
        "CR" => "CR",
        _ => "LF",
    }
}

fn canonical_encoding(encoding: &str) -> String {
    let trimmed = encoding.trim();
    if trimmed.is_empty() {
        return "UTF-8".to_owned();
    }
    match trimmed.to_ascii_uppercase().as_str() {
        "UTF8" | "UTF-8" | "UTF-8-BOM" => "UTF-8".to_owned(),
        "UTF16LE" | "UTF-16LE" => "UTF-16LE".to_owned(),
        "UTF16BE" | "UTF-16BE" => "UTF-16BE".to_owned(),
        "GBK" => "GBK".to_owned(),
        "GB18030" => "GB18030".to_owned(),
        "BIG5" => "Big5".to_owned(),
        "SHIFT_JIS" | "SHIFT-JIS" | "SJIS" => "Shift_JIS".to_owned(),
        "EUC-KR" | "EUCKR" => "EUC-KR".to_owned(),
        "ISO-8859-1" | "LATIN1" => "ISO-8859-1".to_owned(),
        "WINDOWS-1252" | "CP1252" => "windows-1252".to_owned(),
        _ => trimmed.to_owned(),
    }
}

fn read_capped(path: &Path, max_bytes: u64) -> Result<(Vec<u8>, bool, u64), String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("stat `{}` failed: {e}", path.display()))?;
    if meta.is_dir() {
        return Err(format!("`{}` is a directory", path.display()));
    }
    let size = meta.len();
    let f = std::fs::File::open(path)
        .map_err(|e| format!("open `{}` failed: {e}", path.display()))?;
    let mut buf = Vec::new();
    f.take(max_bytes + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("read `{}` failed: {e}", path.display()))?;
    let truncated = buf.len() as u64 > max_bytes;
    if truncated {
        buf.truncate(max_bytes as usize);
        if (buf.starts_with(&[0xFF, 0xFE]) || buf.starts_with(&[0xFE, 0xFF])) && buf.len() % 2 == 1 {
            buf.pop();
        }
    }
    Ok((buf, truncated, size))
}

/// Read a text file with detected EOL, encoding, BOM, and truncation metadata.
pub fn read_file_meta_local(path: &str) -> Result<FileContentMeta, String> {
    read_file_meta_with_encoding_local(path, None)
}

/// Read a text file using either automatic detection (`None`) or an explicit encoding override.
pub fn read_file_meta_with_encoding_local(
    path: &str,
    encoding_override: Option<&str>,
) -> Result<FileContentMeta, String> {
    let p = Path::new(path);
    let (buf, truncated, size) = read_capped(p, MAX_EDIT_BYTES)?;
    let (raw_text, encoding, bom) = match encoding_override.filter(|s| !s.trim().is_empty()) {
        Some(enc) => decode_bytes_forced(&buf, enc)?,
        None => {
            let (t, e, b) = decode_bytes(&buf)
                .map_err(|_| format!("`{path}` appears to be a binary file"))?;
            (t, e.to_owned(), b)
        }
    };
    let (content, eol) = normalize_eol(&raw_text);
    Ok(FileContentMeta {
        content,
        eol: eol.to_owned(),
        encoding,
        bom,
        truncated,
        size,
    })
}

/// Read a slice of raw bytes starting at `offset` (up to [`MAX_CHUNK_BYTES`]) for Hex / large-file paging.
pub fn read_file_chunk_local(path: &str, offset: u64, len: u64) -> Result<FileChunkMeta, String> {
    let p = Path::new(path);
    let meta = std::fs::metadata(p).map_err(|e| format!("stat `{path}` failed: {e}"))?;
    if meta.is_dir() {
        return Err(format!("`{path}` is a directory"));
    }
    let size = meta.len();
    let clamped_offset = offset.min(size);
    let cap = len.clamp(1, MAX_CHUNK_BYTES);
    let mut f = std::fs::File::open(p).map_err(|e| format!("open `{path}` failed: {e}"))?;
    f.seek(SeekFrom::Start(clamped_offset))
        .map_err(|e| format!("seek `{path}` failed: {e}"))?;
    let mut buf = Vec::with_capacity(cap.min(size.saturating_sub(clamped_offset)) as usize);
    f.take(cap)
        .read_to_end(&mut buf)
        .map_err(|e| format!("read `{path}` failed: {e}"))?;
    let end = clamped_offset + buf.len() as u64;
    Ok(FileChunkMeta {
        offset: clamped_offset,
        size,
        content_base64: crate::encode_base64_standard(&buf),
        eof: end >= size,
    })
}

/// Read raw file bytes (base64-encoded) up to `max_bytes` (clamped to [`MAX_IMAGE_BYTES`]).
/// Files larger than the cap return `truncated: true` with an empty payload so callers can
/// avoid transferring unusable partial binary images over SSH.
pub fn read_file_bytes_local(path: &str, max_bytes: u64) -> Result<FileBytesMeta, String> {
    let p = Path::new(path);
    let meta = std::fs::metadata(p).map_err(|e| format!("stat `{path}` failed: {e}"))?;
    if meta.is_dir() {
        return Err(format!("`{path}` is a directory"));
    }
    let cap = max_bytes.min(MAX_IMAGE_BYTES).max(1);
    let size = meta.len();
    if size > cap {
        return Ok(FileBytesMeta {
            content_base64: String::new(),
            size,
            truncated: true,
        });
    }
    let bytes = std::fs::read(p).map_err(|e| format!("read `{path}` failed: {e}"))?;
    let actual = bytes.len() as u64;
    if actual > cap {
        return Ok(FileBytesMeta {
            content_base64: String::new(),
            size: actual,
            truncated: true,
        });
    }
    Ok(FileBytesMeta {
        content_base64: crate::encode_base64_standard(&bytes),
        size: actual,
        truncated: false,
    })
}

/// Generate a compact resized thumbnail for inline chat preview so mobile clients
/// never download multi-megabyte originals until the user explicitly taps to view.
pub fn read_image_thumbnail_local(path: &str, max_edge: u32) -> Result<ImageThumbnailMeta, String> {
    let p = Path::new(path);
    let meta = std::fs::metadata(p).map_err(|e| format!("stat `{path}` failed: {e}"))?;
    if meta.is_dir() {
        return Err(format!("`{path}` is a directory"));
    }
    let orig_size = meta.len();
    if orig_size == 0 {
        return Err(format!("image `{path}` is empty"));
    }
    if orig_size > MAX_IMAGE_BYTES {
        return Err(format!("image `{path}` exceeds {MAX_IMAGE_BYTES} bytes"));
    }
    let ext = p
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "svg" {
        if orig_size > 256 * 1024 {
            return Err(format!("svg `{path}` too large for inline preview"));
        }
        let bytes = std::fs::read(p).map_err(|e| format!("read `{path}` failed: {e}"))?;
        return Ok(ImageThumbnailMeta {
            mime: "image/svg+xml".to_owned(),
            width: 0,
            height: 0,
            orig_width: 0,
            orig_height: 0,
            orig_size,
            content_base64: crate::encode_base64_standard(&bytes),
        });
    }

    let mut reader = image::ImageReader::open(p)
        .map_err(|e| format!("open image `{path}` failed: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("detect image format `{path}` failed: {e}"))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_THUMB_SOURCE_DIM);
    limits.max_image_height = Some(MAX_THUMB_SOURCE_DIM);
    limits.max_alloc = Some(MAX_THUMB_DECODE_ALLOC);
    reader.limits(limits);

    let img = reader
        .decode()
        .map_err(|e| format!("decode image `{path}` failed: {e}"))?;
    let orig_width = img.width();
    let orig_height = img.height();
    let cap = max_edge.clamp(64, 1024);
    let thumb = if orig_width > cap || orig_height > cap {
        img.thumbnail(cap, cap)
    } else {
        img
    };
    let width = thumb.width();
    let height = thumb.height();
    let has_alpha = thumb.color().has_alpha();
    let mut out = Vec::new();
    let mime = if has_alpha {
        let mut cursor = std::io::Cursor::new(&mut out);
        thumb
            .write_to(&mut cursor, image::ImageFormat::Png)
            .map_err(|e| format!("encode png thumbnail `{path}` failed: {e}"))?;
        "image/png"
    } else {
        let rgb = thumb.to_rgb8();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 78);
        enc.encode_image(&rgb)
            .map_err(|e| format!("encode jpeg thumbnail `{path}` failed: {e}"))?;
        "image/jpeg"
    };
    Ok(ImageThumbnailMeta {
        mime: mime.to_owned(),
        width,
        height,
        orig_width,
        orig_height,
        orig_size,
        content_base64: crate::encode_base64_standard(&out),
    })
}

fn uploads_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(dir).join("neo-yard").join("uploads");
        }
        return std::env::temp_dir().join("neo-yard-uploads");
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(xdg).join("neo-yard").join("uploads");
        }
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(home)
                .join(".cache")
                .join("neo-yard")
                .join("uploads");
        }
        std::env::temp_dir().join("neo-yard-uploads")
    }
}

fn sanitize_upload_filename(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("image.png")
        .trim();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let stem_and_ext = cleaned.trim_matches('.');
    let (stem, ext) = match stem_and_ext.rsplit_once('.') {
        Some((s, e)) => (s, e.to_ascii_lowercase()),
        None => (stem_and_ext, "png".to_owned()),
    };
    let safe_ext = match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" => ext,
        _ => "png".to_owned(),
    };
    let safe_stem: String = if stem.is_empty() {
        "image".to_owned()
    } else {
        stem.chars().take(48).collect()
    };
    format!("{safe_stem}.{safe_ext}")
}

/// Atomically persist an uploaded binary image into the host's Neo Yard upload cache
/// directory so remote CLI sessions can read it by path.
pub fn write_uploaded_file_local(
    filename: &str,
    content_base64: &str,
) -> Result<UploadedFileMeta, String> {
    let bytes = crate::decode_base64_standard(content_base64)?;
    if bytes.is_empty() {
        return Err("uploaded image is empty".to_owned());
    }
    if bytes.len() as u64 > MAX_UPLOAD_BYTES {
        return Err(format!("uploaded image exceeds {MAX_UPLOAD_BYTES} bytes"));
    }
    let dir = uploads_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("create upload dir `{}` failed: {e}", dir.display()))?;
    let safe_name = sanitize_upload_filename(filename);
    let ts_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let pid = std::process::id();
    let target = dir.join(format!("yard-{ts_ms}-{pid}-{safe_name}"));
    let tmp = temp_sibling_path(&target);
    let write_res = (|| -> Result<(), String> {
        let mut f = std::fs::File::create(&tmp)
            .map_err(|e| format!("create temp upload `{}` failed: {e}", tmp.display()))?;
        f.write_all(&bytes)
            .map_err(|e| format!("write temp upload `{}` failed: {e}", tmp.display()))?;
        f.flush()
            .map_err(|e| format!("flush temp upload `{}` failed: {e}", tmp.display()))?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    std::fs::rename(&tmp, &target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("commit upload `{}` failed: {e}", target.display())
    })?;
    Ok(UploadedFileMeta {
        path: target.to_string_lossy().into_owned(),
        size: bytes.len() as u64,
    })
}

fn temp_sibling_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let pid = std::process::id();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    path.with_file_name(format!(".{file_name}.{pid}.{nonce}.nytmp"))
}

/// Atomically write normalized `\n` editor text back with original EOL, encoding, and BOM.
pub fn write_file_local(
    path: &str,
    content: &str,
    eol: &str,
    encoding: &str,
    bom: bool,
) -> Result<SaveFileResult, String> {
    let target = Path::new(path);
    if target.is_dir() {
        return Err(format!("`{path}` is a directory"));
    }
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create dir `{}` failed: {e}", parent.display()))?;
    }
    let eol_norm = canonical_eol(eol);
    let enc_norm = canonical_encoding(encoding);
    let encoded_text = apply_eol(content, eol_norm);
    let bytes = encode_text(&encoded_text, &enc_norm, bom)?;

    let existing_perms = std::fs::metadata(target).ok().map(|m| m.permissions());
    let tmp = temp_sibling_path(target);
    let write_res = (|| -> Result<(), String> {
        let mut f = std::fs::File::create(&tmp)
            .map_err(|e| format!("create temp `{}` failed: {e}", tmp.display()))?;
        f.write_all(&bytes)
            .map_err(|e| format!("write temp `{}` failed: {e}", tmp.display()))?;
        f.sync_all()
            .map_err(|e| format!("sync temp `{}` failed: {e}", tmp.display()))?;
        drop(f);
        if let Some(perms) = existing_perms {
            let _ = std::fs::set_permissions(&tmp, perms);
        }
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }

    if let Err(e) = std::fs::rename(&tmp, target) {
        #[cfg(target_os = "windows")]
        {
            let _ = std::fs::remove_file(target);
            std::fs::rename(&tmp, target).map_err(|_| {
                let _ = std::fs::remove_file(&tmp);
                format!("commit `{path}` failed: {e}")
            })?;
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("commit `{path}` failed: {e}"));
        }
    }

    Ok(SaveFileResult {
        bytes_written: bytes.len(),
        eol: eol_norm.to_owned(),
        encoding: enc_norm,
        bom,
    })
}

fn parse_numstat(repo_path: &str, cached: bool) -> HashMap<String, (u32, u32)> {
    let mut map = HashMap::new();
    let mut cmd = silent_cmd("git");
    cmd.args(["-C", repo_path, "diff"]);
    if cached {
        cmd.arg("--cached");
    }
    cmd.arg("--numstat");
    let Ok(out) = cmd.output() else {
        return map;
    };
    if !out.status.success() {
        return map;
    }
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(a), Some(d), Some(p)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let add = a.parse::<u32>().unwrap_or(0);
        let del = d.parse::<u32>().unwrap_or(0);
        let rel = p
            .split(" -> ")
            .last()
            .unwrap_or(p)
            .trim_matches('"')
            .replace('\\', "/");
        map.insert(rel, (add, del));
    }
    map
}

/// Inspect Git branch, working-tree changes, and `+add / -del` line stats (`git status --porcelain=v1 -b`).
pub fn git_status_local(path: &str) -> GitStatusInfo {
    let out = silent_cmd("git")
        .args(["-C", path, "status", "--porcelain=v1", "-b"])
        .output();
    let Ok(out) = out else {
        return GitStatusInfo {
            branch: String::new(),
            dirty: false,
            changes: Vec::new(),
        };
    };
    if !out.status.success() {
        return GitStatusInfo {
            branch: String::new(),
            dirty: false,
            changes: Vec::new(),
        };
    }
    let staged_stats = parse_numstat(path, true);
    let work_stats = parse_numstat(path, false);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut branch = String::new();
    let mut changes = Vec::new();
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            let head = rest.split("...").next().unwrap_or(rest).trim();
            branch = head
                .strip_prefix("No commits yet on ")
                .map(str::to_owned)
                .or_else(|| head.strip_prefix("HEAD (no branch)").map(|_| "HEAD".to_owned()))
                .unwrap_or_else(|| head.to_owned());
            continue;
        }
        if line.len() < 4 {
            continue;
        }
        let idx = line.as_bytes()[0] as char;
        let wt = line.as_bytes()[1] as char;
        let raw_path = line[3..].trim();
        let rel_path = raw_path
            .split(" -> ")
            .last()
            .unwrap_or(raw_path)
            .trim_matches('"')
            .replace('\\', "/");
        if idx == '?' {
            changes.push(GitChange {
                path: rel_path,
                status: "U".to_owned(),
                staged: false,
                add: 0,
                del: 0,
            });
            continue;
        }
        if idx != ' ' {
            let (add, del) = staged_stats.get(&rel_path).copied().unwrap_or((0, 0));
            let st = if idx == 'A' {
                "A"
            } else if idx == 'D' {
                "D"
            } else {
                "M"
            };
            changes.push(GitChange {
                path: rel_path.clone(),
                status: st.to_owned(),
                staged: true,
                add,
                del,
            });
        }
        if wt != ' ' {
            let (add, del) = work_stats.get(&rel_path).copied().unwrap_or((0, 0));
            let st = if wt == 'D' { "D" } else { "M" };
            changes.push(GitChange {
                path: rel_path,
                status: st.to_owned(),
                staged: false,
                add,
                del,
            });
        }
    }
    let dirty = !changes.is_empty();
    GitStatusInfo {
        branch,
        dirty,
        changes,
    }
}

/// Create a new empty file (creates parent dirs if needed; fails if target already exists).
pub fn create_file_local(path: &str) -> Result<(), String> {
    let target = Path::new(path);
    if target.exists() {
        return Err(format!("`{path}` already exists"));
    }
    if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create dir `{}` failed: {e}", parent.display()))?;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .map(|_| ())
        .map_err(|e| format!("create file `{path}` failed: {e}"))
}

/// Create a directory (including any missing parents).
pub fn create_dir_local(path: &str) -> Result<(), String> {
    let target = Path::new(path);
    if target.exists() {
        return Err(format!("`{path}` already exists"));
    }
    std::fs::create_dir_all(target).map_err(|e| format!("create dir `{path}` failed: {e}"))
}

/// Rename/move a file or directory.
pub fn rename_path_local(from: &str, to: &str) -> Result<(), String> {
    let src = Path::new(from);
    let dst = Path::new(to);
    if !src.exists() {
        return Err(format!("`{from}` does not exist"));
    }
    if src == dst {
        return Ok(());
    }
    if dst.exists() {
        return Err(format!("`{to}` already exists"));
    }
    if let Some(parent) = dst.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create dir `{}` failed: {e}", parent.display()))?;
    }
    std::fs::rename(src, dst).map_err(|e| format!("rename `{from}` -> `{to}` failed: {e}"))
}

/// Delete a file or recursively remove a directory.
pub fn delete_path_local(path: &str) -> Result<(), String> {
    let target = Path::new(path);
    if !target.exists() {
        return Err(format!("`{path}` does not exist"));
    }
    if target.is_dir() {
        std::fs::remove_dir_all(target).map_err(|e| format!("remove dir `{path}` failed: {e}"))
    } else {
        std::fs::remove_file(target).map_err(|e| format!("remove file `{path}` failed: {e}"))
    }
}

/// Stage a single path (`git add -- <path>`) or all changes (`git add -A`) when `path` is empty.
pub fn git_stage_local(repo_path: &str, path: &str) -> Result<(), String> {
    let rel = path.trim();
    let mut cmd = silent_cmd("git");
    cmd.args(["-C", repo_path, "add"]);
    if rel.is_empty() {
        cmd.arg("-A");
    } else {
        cmd.args(["--", rel]);
    }
    let out = cmd.output().map_err(|e| format!("git add failed: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    Ok(())
}

/// Unstage a single path (`git reset HEAD -- <path>`) or all staged files when `path` is empty.
pub fn git_unstage_local(repo_path: &str, path: &str) -> Result<(), String> {
    let rel = path.trim();
    let mut cmd = silent_cmd("git");
    cmd.args(["-C", repo_path, "reset", "HEAD"]);
    if !rel.is_empty() {
        cmd.args(["--", rel]);
    }
    let out = cmd.output().map_err(|e| format!("git reset failed: {e}"))?;
    if !out.status.success() {
        // Initial repo without HEAD commit falls back to `git rm --cached`.
        let mut fallback = silent_cmd("git");
        fallback.args(["-C", repo_path, "rm", "--cached", "-r"]);
        if rel.is_empty() {
            fallback.arg(".");
        } else {
            fallback.args(["--", rel]);
        }
        let fb = fallback.output().map_err(|e| format!("git unstage failed: {e}"))?;
        if !fb.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
        }
    }
    Ok(())
}

/// Discard working-tree edits for `path` (or remove untracked file/directory).
pub fn git_discard_local(repo_path: &str, path: &str) -> Result<(), String> {
    let rel = path.trim().replace('\\', "/");
    if rel.is_empty() {
        return Err("empty path".into());
    }
    let check = silent_cmd("git")
        .args(["-C", repo_path, "ls-files", "--error-unmatch", "--", &rel])
        .output()
        .map_err(|e| format!("git ls-files failed: {e}"))?;
    if check.status.success() {
        let out = silent_cmd("git")
            .args(["-C", repo_path, "checkout", "--", &rel])
            .output()
            .map_err(|e| format!("git checkout failed: {e}"))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
        }
        Ok(())
    } else {
        let full = Path::new(repo_path).join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        delete_path_local(full.to_string_lossy().as_ref())
    }
}

/// Commit staged changes (`git commit -m <message>`) and return the short commit hash.
pub fn git_commit_local(repo_path: &str, message: &str) -> Result<String, String> {
    let msg = message.trim();
    if msg.is_empty() {
        return Err("commit message is empty".into());
    }
    let out = silent_cmd("git")
        .args(["-C", repo_path, "commit", "-m", msg])
        .output()
        .map_err(|e| format!("git commit failed: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let fallback = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        return Err(if err.is_empty() { fallback } else { err });
    }
    let rev = silent_cmd("git")
        .args(["-C", repo_path, "rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    Ok(rev)
}

/// Load `HEAD:<rel>` vs working-tree file for side-by-side / unified `DiffView`.
pub fn git_diff_file_local(repo_path: &str, rel_path: &str) -> Result<GitFileDiff, String> {
    let rel = rel_path.trim().replace('\\', "/");
    if rel.is_empty() {
        return Err("empty file path".into());
    }
    let spec = format!("HEAD:{rel}");
    let head_out = silent_cmd("git")
        .args(["-C", repo_path, "show", &spec])
        .output();
    let (has_head, head_bytes) = match head_out {
        Ok(out) if out.status.success() => (true, out.stdout),
        _ => (false, Vec::new()),
    };
    let head_truncated = head_bytes.len() as u64 > MAX_EDIT_BYTES;
    let head_slice = if head_truncated {
        &head_bytes[..MAX_EDIT_BYTES as usize]
    } else {
        &head_bytes[..]
    };

    let full_path = Path::new(repo_path).join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
    let (exists_working, work_bytes, work_truncated) = if full_path.is_file() {
        let (buf, trunc, _) = read_capped(&full_path, MAX_EDIT_BYTES)?;
        (true, buf, trunc)
    } else {
        (false, Vec::new(), false)
    };

    let head_decoded = if has_head {
        decode_bytes(head_slice)
    } else {
        Ok((String::new(), "UTF-8", false))
    };
    let work_decoded = if exists_working {
        decode_bytes(&work_bytes)
    } else {
        Ok((String::new(), "UTF-8", false))
    };

    let (Ok((old_raw, old_enc, _)), Ok((new_raw, new_enc, _))) = (head_decoded, work_decoded) else {
        return Ok(GitFileDiff {
            path: rel,
            old_value: String::new(),
            new_value: String::new(),
            old_encoding: String::new(),
            new_encoding: String::new(),
            old_eol: "LF".into(),
            new_eol: "LF".into(),
            binary: true,
            truncated: head_truncated || work_truncated,
            has_head,
            exists_working,
        });
    };

    let (old_value, old_eol) = normalize_eol(&old_raw);
    let (new_value, new_eol) = normalize_eol(&new_raw);
    Ok(GitFileDiff {
        path: rel,
        old_value,
        new_value,
        old_encoding: old_enc.to_owned(),
        new_encoding: new_enc.to_owned(),
        old_eol: old_eol.to_owned(),
        new_eol: new_eol.to_owned(),
        binary: false,
        truncated: head_truncated || work_truncated,
        has_head,
        exists_working,
    })
}

/// Load `HEAD:<rel>` vs working-tree raw bytes (base64) for binary image diffs.
pub fn git_diff_binary_file_local(
    repo_path: &str,
    rel_path: &str,
    max_bytes: u64,
) -> Result<GitBinaryDiff, String> {
    let rel = rel_path.trim().replace('\\', "/");
    if rel.is_empty() {
        return Err("empty file path".into());
    }
    let cap = max_bytes.min(MAX_IMAGE_BYTES).max(1);
    let spec = format!("HEAD:{rel}");
    let head_out = silent_cmd("git")
        .args(["-C", repo_path, "show", &spec])
        .output();
    let (has_head, old_size, old_base64, old_truncated) = match head_out {
        Ok(out) if out.status.success() => {
            let sz = out.stdout.len() as u64;
            if sz > cap {
                (true, sz, None, true)
            } else {
                (true, sz, Some(crate::encode_base64_standard(&out.stdout)), false)
            }
        }
        _ => (false, 0, None, false),
    };

    let full_path = Path::new(repo_path).join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
    let (exists_working, new_size, new_base64, new_truncated) = if full_path.is_file() {
        let meta = read_file_bytes_local(full_path.to_string_lossy().as_ref(), cap)?;
        if meta.truncated {
            (true, meta.size, None, true)
        } else {
            (true, meta.size, Some(meta.content_base64), false)
        }
    } else {
        (false, 0, None, false)
    };

    Ok(GitBinaryDiff {
        path: rel,
        old_base64,
        new_base64,
        old_size,
        new_size,
        truncated: old_truncated || new_truncated,
        has_head,
        exists_working,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_test_file(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("neo_yard_files_{name}_{nanos}.txt"))
    }

    #[test]
    fn roundtrip_crlf_utf8_bom_and_lf() {
        let path = temp_test_file("crlf_bom");
        let original = b"\xEF\xBB\xBFline1\r\nline2 \xe4\xb8\xad\xe6\x96\x87\r\n";
        std::fs::write(&path, original).unwrap();
        let meta = read_file_meta_local(path.to_str().unwrap()).unwrap();
        assert_eq!(meta.eol, "CRLF");
        assert_eq!(meta.encoding, "UTF-8");
        assert!(meta.bom);
        assert_eq!(meta.content, "line1\nline2 中文\n");

        let updated = format!("{}line3\n", meta.content);
        write_file_local(path.to_str().unwrap(), &updated, &meta.eol, &meta.encoding, meta.bom)
            .unwrap();
        let raw = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(raw, b"\xEF\xBB\xBFline1\r\nline2 \xe4\xb8\xad\xe6\x96\x87\r\nline3\r\n");
    }

    #[test]
    fn roundtrip_gbk_crlf() {
        let path = temp_test_file("gbk");
        let (raw_gbk, _, err) = GBK.encode("你好\r\n世界\r\n");
        assert!(!err);
        std::fs::write(&path, raw_gbk.as_ref()).unwrap();

        let meta = read_file_meta_local(path.to_str().unwrap()).unwrap();
        assert_eq!(meta.encoding, "GBK");
        assert_eq!(meta.eol, "CRLF");
        assert!(!meta.bom);
        assert_eq!(meta.content, "你好\n世界\n");

        write_file_local(
            path.to_str().unwrap(),
            "你好\n世界!\n",
            &meta.eol,
            &meta.encoding,
            meta.bom,
        )
        .unwrap();
        let saved = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let (expected, _, _) = GBK.encode("你好\r\n世界!\r\n");
        assert_eq!(saved, expected.as_ref());

        let bad = write_file_local(path.to_str().unwrap(), "🚀", "LF", "GBK", false);
        assert!(bad.is_err());
    }

    #[test]
    fn roundtrip_utf16le_bom_and_binary_reject() {
        let path = temp_test_file("utf16");
        let mut bytes = vec![0xFF, 0xFE];
        for u in "alpha\r\n中文".encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        std::fs::write(&path, &bytes).unwrap();
        let meta = read_file_meta_local(path.to_str().unwrap()).unwrap();
        assert_eq!(meta.encoding, "UTF-16LE");
        assert!(meta.bom);
        assert_eq!(meta.eol, "CRLF");
        assert_eq!(meta.content, "alpha\n中文");

        write_file_local(path.to_str().unwrap(), &meta.content, &meta.eol, &meta.encoding, meta.bom)
            .unwrap();
        let saved = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(saved, bytes);

        let bin = temp_test_file("bin");
        std::fs::write(&bin, [0x89, b'P', b'N', b'G', 0x00, 0x01]).unwrap();
        assert!(read_file_meta_local(bin.to_str().unwrap()).is_err());

        let raw_meta = read_file_bytes_local(bin.to_str().unwrap(), 1024).unwrap();
        assert!(!raw_meta.truncated);
        assert_eq!(raw_meta.size, 6);
        assert_eq!(raw_meta.content_base64, "iVBORwAB");

        let capped = read_file_bytes_local(bin.to_str().unwrap(), 4).unwrap();
        assert!(capped.truncated);
        assert_eq!(capped.size, 6);
        assert!(capped.content_base64.is_empty());

        let chunk = read_file_chunk_local(bin.to_str().unwrap(), 2, 3).unwrap();
        assert_eq!(chunk.offset, 2);
        assert_eq!(chunk.size, 6);
        assert!(!chunk.eof);
        let tail = read_file_chunk_local(bin.to_str().unwrap(), 4, 16).unwrap();
        assert!(tail.eof);

        let _ = std::fs::remove_file(&bin);
    }

    #[test]
    fn detects_utf16_no_bom_shift_jis_and_forced_encoding() {
        let mut utf16_nobom = Vec::new();
        for u in "hello world\nrust".encode_utf16() {
            utf16_nobom.extend_from_slice(&u.to_le_bytes());
        }
        let (decoded, enc, bom) = decode_text_bytes(&utf16_nobom).unwrap();
        assert_eq!(enc, "UTF-16LE");
        assert!(!bom);
        assert_eq!(decoded, "hello world\nrust");

        let mut utf16_be = Vec::new();
        for u in "hello world\nrust".encode_utf16() {
            utf16_be.extend_from_slice(&u.to_be_bytes());
        }
        let (decoded_be, enc_be, bom_be) = decode_text_bytes(&utf16_be).unwrap();
        assert_eq!(enc_be, "UTF-16BE");
        assert!(!bom_be);
        assert_eq!(decoded_be, "hello world\nrust");

        // Japanese Hiragana/Katakana encoded in Shift_JIS.
        let (sjis, _, _) = SHIFT_JIS.encode("こんにちはテスト\n");
        let (sjis_text, sjis_enc, _) = decode_text_bytes(&sjis).unwrap();
        assert_eq!(sjis_enc, "Shift_JIS");
        assert_eq!(sjis_text, "こんにちはテスト\n");

        // Forced encoding reopen on disk.
        let path = temp_test_file("reopen_enc");
        std::fs::write(&path, &sjis).unwrap();
        let meta =
            read_file_meta_with_encoding_local(path.to_str().unwrap(), Some("Shift_JIS")).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(meta.encoding, "Shift_JIS");
        assert_eq!(meta.content, "こんにちはテスト\n");
    }

    #[test]
    fn image_thumbnail_resizes_and_preserves_alpha_and_upload_sanitizes_name() {
        // 1. Opaque 1200x600 image -> JPEG thumbnail <= 480px wide, 2:1 aspect preserved.
        let opaque_path = temp_test_file("thumb_opaque").with_extension("png");
        let opaque = image::RgbImage::from_fn(1200, 600, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 128])
        });
        opaque.save(&opaque_path).unwrap();
        let thumb = read_image_thumbnail_local(opaque_path.to_str().unwrap(), 480).unwrap();
        let _ = std::fs::remove_file(&opaque_path);
        assert_eq!(thumb.mime, "image/jpeg");
        assert_eq!(thumb.orig_width, 1200);
        assert_eq!(thumb.orig_height, 600);
        assert_eq!(thumb.width, 480);
        assert_eq!(thumb.height, 240);
        assert!(thumb.orig_size > 0);
        assert!(!thumb.content_base64.is_empty());

        // 2. Transparent RGBA image -> PNG thumbnail preserving alpha.
        let alpha_path = temp_test_file("thumb_alpha").with_extension("png");
        let alpha = image::RgbaImage::from_fn(800, 400, |x, _| {
            image::Rgba([255, 0, 0, if x < 400 { 0 } else { 255 }])
        });
        alpha.save(&alpha_path).unwrap();
        let athumb = read_image_thumbnail_local(alpha_path.to_str().unwrap(), 320).unwrap();
        let _ = std::fs::remove_file(&alpha_path);
        assert_eq!(athumb.mime, "image/png");
        assert_eq!(athumb.width, 320);
        assert_eq!(athumb.height, 160);

        // 3. Upload sanitizes path traversal & unknown extensions and stores exact bytes.
        let raw = b"fake-png-bytes";
        let b64 = crate::encode_base64_standard(raw);
        let uploaded = write_uploaded_file_local("../../evil/my shot?.exe", &b64).unwrap();
        let p = Path::new(&uploaded.path);
        assert!(p.file_name().unwrap().to_string_lossy().ends_with("my_shot_.png"));
        assert_eq!(std::fs::read(p).unwrap(), raw);
        assert_eq!(uploaded.size, raw.len() as u64);
        let _ = std::fs::remove_file(p);
    }
}
