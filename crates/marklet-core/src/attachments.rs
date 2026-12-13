use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Maximum permitted raw image byte size (10 MiB).
pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpooledAttachment {
    pub path: PathBuf,
    pub filename: String,
    pub mime: &'static str,
    pub size_bytes: usize,
}

/// Detects MIME type and canonical file extension from image magic bytes.
///
/// Only PNG, JPEG, WEBP, and GIF are recognized; SVG/HTML/arbitrary payloads return `None`.
pub fn detect_image_mime_and_ext(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(("image/png", "png"));
    }
    if bytes.starts_with(b"\xFF\xD8\xFF") {
        return Some(("image/jpeg", "jpg"));
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(("image/gif", "gif"));
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("image/webp", "webp"));
    }
    None
}

/// Validates image size (`<= 10 MiB`) and magic bytes, returning `(mime, ext)`.
pub fn validate_image_bytes(bytes: &[u8]) -> Result<(&'static str, &'static str), String> {
    if bytes.is_empty() {
        return Err("unsupported_image_format: empty image payload".to_string());
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(format!(
            "image_too_large: image is {} bytes, exceeding maximum of {} bytes (10 MiB)",
            bytes.len(),
            MAX_IMAGE_BYTES
        ));
    }
    detect_image_mime_and_ext(bytes).ok_or_else(|| {
        "unsupported_image_format: expected PNG, JPEG, WEBP, or GIF magic bytes".to_string()
    })
}

/// Returns the canonical attachment cache directory under `marklet_home`.
pub fn attachments_dir(marklet_home: &Path) -> PathBuf {
    marklet_home.join("attachments")
}

/// Returns true iff `filename` matches `<64 lowercase hex>.(png|jpg|webp|gif)`.
pub fn is_valid_attachment_filename(filename: &str) -> bool {
    mime_from_attachment_filename(filename).is_some()
}

/// Returns the MIME type for a validated canonical attachment filename.
pub fn mime_from_attachment_filename(filename: &str) -> Option<&'static str> {
    let (stem, ext) = filename.split_once('.')?;
    if stem.len() != 64 || !stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    match ext {
        "png" => Some("image/png"),
        "jpg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn touch_modified_time(path: &Path) {
    if let Ok(file) = OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// Validates and content-addresses raw image bytes into `<marklet_home>/attachments/<sha256>.<ext>`.
pub fn spool_image_bytes(marklet_home: &Path, bytes: &[u8]) -> Result<SpooledAttachment, String> {
    let (mime, ext) = validate_image_bytes(bytes)?;
    let hash_hex = sha256_hex(bytes);
    let filename = format!("{hash_hex}.{ext}");
    let dir = attachments_dir(marklet_home);
    fs::create_dir_all(&dir)
        .map_err(|e| format!("attachment_io_error: failed creating {}: {e}", dir.display()))?;

    let target = dir.join(&filename);
    if target.is_file() {
        touch_modified_time(&target);
    } else {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp_name = format!(".tmp-{}-{}-{filename}", std::process::id(), nanos);
        let tmp_path = dir.join(tmp_name);
        {
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&tmp_path)
                .map_err(|e| format!("attachment_io_error: failed creating temp file: {e}"))?;
            file.write_all(bytes)
                .and_then(|()| file.sync_all())
                .map_err(|e| {
                    let _ = fs::remove_file(&tmp_path);
                    format!("attachment_io_error: failed writing attachment: {e}")
                })?;
        }
        if let Err(e) = fs::rename(&tmp_path, &target) {
            let _ = fs::remove_file(&tmp_path);
            if !target.is_file() {
                return Err(format!("attachment_io_error: failed finalizing attachment: {e}"));
            }
            touch_modified_time(&target);
        }
    }

    Ok(SpooledAttachment {
        path: target,
        filename,
        mime,
        size_bytes: bytes.len(),
    })
}

/// Decodes and validates a `data:image/...;base64,...` URI into raw image bytes.
pub fn decode_data_uri_image(data_uri: &str) -> Result<Vec<u8>, String> {
    let trimmed = data_uri.trim();
    let (header, payload) = trimmed.split_once(',').ok_or_else(|| {
        "unsupported_image_format: invalid data URI (missing comma separator)".to_string()
    })?;
    let header_lower = header.trim().to_ascii_lowercase();
    if !header_lower.starts_with("data:image/") || !header_lower.ends_with(";base64") {
        return Err(
            "unsupported_image_format: data URI must be data:image/<type>;base64,...".to_string(),
        );
    }
    let clean_b64: String = payload
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    if clean_b64.is_empty() {
        return Err("unsupported_image_format: empty base64 image payload".to_string());
    }
    // Pre-check encoded length (~1.34x raw bytes) before allocating large decode buffers.
    if clean_b64.len() > (MAX_IMAGE_BYTES * 4) / 3 + 64 {
        return Err(format!(
            "image_too_large: base64 image payload exceeds maximum {} bytes (10 MiB)",
            MAX_IMAGE_BYTES
        ));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(clean_b64.as_bytes())
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(clean_b64.as_bytes()))
        .map_err(|e| format!("unsupported_image_format: invalid base64 image payload: {e}"))?;
    let _ = validate_image_bytes(&bytes)?;
    Ok(bytes)
}

