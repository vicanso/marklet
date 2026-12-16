use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::RwLock;

use crate::config::kv_cache::{
    split_redis_urls, EffectiveKvBackend, EffectiveKvCacheConfig, EffectiveKvFallback,
};
use crate::config::secrets::{SecretRedactor, SecretResolver};

use super::turso::tool_kv::{
    serialize_kv_value, validate_kv_key, KvScope, KvSetOptions,
};
use super::turso::TursoStore;

const MAX_POOLED_REDIS_CLIENTS: usize = 32;

#[derive(Clone)]
enum PooledRedisConn {
    Standalone(redis::aio::ConnectionManager),
    Cluster(redis::cluster_async::ClusterConnection),
}

type PoolKey = (bool, Vec<String>, u64);

fn redis_pool() -> &'static RwLock<HashMap<PoolKey, PooledRedisConn>> {
    static POOL: OnceLock<RwLock<HashMap<PoolKey, PooledRedisConn>>> = OnceLock::new();
    POOL.get_or_init(|| RwLock::new(HashMap::new()))
}

#[derive(Debug, Clone, Serialize)]
pub struct KvConnectionTestResult {
    pub ok: bool,
    pub mode: String,
    pub latency_ms: u64,
    pub message: String,
}

/// Builds the full prefixed key for Redis / Redis Cluster isolation.
pub fn build_redis_kv_key(
    prefix: &str,
    workspace_id: &str,
    tool_name: &str,
    scope: KvScope,
    key: &str,
) -> String {
    let clean_prefix = prefix.trim().trim_end_matches(':');
    let pfx = if clean_prefix.is_empty() {
        "marklet"
    } else {
        clean_prefix
    };
    match scope {
        KvScope::Tool => format!("{pfx}:{workspace_id}:tool:{tool_name}:{key}"),
        KvScope::Workspace => format!("{pfx}:{workspace_id}:ws:{key}"),
    }
}

fn register_url_passwords(urls: &[String], redactor: &SecretRedactor) {
    for raw in urls {
        if let Some((_, rest)) = raw.split_once("://")
            && let Some((userinfo, _)) = rest.split_once('@')
        {
            if let Some((_, pass)) = userinfo.split_once(':') {
                redactor.register(pass);
            } else if !userinfo.is_empty() {
                redactor.register(userinfo);
            }
        }
    }
}

