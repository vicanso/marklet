use std::path::Path;
#[cfg(feature = "sql-remote")]
use std::str::FromStr;
use std::time::Duration;

#[cfg(feature = "sql-remote")]
use futures::TryStreamExt;
use serde_json::{json, Value};
#[cfg(feature = "sql-remote")]
use sqlx::mysql::{MySqlConnectOptions, MySqlConnection};
#[cfg(feature = "sql-remote")]
use sqlx::postgres::{PgConnectOptions, PgConnection};
#[cfg(feature = "sql-remote")]
use sqlx::{AssertSqlSafe, Column, Connection, Executor, SqlSafeStr, Statement, TypeInfo};
use turso_sdk_kit::rsapi::{
    TursoConnection, TursoDatabase, TursoDatabaseConfig, TursoError, TursoStatusCode,
};

use crate::config::connections::{
    resolve_sqlite_target, ConnectionAccess, ResolvedSqliteTarget, SqlDriver,
};

#[cfg(feature = "sql-remote")]
use super::sql_decode::{
    bind_mysql, bind_pg, collect_columns_mysql, collect_columns_pg, decode_mysql_row,
    decode_pg_row,
};
use super::sql_decode::{decode_turso_value, json_to_turso_value};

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
            #[cfg(feature = "sql-remote")]
            {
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
            #[cfg(not(feature = "sql-remote"))]
            {
                Err(
                    "postgres_not_enabled: PostgreSQL SQL connections require building with the `sql-remote` Cargo feature"
                        .to_string(),
                )
            }
        }
        SqlDriver::Mysql => {
            #[cfg(feature = "sql-remote")]
            {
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
            #[cfg(not(feature = "sql-remote"))]
            {
                Err(
                    "mysql_not_enabled: MySQL SQL connections require building with the `sql-remote` Cargo feature"
                        .to_string(),
                )
            }
        }
    }
}

fn exec_turso_sync(conn: &TursoConnection, sql: &str, err_prefix: &str) -> Result<(), String> {
    let mut stmt = conn
        .prepare_single(sql)
        .map_err(|e| format!("{err_prefix}: {e}"))?;
    stmt.execute(None)
        .map_err(|e| format!("{err_prefix}: {e}"))?;
    Ok(())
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
    let (path_str, is_file) = match target {
        ResolvedSqliteTarget::Memory => (":memory:".to_string(), false),
        ResolvedSqliteTarget::File(path) => {
            if read_only && !path.exists() {
                return Err(format!(
                    "sqlite_error: database file '{}' does not exist",
                    path.display()
                ));
            }
            if !read_only && let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            (path.to_string_lossy().to_string(), true)
        }
    };

    let sql_owned = sql.to_string();
    let binds_owned = bind_values.to_vec();

    tokio::task::spawn_blocking(move || {
        let db = TursoDatabase::new(TursoDatabaseConfig {
            path: path_str,
            experimental_features: None,
            async_io: false,
            encryption: None,
            vfs: turso::IoBackend::Default,
            io: None,
            db_file: None,
            page_codec: None,
            open_flags: if read_only && is_file {
                turso::core::OpenFlags::ReadOnly
            } else {
                turso::core::OpenFlags::default()
            },
        });
        let _ = db
            .open()
            .map_err(|e| format!("sqlite_connect_error: {e}"))?;
        let conn = db
            .connect()
            .map_err(|e| format!("sqlite_connect_error: {e}"))?;
        conn.set_busy_timeout(Duration::from_millis(stmt_timeout_ms));
        conn.set_query_timeout(Duration::from_millis(stmt_timeout_ms));

        if read_only {
            exec_turso_sync(&conn, "PRAGMA query_only = 1", "sqlite_pragma_error")?;
            exec_turso_sync(&conn, "BEGIN", "sqlite_tx_error")?;
        }

        let mut stmt = conn.prepare_single(&sql_owned).map_err(|e| match e {
            TursoError::Interrupt(m) => {
                format!("sql_timeout: sqlite query exceeded {stmt_timeout_ms}ms: {m}")
            }
            other => format!("sql_execution_error: {other}"),
        })?;
        for (idx, v) in binds_owned.iter().enumerate() {
            stmt.bind_positional(idx + 1, json_to_turso_value(v).into())
                .map_err(|e| format!("sql_execution_error: {e}"))?;
        }

        let col_count = stmt.column_count();
        let mut columns = Vec::with_capacity(col_count);
        let mut col_names = Vec::with_capacity(col_count);
        let mut col_decltypes = Vec::with_capacity(col_count);
        for idx in 0..col_count {
            let name = stmt
                .column_name(idx)
                .unwrap_or_else(|_| format!("col_{idx}"));
            let decl = stmt.column_decltype(idx);
            let type_label = decl
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("ANY")
                .to_string();
            columns.push(json!({ "name": name, "type": type_label }));
            col_names.push(name);
            col_decltypes.push(decl);
        }

        let mut rows_json = Vec::new();
        let mut truncated = false;
        loop {
            match stmt.step(None) {
                Ok(TursoStatusCode::Done) => break,
                Ok(TursoStatusCode::Row) => {
                    if rows_json.len() >= max_rows {
                        truncated = true;
                        break;
                    }
                    let mut map = serde_json::Map::new();
                    for idx in 0..col_count {
                        let decoded = match stmt.row_value(idx) {
                            Ok(raw) => decode_turso_value(
                                turso::Value::from(raw),
                                col_decltypes[idx].as_deref(),
                            ),
                            Err(_) => Value::Null,
                        };
                        map.insert(col_names[idx].clone(), decoded);
                    }
                    rows_json.push(Value::Object(map));
                }
                Ok(TursoStatusCode::Io) => {
                    if let Err(e) = stmt.run_io() {
                        drop(stmt);
                        if read_only {
                            let _ = exec_turso_sync(&conn, "ROLLBACK", "sqlite_tx_error");
                        }
                        let _ = conn.close();
                        return Err(format!("sql_execution_error: {e}"));
                    }
                }
                Err(TursoError::Interrupt(m)) => {
                    drop(stmt);
                    if read_only {
                        let _ = exec_turso_sync(&conn, "ROLLBACK", "sqlite_tx_error");
                    }
                    let _ = conn.close();
                    return Err(format!(
                        "sql_timeout: sqlite query exceeded {stmt_timeout_ms}ms: {m}"
                    ));
                }
                Err(e) => {
                    drop(stmt);
                    if read_only {
                        let _ = exec_turso_sync(&conn, "ROLLBACK", "sqlite_tx_error");
                    }
                    let _ = conn.close();
                    return Err(format!("sql_execution_error: {e}"));
                }
            }
        }
        drop(stmt);
        if read_only {
            let _ = exec_turso_sync(&conn, "ROLLBACK", "sqlite_tx_error");
        }
        let _ = conn.close();
        Ok(SqlQueryOutput {
            columns,
            rows: rows_json,
            truncated,
        })
    })
    .await
    .map_err(|e| format!("sql_execution_error: {e}"))?
}

