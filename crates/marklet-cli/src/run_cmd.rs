use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::{Duration as ChronoDuration, Utc};
use futures::StreamExt;
use marklet_core::config::models::{load_default_model_for_workspace, load_models_for_workspace};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::tools::load_tools_for_workspace;
use marklet_core::config::workflow::{
    infer_input_fields_with_workspace, parse_workflow_markdown, InferredInputField,
};
use marklet_core::engine::approval::{ApprovalBroker, ApprovalDecision};
use marklet_core::engine::events::{RunEvent, RunStatus};
use marklet_core::engine::recovery::{effective_lease_renew_interval_ms, effective_lease_ttl_ms};
use marklet_core::engine::runner::{
    execute_workflow_run_with_options, DebugRerunSeed, ExecuteRunParams, RunExecutionOptions,
};
use marklet_core::registry::ToolRegistry;
use marklet_core::store::starter::{default_marklet_home, ensure_starter_workspace};
use marklet_core::store::turso::TursoStore;
use marklet_daemon::discover_healthy_daemon;
use serde_json::{json, Value};
use tokio::sync::broadcast;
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
                            created_at: default_marklet_home().display().to_string(),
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
    let resolver = Arc::new(SecretResolver::new(marklet_home.to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let tools_file = load_tools_for_workspace(Some(marklet_home), &ws_dir).map_err(|e| e.to_string())?;
    let models = load_models_for_workspace(marklet_home, Some(&ws_dir)).map_err(|e| e.to_string())?;
    let default_model =
        load_default_model_for_workspace(marklet_home, Some(&ws_dir)).map_err(|e| e.to_string())?;
    let registry = Arc::new(ToolRegistry::new(ws_dir.clone()));
    registry.attach_store(ws.id.clone(), store.clone()).await;
    registry
        .attach_marklet_home(marklet_home.to_path_buf())
        .await;
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;
    registry.attach_models(models.clone()).await;

    let wf_path = ws_dir.join("workflows").join(format!("{workflow_name}.md"));
    let raw = std::fs::read_to_string(&wf_path)
        .map_err(|e| format!("failed to read `{}`: {e}", wf_path.display()))?;
    let wf = parse_workflow_markdown(&raw).map_err(|diags| {
        diags
            .into_iter()
            .map(|d| format!("line {}: {}", d.line + 1, d.message))
            .collect::<Vec<_>>()
            .join("\n")
    })?;
    let mut input = if let Some(ref text) = clip_text {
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
    if let Some(err) = &wf.conversation_error {
        return Err(format!(
            "Workflow `{}` has invalid `conversation` configuration: {err}",
            wf.name
        ));
    }
    let normalized_conv_key = match conversation_key {
        None => None,
        Some(raw_key) => {
            let trimmed = raw_key.trim().to_string();
            if trimmed.is_empty() {
                return Err(
                    "conversation_key_empty: conversation.key cannot be empty".to_string()
                );
            }
            if wf.conversation.is_none() {
                return Err(format!(
                    "conversation_not_declared: workflow `{}` does not declare a `conversation` policy",
                    wf.name
                ));
            }
            Some(trimmed)
        }
    };

    let (events_tx, mut events_rx) = broadcast::channel(256);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let broker_c = broker.clone();

    let evt_task = tokio::spawn(async move {
        while let Ok(evt) = events_rx.recv().await {
            match evt {
                RunEvent::StepStreamDelta { delta, .. } if !json_output => {
                    print!("{delta}");
                    let _ = io::stdout().flush();
                }
                RunEvent::StepFinished { step, .. } if !json_output => {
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
                RunEvent::ApprovalRequested { approval, .. } => {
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
                    step_id,
                    form_schema,
                    ..
                } => {
                    eprintln!(
                        "\n[HUMAN INPUT REQUIRED] id={request_id} step=`{step_id}` schema={form_schema}"
                    );
                    eprintln!("Submit via daemon or run: marklet input {request_id} --json '{{...}}'");
                }
                _ => {}
            }
        }
    });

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
    let renew_ms = effective_lease_renew_interval_ms(lease_ttl_ms);
    let cancel_token = CancellationToken::new();

    // Ctrl-C / SIGINT cancels the cli-direct run cleanly so the DB row records `cancelled`.
    let ctrl_c_token = cancel_token.clone();
    let ctrl_c_broker = broker.clone();
    let ctrl_c_trace = trace_id.clone();
    let ctrl_c_task = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            ctrl_c_broker.cancel_for_trace(&ctrl_c_trace).await;
            ctrl_c_token.cancel();
        }
    });

    // Renew executor lease while this cli-direct process is alive so a concurrent daemon
    // does not mistake it for a dead run.
    let lease_store = store.clone();
    let lease_trace = trace_id.clone();
    let lease_exec = executor_id.clone();
    let lease_cancel = cancel_token.clone();
    let lease_task = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(renew_ms));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tick.tick().await;
        loop {
            tokio::select! {
                _ = lease_cancel.cancelled() => break,
                _ = tick.tick() => {
                    let new_exp = (Utc::now()
                        + ChronoDuration::milliseconds(lease_ttl_ms as i64))
                    .to_rfc3339();
                    let _ = lease_store
                        .renew_run_lease(&lease_trace, &lease_exec, &new_exp)
                        .await;
                }
            }
        }
    });

    let run = execute_workflow_run_with_options(
        ExecuteRunParams {
            trace_id,
            session_id,
            workspace: ws,
            workflow: wf,
            input,
            source: "cli-direct".to_string(),
            models,
            default_model,
            registry,
            resolver,
            redactor,
            store,
            approval_broker: broker,
            events_tx,
            approval_timeout_ms: marklet_core::config::workflow::DEFAULT_APPROVAL_TIMEOUT_MS,
            cancel_token: Some(cancel_token),
            depth: 0,
            parent_trace_id: None,
            actor: None,
            conversation_key: normalized_conv_key,
        },
        None,
        None,
        RunExecutionOptions {
            executor_id: Some(executor_id),
            lease_ttl_ms: Some(lease_ttl_ms),
            recovery: None,
            already_inserted: false,
            rerun_seed,
            evolve_dispatcher: None,
        },
    )
    .await?;

    ctrl_c_task.abort();
    lease_task.abort();
    evt_task.abort();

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
