use std::collections::{BTreeMap, HashMap};
use std::fmt::{self, Write as _};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use chrono::{SecondsFormat, Utc};
use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::store::turso::TursoStore;

pub const IDENTITY_DIR_NAME: &str = "identity";
pub const PRIVATE_KEY_FILE_NAME: &str = "ed25519.key";
pub const IDENTITY_META_FILE_NAME: &str = "identity.json";
pub const PKI_DIRECTORY_REL_PATH: &str = "cache/pki_directory.json";

pub const MAX_JWT_CLOCK_SKEW_SECS: i64 = 10;
pub const MAX_JWT_LIFETIME_SECS: i64 = 60;
pub const DEFAULT_JWT_TTL_SECS: i64 = 30;
pub const LIVE_JTI_CACHE_TTL_SECS: i64 = 90;
pub const MAX_REPLAY_JTI_CACHE_ENTRIES: usize = 16_384;
pub const DEFAULT_OFFLINE_TASK_TTL_SECS: i64 = 86_400;
pub const MAX_JTI_LEN: usize = 128;
pub const MAX_PROBE_NONCE_LEN: usize = 128;
pub const PROBE_CHALLENGE_PREFIX: &str = "marklet-a2a-probe:v1";

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// RFC 8410 Ed25519 PKCS#8 PrivateKeyInfo DER prefix (16 bytes) preceding the 32-byte seed.
const PKCS8_ED25519_PREFIX: [u8; 16] = [
    0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
    0x20,
];

/// Persisted node identity metadata (`<marklet_home>/identity/identity.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityMetadata {
    pub agent_id: String,
    pub public_key: String,
    pub created_at: String,
}

/// Loaded node Ed25519 cryptographic identity.
#[derive(Clone)]
pub struct NodeIdentity {
    pub metadata: IdentityMetadata,
    signing_key: SigningKey,
}

impl fmt::Debug for NodeIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeIdentity")
            .field("metadata", &self.metadata)
            .field("signing_key", &"[REDACTED]")
            .finish()
    }
}

impl NodeIdentity {
    pub fn agent_id(&self) -> &str {
        &self.metadata.agent_id
    }

    pub fn public_key_b64(&self) -> &str {
        &self.metadata.public_key
    }

    pub fn created_at(&self) -> &str {
        &self.metadata.created_at
    }

    pub fn verifying_key(&self) -> VerifyingKey {
        self.signing_key.verifying_key()
    }

    pub fn public_key_bytes(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }

    pub fn fingerprint(&self) -> String {
        public_key_fingerprint_bytes(&self.public_key_bytes())
    }

    pub fn sign_bytes(&self, message: &[u8]) -> [u8; 64] {
        self.signing_key.sign(message).to_bytes()
    }
}

/// Returns `<marklet_home>/identity`.
pub fn identity_dir(marklet_home: &Path) -> PathBuf {
    marklet_home.join(IDENTITY_DIR_NAME)
}

/// Returns `<marklet_home>/identity/ed25519.key`.
pub fn identity_key_path(marklet_home: &Path) -> PathBuf {
    identity_dir(marklet_home).join(PRIVATE_KEY_FILE_NAME)
}

/// Returns `<marklet_home>/identity/identity.json`.
pub fn identity_meta_path(marklet_home: &Path) -> PathBuf {
    identity_dir(marklet_home).join(IDENTITY_META_FILE_NAME)
}

/// Returns `<marklet_home>/cache/pki_directory.json`.
pub fn pki_directory_path(marklet_home: &Path) -> PathBuf {
    marklet_home.join("cache").join("pki_directory.json")
}

/// Computes lowercase hex SHA-256 over exact raw bytes (empty slice -> `e3b0c442...`).
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex_encode_lower(&digest)
}

fn hex_encode_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn hex_decode(raw: &str) -> Result<Vec<u8>, String> {
    let trimmed = raw.trim();
    if trimmed.len() % 2 != 0 {
        return Err("odd hex string length".to_string());
    }
    let mut out = Vec::with_capacity(trimmed.len() / 2);
    let bytes = trimmed.as_bytes();
    for pair in bytes.chunks_exact(2) {
        let s = std::str::from_utf8(pair).map_err(|e| e.to_string())?;
        let val = u8::from_str_radix(s, 16).map_err(|_| format!("invalid hex byte `{s}`"))?;
        out.push(val);
    }
    Ok(out)
}

/// Computes a canonical `SHA256:<base64>` fingerprint from raw 32-byte Ed25519 public key bytes.
pub fn public_key_fingerprint_bytes(pubkey: &[u8; 32]) -> String {
    let digest = Sha256::digest(pubkey);
    format!("SHA256:{}", STANDARD_NO_PAD.encode(digest))
}

/// Computes a canonical `SHA256:<base64>` fingerprint from a Base64-encoded Ed25519 public key.
pub fn public_key_fingerprint(public_key_b64: &str) -> Result<String, String> {
    let vk = parse_ed25519_public_key(public_key_b64)?;
    Ok(public_key_fingerprint_bytes(&vk.to_bytes()))
}

/// Decodes a Base64-encoded 32-byte raw Ed25519 public key.
pub fn parse_ed25519_public_key(public_key_b64: &str) -> Result<VerifyingKey, String> {
    let trimmed = public_key_b64.trim();
    if trimmed.is_empty() {
        return Err("public_key cannot be empty".to_string());
    }
    let decoded = STANDARD
        .decode(trimmed)
        .or_else(|_| STANDARD_NO_PAD.decode(trimmed))
        .map_err(|e| format!("invalid base64 public_key: {e}"))?;
    let arr: [u8; 32] = decoded
        .try_into()
        .map_err(|v: Vec<u8>| format!("expected 32-byte Ed25519 public key, got {} bytes", v.len()))?;
    VerifyingKey::from_bytes(&arr).map_err(|e| format!("invalid Ed25519 public key: {e}"))
}

