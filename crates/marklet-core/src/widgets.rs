use std::collections::{BTreeMap, BTreeSet};

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::config::workflow::parse_kv_ttl_ms;

pub const MAX_WIDGET_ID_LEN: usize = 64;
pub const MAX_WIDGET_SPEC_BYTES: usize = 128 * 1024;
pub const MAX_WIDGET_CARDS_PER_WORKSPACE: usize = 64;
pub const MAX_WIDGET_LIST_ITEMS: usize = 30;
pub const MAX_WIDGET_METRICS: usize = 8;
pub const MAX_WIDGET_STATUS_ITEMS: usize = 16;
pub const MAX_WIDGET_BULLETS: usize = 16;
pub const MAX_WIDGET_SPARKLINE_POINTS: usize = 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetTone {
    #[default]
    Neutral,
    #[serde(alias = "accent")]
    Info,
    #[serde(alias = "up")]
    Success,
    Warn,
    Danger,
}

impl WidgetTone {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Neutral => "neutral",
            Self::Info => "info",
            Self::Success => "success",
            Self::Warn => "warn",
            Self::Danger => "danger",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetHealthState {
    Ok,
    Warn,
    Error,
    #[default]
    Unknown,
}

impl WidgetHealthState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Error => "error",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetTemplateKind {
    List,
    Metrics,
    Status,
    Text,
}

impl WidgetTemplateKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Metrics => "metrics",
            Self::Status => "status",
            Self::Text => "text",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetRefreshBinding {
    pub name: String,
    #[serde(default)]
    pub input: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetListItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trailing: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(default)]
    pub tone: WidgetTone,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetMetricItem {
    pub label: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(default)]
    pub tone: WidgetTone,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sparkline: Vec<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetStatusItem {
    pub label: String,
    #[serde(default)]
    pub state: WidgetHealthState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(
        default,
        alias = "checked_at",
        skip_serializing_if = "Option::is_none"
    )]
    pub checked_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetCardSpec {
    pub template: WidgetTemplateKind,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default)]
    pub tone: WidgetTone,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(
        default,
        alias = "stale_after",
        skip_serializing_if = "Option::is_none"
    )]
    pub stale_after: Option<String>,
    #[serde(
        default,
        alias = "refresh_workflow",
        skip_serializing_if = "Option::is_none"
    )]
    pub refresh_workflow: Option<WidgetRefreshBinding>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<WidgetListItem>,
    #[serde(
        default,
        alias = "empty_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub empty_text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub metrics: Vec<WidgetMetricItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub statuses: Vec<WidgetStatusItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bullets: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetCardRecord {
    pub workspace_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_name: Option<String>,
    pub widget_id: String,
    pub composite_id: String,
    pub spec: WidgetCardSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_after_ms: Option<u64>,
    pub created_at: String,
    pub updated_at: String,
}

/// Validates a widget card identifier (`[A-Za-z0-9][A-Za-z0-9._-]{0,63}`).
pub fn validate_widget_id(id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err("widget_invalid_id: widget id cannot be empty".to_string());
    }
    if id.len() > MAX_WIDGET_ID_LEN {
        return Err(format!(
            "widget_invalid_id: widget id `{id}` exceeds {MAX_WIDGET_ID_LEN} characters"
        ));
    }
    let mut bytes = id.bytes();
    let Some(first) = bytes.next() else {
        return Err("widget_invalid_id: widget id cannot be empty".to_string());
    };
    if !first.is_ascii_alphanumeric() {
        return Err(format!(
            "widget_invalid_id: widget id `{id}` must start with an ASCII letter or digit"
        ));
    }
    for b in bytes {
        if !(b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) {
            return Err(format!(
                "widget_invalid_id: widget id `{id}` may only contain ASCII letters, digits, '.', '_', or '-'"
            ));
        }
    }
    Ok(())
}

/// Validates a widget deep-link or external URL (`marklet://`, `https://`, `http://` only).
pub fn validate_widget_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("widget_invalid_url: url cannot be blank".to_string());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(format!(
            "widget_invalid_url: url `{trimmed}` must not contain whitespace or control characters"
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("marklet://") {
        if rest.is_empty() {
            return Err("widget_invalid_url: marklet:// url requires a route".to_string());
        }
        return Ok(format!("marklet://{}", &trimmed["marklet://".len()..]));
    }
    if let Some(rest) = lower.strip_prefix("https://") {
        if rest.is_empty() {
            return Err("widget_invalid_url: https:// url requires a host".to_string());
        }
        return Ok(format!("https://{}", &trimmed["https://".len()..]));
    }
    if let Some(rest) = lower.strip_prefix("http://") {
        if rest.is_empty() {
            return Err("widget_invalid_url: http:// url requires a host".to_string());
        }
        return Ok(format!("http://{}", &trimmed["http://".len()..]));
    }
    Err(format!(
        "widget_invalid_url: url `{trimmed}` must use marklet://, https://, or http://"
    ))
}

/// Parses an optional `staleAfter` duration string (`1s`..=`30d`).
pub fn parse_optional_stale_after_ms(raw: Option<&str>) -> Result<Option<u64>, String> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    parse_kv_ttl_ms(s)
        .map(Some)
        .map_err(|e| format!("widget_invalid_stale_after: {e}"))
}

