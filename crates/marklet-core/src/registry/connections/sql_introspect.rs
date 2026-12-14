#[cfg(feature = "sql-remote")]
use std::collections::BTreeMap;
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
#[cfg(feature = "sql-remote")]
use sqlx::{AssertSqlSafe, Row};
use crate::store::db::Builder;

use crate::config::connections::{
    resolve_sqlite_target, ConnectionConfig, ConnectionKind, ResolvedSqliteTarget, SqlDriver,
};
use crate::config::secrets::{SecretRedactor, SecretResolver};

use super::resolve_connection_secret_str;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IntrospectedColumn {
    pub name: String,
    #[serde(rename = "type")]
    pub data_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IntrospectedTable {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub columns: Vec<IntrospectedColumn>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SqlIntrospectResult {
    pub dialect: String,
    pub tables: Vec<IntrospectedTable>,
}

/// Introspects live database schema metadata (table and column names/types) without
/// reading any row data. Filters out internal/system schemas automatically.
pub async fn introspect_live_sql_schema(
    conn: &ConnectionConfig,
    table_filter: Option<&HashSet<String>>,
    workspace_dir: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<SqlIntrospectResult, String> {
    if conn.kind != ConnectionKind::Sql {
        return Err(format!(
            "connection_kind_mismatch: expected sql connection, got '{}'",
            conn.kind.as_str()
        ));
    }
    let driver = conn.driver.ok_or_else(|| {
        format!("invalid_connection: sql connection '{}' has no driver", conn.name)
    })?;
    let raw_url = conn.url.as_deref().ok_or_else(|| {
        format!("invalid_connection: sql connection '{}' has no url", conn.name)
    })?;
    let resolved_url = resolve_connection_secret_str(raw_url, resolver, redactor)
        .map_err(|e| format!("connection_secret_error: {e}"))?;

    let timeout_ms = conn.effective_timeout_ms();
    let stmt_timeout_ms = conn.effective_statement_timeout_ms();
    let fut = async {
        match driver {
            SqlDriver::Sqlite => {
                introspect_sqlite(workspace_dir, &resolved_url, table_filter, stmt_timeout_ms).await
            }
            SqlDriver::Postgres => {
                #[cfg(feature = "sql-remote")]
                {
                    let fut: std::pin::Pin<
                        Box<
                            dyn std::future::Future<Output = Result<Vec<IntrospectedTable>, String>>
                                + Send
                                + '_,
                        >,
                    > = Box::pin(introspect_postgres(
                        &resolved_url,
                        table_filter,
                        stmt_timeout_ms,
                    ));
                    fut.await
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
                    let fut: std::pin::Pin<
                        Box<
                            dyn std::future::Future<Output = Result<Vec<IntrospectedTable>, String>>
                                + Send
                                + '_,
                        >,
                    > = Box::pin(introspect_mysql(
                        &resolved_url,
                        table_filter,
                        stmt_timeout_ms,
                    ));
                    fut.await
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
    };
    let tables = tokio::time::timeout(Duration::from_millis(timeout_ms), fut)
        .await
        .map_err(|_| {
            format!(
                "sql_timeout: schema introspection on '{}' timed out after {timeout_ms}ms",
                conn.name
            )
        })?
        .map_err(|e| redactor.redact_str(&e))?;

    Ok(SqlIntrospectResult {
        dialect: driver.as_str().to_string(),
        tables,
    })
}

async fn introspect_sqlite(
    workspace_dir: &Path,
    resolved_url: &str,
    table_filter: Option<&HashSet<String>>,
    stmt_timeout_ms: u64,
) -> Result<Vec<IntrospectedTable>, String> {
    let target = resolve_sqlite_target(workspace_dir, resolved_url)?;
    let (path_str, is_file) = match target {
        ResolvedSqliteTarget::Memory => (":memory:".to_string(), false),
        ResolvedSqliteTarget::File(path) => {
            if !path.exists() {
                return Err(format!(
                    "sqlite_error: database file '{}' does not exist",
                    path.display()
                ));
            }
            (path.to_string_lossy().to_string(), true)
        }
    };
    let mut builder = Builder::new_local(&path_str);
    if is_file {
        builder = builder.read_only(true);
    }
    let _db = builder
        .build()
        .await
        .map_err(|e| format!("sqlite_connect_error: {e}"))?;
    let db = _db
        .connect()
        .map_err(|e| format!("sqlite_connect_error: {e}"))?;
    let _ = db.busy_timeout(Duration::from_millis(stmt_timeout_ms));
    db.pragma_update("query_only", 1)
        .await
        .map_err(|e| format!("sqlite_pragma_error: {e}"))?;
    db.execute("BEGIN", ())
        .await
        .map_err(|e| format!("sqlite_tx_error: {e}"))?;

    let mut table_rows = db
        .query(
            "SELECT name FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '__turso_internal_%' ORDER BY name",
            (),
        )
        .await
        .map_err(|e| format!("sql_execution_error: {e}"))?;

    let mut table_names = Vec::new();
    while let Some(row) = table_rows
        .next()
        .await
        .map_err(|e| format!("sql_decode_error: {e}"))?
    {
        let name: String = row
            .get(0)
            .map_err(|e| format!("sql_decode_error: {e}"))?;
        if let Some(filter) = table_filter
            && !filter.contains(&name.to_ascii_lowercase())
        {
            continue;
        }
        table_names.push(name);
    }
    drop(table_rows);

    let mut out = Vec::new();
    for name in table_names {
        let escaped = name.replace('"', "\"\"");
        let pragma_sql = format!("PRAGMA table_info(\"{escaped}\")");
        let mut col_rows = db
            .query(&pragma_sql, ())
            .await
            .map_err(|e| format!("sql_execution_error: {e}"))?;
        let mut columns = Vec::new();
        while let Some(crow) = col_rows
            .next()
            .await
            .map_err(|e| format!("sql_decode_error: {e}"))?
        {
            let cname: String = crow.get(1).unwrap_or_default();
            let ctype_raw: String = crow.get(2).unwrap_or_default();
            let data_type = if ctype_raw.trim().is_empty() {
                "ANY".to_string()
            } else {
                ctype_raw
            };
            columns.push(IntrospectedColumn {
                name: cname,
                data_type,
                description: None,
                missing: false,
            });
        }
        out.push(IntrospectedTable {
            name,
            description: None,
            columns,
        });
    }
    let _ = db.execute("ROLLBACK", ()).await;
    Ok(out)
}

#[cfg(feature = "sql-remote")]
async fn introspect_postgres(
    resolved_url: &str,
    table_filter: Option<&HashSet<String>>,
    stmt_timeout_ms: u64,
) -> Result<Vec<IntrospectedTable>, String> {
    let pool = super::sql_drivers::pg_pool_for(resolved_url).await?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| format!("postgres_tx_error: {e}"))?;
    sqlx::query("SET TRANSACTION READ ONLY")
        .execute(&mut *tx)
        .await
        .map_err(|e| format!("postgres_readonly_error: {e}"))?;
    sqlx::query(AssertSqlSafe(format!(
        "SET LOCAL statement_timeout = {stmt_timeout_ms}"
    )))
    .execute(&mut *tx)
    .await
    .map_err(|e| format!("postgres_timeout_error: {e}"))?;

    let rows = sqlx::query(
        "SELECT table_schema, table_name, column_name, data_type \
         FROM information_schema.columns \
         WHERE table_schema NOT IN ('pg_catalog', 'information_schema') \
           AND table_schema NOT LIKE 'pg_toast%' \
           AND table_schema NOT LIKE 'pg_temp%' \
         ORDER BY table_schema, table_name, ordinal_position",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| format!("sql_execution_error: {e}"))?;

    let mut grouped: BTreeMap<String, Vec<IntrospectedColumn>> = BTreeMap::new();
    for row in rows {
        let schema: String = row.try_get("table_schema").unwrap_or_default();
        let table: String = row.try_get("table_name").unwrap_or_default();
        let cname: String = row.try_get("column_name").unwrap_or_default();
        let dtype: String = row.try_get("data_type").unwrap_or_default();
        let full = if schema == "public" {
            table.clone()
        } else {
            format!("{schema}.{table}")
        };
        if let Some(filter) = table_filter
            && !filter.contains(&full.to_ascii_lowercase())
            && !(schema == "public" && filter.contains(&table.to_ascii_lowercase()))
        {
            continue;
        }
        grouped.entry(full).or_default().push(IntrospectedColumn {
            name: cname,
            data_type: dtype,
            description: None,
            missing: false,
        });
    }
    let _ = tx.rollback().await;
    Ok(grouped
        .into_iter()
        .map(|(name, columns)| IntrospectedTable {
            name,
            description: None,
            columns,
        })
        .collect())
}

#[cfg(feature = "sql-remote")]
async fn introspect_mysql(
    resolved_url: &str,
    table_filter: Option<&HashSet<String>>,
    stmt_timeout_ms: u64,
) -> Result<Vec<IntrospectedTable>, String> {
    let pool = super::sql_drivers::mysql_pool_for(resolved_url).await?;
    let mut tx = pool
        .begin_with("START TRANSACTION READ ONLY")
        .await
        .map_err(|e| format!("mysql_tx_error: {e}"))?;
    let _ = sqlx::query(AssertSqlSafe(format!(
        "SET SESSION max_execution_time = {stmt_timeout_ms}"
    )))
    .execute(&mut *tx)
    .await;

    let rows = sqlx::query(
        "SELECT table_name, column_name, column_type \
         FROM information_schema.columns \
         WHERE table_schema = DATABASE() \
           AND table_schema NOT IN ('mysql', 'information_schema', 'performance_schema', 'sys') \
         ORDER BY table_name, ordinal_position",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| format!("sql_execution_error: {e}"))?;

    let mut grouped: BTreeMap<String, Vec<IntrospectedColumn>> = BTreeMap::new();
    for row in rows {
        let table: String = row.try_get(0).unwrap_or_default();
        let cname: String = row.try_get(1).unwrap_or_default();
        let dtype: String = row.try_get(2).unwrap_or_default();
        if let Some(filter) = table_filter
            && !filter.contains(&table.to_ascii_lowercase())
        {
            continue;
        }
        grouped.entry(table).or_default().push(IntrospectedColumn {
            name: cname,
            data_type: dtype,
            description: None,
            missing: false,
        });
    }
    let _ = tx.rollback().await;
    Ok(grouped
        .into_iter()
        .map(|(name, columns)| IntrospectedTable {
            name,
            description: None,
            columns,
        })
        .collect())
}
