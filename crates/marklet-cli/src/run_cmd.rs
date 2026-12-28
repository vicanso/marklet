use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use futures::StreamExt;
use marklet_core::config::workflow::{infer_input_fields_with_workspace, InferredInputField};
use marklet_core::engine::approval::ApprovalDecision;
use marklet_core::engine::events::{RunEvent, RunStatus};
use marklet_core::engine::recovery::effective_lease_ttl_ms;
use marklet_core::engine::runner::DebugRerunSeed;
use marklet_core::llm::LiveLlmAdapter;
use marklet_core::store::starter::{default_marklet_home, ensure_starter_workspace};
use marklet_core::store::turso::TursoStore;
use marklet_core::supervisor::{
    resolve_workspace_workflow_from_dir, LeasePolicy, LocalSupervisorHost, RunSupervisor,
    SupervisorConfig,
};
use marklet_daemon::discover_healthy_daemon;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

#[allow(clippy::too_many_arguments)]
pub(super) async fn cmd_run(
    workflow: String,
    input_raw: String,
    session: Option<String>,
    workspace: Option<String>,
    conversation_key: Option<String>,
    from_run: Option<String>,
    from_step: Option<String>,
    clipboard: bool,
    clipboard_field: Option<String>,
    no_interactive: bool,
    json_output: bool,
) -> Result<(), String> {
    let rerun_seed = match (
        from_run.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        from_step.as_deref().map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (None, None) => None,
        (Some(from_trace_id), Some(from_step_id)) => Some(DebugRerunSeed {
            from_trace_id: from_trace_id.to_string(),
            from_step_id: from_step_id.to_string(),
        }),
        _ => {
            return Err("`--from-run` and `--from-step` must be specified together".to_string());
        }
    };
    let input_was_default = input_raw.trim() == "{}";
    let base_input: Value =
        serde_json::from_str(&input_raw).map_err(|e| format!("invalid --input JSON: {e}"))?;
    let clip_text = if clipboard {
        Some(read_system_clipboard_text()?)
    } else {
        None
    };
    let marklet_home = default_marklet_home();

    if let Some(daemon) = discover_healthy_daemon(&marklet_home).await {
        let client = reqwest::Client::new();
        let workspace_id =
            resolve_daemon_workspace(&client, &daemon.url, workspace.as_deref()).await?;
        let input = if let Some(ref text) = clip_text {
            let inferred_fields = fetch_daemon_workflow_inputs(
                &client,
                &daemon.url,
                &workspace_id,
                &workflow,
            )
            .await
            .unwrap_or_default();
            merge_clipboard_into_run_input(
                base_input,
                input_was_default,
                text,
                clipboard_field.as_deref(),
                &inferred_fields,
            )?
        } else {
            base_input
        };
        return run_via_daemon(
            &client,
            &daemon.url,
            &workspace_id,
            &workflow,
            input,
            session,
            conversation_key,
            rerun_seed,
            no_interactive,
            json_output,
        )
        .await;
    }

    run_offline_direct(
        &marklet_home,
        &workflow,
        base_input,
        input_was_default,
        clip_text,
        clipboard_field,
        session,
        workspace,
        conversation_key,
        rerun_seed,
        no_interactive,
        json_output,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_via_daemon(
    client: &reqwest::Client,
    base_url: &str,
    workspace_id: &str,
    workflow: &str,
    input: Value,
    session: Option<String>,
    conversation_key: Option<String>,
    rerun_seed: Option<DebugRerunSeed>,
    no_interactive: bool,
    json_output: bool,
) -> Result<(), String> {

    let mut payload = json!({
        "workspace_id": workspace_id,
        "workflow_name": workflow,
        "input": input,
        "session_id": session,
        "source": "cli"
    });
    if let Some(key) = conversation_key {
        payload["conversation"] = json!({ "key": key });
    }
    if let Some(seed) = rerun_seed {
        payload["from_trace_id"] = Value::String(seed.from_trace_id);
        payload["from_step_id"] = Value::String(seed.from_step_id);
    }

    let resp = client
        .post(format!("{base_url}/api/v1/runs?stream=true"))
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("failed to contact daemon: {e}"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        return Err(format!("daemon returned HTTP {status}: {text}"));
    }

    let mut stream = resp.bytes_stream();
    let mut buffer = String::new();
    let mut final_run: Option<Value> = None;
    let mut printed_stream_header = false;
    let mut printed_run_header = false;

    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|e| e.to_string())?;
        buffer.push_str(&String::from_utf8_lossy(&chunk));

        while let Some(nl_idx) = buffer.find('\n') {
            let line = buffer[..nl_idx].trim_end_matches('\r').to_string();
            buffer.drain(..=nl_idx);
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let trimmed = data.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(evt) = serde_json::from_str::<RunEvent>(trimmed) else {
                continue;
            };
            match evt {
                RunEvent::RunStarted { run } => {
                    if !json_output && !printed_run_header {
                        printed_run_header = true;
                        eprintln!(
                            "[marklet] trace={} workflow={} status={}",
                            run.trace_id,
                            run.workflow_name,
                            run.status.as_str()
                        );
                    }
                }
                RunEvent::StepStarted {
                    step_id, step_type, ..
                } => {
                    if !json_output {
                        printed_stream_header = false;
                        eprintln!("-> step `{step_id}` ({step_type})");
                    }
                }
                RunEvent::StepStreamDelta { delta, .. } => {
                    if !json_output {
                        if !printed_stream_header {
                            printed_stream_header = true;
                        }
                        print!("{delta}");
                        let _ = io::stdout().flush();
                    }
                }
                RunEvent::StepFinished { step, .. } => {
                    if !json_output {
                        if printed_stream_header {
                            println!();
                        }
                        eprintln!(
                            "   done `{}` status={} latency={}ms tokens={}",
                            step.step_id,
                            step.status.as_str(),
                            step.latency_ms,
                            step.token_usage.total_tokens
                        );
                    }
                }
                RunEvent::ApprovalRequested { approval, .. } => {
                    if !json_output {
                        eprintln!(
                            "\n[APPROVAL REQUIRED] id={} tool=`{}` args={}",
                            approval.approval_id, approval.tool_name, approval.arguments
                        );
                        eprintln!(
                            "Approve in Marklet Desktop App or run: marklet approve {}",
                            approval.approval_id
                        );
                    }
                    if !no_interactive {
                        let client_c = client.clone();
                        let base_c = base_url.to_string();
                        let aid = approval.approval_id.clone();
                        tokio::spawn(async move {
                            let answer = tokio::task::spawn_blocking(prompt_terminal_approval)
                                .await
                                .ok()
                                .flatten();
                            if let Some((approved, reason)) = answer {
                                let _ = client_c
                                    .post(format!("{base_c}/api/v1/approvals/{aid}/decide"))
                                    .json(&json!({
                                        "approved": approved,
                                        "reason": reason,
                                        "decided_by": "cli-user"
                                    }))
                                    .send()
                                    .await;
                            }
                        });
                    }
                }
                RunEvent::ApprovalResolved { approval } => {
                    if !json_output {
                        eprintln!(
                            "[APPROVAL RESOLVED] id={} status={} by={}",
                            approval.approval_id,
                            approval.status.as_str(),
                            approval.decided_by.as_deref().unwrap_or("-")
                        );
                    }
                }
                RunEvent::RunFinished { run, .. } => {
                    final_run = Some(serde_json::to_value(&run).unwrap_or(Value::Null));
                    break;
                }
                _ => {}
            }
        }
        if final_run.is_some() {
            break;
        }
    }

    if let Some(run_val) = final_run {
        if json_output {
            println!(
                "{}",
                serde_json::to_string_pretty(&run_val).map_err(|e| e.to_string())?
            );
        }
        let st = run_val["status"].as_str().unwrap_or("failed");
        if st == "failed" || st == "rejected" {
            return Err(format!(
                "workflow finished with status `{st}`: {}",
                run_val["error"].as_str().unwrap_or("")
            ));
        }
    }
    Ok(())
}

