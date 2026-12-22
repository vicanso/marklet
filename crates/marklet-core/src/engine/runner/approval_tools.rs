use std::collections::HashSet;
use std::time::Instant;

use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use serde_json::{json, Value};

use crate::config::workflow::BUILTIN_EVOLVE_WORKFLOW_NAME;
use crate::engine::approval::{ApprovalDecision, DecideError};
use crate::engine::events::{
    ApprovalRequestRecord, ApprovalStatus, HumanInputRequestRecord, RunEvent, RunRecord, RunStatus,
};
use crate::evolution::candidate::sha256_hex;
use crate::evolution::{discard_candidate, get_candidate, CandidateStatus};
use crate::registry::bash::ToolExecOutcome;
use crate::registry::builtins::{builtin_tool_defs, BUILTIN_APPROVAL};
use crate::registry::ToolDetailedResult;
use crate::store::kv_engine::{kv_engine_get, kv_engine_set};
use crate::store::turso::tool_kv::{KvScope, KvSetOptions};

use super::budget_and_input::ExecuteRunParams;
use super::candidate_tools::{
    effective_evolve_dispatcher, hydrate_human_input_candidate_fields, non_empty_str,
    normalize_builtin_optional_args, parse_string_list, FORBIDDEN_BUILTIN_APPROVAL_ERR,
};

const APPROVAL_DEDUP_TTL_MS: u64 = 24 * 60 * 60 * 1000;
const APPROVAL_PROMOTE_WAIT_TIMEOUT_MS: u64 = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApprovalCommandKind {
    Approve,
    Reject,
    Reply,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedApprovalCommand {
    pub kind: ApprovalCommandKind,
    pub target_id: Option<String>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone)]
struct NormalizedChatMsg {
    group: String,
    norm_group: String,
    msg_id: Option<String>,
    sender: String,
    is_self: Option<bool>,
    text: String,
    raw_time: Option<Value>,
    parsed_ts: Option<(i64, i64)>,
    order_idx: usize,
}

fn is_self_alias(s: &str) -> bool {
    let t = s.trim();
    t == "我" || t == "@我" || t.eq_ignore_ascii_case("me") || t.eq_ignore_ascii_case("@me")
}

fn normalize_group_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(open) = trimmed.rfind('(')
        && trimmed.ends_with(')')
    {
        let inner = &trimmed[open + 1..trimmed.len() - 1];
        if !inner.is_empty() && inner.chars().all(|c| c.is_ascii_digit()) {
            let before = trimmed[..open].trim_end();
            if !before.is_empty() {
                return before.to_string();
            }
        }
    }
    trimmed.to_string()
}

fn split_group_tokens(raw: &str) -> Vec<String> {
    raw.split([',', '，', '\r', '\n'])
        .map(normalize_group_name)
        .filter(|s| !s.is_empty())
        .collect()
}

fn is_valid_target_id_token(tok: &str) -> bool {
    (tok.starts_with("cand_")
        || tok.starts_with("apr_")
        || tok.starts_with("inp_")
        || tok.starts_with("trc_"))
        && tok.len() > 4
        && tok
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn match_command_prefix<'a>(text: &'a str, prefixes: &[(&str, bool)]) -> Option<(&'a str, bool)> {
    for &(prefix, case_insensitive) in prefixes {
        let matched = if case_insensitive {
            text.as_bytes()
                .get(..prefix.len())
                .is_some_and(|b| b.eq_ignore_ascii_case(prefix.as_bytes()))
        } else {
            text.starts_with(prefix)
        };
        if !matched {
            continue;
        }
        let rest = &text[prefix.len()..];
        let boundary_ok = rest.is_empty()
            || rest
                .chars()
                .next()
                .is_some_and(|c| c.is_whitespace() || matches!(c, ':' | '：' | '@'));
        if boundary_ok {
            return Some((rest, true));
        }
    }
    None
}

pub(crate) fn parse_approval_command(raw: &str) -> Option<ParsedApprovalCommand> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains("[AI]") {
        return None;
    }

    let approve_prefixes = [
        ("/授权", false),
        ("/同意", false),
        ("/批准", false),
        ("/approve", true),
    ];
    let reject_prefixes = [
        ("/拒绝", false),
        ("/驳回", false),
        ("/reject", true),
    ];
    let reply_prefixes = [
        ("/回复", false),
        ("/补充", false),
        ("/澄清", false),
        ("/reply", true),
    ];

    let (rest, kind) = if let Some((r, _)) = match_command_prefix(trimmed, &approve_prefixes) {
        (r, ApprovalCommandKind::Approve)
    } else if let Some((r, _)) = match_command_prefix(trimmed, &reject_prefixes) {
        (r, ApprovalCommandKind::Reject)
    } else if let Some((r, _)) = match_command_prefix(trimmed, &reply_prefixes) {
        (r, ApprovalCommandKind::Reply)
    } else {
        return None;
    };

    let after_sep = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ':' || c == '：');
    if after_sep.is_empty() {
        if kind == ApprovalCommandKind::Reply {
            return None;
        }
        return Some(ParsedApprovalCommand {
            kind,
            target_id: None,
            reason: None,
        });
    }

    let split_idx = after_sep
        .char_indices()
        .find(|(_, c)| c.is_whitespace() || *c == ':' || *c == '：')
        .map(|(i, _)| i)
        .unwrap_or(after_sep.len());
    let first_tok = &after_sep[..split_idx];
    if is_valid_target_id_token(first_tok) {
        let remainder = after_sep[split_idx..]
            .trim_start_matches(|c: char| c.is_whitespace() || c == ':' || c == '：')
            .trim();
        if kind == ApprovalCommandKind::Reply && remainder.is_empty() {
            return None;
        }
        Some(ParsedApprovalCommand {
            kind,
            target_id: Some(first_tok.to_string()),
            reason: (!remainder.is_empty()).then(|| remainder.to_string()),
        })
    } else {
        let full = after_sep.trim();
        if kind == ApprovalCommandKind::Reply && full.is_empty() {
            return None;
        }
        Some(ParsedApprovalCommand {
            kind,
            target_id: None,
            reason: (!full.is_empty()).then(|| full.to_string()),
        })
    }
}

