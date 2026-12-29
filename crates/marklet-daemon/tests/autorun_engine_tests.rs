use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::{Local, NaiveDate, TimeZone};
use marklet_core::config::networks::{
    BoxProbeFuture, LocalNetInterface, NetworkProbePort, NetworkProfileEntry, SingleProbeOutcome,
};
use marklet_core::engine::events::{RunEvent, RunOrigin, RunRecord, RunStatus};
use serde_json::json;
use tempfile::TempDir;

use marklet_daemon::{
    AutorunClock, AutorunError, AutorunLoops, DaemonConfig, DaemonState, FileWatchPayload,
    InMemoryNetworkProbe, ManualClock, NetworkSkipClockAction, ProblemWorkflowKind,
    ScheduleNetworkStatus, ScheduleTickOutcome, TriggerRequest, WebhookPayload, WorkflowMutation,
};

struct AutorunTestHarness {
    _home: TempDir,
    state: Arc<DaemonState>,
    probe: Arc<InMemoryNetworkProbe>,
    clock: Arc<ManualClock>,
}

impl AutorunTestHarness {
    async fn new(initial_local: chrono::DateTime<Local>) -> Self {
        let home = TempDir::new().expect("tempdir");
        let probe = Arc::new(InMemoryNetworkProbe::default());
        let clock = ManualClock::new(initial_local);
        let cfg = DaemonConfig {
            marklet_home: home.path().to_path_buf(),
            host: "127.0.0.1".to_string(),
            port: 0,
            approval_timeout_ms: 10_000,
        };
        let state = DaemonState::initialize_with_autorun(
            cfg,
            probe.clone(),
            clock.clone(),
            AutorunLoops {
                scheduler: false,
                file_watcher: false,
            },
        )
        .await
        .expect("initialize daemon with deterministic autorun seams");
        Self {
            _home: home,
            state,
            probe,
            clock,
        }
    }

    async fn save_workflow(&self, name: &str, markdown: &str) {
        self.state
            .save_workflow("starter", name, markdown)
            .await
            .expect("save workflow");
    }

