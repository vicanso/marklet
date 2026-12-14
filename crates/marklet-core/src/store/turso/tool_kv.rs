use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde_json::Value;
use crate::store::db::params;

use super::rows::{query_all, query_optional, row_i64, row_str};
use super::TursoStore;

pub const MAX_KV_KEY_CHARS: usize = 256;
pub const MAX_KV_VALUE_BYTES: usize = 262_144;
pub const MAX_KV_KEYS_PER_SCOPE: usize = 2_000;
pub const MAX_KV_KEYS_PER_TOOL: usize = MAX_KV_KEYS_PER_SCOPE;
pub const MAX_L1_KV_ENTRIES: usize = 1_024;
pub const MAX_L1_KV_BYTES: usize = 8 * 1024 * 1024;
pub const WORKSPACE_KV_OWNER: &str = "__workspace__";

/// Isolation scope for `ctx.kv` entries (`tool` per-tool or `workspace` shared).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KvScope {
    #[default]
    Tool,
    Workspace,
}

impl KvScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tool => "tool",
            Self::Workspace => "workspace",
        }
    }

    pub fn parse_str(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "tool" => Ok(Self::Tool),
            "workspace" => Ok(Self::Workspace),
            other => Err(format!(
                "kv_invalid_scope: invalid scope `{other}`; expected 'tool' or 'workspace'"
            )),
        }
    }

    pub fn owner_id<'a>(self, tool_name: &'a str) -> &'a str {
        match self {
            Self::Tool => tool_name,
            Self::Workspace => WORKSPACE_KV_OWNER,
        }
    }
}

/// Write options for `ctx.kv.set`.
#[derive(Debug, Clone, Copy)]
pub struct KvSetOptions {
    pub ttl_ms: u64,
    pub scope: KvScope,
    pub nx: bool,
    pub memory_only: bool,
}

#[derive(Debug, Clone)]
struct L1KvEntry {
    value: Value,
    expires_at_ms: i64,
    last_access_seq: u64,
    memory_only: bool,
    approx_bytes: usize,
}

pub(crate) enum L1KvLookup {
    Hit(Value),
    ExpiredMemoryOnly,
    Miss,
}

/// Process-local in-memory L1 LRU+TTL cache paired with Turso L2 persistence.
#[derive(Default)]
pub(crate) struct L1KvCache {
    entries: HashMap<(String, String, String), L1KvEntry>,
    seq: u64,
    total_bytes: usize,
}

