use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StepOutputValue {
    pub raw: String,
    #[serde(default)]
    pub parsed: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EvidenceEntry {
    pub step_id: String,
    pub visit: usize,
    pub text: String,
}

impl EvidenceEntry {
    pub fn formatted(&self) -> String {
        format!("[{} #{}]\n{}", self.step_id, self.visit, self.text)
    }
}

impl<'de> Deserialize<'de> for EvidenceEntry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Structured {
                step_id: String,
                visit: usize,
                text: String,
            },
            LegacyString(String),
        }

        match Repr::deserialize(deserializer)? {
            Repr::Structured {
                step_id,
                visit,
                text,
            } => Ok(Self {
                step_id,
                visit,
                text,
            }),
            Repr::LegacyString(raw) => {
                if let Some((header, body)) = raw.split_once("]\n") {
                    if let Some(inner) = header.strip_prefix('[') {
                        if let Some((step_id, visit_str)) = inner.rsplit_once(" #") {
                            if let Ok(visit) = visit_str.trim().parse::<usize>() {
                                return Ok(Self {
                                    step_id: step_id.to_string(),
                                    visit,
                                    text: body.to_string(),
                                });
                            }
                        }
                    }
                }
                Ok(Self {
                    step_id: String::new(),
                    visit: 1,
                    text: raw,
                })
            }
        }
    }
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
    pub context_entries: Vec<EvidenceEntry>,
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
    #[serde(default)]
    pub run_timezone: String,
    #[serde(default)]
    pub run_now: String,
    #[serde(default)]
    pub actor: Option<crate::config::actors::Actor>,
    #[serde(default)]
    pub conversation: Option<crate::engine::conversation::ConversationContext>,
    #[serde(skip)]
    pub extra_scope: serde_json::Map<String, Value>,
}

impl RunContext {
    pub fn effective_actor(&self) -> crate::config::actors::Actor {
        self.actor
            .clone()
            .unwrap_or_else(crate::config::actors::Actor::local)
    }

    pub fn effective_run_timezone(&self) -> String {
        if !self.run_timezone.is_empty() {
            return self.run_timezone.clone();
        }
        crate::config::workspace::system_iana_timezone()
    }

    pub fn effective_run_now(&self) -> String {
        if !self.run_now.is_empty() {
            return self.run_now.clone();
        }
        let tz = if self.run_timezone.is_empty() {
            None
        } else {
            Some(self.run_timezone.as_str())
        };
        crate::config::workspace::capture_run_time_metadata(tz).1
    }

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

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PartialExpandError {
    #[error("Prompt partial `{name}` not found in prompts/")]
    UnknownPartial { name: String },
    #[error("Circular prompt partial include detected: {cycle}")]
    Cycle { cycle: String },
    #[error("Prompt partial include depth exceeded maximum (5) at `{name}`")]
    DepthExceeded { name: String },
}

impl PartialExpandError {
    pub fn code(&self) -> &'static str {
        match self {
            PartialExpandError::UnknownPartial { .. } => "UNKNOWN_PARTIAL",
            PartialExpandError::Cycle { .. } => "PARTIAL_CYCLE",
            PartialExpandError::DepthExceeded { .. } => "PARTIAL_DEPTH_EXCEEDED",
        }
    }
}

pub const MAX_PARTIAL_DEPTH: usize = 5;

pub fn has_partial_syntax(text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\{\{\s*>[^}]*\}\}").expect("valid partial regex"));
    re.is_match(text)
}

fn resolve_partial_file(workspace_dir: &Path, raw_name: &str) -> Result<std::path::PathBuf, PartialExpandError> {
    let name = raw_name.trim();
    if name.is_empty()
        || name.starts_with('/')
        || name.starts_with('\\')
        || name.contains(':')
        || name.contains('\\')
    {
        return Err(PartialExpandError::UnknownPartial {
            name: name.to_string(),
        });
    }
    let rel_clean = name.strip_suffix(".md").unwrap_or(name);
    let mut path = workspace_dir.join("prompts");
    let mut parts = rel_clean.split('/').peekable();
    while let Some(seg) = parts.next() {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(PartialExpandError::UnknownPartial {
                name: name.to_string(),
            });
        }
        if parts.peek().is_none() {
            path.push(format!("{seg}.md"));
        } else {
            path.push(seg);
        }
    }
    if !path.is_file() {
        return Err(PartialExpandError::UnknownPartial {
            name: name.to_string(),
        });
    }
    Ok(path)
}

