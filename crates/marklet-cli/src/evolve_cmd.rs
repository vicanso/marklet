use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::ValueEnum;
use futures::StreamExt;
use marklet_core::config::models::{load_default_model_for_workspace, load_models_for_workspace, ModelKind};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::tools::load_tools_for_workspace;
use marklet_core::config::workflow::{
    parse_workflow_markdown, resolve_builtin_workflow, BUILTIN_EVOLVE_WORKFLOW_NAME,
};
use marklet_core::engine::approval::{ApprovalBroker, ApprovalDecision};
use marklet_core::engine::events::{ApprovalRequestRecord, RunEvent, RunStatus};
use marklet_core::engine::runner::{
    apply_input_defaults, execute_workflow_run_with_options, validate_run_input, ExecuteRunParams,
    RunExecutionOptions,
};
use marklet_core::evolution::{
    create_manual_revision, discard_candidate, get_candidate, get_revision, list_revisions,
    promote_candidate, stage_candidate, stage_revert_candidate, CandidateDetail, RevertMode,
    RevisionDetail, RevisionSummary,
};
use marklet_core::registry::ToolRegistry;
use marklet_core::store::starter::{default_marklet_home, ensure_starter_workspace};
use marklet_core::store::turso::{TursoStore, WorkspaceRecord};
use marklet_daemon::discover_healthy_daemon;
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliRevertMode {
    #[value(name = "undo_revision")]
    UndoRevision,
    #[value(name = "restore_snapshot")]
    RestoreSnapshot,
}

impl From<CliRevertMode> for RevertMode {
    fn from(m: CliRevertMode) -> Self {
        match m {
            CliRevertMode::UndoRevision => RevertMode::UndoRevision,
            CliRevertMode::RestoreSnapshot => RevertMode::RestoreSnapshot,
        }
    }
}

impl CliRevertMode {
    fn as_str(self) -> &'static str {
        match self {
            CliRevertMode::UndoRevision => "undo_revision",
            CliRevertMode::RestoreSnapshot => "restore_snapshot",
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn cmd_evolve(
    workflow: String,
    requirement: String,
    from_run: Option<String>,
    sample_input: Option<String>,
    model: Option<String>,
    workspace: Option<PathBuf>,
    feedback: Option<String>,
    gap_query: Option<String>,
    no_interactive: bool,
    json_output: bool,
) -> Result<(), String> {
    let req_trimmed = requirement.trim().to_string();
    if req_trimmed.is_empty() {
        return Err("`--requirement` must not be empty".to_string());
    }
    let parsed_sample_input = match sample_input.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let val: Value = serde_json::from_str(raw)
                .map_err(|e| format!("invalid `--sample-input` JSON: {e}"))?;
            if !val.is_object() {
                return Err("`--sample-input` must be a JSON object".to_string());
            }
            Some(val)
        }
        None => None,
    };

    let marklet_home = default_marklet_home();
    if let Some(daemon) = discover_healthy_daemon(&marklet_home).await {
        return evolve_via_daemon(
            &daemon.url,
            &workflow,
            &req_trimmed,
            from_run,
            feedback,
            gap_query,
            parsed_sample_input,
            model,
            workspace,
            no_interactive,
            json_output,
        )
        .await;
    }

    evolve_offline_direct(
        &marklet_home,
        &workflow,
        &req_trimmed,
        from_run,
        feedback,
        gap_query,
        parsed_sample_input,
        model,
        workspace,
        no_interactive,
        json_output,
    )
    .await
}

pub(super) async fn cmd_revisions_list(
    workflow: Option<String>,
    limit: usize,
    workspace: Option<PathBuf>,
    json_output: bool,
) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    if let Some(daemon) = discover_healthy_daemon(&marklet_home).await {
        let client = reqwest::Client::new();
        let ws_id = resolve_daemon_workspace_arg(&client, &daemon.url, workspace.as_deref()).await?;
        let mut url = format!("{}/api/v1/workspaces/{ws_id}/revisions?limit={limit}", daemon.url);
        if let Some(wf) = workflow.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            url.push_str(&format!("&workflow={}", urlencoding_simple(wf)));
        }
        let resp = client.get(&url).send().await.map_err(|e| e.to_string())?;
        let val = parse_http_json_or_err(resp).await?;
        if json_output {
            println!("{}", serde_json::to_string_pretty(&val).map_err(|e| e.to_string())?);
        } else {
            let list: Vec<RevisionSummary> =
                serde_json::from_value(val["revisions"].clone()).unwrap_or_default();
            print_revisions_table(&list);
        }
        return Ok(());
    }

    let (store, ws) = open_offline_store_and_workspace(&marklet_home, workspace).await?;
    let clean_wf = workflow.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let list = list_revisions(&store, &ws.id, clean_wf, limit).await?;
    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "revisions": list })).map_err(|e| e.to_string())?
        );
    } else {
        print_revisions_table(&list);
    }
    Ok(())
}

