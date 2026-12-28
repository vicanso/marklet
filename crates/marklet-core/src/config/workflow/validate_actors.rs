use std::collections::HashSet;

use crate::config::actors::{parse_allowed_actor_entry, AllowedActorPattern};
use crate::config::connections::ConnectionKind;
use crate::config::template::has_partial_syntax;

use super::diag_sink::WorkflowDiagSink;
use super::types::{compile_trigger_glob, ParsedWorkflow, StepType};
use super::validate_core::WorkflowValidationOptions;

pub(super) fn validate_allowed_actors(
    wf: &ParsedWorkflow,
    opts: &WorkflowValidationOptions<'_>,
    sink: &mut WorkflowDiagSink<'_>,
) {
    for raw_entry in &wf.allowed_actors {
        match parse_allowed_actor_entry(raw_entry) {
            Err(reason) => {
                sink.start_err("allowed_actors", "INVALID_ALLOWED_ACTORS", reason);
            }
            Ok(AllowedActorPattern::Group(group_name)) => {
                if let Some(actors) = opts.actors
                    && !actors.groups.contains_key(group_name)
                {
                    sink.start_err(
                        "allowed_actors",
                        "UNKNOWN_ACTOR_GROUP",
                        format!(
                            "allowed_actors references undefined group '{group_name}' (not defined in config/actors.yaml)"
                        ),
                    );
                }
            }
            Ok(_) => {}
        }
    }

    if wf.allowed_actors.is_empty() && workflow_references_adhoc_query(wf, opts) {
        sink.start_err(
            "allowed_actors",
            "ADHOC_SQL_REQUIRES_ALLOWED_ACTORS",
            "Workflow references ad-hoc SQL `<conn>.query` and must declare non-empty `allowed_actors`",
        );
    }
}