fn unwrap_chats_list(raw: Option<&Value>, fallback_group: Option<&str>) -> Vec<(String, Vec<Value>)> {
    let Some(val) = raw else {
        return Vec::new();
    };
    let owned: Value;
    let data = match val {
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                return Vec::new();
            }
            match serde_json::from_str::<Value>(t) {
                Ok(parsed) => {
                    owned = parsed;
                    &owned
                }
                Err(_) => return Vec::new(),
            }
        }
        other => other,
    };

    let extract_group_name = |obj: &serde_json::Map<String, Value>| -> String {
        obj.get("group")
            .or_else(|| obj.get("name"))
            .or_else(|| obj.get("group_name"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(fallback_group)
            .unwrap_or("default")
            .to_string()
    };

    match data {
        Value::Array(items) => {
            let looks_like_chat_objs = items.iter().any(|it| {
                it.as_object()
                    .is_some_and(|o| o.get("messages").is_some_and(|m| m.is_array()))
            });
            if looks_like_chat_objs {
                items
                    .iter()
                    .filter_map(|it| {
                        let obj = it.as_object()?;
                        let msgs = obj.get("messages")?.as_array()?.clone();
                        Some((extract_group_name(obj), msgs))
                    })
                    .collect()
            } else {
                vec![(
                    fallback_group.unwrap_or("default").to_string(),
                    items.clone(),
                )]
            }
        }
        Value::Object(obj) => {
            if let Some(groups) = obj.get("groups").and_then(|v| v.as_array()) {
                return groups
                    .iter()
                    .filter_map(|it| {
                        let g_obj = it.as_object()?;
                        let msgs = g_obj.get("messages")?.as_array()?.clone();
                        Some((extract_group_name(g_obj), msgs))
                    })
                    .collect();
            }
            if let Some(chats) = obj.get("chats").and_then(|v| v.as_array()) {
                return chats
                    .iter()
                    .filter_map(|it| {
                        let c_obj = it.as_object()?;
                        let msgs = c_obj.get("messages")?.as_array()?.clone();
                        Some((extract_group_name(c_obj), msgs))
                    })
                    .collect();
            }
            if let Some(msgs) = obj.get("messages").and_then(|v| v.as_array()) {
                return vec![(extract_group_name(obj), msgs.clone())];
            }
            Vec::new()
        }
        _ => Vec::new(),
    }
}

/// Parses a message timestamp into `(epoch_ms, precision_tolerance_ms)`.
fn parse_message_timestamp_ms(raw: &Value, now_local: DateTime<Local>) -> Option<(i64, i64)> {
    if let Some(num) = raw.as_i64() {
        let ms = if num.abs() < 1_000_000_000_000 {
            num * 1000
        } else {
            num
        };
        return Some((ms, 0));
    }
    if let Some(num) = raw.as_u64() {
        let ms = if num < 1_000_000_000_000 {
            (num as i64) * 1000
        } else {
            num as i64
        };
        return Some((ms, 0));
    }
    if let Some(num) = raw.as_f64()
        && num.is_finite()
    {
        let ms = if num.abs() < 1e12 {
            (num * 1000.0) as i64
        } else {
            num as i64
        };
        return Some((ms, 0));
    }

    let s = raw.as_str()?.trim();
    if s.is_empty() {
        return None;
    }

    if s.len() >= 10 && s.len() <= 13 && s.chars().all(|c| c.is_ascii_digit()) {
        if let Ok(num) = s.parse::<i64>() {
            let ms = if num < 1_000_000_000_000 {
                num * 1000
            } else {
                num
            };
            return Some((ms, 0));
        }
    }

    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some((dt.timestamp_millis(), 0));
    }

    // HH:MM or HH:MM:SS in local timezone
    if let Some((h_str, rest)) = s.split_once(':') {
        let parts: Vec<&str> = rest.split(':').collect();
        if (parts.len() == 1 || parts.len() == 2)
            && h_str.len() <= 2
            && h_str.chars().all(|c| c.is_ascii_digit())
            && parts
                .iter()
                .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_digit()))
        {
            if let (Ok(h), Ok(m), Ok(sec)) = (
                h_str.parse::<u32>(),
                parts[0].parse::<u32>(),
                parts.get(1).copied().unwrap_or("0").parse::<u32>(),
            ) && h < 24
                && m < 60
                && sec < 60
            {
                let has_secs = parts.len() == 2;
                let naive_time = chrono::NaiveTime::from_hms_opt(h, m, sec)?;
                let naive_dt = now_local.date_naive().and_time(naive_time);
                let mut local_dt = Local
                    .from_local_datetime(&naive_dt)
                    .earliest()
                    .or_else(|| Local.from_local_datetime(&naive_dt).latest())?;
                if local_dt.timestamp() - now_local.timestamp() > 12 * 3600 {
                    local_dt -= chrono::Duration::days(1);
                }
                let tol = if has_secs { 0 } else { 60_000 };
                return Some((local_dt.timestamp_millis(), tol));
            }
        }
    }

    let normalized_dt = s.replace('/', "-");
    for (fmt, tol) in [
        ("%Y-%m-%d %H:%M:%S", 0i64),
        ("%Y-%m-%dT%H:%M:%S", 0i64),
        ("%Y-%m-%d %H:%M", 60_000i64),
        ("%Y-%m-%dT%H:%M", 60_000i64),
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(&normalized_dt, fmt)
            && let Some(local_dt) = Local
                .from_local_datetime(&ndt)
                .earliest()
                .or_else(|| Local.from_local_datetime(&ndt).latest())
        {
            return Some((local_dt.timestamp_millis(), tol));
        }
    }

    None
}

