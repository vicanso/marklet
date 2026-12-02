use std::collections::HashSet;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::{Parser, Subcommand};
use futures::StreamExt;
use marklet_core::config::models::{load_default_model_for_workspace, load_models_for_workspace};
use marklet_core::config::schedules::{check_deprecated_scheduled_jobs, migrate_scheduled_jobs};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::tools::{load_tools_file, validate_tools_diagnostics, ToolType, TsRuntime};
use marklet_core::config::workflow::{
    collect_workspace_workflow_names, collect_workspace_workflows, parse_workflow_markdown,
    validate_workflow_with_options, DiagnosticSeverity, WorkflowValidationOptions,
};
use marklet_core::engine::approval::{ApprovalBroker, ApprovalDecision};
use marklet_core::engine::events::{RunEvent, RunStatus};
use marklet_core::engine::runner::{execute_workflow_run, ExecuteRunParams};
use marklet_core::registry::mcp::run_demo_mcp_stdio_server;
use marklet_core::registry::ts::{
    check_sandbox_ts_syntax, detect_ts_host_runtime, load_ts_source,
};
use marklet_core::registry::ToolRegistry;
use marklet_core::store::turso::{TursoStore, WorkspaceRecord};
use marklet_core::store::starter::{default_marklet_home, ensure_starter_workspace};
use marklet_core::testing::{
    run_workspace_tests, validate_workspace_test_files, RunWorkspaceTestsOptions,
    TestValidationContext,
};
use marklet_daemon::{
    default_daemon_port, discover_healthy_daemon, start_http_server, DaemonConfig, DaemonState,
};
use serde_json::{json, Value};
use tokio::sync::broadcast;

#[derive(Parser)]
#[command(name = "marklet", version, about = "Lightweight Markdown Workflow Agent Engine CLI & Daemon")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Start the persistent local HTTP + SSE workflow engine daemon
    Serve {
        #[arg(long, default_value_t = default_daemon_port())]
        port: u16,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long)]
        workspace: Option<PathBuf>,
    },
    /// Execute a Markdown workflow (delegates to local daemon when online, else runs directly)
    Run {
        workflow: String,
        #[arg(long, default_value = "{}")]
        input: String,
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        workspace: Option<String>,
        #[arg(long)]
        no_interactive: bool,
        #[arg(long)]
        json: bool,
    },
    /// Validate models.yaml, tools.yaml, and all workflows/*.md statically
    Check {
        #[arg(long)]
        workspace: Option<PathBuf>,
    },
    /// Execute sealed workflow test cases
    Test {
        /// Optional workflow name or file stem
        workflow: Option<String>,
        #[arg(short, long)]
        workspace: Option<PathBuf>,
        #[arg(long)]
        case: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// List recent sessions recorded in the local store
    Sessions {
        #[arg(long)]
        workspace: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Inspect full step-by-step execution trace for a run
    Trace {
        trace_id: String,
    },
    /// Approve or reject a pending tool call on a running daemon
    Approve {
        approval_id: String,
        #[arg(long)]
        reject: bool,
        #[arg(long)]
        reason: Option<String>,
        #[arg(long)]
        args: Option<String>,
    },
    /// Submit values for a pending human input step on a running daemon
    Input {
        request_id: String,
        #[arg(long)]
        json: String,
    },
    /// Migrate legacy scheduled jobs in config/schedules.yaml into Workflows
    MigrateJobs {
        #[arg(long)]
        workspace: Option<PathBuf>,
    },
    /// Run the built-in CRM & Ops stdio MCP demo server
    McpDemo,
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let res = match cli.command {
        Commands::Serve {
            port,
            host,
            workspace,
        } => cmd_serve(host, port, workspace).await,
        Commands::Run {
            workflow,
            input,
            session,
            workspace,
            no_interactive,
            json,
        } => cmd_run(workflow, input, session, workspace, no_interactive, json).await,
        Commands::Check { workspace } => cmd_check(workspace).await,
        Commands::Test {
            workflow,
            workspace,
            case,
            json,
        } => cmd_test(workflow, workspace, case, json).await,
        Commands::Sessions {
            workspace,
            status,
            limit,
        } => cmd_sessions(workspace, status, limit).await,
        Commands::Trace { trace_id } => cmd_trace(&trace_id).await,
        Commands::Approve {
            approval_id,
            reject,
            reason,
            args,
        } => cmd_approve(&approval_id, !reject, reason, args).await,
        Commands::Input { request_id, json } => cmd_human_input(&request_id, &json).await,
        Commands::MigrateJobs { workspace } => cmd_migrate_jobs(workspace),
        Commands::McpDemo => run_demo_mcp_stdio_server().await,
    };

    if let Err(err) = res {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

async fn cmd_serve(host: String, port: u16, workspace: Option<PathBuf>) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: marklet_home.clone(),
        host: host.clone(),
        port,
        approval_timeout_ms: 300_000,
    })
    .await?;

    if let Some(ws_path) = workspace {
        let _ = state
            .register_workspace(None, &ws_path.to_string_lossy(), false)
            .await?;
    }

    let (addr, _handle) = start_http_server(state.clone(), &host, port, false).await?;
    println!("Marklet daemon listening at http://{addr}");
    println!("State DB: {}", marklet_home.join("state.db").display());

    tokio::signal::ctrl_c().await.map_err(|e| e.to_string())?;
    state.shutdown().await;
    let _ = std::fs::remove_file(marklet_home.join("daemon.json"));
    Ok(())
}

