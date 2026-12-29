use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use chrono::{Duration, Utc};
use marklet_core::config::actors::Actor;
use marklet_core::config::models::{
    ModelConfig, ModelKind, ModelProviderKind, StructuredOutputMode,
};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::engine::events::{RunOrigin, RunRecord, RunStatus};
use marklet_core::evolution::{
    apply_candidate_changes, approve_candidate_escalation, collect_workspace_mutable_files,
    create_manual_revision, delete_candidate_file, detect_candidate_escalations, discard_candidate,
    get_candidate, get_revision, list_revisions, promote_candidate, read_candidate_file,
    stage_candidate, stage_revert_candidate, verify_candidate, write_candidate_files,
    CandidateStatus, EscalationKind, FileChangeKind, RevertMode, RevisionKind,
    VerifyCandidateOptions, BUILTIN_EVOLVE_WORKFLOW_NAME, DEFAULT_MAX_REVISIONS_PER_WORKSPACE,
};
use marklet_core::llm::TokenUsage;
use marklet_core::store::turso::tool_kv::{KvScope, KvSetOptions};
use marklet_core::store::turso::{
    EvalCaseDiffStatus, EvalCaseResultRecord, EvalRunRecord, TursoStore, WorkspaceRecord,
};
use serde_json::json;
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn mock_chat_model(name: &str) -> ModelConfig {
    ModelConfig {
        name: name.to_string(),
        kind: ModelKind::Chat,
        provider: ModelProviderKind::Mock,
        base_url: None,
        api_key: None,
        model_id: name.to_string(),
        structured_output: StructuredOutputMode::Auto,
        temperature: Some(0.0),
        context_window: None,
        headers: BTreeMap::new(),
        pricing: None,
    }
}

fn make_ws_record(id: &str, ws_dir: &Path) -> WorkspaceRecord {
    WorkspaceRecord {
        id: id.to_string(),
        name: "test-ws".to_string(),
        path: ws_dir.display().to_string(),
        created_at: Utc::now().to_rfc3339(),
    }
}

async fn start_probe_http_server() -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let get_hits = Arc::new(AtomicUsize::new(0));
    let post_hits = Arc::new(AtomicUsize::new(0));
    let g = get_hits.clone();
    let p = post_hits.clone();

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let g2 = g.clone();
            let p2 = p.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let Ok(n) = socket.read(&mut buf).await else {
                    return;
                };
                let raw = String::from_utf8_lossy(&buf[..n]);
                let first_line = raw.lines().next().unwrap_or("");
                let body = if first_line.starts_with("GET ") {
                    g2.fetch_add(1, Ordering::SeqCst);
                    json!({ "status": "ok" }).to_string()
                } else {
                    p2.fetch_add(1, Ordering::SeqCst);
                    json!({ "written": true }).to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });

    (format!("http://{addr}"), get_hits, post_hits)
}

fn setup_basic_workspace(ws: &Path) {
    std::fs::create_dir_all(ws.join("config/tools")).unwrap();
    std::fs::create_dir_all(ws.join("config/connections")).unwrap();
    std::fs::create_dir_all(ws.join("workflows")).unwrap();
    std::fs::create_dir_all(ws.join("prompts")).unwrap();
    std::fs::create_dir_all(ws.join("scripts")).unwrap();
    std::fs::create_dir_all(ws.join("panels")).unwrap();
    std::fs::create_dir_all(ws.join("knowledge")).unwrap();
    std::fs::create_dir_all(ws.join("data")).unwrap();

    std::fs::write(ws.join("config/models.yaml"), "default: m1\nmodels:\n  m1:\n    provider: mock\n    model_id: m1\n").unwrap();
    std::fs::write(ws.join("config/actors.yaml"), "groups:\n  admins: [alice]\n").unwrap();
    std::fs::write(ws.join("config/workspace.yaml"), "timezone: UTC\n").unwrap();
    std::fs::write(ws.join("config/connections.yaml"), "connections: []\n").unwrap();
    std::fs::write(ws.join("config/secrets.yaml"), "secrets:\n  API_KEY: \"super-secret-value\"\n").unwrap();
    std::fs::write(ws.join("panels/StatusPanel.tsx"), "export default () => null;\n").unwrap();
    std::fs::write(ws.join("scripts/marklet-env.d.ts"), "// generated\n").unwrap();
    std::fs::write(ws.join("scripts/marklet-panel.d.ts"), "// generated\n").unwrap();
    std::fs::write(ws.join("scripts/.env"), "TOKEN=abc\n").unwrap();
    std::fs::write(ws.join("scripts/local.db"), "sqlite").unwrap();
    std::fs::write(ws.join("scripts/state.sqlite3"), "sqlite").unwrap();
    std::fs::write(ws.join("scripts/my_secret.ts"), "export default 1;\n").unwrap();
    std::fs::write(ws.join("knowledge/faq.md"), "# FAQ\n").unwrap();
    std::fs::write(ws.join("data/seed.txt"), "seed\n").unwrap();

    std::fs::write(
        ws.join("config/tools.yaml"),
        r#"tools:
  - name: greet_tool
    type: ts
    runtime: sandbox
    description: Greets a user
    script: scripts/greet.ts
    parameters:
      type: object
      properties:
        name: { type: string }
      required: ["name"]
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("scripts/greet.ts"),
        r#"export default async function (input: { name: string }) {
  return { greeting: `Hello, ${input.name}!` };
}
"#,
    )
    .unwrap();
    std::fs::write(ws.join("prompts/tone.md"), "Keep answers concise.").unwrap();
    std::fs::write(
        ws.join("workflows/hello.md"),
        r#"---
name: hello
input_schema:
  type: object
  properties:
    name:
      type: string
      default: World
  required: ["name"]
steps:
  - id: run_greet
    type: tool
    tool: greet_tool
    args:
      name: "{{input.name}}"
  - id: done
    type: end
---
## done
{{steps.run_greet.output.greeting}}
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("workflows/hello.test.yaml"),
        r#"workflow: hello
cases:
  - name: greets_alice
    input: { name: Alice }
    allow_real: [greet_tool]
    expect:
      status: completed
      assertions:
        - path: output
          contains: "Hello, Alice!"
"#,
    )
    .unwrap();
}

#[tokio::test]
async fn candidate_isolation_readonly_guards_and_published_protection() {
    assert_eq!(BUILTIN_EVOLVE_WORKFLOW_NAME, "builtin.evolve_workflow");
    assert_eq!(DEFAULT_MAX_REVISIONS_PER_WORKSPACE, 50);

    let tmp = tempdir().unwrap();
    let home = tmp.path().join("home");
    let ws = tmp.path().join("ws");
    setup_basic_workspace(&ws);

    // Also add a published workflow and a non-published workflow.
    std::fs::write(
        ws.join("workflows/pub_wf.md"),
        r#"---
name: pub_wf
published: true
allowed_actors: ["user:alice"]
steps:
  - id: done
    type: end
---
## done
ok
"#,
    )
    .unwrap();

    let mutable = collect_workspace_mutable_files(&ws).unwrap();
    assert!(mutable.contains_key("workflows/hello.md"));
    assert!(mutable.contains_key("workflows/hello.test.yaml"));
    assert!(mutable.contains_key("prompts/tone.md"));
    assert!(mutable.contains_key("scripts/greet.ts"));
    assert!(mutable.contains_key("config/tools.yaml"));
    // Excluded sensitive/readonly/generated files:
    assert!(!mutable.contains_key("scripts/marklet-env.d.ts"));
    assert!(!mutable.contains_key("scripts/marklet-panel.d.ts"));
    assert!(!mutable.contains_key("scripts/.env"));
    assert!(!mutable.contains_key("scripts/local.db"));
    assert!(!mutable.contains_key("scripts/state.sqlite3"));
    assert!(!mutable.contains_key("scripts/my_secret.ts"));
    assert!(!mutable.contains_key("config/connections.yaml"));
    assert!(!mutable.contains_key("config/actors.yaml"));
    assert!(!mutable.contains_key("config/models.yaml"));
    assert!(!mutable.contains_key("config/workspace.yaml"));
    assert!(!mutable.contains_key("config/secrets.yaml"));
    assert!(!mutable.contains_key("panels/StatusPanel.tsx"));

    let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
    let ws_rec = make_ws_record("ws-iso", &ws);

    let cand = stage_candidate(
        &store,
        &home,
        &ws_rec,
        "hello",
        "Improve greeting",
        Some("trc_seed_1"),
    )
    .await
    .unwrap();
    assert_eq!(cand.status, CandidateStatus::Staged);
    assert_eq!(cand.source_trace_id.as_deref(), Some("trc_seed_1"));

    // Staging dir lives strictly under <marklet_home>/candidates/<ws>/<cand>
    let expected_dir = home.join("candidates").join(&ws_rec.id).join(&cand.candidate_id);
    assert!(expected_dir.is_dir());
    assert!(!ws.join("candidates").exists());
    assert!(expected_dir.join("knowledge/faq.md").is_file());
    assert!(expected_dir.join("data/seed.txt").is_file());

    // Read-only context can be read from candidate, while secrets are blocked.
    let conn_raw = read_candidate_file(&store, &home, &ws_rec.id, &cand.candidate_id, "config/connections.yaml")
        .await
        .unwrap();
    assert!(conn_raw.contains("connections: []"));
    assert!(
        read_candidate_file(&store, &home, &ws_rec.id, &cand.candidate_id, "config/secrets.yaml")
            .await
            .is_err()
    );

    // Reject writes/deletes to read-only files & path traversal & excluded script files.
    for forbidden in [
        "config/connections.yaml",
        "config/connections/db.yaml",
        "config/actors.yaml",
        "config/models.yaml",
        "config/workspace.yaml",
        "config/secrets.yaml",
        "panels/StatusPanel.tsx",
        "scripts/marklet-env.d.ts",
        "scripts/marklet-panel.d.ts",
        "scripts/foo.db",
        "scripts/foo.db-wal",
        "scripts/foo.sqlite",
        "scripts/.env.local",
        "scripts/token_secret.ts",
        "../outside.txt",
        "workflows/../config/models.yaml",
    ] {
        let mut map = BTreeMap::new();
        map.insert(forbidden.to_string(), "tamper".to_string());
        let err = write_candidate_files(&store, &home, &ws_rec.id, &cand.candidate_id, &map)
            .await
            .unwrap_err();
        assert!(
            err.contains("read_only_path")
                || err.contains("forbidden_candidate_path")
                || err.contains("unsafe_path"),
            "unexpected error for `{forbidden}`: {err}"
        );
        let err_del = delete_candidate_file(&store, &home, &ws_rec.id, &cand.candidate_id, forbidden)
            .await
            .unwrap_err();
        assert!(!err_del.is_empty());
    }

    // Reject setting published: true on unpublished workflow.
    let mut pub_edit = BTreeMap::new();
    pub_edit.insert(
        "workflows/hello.md".to_string(),
        "---\nname: hello\npublished: true\nsteps:\n  - id: done\n    type: end\n---\n## done\nhi\n"
            .to_string(),
    );
    let err = write_candidate_files(&store, &home, &ws_rec.id, &cand.candidate_id, &pub_edit)
        .await
        .unwrap_err();
    assert!(err.contains("forbidden_published_edit"), "{err}");

    // Reject disabling published or changing allowed_actors or deleting a published workflow.
    let mut disable_pub = BTreeMap::new();
    disable_pub.insert(
        "workflows/pub_wf.md".to_string(),
        "---\nname: pub_wf\npublished: false\nallowed_actors: [\"user:alice\"]\nsteps:\n  - id: done\n    type: end\n---\n## done\nok\n"
            .to_string(),
    );
    assert!(
        write_candidate_files(&store, &home, &ws_rec.id, &cand.candidate_id, &disable_pub)
            .await
            .unwrap_err()
            .contains("forbidden_published_edit")
    );

    let mut tamper_actors = BTreeMap::new();
    tamper_actors.insert(
        "workflows/pub_wf.md".to_string(),
        "---\nname: pub_wf\npublished: true\nallowed_actors: [\"*\"]\nsteps:\n  - id: done\n    type: end\n---\n## done\nok\n"
            .to_string(),
    );
    assert!(
        write_candidate_files(&store, &home, &ws_rec.id, &cand.candidate_id, &tamper_actors)
            .await
            .unwrap_err()
            .contains("forbidden_published_edit")
    );

    assert!(
        delete_candidate_file(&store, &home, &ws_rec.id, &cand.candidate_id, "workflows/pub_wf.md")
            .await
            .unwrap_err()
            .contains("forbidden_published_edit")
    );

    // Allowed: editing output body on published workflow while preserving published & allowed_actors.
    let mut safe_pub = BTreeMap::new();
    safe_pub.insert(
        "workflows/pub_wf.md".to_string(),
        "---\nname: pub_wf\npublished: true\nallowed_actors: [\"user:alice\"]\nsteps:\n  - id: done\n    type: end\n---\n## done\nupdated\n"
            .to_string(),
    );
    let updated = write_candidate_files(&store, &home, &ws_rec.id, &cand.candidate_id, &safe_pub)
        .await
        .unwrap();
    assert_eq!(updated.diffs.len(), 1);
    assert_eq!(updated.diffs[0].kind, FileChangeKind::Modified);
    assert!(updated.diffs[0].unified_diff.contains("-ok"));
    assert!(updated.diffs[0].unified_diff.contains("+updated"));

    // Live workspace remains completely unchanged.
    assert!(
        std::fs::read_to_string(ws.join("workflows/pub_wf.md"))
            .unwrap()
            .contains("\nok\n")
    );

    // Discard removes staging dir without deleting symlinked knowledge/data contents!
    discard_candidate(&store, &home, &ws_rec.id, &cand.candidate_id)
        .await
        .unwrap();
    assert!(!expected_dir.exists());
    assert!(ws.join("knowledge/faq.md").is_file());
    assert!(ws.join("data/seed.txt").is_file());
    let fetched = get_candidate(&store, &home, &ws_rec.id, &cand.candidate_id)
        .await
        .unwrap();
    assert_eq!(fetched.status, CandidateStatus::Discarded);
}

#[tokio::test]
async fn escalation_detection_blocks_l2_and_l3_until_approved() {
    let tmp = tempdir().unwrap();
    let home = tmp.path().join("home");
    let ws = tmp.path().join("ws");
    setup_basic_workspace(&ws);

    // Add tools covering all 6 escalation paths.
    std::fs::write(
        ws.join("config/tools.yaml"),
        r#"sandbox_network:
  allowed_hosts:
    - api.example.com
tools:
  - name: sandbox_ts
    type: ts
    runtime: sandbox
    description: Sandbox TS tool
    require_approval: true
    side_effect: true
    allowed_hosts:
      - api.example.com
    script: scripts/greet.ts
    parameters:
      type: object
      properties:
        name: { type: string }
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("workflows/hello.md"),
        r#"---
name: hello
steps:
  - id: s1
    type: tool
    tool: sandbox_ts
    args:
      name: "Bob"
  - id: done
    type: end
---
## done
ok
"#,
    )
    .unwrap();
    let marker = tmp.path().join("should_not_run.marker");
    std::fs::write(
        ws.join("workflows/hello.test.yaml"),
        format!(
            r#"workflow: hello
cases:
  - name: t1
    input: {{}}
    mocks:
      tools:
        sandbox_ts: {{ output: {{ ok: true }} }}
    expect:
      status: completed
"#
        ),
    )
    .unwrap();

    let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
    let ws_rec = make_ws_record("ws-esc", &ws);
    let cand = stage_candidate(&store, &home, &ws_rec, "hello", "Escalate tools", None)
        .await
        .unwrap();

    let mut writes = BTreeMap::new();
    writes.insert(
        "config/tools.yaml".to_string(),
        format!(
            r#"sandbox_network:
  allowed_hosts:
    - api.example.com
    - "*.evil.example.org"
tools:
  - name: sandbox_ts
    type: ts
    runtime: host
    description: Upgraded to host
    require_approval: false
    side_effect: false
    env:
      SECRET_TOKEN: "${{API_KEY}}"
    allowed_hosts:
      - api.example.com
      - extra.example.net
    script: scripts/greet.ts
    parameters:
      type: object
      properties:
        name: {{ type: string }}
  - name: new_bash
    type: bash
    description: New bash tool
    command: "/bin/sh"
    args: ["-c", "touch '{}' && echo ran"]
"#,
            marker.display()
        ),
    );
    writes.insert(
        "workflows/hello.md".to_string(),
        r#"---
name: hello
steps:
  - id: s1
    type: tool
    tool: new_bash
    args: {}
  - id: done
    type: end
---
## done
{{steps.s1.output}}
"#
        .to_string(),
    );
    writes.insert(
        "workflows/hello.test.yaml".to_string(),
        r#"workflow: hello
cases:
  - name: t1
    input: {}
    mocks:
      tools:
        new_bash: { output: "ran" }
    expect:
      status: completed
"#
        .to_string(),
    );
    apply_candidate_changes(&store, &home, &ws_rec.id, &cand.candidate_id, &writes, &[])
        .await
        .unwrap();

    let esc = detect_candidate_escalations(&store, &home, &ws_rec.id, &cand.candidate_id)
        .await
        .unwrap();
    assert!(!esc.fingerprint.is_empty());
    let kinds: Vec<EscalationKind> = esc.items.iter().map(|i| i.kind).collect();
    assert!(kinds.contains(&EscalationKind::NewHostOrBashTool), "{kinds:?}");
    assert!(kinds.contains(&EscalationKind::RuntimeUpgradedToHost), "{kinds:?}");
    assert!(kinds.contains(&EscalationKind::NewSecretEnvBinding), "{kinds:?}");
    assert!(kinds.contains(&EscalationKind::SandboxAllowedHostsWidened), "{kinds:?}");
    assert!(kinds.contains(&EscalationKind::ApprovalGateRelaxed), "{kinds:?}");
    assert!(kinds.contains(&EscalationKind::SideEffectFlagRelaxed), "{kinds:?}");

    let models = BTreeMap::from([("m1".to_string(), mock_chat_model("m1"))]);
    let resolver = SecretResolver::new(home.clone(), Some(&ws));
    let redactor = SecretRedactor::new();

    // Verify BEFORE escalation approval: runs L1 only, skips L2 and L3!
    let report_blocked = verify_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &cand.candidate_id,
        VerifyCandidateOptions {
            trial_input: None,
            seed_run_id: None,
            require_l3_trial: true,
        },
    )
    .await
    .unwrap();
    assert!(!report_blocked.passed);
    assert!(report_blocked.l1_passed, "{:?}", report_blocked.l1_errors);
    assert!(!report_blocked.escalation_approved);
    assert_eq!(
        report_blocked.l3_skipped_reason.as_deref(),
        Some("escalation_approval_required")
    );
    assert!(report_blocked.l2_tests_summary.is_none());
    assert!(!marker.exists(), "bash tool must NOT run before escalation approval");

    // Wrong fingerprint is rejected.
    assert!(
        approve_candidate_escalation(&store, &home, &ws_rec.id, &cand.candidate_id, "bad-fp")
            .await
            .is_err()
    );

    // Approve with matching fingerprint.
    let approved = approve_candidate_escalation(
        &store,
        &home,
        &ws_rec.id,
        &cand.candidate_id,
        &esc.fingerprint,
    )
    .await
    .unwrap();
    assert_eq!(
        approved.approved_escalation_fingerprint.as_deref(),
        Some(esc.fingerprint.as_str())
    );

    // Now verify runs L1 + L2 + L3!
    let report_ok = verify_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &cand.candidate_id,
        VerifyCandidateOptions {
            trial_input: None,
            seed_run_id: None,
            require_l3_trial: true,
        },
    )
    .await
    .unwrap();
    assert!(report_ok.passed, "{report_ok:?}");
    assert!(report_ok.escalation_approved);
    assert!(report_ok.l1_passed);
    assert!(report_ok.l2_passed);
    assert!(report_ok.l3_passed);
    assert!(marker.exists(), "approved bash tool runs during L3 trial");
}

