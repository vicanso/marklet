use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Weak};

use marklet_core::config::workflow::{
    is_builtin_workflow_name, resolve_builtin_workflow, DiagnosticSeverity, ParsedWorkflow,
};
use marklet_core::engine::events::{RunRecord, RunStatus};
use marklet_core::supervisor::{
    resolve_workspace_workflow_from_dir, HostWorkspaceSnapshot, LeasePolicy, SupervisorError,
    SupervisorHost, WorkflowPrepareMode,
};

use crate::DaemonState;

/// Adapter bridging `RunSupervisor` to `DaemonState`'s cached workspace runtimes, hot-reload,
/// and scheduler state.
pub(crate) struct DaemonSupervisorHost {
    state: Weak<DaemonState>,
    lease_policy: LeasePolicy,
}

impl DaemonSupervisorHost {
    pub(crate) fn new(state: Weak<DaemonState>, lease_policy: LeasePolicy) -> Self {
        Self {
            state,
            lease_policy,
        }
    }

    fn upgrade(&self) -> Result<Arc<DaemonState>, SupervisorError> {
        self.state.upgrade().ok_or_else(|| {
            SupervisorError::Internal("daemon shutting down".to_string())
        })
    }
}

impl SupervisorHost for DaemonSupervisorHost {
    fn lease_policy(&self) -> &LeasePolicy {
        &self.lease_policy
    }

    fn load_workspace_snapshot<'a>(
        &'a self,
        workspace_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<HostWorkspaceSnapshot, SupervisorError>> + Send + 'a>>
    {
        Box::pin(async move {
            let state = self.upgrade()?;
            let rt = state
                .ensure_runtime(workspace_id)
                .await
                .map_err(SupervisorError::NotFound)?;
            Ok(HostWorkspaceSnapshot {
                workspace: rt.workspace.clone(),
                workspace_config: rt.workspace_config.clone(),
                actors_file: rt.actors_file.clone(),
                models: rt.models.clone(),
                default_model: rt.default_model.clone(),
                registry: rt.registry.clone(),
                resolver: rt.resolver.clone(),
                redactor: rt.redactor.clone(),
            })
        })
    }

    fn prepare_workflow<'a>(
        &'a self,
        workspace_id: &'a str,
        workflow_name: &'a str,
        mode: WorkflowPrepareMode,
    ) -> Pin<Box<dyn Future<Output = Result<ParsedWorkflow, SupervisorError>> + Send + 'a>> {
        Box::pin(async move {
            if is_builtin_workflow_name(workflow_name) {
                return resolve_builtin_workflow(workflow_name).ok_or_else(|| {
                    SupervisorError::NotFound(format!(
                        "Built-in workflow `{workflow_name}` not found"
                    ))
                });
            }
            let state = self.upgrade()?;
            let rt = state
                .ensure_runtime(workspace_id)
                .await
                .map_err(SupervisorError::NotFound)?;
            match mode {
                WorkflowPrepareMode::Live => {
                    let mut detail = state
                        .get_workflow_detail(workspace_id, workflow_name)
                        .await
                        .map_err(SupervisorError::NotFound)?;
                    if let Some(ref parsed_wf) = detail.parsed
                        && state
                            .reconnect_offline_mcp_for_workflow(workspace_id, &rt, parsed_wf)
                            .await
                    {
                        detail = state
                            .get_workflow_detail(workspace_id, workflow_name)
                            .await
                            .map_err(SupervisorError::NotFound)?;
                    }
                    let Some(workflow) = detail.parsed else {
                        let msgs = detail
                            .diagnostics
                            .into_iter()
                            .map(|d| d.message)
                            .collect::<Vec<_>>()
                            .join("; ");
                        return Err(SupervisorError::BadRequest(format!(
                            "Workflow `{workflow_name}` has parse errors: {msgs}"
                        )));
                    };
                    let errors: Vec<_> = detail
                        .diagnostics
                        .iter()
                        .filter(|d| d.severity == DiagnosticSeverity::Error)
                        .collect();
                    if !errors.is_empty() {
                        let msgs = errors
                            .iter()
                            .map(|d| d.message.as_str())
                            .collect::<Vec<_>>()
                            .join("; ");
                        return Err(SupervisorError::BadRequest(format!(
                            "Workflow `{}` failed validation: {msgs}",
                            workflow.name
                        )));
                    }
                    Ok(workflow)
                }
                WorkflowPrepareMode::Recovery => resolve_workspace_workflow_from_dir(
                    Path::new(&rt.workspace.path),
                    workflow_name,
                ),
            }
        })
    }

    fn on_candidate_promoted<'a>(
        &'a self,
        workspace_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            if let Some(state) = self.state.upgrade() {
                let _ = state.reload_after_evolution(workspace_id).await;
            }
        })
    }

    fn on_run_finished<'a>(
        &'a self,
        run: &'a RunRecord,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let Some(state) = self.state.upgrade() else {
                return;
            };
            if run.origin.kind == "manual" && run.status == RunStatus::Completed {
                let key = (
                    run.workspace_id.clone(),
                    format!("wf:{}", run.workflow_name),
                );
                if state
                    .store
                    .list_schedule_rule_states(Some(&run.workspace_id))
                    .await
                    .map(|m| {
                        !m.keys().any(|(w, wf, _)| {
                            w == &run.workspace_id && wf == &run.workflow_name
                        })
                    })
                    .unwrap_or(false)
                {
                    state.scheduler_last_fire.write().await.remove(&key);
                    state.scheduler_last_skip.write().await.remove(&key);
                }
            }
        })
    }
}
