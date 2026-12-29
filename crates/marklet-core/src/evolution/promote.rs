use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use chrono::Utc;

use crate::config::models::{
    load_default_model_for_workspace, load_models_for_workspace, ModelConfig,
};
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::workflow::StepType;
use crate::store::turso::{TursoStore, WorkspaceRecord};

use super::candidate::{
    apply_candidate_changes, build_candidate_diffs, candidate_dir_path,
    collect_workspace_mutable_files, compute_file_hashes, compute_files_fingerprint,
    load_stored_candidate_checked, remove_candidate_dir, remove_file_under_root,
    stage_candidate_internal, validate_published_workflow_edits, write_file_under_root,
};
use super::escalation::{detect_escalations_between_tools, parse_tools_from_file_map_strict};
use super::types::{
    CandidateDetail, CandidateFileDiff, CandidateStatus, FileChangeKind, RevertMode,
    RevisionDetail, RevisionKind, RevisionSummary, VerifyCandidateOptions,
    DEFAULT_MAX_REVISIONS_PER_WORKSPACE,
};
use super::verify::{resolve_trial_input_for_workflow, verify_candidate};

fn apply_diffs_atomically_to_workspace(
    ws_dir: &Path,
    diffs: &[CandidateFileDiff],
    live_files: &BTreeMap<String, String>,
) -> Result<(), String> {
    let mut applied_writes: Vec<String> = Vec::new();
    let mut applied_deletes: Vec<String> = Vec::new();

    for diff in diffs {
        let res = match diff.kind {
            FileChangeKind::Added | FileChangeKind::Modified => {
                let content = diff.after.as_deref().ok_or_else(|| {
                    format!("missing `after` content for `{}`", diff.path)
                })?;
                write_file_under_root(ws_dir, &diff.path, content).map(|_| {
                    applied_writes.push(diff.path.clone());
                })
            }
            FileChangeKind::Deleted => remove_file_under_root(ws_dir, &diff.path).map(|_| {
                applied_deletes.push(diff.path.clone());
            }),
        };
        if let Err(err) = res {
            // Best-effort rollback of workspace files written or deleted so far.
            for path in applied_writes.iter().rev() {
                if let Some(prev) = live_files.get(path) {
                    let _ = write_file_under_root(ws_dir, path, prev);
                } else {
                    let _ = remove_file_under_root(ws_dir, path);
                }
            }
            for path in applied_deletes.iter().rev() {
                if let Some(prev) = live_files.get(path) {
                    let _ = write_file_under_root(ws_dir, path, prev);
                }
            }
            return Err(format!("failed to write candidate changes to workspace: {err}"));
        }
    }

    Ok(())
}

fn rollback_diffs_on_workspace(
    ws_dir: &Path,
    diffs: &[CandidateFileDiff],
    live_files: &BTreeMap<String, String>,
) {
    for diff in diffs.iter().rev() {
        match diff.kind {
            FileChangeKind::Added => {
                let _ = remove_file_under_root(ws_dir, &diff.path);
            }
            FileChangeKind::Modified | FileChangeKind::Deleted => {
                if let Some(prev) = live_files.get(&diff.path) {
                    let _ = write_file_under_root(ws_dir, &diff.path, prev);
                }
            }
        }
    }
}