#[cfg(feature = "sql-remote")]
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

#[cfg(feature = "sql-remote")]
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

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn read_only_sqlite_transaction_rejects_writes() {
        let dir = TempDir::new().unwrap();
        let ws = dir.path();
        let db_path = ws.join("orders.sqlite");
        {
            let seed_db = turso::Builder::new_local(db_path.to_str().unwrap())
                .build()
                .await
                .unwrap();
            let seed_conn = seed_db.connect().unwrap();
            seed_conn
                .execute(
                    "CREATE TABLE orders (id INTEGER PRIMARY KEY, note TEXT NOT NULL)",
                    (),
                )
                .await
                .unwrap();
            seed_conn
                .execute(
                    "INSERT INTO orders (id, note) VALUES (1, 'initial')",
                    (),
                )
                .await
                .unwrap();
        }

        // Bypass AST guard and execute mutating SQL directly through `run_driver_query`
        // under `ConnectionAccess::Read` (`OpenFlags::ReadOnly` + `PRAGMA query_only = ON` + `BEGIN ... ROLLBACK`).
        let insert_err = run_driver_query(
            SqlDriver::Sqlite,
            ws,
            "sqlite://orders.sqlite",
            "INSERT INTO orders (id, note) VALUES (99, 'mutated')",
            &[],
            10,
            5_000,
            ConnectionAccess::Read,
        )
        .await
        .err()
        .expect("INSERT must fail on read-only SQLite connection");
        let insert_lower = insert_err.to_lowercase();
        assert!(
            insert_err.contains("sql_execution_error:")
                && (insert_lower.contains("readonly") || insert_lower.contains("query_only")),
            "unexpected insert error: {insert_err}"
        );

        let pragma_err = run_driver_query(
            SqlDriver::Sqlite,
            ws,
            "sqlite://orders.sqlite",
            "PRAGMA user_version = 42",
            &[],
            10,
            5_000,
            ConnectionAccess::Read,
        )
        .await
        .err()
        .expect("mutating PRAGMA must fail on read-only SQLite connection");
        let pragma_lower = pragma_err.to_lowercase();
        assert!(
            pragma_err.contains("sql_execution_error:")
                && (pragma_lower.contains("readonly") || pragma_lower.contains("query_only")),
            "unexpected pragma error: {pragma_err}"
        );

        let verify = run_driver_query(
            SqlDriver::Sqlite,
            ws,
            "sqlite://orders.sqlite",
            "SELECT id, note FROM orders ORDER BY id",
            &[],
            10,
            5_000,
            ConnectionAccess::Read,
        )
        .await
        .expect("SELECT should still succeed");
        assert_eq!(verify.rows, vec![json!({ "id": 1, "note": "initial" })]);
    }

    #[tokio::test]
    async fn read_only_memory_sqlite_connects_and_rejects_writes() {
        let dir = TempDir::new().unwrap();
        let ws = dir.path();

        let select_out = run_driver_query(
            SqlDriver::Sqlite,
            ws,
            ":memory:",
            "SELECT 1 AS ok",
            &[],
            10,
            5_000,
            ConnectionAccess::Read,
        )
        .await
        .expect(":memory: read-only SELECT should succeed");
        assert_eq!(select_out.rows, vec![json!({ "ok": 1 })]);

        let write_err = run_driver_query(
            SqlDriver::Sqlite,
            ws,
            ":memory:",
            "CREATE TABLE t (x INT)",
            &[],
            10,
            5_000,
            ConnectionAccess::Read,
        )
        .await
        .err()
        .expect("CREATE TABLE must fail on read-only :memory: SQLite connection");
        let write_lower = write_err.to_lowercase();
        assert!(
            write_err.contains("sql_execution_error:")
                && (write_lower.contains("readonly") || write_lower.contains("query_only")),
            "unexpected create error: {write_err}"
        );
    }
}