/// Validates a node `agent_id`, forbidding `local` / `user:local` / wildcards / unsafe path chars.
pub fn validate_agent_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("agent_id cannot be empty".to_string());
    }
    if trimmed.len() > 128 {
        return Err("agent_id cannot exceed 128 characters".to_string());
    }
    if is_forbidden_local_subject(trimmed) || trimmed == "*" {
        return Err(format!(
            "agent_id `{trimmed}` is forbidden: cannot be `local`, `user:local`, or `*`"
        ));
    }
    let bytes = trimmed.as_bytes();
    if !bytes[0].is_ascii_alphanumeric() {
        return Err(format!(
            "invalid agent_id `{trimmed}`: must start with an ASCII letter or digit"
        ));
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(format!(
            "invalid agent_id `{trimmed}`: allowed characters are `[A-Za-z0-9._-]`"
        ));
    }
    Ok(trimmed.to_string())
}

fn is_forbidden_local_subject(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.eq_ignore_ascii_case("local")
        || trimmed.eq_ignore_ascii_case("user:local")
        || trimmed.eq_ignore_ascii_case("system:local")
}

fn default_agent_id_for_key(vk: &VerifyingKey) -> String {
    let short_fp = &sha256_hex(&vk.to_bytes())[..8];
    let host_raw = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| system_hostname().unwrap_or_default());
    let mut sanitized = String::new();
    let mut prev_dash = false;
    for ch in host_raw.chars() {
        if sanitized.len() >= 24 {
            break;
        }
        if ch.is_ascii_alphanumeric() {
            sanitized.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !sanitized.is_empty() {
            sanitized.push('-');
            prev_dash = true;
        }
    }
    let host_part = sanitized.trim_matches('-');
    if host_part.is_empty() || host_part.eq_ignore_ascii_case("local") {
        format!("agent-{short_fp}")
    } else {
        format!("agent-{host_part}-{short_fp}")
    }
}

#[cfg(unix)]
fn system_hostname() -> Option<String> {
    let mut buf = [0u8; 256];
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if rc != 0 {
        return None;
    }
    let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let s = String::from_utf8_lossy(&buf[..nul]).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

#[cfg(not(unix))]
fn system_hostname() -> Option<String> {
    None
}

fn parse_ed25519_seed(raw: &[u8]) -> Result<[u8; 32], String> {
    if raw.len() == 32 {
        let mut arr = [0u8; 32];
        arr.copy_from_slice(raw);
        return Ok(arr);
    }
    let text = std::str::from_utf8(raw)
        .map_err(|_| "ed25519.key is neither 32 raw bytes nor valid UTF-8".to_string())?;
    let trimmed = text.trim();
    if trimmed.starts_with("-----BEGIN PRIVATE KEY-----") {
        let body: String = trimmed
            .lines()
            .filter(|l| !l.starts_with("-----"))
            .map(str::trim)
            .collect();
        let der = STANDARD
            .decode(body)
            .map_err(|e| format!("invalid PKCS#8 PEM in ed25519.key: {e}"))?;
        if der.len() == 48 && der.starts_with(&PKCS8_ED25519_PREFIX) {
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&der[16..48]);
            return Ok(arr);
        }
        return Err("unsupported PKCS#8 Ed25519 private key DER structure".to_string());
    }
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        let bytes = hex_decode(trimmed)?;
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| "expected 32-byte Ed25519 seed".to_string())?;
        return Ok(arr);
    }
    if let Ok(decoded) = STANDARD
        .decode(trimmed)
        .or_else(|_| STANDARD_NO_PAD.decode(trimmed))
    {
        if decoded.len() == 32 {
            let arr: [u8; 32] = decoded
                .try_into()
                .map_err(|_| "expected 32-byte Ed25519 seed".to_string())?;
            return Ok(arr);
        }
    }
    Err("unrecognized ed25519.key format (expected 32-byte seed as hex, raw 32 bytes, or PKCS#8 PEM)".to_string())
}

fn write_atomic_file(path: &Path, bytes: &[u8], secret_0600: bool) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("invalid target path `{}`", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("failed to create directory `{}`: {e}", parent.display()))?;
    #[cfg(unix)]
    if secret_0600 {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }

    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("tmp");
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}.{}", std::process::id(), seq));

    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    if secret_0600 {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(&tmp_path)
        .map_err(|e| format!("failed to create `{}`: {e}", tmp_path.display()))?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            format!("failed to write `{}`: {e}", tmp_path.display())
        })?;
    drop(file);

    fs::rename(&tmp_path, path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("failed to persist `{}`: {e}", path.display())
    })?;
    #[cfg(unix)]
    if secret_0600 {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("failed to set 0600 permissions on `{}`: {e}", path.display()))?;
    }
    Ok(())
}

/// Loads an existing node identity from `<marklet_home>/identity/`, returning `Ok(None)` if absent.
pub fn load_identity(marklet_home: &Path) -> Result<Option<NodeIdentity>, String> {
    let key_path = identity_key_path(marklet_home);
    let meta_path = identity_meta_path(marklet_home);
    let key_exists = key_path.exists();
    let meta_exists = meta_path.exists();

    if !key_exists && !meta_exists {
        return Ok(None);
    }
    if !key_exists || !meta_exists {
        return Err(format!(
            "incomplete node identity in `{}` (expected both `ed25519.key` and `identity.json`)",
            identity_dir(marklet_home).display()
        ));
    }

    let raw_key = fs::read(&key_path)
        .map_err(|e| format!("failed to read `{}`: {e}", key_path.display()))?;
    let seed = parse_ed25519_seed(&raw_key)?;
    let signing_key = SigningKey::from_bytes(&seed);
    let derived_vk = signing_key.verifying_key();

    let raw_meta = fs::read_to_string(&meta_path)
        .map_err(|e| format!("failed to read `{}`: {e}", meta_path.display()))?;
    let mut metadata: IdentityMetadata = serde_json::from_str(&raw_meta)
        .map_err(|e| format!("invalid JSON in `{}`: {e}", meta_path.display()))?;
    metadata.agent_id = validate_agent_id(&metadata.agent_id)?;

    let recorded_vk = parse_ed25519_public_key(&metadata.public_key)?;
    if recorded_vk.to_bytes() != derived_vk.to_bytes() {
        return Err(format!(
            "node identity mismatch: `{}` public_key does not match `{}`",
            meta_path.display(),
            key_path.display()
        ));
    }
    metadata.public_key = STANDARD.encode(derived_vk.to_bytes());

    Ok(Some(NodeIdentity {
        metadata,
        signing_key,
    }))
}