fn canonical_time_key(raw: Option<&Value>, parsed_ts: Option<(i64, i64)>) -> String {
    if let Some((ms, _)) = parsed_ts {
        if let Some(dt) = DateTime::from_timestamp_millis(ms) {
            return dt.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string();
        }
    }
    raw.and_then(|v| match v {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
    .unwrap_or_default()
}

fn extract_candidate_id(apr: &ApprovalRequestRecord) -> String {
    apr.arguments
        .get("candidate_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

async fn load_filtered_pending_approvals(
    params: &ExecuteRunParams,
    workflow_names: &[String],
    tool_names: &[String],
    max_age_minutes: f64,
) -> Result<Vec<ApprovalRequestRecord>, String> {
    let mut rows = params.store.list_pending_approvals().await?;
    let now = Utc::now();
    let cutoff = if max_age_minutes > 0.0 {
        Some(now - chrono::Duration::milliseconds((max_age_minutes * 60_000.0) as i64))
    } else {
        None
    };
    let wf_set: HashSet<&str> = workflow_names.iter().map(String::as_str).collect();
    let tool_set: HashSet<&str> = tool_names.iter().map(String::as_str).collect();

    rows.retain(|apr| {
        if apr.workspace_id != params.workspace.id || apr.status != ApprovalStatus::Pending {
            return false;
        }
        let not_expired = DateTime::parse_from_rfc3339(&apr.expires_at)
            .map(|dt| dt.with_timezone(&Utc) > now)
            .unwrap_or(false);
        if !not_expired {
            return false;
        }
        if let Some(min_created) = cutoff {
            let within_age = DateTime::parse_from_rfc3339(&apr.created_at)
                .map(|dt| dt.with_timezone(&Utc) >= min_created)
                .unwrap_or(false);
            if !within_age {
                return false;
            }
        }
        if !wf_set.is_empty() && !wf_set.contains(apr.workflow_name.as_str()) {
            return false;
        }
        if !tool_set.is_empty() && !tool_set.contains(apr.tool_name.as_str()) {
            return false;
        }
        true
    });
    rows.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(rows)
}

async fn load_filtered_pending_human_inputs(
    params: &ExecuteRunParams,
    workflow_names: &[String],
    tool_names: &[String],
    max_age_minutes: f64,
) -> Result<Vec<HumanInputRequestRecord>, String> {
    if !tool_names.is_empty() {
        return Ok(Vec::new());
    }
    if !workflow_names.is_empty()
        && !workflow_names
            .iter()
            .any(|w| w == BUILTIN_EVOLVE_WORKFLOW_NAME)
    {
        return Ok(Vec::new());
    }
    let mut rows = params.store.list_pending_human_inputs().await?;
    let now = Utc::now();
    let cutoff = if max_age_minutes > 0.0 {
        Some(now - chrono::Duration::milliseconds((max_age_minutes * 60_000.0) as i64))
    } else {
        None
    };
    rows.retain(|inp| {
        if inp.workspace_id != params.workspace.id
            || inp.workflow_name != BUILTIN_EVOLVE_WORKFLOW_NAME
        {
            return false;
        }
        let not_expired = DateTime::parse_from_rfc3339(&inp.expires_at)
            .map(|dt| dt.with_timezone(&Utc) > now)
            .unwrap_or(false);
        if !not_expired {
            return false;
        }
        if let Some(min_created) = cutoff {
            let within_age = DateTime::parse_from_rfc3339(&inp.created_at)
                .map(|dt| dt.with_timezone(&Utc) >= min_created)
                .unwrap_or(false);
            if !within_age {
                return false;
            }
        }
        true
    });
    let marklet_home = params.resolver.marklet_home();
    for inp in &mut rows {
        hydrate_human_input_candidate_fields(&params.store, marklet_home, &params.workspace.id, inp)
            .await;
    }
    rows.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(rows)
}

fn created_at_is_before_or_near_msg(created_at: &str, msg_ts: Option<(i64, i64)>) -> bool {
    if let Some((msg_ms, tol_ms)) = msg_ts
        && let Ok(created_dt) = DateTime::parse_from_rfc3339(created_at)
    {
        return created_dt.timestamp_millis() <= msg_ms + tol_ms + 5_000;
    }
    true
}

fn match_pending_approval<'a>(
    pending: &'a [ApprovalRequestRecord],
    target_id: Option<&str>,
    msg_ts: Option<(i64, i64)>,
) -> Option<&'a ApprovalRequestRecord> {
    if let Some(tid) = target_id.map(str::trim).filter(|s| !s.is_empty()) {
        return pending.iter().find(|apr| {
            apr.approval_id == tid
                || apr.trace_id == tid
                || apr
                    .arguments
                    .get("candidate_id")
                    .and_then(|v| v.as_str())
                    .is_some_and(|c| c == tid)
        });
    }
    pending
        .iter()
        .find(|apr| created_at_is_before_or_near_msg(&apr.created_at, msg_ts))
}

fn match_pending_human_input<'a>(
    pending: &'a [HumanInputRequestRecord],
    target_id: Option<&str>,
    msg_ts: Option<(i64, i64)>,
) -> Option<&'a HumanInputRequestRecord> {
    if let Some(tid) = target_id.map(str::trim).filter(|s| !s.is_empty()) {
        return pending.iter().find(|inp| {
            inp.request_id == tid
                || inp.trace_id == tid
                || inp.candidate_id.as_deref() == Some(tid)
        });
    }
    pending
        .iter()
        .find(|inp| created_at_is_before_or_near_msg(&inp.created_at, msg_ts))
}

