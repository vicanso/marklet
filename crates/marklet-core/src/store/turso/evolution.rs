use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::evolution::{
    CandidateFileDiff, CandidateStatus, CandidateVerificationReport, RevisionDetail, RevisionKind,
    RevisionSummary, DEFAULT_MAX_REVISIONS_PER_WORKSPACE,
};
use crate::store::db::{params, Connection, Row, Value};

use super::rows::{query_all, query_optional, row_i64, row_opt_str, row_str};
use super::TursoStore;

const CANDIDATE_COLS: &str = "candidate_id, workspace_id, target_workflow, status, summary, source_trace_id, revert_of_revision_id, base_revision_id, base_files_json, base_hashes_json, approved_escalation_fingerprint, diffs_json, verification_json, is_snapshot_revert, created_at, updated_at";
const REVISION_SUMMARY_COLS: &str = "revision_id, workspace_id, target_workflow, kind, summary, source_trace_id, candidate_id, reverted_from_revision_id, changed_files_json, verification_passed, created_at";
const REVISION_DETAIL_COLS: &str = "revision_id, workspace_id, target_workflow, kind, summary, source_trace_id, candidate_id, reverted_from_revision_id, changed_files_json, verification_passed, created_at, diffs_json, verification_json, files_json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredCandidateRecord {
    pub candidate_id: String,
    pub workspace_id: String,
    pub target_workflow: String,
    pub status: CandidateStatus,
    pub summary: String,
    pub source_trace_id: Option<String>,
    pub revert_of_revision_id: Option<String>,
    pub base_revision_id: Option<String>,
    pub base_files: BTreeMap<String, String>,
    pub base_hashes: BTreeMap<String, String>,
    pub approved_escalation_fingerprint: Option<String>,
    pub diffs: Vec<CandidateFileDiff>,
    pub verification: Option<CandidateVerificationReport>,
    pub is_snapshot_revert: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredRevisionRecord {
    pub detail: RevisionDetail,
}

fn row_to_candidate(row: &Row) -> Result<StoredCandidateRecord, String> {
    let base_files_str = row_str(row, 8)?;
    let base_hashes_str = row_str(row, 9)?;
    let diffs_str = row_str(row, 11)?;
    let verification_str = row_opt_str(row, 12)?;
    Ok(StoredCandidateRecord {
        candidate_id: row_str(row, 0)?,
        workspace_id: row_str(row, 1)?,
        target_workflow: row_str(row, 2)?,
        status: CandidateStatus::from_str(&row_str(row, 3)?),
        summary: row_str(row, 4)?,
        source_trace_id: row_opt_str(row, 5)?,
        revert_of_revision_id: row_opt_str(row, 6)?,
        base_revision_id: row_opt_str(row, 7)?,
        base_files: serde_json::from_str(&base_files_str).map_err(|e| e.to_string())?,
        base_hashes: serde_json::from_str(&base_hashes_str).map_err(|e| e.to_string())?,
        approved_escalation_fingerprint: row_opt_str(row, 10)?,
        diffs: serde_json::from_str(&diffs_str).map_err(|e| e.to_string())?,
        verification: verification_str
            .map(|s| serde_json::from_str(&s))
            .transpose()
            .map_err(|e| e.to_string())?,
        is_snapshot_revert: row_i64(row, 13)? != 0,
        created_at: row_str(row, 14)?,
        updated_at: row_str(row, 15)?,
    })
}

fn row_to_revision_summary(row: &Row) -> Result<RevisionSummary, String> {
    let changed_str = row_str(row, 8)?;
    Ok(RevisionSummary {
        revision_id: row_str(row, 0)?,
        workspace_id: row_str(row, 1)?,
        target_workflow: row_opt_str(row, 2)?,
        kind: RevisionKind::from_str(&row_str(row, 3)?),
        summary: row_str(row, 4)?,
        source_trace_id: row_opt_str(row, 5)?,
        candidate_id: row_opt_str(row, 6)?,
        reverted_from_revision_id: row_opt_str(row, 7)?,
        changed_files: serde_json::from_str(&changed_str).map_err(|e| e.to_string())?,
        verification_passed: row_i64(row, 9)? != 0,
        created_at: row_str(row, 10)?,
    })
}

fn row_to_revision_detail(row: &Row) -> Result<RevisionDetail, String> {
    let summary = row_to_revision_summary(row)?;
    let diffs_str = row_str(row, 11)?;
    let verification_str = row_opt_str(row, 12)?;
    let files_str = row_str(row, 13)?;
    Ok(RevisionDetail {
        revision: summary,
        diffs: serde_json::from_str(&diffs_str).map_err(|e| e.to_string())?,
        verification: verification_str
            .map(|s| serde_json::from_str(&s))
            .transpose()
            .map_err(|e| e.to_string())?,
        files: serde_json::from_str(&files_str).map_err(|e| e.to_string())?,
    })
}