    async fn wait_run_finished(&self, trace_id: &str) -> marklet_core::engine::events::RunRecord {
        let mut rx = self.state.events_tx.subscribe();
        if let Ok(Some(det)) = self.state.store.get_run_detail(trace_id).await
            && matches!(
                det.run.status,
                RunStatus::Completed
                    | RunStatus::Failed
                    | RunStatus::Cancelled
                    | RunStatus::Rejected
            )
        {
            return det.run;
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(RunEvent::RunFinished { run, .. }) if run.trace_id == trace_id => {
                        return run;
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        panic!("events_tx closed before `{trace_id}` finished");
                    }
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for `{trace_id}` completion"))
    }
}

fn local_dt(year: i32, month: u32, day: u32, hh: u32, mm: u32, ss: u32) -> chrono::DateTime<Local> {
    let naive = NaiveDate::from_ymd_opt(year, month, day)
        .expect("date")
        .and_hms_opt(hh, mm, ss)
        .expect("time");
    Local.from_local_datetime(&naive).earliest().expect("local dt")
}

#[tokio::test]
async fn adr0014_and_adr0017_network_gate_ttl_vpn_and_catch_up_transitions() {
    // 2026-12-28 is a Monday.
    let h = AutorunTestHarness::new(local_dt(2026, 12, 28, 9, 0, 0)).await;
    h.save_workflow(
        "office_sync",
        r#"---
name: office_sync
schedule:
  catch_up: true
  network: [office]
  rules:
    - days: [mon, tue, wed, thu, fri]
      start: "09:00"
      end: "18:00"
      cron: "0 9 * * 1-5"
steps:
  - id: done
    type: end
---

## done
synced
"#,
    )
    .await;

    h.state
        .autorun
        .upsert_network_profile(
            None,
            "office",
            NetworkProfileEntry {
                label: Some("Office Intranet".to_string()),
                cidrs: vec!["10.20.0.0/16".to_string()],
                probes: vec!["https://intra.corp.internal/health".to_string()],
                exclude_vpn: true,
            },
        )
        .await
        .expect("upsert office profile");

    // 1. 09:00:00 on home Wi-Fi (192.168.1.50): CIDR mismatch short-circuits with ZERO probe calls,
    //    and `catch_up: true` anchors prior minute (08:59:00) for one-shot recovery inside window.
    h.probe.set_interfaces(vec![LocalNetInterface {
        name: "en0".to_string(),
        ip: "192.168.1.50".parse().unwrap(),
        is_vpn: false,
    }]);
    let t1 = h.state.autorun.tick().await;
    assert_eq!(h.probe.total_probe_calls(), 0);
    assert_eq!(t1.network_cache_hits, 0);
    assert_eq!(t1.network_cache_misses, 1);
    assert_eq!(
        t1.outcome_for("starter", "office_sync"),
        Some(&ScheduleTickOutcome::BlockedByNetwork {
            rule_index: 0,
            rule_key: "r0:cron:0 9 * * 1-5".to_string(),
            status: ScheduleNetworkStatus::Waiting,
            unconfigured_networks: Vec::new(),
            clock_action: NetworkSkipClockAction::AnchoredPriorMinute,
        })
    );

    // 2. +10s monotonic with identical interfaces -> served from 30s TTL NetworkEvalCache.
    h.clock.advance(Duration::from_secs(10));
    let t2 = h.state.autorun.tick().await;
    assert_eq!(t2.network_cache_hits, 1);
    assert_eq!(t2.network_cache_misses, 0);
    assert_eq!(h.probe.total_probe_calls(), 0);

    // 3. +5s monotonic (only 15s into 30s TTL!), connect corporate VPN interface (`utun4 = 10.20.99.8`):
    //    interface list diff invalidates 30s cache IMMEDIATELY, yet `exclude_vpn: true` filters `utun4`
    //    so CIDR still mismatches with ZERO probe calls!
    h.probe.set_interfaces(vec![
        LocalNetInterface {
            name: "en0".to_string(),
            ip: "192.168.1.50".parse().unwrap(),
            is_vpn: false,
        },
        LocalNetInterface {
            name: "utun4".to_string(),
            ip: "10.20.99.8".parse().unwrap(),
            is_vpn: true,
        },
    ]);
    h.clock.advance(Duration::from_secs(5));
    let t3 = h.state.autorun.tick().await;
    assert_eq!(t3.network_cache_hits, 0);
    assert_eq!(t3.network_cache_misses, 1);
    assert_eq!(h.probe.total_probe_calls(), 0);

    // 4. Plug into office Ethernet (`en5 = 10.20.1.42`, non-VPN) alongside VPN (`utun4`),
    //    where outbound socket route still points over VPN (`outbound_ip = 10.20.99.8`):
    //    CIDR matches `en5`, probe executes (1 call), and `exclude_vpn` rejects VPN route!
    h.probe.set_interfaces(vec![
        LocalNetInterface {
            name: "en5".to_string(),
            ip: "10.20.1.42".parse().unwrap(),
            is_vpn: false,
        },
        LocalNetInterface {
            name: "utun4".to_string(),
            ip: "10.20.99.8".parse().unwrap(),
            is_vpn: true,
        },
    ]);
    h.probe.set_http_status(
        "https://intra.corp.internal/health",
        200,
        Some("10.20.99.8".parse().unwrap()),
    );
    let t4 = h.state.autorun.tick().await;
    assert_eq!(h.probe.total_probe_calls(), 1);
    assert_eq!(t4.network_cache_misses, 1);
    assert_eq!(
        t4.outcome_for("starter", "office_sync"),
        Some(&ScheduleTickOutcome::BlockedByNetwork {
            rule_index: 0,
            rule_key: "r0:cron:0 9 * * 1-5".to_string(),
            status: ScheduleNetworkStatus::Waiting,
            unconfigured_networks: Vec::new(),
            clock_action: NetworkSkipClockAction::PreservedForCatchUp,
        })
    );

    // 5. Intranet service is returning 503 on non-VPN LAN route; advance monotonic +31s to expire TTL.
    h.probe.set_http_status(
        "https://intra.corp.internal/health",
        503,
        Some("10.20.1.42".parse().unwrap()),
    );
    h.clock.advance(Duration::from_secs(31));
    let t5 = h.state.autorun.tick().await;
    assert_eq!(h.probe.total_probe_calls(), 2);
    assert_eq!(t5.network_cache_misses, 1);
    assert!(matches!(
        t5.outcome_for("starter", "office_sync"),
        Some(ScheduleTickOutcome::BlockedByNetwork {
            clock_action: NetworkSkipClockAction::PreservedForCatchUp,
            ..
        })
    ));

    // 6. Intranet recovers (HTTP 200 on non-VPN LAN route):
    //    - At +20s monotonic, 30s cache STILL returns stale 503 failure (zero extra probes).
    //    - Then lid closes / wakes at 09:45:00 wall-clock + +11s monotonic (31s total >= 30s TTL):
    //      cache expires, probe succeeds, and missed 09:00 cron slot catches up ONCE (`is_catch_up = true`).
    h.probe.set_http_status(
        "https://intra.corp.internal/health",
        200,
        Some("10.20.1.42".parse().unwrap()),
    );
    h.clock.advance(Duration::from_secs(20));
    let t6_cached = h.state.autorun.tick().await;
    assert_eq!(t6_cached.network_cache_hits, 1);
    assert_eq!(h.probe.total_probe_calls(), 2);

    h.clock.set_wall_clock(local_dt(2026, 12, 28, 9, 45, 0));
    h.clock.advance_mono(Duration::from_secs(11));
    let t7_catchup = h.state.autorun.tick().await;
    assert_eq!(t7_catchup.network_cache_misses, 1);
    assert_eq!(h.probe.total_probe_calls(), 3);
    let launched_trace = match t7_catchup.outcome_for("starter", "office_sync") {
        Some(ScheduleTickOutcome::Launched {
            trace_id,
            is_catch_up,
            ..
        }) => {
            assert!(*is_catch_up, "recovered off-network cron must mark catch_up=true");
            trace_id.clone()
        }
        other => panic!("expected catch-up Launched outcome, got {other:?}"),
    };
    let finished = h.wait_run_finished(&launched_trace).await;
    assert_eq!(finished.status, RunStatus::Completed);
    assert!(finished.origin.catch_up);

    // 7. Subsequent tick 5s later does NOT double-fire.
    h.clock.advance(Duration::from_secs(5));
    let t8 = h.state.autorun.tick().await;
    assert!(matches!(
        t8.outcome_for("starter", "office_sync"),
        Some(ScheduleTickOutcome::NotDue { .. })
    ));

    h.state.shutdown().await;
}

#[tokio::test]
async fn adr0016_unified_trigger_suspension_and_manual_run_clears_stale_skip() {
    let h = AutorunTestHarness::new(local_dt(2026, 12, 28, 10, 0, 0)).await;
    let (sec_st, sec_raw) = h
        .state
        .in_process_request(
            "PUT",
            "/api/v1/secrets/wh_sec",
            Some(json!({ "value": "top-secret-token" }).to_string()),
        )
        .await
        .expect("save webhook secret");
    assert_eq!(sec_st, 200, "{sec_raw}");

    h.save_workflow(
        "auto_guarded",
        r#"---
name: auto_guarded
schedule:
  every: "10s"
  enabled: true
  input:
    source_file: "scheduled.txt"
    required_count: 1
token_budget:
  window: "1h"
  max_tokens: 500
input_schema:
  type: object
  required: [source_file, required_count]
  properties:
    source_file:
      type: string
      default: "scheduled.txt"
    required_count:
      type: integer
triggers:
  - id: drop_watch
    type: file_watch
    paths: ["inbox/*.json"]
    input:
      source_file: "{{ event.path }}"
  - id: hook_in
    type: webhook
    secret: "${wh_sec}"
    input:
      source_file: "{{ body.file }}"
      required_count: 1
steps:
  - id: done
    type: end
---

## done
ok
"#,
    )
    .await;

    // 1. Seed schedule clock on tick 1, then launch a legitimate scheduled run on tick 2 so
    //    `schedule_rule_state` ALREADY has a persisted row in SQLite!
    let t_seed = h.state.autorun.tick().await;
    assert!(matches!(
        t_seed.outcome_for("starter", "auto_guarded"),
        Some(ScheduleTickOutcome::SeededClock { .. })
    ));
    h.clock.advance(Duration::from_secs(11));
    let t_fire = h.state.autorun.tick().await;
    let sched_trace = match t_fire.outcome_for("starter", "auto_guarded") {
        Some(ScheduleTickOutcome::Launched { trace_id, .. }) => trace_id.clone(),
        other => panic!("expected scheduled launch, got {other:?}"),
    };
    assert_eq!(h.wait_run_finished(&sched_trace).await.status, RunStatus::Completed);
    assert!(
        !h.state
            .store
            .list_schedule_rule_states(Some("starter"))
            .await
            .unwrap()
            .is_empty(),
        "schedule_rule_states row must exist before testing manual skip clearing"
    );

    // 2. Exceed Token Budget (insert 600 tokens inside the manual clock's 1h rolling window) and
    //    tick again so `last_skip_reason` is populated organically. Also verify `list_schedules` and
    //    `overview_problems` stay consistent.
    let now_utc = h.clock.now_utc();
    let heavy_run = marklet_core::engine::events::RunRecord {
        trace_id: "trc_heavy_budget".to_string(),
        session_id: "sess_heavy".to_string(),
        workspace_id: "starter".to_string(),
        workspace_name: "Starter Workspace".to_string(),
        workflow_name: "auto_guarded".to_string(),
        source: "schedule".to_string(),
        origin: marklet_core::engine::events::RunOrigin::from_source("schedule"),
        actor: Default::default(),
        parent_trace_id: None,
        conversation_key: None,
        conversation_owner: None,
        status: RunStatus::Completed,
        input_json: json!({ "source_file": "heavy.txt" }),
        final_output: Some("ok".to_string()),
        error: None,
        total_tokens: marklet_core::llm::TokenUsage {
            prompt_tokens: 400,
            completion_tokens: 200,
            total_tokens: 600,
            cached_prompt_tokens: 0,
            reasoning_tokens: 0,
            estimated: false,
        },
        latency_ms: 5,
        started_at: now_utc.to_rfc3339(),
        finished_at: Some(now_utc.to_rfc3339()),
        recovery_events: Vec::new(),
    };
    h.state.store.insert_run(&heavy_run).await.unwrap();

    h.clock.advance(Duration::from_secs(11));
    let t_budget_skip = h.state.autorun.tick().await;
    assert!(matches!(
        t_budget_skip.outcome_for("starter", "auto_guarded"),
        Some(ScheduleTickOutcome::SkippedTokenBudget { .. })
    ));

    let schedules = h.state.autorun.list_schedules(Some("starter")).await.unwrap();
    let item = schedules
        .iter()
        .find(|s| s.workflow_name == "auto_guarded")
        .unwrap();
    assert!(
        item.last_skip_reason
            .as_deref()
            .unwrap_or("")
            .contains("Token budget exceeded"),
        "expected Token budget skip reason, got {:?}",
        item.last_skip_reason
    );
    let problems = h.state.autorun.overview_problems(Some("starter")).await.unwrap();
    assert!(problems.problems.iter().any(|p| {
        p.workflow_name == "auto_guarded"
            && p.kind == ProblemWorkflowKind::TokenBudgetExceeded
    }));

    // 3. Advance past the 1h budget window (WITHOUT calling tick, so stale `last_skip_reason`
    //    stays in memory!) and dispatch 3 invalid-input `file_watch` Trigger admissions through
    //    `dispatch_trigger` directly (zero OS `notify` delays) -> 3rd failure trips suspension!
    h.clock.advance(Duration::from_secs(3700));
    for attempt in 1..=3 {
        let err = h
            .state
            .autorun
            .dispatch_trigger(
                "starter",
                "auto_guarded",
                "drop_watch",
                TriggerRequest::FileWatch(FileWatchPayload {
                    abs_path: "/ws/inbox/bad.json".to_string(),
                    effective_path: "inbox/bad.json".to_string(),
                    event_kind: "create".to_string(),
                }),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, AutorunError::InvalidTriggerInput(_)),
            "attempt {attempt} expected InvalidTriggerInput, got {err:?}"
        );
    }
    assert!(
        h.state
            .store
            .is_autorun_suspended("starter", "auto_guarded")
            .await
            .unwrap(),
        "3 consecutive file_watch input failures must trip Auto-run Suspension"
    );

