use serde_json::Value as JsonValue;

use crate::engine::events::{
    ApprovalRequestRecord, ApprovalStatus, CitationRecord, RunOrigin, RunRecord, RunRecoveryEvent,
    RunStatus, StepExecutionRecord, ToolCallTrace,
};
use crate::llm::TokenUsage;

use crate::store::db::{params, Connection, IntoParams, Row, Value};
use super::WorkspaceRecord;

pub(super) const RUN_SELECT_COLS: &str = "trace_id, session_id, workspace_id, workspace_name, workflow_name, source, status, input_json, final_output, error, prompt_tokens, completion_tokens, total_tokens, latency_ms, started_at, finished_at, cached_prompt_tokens, reasoning_tokens, usage_estimated, parent_trace_id, origin_json, actor_json, conversation_key, conversation_owner, recovery_events_json";
pub(super) const STEP_SELECT_COLS: &str = "id, trace_id, step_index, step_id, step_type, status, model, input_summary, output_text, output_json, tool_calls_json, branch_decision_json, prompt_tokens, completion_tokens, total_tokens, latency_ms, error, started_at, finished_at, cached_prompt_tokens, reasoning_tokens, usage_estimated, reasoning_text, attempts, parallel_group, citations_json";
pub(super) const APPROVAL_SELECT_COLS: &str = "approval_id, trace_id, session_id, workspace_id, workflow_name, step_id, tool_name, arguments_json, status, reason, decided_by, created_at, decided_at, expires_at, edited_args_json";

pub(super) struct StepTokenRollup {
    pub(super) step_count: i64,
    pub(super) prompt_tokens: i64,
    pub(super) completion_tokens: i64,
    pub(super) total_tokens: i64,
    pub(super) cached_prompt_tokens: i64,
    pub(super) reasoning_tokens: i64,
    pub(super) usage_estimated: i64,
}

pub(super) async fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    col_def: &str,
) -> Result<bool, String> {
    let pragma = format!("PRAGMA table_info({table})");
    let mut rows = conn.query(&pragma, ()).await.map_err(|e| e.to_string())?;
    let mut exists = false;
    while let Some(row) = rows.next().await.map_err(|e| e.to_string())? {
        let col_name = row_str(&row, 1)?;
        if col_name == column {
            exists = true;
            break;
        }
    }
    drop(rows);
    if !exists {
        let alter = format!("ALTER TABLE {table} ADD COLUMN {column} {col_def}");
        conn.execute(&alter, ()).await.map_err(|e| e.to_string())?;
        return Ok(true);
    }
    Ok(false)
}

pub(super) async fn summarize_trace_steps(
    conn: &Connection,
    trace_id: &str,
) -> Result<StepTokenRollup, String> {
    let mut rows = conn
        .query(
            "SELECT COUNT(*), COALESCE(SUM(prompt_tokens), 0), COALESCE(SUM(completion_tokens), 0), COALESCE(SUM(total_tokens), 0), COALESCE(SUM(cached_prompt_tokens), 0), COALESCE(SUM(reasoning_tokens), 0), COALESCE(MAX(usage_estimated), 0) FROM run_steps WHERE trace_id = ?1",
            params![trace_id],
        )
        .await
        .map_err(|e| e.to_string())?;
    let row = rows.next().await.map_err(|e| e.to_string())?;
    let Some(row) = row else {
        return Ok(StepTokenRollup {
            step_count: 0,
            prompt_tokens: 0,
            completion_tokens: 0,
            total_tokens: 0,
            cached_prompt_tokens: 0,
            reasoning_tokens: 0,
            usage_estimated: 0,
        });
    };
    Ok(StepTokenRollup {
        step_count: row_i64(&row, 0)?,
        prompt_tokens: row_i64(&row, 1)?,
        completion_tokens: row_i64(&row, 2)?,
        total_tokens: row_i64(&row, 3)?,
        cached_prompt_tokens: row_i64(&row, 4)?,
        reasoning_tokens: row_i64(&row, 5)?,
        usage_estimated: row_i64(&row, 6)?,
    })
}

pub(super) async fn query_all<T, P, F>(
    conn: &Connection,
    sql: &str,
    params: P,
    mut map_row: F,
) -> Result<Vec<T>, String>
where
    P: IntoParams,
    F: FnMut(&Row) -> Result<T, String>,
{
    let mut rows = conn.query(sql, params).await.map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().await.map_err(|e| e.to_string())? {
        out.push(map_row(&row)?);
    }
    Ok(out)
}

