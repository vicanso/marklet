use std::net::{IpAddr, Ipv4Addr};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use reqwest::Url;
use serde::{Deserialize, Serialize};

const HTTP_POOL_MAX_IDLE_PER_HOST: usize = 4;
const HTTP_POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

fn shared_client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .pool_max_idle_per_host(HTTP_POOL_MAX_IDLE_PER_HOST)
        .pool_idle_timeout(HTTP_POOL_IDLE_TIMEOUT)
}

pub fn shared_http_client() -> reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            crate::ensure_tls_provider();
            shared_client_builder()
                .build()
                .unwrap_or_else(|_| reqwest::Client::new())
        })
        .clone()
}

fn shared_no_redirect_http_client() -> reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            crate::ensure_tls_provider();
            shared_client_builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_else(|_| reqwest::Client::new())
        })
        .clone()
}

pub fn shared_no_proxy_http_client() -> reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            crate::ensure_tls_provider();
            shared_client_builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_else(|_| reqwest::Client::new())
        })
        .clone()
}

fn same_http_origin(a: &Url, b: &Url) -> bool {
    a.scheme().eq_ignore_ascii_case(b.scheme())
        && a.host_str().map(str::to_ascii_lowercase)
            == b.host_str().map(str::to_ascii_lowercase)
        && a.port_or_known_default() == b.port_or_known_default()
}

pub const MAX_SANDBOX_HTTP_REDIRECTS: usize = 10;
pub const MAX_SANDBOX_HTTP_BODY_BYTES: usize = 4 * 1024 * 1024;
pub const ERR_ACCESS_DENIED_PREFIX: &str = "ERR_ACCESS_DENIED";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostMatchKind {
    Any,
    Wildcard(String),
    Exact(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostAllowPattern {
    pub kind: HostMatchKind,
    pub port: Option<u16>,
    pub raw_is_ipv6: bool,
}

#[derive(Debug, Clone)]
pub struct SandboxHttpRequest {
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct SandboxHttpResponse {
    pub status: u16,
    pub status_text: String,
    pub url: String,
    pub redirected: bool,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxHttpError {
    AccessDenied(String),
    InvalidRequest(String),
    Network(String),
}

impl SandboxHttpError {
    pub fn is_access_denied(&self) -> bool {
        matches!(self, Self::AccessDenied(_))
    }

    pub fn message(&self) -> &str {
        match self {
            Self::AccessDenied(msg) | Self::InvalidRequest(msg) | Self::Network(msg) => msg,
        }
    }
}

impl std::fmt::Display for SandboxHttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message())
    }
}

impl std::error::Error for SandboxHttpError {}

impl HostAllowPattern {
    pub fn canonical(&self) -> String {
        let host = match &self.kind {
            HostMatchKind::Any => "*".to_string(),
            HostMatchKind::Wildcard(suffix) => format!("*.{suffix}"),
            HostMatchKind::Exact(host) => {
                if self.raw_is_ipv6 {
                    format!("[{host}]")
                } else {
                    host.clone()
                }
            }
        };
        match self.port {
            Some(port) => format!("{host}:{port}"),
            None => host,
        }
    }

    pub fn matches(&self, target_host: &str, target_port: u16) -> bool {
        if let Some(required_port) = self.port
            && required_port != target_port
        {
            return false;
        }

        let normalized_host = normalize_target_host(target_host);
        match &self.kind {
            HostMatchKind::Any => !normalized_host.is_empty(),
            HostMatchKind::Wildcard(suffix) => {
                normalized_host.len() > suffix.len() + 1
                    && normalized_host.ends_with(suffix)
                    && normalized_host.as_bytes()[normalized_host.len() - suffix.len() - 1] == b'.'
            }
            HostMatchKind::Exact(exact) => normalized_host == *exact,
        }
    }

    pub fn is_covered_by(&self, superset: &Self) -> bool {
        if let Some(sup_port) = superset.port
            && self.port != Some(sup_port)
        {
            return false;
        }

        match (&self.kind, &superset.kind) {
            (_, HostMatchKind::Any) => true,
            (HostMatchKind::Exact(sub_host), HostMatchKind::Exact(sup_host)) => {
                sub_host == sup_host
            }
            (HostMatchKind::Exact(sub_host), HostMatchKind::Wildcard(sup_suffix)) => {
                sub_host.len() > sup_suffix.len() + 1
                    && sub_host.ends_with(sup_suffix)
                    && sub_host.as_bytes()[sub_host.len() - sup_suffix.len() - 1] == b'.'
            }
            (HostMatchKind::Wildcard(sub_suffix), HostMatchKind::Wildcard(sup_suffix)) => {
                sub_suffix == sup_suffix
                    || (sub_suffix.len() > sup_suffix.len() + 1
                        && sub_suffix.ends_with(sup_suffix)
                        && sub_suffix.as_bytes()[sub_suffix.len() - sup_suffix.len() - 1] == b'.')
            }
            _ => false,
        }
    }
}

fn normalize_target_host(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(trimmed);
    if let Ok(ip) = stripped.parse::<IpAddr>() {
        return ip.to_string();
    }
    stripped.trim_end_matches('.').to_ascii_lowercase()
}

fn parse_port(raw_port: &str, original: &str) -> Result<u16, String> {
    if raw_port.is_empty() || !raw_port.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid port in host pattern `{original}`"));
    }
    let port: u16 = raw_port
        .parse()
        .map_err(|_| format!("invalid port in host pattern `{original}`"))?;
    if port == 0 {
        return Err(format!("port 0 is not allowed in host pattern `{original}`"));
    }
    Ok(port)
}

