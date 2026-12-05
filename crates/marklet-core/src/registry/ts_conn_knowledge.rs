use std::time::Instant;

use serde_json::{json, Value};

use crate::config::connections::ConnectionConfig;

use super::connections::knowledge::{
    delete_knowledge_document, search_knowledge, upsert_knowledge_document, KnowledgeUpsertInput,
};
use super::connections::{emit_connection_call_with_handle, emit_source_with_state, ConnectionCallRecord, SourceRecord};
use super::ts_conn::SandboxBridgeDeps;

fn ok_json(val: Value) -> String {
    json!({ "ok": true, "data": val }).to_string()
}

fn err_json(msg: &str) -> String {
    json!({ "ok": false, "error": msg }).to_string()
}

pub(super) fn handle_knowledge_conn_call(
    deps: &SandboxBridgeDeps,
    conn: &ConnectionConfig,
    op: &str,
    req: &Value,
    t0: Instant,
) -> Option<String> {
    match op {
        "search" => {
            let Some(query) = req.get("query").and_then(|v| v.as_str()) else {
                return Some(err_json("validation_error: query is required"));
            };
            let top_k = req
                .get("topK")
                .or_else(|| req.get("top_k"))
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            let path_prefix = req
                .get("pathPrefix")
                .or_else(|| req.get("path_prefix"))
                .and_then(|v| v.as_str());
            let mut res = match deps.rt_handle.block_on(search_knowledge(
                &deps.marklet_home,
                &deps.workspace_id,
                &deps.workspace_dir,
                conn,
                &deps.models,
                &deps.resolver,
                &deps.redactor,
                query,
                top_k,
                path_prefix,
                false,
            )) {
                Ok(r) => r,
                Err(e) => return Some(err_json(&deps.redactor.redact_str(&e))),
            };
            let mut first_source_id = None;
            let mut camel_hits = Vec::with_capacity(res.hits.len());
            for hit in &mut res.hits {
                let source_id = emit_source_with_state(
                    SourceRecord {
                        kind: "knowledge".to_string(),
                        connection: Some(conn.name.clone()),
                        doc_id: Some(hit.doc_id.clone()),
                        path: Some(hit.path.clone()),
                        chunk_id: Some(hit.chunk_id.clone()),
                        title: Some(hit.title.clone()),
                        snippet: Some(hit.snippet.clone()),
                        score: Some(hit.score),
                        updated_at: Some(hit.updated_at.clone()),
                        ..Default::default()
                    },
                    deps.run_state.as_ref(),
                    deps.call_sources.as_ref(),
                );
                if first_source_id.is_none() {
                    first_source_id = Some(source_id.clone());
                }
                camel_hits.push(json!({
                    "sourceId": source_id,
                    "docId": hit.doc_id,
                    "path": hit.path,
                    "title": hit.title,
                    "chunkId": hit.chunk_id,
                    "score": hit.score,
                    "updatedAt": hit.updated_at,
                    "snippet": hit.snippet,
                }));
            }
            emit_connection_call_with_handle(
                deps.connection_calls.as_ref(),
                ConnectionCallRecord {
                    connection: conn.name.clone(),
                    operation: "knowledge.search".to_string(),
                    detail: Some(query.to_string()),
                    source_id: first_source_id,
                    duration_ms: t0.elapsed().as_millis() as u64,
                },
            );
            Some(ok_json(json!({
                "hits": camel_hits,
                "totalHits": res.total_hits,
            })))
        }
        "upsert" => {
            if deps.force_read_only {
                return Some(err_json(
                    "panel_read_only_connection: Workspace Panel knowledge connections are read-only",
                ));
            }
            if let Some(eb) = &deps.eval_sandbox {
                let redacted_args = deps.redactor.redact_json(req);
                eb.record_intercepted_call(format!("{}.upsert", conn.name), redacted_args);
                return Some(ok_json(json!({ "marklet_eval_blocked": true })));
            }
            let Some(doc_id) = req
                .get("docId")
                .or_else(|| req.get("doc_id"))
                .and_then(|v| v.as_str())
            else {
                return Some(err_json("validation_error: docId is required"));
            };
            let Some(title) = req.get("title").and_then(|v| v.as_str()) else {
                return Some(err_json("validation_error: title is required"));
            };
            let Some(content) = req.get("content").and_then(|v| v.as_str()) else {
                return Some(err_json("validation_error: content is required"));
            };
            let source_url = req
                .get("sourceUrl")
                .or_else(|| req.get("source_url"))
                .and_then(|v| v.as_str())
                .map(ToString::to_string);
            let res = match deps.rt_handle.block_on(upsert_knowledge_document(
                &deps.marklet_home,
                &deps.workspace_id,
                &deps.workspace_dir,
                conn,
                &deps.models,
                &deps.resolver,
                &deps.redactor,
                KnowledgeUpsertInput {
                    doc_id: doc_id.to_string(),
                    title: title.to_string(),
                    content: content.to_string(),
                    source_url,
                },
            )) {
                Ok(r) => r,
                Err(e) => return Some(err_json(&deps.redactor.redact_str(&e))),
            };
            emit_connection_call_with_handle(
                deps.connection_calls.as_ref(),
                ConnectionCallRecord {
                    connection: conn.name.clone(),
                    operation: "knowledge.upsert".to_string(),
                    detail: Some(res.doc_id.clone()),
                    source_id: None,
                    duration_ms: t0.elapsed().as_millis() as u64,
                },
            );
            Some(ok_json(json!({
                "docId": res.doc_id,
                "path": res.path,
                "chunksIndexed": res.chunks_indexed,
            })))
        }
        "delete" => {
            if deps.force_read_only {
                return Some(err_json(
                    "panel_read_only_connection: Workspace Panel knowledge connections are read-only",
                ));
            }
            if let Some(eb) = &deps.eval_sandbox {
                let redacted_args = deps.redactor.redact_json(req);
                eb.record_intercepted_call(format!("{}.delete", conn.name), redacted_args);
                return Some(ok_json(json!({ "marklet_eval_blocked": true })));
            }
            let Some(doc_id) = req
                .get("docId")
                .or_else(|| req.get("doc_id"))
                .and_then(|v| v.as_str())
            else {
                return Some(err_json("validation_error: docId is required"));
            };
            let res = match deps.rt_handle.block_on(delete_knowledge_document(
                &deps.marklet_home,
                &deps.workspace_id,
                &deps.workspace_dir,
                conn,
                &deps.models,
                &deps.resolver,
                &deps.redactor,
                doc_id,
            )) {
                Ok(r) => r,
                Err(e) => return Some(err_json(&deps.redactor.redact_str(&e))),
            };
            emit_connection_call_with_handle(
                deps.connection_calls.as_ref(),
                ConnectionCallRecord {
                    connection: conn.name.clone(),
                    operation: "knowledge.delete".to_string(),
                    detail: Some(doc_id.to_string()),
                    source_id: None,
                    duration_ms: t0.elapsed().as_millis() as u64,
                },
            );
            Some(ok_json(json!({ "deleted": res.deleted })))
        }
        _ => None,
    }
}
