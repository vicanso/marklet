use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use serde_json::Value;

use crate::config::actors::{load_actors_yaml, ActorsYamlFile};
use crate::config::connections::{load_connections_yaml, ConnectionConfig};
use crate::config::models::{
    load_models_for_workspace, validate_default_model_is_chat, ModelConfig, ModelKind,
};
use crate::config::tools::{load_tools_for_workspace, unapproved_host_side_effect_names};
use crate::registry::connections::derive_connection_tools;

use super::diag_sink::WorkflowDiagSink;
use super::types::{
    DiagnosticQuickFix, ParsedWorkflow, WorkflowDiagnostic, BRANCH_EMPTY_CASE,
    BRANCH_NON_EMPTY_CASE,
};
use super::validate_actors::{validate_allowed_actors, validate_triggers};
use super::validate_graph::validate_workflow_graph;
use super::validate_published::validate_published_workflow;
use super::validate_steps::validate_steps_matrix_and_targets;

#[derive(Default, Clone, Copy)]
pub struct WorkflowValidationOptions<'a> {
    pub registered_tools: Option<&'a HashSet<String>>,
    pub approval_gated_tools: Option<&'a HashSet<String>>,
    pub unapproved_host_side_effect_tools: Option<&'a HashSet<String>>,
    pub registered_models: Option<&'a HashSet<String>>,
    pub model_configs: Option<&'a BTreeMap<String, ModelConfig>>,
    pub default_model: Option<&'a str>,
    pub available_workflows: Option<&'a HashSet<String>>,
    pub configured_mcp_servers: Option<&'a HashSet<String>>,
    pub configured_a2a_peers: Option<&'a HashSet<String>>,
    pub workflow_contracts: Option<&'a HashMap<String, ParsedWorkflow>>,
    pub tool_output_schemas: Option<&'a HashMap<String, Value>>,
    pub workspace_dir: Option<&'a Path>,
    pub marklet_home: Option<&'a Path>,
    pub connections: Option<&'a [ConnectionConfig]>,
    pub actors: Option<&'a ActorsYamlFile>,
    pub configured_networks: Option<&'a HashSet<String>>,
}

pub(super) fn is_offline_configured_mcp_server(
    server_prefix: &str,
    registered_tools: &HashSet<String>,
    configured_mcp_servers: Option<&HashSet<String>>,
) -> bool {
    let Some(servers) = configured_mcp_servers else {
        return false;
    };
    if !servers.contains(server_prefix) {
        return false;
    }
    let dotted = format!("{server_prefix}.");
    !registered_tools.iter().any(|reg| reg.starts_with(&dotted))
}

pub(super) fn is_unfetched_configured_a2a_peer(
    peer_prefix: &str,
    registered_tools: &HashSet<String>,
    configured_a2a_peers: Option<&HashSet<String>>,
) -> bool {
    let Some(peers) = configured_a2a_peers else {
        return false;
    };
    if !peers.contains(peer_prefix) {
        return false;
    }
    let dotted = format!("{peer_prefix}.");
    !registered_tools.iter().any(|reg| {
        reg.starts_with(&dotted)
            && !matches!(
                reg.strip_prefix(&dotted),
                Some("send_task" | "get_task" | "cancel_task")
            )
    })
}

/// Shared Case Map matcher (`branch`, `workflow`, `tool`) preserving `__empty__` / `__non_empty__` / `default` priority.
pub fn resolve_case_map<'a>(
    cases: &'a BTreeMap<String, String>,
    raw_val: &str,
) -> Option<(String, &'a String)> {
    let trimmed = raw_val.trim();
    if let Some(target) = cases.get(trimmed) {
        return Some((trimmed.to_string(), target));
    }
    if trimmed.is_empty() {
        if let Some(target) = cases.get(BRANCH_EMPTY_CASE) {
            return Some((BRANCH_EMPTY_CASE.to_string(), target));
        }
        if let Some(target) = cases.get("default") {
            return Some(("default".to_string(), target));
        }
        return None;
    }
    if let Some(target) = cases.get(BRANCH_NON_EMPTY_CASE) {
        return Some((BRANCH_NON_EMPTY_CASE.to_string(), target));
    }
    if let Some(target) = cases.get("default") {
        return Some(("default".to_string(), target));
    }
    None
}

pub fn validate_workflow(
    wf: &ParsedWorkflow,
    registered_tools: Option<&HashSet<String>>,
    registered_models: Option<&HashSet<String>>,
) -> Vec<WorkflowDiagnostic> {
    validate_workflow_with_workflows(wf, registered_tools, registered_models, None)
}

