use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use chrono::Utc;
use futures::stream::{self, StreamExt};
use tokio::sync::broadcast;

use crate::config::actors::Actor;
use crate::config::workflow::{DiagnosticSeverity, ParsedWorkflow};
use crate::engine::approval::ApprovalBroker;
use crate::engine::events::{RunEvent, RunOrigin, RunRecord, StepExecutionRecord};
use crate::llm::LiveLlmAdapter;
use crate::store::turso::{
    EvalCaseDiffStatus, EvalCaseResultRecord, EvalRunRecord, EvalRunWithCases,
};
use crate::supervisor::{
    HostWorkspaceSnapshot, LeasePolicy, RunSupervisor, SupervisorConfig, WorkflowTarget,
};

use super::assertions::evaluate_eval_case_expectations;
use super::judge::{resolve_judge_model_name, run_eval_judge};
use super::types::{
    EvalCase, EvalCaseResult, EvalFileDiagnostic, EvalSandbox, EvalSuiteFile, EvalSuiteInfo,
    RunEvalsSummary, RunWorkspaceEvalsOptions,
};
use super::validator::validate_workspace_eval_files;

pub fn resolve_eval_actor(default_actor: Option<&Actor>, case_actor: Option<&Actor>) -> Option<Actor> {
    case_actor.cloned().or_else(|| default_actor.cloned())
}

pub fn list_workspace_eval_suites(ws_dir: &Path) -> Result<(Vec<EvalSuiteInfo>, Vec<EvalFileDiagnostic>), String> {
    let (files, diags) = validate_workspace_eval_files(ws_dir, None, None)?;
    let mut suites = Vec::new();
    for f in files {
        if let Ok(s) = f.parsed {
            suites.push(EvalSuiteInfo {
                workflow: f.target_workflow,
                file_name: f.file_name,
                description: s.description,
                model: s.model,
                judge_model: s.judge_model,
                concurrency: s.concurrency,
                max_tokens: s.max_tokens,
                cases: s.cases,
            });
        }
    }
    Ok((suites, diags))
}

#[allow(clippy::too_many_arguments)]
async fn run_single_eval_case(
    wf: ParsedWorkflow,
    suite: &EvalSuiteFile,
    case: EvalCase,
    opts: &RunWorkspaceEvalsOptions,
    effective_model_override: Option<String>,
    suite_tokens: Arc<AtomicU64>,
) -> EvalCaseResult {
    let t0 = Instant::now();
    let actor = resolve_eval_actor(suite.defaults.actor.as_ref(), case.actor.as_ref());
    let sandbox = Arc::new(EvalSandbox::new(
        &case,
        effective_model_override,
        suite_tokens,
        suite.max_tokens,
    ));

    let conversation_key = if wf.conversation.is_some() {
        case.conversation.as_ref().map(|conv| {
            let key = conv.effective_key();
            if !conv.turns.is_empty() {
                sandbox.seed_conversation(&wf.name, &key, &conv.turns);
            }
            key
        })
    } else {
        None
    };

    let (events_tx, _) = broadcast::channel::<RunEvent>(256);
    let broker = Arc::new(ApprovalBroker::new(
        events_tx.clone(),
        opts.persistent_store.clone(),
    ));
    let ws_path = Path::new(&opts.workspace.path);
    let snapshot = HostWorkspaceSnapshot {
        workspace: opts.workspace.clone(),
        workspace_config: crate::config::workspace::load_workspace_config(ws_path)
            .unwrap_or_default(),
        actors_file: crate::config::actors::load_actors_yaml(ws_path).unwrap_or_default(),
        models: opts.models.clone(),
        default_model: opts.default_model.clone(),
        registry: opts.registry.clone(),
        resolver: opts.resolver.clone(),
        redactor: opts.redactor.clone(),
    };
    let mut cfg = SupervisorConfig::new(opts.resolver.marklet_home().to_path_buf())
        .with_events_and_broker(events_tx, broker);
    cfg.approval_timeout_ms = 5_000;
    let llm_factory = crate::llm::current_llm_factory().unwrap_or_else(|| Arc::new(LiveLlmAdapter));
    let sup = RunSupervisor::for_test_snapshot_with(
        cfg,
        snapshot,
        opts.persistent_store.clone(),
        llm_factory,
        LeasePolicy::Unleased,
    );

    let run_res = sup
        .run(&opts.workspace.id, WorkflowTarget::Parsed(wf.clone()))
        .trace_id(format!("trc_{}", uuid::Uuid::new_v4().simple()))
        .session_id(format!("ses_eval_{}", uuid::Uuid::new_v4().simple()))
        .input(case.input.clone())
        .source("eval")
        .origin(RunOrigin {
            kind: "eval".to_string(),
            trigger_id: None,
            catch_up: false,
        })
        .maybe_actor(actor)
        .maybe_conversation_key(conversation_key)
        .approval_timeout_ms(5_000)
        .in_eval_sandbox(sandbox.clone())
        .await;

    let run: RunRecord = match run_res {
        Ok(r) => r,
        Err(err) => {
            return EvalCaseResult {
                workflow: wf.name,
                case_id: case.id,
                passed: false,
                trace_id: None,
                diff_status: EvalCaseDiffStatus::New,
                failures: vec![err.into_string()],
                assertions: Vec::new(),
                intercepted_calls: sandbox.intercepted_calls(),
                judge: None,
                total_tokens: 0,
                duration_ms: t0.elapsed().as_millis() as u64,
            };
        }
    };

    let steps: Vec<StepExecutionRecord> = opts
        .persistent_store
        .get_run_detail(&run.trace_id)
        .await
        .ok()
        .flatten()
        .map(|d| d.steps)
        .unwrap_or_default();

    let (mut assertions, mut failures) =
        evaluate_eval_case_expectations(&case.expect, &run, &steps, &sandbox);

    let mut judge_res = None;
    let mut judge_tokens = 0u64;
    if let Some(judge_spec) = &case.expect.judge {
        let jmodel = resolve_judge_model_name(
            suite.judge_model.as_deref(),
            opts.default_model.as_deref(),
        );
        let (jr, jfail, joutcome, jtok) = run_eval_judge(
            judge_spec,
            &case,
            &run,
            &steps,
            jmodel,
            &opts.models,
            &opts.resolver,
            &opts.redactor,
            &sandbox,
        )
        .await;
        judge_res = jr;
        judge_tokens = jtok;
        if let Some(f) = jfail {
            failures.push(f);
        }
        assertions.push(joutcome);
    }

    EvalCaseResult {
        workflow: wf.name,
        case_id: case.id,
        passed: failures.is_empty(),
        trace_id: Some(run.trace_id),
        diff_status: EvalCaseDiffStatus::New,
        failures,
        assertions,
        intercepted_calls: sandbox.intercepted_calls(),
        judge: judge_res,
        total_tokens: run.total_tokens.total_tokens + judge_tokens,
        duration_ms: t0.elapsed().as_millis() as u64,
    }
}

