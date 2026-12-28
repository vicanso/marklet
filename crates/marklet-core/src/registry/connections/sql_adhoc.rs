use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::connections::{ConnectionAccess, ConnectionConfig, ConnectionKind};
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::registry::bash::validate_tool_args;
use crate::registry::ToolExecOutcome;

use super::sql_adhoc_ast::validate_and_rewrite_adhoc_sql;
use super::sql_drivers::run_driver_query;
pub use super::sql_introspect::{
    introspect_live_sql_schema, IntrospectedColumn, IntrospectedTable, SqlIntrospectResult,
};
use super::{redact_json_strings, resolve_connection_secret_str, SourceRecord, ToolCallCollector};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SqlCallTraceMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executed_sql: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_applied: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_preview: Option<Value>,
}

pub fn describe_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "tables": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Optional allowlisted table names to inspect; defaults to all allowlisted tables."
            }
        },
        "additionalProperties": false
    })
}

pub fn query_input_schema() -> Value {
    json!({
        "type": "object",
        "required": ["sql"],
        "properties": {
            "sql": {
                "type": "string",
                "description": "Single read-only SELECT SQL query against allowlisted tables and columns."
            }
        },
        "additionalProperties": false
    })
}

pub async fn execute_adhoc_describe(
    conn: &ConnectionConfig,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> ToolExecOutcome {
    let normalized_args = if args.is_null() {
        json!({})
    } else {
        args.clone()
    };
    if let Err(err) = validate_tool_args(&describe_input_schema(), &normalized_args) {
        return ToolExecOutcome::ValidationError(err);
    }
    if !conn.is_adhoc_enabled() {
        return ToolExecOutcome::Error(format!(
            "adhoc_not_enabled: connection '{}' does not have read-only ad-hoc SQL enabled",
            conn.name
        ));
    }
    let Some(adhoc) = &conn.adhoc else {
        return ToolExecOutcome::Error(format!(
            "adhoc_not_enabled: connection '{}' has no adhoc configuration",
            conn.name
        ));
    };

    let requested: Option<HashSet<String>> = normalized_args
        .get("tables")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        });

    let mut allowlisted_tables = Vec::new();
    let mut db_filter = HashSet::new();
    for (tbl_name, tbl_cfg) in &adhoc.tables {
        let lower = tbl_name.to_ascii_lowercase();
        if let Some(req) = &requested
            && !req.contains(&lower)
        {
            continue;
        }
        db_filter.insert(lower);
        if let Some((_, short)) = tbl_name.split_once('.') {
            db_filter.insert(short.to_ascii_lowercase());
        }
        allowlisted_tables.push((tbl_name, tbl_cfg));
    }

    let Some(driver) = conn.driver else {
        return ToolExecOutcome::Error(format!(
            "invalid_connection: sql connection '{}' has no driver",
            conn.name
        ));
    };

    if allowlisted_tables.is_empty() {
        let out = SqlIntrospectResult {
            dialect: driver.as_str().to_string(),
            tables: Vec::new(),
        };
        return match serde_json::to_string(&out) {
            Ok(s) => ToolExecOutcome::Success(s),
            Err(e) => ToolExecOutcome::Error(format!("failed to serialize describe result: {e}")),
        };
    }

    let live = match introspect_live_sql_schema(
        conn,
        Some(&db_filter),
        workspace_dir,
        resolver,
        redactor,
    )
    .await
    {
        Ok(res) => res,
        Err(e) => return ToolExecOutcome::Error(e),
    };

    let mut out_tables = Vec::with_capacity(allowlisted_tables.len());
    for (tbl_name, tbl_cfg) in allowlisted_tables {
        let live_table = live.tables.iter().find(|lt| {
            lt.name.eq_ignore_ascii_case(tbl_name)
                || lt
                    .name
                    .rsplit_once('.')
                    .is_some_and(|(_, short)| short.eq_ignore_ascii_case(tbl_name))
                || tbl_name
                    .rsplit_once('.')
                    .is_some_and(|(_, short)| lt.name.eq_ignore_ascii_case(short))
        });

        let cols = if tbl_cfg.allows_all_columns() {
            live_table.map(|lt| lt.columns.clone()).unwrap_or_default()
        } else {
            let mut filtered_cols = Vec::new();
            for entry in tbl_cfg.allowed_column_entries() {
                let matched_live = live_table.and_then(|lt| {
                    lt.columns
                        .iter()
                        .find(|lc| lc.name.eq_ignore_ascii_case(entry.name()))
                });
                match matched_live {
                    Some(lc) => filtered_cols.push(IntrospectedColumn {
                        name: lc.name.clone(),
                        data_type: lc.data_type.clone(),
                        description: entry.description().map(str::to_string),
                        missing: false,
                    }),
                    None => filtered_cols.push(IntrospectedColumn {
                        name: entry.name().to_string(),
                        data_type: "UNKNOWN".to_string(),
                        description: entry.description().map(str::to_string),
                        missing: true,
                    }),
                }
            }
            filtered_cols
        };

        out_tables.push(IntrospectedTable {
            name: tbl_name.clone(),
            description: tbl_cfg.description.clone(),
            columns: cols,
        });
    }

    let result = SqlIntrospectResult {
        dialect: live.dialect,
        tables: out_tables,
    };
    match serde_json::to_string(&result) {
        Ok(s) => ToolExecOutcome::Success(s),
        Err(e) => ToolExecOutcome::Error(format!("failed to serialize describe result: {e}")),
    }
}