pub async fn promote_candidate(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace: &WorkspaceRecord,
    candidate_id: &str,
    summary_override: Option<&str>,
) -> Result<RevisionDetail, String> {
    let _guard = store.lock_evolution().await;

    let stored = load_stored_candidate_checked(store, &workspace.id, candidate_id).await?;
    if stored.status == CandidateStatus::Promoted {
        return Err(format!("candidate `{candidate_id}` was already promoted"));
    }
    if stored.status == CandidateStatus::Discarded {
        return Err(format!("candidate `{candidate_id}` has been discarded"));
    }

    let report = stored.verification.clone().ok_or_else(|| {
        format!("candidate `{candidate_id}` has not been verified; run verify_candidate first")
    })?;
    if stored.status != CandidateStatus::Verified || !report.passed {
        return Err(format!(
            "candidate `{candidate_id}` failed verification and cannot be promoted"
        ));
    }

    let ws_dir = Path::new(&workspace.path);
    let cand_dir = candidate_dir_path(marklet_home, &workspace.id, candidate_id)?;
    if !cand_dir.is_dir() {
        return Err(format!(
            "candidate directory `{}` does not exist",
            cand_dir.display()
        ));
    }

    let cand_files = collect_workspace_mutable_files(&cand_dir)?;
    let current_fp = compute_files_fingerprint(&cand_files);
    if current_fp != report.content_fingerprint {
        return Err(format!(
            "verification_stale: candidate `{candidate_id}` files changed after verification (expected `{}`, got `{current_fp}`)",
            report.content_fingerprint
        ));
    }

    let base_tools = parse_tools_from_file_map_strict(&stored.base_files)?;
    let cand_tools = parse_tools_from_file_map_strict(&cand_files)?;
    let escalation = detect_escalations_between_tools(&base_tools, &cand_tools);
    if !escalation.items.is_empty()
        && stored.approved_escalation_fingerprint.as_deref() != Some(escalation.fingerprint.as_str())
    {
        return Err("escalation_approval_required: unapproved tool privilege escalation".to_string());
    }

    let final_diffs = build_candidate_diffs(Some(&cand_dir), &stored.base_files, &cand_files);
    if final_diffs.is_empty() {
        return Err(format!(
            "no_effective_changes: candidate `{candidate_id}` has no file changes against live workspace"
        ));
    }
    let mut writes = BTreeMap::new();
    let mut deletes = Vec::new();
    for d in &final_diffs {
        match (&d.kind, &d.after) {
            (FileChangeKind::Added | FileChangeKind::Modified, Some(after)) => {
                writes.insert(d.path.clone(), after.clone());
            }
            (FileChangeKind::Deleted, _) => {
                deletes.push(d.path.clone());
            }
            _ => {}
        }
    }
    validate_published_workflow_edits(&stored.base_files, &writes, &deletes)?;

    // Check optimistic concurrency against live workspace mutable files.
    let live_files = collect_workspace_mutable_files(ws_dir)?;
    let live_hashes = compute_file_hashes(&live_files);
    if live_hashes != stored.base_hashes {
        let mut changed: Vec<String> = Vec::new();
        for (path, hash) in &stored.base_hashes {
            if live_hashes.get(path) != Some(hash) {
                changed.push(path.clone());
            }
        }
        for path in live_hashes.keys() {
            if !stored.base_hashes.contains_key(path) {
                changed.push(path.clone());
            }
        }
        changed.sort();
        changed.dedup();
        return Err(format!(
            "base_hash_conflict: live workspace files were modified after candidate `{candidate_id}` was staged: {}",
            changed.join(", ")
        ));
    }

    // Auto-baseline if no prior revision exists or live workspace drifted from the latest revision.
    let latest_rev = store.get_latest_revision(&workspace.id).await?;
    let baseline_revision = match latest_rev {
        None => {
            let baseline_ts = Utc::now().to_rfc3339();
            Some(RevisionDetail {
                revision: RevisionSummary {
                    revision_id: format!("rev_{}", uuid::Uuid::new_v4().simple()),
                    workspace_id: workspace.id.clone(),
                    target_workflow: None,
                    kind: RevisionKind::Baseline,
                    summary: "Automatic baseline snapshot before first candidate promotion"
                        .to_string(),
                    source_trace_id: None,
                    candidate_id: None,
                    reverted_from_revision_id: None,
                    changed_files: Vec::new(),
                    verification_passed: false,
                    created_at: baseline_ts,
                },
                diffs: Vec::new(),
                verification: None,
                files: live_files.clone(),
            })
        }
        Some(prev) if prev.files != live_files => {
            let baseline_ts = Utc::now().to_rfc3339();
            let drift_diffs = build_candidate_diffs(None, &prev.files, &live_files);
            let changed_files = drift_diffs.iter().map(|d| d.path.clone()).collect();
            Some(RevisionDetail {
                revision: RevisionSummary {
                    revision_id: format!("rev_{}", uuid::Uuid::new_v4().simple()),
                    workspace_id: workspace.id.clone(),
                    target_workflow: None,
                    kind: RevisionKind::Baseline,
                    summary: "Automatic baseline snapshot capturing manual workspace edits"
                        .to_string(),
                    source_trace_id: None,
                    candidate_id: None,
                    reverted_from_revision_id: None,
                    changed_files,
                    verification_passed: false,
                    created_at: baseline_ts,
                },
                diffs: drift_diffs,
                verification: None,
                files: live_files.clone(),
            })
        }
        Some(_) => None,
    };

    let now = Utc::now().to_rfc3339();
    let kind = if stored.revert_of_revision_id.is_some() {
        RevisionKind::Reverted
    } else {
        RevisionKind::Promoted
    };
    let summary = summary_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&stored.summary)
        .to_string();
    let target_workflow = if stored.target_workflow.trim().is_empty() {
        None
    } else {
        Some(stored.target_workflow.clone())
    };
    let changed_files: Vec<String> = final_diffs.iter().map(|d| d.path.clone()).collect();
    let promoted_revision = RevisionDetail {
        revision: RevisionSummary {
            revision_id: format!("rev_{}", uuid::Uuid::new_v4().simple()),
            workspace_id: workspace.id.clone(),
            target_workflow,
            kind,
            summary,
            source_trace_id: stored.source_trace_id.clone(),
            candidate_id: Some(candidate_id.to_string()),
            reverted_from_revision_id: stored.revert_of_revision_id.clone(),
            changed_files,
            verification_passed: report.passed,
            created_at: now.clone(),
        },
        diffs: final_diffs.clone(),
        verification: Some(report),
        files: cand_files,
    };

    // Execute disk writes + SQLite commit inside an un-cancellable spawned task so dropping the
    // outer future cannot leave workspace files promoted without the SQLite revision commit.
    let ws_dir_owned = ws_dir.to_path_buf();
    let store_c = Arc::clone(store);
    let ws_id = workspace.id.clone();
    let cand_id = candidate_id.to_string();
    tokio::spawn(async move {
        apply_diffs_atomically_to_workspace(&ws_dir_owned, &final_diffs, &live_files)?;
        if let Err(err) = store_c
            .commit_candidate_promotion(
                &ws_id,
                &cand_id,
                baseline_revision.as_ref(),
                &promoted_revision,
                &final_diffs,
                &now,
            )
            .await
        {
            rollback_diffs_on_workspace(&ws_dir_owned, &final_diffs, &live_files);
            return Err(err);
        }
        let _ = remove_candidate_dir(&cand_dir);
        Ok(promoted_revision)
    })
    .await
    .map_err(|e| format!("promote_candidate worker panicked: {e}"))?
}

