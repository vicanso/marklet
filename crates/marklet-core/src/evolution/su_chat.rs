use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde_json::{json, Value};

use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::workflow::{
    is_builtin_workflow_name, parse_workflow_markdown, resolve_builtin_workflow,
    BUILTIN_EVOLVE_WORKFLOW_NAME, BUILTIN_REVERT_WORKFLOW_NAME,
};
use crate::engine::events::{
    ApprovalRequestRecord, ApprovalStatus, HumanInputRequestRecord, RunRecord, RunStatus,
};
use crate::engine::runner::{current_eval_sandbox, current_test_sandbox};
use crate::evolution::{get_candidate, list_revisions, CandidateDetail, CandidateStatus};
use crate::registry::bash::{truncate_chars, ToolExecOutcome};
use crate::registry::ToolRegistry;
use crate::store::turso::{RunListFilter, TursoStore};

use super::tools::{
    is_candidate_primitive, CANDIDATE_APPROVE_ESCALATION, CANDIDATE_PROMOTE,
    BUILTIN_APPROVAL_NAME, BUILTIN_EVOLVE_NAME,
};

/// Parsed representation of a `/su` command message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSuCommand {
    pub had_su_prefix: bool,
    pub target_workflow: Option<String>,
    pub requirement: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedSuQuery {
    pub(crate) target_workflow: Option<String>,
    pub(crate) question: String,
    pub(crate) explicit: bool,
}

pub(crate) fn non_empty_str<'a>(val: &'a Value, key: &str) -> Option<&'a str> {
    val.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(crate) fn required_str<'a>(val: &'a Value, key: &str) -> Result<&'a str, String> {
    non_empty_str(val, key)
        .ok_or_else(|| format!("invalid_args: `{key}` must be a non-empty string"))
}

pub(crate) fn parse_string_list(val: Option<&Value>) -> Vec<String> {
    match val {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(s)) => s
            .split([',', '，', '\r', '\n'])
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_string)
            .collect(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_str())
            .flat_map(|s| s.split([',', '，']))
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

pub(crate) fn is_sender_allowed(sender: &str, allowed_senders: &[String]) -> bool {
    let trimmed_sender = sender.trim();
    if trimmed_sender.is_empty() && allowed_senders.is_empty() {
        return true;
    }
    if allowed_senders.iter().any(|entry| entry.trim() == "*") {
        return true;
    }
    if trimmed_sender.is_empty() {
        return false;
    }
    allowed_senders
        .iter()
        .any(|entry| entry.trim().eq_ignore_ascii_case(trimmed_sender))
}

fn is_su_delimiter(c: char) -> bool {
    c.is_whitespace() || matches!(c, ':' | '：')
}

/// Parses an incoming `/su` command or requirement string, extracting optional `@<workflow>`
/// target and normalized requirement text.
pub fn parse_su_command(raw: &str) -> ParsedSuCommand {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ParsedSuCommand {
            had_su_prefix: false,
            target_workflow: None,
            requirement: String::new(),
        };
    }

    let mut had_su_prefix = false;
    let mut rest = trimmed;
    if trimmed
        .as_bytes()
        .get(..3)
        .is_some_and(|b| b.eq_ignore_ascii_case(b"/su"))
    {
        let after = &trimmed[3..];
        let boundary_ok = after.is_empty()
            || after
                .chars()
                .next()
                .is_some_and(|c| is_su_delimiter(c) || matches!(c, '@' | '?' | '？'));
        if boundary_ok {
            had_su_prefix = true;
            rest = after.trim_start_matches(is_su_delimiter).trim();
        }
    }

    if let Some(after_at) = rest.strip_prefix('@') {
        if let Some(delim_idx) = after_at.find(is_su_delimiter) {
            let wf_tok = after_at[..delim_idx].trim();
            let req_part = after_at[delim_idx..]
                .trim_start_matches(is_su_delimiter)
                .trim();
            if !wf_tok.is_empty() {
                return ParsedSuCommand {
                    had_su_prefix,
                    target_workflow: Some(wf_tok.to_string()),
                    requirement: req_part.to_string(),
                };
            }
        } else {
            let wf_tok = after_at.trim();
            if !wf_tok.is_empty() && had_su_prefix {
                return ParsedSuCommand {
                    had_su_prefix,
                    target_workflow: Some(wf_tok.to_string()),
                    requirement: String::new(),
                };
            }
        }
    }

    ParsedSuCommand {
        had_su_prefix,
        target_workflow: None,
        requirement: rest.trim().to_string(),
    }
}

