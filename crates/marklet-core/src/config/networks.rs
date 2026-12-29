use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;
use std::time::{Duration, Instant};

use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use url::Url;

pub const GLOBAL_NETWORKS_REL_PATH: &str = "config/networks.yaml";
pub const DEFAULT_PROBE_TIMEOUT_MS: u64 = 1_500;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkProfileEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cidrs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub probes: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub exclude_vpn: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworksYamlFile {
    #[serde(default)]
    pub networks: BTreeMap<String, NetworkProfileEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LocalNetInterface {
    pub name: String,
    pub ip: IpAddr,
    pub is_vpn: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeCheckDetail {
    pub target: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_code: Option<u16>,
    pub latency_ms: u64,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkProfileTestResult {
    pub matched: bool,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_cidr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_interface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_ip: Option<String>,
    #[serde(default)]
    pub probe_results: Vec<ProbeCheckDetail>,
    pub duration_ms: u64,
}

pub type BoxProbeFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Transport-level outcome of probing one TCP or HTTP(S) target before profile-level
/// policy checks (`exclude_vpn`, OR/AND composition, or TTL caching) are applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SingleProbeOutcome {
    pub ok: bool,
    pub status_code: Option<u16>,
    pub latency_ms: u64,
    pub detail: String,
    /// Outbound local source IP selected by the OS routing table / socket when known.
    pub outbound_ip: Option<IpAddr>,
}

/// Narrow OS network I/O seam: active interface enumeration and single-target reachability probing.
///
/// Adapters perform raw observation only: they must NOT implement CIDR matching, `cidrs` ->
/// `probes` short-circuiting, multi-probe OR loops, `exclude_vpn` policy, or TTL caching.
pub trait NetworkProbePort: Send + Sync {
    /// Lists active non-loopback local network interfaces (`name`, `ip`, `is_vpn`).
    fn list_interfaces(&self) -> Vec<LocalNetInterface>;

    /// Executes one uncached TCP or HTTP(S) probe against `target` within `timeout`.
    ///
    /// When `allowed_non_vpn_interfaces` is `Some(interfaces)`, socket-based adapters pre-check
    /// the outbound local route source IP before sending HTTP bytes so probe traffic never leaks
    /// onto an excluded VPN tunnel.
    fn probe_target<'a>(
        &'a self,
        target: &'a str,
        timeout: Duration,
        allowed_non_vpn_interfaces: Option<&'a [LocalNetInterface]>,
    ) -> BoxProbeFuture<'a, SingleProbeOutcome>;
}

/// Production `NetworkProbePort` adapter backed by OS interface tables, `tokio::net::TcpStream`,
/// UDP outbound route inspection, and the shared no-proxy `reqwest::Client`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemNetworkProbe;

impl NetworkProbePort for SystemNetworkProbe {
    fn list_interfaces(&self) -> Vec<LocalNetInterface> {
        list_active_local_interfaces()
    }

    fn probe_target<'a>(
        &'a self,
        target: &'a str,
        timeout: Duration,
        allowed_non_vpn_interfaces: Option<&'a [LocalNetInterface]>,
    ) -> BoxProbeFuture<'a, SingleProbeOutcome> {
        Box::pin(run_single_probe_outcome(
            target,
            timeout,
            allowed_non_vpn_interfaces,
        ))
    }
}

#[derive(Default)]
struct InMemoryProbeState {
    interfaces: Vec<LocalNetInterface>,
    outcomes: HashMap<String, SingleProbeOutcome>,
    calls: Vec<String>,
}

/// Scriptable in-memory `NetworkProbePort` adapter for deterministic tests without OS network dependencies.
#[derive(Default)]
pub struct InMemoryNetworkProbe {
    state: RwLock<InMemoryProbeState>,
}

impl InMemoryNetworkProbe {
    pub fn new(interfaces: Vec<LocalNetInterface>) -> Self {
        Self {
            state: RwLock::new(InMemoryProbeState {
                interfaces,
                outcomes: HashMap::new(),
                calls: Vec::new(),
            }),
        }
    }

    pub fn set_interfaces(&self, interfaces: Vec<LocalNetInterface>) {
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        guard.interfaces = interfaces;
    }

    pub fn set_probe_outcome(&self, target: impl Into<String>, outcome: SingleProbeOutcome) {
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        guard.outcomes.insert(target.into(), outcome);
    }

    pub fn set_http_status(&self, target: impl Into<String>, status: u16, outbound_ip: Option<IpAddr>) {
        let ok = status < 500;
        let detail = if ok {
            format!("HTTP {status}")
        } else {
            format!("HTTP server error {status}")
        };
        self.set_probe_outcome(
            target,
            SingleProbeOutcome {
                ok,
                status_code: Some(status),
                latency_ms: 2,
                detail,
                outbound_ip,
            },
        );
    }

    pub fn set_tcp_ok(&self, target: impl Into<String>, outbound_ip: Option<IpAddr>) {
        self.set_probe_outcome(
            target,
            SingleProbeOutcome {
                ok: true,
                status_code: None,
                latency_ms: 1,
                detail: "tcp connected".to_string(),
                outbound_ip,
            },
        );
    }

    pub fn set_probe_error(&self, target: impl Into<String>, detail: impl Into<String>) {
        self.set_probe_outcome(
            target,
            SingleProbeOutcome {
                ok: false,
                status_code: None,
                latency_ms: 1,
                detail: detail.into(),
                outbound_ip: None,
            },
        );
    }

    pub fn probe_calls(&self) -> Vec<String> {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .calls
            .clone()
    }

    pub fn total_probe_calls(&self) -> usize {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .calls
            .len()
    }

    pub fn clear_probe_calls(&self) {
        self.state
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .calls
            .clear();
    }
}

impl NetworkProbePort for InMemoryNetworkProbe {
    fn list_interfaces(&self) -> Vec<LocalNetInterface> {
        let mut items = self
            .state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .interfaces
            .clone();
        sort_and_dedup_interfaces(&mut items);
        items
    }

    fn probe_target<'a>(
        &'a self,
        target: &'a str,
        _timeout: Duration,
        _allowed_non_vpn_interfaces: Option<&'a [LocalNetInterface]>,
    ) -> BoxProbeFuture<'a, SingleProbeOutcome> {
        let outcome = {
            let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
            guard.calls.push(target.to_string());
            guard.outcomes.get(target).cloned().unwrap_or_else(|| SingleProbeOutcome {
                ok: false,
                status_code: None,
                latency_ms: 1,
                detail: format!("no scripted probe response for `{target}`"),
                outbound_ip: None,
            })
        };
        Box::pin(async move { outcome })
    }
}

