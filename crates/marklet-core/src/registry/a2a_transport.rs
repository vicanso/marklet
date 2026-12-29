use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::{Stream, StreamExt};
use serde_json::Value;

pub const MAX_LAN_PROBE_RESPONSE_BYTES: usize = 1024 * 1024;
pub const MAX_A2A_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

fn max_response_bytes(profile: TransportProfile) -> usize {
    match profile {
        TransportProfile::LanProbe => MAX_LAN_PROBE_RESPONSE_BYTES,
        TransportProfile::LanRpc | TransportProfile::Hub | TransportProfile::External => {
            MAX_A2A_RESPONSE_BYTES
        }
    }
}

fn is_disallowed_redirect_ipv4(v4: std::net::Ipv4Addr) -> bool {
    v4.is_loopback()
        || v4.is_link_local()
        || v4.is_private()
        || v4.is_unspecified()
        || v4.is_multicast()
        || v4.is_broadcast()
}

fn is_disallowed_redirect_ipv6(v6: std::net::Ipv6Addr) -> bool {
    if let Some(mapped) = v6.to_ipv4_mapped() {
        return is_disallowed_redirect_ipv4(mapped);
    }
    v6.is_loopback()
        || v6.is_unspecified()
        || v6.is_multicast()
        || (v6.segments()[0] & 0xffc0) == 0xfe80
        || (v6.segments()[0] & 0xfe00) == 0xfc00
}

fn is_disallowed_external_redirect_url(url: &reqwest::Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return true;
    }
    match url.host() {
        Some(url::Host::Ipv4(v4)) => is_disallowed_redirect_ipv4(v4),
        Some(url::Host::Ipv6(v6)) => is_disallowed_redirect_ipv6(v6),
        Some(url::Host::Domain(domain)) => {
            let lower = domain.trim_end_matches('.').to_ascii_lowercase();
            lower == "localhost" || lower.ends_with(".localhost")
        }
        None => true,
    }
}

/// Network trust & redirect profile applied by [`A2aTransport`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportProfile {
    /// Strict LAN probe client: `no_proxy`, no redirects, 200ms connect, 250ms total timeout.
    LanProbe,
    /// Verified LAN RPC client: `no_proxy`, no redirects, 200ms connect timeout.
    LanRpc,
    /// Hub Relay / Control Plane client: `no_proxy`, no redirects, 5s connect timeout.
    Hub,
    /// Legacy/external direct URL client: `no_proxy`, default redirect following, 5s connect timeout.
    External,
}

/// HTTP method supported by [`A2aTransport`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportMethod {
    Get,
    Post,
}

/// Request envelope dispatched through [`A2aTransport::exchange`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportRequest {
    pub profile: TransportProfile,
    pub method: TransportMethod,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub timeout: Duration,
    /// When true and the peer responds 2xx with `text/event-stream`, return [`TransportBody::Streaming`].
    pub stream_sse: bool,
}

/// Transport-layer failure taxonomy (HTTP 4xx/5xx responses return `Ok(TransportResponse)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportFaultKind {
    Connect,
    Timeout,
    Io,
}

/// Error returned when [`A2aTransport::exchange`] fails before or during body transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportFault {
    pub kind: TransportFaultKind,
    pub message: String,
}

impl TransportFault {
    pub fn connect(message: impl Into<String>) -> Self {
        Self {
            kind: TransportFaultKind::Connect,
            message: message.into(),
        }
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self {
            kind: TransportFaultKind::Timeout,
            message: message.into(),
        }
    }

    pub fn io(message: impl Into<String>) -> Self {
        Self {
            kind: TransportFaultKind::Io,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for TransportFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TransportFault {}

pub type TransportByteStream =
    Pin<Box<dyn Stream<Item = Result<Vec<u8>, TransportFault>> + Send>>;

/// Response body returned by [`A2aTransport::exchange`].
pub enum TransportBody {
    Buffered(Vec<u8>),
    Streaming(TransportByteStream),
}

impl std::fmt::Debug for TransportBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Buffered(bytes) => f.debug_tuple("Buffered").field(&bytes.len()).finish(),
            Self::Streaming(_) => f.write_str("Streaming(..)"),
        }
    }
}

/// Response returned by [`A2aTransport::exchange`].
#[derive(Debug)]
pub struct TransportResponse {
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub body: TransportBody,
}

impl TransportResponse {
    pub fn json(status: u16, value: &Value) -> Self {
        let bytes = serde_json::to_vec(value).unwrap_or_default();
        let mut headers = HashMap::new();
        headers.insert("content-type".to_string(), "application/json".to_string());
        Self {
            status,
            headers,
            body: TransportBody::Buffered(bytes),
        }
    }

    pub fn plain(status: u16, text: impl Into<String>) -> Self {
        Self {
            status,
            headers: HashMap::new(),
            body: TransportBody::Buffered(text.into().into_bytes()),
        }
    }