impl L1KvCache {
    fn next_seq(&mut self) -> u64 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }

    pub(crate) fn get(&mut self, workspace_id: &str, owner: &str, key: &str, now_ms: i64) -> L1KvLookup {
        let lookup_key = (workspace_id.to_string(), owner.to_string(), key.to_string());
        let Some(entry) = self.entries.get(&lookup_key) else {
            return L1KvLookup::Miss;
        };
        if entry.expires_at_ms <= now_ms {
            let removed = self.entries.remove(&lookup_key).expect("checked present");
            self.total_bytes = self.total_bytes.saturating_sub(removed.approx_bytes);
            return if removed.memory_only {
                L1KvLookup::ExpiredMemoryOnly
            } else {
                L1KvLookup::Miss
            };
        }
        let val = entry.value.clone();
        let next = self.next_seq();
        if let Some(mut_entry) = self.entries.get_mut(&lookup_key) {
            mut_entry.last_access_seq = next;
        }
        L1KvLookup::Hit(val)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn insert(
        &mut self,
        workspace_id: &str,
        owner: &str,
        key: &str,
        value: Value,
        approx_value_bytes: usize,
        expires_at_ms: i64,
        memory_only: bool,
        now_ms: i64,
    ) {
        self.purge_expired(now_ms);
        let cache_key = (workspace_id.to_string(), owner.to_string(), key.to_string());
        let entry_bytes = workspace_id.len() + owner.len() + key.len() + approx_value_bytes;
        if let Some(prev) = self.entries.remove(&cache_key) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.approx_bytes);
        }
        while !self.entries.is_empty()
            && (self.entries.len() >= MAX_L1_KV_ENTRIES
                || self.total_bytes.saturating_add(entry_bytes) > MAX_L1_KV_BYTES)
        {
            // Prefer evicting L2-backed entries first so `memory_only` items aren't lost early.
            let victim = self
                .entries
                .iter()
                .filter(|(_, entry)| !entry.memory_only)
                .min_by_key(|(_, entry)| entry.last_access_seq)
                .or_else(|| {
                    self.entries
                        .iter()
                        .min_by_key(|(_, entry)| entry.last_access_seq)
                })
                .map(|(k, _)| k.clone());
            if let Some(victim_key) = victim {
                if let Some(removed) = self.entries.remove(&victim_key) {
                    self.total_bytes = self.total_bytes.saturating_sub(removed.approx_bytes);
                }
            } else {
                break;
            }
        }
        let seq = self.next_seq();
        self.total_bytes = self.total_bytes.saturating_add(entry_bytes);
        self.entries.insert(
            cache_key,
            L1KvEntry {
                value,
                expires_at_ms,
                last_access_seq: seq,
                memory_only,
                approx_bytes: entry_bytes,
            },
        );
    }

    pub(crate) fn remove(&mut self, workspace_id: &str, owner: &str, key: &str) {
        if let Some(removed) =
            self.entries
                .remove(&(workspace_id.to_string(), owner.to_string(), key.to_string()))
        {
            self.total_bytes = self.total_bytes.saturating_sub(removed.approx_bytes);
        }
    }

    pub(crate) fn purge_expired(&mut self, now_ms: i64) {
        self.entries.retain(|_, v| v.expires_at_ms > now_ms);
        self.total_bytes = self.entries.values().map(|v| v.approx_bytes).sum();
    }
}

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

/// Serialize a `ctx.kv` JSON value and enforce the 256 KiB limit.
pub fn serialize_kv_value(value: &Value) -> Result<String, String> {
    let encoded = serde_json::to_string(value)
        .map_err(|e| format!("kv_value_too_large: failed to serialize KV value: {e}"))?;
    if encoded.len() > MAX_KV_VALUE_BYTES {
        return Err(format!(
            "kv_value_too_large: serialized value ({} bytes) exceeds 256 KiB ({MAX_KV_VALUE_BYTES} bytes) limit",
            encoded.len()
        ));
    }
    Ok(encoded)
}

pub(crate) fn format_kv_timestamp(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn parse_kv_timestamp_ms(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|d| d.timestamp_millis())
}

impl TursoStore {
    pub(crate) fn purge_expired_l1_kv(&self) {
        let now_ms = Utc::now().timestamp_millis();
        if let Ok(mut guard) = self.l1_kv.lock() {
            guard.purge_expired(now_ms);
        }
    }

    /// Reads an unexpired entry from L1 memory cache, falling back read-only to L2 Turso on miss.
    pub async fn kv_get_scoped(
        &self,
        workspace_id: &str,
        tool_name: &str,
        scope: KvScope,
        key: &str,
    ) -> Result<Option<Value>, String> {
        self.kv_get_scoped_boxed(workspace_id, tool_name, scope, key)
            .await
    }

    #[inline(never)]
    fn kv_get_scoped_boxed<'a>(
        &'a self,
        workspace_id: &'a str,
        tool_name: &'a str,
        scope: KvScope,
        key: &'a str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Option<Value>, String>> + Send + 'a>,
    > {
        Box::pin(self.kv_get_scoped_inner(workspace_id, tool_name, scope, key))
    }