pub fn expand_prompt_partials(
    template: &str,
    workspace_dir: &Path,
) -> Result<String, PartialExpandError> {
    let mut stack = Vec::new();
    expand_prompt_partials_inner(template, workspace_dir, &mut stack)
}

fn expand_prompt_partials_inner(
    template: &str,
    workspace_dir: &Path,
    stack: &mut Vec<String>,
) -> Result<String, PartialExpandError> {
    if !template.contains("{{") {
        return Ok(template.to_string());
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"\{\{\s*>\s*([^\}]*?)\s*\}\}").expect("valid partial include regex")
    });
    if !re.is_match(template) {
        return Ok(template.to_string());
    }

    let mut out = String::with_capacity(template.len());
    let mut last_end = 0;
    for cap in re.captures_iter(template) {
        let full = cap.get(0).expect("full match");
        out.push_str(&template[last_end..full.start()]);
        last_end = full.end();

        let raw_name = cap[1].trim();
        let norm_name = raw_name.strip_suffix(".md").unwrap_or(raw_name).to_string();
        if let Some(pos) = stack.iter().position(|x| x == &norm_name) {
            let cycle = format!("{} -> {}", stack[pos..].join(" -> "), norm_name);
            return Err(PartialExpandError::Cycle { cycle });
        }
        if stack.len() >= MAX_PARTIAL_DEPTH {
            return Err(PartialExpandError::DepthExceeded {
                name: raw_name.to_string(),
            });
        }

        let partial_path = resolve_partial_file(workspace_dir, raw_name)?;
        let content = std::fs::read_to_string(&partial_path).map_err(|_| {
            PartialExpandError::UnknownPartial {
                name: raw_name.to_string(),
            }
        })?;
        let trimmed_content = content
            .strip_suffix("\r\n")
            .or_else(|| content.strip_suffix('\n'))
            .unwrap_or(&content);

        stack.push(norm_name);
        let expanded = expand_prompt_partials_inner(trimmed_content, workspace_dir, stack);
        stack.pop();
        out.push_str(&expanded?);
    }
    out.push_str(&template[last_end..]);
    Ok(out)
}

