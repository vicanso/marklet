use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::config::actors::{Actor, ActorKind};
use crate::engine::events::{
    ApprovalRequestRecord, ApprovalStatus, RunOrigin, RunRecord, RunRecoveryEvent, RunStatus,
    SessionSummary,
};
use crate::llm::TokenUsage;

use super::rows::{
    collect_descendant_trace_ids_with, parse_run_actor, parse_run_origin, preview_input, query_all,
    query_optional, row_i64, row_opt_str, row_str, row_to_approval, row_to_approval_with_context,
    APPROVAL_SELECT_COLS,
};
use super::runs_and_steps::RunListFilter;
use crate::store::db::{params, Connection, Value};
use super::{
    ActiveRunSummary, DailyStatsPoint, RawModelStats, RawStatsAggregate, TursoStore,
    WorkflowUsageStats,
};

fn is_eval_origin_or_source(origin_json: Option<&str>, source: &str) -> bool {
    if source.eq_ignore_ascii_case("eval") {
        return true;
    }
    parse_run_origin(origin_json, source).is_eval()
}

fn is_isolated_origin_or_source(origin_json: Option<&str>, source: &str) -> bool {
    if source.eq_ignore_ascii_case("eval") || source.eq_ignore_ascii_case("debug") {
        return true;
    }
    parse_run_origin(origin_json, source).is_isolated()
}

async fn any_ancestor_matches(
    conn: &Connection,
    start_parent_id: Option<String>,
    pred: fn(Option<&str>, &str) -> bool,
) -> Result<bool, String> {
    let mut visited = std::collections::HashSet::new();
    let mut cur = start_parent_id;
    while let Some(pid) = cur {
        if !visited.insert(pid.clone()) {
            break;
        }
        let parent_row = query_optional(
            conn,
            "SELECT parent_trace_id, origin_json, source FROM runs WHERE trace_id = ?1",
            params![pid.as_str()],
            |row| Ok((row_opt_str(row, 0)?, row_opt_str(row, 1)?, row_str(row, 2)?)),
        )
        .await?;
        let Some((next_parent, origin_json, source)) = parent_row else {
            break;
        };
        if pred(origin_json.as_deref(), &source) {
            return Ok(true);
        }
        cur = next_parent;
    }
    Ok(false)
}

struct LightStatsRunRow {
    trace_id: String,
    workspace_id: String,
    workspace_name: String,
    workflow_name: String,
    source: String,
    parent_trace_id: Option<String>,
    status: RunStatus,
    tokens: TokenUsage,
    latency_ms: u64,
    started_at: String,
    origin: RunOrigin,
}

impl TursoStore {
    pub async fn insert_approval(&self, apr: &ApprovalRequestRecord) -> Result<(), String> {
        self.insert_approval_with_position(apr, None).await
    }

