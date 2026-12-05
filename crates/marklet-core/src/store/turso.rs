mod approvals_and_stats;
pub mod conversations;
pub mod evals_and_feedback;
pub mod knowledge_gaps;
pub mod retention;
mod rows;
mod runs_and_steps;
pub mod tool_kv;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use turso::{Builder, Connection, Database};

use crate::engine::conversation::ConversationCoordinator;
use crate::engine::events::RunStatus;
use crate::llm::TokenUsage;

pub use conversations::ConversationTurnRecord;
pub use evals_and_feedback::{
    EvalCaseDiffStatus, EvalCaseResultRecord, EvalDiffSummary, EvalRunRecord, EvalRunWithCases,
    FeedbackRecord,
};
pub use knowledge_gaps::{KnowledgeGapGroup, KnowledgeGapRunRef, KnowledgeGapSignals};
pub use retention::{DbStorageCounts, StorePruneResult};
pub use rows::preview_input as preview_run_input;
pub use runs_and_steps::RunListFilter;
use rows::ensure_column;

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
    origin_json TEXT,
    actor_json TEXT,
    conversation_key TEXT,
    conversation_owner TEXT
);
CREATE INDEX IF NOT EXISTS idx_runs_session ON runs(session_id);
CREATE INDEX IF NOT EXISTS idx_runs_started ON runs(started_at DESC);
CREATE INDEX IF NOT EXISTS idx_runs_ws ON runs(workspace_id);
CREATE INDEX IF NOT EXISTS idx_runs_ws_started ON runs(workspace_id, started_at DESC);
CREATE INDEX IF NOT EXISTS idx_runs_ws_wf_started ON runs(workspace_id, workflow_name, started_at DESC);
CREATE INDEX IF NOT EXISTS idx_runs_active_status ON runs(status) WHERE status IN ('queued', 'running', 'waiting_approval', 'waiting_input');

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
    parallel_group TEXT,
    citations_json TEXT
);
CREATE INDEX IF NOT EXISTS idx_steps_trace ON run_steps(trace_id, step_index);
CREATE INDEX IF NOT EXISTS idx_run_steps_active_status ON run_steps(status) WHERE status IN ('running', 'waiting_approval', 'waiting_input');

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

CREATE TABLE IF NOT EXISTS tool_kv (
    workspace_id TEXT NOT NULL,
    tool_name TEXT NOT NULL,
    key TEXT NOT NULL,
    value_json TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (workspace_id, tool_name, key)
);
CREATE INDEX IF NOT EXISTS idx_tool_kv_expires ON tool_kv(expires_at);

