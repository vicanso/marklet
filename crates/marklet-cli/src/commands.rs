use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use marklet_core::config::actors::{
    load_actors_yaml, validate_actors_diagnostics, ActorsYamlFile, ACTORS_YAML_REL_PATH,
};
use marklet_core::config::connections::{
    load_connections_yaml, validate_connections_diagnostics_with_models, ConnectionKind,
    ConnectionsYamlFile,
};
use marklet_core::config::models::{
    load_default_model_for_workspace, load_models_for_workspace, validate_default_model_is_chat,
};
use marklet_core::config::networks::{load_networks_file, GLOBAL_NETWORKS_REL_PATH};
use marklet_core::config::schedules::{check_deprecated_scheduled_jobs, migrate_scheduled_jobs};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::schema::{builtin_config_schemas, get_config_schema};
use marklet_core::config::tools::{
    load_tools_for_workspace, validate_tools_diagnostics_with_connections, ToolType, TsRuntime,
};
use marklet_core::config::workflow::{
    collect_workspace_workflow_names_and_contracts, parse_workflow_markdown,
    validate_workflow_with_options, DiagnosticSeverity, WorkflowValidationOptions,
};
use marklet_core::config::workspace::{load_workspace_config_file, validate_workspace_config};
use marklet_core::evals::validate_workspace_eval_files;
use marklet_core::panels::discover_workspace_panels;
use marklet_core::registry::ts::{
    check_sandbox_bundle_syntax, detect_ts_host_runtime, load_ts_source,
};
use marklet_core::registry::ts_modules::{resolve_sandbox_bundle, TsEntry};
use marklet_core::registry::connections::knowledge::{reindex_connection, IndexStatus};
use marklet_core::registry::ts_types::write_marklet_env_dts;
use marklet_core::registry::ToolRegistry;
use marklet_core::store::pack::{export_workspace_pack, import_workspace_pack, load_workspace_pack};
use marklet_core::store::starter::default_marklet_home;
use marklet_core::store::turso::{preview_run_input, RunListFilter, TursoStore, WorkspaceRecord};
use marklet_core::testing::{
    run_workspace_tests, validate_workspace_test_files, RunWorkspaceTestsOptions,
    TestValidationContext,
};
use marklet_daemon::{discover_healthy_daemon, start_http_server, DaemonConfig, DaemonState};
use serde_json::json;

pub(super) fn resolve_cli_workspace_dir(
    marklet_home: &Path,
    workspace: Option<PathBuf>,
    allow_config_fallback: bool,
) -> Result<PathBuf, String> {
    if let Some(p) = workspace {
        return Ok(p);
    }
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    if cwd.join("workflows").exists() || (allow_config_fallback && cwd.join("config").exists()) {
        Ok(cwd)
    } else {
        Ok(marklet_home.join("workspaces").join("starter"))
    }
}

