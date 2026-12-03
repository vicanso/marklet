use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

use crate::config::connections::{ConnectionAccess, ConnectionConfig, ConnectionKind, SqlDriver};
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::sql_check::{scan_and_rewrite_sql, validate_sql_ast, SqlAstError};
use crate::config::tools::ToolConfig;
use crate::registry::bash::{validate_tool_args, ToolExecOutcome};

use super::sql_drivers::run_driver_query;
use super::{emit_source, redact_json_strings, resolve_connection_secret_str, SourceRecord};

pub async fn execute_sql_tool(
    config: &ToolConfig,
    conn_opt: Option<&ConnectionConfig>,
    args: &Value,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> ToolExecOutcome {
    let effective_params = config.effective_parameters();
    if let Err(err) = validate_tool_args(&effective_params, args) {
        return ToolExecOutcome::ValidationError(err);
    }
    let Some(conn) = conn_opt else {
        let cname = config.connection.as_deref().unwrap_or("<missing>");
        return ToolExecOutcome::Error(format!(
            "unknown_connection: SQL tool `{}` references unknown connection '{cname}'",
            config.name
        ));
    };
    if conn.kind != ConnectionKind::Sql {
        return ToolExecOutcome::Error(format!(
            "connection_kind_mismatch: SQL tool `{}` requires sql connection, got '{}'",
            config.name,
            conn.kind.as_str()
        ));
    }
    let Some(driver) = conn.driver else {
        return ToolExecOutcome::Error(format!(
            "invalid_connection: sql connection '{}' has no driver",
            conn.name
        ));
    };
    let raw_query = config.query.as_deref().unwrap_or("");
    if raw_query.trim().is_empty() {
        return ToolExecOutcome::Error(format!(
            "invalid_tool_config: SQL tool `{}` has empty query",
            config.name
        ));
    }
    if raw_query.contains("{{") {
        return ToolExecOutcome::Error(format!(
            "sql_template_interpolation: SQL tool `{}` query contains `{{{{`",
            config.name
        ));
    }

    let allow_write = conn.access == ConnectionAccess::ReadWrite;
    if let Err(err) = validate_sql_ast(raw_query, driver, allow_write) {
        return match err {
            SqlAstError::ParseError(m) => ToolExecOutcome::Error(format!("sql_parse_error: {m}")),
            SqlAstError::WriteOnReadConnection(m) => {
                ToolExecOutcome::Error(format!("sql_write_on_read_connection: {m}"))
            }
        };
    }

    let rewritten = scan_and_rewrite_sql(raw_query, driver);
    let Some(args_obj) = args.as_object() else {
        return ToolExecOutcome::ValidationError(
            "tool arguments must be a JSON object".to_string(),
        );
    };
    let mut bind_values = Vec::new();
    let bind_order = match driver {
        SqlDriver::Postgres => &rewritten.unique_params,
        SqlDriver::Sqlite | SqlDriver::Mysql => &rewritten.positional_params,
    };
    for name in bind_order {
        let Some(val) = args_obj.get(name) else {
            return ToolExecOutcome::ValidationError(format!(
                "missing required SQL parameter ':{name}'"
            ));
        };
        bind_values.push(val.clone());
    }

    let raw_url = conn.url.as_deref().unwrap_or("");
    let resolved_url = match resolve_connection_secret_str(raw_url, resolver, redactor) {
        Ok(u) => u,
        Err(e) => return ToolExecOutcome::Error(format!("connection_secret_error: {e}")),
    };
    let max_rows = conn.effective_max_rows();
    let stmt_timeout_ms = conn.effective_statement_timeout_ms();
    let conn_timeout_ms = conn
        .effective_timeout_ms()
        .max(config.timeout_ms.min(conn.effective_timeout_ms()));

    let exec_res = tokio::time::timeout(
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
    .await;

    let output = match exec_res {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => return ToolExecOutcome::Error(redactor.redact_str(&e)),
        Err(_) => {
            return ToolExecOutcome::Error(format!(
                "sql_timeout: query on '{}' timed out after {conn_timeout_ms}ms",
                conn.name
            ));
        }
    };

    let redacted_rows = redact_json_strings(Value::Array(output.rows), redactor);
    let redacted_params = redact_json_strings(args.clone(), redactor);
    let row_count = redacted_rows.as_array().map(|a| a.len()).unwrap_or(0);
    let source_id = emit_source(SourceRecord {
        kind: "sql".to_string(),
        connection: Some(conn.name.clone()),
        statement: Some(redactor.redact_str(raw_query.trim())),
        params: Some(redacted_params),
        row_count: Some(row_count),
        truncated: Some(output.truncated),
        limit_applied: Some(output.truncated),
        ..Default::default()
    });

    let payload = json!({
        "columns": output.columns,
        "rows": redacted_rows,
        "row_count": row_count,
        "truncated": output.truncated,
        "source_id": source_id,
    });
    match serde_json::to_string(&payload) {
        Ok(s) => ToolExecOutcome::Success(s),
        Err(e) => ToolExecOutcome::Error(format!("failed to serialize sql result: {e}")),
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