fn workflow_references_adhoc_query(wf: &ParsedWorkflow, opts: &WorkflowValidationOptions<'_>) -> bool {
    let matches_query_tool = |pat: &str| -> bool {
        let trimmed = pat.trim();
        if let Some((conn_name, method)) = trimmed.split_once('.')
            && method == "query"
        {
            if let Some(conns) = opts.connections {
                return conns
                    .iter()
                    .any(|c| c.name == conn_name && c.kind == ConnectionKind::Sql);
            }
            if conn_name != "builtin"
                && !opts
                    .configured_mcp_servers
                    .is_some_and(|m| m.contains(conn_name))
                && !opts
                    .configured_a2a_peers
                    .is_some_and(|p| p.contains(conn_name))
            {
                return opts
                    .registered_tools
                    .is_none_or(|tools| tools.contains(trimmed));
            }
        }
        false
    };
    let matches_conn_wildcard = |pat: &str| -> bool {
        let Some(conn_name) = pat.trim().strip_suffix(".*") else {
            return false;
        };
        opts.connections.is_some_and(|conns| {
            conns.iter().any(|c| {
                c.name == conn_name
                    && c.kind == ConnectionKind::Sql
                    && c.adhoc.as_ref().is_some_and(|a| a.enabled)
            })
        })
    };

    for step in &wf.steps {
        match step.step_type {
            StepType::Tool => {
                if step.tool.as_deref().is_some_and(matches_query_tool)
                    || step.cases.values().any(|t| matches_query_tool(t))
                {
                    return true;
                }
            }
            StepType::Llm => {
                if step
                    .tools
                    .iter()
                    .any(|t| matches_query_tool(t) || matches_conn_wildcard(t))
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

pub(super) fn validate_triggers(wf: &ParsedWorkflow, sink: &mut WorkflowDiagSink<'_>) {
    if wf.schedule_has_conversation {
        let sched_line = sink.frontmatter_line("schedule");
        sink.start_err(
            "triggers",
            "CONVERSATION_KEY_ON_UNSUPPORTED_TRIGGER",
            "`conversation` key mapping is only supported on `webhook` triggers and `workflow` steps",
        )
        .at_line(sched_line);
    }
    if wf.triggers.is_empty() {
        return;
    }
    let mut seen_trigger_ids: HashSet<String> = HashSet::new();
    for trig in &wf.triggers {
        let tid = trig.effective_id().to_string();
        if !seen_trigger_ids.insert(tid.clone()) {
            sink.start_err(
                "triggers",
                "DUPLICATE_TRIGGER_ID",
                format!("Duplicate trigger id `{tid}`"),
            );
        }
        for v in trig.input.values() {
            let s = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
            if has_partial_syntax(&s) {
                sink.start_err(
                    "triggers",
                    "PARTIAL_NOT_ALLOWED_HERE",
                    "Prompt partial syntax `{{> ...}}` is only allowed in prompt sections",
                );
            }
        }
        match trig.trigger_type.trim() {
            "webhook" => {
                if trig
                    .secret
                    .as_deref()
                    .map(str::trim)
                    .is_none_or(|s| s.is_empty())
                {
                    sink.start_err(
                        "triggers",
                        "MISSING_WEBHOOK_SECRET",
                        format!("Webhook trigger `{tid}` must specify a `secret`"),
                    );
                }
                if let Some(actor_map) = &trig.actor {
                    if actor_map.id.trim().is_empty() {
                        sink.start_err(
                            "triggers",
                            "INVALID_ACTOR_MAPPING",
                            format!("Webhook trigger `{tid}` `actor.id` must be non-empty"),
                        );
                    }
                    if has_partial_syntax(&actor_map.id)
                        || actor_map
                            .display_name
                            .as_deref()
                            .is_some_and(has_partial_syntax)
                    {
                        sink.start_err(
                            "triggers",
                            "PARTIAL_NOT_ALLOWED_HERE",
                            "Prompt partial syntax `{{> ...}}` is only allowed in prompt sections",
                        );
                    }
                }
                if let Some(conv_cfg) = &trig.conversation {
                    if has_partial_syntax(&conv_cfg.key) {
                        sink.start_err(
                            "triggers",
                            "PARTIAL_NOT_ALLOWED_HERE",
                            "Prompt partial syntax `{{> ...}}` is only allowed in prompt sections",
                        );
                    }
                    if conv_cfg.key.trim().is_empty() {
                        sink.start_err(
                            "triggers",
                            "INVALID_CONVERSATION",
                            format!(
                                "Workflow `{}` has invalid `conversation` configuration: webhook trigger `{tid}` `conversation.key` must be non-empty",
                                wf.name
                            ),
                        );
                    }
                    if wf.conversation.is_none() && wf.conversation_error.is_none() {
                        sink.start_err(
                            "triggers",
                            "CONVERSATION_NOT_DECLARED",
                            format!(
                                "Conversation key on `webhook:{tid}` targets workflow `{}`, which does not declare a `conversation` policy",
                                wf.name
                            ),
                        );
                    }
                }
            }
            "file_watch" => {
                if trig.conversation.is_some() {
                    sink.start_err(
                        "triggers",
                        "CONVERSATION_KEY_ON_UNSUPPORTED_TRIGGER",
                        "`conversation` key mapping is only supported on `webhook` triggers and `workflow` steps",
                    );
                }
                if trig.actor.is_some() {
                    sink.start_err(
                        "triggers",
                        "INVALID_ACTOR_MAPPING",
                        format!("File watch trigger `{tid}` cannot specify `actor`"),
                    );
                }
                for ev in &trig.events {
                    let norm = ev.trim().to_ascii_lowercase();
                    if !matches!(norm.as_str(), "create" | "modify" | "delete") {
                        sink.start_err(
                            "triggers",
                            "INVALID_TRIGGER",
                            format!(
                                "Trigger `{tid}` is invalid: unsupported event `{ev}` (expected create, modify, delete)"
                            ),
                        );
                    }
                }
                if let Err(reason) = trig.debounce_ms() {
                    sink.start_err(
                        "triggers",
                        "INVALID_TRIGGER",
                        format!("Trigger `{tid}` is invalid: {reason}"),
                    );
                }
                if trig.paths.is_empty() {
                    sink.start_err(
                        "triggers",
                        "INVALID_TRIGGER_GLOB",
                        format!(
                            "File watch trigger `{tid}` has invalid path glob ``: paths cannot be empty"
                        ),
                    );
                } else {
                    for raw_glob in &trig.paths {
                        if let Err(err) = compile_trigger_glob(raw_glob) {
                            sink.start_err(
                                "triggers",
                                "INVALID_TRIGGER_GLOB",
                                format!(
                                    "File watch trigger `{tid}` has invalid path glob `{raw_glob}`: {err}"
                                ),
                            );
                        }
                    }
                }
            }
            other => {
                sink.start_err(
                    "triggers",
                    "INVALID_TRIGGER",
                    format!("Trigger `{tid}` is invalid: unknown trigger type `{other}`"),
                );
            }
        }
    }
}
