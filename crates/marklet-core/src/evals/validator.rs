use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use regex::Regex;

use crate::config::connections::load_connections_yaml;
use crate::config::models::{
    load_default_model_for_workspace, load_models_for_workspace, ModelConfig, ModelKind,
};
use crate::config::workflow::{DiagnosticSeverity, ParsedWorkflow, StepType};
use crate::engine::runner::{apply_input_defaults, validate_run_input};
use crate::store::starter::default_marklet_home;
use crate::testing::load_unique_workspace_workflows;

use super::types::{
    DiscoveredEvalFile, EvalExpectation, EvalFileDiagnostic, EvalSuiteFile, EvalValidationContext,
};

pub fn eval_file_stem(file_name: &str) -> Option<&str> {
    file_name.strip_suffix(".eval.yaml")
}

pub fn discover_workspace_eval_files(ws_dir: &Path) -> Vec<DiscoveredEvalFile> {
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
                .is_some_and(|name| eval_file_stem(name).is_some())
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
        let stem = eval_file_stem(&file_name).unwrap_or(&file_name).to_string();
        let parsed = match std::fs::read_to_string(&path) {
            Ok(raw) => serde_yaml::from_str::<EvalSuiteFile>(&raw).map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        let target_workflow = match &parsed {
            Ok(suite) => suite
                .workflow
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&stem)
                .to_string(),
            Err(_) => stem.clone(),
        };
        out.push(DiscoveredEvalFile {
            file_name,
            path,
            stem,
            target_workflow,
            parsed,
        });
    }
    out
}

fn push_err(
    diags: &mut Vec<EvalFileDiagnostic>,
    file_name: &str,
    code: &str,
    message: impl Into<String>,
) {
    diags.push(EvalFileDiagnostic {
        file_name: file_name.to_string(),
        severity: DiagnosticSeverity::Error,
        code: code.to_string(),
        message: message.into(),
    });
}

fn validate_case_expectation(
    diags: &mut Vec<EvalFileDiagnostic>,
    file_name: &str,
    case_id: &str,
    expect: &EvalExpectation,
    ctx: &EvalValidationContext<'_>,
) {
    if let Some(status) = expect.status.as_deref() {
        let norm = status.trim();
        if !matches!(norm, "completed" | "failed" | "rejected" | "cancelled") {
            push_err(
                diags,
                file_name,
                "EVAL_INVALID_EXPECT",
                format!(
                    "Case `{case_id}` in `{file_name}` has invalid expect.status `{status}` (expected completed|failed|rejected|cancelled)"
                ),
            );
        }
    }

    for (idx, cit) in expect.citations_include.iter().enumerate() {
        if cit.connection.trim().is_empty() {
            push_err(
                diags,
                file_name,
                "EVAL_INVALID_EXPECT",
                format!(
                    "Case `{case_id}` citations_include[{idx}] in `{file_name}` requires non-empty `connection`"
                ),
            );
        } else if !ctx.connection_names.contains(cit.connection.trim()) {
            push_err(
                diags,
                file_name,
                "EVAL_INVALID_EXPECT",
                format!(
                    "Case `{case_id}` citations_include[{idx}] references unknown connection `{}`",
                    cit.connection
                ),
            );
        }
    }

    if let Some(sql) = &expect.sql_result {
        if sql.connection.trim().is_empty() {
            push_err(
                diags,
                file_name,
                "EVAL_INVALID_EXPECT",
                format!("Case `{case_id}` sql_result requires non-empty `connection`"),
            );
        } else if !ctx.sql_connection_names.contains(sql.connection.trim()) {
            push_err(
                diags,
                file_name,
                "EVAL_INVALID_EXPECT",
                format!(
                    "Case `{case_id}` sql_result references unknown SQL connection `{}`",
                    sql.connection
                ),
            );
        }
        if sql.contains_row.is_empty() {
            push_err(
                diags,
                file_name,
                "EVAL_INVALID_EXPECT",
                format!("Case `{case_id}` sql_result.contains_row must specify at least one column"),
            );
        }
    }

    if let Some(om) = &expect.output_matches {
        if om.field.as_deref().is_some_and(|f| f.trim().is_empty()) {
            push_err(
                diags,
                file_name,
                "EVAL_INVALID_EXPECT",
                format!("Case `{case_id}` output_matches.field cannot be empty"),
            );
        }
        if om.regex.is_empty() || Regex::new(&om.regex).is_err() {
            push_err(
                diags,
                file_name,
                "EVAL_INVALID_EXPECT",
                format!(
                    "Case `{case_id}` output_matches.regex `{}` is empty or invalid regex",
                    om.regex
                ),
            );
        }
    }

    if let Some(oe) = &expect.output_equals
        && oe.field.as_deref().is_some_and(|f| f.trim().is_empty())
    {
        push_err(
            diags,
            file_name,
            "EVAL_INVALID_EXPECT",
            format!("Case `{case_id}` output_equals.field cannot be empty"),
        );
    }

    if let Some(se) = &expect.side_effect_args {
        for (idx, item) in se.as_slice().iter().enumerate() {
            if item.tool.trim().is_empty() {
                push_err(
                    diags,
                    file_name,
                    "EVAL_INVALID_EXPECT",
                    format!("Case `{case_id}` side_effect_args[{idx}].tool cannot be empty"),
                );
            }
        }
    }

    if let Some(judge) = &expect.judge {
        if judge.rubric.trim().is_empty() {
            push_err(
                diags,
                file_name,
                "EVAL_INVALID_EXPECT",
                format!("Case `{case_id}` expect.judge.rubric cannot be empty"),
            );
        }
        if !judge.pass_score.is_finite() || !(0.0..=1.0).contains(&judge.pass_score) {
            push_err(
                diags,
                file_name,
                "EVAL_INVALID_EXPECT",
                format!(
                    "Case `{case_id}` expect.judge.pass_score {} must be between 0.0 and 1.0",
                    judge.pass_score
                ),
            );
        }
    }
}

