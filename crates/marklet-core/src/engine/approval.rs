use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{broadcast, oneshot};

use crate::store::turso::TursoStore;

use super::events::{ApprovalRequestRecord, ApprovalStatus, HumanInputRequestRecord, RunEvent};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApprovalDecision {
    pub approved: bool,
    pub reason: Option<String>,
    pub decided_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_args: Option<Value>,
}

#[derive(Debug, Clone)]
pub enum DecideError {
    NotFound(String),
    Conflict(String),
    Validation(String),
    Internal(String),
}

impl std::fmt::Display for DecideError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecideError::NotFound(m)
            | DecideError::Conflict(m)
            | DecideError::Validation(m)
            | DecideError::Internal(m) => f.write_str(m),
        }
    }
}

pub fn validate_value_against_schema(
    label: &str,
    schema: &Value,
    instance: &Value,
) -> Result<(), String> {
    if !instance.is_object() {
        return Err(format!("{label} must be a JSON object"));
    }
    let validator = crate::config::schema_cache::cached_validator(schema)
        .map_err(|e| format!("invalid JSON schema for {label}: {e}"))?;
    let errors: Vec<String> = validator
        .iter_errors(instance)
        .map(|e| format!("{} ({})", e, e.instance_path()))
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!("{label} failed schema validation: {}", errors.join("; ")))
    }
}

struct PendingApproval {
    sender: oneshot::Sender<ApprovalDecision>,
    parameters_schema: Option<Value>,
}

#[derive(Debug, Clone)]
pub enum HumanInputOutcome {
    Submitted(Value),
    TimedOut,
    Cancelled,
}

struct PendingHumanInput {
    record: HumanInputRequestRecord,
    sender: oneshot::Sender<HumanInputOutcome>,
}

pub struct HumanInputBroker {
    pending: Mutex<HashMap<String, PendingHumanInput>>,
    events_tx: broadcast::Sender<RunEvent>,
}

impl HumanInputBroker {
    pub fn new(events_tx: broadcast::Sender<RunEvent>) -> Self {
        Self {
            pending: Mutex::new(HashMap::new()),
            events_tx,
        }
    }

    pub fn list_pending(&self) -> Vec<HumanInputRequestRecord> {
        let guard = self.pending.lock().expect("human input mutex");
        let mut list: Vec<HumanInputRequestRecord> =
            guard.values().map(|p| p.record.clone()).collect();
        list.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        list
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn request_input(
        &self,
        trace_id: &str,
        session_id: &str,
        workspace_id: &str,
        workflow_name: &str,
        step_id: &str,
        form_schema: Value,
        prompt: Option<String>,
        timeout_ms: u64,
    ) -> HumanInputOutcome {
        let now = Utc::now();
        let expires = now + ChronoDuration::milliseconds(timeout_ms as i64);
        let request_id = format!("inp_{}", uuid::Uuid::new_v4().simple());
        let record = HumanInputRequestRecord {
            request_id: request_id.clone(),
            trace_id: trace_id.to_string(),
            session_id: session_id.to_string(),
            workspace_id: workspace_id.to_string(),
            workflow_name: workflow_name.to_string(),
            step_id: step_id.to_string(),
            form_schema: form_schema.clone(),
            prompt: prompt.clone(),
            expires_at: expires.to_rfc3339(),
            created_at: now.to_rfc3339(),
        };
        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self.pending.lock().expect("human input mutex");
            guard.insert(
                request_id.clone(),
                PendingHumanInput {
                    record,
                    sender: tx,
                },
            );
        }
        let _ = self.events_tx.send(RunEvent::HumanInputRequested {
            request_id: request_id.clone(),
            trace_id: trace_id.to_string(),
            session_id: session_id.to_string(),
            workspace_id: workspace_id.to_string(),
            workflow_name: workflow_name.to_string(),
            step_id: step_id.to_string(),
            form_schema,
            prompt,
            expires_at: expires.to_rfc3339(),
        });

        match tokio::time::timeout(Duration::from_millis(timeout_ms.max(50)), rx).await {
            Ok(Ok(outcome)) => outcome,
            _ => {
                {
                    let mut guard = self.pending.lock().expect("human input mutex");
                    guard.remove(&request_id);
                }
                let _ = self.events_tx.send(RunEvent::HumanInputResolved {
                    request_id,
                    trace_id: trace_id.to_string(),
                    status: "expired".to_string(),
                });
                HumanInputOutcome::TimedOut
            }
        }
    }

    pub fn submit(
        &self,
        request_id: &str,
        values: Value,
    ) -> Result<HumanInputRequestRecord, DecideError> {
        let schema = {
            let guard = self.pending.lock().expect("human input mutex");
            let Some(entry) = guard.get(request_id) else {
                return Err(DecideError::NotFound(format!(
                    "human input `{request_id}` not found or already resolved"
                )));
            };
            entry.record.form_schema.clone()
        };

        validate_value_against_schema("values", &schema, &values)
            .map_err(DecideError::Validation)?;

        let entry = {
            let mut guard = self.pending.lock().expect("human input mutex");
            guard.remove(request_id).ok_or_else(|| {
                DecideError::NotFound(format!(
                    "human input `{request_id}` not found or already resolved"
                ))
            })?
        };

        let trace_id = entry.record.trace_id.clone();
        let record = entry.record;
        let _ = entry.sender.send(HumanInputOutcome::Submitted(values));
        let _ = self.events_tx.send(RunEvent::HumanInputResolved {
            request_id: request_id.to_string(),
            trace_id,
            status: "submitted".to_string(),
        });
        Ok(record)
    }