fn generate_and_persist_identity(
    marklet_home: &Path,
    agent_id: Option<&str>,
) -> Result<NodeIdentity, String> {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| format!("failed to generate Ed25519 seed: {e}"))?;
    let signing_key = SigningKey::from_bytes(&seed);
    let vk = signing_key.verifying_key();

    let resolved_agent_id = match agent_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(explicit) => validate_agent_id(explicit)?,
        None => default_agent_id_for_key(&vk),
    };
    let metadata = IdentityMetadata {
        agent_id: resolved_agent_id,
        public_key: STANDARD.encode(vk.to_bytes()),
        created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
    };

    let key_hex = hex_encode_lower(&seed);
    let meta_json = serde_json::to_string_pretty(&metadata)
        .map_err(|e| format!("failed to serialize identity.json: {e}"))?;

    write_atomic_file(&identity_key_path(marklet_home), key_hex.as_bytes(), true)?;
    write_atomic_file(
        &identity_meta_path(marklet_home),
        format!("{meta_json}\n").as_bytes(),
        false,
    )?;

    Ok(NodeIdentity {
        metadata,
        signing_key,
    })
}

/// Loads the existing node identity or initializes a fresh Ed25519 keypair on first run.
pub fn load_or_init_identity(
    marklet_home: &Path,
    preferred_agent_id: Option<&str>,
) -> Result<NodeIdentity, String> {
    if let Some(existing) = load_identity(marklet_home)? {
        return Ok(existing);
    }
    generate_and_persist_identity(marklet_home, preferred_agent_id)
}

/// Initializes a new node identity, or rotates it when `force` is true.
pub fn init_or_rotate_identity(
    marklet_home: &Path,
    agent_id: Option<&str>,
    force: bool,
) -> Result<NodeIdentity, String> {
    let key_exists = identity_key_path(marklet_home).exists();
    let meta_exists = identity_meta_path(marklet_home).exists();

    if (key_exists || meta_exists) && !force {
        return Err(format!(
            "node identity already exists in `{}` (pass `--force` to rotate)",
            identity_dir(marklet_home).display()
        ));
    }

    let explicit_or_existing = match agent_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => Some(validate_agent_id(id)?),
        None if meta_exists => fs::read_to_string(identity_meta_path(marklet_home))
            .ok()
            .and_then(|raw| serde_json::from_str::<IdentityMetadata>(&raw).ok())
            .and_then(|meta| validate_agent_id(&meta.agent_id).ok()),
        None => None,
    };

    generate_and_persist_identity(marklet_home, explicit_or_existing.as_deref())
}

/// Key status in the local PKI directory snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PkiKeyStatus {
    Active,
    Revoked,
}

/// Cached PKI entry for a peer node (`<marklet_home>/cache/pki_directory.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PkiAgentEntry {
    pub agent_id: String,
    pub public_key: String,
    pub status: PkiKeyStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lan_urls: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub egress_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<i64>,
}

/// Local snapshot of enrolled peer Ed25519 public keys and revocation tombstones.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PkiDirectorySnapshot {
    #[serde(default)]
    pub version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched_at: Option<String>,
    #[serde(default)]
    pub agents: BTreeMap<String, PkiAgentEntry>,
}

impl PkiDirectorySnapshot {
    pub fn upsert_entry(&mut self, mut entry: PkiAgentEntry) -> Result<(), String> {
        entry.agent_id = validate_agent_id(&entry.agent_id)?;
        if entry.status == PkiKeyStatus::Active {
            let vk = parse_ed25519_public_key(&entry.public_key)?;
            entry.public_key = STANDARD.encode(vk.to_bytes());
        } else if !entry.public_key.trim().is_empty() {
            let vk = parse_ed25519_public_key(&entry.public_key)?;
            entry.public_key = STANDARD.encode(vk.to_bytes());
        }
        let id = entry.agent_id.clone();
        self.agents.insert(id, entry);
        self.version = self.version.saturating_add(1);
        Ok(())
    }

    pub fn revoke_entry(&mut self, agent_id: &str, revoked_at_ms: Option<i64>) -> Result<bool, String> {
        let id = validate_agent_id(agent_id)?;
        let ts = revoked_at_ms.unwrap_or_else(|| Utc::now().timestamp_millis());
        let existed = if let Some(existing) = self.agents.get_mut(&id) {
            existing.status = PkiKeyStatus::Revoked;
            existing.lan_urls.clear();
            existing.revoked_at = Some(ts);
            existing.updated_at = Some(ts);
            true
        } else {
            self.agents.insert(
                id.clone(),
                PkiAgentEntry {
                    agent_id: id,
                    public_key: String::new(),
                    status: PkiKeyStatus::Revoked,
                    display_name: None,
                    lan_urls: Vec::new(),
                    egress_hash: None,
                    updated_at: Some(ts),
                    revoked_at: Some(ts),
                },
            );
            false
        };
        self.version = self.version.saturating_add(1);
        Ok(existed)
    }

    pub fn replace_entries(
        &mut self,
        entries: Vec<PkiAgentEntry>,
        fetched_at: Option<String>,
    ) -> Result<(), String> {
        let mut next = BTreeMap::new();
        for mut entry in entries {
            entry.agent_id = validate_agent_id(&entry.agent_id)?;
            if entry.status == PkiKeyStatus::Active || !entry.public_key.trim().is_empty() {
                let vk = parse_ed25519_public_key(&entry.public_key)?;
                entry.public_key = STANDARD.encode(vk.to_bytes());
            }
            next.insert(entry.agent_id.clone(), entry);
        }
        self.agents = next;
        self.fetched_at = fetched_at
            .or_else(|| Some(Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)));
        self.version = self.version.saturating_add(1);
        Ok(())
    }

    pub fn get_active_entry(&self, agent_id: &str) -> Option<&PkiAgentEntry> {
        let entry = self.agents.get(agent_id)?;
        if entry.status != PkiKeyStatus::Active {
            return None;
        }
        Some(entry)
    }

    pub fn get_active_public_key(&self, agent_id: &str) -> Option<VerifyingKey> {
        let entry = self.get_active_entry(agent_id)?;
        parse_ed25519_public_key(&entry.public_key).ok()
    }
}