pub fn lookup_path(path: &str, ctx: &RunContext) -> Option<Value> {
    let trimmed = path.trim();
    if trimmed == "conversation" {
        return Some(Value::String(
            ctx.conversation
                .as_ref()
                .map(|c| c.format_markdown())
                .unwrap_or_default(),
        ));
    }
    if let Some(rest) = trimmed.strip_prefix("conversation.") {
        if rest == "key" {
            return Some(
                ctx.conversation
                    .as_ref()
                    .map(|c| Value::String(c.key.clone()))
                    .unwrap_or(Value::Null),
            );
        }
        if rest == "turns" {
            return Some(
                ctx.conversation
                    .as_ref()
                    .map(|c| c.template_turns_value())
                    .unwrap_or_else(|| Value::Array(Vec::new())),
            );
        }
        if let Some(sub) = rest.strip_prefix("turns.") {
            let turns_val = ctx
                .conversation
                .as_ref()
                .map(|c| c.template_turns_value())
                .unwrap_or_else(|| Value::Array(Vec::new()));
            return navigate_json(&turns_val, sub);
        }
        if rest == "last" {
            return Some(
                ctx.conversation
                    .as_ref()
                    .map(|c| c.template_last_value())
                    .unwrap_or(Value::Null),
            );
        }
        if let Some(sub) = rest.strip_prefix("last.") {
            let last_val = ctx
                .conversation
                .as_ref()
                .map(|c| c.template_last_value())
                .unwrap_or(Value::Null);
            return navigate_json(&last_val, sub);
        }
        return None;
    }
    if trimmed == "context" {
        let joined = ctx
            .context_entries
            .iter()
            .map(EvidenceEntry::formatted)
            .collect::<Vec<_>>()
            .join("\n\n");
        return Some(Value::String(joined));
    }
    if let Some(rest) = trimmed.strip_prefix("context.") {
        if let Some(step_id) = rest.strip_suffix(".last") {
            if !step_id.is_empty() {
                let latest = ctx
                    .context_entries
                    .iter()
                    .rev()
                    .find(|e| e.step_id == step_id)
                    .map(|e| e.text.clone())
                    .unwrap_or_default();
                return Some(Value::String(latest));
            }
        } else if !rest.is_empty() {
            let joined = ctx
                .context_entries
                .iter()
                .filter(|e| e.step_id == rest)
                .map(EvidenceEntry::formatted)
                .collect::<Vec<_>>()
                .join("\n\n");
            return Some(Value::String(joined));
        }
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
    if trimmed == "run.timezone" {
        return Some(Value::String(ctx.effective_run_timezone()));
    }
    if trimmed == "run.now" {
        return Some(Value::String(ctx.effective_run_now()));
    }
    if trimmed == "run.actor" {
        return serde_json::to_value(ctx.effective_actor()).ok();
    }
    if let Some(rest) = trimmed.strip_prefix("run.actor.") {
        let actor_val = serde_json::to_value(ctx.effective_actor()).ok()?;
        return navigate_json(&actor_val, rest);
    }
    if trimmed == "run" {
        return Some(serde_json::json!({
            "timezone": ctx.effective_run_timezone(),
            "now": ctx.effective_run_now(),
            "actor": ctx.effective_actor(),
        }));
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
    } else if !ctx.extra_scope.is_empty() {
        let mut parts = trimmed.splitn(2, '.');
        let root = parts.next()?;
        let val = ctx.extra_scope.get(root)?;
        match parts.next() {
            None => Some(val.clone()),
            Some(sub) => navigate_json(val, sub),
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

fn expand_each_blocks(template: &str, ctx: &RunContext) -> Result<String, TemplateError> {
    if !template.contains("{{#each") {
        return Ok(template.to_string());
    }
    static OPEN_RE: OnceLock<Regex> = OnceLock::new();
    let open_re =
        OPEN_RE.get_or_init(|| Regex::new(r"\{\{\s*#each\s+([a-zA-Z0-9_.-]+)\s*\}\}").expect("valid regex"));
    let mut cur = template.to_string();
    while let Some(cap) = open_re.captures(&cur) {
        let m = cap.get(0).expect("full match");
        let start = m.start();
        let body_start = m.end();
        let path = cap[1].to_string();
        let Some(rel_close) = cur[body_start..].find("{{/each}}") else {
            break;
        };
        let body_end = body_start + rel_close;
        let close_end = body_end + "{{/each}}".len();
        let body = &cur[body_start..body_end];

        let mut rendered_items = String::new();
        match lookup_path(&path, ctx) {
            Some(Value::Array(items)) => {
                for (idx, item) in items.iter().enumerate() {
                    let mut item_ctx = ctx.clone();
                    item_ctx.item = Some(("this".to_string(), item.clone()));
                    item_ctx.item_index = Some(idx);
                    if let Some(obj) = item.as_object() {
                        for (k, v) in obj {
                            item_ctx
                                .extra_scope
                                .entry(k.clone())
                                .or_insert_with(|| v.clone());
                        }
                    }
                    let chunk = body.replace("{{@index}}", &idx.to_string());
                    rendered_items.push_str(&render_string(&chunk, &item_ctx)?);
                }
            }
            Some(Value::Null) => {}
            Some(_) => {}
            None => return Err(TemplateError::MissingVariable(path)),
        }
        cur.replace_range(start..close_end, &rendered_items);
    }
    Ok(cur)
}

pub fn render_string(template: &str, ctx: &RunContext) -> Result<String, TemplateError> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let expanded = expand_each_blocks(template, ctx)?;
    let re = RE.get_or_init(|| Regex::new(r"\{\{\s*([a-zA-Z0-9_.-]+)(\?)?\s*\}\}").expect("valid regex"));
    let mut missing: Option<String> = None;
    let out = re.replace_all(&expanded, |caps: &regex::Captures| {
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
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\{\{\s*([a-zA-Z0-9_.-]+)\s*\}\}").expect("valid regex"));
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
    static EXACT_RE: OnceLock<Regex> = OnceLock::new();
    let exact_re =
        EXACT_RE.get_or_init(|| Regex::new(r"^\{\{\s*([a-zA-Z0-9_.-]+)(\?)?\s*\}\}$").expect("valid regex"));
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
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\{\{\s*input\.([a-zA-Z0-9_]+)").expect("valid regex"));
    let mut seen = BTreeSet::new();
    for caps in re.captures_iter(text) {
        seen.insert(caps[1].to_string());
    }
    seen.into_iter().collect()
}
