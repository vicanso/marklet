use std::collections::HashMap;
use std::path::{Path, PathBuf};
#[cfg(feature = "sql-remote")]
use std::str::FromStr;
use std::sync::{Mutex as StdMutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

#[cfg(feature = "sql-remote")]
use futures::TryStreamExt;
use serde_json::{json, Value};
#[cfg(feature = "sql-remote")]
use sha2::{Digest, Sha256};
#[cfg(feature = "sql-remote")]
use sqlx::mysql::{MySqlConnectOptions, MySqlPool, MySqlPoolOptions};
#[cfg(feature = "sql-remote")]
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};
#[cfg(feature = "sql-remote")]
use sqlx::{AssertSqlSafe, Column, Executor, SqlSafeStr, Statement, TypeInfo};
use crate::store::db::{
    Connection as TursoConnection, Database as TursoDatabase, DatabaseOpts, Error as TursoError,
    OpenFlags,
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

const SQL_POOL_CAP: usize = 8;
const SQLITE_POOL_IDLE_TTL: Duration = Duration::from_secs(60);
const SQLITE_POOL_CACHE_SIZE_KIB: i64 = -4_000;
#[cfg(feature = "sql-remote")]
const REMOTE_SQL_MAX_CONNECTIONS: u32 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileMetaStamp {
    exists: bool,
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    dev_ino: (u64, u64),
}

impl FileMetaStamp {
    fn from_path(path: &Path) -> Self {
        match std::fs::metadata(path) {
            Ok(meta) => Self {
                exists: true,
                modified: meta.modified().ok(),
                len: meta.len(),
                #[cfg(unix)]
                dev_ino: {
                    use std::os::unix::fs::MetadataExt;
                    (meta.dev(), meta.ino())
                },
            },
            Err(_) => Self {
                exists: false,
                modified: None,
                len: 0,
                #[cfg(unix)]
                dev_ino: (0, 0),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SqliteFileStamp {
    db: FileMetaStamp,
    wal: FileMetaStamp,
}

impl SqliteFileStamp {
    fn for_path(path: &Path) -> Self {
        let mut wal_os = path.as_os_str().to_os_string();
        wal_os.push("-wal");
        let wal_path = PathBuf::from(wal_os);
        Self {
            db: FileMetaStamp::from_path(path),
            wal: FileMetaStamp::from_path(&wal_path),
        }
    }
}

struct SqlitePoolEntry {
    read_only: bool,
    stamp: SqliteFileStamp,
    last_used: Instant,
    db: TursoDatabase,
    conn: TursoConnection,
}

fn sqlite_pool() -> &'static StdMutex<HashMap<PathBuf, SqlitePoolEntry>> {
    static POOL: OnceLock<StdMutex<HashMap<PathBuf, SqlitePoolEntry>>> = OnceLock::new();
    POOL.get_or_init(|| StdMutex::new(HashMap::new()))
}

fn close_sqlite_entry(entry: SqlitePoolEntry) {
    let SqlitePoolEntry { db, conn, .. } = entry;
    let _ = conn.close();
    drop(conn);
    drop(db);
}

#[cfg(feature = "sql-remote")]
struct RemotePoolEntry<P> {
    last_used: Instant,
    pool: P,
}

#[cfg(feature = "sql-remote")]
fn pool_cache_key(prefix: &[u8], resolved_url: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(prefix);
    hasher.update(resolved_url.as_bytes());
    hasher.finalize().into()
}

#[cfg(feature = "sql-remote")]
pub(super) async fn pg_pool_for(resolved_url: &str) -> Result<PgPool, String> {
    pg_pool_for_boxed(resolved_url).await
}

#[cfg(feature = "sql-remote")]
#[inline(never)]
fn pg_pool_for_boxed(
    resolved_url: &str,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<PgPool, String>> + Send + '_>> {
    Box::pin(pg_pool_for_inner(resolved_url))
}

#[cfg(feature = "sql-remote")]
async fn pg_pool_for_inner(resolved_url: &str) -> Result<PgPool, String> {
    static PG_POOLS: OnceLock<StdMutex<HashMap<[u8; 32], RemotePoolEntry<PgPool>>>> =
        OnceLock::new();
    let key = pool_cache_key(b"pg\0", resolved_url);
    let cache = PG_POOLS.get_or_init(|| StdMutex::new(HashMap::new()));
    if let Ok(mut guard) = cache.lock()
        && let Some(entry) = guard.get_mut(&key)
    {
        entry.last_used = Instant::now();
        return Ok(entry.pool.clone());
    }

    let opts = PgConnectOptions::from_str(resolved_url)
        .map_err(|e| format!("postgres_url_error: {e}"))?;
    let pool = PgPoolOptions::new()
        .max_connections(REMOTE_SQL_MAX_CONNECTIONS)
        .min_connections(0)
        .idle_timeout(Duration::from_secs(60))
        .acquire_timeout(Duration::from_secs(10))
        .test_before_acquire(true)
        .connect_lazy_with(opts);

    let (chosen, evicted) = {
        let mut guard = cache.lock().expect("pg pool cache poisoned");
        if let Some(existing) = guard.get_mut(&key) {
            existing.last_used = Instant::now();
            (existing.pool.clone(), Some(pool))
        } else {
            let evicted = if guard.len() >= SQL_POOL_CAP {
                guard
                    .iter()
                    .min_by_key(|(_, e)| e.last_used)
                    .map(|(k, _)| *k)
                    .and_then(|k| guard.remove(&k))
                    .map(|e| e.pool)
            } else {
                None
            };
            guard.insert(
                key,
                RemotePoolEntry {
                    last_used: Instant::now(),
                    pool: pool.clone(),
                },
            );
            (pool, evicted)
        }
    };
    if let Some(old) = evicted {
        old.close().await;
    }
    Ok(chosen)
}

#[cfg(feature = "sql-remote")]
pub(super) async fn mysql_pool_for(resolved_url: &str) -> Result<MySqlPool, String> {
    mysql_pool_for_boxed(resolved_url).await
}

#[cfg(feature = "sql-remote")]
#[inline(never)]
fn mysql_pool_for_boxed(
    resolved_url: &str,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<MySqlPool, String>> + Send + '_>> {
    Box::pin(mysql_pool_for_inner(resolved_url))
}

#[cfg(feature = "sql-remote")]
async fn mysql_pool_for_inner(resolved_url: &str) -> Result<MySqlPool, String> {
    static MYSQL_POOLS: OnceLock<StdMutex<HashMap<[u8; 32], RemotePoolEntry<MySqlPool>>>> =
        OnceLock::new();
    let key = pool_cache_key(b"mysql\0", resolved_url);
    let cache = MYSQL_POOLS.get_or_init(|| StdMutex::new(HashMap::new()));
    if let Ok(mut guard) = cache.lock()
        && let Some(entry) = guard.get_mut(&key)
    {
        entry.last_used = Instant::now();
        return Ok(entry.pool.clone());
    }

    let opts = MySqlConnectOptions::from_str(resolved_url)
        .map_err(|e| format!("mysql_url_error: {e}"))?;
    let pool = MySqlPoolOptions::new()
        .max_connections(REMOTE_SQL_MAX_CONNECTIONS)
        .min_connections(0)
        .idle_timeout(Duration::from_secs(60))
        .acquire_timeout(Duration::from_secs(10))
        .test_before_acquire(true)
        .connect_lazy_with(opts);

    let (chosen, evicted) = {
        let mut guard = cache.lock().expect("mysql pool cache poisoned");
        if let Some(existing) = guard.get_mut(&key) {
            existing.last_used = Instant::now();
            (existing.pool.clone(), Some(pool))
        } else {
            let evicted = if guard.len() >= SQL_POOL_CAP {
                guard
                    .iter()
                    .min_by_key(|(_, e)| e.last_used)
                    .map(|(k, _)| *k)
                    .and_then(|k| guard.remove(&k))
                    .map(|e| e.pool)
            } else {
                None
            };
            guard.insert(
                key,
                RemotePoolEntry {
                    last_used: Instant::now(),
                    pool: pool.clone(),
                },
            );
            (pool, evicted)
        }
    };
    if let Some(old) = evicted {
        old.close().await;
    }
    Ok(chosen)
}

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
    run_driver_query_boxed(
        driver,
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

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn run_driver_query_boxed<'a>(
    driver: SqlDriver,
    workspace_dir: &'a Path,
    resolved_url: &'a str,
    sql: &'a str,
    bind_values: &'a [Value],
    max_rows: usize,
    stmt_timeout_ms: u64,
    access: ConnectionAccess,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<SqlQueryOutput, String>> + Send + 'a>> {
    Box::pin(run_driver_query_inner(
        driver,
        workspace_dir,
        resolved_url,
        sql,
        bind_values,
        max_rows,
        stmt_timeout_ms,
        access,
    ))
}

#[allow(clippy::too_many_arguments)]
async fn run_driver_query_inner(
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
                let fut: std::pin::Pin<
                    Box<dyn std::future::Future<Output = Result<SqlQueryOutput, String>> + Send + '_>,
                > = Box::pin(run_pg_query(
                    resolved_url,
                    sql,
                    bind_values,
                    max_rows,
                    stmt_timeout_ms,
                    access,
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
                    Box<dyn std::future::Future<Output = Result<SqlQueryOutput, String>> + Send + '_>,
                > = Box::pin(run_mysql_query(
                    resolved_url,
                    sql,
                    bind_values,
                    max_rows,
                    stmt_timeout_ms,
                    access,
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
}

fn exec_turso_sync(conn: &TursoConnection, sql: &str, err_prefix: &str) -> Result<(), String> {
    conn.execute_sync(sql)
        .map_err(|e| format!("{err_prefix}: {e}"))?;
    Ok(())
}

fn canonical_sqlite_key(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
        let base = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        if let Ok(canon_parent) = std::fs::canonicalize(base) {
            return canon_parent.join(name);
        }
    }
    path.to_path_buf()
}

fn open_sqlite_conn(
    path_str: &str,
    read_only: bool,
    is_file: bool,
) -> Result<(TursoDatabase, TursoConnection, bool), String> {
    let make_db = |flags: OpenFlags| TursoDatabase::open_local(path_str, flags, DatabaseOpts::new());

    // Never keep an `OpenFlags::ReadOnly` `Database` alive in the pool because Turso's
    // process-wide `DATABASE_MANAGER` keys by inode alone and would hand back the read-only
    // handle to subsequent writers. Open writable handles (`poolable = true`) and enforce
    // `ConnectionAccess::Read` via `PRAGMA query_only = 1` + `BEGIN ... ROLLBACK`; only fall
    // back to unpooled `OpenFlags::ReadOnly` when the file/dir itself rejects writable open.
    let (db, poolable) = if !is_file {
        let d = make_db(OpenFlags::default())
            .map_err(|e| format!("sqlite_connect_error: {e}"))?;
        (d, false)
    } else {
        match make_db(OpenFlags::default()) {
            Ok(d) => (d, true),
            Err(rw_err) => {
                if read_only {
                    let ro_db = make_db(OpenFlags::ReadOnly)
                        .map_err(|e| format!("sqlite_connect_error: {e}"))?;
                    (ro_db, false)
                } else {
                    return Err(format!("sqlite_connect_error: {rw_err}"));
                }
            }
        }
    };

    let conn = match db.connect() {
        Ok(c) => c,
        Err(e) => {
            drop(db);
            return Err(format!("sqlite_connect_error: {e}"));
        }
    };
    let _ = exec_turso_sync(
        &conn,
        &format!("PRAGMA cache_size = {SQLITE_POOL_CACHE_SIZE_KIB}"),
        "sqlite_pragma_error",
    );
    if read_only
        && let Err(e) = exec_turso_sync(&conn, "PRAGMA query_only = 1", "sqlite_pragma_error")
    {
        let _ = conn.close();
        drop(conn);
        drop(db);
        return Err(e);
    }
    Ok((db, conn, poolable))
}

fn checkout_sqlite_conn(
    canon_path: &Path,
    path_str: &str,
    read_only: bool,
) -> Result<(TursoDatabase, TursoConnection, bool, bool), String> {
    let current_stamp = SqliteFileStamp::for_path(canon_path);
    let mut to_close = Vec::new();
    let cached = {
        let mut guard = sqlite_pool().lock().expect("sqlite pool poisoned");
        let now = Instant::now();
        let expired: Vec<PathBuf> = guard
            .iter()
            .filter_map(|(k, entry)| {
                (now.saturating_duration_since(entry.last_used) > SQLITE_POOL_IDLE_TTL)
                    .then(|| k.clone())
            })
            .collect();
        for k in expired {
            if let Some(stale) = guard.remove(&k) {
                to_close.push(stale);
            }
        }
        guard.remove(canon_path)
    };
    for stale in to_close {
        close_sqlite_entry(stale);
    }
    match cached {
        Some(entry) if entry.stamp == current_stamp => {
            Ok((entry.db, entry.conn, true, entry.read_only))
        }
        Some(stale) => {
            close_sqlite_entry(stale);
            let (db, conn, poolable) = open_sqlite_conn(path_str, read_only, true)?;
            Ok((db, conn, poolable, read_only))
        }
        None => {
            let (db, conn, poolable) = open_sqlite_conn(path_str, read_only, true)?;
            Ok((db, conn, poolable, read_only))
        }
    }
}

fn return_sqlite_conn(
    canon_path: PathBuf,
    read_only: bool,
    db: TursoDatabase,
    conn: TursoConnection,
) {
    let stamp = SqliteFileStamp::for_path(&canon_path);
    if !stamp.db.exists || !conn.get_auto_commit() {
        let _ = conn.close();
        drop(conn);
        drop(db);
        return;
    }
    let mut to_close = Vec::new();
    {
        let mut guard = sqlite_pool().lock().expect("sqlite pool poisoned");
        if let Some(prev) = guard.remove(&canon_path) {
            to_close.push(prev);
        }
        if guard.len() >= SQL_POOL_CAP
            && let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone())
            && let Some(oldest) = guard.remove(&oldest_key)
        {
            to_close.push(oldest);
        }
        guard.insert(
            canon_path,
            SqlitePoolEntry {
                read_only,
                stamp,
                last_used: Instant::now(),
                db,
                conn,
            },
        );
    }
    for stale in to_close {
        close_sqlite_entry(stale);
    }
}

fn execute_sqlite_query_on_conn(
    conn: &TursoConnection,
    sql_owned: &str,
    binds_owned: &[Value],
    max_rows: usize,
    stmt_timeout_ms: u64,
    read_only: bool,
    was_read_only: bool,
) -> Result<SqlQueryOutput, String> {
    conn.set_busy_timeout(Duration::from_millis(stmt_timeout_ms));
    conn.set_query_timeout(Duration::from_millis(stmt_timeout_ms));

    if read_only {
        exec_turso_sync(conn, "PRAGMA query_only = 1", "sqlite_pragma_error")?;
        exec_turso_sync(conn, "BEGIN", "sqlite_tx_error")?;
    } else if was_read_only {
        exec_turso_sync(conn, "PRAGMA query_only = 0", "sqlite_pragma_error")?;
    }

    let res = (|| -> Result<SqlQueryOutput, String> {
        let mut stmt = conn.prepare_sync(sql_owned).map_err(|e| match e {
            TursoError::Interrupt(m) => {
                format!("sql_timeout: sqlite query exceeded {stmt_timeout_ms}ms: {m}")
            }
            other => format!("sql_execution_error: {other}"),
        })?;
        for (idx, v) in binds_owned.iter().enumerate() {
            stmt.bind_positional(idx + 1, json_to_turso_value(v))
                .map_err(|e| format!("sql_execution_error: {e}"))?;
        }

        let col_count = stmt.column_count();
        let mut columns = Vec::with_capacity(col_count);
        let mut col_names = Vec::with_capacity(col_count);
        let mut col_decltypes = Vec::with_capacity(col_count);
        for idx in 0..col_count {
            let name = stmt.column_name(idx);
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
            match stmt.step_row() {
                Ok(None) => break,
                Ok(Some(row_values)) => {
                    if rows_json.len() >= max_rows {
                        truncated = true;
                        break;
                    }
                    let mut map = serde_json::Map::new();
                    for (idx, val) in row_values.into_iter().enumerate() {
                        let decoded = decode_turso_value(val, col_decltypes[idx].as_deref());
                        map.insert(col_names[idx].clone(), decoded);
                    }
                    rows_json.push(Value::Object(map));
                }
                Err(TursoError::Interrupt(m)) => {
                    return Err(format!(
                        "sql_timeout: sqlite query exceeded {stmt_timeout_ms}ms: {m}"
                    ));
                }
                Err(e) => {
                    return Err(format!("sql_execution_error: {e}"));
                }
            }
        }
        Ok(SqlQueryOutput {
            columns,
            rows: rows_json,
            truncated,
        })
    })();

    if read_only {
        let rb = exec_turso_sync(conn, "ROLLBACK", "sqlite_tx_error");
        if res.is_ok() {
            rb?;
        }
    }
    res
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
    let file_path_opt = match target {
        ResolvedSqliteTarget::Memory => None,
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
            Some(path)
        }
    };

    let sql_owned = sql.to_string();
    let binds_owned = bind_values.to_vec();

    tokio::task::spawn_blocking(move || match file_path_opt {
        None => {
            let (db, conn, _) = open_sqlite_conn(":memory:", read_only, false)?;
            let res = execute_sqlite_query_on_conn(
                &conn,
                &sql_owned,
                &binds_owned,
                max_rows,
                stmt_timeout_ms,
                read_only,
                read_only,
            );
            let _ = conn.close();
            drop(conn);
            drop(db);
            res
        }
        Some(path) => {
            let canon_path = canonical_sqlite_key(&path);
            let path_str = path.to_string_lossy().to_string();
            let (db, conn, poolable, was_read_only) =
                checkout_sqlite_conn(&canon_path, &path_str, read_only)?;
            let res = execute_sqlite_query_on_conn(
                &conn,
                &sql_owned,
                &binds_owned,
                max_rows,
                stmt_timeout_ms,
                read_only,
                was_read_only,
            );
            if poolable && res.is_ok() && conn.get_auto_commit() {
                return_sqlite_conn(canon_path, read_only, db, conn);
            } else {
                let _ = conn.close();
                drop(conn);
                drop(db);
            }
            res
        }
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
    let pool = pg_pool_for(resolved_url).await?;
    let mut tx = pool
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
    let pool = mysql_pool_for(resolved_url).await?;
    let start_sql = if access == ConnectionAccess::Read {
        "START TRANSACTION READ ONLY"
    } else {
        "START TRANSACTION"
    };
    let mut tx = pool
        .begin_with(start_sql)
        .await
        .map_err(|e| format!("mysql_tx_error: {e}"))?;
    let _ = sqlx::query(AssertSqlSafe(format!(
        "SET SESSION max_execution_time = {stmt_timeout_ms}"
    )))
    .execute(&mut *tx)
    .await;

    let mut q = sqlx::query(AssertSqlSafe(sql.to_string()));
    for v in bind_values {
        q = bind_mysql(q, v);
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
    let _ = tx.commit().await;
    Ok(SqlQueryOutput {
        columns,
        rows: rows_json,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::db::Builder;
    use tempfile::TempDir;

    #[tokio::test]
    async fn read_only_sqlite_transaction_rejects_writes() {
        let dir = TempDir::new().unwrap();
        let ws = dir.path();
        let db_path = ws.join("orders.sqlite");
        {
            let seed_db = Builder::new_local(db_path.to_str().unwrap())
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

    #[tokio::test]
    async fn sqlite_pool_reuses_connections_switches_modes_and_detects_external_changes() {
        let dir = TempDir::new().unwrap();
        let ws = dir.path();

        run_driver_query(
            SqlDriver::Sqlite,
            ws,
            "sqlite://pooled.sqlite",
            "CREATE TABLE items (id INTEGER PRIMARY KEY, val TEXT NOT NULL)",
            &[],
            10,
            5_000,
            ConnectionAccess::ReadWrite,
        )
        .await
        .expect("create table");

        run_driver_query(
            SqlDriver::Sqlite,
            ws,
            "sqlite://pooled.sqlite",
            "INSERT INTO items (id, val) VALUES (1, 'v1')",
            &[],
            10,
            5_000,
            ConnectionAccess::ReadWrite,
        )
        .await
        .expect("insert v1");

        // Switch from ReadWrite pooled connection -> ReadOnly pooled connection
        let ro1 = run_driver_query(
            SqlDriver::Sqlite,
            ws,
            "sqlite://pooled.sqlite",
            "SELECT val FROM items WHERE id = 1",
            &[],
            10,
            5_000,
            ConnectionAccess::Read,
        )
        .await
        .expect("first read");
        assert_eq!(ro1.rows, vec![json!({ "val": "v1" })]);

        // Second ReadOnly call hits the pool and still enforces read-only
        let err = run_driver_query(
            SqlDriver::Sqlite,
            ws,
            "sqlite://pooled.sqlite",
            "INSERT INTO items (id, val) VALUES (2, 'bad')",
            &[],
            10,
            5_000,
            ConnectionAccess::Read,
        )
        .await
        .err()
        .expect("pooled read-only must reject write");
        assert!(err.contains("sql_execution_error:"));

        let ro2 = run_driver_query(
            SqlDriver::Sqlite,
            ws,
            "sqlite://pooled.sqlite",
            "SELECT val FROM items WHERE id = 1",
            &[],
            10,
            5_000,
            ConnectionAccess::Read,
        )
        .await
        .expect("second read");
        assert_eq!(ro2.rows, vec![json!({ "val": "v1" })]);

        // External write invalidates pooled stamp cleanly
        let db_path = ws.join("pooled.sqlite");
        {
            let ext_db = Builder::new_local(db_path.to_str().unwrap())
                .build()
                .await
                .unwrap();
            let ext_conn = ext_db.connect().unwrap();
            ext_conn
                .execute("INSERT INTO items (id, val) VALUES (2, 'v2_external')", ())
                .await
                .unwrap();
        }
        let ro3 = run_driver_query(
            SqlDriver::Sqlite,
            ws,
            "sqlite://pooled.sqlite",
            "SELECT id, val FROM items ORDER BY id",
            &[],
            10,
            5_000,
            ConnectionAccess::Read,
        )
        .await
        .expect("read after external write");
        assert_eq!(
            ro3.rows,
            vec![
                json!({ "id": 1, "val": "v1" }),
                json!({ "id": 2, "val": "v2_external" }),
            ]
        );
    }
}
