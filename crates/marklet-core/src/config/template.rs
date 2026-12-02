use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StepOutputValue {
    pub raw: String,
    #[serde(default)]
    pub parsed: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunContext {
    pub input: Value,
    #[serde(default)]
    pub steps: BTreeMap<String, StepOutputValue>,
    #[serde(default)]
    pub step_errors: BTreeMap<String, String>,
    #[serde(default)]
    pub step_meta: BTreeMap<String, Value>,
    #[serde(default)]
    pub last_output_step_id: Option<String>,
    #[serde(default)]
    pub context_entries: Vec<String>,
    #[serde(default)]
    pub state: serde_json::Map<String, Value>,
    #[serde(default)]
    pub item: Option<(String, Value)>,
    #[serde(default)]
    pub item_index: Option<usize>,
    #[serde(default)]
    pub step_visits: BTreeMap<String, usize>,
    #[serde(default)]
    pub executed_steps: usize,
}

impl RunContext {
    pub fn record_step_output(&mut self, step_id: impl Into<String>, output: StepOutputValue) {
        let id = step_id.into();
        self.steps.insert(id.clone(), output);
        self.last_output_step_id = Some(id);
    }

    pub fn record_step_error(&mut self, step_id: impl Into<String>, error: impl Into<String>) {
        self.step_errors.insert(step_id.into(), error.into());
    }

    pub fn record_step_meta(&mut self, step_id: impl Into<String>, meta: Value) {
        self.step_meta.insert(step_id.into(), meta);
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TemplateError {
    #[error("missing template variable `{0}`")]
    MissingVariable(String),
}

pub fn lookup_path(path: &str, ctx: &RunContext) -> Option<Value> {
    let trimmed = path.trim();
    if trimmed == "context" {
        return Some(Value::String(ctx.context_entries.join("\n\n")));
    }
    if trimmed == "state" {
        return Some(Value::Object(ctx.state.clone()));
    }
    if let Some(rest) = trimmed.strip_prefix("state.") {
        let mut parts = rest.splitn(2, '.');
        let key = parts.next()?;
        let val = ctx.state.get(key)?;
        return match parts.next() {
            None => Some(val.clone()),
            Some(sub) => navigate_json(val, sub),
        };
    }
    if trimmed == "item_index" {
        return ctx.item_index.map(|i| Value::Number(i.into()));
    }
    if let Some((var_name, val)) = &ctx.item {
        if trimmed == var_name {
            return Some(val.clone());
        }
        if let Some(rest) = trimmed
            .strip_prefix(var_name.as_str())
            .and_then(|s| s.strip_prefix('.'))
        {
            return navigate_json(val, rest);
        }
    }
    if trimmed == "loop.step_count" {
        return Some(Value::Number(ctx.executed_steps.into()));
    }
    if let Some(step_id) = trimmed.strip_prefix("loop.visits.") {
        if step_id.is_empty() {
            return None;
        }
        let visits = ctx.step_visits.get(step_id).copied().unwrap_or(0);
        return Some(Value::Number(visits.into()));
    }
    if let Some(rest) = trimmed.strip_prefix("input.") {
        return navigate_json(&ctx.input, rest);
    }
    if trimmed == "input" {
        return Some(ctx.input.clone());
    }
    if let Some(rest) = trimmed.strip_prefix("steps.") {
        let mut parts = rest.splitn(3, '.');
        let step_id = parts.next()?;
        let field = parts.next()?;
        let sub = parts.next();
        if step_id == "prev" && field == "id" {
            return match sub {
                None => ctx
                    .last_output_step_id
                    .as_ref()
                    .map(|id| Value::String(id.clone())),
                Some(_) => None,
            };
        }
        let resolved_id = if step_id == "prev" {
            ctx.last_output_step_id.as_deref()?
        } else {
            step_id
        };
        if field == "error" {
            return match sub {
                None => ctx
                    .step_errors
                    .get(resolved_id)
                    .map(|e| Value::String(e.clone())),
                Some(_) => None,
            };
        }
        if field == "meta" {
            let meta = ctx.step_meta.get(resolved_id)?;
            return match sub {
                None => Some(meta.clone()),
                Some(sub_path) => navigate_json(meta, sub_path),
            };
        }
        if field != "output" {
            return None;
        }
        let step_out = ctx.steps.get(resolved_id)?;
        match sub {
            None => {
                if let Some(parsed) = &step_out.parsed {
                    Some(parsed.clone())
                } else {
                    Some(Value::String(step_out.raw.clone()))
                }
            }
            Some(sub_path) => {
                let parsed = step_out.parsed.as_ref().or_else(|| None)?;
                navigate_json(parsed, sub_path)
            }
        }
    } else {
        None
    }
}

fn navigate_json(root: &Value, path: &str) -> Option<Value> {
    let mut cur = root;
    for seg in path.split('.') {
        if seg.is_empty() {
            return None;
        }
        match cur {
            Value::Object(map) => {
                cur = map.get(seg)?;
            }
            Value::Array(arr) => {
                let idx: usize = seg.parse().ok()?;
                cur = arr.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(cur.clone())
}

pub fn value_to_display_string(val: &Value) -> String {
    match val {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(_) | Value::Object(_) => serde_json::to_string(val).unwrap_or_default(),
    }
}

pub fn render_string(template: &str, ctx: &RunContext) -> Result<String, TemplateError> {
    let re = Regex::new(r"\{\{\s*([a-zA-Z0-9_.-]+)(\?)?\s*\}\}").expect("valid regex");
    let mut missing: Option<String> = None;
    let out = re.replace_all(template, |caps: &regex::Captures| {
        let path = &caps[1];
        let optional = caps.get(2).is_some();
        if let Some(val) = lookup_path(path, ctx) {
            value_to_display_string(&val)
        } else if optional || path.starts_with("input.") {
            // Optional `{{var?}}` or unprovided input fields render empty
            String::new()
        } else {
            if missing.is_none() {
                missing = Some(path.to_string());
            }
            String::new()
        }
    });
    if let Some(var) = missing {
        return Err(TemplateError::MissingVariable(var));
    }
    Ok(out.into_owned())
}

pub fn render_string_strict(template: &str, ctx: &RunContext) -> Result<String, TemplateError> {
    let re = Regex::new(r"\{\{\s*([a-zA-Z0-9_.-]+)\s*\}\}").expect("valid regex");
    let mut missing: Option<String> = None;
    let out = re.replace_all(template, |caps: &regex::Captures| {
        let path = &caps[1];
        match lookup_path(path, ctx) {
            Some(val) => value_to_display_string(&val),
            None => {
                if missing.is_none() {
                    missing = Some(path.to_string());
                }
                String::new()
            }
        }
    });
    if let Some(var) = missing {
        return Err(TemplateError::MissingVariable(var));
    }
    Ok(out.into_owned())
}

pub fn render_json_value(value: &Value, ctx: &RunContext) -> Result<Value, TemplateError> {
    let exact_re = Regex::new(r"^\{\{\s*([a-zA-Z0-9_.-]+)(\?)?\s*\}\}$").expect("valid regex");
    match value {
        Value::String(s) => {
            if let Some(caps) = exact_re.captures(s.trim()) {
                let path = &caps[1];
                let optional = caps.get(2).is_some();
                if let Some(found) = lookup_path(path, ctx) {
                    return Ok(found);
                }
                if optional || path.starts_with("input.") {
                    return Ok(Value::String(String::new()));
                }
                return Err(TemplateError::MissingVariable(path.to_string()));
            }
            Ok(Value::String(render_string(s, ctx)?))
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(render_json_value(item, ctx)?);
            }
            Ok(Value::Array(out))
        }
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k.clone(), render_json_value(v, ctx)?);
            }
            Ok(Value::Object(out))
        }
        _ => Ok(value.clone()),
    }
}

pub fn render_tool_args(args: &BTreeMap<String, Value>, ctx: &RunContext) -> Result<Value, TemplateError> {
    let mut map = serde_json::Map::with_capacity(args.len());
    for (k, v) in args {
        map.insert(k.clone(), render_json_value(v, ctx)?);
    }
    Ok(Value::Object(map))
}

pub fn extract_input_fields_from_str(text: &str) -> Vec<String> {
    let re = Regex::new(r"\{\{\s*input\.([a-zA-Z0-9_]+)").expect("valid regex");
    let mut seen = BTreeSet::new();
    for caps in re.captures_iter(text) {
        seen.insert(caps[1].to_string());
    }
    seen.into_iter().collect()
}