/// Validates a `data:image/...;base64,...` URI and spools it to `<marklet_home>/attachments/<sha256>.<ext>`.
pub fn spool_data_uri_image(
    marklet_home: &Path,
    data_uri: &str,
) -> Result<SpooledAttachment, String> {
    let bytes = decode_data_uri_image(data_uri)?;
    spool_image_bytes(marklet_home, &bytes)
}

/// Encodes validated raw image bytes as a `data:<mime>;base64,...` URI.
pub fn encode_data_uri_image(bytes: &[u8]) -> Result<(String, &'static str), String> {
    let (mime, _) = validate_image_bytes(bytes)?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok((format!("data:{mime};base64,{b64}"), mime))
}

/// Returns `true` when `raw` (trimmed) starts with `data:image/` (ASCII case-insensitive, byte-safe for multi-byte UTF-8).
pub fn has_data_image_prefix(raw: &str) -> bool {
    const PREFIX: &[u8] = b"data:image/";
    raw.trim()
        .as_bytes()
        .get(..PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(PREFIX))
}

/// Recursively replaces any `data:image/...` strings in run input JSON with spooled cache paths.
pub fn normalize_input_data_images(marklet_home: &Path, value: &mut Value) -> Result<(), String> {
    match value {
        Value::String(s) => {
            if has_data_image_prefix(s) {
                let spooled = spool_data_uri_image(marklet_home, s.trim())?;
                *s = spooled.path.to_string_lossy().into_owned();
            }
        }
        Value::Array(items) => {
            for item in items {
                normalize_input_data_images(marklet_home, item)?;
            }
        }
        Value::Object(map) => {
            for child in map.values_mut() {
                normalize_input_data_images(marklet_home, child)?;
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
    Ok(())
}

/// Resolves a canonical attachment filename inside `<marklet_home>/attachments`, guarding traversal.
pub fn resolve_attachment_file(
    marklet_home: &Path,
    filename: &str,
) -> Result<(PathBuf, &'static str), String> {
    let mime = mime_from_attachment_filename(filename).ok_or_else(|| {
        format!("attachment_not_found: invalid attachment filename '{filename}'")
    })?;
    let dir = attachments_dir(marklet_home);
    let canon_dir = fs::canonicalize(&dir)
        .map_err(|_| format!("attachment_not_found: '{filename}' does not exist"))?;
    let candidate = canon_dir.join(filename);
    let canon_file = fs::canonicalize(&candidate)
        .map_err(|_| format!("attachment_not_found: '{filename}' does not exist"))?;
    if canon_file.parent() != Some(canon_dir.as_path()) || !canon_file.is_file() {
        return Err(format!(
            "attachment_not_found: '{filename}' resolves outside attachments cache"
        ));
    }
    Ok((canon_file, mime))
}

/// Returns `true` iff `candidate` resolves directly inside `<marklet_home>/attachments` with a valid hash filename.
pub fn is_spooled_attachment_path(marklet_home: &Path, candidate: &Path) -> bool {
    let Some(name) = candidate.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if !is_valid_attachment_filename(name) {
        return false;
    }
    let dir = attachments_dir(marklet_home);
    let Ok(canon_dir) = fs::canonicalize(&dir) else {
        return false;
    };
    let Ok(canon_file) = fs::canonicalize(candidate) else {
        return false;
    };
    canon_file.parent() == Some(canon_dir.as_path()) && canon_file.is_file()
}

/// Returns `(file_count, total_bytes)` for valid cached attachments under `<marklet_home>/attachments`.
pub fn attachments_dir_usage(marklet_home: &Path) -> (usize, u64) {
    let dir = attachments_dir(marklet_home);
    let Ok(rd) = fs::read_dir(&dir) else {
        return (0, 0);
    };
    let mut files = 0usize;
    let mut total_bytes = 0u64;
    for entry in rd.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !is_valid_attachment_filename(&name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_file() {
            files += 1;
            total_bytes = total_bytes.saturating_add(meta.len());
        }
    }
    (files, total_bytes)
}
