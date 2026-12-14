use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use chrono::{DateTime, Duration, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::config::actors::Actor;

use super::evals_and_feedback::{row_to_feedback, FeedbackRecord};
use super::rows::{
    collect_descendant_trace_ids_with, parse_run_actor, parse_run_origin, preview_input, query_all,
    row_i64, row_opt_str, row_str,
};
use crate::store::db::{params, Value};
use super::TursoStore;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnowledgeGapSignals {
    pub empty: usize,
    pub citation: usize,
    pub down: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnowledgeGapRunRef {
    pub trace_id: String,
    pub workflow_name: String,
    pub started_at: String,
    pub actor: Actor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnowledgeGapGroup {
    pub group_key: String,
    pub sample_question: String,
    pub count: usize,
    pub signals: KnowledgeGapSignals,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_correction: Option<String>,
    pub latest_runs: Vec<KnowledgeGapRunRef>,
    #[serde(default)]
    pub feedback_ids: Vec<String>,
}

fn punct_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\p{P}+").expect("valid unicode punctuation regex"))
}

/// Deterministic question normalization: lowercase, strip Unicode punctuation, collapse whitespace.
pub fn normalize_gap_key(raw: &str) -> String {
    let lower = raw.to_lowercase();
    let stripped = punct_regex().replace_all(&lower, "");
    stripped.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Extracts the primary user-facing question preview from `input_json`.
pub fn extract_gap_question(input: &JsonValue) -> String {
    if let Some(obj) = input.as_object() {
        for key in ["question", "query", "prompt", "message", "text", "content"] {
            if let Some(s) = obj.get(key).and_then(|v| v.as_str()) {
                let trimmed = s.trim();
                if !trimmed.is_empty()
                    && !trimmed.starts_with("http://")
                    && !trimmed.starts_with("https://")
                {
                    return trimmed.chars().take(120).collect();
                }
            }
        }
    }
    preview_input(input)
}

#[derive(Deserialize)]
struct MinimalToolCallMeta {
    #[serde(default)]
    retrieval_empty: Option<bool>,
}

fn check_retrieval_empty_flags<I>(step_type: &str, flags: I) -> bool
where
    I: IntoIterator<Item = Option<bool>>,
{
    if !matches!(step_type, "tool" | "llm") {
        return false;
    }
    let mut saw_retrieval = false;
    for flag in flags {
        if let Some(is_empty) = flag {
            saw_retrieval = true;
            if !is_empty {
                return false;
            }
        }
    }
    saw_retrieval
}

pub(super) fn raw_step_has_meta_empty(step_type: &str, tool_calls_json: &str) -> bool {
    if !matches!(step_type, "tool" | "llm") {
        return false;
    }
    let parsed = serde_json::from_str::<Vec<MinimalToolCallMeta>>(tool_calls_json).unwrap_or_default();
    check_retrieval_empty_flags(
        step_type,
        parsed.into_iter().map(|tc| tc.retrieval_empty),
    )
}

pub(super) fn step_has_retrieval_empty(
    step_type: &str,
    tool_calls: &[crate::engine::events::ToolCallTrace],
) -> bool {
    check_retrieval_empty_flags(step_type, tool_calls.iter().map(|tc| tc.retrieval_empty))
}

struct LightGapRunRow {
    trace_id: String,
    workflow_name: String,
    source: String,
    parent_trace_id: Option<String>,
    error: Option<String>,
    started_at: String,
    origin_kind: String,
}

fn run_group_key_from_raw_input(workflow_name: &str, input_json_raw: &str) -> (String, String) {
    let input_json = serde_json::from_str::<JsonValue>(input_json_raw).unwrap_or(JsonValue::Null);
    let sample = extract_gap_question(&input_json);
    let mut key = normalize_gap_key(&sample);
    if key.is_empty() {
        key = format!("empty:{workflow_name}");
    }
    (key, sample)
}

fn parse_utc(ts: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(ts)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

struct GapAcc {
    sample_question: String,
    newest_started_at: String,
    count: usize,
    signals: KnowledgeGapSignals,
    latest_correction: Option<(String, String)>,
    runs: Vec<KnowledgeGapRunRef>,
    feedback_ids: Vec<String>,
}

impl TursoStore {
    /// Aggregates non-eval Knowledge Gaps over the trailing `days` (default 30) in `workspace_id`,
    /// returning `(grouped_gaps, total_unresolved_down_feedback_count)`.
    pub async fn aggregate_knowledge_gaps(
        &self,
        workspace_id: &str,
        days: i64,
    ) -> Result<(Vec<KnowledgeGapGroup>, usize), String> {
        self.aggregate_knowledge_gaps_boxed(workspace_id, days).await
    }

    #[inline(never)]
    fn aggregate_knowledge_gaps_boxed<'a>(
        &'a self,
        workspace_id: &'a str,
        days: i64,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<(Vec<KnowledgeGapGroup>, usize), String>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(self.aggregate_knowledge_gaps_inner(workspace_id, days))
    }

    async fn aggregate_knowledge_gaps_inner(
        &self,
        workspace_id: &str,
        days: i64,
    ) -> Result<(Vec<KnowledgeGapGroup>, usize), String> {
        let cutoff = Utc::now() - Duration::days(days.clamp(1, 365));
        let conn = self.read_conn().await;

        let all_runs = query_all(
            &conn,
            "SELECT trace_id, workflow_name, source, parent_trace_id, error, started_at, origin_kind
             FROM runs
             WHERE workspace_id = ?1
             ORDER BY started_at DESC",
            params![workspace_id],
            |r| {
                Ok(LightGapRunRow {
                    trace_id: row_str(r, 0)?,
                    workflow_name: row_str(r, 1)?,
                    source: row_str(r, 2)?,
                    parent_trace_id: row_opt_str(r, 3)?,
                    error: row_opt_str(r, 4)?,
                    started_at: row_str(r, 5)?,
                    origin_kind: row_str(r, 6)?,
                })
            },
        )
        .await?;

        let excluded_ids = collect_descendant_trace_ids_with(
            &all_runs,
            |r| r.trace_id.as_str(),
            |r| r.parent_trace_id.as_deref(),
            |r| {
                matches!(r.origin_kind.as_str(), "eval" | "debug" | "test")
                    || r.source.eq_ignore_ascii_case("eval")
                    || r.source.eq_ignore_ascii_case("debug")
            },
        );
        let non_eval_runs: Vec<LightGapRunRow> = all_runs
            .into_iter()
            .filter(|r| !excluded_ids.contains(&r.trace_id))
            .collect();
        let non_eval_ids: std::collections::HashSet<String> =
            non_eval_runs.iter().map(|r| r.trace_id.clone()).collect();

        let fb_rows = query_all(
            &conn,
            "SELECT id, workspace_id, run_id, rating, correction, actor_json, source, created_at, resolved_at
             FROM feedback WHERE workspace_id = ?1 AND rating = 'down' AND resolved_at IS NULL
             ORDER BY created_at DESC",
            params![workspace_id],
            row_to_feedback,
        )
        .await?;

        let mut unresolved_down_count = 0usize;
        let mut fb_by_run: HashMap<String, Vec<FeedbackRecord>> = HashMap::new();
        for fb in fb_rows {
            if non_eval_ids.contains(&fb.run_id) {
                unresolved_down_count += 1;
                fb_by_run.entry(fb.run_id.clone()).or_default().push(fb);
            }
        }

        let dismissal_rows = query_all(
            &conn,
            "SELECT group_key, dismissed_at FROM gap_dismissals WHERE workspace_id = ?1",
            params![workspace_id],
            |r| Ok((row_str(r, 0)?, row_str(r, 1)?)),
        )
        .await?;

        let empty_step_traces = query_all(
            &conn,
            "SELECT DISTINCT s.trace_id
             FROM run_steps s
             WHERE s.has_retrieval_empty = 1",
            (),
            |r| row_str(r, 0),
        )
        .await?;

        let citation_step_rows = query_all(
            &conn,
            "SELECT s.trace_id, s.step_index, s.id, s.error
             FROM run_steps s
             WHERE s.error IS NOT NULL AND INSTR(s.error, 'citation_') > 0",
            (),
            |r| {
                Ok((
                    row_str(r, 0)?,
                    row_i64(r, 1)?,
                    row_i64(r, 2)?,
                    row_opt_str(r, 3)?,
                ))
            },
        )
        .await?;

        let mut dismissals: HashMap<String, DateTime<Utc>> = HashMap::new();
        for (gk, ts) in dismissal_rows {
            if let Some(dt) = parse_utc(&ts) {
                dismissals.insert(gk, dt);
            }
        }

        let mut step_signals_by_trace: HashMap<String, (bool, Option<String>)> = HashMap::new();
        for trace_id in empty_step_traces {
            if !non_eval_ids.contains(&trace_id) {
                continue;
            }
            step_signals_by_trace.entry(trace_id).or_insert((false, None)).0 = true;
        }
        let mut matched_citations: Vec<(String, i64, i64, String)> = citation_step_rows
            .into_iter()
            .filter_map(|(trace_id, step_index, row_id, error)| {
                if !non_eval_ids.contains(&trace_id) {
                    return None;
                }
                let err = error.filter(|e| e.trim_start().starts_with("citation_"))?;
                Some((trace_id, step_index, row_id, err))
            })
            .collect();
        matched_citations.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        for (trace_id, _, _, err) in matched_citations {
            let entry = step_signals_by_trace.entry(trace_id).or_insert((false, None));
            if entry.1.is_none() {
                entry.1 = Some(err);
            }
        }

        let mut children_by_parent: HashMap<String, Vec<String>> = HashMap::new();
        for r in &non_eval_runs {
            if let Some(parent) = &r.parent_trace_id {
                children_by_parent
                    .entry(parent.clone())
                    .or_default()
                    .push(r.trace_id.clone());
            }
        }

        struct CandidateGap<'a> {
            run: &'a LightGapRunRow,
            started_dt: DateTime<Utc>,
            has_empty: bool,
            has_citation: bool,
            first_citation_err: Option<String>,
            run_fbs: Vec<&'a FeedbackRecord>,
        }

        let mut candidates: Vec<CandidateGap<'_>> = Vec::new();
        for run in &non_eval_runs {
            if run.parent_trace_id.is_some()
                && non_eval_ids.contains(run.parent_trace_id.as_deref().unwrap_or(""))
            {
                continue;
            }
            let Some(started_dt) = parse_utc(&run.started_at) else {
                continue;
            };
            if started_dt < cutoff {
                continue;
            }

            let mut tree_traces = vec![run.trace_id.clone()];
            let mut idx = 0usize;
            while idx < tree_traces.len() {
                let cur = tree_traces[idx].clone();
                if let Some(kids) = children_by_parent.get(&cur) {
                    for kid in kids {
                        if !tree_traces.contains(kid) {
                            tree_traces.push(kid.clone());
                        }
                    }
                }
                idx += 1;
            }

            let mut has_empty = false;
            let mut has_citation = run
                .error
                .as_deref()
                .is_some_and(|e| e.trim_start().starts_with("citation_"));
            let mut first_citation_err: Option<String> = if has_citation {
                run.error.clone()
            } else {
                None
            };
            let mut run_fbs: Vec<&FeedbackRecord> = Vec::new();

            for tid in &tree_traces {
                if let Some(list) = fb_by_run.get(tid) {
                    run_fbs.extend(list.iter());
                }
                if let Some((step_empty, step_cit_err)) = step_signals_by_trace.get(tid) {
                    if *step_empty {
                        has_empty = true;
                    }
                    if let Some(err) = step_cit_err {
                        has_citation = true;
                        if first_citation_err.is_none() {
                            first_citation_err = Some(err.clone());
                        }
                    }
                }
            }

            if !has_empty && !has_citation && run_fbs.is_empty() {
                continue;
            }

            candidates.push(CandidateGap {
                run,
                started_dt,
                has_empty,
                has_citation,
                first_citation_err,
                run_fbs,
            });
        }

        let mut hydrated_runs: HashMap<String, (String, Option<String>, Option<String>)> =
            HashMap::with_capacity(candidates.len());
        if !candidates.is_empty() {
            let candidate_ids: Vec<&str> =
                candidates.iter().map(|c| c.run.trace_id.as_str()).collect();
            for chunk in candidate_ids.chunks(400) {
                let placeholders = (1..=chunk.len())
                    .map(|i| format!("?{i}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let sql = format!(
                    "SELECT trace_id, input_json, actor_json, origin_json
                     FROM runs
                     WHERE trace_id IN ({placeholders})"
                );
                let bind: Vec<Value> = chunk.iter().map(|id| Value::from(*id)).collect();
                let rows = query_all(&conn, &sql, bind, |r| {
                    Ok((
                        row_str(r, 0)?,
                        row_str(r, 1)?,
                        row_opt_str(r, 2)?,
                        row_opt_str(r, 3)?,
                    ))
                })
                .await?;
                for (tid, input_raw, actor_raw, origin_raw) in rows {
                    hydrated_runs.insert(tid, (input_raw, actor_raw, origin_raw));
                }
            }
        }
        drop(conn);

        let mut groups: BTreeMap<String, GapAcc> = BTreeMap::new();

        for cand in candidates {
            let run = cand.run;
            let (input_raw, actor_raw, origin_raw) = hydrated_runs
                .get(&run.trace_id)
                .map(|(i, a, o)| (i.as_str(), a.as_deref(), o.as_deref()))
                .unwrap_or(("{}", None, None));
            let has_down = !cand.run_fbs.is_empty();
            let (group_key, sample_question) =
                run_group_key_from_raw_input(&run.workflow_name, input_raw);
            if let Some(dismissed_dt) = dismissals.get(&group_key) {
                let active_auto =
                    (cand.has_empty || cand.has_citation) && cand.started_dt > *dismissed_dt;
                let active_fb = cand
                    .run_fbs
                    .iter()
                    .any(|fb| parse_utc(&fb.created_at).is_some_and(|dt| dt > *dismissed_dt));
                if !active_auto && !active_fb {
                    continue;
                }
            }

            let latest_fb = cand.run_fbs.iter().max_by(|a, b| a.created_at.cmp(&b.created_at));
            let acc = groups.entry(group_key).or_insert_with(|| GapAcc {
                sample_question: sample_question.clone(),
                newest_started_at: run.started_at.clone(),
                count: 0,
                signals: KnowledgeGapSignals::default(),
                latest_correction: None,
                runs: Vec::new(),
                feedback_ids: Vec::new(),
            });

            acc.count += 1;
            if cand.has_empty {
                acc.signals.empty += 1;
            }
            if cand.has_citation {
                acc.signals.citation += 1;
            }
            if has_down {
                acc.signals.down += 1;
            }
            if run.started_at > acc.newest_started_at {
                acc.newest_started_at = run.started_at.clone();
                acc.sample_question = sample_question;
            }
            for fb in &cand.run_fbs {
                if !acc.feedback_ids.contains(&fb.id) {
                    acc.feedback_ids.push(fb.id.clone());
                }
                if let Some(corr) = fb.correction.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    let replace = acc
                        .latest_correction
                        .as_ref()
                        .is_none_or(|(ts, _)| fb.created_at > *ts);
                    if replace {
                        acc.latest_correction = Some((fb.created_at.clone(), corr.to_string()));
                    }
                }
            }
            let origin = parse_run_origin(origin_raw, &run.source);
            let actor = parse_run_actor(actor_raw, &origin, &run.source);
            acc.runs.push(KnowledgeGapRunRef {
                trace_id: run.trace_id.clone(),
                workflow_name: run.workflow_name.clone(),
                started_at: run.started_at.clone(),
                actor,
                error: cand.first_citation_err.or_else(|| run.error.clone()),
                feedback_id: latest_fb.map(|f| f.id.clone()),
            });
        }

        let mut out: Vec<KnowledgeGapGroup> = groups
            .into_iter()
            .map(|(group_key, mut acc)| {
                acc.runs.sort_by(|a, b| b.started_at.cmp(&a.started_at));
                acc.runs.truncate(10);
                KnowledgeGapGroup {
                    group_key,
                    sample_question: acc.sample_question,
                    count: acc.count,
                    signals: acc.signals,
                    latest_correction: acc.latest_correction.map(|(_, c)| c),
                    latest_runs: acc.runs,
                    feedback_ids: acc.feedback_ids,
                }
            })
            .collect();

        out.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| {
                    let b_ts = b.latest_runs.first().map(|r| r.started_at.as_str()).unwrap_or("");
                    let a_ts = a.latest_runs.first().map(|r| r.started_at.as_str()).unwrap_or("");
                    b_ts.cmp(a_ts)
                })
                .then_with(|| a.group_key.cmp(&b.group_key))
        });

        Ok((out, unresolved_down_count))
    }

    /// Marks unresolved `down` feedback matching `group_key` as resolved (`resolved_at = now`).
    pub async fn resolve_feedback_for_gap_key(
        &self,
        workspace_id: &str,
        group_key: &str,
        resolved_at: &str,
    ) -> Result<usize, String> {
        let conn = self.conn.lock().await;
        let sql = format!(
            "SELECT f.id, r.input_json, r.workflow_name
             FROM feedback f
             JOIN runs r ON r.trace_id = f.run_id
             WHERE f.workspace_id = ?1 AND f.rating = 'down' AND f.resolved_at IS NULL"
        );
        let candidates = query_all(&conn, &sql, params![workspace_id], |row| {
            Ok((row_str(row, 0)?, row_str(row, 1)?, row_str(row, 2)?))
        })
        .await?;

        let mut updated = 0usize;
        for (fb_id, input_str, wf_name) in candidates {
            let input_val: JsonValue = serde_json::from_str(&input_str).unwrap_or(JsonValue::Null);
            let sample = extract_gap_question(&input_val);
            let mut key = normalize_gap_key(&sample);
            if key.is_empty() {
                key = format!("empty:{wf_name}");
            }
            if key == group_key {
                let n = conn
                    .execute(
                        "UPDATE feedback SET resolved_at = COALESCE(resolved_at, ?3) WHERE workspace_id = ?1 AND id = ?2 AND resolved_at IS NULL",
                        params![workspace_id, fb_id.as_str(), resolved_at],
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                updated += n as usize;
            }
        }
        Ok(updated)
    }

    /// Dismisses a Knowledge Gap group (resolving matching unresolved `down` feedback and persisting dismissal timestamp).
    pub async fn dismiss_knowledge_gap(
        &self,
        workspace_id: &str,
        group_key: &str,
        dismissed_at: &str,
    ) -> Result<usize, String> {
        let resolved = self
            .resolve_feedback_for_gap_key(workspace_id, group_key, dismissed_at)
            .await?;
        self.upsert_gap_dismissal(workspace_id, group_key, dismissed_at)
            .await?;
        Ok(resolved)
    }

    /// Records or updates a gap dismissal timestamp for `(workspace_id, group_key)`.
    pub async fn upsert_gap_dismissal(
        &self,
        workspace_id: &str,
        group_key: &str,
        dismissed_at: &str,
    ) -> Result<(), String> {
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO gap_dismissals (workspace_id, group_key, dismissed_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(workspace_id, group_key) DO UPDATE SET dismissed_at = excluded.dismissed_at",
            params![workspace_id, group_key, dismissed_at],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }
}
