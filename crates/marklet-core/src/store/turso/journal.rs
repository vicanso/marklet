use std::collections::{HashSet, VecDeque};

use chrono::Utc;
use crate::store::db::{self as db, params, Connection, Value};

use crate::engine::events::{RunRecord, RunRecoveryEvent};

use super::rows::{query_all, query_optional, row_i64, row_opt_str, row_str, row_to_run, RUN_SELECT_COLS};
use super::TursoStore;

#[derive(Debug, Clone)]
pub struct JournalEntryRecord {
    pub trace_id: String,
    pub position_key: String,
    pub kind: String,
    pub status: String,
    pub tool_name: Option<String>,
    pub side_effect: bool,
    pub child_trace_id: Option<String>,
    pub payload_json: Option<String>,
    pub active_ms: u64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct ExpiredRunRecord {
    pub run: RunRecord,
    pub executor_id: Option<String>,
    pub lease_expires_at: Option<String>,
    pub definition_hash: Option<String>,
    pub active_exec_ms: u64,
}

const JOURNAL_SELECT_COLS: &str = "trace_id, position_key, kind, status, tool_name, side_effect, child_trace_id, payload_json, active_ms, created_at, updated_at";

fn row_to_journal_entry(row: &db::Row) -> Result<JournalEntryRecord, String> {
    Ok(JournalEntryRecord {
        trace_id: row_str(row, 0)?,
        position_key: row_str(row, 1)?,
        kind: row_str(row, 2)?,
        status: row_str(row, 3)?,
        tool_name: row_opt_str(row, 4)?,
        side_effect: row_i64(row, 5)? != 0,
        child_trace_id: row_opt_str(row, 6)?,
        payload_json: row_opt_str(row, 7)?,
        active_ms: row_i64(row, 8)?.max(0) as u64,
        created_at: row_str(row, 9)?,
        updated_at: row_str(row, 10)?,
    })
}

pub(super) async fn collect_run_tree_trace_ids(
    conn: &Connection,
    root_trace_id: &str,
) -> Result<Vec<String>, String> {
    let mut visited: HashSet<String> = HashSet::from([root_trace_id.to_string()]);
    let mut queue: VecDeque<String> = VecDeque::from([root_trace_id.to_string()]);
    let mut all: Vec<String> = vec![root_trace_id.to_string()];
    while let Some(pid) = queue.pop_front() {
        let kids = query_all(
            conn,
            "SELECT trace_id FROM runs WHERE parent_trace_id IS NOT NULL AND parent_trace_id = ?1",
            params![pid],
            |r| row_str(r, 0),
        )
        .await?;
        for kid in kids {
            if visited.insert(kid.clone()) {
                queue.push_back(kid.clone());
                all.push(kid);
            }
        }
    }
    Ok(all)
}

pub(super) async fn delete_run_tree_journal_with_conn(
    conn: &Connection,
    root_trace_id: &str,
) -> Result<(), String> {
    let tree_ids = collect_run_tree_trace_ids(conn, root_trace_id).await?;
    for chunk in tree_ids.chunks(400) {
        let placeholders = (1..=chunk.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let bind: Vec<Value> = chunk.iter().map(|s| Value::from(s.as_str())).collect();
        conn.execute(
            &format!("DELETE FROM run_journal WHERE trace_id IN ({placeholders})"),
            bind,
        )
        .await
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

impl TursoStore {
    pub async fn insert_journal_started(
        &self,
        trace_id: &str,
        position_key: &str,
        kind: &str,
        tool_name: Option<&str>,
        side_effect: bool,
        child_trace_id: Option<&str>,
    ) -> Result<(), String> {
        let now = Utc::now().to_rfc3339();
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO run_journal (trace_id, position_key, kind, status, tool_name, side_effect, child_trace_id, payload_json, active_ms, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'started', ?4, ?5, ?6, NULL, 0, ?7, ?7)
             ON CONFLICT(trace_id, position_key) DO UPDATE SET
                 kind = excluded.kind,
                 status = 'started',
                 tool_name = excluded.tool_name,
                 side_effect = excluded.side_effect,
                 child_trace_id = COALESCE(excluded.child_trace_id, run_journal.child_trace_id),
                 updated_at = excluded.updated_at",
            params![
                trace_id,
                position_key,
                kind,
                tool_name,
                if side_effect { 1i64 } else { 0i64 },
                child_trace_id,
                now
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn complete_journal_entry(
        &self,
        trace_id: &str,
        position_key: &str,
        payload_json: &str,
        active_ms: u64,
    ) -> Result<(), String> {
        let now = Utc::now().to_rfc3339();
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE run_journal SET status = 'completed', payload_json = ?3, active_ms = ?4, updated_at = ?5 WHERE trace_id = ?1 AND position_key = ?2",
            params![trace_id, position_key, payload_json, active_ms as i64, now],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_journal_completed(
        &self,
        trace_id: &str,
        position_key: &str,
        kind: &str,
        tool_name: Option<&str>,
        side_effect: bool,
        child_trace_id: Option<&str>,
        payload_json: &str,
        active_ms: u64,
    ) -> Result<(), String> {
        let now = Utc::now().to_rfc3339();
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO run_journal (trace_id, position_key, kind, status, tool_name, side_effect, child_trace_id, payload_json, active_ms, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'completed', ?4, ?5, ?6, ?7, ?8, ?9, ?9)
             ON CONFLICT(trace_id, position_key) DO UPDATE SET
                 kind = excluded.kind,
                 status = 'completed',
                 tool_name = excluded.tool_name,
                 side_effect = excluded.side_effect,
                 child_trace_id = COALESCE(excluded.child_trace_id, run_journal.child_trace_id),
                 payload_json = excluded.payload_json,
                 active_ms = excluded.active_ms,
                 updated_at = excluded.updated_at",
            params![
                trace_id,
                position_key,
                kind,
                tool_name,
                if side_effect { 1i64 } else { 0i64 },
                child_trace_id,
                payload_json,
                active_ms as i64,
                now
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn list_journal_entries(
        &self,
        trace_id: &str,
    ) -> Result<Vec<JournalEntryRecord>, String> {
        let conn = self.read_conn().await;
        let sql = format!(
            "SELECT {JOURNAL_SELECT_COLS} FROM run_journal WHERE trace_id = ?1 ORDER BY created_at ASC, rowid ASC"
        );
        query_all(&conn, &sql, params![trace_id], row_to_journal_entry).await
    }

    pub async fn list_tree_journal_entries(
        &self,
        root_trace_id: &str,
    ) -> Result<Vec<JournalEntryRecord>, String> {
        let conn = self.read_conn().await;
        let tree_ids = collect_run_tree_trace_ids(&conn, root_trace_id).await?;
        let mut all = Vec::new();
        for chunk in tree_ids.chunks(400) {
            let placeholders = (1..=chunk.len())
                .map(|i| format!("?{i}"))
                .collect::<Vec<_>>()
                .join(", ");
            let bind: Vec<Value> = chunk.iter().map(|s| Value::from(s.as_str())).collect();
            let sql = format!(
                "SELECT {JOURNAL_SELECT_COLS} FROM run_journal WHERE trace_id IN ({placeholders}) ORDER BY created_at ASC, rowid ASC"
            );
            let rows = query_all(&conn, &sql, bind, row_to_journal_entry).await?;
            all.extend(rows);
        }
        Ok(all)
    }

    pub async fn count_journal_entries(&self, trace_id: &str) -> Result<usize, String> {
        let conn = self.read_conn().await;
        let n = query_optional(
            &conn,
            "SELECT COUNT(*) FROM run_journal WHERE trace_id = ?1",
            params![trace_id],
            |r| row_i64(r, 0),
        )
        .await?
        .unwrap_or(0);
        Ok(n.max(0) as usize)
    }

    /// Deletes all `run_journal` rows for `root_trace_id` and all descendant child runs atomically.
    pub async fn delete_run_tree_journal(&self, root_trace_id: &str) -> Result<(), String> {
        let conn = self.conn.lock().await;
        conn.execute("BEGIN", ()).await.map_err(|e| e.to_string())?;
        let res = delete_run_tree_journal_with_conn(&conn, root_trace_id).await;
        if let Err(err) = res {
            let _ = conn.execute("ROLLBACK", ()).await;
            return Err(err);
        }
        conn.execute("COMMIT", ()).await.map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn set_run_lease_and_meta(
        &self,
        trace_id: &str,
        executor_id: Option<&str>,
        lease_expires_at: Option<&str>,
        definition_hash: Option<&str>,
    ) -> Result<(), String> {
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE runs SET executor_id = COALESCE(?2, executor_id), lease_expires_at = COALESCE(?3, lease_expires_at), definition_hash = COALESCE(?4, definition_hash) WHERE trace_id = ?1",
            params![trace_id, executor_id, lease_expires_at, definition_hash],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn update_run_active_exec_ms(
        &self,
        trace_id: &str,
        active_exec_ms: u64,
    ) -> Result<(), String> {
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE runs SET active_exec_ms = ?2 WHERE trace_id = ?1",
            params![trace_id, active_exec_ms as i64],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn get_run_active_exec_ms(&self, trace_id: &str) -> Result<u64, String> {
        let conn = self.read_conn().await;
        let ms = query_optional(
            &conn,
            "SELECT active_exec_ms FROM runs WHERE trace_id = ?1",
            params![trace_id],
            |r| row_i64(r, 0),
        )
        .await?
        .unwrap_or(0);
        Ok(ms.max(0) as u64)
    }

    pub async fn get_run_definition_hash(&self, trace_id: &str) -> Result<Option<String>, String> {
        let conn = self.read_conn().await;
        let opt = query_optional(
            &conn,
            "SELECT definition_hash FROM runs WHERE trace_id = ?1",
            params![trace_id],
            |r| row_opt_str(r, 0),
        )
        .await?;
        Ok(opt.flatten())
    }

    pub async fn get_run_record(&self, trace_id: &str) -> Result<Option<RunRecord>, String> {
        let conn = self.read_conn().await;
        let sql = format!("SELECT {RUN_SELECT_COLS} FROM runs WHERE trace_id = ?1");
        query_optional(&conn, &sql, params![trace_id], row_to_run).await
    }

    pub async fn get_run_lease_meta(
        &self,
        trace_id: &str,
    ) -> Result<Option<(Option<String>, Option<String>)>, String> {
        let conn = self.read_conn().await;
        query_optional(
            &conn,
            "SELECT executor_id, lease_expires_at FROM runs WHERE trace_id = ?1",
            params![trace_id],
            |r| Ok((row_opt_str(r, 0)?, row_opt_str(r, 1)?)),
        )
        .await
    }

    pub async fn append_run_recovery_event(
        &self,
        trace_id: &str,
        event: &RunRecoveryEvent,
    ) -> Result<Vec<RunRecoveryEvent>, String> {
        let conn = self.conn.lock().await;
        let existing_raw = query_optional(
            &conn,
            "SELECT recovery_events_json FROM runs WHERE trace_id = ?1",
            params![trace_id],
            |r| row_opt_str(r, 0),
        )
        .await?
        .flatten();
        let mut events: Vec<RunRecoveryEvent> = existing_raw
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default();
        events.push(event.clone());
        let json_str = serde_json::to_string(&events).map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE runs SET recovery_events_json = ?2 WHERE trace_id = ?1",
            params![trace_id, json_str],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(events)
    }

    pub async fn renew_executor_leases(
        &self,
        executor_id: &str,
        new_lease_expires_at: &str,
    ) -> Result<u64, String> {
        let conn = self.conn.lock().await;
        let affected = conn
            .execute(
                "UPDATE runs SET lease_expires_at = ?1 WHERE executor_id = ?2 AND status IN ('queued', 'running', 'waiting_approval', 'waiting_input')",
                params![new_lease_expires_at, executor_id],
            )
            .await
            .map_err(|e| e.to_string())?;
        Ok(affected)
    }

    pub async fn renew_run_lease(
        &self,
        trace_id: &str,
        executor_id: &str,
        new_lease_expires_at: &str,
    ) -> Result<u64, String> {
        let conn = self.conn.lock().await;
        let affected = conn
            .execute(
                "UPDATE runs SET lease_expires_at = ?1 WHERE trace_id = ?2 AND executor_id = ?3 AND status IN ('queued', 'running', 'waiting_approval', 'waiting_input')",
                params![new_lease_expires_at, trace_id, executor_id],
            )
            .await
            .map_err(|e| e.to_string())?;
        Ok(affected)
    }

    /// Sets `lease_expires_at = now_rfc3339` for all unfinished runs owned by `executor_id` on graceful shutdown.
    pub async fn release_executor_leases(
        &self,
        executor_id: &str,
        now_rfc3339: &str,
    ) -> Result<u64, String> {
        let conn = self.conn.lock().await;
        let affected = conn
            .execute(
                "UPDATE runs SET lease_expires_at = ?1 WHERE executor_id = ?2 AND status IN ('queued', 'running', 'waiting_approval', 'waiting_input')",
                params![now_rfc3339, executor_id],
            )
            .await
            .map_err(|e| e.to_string())?;
        Ok(affected)
    }

    /// Lists all unfinished top-level runs whose lease has expired (or is NULL), ordered FIFO (`started_at ASC, rowid ASC`).
    pub async fn list_expired_top_level_runs(
        &self,
        now_rfc3339: &str,
    ) -> Result<Vec<ExpiredRunRecord>, String> {
        let conn = self.read_conn().await;
        let sql = format!(
            "SELECT {RUN_SELECT_COLS}, executor_id, lease_expires_at, definition_hash, active_exec_ms
             FROM runs
             WHERE parent_trace_id IS NULL
               AND status IN ('queued', 'running', 'waiting_approval', 'waiting_input')
               AND (lease_expires_at IS NULL OR lease_expires_at <= ?1)
             ORDER BY started_at ASC, rowid ASC"
        );
        // RUN_SELECT_COLS has 25 columns (0..=24), so extra cols are 25, 26, 27, 28.
        query_all(&conn, &sql, params![now_rfc3339], |row| {
            let run = row_to_run(row)?;
            Ok(ExpiredRunRecord {
                run,
                executor_id: row_opt_str(row, 25)?,
                lease_expires_at: row_opt_str(row, 26)?,
                definition_hash: row_opt_str(row, 27)?,
                active_exec_ms: row_i64(row, 28)?.max(0) as u64,
            })
        })
        .await
    }

    /// Atomically claims the lease for `root_trace_id` (requiring `rows_affected == 1`) and all unfinished descendants.
    pub async fn claim_run_tree_lease(
        &self,
        root_trace_id: &str,
        new_executor_id: &str,
        new_lease_expires_at: &str,
        now_rfc3339: &str,
    ) -> Result<bool, String> {
        let conn = self.conn.lock().await;
        conn.execute("BEGIN", ()).await.map_err(|e| e.to_string())?;
        let tx_res: Result<bool, String> = async {
            let affected = conn
                .execute(
                    "UPDATE runs
                     SET executor_id = ?2, lease_expires_at = ?3
                     WHERE trace_id = ?1
                       AND (lease_expires_at IS NULL OR lease_expires_at <= ?4)
                       AND status IN ('queued', 'running', 'waiting_approval', 'waiting_input')",
                    params![
                        root_trace_id,
                        new_executor_id,
                        new_lease_expires_at,
                        now_rfc3339
                    ],
                )
                .await
                .map_err(|e| e.to_string())?;
            if affected != 1 {
                return Ok(false);
            }
            let tree_ids = collect_run_tree_trace_ids(&conn, root_trace_id).await?;
            for tid in tree_ids.into_iter().skip(1) {
                conn.execute(
                    "UPDATE runs
                     SET executor_id = ?2, lease_expires_at = ?3
                     WHERE trace_id = ?1
                       AND status IN ('queued', 'running', 'waiting_approval', 'waiting_input')",
                    params![tid, new_executor_id, new_lease_expires_at],
                )
                .await
                .map_err(|e| e.to_string())?;
            }
            Ok(true)
        }
        .await;
        match tx_res {
            Ok(claimed) => {
                conn.execute("COMMIT", ()).await.map_err(|e| e.to_string())?;
                Ok(claimed)
            }
            Err(err) => {
                let _ = conn.execute("ROLLBACK", ()).await;
                Err(err)
            }
        }
    }

    /// Marks an interrupted/unrecoverable run tree as `Failed`, expires pending approvals & human inputs,
    /// deletes its `run_journal`, and returns the updated root `RunRecord`.
    pub async fn fail_run_tree_interrupted(
        &self,
        root_trace_id: &str,
        error_msg: &str,
        approval_decided_by: &str,
        now_rfc3339: &str,
    ) -> Result<Option<RunRecord>, String> {
        let conn = self.conn.lock().await;
        conn.execute("BEGIN", ()).await.map_err(|e| e.to_string())?;
        let tx_res: Result<(), String> = async {
            let tree_ids = collect_run_tree_trace_ids(&conn, root_trace_id).await?;
            for tid in &tree_ids {
                conn.execute(
                    "UPDATE run_steps SET status = 'failed', error = COALESCE(error, ?2), finished_at = COALESCE(finished_at, ?3) WHERE trace_id = ?1 AND status IN ('running', 'waiting_approval', 'waiting_input')",
                    params![tid.as_str(), error_msg, now_rfc3339],
                )
                .await
                .map_err(|e| e.to_string())?;
                conn.execute(
                    "UPDATE approvals SET status = 'expired', reason = COALESCE(reason, ?2), decided_by = COALESCE(decided_by, ?3), decided_at = COALESCE(decided_at, ?4) WHERE trace_id = ?1 AND status = 'pending'",
                    params![tid.as_str(), error_msg, approval_decided_by, now_rfc3339],
                )
                .await
                .map_err(|e| e.to_string())?;
                conn.execute(
                    "UPDATE human_inputs SET status = 'expired', resolved_at = COALESCE(resolved_at, ?2) WHERE trace_id = ?1 AND status = 'pending'",
                    params![tid.as_str(), now_rfc3339],
                )
                .await
                .map_err(|e| e.to_string())?;
                conn.execute(
                    "UPDATE runs SET status = 'failed', error = COALESCE(error, ?2), finished_at = COALESCE(finished_at, ?3) WHERE trace_id = ?1 AND status IN ('queued', 'running', 'waiting_approval', 'waiting_input')",
                    params![tid.as_str(), error_msg, now_rfc3339],
                )
                .await
                .map_err(|e| e.to_string())?;
            }
            delete_run_tree_journal_with_conn(&conn, root_trace_id).await?;
            Ok(())
        }
        .await;
        if let Err(err) = tx_res {
            let _ = conn.execute("ROLLBACK", ()).await;
            return Err(err);
        }
        conn.execute("COMMIT", ()).await.map_err(|e| e.to_string())?;

        let sql = format!("SELECT {RUN_SELECT_COLS} FROM runs WHERE trace_id = ?1");
        query_optional(&conn, &sql, params![root_trace_id], row_to_run).await
    }

    /// Updates `expires_at` on pending approvals & human inputs for a trace (used by expiry recovery tests).
    pub async fn set_pending_pause_expires_at(
        &self,
        trace_id: &str,
        expires_at: &str,
    ) -> Result<(), String> {
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE approvals SET expires_at = ?2 WHERE trace_id = ?1 AND status = 'pending'",
            params![trace_id, expires_at],
        )
        .await
        .map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE human_inputs SET expires_at = ?2 WHERE trace_id = ?1 AND status = 'pending'",
            params![trace_id, expires_at],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }
}
