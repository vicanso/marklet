use serde::{Deserialize, Serialize};

use super::kv_cache::is_secret_indirection;
use super::workflow::DiagnosticSeverity;
use super::workspace::WorkspaceConfigDiagnostic;

pub const DEFAULT_WEB_SEARCH_MAX_RESULTS: u8 = 5;
pub const MAX_WEB_SEARCH_MAX_RESULTS: u8 = 10;

fn default_max_results() -> u8 {
    DEFAULT_WEB_SEARCH_MAX_RESULTS
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WebSearchProviderKind {
    Tavily,
    Brave,
    Serper,
    Searxng,
}

impl WebSearchProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tavily => "tavily",
            Self::Brave => "brave",
            Self::Serper => "serper",
            Self::Searxng => "searxng",
        }
    }

    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "tavily" => Some(Self::Tavily),
            "brave" => Some(Self::Brave),
            "serper" => Some(Self::Serper),
            "searxng" => Some(Self::Searxng),
            _ => None,
        }
    }
}

fn trim_non_empty(opt: Option<&str>) -> Option<String> {
    opt.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn clamp_max_results(val: u8) -> u8 {
    if val == 0 {
        DEFAULT_WEB_SEARCH_MAX_RESULTS
    } else {
        val.clamp(1, MAX_WEB_SEARCH_MAX_RESULTS)
    }
}

fn is_http_or_https_url(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// Machine-global default settings for `builtin.web_search` in `<marklet_home>/config/preferences.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalWebSearchConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<WebSearchProviderKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default = "default_max_results")]
    pub max_results: u8,
}

impl Default for GlobalWebSearchConfig {
    fn default() -> Self {
        Self {
            provider: None,
            api_key: None,
            base_url: None,
            max_results: DEFAULT_WEB_SEARCH_MAX_RESULTS,
        }
    }
}

impl GlobalWebSearchConfig {
    pub fn sanitize(&mut self) {
        self.api_key = trim_non_empty(self.api_key.as_deref());
        self.base_url = trim_non_empty(self.base_url.as_deref())
            .map(|u| u.trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty());
        self.max_results = clamp_max_results(self.max_results);
    }
}

/// Optional per-workspace override stored under `web_search:` in `config/workspace.yaml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceWebSearchConfigFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<WebSearchProviderKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_results: Option<u8>,
}

impl WorkspaceWebSearchConfigFile {
    pub fn sanitized(&self) -> Self {
        Self {
            provider: self.provider,
            api_key: trim_non_empty(self.api_key.as_deref()),
            base_url: trim_non_empty(self.base_url.as_deref())
                .map(|u| u.trim_end_matches('/').to_string())
                .filter(|u| !u.is_empty()),
            max_results: self.max_results.map(clamp_max_results),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedWebSearchConfig {
    pub provider: WebSearchProviderKind,
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    pub max_results: u8,
}

/// Validates workspace-level `web_search` overrides in `config/workspace.yaml`.
pub fn validate_workspace_web_search(
    cfg: &WorkspaceWebSearchConfigFile,
) -> Vec<WorkspaceConfigDiagnostic> {
    let mut diags = Vec::new();
    if let Some(raw_key) = cfg.api_key.as_deref().map(str::trim).filter(|s| !s.is_empty())
        && !is_secret_indirection(raw_key)
    {
        diags.push(WorkspaceConfigDiagnostic {
            code: "INVALID_WEB_SEARCH_CONFIG".to_string(),
            severity: DiagnosticSeverity::Error,
            message: "web_search.api_key must reference a secret using ${SECRET_NAME} or env:SECRET_NAME"
                .to_string(),
            field: Some("web_search".to_string()),
        });
    }
    if let Some(raw_url) = cfg.base_url.as_deref().map(str::trim).filter(|s| !s.is_empty())
        && !is_http_or_https_url(raw_url)
    {
        diags.push(WorkspaceConfigDiagnostic {
            code: "INVALID_WEB_SEARCH_CONFIG".to_string(),
            severity: DiagnosticSeverity::Error,
            message: format!(
                "web_search.base_url '{raw_url}' must start with http:// or https://"
            ),
            field: Some("web_search".to_string()),
        });
    }
    if let Some(n) = cfg.max_results
        && (n == 0 || n > MAX_WEB_SEARCH_MAX_RESULTS)
    {
        diags.push(WorkspaceConfigDiagnostic {
            code: "INVALID_WEB_SEARCH_CONFIG".to_string(),
            severity: DiagnosticSeverity::Error,
            message: format!(
                "web_search.max_results ({n}) must be between 1 and {MAX_WEB_SEARCH_MAX_RESULTS}"
            ),
            field: Some("web_search".to_string()),
        });
    }
    diags
}

/// Resolves effective `builtin.web_search` settings from global preferences and optional workspace override.
pub fn resolve_effective_web_search(
    global: &GlobalWebSearchConfig,
    ws_override: Option<&WorkspaceWebSearchConfigFile>,
) -> Result<ResolvedWebSearchConfig, String> {
    let ws = ws_override.map(WorkspaceWebSearchConfigFile::sanitized);
    let provider = ws
        .as_ref()
        .and_then(|w| w.provider)
        .or(global.provider)
        .ok_or_else(|| {
            "web_search_not_configured: builtin.web_search has no provider configured; configure web_search in Settings -> Networks or config/workspace.yaml".to_string()
        })?;

    let api_key = ws
        .as_ref()
        .and_then(|w| trim_non_empty(w.api_key.as_deref()))
        .or_else(|| trim_non_empty(global.api_key.as_deref()));

    if let Some(ref key_ref) = api_key
        && !is_secret_indirection(key_ref)
    {
        return Err(
            "web_search_invalid_config: web_search.api_key must reference a secret using ${SECRET_NAME} or env:SECRET_NAME"
                .to_string(),
        );
    }

    let base_url = ws
        .as_ref()
        .and_then(|w| trim_non_empty(w.base_url.as_deref()))
        .or_else(|| trim_non_empty(global.base_url.as_deref()))
        .map(|u| u.trim_end_matches('/').to_string())
        .filter(|u| !u.is_empty());

    if let Some(ref url_str) = base_url
        && !is_http_or_https_url(url_str)
    {
        return Err(format!(
            "web_search_invalid_config: web_search.base_url `{url_str}` must start with http:// or https://"
        ));
    }

    match provider {
        WebSearchProviderKind::Tavily
        | WebSearchProviderKind::Brave
        | WebSearchProviderKind::Serper => {
            if api_key.is_none() {
                return Err(format!(
                    "web_search_not_configured: provider `{}` requires `web_search.api_key` (${{SECRET_NAME}})",
                    provider.as_str()
                ));
            }
        }
        WebSearchProviderKind::Searxng => {
            if base_url.is_none() {
                return Err(
                    "web_search_not_configured: provider `searxng` requires `web_search.base_url` (for example http://127.0.0.1:8080)"
                        .to_string(),
                );
            }
        }
    }

    let max_results = clamp_max_results(
        ws.as_ref()
            .and_then(|w| w.max_results)
            .unwrap_or(global.max_results),
    );

    Ok(ResolvedWebSearchConfig {
        provider,
        api_key,
        base_url,
        max_results,
    })
}