pub(super) async fn cmd_revisions_show(
    revision_id: String,
    workspace: Option<PathBuf>,
    json_output: bool,
) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    if let Some(daemon) = discover_healthy_daemon(&marklet_home).await {
        let client = reqwest::Client::new();
        let ws_id = resolve_daemon_workspace_arg(&client, &daemon.url, workspace.as_deref()).await?;
        let resp = client
            .get(format!(
                "{}/api/v1/workspaces/{ws_id}/revisions/{revision_id}",
                daemon.url
            ))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let val = parse_http_json_or_err(resp).await?;
        if json_output {
            println!("{}", serde_json::to_string_pretty(&val).map_err(|e| e.to_string())?);
        } else {
            let detail: RevisionDetail =
                serde_json::from_value(val["revision"].clone()).map_err(|e| e.to_string())?;
            print_revision_detail(&detail);
        }
        return Ok(());
    }

    let (store, ws) = open_offline_store_and_workspace(&marklet_home, workspace).await?;
    let detail = get_revision(&store, &ws.id, &revision_id).await?;
    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "revision": detail })).map_err(|e| e.to_string())?
        );
    } else {
        print_revision_detail(&detail);
    }
    Ok(())
}

pub(super) async fn cmd_revisions_snapshot(
    workflow: Option<String>,
    summary: Option<String>,
    workspace: Option<PathBuf>,
    json_output: bool,
) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    if let Some(daemon) = discover_healthy_daemon(&marklet_home).await {
        let client = reqwest::Client::new();
        let ws_id = resolve_daemon_workspace_arg(&client, &daemon.url, workspace.as_deref()).await?;
        let resp = client
            .post(format!(
                "{}/api/v1/workspaces/{ws_id}/revisions/snapshot",
                daemon.url
            ))
            .json(&json!({
                "workflow": workflow,
                "summary": summary,
            }))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let val = parse_http_json_or_err(resp).await?;
        if json_output {
            println!("{}", serde_json::to_string_pretty(&val).map_err(|e| e.to_string())?);
        } else {
            let detail: RevisionDetail =
                serde_json::from_value(val["revision"].clone()).map_err(|e| e.to_string())?;
            println!(
                "Created snapshot `{}` ({} mutable files): {}",
                detail.revision.revision_id,
                detail.files.len(),
                detail.revision.summary
            );
        }
        return Ok(());
    }

    let (store, ws) = open_offline_store_and_workspace(&marklet_home, workspace).await?;
    let eff_summary = summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Manual snapshot");
    let detail = create_manual_revision(
        &store,
        &ws,
        workflow.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        eff_summary,
    )
    .await?;
    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "revision": detail })).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "Created snapshot `{}` ({} mutable files): {}",
            detail.revision.revision_id,
            detail.files.len(),
            detail.revision.summary
        );
    }
    Ok(())
}