fn validate_domain_label_chars(domain: &str, original: &str) -> Result<(), String> {
    if domain.is_empty() {
        return Err(format!("empty domain in host pattern `{original}`"));
    }
    if domain.contains('*') {
        return Err(format!(
            "wildcard `*` is only allowed as `*` or leading `*.` in `{original}`"
        ));
    }
    if domain.starts_with('.') || domain.ends_with('.') || domain.contains("..") {
        return Err(format!("invalid dots in host pattern `{original}`"));
    }
    for label in domain.split('.') {
        if label.is_empty()
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(format!("invalid host character in `{original}`"));
        }
    }
    Ok(())
}

pub fn parse_host_pattern(raw: &str) -> Result<HostAllowPattern, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("host pattern cannot be empty".to_string());
    }
    if trimmed.contains("://")
        || trimmed.contains('/')
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.contains('@')
        || trimmed.chars().any(char::is_whitespace)
    {
        return Err(format!(
            "host pattern `{trimmed}` must only contain host (or `*.domain`) and optional `:port` without scheme or path"
        ));
    }

    if let Some(after_open) = trimmed.strip_prefix('[') {
        let Some((ip_part, rest)) = after_open.split_once(']') else {
            return Err(format!("unclosed `[` in IPv6 host pattern `{trimmed}`"));
        };
        let ip: IpAddr = ip_part
            .parse()
            .map_err(|_| format!("invalid IPv6 address in host pattern `{trimmed}`"))?;
        if !matches!(ip, IpAddr::V6(_)) {
            return Err(format!(
                "bracketed address in `{trimmed}` must be an IPv6 literal"
            ));
        }
        let port = if rest.is_empty() {
            None
        } else if let Some(port_part) = rest.strip_prefix(':') {
            Some(parse_port(port_part, trimmed)?)
        } else {
            return Err(format!("unexpected trailing text in `{trimmed}`"));
        };
        return Ok(HostAllowPattern {
            kind: HostMatchKind::Exact(ip.to_string()),
            port,
            raw_is_ipv6: true,
        });
    }

    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return Ok(HostAllowPattern {
            raw_is_ipv6: matches!(ip, IpAddr::V6(_)),
            kind: HostMatchKind::Exact(ip.to_string()),
            port: None,
        });
    }

    let (host_part, port) = match trimmed.rsplit_once(':') {
        Some((h, p)) => (h, Some(parse_port(p, trimmed)?)),
        None => (trimmed, None),
    };

    if host_part == "*" {
        return Ok(HostAllowPattern {
            kind: HostMatchKind::Any,
            port,
            raw_is_ipv6: false,
        });
    }

    if let Some(suffix) = host_part.strip_prefix("*.") {
        let lower = suffix.to_ascii_lowercase();
        validate_domain_label_chars(&lower, trimmed)?;
        if lower.parse::<IpAddr>().is_ok() {
            return Err(format!(
                "wildcard prefix `*.` cannot wrap an IP address in `{trimmed}`"
            ));
        }
        return Ok(HostAllowPattern {
            kind: HostMatchKind::Wildcard(lower),
            port,
            raw_is_ipv6: false,
        });
    }

    if let Ok(ip) = host_part.parse::<IpAddr>() {
        return Ok(HostAllowPattern {
            raw_is_ipv6: matches!(ip, IpAddr::V6(_)),
            kind: HostMatchKind::Exact(ip.to_string()),
            port,
        });
    }

    let lower = host_part.to_ascii_lowercase();
    validate_domain_label_chars(&lower, trimmed)?;
    Ok(HostAllowPattern {
        kind: HostMatchKind::Exact(lower),
        port,
        raw_is_ipv6: false,
    })
}

