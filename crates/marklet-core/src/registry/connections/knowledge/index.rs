use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::time::SystemTime;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex as AsyncMutex;

use crate::config::connections::ConnectionConfig;
use crate::config::models::{ModelConfig, ModelKind};
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::llm::build_active_provider;

use super::chunker::{chunk_text, parse_knowledge_file, tokenize_for_bm25};
use super::discover::discover_knowledge_files;

static INDEX_LOCKS: OnceLock<StdMutex<HashMap<PathBuf, Arc<AsyncMutex<()>>>>> = OnceLock::new();
const KNOWLEDGE_INDEX_CACHE_CAP: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
struct IndexFileStamp {
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    dev_ino: (u64, u64),
}

impl IndexFileStamp {
    fn from_path(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self {
            modified: meta.modified().ok(),
            len: meta.len(),
            #[cfg(unix)]
            dev_ino: {
                use std::os::unix::fs::MetadataExt;
                (meta.dev(), meta.ino())
            },
        })
    }
}

/// In-memory knowledge index paired with precomputed BM25 postings and embedding L2 norms.
pub struct CachedKnowledgeIndex {
    pub index: PersistedIndex,
    pub doc_lens: Vec<f64>,
    pub avg_dl: f64,
    pub postings: HashMap<String, Vec<(usize, u32)>>,
    pub embedding_norms: Vec<f64>,
}

impl CachedKnowledgeIndex {
    pub fn from_persisted(mut index: PersistedIndex) -> Self {
        let n = index.chunks.len();
        let mut doc_lens = Vec::with_capacity(n);
        let mut total_tokens = 0usize;
        let mut postings: HashMap<String, Vec<(usize, u32)>> = HashMap::new();
        let mut embedding_norms = Vec::with_capacity(n);

        for (chunk_idx, ch) in index.chunks.iter_mut().enumerate() {
            let tokens = std::mem::take(&mut ch.tokens);
            let dl = tokens.len();
            doc_lens.push(dl as f64);
            total_tokens += dl;

            let mut term_counts: HashMap<String, u32> = HashMap::new();
            for tok in tokens {
                *term_counts.entry(tok).or_insert(0) += 1;
            }
            for (term, tf) in term_counts {
                postings
                    .entry(term)
                    .or_default()
                    .push((chunk_idx, tf));
            }

            let norm = ch
                .embedding
                .as_deref()
                .map(|vec| {
                    vec.iter()
                        .map(|x| {
                            let f = f64::from(*x);
                            f * f
                        })
                        .sum::<f64>()
                        .sqrt()
                })
                .unwrap_or(0.0);
            embedding_norms.push(norm);
        }
        // Per-file manifest is not queried from the in-memory search cache, and tokens
        // have already been folded into `doc_lens` and `postings`.
        index.files.clear();
        for list in postings.values_mut() {
            list.shrink_to_fit();
        }
        postings.shrink_to_fit();

        let avg_dl = if n == 0 {
            1.0
        } else {
            (total_tokens as f64 / n as f64).max(1.0)
        };

        Self {
            index,
            doc_lens,
            avg_dl,
            postings,
            embedding_norms,
        }
    }
}

struct KnowledgeCacheEntry {
    stamp: IndexFileStamp,
    cached: Arc<CachedKnowledgeIndex>,
    last_access_seq: u64,
}

#[derive(Default)]
struct KnowledgeCacheState {
    seq: u64,
    entries: HashMap<PathBuf, KnowledgeCacheEntry>,
}

impl KnowledgeCacheState {
    fn next_seq(&mut self) -> u64 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }

    fn get_if_fresh(&mut self, index_dir: &Path, stamp: &IndexFileStamp) -> Option<Arc<CachedKnowledgeIndex>> {
        let matches = self
            .entries
            .get(index_dir)
            .is_some_and(|e| &e.stamp == stamp);
        if !matches {
            return None;
        }
        let seq = self.next_seq();
        let entry = self.entries.get_mut(index_dir)?;
        entry.last_access_seq = seq;
        Some(Arc::clone(&entry.cached))
    }

    fn insert(&mut self, index_dir: &Path, stamp: IndexFileStamp, cached: Arc<CachedKnowledgeIndex>) {
        if !self.entries.contains_key(index_dir) {
            while self.entries.len() >= KNOWLEDGE_INDEX_CACHE_CAP {
                if let Some(victim) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, entry)| entry.last_access_seq)
                    .map(|(k, _)| k.clone())
                {
                    self.entries.remove(&victim);
                } else {
                    break;
                }
            }
        }
        let seq = self.next_seq();
        self.entries.insert(
            index_dir.to_path_buf(),
            KnowledgeCacheEntry {
                stamp,
                cached,
                last_access_seq: seq,
            },
        );
    }
}

fn knowledge_index_cache() -> &'static StdMutex<KnowledgeCacheState> {
    static CACHE: OnceLock<StdMutex<KnowledgeCacheState>> = OnceLock::new();
    CACHE.get_or_init(|| StdMutex::new(KnowledgeCacheState::default()))
}

fn cache_store_index(index_dir: &Path, stamp: IndexFileStamp, cached: Arc<CachedKnowledgeIndex>) {
    if let Ok(mut guard) = knowledge_index_cache().lock() {
        guard.insert(index_dir, stamp, cached);
    }
}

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