pub(super) async fn cmd_revisions_revert(
    revision_id: String,
    mode: CliRevertMode,
    yes: bool,
    workspace: Option<PathBuf>,
    json_output: bool,
) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    if let Some(daemon) = discover_healthy_daemon(&marklet_home).await {
        let client = reqwest::Client::new();
        let ws_id = resolve_daemon_workspace_arg(&client, &daemon.url, workspace.as_deref()).await?;
        let stage_resp = client
            .post(format!(
                "{}/api/v1/workspaces/{ws_id}/revisions/{revision_id}/revert",
                daemon.url
            ))
            .json(&json!({ "mode": mode.as_str() }))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let stage_val = parse_http_json_or_err(stage_resp).await?;
        let candidate: CandidateDetail =
            serde_json::from_value(stage_val["candidate"].clone()).map_err(|e| e.to_string())?;

        if !json_output {
            print_revert_candidate_preview(&candidate);
        }

        let passed = candidate.verification.as_ref().is_some_and(|v| v.passed);
        if !passed {
            if json_output {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "candidate": candidate }))
                        .map_err(|e| e.to_string())?
                );
            }
            return Err("revert candidate failed verification and was not promoted".to_string());
        }

        let should_promote = if yes {
            true
        } else if !json_output && io::stdin().is_terminal() {
            prompt_yes_no("Promote this validated revert candidate to live workspace?")
        } else {
            false
        };

        if should_promote {
            let prom_resp = client
                .post(format!(
                    "{}/api/v1/workspaces/{ws_id}/candidates/{}/promote",
                    daemon.url, candidate.candidate_id
                ))
                .json(&json!({}))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let prom_val = parse_http_json_or_err(prom_resp).await?;
            if json_output {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "candidate": candidate,
                        "revision": prom_val["revision"],
                    }))
                    .map_err(|e| e.to_string())?
                );
            } else {
                let rev_id = prom_val["revision"]["revision"]["revision_id"]
                    .as_str()
                    .unwrap_or("-");
                println!("Reverted live workspace and recorded revision `{rev_id}`.");
            }
            return Ok(());
        }

        if json_output {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({ "candidate": candidate }))
                    .map_err(|e| e.to_string())?
            );
        } else if !io::stdin().is_terminal() {
            println!(
                "Staged validated revert candidate `{}`. Re-run with `--yes` to apply live.",
                candidate.candidate_id
            );
        } else {
            let _ = client
                .delete(format!(
                    "{}/api/v1/workspaces/{ws_id}/candidates/{}",
                    daemon.url, candidate.candidate_id
                ))
                .send()
                .await;
            println!("Revert cancelled; discarded candidate `{}`.", candidate.candidate_id);
        }
        return Ok(());
    }

    let (store, ws) = open_offline_store_and_workspace(&marklet_home, workspace).await?;
    let ws_dir = PathBuf::from(&ws.path);
    let models = load_models_for_workspace(&marklet_home, Some(&ws_dir)).map_err(|e| e.to_string())?;
    let default_model =
        load_default_model_for_workspace(&marklet_home, Some(&ws_dir)).map_err(|e| e.to_string())?;
    let resolver = SecretResolver::new(marklet_home.clone(), Some(&ws_dir));
    let redactor = SecretRedactor::new();

    let candidate = stage_revert_candidate(
        &store,
        &marklet_home,
        &ws,
        &models,
        default_model.as_deref(),
        &resolver,
        &redactor,
        &revision_id,
        mode.into(),
    )
    .await?;

    if !json_output {
        print_revert_candidate_preview(&candidate);
    }

    let passed = candidate.verification.as_ref().is_some_and(|v| v.passed);
    if !passed {
        if json_output {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({ "candidate": candidate }))
                    .map_err(|e| e.to_string())?
            );
        }
        return Err("revert candidate failed verification and was not promoted".to_string());
    }

    let should_promote = if yes {
        true
    } else if !json_output && io::stdin().is_terminal() {
        prompt_yes_no("Promote this validated revert candidate to live workspace?")
    } else {
        false
    };

    if should_promote {
        let rev = promote_candidate(&store, &marklet_home, &ws, &candidate.candidate_id, None).await?;
        if json_output {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "candidate": candidate,
                    "revision": rev,
                }))
                .map_err(|e| e.to_string())?
            );
        } else {
            println!(
                "Reverted live workspace and recorded revision `{}`.",
                rev.revision.revision_id
            );
        }
    } else if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "candidate": candidate }))
                .map_err(|e| e.to_string())?
        );
    } else if !io::stdin().is_terminal() {
        println!(
            "Staged validated revert candidate `{}`. Re-run with `--yes` to apply live.",
            candidate.candidate_id
        );
    } else {
        let _ = discard_candidate(&store, &marklet_home, &ws.id, &candidate.candidate_id).await;
        println!("Revert cancelled; discarded candidate `{}`.", candidate.candidate_id);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn evolve_via_daemon(
    base_url: &str,
    workflow: &str,
    requirement: &str,
    from_run: Option<String>,
    feedback: Option<String>,
    gap_query: Option<String>,
    sample_input: Option<Value>,
    model: Option<String>,
    workspace: Option<PathBuf>,
    no_interactive: bool,
    json_output: bool,
) -> Result<(), String> {
    let client = reqwest::Client::new();
    let ws_id = resolve_daemon_workspace_arg(&client, base_url, workspace.as_deref()).await?;

    // Connect SSE stream BEFORE triggering evolve so zero events are missed.
    let sse_resp = client
        .get(format!("{base_url}/api/v1/events"))
        .send()
        .await
        .map_err(|e| format!("failed to subscribe to daemon events: {e}"))?;
    if !sse_resp.status().is_success() {
        let txt = sse_resp.text().await.unwrap_or_default();
        return Err(format!("daemon /api/v1/events failed: {txt}"));
    }

    let payload = json!({
        "requirement": requirement,
        "seed_run_id": from_run,
        "feedback_id": feedback,
        "gap_query": gap_query,
        "sample_input": sample_input,
        "model": model,
    });
    let resp = client
        .post(format!(
            "{base_url}/api/v1/workspaces/{ws_id}/workflows/{workflow}/evolve"
        ))
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("failed calling evolve endpoint: {e}"))?;
    let start_val = parse_http_json_or_err(resp).await?;
    let trace_id = start_val["trace_id"]
        .as_str()
        .ok_or_else(|| "daemon response missing trace_id".to_string())?
        .to_string();
    let session_id = start_val["session_id"].as_str().unwrap_or("").to_string();
    let candidate_id = start_val["candidate_id"]
        .as_str()
        .ok_or_else(|| "daemon response missing candidate_id".to_string())?
        .to_string();
    let target_workflow = start_val["target_workflow"]
        .as_str()
        .unwrap_or(workflow)
        .to_string();

    if !json_output {
        eprintln!(
            "[evolve] trace={trace_id} candidate={candidate_id} target={target_workflow}"
        );
    }

    let mut stream = sse_resp.bytes_stream();
    let mut buffer = String::new();
    let mut final_run: Option<Value> = None;
    let mut streamed_step = false;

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
                RunEvent::StepStarted {
                    trace_id: tid,
                    step_id,
                    step_type,
                    ..
                } if tid == trace_id => {
                    if !json_output {
                        streamed_step = false;
                        eprintln!("-> step `{step_id}` ({step_type})");
                    }
                }
                RunEvent::StepStreamDelta {
                    trace_id: tid,
                    delta,
                    ..
                } if tid == trace_id => {
                    if !json_output {
                        streamed_step = true;
                        eprint!("{delta}");
                        let _ = io::stderr().flush();
                    }
                }
                RunEvent::StepFinished {
                    trace_id: tid,
                    step,
                    ..
                } if tid == trace_id => {
                    if !json_output {
                        if streamed_step {
                            eprintln!();
                        }
                        eprintln!(
                            "   done `{}` status={} latency={}ms",
                            step.step_id,
                            step.status.as_str(),
                            step.latency_ms
                        );
                    }
                }
                RunEvent::ApprovalRequested { approval, .. }
                    if approval.trace_id == trace_id =>
                {
                    if !json_output {
                        print_evolution_approval_prompt(&approval);
                        eprintln!(
                            "Or approve separately: marklet approve {}",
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
                                        "decided_by": "cli-evolve"
                                    }))
                                    .send()
                                    .await;
                            }
                        });
                    }
                }
                RunEvent::HumanInputRequested {
                    request_id,
                    trace_id: tid,
                    step_id,
                    form_schema,
                    prompt,
                    ..
                } if tid == trace_id => {
                    if !json_output {
                        eprintln!(
                            "\n[INPUT REQUIRED] id={request_id} step=`{step_id}`\n{}",
                            prompt.as_deref().unwrap_or("")
                        );
                        eprintln!("Or submit separately: marklet input {request_id} --json '{{...}}'");
                    }
                    if !no_interactive {
                        let client_c = client.clone();
                        let base_c = base_url.to_string();
                        let req_id_c = request_id.clone();
                        let schema_c = form_schema.clone();
                        tokio::spawn(async move {
                            let vals = tokio::task::spawn_blocking(move || {
                                prompt_terminal_human_input(&schema_c)
                            })
                            .await
                            .ok()
                            .flatten();
                            if let Some(values) = vals {
                                let _ = client_c
                                    .post(format!("{base_c}/api/v1/human-inputs/{req_id_c}/submit"))
                                    .json(&json!({ "values": values }))
                                    .send()
                                    .await;
                            }
                        });
                    }
                }
                RunEvent::RunFinished { run, .. } if run.trace_id == trace_id => {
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

    let cand_val = client
        .get(format!(
            "{base_url}/api/v1/workspaces/{ws_id}/candidates/{candidate_id}"
        ))
        .send()
        .await
        .ok()
        .and_then(|r| if r.status().is_success() { Some(r) } else { None });
    let candidate_json = match cand_val {
        Some(r) => r.json::<Value>().await.ok().and_then(|v| v.get("candidate").cloned()),
        None => None,
    };

    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "trace_id": trace_id,
                "session_id": session_id,
                "candidate_id": candidate_id,
                "target_workflow": target_workflow,
                "run": final_run,
                "candidate": candidate_json,
            }))
            .map_err(|e| e.to_string())?
        );
    } else if let Some(ref run_val) = final_run {
        eprintln!(
            "[evolve] finished status={} candidate={}",
            run_val["status"].as_str().unwrap_or("unknown"),
            candidate_id
        );
    }

    if let Some(ref run_val) = final_run {
        let st = run_val["status"].as_str().unwrap_or("failed");
        if matches!(st, "failed" | "rejected" | "cancelled") {
            return Err(format!(
                "evolve run finished with status `{st}`: {}",
                run_val["error"].as_str().unwrap_or("")
            ));
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn evolve_offline_direct(
    marklet_home: &Path,
    workflow: &str,
    requirement: &str,
    from_run: Option<String>,
    feedback: Option<String>,
    gap_query: Option<String>,
    sample_input: Option<Value>,
    model: Option<String>,
    workspace: Option<PathBuf>,
    no_interactive: bool,
    json_output: bool,
) -> Result<(), String> {
    let (store, ws) = open_offline_store_and_workspace(marklet_home, workspace).await?;
    let ws_dir = PathBuf::from(&ws.path);
    let target_workflow = resolve_local_target_workflow(&ws_dir.join("workflows"), workflow)?;

    let resolver = Arc::new(SecretResolver::new(marklet_home.to_path_buf(), Some(&ws_dir)));
    let redactor = Arc::new(SecretRedactor::new());
    let tools_file = load_tools_for_workspace(Some(marklet_home), &ws_dir).map_err(|e| e.to_string())?;
    let models = load_models_for_workspace(marklet_home, Some(&ws_dir)).map_err(|e| e.to_string())?;
    let default_model =
        load_default_model_for_workspace(marklet_home, Some(&ws_dir)).map_err(|e| e.to_string())?;

    if let Some(ref m) = model.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let Some(cfg) = models.get(*m) else {
            return Err(format!("unknown_model: model `{m}` is not configured"));
        };
        if cfg.kind == ModelKind::Embedding {
            return Err(format!("invalid_model_kind: model `{m}` must have `kind: chat`"));
        }
    } else if default_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none()
    {
        return Err(
            "no_model_resolved: configure a default model in models.yaml or pass `--model`"
                .to_string(),
        );
    }

    let registry = Arc::new(ToolRegistry::new(ws_dir.clone()));
    registry.attach_store(ws.id.clone(), store.clone()).await;
    registry
        .attach_marklet_home(marklet_home.to_path_buf())
        .await;
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;
    registry.attach_models(models.clone()).await;

    let mut builtin_wf = resolve_builtin_workflow(BUILTIN_EVOLVE_WORKFLOW_NAME)
        .ok_or_else(|| "built-in workflow `builtin.evolve_workflow` failed to resolve".to_string())?;
    if let Some(m) = model.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        builtin_wf.model = Some(m.to_string());
    }

    let trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
    let session_id = format!(
        "sess_{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    );
    let summary = requirement
        .lines()
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(120).collect::<String>())
        .unwrap_or_else(|| format!("Evolve {target_workflow}"));

    let candidate = stage_candidate(
        &store,
        marklet_home,
        &ws,
        &target_workflow,
        &summary,
        Some(&trace_id),
    )
    .await?;

    let sample_input_json = match sample_input {
        Some(v) => serde_json::to_string(&v).map_err(|e| e.to_string())?,
        None => String::new(),
    };
    let raw_input = json!({
        "candidate_id": candidate.candidate_id,
        "target_workflow": target_workflow,
        "requirement": requirement,
        "seed_run_id": from_run.unwrap_or_default(),
        "feedback_id": feedback.unwrap_or_default(),
        "gap_query": gap_query.unwrap_or_default(),
        "sample_input_json": sample_input_json,
    });
    let input = apply_input_defaults(&builtin_wf, &raw_input);
    validate_run_input(&builtin_wf, &input)?;

    let (events_tx, mut events_rx) = broadcast::channel(256);
    let broker = Arc::new(ApprovalBroker::new(events_tx.clone(), store.clone()));
    let broker_c = broker.clone();
    let trace_c = trace_id.clone();

    if !json_output {
        eprintln!(
            "[evolve] trace={trace_id} candidate={} target={target_workflow}",
            candidate.candidate_id
        );
    }

    let evt_task = tokio::spawn(async move {
        while let Ok(evt) = events_rx.recv().await {
            match evt {
                RunEvent::StepStarted {
                    trace_id: tid,
                    step_id,
                    step_type,
                    ..
                } if tid == trace_c && !json_output => {
                    eprintln!("-> step `{step_id}` ({step_type})");
                }
                RunEvent::StepFinished {
                    trace_id: tid,
                    step,
                    ..
                } if tid == trace_c && !json_output => {
                    eprintln!(
                        "   done `{}` status={} latency={}ms",
                        step.step_id,
                        step.status.as_str(),
                        step.latency_ms
                    );
                }
                RunEvent::ApprovalRequested { approval, .. } if approval.trace_id == trace_c => {
                    if !json_output {
                        print_evolution_approval_prompt(&approval);
                    }
                    if no_interactive {
                        let _ = broker_c
                            .decide(
                                &approval.approval_id,
                                ApprovalDecision {
                                    approved: false,
                                    reason: Some("Offline --no-interactive cannot approve".to_string()),
                                    decided_by: "cli:non-interactive".to_string(),
                                    edited_args: None,
                                },
                            )
                            .await;
                    } else {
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
                                        decided_by: "cli-evolve".to_string(),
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
                    prompt,
                    ..
                } if tid == trace_c => {
                    if !json_output {
                        eprintln!(
                            "\n[INPUT REQUIRED] id={request_id} step=`{step_id}`\n{}",
                            prompt.as_deref().unwrap_or("")
                        );
                    }
                    if !no_interactive {
                        let b2 = broker_c.clone();
                        let req_id_c = request_id.clone();
                        let schema_c = form_schema.clone();
                        tokio::spawn(async move {
                            if let Some(vals) = tokio::task::spawn_blocking(move || {
                                prompt_terminal_human_input(&schema_c)
                            })
                            .await
                            .ok()
                            .flatten()
                            {
                                let _ = b2.human_inputs.submit(&req_id_c, vals).await;
                            }
                        });
                    }
                }
                _ => {}
            }
        }
    });

    let cancel_token = CancellationToken::new();
    let run = execute_workflow_run_with_options(
        ExecuteRunParams {
            trace_id: trace_id.clone(),
            session_id: session_id.clone(),
            workspace: ws.clone(),
            workflow: builtin_wf,
            input,
            source: "evolve".to_string(),
            models,
            default_model,
            registry,
            resolver,
            redactor,
            store: store.clone(),
            approval_broker: broker,
            events_tx,
            approval_timeout_ms: marklet_core::config::workflow::DEFAULT_APPROVAL_TIMEOUT_MS,
            cancel_token: Some(cancel_token),
            depth: 0,
            parent_trace_id: None,
            actor: None,
            conversation_key: None,
        },
        None,
        None,
        RunExecutionOptions::default(),
    )
    .await?;

    evt_task.abort();
    let updated_candidate = get_candidate(&store, marklet_home, &ws.id, &candidate.candidate_id)
        .await
        .ok();

    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "trace_id": trace_id,
                "session_id": session_id,
                "candidate_id": candidate.candidate_id,
                "target_workflow": target_workflow,
                "run": run,
                "candidate": updated_candidate,
            }))
            .map_err(|e| e.to_string())?
        );
    }
    if matches!(
        run.status,
        RunStatus::Failed | RunStatus::Rejected | RunStatus::Cancelled
    ) {
        return Err(format!(
            "evolve run finished with status `{}`: {}",
            run.status.as_str(),
            run.error.unwrap_or_default()
        ));
    }
    Ok(())
}