async fn resolve_daemon_workspace(
    client: &reqwest::Client,
    base_url: &str,
    workspace_arg: Option<&str>,
) -> Result<String, String> {
    let resp: Value = client
        .get(format!("{base_url}/api/v1/workspaces"))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let list = resp["workspaces"].as_array().cloned().unwrap_or_default();

    if let Some(arg) = workspace_arg {
        if let Some(found) = list
            .iter()
            .find(|w| w["id"] == arg || w["name"] == arg || w["path"] == arg)
        {
            return Ok(found["id"].as_str().unwrap_or("starter").to_string());
        }
        let path = Path::new(arg);
        if path.exists() {
            let reg: Value = client
                .post(format!("{base_url}/api/v1/workspaces"))
                .json(&json!({ "path": arg, "seed_if_empty": false }))
                .send()
                .await
                .map_err(|e| e.to_string())?
                .json()
                .await
                .map_err(|e| e.to_string())?;
            if let Some(id) = reg["workspace"]["id"].as_str() {
                return Ok(id.to_string());
            }
        }
        return Err(format!("workspace `{arg}` not found"));
    }

    if let Ok(cwd) = std::env::current_dir() {
        let cwd_str = cwd.to_string_lossy();
        if let Some(found) = list.iter().find(|w| w["path"] == cwd_str.as_ref()) {
            if let Some(id) = found["id"].as_str() {
                return Ok(id.to_string());
            }
        }
        if cwd.join("workflows").exists() && cwd.join("config").exists() {
            let reg: Value = client
                .post(format!("{base_url}/api/v1/workspaces"))
                .json(&json!({ "path": cwd_str.as_ref(), "seed_if_empty": false }))
                .send()
                .await
                .map_err(|e| e.to_string())?
                .json()
                .await
                .map_err(|e| e.to_string())?;
            if let Some(id) = reg["workspace"]["id"].as_str() {
                return Ok(id.to_string());
            }
        }
    }

    Ok(list
        .first()
        .and_then(|w| w["id"].as_str())
        .unwrap_or("starter")
        .to_string())
}