pub(super) async fn cmd_serve(
    host: String,
    port: u16,
    workspace: Option<PathBuf>,
    gateway_host: Option<String>,
    gateway_port: Option<u16>,
    relay_url: Option<String>,
    relay_token: Option<String>,
) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let (gw_cfg, _) = marklet_core::config::gateway::load_gateway_config(&marklet_home)?;
    let state = DaemonState::initialize(DaemonConfig {
        marklet_home: marklet_home.clone(),
        host: host.clone(),
        port,
        approval_timeout_ms: marklet_core::config::workflow::DEFAULT_APPROVAL_TIMEOUT_MS,
    })
    .await?;

    if let Some(ws_path) = workspace {
        let _ = state
            .register_workspace(None, &ws_path.to_string_lossy(), false)
            .await?;
    }

    let (addr, _handle) = start_http_server(state.clone(), &host, port, false).await?;
    println!("Marklet daemon listening at http://{addr}");

    let cli_gw_requested = gateway_host.is_some() || gateway_port.is_some();
    let cfg_gw_enabled = gw_cfg
        .enabled
        .unwrap_or_else(|| gw_cfg.port.is_some() || gw_cfg.host.is_some());
    if cli_gw_requested || cfg_gw_enabled {
        let eff_gw_host = gateway_host
            .or(gw_cfg.host)
            .unwrap_or_else(|| "127.0.0.1".to_string());
        let eff_gw_port = gateway_port
            .or(gw_cfg.port)
            .unwrap_or(marklet_core::config::gateway::DEFAULT_GATEWAY_PORT);
        let (gw_addr, _gw_handle) =
            marklet_daemon::start_gateway_server(state.clone(), &eff_gw_host, eff_gw_port).await?;
        println!("Marklet external gateway listening at http://{gw_addr}");
    }

    let relay_cfg = gw_cfg.relay.unwrap_or_default();
    let eff_relay_url = relay_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            if relay_cfg.enabled.unwrap_or(true) {
                relay_cfg
                    .url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
            } else {
                None
            }
        });
    if let Some(r_url) = eff_relay_url {
        let resolver = SecretResolver::new(marklet_home.clone(), None);
        let redactor = SecretRedactor::new();
        let raw_tok = relay_token
            .or(relay_cfg.token)
            .or_else(|| std::env::var("MARKLET_RELAY_DAEMON_TOKEN").ok())
            .ok_or_else(|| {
                "relay connection configured without a token (pass --relay-token, set gateway.yaml relay.token, or set MARKLET_RELAY_DAEMON_TOKEN)".to_string()
            })?;
        let resolved_tok = resolver
            .resolve_secret_ref(&raw_tok, &redactor)
            .map_err(|e| format!("failed to resolve relay token: {e}"))?;
        let stop_tok = tokio_util::sync::CancellationToken::new();
        {
            let mut guard = state.relay_stop.write().await;
            *guard = Some(stop_tok.clone());
        }
        let conn_cfg = marklet_daemon::RelayConnectorConfig {
            relay_url: r_url.clone(),
            relay_token: resolved_tok,
            peer_id: relay_cfg
                .peer_id
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "default".to_string()),
            heartbeat_interval: std::time::Duration::from_millis(
                relay_cfg.heartbeat_interval_ms.unwrap_or(10_000),
            ),
            reconnect_interval: std::time::Duration::from_millis(
                relay_cfg.reconnect_interval_ms.unwrap_or(2_000),
            ),
            inbox_poll_interval: std::time::Duration::from_millis(
                relay_cfg.inbox_poll_interval_ms.unwrap_or(2_000),
            ),
        };
        let _relay_handle = marklet_daemon::start_relay_connector(state.clone(), conn_cfg, stop_tok);
        println!("Marklet outbound relay connector active -> {r_url}");
    }

    println!("State DB: {}", marklet_home.join("state.db").display());

    tokio::signal::ctrl_c().await.map_err(|e| e.to_string())?;
    state.shutdown().await;
    let _ = std::fs::remove_file(marklet_home.join("daemon.json"));
    Ok(())
}

