use crate::store::db::{self, Builder};

use crate::engine::events::{RunOrigin, RunRecord, RunStatus, StepExecutionRecord};
use crate::llm::TokenUsage;

use super::{TursoStore, WorkspaceRecord};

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
        recovery_events: Vec::new(),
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

    // Verify out-of-order ?N parameter slots (?2 before ?1) work identically on turso
    store
        .update_run_status("trc_granular", RunStatus::Completed)
        .await
        .unwrap();
    let updated = store.get_run_detail("trc_granular").await.unwrap().unwrap();
    assert_eq!(updated.run.status, RunStatus::Completed);
}

#[tokio::test]
async fn tiered_retention_pruning_and_vacuum_preserve_valuable_runs() {
    use crate::config::actors::Actor;
    use crate::config::preferences::RetentionPolicyConfig;

    let dir = tempfile::TempDir::new().unwrap();
    let db_path = dir.path().join("retention.db");
    let store = TursoStore::open(&db_path).await.unwrap();

    store
        .upsert_workspace(&WorkspaceRecord {
            id: "ws1".to_string(),
            name: "WS 1".to_string(),
            path: dir.path().to_string_lossy().to_string(),
            created_at: "2026-12-01T00:00:00Z".to_string(),
        })
        .await
        .unwrap();

    let now = chrono::Utc::now();

    let insert_run_with_step = |trace_id: &str,
                                wf: &str,
                                source: &str,
                                origin_kind: &str,
                                parent: Option<&str>,
                                status: RunStatus,
                                total_tokens: u64,
                                age: chrono::Duration| {
        let started_at = (now - age).to_rfc3339();
        let finished_at = if matches!(
            status,
            RunStatus::Completed | RunStatus::Failed | RunStatus::Cancelled
        ) {
            Some((now - age + chrono::Duration::seconds(1)).to_rfc3339())
        } else {
            None
        };
        let run = RunRecord {
            trace_id: trace_id.to_string(),
            session_id: format!("sess_{}", parent.unwrap_or(trace_id)),
            workspace_id: "ws1".to_string(),
            workspace_name: "WS 1".to_string(),
            workflow_name: wf.to_string(),
            source: source.to_string(),
            origin: RunOrigin {
                kind: origin_kind.to_string(),
                trigger_id: Some(wf.to_string()),
                catch_up: false,
            },
            actor: Actor::local(),
            parent_trace_id: parent.map(str::to_string),
            conversation_key: None,
            conversation_owner: None,
            status,
            input_json: serde_json::json!({ "id": trace_id }),
            final_output: Some("ok".to_string()),
            error: if status == RunStatus::Failed {
                Some("boom".to_string())
            } else {
                None
            },
            total_tokens: TokenUsage {
                prompt_tokens: total_tokens,
                completion_tokens: 0,
                total_tokens,
                ..Default::default()
            },
            latency_ms: 10,
            started_at: started_at.clone(),
            finished_at: finished_at.clone(),
            recovery_events: Vec::new(),
        };
        let step = StepExecutionRecord {
            id: 0,
            trace_id: trace_id.to_string(),
            step_index: 0,
            step_id: "step_1".to_string(),
            step_type: "end".to_string(),
            status,
            model: None,
            input_summary: "in".to_string(),
            output_text: "out".to_string(),
            output_json: None,
            tool_calls: Vec::new(),
            citations: Vec::new(),
            branch_decision: None,
            token_usage: TokenUsage::default(),
            reasoning_text: None,
            attempts: 1,
            latency_ms: 5,
            error: None,
            started_at,
            finished_at,
            parallel_group: None,
        };
        (run, step)
    };

    // 5 empty completed 0-token scheduled patrols on wf_patrol spanning >2h (36h, 30h, 3h) and <=2h (1h, 0h)
    for (idx, hours_ago) in [36, 30, 3, 1, 0].into_iter().enumerate() {
        let tid = format!("trc_ep_{}", idx + 1);
        let (run, mut step) = insert_run_with_step(
            &tid,
            "wf_patrol",
            "schedule",
            "schedule",
            None,
            RunStatus::Completed,
            0,
            chrono::Duration::hours(hours_ago),
        );
        store.insert_run(&run).await.unwrap();
        step.id = store.insert_step(&step).await.unwrap();
        store.finish_step(&step).await.unwrap();
        store.finish_run(&run).await.unwrap();
    }

    // Scheduled runs (30h old, i.e. >24h and <30d) that must NOT be treated as empty patrols:
    // failed run, >0-token run, and parent run with workflow_call child
    for (tid, status, tokens, parent) in [
        ("trc_sched_failed", RunStatus::Failed, 0u64, None),
        ("trc_sched_tokens", RunStatus::Completed, 42u64, None),
        ("trc_sched_parent", RunStatus::Completed, 0u64, None),
        (
            "trc_sched_child",
            RunStatus::Completed,
            0u64,
            Some("trc_sched_parent"),
        ),
    ] {
        let origin_kind = if parent.is_some() {
            "workflow_call"
        } else {
            "schedule"
        };
        let source = if parent.is_some() {
            "subworkflow:wf_patrol"
        } else {
            "schedule"
        };
        let (run, mut step) = insert_run_with_step(
            tid,
            "wf_patrol",
            source,
            origin_kind,
            parent,
            status,
            tokens,
            chrono::Duration::hours(30),
        );
        store.insert_run(&run).await.unwrap();
        step.id = store.insert_step(&step).await.unwrap();
        store.finish_step(&step).await.unwrap();
        store.finish_run(&run).await.unwrap();
    }

    // Old (45d) run trees & active run:
    // - trc_old_drop + child -> should be deleted (>30d)
    // - trc_old_down_fb + child (unresolved down feedback on child) -> entire tree preserved
    // - trc_old_active (waiting_approval) -> preserved
    for (tid, parent, status) in [
        ("trc_old_drop", None, RunStatus::Completed),
        ("trc_old_drop_child", Some("trc_old_drop"), RunStatus::Completed),
        ("trc_old_down_fb", None, RunStatus::Completed),
        (
            "trc_old_down_child",
            Some("trc_old_down_fb"),
            RunStatus::Completed,
        ),
        ("trc_old_active", None, RunStatus::WaitingApproval),
    ] {
        let origin_kind = if parent.is_some() {
            "workflow_call"
        } else {
            "manual"
        };
        let (run, mut step) = insert_run_with_step(
            tid,
            "wf_manual",
            "studio",
            origin_kind,
            parent,
            status,
            15,
            chrono::Duration::days(45),
        );
        store.insert_run(&run).await.unwrap();
        step.id = store.insert_step(&step).await.unwrap();
        if matches!(status, RunStatus::Completed) {
            store.finish_step(&step).await.unwrap();
            store.finish_run(&run).await.unwrap();
        }
    }

    store
        .insert_feedback(
            "ws1",
            "trc_old_down_child",
            "down",
            Some("needs correction"),
            &Actor::local(),
            "studio",
        )
        .await
        .unwrap();

    store
        .record_test_token_usage(
            "ws1",
            "wf_budget_only",
            500,
            &(now - chrono::Duration::days(45)).to_rfc3339(),
        )
        .await
        .unwrap();
    store
        .record_test_token_usage(
            "ws1",
            "wf_budget_only",
            120,
            &(now - chrono::Duration::days(1)).to_rfc3339(),
        )
        .await
        .unwrap();

    let before_counts = store.storage_counts().await.unwrap();
    assert_eq!(before_counts.runs_count, 14);
    assert_eq!(before_counts.empty_patrol_runs_count, 5);
    assert_eq!(before_counts.steps_count, 14);

    let prune_res = store
        .prune_history(&RetentionPolicyConfig::default())
        .await
        .unwrap();
    assert_eq!(prune_res.deleted_runs, 5);
    assert_eq!(prune_res.deleted_steps, 5);

    let after_counts = store.storage_counts().await.unwrap();
    assert_eq!(after_counts.runs_count, 9);
    assert_eq!(after_counts.empty_patrol_runs_count, 2);
    assert_eq!(after_counts.steps_count, 9);

    for removed in [
        "trc_ep_1",
        "trc_ep_2",
        "trc_ep_3",
        "trc_old_drop",
        "trc_old_drop_child",
    ] {
        assert!(
            store.get_run_detail(removed).await.unwrap().is_none(),
            "{removed} should be pruned"
        );
    }
    for kept in [
        "trc_ep_4",
        "trc_ep_5",
        "trc_sched_failed",
        "trc_sched_tokens",
        "trc_sched_parent",
        "trc_sched_child",
        "trc_old_down_fb",
        "trc_old_down_child",
        "trc_old_active",
    ] {
        assert!(
            store.get_run_detail(kept).await.unwrap().is_some(),
            "{kept} should be preserved"
        );
    }

    let remaining_test_tokens = store
        .workflow_tokens_since("ws1", "wf_budget_only", "2020-01-01T00:00:00Z", None)
        .await
        .unwrap();
    assert_eq!(remaining_test_tokens, 120);

    store.compact_database().await.unwrap();
    let post_vacuum_counts = store.storage_counts().await.unwrap();
    assert_eq!(post_vacuum_counts.runs_count, 9);
}