/// Resolves a workspace workflow name (or `.md` stem) against `<workspace>/workflows/*.md`,
/// refusing engine built-in workflows such as `builtin.evolve_workflow` and `builtin.query_workspace`.
pub fn resolve_workspace_workflow_name(wf_dir: &Path, raw_name: &str) -> Result<String, String> {
    let trimmed = raw_name.trim();
    if trimmed.is_empty() {
        return Err("target workflow name is required".to_string());
    }
    if resolve_builtin_workflow(trimmed).is_some() || is_builtin_workflow_name(trimmed) {
        return Err(format!("cannot evolve built-in workflow `{trimmed}`"));
    }
    let clean = trimmed.trim_end_matches(".md");
    let direct = wf_dir.join(format!("{clean}.md"));
    if direct.is_file() {
        if let Ok(raw) = std::fs::read_to_string(&direct)
            && let Ok(parsed) = parse_workflow_markdown(&raw)
            && !parsed.name.trim().is_empty()
        {
            if resolve_builtin_workflow(&parsed.name).is_some()
                || is_builtin_workflow_name(&parsed.name)
            {
                return Err(format!("cannot evolve built-in workflow `{}`", parsed.name));
            }
            return Ok(parsed.name);
        }
        return Ok(clean.to_string());
    }
    if wf_dir.is_dir()
        && let Ok(entries) = std::fs::read_dir(wf_dir)
    {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) != Some("md") {
                continue;
            }
            if let Ok(raw) = std::fs::read_to_string(&p)
                && let Ok(parsed) = parse_workflow_markdown(&raw)
                && (parsed.name == trimmed || parsed.name == clean)
            {
                if resolve_builtin_workflow(&parsed.name).is_some()
                    || is_builtin_workflow_name(&parsed.name)
                {
                    return Err(format!("cannot evolve built-in workflow `{}`", parsed.name));
                }
                return Ok(parsed.name);
            }
        }
    }
    Err(format!("workflow `{trimmed}` not found in workspace"))
}

/// Validates an optional `notify_tool` name before dispatching background evolution so
/// approval-gated, nonexistent, or recursive evolution tools fail fast.
pub async fn validate_evolve_notify_tool(
    registry: &ToolRegistry,
    notify_tool: &str,
    notify_args: Option<&Value>,
) -> Result<(), String> {
    let clean = notify_tool.trim();
    if clean.is_empty() {
        return Ok(());
    }
    if clean == BUILTIN_EVOLVE_NAME
        || clean == BUILTIN_APPROVAL_NAME
        || is_candidate_primitive(clean)
    {
        return Err(format!(
            "invalid notify_tool `{clean}`: cannot use `{BUILTIN_EVOLVE_NAME}`, `{BUILTIN_APPROVAL_NAME}`, or `candidate.*`"
        ));
    }
    let Some(info) = registry.get_tool_info(clean).await else {
        return Err(format!("notify_tool `{clean}` is not registered"));
    };
    let check_args = notify_args
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    if info.require_approval || registry.tool_requires_approval(clean, &check_args).await {
        return Err(format!(
            "notify_tool `{clean}` requires approval (`require_approval: true`), which is disallowed for background notifications"
        ));
    }
    Ok(())
}