async fn insert_revision_with_conn(conn: &Connection, detail: &RevisionDetail) -> Result<(), String> {
    let r = &detail.revision;
    let changed_json = serde_json::to_string(&r.changed_files).map_err(|e| e.to_string())?;
    let diffs_json = serde_json::to_string(&detail.diffs).map_err(|e| e.to_string())?;
    let verification_json = detail
        .verification
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|e| e.to_string())?;
    let files_json = serde_json::to_string(&detail.files).map_err(|e| e.to_string())?;

    conn.execute(
        "INSERT INTO workspace_revisions (
            revision_id, workspace_id, target_workflow, kind, summary, source_trace_id,
            candidate_id, reverted_from_revision_id, changed_files_json, diffs_json,
            verification_json, verification_passed, files_json, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        vec![
            Value::from(r.revision_id.as_str()),
            Value::from(r.workspace_id.as_str()),
            Value::from(r.target_workflow.as_deref()),
            Value::from(r.kind.as_str()),
            Value::from(r.summary.as_str()),
            Value::from(r.source_trace_id.as_deref()),
            Value::from(r.candidate_id.as_deref()),
            Value::from(r.reverted_from_revision_id.as_deref()),
            Value::from(changed_json),
            Value::from(diffs_json),
            Value::from(verification_json),
            Value::from(if r.verification_passed { 1i64 } else { 0i64 }),
            Value::from(files_json),
            Value::from(r.created_at.as_str()),
        ],
    )
    .await
    .map_err(|e| e.to_string())?;
    Ok(())
}

