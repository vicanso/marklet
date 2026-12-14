use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration as StdDuration, SystemTime};

use chrono::{DateTime, Duration, Utc};

use crate::attachments::{attachments_dir, is_valid_attachment_filename};
use crate::config::preferences::RetentionPolicyConfig;
use crate::engine::events::RunStatus;

use super::rows::{query_all, row_i64, row_opt_str, row_str};
use crate::store::db::{self, Value};
use super::TursoStore;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DbStorageCounts {
    pub runs_count: usize,
    pub empty_patrol_runs_count: usize,
    pub steps_count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StorePruneResult {
    pub deleted_runs: usize,
    pub deleted_steps: usize,
}

struct LightPruneRunRow {
    trace_id: String,
    parent_trace_id: Option<String>,
    status: String,
    started_at: String,
}

fn build_in_clause(count: usize) -> String {
    (1..=count)
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn is_active_status(status: &str) -> bool {
    matches!(
        RunStatus::from_str(status),
        RunStatus::Queued
            | RunStatus::Running
            | RunStatus::WaitingApproval
            | RunStatus::WaitingInput
    )
}

impl TursoStore {
    /// Returns total run, empty-patrol, and step row counts stored in SQLite.
    pub async fn storage_counts(&self) -> Result<DbStorageCounts, String> {
        let conn = self.read_conn().await;
        let runs_rows = query_all(&conn, "SELECT COUNT(*) FROM runs", (), |r| row_i64(r, 0)).await?;
        let steps_rows =
            query_all(&conn, "SELECT COUNT(*) FROM run_steps", (), |r| row_i64(r, 0)).await?;
        let empty_rows = query_all(
            &conn,
            "SELECT COUNT(*)
             FROM runs
             WHERE parent_trace_id IS NULL
               AND origin_kind = 'schedule'
               AND status = 'completed'
               AND total_tokens = 0
               AND NOT EXISTS (SELECT 1 FROM runs c WHERE c.parent_trace_id IS NOT NULL AND c.parent_trace_id = runs.trace_id)
               AND NOT EXISTS (
                   SELECT 1 FROM run_steps s
                   WHERE s.trace_id = runs.trace_id AND (s.total_tokens > 0 OR s.status != 'completed')
               )
               AND NOT EXISTS (SELECT 1 FROM feedback f WHERE f.run_id = runs.trace_id)",
            (),
            |r| row_i64(r, 0),
        )
        .await?;
        Ok(DbStorageCounts {
            runs_count: runs_rows.first().copied().unwrap_or(0).max(0) as usize,
            empty_patrol_runs_count: empty_rows.first().copied().unwrap_or(0).max(0) as usize,
            steps_count: steps_rows.first().copied().unwrap_or(0).max(0) as usize,
        })
    }

    /// Prunes old empty scheduled patrols and expired non-active run trees according to `policy`.
    pub async fn prune_history(
        &self,
        policy: &RetentionPolicyConfig,
    ) -> Result<StorePruneResult, String> {
        self.prune_history_boxed(policy).await
    }

    #[inline(never)]
    fn prune_history_boxed<'a>(
        &'a self,
        policy: &'a RetentionPolicyConfig,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<StorePruneResult, String>> + Send + 'a>,
    > {
        Box::pin(self.prune_history_inner(policy))
    }

    async fn prune_history_inner(
        &self,
        policy: &RetentionPolicyConfig,
    ) -> Result<StorePruneResult, String> {
        let mut policy = policy.clone();
        policy.sanitize();

        let conn = self.conn.lock().await;
        let mut to_delete: HashSet<String> = HashSet::new();

        if policy.empty_patrol_retention_hours > 0 {
            let patrol_cutoff =
                Utc::now() - Duration::hours(i64::from(policy.empty_patrol_retention_hours));
            let patrol_rows = query_all(
                &conn,
                "SELECT trace_id, started_at
                 FROM runs
                 WHERE parent_trace_id IS NULL
                   AND origin_kind = 'schedule'
                   AND status = 'completed'
                   AND total_tokens = 0
                   AND NOT EXISTS (SELECT 1 FROM runs c WHERE c.parent_trace_id IS NOT NULL AND c.parent_trace_id = runs.trace_id)
                   AND NOT EXISTS (
                       SELECT 1 FROM run_steps s
                       WHERE s.trace_id = runs.trace_id AND (s.total_tokens > 0 OR s.status != 'completed')
                   )
                   AND NOT EXISTS (SELECT 1 FROM feedback f WHERE f.run_id = runs.trace_id)",
                (),
                |row| Ok((row_str(row, 0)?, row_str(row, 1)?)),
            )
            .await?;

            for (trace_id, started_at) in patrol_rows {
                if let Ok(dt) =
                    DateTime::parse_from_rfc3339(&started_at).map(|d| d.with_timezone(&Utc))
                {
                    if dt < patrol_cutoff {
                        to_delete.insert(trace_id);
                    }
                }
            }
        }

        let cutoff_opt = if policy.run_retention_days > 0 {
            Some(Utc::now() - Duration::days(i64::from(policy.run_retention_days)))
        } else {
            None
        };

        if let Some(cutoff) = cutoff_opt {
            let all_runs = query_all(
                &conn,
                "SELECT trace_id, parent_trace_id, status, started_at FROM runs",
                (),
                |row| {
                    Ok(LightPruneRunRow {
                        trace_id: row_str(row, 0)?,
                        parent_trace_id: row_opt_str(row, 1)?,
                        status: row_str(row, 2)?,
                        started_at: row_str(row, 3)?,
                    })
                },
            )
            .await?;
            let unresolved_down: HashSet<String> = query_all(
                &conn,
                "SELECT DISTINCT run_id FROM feedback WHERE rating = 'down' AND resolved_at IS NULL",
                (),
                |row| row_str(row, 0),
            )
            .await?
            .into_iter()
            .collect();

            let mut run_by_id: HashMap<&str, &LightPruneRunRow> =
                HashMap::with_capacity(all_runs.len());
            let mut children_by_parent: HashMap<&str, Vec<&str>> = HashMap::new();
            for r in &all_runs {
                run_by_id.insert(r.trace_id.as_str(), r);
                if let Some(pid) = r.parent_trace_id.as_deref() {
                    children_by_parent
                        .entry(pid)
                        .or_default()
                        .push(r.trace_id.as_str());
                }
            }

            for root in &all_runs {
                if root.parent_trace_id.is_some() {
                    continue;
                }
                let Ok(root_dt) =
                    DateTime::parse_from_rfc3339(&root.started_at).map(|d| d.with_timezone(&Utc))
                else {
                    continue;
                };
                if root_dt >= cutoff {
                    continue;
                }

                let mut tree_ids: Vec<&str> = vec![root.trace_id.as_str()];
                let mut visited: HashSet<&str> = HashSet::from([root.trace_id.as_str()]);
                let mut idx = 0usize;
                let mut keep_tree = false;

                while idx < tree_ids.len() {
                    let cur_id = tree_ids[idx];
                    idx += 1;
                    if unresolved_down.contains(cur_id) {
                        keep_tree = true;
                        break;
                    }
                    if let Some(node) = run_by_id.get(cur_id) {
                        if is_active_status(&node.status) {
                            keep_tree = true;
                            break;
                        }
                    }
                    if let Some(kids) = children_by_parent.get(cur_id) {
                        for &kid in kids {
                            if visited.insert(kid) {
                                tree_ids.push(kid);
                            }
                        }
                    }
                }

                if !keep_tree {
                    for tid in tree_ids {
                        to_delete.insert(tid.to_string());
                    }
                }
            }
        }

        let mut trace_ids: Vec<String> = to_delete.into_iter().collect();
        trace_ids.sort();

        let mut deleted_runs = 0usize;
        let mut deleted_steps = 0usize;

        for chunk in trace_ids.chunks(400) {
            let placeholders = build_in_clause(chunk.len());
            let bind: Vec<Value> = chunk.iter().map(|s| Value::from(s.as_str())).collect();

            let steps_affected = conn
                .execute(
                    &format!("DELETE FROM run_steps WHERE trace_id IN ({placeholders})"),
                    bind.clone(),
                )
                .await
                .map_err(|e| e.to_string())?;
            deleted_steps += steps_affected as usize;

            conn.execute(
                &format!("DELETE FROM approvals WHERE trace_id IN ({placeholders})"),
                bind.clone(),
            )
            .await
            .map_err(|e| e.to_string())?;

            conn.execute(
                &format!("DELETE FROM human_inputs WHERE trace_id IN ({placeholders})"),
                bind.clone(),
            )
            .await
            .map_err(|e| e.to_string())?;

            conn.execute(
                &format!("DELETE FROM run_journal WHERE trace_id IN ({placeholders})"),
                bind.clone(),
            )
            .await
            .map_err(|e| e.to_string())?;

            conn.execute(
                &format!(
                    "DELETE FROM feedback WHERE run_id IN ({placeholders}) AND (rating != 'down' OR resolved_at IS NOT NULL)"
                ),
                bind.clone(),
            )
            .await
            .map_err(|e| e.to_string())?;

            let runs_affected = conn
                .execute(
                    &format!("DELETE FROM runs WHERE trace_id IN ({placeholders})"),
                    bind,
                )
                .await
                .map_err(|e| e.to_string())?;
            deleted_runs += runs_affected as usize;
        }

        if deleted_runs > 0 {
            let orphan_steps = conn
                .execute(
                    "DELETE FROM run_steps WHERE NOT EXISTS (SELECT 1 FROM runs r WHERE r.trace_id = run_steps.trace_id)",
                    (),
                )
                .await
                .map_err(|e| e.to_string())?;
            deleted_steps += orphan_steps as usize;
            conn.execute(
                "DELETE FROM run_journal WHERE NOT EXISTS (SELECT 1 FROM runs r WHERE r.trace_id = run_journal.trace_id)",
                (),
            )
            .await
            .map_err(|e| e.to_string())?;
            conn.execute(
                "DELETE FROM human_inputs WHERE NOT EXISTS (SELECT 1 FROM runs r WHERE r.trace_id = human_inputs.trace_id)",
                (),
            )
            .await
            .map_err(|e| e.to_string())?;
        }

        if let Some(cutoff) = cutoff_opt {
            let test_rows = query_all(
                &conn,
                "SELECT id, started_at FROM test_token_usage",
                (),
                |row| Ok((row_i64(row, 0)?, row_str(row, 1)?)),
            )
            .await?;
            let expired_ids: Vec<i64> = test_rows
                .into_iter()
                .filter_map(|(id, ts)| {
                    DateTime::parse_from_rfc3339(&ts)
                        .ok()
                        .filter(|dt| dt.with_timezone(&Utc) < cutoff)
                        .map(|_| id)
                })
                .collect();
            for chunk in expired_ids.chunks(400) {
                let placeholders = build_in_clause(chunk.len());
                let bind: Vec<Value> = chunk.iter().map(|&id| Value::from(id)).collect();
                conn.execute(
                    &format!("DELETE FROM test_token_usage WHERE id IN ({placeholders})"),
                    bind,
                )
                .await
                .map_err(|e| e.to_string())?;
            }

            let skip_rows = query_all(
                &conn,
                "SELECT id, created_at FROM trigger_skip_events",
                (),
                |row| Ok((row_i64(row, 0)?, row_str(row, 1)?)),
            )
            .await?;
            let expired_skip_ids: Vec<i64> = skip_rows
                .into_iter()
                .filter_map(|(id, ts)| {
                    DateTime::parse_from_rfc3339(&ts)
                        .ok()
                        .filter(|dt| dt.with_timezone(&Utc) < cutoff)
                        .map(|_| id)
                })
                .collect();
            for chunk in expired_skip_ids.chunks(400) {
                let placeholders = build_in_clause(chunk.len());
                let bind: Vec<Value> = chunk.iter().map(|&id| Value::from(id)).collect();
                conn.execute(
                    &format!("DELETE FROM trigger_skip_events WHERE id IN ({placeholders})"),
                    bind,
                )
                .await
                .map_err(|e| e.to_string())?;
            }
        }

        let now_kv = crate::store::turso::tool_kv::format_kv_timestamp(Utc::now());
        conn.execute(
            "DELETE FROM tool_kv WHERE expires_at <= ?1",
            db::params![now_kv],
        )
        .await
        .map_err(|e| e.to_string())?;
        drop(conn);
        self.purge_expired_l1_kv();

        Ok(StorePruneResult {
            deleted_runs,
            deleted_steps,
        })
    }

    /// Checkpoints the WAL and compacts free database pages via `VACUUM`.
    pub async fn compact_database(&self) -> Result<(), String> {
        let conn = self.conn.lock().await;
        let mut reader_guards = Vec::with_capacity(self.read_conns.len());
        for rc in &self.read_conns {
            reader_guards.push(rc.lock().await);
        }
        if let Ok(mut rows) = conn.query("PRAGMA wal_checkpoint(TRUNCATE)", ()).await {
            while matches!(rows.next().await, Ok(Some(_))) {}
        }
        conn.execute("VACUUM", ()).await.map_err(|e| e.to_string())?;
        if let Ok(mut rows) = conn.query("PRAGMA wal_checkpoint(TRUNCATE)", ()).await {
            while matches!(rows.next().await, Ok(Some(_))) {}
        }
        drop(reader_guards);
        Ok(())
    }
}

/// Removes expired content-addressed files from `<marklet_home>/attachments` older than `run_retention_days`.
pub fn prune_expired_attachments(
    marklet_home: &Path,
    policy: &RetentionPolicyConfig,
) -> (usize, u64) {
    let mut policy = policy.clone();
    policy.sanitize();
    if policy.run_retention_days == 0 {
        return (0, 0);
    }
    let dir = attachments_dir(marklet_home);
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return (0, 0);
    };
    let max_age = StdDuration::from_secs(u64::from(policy.run_retention_days) * 86_400);
    let Some(cutoff) = SystemTime::now().checked_sub(max_age) else {
        return (0, 0);
    };
    let mut removed_files = 0usize;
    let mut removed_bytes = 0u64;
    for entry in rd.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !is_valid_attachment_filename(&name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if modified < cutoff && std::fs::remove_file(entry.path()).is_ok() {
            removed_files += 1;
            removed_bytes = removed_bytes.saturating_add(meta.len());
        }
    }
    (removed_files, removed_bytes)
}
