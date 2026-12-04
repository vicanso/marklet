use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::engine::conversation::ConversationTurnView;

use super::rows::{query_all, query_optional, row_i64, row_str};
use super::sqlite_shim::{params, Row, Value};
use super::TursoStore;

const CONV_TURN_SELECT_COLS: &str = "id, workspace_id, workflow, conversation_key, turn_index, run_id, actor_id, input_json, output_json, created_at";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversationTurnRecord {
    pub id: i64,
    pub workspace_id: String,
    pub workflow: String,
    pub conversation_key: String,
    pub turn_index: usize,
    pub run_id: String,
    pub actor_id: String,
    pub input_json: JsonValue,
    pub output_json: JsonValue,
    pub created_at: String,
}

impl ConversationTurnRecord {
    pub fn into_view(self) -> ConversationTurnView {
        ConversationTurnView {
            turn_index: self.turn_index,
            run_id: self.run_id,
            actor: self.actor_id,
            input: self.input_json,
            output: self.output_json,
            at: self.created_at,
        }
    }
}

fn row_to_conv_turn(row: &Row) -> Result<ConversationTurnRecord, String> {
    let input_str = row_str(row, 7)?;
    let output_str = row_str(row, 8)?;
    Ok(ConversationTurnRecord {
        id: row_i64(row, 0)?,
        workspace_id: row_str(row, 1)?,
        workflow: row_str(row, 2)?,
        conversation_key: row_str(row, 3)?,
        turn_index: row_i64(row, 4)?.max(0) as usize,
        run_id: row_str(row, 5)?,
        actor_id: row_str(row, 6)?,
        input_json: serde_json::from_str(&input_str).unwrap_or(JsonValue::Null),
        output_json: serde_json::from_str(&output_str).unwrap_or(JsonValue::Null),
        created_at: row_str(row, 9)?,
    })
}

impl TursoStore {
    /// Loads chronological turns for `(workspace_id, workflow, key)`.
    /// Performs lazy TTL reset: if `now - latest.created_at > ttl_ms`, deletes all rows for that key and returns empty.
    pub async fn load_conversation_turns(
        &self,
        workspace_id: &str,
        workflow: &str,
        key: &str,
        ttl_ms: u64,
        max_turns: usize,
    ) -> Result<Vec<ConversationTurnRecord>, String> {
        let conn = self.conn.lock().await;
        let sql = format!(
            "SELECT {CONV_TURN_SELECT_COLS} FROM conversation_turns
             WHERE workspace_id = ?1 AND workflow = ?2 AND conversation_key = ?3
             ORDER BY turn_index ASC, id ASC"
        );
        let mut rows = query_all(&conn, &sql, params![workspace_id, workflow, key], row_to_conv_turn).await?;
        if let Some(latest) = rows.last()
            && let Ok(dt) = DateTime::parse_from_rfc3339(&latest.created_at)
        {
            let age_ms = (Utc::now() - dt.with_timezone(&Utc)).num_milliseconds();
            if age_ms > ttl_ms.min(i64::MAX as u64) as i64 {
                conn.execute(
                    "DELETE FROM conversation_turns WHERE workspace_id = ?1 AND workflow = ?2 AND conversation_key = ?3",
                    params![workspace_id, workflow, key],
                )
                .await
                .map_err(|e| e.to_string())?;
                return Ok(Vec::new());
            }
        }
        if max_turns > 0 && rows.len() > max_turns {
            let drain_count = rows.len() - max_turns;
            rows.drain(..drain_count);
        }
        Ok(rows)
    }

    /// Appends a completed turn for `(workspace_id, workflow, key)` and trims stored history to newest `max_turns`.
    #[allow(clippy::too_many_arguments)]
    pub async fn append_conversation_turn(
        &self,
        workspace_id: &str,
        workflow: &str,
        key: &str,
        run_id: &str,
        actor_id: &str,
        input_json: &JsonValue,
        output_json: &JsonValue,
        created_at: &str,
        max_turns: usize,
    ) -> Result<ConversationTurnRecord, String> {
        let conn = self.conn.lock().await;
        let max_idx = query_optional(
            &conn,
            "SELECT COALESCE(MAX(turn_index), 0) FROM conversation_turns WHERE workspace_id = ?1 AND workflow = ?2 AND conversation_key = ?3",
            params![workspace_id, workflow, key],
            |row| row_i64(row, 0),
        )
        .await?
        .unwrap_or(0)
        .max(0);
        let next_index = max_idx + 1;

        let input_str = serde_json::to_string(input_json).unwrap_or_else(|_| "{}".to_string());
        let output_str = serde_json::to_string(output_json).unwrap_or_else(|_| "{}".to_string());

        let insert_params = vec![
            Value::from(workspace_id),
            Value::from(workflow),
            Value::from(key),
            Value::from(next_index),
            Value::from(run_id),
            Value::from(actor_id),
            Value::from(input_str),
            Value::from(output_str),
            Value::from(created_at),
        ];
        conn.execute(
            "INSERT INTO conversation_turns (workspace_id, workflow, conversation_key, turn_index, run_id, actor_id, input_json, output_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            insert_params,
        )
        .await
        .map_err(|e| e.to_string())?;
        let inserted_id = conn.last_insert_rowid();

        let keep_n = max_turns.max(1) as i64;
        conn.execute(
            "DELETE FROM conversation_turns
             WHERE workspace_id = ?1 AND workflow = ?2 AND conversation_key = ?3
               AND id NOT IN (
                   SELECT id FROM conversation_turns
                   WHERE workspace_id = ?1 AND workflow = ?2 AND conversation_key = ?3
                   ORDER BY turn_index DESC, id DESC
                   LIMIT ?4
               )",
            params![workspace_id, workflow, key, keep_n],
        )
        .await
        .map_err(|e| e.to_string())?;

        Ok(ConversationTurnRecord {
            id: inserted_id,
            workspace_id: workspace_id.to_string(),
            workflow: workflow.to_string(),
            conversation_key: key.to_string(),
            turn_index: next_index as usize,
            run_id: run_id.to_string(),
            actor_id: actor_id.to_string(),
            input_json: input_json.clone(),
            output_json: output_json.clone(),
            created_at: created_at.to_string(),
        })
    }

    /// Deletes all stored turns for `(workspace_id, workflow, key)` and returns deleted row count.
    pub async fn delete_conversation(
        &self,
        workspace_id: &str,
        workflow: &str,
        key: &str,
    ) -> Result<u64, String> {
        let conn = self.conn.lock().await;
        let deleted = conn
            .execute(
                "DELETE FROM conversation_turns WHERE workspace_id = ?1 AND workflow = ?2 AND conversation_key = ?3",
                params![workspace_id, workflow, key],
            )
            .await
            .map_err(|e| e.to_string())?;
        Ok(deleted)
    }

    /// Raw turn count helper (no TTL mutation) for diagnostics and tests.
    pub async fn count_conversation_turns_raw(
        &self,
        workspace_id: &str,
        workflow: &str,
        key: &str,
    ) -> Result<usize, String> {
        let conn = self.conn.lock().await;
        let cnt = query_optional(
            &conn,
            "SELECT COUNT(*) FROM conversation_turns WHERE workspace_id = ?1 AND workflow = ?2 AND conversation_key = ?3",
            params![workspace_id, workflow, key],
            |row| row_i64(row, 0),
        )
        .await?
        .unwrap_or(0)
        .max(0) as usize;
        Ok(cnt)
    }
}