    // 4. While suspended:
    //    - 4th FileWatch returns `Suspended` and persists a `trigger_skip_event`.
    //    - Webhook with WRONG secret still returns `Unauthorized` (does NOT leak suspension).
    //    - Webhook with VALID secret returns `Suspended` and persists a `trigger_skip_event`.
    let fw_suspended = h
        .state
        .autorun
        .dispatch_trigger(
            "starter",
            "auto_guarded",
            "drop_watch",
            TriggerRequest::FileWatch(FileWatchPayload {
                abs_path: "/ws/inbox/next.json".to_string(),
                effective_path: "inbox/next.json".to_string(),
                event_kind: "create".to_string(),
            }),
        )
        .await
        .unwrap_err();
    assert!(matches!(fw_suspended, AutorunError::Suspended(_)));

    let mut bad_headers = BTreeMap::new();
    bad_headers.insert("x-marklet-secret".to_string(), "wrong".to_string());
    let wh_unauth = h
        .state
        .autorun
        .dispatch_trigger(
            "starter",
            "auto_guarded",
            "hook_in",
            TriggerRequest::Webhook(WebhookPayload {
                headers: bad_headers,
                query: BTreeMap::new(),
                body: br#"{"file":"ok.txt"}"#,
            }),
        )
        .await
        .unwrap_err();
    assert!(matches!(wh_unauth, AutorunError::Unauthorized(_)));

    let mut good_headers = BTreeMap::new();
    good_headers.insert("x-marklet-secret".to_string(), "top-secret-token".to_string());
    let wh_suspended = h
        .state
        .autorun
        .dispatch_trigger(
            "starter",
            "auto_guarded",
            "hook_in",
            TriggerRequest::Webhook(WebhookPayload {
                headers: good_headers,
                query: BTreeMap::new(),
                body: br#"{"file":"ok.txt"}"#,
            }),
        )
        .await
        .unwrap_err();
    assert!(matches!(wh_suspended, AutorunError::Suspended(_)));

    let skips = h
        .state
        .autorun
        .list_skip_events("starter", None, Some("auto_guarded"), 20)
        .await
        .unwrap();
    assert!(skips.iter().any(|s| s.origin_kind == "file_watch"));
    assert!(skips.iter().any(|s| s.origin_kind == "webhook"));

    // 5. Execute a `manual` Completed run and verify BOTH Auto-run Suspension is lifted AND
    //    stale `last_skip_reason` is cleared even though `schedule_rule_states` had persisted rows!
    let manual_run = h
        .state
        .start_run(marklet_daemon::StartRunRequest {
            workspace_id: "starter".to_string(),
            workflow_name: "auto_guarded".to_string(),
            input: json!({ "source_file": "manual.txt", "required_count": 1 }),
            session_id: None,
            source: "manual".to_string(),
            origin: Some(marklet_core::engine::events::RunOrigin::new("manual", None)),
            actor: None,
            conversation: None,
        })
        .await
        .expect("start manual run");
    assert_eq!(h.wait_run_finished(&manual_run.trace_id).await.status, RunStatus::Completed);

    assert!(
        !h.state
            .store
            .is_autorun_suspended("starter", "auto_guarded")
            .await
            .unwrap()
    );
    let after_schedules = h.state.autorun.list_schedules(Some("starter")).await.unwrap();
    let after_item = after_schedules
        .iter()
        .find(|s| s.workflow_name == "auto_guarded")
        .unwrap();
    assert_eq!(
        after_item.last_skip_reason, None,
        "manual Completed run must clear stale last_skip_reason even with persisted schedule_rule_states"
    );

    // Consistency check between `list_schedules` and `overview_problems` healthy projections:
    let after_problems = h.state.autorun.overview_problems(Some("starter")).await.unwrap();
    let healthy = after_problems
        .healthy_autoruns
        .iter()
        .find(|i| i.workflow_name == "auto_guarded")
        .expect("auto_guarded must move back into healthy_autoruns");
    assert_eq!(healthy.next_run_at, after_item.next_run_at);

    h.state.shutdown().await;
}