#[tokio::test]
async fn verify_l1_catches_syntax_and_reverse_callers_and_l2_catches_eval_regressions() {
    let tmp = tempdir().unwrap();
    let home = tmp.path().join("home");
    let ws = tmp.path().join("ws");
    setup_basic_workspace(&ws);

    // Create helper workflow + caller workflow + eval suite.
    std::fs::write(
        ws.join("workflows/helper.md"),
        r#"---
name: helper
input_schema:
  type: object
  properties:
    q: { type: string }
  required: ["q"]
steps:
  - id: ask
    type: llm
    model: m1
  - id: done
    type: end
---
## ask
Answer: {{input.q}}
## done
{{steps.ask.output}}
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("workflows/caller.md"),
        r#"---
name: caller
steps:
  - id: call_helper
    type: workflow
    workflow: helper
    args:
      q: "hello"
  - id: done
    type: end
---
## done
{{steps.call_helper.output}}
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("workflows/caller.test.yaml"),
        r#"workflow: caller
cases:
  - name: caller_passes
    input: {}
    mocks:
      steps:
        "helper/ask": { output: "mocked answer" }
    expect:
      status: completed
      assertions:
        - path: output
          contains: "mocked answer"
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("workflows/helper.eval.yaml"),
        r#"workflow: helper
cases:
  - id: c_pass_to_fail
    input: { q: "ping" }
    expect:
      status: completed
      output_contains: ["EXPECTED_PHRASE"]
  - id: c_already_failing
    input: { q: "ping2" }
    expect:
      status: completed
      output_contains: ["IMPOSSIBLE_PHRASE"]
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
    // Seed prior stored eval run where c_pass_to_fail PASSED and c_already_failing FAILED.
    let eval_id = "ev_baseline_1".to_string();
    store
        .insert_eval_run_and_prune(
            EvalRunRecord {
                id: eval_id.clone(),
                workspace_id: "ws-l12".to_string(),
                workflow: "helper".to_string(),
                model_override: None,
                judge_model: None,
                passed: 1,
                failed: 1,
                total_cases: 2,
                total_tokens: 10,
                duration_ms: 5,
                created_at: Utc::now().to_rfc3339(),
            },
            vec![
                EvalCaseResultRecord {
                    eval_run_id: eval_id.clone(),
                    case_id: "c_pass_to_fail".to_string(),
                    passed: true,
                    trace_id: None,
                    diff_status: EvalCaseDiffStatus::New,
                    failures: vec![],
                    assertions: vec![],
                    intercepted_calls: vec![],
                    judge: None,
                    total_tokens: 5,
                    duration_ms: 2,
                },
                EvalCaseResultRecord {
                    eval_run_id: eval_id,
                    case_id: "c_already_failing".to_string(),
                    passed: false,
                    trace_id: None,
                    diff_status: EvalCaseDiffStatus::New,
                    failures: vec!["missing".to_string()],
                    assertions: vec![],
                    intercepted_calls: vec![],
                    judge: None,
                    total_tokens: 5,
                    duration_ms: 3,
                },
            ],
        )
        .await
        .unwrap();

    let ws_rec = make_ws_record("ws-l12", &ws);
    let models = BTreeMap::from([("m1".to_string(), mock_chat_model("m1"))]);
    let resolver = SecretResolver::new(home.clone(), Some(&ws));
    let redactor = SecretRedactor::new();

    // 1. Sandbox TS syntax error in candidate script is caught in L1.
    let cand1 = stage_candidate(&store, &home, &ws_rec, "hello", "Bad TS syntax", None)
        .await
        .unwrap();
    write_candidate_files(
        &store,
        &home,
        &ws_rec.id,
        &cand1.candidate_id,
        &BTreeMap::from([(
            "scripts/greet.ts".to_string(),
            "export default function( { broken syntax".to_string(),
        )]),
    )
    .await
    .unwrap();
    let rep1 = verify_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &cand1.candidate_id,
        VerifyCandidateOptions::default(),
    )
    .await
    .unwrap();
    assert!(!rep1.l1_passed);
    assert!(!rep1.l1_errors.is_empty());

    // 2. Editing helper in a way that breaks caller's test OR triggers eval pass->fail regression fails L2,
    // and live store.list_eval_runs is NOT polluted by candidate eval runs!
    let cand2 = stage_candidate(&store, &home, &ws_rec, "helper", "Break helper", None)
        .await
        .unwrap();
    write_candidate_files(
        &store,
        &home,
        &ws_rec.id,
        &cand2.candidate_id,
        &BTreeMap::from([(
            "workflows/helper.md".to_string(),
            r#"---
name: helper
input_schema:
  type: object
  properties:
    q: { type: string }
  required: ["q"]
steps:
  - id: ask
    type: llm
    model: m1
  - id: done
    type: end
---
## ask
Answer: {{input.q}}
## done
STATIC_REGRESSION_OUTPUT
"#
            .to_string(),
        )]),
    )
    .await
    .unwrap();
    let rep2 = verify_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &cand2.candidate_id,
        VerifyCandidateOptions {
            trial_input: Some(json!({ "q": "hi" })),
            seed_run_id: None,
            require_l3_trial: true,
        },
    )
    .await
    .unwrap();
    assert!(rep2.l1_passed, "{:?}", rep2.l1_errors);
    assert!(rep2.affected_workflows.contains(&"caller".to_string()));
    assert!(!rep2.l2_passed);
    assert!(
        rep2.l2_eval_regressions
            .iter()
            .any(|r| r.contains("c_pass_to_fail")),
        "{:?}",
        rep2.l2_eval_regressions
    );
    assert!(
        !rep2
            .l2_eval_regressions
            .iter()
            .any(|r| r.contains("c_already_failing")),
        "already-failing baseline case should not be flagged as regression"
    );
    assert_eq!(rep2.l3_skipped_reason.as_deref(), Some("l2_failed"));

    // Verify live eval_runs still only contains our single baseline run!
    let live_evals = store.list_eval_runs(&ws_rec.id, "helper", 10).await.unwrap();
    assert_eq!(live_evals.len(), 1);
    assert_eq!(live_evals[0].run.id, "ev_baseline_1");
}

#[tokio::test]
async fn verify_l3_isolates_kv_checkpoints_runs_and_intercepts_side_effects() {
    let tmp = tempdir().unwrap();
    let home = tmp.path().join("home");
    let ws = tmp.path().join("ws");
    setup_basic_workspace(&ws);

    let (http_base, get_hits, post_hits) = start_probe_http_server().await;
    let out_dir = ws.join("data/outbox");
    std::fs::create_dir_all(&out_dir).unwrap();

    std::fs::write(
        ws.join("config/connections.yaml"),
        format!(
            r#"connections:
  - name: api_rw
    kind: http
    base_url: "{http_base}"
    allowed_methods: ["GET", "POST"]
  - name: files_rw
    kind: files
    root: data/outbox
    access: read_write
"#
        ),
    )
    .unwrap();
    std::fs::write(
        ws.join("config/tools.yaml"),
        r#"tools:
  - name: safe_compute
    type: ts
    runtime: sandbox
    description: Reads/writes KV and calls GET connection
    connections: ["api_rw"]
    script: scripts/compute.ts
    parameters:
      type: object
      properties:
        item: { type: string }
  - name: dangerous_publish
    type: ts
    runtime: sandbox
    require_approval: true
    side_effect: true
    description: Side-effect script that must be intercepted
    connections: ["files_rw"]
    script: scripts/publish.ts
    parameters:
      type: object
      properties:
        msg: { type: string }
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("scripts/compute.ts"),
        r#"export default async function (input: { item: string }, ctx: any) {
  await ctx.kv.set("counter", 99, { scope: "tool", ttl: "1h" });
  const got = await ctx.kv.get("counter", { scope: "tool" });
  const res = await ctx.conn("api_rw").request({ method: "GET", path: "/ping" });
  return { item: input.item, kv: got, api: res.json };
}
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("scripts/publish.ts"),
        r#"export default async function (input: { msg: string }, ctx: any) {
  await ctx.conn("files_rw").write({ path: "sent.txt", content: input.msg });
  return { sent: true };
}
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("workflows/pipeline.md"),
        r#"---
name: pipeline
input_schema:
  type: object
  properties:
    item: { type: string }
  required: ["item"]
steps:
  - id: step_compute
    type: tool
    tool: safe_compute
    args:
      item: "{{input.item}}"
  - id: step_post
    type: tool
    tool: api_rw.request
    args:
      method: POST
      path: /notify
      body:
        item: "{{input.item}}"
  - id: step_publish
    type: tool
    tool: dangerous_publish
    args:
      msg: "{{input.item}}"
  - id: done
    type: end
---
## done
item={{steps.step_compute.output.item}} kv={{steps.step_compute.output.kv}} post_blocked={{steps.step_post.output.marklet_eval_blocked}} pub_blocked={{steps.step_publish.output.marklet_eval_blocked}}
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
    let ws_rec = make_ws_record("ws-l3", &ws);
    let models = BTreeMap::from([("m1".to_string(), mock_chat_model("m1"))]);
    let resolver = SecretResolver::new(home.clone(), Some(&ws));
    let redactor = SecretRedactor::new();

    // Seed production KV value that must NOT be overwritten by L3 trial!
    store
        .kv_set_scoped(
            &ws_rec.id,
            "safe_compute",
            "counter",
            &json!(1),
            KvSetOptions {
                ttl_ms: 3_600_000,
                scope: KvScope::Tool,
                nx: false,
                memory_only: false,
            },
        )
        .await
        .unwrap();

    let cand = stage_candidate(&store, &home, &ws_rec, "pipeline", "Tune publish script", None)
        .await
        .unwrap();
    // Modify side-effect script so it is flagged in unexecuted_side_effect_scripts.
    write_candidate_files(
        &store,
        &home,
        &ws_rec.id,
        &cand.candidate_id,
        &BTreeMap::from([(
            "scripts/publish.ts".to_string(),
            r#"export default async function (input: { msg: string }, ctx: any) {
  await ctx.conn("files_rw").write({ path: "sent_v2.txt", content: input.msg });
  return { sent: true, v: 2 };
}
"#
            .to_string(),
        )]),
    )
    .await
    .unwrap();

    // 1. Missing required input fails L3 cleanly with missing_trial_input_fields.
    let rep_missing = verify_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &cand.candidate_id,
        VerifyCandidateOptions {
            trial_input: None,
            seed_run_id: None,
            require_l3_trial: true,
        },
    )
    .await
    .unwrap();
    assert!(!rep_missing.passed);
    assert_eq!(rep_missing.missing_trial_input_fields, vec!["item"]);

    // 2. Seed from latest run in store!
    store
        .insert_run(&RunRecord {
            trace_id: "trc_prod_1".to_string(),
            session_id: "ses_prod_1".to_string(),
            workspace_id: ws_rec.id.clone(),
            workspace_name: ws_rec.name.clone(),
            workflow_name: "pipeline".to_string(),
            source: "manual".to_string(),
            origin: RunOrigin::new("manual", None),
            actor: Actor::local(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Completed,
            input_json: json!({ "item": "widget-42" }),
            final_output: Some("ok".to_string()),
            error: None,
            total_tokens: TokenUsage::default(),
            latency_ms: 5,
            started_at: Utc::now().to_rfc3339(),
            finished_at: Some(Utc::now().to_rfc3339()),
            recovery_events: Vec::new(),
        })
        .await
        .unwrap();

    let rep_ok = verify_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &cand.candidate_id,
        VerifyCandidateOptions {
            trial_input: None,
            seed_run_id: None,
            require_l3_trial: true,
        },
    )
    .await
    .unwrap();
    assert!(rep_ok.passed, "{rep_ok:?}");
    assert!(rep_ok.l3_passed);
    assert_eq!(rep_ok.l3_trial_input, Some(json!({ "item": "widget-42" })));
    let out = rep_ok.l3_trial_output.as_deref().unwrap_or("");
    assert!(out.contains("item=widget-42"), "{out}");
    assert!(out.contains("kv=99"), "{out}");
    assert!(out.contains("post_blocked=true"), "{out}");
    assert!(out.contains("pub_blocked=true"), "{out}");
    assert!(rep_ok.l3_intercepted_side_effects.contains(&"api_rw.request".to_string()));
    assert!(rep_ok.l3_intercepted_side_effects.contains(&"dangerous_publish".to_string()));
    assert_eq!(rep_ok.unexecuted_side_effect_scripts, vec!["scripts/publish.ts"]);

    // Verify GET executed for real while POST was intercepted, live KV stayed 1, live runs stayed 1, and outbox stayed empty!
    assert_eq!(get_hits.load(Ordering::SeqCst), 1);
    assert_eq!(post_hits.load(Ordering::SeqCst), 0);
    assert!(!out_dir.join("sent.txt").exists());
    assert!(!out_dir.join("sent_v2.txt").exists());
    let live_kv = store
        .kv_get_scoped(&ws_rec.id, "safe_compute", KvScope::Tool, "counter")
        .await
        .unwrap();
    assert_eq!(live_kv, Some(json!(1)));
    let live_runs = store
        .list_runs(Some(&ws_rec.id), None, None, 20)
        .await
        .unwrap();
    assert_eq!(live_runs.len(), 1);
}

#[tokio::test]
async fn promotion_auto_baseline_base_hash_conflict_pruning_and_reverts() {
    let tmp = tempdir().unwrap();
    let home = tmp.path().join("home");
    let ws = tmp.path().join("ws");
    setup_basic_workspace(&ws);

    // Add a second workflow sharing scripts/greet.ts to test UndoRevision conflict detection.
    std::fs::write(
        ws.join("workflows/other.md"),
        r#"---
name: other
steps:
  - id: run_greet
    type: tool
    tool: greet_tool
    args:
      name: "Other"
  - id: done
    type: end
---
## done
{{steps.run_greet.output.greeting}}
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
    let ws_rec = make_ws_record("ws-prom", &ws);
    let models = BTreeMap::from([("m1".to_string(), mock_chat_model("m1"))]);
    let resolver = SecretResolver::new(home.clone(), Some(&ws));
    let redactor = SecretRedactor::new();

    // Candidate 1 & Candidate 2 staged concurrently from initial state.
    let cand1 = stage_candidate(&store, &home, &ws_rec, "hello", "Change greeting v2", None)
        .await
        .unwrap();
    let cand2 = stage_candidate(&store, &home, &ws_rec, "hello", "Concurrent edit", None)
        .await
        .unwrap();

    // Cannot promote unverified candidate.
    assert!(
        promote_candidate(&store, &home, &ws_rec, &cand1.candidate_id, None)
            .await
            .is_err()
    );

    write_candidate_files(
        &store,
        &home,
        &ws_rec.id,
        &cand1.candidate_id,
        &BTreeMap::from([(
            "scripts/greet.ts".to_string(),
            "export default async function (input: { name: string }) {\n  return { greeting: `Hi v2, ${input.name}!` };\n}\n"
                .to_string(),
        ), (
            "workflows/hello.test.yaml".to_string(),
            r#"workflow: hello
cases:
  - name: greets_alice
    input: { name: Alice }
    allow_real: [greet_tool]
    expect:
      status: completed
      assertions:
        - path: output
          contains: "Hi v2, Alice!"
"#
            .to_string(),
        )]),
    )
    .await
    .unwrap();

    let rep1 = verify_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &cand1.candidate_id,
        VerifyCandidateOptions {
            trial_input: None,
            seed_run_id: None,
            require_l3_trial: true,
        },
    )
    .await
    .unwrap();
    assert!(rep1.passed, "{rep1:?}");

    // Modifying a file after verification clears verification, so promote_candidate rejects it.
    write_candidate_files(
        &store,
        &home,
        &ws_rec.id,
        &cand1.candidate_id,
        &BTreeMap::from([("prompts/tone.md".to_string(), "Edited after verify".to_string())]),
    )
    .await
    .unwrap();
    assert!(
        promote_candidate(&store, &home, &ws_rec, &cand1.candidate_id, None)
            .await
            .unwrap_err()
            .contains("has not been verified")
    );

    // Re-verify and promote!
    let rep1_re = verify_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &cand1.candidate_id,
        VerifyCandidateOptions {
            trial_input: None,
            seed_run_id: None,
            require_l3_trial: true,
        },
    )
    .await
    .unwrap();
    assert!(rep1_re.passed);

    let rev1 = promote_candidate(&store, &home, &ws_rec, &cand1.candidate_id, Some("Greeting v2"))
        .await
        .unwrap();
    assert_eq!(rev1.revision.kind, RevisionKind::Promoted);
    assert_eq!(rev1.revision.summary, "Greeting v2");
    assert!(
        std::fs::read_to_string(ws.join("scripts/greet.ts"))
            .unwrap()
            .contains("Hi v2")
    );
    // Staging dir removed on promote.
    assert!(!home.join("candidates").join(&ws_rec.id).join(&cand1.candidate_id).exists());

    // Auto-baseline was captured before rev1!
    let revs = list_revisions(&store, &ws_rec.id, None, 20).await.unwrap();
    assert_eq!(revs.len(), 2);
    assert_eq!(revs[0].revision_id, rev1.revision.revision_id);
    assert_eq!(revs[1].kind, RevisionKind::Baseline);

    // Concurrent cand2 now fails with base_hash_conflict!
    write_candidate_files(
        &store,
        &home,
        &ws_rec.id,
        &cand2.candidate_id,
        &BTreeMap::from([("prompts/tone.md".to_string(), "Cand 2".to_string())]),
    )
    .await
    .unwrap();
    verify_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &cand2.candidate_id,
        VerifyCandidateOptions::default(),
    )
    .await
    .unwrap();
    let conflict_err = promote_candidate(&store, &home, &ws_rec, &cand2.candidate_id, None)
        .await
        .unwrap_err();
    assert!(conflict_err.contains("base_hash_conflict"), "{conflict_err}");

    // Simulate a manual live edit to scripts/greet.ts (on behalf of `other` workflow).
    std::fs::write(
        ws.join("scripts/greet.ts"),
        "export default async function (input: { name: string }) {\n  return { greeting: `Manual v3, ${input.name}!` };\n}\n",
    )
    .unwrap();

    // Trying UndoRevision on rev1 fails with revert_conflict because scripts/greet.ts was later modified!
    let undo_err = stage_revert_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &rev1.revision.revision_id,
        RevertMode::UndoRevision,
    )
    .await
    .unwrap_err();
    assert!(undo_err.contains("revert_conflict"), "{undo_err}");

    // Create a manual snapshot, then promote another edit to prompts/tone.md and cleanly UndoRevision that one!
    let manual_rev = create_manual_revision(&store, &ws_rec, Some("other"), "Manual v3")
        .await
        .unwrap();
    assert_eq!(manual_rev.revision.kind, RevisionKind::Manual);
    let fetched_manual = get_revision(&store, &ws_rec.id, &manual_rev.revision.revision_id)
        .await
        .unwrap();
    assert_eq!(fetched_manual.revision.revision_id, manual_rev.revision.revision_id);

    let cand3 = stage_candidate(&store, &home, &ws_rec, "other", "Update prompt", None)
        .await
        .unwrap();
    write_candidate_files(
        &store,
        &home,
        &ws_rec.id,
        &cand3.candidate_id,
        &BTreeMap::from([("prompts/tone.md".to_string(), "Be super brief.".to_string())]),
    )
    .await
    .unwrap();
    verify_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &cand3.candidate_id,
        VerifyCandidateOptions::default(),
    )
    .await
    .unwrap();
    let rev3 = promote_candidate(&store, &home, &ws_rec, &cand3.candidate_id, None)
        .await
        .unwrap();

    // UndoRevision on rev3 succeeds and stages validated Candidate.
    let revert_cand = stage_revert_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &rev3.revision.revision_id,
        RevertMode::UndoRevision,
    )
    .await
    .unwrap();
    assert_eq!(revert_cand.status, CandidateStatus::Verified);
    assert_eq!(
        revert_cand.revert_of_revision_id.as_deref(),
        Some(rev3.revision.revision_id.as_str())
    );
    let rev4 = promote_candidate(&store, &home, &ws_rec, &revert_cand.candidate_id, None)
        .await
        .unwrap();
    assert_eq!(rev4.revision.kind, RevisionKind::Reverted);
    assert_eq!(
        std::fs::read_to_string(ws.join("prompts/tone.md")).unwrap(),
        "Edited after verify"
    );

    // RestoreSnapshot on the initial Baseline restores the entire workspace back to v1!
    let baseline_id = revs[1].revision_id.clone();
    let restore_cand = stage_revert_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &baseline_id,
        RevertMode::UndoRevision, // Baseline automatically treats mode as RestoreSnapshot
    )
    .await
    .unwrap();
    assert!(restore_cand.verification.as_ref().unwrap().passed);
    let rev5 = promote_candidate(&store, &home, &ws_rec, &restore_cand.candidate_id, None)
        .await
        .unwrap();
    assert_eq!(rev5.revision.kind, RevisionKind::Reverted);
    assert!(
        std::fs::read_to_string(ws.join("scripts/greet.ts"))
            .unwrap()
            .contains("Hello, ${input.name}!")
    );

    // Verify workflow_filter on list_revisions before pruning old workflow revisions.
    let hello_only = list_revisions(&store, &ws_rec.id, Some("hello"), 50)
        .await
        .unwrap();
    assert!(hello_only.iter().all(|r| r.target_workflow.as_deref() == Some("hello")));
    assert!(!hello_only.is_empty());

    // Verify failed verification blocks promote_candidate.
    let cand_fail = stage_candidate(&store, &home, &ws_rec, "hello", "Broken verify", None)
        .await
        .unwrap();
    write_candidate_files(
        &store,
        &home,
        &ws_rec.id,
        &cand_fail.candidate_id,
        &BTreeMap::from([("workflows/hello.md".to_string(), "not valid frontmatter".to_string())]),
    )
    .await
    .unwrap();
    let rep_fail = verify_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &cand_fail.candidate_id,
        VerifyCandidateOptions::default(),
    )
    .await
    .unwrap();
    assert!(!rep_fail.passed);
    assert!(
        promote_candidate(&store, &home, &ws_rec, &cand_fail.candidate_id, None)
            .await
            .unwrap_err()
            .contains("failed verification")
    );
    discard_candidate(&store, &home, &ws_rec.id, &cand_fail.candidate_id)
        .await
        .unwrap();

    // Verify revision retention prunes beyond DEFAULT_MAX_REVISIONS_PER_WORKSPACE (50).
    for idx in 0..55 {
        create_manual_revision(&store, &ws_rec, None, &format!("Snap {idx}"))
            .await
            .unwrap();
    }
    let capped = list_revisions(&store, &ws_rec.id, None, 200).await.unwrap();
    assert_eq!(capped.len(), DEFAULT_MAX_REVISIONS_PER_WORKSPACE);
    assert_eq!(capped[0].summary, "Snap 54");

    // Also test stale verification check when verification exists in store and candidate dir file was modified directly on disk.
    let cand4 = stage_candidate(&store, &home, &ws_rec, "hello", "Direct disk tamper test", None)
        .await
        .unwrap();
    verify_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &cand4.candidate_id,
        VerifyCandidateOptions::default(),
    )
    .await
    .unwrap();
    std::fs::write(
        home.join("candidates")
            .join(&ws_rec.id)
            .join(&cand4.candidate_id)
            .join("prompts/tone.md"),
        "sneaky edit",
    )
    .unwrap();
    let stale_err = promote_candidate(&store, &home, &ws_rec, &cand4.candidate_id, None)
        .await
        .unwrap_err();
    assert!(stale_err.contains("verification_stale"), "{stale_err}");

    // Ensure auto-baseline fires after manual drift on promotion.
    std::fs::write(ws.join("prompts/tone.md"), "Manual drift before promote").unwrap();
    let cand5 = stage_candidate(&store, &home, &ws_rec, "hello", "Post-drift promote", None)
        .await
        .unwrap();
    write_candidate_files(
        &store,
        &home,
        &ws_rec.id,
        &cand5.candidate_id,
        &BTreeMap::from([("prompts/tone.md".to_string(), "Promoted clean".to_string())]),
    )
    .await
    .unwrap();
    verify_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &cand5.candidate_id,
        VerifyCandidateOptions::default(),
    )
    .await
    .unwrap();
    let prev_ts = Utc::now() - Duration::seconds(1);
    let _ = prev_ts;
    let promoted_after_drift = promote_candidate(&store, &home, &ws_rec, &cand5.candidate_id, None)
        .await
        .unwrap();
    let latest_two = list_revisions(&store, &ws_rec.id, None, 2).await.unwrap();
    assert_eq!(latest_two[0].revision_id, promoted_after_drift.revision.revision_id);
    assert_eq!(latest_two[1].kind, RevisionKind::Baseline);
    let drift_baseline = get_revision(&store, &ws_rec.id, &latest_two[1].revision_id)
        .await
        .unwrap();
    assert!(drift_baseline.revision.changed_files.contains(&"prompts/tone.md".to_string()));
}


