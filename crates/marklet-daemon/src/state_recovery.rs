use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use marklet_core::config::workflow::{is_builtin_workflow_name, resolve_builtin_workflow};
use marklet_core::engine::events::{
    ApprovalRequestRecord, ApprovalStatus, HumanInputRequestRecord, RunDetail, RunRecord,
    RunStatus,
};
use marklet_core::engine::recovery::compute_workflow_definition_hash;

use crate::DaemonState;

impl DaemonState {
    /// Periodically scans for expired-lease unfinished runs (e.g. crashed `cli-direct` or peer daemon).
    pub async fn start_lease_adoption_sweep(self: &Arc<Self>) {
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        {
            let mut guard = self._lease_adopt_stop.write().await;
            *guard = Some(stop_tx);
        }

        let state_weak = Arc::downgrade(self);
        let sweep_ms = self.lease_ttl_ms.clamp(100, 5_000);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_millis(sweep_ms));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            tick.tick().await;
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    _ = tick.tick() => {
                        let Some(state) = state_weak.upgrade() else {
                            break;
                        };
                        if state.is_shutting_down() {
                            break;
                        }
                        state.adopt_expired_runs().await;
                    }
                }
            }
        });
    }

    /// Delegates expired-lease adoption and recovery to `RunSupervisor`.
    pub async fn adopt_expired_runs(self: &Arc<Self>) {
        if self.is_shutting_down() {
            return;
        }
        let _ = self.supervisor.adopt_expired_runs().await;
    }

    async fn resolve_workspace_path(&self, workspace_id: &str) -> Option<String> {
        {
            let runtimes = self.runtimes.read().await;
            if let Some(rt) = runtimes.get(workspace_id) {
                return Some(rt.workspace.path.clone());
            }
        }
        self.store
            .get_workspace(workspace_id)
            .await
            .ok()
            .flatten()
            .map(|w| w.path)
    }

    async fn definition_changed_with_cache(
        &self,
        trace_id: &str,
        workspace_id: &str,
        workflow_name: &str,
        current_hashes: &mut HashMap<(String, String), Option<String>>,
        stored_hashes: &mut HashMap<String, Option<String>>,
    ) -> bool {
        if resolve_builtin_workflow(workflow_name).is_some() {
            return false;
        }
        let stored = if let Some(val) = stored_hashes.get(trace_id) {
            val.clone()
        } else {
            let val = self
                .store
                .get_run_definition_hash(trace_id)
                .await
                .ok()
                .flatten();
            stored_hashes.insert(trace_id.to_string(), val.clone());
            val
        };
        let Some(stored_hash) = stored else {
            return false;
        };

        let key = (workspace_id.to_string(), workflow_name.to_string());
        let current = if let Some(val) = current_hashes.get(&key) {
            val.clone()
        } else {
            let val = if let Some(ws_path) = self.resolve_workspace_path(workspace_id).await {
                Some(compute_workflow_definition_hash(
                    Path::new(&ws_path),
                    workflow_name,
                ))
            } else {
                None
            };
            current_hashes.insert(key, val.clone());
            val
        };
        current.is_some_and(|cur| cur != stored_hash)
    }

    /// Hydrates `definition_changed` on a `RunDetail` and its embedded pending approvals and human inputs.
    pub async fn hydrate_run_detail_definition_changed(&self, detail: &mut RunDetail) {
        let mut current_hashes = HashMap::new();
        let mut stored_hashes = HashMap::new();

        if matches!(
            detail.run.status,
            RunStatus::Queued
                | RunStatus::Running
                | RunStatus::WaitingApproval
                | RunStatus::WaitingInput
        ) {
            detail.definition_changed = self
                .definition_changed_with_cache(
                    &detail.run.trace_id,
                    &detail.run.workspace_id,
                    &detail.run.workflow_name,
                    &mut current_hashes,
                    &mut stored_hashes,
                )
                .await;
        } else {
            detail.definition_changed = false;
        }

        for apr in &mut detail.approvals {
            if apr.status == ApprovalStatus::Pending {
                apr.definition_changed = self
                    .definition_changed_with_cache(
                        &apr.trace_id,
                        &apr.workspace_id,
                        &apr.workflow_name,
                        &mut current_hashes,
                        &mut stored_hashes,
                    )
                    .await;
            }
        }

        for inp in &mut detail.pending_human_inputs {
            inp.definition_changed = self
                .definition_changed_with_cache(
                    &inp.trace_id,
                    &inp.workspace_id,
                    &inp.workflow_name,
                    &mut current_hashes,
                    &mut stored_hashes,
                )
                .await;
        }
    }

    async fn collect_workspace_titles_and_names(
        &self,
        ws_ids: &std::collections::HashSet<String>,
    ) -> (HashMap<String, String>, HashMap<(String, String), String>) {
        let mut ws_names: HashMap<String, String> = HashMap::new();
        let mut wf_titles: HashMap<(String, String), String> = HashMap::new();
        let mut ws_paths: HashMap<String, std::path::PathBuf> = HashMap::new();

        if let Ok(workspaces) = self.store.list_workspaces().await {
            for ws in workspaces {
                if ws_ids.contains(&ws.id) {
                    ws_names.insert(ws.id.clone(), ws.name.clone());
                    ws_paths.insert(ws.id, Path::new(&ws.path).join("workflows"));
                }
            }
        }
        {
            let runtimes = self.runtimes.read().await;
            for (id, rt) in runtimes.iter() {
                if ws_ids.contains(id) {
                    ws_names
                        .entry(id.clone())
                        .or_insert_with(|| rt.workspace.name.clone());
                    ws_paths
                        .entry(id.clone())
                        .or_insert_with(|| Path::new(&rt.workspace.path).join("workflows"));
                }
            }
        }

        for (ws_id, wf_dir) in ws_paths {
            let cached = self.get_cached_workspace_workflows(&wf_dir).await;
            for parsed in &cached.workflows {
                if let Some(title) = parsed
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    wf_titles.insert((ws_id.clone(), parsed.name.clone()), title.to_string());
                }
            }
        }
        (ws_names, wf_titles)
    }

    /// Hydrates `definition_changed`, `workspace_name`, and `workflow_title` on pending approvals.
    pub async fn hydrate_approvals_definition_changed(
        &self,
        approvals: &mut [ApprovalRequestRecord],
    ) {
        if approvals.is_empty() {
            return;
        }
        let ws_ids: std::collections::HashSet<String> =
            approvals.iter().map(|a| a.workspace_id.clone()).collect();
        let (ws_names, wf_titles) = self.collect_workspace_titles_and_names(&ws_ids).await;
        let mut current_hashes = HashMap::new();
        let mut stored_hashes = HashMap::new();
        for apr in approvals {
            if apr.workspace_name.is_none() {
                apr.workspace_name = ws_names.get(&apr.workspace_id).cloned();
            }
            if apr.workflow_title.is_none() {
                apr.workflow_title = wf_titles
                    .get(&(apr.workspace_id.clone(), apr.workflow_name.clone()))
                    .cloned();
            }
            if apr.status == ApprovalStatus::Pending {
                apr.definition_changed = self
                    .definition_changed_with_cache(
                        &apr.trace_id,
                        &apr.workspace_id,
                        &apr.workflow_name,
                        &mut current_hashes,
                        &mut stored_hashes,
                    )
                    .await;
            }
        }
    }

    /// Hydrates `definition_changed`, `workspace_name`, and `workflow_title` on pending human inputs.
    pub async fn hydrate_human_inputs_definition_changed(
        &self,
        inputs: &mut [HumanInputRequestRecord],
    ) {
        if inputs.is_empty() {
            return;
        }
        let ws_ids: std::collections::HashSet<String> =
            inputs.iter().map(|i| i.workspace_id.clone()).collect();
        let (ws_names, wf_titles) = self.collect_workspace_titles_and_names(&ws_ids).await;
        let mut current_hashes = HashMap::new();
        let mut stored_hashes = HashMap::new();
        let mut run_cache: HashMap<String, Option<RunRecord>> = HashMap::new();
        for inp in inputs {
            if inp.workspace_name.is_none() {
                inp.workspace_name = ws_names.get(&inp.workspace_id).cloned();
            }
            if inp.workflow_title.is_none() {
                inp.workflow_title = wf_titles
                    .get(&(inp.workspace_id.clone(), inp.workflow_name.clone()))
                    .cloned();
            }
            if is_builtin_workflow_name(&inp.workflow_name)
                && (inp.candidate_id.is_none() || inp.target_workflow.is_none())
            {
                let run_opt = if let Some(cached) = run_cache.get(&inp.trace_id) {
                    cached.clone()
                } else {
                    let loaded = self.store.get_run_record(&inp.trace_id).await.ok().flatten();
                    run_cache.insert(inp.trace_id.clone(), loaded.clone());
                    loaded
                };
                if let Some(run_rec) = run_opt {
                    if inp.candidate_id.is_none() {
                        inp.candidate_id = run_rec
                            .input_json
                            .get("candidate_id")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                    }
                    if inp.target_workflow.is_none() {
                        inp.target_workflow = run_rec
                            .input_json
                            .get("target_workflow")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                    }
                }
            }
            inp.definition_changed = self
                .definition_changed_with_cache(
                    &inp.trace_id,
                    &inp.workspace_id,
                    &inp.workflow_name,
                    &mut current_hashes,
                    &mut stored_hashes,
                )
                .await;
        }
    }
}
