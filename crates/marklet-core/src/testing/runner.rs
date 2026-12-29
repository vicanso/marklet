use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use chrono::Utc;
use futures::future::join_all;
use serde_json::Value;
use tokio::sync::{broadcast, Semaphore};

use crate::config::models::ModelConfig;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::workflow::{
    collect_workspace_workflows, extract_workflow_call_targets, parse_workflow_markdown,
    DiagnosticSeverity, ParsedWorkflow,
};
use crate::engine::approval::ApprovalBroker;
use crate::engine::events::{RunEvent, RunOrigin, RunStatus};
use crate::llm::LiveLlmAdapter;
use crate::registry::ToolRegistry;
use crate::store::turso::{TursoStore, WorkspaceRecord};
use crate::supervisor::{
    HostWorkspaceSnapshot, LeasePolicy, RunSupervisor, SupervisorConfig, WorkflowTarget,
};

use super::assertions::{evaluate_case_expectations, validate_test_file_with_context};
use super::types::{
    DiscoveredTestFile, MockEntry, MockErrorSpec, MockOutcomeSpec, MockOutputSpec,
    MockSequenceSpec, RunTestsSummary, RunWorkspaceTestsOptions, SaveTestCaseResult, TestCaseResult,
    TestSandbox, TestValidationContext, WorkflowTestCase, WorkflowTestExpectation,
    WorkflowTestFile, WorkflowTestMocks, WorkspaceWorkflowEntry,
};

pub fn discover_workspace_test_files(ws_dir: &Path) -> Vec<DiscoveredTestFile> {
    let wf_dir = ws_dir.join("workflows");
    let Ok(entries) = std::fs::read_dir(&wf_dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|name| name.ends_with(".test.yaml"))
        })
        .collect();
    paths.sort();

    let mut out = Vec::new();
    for path in paths {
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let stem = file_name
            .strip_suffix(".test.yaml")
            .unwrap_or(&file_name)
            .to_string();
        let parsed = match std::fs::read_to_string(&path) {
            Ok(raw) => crate::config::yaml_util::from_yaml_str::<WorkflowTestFile>(&raw),
            Err(e) => Err(e.to_string()),
        };
        let target_workflow = match &parsed {
            Ok(tf) => tf
                .workflow
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&stem)
                .to_string(),
            Err(_) => stem.clone(),
        };
        out.push(DiscoveredTestFile {
            file_name,
            path,
            stem,
            target_workflow,
            parsed,
        });
    }
    out
}

pub fn load_unique_workspace_workflows(wf_dir: &Path) -> Vec<WorkspaceWorkflowEntry> {
    let Ok(entries) = std::fs::read_dir(wf_dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("md"))
        .collect();
    paths.sort();

    let mut out = Vec::new();
    for path in paths {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(parsed) = parse_workflow_markdown(&raw) {
            let canonical_name = if !parsed.name.trim().is_empty() {
                parsed.name.trim().to_string()
            } else {
                stem.clone()
            };
            out.push(WorkspaceWorkflowEntry {
                stem,
                canonical_name,
                parsed,
            });
        }
    }
    out
}

pub fn resolve_workflow_md_stem(wf_dir: &Path, workflow_name: &str) -> Option<String> {
    let entries = load_unique_workspace_workflows(wf_dir);
    for entry in &entries {
        if entry.canonical_name == workflow_name || entry.stem == workflow_name {
            return Some(entry.stem.clone());
        }
    }
    None
}

pub fn build_reverse_call_graph(wf_dir: &Path) -> BTreeMap<String, Vec<String>> {
    let entries = load_unique_workspace_workflows(wf_dir);
    let mut alias_to_canonical: HashMap<String, String> = HashMap::new();
    for entry in &entries {
        alias_to_canonical.insert(entry.canonical_name.clone(), entry.canonical_name.clone());
        alias_to_canonical
            .entry(entry.stem.clone())
            .or_insert_with(|| entry.canonical_name.clone());
    }

    let mut graph: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entry in &entries {
        let caller = &entry.canonical_name;
        for target in extract_workflow_call_targets(&entry.parsed) {
            let callee = alias_to_canonical
                .get(&target)
                .cloned()
                .unwrap_or(target);
            let list = graph.entry(callee).or_default();
            if !list.contains(caller) {
                list.push(caller.clone());
            }
        }
    }
    graph
}

