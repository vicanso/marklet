use std::borrow::Cow;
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

fn resolve_partial_file(
    workspace_dir: &Path,
    marklet_home: Option<&Path>,
    raw_name: &str,
) -> Result<std::path::PathBuf, PartialExpandError> {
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
    let mut rel = std::path::PathBuf::from("prompts");
    let mut parts = rel_clean.split('/').peekable();
    while let Some(seg) = parts.next() {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(PartialExpandError::UnknownPartial {
                name: name.to_string(),
            });
        }
        if parts.peek().is_none() {
            rel.push(format!("{seg}.md"));
        } else {
            rel.push(seg);
        }
    }
    let ws_candidate = workspace_dir.join(&rel);
    if ws_candidate.is_file() {
        return Ok(ws_candidate);
    }
    if let Some(home) = marklet_home {
        let global_candidate = home.join(&rel);
        if global_candidate.is_file() {
            return Ok(global_candidate);
        }
    }
    Err(PartialExpandError::UnknownPartial {
        name: name.to_string(),
    })
}

pub fn expand_prompt_partials(
    template: &str,
    workspace_dir: &Path,
) -> Result<String, PartialExpandError> {
    let env_home = std::env::var_os("MARKLET_HOME").map(std::path::PathBuf::from);
    expand_prompt_partials_with_home(template, workspace_dir, env_home.as_deref())
}

pub fn expand_prompt_partials_with_home(
    template: &str,
    workspace_dir: &Path,
    marklet_home: Option<&Path>,
) -> Result<String, PartialExpandError> {
    let mut stack = Vec::new();
    expand_prompt_partials_inner(template, workspace_dir, marklet_home, &mut stack)
}

fn expand_prompt_partials_inner(
    template: &str,
    workspace_dir: &Path,
    marklet_home: Option<&Path>,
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

        let partial_path = resolve_partial_file(workspace_dir, marklet_home, raw_name)?;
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
        let expanded =
            expand_prompt_partials_inner(trimmed_content, workspace_dir, marklet_home, stack);
        stack.pop();
        out.push_str(&expanded?);
    }
    out.push_str(&template[last_end..]);
    Ok(out)
}

/// Borrowed template evaluation overlay avoiding full `RunContext` clones on hot paths.
#[derive(Clone, Copy)]
pub struct TemplateScope<'a> {
    pub ctx: &'a RunContext,
    pub item: Option<(&'a str, &'a Value)>,
    pub item_index: Option<usize>,
    pub step_output_override: Option<(&'a str, &'a str, Option<&'a Value>)>,
    pub extra_object: Option<&'a serde_json::Map<String, Value>>,
    pub parent: Option<&'a TemplateScope<'a>>,
}

impl<'a> TemplateScope<'a> {
    pub fn new(ctx: &'a RunContext) -> Self {
        Self {
            ctx,
            item: None,
            item_index: None,
            step_output_override: None,
            extra_object: None,
            parent: None,
        }
    }

    pub fn with_item(&self, var_name: &'a str, val: &'a Value, idx: usize) -> Self {
        Self {
            ctx: self.ctx,
            item: Some((var_name, val)),
            item_index: Some(idx),
            step_output_override: self.step_output_override,
            extra_object: self.extra_object,
            parent: self.parent,
        }
    }

    pub fn with_step_output(
        &self,
        step_id: &'a str,
        raw: &'a str,
        parsed: Option<&'a Value>,
    ) -> Self {
        Self {
            ctx: self.ctx,
            item: self.item,
            item_index: self.item_index,
            step_output_override: Some((step_id, raw, parsed)),
            extra_object: self.extra_object,
            parent: self.parent,
        }
    }

    fn with_each_item(&'a self, item: &'a Value, idx: usize) -> Self {
        Self {
            ctx: self.ctx,
            item: Some(("this", item)),
            item_index: Some(idx),
            step_output_override: self.step_output_override,
            extra_object: item.as_object(),
            parent: Some(self),
        }
    }
}