enum PendingRejectTarget<'a> {
    Approval(&'a ApprovalRequestRecord),
    HumanInput(&'a HumanInputRequestRecord),
}

fn match_pending_reject_target<'a>(
    pending_approvals: &'a [ApprovalRequestRecord],
    pending_inputs: &'a [HumanInputRequestRecord],
    target_id: Option<&str>,
    msg_ts: Option<(i64, i64)>,
) -> Option<PendingRejectTarget<'a>> {
    if let Some(tid) = target_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(apr) = match_pending_approval(pending_approvals, Some(tid), msg_ts) {
            return Some(PendingRejectTarget::Approval(apr));
        }
        return match_pending_human_input(pending_inputs, Some(tid), msg_ts)
            .map(PendingRejectTarget::HumanInput);
    }
    let apr_opt = match_pending_approval(pending_approvals, None, msg_ts);
    let inp_opt = match_pending_human_input(pending_inputs, None, msg_ts);
    match (apr_opt, inp_opt) {
        (Some(apr), Some(inp)) => {
            let apr_ms = DateTime::parse_from_rfc3339(&apr.created_at)
                .map(|dt| dt.timestamp_millis())
                .unwrap_or(0);
            let inp_ms = DateTime::parse_from_rfc3339(&inp.created_at)
                .map(|dt| dt.timestamp_millis())
                .unwrap_or(0);
            if inp_ms > apr_ms {
                Some(PendingRejectTarget::HumanInput(inp))
            } else {
                Some(PendingRejectTarget::Approval(apr))
            }
        }
        (Some(apr), None) => Some(PendingRejectTarget::Approval(apr)),
        (None, Some(inp)) => Some(PendingRejectTarget::HumanInput(inp)),
        (None, None) => None,
    }
}

fn build_human_input_reply_values(step_id: &str, content: &str) -> Result<Value, String> {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Err("invalid_reply_content: reply content must not be empty".to_string());
    }
    if step_id == "ask_sample_input" {
        match serde_json::from_str::<Value>(trimmed) {
            Ok(Value::Object(_)) => Ok(json!({ "sample_input_json": trimmed })),
            _ => Err(
                "invalid_sample_input: `/回复` for `ask_sample_input` must provide a valid JSON object"
                    .to_string(),
            ),
        }
    } else {
        Ok(json!({ "answer": trimmed }))
    }
}

async fn apply_human_input_reply(
    params: &ExecuteRunParams,
    target: &HumanInputRequestRecord,
    values: Value,
    group: &str,
    remaining_pending_count: usize,
) -> Result<Value, String> {
    let record = params
        .approval_broker
        .human_inputs
        .submit(&target.request_id, values)
        .await
        .map_err(|e| match e {
            DecideError::NotFound(m) | DecideError::Conflict(m) => format!("input_conflict: {m}"),
            DecideError::Validation(m) => format!("input_validation_error: {m}"),
            DecideError::Internal(m) => format!("input_internal_error: {m}"),
        })?;

    let cid = target
        .candidate_id
        .clone()
        .or_else(|| record.candidate_id.clone())
        .unwrap_or_default();
    let display_target = if cid.is_empty() {
        record.request_id.clone()
    } else {
        cid.clone()
    };
    let step_label = if record.step_id == "ask_sample_input" {
        "试跑样例输入"
    } else {
        "补充说明"
    };
    let msg = format!(
        "已提交{step_label}至 {display_target}（输入 {}，工作流：{}，步骤：{}）",
        record.request_id, record.workflow_name, record.step_id
    );

    Ok(json!({
        "decided": true,
        "action": "input_submitted",
        "skipped_reason": Value::Null,
        "approved": Value::Null,
        "approval_id": "",
        "request_id": record.request_id,
        "candidate_id": cid,
        "trace_id": record.trace_id,
        "workflow_name": record.workflow_name,
        "step_id": record.step_id,
        "tool_name": "",
        "group": group,
        "remaining_pending_count": remaining_pending_count,
        "message": msg,
    }))
}

async fn apply_human_input_reject(
    params: &ExecuteRunParams,
    target: &HumanInputRequestRecord,
    reason: Option<String>,
    group: &str,
    remaining_pending_count: usize,
) -> Result<Value, String> {
    let cancel_reason = reason.unwrap_or_else(|| "Rejected by reviewer".to_string());
    let mut cancelled_via_dispatcher = false;
    if let Some(dispatcher) = effective_evolve_dispatcher(params).await
        && dispatcher.cancel_run(&target.trace_id).await.is_ok()
    {
        cancelled_via_dispatcher = true;
    }
    params.approval_broker.cancel_for_trace(&target.trace_id).await;
    if !cancelled_via_dispatcher {
        let now = Utc::now().to_rfc3339();
        let _ = params
            .store
            .cancel_run_row(&target.trace_id, &cancel_reason, &now)
            .await;
    }

    let cid = target.candidate_id.clone().unwrap_or_default();
    if !cid.is_empty()
        && let Ok(det) = get_candidate(
            &params.store,
            params.resolver.marklet_home(),
            &params.workspace.id,
            &cid,
        )
        .await
        && !matches!(
            det.status,
            CandidateStatus::Promoted | CandidateStatus::Discarded
        )
    {
        let _ = discard_candidate(
            &params.store,
            params.resolver.marklet_home(),
            &params.workspace.id,
            &cid,
        )
        .await;
    }

    let msg = if cid.is_empty() {
        format!(
            "已取消待输入请求 {}（工作流：{}，步骤：{}）",
            target.request_id, target.workflow_name, target.step_id
        )
    } else {
        format!(
            "已取消候选 {cid}（输入 {}，工作流：{}，步骤：{}）",
            target.request_id, target.workflow_name, target.step_id
        )
    };

    Ok(json!({
        "decided": true,
        "action": "input_rejected",
        "skipped_reason": Value::Null,
        "approved": false,
        "approval_id": "",
        "request_id": target.request_id,
        "candidate_id": cid,
        "trace_id": target.trace_id,
        "workflow_name": target.workflow_name,
        "step_id": target.step_id,
        "tool_name": "",
        "group": group,
        "remaining_pending_count": remaining_pending_count,
        "message": msg,
    }))
}