fn clean_opt(v: Option<String>) -> Option<String> {
    v.and_then(|s| {
        let t = s.trim();
        if t.is_empty() {
            None
        } else {
            Some(t.to_string())
        }
    })
}

fn clean_opt_url(v: Option<String>) -> Result<Option<String>, String> {
    match clean_opt(v) {
        Some(raw) => validate_widget_url(&raw).map(Some),
        None => Ok(None),
    }
}

fn tone_to_health_state(tone: WidgetTone) -> WidgetHealthState {
    match tone {
        WidgetTone::Success => WidgetHealthState::Ok,
        WidgetTone::Warn => WidgetHealthState::Warn,
        WidgetTone::Danger => WidgetHealthState::Error,
        WidgetTone::Neutral | WidgetTone::Info => WidgetHealthState::Unknown,
    }
}

impl WidgetCardSpec {
    /// Validates, normalizes, and returns `(normalized_spec, stale_after_ms)`.
    pub fn validate_and_normalize(mut self) -> Result<(Self, Option<u64>), String> {
        self.title = self.title.trim().to_string();
        if self.title.is_empty() {
            return Err("widget_invalid_spec: title cannot be empty".to_string());
        }
        self.subtitle = clean_opt(self.subtitle);
        self.icon = clean_opt(self.icon);
        self.badge = clean_opt(self.badge);
        self.url = clean_opt_url(self.url)?;
        self.empty_text = clean_opt(self.empty_text);
        self.summary = clean_opt(self.summary);
        self.headline = clean_opt(self.headline);
        self.body = clean_opt(self.body);
        self.footer = clean_opt(self.footer);

        self.stale_after = clean_opt(self.stale_after);
        let stale_after_ms = parse_optional_stale_after_ms(self.stale_after.as_deref())?;

        if let Some(ref mut rw) = self.refresh_workflow {
            rw.name = rw.name.trim().to_string();
            if rw.name.is_empty() {
                return Err(
                    "widget_invalid_spec: refreshWorkflow.name cannot be empty".to_string(),
                );
            }
        }

        if self.items.len() > MAX_WIDGET_LIST_ITEMS {
            self.items.truncate(MAX_WIDGET_LIST_ITEMS);
        }
        for (idx, item) in self.items.iter_mut().enumerate() {
            item.id = clean_opt(item.id.take());
            item.title = item.title.trim().to_string();
            if item.title.is_empty() {
                return Err(format!(
                    "widget_invalid_spec: items[{idx}].title cannot be empty"
                ));
            }
            item.subtitle = clean_opt(item.subtitle.take());
            item.trailing = clean_opt(item.trailing.take());
            item.badge = clean_opt(item.badge.take());
            item.url = clean_opt_url(item.url.take())?;
        }

        if self.metrics.len() > MAX_WIDGET_METRICS {
            return Err(format!(
                "widget_too_many_metrics: metrics count {} exceeds maximum {MAX_WIDGET_METRICS}",
                self.metrics.len()
            ));
        }
        for (idx, metric) in self.metrics.iter_mut().enumerate() {
            metric.label = metric.label.trim().to_string();
            metric.value = metric.value.trim().to_string();
            if metric.label.is_empty() {
                return Err(format!(
                    "widget_invalid_spec: metrics[{idx}].label cannot be empty"
                ));
            }
            if metric.value.is_empty() {
                return Err(format!(
                    "widget_invalid_spec: metrics[{idx}].value cannot be empty"
                ));
            }
            metric.delta = clean_opt(metric.delta.take());
            metric.hint = clean_opt(metric.hint.take());
            metric.url = clean_opt_url(metric.url.take())?;
            for point in &metric.sparkline {
                if !point.is_finite() {
                    return Err(format!(
                        "widget_invalid_spec: metrics[{idx}].sparkline contains non-finite value"
                    ));
                }
            }
            if metric.sparkline.len() > MAX_WIDGET_SPARKLINE_POINTS {
                let start = metric.sparkline.len() - MAX_WIDGET_SPARKLINE_POINTS;
                metric.sparkline = metric.sparkline.split_off(start);
            }
        }

        if self.statuses.is_empty()
            && self.template == WidgetTemplateKind::Status
            && !self.items.is_empty()
        {
            self.statuses = self
                .items
                .drain(..)
                .take(MAX_WIDGET_STATUS_ITEMS)
                .map(|item| WidgetStatusItem {
                    label: item.title,
                    state: tone_to_health_state(item.tone),
                    detail: item.subtitle,
                    checked_at: item.trailing,
                    url: item.url,
                })
                .collect();
        }
        if self.statuses.len() > MAX_WIDGET_STATUS_ITEMS {
            self.statuses.truncate(MAX_WIDGET_STATUS_ITEMS);
        }
        for (idx, status) in self.statuses.iter_mut().enumerate() {
            status.label = status.label.trim().to_string();
            if status.label.is_empty() {
                return Err(format!(
                    "widget_invalid_spec: statuses[{idx}].label cannot be empty"
                ));
            }
            status.detail = clean_opt(status.detail.take());
            status.checked_at = clean_opt(status.checked_at.take());
            status.url = clean_opt_url(status.url.take())?;
        }

        self.bullets = self
            .bullets
            .into_iter()
            .filter_map(|b| {
                let trimmed = b.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            })
            .take(MAX_WIDGET_BULLETS)
            .collect();

        if self.template == WidgetTemplateKind::Text
            && self.summary.is_none()
            && self.headline.is_none()
            && self.body.is_none()
            && self.bullets.is_empty()
        {
            return Err(
                "widget_invalid_spec: `text` template requires at least one of summary, headline, body, or bullets"
                    .to_string(),
            );
        }

        let encoded = serde_json::to_vec(&self)
            .map_err(|e| format!("widget_invalid_spec: failed to serialize card spec: {e}"))?;
        if encoded.len() > MAX_WIDGET_SPEC_BYTES {
            return Err(format!(
                "widget_spec_too_large: serialized card spec is {} bytes (max {MAX_WIDGET_SPEC_BYTES})",
                encoded.len()
            ));
        }

        Ok((self, stale_after_ms))
    }
}

