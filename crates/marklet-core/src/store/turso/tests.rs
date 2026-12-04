use crate::engine::events::{RunOrigin, RunRecord, RunStatus, StepExecutionRecord};
use crate::llm::TokenUsage;

use super::sqlite_shim::Connection;
use super::{TursoStore, WorkspaceRecord};

#[tokio::test]
async fn migrates_legacy_db_and_preserves_granular_usage() {
    let dir = tempfile::TempDir::new().unwrap();
    let db_path = dir.path().join("legacy.db");
    {
        let conn = Connection::open_local(&db_path).await.unwrap();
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
        actor: crate::config::actors::Actor::local(),
        parent_trace_id: Some("trc_legacy".to_string()),
        conversation_key: None,
        conversation_owner: None,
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
        citations: Vec::new(),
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

    // Verify out-of-order ?N parameter slots (?2 before ?1) work identically on sqlx::sqlite
    store
        .update_run_status("trc_granular", RunStatus::Completed)
        .await
        .unwrap();
    let updated = store.get_run_detail("trc_granular").await.unwrap().unwrap();
    assert_eq!(updated.run.status, RunStatus::Completed);
}