    async fn kv_get_scoped_inner(
        &self,
        workspace_id: &str,
        tool_name: &str,
        scope: KvScope,
        key: &str,
    ) -> Result<Option<Value>, String> {
        validate_kv_key(key)?;
        let owner = scope.owner_id(tool_name);
        let now_dt = Utc::now();
        let now_ms = now_dt.timestamp_millis();

        {
            let mut l1 = self.l1_kv.lock().expect("l1_kv mutex");
            match l1.get(workspace_id, owner, key, now_ms) {
                L1KvLookup::Hit(v) => return Ok(Some(v)),
                L1KvLookup::ExpiredMemoryOnly => return Ok(None),
                L1KvLookup::Miss => {}
            }
        }

        let now = format_kv_timestamp(now_dt);
        let entry = {
            let conn = self.conn.lock().await;
            query_optional(
                &conn,
                "SELECT value_json, expires_at FROM tool_kv WHERE workspace_id = ?1 AND tool_name = ?2 AND key = ?3",
                params![workspace_id, owner, key],
                |row| Ok((row_str(row, 0)?, row_str(row, 1)?)),
            )
            .await?
        };

        let Some((value_json, expires_at)) = entry else {
            return Ok(None);
        };
        if expires_at <= now {
            return Ok(None);
        }
        let parsed: Value = serde_json::from_str(&value_json)
            .map_err(|e| format!("failed to parse tool_kv JSON: {e}"))?;
        if let Some(exp_ms) = parse_kv_timestamp_ms(&expires_at)
            && exp_ms > now_ms
        {
            let mut l1 = self.l1_kv.lock().expect("l1_kv mutex");
            l1.insert(
                workspace_id,
                owner,
                key,
                parsed.clone(),
                value_json.len(),
                exp_ms,
                false,
                now_ms,
            );
        }
        Ok(Some(parsed))
    }

    /// Stores a `ctx.kv` entry in local L1+L2 (or L1-only), auto-evicting old entries on capacity.
    pub async fn kv_set_scoped(
        &self,
        workspace_id: &str,
        tool_name: &str,
        key: &str,
        value: &Value,
        opts: KvSetOptions,
    ) -> Result<bool, String> {
        self.kv_set_scoped_boxed(workspace_id, tool_name, key, value, opts)
            .await
    }

