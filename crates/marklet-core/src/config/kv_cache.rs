use serde::{Deserialize, Serialize};

use super::workflow::DiagnosticSeverity;
use super::workspace::WorkspaceConfigDiagnostic;

pub const DEFAULT_KV_KEY_PREFIX: &str = "marklet";
pub const DEFAULT_KV_TIMEOUT_MS: u64 = 1_500;
pub const MIN_KV_TIMEOUT_MS: u64 = 100;
pub const MAX_KV_TIMEOUT_MS: u64 = 30_000;

fn default_backend() -> String {
    "local".to_string()
}

fn default_prefix() -> String {
    DEFAULT_KV_KEY_PREFIX.to_string()
}

fn default_timeout_ms() -> u64 {
    DEFAULT_KV_TIMEOUT_MS
}

fn default_fallback() -> String {
    "error".to_string()
}

fn normalize_backend(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "redis" => "redis".to_string(),
        "redis_cluster" | "cluster" => "redis_cluster".to_string(),
        _ => "local".to_string(),
    }
}

fn normalize_prefix(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches(':');
    if trimmed.is_empty() {
        DEFAULT_KV_KEY_PREFIX.to_string()
    } else {
        trimmed.to_string()
    }
}

fn normalize_fallback(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "local" => "local".to_string(),
        _ => "error".to_string(),
    }
}

/// Split comma-separated Redis node URLs cleanly while skipping blank items.
pub fn split_redis_urls(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Returns true if a raw configuration value uses secret indirection (`${VAR}` or `env:VAR`).
pub fn is_secret_indirection(raw: &str) -> bool {
    let t = raw.trim();
    t.starts_with("env:") || (t.contains("${") && t.contains('}'))
}

/// Checks whether all URL entries use a `redis://` or `rediss://` scheme.
pub fn has_valid_redis_scheme(raw: &str) -> bool {
    let items = split_redis_urls(raw);
    !items.is_empty()
        && items
            .iter()
            .all(|u| u.starts_with("redis://") || u.starts_with("rediss://"))
}

/// Checks whether each comma-separated entry uses `redis://`/`rediss://` or a secret reference.
pub fn has_valid_redis_or_secret_entries(raw: &str) -> bool {
    let items = split_redis_urls(raw);
    !items.is_empty()
        && items.iter().all(|u| {
            u.starts_with("redis://")
                || u.starts_with("rediss://")
                || is_secret_indirection(u)
        })
}

/// Global default script KV cache settings stored in `<marklet_home>/config/preferences.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalKvCacheConfig {
    #[serde(default = "default_backend")]
    pub backend: String,
    #[serde(default)]
    pub redis_url: String,
    #[serde(default = "default_prefix")]
    pub key_prefix: String,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_fallback")]
    pub fallback: String,
}

impl Default for GlobalKvCacheConfig {
    fn default() -> Self {
        Self {
            backend: default_backend(),
            redis_url: String::new(),
            key_prefix: default_prefix(),
            timeout_ms: default_timeout_ms(),
            fallback: default_fallback(),
        }
    }
}

impl GlobalKvCacheConfig {
    /// Normalizes backend mode, prefix, timeout bounds, and fallback policy.
    pub fn sanitize(&mut self) {
        self.backend = normalize_backend(&self.backend);
        self.redis_url = self.redis_url.trim().to_string();
        self.key_prefix = normalize_prefix(&self.key_prefix);
        self.timeout_ms = self.timeout_ms.clamp(MIN_KV_TIMEOUT_MS, MAX_KV_TIMEOUT_MS);
        self.fallback = normalize_fallback(&self.fallback);
    }
}

/// Per-workspace override for `ctx.kv` caching in `<workspace>/config/workspace.yaml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceKvCacheConfigFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redis_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
}

