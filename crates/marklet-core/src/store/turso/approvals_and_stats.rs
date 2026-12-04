use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Local, Utc};
use serde_json::Value as JsonValue;

use crate::engine::events::{
    ApprovalRequestRecord, ApprovalStatus, RunOrigin, RunRecord, RunStatus, SessionSummary,
};
use crate::llm::TokenUsage;

use super::rows::{
    collect_descendant_trace_ids, preview_input, query_all, query_optional, row_i64, row_opt_str,
    row_str, row_to_approval, row_to_run, row_to_step, APPROVAL_SELECT_COLS, RUN_SELECT_COLS,
    STEP_SELECT_COLS,
};
use super::runs_and_steps::RunListFilter;
use super::sqlite_shim::{params, Value};
use super::{
    ActiveRunSummary, DailyStatsPoint, RawModelStats, RawStatsAggregate, TursoStore,
    WorkflowUsageStats,
};

impl TursoStore {
    pub async fn insert_approval(&self, apr: &ApprovalRequestRecord) -> Result<(), String> {
        let conn = self.conn.lock().await;
        let args_str = serde_json::to_string(&apr.arguments).unwrap_or_else(|_| "{}".into());
        let edited_str = apr
            .edited_args
            .as_ref()
            .and_then(|v| serde_json::to_string(v).ok());
        let p = vec![
            Value::from(apr.approval_id.as_str()),
            Value::from(apr.trace_id.as_str()),
            Value::from(apr.session_id.as_str()),
            Value::from(apr.workspace_id.as_str()),
            Value::from(apr.workflow_name.as_str()),
            Value::from(apr.step_id.as_str()),
            Value::from(apr.tool_name.as_str()),
            Value::from(args_str),
            Value::from(apr.status.as_str()),
            Value::from(apr.reason.as_deref()),
            Value::from(apr.decided_by.as_deref()),
            Value::from(apr.created_at.as_str()),
            Value::from(apr.decided_at.as_deref()),
            Value::from(apr.expires_at.as_str()),
            Value::from(edited_str),
        ];
        conn.execute(
            "INSERT INTO approvals (approval_id, trace_id, session_id, workspace_id, workflow_name, step_id, tool_name, arguments_json, status, reason, decided_by, created_at, decided_at, expires_at, edited_args_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            p,
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn resolve_approval_row(
        &self,
        approval_id: &str,
        status: ApprovalStatus,
        reason: Option<&str>,
        decided_by: Option<&str>,
        decided_at: &str,
        edited_args: Option<&JsonValue>,
    ) -> Result<(), String> {
        let edited_str = edited_args.and_then(|v| serde_json::to_string(v).ok());
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE approvals SET status = ?2, reason = ?3, decided_by = ?4, decided_at = ?5, edited_args_json = ?6 WHERE approval_id = ?1",
            params![
                approval_id,
                status.as_str(),
                reason,
                decided_by,
                decided_at,
                edited_str
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn get_approval(
        &self,
        approval_id: &str,
    ) -> Result<Option<ApprovalRequestRecord>, String> {
        let conn = self.conn.lock().await;
        let sql = format!("SELECT {APPROVAL_SELECT_COLS} FROM approvals WHERE approval_id = ?1");
        query_optional(&conn, &sql, params![approval_id], row_to_approval).await
    }

    pub async fn list_pending_approvals(&self) -> Result<Vec<ApprovalRequestRecord>, String> {
        let conn = self.conn.lock().await;
        let sql = format!(
            "SELECT {APPROVAL_SELECT_COLS} FROM approvals WHERE status = 'pending' ORDER BY created_at DESC"
        );
        query_all(&conn, &sql, (), row_to_approval).await
    }

    pub async fn list_session_summaries(
        &self,
        workspace_id: Option<&str>,
        status: Option<&str>,
        query: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SessionSummary>, String> {
        self.list_session_summaries_with_filter(&RunListFilter {
            workspace_id,
            status,
            query,
            limit,
            ..Default::default()
        })
        .await
    }

    pub async fn list_session_summaries_filtered(
        &self,
        workspace_id: Option<&str>,
        status: Option<&str>,
        source_filter: Option<&str>,
        hide_empty: bool,
        query: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SessionSummary>, String> {
        self.list_session_summaries_with_filter(&RunListFilter {
            workspace_id,
            status,
            source: source_filter,
            hide_empty,
            query,
            limit,
            ..Default::default()
        })
        .await
    }

    pub async fn list_session_summaries_with_filter(
        &self,
        filter: &RunListFilter<'_>,
    ) -> Result<Vec<SessionSummary>, String> {
        let runs = self
            .list_runs_with_filter(&RunListFilter {
                status: None,
                query: None,
                limit: filter.limit.max(200),
                ..*filter
            })
            .await?;
        let latest_scoped_id = if filter.hide_empty {
            self.latest_scoped_trace_id(filter).await?
        } else {
            None
        };
        let pending = self.list_pending_approvals().await?;
        let mut pending_by_session: HashMap<String, usize> = HashMap::new();
        for apr in pending {
            *pending_by_session.entry(apr.session_id).or_default() += 1;
        }

        let mut grouped: BTreeMap<String, Vec<RunRecord>> = BTreeMap::new();
        let mut order: Vec<String> = Vec::new();
        for r in runs {
            if !grouped.contains_key(&r.session_id) {
                order.push(r.session_id.clone());
            }
            grouped.entry(r.session_id.clone()).or_default().push(r);
        }

        let q_lower = filter
            .query
            .map(|q| q.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());

        let mut summaries = Vec::new();
        for sid in order {
            let Some(group) = grouped.get(&sid) else {
                continue;
            };
            let latest = &group[0];
            let earliest = &group[group.len() - 1];
            let pending_count = pending_by_session.get(&sid).copied().unwrap_or(0);

            if let Some(st) = filter
                .status
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != "all")
            {
                let matches_status = if st == "waiting_approval" {
                    matches!(
                        latest.status,
                        RunStatus::WaitingApproval | RunStatus::WaitingInput
                    )
                } else {
                    latest.status.as_str() == st
                };
                if !matches_status {
                    continue;
                }
            }

            let mut total_tokens = TokenUsage::default();
            let mut total_latency = 0u64;
            for r in group {
                total_tokens.add(&r.total_tokens);
                total_latency += r.latency_ms;
            }

            let has_latest_scoped = latest_scoped_id
                .as_deref()
                .is_some_and(|id| group.iter().any(|r| r.trace_id == id));

            if filter.hide_empty
                && !has_latest_scoped
                && total_tokens.total_tokens == 0
                && !matches!(
                    latest.status,
                    RunStatus::Queued
                        | RunStatus::Running
                        | RunStatus::WaitingApproval
                        | RunStatus::WaitingInput
                        | RunStatus::Failed
                        | RunStatus::Rejected
                )
            {
                continue;
            }

            let input_preview = preview_input(&latest.input_json);
            let output_preview = latest
                .final_output
                .as_deref()
                .or(latest.error.as_deref())
                .unwrap_or("")
                .chars()
                .take(140)
                .collect::<String>();

            if let Some(q) = &q_lower {
                let hay = format!(
                    "{} {} {} {} {} {} {}",
                    sid,
                    latest.trace_id,
                    latest.workflow_name,
                    latest.workspace_name,
                    input_preview,
                    output_preview,
                    latest.input_json
                )
                .to_ascii_lowercase();
                if !hay.contains(q) {
                    continue;
                }
            }

            summaries.push(SessionSummary {
                session_id: sid,
                latest_trace_id: latest.trace_id.clone(),
                workspace_id: latest.workspace_id.clone(),
                workspace_name: latest.workspace_name.clone(),
                workflow_name: latest.workflow_name.clone(),
                source: latest.source.clone(),
                origin: latest.origin.clone(),
                status: latest.status,
                run_count: group.len(),
                pending_approvals: pending_count,
                input_preview,
                output_preview,
                total_tokens,
                latency_ms: total_latency,
                started_at: earliest.started_at.clone(),
                updated_at: latest
                    .finished_at
                    .clone()
                    .unwrap_or_else(|| latest.started_at.clone()),
            });

            if summaries.len() >= filter.limit {
                break;
            }
        }
        Ok(summaries)
    }

    pub async fn list_active_runs(
        &self,
        workspace_id: Option<&str>,
    ) -> Result<Vec<ActiveRunSummary>, String> {
        let conn = self.conn.lock().await;
        let sql = format!("SELECT {RUN_SELECT_COLS} FROM runs ORDER BY started_at DESC");
        let all_runs = query_all(&conn, &sql, (), row_to_run).await?;
        let excluded_ids = collect_descendant_trace_ids(&all_runs, |r| {
            r.origin.is_isolated()
                || r.source.eq_ignore_ascii_case("eval")
                || r.source.eq_ignore_ascii_case("debug")
        });
        let now = Utc::now();
        let mut out = Vec::new();
        for run in all_runs {
            if !matches!(
                run.status,
                RunStatus::Queued
                    | RunStatus::Running
                    | RunStatus::WaitingApproval
                    | RunStatus::WaitingInput
            ) {
                continue;
            }
            if excluded_ids.contains(&run.trace_id) {
                continue;
            }
            if let Some(ws) = workspace_id {
                if !ws.is_empty() && ws != "all" && run.workspace_id != ws {
                    continue;
                }
            }
            let current_step_id = query_optional(
                &conn,
                "SELECT step_id FROM run_steps WHERE trace_id = ?1 ORDER BY step_index DESC, id DESC LIMIT 1",
                params![run.trace_id.as_str()],
                |row| row_str(row, 0),
            )
            .await?;
            let elapsed_ms = DateTime::parse_from_rfc3339(&run.started_at)
                .map(|dt| (now - dt.with_timezone(&Utc)).num_milliseconds().max(0) as u64)
                .unwrap_or(run.latency_ms);
            out.push(ActiveRunSummary {
                trace_id: run.trace_id,
                session_id: run.session_id,
                workspace_id: run.workspace_id,
                workspace_name: run.workspace_name,
                workflow_name: run.workflow_name,
                source: run.source,
                status: run.status,
                current_step_id,
                started_at: run.started_at,
                elapsed_ms,
                total_tokens: run.total_tokens,
            });
        }
        Ok(out)
    }

    pub async fn aggregate_stats(
        &self,
        workspace_id: Option<&str>,
        since_iso: Option<&str>,
    ) -> Result<RawStatsAggregate, String> {
        let conn = self.conn.lock().await;
        let since_dt = since_iso
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc));

        let run_sql = format!("SELECT {RUN_SELECT_COLS} FROM runs ORDER BY started_at DESC");
        let runs = query_all(&conn, &run_sql, (), row_to_run).await?;
        let excluded_ids = collect_descendant_trace_ids(&runs, |r| {
            r.origin.is_isolated()
                || r.source.eq_ignore_ascii_case("eval")
                || r.source.eq_ignore_ascii_case("debug")
        });

        let mut agg = RawStatsAggregate::default();
        let mut latency_sum: u64 = 0;
        let mut latency_count: usize = 0;
        let mut matched_traces: HashMap<String, DateTime<Utc>> = HashMap::new();
        let mut daily_map: BTreeMap<String, DailyStatsPoint> = BTreeMap::new();
        let mut wf_map: BTreeMap<(String, String, String), (WorkflowUsageStats, u64, usize)> =
            BTreeMap::new();

        for run in runs {
            if excluded_ids.contains(&run.trace_id) {
                continue;
            }
            if let Some(ws) = workspace_id {
                if !ws.is_empty() && ws != "all" && run.workspace_id != ws {
                    continue;
                }
            }
            let started_dt = DateTime::parse_from_rfc3339(&run.started_at)
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or_else(|_| Utc::now());
            if let Some(min_dt) = since_dt {
                if started_dt < min_dt {
                    continue;
                }
            }

            matched_traces.insert(run.trace_id.clone(), started_dt);
            agg.total_runs += 1;
            match run.status {
                RunStatus::Completed => agg.completed_runs += 1,
                RunStatus::Failed => agg.failed_runs += 1,
                RunStatus::Rejected => agg.rejected_runs += 1,
                RunStatus::Cancelled => agg.cancelled_runs += 1,
                RunStatus::Queued => agg.queued_runs += 1,
                RunStatus::Running => agg.running_runs += 1,
                RunStatus::WaitingApproval | RunStatus::WaitingInput => {
                    agg.waiting_approval_runs += 1
                }
            }
            agg.tokens.add(&run.total_tokens);
            if run.latency_ms > 0 {
                latency_sum += run.latency_ms;
                latency_count += 1;
            }

            let day_key = started_dt.with_timezone(&Local).format("%Y-%m-%d").to_string();
            let day = daily_map.entry(day_key.clone()).or_insert_with(|| DailyStatsPoint {
                date: day_key,
                runs: 0,
                completed: 0,
                failed: 0,
                total_tokens: 0,
            });
            day.runs += 1;
            if run.status == RunStatus::Completed {
                day.completed += 1;
            } else if matches!(run.status, RunStatus::Failed | RunStatus::Rejected) {
                day.failed += 1;
            }
            day.total_tokens += run.total_tokens.total_tokens;

            let wf_key = (
                run.workspace_id.clone(),
                run.workspace_name.clone(),
                run.workflow_name.clone(),
            );
            let entry = wf_map.entry(wf_key).or_insert_with(|| {
                (
                    WorkflowUsageStats {
                        workflow_name: run.workflow_name.clone(),
                        workspace_id: run.workspace_id.clone(),
                        workspace_name: run.workspace_name.clone(),
                        runs: 0,
                        completed: 0,
                        failed: 0,
                        avg_latency_ms: 0,
                        total_tokens: TokenUsage::default(),
                    },
                    0,
                    0,
                )
            });
            entry.0.runs += 1;
            if run.status == RunStatus::Completed {
                entry.0.completed += 1;
            } else if matches!(run.status, RunStatus::Failed | RunStatus::Rejected) {
                entry.0.failed += 1;
            }
            entry.0.total_tokens.add(&run.total_tokens);
            if run.latency_ms > 0 {
                entry.1 += run.latency_ms;
                entry.2 += 1;
            }
        }

        if latency_count > 0 {
            agg.avg_latency_ms = latency_sum / latency_count as u64;
        }
        agg.daily = daily_map.into_values().collect();

        let mut wf_list: Vec<WorkflowUsageStats> = wf_map
            .into_values()
            .map(|(mut w, l_sum, l_cnt)| {
                if l_cnt > 0 {
                    w.avg_latency_ms = l_sum / l_cnt as u64;
                }
                w
            })
            .collect();
        wf_list.sort_by(|a, b| {
            b.total_tokens
                .total_tokens
                .cmp(&a.total_tokens.total_tokens)
                .then_with(|| b.runs.cmp(&a.runs))
        });
        agg.by_workflow = wf_list;

        if !matched_traces.is_empty() {
            let step_sql = format!(
                "SELECT {STEP_SELECT_COLS} FROM run_steps WHERE model IS NOT NULL AND TRIM(model) != ''"
            );
            let step_rows = query_all(&conn, &step_sql, (), row_to_step).await?;
            let mut model_map: BTreeMap<String, RawModelStats> = BTreeMap::new();
            for step in step_rows {
                if !matched_traces.contains_key(&step.trace_id) {
                    continue;
                }
                let Some(model_name) = step.model.filter(|m| !m.trim().is_empty()) else {
                    continue;
                };
                let entry = model_map.entry(model_name.clone()).or_insert_with(|| RawModelStats {
                    model: model_name,
                    calls: 0,
                    tokens: TokenUsage::default(),
                });
                entry.calls += 1;
                entry.tokens.add(&step.token_usage);
            }
            let mut model_list: Vec<RawModelStats> = model_map.into_values().collect();
            model_list.sort_by(|a, b| {
                b.tokens
                    .total_tokens
                    .cmp(&a.tokens.total_tokens)
                    .then_with(|| b.calls.cmp(&a.calls))
            });
            agg.by_model = model_list;
        }

        Ok(agg)
    }

    pub async fn latest_scheduled_run(
        &self,
        workspace_id: &str,
        workflow_name: &str,
    ) -> Result<Option<(String, String, RunStatus)>, String> {
        let conn = self.conn.lock().await;
        query_optional(
            &conn,
            "SELECT trace_id, started_at, status FROM runs WHERE workspace_id = ?1 AND workflow_name = ?2 AND source = 'schedule' ORDER BY started_at DESC LIMIT 1",
            params![workspace_id, workflow_name],
            |row| {
                let trace_id = row_str(row, 0)?;
                let started_at = row_str(row, 1)?;
                let status_str = row_str(row, 2)?;
                Ok((trace_id, started_at, RunStatus::from_str(&status_str)))
            },
        )
        .await
    }

    pub async fn latest_run_for_workflow(
        &self,
        workspace_id: &str,
        workflow_name: &str,
    ) -> Result<Option<(String, String, RunStatus)>, String> {
        let conn = self.conn.lock().await;
        let sql = format!(
            "SELECT {RUN_SELECT_COLS} FROM runs WHERE workspace_id = ?1 ORDER BY started_at DESC"
        );
        let ws_runs = query_all(&conn, &sql, params![workspace_id], row_to_run).await?;
        let excluded_ids = collect_descendant_trace_ids(&ws_runs, |r| {
            r.origin.is_isolated()
                || r.source.eq_ignore_ascii_case("eval")
                || r.source.eq_ignore_ascii_case("debug")
        });
        Ok(ws_runs
            .into_iter()
            .find(|r| r.workflow_name == workflow_name && !excluded_ids.contains(&r.trace_id))
            .map(|r| (r.trace_id, r.started_at, r.status)))
    }

    /// Returns `true` if a workflow checkpoint key has already been committed for this workspace + workflow.
    pub async fn has_checkpoint(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        checkpoint_key: &str,
    ) -> Result<bool, String> {
        let conn = self.conn.lock().await;
        let found = query_optional(
            &conn,
            "SELECT 1 FROM workflow_checkpoints WHERE workspace_id = ?1 AND workflow_name = ?2 AND checkpoint_key = ?3 LIMIT 1",
            params![workspace_id, workflow_name, checkpoint_key],
            |row| row_i64(row, 0),
        )
        .await?;
        Ok(found.is_some())
    }

    /// Commits a checkpoint key after the corresponding item/sub-workflow succeeds.
    pub async fn commit_checkpoint(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        checkpoint_key: &str,
        trace_id: &str,
    ) -> Result<(), String> {
        let now = Utc::now().to_rfc3339();
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO workflow_checkpoints (workspace_id, workflow_name, checkpoint_key, trace_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(workspace_id, workflow_name, checkpoint_key) DO UPDATE SET trace_id = excluded.trace_id, created_at = excluded.created_at",
            params![workspace_id, workflow_name, checkpoint_key, trace_id, now],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Clears committed checkpoints for a workflow (all keys or a single key).
    pub async fn clear_checkpoints(
        &self,
        workspace_id: &str,
        workflow_name: &str,
    ) -> Result<(), String> {
        let conn = self.conn.lock().await;
        conn.execute(
            "DELETE FROM workflow_checkpoints WHERE workspace_id = ?1 AND workflow_name = ?2",
            params![workspace_id, workflow_name],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Computes effective total tokens consumed by a workflow since `since_rfc3339`,
    /// returning `(used_tokens, oldest_consuming_started_at)` for exact rolling-window `resets_at`.
    pub async fn workflow_window_token_usage(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        since_rfc3339: &str,
        exclude_trace_id: Option<&str>,
    ) -> Result<(u64, Option<String>), String> {
        let since_dt = DateTime::parse_from_rfc3339(since_rfc3339)
            .map(|dt| dt.with_timezone(&Utc))
            .map_err(|e| format!("invalid timestamp `{since_rfc3339}`: {e}"))?;

        let conn = self.conn.lock().await;
        let ws_runs = query_all(
            &conn,
            &format!("SELECT {RUN_SELECT_COLS} FROM runs WHERE workspace_id = ?1"),
            params![workspace_id],
            row_to_run,
        )
        .await?;
        let eval_tree_ids = collect_descendant_trace_ids(&ws_runs, |r| {
            r.origin.is_eval() || r.source.eq_ignore_ascii_case("eval")
        });

        let rows = query_all(
            &conn,
            "SELECT r.trace_id, MAX(r.total_tokens, COALESCE((SELECT SUM(s.total_tokens) FROM run_steps s WHERE s.trace_id = r.trace_id), 0)) AS effective_tokens, r.started_at, r.origin_json, r.source
             FROM runs r
             WHERE r.workspace_id = ?1 AND r.workflow_name = ?2
             ORDER BY r.started_at DESC",
            params![workspace_id, workflow_name],
            |row| {
                Ok((
                    row_str(row, 0)?,
                    row_i64(row, 1)?,
                    row_str(row, 2)?,
                    row_opt_str(row, 3)?,
                    row_str(row, 4)?,
                ))
            },
        )
        .await?;

        let mut total = 0u64;
        let mut oldest_dt: Option<DateTime<Utc>> = None;
        for (trace_id, effective_tokens, started_at, origin_json, source) in rows {
            if exclude_trace_id == Some(trace_id.as_str()) {
                continue;
            }
            if eval_tree_ids.contains(&trace_id) {
                continue;
            }
            let origin = origin_json
                .as_deref()
                .and_then(|s| serde_json::from_str::<RunOrigin>(s).ok())
                .unwrap_or_else(|| RunOrigin::from_source(&source));
            if origin.is_eval() || source.eq_ignore_ascii_case("eval") {
                continue;
            }
            if let Ok(started_dt) =
                DateTime::parse_from_rfc3339(&started_at).map(|d| d.with_timezone(&Utc))
            {
                if started_dt >= since_dt {
                    let tokens = effective_tokens.max(0) as u64;
                    total = total.saturating_add(tokens);
                    if tokens > 0 {
                        match oldest_dt {
                            None => oldest_dt = Some(started_dt),
                            Some(cur) if started_dt < cur => oldest_dt = Some(started_dt),
                            _ => {}
                        }
                    }
                }
            }
        }

        let test_rows = query_all(
            &conn,
            "SELECT total_tokens, started_at
             FROM test_token_usage
             WHERE workspace_id = ?1 AND workflow_name = ?2
             ORDER BY started_at DESC",
            params![workspace_id, workflow_name],
            |row| Ok((row_i64(row, 0)?, row_str(row, 1)?)),
        )
        .await?;

        for (tokens_i64, started_at) in test_rows {
            if let Ok(started_dt) =
                DateTime::parse_from_rfc3339(&started_at).map(|d| d.with_timezone(&Utc))
            {
                if started_dt >= since_dt {
                    let tokens = tokens_i64.max(0) as u64;
                    total = total.saturating_add(tokens);
                    if tokens > 0 {
                        match oldest_dt {
                            None => oldest_dt = Some(started_dt),
                            Some(cur) if started_dt < cur => oldest_dt = Some(started_dt),
                            _ => {}
                        }
                    }
                }
            }
        }
        Ok((total, oldest_dt.map(|dt| dt.to_rfc3339())))
    }

    pub async fn record_test_token_usage(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        total_tokens: u64,
        started_at: &str,
    ) -> Result<(), String> {
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO test_token_usage (workspace_id, workflow_name, total_tokens, started_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                workspace_id,
                workflow_name,
                total_tokens.min(i64::MAX as u64) as i64,
                started_at
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Computes effective total tokens consumed by a workflow since `since_rfc3339`.
    pub async fn workflow_tokens_since(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        since_rfc3339: &str,
        exclude_trace_id: Option<&str>,
    ) -> Result<u64, String> {
        let (total, _) = self
            .workflow_window_token_usage(workspace_id, workflow_name, since_rfc3339, exclude_trace_id)
            .await?;
        Ok(total)
    }
}
