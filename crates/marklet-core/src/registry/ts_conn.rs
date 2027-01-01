use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use rquickjs::{Ctx, Function, Result as QjsResult};
use serde_json::{json, Map, Value};

use crate::config::connections::{ConnectionAccess, ConnectionConfig, ConnectionKind};
use crate::config::kv_cache::{resolve_effective_kv_cache, EffectiveKvCacheConfig};
use crate::config::models::ModelConfig;
use crate::config::preferences::load_preferences_with_status;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::sql_check::{validate_sql_ast, SqlAstError};
use crate::config::workflow::parse_kv_ttl_ms;
use crate::config::workspace::WorkspaceConfig;
use crate::store::kv_engine::{kv_engine_delete, kv_engine_get, kv_engine_set};
use crate::store::turso::tool_kv::{serialize_kv_value, validate_kv_key, KvScope, KvSetOptions};
use crate::store::turso::TursoStore;
use crate::widgets::WidgetCardSpec;

use super::connections::files::{
    files_append_raw, files_delete_raw, files_list_raw, files_move_raw, files_read_raw,
    files_write_raw,
};
use super::connections::http::execute_http_raw;
use super::connections::sql::execute_sql_raw;
use super::connections::{ConnectionCallRecord, SourceRecord, ToolCallCollector};
use super::ports::ToolSandboxPort;
use super::ts_conn_knowledge::handle_knowledge_conn_call;

#[derive(Clone)]
pub struct SandboxBridgeDeps {
    pub tool_name: String,
    pub tool_require_approval: bool,
    pub declared_connections: HashSet<String>,
    pub force_read_only: bool,
    pub connections: BTreeMap<String, ConnectionConfig>,
    pub workspace_dir: PathBuf,
    pub workspace_id: String,
    pub workspace_config: WorkspaceConfig,
    pub marklet_home: PathBuf,
    pub models: BTreeMap<String, ModelConfig>,
    pub http_client: reqwest::Client,
    pub resolver: SecretResolver,
    pub redactor: SecretRedactor,
    pub store: Option<Arc<TursoStore>>,
    pub sandbox: Option<Arc<dyn ToolSandboxPort>>,
    pub collector: Arc<ToolCallCollector>,
    pub widget_change_hook: Option<Arc<dyn Fn(&str, Option<&str>) + Send + Sync>>,
    pub rt_handle: tokio::runtime::Handle,
}

fn ok_json(val: Value) -> String {
    json!({ "ok": true, "data": val }).to_string()
}

fn err_json(msg: &str) -> String {
    json!({ "ok": false, "error": msg }).to_string()
}

fn check_files_write_gate(
    deps: &SandboxBridgeDeps,
    conn_name: &str,
    op_name: &str,
    req: &Value,
) -> Option<String> {
    if deps.force_read_only {
        return Some(err_json(
            "panel_read_only_connection: Workspace Panel files connections are read-only",
        ));
    }
    if let Some(sb) = &deps.sandbox {
        let redacted_args = deps.redactor.redact_json(req);
        if sb.intercept_connection_write(format!("{conn_name}.{op_name}"), redacted_args) {
            return Some(ok_json(json!({ "marklet_eval_blocked": true })));
        }
    }
    None
}

pub(crate) fn handle_conn_resolve(deps: &SandboxBridgeDeps, name: &str) -> String {
    if !deps.declared_connections.contains(name) {
        return err_json(&format!(
            "connection_not_declared: connection `{name}` is not declared on tool `{}`",
            deps.tool_name
        ));
    }
    let Some(conn) = deps.connections.get(name) else {
        return err_json(&format!(
            "unknown_connection: connection `{name}` does not exist"
        ));
    };
    ok_json(json!({ "kind": conn.kind.as_str() }))
}

