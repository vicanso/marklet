use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex as AsyncMutex;

use crate::config::connections::ConnectionConfig;
use crate::config::models::{ModelConfig, ModelKind};
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::llm::build_provider;

use super::chunker::{chunk_text, parse_knowledge_file, tokenize_for_bm25};
use super::discover::discover_knowledge_files;

static INDEX_LOCKS: OnceLock<StdMutex<HashMap<PathBuf, Arc<AsyncMutex<()>>>>> = OnceLock::new();

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexFailure {
    pub path: String,
    pub error: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexStatus {
    pub state: String,
    pub doc_count: usize,
    pub chunk_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_indexed_at: Option<String>,
    #[serde(default)]
    pub failures: Vec<IndexFailure>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexedFileRecord {
    pub doc_id: String,
    pub rel_path: String,
    pub abs_path: String,
    pub sha256: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexedChunk {
    pub chunk_id: String,
    pub doc_id: String,
    pub path: String,
    pub title: String,
    pub updated_at: String,
    pub text: String,
    #[serde(default)]
    pub tokens: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedding: Option<Vec<f32>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PersistedIndex {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedding_model: Option<String>,
    pub max_chars: usize,
    pub overlap_chars: usize,
    #[serde(default)]
    pub files: BTreeMap<String, IndexedFileRecord>,
    #[serde(default)]
    pub chunks: Vec<IndexedChunk>,
}

pub fn index_lock_for(dir: &Path) -> Arc<AsyncMutex<()>> {
    let map = INDEX_LOCKS.get_or_init(|| StdMutex::new(HashMap::new()));
    let mut guard = map.lock().expect("index lock registry poisoned");
    guard
        .entry(dir.to_path_buf())
        .or_insert_with(|| Arc::new(AsyncMutex::new(())))
        .clone()
}

pub fn index_dir_for(marklet_home: &Path, workspace_id: &str, connection_name: &str) -> PathBuf {
    marklet_home
        .join("indexes")
        .join(sanitize_segment(workspace_id))
        .join(sanitize_segment(connection_name))
}

fn sanitize_segment(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "default".to_string()
    } else {
        cleaned
    }
}

pub fn index_file_path(index_dir: &Path) -> PathBuf {
    index_dir.join("index.json")
}

pub fn status_file_path(index_dir: &Path) -> PathBuf {
    index_dir.join("status.json")
}

pub fn read_index_status(marklet_home: &Path, workspace_id: &str, conn_name: &str) -> IndexStatus {
    let path = status_file_path(&index_dir_for(marklet_home, workspace_id, conn_name));
    if let Ok(raw) = std::fs::read_to_string(&path)
        && let Ok(parsed) = serde_json::from_str::<IndexStatus>(&raw)
    {
        return parsed;
    }
    IndexStatus {
        state: "idle".to_string(),
        ..Default::default()
    }
}

pub fn load_persisted_index(index_dir: &Path) -> Result<Option<PersistedIndex>, String> {
    let path = index_file_path(index_dir);
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("failed to read index {}: {e}", path.display()))?;
    let parsed = serde_json::from_str::<PersistedIndex>(&raw)
        .map_err(|e| format!("invalid index JSON {}: {e}", path.display()))?;
    Ok(Some(parsed))
}

pub async fn reindex_connection(
    marklet_home: &Path,
    workspace_id: &str,
    workspace_dir: &Path,
    conn: &ConnectionConfig,
    models: &BTreeMap<String, ModelConfig>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<IndexStatus, String> {
    let idx_dir = index_dir_for(marklet_home, workspace_id, &conn.name);
    let lock = index_lock_for(&idx_dir);
    let _guard = lock.lock().await;
    reindex_connection_locked(
        &idx_dir,
        workspace_dir,
        conn,
        models,
        resolver,
        redactor,
    )
    .await
}

pub async fn reindex_connection_locked(
    idx_dir: &Path,
    workspace_dir: &Path,
    conn: &ConnectionConfig,
    models: &BTreeMap<String, ModelConfig>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<IndexStatus, String> {
    std::fs::create_dir_all(idx_dir)
        .map_err(|e| format!("failed to create index dir {}: {e}", idx_dir.display()))?;

    let prev = load_persisted_index(idx_dir)?.unwrap_or_default();
    let mut prev_chunks_by_path: HashMap<String, Vec<IndexedChunk>> = HashMap::new();
    for ch in prev.chunks {
        prev_chunks_by_path
            .entry(ch.path.clone())
            .or_default()
            .push(ch);
    }

    let mut running_status = IndexStatus {
        state: "indexing".to_string(),
        doc_count: prev.files.len(),
        chunk_count: prev_chunks_by_path.values().map(Vec::len).sum(),
        last_indexed_at: None,
        failures: Vec::new(),
    };
    let _ = write_json_atomic(&status_file_path(idx_dir), &running_status);

    let embed_model_name = conn
        .embedding_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let embed_provider = match embed_model_name.as_deref() {
        None => None,
        Some(name) => {
            let Some(cfg) = models.get(name) else {
                let err = format!(
                    "knowledge connection `{}` references missing embedding model `{name}`",
                    conn.name
                );
                running_status.state = "error".to_string();
                running_status.failures.push(IndexFailure {
                    path: conn.name.clone(),
                    error: err.clone(),
                });
                let _ = write_json_atomic(&status_file_path(idx_dir), &running_status);
                return Err(err);
            };
            if cfg.kind != ModelKind::Embedding {
                let err = format!(
                    "model `{name}` has kind `chat`, expected `embedding` for `{}`",
                    conn.name
                );
                running_status.state = "error".to_string();
                running_status.failures.push(IndexFailure {
                    path: conn.name.clone(),
                    error: err.clone(),
                });
                let _ = write_json_atomic(&status_file_path(idx_dir), &running_status);
                return Err(err);
            }
            Some(build_provider(cfg, resolver, redactor).map_err(|e| e.to_string())?)
        }
    };

    let chunk_cfg = conn.effective_chunk_config();
    let same_chunk_cfg =
        prev.max_chars == chunk_cfg.max_chars && prev.overlap_chars == chunk_cfg.overlap_chars;
    let same_embed_model = prev.embedding_model.as_deref() == embed_model_name.as_deref();

    let (discovered, mut failures) = discover_knowledge_files(workspace_dir, conn);
    let mut next_files: BTreeMap<String, IndexedFileRecord> = BTreeMap::new();
    let mut next_chunks: Vec<IndexedChunk> = Vec::new();
    let mut embed_indices: Vec<usize> = Vec::new();
    let mut embed_inputs: Vec<String> = Vec::new();

    for item in discovered {
        let bytes = match std::fs::read(&item.abs_path) {
            Ok(b) => b,
            Err(e) => {
                failures.push(IndexFailure {
                    path: item.rel_path,
                    error: format!("failed to read file: {e}"),
                });
                continue;
            }
        };
        let digest = sha256_hex(&bytes);
        if same_chunk_cfg
            && let Some(prev_file) = prev.files.get(&item.rel_path)
            && prev_file.sha256 == digest
        {
            next_files.insert(item.rel_path.clone(), prev_file.clone());
            if let Some(cached_chunks) = prev_chunks_by_path.remove(&item.rel_path) {
                for mut ch in cached_chunks {
                    if embed_provider.is_some() && (!same_embed_model || ch.embedding.is_none()) {
                        ch.embedding = None;
                        embed_indices.push(next_chunks.len());
                        embed_inputs.push(format!("{}\n{}", ch.title, ch.text));
                    } else if embed_provider.is_none() {
                        ch.embedding = None;
                    }
                    next_chunks.push(ch);
                }
            }
            continue;
        }

        let parsed = match parse_knowledge_file(&item.rel_path, &item.abs_path, &bytes) {
            Ok(doc) => doc,
            Err(err) => {
                failures.push(IndexFailure {
                    path: item.rel_path,
                    error: err,
                });
                continue;
            }
        };
        let file_rec = IndexedFileRecord {
            doc_id: parsed.doc_id.clone(),
            rel_path: item.rel_path.clone(),
            abs_path: item.abs_path.to_string_lossy().to_string(),
            sha256: digest,
            title: parsed.title.clone(),
            source_url: parsed.source_url,
            updated_at: parsed.updated_at.clone(),
        };
        next_files.insert(item.rel_path.clone(), file_rec);

        let slices = chunk_text(
            &parsed.doc_id,
            &parsed.body,
            chunk_cfg.max_chars,
            chunk_cfg.overlap_chars,
        );
        for slice in slices {
            let token_source = format!("{}\n{}", parsed.title, slice.text);
            let tokens = tokenize_for_bm25(&token_source);
            let ch = IndexedChunk {
                chunk_id: slice.chunk_id,
                doc_id: parsed.doc_id.clone(),
                path: item.rel_path.clone(),
                title: parsed.title.clone(),
                updated_at: parsed.updated_at.clone(),
                text: slice.text,
                tokens,
                embedding: None,
            };
            if embed_provider.is_some() {
                embed_indices.push(next_chunks.len());
                embed_inputs.push(token_source);
            }
            next_chunks.push(ch);
        }
    }

    if let Some(provider) = embed_provider
        && !embed_inputs.is_empty()
    {
        match provider.embed(&embed_inputs).await {
            Ok(vecs) => {
                for (slot_idx, vec) in embed_indices.into_iter().zip(vecs.into_iter()) {
                    if let Some(chunk) = next_chunks.get_mut(slot_idx) {
                        chunk.embedding = Some(vec);
                    }
                }
            }
            Err(e) => {
                let err = format!("embedding generation failed: {e}");
                let mut err_failures = failures;
                err_failures.push(IndexFailure {
                    path: embed_model_name.clone().unwrap_or_default(),
                    error: err.clone(),
                });
                let err_status = IndexStatus {
                    state: "error".to_string(),
                    doc_count: next_files.len(),
                    chunk_count: next_chunks.len(),
                    last_indexed_at: Some(Utc::now().to_rfc3339()),
                    failures: err_failures,
                };
                let _ = write_json_atomic(&status_file_path(idx_dir), &err_status);
                return Err(err);
            }
        }
    }

    let persisted = PersistedIndex {
        version: 1,
        embedding_model: embed_model_name,
        max_chars: chunk_cfg.max_chars,
        overlap_chars: chunk_cfg.overlap_chars,
        files: next_files,
        chunks: next_chunks,
    };
    write_json_atomic(&index_file_path(idx_dir), &persisted)?;

    let status = IndexStatus {
        state: "idle".to_string(),
        doc_count: persisted.files.len(),
        chunk_count: persisted.chunks.len(),
        last_indexed_at: Some(Utc::now().to_rfc3339()),
        failures,
    };
    write_json_atomic(&status_file_path(idx_dir), &status)?;
    Ok(status)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn write_json_atomic<T: Serialize>(path: &Path, val: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    let encoded =
        serde_json::to_string(val).map_err(|e| format!("JSON serialization error: {e}"))?;
    std::fs::write(&tmp, encoded)
        .map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path)
        .map_err(|e| format!("failed to rename {} -> {}: {e}", tmp.display(), path.display()))
}