fn sort_and_dedup_interfaces(items: &mut Vec<LocalNetInterface>) {
    items.retain(|iface| is_usable_interface_ip(&iface.ip));
    items.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| a.ip.to_string().cmp(&b.ip.to_string()))
            .then_with(|| a.is_vpn.cmp(&b.is_vpn))
    });
    items.dedup();
}

/// Returns `<marklet_home>/config/networks.yaml`.
pub fn networks_file_path(marklet_home: &Path) -> PathBuf {
    marklet_home.join("config").join("networks.yaml")
}

/// Validates a network profile identifier (`[a-z0-9][a-z0-9_-]{0,63}`).
pub fn is_valid_network_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 64 {
        return false;
    }
    let bytes = name.as_bytes();
    (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
}

fn dedup_trimmed(items: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in items {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

/// Trims fields and deduplicates CIDR and probe lists while preserving order.
pub fn normalize_network_profile(entry: &NetworkProfileEntry) -> NetworkProfileEntry {
    NetworkProfileEntry {
        label: entry
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string),
        cidrs: dedup_trimmed(&entry.cidrs),
        probes: dedup_trimmed(&entry.probes),
        exclude_vpn: entry.exclude_vpn,
    }
}

/// Validates a named network profile and returns its normalized form.
pub fn validate_network_profile(
    name: &str,
    entry: &NetworkProfileEntry,
) -> Result<NetworkProfileEntry, String> {
    let trimmed_name = name.trim();
    if !is_valid_network_name(trimmed_name) {
        return Err(format!(
            "invalid network profile name `{name}` (use 1-64 chars of `[a-z0-9_-]`, starting with a letter or digit)"
        ));
    }

    let norm = normalize_network_profile(entry);
    if norm.cidrs.is_empty() && norm.probes.is_empty() {
        return Err(format!(
            "network profile `{trimmed_name}` must define at least one CIDR subnet or probe target"
        ));
    }

    for cidr in &norm.cidrs {
        IpNet::from_str(cidr).map_err(|e| {
            format!("invalid CIDR `{cidr}` in network profile `{trimmed_name}`: {e}")
        })?;
    }

    for target in &norm.probes {
        let parsed = Url::parse(target).map_err(|e| {
            format!("invalid probe URL `{target}` in network profile `{trimmed_name}`: {e}")
        })?;
        match parsed.scheme() {
            "tcp" => {
                if parsed.host_str().is_none_or(|h| h.is_empty()) {
                    return Err(format!(
                        "TCP probe `{target}` in network profile `{trimmed_name}` is missing a host"
                    ));
                }
                if parsed.port().is_none_or(|p| p == 0) {
                    return Err(format!(
                        "TCP probe `{target}` in network profile `{trimmed_name}` must specify a valid port (e.g. tcp://10.20.1.10:443)"
                    ));
                }
            }
            "http" | "https" => {
                if parsed.host_str().is_none_or(|h| h.is_empty()) {
                    return Err(format!(
                        "HTTP probe `{target}` in network profile `{trimmed_name}` is missing a host"
                    ));
                }
                if parsed.port_or_known_default().is_none() {
                    return Err(format!(
                        "HTTP probe `{target}` in network profile `{trimmed_name}` has an invalid port"
                    ));
                }
            }
            other => {
                return Err(format!(
                    "unsupported probe scheme `{other}` in `{target}` for network profile `{trimmed_name}` (expected `tcp://`, `http://`, or `https://`)"
                ));
            }
        }
    }

    Ok(norm)
}

/// Parses and validates `networks.yaml` contents.
pub fn parse_networks_yaml(raw: &str, source_name: &str) -> Result<NetworksYamlFile, String> {
    if raw.trim().is_empty() {
        return Ok(NetworksYamlFile::default());
    }
    let parsed: NetworksYamlFile = crate::config::yaml_util::from_yaml_str(raw)
        .map_err(|e| format!("invalid YAML in `{source_name}`: {e}"))?;
    validate_networks_file(&parsed)
}

/// Validates and normalizes all profiles inside `NetworksYamlFile`.
pub fn validate_networks_file(file: &NetworksYamlFile) -> Result<NetworksYamlFile, String> {
    let mut normalized = BTreeMap::new();
    for (raw_name, entry) in &file.networks {
        let trimmed_name = raw_name.trim().to_string();
        if normalized.contains_key(&trimmed_name) {
            return Err(format!(
                "duplicate network profile name `{trimmed_name}` after trimming whitespace"
            ));
        }
        let clean = validate_network_profile(&trimmed_name, entry)?;
        normalized.insert(trimmed_name, clean);
    }
    Ok(NetworksYamlFile {
        networks: normalized,
    })
}

/// Validates and serializes `NetworksYamlFile` to canonical YAML.
pub fn serialize_networks_yaml(file: &NetworksYamlFile) -> Result<String, String> {
    let clean = validate_networks_file(file)?;
    crate::config::yaml_util::to_yaml_string(&clean)
        .map_err(|e| format!("failed to serialize networks YAML: {e}"))
}

/// Loads `<marklet_home>/config/networks.yaml`, returning `(default, false)` when missing.
pub fn load_networks_file(marklet_home: &Path) -> Result<(NetworksYamlFile, bool), String> {
    let path = networks_file_path(marklet_home);
    match fs::read_to_string(&path) {
        Ok(raw) => Ok((parse_networks_yaml(&raw, &path.display().to_string())?, true)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Ok((NetworksYamlFile::default(), false))
        }
        Err(err) => Err(format!(
            "failed to read networks config `{}`: {err}",
            path.display()
        )),
    }
}

/// Atomically persists validated network profiles to `<marklet_home>/config/networks.yaml`.
pub fn save_networks_file(
    marklet_home: &Path,
    file: &NetworksYamlFile,
) -> Result<(NetworksYamlFile, PathBuf), String> {
    let clean = validate_networks_file(file)?;
    let yaml = serialize_networks_yaml(&clean)?;
    let path = networks_file_path(marklet_home);
    let config_dir = path
        .parent()
        .ok_or_else(|| "invalid networks config path".to_string())?;
    fs::create_dir_all(config_dir)
        .map_err(|e| format!("failed to create config dir {}: {e}", config_dir.display()))?;

    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = config_dir.join(format!(
        ".networks.yaml.tmp.{}.{}",
        std::process::id(),
        seq
    ));
    if let Err(e) = fs::write(&tmp_path, &yaml) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "failed to write temp networks config {}: {e}",
            tmp_path.display()
        ));
    }
    if let Err(e) = fs::rename(&tmp_path, &path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "failed to replace networks config {}: {e}",
            path.display()
        ));
    }
    Ok((clean, path))
}