pub async fn execute_adhoc_query(
    conn: &ConnectionConfig,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    collector: &ToolCallCollector,
) -> (ToolExecOutcome, Option<SqlCallTraceMeta>) {
    if let Err(err) = validate_tool_args(&query_input_schema(), args) {
        return (ToolExecOutcome::ValidationError(err), None);
    }
    if conn.kind != ConnectionKind::Sql || !conn.is_adhoc_enabled() {
        return (
            ToolExecOutcome::Error(format!(
                "adhoc_not_enabled: connection '{}' does not allow ad-hoc SQL queries",
                conn.name
            )),
            None,
        );
    }
    let Some(driver) = conn.driver else {
        return (
            ToolExecOutcome::Error(format!(
                "invalid_connection: sql connection '{}' has no driver",
                conn.name
            )),
            None,
        );
    };
    let Some(adhoc) = &conn.adhoc else {
        return (
            ToolExecOutcome::Error(format!(
                "adhoc_not_enabled: connection '{}' has no adhoc configuration",
                conn.name
            )),
            None,
        );
    };

    let raw_sql = args.get("sql").and_then(|v| v.as_str()).unwrap_or("");
    let max_rows = conn.effective_max_rows();
    let validated = match validate_and_rewrite_adhoc_sql(raw_sql, driver, adhoc, max_rows) {
        Ok(v) => v,
        Err(reason) => return (ToolExecOutcome::Error(reason), None),
    };

    let raw_url = conn.url.as_deref().unwrap_or("");
    let resolved_url = match resolve_connection_secret_str(raw_url, resolver, redactor) {
        Ok(u) => u,
        Err(e) => {
            return (
                ToolExecOutcome::Error(format!("connection_secret_error: {e}")),
                None,
            )
        }
    };

    let stmt_timeout_ms = conn.effective_statement_timeout_ms();
    let conn_timeout_ms = conn.effective_timeout_ms();
    let output = match tokio::time::timeout(
        Duration::from_millis(conn_timeout_ms),
        run_driver_query(
            driver,
            workspace_dir,
            &resolved_url,
            &validated.executed_sql,
            &[],
            max_rows,
            stmt_timeout_ms,
            ConnectionAccess::Read,
        ),
    )
    .await
    {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => return (ToolExecOutcome::Error(redactor.redact_str(&e)), None),
        Err(_) => {
            return (
                ToolExecOutcome::Error(format!(
                    "sql_timeout: query on '{}' timed out after {conn_timeout_ms}ms",
                    conn.name
                )),
                None,
            )
        }
    };

    let redacted_rows = redact_json_strings(Value::Array(output.rows), redactor);
    let rows_slice = redacted_rows.as_array().map(Vec::as_slice).unwrap_or(&[]);
    let row_count = rows_slice.len();
    let preview = Value::Array(rows_slice.iter().take(20).cloned().collect());
    let redacted_sql = redactor.redact_str(&validated.executed_sql);

    let source_id = collector.emit_source(SourceRecord {
        kind: "sql".to_string(),
        connection: Some(conn.name.clone()),
        statement: Some(redacted_sql.clone()),
        row_count: Some(row_count),
        truncated: Some(output.truncated),
        limit_applied: Some(validated.limit_applied),
        ..Default::default()
    });

    let trace_meta = SqlCallTraceMeta {
        executed_sql: Some(redacted_sql.clone()),
        limit_applied: Some(validated.limit_applied),
        row_count: Some(row_count),
        result_preview: Some(preview),
    };

    let payload = json!({
        "columns": output.columns,
        "rows": redacted_rows,
        "row_count": row_count,
        "truncated": output.truncated,
        "limit_applied": validated.limit_applied,
        "executed_sql": redacted_sql,
        "source_id": source_id,
    });
    match serde_json::to_string(&payload) {
        Ok(s) => (ToolExecOutcome::Success(s), Some(trace_meta)),
        Err(e) => (
            ToolExecOutcome::Error(format!("failed to serialize sql result: {e}")),
            None,
        ),
    }
}