pub(crate) fn handle_conn_call(
    deps: &SandboxBridgeDeps,
    name: &str,
    op: &str,
    req_json: &str,
) -> String {
    if !deps.declared_connections.contains(name) {
        return err_json(&format!(
            "connection_not_declared: connection `{name}` is not declared on tool `{}`",
            deps.tool_name
        ));
    }
    let Some(conn) = deps.connections.get(name) else {
        return err_json(&format!(
            "unknown_connection: connection `{name}` does not exist"
        ));
    };
    let req: Value = match serde_json::from_str(req_json) {
        Ok(v) => v,
        Err(e) => return err_json(&format!("validation_error: invalid arguments JSON: {e}")),
    };

    let t0 = Instant::now();
    match (conn.kind, op) {
        (ConnectionKind::Http, "request") => {
            let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
            if deps.force_read_only
                && !matches!(
                    method.trim().to_ascii_uppercase().as_str(),
                    "GET" | "HEAD" | "OPTIONS"
                )
            {
                return err_json(
                    "panel_read_only_connection: Workspace Panel HTTP connections only allow GET, HEAD, or OPTIONS",
                );
            }
            if let Some(sb) = &deps.sandbox
                && !matches!(
                    method.trim().to_ascii_uppercase().as_str(),
                    "GET" | "HEAD" | "OPTIONS"
                )
            {
                let redacted_args = deps.redactor.redact_json(&req);
                if sb.intercept_connection_write(format!("{name}.request"), redacted_args) {
                    return ok_json(json!({ "marklet_eval_blocked": true }));
                }
            }
            let path = req.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let query = req.get("query").and_then(|v| v.as_object());
            let headers = req.get("headers").and_then(|v| v.as_object());
            let body = req.get("body");
            let res = deps.rt_handle.block_on(execute_http_raw(
                &deps.http_client,
                conn,
                method,
                path,
                query,
                headers,
                body,
                &deps.resolver,
                &deps.redactor,
            ));
            let raw = match res {
                Ok(r) => r,
                Err(e) => return err_json(&deps.redactor.redact_str(&e)),
            };
            let source_id = deps.collector.emit_source(SourceRecord {
                kind: "http".to_string(),
                connection: Some(conn.name.clone()),
                method: Some(raw.method.clone()),
                url: Some(raw.redacted_url.clone()),
                status: Some(raw.status),
                ..Default::default()
            });
            deps.collector.record_connection_call(ConnectionCallRecord {
                connection: conn.name.clone(),
                operation: "http.request".to_string(),
                detail: Some(format!("{} {}", raw.method, raw.redacted_url)),
                source_id: Some(source_id.clone()),
                duration_ms: t0.elapsed().as_millis() as u64,
            });
            let mut obj = Map::new();
            obj.insert("status".to_string(), Value::from(raw.status));
            let hdr_map: Map<String, Value> = raw
                .headers
                .into_iter()
                .map(|(k, v)| (k, Value::String(deps.redactor.redact_str(&v))))
                .collect();
            obj.insert("headers".to_string(), Value::Object(hdr_map));
            obj.insert("body".to_string(), Value::String(raw.redacted_text));
            if let Some(j) = raw.parsed_json {
                obj.insert("json".to_string(), j);
            }
            obj.insert("sourceId".to_string(), Value::String(source_id));
            ok_json(Value::Object(obj))
        }
        (ConnectionKind::Sql, "query") => {
            let raw_sql = req.get("sql").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(sb) = &deps.sandbox
                && conn.access == ConnectionAccess::ReadWrite
                && let Some(driver) = conn.driver
                && matches!(
                    validate_sql_ast(raw_sql, driver, false),
                    Err(SqlAstError::WriteOnReadConnection(_))
                )
            {
                let redacted_args = deps.redactor.redact_json(&req);
                if sb.intercept_connection_write(format!("{name}.query"), redacted_args) {
                    return ok_json(json!({ "marklet_eval_blocked": true }));
                }
            }
            let params_val = req.get("params").cloned().unwrap_or(Value::Null);
            let mut effective_conn = conn.clone();
            if deps.force_read_only {
                effective_conn.access = ConnectionAccess::Read;
            }
            let res = deps.rt_handle.block_on(execute_sql_raw(
                &effective_conn,
                raw_sql,
                &params_val,
                &deps.workspace_dir,
                None,
                &deps.resolver,
                &deps.redactor,
            ));
            let out = match res {
                Ok(o) => o,
                Err(e) => return err_json(&deps.redactor.redact_str(&e)),
            };
            let source_id = deps.collector.emit_source(SourceRecord {
                kind: "sql".to_string(),
                connection: Some(conn.name.clone()),
                statement: Some(out.redacted_statement.clone()),
                params: Some(out.redacted_params),
                row_count: Some(out.row_count),
                truncated: Some(out.truncated),
                limit_applied: Some(out.truncated),
                ..Default::default()
            });
            deps.collector.record_connection_call(ConnectionCallRecord {
                connection: conn.name.clone(),
                operation: "sql.query".to_string(),
                detail: Some(out.redacted_statement),
                source_id: Some(source_id.clone()),
                duration_ms: t0.elapsed().as_millis() as u64,
            });
            if let Some(sb) = &deps.sandbox
                && let Some(rows_arr) = out.rows.as_array()
            {
                sb.record_sql_rows(&conn.name, rows_arr);
            }
            ok_json(json!({
                "columns": out.columns,
                "rows": out.rows,
                "rowCount": out.row_count,
                "truncated": out.truncated,
                "sourceId": source_id,
            }))
        }
        (ConnectionKind::Files, "list") => {
            let glob_opt = req.get("glob").and_then(|v| v.as_str());
            let entries = match files_list_raw(
                &deps.workspace_dir,
                conn,
                glob_opt,
                &deps.resolver,
                &deps.redactor,
            ) {
                Ok(e) => e,
                Err(e) => return err_json(&deps.redactor.redact_str(&e)),
            };
            deps.collector.record_connection_call(ConnectionCallRecord {
                connection: conn.name.clone(),
                operation: "files.list".to_string(),
                detail: glob_opt.map(str::to_string),
                source_id: None,
                duration_ms: t0.elapsed().as_millis() as u64,
            });
            let items: Vec<Value> = entries
                .into_iter()
                .map(|(path, size, modified_at)| {
                    json!({ "path": path, "size": size, "modifiedAt": modified_at })
                })
                .collect();
            ok_json(Value::Array(items))
        }
        (ConnectionKind::Files, "read") => {
            let raw_path = req.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let sheet_arg = req.get("sheet").and_then(|v| v.as_str());
            let max_rows = req
                .get("maxRows")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            let max_chars = req
                .get("maxChars")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            let (mut payload, rel_str, sheet) = match files_read_raw(
                &deps.workspace_dir,
                conn,
                raw_path,
                sheet_arg,
                max_rows,
                max_chars,
                &deps.resolver,
                &deps.redactor,
            ) {
                Ok(v) => v,
                Err(e) => return err_json(&deps.redactor.redact_str(&e)),
            };
            let source_id = deps.collector.emit_source(SourceRecord {
                kind: "file".to_string(),
                connection: Some(conn.name.clone()),
                path: Some(rel_str.clone()),
                sheet,
                ..Default::default()
            });
            deps.collector.record_connection_call(ConnectionCallRecord {
                connection: conn.name.clone(),
                operation: "files.read".to_string(),
                detail: Some(rel_str),
                source_id: Some(source_id.clone()),
                duration_ms: t0.elapsed().as_millis() as u64,
            });
            if let Some(obj) = payload.as_object_mut() {
                if let Some(rc) = obj.remove("row_count") {
                    obj.insert("rowCount".to_string(), rc);
                }
                if let Some(pc) = obj.remove("page_count") {
                    obj.insert("pageCount".to_string(), pc);
                }
                if let Some(et) = obj.remove("empty_text") {
                    obj.insert("emptyText".to_string(), et);
                }
                if obj.get("sheet").is_some_and(Value::is_null) {
                    obj.remove("sheet");
                }
                obj.insert("sourceId".to_string(), Value::String(source_id));
            }
            ok_json(payload)
        }
        (ConnectionKind::Files, "write") => {
            if let Some(early) = check_files_write_gate(deps, name, "write", &req) {
                return early;
            }
            let raw_path = req.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let Some(content_val) = req.get("content") else {
                return err_json("validation_error: content is required");
            };
            let (rel_str, bytes_written) = match files_write_raw(
                &deps.workspace_dir,
                conn,
                raw_path,
                content_val,
                &deps.resolver,
                &deps.redactor,
            ) {
                Ok(v) => v,
                Err(e) => return err_json(&deps.redactor.redact_str(&e)),
            };
            deps.collector.record_connection_call(ConnectionCallRecord {
                connection: conn.name.clone(),
                operation: "files.write".to_string(),
                detail: Some(rel_str),
                source_id: None,
                duration_ms: t0.elapsed().as_millis() as u64,
            });
            ok_json(json!({ "bytesWritten": bytes_written }))
        }
        (ConnectionKind::Files, "append") => {
            if let Some(early) = check_files_write_gate(deps, name, "append", &req) {
                return early;
            }
            let raw_path = req.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let Some(content_val) = req.get("content") else {
                return err_json("validation_error: content is required");
            };
            let ensure_newline = req
                .get("ensureNewline")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let (rel_str, bytes_written, created) = match files_append_raw(
                &deps.workspace_dir,
                conn,
                raw_path,
                content_val,
                ensure_newline,
                &deps.resolver,
                &deps.redactor,
            ) {
                Ok(v) => v,
                Err(e) => return err_json(&deps.redactor.redact_str(&e)),
            };
            deps.collector.record_connection_call(ConnectionCallRecord {
                connection: conn.name.clone(),
                operation: "files.append".to_string(),
                detail: Some(rel_str.clone()),
                source_id: None,
                duration_ms: t0.elapsed().as_millis() as u64,
            });
            ok_json(json!({ "path": rel_str, "bytesWritten": bytes_written, "created": created }))
        }
        (ConnectionKind::Files, "move") => {
            if let Some(early) = check_files_write_gate(deps, name, "move", &req) {
                return early;
            }
            let raw_from = req.get("from").and_then(|v| v.as_str()).unwrap_or("");
            let raw_to = req.get("to").and_then(|v| v.as_str()).unwrap_or("");
            let overwrite = req
                .get("overwrite")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let (from_rel, to_rel, overwritten) = match files_move_raw(
                &deps.workspace_dir,
                conn,
                raw_from,
                raw_to,
                overwrite,
                &deps.resolver,
                &deps.redactor,
            ) {
                Ok(v) => v,
                Err(e) => return err_json(&deps.redactor.redact_str(&e)),
            };
            deps.collector.record_connection_call(ConnectionCallRecord {
                connection: conn.name.clone(),
                operation: "files.move".to_string(),
                detail: Some(format!("{from_rel} -> {to_rel}")),
                source_id: None,
                duration_ms: t0.elapsed().as_millis() as u64,
            });
            ok_json(json!({ "from": from_rel, "to": to_rel, "overwritten": overwritten }))
        }
        (ConnectionKind::Files, "delete") => {
            if let Some(early) = check_files_write_gate(deps, name, "delete", &req) {
                return early;
            }
            if conn.access == ConnectionAccess::ReadWrite
                && conn.effective_require_approval_delete()
                && !deps.tool_require_approval
            {
                return err_json(&format!(
                    "delete_requires_approval: connection '{}' requires approval for delete (set require_approval: true on the TypeScript tool or allow_unapproved_delete: true on the connection)",
                    conn.name
                ));
            }
            let raw_path = req.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let rel_str = match files_delete_raw(
                &deps.workspace_dir,
                conn,
                raw_path,
                &deps.resolver,
                &deps.redactor,
            ) {
                Ok(v) => v,
                Err(e) => return err_json(&deps.redactor.redact_str(&e)),
            };
            deps.collector.record_connection_call(ConnectionCallRecord {
                connection: conn.name.clone(),
                operation: "files.delete".to_string(),
                detail: Some(rel_str.clone()),
                source_id: None,
                duration_ms: t0.elapsed().as_millis() as u64,
            });
            ok_json(json!({ "path": rel_str, "deleted": true }))
        }
        (ConnectionKind::Knowledge, method) => {
            if let Some(out) = handle_knowledge_conn_call(deps, conn, method, &req, t0) {
                return out;
            }
            err_json(&format!(
                "connection_kind_mismatch: operation `{op}` is not supported on connection `{name}` (kind `{}`)",
                conn.kind.as_str()
            ))
        }
        _ => err_json(&format!(
            "connection_kind_mismatch: operation `{op}` is not supported on connection `{name}` (kind `{}`)",
            conn.kind.as_str()
        )),
    }
}