    pub fn sse_chunks(status: u16, chunks: Vec<Result<Vec<u8>, TransportFault>>) -> Self {
        let mut headers = HashMap::new();
        headers.insert("content-type".to_string(), "text/event-stream".to_string());
        Self {
            status,
            headers,
            body: TransportBody::Streaming(Box::pin(futures::stream::iter(chunks))),
        }
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers
            .insert(name.into().to_ascii_lowercase(), value.into());
        self
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        let lower = name.to_ascii_lowercase();
        self.headers.get(&lower).map(String::as_str)
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub async fn into_bytes(self) -> Result<Vec<u8>, TransportFault> {
        match self.body {
            TransportBody::Buffered(bytes) => Ok(bytes),
            TransportBody::Streaming(mut stream) => {
                let mut out = Vec::new();
                while let Some(chunk) = stream.next().await {
                    let bytes = chunk?;
                    if out.len().saturating_add(bytes.len()) > MAX_A2A_RESPONSE_BYTES {
                        return Err(TransportFault::io(format!(
                            "response_too_large: streamed A2A body exceeds {MAX_A2A_RESPONSE_BYTES} byte limit"
                        )));
                    }
                    out.extend_from_slice(&bytes);
                }
                Ok(out)
            }
        }
    }
}

/// Low-level HTTP/SSE transport port used by `IdentityAuthority` and `HybridA2AClient`.
#[async_trait]
pub trait A2aTransport: Send + Sync + 'static {
    async fn exchange(&self, req: TransportRequest) -> Result<TransportResponse, TransportFault>;
}

/// Production [`A2aTransport`] backed by pre-configured profile-specific `reqwest::Client`s.
#[derive(Clone, Debug)]
pub struct ReqwestA2aTransport {
    lan_probe: reqwest::Client,
    lan_rpc: reqwest::Client,
    hub: reqwest::Client,
    external: reqwest::Client,
}

impl Default for ReqwestA2aTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl ReqwestA2aTransport {
    pub fn new() -> Self {
        crate::ensure_tls_provider();
        let lan_probe = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_millis(200))
            .timeout(Duration::from_millis(250))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        let lan_rpc = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_millis(200))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        let hub = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        let external = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= 10 {
                    return attempt.error("too many redirects");
                }
                if is_disallowed_external_redirect_url(attempt.url()) {
                    let msg = format!(
                        "blocked external redirect to disallowed target `{}`",
                        attempt.url()
                    );
                    return attempt.error(msg);
                }
                attempt.follow()
            }))
            .connect_timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self {
            lan_probe,
            lan_rpc,
            hub,
            external,
        }
    }

    fn client_for(&self, profile: TransportProfile) -> &reqwest::Client {
        match profile {
            TransportProfile::LanProbe => &self.lan_probe,
            TransportProfile::LanRpc => &self.lan_rpc,
            TransportProfile::Hub => &self.hub,
            TransportProfile::External => &self.external,
        }
    }
}

fn map_reqwest_error(err: reqwest::Error) -> TransportFault {
    if err.is_connect() {
        TransportFault::connect(err.to_string())
    } else if err.is_timeout() {
        TransportFault::timeout(err.to_string())
    } else {
        TransportFault::io(err.to_string())
    }
}

#[async_trait]
impl A2aTransport for ReqwestA2aTransport {
    async fn exchange(&self, req: TransportRequest) -> Result<TransportResponse, TransportFault> {
        let client = self.client_for(req.profile);
        let method = match req.method {
            TransportMethod::Get => reqwest::Method::GET,
            TransportMethod::Post => reqwest::Method::POST,
        };

        let mut builder = client.request(method, &req.url);
        for (k, v) in &req.headers {
            builder = builder.header(k.as_str(), v.as_str());
        }
        if !req.body.is_empty() {
            builder = builder.body(req.body);
        }
        if !req.timeout.is_zero() {
            builder = builder.timeout(req.timeout);
        }

        let resp = builder.send().await.map_err(map_reqwest_error)?;
        let status = resp.status().as_u16();
        let max_bytes = max_response_bytes(req.profile);
        if resp
            .content_length()
            .is_some_and(|len| len > max_bytes as u64)
        {
            return Err(TransportFault::io(format!(
                "response_too_large: A2A response Content-Length exceeds {max_bytes} byte limit"
            )));
        }

        let mut headers = HashMap::new();
        for (k, v) in resp.headers() {
            if let Ok(val) = v.to_str() {
                headers.insert(k.as_str().to_ascii_lowercase(), val.to_string());
            }
        }

        let is_sse = req.stream_sse
            && (200..300).contains(&status)
            && headers
                .get("content-type")
                .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"));

        let body = if is_sse {
            let stream = futures::stream::try_unfold(
                (resp.bytes_stream(), 0usize, max_bytes),
                |(mut inner, seen, cap)| async move {
                    match inner.next().await {
                        None => Ok(None),
                        Some(Err(err)) => Err(map_reqwest_error(err)),
                        Some(Ok(chunk)) => {
                            let next_seen = seen.saturating_add(chunk.len());
                            if next_seen > cap {
                                return Err(TransportFault::io(format!(
                                    "response_too_large: A2A streamed response exceeds {cap} byte limit"
                                )));
                            }
                            Ok(Some((chunk.to_vec(), (inner, next_seen, cap))))
                        }
                    }
                },
            );
            TransportBody::Streaming(Box::pin(stream))
        } else {
            let mut stream = resp.bytes_stream();
            let mut buf = Vec::new();
            while let Some(chunk_res) = stream.next().await {
                let chunk = chunk_res.map_err(map_reqwest_error)?;
                if buf.len().saturating_add(chunk.len()) > max_bytes {
                    return Err(TransportFault::io(format!(
                        "response_too_large: A2A response body exceeds {max_bytes} byte limit"
                    )));
                }
                buf.extend_from_slice(&chunk);
            }
            TransportBody::Buffered(buf)
        };

        Ok(TransportResponse {
            status,
            headers,
            body,
        })
    }
}

