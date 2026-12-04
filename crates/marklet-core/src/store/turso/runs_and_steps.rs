use chrono::{DateTime, Utc};

use crate::engine::events::{RunDetail, RunRecord, RunStatus, StepExecutionRecord};

use super::rows::{
    query_all, query_optional, row_str, row_to_approval, row_to_run, row_to_step, row_to_workspace,
    summarize_trace_steps, APPROVAL_SELECT_COLS, RUN_SELECT_COLS, STEP_SELECT_COLS,
};
use super::sqlite_shim::{params, Value};
use super::{TursoStore, WorkspaceRecord};

impl TursoStore {
    pub async fn recover_orphaned_runs(&self) -> Result<(), String> {
        let now = Utc::now().to_rfc3339();
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE runs SET status = 'failed', error = COALESCE(error, 'Interrupted by daemon restart'), finished_at = COALESCE(finished_at, ?1) WHERE status IN ('queued', 'running', 'waiting_approval', 'waiting_input')",
            params![now.clone()],
        )
        .await
        .map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE run_steps SET status = 'failed', error = COALESCE(error, 'Interrupted by daemon restart'), finished_at = COALESCE(finished_at, ?1) WHERE status IN ('running', 'waiting_approval', 'waiting_input')",
            params![now.clone()],
        )
        .await
        .map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE approvals SET status = 'expired', reason = COALESCE(reason, 'Daemon restarted'), decided_by = COALESCE(decided_by, 'system:restart'), decided_at = COALESCE(decided_at, ?1) WHERE status = 'pending'",
            params![now],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn list_workspaces(&self) -> Result<Vec<WorkspaceRecord>, String> {
        let conn = self.conn.lock().await;
        query_all(
            &conn,
            "SELECT id, name, path, created_at FROM workspaces ORDER BY created_at ASC",
            (),
            row_to_workspace,
        )
        .await
    }

    pub async fn get_workspace(&self, id: &str) -> Result<Option<WorkspaceRecord>, String> {
        let conn = self.conn.lock().await;
        query_optional(
            &conn,
            "SELECT id, name, path, created_at FROM workspaces WHERE id = ?1",
            params![id],
            row_to_workspace,
        )
        .await
    }

    pub async fn get_workspace_by_path(&self, path: &str) -> Result<Option<WorkspaceRecord>, String> {
        let conn = self.conn.lock().await;
        query_optional(
            &conn,
            "SELECT id, name, path, created_at FROM workspaces WHERE path = ?1",
            params![path],
            row_to_workspace,
        )
        .await
    }

    pub async fn upsert_workspace(&self, ws: &WorkspaceRecord) -> Result<(), String> {
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO workspaces (id, name, path, created_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, path = excluded.path",
            params![
                ws.id.as_str(),
                ws.name.as_str(),
                ws.path.as_str(),
                ws.created_at.as_str()
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn delete_workspace(&self, id: &str) -> Result<(), String> {
        let conn = self.conn.lock().await;
        conn.execute("DELETE FROM workspaces WHERE id = ?1", params![id])
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn insert_run(&self, run: &RunRecord) -> Result<(), String> {
        let conn = self.conn.lock().await;
        let input_str = serde_json::to_string(&run.input_json).unwrap_or_else(|_| "{}".into());
        let origin_str = serde_json::to_string(&run.origin).ok();
        let actor_str = serde_json::to_string(&run.actor).ok();
        let p = vec![
            Value::from(run.trace_id.as_str()),
            Value::from(run.session_id.as_str()),
            Value::from(run.workspace_id.as_str()),
            Value::from(run.workspace_name.as_str()),
            Value::from(run.workflow_name.as_str()),
            Value::from(run.source.as_str()),
            Value::from(run.status.as_str()),
            Value::from(input_str),
            Value::from(run.final_output.as_deref()),
            Value::from(run.error.as_deref()),
            Value::from(run.total_tokens.prompt_tokens as i64),
            Value::from(run.total_tokens.completion_tokens as i64),
            Value::from(run.total_tokens.total_tokens as i64),
            Value::from(run.total_tokens.cached_prompt_tokens as i64),
            Value::from(run.total_tokens.reasoning_tokens as i64),
            Value::from(if run.total_tokens.estimated { 1i64 } else { 0i64 }),
            Value::from(run.latency_ms as i64),
            Value::from(run.started_at.as_str()),
            Value::from(run.finished_at.as_deref()),
            Value::from(run.parent_trace_id.as_deref()),
            Value::from(origin_str),
            Value::from(actor_str),
            Value::from(run.conversation_key.as_deref()),
            Value::from(run.conversation_owner.as_deref()),
        ];
        conn.execute(
            "INSERT INTO runs (trace_id, session_id, workspace_id, workspace_name, workflow_name, source, status, input_json, final_output, error, prompt_tokens, completion_tokens, total_tokens, cached_prompt_tokens, reasoning_tokens, usage_estimated, latency_ms, started_at, finished_at, parent_trace_id, origin_json, actor_json, conversation_key, conversation_owner)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24)",
            p,
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn update_run_status(&self, trace_id: &str, status: RunStatus) -> Result<(), String> {
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE runs SET status = ?2 WHERE trace_id = ?1",
            params![trace_id, status.as_str()],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn finish_run(&self, run: &RunRecord) -> Result<(), String> {
        let conn = self.conn.lock().await;
        let p = vec![
            Value::from(run.trace_id.as_str()),
            Value::from(run.status.as_str()),
            Value::from(run.final_output.as_deref()),
            Value::from(run.error.as_deref()),
            Value::from(run.total_tokens.prompt_tokens as i64),
            Value::from(run.total_tokens.completion_tokens as i64),
            Value::from(run.total_tokens.total_tokens as i64),
            Value::from(run.total_tokens.cached_prompt_tokens as i64),
            Value::from(run.total_tokens.reasoning_tokens as i64),
            Value::from(if run.total_tokens.estimated { 1i64 } else { 0i64 }),
            Value::from(run.latency_ms as i64),
            Value::from(run.finished_at.as_deref()),
        ];
        conn.execute(
            "UPDATE runs SET status = ?2, final_output = ?3, error = ?4, prompt_tokens = ?5, completion_tokens = ?6, total_tokens = ?7, cached_prompt_tokens = ?8, reasoning_tokens = ?9, usage_estimated = ?10, latency_ms = ?11, finished_at = ?12 WHERE trace_id = ?1",
            p,
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn insert_step(&self, step: &StepExecutionRecord) -> Result<i64, String> {
        let conn = self.conn.lock().await;
        let tool_calls_str =
            serde_json::to_string(&step.tool_calls).unwrap_or_else(|_| "[]".into());
        let branch_str = step
            .branch_decision
            .as_ref()
            .and_then(|b| serde_json::to_string(b).ok());
        let out_json_str = step
            .output_json
            .as_ref()
            .and_then(|v| serde_json::to_string(v).ok());
        let citations_str = if step.citations.is_empty() {
            None
        } else {
            serde_json::to_string(&step.citations).ok()
        };
        let p = vec![
            Value::from(step.trace_id.as_str()),
            Value::from(step.step_index as i64),
            Value::from(step.step_id.as_str()),
            Value::from(step.step_type.as_str()),
            Value::from(step.status.as_str()),
            Value::from(step.model.as_deref()),
            Value::from(step.input_summary.as_str()),
            Value::from(step.output_text.as_str()),
            Value::from(out_json_str),
            Value::from(tool_calls_str),
            Value::from(branch_str),
            Value::from(step.token_usage.prompt_tokens as i64),
            Value::from(step.token_usage.completion_tokens as i64),
            Value::from(step.token_usage.total_tokens as i64),
            Value::from(step.token_usage.cached_prompt_tokens as i64),
            Value::from(step.token_usage.reasoning_tokens as i64),
            Value::from(if step.token_usage.estimated { 1i64 } else { 0i64 }),
            Value::from(step.reasoning_text.as_deref()),
            Value::from(step.attempts.max(1) as i64),
            Value::from(step.latency_ms as i64),
            Value::from(step.error.as_deref()),
            Value::from(step.started_at.as_str()),
            Value::from(step.finished_at.as_deref()),
            Value::from(step.parallel_group.as_deref()),
            Value::from(citations_str),
        ];
        conn.execute(
            "INSERT INTO run_steps (trace_id, step_index, step_id, step_type, status, model, input_summary, output_text, output_json, tool_calls_json, branch_decision_json, prompt_tokens, completion_tokens, total_tokens, cached_prompt_tokens, reasoning_tokens, usage_estimated, reasoning_text, attempts, latency_ms, error, started_at, finished_at, parallel_group, citations_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)",
            p,
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(conn.last_insert_rowid())
    }

    pub async fn finish_step(&self, step: &StepExecutionRecord) -> Result<(), String> {
        let conn = self.conn.lock().await;
        let tool_calls_str =
            serde_json::to_string(&step.tool_calls).unwrap_or_else(|_| "[]".into());
        let branch_str = step
            .branch_decision
            .as_ref()
            .and_then(|b| serde_json::to_string(b).ok());
        let out_json_str = step
            .output_json
            .as_ref()
            .and_then(|v| serde_json::to_string(v).ok());
        let citations_str = if step.citations.is_empty() {
            None
        } else {
            serde_json::to_string(&step.citations).ok()
        };
        let p = vec![
            Value::from(step.id),
            Value::from(step.status.as_str()),
            Value::from(step.output_text.as_str()),
            Value::from(out_json_str),
            Value::from(tool_calls_str),
            Value::from(branch_str),
            Value::from(step.token_usage.prompt_tokens as i64),
            Value::from(step.token_usage.completion_tokens as i64),
            Value::from(step.token_usage.total_tokens as i64),
            Value::from(step.latency_ms as i64),
            Value::from(step.error.as_deref()),
            Value::from(step.finished_at.as_deref()),
            Value::from(step.input_summary.as_str()),
            Value::from(step.token_usage.cached_prompt_tokens as i64),
            Value::from(step.token_usage.reasoning_tokens as i64),
            Value::from(if step.token_usage.estimated { 1i64 } else { 0i64 }),
            Value::from(step.reasoning_text.as_deref()),
            Value::from(step.attempts.max(1) as i64),
            Value::from(citations_str),
        ];
        conn.execute(
            "UPDATE run_steps SET status = ?2, input_summary = ?13, output_text = ?3, output_json = ?4, tool_calls_json = ?5, branch_decision_json = ?6, prompt_tokens = ?7, completion_tokens = ?8, total_tokens = ?9, cached_prompt_tokens = ?14, reasoning_tokens = ?15, usage_estimated = ?16, reasoning_text = ?17, attempts = ?18, latency_ms = ?10, error = ?11, finished_at = ?12, citations_json = ?19 WHERE id = ?1",
            p,
        )
        .await
        .map_err(|e| e.to_string())?;

        // Keep parent run cumulative token counters live while steps complete mid-run.
        let rollup = summarize_trace_steps(&conn, &step.trace_id).await?;
        conn.execute(
            "UPDATE runs SET
                prompt_tokens = ?2,
                completion_tokens = ?3,
                total_tokens = ?4,
                cached_prompt_tokens = ?5,
                reasoning_tokens = ?6,
                usage_estimated = ?7
             WHERE trace_id = ?1",
            params![
                step.trace_id.as_str(),
                rollup.prompt_tokens,
                rollup.completion_tokens,
                rollup.total_tokens,
                rollup.cached_prompt_tokens,
                rollup.reasoning_tokens,
                rollup.usage_estimated
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn list_runs(
        &self,
        workspace_id: Option<&str>,
        status: Option<&str>,
        query: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RunRecord>, String> {
        self.list_runs_filtered(workspace_id, status, None, false, query, limit)
            .await
    }

    pub async fn list_runs_filtered(
        &self,
        workspace_id: Option<&str>,
        status: Option<&str>,
        source_filter: Option<&str>,
        hide_empty: bool,
        query: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RunRecord>, String> {
        let conn = self.conn.lock().await;
        let mut clauses: Vec<String> = Vec::new();
        let mut bind_params: Vec<Value> = Vec::new();

        if let Some(ws) = workspace_id.map(str::trim).filter(|s| !s.is_empty() && *s != "all") {
            bind_params.push(Value::from(ws.to_string()));
            clauses.push(format!("workspace_id = ?{}", bind_params.len()));
        }
        if let Some(st) = status.map(str::trim).filter(|s| !s.is_empty() && *s != "all") {
            if st == "waiting_approval" {
                clauses.push("status IN ('waiting_approval', 'waiting_input')".to_string());
            } else {
                bind_params.push(Value::from(st.to_string()));
                clauses.push(format!("status = ?{}", bind_params.len()));
            }
        }
        if let Some(src) = source_filter
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
        {
            if src.eq_ignore_ascii_case("manual") {
                clauses.push("LOWER(source) != 'schedule'".to_string());
            } else {
                bind_params.push(Value::from(src.to_ascii_lowercase()));
                clauses.push(format!("LOWER(source) = ?{}", bind_params.len()));
            }
        }
        if hide_empty {
            clauses.push(
                "(total_tokens > 0 OR status IN ('queued', 'running', 'waiting_approval', 'waiting_input', 'failed', 'rejected'))"
                    .to_string(),
            );
        }
        clauses.push("COALESCE(origin_json, '') NOT LIKE '%\"kind\":\"eval\"%'".to_string());
        clauses.push("LOWER(source) != 'eval'".to_string());

        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", clauses.join(" AND "))
        };

        let fetch_limit = if query.map(str::trim).is_some_and(|s| !s.is_empty()) {
            (limit.max(50) * 4) as i64
        } else {
            limit.max(1) as i64
        };
        bind_params.push(Value::from(fetch_limit));
        let limit_idx = bind_params.len();

        let sql = format!(
            "SELECT {RUN_SELECT_COLS} FROM runs{where_sql} ORDER BY started_at DESC LIMIT ?{limit_idx}"
        );
        let rows = query_all(&conn, &sql, bind_params, row_to_run).await?;

        let q_lower = query
            .map(|q| q.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        let mut out = Vec::new();
        for run in rows {
            if run.origin.is_eval() {
                continue;
            }
            if let Some(q) = &q_lower {
                let hay = format!(
                    "{} {} {} {} {} {}",
                    run.trace_id,
                    run.session_id,
                    run.workflow_name,
                    run.workspace_name,
                    run.input_json,
                    run.final_output.as_deref().unwrap_or("")
                )
                .to_ascii_lowercase();
                if !hay.contains(q) {
                    continue;
                }
            }
            out.push(run);
            if out.len() >= limit {
                break;
            }
        }
        Ok(out)
    }

    pub async fn get_run_detail(&self, trace_id: &str) -> Result<Option<RunDetail>, String> {
        let conn = self.conn.lock().await;
        let run_sql = format!("SELECT {RUN_SELECT_COLS} FROM runs WHERE trace_id = ?1");
        let Some(run) = query_optional(&conn, &run_sql, params![trace_id], row_to_run).await? else {
            return Ok(None);
        };

        let step_sql = format!(
            "SELECT {STEP_SELECT_COLS} FROM run_steps WHERE trace_id = ?1 ORDER BY step_index ASC, id ASC"
        );
        let steps = query_all(&conn, &step_sql, params![trace_id], row_to_step).await?;

        let apr_sql = format!(
            "SELECT {APPROVAL_SELECT_COLS} FROM approvals WHERE trace_id = ?1 ORDER BY created_at ASC"
        );
        let approvals = query_all(&conn, &apr_sql, params![trace_id], row_to_approval).await?;

        let sib_sql = format!(
            "SELECT {RUN_SELECT_COLS} FROM runs WHERE session_id = ?1 ORDER BY started_at DESC"
        );
        let sibling_runs =
            query_all(&conn, &sib_sql, params![run.session_id.as_str()], row_to_run).await?;

        Ok(Some(RunDetail {
            run,
            steps,
            approvals,
            sibling_runs,
        }))
    }

    pub async fn get_session_latest_trace(&self, session_id: &str) -> Result<Option<String>, String> {
        let conn = self.conn.lock().await;
        query_optional(
            &conn,
            "SELECT trace_id FROM runs WHERE session_id = ?1 ORDER BY started_at DESC LIMIT 1",
            params![session_id],
            |row| row_str(row, 0),
        )
        .await
    }

    pub async fn cancel_run_row(
        &self,
        trace_id: &str,
        reason: &str,
        finished_at: &str,
    ) -> Result<Option<RunRecord>, String> {
        let conn = self.conn.lock().await;
        let run_sql = format!("SELECT {RUN_SELECT_COLS} FROM runs WHERE trace_id = ?1");
        let Some(existing) =
            query_optional(&conn, &run_sql, params![trace_id], row_to_run).await?
        else {
            return Ok(None);
        };

        if !matches!(
            existing.status,
            RunStatus::Queued
                | RunStatus::Running
                | RunStatus::WaitingApproval
                | RunStatus::WaitingInput
        ) {
            return Ok(Some(existing));
        }

        let computed_latency = if existing.latency_ms > 0 {
            existing.latency_ms
        } else {
            DateTime::parse_from_rfc3339(&existing.started_at)
                .map(|dt| (Utc::now() - dt.with_timezone(&Utc)).num_milliseconds().max(0) as u64)
                .unwrap_or(0)
        };

        conn.execute(
            "UPDATE run_steps SET status = 'cancelled', error = COALESCE(error, ?2), finished_at = COALESCE(finished_at, ?3) WHERE trace_id = ?1 AND status IN ('running', 'waiting_approval', 'waiting_input')",
            params![trace_id, reason, finished_at],
        )
        .await
        .map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE approvals SET status = 'expired', reason = COALESCE(reason, ?2), decided_by = COALESCE(decided_by, 'system:cancelled'), decided_at = COALESCE(decided_at, ?3) WHERE trace_id = ?1 AND status = 'pending'",
            params![trace_id, reason, finished_at],
        )
        .await
        .map_err(|e| e.to_string())?;

        let rollup = summarize_trace_steps(&conn, trace_id).await?;
        let (pt, ct, tt, cpt, rt, est) = if rollup.step_count > 0 {
            (
                rollup.prompt_tokens,
                rollup.completion_tokens,
                rollup.total_tokens,
                rollup.cached_prompt_tokens,
                rollup.reasoning_tokens,
                rollup.usage_estimated,
            )
        } else {
            (
                existing.total_tokens.prompt_tokens as i64,
                existing.total_tokens.completion_tokens as i64,
                existing.total_tokens.total_tokens as i64,
                existing.total_tokens.cached_prompt_tokens as i64,
                existing.total_tokens.reasoning_tokens as i64,
                if existing.total_tokens.estimated { 1i64 } else { 0i64 },
            )
        };

        conn.execute(
            "UPDATE runs SET status = 'cancelled', error = COALESCE(error, ?2), latency_ms = ?3, finished_at = COALESCE(finished_at, ?4),
                prompt_tokens = ?5,
                completion_tokens = ?6,
                total_tokens = ?7,
                cached_prompt_tokens = ?8,
                reasoning_tokens = ?9,
                usage_estimated = ?10
             WHERE trace_id = ?1",
            params![
                trace_id,
                reason,
                computed_latency as i64,
                finished_at,
                pt,
                ct,
                tt,
                cpt,
                rt,
                est
            ],
        )
        .await
        .map_err(|e| e.to_string())?;

        query_optional(&conn, &run_sql, params![trace_id], row_to_run).await
    }

    pub async fn list_descendant_runs(
        &self,
        root_trace_id: &str,
    ) -> Result<Vec<(RunRecord, Vec<StepExecutionRecord>)>, String> {
        let conn = self.conn.lock().await;
        let child_sql = format!(
            "SELECT {RUN_SELECT_COLS} FROM runs WHERE parent_trace_id = ?1 ORDER BY started_at ASC"
        );
        let step_sql = format!(
            "SELECT {STEP_SELECT_COLS} FROM run_steps WHERE trace_id = ?1 ORDER BY step_index ASC, id ASC"
        );

        let mut queue = std::collections::VecDeque::from([root_trace_id.to_string()]);
        let mut visited = std::collections::HashSet::from([root_trace_id.to_string()]);
        let mut results = Vec::new();

        while let Some(parent_id) = queue.pop_front() {
            let children = query_all(&conn, &child_sql, params![parent_id], row_to_run).await?;
            for child in children {
                if visited.insert(child.trace_id.clone()) {
                    let steps = query_all(
                        &conn,
                        &step_sql,
                        params![child.trace_id.as_str()],
                        row_to_step,
                    )
                    .await?;
                    queue.push_back(child.trace_id.clone());
                    results.push((child, steps));
                }
            }
        }
        Ok(results)
    }
}