pub fn validate_eval_file_with_context(
    discovered: &DiscoveredEvalFile,
    ctx: &EvalValidationContext<'_>,
) -> Vec<EvalFileDiagnostic> {
    let mut diags = Vec::new();
    let suite = match &discovered.parsed {
        Ok(s) => s,
        Err(err) => {
            push_err(
                &mut diags,
                &discovered.file_name,
                "EVAL_PARSE_ERROR",
                format!("Failed to parse `{}`: {err}", discovered.file_name),
            );
            return diags;
        }
    };

    let target_wf = discovered.target_workflow.as_str();
    let wf_contract = ctx.workflow_contracts.get(target_wf);
    if !ctx.available_workflows.contains(target_wf) {
        push_err(
            &mut diags,
            &discovered.file_name,
            "EVAL_UNKNOWN_WORKFLOW",
            format!(
                "Eval file `{}` references unknown workflow `{target_wf}`",
                discovered.file_name
            ),
        );
    }

    if !(1..=8).contains(&suite.concurrency) {
        push_err(
            &mut diags,
            &discovered.file_name,
            "EVAL_INVALID_EXPECT",
            format!(
                "Eval file `{}` concurrency {} must be between 1 and 8",
                discovered.file_name, suite.concurrency
            ),
        );
    }

    let explicit_judge = suite
        .judge_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let any_judge_case = suite.cases.iter().any(|c| c.expect.judge.is_some());
    if let Some(jm) = explicit_judge {
        match ctx.models.get(jm) {
            None => {
                push_err(
                    &mut diags,
                    &discovered.file_name,
                    "EVAL_UNKNOWN_JUDGE_MODEL",
                    format!(
                        "Eval file `{}` references unknown judge_model `{jm}`",
                        discovered.file_name
                    ),
                );
            }
            Some(cfg) if cfg.kind != ModelKind::Chat => {
                push_err(
                    &mut diags,
                    &discovered.file_name,
                    "EVAL_UNKNOWN_JUDGE_MODEL",
                    format!(
                        "Eval file `{}` judge_model `{jm}` must have `kind: chat` (got `embedding`)",
                        discovered.file_name
                    ),
                );
            }
            Some(_) => {}
        }
    } else if any_judge_case {
        let fallback_ok = ctx
            .default_model
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some_and(|dm| ctx.models.get(dm).is_some_and(|m| m.kind == ModelKind::Chat));
        if !fallback_ok {
            push_err(
                &mut diags,
                &discovered.file_name,
                "EVAL_UNKNOWN_JUDGE_MODEL",
                format!(
                    "Eval file `{}` uses `expect.judge` without a valid chat `judge_model` or chat workspace default model",
                    discovered.file_name
                ),
            );
        }
    }

    let mut seen_ids = HashSet::new();
    for case in &suite.cases {
        let cid = case.id.trim();
        if cid.is_empty() {
            push_err(
                &mut diags,
                &discovered.file_name,
                "EVAL_INVALID_EXPECT",
                format!("Eval file `{}` has a case with an empty `id`", discovered.file_name),
            );
        } else if !seen_ids.insert(cid.to_string()) {
            push_err(
                &mut diags,
                &discovered.file_name,
                "EVAL_DUPLICATE_CASE_ID",
                format!(
                    "Eval file `{}` contains duplicate case id `{cid}`",
                    discovered.file_name
                ),
            );
        }

        validate_case_expectation(&mut diags, &discovered.file_name, cid, &case.expect, ctx);

        if let Some(wf) = wf_contract {
            let eff_input = apply_input_defaults(wf, &case.input);
            if let Err(err) = validate_run_input(wf, &eff_input) {
                push_err(
                    &mut diags,
                    &discovered.file_name,
                    "EVAL_INPUT_SCHEMA_MISMATCH",
                    format!("Case `{cid}` input does not match workflow `{}` schema: {err}", wf.name),
                );
            }
            for (step_key, val) in &case.inputs {
                let raw_step_id = step_key.rsplit('/').next().unwrap_or(step_key);
                if let Some(step_def) = wf.steps.iter().find(|s| s.id == raw_step_id)
                    && step_def.step_type == StepType::Input
                    && let Some(form_schema) = &step_def.form_schema
                    && let Ok(validator) = crate::config::schema_cache::cached_validator(form_schema)
                {
                    let errs: Vec<String> = validator
                        .iter_errors(val)
                        .map(|e| format!("{} ({})", e, e.instance_path()))
                        .collect();
                    if !errs.is_empty() {
                        push_err(
                            &mut diags,
                            &discovered.file_name,
                            "EVAL_INPUT_SCHEMA_MISMATCH",
                            format!(
                                "Case `{cid}` inputs.`{step_key}` violates form_schema: {}",
                                errs.join("; ")
                            ),
                        );
                    }
                }
            }
        }
    }

    diags
}