#[tokio::test]
async fn tool_kv_two_tier_scopes_nx_256kib_eviction_and_prune() {
    use super::tool_kv::{KvScope, KvSetOptions};
    use crate::config::preferences::RetentionPolicyConfig;
    use serde_json::json;

    let dir = tempfile::TempDir::new().unwrap();
    let db_path = dir.path().join("kv_state.db");
    let store = TursoStore::open(&db_path).await.unwrap();
    let ws_a = dir.path().join("ws_a");
    let ws_b = dir.path().join("ws_b");
    std::fs::create_dir_all(&ws_a).unwrap();
    std::fs::create_dir_all(&ws_b).unwrap();
    let now = "2026-06-01T00:00:00Z".to_string();
    store
        .upsert_workspace(&WorkspaceRecord {
            id: "ws_kv_a".to_string(),
            name: "WS A".to_string(),
            path: ws_a.to_string_lossy().to_string(),
            created_at: now.clone(),
        })
        .await
        .unwrap();
    store
        .upsert_workspace(&WorkspaceRecord {
            id: "ws_kv_b".to_string(),
            name: "WS B".to_string(),
            path: ws_b.to_string_lossy().to_string(),
            created_at: now,
        })
        .await
        .unwrap();

    // 1. memory_only stays in L1 and skips L2 persistence
    let set_mem = store
        .kv_set_scoped(
            "ws_kv_a",
            "tool_alpha",
            "ephemeral",
            &json!({"fast": true}),
            KvSetOptions {
                ttl_ms: 10_000,
                scope: KvScope::Tool,
                nx: false,
                memory_only: true,
            },
        )
        .await
        .unwrap();
    assert!(set_mem);
    assert_eq!(
        store
            .kv_get_scoped("ws_kv_a", "tool_alpha", KvScope::Tool, "ephemeral")
            .await
            .unwrap(),
        Some(json!({"fast": true}))
    );
    {
        let conn = store.conn.lock().await;
        let mut rows = conn.query("SELECT COUNT(*) FROM tool_kv", ()).await.unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<i64>(0).unwrap(), 0);
    }

    // 2. Write-through L2 persists across a fresh store (L1 backfill on miss)
    assert!(store
        .kv_set_scoped(
            "ws_kv_a",
            "tool_alpha",
            "persisted",
            &json!(42),
            KvSetOptions {
                ttl_ms: 60_000,
                scope: KvScope::Tool,
                nx: true,
                memory_only: false,
            },
        )
        .await
        .unwrap());
    let store2 = TursoStore::open(&db_path).await.unwrap();
    assert_eq!(
        store2
            .kv_get_scoped("ws_kv_a", "tool_alpha", KvScope::Tool, "persisted")
            .await
            .unwrap(),
        Some(json!(42))
    );

    // 3. nx semantics + fast TTL expiry
    assert!(store
        .kv_set_scoped(
            "ws_kv_a",
            "tool_alpha",
            "lock_key",
            &json!("holder_1"),
            KvSetOptions {
                ttl_ms: 60,
                scope: KvScope::Tool,
                nx: true,
                memory_only: false,
            },
        )
        .await
        .unwrap());
    assert!(!store
        .kv_set_scoped(
            "ws_kv_a",
            "tool_alpha",
            "lock_key",
            &json!("holder_2"),
            KvSetOptions {
                ttl_ms: 60_000,
                scope: KvScope::Tool,
                nx: true,
                memory_only: false,
            },
        )
        .await
        .unwrap());
    tokio::time::sleep(std::time::Duration::from_millis(85)).await;
    assert_eq!(
        store
            .kv_get_scoped("ws_kv_a", "tool_alpha", KvScope::Tool, "lock_key")
            .await
            .unwrap(),
        None
    );
    assert!(store
        .kv_set_scoped(
            "ws_kv_a",
            "tool_alpha",
            "lock_key",
            &json!("holder_2"),
            KvSetOptions {
                ttl_ms: 60_000,
                scope: KvScope::Tool,
                nx: true,
                memory_only: false,
            },
        )
        .await
        .unwrap());

    // 4. Scope isolation: tool vs workspace, plus workspace A vs workspace B
    assert!(store
        .kv_set_scoped(
            "ws_kv_a",
            "tool_alpha",
            "shared",
            &json!("from_alpha"),
            KvSetOptions {
                ttl_ms: 60_000,
                scope: KvScope::Workspace,
                nx: false,
                memory_only: false,
            },
        )
        .await
        .unwrap());
    assert_eq!(
        store
            .kv_get_scoped("ws_kv_a", "tool_beta", KvScope::Workspace, "shared")
            .await
            .unwrap(),
        Some(json!("from_alpha"))
    );
    assert_eq!(
        store
            .kv_get_scoped("ws_kv_a", "tool_beta", KvScope::Tool, "shared")
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .kv_get_scoped("ws_kv_b", "tool_alpha", KvScope::Workspace, "shared")
            .await
            .unwrap(),
        None
    );

    // 5. 256 KiB payload support vs rejection above 256 KiB
    let big_ok = "x".repeat(250_000);
    assert!(store
        .kv_set_scoped(
            "ws_kv_a",
            "tool_alpha",
            "big_ok",
            &json!(big_ok),
            KvSetOptions {
                ttl_ms: 60_000,
                scope: KvScope::Tool,
                nx: false,
                memory_only: false,
            },
        )
        .await
        .unwrap());
    let too_big = "y".repeat(270_000);
    let err_big = store
        .kv_set_scoped(
            "ws_kv_a",
            "tool_alpha",
            "too_big",
            &json!(too_big),
            KvSetOptions {
                ttl_ms: 60_000,
                scope: KvScope::Tool,
                nx: false,
                memory_only: false,
            },
        )
        .await
        .unwrap_err();
    assert!(err_big.contains("kv_value_too_large"), "{err_big}");

    // 6. Auto-eviction above 2,000 keys per scope (evicts earliest-expiring first, never errors)
    for i in 0..2_005usize {
        let ttl = if i < 10 { 5_000 } else { 600_000 };
        store
            .kv_set_scoped(
                "ws_kv_b",
                "tool_evict",
                &format!("k_{i:04}"),
                &json!(i),
                KvSetOptions {
                    ttl_ms: ttl,
                    scope: KvScope::Tool,
                    nx: false,
                    memory_only: false,
                },
            )
            .await
            .unwrap();
    }
    assert_eq!(
        store
            .kv_get_scoped("ws_kv_b", "tool_evict", KvScope::Tool, "k_0000")
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .kv_get_scoped("ws_kv_b", "tool_evict", KvScope::Tool, "k_2004")
            .await
            .unwrap(),
        Some(json!(2004))
    );
    {
        let conn = store.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT COUNT(*) FROM tool_kv WHERE workspace_id = 'ws_kv_b' AND tool_name = 'tool_evict'",
                (),
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<i64>(0).unwrap(), 2_000);
    }

    // 7. prune_history sweeps expired tool_kv rows
    assert!(store
        .kv_set_scoped(
            "ws_kv_a",
            "tool_sweep",
            "will_expire",
            &json!("bye"),
            KvSetOptions {
                ttl_ms: 40,
                scope: KvScope::Tool,
                nx: false,
                memory_only: false,
            },
        )
        .await
        .unwrap());
    tokio::time::sleep(std::time::Duration::from_millis(70)).await;
    store
        .prune_history(&RetentionPolicyConfig::default())
        .await
        .unwrap();
    {
        let conn = store.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT COUNT(*) FROM tool_kv WHERE workspace_id = 'ws_kv_a' AND tool_name = 'tool_sweep'",
                (),
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<i64>(0).unwrap(), 0);
    }
}