async fn cmd_run(
    workflow: String,
    input_raw: String,
    session: Option<String>,
    workspace: Option<String>,
    no_interactive: bool,
    json_output: bool,
) -> Result<(), String> {
    let input: Value =
        serde_json::from_str(&input_raw).map_err(|e| format!("invalid --input JSON: {e}"))?;
    let marklet_home = default_marklet_home();

    if let Some(daemon) = discover_healthy_daemon(&marklet_home).await {
        return run_via_daemon(
            &daemon.url,
            &workflow,
            input,
            session,
            workspace,
            no_interactive,
            json_output,
        )
        .await;
    }

    run_offline_direct(&marklet_home, &workflow, input, session, workspace, no_interactive, json_output).await
}

async fn run_via_daemon(
    base_url: &str,
    workflow: &str,
    input: Value,
    session: Option<String>,
    workspace: Option<String>,
    no_interactive: bool,
    json_output: bool,
) -> Result<(), String> {
    let client = reqwest::Client::new();
    let workspace_id = resolve_daemon_workspace(&client, base_url, workspace.as_deref()).await?;

    let resp = client
        .post(format!("{base_url}/api/v1/runs?stream=true"))
        .json(&json!({
            "workspace_id": workspace_id,
            "workflow_name": workflow,
            "input": input,
            "session_id": session,
            "source": "cli"
        }))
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
                    if !json_output {
                        eprintln!(
                            "[marklet] session={} trace={} workflow={}",
                            run.session_id, run.trace_id, run.workflow_name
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
                RunEvent::ApprovalRequested { approval } => {
                    if !json_output {
                        eprintln!(
                            "\n[APPROVAL REQUIRED] id={} tool=`{}` args={}",
                            approval.approval_id, approval.tool_name, approval.arguments
                        );
                        eprintln!("Approve in Marklet Desktop App or run: marklet approve {}", approval.approval_id);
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
                RunEvent::RunFinished { run } => {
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
            println!("{}", serde_json::to_string_pretty(&run_val).unwrap());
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

async fn run_offline_direct(
    marklet_home: &Path,
    workflow_name: &str,
    input: Value,
    session: Option<String>,
    workspace: Option<String>,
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
                            created_at: marklet_core::store::starter::default_marklet_home()
                                .display()
                                .to_string(),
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
    let tools_file = load_tools_file(&ws_dir).map_err(|e| e.to_string())?;
    let registry = Arc::new(ToolRegistry::new(ws_dir.clone()));
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;
    let models = load_models_for_workspace(marklet_home, Some(&ws_dir)).map_err(|e| e.to_string())?;
    let default_model =
        load_default_model_for_workspace(marklet_home, Some(&ws_dir)).map_err(|e| e.to_string())?;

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
                RunEvent::ApprovalRequested { approval } => {
                    if no_interactive {
                        let _ = broker_c
                            .decide(
                                &approval.approval_id,
                                ApprovalDecision {
                                    approved: false,
                                    reason: Some("Offline --no-interactive cannot prompt for approval".to_string()),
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

    let run = execute_workflow_run(ExecuteRunParams {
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
        approval_timeout_ms: 300_000,
        cancel_token: None,
        depth: 0,
        parent_trace_id: None,
    })
    .await?;

    drop(evt_task);

    if json_output {
        println!("{}", serde_json::to_string_pretty(&run).unwrap());
    }
    if matches!(run.status, RunStatus::Failed | RunStatus::Rejected) {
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

async fn cmd_check(workspace: Option<PathBuf>) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let ws_dir = if let Some(p) = workspace {
        p
    } else {
        let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
        if cwd.join("workflows").exists() {
            cwd
        } else {
            marklet_home.join("workspaces").join("starter")
        }
    };

    let tools_file = load_tools_file(&ws_dir).map_err(|e| e.to_string())?;
    let models = load_models_for_workspace(&marklet_home, Some(&ws_dir)).map_err(|e| e.to_string())?;
    let default_model = load_default_model_for_workspace(&marklet_home, Some(&ws_dir))
        .map_err(|e| e.to_string())?;
    let resolver = SecretResolver::new(marklet_home, Some(&ws_dir));
    let redactor = SecretRedactor::new();
    let registry = ToolRegistry::new(ws_dir.clone());
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;

    let reg_tools = registry.registered_names().await;
    let approval_tools = registry.approval_gated_names().await;
    let tool_output_schemas = registry.tool_output_schemas().await;
    let reg_models: HashSet<String> = models.keys().cloned().collect();
    let configured_mcp: HashSet<String> = tools_file
        .mcp_servers
        .iter()
        .map(|s| s.name.clone())
        .collect();

    if let Some(d) = check_deprecated_scheduled_jobs(&ws_dir) {
        println!("WRN config/schedules.yaml [{}] {}", d.code, d.message);
    }

    let mut total_errors = 0usize;
    for d in validate_tools_diagnostics(&tools_file) {
        let tag = match d.severity {
            DiagnosticSeverity::Error => {
                total_errors += 1;
                "ERR"
            }
            DiagnosticSeverity::Warning => "WRN",
            DiagnosticSeverity::Info => "INF",
        };
        println!("{tag} tools.yaml [{}] {}", d.code, d.message);
    }
    if let Some(dm) = default_model.as_deref().filter(|s| !s.is_empty()) {
        if !reg_models.contains(dm) {
            total_errors += 1;
            println!(
                "ERR models.yaml [UNKNOWN_DEFAULT_MODEL] Workspace default model `{dm}` is not registered in models.yaml"
            );
        }
    }
    let mut warned_missing_host_rt = false;
    for tool in &tools_file.tools {
        if tool.tool_type != ToolType::Ts {
            continue;
        }
        match load_ts_source(tool, &ws_dir) {
            Err(err) => {
                total_errors += 1;
                println!("ERR tools.yaml [TS_SCRIPT_MISSING] `{}`: {err}", tool.name);
            }
            Ok((src, path)) => {
                let file_label = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| format!("{}.ts", tool.name));
                match tool.runtime.unwrap_or_default() {
                    TsRuntime::Sandbox => {
                        if let Err(err) = check_sandbox_ts_syntax(&src, &file_label) {
                            total_errors += 1;
                            println!("ERR tools.yaml [TS_SANDBOX_SYNTAX] `{}`: {err}", tool.name);
                        }
                    }
                    TsRuntime::Host => {
                        if !warned_missing_host_rt {
                            if let Err(err) = detect_ts_host_runtime() {
                                warned_missing_host_rt = true;
                                println!("WRN tools.yaml [TS_HOST_RUNTIME_MISSING] `{}`: {err}", tool.name);
                            }
                        }
                    }
                }
            }
        }
    }

    let wf_dir = ws_dir.join("workflows");
    let avail_wfs = collect_workspace_workflow_names(&wf_dir);
    let wf_contracts = collect_workspace_workflows(&wf_dir);
    let entries = std::fs::read_dir(&wf_dir).map_err(|e| e.to_string())?;
    for entry in entries.flatten() {
        if entry.path().extension().and_then(|x| x.to_str()) != Some("md") {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let raw = std::fs::read_to_string(entry.path()).map_err(|e| e.to_string())?;
        match parse_workflow_markdown(&raw) {
            Ok(wf) => {
                let diags = validate_workflow_with_options(
                    &wf,
                    &WorkflowValidationOptions {
                        registered_tools: Some(&reg_tools),
                        approval_gated_tools: Some(&approval_tools),
                        registered_models: Some(&reg_models),
                        default_model: default_model.as_deref(),
                        available_workflows: Some(&avail_wfs),
                        configured_mcp_servers: Some(&configured_mcp),
                        workflow_contracts: Some(&wf_contracts),
                        tool_output_schemas: Some(&tool_output_schemas),
                        workspace_dir: Some(&ws_dir),
                    },
                );
                if diags.is_empty() {
                    println!("OK  {name}");
                } else {
                    for d in diags {
                        let tag = match d.severity {
                            DiagnosticSeverity::Error => {
                                total_errors += 1;
                                "ERR"
                            }
                            DiagnosticSeverity::Warning => "WRN",
                            DiagnosticSeverity::Info => "INF",
                        };
                        println!("{tag} {name}:{} [{}] {}", d.line + 1, d.code, d.message);
                    }
                }
            }
            Err(diags) => {
                for d in diags {
                    total_errors += 1;
                    println!("ERR {name}:{} [{}] {}", d.line + 1, d.code, d.message);
                }
            }
        }
    }

    let test_diags = validate_workspace_test_files(
        &ws_dir,
        &TestValidationContext {
            available_workflows: &avail_wfs,
            workflow_contracts: &wf_contracts,
            registered_tools: &reg_tools,
            approval_gated_tools: &approval_tools,
            configured_mcp_servers: &configured_mcp,
        },
    );
    for d in test_diags {
        let tag = match d.severity {
            DiagnosticSeverity::Error => {
                total_errors += 1;
                "ERR"
            }
            DiagnosticSeverity::Warning => "WRN",
            DiagnosticSeverity::Info => "INF",
        };
        println!("{tag} {} [{}] {}", d.file_name, d.code, d.message);
    }

    if total_errors > 0 {
        Err(format!("check failed with {total_errors} error(s)"))
    } else {
        println!("All workflows and configs passed static checks.");
        Ok(())
    }
}

async fn cmd_test(
    workflow: Option<String>,
    workspace: Option<PathBuf>,
    case: Option<String>,
    json: bool,
) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let ws_dir = if let Some(p) = workspace {
        p
    } else {
        let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
        if cwd.join("workflows").exists() {
            cwd
        } else {
            marklet_home.join("workspaces").join("starter")
        }
    };
    if !ws_dir.exists() {
        return Err(format!("Workspace `{}` does not exist", ws_dir.display()));
    }
    let canon = ws_dir
        .canonicalize()
        .unwrap_or(ws_dir)
        .to_string_lossy()
        .to_string();
    let ws_path = PathBuf::from(&canon);
    let persistent_store = Arc::new(TursoStore::open(&marklet_home.join("state.db")).await?);
    let ws_rec = match persistent_store.get_workspace_by_path(&canon).await? {
        Some(existing) => existing,
        None => WorkspaceRecord {
            id: format!("cli-test-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]),
            name: ws_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("workspace")
                .to_string(),
            path: canon,
            created_at: String::new(),
        },
    };

    let tools_file = load_tools_file(&ws_path).map_err(|e| e.to_string())?;
    let models = load_models_for_workspace(&marklet_home, Some(&ws_path)).map_err(|e| e.to_string())?;
    let default_model =
        load_default_model_for_workspace(&marklet_home, Some(&ws_path)).map_err(|e| e.to_string())?;
    let resolver = Arc::new(SecretResolver::new(marklet_home, Some(&ws_path)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::new(ws_path.clone()));
    registry
        .reload(&ws_path, &tools_file, &resolver, &redactor)
        .await;

    let summary = run_workspace_tests(RunWorkspaceTestsOptions {
        workspace: ws_rec,
        workflow_filter: workflow.clone(),
        case_filter: case.clone(),
        include_callers: false,
        models,
        default_model,
        registry,
        resolver,
        redactor,
        persistent_store,
    })
    .await?;

    let has_static_err = summary
        .diagnostics
        .iter()
        .any(|d| d.severity == DiagnosticSeverity::Error);

    if summary.results.is_empty() && !has_static_err {
        if json {
            println!("[]");
        } else if let Some(wf) = workflow {
            println!("No test cases for {wf}");
        } else {
            println!("No test cases found");
        }
        return Ok(());
    }

    if json {
        let formatted = serde_json::to_string_pretty(&summary.results).map_err(|e| e.to_string())?;
        println!("{formatted}");
        if has_static_err {
            for d in &summary.diagnostics {
                if d.severity == DiagnosticSeverity::Error {
                    eprintln!("ERR {} [{}] {}", d.file_name, d.code, d.message);
                }
            }
        }
        if summary.failed > 0 || has_static_err {
            std::process::exit(1);
        }
        return Ok(());
    }

    if summary.results.is_empty() && has_static_err {
        for d in &summary.diagnostics {
            if d.severity == DiagnosticSeverity::Error {
                eprintln!("ERR {} [{}] {}", d.file_name, d.code, d.message);
            }
        }
        return Err("workflow test static validation failed".to_string());
    }

    for res in &summary.results {
        if res.passed {
            println!("✓ {} :: {} ({}ms)", res.workflow, res.case_name, res.duration_ms);
        } else {
            let first_failure = res
                .failures
                .first()
                .map(String::as_str)
                .unwrap_or("test failed");
            println!("✗ {} :: {} — {}", res.workflow, res.case_name, first_failure);
        }
    }

    if summary.failed > 0 || has_static_err {
        Err(format!("{} test case(s) failed", summary.failed.max(1)))
    } else {
        Ok(())
    }
}

async fn cmd_sessions(
    workspace: Option<String>,
    status: Option<String>,
    limit: usize,
) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let store = TursoStore::open(&marklet_home.join("state.db")).await?;
    let list = store
        .list_session_summaries(workspace.as_deref(), status.as_deref(), None, limit)
        .await?;
    println!(
        "{:<18} {:<16} {:<16} {:<10} {:<6} {}",
        "SESSION", "TRACE", "WORKFLOW", "STATUS", "RUNS", "INPUT"
    );
    for s in list {
        println!(
            "{:<18} {:<16} {:<16} {:<10} {:<6} {}",
            s.session_id,
            s.latest_trace_id,
            s.workflow_name,
            s.status.as_str(),
            s.run_count,
            s.input_preview
        );
    }
    Ok(())
}

async fn cmd_trace(trace_id: &str) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let store = TursoStore::open(&marklet_home.join("state.db")).await?;
    let detail = store
        .get_run_detail(trace_id)
        .await?
        .ok_or_else(|| format!("trace `{trace_id}` not found"))?;
    println!("{}", serde_json::to_string_pretty(&detail).unwrap());
    Ok(())
}

async fn cmd_approve(
    approval_id: &str,
    approved: bool,
    reason: Option<String>,
    args: Option<String>,
) -> Result<(), String> {
    let edited_args: Option<serde_json::Value> = match args {
        Some(raw) => Some(
            serde_json::from_str(&raw)
                .map_err(|e| format!("invalid JSON for --args: {e}"))?,
        ),
        None => None,
    };
    let marklet_home = default_marklet_home();
    let daemon = discover_healthy_daemon(&marklet_home)
        .await
        .ok_or_else(|| "no running marklet daemon found".to_string())?;
    let resp = reqwest::Client::new()
        .post(format!("{}/api/v1/approvals/{}/decide", daemon.url, approval_id))
        .json(&json!({
            "approved": approved,
            "reason": reason,
            "decided_by": "cli-approve",
            "edited_args": edited_args
        }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(text);
    }
    println!("Updated approval {approval_id} (approved={approved})");
    Ok(())
}

async fn cmd_human_input(request_id: &str, raw_json: &str) -> Result<(), String> {
    let values: serde_json::Value =
        serde_json::from_str(raw_json).map_err(|e| format!("invalid JSON for --json: {e}"))?;
    let marklet_home = default_marklet_home();
    let daemon = discover_healthy_daemon(&marklet_home)
        .await
        .ok_or_else(|| "no running marklet daemon found".to_string())?;
    let resp = reqwest::Client::new()
        .post(format!(
            "{}/api/v1/human-inputs/{}/submit",
            daemon.url, request_id
        ))
        .json(&json!({ "values": values }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(text);
    }
    println!("Submitted human input {request_id}");
    Ok(())
}

fn cmd_migrate_jobs(workspace: Option<PathBuf>) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let ws_dir = if let Some(p) = workspace {
        p
    } else {
        let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
        if cwd.join("workflows").exists() || cwd.join("config").exists() {
            cwd
        } else {
            marklet_home.join("workspaces").join("starter")
        }
    };
    let report = migrate_scheduled_jobs(&ws_dir)?;
    if report.skipped_empty {
        println!("No legacy scheduled jobs found in `{}`.", ws_dir.display());
    } else {
        println!(
            "Migrated {} job(s) -> workflows: {}; tools file: {}",
            report.migrated_jobs.len(),
            report.created_workflows.join(", "),
            report.updated_tools_file.as_deref().unwrap_or("(none)")
        );
    }
    Ok(())
}