/// Loads the knowledge index using a file-stamp cache to skip JSON re-reads and precompute BM25 postings.
pub fn load_cached_index(index_dir: &Path) -> Result<Option<Arc<CachedKnowledgeIndex>>, String> {
    let path = index_file_path(index_dir);
    let Some(stamp) = IndexFileStamp::from_path(&path) else {
        if let Ok(mut guard) = knowledge_index_cache().lock() {
            guard.entries.remove(index_dir);
        }
        return Ok(None);
    };

    if let Ok(mut guard) = knowledge_index_cache().lock()
        && let Some(cached) = guard.get_if_fresh(index_dir, &stamp)
    {
        return Ok(Some(cached));
    }

    let Some(parsed) = load_persisted_index(index_dir)? else {
        return Ok(None);
    };
    let latest_stamp = IndexFileStamp::from_path(&path).unwrap_or(stamp);
    let arc = Arc::new(CachedKnowledgeIndex::from_persisted(parsed));
    cache_store_index(index_dir, latest_stamp, Arc::clone(&arc));
    Ok(Some(arc))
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
    reindex_connection_boxed(
        marklet_home,
        workspace_id,
        workspace_dir,
        conn,
        models,
        resolver,
        redactor,
    )
    .await
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn reindex_connection_boxed<'a>(
    marklet_home: &'a Path,
    workspace_id: &'a str,
    workspace_dir: &'a Path,
    conn: &'a ConnectionConfig,
    models: &'a BTreeMap<String, ModelConfig>,
    resolver: &'a SecretResolver,
    redactor: &'a SecretRedactor,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<IndexStatus, String>> + Send + 'a>> {
    Box::pin(reindex_connection_inner(
        marklet_home,
        workspace_id,
        workspace_dir,
        conn,
        models,
        resolver,
        redactor,
    ))
}

async fn reindex_connection_inner(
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
    reindex_connection_locked_boxed(idx_dir, workspace_dir, conn, models, resolver, redactor).await
}

#[inline(never)]
fn reindex_connection_locked_boxed<'a>(
    idx_dir: &'a Path,
    workspace_dir: &'a Path,
    conn: &'a ConnectionConfig,
    models: &'a BTreeMap<String, ModelConfig>,
    resolver: &'a SecretResolver,
    redactor: &'a SecretRedactor,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<IndexStatus, String>> + Send + 'a>> {
    Box::pin(reindex_connection_locked_inner(
        idx_dir,
        workspace_dir,
        conn,
        models,
        resolver,
        redactor,
    ))
}

async fn reindex_connection_locked_inner(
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
            Some(build_active_provider(name, cfg, resolver, redactor).map_err(|e| e.to_string())?)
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
    let doc_count = persisted.files.len();
    let chunk_count = persisted.chunks.len();
    let idx_file = index_file_path(idx_dir);
    write_json_atomic(&idx_file, &persisted)?;
    if let Some(stamp) = IndexFileStamp::from_path(&idx_file) {
        let cached = Arc::new(CachedKnowledgeIndex::from_persisted(persisted));
        cache_store_index(idx_dir, stamp, cached);
    }

    let status = IndexStatus {
        state: "idle".to_string(),
        doc_count,
        chunk_count,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_persisted_drops_redundant_tokens_and_files() {
        let mut files = BTreeMap::new();
        files.insert(
            "a.md".into(),
            IndexedFileRecord {
                doc_id: "d1".into(),
                rel_path: "a.md".into(),
                abs_path: "/tmp/a.md".into(),
                sha256: "abc".into(),
                title: "Doc A".into(),
                source_url: None,
                updated_at: "2026-01-01".into(),
            },
        );
        let index = PersistedIndex {
            version: 1,
            embedding_model: None,
            max_chars: 1000,
            overlap_chars: 100,
            files,
            chunks: vec![IndexedChunk {
                chunk_id: "c1".into(),
                doc_id: "d1".into(),
                path: "a.md".into(),
                title: "Doc A".into(),
                updated_at: "2026-01-01".into(),
                text: "hello world".into(),
                tokens: vec!["hello".into(), "world".into()],
                embedding: Some(vec![3.0, 4.0]),
            }],
        };

        let cached = CachedKnowledgeIndex::from_persisted(index);
        assert!(cached.index.files.is_empty());
        assert!(cached.index.chunks[0].tokens.is_empty());
        assert_eq!(cached.doc_lens, vec![2.0]);
        assert_eq!(cached.postings.get("hello").map(Vec::as_slice), Some(&[(0, 1)][..]));
        assert!((cached.embedding_norms[0] - 5.0).abs() < 1e-12);
    }

    #[test]
    fn cache_state_evicts_single_lru_entry() {
        let mut state = KnowledgeCacheState::default();
        let stamp = IndexFileStamp {
            modified: None,
            len: 10,
            #[cfg(unix)]
            dev_ino: (1, 1),
        };
        let empty = Arc::new(CachedKnowledgeIndex::from_persisted(PersistedIndex::default()));

        for i in 0..KNOWLEDGE_INDEX_CACHE_CAP {
            let p = PathBuf::from(format!("/tmp/idx_{i}"));
            state.insert(&p, stamp.clone(), Arc::clone(&empty));
        }
        // Touch idx_0 so idx_1 becomes the least-recently-used entry.
        assert!(state.get_if_fresh(&PathBuf::from("/tmp/idx_0"), &stamp).is_some());

        let extra = PathBuf::from("/tmp/idx_extra");
        state.insert(&extra, stamp.clone(), Arc::clone(&empty));

        assert_eq!(state.entries.len(), KNOWLEDGE_INDEX_CACHE_CAP);
        assert!(state.entries.contains_key(&PathBuf::from("/tmp/idx_0")));
        assert!(!state.entries.contains_key(&PathBuf::from("/tmp/idx_1")));
        assert!(state.entries.contains_key(&extra));
    }
}