pub(crate) fn build_workspace_workflow_lookup(
    ws_dir: &Path,
) -> (HashSet<String>, HashMap<String, ParsedWorkflow>) {
    let wf_dir = ws_dir.join("workflows");
    let entries = load_unique_workspace_workflows(&wf_dir);
    let mut avail = HashSet::new();
    let mut contracts = HashMap::new();
    for entry in entries {
        avail.insert(entry.canonical_name.clone());
        avail.insert(entry.stem.clone());
        contracts.insert(entry.canonical_name, entry.parsed.clone());
        contracts.entry(entry.stem).or_insert(entry.parsed);
    }
    (avail, contracts)
}

pub fn validate_workspace_eval_files(
    ws_dir: &Path,
    marklet_home: Option<&Path>,
    models_override: Option<(&BTreeMap<String, ModelConfig>, Option<&str>)>,
) -> Result<(Vec<DiscoveredEvalFile>, Vec<EvalFileDiagnostic>), String> {
    let files = discover_workspace_eval_files(ws_dir);
    let (avail_wfs, wf_contracts) = build_workspace_workflow_lookup(ws_dir);

    let (owned_models, owned_default);
    let (models, default_model) = match models_override {
        Some((m, d)) => (m, d),
        None => {
            let home = marklet_home
                .map(Path::to_path_buf)
                .unwrap_or_else(default_marklet_home);
            owned_models = load_models_for_workspace(&home, Some(ws_dir))
                .map_err(|e| e.to_string())?;
            owned_default = load_default_model_for_workspace(&home, Some(ws_dir))
                .map_err(|e| e.to_string())?;
            (&owned_models, owned_default.as_deref())
        }
    };

    let conns = load_connections_yaml(ws_dir).unwrap_or_default();
    let conn_names: HashSet<String> = conns.connections.iter().map(|c| c.name.clone()).collect();
    let sql_conn_names: HashSet<String> = conns
        .connections
        .iter()
        .filter(|c| c.kind == crate::config::connections::ConnectionKind::Sql)
        .map(|c| c.name.clone())
        .collect();

    let ctx = EvalValidationContext {
        available_workflows: &avail_wfs,
        workflow_contracts: &wf_contracts,
        models,
        default_model,
        connection_names: &conn_names,
        sql_connection_names: &sql_conn_names,
    };

    let mut diags = Vec::new();
    for f in &files {
        diags.extend(validate_eval_file_with_context(f, &ctx));
    }
    Ok((files, diags))
}