type InMemoryHandler =
    Arc<dyn Fn(&TransportRequest) -> Result<TransportResponse, TransportFault> + Send + Sync>;

struct InMemoryRoute {
    method: Option<TransportMethod>,
    pattern: String,
    exact: bool,
    handler: InMemoryHandler,
}

/// Deterministic in-memory [`A2aTransport`] for socket-free integration tests.
///
/// Handlers match most-recently-registered-first so tests can override a peer route mid-run.
#[derive(Clone, Default)]
pub struct InMemoryA2aTransport {
    routes: Arc<Mutex<Vec<InMemoryRoute>>>,
    recorded: Arc<Mutex<Vec<TransportRequest>>>,
}

impl InMemoryA2aTransport {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on_exchange(
        &self,
        method: Option<TransportMethod>,
        pattern: impl Into<String>,
        exact: bool,
        handler: impl Fn(&TransportRequest) -> Result<TransportResponse, TransportFault>
            + Send
            + Sync
            + 'static,
    ) {
        self.routes.lock().unwrap().push(InMemoryRoute {
            method,
            pattern: pattern.into(),
            exact,
            handler: Arc::new(handler),
        });
    }

    pub fn on_get(
        &self,
        url: impl Into<String>,
        handler: impl Fn(&TransportRequest) -> Result<TransportResponse, TransportFault>
            + Send
            + Sync
            + 'static,
    ) {
        self.on_exchange(Some(TransportMethod::Get), url, true, handler);
    }

    pub fn on_get_prefix(
        &self,
        url_prefix: impl Into<String>,
        handler: impl Fn(&TransportRequest) -> Result<TransportResponse, TransportFault>
            + Send
            + Sync
            + 'static,
    ) {
        self.on_exchange(Some(TransportMethod::Get), url_prefix, false, handler);
    }

    pub fn on_post(
        &self,
        url: impl Into<String>,
        handler: impl Fn(&TransportRequest) -> Result<TransportResponse, TransportFault>
            + Send
            + Sync
            + 'static,
    ) {
        self.on_exchange(Some(TransportMethod::Post), url, true, handler);
    }

    pub fn on_post_prefix(
        &self,
        url_prefix: impl Into<String>,
        handler: impl Fn(&TransportRequest) -> Result<TransportResponse, TransportFault>
            + Send
            + Sync
            + 'static,
    ) {
        self.on_exchange(Some(TransportMethod::Post), url_prefix, false, handler);
    }

    pub fn recorded_requests(&self) -> Vec<TransportRequest> {
        self.recorded.lock().unwrap().clone()
    }

    pub fn clear_recorded(&self) {
        self.recorded.lock().unwrap().clear();
    }

    pub fn call_count_matching(&self, url_substring: &str) -> usize {
        self.recorded
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.url.contains(url_substring))
            .count()
    }
}

#[async_trait]
impl A2aTransport for InMemoryA2aTransport {
    async fn exchange(&self, req: TransportRequest) -> Result<TransportResponse, TransportFault> {
        self.recorded.lock().unwrap().push(req.clone());
        let handler = {
            let routes = self.routes.lock().unwrap();
            routes
                .iter()
                .rev()
                .find(|r| {
                    let method_ok = r.method.is_none_or(|m| m == req.method);
                    let url_ok = if r.exact {
                        req.url == r.pattern
                    } else {
                        req.url.starts_with(&r.pattern)
                    };
                    method_ok && url_ok
                })
                .map(|r| r.handler.clone())
        };
        match handler {
            Some(h) => h(&req),
            None => Err(TransportFault::connect(format!(
                "in-memory transport: no route matched {:?} {}",
                req.method, req.url
            ))),
        }
    }
}
