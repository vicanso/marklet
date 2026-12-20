use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const KEYCHAIN_SERVICE: &str = "dev.marklet.secrets";
const KEYCHAIN_CACHE_TTL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
struct FileSecretCacheEntry {
    exists: bool,
    modified: Option<SystemTime>,
    len: u64,
    map: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
struct KeychainCacheEntry {
    fetched_at: Instant,
    value: Option<String>,
}

static FILE_SECRET_CACHE: OnceLock<RwLock<HashMap<PathBuf, FileSecretCacheEntry>>> =
    OnceLock::new();
static KEYCHAIN_SECRET_CACHE: OnceLock<RwLock<HashMap<(PathBuf, String), KeychainCacheEntry>>> =
    OnceLock::new();

fn file_secret_cache() -> &'static RwLock<HashMap<PathBuf, FileSecretCacheEntry>> {
    FILE_SECRET_CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn keychain_secret_cache() -> &'static RwLock<HashMap<(PathBuf, String), KeychainCacheEntry>> {
    KEYCHAIN_SECRET_CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretSource {
    Env,
    Dotenv,
    Keychain,
    Missing,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecretInfo {
    pub key: String,
    pub source: SecretSource,
    pub is_set: bool,
    pub referenced_by: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remark: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("missing secret environment variable `{0}`")]
    MissingSecret(String),
    #[error("secret store error: {0}")]
    Store(String),
}

#[derive(Debug, Default)]
struct RedactorState {
    secrets: Vec<String>,
    min_len: usize,
    matcher: Option<Regex>,
}

fn contains_ascii_icase(haystack: &str, needle: &[u8]) -> bool {
    let hb = haystack.as_bytes();
    if needle.len() > hb.len() {
        return false;
    }
    hb.windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

fn is_sensitive_key(k: &str) -> bool {
    contains_ascii_icase(k, b"api_key")
        || contains_ascii_icase(k, b"apikey")
        || contains_ascii_icase(k, b"authorization")
        || contains_ascii_icase(k, b"secret")
        || contains_ascii_icase(k, b"token")
        || contains_ascii_icase(k, b"password")
}

fn redact_str_locked(state: &RedactorState, input: &str) -> String {
    if state.secrets.is_empty() || input.len() < state.min_len {
        return input.to_string();
    }
    if let Some(re) = &state.matcher {
        return re
            .replace_all(input, regex::NoExpand("[REDACTED]"))
            .into_owned();
    }
    let mut out = input.to_string();
    for secret in &state.secrets {
        if out.contains(secret.as_str()) {
            out = out.replace(secret.as_str(), "[REDACTED]");
        }
    }
    out
}

fn redact_json_locked(state: &RedactorState, value: &Value) -> Value {
    match value {
        Value::String(s) => Value::String(redact_str_locked(state, s)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| redact_json_locked(state, v)).collect())
        }
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                if is_sensitive_key(k) {
                    match v {
                        Value::String(s) if !s.is_empty() => {
                            out.insert(k.clone(), Value::String("[REDACTED]".to_string()));
                        }
                        _ => {
                            out.insert(k.clone(), redact_json_locked(state, v));
                        }
                    }
                } else {
                    out.insert(k.clone(), redact_json_locked(state, v));
                }
            }
            Value::Object(out)
        }
        _ => value.clone(),
    }
}

fn redact_json_strings_locked(state: &RedactorState, value: Value) -> Value {
    if state.secrets.is_empty() {
        return value;
    }
    match value {
        Value::String(s) => Value::String(redact_str_locked(state, &s)),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|v| redact_json_strings_locked(state, v))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| (k, redact_json_strings_locked(state, v)))
                .collect(),
        ),
        other => other,
    }
}

#[derive(Debug, Clone, Default)]
pub struct SecretRedactor {
    state: Arc<RwLock<RedactorState>>,
    version: Arc<AtomicU64>,
}

