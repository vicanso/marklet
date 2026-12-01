use std::collections::{BTreeMap, HashMap, HashSet};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::schedule::{parse_schedule, NormalizedSchedule, WorkflowScheduleInput};
use super::template::extract_input_fields_from_str;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepType {
    Tool,
    Llm,
    Branch,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepDefinition {
    pub id: String,
    #[serde(rename = "type")]
    pub step_type: StepType,
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub args: BTreeMap<String, Value>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub output_schema: Option<Value>,
    #[serde(default)]
    pub on: Option<String>,
    #[serde(default)]
    pub cases: BTreeMap<String, String>,
    #[serde(default)]
    pub next: Option<String>,
    #[serde(default)]
    pub terminal: bool,
    #[serde(default)]
    pub append_context: bool,
    #[serde(default)]
    pub temperature: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowFrontmatter {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub model: String,
    #[serde(default = "default_max_tool_steps")]
    pub max_tool_steps: usize,
    #[serde(default = "default_max_workflow_steps")]
    pub max_workflow_steps: usize,
    #[serde(default)]
    pub schedule: Option<WorkflowScheduleInput>,
    #[serde(default)]
    pub input_schema: Option<Value>,
    #[serde(default)]
    pub steps: Vec<StepDefinition>,
}

fn default_max_tool_steps() -> usize {
    5
}

fn default_max_workflow_steps() -> usize {
    50
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptSection {
    pub step_id: String,
    pub line: u32,
    pub template: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedWorkflow {
    pub name: String,
    pub description: Option<String>,
    pub model: String,
    pub max_tool_steps: usize,
    pub max_workflow_steps: usize,
    #[serde(default)]
    pub schedule: Option<NormalizedSchedule>,
    #[serde(default)]
    pub schedule_error: Option<String>,
    pub input_schema: Option<Value>,
    pub steps: Vec<StepDefinition>,
    pub prompts: BTreeMap<String, PromptSection>,
    pub raw_markdown: String,
    pub frontmatter_end_line: u32,
    pub step_lines: HashMap<String, u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowDiagnostic {
    pub line: u32,
    pub column: u32,
    pub end_line: u32,
    pub end_column: u32,
    pub severity: DiagnosticSeverity,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InferredInputField {
    pub name: String,
    pub title: String,
    pub field_type: String,
    pub required: bool,
    pub description: Option<String>,
    pub default_value: Option<Value>,
    pub enum_values: Vec<String>,
}

pub fn parse_workflow_markdown(raw: &str) -> Result<ParsedWorkflow, Vec<WorkflowDiagnostic>> {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    if lines.is_empty() || lines[0].trim() != "---" {
        return Err(vec![WorkflowDiagnostic {
            line: 0,
            column: 0,
            end_line: 0,
            end_column: lines.first().map(|l| l.len() as u32).unwrap_or(1),
            severity: DiagnosticSeverity::Error,
            code: "MISSING_FRONTMATTER".to_string(),
            message: "Workflow Markdown must start with YAML frontmatter `---` on line 1".to_string(),
        }]);
    }

    let mut close_idx = None;
    for (idx, line) in lines.iter().enumerate().skip(1) {
        if line.trim() == "---" {
            close_idx = Some(idx);
            break;
        }
    }

    let Some(fm_end_idx) = close_idx else {
        return Err(vec![WorkflowDiagnostic {
            line: 0,
            column: 0,
            end_line: 0,
            end_column: 3,
            severity: DiagnosticSeverity::Error,
            code: "UNCLOSED_FRONTMATTER".to_string(),
            message: "YAML frontmatter starting on line 1 is missing closing `---`".to_string(),
        }]);
    };

    let yaml_str = lines[1..fm_end_idx].join("\n");
    let fm: WorkflowFrontmatter = match serde_yaml::from_str(&yaml_str) {
        Ok(parsed) => parsed,
        Err(err) => {
            let err_line = err
                .location()
                .map(|loc| loc.line() as u32)
                .unwrap_or(1);
            let err_col = err
                .location()
                .map(|loc| loc.column().saturating_sub(1) as u32)
                .unwrap_or(0);
            return Err(vec![WorkflowDiagnostic {
                line: err_line,
                column: err_col,
                end_line: err_line,
                end_column: err_col + 12,
                severity: DiagnosticSeverity::Error,
                code: "INVALID_YAML_FRONTMATTER".to_string(),
                message: format!("Invalid YAML frontmatter: {err}"),
            }]);
        }
    };

    let mut step_lines = HashMap::new();
    let step_id_re = Regex::new(r#"^\s*-\s*id:\s*["']?([A-Za-z0-9_.-]+)["']?"#).expect("regex");
    for (idx, line) in lines[1..fm_end_idx].iter().enumerate() {
        if let Some(cap) = step_id_re.captures(line) {
            step_lines.insert(cap[1].to_string(), (idx + 1) as u32);
        }
    }

    let mut prompts = BTreeMap::new();
    let heading_re = Regex::new(r"^##\s+([A-Za-z0-9_.-]+)\s*$").expect("regex");
    let mut current_heading: Option<(String, u32, Vec<String>)> = None;

    for (offset, line) in lines[(fm_end_idx + 1)..].iter().enumerate() {
        let abs_line = (fm_end_idx + 1 + offset) as u32;
        if let Some(cap) = heading_re.captures(line) {
            if let Some((prev_id, prev_line, prev_lines)) = current_heading.take() {
                prompts.insert(
                    prev_id.clone(),
                    PromptSection {
                        step_id: prev_id,
                        line: prev_line,
                        template: prev_lines.join("\n").trim().to_string(),
                    },
                );
            }
            current_heading = Some((cap[1].to_string(), abs_line, Vec::new()));
        } else if let Some((_, _, ref mut buf)) = current_heading {
            buf.push((*line).to_string());
        }
    }
    if let Some((prev_id, prev_line, prev_lines)) = current_heading.take() {
        prompts.insert(
            prev_id.clone(),
            PromptSection {
                step_id: prev_id,
                line: prev_line,
                template: prev_lines.join("\n").trim().to_string(),
            },
        );
    }

    let (schedule, schedule_error) = match fm.schedule {
        None => (None, None),
        Some(spec) => match parse_schedule(&spec) {
            Ok(s) => (Some(s), None),
            Err(e) => (None, Some(e)),
        },
    };

    Ok(ParsedWorkflow {
        name: fm.name,
        description: fm.description,
        model: fm.model,
        max_tool_steps: fm.max_tool_steps,
        max_workflow_steps: fm.max_workflow_steps,
        schedule,
        schedule_error,
        input_schema: fm.input_schema,
        steps: fm.steps,
        prompts,
        raw_markdown: normalized,
        frontmatter_end_line: fm_end_idx as u32,
        step_lines,
    })
}

pub fn validate_workflow(
    wf: &ParsedWorkflow,
    registered_tools: Option<&HashSet<String>>,
    registered_models: Option<&HashSet<String>>,
) -> Vec<WorkflowDiagnostic> {
    let mut diags = Vec::new();

    if wf.name.trim().is_empty() {
        diags.push(diag(1, DiagnosticSeverity::Error, "EMPTY_NAME", "Workflow `name` cannot be empty"));
    }

    if let Some(err) = &wf.schedule_error {
        diags.push(diag(
            2,
            DiagnosticSeverity::Error,
            "INVALID_SCHEDULE",
            format!("Invalid workflow `schedule`: {err}"),
        ));
    }

    if let Some(models) = registered_models {
        if !models.contains(&wf.model) {
            diags.push(diag(
                2,
                DiagnosticSeverity::Error,
                "UNKNOWN_MODEL",
                format!("Default model `{}` is not registered in models.yaml", wf.model),
            ));
        }
    }

    if let Some(schema) = &wf.input_schema {
        if let Err(err) = jsonschema::validator_for(schema) {
            diags.push(diag(
                3,
                DiagnosticSeverity::Error,
                "INVALID_INPUT_SCHEMA",
                format!("Invalid workflow `input_schema`: {err}"),
            ));
        }
    }

    if wf.steps.is_empty() {
        diags.push(diag(
            wf.frontmatter_end_line.saturating_sub(1),
            DiagnosticSeverity::Error,
            "EMPTY_STEPS",
            "Workflow must declare at least one step in `steps`",
        ));
        return diags;
    }

    let mut step_index: HashMap<String, usize> = HashMap::new();
    for (idx, step) in wf.steps.iter().enumerate() {
        let line = wf.step_lines.get(&step.id).copied().unwrap_or(1);
        if step.id.trim().is_empty() {
            diags.push(diag(line, DiagnosticSeverity::Error, "EMPTY_STEP_ID", "Step `id` cannot be empty"));
        } else if step_index.insert(step.id.clone(), idx).is_some() {
            diags.push(diag(
                line,
                DiagnosticSeverity::Error,
                "DUPLICATE_STEP_ID",
                format!("Duplicate step id `{}`", step.id),
            ));
        }
    }

    let mut llm_step_ids = HashSet::new();
    let mut branch_targets = HashSet::new();

    for step in &wf.steps {
        let line = wf.step_lines.get(&step.id).copied().unwrap_or(1);

        if let Some(next_id) = &step.next {
            if !step_index.contains_key(next_id) {
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "UNKNOWN_NEXT_STEP",
                    format!("Step `{}` references missing `next` target `{next_id}`", step.id),
                ));
            }
        }

        if let Some(model_name) = &step.model {
            if let Some(models) = registered_models {
                if !models.contains(model_name) {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "UNKNOWN_STEP_MODEL",
                        format!("Step `{}` references unregistered model `{model_name}`", step.id),
                    ));
                }
            }
        }

        match step.step_type {
            StepType::Tool => {
                match &step.tool {
                    None => diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "MISSING_TOOL_NAME",
                        format!("Tool step `{}` must specify `tool`", step.id),
                    )),
                    Some(tool_name) => {
                        if let Some(tools) = registered_tools {
                            if !tools.contains(tool_name) {
                                diags.push(diag(
                                    line,
                                    DiagnosticSeverity::Error,
                                    "UNKNOWN_TOOL",
                                    format!("Step `{}` references unregistered tool `{tool_name}`", step.id),
                                ));
                            }
                        }
                    }
                }
            }
            StepType::Llm => {
                llm_step_ids.insert(step.id.clone());
                match wf.prompts.get(&step.id) {
                    None => diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "MISSING_PROMPT_SECTION",
                        format!("LLM step `{}` has no matching `## {}` prompt section", step.id, step.id),
                    )),
                    Some(section) if section.template.trim().is_empty() => diags.push(diag(
                        section.line,
                        DiagnosticSeverity::Warning,
                        "EMPTY_PROMPT_SECTION",
                        format!("Prompt section `## {}` is empty", step.id),
                    )),
                    Some(_) => {}
                }
                if let Some(schema) = &step.output_schema {
                    if let Err(err) = jsonschema::validator_for(schema) {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Error,
                            "INVALID_OUTPUT_SCHEMA",
                            format!("Step `{}` has invalid `output_schema`: {err}", step.id),
                        ));
                    }
                }
                if let Some(tools) = registered_tools {
                    for t in &step.tools {
                        if !tools.contains(t) {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Error,
                                "UNKNOWN_ALLOWED_TOOL",
                                format!("Step `{}` whitelists unregistered tool `{t}`", step.id),
                            ));
                        }
                    }
                }
            }
            StepType::Branch => {
                if step.on.as_deref().unwrap_or("").trim().is_empty() {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "MISSING_BRANCH_ON",
                        format!("Branch step `{}` must specify `on` expression", step.id),
                    ));
                }
                if step.cases.is_empty() {
                    diags.push(diag(
                        line,
                        DiagnosticSeverity::Error,
                        "EMPTY_BRANCH_CASES",
                        format!("Branch step `{}` must define `cases`", step.id),
                    ));
                } else {
                    if !step.cases.contains_key("default") {
                        diags.push(diag(
                            line,
                            DiagnosticSeverity::Warning,
                            "MISSING_BRANCH_DEFAULT",
                            format!("Branch step `{}` has no `default` case; unmatched values will fail at runtime", step.id),
                        ));
                    }
                    for (case_key, target_id) in &step.cases {
                        if !step_index.contains_key(target_id) {
                            diags.push(diag(
                                line,
                                DiagnosticSeverity::Error,
                                "UNKNOWN_BRANCH_TARGET",
                                format!(
                                    "Branch `{}` case `{case_key}` targets missing step `{target_id}`",
                                    step.id
                                ),
                            ));
                        } else {
                            branch_targets.insert(target_id.clone());
                        }
                    }
                }
            }
        }
    }

    // Warn on orphaned ## sections
    for (section_id, section) in &wf.prompts {
        if !llm_step_ids.contains(section_id) {
            diags.push(diag(
                section.line,
                DiagnosticSeverity::Warning,
                "UNUSED_PROMPT_SECTION",
                format!("Section `## {section_id}` does not correspond to any `type: llm` step"),
            ));
        }
    }

    // Static fallthrough guard for branch chains:
    // Any chain reachable from a branch target must terminate explicitly (`terminal: true`),
    // jump explicitly (`next: <step_id>`), or route via another `branch`, otherwise linear
    // array fallthrough could spill into an adjacent branch!
    for target_id in &branch_targets {
        let Some(&start_idx) = step_index.get(target_id) else {
            continue;
        };
        let mut cursor = start_idx;
        let mut visited = HashSet::new();
        loop {
            if !visited.insert(cursor) {
                break;
            }
            let step = &wf.steps[cursor];
            if step.terminal || step.step_type == StepType::Branch {
                break;
            }
            if let Some(next_id) = &step.next {
                if let Some(&next_idx) = step_index.get(next_id) {
                    cursor = next_idx;
                    continue;
                }
                break;
            }
            // Linear fallthrough to cursor + 1
            if cursor + 1 >= wf.steps.len() {
                // Reached end of steps array without explicit terminal: true; require explicit terminal on branch chain
                let line = wf.step_lines.get(&step.id).copied().unwrap_or(1);
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "BRANCH_FALLTHROUGH_RISK",
                    format!(
                        "Branch step chain ending at `{}` must explicitly set `terminal: true` or `next: <step_id>`",
                        step.id
                    ),
                ));
                break;
            }
            let next_step = &wf.steps[cursor + 1];
            if branch_targets.contains(&next_step.id) {
                let line = wf.step_lines.get(&step.id).copied().unwrap_or(1);
                diags.push(diag(
                    line,
                    DiagnosticSeverity::Error,
                    "BRANCH_FALLTHROUGH_RISK",
                    format!(
                        "Step `{}` in branch target `{target_id}` would fall through into sibling branch `{}`; add `terminal: true` or `next: <step_id>`",
                        step.id, next_step.id
                    ),
                ));
                break;
            }
            cursor += 1;
        }
    }

    diags
}

