//! Thin direct wrapper over `turso_core`, bypassing `turso` and `turso_sdk_kit`
//! to avoid linking unused remote-sync engines, encryption codecs, and SIMD vector math.

use std::fmt;
use std::num::NonZero;
use std::sync::Arc;
use std::time::Duration;

use turso_core::types::{AsValueRef, FromValue};
pub use turso_core::{DatabaseOpts, OpenFlags};
use turso_core::{
    LimboError, MemoryIO, NonNan, Numeric, OpenOptions, PlatformIO, SqliteDialect, StepResult, IO,
};

/// Accumulates bound values for [`params!`] without stack-allocating temporary arrays.
#[doc(hidden)]
pub fn __push_param(buf: &mut Result<Vec<Value>>, val: Result<Value>) {
    if let Ok(vec) = buf {
        match val {
            Ok(v) => vec.push(v),
            Err(e) => *buf = Err(e),
        }
    }
}

/// Construct positional parameters for [`Connection::query`] and [`Connection::execute`].
#[doc(hidden)]
#[macro_export]
macro_rules! __db_params {
    (@count) => { 0usize };
    (@count $head:expr $(, $tail:expr)*) => { 1usize + $crate::__db_params!(@count $($tail),*) };
    () => {
        $crate::store::db::Params::None
    };
    ($($value:expr),+ $(,)?) => {{
        let mut __buf: $crate::store::db::Result<::std::vec::Vec<$crate::store::db::Value>> =
            ::std::result::Result::Ok(::std::vec::Vec::with_capacity(
                $crate::__db_params!(@count $($value),+)
            ));
        $(
            $crate::store::db::__push_param(
                &mut __buf,
                $crate::store::db::IntoValue::into_value($value),
            );
        )+
        __buf.map($crate::store::db::Params::Positional)
    }};
}

pub use crate::__db_params as params;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("SQL conversion failure: `{0}`")]
    ToSqlConversionFailure(String),
    #[error("Conversion failure: `{0}`")]
    ConversionFailure(String),
    #[error("{0}")]
    Busy(String),
    #[error("{0}")]
    BusySnapshot(String),
    #[error("{0}")]
    Interrupt(String),
    #[error("{0}")]
    Error(String),
    #[error("{0}")]
    Misuse(String),
    #[error("{0}")]
    Constraint(String),
    #[error("{0}")]
    Readonly(String),
    #[error("{0}")]
    DatabaseFull(String),
    #[error("{0}")]
    NotAdb(String),
    #[error("{0}")]
    Corrupt(String),
    #[error("I/O error ({1}): {0}")]
    IoError(std::io::ErrorKind, &'static str),
}

pub type Result<T> = std::result::Result<T, Error>;

