use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use crate::store::db::{self as db, params, Value};

use crate::engine::events::{
    AutorunStreakTransition, RunOrigin, RunRecord, RunStatus, WorkflowAutorunState,
    AUTO_RUN_SUSPENSION_THRESHOLD,
};

use super::rows::{query_all, query_optional, row_i64, row_opt_str, row_str};
use super::TursoStore;

/// Recorded skipped inbound `webhook` or `file_watch` trigger while a Workflow is under Auto-run Suspension.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerSkipEvent {
    pub id: i64,
    pub workspace_id: String,
    pub workflow_name: String,
    pub origin_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_id: Option<String>,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub created_at: String,
}

/// Side effects computed when a non-sandbox top-level Run reaches a terminal status.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutorunTerminalOutcome {
    pub streak_transition: Option<AutorunStreakTransition>,
    pub state_changed: Option<WorkflowAutorunState>,
}

fn decode_autorun_state_row(row: &db::Row) -> Result<WorkflowAutorunState, String> {
    Ok(WorkflowAutorunState {
        workspace_id: row_str(row, 0)?,
        workflow_name: row_str(row, 1)?,
        consecutive_failures: row_i64(row, 2)?.max(0) as u32,
        suspended: row_i64(row, 3)? != 0,
        suspended_at: row_opt_str(row, 4)?,
        last_failure_trace_id: row_opt_str(row, 5)?,
        last_failure_error: row_opt_str(row, 6)?,
        last_failure_at: row_opt_str(row, 7)?,
        updated_at: row_str(row, 8)?,
    })
}

fn decode_trigger_skip_row(row: &db::Row) -> Result<TriggerSkipEvent, String> {
    Ok(TriggerSkipEvent {
        id: row_i64(row, 0)?,
        workspace_id: row_str(row, 1)?,
        workflow_name: row_str(row, 2)?,
        origin_kind: row_str(row, 3)?,
        trigger_id: row_opt_str(row, 4)?,
        reason: row_str(row, 5)?,
        detail: row_opt_str(row, 6)?,
        created_at: row_str(row, 7)?,
    })
}

fn effective_origin_kind(run: &RunRecord) -> String {
    let raw = run.origin.kind.trim().to_ascii_lowercase();
    if raw.is_empty() {
        RunOrigin::from_source(&run.source).kind
    } else {
        raw
    }
}

fn has_non_zero_failure_state(state: &WorkflowAutorunState) -> bool {
    state.consecutive_failures > 0
        || state.last_failure_trace_id.is_some()
        || state.last_failure_error.is_some()
        || state.last_failure_at.is_some()
}

impl TursoStore {
    /// Returns the persisted Auto-run state for `(workspace_id, workflow_name)`, if any row exists.
    pub async fn get_workflow_autorun_state(
        &self,
        workspace_id: &str,
        workflow_name: &str,
    ) -> Result<Option<WorkflowAutorunState>, String> {
        let conn = self.read_conn().await;
        query_optional(
            &conn,
            "SELECT workspace_id, workflow_name, consecutive_failures, suspended, suspended_at,
                    last_failure_trace_id, last_failure_error, last_failure_at, updated_at
             FROM workflow_autorun_state
             WHERE workspace_id = ?1 AND workflow_name = ?2",
            params![workspace_id, workflow_name],
            decode_autorun_state_row,
        )
        .await
    }

    /// Lists all persisted Auto-run states keyed by `(workspace_id, workflow_name)`,
    /// optionally scoped to one workspace.
    pub async fn list_workflow_autorun_states(
        &self,
        workspace_id: Option<&str>,
    ) -> Result<HashMap<(String, String), WorkflowAutorunState>, String> {
        let conn = self.read_conn().await;
        let ws_filter = workspace_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all");
        let rows = if let Some(ws) = ws_filter {
            query_all(
                &conn,
                "SELECT workspace_id, workflow_name, consecutive_failures, suspended, suspended_at,
                        last_failure_trace_id, last_failure_error, last_failure_at, updated_at
                 FROM workflow_autorun_state
                 WHERE workspace_id = ?1",
                params![ws],
                decode_autorun_state_row,
            )
            .await?
        } else {
            query_all(
                &conn,
                "SELECT workspace_id, workflow_name, consecutive_failures, suspended, suspended_at,
                        last_failure_trace_id, last_failure_error, last_failure_at, updated_at
                 FROM workflow_autorun_state",
                (),
                decode_autorun_state_row,
            )
            .await?
        };
        let mut out = HashMap::with_capacity(rows.len());
        for state in rows {
            out.insert((state.workspace_id.clone(), state.workflow_name.clone()), state);
        }
        Ok(out)
    }

