use std::collections::HashMap;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::config::actors::Actor;

use super::rows::{query_all, query_optional, row_i64, row_opt_str, row_str};
use super::sqlite_shim::{params, Row, Value};
use super::TursoStore;

pub const MAX_EVAL_RUNS_PER_WORKFLOW: usize = 20;

const EVAL_RUN_COLS: &str = "id, workspace_id, workflow, model_override, judge_model, passed, failed, total_cases, total_tokens, duration_ms, created_at";
const EVAL_CASE_COLS: &str = "eval_run_id, case_id, passed, trace_id, diff_status, failures_json, assertions_json, intercepted_calls_json, judge_json, total_tokens, duration_ms";
const FEEDBACK_COLS: &str = "id, workspace_id, run_id, rating, correction, actor_json, source, created_at, resolved_at";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvalCaseDiffStatus {
    Regression,
    Fixed,
    UnchangedPass,
    UnchangedFail,
    New,
}

impl EvalCaseDiffStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Regression => "regression",
            Self::Fixed => "fixed",
            Self::UnchangedPass => "unchanged_pass",
            Self::UnchangedFail => "unchanged_fail",
            Self::New => "new",
        }
    }

    pub fn from_str(raw: &str) -> Self {
        match raw {
            "regression" => Self::Regression,
            "fixed" => Self::Fixed,
            "unchanged_pass" => Self::UnchangedPass,
            "unchanged_fail" => Self::UnchangedFail,
            _ => Self::New,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalRunRecord {
    pub id: String,
    pub workspace_id: String,
    pub workflow: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judge_model: Option<String>,
    pub passed: usize,
    pub failed: usize,
    pub total_cases: usize,
    pub total_tokens: u64,
    pub duration_ms: u64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalCaseResultRecord {
    pub eval_run_id: String,
    pub case_id: String,
    pub passed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
    pub diff_status: EvalCaseDiffStatus,
    pub failures: Vec<String>,
    pub assertions: Vec<JsonValue>,
    pub intercepted_calls: Vec<JsonValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judge: Option<JsonValue>,
    pub total_tokens: u64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalRunWithCases {
    #[serde(flatten)]
    pub run: EvalRunRecord,
    pub cases: Vec<EvalCaseResultRecord>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EvalDiffSummary {
    pub regression: Vec<String>,
    pub fixed: Vec<String>,
    pub unchanged_pass: Vec<String>,
    pub unchanged_fail: Vec<String>,
    pub new: Vec<String>,
}

impl EvalDiffSummary {
    pub fn from_cases(cases: &[EvalCaseResultRecord]) -> Self {
        let mut out = Self::default();
        for c in cases {
            match c.diff_status {
                EvalCaseDiffStatus::Regression => out.regression.push(c.case_id.clone()),
                EvalCaseDiffStatus::Fixed => out.fixed.push(c.case_id.clone()),
                EvalCaseDiffStatus::UnchangedPass => out.unchanged_pass.push(c.case_id.clone()),
                EvalCaseDiffStatus::UnchangedFail => out.unchanged_fail.push(c.case_id.clone()),
                EvalCaseDiffStatus::New => out.new.push(c.case_id.clone()),
            }
        }
        out
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedbackRecord {
    pub id: String,
    pub workspace_id: String,
    pub run_id: String,
    pub rating: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correction: Option<String>,
    pub actor: Actor,
    pub source: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at: Option<String>,
}

fn row_to_eval_run(row: &Row) -> Result<EvalRunRecord, String> {
    Ok(EvalRunRecord {
        id: row_str(row, 0)?,
        workspace_id: row_str(row, 1)?,
        workflow: row_str(row, 2)?,
        model_override: row_opt_str(row, 3)?,
        judge_model: row_opt_str(row, 4)?,
        passed: row_i64(row, 5)?.max(0) as usize,
        failed: row_i64(row, 6)?.max(0) as usize,
        total_cases: row_i64(row, 7)?.max(0) as usize,
        total_tokens: row_i64(row, 8)?.max(0) as u64,
        duration_ms: row_i64(row, 9)?.max(0) as u64,
        created_at: row_str(row, 10)?,
    })
}

fn row_to_eval_case(row: &Row) -> Result<EvalCaseResultRecord, String> {
    let failures_str = row_str(row, 5)?;
    let assertions_str = row_str(row, 6)?;
    let intercepted_str = row_str(row, 7)?;
    let judge_str = row_opt_str(row, 8)?;
    Ok(EvalCaseResultRecord {
        eval_run_id: row_str(row, 0)?,
        case_id: row_str(row, 1)?,
        passed: row_i64(row, 2)? != 0,
        trace_id: row_opt_str(row, 3)?,
        diff_status: EvalCaseDiffStatus::from_str(&row_str(row, 4)?),
        failures: serde_json::from_str(&failures_str).unwrap_or_default(),
        assertions: serde_json::from_str(&assertions_str).unwrap_or_default(),
        intercepted_calls: serde_json::from_str(&intercepted_str).unwrap_or_default(),
        judge: judge_str.and_then(|s| serde_json::from_str(&s).ok()),
        total_tokens: row_i64(row, 9)?.max(0) as u64,
        duration_ms: row_i64(row, 10)?.max(0) as u64,
    })
}

pub(super) fn row_to_feedback(row: &Row) -> Result<FeedbackRecord, String> {
    let actor_str = row_str(row, 5)?;
    let actor = serde_json::from_str::<Actor>(&actor_str).unwrap_or_else(|_| Actor::local());
    Ok(FeedbackRecord {
        id: row_str(row, 0)?,
        workspace_id: row_str(row, 1)?,
        run_id: row_str(row, 2)?,
        rating: row_str(row, 3)?,
        correction: row_opt_str(row, 4)?,
        actor,
        source: row_str(row, 6)?,
        created_at: row_str(row, 7)?,
        resolved_at: row_opt_str(row, 8)?,
    })
}

pub fn compute_case_diff_status(prev_passed: Option<bool>, cur_passed: bool) -> EvalCaseDiffStatus {
    match (prev_passed, cur_passed) {
        (Some(true), false) => EvalCaseDiffStatus::Regression,
        (Some(false), true) => EvalCaseDiffStatus::Fixed,
        (Some(true), true) => EvalCaseDiffStatus::UnchangedPass,
        (Some(false), false) => EvalCaseDiffStatus::UnchangedFail,
        (None, _) => EvalCaseDiffStatus::New,
    }
}

impl TursoStore {
    /// Persists an eval suite run and its case results, computing diffs against the previous run
    /// and pruning older runs beyond the latest 20 for `(workspace_id, workflow)`.
    pub async fn insert_eval_run_and_prune(
        &self,
        run: EvalRunRecord,
        mut cases: Vec<EvalCaseResultRecord>,
    ) -> Result<EvalRunWithCases, String> {
        let conn = self.conn.lock().await;

        let prev_run_id = query_optional(
            &conn,
            "SELECT id FROM eval_runs WHERE workspace_id = ?1 AND workflow = ?2 ORDER BY created_at DESC, rowid DESC LIMIT 1",
            params![run.workspace_id.as_str(), run.workflow.as_str()],
            |r| row_str(r, 0),
        )
        .await?;

        let mut prev_map: HashMap<String, bool> = HashMap::new();
        if let Some(prev_id) = prev_run_id {
            let prev_rows = query_all(
                &conn,
                "SELECT case_id, passed FROM eval_case_results WHERE eval_run_id = ?1",
                params![prev_id],
                |r| Ok((row_str(r, 0)?, row_i64(r, 1)? != 0)),
            )
            .await?;
            for (cid, passed) in prev_rows {
                prev_map.insert(cid, passed);
            }
        }

        for case in &mut cases {
            case.eval_run_id = run.id.clone();
            case.diff_status = compute_case_diff_status(prev_map.get(&case.case_id).copied(), case.passed);
        }

        let run_params = vec![
            Value::from(run.id.as_str()), Value::from(run.workspace_id.as_str()),
            Value::from(run.workflow.as_str()), Value::from(run.model_override.as_deref()),
            Value::from(run.judge_model.as_deref()), Value::from(run.passed as i64),
            Value::from(run.failed as i64), Value::from(run.total_cases as i64),
            Value::from(run.total_tokens.min(i64::MAX as u64) as i64),
            Value::from(run.duration_ms.min(i64::MAX as u64) as i64),
            Value::from(run.created_at.as_str()),
        ];
        conn.execute(
            "INSERT INTO eval_runs (id, workspace_id, workflow, model_override, judge_model, passed, failed, total_cases, total_tokens, duration_ms, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            run_params,
        )
        .await
        .map_err(|e| e.to_string())?;

        for c in &cases {
            let failures_json = serde_json::to_string(&c.failures).unwrap_or_else(|_| "[]".into());
            let assertions_json =
                serde_json::to_string(&c.assertions).unwrap_or_else(|_| "[]".into());
            let intercepted_json =
                serde_json::to_string(&c.intercepted_calls).unwrap_or_else(|_| "[]".into());
            let judge_json = c
                .judge
                .as_ref()
                .and_then(|j| serde_json::to_string(j).ok());
            let cp = vec![
                Value::from(c.eval_run_id.as_str()), Value::from(c.case_id.as_str()),
                Value::from(if c.passed { 1i64 } else { 0i64 }), Value::from(c.trace_id.as_deref()),
                Value::from(c.diff_status.as_str()), Value::from(failures_json),
                Value::from(assertions_json), Value::from(intercepted_json),
                Value::from(judge_json),
                Value::from(c.total_tokens.min(i64::MAX as u64) as i64),
                Value::from(c.duration_ms.min(i64::MAX as u64) as i64),
            ];
            conn.execute(
                "INSERT INTO eval_case_results (eval_run_id, case_id, passed, trace_id, diff_status, failures_json, assertions_json, intercepted_calls_json, judge_json, total_tokens, duration_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                cp,
            )
            .await
            .map_err(|e| e.to_string())?;
        }

        let all_ids = query_all(
            &conn,
            "SELECT id FROM eval_runs WHERE workspace_id = ?1 AND workflow = ?2 ORDER BY created_at DESC, rowid DESC",
            params![run.workspace_id.as_str(), run.workflow.as_str()],
            |r| row_str(r, 0),
        )
        .await?;
        for old_id in all_ids.into_iter().skip(MAX_EVAL_RUNS_PER_WORKFLOW) {
            conn.execute("DELETE FROM eval_case_results WHERE eval_run_id = ?1", params![old_id.as_str()])
                .await
                .map_err(|e| e.to_string())?;
            conn.execute("DELETE FROM eval_runs WHERE id = ?1", params![old_id.as_str()])
                .await
                .map_err(|e| e.to_string())?;
        }

        Ok(EvalRunWithCases { run, cases })
    }

    /// Lists up to `limit` (clamped 1..=20) recent eval suite runs and their case results for `(workspace_id, workflow)`.
    pub async fn list_eval_runs(
        &self,
        workspace_id: &str,
        workflow: &str,
        limit: usize,
    ) -> Result<Vec<EvalRunWithCases>, String> {
        let conn = self.conn.lock().await;
        let eff_limit = limit.clamp(1, MAX_EVAL_RUNS_PER_WORKFLOW) as i64;
        let run_sql = format!(
            "SELECT {EVAL_RUN_COLS} FROM eval_runs WHERE workspace_id = ?1 AND workflow = ?2 ORDER BY created_at DESC, rowid DESC LIMIT ?3"
        );
        let runs = query_all(
            &conn,
            &run_sql,
            params![workspace_id, workflow, eff_limit],
            row_to_eval_run,
        )
        .await?;
        let case_sql = format!(
            "SELECT {EVAL_CASE_COLS} FROM eval_case_results WHERE eval_run_id = ?1 ORDER BY id ASC"
        );
        let mut out = Vec::with_capacity(runs.len());
        for run in runs {
            let cases =
                query_all(&conn, &case_sql, params![run.id.as_str()], row_to_eval_case).await?;
            out.push(EvalRunWithCases { run, cases });
        }
        Ok(out)
    }

    /// Inserts an actor feedback entry for a workflow run. Multiple entries per run are permitted.
    pub async fn insert_feedback(
        &self,
        workspace_id: &str,
        run_id: &str,
        rating: &str,
        correction: Option<&str>,
        actor: &Actor,
        source: &str,
    ) -> Result<FeedbackRecord, String> {
        let norm_rating = rating.trim().to_ascii_lowercase();
        if norm_rating != "up" && norm_rating != "down" {
            return Err(format!("invalid_feedback: rating must be `up` or `down`, got `{rating}`"));
        }
        let norm_source = source.trim().to_ascii_lowercase();
        if !matches!(norm_source.as_str(), "studio" | "api" | "tool") {
            return Err(format!(
                "invalid_feedback: source must be `studio`, `api`, or `tool`, got `{source}`"
            ));
        }
        let clean_corr = correction
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let id = format!("fb_{}", uuid::Uuid::new_v4().simple());
        let created_at = Utc::now().to_rfc3339();
        let actor_json = serde_json::to_string(actor).unwrap_or_else(|_| "{}".into());

        let conn = self.conn.lock().await;
        let p = vec![
            Value::from(id.as_str()),
            Value::from(workspace_id),
            Value::from(run_id),
            Value::from(norm_rating.as_str()),
            Value::from(clean_corr.as_deref()),
            Value::from(actor_json),
            Value::from(norm_source.as_str()),
            Value::from(created_at.as_str()),
        ];
        conn.execute(
            "INSERT INTO feedback (id, workspace_id, run_id, rating, correction, actor_json, source, created_at, resolved_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL)",
            p,
        )
        .await
        .map_err(|e| e.to_string())?;

        Ok(FeedbackRecord {
            id,
            workspace_id: workspace_id.to_string(),
            run_id: run_id.to_string(),
            rating: norm_rating,
            correction: clean_corr,
            actor: actor.clone(),
            source: norm_source,
            created_at,
            resolved_at: None,
        })
    }

    /// Lists feedback records for `workspace_id`, newest first, with optional filters.
    pub async fn list_feedback(
        &self,
        workspace_id: &str,
        run_id: Option<&str>,
        rating: Option<&str>,
        unresolved_only: bool,
        limit: usize,
    ) -> Result<Vec<FeedbackRecord>, String> {
        let conn = self.conn.lock().await;
        let mut clauses = vec!["workspace_id = ?1".to_string()];
        let mut bind = vec![Value::from(workspace_id.to_string())];

        if let Some(rid) = run_id.map(str::trim).filter(|s| !s.is_empty()) {
            bind.push(Value::from(rid.to_string()));
            clauses.push(format!("run_id = ?{}", bind.len()));
        }
        if let Some(rt) = rating.map(str::trim).filter(|s| !s.is_empty() && *s != "all") {
            bind.push(Value::from(rt.to_ascii_lowercase()));
            clauses.push(format!("rating = ?{}", bind.len()));
        }
        if unresolved_only {
            clauses.push("resolved_at IS NULL".to_string());
        }

        let eff_limit = limit.clamp(1, 500) as i64;
        bind.push(Value::from(eff_limit));
        let limit_idx = bind.len();
        let sql = format!(
            "SELECT {FEEDBACK_COLS} FROM feedback WHERE {} ORDER BY created_at DESC LIMIT ?{limit_idx}",
            clauses.join(" AND ")
        );
        query_all(&conn, &sql, bind, row_to_feedback).await
    }

    /// Marks specific unresolved `down` feedback entries resolved by ID and returns updated count.
    pub async fn resolve_feedback_by_ids(
        &self,
        workspace_id: &str,
        feedback_ids: &[String],
        resolved_at: &str,
    ) -> Result<usize, String> {
        let conn = self.conn.lock().await;
        let mut updated = 0usize;
        for fid in feedback_ids {
            let trimmed = fid.trim();
            if trimmed.is_empty() {
                continue;
            }
            let n = conn
                .execute(
                    "UPDATE feedback SET resolved_at = COALESCE(resolved_at, ?3) WHERE workspace_id = ?1 AND id = ?2 AND rating = 'down' AND resolved_at IS NULL",
                    params![workspace_id, trimmed, resolved_at],
                )
                .await
                .map_err(|e| e.to_string())?;
            updated += n as usize;
        }
        Ok(updated)
    }
}
