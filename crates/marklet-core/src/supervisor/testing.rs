use std::collections::BTreeMap;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use chrono::Utc;

use crate::config::actors::load_actors_yaml;
use crate::config::models::ModelConfig;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::load_tools_for_workspace;
use crate::config::workspace::load_workspace_config;
use crate::llm::{LiveLlmAdapter, LlmProviderFactory, ScriptedLlmAdapter, ScriptedTurn};
use crate::registry::ToolRegistry;
use crate::store::turso::{TursoStore, WorkspaceRecord};

use super::host::{HostWorkspaceSnapshot, LeasePolicy, SnapshotSupervisorHost};
use super::{RunSupervisor, SupervisorConfig};

impl RunSupervisor {
    /// Creates an unleased `RunSupervisor` backed by a fixed `HostWorkspaceSnapshot` and live LLM adapter.
    pub fn for_test_snapshot(
        snapshot: HostWorkspaceSnapshot,
        store: Arc<TursoStore>,
    ) -> Arc<Self> {
        let cfg = SupervisorConfig::new(snapshot.resolver.marklet_home().to_path_buf());
        Self::for_test_snapshot_with(
            cfg,
            snapshot,
            store,
            Arc::new(LiveLlmAdapter),
            LeasePolicy::Unleased,
        )
    }

    /// Creates a test `RunSupervisor` with explicit config, LLM factory, and lease policy.
    pub fn for_test_snapshot_with(
        cfg: SupervisorConfig,
        snapshot: HostWorkspaceSnapshot,
        store: Arc<TursoStore>,
        llm_factory: Arc<dyn LlmProviderFactory>,
        lease_policy: LeasePolicy,
    ) -> Arc<Self> {
        let host = Arc::new(SnapshotSupervisorHost::new(snapshot, lease_policy));
        Self::new(cfg, store, host, llm_factory)
    }
}

/// Self-contained temporary workspace, `TursoStore`, `ToolRegistry`, and `RunSupervisor` for tests.
pub struct TestWorkspace {
    _tempdir: TempDirGuard,
    pub home_dir: PathBuf,
    pub ws_dir: PathBuf,
    pub workspace: WorkspaceRecord,
    pub store: Arc<TursoStore>,
    pub registry: Arc<ToolRegistry>,
    pub resolver: Arc<SecretResolver>,
    pub redactor: Arc<SecretRedactor>,
    pub models: BTreeMap<String, ModelConfig>,
    pub default_model: Option<String>,
    pub supervisor: Arc<RunSupervisor>,
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Builder for configuring workflows, files, models, scripted LLM turns, and lease policy in tests.
pub struct TestWorkspaceBuilder {
    workspace_id: String,
    workspace_name: String,
    files: Vec<(String, String)>,
    models: BTreeMap<String, ModelConfig>,
    default_model: Option<String>,
    llm_factory: Option<Arc<dyn LlmProviderFactory>>,
    lease_policy: LeasePolicy,
    strict_validation: bool,
    approval_timeout_ms: u64,
}

impl Default for TestWorkspaceBuilder {
    fn default() -> Self {
        Self {
            workspace_id: "ws_test".to_string(),
            workspace_name: "Test Workspace".to_string(),
            files: Vec::new(),
            models: BTreeMap::new(),
            default_model: None,
            llm_factory: None,
            lease_policy: LeasePolicy::Unleased,
            strict_validation: false,
            approval_timeout_ms: 5_000,
        }
    }
}

impl TestWorkspaceBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_workspace_id(mut self, id: impl Into<String>) -> Self {
        self.workspace_id = id.into();
        self
    }

    pub fn with_workspace_name(mut self, name: impl Into<String>) -> Self {
        self.workspace_name = name.into();
        self
    }

    pub fn with_workflow(mut self, name: &str, markdown: &str) -> Self {
        let stem = name.trim_end_matches(".md");
        self.files
            .push((format!("workflows/{stem}.md"), markdown.to_string()));
        self
    }

    pub fn with_file(mut self, rel_path: impl Into<String>, content: impl Into<String>) -> Self {
        self.files.push((rel_path.into(), content.into()));
        self
    }