pub fn normalize_host_patterns(raw: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for entry in raw {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let canonical = parse_host_pattern(trimmed)?.canonical();
        if !out.contains(&canonical) {
            out.push(canonical);
        }
    }
    Ok(out)
}

pub fn is_pattern_covered_by(sub_raw: &str, workspace_patterns: &[String]) -> Result<bool, String> {
    let sub = parse_host_pattern(sub_raw)?;
    for sup_raw in workspace_patterns {
        let sup = parse_host_pattern(sup_raw)?;
        if sub.is_covered_by(&sup) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn compile_patterns(raw: &[String], label: &str) -> Result<Vec<HostAllowPattern>, SandboxHttpError> {
    raw.iter()
        .map(|entry| {
            parse_host_pattern(entry).map_err(|err| {
                SandboxHttpError::AccessDenied(format!(
                    "{ERR_ACCESS_DENIED_PREFIX}: invalid {label} host pattern `{entry}`: {err}"
                ))
            })
        })
        .collect()
}

fn check_parsed_url_allowed(
    url: &Url,
    workspace_patterns: &[HostAllowPattern],
    tool_patterns: &[HostAllowPattern],
) -> Result<(), SandboxHttpError> {
    match url.scheme() {
        "http" | "https" => {}
        other => {
            return Err(SandboxHttpError::AccessDenied(format!(
                "{ERR_ACCESS_DENIED_PREFIX}: sandbox fetch only allows http/https URLs, got `{other}:`"
            )));
        }
    }

    let Some(raw_host) = url.host_str() else {
        return Err(SandboxHttpError::InvalidRequest(
            "URL does not include a host".to_string(),
        ));
    };
    let Some(port) = url.port_or_known_default() else {
        return Err(SandboxHttpError::InvalidRequest(
            "URL port could not be determined".to_string(),
        ));
    };

    if workspace_patterns.is_empty() {
        return Err(SandboxHttpError::AccessDenied(format!(
            "{ERR_ACCESS_DENIED_PREFIX}: workspace sandbox HTTP allowlist is empty; configure allowed_hosts in Tools & MCP"
        )));
    }

    let host_display = normalize_target_host(raw_host);
    if !workspace_patterns.iter().any(|p| p.matches(raw_host, port)) {
        return Err(SandboxHttpError::AccessDenied(format!(
            "{ERR_ACCESS_DENIED_PREFIX}: host `{host_display}:{port}` is not in workspace sandbox allowlist"
        )));
    }

    if !tool_patterns.is_empty() && !tool_patterns.iter().any(|p| p.matches(raw_host, port)) {
        return Err(SandboxHttpError::AccessDenied(format!(
            "{ERR_ACCESS_DENIED_PREFIX}: host `{host_display}:{port}` is not in tool allowed_hosts"
        )));
    }

    Ok(())
}

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    let is_cgnat = o[0] == 100 && (64..=127).contains(&o[1]);
    let is_ietf_protocol = o[0] == 192 && o[1] == 0 && o[2] == 0;
    let is_benchmark = o[0] == 198 && (o[1] == 18 || o[1] == 19);
    let is_reserved = o[0] >= 240;
    !(ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || ip.is_multicast()
        || is_cgnat
        || is_ietf_protocol
        || is_benchmark
        || is_reserved)
}

/// Returns `true` iff `ip` is a publicly routable unicast address (blocks loopback, private, link-local, ULA, CGNAT, etc.).
pub fn is_public_unicast_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_ipv4(v4),
        IpAddr::V6(v6) => {
            let octets = v6.octets();
            if octets[..12] == [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff] {
                let mapped = Ipv4Addr::new(octets[12], octets[13], octets[14], octets[15]);
                return is_public_ipv4(mapped);
            }
            let seg = v6.segments();
            let is_ula = (seg[0] & 0xfe00) == 0xfc00;
            let is_link_local = (seg[0] & 0xffc0) == 0xfe80;
            let is_doc = seg[0] == 0x2001 && seg[1] == 0x0db8;
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || is_ula
                || is_link_local
                || is_doc)
        }
    }
}