pub(super) async fn cmd_relay(
    host: String,
    port: u16,
    config_path: Option<PathBuf>,
    daemon_token: Option<String>,
    task_ttl: Option<String>,
    heartbeat_timeout: Option<String>,
) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let resolver = SecretResolver::new(marklet_home, None);
    let redactor = SecretRedactor::new();

    let yaml_cfg = if let Some(path) = config_path {
        let raw = std::fs::read_to_string(&path)
            .map_err(|e| format!("failed to read relay config `{}`: {e}", path.display()))?;
        marklet_core::config::gateway::parse_relay_yaml(&raw, &path.display().to_string())?
    } else {
        Default::default()
    };

    let mut daemon_tokens = Vec::new();
    for raw_tok in yaml_cfg.daemon_tokens {
        let resolved = resolver
            .resolve_secret_ref(&raw_tok, &redactor)
            .map_err(|e| format!("failed to resolve relay daemon token: {e}"))?;
        if !resolved.trim().is_empty() {
            daemon_tokens.push(resolved);
        }
    }
    if let Some(cli_tok) = daemon_token
        .or_else(|| std::env::var("MARKLET_RELAY_DAEMON_TOKEN").ok())
        .filter(|s| !s.trim().is_empty())
    {
        let resolved = resolver
            .resolve_secret_ref(&cli_tok, &redactor)
            .map_err(|e| format!("failed to resolve --daemon-token: {e}"))?;
        if !resolved.trim().is_empty() {
            daemon_tokens.push(resolved);
        }
    }
    let generated_daemon_token = if daemon_tokens.is_empty() {
        let tok = format!("rlytok_{}", uuid::Uuid::new_v4().simple());
        daemon_tokens.push(tok.clone());
        Some(tok)
    } else {
        None
    };

    let mut caller_tokens = Vec::new();
    for entry in yaml_cfg.caller_tokens {
        if !entry.enabled {
            continue;
        }
        let actor = marklet_core::config::gateway::parse_gateway_actor(&entry)?;
        let secret = resolver
            .resolve_secret_ref(&entry.token, &redactor)
            .map_err(|e| format!("failed to resolve relay caller token: {e}"))?;
        caller_tokens.push(marklet_daemon::RelayCallerToken::from_secret(
            actor, &secret,
        )?);
    }

    let eff_ttl_ms = match task_ttl.or(yaml_cfg.task_ttl) {
        Some(raw) => marklet_core::config::workflow::parse_duration_ms(
            &raw,
            50,
            30 * 86_400_000,
        )?
        .1,
        None => marklet_core::config::gateway::DEFAULT_RELAY_TASK_TTL_MS,
    };
    let eff_hb_ms = match heartbeat_timeout.or(yaml_cfg.heartbeat_timeout) {
        Some(raw) => marklet_core::config::workflow::parse_duration_ms(&raw, 100, 3_600_000)?.1,
        None => marklet_core::config::gateway::DEFAULT_RELAY_HEARTBEAT_TIMEOUT_MS,
    };

    let eff_host = if host != "127.0.0.1" {
        host
    } else {
        yaml_cfg.host.unwrap_or(host)
    };
    let eff_port = if port != marklet_core::config::gateway::DEFAULT_RELAY_PORT {
        port
    } else {
        yaml_cfg.port.unwrap_or(port)
    };

    let (bound_addr, relay_state, _handle) = marklet_daemon::start_relay_server(
        marklet_daemon::RelayConfig {
            host: eff_host,
            port: eff_port,
            daemon_tokens,
            caller_tokens,
            task_ttl_ms: eff_ttl_ms,
            heartbeat_timeout_ms: eff_hb_ms,
            agent_name: yaml_cfg.agent_name,
            agent_version: yaml_cfg.agent_version,
            agent_description: yaml_cfg.agent_description,
            public_url: yaml_cfg.public_url,
        },
    )
    .await?;

    println!("Marklet store-and-forward Relay listening at http://{bound_addr}");
    if let Some(tok) = generated_daemon_token {
        println!("Generated daemon enrollment token (pass via --relay-token or MARKLET_RELAY_DAEMON_TOKEN): {tok}");
    }

    tokio::signal::ctrl_c().await.map_err(|e| e.to_string())?;
    relay_state.shutdown().await;
    Ok(())
}

pub(super) fn cmd_types(workspace: Option<PathBuf>) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let ws_dir = resolve_cli_workspace_dir(&marklet_home, workspace, true)?;
    if !ws_dir.exists() {
        return Err(format!("Workspace `{}` does not exist", ws_dir.display()));
    }
    let out_path = write_marklet_env_dts(&ws_dir)?;
    println!("Generated {}", out_path.display());
    let panel_dts = ws_dir.join("panels").join("marklet-panel.d.ts");
    if panel_dts.exists() {
        println!("Generated {}", panel_dts.display());
    }
    Ok(())
}

