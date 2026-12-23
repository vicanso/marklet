use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::engine::conversation::{
    fold_turns_into_rolling_summary, ConversationTurnView,
    DEFAULT_MAX_CONVERSATION_SUMMARY_CHARS,
};

use super::rows::{query_all, query_optional, row_i64, row_str};
use crate::store::db::{params, Row, Value};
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
    /// Loads persisted rolling conversation summary for `(workspace_id, workflow, key)` if present.
    pub async fn load_conversation_summary(
        &self,
        workspace_id: &str,
        workflow: &str,
        key: &str,
    ) -> Result<Option<String>, String> {
        let conn = self.conn.lock().await;
        let text = query_optional(
            &conn,
            "SELECT summary_text FROM conversation_summaries
             WHERE workspace_id = ?1 AND workflow = ?2 AND conversation_key = ?3",
            params![workspace_id, workflow, key],
            |row| row_str(row, 0),
        )
        .await?;
        Ok(text.and_then(|s| {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }))
    }

    /// Loads chronological turns for `(workspace_id, workflow, key)`.
    /// Performs lazy TTL reset: if `now - latest.created_at > ttl_ms`, deletes all rows and summary for that key and returns empty.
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
                conn.execute(
                    "DELETE FROM conversation_summaries WHERE workspace_id = ?1 AND workflow = ?2 AND conversation_key = ?3",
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

    /// Appends a completed turn for `(workspace_id, workflow, key)`, folds any evicted older turns
    /// into `conversation_summaries`, and trims stored turns to newest `max_turns`.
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
        let overflow_sql = format!(
            "SELECT {CONV_TURN_SELECT_COLS} FROM conversation_turns
             WHERE workspace_id = ?1 AND workflow = ?2 AND conversation_key = ?3
               AND id NOT IN (
                   SELECT id FROM conversation_turns
                   WHERE workspace_id = ?1 AND workflow = ?2 AND conversation_key = ?3
                   ORDER BY turn_index DESC, id DESC
                   LIMIT ?4
               )
             ORDER BY turn_index ASC, id ASC"
        );
        let overflow_rows = query_all(
            &conn,
            &overflow_sql,
            params![workspace_id, workflow, key, keep_n],
            row_to_conv_turn,
        )
        .await?;

        if !overflow_rows.is_empty() {
            let max_evicted_turn = overflow_rows
                .iter()
                .map(|r| r.turn_index as i64)
                .max()
                .unwrap_or(0);
            let existing_summary = query_optional(
                &conn,
                "SELECT summary_text FROM conversation_summaries
                 WHERE workspace_id = ?1 AND workflow = ?2 AND conversation_key = ?3",
                params![workspace_id, workflow, key],
                |row| row_str(row, 0),
            )
            .await?;
            let evicted_views: Vec<ConversationTurnView> =
                overflow_rows.into_iter().map(|r| r.into_view()).collect();
            let next_summary = fold_turns_into_rolling_summary(
                existing_summary.as_deref(),
                &evicted_views,
                DEFAULT_MAX_CONVERSATION_SUMMARY_CHARS,
            );
            if !next_summary.is_empty() {
                conn.execute(
                    "INSERT INTO conversation_summaries (workspace_id, workflow, conversation_key, summary_text, compacted_through_turn, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(workspace_id, workflow, conversation_key) DO UPDATE SET
                       summary_text = excluded.summary_text,
                       compacted_through_turn = MAX(conversation_summaries.compacted_through_turn, excluded.compacted_through_turn),
                       updated_at = excluded.updated_at",
                    params![
                        workspace_id,
                        workflow,
                        key,
                        next_summary,
                        max_evicted_turn,
                        created_at
                    ],
                )
                .await
                .map_err(|e| e.to_string())?;
            }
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
        }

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

    /// Deletes all stored turns and rolling summary for `(workspace_id, workflow, key)` and returns deleted turn count.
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
        conn.execute(
            "DELETE FROM conversation_summaries WHERE workspace_id = ?1 AND workflow = ?2 AND conversation_key = ?3",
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
