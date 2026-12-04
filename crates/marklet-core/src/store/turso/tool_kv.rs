use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde_json::Value;

use super::rows::{query_optional, row_i64, row_str};
use super::sqlite_shim::params;
use super::TursoStore;

pub const MAX_KV_KEY_CHARS: usize = 256;
pub const MAX_KV_VALUE_BYTES: usize = 65_536;
pub const MAX_KV_KEYS_PER_TOOL: usize = 1_000;

/// Validate a `ctx.kv` key against length and emptiness constraints.
pub fn validate_kv_key(key: &str) -> Result<(), String> {
    if key.is_empty() {
        return Err("kv_invalid_key: key must not be empty".to_string());
    }
    if key.chars().count() > MAX_KV_KEY_CHARS {
        return Err(format!(
            "kv_invalid_key: key length exceeds {MAX_KV_KEY_CHARS} characters"
        ));
    }
    Ok(())
}

/// Serialize a `ctx.kv` JSON value and enforce the 64 KiB limit.
pub fn serialize_kv_value(value: &Value) -> Result<String, String> {
    let encoded = serde_json::to_string(value)
        .map_err(|e| format!("kv_value_too_large: failed to serialize KV value: {e}"))?;
    if encoded.len() > MAX_KV_VALUE_BYTES {
        return Err(format!(
            "kv_value_too_large: serialized value ({} bytes) exceeds 64 KiB ({MAX_KV_VALUE_BYTES} bytes) limit",
            encoded.len()
        ));
    }
    Ok(encoded)
}

pub(crate) fn format_kv_timestamp(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Millis, true)
}

impl TursoStore {
    /// Fetch an unexpired `ctx.kv` entry, lazily purging expired entries.
    pub async fn kv_get(
        &self,
        workspace_id: &str,
        tool_name: &str,
        key: &str,
    ) -> Result<Option<Value>, String> {
        validate_kv_key(key)?;
        let now = format_kv_timestamp(Utc::now());
        let conn = self.conn.lock().await;

        let entry = query_optional(
            &conn,
            "SELECT value_json, expires_at FROM tool_kv WHERE workspace_id = ?1 AND tool_name = ?2 AND key = ?3",
            params![workspace_id, tool_name, key],
            |row| Ok((row_str(row, 0)?, row_str(row, 1)?)),
        )
        .await?;

        let _ = conn
            .execute(
                "DELETE FROM tool_kv WHERE workspace_id = ?1 AND tool_name = ?2 AND expires_at <= ?3",
                params![workspace_id, tool_name, now.clone()],
            )
            .await;

        let Some((value_json, expires_at)) = entry else {
            return Ok(None);
        };
        if expires_at <= now {
            return Ok(None);
        }
        let parsed = serde_json::from_str(&value_json)
            .map_err(|e| format!("failed to parse tool_kv JSON: {e}"))?;
        Ok(Some(parsed))
    }

    /// Store or update a `ctx.kv` entry with mandatory TTL (already validated in ms).
    pub async fn kv_set(
        &self,
        workspace_id: &str,
        tool_name: &str,
        key: &str,
        value: &Value,
        ttl_ms: u64,
    ) -> Result<(), String> {
        validate_kv_key(key)?;
        let encoded = serialize_kv_value(value)?;
        let now_dt = Utc::now();
        let now = format_kv_timestamp(now_dt);
        let ttl_i64 = i64::try_from(ttl_ms)
            .map_err(|_| "kv_invalid_ttl: TTL exceeds supported range".to_string())?;
        let expires_at = format_kv_timestamp(now_dt + Duration::milliseconds(ttl_i64));

        let conn = self.conn.lock().await;
        conn.execute(
            "DELETE FROM tool_kv WHERE workspace_id = ?1 AND tool_name = ?2 AND expires_at <= ?3",
            params![workspace_id, tool_name, now.clone()],
        )
        .await
        .map_err(|e| e.to_string())?;

        let existing = query_optional(
            &conn,
            "SELECT 1 FROM tool_kv WHERE workspace_id = ?1 AND tool_name = ?2 AND key = ?3",
            params![workspace_id, tool_name, key],
            |_| Ok(()),
        )
        .await?;

        if existing.is_none() {
            let count = query_optional(
                &conn,
                "SELECT COUNT(*) FROM tool_kv WHERE workspace_id = ?1 AND tool_name = ?2",
                params![workspace_id, tool_name],
                |row| row_i64(row, 0),
            )
            .await?
            .unwrap_or(0);
            if count as usize >= MAX_KV_KEYS_PER_TOOL {
                return Err(format!(
                    "kv_quota_exceeded: tool `{tool_name}` reached limit of {MAX_KV_KEYS_PER_TOOL} keys"
                ));
            }
        }

        conn.execute(
            "INSERT INTO tool_kv (workspace_id, tool_name, key, value_json, expires_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(workspace_id, tool_name, key) DO UPDATE SET
               value_json = excluded.value_json,
               expires_at = excluded.expires_at,
               updated_at = excluded.updated_at",
            params![workspace_id, tool_name, key, encoded, expires_at, now],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Delete a `ctx.kv` entry if present.
    pub async fn kv_delete(
        &self,
        workspace_id: &str,
        tool_name: &str,
        key: &str,
    ) -> Result<(), String> {
        validate_kv_key(key)?;
        let conn = self.conn.lock().await;
        conn.execute(
            "DELETE FROM tool_kv WHERE workspace_id = ?1 AND tool_name = ?2 AND key = ?3",
            params![workspace_id, tool_name, key],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }
}
