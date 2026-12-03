use regex::Regex;
use serde_json::Value;

use crate::engine::events::{CitationRecord, RunRecord, StepExecutionRecord};

use super::types::{EvalAssertionOutcome, EvalExpectation, EvalSandbox};

pub(crate) fn path_matches_citation(actual: &str, expected: &str) -> bool {
    let act = actual.trim();
    let exp = expected.trim();
    if act == exp {
        return true;
    }
    if !exp.contains('/') && act.rsplit('/').next() == Some(exp) {
        return true;
    }
    act.ends_with(&format!("/{exp}"))
}

pub fn json_subset_matches(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::Object(act_map), Value::Object(exp_map)) => exp_map
            .iter()
            .all(|(k, ev)| act_map.get(k).is_some_and(|av| json_subset_matches(av, ev))),
        (Value::Array(act_arr), Value::Array(exp_arr)) => exp_arr
            .iter()
            .all(|ev| act_arr.iter().any(|av| json_subset_matches(av, ev))),
        (Value::Number(a), Value::Number(b)) => {
            if a == b {
                return true;
            }
            matches!((a.as_f64(), b.as_f64()), (Some(af), Some(bf)) if (af - bf).abs() < 1e-9)
        }
        _ => actual == expected,
    }
}

#[derive(Debug, Clone)]
enum FieldSegment {
    Key(String),
    Index(usize),
}

fn parse_field_segments(raw: &str) -> Result<Vec<FieldSegment>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("field path cannot be empty".to_string());
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let mut i = 0usize;
    let mut segments = Vec::new();
    while i < chars.len() {
        match chars[i] {
            '.' => {
                if segments.is_empty() || i + 1 >= chars.len() || chars[i + 1] == '.' {
                    return Err(format!("malformed field path `{trimmed}`"));
                }
                i += 1;
            }
            '[' => {
                i += 1;
                let start = i;
                while i < chars.len() && chars[i] != ']' {
                    i += 1;
                }
                if i >= chars.len() {
                    return Err(format!("unclosed `[` in field path `{trimmed}`"));
                }
                let inner: String = chars[start..i].iter().collect();
                let clean = inner.trim().trim_matches('"').trim_matches('\'');
                if let Ok(idx) = clean.parse::<usize>()
                    && !inner.contains('"')
                    && !inner.contains('\'')
                {
                    segments.push(FieldSegment::Index(idx));
                } else if !clean.is_empty() {
                    segments.push(FieldSegment::Key(clean.to_string()));
                } else {
                    return Err(format!("empty bracket key in field path `{trimmed}`"));
                }
                i += 1;
            }
            _ => {
                let start = i;
                while i < chars.len() && chars[i] != '.' && chars[i] != '[' {
                    i += 1;
                }
                let key: String = chars[start..i].iter().collect();
                if key.is_empty() {
                    return Err(format!("empty key in field path `{trimmed}`"));
                }
                segments.push(FieldSegment::Key(key));
            }
        }
    }
    Ok(segments)
}

fn resolve_output_field<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    if let Value::Object(map) = root
        && let Some(direct) = map.get(path.trim())
    {
        return Some(direct);
    }
    let segments = parse_field_segments(path).ok()?;
    let mut cur = root;
    for seg in segments {
        match seg {
            FieldSegment::Key(k) => {
                cur = match cur {
                    Value::Object(map) => map.get(&k)?,
                    Value::Array(arr) => arr.get(k.parse::<usize>().ok()?)?,
                    _ => return None,
                };
            }
            FieldSegment::Index(idx) => {
                cur = cur.as_array()?.get(idx)?;
            }
        }
    }
    Some(cur)
}

fn parse_final_output_json(run: &RunRecord) -> Option<Value> {
    let raw = run.final_output.as_deref()?.trim();
    if raw.is_empty() {
        return None;
    }
    serde_json::from_str::<Value>(raw).ok()
}