/// Enforces SSRF protection (no credentials, no internal hostnames, public unicast IP/DNS only) on dynamically allowlisted search URLs.
pub async fn validate_public_search_fetch_target(url: &Url) -> Result<(), SandboxHttpError> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(SandboxHttpError::AccessDenied(format!(
            "{ERR_ACCESS_DENIED_PREFIX}: sandbox fetch only allows http/https URLs"
        )));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(SandboxHttpError::AccessDenied(format!(
            "{ERR_ACCESS_DENIED_PREFIX}: URLs with embedded credentials are not allowed"
        )));
    }
    let Some(raw_host) = url.host_str() else {
        return Err(SandboxHttpError::InvalidRequest(
            "URL does not include a host".to_string(),
        ));
    };
    let Some(port) = url.port_or_known_default() else {
        return Err(SandboxHttpError::InvalidRequest(
            "URL port could not be determined".to_string(),
        ));
    };
    let host_clean = normalize_target_host(raw_host);
    if host_clean.is_empty()
        || host_clean == "localhost"
        || host_clean.ends_with(".localhost")
        || host_clean.ends_with(".local")
        || host_clean.ends_with(".internal")
    {
        return Err(SandboxHttpError::AccessDenied(format!(
            "{ERR_ACCESS_DENIED_PREFIX}: SSRF blocked internal host `{host_clean}`"
        )));
    }

    if let Ok(ip) = host_clean.parse::<IpAddr>() {
        if !is_public_unicast_ip(ip) {
            return Err(SandboxHttpError::AccessDenied(format!(
                "{ERR_ACCESS_DENIED_PREFIX}: SSRF blocked non-public IP `{ip}`"
            )));
        }
        return Ok(());
    }

    let addrs: Vec<_> = tokio::net::lookup_host((host_clean.as_str(), port))
        .await
        .map_err(|e| {
            SandboxHttpError::Network(format!("DNS resolution failed for `{host_clean}`: {e}"))
        })?
        .collect();
    if addrs.is_empty() {
        return Err(SandboxHttpError::Network(format!(
            "DNS resolution returned no addresses for `{host_clean}`"
        )));
    }
    for addr in addrs {
        if !is_public_unicast_ip(addr.ip()) {
            return Err(SandboxHttpError::AccessDenied(format!(
                "{ERR_ACCESS_DENIED_PREFIX}: SSRF blocked non-public resolved IP `{}` for `{host_clean}`",
                addr.ip()
            )));
        }
    }
    Ok(())
}

/// Validates a target URL against sandbox allowlists or an exact same-run search URL bypass (with SSRF protection).
pub async fn check_url_allowed_with_exact_bypass<F>(
    url_str: &str,
    workspace_allowed_hosts: &[String],
    tool_allowed_hosts: &[String],
    is_exact_url_bypassed: F,
) -> Result<Url, SandboxHttpError>
where
    F: Fn(&Url) -> bool,
{
    let url = Url::parse(url_str)
        .map_err(|err| SandboxHttpError::InvalidRequest(format!("invalid URL `{url_str}`: {err}")))?;
    let ws_patterns = compile_patterns(workspace_allowed_hosts, "workspace")?;
    let tool_patterns = compile_patterns(tool_allowed_hosts, "tool")?;
    match check_parsed_url_allowed(&url, &ws_patterns, &tool_patterns) {
        Ok(()) => Ok(url),
        Err(err) => {
            if matches!(url.scheme(), "http" | "https")
                && tool_patterns.is_empty()
                && is_exact_url_bypassed(&url)
            {
                validate_public_search_fetch_target(&url).await?;
                return Ok(url);
            }
            Err(err)
        }
    }
}

pub fn check_sandbox_url_allowed(
    url_str: &str,
    workspace_allowed_hosts: &[String],
    tool_allowed_hosts: &[String],
) -> Result<Url, SandboxHttpError> {
    let url = Url::parse(url_str)
        .map_err(|err| SandboxHttpError::InvalidRequest(format!("invalid URL `{url_str}`: {err}")))?;
    let ws_patterns = compile_patterns(workspace_allowed_hosts, "workspace")?;
    let tool_patterns = compile_patterns(tool_allowed_hosts, "tool")?;
    check_parsed_url_allowed(&url, &ws_patterns, &tool_patterns)?;
    Ok(url)
}

