use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::config::template::{expand_prompt_partials, extract_input_fields_from_str};

use super::parser::parse_workflow_markdown;
use super::types::{InferredInputField, ParsedWorkflow, StepDefinition, StepType, END_TARGET_ID};

pub(super) fn collect_tool_step_targets(step: &StepDefinition) -> Vec<&str> {
    if let Some(static_tool) = step
        .tool
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains("{{"))
    {
        return vec![static_tool];
    }
    step.cases
        .values()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && !s.contains("{{"))
        .collect()
}

pub(super) fn collect_workflow_step_targets(step: &StepDefinition) -> Vec<&str> {
    if let Some(static_wf) = step
        .workflow
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains("{{"))
    {
        return vec![static_wf];
    }
    step.cases
        .values()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && !s.contains("{{"))
        .collect()
}

pub fn infer_input_fields(wf: &ParsedWorkflow) -> Vec<InferredInputField> {
    infer_input_fields_with_workspace(wf, None)
}

pub fn infer_input_fields_with_workspace(
    wf: &ParsedWorkflow,
    workspace_dir: Option<&Path>,
) -> Vec<InferredInputField> {
    if let Some(Value::Object(schema_obj)) = &wf.input_schema {
        let required_set: HashSet<String> = schema_obj
            .get("required")
            .and_then(|r| r.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();

        if let Some(Value::Object(props)) = schema_obj.get("properties") {
            let mut fields = Vec::with_capacity(props.len());
            for (name, prop_val) in props {
                let obj = prop_val.as_object();
                let title = obj
                    .and_then(|o| o.get("title"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(name)
                    .to_string();
                let field_type = obj
                    .and_then(|o| o.get("type"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("string")
                    .to_string();
                let format = obj
                    .and_then(|o| o.get("format"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let description = obj
                    .and_then(|o| o.get("description"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let default_value = obj.and_then(|o| o.get("default")).cloned();
                let secret = obj
                    .and_then(|o| o.get("x-secret"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let enum_values = obj
                    .and_then(|o| o.get("enum"))
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();

                fields.push(InferredInputField {
                    name: name.clone(),
                    title,
                    field_type,
                    format,
                    required: required_set.contains(name),
                    description,
                    default_value,
                    enum_values,
                    secret,
                });
            }
            return fields;
        }
    }

    let mut names = HashSet::new();
    for step in &wf.steps {
        for v in step.args.values().chain(step.set_state.values()) {
            if let Some(s) = v.as_str() {
                names.extend(extract_input_fields_from_str(s));
            } else {
                names.extend(extract_input_fields_from_str(&v.to_string()));
            }
        }
        for img in &step.images {
            names.extend(extract_input_fields_from_str(img));
        }
        for expr in [
            step.on.as_deref(),
            step.workflow.as_deref(),
            step.foreach.as_deref(),
            step.checkpoint_key.as_deref(),
            step.conversation.as_ref().map(|c| c.key.as_str()),
        ]
        .into_iter()
        .flatten()
        {
            names.extend(extract_input_fields_from_str(expr));
        }
        static JS_INPUT_RE: OnceLock<Regex> = OnceLock::new();
        let js_input_re = JS_INPUT_RE.get_or_init(|| {
            Regex::new(r"(?:^|[^A-Za-z0-9_.])input\.([A-Za-z0-9_]+)").expect("regex")
        });
        for js_expr in step
            .transform
            .as_deref()
            .into_iter()
            .chain(step.rules.iter().map(|r| r.when.as_str()))
        {
            names.extend(extract_input_fields_from_str(js_expr));
            for cap in js_input_re.captures_iter(js_expr) {
                names.insert(cap[1].to_string());
            }
        }
    }
    for section in wf.prompts.values() {
        let text = if let Some(ws_dir) = workspace_dir {
            expand_prompt_partials(&section.template, ws_dir)
                .unwrap_or_else(|_| section.template.clone())
        } else {
            section.template.clone()
        };
        names.extend(extract_input_fields_from_str(&text));
    }

    let mut sorted: Vec<String> = names.into_iter().collect();
    sorted.sort();
    sorted
        .into_iter()
        .map(|name| InferredInputField {
            title: name.clone(),
            name,
            field_type: "string".to_string(),
            format: None,
            required: false,
            description: None,
            default_value: None,
            enum_values: Vec::new(),
            secret: false,
        })
        .collect()
}

/// Collects both workflow names/file stems and parsed contracts in a single pass over `wf_dir`.
pub fn collect_workspace_workflow_names_and_contracts(
    wf_dir: &Path,
) -> (HashSet<String>, HashMap<String, ParsedWorkflow>) {
    let mut names = HashSet::new();
    let mut map = HashMap::new();
    let Ok(entries) = std::fs::read_dir(wf_dir) else {
        return (names, map);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("md") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_string);
        if let Some(stem) = &stem {
            names.insert(stem.clone());
        }
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(parsed) = parse_workflow_markdown(&raw) {
                if !parsed.name.trim().is_empty() {
                    names.insert(parsed.name.clone());
                    map.insert(parsed.name.clone(), parsed.clone());
                }
                if let Some(stem) = stem {
                    map.entry(stem).or_insert(parsed);
                }
            }
        }
    }
    (names, map)
}

pub fn collect_workspace_workflow_names(wf_dir: &Path) -> HashSet<String> {
    collect_workspace_workflow_names_and_contracts(wf_dir).0
}

pub fn collect_workspace_workflows(wf_dir: &Path) -> HashMap<String, ParsedWorkflow> {
    collect_workspace_workflow_names_and_contracts(wf_dir).1
}

/// Match a step `tools` whitelist entry (`*`, `<mcp>.*`, or exact tool name) against a concrete tool name.
pub fn tool_pattern_matches(pattern: &str, tool_name: &str) -> bool {
    let p = pattern.trim();
    if p == "*" {
        return true;
    }
    if let Some(prefix) = p.strip_suffix(".*") {
        return !prefix.is_empty()
            && tool_name.starts_with(prefix)
            && tool_name.as_bytes().get(prefix.len()) == Some(&b'.');
    }
    p == tool_name
}

/// Return `true` when `tool_name` is permitted by any entry in `patterns`.
pub fn is_allowed_tool(patterns: &[String], tool_name: &str) -> bool {
    patterns.iter().any(|p| tool_pattern_matches(p, tool_name))
}

/// Extract all statically declared sub-workflow call targets referenced by `wf`,
/// covering `type: workflow` (`workflow:`, `cases`, `workflow_cases`) and `type: llm` (`workflows:`).
pub fn extract_workflow_call_targets(wf: &ParsedWorkflow) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut targets = Vec::new();
    let mut push_target = |raw: &str| {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == END_TARGET_ID || trimmed.contains("{{") {
            return;
        }
        if seen.insert(trimmed.to_string()) {
            targets.push(trimmed.to_string());
        }
    };

    for step in &wf.steps {
        match step.step_type {
            StepType::Workflow => {
                if let Some(target) = step.workflow.as_deref() {
                    push_target(target);
                }
                for target in step.cases.values() {
                    push_target(target);
                }
                for target in step.legacy_workflow_cases.values() {
                    push_target(target);
                }
            }
            StepType::Llm => {
                for target in &step.workflows {
                    push_target(target);
                }
            }
            _ => {}
        }
    }
    targets
}