    /// Returns `true` iff `(workspace_id, workflow_name)` is currently under Auto-run Suspension.
    pub async fn is_autorun_suspended(
        &self,
        workspace_id: &str,
        workflow_name: &str,
    ) -> Result<bool, String> {
        let conn = self.read_conn().await;
        let val = query_optional(
            &conn,
            "SELECT suspended FROM workflow_autorun_state WHERE workspace_id = ?1 AND workflow_name = ?2",
            params![workspace_id, workflow_name],
            |row| row_i64(row, 0),
        )
        .await?;
        Ok(val.unwrap_or(0) != 0)
    }

    /// Atomically evaluates and persists Auto-run failure streak / suspension transitions at `now_utc`
    /// when a non-sandbox top-level Run reaches a terminal status (ADR-0016).
    pub async fn apply_run_terminal_autorun_transition_at(
        &self,
        run: &RunRecord,
        now_utc: DateTime<Utc>,
    ) -> Result<AutorunTerminalOutcome, String> {
        // Only top-level Runs affect Auto-run failure streak or suspension.
        if run.parent_trace_id.is_some() {
            return Ok(AutorunTerminalOutcome::default());
        }

        let origin_kind = effective_origin_kind(run);
        let is_automatic = matches!(origin_kind.as_str(), "schedule" | "webhook" | "file_watch");
        let is_manual = origin_kind == "manual";

        if !is_automatic && !is_manual {
            return Ok(AutorunTerminalOutcome::default());
        }

        let now_utc_str = now_utc.to_rfc3339();
        let conn = self.conn.lock().await;
        let existing = query_optional(
            &conn,
            "SELECT workspace_id, workflow_name, consecutive_failures, suspended, suspended_at,
                    last_failure_trace_id, last_failure_error, last_failure_at, updated_at
             FROM workflow_autorun_state
             WHERE workspace_id = ?1 AND workflow_name = ?2",
            params![run.workspace_id.as_str(), run.workflow_name.as_str()],
            decode_autorun_state_row,
        )
        .await?;

        if is_automatic {
            match run.status {
                RunStatus::Failed => {
                    let prev_failures = existing.as_ref().map(|s| s.consecutive_failures).unwrap_or(0);
                    let was_suspended = existing.as_ref().is_some_and(|s| s.suspended);
                    let prev_suspended_at = existing.and_then(|s| s.suspended_at);

                    let next_failures = prev_failures.saturating_add(1);
                    let newly_suspended =
                        !was_suspended && next_failures >= AUTO_RUN_SUSPENSION_THRESHOLD;
                    let next_suspended = was_suspended || newly_suspended;
                    let failure_at = run
                        .finished_at
                        .clone()
                        .unwrap_or_else(|| now_utc_str.clone());
                    let next_suspended_at = if newly_suspended {
                        Some(failure_at.clone())
                    } else {
                        prev_suspended_at
                    };

                    let next_state = WorkflowAutorunState {
                        workspace_id: run.workspace_id.clone(),
                        workflow_name: run.workflow_name.clone(),
                        consecutive_failures: next_failures,
                        suspended: next_suspended,
                        suspended_at: next_suspended_at,
                        last_failure_trace_id: Some(run.trace_id.clone()),
                        last_failure_error: run.error.clone(),
                        last_failure_at: Some(failure_at),
                        updated_at: now_utc_str,
                    };

                    conn.execute(
                        "INSERT INTO workflow_autorun_state (
                             workspace_id, workflow_name, consecutive_failures, suspended, suspended_at,
                             last_failure_trace_id, last_failure_error, last_failure_at, updated_at
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                         ON CONFLICT(workspace_id, workflow_name) DO UPDATE SET
                             consecutive_failures = excluded.consecutive_failures,
                             suspended = excluded.suspended,
                             suspended_at = excluded.suspended_at,
                             last_failure_trace_id = excluded.last_failure_trace_id,
                             last_failure_error = excluded.last_failure_error,
                             last_failure_at = excluded.last_failure_at,
                             updated_at = excluded.updated_at",
                        vec![
                            Value::from(next_state.workspace_id.as_str()),
                            Value::from(next_state.workflow_name.as_str()),
                            Value::from(next_state.consecutive_failures as i64),
                            Value::from(if next_state.suspended { 1i64 } else { 0i64 }),
                            Value::from(next_state.suspended_at.as_deref()),
                            Value::from(next_state.last_failure_trace_id.as_deref()),
                            Value::from(next_state.last_failure_error.as_deref()),
                            Value::from(next_state.last_failure_at.as_deref()),
                            Value::from(next_state.updated_at.as_str()),
                        ],
                    )
                    .await
                    .map_err(|e| e.to_string())?;

                    return Ok(AutorunTerminalOutcome {
                        streak_transition: Some(AutorunStreakTransition {
                            consecutive_failures: next_failures,
                            suspended: next_suspended,
                            newly_suspended,
                        }),
                        state_changed: Some(next_state),
                    });
                }
                RunStatus::Completed => {
                    // Only reset an active (non-suspended) failure streak; an automatic Run never lifts suspension.
                    if let Some(prev) = existing
                        && !prev.suspended
                        && has_non_zero_failure_state(&prev)
                    {
                        let next_state = WorkflowAutorunState {
                            workspace_id: run.workspace_id.clone(),
                            workflow_name: run.workflow_name.clone(),
                            consecutive_failures: 0,
                            suspended: false,
                            suspended_at: None,
                            last_failure_trace_id: None,
                            last_failure_error: None,
                            last_failure_at: None,
                            updated_at: now_utc_str,
                        };
                        conn.execute(
                            "UPDATE workflow_autorun_state
                             SET consecutive_failures = 0,
                                 last_failure_trace_id = NULL,
                                 last_failure_error = NULL,
                                 last_failure_at = NULL,
                                 updated_at = ?3
                             WHERE workspace_id = ?1 AND workflow_name = ?2",
                            params![
                                next_state.workspace_id.as_str(),
                                next_state.workflow_name.as_str(),
                                next_state.updated_at.as_str()
                            ],
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                        return Ok(AutorunTerminalOutcome {
                            streak_transition: None,
                            state_changed: Some(next_state),
                        });
                    }
                    return Ok(AutorunTerminalOutcome::default());
                }
                // Rejected (including Approval Gate expiry), Cancelled, and non-terminal statuses never mutate failure streak.
                _ => {
                    return Ok(AutorunTerminalOutcome::default());
                }
            }
        }

        // Manual Run -> Completed lifts Auto-run Suspension and resets failure streak + schedule clocks.
        if is_manual
            && run.status == RunStatus::Completed
            && let Some(prev) = existing
            && (prev.suspended || has_non_zero_failure_state(&prev))
        {
            let next_state = WorkflowAutorunState {
                workspace_id: run.workspace_id.clone(),
                workflow_name: run.workflow_name.clone(),
                consecutive_failures: 0,
                suspended: false,
                suspended_at: None,
                last_failure_trace_id: None,
                last_failure_error: None,
                last_failure_at: None,
                updated_at: now_utc_str,
            };
            conn.execute(
                "UPDATE workflow_autorun_state
                 SET consecutive_failures = 0,
                     suspended = 0,
                     suspended_at = NULL,
                     last_failure_trace_id = NULL,
                     last_failure_error = NULL,
                     last_failure_at = NULL,
                     updated_at = ?3
                 WHERE workspace_id = ?1 AND workflow_name = ?2",
                params![
                    next_state.workspace_id.as_str(),
                    next_state.workflow_name.as_str(),
                    next_state.updated_at.as_str()
                ],
            )
            .await
            .map_err(|e| e.to_string())?;
            if prev.suspended {
                conn.execute(
                    "DELETE FROM schedule_rule_state WHERE workspace_id = ?1 AND workflow_name = ?2",
                    params![
                        next_state.workspace_id.as_str(),
                        next_state.workflow_name.as_str()
                    ],
                )
                .await
                .map_err(|e| e.to_string())?;
            }
            return Ok(AutorunTerminalOutcome {
                streak_transition: None,
                state_changed: Some(next_state),
            });
        }

        Ok(AutorunTerminalOutcome::default())
    }

    /// Atomically evaluates and persists Auto-run failure streak / suspension transitions when a
    /// non-sandbox top-level Run reaches a terminal status (ADR-0016).
    pub async fn apply_run_terminal_autorun_transition(
        &self,
        run: &RunRecord,
    ) -> Result<AutorunTerminalOutcome, String> {
        self.apply_run_terminal_autorun_transition_at(run, Utc::now())
            .await
    }

    /// Explicitly lifts Auto-run Suspension, resets failure counters, and clears `schedule_rule_state`
    /// at `now_utc` so the next scheduler tick re-seeds cleanly without firing stale catch-ups.
    pub async fn resume_workflow_autorun_at(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        now_utc: DateTime<Utc>,
    ) -> Result<WorkflowAutorunState, String> {
        let updated_at = now_utc.to_rfc3339();
        let next_state = WorkflowAutorunState {
            workspace_id: workspace_id.to_string(),
            workflow_name: workflow_name.to_string(),
            consecutive_failures: 0,
            suspended: false,
            suspended_at: None,
            last_failure_trace_id: None,
            last_failure_error: None,
            last_failure_at: None,
            updated_at,
        };
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO workflow_autorun_state (
                 workspace_id, workflow_name, consecutive_failures, suspended, suspended_at,
                 last_failure_trace_id, last_failure_error, last_failure_at, updated_at
             ) VALUES (?1, ?2, 0, 0, NULL, NULL, NULL, NULL, ?3)
             ON CONFLICT(workspace_id, workflow_name) DO UPDATE SET
                 consecutive_failures = 0,
                 suspended = 0,
                 suspended_at = NULL,
                 last_failure_trace_id = NULL,
                 last_failure_error = NULL,
                 last_failure_at = NULL,
                 updated_at = excluded.updated_at",
            params![workspace_id, workflow_name, next_state.updated_at.as_str()],
        )
        .await
        .map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM schedule_rule_state WHERE workspace_id = ?1 AND workflow_name = ?2",
            params![workspace_id, workflow_name],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(next_state)
    }

