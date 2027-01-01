mod a2a_jti;
mod approvals_and_stats;
pub mod autorun;
pub mod conversations;
pub mod evals_and_feedback;
pub mod evolution;
pub mod human_inputs;
pub mod journal;
pub mod knowledge_gaps;
pub mod retention;
mod rows;
mod runs_and_steps;
pub mod schedules;
pub mod tool_kv;
pub mod widgets;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use crate::store::db::{self, Builder, Connection, Database};

use crate::engine::conversation::ConversationCoordinator;
use crate::engine::events::RunStatus;
use crate::llm::TokenUsage;

pub use approvals_and_stats::{NotableRunEvent, NotableRunEventKind, OverviewSinceResponse};
pub use autorun::{AutorunTerminalOutcome, TriggerSkipEvent};
pub use conversations::ConversationTurnRecord;
pub use evals_and_feedback::{
    EvalCaseDiffStatus, EvalCaseResultRecord, EvalDiffSummary, EvalRunRecord, EvalRunWithCases,
    FeedbackRecord,
};
pub use evolution::{StoredCandidateRecord, StoredRevisionRecord};
pub use human_inputs::StoredHumanInputRow;
pub use journal::{ExpiredRunRecord, JournalEntryRecord};
pub use knowledge_gaps::{KnowledgeGapGroup, KnowledgeGapRunRef, KnowledgeGapSignals};
pub use retention::{prune_expired_attachments, DbStorageCounts, StorePruneResult};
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
    origin_kind TEXT NOT NULL DEFAULT 'manual',
    origin_json TEXT,
    actor_json TEXT,
    conversation_key TEXT,
    conversation_owner TEXT,
    is_catch_up INTEGER NOT NULL DEFAULT 0,
    executor_id TEXT,
    lease_expires_at TEXT,
    definition_hash TEXT,
    active_exec_ms INTEGER NOT NULL DEFAULT 0,
    recovery_events_json TEXT
);
CREATE INDEX IF NOT EXISTS idx_runs_session ON runs(session_id);
CREATE INDEX IF NOT EXISTS idx_runs_session_started ON runs(session_id, started_at DESC);
CREATE INDEX IF NOT EXISTS idx_runs_started ON runs(started_at DESC);
CREATE INDEX IF NOT EXISTS idx_runs_started_asc ON runs(started_at ASC);
CREATE INDEX IF NOT EXISTS idx_runs_ws ON runs(workspace_id);
CREATE INDEX IF NOT EXISTS idx_runs_ws_started ON runs(workspace_id, started_at DESC);
CREATE INDEX IF NOT EXISTS idx_runs_ws_started_asc ON runs(workspace_id, started_at ASC);
CREATE INDEX IF NOT EXISTS idx_runs_ws_wf_started ON runs(workspace_id, workflow_name, started_at DESC);
CREATE INDEX IF NOT EXISTS idx_runs_ws_wf_started_asc ON runs(workspace_id, workflow_name, started_at ASC);
CREATE INDEX IF NOT EXISTS idx_runs_wf_started_asc ON runs(workflow_name, started_at ASC);
CREATE INDEX IF NOT EXISTS idx_runs_status_started_asc ON runs(status, started_at ASC);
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
    citations_json TEXT,
    has_retrieval_empty INTEGER NOT NULL DEFAULT 0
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
    edited_args_json TEXT,
    call_position TEXT
);
CREATE INDEX IF NOT EXISTS idx_approvals_status ON approvals(status, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_approvals_trace ON approvals(trace_id, created_at ASC);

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

CREATE TABLE IF NOT EXISTS widget_cards (
    workspace_id TEXT NOT NULL,
    widget_id TEXT NOT NULL,
    spec_json TEXT NOT NULL,
    stale_after_ms INTEGER,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (workspace_id, widget_id)
);
CREATE INDEX IF NOT EXISTS idx_widget_cards_updated ON widget_cards(updated_at DESC);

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

CREATE TABLE IF NOT EXISTS conversation_summaries (
    workspace_id TEXT NOT NULL,
    workflow TEXT NOT NULL,
    conversation_key TEXT NOT NULL,
    summary_text TEXT NOT NULL,
    compacted_through_turn INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (workspace_id, workflow, conversation_key)
);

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

CREATE TABLE IF NOT EXISTS schedule_rule_state (
    workspace_id TEXT NOT NULL,
    workflow_name TEXT NOT NULL,
    rule_key TEXT NOT NULL,
    last_fire_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (workspace_id, workflow_name, rule_key)
);
CREATE INDEX IF NOT EXISTS idx_schedule_rule_state_ws_wf
    ON schedule_rule_state(workspace_id, workflow_name);

CREATE TABLE IF NOT EXISTS workflow_autorun_state (
    workspace_id TEXT NOT NULL,
    workflow_name TEXT NOT NULL,
    consecutive_failures INTEGER NOT NULL DEFAULT 0,
    suspended INTEGER NOT NULL DEFAULT 0,
    suspended_at TEXT,
    last_failure_trace_id TEXT,
    last_failure_error TEXT,
    last_failure_at TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (workspace_id, workflow_name)
);
CREATE INDEX IF NOT EXISTS idx_autorun_state_suspended
    ON workflow_autorun_state(workspace_id, suspended);

CREATE TABLE IF NOT EXISTS trigger_skip_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id TEXT NOT NULL,
    workflow_name TEXT NOT NULL,
    origin_kind TEXT NOT NULL,
    trigger_id TEXT,
    reason TEXT NOT NULL,
    detail TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_trigger_skip_ws_created
    ON trigger_skip_events(workspace_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_trigger_skip_ws_wf
    ON trigger_skip_events(workspace_id, workflow_name, created_at DESC);

CREATE TABLE IF NOT EXISTS human_inputs (
    request_id TEXT PRIMARY KEY,
    trace_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    workflow_name TEXT NOT NULL,
    step_id TEXT NOT NULL,
    call_position TEXT NOT NULL,
    form_schema_json TEXT NOT NULL,
    prompt TEXT,
    status TEXT NOT NULL,
    response_json TEXT,
    created_at TEXT NOT NULL,
    resolved_at TEXT,
    expires_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_human_inputs_status
    ON human_inputs(status, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_human_inputs_trace
    ON human_inputs(trace_id, created_at ASC);

CREATE TABLE IF NOT EXISTS run_journal (
    trace_id TEXT NOT NULL,
    position_key TEXT NOT NULL,
    kind TEXT NOT NULL,
    status TEXT NOT NULL,
    tool_name TEXT,
    side_effect INTEGER NOT NULL DEFAULT 0,
    child_trace_id TEXT,
    payload_json TEXT,
    active_ms INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (trace_id, position_key)
);
CREATE INDEX IF NOT EXISTS idx_run_journal_trace
    ON run_journal(trace_id);

CREATE TABLE IF NOT EXISTS a2a_processed_jtis (
    iss TEXT NOT NULL,
    jti TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    PRIMARY KEY (iss, jti)
);
CREATE INDEX IF NOT EXISTS idx_a2a_processed_jtis_expires
    ON a2a_processed_jtis(expires_at);

CREATE TABLE IF NOT EXISTS workspace_revisions (
    revision_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    target_workflow TEXT,
    kind TEXT NOT NULL,
    summary TEXT NOT NULL,
    source_trace_id TEXT,
    candidate_id TEXT,
    reverted_from_revision_id TEXT,
    changed_files_json TEXT NOT NULL,
    diffs_json TEXT NOT NULL,
    verification_json TEXT,
    verification_passed INTEGER NOT NULL DEFAULT 0,
    files_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_workspace_revisions_ws_created
    ON workspace_revisions(workspace_id, created_at DESC);

CREATE TABLE IF NOT EXISTS workspace_candidates (
    candidate_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    target_workflow TEXT NOT NULL,
    status TEXT NOT NULL,
    summary TEXT NOT NULL,
    source_trace_id TEXT,
    revert_of_revision_id TEXT,
    base_revision_id TEXT,
    base_files_json TEXT NOT NULL,
    base_hashes_json TEXT NOT NULL,
    approved_escalation_fingerprint TEXT,
    diffs_json TEXT NOT NULL,
    verification_json TEXT,
    is_snapshot_revert INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_workspace_candidates_ws_updated
    ON workspace_candidates(workspace_id, updated_at DESC);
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

const WRITE_CONN_CACHE_SIZE_KIB: i64 = -6_000;
const READ_POOL_SIZE: usize = 2;
const READ_CONN_CACHE_SIZE_KIB: i64 = -2_000;

/// Embedded pure-Rust Turso persistence store for workspaces, workflow runs, steps, and approvals.
pub struct TursoStore {
    pub(super) _db: Database,
    pub(super) conn: Mutex<Connection>,
    pub(super) read_conns: Vec<Mutex<Connection>>,
    pub(super) read_cursor: AtomicUsize,
    pub(super) conversation_coordinator: Arc<ConversationCoordinator>,
    pub(super) l1_kv: std::sync::Mutex<tool_kv::L1KvCache>,
    pub(super) evolution_lock: Mutex<()>,
}

impl TursoStore {
    pub fn conversation_coordinator(&self) -> &Arc<ConversationCoordinator> {
        &self.conversation_coordinator
    }

    pub(super) async fn read_conn(&self) -> tokio::sync::MutexGuard<'_, Connection> {
        if self.read_conns.is_empty() {
            return self.conn.lock().await;
        }
        let idx = self.read_cursor.fetch_add(1, Ordering::Relaxed) % self.read_conns.len();
        self.read_conns[idx].lock().await
    }

    /// Opens or creates the local Turso database at `db_path`, initializes tables, and applies migrations.
    pub async fn open(db_path: &Path) -> Result<Self, String> {
        Self::open_boxed(db_path).await
    }

    #[inline(never)]
    fn open_boxed(
        db_path: &Path,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Self, String>> + Send + '_>> {
        Box::pin(Self::open_inner(db_path))
    }

    async fn open_inner(db_path: &Path) -> Result<Self, String> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let path_str = db_path.to_string_lossy().to_string();
        let db = Builder::new_local(&path_str)
            .experimental_vacuum(true)
            .build()
            .await
            .map_err(|e| e.to_string())?;
        Self::init_from_db(db, true).await
    }

    pub async fn open_in_memory() -> Result<Self, String> {
        let db = Builder::new_local(":memory:")
            .experimental_vacuum(true)
            .build()
            .await
            .map_err(|e| e.to_string())?;
        Self::init_from_db(db, false).await
    }

    pub async fn execute_raw_sql_for_test(&self, sql: &str) -> Result<(), String> {
        let conn = self.conn.lock().await;
        conn.execute_batch(sql).await.map_err(|e| e.to_string())
    }

    async fn init_from_db(db: Database, enable_read_pool: bool) -> Result<Self, String> {
        let conn = db.connect().map_err(|e| e.to_string())?;
        let _ = conn.busy_timeout(std::time::Duration::from_secs(5));

        // Configure pragmas gracefully; schema creation below succeeds even if a pragma is a no-op.
        let _ = conn.pragma_update("journal_mode", "WAL").await;
        let _ = conn.pragma_update("synchronous", "NORMAL").await;
        let _ = conn.pragma_update("cache_size", WRITE_CONN_CACHE_SIZE_KIB).await;
        let _ = conn.pragma_update("temp_store", "MEMORY").await;

        conn.execute_batch(SCHEMA_SQL)
            .await
            .map_err(|e| e.to_string())?;

        // Idempotent migrations for databases created prior to cached/reasoning/estimated usage columns.
        ensure_column(&conn, "runs", "cached_prompt_tokens", "INTEGER NOT NULL DEFAULT 0").await?;
        ensure_column(&conn, "runs", "reasoning_tokens", "INTEGER NOT NULL DEFAULT 0").await?;
        ensure_column(&conn, "runs", "usage_estimated", "INTEGER NOT NULL DEFAULT 0").await?;
        ensure_column(&conn, "runs", "parent_trace_id", "TEXT").await?;
        let added_origin_kind =
            ensure_column(&conn, "runs", "origin_kind", "TEXT NOT NULL DEFAULT 'manual'").await?;
        ensure_column(&conn, "runs", "origin_json", "TEXT").await?;
        ensure_column(&conn, "runs", "actor_json", "TEXT").await?;
        ensure_column(&conn, "runs", "conversation_key", "TEXT").await?;
        ensure_column(&conn, "runs", "conversation_owner", "TEXT").await?;
        ensure_column(&conn, "runs", "is_catch_up", "INTEGER NOT NULL DEFAULT 0").await?;
        ensure_column(&conn, "runs", "executor_id", "TEXT").await?;
        ensure_column(&conn, "runs", "lease_expires_at", "TEXT").await?;
        ensure_column(&conn, "runs", "definition_hash", "TEXT").await?;
        ensure_column(&conn, "runs", "active_exec_ms", "INTEGER NOT NULL DEFAULT 0").await?;
        ensure_column(&conn, "runs", "recovery_events_json", "TEXT").await?;
        ensure_column(&conn, "run_steps", "cached_prompt_tokens", "INTEGER NOT NULL DEFAULT 0").await?;
        ensure_column(&conn, "run_steps", "reasoning_tokens", "INTEGER NOT NULL DEFAULT 0").await?;
        ensure_column(&conn, "run_steps", "usage_estimated", "INTEGER NOT NULL DEFAULT 0").await?;
        ensure_column(&conn, "run_steps", "reasoning_text", "TEXT").await?;
        ensure_column(&conn, "run_steps", "attempts", "INTEGER NOT NULL DEFAULT 1").await?;
        ensure_column(&conn, "run_steps", "parallel_group", "TEXT").await?;
        ensure_column(&conn, "run_steps", "citations_json", "TEXT").await?;
        let added_retrieval_empty = ensure_column(
            &conn,
            "run_steps",
            "has_retrieval_empty",
            "INTEGER NOT NULL DEFAULT 0",
        )
        .await?;
        ensure_column(&conn, "approvals", "edited_args_json", "TEXT").await?;
        ensure_column(&conn, "approvals", "call_position", "TEXT").await?;

        if added_origin_kind {
            conn.execute(
                &format!("UPDATE runs SET origin_kind = {}", rows::EFFECTIVE_ORIGIN_KIND_SQL),
                (),
            )
            .await
            .map_err(|e| e.to_string())?;
        }
        if added_retrieval_empty {
            let rows_to_backfill = rows::query_all(
                &conn,
                "SELECT id, step_type, tool_calls_json FROM run_steps WHERE step_type IN ('tool', 'llm') AND INSTR(tool_calls_json, '\"retrieval_empty\"') > 0",
                (),
                |r| Ok((rows::row_i64(r, 0)?, rows::row_str(r, 1)?, rows::row_str(r, 2)?)),
            )
            .await?;
            let matching_ids: Vec<i64> = rows_to_backfill
                .into_iter()
                .filter(|(_, st, tc)| knowledge_gaps::raw_step_has_meta_empty(st, tc))
                .map(|(id, _, _)| id)
                .collect();
            if !matching_ids.is_empty() {
                conn.execute("BEGIN", ()).await.map_err(|e| e.to_string())?;
                let res: Result<(), String> = async {
                    for id in matching_ids {
                        conn.execute(
                            "UPDATE run_steps SET has_retrieval_empty = 1 WHERE id = ?1",
                            db::params![id],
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
            }
        }

        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_runs_parent ON runs(parent_trace_id) WHERE parent_trace_id IS NOT NULL;
             CREATE INDEX IF NOT EXISTS idx_runs_ws_origin_started_asc ON runs(workspace_id, origin_kind, started_at ASC);
             CREATE INDEX IF NOT EXISTS idx_runs_origin_started_asc ON runs(origin_kind, started_at ASC);
             CREATE INDEX IF NOT EXISTS idx_run_steps_model_tokens ON run_steps(trace_id, model, prompt_tokens, completion_tokens, total_tokens, cached_prompt_tokens, reasoning_tokens, usage_estimated) WHERE model IS NOT NULL;
             CREATE INDEX IF NOT EXISTS idx_run_steps_retrieval_empty ON run_steps(trace_id) WHERE has_retrieval_empty = 1;
             CREATE INDEX IF NOT EXISTS idx_runs_active_lease ON runs(lease_expires_at) WHERE status IN ('queued', 'running', 'waiting_approval', 'waiting_input');
             DROP INDEX IF EXISTS idx_run_steps_has_error;
             CREATE INDEX IF NOT EXISTS idx_run_steps_error_cov ON run_steps(trace_id, step_index, id, error) WHERE error IS NOT NULL;",
        )
        .await
        .map_err(|e| e.to_string())?;

        let mut read_conns = Vec::new();
        if enable_read_pool {
            for _ in 0..READ_POOL_SIZE {
                let rconn = db.connect().map_err(|e| e.to_string())?;
                let _ = rconn.busy_timeout(std::time::Duration::from_secs(5));
                let _ = rconn.pragma_update("cache_size", READ_CONN_CACHE_SIZE_KIB).await;
                let _ = rconn.pragma_update("temp_store", "MEMORY").await;
                read_conns.push(Mutex::new(rconn));
            }
        }

        Ok(Self {
            _db: db,
            conn: Mutex::new(conn),
            read_conns,
            read_cursor: AtomicUsize::new(0),
            conversation_coordinator: Arc::new(ConversationCoordinator::new()),
            l1_kv: std::sync::Mutex::new(tool_kv::L1KvCache::default()),
            evolution_lock: Mutex::new(()),
        })
    }
}