pub(super) async fn query_optional<T, P, F>(
    conn: &Connection,
    sql: &str,
    params: P,
    mut map_row: F,
) -> Result<Option<T>, String>
where
    P: IntoParams,
    F: FnMut(&Row) -> Result<T, String>,
{
    let mut rows = conn.query(sql, params).await.map_err(|e| e.to_string())?;
    let Some(row) = rows.next().await.map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    Ok(Some(map_row(&row)?))
}

pub(super) fn row_str(row: &Row, idx: usize) -> Result<String, String> {
    match row.get_value(idx).map_err(|e| e.to_string())? {
        Value::Text(s) => Ok(s),
        Value::Integer(i) => Ok(i.to_string()),
        Value::Real(f) => Ok(f.to_string()),
        Value::Null => Err(format!("column {idx} is unexpectedly NULL")),
        Value::Blob(b) => Ok(String::from_utf8_lossy(&b).to_string()),
    }
}

pub(super) fn row_opt_str(row: &Row, idx: usize) -> Result<Option<String>, String> {
    match row.get_value(idx).map_err(|e| e.to_string())? {
        Value::Null => Ok(None),
        Value::Text(s) => Ok(Some(s)),
        Value::Integer(i) => Ok(Some(i.to_string())),
        Value::Real(f) => Ok(Some(f.to_string())),
        Value::Blob(b) => Ok(Some(String::from_utf8_lossy(&b).to_string())),
    }
}

pub(super) fn row_i64(row: &Row, idx: usize) -> Result<i64, String> {
    match row.get_value(idx).map_err(|e| e.to_string())? {
        Value::Integer(i) => Ok(i),
        Value::Real(f) => Ok(f as i64),
        Value::Null => Ok(0),
        other => Err(format!("column {idx} expected integer, got {other:?}")),
    }
}

pub(super) fn row_opt_i64(row: &Row, idx: usize) -> Result<Option<i64>, String> {
    match row.get_value(idx).map_err(|e| e.to_string())? {
        Value::Null => Ok(None),
        Value::Integer(i) => Ok(Some(i)),
        Value::Real(f) => Ok(Some(f as i64)),
        other => Err(format!("column {idx} expected optional integer, got {other:?}")),
    }
}

pub(super) fn row_to_workspace(row: &Row) -> Result<WorkspaceRecord, String> {
    Ok(WorkspaceRecord {
        id: row_str(row, 0)?,
        name: row_str(row, 1)?,
        path: row_str(row, 2)?,
        created_at: row_str(row, 3)?,
    })
}

pub(super) fn parse_run_origin(origin_json: Option<&str>, source: &str) -> RunOrigin {
    origin_json
        .and_then(|s| serde_json::from_str::<RunOrigin>(s).ok())
        .unwrap_or_else(|| RunOrigin::from_source(source))
}

pub(super) fn parse_run_actor(actor_json: Option<&str>, origin: &RunOrigin, source: &str) -> crate::config::actors::Actor {
    actor_json
        .and_then(|s| serde_json::from_str::<crate::config::actors::Actor>(s).ok())
        .unwrap_or_else(|| {
            crate::config::actors::Actor::default_for_origin(
                &origin.kind,
                origin.trigger_id.as_deref().or(Some(source)),
            )
        })
}