impl From<LimboError> for Error {
    fn from(value: LimboError) -> Self {
        match value {
            LimboError::ForeignKeyConstraint(e) | LimboError::Constraint(e) => Error::Constraint(e),
            LimboError::Corrupt(e) => Error::Corrupt(e),
            LimboError::NotADB => Error::NotAdb("file is not a database".to_string()),
            e @ (LimboError::DatabaseFull | LimboError::SequenceExhausted { .. }) => {
                Error::DatabaseFull(e.to_string())
            }
            LimboError::ReadOnly => Error::Readonly("database is readonly".to_string()),
            LimboError::Busy => Error::Busy("database is locked".to_string()),
            LimboError::Interrupt => Error::Interrupt("interrupted".to_string()),
            err @ LimboError::StatementsInProgress(_) => Error::Busy(err.to_string()),
            LimboError::BusySnapshot => Error::BusySnapshot(
                "database snapshot is stale, rollback and retry the transaction".to_string(),
            ),
            LimboError::CommitDependencyAborted => Error::BusySnapshot(
                "Commit dependency aborted, rollback and retry the whole transaction".to_string(),
            ),
            LimboError::CompletionError(turso_core::CompletionError::IOError(kind, op)) => {
                Error::IoError(kind, op)
            }
            other => Error::Error(other.to_string()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl From<turso_core::Value> for Value {
    fn from(val: turso_core::Value) -> Self {
        match val {
            turso_core::Value::Null => Value::Null,
            turso_core::Value::Numeric(Numeric::Integer(n)) => Value::Integer(n),
            turso_core::Value::Numeric(Numeric::Float(n)) => Value::Real(f64::from(n)),
            turso_core::Value::Text(t) => Value::Text(t.value.into_owned()),
            turso_core::Value::Blob(b) => Value::Blob(b),
        }
    }
}

impl From<Value> for turso_core::Value {
    fn from(val: Value) -> Self {
        match val {
            Value::Null => turso_core::Value::Null,
            Value::Integer(n) => turso_core::Value::Numeric(Numeric::Integer(n)),
            Value::Real(n) => match NonNan::new(n) {
                Some(nn) => turso_core::Value::Numeric(Numeric::Float(nn)),
                None => turso_core::Value::Null,
            },
            Value::Text(t) => turso_core::Value::from_text(t),
            Value::Blob(b) => turso_core::Value::from_blob(b),
        }
    }
}

macro_rules! impl_int_from_for_value {
    ($($ty:ty),* $(,)?) => {
        $(
            impl From<$ty> for Value {
                fn from(value: $ty) -> Self {
                    Value::Integer(value as i64)
                }
            }
        )*
    };
}

impl_int_from_for_value!(i8, i16, i32, i64, isize, u8, u16, u32);

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Value::Integer(i64::from(value))
    }
}

impl TryFrom<u64> for Value {
    type Error = Error;

    fn try_from(value: u64) -> Result<Self> {
        i64::try_from(value)
            .map(Value::Integer)
            .map_err(|_| Error::ToSqlConversionFailure("u64 is too large to fit in an i64".into()))
    }
}

impl TryFrom<usize> for Value {
    type Error = Error;

    fn try_from(value: usize) -> Result<Self> {
        i64::try_from(value)
            .map(Value::Integer)
            .map_err(|_| Error::ToSqlConversionFailure("usize is too large to fit in an i64".into()))
    }
}

impl From<f32> for Value {
    fn from(value: f32) -> Self {
        Value::Real(value as f64)
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Value::Real(value)
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Value::Text(value.to_owned())
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Value::Text(value)
    }
}

impl From<&String> for Value {
    fn from(value: &String) -> Self {
        Value::Text(value.clone())
    }
}

impl From<&[u8]> for Value {
    fn from(value: &[u8]) -> Self {
        Value::Blob(value.to_owned())
    }
}

impl From<Vec<u8>> for Value {
    fn from(value: Vec<u8>) -> Self {
        Value::Blob(value)
    }
}

impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(value: Option<T>) -> Self {
        match value {
            Some(inner) => inner.into(),
            None => Value::Null,
        }
    }
}

impl<T: Into<Value> + Clone> From<&Option<T>> for Value {
    fn from(value: &Option<T>) -> Self {
        value.clone().into()
    }
}

/// Converts a Rust value into a [`Value`] for SQL parameter binding.
pub trait IntoValue {
    fn into_value(self) -> Result<Value>;
}

impl IntoValue for Value {
    fn into_value(self) -> Result<Value> {
        Ok(self)
    }
}

impl IntoValue for Result<Value> {
    fn into_value(self) -> Result<Value> {
        self
    }
}

impl IntoValue for bool {
    fn into_value(self) -> Result<Value> {
        Ok(Value::Integer(i64::from(self)))
    }
}

macro_rules! impl_signed_into_value {
    ($($ty:ty),* $(,)?) => {
        $(
            impl IntoValue for $ty {
                fn into_value(self) -> Result<Value> {
                    Ok(Value::Integer(self as i64))
                }
            }
        )*
    };
}

impl_signed_into_value!(i8, i16, i32, i64, isize, u8, u16, u32);

impl IntoValue for u64 {
    fn into_value(self) -> Result<Value> {
        i64::try_from(self)
            .map(Value::Integer)
            .map_err(|_| Error::ToSqlConversionFailure("u64 is too large to fit in an i64".into()))
    }
}

impl IntoValue for usize {
    fn into_value(self) -> Result<Value> {
        i64::try_from(self)
            .map(Value::Integer)
            .map_err(|_| Error::ToSqlConversionFailure("usize is too large to fit in an i64".into()))
    }
}

impl IntoValue for f32 {
    fn into_value(self) -> Result<Value> {
        Ok(Value::Real(self as f64))
    }
}

impl IntoValue for f64 {
    fn into_value(self) -> Result<Value> {
        Ok(Value::Real(self))
    }
}

impl IntoValue for &str {
    fn into_value(self) -> Result<Value> {
        Ok(Value::Text(self.to_owned()))
    }
}

impl IntoValue for String {
    fn into_value(self) -> Result<Value> {
        Ok(Value::Text(self))
    }
}

impl IntoValue for &String {
    fn into_value(self) -> Result<Value> {
        Ok(Value::Text(self.clone()))
    }
}

impl IntoValue for &[u8] {
    fn into_value(self) -> Result<Value> {
        Ok(Value::Blob(self.to_owned()))
    }
}

impl IntoValue for Vec<u8> {
    fn into_value(self) -> Result<Value> {
        Ok(Value::Blob(self))
    }
}

impl<T: IntoValue> IntoValue for Option<T> {
    fn into_value(self) -> Result<Value> {
        match self {
            Some(inner) => inner.into_value(),
            None => Ok(Value::Null),
        }
    }
}

impl<T: IntoValue + Clone> IntoValue for &Option<T> {
    fn into_value(self) -> Result<Value> {
        self.clone().into_value()
    }
}

#[derive(Debug, Clone)]
pub enum Params {
    None,
    Positional(Vec<Value>),
}

/// Converts a container or tuple of values into [`Params`] for binding.
pub trait IntoParams {
    fn into_params(self) -> Result<Params>;
}

impl IntoParams for () {
    fn into_params(self) -> Result<Params> {
        Ok(Params::None)
    }
}

impl IntoParams for Params {
    fn into_params(self) -> Result<Params> {
        Ok(self)
    }
}

impl IntoParams for Result<Params> {
    fn into_params(self) -> Result<Params> {
        self
    }
}

impl<T: IntoValue> IntoParams for Vec<T> {
    fn into_params(self) -> Result<Params> {
        let values = self
            .into_iter()
            .map(IntoValue::into_value)
            .collect::<Result<Vec<_>>>()?;
        Ok(Params::Positional(values))
    }
}

impl<T: IntoValue, const N: usize> IntoParams for [T; N] {
    fn into_params(self) -> Result<Params> {
        let values = self
            .into_iter()
            .map(IntoValue::into_value)
            .collect::<Result<Vec<_>>>()?;
        Ok(Params::Positional(values))
    }
}

impl<T: IntoValue + Clone, const N: usize> IntoParams for &[T; N] {
    fn into_params(self) -> Result<Params> {
        let values = self
            .iter()
            .cloned()
            .map(IntoValue::into_value)
            .collect::<Result<Vec<_>>>()?;
        Ok(Params::Positional(values))
    }
}

impl IntoParams for &[Value] {
    fn into_params(self) -> Result<Params> {
        Ok(Params::Positional(self.to_vec()))
    }
}

macro_rules! tuple_into_params {
    ($($idx:tt $ty:ident),+ $(,)?) => {
        impl<$($ty: IntoValue),+> IntoParams for ($($ty,)+) {
            fn into_params(self) -> Result<Params> {
                Ok(Params::Positional(vec![$(self.$idx.into_value()?),+]))
            }
        }
    };
}

tuple_into_params!(0 A);
tuple_into_params!(0 A, 1 B);
tuple_into_params!(0 A, 1 B, 2 C);
tuple_into_params!(0 A, 1 B, 2 C, 3 D);
tuple_into_params!(0 A, 1 B, 2 C, 3 D, 4 E);
tuple_into_params!(0 A, 1 B, 2 C, 3 D, 4 E, 5 F);
tuple_into_params!(0 A, 1 B, 2 C, 3 D, 4 E, 5 F, 6 G);
tuple_into_params!(0 A, 1 B, 2 C, 3 D, 4 E, 5 F, 6 G, 7 H);

pub struct Builder {
    path: String,
    read_only: bool,
    enable_vacuum: bool,
}

impl Builder {
    /// Creates a builder for opening a local SQLite/Turso database at `path` (or `":memory:"`).
    pub fn new_local(path: &str) -> Self {
        Self {
            path: path.to_string(),
            read_only: false,
            enable_vacuum: false,
        }
    }

    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    pub fn experimental_vacuum(mut self, vacuum_enabled: bool) -> Self {
        self.enable_vacuum = vacuum_enabled;
        self
    }