/// Loads `<marklet_home>/cache/pki_directory.json`, returning empty default if missing.
pub fn load_pki_directory(marklet_home: &Path) -> Result<PkiDirectorySnapshot, String> {
    let path = pki_directory_path(marklet_home);
    match fs::read_to_string(&path) {
        Ok(raw) if raw.trim().is_empty() => Ok(PkiDirectorySnapshot::default()),
        Ok(raw) => serde_json::from_str::<PkiDirectorySnapshot>(&raw)
            .map_err(|e| format!("invalid JSON in `{}`: {e}", path.display())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Ok(PkiDirectorySnapshot::default())
        }
        Err(err) => Err(format!("failed to read `{}`: {err}", path.display())),
    }
}

/// Atomically writes `<marklet_home>/cache/pki_directory.json`.
pub fn save_pki_directory(
    marklet_home: &Path,
    dir: &PkiDirectorySnapshot,
) -> Result<(), String> {
    let path = pki_directory_path(marklet_home);
    let json = serde_json::to_string_pretty(dir)
        .map_err(|e| format!("failed to serialize PKI directory: {e}"))?;
    write_atomic_file(&path, format!("{json}\n").as_bytes(), false)
}

/// Upserts one agent entry into `<marklet_home>/cache/pki_directory.json` and returns the updated snapshot.
pub fn upsert_pki_entry(
    marklet_home: &Path,
    entry: PkiAgentEntry,
) -> Result<PkiDirectorySnapshot, String> {
    let mut dir = load_pki_directory(marklet_home)?;
    dir.upsert_entry(entry)?;
    dir.fetched_at = Some(Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true));
    save_pki_directory(marklet_home, &dir)?;
    Ok(dir)
}

/// Marks an agent revoked in `<marklet_home>/cache/pki_directory.json` and returns the updated snapshot.
pub fn revoke_pki_entry(
    marklet_home: &Path,
    agent_id: &str,
    revoked_at_ms: Option<i64>,
) -> Result<PkiDirectorySnapshot, String> {
    let mut dir = load_pki_directory(marklet_home)?;
    dir.revoke_entry(agent_id, revoked_at_ms)?;
    save_pki_directory(marklet_home, &dir)?;
    Ok(dir)
}

/// Replaces `<marklet_home>/cache/pki_directory.json` atomically with a synced PKI snapshot.
pub fn replace_pki_directory(
    marklet_home: &Path,
    entries: Vec<PkiAgentEntry>,
    fetched_at: Option<String>,
) -> Result<PkiDirectorySnapshot, String> {
    let mut dir = load_pki_directory(marklet_home)?;
    dir.replace_entries(entries, fetched_at)?;
    save_pki_directory(marklet_home, &dir)?;
    Ok(dir)
}

/// Looks up an active non-revoked Ed25519 public key in `dir`.
pub fn get_active_public_key(dir: &PkiDirectorySnapshot, agent_id: &str) -> Option<VerifyingKey> {
    dir.get_active_public_key(agent_id)
}

/// EdDSA request-bound JWT claims.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EdDsaJwtClaims {
    pub iss: String,
    pub aud: String,
    pub iat: i64,
    pub exp: i64,
    pub jti: String,
    pub body_sha256: String,
}

#[derive(Debug, Deserialize)]
struct JwtHeader {
    alg: String,
    #[serde(default)]
    typ: Option<String>,
    #[serde(default)]
    crit: Option<Vec<String>>,
}