pub fn evaluate_eval_case_expectations(
    expect: &EvalExpectation,
    run: &RunRecord,
    steps: &[StepExecutionRecord],
    sandbox: &EvalSandbox,
) -> (Vec<EvalAssertionOutcome>, Vec<String>) {
    let mut outcomes = Vec::new();
    let mut failures = Vec::new();

    let mut record = |kind: &str, passed: bool, detail: String| {
        if !passed {
            failures.push(detail.clone());
        }
        outcomes.push(EvalAssertionOutcome {
            kind: kind.to_string(),
            passed,
            detail,
        });
    };

    if let Some(exp_status) = expect.status.as_deref() {
        let actual = run.status.as_str();
        let ok = actual == exp_status.trim();
        let err_suffix = run
            .error
            .as_deref()
            .map(|e| format!(" ({e})"))
            .unwrap_or_default();
        record(
            "status",
            ok,
            if ok {
                format!("status matched `{actual}`")
            } else {
                format!("expected status `{exp_status}`, got `{actual}`{err_suffix}")
            },
        );
    }

    let valid_citations: Vec<&CitationRecord> = steps
        .iter()
        .flat_map(|s| s.citations.iter())
        .filter(|c| c.valid)
        .collect();
    for cit in &expect.citations_include {
        let matched = valid_citations.iter().any(|c| {
            let conn_ok = c.source.connection.as_deref() == Some(cit.connection.trim());
            let path_ok = cit
                .path
                .as_deref()
                .is_none_or(|p| c.source.path.as_deref().is_some_and(|act| path_matches_citation(act, p)));
            let doc_ok = cit
                .doc_id
                .as_deref()
                .is_none_or(|d| c.source.doc_id.as_deref() == Some(d.trim()));
            conn_ok && path_ok && doc_ok
        });
        record(
            "citations_include",
            matched,
            format!(
                "citation `{}` path={:?} doc_id={:?} {}",
                cit.connection,
                cit.path,
                cit.doc_id,
                if matched { "present" } else { "missing" }
            ),
        );
    }

    if let Some(sql_exp) = &expect.sql_result {
        let rows = sandbox.sql_rows_for_connection(sql_exp.connection.trim());
        let expected_obj = Value::Object(
            sql_exp
                .contains_row
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        );
        let matched = rows.iter().any(|row| json_subset_matches(row, &expected_obj));
        record(
            "sql_result",
            matched,
            format!(
                "sql_result on `{}` {} row matching {}",
                sql_exp.connection,
                if matched { "matched" } else { "did not match" },
                expected_obj
            ),
        );
    }

    let final_raw = run.final_output.as_deref().unwrap_or("");
    let final_json = parse_final_output_json(run);

    for needle in &expect.output_contains {
        let matched = final_raw.contains(needle);
        record(
            "output_contains",
            matched,
            if matched {
                format!("output contains `{needle}`")
            } else {
                format!("output does not contain `{needle}`")
            },
        );
    }

    if let Some(om) = &expect.output_matches {
        let target = match om.field.as_deref() {
            Some(field) => final_json
                .as_ref()
                .and_then(|v| resolve_output_field(v, field))
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                }),
            None => Some(final_raw.to_string()),
        };
        let (matched, detail) = match (target, Regex::new(&om.regex)) {
            (None, _) => (
                false,
                format!("output_matches missing JSON field `{}`", om.field.as_deref().unwrap_or("")),
            ),
            (Some(_), Err(e)) => (false, format!("invalid regex `{}`: {e}", om.regex)),
            (Some(text), Ok(re)) => {
                let ok = re.is_match(&text);
                (
                    ok,
                    if ok {
                        format!("output_matches `{}` succeeded", om.regex)
                    } else {
                        format!("output_matches `{}` did not match `{text}`", om.regex)
                    },
                )
            }
        };
        record("output_matches", matched, detail);
    }

    if let Some(oe) = &expect.output_equals {
        let actual_opt = match oe.field.as_deref() {
            Some(field) => final_json
                .as_ref()
                .and_then(|v| resolve_output_field(v, field))
                .cloned(),
            None => final_json.clone().or_else(|| Some(Value::String(final_raw.to_string()))),
        };
        let (matched, detail) = match actual_opt {
            None => (
                false,
                format!("output_equals missing JSON field `{}`", oe.field.as_deref().unwrap_or("")),
            ),
            Some(actual) => {
                let ok = actual == oe.value;
                (
                    ok,
                    if ok {
                        format!("output_equals `{}` matched", oe.value)
                    } else {
                        format!("output_equals expected `{}`, got `{actual}`", oe.value)
                    },
                )
            }
        };
        record("output_equals", matched, detail);
    }

    if let Some(se_field) = &expect.side_effect_args {
        let intercepted = sandbox.intercepted_calls();
        for check in se_field.as_slice() {
            let matched = intercepted
                .iter()
                .any(|call| call.tool == check.tool && json_subset_matches(&call.arguments, &check.contains));
            record(
                "side_effect_args",
                matched,
                format!(
                    "side_effect_args for `{}` containing {} {}",
                    check.tool,
                    check.contains,
                    if matched { "matched" } else { "not observed" }
                ),
            );
        }
    }

    (outcomes, failures)
}