    pub async fn build(self) -> Result<Database> {
        let flags = if self.read_only {
            OpenFlags::ReadOnly
        } else {
            OpenFlags::default()
        };
        let opts = DatabaseOpts::new().with_vacuum(self.enable_vacuum);
        Database::open_local(&self.path, flags, opts)
    }
}

#[derive(Clone)]
pub struct Database {
    inner: Arc<turso_core::Database>,
}

impl fmt::Debug for Database {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Database").finish()
    }
}

impl Database {
    /// Opens a local database file or `:memory:` instance directly via `turso_core`.
    #[inline(never)]
    pub fn open_local(path: &str, flags: OpenFlags, opts: DatabaseOpts) -> Result<Self> {
        let io: Arc<dyn IO> = if path == ":memory:" {
            Arc::new(MemoryIO::new())
        } else {
            Arc::new(PlatformIO::new()?)
        };
        let options = OpenOptions::new(Arc::new(SqliteDialect))
            .flags(flags)
            .db_opts(opts);
        let db = turso_core::Database::open(io, path, options)?;
        Ok(Self { inner: db })
    }

    pub fn connect(&self) -> Result<Connection> {
        let inner = self.inner.connect()?;
        Ok(Connection { inner })
    }
}

#[derive(Clone)]
pub struct Connection {
    inner: Arc<turso_core::Connection>,
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connection").finish()
    }
}