fn resolve_redis_targets(
    backend: EffectiveKvBackend,
    raw_url: &str,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<(bool, Vec<String>), String> {
    if raw_url.trim().is_empty() {
        return Err("kv_redis_config_error: redis_url is empty".to_string());
    }
    let resolved = resolver
        .resolve_secret_ref(raw_url, redactor)
        .map_err(|e| format!("kv_redis_secret_error: {e}"))?;
    let mut urls = Vec::new();
    for part in split_redis_urls(&resolved) {
        let item = resolver
            .resolve_secret_ref(&part, redactor)
            .map_err(|e| format!("kv_redis_secret_error: {e}"))?;
        for sub in split_redis_urls(&item) {
            urls.push(sub);
        }
    }
    if urls.is_empty() {
        return Err("kv_redis_config_error: redis_url resolved empty".to_string());
    }
    register_url_passwords(&urls, redactor);
    if !urls
        .iter()
        .all(|u| u.starts_with("redis://") || u.starts_with("rediss://"))
    {
        return Err(
            "kv_redis_config_error: redis_url entries must use redis:// or rediss://".to_string(),
        );
    }
    let is_cluster = backend == EffectiveKvBackend::RedisCluster || urls.len() > 1;
    Ok((is_cluster, urls))
}

fn build_redis_tcp_settings() -> redis::io::tcp::TcpSettings {
    let settings = redis::io::tcp::TcpSettings::default().set_nodelay(true);
    #[cfg(not(target_family = "wasm"))]
    let settings = {
        let keepalive = redis::io::tcp::socket2::TcpKeepalive::new()
            .with_time(Duration::from_secs(30))
            .with_interval(Duration::from_secs(10));
        settings.set_keepalive(keepalive)
    };
    settings
}

fn cluster_overall_timeout(timeout_ms: u64) -> Duration {
    Duration::from_millis(timeout_ms.clamp(100, 30_000))
        .saturating_mul(2)
        .clamp(Duration::from_millis(200), Duration::from_secs(60))
}

async fn connect_redis_fresh(
    is_cluster: bool,
    urls: &[String],
    timeout_ms: u64,
) -> Result<PooledRedisConn, String> {
    crate::ensure_tls_provider();
    let timeout = Duration::from_millis(timeout_ms.clamp(100, 30_000));
    let tcp_settings = build_redis_tcp_settings();
    if is_cluster {
        let overall_timeout = cluster_overall_timeout(timeout_ms);
        let client = redis::cluster::ClusterClient::builder(urls.iter().cloned())
            .connection_timeout(timeout)
            .response_timeout(timeout)
            .overall_response_timeout(Some(overall_timeout))
            .tcp_settings(tcp_settings)
            .retries(1)
            .build()
            .map_err(|e| format!("kv_redis_connect_error: {e}"))?;
        let conn = tokio::time::timeout(overall_timeout, client.get_async_connection())
            .await
            .map_err(|_| {
                format!(
                    "kv_redis_timeout: cluster connect timed out after {}ms",
                    overall_timeout.as_millis()
                )
            })?
            .map_err(|e| format!("kv_redis_connect_error: {e}"))?;
        Ok(PooledRedisConn::Cluster(conn))
    } else {
        let conn_info = redis::IntoConnectionInfo::into_connection_info(urls[0].as_str())
            .map_err(|e| format!("kv_redis_connect_error: {e}"))?
            .set_tcp_settings(tcp_settings);
        let client =
            redis::Client::open(conn_info).map_err(|e| format!("kv_redis_connect_error: {e}"))?;
        let cfg = redis::aio::ConnectionManagerConfig::new()
            .set_number_of_retries(1)
            .set_connection_timeout(Some(timeout))
            .set_response_timeout(Some(timeout));
        let mgr = tokio::time::timeout(timeout, redis::aio::ConnectionManager::new_with_config(client, cfg))
            .await
            .map_err(|_| format!("kv_redis_timeout: connect timed out after {timeout_ms}ms"))?
            .map_err(|e| format!("kv_redis_connect_error: {e}"))?;
        Ok(PooledRedisConn::Standalone(mgr))
    }
}

async fn acquire_redis_conn(
    is_cluster: bool,
    urls: &[String],
    timeout_ms: u64,
) -> Result<(PoolKey, PooledRedisConn, bool), String> {
    let key: PoolKey = (is_cluster, urls.to_vec(), timeout_ms);
    if let Some(existing) = redis_pool().read().await.get(&key).cloned() {
        return Ok((key, existing, true));
    }
    let fresh = connect_redis_fresh(is_cluster, urls, timeout_ms).await?;
    let mut guard = redis_pool().write().await;
    if let Some(existing) = guard.get(&key).cloned() {
        return Ok((key, existing, true));
    }
    if guard.len() >= MAX_POOLED_REDIS_CLIENTS {
        guard.clear();
    }
    guard.insert(key.clone(), fresh.clone());
    Ok((key, fresh, false))
}

async fn evict_redis_conn(key: &PoolKey) {
    redis_pool().write().await.remove(key);
}

fn is_non_retryable_redis_error(lower: &str) -> bool {
    [
        "wrongpass",
        "noauth",
        "wrongtype",
        "syntax error",
        "noperm",
        "invalid username-password",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn is_retryable_redis_disconnect(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    if lower.starts_with("kv_redis_timeout:") || is_non_retryable_redis_error(&lower) {
        return false;
    }
    [
        "broken pipe",
        "connection reset",
        "unexpected eof",
        "end of file",
        "eof",
        "connection closed",
        "channel closed",
        "stream closed",
        "broken connection",
        "io error",
        "os error 32",
        "os error 54",
        "os error 104",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn is_retryable_pooled_redis_error(err: &str, allow_timeout_retry: bool) -> bool {
    if is_retryable_redis_disconnect(err) {
        return true;
    }
    if !allow_timeout_retry {
        return false;
    }
    let lower = err.to_ascii_lowercase();
    if is_non_retryable_redis_error(&lower) {
        return false;
    }
    lower.starts_with("kv_redis_timeout:")
        || lower.contains("timed out")
        || lower.contains("operation timed out")
}

async fn exec_redis_cmd(
    conn: &mut PooledRedisConn,
    cmd: &redis::Cmd,
    timeout_ms: u64,
) -> Result<redis::Value, String> {
    let timeout = Duration::from_millis(timeout_ms.clamp(100, 30_000));
    match conn {
        PooledRedisConn::Standalone(mgr) => {
            tokio::time::timeout(timeout, cmd.query_async::<redis::Value>(mgr))
                .await
                .map_err(|_| format!("kv_redis_timeout: command timed out after {timeout_ms}ms"))?
                .map_err(|e| format!("kv_redis_error: {e}"))
        }
        PooledRedisConn::Cluster(cluster) => {
            let cluster_timeout = cluster_overall_timeout(timeout_ms);
            tokio::time::timeout(cluster_timeout, cmd.query_async::<redis::Value>(cluster))
                .await
                .map_err(|_| {
                    format!(
                        "kv_redis_timeout: cluster command timed out after {}ms",
                        cluster_timeout.as_millis()
                    )
                })?
                .map_err(|e| format!("kv_redis_error: {e}"))
        }
    }
}

/// Tests connectivity to a configured Redis or Redis Cluster endpoint with `PING`.
pub async fn test_kv_redis_connection(
    backend: EffectiveKvBackend,
    raw_url: &str,
    timeout_ms: u64,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<KvConnectionTestResult, String> {
    test_kv_redis_connection_boxed(backend, raw_url, timeout_ms, resolver, redactor).await
}

#[inline(never)]
fn test_kv_redis_connection_boxed<'a>(
    backend: EffectiveKvBackend,
    raw_url: &'a str,
    timeout_ms: u64,
    resolver: &'a SecretResolver,
    redactor: &'a SecretRedactor,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<KvConnectionTestResult, String>> + Send + 'a>,
> {
    Box::pin(test_kv_redis_connection_inner(
        backend,
        raw_url,
        timeout_ms,
        resolver,
        redactor,
    ))
}

async fn test_kv_redis_connection_inner(
    backend: EffectiveKvBackend,
    raw_url: &str,
    timeout_ms: u64,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<KvConnectionTestResult, String> {
    if backend == EffectiveKvBackend::Local {
        return Ok(KvConnectionTestResult {
            ok: true,
            mode: "local".to_string(),
            latency_ms: 0,
            message: "Local L1 memory + Turso cache active".to_string(),
        });
    }
    let (is_cluster, urls) = resolve_redis_targets(backend, raw_url, resolver, redactor)?;
    let mode_label = if is_cluster { "redis_cluster" } else { "redis" };
    let t0 = Instant::now();
    let mut conn = match connect_redis_fresh(is_cluster, &urls, timeout_ms).await {
        Ok(c) => c,
        Err(e) => return Err(redactor.redact_str(&e)),
    };
    let pong_val = match exec_redis_cmd(&mut conn, &redis::cmd("PING"), timeout_ms).await {
        Ok(p) => p,
        Err(e) => return Err(redactor.redact_str(&e)),
    };
    let pong: String = match redis::from_redis_value(pong_val) {
        Ok(p) => p,
        Err(e) => return Err(redactor.redact_str(&format!("kv_redis_error: {e}"))),
    };
    let latency_ms = t0.elapsed().as_millis() as u64;
    Ok(KvConnectionTestResult {
        ok: true,
        mode: mode_label.to_string(),
        latency_ms,
        message: format!("{mode_label} PING -> {pong} ({latency_ms}ms)"),
    })
}

async fn run_redis_cmd_with_policy(
    cfg: &EffectiveKvCacheConfig,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    cmd: redis::Cmd,
    allow_timeout_retry: bool,
) -> Result<redis::Value, String> {
    let (is_cluster, urls) =
        resolve_redis_targets(cfg.backend, &cfg.redis_url, resolver, redactor)?;
    let (pool_key, mut conn, from_pool) =
        acquire_redis_conn(is_cluster, &urls, cfg.timeout_ms).await?;
    match exec_redis_cmd(&mut conn, &cmd, cfg.timeout_ms).await {
        Ok(v) => Ok(v),
        Err(err) => {
            evict_redis_conn(&pool_key).await;
            if from_pool && is_retryable_pooled_redis_error(&err, allow_timeout_retry) {
                let (retry_key, mut fresh_conn, _) =
                    acquire_redis_conn(is_cluster, &urls, cfg.timeout_ms)
                        .await
                        .map_err(|e| redactor.redact_str(&e))?;
                return match exec_redis_cmd(&mut fresh_conn, &cmd, cfg.timeout_ms).await {
                    Ok(v) => Ok(v),
                    Err(err2) => {
                        evict_redis_conn(&retry_key).await;
                        Err(redactor.redact_str(&err2))
                    }
                };
            }
            Err(redactor.redact_str(&err))
        }
    }
}

fn require_local_store<'a>(store: Option<&'a Arc<TursoStore>>) -> Result<&'a Arc<TursoStore>, String> {
    store.ok_or_else(|| {
        "kv_store_unavailable: TursoStore is not attached for local cache".to_string()
    })
}

/// Reads an entry from configured KV cache (Redis/Cluster or Local L1+L2), honoring fallback policy.
pub async fn kv_engine_get(
    cfg: &EffectiveKvCacheConfig,
    store: Option<&Arc<TursoStore>>,
    workspace_id: &str,
    tool_name: &str,
    scope: KvScope,
    key: &str,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<Option<Value>, String> {
    kv_engine_get_boxed(
        cfg,
        store,
        workspace_id,
        tool_name,
        scope,
        key,
        resolver,
        redactor,
    )
    .await
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn kv_engine_get_boxed<'a>(
    cfg: &'a EffectiveKvCacheConfig,
    store: Option<&'a Arc<TursoStore>>,
    workspace_id: &'a str,
    tool_name: &'a str,
    scope: KvScope,
    key: &'a str,
    resolver: &'a SecretResolver,
    redactor: &'a SecretRedactor,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Option<Value>, String>> + Send + 'a>,
> {
    Box::pin(kv_engine_get_inner(
        cfg,
        store,
        workspace_id,
        tool_name,
        scope,
        key,
        resolver,
        redactor,
    ))
}

#[allow(clippy::too_many_arguments)]
async fn kv_engine_get_inner(
    cfg: &EffectiveKvCacheConfig,
    store: Option<&Arc<TursoStore>>,
    workspace_id: &str,
    tool_name: &str,
    scope: KvScope,
    key: &str,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<Option<Value>, String> {
    validate_kv_key(key)?;
    if cfg.backend == EffectiveKvBackend::Local {
        return require_local_store(store)?
            .kv_get_scoped(workspace_id, tool_name, scope, key)
            .await;
    }

    let full_key = build_redis_kv_key(&cfg.key_prefix, workspace_id, tool_name, scope, key);
    let mut cmd = redis::cmd("GET");
    cmd.arg(&full_key);
    let decoded = match run_redis_cmd_with_policy(cfg, resolver, redactor, cmd, true).await {
        Ok(val) => redis::from_redis_value::<Option<String>>(val)
            .map_err(|e| format!("kv_redis_error: {e}")),
        Err(err) => Err(err),
    };
    match decoded {
        Ok(Some(raw)) => serde_json::from_str(&raw)
            .map(Some)
            .map_err(|e| format!("kv_decode_error: failed to parse cached JSON: {e}")),
        Ok(None) => Ok(None),
        Err(err) => {
            let redacted = redactor.redact_str(&err);
            if cfg.fallback == EffectiveKvFallback::Local
                && let Some(local) = store
            {
                eprintln!("[marklet-kv] redis get failed, falling back to local cache: {redacted}");
                return local.kv_get_scoped(workspace_id, tool_name, scope, key).await;
            }
            Err(redacted)
        }
    }
}

/// Stores an entry in configured KV cache with mandatory TTL and optional `nx` / `memoryOnly`.
#[allow(clippy::too_many_arguments)]
pub async fn kv_engine_set(
    cfg: &EffectiveKvCacheConfig,
    store: Option<&Arc<TursoStore>>,
    workspace_id: &str,
    tool_name: &str,
    key: &str,
    value: &Value,
    opts: KvSetOptions,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<bool, String> {
    kv_engine_set_boxed(
        cfg,
        store,
        workspace_id,
        tool_name,
        key,
        value,
        opts,
        resolver,
        redactor,
    )
    .await
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn kv_engine_set_boxed<'a>(
    cfg: &'a EffectiveKvCacheConfig,
    store: Option<&'a Arc<TursoStore>>,
    workspace_id: &'a str,
    tool_name: &'a str,
    key: &'a str,
    value: &'a Value,
    opts: KvSetOptions,
    resolver: &'a SecretResolver,
    redactor: &'a SecretRedactor,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<bool, String>> + Send + 'a>> {
    Box::pin(kv_engine_set_inner(
        cfg,
        store,
        workspace_id,
        tool_name,
        key,
        value,
        opts,
        resolver,
        redactor,
    ))
}

#[allow(clippy::too_many_arguments)]
async fn kv_engine_set_inner(
    cfg: &EffectiveKvCacheConfig,
    store: Option<&Arc<TursoStore>>,
    workspace_id: &str,
    tool_name: &str,
    key: &str,
    value: &Value,
    opts: KvSetOptions,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<bool, String> {
    validate_kv_key(key)?;
    let encoded = serialize_kv_value(value)?;
    if opts.ttl_ms < 1_000 {
        return Err("kv_invalid_ttl: ttl must be at least 1s".to_string());
    }
    if cfg.backend == EffectiveKvBackend::Local {
        return require_local_store(store)?
            .kv_set_scoped(workspace_id, tool_name, key, value, opts)
            .await;
    }

    let full_key = build_redis_kv_key(&cfg.key_prefix, workspace_id, tool_name, opts.scope, key);
    let mut cmd = redis::cmd("SET");
    cmd.arg(&full_key).arg(&encoded).arg("PX").arg(opts.ttl_ms);
    if opts.nx {
        cmd.arg("NX");
    }
    match run_redis_cmd_with_policy(cfg, resolver, redactor, cmd, !opts.nx).await {
        Ok(redis::Value::Okay) => Ok(true),
        Ok(redis::Value::SimpleString(s)) if s.eq_ignore_ascii_case("OK") => Ok(true),
        Ok(redis::Value::Nil) => Ok(false),
        Ok(other) => Err(format!("kv_redis_error: unexpected SET response {other:?}")),
        Err(err) => {
            let redacted = redactor.redact_str(&err);
            if cfg.fallback == EffectiveKvFallback::Local
                && let Some(local) = store
            {
                eprintln!("[marklet-kv] redis set failed, falling back to local cache: {redacted}");
                return local
                    .kv_set_scoped(workspace_id, tool_name, key, value, opts)
                    .await;
            }
            Err(redacted)
        }
    }
}

/// Deletes an entry from configured KV cache, honoring fallback policy.
pub async fn kv_engine_delete(
    cfg: &EffectiveKvCacheConfig,
    store: Option<&Arc<TursoStore>>,
    workspace_id: &str,
    tool_name: &str,
    scope: KvScope,
    key: &str,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<(), String> {
    kv_engine_delete_boxed(
        cfg,
        store,
        workspace_id,
        tool_name,
        scope,
        key,
        resolver,
        redactor,
    )
    .await
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn kv_engine_delete_boxed<'a>(
    cfg: &'a EffectiveKvCacheConfig,
    store: Option<&'a Arc<TursoStore>>,
    workspace_id: &'a str,
    tool_name: &'a str,
    scope: KvScope,
    key: &'a str,
    resolver: &'a SecretResolver,
    redactor: &'a SecretRedactor,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>> {
    Box::pin(kv_engine_delete_inner(
        cfg,
        store,
        workspace_id,
        tool_name,
        scope,
        key,
        resolver,
        redactor,
    ))
}

#[allow(clippy::too_many_arguments)]
async fn kv_engine_delete_inner(
    cfg: &EffectiveKvCacheConfig,
    store: Option<&Arc<TursoStore>>,
    workspace_id: &str,
    tool_name: &str,
    scope: KvScope,
    key: &str,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<(), String> {
    validate_kv_key(key)?;
    if cfg.backend == EffectiveKvBackend::Local {
        return require_local_store(store)?
            .kv_delete_scoped(workspace_id, tool_name, scope, key)
            .await;
    }

    let full_key = build_redis_kv_key(&cfg.key_prefix, workspace_id, tool_name, scope, key);
    let mut cmd = redis::cmd("DEL");
    cmd.arg(&full_key);
    match run_redis_cmd_with_policy(cfg, resolver, redactor, cmd, true).await {
        Ok(_) => Ok(()),
        Err(err) => {
            let redacted = redactor.redact_str(&err);
            if cfg.fallback == EffectiveKvFallback::Local
                && let Some(local) = store
            {
                eprintln!("[marklet-kv] redis delete failed, falling back to local cache: {redacted}");
                return local
                    .kv_delete_scoped(workspace_id, tool_name, scope, key)
                    .await;
            }
            Err(redacted)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::turso::WorkspaceRecord;
    use serde_json::json;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;
    use tokio::sync::Mutex as TokioMutex;

    async fn read_resp_command<R: AsyncBufReadExt + Unpin>(
        reader: &mut R,
    ) -> Option<Vec<String>> {
        let mut header = String::new();
        loop {
            header.clear();
            let n = reader.read_line(&mut header).await.ok()?;
            if n == 0 {
                return None;
            }
            let trimmed = header.trim_end_matches(&['\r', '\n'][..]);
            if trimmed.is_empty() {
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix('*') {
                let count: usize = rest.parse().ok()?;
                let mut args = Vec::with_capacity(count);
                for _ in 0..count {
                    let mut len_line = String::new();
                    reader.read_line(&mut len_line).await.ok()?;
                    let len_trim = len_line.trim_end_matches(&['\r', '\n'][..]);
                    let len: usize = len_trim.strip_prefix('$')?.parse().ok()?;
                    let mut buf = vec![0u8; len + 2];
                    reader.read_exact(&mut buf).await.ok()?;
                    args.push(String::from_utf8_lossy(&buf[..len]).to_string());
                }
                return Some(args);
            }
            return Some(
                trimmed
                    .split_whitespace()
                    .map(ToString::to_string)
                    .collect(),
            );
        }
    }

    async fn spawn_mock_resp2_server() -> (u16, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let store: Arc<TokioMutex<HashMap<String, (String, Instant)>>> =
            Arc::new(TokioMutex::new(HashMap::new()));

        let handle = tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    break;
                };
                let store = store.clone();
                tokio::spawn(async move {
                    let (rx, mut tx) = socket.into_split();
                    let mut reader = BufReader::new(rx);
                    while let Some(args) = read_resp_command(&mut reader).await {
                        if args.is_empty() {
                            continue;
                        }
                        let cmd = args[0].to_ascii_uppercase();
                        let reply: Vec<u8> = match cmd.as_str() {
                            "HELLO" => b"-ERR unknown command 'HELLO'\r\n".to_vec(),
                            "CLIENT" | "SELECT" => b"+OK\r\n".to_vec(),
                            "QUIT" => {
                                let _ = tx.write_all(b"+OK\r\n").await;
                                break;
                            }
                            "AUTH" => {
                                if args.last().map(String::as_str) == Some("badpass") {
                                    b"-WRONGPASS invalid secret badpass\r\n".to_vec()
                                } else {
                                    b"+OK\r\n".to_vec()
                                }
                            }
                            "PING" => b"+PONG\r\n".to_vec(),
                            "GET" => {
                                let mut map = store.lock().await;
                                let now = Instant::now();
                                if let Some(entry) = map.get(&args[1])
                                    && now >= entry.1
                                {
                                    map.remove(&args[1]);
                                }
                                if let Some((val, _)) = map.get(&args[1]) {
                                    format!("${}\r\n{}\r\n", val.len(), val).into_bytes()
                                } else {
                                    b"$-1\r\n".to_vec()
                                }
                            }
                            "SET" => {
                                let key = args[1].clone();
                                let val = args[2].clone();
                                let mut ttl_ms: u64 = 60_000;
                                let mut nx = false;
                                let mut idx = 3usize;
                                while idx < args.len() {
                                    match args[idx].to_ascii_uppercase().as_str() {
                                        "PX" if idx + 1 < args.len() => {
                                            ttl_ms = args[idx + 1].parse().unwrap_or(60_000);
                                            idx += 2;
                                        }
                                        "EX" if idx + 1 < args.len() => {
                                            ttl_ms =
                                                args[idx + 1].parse::<u64>().unwrap_or(60) * 1000;
                                            idx += 2;
                                        }
                                        "NX" => {
                                            nx = true;
                                            idx += 1;
                                        }
                                        _ => idx += 1,
                                    }
                                }
                                let mut map = store.lock().await;
                                let now = Instant::now();
                                if let Some(entry) = map.get(&key)
                                    && now >= entry.1
                                {
                                    map.remove(&key);
                                }
                                if nx && map.contains_key(&key) {
                                    b"$-1\r\n".to_vec()
                                } else {
                                    map.insert(
                                        key,
                                        (val, now + Duration::from_millis(ttl_ms)),
                                    );
                                    b"+OK\r\n".to_vec()
                                }
                            }
                            "DEL" => {
                                let mut map = store.lock().await;
                                let mut removed = 0usize;
                                for k in args.iter().skip(1) {
                                    if map.remove(k).is_some() {
                                        removed += 1;
                                    }
                                }
                                format!(":{removed}\r\n").into_bytes()
                            }
                            _ => b"-ERR unsupported mock cmd\r\n".to_vec(),
                        };
                        if tx.write_all(&reply).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });

        (port, handle)
    }

    #[tokio::test]
    async fn kv_engine_redis_mock_ttl_nx_redaction_and_fallback_policy() {
        let (port, _srv) = spawn_mock_resp2_server().await;
        let dir = tempfile::TempDir::new().unwrap();
        let home = dir.path().join("home");
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&ws_dir).unwrap();
        let store = Arc::new(TursoStore::open(&dir.path().join("state.db")).await.unwrap());
        let now = "2026-06-01T00:00:00Z".to_string();
        store
            .upsert_workspace(&WorkspaceRecord {
                id: "ws_redis".to_string(),
                name: "Redis WS".to_string(),
                path: ws_dir.to_string_lossy().to_string(),
                created_at: now,
            })
            .await
            .unwrap();

        let redactor = SecretRedactor::new();
        redactor.register("supersecret_pw");
        redactor.register("badpass");
        let unsafe_var = "MARKLET_TEST_REDIS_URL_99";
        let secret_url = format!("redis://:supersecret_pw@127.0.0.1:{port}/0");
        // Safety: test-only unique env var name
        unsafe { std::env::set_var(unsafe_var, &secret_url) };
        let resolver = SecretResolver::new(home.clone(), Some(&ws_dir));

        let ping = test_kv_redis_connection(
            EffectiveKvBackend::Redis,
            &format!("${{{unsafe_var}}}"),
            1_500,
            &resolver,
            &redactor,
        )
        .await
        .unwrap();
        assert!(ping.ok, "{ping:?}");
        assert_eq!(ping.mode, "redis");

        let cfg = EffectiveKvCacheConfig {
            backend: EffectiveKvBackend::Redis,
            redis_url: format!("${{{unsafe_var}}}"),
            key_prefix: "testpfx".to_string(),
            timeout_ms: 1_500,
            fallback: EffectiveKvFallback::Error,
            inherited: false,
        };

        assert!(kv_engine_set(
            &cfg,
            Some(&store),
            "ws_redis",
            "my_tool",
            "k1",
            &json!({"n": 1}),
            KvSetOptions {
                ttl_ms: 1_000,
                scope: KvScope::Tool,
                nx: true,
                memory_only: false,
            },
            &resolver,
            &redactor,
        )
        .await
        .unwrap());
        assert!(!kv_engine_set(
            &cfg,
            Some(&store),
            "ws_redis",
            "my_tool",
            "k1",
            &json!({"n": 2}),
            KvSetOptions {
                ttl_ms: 1_000,
                scope: KvScope::Tool,
                nx: true,
                memory_only: false,
            },
            &resolver,
            &redactor,
        )
        .await
        .unwrap());
        assert_eq!(
            kv_engine_get(
                &cfg,
                Some(&store),
                "ws_redis",
                "my_tool",
                KvScope::Tool,
                "k1",
                &resolver,
                &redactor,
            )
            .await
            .unwrap(),
            Some(json!({"n": 1}))
        );
        assert_eq!(
            kv_engine_get(
                &cfg,
                Some(&store),
                "ws_redis",
                "my_tool",
                KvScope::Workspace,
                "k1",
                &resolver,
                &redactor,
            )
            .await
            .unwrap(),
            None
        );
        tokio::time::sleep(Duration::from_millis(1_100)).await;
        assert_eq!(
            kv_engine_get(
                &cfg,
                Some(&store),
                "ws_redis",
                "my_tool",
                KvScope::Tool,
                "k1",
                &resolver,
                &redactor,
            )
            .await
            .unwrap(),
            None
        );

        assert!(kv_engine_set(
            &cfg,
            Some(&store),
            "ws_redis",
            "tool_a",
            "shared",
            &json!("hello"),
            KvSetOptions {
                ttl_ms: 5_000,
                scope: KvScope::Workspace,
                nx: false,
                memory_only: false,
            },
            &resolver,
            &redactor,
        )
        .await
        .unwrap());
        assert_eq!(
            kv_engine_get(
                &cfg,
                Some(&store),
                "ws_redis",
                "tool_b",
                KvScope::Workspace,
                "shared",
                &resolver,
                &redactor,
            )
            .await
            .unwrap(),
            Some(json!("hello"))
        );
        kv_engine_delete(
            &cfg,
            Some(&store),
            "ws_redis",
            "tool_b",
            KvScope::Workspace,
            "shared",
            &resolver,
            &redactor,
        )
        .await
        .unwrap();
        assert_eq!(
            kv_engine_get(
                &cfg,
                Some(&store),
                "ws_redis",
                "tool_a",
                KvScope::Workspace,
                "shared",
                &resolver,
                &redactor,
            )
            .await
            .unwrap(),
            None
        );

        // Password error must be redacted
        let bad_auth = test_kv_redis_connection(
            EffectiveKvBackend::Redis,
            &format!("redis://:badpass@127.0.0.1:{port}/0"),
            1_000,
            &resolver,
            &redactor,
        )
        .await
        .unwrap_err();
        assert!(!bad_auth.contains("badpass"), "{bad_auth}");

        // Closed port -> Fail-fast error, while fallback: local succeeds via TursoStore
        let dead_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_port = dead_listener.local_addr().unwrap().port();
        drop(dead_listener);

        let err_cfg = EffectiveKvCacheConfig {
            backend: EffectiveKvBackend::Redis,
            redis_url: format!("redis://127.0.0.1:{dead_port}/0"),
            key_prefix: "testpfx".to_string(),
            timeout_ms: 200,
            fallback: EffectiveKvFallback::Error,
            inherited: false,
        };
        assert!(kv_engine_set(
            &err_cfg,
            Some(&store),
            "ws_redis",
            "tool_a",
            "fb_key",
            &json!("err"),
            KvSetOptions {
                ttl_ms: 5_000,
                scope: KvScope::Tool,
                nx: false,
                memory_only: false,
            },
            &resolver,
            &redactor,
        )
        .await
        .is_err());

        let fallback_cfg = EffectiveKvCacheConfig {
            fallback: EffectiveKvFallback::Local,
            ..err_cfg
        };
        assert!(kv_engine_set(
            &fallback_cfg,
            Some(&store),
            "ws_redis",
            "tool_a",
            "fb_key",
            &json!("degraded"),
            KvSetOptions {
                ttl_ms: 5_000,
                scope: KvScope::Tool,
                nx: false,
                memory_only: false,
            },
            &resolver,
            &redactor,
        )
        .await
        .unwrap());
        assert_eq!(
            kv_engine_get(
                &fallback_cfg,
                Some(&store),
                "ws_redis",
                "tool_a",
                KvScope::Tool,
                "fb_key",
                &resolver,
                &redactor,
            )
            .await
            .unwrap(),
            Some(json!("degraded"))
        );
    }

    #[test]
    fn retryable_redis_disconnect_classification() {
        assert!(is_retryable_redis_disconnect("kv_redis_error: broken pipe"));
        assert!(is_retryable_redis_disconnect(
            "kv_redis_error: Connection reset by peer (os error 54)"
        ));
        assert!(is_retryable_redis_disconnect(
            "kv_redis_error: unexpected EOF"
        ));

        assert!(!is_retryable_redis_disconnect(
            "kv_redis_connect_error: WRONGPASS invalid username-password"
        ));
        assert!(!is_retryable_redis_disconnect(
            "kv_redis_timeout: command timed out after 500ms"
        ));
        assert!(!is_retryable_redis_disconnect(
            "kv_redis_error: WRONGTYPE Operation against a key holding the wrong kind of value"
        ));

        assert!(is_retryable_pooled_redis_error(
            "kv_redis_error: timed out",
            true
        ));
        assert!(is_retryable_pooled_redis_error(
            "kv_redis_timeout: command timed out after 500ms",
            true
        ));
        assert!(!is_retryable_pooled_redis_error(
            "kv_redis_error: timed out",
            false
        ));
        assert!(!is_retryable_pooled_redis_error(
            "kv_redis_timeout: command timed out after 500ms",
            false
        ));
        assert!(!is_retryable_pooled_redis_error(
            "kv_redis_connect_error: WRONGPASS timed out",
            true
        ));
    }

    #[tokio::test]
    async fn redis_kv_transparently_reconnects_after_pooled_socket_stalls_with_timeout() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let store_map: Arc<TokioMutex<HashMap<String, String>>> =
            Arc::new(TokioMutex::new(HashMap::new()));
        let conn_count = Arc::new(AtomicUsize::new(0));
        let conn_count_srv = conn_count.clone();
        let store_srv = store_map.clone();

        let _srv = tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    break;
                };
                let conn_idx = conn_count_srv.fetch_add(1, Ordering::SeqCst);
                let store_map = store_srv.clone();
                tokio::spawn(async move {
                    let (rx, mut tx) = socket.into_split();
                    let mut reader = BufReader::new(rx);
                    while let Some(args) = read_resp_command(&mut reader).await {
                        if args.is_empty() {
                            continue;
                        }
                        let cmd = args[0].to_ascii_uppercase();
                        let has_nx = args.iter().any(|a| a.eq_ignore_ascii_case("NX"));
                        if (conn_idx == 0 && cmd == "GET") || (cmd == "SET" && has_nx) {
                            tokio::time::sleep(Duration::from_secs(2)).await;
                            break;
                        }
                        let reply: Vec<u8> = match cmd.as_str() {
                            "HELLO" => b"-ERR unknown command 'HELLO'\r\n".to_vec(),
                            "CLIENT" | "SELECT" | "PING" => b"+OK\r\n".to_vec(),
                            "SET" => {
                                store_map
                                    .lock()
                                    .await
                                    .insert(args[1].clone(), args[2].clone());
                                b"+OK\r\n".to_vec()
                            }
                            "GET" => {
                                if let Some(val) = store_map.lock().await.get(&args[1]) {
                                    format!("${}\r\n{}\r\n", val.len(), val).into_bytes()
                                } else {
                                    b"$-1\r\n".to_vec()
                                }
                            }
                            _ => b"+OK\r\n".to_vec(),
                        };
                        if tx.write_all(&reply).await.is_err() {
                            break;
                        }
                        let _ = tx.flush().await;
                    }
                });
            }
        });

        let dir = tempfile::TempDir::new().unwrap();
        let resolver = SecretResolver::new(dir.path().to_path_buf(), None);
        let redactor = SecretRedactor::new();
        let cfg = EffectiveKvCacheConfig {
            backend: EffectiveKvBackend::Redis,
            redis_url: format!("redis://127.0.0.1:{port}/0"),
            key_prefix: "stall_test".to_string(),
            timeout_ms: 200,
            fallback: EffectiveKvFallback::Error,
            inherited: false,
        };

        assert!(kv_engine_set(
            &cfg,
            None,
            "ws_stall",
            "tool_stall",
            "k_stall",
            &json!({"ok": true}),
            KvSetOptions {
                ttl_ms: 10_000,
                scope: KvScope::Workspace,
                nx: false,
                memory_only: false,
            },
            &resolver,
            &redactor,
        )
        .await
        .unwrap());

        let got = kv_engine_get(
            &cfg,
            None,
            "ws_stall",
            "tool_stall",
            KvScope::Workspace,
            "k_stall",
            &resolver,
            &redactor,
        )
        .await
        .unwrap();
        assert_eq!(got, Some(json!({"ok": true})));
        assert!(
            conn_count.load(Ordering::SeqCst) >= 2,
            "expected fresh connection after pooled GET timed out"
        );

        let conns_before_nx = conn_count.load(Ordering::SeqCst);
        let nx_err = kv_engine_set(
            &cfg,
            None,
            "ws_stall",
            "tool_stall",
            "k_nx",
            &json!({"nx": true}),
            KvSetOptions {
                ttl_ms: 10_000,
                scope: KvScope::Workspace,
                nx: true,
                memory_only: false,
            },
            &resolver,
            &redactor,
        )
        .await
        .unwrap_err();
        assert!(
            nx_err.to_ascii_lowercase().contains("timed out"),
            "expected NX timeout error, got: {nx_err}"
        );
        assert_eq!(
            conn_count.load(Ordering::SeqCst),
            conns_before_nx,
            "SET NX must not reconnect/retry after timeout"
        );
    }

    #[tokio::test]
    async fn redis_kv_transparently_reconnects_after_server_closes_idle_pooled_socket() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let store_map: Arc<TokioMutex<HashMap<String, String>>> =
            Arc::new(TokioMutex::new(HashMap::new()));
        let conn_count = Arc::new(AtomicUsize::new(0));
        let conn_count_srv = conn_count.clone();
        let store_srv = store_map.clone();

        let _srv = tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    break;
                };
                let conn_idx = conn_count_srv.fetch_add(1, Ordering::SeqCst);
                let store_map = store_srv.clone();
                tokio::spawn(async move {
                    let (rx, mut tx) = socket.into_split();
                    let mut reader = BufReader::new(rx);
                    while let Some(args) = read_resp_command(&mut reader).await {
                        if args.is_empty() {
                            continue;
                        }
                        let cmd = args[0].to_ascii_uppercase();
                        let mut close_after_reply = false;
                        let reply: Vec<u8> = match cmd.as_str() {
                            "HELLO" => b"-ERR unknown command 'HELLO'\r\n".to_vec(),
                            "CLIENT" | "SELECT" | "PING" => b"+OK\r\n".to_vec(),
                            "SET" => {
                                store_map
                                    .lock()
                                    .await
                                    .insert(args[1].clone(), args[2].clone());
                                if conn_idx == 0 {
                                    close_after_reply = true;
                                }
                                b"+OK\r\n".to_vec()
                            }
                            "GET" => {
                                if let Some(val) = store_map.lock().await.get(&args[1]) {
                                    format!("${}\r\n{}\r\n", val.len(), val).into_bytes()
                                } else {
                                    b"$-1\r\n".to_vec()
                                }
                            }
                            _ => b"+OK\r\n".to_vec(),
                        };
                        if tx.write_all(&reply).await.is_err() {
                            break;
                        }
                        let _ = tx.flush().await;
                        if close_after_reply {
                            drop(tx);
                            drop(reader);
                            break;
                        }
                    }
                });
            }
        });

        let dir = tempfile::TempDir::new().unwrap();
        let resolver = SecretResolver::new(dir.path().to_path_buf(), None);
        let redactor = SecretRedactor::new();
        let cfg = EffectiveKvCacheConfig {
            backend: EffectiveKvBackend::Redis,
            redis_url: format!("redis://127.0.0.1:{port}/0"),
            key_prefix: "reconn_test".to_string(),
            timeout_ms: 1_500,
            fallback: EffectiveKvFallback::Error,
            inherited: false,
        };

        assert!(kv_engine_set(
            &cfg,
            None,
            "ws_reconn",
            "tool_reconn",
            "k_idle",
            &json!({"ok": true}),
            KvSetOptions {
                ttl_ms: 10_000,
                scope: KvScope::Workspace,
                nx: false,
                memory_only: false,
            },
            &resolver,
            &redactor,
        )
        .await
        .unwrap());

        tokio::time::sleep(Duration::from_millis(40)).await;

        let got = kv_engine_get(
            &cfg,
            None,
            "ws_reconn",
            "tool_reconn",
            KvScope::Workspace,
            "k_idle",
            &resolver,
            &redactor,
        )
        .await
        .unwrap();
        assert_eq!(got, Some(json!({"ok": true})));
        assert!(
            conn_count.load(Ordering::SeqCst) >= 2,
            "expected server to accept a fresh connection after dropping the first socket"
        );
    }
}
