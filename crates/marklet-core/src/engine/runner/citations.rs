use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::config::workflow::{CitationMode, StepDefinition};
use crate::registry::connections::{RunSourceSession, SourceRecord};

use super::super::events::{CitationRecord, ToolCallTrace};

pub(super) const CITATION_SYSTEM_PROMPT: &str =
    "Citations are enabled for this step. When stating facts derived from retrieved sources, cite supporting claims inline using exact bracketed IDs matching retrieved `source_id` values (for example `[S1]`, `[S2]`). Never invent or guess source IDs.";

fn citation_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\[(S\d+|__MARKLET_SRC_\d+_\d+__)\]").expect("valid citation regex")
    })
}

fn scan_text_markers(text: &str, seen: &mut HashSet<String>, out: &mut Vec<String>) {
    for cap in citation_regex().captures_iter(text) {
        if let Some(id_match) = cap.get(1) {
            let id = id_match.as_str().to_string();
            if seen.insert(id.clone()) {
                out.push(id);
            }
        }
    }
}

fn scan_json_markers(val: &Value, seen: &mut HashSet<String>, out: &mut Vec<String>) {
    match val {
        Value::String(s) => scan_text_markers(s, seen, out),
        Value::Array(items) => {
            for item in items {
                scan_json_markers(item, seen, out);
            }
        }
        Value::Object(map) => {
            for v in map.values() {
                scan_json_markers(v, seen, out);
            }
        }
        _ => {}
    }
}

/// Extracts deduplicated `[S<digits>]` source IDs in first-seen order from plain text or structured JSON string fields.
pub(super) fn extract_citation_ids(
    output_text: &str,
    parsed_json: Option<&Value>,
    is_structured_json: bool,
) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    if is_structured_json && let Some(val) = parsed_json {
        scan_json_markers(val, &mut seen, &mut out);
    } else {
        scan_text_markers(output_text, &mut seen, &mut out);
    }
    out
}

/// Validates extracted `[S<n>]` citation markers against the current run's `RunSourceSession`.
pub(super) fn verify_step_citations(
    step_def: &StepDefinition,
    output_text: &str,
    parsed_json: Option<&Value>,
    local_tool_calls: &[ToolCallTrace],
    source_session: &RunSourceSession,
) -> Result<Vec<CitationRecord>, (String, Vec<CitationRecord>)> {
    let Some(mode) = step_def.citations else {
        return Ok(Vec::new());
    };

    let mut known: HashMap<String, SourceRecord> = HashMap::new();
    for src in source_session.recorded_sources() {
        known.insert(src.id.clone(), src);
    }
    for src in source_session.pending_buffered_sources() {
        known.entry(src.id.clone()).or_insert(src);
    }
    for tc in local_tool_calls {
        for src in &tc.sources {
            known.entry(src.id.clone()).or_insert_with(|| src.clone());
        }
    }

    let is_structured_json = step_def.output_schema.is_some() && parsed_json.is_some();
    let cited_ids = extract_citation_ids(output_text, parsed_json, is_structured_json);

    if cited_ids.is_empty() {
        return match mode {
            CitationMode::Required => Err((
                format!(
                    "citation_missing: step `{}` requires at least one [S<n>] source citation",
                    step_def.id
                ),
                Vec::new(),
            )),
            CitationMode::Optional => Ok(Vec::new()),
        };
    }

    let mut records = Vec::with_capacity(cited_ids.len());
    let mut first_unknown: Option<String> = None;
    for cid in cited_ids {
        if let Some(src) = known.get(&cid) {
            records.push(CitationRecord {
                id: cid,
                source: src.clone(),
                valid: true,
            });
        } else {
            if first_unknown.is_none() {
                first_unknown = Some(cid.clone());
            }
            records.push(CitationRecord {
                id: cid.clone(),
                source: SourceRecord {
                    id: cid,
                    kind: "unknown".to_string(),
                    ..Default::default()
                },
                valid: false,
            });
        }
    }

    if let Some(bad_id) = first_unknown {
        return Err((
            format!("citation_unknown_source: cited source `{bad_id}` was not retrieved in this run"),
            records,
        ));
    }

    Ok(records)
}