async fn open_offline_store_and_workspace(
    marklet_home: &Path,
    workspace: Option<PathBuf>,
) -> Result<(Arc<TursoStore>, WorkspaceRecord), String> {
    std::fs::create_dir_all(marklet_home).map_err(|e| e.to_string())?;
    let store = Arc::new(TursoStore::open(&marklet_home.join("state.db")).await?);
    let starter = ensure_starter_workspace(marklet_home, &store).await?;

    let ws = match workspace {
        Some(arg_path) => {
            let arg_str = arg_path.to_string_lossy().to_string();
            if let Some(by_id) = store.get_workspace(&arg_str).await? {
                by_id
            } else if arg_path.exists() {
                let canon = arg_path
                    .canonicalize()
                    .unwrap_or(arg_path)
                    .to_string_lossy()
                    .to_string();
                if let Some(existing) = store.get_workspace_by_path(&canon).await? {
                    existing
                } else {
                    let ws_path = Path::new(&canon);
                    let rec = WorkspaceRecord {
                        id: ToolRegistry::deterministic_workspace_id(ws_path),
                        name: ws_path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("workspace")
                            .to_string(),
                        path: canon,
                        created_at: chrono::Utc::now().to_rfc3339(),
                    };
                    store.upsert_workspace(&rec).await?;
                    rec
                }
            } else {
                return Err(format!("workspace `{arg_str}` not found"));
            }
        }
        None => {
            let cwd = std::env::current_dir().unwrap_or_default();
            if cwd.join("workflows").exists() || cwd.join("config").exists() {
                let canon = cwd.canonicalize().unwrap_or(cwd).to_string_lossy().to_string();
                if let Some(existing) = store.get_workspace_by_path(&canon).await? {
                    existing
                } else {
                    let ws_path = Path::new(&canon);
                    let rec = WorkspaceRecord {
                        id: ToolRegistry::deterministic_workspace_id(ws_path),
                        name: ws_path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("workspace")
                            .to_string(),
                        path: canon,
                        created_at: chrono::Utc::now().to_rfc3339(),
                    };
                    store.upsert_workspace(&rec).await?;
                    rec
                }
            } else {
                starter
            }
        }
    };
    Ok((store, ws))
}