#[tokio::test]
async fn migrates_origin_kind_and_retrieval_empty_backfill_and_wal_reader_pool() {
    use std::sync::Arc;

    let dir = tempfile::TempDir::new().unwrap();
    let db_path = dir.path().join("p1_backfill.db");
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
                parent_trace_id TEXT,
                status TEXT NOT NULL,
                input_json TEXT NOT NULL,
                final_output TEXT,
                error TEXT,
                prompt_tokens INTEGER NOT NULL DEFAULT 0,
                completion_tokens INTEGER NOT NULL DEFAULT 0,
                total_tokens INTEGER NOT NULL DEFAULT 0,
                latency_ms INTEGER NOT NULL DEFAULT 0,
                started_at TEXT NOT NULL,
                finished_at TEXT,
                origin_json TEXT,
                actor_json TEXT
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
            ",
        )
        .await
        .unwrap();

        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO runs (trace_id, session_id, workspace_id, workspace_name, workflow_name, source, status, input_json, started_at, origin_json)
             VALUES
               ('trc_sched', 'sess_s', 'ws1', 'WS 1', 'wf', 'schedule', 'completed', '{}', ?1, NULL),
               ('trc_dbg', 'sess_d', 'ws1', 'WS 1', 'wf', 'studio', 'completed', '{\"question\":\"dbg q\"}', ?1, '{\"kind\":\"debug\"}'),
               ('trc_eval', 'sess_e', 'ws1', 'WS 1', 'wf', 'eval', 'completed', '{\"question\":\"eval q\"}', ?1, NULL),
               ('trc_manual', 'sess_m', 'ws1', 'WS 1', 'wf', 'studio', 'completed', '{\"question\":\"real gap q\"}', ?1, NULL)",
            db::params![now.as_str()],
        )
        .await
        .unwrap();

        let empty_tc = serde_json::json!([{
            "call_id": "c1",
            "tool_name": "kb_search",
            "arguments": {},
            "output_summary": "[]",
            "status": "completed",
            "latency_ms": 5,
            "retrieval_empty": true
        }])
        .to_string();
        let mixed_tc = serde_json::json!([
            {
                "call_id": "c2",
                "tool_name": "kb_search",
                "arguments": {},
                "output_summary": "[]",
                "status": "completed",
                "latency_ms": 5,
                "retrieval_empty": true
            },
            {
                "call_id": "c3",
                "tool_name": "kb_search",
                "arguments": {},
                "output_summary": "[hit]",
                "status": "completed",
                "latency_ms": 5,
                "retrieval_empty": false
            }
        ])
        .to_string();
        conn.execute(
            "INSERT INTO run_steps (trace_id, step_index, step_id, step_type, status, input_summary, output_text, tool_calls_json, started_at)
             VALUES
               ('trc_manual', 0, 's_empty', 'tool', 'completed', 'q', '[]', ?1, ?3),
               ('trc_dbg', 0, 's_dbg_empty', 'tool', 'completed', 'q', '[]', ?1, ?3),
               ('trc_sched', 0, 's_mixed', 'llm', 'completed', 'q', 'ok', ?2, ?3)",
            db::params![empty_tc, mixed_tc, now.as_str()],
        )
        .await
        .unwrap();
    }

    let store = Arc::new(TursoStore::open(&db_path).await.unwrap());
    assert_eq!(store.read_conns.len(), 2);

    // Verify backfilled origin_kind & has_retrieval_empty
    {
        let conn = store.read_conn().await;
        let mut rows = conn
            .query("SELECT trace_id, origin_kind FROM runs ORDER BY trace_id ASC", ())
            .await
            .unwrap();
        let mut got = Vec::new();
        while let Some(row) = rows.next().await.unwrap() {
            got.push((row.get::<String>(0).unwrap(), row.get::<String>(1).unwrap()));
        }
        assert_eq!(
            got,
            vec![
                ("trc_dbg".into(), "debug".into()),
                ("trc_eval".into(), "eval".into()),
                ("trc_manual".into(), "manual".into()),
                ("trc_sched".into(), "schedule".into()),
            ]
        );

        let mut step_rows = conn
            .query(
                "SELECT step_id, has_retrieval_empty FROM run_steps ORDER BY step_id ASC",
                (),
            )
            .await
            .unwrap();
        let mut step_flags = Vec::new();
        while let Some(row) = step_rows.next().await.unwrap() {
            step_flags.push((row.get::<String>(0).unwrap(), row.get::<i64>(1).unwrap()));
        }
        assert_eq!(
            step_flags,
            vec![
                ("s_dbg_empty".into(), 1),
                ("s_empty".into(), 1),
                ("s_mixed".into(), 0),
            ]
        );
    }

    let (gaps, down_count) = store.aggregate_knowledge_gaps("ws1", 30).await.unwrap();
    assert_eq!(down_count, 0);
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0].sample_question, "real gap q");

    // Verify concurrent WAL readers + writer + compact_database
    let mut handles = Vec::new();
    for i in 0..8usize {
        let st = Arc::clone(&store);
        handles.push(tokio::spawn(async move {
            let filter = super::RunListFilter {
                workspace_id: Some("ws1"),
                limit: 50,
                ..Default::default()
            };
            let (runs, has_more, sessions) = st
                .list_runs_and_sessions_page_with_filter(&filter)
                .await
                .unwrap();
            assert!(!has_more);
            assert!(!runs.is_empty());
            assert!(!sessions.is_empty());
            let _ = st.aggregate_stats(Some("ws1"), None).await.unwrap();
            let _ = st.aggregate_knowledge_gaps("ws1", 30).await.unwrap();
            let _ = st.count_pending_approvals().await.unwrap();
            let _ = st.has_inflight_run("ws1", "wf").await.unwrap();
            i
        }));
    }
    let write_store = Arc::clone(&store);
    let writer = tokio::spawn(async move {
        let rec = RunRecord {
            trace_id: "trc_wal_new".into(),
            session_id: "sess_wal".into(),
            workspace_id: "ws1".into(),
            workspace_name: "WS 1".into(),
            workflow_name: "wf".into(),
            source: "studio".into(),
            origin: RunOrigin::from_source("studio"),
            actor: crate::config::actors::Actor::local(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Completed,
            input_json: serde_json::json!({"question": "wal q"}),
            final_output: Some("ok".into()),
            error: None,
            total_tokens: TokenUsage::default(),
            latency_ms: 1,
            started_at: chrono::Utc::now().to_rfc3339(),
            finished_at: Some(chrono::Utc::now().to_rfc3339()),
            recovery_events: Vec::new(),
        };
        write_store.insert_run(&rec).await.unwrap();
    });
    writer.await.unwrap();
    for h in handles {
        h.await.unwrap();
    }
    assert!(store.get_run_detail("trc_wal_new").await.unwrap().is_some());
    store.compact_database().await.unwrap();
}