pub fn collect_affected_workflows(wf_dir: &Path, target_workflow: &str) -> Vec<String> {
    let entries = load_unique_workspace_workflows(wf_dir);
    let mut alias_to_canonical: HashMap<String, String> = HashMap::new();
    for entry in &entries {
        alias_to_canonical.insert(entry.canonical_name.clone(), entry.canonical_name.clone());
        alias_to_canonical
            .entry(entry.stem.clone())
            .or_insert_with(|| entry.canonical_name.clone());
    }

    let root = alias_to_canonical
        .get(target_workflow)
        .cloned()
        .unwrap_or_else(|| target_workflow.to_string());
    let rev_graph = build_reverse_call_graph(wf_dir);

    let mut visited = HashSet::new();
    let mut order = Vec::new();
    let mut queue = VecDeque::from([root.clone()]);
    visited.insert(root);

    while let Some(wf) = queue.pop_front() {
        order.push(wf.clone());
        if let Some(callers) = rev_graph.get(&wf) {
            for caller in callers {
                if visited.insert(caller.clone()) {
                    queue.push_back(caller.clone());
                }
            }
        }
    }
    order
}

async fn evaluate_and_run_case(
    workflow: ParsedWorkflow,
    case: WorkflowTestCase,
    workspace: WorkspaceRecord,
    models: BTreeMap<String, ModelConfig>,
    default_model: Option<String>,
    registry: Arc<ToolRegistry>,
    resolver: Arc<SecretResolver>,
    redactor: Arc<SecretRedactor>,
    persistent_store: Arc<TursoStore>,
) -> TestCaseResult {
    let t0 = Instant::now();
    let wf_name = workflow.name.clone();
    let case_name = case.name.clone();

    let ephemeral_store = match TursoStore::open_in_memory().await {
        Ok(s) => Arc::new(s),
        Err(err) => {
            return TestCaseResult {
                workflow: wf_name,
                case_name,
                passed: false,
                failures: vec![format!("Failed to initialize ephemeral test store: {err}")],
                duration_ms: t0.elapsed().as_millis() as u64,
            };
        }
    };

    for ckpt in &case.checkpoints {
        if let Err(err) = ephemeral_store
            .commit_checkpoint(&workspace.id, &workflow.name, ckpt, "test_seed")
            .await
        {
            return TestCaseResult {
                workflow: wf_name,
                case_name,
                passed: false,
                failures: vec![format!("Failed to seed checkpoint `{ckpt}`: {err}")],
                duration_ms: t0.elapsed().as_millis() as u64,
            };
        }
    }

    let sandbox = Arc::new(TestSandbox::new(&case, persistent_store));
    let conversation_key = case.conversation.as_ref().map(|conv| {
        let key = conv.effective_key();
        sandbox.seed_conversation(&workflow.name, &key, &conv.turns);
        key
    });
    let (events_tx, _) = broadcast::channel::<RunEvent>(128);
    let approval_broker = Arc::new(ApprovalBroker::new(events_tx.clone(), ephemeral_store.clone()));
    let trace_id = format!("trc_{}", uuid::Uuid::new_v4().simple());
    let session_id = format!("ses_{}", uuid::Uuid::new_v4().simple());

    let ws_path = Path::new(&workspace.path);
    let snapshot = HostWorkspaceSnapshot {
        workspace: workspace.clone(),
        workspace_config: crate::config::workspace::load_workspace_config(ws_path)
            .unwrap_or_default(),
        actors_file: crate::config::actors::load_actors_yaml(ws_path).unwrap_or_default(),
        models,
        default_model,
        registry,
        resolver: resolver.clone(),
        redactor,
    };
    let mut cfg = SupervisorConfig::new(resolver.marklet_home().to_path_buf())
        .with_events_and_broker(events_tx, approval_broker);
    cfg.approval_timeout_ms = 1_000;
    let llm_factory = crate::llm::current_llm_factory().unwrap_or_else(|| Arc::new(LiveLlmAdapter));
    let sup = RunSupervisor::for_test_snapshot_with(
        cfg,
        snapshot,
        ephemeral_store.clone(),
        llm_factory,
        LeasePolicy::Unleased,
    );

    let run_res = sup
        .run(&workspace.id, WorkflowTarget::Parsed(workflow.clone()))
        .trace_id(trace_id.clone())
        .session_id(session_id)
        .input(case.input.clone())
        .source("test")
        .origin(RunOrigin {
            kind: "test".to_string(),
            trigger_id: Some(case_name.clone()),
            catch_up: false,
        })
        .maybe_conversation_key(conversation_key)
        .approval_timeout_ms(1_000)
        .in_test_sandbox(sandbox.clone())
        .await;

    let run = match run_res {
        Ok(r) => r,
        Err(err) => {
            return TestCaseResult {
                workflow: wf_name,
                case_name,
                passed: false,
                failures: vec![err.into_string()],
                duration_ms: t0.elapsed().as_millis() as u64,
            };
        }
    };

    let detail = match ephemeral_store.get_run_detail(&run.trace_id).await {
        Ok(Some(d)) => d,
        Ok(None) => {
            return TestCaseResult {
                workflow: wf_name,
                case_name,
                passed: false,
                failures: vec!["Test run trace was missing from ephemeral store".to_string()],
                duration_ms: t0.elapsed().as_millis() as u64,
            };
        }
        Err(err) => {
            return TestCaseResult {
                workflow: wf_name,
                case_name,
                passed: false,
                failures: vec![format!("Failed to load ephemeral trace: {err}")],
                duration_ms: t0.elapsed().as_millis() as u64,
            };
        }
    };

    let failures = evaluate_case_expectations(&workflow, &case, &run, &detail, &sandbox);

    TestCaseResult {
        workflow: wf_name,
        case_name,
        passed: failures.is_empty(),
        failures,
        duration_ms: t0.elapsed().as_millis() as u64,
    }
}

