use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use regex::Regex;

use crate::config::schedule::parse_schedule;

use super::types::{
    parse_conversation_policy, parse_token_budget, parse_workflow_timeout, DiagnosticSeverity,
    ParsedWorkflow, PromptSection, StepDefinition, StepType, WorkflowDiagnostic,
    WorkflowFrontmatter,
};

fn frontmatter_schedule_has_conversation(yaml_str: &str) -> bool {
    let Ok(serde_yaml::Value::Mapping(root)) = serde_yaml::from_str::<serde_yaml::Value>(yaml_str)
    else {
        return false;
    };
    let Some(sched) = root.get(serde_yaml::Value::String("schedule".to_string())) else {
        return false;
    };
    let serde_yaml::Value::Mapping(sched_map) = sched else {
        return false;
    };
    let conv_key = serde_yaml::Value::String("conversation".to_string());
    if sched_map
        .get(&conv_key)
        .is_some_and(|v| !matches!(v, serde_yaml::Value::Null))
    {
        return true;
    }
    if let Some(serde_yaml::Value::Sequence(rules)) =
        sched_map.get(serde_yaml::Value::String("rules".to_string()))
    {
        for rule in rules {
            if let serde_yaml::Value::Mapping(rule_map) = rule
                && rule_map
                    .get(&conv_key)
                    .is_some_and(|v| !matches!(v, serde_yaml::Value::Null))
            {
                return true;
            }
        }
    }
    false
}

fn step_id_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"^\s*-\s*id:\s*["']?([A-Za-z0-9_.-]+)["']?"#).expect("regex"))
}

fn heading_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^##\s+([A-Za-z0-9_.-]+)\s*$").expect("regex"))
}

fn h2_any_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*##\s+").expect("regex"))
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
    let step_id_re = step_id_regex();
    for (idx, line) in lines[1..fm_end_idx].iter().enumerate() {
        if let Some(cap) = step_id_re.captures(line) {
            step_lines.insert(cap[1].to_string(), (idx + 1) as u32);
        }
    }

    let mut prompts = BTreeMap::new();
    let heading_re = heading_regex();
    let h2_any_re = h2_any_regex();
    let mut has_h2_heading = false;
    let mut current_heading: Option<(String, u32, Vec<String>)> = None;

    for (offset, line) in lines[(fm_end_idx + 1)..].iter().enumerate() {
        let abs_line = (fm_end_idx + 1 + offset) as u32;
        if h2_any_re.is_match(line) {
            has_h2_heading = true;
        }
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

    let frontmatter_images = fm.images.clone();
    let mut steps = fm.steps;
    let mut is_single_prompt = false;
    if steps.is_empty() && !has_h2_heading {
        let body_slice = &lines[(fm_end_idx + 1)..];
        let trimmed_body = body_slice.join("\n");
        let trimmed_body = trimmed_body.trim();
        if !trimmed_body.is_empty() {
            let first_body_line = body_slice
                .iter()
                .enumerate()
                .find(|(_, l)| !l.trim().is_empty())
                .map(|(offset, _)| (fm_end_idx + 1 + offset) as u32)
                .unwrap_or((fm_end_idx + 1) as u32);
            steps.push(StepDefinition {
                id: "main".to_string(),
                step_type: StepType::Llm,
                images: fm.images,
                terminal: true,
                ..Default::default()
            });
            step_lines.insert("main".to_string(), first_body_line);
            prompts.insert(
                "main".to_string(),
                PromptSection {
                    step_id: "main".to_string(),
                    line: first_body_line,
                    template: trimmed_body.to_string(),
                },
            );
            is_single_prompt = true;
        }
    }

    let model = fm.model.and_then(|s| {
        let trimmed = s.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    });

    let (timeout, timeout_secs, timeout_error) = match fm
        .timeout
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => (None, None, None),
        Some(raw_t) => match parse_workflow_timeout(raw_t) {
            Ok((norm, secs)) => (Some(norm), Some(secs), None),
            Err(e) => (None, None, Some(e)),
        },
    };

    let (schedule, schedule_error) = match fm.schedule {
        None => (None, None),
        Some(spec) => match parse_schedule(&spec) {
            Ok(s) => (Some(s), None),
            Err(e) => (None, Some(e)),
        },
    };

    let (token_budget, token_budget_error) = match fm.token_budget {
        None => (None, None),
        Some(spec) => match parse_token_budget(&spec) {
            Ok(b) => (Some(b), None),
            Err(e) => (None, Some(e)),
        },
    };

    let (conversation, conversation_error) = match fm.conversation {
        None => (None, None),
        Some(spec) => match parse_conversation_policy(&spec) {
            Ok(c) => (Some(c), None),
            Err(e) => (None, Some(e)),
        },
    };
    let schedule_has_conversation = frontmatter_schedule_has_conversation(&yaml_str);

    Ok(ParsedWorkflow {
        name: fm.name,
        title: fm.title,
        description: fm.description,
        model,
        is_single_prompt,
        max_tool_steps: fm.max_tool_steps,
        max_workflow_steps: fm.max_workflow_steps,
        max_depth: fm.max_depth,
        max_context_chars: fm.max_context_chars,
        timeout,
        timeout_secs,
        timeout_error,
        schedule,
        schedule_error,
        token_budget,
        token_budget_error,
        triggers: fm.triggers,
        allowed_actors: fm.allowed_actors,
        conversation,
        conversation_error,
        schedule_has_conversation,
        input_schema: fm.input_schema,
        output_schema: fm.output_schema,
        frontmatter_images,
        steps,
        prompts,
        raw_markdown: normalized,
        frontmatter_end_line: fm_end_idx as u32,
        step_lines,
    })
}
