use turso::Builder;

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

    // 5 empty completed 0-token scheduled patrols on wf_patrol spanning >24h (36h, 30h, 25h) and <24h (12h, 1h)
    for (idx, hours_ago) in [36, 30, 25, 12, 1].into_iter().enumerate() {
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