    #[inline(never)]
    fn kv_set_scoped_boxed<'a>(
        &'a self,
        workspace_id: &'a str,
        tool_name: &'a str,
        key: &'a str,
        value: &'a Value,
        opts: KvSetOptions,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<bool, String>> + Send + 'a>> {
        Box::pin(self.kv_set_scoped_inner(workspace_id, tool_name, key, value, opts))
    }

    async fn kv_set_scoped_inner(
        &self,
        workspace_id: &str,
        tool_name: &str,
        key: &str,
        value: &Value,
        opts: KvSetOptions,
    ) -> Result<bool, String> {
        validate_kv_key(key)?;
        let encoded = serialize_kv_value(value)?;
        let encoded_len = encoded.len();
        let now_dt = Utc::now();
        let now_ms = now_dt.timestamp_millis();
        let now = format_kv_timestamp(now_dt);
        let ttl_i64 = i64::try_from(opts.ttl_ms)
            .map_err(|_| "kv_invalid_ttl: TTL exceeds supported range".to_string())?;
        let expires_dt = now_dt + Duration::milliseconds(ttl_i64);
        let expires_at_ms = expires_dt.timestamp_millis();
        let expires_at = format_kv_timestamp(expires_dt);
        let owner = opts.scope.owner_id(tool_name);

        if opts.memory_only {
            if opts.nx {
                let present_in_l1 = {
                    let mut l1 = self.l1_kv.lock().expect("l1_kv mutex");
                    match l1.get(workspace_id, owner, key, now_ms) {
                        L1KvLookup::Hit(_) => Some(true),
                        L1KvLookup::ExpiredMemoryOnly => Some(false),
                        L1KvLookup::Miss => None,
                    }
                };
                match present_in_l1 {
                    Some(true) => return Ok(false),
                    Some(false) => {}
                    None => {
                        let existing_l2 = {
                            let conn = self.conn.lock().await;
                            query_optional(
                                &conn,
                                "SELECT 1 FROM tool_kv WHERE workspace_id = ?1 AND tool_name = ?2 AND key = ?3 AND expires_at > ?4",
                                params![workspace_id, owner, key, now.clone()],
                                |_| Ok(()),
                            )
                            .await?
                        };
                        if existing_l2.is_some() {
                            return Ok(false);
                        }
                    }
                }
            }
            let mut l1 = self.l1_kv.lock().expect("l1_kv mutex");
            l1.insert(
                workspace_id,
                owner,
                key,
                value.clone(),
                encoded_len,
                expires_at_ms,
                true,
                now_ms,
            );
            return Ok(true);
        }

        let evicted_keys: Vec<String> = {
            let conn = self.conn.lock().await;
            conn.execute(
                "DELETE FROM tool_kv WHERE workspace_id = ?1 AND tool_name = ?2 AND expires_at <= ?3",
                params![workspace_id, owner, now.clone()],
            )
            .await
            .map_err(|e| e.to_string())?;

            let existing = query_optional(
                &conn,
                "SELECT 1 FROM tool_kv WHERE workspace_id = ?1 AND tool_name = ?2 AND key = ?3",
                params![workspace_id, owner, key],
                |_| Ok(()),
            )
            .await?;

            if opts.nx && existing.is_some() {
                return Ok(false);
            }

            let mut victims = Vec::new();
            if existing.is_none() {
                let count = query_optional(
                    &conn,
                    "SELECT COUNT(*) FROM tool_kv WHERE workspace_id = ?1 AND tool_name = ?2",
                    params![workspace_id, owner],
                    |row| row_i64(row, 0),
                )
                .await?
                .unwrap_or(0)
                .max(0) as usize;
                if count >= MAX_KV_KEYS_PER_SCOPE {
                    let evict_count = (count - MAX_KV_KEYS_PER_SCOPE + 1) as i64;
                    victims = query_all(
                        &conn,
                        "SELECT key FROM tool_kv WHERE workspace_id = ?1 AND tool_name = ?2 ORDER BY expires_at ASC, updated_at ASC LIMIT ?3",
                        params![workspace_id, owner, evict_count],
                        |row| row_str(row, 0),
                    )
                    .await?;
                    for victim_key in &victims {
                        conn.execute(
                            "DELETE FROM tool_kv WHERE workspace_id = ?1 AND tool_name = ?2 AND key = ?3",
                            params![workspace_id, owner, victim_key.as_str()],
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                    }
                }
            }

            conn.execute(
                "INSERT INTO tool_kv (workspace_id, tool_name, key, value_json, expires_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(workspace_id, tool_name, key) DO UPDATE SET
                   value_json = excluded.value_json,
                   expires_at = excluded.expires_at,
                   updated_at = excluded.updated_at",
                params![workspace_id, owner, key, encoded, expires_at, now],
            )
            .await
            .map_err(|e| e.to_string())?;
            victims
        };

        let mut l1 = self.l1_kv.lock().expect("l1_kv mutex");
        for victim_key in evicted_keys {
            l1.remove(workspace_id, owner, &victim_key);
        }
        l1.insert(
            workspace_id,
            owner,
            key,
            value.clone(),
            encoded_len,
            expires_at_ms,
            false,
            now_ms,
        );
        Ok(true)
    }

    /// Deletes a `ctx.kv` entry from local L1 memory and L2 Turso storage.
    pub async fn kv_delete_scoped(
        &self,
        workspace_id: &str,
        tool_name: &str,
        scope: KvScope,
        key: &str,
    ) -> Result<(), String> {
        validate_kv_key(key)?;
        let owner = scope.owner_id(tool_name);
        {
            let mut l1 = self.l1_kv.lock().expect("l1_kv mutex");
            l1.remove(workspace_id, owner, key);
        }
        let conn = self.conn.lock().await;
        conn.execute(
            "DELETE FROM tool_kv WHERE workspace_id = ?1 AND tool_name = ?2 AND key = ?3",
            params![workspace_id, owner, key],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Fetch an unexpired tool-scoped `ctx.kv` entry.
    pub async fn kv_get(
        &self,
        workspace_id: &str,
        tool_name: &str,
        key: &str,
    ) -> Result<Option<Value>, String> {
        self.kv_get_scoped(workspace_id, tool_name, KvScope::Tool, key)
            .await
    }

    /// Store or update a tool-scoped `ctx.kv` entry with mandatory TTL (already validated in ms).
    pub async fn kv_set(
        &self,
        workspace_id: &str,
        tool_name: &str,
        key: &str,
        value: &Value,
        ttl_ms: u64,
    ) -> Result<(), String> {
        let _ = self
            .kv_set_scoped(
                workspace_id,
                tool_name,
                key,
                value,
                KvSetOptions {
                    ttl_ms,
                    scope: KvScope::Tool,
                    nx: false,
                    memory_only: false,
                },
            )
            .await?;
        Ok(())
    }

    /// Delete a tool-scoped `ctx.kv` entry if present.
    pub async fn kv_delete(
        &self,
        workspace_id: &str,
        tool_name: &str,
        key: &str,
    ) -> Result<(), String> {
        self.kv_delete_scoped(workspace_id, tool_name, KvScope::Tool, key)
            .await
    }
}

#[derive(Debug, Clone)]
enum OverlayKvEntry {
    Present {
        value: Value,
        expires_at: DateTime<Utc>,
        updated_at: DateTime<Utc>,
    },
    Deleted,
}

/// Shared isolated in-memory KV overlay used by both `TestSandbox` and `EvalSandbox`.
#[derive(Debug, Default)]
pub struct InMemoryKvOverlay {
    seeded: BTreeMap<String, Value>,
    overrides: HashMap<(String, String), OverlayKvEntry>,
}

impl InMemoryKvOverlay {
    pub fn new(seeded: BTreeMap<String, Value>) -> Self {
        Self {
            seeded,
            overrides: HashMap::new(),
        }
    }

    fn seeded_for(&self, scope: KvScope, key: &str) -> Option<&Value> {
        match scope {
            KvScope::Tool => self.seeded.get(key),
            KvScope::Workspace => self.seeded.get(&format!("workspace:{key}")),
        }
    }

    pub fn get(
        &mut self,
        tool_name: &str,
        scope: KvScope,
        key: &str,
    ) -> Result<Option<Value>, String> {
        validate_kv_key(key)?;
        let now = Utc::now();
        let owner = scope.owner_id(tool_name).to_string();
        let map_key = (owner, key.to_string());
        if let Some(entry) = self.overrides.get(&map_key).cloned() {
            return match entry {
                OverlayKvEntry::Deleted => Ok(None),
                OverlayKvEntry::Present {
                    value, expires_at, ..
                } => {
                    if expires_at <= now {
                        self.overrides.insert(map_key, OverlayKvEntry::Deleted);
                        Ok(None)
                    } else {
                        Ok(Some(value))
                    }
                }
            };
        }
        Ok(self.seeded_for(scope, key).cloned())
    }

    pub fn set(
        &mut self,
        tool_name: &str,
        key: &str,
        value: &Value,
        opts: KvSetOptions,
    ) -> Result<bool, String> {
        validate_kv_key(key)?;
        let _ = serialize_kv_value(value)?;
        let now = Utc::now();
        let ttl_i64 = i64::try_from(opts.ttl_ms)
            .map_err(|_| "kv_invalid_ttl: TTL exceeds supported range".to_string())?;
        let expires_at = now + Duration::milliseconds(ttl_i64);
        let owner = opts.scope.owner_id(tool_name).to_string();

        self.overrides.retain(|(o, _), entry| {
            if o != &owner {
                return true;
            }
            match entry {
                OverlayKvEntry::Deleted => true,
                OverlayKvEntry::Present { expires_at, .. } => *expires_at > now,
            }
        });

        let target_key = (owner.clone(), key.to_string());
        let already_active = match self.overrides.get(&target_key) {
            Some(OverlayKvEntry::Present { .. }) => true,
            Some(OverlayKvEntry::Deleted) => false,
            None => self.seeded_for(opts.scope, key).is_some(),
        };
        if opts.nx && already_active {
            return Ok(false);
        }

        if !already_active {
            let mut active_keys: HashSet<String> = match opts.scope {
                KvScope::Tool => self.seeded.keys().cloned().collect(),
                KvScope::Workspace => self
                    .seeded
                    .keys()
                    .filter_map(|k| k.strip_prefix("workspace:").map(str::to_string))
                    .collect(),
            };
            for ((o, k), entry) in &self.overrides {
                if o == &owner {
                    match entry {
                        OverlayKvEntry::Deleted => {
                            active_keys.remove(k);
                        }
                        OverlayKvEntry::Present { .. } => {
                            active_keys.insert(k.clone());
                        }
                    }
                }
            }
            while active_keys.len() >= MAX_KV_KEYS_PER_SCOPE {
                if let Some((victim_key, _)) = self
                    .overrides
                    .iter()
                    .filter_map(|((o, k), entry)| match entry {
                        OverlayKvEntry::Present {
                            expires_at,
                            updated_at,
                            ..
                        } if o == &owner => Some((k.clone(), (*expires_at, *updated_at))),
                        _ => None,
                    })
                    .min_by_key(|(_, ts)| *ts)
                {
                    self.overrides
                        .insert((owner.clone(), victim_key.clone()), OverlayKvEntry::Deleted);
                    active_keys.remove(&victim_key);
                } else if let Some(seed_k) = active_keys.iter().next().cloned() {
                    self.overrides
                        .insert((owner.clone(), seed_k.clone()), OverlayKvEntry::Deleted);
                    active_keys.remove(&seed_k);
                } else {
                    break;
                }
            }
        }

        self.overrides.insert(
            target_key,
            OverlayKvEntry::Present {
                value: value.clone(),
                expires_at,
                updated_at: now,
            },
        );
        Ok(true)
    }

    pub fn delete(
        &mut self,
        tool_name: &str,
        scope: KvScope,
        key: &str,
    ) -> Result<(), String> {
        validate_kv_key(key)?;
        let owner = scope.owner_id(tool_name).to_string();
        self.overrides
            .insert((owner, key.to_string()), OverlayKvEntry::Deleted);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn l1_kv_enforces_byte_budget_and_prefers_evicting_l2_entries() {
        let mut cache = L1KvCache::default();
        let now = 1_000_i64;
        let ttl = 60_000_i64;
        let chunk_bytes = MAX_KV_VALUE_BYTES;

        // First insert a memory_only entry so it is older than subsequent L2 entries.
        cache.insert(
            "ws",
            "tool",
            "mem_key",
            json!({"m": 1}),
            100,
            now + ttl,
            true,
            now,
        );

        // Fill with large L2-backed entries until byte budget triggers eviction.
        let count_needed = (MAX_L1_KV_BYTES / chunk_bytes) + 4;
        for i in 0..count_needed {
            cache.insert(
                "ws",
                "tool",
                &format!("k_{i}"),
                json!({"i": i}),
                chunk_bytes,
                now + ttl,
                false,
                now,
            );
            assert!(cache.total_bytes <= MAX_L1_KV_BYTES);
        }

        // The older `memory_only` entry was preserved while L2-backed LRU entries were evicted.
        assert!(matches!(
            cache.get("ws", "tool", "mem_key", now),
            L1KvLookup::Hit(_)
        ));
    }

    #[test]
    fn l1_kv_total_bytes_stays_accurate_across_overwrite_remove_and_expiry() {
        let mut cache = L1KvCache::default();
        let now = 1_000_i64;
        cache.insert("w", "o", "a", json!(1), 500, now + 100, false, now);
        assert_eq!(cache.total_bytes, 3 + 500);

        // Overwrite same key updates total_bytes cleanly.
        cache.insert("w", "o", "a", json!(2), 200, now + 100, false, now);
        assert_eq!(cache.total_bytes, 3 + 200);

        // Expiring on read subtracts bytes.
        assert!(matches!(cache.get("w", "o", "a", now + 200), L1KvLookup::Miss));
        assert_eq!(cache.total_bytes, 0);

        // Re-insert one active and one short-lived entry, then purge_expired + remove.
        cache.insert("w", "o", "keep", json!(1), 300, now + 1_000, false, now);
        cache.insert("w", "o", "drop", json!(1), 400, now + 50, false, now);
        cache.purge_expired(now + 100);
        assert_eq!(cache.total_bytes, 6 + 300);

        cache.remove("w", "o", "keep");
        assert_eq!(cache.total_bytes, 0);
    }
}