/// Validates and joins a composite identifier (`"<workspace_id>:<widget_id>"`).
pub fn make_composite_widget_id(workspace_id: &str, widget_id: &str) -> String {
    format!("{workspace_id}:{widget_id}")
}

/// Hermetic in-memory widget store shared by `TestSandbox` and `EvalSandbox`.
#[derive(Debug, Default)]
pub struct InMemoryWidgetOverlay {
    cards: BTreeMap<(String, String), WidgetCardRecord>,
}

impl InMemoryWidgetOverlay {
    pub fn upsert(
        &mut self,
        workspace_id: &str,
        widget_id: &str,
        raw_spec: WidgetCardSpec,
    ) -> Result<WidgetCardRecord, String> {
        validate_widget_id(widget_id)?;
        let (spec, stale_after_ms) = raw_spec.validate_and_normalize()?;
        let key = (workspace_id.to_string(), widget_id.to_string());
        if !self.cards.contains_key(&key) {
            let ws_count = self.cards.keys().filter(|(w, _)| w == workspace_id).count();
            if ws_count >= MAX_WIDGET_CARDS_PER_WORKSPACE {
                return Err(format!(
                    "widget_limit_exceeded: workspace `{workspace_id}` already has {MAX_WIDGET_CARDS_PER_WORKSPACE} widget cards"
                ));
            }
        }
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        let created_at = self
            .cards
            .get(&key)
            .map(|prev| prev.created_at.clone())
            .unwrap_or_else(|| now.clone());
        let record = WidgetCardRecord {
            workspace_id: workspace_id.to_string(),
            workspace_name: None,
            widget_id: widget_id.to_string(),
            composite_id: make_composite_widget_id(workspace_id, widget_id),
            spec,
            stale_after_ms,
            created_at,
            updated_at: now,
        };
        self.cards.insert(key, record.clone());
        Ok(record)
    }

    pub fn get(
        &self,
        workspace_id: &str,
        widget_id: &str,
    ) -> Result<Option<WidgetCardRecord>, String> {
        validate_widget_id(widget_id)?;
        Ok(self
            .cards
            .get(&(workspace_id.to_string(), widget_id.to_string()))
            .cloned())
    }

    pub fn list(&self, workspace_id: &str) -> Result<Vec<WidgetCardRecord>, String> {
        let mut out: Vec<WidgetCardRecord> = self
            .cards
            .iter()
            .filter(|((w, _), _)| w == workspace_id)
            .map(|(_, r)| r.clone())
            .collect();
        out.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.widget_id.cmp(&b.widget_id))
        });
        Ok(out)
    }

    pub fn remove(&mut self, workspace_id: &str, widget_id: &str) -> Result<bool, String> {
        validate_widget_id(widget_id)?;
        Ok(self
            .cards
            .remove(&(workspace_id.to_string(), widget_id.to_string()))
            .is_some())
    }
}