async fn resolve_daemon_workspace_arg(
    client: &reqwest::Client,
    base_url: &str,
    workspace: Option<&Path>,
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

    if let Some(arg_path) = workspace {
        let arg = arg_path.to_string_lossy();
        let canon = if arg_path.exists() {
            arg_path
                .canonicalize()
                .map(|p| p.to_string_lossy().to_string())
                .ok()
        } else {
            None
        };
        if let Some(found) = list.iter().find(|w| {
            w["id"] == arg.as_ref()
                || w["name"] == arg.as_ref()
                || w["path"] == arg.as_ref()
                || canon
                    .as_deref()
                    .is_some_and(|c| w["path"].as_str() == Some(c))
        }) {
            if let Some(id) = found["id"].as_str() {
                return Ok(id.to_string());
            }
        }
        if arg_path.exists() {
            let target_path = canon.unwrap_or_else(|| arg.to_string());
            let reg: Value = client
                .post(format!("{base_url}/api/v1/workspaces"))
                .json(&json!({ "path": target_path, "seed_if_empty": false }))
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
        let canon = cwd.canonicalize().unwrap_or(cwd);
        let canon_str = canon.to_string_lossy();
        if let Some(found) = list.iter().find(|w| w["path"] == canon_str.as_ref()) {
            if let Some(id) = found["id"].as_str() {
                return Ok(id.to_string());
            }
        }
        if canon.join("workflows").exists() && canon.join("config").exists() {
            let reg: Value = client
                .post(format!("{base_url}/api/v1/workspaces"))
                .json(&json!({ "path": canon_str.as_ref(), "seed_if_empty": false }))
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

fn resolve_local_target_workflow(wf_dir: &Path, raw_name: &str) -> Result<String, String> {
    let trimmed = raw_name.trim();
    let clean = trimmed.trim_end_matches(".md");
    let direct = wf_dir.join(format!("{clean}.md"));
    if direct.is_file() {
        if let Ok(raw) = std::fs::read_to_string(&direct)
            && let Ok(parsed) = parse_workflow_markdown(&raw)
            && !parsed.name.trim().is_empty()
        {
            return Ok(parsed.name);
        }
        return Ok(clean.to_string());
    }
    if wf_dir.is_dir()
        && let Ok(entries) = std::fs::read_dir(wf_dir)
    {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) != Some("md") {
                continue;
            }
            if let Ok(raw) = std::fs::read_to_string(&p)
                && let Ok(parsed) = parse_workflow_markdown(&raw)
                && (parsed.name == trimmed || parsed.name == clean)
            {
                return Ok(parsed.name);
            }
        }
    }
    Err(format!("workflow `{trimmed}` not found in `{}`", wf_dir.display()))
}

async fn parse_http_json_or_err(resp: reqwest::Response) -> Result<Value, String> {
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("daemon returned HTTP {status}: {text}"));
    }
    serde_json::from_str(&text).map_err(|e| format!("invalid JSON from daemon: {e}: {text}"))
}

