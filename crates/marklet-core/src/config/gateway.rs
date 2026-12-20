use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::actors::{Actor, ActorKind};
use super::identity::{
    validate_agent_id, NodeIdentity, DEFAULT_OFFLINE_TASK_TTL_SECS,
};
use super::secrets::{SecretRedactor, SecretResolver};
use super::workflow::parse_duration_with_days_ms;

pub const GLOBAL_GATEWAY_REL_PATH: &str = "config/gateway.yaml";
pub const DEFAULT_GATEWAY_PORT: u16 = 17892;
pub const DEFAULT_RELAY_PORT: u16 = 17893;
pub const DEFAULT_RELAY_TASK_TTL_MS: u64 = 86_400_000;
pub const DEFAULT_RELAY_HEARTBEAT_TIMEOUT_MS: u64 = 30_000;
pub const DEFAULT_PKI_CACHE_TTL_SECS: u64 = 300;

fn default_true() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayTokenEntry {
    /// Actor specifier (`<user_id>`, `user:<id>`, or `system:<id>`). Optional when `id` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    /// Alternative explicit actor ID (paired with optional `kind`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Optional actor kind (`user` or `system`) when using bare `actor` or `id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ActorKind>,
    /// Optional display name attached to the authenticated `Actor`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Bearer token value or secret reference (`${ENV_VAR}` or `env:ENV_VAR`).
    pub token: String,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayRelayConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Bearer token or secret reference (`${ENV_VAR}` / `env:ENV_VAR`) used by daemon to authenticate to Relay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heartbeat_interval_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconnect_interval_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_poll_interval_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayHubConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin_token: Option<String>,
    /// Legacy Bearer token or secret reference (`${ENV_VAR}` / `env:ENV_VAR`) when using legacy Relay auth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lan_advertise: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lan_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude_vpn_lan: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offline_task_ttl: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pki_cache_ttl: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heartbeat_interval_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconnect_interval_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_poll_interval_ms: Option<u64>,
}

impl GatewayHubConfig {
    pub fn from_relay(relay: &GatewayRelayConfig) -> Self {
        Self {
            enabled: relay.enabled,
            url: relay.url.clone(),
            admin_token: None,
            token: relay.token.clone(),
            peer_id: relay.peer_id.clone(),
            lan_advertise: None,
            lan_port: None,
            exclude_vpn_lan: None,
            offline_task_ttl: None,
            pki_cache_ttl: None,
            heartbeat_interval_ms: relay.heartbeat_interval_ms,
            reconnect_interval_ms: relay.reconnect_interval_ms,
            inbox_poll_interval_ms: relay.inbox_poll_interval_ms,
        }
    }

    pub fn effective_offline_task_ttl_secs(&self) -> i64 {
        self.offline_task_ttl
            .as_deref()
            .and_then(|raw| parse_duration_with_days_ms(raw, 60_000, 30 * 86_400_000).ok())
            .map(|(_, ms)| (ms / 1000) as i64)
            .unwrap_or(DEFAULT_OFFLINE_TASK_TTL_SECS)
    }

    pub fn effective_pki_cache_ttl_secs(&self) -> u64 {
        self.pki_cache_ttl
            .as_deref()
            .and_then(|raw| parse_duration_with_days_ms(raw, 1_000, 7 * 86_400_000).ok())
            .map(|(_, ms)| ms / 1000)
            .unwrap_or(DEFAULT_PKI_CACHE_TTL_SECS)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayConfigFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_workspace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_url: Option<String>,
    #[serde(default, alias = "actors")]
    pub tokens: Vec<GatewayTokenEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub: Option<GatewayHubConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<GatewayRelayConfig>,
}

impl GatewayConfigFile {
    /// Returns explicit `hub:` config, falling back to legacy `relay:` when `hub` is omitted.
    pub fn effective_hub(&self) -> Option<GatewayHubConfig> {
        self.hub
            .clone()
            .or_else(|| self.relay.as_ref().map(GatewayHubConfig::from_relay))
    }

    /// Resolves effective node `agent_id` (`gateway.yaml` `agent_id` override else `identity.json`).
    pub fn effective_agent_id<'a>(&'a self, identity: &'a NodeIdentity) -> &'a str {
        self.agent_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| identity.agent_id())
    }

