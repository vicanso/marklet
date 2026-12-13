use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{de::DeserializeOwned, Deserialize, Serialize};

use super::workflow::DiagnosticSeverity;

pub use super::connections_validate::{
    expand_tilde_path, has_parent_escape, has_secret_reference, is_valid_connection_name,
    resolve_sqlite_target, validate_connections_diagnostics,
    validate_connections_diagnostics_with_models, ResolvedSqliteTarget,
    MAX_KNOWLEDGE_CHUNK_CHARS, MIN_KNOWLEDGE_CHUNK_CHARS,
};

pub const CONNECTIONS_YAML_REL_PATH: &str = "config/connections.yaml";
pub const CONNECTIONS_DIR_REL_PATH: &str = "config/connections";
pub const DEFAULT_HTTP_MAX_RESPONSE_BYTES: usize = 2_097_152;
pub const DEFAULT_CONNECTION_TIMEOUT_MS: u64 = 15_000;
pub const DEFAULT_SQL_MAX_ROWS: usize = 200;
pub const MAX_SQL_MAX_ROWS: usize = 10_000;
pub const DEFAULT_SQL_STATEMENT_TIMEOUT_MS: u64 = 10_000;
pub const DEFAULT_FILES_MAX_BYTES: usize = 20_971_520;
pub const MIN_TIMEOUT_MS: u64 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionKind {
    Http,
    Sql,
    Files,
    Knowledge,
}