fn effective_kv_config(deps: &SandboxBridgeDeps) -> EffectiveKvCacheConfig {
    let (prefs, _) = load_preferences_with_status(&deps.marklet_home);
    resolve_effective_kv_cache(&prefs.kv_cache, deps.workspace_config.kv_cache.as_ref())
}

#[derive(serde::Deserialize)]
struct KvSetBridgeOpts {
    #[serde(default)]
    ttl: String,
    #[serde(default)]
    scope: String,
    #[serde(default)]
    nx: bool,
    #[serde(default, rename = "memoryOnly")]
    memory_only: bool,
}

pub(crate) fn handle_kv_get(deps: &SandboxBridgeDeps, key: &str, scope_raw: &str) -> String {
    if let Err(e) = validate_kv_key(key) {
        return err_json(&e);
    }
    let scope = match KvScope::parse_str(scope_raw) {
        Ok(s) => s,
        Err(e) => return err_json(&e),
    };
    let res = if let Some(sb) = &deps.sandbox {
        sb.kv_get(&deps.tool_name, scope, key)
    } else {
        let cfg = effective_kv_config(deps);
        deps.rt_handle.block_on(kv_engine_get(
            &cfg,
            deps.store.as_ref(),
            &deps.workspace_id,
            &deps.tool_name,
            scope,
            key,
            &deps.resolver,
            &deps.redactor,
        ))
    };
    match res {
        Ok(Some(v)) => ok_json(v),
        Ok(None) => ok_json(Value::Null),
        Err(e) => err_json(&deps.redactor.redact_str(&e)),
    }
}