/// Formats an approval gate prompt (for `candidate.approve_escalation` or `candidate.promote`)
/// prefixed with `[AI]` so external chat watchers ignore their own bot messages.
pub fn format_evolve_approval_chat_message(
    approval: &ApprovalRequestRecord,
    detail: Option<&CandidateDetail>,
    target_workflow: Option<&str>,
) -> String {
    let cand_id = detail
        .map(|d| d.candidate_id.as_str())
        .or_else(|| approval.arguments.get("candidate_id").and_then(|v| v.as_str()))
        .unwrap_or("-");
    let target = detail
        .map(|d| d.target_workflow.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| target_workflow.filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| {
            if detail.is_some_and(|d| d.revert_of_revision_id.is_some()) {
                "(workspace snapshot)"
            } else {
                approval.workflow_name.as_str()
            }
        });

    if approval.tool_name == CANDIDATE_APPROVE_ESCALATION {
        let items = approval
            .arguments
            .get("escalations")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .take(5)
                    .map(|it| {
                        let kind = it.get("kind").and_then(|v| v.as_str()).unwrap_or("escalation");
                        let tgt = it.get("target").and_then(|v| v.as_str()).unwrap_or("-");
                        format!("- [{kind}] {tgt}")
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        return format!(
            "[AI] ⚠️ 工作流权限升级待审批\n\
目标工作流: {target}\n\
候选: {cand_id} (approval: {})\n\
{items}\n\
请管理员回复 /授权 {cand_id}（仅一个待审批时可直接回复 /授权），或回复 /拒绝 [原因]。",
            approval.approval_id
        );
    }

    let is_revert = detail.is_some_and(|d| d.revert_of_revision_id.is_some());
    let title = if is_revert {
        "[AI] 🔔 工作流版本回退待审批"
    } else {
        "[AI] 🔔 工作流优化待审批"
    };

    let summary = detail
        .map(|d| d.summary.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| approval.arguments.get("summary").and_then(|v| v.as_str()))
        .unwrap_or("-");

    let diff_count = detail
        .map(|d| d.diffs.len())
        .or_else(|| {
            approval
                .arguments
                .get("diffs")
                .and_then(|v| v.as_array())
                .map(|a| a.len())
        })
        .unwrap_or(0);

    let files_str = detail
        .map(|d| {
            d.diffs
                .iter()
                .take(8)
                .map(|f| f.path.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "-".to_string());

    let verify_line = detail
        .and_then(|d| d.verification.as_ref())
        .map(|v| {
            format!(
                "校验: L1={} L2={} L3={}",
                if v.l1_passed { "PASS" } else { "FAIL" },
                if v.l2_passed { "PASS" } else { "FAIL" },
                if v.l3_passed {
                    "PASS".to_string()
                } else {
                    v.l3_skipped_reason
                        .clone()
                        .unwrap_or_else(|| "SKIP/FAIL".to_string())
                }
            )
        })
        .unwrap_or_else(|| "校验: 已完成".to_string());

    let diff_preview = detail
        .map(|d| {
            d.diffs
                .iter()
                .take(3)
                .map(|f| truncate_chars(&f.unified_diff, 500))
                .collect::<Vec<_>>()
                .join("\n---\n")
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_default();

    let diff_block = if diff_preview.is_empty() {
        String::new()
    } else {
        format!("\nDiff 摘要:\n{diff_preview}")
    };

    format!(
        "{title}\n\
目标工作流: {target}\n\
候选: {cand_id} (approval: {})\n\
摘要: {}\n\
变更文件({diff_count}): {files_str}\n\
{verify_line}{diff_block}\n\
请管理员回复 /授权 {cand_id}（仅一个待审批时可直接回复 /授权），或回复 /拒绝 [原因]。",
        approval.approval_id,
        truncate_chars(summary, 200)
    )
}

/// Formats a `HumanInputRequested` prompt (`ask_clarification` or `ask_sample_input`)
/// prefixed with `[AI]` so external chat watchers ignore their own bot messages.
pub fn format_evolve_human_input_chat_message(
    request_id: &str,
    trace_id: &str,
    step_id: &str,
    prompt: Option<&str>,
    detail: Option<&CandidateDetail>,
    target_workflow: Option<&str>,
) -> String {
    let cand_id = detail
        .map(|d| d.candidate_id.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("-");
    let target = detail
        .map(|d| d.target_workflow.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| target_workflow.filter(|s| !s.trim().is_empty()))
        .unwrap_or(BUILTIN_EVOLVE_WORKFLOW_NAME);
    let clean_prompt = prompt
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("请提供补充信息以继续优化。");

    if step_id == "ask_sample_input" {
        return format!(
            "[AI] 🧪 工作流优化需要试跑样例输入\n\
目标工作流: {target}\n\
候选: {cand_id} (request: {request_id}, trace: {trace_id})\n\
说明: {}\n\
请管理员回复 /回复 {cand_id} {{\"字段\":\"值\"}}（仅一个待处理时可直接回复 /回复 {{\"字段\":\"值\"}}），或回复 /拒绝 {cand_id} [原因] 取消。",
            truncate_chars(clean_prompt, 500)
        );
    }

    format!(
        "[AI] 💬 工作流优化需要补充说明\n\
目标工作流: {target}\n\
候选: {cand_id} (request: {request_id}, trace: {trace_id})\n\
问题: {}\n\
请管理员回复 /回复 {cand_id} <补充说明>（仅一个待处理时可直接回复 /回复 <补充说明>），或回复 /拒绝 {cand_id} [原因] 取消。",
        truncate_chars(clean_prompt, 500)
    )
}

/// Formats a terminal `RunFinished` chat message for read-only `/su` workspace query runs,
/// prefixed with `[AI]` so chat watchers do not re-trigger on bot replies.
pub fn format_workspace_query_finished_chat_message(
    run: &RunRecord,
    target_workflow: Option<&str>,
) -> String {
    let scope_line = target_workflow
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|t| format!("检索范围: `{t}`\n"))
        .unwrap_or_else(|| "检索范围: 全工作区工作流/工具/脚本\n".to_string());

    if run.status == RunStatus::Completed {
        let answer = run
            .final_output
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate_chars(s, 3500))
            .unwrap_or_else(|| "未在当前工作区检索到明确匹配的实现内容。".to_string());
        return format!(
            "[AI] 🔍 工作流只读检索结果\n{scope_line}trace_id: {}\n\n{answer}",
            run.trace_id
        );
    }

    if run.status == RunStatus::Cancelled {
        return format!(
            "[AI] 🚫 工作流只读检索已取消\n{scope_line}trace_id: {}\n工作区文件未做任何修改。",
            run.trace_id
        );
    }

    let reason = run
        .error
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_chars(s, 400))
        .unwrap_or_else(|| format!("status={}", run.status.as_str()));
    format!(
        "[AI] ❌ 工作流只读检索失败\n{scope_line}trace_id: {}\n原因: {reason}",
        run.trace_id
    )
}

/// Formats a terminal `RunFinished` chat message (`✅`, `🚫`, `ℹ️`, or `❌`) prefixed with `[AI]`.
pub fn format_evolve_finished_chat_message(
    run: &RunRecord,
    candidate: Option<&CandidateDetail>,
    target_workflow: Option<&str>,
) -> String {
    let is_revert = candidate.is_some_and(|d| d.revert_of_revision_id.is_some())
        || run.source == "evolve-revert"
        || run.workflow_name == BUILTIN_REVERT_WORKFLOW_NAME;
    let target = candidate
        .map(|d| d.target_workflow.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| target_workflow.filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| {
            if is_revert {
                "(workspace snapshot)"
            } else {
                run.workflow_name.as_str()
            }
        });
    let cand_id = candidate.map(|d| d.candidate_id.as_str()).unwrap_or("-");
    let promoted = candidate.is_some_and(|d| d.status == CandidateStatus::Promoted);
    let subject = if is_revert { "工作流版本回退" } else { "工作流优化" };

    if run.status == RunStatus::Completed && promoted {
        let summary = candidate
            .map(|d| d.summary.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("候选版本已提升并热加载生效");
        return format!(
            "[AI] ✅ {subject}已上线\n目标工作流: {target}\n候选: {cand_id}\ntrace_id: {}\n摘要: {}",
            run.trace_id,
            truncate_chars(summary.trim(), 300)
        );
    }

    if run.status == RunStatus::Rejected {
        return format!(
            "[AI] 🚫 {subject}已拒绝\n目标工作流: {target}\n候选: {cand_id}\ntrace_id: {}\n本次候选已放弃，原线上工作流未受影响。",
            run.trace_id
        );
    }

    if run.status == RunStatus::Completed
        && !promoted
        && candidate.is_some_and(|d| d.status == CandidateStatus::Discarded)
    {
        let reason = run
            .final_output
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate_chars(s, 300))
            .or_else(|| {
                candidate
                    .map(|d| d.summary.trim())
                    .filter(|s| !s.is_empty())
                    .map(|s| truncate_chars(s, 300))
            })
            .unwrap_or_else(|| "无需变更，候选已丢弃，原线上工作流未受影响。".to_string());
        return format!(
            "[AI] ℹ️ {subject}已取消（无需变更）\n目标工作流: {target}\n候选: {cand_id}\ntrace_id: {}\n说明: {reason}",
            run.trace_id
        );
    }

    let detail_reason = run
        .error
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .or_else(|| {
            candidate
                .and_then(|d| d.verification.as_ref())
                .and_then(|v| {
                    v.l1_errors
                        .first()
                        .cloned()
                        .or_else(|| v.l2_eval_regressions.first().cloned())
                        .or_else(|| v.l3_trial_error.clone())
                })
        })
        .or_else(|| {
            run.final_output
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(|s| truncate_chars(s.trim(), 300))
        })
        .unwrap_or_else(|| format!("status={}", run.status.as_str()));

    let headline = if run.status == RunStatus::Cancelled {
        format!("[AI] ❌ {subject}已取消")
    } else if run.status == RunStatus::Completed {
        format!("[AI] ❌ {subject}未上线（校验未通过或预算耗尽）")
    } else {
        format!("[AI] ❌ {subject}失败")
    };
    format!(
        "{headline}\n目标工作流: {target}\n候选: {cand_id}\ntrace_id: {}\n原因: {detail_reason}",
        run.trace_id
    )
}

/// Dispatches an `[AI]` progress/result notification via the configured `notify_tool`
/// unless running inside `TestSandbox` or `EvalSandbox`.
pub async fn send_evolve_chat_notification(
    registry: &ToolRegistry,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    notify_tool: &str,
    notify_args: Option<&Value>,
    message: &str,
) -> Result<(), String> {
    if current_test_sandbox().is_some() || current_eval_sandbox().is_some() {
        return Ok(());
    }
    let clean = notify_tool.trim();
    if clean.is_empty() {
        return Ok(());
    }
    let Some(info) = registry.get_tool_info(clean).await else {
        return Err(format!("notify_tool `{clean}` not found"));
    };

    let mut arg_map = notify_args
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();

    let props = info
        .parameters
        .get("properties")
        .and_then(|v| v.as_object());
    let mut injected = false;
    if let Some(p) = props {
        if p.contains_key("message") {
            arg_map.insert("message".to_string(), Value::String(message.to_string()));
            injected = true;
        }
        if p.contains_key("content") {
            arg_map.insert("content".to_string(), Value::String(message.to_string()));
            injected = true;
        }
        if !injected && p.contains_key("text") {
            arg_map.insert("text".to_string(), Value::String(message.to_string()));
            injected = true;
        }
    }
    if !injected {
        arg_map.insert("message".to_string(), Value::String(message.to_string()));
    }

    let res = registry
        .execute_tool_detailed(clean, &Value::Object(arg_map), resolver, redactor, None)
        .await;
    match res.outcome {
        ToolExecOutcome::Success(_) => Ok(()),
        ToolExecOutcome::ValidationError(err) | ToolExecOutcome::Error(err) => Err(err),
    }
}

pub(crate) async fn resolve_latest_seed_run_id(
    store: &TursoStore,
    workspace_id: &str,
    target_workflow: &str,
    exclude_trace_id: &str,
) -> Option<String> {
    let filter = RunListFilter {
        workspace_id: Some(workspace_id),
        workflow_name: Some(target_workflow),
        include_debug: false,
        top_level: true,
        limit: 20,
        ..Default::default()
    };
    let runs = store.list_runs_with_filter(&filter).await.ok()?;
    runs.into_iter()
        .find(|r| {
            r.trace_id != exclude_trace_id
                && r.parent_trace_id.is_none()
                && !r.source.eq_ignore_ascii_case("eval")
                && !r.source.eq_ignore_ascii_case("test")
                && !r.source.eq_ignore_ascii_case("debug")
                && !r.origin.kind.eq_ignore_ascii_case("eval")
                && !r.origin.kind.eq_ignore_ascii_case("debug")
        })
        .map(|r| r.trace_id)
}

pub(crate) fn is_su_help_arg(arg: &str) -> bool {
    let trimmed = arg.trim();
    if trimmed.is_empty() {
        return true;
    }
    matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "help"
            | "帮助"
            | "说明"
            | "菜单"
            | "命令"
            | "指令"
            | "用法"
            | "使用说明"
            | "?"
            | "？"
            | "-h"
            | "--help"
    )
}

pub(crate) fn is_su_history_arg(arg: &str) -> bool {
    matches!(
        arg.trim().to_ascii_lowercase().as_str(),
        "历史" | "版本" | "修订" | "状态" | "history" | "revisions" | "status"
    )
}

pub(crate) fn parse_su_revert_arg(arg: &str) -> Option<Option<String>> {
    let trimmed = arg.trim();
    for prefix in ["回退", "恢复", "回滚", "revert", "rollback"] {
        let matched = if prefix.is_ascii() {
            trimmed
                .as_bytes()
                .get(..prefix.len())
                .is_some_and(|b| b.eq_ignore_ascii_case(prefix.as_bytes()))
        } else {
            trimmed.starts_with(prefix)
        };
        if !matched {
            continue;
        }
        let rest = &trimmed[prefix.len()..];
        if rest.is_empty() {
            return Some(None);
        }
        let first_ch = rest.chars().next()?;
        if !first_ch.is_whitespace() {
            continue;
        }
        let id_part = rest.trim();
        if id_part.is_empty() {
            return Some(None);
        }
        if id_part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Some(Some(id_part.to_string()));
        }
        return None;
    }
    None
}

fn list_workspace_workflow_names(wf_dir: &Path) -> Vec<String> {
    let mut names = BTreeSet::new();
    for entry in crate::testing::load_unique_workspace_workflows(wf_dir) {
        let name = entry.canonical_name.trim().to_string();
        if !name.is_empty() && resolve_builtin_workflow(&name).is_none() {
            names.insert(name);
        }
    }
    names.into_iter().collect()
}

fn looks_like_readonly_su_question(text: &str) -> bool {
    let primary = text
        .split("\n[企微引用消息]")
        .next()
        .unwrap_or(text)
        .trim();
    if primary.is_empty() {
        return false;
    }
    let lower = primary.to_ascii_lowercase();

    let mutation_keywords = [
        "修改",
        "优化",
        "改动",
        "更改",
        "改成",
        "改为",
        "变更",
        "新增",
        "加一个",
        "加个",
        "增加",
        "添加",
        "加上",
        "补充",
        "删除",
        "删掉",
        "移除",
        "去掉",
        "调整",
        "修复",
        "重构",
        "重命名",
        "替换",
        "改一下",
        "优化一下",
        "帮我改",
        "提取出来",
        "末尾补充",
        "modify ",
        "update ",
        "refactor ",
        "fix ",
        "remove ",
        "delete ",
    ];
    if mutation_keywords.iter().any(|kw| lower.contains(kw)) {
        return false;
    }

    let interrogative_phrases = [
        "哪个工作流",
        "哪一个工作流",
        "哪个脚本",
        "哪个工具",
        "是哪个",
        "在哪个",
        "在哪里",
        "在哪",
        "是什么",
        "怎么实现",
        "如何实现",
        "实现逻辑",
        "大致逻辑",
        "大致实现",
        "处理逻辑",
        "工作原理",
        "工作流程",
        "调用链",
        "谁调用",
        "被谁调用",
        "什么时候触发",
        "多久执行",
        "触发条件",
    ];
    if interrogative_phrases.iter().any(|p| primary.contains(p)) {
        return true;
    }

    let query_openers = [
        "帮忙看",
        "帮我看",
        "帮忙查",
        "帮我查",
        "帮忙解释",
        "帮我解释",
        "解释一下",
        "介绍一下",
        "分析一下",
        "what is ",
        "which workflow",
        "how does ",
        "where is ",
    ];
    if query_openers.iter().any(|p| lower.starts_with(p)) {
        return true;
    }

    let ends_with_question = primary.ends_with('?')
        || primary.ends_with('？')
        || primary.ends_with("吗")
        || primary.ends_with("吗？")
        || primary.ends_with("吗?");
    if ends_with_question
        && [
            "逻辑", "流程", "工作流", "怎么", "为什么", "为何", "在哪", "哪个", "哪些",
            "是不是", "对不对", "这样吗", "如何", "what ", "which ", "how ", "where ",
            "why ",
        ]
        .iter()
        .any(|cue| lower.contains(cue))
    {
        return true;
    }

    false
}

pub(crate) fn parse_su_query_mode(
    wf_dir: &Path,
    cmd_target: Option<&str>,
    effective_arg: &str,
) -> Result<Option<ParsedSuQuery>, (bool, String)> {
    let trimmed = effective_arg.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    let explicit_prefixes = [
        "查一下",
        "查下",
        "查找",
        "查询",
        "查看",
        "检索",
        "搜索",
        "请问",
        "问一下",
        "问下",
        "找一下",
        "找下",
        "查",
        "问",
        "找",
        "query",
        "search",
        "ask",
        "find",
        "?",
        "？",
    ];

    for prefix in explicit_prefixes {
        let matched = if prefix.is_ascii() {
            trimmed
                .as_bytes()
                .get(..prefix.len())
                .is_some_and(|b| b.eq_ignore_ascii_case(prefix.as_bytes()))
        } else {
            trimmed.starts_with(prefix)
        };
        if !matched {
            continue;
        }
        let after = &trimmed[prefix.len()..];
        let boundary_ok = match prefix {
            "query" | "search" | "ask" | "find" => {
                after.is_empty() || after.chars().next().is_some_and(is_su_delimiter)
            }
            "问" | "找" => {
                after.is_empty()
                    || after
                        .chars()
                        .next()
                        .is_some_and(|c| is_su_delimiter(c) || c == '@')
            }
            _ => true,
        };
        if !boundary_ok {
            continue;
        }

        let mut resolved_target = if let Some(raw_t) = cmd_target {
            Some(resolve_workspace_workflow_name(wf_dir, raw_t).map_err(|e| (true, e))?)
        } else {
            None
        };

        let mut rest = after.trim_start_matches(is_su_delimiter).trim().to_string();
        if resolved_target.is_none()
            && let Some(after_at) = rest.strip_prefix('@')
        {
            let (wf_tok, after_wf) = match after_at.find(is_su_delimiter) {
                Some(idx) => (
                    after_at[..idx].trim(),
                    after_at[idx..].trim_start_matches(is_su_delimiter).trim(),
                ),
                None => (after_at.trim(), ""),
            };
            if !wf_tok.is_empty()
                && let Ok(resolved) = resolve_workspace_workflow_name(wf_dir, wf_tok)
            {
                resolved_target = Some(resolved);
                rest = after_wf.to_string();
            }
        }

        if rest.trim().is_empty()
            && let Some(ref wf) = resolved_target
        {
            rest = format!("请说明工作流 `{wf}` 的触发条件、主要步骤与核心实现逻辑。");
        }

        return Ok(Some(ParsedSuQuery {
            target_workflow: resolved_target,
            question: rest,
            explicit: true,
        }));
    }

    if looks_like_readonly_su_question(trimmed) {
        let resolved_target = if let Some(raw_t) = cmd_target {
            Some(resolve_workspace_workflow_name(wf_dir, raw_t).map_err(|e| (true, e))?)
        } else {
            None
        };
        return Ok(Some(ParsedSuQuery {
            target_workflow: resolved_target,
            question: trimmed.to_string(),
            explicit: false,
        }));
    }

    Ok(None)
}

pub(crate) fn format_su_help_reply(wf_dir: &Path, default_target: &str) -> String {
    let workflows = list_workspace_workflow_names(wf_dir);
    let wf_list_str = if workflows.is_empty() {
        format!("`{default_target}`")
    } else {
        workflows
            .iter()
            .map(|n| format!("`{n}`"))
            .collect::<Vec<_>>()
            .join("、")
    };
    let sample_wf = workflows
        .iter()
        .find(|n| n.as_str() != default_target)
        .map(String::as_str)
        .unwrap_or(default_target);

    format!(
        "### `/su` 指令使用指南\n\n\
1. **优化默认工作流及下游调用树**（后台隔离修改 + L1/L2/L3 三层校验，需群内或工作台审批切换）\n\
- `/su 把超时日志的 trace_id 也提取出来`\n\
- `/su 回答末尾补充下一步排查建议`\n\n\
2. **指定目标工作流定向优化**（使用 `@工作流名` 精确定位）\n\
- `/su @{sample_wf} 优化输出结构并补充单元测试`\n\
- 当前可用工作流：{wf_list_str}（默认目标：`{default_target}`）\n\n\
3. **只读检索工作区工作流与脚本逻辑**（不修改文件、免审批，直接群内答疑）\n\
- `/su 查 某提醒或功能是哪个工作流，大致实现逻辑是什么`\n\
- `/su 某功能是哪个工作流，大致逻辑这样吗`\n\
- `/su @工作流名 查 这个工作流有哪些步骤和工具`\n\n\
4. **查看修订历史与待审批候选**（免审批，零 Token）\n\
- `/su 历史` / `/su 版本`\n\n\
5. **校验回退历史版本**（先经隔离候选 L1/L2 校验防共享脚本冲突，需审批切换）\n\
- `/su 回退`（回退最近一次变更）\n\
- `/su 回退 <revision_id>`\n\n\
6. **群内回复审批**（仅限管理员本人）\n\
- `/授权` 或 `/授权 <cand_id>`：批准切换上线（或放行提权试跑）\n\
- `/回复 <说明或JSON>` 或 `/回复 <cand_id> <说明或JSON>`：补充需求澄清或试跑样例输入\n\
- `/拒绝` 或 `/拒绝 <原因>`：放弃候选修改，线上保持不变\n\n\
直接发送 `/su` 或 `/su 帮助` 可随时查看本说明。\n🌳 [AI]"
    )
}

fn format_revision_timestamp(raw: &str) -> String {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| {
            dt.with_timezone(&Utc)
                .format("%Y-%m-%d %H:%M:%S UTC")
                .to_string()
        })
        .unwrap_or_else(|_| raw.to_string())
}

pub(crate) async fn hydrate_human_input_candidate_fields(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace_id: &str,
    inp: &mut HumanInputRequestRecord,
) {
    let mut cand_id = inp
        .candidate_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut target_wf = inp
        .target_workflow
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if (cand_id.is_none() || target_wf.is_none())
        && let Ok(Some(run_rec)) = store.get_run_record(&inp.trace_id).await
    {
        if cand_id.is_none() {
            cand_id = run_rec
                .input_json
                .get("candidate_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        if target_wf.is_none() {
            target_wf = run_rec
                .input_json
                .get("target_workflow")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
    }
    if target_wf.is_none()
        && let Some(ref cid) = cand_id
        && let Ok(det) = get_candidate(store, marklet_home, workspace_id, cid).await
        && !det.target_workflow.trim().is_empty()
    {
        target_wf = Some(det.target_workflow);
    }
    inp.candidate_id = cand_id;
    inp.target_workflow = target_wf;
}

pub(crate) async fn format_su_history_reply(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace_id: &str,
) -> Result<(String, usize, usize), String> {
    let now = Utc::now();
    let all_pending = store.list_pending_approvals().await?;
    let pending: Vec<ApprovalRequestRecord> = all_pending
        .into_iter()
        .filter(|apr| {
            apr.workspace_id == workspace_id
                && apr.status == ApprovalStatus::Pending
                && (is_builtin_workflow_name(&apr.workflow_name)
                    || apr.tool_name.starts_with("candidate."))
                && DateTime::parse_from_rfc3339(&apr.expires_at)
                    .map(|dt| dt.with_timezone(&Utc) > now)
                    .unwrap_or(false)
        })
        .collect();

    let all_pending_inputs = store.list_pending_human_inputs().await?;
    let mut pending_inputs: Vec<HumanInputRequestRecord> = all_pending_inputs
        .into_iter()
        .filter(|inp| {
            inp.workspace_id == workspace_id
                && inp.workflow_name == BUILTIN_EVOLVE_WORKFLOW_NAME
                && DateTime::parse_from_rfc3339(&inp.expires_at)
                    .map(|dt| dt.with_timezone(&Utc) > now)
                    .unwrap_or(false)
        })
        .collect();
    for inp in &mut pending_inputs {
        hydrate_human_input_candidate_fields(store, marklet_home, workspace_id, inp).await;
    }

    let total_pending = pending.len() + pending_inputs.len();
    let revisions = list_revisions(store, workspace_id, None, 5).await?;

    let mut lines = vec![
        "### `/su` 工作流修订与审批状态".to_string(),
        String::new(),
        format!("**待审批候选（{total_pending}）**"),
    ];

    if total_pending == 0 {
        lines.push("- 暂无待审批候选".to_string());
    } else {
        for apr in &pending {
            let cand_id = apr
                .arguments
                .get("candidate_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(apr.approval_id.as_str());
            let mut target_wf = apr
                .arguments
                .get("target_workflow")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if target_wf.is_none()
                && !cand_id.is_empty()
                && let Ok(det) = get_candidate(store, marklet_home, workspace_id, cand_id).await
                && !det.target_workflow.trim().is_empty()
            {
                target_wf = Some(det.target_workflow);
            }
            let target_str = target_wf.unwrap_or_else(|| "-".to_string());
            let stage = match apr.tool_name.as_str() {
                CANDIDATE_PROMOTE => "待上线审批 (candidate.promote)".to_string(),
                CANDIDATE_APPROVE_ESCALATION => {
                    "待权限升级审批 (candidate.approve_escalation)".to_string()
                }
                other => other.to_string(),
            };
            lines.push(format!(
                "- `{cand_id}` | 目标：`{target_str}` | 阶段：{stage}（`/授权 {cand_id}` 或 `/拒绝 {cand_id}`）"
            ));
        }

        for inp in &pending_inputs {
            let display_id = inp
                .candidate_id
                .as_deref()
                .unwrap_or(inp.request_id.as_str());
            let target_str = inp.target_workflow.as_deref().unwrap_or("-");
            let stage = match inp.step_id.as_str() {
                "ask_clarification" => "待补充澄清 (ask_clarification)".to_string(),
                "ask_sample_input" => "待补充试跑入参 (ask_sample_input)".to_string(),
                other => format!("待补充输入 ({other})"),
            };
            lines.push(format!(
                "- `{display_id}` | 目标：`{target_str}` | 阶段：{stage}（`/回复 {display_id} <内容>` 或 `/拒绝 {display_id}`）"
            ));
        }
    }

    lines.push(String::new());
    lines.push(format!("**最近修订历史（{}）**", revisions.len()));
    if revisions.is_empty() {
        lines.push("- 暂无历史修订记录".to_string());
    } else {
        for rev in &revisions {
            let target_str = rev
                .target_workflow
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("-");
            let ts = format_revision_timestamp(&rev.created_at);
            let sum = truncate_chars(rev.summary.trim(), 80);
            lines.push(format!(
                "- `{}` | `{}` | `{}` | {} 文件 | {} | {}",
                rev.revision_id,
                rev.kind.as_str(),
                target_str,
                rev.changed_files.len(),
                ts,
                sum
            ));
        }
    }

    lines.push(String::new());
    lines.push("可使用 `/su 回退` 或 `/su 回退 <revision_id>` 发起校验回退。\n🌳 [AI]".to_string());
    Ok((lines.join("\n"), total_pending, revisions.len()))
}

pub(crate) fn format_revert_verification_errors(cand: &CandidateDetail) -> String {
    let Some(ref v) = cand.verification else {
        return "未生成验证报告".to_string();
    };
    let mut parts = Vec::new();
    if !v.l1_errors.is_empty() {
        parts.push(format!("L1 错误: {}", v.l1_errors.join("; ")));
    }
    if !v.l2_eval_regressions.is_empty() {
        parts.push(format!("L2 回归: {}", v.l2_eval_regressions.join("; ")));
    }
    if !v.l2_passed && v.l2_eval_regressions.is_empty() {
        if let Some(ref s) = v.l2_tests_summary {
            parts.push(format!("L2 测试未通过: {s}"));
        } else {
            parts.push("L2 测试未通过".to_string());
        }
    }
    if let Some(ref err) = v.l3_trial_error {
        parts.push(format!("L3 试跑错误: {err}"));
    } else if let Some(ref reason) = v.l3_skipped_reason
        && !v.l3_passed
    {
        parts.push(format!("L3/校验中止: {reason}"));
    }
    if parts.is_empty() {
        "候选校验未通过".to_string()
    } else {
        truncate_chars(&parts.join(" | "), 500)
    }
}

pub(crate) fn validate_evolve_notify_args(
    args: &Value,
) -> Result<(Option<String>, Option<Value>), (bool, String)> {
    let notify_args = match args.get("notify_args") {
        None | Some(Value::Null) => None,
        Some(v) if v.is_object() => Some(v.clone()),
        Some(_) => {
            return Err((true, "notify_args must be a JSON object".to_string()));
        }
    };
    let notify_tool = non_empty_str(args, "notify_tool").map(str::to_string);
    Ok((notify_tool, notify_args))
}

pub(crate) fn normalize_builtin_optional_args(schema: &Value, args: &Value) -> Value {
    let Some(obj) = args.as_object() else {
        return args.clone();
    };
    let props = schema.get("properties").and_then(|v| v.as_object());
    let mut out = serde_json::Map::with_capacity(obj.len());
    for (k, v) in obj {
        let ptype = props
            .and_then(|p| p.get(k))
            .and_then(|s| s.get("type"))
            .and_then(|t| t.as_str());
        match ptype {
            Some("array") => match v {
                Value::Null => continue,
                Value::String(s) if s.trim().is_empty() => continue,
                Value::String(_) => {
                    let items: Vec<Value> = parse_string_list(Some(v))
                        .into_iter()
                        .map(Value::String)
                        .collect();
                    out.insert(k.clone(), Value::Array(items));
                }
                _ => {
                    out.insert(k.clone(), v.clone());
                }
            },
            Some("boolean") => match v {
                Value::Null => continue,
                Value::String(s) => {
                    let t = s.trim();
                    if t.is_empty() {
                        continue;
                    } else if t.eq_ignore_ascii_case("true") {
                        out.insert(k.clone(), Value::Bool(true));
                    } else if t.eq_ignore_ascii_case("false") {
                        out.insert(k.clone(), Value::Bool(false));
                    } else {
                        out.insert(k.clone(), v.clone());
                    }
                }
                _ => {
                    out.insert(k.clone(), v.clone());
                }
            },
            Some("number" | "integer") => match v {
                Value::Null => continue,
                Value::String(s) => {
                    let t = s.trim();
                    if t.is_empty() {
                        continue;
                    } else if let Ok(n) = t.parse::<f64>()
                        && n.is_finite()
                        && let Some(num) = serde_json::Number::from_f64(n)
                    {
                        out.insert(k.clone(), Value::Number(num));
                    } else {
                        out.insert(k.clone(), v.clone());
                    }
                }
                _ => {
                    out.insert(k.clone(), v.clone());
                }
            },
            Some("object") => match v {
                Value::Null => continue,
                Value::String(s) => {
                    let t = s.trim();
                    if t.is_empty() {
                        continue;
                    } else if t.starts_with('{')
                        && let Ok(parsed @ Value::Object(_)) = serde_json::from_str::<Value>(t)
                    {
                        out.insert(k.clone(), parsed);
                    } else {
                        out.insert(k.clone(), v.clone());
                    }
                }
                _ => {
                    out.insert(k.clone(), v.clone());
                }
            },
            Some("string") => {
                if !v.is_null() {
                    out.insert(k.clone(), v.clone());
                }
            }
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    Value::Object(out)
}
