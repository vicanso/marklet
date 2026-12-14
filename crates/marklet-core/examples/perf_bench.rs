use std::collections::BTreeMap;
use std::hint::black_box;
use std::path::PathBuf;
use std::time::Instant;

use chrono::{Duration as ChronoDuration, Utc};
use serde_json::{json, Value};
use tempfile::TempDir;

use marklet_core::config::actors::Actor;
use marklet_core::config::connections::parse_connections_yaml;
use marklet_core::config::schema_cache::cached_validator;
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::template::{
    render_string_with_scope, RunContext, StepOutputValue, TemplateScope,
};
use marklet_core::config::tools::{parse_tools_yaml, ToolConfig, TsRuntime};
use marklet_core::engine::events::{
    RunOrigin, RunRecord, RunStatus, StepExecutionRecord,
};
use marklet_core::llm::TokenUsage;
use marklet_core::panels::transform_tsx_to_ts;
use marklet_core::registry::connections::knowledge::index::{
    CachedKnowledgeIndex, IndexedChunk, PersistedIndex,
};
use marklet_core::registry::connections::knowledge::search::{rank_cached_chunks, rank_chunks};
use marklet_core::registry::connections::sql::execute_sql_tool;
use marklet_core::registry::ts::execute_ts_tool;
use marklet_core::registry::ts_strip::strip_typescript_module;
use marklet_core::store::turso::{RunListFilter, TursoStore, WorkspaceRecord};