/// Classifies known VPN / virtual tunnel interface names across macOS, Linux, and Windows.
pub fn is_vpn_interface_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    const PREFIXES: [&str; 8] = [
        "utun",
        "tun",
        "tap",
        "ppp",
        "ipsec",
        "wg",
        "tailscale",
        "zt",
    ];
    if PREFIXES.iter().any(|p| lower.starts_with(p)) {
        return true;
    }
    const SUBSTRINGS: [&str; 6] = [
        "vpn",
        "wireguard",
        "anyconnect",
        "pangp",
        "tailscale",
        "zerotier",
    ];
    SUBSTRINGS.iter().any(|s| lower.contains(s))
}

fn is_usable_interface_ip(ip: &IpAddr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    match ip {
        IpAddr::V4(_) => true,
        IpAddr::V6(v6) => {
            // Skip IPv6 link-local (fe80::/10).
            (v6.segments()[0] & 0xffc0) != 0xfe80
        }
    }
}

/// Enumerates active non-loopback local interface addresses across Unix and Windows.
pub fn list_active_local_interfaces() -> Vec<LocalNetInterface> {
    let mut items = collect_platform_interfaces();
    sort_and_dedup_interfaces(&mut items);
    items
}

/// Returns `true` if `ip` belongs to the CGNAT overlay mesh range (`100.64.0.0/10`, e.g. Tailscale).
pub fn is_cgnat_overlay_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && (b & 0b1100_0000) == 64
}

/// Returns `true` if `ip` is a private RFC1918 IPv4 address (`10/8`, `172.16/12`, `192.168/16`).
pub fn is_rfc1918_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168)
}

/// Returns `true` if `ip` or `iface_name` corresponds to a local container or VM bridge network
/// (`172.17.0.0/16..=172.31.0.0/16`, `192.168.64.0/18`, or Docker/WSL/VM bridge interfaces).
pub fn is_virtual_bridge_ipv4(ip: Ipv4Addr, iface_name: &str) -> bool {
    let [a, b, c, _] = ip.octets();
    let bridge_cidr =
        (a == 172 && (17..=31).contains(&b)) || (a == 192 && b == 168 && (64..=127).contains(&c));
    if bridge_cidr {
        return true;
    }
    let lower = iface_name.trim().to_ascii_lowercase();
    const BRIDGE_PREFIXES: [&str; 10] = [
        "docker", "br-", "veth", "virbr", "vmnet", "lxcbr", "lxdbr", "cni", "flannel", "podman",
    ];
    if BRIDGE_PREFIXES.iter().any(|p| lower.starts_with(p)) {
        return true;
    }
    lower.contains("vethernet") || lower.contains("wsl") || lower.contains("vboxnet")
}

/// Returns `true` when `iface` carries an IPv4 address safe to advertise for LAN peer discovery.
pub fn is_advertisable_lan_ipv4(iface: &LocalNetInterface, exclude_vpn_lan: bool) -> bool {
    let IpAddr::V4(v4) = iface.ip else {
        return false;
    };
    if v4.is_loopback()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_multicast()
        || v4.is_broadcast()
        || v4.is_documentation()
    {
        return false;
    }
    if is_virtual_bridge_ipv4(v4, &iface.name) {
        return false;
    }
    if is_cgnat_overlay_ipv4(v4) {
        return true;
    }
    !(exclude_vpn_lan && iface.is_vpn)
}