pub async fn run_workspace_evals(opts: RunWorkspaceEvalsOptions) -> Result<RunEvalsSummary, String> {
    run_workspace_evals_boxed(opts).await
}

#[inline(never)]
fn run_workspace_evals_boxed(
    opts: RunWorkspaceEvalsOptions,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<RunEvalsSummary, String>> + Send>> {
    Box::pin(run_workspace_evals_inner(opts))
}

async fn run_workspace_evals_inner(
    opts: RunWorkspaceEvalsOptions,
) -> Result<RunEvalsSummary, String> {
    let ws_dir = Path::new(&opts.workspace.path);
    let wf_dir = ws_dir.join("workflows");
    let wf_entries = crate::testing::load_unique_workspace_workflows(&wf_dir);
    let mut alias_to_wf: HashMap<String, ParsedWorkflow> = HashMap::new();
    for entry in wf_entries {
        alias_to_wf.insert(entry.canonical_name.clone(), entry.parsed.clone());
        alias_to_wf
            .entry(entry.stem.clone())
            .or_insert(entry.parsed);
    }

    let (discovered, all_diags) = validate_workspace_eval_files(
        ws_dir,
        None,
        Some((&opts.models, opts.default_model.as_deref())),
    )?;

    let wf_filter = opts
        .workflow_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let case_filter = opts
        .case_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let selected: Vec<_> = discovered
        .into_iter()
        .filter(|f| {
            wf_filter.is_none_or(|wf| {
                f.target_workflow == wf || f.stem == wf || f.file_name == wf
            })
        })
        .collect();

    if let Some(wf) = wf_filter
        && selected.is_empty()
    {
        return Err(format!("No eval suite found for workflow `{wf}`"));
    }

    let mut diags_by_file: HashMap<String, Vec<String>> = HashMap::new();
    for d in &all_diags {
        if d.severity == DiagnosticSeverity::Error {
            diags_by_file
                .entry(d.file_name.clone())
                .or_default()
                .push(format!("[{}] {}", d.code, d.message));
        }
    }
    let relevant_diags: Vec<EvalFileDiagnostic> = all_diags
        .into_iter()
        .filter(|d| selected.iter().any(|f| f.file_name == d.file_name))
        .collect();

    let mut targets = Vec::new();
    let mut runs_out: Vec<EvalRunWithCases> = Vec::new();
    let mut all_results: Vec<EvalCaseResult> = Vec::new();

    for file in selected {
        targets.push(file.file_name.clone());
        let file_errors = diags_by_file.get(&file.file_name).cloned().unwrap_or_default();
        let Ok(suite) = file.parsed else {
            if !file_errors.is_empty() {
                all_results.push(EvalCaseResult {
                    workflow: file.target_workflow.clone(),
                    case_id: file.file_name.clone(),
                    passed: false,
                    trace_id: None,
                    diff_status: EvalCaseDiffStatus::New,
                    failures: file_errors,
                    assertions: Vec::new(),
                    intercepted_calls: Vec::new(),
                    judge: None,
                    total_tokens: 0,
                    duration_ms: 0,
                });
            }
            continue;
        };

        let matching_cases: Vec<EvalCase> = suite
            .cases
            .iter()
            .filter(|c| case_filter.is_none_or(|cf| c.id == cf))
            .cloned()
            .collect();
        if matching_cases.is_empty() {
            continue;
        }

        let suite_t0 = Instant::now();
        let effective_model_override = opts
            .model_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| suite.model.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string));

        let suite_wf = alias_to_wf
            .get(&file.target_workflow)
            .or_else(|| alias_to_wf.get(&file.stem))
            .cloned();

        let suite_tokens = Arc::new(AtomicU64::new(0));
        let mut case_results: Vec<EvalCaseResult> = if !file_errors.is_empty() || suite_wf.is_none() {
            let errs = if !file_errors.is_empty() {
                file_errors
            } else {
                vec![format!("EVAL_UNKNOWN_WORKFLOW: `{}` not found", file.target_workflow)]
            };
            matching_cases
                .into_iter()
                .map(|c| EvalCaseResult {
                    workflow: file.target_workflow.clone(),
                    case_id: c.id,
                    passed: false,
                    trace_id: None,
                    diff_status: EvalCaseDiffStatus::New,
                    failures: errs.clone(),
                    assertions: Vec::new(),
                    intercepted_calls: Vec::new(),
                    judge: None,
                    total_tokens: 0,
                    duration_ms: 0,
                })
                .collect()
        } else {
            let wf = suite_wf.expect("checked Some");
            let concurrency = suite.concurrency.clamp(1, 8);
            let mut indexed: Vec<(usize, EvalCaseResult)> = stream::iter(matching_cases.into_iter().enumerate())
                .map(|(idx, case)| {
                    let wf = wf.clone();
                    let suite_ref = &suite;
                    let opts_ref = &opts;
                    let model_ov = effective_model_override.clone();
                    let st = suite_tokens.clone();
                    async move {
                        let res = run_single_eval_case(wf, suite_ref, case, opts_ref, model_ov, st).await;
                        (idx, res)
                    }
                })
                .buffer_unordered(concurrency)
                .collect()
                .await;
            indexed.sort_by_key(|(idx, _)| *idx);
            indexed.into_iter().map(|(_, r)| r).collect()
        };

        let passed_count = case_results.iter().filter(|c| c.passed).count();
        let failed_count = case_results.len() - passed_count;
        let eval_run_id = format!("evr_{}", uuid::Uuid::new_v4().simple());
        let run_rec = EvalRunRecord {
            id: eval_run_id.clone(),
            workspace_id: opts.workspace.id.clone(),
            workflow: file.target_workflow.clone(),
            model_override: effective_model_override,
            judge_model: suite.judge_model.clone(),
            passed: passed_count,
            failed: failed_count,
            total_cases: case_results.len(),
            total_tokens: suite_tokens.load(Ordering::SeqCst),
            duration_ms: suite_t0.elapsed().as_millis() as u64,
            created_at: Utc::now().to_rfc3339(),
        };
        let case_recs: Vec<EvalCaseResultRecord> = case_results
            .iter()
            .map(|cr| EvalCaseResultRecord {
                eval_run_id: eval_run_id.clone(),
                case_id: cr.case_id.clone(),
                passed: cr.passed,
                trace_id: cr.trace_id.clone(),
                diff_status: cr.diff_status,
                failures: cr.failures.clone(),
                assertions: cr
                    .assertions
                    .iter()
                    .filter_map(|a| serde_json::to_value(a).ok())
                    .collect(),
                intercepted_calls: cr
                    .intercepted_calls
                    .iter()
                    .filter_map(|c| serde_json::to_value(c).ok())
                    .collect(),
                judge: cr.judge.as_ref().and_then(|j| serde_json::to_value(j).ok()),
                total_tokens: cr.total_tokens,
                duration_ms: cr.duration_ms,
            })
            .collect();

        let persisted = opts
            .persistent_store
            .insert_eval_run_and_prune(run_rec, case_recs)
            .await?;
        for (cr, pr) in case_results.iter_mut().zip(persisted.cases.iter()) {
            cr.diff_status = pr.diff_status;
        }
        runs_out.push(persisted);
        all_results.extend(case_results);
    }

    if let Some(cf) = case_filter
        && all_results.is_empty()
        && relevant_diags.is_empty()
    {
        return Err(format!("No eval case `{cf}` found"));
    }

    let passed = all_results.iter().filter(|r| r.passed).count();
    let failed = all_results.len() - passed;

    Ok(RunEvalsSummary {
        targets,
        diagnostics: relevant_diags,
        runs: runs_out,
        results: all_results,
        passed,
        failed,
    })
}