pub(super) async fn cmd_check(workspace: Option<PathBuf>) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let ws_dir = resolve_cli_workspace_dir(&marklet_home, workspace, false)?;

    let tools_file = load_tools_for_workspace(Some(&marklet_home), &ws_dir).map_err(|e| e.to_string())?;
    let models = load_models_for_workspace(&marklet_home, Some(&ws_dir)).map_err(|e| e.to_string())?;
    let default_model = load_default_model_for_workspace(&marklet_home, Some(&ws_dir))
        .map_err(|e| e.to_string())?;
    let resolver = SecretResolver::new(marklet_home.clone(), Some(&ws_dir));
    let redactor = SecretRedactor::new();
    let registry = ToolRegistry::new(ws_dir.clone());
    registry.attach_marklet_home(marklet_home.clone()).await;
    registry
        .reload(&ws_dir, &tools_file, &resolver, &redactor)
        .await;
    registry.attach_models(models.clone()).await;

    let reg_tools = registry.registered_names().await;
    let approval_tools = registry.approval_gated_names().await;
    let unapproved_host_se = registry.unapproved_host_side_effect_names().await;
    let side_effect_tools = registry.side_effect_names().await;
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
    let configured_networks: HashSet<String> = match load_networks_file(&marklet_home) {
        Ok((file, _)) => file.networks.keys().cloned().collect(),
        Err(err) => {
            total_errors += 1;
            println!("ERR {GLOBAL_NETWORKS_REL_PATH} [INVALID_NETWORKS_CONFIG] {err}");
            HashSet::new()
        }
    };
    match load_workspace_config_file(&ws_dir) {
        Err(err) => {
            total_errors += 1;
            println!("ERR config/workspace.yaml [INVALID_WORKSPACE_CONFIG] {err}");
        }
        Ok(ws_cfg_file) => {
            for d in validate_workspace_config(&ws_cfg_file) {
                let tag = match d.severity {
                    DiagnosticSeverity::Error => {
                        total_errors += 1;
                        "ERR"
                    }
                    DiagnosticSeverity::Warning => "WRN",
                    DiagnosticSeverity::Info => "INF",
                };
                println!("{tag} config/workspace.yaml [{}] {}", d.code, d.message);
            }
        }
    }

    let connections_file = match load_connections_yaml(&ws_dir) {
        Err(err) => {
            total_errors += 1;
            println!("ERR config/connections.yaml [INVALID_CONNECTION] {err}");
            ConnectionsYamlFile::default()
        }
        Ok(cf) => {
            let mcp_set: std::collections::BTreeSet<String> =
                configured_mcp.iter().cloned().collect();
            for d in validate_connections_diagnostics_with_models(&cf, &ws_dir, &mcp_set, Some(&models)) {
                let tag = match d.severity {
                    DiagnosticSeverity::Error => {
                        total_errors += 1;
                        "ERR"
                    }
                    DiagnosticSeverity::Warning => "WRN",
                    DiagnosticSeverity::Info => "INF",
                };
                let file_label = d
                    .source_file
                    .as_deref()
                    .unwrap_or("config/connections.yaml");
                println!("{tag} {file_label} [{}] {}", d.code, d.message);
            }
            cf
        }
    };

    let actors_file = match load_actors_yaml(&ws_dir) {
        Err(err) => {
            total_errors += 1;
            println!("ERR {ACTORS_YAML_REL_PATH} [INVALID_ACTORS_CONFIG] {err}");
            ActorsYamlFile::default()
        }
        Ok(af) => {
            for d in validate_actors_diagnostics(&af) {
                let tag = match d.severity {
                    DiagnosticSeverity::Error => {
                        total_errors += 1;
                        "ERR"
                    }
                    DiagnosticSeverity::Warning => "WRN",
                    DiagnosticSeverity::Info => "INF",
                };
                println!("{tag} {ACTORS_YAML_REL_PATH} [{}] {}", d.code, d.message);
            }
            af
        }
    };

    for d in validate_tools_diagnostics_with_connections(&tools_file, &connections_file) {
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
        } else if let Some(msg) = validate_default_model_is_chat(Some(dm), &models) {
            total_errors += 1;
            println!("ERR models.yaml [INVALID_DEFAULT_MODEL_KIND] {msg}");
        }
    }
    let mut warned_missing_host_rt = false;
    for tool in &tools_file.tools {
        if tool.tool_type != ToolType::Ts {
            continue;
        }
        match tool.runtime.unwrap_or_default() {
            TsRuntime::Sandbox => {
                let code_opt = tool.code.as_deref().map(str::trim).filter(|s| !s.is_empty());
                let entry = if let Some(code) = code_opt {
                    TsEntry::Inline { code }
                } else {
                    if let Err(err) = load_ts_source(tool, &ws_dir) {
                        total_errors += 1;
                        println!("ERR tools.yaml [TS_SCRIPT_MISSING] `{}`: {err}", tool.name);
                        continue;
                    }
                    TsEntry::Script {
                        rel_path: tool.script.as_deref().unwrap_or(""),
                    }
                };
                let script_root = if tool
                    .source_file
                    .as_deref()
                    .is_some_and(|s| s.starts_with("global:"))
                {
                    &marklet_home
                } else {
                    &ws_dir
                };
                match resolve_sandbox_bundle(&tool.name, script_root, entry) {
                    Err(issue) => {
                        total_errors += 1;
                        println!("ERR tools.yaml [{}] {}", issue.code, issue.message);
                    }
                    Ok(bundle) => {
                        if let Err(err) = check_sandbox_bundle_syntax(&bundle) {
                            total_errors += 1;
                            println!("ERR tools.yaml [TS_SANDBOX_SYNTAX] `{}`: {err}", tool.name);
                        }
                    }
                }
            }
            TsRuntime::Host => {
                if let Err(err) = load_ts_source(tool, &ws_dir) {
                    total_errors += 1;
                    println!("ERR tools.yaml [TS_SCRIPT_MISSING] `{}`: {err}", tool.name);
                    continue;
                }
                if !warned_missing_host_rt {
                    if let Err(err) = detect_ts_host_runtime() {
                        warned_missing_host_rt = true;
                        println!("WRN tools.yaml [TS_HOST_RUNTIME_MISSING] `{}`: {err}", tool.name);
                    }
                }
            }
        }
    }

    let wf_dir = ws_dir.join("workflows");
    let (avail_wfs, wf_contracts) = collect_workspace_workflow_names_and_contracts(&wf_dir);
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
                        unapproved_host_side_effect_tools: Some(&unapproved_host_se),
                        registered_models: Some(&reg_models),
                        model_configs: Some(&models),
                        default_model: default_model.as_deref(),
                        available_workflows: Some(&avail_wfs),
                        configured_mcp_servers: Some(&configured_mcp),
                        workflow_contracts: Some(&wf_contracts),
                        tool_output_schemas: Some(&tool_output_schemas),
                        workspace_dir: Some(&ws_dir),
                        marklet_home: Some(&marklet_home),
                        connections: Some(&connections_file.connections),
                        actors: Some(&actors_file),
                        configured_networks: Some(&configured_networks),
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
            side_effect_tools: &side_effect_tools,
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

    let (_, eval_diags) = validate_workspace_eval_files(
        &ws_dir,
        None,
        Some((&models, default_model.as_deref())),
    )?;
    for d in eval_diags {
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

    let (panel_bundles, panel_diags) = discover_workspace_panels(&ws_dir, &connections_file);
    let mut panel_errors = std::collections::HashSet::new();
    for d in panel_diags {
        let tag = match d.severity {
            DiagnosticSeverity::Error => {
                total_errors += 1;
                panel_errors.insert(d.panel_name.clone());
                "ERR"
            }
            DiagnosticSeverity::Warning => "WRN",
            DiagnosticSeverity::Info => "INF",
        };
        println!("{tag} {} [{}] {}", d.file_name, d.code, d.message);
    }
    for bundle in panel_bundles {
        if !panel_errors.contains(&bundle.meta.name) {
            println!("OK  {} (panel: {})", bundle.meta.file_name, bundle.meta.title);
        }
    }

    if total_errors > 0 {
        Err(format!("check failed with {total_errors} error(s)"))
    } else {
        println!("All workflows and configs passed static checks.");
        Ok(())
    }
}