async fn prune_revisions_with_conn(
    conn: &Connection,
    workspace_id: &str,
    max_keep: usize,
) -> Result<(), String> {
    let keep = max_keep.max(1);
    let ids = query_all(
        conn,
        "SELECT revision_id FROM workspace_revisions WHERE workspace_id = ?1 ORDER BY created_at DESC, rowid DESC",
        params![workspace_id],
        |row| row_str(row, 0),
    )
    .await?;
    for old_id in ids.into_iter().skip(keep) {
        conn.execute(
            "DELETE FROM workspace_revisions WHERE workspace_id = ?1 AND revision_id = ?2",
            params![workspace_id, old_id.as_str()],
        )
        .await
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

impl TursoStore {
    pub async fn lock_evolution(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.evolution_lock.lock().await
    }

    pub async fn insert_candidate(&self, rec: &StoredCandidateRecord) -> Result<(), String> {
        let base_files_json = serde_json::to_string(&rec.base_files).map_err(|e| e.to_string())?;
        let base_hashes_json = serde_json::to_string(&rec.base_hashes).map_err(|e| e.to_string())?;
        let diffs_json = serde_json::to_string(&rec.diffs).map_err(|e| e.to_string())?;
        let verification_json = rec
            .verification
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| e.to_string())?;

        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO workspace_candidates (
                candidate_id, workspace_id, target_workflow, status, summary, source_trace_id,
                revert_of_revision_id, base_revision_id, base_files_json, base_hashes_json,
                approved_escalation_fingerprint, diffs_json, verification_json,
                is_snapshot_revert, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            vec![
                Value::from(rec.candidate_id.as_str()),
                Value::from(rec.workspace_id.as_str()),
                Value::from(rec.target_workflow.as_str()),
                Value::from(rec.status.as_str()),
                Value::from(rec.summary.as_str()),
                Value::from(rec.source_trace_id.as_deref()),
                Value::from(rec.revert_of_revision_id.as_deref()),
                Value::from(rec.base_revision_id.as_deref()),
                Value::from(base_files_json),
                Value::from(base_hashes_json),
                Value::from(rec.approved_escalation_fingerprint.as_deref()),
                Value::from(diffs_json),
                Value::from(verification_json),
                Value::from(if rec.is_snapshot_revert { 1i64 } else { 0i64 }),
                Value::from(rec.created_at.as_str()),
                Value::from(rec.updated_at.as_str()),
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn get_stored_candidate(
        &self,
        workspace_id: &str,
        candidate_id: &str,
    ) -> Result<Option<StoredCandidateRecord>, String> {
        let conn = self.read_conn().await;
        let sql = format!(
            "SELECT {CANDIDATE_COLS} FROM workspace_candidates WHERE workspace_id = ?1 AND candidate_id = ?2"
        );
        query_optional(&conn, &sql, params![workspace_id, candidate_id], row_to_candidate).await
    }

    pub async fn update_candidate_state(
        &self,
        workspace_id: &str,
        candidate_id: &str,
        status: CandidateStatus,
        diffs: &[CandidateFileDiff],
        verification: Option<&CandidateVerificationReport>,
        approved_escalation_fingerprint: Option<&str>,
        updated_at: &str,
    ) -> Result<(), String> {
        let diffs_json = serde_json::to_string(diffs).map_err(|e| e.to_string())?;
        let verification_json = verification
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| e.to_string())?;
        let conn = self.conn.lock().await;
        let rows = conn
            .execute(
                "UPDATE workspace_candidates
                 SET status = ?3,
                     diffs_json = ?4,
                     verification_json = ?5,
                     approved_escalation_fingerprint = ?6,
                     updated_at = ?7
                 WHERE workspace_id = ?1 AND candidate_id = ?2",
                vec![
                    Value::from(workspace_id),
                    Value::from(candidate_id),
                    Value::from(status.as_str()),
                    Value::from(diffs_json),
                    Value::from(verification_json),
                    Value::from(approved_escalation_fingerprint),
                    Value::from(updated_at),
                ],
            )
            .await
            .map_err(|e| e.to_string())?;
        if rows == 0 {
            return Err(format!(
                "candidate `{candidate_id}` not found in workspace `{workspace_id}`"
            ));
        }
        Ok(())
    }

    pub async fn insert_revision_and_prune(
        &self,
        detail: &RevisionDetail,
        max_keep: usize,
    ) -> Result<(), String> {
        let conn = self.conn.lock().await;
        conn.execute("BEGIN", ()).await.map_err(|e| e.to_string())?;
        let res: Result<(), String> = async {
            insert_revision_with_conn(&conn, detail).await?;
            prune_revisions_with_conn(&conn, &detail.revision.workspace_id, max_keep).await?;
            Ok(())
        }
        .await;
        if let Err(err) = res {
            let _ = conn.execute("ROLLBACK", ()).await;
            return Err(err);
        }
        conn.execute("COMMIT", ()).await.map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn commit_candidate_promotion(
        &self,
        workspace_id: &str,
        candidate_id: &str,
        baseline_revision: Option<&RevisionDetail>,
        promoted_revision: &RevisionDetail,
        final_diffs: &[CandidateFileDiff],
        updated_at: &str,
    ) -> Result<(), String> {
        let diffs_json = serde_json::to_string(final_diffs).map_err(|e| e.to_string())?;
        let conn = self.conn.lock().await;
        conn.execute("BEGIN", ()).await.map_err(|e| e.to_string())?;
        let res: Result<(), String> = async {
            if let Some(base_rev) = baseline_revision {
                insert_revision_with_conn(&conn, base_rev).await?;
            }
            insert_revision_with_conn(&conn, promoted_revision).await?;
            prune_revisions_with_conn(&conn, workspace_id, DEFAULT_MAX_REVISIONS_PER_WORKSPACE)
                .await?;
            let rows = conn
                .execute(
                    "UPDATE workspace_candidates
                     SET status = ?3, diffs_json = ?4, updated_at = ?5
                     WHERE workspace_id = ?1 AND candidate_id = ?2 AND status = 'verified'",
                    vec![
                        Value::from(workspace_id),
                        Value::from(candidate_id),
                        Value::from(CandidateStatus::Promoted.as_str()),
                        Value::from(diffs_json),
                        Value::from(updated_at),
                    ],
                )
                .await
                .map_err(|e| e.to_string())?;
            if rows == 0 {
                return Err(format!(
                    "candidate `{candidate_id}` is no longer in verified state"
                ));
            }
            Ok(())
        }
        .await;
        if let Err(err) = res {
            let _ = conn.execute("ROLLBACK", ()).await;
            return Err(err);
        }
        conn.execute("COMMIT", ()).await.map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn get_latest_revision(
        &self,
        workspace_id: &str,
    ) -> Result<Option<RevisionDetail>, String> {
        let conn = self.read_conn().await;
        let sql = format!(
            "SELECT {REVISION_DETAIL_COLS} FROM workspace_revisions WHERE workspace_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1"
        );
        query_optional(&conn, &sql, params![workspace_id], row_to_revision_detail).await
    }

    pub async fn get_revision_detail(
        &self,
        workspace_id: &str,
        revision_id: &str,
    ) -> Result<Option<RevisionDetail>, String> {
        let conn = self.read_conn().await;
        let sql = format!(
            "SELECT {REVISION_DETAIL_COLS} FROM workspace_revisions WHERE workspace_id = ?1 AND revision_id = ?2"
        );
        query_optional(&conn, &sql, params![workspace_id, revision_id], row_to_revision_detail)
            .await
    }

    pub async fn list_revision_summaries(
        &self,
        workspace_id: &str,
        workflow_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RevisionSummary>, String> {
        let conn = self.read_conn().await;
        let eff_limit = if limit == 0 {
            DEFAULT_MAX_REVISIONS_PER_WORKSPACE
        } else {
            limit.min(500)
        } as i64;
        let wf_opt = workflow_filter
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(wf) = wf_opt {
            let sql = format!(
                "SELECT {REVISION_SUMMARY_COLS} FROM workspace_revisions WHERE workspace_id = ?1 AND target_workflow = ?2 ORDER BY created_at DESC, rowid DESC LIMIT ?3"
            );
            query_all(&conn, &sql, params![workspace_id, wf, eff_limit], row_to_revision_summary)
                .await
        } else {
            let sql = format!(
                "SELECT {REVISION_SUMMARY_COLS} FROM workspace_revisions WHERE workspace_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2"
            );
            query_all(&conn, &sql, params![workspace_id, eff_limit], row_to_revision_summary)
                .await
        }
    }
}
