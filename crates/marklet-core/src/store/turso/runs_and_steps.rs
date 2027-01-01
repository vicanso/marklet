use chrono::{DateTime, Utc};

use crate::engine::events::{RunDetail, RunRecord, RunStatus, StepExecutionRecord};
use crate::llm::TokenUsage;

use super::knowledge_gaps::step_has_retrieval_empty;
use super::rows::{
    collect_descendant_trace_ids_with, normalized_origin_kind, parse_origin_filter,
    parse_run_origin, query_all, query_optional, row_i64, row_opt_str, row_str, row_to_approval,
    row_to_run, row_to_step, row_to_workspace, summarize_trace_steps, APPROVAL_SELECT_COLS,
    RUN_SELECT_COLS, STEP_SELECT_COLS,
};
use crate::store::db::{self as db, params, Value};
use super::{TursoStore, WorkspaceRecord};

#[derive(Debug, Clone)]
pub struct RunListFilter<'a> {
    pub workspace_id: Option<&'a str>,
    pub workflow_name: Option<&'a str>,
    pub status: Option<&'a str>,
    pub source: Option<&'a str>,
    pub origin: Option<&'a str>,
    pub include_debug: bool,
    pub top_level: bool,
    pub hide_empty: bool,
    pub since: Option<&'a str>,
    pub catch_up: bool,
    pub query: Option<&'a str>,
    pub query_matched_workflows: &'a [(String, String)],
    pub offset: usize,
    pub limit: usize,
}