pub fn infer_input_fields(wf: &ParsedWorkflow) -> Vec<InferredInputField> {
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
                let description = obj
                    .and_then(|o| o.get("description"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let default_value = obj.and_then(|o| o.get("default")).cloned();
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
                    required: required_set.contains(name),
                    description,
                    default_value,
                    enum_values,
                });
            }
            return fields;
        }
    }

    let mut names = HashSet::new();
    for step in &wf.steps {
        for v in step.args.values() {
            if let Some(s) = v.as_str() {
                names.extend(extract_input_fields_from_str(s));
            } else {
                names.extend(extract_input_fields_from_str(&v.to_string()));
            }
        }
        if let Some(on) = &step.on {
            names.extend(extract_input_fields_from_str(on));
        }
    }
    for section in wf.prompts.values() {
        names.extend(extract_input_fields_from_str(&section.template));
    }

    let mut sorted: Vec<String> = names.into_iter().collect();
    sorted.sort();
    sorted
        .into_iter()
        .map(|name| InferredInputField {
            title: name.clone(),
            name,
            field_type: "string".to_string(),
            required: false,
            description: None,
            default_value: None,
            enum_values: Vec::new(),
        })
        .collect()
}

fn diag(line: u32, severity: DiagnosticSeverity, code: &str, message: impl Into<String>) -> WorkflowDiagnostic {
    WorkflowDiagnostic {
        line,
        column: 0,
        end_line: line,
        end_column: 80,
        severity,
        code: code.to_string(),
        message: message.into(),
    }
}
