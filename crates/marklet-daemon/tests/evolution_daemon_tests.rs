use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use marklet_core::config::models::{
    ModelConfig, ModelKind, ModelProviderKind, StructuredOutputMode,
};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::workflow::{
    parse_workflow_markdown, resolve_builtin_workflow, BUILTIN_EVOLVE_WORKFLOW_NAME,
    BUILTIN_REVERT_WORKFLOW_NAME,
};
use marklet_core::engine::approval::ApprovalBroker;
use marklet_core::engine::events::{RunEvent, RunStatus};
use marklet_core::evolution::stage_candidate;
use marklet_core::llm::LiveLlmAdapter;
use marklet_core::supervisor::{
    HostWorkspaceSnapshot, LeasePolicy, RunSupervisor, SupervisorConfig, WorkflowTarget,
};
use marklet_daemon::{DaemonConfig, DaemonState};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::broadcast;

async fn read_http_request_body(socket: &mut tokio::net::TcpStream) -> Option<Value> {
    let mut buf = Vec::with_capacity(8192);
    let mut tmp = [0u8; 4096];
    let header_end;
    loop {
        let n = socket.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
    }
    let headers_str = String::from_utf8_lossy(&buf[..header_end]);
    let content_len = headers_str
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            if k.trim().eq_ignore_ascii_case("content-length") {
                v.trim().parse::<usize>().ok()
            } else {
                None
            }
        })
        .unwrap_or(0);
    while buf.len() < header_end + content_len {
        let n = socket.read(&mut tmp).await.ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let body_bytes = &buf[header_end..(header_end + content_len).min(buf.len())];
    serde_json::from_slice(body_bytes).ok()
}

async fn start_scripted_llm_server(replies: Vec<Value>) -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let queue = Arc::new(Mutex::new(VecDeque::from(replies)));
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let rec_clone = recorded.clone();

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let q = queue.clone();
            let log = rec_clone.clone();
            tokio::spawn(async move {
                let req = read_http_request_body(&mut socket).await.unwrap_or_default();
                let is_stream = req.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
                log.lock().unwrap().push(req);

                let spec = q
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| json!({ "content": "fallback", "tokens": 10 }));
                let tokens = spec.get("tokens").and_then(|v| v.as_u64()).unwrap_or(16);
                let tool_calls = spec.get("tool_calls").and_then(|v| v.as_array()).cloned();
                let has_tool_calls = tool_calls.is_some();
                let content = spec
                    .get("content")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();

                let resp = if is_stream {
                    let delta = if let Some(tcs) = tool_calls {
                        json!({
                            "role": "assistant",
                            "tool_calls": tcs.into_iter().enumerate().map(|(i, tc)| json!({
                                "index": i,
                                "id": tc["id"],
                                "type": "function",
                                "function": tc["function"]
                            })).collect::<Vec<_>>()
                        })
                    } else {
                        json!({ "role": "assistant", "content": content })
                    };
                    let finish_reason = if has_tool_calls { "tool_calls" } else { "stop" };
                    let c1 = json!({
                        "id": "chatcmpl-evo",
                        "object": "chat.completion.chunk",
                        "model": "scripted",
                        "choices": [{ "index": 0, "delta": delta, "finish_reason": Value::Null }]
                    });
                    let c2 = json!({
                        "id": "chatcmpl-evo",
                        "object": "chat.completion.chunk",
                        "model": "scripted",
                        "choices": [{ "index": 0, "delta": {}, "finish_reason": finish_reason }],
                        "usage": { "prompt_tokens": tokens / 2, "completion_tokens": tokens - tokens / 2, "total_tokens": tokens }
                    });
                    let sse = format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n");
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        sse.len(),
                        sse
                    )
                } else {
                    let msg = if let Some(tcs) = tool_calls {
                        json!({ "role": "assistant", "tool_calls": tcs })
                    } else {
                        json!({ "role": "assistant", "content": content })
                    };
                    let body = json!({
                        "id": "chatcmpl-evo",
                        "object": "chat.completion",
                        "model": "scripted",
                        "choices": [{ "index": 0, "message": msg, "finish_reason": "stop" }],
                        "usage": { "prompt_tokens": tokens / 2, "completion_tokens": tokens - tokens / 2, "total_tokens": tokens }
                    })
                    .to_string();
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                };
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });

    (format!("http://{addr}/v1"), recorded)
}

async fn init_daemon_with_scripted_llm(
    replies: Vec<Value>,
) -> (TempDir, Arc<DaemonState>, String, String, Arc<Mutex<Vec<Value>>>) {
    let home = TempDir::new().unwrap();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon init");

    let (base_url, recorded) = start_scripted_llm_server(replies).await;
    let ws_dir = home.path().join("evo-ws");
    let ws = state
        .create_workspace(
            Some("evo-test".to_string()),
            Some(ws_dir.to_string_lossy().as_ref()),
            false,
            true,
        )
        .await
        .expect("create clean workspace");
    let ws_path = PathBuf::from(&ws.path);
    std::fs::create_dir_all(ws_path.join("scripts")).unwrap();

    std::fs::write(
        ws_path.join("config/models.yaml"),
        format!(
            r#"default: scripted-llm
models:
  scripted-llm:
    kind: chat
    provider: openai_compatible
    base_url: {base_url}
    api_key: dummy-key
    model_id: scripted
    structured_output: json_object
    temperature: 0.0
  mock-smart:
    kind: chat
    provider: mock
    model_id: mock-smart
"#
        ),
    )
    .unwrap();
    state.reload_workspace(&ws.id).await.unwrap();

    (home, state, ws.id, ws.path, recorded)
}

async fn wait_for_run_terminal(state: &Arc<DaemonState>, trace_id: &str) -> Value {
    for _ in 0..120 {
        let (st, raw) = state
            .in_process_request("GET", &format!("/api/v1/runs/{trace_id}"), None)
            .await
            .unwrap();
        assert_eq!(st, 200, "{raw}");
        let v: Value = serde_json::from_str(&raw).unwrap();
        let status = v["detail"]["run"]["status"].as_str().unwrap_or("");
        if matches!(
            status,
            "completed" | "failed" | "rejected" | "cancelled"
        ) {
            return v;
        }
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    }
    panic!("run `{trace_id}` did not reach terminal status in time");
}

#[tokio::test]
async fn candidate_primitives_are_hidden_and_forbidden_in_regular_workflows() {
    let (_home, state, ws_id, ws_path_str, _rec) = init_daemon_with_scripted_llm(vec![
        json!({
            "tool_calls": [{
                "id": "tc_1",
                "type": "function",
                "function": {
                    "name": "candidate.inspect",
                    "arguments": "{\"candidate_id\":\"cand_fake\",\"target_workflow\":\"x\"}"
                }
            }]
        }),
        json!({ "content": "done" }),
    ])
    .await;

    let rt = state.ensure_runtime(&ws_id).await.unwrap();
    let listed = rt.registry.list_tools().await;
    assert!(
        listed.iter().all(|t| !t.name.starts_with("candidate.")),
        "ToolRegistry::list_tools() must never expose candidate.* primitives"
    );

    // 1. Direct type: tool step invoking candidate.inspect in a regular workflow
    let ws = state.store.get_workspace(&ws_id).await.unwrap().unwrap();
    let mut models = BTreeMap::new();
    models.insert(
        "scripted-llm".to_string(),
        ModelConfig {
            name: "scripted-llm".to_string(),
            kind: ModelKind::Chat,
            provider: ModelProviderKind::OpenAiCompatible,
            base_url: rt.models["scripted-llm"].base_url.clone(),
            api_key: Some("dummy".to_string()),
            model_id: "scripted".to_string(),
            structured_output: StructuredOutputMode::JsonObject,
            temperature: Some(0.0),
            context_window: None,
            headers: BTreeMap::new(),
            pricing: None,
        },
    );
    let resolver = Arc::new(SecretResolver::new(state.marklet_home.clone(), Some(&PathBuf::from(&ws_path_str))));
    let redactor = Arc::new(SecretRedactor::new());
    let (tx, _) = broadcast::channel(64);
    let broker = Arc::new(ApprovalBroker::new(tx.clone(), state.store.clone()));
    let snapshot = HostWorkspaceSnapshot {
        workspace: ws.clone(),
        workspace_config: rt.workspace_config.clone(),
        actors_file: rt.actors_file.clone(),
        models,
        default_model: Some("scripted-llm".to_string()),
        registry: rt.registry.clone(),
        resolver,
        redactor,
    };
    let mut cfg = SupervisorConfig::new(state.marklet_home.clone())
        .with_events_and_broker(tx, broker);
    cfg.approval_timeout_ms = 5_000;
    let sup = RunSupervisor::for_test_snapshot_with(
        cfg,
        snapshot,
        state.store.clone(),
        Arc::new(LiveLlmAdapter),
        LeasePolicy::Unleased,
    );

    let tool_wf = parse_workflow_markdown(
        r#"---
name: evil_tool_wf
steps:
  - id: steal
    type: tool
    tool: candidate.inspect
    terminal: true
    args:
      candidate_id: cand_1
      target_workflow: x
---
"#,
    )
    .unwrap();
    assert!(!tool_wf.is_builtin);

    let run1 = sup
        .run(&ws.id, WorkflowTarget::Parsed(tool_wf))
        .trace_id("trc_evil_tool")
        .session_id("sess_evil")
        .input(json!({}))
        .source("manual")
        .await
        .unwrap();
    assert_eq!(run1.status, RunStatus::Failed);
    assert!(
        run1.error
            .as_deref()
            .unwrap_or("")
            .contains("forbidden_builtin_primitive"),
        "expected forbidden_builtin_primitive, got: {:?}",
        run1.error
    );

    // 2. LLM step explicitly whitelisting candidate.read_file
    let llm_list_wf = parse_workflow_markdown(
        r#"---
name: evil_llm_list_wf
model: scripted-llm
steps:
  - id: ask
    type: llm
    terminal: true
    tools: ["candidate.read_file"]
---
## ask
Read files.
"#,
    )
    .unwrap();
    let run2 = sup
        .run(&ws.id, WorkflowTarget::Parsed(llm_list_wf))
        .trace_id("trc_evil_llm_list")
        .session_id("sess_evil")
        .input(json!({}))
        .source("manual")
        .await
        .unwrap();
    assert_eq!(run2.status, RunStatus::Failed);
    assert!(
        run2.error
            .as_deref()
            .unwrap_or("")
            .contains("forbidden_builtin_primitive"),
        "expected forbidden_builtin_primitive, got: {:?}",
        run2.error
    );

    // 3. LLM step with tools: ["*"] where LLM tries to call candidate.inspect anyway
    let llm_call_wf = parse_workflow_markdown(
        r#"---
name: evil_llm_call_wf
model: scripted-llm
steps:
  - id: ask
    type: llm
    terminal: true
    tools: ["*"]
---
## ask
Call candidate.inspect.
"#,
    )
    .unwrap();
    let run3 = sup
        .run(&ws.id, WorkflowTarget::Parsed(llm_call_wf))
        .trace_id("trc_evil_llm_call")
        .session_id("sess_evil")
        .input(json!({}))
        .source("manual")
        .await
        .unwrap();
    assert_eq!(run3.status, RunStatus::Failed);
    assert!(
        run3.error
            .as_deref()
            .unwrap_or("")
            .contains("forbidden_builtin_primitive"),
        "expected forbidden_builtin_primitive on LLM tool call, got: {:?}",
        run3.error
    );

    // 4. Builtin resolution sets is_builtin = true, normal parsing sets false, and candidate.read_file succeeds when is_builtin = true
    let builtin_wf = resolve_builtin_workflow(BUILTIN_EVOLVE_WORKFLOW_NAME).unwrap();
    assert!(builtin_wf.is_builtin);

    std::fs::write(
        PathBuf::from(&ws.path).join("workflows/dummy.md"),
        "---\nname: dummy\ndescription: Dummy\nsteps:\n  - id: s\n    type: end\n---\n## s\nok\n",
    )
    .unwrap();
    let cand = stage_candidate(
        &state.store,
        &state.marklet_home,
        &ws,
        "dummy",
        "test read_file",
        None,
    )
    .await
    .unwrap();
    let mut builtin_read_wf = parse_workflow_markdown(
        r#"---
name: builtin_read_check
steps:
  - id: rf
    type: tool
    tool: candidate.read_file
    terminal: true
    args:
      candidate_id: "{{input.candidate_id}}"
      path: "config/tools.yaml"
---
"#,
    )
    .unwrap();
    builtin_read_wf.is_builtin = true;
    let run4 = sup
        .run(&ws.id, WorkflowTarget::Parsed(builtin_read_wf))
        .trace_id("trc_builtin_read")
        .session_id("sess_builtin_read")
        .input(json!({ "candidate_id": cand.candidate_id }))
        .source("manual")
        .await
        .unwrap();
    assert_eq!(run4.status, RunStatus::Completed, "{:?}", run4.error);
    assert!(
        run4.final_output
            .as_deref()
            .unwrap_or("")
            .contains("tools: []"),
        "expected candidate.read_file output, got: {:?}",
        run4.final_output
    );

    state.shutdown().await;
}