fn navigate_turn_view<'a>(
    turn: &'a crate::engine::conversation::ConversationTurnView,
    sub: &str,
) -> Option<Cow<'a, Value>> {
    let (head, tail) = match sub.split_once('.') {
        Some((h, t)) => (h, Some(t)),
        None => (sub, None),
    };
    if head.is_empty() {
        return None;
    }
    match head {
        "run_id" if tail.is_none() => Some(Cow::Owned(Value::String(turn.run_id.clone()))),
        "actor" if tail.is_none() => Some(Cow::Owned(Value::String(turn.actor.clone()))),
        "at" if tail.is_none() => Some(Cow::Owned(Value::String(turn.at.clone()))),
        "input" => match tail {
            None => Some(Cow::Borrowed(&turn.input)),
            Some(p) => navigate_json_ref(&turn.input, p).map(Cow::Borrowed),
        },
        "output" => match tail {
            None => Some(Cow::Borrowed(&turn.output)),
            Some(p) => navigate_json_ref(&turn.output, p).map(Cow::Borrowed),
        },
        _ => None,
    }
}

fn lookup_extra_chain<'a>(scope: &'a TemplateScope<'a>, key: &str) -> Option<&'a Value> {
    if let Some(parent) = scope.parent
        && let Some(v) = lookup_extra_chain(parent, key)
    {
        return Some(v);
    }
    scope.extra_object.and_then(|obj| obj.get(key))
}

pub fn lookup_path(path: &str, ctx: &RunContext) -> Option<Value> {
    lookup_path_in_scope(path, &TemplateScope::new(ctx)).map(Cow::into_owned)
}