fn urlencoding_simple(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn prompt_yes_no(msg: &str) -> bool {
    eprint!("{msg} [y/N]: ");
    let _ = io::stderr().flush();
    let mut line = String::new();
    if io::stdin().lock().read_line(&mut line).is_err() {
        return false;
    }
    matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

fn prompt_terminal_approval() -> Option<(bool, Option<String>)> {
    eprint!("Approve? [y/N]: ");
    let _ = io::stderr().flush();
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line).ok()?;
    let trimmed = line.trim().to_ascii_lowercase();
    if trimmed == "y" || trimmed == "yes" {
        Some((true, Some("Approved in CLI".to_string())))
    } else {
        Some((false, Some("Rejected in CLI".to_string())))
    }
}

fn prompt_terminal_human_input(form_schema: &Value) -> Option<Value> {
    let req_fields: Vec<String> = form_schema
        .get("required")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if req_fields.len() == 1 {
        eprint!("Enter `{}` (or JSON object): ", req_fields[0]);
    } else {
        eprint!("Enter JSON object: ");
    }
    let _ = io::stderr().flush();
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line).ok()?;
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('{')
        && let Ok(val @ Value::Object(_)) = serde_json::from_str::<Value>(trimmed)
    {
        return Some(val);
    }
    if req_fields.len() == 1 {
        let mut map = serde_json::Map::new();
        map.insert(req_fields[0].clone(), Value::String(trimmed.to_string()));
        return Some(Value::Object(map));
    }
    None
}