/// Discovers and orders advertisable LAN gateway URLs (`http://<ip>:<lan_port>/a2a`) from `interfaces`.
/// Orders RFC1918 private LAN addresses first, CGNAT overlay (`100.64.0.0/10`) second, and other
/// routable IPv4 addresses third while filtering loopback, link-local, and Docker/VM bridge ranges.
pub fn discover_advertisable_lan_urls_from_interfaces(
    interfaces: &[LocalNetInterface],
    lan_port: u16,
    exclude_vpn_lan: bool,
) -> Vec<String> {
    if lan_port == 0 {
        return Vec::new();
    }
    let mut candidates: Vec<(u8, usize, String)> = Vec::new();
    for (idx, iface) in interfaces.iter().enumerate() {
        if !is_advertisable_lan_ipv4(iface, exclude_vpn_lan) {
            continue;
        }
        let IpAddr::V4(v4) = iface.ip else {
            continue;
        };
        let tier = if is_rfc1918_ipv4(v4) {
            0
        } else if is_cgnat_overlay_ipv4(v4) {
            1
        } else {
            2
        };
        candidates.push((tier, idx, format!("http://{v4}:{lan_port}/a2a")));
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (_, _, url) in candidates {
        if seen.insert(url.clone()) {
            out.push(url);
        }
    }
    out
}

/// Discovers and filters local IPv4 LAN URLs (`http://<ip>:<lan_port>/a2a`) for Hub registration.
pub fn discover_advertisable_lan_urls(lan_port: u16, exclude_vpn_lan: bool) -> Vec<String> {
    let ifaces = list_active_local_interfaces();
    discover_advertisable_lan_urls_from_interfaces(&ifaces, lan_port, exclude_vpn_lan)
}

fn is_disallowed_non_same_egress_ipv4(v4: Ipv4Addr) -> bool {
    v4.is_loopback()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_multicast()
        || v4.is_broadcast()
        || is_rfc1918_ipv4(v4)
}

fn is_disallowed_non_same_egress_ipv6(v6: Ipv6Addr) -> bool {
    if let Some(mapped) = v6.to_ipv4_mapped() {
        return is_disallowed_non_same_egress_ipv4(mapped);
    }
    v6.is_loopback()
        || v6.is_unspecified()
        || v6.is_multicast()
        || (v6.segments()[0] & 0xffc0) == 0xfe80
        || (v6.segments()[0] & 0xfe00) == 0xfc00
}

/// Filters a peer's advertised `lan_url` against `egress_hash` equivalence:
/// keeps valid `http`/`https` URLs when `same_egress` is `true`; when `same_egress` is `false`,
/// allows only routable public/TEST-NET or CGNAT (`100.64.0.0/10`) IP literals (rejecting
/// loopback, link-local, unspecified, multicast, broadcast, RFC1918, IPv6 ULA, and domain names).
pub fn is_lan_url_allowed_for_egress(raw_url: &str, same_egress: bool) -> bool {
    let Ok(parsed) = Url::parse(raw_url.trim()) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = parsed.host() else {
        return false;
    };
    if same_egress {
        return true;
    }
    match host {
        url::Host::Ipv4(v4) => !is_disallowed_non_same_egress_ipv4(v4),
        url::Host::Ipv6(v6) => !is_disallowed_non_same_egress_ipv6(v6),
        url::Host::Domain(_) => false,
    }
}

#[cfg(unix)]
fn collect_platform_interfaces() -> Vec<LocalNetInterface> {
    use std::ffi::CStr;

    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `getifaddrs` writes an OS-allocated linked list head into `head` when returning 0.
    let rc = unsafe { libc::getifaddrs(&mut head) };
    if rc != 0 || head.is_null() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut cur = head;
    // SAFETY: `head` points to a null-terminated `ifaddrs` linked list freed below with `freeifaddrs`.
    unsafe {
        while !cur.is_null() {
            let ifa = &*cur;
            let flags = ifa.ifa_flags as i32;
            let is_up = (flags & libc::IFF_UP) != 0;
            let is_loopback = (flags & libc::IFF_LOOPBACK) != 0;

            if is_up && !is_loopback && !ifa.ifa_addr.is_null() && !ifa.ifa_name.is_null() {
                let name = CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                let ip_opt = match (*ifa.ifa_addr).sa_family as i32 {
                    libc::AF_INET => {
                        let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                        Some(IpAddr::V4(Ipv4Addr::from(sin.sin_addr.s_addr.to_ne_bytes())))
                    }
                    libc::AF_INET6 => {
                        let sin6 = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                        Some(IpAddr::V6(Ipv6Addr::from(sin6.sin6_addr.s6_addr)))
                    }
                    _ => None,
                };
                if let Some(ip) = ip_opt {
                    let is_vpn = is_vpn_interface_name(&name);
                    out.push(LocalNetInterface { name, ip, is_vpn });
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(head);
    }

    out
}

#[cfg(windows)]
fn collect_platform_interfaces() -> Vec<LocalNetInterface> {
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, IF_TYPE_PPP, IF_TYPE_PPPMULTILINKBUNDLE, IF_TYPE_PROP_VIRTUAL,
        IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL, IP_ADAPTER_ADDRESSES_LH,
        IP_ADAPTER_UNICAST_ADDRESS_LH,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{
        AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6,
    };

    unsafe fn pwstr_to_string(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }

    let mut buf_bytes: u32 = 16 * 1024;
    let mut backing: Vec<u128> = Vec::new();
    for _ in 0..4 {
        let words = (buf_bytes as usize).div_ceil(std::mem::size_of::<u128>());
        backing.resize(words, 0);
        // SAFETY: `backing` provides 16-byte aligned memory of at least `buf_bytes` bytes.
        let rc = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC as u32,
                0,
                std::ptr::null(),
                backing.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut buf_bytes,
            )
        };
        if rc == ERROR_SUCCESS {
            break;
        }
        if rc != ERROR_BUFFER_OVERFLOW {
            return Vec::new();
        }
    }
    if backing.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut cur = backing.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    // SAFETY: Linked list pointers reside within `backing` populated by `GetAdaptersAddresses`.
    unsafe {
        while !cur.is_null() {
            let adapter = &*cur;
            if adapter.OperStatus == IfOperStatusUp
                && adapter.IfType != IF_TYPE_SOFTWARE_LOOPBACK
            {
                let friendly = pwstr_to_string(adapter.FriendlyName);
                let description = pwstr_to_string(adapter.Description);
                let display_name = if !friendly.is_empty() {
                    friendly.clone()
                } else {
                    description.clone()
                };
                let is_vpn = matches!(
                    adapter.IfType,
                    IF_TYPE_PPP | IF_TYPE_PPPMULTILINKBUNDLE | IF_TYPE_TUNNEL | IF_TYPE_PROP_VIRTUAL
                ) || is_vpn_interface_name(&friendly)
                    || is_vpn_interface_name(&description);

                let mut uni: *const IP_ADAPTER_UNICAST_ADDRESS_LH = adapter.FirstUnicastAddress;
                while !uni.is_null() {
                    let u = &*uni;
                    let sockaddr: *const SOCKADDR = u.Address.lpSockaddr;
                    if !sockaddr.is_null() {
                        let family = (*sockaddr).sa_family;
                        let ip_opt = if family == AF_INET {
                            let sin = &*(sockaddr as *const SOCKADDR_IN);
                            Some(IpAddr::V4(Ipv4Addr::from(
                                sin.sin_addr.S_un.S_addr.to_ne_bytes(),
                            )))
                        } else if family == AF_INET6 {
                            let sin6 = &*(sockaddr as *const SOCKADDR_IN6);
                            Some(IpAddr::V6(Ipv6Addr::from(sin6.sin6_addr.u.Byte)))
                        } else {
                            None
                        };
                        if let Some(ip) = ip_opt {
                            out.push(LocalNetInterface {
                                name: display_name.clone(),
                                ip,
                                is_vpn,
                            });
                        }
                    }
                    uni = u.Next;
                }
            }
            cur = adapter.Next;
        }
    }

    out
}

#[cfg(not(any(unix, windows)))]
fn collect_platform_interfaces() -> Vec<LocalNetInterface> {
    Vec::new()
}

fn check_local_ip_allowed_for_non_vpn(
    local_ip: IpAddr,
    interfaces: &[LocalNetInterface],
) -> Result<(), String> {
    if local_ip.is_loopback() || local_ip.is_unspecified() {
        return Ok(());
    }
    let has_non_vpn = interfaces
        .iter()
        .any(|iface| iface.ip == local_ip && !iface.is_vpn);
    if has_non_vpn {
        return Ok(());
    }
    if let Some(vpn_iface) = interfaces
        .iter()
        .find(|iface| iface.ip == local_ip && iface.is_vpn)
    {
        return Err(format!(
            "vpn_excluded_route: outbound source IP {local_ip} uses VPN interface `{}`",
            vpn_iface.name
        ));
    }
    Err(format!(
        "vpn_excluded_route: outbound source IP {local_ip} is not on an active non-VPN interface"
    ))
}

fn lookup_outbound_source_ip(remote: SocketAddr) -> std::io::Result<IpAddr> {
    let bind_addr = match remote {
        SocketAddr::V4(_) => SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)),
        SocketAddr::V6(_) => SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, 0, 0, 0)),
    };
    let udp = std::net::UdpSocket::bind(bind_addr)?;
    udp.connect(remote)?;
    Ok(udp.local_addr()?.ip())
}

