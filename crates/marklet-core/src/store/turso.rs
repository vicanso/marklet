use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use tokio::sync::Mutex;
use turso::{params, Builder, Connection, Database, Row, Value};

use crate::engine::events::{
    ApprovalRequestRecord, ApprovalStatus, RunDetail, RunOrigin, RunRecord, RunStatus,
    SessionSummary, StepExecutionRecord, ToolCallTrace,
};
use crate::llm::TokenUsage;

const RUN_SELECT_COLS: &str = "trace_id, session_id, workspace_id, workspace_name, workflow_name, source, status, input_json, final_output, error, prompt_tokens, completion_tokens, total_tokens, latency_ms, started_at, finished_at, cached_prompt_tokens, reasoning_tokens, usage_estimated, parent_trace_id, origin_json";
const STEP_SELECT_COLS: &str = "id, trace_id, step_index, step_id, step_type, status, model, input_summary, output_text, output_json, tool_calls_json, branch_decision_json, prompt_tokens, completion_tokens, total_tokens, latency_ms, error, started_at, finished_at, cached_prompt_tokens, reasoning_tokens, usage_estimated, reasoning_text, attempts, parallel_group";
const APPROVAL_SELECT_COLS: &str = "approval_id, trace_id, session_id, workspace_id, workflow_name, step_id, tool_name, arguments_json, status, reason, decided_by, created_at, decided_at, expires_at, edited_args_json";