fn stats_ms(samples: &[f64]) -> (f64, f64, f64) {
    if samples.is_empty() {
        return (0.0, 0.0, 0.0);
    }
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

fn bench_tsx_transform() {
    let base = r#"
import { signal, effect, For, Show } from "marklet:ui";

interface Item { id: string; title: string; count: number }

export default function BenchPanel(props: { initial: Item[] }) {
  const [items, setItems] = signal<Item[]>(props.initial);
  const [showAll, setShowAll] = signal<boolean>(true);
  effect(() => { if (items().length < 0) setShowAll(false); });
  return (
    <Column gap={8} padding={12}>
      <Text size="lg">{"Panel"}</Text>
      <Show when={showAll()}>
        <For each={items()}>
          {(it) => <Row key={it.id}><Text>{it.title}</Text></Row>}
        </For>
      </Show>
      <Button onClick={() => setItems([])}>{"Clear"}</Button>
    </Column>
  );
}
"#;
    let cold_samples: Vec<f64> = (0..50)
        .map(|i| {
            let src = format!("{base}\n// unique_bench_iter_{i}");
            let t = Instant::now();
            let res = transform_tsx_to_ts(&src).expect("tsx transform cold");
            black_box(res);
            elapsed_ms(t)
        })
        .collect();
    let warm_samples: Vec<f64> = (0..200)
        .map(|_| {
            let t = Instant::now();
            let res = transform_tsx_to_ts(base).expect("tsx transform warm");
            black_box(res);
            elapsed_ms(t)
        })
        .collect();
    let (_, _, cold_mean) = stats_ms(&cold_samples);
    let (warm_p50, warm_p95, warm_mean) = stats_ms(&warm_samples);
    println!(
        "  [tsx_transform]     cold_mean={cold_mean:.4}ms | warm_p50={warm_p50:.4}ms warm_p95={warm_p95:.4}ms warm_mean={warm_mean:.4}ms | speedup={:.1}x",
        cold_mean / warm_mean.max(1e-6)
    );
}

fn bench_ts_strip() {
    let base = r#"
export interface QueryInput { symbol: string; days: number }
export type QueryOutput = { count: number; items: Array<{ k: string; v: number }> };

function normalizeTag(raw: string): string {
  return raw.trim().toUpperCase();
}

export default async function main(input: QueryInput): Promise<QueryOutput> {
  const tag: string = normalizeTag(input.symbol);
  const items: Array<{ k: string; v: number }> = [{ k: tag, v: input.days }];
  return { count: items.length, items };
}
"#;
    let cold_samples: Vec<f64> = (0..50)
        .map(|i| {
            let src = format!("{base}\n// strip_iter_{i}");
            let t = Instant::now();
            let res = strip_typescript_module(&src).expect("ts strip cold");
            black_box(res);
            elapsed_ms(t)
        })
        .collect();
    let warm_samples: Vec<f64> = (0..200)
        .map(|_| {
            let t = Instant::now();
            let res = strip_typescript_module(base).expect("ts strip warm");
            black_box(res);
            elapsed_ms(t)
        })
        .collect();
    let (_, _, cold_mean) = stats_ms(&cold_samples);
    let (warm_p50, warm_p95, warm_mean) = stats_ms(&warm_samples);
    println!(
        "  [ts_strip]          cold_mean={cold_mean:.4}ms | warm_p50={warm_p50:.4}ms warm_p95={warm_p95:.4}ms warm_mean={warm_mean:.4}ms | speedup={:.1}x",
        cold_mean / warm_mean.max(1e-6)
    );
}

async fn bench_quickjs_sandbox() {
    let dir = TempDir::new().expect("tempdir");
    let ws = dir.path();
    let resolver = SecretResolver::new(ws.to_path_buf(), Some(ws));
    let redactor = SecretRedactor::new();

    let mut cfg: ToolConfig = serde_yaml::from_str(
        "name: bench_ts\ntype: ts\ndescription: benchmark ts sandbox\n",
    )
    .expect("tool config");
    cfg.runtime = Some(TsRuntime::Sandbox);
    cfg.code = Some(
        r#"
import * as time from "marklet:std/time";
import * as text from "marklet:std/text";
import * as schema from "marklet:std/schema";

export default async function(input: { label: string; n: number }) {
  const truncated = text.truncateTokens(input.label, 8);
  const nowIso = time.now();
  const check = schema.validate({ type: "object", required: ["ok"] }, { ok: input.n > 0 });
  return { truncated, nowIso, valid: check.valid };
}
"#
        .to_string(),
    );

    let args = json!({ "label": "Marklet Bench Item", "n": 42 });
    let t0 = Instant::now();
    let cold = execute_ts_tool(&cfg, &args, ws, &resolver, &redactor).await;
    let cold_ms = elapsed_ms(t0);
    assert!(cold.is_ok(), "cold quickjs failed: {cold:?}");

    let mut warm_samples = Vec::with_capacity(20);
    for _ in 0..20 {
        let t = Instant::now();
        let out = execute_ts_tool(&cfg, &args, ws, &resolver, &redactor).await;
        let ms = elapsed_ms(t);
        assert!(out.is_ok(), "warm quickjs failed: {out:?}");
        warm_samples.push(ms);
    }
    let (p50, p95, mean) = stats_ms(&warm_samples);
    println!(
        "  [quickjs_sandbox]   cold={cold_ms:.3}ms | warm_p50={p50:.3}ms warm_p95={p95:.3}ms warm_mean={mean:.3}ms"
    );
}

async fn bench_sqlite_pool() {
    let dir = TempDir::new().expect("tempdir");
    let ws = dir.path();
    let db_path = ws.join("bench.sqlite");
    {
        let db = marklet_core::store::db::Builder::new_local(db_path.to_str().expect("db path"))
            .build()
            .await
            .expect("seed db");
        let conn = db.connect().expect("seed conn");
        conn.execute(
            "CREATE TABLE orders (id INTEGER PRIMARY KEY, region TEXT NOT NULL, amount INTEGER NOT NULL)",
            (),
        )
        .await
        .expect("create table");
        for i in 1..=100i64 {
            conn.execute(
                "INSERT INTO orders (id, region, amount) VALUES (?1, ?2, ?3)",
                marklet_core::store::db::params![i, if i % 2 == 0 { "north" } else { "south" }, i * 10],
            )
            .await
            .expect("insert seed row");
        }
    }

    let conn_file = parse_connections_yaml(
        r#"connections:
  - name: bench_sqlite
    kind: sql
    access: read
    driver: sqlite
    url: sqlite:bench.sqlite
    max_rows: 100
"#,
    )
    .expect("parse connections");
    let tools_file = parse_tools_yaml(
        r#"tools:
  - name: query_orders
    type: sql
    connection: bench_sqlite
    description: Benchmark SQLite SELECT
    query: "SELECT id, region, amount FROM orders WHERE id >= :min_id ORDER BY id"
"#,
        "config/tools.yaml",
    )
    .expect("parse tools");

    let resolver = SecretResolver::new(ws.to_path_buf(), Some(ws));
    let redactor = SecretRedactor::new();
    let args = json!({ "min_id": "50" });

    let t0 = Instant::now();
    let cold = execute_sql_tool(
        &tools_file.tools[0],
        Some(&conn_file.connections[0]),
        &args,
        ws,
        &resolver,
        &redactor,
    )
    .await;
    let cold_ms = elapsed_ms(t0);
    assert!(cold.is_ok(), "cold sqlite query failed: {cold:?}");

    let mut warm_samples = Vec::with_capacity(50);
    for _ in 0..50 {
        let t = Instant::now();
        let out = execute_sql_tool(
            &tools_file.tools[0],
            Some(&conn_file.connections[0]),
            &args,
            ws,
            &resolver,
            &redactor,
        )
        .await;
        let ms = elapsed_ms(t);
        assert!(out.is_ok(), "warm sqlite query failed: {out:?}");
        warm_samples.push(ms);
    }
    let (p50, p95, mean) = stats_ms(&warm_samples);
    println!(
        "  [sqlite_pool]       cold={cold_ms:.3}ms | warm_p50={p50:.3}ms warm_p95={p95:.3}ms warm_mean={mean:.3}ms"
    );
}

fn bench_knowledge_search() {
    let vocab = [
        "oauth", "token", "refresh", "gateway", "timeout", "sqlite", "index", "cache", "retry",
        "circuit", "webhook", "schedule", "network", "secret", "redact", "schema",
    ];
    let chunks: Vec<IndexedChunk> = (0..500)
        .map(|i| {
            let mut tokens = Vec::with_capacity(20);
            for k in 0..20 {
                tokens.push(vocab[(i * 7 + k * 3) % vocab.len()].to_string());
            }
            if i % 37 == 0 {
                tokens.push("oauth".into());
                tokens.push("token".into());
                tokens.push("refresh".into());
            }
            let mut emb = vec![0.0_f32; 128];
            for (d, slot) in emb.iter_mut().enumerate() {
                *slot = (((i * 13 + d * 5) % 97) as f32) / 97.0;
            }
            IndexedChunk {
                chunk_id: format!("chunk_{i:04}"),
                doc_id: format!("doc_{:03}", i / 5),
                path: format!("docs/group_{}/doc_{:03}.md", i % 5, i / 5),
                title: format!("Doc {i}"),
                updated_at: "2026-12-08T00:00:00Z".into(),
                text: format!("Synthetic knowledge chunk {i} covering {}", tokens.join(" ")),
                tokens,
                embedding: Some(emb),
            }
        })
        .collect();
    let persisted = PersistedIndex {
        version: 1,
        embedding_model: Some("bench-embed".into()),
        max_chars: 1000,
        overlap_chars: 100,
        files: BTreeMap::new(),
        chunks,
    };
    let cached = CachedKnowledgeIndex::from_persisted(persisted.clone());
    let q_vec: Vec<f32> = (0..128).map(|d| ((d % 17) as f32) / 17.0).collect();

    let baseline_ref = rank_chunks(&persisted, "oauth token refresh", Some(&q_vec), 5, None);
    let cached_ref = rank_cached_chunks(&cached, "oauth token refresh", Some(&q_vec), 5, None);
    let base_ids: Vec<&str> = baseline_ref.iter().map(|h| h.chunk.chunk_id.as_str()).collect();
    let cached_ids: Vec<&str> = cached_ref.iter().map(|h| h.chunk.chunk_id.as_str()).collect();
    assert_eq!(base_ids, cached_ids, "knowledge top-5 parity mismatch");

    let base_samples: Vec<f64> = (0..50)
        .map(|_| {
            let t = Instant::now();
            let hits = rank_chunks(&persisted, "oauth token refresh", Some(&q_vec), 5, None);
            black_box(hits.len());
            elapsed_ms(t)
        })
        .collect();
    let cached_samples: Vec<f64> = (0..50)
        .map(|_| {
            let t = Instant::now();
            let hits = rank_cached_chunks(&cached, "oauth token refresh", Some(&q_vec), 5, None);
            black_box(hits.len());
            elapsed_ms(t)
        })
        .collect();
    let (_, _, base_mean) = stats_ms(&base_samples);
    let (c_p50, c_p95, c_mean) = stats_ms(&cached_samples);
    println!(
        "  [knowledge_search]  full_scan={base_mean:.4}ms | cached_p50={c_p50:.4}ms cached_p95={c_p95:.4}ms cached_mean={c_mean:.4}ms | speedup={:.1}x",
        base_mean / c_mean.max(1e-6)
    );
}

fn bench_schema_cache() {
    let schema = json!({
        "type": "object",
        "required": ["id", "items", "meta"],
        "additionalProperties": false,
        "properties": {
            "id": { "type": "string", "minLength": 1, "maxLength": 64 },
            "count": { "type": "integer", "minimum": 0, "maximum": 10000 },
            "items": {
                "type": "array",
                "items": {
                    "type": "object",
                    "required": ["name", "score"],
                    "properties": {
                        "name": { "type": "string" },
                        "score": { "type": "number", "minimum": 0.0 }
                    }
                }
            },
            "meta": {
                "type": "object",
                "properties": {
                    "source": { "type": "string", "enum": ["manual", "schedule", "webhook"] },
                    "tags": { "type": "array", "items": { "type": "string" } }
                }
            }
        }
    });
    let _ = cached_validator(&schema).expect("prime schema cache");

    let base_samples: Vec<f64> = (0..200)
        .map(|_| {
            let t = Instant::now();
            let v = jsonschema::validator_for(&schema).expect("baseline schema");
            black_box(v.is_valid(&Value::Null));
            elapsed_ms(t)
        })
        .collect();
    let cached_samples: Vec<f64> = (0..500)
        .map(|_| {
            let t = Instant::now();
            let v = cached_validator(&schema).expect("cached schema");
            black_box(v.is_valid(&Value::Null));
            elapsed_ms(t)
        })
        .collect();
    let (_, _, base_mean) = stats_ms(&base_samples);
    let (c_p50, c_p95, c_mean) = stats_ms(&cached_samples);
    println!(
        "  [schema_cache]      uncached={:.1}us | cached_p50={:.1}us cached_p95={:.1}us cached_mean={:.1}us | speedup={:.1}x",
        base_mean * 1000.0,
        c_p50 * 1000.0,
        c_p95 * 1000.0,
        c_mean * 1000.0,
        base_mean / c_mean.max(1e-6)
    );
}

fn bench_template_scope() {
    let mut ctx = RunContext {
        input: json!({
            "items": (0..50).map(|i| json!({ "name": format!("row_{i}"), "val": i * 3 })).collect::<Vec<_>>()
        }),
        ..Default::default()
    };
    for i in 0..50 {
        ctx.record_step_output(
            format!("s_{i}"),
            StepOutputValue {
                raw: format!("summary_{i}"),
                parsed: Some(json!({ "summary": format!("summary_{i}"), "count": i })),
            },
        );
    }
    let tpl = "last={{steps.s_49.output.summary}}\n{{#each input.items}}{{@index}}:{{name}}={{val}};{{/each}}";
    let scope = TemplateScope::new(&ctx);
    let samples: Vec<f64> = (0..200)
        .map(|_| {
            let t = Instant::now();
            let rendered = render_string_with_scope(tpl, &scope).expect("template render");
            black_box(rendered.len());
            elapsed_ms(t)
        })
        .collect();
    let (p50, p95, mean) = stats_ms(&samples);
    println!(
        "  [template_scope]    p50={p50:.4}ms p95={p95:.4}ms mean={mean:.4}ms (50 steps + 50-item #each)"
    );
}

fn bench_secret_redactor() {
    let redactor = SecretRedactor::new();
    for i in 0..25 {
        redactor.register(&format!("sk_bench_secret_token_{i:02}_abcdef123456"));
    }
    let chunk = "Authorization: Bearer sk_bench_secret_token_03_abcdef123456 x-key=sk_bench_secret_token_19_abcdef123456 payload line.\n";
    let payload_16k = chunk.repeat((16 * 1024) / chunk.len() + 1);
    let json_payload = Value::Object(
        (0..50)
            .map(|i| {
                let key = if i % 5 == 0 {
                    format!("field_api_key_{i}")
                } else {
                    format!("field_{i}")
                };
                let val = json!({
                    "msg": "using sk_bench_secret_token_07_abcdef123456",
                    "token": "inline-sensitive-val",
                    "code": i
                });
                (key, val)
            })
            .collect(),
    );

    let str_samples: Vec<f64> = (0..200)
        .map(|_| {
            let t = Instant::now();
            let out = redactor.redact_str(&payload_16k);
            black_box(out.len());
            elapsed_ms(t)
        })
        .collect();
    let json_samples: Vec<f64> = (0..200)
        .map(|_| {
            let t = Instant::now();
            let out = redactor.redact_json(&json_payload);
            black_box(out);
            elapsed_ms(t)
        })
        .collect();
    let (sp50, _, smean) = stats_ms(&str_samples);
    let (jp50, _, jmean) = stats_ms(&json_samples);
    println!(
        "  [secret_redactor]   str_16k: p50={sp50:.4}ms mean={smean:.4}ms | json_50f: p50={jp50:.4}ms mean={jmean:.4}ms"
    );
}

async fn bench_turso_finish_step() {
    let dir = TempDir::new().expect("tempdir");
    let store = TursoStore::open(&dir.path().join("steps_bench.db"))
        .await
        .expect("open store");
    let started_at = Utc::now().to_rfc3339();
    let run = RunRecord {
        trace_id: "trc_step_bench".into(),
        session_id: "sess_step_bench".into(),
        workspace_id: "ws_bench".into(),
        workspace_name: "Bench".into(),
        workflow_name: "wf_bench".into(),
        source: "studio".into(),
        origin: RunOrigin::from_source("studio"),
        actor: Actor::local(),
        parent_trace_id: None,
        conversation_key: None,
        conversation_owner: None,
        status: RunStatus::Running,
        input_json: json!({}),
        final_output: None,
        error: None,
        total_tokens: TokenUsage::default(),
        latency_ms: 0,
        started_at: started_at.clone(),
        finished_at: None,
        recovery_events: Vec::new(),
    };
    store.insert_run(&run).await.expect("insert run");

    let mut step_ids = Vec::with_capacity(100);
    for idx in 0..100usize {
        let mut st = StepExecutionRecord {
            id: 0,
            trace_id: "trc_step_bench".into(),
            step_index: idx,
            step_id: format!("s_{idx}"),
            step_type: if idx % 3 == 0 { "llm" } else { "tool" }.into(),
            status: RunStatus::Running,
            model: (idx % 3 == 0).then(|| "gpt-bench".into()),
            input_summary: "in".into(),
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
        st.id = store.insert_step(&st).await.expect("insert step");
        st.status = RunStatus::Completed;
        st.output_text = "ok".into();
        st.finished_at = Some(started_at.clone());
        if idx % 3 == 0 {
            st.token_usage = TokenUsage {
                prompt_tokens: 100,
                completion_tokens: 50,
                total_tokens: 150,
                cached_prompt_tokens: 20,
                reasoning_tokens: 5,
                estimated: false,
            };
        }
        step_ids.push(st);
    }

    let t = Instant::now();
    for st in &step_ids {
        store.finish_step(st).await.expect("finish step");
    }
    let total_ms = elapsed_ms(t);
    let llm_steps = (0..100).filter(|i| i % 3 == 0).count() as u64;
    let detail = store
        .get_run_detail("trc_step_bench")
        .await
        .expect("get detail")
        .expect("run present");
    assert_eq!(detail.run.total_tokens.total_tokens, llm_steps * 150);
    println!(
        "  [turso_finish_step] 100_steps_total={total_ms:.3}ms | mean_per_step={:.4}ms",
        total_ms / 100.0
    );
}

async fn seed_synthetic_db(dir: &TempDir) -> (PathBuf, String, String) {
    let db_path = dir.path().join("synthetic_state.db");
    let store = TursoStore::open(&db_path).await.expect("open synthetic db");
    store
        .upsert_workspace(&WorkspaceRecord {
            id: "ws_synth".into(),
            name: "Synthetic Workspace".into(),
            path: dir.path().to_string_lossy().to_string(),
            created_at: Utc::now().to_rfc3339(),
        })
        .await
        .expect("upsert workspace");

    let now = Utc::now();
    for i in 0..500usize {
        let is_patrol = i < 300;
        let wf = if is_patrol { "wf_patrol" } else { "wf_main" };
        let origin = if is_patrol {
            RunOrigin {
                kind: "schedule".into(),
                trigger_id: Some("sched_1".into()),
                catch_up: false,
            }
        } else {
            RunOrigin::from_source("studio")
        };
        let ts = (now - ChronoDuration::minutes((i * 7) as i64)).to_rfc3339();
        let tid = format!("trc_synth_{i:04}");
        let tok = if is_patrol { 0 } else { 240 };
        let run = RunRecord {
            trace_id: tid.clone(),
            session_id: format!("sess_synth_{}", i / 3),
            workspace_id: "ws_synth".into(),
            workspace_name: "Synthetic Workspace".into(),
            workflow_name: wf.into(),
            source: if is_patrol { "schedule" } else { "studio" }.into(),
            origin,
            actor: Actor::local(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Completed,
            input_json: json!({ "idx": i }),
            final_output: Some("ok".into()),
            error: None,
            total_tokens: TokenUsage {
                prompt_tokens: if is_patrol { 0 } else { 160 },
                completion_tokens: if is_patrol { 0 } else { 80 },
                total_tokens: tok,
                cached_prompt_tokens: 0,
                reasoning_tokens: 0,
                estimated: false,
            },
            latency_ms: 45,
            started_at: ts.clone(),
            finished_at: Some(ts.clone()),
            recovery_events: Vec::new(),
        };
        store.insert_run(&run).await.expect("insert synth run");
        for s_idx in 0..5usize {
            let step = StepExecutionRecord {
                id: 0,
                trace_id: tid.clone(),
                step_index: s_idx,
                step_id: format!("step_{s_idx}"),
                step_type: if !is_patrol && s_idx == 0 { "llm" } else { "tool" }.into(),
                status: RunStatus::Completed,
                model: (!is_patrol && s_idx == 0).then(|| "gpt-synth".into()),
                input_summary: "in".into(),
                output_text: "out".into(),
                output_json: None,
                tool_calls: Vec::new(),
                citations: Vec::new(),
                branch_decision: None,
                token_usage: if !is_patrol && s_idx == 0 {
                    TokenUsage {
                        prompt_tokens: 160,
                        completion_tokens: 80,
                        total_tokens: 240,
                        ..Default::default()
                    }
                } else {
                    TokenUsage::default()
                },
                reasoning_text: None,
                attempts: 1,
                latency_ms: 5,
                error: None,
                started_at: ts.clone(),
                finished_at: Some(ts.clone()),
                parallel_group: None,
            };
            store.insert_step(&step).await.expect("insert synth step");
        }
    }
    (db_path, "ws_synth".to_string(), "wf_patrol".to_string())
}

async fn bench_turso_queries() {
    let _synth_dir = TempDir::new().expect("tempdir");
    let (db_path, source_label, forced_target) = match std::env::var("MARKLET_BENCH_DB") {
        Ok(p) if !p.trim().is_empty() && PathBuf::from(&p).exists() => {
            (PathBuf::from(p), "real_db_copy", None)
        }
        _ => {
            let (p, ws, wf) = seed_synthetic_db(&_synth_dir).await;
            (p, "synthetic_db", Some((ws, wf)))
        }
    };

    let store = TursoStore::open(&db_path).await.expect("open bench db");
    let counts = store.storage_counts().await.expect("storage_counts");
    println!(
        "\n=== Turso DB Queries ({source_label}: runs={}, steps={}, empty_patrols={}) ===",
        counts.runs_count, counts.steps_count, counts.empty_patrol_runs_count
    );

    let (ws_id, top_wf) = match forced_target {
        Some((w, wf)) => (w, wf),
        None => {
            let workspaces = store.list_workspaces().await.expect("list workspaces");
            let mut best_ws = String::new();
            let mut best_runs = 0usize;
            let mut best_wf = String::new();
            for ws in workspaces {
                let agg = store
                    .aggregate_stats(Some(&ws.id), None)
                    .await
                    .expect("agg ws");
                if agg.total_runs >= best_runs {
                    best_runs = agg.total_runs;
                    best_ws = ws.id.clone();
                    best_wf = agg
                        .by_workflow
                        .iter()
                        .max_by_key(|w| w.runs)
                        .map(|w| w.workflow_name.clone())
                        .unwrap_or_default();
                }
            }
            (best_ws, best_wf)
        }
    };

    if ws_id.is_empty() {
        println!("  (no workspaces found in DB)");
        return;
    }

    let since_7d = (Utc::now() - ChronoDuration::days(7)).to_rfc3339();

    macro_rules! time_query {
        ($label:expr, $expr:expr) => {{
            let t0 = Instant::now();
            let _ = $expr.await.expect($label);
            let cold_ms = elapsed_ms(t0);
            let mut warm = Vec::with_capacity(5);
            for _ in 0..5 {
                let t = Instant::now();
                let _ = $expr.await.expect($label);
                warm.push(elapsed_ms(t));
            }
            let (p50, p95, mean) = stats_ms(&warm);
            println!(
                "  [{:<30}] cold={cold_ms:.3}ms | warm_p50={p50:.3}ms warm_p95={p95:.3}ms warm_mean={mean:.3}ms",
                $label
            );
        }};
    }

    time_query!("list_active_runs", store.list_active_runs(Some(&ws_id)));
    time_query!("aggregate_stats_all", store.aggregate_stats(Some(&ws_id), None));
    time_query!(
        "aggregate_stats_7d",
        store.aggregate_stats(Some(&ws_id), Some(&since_7d))
    );
    if !top_wf.is_empty() {
        time_query!(
            "latest_run_for_workflow",
            store.latest_run_for_workflow(&ws_id, &top_wf)
        );
    }
    time_query!(
        "aggregate_knowledge_gaps_30d",
        store.aggregate_knowledge_gaps(&ws_id, 30)
    );

    let default_filter = RunListFilter {
        workspace_id: Some(&ws_id),
        limit: 50,
        ..Default::default()
    };
    time_query!(
        "runs_page_default",
        store.list_runs_and_sessions_page_with_filter(&default_filter)
    );

    let sessions_filter = RunListFilter {
        workspace_id: Some(&ws_id),
        top_level: true,
        hide_empty: true,
        limit: 50,
        ..Default::default()
    };
    time_query!(
        "sessions_top_hide_empty",
        store.list_runs_and_sessions_page_with_filter(&sessions_filter)
    );
}

#[tokio::main]
async fn main() {
    println!("=== Marklet Core Release Microbenchmarks ===");
    bench_tsx_transform();
    bench_ts_strip();
    bench_quickjs_sandbox().await;
    bench_sqlite_pool().await;
    bench_knowledge_search();
    bench_schema_cache();
    bench_template_scope();
    bench_secret_redactor();
    bench_turso_finish_step().await;
    bench_turso_queries().await;
}
