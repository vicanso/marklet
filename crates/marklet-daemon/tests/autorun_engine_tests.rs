use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::{Local, NaiveDate, TimeZone};
use marklet_core::config::networks::{LocalNetInterface, NetworkProfileEntry};
use marklet_core::engine::events::{RunEvent, RunStatus};
use serde_json::json;
use tempfile::TempDir;

use marklet_daemon::{
    AutorunClock, AutorunError, AutorunLoops, DaemonConfig, DaemonState, FileWatchPayload,
    InMemoryNetworkProbe, ManualClock, NetworkSkipClockAction, ProblemWorkflowKind,
    ScheduleNetworkStatus, ScheduleTickOutcome, TriggerRequest, WebhookPayload,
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