pub fn validate_workflow_with_workflows(
    wf: &ParsedWorkflow,
    registered_tools: Option<&HashSet<String>>,
    registered_models: Option<&HashSet<String>>,
    available_workflows: Option<&HashSet<String>>,
) -> Vec<WorkflowDiagnostic> {
    validate_workflow_with_context(
        wf,
        registered_tools,
        registered_models,
        available_workflows,
        None,
    )
}

pub fn validate_workflow_with_context(
    wf: &ParsedWorkflow,
    registered_tools: Option<&HashSet<String>>,
    registered_models: Option<&HashSet<String>>,
    available_workflows: Option<&HashSet<String>>,
    configured_mcp_servers: Option<&HashSet<String>>,
) -> Vec<WorkflowDiagnostic> {
    validate_workflow_with_options(
        wf,
        &WorkflowValidationOptions {
            registered_tools,
            approval_gated_tools: None,
            unapproved_host_side_effect_tools: None,
            registered_models,
            model_configs: None,
            default_model: None,
            available_workflows,
            configured_mcp_servers,
            configured_a2a_peers: None,
            workflow_contracts: None,
            tool_output_schemas: None,
            workspace_dir: None,
            marklet_home: None,
            connections: None,
            actors: None,
            configured_networks: None,
        },
    )
}