    /// Explicitly lifts Auto-run Suspension, resets failure counters, and clears `schedule_rule_state`
    /// so the next scheduler tick re-seeds cleanly without firing stale catch-ups.
    pub async fn resume_workflow_autorun(
        &self,
        workspace_id: &str,
        workflow_name: &str,
    ) -> Result<WorkflowAutorunState, String> {
        self.resume_workflow_autorun_at(workspace_id, workflow_name, Utc::now())
            .await
    }

    /// Deletes persisted Auto-run state and skip log rows for `(workspace_id, workflow_name)`
    /// (called on workflow delete or rename).
    pub async fn delete_workflow_autorun_state(
        &self,
        workspace_id: &str,
        workflow_name: &str,
    ) -> Result<(), String> {
        let conn = self.conn.lock().await;
        conn.execute(
            "DELETE FROM workflow_autorun_state WHERE workspace_id = ?1 AND workflow_name = ?2",
            params![workspace_id, workflow_name],
        )
        .await
        .map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM trigger_skip_events WHERE workspace_id = ?1 AND workflow_name = ?2",
            params![workspace_id, workflow_name],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Deletes all persisted schedule rule clocks, Auto-run state, and skip logs for `workspace_id`.
    pub async fn delete_workspace_autorun_state(&self, workspace_id: &str) -> Result<(), String> {
        let conn = self.conn.lock().await;
        conn.execute(
            "DELETE FROM schedule_rule_state WHERE workspace_id = ?1",
            params![workspace_id],
        )
        .await
        .map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM workflow_autorun_state WHERE workspace_id = ?1",
            params![workspace_id],
        )
        .await
        .map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM trigger_skip_events WHERE workspace_id = ?1",
            params![workspace_id],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Prunes persisted schedule rule clocks, Auto-run state, and skip logs for workflows in
    /// `workspace_id` that are absent from `keep_names`.
    pub async fn prune_workspace_missing_workflows(
        &self,
        workspace_id: &str,
        keep_names: &HashSet<String>,
    ) -> Result<(), String> {
        if keep_names.is_empty() {
            return self.delete_workspace_autorun_state(workspace_id).await;
        }
        let conn = self.conn.lock().await;
        let existing_wfs = query_all(
            &conn,
            "SELECT DISTINCT workflow_name FROM schedule_rule_state WHERE workspace_id = ?1
             UNION
             SELECT DISTINCT workflow_name FROM workflow_autorun_state WHERE workspace_id = ?1
             UNION
             SELECT DISTINCT workflow_name FROM trigger_skip_events WHERE workspace_id = ?1",
            params![workspace_id],
            |row| row_str(row, 0),
        )
        .await?;
        for wf in existing_wfs {
            if !keep_names.contains(&wf) {
                conn.execute(
                    "DELETE FROM schedule_rule_state WHERE workspace_id = ?1 AND workflow_name = ?2",
                    params![workspace_id, wf.as_str()],
                )
                .await
                .map_err(|e| e.to_string())?;
                conn.execute(
                    "DELETE FROM workflow_autorun_state WHERE workspace_id = ?1 AND workflow_name = ?2",
                    params![workspace_id, wf.as_str()],
                )
                .await
                .map_err(|e| e.to_string())?;
                conn.execute(
                    "DELETE FROM trigger_skip_events WHERE workspace_id = ?1 AND workflow_name = ?2",
                    params![workspace_id, wf.as_str()],
                )
                .await
                .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    /// Records a skipped inbound trigger (`webhook` or `file_watch`) while under Auto-run Suspension
    /// using an explicit `now_utc` timestamp.
    pub async fn insert_trigger_skip_event_at(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        origin_kind: &str,
        trigger_id: Option<&str>,
        reason: &str,
        detail: Option<&str>,
        now_utc: DateTime<Utc>,
    ) -> Result<TriggerSkipEvent, String> {
        let created_at = now_utc.to_rfc3339();
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO trigger_skip_events (
                 workspace_id, workflow_name, origin_kind, trigger_id, reason, detail, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            vec![
                Value::from(workspace_id),
                Value::from(workflow_name),
                Value::from(origin_kind),
                Value::from(trigger_id),
                Value::from(reason),
                Value::from(detail),
                Value::from(created_at.as_str()),
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
        let id = conn.last_insert_rowid();
        Ok(TriggerSkipEvent {
            id,
            workspace_id: workspace_id.to_string(),
            workflow_name: workflow_name.to_string(),
            origin_kind: origin_kind.to_string(),
            trigger_id: trigger_id.map(str::to_string),
            reason: reason.to_string(),
            detail: detail.map(str::to_string),
            created_at,
        })
    }

    /// Records a skipped inbound trigger (`webhook` or `file_watch`) while under Auto-run Suspension.
    pub async fn insert_trigger_skip_event(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        origin_kind: &str,
        trigger_id: Option<&str>,
        reason: &str,
        detail: Option<&str>,
    ) -> Result<TriggerSkipEvent, String> {
        self.insert_trigger_skip_event_at(
            workspace_id,
            workflow_name,
            origin_kind,
            trigger_id,
            reason,
            detail,
            Utc::now(),
        )
        .await
    }

    /// Lists recorded trigger skip events for `workspace_id`, newest first, with optional
    /// `since` (RFC 3339), `workflow`, and `limit` filters.
    pub async fn list_trigger_skip_events(
        &self,
        workspace_id: &str,
        since: Option<&str>,
        workflow_name: Option<&str>,
        limit: usize,
    ) -> Result<Vec<TriggerSkipEvent>, String> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let capped_limit = limit.min(500);
        let since_dt = match since.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => Some(
                DateTime::parse_from_rfc3339(raw)
                    .map(|dt| dt.with_timezone(&Utc))
                    .map_err(|e| format!("invalid `since` timestamp `{raw}`: {e}"))?,
            ),
            None => None,
        };
        let wf_filter = workflow_name.map(str::trim).filter(|s| !s.is_empty());

        let conn = self.read_conn().await;
        let rows = if let Some(wf) = wf_filter {
            if since_dt.is_some() {
                query_all(
                    &conn,
                    "SELECT id, workspace_id, workflow_name, origin_kind, trigger_id, reason, detail, created_at
                     FROM trigger_skip_events
                     WHERE workspace_id = ?1 AND workflow_name = ?2
                     ORDER BY created_at DESC, id DESC",
                    params![workspace_id, wf],
                    decode_trigger_skip_row,
                )
                .await?
            } else {
                query_all(
                    &conn,
                    "SELECT id, workspace_id, workflow_name, origin_kind, trigger_id, reason, detail, created_at
                     FROM trigger_skip_events
                     WHERE workspace_id = ?1 AND workflow_name = ?2
                     ORDER BY created_at DESC, id DESC
                     LIMIT ?3",
                    params![workspace_id, wf, capped_limit as i64],
                    decode_trigger_skip_row,
                )
                .await?
            }
        } else if since_dt.is_some() {
            query_all(
                &conn,
                "SELECT id, workspace_id, workflow_name, origin_kind, trigger_id, reason, detail, created_at
                 FROM trigger_skip_events
                 WHERE workspace_id = ?1
                 ORDER BY created_at DESC, id DESC",
                params![workspace_id],
                decode_trigger_skip_row,
            )
            .await?
        } else {
            query_all(
                &conn,
                "SELECT id, workspace_id, workflow_name, origin_kind, trigger_id, reason, detail, created_at
                 FROM trigger_skip_events
                 WHERE workspace_id = ?1
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?2",
                params![workspace_id, capped_limit as i64],
                decode_trigger_skip_row,
            )
            .await?
        };

        if let Some(min_dt) = since_dt {
            Ok(rows
                .into_iter()
                .filter(|evt| {
                    DateTime::parse_from_rfc3339(&evt.created_at)
                        .map(|dt| dt.with_timezone(&Utc) >= min_dt)
                        .unwrap_or(false)
                })
                .take(capped_limit)
                .collect())
        } else {
            Ok(rows)
        }
    }
}