fn bind_params(stmt: &mut turso_core::Statement, params: Params) -> Result<()> {
    match params {
        Params::None => Ok(()),
        Params::Positional(values) => {
            for (i, val) in values.into_iter().enumerate() {
                let idx = NonZero::new(i + 1)
                    .ok_or_else(|| Error::Misuse("bind index must be non-zero".to_string()))?;
                if !stmt.parameters().has_slot(idx) {
                    return Err(Error::Misuse(format!("bind index {idx} is out of bounds")));
                }
                stmt.bind_at(idx, val.into())?;
            }
            Ok(())
        }
    }
}

async fn step_to_done_async(stmt: &mut turso_core::Statement) -> Result<()> {
    loop {
        match stmt.step()? {
            StepResult::Done => return Ok(()),
            StepResult::Row => continue,
            StepResult::IO | StepResult::Yield => {
                stmt._io().step()?;
                tokio::task::yield_now().await;
            }
            StepResult::Sleep { duration } => {
                if !duration.is_zero() {
                    tokio::time::sleep(duration).await;
                } else {
                    tokio::task::yield_now().await;
                }
                stmt._io().step()?;
            }
            StepResult::Interrupt => return Err(Error::Interrupt("interrupted".to_string())),
            StepResult::Busy => return Err(Error::Busy("database is locked".to_string())),
        }
    }
}

impl Connection {
    #[inline(never)]
    fn prepare_boxed(&self, sql: &str) -> Result<Box<turso_core::Statement>> {
        Ok(Box::new(self.inner.prepare(sql)?))
    }

    #[inline(never)]
    fn prepare_and_bind(&self, sql: &str, params: Params) -> Result<Box<turso_core::Statement>> {
        let mut stmt = Box::new(self.inner.prepare(sql)?);
        bind_params(&mut stmt, params)?;
        Ok(stmt)
    }