CREATE TABLE IF NOT EXISTS conversation_turns (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id TEXT NOT NULL,
    workflow TEXT NOT NULL,
    conversation_key TEXT NOT NULL,
    turn_index INTEGER NOT NULL,
    run_id TEXT NOT NULL,
    actor_id TEXT NOT NULL,
    input_json TEXT NOT NULL,
    output_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_conv_turns_scope
    ON conversation_turns(workspace_id, workflow, conversation_key, turn_index);

CREATE TABLE IF NOT EXISTS eval_runs (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    workflow TEXT NOT NULL,
    model_override TEXT,
    judge_model TEXT,
    passed INTEGER NOT NULL DEFAULT 0,
    failed INTEGER NOT NULL DEFAULT 0,
    total_cases INTEGER NOT NULL DEFAULT 0,
    total_tokens INTEGER NOT NULL DEFAULT 0,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_eval_runs_scope
    ON eval_runs(workspace_id, workflow, created_at DESC);

CREATE TABLE IF NOT EXISTS eval_case_results (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    eval_run_id TEXT NOT NULL,
    case_id TEXT NOT NULL,
    passed INTEGER NOT NULL DEFAULT 0,
    trace_id TEXT,
    diff_status TEXT NOT NULL,
    failures_json TEXT NOT NULL,
    assertions_json TEXT NOT NULL,
    intercepted_calls_json TEXT NOT NULL,
    judge_json TEXT,
    total_tokens INTEGER NOT NULL DEFAULT 0,
    duration_ms INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_eval_cases_run
    ON eval_case_results(eval_run_id, id ASC);

CREATE TABLE IF NOT EXISTS feedback (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    rating TEXT NOT NULL,
    correction TEXT,
    actor_json TEXT NOT NULL,
    source TEXT NOT NULL,
    created_at TEXT NOT NULL,
    resolved_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_feedback_ws_created
    ON feedback(workspace_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_feedback_run
    ON feedback(run_id);

CREATE TABLE IF NOT EXISTS gap_dismissals (
    workspace_id TEXT NOT NULL,
    group_key TEXT NOT NULL,
    dismissed_at TEXT NOT NULL,
    PRIMARY KEY (workspace_id, group_key)
);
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
    pub queued_runs: usize,
    pub waiting_approval_runs: usize,
    pub avg_latency_ms: u64,
    pub tokens: TokenUsage,
    pub daily: Vec<DailyStatsPoint>,
    pub by_model: Vec<RawModelStats>,
    pub by_workflow: Vec<WorkflowUsageStats>,
}

/// Embedded pure-Rust Turso persistence store for workspaces, workflow runs, steps, and approvals.
pub struct TursoStore {
    pub(super) _db: Database,
    pub(super) conn: Mutex<Connection>,
    pub(super) conversation_coordinator: Arc<ConversationCoordinator>,
    pub(super) l1_kv: std::sync::Mutex<tool_kv::L1KvCache>,
}

impl TursoStore {
    pub fn conversation_coordinator(&self) -> &Arc<ConversationCoordinator> {
        &self.conversation_coordinator
    }
    /// Opens or creates the local Turso database at `db_path`, initializes tables, and applies migrations.
    pub async fn open(db_path: &Path) -> Result<Self, String> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let path_str = db_path.to_string_lossy().to_string();
        let db = Builder::new_local(&path_str)
            .experimental_vacuum(true)
            .build()
            .await
            .map_err(|e| e.to_string())?;
        Self::init_from_db(db).await
    }

    pub async fn open_in_memory() -> Result<Self, String> {
        let db = Builder::new_local(":memory:")
            .experimental_vacuum(true)
            .build()
            .await
            .map_err(|e| e.to_string())?;
        Self::init_from_db(db).await
    }

    pub async fn execute_raw_sql_for_test(&self, sql: &str) -> Result<(), String> {
        let conn = self.conn.lock().await;
        conn.execute_batch(sql).await.map_err(|e| e.to_string())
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
        ensure_column(&conn, "runs", "actor_json", "TEXT").await?;
        ensure_column(&conn, "runs", "conversation_key", "TEXT").await?;
        ensure_column(&conn, "runs", "conversation_owner", "TEXT").await?;
        ensure_column(&conn, "run_steps", "cached_prompt_tokens", "INTEGER NOT NULL DEFAULT 0").await?;
        ensure_column(&conn, "run_steps", "reasoning_tokens", "INTEGER NOT NULL DEFAULT 0").await?;
        ensure_column(&conn, "run_steps", "usage_estimated", "INTEGER NOT NULL DEFAULT 0").await?;
        ensure_column(&conn, "run_steps", "reasoning_text", "TEXT").await?;
        ensure_column(&conn, "run_steps", "attempts", "INTEGER NOT NULL DEFAULT 1").await?;
        ensure_column(&conn, "run_steps", "parallel_group", "TEXT").await?;
        ensure_column(&conn, "run_steps", "citations_json", "TEXT").await?;
        ensure_column(&conn, "approvals", "edited_args_json", "TEXT").await?;
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_runs_parent ON runs(parent_trace_id) WHERE parent_trace_id IS NOT NULL;",
        )
        .await
        .map_err(|e| e.to_string())?;

        Ok(Self {
            _db: db,
            conn: Mutex::new(conn),
            conversation_coordinator: Arc::new(ConversationCoordinator::new()),
            l1_kv: std::sync::Mutex::new(tool_kv::L1KvCache::default()),
        })
    }
}
