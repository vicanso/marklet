use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{broadcast, oneshot};

use crate::store::turso::TursoStore;

use super::events::{ApprovalRequestRecord, ApprovalStatus, RunEvent};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalDecision {
    pub approved: bool,
    pub reason: Option<String>,
    pub decided_by: String,
}

pub struct ApprovalBroker {
    pending: Mutex<HashMap<String, oneshot::Sender<ApprovalDecision>>>,
    events_tx: broadcast::Sender<RunEvent>,
    store: Arc<TursoStore>,
}

impl ApprovalBroker {
    pub fn new(events_tx: broadcast::Sender<RunEvent>, store: Arc<TursoStore>) -> Self {
        Self {
            pending: Mutex::new(HashMap::new()),
            events_tx,
            store,
        }
    }

    pub async fn request_approval(
        &self,
        trace_id: &str,
        session_id: &str,
        workspace_id: &str,
        workflow_name: &str,
        step_id: &str,
        tool_name: &str,
        arguments: Value,
        timeout_ms: u64,
    ) -> ApprovalDecision {
        let now = Utc::now();
        let expires = now + ChronoDuration::milliseconds(timeout_ms as i64);
        let approval_id = format!("apr_{}", uuid::Uuid::new_v4().simple());

        let record = ApprovalRequestRecord {
            approval_id: approval_id.clone(),
            trace_id: trace_id.to_string(),
            session_id: session_id.to_string(),
            workspace_id: workspace_id.to_string(),
            workflow_name: workflow_name.to_string(),
            step_id: step_id.to_string(),
            tool_name: tool_name.to_string(),
            arguments,
            status: ApprovalStatus::Pending,
            reason: None,
            decided_by: None,
            created_at: now.to_rfc3339(),
            decided_at: None,
            expires_at: expires.to_rfc3339(),
        };

        let _ = self.store.insert_approval(&record).await;
        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self.pending.lock().expect("approval mutex");
            guard.insert(approval_id.clone(), tx);
        }

        let _ = self.events_tx.send(RunEvent::ApprovalRequested {
            approval: record.clone(),
        });

        match tokio::time::timeout(Duration::from_millis(timeout_ms.max(100)), rx).await {
            Ok(Ok(decision)) => decision,
            _ => {
                // Timed out or dropped
                {
                    let mut guard = self.pending.lock().expect("approval mutex");
                    guard.remove(&approval_id);
                }
                let decided_at = Utc::now().to_rfc3339();
                let reason = Some(format!("Approval timed out after {}ms", timeout_ms));
                let _ = self
                    .store
                    .resolve_approval_row(
                        &approval_id,
                        ApprovalStatus::Expired,
                        reason.as_deref(),
                        Some("system:timeout"),
                        &decided_at,
                    )
                    .await;
                let mut expired_record = record;
                expired_record.status = ApprovalStatus::Expired;
                expired_record.reason = reason.clone();
                expired_record.decided_by = Some("system:timeout".to_string());
                expired_record.decided_at = Some(decided_at);
                let _ = self.events_tx.send(RunEvent::ApprovalResolved {
                    approval: expired_record,
                });
                ApprovalDecision {
                    approved: false,
                    reason,
                    decided_by: "system:timeout".to_string(),
                }
            }
        }
    }

    pub async fn decide(
        &self,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<ApprovalRequestRecord, String> {
        let sender = {
            let mut guard = self.pending.lock().expect("approval mutex");
            guard.remove(approval_id)
        };

        let existing = self
            .store
            .get_approval(approval_id)
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("approval `{approval_id}` not found"))?;

        if existing.status != ApprovalStatus::Pending {
            return Err(format!(
                "approval `{approval_id}` already decided ({})",
                existing.status.as_str()
            ));
        }

        let new_status = if decision.approved {
            ApprovalStatus::Approved
        } else {
            ApprovalStatus::Rejected
        };
        let decided_at = Utc::now().to_rfc3339();

        self.store
            .resolve_approval_row(
                approval_id,
                new_status,
                decision.reason.as_deref(),
                Some(&decision.decided_by),
                &decided_at,
            )
            .await
            .map_err(|e| e.to_string())?;

        let mut updated = existing;
        updated.status = new_status;
        updated.reason = decision.reason.clone();
        updated.decided_by = Some(decision.decided_by.clone());
        updated.decided_at = Some(decided_at);

        if let Some(tx) = sender {
            let _ = tx.send(decision);
        }

        let _ = self.events_tx.send(RunEvent::ApprovalResolved {
            approval: updated.clone(),
        });
        Ok(updated)
    }

    pub async fn cancel_for_trace(&self, trace_id: &str) {
        let Ok(pending_rows) = self.store.list_pending_approvals().await else {
            return;
        };
        let matching: Vec<ApprovalRequestRecord> = pending_rows
            .into_iter()
            .filter(|row| row.trace_id == trace_id)
            .collect();
        if matching.is_empty() {
            return;
        }
        let decided_at = Utc::now().to_rfc3339();
        let reason = "Run cancelled".to_string();
        for mut row in matching {
            let sender = {
                let mut guard = self.pending.lock().expect("approval mutex");
                guard.remove(&row.approval_id)
            };
            let _ = self
                .store
                .resolve_approval_row(
                    &row.approval_id,
                    ApprovalStatus::Expired,
                    Some(&reason),
                    Some("system:cancelled"),
                    &decided_at,
                )
                .await;
            row.status = ApprovalStatus::Expired;
            row.reason = Some(reason.clone());
            row.decided_by = Some("system:cancelled".to_string());
            row.decided_at = Some(decided_at.clone());
            if let Some(tx) = sender {
                let _ = tx.send(ApprovalDecision {
                    approved: false,
                    reason: Some(reason.clone()),
                    decided_by: "system:cancelled".to_string(),
                });
            }
            let _ = self
                .events_tx
                .send(RunEvent::ApprovalResolved { approval: row });
        }
    }
}
