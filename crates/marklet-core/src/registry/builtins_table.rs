use std::collections::HashSet;

use serde_json::{json, Value};

use crate::registry::bash::ToolExecOutcome;

fn format_cell(val: &Value) -> String {
    match val {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

pub(super) fn exec_builtin_render_table(args: &Value) -> ToolExecOutcome {
    let Some(rows_arr) = args.get("rows").and_then(|v| v.as_array()) else {
        return ToolExecOutcome::ValidationError("rows must be an array".to_string());
    };
    let format = args
        .get("format")
        .and_then(|v| v.as_str())
        .unwrap_or("markdown");

    let mut columns: Vec<String> = match args.get("columns").and_then(|v| v.as_array()) {
        Some(arr) => arr
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        None => Vec::new(),
    };
    if columns.is_empty() {
        let mut seen = HashSet::new();
        for row in rows_arr {
            if let Some(obj) = row.as_object() {
                for k in obj.keys() {
                    if seen.insert(k.clone()) {
                        columns.push(k.clone());
                    }
                }
            } else if let Some(arr) = row.as_array() {
                for idx in 0..arr.len() {
                    let col = format!("col_{}", idx + 1);
                    if seen.insert(col.clone()) {
                        columns.push(col);
                    }
                }
                break;
            }
        }
    }

    let matrix: Vec<Vec<String>> = rows_arr
        .iter()
        .map(|row| match row {
            Value::Object(map) => columns
                .iter()
                .map(|c| map.get(c).map(format_cell).unwrap_or_default())
                .collect(),
            Value::Array(arr) => (0..columns.len())
                .map(|i| arr.get(i).map(format_cell).unwrap_or_default())
                .collect(),
            other => vec![format_cell(other)],
        })
        .collect();

    let content = match format {
        "csv" => {
            let mut wtr = csv::Writer::from_writer(Vec::new());
            if !columns.is_empty()
                && let Err(e) = wtr.write_record(&columns)
            {
                return ToolExecOutcome::Error(format!("render_table_error: {e}"));
            }
            for row in &matrix {
                if let Err(e) = wtr.write_record(row) {
                    return ToolExecOutcome::Error(format!("render_table_error: {e}"));
                }
            }
            match wtr.into_inner() {
                Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                Err(e) => return ToolExecOutcome::Error(format!("render_table_error: {e}")),
            }
        }
        _ => {
            if columns.is_empty() {
                String::new()
            } else {
                let esc = |s: &str| s.replace('|', "\\|").replace(['\r', '\n'], " ");
                let mut lines = Vec::with_capacity(matrix.len() + 2);
                lines.push(format!(
                    "| {} |",
                    columns.iter().map(|c| esc(c)).collect::<Vec<_>>().join(" | ")
                ));
                lines.push(format!(
                    "| {} |",
                    columns.iter().map(|_| "---").collect::<Vec<_>>().join(" | ")
                ));
                for row in &matrix {
                    lines.push(format!(
                        "| {} |",
                        row.iter().map(|c| esc(c)).collect::<Vec<_>>().join(" | ")
                    ));
                }
                lines.join("\n")
            }
        }
    };

    ToolExecOutcome::Success(
        json!({
            "format": format,
            "content": content,
            "row_count": matrix.len(),
            "column_count": columns.len(),
        })
        .to_string(),
    )
}