/// Deduplicates workspace-scoped item IDs or names while preserving order.
pub fn dedup_strings(items: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_widget_ids_strictly() {
        assert!(validate_widget_id("my_todos").is_ok());
        assert!(validate_widget_id("service.health-v2").is_ok());
        assert!(validate_widget_id("A1").is_ok());

        assert!(validate_widget_id("").is_err());
        assert!(validate_widget_id("  ").is_err());
        assert!(validate_widget_id("-bad").is_err());
        assert!(validate_widget_id(".bad").is_err());
        assert!(validate_widget_id("bad/slash").is_err());
        assert!(validate_widget_id("bad space").is_err());
        let too_long = "a".repeat(MAX_WIDGET_ID_LEN + 1);
        assert!(validate_widget_id(&too_long).is_err());
    }

    #[test]
    fn validates_safe_widget_urls_only() {
        assert_eq!(
            validate_widget_url("  MARKLET://runs/trc_123?tab=1 ").unwrap(),
            "marklet://runs/trc_123?tab=1"
        );
        assert_eq!(
            validate_widget_url("HTTPS://devops.example.com/item/1").unwrap(),
            "https://devops.example.com/item/1"
        );
        assert_eq!(
            validate_widget_url("http://127.0.0.1:8080/health").unwrap(),
            "http://127.0.0.1:8080/health"
        );

        assert!(validate_widget_url("javascript:alert(1)").is_err());
        assert!(validate_widget_url("file:///etc/passwd").is_err());
        assert!(validate_widget_url("data:text/html,hi").is_err());
        assert!(validate_widget_url("marklet://").is_err());
        assert!(validate_widget_url("https://example.com/a b").is_err());
    }

    #[test]
    fn validates_and_normalizes_all_four_templates() {
        let list_spec: WidgetCardSpec = serde_json::from_value(json!({
            "template": "list",
            "title": "  My Todos ",
            "tone": "accent",
            "staleAfter": "2h",
            "refresh_workflow": { "name": " sync_todos ", "input": { "person": "alice" } },
            "items": [
                { "title": "Fix bug", "tone": "up", "url": "https://example.com/1" }
            ]
        }))
        .unwrap();
        let (norm, stale_ms) = list_spec.validate_and_normalize().unwrap();
        assert_eq!(norm.title, "My Todos");
        assert_eq!(norm.tone, WidgetTone::Info);
        assert_eq!(stale_ms, Some(7_200_000));
        assert_eq!(norm.refresh_workflow.unwrap().name, "sync_todos");
        assert_eq!(norm.items[0].tone, WidgetTone::Success);

        let metrics_spec: WidgetCardSpec = serde_json::from_value(json!({
            "template": "metrics",
            "title": "Monitor",
            "metrics": [
                { "label": "Errors", "value": "12", "sparkline": vec![1.0; 60] }
            ]
        }))
        .unwrap();
        let (norm_m, _) = metrics_spec.validate_and_normalize().unwrap();
        assert_eq!(
            norm_m.metrics[0].sparkline.len(),
            MAX_WIDGET_SPARKLINE_POINTS
        );

        let status_spec: WidgetCardSpec = serde_json::from_value(json!({
            "template": "status",
            "title": "Health",
            "statuses": [
                { "label": "API", "state": "ok", "checkedAt": "12:00" }
            ]
        }))
        .unwrap();
        assert!(status_spec.validate_and_normalize().is_ok());

        let status_from_items: WidgetCardSpec = serde_json::from_value(json!({
            "template": "status",
            "title": "Health fallback",
            "items": [{ "title": "DB", "tone": "danger", "subtitle": "timeout" }]
        }))
        .unwrap();
        let (norm_sf, _) = status_from_items.validate_and_normalize().unwrap();
        assert_eq!(norm_sf.statuses.len(), 1);
        assert_eq!(norm_sf.statuses[0].state, WidgetHealthState::Error);

        let bad_text: WidgetCardSpec = serde_json::from_value(json!({
            "template": "text",
            "title": "Briefing"
        }))
        .unwrap();
        assert!(bad_text.validate_and_normalize().is_err());

        let good_text: WidgetCardSpec = serde_json::from_value(json!({
            "template": "text",
            "title": "Briefing",
            "headline": "All services green",
            "bullets": [" ", "Zero 5xx in 30m"]
        }))
        .unwrap();
        let (norm_t, _) = good_text.validate_and_normalize().unwrap();
        assert_eq!(norm_t.bullets, vec!["Zero 5xx in 30m"]);
    }
}