pub(super) async fn cmd_test(
    workflow: Option<String>,
    workspace: Option<PathBuf>,
    case: Option<String>,
    json: bool,
) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let ws_dir = resolve_cli_workspace_dir(&marklet_home, workspace, false)?;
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
            id: format!(
                "cli-test-{}",
                &uuid::Uuid::new_v4().simple().to_string()[..6]
            ),
            name: ws_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("workspace")
                .to_string(),
            path: canon,
            created_at: String::new(),
        },
    };

    let tools_file =
        load_tools_for_workspace(Some(&marklet_home), &ws_path).map_err(|e| e.to_string())?;
    let models =
        load_models_for_workspace(&marklet_home, Some(&ws_path)).map_err(|e| e.to_string())?;
    let default_model = load_default_model_for_workspace(&marklet_home, Some(&ws_path))
        .map_err(|e| e.to_string())?;
    let resolver = Arc::new(SecretResolver::new(marklet_home.clone(), Some(&ws_path)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::new(ws_path.clone()));
    registry
        .attach_store(ws_rec.id.clone(), persistent_store.clone())
        .await;
    registry.attach_marklet_home(marklet_home).await;
    registry
        .reload(&ws_path, &tools_file, &resolver, &redactor)
        .await;
    registry.attach_models(models.clone()).await;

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

async fn resolve_workspace_filter_id(
    store: &TursoStore,
    workspace: Option<String>,
) -> Result<Option<String>, String> {
    let Some(raw) = workspace
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    if raw == "all" {
        return Ok(None);
    }
    if let Some(ws) = store.get_workspace(&raw).await? {
        return Ok(Some(ws.id));
    }
    let p = Path::new(&raw);
    if p.exists() {
        let canon = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        if let Some(ws) = store
            .get_workspace_by_path(&canon.to_string_lossy())
            .await?
        {
            return Ok(Some(ws.id));
        }
    }
    Ok(Some(raw))
}

pub(super) async fn cmd_runs(
    workspace: Option<String>,
    status: Option<String>,
    origin: Option<String>,
    include_debug: bool,
    limit: usize,
) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let store = TursoStore::open(&marklet_home.join("state.db")).await?;
    let ws_id = resolve_workspace_filter_id(&store, workspace).await?;
    let list = store
        .list_runs_with_filter(&RunListFilter {
            workspace_id: ws_id.as_deref(),
            status: status.as_deref(),
            origin: origin.as_deref(),
            include_debug,
            top_level: true,
            limit,
            ..Default::default()
        })
        .await?;
    println!(
        "{:<18} {:<18} {:<14} {:<12} {:<8} {}",
        "TRACE", "WORKFLOW", "ORIGIN", "STATUS", "TOKENS", "INPUT"
    );
    for r in list {
        println!(
            "{:<18} {:<18} {:<14} {:<12} {:<8} {}",
            r.trace_id,
            r.workflow_name,
            r.origin.kind,
            r.status.as_str(),
            r.total_tokens.total_tokens,
            preview_run_input(&r.input_json)
        );
    }
    Ok(())
}