/// Returns `true` when `<token>` has 3 dot-separated base64url segments whose JSON header declares `alg == "EdDSA"`.
pub fn is_eddsa_jwt_token(token: &str) -> bool {
    let trimmed = token.trim();
    let mut parts = trimmed.split('.');
    let (Some(hdr), Some(payload), Some(sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    if hdr.is_empty() || payload.is_empty() || sig.is_empty() {
        return false;
    }
    let Ok(hdr_bytes) = URL_SAFE_NO_PAD.decode(hdr) else {
        return false;
    };
    let Ok(parsed) = serde_json::from_slice::<JwtHeader>(&hdr_bytes) else {
        return false;
    };
    if parsed.alg != "EdDSA" {
        return false;
    }
    if let Some(typ) = parsed.typ.as_deref() {
        if !typ.eq_ignore_ascii_case("JWT") {
            return false;
        }
    }
    true
}

/// Signs a short-lived request-bound `EdDSA` JWT (`exp = iat + ttl_secs`) over `body_bytes`.
pub fn sign_eddsa_jwt(
    identity: &NodeIdentity,
    aud: &str,
    body_bytes: &[u8],
    now_secs: i64,
    ttl_secs: i64,
    jti: Option<&str>,
) -> Result<String, String> {
    sign_eddsa_jwt_with_iss(
        identity,
        identity.agent_id(),
        aud,
        body_bytes,
        now_secs,
        ttl_secs,
        jti,
    )
}

/// Signs a request-bound `EdDSA` JWT using an explicit `iss` (for `gateway.yaml` `agent_id` override).
pub fn sign_eddsa_jwt_with_iss(
    identity: &NodeIdentity,
    iss: &str,
    aud: &str,
    body_bytes: &[u8],
    now_secs: i64,
    ttl_secs: i64,
    jti: Option<&str>,
) -> Result<String, String> {
    let iss = validate_agent_id(iss)?;
    let aud_trimmed = aud.trim();
    if aud_trimmed.is_empty() {
        return Err("jwt `aud` cannot be empty".to_string());
    }
    if ttl_secs <= 0 || ttl_secs > MAX_JWT_LIFETIME_SECS {
        return Err(format!(
            "jwt `ttl_secs` ({ttl_secs}) must be in 1..={MAX_JWT_LIFETIME_SECS}"
        ));
    }
    let resolved_jti = match jti.map(str::trim).filter(|s| !s.is_empty()) {
        Some(val) => {
            if val.len() > MAX_JTI_LEN {
                return Err(format!("jwt `jti` cannot exceed {MAX_JTI_LEN} characters"));
            }
            val.to_string()
        }
        None => uuid::Uuid::new_v4().to_string(),
    };

    let claims = EdDsaJwtClaims {
        iss,
        aud: aud_trimmed.to_string(),
        iat: now_secs,
        exp: now_secs.saturating_add(ttl_secs),
        jti: resolved_jti,
        body_sha256: sha256_hex(body_bytes),
    };

    let hdr_b64 = URL_SAFE_NO_PAD.encode(r#"{"alg":"EdDSA","typ":"JWT"}"#);
    let payload_json = serde_json::to_vec(&claims)
        .map_err(|e| format!("failed to serialize JWT claims: {e}"))?;
    let payload_b64 = URL_SAFE_NO_PAD.encode(payload_json);
    let signing_input = format!("{hdr_b64}.{payload_b64}");
    let sig = identity.signing_key.sign(signing_input.as_bytes());
    let sig_b64 = URL_SAFE_NO_PAD.encode(sig.to_bytes());
    Ok(format!("{signing_input}.{sig_b64}"))
}

/// Signs a standard 30-second request-bound `EdDSA` JWT at the current UTC timestamp.
pub fn sign_request_eddsa_jwt(
    identity: &NodeIdentity,
    aud: &str,
    body_bytes: &[u8],
) -> Result<String, String> {
    sign_eddsa_jwt_with_iss(
        identity,
        identity.agent_id(),
        aud,
        body_bytes,
        Utc::now().timestamp(),
        DEFAULT_JWT_TTL_SECS,
        None,
    )
}

#[derive(Debug, Default)]
struct ReplayJtiCacheState {
    entries: HashMap<(String, String), i64>,
    last_sweep: Option<(Instant, i64)>,
}

/// Thread-safe in-memory `(iss, jti)` TTL replay cache (`90s` window for live requests).
#[derive(Debug, Default)]
pub struct ReplayJtiCache {
    seen: Mutex<ReplayJtiCacheState>,
}

impl ReplayJtiCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Rejects duplicate `(iss, jti)` within `ttl_secs` and records the new entry atomically.
    pub fn check_and_insert(
        &self,
        iss: &str,
        jti: &str,
        now_secs: i64,
        ttl_secs: i64,
    ) -> Result<(), String> {
        let mut guard = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        let key = (iss.to_string(), jti.to_string());
        if let Some(&exp) = guard.entries.get(&key)
            && exp > now_secs
        {
            return Err("replay_detected: duplicate jti".to_string());
        }
        let can_sweep = guard.last_sweep.is_none_or(|(at, prev_secs)| {
            at.elapsed() >= Duration::from_secs(1) || now_secs > prev_secs
        });
        if guard.entries.len() >= 1024 && can_sweep {
            guard.entries.retain(|_, exp| *exp > now_secs);
            guard.last_sweep = Some((Instant::now(), now_secs));
        }
        if !guard.entries.contains_key(&key)
            && guard.entries.len() >= MAX_REPLAY_JTI_CACHE_ENTRIES
        {
            return Err("replay_cache_full: active JTI replay cache limit reached".to_string());
        }
        guard.entries.insert(key, now_secs.saturating_add(ttl_secs));
        Ok(())
    }
}

fn parse_and_verify_eddsa_jwt_signature(
    token: &str,
    pki: &PkiDirectorySnapshot,
    expected_aud: &str,
    raw_body: &[u8],
) -> Result<EdDsaJwtClaims, String> {
    let trimmed = token.trim();
    let mut parts = trimmed.split('.');
    let (Some(hdr_b64), Some(payload_b64), Some(sig_b64), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("invalid_jwt: expected 3 dot-separated segments".to_string());
    };
    if hdr_b64.is_empty() || payload_b64.is_empty() || sig_b64.is_empty() {
        return Err("invalid_jwt: empty JWT segment".to_string());
    }

    let hdr_bytes = URL_SAFE_NO_PAD
        .decode(hdr_b64)
        .map_err(|e| format!("invalid_jwt: bad base64url header: {e}"))?;
    let hdr: JwtHeader = serde_json::from_slice(&hdr_bytes)
        .map_err(|e| format!("invalid_jwt: bad header JSON: {e}"))?;
    if hdr.alg != "EdDSA" {
        return Err(format!("invalid_jwt: unsupported alg `{}`", hdr.alg));
    }
    if let Some(typ) = hdr.typ.as_deref() {
        if !typ.eq_ignore_ascii_case("JWT") {
            return Err(format!("invalid_jwt: unsupported typ `{typ}`"));
        }
    }
    if hdr.crit.as_ref().is_some_and(|c| !c.is_empty()) {
        return Err("invalid_jwt: unsupported critical header extensions".to_string());
    }

    let payload_bytes = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|e| format!("invalid_jwt: bad base64url payload: {e}"))?;
    let claims: EdDsaJwtClaims = serde_json::from_slice(&payload_bytes)
        .map_err(|e| format!("invalid_jwt: bad claims JSON: {e}"))?;

    let iss_trimmed = claims.iss.trim();
    if iss_trimmed.is_empty() || is_forbidden_local_subject(iss_trimmed) {
        return Err("unauthorized: forbidden or empty jwt `iss`".to_string());
    }
    if iss_trimmed != claims.iss {
        return Err("invalid_jwt: `iss` must not have leading/trailing whitespace".to_string());
    }
    validate_agent_id(&claims.iss)?;

    if claims.aud == "probe" {
        return Err("unauthorized: jwt `aud` cannot be `probe`".to_string());
    }
    if claims.aud != expected_aud {
        return Err(format!(
            "unauthorized: jwt `aud` mismatch (expected `{expected_aud}`, got `{}`)",
            claims.aud
        ));
    }

    let jti_trimmed = claims.jti.trim();
    if jti_trimmed.is_empty() || claims.jti.len() > MAX_JTI_LEN {
        return Err("invalid_jwt: missing or oversized `jti`".to_string());
    }

    let lifetime = claims
        .exp
        .checked_sub(claims.iat)
        .ok_or_else(|| "invalid_jwt: exp/iat integer overflow".to_string())?;
    if !(0..=MAX_JWT_LIFETIME_SECS).contains(&lifetime) {
        return Err(format!(
            "invalid_jwt: lifetime `exp - iat` ({lifetime}s) exceeds {MAX_JWT_LIFETIME_SECS}s limit"
        ));
    }

    let expected_body_hash = sha256_hex(raw_body);
    if claims.body_sha256 != expected_body_hash {
        return Err("unauthorized: `body_sha256` mismatch".to_string());
    }

    let vk = pki
        .get_active_public_key(&claims.iss)
        .ok_or_else(|| format!("unauthorized: unknown or revoked agent `{}`", claims.iss))?;

    let sig_bytes = URL_SAFE_NO_PAD
        .decode(sig_b64)
        .map_err(|e| format!("invalid_jwt: bad base64url signature: {e}"))?;
    let sig_arr: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| "invalid_jwt: expected 64-byte Ed25519 signature".to_string())?;
    let sig = Signature::from_bytes(&sig_arr);
    let signing_input = format!("{hdr_b64}.{payload_b64}");
    vk.verify_strict(signing_input.as_bytes(), &sig)
        .map_err(|_| "unauthorized: invalid Ed25519 JWT signature".to_string())?;

    Ok(claims)
}

