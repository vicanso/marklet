use std::path::Path;
use std::str::FromStr;
use std::time::{Duration, Instant};

use futures::TryStreamExt;
use serde_json::{json, Value};
use sqlx::mysql::{MySqlConnectOptions, MySqlConnection};
use sqlx::postgres::{PgConnectOptions, PgConnection};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::{AssertSqlSafe, Column, Connection, Executor, SqlSafeStr, Statement, TypeInfo};

use crate::config::connections::{
    resolve_sqlite_target, ConnectionAccess, ResolvedSqliteTarget, SqlDriver,
};

use super::sql_decode::{
    bind_mysql, bind_pg, bind_sqlite, collect_columns_mysql, collect_columns_pg,
    collect_columns_sqlite, decode_mysql_row, decode_pg_row, decode_sqlite_row,
};

pub(super) struct SqlQueryOutput {
    pub(super) columns: Vec<Value>,
    pub(super) rows: Vec<Value>,
    pub(super) truncated: bool,
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_driver_query(
    driver: SqlDriver,
    workspace_dir: &Path,
    resolved_url: &str,
    sql: &str,
    bind_values: &[Value],
    max_rows: usize,
    stmt_timeout_ms: u64,
    access: ConnectionAccess,
) -> Result<SqlQueryOutput, String> {
    match driver {
        SqlDriver::Sqlite => {
            run_sqlite_query(
                workspace_dir,
                resolved_url,
                sql,
                bind_values,
                max_rows,
                stmt_timeout_ms,
                access,
            )
            .await
        }
        SqlDriver::Postgres => {
            run_pg_query(
                resolved_url,
                sql,
                bind_values,
                max_rows,
                stmt_timeout_ms,
                access,
            )
            .await
        }
        SqlDriver::Mysql => {
            run_mysql_query(
                resolved_url,
                sql,
                bind_values,
                max_rows,
                stmt_timeout_ms,
                access,
            )
            .await
        }
    }
}

async fn run_sqlite_query(
    workspace_dir: &Path,
    resolved_url: &str,
    sql: &str,
    bind_values: &[Value],
    max_rows: usize,
    stmt_timeout_ms: u64,
    access: ConnectionAccess,
) -> Result<SqlQueryOutput, String> {
    let target = resolve_sqlite_target(workspace_dir, resolved_url)?;
    let read_only = access == ConnectionAccess::Read;
    let opts = match target {
        ResolvedSqliteTarget::Memory => {
            SqliteConnectOptions::from_str(":memory:").map_err(|e| e.to_string())?
        }
        ResolvedSqliteTarget::File(path) => {
            if read_only && !path.exists() {
                return Err(format!(
                    "sqlite_error: database file '{}' does not exist",
                    path.display()
                ));
            }
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(!read_only)
                .read_only(read_only)
                .busy_timeout(Duration::from_millis(stmt_timeout_ms))
        }
    };
    let mut conn = SqliteConnection::connect_with(&opts)
        .await
        .map_err(|e| format!("sqlite_connect_error: {e}"))?;
    if read_only {
        sqlx::query("PRAGMA query_only = ON;")
            .execute(&mut conn)
            .await
            .map_err(|e| format!("sqlite_pragma_error: {e}"))?;
        sqlx::query("BEGIN")
            .execute(&mut conn)
            .await
            .map_err(|e| format!("sqlite_tx_error: {e}"))?;
    }
    let deadline = Instant::now() + Duration::from_millis(stmt_timeout_ms);
    {
        let mut handle = conn
            .lock_handle()
            .await
            .map_err(|e| format!("sqlite_handle_error: {e}"))?;
        handle.set_progress_handler(1000, move || Instant::now() < deadline);
    }

    let mut q = sqlx::query(AssertSqlSafe(sql.to_string()));
    for v in bind_values {
        q = bind_sqlite(q, v);
    }
    let mut rows_json = Vec::new();
    let mut columns_meta: Option<Vec<Value>> = None;
    let mut truncated = false;
    {
        let mut stream = q.fetch(&mut conn);
        while let Some(row) = stream.try_next().await.map_err(|e| {
            if Instant::now() >= deadline {
                format!("sql_timeout: sqlite query exceeded {stmt_timeout_ms}ms: {e}")
            } else {
                format!("sql_execution_error: {e}")
            }
        })? {
            if columns_meta.is_none() {
                columns_meta = Some(collect_columns_sqlite(&row));
            }
            if rows_json.len() >= max_rows {
                truncated = true;
                break;
            }
            rows_json.push(decode_sqlite_row(&row));
        }
    }
    if let Ok(mut handle) = conn.lock_handle().await {
        handle.remove_progress_handler();
    }
    let columns = match columns_meta {
        Some(c) => c,
        None => match (&mut conn)
            .prepare(AssertSqlSafe(sql.to_string()).into_sql_str())
            .await
        {
            Ok(stmt) => stmt
                .columns()
                .iter()
                .map(|c| json!({ "name": c.name(), "type": c.type_info().name() }))
                .collect(),
            Err(_) => Vec::new(),
        },
    };
    if read_only {
        let _ = sqlx::query("ROLLBACK").execute(&mut conn).await;
    }
    Ok(SqlQueryOutput {
        columns,
        rows: rows_json,
        truncated,
    })
}

async fn run_pg_query(
    resolved_url: &str,
    sql: &str,
    bind_values: &[Value],
    max_rows: usize,
    stmt_timeout_ms: u64,
    access: ConnectionAccess,
) -> Result<SqlQueryOutput, String> {
    let opts = PgConnectOptions::from_str(resolved_url)
        .map_err(|e| format!("postgres_url_error: {e}"))?;
    let mut conn = PgConnection::connect_with(&opts)
        .await
        .map_err(|e| format!("postgres_connect_error: {e}"))?;
    let mut tx = conn
        .begin()
        .await
        .map_err(|e| format!("postgres_tx_error: {e}"))?;
    if access == ConnectionAccess::Read {
        sqlx::query("SET TRANSACTION READ ONLY")
            .execute(&mut *tx)
            .await
            .map_err(|e| format!("postgres_readonly_error: {e}"))?;
    }
    sqlx::query(AssertSqlSafe(format!(
        "SET LOCAL statement_timeout = {stmt_timeout_ms}"
    )))
    .execute(&mut *tx)
    .await
    .map_err(|e| format!("postgres_timeout_error: {e}"))?;

    let mut q = sqlx::query(AssertSqlSafe(sql.to_string()));
    for v in bind_values {
        q = bind_pg(q, v);
    }
    let mut rows_json = Vec::new();
    let mut columns_meta: Option<Vec<Value>> = None;
    let mut truncated = false;
    {
        let mut stream = q.fetch(&mut *tx);
        while let Some(row) = stream
            .try_next()
            .await
            .map_err(|e| format!("sql_execution_error: {e}"))?
        {
            if columns_meta.is_none() {
                columns_meta = Some(collect_columns_pg(&row));
            }
            if rows_json.len() >= max_rows {
                truncated = true;
                break;
            }
            rows_json.push(decode_pg_row(&row));
        }
    }
    let columns = match columns_meta {
        Some(c) => c,
        None => match (&mut *tx)
            .prepare(AssertSqlSafe(sql.to_string()).into_sql_str())
            .await
        {
            Ok(stmt) => stmt
                .columns()
                .iter()
                .map(|c| json!({ "name": c.name(), "type": c.type_info().name() }))
                .collect(),
            Err(_) => Vec::new(),
        },
    };
    tx.commit()
        .await
        .map_err(|e| format!("postgres_commit_error: {e}"))?;
    Ok(SqlQueryOutput {
        columns,
        rows: rows_json,
        truncated,
    })
}

async fn run_mysql_query(
    resolved_url: &str,
    sql: &str,
    bind_values: &[Value],
    max_rows: usize,
    stmt_timeout_ms: u64,
    access: ConnectionAccess,
) -> Result<SqlQueryOutput, String> {
    let opts = MySqlConnectOptions::from_str(resolved_url)
        .map_err(|e| format!("mysql_url_error: {e}"))?;
    let mut conn = MySqlConnection::connect_with(&opts)
        .await
        .map_err(|e| format!("mysql_connect_error: {e}"))?;
    let _ = sqlx::query(AssertSqlSafe(format!(
        "SET SESSION max_execution_time = {stmt_timeout_ms}"
    )))
    .execute(&mut conn)
    .await;
    let start_sql = if access == ConnectionAccess::Read {
        "START TRANSACTION READ ONLY"
    } else {
        "START TRANSACTION"
    };
    sqlx::query(start_sql)
        .execute(&mut conn)
        .await
        .map_err(|e| format!("mysql_tx_error: {e}"))?;

    let mut q = sqlx::query(AssertSqlSafe(sql.to_string()));
    for v in bind_values {
        q = bind_mysql(q, v);
    }
    let mut rows_json = Vec::new();
    let mut columns_meta: Option<Vec<Value>> = None;
    let mut truncated = false;
    {
        let mut stream = q.fetch(&mut conn);
        while let Some(row) = stream
            .try_next()
            .await
            .map_err(|e| format!("sql_execution_error: {e}"))?
        {
            if columns_meta.is_none() {
                columns_meta = Some(collect_columns_mysql(&row));
            }
            if rows_json.len() >= max_rows {
                truncated = true;
                break;
            }
            rows_json.push(decode_mysql_row(&row));
        }
    }
    let columns = match columns_meta {
        Some(c) => c,
        None => match (&mut conn)
            .prepare(AssertSqlSafe(sql.to_string()).into_sql_str())
            .await
        {
            Ok(stmt) => stmt
                .columns()
                .iter()
                .map(|c| json!({ "name": c.name(), "type": c.type_info().name() }))
                .collect(),
            Err(_) => Vec::new(),
        },
    };
    let _ = sqlx::query("COMMIT").execute(&mut conn).await;
    Ok(SqlQueryOutput {
        columns,
        rows: rows_json,
        truncated,
    })
}