pub(crate) fn handle_kv_set(
    deps: &SandboxBridgeDeps,
    key: &str,
    value_json: &str,
    opts_json: &str,
) -> String {
    if let Err(e) = validate_kv_key(key) {
        return err_json(&e);
    }
    let parsed_opts: KvSetBridgeOpts = match serde_json::from_str(opts_json) {
        Ok(o) => o,
        Err(e) => return err_json(&format!("kv_invalid_options: invalid options: {e}")),
    };
    let ttl_ms = match parse_kv_ttl_ms(&parsed_opts.ttl) {
        Ok(ms) => ms,
        Err(e) => return err_json(&e),
    };
    let scope = match KvScope::parse_str(&parsed_opts.scope) {
        Ok(s) => s,
        Err(e) => return err_json(&e),
    };
    let val: Value = match serde_json::from_str(value_json) {
        Ok(v) => v,
        Err(e) => return err_json(&format!("kv_invalid_value: invalid JSON value: {e}")),
    };
    if let Err(e) = serialize_kv_value(&val) {
        return err_json(&e);
    }

    let opts = KvSetOptions {
        ttl_ms,
        scope,
        nx: parsed_opts.nx,
        memory_only: parsed_opts.memory_only,
    };
    let res = if let Some(sb) = &deps.sandbox {
        sb.kv_set(&deps.tool_name, key, &val, opts)
    } else {
        let cfg = effective_kv_config(deps);
        deps.rt_handle.block_on(kv_engine_set(
            &cfg,
            deps.store.as_ref(),
            &deps.workspace_id,
            &deps.tool_name,
            key,
            &val,
            opts,
            &deps.resolver,
            &deps.redactor,
        ))
    };
    match res {
        Ok(stored) => ok_json(Value::Bool(stored)),
        Err(e) => err_json(&deps.redactor.redact_str(&e)),
    }
}

