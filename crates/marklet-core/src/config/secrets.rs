use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock, RwLock};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const KEYCHAIN_SERVICE: &str = "dev.marklet.secrets";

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
}

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("missing secret environment variable `{0}`")]
    MissingSecret(String),
    #[error("secret store error: {0}")]
    Store(String),
}

#[derive(Debug, Clone, Default)]
pub struct SecretRedactor {
    secrets: Arc<RwLock<Vec<String>>>,
}

impl SecretRedactor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, secret: &str) {
        let trimmed = secret.trim();
        if trimmed.len() < 6 {
            return;
        }
        if let Ok(mut guard) = self.secrets.write() {
            if !guard.iter().any(|s| s == trimmed) {
                guard.push(trimmed.to_string());
                guard.sort_by(|a, b| b.len().cmp(&a.len()));
            }
        }
    }

    pub fn redact_str(&self, input: &str) -> String {
        let Ok(guard) = self.secrets.read() else {
            return input.to_string();
        };
        let mut out = input.to_string();
        for secret in guard.iter() {
            if out.contains(secret.as_str()) {
                out = out.replace(secret.as_str(), "[REDACTED]");
            }
        }
        out
    }

    pub fn redact_json(&self, value: &Value) -> Value {
        match value {
            Value::String(s) => Value::String(self.redact_str(s)),
            Value::Array(items) => Value::Array(items.iter().map(|v| self.redact_json(v)).collect()),
            Value::Object(map) => {
                let mut out = serde_json::Map::with_capacity(map.len());
                for (k, v) in map {
                    let lower = k.to_ascii_lowercase();
                    if lower.contains("api_key")
                        || lower.contains("apikey")
                        || lower.contains("authorization")
                        || lower.contains("secret")
                        || lower.contains("token")
                        || lower.contains("password")
                    {
                        match v {
                            Value::String(s) if !s.is_empty() => {
                                out.insert(k.clone(), Value::String("[REDACTED]".to_string()));
                            }
                            _ => {
                                out.insert(k.clone(), self.redact_json(v));
                            }
                        }
                    } else {
                        out.insert(k.clone(), self.redact_json(v));
                    }
                }
                Value::Object(out)
            }
            _ => value.clone(),
        }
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

    fn read_file_map(&self) -> Result<BTreeMap<String, String>, SecretError> {
        let path = self.secrets_file();
        if !path.exists() {
            return Ok(BTreeMap::new());
        }
        let raw = std::fs::read_to_string(&path).map_err(|e| SecretError::Store(e.to_string()))?;
        if raw.trim().is_empty() {
            return Ok(BTreeMap::new());
        }
        serde_json::from_str(&raw).map_err(|e| SecretError::Store(e.to_string()))
    }

    fn write_file_map(&self, map: &BTreeMap<String, String>) -> Result<(), SecretError> {
        std::fs::create_dir_all(&self.marklet_home)
            .map_err(|e| SecretError::Store(e.to_string()))?;
        let path = self.secrets_file();
        let data =
            serde_json::to_string_pretty(map).map_err(|e| SecretError::Store(e.to_string()))?;
        std::fs::write(&path, data).map_err(|e| SecretError::Store(e.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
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

    pub fn list_stored_keys(&self) -> Vec<String> {
        if self.use_file_backend {
            self.read_file_map()
                .map(|m| m.keys().cloned().collect())
                .unwrap_or_default()
        } else {
            self.read_key_index().into_iter().collect()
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
        if !output.status.success() {
            return None;
        }
        let val = String::from_utf8_lossy(&output.stdout).trim_end_matches(['\r', '\n']).to_string();
        if val.is_empty() {
            None
        } else {
            Some(val)
        }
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
        Ok(())
    }

    pub fn delete(&self, key: &str) -> Result<(), SecretError> {
        if self.use_file_backend {
            let mut map = self.read_file_map()?;
            map.remove(key);
            return self.write_file_map(&map);
        }
        let _ = Command::new("/usr/bin/security")
            .args(["delete-generic-password", "-a", key, "-s", KEYCHAIN_SERVICE])
            .output();
        let mut idx = self.read_key_index();
        idx.remove(key);
        self.write_key_index(&idx)?;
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
