use std::fs;
use std::path::Path;

use calamine::{open_workbook_auto, Data, Reader};
use serde_json::{json, Number, Value};

use crate::config::secrets::SecretRedactor;

use super::redact_json_strings;

pub(super) fn read_delimited_table(
    path: &Path,
    is_tsv: bool,
    max_rows: usize,
    redactor: &SecretRedactor,
) -> Result<Value, String> {
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(if is_tsv { b'\t' } else { b',' })
        .from_path(path)
        .map_err(|e| format!("csv_read_error: {e}"))?;
    let headers: Vec<String> = reader
        .headers()
        .map_err(|e| format!("csv_header_error: {e}"))?
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let t = h.trim();
            if t.is_empty() {
                format!("col_{}", i + 1)
            } else {
                t.to_string()
            }
        })
        .collect();

    let mut rows = Vec::new();
    let mut truncated = false;
    for rec_res in reader.records() {
        let rec = rec_res.map_err(|e| format!("csv_row_error: {e}"))?;
        if rows.len() >= max_rows {
            truncated = true;
            break;
        }
        let mut obj = serde_json::Map::new();
        for (idx, col) in headers.iter().enumerate() {
            let cell = rec.get(idx).unwrap_or("");
            obj.insert(col.clone(), Value::String(redactor.redact_str(cell)));
        }
        rows.push(Value::Object(obj));
    }
    let row_count = rows.len();
    Ok(json!({
        "kind": "table",
        "sheet": null,
        "sheets": [],
        "columns": headers,
        "rows": rows,
        "row_count": row_count,
        "truncated": truncated,
    }))
}

fn cell_to_json(cell: &Data, redactor: &SecretRedactor) -> Value {
    match cell {
        Data::Empty => Value::Null,
        Data::Int(i) => json!(*i),
        Data::Float(f) => {
            if f.is_finite() && f.fract() == 0.0 && f.abs() <= 9_007_199_254_740_991.0 {
                json!(*f as i64)
            } else {
                Number::from_f64(*f)
                    .map(Value::Number)
                    .unwrap_or_else(|| Value::String(f.to_string()))
            }
        }
        Data::String(s) => Value::String(redactor.redact_str(s)),
        Data::Bool(b) => Value::Bool(*b),
        Data::DateTime(dt) => Value::String(dt.to_string()),
        Data::DateTimeIso(s) | Data::DurationIso(s) => Value::String(redactor.redact_str(s)),
        Data::Error(e) => Value::String(format!("#{e:?}")),
    }
}

pub(super) fn read_spreadsheet(
    path: &Path,
    sheet_arg: Option<&str>,
    max_rows: usize,
    redactor: &SecretRedactor,
) -> Result<Value, String> {
    let mut wb = open_workbook_auto(path).map_err(|e| format!("xlsx_open_error: {e}"))?;
    let sheets = wb.sheet_names().to_vec();
    if sheets.is_empty() {
        return Err("xlsx_error: workbook contains no sheets".to_string());
    }
    let chosen_sheet = match sheet_arg {
        Some(sel) if sheets.iter().any(|s| s == sel) => sel.to_string(),
        Some(sel) => match sel.parse::<usize>() {
            Ok(idx) if idx < sheets.len() => sheets[idx].clone(),
            _ => {
                return Err(format!(
                    "xlsx_sheet_not_found: sheet '{sel}' not found (available: {})",
                    sheets.join(", ")
                ));
            }
        },
        None => sheets[0].clone(),
    };
    let range = wb
        .worksheet_range(&chosen_sheet)
        .map_err(|e| format!("xlsx_read_error: {e}"))?;
    let mut iter = range.rows();
    let Some(header_row) = iter.next() else {
        return Ok(json!({
            "kind": "table",
            "sheet": chosen_sheet,
            "sheets": sheets,
            "columns": [],
            "rows": [],
            "row_count": 0,
            "truncated": false,
        }));
    };
    let columns: Vec<String> = header_row
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let s = match c {
                Data::String(s) => s.trim().to_string(),
                Data::Empty => String::new(),
                other => other.to_string().trim().to_string(),
            };
            if s.is_empty() {
                format!("col_{}", i + 1)
            } else {
                s
            }
        })
        .collect();

    let mut rows = Vec::new();
    let mut truncated = false;
    for row in iter {
        if rows.len() >= max_rows {
            truncated = true;
            break;
        }
        let mut obj = serde_json::Map::new();
        for (idx, col_name) in columns.iter().enumerate() {
            let v = row
                .get(idx)
                .map(|c| cell_to_json(c, redactor))
                .unwrap_or(Value::Null);
            obj.insert(col_name.clone(), v);
        }
        rows.push(Value::Object(obj));
    }
    let row_count = rows.len();
    Ok(json!({
        "kind": "table",
        "sheet": chosen_sheet,
        "sheets": sheets,
        "columns": columns,
        "rows": rows,
        "row_count": row_count,
        "truncated": truncated,
    }))
}

pub(super) fn read_json_file(path: &Path, redactor: &SecretRedactor) -> Result<Value, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("json_read_error: {e}"))?;
    let parsed: Value =
        serde_json::from_str(&raw).map_err(|e| format!("json_parse_error: {e}"))?;
    Ok(json!({
        "kind": "json",
        "value": redact_json_strings(parsed, redactor),
    }))
}

pub(super) fn read_text_file(
    path: &Path,
    max_chars: usize,
    redactor: &SecretRedactor,
) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|e| format!("file_read_error: {e}"))?;
    let raw = String::from_utf8(bytes)
        .map_err(|_| "file_decode_error: file is not valid UTF-8 text".to_string())?;
    let redacted = redactor.redact_str(&raw);
    let mut truncated = false;
    let content = if redacted.chars().count() > max_chars {
        truncated = true;
        redacted.chars().take(max_chars).collect()
    } else {
        redacted
    };
    Ok(json!({
        "kind": "text",
        "content": content,
        "truncated": truncated,
    }))
}

pub(super) fn read_pdf_file(
    path: &Path,
    max_chars: usize,
    redactor: &SecretRedactor,
) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|e| format!("file_read_error: {e}"))?;
    let (raw, page_count) = super::knowledge::pdf::extract_pdf_text_with_meta_from_bytes(&bytes)
        .map_err(|e| format!("pdf_read_error: {e}"))?;
    let redacted = redactor.redact_str(&raw);
    if redacted.trim().is_empty() {
        return Ok(json!({
            "kind": "text",
            "format": "pdf",
            "page_count": page_count,
            "content": "",
            "truncated": false,
            "empty_text": true,
            "warning": "PDF contains no extractable text layer (likely a scanned image PDF)",
        }));
    }
    let mut truncated = false;
    let content: String = if redacted.chars().count() > max_chars {
        truncated = true;
        redacted.chars().take(max_chars).collect()
    } else {
        redacted
    };
    Ok(json!({
        "kind": "text",
        "format": "pdf",
        "page_count": page_count,
        "content": content,
        "truncated": truncated,
    }))
}