pub async fn create_manual_revision(
    store: &Arc<TursoStore>,
    workspace: &WorkspaceRecord,
    target_workflow: Option<&str>,
    summary: &str,
) -> Result<RevisionDetail, String> {
    let _guard = store.lock_evolution().await;
    let ws_dir = Path::new(&workspace.path);
    let live_files = collect_workspace_mutable_files(ws_dir)?;
    let prev = store.get_latest_revision(&workspace.id).await?;
    let diffs = match prev {
        Some(p) => build_candidate_diffs(None, &p.files, &live_files),
        None => Vec::new(),
    };
    let changed_files: Vec<String> = diffs.iter().map(|d| d.path.clone()).collect();
    let now = Utc::now().to_rfc3339();
    let clean_target = target_workflow
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let clean_summary = {
        let s = summary.trim();
        if s.is_empty() {
            "Manual workspace snapshot".to_string()
        } else {
            s.to_string()
        }
    };

    let detail = RevisionDetail {
        revision: RevisionSummary {
            revision_id: format!("rev_{}", uuid::Uuid::new_v4().simple()),
            workspace_id: workspace.id.clone(),
            target_workflow: clean_target,
            kind: RevisionKind::Manual,
            summary: clean_summary,
            source_trace_id: None,
            candidate_id: None,
            reverted_from_revision_id: None,
            changed_files,
            verification_passed: false,
            created_at: now,
        },
        diffs,
        verification: None,
        files: live_files,
    };

    store
        .insert_revision_and_prune(&detail, DEFAULT_MAX_REVISIONS_PER_WORKSPACE)
        .await?;
    Ok(detail)
}