pub fn lookup_path_in_scope<'a>(
    path: &str,
    scope: &'a TemplateScope<'a>,
) -> Option<Cow<'a, Value>> {
    let ctx = scope.ctx;
    let trimmed = path.trim();
    if trimmed == "conversation" {
        return Some(Cow::Owned(Value::String(
            ctx.conversation
                .as_ref()
                .map(|c| c.format_markdown())
                .unwrap_or_default(),
        )));
    }
    if let Some(rest) = trimmed.strip_prefix("conversation.") {
        if rest == "key" {
            return Some(Cow::Owned(
                ctx.conversation
                    .as_ref()
                    .map(|c| Value::String(c.key.clone()))
                    .unwrap_or(Value::Null),
            ));
        }
        if rest == "summary" {
            return Some(Cow::Owned(Value::String(
                ctx.conversation
                    .as_ref()
                    .and_then(|c| c.summary.clone())
                    .unwrap_or_default(),
            )));
        }
        if rest == "turns" {
            return Some(Cow::Owned(
                ctx.conversation
                    .as_ref()
                    .map(|c| c.template_turns_value())
                    .unwrap_or_else(|| Value::Array(Vec::new())),
            ));
        }
        if let Some(sub) = rest.strip_prefix("turns.") {
            let (idx_str, field_sub) = match sub.split_once('.') {
                Some((h, t)) => (h, Some(t)),
                None => (sub, None),
            };
            let idx: usize = idx_str.parse().ok()?;
            let turn = ctx.conversation.as_ref()?.turns.get(idx)?;
            return match field_sub {
                None => Some(Cow::Owned(turn.to_template_value())),
                Some(r) => navigate_turn_view(turn, r),
            };
        }
        if rest == "last" {
            return Some(Cow::Owned(
                ctx.conversation
                    .as_ref()
                    .map(|c| c.template_last_value())
                    .unwrap_or(Value::Null),
            ));
        }
        if let Some(sub) = rest.strip_prefix("last.") {
            let turn = ctx.conversation.as_ref()?.last_turn()?;
            return navigate_turn_view(turn, sub);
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
        return Some(Cow::Owned(Value::String(joined)));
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
                return Some(Cow::Owned(Value::String(latest)));
            }
        } else if !rest.is_empty() {
            let joined = ctx
                .context_entries
                .iter()
                .filter(|e| e.step_id == rest)
                .map(EvidenceEntry::formatted)
                .collect::<Vec<_>>()
                .join("\n\n");
            return Some(Cow::Owned(Value::String(joined)));
        }
    }
    if trimmed == "state" {
        return Some(Cow::Owned(Value::Object(ctx.state.clone())));
    }
    if let Some(rest) = trimmed.strip_prefix("state.") {
        let mut parts = rest.splitn(2, '.');
        let key = parts.next()?;
        let val = ctx.state.get(key)?;
        return match parts.next() {
            None => Some(Cow::Borrowed(val)),
            Some(sub) => navigate_json_ref(val, sub).map(Cow::Borrowed),
        };
    }
    if trimmed == "item_index" {
        return scope
            .item_index
            .or(ctx.item_index)
            .map(|i| Cow::Owned(Value::Number(i.into())));
    }
    let active_item = scope
        .item
        .or_else(|| ctx.item.as_ref().map(|(k, v)| (k.as_str(), v)));
    if let Some((var_name, val)) = active_item {
        if trimmed == var_name {
            return Some(Cow::Borrowed(val));
        }
        if let Some(rest) = trimmed.strip_prefix(var_name).and_then(|s| s.strip_prefix('.')) {
            return navigate_json_ref(val, rest).map(Cow::Borrowed);
        }
    }
    if trimmed == "loop.step_count" {
        return Some(Cow::Owned(Value::Number(ctx.executed_steps.into())));
    }
    if let Some(step_id) = trimmed.strip_prefix("loop.visits.") {
        if step_id.is_empty() {
            return None;
        }
        let visits = ctx.step_visits.get(step_id).copied().unwrap_or(0);
        return Some(Cow::Owned(Value::Number(visits.into())));
    }
    if let Some(rest) = trimmed.strip_prefix("input.") {
        return navigate_json_ref(&ctx.input, rest).map(Cow::Borrowed);
    }
    if trimmed == "run.timezone" {
        return Some(Cow::Owned(Value::String(ctx.effective_run_timezone())));
    }
    if trimmed == "run.now" {
        return Some(Cow::Owned(Value::String(ctx.effective_run_now())));
    }
    if trimmed == "run.actor" {
        let actor_val = match &ctx.actor {
            Some(a) => serde_json::to_value(a).ok()?,
            None => serde_json::to_value(crate::config::actors::Actor::local()).ok()?,
        };
        return Some(Cow::Owned(actor_val));
    }
    if let Some(rest) = trimmed.strip_prefix("run.actor.") {
        let actor_val = match &ctx.actor {
            Some(a) => serde_json::to_value(a).ok()?,
            None => serde_json::to_value(crate::config::actors::Actor::local()).ok()?,
        };
        return navigate_json_ref(&actor_val, rest).cloned().map(Cow::Owned);
    }
    if trimmed == "run" {
        return Some(Cow::Owned(serde_json::json!({
            "timezone": ctx.effective_run_timezone(),
            "now": ctx.effective_run_now(),
            "actor": ctx.effective_actor(),
        })));
    }
    if trimmed == "input" {
        return Some(Cow::Borrowed(&ctx.input));
    }
    if let Some(rest) = trimmed.strip_prefix("steps.") {
        let mut parts = rest.splitn(3, '.');
        let step_id = parts.next()?;
        let field = parts.next()?;
        let sub = parts.next();
        if step_id == "prev" && field == "id" {
            return match sub {
                None => scope
                    .step_output_override
                    .map(|(ov_id, _, _)| ov_id)
                    .or(ctx.last_output_step_id.as_deref())
                    .map(|id| Cow::Owned(Value::String(id.to_string()))),
                Some(_) => None,
            };
        }
        let resolved_id = if step_id == "prev" {
            scope
                .step_output_override
                .map(|(ov_id, _, _)| ov_id)
                .or(ctx.last_output_step_id.as_deref())?
        } else {
            step_id
        };
        if field == "error" {
            return match sub {
                None => ctx
                    .step_errors
                    .get(resolved_id)
                    .map(|e| Cow::Owned(Value::String(e.clone()))),
                Some(_) => None,
            };
        }
        if field == "meta" {
            let meta = ctx.step_meta.get(resolved_id)?;
            return match sub {
                None => Some(Cow::Borrowed(meta)),
                Some(sub_path) => navigate_json_ref(meta, sub_path).map(Cow::Borrowed),
            };
        }
        if field != "output" {
            return None;
        }
        if let Some((ov_id, ov_raw, ov_parsed)) = scope.step_output_override
            && resolved_id == ov_id
        {
            return match sub {
                None => Some(match ov_parsed {
                    Some(parsed) => Cow::Borrowed(parsed),
                    None => Cow::Owned(Value::String(ov_raw.to_string())),
                }),
                Some(sub_path) => navigate_json_ref(ov_parsed?, sub_path).map(Cow::Borrowed),
            };
        }
        let step_out = ctx.steps.get(resolved_id)?;
        match sub {
            None => {
                if let Some(parsed) = &step_out.parsed {
                    Some(Cow::Borrowed(parsed))
                } else {
                    Some(Cow::Owned(Value::String(step_out.raw.clone())))
                }
            }
            Some(sub_path) => {
                let parsed = step_out.parsed.as_ref()?;
                navigate_json_ref(parsed, sub_path).map(Cow::Borrowed)
            }
        }
    } else if !ctx.extra_scope.is_empty()
        || scope.extra_object.is_some()
        || scope.parent.is_some()
    {
        let mut parts = trimmed.splitn(2, '.');
        let root = parts.next()?;
        let val = ctx
            .extra_scope
            .get(root)
            .or_else(|| lookup_extra_chain(scope, root))?;
        match parts.next() {
            None => Some(Cow::Borrowed(val)),
            Some(sub) => navigate_json_ref(val, sub).map(Cow::Borrowed),
        }
    } else {
        None
    }
}