    pub fn cancel_for_trace(&self, trace_id: &str) {
        let matching: Vec<(String, PendingHumanInput)> = {
            let mut guard = self.pending.lock().expect("human input mutex");
            let keys: Vec<String> = guard
                .iter()
                .filter(|(_, v)| v.record.trace_id == trace_id)
                .map(|(k, _)| k.clone())
                .collect();
            keys.into_iter()
                .filter_map(|k| guard.remove(&k).map(|v| (k, v)))
                .collect()
        };
        for (request_id, entry) in matching {
            let _ = entry.sender.send(HumanInputOutcome::Cancelled);
            let _ = self.events_tx.send(RunEvent::HumanInputResolved {
                request_id,
                trace_id: trace_id.to_string(),
                status: "cancelled".to_string(),
            });
        }
    }
}

pub struct ApprovalBroker {
    pending: Mutex<HashMap<String, PendingApproval>>,
    events_tx: broadcast::Sender<RunEvent>,
    store: Arc<TursoStore>,
    pub human_inputs: HumanInputBroker,
}

impl ApprovalBroker {
    pub fn new(events_tx: broadcast::Sender<RunEvent>, store: Arc<TursoStore>) -> Self {
        Self {
            pending: Mutex::new(HashMap::new()),
            events_tx: events_tx.clone(),
            store,
            human_inputs: HumanInputBroker::new(events_tx),
        }
    }

    #[allow(clippy::too_many_arguments)]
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
        self.request_approval_with_schema(
            trace_id,
            session_id,
            workspace_id,
            workflow_name,
            step_id,
            tool_name,
            arguments,
            None,
            timeout_ms,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn request_approval_with_schema(
        &self,
        trace_id: &str,
        session_id: &str,
        workspace_id: &str,
        workflow_name: &str,
        step_id: &str,
        tool_name: &str,
        arguments: Value,
        parameters_schema: Option<Value>,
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
            edited_args: None,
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
            guard.insert(
                approval_id.clone(),
                PendingApproval {
                    sender: tx,
                    parameters_schema,
                },
            );
        }

        let _ = self.events_tx.send(RunEvent::ApprovalRequested {
            approval: record.clone(),
        });

        match tokio::time::timeout(Duration::from_millis(timeout_ms.max(100)), rx).await {
            Ok(Ok(decision)) => decision,
            _ => {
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
                        None,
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
                    edited_args: None,
                }
            }
        }
    }

    pub async fn decide(
        &self,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<ApprovalRequestRecord, String> {
        self.decide_checked(approval_id, decision)
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn decide_checked(
        &self,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<ApprovalRequestRecord, DecideError> {
        let existing = self
            .store
            .get_approval(approval_id)
            .await
            .map_err(DecideError::Internal)?
            .ok_or_else(|| DecideError::NotFound(format!("approval `{approval_id}` not found")))?;

        if existing.status != ApprovalStatus::Pending {
            return Err(DecideError::Conflict(format!(
                "approval `{approval_id}` already decided ({})",
                existing.status.as_str()
            )));
        }

        // Validate edited_args BEFORE removing pending sender so a 422 keeps the gate alive!
        let schema_opt = {
            let guard = self.pending.lock().expect("approval mutex");
            guard
                .get(approval_id)
                .and_then(|entry| entry.parameters_schema.clone())
        };
        if decision.approved {
            if let Some(ref edited) = decision.edited_args {
                if let Some(ref schema) = schema_opt {
                    validate_value_against_schema("edited_args", schema, edited)
                        .map_err(DecideError::Validation)?;
                } else if !edited.is_object() {
                    return Err(DecideError::Validation(
                        "edited_args must be a JSON object".to_string(),
                    ));
                }
            }
        }

        let new_status = if decision.approved {
            ApprovalStatus::Approved
        } else {
            ApprovalStatus::Rejected
        };
        let decided_at = Utc::now().to_rfc3339();
        let stored_edited_args = if decision.approved {
            decision.edited_args.clone()
        } else {
            None
        };

        let entry = {
            let mut guard = self.pending.lock().expect("approval mutex");
            guard.remove(approval_id)
        };

        self.store
            .resolve_approval_row(
                approval_id,
                new_status,
                decision.reason.as_deref(),
                Some(&decision.decided_by),
                &decided_at,
                stored_edited_args.as_ref(),
            )
            .await
            .map_err(DecideError::Internal)?;

        let mut updated = existing;
        updated.status = new_status;
        updated.edited_args = stored_edited_args;
        updated.reason = decision.reason.clone();
        updated.decided_by = Some(decision.decided_by.clone());
        updated.decided_at = Some(decided_at);

        if let Some(pending) = entry {
            let _ = pending.sender.send(decision);
        }

        let _ = self.events_tx.send(RunEvent::ApprovalResolved {
            approval: updated.clone(),
        });
        Ok(updated)
    }

    pub async fn cancel_for_trace(&self, trace_id: &str) {
        self.human_inputs.cancel_for_trace(trace_id);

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
            let entry = {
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
                    None,
                )
                .await;
            row.status = ApprovalStatus::Expired;
            row.reason = Some(reason.clone());
            row.decided_by = Some("system:cancelled".to_string());
            row.decided_at = Some(decided_at.clone());
            if let Some(pending) = entry {
                let _ = pending.sender.send(ApprovalDecision {
                    approved: false,
                    reason: Some(reason.clone()),
                    decided_by: "system:cancelled".to_string(),
                    edited_args: None,
                });
            }
            let _ = self
                .events_tx
                .send(RunEvent::ApprovalResolved { approval: row });
        }
    }
}