pub(crate) fn handle_kv_delete(deps: &SandboxBridgeDeps, key: &str, scope_raw: &str) -> String {
    if let Err(e) = validate_kv_key(key) {
        return err_json(&e);
    }
    let scope = match KvScope::parse_str(scope_raw) {
        Ok(s) => s,
        Err(e) => return err_json(&e),
    };
    let res = if let Some(sb) = &deps.sandbox {
        sb.kv_delete(&deps.tool_name, scope, key)
    } else {
        let cfg = effective_kv_config(deps);
        deps.rt_handle.block_on(kv_engine_delete(
            &cfg,
            deps.store.as_ref(),
            &deps.workspace_id,
            &deps.tool_name,
            scope,
            key,
            &deps.resolver,
            &deps.redactor,
        ))
    };
    match res {
        Ok(()) => ok_json(Value::Null),
        Err(e) => err_json(&deps.redactor.redact_str(&e)),
    }
}

pub(crate) fn handle_widget_upsert(
    deps: &SandboxBridgeDeps,
    widget_id: &str,
    spec_json: &str,
) -> String {
    let spec: WidgetCardSpec = match serde_json::from_str(spec_json) {
        Ok(s) => s,
        Err(e) => return err_json(&format!("widget_invalid_spec: invalid widget card JSON: {e}")),
    };
    if let Some(sb) = &deps.sandbox {
        return match sb.widget_upsert(&deps.workspace_id, widget_id, &spec) {
            Ok(rec) => match serde_json::to_value(&rec) {
                Ok(val) => ok_json(val),
                Err(e) => err_json(&e.to_string()),
            },
            Err(e) => err_json(&deps.redactor.redact_str(&e)),
        };
    }
    let Some(store) = &deps.store else {
        return err_json(
            "widget_store_unavailable: persistent widget storage requires a workspace store",
        );
    };
    match deps.rt_handle.block_on(store.upsert_widget_card(
        &deps.workspace_id,
        widget_id,
        spec,
    )) {
        Ok(rec) => {
            if let Some(hook) = &deps.widget_change_hook {
                hook(&deps.workspace_id, Some(&rec.widget_id));
            }
            match serde_json::to_value(&rec) {
                Ok(val) => ok_json(val),
                Err(e) => err_json(&e.to_string()),
            }
        }
        Err(e) => err_json(&deps.redactor.redact_str(&e)),
    }
}