impl WorkspaceKvCacheConfigFile {
    /// Normalizes optional workspace KV fields while preserving `None` for inherited properties.
    pub fn sanitized(&self) -> Self {
        let mode = self
            .mode
            .as_deref()
            .map(|raw| match raw.trim().to_ascii_lowercase().as_str() {
                "local" => "local".to_string(),
                "redis" => "redis".to_string(),
                "redis_cluster" | "cluster" => "redis_cluster".to_string(),
                _ => "inherit".to_string(),
            });
        let redis_url = self
            .redis_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let key_prefix = self
            .key_prefix
            .as_deref()
            .map(str::trim)
            .map(|s| s.trim_end_matches(':'))
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let timeout_ms = self
            .timeout_ms
            .map(|ms| ms.clamp(MIN_KV_TIMEOUT_MS, MAX_KV_TIMEOUT_MS));
        let fallback = self
            .fallback
            .as_deref()
            .map(normalize_fallback);
        Self {
            mode,
            redis_url,
            key_prefix,
            timeout_ms,
            fallback,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectiveKvBackend {
    Local,
    Redis,
    RedisCluster,
}

impl EffectiveKvBackend {
    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "local" => Some(Self::Local),
            "redis" => Some(Self::Redis),
            "redis_cluster" | "cluster" => Some(Self::RedisCluster),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Redis => "redis",
            Self::RedisCluster => "redis_cluster",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectiveKvFallback {
    Error,
    Local,
}

impl EffectiveKvFallback {
    pub fn parse_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "local" => Self::Local,
            _ => Self::Error,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Local => "local",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectiveKvCacheConfig {
    pub backend: EffectiveKvBackend,
    pub redis_url: String,
    pub key_prefix: String,
    pub timeout_ms: u64,
    pub fallback: EffectiveKvFallback,
    pub inherited: bool,
}

/// Validates workspace-level `kv_cache` configuration entries.
pub fn validate_workspace_kv_cache(
    cfg: &WorkspaceKvCacheConfigFile,
) -> Vec<WorkspaceConfigDiagnostic> {
    let mut diags = Vec::new();
    let mode_norm = if let Some(raw_mode) = &cfg.mode {
        let lower = raw_mode.trim().to_ascii_lowercase();
        match lower.as_str() {
            "inherit" | "local" | "redis" | "redis_cluster" => lower,
            other => {
                diags.push(WorkspaceConfigDiagnostic {
                    code: "INVALID_KV_CACHE".to_string(),
                    severity: DiagnosticSeverity::Error,
                    message: format!(
                        "invalid kv_cache.mode '{other}'; expected 'inherit', 'local', 'redis', or 'redis_cluster'"
                    ),
                    field: Some("kv_cache".to_string()),
                });
                "inherit".to_string()
            }
        }
    } else {
        "inherit".to_string()
    };

    if let Some(raw_fb) = &cfg.fallback {
        let lower = raw_fb.trim().to_ascii_lowercase();
        if !matches!(lower.as_str(), "error" | "local") {
            diags.push(WorkspaceConfigDiagnostic {
                code: "INVALID_KV_CACHE".to_string(),
                severity: DiagnosticSeverity::Error,
                message: format!(
                    "invalid kv_cache.fallback '{raw_fb}'; expected 'error' or 'local'"
                ),
                field: Some("kv_cache".to_string()),
            });
        }
    }

    if let Some(ms) = cfg.timeout_ms {
        if !(MIN_KV_TIMEOUT_MS..=MAX_KV_TIMEOUT_MS).contains(&ms) {
            diags.push(WorkspaceConfigDiagnostic {
                code: "INVALID_KV_CACHE".to_string(),
                severity: DiagnosticSeverity::Error,
                message: format!(
                    "kv_cache.timeout_ms ({ms}) must be between {MIN_KV_TIMEOUT_MS} and {MAX_KV_TIMEOUT_MS}"
                ),
                field: Some("kv_cache".to_string()),
            });
        }
    }

    if matches!(mode_norm.as_str(), "redis" | "redis_cluster") {
        match cfg.redis_url.as_deref().map(str::trim) {
            None | Some("") => {
                diags.push(WorkspaceConfigDiagnostic {
                    code: "INVALID_KV_CACHE".to_string(),
                    severity: DiagnosticSeverity::Error,
                    message: format!(
                        "kv_cache.redis_url is required when kv_cache.mode is '{mode_norm}'"
                    ),
                    field: Some("kv_cache".to_string()),
                });
            }
            Some(url) if !has_valid_redis_or_secret_entries(url) => {
                diags.push(WorkspaceConfigDiagnostic {
                    code: "INVALID_KV_CACHE".to_string(),
                    severity: DiagnosticSeverity::Error,
                    message: "kv_cache.redis_url entries must start with 'redis://' or 'rediss://' (or use ${SECRET})".to_string(),
                    field: Some("kv_cache".to_string()),
                });
            }
            _ => {}
        }
    }

    diags
}

/// Resolves effective `ctx.kv` backend settings by merging workspace override on top of global preferences.
pub fn resolve_effective_kv_cache(
    global: &GlobalKvCacheConfig,
    ws: Option<&WorkspaceKvCacheConfigFile>,
) -> EffectiveKvCacheConfig {
    let mut g = global.clone();
    g.sanitize();
    let global_backend = EffectiveKvBackend::parse_str(&g.backend).unwrap_or(EffectiveKvBackend::Local);
    let global_fallback = EffectiveKvFallback::parse_str(&g.fallback);

    let Some(ws_raw) = ws else {
        return EffectiveKvCacheConfig {
            backend: global_backend,
            redis_url: g.redis_url,
            key_prefix: g.key_prefix,
            timeout_ms: g.timeout_ms,
            fallback: global_fallback,
            inherited: true,
        };
    };

    let clean = ws_raw.sanitized();
    let mode = clean.mode.as_deref().unwrap_or("inherit");
    match mode {
        "inherit" => EffectiveKvCacheConfig {
            backend: global_backend,
            redis_url: g.redis_url,
            key_prefix: g.key_prefix,
            timeout_ms: g.timeout_ms,
            fallback: global_fallback,
            inherited: true,
        },
        "local" => EffectiveKvCacheConfig {
            backend: EffectiveKvBackend::Local,
            redis_url: String::new(),
            key_prefix: clean.key_prefix.unwrap_or(g.key_prefix),
            timeout_ms: clean.timeout_ms.unwrap_or(g.timeout_ms),
            fallback: clean
                .fallback
                .as_deref()
                .map(EffectiveKvFallback::parse_str)
                .unwrap_or(global_fallback),
            inherited: false,
        },
        "redis" | "redis_cluster" => EffectiveKvCacheConfig {
            backend: if mode == "redis_cluster" {
                EffectiveKvBackend::RedisCluster
            } else {
                EffectiveKvBackend::Redis
            },
            redis_url: clean.redis_url.unwrap_or(g.redis_url),
            key_prefix: clean.key_prefix.unwrap_or(g.key_prefix),
            timeout_ms: clean.timeout_ms.unwrap_or(g.timeout_ms),
            fallback: clean
                .fallback
                .as_deref()
                .map(EffectiveKvFallback::parse_str)
                .unwrap_or(global_fallback),
            inherited: false,
        },
        _ => EffectiveKvCacheConfig {
            backend: global_backend,
            redis_url: g.redis_url,
            key_prefix: g.key_prefix,
            timeout_ms: g.timeout_ms,
            fallback: global_fallback,
            inherited: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_effective_kv_cache_inheritance_and_overrides() {
        let mut global = GlobalKvCacheConfig::default();
        let eff_default = resolve_effective_kv_cache(&global, None);
        assert_eq!(eff_default.backend, EffectiveKvBackend::Local);
        assert_eq!(eff_default.key_prefix, "marklet");
        assert_eq!(eff_default.timeout_ms, 1_500);
        assert_eq!(eff_default.fallback, EffectiveKvFallback::Error);
        assert!(eff_default.inherited);

        global.backend = "redis".to_string();
        global.redis_url = "redis://global:6379/1".to_string();
        global.key_prefix = "mkt".to_string();
        global.timeout_ms = 2_500;
        global.fallback = "local".to_string();

        let inherit_ws = WorkspaceKvCacheConfigFile {
            mode: Some("inherit".to_string()),
            ..Default::default()
        };
        let eff_inherit = resolve_effective_kv_cache(&global, Some(&inherit_ws));
        assert_eq!(eff_inherit.backend, EffectiveKvBackend::Redis);
        assert_eq!(eff_inherit.redis_url, "redis://global:6379/1");
        assert_eq!(eff_inherit.key_prefix, "mkt");
        assert_eq!(eff_inherit.timeout_ms, 2_500);
        assert_eq!(eff_inherit.fallback, EffectiveKvFallback::Local);
        assert!(eff_inherit.inherited);

        let local_override = WorkspaceKvCacheConfigFile {
            mode: Some("local".to_string()),
            ..Default::default()
        };
        let eff_local = resolve_effective_kv_cache(&global, Some(&local_override));
        assert_eq!(eff_local.backend, EffectiveKvBackend::Local);
        assert!(eff_local.redis_url.is_empty());
        assert!(!eff_local.inherited);

        let cluster_override = WorkspaceKvCacheConfigFile {
            mode: Some("redis_cluster".to_string()),
            redis_url: Some("rediss://node1:6379,rediss://node2:6379".to_string()),
            key_prefix: None,
            timeout_ms: None,
            fallback: None,
        };
        let eff_cluster = resolve_effective_kv_cache(&global, Some(&cluster_override));
        assert_eq!(eff_cluster.backend, EffectiveKvBackend::RedisCluster);
        assert_eq!(
            eff_cluster.redis_url,
            "rediss://node1:6379,rediss://node2:6379"
        );
        assert_eq!(eff_cluster.key_prefix, "mkt");
        assert_eq!(eff_cluster.timeout_ms, 2_500);
        assert_eq!(eff_cluster.fallback, EffectiveKvFallback::Local);
        assert!(!eff_cluster.inherited);
    }

    #[test]
    fn validate_workspace_kv_cache_rejects_bad_inputs_and_allows_secrets() {
        let valid_secret = WorkspaceKvCacheConfigFile {
            mode: Some("redis".to_string()),
            redis_url: Some("${REDIS_URL}".to_string()),
            key_prefix: Some(" team_a ".to_string()),
            timeout_ms: Some(2_000),
            fallback: Some("error".to_string()),
        };
        assert!(validate_workspace_kv_cache(&valid_secret).is_empty());

        let valid_cluster = WorkspaceKvCacheConfigFile {
            mode: Some("redis_cluster".to_string()),
            redis_url: Some("redis://a:6379, rediss://b:6380, env:EXTRA_NODE".to_string()),
            key_prefix: None,
            timeout_ms: Some(30_000),
            fallback: Some("local".to_string()),
        };
        assert!(validate_workspace_kv_cache(&valid_cluster).is_empty());

        let bad_mode = WorkspaceKvCacheConfigFile {
            mode: Some("memcached".to_string()),
            ..Default::default()
        };
        assert_eq!(validate_workspace_kv_cache(&bad_mode).len(), 1);

        let missing_url = WorkspaceKvCacheConfigFile {
            mode: Some("redis".to_string()),
            redis_url: Some("  ".to_string()),
            ..Default::default()
        };
        assert_eq!(validate_workspace_kv_cache(&missing_url).len(), 1);

        let bad_scheme = WorkspaceKvCacheConfigFile {
            mode: Some("redis_cluster".to_string()),
            redis_url: Some("http://not-redis:6379".to_string()),
            timeout_ms: Some(10),
            fallback: Some("panic".to_string()),
            ..Default::default()
        };
        let diags = validate_workspace_kv_cache(&bad_scheme);
        assert_eq!(diags.len(), 3, "{diags:?}");
    }
}