fn print_evolution_approval_prompt(approval: &ApprovalRequestRecord) {
    eprintln!(
        "\n[APPROVAL REQUIRED] id={} tool=`{}`",
        approval.approval_id, approval.tool_name
    );
    if approval.tool_name == "candidate.approve_escalation" {
        eprintln!("Pre-trial privilege escalation review:");
        if let Some(items) = approval.arguments.get("escalations").and_then(|v| v.as_array()) {
            for item in items {
                eprintln!(
                    "  - [{}] {} ({})",
                    item["kind"].as_str().unwrap_or("-"),
                    item["target"].as_str().unwrap_or("-"),
                    item["detail"].as_str().unwrap_or("-")
                );
            }
        }
    } else if approval.tool_name == "candidate.promote" {
        if let Some(s) = approval.arguments.get("summary").and_then(|v| v.as_str()) {
            eprintln!("Summary: {s}");
        }
        if let Some(ver) = approval.arguments.get("verification") {
            eprintln!(
                "Verification: passed={} L1={} L2={} L3={}",
                ver["passed"], ver["l1_passed"], ver["l2_passed"], ver["l3_passed"]
            );
        }
        if let Some(unexec) = approval
            .arguments
            .get("unexecuted_side_effect_scripts")
            .and_then(|v| v.as_array())
            && !unexec.is_empty()
        {
            eprintln!("WARNING unexecuted side-effect scripts: {unexec:?}");
        }
        if let Some(diffs) = approval.arguments.get("diffs").and_then(|v| v.as_array()) {
            for d in diffs {
                eprintln!(
                    "--- {} [{}] ---\n{}",
                    d["path"].as_str().unwrap_or("-"),
                    d["kind"].as_str().unwrap_or("-"),
                    d["unified_diff"].as_str().unwrap_or("")
                );
            }
        }
    } else {
        eprintln!("Args: {}", approval.arguments);
    }
}

