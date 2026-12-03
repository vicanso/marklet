use serde_json::{json, Number, Value};
use sqlx::mysql::MySqlRow;
use sqlx::postgres::PgRow;
use sqlx::sqlite::SqliteRow;
use sqlx::{Column, Row, TypeInfo, ValueRef};

pub(super) fn bind_sqlite<'q>(
    q: sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments>,
    v: &'q Value,
) -> sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments> {
    match v {
        Value::Null => q.bind(Option::<String>::None),
        Value::Bool(b) => q.bind(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                q.bind(i)
            } else if let Some(f) = n.as_f64() {
                q.bind(f)
            } else {
                q.bind(n.to_string())
            }
        }
        Value::String(s) => q.bind(s.as_str()),
        Value::Array(_) | Value::Object(_) => q.bind(v.to_string()),
    }
}

pub(super) fn bind_pg<'q>(
    q: sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>,
    v: &'q Value,
) -> sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments> {
    match v {
        Value::Null => q.bind(Option::<String>::None),
        Value::Bool(b) => q.bind(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                q.bind(i)
            } else if let Some(f) = n.as_f64() {
                q.bind(f)
            } else {
                q.bind(n.to_string())
            }
        }
        Value::String(s) => q.bind(s.clone()),
        Value::Array(_) | Value::Object(_) => q.bind(sqlx::types::Json(v.clone())),
    }
}

pub(super) fn bind_mysql<'q>(
    q: sqlx::query::Query<'q, sqlx::MySql, sqlx::mysql::MySqlArguments>,
    v: &'q Value,
) -> sqlx::query::Query<'q, sqlx::MySql, sqlx::mysql::MySqlArguments> {
    match v {
        Value::Null => q.bind(Option::<String>::None),
        Value::Bool(b) => q.bind(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                q.bind(i)
            } else if let Some(u) = n.as_u64() {
                q.bind(u)
            } else if let Some(f) = n.as_f64() {
                q.bind(f)
            } else {
                q.bind(n.to_string())
            }
        }
        Value::String(s) => q.bind(s.clone()),
        Value::Array(_) | Value::Object(_) => q.bind(sqlx::types::Json(v.clone())),
    }
}

fn json_float(f: f64) -> Value {
    Number::from_f64(f)
        .map(Value::Number)
        .unwrap_or_else(|| Value::String(f.to_string()))
}