fn navigate_json_ref<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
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
    Some(cur)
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

fn expand_each_blocks_with_scope(
    template: &str,
    scope: &TemplateScope<'_>,
) -> Result<String, TemplateError> {
    if !template.contains("{{#each") {
        return Ok(template.to_string());
    }
    static OPEN_RE: OnceLock<Regex> = OnceLock::new();
    let open_re = OPEN_RE
        .get_or_init(|| Regex::new(r"\{\{\s*#each\s+([a-zA-Z0-9_.-]+)\s*\}\}").expect("valid regex"));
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
        let has_index = body.contains("{{@index}}");

        let mut rendered_items = String::new();
        match lookup_path_in_scope(&path, scope) {
            Some(found) => {
                if let Value::Array(items) = found.as_ref() {
                    for (idx, item) in items.iter().enumerate() {
                        let item_scope = scope.with_each_item(item, idx);
                        if has_index {
                            let chunk = body.replace("{{@index}}", &idx.to_string());
                            rendered_items
                                .push_str(&render_string_with_scope(&chunk, &item_scope)?);
                        } else {
                            rendered_items
                                .push_str(&render_string_with_scope(body, &item_scope)?);
                        }
                    }
                }
            }
            None => return Err(TemplateError::MissingVariable(path)),
        }
        cur.replace_range(start..close_end, &rendered_items);
    }
    Ok(cur)
}

pub fn render_string(template: &str, ctx: &RunContext) -> Result<String, TemplateError> {
    render_string_with_scope(template, &TemplateScope::new(ctx))
}