pub(crate) fn handle_widget_get(deps: &SandboxBridgeDeps, widget_id: &str) -> String {
    if let Some(sb) = &deps.sandbox {
        return match sb.widget_get(&deps.workspace_id, widget_id) {
            Ok(Some(rec)) => match serde_json::to_value(&rec) {
                Ok(val) => ok_json(val),
                Err(e) => err_json(&e.to_string()),
            },
            Ok(None) => ok_json(Value::Null),
            Err(e) => err_json(&deps.redactor.redact_str(&e)),
        };
    }
    let Some(store) = &deps.store else {
        return err_json(
            "widget_store_unavailable: persistent widget storage requires a workspace store",
        );
    };
    match deps
        .rt_handle
        .block_on(store.get_widget_card(&deps.workspace_id, widget_id))
    {
        Ok(Some(rec)) => match serde_json::to_value(&rec) {
            Ok(val) => ok_json(val),
            Err(e) => err_json(&e.to_string()),
        },
        Ok(None) => ok_json(Value::Null),
        Err(e) => err_json(&deps.redactor.redact_str(&e)),
    }
}

pub(crate) fn handle_widget_list(deps: &SandboxBridgeDeps) -> String {
    if let Some(sb) = &deps.sandbox {
        return match sb.widget_list(&deps.workspace_id) {
            Ok(list) => match serde_json::to_value(&list) {
                Ok(val) => ok_json(val),
                Err(e) => err_json(&e.to_string()),
            },
            Err(e) => err_json(&deps.redactor.redact_str(&e)),
        };
    }
    let Some(store) = &deps.store else {
        return err_json(
            "widget_store_unavailable: persistent widget storage requires a workspace store",
        );
    };
    match deps
        .rt_handle
        .block_on(store.list_widget_cards(Some(&deps.workspace_id)))
    {
        Ok(list) => match serde_json::to_value(&list) {
            Ok(val) => ok_json(val),
            Err(e) => err_json(&e.to_string()),
        },
        Err(e) => err_json(&deps.redactor.redact_str(&e)),
    }
}