pub async fn execute_sandbox_http_request(
    req: SandboxHttpRequest,
    workspace_allowed_hosts: &[String],
    tool_allowed_hosts: &[String],
    deadline: Instant,
) -> Result<SandboxHttpResponse, SandboxHttpError> {
    execute_sandbox_http_request_with_url_bypass(
        req,
        workspace_allowed_hosts,
        tool_allowed_hosts,
        |_| false,
        deadline,
    )
    .await
}

/// Executes a sandboxed HTTP request, permitting exact-URL bypasses that also satisfy SSRF validation.
pub async fn execute_sandbox_http_request_with_url_bypass<F>(
    req: SandboxHttpRequest,
    workspace_allowed_hosts: &[String],
    tool_allowed_hosts: &[String],
    is_exact_url_bypassed: F,
    deadline: Instant,
) -> Result<SandboxHttpResponse, SandboxHttpError>
where
    F: Fn(&Url) -> bool,
{
    let initial_url = check_url_allowed_with_exact_bypass(
        &req.url,
        workspace_allowed_hosts,
        tool_allowed_hosts,
        &is_exact_url_bypassed,
    )
    .await?;

    let ws_patterns = compile_patterns(workspace_allowed_hosts, "workspace")?;
    let tool_patterns = compile_patterns(tool_allowed_hosts, "tool")?;

    let client = shared_no_redirect_http_client();
    let mut method = reqwest::Method::from_bytes(req.method.trim().to_ascii_uppercase().as_bytes())
        .map_err(|err| SandboxHttpError::InvalidRequest(format!("invalid HTTP method: {err}")))?;

    let mut current_url = initial_url;
    let mut current_headers = req.headers;
    let mut current_body = req.body;
    let mut hops: usize = 0;

    let (mut response, redirected) = loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| SandboxHttpError::Network("sandbox execution timed out".to_string()))?;

        let mut builder = client
            .request(method.clone(), current_url.clone())
            .timeout(remaining.min(Duration::from_secs(120)));
        for (name, value) in &current_headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        if let Some(ref body) = current_body {
            builder = builder.body(body.clone());
        }

        let response = builder.send().await.map_err(|err| {
            let msg = format_reqwest_error(&err);
            if msg.contains(ERR_ACCESS_DENIED_PREFIX) {
                SandboxHttpError::AccessDenied(msg)
            } else {
                SandboxHttpError::Network(msg)
            }
        })?;

        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308)
            && let Some(loc_hdr) = response.headers().get(reqwest::header::LOCATION)
        {
            hops += 1;
            if hops > MAX_SANDBOX_HTTP_REDIRECTS {
                return Err(SandboxHttpError::Network(format!(
                    "ERR_TOO_MANY_REDIRECTS: exceeded {MAX_SANDBOX_HTTP_REDIRECTS} redirects"
                )));
            }
            let loc_str = loc_hdr.to_str().map_err(|err| {
                SandboxHttpError::Network(format!("invalid redirect Location header: {err}"))
            })?;
            let next_url = current_url.join(loc_str).map_err(|err| {
                SandboxHttpError::Network(format!("invalid redirect URL `{loc_str}`: {err}"))
            })?;
            if let Err(err) = check_parsed_url_allowed(&next_url, &ws_patterns, &tool_patterns) {
                if matches!(next_url.scheme(), "http" | "https")
                    && tool_patterns.is_empty()
                    && is_exact_url_bypassed(&next_url)
                {
                    validate_public_search_fetch_target(&next_url).await?;
                } else {
                    return Err(err);
                }
            }
            if !same_http_origin(&current_url, &next_url) {
                current_headers.retain(|(name, _)| {
                    !matches!(
                        name.trim().to_ascii_lowercase().as_str(),
                        "authorization" | "cookie" | "proxy-authorization"
                    )
                });
            }
            if status == 303
                || ((status == 301 || status == 302) && method == reqwest::Method::POST)
            {
                method = reqwest::Method::GET;
                current_body = None;
                current_headers.retain(|(name, _)| {
                    !matches!(
                        name.trim().to_ascii_lowercase().as_str(),
                        "content-length" | "content-type"
                    )
                });
            }
            current_url = next_url;
            continue;
        }

        break (response, hops > 0);
    };

    let status = response.status().as_u16();
    let status_text = response
        .status()
        .canonical_reason()
        .unwrap_or("")
        .to_string();
    let final_url = response.url().to_string();
    let headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.as_str().to_string(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();

    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| SandboxHttpError::Network(format!("failed reading HTTP body: {err}")))?
    {
        if body.len().saturating_add(chunk.len()) > MAX_SANDBOX_HTTP_BODY_BYTES {
            return Err(SandboxHttpError::Network(format!(
                "ERR_RESPONSE_TOO_LARGE: HTTP response body exceeded {MAX_SANDBOX_HTTP_BODY_BYTES} bytes"
            )));
        }
        body.extend_from_slice(&chunk);
    }

    Ok(SandboxHttpResponse {
        status,
        status_text,
        url: final_url,
        redirected,
        headers,
        body,
    })
}