pub async fn list_revisions(
    store: &Arc<TursoStore>,
    workspace_id: &str,
    workflow_filter: Option<&str>,
    limit: usize,
) -> Result<Vec<RevisionSummary>, String> {
    store
        .list_revision_summaries(workspace_id, workflow_filter, limit)
        .await
}

pub async fn get_revision(
    store: &Arc<TursoStore>,
    workspace_id: &str,
    revision_id: &str,
) -> Result<RevisionDetail, String> {
    store
        .get_revision_detail(workspace_id, revision_id)
        .await?
        .ok_or_else(|| {
            format!("revision `{revision_id}` not found in workspace `{workspace_id}`")
        })
}

async fn should_run_l3_for_undo_revert(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    cand_dir: &Path,
    workspace_id: &str,
    target_workflow: &str,
    models: &BTreeMap<String, ModelConfig>,
    default_model: Option<&str>,
) -> bool {
    if target_workflow.trim().is_empty() {
        return false;
    }
    let wf_dir = cand_dir.join("workflows");
    let entries = crate::testing::load_unique_workspace_workflows(&wf_dir);
    let Some(target_wf) = entries
        .into_iter()
        .find(|e| e.canonical_name == target_workflow || e.stem == target_workflow)
        .map(|e| e.parsed)
    else {
        return false;
    };

    if target_wf
        .steps
        .iter()
        .any(|s| s.step_type == StepType::Input)
    {
        return false;
    }

    let mut effective_models: HashSet<String> = load_models_for_workspace(marklet_home, Some(cand_dir))
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    effective_models.extend(models.keys().cloned());
    let eff_default = default_model
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            load_default_model_for_workspace(marklet_home, Some(cand_dir))
                .ok()
                .flatten()
        });

    for step in &target_wf.steps {
        if step.step_type == StepType::Llm {
            let model_opt = step
                .model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| target_wf.model.as_deref().map(str::trim).filter(|s| !s.is_empty()))
                .or(eff_default.as_deref());
            let Some(m) = model_opt else {
                return false;
            };
            if !effective_models.contains(m) {
                return false;
            }
        }
    }

    let Ok((resolved, has_input_source)) = resolve_trial_input_for_workflow(
        store,
        workspace_id,
        &target_wf,
        target_workflow,
        None,
        None,
    )
    .await
    else {
        return false;
    };

    if !has_input_source {
        return false;
    }

    if let Some(required) = target_wf
        .input_schema
        .as_ref()
        .and_then(|s| s.get("required"))
        .and_then(|v| v.as_array())
    {
        let obj = resolved.as_object();
        for req in required {
            if let Some(field) = req.as_str()
                && obj.and_then(|m| m.get(field)).is_none_or(serde_json::Value::is_null)
            {
                return false;
            }
        }
    }

    true
}