    #[inline(never)]
    fn consume_boxed(&self, sql: &str) -> Result<Option<(Box<turso_core::Statement>, usize)>> {
        match self.inner.consume_stmt(sql)? {
            Some((stmt, offset)) => Ok(Some((Box::new(stmt), offset))),
            None => Ok(None),
        }
    }

    pub fn busy_timeout(&self, duration: Duration) -> Result<()> {
        self.inner.set_busy_timeout(duration);
        Ok(())
    }

    pub fn set_busy_timeout(&self, duration: Duration) {
        self.inner.set_busy_timeout(duration);
    }

    pub fn set_query_timeout(&self, duration: Duration) {
        self.inner.set_query_timeout(duration);
    }

    pub fn get_auto_commit(&self) -> bool {
        self.inner.get_auto_commit()
    }

    pub fn last_insert_rowid(&self) -> i64 {
        self.inner.last_insert_rowid()
    }

    pub fn close(&self) -> Result<()> {
        self.inner.close().map_err(Error::from)
    }

    pub fn execute<S: AsRef<str>, P: IntoParams>(
        &self,
        sql: S,
        params: P,
    ) -> impl std::future::Future<Output = Result<u64>> + Send + use<S, P> {
        let prepared = params
            .into_params()
            .and_then(|p| self.prepare_and_bind(sql.as_ref(), p));
        async move {
            let mut stmt = prepared?;
            step_to_done_async(&mut stmt).await?;
            Ok(stmt.n_change() as u64)
        }
    }

    pub async fn execute_batch(&self, sql: impl AsRef<str>) -> Result<()> {
        let mut remaining = sql.as_ref();
        while let Some((mut stmt, offset)) = self.consume_boxed(remaining)? {
            step_to_done_async(&mut stmt).await?;
            remaining = &remaining[offset..];
        }
        Ok(())
    }

    pub fn query<S: AsRef<str>, P: IntoParams>(
        &self,
        sql: S,
        params: P,
    ) -> impl std::future::Future<Output = Result<Rows>> + Send + use<S, P> {
        let prepared = params
            .into_params()
            .and_then(|p| self.prepare_and_bind(sql.as_ref(), p));
        std::future::ready(prepared.map(|stmt| Rows { stmt }))
    }

    pub async fn pragma_update<V: fmt::Display>(
        &self,
        pragma_name: &str,
        pragma_value: V,
    ) -> Result<Vec<Row>> {
        let sql = format!("PRAGMA {pragma_name} = {pragma_value}");
        let mut rows = self.query(&sql, ()).await?;
        let mut collected = Vec::new();
        while let Some(row) = rows.next().await? {
            collected.push(row);
        }
        Ok(collected)
    }

    /// Prepares a single SQL statement for synchronous step-by-step execution.
    pub fn prepare_sync(&self, sql: impl AsRef<str>) -> Result<SyncStatement> {
        let stmt = self.prepare_boxed(sql.as_ref())?;
        Ok(SyncStatement { stmt })
    }

    /// Executes a SQL statement synchronously to completion (drain-ignoring any rows).
    pub fn execute_sync(&self, sql: impl AsRef<str>) -> Result<u64> {
        let mut stmt = self.prepare_boxed(sql.as_ref())?;
        loop {
            match stmt.step()? {
                StepResult::Done => return Ok(stmt.n_change() as u64),
                StepResult::Row => continue,
                StepResult::IO | StepResult::Yield => stmt._io().step()?,
                StepResult::Sleep { duration } => {
                    if !duration.is_zero() {
                        std::thread::sleep(duration);
                    }
                    stmt._io().step()?;
                }
                StepResult::Interrupt => return Err(Error::Interrupt("interrupted".to_string())),
                StepResult::Busy => return Err(Error::Busy("database is locked".to_string())),
            }
        }
    }
}

pub struct SyncStatement {
    stmt: Box<turso_core::Statement>,
}