#[allow(clippy::too_many_arguments)]
async fn run_offline_direct(
    marklet_home: &Path,
    workflow_name: &str,
    base_input: Value,
    input_was_default: bool,
    clip_text: Option<String>,
    clipboard_field: Option<String>,
    session: Option<String>,
    workspace: Option<String>,
    conversation_key: Option<String>,
    rerun_seed: Option<DebugRerunSeed>,
    no_interactive: bool,
    json_output: bool,
) -> Result<(), String> {
    std::fs::create_dir_all(marklet_home).map_err(|e| e.to_string())?;
    let store = Arc::new(TursoStore::open(&marklet_home.join("state.db")).await?);
    let starter = ensure_starter_workspace(marklet_home, &store).await?;

    let ws = match workspace {
        Some(arg) => {
            if let Some(by_id) = store.get_workspace(&arg).await? {
                by_id
            } else {
                let p = PathBuf::from(&arg);
                if p.exists() {
                    let canon = p.canonicalize().unwrap_or(p).to_string_lossy().to_string();
                    if let Some(existing) = store.get_workspace_by_path(&canon).await? {
                        existing
                    } else {
                        let rec = marklet_core::store::turso::WorkspaceRecord {
                            id: format!("cli-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]),
                            name: Path::new(&canon)
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("workspace")
                                .to_string(),
                            path: canon,
                            created_at: Utc::now().to_rfc3339(),
                        };
                        store.upsert_workspace(&rec).await?;
                        rec
                    }
                } else {
                    return Err(format!("workspace `{arg}` not found"));
                }
            }
        }
        None => {
            let cwd = std::env::current_dir().unwrap_or_default();
            if cwd.join("workflows").exists() && cwd.join("config").exists() {
                let canon = cwd.canonicalize().unwrap_or(cwd).to_string_lossy().to_string();
                store
                    .get_workspace_by_path(&canon)
                    .await?
                    .unwrap_or(starter)
            } else {
                starter
            }
        }
    };

    let ws_dir = PathBuf::from(&ws.path);
    let mut input = if let Some(ref text) = clip_text {
        let wf = resolve_workspace_workflow_from_dir(&ws_dir, workflow_name)
            .map_err(|e| e.into_string())?;
        let inferred_fields = infer_input_fields_with_workspace(&wf, Some(&ws_dir));
        merge_clipboard_into_run_input(
            base_input,
            input_was_default,
            text,
            clipboard_field.as_deref(),
            &inferred_fields,
        )?
    } else {
        base_input
    };
    marklet_core::attachments::normalize_input_data_images(marklet_home, &mut input)?;
    let normalized_conv_key = conversation_key.map(|k| k.trim().to_string());

    let trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
    let session_id = session.unwrap_or_else(|| {
        format!("sess_{}", &uuid::Uuid::new_v4().simple().to_string()[..12])
    });
    let executor_id = format!(
        "cli-direct:{}:{}",
        std::process::id(),
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let lease_ttl_ms = effective_lease_ttl_ms();
    let host = Arc::new(LocalSupervisorHost::new(
        marklet_home.to_path_buf(),
        store.clone(),
        LeasePolicy::Ephemeral {
            executor_id,
            lease_ttl_ms,
        },
    ));
    let supervisor = RunSupervisor::new(
        SupervisorConfig::new(marklet_home.to_path_buf()),
        store,
        host,
        Arc::new(LiveLlmAdapter),
    );

    let mut events_rx = supervisor.subscribe_events();
    let broker_c = supervisor.approval_broker().clone();
    let trace_evt = trace_id.clone();

    let evt_task = tokio::spawn(async move {
        while let Ok(evt) = events_rx.recv().await {
            match evt {
                RunEvent::StepStreamDelta {
                    trace_id: tid,
                    delta,
                    ..
                } if tid == trace_evt && !json_output => {
                    print!("{delta}");
                    let _ = io::stdout().flush();
                }
                RunEvent::StepFinished {
                    trace_id: tid,
                    step,
                    ..
                } if tid == trace_evt && !json_output => {
                    if !step.output_text.is_empty() && step.step_type == "llm" {
                        println!();
                    }
                    eprintln!(
                        "   done `{}` status={} latency={}ms",
                        step.step_id,
                        step.status.as_str(),
                        step.latency_ms
                    );
                }
                RunEvent::ApprovalRequested { approval, .. }
                    if approval.trace_id == trace_evt =>
                {
                    if no_interactive {
                        let _ = broker_c
                            .decide(
                                &approval.approval_id,
                                ApprovalDecision {
                                    approved: false,
                                    reason: Some(
                                        "Offline --no-interactive cannot prompt for approval"
                                            .to_string(),
                                    ),
                                    decided_by: "cli:non-interactive".to_string(),
                                    edited_args: None,
                                },
                            )
                            .await;
                    } else {
                        eprintln!(
                            "\n[APPROVAL REQUIRED] tool=`{}` args={}",
                            approval.tool_name, approval.arguments
                        );
                        let b2 = broker_c.clone();
                        let aid = approval.approval_id.clone();
                        tokio::spawn(async move {
                            let answer = tokio::task::spawn_blocking(prompt_terminal_approval)
                                .await
                                .ok()
                                .flatten()
                                .unwrap_or((false, Some("No input".to_string())));
                            let _ = b2
                                .decide(
                                    &aid,
                                    ApprovalDecision {
                                        approved: answer.0,
                                        reason: answer.1,
                                        decided_by: "cli-user".to_string(),
                                        edited_args: None,
                                    },
                                )
                                .await;
                        });
                    }
                }
                RunEvent::HumanInputRequested {
                    request_id,
                    trace_id: tid,
                    step_id,
                    form_schema,
                    ..
                } if tid == trace_evt => {
                    eprintln!(
                        "\n[HUMAN INPUT REQUIRED] id={request_id} step=`{step_id}` schema={form_schema}"
                    );
                    eprintln!("Submit via daemon or run: marklet input {request_id} --json '{{...}}'");
                }
                _ => {}
            }
        }
    });

    let cancel_token = CancellationToken::new();
    let ctrl_c_sup = Arc::downgrade(&supervisor);
    let ctrl_c_token = cancel_token.clone();
    let ctrl_c_trace = trace_id.clone();
    let ctrl_c_task = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            ctrl_c_token.cancel();
            if let Some(sup) = ctrl_c_sup.upgrade() {
                let _ = sup.cancel_run(&ctrl_c_trace).await;
            }
        }
    });

    let run = supervisor
        .run(&ws.id, workflow_name)
        .trace_id(trace_id)
        .session_id(session_id)
        .input(input)
        .source("cli-direct")
        .maybe_conversation_key(normalized_conv_key)
        .maybe_rerun_seed(rerun_seed)
        .cancel_token(cancel_token)
        .await
        .map_err(|e| e.into_string());

    ctrl_c_task.abort();
    evt_task.abort();
    supervisor.shutdown().await;
    let run = run?;

    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&run).map_err(|e| e.to_string())?
        );
    }
    if matches!(
        run.status,
        RunStatus::Failed | RunStatus::Rejected | RunStatus::Cancelled
    ) {
        return Err(format!(
            "workflow finished with status `{}`: {}",
            run.status.as_str(),
            run.error.unwrap_or_default()
        ));
    }
    Ok(())
}

