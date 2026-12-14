use std::collections::BTreeMap;
use std::path::Path;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::connections::{
    resolve_workspace_or_tilde_path, ConnectionAccess, ConnectionConfig,
};
use crate::config::models::ModelConfig;
use crate::config::secrets::{SecretRedactor, SecretResolver};

use super::index::{index_dir_for, index_lock_for, load_cached_index, reindex_connection_locked};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnowledgeUpsertInput {
    pub doc_id: String,
    pub title: String,
    pub content: String,
    #[serde(default)]
    pub source_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnowledgeUpsertResult {
    pub doc_id: String,
    pub path: String,
    pub chunks_indexed: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnowledgeDeleteResult {
    pub deleted: bool,
}

pub fn validate_doc_id(doc_id: &str) -> Result<(), String> {
    let valid = !doc_id.is_empty()
        && doc_id.len() <= 96
        && doc_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if valid {
        Ok(())
    } else {
        Err(format!(
            "invalid_doc_id: doc_id `{doc_id}` must match ^[a-zA-Z0-9_-]{{1,96}}$"
        ))
    }
}

/// Writes or replaces `<ingest_dir>/<doc_id>.md` with YAML frontmatter and reindexes synchronously.
#[allow(clippy::too_many_arguments)]
pub async fn upsert_knowledge_document(
    marklet_home: &Path,
    workspace_id: &str,
    workspace_dir: &Path,
    conn: &ConnectionConfig,
    models: &BTreeMap<String, ModelConfig>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    input: KnowledgeUpsertInput,
) -> Result<KnowledgeUpsertResult, String> {
    if conn.access != ConnectionAccess::ReadWrite {
        return Err(format!(
            "connection_read_only: knowledge connection `{}` requires access: read_write for upsert",
            conn.name
        ));
    }
    let doc_id = input.doc_id.trim().to_string();
    validate_doc_id(&doc_id)?;

    let raw_ingest = conn.effective_ingest_dir().ok_or_else(|| {
        format!(
            "invalid_knowledge_config: knowledge connection `{}` has no ingest_dir or sources",
            conn.name
        )
    })?;
    let ingest_dir = resolve_workspace_or_tilde_path(workspace_dir, &raw_ingest)?;
    std::fs::create_dir_all(&ingest_dir)
        .map_err(|e| format!("failed to create ingest_dir {}: {e}", ingest_dir.display()))?;

    let target = ingest_dir.join(format!("{doc_id}.md"));
    let updated_at = Utc::now().to_rfc3339();
    let fm = crate::config::yaml_util::to_yaml_string_from_json(&json!({
        "doc_id": doc_id,
        "title": input.title.trim(),
        "source_url": input.source_url.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        "updated_at": updated_at,
    }))
    .map_err(|e| format!("failed to serialize frontmatter: {e}"))?;
    let fm_clean = fm.strip_prefix("---\n").unwrap_or(&fm).trim_end();
    let rendered = format!("---\n{fm_clean}\n---\n\n{}\n", input.content.trim_end());
    std::fs::write(&target, rendered)
        .map_err(|e| format!("failed to write {}: {e}", target.display()))?;

    let idx_dir = index_dir_for(marklet_home, workspace_id, &conn.name);
    let lock = index_lock_for(&idx_dir);
    let _guard = lock.lock().await;
    reindex_connection_locked(&idx_dir, workspace_dir, conn, models, resolver, redactor).await?;

    let rel_path = target
        .strip_prefix(workspace_dir)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| target.to_string_lossy().to_string());
    let chunks_indexed = load_cached_index(&idx_dir)?
        .map(|cached| cached.index.chunks.iter().filter(|c| c.doc_id == doc_id).count())
        .unwrap_or(0);

    Ok(KnowledgeUpsertResult {
        doc_id,
        path: rel_path,
        chunks_indexed,
    })
}

/// Deletes `<ingest_dir>/<doc_id>.md` if present and synchronously reindexes to purge its chunks.
#[allow(clippy::too_many_arguments)]
pub async fn delete_knowledge_document(
    marklet_home: &Path,
    workspace_id: &str,
    workspace_dir: &Path,
    conn: &ConnectionConfig,
    models: &BTreeMap<String, ModelConfig>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    raw_doc_id: &str,
) -> Result<KnowledgeDeleteResult, String> {
    if conn.access != ConnectionAccess::ReadWrite {
        return Err(format!(
            "connection_read_only: knowledge connection `{}` requires access: read_write for delete",
            conn.name
        ));
    }
    let doc_id = raw_doc_id.trim();
    validate_doc_id(doc_id)?;

    let raw_ingest = conn.effective_ingest_dir().ok_or_else(|| {
        format!(
            "invalid_knowledge_config: knowledge connection `{}` has no ingest_dir or sources",
            conn.name
        )
    })?;
    let ingest_dir = resolve_workspace_or_tilde_path(workspace_dir, &raw_ingest)?;
    let target = ingest_dir.join(format!("{doc_id}.md"));
    let deleted = if target.exists() {
        std::fs::remove_file(&target)
            .map_err(|e| format!("failed to remove {}: {e}", target.display()))?;
        true
    } else {
        false
    };

    let idx_dir = index_dir_for(marklet_home, workspace_id, &conn.name);
    let lock = index_lock_for(&idx_dir);
    let _guard = lock.lock().await;
    reindex_connection_locked(&idx_dir, workspace_dir, conn, models, resolver, redactor).await?;

    Ok(KnowledgeDeleteResult { deleted })
}