pub(super) fn row_to_run(row: &Row) -> Result<RunRecord, String> {
    let source = row_str(row, 5)?;
    let status_str = row_str(row, 6)?;
    let input_str = row_str(row, 7)?;
    let origin = parse_run_origin(row_opt_str(row, 20)?.as_deref(), &source);
    let actor = parse_run_actor(row_opt_str(row, 21)?.as_deref(), &origin, &source);
    let recovery_events = row_opt_str(row, 24)?
        .and_then(|s| serde_json::from_str::<Vec<RunRecoveryEvent>>(&s).ok())
        .unwrap_or_default();
    Ok(RunRecord {
        trace_id: row_str(row, 0)?,
        session_id: row_str(row, 1)?,
        workspace_id: row_str(row, 2)?,
        workspace_name: row_str(row, 3)?,
        workflow_name: row_str(row, 4)?,
        source,
        origin,
        actor,
        parent_trace_id: row_opt_str(row, 19)?,
        conversation_key: row_opt_str(row, 22)?,
        conversation_owner: row_opt_str(row, 23)?,
        status: RunStatus::from_str(&status_str),
        input_json: serde_json::from_str(&input_str).unwrap_or(JsonValue::Null),
        final_output: row_opt_str(row, 8)?,
        error: row_opt_str(row, 9)?,
        total_tokens: TokenUsage {
            prompt_tokens: row_i64(row, 10)? as u64,
            completion_tokens: row_i64(row, 11)? as u64,
            total_tokens: row_i64(row, 12)? as u64,
            cached_prompt_tokens: row_i64(row, 16)? as u64,
            reasoning_tokens: row_i64(row, 17)? as u64,
            estimated: row_i64(row, 18)? != 0,
        },
        latency_ms: row_i64(row, 13)? as u64,
        started_at: row_str(row, 14)?,
        finished_at: row_opt_str(row, 15)?,
        recovery_events,
    })
}

pub(super) fn row_to_step(row: &Row) -> Result<StepExecutionRecord, String> {
    let status_str = row_str(row, 5)?;
    let out_json_str = row_opt_str(row, 9)?;
    let tc_str = row_str(row, 10)?;
    let branch_str = row_opt_str(row, 11)?;
    let citations_str = row_opt_str(row, 25)?;
    Ok(StepExecutionRecord {
        id: row_i64(row, 0)?,
        trace_id: row_str(row, 1)?,
        step_index: row_i64(row, 2)? as usize,
        step_id: row_str(row, 3)?,
        step_type: row_str(row, 4)?,
        status: RunStatus::from_str(&status_str),
        model: row_opt_str(row, 6)?,
        input_summary: row_str(row, 7)?,
        output_text: row_str(row, 8)?,
        output_json: out_json_str.and_then(|s| serde_json::from_str(&s).ok()),
        tool_calls: serde_json::from_str::<Vec<ToolCallTrace>>(&tc_str).unwrap_or_default(),
        citations: citations_str
            .and_then(|s| serde_json::from_str::<Vec<CitationRecord>>(&s).ok())
            .unwrap_or_default(),
        branch_decision: branch_str.and_then(|s| serde_json::from_str(&s).ok()),
        token_usage: TokenUsage {
            prompt_tokens: row_i64(row, 12)? as u64,
            completion_tokens: row_i64(row, 13)? as u64,
            total_tokens: row_i64(row, 14)? as u64,
            cached_prompt_tokens: row_i64(row, 19)? as u64,
            reasoning_tokens: row_i64(row, 20)? as u64,
            estimated: row_i64(row, 21)? != 0,
        },
        reasoning_text: row_opt_str(row, 22)?,
        attempts: row_i64(row, 23).unwrap_or(1).max(1) as u32,
        latency_ms: row_i64(row, 15)? as u64,
        error: row_opt_str(row, 16)?,
        started_at: row_str(row, 17)?,
        finished_at: row_opt_str(row, 18)?,
        parallel_group: row_opt_str(row, 24)?,
    })
}

pub(super) fn row_to_approval(row: &Row) -> Result<ApprovalRequestRecord, String> {
    let args_str = row_str(row, 7)?;
    let status_str = row_str(row, 8)?;
    let edited_args = row_opt_str(row, 14)?
        .and_then(|s| serde_json::from_str::<JsonValue>(&s).ok());
    Ok(ApprovalRequestRecord {
        approval_id: row_str(row, 0)?,
        trace_id: row_str(row, 1)?,
        session_id: row_str(row, 2)?,
        workspace_id: row_str(row, 3)?,
        workflow_name: row_str(row, 4)?,
        step_id: row_str(row, 5)?,
        tool_name: row_str(row, 6)?,
        arguments: serde_json::from_str(&args_str).unwrap_or(JsonValue::Null),
        edited_args,
        status: ApprovalStatus::from_str(&status_str),
        reason: row_opt_str(row, 9)?,
        decided_by: row_opt_str(row, 10)?,
        created_at: row_str(row, 11)?,
        decided_at: row_opt_str(row, 12)?,
        expires_at: row_str(row, 13)?,
        definition_changed: false,
        workspace_name: None,
        workflow_title: None,
        actor: None,
        origin: None,
    })
}