fn prompt_terminal_approval() -> Option<(bool, Option<String>)> {
    eprint!("Approve execution? [y/N]: ");
    let _ = io::stderr().flush();
    let mut line = String::new();
    let stdin = io::stdin();
    stdin.lock().read_line(&mut line).ok()?;
    let trimmed = line.trim().to_ascii_lowercase();
    if trimmed == "y" || trimmed == "yes" {
        Some((true, Some("Approved in CLI".to_string())))
    } else {
        Some((false, Some("Rejected in CLI".to_string())))
    }
}

async fn fetch_daemon_workflow_inputs(
    client: &reqwest::Client,
    base_url: &str,
    workspace_id: &str,
    workflow: &str,
) -> Result<Vec<InferredInputField>, String> {
    let resp = client
        .get(format!(
            "{base_url}/api/v1/workspaces/{workspace_id}/workflows/{workflow}"
        ))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let val: Value = resp.json().await.map_err(|e| e.to_string())?;
    let inputs_val = val
        .get("workflow")
        .and_then(|w| w.get("inputs"))
        .cloned()
        .unwrap_or(Value::Array(Vec::new()));
    serde_json::from_value(inputs_val).map_err(|e| e.to_string())
}

fn read_system_clipboard_text() -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("pbpaste")
            .output()
            .map_err(|e| format!("failed to run pbpaste: {e}"))?;
        if !out.status.success() {
            return Err("pbpaste failed to read clipboard".to_string());
        }
        return String::from_utf8(out.stdout)
            .map_err(|e| format!("clipboard text is not valid UTF-8: {e}"));
    }
    #[cfg(target_os = "windows")]
    {
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", "Get-Clipboard -Raw"])
            .output()
            .map_err(|e| format!("failed to read clipboard via PowerShell: {e}"))?;
        if !out.status.success() {
            return Err("PowerShell Get-Clipboard failed".to_string());
        }
        return String::from_utf8(out.stdout)
            .map_err(|e| format!("clipboard text is not valid UTF-8: {e}"));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        for (cmd, args) in [
            ("wl-paste", vec!["--no-newline"]),
            ("xclip", vec!["-selection", "clipboard", "-o"]),
            ("xsel", vec!["--clipboard", "--output"]),
        ] {
            if let Ok(out) = std::process::Command::new(cmd).args(&args).output() {
                if out.status.success() {
                    return String::from_utf8(out.stdout)
                        .map_err(|e| format!("clipboard text is not valid UTF-8: {e}"));
                }
            }
        }
        return Err(
            "failed to read clipboard: install wl-paste, xclip, or xsel".to_string(),
        );
    }
}

