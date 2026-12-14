use serde_json::{json, Number, Value};
#[cfg(feature = "sql-remote")]
use sqlx::mysql::MySqlRow;
#[cfg(feature = "sql-remote")]
use sqlx::postgres::PgRow;
#[cfg(feature = "sql-remote")]
use sqlx::{Column, Row, TypeInfo, ValueRef};

pub(super) fn json_to_turso_value(v: &Value) -> crate::store::db::Value {
    match v {
        Value::Null => crate::store::db::Value::Null,
        Value::Bool(b) => crate::store::db::Value::Integer(i64::from(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                crate::store::db::Value::Integer(i)
            } else if let Some(f) = n.as_f64() {
                crate::store::db::Value::Real(f)
            } else {
                crate::store::db::Value::Text(n.to_string())
            }
        }
        Value::String(s) => crate::store::db::Value::Text(s.clone()),
        Value::Array(_) | Value::Object(_) => crate::store::db::Value::Text(v.to_string()),
    }
}

pub(super) fn decode_turso_value(val: crate::store::db::Value, decl_type: Option<&str>) -> Value {
    match val {
        crate::store::db::Value::Null => Value::Null,
        crate::store::db::Value::Integer(n) => {
            if decl_type.is_some_and(|t| {
                t.eq_ignore_ascii_case("BOOLEAN") || t.eq_ignore_ascii_case("BOOL")
            }) {
                Value::Bool(n != 0)
            } else {
                json!(n)
            }
        }
        crate::store::db::Value::Real(f) => json_float(f),
        crate::store::db::Value::Text(s) => Value::String(s),
        crate::store::db::Value::Blob(b) => Value::String(hex_bytes(&b)),
    }
}

#[cfg(feature = "sql-remote")]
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

#[cfg(feature = "sql-remote")]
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

#[cfg(feature = "sql-remote")]
pub(super) fn collect_columns_pg(row: &PgRow) -> Vec<Value> {
    row.columns()
        .iter()
        .map(|c| json!({ "name": c.name(), "type": c.type_info().name() }))
        .collect()
}

#[cfg(feature = "sql-remote")]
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

#[cfg(feature = "sql-remote")]
pub(super) fn collect_columns_mysql(row: &MySqlRow) -> Vec<Value> {
    row.columns()
        .iter()
        .map(|c| json!({ "name": c.name(), "type": c.type_info().name() }))
        .collect()
}

#[cfg(feature = "sql-remote")]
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