    pub async fn insert_approval_with_position(
        &self,
        apr: &ApprovalRequestRecord,
        call_position: Option<&str>,
    ) -> Result<(), String> {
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
            Value::from(call_position),
        ];
        conn.execute(
            "INSERT INTO approvals (approval_id, trace_id, session_id, workspace_id, workflow_name, step_id, tool_name, arguments_json, status, reason, decided_by, created_at, decided_at, expires_at, edited_args_json, call_position)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            p,
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn list_pending_approvals_with_position_for_trace(
        &self,
        trace_id: &str,
    ) -> Result<Vec<(ApprovalRequestRecord, Option<String>)>, String> {
        let conn = self.read_conn().await;
        let sql = format!(
            "SELECT {APPROVAL_SELECT_COLS}, call_position FROM approvals WHERE trace_id = ?1 AND status = 'pending' ORDER BY created_at ASC"
        );
        query_all(&conn, &sql, params![trace_id], |row| {
            let apr = row_to_approval(row)?;
            let pos = row_opt_str(row, 15)?;
            Ok((apr, pos))
        })
        .await
    }

    pub async fn list_all_approvals_with_position_for_trace(
        &self,
        trace_id: &str,
    ) -> Result<Vec<(ApprovalRequestRecord, Option<String>)>, String> {
        let conn = self.read_conn().await;
        let sql = format!(
            "SELECT {APPROVAL_SELECT_COLS}, call_position FROM approvals WHERE trace_id = ?1 AND call_position IS NOT NULL ORDER BY created_at ASC"
        );
        query_all(&conn, &sql, params![trace_id], |row| {
            let apr = row_to_approval(row)?;
            let pos = row_opt_str(row, 15)?;
            Ok((apr, pos))
        })
        .await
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
        let conn = self.read_conn().await;
        let sql = "SELECT a.approval_id, a.trace_id, a.session_id, a.workspace_id, a.workflow_name,
                          a.step_id, a.tool_name, a.arguments_json, a.status, a.reason,
                          a.decided_by, a.created_at, a.decided_at, a.expires_at, a.edited_args_json,
                          COALESCE(NULLIF(TRIM(r.workspace_name), ''), w.name),
                          r.source, r.origin_json, r.actor_json
                   FROM approvals a
                   LEFT JOIN runs r ON r.trace_id = a.trace_id
                   LEFT JOIN workspaces w ON w.id = a.workspace_id
                   WHERE a.status = 'pending'
                   ORDER BY a.created_at DESC";
        query_all(&conn, sql, (), row_to_approval_with_context).await
    }

    pub async fn get_run_origin_and_actor(
        &self,
        trace_id: &str,
    ) -> Result<Option<(RunOrigin, Actor)>, String> {
        let conn = self.read_conn().await;
        query_optional(
            &conn,
            "SELECT source, origin_json, actor_json FROM runs WHERE trace_id = ?1",
            params![trace_id],
            |row| {
                let source = row_str(row, 0)?;
                let origin_json = row_opt_str(row, 1)?;
                let actor_json = row_opt_str(row, 2)?;
                let origin = parse_run_origin(origin_json.as_deref(), &source);
                let actor = parse_run_actor(actor_json.as_deref(), &origin, &source);
                Ok((origin, actor))
            },
        )
        .await
    }

    pub async fn count_pending_approvals(&self) -> Result<usize, String> {
        let conn = self.read_conn().await;
        let count = query_optional(
            &conn,
            "SELECT COUNT(*) FROM approvals WHERE status = 'pending'",
            (),
            |row| row_i64(row, 0),
        )
        .await?
        .unwrap_or(0);
        Ok(count.max(0) as usize)
    }

    async fn pending_approval_counts_by_session(&self) -> Result<HashMap<String, usize>, String> {
        let conn = self.read_conn().await;
        let rows = query_all(
            &conn,
            "SELECT session_id, COUNT(*) FROM approvals WHERE status = 'pending' GROUP BY session_id",
            (),
            |row| Ok((row_str(row, 0)?, row_i64(row, 1)?)),
        )
        .await?;
        let mut out = HashMap::with_capacity(rows.len());
        for (sid, cnt) in rows {
            if cnt > 0 {
                out.insert(sid, cnt as usize);
            }
        }
        Ok(out)
    }

    pub async fn has_inflight_run(
        &self,
        workspace_id: &str,
        workflow_name: &str,
    ) -> Result<bool, String> {
        let conn = self.read_conn().await;
        let rows = query_all(
            &conn,
            "SELECT parent_trace_id, origin_json, source
             FROM runs
             WHERE workspace_id = ?1
               AND workflow_name = ?2
               AND status IN ('queued', 'running', 'waiting_approval', 'waiting_input')
               AND LOWER(TRIM(COALESCE(origin_kind, ''))) NOT IN ('debug', 'eval')
               AND LOWER(TRIM(source)) NOT IN ('debug', 'eval')",
            params![workspace_id, workflow_name],
            |row| Ok((row_opt_str(row, 0)?, row_opt_str(row, 1)?, row_str(row, 2)?)),
        )
        .await?;
        for (parent_trace_id, origin_json, source) in rows {
            if is_isolated_origin_or_source(origin_json.as_deref(), &source) {
                continue;
            }
            if any_ancestor_matches(&conn, parent_trace_id, is_isolated_origin_or_source).await? {
                continue;
            }
            return Ok(true);
        }
        Ok(false)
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
        let sub_filter = RunListFilter {
            status: None,
            query: None,
            offset: 0,
            limit: filter.offset.saturating_add(filter.limit).max(200),
            ..*filter
        };
        let (runs, pending_by_session) = tokio::try_join!(
            self.list_runs_with_filter(&sub_filter),
            self.pending_approval_counts_by_session(),
        )?;
        Ok(build_session_summaries_from_runs(
            &runs,
            &pending_by_session,
            filter,
        ))
    }

    pub async fn list_runs_and_sessions_page_with_filter(
        &self,
        filter: &RunListFilter<'_>,
    ) -> Result<(Vec<RunRecord>, bool, Vec<SessionSummary>), String> {
        let has_status = filter
            .status
            .map(str::trim)
            .is_some_and(|s| !s.is_empty() && s != "all");
        let has_query = filter
            .query
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());

        if filter.offset == 0 && !has_status && !has_query {
            let page_limit = filter.limit.max(1);
            let session_window = page_limit.max(200);
            let sub_filter = RunListFilter {
                limit: session_window,
                ..*filter
            };
            let ((mut runs, raw_has_more), pending_by_session) = tokio::try_join!(
                self.list_runs_page_with_filter(&sub_filter),
                self.pending_approval_counts_by_session(),
            )?;
            let sessions = build_session_summaries_from_runs(&runs, &pending_by_session, filter);
            let has_more = runs.len() > page_limit || raw_has_more;
            if runs.len() > page_limit {
                runs.truncate(page_limit);
            }
            return Ok((runs, has_more, sessions));
        }

        let (sessions, (runs, has_more)) = tokio::try_join!(
            self.list_session_summaries_with_filter(filter),
            self.list_runs_page_with_filter(filter),
        )?;
        Ok((runs, has_more, sessions))
    }

    pub async fn list_active_runs(
        &self,
        workspace_id: Option<&str>,
    ) -> Result<Vec<ActiveRunSummary>, String> {
        let conn = self.read_conn().await;
        let ws_filter = workspace_id
            .map(str::trim)
            .filter(|w| !w.is_empty() && *w != "all");
        let mut sql = "SELECT trace_id, session_id, workspace_id, workspace_name, workflow_name,
                source, parent_trace_id, status, prompt_tokens, completion_tokens, total_tokens,
                cached_prompt_tokens, reasoning_tokens, usage_estimated, latency_ms, started_at,
                origin_json
         FROM runs
         WHERE status IN ('queued', 'running', 'waiting_approval', 'waiting_input')"
            .to_string();
        let mut bind: Vec<Value> = Vec::new();
        if let Some(ws) = ws_filter {
            bind.push(Value::from(ws));
            sql.push_str(&format!(" AND workspace_id = ?{}", bind.len()));
        }
        sql.push_str(" ORDER BY started_at DESC");

        let active_rows = query_all(&conn, &sql, bind, |row| {
            Ok((
                row_str(row, 0)?,
                row_str(row, 1)?,
                row_str(row, 2)?,
                row_str(row, 3)?,
                row_str(row, 4)?,
                row_str(row, 5)?,
                row_opt_str(row, 6)?,
                row_str(row, 7)?,
                TokenUsage {
                    prompt_tokens: row_i64(row, 8)? as u64,
                    completion_tokens: row_i64(row, 9)? as u64,
                    total_tokens: row_i64(row, 10)? as u64,
                    cached_prompt_tokens: row_i64(row, 11)? as u64,
                    reasoning_tokens: row_i64(row, 12)? as u64,
                    estimated: row_i64(row, 13)? != 0,
                },
                row_i64(row, 14)? as u64,
                row_str(row, 15)?,
                row_opt_str(row, 16)?,
            ))
        })
        .await?;

        let now = Utc::now();
        let mut out = Vec::with_capacity(active_rows.len());
        for (
            trace_id,
            session_id,
            workspace_id,
            workspace_name,
            workflow_name,
            source,
            parent_trace_id,
            status_str,
            total_tokens,
            latency_ms,
            started_at,
            origin_json,
        ) in active_rows
        {
            if is_isolated_origin_or_source(origin_json.as_deref(), &source) {
                continue;
            }
            if any_ancestor_matches(&conn, parent_trace_id, is_isolated_origin_or_source).await? {
                continue;
            }
            let current_step_id = query_optional(
                &conn,
                "SELECT step_id FROM run_steps WHERE trace_id = ?1 ORDER BY step_index DESC, id DESC LIMIT 1",
                params![trace_id.as_str()],
                |row| row_str(row, 0),
            )
            .await?;
            let elapsed_ms = DateTime::parse_from_rfc3339(&started_at)
                .map(|dt| (now - dt.with_timezone(&Utc)).num_milliseconds().max(0) as u64)
                .unwrap_or(latency_ms);
            out.push(ActiveRunSummary {
                trace_id,
                session_id,
                workspace_id,
                workspace_name,
                workflow_name,
                source,
                status: RunStatus::from_str(&status_str),
                current_step_id,
                started_at,
                elapsed_ms,
                total_tokens,
            });
        }
        Ok(out)
    }