#[tokio::test]
async fn finish_step_incremental_token_rollup_and_estimated_transitions() {
    let dir = tempfile::TempDir::new().unwrap();
    let store = TursoStore::open(&dir.path().join("state.db")).await.unwrap();
    let started_at = chrono::Utc::now().to_rfc3339();
    let run = RunRecord {
        trace_id: "trc_inc_rollup".into(),
        session_id: "sess_inc_rollup".into(),
        workspace_id: "ws1".into(),
        workspace_name: "WS 1".into(),
        workflow_name: "wf_inc".into(),
        source: "studio".into(),
        origin: RunOrigin::from_source("studio"),
        actor: crate::config::actors::Actor::local(),
        parent_trace_id: None,
        conversation_key: None,
        conversation_owner: None,
        status: RunStatus::Running,
        input_json: serde_json::json!({}),
        final_output: None,
        error: None,
        total_tokens: TokenUsage::default(),
        latency_ms: 0,
        started_at: started_at.clone(),
        finished_at: None,
        recovery_events: Vec::new(),
    };
    store.insert_run(&run).await.unwrap();

    let mut step1 = StepExecutionRecord {
        id: 0,
        trace_id: "trc_inc_rollup".into(),
        step_index: 0,
        step_id: "tool_step".into(),
        step_type: "tool".into(),
        status: RunStatus::Running,
        model: None,
        input_summary: "call".into(),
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
        started_at: started_at.clone(),
        finished_at: None,
        parallel_group: None,
    };
    step1.id = store.insert_step(&step1).await.unwrap();
    step1.status = RunStatus::Completed;
    step1.output_text = "ok".into();
    step1.finished_at = Some(chrono::Utc::now().to_rfc3339());
    store.finish_step(&step1).await.unwrap();

    let d0 = store.get_run_detail("trc_inc_rollup").await.unwrap().unwrap();
    assert_eq!(d0.run.total_tokens.prompt_tokens, 0);
    assert_eq!(d0.run.total_tokens.completion_tokens, 0);
    assert_eq!(d0.run.total_tokens.total_tokens, 0);
    assert_eq!(d0.run.total_tokens.cached_prompt_tokens, 0);
    assert_eq!(d0.run.total_tokens.reasoning_tokens, 0);
    assert!(!d0.run.total_tokens.estimated);

    let mut step2 = StepExecutionRecord {
        id: 0,
        trace_id: "trc_inc_rollup".into(),
        step_index: 1,
        step_id: "llm_a".into(),
        step_type: "llm".into(),
        status: RunStatus::Running,
        model: Some("gpt-test".into()),
        input_summary: "p1".into(),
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
        started_at: started_at.clone(),
        finished_at: None,
        parallel_group: None,
    };
    step2.id = store.insert_step(&step2).await.unwrap();
    step2.status = RunStatus::Completed;
    step2.token_usage = TokenUsage {
        prompt_tokens: 100,
        completion_tokens: 40,
        total_tokens: 140,
        cached_prompt_tokens: 50,
        reasoning_tokens: 10,
        estimated: true,
    };
    store.finish_step(&step2).await.unwrap();

    let mut step3 = step2.clone();
    step3.id = 0;
    step3.step_index = 2;
    step3.step_id = "llm_b".into();
    step3.token_usage = TokenUsage::default();
    step3.status = RunStatus::Running;
    step3.id = store.insert_step(&step3).await.unwrap();
    step3.status = RunStatus::Completed;
    step3.token_usage = TokenUsage {
        prompt_tokens: 20,
        completion_tokens: 15,
        total_tokens: 35,
        cached_prompt_tokens: 5,
        reasoning_tokens: 3,
        estimated: false,
    };
    store.finish_step(&step3).await.unwrap();

    let d1 = store.get_run_detail("trc_inc_rollup").await.unwrap().unwrap();
    assert_eq!(d1.run.total_tokens.prompt_tokens, 120);
    assert_eq!(d1.run.total_tokens.completion_tokens, 55);
    assert_eq!(d1.run.total_tokens.total_tokens, 175);
    assert_eq!(d1.run.total_tokens.cached_prompt_tokens, 55);
    assert_eq!(d1.run.total_tokens.reasoning_tokens, 13);
    assert!(d1.run.total_tokens.estimated);

    // Re-finish step2 with adjusted counts AND estimated: true -> false (triggers exact recompute).
    step2.token_usage = TokenUsage {
        prompt_tokens: 90,
        completion_tokens: 45,
        total_tokens: 135,
        cached_prompt_tokens: 30,
        reasoning_tokens: 5,
        estimated: false,
    };
    store.finish_step(&step2).await.unwrap();

    let d2 = store.get_run_detail("trc_inc_rollup").await.unwrap().unwrap();
    assert_eq!(d2.run.total_tokens.prompt_tokens, 110);
    assert_eq!(d2.run.total_tokens.completion_tokens, 60);
    assert_eq!(d2.run.total_tokens.total_tokens, 170);
    assert_eq!(d2.run.total_tokens.cached_prompt_tokens, 35);
    assert_eq!(d2.run.total_tokens.reasoning_tokens, 8);
    assert!(!d2.run.total_tokens.estimated);
}

