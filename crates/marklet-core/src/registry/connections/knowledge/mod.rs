pub mod chunker;
mod discover;
pub mod docs;
pub mod index;
pub mod pdf;
pub mod search;

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::connections::{
    ensure_workspace_knowledge_dirs, is_workspace_relative_source_path,
    resolve_workspace_or_tilde_path, ConnectionConfig,
};
use crate::config::models::{ModelConfig, ModelKind};
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::llm::build_active_provider;
use crate::registry::ToolExecOutcome;

use super::{ConnectionToolOp, SourceRecord, ToolCallCollector};
use index::{
    index_dir_for, index_lock_for, load_cached_index, reindex_connection_locked,
};
use search::rank_cached_chunks;

pub use docs::{
    delete_knowledge_document, upsert_knowledge_document, validate_doc_id, KnowledgeDeleteResult,
    KnowledgeUpsertInput, KnowledgeUpsertResult,
};
pub use index::{
    index_dir_for as knowledge_index_dir, read_index_status, reindex_connection, IndexFailure,
    IndexStatus,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnowledgeSearchHit {
    pub source_id: String,
    pub doc_id: String,
    pub path: String,
    pub title: String,
    pub chunk_id: String,
    pub score: f64,
    pub updated_at: String,
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnowledgeSearchResult {
    pub hits: Vec<KnowledgeSearchHit>,
    pub total_hits: usize,
}

pub fn search_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "query": { "type": "string", "description": "Natural language or keyword search query" },
            "top_k": { "type": "integer", "minimum": 1, "maximum": 20, "description": "Maximum results (default 5, clamped 1..=20)" },
            "path_prefix": { "type": "string", "description": "Optional path prefix filter" }
        },
        "required": ["query"],
        "additionalProperties": false
    })
}

pub fn upsert_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "doc_id": { "type": "string", "description": "Document ID matching ^[a-zA-Z0-9_-]{1,96}$" },
            "title": { "type": "string", "description": "Document title" },
            "content": { "type": "string", "description": "Markdown document body" },
            "source_url": { "type": "string", "description": "Optional canonical URL for attribution" }
        },
        "required": ["doc_id", "title", "content"],
        "additionalProperties": false
    })
}

pub fn delete_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "doc_id": { "type": "string", "description": "Ingested document ID to remove" }
        },
        "required": ["doc_id"],
        "additionalProperties": false
    })
}

/// Searches a knowledge connection, lazily building its index if not yet persisted,
/// optionally emitting one `SourceRecord` per returned hit.
#[allow(clippy::too_many_arguments)]
pub async fn search_knowledge(
    marklet_home: &Path,
    workspace_id: &str,
    workspace_dir: &Path,
    conn: &ConnectionConfig,
    models: &BTreeMap<String, ModelConfig>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    query: &str,
    top_k: Option<usize>,
    path_prefix: Option<&str>,
    source_collector: Option<&ToolCallCollector>,
) -> Result<KnowledgeSearchResult, String> {
    let trimmed_query = query.trim();
    let k = top_k.unwrap_or(5).clamp(1, 20);
    if trimmed_query.is_empty() {
        return Ok(KnowledgeSearchResult {
            hits: Vec::new(),
            total_hits: 0,
        });
    }

    let idx_dir = index_dir_for(marklet_home, workspace_id, &conn.name);
    let cached_idx = match load_cached_index(&idx_dir)? {
        Some(cached) => cached,
        None => {
            let lock = index_lock_for(&idx_dir);
            let _guard = lock.lock().await;
            match load_cached_index(&idx_dir)? {
                Some(existing) => existing,
                None => {
                    reindex_connection_locked(
                        &idx_dir,
                        workspace_dir,
                        conn,
                        models,
                        resolver,
                        redactor,
                    )
                    .await?;
                    match load_cached_index(&idx_dir)? {
                        Some(built) => built,
                        None => std::sync::Arc::new(
                            index::CachedKnowledgeIndex::from_persisted(Default::default()),
                        ),
                    }
                }
            }
        }
    };

    let query_vec = if let Some(model_name) = conn
        .embedding_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let cfg = models.get(model_name).ok_or_else(|| {
            format!(
                "knowledge connection `{}` references missing embedding model `{model_name}`",
                conn.name
            )
        })?;
        let provider = build_active_provider(model_name, cfg, resolver, redactor).map_err(|e| e.to_string())?;
        let vecs = provider
            .embed(&[trimmed_query.to_string()])
            .await
            .map_err(|e| format!("embedding query failed: {e}"))?;
        vecs.into_iter().next()
    } else {
        None
    };

    let ranked = rank_cached_chunks(&cached_idx, trimmed_query, query_vec.as_deref(), k, path_prefix);
    let mut hits = Vec::with_capacity(ranked.len());
    for item in ranked {
        let title = redactor.redact_str(&item.chunk.title);
        let snippet = redactor.redact_str(&item.snippet);
        let score = (item.score * 1_000_000.0).round() / 1_000_000.0;
        let source_id = if let Some(collector) = source_collector {
            collector.emit_source(SourceRecord {
                kind: "knowledge".to_string(),
                connection: Some(conn.name.clone()),
                doc_id: Some(item.chunk.doc_id.clone()),
                path: Some(item.chunk.path.clone()),
                chunk_id: Some(item.chunk.chunk_id.clone()),
                title: Some(title.clone()),
                snippet: Some(snippet.clone()),
                score: Some(score),
                updated_at: Some(item.chunk.updated_at.clone()),
                ..Default::default()
            })
        } else {
            String::new()
        };
        hits.push(KnowledgeSearchHit {
            source_id,
            doc_id: item.chunk.doc_id.clone(),
            path: item.chunk.path.clone(),
            title,
            chunk_id: item.chunk.chunk_id.clone(),
            score,
            updated_at: item.chunk.updated_at.clone(),
            snippet,
        });
    }

    let total_hits = hits.len();
    Ok(KnowledgeSearchResult { hits, total_hits })
}