pub(super) fn row_to_approval_with_context(row: &Row) -> Result<ApprovalRequestRecord, String> {
    let mut apr = row_to_approval(row)?;
    let ws_name = row_opt_str(row, 15)?;
    let source = row_opt_str(row, 16)?;
    let origin_json = row_opt_str(row, 17)?;
    let actor_json = row_opt_str(row, 18)?;
    apr.workspace_name = ws_name.filter(|s| !s.trim().is_empty());
    if let Some(src) = source {
        let origin = parse_run_origin(origin_json.as_deref(), &src);
        let actor = parse_run_actor(actor_json.as_deref(), &origin, &src);
        apr.origin = Some(origin);
        apr.actor = Some(actor);
    }
    Ok(apr)
}

pub fn preview_input(input: &JsonValue) -> String {
    if let Some(obj) = input.as_object() {
        for val in obj.values() {
            if let Some(s) = val.as_str() {
                let trimmed = s.trim();
                if !trimmed.is_empty()
                    && !trimmed.starts_with("http://")
                    && !trimmed.starts_with("https://")
                {
                    return trimmed.chars().take(120).collect();
                }
            }
        }
        return obj
            .iter()
            .take(2)
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join(", ")
            .chars()
            .take(120)
            .collect();
    }
    input.to_string().chars().take(120).collect()
}

pub(super) fn normalized_origin_kind(origin: &RunOrigin, source: &str) -> String {
    let k = origin.kind.trim().to_ascii_lowercase();
    if !k.is_empty() {
        return k;
    }
    RunOrigin::from_source(source).kind
}

pub(super) const EFFECTIVE_ORIGIN_KIND_SQL: &str = "LOWER(TRIM(COALESCE(
    CASE WHEN origin_json IS NOT NULL AND json_valid(origin_json) THEN json_extract(origin_json, '$.kind') END,
    CASE
        WHEN LOWER(TRIM(source)) = 'schedule' OR LOWER(TRIM(source)) LIKE 'schedule%' THEN 'schedule'
        WHEN LOWER(TRIM(source)) = 'webhook' THEN 'webhook'
        WHEN LOWER(TRIM(source)) = 'file_watch' THEN 'file_watch'
        WHEN LOWER(TRIM(source)) = 'mcp' THEN 'mcp'
        WHEN LOWER(TRIM(source)) = 'a2a' THEN 'a2a'
        WHEN LOWER(TRIM(source)) IN ('api', 'http', 'cli', 'cli-direct') THEN 'api'
        WHEN LOWER(TRIM(source)) = 'debug' THEN 'debug'
        WHEN LOWER(TRIM(source)) = 'eval' THEN 'eval'
        WHEN LOWER(TRIM(source)) = 'workflow_call' OR LOWER(TRIM(source)) LIKE 'subworkflow:%' OR LOWER(TRIM(source)) LIKE 'workflow_tool:%' THEN 'workflow_call'
        ELSE 'manual'
    END
)))";

pub(super) fn parse_origin_filter(
    raw: Option<&str>,
) -> Option<std::collections::HashSet<String>> {
    let raw = raw?;
    let set: std::collections::HashSet<String> = raw
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s != "all")
        .collect();
    if set.is_empty() {
        None
    } else {
        Some(set)
    }
}

pub(super) fn collect_descendant_trace_ids_with<T, ID, P, S>(
    items: &[T],
    trace_id_of: ID,
    parent_id_of: P,
    is_seed: S,
) -> std::collections::HashSet<String>
where
    ID: Fn(&T) -> &str,
    P: Fn(&T) -> Option<&str>,
    S: Fn(&T) -> bool,
{
    let mut children_by_parent: std::collections::HashMap<&str, Vec<&str>> =
        std::collections::HashMap::new();
    let mut queue: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let mut excluded: std::collections::HashSet<String> = std::collections::HashSet::new();

    for item in items {
        let tid = trace_id_of(item);
        if let Some(parent) = parent_id_of(item) {
            children_by_parent
                .entry(parent)
                .or_default()
                .push(tid);
        }
        if is_seed(item) && excluded.insert(tid.to_string()) {
            queue.push_back(tid.to_string());
        }
    }

    while let Some(tid) = queue.pop_front() {
        if let Some(kids) = children_by_parent.get(tid.as_str()) {
            for &kid in kids {
                if excluded.insert(kid.to_string()) {
                    queue.push_back(kid.to_string());
                }
            }
        }
    }
    excluded
}