#[tokio::test]
async fn global_runs_filter_indexes_used_by_turso_planner() {
    let dir = tempfile::TempDir::new().unwrap();
    let store = TursoStore::open(&dir.path().join("global_idx.db"))
        .await
        .unwrap();

    let mk = |trace_id: &str,
              wf: &str,
              source: &str,
              kind: &str,
              status: RunStatus,
              tokens: u64,
              started_at: &str| RunRecord {
        trace_id: trace_id.into(),
        session_id: format!("sess_{trace_id}"),
        workspace_id: "ws1".into(),
        workspace_name: "WS 1".into(),
        workflow_name: wf.into(),
        source: source.into(),
        origin: RunOrigin {
            kind: kind.into(),
            ..Default::default()
        },
        actor: crate::config::actors::Actor::local(),
        parent_trace_id: None,
        conversation_key: None,
        conversation_owner: None,
        status,
        input_json: serde_json::json!({}),
        final_output: Some("ok".into()),
        error: None,
        total_tokens: TokenUsage {
            total_tokens: tokens,
            ..Default::default()
        },
        latency_ms: 10,
        started_at: started_at.into(),
        finished_at: Some(started_at.into()),
        recovery_events: Vec::new(),
    };

    for r in [
        mk(
            "trc_sched_empty",
            "wf_patrol",
            "schedule",
            "schedule",
            RunStatus::Completed,
            0,
            "2026-12-08T01:00:00Z",
        ),
        mk(
            "trc_manual",
            "wf_other",
            "studio",
            "manual",
            RunStatus::Completed,
            42,
            "2026-12-08T02:00:00Z",
        ),
        mk(
            "trc_debug",
            "wf_other",
            "studio",
            "debug",
            RunStatus::Completed,
            10,
            "2026-12-08T03:00:00Z",
        ),
        mk(
            "trc_api",
            "wf_target",
            "http",
            "api",
            RunStatus::Failed,
            0,
            "2026-12-08T04:00:00Z",
        ),
        mk(
            "trc_cli",
            "wf_target",
            "cli",
            "cli",
            RunStatus::Completed,
            25,
            "2026-12-08T05:00:00Z",
        ),
    ] {
        store.insert_run(&r).await.unwrap();
    }

    {
        let conn = store.read_conn().await;
        for (label, sql, expected_idx) in [
            (
                "origin_eq_manual_hide_empty",
                "EXPLAIN QUERY PLAN SELECT trace_id FROM runs WHERE (total_tokens > 0 OR status != 'completed' OR EXISTS (SELECT 1 FROM runs c WHERE c.parent_trace_id IS NOT NULL AND c.parent_trace_id = runs.trace_id) OR EXISTS (SELECT 1 FROM feedback f WHERE f.run_id = runs.trace_id) OR trace_id = 'trc_cli') AND parent_trace_id IS NULL AND origin_kind = 'manual' ORDER BY started_at DESC, rowid DESC LIMIT 201",
                "idx_runs_origin_started_asc",
            ),
            (
                "workflow_global",
                "EXPLAIN QUERY PLAN SELECT trace_id FROM runs WHERE workflow_name = 'wf_target' AND parent_trace_id IS NULL AND origin_kind NOT IN ('debug', 'eval') ORDER BY started_at DESC, rowid DESC LIMIT 201",
                "idx_runs_wf_started_asc",
            ),
            (
                "status_global",
                "EXPLAIN QUERY PLAN SELECT trace_id FROM runs WHERE status = 'failed' AND parent_trace_id IS NULL AND origin_kind NOT IN ('debug', 'eval') ORDER BY started_at DESC, rowid DESC LIMIT 201",
                "idx_runs_status_started_asc",
            ),
        ] {
            let mut rows = conn.query(sql, ()).await.unwrap();
            let mut details = Vec::new();
            while let Some(row) = rows.next().await.unwrap() {
                details.push(row.get::<String>(3).unwrap_or_default());
            }
            assert!(
                details.iter().any(|d| d.contains(expected_idx)),
                "expected {label} plan to use {expected_idx}, got: {details:?}"
            );
            assert!(
                !details.iter().any(|d| d.contains("TEMP B-TREE")),
                "expected {label} plan to avoid TEMP B-TREE, got: {details:?}"
            );
        }
    }

    for (origin, wf, status, expected) in [
        (Some("manual"), None, None, &["trc_manual"][..]),
        (Some("debug"), None, None, &["trc_debug"][..]),
        (Some("api,cli"), None, None, &["trc_cli", "trc_api"][..]),
        (None, Some("wf_target"), None, &["trc_cli", "trc_api"][..]),
        (None, None, Some("failed"), &["trc_api"][..]),
    ] {
        let filter = super::RunListFilter {
            workspace_id: None,
            workflow_name: wf,
            status,
            origin,
            include_debug: origin == Some("debug"),
            top_level: true,
            hide_empty: true,
            limit: 50,
            ..Default::default()
        };
        let (runs, _, _) = store
            .list_runs_and_sessions_page_with_filter(&filter)
            .await
            .unwrap();
        let got: Vec<&str> = runs.iter().map(|r| r.trace_id.as_str()).collect();
        assert_eq!(got, expected);
    }
}