#[allow(clippy::too_many_arguments)]
pub async fn stage_revert_candidate(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace: &WorkspaceRecord,
    models: &BTreeMap<String, ModelConfig>,
    default_model: Option<&str>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
    revision_id: &str,
    mode: RevertMode,
) -> Result<CandidateDetail, String> {
    let rev = get_revision(store, &workspace.id, revision_id).await?;
    let effective_mode = if matches!(rev.revision.kind, RevisionKind::Baseline | RevisionKind::Manual) {
        RevertMode::RestoreSnapshot
    } else {
        mode
    };

    let ws_dir = Path::new(&workspace.path);
    let live_files = collect_workspace_mutable_files(ws_dir)?;

    let (files_to_write, files_to_delete, is_snapshot_revert, summary) = match effective_mode {
        RevertMode::UndoRevision => {
            if rev.diffs.is_empty() {
                return Err(format!(
                    "revision `{revision_id}` has no file diffs to undo; use restore_snapshot instead"
                ));
            }
            let mut writes = BTreeMap::new();
            let mut deletes = Vec::new();
            for diff in &rev.diffs {
                let matches_live = match (&diff.kind, &diff.after) {
                    (FileChangeKind::Added | FileChangeKind::Modified, Some(expected)) => {
                        live_files.get(&diff.path) == Some(expected)
                    }
                    (FileChangeKind::Deleted, None) => !live_files.contains_key(&diff.path),
                    _ => false,
                };
                if !matches_live {
                    return Err(format!(
                        "revert_conflict: `{}` has been modified since revision `{revision_id}`",
                        diff.path
                    ));
                }
                match &diff.before {
                    Some(prev) => {
                        writes.insert(diff.path.clone(), prev.clone());
                    }
                    None => {
                        deletes.push(diff.path.clone());
                    }
                }
            }
            let sum = format!("Undo revision {} ({})", rev.revision.revision_id, rev.revision.summary);
            (writes, deletes, false, sum)
        }
        RevertMode::RestoreSnapshot => {
            let mut writes = BTreeMap::new();
            for (path, content) in &rev.files {
                if live_files.get(path) != Some(content) {
                    writes.insert(path.clone(), content.clone());
                }
            }
            let mut deletes = Vec::new();
            for path in live_files.keys() {
                if !rev.files.contains_key(path) {
                    deletes.push(path.clone());
                }
            }
            let sum = format!(
                "Restore snapshot from revision {} ({})",
                rev.revision.revision_id, rev.revision.summary
            );
            (writes, deletes, true, sum)
        }
    };

    let target_wf = rev.revision.target_workflow.clone().unwrap_or_default();
    let cand = stage_candidate_internal(
        store,
        marklet_home,
        workspace,
        &target_wf,
        &summary,
        rev.revision.source_trace_id.as_deref(),
        Some(&rev.revision.revision_id),
        is_snapshot_revert,
    )
    .await?;

    if let Err(err) = apply_candidate_changes(
        store,
        marklet_home,
        &workspace.id,
        &cand.candidate_id,
        &files_to_write,
        &files_to_delete,
    )
    .await
    {
        let _ = super::candidate::discard_candidate(
            store,
            marklet_home,
            &workspace.id,
            &cand.candidate_id,
        )
        .await;
        return Err(err);
    }

    let cand_dir = candidate_dir_path(marklet_home, &workspace.id, &cand.candidate_id)?;
    let run_l3 = if !is_snapshot_revert {
        should_run_l3_for_undo_revert(
            store,
            marklet_home,
            &cand_dir,
            &workspace.id,
            &target_wf,
            models,
            default_model,
        )
        .await
    } else {
        false
    };

    let _report = verify_candidate(
        store,
        marklet_home,
        workspace,
        models,
        default_model,
        resolver,
        redactor,
        &cand.candidate_id,
        VerifyCandidateOptions {
            trial_input: None,
            seed_run_id: None,
            require_l3_trial: run_l3,
        },
    )
    .await?;

    super::candidate::get_candidate(store, marklet_home, &workspace.id, &cand.candidate_id).await
}