pub async fn run_workspace_tests(opts: RunWorkspaceTestsOptions) -> Result<RunTestsSummary, String> {
    run_workspace_tests_boxed(opts).await
}

#[inline(never)]
fn run_workspace_tests_boxed(
    opts: RunWorkspaceTestsOptions,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<RunTestsSummary, String>> + Send>> {
    Box::pin(run_workspace_tests_inner(opts))
}

async fn run_workspace_tests_inner(
    opts: RunWorkspaceTestsOptions,
) -> Result<RunTestsSummary, String> {
    let ws_dir = Path::new(&opts.workspace.path);
    let wf_dir = ws_dir.join("workflows");
    let entries = load_unique_workspace_workflows(&wf_dir);

    let mut alias_to_entry: HashMap<String, WorkspaceWorkflowEntry> = HashMap::new();
    let mut avail_wfs = HashSet::new();
    for entry in &entries {
        avail_wfs.insert(entry.canonical_name.clone());
        avail_wfs.insert(entry.stem.clone());
        alias_to_entry.insert(entry.canonical_name.clone(), entry.clone());
        alias_to_entry
            .entry(entry.stem.clone())
            .or_insert_with(|| entry.clone());
    }

    let targets: Vec<String> = if let Some(filter) = opts
        .workflow_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !avail_wfs.contains(filter) {
            return Err(format!("Workflow `{filter}` not found in workspace"));
        }
        if opts.include_callers {
            collect_affected_workflows(&wf_dir, filter)
        } else {
            let canonical = alias_to_entry
                .get(filter)
                .map(|e| e.canonical_name.clone())
                .unwrap_or_else(|| filter.to_string());
            vec![canonical]
        }
    } else {
        entries.iter().map(|e| e.canonical_name.clone()).collect()
    };

    let target_set: HashSet<String> = targets.iter().cloned().collect();
    let discovered = discover_workspace_test_files(ws_dir);

    let mut selected_files = Vec::new();
    for file in discovered {
        if opts.workflow_filter.is_some() {
            let mapped = alias_to_entry
                .get(&file.target_workflow)
                .map(|e| e.canonical_name.as_str())
                .unwrap_or(file.target_workflow.as_str());
            let mapped_stem = alias_to_entry
                .get(&file.stem)
                .map(|e| e.canonical_name.as_str())
                .unwrap_or(file.stem.as_str());
            if !target_set.contains(mapped)
                && !target_set.contains(mapped_stem)
                && !target_set.contains(&file.target_workflow)
                && !target_set.contains(&file.stem)
            {
                continue;
            }
        }
        selected_files.push(file);
    }

    let wf_contracts = collect_workspace_workflows(&wf_dir);
    let reg_tools = opts.registry.registered_names().await;
    let approval_tools = opts.registry.approval_gated_names().await;
    let side_effect_tools = opts.registry.side_effect_names().await;
    let tools_file = crate::config::tools::load_tools_file(ws_dir).unwrap_or_default();
    let configured_mcp: HashSet<String> = tools_file
        .mcp_servers
        .iter()
        .map(|s| s.name.clone())
        .collect();

    let vctx = TestValidationContext {
        available_workflows: &avail_wfs,
        workflow_contracts: &wf_contracts,
        registered_tools: &reg_tools,
        approval_gated_tools: &approval_tools,
        side_effect_tools: &side_effect_tools,
        configured_mcp_servers: &configured_mcp,
    };

    let mut all_diagnostics = Vec::new();
    let mut executable_suites: Vec<(ParsedWorkflow, String, Vec<WorkflowTestCase>, Vec<String>)> =
        Vec::new();

    for file in &selected_files {
        let file_diags = validate_test_file_with_context(file, &vctx);
        let file_errors: Vec<String> = file_diags
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Error)
            .map(|d| format!("[{}] {}", d.code, d.message))
            .collect();
        all_diagnostics.extend(file_diags);

        let Ok(tf) = &file.parsed else {
            continue;
        };
        let matching_cases: Vec<WorkflowTestCase> = tf
            .cases
            .iter()
            .filter(|c| {
                opts.case_filter
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none_or(|f| c.name == f)
            })
            .cloned()
            .collect();
        if matching_cases.is_empty() {
            continue;
        }
        if let Some(entry) = alias_to_entry
            .get(&file.target_workflow)
            .or_else(|| alias_to_entry.get(&file.stem))
        {
            executable_suites.push((
                entry.parsed.clone(),
                file.file_name.clone(),
                matching_cases,
                file_errors,
            ));
        }
    }

    if let Some(cf) = opts
        .case_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if executable_suites.is_empty() && all_diagnostics.is_empty() {
            return Err(format!("No test case named `{cf}` found"));
        }
    }

    let semaphore = Arc::new(Semaphore::new(4));
    let suite_futs = executable_suites
        .into_iter()
        .map(|(wf, _file_name, cases, file_errors)| {
            let sem = semaphore.clone();
            let ws = opts.workspace.clone();
            let models = opts.models.clone();
            let default_model = opts.default_model.clone();
            let reg = opts.registry.clone();
            let resolver = opts.resolver.clone();
            let redactor = opts.redactor.clone();
            let persistent_store = opts.persistent_store.clone();
            async move {
                let _permit = sem.acquire_owned().await.expect("semaphore");
                let mut results = Vec::with_capacity(cases.len());
                for case in cases {
                    if !file_errors.is_empty() {
                        results.push(TestCaseResult {
                            workflow: wf.name.clone(),
                            case_name: case.name,
                            passed: false,
                            failures: file_errors.clone(),
                            duration_ms: 0,
                        });
                        continue;
                    }
                    let res = evaluate_and_run_case(
                        wf.clone(),
                        case,
                        ws.clone(),
                        models.clone(),
                        default_model.clone(),
                        reg.clone(),
                        resolver.clone(),
                        redactor.clone(),
                        persistent_store.clone(),
                    )
                    .await;
                    results.push(res);
                }
                results
            }
        });

    let suite_results = join_all(suite_futs).await;
    let mut results = Vec::new();
    for mut chunk in suite_results {
        results.append(&mut chunk);
    }

    let passed = results.iter().filter(|r| r.passed).count();
    let failed = results.len() - passed;

    Ok(RunTestsSummary {
        targets,
        diagnostics: all_diagnostics,
        results,
        passed,
        failed,
    })
}