pub fn render_string_with_scope(
    template: &str,
    scope: &TemplateScope<'_>,
) -> Result<String, TemplateError> {
    if !template.contains("{{") {
        return Ok(template.to_string());
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    let expanded = expand_each_blocks_with_scope(template, scope)?;
    let re = RE
        .get_or_init(|| Regex::new(r"\{\{\s*([a-zA-Z0-9_.-]+)(\?)?\s*\}\}").expect("valid regex"));
    let mut missing: Option<String> = None;
    let out = re.replace_all(&expanded, |caps: &regex::Captures| {
        let path = &caps[1];
        let optional = caps.get(2).is_some();
        if let Some(val) = lookup_path_in_scope(path, scope) {
            value_to_display_string(val.as_ref())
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
    render_string_strict_with_scope(template, &TemplateScope::new(ctx))
}

pub fn render_string_strict_with_scope(
    template: &str,
    scope: &TemplateScope<'_>,
) -> Result<String, TemplateError> {
    if !template.contains("{{") {
        return Ok(template.to_string());
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\{\{\s*([a-zA-Z0-9_.-]+)\s*\}\}").expect("valid regex"));
    let mut missing: Option<String> = None;
    let out = re.replace_all(template, |caps: &regex::Captures| {
        let path = &caps[1];
        match lookup_path_in_scope(path, scope) {
            Some(val) => value_to_display_string(val.as_ref()),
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
    render_json_value_with_scope(value, &TemplateScope::new(ctx))
}

pub fn render_json_value_with_scope(
    value: &Value,
    scope: &TemplateScope<'_>,
) -> Result<Value, TemplateError> {
    static EXACT_RE: OnceLock<Regex> = OnceLock::new();
    match value {
        Value::String(s) => {
            if !s.contains("{{") {
                return Ok(Value::String(s.clone()));
            }
            let exact_re = EXACT_RE.get_or_init(|| {
                Regex::new(r"^\{\{\s*([a-zA-Z0-9_.-]+)(\?)?\s*\}\}$").expect("valid regex")
            });
            if let Some(caps) = exact_re.captures(s.trim()) {
                let path = &caps[1];
                let optional = caps.get(2).is_some();
                if let Some(found) = lookup_path_in_scope(path, scope) {
                    return Ok(found.into_owned());
                }
                if optional || path.starts_with("input.") {
                    return Ok(Value::String(String::new()));
                }
                return Err(TemplateError::MissingVariable(path.to_string()));
            }
            Ok(Value::String(render_string_with_scope(s, scope)?))
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(render_json_value_with_scope(item, scope)?);
            }
            Ok(Value::Array(out))
        }
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k.clone(), render_json_value_with_scope(v, scope)?);
            }
            Ok(Value::Object(out))
        }
        _ => Ok(value.clone()),
    }
}

pub fn render_tool_args(args: &BTreeMap<String, Value>, ctx: &RunContext) -> Result<Value, TemplateError> {
    render_tool_args_with_scope(args, &TemplateScope::new(ctx))
}

pub fn render_tool_args_with_scope(
    args: &BTreeMap<String, Value>,
    scope: &TemplateScope<'_>,
) -> Result<Value, TemplateError> {
    let mut map = serde_json::Map::with_capacity(args.len());
    for (k, v) in args {
        map.insert(k.clone(), render_json_value_with_scope(v, scope)?);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_partials_inherit_from_marklet_home_and_allow_workspace_override() {
        let dir = tempfile::TempDir::new().unwrap();
        let home = dir.path().join("home");
        let ws = home.join("workspaces/demo");
        std::fs::create_dir_all(home.join("prompts")).unwrap();
        std::fs::create_dir_all(ws.join("prompts")).unwrap();

        std::fs::write(home.join("prompts/global_only.md"), "Global line").unwrap();
        std::fs::write(home.join("prompts/header.md"), "Global header").unwrap();
        std::fs::write(ws.join("prompts/header.md"), "Workspace header").unwrap();

        let out = expand_prompt_partials_with_home(
            "{{> header}}\n{{> global_only}}",
            &ws,
            Some(&home),
        )
        .unwrap();
        assert_eq!(out, "Workspace header\nGlobal line");
    }
}