impl Default for RunListFilter<'_> {
    fn default() -> Self {
        Self {
            workspace_id: None,
            workflow_name: None,
            status: None,
            source: None,
            origin: None,
            include_debug: false,
            top_level: true,
            hide_empty: false,
            since: None,
            catch_up: false,
            query: None,
            query_matched_workflows: &[],
            offset: 0,
            limit: 100,
        }
    }
}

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
        let conn = self.read_conn().await;
        query_all(
            &conn,
            "SELECT id, name, path, created_at FROM workspaces ORDER BY created_at ASC",
            (),
            row_to_workspace,
        )
        .await
    }

    pub async fn get_workspace(&self, id: &str) -> Result<Option<WorkspaceRecord>, String> {
        let conn = self.read_conn().await;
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
        conn.execute(
            "DELETE FROM schedule_rule_state WHERE workspace_id = ?1",
            params![id],
        )
        .await
        .map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM workflow_autorun_state WHERE workspace_id = ?1",
            params![id],
        )
        .await
        .map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM trigger_skip_events WHERE workspace_id = ?1",
            params![id],
        )
        .await
        .map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM widget_cards WHERE workspace_id = ?1",
            params![id],
        )
        .await
        .map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM workspaces WHERE id = ?1", params![id])
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn insert_run(&self, run: &RunRecord) -> Result<(), String> {
        let conn = self.conn.lock().await;
        let input_str = serde_json::to_string(&run.input_json).unwrap_or_else(|_| "{}".into());
        let origin_kind = normalized_origin_kind(&run.origin, &run.source);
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
            Value::from(origin_kind),
            Value::from(origin_str),
            Value::from(actor_str),
            Value::from(run.conversation_key.as_deref()),
            Value::from(run.conversation_owner.as_deref()),
            Value::from(if run.origin.catch_up { 1i64 } else { 0i64 }),
        ];
        conn.execute(
            "INSERT INTO runs (trace_id, session_id, workspace_id, workspace_name, workflow_name, source, status, input_json, final_output, error, prompt_tokens, completion_tokens, total_tokens, cached_prompt_tokens, reasoning_tokens, usage_estimated, latency_ms, started_at, finished_at, parent_trace_id, origin_kind, origin_json, actor_json, conversation_key, conversation_owner, is_catch_up)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26)",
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
        let has_retrieval_empty = if step_has_retrieval_empty(&step.step_type, &step.tool_calls) {
            1i64
        } else {
            0i64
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
            Value::from(has_retrieval_empty),
        ];
        conn.execute(
            "INSERT INTO run_steps (trace_id, step_index, step_id, step_type, status, model, input_summary, output_text, output_json, tool_calls_json, branch_decision_json, prompt_tokens, completion_tokens, total_tokens, cached_prompt_tokens, reasoning_tokens, usage_estimated, reasoning_text, attempts, latency_ms, error, started_at, finished_at, parallel_group, citations_json, has_retrieval_empty)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26)",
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
        let has_retrieval_empty = if step_has_retrieval_empty(&step.step_type, &step.tool_calls) {
            1i64
        } else {
            0i64
        };
        let mut prev_rows = conn
            .query(
                "SELECT prompt_tokens, completion_tokens, total_tokens, cached_prompt_tokens, reasoning_tokens, usage_estimated FROM run_steps WHERE id = ?1",
                params![step.id],
            )
            .await
            .map_err(|e| e.to_string())?;
        let prev_tokens = if let Some(row) = prev_rows.next().await.map_err(|e| e.to_string())? {
            Some((
                row_i64(&row, 0)?,
                row_i64(&row, 1)?,
                row_i64(&row, 2)?,
                row_i64(&row, 3)?,
                row_i64(&row, 4)?,
                row_i64(&row, 5)?,
            ))
        } else {
            None
        };
        drop(prev_rows);

        let new_prompt = step.token_usage.prompt_tokens as i64;
        let new_comp = step.token_usage.completion_tokens as i64;
        let new_total = step.token_usage.total_tokens as i64;
        let new_cached = step.token_usage.cached_prompt_tokens as i64;
        let new_reason = step.token_usage.reasoning_tokens as i64;
        let new_est = if step.token_usage.estimated { 1i64 } else { 0i64 };

        let (needs_run_update, needs_recompute_est, dp, dc, dt, dcp, dr) = match prev_tokens {
            Some((op, oc, ot, ocp, or_tok, oest)) => {
                let dp = new_prompt - op;
                let dc = new_comp - oc;
                let dt = new_total - ot;
                let dcp = new_cached - ocp;
                let dr = new_reason - or_tok;
                let est_up = oest == 0 && new_est != 0;
                let est_down = oest != 0 && new_est == 0;
                let any_change =
                    dp != 0 || dc != 0 || dt != 0 || dcp != 0 || dr != 0 || est_up || est_down;
                (any_change, est_down, dp, dc, dt, dcp, dr)
            }
            None => (false, false, 0, 0, 0, 0, 0),
        };

        let p = vec![
            Value::from(step.id),
            Value::from(step.status.as_str()),
            Value::from(step.output_text.as_str()),
            Value::from(out_json_str),
            Value::from(tool_calls_str),
            Value::from(branch_str),
            Value::from(new_prompt),
            Value::from(new_comp),
            Value::from(new_total),
            Value::from(step.latency_ms as i64),
            Value::from(step.error.as_deref()),
            Value::from(step.finished_at.as_deref()),
            Value::from(step.input_summary.as_str()),
            Value::from(new_cached),
            Value::from(new_reason),
            Value::from(new_est),
            Value::from(step.reasoning_text.as_deref()),
            Value::from(step.attempts.max(1) as i64),
            Value::from(citations_str),
            Value::from(has_retrieval_empty),
        ];

        const UPDATE_STEP_SQL: &str = "UPDATE run_steps SET status = ?2, input_summary = ?13, output_text = ?3, output_json = ?4, tool_calls_json = ?5, branch_decision_json = ?6, prompt_tokens = ?7, completion_tokens = ?8, total_tokens = ?9, cached_prompt_tokens = ?14, reasoning_tokens = ?15, usage_estimated = ?16, reasoning_text = ?17, attempts = ?18, latency_ms = ?10, error = ?11, finished_at = ?12, citations_json = ?19, has_retrieval_empty = ?20 WHERE id = ?1";

        if !needs_run_update {
            conn.execute(UPDATE_STEP_SQL, p)
                .await
                .map_err(|e| e.to_string())?;
            return Ok(());
        }

        conn.execute("BEGIN", ()).await.map_err(|e| e.to_string())?;
        let res: Result<(), String> = async {
            conn.execute(UPDATE_STEP_SQL, p)
                .await
                .map_err(|e| e.to_string())?;

            // Keep parent run cumulative token counters live incrementally in O(1) while steps complete mid-run.
            if needs_recompute_est {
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
            } else {
                conn.execute(
                    "UPDATE runs SET
                        prompt_tokens = CASE WHEN prompt_tokens + ?2 < 0 THEN 0 ELSE prompt_tokens + ?2 END,
                        completion_tokens = CASE WHEN completion_tokens + ?3 < 0 THEN 0 ELSE completion_tokens + ?3 END,
                        total_tokens = CASE WHEN total_tokens + ?4 < 0 THEN 0 ELSE total_tokens + ?4 END,
                        cached_prompt_tokens = CASE WHEN cached_prompt_tokens + ?5 < 0 THEN 0 ELSE cached_prompt_tokens + ?5 END,
                        reasoning_tokens = CASE WHEN reasoning_tokens + ?6 < 0 THEN 0 ELSE reasoning_tokens + ?6 END,
                        usage_estimated = CASE WHEN ?7 != 0 THEN 1 ELSE usage_estimated END
                     WHERE trace_id = ?1",
                    params![step.trace_id.as_str(), dp, dc, dt, dcp, dr, new_est],
                )
                .await
                .map_err(|e| e.to_string())?;
            }
            Ok(())
        }
        .await;
        if let Err(err) = res {
            let _ = conn.execute("ROLLBACK", ()).await;
            return Err(err);
        }
        conn.execute("COMMIT", ()).await.map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn list_runs(
        &self,
        workspace_id: Option<&str>,
        status: Option<&str>,
        query: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RunRecord>, String> {
        self.list_runs_with_filter(&RunListFilter {
            workspace_id,
            status,
            query,
            limit,
            ..Default::default()
        })
        .await
    }

    /// Finds the global latest top-level eligible run in scope (before status/sub-origin/hide_empty/search filters).
    pub(super) async fn find_latest_scoped_trace_id(
        conn: &db::Connection,
        filter: &RunListFilter<'_>,
        origin_kinds: Option<&std::collections::HashSet<String>>,
    ) -> Result<Option<String>, String> {
        let mut clauses: Vec<String> = vec!["parent_trace_id IS NULL".to_string()];
        let mut bind_params: Vec<Value> = Vec::new();

        if let Some(ws) = filter
            .workspace_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all")
        {
            bind_params.push(Value::from(ws.to_string()));
            clauses.push(format!("workspace_id = ?{}", bind_params.len()));
        }
        if let Some(wf) = filter
            .workflow_name
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all")
        {
            bind_params.push(Value::from(wf.to_string()));
            clauses.push(format!("workflow_name = ?{}", bind_params.len()));
        }

        let allow_eval = origin_kinds.is_some_and(|kinds| kinds.contains("eval"));
        let allow_debug =
            filter.include_debug || origin_kinds.is_some_and(|kinds| kinds.contains("debug"));
        let mut excluded: Vec<&str> = Vec::new();
        if !allow_debug {
            excluded.push("'debug'");
        }
        if !allow_eval {
            excluded.push("'eval'");
        }
        if !excluded.is_empty() {
            clauses.push(format!("origin_kind NOT IN ({})", excluded.join(", ")));
        }

        let sql = format!(
            "SELECT trace_id FROM runs WHERE {} ORDER BY started_at DESC, rowid DESC LIMIT 1",
            clauses.join(" AND ")
        );
        query_optional(conn, &sql, bind_params, |row| row_str(row, 0)).await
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
        self.list_runs_with_filter(&RunListFilter {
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

    pub async fn list_runs_with_filter(
        &self,
        filter: &RunListFilter<'_>,
    ) -> Result<Vec<RunRecord>, String> {
        self.list_runs_page_with_filter(filter)
            .await
            .map(|(runs, _)| runs)
    }

    pub async fn list_runs_page_with_filter(
        &self,
        filter: &RunListFilter<'_>,
    ) -> Result<(Vec<RunRecord>, bool), String> {
        self.list_runs_page_with_filter_boxed(filter).await
    }

    #[inline(never)]
    fn list_runs_page_with_filter_boxed<'a>(
        &'a self,
        filter: &'a RunListFilter<'a>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<(Vec<RunRecord>, bool), String>> + Send + 'a>,
    > {
        Box::pin(self.list_runs_page_with_filter_inner(filter))
    }

    async fn list_runs_page_with_filter_inner(
        &self,
        filter: &RunListFilter<'_>,
    ) -> Result<(Vec<RunRecord>, bool), String> {
        let conn = self.read_conn().await;
        let mut clauses: Vec<String> = Vec::new();
        let mut bind_params: Vec<Value> = Vec::new();

        if let Some(ws) = filter
            .workspace_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all")
        {
            bind_params.push(Value::from(ws.to_string()));
            clauses.push(format!("workspace_id = ?{}", bind_params.len()));
        }
        if let Some(wf) = filter
            .workflow_name
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all")
        {
            bind_params.push(Value::from(wf.to_string()));
            clauses.push(format!("workflow_name = ?{}", bind_params.len()));
        }
        if let Some(st) = filter
            .status
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all")
        {
            if st == "waiting_approval" {
                clauses.push("status IN ('waiting_approval', 'waiting_input')".to_string());
            } else {
                bind_params.push(Value::from(st.to_string()));
                clauses.push(format!("status = ?{}", bind_params.len()));
            }
        }
        if let Some(src) = filter
            .source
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
        let origin_kinds = parse_origin_filter(filter.origin);
        if filter.hide_empty {
            const NON_EMPTY_RUN_SQL: &str = "total_tokens > 0 \
                OR status != 'completed' \
                OR EXISTS (SELECT 1 FROM runs c WHERE c.parent_trace_id IS NOT NULL AND c.parent_trace_id = runs.trace_id) \
                OR EXISTS (SELECT 1 FROM feedback f WHERE f.run_id = runs.trace_id)";
            let latest_id =
                Self::find_latest_scoped_trace_id(&conn, filter, origin_kinds.as_ref()).await?;
            if let Some(latest_id) = latest_id {
                bind_params.push(Value::from(latest_id));
                clauses.push(format!(
                    "({NON_EMPTY_RUN_SQL} OR trace_id = ?{})",
                    bind_params.len()
                ));
            } else {
                clauses.push(format!("({NON_EMPTY_RUN_SQL})"));
            }
        }
        if filter.top_level {
            clauses.push("parent_trace_id IS NULL".to_string());
        }
        if let Some(since_raw) = filter.since.map(str::trim).filter(|s| !s.is_empty()) {
            let normalized = DateTime::parse_from_rfc3339(since_raw)
                .map(|dt| dt.with_timezone(&Utc).to_rfc3339())
                .unwrap_or_else(|_| since_raw.to_string());
            bind_params.push(Value::from(normalized));
            clauses.push(format!("started_at >= ?{}", bind_params.len()));
        }
        if filter.catch_up {
            clauses.push("is_catch_up != 0".to_string());
        }

        if let Some(ref kinds) = origin_kinds {
            if kinds.len() == 1 {
                let kind = kinds.iter().next().expect("non-empty").clone();
                bind_params.push(Value::from(kind));
                clauses.push(format!("origin_kind = ?{}", bind_params.len()));
            } else {
                let mut sorted_kinds: Vec<&str> = kinds.iter().map(String::as_str).collect();
                sorted_kinds.sort_unstable();
                let placeholders: Vec<String> = sorted_kinds
                    .into_iter()
                    .map(|k| {
                        bind_params.push(Value::from(k.to_string()));
                        format!("?{}", bind_params.len())
                    })
                    .collect();
                clauses.push(format!("origin_kind IN ({})", placeholders.join(", ")));
            }
        } else if filter.include_debug {
            clauses.push("origin_kind != 'eval'".to_string());
        } else {
            clauses.push("origin_kind NOT IN ('debug', 'eval')".to_string());
        }

        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", clauses.join(" AND "))
        };

        let page_limit = filter.limit.max(1);
        let fetch_plus_one = page_limit.saturating_add(1);
        let has_query = filter.query.map(str::trim).is_some_and(|s| !s.is_empty());
        let sql = if has_query || !filter.top_level {
            format!("SELECT {RUN_SELECT_COLS} FROM runs{where_sql} ORDER BY started_at DESC, rowid DESC")
        } else {
            bind_params.push(Value::from(fetch_plus_one as i64));
            let limit_idx = bind_params.len();
            bind_params.push(Value::from(filter.offset as i64));
            let offset_idx = bind_params.len();
            format!(
                "SELECT {RUN_SELECT_COLS} FROM runs{where_sql} ORDER BY started_at DESC, rowid DESC LIMIT ?{limit_idx} OFFSET ?{offset_idx}"
            )
        };
        let rows = query_all(&conn, &sql, bind_params, row_to_run).await?;

        let excluded_tree = if !filter.top_level && rows.iter().any(|r| r.parent_trace_id.is_some())
        {
            let allow_debug_tree = filter.include_debug
                || origin_kinds
                    .as_ref()
                    .is_some_and(|kinds| kinds.contains("debug"));
            let allow_eval_tree = origin_kinds
                .as_ref()
                .is_some_and(|kinds| kinds.contains("eval"));
            let light_runs = query_all(
                &conn,
                "SELECT trace_id, parent_trace_id, source, origin_json FROM runs",
                (),
                |row| {
                    let source = row_str(row, 2)?;
                    let origin_json = row_opt_str(row, 3)?;
                    let origin = parse_run_origin(origin_json.as_deref(), &source);
                    Ok((row_str(row, 0)?, row_opt_str(row, 1)?, origin))
                },
            )
            .await?;
            collect_descendant_trace_ids_with(
                &light_runs,
                |r| r.0.as_str(),
                |r| r.1.as_deref(),
                |r| {
                    let kind = r.2.kind.trim().to_ascii_lowercase();
                    (kind == "eval" && !allow_eval_tree) || (kind == "debug" && !allow_debug_tree)
                },
            )
        } else {
            std::collections::HashSet::new()
        };

        let q_lower = filter
            .query
            .map(|q| q.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        let mut skipped = 0usize;
        let mut out = Vec::new();
        for run in rows {
            if excluded_tree.contains(&run.trace_id) {
                continue;
            }
            let kind = run.origin.kind.trim().to_ascii_lowercase();
            if let Some(ref kinds) = origin_kinds {
                if !kinds.contains(&kind) {
                    continue;
                }
            } else if kind == "eval" || (!filter.include_debug && kind == "debug") {
                continue;
            }
            if let Some(q) = &q_lower {
                let matches_wf_meta = filter
                    .query_matched_workflows
                    .iter()
                    .any(|(ws_id, wf_name)| {
                        ws_id == &run.workspace_id && wf_name == &run.workflow_name
                    });
                if !matches_wf_meta {
                    let hay = format!(
                        "{} {} {} {} {} {}",
                        run.trace_id,
                        run.session_id,
                        run.workflow_name,
                        run.workspace_name,
                        run.input_json,
                        run.final_output.as_deref().unwrap_or("")
                    )
                    .to_lowercase();
                    if !hay.contains(q) {
                        continue;
                    }
                }
            }
            if has_query || !filter.top_level {
                if skipped < filter.offset {
                    skipped += 1;
                    continue;
                }
            }
            out.push(run);
            if out.len() >= fetch_plus_one {
                break;
            }
        }
        let has_more = out.len() > page_limit;
        if has_more {
            out.truncate(page_limit);
        }
        if filter.top_level && !out.is_empty() {
            rollup_descendant_tokens_for_top_level_runs(&conn, &mut out).await?;
        }
        Ok((out, has_more))
    }

    pub async fn get_run_detail(&self, trace_id: &str) -> Result<Option<RunDetail>, String> {
        let conn = self.read_conn().await;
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

        let child_sql = format!(
            "SELECT {RUN_SELECT_COLS} FROM runs WHERE parent_trace_id IS NOT NULL AND parent_trace_id = ?1 ORDER BY started_at ASC"
        );
        let mut queue = std::collections::VecDeque::from([trace_id.to_string()]);
        let mut visited = std::collections::HashSet::from([trace_id.to_string()]);
        let mut child_runs = Vec::new();
        while let Some(parent_id) = queue.pop_front() {
            let children = query_all(&conn, &child_sql, params![parent_id], row_to_run).await?;
            for child in children {
                if visited.insert(child.trace_id.clone()) {
                    queue.push_back(child.trace_id.clone());
                    child_runs.push(child);
                }
            }
        }
        child_runs.sort_by(|a, b| a.started_at.cmp(&b.started_at));

        let pending_inputs_sql = format!(
            "SELECT {} FROM human_inputs WHERE trace_id = ?1 AND status = 'pending' ORDER BY created_at ASC",
            super::human_inputs::HUMAN_INPUT_SELECT_COLS
        );
        let pending_human_inputs = query_all(
            &conn,
            &pending_inputs_sql,
            params![trace_id],
            super::human_inputs::row_to_stored_human_input,
        )
        .await?
        .into_iter()
        .map(|r| r.record)
        .collect();

        Ok(Some(RunDetail {
            run,
            steps,
            approvals,
            sibling_runs,
            child_runs,
            definition_changed: false,
            pending_human_inputs,
        }))
    }

    pub async fn get_session_latest_trace(&self, session_id: &str) -> Result<Option<String>, String> {
        let conn = self.read_conn().await;
        query_optional(
            &conn,
            "SELECT trace_id FROM runs WHERE session_id = ?1 ORDER BY started_at DESC LIMIT 1",
            params![session_id],
            |row| row_str(row, 0),
        )
        .await
    }

    pub async fn has_child_runs(&self, trace_id: &str) -> Result<bool, String> {
        let conn = self.read_conn().await;
        let found = query_optional(
            &conn,
            "SELECT 1 FROM runs WHERE parent_trace_id IS NOT NULL AND parent_trace_id = ?1 LIMIT 1",
            params![trace_id],
            |row| row_i64(row, 0),
        )
        .await?;
        Ok(found.is_some())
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

        conn.execute("BEGIN", ()).await.map_err(|e| e.to_string())?;
        let tx_res: Result<(), String> = async {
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
            conn.execute(
                "UPDATE human_inputs SET status = 'cancelled', resolved_at = COALESCE(resolved_at, ?2) WHERE trace_id = ?1 AND status = 'pending'",
                params![trace_id, finished_at],
            )
            .await
            .map_err(|e| e.to_string())?;
            if existing.parent_trace_id.is_none() {
                super::journal::delete_run_tree_journal_with_conn(&conn, trace_id).await?;
            }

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
            Ok(())
        }
        .await;
        if let Err(err) = tx_res {
            let _ = conn.execute("ROLLBACK", ()).await;
            return Err(err);
        }
        conn.execute("COMMIT", ()).await.map_err(|e| e.to_string())?;

        query_optional(&conn, &run_sql, params![trace_id], row_to_run).await
    }

    pub async fn list_steps_for_trace(
        &self,
        trace_id: &str,
    ) -> Result<Vec<StepExecutionRecord>, String> {
        let conn = self.read_conn().await;
        let step_sql = format!(
            "SELECT {STEP_SELECT_COLS} FROM run_steps WHERE trace_id = ?1 ORDER BY step_index ASC, id ASC"
        );
        query_all(&conn, &step_sql, params![trace_id], row_to_step).await
    }

    pub async fn list_descendant_runs(
        &self,
        root_trace_id: &str,
    ) -> Result<Vec<(RunRecord, Vec<StepExecutionRecord>)>, String> {
        let conn = self.conn.lock().await;
        let child_sql = format!(
            "SELECT {RUN_SELECT_COLS} FROM runs WHERE parent_trace_id IS NOT NULL AND parent_trace_id = ?1 ORDER BY started_at ASC"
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

/// Rolls up child `subworkflow:` token usage onto top-level runs without mutating SQLite rows.
async fn rollup_descendant_tokens_for_top_level_runs(
    conn: &db::Connection,
    runs: &mut [RunRecord],
) -> Result<(), String> {
    if runs.is_empty() {
        return Ok(());
    }
    let mut frontier: Vec<(String, usize)> = Vec::with_capacity(runs.len());
    let mut visited: std::collections::HashSet<String> =
        std::collections::HashSet::with_capacity(runs.len());
    for (idx, run) in runs.iter().enumerate() {
        if visited.insert(run.trace_id.clone()) {
            frontier.push((run.trace_id.clone(), idx));
        }
    }

    while !frontier.is_empty() {
        let mut parent_to_root: std::collections::HashMap<String, usize> =
            std::collections::HashMap::with_capacity(frontier.len());
        let mut unique_parents: Vec<String> = Vec::with_capacity(frontier.len());
        for (parent_id, root_idx) in frontier.drain(..) {
            if parent_to_root.insert(parent_id.clone(), root_idx).is_none() {
                unique_parents.push(parent_id);
            }
        }

        for chunk in unique_parents.chunks(500) {
            let placeholders = (1..=chunk.len())
                .map(|i| format!("?{i}"))
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!(
                "SELECT trace_id, parent_trace_id, source, prompt_tokens, completion_tokens, total_tokens, cached_prompt_tokens, reasoning_tokens, usage_estimated
                 FROM runs
                 WHERE parent_trace_id IN ({placeholders})"
            );
            let bind_params: Vec<Value> = chunk
                .iter()
                .map(|id| Value::from(id.clone()))
                .collect();
            let child_rows = query_all(conn, &sql, bind_params, |row| {
                Ok((
                    row_str(row, 0)?,
                    row_str(row, 1)?,
                    row_str(row, 2)?,
                    TokenUsage {
                        prompt_tokens: row_i64(row, 3)?.max(0) as u64,
                        completion_tokens: row_i64(row, 4)?.max(0) as u64,
                        total_tokens: row_i64(row, 5)?.max(0) as u64,
                        cached_prompt_tokens: row_i64(row, 6)?.max(0) as u64,
                        reasoning_tokens: row_i64(row, 7)?.max(0) as u64,
                        estimated: row_i64(row, 8)? != 0,
                    },
                ))
            })
            .await?;

            for (child_id, parent_id, source, usage) in child_rows {
                let Some(&root_idx) = parent_to_root.get(&parent_id) else {
                    continue;
                };
                if !visited.insert(child_id.clone()) {
                    continue;
                }
                // `workflow_tool:` children are already added to their immediate parent at runtime.
                let already_rolled_into_parent =
                    source.trim().to_ascii_lowercase().starts_with("workflow_tool:");
                if !already_rolled_into_parent {
                    runs[root_idx].total_tokens.add(&usage);
                }
                frontier.push((child_id, root_idx));
            }
        }
    }

    Ok(())
}