pub(crate) fn merge_clipboard_into_run_input(
    base_input: Value,
    input_was_default: bool,
    clip_text: &str,
    clipboard_field: Option<&str>,
    inferred_fields: &[InferredInputField],
) -> Result<Value, String> {
    let mut obj = match base_input {
        Value::Object(m) => m,
        _ => {
            return Err("`--input` must be a JSON object when combined with `--clipboard`".to_string());
        }
    };

    if let Some(field) = clipboard_field.map(str::trim).filter(|s| !s.is_empty()) {
        obj.insert(field.to_string(), Value::String(clip_text.to_string()));
        return Ok(Value::Object(obj));
    }

    let trimmed = clip_text.trim();
    if trimmed.is_empty() {
        return Err("system clipboard is empty".to_string());
    }

    if trimmed.starts_with('{')
        && let Ok(Value::Object(clip_obj)) = serde_json::from_str::<Value>(trimmed)
    {
        for (k, v) in clip_obj {
            if input_was_default || !obj.contains_key(&k) {
                obj.insert(k, v);
            }
        }
        return Ok(Value::Object(obj));
    }

    let candidates: Vec<&InferredInputField> = inferred_fields
        .iter()
        .filter(|f| f.field_type == "string" && !f.secret && f.enum_values.is_empty())
        .collect();
    let target = candidates
        .iter()
        .copied()
        .find(|f| f.required)
        .or_else(|| candidates.first().copied());
    let Some(field) = target else {
        return Err(
            "could not infer a target string input field for `--clipboard`; pass `--clipboard-field <name>` or put JSON on the clipboard"
                .to_string(),
        );
    };
    obj.insert(field.name.clone(), Value::String(clip_text.to_string()));
    Ok(Value::Object(obj))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn str_field(name: &str, required: bool) -> InferredInputField {
        InferredInputField {
            name: name.to_string(),
            title: name.to_string(),
            field_type: "string".to_string(),
            format: None,
            required,
            description: None,
            default_value: None,
            enum_values: Vec::new(),
            secret: false,
        }
    }

    #[test]
    fn clipboard_merge_supports_explicit_field_json_and_inferred_field() {
        let fields = vec![
            InferredInputField {
                name: "token".to_string(),
                title: "token".to_string(),
                field_type: "string".to_string(),
                format: None,
                required: true,
                description: None,
                default_value: None,
                enum_values: Vec::new(),
                secret: true,
            },
            str_field("note", false),
            str_field("question", true),
        ];

        // Plain text maps to first required non-secret string field ("question")
        let mapped = merge_clipboard_into_run_input(
            json!({}),
            true,
            "why is my order delayed?",
            None,
            &fields,
        )
        .unwrap();
        assert_eq!(mapped, json!({ "question": "why is my order delayed?" }));

        // Explicit --clipboard-field overrides inference
        let explicit = merge_clipboard_into_run_input(
            json!({ "question": "q" }),
            false,
            "extra note",
            Some("note"),
            &fields,
        )
        .unwrap();
        assert_eq!(explicit, json!({ "question": "q", "note": "extra note" }));

        // JSON object on clipboard merges missing keys while preserving explicit --input
        let merged = merge_clipboard_into_run_input(
            json!({ "question": "override" }),
            false,
            r#"{"question": "ignored", "note": "from json"}"#,
            None,
            &fields,
        )
        .unwrap();
        assert_eq!(merged, json!({ "question": "override", "note": "from json" }));
    }
}