async fn resolve_and_validate_non_vpn_addrs(
    parsed: &Url,
    port: u16,
    timeout: Duration,
    interfaces: &[LocalNetInterface],
    started: Instant,
) -> Result<(Vec<SocketAddr>, IpAddr), SingleProbeOutcome> {
    let elapsed_ms = |t: Instant| u64::try_from(t.elapsed().as_millis()).unwrap_or(u64::MAX);
    let resolved: Vec<SocketAddr> = match parsed.host() {
        Some(url::Host::Ipv4(v4)) => vec![SocketAddr::new(IpAddr::V4(v4), port)],
        Some(url::Host::Ipv6(v6)) => vec![SocketAddr::new(IpAddr::V6(v6), port)],
        Some(url::Host::Domain(domain)) => {
            let remaining = timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(SingleProbeOutcome {
                    ok: false,
                    status_code: None,
                    latency_ms: elapsed_ms(started),
                    detail: format!("DNS lookup timed out after {}ms", timeout.as_millis()),
                    outbound_ip: None,
                });
            }
            match tokio::time::timeout(remaining, tokio::net::lookup_host((domain, port))).await {
                Err(_) => {
                    return Err(SingleProbeOutcome {
                        ok: false,
                        status_code: None,
                        latency_ms: elapsed_ms(started),
                        detail: format!("DNS lookup timed out after {}ms", timeout.as_millis()),
                        outbound_ip: None,
                    });
                }
                Ok(Err(err)) => {
                    return Err(SingleProbeOutcome {
                        ok: false,
                        status_code: None,
                        latency_ms: elapsed_ms(started),
                        detail: format!("DNS lookup failed: {err}"),
                        outbound_ip: None,
                    });
                }
                Ok(Ok(addrs)) => addrs.collect(),
            }
        }
        None => {
            return Err(SingleProbeOutcome {
                ok: false,
                status_code: None,
                latency_ms: elapsed_ms(started),
                detail: "missing host".to_string(),
                outbound_ip: None,
            });
        }
    };

    if resolved.is_empty() {
        return Err(SingleProbeOutcome {
            ok: false,
            status_code: None,
            latency_ms: elapsed_ms(started),
            detail: "DNS resolved no addresses".to_string(),
            outbound_ip: None,
        });
    }

    let mut validated_addrs = Vec::new();
    let mut first_allowed_ip: Option<IpAddr> = None;
    let mut first_lookup_err: Option<String> = None;
    for addr in resolved {
        match lookup_outbound_source_ip(addr) {
            Ok(src_ip) => {
                if let Err(reason) = check_local_ip_allowed_for_non_vpn(src_ip, interfaces) {
                    return Err(SingleProbeOutcome {
                        ok: false,
                        status_code: None,
                        latency_ms: elapsed_ms(started),
                        detail: reason,
                        outbound_ip: Some(src_ip),
                    });
                }
                if first_allowed_ip.is_none() {
                    first_allowed_ip = Some(src_ip);
                }
                validated_addrs.push(addr);
            }
            Err(err) => {
                if first_lookup_err.is_none() {
                    first_lookup_err = Some(err.to_string());
                }
            }
        }
    }

    match first_allowed_ip {
        Some(ip) if !validated_addrs.is_empty() => Ok((validated_addrs, ip)),
        _ => Err(SingleProbeOutcome {
            ok: false,
            status_code: None,
            latency_ms: elapsed_ms(started),
            detail: first_lookup_err.unwrap_or_else(|| "vpn_excluded_route".to_string()),
            outbound_ip: None,
        }),
    }
}

