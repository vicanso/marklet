use std::collections::HashSet;

use serde_json::{json, Value};

use crate::registry::bash::ToolExecOutcome;

const DEFAULT_TABLE_MAX_ROWS: usize = 50;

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
    let max_rows = args
        .get("max_rows")
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).max(1))
        .unwrap_or(DEFAULT_TABLE_MAX_ROWS);
    let truncated = rows_arr.len() > max_rows;
    let sliced = if truncated {
        &rows_arr[..max_rows]
    } else {
        rows_arr.as_slice()
    };

    let mut columns: Vec<String> = match args.get("columns").and_then(|v| v.as_array()) {
        Some(arr) => arr
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        None => Vec::new(),
    };
    if columns.is_empty() {
        let mut seen = HashSet::new();
        for row in sliced {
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

    let matrix: Vec<Vec<String>> = sliced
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

    let markdown = if columns.is_empty() {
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
    };

    ToolExecOutcome::Success(
        json!({
            "markdown": markdown,
            "truncated": truncated,
        })
        .to_string(),
    )
}