fn hex_bytes(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(2 + bytes.len() * 2);
    s.push_str("0x");
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

pub(super) fn collect_columns_sqlite(row: &SqliteRow) -> Vec<Value> {
    row.columns()
        .iter()
        .map(|c| json!({ "name": c.name(), "type": c.type_info().name() }))
        .collect()
}

pub(super) fn decode_sqlite_row(row: &SqliteRow) -> Value {
    let mut map = serde_json::Map::new();
    for (idx, col) in row.columns().iter().enumerate() {
        let val = match row.try_get_raw(idx) {
            Ok(raw) if raw.is_null() => Value::Null,
            Ok(raw) => match raw.type_info().name() {
                "BOOLEAN" => row.try_get::<bool, _>(idx).map(Value::Bool).unwrap_or(Value::Null),
                "INTEGER" => row.try_get::<i64, _>(idx).map(|n| json!(n)).unwrap_or(Value::Null),
                "REAL" | "NUMERIC" => row.try_get::<f64, _>(idx).map(json_float).unwrap_or(Value::Null),
                "BLOB" => row
                    .try_get::<Vec<u8>, _>(idx)
                    .map(|b| Value::String(hex_bytes(&b)))
                    .unwrap_or(Value::Null),
                _ => row
                    .try_get::<String, _>(idx)
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            },
            Err(_) => Value::Null,
        };
        map.insert(col.name().to_string(), val);
    }
    Value::Object(map)
}

pub(super) fn collect_columns_pg(row: &PgRow) -> Vec<Value> {
    row.columns()
        .iter()
        .map(|c| json!({ "name": c.name(), "type": c.type_info().name() }))
        .collect()
}

pub(super) fn decode_pg_row(row: &PgRow) -> Value {
    let mut map = serde_json::Map::new();
    for (idx, col) in row.columns().iter().enumerate() {
        let val = match row.try_get_raw(idx) {
            Ok(raw) if raw.is_null() => Value::Null,
            Ok(_) => match col.type_info().name() {
                "BOOL" => row.try_get::<bool, _>(idx).map(Value::Bool).unwrap_or(Value::Null),
                "INT2" => row.try_get::<i16, _>(idx).map(|n| json!(n)).unwrap_or(Value::Null),
                "INT4" => row.try_get::<i32, _>(idx).map(|n| json!(n)).unwrap_or(Value::Null),
                "INT8" => row.try_get::<i64, _>(idx).map(|n| json!(n)).unwrap_or(Value::Null),
                "FLOAT4" => row.try_get::<f32, _>(idx).map(|f| json_float(f as f64)).unwrap_or(Value::Null),
                "FLOAT8" => row.try_get::<f64, _>(idx).map(json_float).unwrap_or(Value::Null),
                "JSON" | "JSONB" => row.try_get::<Value, _>(idx).unwrap_or(Value::Null),
                "TIMESTAMPTZ" => row
                    .try_get::<chrono::DateTime<chrono::Utc>, _>(idx)
                    .map(|dt| Value::String(dt.to_rfc3339()))
                    .unwrap_or(Value::Null),
                "TIMESTAMP" => row
                    .try_get::<chrono::NaiveDateTime, _>(idx)
                    .map(|dt| Value::String(dt.to_string()))
                    .unwrap_or(Value::Null),
                "DATE" => row
                    .try_get::<chrono::NaiveDate, _>(idx)
                    .map(|d| Value::String(d.to_string()))
                    .unwrap_or(Value::Null),
                "BYTEA" => row
                    .try_get::<Vec<u8>, _>(idx)
                    .map(|b| Value::String(hex_bytes(&b)))
                    .unwrap_or(Value::Null),
                _ => row
                    .try_get::<String, _>(idx)
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            },
            Err(_) => Value::Null,
        };
        map.insert(col.name().to_string(), val);
    }
    Value::Object(map)
}

pub(super) fn collect_columns_mysql(row: &MySqlRow) -> Vec<Value> {
    row.columns()
        .iter()
        .map(|c| json!({ "name": c.name(), "type": c.type_info().name() }))
        .collect()
}

pub(super) fn decode_mysql_row(row: &MySqlRow) -> Value {
    let mut map = serde_json::Map::new();
    for (idx, col) in row.columns().iter().enumerate() {
        let val = match row.try_get_raw(idx) {
            Ok(raw) if raw.is_null() => Value::Null,
            Ok(_) => match col.type_info().name() {
                "BOOLEAN" => row.try_get::<bool, _>(idx).map(Value::Bool).unwrap_or(Value::Null),
                "TINYINT" | "SMALLINT" | "INT" | "MEDIUMINT" | "BIGINT" => {
                    row.try_get::<i64, _>(idx).map(|n| json!(n)).unwrap_or(Value::Null)
                }
                "TINYINT UNSIGNED" | "SMALLINT UNSIGNED" | "INT UNSIGNED" | "MEDIUMINT UNSIGNED"
                | "BIGINT UNSIGNED" => row.try_get::<u64, _>(idx).map(|n| json!(n)).unwrap_or(Value::Null),
                "FLOAT" => row.try_get::<f32, _>(idx).map(|f| json_float(f as f64)).unwrap_or(Value::Null),
                "DOUBLE" => row.try_get::<f64, _>(idx).map(json_float).unwrap_or(Value::Null),
                "JSON" => row.try_get::<Value, _>(idx).unwrap_or(Value::Null),
                "TIMESTAMP" => row
                    .try_get::<chrono::DateTime<chrono::Utc>, _>(idx)
                    .map(|dt| Value::String(dt.to_rfc3339()))
                    .unwrap_or(Value::Null),
                "DATETIME" => row
                    .try_get::<chrono::NaiveDateTime, _>(idx)
                    .map(|dt| Value::String(dt.to_string()))
                    .unwrap_or(Value::Null),
                "DATE" => row
                    .try_get::<chrono::NaiveDate, _>(idx)
                    .map(|d| Value::String(d.to_string()))
                    .unwrap_or(Value::Null),
                "BLOB" | "TINYBLOB" | "MEDIUMBLOB" | "LONGBLOB" | "BINARY" | "VARBINARY" => row
                    .try_get::<Vec<u8>, _>(idx)
                    .map(|b| Value::String(hex_bytes(&b)))
                    .unwrap_or(Value::Null),
                _ => row
                    .try_get::<String, _>(idx)
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            },
            Err(_) => Value::Null,
        };
        map.insert(col.name().to_string(), val);
    }
    Value::Object(map)
}