fn print_revisions_table(list: &[RevisionSummary]) {
    if list.is_empty() {
        println!("No revisions recorded.");
        return;
    }
    println!(
        "{:<18} {:<10} {:<20} {:<6} {:<22} {}",
        "REVISION", "KIND", "WORKFLOW", "FILES", "CREATED", "SUMMARY"
    );
    for r in list {
        let kind_str = serde_json::to_value(r.kind)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| format!("{:?}", r.kind));
        println!(
            "{:<18} {:<10} {:<20} {:<6} {:<22} {}",
            r.revision_id,
            kind_str,
            r.target_workflow.as_deref().unwrap_or("-"),
            r.changed_files.len(),
            r.created_at,
            r.summary
        );
    }
}

fn print_revision_detail(detail: &RevisionDetail) {
    let kind_str = serde_json::to_value(detail.revision.kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| format!("{:?}", detail.revision.kind));
    println!("Revision: {}", detail.revision.revision_id);
    println!("Kind:     {kind_str}");
    println!(
        "Workflow: {}",
        detail.revision.target_workflow.as_deref().unwrap_or("-")
    );
    println!("Created:  {}", detail.revision.created_at);
    println!("Summary:  {}", detail.revision.summary);
    println!("Verified: {}", detail.revision.verification_passed);
    println!("Files:    {}", detail.files.len());
    for diff in &detail.diffs {
        println!("\n=== {} ({:?}) ===", diff.path, diff.kind);
        if !diff.unified_diff.is_empty() {
            println!("{}", diff.unified_diff);
        }
    }
}

fn print_revert_candidate_preview(candidate: &CandidateDetail) {
    println!(
        "Staged revert candidate `{}` (target=`{}`, status={:?}):",
        candidate.candidate_id, candidate.target_workflow, candidate.status
    );
    if let Some(ref v) = candidate.verification {
        println!(
            "Verification: passed={} L1={} L2={} L3={} (affected: {})",
            v.passed,
            v.l1_passed,
            v.l2_passed,
            v.l3_passed,
            v.affected_workflows.join(", ")
        );
        for err in &v.l1_errors {
            println!("  L1 ERROR: {err}");
        }
        for reg in &v.l2_eval_regressions {
            println!("  L2 REGRESSION: {reg}");
        }
    }
    for d in &candidate.diffs {
        println!("\n--- {} ({:?}) ---\n{}", d.path, d.kind, d.unified_diff);
    }
}