#[tokio::test]
async fn workflow_mutations_clean_persisted_and_ephemeral_autorun_state() {
    let h = AutorunTestHarness::new(local_dt(2026, 12, 28, 12, 0, 0)).await;
    let wf_md = r#"---
name: mut_sched
schedule:
  every: "10s"
  enabled: true
token_budget:
  window: "1h"
  max_tokens: 100
steps:
  - id: done
    type: end
---

## done
ok
"#;
    h.save_workflow("mut_sched", wf_md).await;

    // Seed schedule clock and exceed budget to create BOTH persisted rule state and ephemeral skip reason.
    h.state.autorun.tick().await;
    let now_utc = h.clock.now_utc();
    h.state
        .store
        .insert_run(&marklet_core::engine::events::RunRecord {
            trace_id: "trc_mut_budget".to_string(),
            session_id: "sess_mut".to_string(),
            workspace_id: "starter".to_string(),
            workspace_name: "Starter Workspace".to_string(),
            workflow_name: "mut_sched".to_string(),
            source: "manual".to_string(),
            origin: marklet_core::engine::events::RunOrigin::from_source("manual"),
            actor: Default::default(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Completed,
            input_json: json!({}),
            final_output: Some("ok".to_string()),
            error: None,
            total_tokens: marklet_core::llm::TokenUsage {
                prompt_tokens: 150,
                completion_tokens: 0,
                total_tokens: 150,
                cached_prompt_tokens: 0,
                reasoning_tokens: 0,
                estimated: false,
            },
            latency_ms: 1,
            started_at: now_utc.to_rfc3339(),
            finished_at: Some(now_utc.to_rfc3339()),
            recovery_events: Vec::new(),
        })
        .await
        .unwrap();
    h.clock.advance(Duration::from_secs(11));
    let skipped = h.state.autorun.tick().await;
    assert!(matches!(
        skipped.outcome_for("starter", "mut_sched"),
        Some(ScheduleTickOutcome::SkippedTokenBudget { .. })
    ));

    // Toggle schedule OFF -> clears persisted rule state AND ephemeral last_skip_reason.
    h.state
        .toggle_workflow_schedule("starter", "mut_sched", false)
        .await
        .unwrap();
    assert!(h
        .state
        .store
        .get_schedule_rule_last_fire("starter", "mut_sched", "r0:every:10s")
        .await
        .unwrap()
        .is_none());
    let list_after_toggle = h.state.autorun.list_schedules(Some("starter")).await.unwrap();
    assert_eq!(
        list_after_toggle
            .iter()
            .find(|s| s.workflow_name == "mut_sched")
            .unwrap()
            .last_skip_reason,
        None
    );

    // Rename workflow in frontmatter -> old persisted rule state & autorun state are removed.
    let mut renamed_md = wf_md.replace("name: mut_sched", "name: mut_sched_v2");
    renamed_md = renamed_md.replace("max_tokens: 100", "max_tokens: 10000");
    h.save_workflow("mut_sched", &renamed_md).await;
    assert!(h
        .state
        .store
        .get_workflow_autorun_state("starter", "mut_sched")
        .await
        .unwrap()
        .is_none());

    // Re-seed under renamed name and delete workflow -> full cleanup verified.
    h.state.autorun.tick().await;
    assert!(!h
        .state
        .store
        .list_schedule_rule_states(Some("starter"))
        .await
        .unwrap()
        .is_empty());
    h.state.delete_workflow("starter", "mut_sched").await.unwrap();
    assert!(h
        .state
        .store
        .list_schedule_rule_states(Some("starter"))
        .await
        .unwrap()
        .is_empty());
    assert!(h
        .state
        .store
        .get_workflow_autorun_state("starter", "mut_sched_v2")
        .await
        .unwrap()
        .is_none());

    h.state.shutdown().await;
}

#[tokio::test]
async fn workspace_reconciled_and_deleted_clean_autorun_state_and_suppress_catchup() {
    let h = AutorunTestHarness::new(local_dt(2026, 12, 28, 9, 0, 0)).await;
    let enabled_md = r#"---
name: ev_sched
schedule:
  every: "1h"
  catch_up: true
  enabled: true
token_budget:
  window: "1h"
  max_tokens: 100
steps:
  - id: done
    type: end
---

## done
ok
"#;
    let disabled_md = enabled_md.replace("enabled: true", "enabled: false");
    h.save_workflow("ev_sched", enabled_md).await;

    // Seed and fire once at 10:01:00 so `schedule_rule_state` is persisted.
    assert!(matches!(
        h.state.autorun.tick().await.outcome_for("starter", "ev_sched"),
        Some(ScheduleTickOutcome::SeededClock { .. })
    ));
    h.clock.advance(Duration::from_secs(3660));
    let launched_trace = match h
        .state
        .autorun
        .tick()
        .await
        .outcome_for("starter", "ev_sched")
    {
        Some(ScheduleTickOutcome::Launched { trace_id, .. }) => trace_id.clone(),
        other => panic!("expected Launched, got {other:?}"),
    };
    assert_eq!(h.wait_run_finished(&launched_trace).await.status, RunStatus::Completed);
    assert!(h
        .state
        .store
        .get_schedule_rule_last_fire("starter", "ev_sched", "r0:every:3600s")
        .await
        .unwrap()
        .is_some());

    // Simulate external disk edit / git checkout / evolution disabling the schedule.
    let starter_path = std::path::PathBuf::from(
        h.state
            .ensure_runtime("starter")
            .await
            .unwrap()
            .workspace
            .path
            .clone(),
    );
    let wf_file = starter_path.join("workflows/ev_sched.md");
    std::fs::write(&wf_file, &disabled_md).unwrap();
    h.state
        .workflow_cache
        .invalidate(&starter_path.join("workflows"));
    h.state
        .autorun
        .on_workflow_mutation(WorkflowMutation::WorkspaceReconciled {
            workspace_id: "starter".to_string(),
            clear_skips: false,
        })
        .await;
    assert!(
        h.state
            .store
            .get_schedule_rule_last_fire("starter", "ev_sched", "r0:every:3600s")
            .await
            .unwrap()
            .is_none(),
        "WorkspaceReconciled must delete schedule_rule_state when schedule is disabled"
    );

    // Advance 3h, re-enable on disk, and reload via `reload_after_evolution` (`clear_skips: true`).
    // Next tick MUST re-seed (`SeededClock`) instead of firing a spurious catch-up!
    h.clock.advance(Duration::from_secs(3 * 3600));
    std::fs::write(&wf_file, enabled_md).unwrap();
    h.state.reload_after_evolution("starter").await.unwrap();
    assert!(
        matches!(
            h.state.autorun.tick().await.outcome_for("starter", "ev_sched"),
            Some(ScheduleTickOutcome::SeededClock { .. })
        ),
        "re-enabling via evolution/external edit must seed cleanly without catch-up"
    );

    // Temporary syntax error on `ev_sched.md` MUST preserve `workflow_autorun_state`,
    // `trigger_skip_events`, and `schedule_rule_state` via `stem` match!
    for i in 1..=3 {
        let now_utc = h.clock.now_utc();
        let failed_run = RunRecord {
            trace_id: format!("trc_syn_fail_{i}"),
            session_id: format!("sess_syn_{i}"),
            workspace_id: "starter".to_string(),
            workspace_name: "Starter Workspace".to_string(),
            workflow_name: "ev_sched".to_string(),
            source: "schedule".to_string(),
            origin: RunOrigin::new("schedule", None),
            actor: Default::default(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Failed,
            input_json: json!({}),
            final_output: None,
            error: Some("boom".to_string()),
            total_tokens: Default::default(),
            latency_ms: 1,
            started_at: now_utc.to_rfc3339(),
            finished_at: Some(now_utc.to_rfc3339()),
            recovery_events: Vec::new(),
        };
        h.state
            .store
            .apply_run_terminal_autorun_transition_at(&failed_run, now_utc)
            .await
            .unwrap();
    }
    assert!(h
        .state
        .store
        .is_autorun_suspended("starter", "ev_sched")
        .await
        .unwrap());
    h.state
        .store
        .insert_trigger_skip_event_at(
            "starter",
            "ev_sched",
            "file_watch",
            Some("w1"),
            "autorun_suspended",
            None,
            h.clock.now_utc(),
        )
        .await
        .unwrap();

    std::fs::write(&wf_file, "---\nname: [broken yaml\n---\n").unwrap();
    h.state
        .workflow_cache
        .invalidate(&starter_path.join("workflows"));
    h.state
        .autorun
        .on_workflow_mutation(WorkflowMutation::WorkspaceReconciled {
            workspace_id: "starter".to_string(),
            clear_skips: false,
        })
        .await;
    assert!(
        h.state
            .store
            .is_autorun_suspended("starter", "ev_sched")
            .await
            .unwrap(),
        "temporary syntax error must NOT wipe workflow_autorun_state"
    );
    assert!(
        h.state
            .store
            .get_schedule_rule_last_fire("starter", "ev_sched", "r0:every:3600s")
            .await
            .unwrap()
            .is_some(),
        "temporary syntax error must NOT wipe schedule_rule_state"
    );
    assert!(
        !h.state
            .store
            .list_trigger_skip_events("starter", None, Some("ev_sched"), 10)
            .await
            .unwrap()
            .is_empty(),
        "temporary syntax error must NOT wipe trigger_skip_events"
    );

    // Deleting the file completely and running `WorkspaceReconciled` prunes all three tables + ephemeral state.
    std::fs::remove_file(&wf_file).unwrap();
    h.state
        .workflow_cache
        .invalidate(&starter_path.join("workflows"));
    h.state
        .autorun
        .on_workflow_mutation(WorkflowMutation::WorkspaceReconciled {
            workspace_id: "starter".to_string(),
            clear_skips: false,
        })
        .await;
    assert!(h
        .state
        .store
        .get_workflow_autorun_state("starter", "ev_sched")
        .await
        .unwrap()
        .is_none());
    assert!(h
        .state
        .store
        .get_schedule_rule_last_fire("starter", "ev_sched", "r0:every:3600s")
        .await
        .unwrap()
        .is_none());
    assert!(h
        .state
        .store
        .list_trigger_skip_events("starter", None, Some("ev_sched"), 10)
        .await
        .unwrap()
        .is_empty());

    // Workspace deletion via HTTP route evicts ephemeral + persisted autorun state cleanly.
    let ws2_dir = h._home.path().join("ws-to-delete");
    let ws2 = h
        .state
        .create_workspace(
            Some("Del Workspace".to_string()),
            Some(ws2_dir.to_string_lossy().as_ref()),
            false,
            true,
        )
        .await
        .unwrap();
    h.state
        .save_workflow(&ws2.id, "ws2_wf", enabled_md)
        .await
        .unwrap();
    h.state.autorun.tick().await;
    assert!(!h
        .state
        .store
        .list_schedule_rule_states(Some(&ws2.id))
        .await
        .unwrap()
        .is_empty());
    let (del_st, del_raw) = h
        .state
        .in_process_request("DELETE", &format!("/api/v1/workspaces/{}", ws2.id), None)
        .await
        .unwrap();
    assert_eq!(del_st, 200, "{del_raw}");
    assert!(h
        .state
        .store
        .list_schedule_rule_states(Some(&ws2.id))
        .await
        .unwrap()
        .is_empty());
    assert!(h
        .state
        .store
        .list_workflow_autorun_states(Some(&ws2.id))
        .await
        .unwrap()
        .is_empty());

    h.state.shutdown().await;
}

#[tokio::test]
async fn has_inflight_run_ignores_debug_and_eval_while_blocking_production() {
    let h = AutorunTestHarness::new(local_dt(2026, 12, 28, 10, 0, 0)).await;
    h.save_workflow(
        "inflight_wf",
        r#"---
name: inflight_wf
schedule:
  every: "10s"
  enabled: true
steps:
  - id: done
    type: end
---

## done
ok
"#,
    )
    .await;

    assert!(matches!(
        h.state.autorun.tick().await.outcome_for("starter", "inflight_wf"),
        Some(ScheduleTickOutcome::SeededClock { .. })
    ));

    let now_iso = h.clock.now_utc().to_rfc3339();
    for (tid, kind) in [("trc_dbg_inflight", "debug"), ("trc_eval_inflight", "eval")] {
        h.state
            .store
            .insert_run(&RunRecord {
                trace_id: tid.to_string(),
                session_id: format!("sess_{tid}"),
                workspace_id: "starter".to_string(),
                workspace_name: "Starter Workspace".to_string(),
                workflow_name: "inflight_wf".to_string(),
                source: kind.to_string(),
                origin: RunOrigin::new(kind, None),
                actor: Default::default(),
                parent_trace_id: None,
                conversation_key: None,
                conversation_owner: None,
                status: RunStatus::WaitingApproval,
                input_json: json!({}),
                final_output: None,
                error: None,
                total_tokens: Default::default(),
                latency_ms: 0,
                started_at: now_iso.clone(),
                finished_at: None,
                recovery_events: Vec::new(),
            })
            .await
            .unwrap();
    }
    // Also insert an inflight child `workflow_call` run whose parent is the `eval` run.
    h.state
        .store
        .insert_run(&RunRecord {
            trace_id: "trc_eval_child".to_string(),
            session_id: "sess_eval_child".to_string(),
            workspace_id: "starter".to_string(),
            workspace_name: "Starter Workspace".to_string(),
            workflow_name: "inflight_wf".to_string(),
            source: "workflow_call".to_string(),
            origin: RunOrigin::new("workflow_call", None),
            actor: Default::default(),
            parent_trace_id: Some("trc_eval_inflight".to_string()),
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Running,
            input_json: json!({}),
            final_output: None,
            error: None,
            total_tokens: Default::default(),
            latency_ms: 0,
            started_at: now_iso.clone(),
            finished_at: None,
            recovery_events: Vec::new(),
        })
        .await
        .unwrap();

    assert!(
        !h.state
            .store
            .has_inflight_run("starter", "inflight_wf")
            .await
            .unwrap(),
        "debug, eval, and eval-child runs must NOT count as inflight production runs"
    );

    h.clock.advance(Duration::from_secs(11));
    let t_launch = h.state.autorun.tick().await;
    let launched_tid = match t_launch.outcome_for("starter", "inflight_wf") {
        Some(ScheduleTickOutcome::Launched { trace_id, .. }) => trace_id.clone(),
        other => panic!("expected Launched despite paused debug/eval runs, got {other:?}"),
    };
    assert_eq!(h.wait_run_finished(&launched_tid).await.status, RunStatus::Completed);

    // A production `manual` WaitingApproval run DOES block scheduled launch as `SkippedInflight`.
    h.state
        .store
        .insert_run(&RunRecord {
            trace_id: "trc_manual_inflight".to_string(),
            session_id: "sess_manual_inflight".to_string(),
            workspace_id: "starter".to_string(),
            workspace_name: "Starter Workspace".to_string(),
            workflow_name: "inflight_wf".to_string(),
            source: "manual".to_string(),
            origin: RunOrigin::new("manual", None),
            actor: Default::default(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::WaitingApproval,
            input_json: json!({}),
            final_output: None,
            error: None,
            total_tokens: Default::default(),
            latency_ms: 0,
            started_at: h.clock.now_utc().to_rfc3339(),
            finished_at: None,
            recovery_events: Vec::new(),
        })
        .await
        .unwrap();
    assert!(h
        .state
        .store
        .has_inflight_run("starter", "inflight_wf")
        .await
        .unwrap());
    h.clock.advance(Duration::from_secs(11));
    assert!(matches!(
        h.state.autorun.tick().await.outcome_for("starter", "inflight_wf"),
        Some(ScheduleTickOutcome::SkippedInflight { .. })
    ));

    h.state.shutdown().await;
}

#[tokio::test]
async fn scheduler_launch_failed_records_skip_reason_and_project_timing_after_resume() {
    let h = AutorunTestHarness::new(local_dt(2026, 12, 28, 9, 0, 0)).await;

    // `fail_launch_wf` passes static `check_workflow` but fails `validate_run_input` in `launch_autorun`.
    h.save_workflow(
        "fail_launch_wf",
        r#"---
name: fail_launch_wf
schedule:
  every: "10s"
  enabled: true
input_schema:
  type: object
  required: [must_provide]
  properties:
    must_provide:
      type: string
steps:
  - id: done
    type: end
---

## done
{{input.must_provide}}
"#,
    )
    .await;

    h.save_workflow(
        "resume_hourly",
        r#"---
name: resume_hourly
schedule:
  every: "1h"
  enabled: true
triggers:
  - id: hook_res
    type: webhook
    secret: "inline-secret"
steps:
  - id: done
    type: end
---

## done
ok
"#,
    )
    .await;

    h.save_workflow(
        "multi_rule_wf",
        r#"---
name: multi_rule_wf
schedule:
  enabled: true
  rules:
    - window: "08:00-11:00"
      every: "10m"
    - window: "11:00-18:00"
      every: "1h"
steps:
  - id: done
    type: end
---

## done
ok
"#,
    )
    .await;

    // Tick 1 seeds all three.
    h.state.autorun.tick().await;
    h.clock.advance(Duration::from_secs(11));

    // Tick 2: `fail_launch_wf` returns `LaunchFailed` and sets `last_skip_reason` in `list_schedules`.
    let t2 = h.state.autorun.tick().await;
    match t2.outcome_for("starter", "fail_launch_wf") {
        Some(ScheduleTickOutcome::LaunchFailed { error, .. }) => {
            assert!(
                error.contains("must_provide"),
                "expected missing required input error, got {error}"
            );
        }
        other => panic!("expected LaunchFailed, got {other:?}"),
    }
    let scheds_after_fail = h.state.autorun.list_schedules(Some("starter")).await.unwrap();
    let fail_item = scheds_after_fail
        .iter()
        .find(|s| s.workflow_name == "fail_launch_wf")
        .unwrap();
    assert!(
        fail_item
            .last_skip_reason
            .as_deref()
            .unwrap_or("")
            .contains("must_provide"),
        "LaunchFailed must record last_skip_reason, got {:?}",
        fail_item.last_skip_reason
    );

    // Child subworkflow `on_run_finished` must NOT clear `last_skip_reason`, while trimmed mixed-case
    // top-level `"  Manual  "` Completed run MUST clear it.
    h.state
        .autorun
        .on_run_finished(&RunRecord {
            trace_id: "trc_child_manual".to_string(),
            session_id: "sess_child".to_string(),
            workspace_id: "starter".to_string(),
            workspace_name: "Starter Workspace".to_string(),
            workflow_name: "fail_launch_wf".to_string(),
            source: "manual".to_string(),
            origin: RunOrigin::new("manual", None),
            actor: Default::default(),
            parent_trace_id: Some("trc_parent".to_string()),
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Completed,
            input_json: json!({}),
            final_output: None,
            error: None,
            total_tokens: Default::default(),
            latency_ms: 1,
            started_at: h.clock.now_utc().to_rfc3339(),
            finished_at: Some(h.clock.now_utc().to_rfc3339()),
            recovery_events: Vec::new(),
        })
        .await;
    let still_skipped = h.state.autorun.list_schedules(Some("starter")).await.unwrap();
    assert!(still_skipped
        .iter()
        .find(|s| s.workflow_name == "fail_launch_wf")
        .unwrap()
        .last_skip_reason
        .is_some());

    h.state
        .autorun
        .on_run_finished(&RunRecord {
            trace_id: "trc_top_manual_trim".to_string(),
            session_id: "sess_top".to_string(),
            workspace_id: "starter".to_string(),
            workspace_name: "Starter Workspace".to_string(),
            workflow_name: "fail_launch_wf".to_string(),
            source: "api".to_string(),
            origin: RunOrigin::new("  Manual  ", None),
            actor: Default::default(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Completed,
            input_json: json!({}),
            final_output: None,
            error: None,
            total_tokens: Default::default(),
            latency_ms: 1,
            started_at: h.clock.now_utc().to_rfc3339(),
            finished_at: Some(h.clock.now_utc().to_rfc3339()),
            recovery_events: Vec::new(),
        })
        .await;
    let cleared_skip = h.state.autorun.list_schedules(Some("starter")).await.unwrap();
    assert_eq!(
        cleared_skip
            .iter()
            .find(|s| s.workflow_name == "fail_launch_wf")
            .unwrap()
            .last_skip_reason,
        None
    );

    // `project_schedule_timing` after `resume_workflow`:
    // Insert a 2-hour-old run, mark `resume_hourly` suspended, jump clock to 11:00:11, resume,
    // and assert `next_run_at` predicts `now + 1h` (NOT an immediate fire from `latest_run_started_at`).
    let old_ts = h.clock.now_utc().to_rfc3339();
    for i in 1..=3 {
        let rec = RunRecord {
            trace_id: format!("trc_res_fail_{i}"),
            session_id: format!("sess_res_{i}"),
            workspace_id: "starter".to_string(),
            workspace_name: "Starter Workspace".to_string(),
            workflow_name: "resume_hourly".to_string(),
            source: "schedule".to_string(),
            origin: RunOrigin::new("schedule", None),
            actor: Default::default(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Failed,
            input_json: json!({}),
            final_output: None,
            error: Some("err".to_string()),
            total_tokens: Default::default(),
            latency_ms: 1,
            started_at: old_ts.clone(),
            finished_at: Some(old_ts.clone()),
            recovery_events: Vec::new(),
        };
        h.state.store.insert_run(&rec).await.unwrap();
        h.state
            .store
            .apply_run_terminal_autorun_transition_at(&rec, h.clock.now_utc())
            .await
            .unwrap();
    }
    assert!(h
        .state
        .store
        .is_autorun_suspended("starter", "resume_hourly")
        .await
        .unwrap());

    h.clock.set_wall_clock(local_dt(2026, 12, 28, 11, 0, 11));
    h.state
        .autorun
        .resume_workflow("starter", "resume_hourly")
        .await
        .unwrap();

    let expected_at_resume = (h.clock.now_local() + chrono::Duration::hours(1))
        .with_timezone(&chrono::Utc)
        .to_rfc3339();
    let scheds_after_resume = h.state.autorun.list_schedules(Some("starter")).await.unwrap();
    let res_item = scheds_after_resume
        .iter()
        .find(|s| s.workflow_name == "resume_hourly")
        .unwrap();
    assert_eq!(
        res_item.next_run_at.as_deref(),
        Some(expected_at_resume.as_str()),
        "resumed every:1h workflow must predict now + 1h, not an immediate fire"
    );

    // Multi-rule isolation: rule 0 (`08:00-11:00`) has a persisted `schedule_rule_state`,
    // while rule 1 (`11:00-18:00`, `every: 1h`) is now active with NO persisted row yet.
    // `project_schedule_timing` must NOT fall back to rule 0's persisted timestamp.
    let multi_item = scheds_after_resume
        .iter()
        .find(|s| s.workflow_name == "multi_rule_wf")
        .unwrap();
    assert_eq!(multi_item.active_rule_index, Some(1));
    assert_eq!(
        multi_item.next_run_at.as_deref(),
        Some(expected_at_resume.as_str()),
        "active rule 1 must not borrow rule 0's persisted schedule_rule_state"
    );

    // 5 seconds later, `tick()` seeds `resume_hourly` and `next_run_at` advances smoothly by 5s.
    h.clock.advance(Duration::from_secs(5));
    let t_seed_again = h.state.autorun.tick().await;
    assert!(matches!(
        t_seed_again.outcome_for("starter", "resume_hourly"),
        Some(ScheduleTickOutcome::SeededClock { .. })
    ));
    let expected_after_seed = (h.clock.now_local() + chrono::Duration::hours(1))
        .with_timezone(&chrono::Utc)
        .to_rfc3339();
    let scheds_after_seed = h.state.autorun.list_schedules(Some("starter")).await.unwrap();
    assert_eq!(
        scheds_after_seed
            .iter()
            .find(|s| s.workflow_name == "resume_hourly")
            .unwrap()
            .next_run_at
            .as_deref(),
        Some(expected_after_seed.as_str())
    );

    h.state.shutdown().await;
}

#[tokio::test]
async fn prepare_workflow_ignores_sibling_test_yaml_and_clock_propagates_to_routes_and_preflight() {
    let h = AutorunTestHarness::new(local_dt(2026, 12, 28, 14, 0, 0)).await;
    h.save_workflow(
        "prod_bad_test",
        r#"---
name: prod_bad_test
token_budget:
  window: "1h"
  max_tokens: 100
steps:
  - id: done
    type: end
---

## done
ok
"#,
    )
    .await;

    // Write a broken sibling `.test.yaml` referencing an unknown tool so `get_workflow_detail` reports an error.
    let starter_path = std::path::PathBuf::from(
        h.state
            .ensure_runtime("starter")
            .await
            .unwrap()
            .workspace
            .path
            .clone(),
    );
    std::fs::write(
        starter_path.join("workflows/prod_bad_test.test.yaml"),
        r#"workflow: prod_bad_test
cases:
  - name: broken_mock
    input: {}
    mocks:
      tools:
        nonexistent_test_tool:
          output: {}
    expect:
      status: completed
"#,
    )
    .unwrap();

    let detail = h
        .state
        .get_workflow_detail("starter", "prod_bad_test")
        .await
        .unwrap();
    assert!(
        detail
            .diagnostics
            .iter()
            .any(|d| d.severity == marklet_core::config::workflow::DiagnosticSeverity::Error),
        "expected sibling .test.yaml error in get_workflow_detail: {:?}",
        detail.diagnostics
    );

    // Production run still succeeds via `prepare_workflow` (`check_workflow` isolates sibling `.test.yaml`).
    let prod_run = h
        .state
        .start_run(marklet_daemon::StartRunRequest {
            workspace_id: "starter".to_string(),
            workflow_name: "prod_bad_test".to_string(),
            input: json!({}),
            session_id: None,
            source: "manual".to_string(),
            origin: Some(RunOrigin::new("manual", None)),
            actor: None,
            conversation: None,
        })
        .await
        .expect("production run must not fail due to sibling .test.yaml errors");
    assert_eq!(h.wait_run_finished(&prod_run.trace_id).await.status, RunStatus::Completed);

    // `start_run_internal` passes `ManualClock` via `.preflight_at(...)`.
    let now_utc = h.clock.now_utc();
    h.state
        .store
        .insert_run(&RunRecord {
            trace_id: "trc_preflight_budget".to_string(),
            session_id: "sess_pb".to_string(),
            workspace_id: "starter".to_string(),
            workspace_name: "Starter Workspace".to_string(),
            workflow_name: "prod_bad_test".to_string(),
            source: "manual".to_string(),
            origin: RunOrigin::new("manual", None),
            actor: Default::default(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Completed,
            input_json: json!({}),
            final_output: Some("ok".to_string()),
            error: None,
            total_tokens: marklet_core::llm::TokenUsage {
                prompt_tokens: 120,
                completion_tokens: 30,
                total_tokens: 150,
                cached_prompt_tokens: 0,
                reasoning_tokens: 0,
                estimated: false,
            },
            latency_ms: 1,
            started_at: now_utc.to_rfc3339(),
            finished_at: Some(now_utc.to_rfc3339()),
            recovery_events: Vec::new(),
        })
        .await
        .unwrap();

    let blocked = h
        .state
        .start_run(marklet_daemon::StartRunRequest {
            workspace_id: "starter".to_string(),
            workflow_name: "prod_bad_test".to_string(),
            input: json!({}),
            session_id: None,
            source: "manual".to_string(),
            origin: Some(RunOrigin::new("manual", None)),
            actor: None,
            conversation: None,
        })
        .await
        .unwrap_err();
    assert!(
        blocked.contains("Token budget exceeded"),
        "start_run_internal must use ManualClock preflight_at: {blocked}"
    );

    // `POST /api/v1/schedules/preview` uses `state.autorun.clock().now_local()` (2026-12-28).
    let (prev_st, prev_raw) = h
        .state
        .in_process_request(
            "POST",
            "/api/v1/schedules/preview",
            Some(
                json!({
                    "schedule": { "cron": "0 15 * * *", "enabled": true },
                    "count": 1
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(prev_st, 200, "{prev_raw}");
    let prev_json: serde_json::Value = serde_json::from_str(&prev_raw).unwrap();
    let expected_preview = local_dt(2026, 12, 28, 15, 0, 0)
        .with_timezone(&chrono::Utc)
        .to_rfc3339();
    assert_eq!(
        prev_json["upcoming_runs"][0]["fire_at"].as_str(),
        Some(expected_preview.as_str())
    );

    h.state.shutdown().await;
}

struct StaleRaceProbe {
    interfaces: std::sync::RwLock<Vec<LocalNetInterface>>,
    in_probe_notify: Arc<tokio::sync::Notify>,
    resume_probe_notify: Arc<tokio::sync::Notify>,
    pause_first: std::sync::atomic::AtomicBool,
}

impl NetworkProbePort for StaleRaceProbe {
    fn list_interfaces(&self) -> Vec<LocalNetInterface> {
        let mut items = self.interfaces.read().unwrap().clone();
        items.sort_by(|a, b| a.name.cmp(&b.name).then(a.ip.cmp(&b.ip)));
        items
    }

    fn probe_target<'a>(
        &'a self,
        _target: &'a str,
        _timeout: Duration,
        _allowed_non_vpn_interfaces: Option<&'a [LocalNetInterface]>,
    ) -> BoxProbeFuture<'a, SingleProbeOutcome> {
        Box::pin(async move {
            if self
                .pause_first
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                self.in_probe_notify.notify_one();
                self.resume_probe_notify.notified().await;
            }
            SingleProbeOutcome {
                ok: false,
                status_code: Some(503),
                latency_ms: 1,
                detail: "HTTP 503".to_string(),
                outbound_ip: Some("10.20.1.1".parse().unwrap()),
            }
        })
    }
}

#[tokio::test]
async fn stale_inflight_network_probe_does_not_overwrite_fresher_interface_cache() {
    let home = TempDir::new().unwrap();
    let iface_old = LocalNetInterface {
        name: "en0".to_string(),
        ip: "10.20.1.1".parse().unwrap(),
        is_vpn: false,
    };
    let iface_new = LocalNetInterface {
        name: "en1".to_string(),
        ip: "192.168.1.2".parse().unwrap(),
        is_vpn: false,
    };
    let in_probe_notify = Arc::new(tokio::sync::Notify::new());
    let resume_probe_notify = Arc::new(tokio::sync::Notify::new());
    let probe = Arc::new(StaleRaceProbe {
        interfaces: std::sync::RwLock::new(vec![iface_old.clone()]),
        in_probe_notify: in_probe_notify.clone(),
        resume_probe_notify: resume_probe_notify.clone(),
        pause_first: std::sync::atomic::AtomicBool::new(false),
    });
    let clock = ManualClock::new(local_dt(2026, 12, 28, 9, 0, 0));
    let state = DaemonState::initialize_with_autorun(
        DaemonConfig {
            marklet_home: home.path().to_path_buf(),
            host: "127.0.0.1".to_string(),
            port: 0,
            approval_timeout_ms: 10_000,
        },
        probe.clone(),
        clock.clone(),
        AutorunLoops {
            scheduler: false,
            file_watcher: false,
        },
    )
    .await
    .unwrap();

    state
        .autorun
        .upsert_network_profile(
            None,
            "office",
            NetworkProfileEntry {
                label: None,
                cidrs: vec!["10.20.0.0/16".to_string()],
                probes: vec!["https://intra.corp.internal/health".to_string()],
                exclude_vpn: false,
            },
        )
        .await
        .unwrap();
    state
        .save_workflow(
            "starter",
            "net_race",
            r#"---
name: net_race
schedule:
  cron: "0 9 * * *"
  catch_up: true
  network: [office]
steps:
  - id: done
    type: end
---

## done
ok
"#,
        )
        .await
        .unwrap();

    // Advance past 30s TTL after `upsert_network_profile`'s initial overview probe,
    // then arm `pause_first` before starting slow tick 1 on `iface_old`.
    clock.advance(Duration::from_secs(31));
    probe
        .pause_first
        .store(true, std::sync::atomic::Ordering::SeqCst);

    // Start slow tick 1 on `iface_old` (pauses inside `probe_target`).
    let state_c = state.clone();
    let tick1 = tokio::spawn(async move { state_c.autorun.tick().await });
    in_probe_notify.notified().await;

    // Switch interfaces to `iface_new` (CIDR mismatch -> cached immediately as Waiting with 0 probe calls)
    // and run tick 2 while tick 1 is still in-flight.
    *probe.interfaces.write().unwrap() = vec![iface_new.clone()];
    let t2 = state.autorun.tick().await;
    assert_eq!(t2.network_cache_misses, 1);

    // Let slow tick 1 finish; it MUST NOT overwrite `iface_new` cache with `iface_old`!
    resume_probe_notify.notify_one();
    let _ = tick1.await.unwrap();

    let t3 = state.autorun.tick().await;
    assert_eq!(
        t3.network_cache_hits, 1,
        "fresher iface_new cache must remain warm after stale probe completes"
    );
    assert_eq!(t3.network_cache_misses, 0);

    state.shutdown().await;
}

#[tokio::test]
async fn config_edit_and_external_fs_changes_reconcile_skips_schedules_and_networks() {
    let h = AutorunTestHarness::new(local_dt(2026, 12, 28, 12, 0, 0)).await;
    let wf_md = r#"---
name: fs_reconcile_wf
schedule:
  every: "1h"
  catch_up: true
  enabled: true
steps:
  - id: done
    type: end
---

## done
ok
"#;
    h.save_workflow("fs_reconcile_wf", wf_md).await;

    // Raise budget skip via workspace default_token_budget = 100 (2h window) and an existing 150-token run.
    let (cfg_st, cfg_raw) = h
        .state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/workspace-config",
            Some(
                json!({
                    "default_token_budget": { "window": "2h", "max_tokens": 100 }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(cfg_st, 200, "{cfg_raw}");

    h.state.autorun.tick().await;
    let now_utc = h.clock.now_utc();
    h.state
        .store
        .insert_run(&RunRecord {
            trace_id: "trc_cfg_skip".to_string(),
            session_id: "sess_cfg".to_string(),
            workspace_id: "starter".to_string(),
            workspace_name: "Starter Workspace".to_string(),
            workflow_name: "fs_reconcile_wf".to_string(),
            source: "manual".to_string(),
            origin: RunOrigin::new("manual", None),
            actor: Default::default(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Completed,
            input_json: json!({}),
            final_output: Some("ok".to_string()),
            error: None,
            total_tokens: marklet_core::llm::TokenUsage {
                prompt_tokens: 150,
                completion_tokens: 0,
                total_tokens: 150,
                cached_prompt_tokens: 0,
                reasoning_tokens: 0,
                estimated: false,
            },
            latency_ms: 1,
            started_at: now_utc.to_rfc3339(),
            finished_at: Some(now_utc.to_rfc3339()),
            recovery_events: Vec::new(),
        })
        .await
        .unwrap();

    h.clock.advance(Duration::from_secs(3660));
    assert!(matches!(
        h.state
            .autorun
            .tick()
            .await
            .outcome_for("starter", "fs_reconcile_wf"),
        Some(ScheduleTickOutcome::SkippedTokenBudget { .. })
    ));
    assert!(h
        .state
        .autorun
        .list_schedules(Some("starter"))
        .await
        .unwrap()
        .iter()
        .find(|s| s.workflow_name == "fs_reconcile_wf")
        .unwrap()
        .last_skip_reason
        .is_some());

    // `save_workspace_time_config` raising `default_token_budget` must run
    // `WorkspaceReconciled { clear_skips: true }` and clear stale `last_skip_reason`.
    let (cfg2_st, cfg2_raw) = h
        .state
        .in_process_request(
            "PUT",
            "/api/v1/workspaces/starter/workspace-config",
            Some(
                json!({
                    "default_token_budget": { "window": "2h", "max_tokens": 10000 }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(cfg2_st, 200, "{cfg2_raw}");
    assert_eq!(
        h.state
            .autorun
            .list_schedules(Some("starter"))
            .await
            .unwrap()
            .iter()
            .find(|s| s.workflow_name == "fs_reconcile_wf")
            .unwrap()
            .last_skip_reason,
        None,
        "save_workspace_time_config must clear stale last_skip_reason"
    );

    // External FS write to `workflows/fs_reconcile_wf.md` disabling schedule triggers
    // `handle_fs_changes` -> `WorkspaceReconciled { clear_skips: false }`, clearing `schedule_rule_state`.
    let starter_path = std::path::PathBuf::from(
        h.state
            .ensure_runtime("starter")
            .await
            .unwrap()
            .workspace
            .path
            .clone(),
    );
    std::fs::write(
        starter_path.join("workflows/fs_reconcile_wf.md"),
        wf_md.replace("enabled: true", "enabled: false"),
    )
    .unwrap();
    for _ in 0..40 {
        if h.state
            .store
            .get_schedule_rule_last_fire("starter", "fs_reconcile_wf", "r0:every:3600s")
            .await
            .unwrap()
            .is_none()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        h.state
            .store
            .get_schedule_rule_last_fire("starter", "fs_reconcile_wf", "r0:every:3600s")
            .await
            .unwrap()
            .is_none(),
        "external FS edit disabling schedule must clear schedule_rule_state via handle_fs_changes"
    );

    // External FS write to `<marklet_home>/config/networks.yaml` triggers `invalidate_network_cache_and_notify`.
    h.probe.set_interfaces(vec![LocalNetInterface {
        name: "en0".to_string(),
        ip: "10.99.1.5".parse().unwrap(),
        is_vpn: false,
    }]);
    h.state
        .autorun
        .upsert_network_profile(
            None,
            "corp_fs",
            NetworkProfileEntry {
                label: None,
                cidrs: vec!["10.88.0.0/16".to_string()],
                probes: Vec::new(),
                exclude_vpn: false,
            },
        )
        .await
        .unwrap();
    h.save_workflow(
        "fs_net_wf",
        r#"---
name: fs_net_wf
schedule:
  cron: "0 12 * * *"
  catch_up: true
  network: [corp_fs]
steps:
  - id: done
    type: end
---

## done
ok
"#,
    )
    .await;
    // Reset wall clock to 12:00:00 and expire the 30s cache populated by `upsert_network_profile`
    // so `net_t1` genuinely misses, `net_t2` hits, and external `networks.yaml` edit invalidates cache.
    h.clock.set_wall_clock(local_dt(2026, 12, 28, 12, 0, 0));
    h.clock.advance_mono(Duration::from_secs(31));

    // Allow initial save_workflow FS watcher debounce (220ms) to settle before testing networks.yaml FS edit.
    tokio::time::sleep(Duration::from_millis(350)).await;

    let net_t1 = h.state.autorun.tick().await;
    assert_eq!(net_t1.network_cache_misses, 1);
    let net_t2 = h.state.autorun.tick().await;
    assert_eq!(net_t2.network_cache_hits, 1);

    let mut evt_rx = h.state.events_tx.subscribe();
    let net_yaml_path = h._home.path().join("config/networks.yaml");
    std::fs::write(
        &net_yaml_path,
        "networks:\n  corp_fs:\n    cidrs:\n      - 10.99.0.0/16\n",
    )
    .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match evt_rx.recv().await {
                Ok(RunEvent::WorkspaceChanged { workspace_id }) if workspace_id == "starter" => {
                    break;
                }
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => panic!("events_tx closed"),
            }
        }
    })
    .await
    .expect("timed out waiting for WorkspaceChanged from networks.yaml FS edit");

    let net_t3 = h.state.autorun.tick().await;
    assert_eq!(
        net_t3.network_cache_misses, 1,
        "external networks.yaml edit must invalidate NetworkEvalCache"
    );
    assert!(
        matches!(
            net_t3.outcome_for("starter", "fs_net_wf"),
            Some(ScheduleTickOutcome::Launched { .. })
        ),
        "updated CIDR in networks.yaml must allow fs_net_wf to match and launch, got {:?}",
        net_t3.outcome_for("starter", "fs_net_wf")
    );

    h.state.shutdown().await;
}

#[tokio::test]
async fn scheduler_launches_due_workflows_concurrently_without_sequential_mcp_blocking() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::net::TcpListener;

    // Bind two HTTP listeners: close connections immediately during `reload_workspace`
    // so setup is instant, then switch to stalling open so `reconnect_offline_mcp_for_workflow`
    // hits its 5s timeout per workflow during `tick()`.
    let stall_mode = Arc::new(AtomicBool::new(false));
    let l1 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let p1 = l1.local_addr().unwrap().port();
    let l2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let p2 = l2.local_addr().unwrap().port();
    for listener in [l1, l2] {
        let stall = stall_mode.clone();
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((sock, _)) = listener.accept().await {
                if stall.load(Ordering::SeqCst) {
                    held.push(sock);
                }
            }
        });
    }

    let h = AutorunTestHarness::new(local_dt(2026, 12, 28, 16, 0, 0)).await;
    let starter_path = std::path::PathBuf::from(
        h.state
            .ensure_runtime("starter")
            .await
            .unwrap()
            .workspace
            .path
            .clone(),
    );
    std::fs::write(
        starter_path.join("config/tools.yaml"),
        format!(
            r#"tools: []
mcp_servers:
  - name: slow_mcp_1
    transport: streamable_http
    url: "http://127.0.0.1:{p1}/mcp"
    timeout_ms: 8000
  - name: slow_mcp_2
    transport: streamable_http
    url: "http://127.0.0.1:{p2}/mcp"
    timeout_ms: 8000
"#
        ),
    )
    .unwrap();
    h.state.reload_workspace("starter").await.unwrap();

    for (wf_name, srv_name) in [("conc_wf_1", "slow_mcp_1"), ("conc_wf_2", "slow_mcp_2")] {
        h.save_workflow(
            wf_name,
            &format!(
                r#"---
name: {wf_name}
model: mock-smart
schedule:
  every: "10s"
  enabled: true
steps:
  - id: ask
    type: llm
    terminal: true
    tools: ["{srv_name}.*"]
---

## ask
ok
"#
            ),
        )
        .await;
    }

    // Tick 1 seeds both.
    h.state.autorun.tick().await;
    h.clock.advance(Duration::from_secs(11));

    // Arm stall mode so both offline MCP reconnects take 5s each.
    // Tick 2 launches both concurrently: 2 * 5s sequentially would take >= 10s;
    // concurrent `join_all` completes around ~5s (assert < 8.5s).
    stall_mode.store(true, Ordering::SeqCst);
    let start = std::time::Instant::now();
    let t2 = h.state.autorun.tick().await;
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_secs_f64(8.5),
        "expected concurrent 5s MCP timeouts (< 8.5s), took {elapsed:?}"
    );
    assert!(matches!(
        t2.outcome_for("starter", "conc_wf_1"),
        Some(ScheduleTickOutcome::Launched { .. })
    ));
    assert!(matches!(
        t2.outcome_for("starter", "conc_wf_2"),
        Some(ScheduleTickOutcome::Launched { .. })
    ));

    h.state.shutdown().await;
}

#[tokio::test]
async fn autorun_shutdown_stops_spawned_loops_and_blocks_subsequent_start() {
    let home = TempDir::new().unwrap();
    let probe = Arc::new(InMemoryNetworkProbe::default());
    let clock = ManualClock::new(local_dt(2026, 12, 28, 17, 0, 0));
    let state = DaemonState::initialize_with_autorun(
        DaemonConfig {
            marklet_home: home.path().to_path_buf(),
            host: "127.0.0.1".to_string(),
            port: 0,
            approval_timeout_ms: 10_000,
        },
        probe,
        clock,
        AutorunLoops {
            scheduler: true,
            file_watcher: true,
        },
    )
    .await
    .unwrap();

    let starter_path = std::path::PathBuf::from(
        state
            .ensure_runtime("starter")
            .await
            .unwrap()
            .workspace
            .path
            .clone(),
    );
    let inbox = starter_path.join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();

    state
        .save_workflow(
            "starter",
            "watch_shutdown",
            r#"---
name: watch_shutdown
triggers:
  - id: fw
    type: file_watch
    paths: ["inbox/*.txt"]
    debounce_ms: 50
steps:
  - id: done
    type: end
---

## done
ok
"#,
        )
        .await
        .unwrap();

    // While running, dropping a file triggers a run.
    let mut rx = state.events_tx.subscribe();
    std::fs::write(inbox.join("before.txt"), "hello").unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match rx.recv().await {
                Ok(RunEvent::RunFinished { run, .. })
                    if run.workflow_name == "watch_shutdown" =>
                {
                    break;
                }
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => panic!("events_tx closed"),
            }
        }
    })
    .await
    .expect("expected file_watch run before shutdown");

    // Shut down AutorunEngine loops; watcher must stop and subsequent `start()` must be ignored.
    state.autorun.shutdown().await;
    state
        .autorun
        .start(AutorunLoops {
            scheduler: true,
            file_watcher: true,
        })
        .await;

    std::fs::write(inbox.join("after.txt"), "world").unwrap();
    tokio::time::sleep(Duration::from_millis(250)).await;
    let runs = state
        .store
        .list_runs_with_filter(&marklet_core::store::turso::RunListFilter {
            workspace_id: Some("starter"),
            workflow_name: Some("watch_shutdown"),
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        runs.len(),
        1,
        "shutdown must stop file_watcher loop and prevent subsequent start() from relaunching"
    );

    state.shutdown().await;
}