impl SecretRedactor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    pub fn register(&self, secret: &str) {
        let trimmed = secret.trim();
        if trimmed.len() < 6 {
            return;
        }
        if let Ok(mut guard) = self.state.write() {
            if !guard.secrets.iter().any(|s| s == trimmed) {
                guard.secrets.push(trimmed.to_string());
                guard.secrets.sort_by(|a, b| b.len().cmp(&a.len()));
                guard.min_len = guard.secrets.last().map(String::len).unwrap_or(0);
                let pattern = guard
                    .secrets
                    .iter()
                    .map(|s| regex::escape(s))
                    .collect::<Vec<_>>()
                    .join("|");
                guard.matcher = regex::RegexBuilder::new(&pattern)
                    .size_limit(10 * 1024 * 1024)
                    .build()
                    .ok();
                self.version.fetch_add(1, Ordering::Release);
            }
        }
    }

    pub fn redact_str(&self, input: &str) -> String {
        let Ok(guard) = self.state.read() else {
            return input.to_string();
        };
        redact_str_locked(&guard, input)
    }

    /// Returns the byte length of the longest valid-UTF-8 suffix of `text` that is a non-empty
    /// strict prefix of any registered secret so streaming output holds partial secret matches.
    pub fn trailing_partial_secret_len(&self, text: &str) -> usize {
        if text.is_empty() {
            return 0;
        }
        let Ok(guard) = self.state.read() else {
            return 0;
        };
        if guard.secrets.is_empty() {
            return 0;
        }
        let mut max_hold = 0usize;
        for secret in &guard.secrets {
            if secret.len() <= 1 {
                continue;
            }
            for (idx, _) in text.char_indices().rev() {
                let tail_len = text.len() - idx;
                if tail_len >= secret.len() {
                    break;
                }
                if tail_len > max_hold && secret.starts_with(&text[idx..]) {
                    max_hold = tail_len;
                    break;
                }
            }
        }
        max_hold
    }

    pub fn redact_json(&self, value: &Value) -> Value {
        let Ok(guard) = self.state.read() else {
            return value.clone();
        };
        redact_json_locked(&guard, value)
    }

    pub fn redact_json_strings(&self, value: Value) -> Value {
        let Ok(guard) = self.state.read() else {
            return value;
        };
        redact_json_strings_locked(&guard, value)
    }
}

#[derive(Debug, Clone)]
pub struct SecretStore {
    marklet_home: PathBuf,
    use_file_backend: bool,
}

impl SecretStore {
    pub fn new(marklet_home: PathBuf) -> Self {
        let use_file_backend = std::env::var_os("MARKLET_HOME").is_some()
            || std::env::var("MARKLET_SECRETS_BACKEND").as_deref() == Ok("file")
            || crate::store::starter::is_dev_or_test_env()
            || !cfg!(target_os = "macos");
        Self {
            marklet_home,
            use_file_backend,
        }
    }

    fn secrets_file(&self) -> PathBuf {
        self.marklet_home.join("secrets.json")
    }

    fn key_index_file(&self) -> PathBuf {
        self.marklet_home.join("secret_keys.json")
    }

    fn metadata_file(&self) -> PathBuf {
        self.marklet_home.join("secret_metadata.json")
    }