#[tokio::test]
#[ignore]
async fn bench_real_state_db_copy() {
    let Ok(db_path_str) = std::env::var("MARKLET_BENCH_DB") else {
        return;
    };
    if db_path_str.trim().is_empty() {
        return;
    }
    let store = TursoStore::open(&std::path::PathBuf::from(db_path_str))
        .await
        .expect("open benchmark db copy");
    let counts = store.storage_counts().await.expect("storage_counts");
    println!(
        "BENCH counts: runs={}, steps={}, empty_patrols={}",
        counts.runs_count, counts.steps_count, counts.empty_patrol_runs_count
    );

    let workspaces = store.list_workspaces().await.expect("list_workspaces");
    println!("BENCH workspaces: {}", workspaces.len());
    for ws in &workspaces {
        println!("\n=== Workspace {} ({}) ===", ws.id, ws.name);
        let conn = store.read_conn().await;
        for (label, sql, need_ws) in [
            (
                "retrieval_empty",
                "EXPLAIN QUERY PLAN SELECT DISTINCT s.trace_id FROM run_steps s WHERE s.has_retrieval_empty = 1",
                false,
            ),
            (
                "citation_error",
                "EXPLAIN QUERY PLAN SELECT s.trace_id, s.step_index, s.id, s.error FROM run_steps s WHERE s.error IS NOT NULL AND INSTR(s.error, 'citation_') > 0",
                false,
            ),
            (
                "ws_origin_started_asc",
                "EXPLAIN QUERY PLAN SELECT trace_id FROM runs WHERE workspace_id = ?1 AND origin_kind = 'schedule' ORDER BY started_at ASC",
                true,
            ),
            (
                "sessions_hide_empty",
                "EXPLAIN QUERY PLAN SELECT trace_id FROM runs WHERE workspace_id = ?1 AND (total_tokens > 0 OR status != 'completed' OR EXISTS (SELECT 1 FROM runs c WHERE c.parent_trace_id IS NOT NULL AND c.parent_trace_id = runs.trace_id) OR EXISTS (SELECT 1 FROM feedback f WHERE f.run_id = runs.trace_id)) AND parent_trace_id IS NULL AND origin_kind NOT IN ('debug', 'eval') ORDER BY started_at DESC, rowid DESC LIMIT 201",
                true,
            ),
        ] {
            let mut rows = if need_ws {
                conn.query(sql, db::params![ws.id.clone()]).await
            } else {
                conn.query(sql, ()).await
            }
            .expect("explain query plan");
            while let Some(row) = rows.next().await.expect("next eqp row") {
                let id = row.get::<i64>(0).unwrap_or_default();
                let parent = row.get::<i64>(1).unwrap_or_default();
                let detail = row.get::<String>(3).unwrap_or_default();
                println!("  EQP[{label}] id={id} parent={parent}: {detail}");
            }
        }
        drop(conn);

        let t_cold = std::time::Instant::now();
        let (gaps, down_count) = store
            .aggregate_knowledge_gaps(&ws.id, 30)
            .await
            .expect("aggregate_knowledge_gaps cold");
        let cold_gaps_ms = t_cold.elapsed().as_secs_f64() * 1000.0;
        let mut warm_gaps_ms = Vec::new();
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let _ = store
                .aggregate_knowledge_gaps(&ws.id, 30)
                .await
                .expect("aggregate_knowledge_gaps warm");
            warm_gaps_ms.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        println!(
            "  aggregate_knowledge_gaps: gaps={}, down={}, cold={:.3}ms, warm={:?}ms",
            gaps.len(),
            down_count,
            cold_gaps_ms,
            warm_gaps_ms
                .iter()
                .map(|v| format!("{v:.3}"))
                .collect::<Vec<_>>()
        );

        for (label, top_level, hide_empty) in [
            ("default_runs", false, false),
            ("sessions_top_level_hide_empty", true, true),
        ] {
            let filter = super::RunListFilter {
                workspace_id: Some(&ws.id),
                top_level,
                hide_empty,
                limit: 50,
                ..Default::default()
            };
            let t_runs_cold = std::time::Instant::now();
            let (runs, has_more, sessions) = store
                .list_runs_and_sessions_page_with_filter(&filter)
                .await
                .expect("list_runs_and_sessions_page_with_filter cold");
            let cold_runs_ms = t_runs_cold.elapsed().as_secs_f64() * 1000.0;
            let mut warm_runs_ms = Vec::new();
            for _ in 0..3 {
                let t = std::time::Instant::now();
                let _ = store
                    .list_runs_and_sessions_page_with_filter(&filter)
                    .await
                    .expect("list_runs_and_sessions_page_with_filter warm");
                warm_runs_ms.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            println!(
                "  list_runs_and_sessions_page_with_filter[{label}]: runs={}, has_more={}, sessions={}, cold={:.3}ms, warm={:?}ms",
                runs.len(),
                has_more,
                sessions.len(),
                cold_runs_ms,
                warm_runs_ms
                    .iter()
                    .map(|v| format!("{v:.3}"))
                    .collect::<Vec<_>>()
            );
        }
    }
}

#[tokio::test]
async fn schedule_rule_state_crud_and_run_is_catch_up_column() {
    let store = TursoStore::open_in_memory().await.unwrap();

    // 1. RunOrigin JSON omits `catch_up` when false and includes `"catch_up": true` when true
    let normal_origin = RunOrigin::new("schedule", None);
    let normal_json = serde_json::to_value(&normal_origin).unwrap();
    assert!(normal_json.get("catch_up").is_none());

    let catch_up_origin = RunOrigin {
        kind: "schedule".to_string(),
        trigger_id: None,
        catch_up: true,
    };
    let catch_up_json = serde_json::to_value(&catch_up_origin).unwrap();
    assert_eq!(catch_up_json["catch_up"], serde_json::json!(true));

    // 2. `runs.is_catch_up` column persists 0 vs 1 accurately
    let mk_run = |trace_id: &str, origin: RunOrigin| RunRecord {
        trace_id: trace_id.to_string(),
        session_id: format!("sess_{trace_id}"),
        workspace_id: "ws1".to_string(),
        workspace_name: "WS 1".to_string(),
        workflow_name: "wf_sched".to_string(),
        source: "schedule".to_string(),
        origin,
        actor: crate::config::actors::Actor::local(),
        parent_trace_id: None,
        conversation_key: None,
        conversation_owner: None,
        status: RunStatus::Completed,
        input_json: serde_json::json!({}),
        final_output: Some("ok".to_string()),
        error: None,
        total_tokens: TokenUsage::default(),
        latency_ms: 10,
        started_at: "2026-12-10T09:00:00Z".to_string(),
        finished_at: Some("2026-12-10T09:00:01Z".to_string()),
        recovery_events: Vec::new(),
    };
    store
        .insert_run(&mk_run("trc_normal", normal_origin))
        .await
        .unwrap();
    store
        .insert_run(&mk_run("trc_catchup", catch_up_origin))
        .await
        .unwrap();

    {
        let conn = store.read_conn().await;
        let mut rows = conn
            .query(
                "SELECT trace_id, is_catch_up FROM runs ORDER BY trace_id ASC",
                (),
            )
            .await
            .unwrap();
        let mut seen = Vec::new();
        while let Some(row) = rows.next().await.unwrap() {
            let tid = super::rows::row_str(&row, 0).unwrap();
            let flag = super::rows::row_i64(&row, 1).unwrap();
            seen.push((tid, flag));
        }
        assert_eq!(
            seen,
            vec![
                ("trc_catchup".to_string(), 1),
                ("trc_normal".to_string(), 0),
            ]
        );
    }

    // 3. `schedule_rule_state` CRUD & stale rule pruning
    store
        .upsert_schedule_rule_last_fire("ws1", "wf_sched", "r0:every:3600s", "2026-12-10T08:00:00Z")
        .await
        .unwrap();
    store
        .upsert_schedule_rule_last_fire("ws1", "wf_sched", "r1:cron:0 9 * * *", "2026-12-10T09:00:00Z")
        .await
        .unwrap();
    assert_eq!(
        store
            .get_schedule_rule_last_fire("ws1", "wf_sched", "r0:every:3600s")
            .await
            .unwrap()
            .as_deref(),
        Some("2026-12-10T08:00:00Z")
    );
    let listed = store.list_schedule_rule_states(Some("ws1")).await.unwrap();
    assert_eq!(listed.len(), 2);

    store
        .prune_stale_schedule_rule_states("ws1", "wf_sched", &["r1:cron:0 9 * * *".to_string()])
        .await
        .unwrap();
    assert!(store
        .get_schedule_rule_last_fire("ws1", "wf_sched", "r0:every:3600s")
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        store
            .get_schedule_rule_last_fire("ws1", "wf_sched", "r1:cron:0 9 * * *")
            .await
            .unwrap()
            .as_deref(),
        Some("2026-12-10T09:00:00Z")
    );

    store
        .delete_schedule_rule_states("ws1", "wf_sched")
        .await
        .unwrap();
    assert!(store
        .list_schedule_rule_states(Some("ws1"))
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn workflow_autorun_state_transitions_and_trigger_skips_crud() {
    use crate::config::preferences::RetentionPolicyConfig;
    use crate::engine::events::AUTO_RUN_SUSPENSION_THRESHOLD;
    use chrono::Duration as ChronoDuration;

    assert_eq!(AUTO_RUN_SUSPENSION_THRESHOLD, 3);
    let store = TursoStore::open_in_memory().await.unwrap();
    store
        .upsert_workspace(&super::WorkspaceRecord {
            id: "ws1".to_string(),
            name: "WS 1".to_string(),
            path: "/tmp/ws1_autorun".to_string(),
            created_at: chrono::Utc::now().to_rfc3339(),
        })
        .await
        .unwrap();

    let mk_run = |trace_id: &str,
                  origin_kind: &str,
                  parent_trace_id: Option<&str>,
                  status: RunStatus,
                  error: Option<&str>| RunRecord {
        trace_id: trace_id.to_string(),
        session_id: format!("sess_{trace_id}"),
        workspace_id: "ws1".to_string(),
        workspace_name: "WS 1".to_string(),
        workflow_name: "wf_auto".to_string(),
        source: origin_kind.to_string(),
        origin: RunOrigin::new(origin_kind, None),
        actor: crate::config::actors::Actor::local(),
        parent_trace_id: parent_trace_id.map(str::to_string),
        conversation_key: None,
        conversation_owner: None,
        status,
        input_json: serde_json::json!({}),
        final_output: None,
        error: error.map(str::to_string),
        total_tokens: TokenUsage::default(),
        latency_ms: 10,
        started_at: chrono::Utc::now().to_rfc3339(),
        finished_at: Some(chrono::Utc::now().to_rfc3339()),
        recovery_events: Vec::new(),
    };

    // 1. Non-automatic and child runs never mutate streak
    for (tid, kind, parent) in [
        ("t_man", "manual", None),
        ("t_dbg", "debug", None),
        ("t_ev", "eval", None),
        ("t_api", "api", None),
        ("t_child", "schedule", Some("t_parent")),
    ] {
        let out = store
            .apply_run_terminal_autorun_transition(&mk_run(
                tid,
                kind,
                parent,
                RunStatus::Failed,
                Some("boom"),
            ))
            .await
            .unwrap();
        assert!(out.streak_transition.is_none());
        assert!(out.state_changed.is_none());
    }
    assert!(store
        .get_workflow_autorun_state("ws1", "wf_auto")
        .await
        .unwrap()
        .is_none());

    // 2. 1st automatic failure -> streak = 1, not suspended
    let o1 = store
        .apply_run_terminal_autorun_transition(&mk_run(
            "t_fail_1",
            "schedule",
            None,
            RunStatus::Failed,
            Some("err 1"),
        ))
        .await
        .unwrap();
    let tr1 = o1.streak_transition.expect("streak transition on fail 1");
    assert_eq!(tr1.consecutive_failures, 1);
    assert!(!tr1.suspended);
    assert!(!tr1.newly_suspended);
    assert!(!store.is_autorun_suspended("ws1", "wf_auto").await.unwrap());

    // 3. Interleaved Rejected & Cancelled automatic runs do NOT increment or reset streak
    for (tid, st) in [
        ("t_rej", RunStatus::Rejected),
        ("t_can", RunStatus::Cancelled),
    ] {
        let out = store
            .apply_run_terminal_autorun_transition(&mk_run(tid, "schedule", None, st, Some("skip")))
            .await
            .unwrap();
        assert!(out.streak_transition.is_none());
        assert!(out.state_changed.is_none());
    }
    let after_interleave = store
        .get_workflow_autorun_state("ws1", "wf_auto")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after_interleave.consecutive_failures, 1);
    assert!(!after_interleave.suspended);

    // 4. 2nd automatic failure (webhook) -> streak = 2, not suspended
    let o2 = store
        .apply_run_terminal_autorun_transition(&mk_run(
            "t_fail_2",
            "webhook",
            None,
            RunStatus::Failed,
            Some("err 2"),
        ))
        .await
        .unwrap();
    let tr2 = o2.streak_transition.expect("streak transition on fail 2");
    assert_eq!(tr2.consecutive_failures, 2);
    assert!(!tr2.suspended);
    assert!(!tr2.newly_suspended);

    // 5. 3rd automatic failure (file_watch) -> newly_suspended = true
    let o3 = store
        .apply_run_terminal_autorun_transition(&mk_run(
            "t_fail_3",
            "file_watch",
            None,
            RunStatus::Failed,
            Some("err 3"),
        ))
        .await
        .unwrap();
    let tr3 = o3.streak_transition.expect("streak transition on fail 3");
    assert_eq!(tr3.consecutive_failures, 3);
    assert!(tr3.suspended);
    assert!(tr3.newly_suspended);
    let st3 = o3.state_changed.expect("state changed on fail 3");
    assert!(st3.suspended);
    assert!(st3.suspended_at.is_some());
    assert_eq!(st3.last_failure_trace_id.as_deref(), Some("t_fail_3"));
    assert_eq!(st3.last_failure_error.as_deref(), Some("err 3"));
    assert!(store.is_autorun_suspended("ws1", "wf_auto").await.unwrap());

    // 6. Already suspended: 4th failure has newly_suspended = false; automatic Completed does NOT lift suspension
    let o4 = store
        .apply_run_terminal_autorun_transition(&mk_run(
            "t_fail_4",
            "schedule",
            None,
            RunStatus::Failed,
            Some("err 4"),
        ))
        .await
        .unwrap();
    let tr4 = o4.streak_transition.unwrap();
    assert_eq!(tr4.consecutive_failures, 4);
    assert!(tr4.suspended);
    assert!(!tr4.newly_suspended);

    let o_auto_ok = store
        .apply_run_terminal_autorun_transition(&mk_run(
            "t_auto_ok",
            "schedule",
            None,
            RunStatus::Completed,
            None,
        ))
        .await
        .unwrap();
    assert!(o_auto_ok.state_changed.is_none());
    assert!(store.is_autorun_suspended("ws1", "wf_auto").await.unwrap());

    // 7. Manual Completed lifts suspension, resets failures, and clears schedule_rule_state
    store
        .upsert_schedule_rule_last_fire("ws1", "wf_auto", "r0:every:3600s", "2026-12-10T06:00:00Z")
        .await
        .unwrap();
    let o_man_ok = store
        .apply_run_terminal_autorun_transition(&mk_run(
            "t_man_ok",
            "manual",
            None,
            RunStatus::Completed,
            None,
        ))
        .await
        .unwrap();
    let lifted = o_man_ok.state_changed.expect("manual completion emits state");
    assert!(!lifted.suspended);
    assert_eq!(lifted.consecutive_failures, 0);
    assert!(lifted.suspended_at.is_none());
    assert!(lifted.last_failure_trace_id.is_none());
    assert!(store
        .get_schedule_rule_last_fire("ws1", "wf_auto", "r0:every:3600s")
        .await
        .unwrap()
        .is_none());

    // 8. Automatic Completed resets non-suspended streak
    store
        .apply_run_terminal_autorun_transition(&mk_run(
            "t_s1",
            "schedule",
            None,
            RunStatus::Failed,
            Some("transient"),
        ))
        .await
        .unwrap();
    let o_reset = store
        .apply_run_terminal_autorun_transition(&mk_run(
            "t_s2",
            "schedule",
            None,
            RunStatus::Completed,
            None,
        ))
        .await
        .unwrap();
    let reset_st = o_reset.state_changed.expect("reset emits state");
    assert_eq!(reset_st.consecutive_failures, 0);
    assert!(!reset_st.suspended);

    // 9. Trigger skip events CRUD, filtering, retention pruning, and workspace cleanup
    let old_ts = (chrono::Utc::now() - ChronoDuration::days(40)).to_rfc3339();
    {
        let conn = store.conn.lock().await;
        conn.execute(
            "INSERT INTO trigger_skip_events (workspace_id, workflow_name, origin_kind, trigger_id, reason, detail, created_at)
             VALUES ('ws1', 'wf_auto', 'webhook', 'hook1', 'autorun_suspended', 'old skip', ?1)",
            db::params![old_ts.as_str()],
        )
        .await
        .unwrap();
    }
    let recent_skip = store
        .insert_trigger_skip_event(
            "ws1",
            "wf_auto",
            "file_watch",
            Some("watch1"),
            "autorun_suspended",
            Some("inbox/a.md"),
        )
        .await
        .unwrap();
    assert_eq!(recent_skip.origin_kind, "file_watch");

    let filtered = store
        .list_trigger_skip_events(
            "ws1",
            Some(&(chrono::Utc::now() - ChronoDuration::minutes(5)).to_rfc3339()),
            Some("wf_auto"),
            10,
        )
        .await
        .unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, recent_skip.id);

    store
        .prune_history(&RetentionPolicyConfig {
            run_retention_days: 30,
            ..RetentionPolicyConfig::default()
        })
        .await
        .unwrap();
    let after_prune = store
        .list_trigger_skip_events("ws1", None, None, 50)
        .await
        .unwrap();
    assert_eq!(after_prune.len(), 1);
    assert_eq!(after_prune[0].id, recent_skip.id);

    store.delete_workspace("ws1").await.unwrap();
    assert!(store
        .list_workflow_autorun_states(Some("ws1"))
        .await
        .unwrap()
        .is_empty());
    assert!(store
        .list_trigger_skip_events("ws1", None, None, 50)
        .await
        .unwrap()
        .is_empty());
}