async fn apply_approval_decision(
    params: &ExecuteRunParams,
    target: &ApprovalRequestRecord,
    approved: bool,
    reason: Option<String>,
    decided_by: String,
    group: &str,
    remaining_pending_count: usize,
) -> Result<Value, String> {
    let mut evt_rx = approved.then(|| params.events_tx.subscribe());
    let updated = params
        .approval_broker
        .decide_checked(
            &target.approval_id,
            ApprovalDecision {
                approved,
                reason,
                decided_by,
                edited_args: None,
            },
        )
        .await
        .map_err(|e| match e {
            DecideError::NotFound(m) | DecideError::Conflict(m) => {
                format!("approval_conflict: {m}")
            }
            DecideError::Validation(m) => format!("approval_validation_error: {m}"),
            DecideError::Internal(m) => format!("approval_internal_error: {m}"),
        })?;

    if updated.status == ApprovalStatus::Approved && updated.tool_name == "candidate.promote" {
        if let Some(ref mut rx) = evt_rx {
            let trace_id = updated.trace_id.clone();
            let wait_fut = async {
                loop {
                    match rx.recv().await {
                        Ok(RunEvent::RunFinished { run, .. }) if run.trace_id == trace_id => {
                            return Some(run.status);
                        }
                        Ok(_) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            if let Ok(Some(rec)) = params.store.get_run_record(&trace_id).await
                                && !matches!(
                                    rec.status,
                                    RunStatus::Queued
                                        | RunStatus::Running
                                        | RunStatus::WaitingApproval
                                        | RunStatus::WaitingInput
                                )
                            {
                                return Some(rec.status);
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                    }
                }
            };
            let _ = tokio::time::timeout(
                std::time::Duration::from_millis(APPROVAL_PROMOTE_WAIT_TIMEOUT_MS),
                wait_fut,
            )
            .await;
        }
        if let Some(dispatcher) = effective_evolve_dispatcher(params).await {
            let _ = dispatcher.reload_workspace(&updated.workspace_id).await;
        }
    }

    let candidate_id = extract_candidate_id(&updated);
    let action_label = if approved { "已批准" } else { "已拒绝" };
    let msg = if candidate_id.is_empty() {
        format!(
            "{action_label}审批 {}（工作流：{}，工具：{}）",
            updated.approval_id, updated.workflow_name, updated.tool_name
        )
    } else {
        format!(
            "{action_label}候选 {candidate_id}（审批 {}，工作流：{}，工具：{}）",
            updated.approval_id, updated.workflow_name, updated.tool_name
        )
    };

    Ok(json!({
        "decided": true,
        "skipped_reason": Value::Null,
        "approved": approved,
        "approval_id": updated.approval_id,
        "candidate_id": candidate_id,
        "trace_id": updated.trace_id,
        "workflow_name": updated.workflow_name,
        "tool_name": updated.tool_name,
        "group": group,
        "remaining_pending_count": remaining_pending_count,
        "message": msg,
    }))
}

fn skipped_approval_result(
    skipped_reason: &str,
    remaining_pending_count: usize,
) -> Value {
    json!({
        "decided": false,
        "skipped_reason": skipped_reason,
        "approved": Value::Null,
        "approval_id": "",
        "candidate_id": "",
        "trace_id": "",
        "workflow_name": "",
        "tool_name": "",
        "group": "",
        "remaining_pending_count": remaining_pending_count,
        "message": "",
    })
}

async fn check_and_mark_consumed(
    params: &ExecuteRunParams,
    dedup_key: &str,
    mark_consumed: bool,
) -> Result<bool, String> {
    let ws_cfg = params.registry.workspace_config().await;
    let (prefs, _) = crate::config::preferences::load_preferences_with_status(params.resolver.marklet_home());
    let eff_cfg = crate::config::kv_cache::resolve_effective_kv_cache(
        &prefs.kv_cache,
        ws_cfg.kv_cache.as_ref(),
    );
    if !mark_consumed {
        return Ok(kv_engine_get(
            &eff_cfg,
            Some(&params.store),
            &params.workspace.id,
            BUILTIN_APPROVAL,
            KvScope::Workspace,
            dedup_key,
            &params.resolver,
            &params.redactor,
        )
        .await?
        .is_none());
    }
    kv_engine_set(
        &eff_cfg,
        Some(&params.store),
        &params.workspace.id,
        BUILTIN_APPROVAL,
        dedup_key,
        &Value::Bool(true),
        KvSetOptions {
            ttl_ms: APPROVAL_DEDUP_TTL_MS,
            scope: KvScope::Workspace,
            nx: true,
            memory_only: false,
        },
        &params.resolver,
        &params.redactor,
    )
    .await
}

fn resolve_decided_by(sender: &str, self_name: &str) -> String {
    let clean = sender.trim();
    if !clean.is_empty() && !is_self_alias(clean) {
        format!("chat:{clean}")
    } else if !self_name.trim().is_empty() {
        format!("chat:{}", self_name.trim())
    } else {
        "chat:self".to_string()
    }
}

pub(super) async fn execute_builtin_approval(
    params: &ExecuteRunParams,
    _run: &RunRecord,
    args: &Value,
) -> ToolDetailedResult {
    let t0 = Instant::now();
    if params.workflow.is_builtin {
        return ToolDetailedResult {
            outcome: ToolExecOutcome::ValidationError(FORBIDDEN_BUILTIN_APPROVAL_ERR.to_string()),
            sources: Vec::new(),
            logs: Vec::new(),
            connection_calls: Vec::new(),
            duration_ms: t0.elapsed().as_millis() as u64,
            sql_trace: None,
        };
    }

    let effective_args = if let Some(def) = builtin_tool_defs()
        .into_iter()
        .find(|d| d.name == BUILTIN_APPROVAL)
    {
        let normalized = normalize_builtin_optional_args(&def.parameters, args);
        if let Err(err) = crate::registry::bash::validate_tool_args(&def.parameters, &normalized) {
            return ToolDetailedResult {
                outcome: ToolExecOutcome::ValidationError(err),
                sources: Vec::new(),
                logs: Vec::new(),
                connection_calls: Vec::new(),
                duration_ms: t0.elapsed().as_millis() as u64,
                sql_trace: None,
            };
        }
        normalized
    } else {
        args.clone()
    };

    let outcome = match execute_builtin_approval_inner(params, &effective_args).await {
        Ok(val) => {
            let redacted = params.redactor.redact_json(&val);
            ToolExecOutcome::Success(redacted.to_string())
        }
        Err((is_validation, msg)) => {
            let clean = params.redactor.redact_str(&msg);
            if is_validation {
                ToolExecOutcome::ValidationError(clean)
            } else {
                ToolExecOutcome::Error(clean)
            }
        }
    };

    ToolDetailedResult {
        outcome,
        sources: Vec::new(),
        logs: Vec::new(),
        connection_calls: Vec::new(),
        duration_ms: t0.elapsed().as_millis() as u64,
        sql_trace: None,
    }
}

async fn execute_builtin_approval_inner(
    params: &ExecuteRunParams,
    args: &Value,
) -> Result<Value, (bool, String)> {
    let has_chats = args.get("chats").is_some_and(|v| !v.is_null())
        || args.get("messages_json").is_some_and(|v| !v.is_null());
    let op = non_empty_str(args, "op").unwrap_or_else(|| {
        if has_chats {
            "decide_from_messages"
        } else if non_empty_str(args, "command").is_some()
            || args.get("approved").and_then(|v| v.as_bool()).is_some()
        {
            "decide"
        } else {
            "list"
        }
    });

    let workflow_names = parse_string_list(args.get("workflow_names"));
    let tool_names = parse_string_list(args.get("tool_names"));
    let max_age_minutes = args
        .get("max_age_minutes")
        .and_then(|v| v.as_f64())
        .unwrap_or(30.0);

    let pending = load_filtered_pending_approvals(params, &workflow_names, &tool_names, max_age_minutes)
        .await
        .map_err(|e| (false, e))?;
    let pending_inputs =
        load_filtered_pending_human_inputs(params, &workflow_names, &tool_names, max_age_minutes)
            .await
            .map_err(|e| (false, e))?;
    let total_pending = pending.len() + pending_inputs.len();

    match op {
        "list" => {
            let items: Vec<Value> = pending
                .iter()
                .map(|a| {
                    let mut v = serde_json::to_value(a).unwrap_or(Value::Null);
                    if let Some(obj) = v.as_object_mut() {
                        let cid = extract_candidate_id(a);
                        if !cid.is_empty() {
                            obj.insert("candidate_id".to_string(), Value::String(cid));
                        }
                    }
                    v
                })
                .collect();
            Ok(json!({
                "has_pending": total_pending > 0,
                "count": total_pending,
                "approvals": items,
                "human_inputs": pending_inputs,
            }))
        }
        "decide" => {
            let is_self_opt = args.get("is_self").and_then(|v| v.as_bool());
            if is_self_opt == Some(false) {
                return Ok(skipped_approval_result("not_self", total_pending));
            }
            let sender = non_empty_str(args, "sender").unwrap_or("");
            let self_name = non_empty_str(args, "self_name").unwrap_or("");
            let allowed_senders = parse_string_list(args.get("allowed_senders"));

            if is_self_opt != Some(true) && !is_self_alias(sender) {
                let has_constraint =
                    !sender.is_empty() || !allowed_senders.is_empty() || !self_name.is_empty();
                if has_constraint {
                    let matches_self = !self_name.is_empty() && sender.eq_ignore_ascii_case(self_name);
                    let matches_allowlist = if allowed_senders.iter().any(|a| a == "*") {
                        true
                    } else if sender.is_empty() {
                        false
                    } else {
                        let s_low = sender.to_lowercase();
                        allowed_senders.iter().any(|a| a.to_lowercase() == s_low)
                    };
                    if !matches_self && !matches_allowlist {
                        return Ok(skipped_approval_result("unauthorized_sender", total_pending));
                    }
                }
            }

            let parsed_cmd = non_empty_str(args, "command").and_then(parse_approval_command);
            let explicit_approved = args.get("approved").and_then(|v| v.as_bool());
            let kind = explicit_approved
                .map(|b| {
                    if b {
                        ApprovalCommandKind::Approve
                    } else {
                        ApprovalCommandKind::Reject
                    }
                })
                .or_else(|| parsed_cmd.as_ref().map(|c| c.kind))
                .ok_or_else(|| {
                    (
                        true,
                        "invalid_approval_command: `op: decide` requires valid `command` or boolean `approved`"
                            .to_string(),
                    )
                })?;
            let target_id = non_empty_str(args, "target_id")
                .map(str::to_string)
                .or_else(|| parsed_cmd.as_ref().and_then(|c| c.target_id.clone()));
            let reason = non_empty_str(args, "reason")
                .map(str::to_string)
                .or_else(|| parsed_cmd.as_ref().and_then(|c| c.reason.clone()));

            if total_pending == 0 {
                return Ok(skipped_approval_result("no_pending_approvals", 0));
            }
            let remaining = total_pending.saturating_sub(1);
            let decided_by = resolve_decided_by(sender, self_name);

            match kind {
                ApprovalCommandKind::Approve => {
                    let Some(target) = match_pending_approval(&pending, target_id.as_deref(), None)
                    else {
                        return Ok(skipped_approval_result(
                            "no_matching_pending_approval",
                            total_pending,
                        ));
                    };
                    apply_approval_decision(params, target, true, reason, decided_by, "", remaining)
                        .await
                        .map_err(|e| (false, e))
                }
                ApprovalCommandKind::Reply => {
                    let Some(target) =
                        match_pending_human_input(&pending_inputs, target_id.as_deref(), None)
                    else {
                        return Ok(skipped_approval_result(
                            "no_matching_pending_human_input",
                            total_pending,
                        ));
                    };
                    let content = reason.as_deref().unwrap_or("");
                    let values = build_human_input_reply_values(&target.step_id, content)
                        .map_err(|e| (true, e))?;
                    apply_human_input_reply(params, target, values, "", remaining)
                        .await
                        .map_err(|e| (false, e))
                }
                ApprovalCommandKind::Reject => {
                    match match_pending_reject_target(
                        &pending,
                        &pending_inputs,
                        target_id.as_deref(),
                        None,
                    ) {
                        Some(PendingRejectTarget::Approval(target)) => apply_approval_decision(
                            params, target, false, reason, decided_by, "", remaining,
                        )
                        .await
                        .map_err(|e| (false, e)),
                        Some(PendingRejectTarget::HumanInput(target)) => {
                            apply_human_input_reject(params, target, reason, "", remaining)
                                .await
                                .map_err(|e| (false, e))
                        }
                        None => Ok(skipped_approval_result(
                            "no_matching_pending_approval",
                            total_pending,
                        )),
                    }
                }
            }
        }
        "decide_from_messages" => {
            if total_pending == 0 {
                return Ok(skipped_approval_result("no_pending_approvals", 0));
            }

            let raw_chats = args.get("chats").or_else(|| args.get("messages_json"));
            let fallback_groups = non_empty_str(args, "groups").map(split_group_tokens).unwrap_or_default();
            let chat_list = unwrap_chats_list(raw_chats, fallback_groups.first().map(String::as_str));
            if chat_list.is_empty() {
                return Ok(skipped_approval_result("no_messages", total_pending));
            }

            let self_name = non_empty_str(args, "self_name").unwrap_or("");
            let allowed_senders = parse_string_list(args.get("allowed_senders"));
            let now_local = Local::now();
            let now_ms = now_local.timestamp_millis();

            let mut candidates: Vec<(NormalizedChatMsg, ParsedApprovalCommand)> = Vec::new();
            let mut order_counter = 0usize;

            for (raw_group, msgs) in chat_list {
                let norm_group = normalize_group_name(&raw_group);
                if !fallback_groups.is_empty()
                    && !fallback_groups.iter().any(|tg| {
                        norm_group == *tg || raw_group == *tg || norm_group.contains(tg)
                    })
                {
                    continue;
                }

                for item in msgs {
                    let Some(rec) = item.as_object() else {
                        continue;
                    };
                    let text = rec
                        .get("content")
                        .or_else(|| rec.get("text"))
                        .or_else(|| rec.get("message"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .unwrap_or("")
                        .to_string();
                    if text.is_empty() || text.contains("[AI]") {
                        continue;
                    }
                    let Some(cmd) = parse_approval_command(&text) else {
                        continue;
                    };

                    let is_self = rec.get("is_self").and_then(|v| v.as_bool());
                    if is_self == Some(false) {
                        continue;
                    }
                    let sender = rec
                        .get("sender")
                        .or_else(|| rec.get("from"))
                        .or_else(|| rec.get("author"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .unwrap_or("")
                        .to_string();

                    let is_owner = if is_self == Some(true) || is_self_alias(&sender) {
                        true
                    } else {
                        let matches_self =
                            !self_name.is_empty() && sender.eq_ignore_ascii_case(self_name);
                        let matches_allow = if allowed_senders.iter().any(|a| a == "*") {
                            true
                        } else if sender.is_empty() {
                            false
                        } else {
                            let s_low = sender.to_lowercase();
                            allowed_senders.iter().any(|a| a.to_lowercase() == s_low)
                        };
                        matches_self || matches_allow
                    };
                    if !is_owner {
                        continue;
                    }

                    let raw_time = rec
                        .get("time")
                        .or_else(|| rec.get("timestamp"))
                        .or_else(|| rec.get("ts"))
                        .or_else(|| rec.get("updated_at_ms"))
                        .or_else(|| rec.get("updated_at"))
                        .cloned();
                    let parsed_ts = raw_time
                        .as_ref()
                        .and_then(|v| parse_message_timestamp_ms(v, now_local));

                    if let Some((msg_ms, _)) = parsed_ts
                        && max_age_minutes > 0.0
                    {
                        let diff_ms = now_ms - msg_ms;
                        if diff_ms < -60_000 || diff_ms > (max_age_minutes * 60_000.0) as i64 {
                            continue;
                        }
                    }

                    let msg_id = rec
                        .get("id")
                        .or_else(|| rec.get("msg_id"))
                        .or_else(|| rec.get("msgId"))
                        .and_then(|v| match v {
                            Value::String(s) => {
                                let t = s.trim();
                                (!t.is_empty()).then(|| t.to_string())
                            }
                            Value::Number(n) => Some(n.to_string()),
                            _ => None,
                        });

                    order_counter += 1;
                    candidates.push((
                        NormalizedChatMsg {
                            group: raw_group.clone(),
                            norm_group: norm_group.clone(),
                            msg_id,
                            sender,
                            is_self,
                            text,
                            raw_time,
                            parsed_ts,
                            order_idx: order_counter,
                        },
                        cmd,
                    ));
                }
            }

            // Sort newest message first (using parsed timestamp when available, then reverse appearance order).
            candidates.sort_by(|(a, _), (b, _)| {
                let ts_a = a.parsed_ts.map(|(ms, _)| ms);
                let ts_b = b.parsed_ts.map(|(ms, _)| ms);
                ts_b.cmp(&ts_a).then_with(|| b.order_idx.cmp(&a.order_idx))
            });

            for (msg, cmd) in candidates {
                let dedup_source = if let Some(ref mid) = msg.msg_id {
                    format!(
                        "{}|id:{}|{}",
                        msg.norm_group,
                        mid,
                        msg.text.split_whitespace().collect::<Vec<_>>().join(" ")
                    )
                } else {
                    let time_key = canonical_time_key(msg.raw_time.as_ref(), msg.parsed_ts);
                    format!(
                        "{}|{}|{}|{}",
                        msg.norm_group,
                        time_key,
                        msg.sender,
                        msg.text.split_whitespace().collect::<Vec<_>>().join(" ")
                    )
                };
                let kv_key = format!(
                    "chat_approval_consumed:{}",
                    &sha256_hex(dedup_source.as_bytes())[..24]
                );

                if !check_and_mark_consumed(params, &kv_key, false)
                    .await
                    .map_err(|e| (false, e))?
                {
                    continue;
                }

                let remaining = total_pending.saturating_sub(1);
                let decided_by = resolve_decided_by(&msg.sender, self_name);
                let _ = msg.is_self;

                match cmd.kind {
                    ApprovalCommandKind::Approve => {
                        let Some(target) = match_pending_approval(
                            &pending,
                            cmd.target_id.as_deref(),
                            msg.parsed_ts,
                        ) else {
                            continue;
                        };
                        if !check_and_mark_consumed(params, &kv_key, true)
                            .await
                            .map_err(|e| (false, e))?
                        {
                            continue;
                        }
                        match apply_approval_decision(
                            params,
                            target,
                            true,
                            cmd.reason,
                            decided_by,
                            &msg.group,
                            remaining,
                        )
                        .await
                        {
                            Ok(res) => return Ok(res),
                            Err(err) if err.starts_with("approval_conflict:") => continue,
                            Err(err) => return Err((false, err)),
                        }
                    }
                    ApprovalCommandKind::Reply => {
                        let Some(target) = match_pending_human_input(
                            &pending_inputs,
                            cmd.target_id.as_deref(),
                            msg.parsed_ts,
                        ) else {
                            continue;
                        };
                        let Ok(values) = build_human_input_reply_values(
                            &target.step_id,
                            cmd.reason.as_deref().unwrap_or(""),
                        ) else {
                            continue;
                        };
                        if !check_and_mark_consumed(params, &kv_key, true)
                            .await
                            .map_err(|e| (false, e))?
                        {
                            continue;
                        }
                        match apply_human_input_reply(
                            params,
                            target,
                            values,
                            &msg.group,
                            remaining,
                        )
                        .await
                        {
                            Ok(res) => return Ok(res),
                            Err(err) if err.starts_with("input_conflict:") => continue,
                            Err(err) => return Err((false, err)),
                        }
                    }
                    ApprovalCommandKind::Reject => {
                        let Some(target) = match_pending_reject_target(
                            &pending,
                            &pending_inputs,
                            cmd.target_id.as_deref(),
                            msg.parsed_ts,
                        ) else {
                            continue;
                        };
                        if !check_and_mark_consumed(params, &kv_key, true)
                            .await
                            .map_err(|e| (false, e))?
                        {
                            continue;
                        }
                        match target {
                            PendingRejectTarget::Approval(apr) => {
                                match apply_approval_decision(
                                    params,
                                    apr,
                                    false,
                                    cmd.reason,
                                    decided_by,
                                    &msg.group,
                                    remaining,
                                )
                                .await
                                {
                                    Ok(res) => return Ok(res),
                                    Err(err) if err.starts_with("approval_conflict:") => continue,
                                    Err(err) => return Err((false, err)),
                                }
                            }
                            PendingRejectTarget::HumanInput(inp) => {
                                return apply_human_input_reject(
                                    params,
                                    inp,
                                    cmd.reason,
                                    &msg.group,
                                    remaining,
                                )
                                .await
                                .map_err(|e| (false, e));
                            }
                        }
                    }
                }
            }

            Ok(skipped_approval_result(
                "no_matching_approval_command",
                total_pending,
            ))
        }
        other => Err((true, format!("unknown builtin.approval op `{other}`"))),
    }
}
