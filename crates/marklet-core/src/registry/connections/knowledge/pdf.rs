use std::panic::{catch_unwind, AssertUnwindSafe};

use pdf_extract::Document;

/// Extracts UTF-8 text and page count from an in-memory PDF document, guarding against
/// malformed PDF structures, encryption, or upstream parser panics.
pub fn extract_pdf_text_with_meta_from_bytes(bytes: &[u8]) -> Result<(String, usize), String> {
    if bytes.is_empty() {
        return Err("PDF file is empty".to_string());
    }
    let mut doc = catch_unwind(AssertUnwindSafe(|| Document::load_mem(bytes)))
        .map_err(|_| "PDF structure loading panicked on malformed input".to_string())?
        .map_err(|e| format!("invalid PDF structure: {e}"))?;
    if doc.trailer.get(b"Root").is_err() {
        return Err("invalid PDF structure: missing /Root trailer entry".to_string());
    }
    if doc.is_encrypted() && doc.decrypt("").is_err() {
        return Err("PDF document is encrypted and requires a password".to_string());
    }
    let page_count = doc.get_pages().len();
    let extracted = catch_unwind(AssertUnwindSafe(|| pdf_extract::extract_text_from_mem(bytes)))
        .map_err(|_| "PDF text extraction panicked on malformed input".to_string())?;
    let text = extracted.map_err(|e| format!("failed to extract PDF text: {e}"))?;
    Ok((text, page_count))
}

/// Extracts UTF-8 text from an in-memory PDF document, guarding against malformed
/// PDF structures or upstream parser panics so indexing can record a failure safely.
pub fn extract_pdf_text_from_bytes(bytes: &[u8]) -> Result<String, String> {
    extract_pdf_text_with_meta_from_bytes(bytes).map(|(text, _)| text)
}