    /// Resolves the advertised LAN HTTP gateway port (`hub.lan_port` -> `port` -> `17892`).
    pub fn effective_lan_port(&self) -> u16 {
        self.hub
            .as_ref()
            .and_then(|h| h.lan_port)
            .or(self.port)
            .unwrap_or(DEFAULT_GATEWAY_PORT)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayYamlFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default)]
    pub daemon_tokens: Vec<String>,
    #[serde(default)]
    pub admin_tokens: Vec<String>,
    #[serde(default, alias = "db", skip_serializing_if = "Option::is_none")]
    pub db_path: Option<String>,
    #[serde(default, alias = "tokens")]
    pub caller_tokens: Vec<GatewayTokenEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_ttl: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heartbeat_timeout: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedGatewayToken {
    pub actor: Actor,
    pub secret: String,
}

/// Returns `<marklet_home>/config/gateway.yaml`.
pub fn gateway_file_path(marklet_home: &Path) -> PathBuf {
    marklet_home.join("config").join("gateway.yaml")
}

/// Computes the lowercase hex SHA-256 digest of a bearer token so Relay never stores plaintext tokens.
pub fn gateway_token_sha256_hex(secret: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(secret.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Parses and validates a standalone Relay YAML config file, rejecting `local` caller tokens.
pub fn parse_relay_yaml(raw: &str, source_name: &str) -> Result<RelayYamlFile, String> {
    if raw.trim().is_empty() {
        return Ok(RelayYamlFile::default());
    }
    let parsed: RelayYamlFile = super::yaml_util::from_yaml_str(raw)
        .map_err(|e| format!("invalid YAML in `{source_name}`: {e}"))?;
    for (idx, entry) in parsed.caller_tokens.iter().enumerate() {
        parse_gateway_actor(entry)
            .map_err(|e| format!("relay.caller_tokens[{idx}]: {e}"))?;
        if entry.token.trim().is_empty() {
            return Err(format!(
                "relay.caller_tokens[{idx}]: `token` cannot be empty"
            ));
        }
    }
    Ok(parsed)
}

/// Parses an external gateway actor specification, strictly rejecting `local` / `user:local`.
pub fn parse_gateway_actor(entry: &GatewayTokenEntry) -> Result<Actor, String> {
    let raw_spec = entry
        .actor
        .as_deref()
        .or(entry.id.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "gateway token entry must specify `actor` or `id`".to_string())?;

    if raw_spec == "*" || raw_spec.starts_with("group:") {
        return Err(format!(
            "gateway token actor `{raw_spec}` must name a concrete actor, not a wildcard or group"
        ));
    }

    let (kind, id) = if let Some(rest) = raw_spec.strip_prefix("user:") {
        (ActorKind::User, rest.trim().to_string())
    } else if let Some(rest) = raw_spec.strip_prefix("system:") {
        (ActorKind::System, rest.trim().to_string())
    } else if raw_spec.contains(':') {
        return Err(format!(
            "invalid gateway actor `{raw_spec}`: expected `<id>`, `user:<id>`, or `system:<id>`"
        ));
    } else {
        (entry.kind.unwrap_or(ActorKind::User), raw_spec.to_string())
    };

    if id.is_empty() {
        return Err(format!(
            "gateway token actor `{raw_spec}` is missing an actor id"
        ));
    }

    if id.eq_ignore_ascii_case("local") {
        return Err(format!(
            "gateway token actor `{raw_spec}` is forbidden: external gateway strictly rejects `local` / `user:local` actors"
        ));
    }

    Ok(Actor {
        kind,
        id,
        display_name: entry
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string),
        groups: Vec::new(),
    })
}

/// Validates a parsed `GatewayConfigFile` strictly (rejecting `local` actors and empty tokens).
pub fn validate_gateway_config(cfg: &GatewayConfigFile) -> Result<(), String> {
    if let Some(host) = cfg.host.as_deref() {
        if host.trim().is_empty() {
            return Err("gateway `host` cannot be empty".to_string());
        }
    }
    if let Some(agent_id) = cfg.agent_id.as_deref() {
        validate_agent_id(agent_id).map_err(|e| format!("gateway.agent_id: {e}"))?;
    }
    if let Some(hub) = &cfg.hub {
        if let Some(url) = hub.url.as_deref() {
            let trimmed = url.trim();
            if !trimmed.is_empty()
                && !trimmed.starts_with("http://")
                && !trimmed.starts_with("https://")
            {
                return Err(format!(
                    "gateway.hub.url `{trimmed}` must start with `http://` or `https://`"
                ));
            }
        }
        if let Some(ttl) = hub.offline_task_ttl.as_deref() {
            parse_duration_with_days_ms(ttl, 60_000, 30 * 86_400_000)
                .map_err(|e| format!("gateway.hub.offline_task_ttl: {e}"))?;
        }
        if let Some(pki_ttl) = hub.pki_cache_ttl.as_deref() {
            parse_duration_with_days_ms(pki_ttl, 1_000, 7 * 86_400_000)
                .map_err(|e| format!("gateway.hub.pki_cache_ttl: {e}"))?;
        }
    }
    if let Some(relay) = &cfg.relay {
        if let Some(url) = relay.url.as_deref() {
            let trimmed = url.trim();
            if !trimmed.is_empty()
                && !trimmed.starts_with("http://")
                && !trimmed.starts_with("https://")
            {
                return Err(format!(
                    "gateway.relay.url `{trimmed}` must start with `http://` or `https://`"
                ));
            }
        }
    }
    for (idx, entry) in cfg.tokens.iter().enumerate() {
        parse_gateway_actor(entry)
            .map_err(|e| format!("gateway.tokens[{idx}]: {e}"))?;
        if entry.token.trim().is_empty() {
            return Err(format!(
                "gateway.tokens[{idx}]: `token` cannot be empty"
            ));
        }
    }
    Ok(())
}

/// Parses and validates `gateway.yaml` contents strictly.
pub fn parse_gateway_yaml(raw: &str, source_name: &str) -> Result<GatewayConfigFile, String> {
    if raw.trim().is_empty() {
        return Ok(GatewayConfigFile::default());
    }
    let parsed: GatewayConfigFile = super::yaml_util::from_yaml_str(raw)
        .map_err(|e| format!("invalid YAML in `{source_name}`: {e}"))?;
    validate_gateway_config(&parsed)?;
    Ok(parsed)
}

/// Loads and validates `<marklet_home>/config/gateway.yaml`, returning `(default, false)` when missing.
pub fn load_gateway_config(marklet_home: &Path) -> Result<(GatewayConfigFile, bool), String> {
    let path = gateway_file_path(marklet_home);
    match fs::read_to_string(&path) {
        Ok(raw) => Ok((parse_gateway_yaml(&raw, &path.display().to_string())?, true)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Ok((GatewayConfigFile::default(), false))
        }
        Err(err) => Err(format!(
            "failed to read gateway config `{}`: {err}",
            path.display()
        )),
    }
}

/// Resolves enabled external gateway tokens via `SecretResolver`, strictly dropping any
/// `local` / `user:local` actors and empty/unresolved secrets (fail-closed).
pub fn resolve_gateway_tokens_runtime(
    cfg: &GatewayConfigFile,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Vec<ResolvedGatewayToken> {
    let mut resolved = Vec::new();
    for entry in &cfg.tokens {
        if !entry.enabled {
            continue;
        }
        let Ok(actor) = parse_gateway_actor(entry) else {
            continue;
        };
        if actor.is_local() || actor.id.eq_ignore_ascii_case("local") {
            continue;
        }
        let Ok(secret) = resolver.resolve_secret_ref(&entry.token, redactor) else {
            continue;
        };
        let secret = secret.trim().to_string();
        if secret.is_empty() {
            continue;
        }
        redactor.register(&secret);
        resolved.push(ResolvedGatewayToken { actor, secret });
    }
    resolved
}

/// Best-effort runtime loader for `<marklet_home>/config/gateway.yaml` and resolved non-`local` tokens.
pub fn load_gateway_runtime(
    marklet_home: &Path,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> (GatewayConfigFile, Vec<ResolvedGatewayToken>) {
    let path = gateway_file_path(marklet_home);
    let Ok(raw) = fs::read_to_string(&path) else {
        return (GatewayConfigFile::default(), Vec::new());
    };
    if raw.trim().is_empty() {
        return (GatewayConfigFile::default(), Vec::new());
    }
    let Ok(cfg) = super::yaml_util::from_yaml_str::<GatewayConfigFile>(&raw) else {
        return (GatewayConfigFile::default(), Vec::new());
    };
    let tokens = resolve_gateway_tokens_runtime(&cfg, resolver, redactor);
    (cfg, tokens)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn gateway_yaml_strictly_rejects_local_actor_and_resolves_secrets() {
        let reject_bare = parse_gateway_yaml(
            r#"
tokens:
  - actor: local
    token: secret-123
"#,
            "gateway.yaml",
        );
        assert!(reject_bare.is_err(), "bare `local` must be rejected");

        let reject_qualified = parse_gateway_yaml(
            r#"
tokens:
  - actor: user:local
    token: secret-123
"#,
            "gateway.yaml",
        );
        assert!(
            reject_qualified.is_err(),
            "`user:local` must be rejected"
        );

        let dir = TempDir::new().unwrap();
        let home = dir.path();
        std::fs::create_dir_all(home.join("config")).unwrap();
        let resolver = SecretResolver::new(home.to_path_buf(), None);
        resolver
            .store()
            .set("ALICE_GW_SECRET", "tok-alice-super-secret")
            .unwrap();

        std::fs::write(
            gateway_file_path(home),
            r#"
default_workspace: starter
tokens:
  - actor: user:local
    token: forbidden-local-tok
  - actor: user:alice
    display_name: Alice
    token: ${ALICE_GW_SECRET}
  - actor: system:ci_bot
    token: env:MISSING_SECRET
"#,
        )
        .unwrap();

        // Strict parse rejects because of `user:local`
        assert!(load_gateway_config(home).is_err());

        // Permissive runtime loader drops `user:local` and missing secret, keeping only valid `alice`
        let redactor = SecretRedactor::new();
        let (cfg, tokens) = load_gateway_runtime(home, &resolver, &redactor);
        assert_eq!(cfg.default_workspace.as_deref(), Some("starter"));
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].actor.kind, ActorKind::User);
        assert_eq!(tokens[0].actor.id, "alice");
        assert_eq!(tokens[0].actor.display_name.as_deref(), Some("Alice"));
        assert_eq!(tokens[0].secret, "tok-alice-super-secret");
    }

    #[test]
    fn gateway_yaml_hub_config_and_relay_fallback() {
        let cfg = parse_gateway_yaml(
            r#"
agent_id: agent-macbook-alice
hub:
  enabled: true
  url: https://hub.example.com
  lan_advertise: true
  offline_task_ttl: 12h
  pki_cache_ttl: 2m
"#,
            "gateway.yaml",
        )
        .unwrap();
        assert_eq!(cfg.agent_id.as_deref(), Some("agent-macbook-alice"));
        let hub = cfg.effective_hub().unwrap();
        assert_eq!(hub.effective_offline_task_ttl_secs(), 12 * 3600);
        assert_eq!(hub.effective_pki_cache_ttl_secs(), 120);

        let legacy = parse_gateway_yaml(
            r#"
relay:
  enabled: true
  url: http://127.0.0.1:17893
  peer_id: mac-alice
"#,
            "gateway.yaml",
        )
        .unwrap();
        let legacy_hub = legacy.effective_hub().unwrap();
        assert_eq!(legacy_hub.url.as_deref(), Some("http://127.0.0.1:17893"));
        assert_eq!(legacy_hub.peer_id.as_deref(), Some("mac-alice"));
        assert_eq!(
            legacy_hub.effective_offline_task_ttl_secs(),
            DEFAULT_OFFLINE_TASK_TTL_SECS
        );

        assert!(parse_gateway_yaml("agent_id: user:local\n", "gw").is_err());
        assert!(parse_gateway_yaml("hub:\n  offline_task_ttl: 10s\n", "gw").is_err());
        assert!(parse_gateway_yaml("hub:\n  url: ftp://bad\n", "gw").is_err());
    }
}