pub(super) async fn cmd_sessions(
    workspace: Option<String>,
    status: Option<String>,
    origin: Option<String>,
    include_debug: bool,
    limit: usize,
) -> Result<(), String> {
    eprintln!("warning: 'marklet sessions' is deprecated; use 'marklet runs' instead.");
    cmd_runs(workspace, status, origin, include_debug, limit).await
}

pub(super) async fn cmd_trace(trace_id: &str) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let store = TursoStore::open(&marklet_home.join("state.db")).await?;
    let detail = store
        .get_run_detail(trace_id)
        .await?
        .ok_or_else(|| format!("trace `{trace_id}` not found"))?;
    println!("{}", serde_json::to_string_pretty(&detail).unwrap());
    Ok(())
}

pub(super) async fn cmd_approve(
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

pub(super) async fn cmd_human_input(request_id: &str, raw_json: &str) -> Result<(), String> {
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

pub(super) fn cmd_migrate_jobs(workspace: Option<PathBuf>) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let ws_dir = resolve_cli_workspace_dir(&marklet_home, workspace, true)?;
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

pub(super) async fn cmd_index(
    connection: Option<String>,
    workspace: Option<PathBuf>,
) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let raw_ws = resolve_cli_workspace_dir(&marklet_home, workspace, true)?;
    if !raw_ws.exists() {
        return Err(format!("Workspace `{}` does not exist", raw_ws.display()));
    }
    let ws_dir = raw_ws.canonicalize().unwrap_or(raw_ws);
    let canon = ws_dir.to_string_lossy().to_string();

    let connections_file = load_connections_yaml(&ws_dir)?;
    let targets: Vec<_> = match connection.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(target) => {
            let conn = connections_file
                .connections
                .iter()
                .find(|c| c.name == target)
                .ok_or_else(|| {
                    format!("connection `{target}` not found in config/connections.yaml")
                })?;
            if conn.kind != ConnectionKind::Knowledge {
                return Err(format!(
                    "connection `{target}` is `{}` (expected `knowledge`)",
                    conn.kind.as_str()
                ));
            }
            vec![conn.clone()]
        }
        None => connections_file
            .connections
            .iter()
            .filter(|c| c.kind == ConnectionKind::Knowledge)
            .cloned()
            .collect(),
    };

    if targets.is_empty() {
        println!(
            "No knowledge connections configured in {}.",
            ws_dir.display()
        );
        return Ok(());
    }

    if let Some(daemon) = discover_healthy_daemon(&marklet_home).await {
        let client = reqwest::Client::new();
        let list: Vec<serde_json::Value> = client
            .get(format!("{}/api/v1/workspaces", daemon.url))
            .send()
            .await
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        let ws_id = if let Some(found) = list
            .iter()
            .find(|w| w["path"].as_str() == Some(canon.as_str()))
        {
            found["id"]
                .as_str()
                .ok_or_else(|| "daemon returned workspace without id".to_string())?
                .to_string()
        } else {
            let reg: serde_json::Value = client
                .post(format!("{}/api/v1/workspaces", daemon.url))
                .json(&json!({ "path": canon, "seed_if_empty": false }))
                .send()
                .await
                .map_err(|e| e.to_string())?
                .json()
                .await
                .map_err(|e| e.to_string())?;
            reg["workspace"]["id"]
                .as_str()
                .ok_or_else(|| format!("failed to register workspace `{}` with daemon", ws_dir.display()))?
                .to_string()
        };

        for conn in &targets {
            let resp = client
                .post(format!(
                    "{}/api/v1/workspaces/{}/connections/{}/reindex",
                    daemon.url, ws_id, conn.name
                ))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if !resp.status().is_success() {
                let txt = resp.text().await.unwrap_or_default();
                return Err(format!("daemon reindex failed for `{}`: {txt}", conn.name));
            }
            let status: IndexStatus = resp.json().await.map_err(|e| e.to_string())?;
            print_index_summary(&conn.name, &status);
        }
        return Ok(());
    }

    std::fs::create_dir_all(&marklet_home).map_err(|e| e.to_string())?;
    let store = Arc::new(TursoStore::open(&marklet_home.join("state.db")).await?);
    let ws_id = if let Some(existing) = store.get_workspace_by_path(&canon).await? {
        existing.id
    } else {
        let rec = WorkspaceRecord {
            id: format!("cli-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]),
            name: ws_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("workspace")
                .to_string(),
            path: canon,
            created_at: String::new(),
        };
        store.upsert_workspace(&rec).await?;
        rec.id
    };
    let models = load_models_for_workspace(&marklet_home, Some(&ws_dir)).map_err(|e| e.to_string())?;
    let resolver = SecretResolver::new(marklet_home.clone(), Some(&ws_dir));
    let redactor = SecretRedactor::new();

    for conn in &targets {
        let status = reindex_connection(
            &marklet_home,
            &ws_id,
            &ws_dir,
            conn,
            &models,
            &resolver,
            &redactor,
        )
        .await?;
        print_index_summary(&conn.name, &status);
    }
    Ok(())
}

fn print_index_summary(conn_name: &str, status: &IndexStatus) {
    println!(
        "Indexed `{conn_name}`: state={}, docs={}, chunks={}, failures={}",
        status.state,
        status.doc_count,
        status.chunk_count,
        status.failures.len()
    );
    for failure in &status.failures {
        eprintln!("  failure [{}]: {}", failure.path, failure.error);
    }
}

pub(super) fn cmd_schema(target: Option<String>, out: Option<PathBuf>) -> Result<(), String> {
    let entries: Vec<(&'static str, serde_json::Value)> = match target.as_deref() {
        Some(t) => {
            let (fname, schema) = get_config_schema(t).ok_or_else(|| {
                format!(
                    "unknown schema target `{t}`; expected one of: workspace, models, connections, tools, workflow"
                )
            })?;
            vec![(fname, schema)]
        }
        None => builtin_config_schemas().into_iter().collect(),
    };

    if let Some(out_dir) = out {
        std::fs::create_dir_all(&out_dir)
            .map_err(|e| format!("failed to create `{}`: {e}", out_dir.display()))?;
        for (fname, schema) in entries {
            let dest = out_dir.join(fname);
            let pretty = serde_json::to_string_pretty(&schema).map_err(|e| e.to_string())?;
            std::fs::write(&dest, format!("{pretty}\n"))
                .map_err(|e| format!("failed to write `{}`: {e}", dest.display()))?;
            println!("Wrote {}", dest.display());
        }
        return Ok(());
    }

    if entries.len() == 1 {
        println!("{}", serde_json::to_string_pretty(&entries[0].1).map_err(|e| e.to_string())?);
    } else {
        let mut bundle = serde_json::Map::new();
        for (fname, schema) in entries {
            bundle.insert(fname.to_string(), schema);
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::Value::Object(bundle))
                .map_err(|e| e.to_string())?
        );
    }
    Ok(())
}