impl SyncStatement {
    pub fn bind_positional(&mut self, index: usize, value: Value) -> Result<()> {
        let idx = NonZero::new(index)
            .ok_or_else(|| Error::Misuse("bind index must be non-zero".to_string()))?;
        if !self.stmt.parameters().has_slot(idx) {
            return Err(Error::Misuse(format!("bind index {idx} is out of bounds")));
        }
        self.stmt.bind_at(idx, value.into())?;
        Ok(())
    }

    pub fn column_count(&self) -> usize {
        self.stmt.num_columns()
    }

    pub fn column_name(&self, idx: usize) -> String {
        self.stmt.get_column_name(idx).into_owned()
    }

    pub fn column_decltype(&self, idx: usize) -> Option<String> {
        self.stmt.get_column_decltype(idx)
    }

    /// Advances the statement synchronously to the next row or completion.
    pub fn step_row(&mut self) -> Result<Option<Vec<Value>>> {
        loop {
            match self.stmt.step()? {
                StepResult::Done => return Ok(None),
                StepResult::Row => {
                    let cols = self.stmt.num_columns();
                    let row_ref = self
                        .stmt
                        .row()
                        .ok_or_else(|| Error::Misuse("statement holds no row".to_string()))?;
                    let mut out = Vec::with_capacity(cols);
                    for i in 0..cols {
                        let owned = row_ref
                            .get_value(i)
                            .as_value_ref()
                            .to_owned()
                            .map_err(LimboError::from)?;
                        out.push(Value::from(owned));
                    }
                    return Ok(Some(out));
                }
                StepResult::IO | StepResult::Yield => self.stmt._io().step()?,
                StepResult::Sleep { duration } => {
                    if !duration.is_zero() {
                        std::thread::sleep(duration);
                    }
                    self.stmt._io().step()?;
                }
                StepResult::Interrupt => return Err(Error::Interrupt("interrupted".to_string())),
                StepResult::Busy => return Err(Error::Busy("database is locked".to_string())),
            }
        }
    }
}

pub struct Rows {
    stmt: Box<turso_core::Statement>,
}

impl Rows {
    pub async fn next(&mut self) -> Result<Option<Row>> {
        loop {
            match self.stmt.step()? {
                StepResult::Done => return Ok(None),
                StepResult::Row => {
                    let cols = self.stmt.num_columns();
                    let row_ref = self
                        .stmt
                        .row()
                        .ok_or_else(|| Error::Misuse("statement holds no row".to_string()))?;
                    let mut values = Vec::with_capacity(cols);
                    for i in 0..cols {
                        let owned = row_ref
                            .get_value(i)
                            .as_value_ref()
                            .to_owned()
                            .map_err(LimboError::from)?;
                        values.push(owned);
                    }
                    return Ok(Some(Row { values }));
                }
                StepResult::IO | StepResult::Yield => {
                    self.stmt._io().step()?;
                    tokio::task::yield_now().await;
                }
                StepResult::Sleep { duration } => {
                    if !duration.is_zero() {
                        tokio::time::sleep(duration).await;
                    } else {
                        tokio::task::yield_now().await;
                    }
                    self.stmt._io().step()?;
                }
                StepResult::Interrupt => return Err(Error::Interrupt("interrupted".to_string())),
                StepResult::Busy => return Err(Error::Busy("database is locked".to_string())),
            }
        }
    }
}

#[derive(Debug)]
pub struct Row {
    values: Vec<turso_core::Value>,
}

impl Row {
    pub fn get_value(&self, idx: usize) -> Result<Value> {
        let val = self.values.get(idx).ok_or_else(|| {
            Error::Misuse(format!(
                "column index {idx} out of bounds (row has {} columns)",
                self.values.len()
            ))
        })?;
        Ok(Value::from(val.clone()))
    }

    pub fn get<T>(&self, idx: usize) -> Result<T>
    where
        T: FromValue,
    {
        let val = self.values.get(idx).ok_or_else(|| {
            Error::Misuse(format!(
                "column index {idx} out of bounds (row has {} columns)",
                self.values.len()
            ))
        })?;
        T::from_sql(val.clone()).map_err(|err| Error::ConversionFailure(err.to_string()))
    }
}