#[allow(clippy::too_many_arguments)]
pub async fn execute_knowledge_tool(
    op: &ConnectionToolOp,
    conn: &ConnectionConfig,
    args: Value,
    marklet_home: &Path,
    workspace_id: &str,
    workspace_dir: &Path,
    models: &BTreeMap<String, ModelConfig>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    collector: &ToolCallCollector,
) -> ToolExecOutcome {
    match op {
        ConnectionToolOp::KnowledgeSearch => {
            let Some(query) = args.get("query").and_then(|v| v.as_str()) else {
                return ToolExecOutcome::Error("missing required field `query`".to_string());
            };
            let top_k = args
                .get("top_k")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            let path_prefix = args.get("path_prefix").and_then(|v| v.as_str());
            match search_knowledge(
                marklet_home,
                workspace_id,
                workspace_dir,
                conn,
                models,
                resolver,
                redactor,
                query,
                top_k,
                path_prefix,
                Some(collector),
            )
            .await
            {
                Ok(res) => ToolExecOutcome::Success(json!(res).to_string()),
                Err(err) => ToolExecOutcome::Error(err),
            }
        }
        ConnectionToolOp::KnowledgeUpsert => {
            let parsed: KnowledgeUpsertInput = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => {
                    return ToolExecOutcome::Error(format!("invalid upsert arguments: {e}"));
                }
            };
            match upsert_knowledge_document(
                marklet_home,
                workspace_id,
                workspace_dir,
                conn,
                models,
                resolver,
                redactor,
                parsed,
            )
            .await
            {
                Ok(res) => ToolExecOutcome::Success(json!(res).to_string()),
                Err(err) => ToolExecOutcome::Error(err),
            }
        }
        ConnectionToolOp::KnowledgeDelete => {
            let Some(doc_id) = args.get("doc_id").and_then(|v| v.as_str()) else {
                return ToolExecOutcome::Error("missing required field `doc_id`".to_string());
            };
            match delete_knowledge_document(
                marklet_home,
                workspace_id,
                workspace_dir,
                conn,
                models,
                resolver,
                redactor,
                doc_id,
            )
            .await
            {
                Ok(res) => ToolExecOutcome::Success(json!(res).to_string()),
                Err(err) => ToolExecOutcome::Error(err),
            }
        }
        _ => ToolExecOutcome::Error("unsupported operation for knowledge connection".to_string()),
    }
}

pub async fn test_knowledge_connection(
    workspace_dir: &Path,
    conn: &ConnectionConfig,
    models: &BTreeMap<String, ModelConfig>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<Value, String> {
    if conn.sources.is_empty() {
        return Err(format!(
            "knowledge connection `{}` has no configured sources",
            conn.name
        ));
    }
    ensure_workspace_knowledge_dirs(workspace_dir, conn);
    let mut existing_dirs = 0usize;
    for src in &conn.sources {
        let dir = resolve_workspace_or_tilde_path(workspace_dir, &src.path)?;
        if !dir.exists() && is_workspace_relative_source_path(&src.path) {
            existing_dirs += 1;
            continue;
        }
        if !dir.is_dir() {
            return Err(format!(
                "source directory `{}` does not exist or is not a directory",
                dir.display()
            ));
        }
        existing_dirs += 1;
    }

    if let Some(model_name) = conn
        .embedding_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let cfg = models
            .get(model_name)
            .ok_or_else(|| format!("embedding model `{model_name}` not found"))?;
        if cfg.kind != ModelKind::Embedding {
            return Err(format!(
                "model `{model_name}` must have kind `embedding`, not `chat`"
            ));
        }
        let provider = build_active_provider(model_name, cfg, resolver, redactor).map_err(|e| e.to_string())?;
        provider
            .test_connection()
            .await
            .map_err(|e| e.to_string())?;
    }

    Ok(json!({
        "ok": true,
        "kind": "knowledge",
        "sources": existing_dirs,
        "embedding_model": conn.embedding_model,
        "message": format!("knowledge connection `{}` ready ({existing_dirs} source dirs)", conn.name)
    }))
}