pub(crate) fn handle_widget_remove(deps: &SandboxBridgeDeps, widget_id: &str) -> String {
    if let Some(sb) = &deps.sandbox {
        return match sb.widget_remove(&deps.workspace_id, widget_id) {
            Ok(deleted) => ok_json(Value::Bool(deleted)),
            Err(e) => err_json(&deps.redactor.redact_str(&e)),
        };
    }
    let Some(store) = &deps.store else {
        return err_json(
            "widget_store_unavailable: persistent widget storage requires a workspace store",
        );
    };
    match deps
        .rt_handle
        .block_on(store.delete_widget_card(&deps.workspace_id, widget_id))
    {
        Ok(deleted) => {
            if deleted {
                if let Some(hook) = &deps.widget_change_hook {
                    hook(&deps.workspace_id, Some(widget_id));
                }
            }
            ok_json(Value::Bool(deleted))
        }
        Err(e) => err_json(&deps.redactor.redact_str(&e)),
    }
}

/// Register native QuickJS bridges for `ctx.conn(name)`, `ctx.kv`, and `ctx.widgets`.
pub fn register_conn_kv_natives<'js>(
    ctx: &Ctx<'js>,
    deps: Arc<SandboxBridgeDeps>,
) -> QjsResult<()> {
    let g = ctx.globals();

    let d1 = deps.clone();
    g.set(
        "__marklet_conn_resolve",
        Function::new(ctx.clone(), move |name: String| -> String {
            handle_conn_resolve(&d1, &name)
        })?,
    )?;

    let d2 = deps.clone();
    g.set(
        "__marklet_conn_call",
        Function::new(ctx.clone(), move |name: String, op: String, req_json: String| -> String {
            handle_conn_call(&d2, &name, &op, &req_json)
        })?,
    )?;

    let d3 = deps.clone();
    g.set(
        "__marklet_kv_get",
        Function::new(ctx.clone(), move |key: String, scope: String| -> String {
            handle_kv_get(&d3, &key, &scope)
        })?,
    )?;

    let d4 = deps.clone();
    g.set(
        "__marklet_kv_set",
        Function::new(
            ctx.clone(),
            move |key: String, value_json: String, opts_json: String| -> String {
                handle_kv_set(&d4, &key, &value_json, &opts_json)
            },
        )?,
    )?;

    let d5 = deps.clone();
    g.set(
        "__marklet_kv_delete",
        Function::new(ctx.clone(), move |key: String, scope: String| -> String {
            handle_kv_delete(&d5, &key, &scope)
        })?,
    )?;

    let d6 = deps.clone();
    g.set(
        "__marklet_widget_upsert",
        Function::new(ctx.clone(), move |id: String, spec_json: String| -> String {
            handle_widget_upsert(&d6, &id, &spec_json)
        })?,
    )?;

    let d7 = deps.clone();
    g.set(
        "__marklet_widget_get",
        Function::new(ctx.clone(), move |id: String| -> String {
            handle_widget_get(&d7, &id)
        })?,
    )?;

    let d8 = deps.clone();
    g.set(
        "__marklet_widget_list",
        Function::new(ctx.clone(), move || -> String {
            handle_widget_list(&d8)
        })?,
    )?;

    g.set(
        "__marklet_widget_remove",
        Function::new(ctx.clone(), move |id: String| -> String {
            handle_widget_remove(&deps, &id)
        })?,
    )?;

    Ok(())
}