pub fn validate_workflow_with_options(
    wf: &ParsedWorkflow,
    opts: &WorkflowValidationOptions<'_>,
) -> Vec<WorkflowDiagnostic> {
    let loaded_actors = if opts.actors.is_none() {
        opts.workspace_dir.and_then(|ws| load_actors_yaml(ws).ok())
    } else {
        None
    };
    let effective_actors = opts.actors.or(loaded_actors.as_ref());
    let loaded_connections = if opts.connections.is_none() {
        opts.workspace_dir.and_then(|ws| load_connections_yaml(ws).ok())
    } else {
        None
    };
    let effective_connections = opts
        .connections
        .or_else(|| loaded_connections.as_ref().map(|cf| cf.connections.as_slice()));
    let loaded_models = if opts.model_configs.is_none() {
        opts.workspace_dir.and_then(|ws| {
            let home = opts.marklet_home.unwrap_or(ws);
            load_models_for_workspace(home, Some(ws)).ok()
        })
    } else {
        None
    };
    let effective_model_configs = opts.model_configs.or(loaded_models.as_ref());
    let resolved_opts = WorkflowValidationOptions {
        model_configs: effective_model_configs,
        connections: effective_connections,
        actors: effective_actors,
        ..*opts
    };
    let loaded_tools = if wf.published
        && (opts.unapproved_host_side_effect_tools.is_none()
            || opts.approval_gated_tools.is_none())
    {
        opts.workspace_dir
            .and_then(|ws| load_tools_for_workspace(opts.marklet_home, ws).ok())
    } else {
        None
    };
    let derived_unapproved_host_tools = if wf.published
        && opts.unapproved_host_side_effect_tools.is_none()
    {
        loaded_tools.as_ref().map(unapproved_host_side_effect_names)
    } else {
        None
    };
    let empty_tool_set = HashSet::new();
    let effective_unapproved_host_tools = opts
        .unapproved_host_side_effect_tools
        .or(derived_unapproved_host_tools.as_ref())
        .unwrap_or(&empty_tool_set);
    let derived_approval_tools = if wf.published
        && opts.approval_gated_tools.is_none()
        && (loaded_tools.is_some() || effective_connections.is_some())
    {
        let mut set = HashSet::new();
        if let Some(tf) = loaded_tools.as_ref() {
            for t in &tf.tools {
                if t.require_approval {
                    set.insert(t.name.clone());
                }
            }
        }
        if let Some(conns) = effective_connections {
            for dt in derive_connection_tools(conns) {
                if dt.require_approval {
                    set.insert(dt.name);
                }
            }
        }
        Some(set)
    } else {
        None
    };
    let effective_approval_tools = opts
        .approval_gated_tools
        .or(derived_approval_tools.as_ref())
        .unwrap_or(&empty_tool_set);

    let default_model = opts.default_model.map(str::trim).filter(|s| !s.is_empty());
    let wf_model = wf.model.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let mut sink = WorkflowDiagSink::new(wf);

    if wf.name.trim().is_empty() {
        sink.workflow_err("name", "EMPTY_NAME", "Workflow `name` cannot be empty")
            .at_line(1);
    }

    if wf.max_depth == 0 {
        sink.workflow_err(
            "max_depth",
            "INVALID_MAX_DEPTH",
            "Workflow `max_depth` must be at least 1",
        );
    }

    if let Some(err) = &wf.timeout_error {
        sink.workflow_err(
            "timeout",
            "INVALID_TIMEOUT",
            format!("Invalid workflow `timeout`: {err}"),
        );
    }

    if let Some(err) = &wf.schedule_error {
        sink.start_err(
            "schedule",
            "INVALID_SCHEDULE",
            format!("Invalid workflow `schedule`: {err}"),
        );
    }

    if let (Some(sched), Some(configured)) = (&wf.schedule, opts.configured_networks) {
        for net_name in &sched.network {
            if !configured.contains(net_name) {
                sink.start_warn(
                    "schedule",
                    "UNKNOWN_SCHEDULE_NETWORK",
                    format!(
                        "Schedule requires network `{net_name}`, which is not configured in global config/networks.yaml (will remain blocked until configured)"
                    ),
                );
            }
        }
    }

    if let Some(err) = &wf.token_budget_error {
        sink.workflow_err(
            "token_budget",
            "INVALID_TOKEN_BUDGET",
            format!("Invalid workflow `token_budget`: {err}"),
        );
    }

    if let Some(err) = &wf.conversation_error {
        sink.workflow_err(
            "conversation",
            "INVALID_CONVERSATION",
            format!("Workflow `{}` has invalid `conversation` configuration: {err}", wf.name),
        );
    }

    if let (Some(dm), Some(models)) = (default_model, opts.registered_models) {
        if !models.contains(dm) {
            sink.workflow_err(
                "model",
                "UNKNOWN_DEFAULT_MODEL",
                format!("Workspace default model `{dm}` is not registered in models.yaml"),
            )
            .with_fix(DiagnosticQuickFix::OpenModelSettings);
        }
    }
    if let Some(cfgs) = effective_model_configs {
        if let Some(msg) = validate_default_model_is_chat(default_model, cfgs) {
            sink.workflow_err("model", "INVALID_DEFAULT_MODEL_KIND", msg)
                .with_fix(DiagnosticQuickFix::OpenModelSettings);
        }
    }

    if let (Some(wm), Some(models)) = (wf_model, opts.registered_models) {
        if !models.contains(wm) {
            sink.workflow_err(
                "model",
                "UNKNOWN_MODEL",
                format!("Default model `{wm}` is not registered in models.yaml"),
            )
            .with_fix(DiagnosticQuickFix::OpenModelSettings);
        }
    }
    if let (Some(wm), Some(cfgs)) = (wf_model, effective_model_configs) {
        if cfgs.get(wm).is_some_and(|m| m.kind == ModelKind::Embedding) {
            sink.workflow_err(
                "model",
                "INVALID_STEP_MODEL_KIND",
                format!("Workflow/step model `{wm}` must have `kind: chat`, not `embedding`"),
            )
            .with_fix(DiagnosticQuickFix::OpenModelSettings);
        }
    }

    if !wf.is_single_prompt && !wf.frontmatter_images.is_empty() {
        let images_line = sink.frontmatter_line("images");
        sink.workflow_err(
            "general",
            "FRONTMATTER_IMAGES_WITH_STEPS",
            "Top-level `images` is only allowed on single-prompt workflows without `steps`; move `images` onto the target `type: llm` step",
        )
        .at_line(images_line);
    }

    if let Some(schema) = &wf.input_schema {
        if let Err(err) = crate::config::schema_cache::cached_validator(schema) {
            sink.start_err(
                "input_schema",
                "INVALID_INPUT_SCHEMA",
                format!("Invalid workflow `input_schema`: {err}"),
            );
        }
    }

    let mut wf_output_schema_valid = false;
    if let Some(schema) = &wf.output_schema {
        match crate::config::schema_cache::cached_validator(schema) {
            Ok(_) => wf_output_schema_valid = true,
            Err(err) => {
                sink.output_err(
                    "output_schema",
                    "INVALID_OUTPUT_SCHEMA",
                    format!("Invalid workflow `output_schema`: {err}"),
                );
            }
        }
    }

    validate_allowed_actors(wf, &resolved_opts, &mut sink);
    validate_triggers(wf, &mut sink);
    validate_published_workflow(
        wf,
        &resolved_opts,
        effective_approval_tools,
        effective_unapproved_host_tools,
        &mut sink,
    );

    if wf.steps.is_empty() {
        sink.workflow_err(
            "steps",
            "EMPTY_STEPS",
            "Workflow must declare at least one step in `steps`",
        )
        .at_line(wf.frontmatter_end_line.saturating_sub(1));
        return sink.finish();
    }

    let (step_index, branch_targets) =
        validate_steps_matrix_and_targets(wf, &resolved_opts, wf_model, default_model, &mut sink);

    validate_workflow_graph(
        wf,
        &resolved_opts,
        wf_output_schema_valid,
        &step_index,
        &branch_targets,
        &mut sink,
    );

    sink.finish()
}