/// Verifies a live request-bound `EdDSA` JWT against `pki`, `expected_aud`, `raw_body`,
/// short-lived clock skew window, and the 90s `(iss, jti)` replay cache.
pub fn verify_live_eddsa_jwt(
    token: &str,
    pki: &PkiDirectorySnapshot,
    replay_cache: &ReplayJtiCache,
    expected_aud: &str,
    raw_body: &[u8],
    now_secs: i64,
) -> Result<EdDsaJwtClaims, String> {
    let claims = parse_and_verify_eddsa_jwt_signature(token, pki, expected_aud, raw_body)?;
    if now_secs > claims.exp.saturating_add(MAX_JWT_CLOCK_SKEW_SECS) {
        return Err("unauthorized: jwt expired".to_string());
    }
    if claims.iat > now_secs.saturating_add(MAX_JWT_CLOCK_SKEW_SECS) {
        return Err("unauthorized: jwt issued in the future".to_string());
    }
    replay_cache.check_and_insert(&claims.iss, &claims.jti, now_secs, LIVE_JTI_CACHE_TTL_SECS)?;
    Ok(claims)
}

/// Stage 2 zero-trust verification of an offline-queued `EdDSA` JWT upon WS flush.
pub fn verify_offline_eddsa_jwt(
    token: &str,
    pki: &PkiDirectorySnapshot,
    expected_aud: &str,
    raw_body: &[u8],
    enqueued_at_secs: i64,
    now_secs: i64,
    offline_task_ttl_secs: i64,
) -> Result<EdDsaJwtClaims, String> {
    let claims = parse_and_verify_eddsa_jwt_signature(token, pki, expected_aud, raw_body)?;
    if claims.iat > enqueued_at_secs.saturating_add(MAX_JWT_CLOCK_SKEW_SECS) {
        return Err("unauthorized: jwt iat after enqueued_at".to_string());
    }
    if enqueued_at_secs > claims.exp.saturating_add(MAX_JWT_CLOCK_SKEW_SECS) {
        return Err("unauthorized: jwt expired before Hub enqueue".to_string());
    }
    if claims.iat > now_secs.saturating_add(MAX_JWT_CLOCK_SKEW_SECS) {
        return Err("unauthorized: jwt iat in the future".to_string());
    }
    if now_secs.saturating_sub(claims.iat) > offline_task_ttl_secs {
        return Err("unauthorized: offline task exceeded offline_task_ttl".to_string());
    }
    Ok(claims)
}

/// Stage 2 verification paired with atomic `a2a_processed_jtis` deduplication in `TursoStore`.
/// Returns `Ok(Some(claims))` for a newly accepted offline task, or `Ok(None)` if duplicate `(iss, jti)`.
pub async fn verify_offline_eddsa_jwt_with_store(
    token: &str,
    pki: &PkiDirectorySnapshot,
    store: &TursoStore,
    expected_aud: &str,
    raw_body: &[u8],
    enqueued_at_secs: i64,
    now_secs: i64,
    offline_task_ttl_secs: i64,
) -> Result<Option<EdDsaJwtClaims>, String> {
    let claims = verify_offline_eddsa_jwt(
        token,
        pki,
        expected_aud,
        raw_body,
        enqueued_at_secs,
        now_secs,
        offline_task_ttl_secs,
    )?;
    let expires_at = claims
        .iat
        .saturating_add(offline_task_ttl_secs)
        .saturating_add(60);
    let inserted = store
        .try_record_a2a_jti(&claims.iss, &claims.jti, expires_at)
        .await?;
    if inserted {
        Ok(Some(claims))
    } else {
        Ok(None)
    }
}

/// Validates a `?challenge=<nonce>` value (`1..=128` printable ASCII characters).
pub fn validate_probe_nonce(nonce: &str) -> Result<&str, String> {
    if nonce.is_empty() || nonce.len() > MAX_PROBE_NONCE_LEN {
        return Err(format!(
            "invalid_challenge: nonce length must be 1..={MAX_PROBE_NONCE_LEN} ASCII chars"
        ));
    }
    if !nonce.is_ascii() || nonce.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(
            "invalid_challenge: nonce must contain printable ASCII characters only".to_string(),
        );
    }
    Ok(nonce)
}

/// Canonical UTF-8 challenge string signed during LAN direct probe verification.
pub fn probe_challenge_message(agent_id: &str, nonce: &str) -> String {
    format!("{PROBE_CHALLENGE_PREFIX}:{agent_id}:{nonce}")
}

/// Signs `"marklet-a2a-probe:v1:{agent_id}:{nonce}"` and returns Base64 Ed25519 signature.
pub fn sign_probe_challenge(identity: &NodeIdentity, nonce: &str) -> Result<String, String> {
    validate_probe_nonce(nonce)?;
    let msg = probe_challenge_message(identity.agent_id(), nonce);
    let sig = identity.sign_bytes(msg.as_bytes());
    Ok(STANDARD.encode(sig))
}

/// Verifies `X-Marklet-Probe-Signature` against the target node's Base64 Ed25519 public key.
pub fn verify_probe_challenge(
    public_key_b64: &str,
    agent_id: &str,
    nonce: &str,
    signature_b64: &str,
) -> Result<(), String> {
    validate_probe_nonce(nonce)?;
    let agent_id = validate_agent_id(agent_id)?;
    let vk = parse_ed25519_public_key(public_key_b64)?;
    let trimmed_sig = signature_b64.trim();
    if trimmed_sig.is_empty() {
        return Err("missing probe signature".to_string());
    }
    let sig_bytes = STANDARD
        .decode(trimmed_sig)
        .or_else(|_| STANDARD_NO_PAD.decode(trimmed_sig))
        .map_err(|e| format!("invalid base64 probe signature: {e}"))?;
    let sig_arr: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| "expected 64-byte Ed25519 probe signature".to_string())?;
    let sig = Signature::from_bytes(&sig_arr);
    let msg = probe_challenge_message(&agent_id, nonce);
    vk.verify_strict(msg.as_bytes(), &sig)
        .map_err(|_| "invalid Ed25519 probe signature".to_string())
}