    fn read_file_map(&self) -> Result<BTreeMap<String, String>, SecretError> {
        let path = self.secrets_file();
        let meta = match std::fs::metadata(&path) {
            Ok(m) => Some((m.modified().ok(), m.len())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(SecretError::Store(e.to_string())),
        };
        if let Ok(cache) = file_secret_cache().read() {
            if let Some(entry) = cache.get(&path) {
                match meta {
                    Some((modified, len))
                        if entry.exists && entry.modified == modified && entry.len == len =>
                    {
                        return Ok(entry.map.clone());
                    }
                    None if !entry.exists => return Ok(BTreeMap::new()),
                    _ => {}
                }
            }
        }
        let map = match meta {
            None => BTreeMap::new(),
            Some(_) => {
                let raw = std::fs::read_to_string(&path)
                    .map_err(|e| SecretError::Store(e.to_string()))?;
                if raw.trim().is_empty() {
                    BTreeMap::new()
                } else {
                    serde_json::from_str(&raw).map_err(|e| SecretError::Store(e.to_string()))?
                }
            }
        };
        let latest_meta = std::fs::metadata(&path)
            .ok()
            .map(|m| (m.modified().ok(), m.len()));
        if let Ok(mut cache) = file_secret_cache().write() {
            let entry = match latest_meta {
                Some((modified, len)) => FileSecretCacheEntry {
                    exists: true,
                    modified,
                    len,
                    map: map.clone(),
                },
                None => FileSecretCacheEntry {
                    exists: false,
                    modified: None,
                    len: 0,
                    map: BTreeMap::new(),
                },
            };
            cache.insert(path, entry);
        }
        Ok(map)
    }

    fn write_file_map(&self, map: &BTreeMap<String, String>) -> Result<(), SecretError> {
        std::fs::create_dir_all(&self.marklet_home)
            .map_err(|e| SecretError::Store(e.to_string()))?;
        let path = self.secrets_file();
        let data =
            serde_json::to_string_pretty(map).map_err(|e| SecretError::Store(e.to_string()))?;
        std::fs::write(&path, &data).map_err(|e| SecretError::Store(e.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        let meta = std::fs::metadata(&path)
            .ok()
            .map(|m| (m.modified().ok(), m.len()));
        if let Ok(mut cache) = file_secret_cache().write() {
            cache.insert(
                path,
                FileSecretCacheEntry {
                    exists: true,
                    modified: meta.and_then(|(m, _)| m),
                    len: meta.map(|(_, l)| l).unwrap_or(data.len() as u64),
                    map: map.clone(),
                },
            );
        }
        Ok(())
    }

    fn read_key_index(&self) -> BTreeSet<String> {
        let path = self.key_index_file();
        let Ok(raw) = std::fs::read_to_string(path) else {
            return BTreeSet::new();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    fn write_key_index(&self, keys: &BTreeSet<String>) -> Result<(), SecretError> {
        std::fs::create_dir_all(&self.marklet_home)
            .map_err(|e| SecretError::Store(e.to_string()))?;
        let data =
            serde_json::to_string_pretty(keys).map_err(|e| SecretError::Store(e.to_string()))?;
        std::fs::write(self.key_index_file(), data)
            .map_err(|e| SecretError::Store(e.to_string()))?;
        Ok(())
    }

    fn read_remarks(&self) -> BTreeMap<String, String> {
        let path = self.metadata_file();
        let Ok(raw) = std::fs::read_to_string(path) else {
            return BTreeMap::new();
        };
        let Ok(parsed) = serde_json::from_str::<BTreeMap<String, String>>(&raw) else {
            return BTreeMap::new();
        };
        parsed
            .into_iter()
            .filter_map(|(k, v)| {
                let trimmed = v.trim();
                (!trimmed.is_empty()).then(|| (k, trimmed.to_string()))
            })
            .collect()
    }

    fn write_remarks(&self, map: &BTreeMap<String, String>) -> Result<(), SecretError> {
        std::fs::create_dir_all(&self.marklet_home)
            .map_err(|e| SecretError::Store(e.to_string()))?;
        let mut data =
            serde_json::to_string_pretty(map).map_err(|e| SecretError::Store(e.to_string()))?;
        data.push('\n');
        std::fs::write(self.metadata_file(), data)
            .map_err(|e| SecretError::Store(e.to_string()))?;
        Ok(())
    }

    pub fn get_remark(&self, key: &str) -> Option<String> {
        self.read_remarks().get(key).cloned()
    }

    pub fn list_remarks(&self) -> BTreeMap<String, String> {
        self.read_remarks()
    }

    pub fn set_remark(&self, key: &str, remark: &str) -> Result<(), SecretError> {
        let trimmed_key = key.trim();
        if trimmed_key.is_empty() {
            return Err(SecretError::Store("secret key cannot be empty".into()));
        }
        let mut map = self.read_remarks();
        let trimmed_remark = remark.trim();
        if trimmed_remark.is_empty() {
            if map.remove(trimmed_key).is_some() && self.metadata_file().exists() {
                self.write_remarks(&map)?;
            }
            return Ok(());
        }
        map.insert(trimmed_key.to_string(), trimmed_remark.to_string());
        self.write_remarks(&map)
    }

    pub fn list_stored_keys(&self) -> Vec<String> {
        if self.use_file_backend {
            self.read_file_map()
                .map(|m| m.keys().cloned().collect())
                .unwrap_or_default()
        } else {
            self.read_key_index().into_iter().collect()
        }
    }

    fn cached_keychain_value(&self, key: &str) -> Option<Option<String>> {
        let cache = keychain_secret_cache().read().ok()?;
        let entry = cache.get(&(self.marklet_home.clone(), key.to_string()))?;
        (entry.fetched_at.elapsed() < KEYCHAIN_CACHE_TTL).then(|| entry.value.clone())
    }

    fn store_keychain_cache(&self, key: &str, value: Option<String>) {
        if let Ok(mut cache) = keychain_secret_cache().write() {
            cache.insert(
                (self.marklet_home.clone(), key.to_string()),
                KeychainCacheEntry {
                    fetched_at: Instant::now(),
                    value,
                },
            );
        }
    }

    pub fn get(&self, key: &str) -> Option<String> {
        if self.use_file_backend {
            return self
                .read_file_map()
                .ok()
                .and_then(|m| m.get(key).cloned())
                .filter(|v| !v.is_empty());
        }
        if let Some(cached) = self.cached_keychain_value(key) {
            return cached;
        }
        let output = Command::new("/usr/bin/security")
            .args([
                "find-generic-password",
                "-a",
                key,
                "-s",
                KEYCHAIN_SERVICE,
                "-w",
            ])
            .output()
            .ok()?;
        let val = if output.status.success() {
            let trimmed = String::from_utf8_lossy(&output.stdout)
                .trim_end_matches(['\r', '\n'])
                .to_string();
            (!trimmed.is_empty()).then_some(trimmed)
        } else {
            None
        };
        self.store_keychain_cache(key, val.clone());
        val
    }

    pub fn set(&self, key: &str, value: &str) -> Result<(), SecretError> {
        if key.trim().is_empty() {
            return Err(SecretError::Store("secret key cannot be empty".into()));
        }
        if self.use_file_backend {
            let mut map = self.read_file_map()?;
            map.insert(key.to_string(), value.to_string());
            return self.write_file_map(&map);
        }
        let status = Command::new("/usr/bin/security")
            .args([
                "add-generic-password",
                "-U",
                "-a",
                key,
                "-s",
                KEYCHAIN_SERVICE,
                "-w",
                value,
            ])
            .output()
            .map_err(|e| SecretError::Store(e.to_string()))?;
        if !status.status.success() {
            return Err(SecretError::Store(
                String::from_utf8_lossy(&status.stderr).to_string(),
            ));
        }
        let mut idx = self.read_key_index();
        idx.insert(key.to_string());
        self.write_key_index(&idx)?;
        let normalized = value.trim_end_matches(['\r', '\n']).to_string();
        self.store_keychain_cache(key, (!normalized.is_empty()).then_some(normalized));
        Ok(())
    }

    pub fn delete(&self, key: &str) -> Result<(), SecretError> {
        if self.use_file_backend {
            let mut map = self.read_file_map()?;
            map.remove(key);
            self.write_file_map(&map)?;
        } else {
            let _ = Command::new("/usr/bin/security")
                .args(["delete-generic-password", "-a", key, "-s", KEYCHAIN_SERVICE])
                .output();
            self.store_keychain_cache(key, None);
            let mut idx = self.read_key_index();
            idx.remove(key);
            self.write_key_index(&idx)?;
        }
        if self.metadata_file().exists() {
            let mut remarks = self.read_remarks();
            if remarks.remove(key).is_some() {
                self.write_remarks(&remarks)?;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct SecretResolver {
    store: SecretStore,
    dotenv_values: BTreeMap<String, String>,
}

fn env_var_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)\}").expect("valid regex"))
}

impl SecretResolver {
    pub fn new(marklet_home: PathBuf, workspace_dir: Option<&Path>) -> Self {
        let mut dotenv_values = BTreeMap::new();
        if let Some(dir) = workspace_dir {
            for candidate in [".env", ".env.local"] {
                let p = dir.join(candidate);
                if p.exists() {
                    if let Ok(iter) = dotenvy::from_path_iter(&p) {
                        for item in iter.flatten() {
                            dotenv_values.insert(item.0, item.1);
                        }
                    }
                }
            }
        }
        Self {
            store: SecretStore::new(marklet_home),
            dotenv_values,
        }
    }

    pub fn store(&self) -> &SecretStore {
        &self.store
    }

    pub fn marklet_home(&self) -> &Path {
        &self.store.marklet_home
    }

    pub fn resolve_var(&self, key: &str) -> (Option<String>, SecretSource) {
        if let Ok(val) = std::env::var(key) {
            if !val.is_empty() {
                return (Some(val), SecretSource::Env);
            }
        }
        if let Some(val) = self.dotenv_values.get(key) {
            if !val.is_empty() {
                return (Some(val.clone()), SecretSource::Dotenv);
            }
        }
        if let Some(val) = self.store.get(key) {
            return (Some(val), SecretSource::Keychain);
        }
        (None, SecretSource::Missing)
    }

    pub fn resolve_template(
        &self,
        raw: &str,
        redactor: &SecretRedactor,
    ) -> Result<String, SecretError> {
        let re = env_var_regex();
        let mut missing: Option<String> = None;
        let out = re.replace_all(raw, |caps: &regex::Captures| {
            let var_name = &caps[1];
            match self.resolve_var(var_name).0 {
                Some(val) => {
                    redactor.register(&val);
                    val
                }
                None => {
                    if missing.is_none() {
                        missing = Some(var_name.to_string());
                    }
                    String::new()
                }
            }
        });
        if let Some(name) = missing {
            return Err(SecretError::MissingSecret(name));
        }
        Ok(out.into_owned())
    }

    pub fn resolve_secret_ref(
        &self,
        raw: &str,
        redactor: &SecretRedactor,
    ) -> Result<String, SecretError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(SecretError::MissingSecret("empty secret".to_string()));
        }
        if let Some(key) = trimmed.strip_prefix("env:") {
            let var_name = key.trim();
            if var_name.is_empty() {
                return Err(SecretError::MissingSecret("env:".to_string()));
            }
            return match self.resolve_var(var_name).0 {
                Some(val) => {
                    redactor.register(&val);
                    Ok(val)
                }
                None => Err(SecretError::MissingSecret(var_name.to_string())),
            };
        }
        self.resolve_template(trimmed, redactor)
    }

    pub fn inspect_key(&self, key: &str, referenced_by: Vec<String>) -> SecretInfo {
        let (val, source) = self.resolve_var(key);
        SecretInfo {
            key: key.to_string(),
            source,
            is_set: val.is_some(),
            referenced_by,
            remark: self.store.get_remark(key),
        }
    }
}

pub fn extract_env_var_names(raw: &str) -> Vec<String> {
    let re = env_var_regex();
    let mut seen = BTreeSet::new();
    for cap in re.captures_iter(raw) {
        seen.insert(cap[1].to_string());
    }
    seen.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_backend_cache_tracks_writes_deletes_and_external_edits() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = SecretStore {
            marklet_home: dir.path().to_path_buf(),
            use_file_backend: true,
        };

        assert_eq!(store.get("MISSING_KEY"), None);

        store.set("API_KEY", "secret-v1").expect("set v1");
        assert_eq!(store.get("API_KEY").as_deref(), Some("secret-v1"));

        store.set("API_KEY", "secret-v2").expect("set v2");
        assert_eq!(store.get("API_KEY").as_deref(), Some("secret-v2"));

        // Simulate an external edit to secrets.json (different length + new content)
        let secrets_path = store.secrets_file();
        std::fs::write(&secrets_path, r#"{"API_KEY":"external-secret-value","EXTRA":"extra-v"}"#)
            .expect("external write");
        assert_eq!(
            store.get("API_KEY").as_deref(),
            Some("external-secret-value")
        );
        assert_eq!(store.get("EXTRA").as_deref(), Some("extra-v"));

        store.delete("API_KEY").expect("delete");
        assert_eq!(store.get("API_KEY"), None);
        assert_eq!(store.get("EXTRA").as_deref(), Some("extra-v"));
    }

    #[test]
    fn keychain_cache_tracks_ttl_and_invalidation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = SecretStore {
            marklet_home: dir.path().to_path_buf(),
            use_file_backend: false,
        };

        assert_eq!(store.cached_keychain_value("KC_KEY"), None);
        store.store_keychain_cache("KC_KEY", Some("cached-val".to_string()));
        assert_eq!(
            store.cached_keychain_value("KC_KEY"),
            Some(Some("cached-val".to_string()))
        );

        // Expire entry past TTL manually
        if let Ok(mut cache) = keychain_secret_cache().write() {
            let entry = cache
                .get_mut(&(dir.path().to_path_buf(), "KC_KEY".to_string()))
                .expect("entry exists");
            entry.fetched_at = Instant::now() - KEYCHAIN_CACHE_TTL - Duration::from_secs(1);
        }
        assert_eq!(store.cached_keychain_value("KC_KEY"), None);

        // Explicit negative cache on delete
        store.store_keychain_cache("KC_KEY", None);
        assert_eq!(store.cached_keychain_value("KC_KEY"), Some(None));
    }

    #[test]
    fn redactor_single_pass_handles_overlapping_metachars_json_and_clones() {
        let redactor = SecretRedactor::new();
        assert_eq!(redactor.version(), 0);
        redactor.register("short");
        assert_eq!(redactor.version(), 0);

        redactor.register("secret_long");
        redactor.register("secret_long_token");
        redactor.register("a+b(c)$1[x]");
        let clone = redactor.clone();
        assert_eq!(clone.version(), 3);

        // Short input skips matcher via min_len fast path
        assert_eq!(clone.redact_str("tiny"), "tiny");

        // Overlapping prefix chooses longest match in one pass without partial leakage
        assert_eq!(
            clone.redact_str("Authorization: Bearer secret_long_token and secret_long"),
            "Authorization: Bearer [REDACTED] and [REDACTED]"
        );

        // Regex metacharacters and $1 capture syntax are escaped and never expanded
        assert_eq!(
            clone.redact_str("key=a+b(c)$1[x]!"),
            "key=[REDACTED]!"
        );

        // JSON key masking + leaf string redaction under single lock
        let input = serde_json::json!({
            "Api_Key": "nonsecret",
            "empty_token": "",
            "nested": {
                "note": "used secret_long_token on host",
                "x_PASSWORD_y": "hunter2"
            },
            "arr": ["a+b(c)$1[x]", 42]
        });
        let redacted = clone.redact_json(&input);
        assert_eq!(redacted["Api_Key"], "[REDACTED]");
        assert_eq!(redacted["empty_token"], "");
        assert_eq!(redacted["nested"]["note"], "used [REDACTED] on host");
        assert_eq!(redacted["nested"]["x_PASSWORD_y"], "[REDACTED]");
        assert_eq!(redacted["arr"][0], "[REDACTED]");
        assert_eq!(redacted["arr"][1], 42);

        // Partial trailing prefix detection for chunked streaming redaction
        assert_eq!(clone.trailing_partial_secret_len("plain output\n"), 0);
        assert_eq!(clone.trailing_partial_secret_len("Bearer secret_"), 7);
        assert_eq!(clone.trailing_partial_secret_len("中文 secret_long"), 11);
        assert_eq!(clone.trailing_partial_secret_len("full secret_long_token done"), 0);

        // Cloning shares live registrations
        clone.register("late_secret_999");
        assert_eq!(redactor.version(), 4);
        assert_eq!(redactor.redact_str("v=late_secret_999"), "v=[REDACTED]");
    }

    #[test]
    fn remark_metadata_roundtrips_clears_and_deletes_with_secret() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = SecretStore {
            marklet_home: dir.path().to_path_buf(),
            use_file_backend: true,
        };
        store.set("WECOM_WEBHOOK_DEV", "https://example.invalid/hook").expect("set secret");
        store.set_remark("WECOM_WEBHOOK_DEV", "  研发群机器人  ").expect("set remark");

        let resolver = SecretResolver::new(dir.path().to_path_buf(), None);
        let info = resolver.inspect_key("WECOM_WEBHOOK_DEV", vec!["workflow:demo".to_string()]);
        assert_eq!(info.remark.as_deref(), Some("研发群机器人"));
        assert!(info.is_set);

        store.set_remark("WECOM_WEBHOOK_DEV", "   ").expect("clear remark");
        assert_eq!(store.get_remark("WECOM_WEBHOOK_DEV"), None);

        store.set_remark("WECOM_WEBHOOK_DEV", "二次备注").expect("re-set remark");
        assert_eq!(store.get_remark("WECOM_WEBHOOK_DEV").as_deref(), Some("二次备注"));

        store.delete("WECOM_WEBHOOK_DEV").expect("delete secret");
        assert_eq!(store.get_remark("WECOM_WEBHOOK_DEV"), None);
    }
}
