use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

use crate::config::connections::{ConnectionAccess, ConnectionConfig, ConnectionKind, SqlDriver};
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::sql_check::{scan_and_rewrite_sql, validate_sql_ast, SqlAstError};
use crate::config::tools::ToolConfig;
use crate::registry::bash::{validate_tool_args, ToolExecOutcome};

use super::sql_adhoc::SqlCallTraceMeta;
use super::sql_drivers::run_driver_query;
use super::{redact_json_strings, resolve_connection_secret_str, SourceRecord, ToolCallCollector};

pub(crate) struct SqlRawOutput {
    pub(crate) columns: Vec<Value>,
    pub(crate) rows: Value,
    pub(crate) row_count: usize,
    pub(crate) truncated: bool,
    pub(crate) redacted_statement: String,
    pub(crate) redacted_params: Value,
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_sql_raw(
    conn: &ConnectionConfig,
    raw_query: &str,
    params_val: &Value,
    workspace_dir: &Path,
    timeout_cap_ms: Option<u64>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<SqlRawOutput, String> {
    if conn.kind != ConnectionKind::Sql {
        return Err(format!(
            "connection_kind_mismatch: expected sql connection, got '{}'",
            conn.kind.as_str()
        ));
    }
    let driver = conn.driver.ok_or_else(|| {
        format!("invalid_connection: sql connection '{}' has no driver", conn.name)
    })?;
    if raw_query.trim().is_empty() {
        return Err("invalid_tool_config: SQL query must not be empty".to_string());
    }
    let allow_write = conn.access == ConnectionAccess::ReadWrite;
    if let Err(err) = validate_sql_ast(raw_query, driver, allow_write) {
        return match err {
            SqlAstError::ParseError(m) => Err(format!("sql_parse_error: {m}")),
            SqlAstError::WriteOnReadConnection(m) => {
                Err(format!("sql_write_on_read_connection: {m}"))
            }
        };
    }

    let rewritten = scan_and_rewrite_sql(raw_query, driver);
    let empty_map = serde_json::Map::new();
    let args_obj = match params_val {
        Value::Null => &empty_map,
        Value::Object(map) => map,
        _ => return Err("validation_error: SQL params must be a JSON object".to_string()),
    };
    let mut bind_values = Vec::new();
    let bind_order = match driver {
        SqlDriver::Postgres => &rewritten.unique_params,
        SqlDriver::Sqlite | SqlDriver::Mysql => &rewritten.positional_params,
    };
    for name in bind_order {
        let Some(val) = args_obj.get(name) else {
            return Err(format!("validation_error: missing required SQL parameter ':{name}'"));
        };
        bind_values.push(val.clone());
    }

    let raw_url = conn.url.as_deref().unwrap_or("");
    let resolved_url = resolve_connection_secret_str(raw_url, resolver, redactor)
        .map_err(|e| format!("connection_secret_error: {e}"))?;
    let max_rows = conn.effective_max_rows();
    let stmt_timeout_ms = conn.effective_statement_timeout_ms();
    let conn_timeout_ms = match timeout_cap_ms {
        Some(cap) => conn.effective_timeout_ms().max(cap.min(conn.effective_timeout_ms())),
        None => conn.effective_timeout_ms(),
    };

    let output = tokio::time::timeout(
        Duration::from_millis(conn_timeout_ms),
        run_driver_query(
            driver,
            workspace_dir,
            &resolved_url,
            &rewritten.rewritten,
            &bind_values,
            max_rows,
            stmt_timeout_ms,
            conn.access,
        ),
    )
    .await
    .map_err(|_| {
        format!(
            "sql_timeout: query on '{}' timed out after {conn_timeout_ms}ms",
            conn.name
        )
    })?
    .map_err(|e| redactor.redact_str(&e))?;

    let redacted_rows = redact_json_strings(Value::Array(output.rows), redactor);
    let redacted_params = redact_json_strings(params_val.clone(), redactor);
    let row_count = redacted_rows.as_array().map(|a| a.len()).unwrap_or(0);

    Ok(SqlRawOutput {
        columns: output.columns,
        rows: redacted_rows,
        row_count,
        truncated: output.truncated,
        redacted_statement: redactor.redact_str(raw_query.trim()),
        redacted_params,
    })
}

pub async fn execute_sql_tool(
    config: &ToolConfig,
    conn_opt: Option<&ConnectionConfig>,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> ToolExecOutcome {
    execute_sql_tool_detailed(config, conn_opt, args, workspace_dir, resolver, redactor, None)
        .await
        .0
}

pub async fn execute_sql_tool_detailed(
    config: &ToolConfig,
    conn_opt: Option<&ConnectionConfig>,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    collector: Option<&ToolCallCollector>,
) -> (ToolExecOutcome, Option<SqlCallTraceMeta>) {
    let effective_params = config.effective_parameters();
    if let Err(err) = validate_tool_args(&effective_params, args) {
        return (ToolExecOutcome::ValidationError(err), None);
    }
    let Some(conn) = conn_opt else {
        let cname = config.connection.as_deref().unwrap_or("<missing>");
        return (
            ToolExecOutcome::Error(format!(
                "unknown_connection: SQL tool `{}` references unknown connection '{cname}'",
                config.name
            )),
            None,
        );
    };
    if conn.kind != ConnectionKind::Sql {
        return (
            ToolExecOutcome::Error(format!(
                "connection_kind_mismatch: SQL tool `{}` requires sql connection, got '{}'",
                config.name,
                conn.kind.as_str()
            )),
            None,
        );
    }
    let raw_query = config.query.as_deref().unwrap_or("");
    if raw_query.trim().is_empty() {
        return (
            ToolExecOutcome::Error(format!(
                "invalid_tool_config: SQL tool `{}` has empty query",
                config.name
            )),
            None,
        );
    }
    if raw_query.contains("{{") {
        return (
            ToolExecOutcome::Error(format!(
                "sql_template_interpolation: SQL tool `{}` query contains `{{{{`",
                config.name
            )),
            None,
        );
    }

    let out = match execute_sql_raw(
        conn,
        raw_query,
        args,
        workspace_dir,
        Some(config.timeout_ms),
        resolver,
        redactor,
    )
    .await
    {
        Ok(o) => o,
        Err(e) if e.starts_with("validation_error: ") => {
            return (
                ToolExecOutcome::ValidationError(
                    e.trim_start_matches("validation_error: ").to_string(),
                ),
                None,
            );
        }
        Err(e) => return (ToolExecOutcome::Error(e), None),
    };

    let src = SourceRecord {
        kind: "sql".to_string(),
        connection: Some(conn.name.clone()),
        statement: Some(out.redacted_statement.clone()),
        params: Some(out.redacted_params),
        row_count: Some(out.row_count),
        truncated: Some(out.truncated),
        limit_applied: Some(out.truncated),
        ..Default::default()
    };
    let source_id = collector
        .map(|c| c.emit_source(src))
        .unwrap_or_else(|| "S1".to_string());

    let preview = out
        .rows
        .as_array()
        .map(|arr| Value::Array(arr.iter().take(5).cloned().collect()));
    let trace_meta = SqlCallTraceMeta {
        executed_sql: Some(out.redacted_statement),
        limit_applied: Some(out.truncated),
        row_count: Some(out.row_count),
        result_preview: preview,
    };

    let payload = json!({
        "columns": out.columns,
        "rows": out.rows,
        "row_count": out.row_count,
        "truncated": out.truncated,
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

pub async fn test_sql_connection(
    workspace_dir: &Path,
    conn: &ConnectionConfig,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<Value, String> {
    let driver = conn
        .driver
        .ok_or_else(|| "sql connection missing driver".to_string())?;
    let raw_url = conn
        .url
        .as_deref()
        .ok_or_else(|| "sql connection missing url".to_string())?;
    let resolved_url = resolve_connection_secret_str(raw_url, resolver, redactor)?;
    let timeout_ms = conn.effective_timeout_ms();
    let stmt_timeout_ms = conn.effective_statement_timeout_ms();
    tokio::time::timeout(
        Duration::from_millis(timeout_ms),
        run_driver_query(
            driver,
            workspace_dir,
            &resolved_url,
            "SELECT 1 AS ok",
            &[],
            1,
            stmt_timeout_ms,
            ConnectionAccess::Read,
        ),
    )
    .await
    .map_err(|_| format!("sql connection '{}' timed out after {timeout_ms}ms", conn.name))?
    .map_err(|e| redactor.redact_str(&e))?;

    Ok(json!({
        "ok": true,
        "kind": "sql",
        "driver": driver.as_str(),
        "message": "connected"
    }))
}