pub(super) fn cmd_export(workspace: Option<PathBuf>, out: PathBuf) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let ws_dir = resolve_cli_workspace_dir(&marklet_home, workspace, true)?;
    let pack = export_workspace_pack(&ws_dir, &out)?;
    println!(
        "Exported `{}` ({} files, sha256={}) -> {}",
        pack.name,
        pack.files.len(),
        pack.sha256,
        out.display()
    );
    if !pack.required_secrets.is_empty() {
        println!("Required secrets: {}", pack.required_secrets.join(", "));
    }
    if !pack.required_bins.is_empty() {
        println!("Required binaries: {}", pack.required_bins.join(", "));
    }
    Ok(())
}

pub(super) async fn cmd_import(
    pack_path: PathBuf,
    into: Option<PathBuf>,
    name: Option<String>,
    force: bool,
    no_register: bool,
) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let preview = load_workspace_pack(&pack_path)?;
    let display_name = name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&preview.name)
        .to_string();
    let target_dir = match into {
        Some(p) => p,
        None => {
            let slug: String = display_name
                .to_ascii_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect::<String>()
                .trim_matches('-')
                .to_string();
            let folder = if slug.is_empty() { "imported" } else { slug.as_str() };
            marklet_home.join("workspaces").join(folder)
        }
    };

    let report = import_workspace_pack(&pack_path, &target_dir, &marklet_home, force)?;
    let canon = report
        .target_dir
        .canonicalize()
        .unwrap_or_else(|_| report.target_dir.clone())
        .to_string_lossy()
        .to_string();

    if !no_register {
        if let Some(daemon) = discover_healthy_daemon(&marklet_home).await {
            let client = reqwest::Client::new();
            let resp = client
                .post(format!("{}/api/v1/workspaces", daemon.url))
                .json(&json!({
                    "name": display_name,
                    "path": canon,
                    "seed_if_empty": false
                }))
                .send()
                .await
                .map_err(|e| format!("failed to register workspace with daemon: {e}"))?;
            if !resp.status().is_success() {
                let txt = resp.text().await.unwrap_or_default();
                return Err(format!("daemon failed to register workspace: {txt}"));
            }
        } else {
            std::fs::create_dir_all(&marklet_home).map_err(|e| e.to_string())?;
            let store = TursoStore::open(&marklet_home.join("state.db")).await?;
            if store.get_workspace_by_path(&canon).await?.is_none() {
                let slug: String = display_name
                    .to_ascii_lowercase()
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                    .collect::<String>()
                    .trim_matches('-')
                    .to_string();
                let prefix = if slug.is_empty() { "ws" } else { slug.as_str() };
                let id = format!("{prefix}-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
                let rec = WorkspaceRecord {
                    id,
                    name: display_name.clone(),
                    path: canon.clone(),
                    created_at: chrono::Utc::now().to_rfc3339(),
                };
                store.upsert_workspace(&rec).await?;
            }
        }
    }

    println!(
        "Imported `{}` ({} files) into {}",
        display_name,
        report.pack.files.len(),
        report.target_dir.display()
    );
    if !report.missing_secrets.is_empty() {
        println!(
            "Missing secrets (configure in workspace .env or Settings): {}",
            report.missing_secrets.join(", ")
        );
    }
    if !report.missing_bins.is_empty() {
        println!(
            "Missing CLI binaries (install on PATH): {}",
            report.missing_bins.join(", ")
        );
    }
    Ok(())
}