    pub async fn aggregate_stats(
        &self,
        workspace_id: Option<&str>,
        since_iso: Option<&str>,
    ) -> Result<RawStatsAggregate, String> {
        self.aggregate_stats_boxed(workspace_id, since_iso).await
    }

    #[inline(never)]
    fn aggregate_stats_boxed<'a>(
        &'a self,
        workspace_id: Option<&'a str>,
        since_iso: Option<&'a str>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<RawStatsAggregate, String>> + Send + 'a>,
    > {
        Box::pin(self.aggregate_stats_inner(workspace_id, since_iso))
    }

    async fn aggregate_stats_inner(
        &self,
        workspace_id: Option<&str>,
        since_iso: Option<&str>,
    ) -> Result<RawStatsAggregate, String> {
        let since_dt = since_iso
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc));
        let ws_filter = workspace_id
            .map(str::trim)
            .filter(|w| !w.is_empty() && *w != "all");
        let floor_date = since_dt.map(|min_dt| {
            (min_dt - chrono::Duration::hours(30))
                .format("%Y-%m-%d")
                .to_string()
        });

        let (runs, mut excluded_ids) = {
            let conn = self.read_conn().await;
            let mut clauses: Vec<String> = Vec::new();
            let mut run_params: Vec<Value> = Vec::new();
            if let Some(ws) = ws_filter {
                run_params.push(Value::from(ws));
                clauses.push(format!("workspace_id = ?{}", run_params.len()));
            }
            if let Some(ref floor) = floor_date {
                run_params.push(Value::from(floor.as_str()));
                clauses.push(format!("started_at >= ?{}", run_params.len()));
            }
            let where_sql = if clauses.is_empty() {
                String::new()
            } else {
                format!(" WHERE {}", clauses.join(" AND "))
            };
            let run_sql = format!(
                "SELECT trace_id, workspace_id, workspace_name, workflow_name, source, parent_trace_id,
                        status, prompt_tokens, completion_tokens, total_tokens, cached_prompt_tokens,
                        reasoning_tokens, usage_estimated, latency_ms, started_at, origin_json
                 FROM runs{where_sql}"
            );
            let runs = query_all(&conn, &run_sql, run_params, |row| {
                let source = row_str(row, 4)?;
                let status_str = row_str(row, 6)?;
                let origin_json = row_opt_str(row, 15)?;
                let origin = parse_run_origin(origin_json.as_deref(), &source);
                Ok(LightStatsRunRow {
                    trace_id: row_str(row, 0)?,
                    workspace_id: row_str(row, 1)?,
                    workspace_name: row_str(row, 2)?,
                    workflow_name: row_str(row, 3)?,
                    source,
                    parent_trace_id: row_opt_str(row, 5)?,
                    status: RunStatus::from_str(&status_str),
                    tokens: TokenUsage {
                        prompt_tokens: row_i64(row, 7)? as u64,
                        completion_tokens: row_i64(row, 8)? as u64,
                        total_tokens: row_i64(row, 9)? as u64,
                        cached_prompt_tokens: row_i64(row, 10)? as u64,
                        reasoning_tokens: row_i64(row, 11)? as u64,
                        estimated: row_i64(row, 12)? != 0,
                    },
                    latency_ms: row_i64(row, 13)? as u64,
                    started_at: row_str(row, 14)?,
                    origin,
                })
            })
            .await?;

            let mut excluded_ids = collect_descendant_trace_ids_with(
                &runs,
                |r| r.trace_id.as_str(),
                |r| r.parent_trace_id.as_deref(),
                |r| {
                    r.origin.is_isolated()
                        || r.source.eq_ignore_ascii_case("eval")
                        || r.source.eq_ignore_ascii_case("debug")
                },
            );

            // When SQL pushed down workspace/floor_date filters, verify any parent outside the fetched slice.
            if ws_filter.is_some() || floor_date.is_some() {
                let fetched_ids: std::collections::HashSet<&str> =
                    runs.iter().map(|r| r.trace_id.as_str()).collect();
                let mut parent_cache: HashMap<String, bool> = HashMap::new();
                for r in &runs {
                    if excluded_ids.contains(&r.trace_id) {
                        continue;
                    }
                    let Some(ref pid) = r.parent_trace_id else {
                        continue;
                    };
                    if fetched_ids.contains(pid.as_str()) {
                        continue;
                    }
                    let is_excluded = if let Some(&cached) = parent_cache.get(pid) {
                        cached
                    } else {
                        let res = any_ancestor_matches(
                            &conn,
                            Some(pid.clone()),
                            is_isolated_origin_or_source,
                        )
                        .await?;
                        parent_cache.insert(pid.clone(), res);
                        res
                    };
                    if is_excluded {
                        excluded_ids.insert(r.trace_id.clone());
                    }
                }
            }
            (runs, excluded_ids)
        };
        let _ = &mut excluded_ids;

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
            agg.tokens.add(&run.tokens);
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
            day.total_tokens += run.tokens.total_tokens;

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
            entry.0.total_tokens.add(&run.tokens);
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
            let mut sql = "SELECT s.trace_id, s.model, s.prompt_tokens, s.completion_tokens, s.total_tokens, s.cached_prompt_tokens, s.reasoning_tokens, s.usage_estimated FROM run_steps s JOIN runs r ON r.trace_id = s.trace_id WHERE s.model IS NOT NULL AND TRIM(s.model) != ''".to_string();
            let mut sql_params: Vec<Value> = Vec::new();
            if let Some(ref floor) = floor_date {
                sql_params.push(Value::from(floor.as_str()));
                sql.push_str(&format!(" AND r.started_at >= ?{}", sql_params.len()));
            }
            if let Some(ws) = ws_filter {
                sql_params.push(Value::from(ws));
                sql.push_str(&format!(" AND r.workspace_id = ?{}", sql_params.len()));
            }
            let step_rows = {
                let conn = self.read_conn().await;
                query_all(&conn, &sql, sql_params, |row| {
                    Ok((
                        row_str(row, 0)?,
                        row_opt_str(row, 1)?,
                        TokenUsage {
                            prompt_tokens: row_i64(row, 2)? as u64,
                            completion_tokens: row_i64(row, 3)? as u64,
                            total_tokens: row_i64(row, 4)? as u64,
                            cached_prompt_tokens: row_i64(row, 5)? as u64,
                            reasoning_tokens: row_i64(row, 6)? as u64,
                            estimated: row_i64(row, 7)? != 0,
                        },
                    ))
                })
                .await?
            };
            let mut model_map: BTreeMap<String, RawModelStats> = BTreeMap::new();
            for (trace_id, model, token_usage) in step_rows {
                if !matched_traces.contains_key(&trace_id) {
                    continue;
                }
                let Some(model_name) = model.filter(|m| !m.trim().is_empty()) else {
                    continue;
                };
                let entry = model_map.entry(model_name.clone()).or_insert_with(|| RawModelStats {
                    model: model_name,
                    calls: 0,
                    tokens: TokenUsage::default(),
                });
                entry.calls += 1;
                entry.tokens.add(&token_usage);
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
        let conn = self.read_conn().await;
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
        const PAGE_SIZE: i64 = 16;
        let conn = self.read_conn().await;
        let mut offset: i64 = 0;
        loop {
            let candidates = query_all(
                &conn,
                "SELECT trace_id, started_at, status, parent_trace_id, origin_json, source
                 FROM runs
                 WHERE workspace_id = ?1 AND workflow_name = ?2
                 ORDER BY started_at DESC
                 LIMIT ?3 OFFSET ?4",
                params![workspace_id, workflow_name, PAGE_SIZE, offset],
                |row| {
                    Ok((
                        row_str(row, 0)?,
                        row_str(row, 1)?,
                        row_str(row, 2)?,
                        row_opt_str(row, 3)?,
                        row_opt_str(row, 4)?,
                        row_str(row, 5)?,
                    ))
                },
            )
            .await?;
            let count = candidates.len() as i64;
            if count == 0 {
                return Ok(None);
            }
            for (trace_id, started_at, status_str, parent_trace_id, origin_json, source) in
                candidates
            {
                if is_isolated_origin_or_source(origin_json.as_deref(), &source) {
                    continue;
                }
                if any_ancestor_matches(&conn, parent_trace_id, is_isolated_origin_or_source)
                    .await?
                {
                    continue;
                }
                return Ok(Some((
                    trace_id,
                    started_at,
                    RunStatus::from_str(&status_str),
                )));
            }
            if count < PAGE_SIZE {
                return Ok(None);
            }
            offset += PAGE_SIZE;
        }
    }

    /// Returns the parsed `input_json` for a single run, if it exists.
    pub async fn get_run_input_json(&self, trace_id: &str) -> Result<Option<JsonValue>, String> {
        let conn = self.read_conn().await;
        let raw = query_optional(
            &conn,
            "SELECT input_json FROM runs WHERE trace_id = ?1",
            params![trace_id],
            |row| row_str(row, 0),
        )
        .await?;
        Ok(raw.and_then(|s| serde_json::from_str::<JsonValue>(&s).ok()))
    }

    /// Aggregates runs and notable unattended-operation events since `since_iso`
    /// (top-level non-`debug`/non-`eval` runs only).
    pub async fn overview_since(
        &self,
        since_iso: &str,
        workspace_id: Option<&str>,
    ) -> Result<OverviewSinceResponse, String> {
        self.overview_since_boxed(since_iso, workspace_id).await
    }

    #[inline(never)]
    fn overview_since_boxed<'a>(
        &'a self,
        since_iso: &'a str,
        workspace_id: Option<&'a str>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<OverviewSinceResponse, String>> + Send + 'a>,
    > {
        Box::pin(self.overview_since_inner(since_iso, workspace_id))
    }

    async fn overview_since_inner(
        &self,
        since_iso: &str,
        workspace_id: Option<&str>,
    ) -> Result<OverviewSinceResponse, String> {
        let since_dt = DateTime::parse_from_rfc3339(since_iso.trim())
            .ok()
            .map(|dt| dt.with_timezone(&Utc));
        let normalized_since = since_dt
            .map(|dt| dt.to_rfc3339())
            .unwrap_or_else(|| since_iso.trim().to_string());
        let sql_date_floor = since_dt
            .map(|dt| (dt - chrono::Duration::hours(30)).format("%Y-%m-%d").to_string())
            .unwrap_or_else(|| normalized_since.clone());
        let ws_filter = workspace_id
            .map(str::trim)
            .filter(|w| !w.is_empty() && *w != "all");
        let conn = self.read_conn().await;

        let mut runs_sql = "SELECT status, is_catch_up, started_at
             FROM runs
             WHERE parent_trace_id IS NULL
               AND origin_kind NOT IN ('debug', 'eval')
               AND started_at >= ?1"
            .to_string();
        let mut runs_bind = vec![Value::from(sql_date_floor.as_str())];
        if let Some(ws) = ws_filter {
            runs_bind.push(Value::from(ws));
            runs_sql.push_str(&format!(" AND workspace_id = ?{}", runs_bind.len()));
        }

        let run_rows = query_all(&conn, &runs_sql, runs_bind, |row| {
            Ok((row_str(row, 0)?, row_i64(row, 1)? != 0, row_str(row, 2)?))
        })
        .await?;

        let mut total_runs = 0usize;
        let mut completed_runs = 0usize;
        let mut failed_runs = 0usize;
        let mut catch_up_runs = 0usize;
        for (status_str, is_catch_up, started_at) in run_rows {
            if !is_at_or_after_since(&started_at, since_dt, &normalized_since) {
                continue;
            }
            total_runs += 1;
            match RunStatus::from_str(&status_str) {
                RunStatus::Completed => completed_runs += 1,
                RunStatus::Failed => failed_runs += 1,
                _ => {}
            }
            if is_catch_up {
                catch_up_runs += 1;
            }
        }

        let mut notable_events: Vec<NotableRunEvent> = Vec::new();
        let mut specific_failure_traces: HashSet<String> = HashSet::new();

        // 1. Approval expired (timeout) events since baseline.
        let mut apr_sql = "SELECT a.trace_id, r.workspace_id, r.workspace_name, r.workflow_name,
                    COALESCE(a.decided_at, a.expires_at), a.tool_name, a.step_id, a.reason,
                    r.source, r.origin_json, r.actor_json, r.status
             FROM approvals a
             INNER JOIN runs r ON r.trace_id = a.trace_id
             WHERE a.status = 'expired'
               AND a.decided_by = 'system:timeout'
               AND r.parent_trace_id IS NULL
               AND r.origin_kind NOT IN ('debug', 'eval')
               AND COALESCE(a.decided_at, a.expires_at) >= ?1"
            .to_string();
        let mut apr_bind = vec![Value::from(sql_date_floor.as_str())];
        if let Some(ws) = ws_filter {
            apr_bind.push(Value::from(ws));
            apr_sql.push_str(&format!(" AND r.workspace_id = ?{}", apr_bind.len()));
        }
        apr_sql.push_str(" ORDER BY COALESCE(a.decided_at, a.expires_at) DESC LIMIT 100");
        let expired_aprs = query_all(&conn, &apr_sql, apr_bind, |row| {
            let source = row_str(row, 8)?;
            let origin_json = row_opt_str(row, 9)?;
            let actor_json = row_opt_str(row, 10)?;
            let status_str = row_str(row, 11)?;
            let origin = parse_run_origin(origin_json.as_deref(), &source);
            let actor = parse_run_actor(actor_json.as_deref(), &origin, &source);
            Ok(NotableRunEvent {
                kind: NotableRunEventKind::ApprovalExpired,
                trace_id: row_str(row, 0)?,
                workspace_id: row_str(row, 1)?,
                workspace_name: row_str(row, 2)?,
                workflow_name: row_str(row, 3)?,
                workflow_title: None,
                occurred_at: row_str(row, 4)?,
                tool_name: row_opt_str(row, 5)?,
                step_id: row_opt_str(row, 6)?,
                detail: row_opt_str(row, 7)?,
                actor: Some(actor),
                origin_kind: Some(origin.kind),
                run_status: Some(RunStatus::from_str(&status_str)),
            })
        })
        .await?;
        for ev in expired_aprs {
            if is_at_or_after_since(&ev.occurred_at, since_dt, &normalized_since) {
                specific_failure_traces.insert(ev.trace_id.clone());
                notable_events.push(ev);
                if notable_events.len() >= 50 {
                    break;
                }
            }
        }

        // 2. Runs recovered after restart since baseline.
        let mut rec_sql = "SELECT trace_id, workspace_id, workspace_name, workflow_name,
                    recovery_events_json, source, origin_json, actor_json, status
             FROM runs
             WHERE parent_trace_id IS NULL
               AND origin_kind NOT IN ('debug', 'eval')
               AND recovery_events_json IS NOT NULL
               AND recovery_events_json != ''
               AND recovery_events_json != '[]'"
            .to_string();
        let mut rec_bind: Vec<Value> = Vec::new();
        if let Some(ws) = ws_filter {
            rec_bind.push(Value::from(ws));
            rec_sql.push_str(&format!(" AND workspace_id = ?{}", rec_bind.len()));
        }
        rec_sql.push_str(" ORDER BY started_at DESC LIMIT 200");
        let recovered_runs = query_all(&conn, &rec_sql, rec_bind, |row| {
            Ok((
                row_str(row, 0)?,
                row_str(row, 1)?,
                row_str(row, 2)?,
                row_str(row, 3)?,
                row_str(row, 4)?,
                row_str(row, 5)?,
                row_opt_str(row, 6)?,
                row_opt_str(row, 7)?,
                row_str(row, 8)?,
            ))
        })
        .await?;
        for (trace_id, ws_id, ws_name, wf_name, json_str, source, origin_json, actor_json, status_str) in
            recovered_runs
        {
            let Ok(events) = serde_json::from_str::<Vec<RunRecoveryEvent>>(&json_str) else {
                continue;
            };
            let latest_matching = events
                .into_iter()
                .filter(|ev| is_at_or_after_since(&ev.recovered_at, since_dt, &normalized_since))
                .max_by(|a, b| compare_timestamps_asc(&a.recovered_at, &b.recovered_at));
            if let Some(ev) = latest_matching {
                let origin = parse_run_origin(origin_json.as_deref(), &source);
                let actor = parse_run_actor(actor_json.as_deref(), &origin, &source);
                notable_events.push(NotableRunEvent {
                    kind: NotableRunEventKind::Recovered,
                    trace_id,
                    workspace_id: ws_id,
                    workspace_name: ws_name,
                    workflow_name: wf_name,
                    workflow_title: None,
                    occurred_at: ev.recovered_at,
                    tool_name: None,
                    step_id: if ev.step_id.trim().is_empty() {
                        None
                    } else {
                        Some(ev.step_id)
                    },
                    detail: if ev.reason.trim().is_empty() {
                        None
                    } else {
                        Some(ev.reason)
                    },
                    actor: Some(actor),
                    origin_kind: Some(origin.kind),
                    run_status: Some(RunStatus::from_str(&status_str)),
                });
            }
        }

        // 3. Replay diverged & interrupted side-effect unknown failures since baseline.
        let mut fail_sql = "SELECT trace_id, workspace_id, workspace_name, workflow_name,
                    COALESCE(finished_at, started_at), error, source, origin_json, actor_json
             FROM runs
             WHERE parent_trace_id IS NULL
               AND origin_kind NOT IN ('debug', 'eval')
               AND status = 'failed'
               AND (error LIKE 'replay_diverged:%' OR error LIKE 'interrupted_side_effect_unknown:%')
               AND COALESCE(finished_at, started_at) >= ?1"
            .to_string();
        let mut fail_bind = vec![Value::from(sql_date_floor.as_str())];
        if let Some(ws) = ws_filter {
            fail_bind.push(Value::from(ws));
            fail_sql.push_str(&format!(" AND workspace_id = ?{}", fail_bind.len()));
        }
        fail_sql.push_str(" ORDER BY COALESCE(finished_at, started_at) DESC LIMIT 100");
        let recovery_failures = query_all(&conn, &fail_sql, fail_bind, |row| {
            Ok((
                row_str(row, 0)?,
                row_str(row, 1)?,
                row_str(row, 2)?,
                row_str(row, 3)?,
                row_str(row, 4)?,
                row_opt_str(row, 5)?.unwrap_or_default(),
                row_str(row, 6)?,
                row_opt_str(row, 7)?,
                row_opt_str(row, 8)?,
            ))
        })
        .await?;
        for (trace_id, ws_id, ws_name, wf_name, occurred_at, error, source, origin_json, actor_json) in
            recovery_failures
        {
            if !is_at_or_after_since(&occurred_at, since_dt, &normalized_since) {
                continue;
            }
            let origin = parse_run_origin(origin_json.as_deref(), &source);
            let actor = parse_run_actor(actor_json.as_deref(), &origin, &source);
            if let Some(rest) = error.strip_prefix("replay_diverged:") {
                let step_id = extract_diverged_step_id(rest);
                specific_failure_traces.insert(trace_id.clone());
                notable_events.push(NotableRunEvent {
                    kind: NotableRunEventKind::ReplayDiverged,
                    trace_id,
                    workspace_id: ws_id,
                    workspace_name: ws_name,
                    workflow_name: wf_name,
                    workflow_title: None,
                    occurred_at,
                    tool_name: None,
                    step_id,
                    detail: Some(error),
                    actor: Some(actor),
                    origin_kind: Some(origin.kind),
                    run_status: Some(RunStatus::Failed),
                });
            } else if let Some(rest) = error.strip_prefix("interrupted_side_effect_unknown:") {
                let tool_name = extract_side_effect_tool_name(rest);
                specific_failure_traces.insert(trace_id.clone());
                notable_events.push(NotableRunEvent {
                    kind: NotableRunEventKind::InterruptedSideEffectUnknown,
                    trace_id,
                    workspace_id: ws_id,
                    workspace_name: ws_name,
                    workflow_name: wf_name,
                    workflow_title: None,
                    occurred_at,
                    tool_name,
                    step_id: None,
                    detail: Some(error),
                    actor: Some(actor),
                    origin_kind: Some(origin.kind),
                    run_status: Some(RunStatus::Failed),
                });
            }
        }

        // 4. Notable external Actor delegations (`mcp` / `a2a` or external non-local Actor) since baseline.
        let mut ext_sql = "SELECT trace_id, workspace_id, workspace_name, workflow_name,
                    COALESCE(finished_at, started_at), status, final_output, error,
                    source, origin_json, actor_json
             FROM runs
             WHERE parent_trace_id IS NULL
               AND origin_kind NOT IN ('debug', 'eval')
               AND COALESCE(finished_at, started_at) >= ?1"
            .to_string();
        let mut ext_bind = vec![Value::from(sql_date_floor.as_str())];
        if let Some(ws) = ws_filter {
            ext_bind.push(Value::from(ws));
            ext_sql.push_str(&format!(" AND workspace_id = ?{}", ext_bind.len()));
        }
        ext_sql.push_str(" ORDER BY COALESCE(finished_at, started_at) DESC LIMIT 200");
        let ext_candidates = query_all(&conn, &ext_sql, ext_bind, |row| {
            Ok((
                row_str(row, 0)?,
                row_str(row, 1)?,
                row_str(row, 2)?,
                row_str(row, 3)?,
                row_str(row, 4)?,
                row_str(row, 5)?,
                row_opt_str(row, 6)?,
                row_opt_str(row, 7)?,
                row_str(row, 8)?,
                row_opt_str(row, 9)?,
                row_opt_str(row, 10)?,
            ))
        })
        .await?;
        let mut ext_added = 0usize;
        for (
            trace_id,
            ws_id,
            ws_name,
            wf_name,
            occurred_at,
            status_str,
            final_output,
            error,
            source,
            origin_json,
            actor_json,
        ) in ext_candidates
        {
            if specific_failure_traces.contains(&trace_id) {
                continue;
            }
            if !is_at_or_after_since(&occurred_at, since_dt, &normalized_since) {
                continue;
            }
            let origin = parse_run_origin(origin_json.as_deref(), &source);
            let actor = parse_run_actor(actor_json.as_deref(), &origin, &source);
            if !is_external_delegation(&origin.kind, &actor) {
                continue;
            }
            let status = RunStatus::from_str(&status_str);
            let detail = match status {
                RunStatus::Failed | RunStatus::Rejected | RunStatus::Cancelled => error
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(160).collect()),
                RunStatus::Completed => final_output
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(160).collect()),
                _ => None,
            };
            notable_events.push(NotableRunEvent {
                kind: NotableRunEventKind::ExternalDelegation,
                trace_id,
                workspace_id: ws_id,
                workspace_name: ws_name,
                workflow_name: wf_name,
                workflow_title: None,
                occurred_at,
                tool_name: None,
                step_id: None,
                detail,
                actor: Some(actor),
                origin_kind: Some(origin.kind),
                run_status: Some(status),
            });
            ext_added += 1;
            if ext_added >= 50 {
                break;
            }
        }

        // 5. Auto-run Suspension events triggered since baseline.
        let mut susp_sql = "SELECT a.workspace_id,
                    COALESCE(NULLIF(TRIM(r.workspace_name), ''), w.name, a.workspace_id),
                    a.workflow_name,
                    a.suspended_at,
                    a.last_failure_trace_id,
                    a.last_failure_error,
                    r.source,
                    r.origin_json,
                    r.actor_json
             FROM workflow_autorun_state a
             LEFT JOIN runs r ON r.trace_id = a.last_failure_trace_id
             LEFT JOIN workspaces w ON w.id = a.workspace_id
             WHERE a.suspended = 1
               AND a.suspended_at IS NOT NULL
               AND a.suspended_at >= ?1"
            .to_string();
        let mut susp_bind = vec![Value::from(sql_date_floor.as_str())];
        if let Some(ws) = ws_filter {
            susp_bind.push(Value::from(ws));
            susp_sql.push_str(&format!(" AND a.workspace_id = ?{}", susp_bind.len()));
        }
        susp_sql.push_str(" ORDER BY a.suspended_at DESC LIMIT 50");
        let suspended_rows = query_all(&conn, &susp_sql, susp_bind, |row| {
            Ok((
                row_str(row, 0)?,
                row_str(row, 1)?,
                row_str(row, 2)?,
                row_str(row, 3)?,
                row_opt_str(row, 4)?,
                row_opt_str(row, 5)?,
                row_opt_str(row, 6)?,
                row_opt_str(row, 7)?,
                row_opt_str(row, 8)?,
            ))
        })
        .await?;
        for (
            ws_id,
            ws_name,
            wf_name,
            suspended_at,
            trace_id_opt,
            last_error,
            source_opt,
            origin_json,
            actor_json,
        ) in suspended_rows
        {
            if !is_at_or_after_since(&suspended_at, since_dt, &normalized_since) {
                continue;
            }
            let (actor, origin_kind) = match source_opt {
                Some(ref src) => {
                    let origin = parse_run_origin(origin_json.as_deref(), src);
                    let actor = parse_run_actor(actor_json.as_deref(), &origin, src);
                    (Some(actor), Some(origin.kind))
                }
                None => (None, None),
            };
            notable_events.push(NotableRunEvent {
                kind: NotableRunEventKind::AutorunSuspended,
                trace_id: trace_id_opt.unwrap_or_default(),
                workspace_id: ws_id,
                workspace_name: ws_name,
                workflow_name: wf_name,
                workflow_title: None,
                occurred_at: suspended_at,
                tool_name: None,
                step_id: None,
                detail: last_error,
                actor,
                origin_kind,
                run_status: Some(RunStatus::Failed),
            });
        }

        notable_events.sort_by(|a, b| compare_timestamps_asc(&b.occurred_at, &a.occurred_at));
        notable_events.truncate(50);

        Ok(OverviewSinceResponse {
            since: normalized_since,
            total_runs,
            completed_runs,
            failed_runs,
            catch_up_runs,
            notable_events,
        })
    }

    /// Returns `true` if a workflow checkpoint key has already been committed for this workspace + workflow.
    pub async fn has_checkpoint(
        &self,
        workspace_id: &str,
        workflow_name: &str,
        checkpoint_key: &str,
    ) -> Result<bool, String> {
        let conn = self.read_conn().await;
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
        let sql_date_floor = (since_dt - chrono::Duration::hours(30))
            .format("%Y-%m-%d")
            .to_string();

        let conn = self.read_conn().await;
        let rows = query_all(
            &conn,
            "SELECT r.trace_id,
                    MAX(r.total_tokens, COALESCE((SELECT SUM(s.total_tokens) FROM run_steps s WHERE s.trace_id = r.trace_id), 0)) AS effective_tokens,
                    r.started_at,
                    r.parent_trace_id,
                    r.origin_json,
                    r.source
             FROM runs r
             WHERE r.workspace_id = ?1 AND r.workflow_name = ?2 AND r.started_at >= ?3
             ORDER BY r.started_at DESC",
            params![workspace_id, workflow_name, sql_date_floor.as_str()],
            |row| {
                Ok((
                    row_str(row, 0)?,
                    row_i64(row, 1)?,
                    row_str(row, 2)?,
                    row_opt_str(row, 3)?,
                    row_opt_str(row, 4)?,
                    row_str(row, 5)?,
                ))
            },
        )
        .await?;

        let mut total = 0u64;
        let mut oldest_dt: Option<DateTime<Utc>> = None;
        for (trace_id, effective_tokens, started_at, parent_trace_id, origin_json, source) in rows {
            if exclude_trace_id == Some(trace_id.as_str()) {
                continue;
            }
            let Ok(started_dt) =
                DateTime::parse_from_rfc3339(&started_at).map(|d| d.with_timezone(&Utc))
            else {
                continue;
            };
            if started_dt < since_dt {
                continue;
            }
            if is_eval_origin_or_source(origin_json.as_deref(), &source) {
                continue;
            }
            if any_ancestor_matches(&conn, parent_trace_id, is_eval_origin_or_source).await? {
                continue;
            }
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

        let test_rows = query_all(
            &conn,
            "SELECT total_tokens, started_at
             FROM test_token_usage
             WHERE workspace_id = ?1 AND workflow_name = ?2 AND started_at >= ?3
             ORDER BY started_at DESC",
            params![workspace_id, workflow_name, sql_date_floor.as_str()],
            |row| Ok((row_i64(row, 0)?, row_str(row, 1)?)),
        )
        .await?;
        drop(conn);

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

fn build_session_summaries_from_runs(
    runs: &[RunRecord],
    pending_by_session: &HashMap<String, usize>,
    filter: &RunListFilter<'_>,
) -> Vec<SessionSummary> {
    let mut grouped: BTreeMap<&str, Vec<&RunRecord>> = BTreeMap::new();
    let mut order: Vec<&str> = Vec::new();
    for r in runs {
        let sid = r.session_id.as_str();
        if !grouped.contains_key(sid) {
            order.push(sid);
        }
        grouped.entry(sid).or_default().push(r);
    }

    let q_lower = filter
        .query
        .map(|q| q.trim().to_lowercase())
        .filter(|s| !s.is_empty());

    let mut summaries = Vec::new();
    for sid in order {
        let Some(group) = grouped.get(sid) else {
            continue;
        };
        let latest = group[0];
        let earliest = group[group.len() - 1];
        let pending_count = pending_by_session.get(sid).copied().unwrap_or(0);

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
            let matches_wf_meta = filter
                .query_matched_workflows
                .iter()
                .any(|(ws_id, wf_name)| {
                    ws_id == &latest.workspace_id && wf_name == &latest.workflow_name
                });
            if !matches_wf_meta {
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
                .to_lowercase();
                if !hay.contains(q) {
                    continue;
                }
            }
        }

        summaries.push(SessionSummary {
            session_id: sid.to_string(),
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
    summaries
}

/// Discriminant for notable unattended-operations events surfaced in Overview "Since last visit".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotableRunEventKind {
    ApprovalExpired,
    Recovered,
    ReplayDiverged,
    InterruptedSideEffectUnknown,
    ExternalDelegation,
    AutorunSuspended,
}

/// One notable run event shown beneath the Overview "Since last visit" summary line.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotableRunEvent {
    pub kind: NotableRunEventKind,
    pub trace_id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub workflow_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_title: Option<String>,
    pub occurred_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<Actor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_status: Option<RunStatus>,
}

fn is_at_or_after_since(ts: &str, since_dt: Option<DateTime<Utc>>, normalized_since: &str) -> bool {
    match (since_dt, DateTime::parse_from_rfc3339(ts.trim())) {
        (Some(min_dt), Ok(dt)) => dt.with_timezone(&Utc) >= min_dt,
        _ => ts >= normalized_since,
    }
}

fn compare_timestamps_asc(a: &str, b: &str) -> std::cmp::Ordering {
    match (
        DateTime::parse_from_rfc3339(a.trim()),
        DateTime::parse_from_rfc3339(b.trim()),
    ) {
        (Ok(da), Ok(db)) => da.with_timezone(&Utc).cmp(&db.with_timezone(&Utc)),
        _ => a.cmp(b),
    }
}

fn is_external_delegation(origin_kind: &str, actor: &Actor) -> bool {
    let kind = origin_kind.trim().to_ascii_lowercase();
    if matches!(kind.as_str(), "debug" | "eval") {
        return false;
    }
    if matches!(kind.as_str(), "mcp" | "a2a") {
        return true;
    }
    if actor.is_local() {
        return false;
    }
    if actor.kind == ActorKind::System
        && (actor.id == "schedule"
            || actor.id.starts_with("file_watch:")
            || (kind == "webhook" && actor.id.starts_with("webhook:")))
    {
        return false;
    }
    true
}

/// Aggregated run counts and notable events since the operator's last Overview visit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverviewSinceResponse {
    pub since: String,
    pub total_runs: usize,
    pub completed_runs: usize,
    pub failed_runs: usize,
    pub catch_up_runs: usize,
    pub notable_events: Vec<NotableRunEvent>,
}

fn extract_diverged_step_id(rest: &str) -> Option<String> {
    let trimmed = rest.trim();
    if let Some(after) = trimmed.strip_prefix("Workflow diverged at ") {
        let token = after
            .split(|c: char| c.is_whitespace() || c == '(' || c == ':')
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        return token.map(str::to_string);
    }
    None
}

fn extract_side_effect_tool_name(rest: &str) -> Option<String> {
    let trimmed = rest.trim();
    if let Some((before, _)) = trimmed.split_once(" was running") {
        let name = before.trim().trim_matches('`').trim();
        if !name.is_empty() {
            return Some(name.to_string());
        }
    }
    if let Some(after) = trimmed.strip_prefix("tool=") {
        let name = after.split_whitespace().next().unwrap_or("").trim_matches('`');
        if !name.is_empty() {
            return Some(name.to_string());
        }
    }
    None
}
