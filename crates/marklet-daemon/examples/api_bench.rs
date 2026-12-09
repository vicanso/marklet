use std::time::Instant;

use chrono::{Duration as ChronoDuration, Utc};
use marklet_core::config::actors::Actor;
use marklet_core::engine::events::{RunOrigin, RunRecord, RunStatus, StepExecutionRecord};
use marklet_core::llm::TokenUsage;
use marklet_daemon::{DaemonConfig, DaemonState};
use serde_json::json;
use tempfile::TempDir;

fn stats_ms(samples: &[f64]) -> (f64, f64, f64) {
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let p50 = sorted[sorted.len() / 2];
    let p95_idx = ((sorted.len() * 95) / 100).min(sorted.len() - 1);
    let p95 = sorted[p95_idx];
    let mean = sorted.iter().sum::<f64>() / sorted.len() as f64;
    (p50, p95, mean)
}

fn elapsed_ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

#[tokio::main]
async fn main() {
    let home = TempDir::new().expect("tempdir");
    unsafe {
        std::env::set_var("MARKLET_HOME", home.path());
    }

    let t_init = Instant::now();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon init");
    let init_ms = elapsed_ms(t_init);

    let now = Utc::now();
    for i in 0..200usize {
        let is_patrol = i < 120;
        let ts = (now - ChronoDuration::minutes((i * 15) as i64)).to_rfc3339();
        let tid = format!("trc_api_bench_{i:04}");
        let tok = if is_patrol { 0 } else { 180 };
        let run = RunRecord {
            trace_id: tid.clone(),
            session_id: format!("sess_api_{}", i / 2),
            workspace_id: "starter".into(),
            workspace_name: "Starter Workspace".into(),
            workflow_name: "after_sale_qa".into(),
            source: if is_patrol { "schedule" } else { "studio" }.into(),
            origin: if is_patrol {
                RunOrigin {
                    kind: "schedule".into(),
                    trigger_id: Some("sched_bench".into()),
                    catch_up: false,
                }
            } else {
                RunOrigin::from_source("studio")
            },
            actor: Actor::local(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Completed,
            input_json: json!({ "q": format!("question {i}") }),
            final_output: Some("ok".into()),
            error: None,
            total_tokens: TokenUsage {
                prompt_tokens: if is_patrol { 0 } else { 120 },
                completion_tokens: if is_patrol { 0 } else { 60 },
                total_tokens: tok,
                ..Default::default()
            },
            latency_ms: 35,
            started_at: ts.clone(),
            finished_at: Some(ts.clone()),
            recovery_events: Vec::new(),
        };
        state.store.insert_run(&run).await.expect("insert run");
        for s_idx in 0..3usize {
            let step = StepExecutionRecord {
                id: 0,
                trace_id: tid.clone(),
                step_index: s_idx,
                step_id: format!("step_{s_idx}"),
                step_type: if !is_patrol && s_idx == 0 { "llm" } else { "tool" }.into(),
                status: RunStatus::Completed,
                model: (!is_patrol && s_idx == 0).then(|| "gpt-bench".into()),
                input_summary: "in".into(),
                output_text: "out".into(),
                output_json: None,
                tool_calls: Vec::new(),
                citations: Vec::new(),
                branch_decision: None,
                token_usage: if !is_patrol && s_idx == 0 {
                    TokenUsage {
                        prompt_tokens: 120,
                        completion_tokens: 60,
                        total_tokens: 180,
                        ..Default::default()
                    }
                } else {
                    TokenUsage::default()
                },
                reasoning_text: None,
                attempts: 1,
                latency_ms: 8,
                error: None,
                started_at: ts.clone(),
                finished_at: Some(ts.clone()),
                parallel_group: None,
            };
            state.store.insert_step(&step).await.expect("insert step");
        }
    }

    println!("=== Marklet Daemon In-Process API Release Benchmarks (init={init_ms:.2}ms, seeded=200 runs / 600 steps) ===");
    let routes = [
        ("health", "/api/v1/health"),
        ("workflows", "/api/v1/workspaces/starter/workflows"),
        ("stats_7d", "/api/v1/stats?workspace_id=starter&range=7d"),
        ("runs_default", "/api/v1/runs?workspace_id=starter&limit=50"),
        (
            "sessions_hide_empty",
            "/api/v1/sessions?workspace_id=starter&limit=50&top_level=true&hide_empty=true",
        ),
        (
            "knowledge_gaps_30d",
            "/api/v1/workspaces/starter/knowledge-gaps?days=30",
        ),
        ("schedules", "/api/v1/schedules?workspace_id=starter"),
    ];

    for (label, path) in routes {
        let t0 = Instant::now();
        let (status, _) = state
            .in_process_request("GET", path, None)
            .await
            .expect("cold api request");
        let cold_ms = elapsed_ms(t0);
        assert_eq!(status, 200, "route {path} returned {status}");

        let mut samples = Vec::with_capacity(50);
        for _ in 0..50 {
            let t = Instant::now();
            let (st, _) = state
                .in_process_request("GET", path, None)
                .await
                .expect("warm api request");
            let ms = elapsed_ms(t);
            assert_eq!(st, 200, "route {path} returned {st}");
            samples.push(ms);
        }
        let (p50, p95, mean) = stats_ms(&samples);
        println!(
            "  [{label:<20}] cold={cold_ms:.3}ms | warm_p50={p50:.3}ms warm_p95={p95:.3}ms warm_mean={mean:.3}ms"
        );
    }

    state.shutdown().await;
}