mod authority;
pub use authority::{
    AuthoritySnapshot, IdentityAuthority, IdentityEvent, OfflineAuthOutcome, ResolvedNodeIdentity,
    VerifiedExternalActor,
};

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn identity_keygen_load_rotate_and_fingerprint() {
        let dir = TempDir::new().unwrap();
        let home = dir.path();

        assert!(load_identity(home).unwrap().is_none());

        let id1 = load_or_init_identity(home, Some("agent-alice")).unwrap();
        assert_eq!(id1.agent_id(), "agent-alice");
        assert_eq!(id1.public_key_bytes().len(), 32);
        assert_eq!(
            public_key_fingerprint(id1.public_key_b64()).unwrap(),
            id1.fingerprint()
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(identity_key_path(home))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Idempotent reload keeps the exact same keypair
        let id1_reloaded = load_or_init_identity(home, Some("ignored-id")).unwrap();
        assert_eq!(id1_reloaded.metadata, id1.metadata);
        assert_eq!(id1_reloaded.public_key_bytes(), id1.public_key_bytes());

        // init_or_rotate without --force fails
        assert!(init_or_rotate_identity(home, Some("agent-alice"), false).is_err());

        // init_or_rotate with --force preserves agent_id when omitted and rotates keypair
        let id2 = init_or_rotate_identity(home, None, true).unwrap();
        assert_eq!(id2.agent_id(), "agent-alice");
        assert_ne!(id2.public_key_b64(), id1.public_key_b64());

        // Raw 32-byte binary key file is also accepted when loading
        let raw_seed = [42u8; 32];
        let sk = SigningKey::from_bytes(&raw_seed);
        let meta = IdentityMetadata {
            agent_id: "raw-node".to_string(),
            public_key: STANDARD.encode(sk.verifying_key().to_bytes()),
            created_at: "2026-12-20T00:00:00Z".to_string(),
        };
        fs::write(identity_key_path(home), raw_seed).unwrap();
        fs::write(
            identity_meta_path(home),
            serde_json::to_string(&meta).unwrap(),
        )
        .unwrap();
        let raw_loaded = load_identity(home).unwrap().unwrap();
        assert_eq!(raw_loaded.agent_id(), "raw-node");
        assert_eq!(raw_loaded.public_key_b64(), meta.public_key);
    }

    #[test]
    fn jwt_live_and_offline_two_stage_verification_and_revocation() {
        let dir = TempDir::new().unwrap();
        let alice_home = dir.path().join("alice");
        let bob_home = dir.path().join("bob");
        let alice = load_or_init_identity(&alice_home, Some("agent-alice")).unwrap();
        let bob = load_or_init_identity(&bob_home, Some("agent-bob")).unwrap();

        upsert_pki_entry(
            &bob_home,
            PkiAgentEntry {
                agent_id: alice.agent_id().to_string(),
                public_key: alice.public_key_b64().to_string(),
                status: PkiKeyStatus::Active,
                display_name: Some("Alice".to_string()),
                lan_urls: vec!["http://192.168.1.10:17892/a2a".to_string()],
                egress_hash: None,
                updated_at: Some(1_700_000_000_000),
                revoked_at: None,
            },
        )
        .unwrap();

        let pki = load_pki_directory(&bob_home).unwrap();
        assert!(get_active_public_key(&pki, "agent-alice").is_some());

        let body = br#"{"jsonrpc":"2.0","id":1,"method":"SendMessage"}"#;
        let t0 = 1_700_000_000i64;
        let token = sign_eddsa_jwt(&alice, bob.agent_id(), body, t0, 30, Some("jti-1")).unwrap();
        assert!(is_eddsa_jwt_token(&token));
        assert!(!is_eddsa_jwt_token("static-bearer-token"));
        assert!(!is_eddsa_jwt_token("a.b.c"));

        let replay = ReplayJtiCache::new();
        // Valid live verification
        let claims = verify_live_eddsa_jwt(&token, &pki, &replay, bob.agent_id(), body, t0 + 5)
            .expect("live verify");
        assert_eq!(claims.iss, "agent-alice");

        // Duplicate jti rejected
        assert!(verify_live_eddsa_jwt(&token, &pki, &replay, bob.agent_id(), body, t0 + 6)
            .is_err());

        // Tampered body rejected
        let token2 = sign_eddsa_jwt(&alice, bob.agent_id(), body, t0, 30, Some("jti-2")).unwrap();
        assert!(
            verify_live_eddsa_jwt(&token2, &pki, &replay, bob.agent_id(), b"{}", t0 + 5).is_err()
        );
        // Wrong aud rejected
        assert!(
            verify_live_eddsa_jwt(&token2, &pki, &replay, "agent-charlie", body, t0 + 5).is_err()
        );
        // Expired live token (> exp + 10s) rejected
        assert!(
            verify_live_eddsa_jwt(&token2, &pki, &replay, bob.agent_id(), body, t0 + 45).is_err()
        );

        // Two-stage offline verification succeeds 2 hours later if enqueued before exp+10
        let enqueued_at = t0 + 15;
        let delivered_at = t0 + 7200;
        let offline_claims = verify_offline_eddsa_jwt(
            &token2,
            &pki,
            bob.agent_id(),
            body,
            enqueued_at,
            delivered_at,
            DEFAULT_OFFLINE_TASK_TTL_SECS,
        )
        .expect("offline stage 2");
        assert_eq!(offline_claims.jti, "jti-2");

        // Exceeding offline_task_ttl fails
        assert!(verify_offline_eddsa_jwt(
            &token2,
            &pki,
            bob.agent_id(),
            body,
            enqueued_at,
            t0 + DEFAULT_OFFLINE_TASK_TTL_SECS + 1,
            DEFAULT_OFFLINE_TASK_TTL_SECS,
        )
        .is_err());

        // Revoking Alice in PKI directory immediately rejects even valid JWTs
        let revoked_pki = revoke_pki_entry(&bob_home, "agent-alice", Some(t0 * 1000)).unwrap();
        assert!(get_active_public_key(&revoked_pki, "agent-alice").is_none());
        assert!(verify_offline_eddsa_jwt(
            &token2,
            &revoked_pki,
            bob.agent_id(),
            body,
            enqueued_at,
            delivered_at,
            DEFAULT_OFFLINE_TASK_TTL_SECS,
        )
        .is_err());
    }

    #[test]
    fn probe_challenge_sign_and_verify() {
        let dir = TempDir::new().unwrap();
        let alice = load_or_init_identity(dir.path(), Some("agent-alice")).unwrap();
        let sig = sign_probe_challenge(&alice, "nonce-1234").unwrap();
        verify_probe_challenge(alice.public_key_b64(), "agent-alice", "nonce-1234", &sig)
            .expect("valid probe signature");

        assert!(
            verify_probe_challenge(alice.public_key_b64(), "agent-alice", "wrong-nonce", &sig)
                .is_err()
        );
        assert!(
            verify_probe_challenge(alice.public_key_b64(), "agent-bob", "nonce-1234", &sig)
                .is_err()
        );
        assert!(sign_probe_challenge(&alice, "").is_err());
        assert!(sign_probe_challenge(&alice, &"a".repeat(129)).is_err());
    }

    #[test]
    fn rejects_local_iss_and_probe_aud() {
        let dir = TempDir::new().unwrap();
        let alice = load_or_init_identity(dir.path(), Some("agent-alice")).unwrap();
        let mut pki = PkiDirectorySnapshot::default();
        pki.upsert_entry(PkiAgentEntry {
            agent_id: "agent-alice".to_string(),
            public_key: alice.public_key_b64().to_string(),
            status: PkiKeyStatus::Active,
            display_name: None,
            lan_urls: Vec::new(),
            egress_hash: None,
            updated_at: None,
            revoked_at: None,
        })
        .unwrap();

        assert!(validate_agent_id("local").is_err());
        assert!(validate_agent_id("user:local").is_err());
        assert!(validate_agent_id("LOCAL").is_err());

        let replay = ReplayJtiCache::new();
        let t0 = 1_700_000_000i64;
        let probe_tok = sign_eddsa_jwt(&alice, "probe", b"", t0, 30, None).unwrap();
        assert!(verify_live_eddsa_jwt(&probe_tok, &pki, &replay, "probe", b"", t0).is_err());
    }

    #[tokio::test]
    async fn offline_jwt_with_turso_a2a_processed_jtis_is_idempotent() {
        let dir = TempDir::new().unwrap();
        let alice = load_or_init_identity(&dir.path().join("alice"), Some("agent-alice")).unwrap();
        let store = TursoStore::open_in_memory().await.unwrap();
        let mut pki = PkiDirectorySnapshot::default();
        pki.upsert_entry(PkiAgentEntry {
            agent_id: "agent-alice".to_string(),
            public_key: alice.public_key_b64().to_string(),
            status: PkiKeyStatus::Active,
            display_name: None,
            lan_urls: Vec::new(),
            egress_hash: None,
            updated_at: None,
            revoked_at: None,
        })
        .unwrap();

        let body = br#"{"jsonrpc":"2.0","id":1,"method":"SendMessage"}"#;
        let t0 = 1_700_000_000i64;
        let tok = sign_eddsa_jwt(&alice, "agent-bob", body, t0, 30, Some("offline-jti-1")).unwrap();
        let first = verify_offline_eddsa_jwt_with_store(
            &tok,
            &pki,
            &store,
            "agent-bob",
            body,
            t0 + 10,
            t0 + 7200,
            DEFAULT_OFFLINE_TASK_TTL_SECS,
        )
        .await
        .unwrap();
        assert_eq!(first.unwrap().jti, "offline-jti-1");

        // Second delivery of the exact same offline task is deduplicated cleanly
        let dup = verify_offline_eddsa_jwt_with_store(
            &tok,
            &pki,
            &store,
            "agent-bob",
            body,
            t0 + 10,
            t0 + 7205,
            DEFAULT_OFFLINE_TASK_TTL_SECS,
        )
        .await
        .unwrap();
        assert!(dup.is_none());
    }

    #[test]
    fn shared_ed25519_jwt_vector_matches_cf_hub() {
        let dir = TempDir::new().unwrap();
        let seed: [u8; 32] = core::array::from_fn(|i| (i + 1) as u8);
        let sk = SigningKey::from_bytes(&seed);
        let pub_b64 = STANDARD.encode(sk.verifying_key().to_bytes());
        assert_eq!(pub_b64, "ebVWLo/mVPlAeLES6KmLp5AfhTrmlb7X4OORC60ElmQ=");

        let meta = IdentityMetadata {
            agent_id: "agent-vector-alice".to_string(),
            public_key: pub_b64.clone(),
            created_at: "2026-12-20T00:00:00Z".to_string(),
        };
        fs::create_dir_all(identity_dir(dir.path())).unwrap();
        fs::write(identity_key_path(dir.path()), seed).unwrap();
        fs::write(
            identity_meta_path(dir.path()),
            serde_json::to_string(&meta).unwrap(),
        )
        .unwrap();
        let loaded = load_identity(dir.path()).unwrap().unwrap();
        let body = br#"{"jsonrpc":"2.0","id":1,"method":"SendMessage","params":{"skillId":"eng_echo"}}"#;
        let jwt = sign_eddsa_jwt(
            &loaded,
            "agent-vector-bob",
            body,
            1_700_000_000,
            30,
            Some("vector-jti-001"),
        )
        .unwrap();
        assert_eq!(
            jwt,
            "eyJhbGciOiJFZERTQSIsInR5cCI6IkpXVCJ9.eyJpc3MiOiJhZ2VudC12ZWN0b3ItYWxpY2UiLCJhdWQiOiJhZ2VudC12ZWN0b3ItYm9iIiwiaWF0IjoxNzAwMDAwMDAwLCJleHAiOjE3MDAwMDAwMzAsImp0aSI6InZlY3Rvci1qdGktMDAxIiwiYm9keV9zaGEyNTYiOiIxZTkwZDE4M2Q0OTM5ZGYwNWVjMWFjZWNkMmY3MDVlYWExZDRjOWJmMWZjNWZkZWQ0ZjUwOWMxMmM4NWRiOWE1In0.TIZTxTItjZRrTYdtVpZcPd6unaU3PvUhzpDLbjKEaXcTm55GUDjKDVVD8W2LKm-89phjzgYB3sLdm3TLH4l9DQ"
        );
    }
}