const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS workspaces (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    path TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS runs (
    trace_id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    workspace_name TEXT NOT NULL,
    workflow_name TEXT NOT NULL,
    source TEXT NOT NULL,
    parent_trace_id TEXT,
    status TEXT NOT NULL,
    input_json TEXT NOT NULL,
    final_output TEXT,
    error TEXT,
    prompt_tokens INTEGER NOT NULL DEFAULT 0,
    completion_tokens INTEGER NOT NULL DEFAULT 0,
    total_tokens INTEGER NOT NULL DEFAULT 0,
    cached_prompt_tokens INTEGER NOT NULL DEFAULT 0,
    reasoning_tokens INTEGER NOT NULL DEFAULT 0,
    usage_estimated INTEGER NOT NULL DEFAULT 0,
    latency_ms INTEGER NOT NULL DEFAULT 0,
    started_at TEXT NOT NULL,
    finished_at TEXT,
    origin_json TEXT
);
CREATE INDEX IF NOT EXISTS idx_runs_session ON runs(session_id);
CREATE INDEX IF NOT EXISTS idx_runs_started ON runs(started_at DESC);
CREATE INDEX IF NOT EXISTS idx_runs_ws ON runs(workspace_id);

CREATE TABLE IF NOT EXISTS run_steps (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    trace_id TEXT NOT NULL,
    step_index INTEGER NOT NULL,
    step_id TEXT NOT NULL,
    step_type TEXT NOT NULL,
    status TEXT NOT NULL,
    model TEXT,
    input_summary TEXT NOT NULL,
    output_text TEXT NOT NULL,
    output_json TEXT,
    tool_calls_json TEXT NOT NULL,
    branch_decision_json TEXT,
    prompt_tokens INTEGER NOT NULL DEFAULT 0,
    completion_tokens INTEGER NOT NULL DEFAULT 0,
    total_tokens INTEGER NOT NULL DEFAULT 0,
    cached_prompt_tokens INTEGER NOT NULL DEFAULT 0,
    reasoning_tokens INTEGER NOT NULL DEFAULT 0,
    usage_estimated INTEGER NOT NULL DEFAULT 0,
    reasoning_text TEXT,
    attempts INTEGER NOT NULL DEFAULT 1,
    latency_ms INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    started_at TEXT NOT NULL,
    finished_at TEXT,
    parallel_group TEXT
);
CREATE INDEX IF NOT EXISTS idx_steps_trace ON run_steps(trace_id, step_index);

CREATE TABLE IF NOT EXISTS approvals (
    approval_id TEXT PRIMARY KEY,
    trace_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    workflow_name TEXT NOT NULL,
    step_id TEXT NOT NULL,
    tool_name TEXT NOT NULL,
    arguments_json TEXT NOT NULL,
    status TEXT NOT NULL,
    reason TEXT,
    decided_by TEXT,
    created_at TEXT NOT NULL,
    decided_at TEXT,
    expires_at TEXT NOT NULL,
    edited_args_json TEXT
);
CREATE INDEX IF NOT EXISTS idx_approvals_status ON approvals(status, created_at DESC);

CREATE TABLE IF NOT EXISTS workflow_checkpoints (
    workspace_id TEXT NOT NULL,
    workflow_name TEXT NOT NULL,
    checkpoint_key TEXT NOT NULL,
    trace_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (workspace_id, workflow_name, checkpoint_key)
);
CREATE INDEX IF NOT EXISTS idx_checkpoints_ws_wf ON workflow_checkpoints(workspace_id, workflow_name);

CREATE TABLE IF NOT EXISTS test_token_usage (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id TEXT NOT NULL,
    workflow_name TEXT NOT NULL,
    total_tokens INTEGER NOT NULL,
    started_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_test_tokens_ws_wf ON test_token_usage(workspace_id, workflow_name, started_at);
";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceRecord {
    pub id: String,
    pub name: String,
    pub path: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveRunSummary {
    pub trace_id: String,
    pub session_id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub workflow_name: String,
    pub source: String,
    pub status: RunStatus,
    pub current_step_id: Option<String>,
    pub started_at: String,
    pub elapsed_ms: u64,
    pub total_tokens: TokenUsage,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyStatsPoint {
    pub date: String,
    pub runs: usize,
    pub completed: usize,
    pub failed: usize,
    pub total_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawModelStats {
    pub model: String,
    pub calls: usize,
    pub tokens: TokenUsage,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowUsageStats {
    pub workflow_name: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub runs: usize,
    pub completed: usize,
    pub failed: usize,
    pub avg_latency_ms: u64,
    pub total_tokens: TokenUsage,
}

#[derive(Debug, Clone, Default)]
pub struct RawStatsAggregate {
    pub total_runs: usize,
    pub completed_runs: usize,
    pub failed_runs: usize,
    pub rejected_runs: usize,
    pub cancelled_runs: usize,
    pub running_runs: usize,
    pub waiting_approval_runs: usize,
    pub avg_latency_ms: u64,
    pub tokens: TokenUsage,
    pub daily: Vec<DailyStatsPoint>,
    pub by_model: Vec<RawModelStats>,
    pub by_workflow: Vec<WorkflowUsageStats>,
}

struct StepTokenRollup {
    step_count: i64,
    prompt_tokens: i64,
    completion_tokens: i64,
    total_tokens: i64,
    cached_prompt_tokens: i64,
    reasoning_tokens: i64,
    usage_estimated: i64,
}

/// Embedded pure-Rust Turso persistence store for workspaces, workflow runs, steps, and approvals.
pub struct TursoStore {
    _db: Database,
    conn: Mutex<Connection>,
}

impl TursoStore {
    /// Opens or creates the local Turso database at `db_path`, initializes tables, and applies migrations.
    pub async fn open(db_path: &Path) -> Result<Self, String> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let path_str = db_path.to_string_lossy().to_string();
        let db = Builder::new_local(&path_str)
            .build()
            .await
            .map_err(|e| e.to_string())?;
        Self::init_from_db(db).await
    }

    pub async fn open_in_memory() -> Result<Self, String> {
        let db = Builder::new_local(":memory:")
            .build()
            .await
            .map_err(|e| e.to_string())?;
        Self::init_from_db(db).await
    }

    async fn init_from_db(db: Database) -> Result<Self, String> {
        let conn = db.connect().map_err(|e| e.to_string())?;
        let _ = conn.busy_timeout(std::time::Duration::from_secs(5));

        // Configure pragmas gracefully; schema creation below succeeds even if a pragma is a no-op.
        let _ = conn.pragma_update("journal_mode", "WAL").await;
        let _ = conn.pragma_update("synchronous", "NORMAL").await;

        conn.execute_batch(SCHEMA_SQL)
            .await
            .map_err(|e| e.to_string())?;

        // Idempotent migrations for databases created prior to cached/reasoning/estimated usage columns.
        ensure_column(&conn, "runs", "cached_prompt_tokens", "INTEGER NOT NULL DEFAULT 0").await?;
        ensure_column(&conn, "runs", "reasoning_tokens", "INTEGER NOT NULL DEFAULT 0").await?;
        ensure_column(&conn, "runs", "usage_estimated", "INTEGER NOT NULL DEFAULT 0").await?;
        ensure_column(&conn, "runs", "parent_trace_id", "TEXT").await?;
        ensure_column(&conn, "runs", "origin_json", "TEXT").await?;
        ensure_column(&conn, "run_steps", "cached_prompt_tokens", "INTEGER NOT NULL DEFAULT 0").await?;
        ensure_column(&conn, "run_steps", "reasoning_tokens", "INTEGER NOT NULL DEFAULT 0").await?;
        ensure_column(&conn, "run_steps", "usage_estimated", "INTEGER NOT NULL DEFAULT 0").await?;
        ensure_column(&conn, "run_steps", "reasoning_text", "TEXT").await?;
        ensure_column(&conn, "run_steps", "attempts", "INTEGER NOT NULL DEFAULT 1").await?;
        ensure_column(&conn, "run_steps", "parallel_group", "TEXT").await?;
        ensure_column(&conn, "approvals", "edited_args_json", "TEXT").await?;

        Ok(Self {
            _db: db,
            conn: Mutex::new(conn),
        })
    }

    pub async fn recover_orphaned_runs(&self) -> Result<(), String> {
        let now = Utc::now().to_rfc3339();
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE runs SET status = 'failed', error = COALESCE(error, 'Interrupted by daemon restart'), finished_at = COALESCE(finished_at, ?1) WHERE status IN ('running', 'waiting_approval', 'waiting_input')",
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
        ];
        conn.execute(
            "INSERT INTO runs (trace_id, session_id, workspace_id, workspace_name, workflow_name, source, status, input_json, final_output, error, prompt_tokens, completion_tokens, total_tokens, cached_prompt_tokens, reasoning_tokens, usage_estimated, latency_ms, started_at, finished_at, parent_trace_id, origin_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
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
        ];
        conn.execute(
            "INSERT INTO run_steps (trace_id, step_index, step_id, step_type, status, model, input_summary, output_text, output_json, tool_calls_json, branch_decision_json, prompt_tokens, completion_tokens, total_tokens, cached_prompt_tokens, reasoning_tokens, usage_estimated, reasoning_text, attempts, latency_ms, error, started_at, finished_at, parallel_group)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24)",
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
        ];
        conn.execute(
            "UPDATE run_steps SET status = ?2, input_summary = ?13, output_text = ?3, output_json = ?4, tool_calls_json = ?5, branch_decision_json = ?6, prompt_tokens = ?7, completion_tokens = ?8, total_tokens = ?9, cached_prompt_tokens = ?14, reasoning_tokens = ?15, usage_estimated = ?16, reasoning_text = ?17, attempts = ?18, latency_ms = ?10, error = ?11, finished_at = ?12 WHERE id = ?1",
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
                "(total_tokens > 0 OR status IN ('running', 'waiting_approval', 'waiting_input', 'failed', 'rejected'))"
                    .to_string(),
            );
        }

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

    pub async fn list_session_summaries(
        &self,
        workspace_id: Option<&str>,
        status: Option<&str>,
        query: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SessionSummary>, String> {
        self.list_session_summaries_filtered(workspace_id, status, None, false, query, limit)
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
        let runs = self
            .list_runs_filtered(
                workspace_id,
                None,
                source_filter,
                hide_empty,
                None,
                limit.max(200),
            )
            .await?;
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

        let q_lower = query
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

            if let Some(st) = status {
                if !st.is_empty() && st != "all" && latest.status.as_str() != st {
                    continue;
                }
            }

            let mut total_tokens = TokenUsage::default();
            let mut total_latency = 0u64;
            for r in group {
                total_tokens.add(&r.total_tokens);
                total_latency += r.latency_ms;
            }

            if hide_empty
                && total_tokens.total_tokens == 0
                && !matches!(
                    latest.status,
                    RunStatus::Running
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

            if summaries.len() >= limit {
                break;
            }
        }
        Ok(summaries)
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
            RunStatus::Running | RunStatus::WaitingApproval | RunStatus::WaitingInput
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

    pub async fn list_active_runs(
        &self,
        workspace_id: Option<&str>,
    ) -> Result<Vec<ActiveRunSummary>, String> {
        let conn = self.conn.lock().await;
        let sql = format!(
            "SELECT {RUN_SELECT_COLS} FROM runs WHERE status IN ('running', 'waiting_approval', 'waiting_input') ORDER BY started_at DESC"
        );
        let runs = query_all(&conn, &sql, (), row_to_run).await?;
        let now = Utc::now();
        let mut out = Vec::new();
        for run in runs {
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

        let mut agg = RawStatsAggregate::default();
        let mut latency_sum: u64 = 0;
        let mut latency_count: usize = 0;
        let mut matched_traces: HashMap<String, DateTime<Utc>> = HashMap::new();
        let mut daily_map: BTreeMap<String, DailyStatsPoint> = BTreeMap::new();
        let mut wf_map: BTreeMap<(String, String, String), (WorkflowUsageStats, u64, usize)> =
            BTreeMap::new();

        for run in runs {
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
        query_optional(
            &conn,
            "SELECT trace_id, started_at, status FROM runs WHERE workspace_id = ?1 AND workflow_name = ?2 ORDER BY started_at DESC LIMIT 1",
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
        let rows = query_all(
            &conn,
            "SELECT r.trace_id, MAX(r.total_tokens, COALESCE((SELECT SUM(s.total_tokens) FROM run_steps s WHERE s.trace_id = r.trace_id), 0)) AS effective_tokens, r.started_at
             FROM runs r
             WHERE r.workspace_id = ?1 AND r.workflow_name = ?2
             ORDER BY r.started_at DESC",
            params![workspace_id, workflow_name],
            |row| Ok((row_str(row, 0)?, row_i64(row, 1)?, row_str(row, 2)?)),
        )
        .await?;

        let mut total = 0u64;
        let mut oldest_dt: Option<DateTime<Utc>> = None;
        for (trace_id, effective_tokens, started_at) in rows {
            if exclude_trace_id == Some(trace_id.as_str()) {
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

async fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    col_def: &str,
) -> Result<(), String> {
    let pragma = format!("PRAGMA table_info({table})");
    let mut rows = conn.query(&pragma, ()).await.map_err(|e| e.to_string())?;
    let mut exists = false;
    while let Some(row) = rows.next().await.map_err(|e| e.to_string())? {
        let col_name = row_str(&row, 1)?;
        if col_name == column {
            exists = true;
            break;
        }
    }
    drop(rows);
    if !exists {
        let alter = format!("ALTER TABLE {table} ADD COLUMN {column} {col_def}");
        conn.execute(&alter, ()).await.map_err(|e| e.to_string())?;
    }
    Ok(())
}

async fn summarize_trace_steps(
    conn: &Connection,
    trace_id: &str,
) -> Result<StepTokenRollup, String> {
    let mut rows = conn
        .query(
            "SELECT COUNT(*), COALESCE(SUM(prompt_tokens), 0), COALESCE(SUM(completion_tokens), 0), COALESCE(SUM(total_tokens), 0), COALESCE(SUM(cached_prompt_tokens), 0), COALESCE(SUM(reasoning_tokens), 0), COALESCE(MAX(usage_estimated), 0) FROM run_steps WHERE trace_id = ?1",
            params![trace_id],
        )
        .await
        .map_err(|e| e.to_string())?;
    let row = rows.next().await.map_err(|e| e.to_string())?;
    let Some(row) = row else {
        return Ok(StepTokenRollup {
            step_count: 0,
            prompt_tokens: 0,
            completion_tokens: 0,
            total_tokens: 0,
            cached_prompt_tokens: 0,
            reasoning_tokens: 0,
            usage_estimated: 0,
        });
    };
    Ok(StepTokenRollup {
        step_count: row_i64(&row, 0)?,
        prompt_tokens: row_i64(&row, 1)?,
        completion_tokens: row_i64(&row, 2)?,
        total_tokens: row_i64(&row, 3)?,
        cached_prompt_tokens: row_i64(&row, 4)?,
        reasoning_tokens: row_i64(&row, 5)?,
        usage_estimated: row_i64(&row, 6)?,
    })
}

async fn query_all<T, P, F>(
    conn: &Connection,
    sql: &str,
    params: P,
    mut map_row: F,
) -> Result<Vec<T>, String>
where
    P: turso::IntoParams,
    F: FnMut(&Row) -> Result<T, String>,
{
    let mut rows = conn.query(sql, params).await.map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().await.map_err(|e| e.to_string())? {
        out.push(map_row(&row)?);
    }
    Ok(out)
}

async fn query_optional<T, P, F>(
    conn: &Connection,
    sql: &str,
    params: P,
    mut map_row: F,
) -> Result<Option<T>, String>
where
    P: turso::IntoParams,
    F: FnMut(&Row) -> Result<T, String>,
{
    let mut rows = conn.query(sql, params).await.map_err(|e| e.to_string())?;
    let Some(row) = rows.next().await.map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    Ok(Some(map_row(&row)?))
}

fn row_str(row: &Row, idx: usize) -> Result<String, String> {
    match row.get_value(idx).map_err(|e| e.to_string())? {
        Value::Text(s) => Ok(s),
        Value::Integer(i) => Ok(i.to_string()),
        Value::Real(f) => Ok(f.to_string()),
        Value::Null => Err(format!("column {idx} is unexpectedly NULL")),
        Value::Blob(b) => Ok(String::from_utf8_lossy(&b).to_string()),
    }
}

fn row_opt_str(row: &Row, idx: usize) -> Result<Option<String>, String> {
    match row.get_value(idx).map_err(|e| e.to_string())? {
        Value::Null => Ok(None),
        Value::Text(s) => Ok(Some(s)),
        Value::Integer(i) => Ok(Some(i.to_string())),
        Value::Real(f) => Ok(Some(f.to_string())),
        Value::Blob(b) => Ok(Some(String::from_utf8_lossy(&b).to_string())),
    }
}

fn row_i64(row: &Row, idx: usize) -> Result<i64, String> {
    match row.get_value(idx).map_err(|e| e.to_string())? {
        Value::Integer(i) => Ok(i),
        Value::Real(f) => Ok(f as i64),
        Value::Null => Ok(0),
        other => Err(format!("column {idx} expected integer, got {other:?}")),
    }
}

fn row_to_workspace(row: &Row) -> Result<WorkspaceRecord, String> {
    Ok(WorkspaceRecord {
        id: row_str(row, 0)?,
        name: row_str(row, 1)?,
        path: row_str(row, 2)?,
        created_at: row_str(row, 3)?,
    })
}

fn row_to_run(row: &Row) -> Result<RunRecord, String> {
    let source = row_str(row, 5)?;
    let status_str = row_str(row, 6)?;
    let input_str = row_str(row, 7)?;
    let origin = row_opt_str(row, 20)?
        .and_then(|s| serde_json::from_str::<RunOrigin>(&s).ok())
        .unwrap_or_else(|| RunOrigin::from_source(&source));
    Ok(RunRecord {
        trace_id: row_str(row, 0)?,
        session_id: row_str(row, 1)?,
        workspace_id: row_str(row, 2)?,
        workspace_name: row_str(row, 3)?,
        workflow_name: row_str(row, 4)?,
        source,
        origin,
        parent_trace_id: row_opt_str(row, 19)?,
        status: RunStatus::from_str(&status_str),
        input_json: serde_json::from_str(&input_str).unwrap_or(JsonValue::Null),
        final_output: row_opt_str(row, 8)?,
        error: row_opt_str(row, 9)?,
        total_tokens: TokenUsage {
            prompt_tokens: row_i64(row, 10)? as u64,
            completion_tokens: row_i64(row, 11)? as u64,
            total_tokens: row_i64(row, 12)? as u64,
            cached_prompt_tokens: row_i64(row, 16)? as u64,
            reasoning_tokens: row_i64(row, 17)? as u64,
            estimated: row_i64(row, 18)? != 0,
        },
        latency_ms: row_i64(row, 13)? as u64,
        started_at: row_str(row, 14)?,
        finished_at: row_opt_str(row, 15)?,
    })
}

fn row_to_step(row: &Row) -> Result<StepExecutionRecord, String> {
    let status_str = row_str(row, 5)?;
    let out_json_str = row_opt_str(row, 9)?;
    let tc_str = row_str(row, 10)?;
    let branch_str = row_opt_str(row, 11)?;
    Ok(StepExecutionRecord {
        id: row_i64(row, 0)?,
        trace_id: row_str(row, 1)?,
        step_index: row_i64(row, 2)? as usize,
        step_id: row_str(row, 3)?,
        step_type: row_str(row, 4)?,
        status: RunStatus::from_str(&status_str),
        model: row_opt_str(row, 6)?,
        input_summary: row_str(row, 7)?,
        output_text: row_str(row, 8)?,
        output_json: out_json_str.and_then(|s| serde_json::from_str(&s).ok()),
        tool_calls: serde_json::from_str::<Vec<ToolCallTrace>>(&tc_str).unwrap_or_default(),
        branch_decision: branch_str.and_then(|s| serde_json::from_str(&s).ok()),
        token_usage: TokenUsage {
            prompt_tokens: row_i64(row, 12)? as u64,
            completion_tokens: row_i64(row, 13)? as u64,
            total_tokens: row_i64(row, 14)? as u64,
            cached_prompt_tokens: row_i64(row, 19)? as u64,
            reasoning_tokens: row_i64(row, 20)? as u64,
            estimated: row_i64(row, 21)? != 0,
        },
        reasoning_text: row_opt_str(row, 22)?,
        attempts: row_i64(row, 23).unwrap_or(1).max(1) as u32,
        latency_ms: row_i64(row, 15)? as u64,
        error: row_opt_str(row, 16)?,
        started_at: row_str(row, 17)?,
        finished_at: row_opt_str(row, 18)?,
        parallel_group: row_opt_str(row, 24)?,
    })
}

fn row_to_approval(row: &Row) -> Result<ApprovalRequestRecord, String> {
    let args_str = row_str(row, 7)?;
    let status_str = row_str(row, 8)?;
    let edited_args = row_opt_str(row, 14)?
        .and_then(|s| serde_json::from_str::<JsonValue>(&s).ok());
    Ok(ApprovalRequestRecord {
        approval_id: row_str(row, 0)?,
        trace_id: row_str(row, 1)?,
        session_id: row_str(row, 2)?,
        workspace_id: row_str(row, 3)?,
        workflow_name: row_str(row, 4)?,
        step_id: row_str(row, 5)?,
        tool_name: row_str(row, 6)?,
        arguments: serde_json::from_str(&args_str).unwrap_or(JsonValue::Null),
        edited_args,
        status: ApprovalStatus::from_str(&status_str),
        reason: row_opt_str(row, 9)?,
        decided_by: row_opt_str(row, 10)?,
        created_at: row_str(row, 11)?,
        decided_at: row_opt_str(row, 12)?,
        expires_at: row_str(row, 13)?,
    })
}

fn preview_input(input: &JsonValue) -> String {
    if let Some(obj) = input.as_object() {
        for key in ["question", "symptom", "query", "message", "order_id", "service"] {
            if let Some(val) = obj.get(key).and_then(|v| v.as_str()) {
                if !val.trim().is_empty() {
                    return val.chars().take(120).collect();
                }
            }
        }
        return obj
            .iter()
            .take(2)
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join(", ")
            .chars()
            .take(120)
            .collect();
    }
    input.to_string().chars().take(120).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn migrates_legacy_db_and_preserves_granular_usage() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("legacy.db");
        {
            let db = Builder::new_local(db_path.to_str().unwrap())
                .build()
                .await
                .unwrap();
            let conn = db.connect().unwrap();
            conn.execute_batch(
                "
                CREATE TABLE runs (
                    trace_id TEXT PRIMARY KEY,
                    session_id TEXT NOT NULL,
                    workspace_id TEXT NOT NULL,
                    workspace_name TEXT NOT NULL,
                    workflow_name TEXT NOT NULL,
                    source TEXT NOT NULL,
                    status TEXT NOT NULL,
                    input_json TEXT NOT NULL,
                    final_output TEXT,
                    error TEXT,
                    prompt_tokens INTEGER NOT NULL DEFAULT 0,
                    completion_tokens INTEGER NOT NULL DEFAULT 0,
                    total_tokens INTEGER NOT NULL DEFAULT 0,
                    latency_ms INTEGER NOT NULL DEFAULT 0,
                    started_at TEXT NOT NULL,
                    finished_at TEXT
                );
                CREATE TABLE run_steps (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    trace_id TEXT NOT NULL,
                    step_index INTEGER NOT NULL,
                    step_id TEXT NOT NULL,
                    step_type TEXT NOT NULL,
                    status TEXT NOT NULL,
                    model TEXT,
                    input_summary TEXT NOT NULL,
                    output_text TEXT NOT NULL,
                    output_json TEXT,
                    tool_calls_json TEXT NOT NULL,
                    branch_decision_json TEXT,
                    prompt_tokens INTEGER NOT NULL DEFAULT 0,
                    completion_tokens INTEGER NOT NULL DEFAULT 0,
                    total_tokens INTEGER NOT NULL DEFAULT 0,
                    latency_ms INTEGER NOT NULL DEFAULT 0,
                    error TEXT,
                    started_at TEXT NOT NULL,
                    finished_at TEXT
                );
                CREATE TABLE approvals (
                    approval_id TEXT PRIMARY KEY,
                    trace_id TEXT NOT NULL,
                    session_id TEXT NOT NULL,
                    workspace_id TEXT NOT NULL,
                    workflow_name TEXT NOT NULL,
                    step_id TEXT NOT NULL,
                    tool_name TEXT NOT NULL,
                    arguments_json TEXT NOT NULL,
                    status TEXT NOT NULL,
                    reason TEXT,
                    decided_by TEXT,
                    created_at TEXT NOT NULL,
                    decided_at TEXT,
                    expires_at TEXT NOT NULL
                );
                INSERT INTO runs (trace_id, session_id, workspace_id, workspace_name, workflow_name, source, status, input_json, prompt_tokens, completion_tokens, total_tokens, latency_ms, started_at)
                VALUES ('trc_legacy', 'sess_legacy', 'ws1', 'Legacy WS', 'wf_old', 'studio', 'completed', '{}', 100, 50, 150, 320, '2026-12-01T10:00:00Z');
                ",
            )
            .await
            .unwrap();
        }

        let store = TursoStore::open(&db_path).await.unwrap();
        let ws = WorkspaceRecord {
            id: "ws1".to_string(),
            name: "Legacy WS".to_string(),
            path: "/tmp/legacy".to_string(),
            created_at: "2026-12-01T10:00:00Z".to_string(),
        };
        store.upsert_workspace(&ws).await.unwrap();
        assert_eq!(store.list_workspaces().await.unwrap().len(), 1);

        let legacy_detail = store.get_run_detail("trc_legacy").await.unwrap().unwrap();
        assert_eq!(legacy_detail.run.total_tokens.total_tokens, 150);
        assert_eq!(legacy_detail.run.total_tokens.cached_prompt_tokens, 0);
        assert!(!legacy_detail.run.total_tokens.estimated);

        let run = RunRecord {
            trace_id: "trc_granular".to_string(),
            session_id: "sess_granular".to_string(),
            workspace_id: "ws1".to_string(),
            workspace_name: "Legacy WS".to_string(),
            workflow_name: "wf_new".to_string(),
            source: "studio".to_string(),
            origin: RunOrigin::from_source("studio"),
            parent_trace_id: Some("trc_legacy".to_string()),
            status: RunStatus::Running,
            input_json: serde_json::json!({"q": "hi"}),
            final_output: None,
            error: None,
            total_tokens: TokenUsage::default(),
            latency_ms: 0,
            started_at: chrono::Utc::now().to_rfc3339(),
            finished_at: None,
        };
        store.insert_run(&run).await.unwrap();
        let mut step = StepExecutionRecord {
            id: 0,
            trace_id: "trc_granular".to_string(),
            step_index: 0,
            step_id: "reason_step".to_string(),
            step_type: "llm".to_string(),
            status: RunStatus::Running,
            model: Some("claude-sonnet".to_string()),
            input_summary: "prompt".to_string(),
            output_text: String::new(),
            output_json: None,
            tool_calls: Vec::new(),
            branch_decision: None,
            token_usage: TokenUsage::default(),
            reasoning_text: None,
            attempts: 1,
            latency_ms: 0,
            error: None,
            started_at: chrono::Utc::now().to_rfc3339(),
            finished_at: None,
            parallel_group: None,
        };
        step.id = store.insert_step(&step).await.unwrap();
        assert!(step.id > 0);
        step.status = RunStatus::Completed;
        step.output_text = "done".to_string();
        step.reasoning_text = Some("step-by-step thought".to_string());
        step.token_usage = TokenUsage {
            prompt_tokens: 120,
            completion_tokens: 45,
            total_tokens: 165,
            cached_prompt_tokens: 80,
            reasoning_tokens: 20,
            estimated: true,
        };
        step.latency_ms = 210;
        step.finished_at = Some(chrono::Utc::now().to_rfc3339());
        store.finish_step(&step).await.unwrap();

        let detail = store.get_run_detail("trc_granular").await.unwrap().unwrap();
        assert_eq!(detail.run.total_tokens.cached_prompt_tokens, 80);
        assert_eq!(detail.run.total_tokens.reasoning_tokens, 20);
        assert!(detail.run.total_tokens.estimated);
        assert_eq!(
            detail.steps[0].reasoning_text.as_deref(),
            Some("step-by-step thought")
        );

        let cancelled = store
            .cancel_run_row("trc_granular", "Cancelled by test", &chrono::Utc::now().to_rfc3339())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(cancelled.status, RunStatus::Cancelled);
        assert_eq!(cancelled.total_tokens.total_tokens, 165);

        let stats = store.aggregate_stats(Some("ws1"), None).await.unwrap();
        assert_eq!(stats.total_runs, 2);
        assert_eq!(stats.by_model.len(), 1);
        assert_eq!(stats.by_model[0].tokens.cached_prompt_tokens, 80);
        assert_eq!(stats.by_model[0].tokens.reasoning_tokens, 20);
        assert_eq!(detail.run.parent_trace_id.as_deref(), Some("trc_legacy"));

        assert!(!store.has_checkpoint("ws1", "wf_new", "msg_1").await.unwrap());
        store
            .commit_checkpoint("ws1", "wf_new", "msg_1", "trc_granular")
            .await
            .unwrap();
        assert!(store.has_checkpoint("ws1", "wf_new", "msg_1").await.unwrap());
        store.clear_checkpoints("ws1", "wf_new").await.unwrap();
        assert!(!store.has_checkpoint("ws1", "wf_new", "msg_1").await.unwrap());
    }
}