    pub fn with_model(mut self, alias: impl Into<String>, cfg: ModelConfig) -> Self {
        let alias = alias.into();
        if self.default_model.is_none() {
            self.default_model = Some(alias.clone());
        }
        self.models.insert(alias, cfg);
        self
    }

    pub fn with_default_model(mut self, alias: impl Into<String>) -> Self {
        self.default_model = Some(alias.into());
        self
    }

    pub fn with_llm_factory(mut self, factory: Arc<dyn LlmProviderFactory>) -> Self {
        self.llm_factory = Some(factory);
        self
    }

    pub fn with_scripted_llm(mut self, turns: Vec<ScriptedTurn>) -> Self {
        self.llm_factory = Some(Arc::new(ScriptedLlmAdapter::new(turns)));
        self
    }

    pub fn with_lease_policy(mut self, policy: LeasePolicy) -> Self {
        self.lease_policy = policy;
        self
    }

    pub fn with_strict_validation(mut self, strict: bool) -> Self {
        self.strict_validation = strict;
        self
    }

    pub fn with_approval_timeout_ms(mut self, ms: u64) -> Self {
        self.approval_timeout_ms = ms;
        self
    }

    pub async fn build(self) -> Result<TestWorkspace, String> {
        let root = std::env::temp_dir().join(format!(
            "marklet-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let tempdir = TempDirGuard(root.clone());
        let home_dir = root.join("home");
        let ws_dir = root.join("workspace");
        std::fs::create_dir_all(home_dir.join("config")).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(ws_dir.join("workflows")).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(ws_dir.join("config")).map_err(|e| e.to_string())?;

        for (rel, content) in self.files {
            let abs = ws_dir.join(&rel);
            if let Some(parent) = abs.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(&abs, content).map_err(|e| e.to_string())?;
        }

        let store = Arc::new(TursoStore::open(&home_dir.join("marklet.db")).await?);
        let workspace = WorkspaceRecord {
            id: self.workspace_id,
            name: self.workspace_name,
            path: ws_dir.to_string_lossy().to_string(),
            created_at: Utc::now().to_rfc3339(),
        };
        store.upsert_workspace(&workspace).await?;

        let resolver = Arc::new(SecretResolver::new(home_dir.clone(), Some(&ws_dir)));
        let redactor = Arc::new(SecretRedactor::new());
        let ws_cfg = load_workspace_config(&ws_dir).unwrap_or_default();
        let actors_file = load_actors_yaml(&ws_dir).unwrap_or_default();
        let tools_file = load_tools_for_workspace(Some(&home_dir), &ws_dir).unwrap_or_default();
        let connections =
            crate::config::connections::load_connections_yaml(&ws_dir).unwrap_or_default();

        let registry = Arc::new(ToolRegistry::new(ws_dir.clone()));
        registry
            .attach_store(workspace.id.clone(), store.clone())
            .await;
        registry.attach_marklet_home(home_dir.clone()).await;
        registry
            .sync_with_connections(
                &ws_dir,
                &tools_file,
                connections,
                ws_cfg.clone(),
                &HashSet::new(),
                &resolver,
                &redactor,
            )
            .await;
        registry.attach_models(self.models.clone()).await;

        let snapshot = HostWorkspaceSnapshot {
            workspace: workspace.clone(),
            workspace_config: ws_cfg,
            actors_file,
            models: self.models.clone(),
            default_model: self.default_model.clone(),
            registry: registry.clone(),
            resolver: resolver.clone(),
            redactor: redactor.clone(),
        };
        let host = Arc::new(
            SnapshotSupervisorHost::new(snapshot, self.lease_policy)
                .with_strict_validation(self.strict_validation),
        );
        let mut cfg = SupervisorConfig::new(home_dir.clone());
        cfg.approval_timeout_ms = self.approval_timeout_ms;
        let llm_factory = self
            .llm_factory
            .unwrap_or_else(|| Arc::new(LiveLlmAdapter));
        let supervisor = RunSupervisor::new(cfg, store.clone(), host, llm_factory);

        Ok(TestWorkspace {
            _tempdir: tempdir,
            home_dir,
            ws_dir,
            workspace,
            store,
            registry,
            resolver,
            redactor,
            models: self.models,
            default_model: self.default_model,
            supervisor,
        })
    }
}
