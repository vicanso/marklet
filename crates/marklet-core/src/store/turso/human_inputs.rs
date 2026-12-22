use serde_json::Value as JsonValue;
use crate::store::db::{params, Row};

use crate::engine::events::HumanInputRequestRecord;

use super::rows::{
    parse_run_actor, parse_run_origin, query_all, query_optional, row_opt_str, row_str,
};
use super::TursoStore;

pub(super) const HUMAN_INPUT_SELECT_COLS: &str = "request_id, trace_id, session_id, workspace_id, workflow_name, step_id, call_position, form_schema_json, prompt, status, response_json, created_at, resolved_at, expires_at";
const HUMAN_INPUT_QUALIFIED_COLS: &str = "h.request_id, h.trace_id, h.session_id, h.workspace_id, h.workflow_name, h.step_id, h.call_position, h.form_schema_json, h.prompt, h.status, h.response_json, h.created_at, h.resolved_at, h.expires_at";

#[derive(Debug, Clone)]
pub struct StoredHumanInputRow {
    pub record: HumanInputRequestRecord,
    pub call_position: String,
    pub status: String,
    pub response_json: Option<JsonValue>,
    pub resolved_at: Option<String>,
}

pub(super) fn row_to_stored_human_input(row: &Row) -> Result<StoredHumanInputRow, String> {
    let schema_str = row_str(row, 7)?;
    let response_str = row_opt_str(row, 10)?;
    Ok(StoredHumanInputRow {
        record: HumanInputRequestRecord {
            request_id: row_str(row, 0)?,
            trace_id: row_str(row, 1)?,
            session_id: row_str(row, 2)?,
            workspace_id: row_str(row, 3)?,
            workflow_name: row_str(row, 4)?,
            step_id: row_str(row, 5)?,
            form_schema: serde_json::from_str(&schema_str).unwrap_or(JsonValue::Null),
            prompt: row_opt_str(row, 8)?,
            created_at: row_str(row, 11)?,
            expires_at: row_str(row, 13)?,
            definition_changed: false,
            workspace_name: None,
            workflow_title: None,
            actor: None,
            origin: None,
            candidate_id: None,
            target_workflow: None,
        },
        call_position: row_str(row, 6)?,
        status: row_str(row, 9)?,
        response_json: response_str.and_then(|s| serde_json::from_str(&s).ok()),
        resolved_at: row_opt_str(row, 12)?,
    })
}

impl TursoStore {
    pub async fn insert_human_input(
        &self,
        req: &HumanInputRequestRecord,
        call_position: &str,
    ) -> Result<(), String> {
        let conn = self.conn.lock().await;
        let schema_str = serde_json::to_string(&req.form_schema).unwrap_or_else(|_| "{}".into());
        conn.execute(
            "INSERT INTO human_inputs (request_id, trace_id, session_id, workspace_id, workflow_name, step_id, call_position, form_schema_json, prompt, status, response_json, created_at, resolved_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'pending', NULL, ?10, NULL, ?11)",
            params![
                req.request_id.as_str(),
                req.trace_id.as_str(),
                req.session_id.as_str(),
                req.workspace_id.as_str(),
                req.workflow_name.as_str(),
                req.step_id.as_str(),
                call_position,
                schema_str,
                req.prompt.as_deref(),
                req.created_at.as_str(),
                req.expires_at.as_str(),
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn resolve_human_input_row(
        &self,
        request_id: &str,
        status: &str,
        response: Option<&JsonValue>,
        resolved_at: &str,
    ) -> Result<(), String> {
        let resp_str = response.and_then(|v| serde_json::to_string(v).ok());
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE human_inputs SET status = ?2, response_json = ?3, resolved_at = ?4 WHERE request_id = ?1",
            params![request_id, status, resp_str, resolved_at],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn get_human_input(
        &self,
        request_id: &str,
    ) -> Result<Option<StoredHumanInputRow>, String> {
        let conn = self.conn.lock().await;
        let sql = format!("SELECT {HUMAN_INPUT_SELECT_COLS} FROM human_inputs WHERE request_id = ?1");
        query_optional(&conn, &sql, params![request_id], row_to_stored_human_input).await
    }

    pub async fn list_pending_human_inputs(
        &self,
    ) -> Result<Vec<HumanInputRequestRecord>, String> {
        let conn = self.read_conn().await;
        let sql = format!(
            "SELECT {HUMAN_INPUT_QUALIFIED_COLS}, COALESCE(NULLIF(TRIM(r.workspace_name), ''), w.name), r.source, r.origin_json, r.actor_json
             FROM human_inputs h
             LEFT JOIN runs r ON r.trace_id = h.trace_id
             LEFT JOIN workspaces w ON w.id = h.workspace_id
             WHERE h.status = 'pending'
             ORDER BY h.created_at DESC"
        );
        let rows = query_all(&conn, &sql, (), |row| {
            let mut stored = row_to_stored_human_input(row)?;
            stored.record.workspace_name =
                row_opt_str(row, 14)?.filter(|s| !s.trim().is_empty());
            if let Some(src) = row_opt_str(row, 15)? {
                let origin_json = row_opt_str(row, 16)?;
                let actor_json = row_opt_str(row, 17)?;
                let origin = parse_run_origin(origin_json.as_deref(), &src);
                let actor = parse_run_actor(actor_json.as_deref(), &origin, &src);
                stored.record.origin = Some(origin);
                stored.record.actor = Some(actor);
            }
            Ok(stored.record)
        })
        .await?;
        Ok(rows)
    }

    pub async fn list_pending_human_inputs_for_trace(
        &self,
        trace_id: &str,
    ) -> Result<Vec<StoredHumanInputRow>, String> {
        let conn = self.read_conn().await;
        let sql = format!(
            "SELECT {HUMAN_INPUT_SELECT_COLS} FROM human_inputs WHERE trace_id = ?1 AND status = 'pending' ORDER BY created_at ASC"
        );
        query_all(&conn, &sql, params![trace_id], row_to_stored_human_input).await
    }

    pub async fn list_all_human_inputs_for_trace(
        &self,
        trace_id: &str,
    ) -> Result<Vec<StoredHumanInputRow>, String> {
        let conn = self.read_conn().await;
        let sql = format!(
            "SELECT {HUMAN_INPUT_SELECT_COLS} FROM human_inputs WHERE trace_id = ?1 ORDER BY created_at ASC"
        );
        query_all(&conn, &sql, params![trace_id], row_to_stored_human_input).await
    }

    pub async fn expire_pending_human_inputs_for_trace(
        &self,
        trace_id: &str,
        status: &str,
        resolved_at: &str,
    ) -> Result<Vec<HumanInputRequestRecord>, String> {
        let conn = self.conn.lock().await;
        let sql = format!(
            "SELECT {HUMAN_INPUT_SELECT_COLS} FROM human_inputs WHERE trace_id = ?1 AND status = 'pending' ORDER BY created_at ASC"
        );
        let pending = query_all(&conn, &sql, params![trace_id], row_to_stored_human_input).await?;
        if !pending.is_empty() {
            conn.execute(
                "UPDATE human_inputs SET status = ?2, resolved_at = ?3 WHERE trace_id = ?1 AND status = 'pending'",
                params![trace_id, status, resolved_at],
            )
            .await
            .map_err(|e| e.to_string())?;
        }
        Ok(pending.into_iter().map(|r| r.record).collect())
    }
}