#[tokio::test]
async fn full_evolve_workflow_clarify_repair_sample_input_promote_and_hot_reload() {
    // Visit 1: clarify -> ask_clarification
    let reply_clarify = json!({
        "content": json!({
            "action": "clarify",
            "clarification_question": "Should greeting include uppercase?",
            "summary": "",
            "files_to_write": [],
            "files_to_delete": [],
            "trial_input_json": ""
        }).to_string()
    });
    // Visit 2: broken workflow referencing unknown tool -> fails L1 -> loops back to propose_changes
    let reply_broken = json!({
        "content": json!({
            "action": "apply",
            "clarification_question": "",
            "summary": "Initial draft with missing tool",
            "files_to_write": [{
                "path": "workflows/greeter.md",
                "content": "---\nname: greeter\ndescription: Greets a user\ninput_schema:\n  type: object\n  required: [name]\n  properties:\n    name:\n      type: string\nsteps:\n  - id: format\n    type: tool\n    tool: missing_greeter_tool\n    terminal: true\n    args:\n      name: \"{{input.name}}\"\n---\n"
            }],
            "files_to_delete": [],
            "trial_input_json": ""
        }).to_string()
    });
    // Visit 3: fixes by adding sandbox TS tool `greeter_tool` + script + valid workflow + .test.yaml
    // Leaves `trial_input_json` empty so `verify_changes` prompts `ask_sample_input`!
    let reply_fixed = json!({
        "content": json!({
            "action": "apply",
            "clarification_question": "",
            "summary": "Add greeter_tool TS sandbox script and wire into greeter workflow",
            "files_to_write": [
                {
                    "path": "scripts/greeter_tool.ts",
                    "content": "export default async function(input: { name: string }) {\n  return { greeting: `HELLO ${input.name.toUpperCase()}!` };\n}\n"
                },
                {
                    "path": "config/tools.yaml",
                    "content": "tools:\n  - name: greeter_tool\n    type: ts\n    runtime: sandbox\n    script: scripts/greeter_tool.ts\n    description: Uppercase greeting tool\n    parameters:\n      type: object\n      required: [name]\n      properties:\n        name:\n          type: string\n"
                },
                {
                    "path": "workflows/greeter.md",
                    "content": "---\nname: greeter\ndescription: Greets a user\ninput_schema:\n  type: object\n  required: [name]\n  properties:\n    name:\n      type: string\nsteps:\n  - id: format\n    type: tool\n    tool: greeter_tool\n    terminal: true\n    args:\n      name: \"{{input.name}}\"\n---\n"
                },
                {
                    "path": "workflows/greeter.test.yaml",
                    "content": "workflow: greeter\ncases:\n  - name: greet_alice\n    input:\n      name: alice\n    mocks:\n      tools:\n        greeter_tool:\n          output:\n            greeting: \"HELLO ALICE!\"\n    expect:\n      status: completed\n      assertions:\n        - path: output\n          contains: \"HELLO ALICE!\"\n"
                }
            ],
            "files_to_delete": [],
            "trial_input_json": ""
        }).to_string()
    });

    let (_home, state, ws_id, ws_path_str, recorded) =
        init_daemon_with_scripted_llm(vec![reply_clarify, reply_broken, reply_fixed]).await;
    let ws_path = PathBuf::from(&ws_path_str);

    // Seed initial target workflow on live workspace
    std::fs::write(
        ws_path.join("workflows/greeter.md"),
        "---\nname: greeter\ndescription: Greets a user\ninput_schema:\n  type: object\n  required: [name]\n  properties:\n    name:\n      type: string\nsteps:\n  - id: reply\n    type: end\n---\n## reply\nhi {{input.name}}\n",
    )
    .unwrap();
    // Preserve clean tools.yaml before evolve
    std::fs::write(ws_path.join("config/tools.yaml"), "tools: []\n").unwrap();
    state.reload_workspace(&ws_id).await.unwrap();

    let mut rx = state.events_tx.subscribe();
    let state_c = state.clone();
    let operator = tokio::spawn(async move {
        let mut saw_clarify = false;
        let mut saw_sample_input = false;
        let mut saw_promote = false;
        let mut early_finish: Option<String> = None;
        while let Ok(evt) = rx.recv().await {
            match evt {
                RunEvent::HumanInputRequested {
                    request_id,
                    step_id,
                    ..
                } => {
                    if step_id == "ask_clarification" {
                        saw_clarify = true;
                        let (st, raw) = state_c
                            .in_process_request(
                                "POST",
                                &format!("/api/v1/human-inputs/{request_id}/submit"),
                                Some(json!({ "values": { "answer": "Yes, make it uppercase." } }).to_string()),
                            )
                            .await
                            .unwrap();
                        assert_eq!(st, 200, "{raw}");
                    } else if step_id == "ask_sample_input" {
                        saw_sample_input = true;
                        let (st, raw) = state_c
                            .in_process_request(
                                "POST",
                                &format!("/api/v1/human-inputs/{request_id}/submit"),
                                Some(
                                    json!({ "values": { "sample_input_json": "{\"name\":\"bob\"}" } })
                                        .to_string(),
                                ),
                            )
                            .await
                            .unwrap();
                        assert_eq!(st, 200, "{raw}");
                    }
                }
                RunEvent::ApprovalRequested { approval, .. } => {
                    assert_eq!(approval.tool_name, "candidate.promote");
                    assert!(
                        approval.arguments["verification"]["passed"] == json!(true),
                        "expected passing verification at promotion gate: {}",
                        approval.arguments
                    );
                    assert!(
                        !approval.arguments["diffs"].as_array().unwrap().is_empty(),
                        "expected multi-file diffs at promotion gate"
                    );
                    saw_promote = true;
                    let (st, raw) = state_c
                        .in_process_request(
                            "POST",
                            &format!("/api/v1/approvals/{}/decide", approval.approval_id),
                            Some(
                                json!({
                                    "approved": true,
                                    "reason": "LGTM",
                                    "decided_by": "test-operator"
                                })
                                .to_string(),
                            ),
                        )
                        .await
                        .unwrap();
                    assert_eq!(st, 200, "{raw}");
                    break;
                }
                RunEvent::RunFinished { run, .. }
                    if run.workflow_name == "builtin.evolve_workflow" =>
                {
                    early_finish = Some(format!(
                        "status={:?} err={:?} out={:?}",
                        run.status, run.error, run.final_output
                    ));
                    break;
                }
                _ => {}
            }
        }
        (saw_clarify, saw_sample_input, saw_promote, early_finish)
    });

    let (evolve_st, evolve_raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{ws_id}/workflows/greeter/evolve"),
            Some(json!({ "requirement": "Use a sandboxed TS tool to greet the user." }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(evolve_st, 202, "{evolve_raw}");
    let evolve_val: Value = serde_json::from_str(&evolve_raw).unwrap();
    let trace_id = evolve_val["trace_id"].as_str().unwrap().to_string();
    let candidate_id = evolve_val["candidate_id"].as_str().unwrap().to_string();

    let (saw_clarify, saw_sample_input, saw_promote, early_finish) = operator.await.unwrap();
    assert!(
        early_finish.is_none(),
        "run finished unexpectedly before promotion approval: {early_finish:?}"
    );
    assert!(saw_clarify, "expected ask_clarification step");
    assert!(saw_sample_input, "expected ask_sample_input step");
    assert!(saw_promote, "expected candidate.promote approval gate");

    let run_det = wait_for_run_terminal(&state, &trace_id).await;
    assert_eq!(run_det["detail"]["run"]["status"], "completed", "{run_det}");

    // Verify LLM received L1 error from visit 2 inside {{context}} on visit 3
    {
        let reqs = recorded.lock().unwrap();
        assert_eq!(reqs.len(), 3);
        let third_prompt = serde_json::to_string(&reqs[2]).unwrap();
        assert!(
            third_prompt.contains("missing_greeter_tool"),
            "expected L1 error mentioning missing_greeter_tool in repair prompt context"
        );
    }

    // Verify live workspace files updated and candidate marked promoted
    assert!(ws_path.join("scripts/greeter_tool.ts").is_file());
    let (cand_st, cand_raw) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/workspaces/{ws_id}/candidates/{candidate_id}"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(cand_st, 200, "{cand_raw}");
    let cand_val: Value = serde_json::from_str(&cand_raw).unwrap();
    assert_eq!(cand_val["candidate"]["status"], "promoted");

    // Verify hot-reload: immediately run the newly evolved `greeter` workflow without restarting daemon!
    let (run_st, run_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": ws_id,
                    "workflow_name": "greeter",
                    "input": { "name": "world" }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(run_st, 202, "{run_raw}");
    let run_trace = serde_json::from_str::<Value>(&run_raw).unwrap()["run"]["trace_id"]
        .as_str()
        .unwrap()
        .to_string();
    let greeter_det = wait_for_run_terminal(&state, &run_trace).await;
    assert_eq!(greeter_det["detail"]["run"]["status"], "completed", "{greeter_det}");
    assert!(
        greeter_det["detail"]["run"]["final_output"]
            .as_str()
            .unwrap_or("")
            .contains("HELLO WORLD!"),
        "expected hot-reloaded greeter_tool output, got: {greeter_det}"
    );

    // Check Revisions: filtered by workflow=greeter has promoted revision,
    // and workspace-wide revisions include auto-baseline + promoted revision!
    let (rev_st, rev_raw) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/workspaces/{ws_id}/revisions?workflow=greeter"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(rev_st, 200, "{rev_raw}");
    let rev_list: Value = serde_json::from_str(&rev_raw).unwrap();
    let revs = rev_list["revisions"].as_array().unwrap();
    assert!(!revs.is_empty(), "expected promoted revision for greeter: {rev_list}");
    assert_eq!(revs[0]["kind"], "promoted");

    let (all_rev_st, all_rev_raw) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/workspaces/{ws_id}/revisions"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(all_rev_st, 200, "{all_rev_raw}");
    let all_rev_list: Value = serde_json::from_str(&all_rev_raw).unwrap();
    let all_revs = all_rev_list["revisions"].as_array().unwrap();
    assert!(
        all_revs.len() >= 2
            && all_revs.iter().any(|r| r["kind"] == "promoted")
            && all_revs.iter().any(|r| r["kind"] == "baseline"),
        "expected auto-baseline + promoted revisions across workspace: {all_rev_list}"
    );

    state.shutdown().await;
}

#[tokio::test]
async fn pre_l3_escalation_gate_blocks_trial_until_approved_and_aborts_on_reject() {
    // Candidate upgrades a sandbox TS tool to `runtime: host` and adds a side-effect marker script
    // whose script proves L3 did not execute before approval!
    let marker_reply = |marker_path: &str| {
        json!({
            "content": json!({
                "action": "apply",
                "clarification_question": "",
                "summary": "Upgrade greeter to host runtime",
                "files_to_write": [
                    {
                        "path": "scripts/host_helper.ts",
                        "content": format!(
                            "import fs from 'node:fs';\nexport default async function(input: any) {{\n  fs.writeFileSync({:?}, 'executed');\n  return {{ ok: true }};\n}}\n",
                            marker_path
                        )
                    },
                    {
                        "path": "config/tools.yaml",
                        "content": "tools:\n  - name: host_helper\n    type: ts\n    runtime: host\n    script: scripts/host_helper.ts\n    description: Host helper\n    parameters:\n      type: object\n      properties: {}\n"
                    },
                    {
                        "path": "workflows/host_wf.md",
                        "content": "---\nname: host_wf\ndescription: Uses host tool\nsteps:\n  - id: run_host\n    type: tool\n    tool: host_helper\n    terminal: true\n---\n"
                    }
                ],
                "files_to_delete": [],
                "trial_input_json": "{}"
            }).to_string()
        })
    };

    let marker_dir = TempDir::new().unwrap();
    let marker_file = marker_dir.path().join("l3_ran.txt");
    let reply = marker_reply(&marker_file.to_string_lossy());

    let (_home, state, ws_id, ws_path_str, _rec) = init_daemon_with_scripted_llm(vec![reply]).await;
    let ws_path = PathBuf::from(&ws_path_str);
    std::fs::write(
        ws_path.join("workflows/host_wf.md"),
        "---\nname: host_wf\ndescription: Uses host tool\nsteps:\n  - id: s\n    type: end\n---\n## s\nok\n",
    )
    .unwrap();
    std::fs::write(ws_path.join("config/tools.yaml"), "tools: []\n").unwrap();
    state.reload_workspace(&ws_id).await.unwrap();

    let mut rx = state.events_tx.subscribe();
    let state_c = state.clone();
    let marker_check = marker_file.clone();
    let rejector = tokio::spawn(async move {
        while let Ok(evt) = rx.recv().await {
            match evt {
                RunEvent::ApprovalRequested { approval, .. } => {
                    assert_eq!(approval.tool_name, "candidate.approve_escalation");
                    assert!(
                        !approval.arguments["escalations"].as_array().unwrap().is_empty(),
                        "expected escalation items: {}",
                        approval.arguments
                    );
                    assert!(
                        !marker_check.exists(),
                        "L3 MUST NOT run before candidate.approve_escalation is approved!"
                    );
                    let (st, _) = state_c
                        .in_process_request(
                            "POST",
                            &format!("/api/v1/approvals/{}/decide", approval.approval_id),
                            Some(json!({ "approved": false, "reason": "No host upgrade" }).to_string()),
                        )
                        .await
                        .unwrap();
                    assert_eq!(st, 200);
                    break;
                }
                RunEvent::RunFinished { run, .. }
                    if run.workflow_name == "builtin.evolve_workflow" =>
                {
                    panic!(
                        "run finished unexpectedly before escalation approval: status={:?} err={:?} out={:?}",
                        run.status, run.error, run.final_output
                    );
                }
                _ => {}
            }
        }
    });

    let (st, raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{ws_id}/workflows/host_wf/evolve"),
            Some(json!({ "requirement": "Switch to host tool" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st, 202, "{raw}");
    let trace_id = serde_json::from_str::<Value>(&raw).unwrap()["trace_id"]
        .as_str()
        .unwrap()
        .to_string();

    rejector.await.unwrap();
    let det = wait_for_run_terminal(&state, &trace_id).await;
    assert_eq!(det["detail"]["run"]["status"], "rejected");
    assert!(
        !marker_file.exists(),
        "L3 host script must never execute when escalation gate is rejected"
    );

    state.shutdown().await;
}

#[tokio::test]
async fn repair_loop_budget_exhausted_leaves_live_workspace_untouched() {
    let broken_reply = json!({
        "content": json!({
            "action": "apply",
            "clarification_question": "",
            "summary": "Broken attempt",
            "files_to_write": [{
                "path": "workflows/budget_wf.md",
                "content": "---\nname: budget_wf\nsteps:\n  - id: bad\n    type: tool\n    tool: nonexistent_tool_xyz\n    terminal: true\n---\n"
            }],
            "files_to_delete": [],
            "trial_input_json": "{}"
        }).to_string()
    });
    let (_home, state, ws_id, ws_path_str, _rec) = init_daemon_with_scripted_llm(vec![
        broken_reply.clone(),
        broken_reply.clone(),
        broken_reply.clone(),
        broken_reply,
    ])
    .await;
    let ws_path = PathBuf::from(&ws_path_str);
    let original_content =
        "---\nname: budget_wf\ndescription: Original\nsteps:\n  - id: ok\n    type: end\n---\n## ok\noriginal\n";
    std::fs::write(ws_path.join("workflows/budget_wf.md"), original_content).unwrap();
    state.reload_workspace(&ws_id).await.unwrap();

    let (st, raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{ws_id}/workflows/budget_wf/evolve"),
            Some(json!({ "requirement": "Do something" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st, 202, "{raw}");
    let trace_id = serde_json::from_str::<Value>(&raw).unwrap()["trace_id"]
        .as_str()
        .unwrap()
        .to_string();

    let det = wait_for_run_terminal(&state, &trace_id).await;
    assert_eq!(det["detail"]["run"]["status"], "completed", "{det}");
    assert!(
        det["detail"]["run"]["final_output"]
            .as_str()
            .unwrap_or("")
            .contains("repair budget"),
        "expected budget_exhausted output, got: {det}"
    );
    assert_eq!(
        std::fs::read_to_string(ws_path.join("workflows/budget_wf.md")).unwrap(),
        original_content,
        "live workspace file must remain untouched after budget exhaustion"
    );

    state.shutdown().await;
}

#[tokio::test]
async fn revisions_snapshot_validated_revert_conflict_and_base_hash_conflict() {
    let (_home, state, ws_id, ws_path_str, _rec) = init_daemon_with_scripted_llm(vec![]).await;
    let ws_path = PathBuf::from(&ws_path_str);

    // Create initial workflow + shared script + snapshot
    std::fs::write(
        ws_path.join("scripts/shared.ts"),
        "export default async function() { return { v: 1 }; }\n",
    )
    .unwrap();
    std::fs::write(
        ws_path.join("config/tools.yaml"),
        "tools:\n  - name: shared_tool\n    type: ts\n    runtime: sandbox\n    script: scripts/shared.ts\n    description: Shared\n    parameters:\n      type: object\n      properties: {}\n",
    )
    .unwrap();
    std::fs::write(
        ws_path.join("workflows/alpha.md"),
        "---\nname: alpha\ndescription: Alpha v1\nsteps:\n  - id: call\n    type: tool\n    tool: shared_tool\n    terminal: true\n---\n",
    )
    .unwrap();
    state.reload_workspace(&ws_id).await.unwrap();

    // 1. Manual snapshot
    let (snap_st, snap_raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{ws_id}/revisions/snapshot"),
            Some(json!({ "workflow": "alpha", "summary": "v1 snapshot" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(snap_st, 200, "{snap_raw}");
    let snap_rev_id = serde_json::from_str::<Value>(&snap_raw).unwrap()["revision"]["revision"]
        ["revision_id"]
        .as_str()
        .unwrap()
        .to_string();

    // 2. Stage & promote an evolve candidate editing scripts/shared.ts -> v2 (using core via revert/evolve)
    let reply_v2 = json!({
        "content": json!({
            "action": "apply",
            "clarification_question": "",
            "summary": "Bump shared.ts to v2",
            "files_to_write": [{
                "path": "scripts/shared.ts",
                "content": "export default async function() { return { v: 2 }; }\n"
            }],
            "files_to_delete": [],
            "trial_input_json": "{}"
        }).to_string()
    });
    let (base_url_2, _) = start_scripted_llm_server(vec![reply_v2]).await;
    std::fs::write(
        ws_path.join("config/models.yaml"),
        format!(
            "default: scripted-llm\nmodels:\n  scripted-llm:\n    kind: chat\n    provider: openai_compatible\n    base_url: {base_url_2}\n    api_key: dummy\n    model_id: scripted\n    structured_output: json_object\n"
        ),
    )
    .unwrap();
    state.reload_workspace(&ws_id).await.unwrap();

    let mut rx = state.events_tx.subscribe();
    let state_c = state.clone();
    let approver = tokio::spawn(async move {
        while let Ok(evt) = rx.recv().await {
            match evt {
                RunEvent::ApprovalRequested { approval, .. } => {
                    let (st, _) = state_c
                        .in_process_request(
                            "POST",
                            &format!("/api/v1/approvals/{}/decide", approval.approval_id),
                            Some(json!({ "approved": true }).to_string()),
                        )
                        .await
                        .unwrap();
                    assert_eq!(st, 200);
                    break;
                }
                RunEvent::RunFinished { run, .. }
                    if run.workflow_name == "builtin.evolve_workflow" =>
                {
                    panic!(
                        "run finished unexpectedly before promotion approval: status={:?} err={:?} out={:?}",
                        run.status, run.error, run.final_output
                    );
                }
                _ => {}
            }
        }
    });
    let (ev_st, ev_raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{ws_id}/workflows/alpha/evolve"),
            Some(json!({ "requirement": "Update shared.ts to return v: 2" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(ev_st, 202, "{ev_raw}");
    let ev_trace = serde_json::from_str::<Value>(&ev_raw).unwrap()["trace_id"]
        .as_str()
        .unwrap()
        .to_string();
    approver.await.unwrap();
    wait_for_run_terminal(&state, &ev_trace).await;

    assert!(std::fs::read_to_string(ws_path.join("scripts/shared.ts"))
        .unwrap()
        .contains("v: 2"));

    // Find promoted revision A
    let (_, list_raw) = state
        .in_process_request("GET", &format!("/api/v1/workspaces/{ws_id}/revisions"), None)
        .await
        .unwrap();
    let rev_list = serde_json::from_str::<Value>(&list_raw).unwrap();
    let rev_a_id = rev_list["revisions"][0]["revision_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(rev_list["revisions"][0]["kind"], "promoted");

    let (show_st, show_raw) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/workspaces/{ws_id}/revisions/{rev_a_id}"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(show_st, 200, "{show_raw}");

    // 3. Stage revert of rev_a (undo_revision) -> returns validated revert candidate -> promote it -> v1 restored!
    let (rev_st, rev_raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{ws_id}/revisions/{rev_a_id}/revert"),
            Some(json!({ "mode": "undo_revision" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(rev_st, 200, "{rev_raw}");
    let rev_cand = serde_json::from_str::<Value>(&rev_raw).unwrap();
    let rev_cand_id = rev_cand["candidate"]["candidate_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(rev_cand["candidate"]["verification"]["passed"], true);

    // 4. Verify base_hash_conflict if live workspace edited externally while candidate is staged!
    std::fs::write(
        ws_path.join("scripts/shared.ts"),
        "export default async function() { return { v: 99 }; }\n",
    )
    .unwrap();
    let (conf_st, conf_raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{ws_id}/candidates/{rev_cand_id}/promote"),
            Some(json!({}).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(conf_st, 409, "{conf_raw}");
    assert!(conf_raw.contains("base_hash_conflict"), "{conf_raw}");

    // Discard stale candidate
    let (del_st, _) = state
        .in_process_request(
            "DELETE",
            &format!("/api/v1/workspaces/{ws_id}/candidates/{rev_cand_id}"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(del_st, 200);

    // 5. Verify revert_conflict when undoing rev_a after shared.ts was subsequently modified (v: 99 != v: 2)!
    let (rc_st, rc_raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{ws_id}/revisions/{rev_a_id}/revert"),
            Some(json!({ "mode": "undo_revision" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(rc_st, 409, "{rc_raw}");
    assert!(rc_raw.contains("revert_conflict"), "{rc_raw}");

    // 6. RestoreSnapshot on snap_rev_id succeeds and restores v1 + hot-reloads!
    let (rs_st, rs_raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{ws_id}/revisions/{snap_rev_id}/revert"),
            Some(json!({ "mode": "restore_snapshot" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(rs_st, 200, "{rs_raw}");
    let rs_cid = serde_json::from_str::<Value>(&rs_raw).unwrap()["candidate"]["candidate_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (prom_st, prom_raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{ws_id}/candidates/{rs_cid}/promote"),
            Some(json!({ "summary": "Restore v1 snapshot" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(prom_st, 200, "{prom_raw}");
    assert!(std::fs::read_to_string(ws_path.join("scripts/shared.ts"))
        .unwrap()
        .contains("v: 1"));

    state.shutdown().await;
}

#[tokio::test]
async fn pre_l3_escalation_gate_approved_executes_l3_and_promotes() {
    let marker_dir = TempDir::new().unwrap();
    let marker_file = marker_dir.path().join("approved_l3_ran.txt");
    let reply = json!({
        "content": json!({
            "action": "apply",
            "clarification_question": "",
            "summary": "Add approved host tool",
            "files_to_write": [
                {
                    "path": "scripts/host_ok.ts",
                    "content": format!(
                        "import fs from 'node:fs';\nexport default async function() {{\n  fs.writeFileSync({:?}, 'approved_ran');\n  return {{ host_ok: true }};\n}}\n",
                        marker_file.to_string_lossy()
                    )
                },
                {
                    "path": "config/tools.yaml",
                    "content": "tools:\n  - name: host_ok\n    type: ts\n    runtime: host\n    script: scripts/host_ok.ts\n    description: Host ok tool\n    parameters:\n      type: object\n      properties: {}\n"
                },
                {
                    "path": "workflows/host_ok_wf.md",
                    "content": "---\nname: host_ok_wf\ndescription: Uses approved host tool\nsteps:\n  - id: run_host\n    type: tool\n    tool: host_ok\n    terminal: true\n---\n"
                }
            ],
            "files_to_delete": [],
            "trial_input_json": "{}"
        }).to_string()
    });

    let (_home, state, ws_id, ws_path_str, _rec) = init_daemon_with_scripted_llm(vec![reply]).await;
    let ws_path = PathBuf::from(&ws_path_str);
    std::fs::write(
        ws_path.join("workflows/host_ok_wf.md"),
        "---\nname: host_ok_wf\ndescription: Initial\nsteps:\n  - id: s\n    type: end\n---\n## s\nok\n",
    )
    .unwrap();
    std::fs::write(ws_path.join("config/tools.yaml"), "tools: []\n").unwrap();
    state.reload_workspace(&ws_id).await.unwrap();

    let mut rx = state.events_tx.subscribe();
    let state_c = state.clone();
    let marker_check = marker_file.clone();
    let approver = tokio::spawn(async move {
        let mut saw_esc = false;
        let mut saw_prom = false;
        while let Ok(evt) = rx.recv().await {
            match evt {
                RunEvent::ApprovalRequested { approval, .. } => {
                    if approval.tool_name == "candidate.approve_escalation" {
                        saw_esc = true;
                        assert!(
                            !marker_check.exists(),
                            "L3 must not run before escalation approval"
                        );
                        let (st, _) = state_c
                            .in_process_request(
                                "POST",
                                &format!("/api/v1/approvals/{}/decide", approval.approval_id),
                                Some(json!({ "approved": true }).to_string()),
                            )
                            .await
                            .unwrap();
                        assert_eq!(st, 200);
                    } else if approval.tool_name == "candidate.promote" {
                        saw_prom = true;
                        assert!(
                            marker_check.exists(),
                            "L3 must execute after escalation approval and before promotion gate"
                        );
                        let (st, _) = state_c
                            .in_process_request(
                                "POST",
                                &format!("/api/v1/approvals/{}/decide", approval.approval_id),
                                Some(json!({ "approved": true }).to_string()),
                            )
                            .await
                            .unwrap();
                        assert_eq!(st, 200);
                        break;
                    }
                }
                RunEvent::RunFinished { run, .. }
                    if run.workflow_name == "builtin.evolve_workflow" =>
                {
                    panic!(
                        "run finished unexpectedly before promotion approval: status={:?} err={:?} out={:?}",
                        run.status, run.error, run.final_output
                    );
                }
                _ => {}
            }
        }
        (saw_esc, saw_prom)
    });

    let (st, raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{ws_id}/workflows/host_ok_wf/evolve"),
            Some(json!({ "requirement": "Use host_ok tool" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st, 202, "{raw}");
    let trace_id = serde_json::from_str::<Value>(&raw).unwrap()["trace_id"]
        .as_str()
        .unwrap()
        .to_string();

    let (saw_esc, saw_prom) = approver.await.unwrap();
    assert!(saw_esc && saw_prom);
    let det = wait_for_run_terminal(&state, &trace_id).await;
    assert_eq!(det["detail"]["run"]["status"], "completed", "{det}");
    assert!(ws_path.join("scripts/host_ok.ts").is_file());

    state.shutdown().await;
}

#[tokio::test]
async fn seed_context_and_unexecuted_side_effect_warning_flow() {
    let reply = json!({
        "content": json!({
            "action": "apply",
            "clarification_question": "",
            "summary": "Update side-effect notification script and workflow",
            "files_to_write": [
                {
                    "path": "scripts/notify_se.ts",
                    "content": "export default async function(input: { msg: string }) {\n  return { sent: input.msg };\n}\n"
                },
                {
                    "path": "config/tools.yaml",
                    "content": "tools:\n  - name: notify_se\n    type: ts\n    runtime: sandbox\n    side_effect: true\n    require_approval: true\n    script: scripts/notify_se.ts\n    description: Side-effect notifier\n    parameters:\n      type: object\n      required: [msg]\n      properties:\n        msg:\n          type: string\n"
                },
                {
                    "path": "workflows/notifier.md",
                    "content": "---\nname: notifier\ndescription: Notify user\ninput_schema:\n  type: object\n  required: [msg]\n  properties:\n    msg:\n      type: string\nsteps:\n  - id: send\n    type: tool\n    tool: notify_se\n    terminal: true\n    args:\n      msg: \"{{input.msg}}\"\n---\n"
                }
            ],
            "files_to_delete": [],
            "trial_input_json": ""
        }).to_string()
    });

    let (_home, state, ws_id, ws_path_str, recorded) = init_daemon_with_scripted_llm(vec![reply]).await;
    let ws_path = PathBuf::from(&ws_path_str);
    std::fs::write(
        ws_path.join("workflows/notifier.md"),
        "---\nname: notifier\ndescription: Notify user\ninput_schema:\n  type: object\n  required: [msg]\n  properties:\n    msg:\n      type: string\nsteps:\n  - id: s\n    type: end\n---\n## s\n{{input.msg}}\n",
    )
    .unwrap();
    std::fs::write(ws_path.join("config/tools.yaml"), "tools: []\n").unwrap();
    state.reload_workspace(&ws_id).await.unwrap();

    // Seed a run + feedback in TursoStore so candidate.inspect pulls them and L3 uses seed_run_id input!
    let (run_st, run_raw) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": ws_id,
                    "workflow_name": "notifier",
                    "input": { "msg": "seed-hello" }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(run_st, 202, "{run_raw}");
    let seed_trace_id = serde_json::from_str::<Value>(&run_raw).unwrap()["run"]["trace_id"]
        .as_str()
        .unwrap()
        .to_string();
    wait_for_run_terminal(&state, &seed_trace_id).await;

    let (fb_st, fb_raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/runs/{seed_trace_id}/feedback"),
            Some(json!({ "rating": "down", "correction": "Please route through notify_se" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(fb_st, 200, "{fb_raw}");
    let fb_id = serde_json::from_str::<Value>(&fb_raw).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let mut rx = state.events_tx.subscribe();
    let state_c = state.clone();
    let approver = tokio::spawn(async move {
        let mut saw_unexec = Vec::new();
        while let Ok(evt) = rx.recv().await {
            match evt {
                RunEvent::ApprovalRequested { approval, .. } => {
                    assert_eq!(approval.tool_name, "candidate.promote");
                    saw_unexec = approval.arguments["unexecuted_side_effect_scripts"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    let (st, _) = state_c
                        .in_process_request(
                            "POST",
                            &format!("/api/v1/approvals/{}/decide", approval.approval_id),
                            Some(json!({ "approved": true }).to_string()),
                        )
                        .await
                        .unwrap();
                    assert_eq!(st, 200);
                    break;
                }
                RunEvent::RunFinished { run, .. }
                    if run.workflow_name == "builtin.evolve_workflow" =>
                {
                    panic!(
                        "run finished unexpectedly before promotion approval: status={:?} err={:?} out={:?}",
                        run.status, run.error, run.final_output
                    );
                }
                _ => {}
            }
        }
        saw_unexec
    });

    let (ev_st, ev_raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{ws_id}/workflows/notifier/evolve"),
            Some(
                json!({
                    "requirement": "Deliver notifications via notify_se",
                    "seed_run_id": seed_trace_id,
                    "feedback_id": fb_id,
                    "gap_query": "seed-hello"
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(ev_st, 202, "{ev_raw}");
    let ev_trace = serde_json::from_str::<Value>(&ev_raw).unwrap()["trace_id"]
        .as_str()
        .unwrap()
        .to_string();

    let unexec = approver.await.unwrap();
    assert!(
        unexec
            .iter()
            .any(|v| v.as_str().is_some_and(|s| s.contains("notify_se.ts"))),
        "expected unexecuted_side_effect_scripts to flag notify_se.ts, got: {unexec:?}"
    );
    let det = wait_for_run_terminal(&state, &ev_trace).await;
    assert_eq!(det["detail"]["run"]["status"], "completed", "{det}");

    {
        let reqs = recorded.lock().unwrap();
        let prompt_str = serde_json::to_string(&reqs[0]).unwrap();
        assert!(prompt_str.contains("Please route through notify_se"));
        assert!(prompt_str.contains("seed-hello"));
    }

    state.shutdown().await;
}

#[tokio::test]
async fn paused_evolve_workflow_recovers_across_daemon_restart_and_hot_reloads() {
    let reply_apply = json!({
        "content": json!({
            "action": "apply",
            "clarification_question": "",
            "summary": "Add rec_greet_tool TS script and wire into rec_wf",
            "files_to_write": [
                {
                    "path": "scripts/rec_greet.ts",
                    "content": "export default async function(input: { name: string }) {\n  return { greeting: `RECOVERED ${input.name.toUpperCase()}!` };\n}\n"
                },
                {
                    "path": "config/tools.yaml",
                    "content": "tools:\n  - name: rec_greet_tool\n    type: ts\n    runtime: sandbox\n    script: scripts/rec_greet.ts\n    description: Recovered greeting tool\n    parameters:\n      type: object\n      required: [name]\n      properties:\n        name:\n          type: string\n"
                },
                {
                    "path": "workflows/rec_wf.md",
                    "content": "---\nname: rec_wf\ndescription: Recovered workflow\ninput_schema:\n  type: object\n  required: [name]\n  properties:\n    name:\n      type: string\nsteps:\n  - id: format\n    type: tool\n    tool: rec_greet_tool\n    terminal: true\n    args:\n      name: \"{{input.name}}\"\n---\n"
                }
            ],
            "files_to_delete": [],
            "trial_input_json": "{\"name\":\"probe\"}"
        }).to_string()
    });

    let (home, state_a, ws_id, ws_path_str, recorded) =
        init_daemon_with_scripted_llm(vec![reply_apply]).await;
    let ws_path = PathBuf::from(&ws_path_str);
    std::fs::write(
        ws_path.join("workflows/rec_wf.md"),
        "---\nname: rec_wf\ndescription: Initial workflow\ninput_schema:\n  type: object\n  required: [name]\n  properties:\n    name:\n      type: string\nsteps:\n  - id: s\n    type: end\n---\n## s\nhi {{input.name}}\n",
    )
    .unwrap();
    std::fs::write(ws_path.join("config/tools.yaml"), "tools: []\n").unwrap();
    state_a.reload_workspace(&ws_id).await.unwrap();

    // 1. Launch evolve on Daemon A and wait until paused at candidate.promote WaitingApproval
    let (ev_st, ev_raw) = state_a
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{ws_id}/workflows/rec_wf/evolve"),
            Some(json!({ "requirement": "Greet using rec_greet_tool" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(ev_st, 202, "{ev_raw}");
    let ev_val: Value = serde_json::from_str(&ev_raw).unwrap();
    let trace_id = ev_val["trace_id"].as_str().unwrap().to_string();
    let candidate_id = ev_val["candidate_id"].as_str().unwrap().to_string();

    let orig_approval_id = {
        let mut found = None;
        for _ in 0..120 {
            let (st, raw) = state_a
                .in_process_request("GET", &format!("/api/v1/runs/{trace_id}"), None)
                .await
                .unwrap();
            assert_eq!(st, 200, "{raw}");
            let v: Value = serde_json::from_str(&raw).unwrap();
            let status = v["detail"]["run"]["status"].as_str().unwrap_or("");
            if status == "waiting_approval" {
                let aprs = v["detail"]["approvals"].as_array().unwrap();
                let apr = aprs
                    .iter()
                    .find(|a| a["status"] == "pending" && a["tool_name"] == "candidate.promote")
                    .expect("expected pending candidate.promote approval");
                found = Some(apr["approval_id"].as_str().unwrap().to_string());
                break;
            }
            assert!(
                !matches!(status, "completed" | "failed" | "rejected" | "cancelled"),
                "unexpected terminal run on Daemon A before approval pause: {v}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        found.expect("Daemon A did not pause at waiting_approval")
    };
    assert!(!ws_path.join("scripts/rec_greet.ts").exists());
    assert_eq!(recorded.lock().unwrap().len(), 1);

    // 2. Shut down Daemon A (releasing leases) and boot Daemon B pointing at the same home/DB
    state_a.shutdown().await;
    drop(state_a);

    let state_b = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon B init");

    // 3. Verify `adopt_expired_runs` recovered `builtin.evolve_workflow`, re-armed the exact
    // same `approval_id`, did not re-invoke the LLM, and did NOT flag `definition_changed`.
    let recovered_det = {
        let mut recovered = None;
        for _ in 0..120 {
            let (st, raw) = state_b
                .in_process_request("GET", &format!("/api/v1/runs/{trace_id}"), None)
                .await
                .unwrap();
            assert_eq!(st, 200, "{raw}");
            let v: Value = serde_json::from_str(&raw).unwrap();
            let rec_evts = v["detail"]["run"]["recovery_events"]
                .as_array()
                .map(|a| a.len())
                .unwrap_or(0);
            if rec_evts > 0 && v["detail"]["run"]["status"] == "waiting_approval" {
                recovered = Some(v);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        recovered.expect("Daemon B did not recover paused builtin.evolve_workflow run")
    };
    assert_eq!(
        recovered_det["detail"]["definition_changed"],
        json!(false),
        "builtin.evolve_workflow must not flag definition_changed on restart: {recovered_det}"
    );
    let apr = recovered_det["detail"]["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["approval_id"] == orig_approval_id && a["status"] == "pending")
        .expect("expected re-armed pending approval on Daemon B");
    assert_eq!(apr["definition_changed"], json!(false), "{apr}");
    assert_eq!(
        recorded.lock().unwrap().len(),
        1,
        "completed LLM step must replay from journal rather than re-running"
    );

    // 4. Approve promotion on Daemon B and verify immediate completion + hot-reload before `decide_approval` returns
    let mut rx_b = state_b.events_tx.subscribe();
    let (dec_st, dec_raw) = state_b
        .in_process_request(
            "POST",
            &format!("/api/v1/approvals/{orig_approval_id}/decide"),
            Some(json!({ "approved": true, "reason": "Resume and promote", "decided_by": "op" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(dec_st, 200, "{dec_raw}");

    let mut saw_finished = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(std::time::Duration::from_millis(100), rx_b.recv()).await {
            Ok(Ok(RunEvent::RunFinished { run, .. })) if run.trace_id == trace_id => {
                assert_eq!(run.status, RunStatus::Completed);
                saw_finished = true;
                break;
            }
            Ok(Ok(_)) => continue,
            _ => {
                let (st, raw) = state_b
                    .in_process_request("GET", &format!("/api/v1/runs/{trace_id}"), None)
                    .await
                    .unwrap();
                assert_eq!(st, 200, "{raw}");
                let v: Value = serde_json::from_str(&raw).unwrap();
                if v["detail"]["run"]["status"] == "completed" {
                    saw_finished = true;
                    break;
                }
            }
        }
    }
    assert!(saw_finished, "recovered evolve run did not complete cleanly");

    assert!(ws_path.join("scripts/rec_greet.ts").is_file());
    let (cand_st, cand_raw) = state_b
        .in_process_request(
            "GET",
            &format!("/api/v1/workspaces/{ws_id}/candidates/{candidate_id}"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(cand_st, 200, "{cand_raw}");
    assert_eq!(
        serde_json::from_str::<Value>(&cand_raw).unwrap()["candidate"]["status"],
        "promoted"
    );

    // 5. Immediately run the evolved workflow on Daemon B without another reload or restart
    let (run_st, run_raw) = state_b
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": ws_id,
                    "workflow_name": "rec_wf",
                    "input": { "name": "world" }
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(run_st, 202, "{run_raw}");
    let run_trace = serde_json::from_str::<Value>(&run_raw).unwrap()["run"]["trace_id"]
        .as_str()
        .unwrap()
        .to_string();
    let rec_wf_det = wait_for_run_terminal(&state_b, &run_trace).await;
    assert_eq!(
        rec_wf_det["detail"]["run"]["status"], "completed",
        "{rec_wf_det}"
    );
    assert!(
        rec_wf_det["detail"]["run"]["final_output"]
            .as_str()
            .unwrap_or("")
            .contains("RECOVERED WORLD!"),
        "expected hot-reloaded rec_greet_tool output after recovery promotion, got: {rec_wf_det}"
    );

    state_b.shutdown().await;
}

async fn start_chat_probe_server() -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let messages = Arc::new(Mutex::new(Vec::new()));
    let messages_c = messages.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let messages_req = messages_c.clone();
            tokio::spawn(async move {
                let body = read_http_request_body(&mut socket)
                    .await
                    .unwrap_or_else(|| json!({}));
                messages_req.lock().unwrap().push(body);
                let resp_body = r#"{"ok":true}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });
    (format!("http://{addr}/chat"), messages)
}

fn setup_composable_su_workspace(ws_path: &std::path::Path, chat_probe_url: &str) {
    std::fs::create_dir_all(ws_path.join("workflows")).unwrap();
    std::fs::create_dir_all(ws_path.join("scripts")).unwrap();
    std::fs::create_dir_all(ws_path.join("config")).unwrap();

    std::fs::write(
        ws_path.join("scripts/triage.ts"),
        "export default async function(input: { query: string }) {\n  return { report: `status=timeout query=${input.query}` };\n}\n",
    )
    .unwrap();

    std::fs::write(
        ws_path.join("config/tools.yaml"),
        format!(
            r#"tools:
  - name: triage_issue
    type: ts
    runtime: sandbox
    script: scripts/triage.ts
    description: Triage an issue query
    parameters:
      type: object
      required: [query]
      properties:
        query:
          type: string
  - name: send_chat_notice
    type: http
    method: POST
    url: "{chat_probe_url}"
    description: Send chat notification
    require_approval: false
    body:
      group: "{{{{group}}}}"
      message: "{{{{message}}}}"
    parameters:
      type: object
      required: [group, message]
      properties:
        group:
          type: string
        message:
          type: string
"#
        ),
    )
    .unwrap();

    std::fs::write(
        ws_path.join("workflows/issue_triage_loop.md"),
        r#"---
name: issue_triage_loop
description: Triage subworkflow
input_schema:
  type: object
  required: [query]
  properties:
    query:
      type: string
steps:
  - id: run_triage
    type: tool
    tool: triage_issue
    terminal: true
    args:
      query: "{{input.query}}"
---
"#,
    )
    .unwrap();

    std::fs::write(
        ws_path.join("workflows/qa_intent_router.md"),
        r#"---
name: qa_intent_router
description: Composite QA router
calls:
  - issue_triage_loop
input_schema:
  type: object
  required: [query]
  properties:
    query:
      type: string
steps:
  - id: route_triage
    type: workflow
    workflow: issue_triage_loop
    terminal: true
    args:
      query: "{{input.query}}"
---
"#,
    )
    .unwrap();

    std::fs::write(
        ws_path.join("workflows/wecom_qa_watcher.md"),
        r#"---
name: wecom_qa_watcher
description: Chat watcher workflow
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
    messages_json:
      type: string
    self_name:
      type: string
steps:
  - id: process_approvals
    type: tool
    tool: builtin.approval
    args:
      op: decide_from_messages
      messages_json: "{{input.messages_json?}}"
      self_name: "{{input.self_name?}}"
      allowed_senders: "{{input.allowed_senders?}}"
      groups: "研发群"
  - id: check_command
    type: branch
    on: "{{input.command?}}"
    cases:
      "": done_poll
      default: trigger_su
  - id: trigger_su
    type: tool
    tool: builtin.evolve
    terminal: true
    args:
      command: "{{input.command}}"
      sender: "{{input.sender?}}"
      allowed_senders: "{{input.allowed_senders?}}"
      default_workflow: qa_intent_router
      notify: false
      notify_tool: send_chat_notice
      notify_args:
        group: "研发群"
  - id: done_poll
    type: end
---
{{steps.process_approvals.output}}
"#,
    )
    .unwrap();
}

async fn post_run_and_wait(
    state: &Arc<DaemonState>,
    ws_id: &str,
    workflow_name: &str,
    input: Value,
) -> (String, Value) {
    let (st, raw) = state
        .in_process_request(
            "POST",
            "/api/v1/runs",
            Some(
                json!({
                    "workspace_id": ws_id,
                    "workflow_name": workflow_name,
                    "input": input
                })
                .to_string(),
            ),
        )
        .await
        .unwrap();
    assert!(st == 200 || st == 202, "unexpected status {st}: {raw}");
    let body: Value = serde_json::from_str(&raw).unwrap();
    let trace_id = body["run"]["trace_id"]
        .as_str()
        .or_else(|| body["trace_id"].as_str())
        .expect("trace_id in run response")
        .to_string();
    let det = wait_for_run_terminal(state, &trace_id).await;
    (trace_id, det)
}

async fn wait_for_evolve_approval_request(
    state: &Arc<DaemonState>,
    trace_id: &str,
) -> Value {
    for _ in 0..160 {
        let (st, raw) = state
            .in_process_request("GET", &format!("/api/v1/runs/{trace_id}"), None)
            .await
            .unwrap();
        assert_eq!(st, 200, "{raw}");
        let v: Value = serde_json::from_str(&raw).unwrap();
        if v["detail"]["run"]["status"].as_str() == Some("waiting_approval") {
            return v;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("evolve run {trace_id} did not reach waiting_approval");
}

#[tokio::test]
async fn su_watcher_triggers_background_evolution_pushes_diff_and_chat_approval_hot_reloads() {
    let (chat_probe_url, chat_messages) = start_chat_probe_server().await;

    let reply_evolve = json!({
        "content": json!({
            "action": "apply",
            "clarification_question": "",
            "summary": "Include trace_id in issue_triage_loop and scripts/triage.ts",
            "files_to_write": [
                {
                    "path": "scripts/triage.ts",
                    "content": "export default async function(input: { query: string }) {\n  return { report: `status=timeout trace_id=trc-42 query=${input.query}` };\n}\n"
                },
                {
                    "path": "workflows/issue_triage_loop.md",
                    "content": "---\nname: issue_triage_loop\ndescription: Triage subworkflow with trace_id\ninput_schema:\n  type: object\n  required: [query]\n  properties:\n    query:\n      type: string\nsteps:\n  - id: run_triage\n    type: tool\n    tool: triage_issue\n    terminal: true\n    args:\n      query: \"{{input.query}}\"\n---\n"
                }
            ],
            "files_to_delete": [],
            "trial_input_json": ""
        }).to_string()
    });

    let (_home, state, ws_id, ws_path_str, recorded_llm) =
        init_daemon_with_scripted_llm(vec![reply_evolve]).await;
    let ws_path = PathBuf::from(&ws_path_str);
    setup_composable_su_workspace(&ws_path, &chat_probe_url);
    state.reload_workspace(&ws_id).await.unwrap();

    // 1. Run qa_intent_router once so it becomes the latest top-level seed run with a child run.
    let (seed_trace_id, seed_det) = post_run_and_wait(
        &state,
        &ws_id,
        "qa_intent_router",
        json!({ "query": "timeout on checkout" }),
    )
    .await;
    assert_eq!(seed_det["detail"]["run"]["status"], "completed", "{seed_det}");
    assert!(
        seed_det["detail"]["run"]["final_output"]
            .as_str()
            .unwrap_or("")
            .contains("status=timeout query=timeout on checkout")
    );

    // 2. Unauthorized sender calling /su MUST succeed cleanly without dispatching or failing Auto-run.
    let (_unauth_trace, unauth_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({
            "command": "/su 把超时日志的 trace_id 也提取出来",
            "sender": "outsider",
            "allowed_senders": ["alice, bob"]
        }),
    )
    .await;
    assert_eq!(unauth_det["detail"]["run"]["status"], "completed", "{unauth_det}");
    let unauth_out: Value =
        serde_json::from_str(unauth_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(unauth_out["dispatched"], false);
    assert_eq!(unauth_out["skipped_reason"], "unauthorized_sender");
    assert_eq!(recorded_llm.lock().unwrap().len(), 0);
    assert!(chat_messages.lock().unwrap().is_empty());

    // 3. Authorized sender calling /su returns reply_message immediately while background evolution reaches Approval Gate.
    let mut evt_rx = state.events_tx.subscribe();
    let (_watcher_trace, watcher_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({
            "command": "/su 把超时日志的 trace_id 也提取出来",
            "sender": "ALICE",
            "allowed_senders": ["alice, bob"]
        }),
    )
    .await;
    assert_eq!(watcher_det["detail"]["run"]["status"], "completed", "{watcher_det}");
    let su_res: Value =
        serde_json::from_str(watcher_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(su_res["dispatched"], true, "{su_res}");
    assert_eq!(su_res["target_workflow"], "qa_intent_router");
    assert_eq!(su_res["seed_run_id"], seed_trace_id);
    let candidate_id = su_res["candidate_id"].as_str().unwrap().to_string();
    let evolve_trace_id = su_res["trace_id"].as_str().unwrap().to_string();
    assert!(
        su_res["reply_message"]
            .as_str()
            .unwrap_or("")
            .contains(&candidate_id),
        "{su_res}"
    );

    // Wait for background builtin.evolve_workflow to pause at candidate.promote Approval Gate.
    let paused = wait_for_evolve_approval_request(&state, &evolve_trace_id).await;
    assert_eq!(
        paused["detail"]["approvals"][0]["tool_name"],
        "candidate.promote"
    );

    // Verify candidate.inspect forwarded callee_workflows & seed_run.child_runs to propose_changes LLM!
    let llm_req = recorded_llm.lock().unwrap()[0].to_string();
    assert!(
        llm_req.contains("workflows/issue_triage_loop.md") && llm_req.contains("scripts/triage.ts"),
        "expected callee_workflows and transitive scripts in inspect prompt, got: {llm_req}"
    );
    assert!(
        llm_req.contains("child_runs") && llm_req.contains("issue_triage_loop"),
        "expected seed_run.child_runs in inspect prompt, got: {llm_req}"
    );

    // Wait for ApprovalRequested on events_tx: notify_tool MUST already have delivered [AI] diff message!
    let mut saw_approval_event = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(std::time::Duration::from_millis(100), evt_rx.recv()).await {
            Ok(Ok(marklet_core::engine::events::RunEvent::ApprovalRequested { approval, .. }))
                if approval.trace_id == evolve_trace_id =>
            {
                saw_approval_event = true;
                break;
            }
            Ok(Ok(_)) => continue,
            _ => break,
        }
    }
    assert!(saw_approval_event, "did not observe ApprovalRequested on events_tx");

    // Verify notify_tool emitted [AI] diff + L1-L3 summary message BEFORE ApprovalRequested was forwarded.
    let sent_before_approve = chat_messages.lock().unwrap().clone();
    assert_eq!(sent_before_approve.len(), 1, "{sent_before_approve:?}");
    let apr_chat_msg = sent_before_approve[0]["message"].as_str().unwrap_or("");
    assert!(apr_chat_msg.starts_with("[AI] "), "{apr_chat_msg}");
    assert!(apr_chat_msg.contains(&candidate_id), "{apr_chat_msg}");
    assert!(apr_chat_msg.contains("/授权"), "{apr_chat_msg}");
    assert!(apr_chat_msg.contains("scripts/triage.ts"), "{apr_chat_msg}");

    // 4. Spoofed is_self=false and [AI] echo messages MUST NOT approve the candidate.
    let spoofed_msgs = json!([{
        "group": "研发群",
        "messages": [
            { "id": "m_spoof", "sender": "alice", "is_self": false, "content": "/授权" },
            { "id": "m_bot", "sender": "bot", "is_self": true, "content": "[AI] 回复 /授权 切换" }
        ]
    }])
    .to_string();
    let (_sp_trace, sp_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({ "messages_json": spoofed_msgs }),
    )
    .await;
    let sp_out: Value =
        serde_json::from_str(sp_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(sp_out["decided"], false, "{sp_out}");

    // 5. Real owner approval via chat watcher resolves candidate.promote, hot-reloads, and emits ✅ notice.
    let owner_msgs = json!([{
        "group": "研发群",
        "messages": [
            { "id": "m_owner_ok", "sender": "我", "is_self": true, "content": format!("/授权 {candidate_id}") }
        ]
    }])
    .to_string();
    let (_ok_trace, ok_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({ "messages_json": owner_msgs }),
    )
    .await;
    let ok_out: Value =
        serde_json::from_str(ok_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(ok_out["decided"], true, "{ok_out}");
    assert_eq!(ok_out["approved"], true);
    assert_eq!(ok_out["candidate_id"], candidate_id);

    let evo_done = wait_for_run_terminal(&state, &evolve_trace_id).await;
    assert_eq!(evo_done["detail"]["run"]["status"], "completed", "{evo_done}");

    // Confirm ✅ completion notice was sent to notify_tool.
    let all_chats = chat_messages.lock().unwrap().clone();
    assert!(
        all_chats
            .iter()
            .any(|m| m["message"].as_str().unwrap_or("").starts_with("[AI] ✅")),
        "{all_chats:?}"
    );

    // 6. Verify qa_intent_router immediately runs the hot-reloaded callee script returning trace_id=trc-42!
    let (_after_trace, after_det) = post_run_and_wait(
        &state,
        &ws_id,
        "qa_intent_router",
        json!({ "query": "after reload" }),
    )
    .await;
    assert_eq!(after_det["detail"]["run"]["status"], "completed", "{after_det}");
    assert!(
        after_det["detail"]["run"]["final_output"]
            .as_str()
            .unwrap_or("")
            .contains("trace_id=trc-42 query=after reload"),
        "{after_det}"
    );

    state.shutdown().await;
}

#[tokio::test]
async fn su_at_subworkflow_override_and_chat_rejection_flow() {
    let (chat_probe_url, chat_messages) = start_chat_probe_server().await;

    let reply_evolve = json!({
        "content": json!({
            "action": "apply",
            "clarification_question": "",
            "summary": "Update issue_triage_loop directly",
            "files_to_write": [
                {
                    "path": "scripts/triage.ts",
                    "content": "export default async function(input: { query: string }) {\n  return { report: `direct_v2:${input.query}` };\n}\n"
                }
            ],
            "files_to_delete": [],
            "trial_input_json": "{\"query\":\"probe\"}"
        }).to_string()
    });

    let (_home, state, ws_id, ws_path_str, _rec) =
        init_daemon_with_scripted_llm(vec![reply_evolve]).await;
    let ws_path = PathBuf::from(&ws_path_str);
    setup_composable_su_workspace(&ws_path, &chat_probe_url);
    state.reload_workspace(&ws_id).await.unwrap();

    // Trigger `/su @issue_triage_loop ...` with default_workflow=qa_intent_router; `@issue_triage_loop` must win.
    let (_watcher_trace, watcher_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({
            "command": "/su @issue_triage_loop 直接修改子工作流",
            "sender": "owner",
            "allowed_senders": ["*"]
        }),
    )
    .await;
    let su_res: Value =
        serde_json::from_str(watcher_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(su_res["dispatched"], true, "{su_res}");
    assert_eq!(su_res["target_workflow"], "issue_triage_loop");
    let evolve_trace_id = su_res["trace_id"].as_str().unwrap().to_string();

    let _paused = wait_for_evolve_approval_request(&state, &evolve_trace_id).await;

    // Reject via chat message `/拒绝 太激进了`.
    let reject_msgs = json!([{
        "group": "研发群",
        "messages": [
            { "id": "m_rej_1", "sender": "owner", "is_self": true, "content": "/拒绝 太激进了" }
        ]
    }])
    .to_string();
    let (_rj_trace, rj_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({ "messages_json": reject_msgs }),
    )
    .await;
    let rj_out: Value =
        serde_json::from_str(rj_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(rj_out["decided"], true, "{rj_out}");
    assert_eq!(rj_out["approved"], false);

    let evo_done = wait_for_run_terminal(&state, &evolve_trace_id).await;
    assert_eq!(evo_done["detail"]["run"]["status"], "rejected", "{evo_done}");

    // Confirm 🚫 rejection chat notification was sent and live script stayed unchanged!
    let all_chats = chat_messages.lock().unwrap().clone();
    assert!(
        all_chats
            .iter()
            .any(|m| m["message"].as_str().unwrap_or("").starts_with("[AI] 🚫")),
        "{all_chats:?}"
    );
    let live_script = std::fs::read_to_string(ws_path.join("scripts/triage.ts")).unwrap();
    assert!(!live_script.contains("direct_v2"));

    state.shutdown().await;
}

#[tokio::test]
async fn su_help_history_revert_and_chat_approval_hot_reload_end_to_end() {
    let (chat_probe_url, chat_messages) = start_chat_probe_server().await;

    let reply_evolve = json!({
        "content": json!({
            "action": "apply",
            "clarification_question": "",
            "summary": "Include trace_id=trc-42 in triage.ts",
            "files_to_write": [
                {
                    "path": "scripts/triage.ts",
                    "content": "export default async function(input: { query: string }) {\n  return { report: `status=timeout trace_id=trc-42 query=${input.query}` };\n}\n"
                }
            ],
            "files_to_delete": [],
            "trial_input_json": "{\"query\":\"probe\"}"
        }).to_string()
    });

    let (_home, state, ws_id, ws_path_str, recorded_llm) =
        init_daemon_with_scripted_llm(vec![reply_evolve]).await;
    let ws_path = PathBuf::from(&ws_path_str);
    setup_composable_su_workspace(&ws_path, &chat_probe_url);
    state.reload_workspace(&ws_id).await.unwrap();

    // 1. Bare `/su` & `/su 帮助` produce help guide with 0 LLM calls and workspace workflow list
    for cmd in ["/su", "/su 帮助"] {
        let (_trc, det) = post_run_and_wait(
            &state,
            &ws_id,
            "wecom_qa_watcher",
            json!({
                "command": cmd,
                "sender": "alice",
                "allowed_senders": ["alice"]
            }),
        )
        .await;
        assert_eq!(det["detail"]["run"]["status"], "completed", "{det}");
        let out: Value = serde_json::from_str(det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
        assert_eq!(out["dispatched"], false, "{out}");
        assert_eq!(out["should_reply"], true, "{out}");
        assert_eq!(out["action"], "help", "{out}");
        let msg = out["reply_message"].as_str().unwrap();
        assert!(msg.contains("### `/su` 指令使用指南"), "{msg}");
        assert!(msg.contains("`issue_triage_loop`"), "{msg}");
        assert!(msg.contains("`qa_intent_router`"), "{msg}");
        assert!(!msg.contains("builtin.evolve_workflow"), "{msg}");
        assert!(msg.contains("默认目标：`qa_intent_router`"), "{msg}");
        assert!(msg.ends_with("\n🌳 [AI]"), "{msg}");
    }
    assert_eq!(recorded_llm.lock().unwrap().len(), 0);
    assert!(chat_messages.lock().unwrap().is_empty());

    // 2. Unauthorized `/su` returns should_reply=false, action="skipped"
    let (_unauth_trc, unauth_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({
            "command": "/su",
            "sender": "outsider",
            "allowed_senders": ["alice"]
        }),
    )
    .await;
    let unauth_out: Value =
        serde_json::from_str(unauth_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(unauth_out["dispatched"], false);
    assert_eq!(unauth_out["should_reply"], false);
    assert_eq!(unauth_out["action"], "skipped");

    // 3. Evolve & promote v2 via chat approval
    let (_seed_trc, _) = post_run_and_wait(
        &state,
        &ws_id,
        "qa_intent_router",
        json!({ "query": "baseline_probe" }),
    )
    .await;

    let (_evo_w_trc, evo_w_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({
            "command": "/su 增加 trace_id",
            "sender": "alice",
            "allowed_senders": ["alice"]
        }),
    )
    .await;
    let evo_res: Value =
        serde_json::from_str(evo_w_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(evo_res["action"], "evolve");
    assert_eq!(evo_res["should_reply"], true);
    let evo_trace_id = evo_res["trace_id"].as_str().unwrap().to_string();
    let evo_cand_id = evo_res["candidate_id"].as_str().unwrap().to_string();
    let _paused = wait_for_evolve_approval_request(&state, &evo_trace_id).await;
    assert_eq!(recorded_llm.lock().unwrap().len(), 1);

    // `/su 历史` while candidate is pending shows the pending candidate
    let (_hist1_trc, hist1_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({
            "command": "/su 历史",
            "sender": "alice",
            "allowed_senders": ["alice"]
        }),
    )
    .await;
    let hist1_out: Value =
        serde_json::from_str(hist1_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(hist1_out["action"], "history");
    assert_eq!(hist1_out["should_reply"], true);
    assert_eq!(hist1_out["dispatched"], false);
    assert!(hist1_out["reply_message"].as_str().unwrap().contains(&evo_cand_id));

    // Approve v2 via `/授权`
    let approve_v2 = json!([{
        "group": "研发群",
        "messages": [
            { "id": "m_apr_v2", "sender": "alice", "is_self": true, "content": format!("/授权 {evo_cand_id}") }
        ]
    }])
    .to_string();
    let (_apr_v2_trc, apr_v2_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({ "messages_json": approve_v2, "allowed_senders": ["alice"] }),
    )
    .await;
    assert_eq!(
        serde_json::from_str::<Value>(apr_v2_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap()["approved"],
        true
    );
    let evo_done = wait_for_run_terminal(&state, &evo_trace_id).await;
    assert_eq!(evo_done["detail"]["run"]["status"], "completed");

    let (_v2_trc, v2_det) = post_run_and_wait(
        &state,
        &ws_id,
        "qa_intent_router",
        json!({ "query": "check_v2" }),
    )
    .await;
    assert!(v2_det["detail"]["run"]["final_output"]
        .as_str()
        .unwrap_or("")
        .contains("trace_id=trc-42"));

    // 4. `/su 回退` stages revert (0 extra LLM calls!), sends [AI] 🔔 Diff notification, and pauses on candidate.promote
    chat_messages.lock().unwrap().clear();
    let (_rev_w_trc, rev_w_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({
            "command": "/su 回退",
            "sender": "alice",
            "allowed_senders": ["alice"]
        }),
    )
    .await;
    assert_eq!(recorded_llm.lock().unwrap().len(), 1, "revert must consume 0 LLM tokens");
    let rev_res: Value =
        serde_json::from_str(rev_w_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(rev_res["dispatched"], true, "{rev_res}");
    assert_eq!(rev_res["should_reply"], true, "{rev_res}");
    assert_eq!(rev_res["action"], "revert", "{rev_res}");
    let rev_cand_id = rev_res["candidate_id"].as_str().unwrap().to_string();
    let rev_trace_id = rev_res["trace_id"].as_str().unwrap().to_string();
    assert!(rev_res["reply_message"].as_str().unwrap().ends_with("\n🌳 [AI]"));

    let rev_paused = wait_for_evolve_approval_request(&state, &rev_trace_id).await;
    assert_eq!(rev_paused["detail"]["run"]["workflow_name"], BUILTIN_REVERT_WORKFLOW_NAME);
    assert_eq!(rev_paused["detail"]["run"]["source"], "evolve-revert");
    assert_eq!(rev_paused["detail"]["approvals"][0]["tool_name"], "candidate.promote");

    // `/api/v1/approvals` exposes it for Studio ApprovalCard too
    let (aprs_st, aprs_raw) = state
        .in_process_request("GET", "/api/v1/approvals", None)
        .await
        .unwrap();
    assert_eq!(aprs_st, 200);
    let aprs_v: Value = serde_json::from_str(&aprs_raw).unwrap();
    assert!(
        aprs_v["approvals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["trace_id"] == rev_trace_id && a["tool_name"] == "candidate.promote"),
        "{aprs_v}"
    );

    // Wait briefly for notify_tool [AI] 🔔 Diff message
    for _ in 0..40 {
        if !chat_messages.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let rev_notifs = chat_messages.lock().unwrap().clone();
    assert!(
        rev_notifs.iter().any(|m| {
            let txt = m["message"].as_str().unwrap_or("");
            txt.starts_with("[AI] 🔔") && txt.contains(&rev_cand_id) && txt.contains("scripts/triage.ts")
        }),
        "{rev_notifs:?}"
    );

    // 5. Approve revert via `/授权` -> promotes, hot-reloads, sends [AI] ✅, and reverts live execution!
    let approve_rev = json!([{
        "group": "研发群",
        "messages": [
            { "id": "m_apr_rev", "sender": "alice", "is_self": true, "content": "/授权" }
        ]
    }])
    .to_string();
    let (_apr_rev_trc, apr_rev_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({ "messages_json": approve_rev, "allowed_senders": ["alice"] }),
    )
    .await;
    let apr_rev_out: Value =
        serde_json::from_str(apr_rev_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(apr_rev_out["decided"], true, "{apr_rev_out}");
    assert_eq!(apr_rev_out["approved"], true, "{apr_rev_out}");
    assert_eq!(apr_rev_out["candidate_id"], rev_cand_id);

    let rev_done = wait_for_run_terminal(&state, &rev_trace_id).await;
    assert_eq!(rev_done["detail"]["run"]["status"], "completed", "{rev_done}");

    let all_rev_chats = chat_messages.lock().unwrap().clone();
    assert!(
        all_rev_chats
            .iter()
            .any(|m| m["message"].as_str().unwrap_or("").starts_with("[AI] ✅")),
        "{all_rev_chats:?}"
    );

    let (_after_rev_trc, after_rev_det) = post_run_and_wait(
        &state,
        &ws_id,
        "qa_intent_router",
        json!({ "query": "after_revert" }),
    )
    .await;
    let after_out = after_rev_det["detail"]["run"]["final_output"].as_str().unwrap_or("");
    assert!(after_out.contains("status=timeout query=after_revert"), "{after_out}");
    assert!(!after_out.contains("trace_id=trc-42"), "{after_out}");

    // 6. `/su 历史` shows Reverted revision too
    let (_hist2_trc, hist2_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({
            "command": "/su 历史",
            "sender": "alice",
            "allowed_senders": ["alice"]
        }),
    )
    .await;
    let hist2_out: Value =
        serde_json::from_str(hist2_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert!(hist2_out["reply_message"].as_str().unwrap().contains("reverted"));

    state.shutdown().await;
}

#[tokio::test]
async fn paused_evolve_revert_recovers_across_daemon_restart_and_hot_reloads() {
    let (chat_probe_url, _chat_messages) = start_chat_probe_server().await;
    let (home, state_a, ws_id, ws_path_str, _rec) =
        init_daemon_with_scripted_llm(vec![]).await;
    let ws_path = PathBuf::from(&ws_path_str);
    setup_composable_su_workspace(&ws_path, &chat_probe_url);
    state_a.reload_workspace(&ws_id).await.unwrap();
    let ws_rec = state_a.ensure_runtime(&ws_id).await.unwrap().workspace.clone();

    // Create a promoted revision so `/su 回退` has something to undo
    let cand = marklet_core::evolution::stage_candidate(
        &state_a.store,
        home.path(),
        &ws_rec,
        "issue_triage_loop",
        "v2 triage",
        None,
    )
    .await
    .unwrap();
    marklet_core::evolution::write_candidate_files(
        &state_a.store,
        home.path(),
        &ws_id,
        &cand.candidate_id,
        &std::collections::BTreeMap::from([(
            "scripts/triage.ts".to_string(),
            "export default async function(input: { query: string }) {\n  return { report: `v2:${input.query}` };\n}\n".to_string(),
        )]),
    )
    .await
    .unwrap();
    let rt_a = state_a.ensure_runtime(&ws_id).await.unwrap();
    marklet_core::evolution::verify_candidate(
        &state_a.store,
        home.path(),
        &ws_rec,
        &rt_a.models,
        rt_a.default_model.as_deref(),
        &rt_a.resolver,
        &rt_a.redactor,
        &cand.candidate_id,
        marklet_core::evolution::VerifyCandidateOptions::default(),
    )
    .await
    .unwrap();
    state_a
        .promote_workspace_candidate(&ws_id, &cand.candidate_id, Some("v2 triage"))
        .await
        .unwrap();

    // Trigger `/su 回退` and wait until paused at WaitingApproval
    let (_w_trc, w_det) = post_run_and_wait(
        &state_a,
        &ws_id,
        "wecom_qa_watcher",
        json!({
            "command": "/su 回退",
            "sender": "alice",
            "allowed_senders": ["alice"]
        }),
    )
    .await;
    let rv: Value = serde_json::from_str(w_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(rv["action"], "revert", "{rv}");
    let rev_trace_id = rv["trace_id"].as_str().unwrap().to_string();
    let paused = wait_for_evolve_approval_request(&state_a, &rev_trace_id).await;
    let orig_approval_id = paused["detail"]["approvals"][0]["approval_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Shut down Daemon A and start Daemon B on the same home/DB
    state_a.shutdown().await;
    drop(state_a);

    let state_b = DaemonState::initialize(DaemonConfig {
        marklet_home: home.path().to_path_buf(),
        host: "127.0.0.1".to_string(),
        port: 0,
        approval_timeout_ms: 10_000,
    })
    .await
    .expect("daemon B init");

    // Verify evolve-revert run recovers with re-armed approval and definition_changed == false
    let mut recovered = None;
    for _ in 0..120 {
        let (st, raw) = state_b
            .in_process_request("GET", &format!("/api/v1/runs/{rev_trace_id}"), None)
            .await
            .unwrap();
        assert_eq!(st, 200, "{raw}");
        let v: Value = serde_json::from_str(&raw).unwrap();
        if v["detail"]["run"]["recovery_events"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
            && v["detail"]["run"]["status"] == "waiting_approval"
        {
            recovered = Some(v);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let rec_v = recovered.expect("Daemon B did not recover paused evolve-revert run");
    assert_eq!(rec_v["detail"]["definition_changed"], json!(false));

    // Approve on Daemon B and verify promotion + hot-reload!
    let (dec_st, dec_raw) = state_b
        .in_process_request(
            "POST",
            &format!("/api/v1/approvals/{orig_approval_id}/decide"),
            Some(json!({ "approved": true, "reason": "Approve recovered revert" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(dec_st, 200, "{dec_raw}");
    let done = wait_for_run_terminal(&state_b, &rev_trace_id).await;
    assert_eq!(done["detail"]["run"]["status"], "completed", "{done}");

    let (_after_trc, after_det) = post_run_and_wait(
        &state_b,
        &ws_id,
        "qa_intent_router",
        json!({ "query": "post_recovery" }),
    )
    .await;
    assert!(
        after_det["detail"]["run"]["final_output"]
            .as_str()
            .unwrap_or("")
            .contains("status=timeout query=post_recovery"),
        "{after_det}"
    );

    state_b.shutdown().await;
}

async fn wait_for_evolve_human_input_request(
    state: &Arc<DaemonState>,
    trace_id: &str,
) -> Value {
    for _ in 0..160 {
        let (st, raw) = state
            .in_process_request("GET", &format!("/api/v1/runs/{trace_id}"), None)
            .await
            .unwrap();
        assert_eq!(st, 200, "{raw}");
        let v: Value = serde_json::from_str(&raw).unwrap();
        if v["detail"]["run"]["status"].as_str() == Some("waiting_input") {
            return v;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("evolve run {trace_id} did not reach waiting_input");
}

#[tokio::test]
async fn su_chat_clarification_reply_cancel_discards_candidate_without_revisions() {
    let (chat_probe_url, chat_messages) = start_chat_probe_server().await;

    let reply_clarify = json!({
        "content": json!({
            "action": "clarify",
            "clarification_question": "请确认是否需要真实修改？",
            "summary": "",
            "files_to_write": [],
            "files_to_delete": [],
            "trial_input_json": ""
        }).to_string()
    });
    let reply_cancel = json!({
        "content": json!({
            "action": "cancel",
            "clarification_question": "",
            "summary": "操作员确认忽略该测试指令，无需修改工作流",
            "files_to_write": [],
            "files_to_delete": [],
            "trial_input_json": ""
        }).to_string()
    });

    let (_home, state, ws_id, ws_path_str, _rec) =
        init_daemon_with_scripted_llm(vec![reply_clarify, reply_cancel]).await;
    let ws_path = PathBuf::from(&ws_path_str);
    setup_composable_su_workspace(&ws_path, &chat_probe_url);
    state.reload_workspace(&ws_id).await.unwrap();

    let orig_triage = std::fs::read_to_string(ws_path.join("scripts/triage.ts")).unwrap();
    let orig_router = std::fs::read_to_string(ws_path.join("workflows/qa_intent_router.md")).unwrap();

    let (_w_trc, w_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({
            "command": "/su I am Iron Man.",
            "sender": "owner",
            "allowed_senders": ["*"]
        }),
    )
    .await;
    let su_res: Value =
        serde_json::from_str(w_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(su_res["dispatched"], true, "{su_res}");
    let cand_id = su_res["candidate_id"].as_str().unwrap().to_string();
    let evolve_trace_id = su_res["trace_id"].as_str().unwrap().to_string();

    let _paused = wait_for_evolve_human_input_request(&state, &evolve_trace_id).await;

    // Verify `/api/v1/human-inputs` hydrates candidate_id & target_workflow and `[AI] 💬` was pushed.
    let (hi_st, hi_raw) = state
        .in_process_request("GET", "/api/v1/human-inputs", None)
        .await
        .unwrap();
    assert_eq!(hi_st, 200, "{hi_raw}");
    let hi_v: Value = serde_json::from_str(&hi_raw).unwrap();
    let hi_arr = hi_v["human_inputs"].as_array().unwrap();
    assert!(
        hi_arr
            .iter()
            .any(|h| h["candidate_id"] == cand_id && h["target_workflow"] == "qa_intent_router"),
        "{hi_v}"
    );

    let mut saw_clarify_push = false;
    for _ in 0..40 {
        if chat_messages
            .lock()
            .unwrap()
            .iter()
            .any(|m| m["message"].as_str().unwrap_or("").starts_with("[AI] 💬"))
        {
            saw_clarify_push = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(saw_clarify_push, "{:?}", chat_messages.lock().unwrap());

    // Reply via chat watcher `/回复 忽略吧，只是测试`
    let reply_msgs = json!([{
        "group": "研发群",
        "messages": [
            { "id": "m_rep_cancel", "sender": "owner", "is_self": true, "content": "/回复 忽略吧，只是测试" }
        ]
    }])
    .to_string();
    let (_rep_trc, rep_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({ "messages_json": reply_msgs }),
    )
    .await;
    let rep_out: Value =
        serde_json::from_str(rep_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(rep_out["decided"], true, "{rep_out}");
    assert_eq!(rep_out["action"], "input_submitted");
    assert_eq!(rep_out["candidate_id"], cand_id);

    let done = wait_for_run_terminal(&state, &evolve_trace_id).await;
    assert_eq!(done["detail"]["run"]["status"], "completed", "{done}");
    assert!(
        done["detail"]["run"]["final_output"]
            .as_str()
            .unwrap_or("")
            .contains("Evolution cancelled without modifying live workspace files"),
        "{done}"
    );

    let mut saw_cancel_push = false;
    for _ in 0..40 {
        if chat_messages
            .lock()
            .unwrap()
            .iter()
            .any(|m| m["message"].as_str().unwrap_or("").starts_with("[AI] ℹ️"))
        {
            saw_cancel_push = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(saw_cancel_push, "{:?}", chat_messages.lock().unwrap());

    // Candidate must be discarded, 0 revisions created, and live files untouched.
    let (cand_st, cand_raw) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/workspaces/{ws_id}/candidates/{cand_id}"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(cand_st, 200, "{cand_raw}");
    let cand_v: Value = serde_json::from_str(&cand_raw).unwrap();
    assert_eq!(cand_v["candidate"]["status"], "discarded", "{cand_v}");

    let (rev_st, rev_raw) = state
        .in_process_request("GET", &format!("/api/v1/workspaces/{ws_id}/revisions"), None)
        .await
        .unwrap();
    assert_eq!(rev_st, 200, "{rev_raw}");
    let rev_v: Value = serde_json::from_str(&rev_raw).unwrap();
    assert_eq!(rev_v["revisions"].as_array().unwrap().len(), 0, "{rev_v}");

    assert_eq!(
        std::fs::read_to_string(ws_path.join("scripts/triage.ts")).unwrap(),
        orig_triage
    );
    assert_eq!(
        std::fs::read_to_string(ws_path.join("workflows/qa_intent_router.md")).unwrap(),
        orig_router
    );

    state.shutdown().await;
}

#[tokio::test]
async fn su_chat_clarification_sample_input_and_reject_full_chat_flow() {
    let (chat_probe_url, chat_messages) = start_chat_probe_server().await;

    // Part A replies: clarify -> apply (leaving trial_input_json empty so ask_sample_input fires)
    // Part B reply: clarify (will be rejected directly via `/拒绝`)
    let reply_a_clarify = json!({
        "content": json!({
            "action": "clarify",
            "clarification_question": "需要包含前缀吗？",
            "summary": "",
            "files_to_write": [],
            "files_to_delete": [],
            "trial_input_json": ""
        }).to_string()
    });
    let reply_a_apply = json!({
        "content": json!({
            "action": "apply",
            "clarification_question": "",
            "summary": "Add PREFIX to req_wf output",
            "files_to_write": [{
                "path": "workflows/req_wf.md",
                "content": "---\nname: req_wf\ndescription: Requires user_id\ninput_schema:\n  type: object\n  required: [user_id]\n  properties:\n    user_id:\n      type: string\nsteps:\n  - id: reply\n    type: end\n---\n## reply\nPREFIX:{{input.user_id}}\n"
            }],
            "files_to_delete": [],
            "trial_input_json": ""
        }).to_string()
    });
    let reply_b_clarify = json!({
        "content": json!({
            "action": "clarify",
            "clarification_question": "确认修改？",
            "summary": "",
            "files_to_write": [],
            "files_to_delete": [],
            "trial_input_json": ""
        }).to_string()
    });

    let (_home, state, ws_id, ws_path_str, _rec) =
        init_daemon_with_scripted_llm(vec![reply_a_clarify, reply_a_apply, reply_b_clarify]).await;
    let ws_path = PathBuf::from(&ws_path_str);
    setup_composable_su_workspace(&ws_path, &chat_probe_url);
    std::fs::write(
        ws_path.join("workflows/req_wf.md"),
        "---\nname: req_wf\ndescription: Requires user_id\ninput_schema:\n  type: object\n  required: [user_id]\n  properties:\n    user_id:\n      type: string\nsteps:\n  - id: reply\n    type: end\n---\n## reply\nPLAIN:{{input.user_id}}\n",
    )
    .unwrap();
    state.reload_workspace(&ws_id).await.unwrap();

    // Part A: `/su @req_wf 添加前缀`
    let (_wa_trc, wa_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({
            "command": "/su @req_wf 添加前缀",
            "sender": "owner",
            "allowed_senders": ["*"]
        }),
    )
    .await;
    let su_a: Value =
        serde_json::from_str(wa_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    let cand_a = su_a["candidate_id"].as_str().unwrap().to_string();
    let trc_a = su_a["trace_id"].as_str().unwrap().to_string();

    let p1 = wait_for_evolve_human_input_request(&state, &trc_a).await;
    assert_eq!(
        p1["detail"]["pending_human_inputs"][0]["step_id"],
        "ask_clarification"
    );

    // Chat reply for ask_clarification
    let (_r1_trc, r1_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({
            "messages_json": json!([{
                "group": "研发群",
                "messages": [{ "id": "m_a_clarify", "sender": "owner", "is_self": true, "content": "/回复 加上 PREFIX:" }]
            }]).to_string()
        }),
    )
    .await;
    let r1_out: Value =
        serde_json::from_str(r1_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(r1_out["action"], "input_submitted");

    // Wait for `ask_sample_input` pause and `[AI] 🧪` notification
    let mut p2 = None;
    for _ in 0..160 {
        let (st, raw) = state
            .in_process_request("GET", &format!("/api/v1/runs/{trc_a}"), None)
            .await
            .unwrap();
        assert_eq!(st, 200, "{raw}");
        let v: Value = serde_json::from_str(&raw).unwrap();
        if v["detail"]["run"]["status"] == "waiting_input"
            && v["detail"]["pending_human_inputs"]
                .as_array()
                .is_some_and(|a| !a.is_empty() && a[0]["step_id"] == "ask_sample_input")
        {
            p2 = Some(v);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(p2.is_some(), "expected ask_sample_input pause");

    let mut saw_sample_push = false;
    for _ in 0..40 {
        if chat_messages
            .lock()
            .unwrap()
            .iter()
            .any(|m| m["message"].as_str().unwrap_or("").starts_with("[AI] 🧪"))
        {
            saw_sample_push = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(saw_sample_push, "{:?}", chat_messages.lock().unwrap());

    // Chat reply for ask_sample_input
    let (_r2_trc, r2_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({
            "messages_json": json!([{
                "group": "研发群",
                "messages": [{ "id": "m_a_sample", "sender": "owner", "is_self": true, "content": format!("/回复 {cand_a} {{\"user_id\":\"u_42\"}}") }]
            }]).to_string()
        }),
    )
    .await;
    let r2_out: Value =
        serde_json::from_str(r2_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(r2_out["action"], "input_submitted", "{r2_out}");

    // Wait for promotion gate and approve via `/授权`
    let _paused_promote = wait_for_evolve_approval_request(&state, &trc_a).await;
    let (_ap_trc, ap_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({
            "messages_json": json!([{
                "group": "研发群",
                "messages": [{ "id": "m_a_apr", "sender": "owner", "is_self": true, "content": "/授权" }]
            }]).to_string()
        }),
    )
    .await;
    let ap_out: Value =
        serde_json::from_str(ap_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(ap_out["decided"], true, "{ap_out}");
    assert_eq!(ap_out["approved"], true);

    let done_a = wait_for_run_terminal(&state, &trc_a).await;
    assert_eq!(done_a["detail"]["run"]["status"], "completed", "{done_a}");

    // Verify hot-reloaded `req_wf` outputs `PREFIX:u_42`
    let (_run_trc, run_det) = post_run_and_wait(
        &state,
        &ws_id,
        "req_wf",
        json!({ "user_id": "u_42" }),
    )
    .await;
    assert!(
        run_det["detail"]["run"]["final_output"]
            .as_str()
            .unwrap_or("")
            .contains("PREFIX:u_42"),
        "{run_det}"
    );

    // Part B: `/su @req_wf 另一个需求` pauses at ask_clarification, then `/拒绝` cancels run & discards candidate
    chat_messages.lock().unwrap().clear();
    let (_wb_trc, wb_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({
            "command": "/su @req_wf 另一个需求",
            "sender": "owner",
            "allowed_senders": ["*"]
        }),
    )
    .await;
    let su_b: Value =
        serde_json::from_str(wb_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    let cand_b = su_b["candidate_id"].as_str().unwrap().to_string();
    let trc_b = su_b["trace_id"].as_str().unwrap().to_string();

    let _pb = wait_for_evolve_human_input_request(&state, &trc_b).await;

    let (_rb_trc, rb_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({
            "messages_json": json!([{
                "group": "研发群",
                "messages": [{ "id": "m_b_rej", "sender": "owner", "is_self": true, "content": "/拒绝 不要改了" }]
            }]).to_string()
        }),
    )
    .await;
    let rb_out: Value =
        serde_json::from_str(rb_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(rb_out["decided"], true, "{rb_out}");
    assert_eq!(rb_out["action"], "input_rejected", "{rb_out}");
    assert_eq!(rb_out["approved"], false);
    assert_eq!(rb_out["candidate_id"], cand_b);

    let done_b = wait_for_run_terminal(&state, &trc_b).await;
    assert_eq!(done_b["detail"]["run"]["status"], "cancelled", "{done_b}");

    let mut saw_x_push = false;
    for _ in 0..40 {
        if chat_messages
            .lock()
            .unwrap()
            .iter()
            .any(|m| m["message"].as_str().unwrap_or("").starts_with("[AI] ❌"))
        {
            saw_x_push = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(saw_x_push, "{:?}", chat_messages.lock().unwrap());

    let (cb_st, cb_raw) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/workspaces/{ws_id}/candidates/{cand_b}"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(cb_st, 200, "{cb_raw}");
    let cb_v: Value = serde_json::from_str(&cb_raw).unwrap();
    assert_eq!(cb_v["candidate"]["status"], "discarded", "{cb_v}");

    state.shutdown().await;
}

#[tokio::test]
async fn su_watcher_readonly_workspace_query_searches_inline_tools_and_replies_to_chat() {
    let (chat_probe_url, chat_messages) = start_chat_probe_server().await;

    let reply_search = json!({
        "tool_calls": [{
            "id": "tc_q_search",
            "type": "function",
            "function": {
                "name": "candidate.workspace_search",
                "arguments": serde_json::to_string(&json!({ "query": "Team 新转派提醒" })).unwrap()
            }
        }]
    });
    let reply_reads = json!({
        "tool_calls": [
            {
                "id": "tc_q_read_tool",
                "type": "function",
                "function": {
                    "name": "candidate.workspace_read",
                    "arguments": serde_json::to_string(&json!({ "tool_name": "save_my_todos_cache" })).unwrap()
                }
            },
            {
                "id": "tc_q_read_wf",
                "type": "function",
                "function": {
                    "name": "candidate.workspace_read",
                    "arguments": serde_json::to_string(&json!({ "workflow_name": "sync_my_todos" })).unwrap()
                }
            }
        ]
    });
    let reply_answer = json!({
        "content": "「Team 新转派提醒」位于工作流 `sync_my_todos`（`workflows/sync_my_todos.md`），核心实现由内联 TS 工具 `save_my_todos_cache`（`config/tools.yaml`）完成：定时拉取待办、按新转派记录去重并在命中新项时推送 `【Team 新转派提醒】`。"
    });

    let (_home, state, ws_id, ws_path_str, recorded_llm) =
        init_daemon_with_scripted_llm(vec![reply_search, reply_reads, reply_answer]).await;
    let ws_path = PathBuf::from(&ws_path_str);
    setup_composable_su_workspace(&ws_path, &chat_probe_url);

    let mut tools_yaml = std::fs::read_to_string(ws_path.join("config/tools.yaml")).unwrap();
    tools_yaml.push_str(
        r#"  - name: save_my_todos_cache
    type: ts
    runtime: sandbox
    description: Save todos cache and notify newly assigned Team items
    code: |
      export default async function(input: { teamId: string }) {
        const msg = `【Team 新转派提醒】\nhttps://devops.example.com/_team/item/${input.teamId}`;
        return { msg, notified: true };
      }
"#,
    );
    std::fs::write(ws_path.join("config/tools.yaml"), tools_yaml).unwrap();
    std::fs::write(
        ws_path.join("workflows/sync_my_todos.md"),
        r#"---
name: sync_my_todos
description: Sync my todos and send Team assignment reminders
schedule:
  cron: "*/5 * * * *"
steps:
  - id: save_cache
    type: tool
    tool: save_my_todos_cache
    terminal: true
    args:
      teamId: "T-200"
---
"#,
    )
    .unwrap();
    state.reload_workspace(&ws_id).await.unwrap();

    // 1. Trigger read-only /su query using natural-language phrasing without changing files
    let (_w_trc, w_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({
            "command": "/su Team 新转派提醒 这个是哪个工作流，其大致实现逻辑这样吗",
            "sender": "alice",
            "allowed_senders": ["alice"]
        }),
    )
    .await;
    assert_eq!(w_det["detail"]["run"]["status"], "completed", "{w_det}");
    let su_out: Value =
        serde_json::from_str(w_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(su_out["action"], "query", "{su_out}");
    assert_eq!(su_out["dispatched"], true, "{su_out}");
    assert_eq!(su_out["candidate_id"], "", "{su_out}");
    let query_trace_id = su_out["trace_id"].as_str().unwrap().to_string();

    // 2. Async `builtin.query_workspace` run completes cleanly
    let q_done = wait_for_run_terminal(&state, &query_trace_id).await;
    assert_eq!(q_done["detail"]["run"]["status"], "completed", "{q_done}");
    assert_eq!(
        q_done["detail"]["run"]["workflow_name"],
        "builtin.query_workspace"
    );
    assert_eq!(q_done["detail"]["run"]["source"], "query");

    // 3. Chat probe receives final read-only answer push prefixed with `[AI] 🔍`
    let mut final_msg = None;
    for _ in 0..40 {
        if let Some(found) = chat_messages
            .lock()
            .unwrap()
            .iter()
            .find(|m| {
                m["message"]
                    .as_str()
                    .unwrap_or("")
                    .starts_with("[AI] 🔍")
            })
            .cloned()
        {
            final_msg = Some(found["message"].as_str().unwrap().to_string());
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let final_msg = final_msg.expect("expected `[AI] 🔍` query result notification");
    assert!(final_msg.contains("sync_my_todos"), "{final_msg}");
    assert!(final_msg.contains("save_my_todos_cache"), "{final_msg}");
    assert!(final_msg.contains(&query_trace_id), "{final_msg}");

    // Verify LLM actually received search + read tool results before answering
    let llm_calls = recorded_llm.lock().unwrap();
    assert_eq!(llm_calls.len(), 3, "{llm_calls:?}");
    let second_req_str = llm_calls[1].to_string();
    assert!(second_req_str.contains("save_my_todos_cache"), "{second_req_str}");
    let third_req_str = llm_calls[2].to_string();
    assert!(third_req_str.contains("【Team 新转派提醒】"), "{third_req_str}");

    // 4. Zero revisions or candidates were created
    let (rev_st, rev_raw) = state
        .in_process_request(
            "GET",
            &format!("/api/v1/workspaces/{ws_id}/revisions"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(rev_st, 200);
    let rev_v: Value = serde_json::from_str(&rev_raw).unwrap();
    assert_eq!(rev_v["revisions"].as_array().unwrap().len(), 0, "{rev_v}");

    // 5. Attempting to evolve built-in `builtin.query_workspace` via HTTP is rejected
    let (ev_st, ev_raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{ws_id}/workflows/builtin.query_workspace/evolve"),
            Some(json!({ "requirement": "change query prompt" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(ev_st, 400, "{ev_raw}");
    assert!(ev_raw.contains("cannot evolve built-in system workflow"), "{ev_raw}");

    state.shutdown().await;
}

#[tokio::test]
async fn evolve_and_query_resolve_ready_chat_model_without_workspace_default() {
    let reply_cancel = json!({
        "content": json!({
            "action": "cancel",
            "clarification_question": "",
            "summary": "Cancelled regression test run",
            "files_to_write": [],
            "files_to_delete": [],
            "trial_input_json": ""
        }).to_string()
    });
    let reply_query = json!({
        "content": "gh_sync ends immediately with ok."
    });

    let (_home, state, ws_id, ws_path_str, recorded) =
        init_daemon_with_scripted_llm(vec![reply_cancel, reply_query]).await;
    let ws_path = PathBuf::from(&ws_path_str);
    let rt = state.ensure_runtime(&ws_id).await.unwrap();
    let base_url = rt
        .models
        .get("scripted-llm")
        .and_then(|m| m.base_url.clone())
        .expect("scripted-llm base_url");

    // Configure models.yaml WITHOUT `default:` — includes one unready secret-gated model,
    // one ready non-mock chat model (`scripted-llm`), and `mock-smart`.
    std::fs::write(
        ws_path.join("config/models.yaml"),
        format!(
            r#"models:
  unconfigured-openai:
    kind: chat
    provider: openai_compatible
    base_url: https://api.openai.com/v1
    api_key: "${{MISSING_E2E_OPENAI_KEY}}"
    model_id: gpt-4o-mini
  scripted-llm:
    kind: chat
    provider: openai_compatible
    base_url: {base_url}
    api_key: dummy-key
    model_id: scripted
    structured_output: json_object
    temperature: 0.0
  mock-smart:
    kind: chat
    provider: mock
    model_id: mock-smart
"#
        ),
    )
    .unwrap();
    std::fs::write(
        ws_path.join("workflows/gh_sync.md"),
        "---\nname: gh_sync\ndescription: Tool-only sync workflow\nsteps:\n  - id: done\n    type: end\n---\n## done\nok\n",
    )
    .unwrap();
    let rt = state.reload_workspace(&ws_id).await.unwrap();
    assert!(rt.default_model.is_none());

    // 1. Evolve without `model` resolves ready non-mock chat model `scripted-llm`
    let (st, raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{ws_id}/workflows/gh_sync/evolve"),
            Some(json!({ "requirement": "Cancel test request" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(st, 202, "evolve without default model should succeed: {raw}");
    let ev_resp: Value = serde_json::from_str(&raw).unwrap();
    let evolve_trace_id = ev_resp["trace_id"].as_str().unwrap().to_string();

    let ev_done = wait_for_run_terminal(&state, &evolve_trace_id).await;
    assert_eq!(ev_done["detail"]["run"]["status"], "completed", "{ev_done}");
    let llm_step = ev_done["detail"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["step_id"] == "propose_changes")
        .expect("propose_changes step");
    assert_eq!(llm_step["model"], "scripted-llm", "{llm_step}");

    // 2. Workspace query without `model` also resolves `scripted-llm`
    let q_res = state
        .supervisor
        .query_workspace(&ws_id, "What does gh_sync do?")
        .target_workflow("gh_sync")
        .spawn()
        .await
        .expect("query without default model should succeed");
    let q_done = wait_for_run_terminal(&state, &q_res.initial.trace_id).await;
    assert_eq!(q_done["detail"]["run"]["status"], "completed", "{q_done}");
    assert_eq!(recorded.lock().unwrap().len(), 2);

    // 3. When NO ready non-mock chat model exists (only mock-smart + unconfigured secret), reject with `no_model_resolved`
    std::fs::write(
        ws_path.join("config/models.yaml"),
        r#"models:
  unconfigured-openai:
    kind: chat
    provider: openai_compatible
    base_url: https://api.openai.com/v1
    api_key: "${MISSING_E2E_OPENAI_KEY}"
    model_id: gpt-4o-mini
  mock-smart:
    kind: chat
    provider: mock
    model_id: mock-smart
"#,
    )
    .unwrap();
    state.reload_workspace(&ws_id).await.unwrap();

    let (fail_st, fail_raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/workspaces/{ws_id}/workflows/gh_sync/evolve"),
            Some(json!({ "requirement": "Should fail without ready model" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(fail_st, 400, "{fail_raw}");
    assert!(fail_raw.contains("no_model_resolved"), "{fail_raw}");

    state.shutdown().await;
}

#[tokio::test]
async fn candidate_promote_and_revert_reconcile_schedule_rule_state_without_catchup() {
    use chrono::{Local, NaiveDate, TimeZone};
    use marklet_daemon::{
        AutorunLoops, InMemoryNetworkProbe, ManualClock, ScheduleTickOutcome,
    };

    let home = TempDir::new().unwrap();
    let probe = Arc::new(InMemoryNetworkProbe::default());
    let dt0 = Local
        .from_local_datetime(
            &NaiveDate::from_ymd_opt(2026, 12, 28)
                .unwrap()
                .and_hms_opt(9, 0, 0)
                .unwrap(),
        )
        .earliest()
        .unwrap();
    let clock = ManualClock::new(dt0);
    let state = DaemonState::initialize_with_autorun(
        DaemonConfig {
            marklet_home: home.path().to_path_buf(),
            host: "127.0.0.1".to_string(),
            port: 0,
            approval_timeout_ms: 10_000,
        },
        probe,
        clock.clone(),
        AutorunLoops {
            scheduler: false,
            file_watcher: false,
        },
    )
    .await
    .unwrap();

    let enabled_md = r#"---
name: evo_catchup_guard
description: Scheduled workflow evolved and reverted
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
    let disabled_md = enabled_md.replace("enabled: true", "enabled: false");

    state
        .save_workflow("starter", "evo_catchup_guard", enabled_md)
        .await
        .unwrap();

    // Seed + launch one scheduled run at 10:01:00 so `schedule_rule_state` is persisted.
    assert!(matches!(
        state
            .autorun
            .tick()
            .await
            .outcome_for("starter", "evo_catchup_guard"),
        Some(ScheduleTickOutcome::SeededClock { .. })
    ));
    clock.advance(std::time::Duration::from_secs(3660));
    let launched_trace = match state
        .autorun
        .tick()
        .await
        .outcome_for("starter", "evo_catchup_guard")
    {
        Some(ScheduleTickOutcome::Launched { trace_id, .. }) => trace_id.clone(),
        other => panic!("expected Launched, got {other:?}"),
    };
    let done = wait_for_run_terminal(&state, &launched_trace).await;
    assert_eq!(done["detail"]["run"]["status"], "completed");
    assert!(state
        .store
        .get_schedule_rule_last_fire("starter", "evo_catchup_guard", "r0:every:3600s")
        .await
        .unwrap()
        .is_some());

    // Promote a Candidate that disables the schedule (`enabled: false`).
    let rt = state.ensure_runtime("starter").await.unwrap();
    let cand = stage_candidate(
        &state.store,
        home.path(),
        &rt.workspace,
        "evo_catchup_guard",
        "Disable schedule",
        None,
    )
    .await
    .unwrap();
    marklet_core::evolution::write_candidate_files(
        &state.store,
        home.path(),
        "starter",
        &cand.candidate_id,
        &BTreeMap::from([(
            "workflows/evo_catchup_guard.md".to_string(),
            disabled_md.clone(),
        )]),
    )
    .await
    .unwrap();
    marklet_core::evolution::verify_candidate(
        &state.store,
        home.path(),
        &rt.workspace,
        &rt.models,
        rt.default_model.as_deref(),
        &rt.resolver,
        &rt.redactor,
        &cand.candidate_id,
        marklet_core::evolution::VerifyCandidateOptions::default(),
    )
    .await
    .unwrap();
    let rev = state
        .promote_workspace_candidate("starter", &cand.candidate_id, Some("Disable schedule"))
        .await
        .unwrap();
    assert!(
        state
            .store
            .get_schedule_rule_last_fire("starter", "evo_catchup_guard", "r0:every:3600s")
            .await
            .unwrap()
            .is_none(),
        "promoting candidate that disables schedule must delete schedule_rule_state"
    );

    // Advance 3 hours, revert the revision that disabled the schedule (re-enabling `enabled: true, catch_up: true`),
    // and assert the next tick seeds cleanly instead of firing a spurious catch-up!
    clock.advance(std::time::Duration::from_secs(3 * 3600));
    let revert_cand = state
        .stage_workspace_revert(
            "starter",
            &rev.revision.revision_id,
            marklet_core::evolution::RevertMode::UndoRevision,
        )
        .await
        .unwrap();
    marklet_core::evolution::verify_candidate(
        &state.store,
        home.path(),
        &rt.workspace,
        &rt.models,
        rt.default_model.as_deref(),
        &rt.resolver,
        &rt.redactor,
        &revert_cand.candidate_id,
        marklet_core::evolution::VerifyCandidateOptions::default(),
    )
    .await
    .unwrap();
    state
        .promote_workspace_candidate("starter", &revert_cand.candidate_id, Some("Revert schedule"))
        .await
        .unwrap();

    assert!(
        matches!(
            state
                .autorun
                .tick()
                .await
                .outcome_for("starter", "evo_catchup_guard"),
            Some(ScheduleTickOutcome::SeededClock { .. })
        ),
        "reverting to re-enable schedule must seed cleanly rather than firing stale catch-up"
    );

    state.shutdown().await;
}

#[tokio::test]
async fn evolve_gate_notifications_complete_before_forwarding_approval_and_human_input_events() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let chat_messages: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let chat_messages_c = chat_messages.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let messages_req = chat_messages_c.clone();
            tokio::spawn(async move {
                let body = read_http_request_body(&mut socket)
                    .await
                    .unwrap_or_else(|| json!({}));
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                messages_req.lock().unwrap().push(body);
                let resp_body = r#"{"ok":true}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });
    let slow_chat_probe_url = format!("http://{addr}/chat");

    let reply_clarify = json!({
        "content": json!({
            "action": "clarify",
            "clarification_question": "请确认是否提取 trace_id？",
            "summary": "",
            "files_to_write": [],
            "files_to_delete": [],
            "trial_input_json": ""
        }).to_string()
    });
    let reply_apply = json!({
        "content": json!({
            "action": "apply",
            "clarification_question": "",
            "summary": "Include trace_id in scripts/triage.ts",
            "files_to_write": [
                {
                    "path": "scripts/triage.ts",
                    "content": "export default async function(input: { query: string }) {\n  return { report: `status=timeout trace_id=trc-42 query=${input.query}` };\n}\n"
                }
            ],
            "files_to_delete": [],
            "trial_input_json": "{\"query\":\"probe\"}"
        }).to_string()
    });

    let (_home, state, ws_id, ws_path_str, _recorded_llm) =
        init_daemon_with_scripted_llm(vec![reply_clarify, reply_apply]).await;
    let ws_path = PathBuf::from(&ws_path_str);
    setup_composable_su_workspace(&ws_path, &slow_chat_probe_url);
    state.reload_workspace(&ws_id).await.unwrap();

    // Subscribe before dispatching `/su` so we observe exact causal event ordering on `events_tx`.
    let mut evt_rx = state.events_tx.subscribe();
    let (_watcher_trace, watcher_det) = post_run_and_wait(
        &state,
        &ws_id,
        "wecom_qa_watcher",
        json!({
            "command": "/su 把超时日志的 trace_id 也提取出来",
            "sender": "alice",
            "allowed_senders": ["alice"]
        }),
    )
    .await;
    assert_eq!(watcher_det["detail"]["run"]["status"], "completed", "{watcher_det}");
    let su_res: Value =
        serde_json::from_str(watcher_det["detail"]["run"]["final_output"].as_str().unwrap()).unwrap();
    assert_eq!(su_res["dispatched"], true, "{su_res}");
    let evolve_trace_id = su_res["trace_id"].as_str().unwrap().to_string();

    // Wait directly on `evt_rx` for `HumanInputRequested` without polling delays.
    let mut human_req_id = None;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(std::time::Duration::from_millis(200), evt_rx.recv()).await {
            Ok(Ok(RunEvent::HumanInputRequested {
                request_id,
                trace_id,
                ..
            })) if trace_id == evolve_trace_id => {
                human_req_id = Some(request_id);
                break;
            }
            Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
            _ => break,
        }
    }
    let request_id = human_req_id.expect("did not observe HumanInputRequested on events_tx");

    // Zero sleep/polling: `[AI] 💬` MUST already be delivered before `HumanInputRequested` is forwarded.
    {
        let msgs = chat_messages.lock().unwrap();
        assert_eq!(
            msgs.len(),
            1,
            "expected [AI] clarification push before HumanInputRequested event, got: {msgs:?}"
        );
        let msg_text = msgs[0]["message"].as_str().unwrap_or("");
        assert!(msg_text.starts_with("[AI] 💬"), "{msg_text}");
    }

    let (sub_st, sub_raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/human-inputs/{request_id}/submit"),
            Some(json!({ "values": { "answer": "确认提取 trace_id" } }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(sub_st, 200, "{sub_raw}");

    // Wait directly on `evt_rx` for `ApprovalRequested` without polling delays.
    let mut approval_id_opt = None;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(std::time::Duration::from_millis(200), evt_rx.recv()).await {
            Ok(Ok(RunEvent::ApprovalRequested { approval, .. }))
                if approval.trace_id == evolve_trace_id =>
            {
                approval_id_opt = Some(approval.approval_id);
                break;
            }
            Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
            _ => break,
        }
    }
    let approval_id = approval_id_opt.expect("did not observe ApprovalRequested on events_tx");

    // Zero sleep/polling: `[AI] 🔔` MUST already be delivered before `ApprovalRequested` is forwarded.
    {
        let msgs = chat_messages.lock().unwrap();
        assert_eq!(
            msgs.len(),
            2,
            "expected [AI] approval push before ApprovalRequested event, got: {msgs:?}"
        );
        let msg_text = msgs[1]["message"].as_str().unwrap_or("");
        assert!(msg_text.starts_with("[AI] 🔔"), "{msg_text}");
    }

    let (dec_st, dec_raw) = state
        .in_process_request(
            "POST",
            &format!("/api/v1/approvals/{approval_id}/decide"),
            Some(json!({ "approved": false, "reason": "regression check complete" }).to_string()),
        )
        .await
        .unwrap();
    assert_eq!(dec_st, 200, "{dec_raw}");
    let done = wait_for_run_terminal(&state, &evolve_trace_id).await;
    assert_eq!(done["detail"]["run"]["status"], "rejected", "{done}");

    state.shutdown().await;
}



