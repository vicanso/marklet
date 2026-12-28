use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::config::models::{ModelConfig, ModelKind};
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::engine::events::{RunRecord, StepExecutionRecord};
use crate::llm::{build_active_provider, complete_with_structured_fallback, ChatMessage};
use crate::registry::connections::SourceRecord;

use super::types::{EvalAssertionOutcome, EvalCase, EvalJudgeExpect, EvalJudgeResult, EvalSandbox};

#[derive(Debug, Deserialize)]
struct RawJudgeJson {
    score: f64,
    reason: String,
}

fn judge_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "score": {
                "type": "number",
                "minimum": 0.0,
                "maximum": 1.0
            },
            "reason": {
                "type": "string"
            }
        },
        "required": ["score", "reason"],
        "additionalProperties": false
    })
}

pub fn resolve_judge_model_name<'a>(
    suite_judge_model: Option<&'a str>,
    default_model: Option<&'a str>,
) -> Option<&'a str> {
    suite_judge_model
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| default_model.map(str::trim).filter(|s| !s.is_empty()))
}

fn collect_judge_sources(steps: &[StepExecutionRecord]) -> Vec<&SourceRecord> {
    let mut out = Vec::new();
    for step in steps {
        for cit in &step.citations {
            out.push(&cit.source);
        }
        for tc in &step.tool_calls {
            for src in &tc.sources {
                out.push(src);
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub async fn run_eval_judge(
    judge_spec: &EvalJudgeExpect,
    case: &EvalCase,
    run: &RunRecord,
    steps: &[StepExecutionRecord],
    judge_model_name: Option<&str>,
    models: &BTreeMap<String, ModelConfig>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    sandbox: &EvalSandbox,
) -> (Option<EvalJudgeResult>, Option<String>, EvalAssertionOutcome, u64) {
    let fail_out = |msg: String| {
        let outcome = EvalAssertionOutcome {
            kind: "judge".to_string(),
            passed: false,
            detail: msg.clone(),
        };
        (None, Some(msg), outcome, 0u64)
    };

    if let Err(cap_err) = sandbox.check_token_cap() {
        return fail_out(cap_err);
    }

    let Some(m_name) = judge_model_name else {
        return fail_out("eval_judge_error: no judge_model or workspace default model configured".to_string());
    };
    let Some(model_cfg) = models.get(m_name) else {
        return fail_out(format!("eval_judge_error: unknown judge model `{m_name}`"));
    };
    if model_cfg.kind != ModelKind::Chat {
        return fail_out(format!(
            "eval_judge_error: judge model `{m_name}` must have `kind: chat`"
        ));
    }

    let provider = match build_active_provider(m_name, model_cfg, resolver, redactor) {
        Ok(p) => p,
        Err(e) => return fail_out(format!("eval_judge_error: {e}")),
    };

    let intercepted = sandbox.intercepted_calls();
    let sources = collect_judge_sources(steps);
    let input_str = serde_json::to_string_pretty(&case.input).unwrap_or_else(|_| "{}".into());
    let sources_str = serde_json::to_string_pretty(&sources).unwrap_or_else(|_| "[]".into());
    let output_str = run.final_output.as_deref().unwrap_or("");
    let intercepted_str = serde_json::to_string(&intercepted).unwrap_or_else(|_| "[]".into());

    let messages = vec![
        ChatMessage::system(
            "You are a strict evaluation judge for AI workflows. Score the final workflow output against the rubric on a 0.0 to 1.0 scale and return JSON { \"score\": number, \"reason\": string }.",
        ),
        ChatMessage::user(format!(
            "Rubric:\n{}\n\nCase input:\n{}\n\nRetrieved/cited sources:\n{}\n\nRun status: {}\nFinal output:\n{}\n\nIntercepted side effects:\n{}",
            judge_spec.rubric,
            redactor.redact_str(&input_str),
            redactor.redact_str(&sources_str),
            run.status.as_str(),
            redactor.redact_str(output_str),
            redactor.redact_str(&intercepted_str),
        )),
    ];

    let schema = judge_output_schema();
    let resp = match complete_with_structured_fallback(
        provider.as_ref(),
        model_cfg,
        messages,
        Vec::new(),
        true,
        Some(&schema),
        0.0,
        None,
    )
    .await
    {
        Ok(r) => r,
        Err(e) => return fail_out(format!("eval_judge_error: {e}")),
    };

    let judge_tokens = resp.usage.total_tokens;
    if judge_tokens > 0 {
        sandbox.record_tokens(judge_tokens);
    }

    let parsed: RawJudgeJson = match serde_json::from_str(&resp.content) {
        Ok(v) => v,
        Err(e) => {
            return (
                None,
                Some(format!("eval_judge_error: invalid judge JSON output ({e})")),
                EvalAssertionOutcome {
                    kind: "judge".to_string(),
                    passed: false,
                    detail: format!("invalid judge JSON: {e}"),
                },
                judge_tokens,
            );
        }
    };

    let score = parsed.score;
    let reason = redactor.redact_str(parsed.reason.trim());
    if !score.is_finite() || !(0.0..=1.0).contains(&score) {
        let err_msg = format!(
            "eval_judge_error: judge returned out-of-range score {score} (expected 0.0..=1.0): {reason}"
        );
        return (
            Some(EvalJudgeResult {
                score,
                pass_score: judge_spec.pass_score,
                passed: false,
                reason,
            }),
            Some(err_msg.clone()),
            EvalAssertionOutcome {
                kind: "judge".to_string(),
                passed: false,
                detail: err_msg,
            },
            judge_tokens,
        );
    }

    let passed = score >= judge_spec.pass_score;
    let result = EvalJudgeResult {
        score,
        pass_score: judge_spec.pass_score,
        passed,
        reason: reason.clone(),
    };
    let detail = format!(
        "judge score {score:.2} {} threshold {:.2}: {reason}",
        if passed { ">=" } else { "<" },
        judge_spec.pass_score
    );
    let failure = (!passed).then(|| detail.clone());
    (
        Some(result),
        failure,
        EvalAssertionOutcome {
            kind: "judge".to_string(),
            passed,
            detail,
        },
        judge_tokens,
    )
}