async fn run_single_probe_outcome(
    target: &str,
    timeout: Duration,
    allowed_non_vpn_interfaces: Option<&[LocalNetInterface]>,
) -> SingleProbeOutcome {
    let started = Instant::now();
    let elapsed_ms = |t: Instant| u64::try_from(t.elapsed().as_millis()).unwrap_or(u64::MAX);

    let Ok(parsed) = Url::parse(target) else {
        return SingleProbeOutcome {
            ok: false,
            status_code: None,
            latency_ms: elapsed_ms(started),
            detail: "invalid probe URL".to_string(),
            outbound_ip: None,
        };
    };

    match parsed.scheme() {
        "tcp" => {
            let Some(host) = parsed.host_str() else {
                return SingleProbeOutcome {
                    ok: false,
                    status_code: None,
                    latency_ms: elapsed_ms(started),
                    detail: "missing host".to_string(),
                    outbound_ip: None,
                };
            };
            let Some(port) = parsed.port().filter(|p| *p > 0) else {
                return SingleProbeOutcome {
                    ok: false,
                    status_code: None,
                    latency_ms: elapsed_ms(started),
                    detail: "missing port".to_string(),
                    outbound_ip: None,
                };
            };

            let connect_res = if let Some(interfaces) = allowed_non_vpn_interfaces {
                let validated_addrs = match resolve_and_validate_non_vpn_addrs(
                    &parsed,
                    port,
                    timeout,
                    interfaces,
                    started,
                )
                .await
                {
                    Ok((addrs, _)) => addrs,
                    Err(outcome) => return outcome,
                };
                let remaining = timeout.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    return SingleProbeOutcome {
                        ok: false,
                        status_code: None,
                        latency_ms: elapsed_ms(started),
                        detail: format!("timed out after {}ms", timeout.as_millis()),
                        outbound_ip: None,
                    };
                }
                tokio::time::timeout(
                    remaining,
                    tokio::net::TcpStream::connect(validated_addrs.as_slice()),
                )
                .await
            } else {
                match parsed.host() {
                    Some(url::Host::Ipv4(v4)) => {
                        tokio::time::timeout(
                            timeout,
                            tokio::net::TcpStream::connect(SocketAddr::new(IpAddr::V4(v4), port)),
                        )
                        .await
                    }
                    Some(url::Host::Ipv6(v6)) => {
                        tokio::time::timeout(
                            timeout,
                            tokio::net::TcpStream::connect(SocketAddr::new(IpAddr::V6(v6), port)),
                        )
                        .await
                    }
                    _ => {
                        tokio::time::timeout(timeout, tokio::net::TcpStream::connect((host, port)))
                            .await
                    }
                }
            };

            match connect_res {
                Err(_) => SingleProbeOutcome {
                    ok: false,
                    status_code: None,
                    latency_ms: elapsed_ms(started),
                    detail: format!("timed out after {}ms", timeout.as_millis()),
                    outbound_ip: None,
                },
                Ok(Err(err)) => SingleProbeOutcome {
                    ok: false,
                    status_code: None,
                    latency_ms: elapsed_ms(started),
                    detail: err.to_string(),
                    outbound_ip: None,
                },
                Ok(Ok(stream)) => {
                    let outbound_ip = match stream.local_addr() {
                        Ok(local) => Some(local.ip()),
                        Err(err) => {
                            if allowed_non_vpn_interfaces.is_some() {
                                return SingleProbeOutcome {
                                    ok: false,
                                    status_code: None,
                                    latency_ms: elapsed_ms(started),
                                    detail: format!("failed to inspect local socket addr: {err}"),
                                    outbound_ip: None,
                                };
                            }
                            None
                        }
                    };
                    if let (Some(interfaces), Some(ip)) = (allowed_non_vpn_interfaces, outbound_ip)
                        && let Err(reason) = check_local_ip_allowed_for_non_vpn(ip, interfaces)
                    {
                        return SingleProbeOutcome {
                            ok: false,
                            status_code: None,
                            latency_ms: elapsed_ms(started),
                            detail: reason,
                            outbound_ip: Some(ip),
                        };
                    }
                    SingleProbeOutcome {
                        ok: true,
                        status_code: None,
                        latency_ms: elapsed_ms(started),
                        detail: "tcp connected".to_string(),
                        outbound_ip,
                    }
                }
            }
        }
        "http" | "https" => {
            if parsed.host_str().is_none() {
                return SingleProbeOutcome {
                    ok: false,
                    status_code: None,
                    latency_ms: elapsed_ms(started),
                    detail: "missing host".to_string(),
                    outbound_ip: None,
                };
            }
            let Some(port) = parsed.port_or_known_default() else {
                return SingleProbeOutcome {
                    ok: false,
                    status_code: None,
                    latency_ms: elapsed_ms(started),
                    detail: "invalid port".to_string(),
                    outbound_ip: None,
                };
            };

            let mut resolved_outbound_ip: Option<IpAddr> = None;
            let mut pinned_addrs: Option<Vec<SocketAddr>> = None;
            if let Some(interfaces) = allowed_non_vpn_interfaces {
                match resolve_and_validate_non_vpn_addrs(
                    &parsed,
                    port,
                    timeout,
                    interfaces,
                    started,
                )
                .await
                {
                    Ok((addrs, src_ip)) => {
                        resolved_outbound_ip = Some(src_ip);
                        pinned_addrs = Some(addrs);
                    }
                    Err(outcome) => return outcome,
                }
            }

            let client = if let (Some(url::Host::Domain(domain)), Some(addrs)) =
                (parsed.host(), pinned_addrs.as_deref())
            {
                crate::ensure_tls_provider();
                match reqwest::Client::builder()
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .resolve_to_addrs(domain, addrs)
                    .build()
                {
                    Ok(c) => c,
                    Err(err) => {
                        return SingleProbeOutcome {
                            ok: false,
                            status_code: None,
                            latency_ms: elapsed_ms(started),
                            detail: format!("failed to construct pinned HTTP probe client: {err}"),
                            outbound_ip: resolved_outbound_ip,
                        };
                    }
                }
            } else {
                crate::registry::ts_http::shared_no_proxy_http_client()
            };

            let remaining = timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return SingleProbeOutcome {
                    ok: false,
                    status_code: None,
                    latency_ms: elapsed_ms(started),
                    detail: format!("timed out after {}ms", timeout.as_millis()),
                    outbound_ip: resolved_outbound_ip,
                };
            }

            match client.get(target).timeout(remaining).send().await {
                Ok(resp) => {
                    let code = resp.status().as_u16();
                    let ok = code < 500;
                    SingleProbeOutcome {
                        ok,
                        status_code: Some(code),
                        latency_ms: elapsed_ms(started),
                        detail: if ok {
                            format!("HTTP {code}")
                        } else {
                            format!("HTTP server error {code}")
                        },
                        outbound_ip: resolved_outbound_ip,
                    }
                }
                Err(err) => SingleProbeOutcome {
                    ok: false,
                    status_code: None,
                    latency_ms: elapsed_ms(started),
                    detail: err.to_string(),
                    outbound_ip: resolved_outbound_ip,
                },
            }
        }
        other => SingleProbeOutcome {
            ok: false,
            status_code: None,
            latency_ms: elapsed_ms(started),
            detail: format!("unsupported scheme `{other}`"),
            outbound_ip: None,
        },
    }
}