fn print_identity_output(
    identity: &marklet_core::config::identity::NodeIdentity,
    effective_agent_id: &str,
    marklet_home: &Path,
    json_out: bool,
) -> Result<(), String> {
    let dir = marklet_core::config::identity::identity_dir(marklet_home);
    if json_out {
        let payload = json!({
            "agent_id": effective_agent_id,
            "identity_agent_id": identity.agent_id(),
            "public_key": identity.public_key_b64(),
            "fingerprint": identity.fingerprint(),
            "created_at": identity.created_at(),
            "identity_dir": dir.to_string_lossy().to_string(),
        });
        let encoded = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
        println!("{encoded}");
    } else {
        println!("agent_id: {effective_agent_id}");
        if effective_agent_id != identity.agent_id() {
            println!("identity_agent_id: {}", identity.agent_id());
        }
        println!("public_key: {}", identity.public_key_b64());
        println!("fingerprint: {}", identity.fingerprint());
        println!("created_at: {}", identity.created_at());
        println!("identity_dir: {}", dir.display());
    }
    Ok(())
}

pub(super) fn cmd_identity_init(
    agent_id: Option<String>,
    force: bool,
    json_out: bool,
) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let identity = marklet_core::config::identity::init_or_rotate_identity(
        &marklet_home,
        agent_id.as_deref(),
        force,
    )?;
    print_identity_output(&identity, identity.agent_id(), &marklet_home, json_out)
}

pub(super) fn cmd_identity_show(json_out: bool) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let identity = marklet_core::config::identity::load_identity(&marklet_home)?.ok_or_else(|| {
        format!(
            "node identity not initialized in `{}`; run `marklet identity init`",
            marklet_core::config::identity::identity_dir(&marklet_home).display()
        )
    })?;
    let resolver = SecretResolver::new(marklet_home.clone(), None);
    let redactor = SecretRedactor::new();
    let (gw_cfg, _) =
        marklet_core::config::gateway::load_gateway_runtime(&marklet_home, &resolver, &redactor);
    let effective_agent_id =
        marklet_core::config::identity::validate_agent_id(gw_cfg.effective_agent_id(&identity))
            .unwrap_or_else(|_| identity.agent_id().to_string());
    print_identity_output(&identity, &effective_agent_id, &marklet_home, json_out)
}
