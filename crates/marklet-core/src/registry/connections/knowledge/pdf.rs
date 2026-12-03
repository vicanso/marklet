use std::panic::{catch_unwind, AssertUnwindSafe};

use pdf_extract::Document;

/// Extracts UTF-8 text from an in-memory PDF document, guarding against malformed
/// PDF structures or upstream parser panics so indexing can record a failure safely.
pub fn extract_pdf_text_from_bytes(bytes: &[u8]) -> Result<String, String> {
    if bytes.is_empty() {
        return Err("PDF file is empty".to_string());
    }
    let doc = Document::load_mem(bytes)
        .map_err(|e| format!("invalid PDF structure: {e}"))?;
    if doc.trailer.get(b"Root").is_err() {
        return Err("invalid PDF structure: missing /Root trailer entry".to_string());
    }
    let extracted = catch_unwind(AssertUnwindSafe(|| pdf_extract::extract_text_from_mem(bytes)))
        .map_err(|_| "PDF text extraction panicked on malformed input".to_string())?;
    extracted.map_err(|e| format!("failed to extract PDF text: {e}"))
}