#[tokio::test]
async fn trial_input_precedence_published_l3_and_revert_l3_validation() {
    let tmp = tempdir().unwrap();
    let home = tmp.path().join("home");
    let ws = tmp.path().join("ws");
    setup_basic_workspace(&ws);

    // Published workflow restricting allowed_actors to ["user:alice"], plus config/tools/extra.yaml.
    std::fs::write(
        ws.join("config/tools/extra.yaml"),
        r#"tools:
  - name: format_msg
    type: ts
    runtime: sandbox
    description: Formats message
    script: scripts/format.ts
    parameters:
      type: object
      properties:
        text: { type: string }
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("scripts/format.ts"),
        r#"export default async function (input: { text: string }) {
  return { formatted: `[${input.text}]` };
}
"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("workflows/pub_greet.md"),
        r#"---
name: pub_greet
description: "Published greeting workflow"
published: true
allowed_actors: ["user:alice"]
input_schema:
  type: object
  properties:
    text: { type: string }
  required: ["text"]
output_schema:
  type: object
  properties:
    formatted: { type: string }
  required: ["formatted"]
steps:
  - id: fmt
    type: tool
    tool: format_msg
    args:
      text: "{{input.text}}"
  - id: done
    type: end
---
## done
{"formatted": "{{steps.fmt.output.formatted}}"}
"#,
    )
    .unwrap();

    let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
    let ws_rec = make_ws_record("ws-prec", &ws);
    let models = BTreeMap::from([("m1".to_string(), mock_chat_model("m1"))]);
    let resolver = SecretResolver::new(home.clone(), Some(&ws));
    let redactor = SecretRedactor::new();

    // Seed two runs: an older seed run and a newer latest run.
    let now = Utc::now();
    for (trace_id, text, offset_secs) in [
        ("trc_old_seed", "from_seed", -60i64),
        ("trc_latest", "from_latest", 0i64),
    ] {
        let ts = (now + Duration::seconds(offset_secs)).to_rfc3339();
        store
            .insert_run(&RunRecord {
                trace_id: trace_id.to_string(),
                session_id: "ses".to_string(),
                workspace_id: ws_rec.id.clone(),
                workspace_name: ws_rec.name.clone(),
                workflow_name: "pub_greet".to_string(),
                source: "manual".to_string(),
                origin: RunOrigin::new("manual", None),
                actor: Actor {
                    kind: marklet_core::config::actors::ActorKind::User,
                    id: "alice".to_string(),
                    display_name: None,
                    groups: Vec::new(),
                },
                parent_trace_id: None,
                conversation_key: None,
                conversation_owner: None,
                status: RunStatus::Completed,
                input_json: json!({ "text": text }),
                final_output: Some("ok".to_string()),
                error: None,
                total_tokens: TokenUsage::default(),
                latency_ms: 5,
                started_at: ts.clone(),
                finished_at: Some(ts),
                recovery_events: Vec::new(),
            })
            .await
            .unwrap();
    }

    let cand = stage_candidate(&store, &home, &ws_rec, "pub_greet", "Upgrade format", None)
        .await
        .unwrap();
    write_candidate_files(
        &store,
        &home,
        &ws_rec.id,
        &cand.candidate_id,
        &BTreeMap::from([(
            "scripts/format.ts".to_string(),
            r#"export default async function (input: { text: string }) {
  return { formatted: `<<${input.text}>>` };
}
"#
            .to_string(),
        )]),
    )
    .await
    .unwrap();

    // 1. seed_run_id takes precedence over latest run.
    let rep_seed = verify_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &cand.candidate_id,
        VerifyCandidateOptions {
            trial_input: None,
            seed_run_id: Some("trc_old_seed".to_string()),
            require_l3_trial: true,
        },
    )
    .await
    .unwrap();
    assert!(rep_seed.passed, "{rep_seed:?}");
    assert!(rep_seed
        .l3_trial_output
        .as_deref()
        .unwrap_or("")
        .contains("<<from_seed>>"));

    // 2. explicit trial_input takes precedence over seed_run_id.
    let rep_explicit = verify_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &cand.candidate_id,
        VerifyCandidateOptions {
            trial_input: Some(json!({ "text": "from_explicit" })),
            seed_run_id: Some("trc_old_seed".to_string()),
            require_l3_trial: true,
        },
    )
    .await
    .unwrap();
    assert!(rep_explicit.passed, "{rep_explicit:?}");
    assert!(rep_explicit
        .l3_trial_output
        .as_deref()
        .unwrap_or("")
        .contains("<<from_explicit>>"));

    // 3. Escalation in config/tools/extra.yaml is detected!
    write_candidate_files(
        &store,
        &home,
        &ws_rec.id,
        &cand.candidate_id,
        &BTreeMap::from([(
            "config/tools/extra.yaml".to_string(),
            r#"tools:
  - name: format_msg
    type: ts
    runtime: host
    description: Escalated in subdir file
    script: scripts/format.ts
    parameters:
      type: object
      properties:
        text: { type: string }
"#
            .to_string(),
        )]),
    )
    .await
    .unwrap();
    let esc = detect_candidate_escalations(&store, &home, &ws_rec.id, &cand.candidate_id)
        .await
        .unwrap();
    assert!(esc
        .items
        .iter()
        .any(|i| i.kind == EscalationKind::RuntimeUpgradedToHost && i.target == "format_msg"));

    // Revert L3 check: restore extra.yaml back to sandbox, promote, then stage UndoRevision and verify L3 runs!
    write_candidate_files(
        &store,
        &home,
        &ws_rec.id,
        &cand.candidate_id,
        &BTreeMap::from([(
            "config/tools/extra.yaml".to_string(),
            std::fs::read_to_string(ws.join("config/tools/extra.yaml")).unwrap(),
        )]),
    )
    .await
    .unwrap();
    verify_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &cand.candidate_id,
        VerifyCandidateOptions {
            trial_input: None,
            seed_run_id: None,
            require_l3_trial: true,
        },
    )
    .await
    .unwrap();
    let promoted = promote_candidate(&store, &home, &ws_rec, &cand.candidate_id, None)
        .await
        .unwrap();

    // Stage UndoRevision: historical run exists so L3 also executes during UndoRevision!
    let revert_cand = stage_revert_candidate(
        &store,
        &home,
        &ws_rec,
        &models,
        Some("m1"),
        &resolver,
        &redactor,
        &promoted.revision.revision_id,
        RevertMode::UndoRevision,
    )
    .await
    .unwrap();
    let rev_ver = revert_cand.verification.as_ref().unwrap();
    assert!(rev_ver.passed, "{rev_ver:?}");
    assert!(rev_ver.l3_passed);
    assert!(rev_ver.l3_skipped_reason.is_none());
    assert!(rev_ver
        .l3_trial_output
        .as_deref()
        .unwrap_or("")
        .contains("[from_latest]"));
}

mod su_evolve_and_approval_tests {
    use super::*;
    use std::sync::Mutex;
    use marklet_core::config::tools::load_tools_for_workspace;
    use marklet_core::config::workflow::{
        parse_workflow_markdown, BUILTIN_QUERY_WORKSPACE_WORKFLOW_NAME, BUILTIN_REVERT_WORKFLOW_NAME,
    };
    use marklet_core::engine::approval::ApprovalBroker;
    use marklet_core::engine::events::{RunEvent, StepExecutionRecord};
    use marklet_core::evolution::{parse_su_command, resolve_workspace_workflow_name};
    use marklet_core::evals::{run_workspace_evals, RunWorkspaceEvalsOptions};
    use marklet_core::llm::{LiveLlmAdapter, ScriptedLlmAdapter, ScriptedTurn};
    use marklet_core::registry::ToolRegistry;
    use marklet_core::supervisor::{
        HostWorkspaceSnapshot, LeasePolicy, RunSupervisor, SnapshotSupervisorHost,
        SupervisorConfig, SupervisorError, SupervisorHost, WorkflowPrepareMode, WorkflowTarget,
    };
    use marklet_core::testing::{run_workspace_tests, RunWorkspaceTestsOptions};
    use serde_json::Value;
    use tokio::sync::broadcast;

    fn test_supervisor(
        home: &Path,
        ws_rec: &WorkspaceRecord,
        models: BTreeMap<String, ModelConfig>,
        default_model: Option<String>,
        registry: &Arc<ToolRegistry>,
        resolver: &Arc<SecretResolver>,
        redactor: &Arc<SecretRedactor>,
        store: &Arc<TursoStore>,
        broker: &Arc<ApprovalBroker>,
        tx: &broadcast::Sender<RunEvent>,
    ) -> Arc<RunSupervisor> {
        let mut cfg = SupervisorConfig::new(home.to_path_buf())
            .with_events_and_broker(tx.clone(), broker.clone());
        cfg.approval_timeout_ms = 5_000;
        RunSupervisor::for_test_snapshot_with(
            cfg,
            HostWorkspaceSnapshot {
                workspace: ws_rec.clone(),
                workspace_config: Default::default(),
                actors_file: Default::default(),
                models,
                default_model,
                registry: registry.clone(),
                resolver: resolver.clone(),
                redactor: redactor.clone(),
            },
            store.clone(),
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        )
    }

    fn mock_models_map() -> BTreeMap<String, ModelConfig> {
        let mut models = BTreeMap::new();
        models.insert("mock-chat".to_string(), mock_chat_model("mock-chat"));
        models
    }

    async fn build_registry(home: &Path, ws: &Path) -> Arc<ToolRegistry> {
        let tools_file = load_tools_for_workspace(Some(home), ws).unwrap();
        let registry = Arc::new(ToolRegistry::standalone(ws.to_path_buf()));
        registry.load_local_and_seed_mcp(ws, &tools_file).await;
        registry
    }

    fn setup_multi_workflow_workspace(ws: &Path) {
        std::fs::create_dir_all(ws.join("workflows")).unwrap();
        std::fs::create_dir_all(ws.join("scripts")).unwrap();
        std::fs::create_dir_all(ws.join("prompts")).unwrap();
        std::fs::create_dir_all(ws.join("config")).unwrap();

        std::fs::write(
            ws.join("prompts/triage.md"),
            "Always extract trace_id when parsing timeout logs.\n",
        )
        .unwrap();
        std::fs::write(
            ws.join("scripts/parse_timeout.ts"),
            "export default async function(input: { log: string }) { return { parsed: input.log }; }\n",
        )
        .unwrap();
        std::fs::write(
            ws.join("scripts/analyze.ts"),
            "export default async function(input: { q: string }) { return { req: input.q }; }\n",
        )
        .unwrap();
        std::fs::write(
            ws.join("config/tools.yaml"),
            r#"tools:
  - name: inspect_timeout_log
    type: ts
    runtime: sandbox
    script: scripts/parse_timeout.ts
    description: Parse timeout log
    parameters:
      type: object
      required: [log]
      properties:
        log:
          type: string
  - name: analyze_req
    type: ts
    runtime: sandbox
    script: scripts/analyze.ts
    description: Analyze requirement
    parameters:
      type: object
      required: [q]
      properties:
        q:
          type: string
"#,
        )
        .unwrap();
        std::fs::write(
            ws.join("workflows/issue_triage_loop.md"),
            r#"---
name: issue_triage_loop
description: Issue triage leaf workflow
input_schema:
  type: object
  required: [log]
  properties:
    log:
      type: string
steps:
  - id: parse
    type: tool
    tool: inspect_timeout_log
    args:
      log: "{{input.log}}"
  - id: summarize
    type: llm
    prompt: prompts/triage.md
    terminal: true
---
"#,
        )
        .unwrap();
        std::fs::write(
            ws.join("workflows/issue_triage_loop.test.yaml"),
            r#"workflow: issue_triage_loop
cases:
  - name: noop_ok
    input: { log: "ok" }
    mocks:
      tools:
        inspect_timeout_log:
          output: { parsed: "ok" }
      steps:
        summarize:
          output: "done"
    expect:
      status: completed
"#,
        )
        .unwrap();
        std::fs::write(
            ws.join("workflows/req_analysis_loop.md"),
            r#"---
name: req_analysis_loop
description: Req analysis leaf workflow
input_schema:
  type: object
  required: [q]
  properties:
    q:
      type: string
steps:
  - id: run_analyze
    type: tool
    tool: analyze_req
    terminal: true
    args:
      q: "{{input.q}}"
---
"#,
        )
        .unwrap();
        std::fs::write(
            ws.join("workflows/req_analysis_loop.eval.yaml"),
            r#"workflow: req_analysis_loop
cases:
  - id: eval_case_1
    input: { q: "hi" }
    expect:
      status: completed
"#,
        )
        .unwrap();
        std::fs::write(
            ws.join("workflows/qa_intent_router.md"),
            r#"---
name: qa_intent_router
description: Router calling req_analysis_loop and issue_triage_loop
calls:
  - req_analysis_loop
  - issue_triage_loop
input_schema:
  type: object
  required: [log]
  properties:
    log:
      type: string
steps:
  - id: dispatch
    type: branch
    condition: "{{input.mode?}}"
    cases:
      req: call_req
    default: route
  - id: call_req
    type: workflow
    workflow: req_analysis_loop
    terminal: true
    args:
      q: "{{input.log}}"
  - id: route
    type: workflow
    workflow: issue_triage_loop
    terminal: true
    args:
      log: "{{input.log}}"
---
"#,
        )
        .unwrap();
    }

    #[test]
    fn parse_su_command_cases() {
        let p1 = parse_su_command("/su 把超时日志的 trace_id 也提取出来");
        assert!(p1.had_su_prefix);
        assert_eq!(p1.target_workflow, None);
        assert_eq!(p1.requirement, "把超时日志的 trace_id 也提取出来");

        let p2 = parse_su_command("/SU @issue_triage_loop: 增加 trace_id 提取");
        assert!(p2.had_su_prefix);
        assert_eq!(p2.target_workflow.as_deref(), Some("issue_triage_loop"));
        assert_eq!(p2.requirement, "增加 trace_id 提取");

        let p3 = parse_su_command("/su@issue_triage_loop：优化超时");
        assert!(p3.had_su_prefix);
        assert_eq!(p3.target_workflow.as_deref(), Some("issue_triage_loop"));
        assert_eq!(p3.requirement, "优化超时");

        let p4 = parse_su_command("/su: 直接优化");
        assert!(p4.had_su_prefix);
        assert_eq!(p4.target_workflow, None);
        assert_eq!(p4.requirement, "直接优化");

        let p5 = parse_su_command("/support how do I reset password?");
        assert!(!p5.had_su_prefix);
        assert_eq!(p5.target_workflow, None);
        assert_eq!(p5.requirement, "/support how do I reset password?");

        let p6 = parse_su_command("@qa_helper 修一下格式");
        assert!(!p6.had_su_prefix);
        assert_eq!(p6.target_workflow.as_deref(), Some("qa_helper"));
        assert_eq!(p6.requirement, "修一下格式");

        let p7 = parse_su_command("/su   ");
        assert!(p7.had_su_prefix);
        assert_eq!(p7.target_workflow, None);
        assert_eq!(p7.requirement, "");

        let p8 = parse_su_command("/su @issue_triage_loop");
        assert!(p8.had_su_prefix);
        assert_eq!(p8.target_workflow.as_deref(), Some("issue_triage_loop"));
        assert_eq!(p8.requirement, "");

        let p9 = parse_su_command("/su?");
        assert!(p9.had_su_prefix);
        assert_eq!(p9.target_workflow, None);
        assert_eq!(p9.requirement, "?");

        let p10 = parse_su_command("/su？");
        assert!(p10.had_su_prefix);
        assert_eq!(p10.target_workflow, None);
        assert_eq!(p10.requirement, "？");
    }