/// Evaluates whether a network profile matches the provided local interfaces and intranet probes
/// using the injected `NetworkProbePort` seam.
///
/// Rules:
/// - Within `cidrs`: OR (any active candidate interface inside any configured CIDR matches).
/// - Within `probes`: OR (any reachable probe matches).
/// - Between `cidrs` and `probes` when both are non-empty: AND (`cidrs` is checked first in memory;
///   when it fails, evaluation returns `cidr_mismatch` immediately without issuing network probes).
pub async fn evaluate_network_profile_with_probe(
    entry: &NetworkProfileEntry,
    interfaces: &[LocalNetInterface],
    timeout: Duration,
    probe: &dyn NetworkProbePort,
) -> NetworkProfileTestResult {
    let started = Instant::now();
    let norm = normalize_network_profile(entry);
    let elapsed_ms = || u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

    if norm.cidrs.is_empty() && norm.probes.is_empty() {
        return NetworkProfileTestResult {
            matched: false,
            reason: "empty_profile".to_string(),
            matched_cidr: None,
            matched_interface: None,
            matched_ip: None,
            probe_results: Vec::new(),
            duration_ms: elapsed_ms(),
        };
    }

    let candidate_interfaces: Vec<&LocalNetInterface> = interfaces
        .iter()
        .filter(|iface| !norm.exclude_vpn || !iface.is_vpn)
        .collect();

    let mut matched_cidr: Option<String> = None;
    let mut matched_interface: Option<String> = None;
    let mut matched_ip: Option<String> = None;

    if !norm.cidrs.is_empty() {
        'cidr_search: for raw_cidr in &norm.cidrs {
            let Ok(net) = IpNet::from_str(raw_cidr) else {
                continue;
            };
            for iface in &candidate_interfaces {
                if net.contains(&iface.ip) {
                    matched_cidr = Some(raw_cidr.clone());
                    matched_interface = Some(iface.name.clone());
                    matched_ip = Some(iface.ip.to_string());
                    break 'cidr_search;
                }
            }
        }

        if matched_cidr.is_none() {
            return NetworkProfileTestResult {
                matched: false,
                reason: "cidr_mismatch".to_string(),
                matched_cidr: None,
                matched_interface: None,
                matched_ip: None,
                probe_results: Vec::new(),
                duration_ms: elapsed_ms(),
            };
        }
    }

    if norm.probes.is_empty() {
        return NetworkProfileTestResult {
            matched: true,
            reason: "cidr_matched".to_string(),
            matched_cidr,
            matched_interface,
            matched_ip,
            probe_results: Vec::new(),
            duration_ms: elapsed_ms(),
        };
    }

    let mut probe_results = Vec::with_capacity(norm.probes.len());
    let mut any_probe_ok = false;
    let non_vpn_hint = norm.exclude_vpn.then_some(interfaces);
    for target in &norm.probes {
        let mut outcome = probe.probe_target(target, timeout, non_vpn_hint).await;
        if norm.exclude_vpn && outcome.ok {
            match outcome.outbound_ip {
                None => {
                    outcome.ok = false;
                    outcome.status_code = None;
                    outcome.detail =
                        "vpn_excluded_route: outbound source IP unknown while exclude_vpn=true"
                            .to_string();
                }
                Some(local_ip) => {
                    if let Err(reason) = check_local_ip_allowed_for_non_vpn(local_ip, interfaces) {
                        outcome.ok = false;
                        outcome.status_code = None;
                        outcome.detail = reason;
                    }
                }
            }
        }
        let ok = outcome.ok;
        probe_results.push(ProbeCheckDetail {
            target: target.to_string(),
            ok: outcome.ok,
            status_code: outcome.status_code,
            latency_ms: outcome.latency_ms,
            detail: outcome.detail,
        });
        if ok {
            any_probe_ok = true;
            break;
        }
    }

    let reason = if any_probe_ok {
        if matched_cidr.is_some() {
            "cidr_and_probe_matched".to_string()
        } else {
            "probe_matched".to_string()
        }
    } else {
        "probe_failed".to_string()
    };

    NetworkProfileTestResult {
        matched: any_probe_ok,
        reason,
        matched_cidr,
        matched_interface,
        matched_ip,
        probe_results,
        duration_ms: elapsed_ms(),
    }
}

