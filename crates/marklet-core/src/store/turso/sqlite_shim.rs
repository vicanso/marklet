use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use sqlx::sqlite::{
    SqliteConnectOptions, SqliteConnection, SqliteJournalMode, SqliteRow, SqliteSynchronous,
};
use sqlx::{AssertSqlSafe, Connection as _, Row as _, TypeInfo as _, ValueRef as _};
use tokio::sync::Mutex;

#[derive(Debug, Clone)]
pub(super) enum Value {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Self::Text(s.to_string())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Self {
        Self::Text(s)
    }
}

impl From<&String> for Value {
    fn from(s: &String) -> Self {
        Self::Text(s.clone())
    }
}

impl From<i64> for Value {
    fn from(i: i64) -> Self {
        Self::Integer(i)
    }
}

impl From<i32> for Value {
    fn from(i: i32) -> Self {
        Self::Integer(i64::from(i))
    }
}

impl From<f64> for Value {
    fn from(f: f64) -> Self {
        Self::Real(f)
    }
}

impl From<Vec<u8>> for Value {
    fn from(b: Vec<u8>) -> Self {
        Self::Blob(b)
    }
}

impl<T> From<Option<T>> for Value
where
    Value: From<T>,
{
    fn from(opt: Option<T>) -> Self {
        match opt {
            Some(v) => Value::from(v),
            None => Value::Null,
        }
    }
}

pub(super) trait IntoParams {
    fn into_params(self) -> Vec<Value>;
}

impl IntoParams for () {
    fn into_params(self) -> Vec<Value> {
        Vec::new()
    }
}

impl IntoParams for Vec<Value> {
    fn into_params(self) -> Vec<Value> {
        self
    }
}

impl<const N: usize> IntoParams for [Value; N] {
    fn into_params(self) -> Vec<Value> {
        self.into_iter().collect()
    }
}

macro_rules! params {
    () => {
        ()
    };
    ($($x:expr),+ $(,)?) => {
        vec![$($crate::store::turso::sqlite_shim::Value::from($x)),+]
    };
}

pub(super) use params;

#[derive(Debug, Clone)]
pub(super) struct Row {
    values: Vec<Value>,
}

impl Row {
    pub(super) fn get_value(&self, idx: usize) -> Result<Value, String> {
        self.values
            .get(idx)
            .cloned()
            .ok_or_else(|| format!("column index {idx} out of bounds"))
    }
}

pub(super) struct Rows {
    iter: std::vec::IntoIter<Row>,
}

impl Rows {
    pub(super) async fn next(&mut self) -> Result<Option<Row>, String> {
        Ok(self.iter.next())
    }
}

pub(super) struct Connection {
    inner: Mutex<SqliteConnection>,
    last_rowid: AtomicI64,
}

impl Connection {
    pub(super) async fn connect(opts: SqliteConnectOptions) -> Result<Self, String> {
        let conn = SqliteConnection::connect_with(&opts)
            .await
            .map_err(|e| e.to_string())?;
        Ok(Self {
            inner: Mutex::new(conn),
            last_rowid: AtomicI64::new(0),
        })
    }

    pub(super) async fn open_local(path: &Path) -> Result<Self, String> {
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .busy_timeout(Duration::from_secs(5))
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal);
        Self::connect(opts).await
    }

    pub(super) async fn open_in_memory() -> Result<Self, String> {
        let opts: SqliteConnectOptions = "sqlite::memory:"
            .parse::<SqliteConnectOptions>()
            .map_err(|e| e.to_string())?
            .busy_timeout(Duration::from_secs(5));
        Self::connect(opts).await
    }

    pub(super) async fn execute(&self, sql: &str, params: impl IntoParams) -> Result<u64, String> {
        let mut q = sqlx::query(AssertSqlSafe(sql.to_string()));
        for p in params.into_params() {
            q = bind_param(q, p);
        }
        let mut guard = self.inner.lock().await;
        let res = q.execute(&mut *guard).await.map_err(|e| e.to_string())?;
        self.last_rowid
            .store(res.last_insert_rowid(), Ordering::Relaxed);
        Ok(res.rows_affected())
    }

    pub(super) async fn execute_batch(&self, sql: &str) -> Result<(), String> {
        let mut guard = self.inner.lock().await;
        sqlx::raw_sql(AssertSqlSafe(sql.to_string()))
            .execute(&mut *guard)
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub(super) async fn query(&self, sql: &str, params: impl IntoParams) -> Result<Rows, String> {
        let mut q = sqlx::query(AssertSqlSafe(sql.to_string()));
        for p in params.into_params() {
            q = bind_param(q, p);
        }
        let mut guard = self.inner.lock().await;
        let raw_rows = q.fetch_all(&mut *guard).await.map_err(|e| e.to_string())?;
        let mut decoded = Vec::with_capacity(raw_rows.len());
        for row in &raw_rows {
            decoded.push(decode_row(row)?);
        }
        Ok(Rows {
            iter: decoded.into_iter(),
        })
    }

    pub(super) fn last_insert_rowid(&self) -> i64 {
        self.last_rowid.load(Ordering::Relaxed)
    }
}

fn bind_param<'q>(
    q: sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments>,
    val: Value,
) -> sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments> {
    match val {
        Value::Null => q.bind(Option::<String>::None),
        Value::Integer(i) => q.bind(i),
        Value::Real(f) => q.bind(f),
        Value::Text(s) => q.bind(s),
        Value::Blob(b) => q.bind(b),
    }
}

fn decode_row(row: &SqliteRow) -> Result<Row, String> {
    let count = row.columns().len();
    let mut values = Vec::with_capacity(count);
    for idx in 0..count {
        let raw = row.try_get_raw(idx).map_err(|e| e.to_string())?;
        if raw.is_null() {
            values.push(Value::Null);
            continue;
        }
        let val = match raw.type_info().name() {
            "INTEGER" | "INT" | "BIGINT" | "INT4" | "BOOLEAN" => {
                Value::Integer(row.try_get::<i64, _>(idx).map_err(|e| e.to_string())?)
            }
            "REAL" | "FLOAT" | "DOUBLE" | "NUMERIC" => {
                Value::Real(row.try_get::<f64, _>(idx).map_err(|e| e.to_string())?)
            }
            "BLOB" => Value::Blob(row.try_get::<Vec<u8>, _>(idx).map_err(|e| e.to_string())?),
            "TEXT" | "DATETIME" | "DATE" | "TIME" => {
                Value::Text(row.try_get::<String, _>(idx).map_err(|e| e.to_string())?)
            }
            _ => {
                if let Ok(i) = row.try_get::<i64, _>(idx) {
                    Value::Integer(i)
                } else if let Ok(f) = row.try_get::<f64, _>(idx) {
                    Value::Real(f)
                } else if let Ok(s) = row.try_get::<String, _>(idx) {
                    Value::Text(s)
                } else {
                    Value::Blob(row.try_get::<Vec<u8>, _>(idx).map_err(|e| e.to_string())?)
                }
            }
        };
        values.push(val);
    }
    Ok(Row { values })
}