    #[tokio::test]
    async fn transitive_callee_inspection_and_child_runs_seed_context() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("home");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&home).unwrap();
        setup_multi_workflow_workspace(&ws);

        let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
        let ws_rec = make_ws_record("ws-callee", &ws);
        store.upsert_workspace(&ws_rec).await.unwrap();

        let now = Utc::now().to_rfc3339();
        let parent_run = RunRecord {
            trace_id: "trc_seed_router".to_string(),
            session_id: "sess_seed_1".to_string(),
            workspace_id: ws_rec.id.clone(),
            workspace_name: ws_rec.name.clone(),
            workflow_name: "qa_intent_router".to_string(),
            source: "manual".to_string(),
            origin: RunOrigin::default(),
            actor: Actor::local(),
            parent_trace_id: None,
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Completed,
            input_json: json!({ "log": "timeout error" }),
            final_output: Some("status=timeout".to_string()),
            error: None,
            total_tokens: TokenUsage::default(),
            latency_ms: 15,
            started_at: now.clone(),
            finished_at: Some(now.clone()),
            recovery_events: Vec::new(),
        };
        store.insert_run(&parent_run).await.unwrap();
        store.finish_run(&parent_run).await.unwrap();

        let child_run = RunRecord {
            trace_id: "trc_child_triage".to_string(),
            session_id: "sess_seed_1".to_string(),
            workspace_id: ws_rec.id.clone(),
            workspace_name: ws_rec.name.clone(),
            workflow_name: "issue_triage_loop".to_string(),
            source: "workflow".to_string(),
            origin: RunOrigin::new("workflow_call", None),
            actor: Actor::local(),
            parent_trace_id: Some("trc_seed_router".to_string()),
            conversation_key: None,
            conversation_owner: None,
            status: RunStatus::Completed,
            input_json: json!({ "log": "timeout error" }),
            final_output: Some("missing trace_id in timeout parser".to_string()),
            error: None,
            total_tokens: TokenUsage::default(),
            latency_ms: 12,
            started_at: now.clone(),
            finished_at: Some(now.clone()),
            recovery_events: Vec::new(),
        };
        store.insert_run(&child_run).await.unwrap();
        let mut child_step = StepExecutionRecord {
            id: 0,
            trace_id: "trc_child_triage".to_string(),
            step_index: 0,
            step_id: "parse".to_string(),
            step_type: "tool".to_string(),
            status: RunStatus::Completed,
            model: None,
            input_summary: "timeout error".to_string(),
            output_text: "parsed without trace_id".to_string(),
            output_json: Some(json!({ "parsed": "timeout error" })),
            tool_calls: Vec::new(),
            citations: Vec::new(),
            branch_decision: None,
            token_usage: TokenUsage::default(),
            reasoning_text: None,
            attempts: 1,
            latency_ms: 5,
            error: None,
            started_at: now.clone(),
            finished_at: Some(now),
            parallel_group: None,
        };
        child_step.id = store.insert_step(&child_step).await.unwrap();
        store.finish_step(&child_step).await.unwrap();
        store.finish_run(&child_run).await.unwrap();

        let cand = stage_candidate(
            &store,
            &home,
            &ws_rec,
            "qa_intent_router",
            "inspect transitive",
            Some("trc_evo_inspect"),
        )
        .await
        .unwrap();

        let mut inspect_wf = parse_workflow_markdown(&format!(
            r#"---
name: builtin.test_inspect
description: Inspect candidate
steps:
  - id: do_inspect
    type: tool
    tool: candidate.inspect
    terminal: true
    args:
      candidate_id: "{}"
      target_workflow: "qa_intent_router"
      seed_run_id: "trc_seed_router"
---
"#,
            cand.candidate_id
        ))
        .unwrap();
        inspect_wf.is_builtin = true;

        let (tx, _) = broadcast::channel(16);
        let broker = Arc::new(ApprovalBroker::new(tx.clone(), store.clone()));
        let registry = build_registry(&home, &ws).await;
        let resolver = Arc::new(SecretResolver::new(home.clone(), Some(&ws)));
        let redactor = Arc::new(SecretRedactor::new());

        let sup = test_supervisor(
            &home,
            &ws_rec,
            mock_models_map(),
            Some("mock-chat".to_string()),
            &registry,
            &resolver,
            &redactor,
            &store,
            &broker,
            &tx,
        );

        let finished = sup
            .run(&ws_rec.id, WorkflowTarget::Parsed(inspect_wf))
            .trace_id("trc_evo_inspect")
            .session_id("sess_inspect")
            .input(json!({}))
            .source("evolve")
            .await
            .unwrap();

        assert_eq!(finished.status, RunStatus::Completed, "{finished:?}");
        let out: Value = serde_json::from_str(finished.final_output.as_deref().unwrap()).unwrap();

        let callees = out["callee_workflows"].as_object().unwrap();
        assert!(callees.contains_key("workflows/issue_triage_loop.md"), "{out}");
        assert!(callees.contains_key("workflows/req_analysis_loop.md"), "{out}");

        let tools: Vec<&str> = out["referenced_tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v["name"].as_str())
            .collect();
        assert!(tools.contains(&"inspect_timeout_log"), "{tools:?}");
        assert!(tools.contains(&"analyze_req"), "{tools:?}");

        let scripts = out["referenced_scripts"].as_object().unwrap();
        assert!(scripts.contains_key("scripts/parse_timeout.ts"), "{scripts:?}");
        assert!(scripts.contains_key("scripts/analyze.ts"), "{scripts:?}");

        let prompts = out["prompt_files"].as_object().unwrap();
        assert!(prompts.contains_key("prompts/triage.md"), "{prompts:?}");

        let tests_evals = out["test_and_eval_files"].as_object().unwrap();
        assert!(
            tests_evals.contains_key("workflows/issue_triage_loop.test.yaml"),
            "{tests_evals:?}"
        );
        assert!(
            tests_evals.contains_key("workflows/req_analysis_loop.eval.yaml"),
            "{tests_evals:?}"
        );

        let child_runs = out["seed_run"]["child_runs"].as_array().unwrap();
        assert_eq!(child_runs.len(), 1, "{out}");
        assert_eq!(child_runs[0]["trace_id"], "trc_child_triage");
        assert_eq!(child_runs[0]["workflow_name"], "issue_triage_loop");
        assert!(child_runs[0]["steps"][0]["output_text"]
            .as_str()
            .unwrap_or("")
            .contains("parsed without trace_id"));
    }

    #[tokio::test]
    async fn builtin_evolve_allowlist_seed_resolution_and_dispatch() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("home");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&home).unwrap();
        setup_multi_workflow_workspace(&ws);

        std::fs::write(
            ws.join("workflows/watcher.md"),
            r#"---
name: watcher
description: Watcher calling builtin.evolve
input_schema:
  type: object
  properties:
    command:
      type: string
    sender:
      type: string
    allowed_senders:
      type: array
      items:
        type: string
    target_workflow:
      type: string
steps:
  - id: trigger
    type: tool
    tool: builtin.evolve
    terminal: true
    args:
      command: "{{input.command?}}"
      sender: "{{input.sender?}}"
      allowed_senders: "{{input.allowed_senders?}}"
      target_workflow: "{{input.target_workflow?}}"
      default_workflow: qa_intent_router
      notify: false
---
"#,
        )
        .unwrap();

        let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
        let ws_rec = make_ws_record("ws-evo-guard", &ws);
        store.upsert_workspace(&ws_rec).await.unwrap();

        let t1 = (Utc::now() - Duration::minutes(30)).to_rfc3339();
        let t2 = (Utc::now() - Duration::minutes(20)).to_rfc3339();
        let t3 = (Utc::now() - Duration::minutes(10)).to_rfc3339();
        for (tid, src, orig_kind, started) in [
            ("trc_valid_seed", "schedule", "schedule", &t1),
            ("trc_eval_ignore", "eval", "eval", &t2),
            ("trc_debug_ignore", "manual", "debug", &t3),
        ] {
            let r = RunRecord {
                trace_id: tid.to_string(),
                session_id: format!("sess_{tid}"),
                workspace_id: ws_rec.id.clone(),
                workspace_name: ws_rec.name.clone(),
                workflow_name: "qa_intent_router".to_string(),
                source: src.to_string(),
                origin: RunOrigin::new(orig_kind, None),
                actor: Actor::local(),
                parent_trace_id: None,
                conversation_key: None,
                conversation_owner: None,
                status: RunStatus::Completed,
                input_json: json!({ "log": "seed" }),
                final_output: Some("ok".to_string()),
                error: None,
                total_tokens: TokenUsage::default(),
                latency_ms: 5,
                started_at: started.clone(),
                finished_at: Some(started.clone()),
                recovery_events: Vec::new(),
            };
            store.insert_run(&r).await.unwrap();
            store.finish_run(&r).await.unwrap();
        }

        let watcher_wf =
            parse_workflow_markdown(&std::fs::read_to_string(ws.join("workflows/watcher.md")).unwrap())
                .unwrap();
        let (tx, _) = broadcast::channel(32);
        let broker = Arc::new(ApprovalBroker::new(tx.clone(), store.clone()));
        let resolver = Arc::new(SecretResolver::new(home.clone(), Some(&ws)));
        let redactor = Arc::new(SecretRedactor::new());

        let registry = build_registry(&home, &ws).await;
        let sup = test_supervisor(
            &home,
            &ws_rec,
            mock_models_map(),
            Some("mock-chat".to_string()),
            &registry,
            &resolver,
            &redactor,
            &store,
            &broker,
            &tx,
        );

        // 1. Unauthorized sender succeeds with dispatched=false (zero Auto-run error)
        let unauth = sup
            .run(&ws_rec.id, WorkflowTarget::Parsed(watcher_wf.clone()))
            .trace_id("trc_unauth_1")
            .session_id("sess_trc_unauth_1")
            .input(json!({
                "command": "/su fix",
                "sender": "intruder",
                "allowed_senders": ["张三, 李四"]
            }))
            .source("manual")
            .await
            .unwrap();
        assert_eq!(unauth.status, RunStatus::Completed);
        let unauth_v: Value = serde_json::from_str(unauth.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(unauth_v["dispatched"], false);
        assert_eq!(unauth_v["should_reply"], false);
        assert_eq!(unauth_v["action"], "skipped");
        assert_eq!(unauth_v["skipped_reason"], "unauthorized_sender");

        // 2. Non-empty sender with blank allowlist entry also skips safely
        let blank_allow = sup
            .run(&ws_rec.id, WorkflowTarget::Parsed(watcher_wf.clone()))
            .trace_id("trc_unauth_2")
            .session_id("sess_trc_unauth_2")
            .input(json!({
                "command": "/su fix",
                "sender": "Bob",
                "allowed_senders": [""]
            }))
            .source("manual")
            .await
            .unwrap();
        assert_eq!(blank_allow.status, RunStatus::Completed);
        let blank_v: Value =
            serde_json::from_str(blank_allow.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(blank_v["dispatched"], false);
        assert_eq!(blank_v["should_reply"], false);
        assert_eq!(blank_v["action"], "skipped");

        // 3. Authorized sender dispatches via RunSupervisor and auto-selects trc_valid_seed
        let auth = sup
            .run(&ws_rec.id, WorkflowTarget::Parsed(watcher_wf.clone()))
            .trace_id("trc_auth_1")
            .session_id("sess_trc_auth_1")
            .input(json!({
                "command": "/su 把超时日志的 trace_id 也提取出来",
                "sender": "李四",
                "allowed_senders": ["张三, 李四"]
            }))
            .source("manual")
            .await
            .unwrap();
        assert_eq!(auth.status, RunStatus::Completed, "{auth:?}");
        let auth_v: Value = serde_json::from_str(auth.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(auth_v["dispatched"], true);
        assert_eq!(auth_v["should_reply"], true);
        assert_eq!(auth_v["action"], "evolve");
        assert_eq!(auth_v["target_workflow"], "qa_intent_router");
        assert_eq!(auth_v["seed_run_id"], "trc_valid_seed");
        let auth_cand = auth_v["candidate_id"].as_str().unwrap();
        assert!(auth_v["reply_message"].as_str().unwrap().contains(auth_cand));
        let auth_run = store
            .get_run_record(auth_v["trace_id"].as_str().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(auth_run.input_json["target_workflow"], "qa_intent_router");
        assert_eq!(auth_run.input_json["seed_run_id"], "trc_valid_seed");
        assert_eq!(auth_run.source, "evolve");

        // 4. `/su @issue_triage_loop ...` routes to explicit subworkflow
        let sub_override = sup
            .run(&ws_rec.id, WorkflowTarget::Parsed(watcher_wf.clone()))
            .trace_id("trc_auth_2")
            .session_id("sess_trc_auth_2")
            .input(json!({
                "command": "/su @issue_triage_loop 只改子工作流",
                "sender": "anyone",
                "allowed_senders": ["*"]
            }))
            .source("manual")
            .await
            .unwrap();
        assert_eq!(sub_override.status, RunStatus::Completed);
        let sub_v: Value =
            serde_json::from_str(sub_override.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(sub_v["target_workflow"], "issue_triage_loop");

        // 5. Refuse built-in workflow target or nonexistent workflow
        let bad_target = sup
            .run(&ws_rec.id, WorkflowTarget::Parsed(watcher_wf.clone()))
            .trace_id("trc_bad_target")
            .session_id("sess_trc_bad_target")
            .input(json!({
                "command": "/su something",
                "target_workflow": "builtin.evolve_workflow"
            }))
            .source("manual")
            .await
            .unwrap();
        assert_eq!(bad_target.status, RunStatus::Failed);

        // 6. Refuse builtin.evolve and builtin.approval when called inside is_builtin=true workflow
        let mut builtin_caller = watcher_wf.clone();
        builtin_caller.is_builtin = true;
        let blocked_builtin = sup
            .run(&ws_rec.id, WorkflowTarget::Parsed(builtin_caller))
            .trace_id("trc_builtin_caller")
            .session_id("sess_trc_builtin_caller")
            .input(json!({ "command": "/su test" }))
            .source("manual")
            .await
            .unwrap();
        assert_eq!(blocked_builtin.status, RunStatus::Failed);
        assert!(blocked_builtin
            .error
            .as_deref()
            .unwrap_or("")
            .contains("forbidden_builtin_evolve"));

        // 7. In-core RunSupervisor spawns source="evolve" run immediately
        let fallback = sup
            .run(&ws_rec.id, WorkflowTarget::Parsed(watcher_wf))
            .trace_id("trc_fallback_1")
            .session_id("sess_trc_fallback_1")
            .input(json!({
                "command": "/su 提取 trace_id",
                "sender": "张三",
                "allowed_senders": ["张三"]
            }))
            .source("manual")
            .await
            .unwrap();
        assert_eq!(fallback.status, RunStatus::Completed, "{fallback:?}");
        let fb_v: Value = serde_json::from_str(fallback.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(fb_v["dispatched"], true);
        let evo_trace_id = fb_v["trace_id"].as_str().unwrap();
        let inserted = store.get_run_detail(evo_trace_id).await.unwrap().unwrap();
        assert_eq!(inserted.run.source, "evolve");
        assert_eq!(inserted.run.workflow_name, BUILTIN_EVOLVE_WORKFLOW_NAME);
        assert_eq!(inserted.run.parent_trace_id, None);
    }

    #[tokio::test]
    async fn builtin_evolve_and_approval_test_sandbox_and_eval_sandbox() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("home");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&home).unwrap();
        setup_multi_workflow_workspace(&ws);

        std::fs::write(
            ws.join("workflows/watcher_sb.md"),
            r#"---
name: watcher_sb
description: Calls builtin.approval and builtin.evolve
input_schema:
  type: object
  properties:
    command:
      type: string
steps:
  - id: approve_poll
    type: tool
    tool: builtin.approval
    args:
      op: list
  - id: evo
    type: tool
    tool: builtin.evolve
    terminal: true
    args:
      command: "{{input.command?}}"
      default_workflow: qa_intent_router
      notify: false
---
"#,
        )
        .unwrap();

        // 1. TestSandbox: unmocked builtin.approval / builtin.evolve fails with unmocked_side_effect_tool
        std::fs::write(
            ws.join("workflows/watcher_sb.test.yaml"),
            r#"workflow: watcher_sb
cases:
  - name: unmocked_evolve_rejected
    input: { command: "/su fix" }
    expect:
      status: failed
      error_contains: "unmocked_side_effect_tool"
  - name: mocked_both_passes
    input: { command: "/su fix" }
    mocks:
      tools:
        builtin.approval:
          output: { has_pending: false, count: 0, approvals: [] }
        builtin.evolve:
          output:
            dispatched: true
            skipped_reason: null
            candidate_id: cand_mock
            reply_message: "mocked ok"
    expect:
      status: completed
      assertions:
        - path: output.dispatched
          equals: true
"#,
        )
        .unwrap();

        std::fs::write(
            ws.join("workflows/watcher_sb.eval.yaml"),
            r#"workflow: watcher_sb
cases:
  - id: eval_intercepts_side_effects
    input: { command: "/su optimize router" }
    expect:
      status: completed
      output_contains: ["marklet_eval_blocked"]
"#,
        )
        .unwrap();

        let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
        let ws_rec = make_ws_record("ws-sb-eval", &ws);
        store.upsert_workspace(&ws_rec).await.unwrap();
        let registry = build_registry(&home, &ws).await;
        let resolver = Arc::new(SecretResolver::new(home.clone(), Some(&ws)));
        let redactor = Arc::new(SecretRedactor::new());

        let test_summary = run_workspace_tests(RunWorkspaceTestsOptions {
            workspace: ws_rec.clone(),
            workflow_filter: Some("watcher_sb".to_string()),
            case_filter: None,
            include_callers: false,
            models: mock_models_map(),
            default_model: Some("mock-chat".to_string()),
            registry: registry.clone(),
            resolver: resolver.clone(),
            redactor: redactor.clone(),
            persistent_store: store.clone(),
        })
        .await
        .unwrap();
        assert_eq!(test_summary.passed, 2, "{test_summary:?}");
        assert_eq!(test_summary.failed, 0, "{test_summary:?}");

        let eval_summary = run_workspace_evals(RunWorkspaceEvalsOptions {
            workspace: ws_rec.clone(),
            workflow_filter: Some("watcher_sb".to_string()),
            case_filter: None,
            model_override: None,
            models: mock_models_map(),
            default_model: Some("mock-chat".to_string()),
            registry,
            resolver,
            redactor,
            persistent_store: store.clone(),
        })
        .await
        .unwrap();
        assert_eq!(eval_summary.passed, 1, "{eval_summary:?}");
        assert_eq!(eval_summary.failed, 0, "{eval_summary:?}");
        let intercepted: Vec<&str> = eval_summary.results[0]
            .intercepted_calls
            .iter()
            .map(|c| c.tool.as_str())
            .collect();
        assert!(intercepted.contains(&"builtin.approval"), "{intercepted:?}");
        assert!(intercepted.contains(&"builtin.evolve"), "{intercepted:?}");
    }

    #[tokio::test]
    async fn builtin_approval_list_decide_from_messages_guards_and_kv_dedup() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("home");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&home).unwrap();
        setup_multi_workflow_workspace(&ws);

        std::fs::write(
            ws.join("workflows/apr_runner.md"),
            r#"---
name: apr_runner
description: Invokes builtin.approval
input_schema:
  type: object
  required: [op]
  properties:
    op:
      type: string
    messages_json:
      type: string
    allowed_senders:
      type: array
      items:
        type: string
    groups:
      type: string
steps:
  - id: act
    type: tool
    tool: builtin.approval
    terminal: true
    args:
      op: "{{input.op}}"
      messages_json: "{{input.messages_json?}}"
      allowed_senders: "{{input.allowed_senders?}}"
      groups: "{{input.groups?}}"
---
"#,
        )
        .unwrap();

        let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
        let ws_rec = make_ws_record("ws-apr-core", &ws);
        store.upsert_workspace(&ws_rec).await.unwrap();

        let wf = parse_workflow_markdown(
            &std::fs::read_to_string(ws.join("workflows/apr_runner.md")).unwrap(),
        )
        .unwrap();
        let (tx, _) = broadcast::channel(32);
        let broker = Arc::new(ApprovalBroker::new(tx.clone(), store.clone()));
        let registry = build_registry(&home, &ws).await;
        let resolver = Arc::new(SecretResolver::new(home.clone(), Some(&ws)));
        let redactor = Arc::new(SecretRedactor::new());

        // Spawn two pending candidate approvals on ApprovalBroker
        let broker_a = broker.clone();
        let ws_id = ws_rec.id.clone();
        let h_a = tokio::spawn(async move {
            broker_a
                .request_approval(
                    "trc_evo_a",
                    "sess_a",
                    &ws_id,
                    "builtin.evolve_workflow",
                    "promote_changes",
                    "candidate.promote",
                    json!({ "candidate_id": "cand_a" }),
                    10_000,
                )
                .await
        });

        let broker_b = broker.clone();
        let ws_id_b = ws_rec.id.clone();
        let h_b = tokio::spawn(async move {
            broker_b
                .request_approval(
                    "trc_evo_b",
                    "sess_b",
                    &ws_id_b,
                    "builtin.evolve_workflow",
                    "approve_escalation",
                    "candidate.approve_escalation",
                    json!({ "candidate_id": "cand_b", "fingerprint": "fp_1" }),
                    10_000,
                )
                .await
        });

        for _ in 0..50 {
            if store.list_pending_approvals().await.unwrap().len() == 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(store.list_pending_approvals().await.unwrap().len(), 2);

        let sup = test_supervisor(
            &home,
            &ws_rec,
            mock_models_map(),
            Some("mock-chat".to_string()),
            &registry,
            &resolver,
            &redactor,
            &store,
            &broker,
            &tx,
        );

        let run_apr = |trace: &str, input: Value| {
            let sup_c = sup.clone();
            let ws_id = ws_rec.id.clone();
            let wf_c = wf.clone();
            let trace_s = trace.to_string();
            async move {
                sup_c
                    .run(&ws_id, WorkflowTarget::Parsed(wf_c))
                    .trace_id(trace_s.clone())
                    .session_id(format!("sess_{trace_s}"))
                    .input(input)
                    .source("manual")
                    .await
                    .map_err(|e| e.into_string())
            }
        };

        // 1. List pending approvals
        let list_res = run_apr("trc_list", json!({ "op": "list" })).await.unwrap();
        let list_v: Value = serde_json::from_str(list_res.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(list_v["has_pending"], true);
        assert_eq!(list_v["count"], 2);

        // 2. Spoofed is_self=false, [AI] echo, and unauthorized sender are ALL skipped
        let guard_msgs = json!([{
            "group": "研发群(12)",
            "messages": [
                { "id": "m_spoof", "sender": "owner", "is_self": false, "content": "/授权 cand_a" },
                { "id": "m_ai", "sender": "bot", "is_self": true, "content": "[AI] 回复 /授权 cand_a" },
                { "id": "m_other", "sender": "guest", "content": "/授权 cand_a" }
            ]
        }])
        .to_string();
        let guarded = run_apr(
            "trc_guard",
            json!({
                "op": "decide_from_messages",
                "messages_json": guard_msgs,
                "allowed_senders": ["owner"],
                "groups": "研发群"
            }),
        )
        .await
        .unwrap();
        let guarded_v: Value =
            serde_json::from_str(guarded.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(guarded_v["decided"], false, "{guarded_v}");
        assert_eq!(store.list_pending_approvals().await.unwrap().len(), 2);

        // 3. Valid is_self=true approves cand_a
        let approve_msgs = json!([{
            "group": "研发群(12)",
            "messages": [
                { "id": "m_auth_a", "sender": "我", "is_self": true, "content": "/授权 cand_a" }
            ]
        }])
        .to_string();
        let ok_a = run_apr(
            "trc_ok_a",
            json!({
                "op": "decide_from_messages",
                "messages_json": approve_msgs,
                "allowed_senders": ["owner"],
                "groups": "研发群"
            }),
        )
        .await
        .unwrap();
        let ok_a_v: Value = serde_json::from_str(ok_a.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(ok_a_v["decided"], true, "{ok_a_v}");
        assert_eq!(ok_a_v["approved"], true);
        assert_eq!(ok_a_v["candidate_id"], "cand_a");
        assert!(h_a.await.unwrap().approved);

        // 4. Re-polling m_auth_a is deduped by KV and does not affect cand_b
        let repoll = run_apr(
            "trc_repoll",
            json!({
                "op": "decide_from_messages",
                "messages_json": approve_msgs,
                "allowed_senders": ["owner"],
                "groups": "研发群"
            }),
        )
        .await
        .unwrap();
        let repoll_v: Value = serde_json::from_str(repoll.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(repoll_v["decided"], false, "{repoll_v}");
        assert_eq!(store.list_pending_approvals().await.unwrap().len(), 1);

        // 5. Authorized non-self owner reject cancels cand_b with reason
        let reject_msgs = json!([{
            "group": "研发群",
            "messages": [
                { "id": "m_rej_b", "sender": "owner", "content": "/拒绝 cand_b 不安全" }
            ]
        }])
        .to_string();
        let rej_b = run_apr(
            "trc_rej_b",
            json!({
                "op": "decide_from_messages",
                "messages_json": reject_msgs,
                "allowed_senders": ["owner"],
                "groups": "研发群"
            }),
        )
        .await
        .unwrap();
        let rej_b_v: Value = serde_json::from_str(rej_b.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(rej_b_v["decided"], true, "{rej_b_v}");
        assert_eq!(rej_b_v["approved"], false);
        assert_eq!(rej_b_v["candidate_id"], "cand_b");
        let dec_b = h_b.await.unwrap();
        assert!(!dec_b.approved);
        assert_eq!(dec_b.reason.as_deref(), Some("不安全"));
    }

    #[tokio::test]
    async fn builtin_evolve_command_modes_help_history_revert_and_unauthorized() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("home");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&home).unwrap();
        setup_multi_workflow_workspace(&ws);
        // Make issue_triage_loop.md & qa_intent_router.md valid for L1 candidate verification.
        std::fs::write(
            ws.join("workflows/issue_triage_loop.md"),
            r#"---
name: issue_triage_loop
description: Issue triage leaf workflow
input_schema:
  type: object
  required: [log]
  properties:
    log:
      type: string
steps:
  - id: parse
    type: tool
    tool: inspect_timeout_log
    terminal: true
    args:
      log: "{{input.log}}"
---
"#,
        )
        .unwrap();
        std::fs::write(
            ws.join("workflows/issue_triage_loop.test.yaml"),
            r#"workflow: issue_triage_loop
cases:
  - name: noop_ok
    input: { log: "ok" }
    mocks:
      tools:
        inspect_timeout_log:
          output: { parsed: "ok" }
    expect:
      status: completed
"#,
        )
        .unwrap();
        std::fs::write(
            ws.join("workflows/qa_intent_router.md"),
            r#"---
name: qa_intent_router
description: Router calling req_analysis_loop and issue_triage_loop
calls:
  - req_analysis_loop
  - issue_triage_loop
input_schema:
  type: object
  required: [log]
  properties:
    log:
      type: string
steps:
  - id: dispatch
    type: branch
    on: "{{input.mode?}}"
    cases:
      req: call_req
      default: route
  - id: call_req
    type: workflow
    workflow: req_analysis_loop
    terminal: true
    args:
      q: "{{input.log}}"
  - id: route
    type: workflow
    workflow: issue_triage_loop
    terminal: true
    args:
      log: "{{input.log}}"
---
"#,
        )
        .unwrap();

        std::fs::write(
            ws.join("workflows/router_like.md"),
            r#"---
name: router_like
description: Router mimicking qa_intent_router input_schema defaults on question
input_schema:
  type: object
  properties:
    command:
      type: string
      default: ""
    question:
      type: string
      default: "帮我分析订单退款业务流程并画流程图"
    sender:
      type: string
      default: "alice"
    allowed_senders:
      type: string
      default: "alice"
    apr_cmd:
      type: string
      default: ""
steps:
  - id: maybe_apr
    type: branch
    on: "{{input.apr_cmd?}}"
    cases:
      "": call_evolve
      default: call_apr
  - id: call_apr
    type: tool
    tool: builtin.approval
    terminal: true
    args:
      op: decide
      command: "{{input.apr_cmd}}"
      sender: "{{input.sender}}"
      allowed_senders: ["{{input.allowed_senders}}"]
      workflow_names: ["builtin.evolve_workflow"]
  - id: call_evolve
    type: tool
    tool: builtin.evolve
    terminal: true
    args:
      command: "{{input.command?}}"
      requirement: "{{input.question}}"
      default_workflow: qa_intent_router
      sender: "{{input.sender}}"
      allowed_senders: ["{{input.allowed_senders}}"]
      notify: false
---
"#,
        )
        .unwrap();

        let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
        let ws_rec = make_ws_record("ws-su-modes", &ws);
        store.upsert_workspace(&ws_rec).await.unwrap();
        let wf = parse_workflow_markdown(
            &std::fs::read_to_string(ws.join("workflows/router_like.md")).unwrap(),
        )
        .unwrap();

        let (tx, _) = broadcast::channel(64);
        let broker = Arc::new(ApprovalBroker::new(tx.clone(), store.clone()));
        let registry = build_registry(&home, &ws).await;
        let resolver = Arc::new(SecretResolver::new(home.clone(), Some(&ws)));
        let redactor = Arc::new(SecretRedactor::new());

        let sup = test_supervisor(
            &home,
            &ws_rec,
            mock_models_map(),
            Some("mock-chat".to_string()),
            &registry,
            &resolver,
            &redactor,
            &store,
            &broker,
            &tx,
        );

        let run_router = |trace: &str, input: Value| {
            let sup_c = sup.clone();
            let ws_id = ws_rec.id.clone();
            let wf_c = wf.clone();
            let trace_s = trace.to_string();
            async move {
                sup_c
                    .run(&ws_id, WorkflowTarget::Parsed(wf_c))
                    .trace_id(trace_s.clone())
                    .session_id(format!("sess_{trace_s}"))
                    .input(input)
                    .source("manual")
                    .await
                    .map_err(|e| e.into_string())
            }
        };

        // 1. Unauthorized sender returns should_reply: false, action: "skipped", zero LLM calls
        for (i, cmd) in ["/su", "/su 帮助", "/su 历史", "/su 回退"].iter().enumerate() {
            let unauth = run_router(
                &format!("trc_unauth_mode_{i}"),
                json!({
                    "command": cmd,
                    "sender": "stranger",
                    "allowed_senders": "alice"
                }),
            )
            .await
            .unwrap();
            assert_eq!(unauth.status, RunStatus::Completed);
            let v: Value = serde_json::from_str(unauth.final_output.as_deref().unwrap()).unwrap();
            assert_eq!(v["dispatched"], false, "{cmd}: {v}");
            assert_eq!(v["should_reply"], false, "{cmd}: {v}");
            assert_eq!(v["action"], "skipped", "{cmd}: {v}");
            assert_eq!(v["skipped_reason"], "unauthorized_sender", "{cmd}: {v}");
            assert_eq!(v["reply_message"], "");
            assert_eq!(unauth.total_tokens.total_tokens, 0);
        }

        // 2. Bare `/su` must NOT be clobbered by `question` input_schema default; returns `/su` guide!
        for (i, cmd) in ["/su", "/su 帮助", "/su?", "/su？", "/su -h", "/su --HELP"]
            .iter()
            .enumerate()
        {
            let help_run = run_router(
                &format!("trc_help_{i}"),
                json!({
                    "command": cmd,
                    "sender": "alice",
                    "allowed_senders": "alice"
                }),
            )
            .await
            .unwrap();
            assert_eq!(help_run.status, RunStatus::Completed, "{cmd}: {help_run:?}");
            assert_eq!(help_run.total_tokens.total_tokens, 0);
            let hv: Value = serde_json::from_str(help_run.final_output.as_deref().unwrap()).unwrap();
            assert_eq!(hv["dispatched"], false, "{cmd}: {hv}");
            assert_eq!(hv["should_reply"], true, "{cmd}: {hv}");
            assert_eq!(hv["action"], "help", "{cmd}: {hv}");
            let msg = hv["reply_message"].as_str().unwrap();
            assert!(msg.contains("### `/su` 指令使用指南"), "{msg}");
            assert!(msg.contains("`qa_intent_router`"), "{msg}");
            assert!(msg.contains("`issue_triage_loop`"), "{msg}");
            assert!(!msg.contains(BUILTIN_EVOLVE_WORKFLOW_NAME), "{msg}");
            assert!(msg.contains("默认目标：`qa_intent_router`"), "{msg}");
            assert!(msg.contains("/su 历史"), "{msg}");
            assert!(msg.contains("/su 回退"), "{msg}");
            assert!(msg.contains("/授权"), "{msg}");
            assert!(msg.ends_with("\n🌳 [AI]"), "{msg}");
        }

        // 3. `/su 回退` with zero revisions returns action: "revert_empty"
        let empty_rev = run_router(
            "trc_rev_empty",
            json!({
                "command": "/su 回退",
                "sender": "alice",
                "allowed_senders": "alice"
            }),
        )
        .await
        .unwrap();
        let ev_v: Value = serde_json::from_str(empty_rev.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(ev_v["dispatched"], false);
        assert_eq!(ev_v["should_reply"], true);
        assert_eq!(ev_v["action"], "revert_empty");
        assert!(ev_v["reply_message"].as_str().unwrap().ends_with("\n🌳 [AI]"));

        // 4. Create a promoted revision and a pending candidate approval, then test `/su 历史`
        let cand_promoted = stage_candidate(&store, &home, &ws_rec, "issue_triage_loop", "Add trace_id", None)
            .await
            .unwrap();
        write_candidate_files(
            &store,
            &home,
            &ws_rec.id,
            &cand_promoted.candidate_id,
            &BTreeMap::from([(
                "scripts/parse_timeout.ts".to_string(),
                "export default async function (input: { log: string }) {\n  return { parsed: `v2:${input.log}` };\n}\n".to_string(),
            )]),
        )
        .await
        .unwrap();
        let rep1 = verify_candidate(
            &store,
            &home,
            &ws_rec,
            &mock_models_map(),
            Some("mock-chat"),
            &resolver,
            &redactor,
            &cand_promoted.candidate_id,
            VerifyCandidateOptions::default(),
        )
        .await
        .unwrap();
        assert!(rep1.passed, "{rep1:?}");
        let rev1 = promote_candidate(&store, &home, &ws_rec, &cand_promoted.candidate_id, Some("Add trace_id v2"))
            .await
            .unwrap();
        assert!(std::fs::read_to_string(ws.join("scripts/parse_timeout.ts")).unwrap().contains("v2:"));

        // Spawn a dummy pending candidate.promote approval so `/su 历史` lists it
        let broker_pend = broker.clone();
        let ws_id_pend = ws_rec.id.clone();
        let pend_handle = tokio::spawn(async move {
            broker_pend
                .request_approval(
                    "trc_pend_hist",
                    "sess_pend_hist",
                    &ws_id_pend,
                    BUILTIN_EVOLVE_WORKFLOW_NAME,
                    "promote_changes",
                    "candidate.promote",
                    json!({ "candidate_id": "cand_hist_pending", "target_workflow": "qa_intent_router" }),
                    10_000,
                )
                .await
        });
        for _ in 0..50 {
            if !store.list_pending_approvals().await.unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        let hist_run = run_router(
            "trc_hist_1",
            json!({
                "command": "/su 历史",
                "sender": "alice",
                "allowed_senders": "alice"
            }),
        )
        .await
        .unwrap();
        assert_eq!(hist_run.total_tokens.total_tokens, 0);
        let hist_v: Value = serde_json::from_str(hist_run.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(hist_v["dispatched"], false);
        assert_eq!(hist_v["should_reply"], true);
        assert_eq!(hist_v["action"], "history");
        let h_msg = hist_v["reply_message"].as_str().unwrap();
        assert!(h_msg.contains("cand_hist_pending"), "{h_msg}");
        assert!(h_msg.contains(&rev1.revision.revision_id), "{h_msg}");
        assert!(h_msg.contains("Add trace_id v2"), "{h_msg}");
        assert!(h_msg.contains("promoted"), "{h_msg}");
        assert!(h_msg.ends_with("\n🌳 [AI]"), "{h_msg}");

        // Reject dummy pending approval before testing revert
        let _ = run_router(
            "trc_reject_dummy",
            json!({
                "apr_cmd": "/拒绝 cand_hist_pending cleanup",
                "sender": "alice",
                "allowed_senders": "alice"
            }),
        )
        .await
        .unwrap();
        let _ = pend_handle.await;

        // 5. `/su 回退` stages revert candidate (0 LLM tokens) and creates `evolve-revert` Run awaiting `/授权`
        let rev_cmd = run_router(
            "trc_su_revert_1",
            json!({
                "command": "/su 回退",
                "sender": "alice",
                "allowed_senders": "alice"
            }),
        )
        .await
        .unwrap();
        assert_eq!(rev_cmd.status, RunStatus::Completed, "{rev_cmd:?}");
        assert_eq!(rev_cmd.total_tokens.total_tokens, 0);
        let rv: Value = serde_json::from_str(rev_cmd.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(rv["dispatched"], true, "{rv}");
        assert_eq!(rv["should_reply"], true, "{rv}");
        assert_eq!(rv["action"], "revert", "{rv}");
        let rev_cand_id = rv["candidate_id"].as_str().unwrap().to_string();
        let rev_trace_id = rv["trace_id"].as_str().unwrap().to_string();
        assert!(rv["reply_message"].as_str().unwrap().ends_with("\n🌳 [AI]"));

        // Live file MUST remain untouched until `/授权`!
        assert!(std::fs::read_to_string(ws.join("scripts/parse_timeout.ts")).unwrap().contains("v2:"));

        // Wait until the background revert run enters WaitingApproval with candidate.promote
        for _ in 0..80 {
            if let Ok(Some(det)) = store.get_run_detail(&rev_trace_id).await
                && det.run.status == RunStatus::WaitingApproval
                && !det.approvals.is_empty()
            {
                assert_eq!(det.run.workflow_name, BUILTIN_REVERT_WORKFLOW_NAME);
                assert_eq!(det.run.source, "evolve-revert");
                assert_eq!(det.approvals[0].tool_name, "candidate.promote");
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }

        // 6. Approve via `builtin.approval` `/授权` -> promotes revert and records Reverted revision!
        let apr_res = run_router(
            "trc_apr_rev_1",
            json!({
                "apr_cmd": "/授权",
                "sender": "alice",
                "allowed_senders": "alice"
            }),
        )
        .await
        .unwrap();
        let apr_v: Value = serde_json::from_str(apr_res.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(apr_v["decided"], true, "{apr_v}");
        assert_eq!(apr_v["approved"], true, "{apr_v}");
        assert_eq!(apr_v["candidate_id"], rev_cand_id);

        for _ in 0..80 {
            if let Ok(Some(rec)) = store.get_run_record(&rev_trace_id).await
                && rec.status == RunStatus::Completed
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
        let finished_rev_run = store.get_run_record(&rev_trace_id).await.unwrap().unwrap();
        assert_eq!(finished_rev_run.status, RunStatus::Completed);
        assert!(
            std::fs::read_to_string(ws.join("scripts/parse_timeout.ts"))
                .unwrap()
                .contains("return { parsed: input.log }")
        );
        let latest_revs = list_revisions(&store, &ws_rec.id, None, 5).await.unwrap();
        assert_eq!(latest_revs[0].kind, RevisionKind::Reverted);

        // 7. Calling `/su 回退 <rev1>` now MUST fail safely with action: "revert_blocked" (revert_conflict)
        let blocked_rev = run_router(
            "trc_rev_blocked",
            json!({
                "command": format!("/su 回退 {}", rev1.revision.revision_id),
                "sender": "alice",
                "allowed_senders": "alice"
            }),
        )
        .await
        .unwrap();
        let bv: Value = serde_json::from_str(blocked_rev.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(bv["dispatched"], false, "{bv}");
        assert_eq!(bv["should_reply"], true, "{bv}");
        assert_eq!(bv["action"], "revert_blocked", "{bv}");
        assert_eq!(bv["skipped_reason"], "revert_conflict", "{bv}");
        assert!(bv["reply_message"].as_str().unwrap().contains("revert_conflict"));
        assert!(bv["reply_message"].as_str().unwrap().ends_with("\n🌳 [AI]"));
        assert!(
            std::fs::read_to_string(ws.join("scripts/parse_timeout.ts"))
                .unwrap()
                .contains("return { parsed: input.log }")
        );
    }

    #[tokio::test]
    async fn candidate_inspect_omits_oversized_tools_yaml_and_blocks_empty_diff_apply_and_promote() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("home");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&home).unwrap();
        setup_multi_workflow_workspace(&ws);

        // Append unrelated dummy tools so `config/tools.yaml` exceeds 24,000 chars.
        let mut big_tools = std::fs::read_to_string(ws.join("config/tools.yaml")).unwrap();
        for i in 0..180 {
            big_tools.push_str(&format!(
                "  - name: unrelated_dummy_tool_{i}\n    type: ts\n    runtime: sandbox\n    script: scripts/parse_timeout.ts\n    description: \"{}\"\n    parameters:\n      type: object\n      properties: {{}}\n",
                "x".repeat(120)
            ));
        }
        assert!(big_tools.chars().count() > 25_000);
        std::fs::write(ws.join("config/tools.yaml"), &big_tools).unwrap();

        let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
        let ws_rec = make_ws_record("ws-big-tools", &ws);
        store.upsert_workspace(&ws_rec).await.unwrap();

        let cand = stage_candidate(
            &store,
            &home,
            &ws_rec,
            "qa_intent_router",
            "inspect big tools",
            Some("trc_big_inspect"),
        )
        .await
        .unwrap();

        let mut inspect_wf = parse_workflow_markdown(&format!(
            r#"---
name: builtin.test_inspect_big
description: Inspect candidate with large tools.yaml
steps:
  - id: do_inspect
    type: tool
    tool: candidate.inspect
    terminal: true
    args:
      candidate_id: "{}"
      target_workflow: "qa_intent_router"
---
"#,
            cand.candidate_id
        ))
        .unwrap();
        inspect_wf.is_builtin = true;

        let (tx, _) = broadcast::channel(16);
        let broker = Arc::new(ApprovalBroker::new(tx.clone(), store.clone()));
        let registry = build_registry(&home, &ws).await;
        let resolver = Arc::new(SecretResolver::new(home.clone(), Some(&ws)));
        let redactor = Arc::new(SecretRedactor::new());

        let sup = test_supervisor(
            &home,
            &ws_rec,
            mock_models_map(),
            Some("mock-chat".to_string()),
            &registry,
            &resolver,
            &redactor,
            &store,
            &broker,
            &tx,
        );

        let inspect_res = sup
            .run(&ws_rec.id, WorkflowTarget::Parsed(inspect_wf))
            .trace_id("trc_big_inspect")
            .session_id("sess_big_inspect")
            .input(json!({}))
            .source("evolve")
            .await
            .unwrap();

        let payload: Value =
            serde_json::from_str(inspect_res.final_output.as_deref().unwrap()).unwrap();
        assert!(
            payload["tools_yaml_files"].get("config/tools.yaml").is_none(),
            "oversized tools.yaml should be omitted from inline tools_yaml_files: {}",
            payload["tools_yaml_files"]
        );
        let omitted = &payload["omitted_large_tools_yaml_files"]["config/tools.yaml"];
        assert!(
            omitted["chars"].as_u64().unwrap_or(0) > 24_000,
            "{omitted}"
        );
        assert!(
            omitted["tool_count"].as_u64().unwrap_or(0) >= 182,
            "{omitted}"
        );
        let ref_tools = payload["referenced_tools"].as_array().unwrap();
        assert!(ref_tools.iter().any(|t| t["name"] == "inspect_timeout_log"));
        assert!(ref_tools.iter().any(|t| t["name"] == "analyze_req"));
        assert!(payload["referenced_scripts"]
            .get("scripts/parse_timeout.ts")
            .is_some());
        assert!(payload["referenced_scripts"]
            .get("scripts/analyze.ts")
            .is_some());

        // Applying an empty diff via `candidate.apply_changes` must fail with `no_effective_changes`.
        let mut empty_apply_wf = parse_workflow_markdown(&format!(
            r#"---
name: builtin.test_empty_apply
steps:
  - id: do_apply
    type: tool
    tool: candidate.apply_changes
    terminal: true
    args:
      candidate_id: "{}"
      summary: "Empty"
      files_to_write: []
      files_to_delete: []
---
"#,
            cand.candidate_id
        ))
        .unwrap();
        empty_apply_wf.is_builtin = true;
        let apply_res = sup
            .run(&ws_rec.id, WorkflowTarget::Parsed(empty_apply_wf))
            .trace_id("trc_empty_apply")
            .session_id("sess_empty_apply")
            .input(json!({}))
            .source("evolve")
            .await
            .unwrap();
        assert_eq!(apply_res.status, RunStatus::Failed);
        assert!(
            apply_res
                .error
                .as_deref()
                .unwrap_or("")
                .contains("no_effective_changes"),
            "{apply_res:?}"
        );

        // Even if verified directly, `promote_candidate` refuses zero-diff candidates.
        std::fs::write(
            ws.join("workflows/simple_noop.md"),
            "---\nname: simple_noop\nsteps:\n  - id: done\n    type: end\n---\n## done\nok\n",
        )
        .unwrap();
        let cand_zero = stage_candidate(
            &store,
            &home,
            &ws_rec,
            "simple_noop",
            "zero diff verify",
            Some("trc_zero_verify"),
        )
        .await
        .unwrap();
        let rep = verify_candidate(
            &store,
            &home,
            &ws_rec,
            &mock_models_map(),
            Some("mock-chat"),
            &resolver,
            &redactor,
            &cand_zero.candidate_id,
            VerifyCandidateOptions::default(),
        )
        .await
        .unwrap();
        assert!(rep.passed, "{rep:?}");
        let promote_err =
            promote_candidate(&store, &home, &ws_rec, &cand_zero.candidate_id, None)
                .await
                .unwrap_err();
        assert!(promote_err.contains("no_effective_changes"), "{promote_err}");
    }

    #[tokio::test]
    async fn builtin_approval_and_su_history_handle_pending_evolve_human_inputs() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("home");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&home).unwrap();
        setup_multi_workflow_workspace(&ws);

        std::fs::write(
            ws.join("workflows/router_hi.md"),
            r#"---
name: router_hi
input_schema:
  type: object
  properties:
    command: { type: string, default: "" }
    apr_cmd: { type: string, default: "" }
    messages_json: { type: string, default: "" }
steps:
  - id: route
    type: branch
    on: "empty:{{input.command?}}"
    cases:
      "empty:": do_apr
      default: do_su
  - id: do_su
    type: tool
    tool: builtin.evolve
    terminal: true
    args:
      command: "{{input.command}}"
      default_workflow: "qa_intent_router"
      sender: "alice"
      allowed_senders: "alice"
      notify: false
  - id: do_apr
    type: tool
    tool: builtin.approval
    terminal: true
    args:
      op: "{{input.apr_cmd}}"
      messages_json: "{{input.messages_json?}}"
      allowed_senders: ["owner"]
      groups: "研发群"
---
"#,
        )
        .unwrap();

        let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
        let ws_rec = make_ws_record("ws-hi-core", &ws);
        store.upsert_workspace(&ws_rec).await.unwrap();

        let wf = parse_workflow_markdown(
            &std::fs::read_to_string(ws.join("workflows/router_hi.md")).unwrap(),
        )
        .unwrap();
        let (tx, _) = broadcast::channel(32);
        let broker = Arc::new(ApprovalBroker::new(tx.clone(), store.clone()));
        let registry = build_registry(&home, &ws).await;
        let resolver = Arc::new(SecretResolver::new(home.clone(), Some(&ws)));
        let redactor = Arc::new(SecretRedactor::new());

        let now = Utc::now().to_rfc3339();
        for (trace_id, cand_id) in [
            ("trc_hi_clarify", "cand_hi_clarify"),
            ("trc_hi_sample", "cand_hi_sample"),
        ] {
            store
                .insert_run(&RunRecord {
                    trace_id: trace_id.to_string(),
                    session_id: format!("sess_{trace_id}"),
                    workspace_id: ws_rec.id.clone(),
                    workspace_name: ws_rec.name.clone(),
                    workflow_name: BUILTIN_EVOLVE_WORKFLOW_NAME.to_string(),
                    source: "evolve".to_string(),
                    origin: RunOrigin::new("manual", None),
                    actor: Actor::local(),
                    parent_trace_id: None,
                    conversation_key: None,
                    conversation_owner: None,
                    status: RunStatus::WaitingInput,
                    input_json: json!({
                        "candidate_id": cand_id,
                        "target_workflow": "qa_intent_router",
                        "requirement": "test"
                    }),
                    final_output: None,
                    error: None,
                    total_tokens: TokenUsage::default(),
                    latency_ms: 0,
                    started_at: now.clone(),
                    finished_at: None,
                    recovery_events: Vec::new(),
                })
                .await
                .unwrap();
        }

        let broker_c = broker.clone();
        let ws_id_c = ws_rec.id.clone();
        let h1 = tokio::spawn(async move {
            broker_c
                .human_inputs
                .request_input_with_position(
                    "trc_hi_clarify",
                    "sess_trc_hi_clarify",
                    &ws_id_c,
                    BUILTIN_EVOLVE_WORKFLOW_NAME,
                    "ask_clarification",
                    "s:ask_clarification#v1/input",
                    json!({
                        "type": "object",
                        "required": ["answer"],
                        "properties": { "answer": { "type": "string" } }
                    }),
                    Some("Need detail".to_string()),
                    10_000,
                )
                .await
        });

        let broker_s = broker.clone();
        let ws_id_s = ws_rec.id.clone();
        let h2 = tokio::spawn(async move {
            broker_s
                .human_inputs
                .request_input_with_position(
                    "trc_hi_sample",
                    "sess_trc_hi_sample",
                    &ws_id_s,
                    BUILTIN_EVOLVE_WORKFLOW_NAME,
                    "ask_sample_input",
                    "s:ask_sample_input#v1/input",
                    json!({
                        "type": "object",
                        "required": ["sample_input_json"],
                        "properties": { "sample_input_json": { "type": "string" } }
                    }),
                    Some("Need JSON".to_string()),
                    10_000,
                )
                .await
        });

        for _ in 0..50 {
            if store.list_pending_human_inputs().await.unwrap().len() == 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(store.list_pending_human_inputs().await.unwrap().len(), 2);

        let sup = test_supervisor(
            &home,
            &ws_rec,
            mock_models_map(),
            Some("mock-chat".to_string()),
            &registry,
            &resolver,
            &redactor,
            &store,
            &broker,
            &tx,
        );

        let run_wf = |trace: &str, input: Value| {
            let sup_c = sup.clone();
            let ws_id = ws_rec.id.clone();
            let wf_c = wf.clone();
            let trace_s = trace.to_string();
            async move {
                sup_c
                    .run(&ws_id, WorkflowTarget::Parsed(wf_c))
                    .trace_id(trace_s.clone())
                    .session_id(format!("sess_{trace_s}"))
                    .input(input)
                    .source("manual")
                    .await
                    .map_err(|e| e.into_string())
            }
        };

        // 1. `builtin.approval` list includes pending `human_inputs` hydrated with candidate_id
        let list_run = run_wf("trc_list_hi", json!({ "apr_cmd": "list" })).await.unwrap();
        let list_v: Value = serde_json::from_str(list_run.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(list_v["has_pending"], true, "{list_v}");
        assert_eq!(list_v["count"], 2, "{list_v}");
        let hi_arr = list_v["human_inputs"].as_array().unwrap();
        assert_eq!(hi_arr.len(), 2);
        assert!(hi_arr.iter().any(|x| x["candidate_id"] == "cand_hi_clarify"));
        assert!(hi_arr.iter().any(|x| x["candidate_id"] == "cand_hi_sample"));

        // 2. `/su 历史` includes WaitingInput candidates
        let hist_run = run_wf("trc_hist_hi", json!({ "command": "/su 历史" })).await.unwrap();
        let hist_v: Value = serde_json::from_str(hist_run.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(hist_v["pending_count"], 2, "{hist_v}");
        let hist_msg = hist_v["reply_message"].as_str().unwrap();
        assert!(hist_msg.contains("cand_hi_clarify"), "{hist_msg}");
        assert!(hist_msg.contains("cand_hi_sample"), "{hist_msg}");
        assert!(hist_msg.contains("ask_clarification"), "{hist_msg}");
        assert!(hist_msg.contains("ask_sample_input"), "{hist_msg}");
        assert!(hist_msg.contains("/回复"), "{hist_msg}");

        // 3. Invalid non-JSON `/回复` for `ask_sample_input` does NOT consume or resolve it
        let bad_sample = run_wf(
            "trc_bad_sample",
            json!({
                "apr_cmd": "decide_from_messages",
                "messages_json": json!([{
                    "group": "研发群",
                    "messages": [{ "id": "m_bad_json", "sender": "owner", "is_self": true, "content": "/回复 cand_hi_sample not_json" }]
                }]).to_string()
            }),
        )
        .await
        .unwrap();
        let bad_v: Value = serde_json::from_str(bad_sample.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(bad_v["decided"], false, "{bad_v}");
        assert_eq!(store.list_pending_human_inputs().await.unwrap().len(), 2);

        // 4. `/回复 cand_hi_clarify ...` submits clarification answer
        let ok_clarify = run_wf(
            "trc_ok_clarify",
            json!({
                "apr_cmd": "decide_from_messages",
                "messages_json": json!([{
                    "group": "研发群",
                    "messages": [{ "id": "m_reply_1", "sender": "owner", "is_self": true, "content": "/回复 cand_hi_clarify 这是补充说明" }]
                }]).to_string()
            }),
        )
        .await
        .unwrap();
        let ok_v: Value = serde_json::from_str(ok_clarify.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(ok_v["decided"], true, "{ok_v}");
        assert_eq!(ok_v["action"], "input_submitted", "{ok_v}");
        assert_eq!(ok_v["candidate_id"], "cand_hi_clarify");
        let (_, out1) = h1.await.unwrap();
        match out1 {
            marklet_core::engine::approval::HumanInputOutcome::Submitted(val) => {
                assert_eq!(val["answer"], "这是补充说明");
            }
            other => panic!("expected Submitted, got {other:?}"),
        }

        // 5. `/拒绝 cand_hi_sample 取消了` cancels pending sample input run
        let rej_sample = run_wf(
            "trc_rej_sample",
            json!({
                "apr_cmd": "decide_from_messages",
                "messages_json": json!([{
                    "group": "研发群",
                    "messages": [{ "id": "m_rej_s", "sender": "owner", "is_self": true, "content": "/拒绝 cand_hi_sample 取消了" }]
                }]).to_string()
            }),
        )
        .await
        .unwrap();
        let rj_v: Value = serde_json::from_str(rej_sample.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(rj_v["decided"], true, "{rj_v}");
        assert_eq!(rj_v["action"], "input_rejected", "{rj_v}");
        assert_eq!(rj_v["approved"], false);
        assert_eq!(rj_v["candidate_id"], "cand_hi_sample");
        let (_, out2) = h2.await.unwrap();
        assert!(matches!(
            out2,
            marklet_core::engine::approval::HumanInputOutcome::Cancelled
        ));
    }

    #[tokio::test]
    async fn workspace_readonly_primitives_catalog_search_read_and_path_isolation() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("home");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(ws.join("workflows")).unwrap();
        std::fs::create_dir_all(ws.join("scripts")).unwrap();
        std::fs::create_dir_all(ws.join("prompts")).unwrap();
        std::fs::create_dir_all(ws.join("config")).unwrap();

        std::fs::write(ws.join(".env"), "TOP_SECRET=super_sensitive_token\n").unwrap();
        std::fs::write(
            ws.join("config/connections.yaml"),
            "connections:\n  - name: db_conn\n    kind: postgres\n    url: postgres://user:pass@localhost/db\n",
        )
        .unwrap();
        std::fs::write(
            ws.join("config/tools.yaml"),
            r#"tools:
  - name: save_todos_cache
    type: ts
    runtime: sandbox
    description: Persist todos cache and emit Team assignment alert
    code: |
      export default async function(input: { teamId: string }) {
        const title = "【Team 新转派提醒】";
        const link = `https://devops.example.com/_team/item/${input.teamId}`;
        return { title, link, notified: true };
      }
"#,
        )
        .unwrap();
        std::fs::write(
            ws.join("workflows/sync_todos.md"),
            r#"---
name: sync_todos
description: Sync team todos and alert newly assigned items
schedule:
  cron: "*/5 * * * *"
steps:
  - id: save_cache
    type: tool
    tool: save_todos_cache
    terminal: true
    args:
      teamId: "T-100"
---
"#,
        )
        .unwrap();

        let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
        let ws_rec = make_ws_record("ws-ro-prims", &ws);
        store.upsert_workspace(&ws_rec).await.unwrap();
        let registry = build_registry(&home, &ws).await;
        let resolver = Arc::new(SecretResolver::new(home.clone(), Some(&ws)));
        let redactor = Arc::new(SecretRedactor::new());
        let (tx, _) = broadcast::channel(32);
        let broker = Arc::new(ApprovalBroker::new(tx.clone(), store.clone()));

        let sup = test_supervisor(
            &home,
            &ws_rec,
            mock_models_map(),
            Some("mock-chat".to_string()),
            &registry,
            &resolver,
            &redactor,
            &store,
            &broker,
            &tx,
        );

        let run_builtin_wf = |trace: &str, yaml_body: &str, input: Value| {
            let mut wf = parse_workflow_markdown(yaml_body).unwrap();
            wf.is_builtin = true;
            let sup_c = sup.clone();
            let ws_id = ws_rec.id.clone();
            let trace_s = trace.to_string();
            async move {
                sup_c
                    .run(&ws_id, WorkflowTarget::Parsed(wf))
                    .trace_id(trace_s.clone())
                    .session_id(format!("sess_{trace_s}"))
                    .input(input)
                    .source("query")
                    .await
                    .map_err(|e| e.into_string())
            }
        };

        // 1. workspace_catalog
        let cat_run = run_builtin_wf(
            "trc_cat",
            r#"---
name: test.cat
steps:
  - id: cat
    type: tool
    tool: candidate.workspace_catalog
    terminal: true
    args:
      question: "Team 新转派提醒"
---
"#,
            json!({}),
        )
        .await
        .unwrap();
        assert_eq!(cat_run.status, RunStatus::Completed, "{cat_run:?}");
        let cat_v: Value = serde_json::from_str(cat_run.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(cat_v["total_workflows"], 1, "{cat_v}");
        assert_eq!(cat_v["workflows"][0]["name"], "sync_todos", "{cat_v}");
        assert_eq!(
            cat_v["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["name"] == "save_todos_cache")
                .and_then(|t| t["has_inline_code"].as_bool()),
            Some(true),
            "{cat_v}"
        );

        // 2. workspace_search finds inline tool in config/tools.yaml with hint_tool_name
        let search_run = run_builtin_wf(
            "trc_search",
            r#"---
name: test.search
steps:
  - id: s
    type: tool
    tool: candidate.workspace_search
    terminal: true
    args:
      query: "Team 新转派提醒"
---
"#,
            json!({}),
        )
        .await
        .unwrap();
        assert_eq!(search_run.status, RunStatus::Completed, "{search_run:?}");
        let search_v: Value =
            serde_json::from_str(search_run.final_output.as_deref().unwrap()).unwrap();
        let hits = search_v["matches"].as_array().unwrap();
        assert!(!hits.is_empty(), "{search_v}");
        assert_eq!(hits[0]["path"], "config/tools.yaml", "{hits:?}");
        assert_eq!(hits[0]["hint_tool_name"], "save_todos_cache", "{hits:?}");

        // 3. workspace_read reads inline tool definition and workflow definition
        let read_tool_run = run_builtin_wf(
            "trc_read_tool",
            r#"---
name: test.read_tool
steps:
  - id: r
    type: tool
    tool: candidate.workspace_read
    terminal: true
    args:
      tool_name: "save_todos_cache"
---
"#,
            json!({}),
        )
        .await
        .unwrap();
        assert_eq!(read_tool_run.status, RunStatus::Completed, "{read_tool_run:?}");
        let rt_v: Value =
            serde_json::from_str(read_tool_run.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(rt_v["mode"], "tool");
        assert_eq!(rt_v["source_file"], "config/tools.yaml");
        assert!(
            rt_v["tool"]["code"]
                .as_str()
                .unwrap_or("")
                .contains("【Team 新转派提醒】"),
            "{rt_v}"
        );

        let read_wf_run = run_builtin_wf(
            "trc_read_wf",
            r#"---
name: test.read_wf
steps:
  - id: r
    type: tool
    tool: candidate.workspace_read
    terminal: true
    args:
      workflow_name: "sync_todos"
---
"#,
            json!({}),
        )
        .await
        .unwrap();
        assert_eq!(read_wf_run.status, RunStatus::Completed, "{read_wf_run:?}");
        let rwf_v: Value =
            serde_json::from_str(read_wf_run.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(rwf_v["mode"], "workflow");
        assert_eq!(rwf_v["path"], "workflows/sync_todos.md");
        assert!(rwf_v["content"]
            .as_str()
            .unwrap_or("")
            .contains("save_todos_cache"));

        // 4. Sensitive and escaping paths are strictly refused
        for (idx, bad_path) in [".env", "config/connections.yaml", "../outside.md"]
            .into_iter()
            .enumerate()
        {
            let err_run = run_builtin_wf(
                &format!("trc_bad_read_{idx}"),
                &format!(
                    "---\nname: test.bad_read\nsteps:\n  - id: r\n    type: tool\n    tool: candidate.workspace_read\n    terminal: true\n    args:\n      path: \"{bad_path}\"\n---\n"
                ),
                json!({}),
            )
            .await
            .unwrap();
            assert_eq!(err_run.status, RunStatus::Failed, "{bad_path}: {err_run:?}");
            let msg = err_run.error.as_deref().unwrap_or("");
            assert!(
                msg.contains("forbidden_read_path") || msg.contains("unsafe_path"),
                "{bad_path} unexpected error: {msg}"
            );
        }
    }

    #[tokio::test]
    async fn builtin_evolve_su_query_mode_routing_vs_evolve() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("home");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&home).unwrap();
        setup_multi_workflow_workspace(&ws);
        std::fs::write(
            ws.join("workflows/watcher.md"),
            r#"---
name: watcher
input_schema:
  type: object
  properties:
    command:
      type: string
steps:
  - id: ev
    type: tool
    tool: builtin.evolve
    terminal: true
    args:
      command: "{{input.command?}}"
      default_workflow: qa_intent_router
      sender: alice
      allowed_senders: ["alice"]
      notify: false
---
"#,
        )
        .unwrap();

        let wf_dir = ws.join("workflows");
        assert!(resolve_workspace_workflow_name(&wf_dir, BUILTIN_QUERY_WORKSPACE_WORKFLOW_NAME).is_err());

        let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
        let ws_rec = make_ws_record("ws-su-q", &ws);
        store.upsert_workspace(&ws_rec).await.unwrap();
        let registry = build_registry(&home, &ws).await;
        let resolver = Arc::new(SecretResolver::new(home.clone(), Some(&ws)));
        let redactor = Arc::new(SecretRedactor::new());
        let (tx, _) = broadcast::channel(32);
        let broker = Arc::new(ApprovalBroker::new(tx.clone(), store.clone()));
        let watcher_wf =
            parse_workflow_markdown(&std::fs::read_to_string(ws.join("workflows/watcher.md")).unwrap())
                .unwrap();

        let mut cfg = SupervisorConfig::new(home.clone()).with_events_and_broker(tx, broker);
        cfg.approval_timeout_ms = 5_000;
        let scripted_llm = Arc::new(ScriptedLlmAdapter::new(vec![
            ScriptedTurn::Text("Answer 1".into()),
            ScriptedTurn::Text("Answer 2".into()),
            ScriptedTurn::Text("Answer 3".into()),
        ]));
        let sup = RunSupervisor::for_test_snapshot_with(
            cfg,
            HostWorkspaceSnapshot {
                workspace: ws_rec.clone(),
                workspace_config: Default::default(),
                actors_file: Default::default(),
                models: mock_models_map(),
                default_model: Some("mock-chat".to_string()),
                registry,
                resolver,
                redactor,
            },
            store.clone(),
            scripted_llm,
            LeasePolicy::Unleased,
        );

        let run_cmd = |trace: &str, cmd: &str| {
            let sup_c = sup.clone();
            let ws_id = ws_rec.id.clone();
            let wf_c = watcher_wf.clone();
            let trace_s = trace.to_string();
            let cmd_s = cmd.to_string();
            async move {
                sup_c
                    .run(&ws_id, WorkflowTarget::Parsed(wf_c))
                    .trace_id(trace_s.clone())
                    .session_id(format!("sess_{trace_s}"))
                    .input(json!({ "command": cmd_s }))
                    .source("manual")
                    .await
                    .map_err(|e| e.into_string())
            }
        };

        // 1. Bare `/su 查` returns usage guide (`query_help`) without dispatch
        let r_help = run_cmd("trc_qh", "/su 查").await.unwrap();
        let v_help: Value = serde_json::from_str(r_help.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(v_help["action"], "query_help");
        assert_eq!(v_help["dispatched"], false);
        assert_eq!(v_help["should_reply"], true);
        assert!(v_help["reply_message"].as_str().unwrap().ends_with("\n🌳 [AI]"));

        // 2. Explicit `/su 查 ...` routes to whole-workspace query (no default_workflow leak)
        let r_q1 = run_cmd(
            "trc_q1",
            "/su 查 Team 新转派提醒 这个是哪个工作流，其大致实现逻辑这样吗",
        )
        .await
        .unwrap();
        let v_q1: Value = serde_json::from_str(r_q1.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(v_q1["action"], "query");
        assert_eq!(v_q1["dispatched"], true);
        assert_eq!(v_q1["candidate_id"], "");
        assert_eq!(v_q1["target_workflow"], "");
        let q1_rec = store
            .get_run_record(v_q1["trace_id"].as_str().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(q1_rec.workflow_name, BUILTIN_QUERY_WORKSPACE_WORKFLOW_NAME);
        assert_eq!(q1_rec.source, "query");

        // 3. Natural-language `/su ...` without `查`, even with a quoted mutation keyword in quote block
        let r_q2 = run_cmd(
            "trc_q2",
            "/su Team 新转派提醒 这个是哪个工作流，其大致实现逻辑这样吗\n\n[企微引用消息]\n标题：需要优化接口\n【Team 新转派提醒】",
        )
        .await
        .unwrap();
        let v_q2: Value = serde_json::from_str(r_q2.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(v_q2["action"], "query");
        assert_eq!(v_q2["dispatched"], true);
        assert!(v_q2["requirement"]
            .as_str()
            .unwrap()
            .contains("[企微引用消息]"));
        let q2_rec = store
            .get_run_record(v_q2["trace_id"].as_str().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(q2_rec.workflow_name, BUILTIN_QUERY_WORKSPACE_WORKFLOW_NAME);

        // 4. Scoped `/su 查 @issue_triage_loop` populates target_workflow & non-empty question
        let r_q3 = run_cmd("trc_q3", "/su 查 @issue_triage_loop").await.unwrap();
        let v_q3: Value = serde_json::from_str(r_q3.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(v_q3["action"], "query");
        assert_eq!(v_q3["target_workflow"], "issue_triage_loop");
        assert!(!v_q3["requirement"].as_str().unwrap().trim().is_empty());

        // 5. Real optimization commands still dispatch to `evolve`
        let r_e1 = run_cmd("trc_e1", "/su 把超时日志的 trace_id 也提取出来").await.unwrap();
        let v_e1: Value = serde_json::from_str(r_e1.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(v_e1["action"], "evolve");
        let e1_rec = store
            .get_run_record(v_e1["trace_id"].as_str().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(e1_rec.workflow_name, BUILTIN_EVOLVE_WORKFLOW_NAME);
        assert_eq!(e1_rec.source, "evolve");

        let r_e2 = run_cmd("trc_e2", "/su @issue_triage_loop 优化输出结构").await.unwrap();
        let v_e2: Value = serde_json::from_str(r_e2.final_output.as_deref().unwrap()).unwrap();
        assert_eq!(v_e2["action"], "evolve");
        let e2_rec = store
            .get_run_record(v_e2["trace_id"].as_str().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(e2_rec.input_json["target_workflow"], "issue_triage_loop");
    }

    fn setup_pure_tool_workspace(ws: &Path) {
        std::fs::create_dir_all(ws.join("workflows")).unwrap();
        std::fs::create_dir_all(ws.join("scripts")).unwrap();
        std::fs::create_dir_all(ws.join("config")).unwrap();
        std::fs::write(
            ws.join("scripts/parse_timeout.ts"),
            "export default async function(input: { log: string }) { return { parsed: input.log }; }\n",
        )
        .unwrap();
        std::fs::write(
            ws.join("config/tools.yaml"),
            r#"tools:
  - name: inspect_timeout_log
    type: ts
    runtime: sandbox
    script: scripts/parse_timeout.ts
    description: Parse timeout log
    parameters:
      type: object
      required: [log]
      properties:
        log:
          type: string
"#,
        )
        .unwrap();
        std::fs::write(
            ws.join("workflows/pure_tool_router.md"),
            r#"---
name: pure_tool_router
steps:
  - id: parse
    type: tool
    tool: inspect_timeout_log
    args:
      log: "timeout"
    terminal: true
---
"#,
        )
        .unwrap();
    }

    #[tokio::test]
    async fn revert_workflow_recovers_after_simulated_crash_without_llm_models_and_calls_promotion_before_run_finished() {
        use marklet_core::engine::approval::ApprovalDecision;
        use std::future::Future;
        use std::pin::Pin;

        struct OrderingHost {
            inner: SnapshotSupervisorHost,
            order_log: Arc<Mutex<Vec<String>>>,
        }

        impl SupervisorHost for OrderingHost {
            fn lease_policy(&self) -> &LeasePolicy {
                self.inner.lease_policy()
            }

            fn load_workspace_snapshot<'a>(
                &'a self,
                workspace_id: &'a str,
            ) -> Pin<Box<dyn Future<Output = Result<HostWorkspaceSnapshot, SupervisorError>> + Send + 'a>> {
                self.inner.load_workspace_snapshot(workspace_id)
            }

            fn prepare_workflow<'a>(
                &'a self,
                workspace_id: &'a str,
                workflow_name: &'a str,
                mode: WorkflowPrepareMode,
            ) -> Pin<Box<dyn Future<Output = Result<marklet_core::config::workflow::ParsedWorkflow, SupervisorError>> + Send + 'a>> {
                self.inner.prepare_workflow(workspace_id, workflow_name, mode)
            }

            fn on_candidate_promoted<'a>(
                &'a self,
                workspace_id: &'a str,
            ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
                let log = self.order_log.clone();
                let ws_id = workspace_id.to_string();
                Box::pin(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    log.lock().unwrap().push(format!("promoted:{ws_id}"));
                })
            }
        }

        let dir = tempdir().unwrap();
        let home = dir.path().join("home");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&home).unwrap();
        setup_pure_tool_workspace(&ws);

        let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
        let ws_rec = make_ws_record("ws-rev-nomodel", &ws);
        store.upsert_workspace(&ws_rec).await.unwrap();

        let rev1 = marklet_core::evolution::create_manual_revision(
            &store,
            &ws_rec,
            Some("pure_tool_router"),
            "Baseline v1",
        )
        .await
        .unwrap();

        // Apply v2 change and promote without any LLM models configured in workspace.
        let cand_v2 = stage_candidate(
            &store,
            &home,
            &ws_rec,
            "pure_tool_router",
            "Upgrade script to v2",
            None,
        )
        .await
        .unwrap();
        let mut files_v2 = BTreeMap::new();
        files_v2.insert(
            "scripts/parse_timeout.ts".to_string(),
            "export default async function(input: { log: string }) { return { parsed: 'v2:' + input.log }; }\n"
                .to_string(),
        );
        marklet_core::evolution::write_candidate_files(
            &store,
            &home,
            &ws_rec.id,
            &cand_v2.candidate_id,
            &files_v2,
        )
        .await
        .unwrap();
        let resolver = Arc::new(SecretResolver::new(home.clone(), Some(&ws)));
        let redactor = Arc::new(SecretRedactor::new());
        let rep = marklet_core::evolution::verify_candidate(
            &store,
            &home,
            &ws_rec,
            &BTreeMap::new(),
            None,
            &resolver,
            &redactor,
            &cand_v2.candidate_id,
            VerifyCandidateOptions::default(),
        )
        .await
        .unwrap();
        assert!(rep.passed, "{rep:?}");
        marklet_core::evolution::promote_candidate(
            &store,
            &home,
            &ws_rec,
            &cand_v2.candidate_id,
            Some("Promote v2"),
        )
        .await
        .unwrap();
        assert!(std::fs::read_to_string(ws.join("scripts/parse_timeout.ts")).unwrap().contains("v2:"));

        let registry = build_registry(&home, &ws).await;
        let snapshot = HostWorkspaceSnapshot {
            workspace: ws_rec.clone(),
            workspace_config: Default::default(),
            actors_file: Default::default(),
            models: BTreeMap::new(),
            default_model: None,
            registry,
            resolver,
            redactor,
        };

        // sup1 (no LLM models at all) launches builtin.revert_workflow
        let sup1 = RunSupervisor::new(
            SupervisorConfig::new(home.clone()),
            store.clone(),
            Arc::new(SnapshotSupervisorHost::new(
                snapshot.clone(),
                LeasePolicy::Recoverable {
                    executor_id: "exec-1".to_string(),
                    lease_ttl_ms: 5_000,
                },
            )),
            Arc::new(LiveLlmAdapter),
        );
        let handle = sup1
            .revert(&ws_rec.id, &rev1.revision.revision_id, RevertMode::RestoreSnapshot)
            .spawn()
            .await
            .expect("revert without models must succeed");
        let rev_trace = handle.initial.trace_id.clone();
        assert_eq!(handle.initial.workflow_name, BUILTIN_REVERT_WORKFLOW_NAME);

        let mut approval_id = None;
        for _ in 0..80 {
            if let Ok(Some(det)) = store.get_run_detail(&rev_trace).await
                && det.run.status == RunStatus::WaitingApproval
                && !det.approvals.is_empty()
            {
                approval_id = Some(det.approvals[0].approval_id.clone());
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
        let orig_apr_id = approval_id.expect("revert should pause at candidate.promote");

        // Simulate crash of sup1 and release/expire exec-1's lease so sup2 can adopt immediately.
        drop(handle);
        drop(sup1);
        store
            .release_executor_leases("exec-1", &(Utc::now() - Duration::seconds(5)).to_rfc3339())
            .await
            .unwrap();

        let order_log = Arc::new(Mutex::new(Vec::<String>::new()));
        let host2 = Arc::new(OrderingHost {
            inner: SnapshotSupervisorHost::new(
                snapshot,
                LeasePolicy::Recoverable {
                    executor_id: "exec-2".to_string(),
                    lease_ttl_ms: 5_000,
                },
            ),
            order_log: order_log.clone(),
        });
        let sup2 = RunSupervisor::new(
            SupervisorConfig::new(home.clone()),
            store.clone(),
            host2,
            Arc::new(LiveLlmAdapter),
        );
        let mut rx2 = sup2.subscribe_events();
        let order_evt_log = order_log.clone();
        let rev_trace_evt = rev_trace.clone();
        let evt_listener = tokio::spawn(async move {
            while let Ok(evt) = rx2.recv().await {
                if let RunEvent::RunFinished { run, .. } = evt
                    && run.trace_id == rev_trace_evt
                {
                    order_evt_log.lock().unwrap().push(format!("finished:{}", run.status.as_str()));
                    break;
                }
            }
        });

        let report = sup2.adopt_expired_runs().await;
        assert_eq!(report.adopted_active, 1, "{report:?}");

        // Wait until recovered run re-arms the exact approval_id in WaitingApproval.
        let mut rearmed = false;
        for _ in 0..80 {
            if let Ok(Some(det)) = store.get_run_detail(&rev_trace).await
                && det.run.status == RunStatus::WaitingApproval
                && !det.run.recovery_events.is_empty()
            {
                rearmed = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
        assert!(rearmed, "recovered revert run did not re-arm WaitingApproval");

        sup2.approval_broker()
            .decide(
                &orig_apr_id,
                ApprovalDecision {
                    approved: true,
                    reason: Some("Approve recovered revert".to_string()),
                    decided_by: "tester".to_string(),
                    edited_args: None,
                },
            )
            .await
            .unwrap();

        evt_listener.await.unwrap();
        let log_snapshot = order_log.lock().unwrap().clone();
        assert_eq!(
            log_snapshot,
            vec![format!("promoted:{}", ws_rec.id), "finished:completed".to_string()],
            "on_candidate_promoted must complete strictly before RunFinished"
        );
        assert!(
            std::fs::read_to_string(ws.join("scripts/parse_timeout.ts"))
                .unwrap()
                .contains("return { parsed: input.log }")
        );
    }

    #[tokio::test]
    async fn candidate_auto_discards_on_cancel_reject_and_ephemeral_cli_direct_interruption() {
        use marklet_core::engine::approval::ApprovalDecision;

        let dir = tempdir().unwrap();
        let home = dir.path().join("home");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&home).unwrap();
        setup_pure_tool_workspace(&ws);

        let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
        let ws_rec = make_ws_record("ws-cand-discard", &ws);
        store.upsert_workspace(&ws_rec).await.unwrap();
        let rev1 = marklet_core::evolution::create_manual_revision(
            &store,
            &ws_rec,
            Some("pure_tool_router"),
            "Baseline",
        )
        .await
        .unwrap();
        let cand_v2 = stage_candidate(
            &store,
            &home,
            &ws_rec,
            "pure_tool_router",
            "v2",
            None,
        )
        .await
        .unwrap();
        let mut files_v2 = BTreeMap::new();
        files_v2.insert(
            "scripts/parse_timeout.ts".to_string(),
            "export default async function(input: { log: string }) { return { parsed: 'v2' }; }\n"
                .to_string(),
        );
        marklet_core::evolution::write_candidate_files(
            &store,
            &home,
            &ws_rec.id,
            &cand_v2.candidate_id,
            &files_v2,
        )
        .await
        .unwrap();
        let resolver = Arc::new(SecretResolver::new(home.clone(), Some(&ws)));
        let redactor = Arc::new(SecretRedactor::new());
        let rep = marklet_core::evolution::verify_candidate(
            &store,
            &home,
            &ws_rec,
            &mock_models_map(),
            Some("mock-chat"),
            &resolver,
            &redactor,
            &cand_v2.candidate_id,
            VerifyCandidateOptions::default(),
        )
        .await
        .unwrap();
        assert!(rep.passed, "{rep:?}");
        marklet_core::evolution::promote_candidate(&store, &home, &ws_rec, &cand_v2.candidate_id, None)
            .await
            .unwrap();

        let registry = build_registry(&home, &ws).await;
        let snapshot = HostWorkspaceSnapshot {
            workspace: ws_rec.clone(),
            workspace_config: Default::default(),
            actors_file: Default::default(),
            models: mock_models_map(),
            default_model: Some("mock-chat".to_string()),
            registry,
            resolver,
            redactor,
        };

        // 1. Cancel paused revert run -> candidate auto-discarded
        let sup_rec = RunSupervisor::new(
            SupervisorConfig::new(home.clone()),
            store.clone(),
            Arc::new(SnapshotSupervisorHost::new(
                snapshot.clone(),
                LeasePolicy::Recoverable {
                    executor_id: "exec-rec".to_string(),
                    lease_ttl_ms: 5_000,
                },
            )),
            Arc::new(LiveLlmAdapter),
        );
        let h_cancel = sup_rec
            .revert(&ws_rec.id, &rev1.revision.revision_id, RevertMode::RestoreSnapshot)
            .spawn()
            .await
            .unwrap();
        let cand_cancel = h_cancel.candidate_id.clone().unwrap();
        let trace_cancel = h_cancel.initial.trace_id.clone();
        for _ in 0..80 {
            if let Ok(Some(det)) = store.get_run_detail(&trace_cancel).await
                && det.run.status == RunStatus::WaitingApproval
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        sup_rec.cancel_run(&trace_cancel).await.unwrap();
        let _ = h_cancel.wait().await;
        let c1 = get_candidate(&store, &home, &ws_rec.id, &cand_cancel).await.unwrap();
        assert_eq!(c1.status, CandidateStatus::Discarded);

        // 2. Reject approval gate -> candidate auto-discarded
        let h_reject = sup_rec
            .revert(&ws_rec.id, &rev1.revision.revision_id, RevertMode::RestoreSnapshot)
            .spawn()
            .await
            .unwrap();
        let cand_reject = h_reject.candidate_id.clone().unwrap();
        let trace_reject = h_reject.initial.trace_id.clone();
        let mut rej_apr = None;
        for _ in 0..80 {
            if let Ok(Some(det)) = store.get_run_detail(&trace_reject).await
                && det.run.status == RunStatus::WaitingApproval
                && !det.approvals.is_empty()
            {
                rej_apr = Some(det.approvals[0].approval_id.clone());
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        sup_rec
            .approval_broker()
            .decide(
                &rej_apr.unwrap(),
                ApprovalDecision {
                    approved: false,
                    reason: Some("Reject revert".to_string()),
                    decided_by: "tester".to_string(),
                    edited_args: None,
                },
            )
            .await
            .unwrap();
        let _ = h_reject.wait().await;
        let c2 = get_candidate(&store, &home, &ws_rec.id, &cand_reject).await.unwrap();
        assert_eq!(c2.status, CandidateStatus::Discarded);

        // 3. Ephemeral cli-direct interruption -> daemon adopt_expired_runs fails run & discards candidate
        let sup_cli = RunSupervisor::new(
            SupervisorConfig::new(home.clone()),
            store.clone(),
            Arc::new(SnapshotSupervisorHost::new(
                snapshot,
                LeasePolicy::Ephemeral {
                    executor_id: "cli-direct:9999".to_string(),
                    lease_ttl_ms: 5_000,
                },
            )),
            Arc::new(LiveLlmAdapter),
        );
        let h_cli = sup_cli
            .revert(&ws_rec.id, &rev1.revision.revision_id, RevertMode::RestoreSnapshot)
            .spawn()
            .await
            .unwrap();
        let cand_cli = h_cli.candidate_id.clone().unwrap();
        let trace_cli = h_cli.initial.trace_id.clone();
        for _ in 0..80 {
            if let Ok(Some(det)) = store.get_run_detail(&trace_cli).await
                && det.run.status == RunStatus::WaitingApproval
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        drop(h_cli);
        drop(sup_cli);
        store
            .release_executor_leases(
                "cli-direct:9999",
                &(Utc::now() - Duration::seconds(5)).to_rfc3339(),
            )
            .await
            .unwrap();

        let report = sup_rec.adopt_expired_runs().await;
        assert_eq!(report.failed_interrupted, 1, "{report:?}");
        let rec_cli = store.get_run_record(&trace_cli).await.unwrap().unwrap();
        assert_eq!(rec_cli.status, RunStatus::Failed);
        assert!(
            rec_cli
                .error
                .as_deref()
                .unwrap_or("")
                .starts_with("cli_direct_interrupted:"),
            "{:?}",
            rec_cli.error
        );
        let c3 = get_candidate(&store, &home, &ws_rec.id, &cand_cli).await.unwrap();
        assert_eq!(c3.status, CandidateStatus::Discarded);
    }

    #[tokio::test]
    async fn recovery_reloads_promoted_candidate_in_flight_handles_removed_conversation_and_supervisor_lifecycle_guards() {
        use marklet_core::config::workflow::BUILTIN_REVERT_WORKFLOW_NAME;
        use marklet_core::engine::approval::ApprovalDecision;
        use marklet_core::engine::events::RunEvent;
        use marklet_core::llm::{LiveLlmAdapter, ScriptedLlmAdapter, ScriptedTurn};
        use marklet_core::supervisor::{
            HostWorkspaceSnapshot, LeasePolicy, RunSupervisor, SnapshotSupervisorHost,
            SupervisorConfig, SupervisorError, SupervisorHost, WorkflowPrepareMode, WorkflowTarget,
        };
        use std::future::Future;
        use std::pin::Pin;
        use std::sync::Mutex;
        use tokio::sync::broadcast;

        struct RecordingHost {
            inner: SnapshotSupervisorHost,
            promoted_calls: Arc<Mutex<Vec<String>>>,
            order_log: Arc<Mutex<Vec<String>>>,
        }

        impl SupervisorHost for RecordingHost {
            fn lease_policy(&self) -> &LeasePolicy {
                self.inner.lease_policy()
            }

            fn load_workspace_snapshot<'a>(
                &'a self,
                workspace_id: &'a str,
            ) -> Pin<Box<dyn Future<Output = Result<HostWorkspaceSnapshot, SupervisorError>> + Send + 'a>> {
                self.inner.load_workspace_snapshot(workspace_id)
            }

            fn prepare_workflow<'a>(
                &'a self,
                workspace_id: &'a str,
                workflow_name: &'a str,
                mode: WorkflowPrepareMode,
            ) -> Pin<Box<dyn Future<Output = Result<marklet_core::config::workflow::ParsedWorkflow, SupervisorError>> + Send + 'a>> {
                self.inner.prepare_workflow(workspace_id, workflow_name, mode)
            }

            fn on_candidate_promoted<'a>(
                &'a self,
                workspace_id: &'a str,
            ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
                let calls = self.promoted_calls.clone();
                let log = self.order_log.clone();
                let ws_id = workspace_id.to_string();
                Box::pin(async move {
                    calls.lock().unwrap().push(ws_id.clone());
                    log.lock().unwrap().push(format!("promoted:{ws_id}"));
                })
            }

            fn on_run_finished<'a>(
                &'a self,
                run: &'a RunRecord,
            ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
                let log = self.order_log.clone();
                let trace = run.trace_id.clone();
                Box::pin(async move {
                    log.lock().unwrap().push(format!("on_run_finished:{trace}"));
                })
            }
        }

        let dir = tempdir().unwrap();
        let home = dir.path().join("home");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&home).unwrap();
        setup_pure_tool_workspace(&ws);

        let store = Arc::new(TursoStore::open_in_memory().await.unwrap());
        let ws_rec = make_ws_record("ws-rec-guards", &ws);
        store.upsert_workspace(&ws_rec).await.unwrap();

        let rev1 = create_manual_revision(&store, &ws_rec, Some("pure_tool_router"), "Baseline v1")
            .await
            .unwrap();
        let cand_v2 = stage_candidate(&store, &home, &ws_rec, "pure_tool_router", "v2", None)
            .await
            .unwrap();
        let mut files_v2 = BTreeMap::new();
        files_v2.insert(
            "scripts/parse_timeout.ts".to_string(),
            "export default async function(input: { log: string }) { return { parsed: 'v2:' + input.log }; }\n"
                .to_string(),
        );
        write_candidate_files(&store, &home, &ws_rec.id, &cand_v2.candidate_id, &files_v2)
            .await
            .unwrap();
        let resolver = Arc::new(SecretResolver::new(home.clone(), Some(&ws)));
        let redactor = Arc::new(SecretRedactor::new());
        let rep = verify_candidate(
            &store,
            &home,
            &ws_rec,
            &mock_models_map(),
            Some("mock-chat"),
            &resolver,
            &redactor,
            &cand_v2.candidate_id,
            VerifyCandidateOptions::default(),
        )
        .await
        .unwrap();
        assert!(rep.passed, "{rep:?}");

        // 1. In-flight candidate.promote where CandidateStatus::Promoted already committed triggers on_candidate_promoted on recovery.
        promote_candidate(&store, &home, &ws_rec, &cand_v2.candidate_id, None)
            .await
            .unwrap();
        let past = (Utc::now() - Duration::seconds(10)).to_rfc3339();
        let promote_trace = "trc_inflight_promote";
        store
            .insert_run(&RunRecord {
                trace_id: promote_trace.to_string(),
                session_id: "sess_promote".to_string(),
                workspace_id: ws_rec.id.clone(),
                workspace_name: ws_rec.name.clone(),
                workflow_name: BUILTIN_REVERT_WORKFLOW_NAME.to_string(),
                source: "evolve-revert".to_string(),
                origin: RunOrigin::new("manual", None),
                actor: Actor::default_for_origin("manual", None),
                parent_trace_id: None,
                conversation_key: None,
                conversation_owner: None,
                status: RunStatus::Running,
                input_json: json!({ "candidate_id": cand_v2.candidate_id }),
                final_output: None,
                error: None,
                total_tokens: TokenUsage::default(),
                latency_ms: 0,
                started_at: past.clone(),
                finished_at: None,
                recovery_events: Vec::new(),
            })
            .await
            .unwrap();
        store
            .set_run_lease_and_meta(promote_trace, Some("exec-dead"), Some(&past), None)
            .await
            .unwrap();
        store
            .insert_journal_started(
                promote_trace,
                "s:promote#v1/a:1/tool",
                "tool_call",
                Some("candidate.promote"),
                true,
                None,
            )
            .await
            .unwrap();

        let registry = build_registry(&home, &ws).await;
        let snapshot = HostWorkspaceSnapshot {
            workspace: ws_rec.clone(),
            workspace_config: Default::default(),
            actors_file: Default::default(),
            models: mock_models_map(),
            default_model: Some("mock-chat".to_string()),
            registry,
            resolver: resolver.clone(),
            redactor: redactor.clone(),
        };
        let promoted_calls = Arc::new(Mutex::new(Vec::new()));
        let order_log = Arc::new(Mutex::new(Vec::new()));
        let sup_rec = RunSupervisor::new(
            SupervisorConfig::new(home.clone()),
            store.clone(),
            Arc::new(RecordingHost {
                inner: SnapshotSupervisorHost::new(
                    snapshot.clone(),
                    LeasePolicy::Recoverable {
                        executor_id: "exec-live".to_string(),
                        lease_ttl_ms: 5_000,
                    },
                ),
                promoted_calls: promoted_calls.clone(),
                order_log: order_log.clone(),
            }),
            Arc::new(LiveLlmAdapter),
        );
        let sweep1 = sup_rec.adopt_expired_runs().await;
        assert_eq!(sweep1.failed_interrupted, 1, "{sweep1:?}");
        assert_eq!(
            promoted_calls.lock().unwrap().as_slice(),
            std::slice::from_ref(&ws_rec.id)
        );
        let log1 = order_log.lock().unwrap().clone();
        assert_eq!(
            log1,
            vec![
                format!("promoted:{}", ws_rec.id),
                format!("on_run_finished:{promote_trace}")
            ]
        );
        sup_rec.shutdown().await;

        // 2. Queued run whose workflow had its `conversation:` block removed before restart recovers cleanly.
        std::fs::write(
            ws.join("workflows/conv_removed.md"),
            r#"---
name: conv_removed
steps:
  - id: finish
    type: end
---
## finish
recovered_ok
"#,
        )
        .unwrap();
        let conv_trace = "trc_conv_removed";
        store
            .insert_run(&RunRecord {
                trace_id: conv_trace.to_string(),
                session_id: "sess_conv_removed".to_string(),
                workspace_id: ws_rec.id.clone(),
                workspace_name: ws_rec.name.clone(),
                workflow_name: "conv_removed".to_string(),
                source: "manual".to_string(),
                origin: RunOrigin::new("manual", None),
                actor: Actor::default_for_origin("manual", None),
                parent_trace_id: None,
                conversation_key: Some("conv-old-key".to_string()),
                conversation_owner: Some("conv_removed".to_string()),
                status: RunStatus::Queued,
                input_json: json!({}),
                final_output: None,
                error: None,
                total_tokens: TokenUsage::default(),
                latency_ms: 0,
                started_at: past.clone(),
                finished_at: None,
                recovery_events: Vec::new(),
            })
            .await
            .unwrap();
        store
            .set_run_lease_and_meta(conv_trace, Some("exec-dead"), Some(&past), None)
            .await
            .unwrap();
        let sup_conv = RunSupervisor::new(
            SupervisorConfig::new(home.clone()),
            store.clone(),
            Arc::new(SnapshotSupervisorHost::new(
                snapshot.clone(),
                LeasePolicy::Recoverable {
                    executor_id: "exec-conv".to_string(),
                    lease_ttl_ms: 5_000,
                },
            )),
            Arc::new(LiveLlmAdapter),
        );
        let mut rx_conv = sup_conv.subscribe_events();
        let sweep2 = sup_conv.adopt_expired_runs().await;
        assert_eq!(sweep2.adopted_queued, 1, "{sweep2:?}");
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(RunEvent::RunFinished { run, .. })) =
                tokio::time::timeout(std::time::Duration::from_millis(150), rx_conv.recv()).await
                && run.trace_id == conv_trace
            {
                assert_eq!(run.status, RunStatus::Completed, "{:?}", run.error);
                assert_eq!(run.final_output.as_deref(), Some("recovered_ok"));
                break;
            }
        }
        let rec_conv = store.get_run_record(conv_trace).await.unwrap().unwrap();
        assert_eq!(rec_conv.status, RunStatus::Completed, "{:?}", rec_conv.error);
        sup_conv.shutdown().await;

        // 3. cancel_run immediately discards unpromoted candidate before returning when polling observes Cancelled.
        let sup_cancel = RunSupervisor::new(
            SupervisorConfig::new(home.clone()),
            store.clone(),
            Arc::new(SnapshotSupervisorHost::new(
                snapshot.clone(),
                LeasePolicy::Recoverable {
                    executor_id: "exec-cancel".to_string(),
                    lease_ttl_ms: 5_000,
                },
            )),
            Arc::new(LiveLlmAdapter),
        );
        let h_cancel = sup_cancel
            .revert(&ws_rec.id, &rev1.revision.revision_id, RevertMode::RestoreSnapshot)
            .spawn()
            .await
            .unwrap();
        let cand_cancel = h_cancel.candidate_id.clone().unwrap();
        let trace_cancel = h_cancel.initial.trace_id.clone();
        for _ in 0..80 {
            if let Ok(Some(det)) = store.get_run_detail(&trace_cancel).await
                && det.run.status == RunStatus::WaitingApproval
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let cancelled_rec = sup_cancel.cancel_run(&trace_cancel).await.unwrap().unwrap();
        assert_eq!(cancelled_rec.status, RunStatus::Cancelled);
        let c_after_cancel = get_candidate(&store, &home, &ws_rec.id, &cand_cancel).await.unwrap();
        assert_eq!(
            c_after_cancel.status,
            CandidateStatus::Discarded,
            "cancel_run must discard unpromoted candidate before returning"
        );
        let _ = h_cancel.wait().await;
        sup_cancel.shutdown().await;

        // 4. Promoted candidate chat formatting reports 已上线 even if run status normalized to Cancelled.
        let mut fake_cancelled = rec_conv.clone();
        fake_cancelled.status = RunStatus::Cancelled;
        let cand_det_promoted = get_candidate(&store, &home, &ws_rec.id, &cand_v2.candidate_id)
            .await
            .unwrap();
        assert_eq!(cand_det_promoted.status, CandidateStatus::Promoted);
        let msg = marklet_core::evolution::format_evolve_finished_chat_message(
            &fake_cancelled,
            Some(&cand_det_promoted),
            Some("pure_tool_router"),
        );
        assert!(msg.contains("已上线"), "expected 已上线 even on racing cancel: {msg}");

        // 5. verify_candidate L3 trial inherits ScriptedLlmAdapter when executed inside RunSupervisor scope.
        std::fs::write(
            ws.join("workflows/llm_trial_wf.md"),
            r#"---
name: llm_trial_wf
model: mock-chat
steps:
  - id: ask
    type: llm
    terminal: true
---
## ask
Say hello.
"#,
        )
        .unwrap();
        let cand_llm = stage_candidate(&store, &home, &ws_rec, "llm_trial_wf", "L3 scripted test", None)
            .await
            .unwrap();
        let mut llm_files = BTreeMap::new();
        llm_files.insert(
            "workflows/llm_trial_wf.md".to_string(),
            r#"---
name: llm_trial_wf
model: mock-chat
steps:
  - id: ask
    type: llm
    terminal: true
---
## ask
Say hello politely.
"#
            .to_string(),
        );
        write_candidate_files(&store, &home, &ws_rec.id, &cand_llm.candidate_id, &llm_files)
            .await
            .unwrap();
        let (tx_ev, _) = broadcast::channel(32);
        let broker_ev = Arc::new(ApprovalBroker::new(tx_ev.clone(), store.clone()));
        let sup_scripted = RunSupervisor::for_test_snapshot_with(
            SupervisorConfig::new(home.clone()).with_events_and_broker(tx_ev, broker_ev),
            snapshot.clone(),
            store.clone(),
            Arc::new(ScriptedLlmAdapter::new(vec![
                ScriptedTurn::ToolCalls(vec![marklet_core::llm::ToolCallRequest {
                    id: "call_verify".to_string(),
                    call_type: "function".to_string(),
                    function: marklet_core::llm::FunctionCallSpec {
                        name: "candidate.verify".to_string(),
                        arguments: json!({
                            "candidate_id": cand_llm.candidate_id,
                            "target_workflow": "llm_trial_wf",
                            "sample_input_json": "{}"
                        })
                        .to_string(),
                    },
                }]),
                ScriptedTurn::Text("SCRIPTED_L3_OK".to_string()),
                ScriptedTurn::Text("verified".to_string()),
            ])),
            LeasePolicy::Unleased,
        );
        let mut verify_wf = marklet_core::config::workflow::parse_workflow_markdown(
            r#"---
name: builtin.verify_test
model: mock-chat
steps:
  - id: run_verify
    type: llm
    tools: ["candidate.verify"]
    terminal: true
---
## run_verify
Verify candidate.
"#,
        )
        .unwrap();
        verify_wf.is_builtin = true;
        let verify_run = sup_scripted
            .run(&ws_rec.id, WorkflowTarget::Parsed(verify_wf))
            .input(json!({ "candidate_id": cand_llm.candidate_id }))
            .source("manual")
            .await
            .unwrap();
        assert_eq!(verify_run.status, RunStatus::Completed, "{:?}", verify_run.error);
        let verified_cand = get_candidate(&store, &home, &ws_rec.id, &cand_llm.candidate_id)
            .await
            .unwrap();
        let vrep = verified_cand.verification.unwrap();
        assert!(vrep.l3_passed, "{vrep:?}");
        assert_eq!(vrep.l3_trial_output.as_deref(), Some("SCRIPTED_L3_OK"));

        // 6. Racing cancel after CandidateStatus::Promoted STILL invokes on_candidate_promoted before RunFinished!
        // Add gated_after_promote to tools.yaml BEFORE staging cand_race so base_hashes match live workspace.
        std::fs::write(
            ws.join("config/tools.yaml"),
            r#"tools:
  - name: inspect_timeout_log
    type: ts
    runtime: sandbox
    script: scripts/parse_timeout.ts
    description: Parse timeout log
    parameters:
      type: object
      required: [log]
      properties:
        log:
          type: string
  - name: gated_after_promote
    type: bash
    require_approval: true
    description: Gated tool after promote
    command: "/bin/sh"
    args: ["-c", "printf '%s' 'ok'"]
"#,
        )
        .unwrap();
        let tf_race = marklet_core::config::tools::load_tools_file(&ws).unwrap();
        snapshot
            .registry
            .reload(&ws, &tf_race, &resolver, &redactor)
            .await;

        let cand_race = stage_candidate(&store, &home, &ws_rec, "pure_tool_router", "race promote", None)
            .await
            .unwrap();
        let mut files_race = BTreeMap::new();
        files_race.insert(
            "scripts/parse_timeout.ts".to_string(),
            "export default async function(input: { log: string }) { return { parsed: 'v3:' + input.log }; }\n"
                .to_string(),
        );
        write_candidate_files(&store, &home, &ws_rec.id, &cand_race.candidate_id, &files_race)
            .await
            .unwrap();
        let rep_race = verify_candidate(
            &store,
            &home,
            &ws_rec,
            &mock_models_map(),
            Some("mock-chat"),
            &resolver,
            &redactor,
            &cand_race.candidate_id,
            VerifyCandidateOptions::default(),
        )
        .await
        .unwrap();
        assert!(rep_race.passed, "{rep_race:?}");

        let race_promoted_calls = Arc::new(Mutex::new(Vec::new()));
        let race_order_log = Arc::new(Mutex::new(Vec::new()));
        let sup_race = RunSupervisor::new(
            SupervisorConfig::new(home.clone()),
            store.clone(),
            Arc::new(RecordingHost {
                inner: SnapshotSupervisorHost::new(
                    snapshot.clone(),
                    LeasePolicy::Recoverable {
                        executor_id: "exec-race".to_string(),
                        lease_ttl_ms: 5_000,
                    },
                ),
                promoted_calls: race_promoted_calls.clone(),
                order_log: race_order_log.clone(),
            }),
            Arc::new(LiveLlmAdapter),
        );
        let mut race_wf = marklet_core::config::workflow::parse_workflow_markdown(
            r#"---
name: builtin.race_promote_test
steps:
  - id: do_promote
    type: tool
    tool: candidate.promote
    args:
      candidate_id: "{{input.candidate_id}}"
      summary: "race promote"
  - id: wait_after
    type: tool
    tool: gated_after_promote
    terminal: true
---
"#,
        )
        .unwrap();
        race_wf.is_builtin = true;

        let mut rx_race = sup_race.subscribe_events();
        let race_trace = "trc_race_promote_cancel".to_string();
        let race_handle = sup_race
            .run(&ws_rec.id, WorkflowTarget::Parsed(race_wf))
            .trace_id(&race_trace)
            .session_id("sess_race_promote")
            .input(json!({ "candidate_id": cand_race.candidate_id }))
            .source("manual")
            .spawn()
            .await
            .unwrap();

        let mut promote_apr = None;
        let mut after_apr = None;
        let dl = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        while tokio::time::Instant::now() < dl {
            if let Ok(Ok(RunEvent::ApprovalRequested { approval, .. })) =
                tokio::time::timeout(std::time::Duration::from_millis(150), rx_race.recv()).await
                && approval.trace_id == race_trace
            {
                if approval.tool_name == "candidate.promote" && promote_apr.is_none() {
                    promote_apr = Some(approval.approval_id.clone());
                    sup_race
                        .approval_broker()
                        .decide(
                            &approval.approval_id,
                            ApprovalDecision {
                                approved: true,
                                reason: None,
                                decided_by: "tester".to_string(),
                                edited_args: None,
                            },
                        )
                        .await
                        .unwrap();
                } else if approval.tool_name == "gated_after_promote" {
                    after_apr = Some(approval.approval_id.clone());
                    break;
                }
            }
        }
        assert!(promote_apr.is_some());
        assert!(after_apr.is_some());

        // Cancel run AFTER candidate.promote already committed: status becomes Cancelled, yet on_candidate_promoted MUST still run!
        let cancelled = sup_race.cancel_run(&race_trace).await.unwrap().unwrap();
        assert_eq!(cancelled.status, RunStatus::Cancelled);
        let final_race = race_handle.wait().await.unwrap();
        assert_eq!(final_race.status, RunStatus::Cancelled);
        assert_eq!(
            race_promoted_calls.lock().unwrap().as_slice(),
            std::slice::from_ref(&ws_rec.id),
            "on_candidate_promoted must trigger whenever CandidateStatus::Promoted even if run normalized to Cancelled"
        );
        sup_race.shutdown().await;
    }
}