impl ConnectionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Sql => "sql",
            Self::Files => "files",
            Self::Knowledge => "knowledge",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionAccess {
    #[default]
    Read,
    ReadWrite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SqlDriver {
    Sqlite,
    Postgres,
    Mysql,
}

impl SqlDriver {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
            Self::Mysql => "mysql",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum AdhocColumnEntry {
    Name(String),
    Detailed {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
    },
}

impl AdhocColumnEntry {
    pub fn name(&self) -> &str {
        match self {
            AdhocColumnEntry::Name(n) => n,
            AdhocColumnEntry::Detailed { name, .. } => name,
        }
    }

    pub fn description(&self) -> Option<&str> {
        match self {
            AdhocColumnEntry::Name(_) => None,
            AdhocColumnEntry::Detailed { description, .. } => description.as_deref(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum AdhocColumnsConfig {
    All(String),
    List(Vec<AdhocColumnEntry>),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AdhocTableConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub columns: Option<AdhocColumnsConfig>,
}

impl AdhocTableConfig {
    pub fn allows_all_columns(&self) -> bool {
        matches!(&self.columns, Some(AdhocColumnsConfig::All(s)) if s.trim() == "*")
    }

    pub fn allowed_column_entries(&self) -> &[AdhocColumnEntry] {
        match &self.columns {
            Some(AdhocColumnsConfig::List(entries)) => entries,
            _ => &[],
        }
    }

    pub fn find_column(&self, col_name: &str) -> Option<&AdhocColumnEntry> {
        self.allowed_column_entries()
            .iter()
            .find(|c| c.name().eq_ignore_ascii_case(col_name))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SqlAdhocConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tables: BTreeMap<String, AdhocTableConfig>,
}

impl SqlAdhocConfig {
    pub fn find_table(&self, name: &str) -> Option<(&String, &AdhocTableConfig)> {
        self.tables
            .iter()
            .find(|(table_name, _)| table_name.eq_ignore_ascii_case(name))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct KnowledgeSourceConfig {
    pub path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KnowledgeChunkConfig {
    #[serde(default = "default_chunk_max_chars")]
    pub max_chars: usize,
    #[serde(default = "default_chunk_overlap_chars")]
    pub overlap_chars: usize,
}

impl Default for KnowledgeChunkConfig {
    fn default() -> Self {
        Self {
            max_chars: default_chunk_max_chars(),
            overlap_chars: default_chunk_overlap_chars(),
        }
    }
}

fn default_chunk_max_chars() -> usize {
    1200
}
fn default_chunk_overlap_chars() -> usize {
    150
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConnectionConfig {
    pub name: String,
    pub kind: ConnectionKind,
    #[serde(default)]
    pub access: ConnectionAccess,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub require_approval_writes: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_unapproved_delete: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_methods: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_response_bytes: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver: Option<SqlDriver>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rows: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub statement_timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adhoc: Option<SqlAdhocConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_file_bytes: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<KnowledgeSourceConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ingest_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedding_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunk: Option<KnowledgeChunkConfig>,
    #[serde(skip)]
    pub source_file: Option<String>,
}

impl ConnectionConfig {
    pub fn effective_require_approval_writes(&self) -> bool {
        match self.access {
            ConnectionAccess::Read => false,
            ConnectionAccess::ReadWrite => self.require_approval_writes.unwrap_or(true),
        }
    }

    pub fn effective_require_approval_delete(&self) -> bool {
        match self.access {
            ConnectionAccess::Read => false,
            ConnectionAccess::ReadWrite => !self.allow_unapproved_delete.unwrap_or(false),
        }
    }

    pub fn effective_allowed_methods(&self) -> Vec<String> {
        if self.allowed_methods.is_empty() {
            match self.access {
                ConnectionAccess::Read => vec!["GET".to_string(), "HEAD".to_string()],
                ConnectionAccess::ReadWrite => vec![
                    "GET".into(),
                    "HEAD".into(),
                    "POST".into(),
                    "PUT".into(),
                    "PATCH".into(),
                    "DELETE".into(),
                ],
            }
        } else {
            self.allowed_methods
                .iter()
                .map(|m| m.trim().to_ascii_uppercase())
                .filter(|m| !m.is_empty())
                .collect()
        }
    }

    pub fn effective_max_response_bytes(&self) -> usize {
        self.max_response_bytes.unwrap_or(DEFAULT_HTTP_MAX_RESPONSE_BYTES)
    }
    pub fn effective_timeout_ms(&self) -> u64 {
        self.timeout_ms.unwrap_or(DEFAULT_CONNECTION_TIMEOUT_MS)
    }
    pub fn effective_max_rows(&self) -> usize {
        self.max_rows.unwrap_or(DEFAULT_SQL_MAX_ROWS)
    }
    pub fn effective_statement_timeout_ms(&self) -> u64 {
        self.statement_timeout_ms.unwrap_or(DEFAULT_SQL_STATEMENT_TIMEOUT_MS)
    }
    pub fn effective_include_globs(&self) -> Vec<String> {
        if self.include.is_empty() {
            vec!["**/*".to_string()]
        } else {
            self.include.clone()
        }
    }
    pub fn effective_max_file_bytes(&self) -> usize {
        self.max_file_bytes.unwrap_or(DEFAULT_FILES_MAX_BYTES)
    }
    pub fn is_adhoc_enabled(&self) -> bool {
        self.kind == ConnectionKind::Sql
            && self.access == ConnectionAccess::Read
            && self.adhoc.as_ref().is_some_and(|a| a.enabled)
    }

    pub fn effective_chunk_config(&self) -> KnowledgeChunkConfig {
        self.chunk.clone().unwrap_or_default()
    }

    pub fn effective_ingest_dir(&self) -> Option<String> {
        if let Some(dir) = self
            .ingest_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(dir.to_string());
        }
        let first = self
            .sources
            .iter()
            .map(|s| s.path.trim())
            .find(|s| !s.is_empty())?;
        Some(
            Path::new(first)
                .join("_ingested")
                .to_string_lossy()
                .to_string(),
        )
    }
}

/// Resolves a workspace-relative or `~/`-expanded directory path cleanly.
pub fn resolve_workspace_or_tilde_path(
    workspace_dir: &Path,
    raw: &str,
) -> Result<PathBuf, String> {
    let expanded = expand_tilde_path(raw.trim())?;
    if expanded.is_absolute() {
        return Ok(expanded);
    }
    if has_parent_escape(raw.trim()) {
        return Err(format!("relative path '{raw}' escapes workspace via '..'"));
    }
    let mut out = workspace_dir.to_path_buf();
    for comp in expanded.components() {
        if comp != std::path::Component::CurDir {
            out.push(comp.as_os_str());
        }
    }
    Ok(out)
}

/// Returns true if `raw` is a workspace-relative source path rather than absolute or `~/`-rooted.
pub fn is_workspace_relative_source_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && !trimmed.starts_with('/')
        && !trimmed.starts_with('~')
        && !Path::new(trimmed).is_absolute()
}

/// Ensures workspace-relative source and ingest directories exist for a knowledge connection.
pub fn ensure_workspace_knowledge_dirs(workspace_dir: &Path, conn: &ConnectionConfig) {
    if conn.kind != ConnectionKind::Knowledge {
        return;
    }
    for src in &conn.sources {
        if is_workspace_relative_source_path(&src.path) && !has_secret_reference(&src.path) {
            if let Ok(dir) = resolve_workspace_or_tilde_path(workspace_dir, &src.path) {
                if !dir.exists() {
                    let _ = std::fs::create_dir_all(&dir);
                }
            }
        }
    }
    if conn.access == ConnectionAccess::ReadWrite {
        if let Some(raw_ingest) = conn.effective_ingest_dir() {
            if is_workspace_relative_source_path(&raw_ingest)
                && !has_secret_reference(&raw_ingest)
            {
                if let Ok(ingest_dir) = resolve_workspace_or_tilde_path(workspace_dir, &raw_ingest)
                {
                    if !ingest_dir.exists() {
                        let _ = std::fs::create_dir_all(&ingest_dir);
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConnectionsYamlFile {
    #[serde(default)]
    pub connections: Vec<ConnectionConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConnectionConfigDiagnostic {
    pub connection_name: String,
    pub severity: DiagnosticSeverity,
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_file: Option<String>,
}

fn read_yaml_or_default<T: Default + DeserializeOwned>(path: &Path) -> Result<T, String> {
    if !path.exists() {
        return Ok(T::default());
    }
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    if raw.trim().is_empty() {
        return Ok(T::default());
    }
    serde_yaml::from_str::<T>(&raw).map_err(|e| format!("invalid {}: {e}", path.display()))
}

fn write_yaml<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    let yaml = serde_yaml::to_string(value)
        .map_err(|e| format!("failed to serialize {}: {e}", path.display()))?;
    std::fs::write(path, yaml).map_err(|e| format!("failed to write {}: {e}", path.display()))
}

fn load_single_connection_file(path: &Path, rel: &str) -> Result<Vec<ConnectionConfig>, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let val: serde_yaml::Value =
        serde_yaml::from_str(&raw).map_err(|e| format!("invalid {}: {e}", path.display()))?;
    let map = val
        .as_mapping()
        .ok_or_else(|| format!("invalid {}: expected YAML mapping", path.display()))?;
    if map.contains_key(serde_yaml::Value::String("connections".to_string())) {
        let mut file: ConnectionsYamlFile = serde_yaml::from_value(val)
            .map_err(|e| format!("invalid {}: {e}", path.display()))?;
        file.connections
            .iter_mut()
            .for_each(|c| c.source_file = Some(rel.to_string()));
        return Ok(file.connections);
    }
    let mut map_owned = map.clone();
    let name_key = serde_yaml::Value::String("name".to_string());
    if !map_owned.contains_key(&name_key)
        && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
    {
        map_owned.insert(name_key, serde_yaml::Value::String(stem.to_string()));
    }
    let mut single: ConnectionConfig =
        serde_yaml::from_value(serde_yaml::Value::Mapping(map_owned))
            .map_err(|e| format!("invalid {}: {e}", path.display()))?;
    single.source_file = Some(rel.to_string());
    Ok(vec![single])
}

pub fn list_connection_yaml_files(workspace_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let main_path = workspace_dir.join(CONNECTIONS_YAML_REL_PATH);
    if main_path.exists() {
        out.push(main_path);
    }
    let dir_path = workspace_dir.join(CONNECTIONS_DIR_REL_PATH);
    if dir_path.is_dir()
        && let Ok(rd) = std::fs::read_dir(&dir_path)
    {
        let mut extras: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|entry| entry.path()))
            .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("yaml"))
            .collect();
        extras.sort();
        out.extend(extras);
    }
    out
}

pub fn parse_connections_yaml(raw_yaml: &str) -> Result<ConnectionsYamlFile, String> {
    if raw_yaml.trim().is_empty() {
        return Ok(ConnectionsYamlFile::default());
    }
    serde_yaml::from_str::<ConnectionsYamlFile>(raw_yaml)
        .map_err(|e| format!("INVALID_CONNECTION_YAML: {e}"))
}

pub fn load_connections_yaml(workspace_dir: &Path) -> Result<ConnectionsYamlFile, String> {
    let mut connections =
        read_yaml_or_default::<ConnectionsYamlFile>(&workspace_dir.join(CONNECTIONS_YAML_REL_PATH))?
            .connections;
    connections
        .iter_mut()
        .for_each(|c| c.source_file = Some(CONNECTIONS_YAML_REL_PATH.to_string()));

    let dir_path = workspace_dir.join(CONNECTIONS_DIR_REL_PATH);
    if dir_path.is_dir() {
        let mut extras: Vec<PathBuf> = std::fs::read_dir(&dir_path)
            .map_err(|e| format!("failed to read {}: {e}", dir_path.display()))?
            .filter_map(|e| e.ok().map(|entry| entry.path()))
            .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("yaml"))
            .collect();
        extras.sort();
        for path in extras {
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("conn.yaml");
            let rel = format!("{CONNECTIONS_DIR_REL_PATH}/{name}");
            connections.extend(load_single_connection_file(&path, &rel)?);
        }
    }
    Ok(ConnectionsYamlFile { connections })
}

pub fn save_connections_main_yaml(
    workspace_dir: &Path,
    connections: &[ConnectionConfig],
) -> Result<(), String> {
    write_yaml(
        &workspace_dir.join(CONNECTIONS_YAML_REL_PATH),
        &ConnectionsYamlFile {
            connections: connections.to_vec(),
        },
    )
}

pub fn upsert_connection_item(
    workspace_dir: &Path,
    conn: ConnectionConfig,
) -> Result<ConnectionsYamlFile, String> {
    let existing = load_connections_yaml(workspace_dir)?;
    let target_name = conn.name.clone();
    if let Some(rel) = existing
        .connections
        .iter()
        .find(|c| c.name == target_name)
        .and_then(|c| c.source_file.clone())
        && rel != CONNECTIONS_YAML_REL_PATH
    {
        let path = workspace_dir.join(&rel);
        let items = load_single_connection_file(&path, &rel)?;
        if items.len() <= 1 {
            write_yaml(&path, &conn)?;
        } else {
            let connections = items
                .into_iter()
                .map(|c| if c.name == target_name { conn.clone() } else { c })
                .collect();
            write_yaml(&path, &ConnectionsYamlFile { connections })?;
        }
        return load_connections_yaml(workspace_dir);
    }

    let main_path = workspace_dir.join(CONNECTIONS_YAML_REL_PATH);
    let mut main = read_yaml_or_default::<ConnectionsYamlFile>(&main_path)?;
    if let Some(slot) = main.connections.iter_mut().find(|c| c.name == target_name) {
        *slot = conn;
    } else {
        main.connections.push(conn);
    }
    write_yaml(&main_path, &main)?;
    load_connections_yaml(workspace_dir)
}

pub fn delete_connection_item(workspace_dir: &Path, name: &str) -> Result<bool, String> {
    let mut removed = false;
    let main_path = workspace_dir.join(CONNECTIONS_YAML_REL_PATH);
    if main_path.exists() {
        let mut main = read_yaml_or_default::<ConnectionsYamlFile>(&main_path)?;
        let before = main.connections.len();
        main.connections.retain(|c| c.name != name);
        if main.connections.len() != before {
            removed = true;
            write_yaml(&main_path, &main)?;
        }
    }
    let dir_path = workspace_dir.join(CONNECTIONS_DIR_REL_PATH);
    if dir_path.is_dir() {
        let mut extras: Vec<PathBuf> = std::fs::read_dir(&dir_path)
            .map_err(|e| format!("failed to read {}: {e}", dir_path.display()))?
            .filter_map(|e| e.ok().map(|entry| entry.path()))
            .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("yaml"))
            .collect();
        extras.sort();
        for path in extras {
            let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("conn.yaml");
            let rel = format!("{CONNECTIONS_DIR_REL_PATH}/{fname}");
            let items = load_single_connection_file(&path, &rel)?;
            if items.iter().any(|c| c.name == name) {
                removed = true;
                let kept: Vec<_> = items.into_iter().filter(|c| c.name != name).collect();
                if kept.is_empty() {
                    std::fs::remove_file(&path)
                        .map_err(|e| format!("failed to delete {}: {e}", path.display()))?;
                } else {
                    write_yaml(&path, &ConnectionsYamlFile { connections: kept })?;
                }
            }
        }
    }
    Ok(removed)
}