fn format_reqwest_error(err: &reqwest::Error) -> String {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(cur) = source {
        let text = cur.to_string();
        if text.contains(ERR_ACCESS_DENIED_PREFIX) || text.contains("ERR_TOO_MANY_REDIRECTS") {
            return text;
        }
        source = cur.source();
    }
    err.to_string()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BridgeHttpRequest {
    url: String,
    method: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
    #[serde(default)]
    body_text: Option<String>,
    #[serde(default)]
    body_base64: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BridgeHttpResponse {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    status_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    redirected: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    headers: Vec<(String, String)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body_base64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(default)]
    access_denied: bool,
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = if chunk.len() > 1 { chunk[1] } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] } else { 0 };
        let triple = ((b0 as u32) << 16) | ((b1 as u32) << 8) | (b2 as u32);
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    let cleaned: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if cleaned.len() % 4 != 0 {
        return Err("invalid base64 length".to_string());
    }
    let val = |b: u8| -> Result<u8, String> {
        match b {
            b'A'..=b'Z' => Ok(b - b'A'),
            b'a'..=b'z' => Ok(b - b'a' + 26),
            b'0'..=b'9' => Ok(b - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(format!("invalid base64 byte: {b}")),
        }
    };
    let mut out = Vec::with_capacity(cleaned.len() / 4 * 3);
    for chunk in cleaned.chunks_exact(4) {
        let v0 = val(chunk[0])?;
        let v1 = val(chunk[1])?;
        let p2 = chunk[2] == b'=';
        let p3 = chunk[3] == b'=';
        let v2 = if p2 { 0 } else { val(chunk[2])? };
        let v3 = if p3 { 0 } else { val(chunk[3])? };
        let triple = ((v0 as u32) << 18) | ((v1 as u32) << 12) | ((v2 as u32) << 6) | (v3 as u32);
        out.push(((triple >> 16) & 0xff) as u8);
        if !p2 {
            out.push(((triple >> 8) & 0xff) as u8);
        }
        if !p3 {
            out.push((triple & 0xff) as u8);
        }
    }
    Ok(out)
}

