use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde_json::Value;

use crate::engine::events::RunStatus;
use crate::store::turso::{TursoStore, WorkspaceRecord};
use crate::testing::{resolve_workflow_md_stem, TestConversationTurn};

use super::types::{
    EvalCase, EvalCitationExpect, EvalConversationConfig, EvalExpectation, EvalSuiteFile,
    SaveEvalCaseResult,
};

pub async fn save_run_as_eval_case(
    store: &TursoStore,
    workspace: &WorkspaceRecord,
    target_workflow: &str,
    trace_id: &str,
    explicit_case_id: Option<&str>,
) -> Result<SaveEvalCaseResult, String> {
    let Some(detail) = store.get_run_detail(trace_id).await? else {
        return Err(format!("Run `{trace_id}` not found"));
    };
    if detail.run.workspace_id != workspace.id {
        return Err(format!(
            "Run `{trace_id}` does not belong to workspace `{}`",
            workspace.id
        ));
    }

    let ws_dir = Path::new(&workspace.path);
    let wf_dir = ws_dir.join("workflows");
    std::fs::create_dir_all(&wf_dir).map_err(|e| e.to_string())?;

    let req_clean = target_workflow.trim();
    let run_wf_stem = resolve_workflow_md_stem(&wf_dir, &detail.run.workflow_name)
        .unwrap_or_else(|| detail.run.workflow_name.clone());
    let req_stem = resolve_workflow_md_stem(&wf_dir, req_clean).unwrap_or_else(|| req_clean.to_string());
    if !req_clean.is_empty()
        && req_clean != detail.run.workflow_name
        && req_stem != run_wf_stem
    {
        return Err(format!(
            "Run `{trace_id}` belongs to workflow `{}`, not `{req_clean}`",
            detail.run.workflow_name
        ));
    }

    let stem = run_wf_stem;
    let eval_path = wf_dir.join(format!("{stem}.eval.yaml"));
    let mut suite = if eval_path.exists() {
        let raw = std::fs::read_to_string(&eval_path).map_err(|e| e.to_string())?;
        crate::config::yaml_util::from_yaml_str::<EvalSuiteFile>(&raw)
            .map_err(|e| format!("Failed to parse {}: {e}", eval_path.display()))?
    } else {
        EvalSuiteFile {
            workflow: Some(detail.run.workflow_name.clone()),
            description: None,
            judge_model: None,
            model: None,
            concurrency: 1,
            max_tokens: None,
            defaults: Default::default(),
            cases: Vec::new(),
        }
    };
    if suite.workflow.is_none() {
        suite.workflow = Some(detail.run.workflow_name.clone());
    }

    let existing_ids: HashSet<String> = suite.cases.iter().map(|c| c.id.clone()).collect();
    let case_id = match explicit_case_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => {
            if existing_ids.contains(id) {
                return Err(format!("EVAL_DUPLICATE_CASE_ID: case `{id}` already exists"));
            }
            id.to_string()
        }
        None => {
            let short_id: String = detail.run.trace_id.chars().take(10).collect();
            let base = format!("case-{short_id}");
            let mut cand = base.clone();
            let mut n = 2usize;
            while existing_ids.contains(&cand) {
                cand = format!("{base}-{n}");
                n += 1;
            }
            cand
        }
    };

    let mut inputs: BTreeMap<String, Value> = BTreeMap::new();
    let mut citations_include: Vec<EvalCitationExpect> = Vec::new();
    let mut seen_cits: HashSet<(String, Option<String>, Option<String>)> = HashSet::new();

    for step in &detail.steps {
        if step.step_type == "input" && step.status == RunStatus::Completed {
            let val = step
                .output_json
                .clone()
                .or_else(|| serde_json::from_str::<Value>(&step.output_text).ok());
            if let Some(v) = val {
                inputs.insert(step.step_id.clone(), v);
            }
        }
        for cit in &step.citations {
            if !cit.valid {
                continue;
            }
            let Some(conn) = cit.source.connection.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let key = (
                conn.to_string(),
                cit.source.path.clone(),
                cit.source.doc_id.clone(),
            );
            if seen_cits.insert(key.clone()) {
                citations_include.push(EvalCitationExpect {
                    connection: key.0,
                    path: key.1,
                    doc_id: key.2,
                });
            }
        }
    }

    let conversation = if let Some(conv_key) = &detail.run.conversation_key {
        let owner = detail
            .run
            .conversation_owner
            .as_deref()
            .unwrap_or(&detail.run.workflow_name);
        let turns = store
            .load_conversation_turns(&detail.run.workspace_id, owner, conv_key, u64::MAX, usize::MAX)
            .await?;
        let seed_turns: Vec<TestConversationTurn> = turns
            .into_iter()
            .take_while(|t| t.run_id != detail.run.trace_id)
            .map(|t| TestConversationTurn {
                run_id: Some(t.run_id),
                actor: Some(t.actor_id),
                input: Some(t.input_json),
                output: Some(t.output_json),
                at: Some(t.created_at),
            })
            .collect();
        Some(EvalConversationConfig {
            key: Some(conv_key.clone()),
            turns: seed_turns,
        })
    } else {
        None
    };

    let case = EvalCase {
        id: case_id.clone(),
        input: detail.run.input_json.clone(),
        actor: Some(detail.run.actor.clone()),
        conversation,
        inputs,
        expect: EvalExpectation {
            status: Some("completed".to_string()),
            citations_include,
            ..Default::default()
        },
    };
    suite.cases.push(case.clone());

    let yaml = crate::config::yaml_util::to_yaml_string(&suite)?;
    std::fs::write(&eval_path, yaml).map_err(|e| e.to_string())?;

    Ok(SaveEvalCaseResult {
        file: format!("workflows/{stem}.eval.yaml"),
        case_id,
        workflow_name: detail.run.workflow_name,
        case,
    })
}