fn outcome_from_step_or_text(
    output_json: Option<&Value>,
    output_text: &str,
) -> MockOutcomeSpec {
    let val = output_json
        .cloned()
        .or_else(|| serde_json::from_str::<Value>(output_text).ok())
        .unwrap_or_else(|| Value::String(output_text.to_string()));
    MockOutcomeSpec::Output(MockOutputSpec { output: val })
}

fn collapse_mock_sequence(items: Vec<MockOutcomeSpec>) -> MockEntry {
    if items.len() == 1 {
        MockEntry::Outcome(items.into_iter().next().expect("one item"))
    } else {
        MockEntry::Sequence(MockSequenceSpec { sequence: items })
    }
}

pub async fn save_run_as_test_case(
    store: &TursoStore,
    workspace: &WorkspaceRecord,
    trace_id: &str,
) -> Result<SaveTestCaseResult, String> {
    let Some(detail) = store.get_run_detail(trace_id).await? else {
        return Err(format!("Run `{trace_id}` not found"));
    };
    if detail.run.workspace_id != workspace.id {
        return Err(format!(
            "Run `{trace_id}` does not belong to workspace `{}`",
            workspace.id
        ));
    }
    if !matches!(
        detail.run.status,
        RunStatus::Completed | RunStatus::Failed | RunStatus::Rejected | RunStatus::Cancelled
    ) {
        return Err(format!(
            "Cannot export non-terminal run `{trace_id}` with status `{}`",
            detail.run.status.as_str()
        ));
    }

    let ws_dir = Path::new(&workspace.path);
    let wf_dir = ws_dir.join("workflows");
    std::fs::create_dir_all(&wf_dir).map_err(|e| e.to_string())?;

    let stem = resolve_workflow_md_stem(&wf_dir, &detail.run.workflow_name)
        .unwrap_or_else(|| detail.run.workflow_name.clone());
    let root_wf = collect_workspace_workflows(&wf_dir)
        .get(&detail.run.workflow_name)
        .cloned();
    let test_file_path = wf_dir.join(format!("{stem}.test.yaml"));

    let mut test_file = if test_file_path.exists() {
        let raw = std::fs::read_to_string(&test_file_path).map_err(|e| e.to_string())?;
        crate::config::yaml_util::from_yaml_str::<WorkflowTestFile>(&raw)
            .map_err(|e| format!("Failed to parse {}: {e}", test_file_path.display()))?
    } else {
        WorkflowTestFile {
            workflow: Some(detail.run.workflow_name.clone()),
            cases: Vec::new(),
        }
    };
    if test_file.workflow.is_none() {
        test_file.workflow = Some(detail.run.workflow_name.clone());
    }

    let short_id: String = detail.run.trace_id.chars().take(8).collect();
    let date_str = detail
        .run
        .started_at
        .get(0..10)
        .filter(|d| {
            d.len() == 10 && d.as_bytes()[4] == b'-' && d.as_bytes()[7] == b'-'
        })
        .map(str::to_string)
        .unwrap_or_else(|| Utc::now().format("%Y-%m-%d").to_string());
    let base_name = format!("from run {short_id} {date_str}");
    let existing_names: HashSet<String> = test_file.cases.iter().map(|c| c.name.clone()).collect();
    let mut case_name = base_name.clone();
    let mut suffix = 2usize;
    while existing_names.contains(&case_name) {
        case_name = format!("{base_name} ({suffix})");
        suffix += 1;
    }

    let descendants = store.list_descendant_runs(trace_id).await?;
    let mut tool_events: BTreeMap<String, Vec<MockOutcomeSpec>> = BTreeMap::new();
    let mut step_events: BTreeMap<String, Vec<MockOutcomeSpec>> = BTreeMap::new();
    let mut approvals: Vec<String> = Vec::new();

    // Walk root run and descendant child runs chronologically by step start time
    let mut timeline = Vec::new();
    for step in &detail.steps {
        timeline.push((step.started_at.clone(), 0usize, step.step_index, step.id, detail.run.workflow_name.clone(), true, step));
    }
    for (run_ord, (child_run, child_steps)) in descendants.iter().enumerate() {
        for step in child_steps {
            timeline.push((step.started_at.clone(), run_ord + 1, step.step_index, step.id, child_run.workflow_name.clone(), false, step));
        }
    }
    timeline.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.cmp(&b.3))
    });

    for (_ts, _run_ord, _s_idx, _id, wf_name, is_root, step) in timeline {
        if step.step_type == "tool" {
            let item_outputs = step
                .output_json
                .as_ref()
                .and_then(|v| v.as_array())
                .filter(|arr| arr.len() == step.tool_calls.len());
            if step.tool_calls.is_empty() {
                continue;
            }
            for (tc_idx, tc) in step.tool_calls.iter().enumerate() {
                if tc.require_approval && tc.status != "rejected" {
                    approvals.push(tc.tool_name.clone());
                }
                if tc.status == "rejected" {
                    continue;
                }
                let spec = if tc.status == "ok" {
                    if let Some(arr) = item_outputs {
                        MockOutcomeSpec::Output(MockOutputSpec {
                            output: arr[tc_idx].clone(),
                        })
                    } else if step.tool_calls.len() == 1 {
                        outcome_from_step_or_text(step.output_json.as_ref(), &step.output_text)
                    } else {
                        outcome_from_step_or_text(None, &tc.output_summary)
                    }
                } else {
                    let msg = if step.tool_calls.len() == 1 {
                        step.error
                            .clone()
                            .unwrap_or_else(|| tc.output_summary.clone())
                    } else {
                        tc.output_summary.clone()
                    };
                    MockOutcomeSpec::Error(MockErrorSpec { error: msg })
                };
                tool_events
                    .entry(tc.tool_name.clone())
                    .or_default()
                    .push(spec);
            }
        } else if step.step_type == "llm" {
            for tc in &step.tool_calls {
                if tc.tool_name.starts_with("wf.") || tc.tool_name.starts_with("wf__") {
                    continue;
                }
                if tc.status == "rejected" {
                    continue;
                }
                let spec = if tc.status == "ok" {
                    outcome_from_step_or_text(None, &tc.output_summary)
                } else {
                    MockOutcomeSpec::Error(MockErrorSpec {
                        error: tc.output_summary.clone(),
                    })
                };
                tool_events
                    .entry(tc.tool_name.clone())
                    .or_default()
                    .push(spec);
            }
            let step_key = if is_root {
                step.step_id.clone()
            } else {
                format!("{wf_name}/{}", step.step_id)
            };
            if step.status == RunStatus::Completed {
                step_events.entry(step_key).or_default().push(
                    outcome_from_step_or_text(step.output_json.as_ref(), &step.output_text),
                );
            } else if step.status == RunStatus::Failed {
                step_events
                    .entry(step_key)
                    .or_default()
                    .push(MockOutcomeSpec::Error(MockErrorSpec {
                        error: step
                            .error
                            .clone()
                            .unwrap_or_else(|| "LLM step failed".to_string()),
                    }));
            }
        } else if step.step_type == "input" {
            let step_key = if is_root {
                step.step_id.clone()
            } else {
                format!("{wf_name}/{}", step.step_id)
            };
            if step.status == RunStatus::Completed {
                step_events.entry(step_key).or_default().push(
                    outcome_from_step_or_text(step.output_json.as_ref(), &step.output_text),
                );
            } else if step.status == RunStatus::Failed {
                step_events
                    .entry(step_key)
                    .or_default()
                    .push(MockOutcomeSpec::Error(MockErrorSpec {
                        error: step
                            .error
                            .clone()
                            .unwrap_or_else(|| "Input step failed".to_string()),
                    }));
            }
        }
    }

    let mut mocks = WorkflowTestMocks::default();
    for (tool, specs) in tool_events {
        mocks.tools.insert(tool, collapse_mock_sequence(specs));
    }
    for (step_key, specs) in step_events {
        mocks.steps.insert(step_key, collapse_mock_sequence(specs));
    }

    let path: Vec<String> = detail.steps.iter().map(|s| s.step_id.clone()).collect();
    let mut branches = BTreeMap::new();
    for step in &detail.steps {
        if let Some(bd) = &step.branch_decision {
            branches.insert(step.step_id.clone(), bd.matched_case.clone());
        }
    }
    let output_schema_valid = if root_wf
        .as_ref()
        .is_some_and(|wf| wf.output_schema.is_some())
        && detail.run.status == RunStatus::Completed
    {
        Some(true)
    } else {
        None
    };

    let case = WorkflowTestCase {
        name: case_name.clone(),
        description: Some(format!("Generated from run {}", detail.run.trace_id)),
        conversation: None,
        input: detail.run.input_json.clone(),
        allow_real: Vec::new(),
        allow_real_llm: false,
        checkpoints: Vec::new(),
        fixtures: crate::testing::TestFixtures::default(),
        mocks,
        expect: WorkflowTestExpectation {
            status: Some(detail.run.status.as_str().to_string()),
            path: Some(path),
            branches: (!branches.is_empty()).then_some(branches),
            approvals: Some(approvals),
            output_schema_valid,
            conversation_appended: None,
            assertions: Vec::new(),
        },
    };
    test_file.cases.push(case);

    let serialized = crate::config::yaml_util::to_yaml_string(&test_file)?;
    std::fs::write(&test_file_path, serialized).map_err(|e| e.to_string())?;

    Ok(SaveTestCaseResult {
        file: format!("workflows/{stem}.test.yaml"),
        case_name,
        workflow_name: detail.run.workflow_name,
    })
}