/// Evaluates whether a network profile matches the provided local interfaces and intranet probes
/// using `SystemNetworkProbe`.
pub async fn evaluate_network_profile(
    entry: &NetworkProfileEntry,
    interfaces: &[LocalNetInterface],
    timeout: Duration,
) -> NetworkProfileTestResult {
    evaluate_network_profile_with_probe(entry, interfaces, timeout, &SystemNetworkProbe).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn network_name_validation_accepts_expected_identifiers() {
        assert!(is_valid_network_name("office"));
        assert!(is_valid_network_name("hq-corp_01"));
        assert!(is_valid_network_name("1lab"));
        assert!(!is_valid_network_name(""));
        assert!(!is_valid_network_name("-office"));
        assert!(!is_valid_network_name("_office"));
        assert!(!is_valid_network_name("Office"));
        assert!(!is_valid_network_name("office net"));
    }

    #[test]
    fn vpn_interface_name_detection_covers_common_tunnels() {
        assert!(is_vpn_interface_name("utun3"));
        assert!(is_vpn_interface_name("tun0"));
        assert!(is_vpn_interface_name("wg0"));
        assert!(is_vpn_interface_name("tailscale0"));
        assert!(is_vpn_interface_name("Corp VPN Tunnel"));
        assert!(!is_vpn_interface_name("en0"));
        assert!(!is_vpn_interface_name("eth0"));
        assert!(!is_vpn_interface_name("Wi-Fi"));
    }

    #[test]
    fn validate_and_yaml_roundtrip() {
        let yaml = r#"
networks:
  office:
    label: "Office LAN"
    cidrs:
      - "10.20.0.0/16"
    probes:
      - "https://git.internal.example.com"
      - "tcp://10.20.1.10:443"
    exclude_vpn: true
"#;
        let parsed = parse_networks_yaml(yaml, "networks.yaml").expect("parse networks");
        let office = parsed.networks.get("office").expect("office profile");
        assert_eq!(office.label.as_deref(), Some("Office LAN"));
        assert_eq!(office.cidrs, vec!["10.20.0.0/16".to_string()]);
        assert!(office.exclude_vpn);

        let serialized = serialize_networks_yaml(&parsed).expect("serialize networks");
        let reparsed = parse_networks_yaml(&serialized, "roundtrip").expect("reparse");
        assert_eq!(parsed, reparsed);

        let dir = tempfile::tempdir().expect("tempdir");
        save_networks_file(dir.path(), &parsed).expect("save networks");
        let (loaded, exists) = load_networks_file(dir.path()).expect("load networks");
        assert!(exists);
        assert_eq!(loaded, parsed);
    }

    #[test]
    fn validate_rejects_empty_bad_cidr_or_bad_probe() {
        let empty = NetworkProfileEntry::default();
        assert!(validate_network_profile("office", &empty).is_err());

        let bad_cidr = NetworkProfileEntry {
            cidrs: vec!["not-a-cidr".to_string()],
            ..Default::default()
        };
        assert!(validate_network_profile("office", &bad_cidr).is_err());

        let bad_tcp_no_port = NetworkProfileEntry {
            probes: vec!["tcp://10.20.1.10".to_string()],
            ..Default::default()
        };
        assert!(validate_network_profile("office", &bad_tcp_no_port).is_err());

        let bad_scheme = NetworkProfileEntry {
            probes: vec!["ftp://10.20.1.10/file".to_string()],
            ..Default::default()
        };
        assert!(validate_network_profile("office", &bad_scheme).is_err());
    }

    #[tokio::test]
    async fn cidr_mismatch_short_circuits_without_probing_and_exclude_vpn_filters_tunnel() {
        // Bind a local listener to ensure any probe attempt would have succeeded if called.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
        let port = listener.local_addr().expect("addr").port();
        let entry = NetworkProfileEntry {
            cidrs: vec!["10.20.0.0/16".to_string()],
            probes: vec![format!("tcp://127.0.0.1:{port}")],
            exclude_vpn: false,
            ..Default::default()
        };

        let home_ifaces = vec![LocalNetInterface {
            name: "en0".to_string(),
            ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 25)),
            is_vpn: false,
        }];
        let res = evaluate_network_profile(&entry, &home_ifaces, Duration::from_millis(500)).await;
        assert!(!res.matched);
        assert_eq!(res.reason, "cidr_mismatch");
        assert!(
            res.probe_results.is_empty(),
            "probe must not execute when CIDR misses"
        );

        // With matching VPN interface and exclude_vpn = false -> passes CIDR and TCP probe.
        let vpn_ifaces = vec![LocalNetInterface {
            name: "utun3".to_string(),
            ip: IpAddr::V4(Ipv4Addr::new(10, 20, 4, 8)),
            is_vpn: true,
        }];
        let res_vpn = evaluate_network_profile(&entry, &vpn_ifaces, Duration::from_millis(500)).await;
        assert!(res_vpn.matched);
        assert_eq!(res_vpn.reason, "cidr_and_probe_matched");
        assert_eq!(res_vpn.matched_interface.as_deref(), Some("utun3"));

        // With exclude_vpn = true -> VPN interface CIDR match is ignored.
        let mut strict_entry = entry;
        strict_entry.exclude_vpn = true;
        let res_strict =
            evaluate_network_profile(&strict_entry, &vpn_ifaces, Duration::from_millis(500)).await;
        assert!(!res_strict.matched);
        assert_eq!(res_strict.reason, "cidr_mismatch");
    }

    fn spawn_once_http_server(status_line: &str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind http test server");
        let port = listener.local_addr().expect("local addr").port();
        let response = format!(
            "HTTP/1.1 {status_line}\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
        );
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        port
    }

    #[tokio::test]
    async fn http_probe_accepts_2xx_and_401_and_rejects_502() {
        let port_401 = spawn_once_http_server("401 Unauthorized");
        let port_502 = spawn_once_http_server("502 Bad Gateway");

        let ok_profile = NetworkProfileEntry {
            probes: vec![format!("http://127.0.0.1:{port_401}/api")],
            ..Default::default()
        };
        let res_ok =
            evaluate_network_profile(&ok_profile, &[], Duration::from_millis(1_000)).await;
        assert!(res_ok.matched, "401 from intranet gateway proves reachability");
        assert_eq!(res_ok.probe_results[0].status_code, Some(401));

        let bad_profile = NetworkProfileEntry {
            probes: vec![format!("http://127.0.0.1:{port_502}/api")],
            ..Default::default()
        };
        let res_bad =
            evaluate_network_profile(&bad_profile, &[], Duration::from_millis(1_000)).await;
        assert!(!res_bad.matched);
        assert_eq!(res_bad.probe_results[0].status_code, Some(502));
    }

    #[test]
    fn lan_advertiser_filters_bridges_loopback_link_local_and_honors_vpn_and_cgnat() {
        let ifaces = vec![
            LocalNetInterface {
                name: "lo0".to_string(),
                ip: IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
                is_vpn: false,
            },
            LocalNetInterface {
                name: "en1".to_string(),
                ip: IpAddr::V4(Ipv4Addr::new(169, 254, 12, 34)),
                is_vpn: false,
            },
            LocalNetInterface {
                name: "docker0".to_string(),
                ip: IpAddr::V4(Ipv4Addr::new(172, 17, 0, 1)),
                is_vpn: false,
            },
            LocalNetInterface {
                name: "br-abc".to_string(),
                ip: IpAddr::V4(Ipv4Addr::new(172, 24, 0, 1)),
                is_vpn: false,
            },
            LocalNetInterface {
                name: "bridge100".to_string(),
                ip: IpAddr::V4(Ipv4Addr::new(192, 168, 64, 1)),
                is_vpn: false,
            },
            LocalNetInterface {
                name: "tailscale0".to_string(),
                ip: IpAddr::V4(Ipv4Addr::new(100, 64, 12, 5)),
                is_vpn: true,
            },
            LocalNetInterface {
                name: "wg0".to_string(),
                ip: IpAddr::V4(Ipv4Addr::new(10, 20, 0, 9)),
                is_vpn: true,
            },
            LocalNetInterface {
                name: "en0".to_string(),
                ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42)),
                is_vpn: false,
            },
            LocalNetInterface {
                name: "en0".to_string(),
                ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42)),
                is_vpn: false,
            },
        ];

        // With exclude_vpn_lan = true: RFC1918 en0 first, CGNAT tailscale0 second; wg0 & bridges excluded.
        let strict = discover_advertisable_lan_urls_from_interfaces(&ifaces, 17892, true);
        assert_eq!(
            strict,
            vec![
                "http://192.168.1.42:17892/a2a".to_string(),
                "http://100.64.12.5:17892/a2a".to_string(),
            ]
        );

        // With exclude_vpn_lan = false: wg0 (10.20.0.9) is also included in RFC1918 tier.
        let permissive = discover_advertisable_lan_urls_from_interfaces(&ifaces, 17892, false);
        assert_eq!(
            permissive,
            vec![
                "http://10.20.0.9:17892/a2a".to_string(),
                "http://192.168.1.42:17892/a2a".to_string(),
                "http://100.64.12.5:17892/a2a".to_string(),
            ]
        );

        assert!(!is_lan_url_allowed_for_egress("http://192.168.1.42:17892/a2a", false));
        assert!(is_lan_url_allowed_for_egress("http://100.64.12.5:17892/a2a", false));
        assert!(is_lan_url_allowed_for_egress("http://192.168.1.42:17892/a2a", true));
    }
}