pub fn execute_sandbox_http_bridge_json(
    req_json: &str,
    workspace_allowed_hosts: &[String],
    tool_allowed_hosts: &[String],
    rt_handle: &tokio::runtime::Handle,
    deadline: Instant,
) -> String {
    let parsed: BridgeHttpRequest = match serde_json::from_str(req_json) {
        Ok(v) => v,
        Err(err) => {
            return serde_json::to_string(&BridgeHttpResponse {
                ok: false,
                status: None,
                status_text: None,
                url: None,
                redirected: None,
                headers: Vec::new(),
                body_text: None,
                body_base64: None,
                error: Some(format!("invalid fetch bridge request: {err}")),
                access_denied: false,
            })
            .unwrap_or_else(|_| "{\"ok\":false,\"error\":\"serialization failure\"}".to_string());
        }
    };

    let body = if let Some(b64) = parsed.body_base64 {
        match base64_decode(&b64) {
            Ok(bytes) => Some(bytes),
            Err(err) => {
                return serde_json::to_string(&BridgeHttpResponse {
                    ok: false,
                    status: None,
                    status_text: None,
                    url: None,
                    redirected: None,
                    headers: Vec::new(),
                    body_text: None,
                    body_base64: None,
                    error: Some(err),
                    access_denied: false,
                })
                .unwrap_or_default();
            }
        }
    } else {
        parsed.body_text.map(|s| s.into_bytes())
    };

    let req = SandboxHttpRequest {
        url: parsed.url,
        method: parsed.method,
        headers: parsed.headers,
        body,
    };

    let result = rt_handle.block_on(execute_sandbox_http_request(
        req,
        workspace_allowed_hosts,
        tool_allowed_hosts,
        deadline,
    ));

    let resp = match result {
        Ok(res) => BridgeHttpResponse {
            ok: true,
            status: Some(res.status),
            status_text: Some(res.status_text),
            url: Some(res.url),
            redirected: Some(res.redirected),
            headers: res.headers,
            body_text: Some(String::from_utf8_lossy(&res.body).into_owned()),
            body_base64: Some(base64_encode(&res.body)),
            error: None,
            access_denied: false,
        },
        Err(err) => BridgeHttpResponse {
            ok: false,
            status: None,
            status_text: None,
            url: None,
            redirected: None,
            headers: Vec::new(),
            body_text: None,
            body_base64: None,
            error: Some(err.message().to_string()),
            access_denied: err.is_access_denied(),
        },
    };
    serde_json::to_string(&resp).unwrap_or_else(|_| {
        "{\"ok\":false,\"error\":\"failed to serialize HTTP bridge response\"}".to_string()
    })
}

pub use super::ts_http_js::SANDBOX_FETCH_JS_PRELUDE;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_pattern_matching_and_wildcard_boundary() {
        let wildcard = parse_host_pattern("*.weixin.qq.com").unwrap();
        assert!(wildcard.matches("qyapi.weixin.qq.com", 443));
        assert!(wildcard.matches("a.b.weixin.qq.com", 8443));
        assert!(!wildcard.matches("weixin.qq.com", 443));
        assert!(!wildcard.matches("evilweixin.qq.com", 443));

        let with_port = parse_host_pattern("127.0.0.1:8080").unwrap();
        assert!(with_port.matches("127.0.0.1", 8080));
        assert!(!with_port.matches("127.0.0.1", 9090));

        let ipv6 = parse_host_pattern("[::1]:3000").unwrap();
        assert_eq!(ipv6.canonical(), "[::1]:3000");
        assert!(ipv6.matches("[::1]", 3000));
        assert!(ipv6.matches("::1", 3000));
        assert!(!ipv6.matches("::1", 3001));
    }

    #[test]
    fn host_pattern_coverage_and_validation() {
        assert!(is_pattern_covered_by("api.github.com", &["*".into()]).unwrap());
        assert!(is_pattern_covered_by("qyapi.weixin.qq.com", &["*.weixin.qq.com".into()]).unwrap());
        assert!(!is_pattern_covered_by("weixin.qq.com", &["*.weixin.qq.com".into()]).unwrap());
        assert!(
            !is_pattern_covered_by("api.example.com:8080", &["api.example.com:443".into()])
                .unwrap()
        );
        assert!(
            is_pattern_covered_by("api.example.com:443", &["api.example.com".into()]).unwrap()
        );
        assert!(parse_host_pattern("https://api.github.com").is_err());
        assert!(parse_host_pattern("api.github.com/v1").is_err());
        assert!(parse_host_pattern("api.*.com").is_err());
        assert!(parse_host_pattern("example.com:0").is_err());
    }

    #[test]
    fn url_intersection_enforces_workspace_and_tool_lists() {
        let err = check_sandbox_url_allowed("https://api.github.com/zen", &[], &[]).unwrap_err();
        assert!(err.is_access_denied());

        assert!(
            check_sandbox_url_allowed(
                "https://api.github.com/zen",
                &["api.github.com".into()],
                &[],
            )
            .is_ok()
        );

        let err = check_sandbox_url_allowed(
            "https://evil.example.com/steal",
            &["api.github.com".into()],
            &[],
        )
        .unwrap_err();
        assert!(err.is_access_denied());

        let err = check_sandbox_url_allowed(
            "https://gist.github.com/foo",
            &["*.github.com".into()],
            &["api.github.com".into()],
        )
        .unwrap_err();
        assert!(err.is_access_denied());

        let err = check_sandbox_url_allowed(
            "file:///etc/passwd",
            &["*".into()],
            &[],
        )
        .unwrap_err();
        assert!(err.is_access_denied());
    }
}
