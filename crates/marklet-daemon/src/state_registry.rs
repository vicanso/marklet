use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use marklet_core::config::connections::{
    list_connection_yaml_files, load_connections_yaml, CONNECTIONS_YAML_REL_PATH,
};
use marklet_core::config::models::{
    config_to_entry, load_workspace_models_file, parse_models_yaml, serialize_models_yaml,
    validate_model_entry, ModelConfig, ModelProviderKind,
};
use marklet_core::config::secrets::extract_env_var_names;
use marklet_core::config::tools::{
    list_tool_config_files, load_single_tools_file, parse_tools_yaml, read_single_tools_file,
    serialize_tools_yaml, validate_rel_tool_config_path, validate_tools_diagnostics_with_connections,
    write_single_tools_file, A2aPeerConfig, McpServerConfig, ToolConfig, ToolsYamlFile,
};
use marklet_core::config::workflow::{collect_workspace_workflows, DiagnosticSeverity, ParsedWorkflow};
use marklet_core::engine::events::RunEvent;
use marklet_core::engine::runner::collect_authorized_secret_keys;
use marklet_core::registry::bash::is_inline_shell_script_arg;
use marklet_core::registry::mcp::McpServerState;
use marklet_core::registry::ts_http::normalize_host_patterns;

use crate::types::{normalize_opt_string, ModelsOverview, ToolsOverview};
use crate::workspace_runtime::{
    collect_referenced_mcp_servers, collect_workspace_tool_and_mcp_usage, WorkspaceRuntime,
};
use crate::DaemonState;

fn resolve_tools_upsert_target_file(
    orig_opt: Option<&str>,
    existing_source_file: Option<Option<&str>>,
    requested_source_file: Option<&str>,
    not_found_msg: impl FnOnce(&str) -> String,
) -> Result<(String, bool), String> {
    let Some(orig) = orig_opt else {
        let req = requested_source_file
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("config/tools.yaml");
        let path = validate_rel_tool_config_path(req).map_err(|e| e.to_string())?;
        return Ok((path, false));
    };
    let existing_opt = existing_source_file.ok_or_else(|| not_found_msg(orig))?;
    let existing_file = existing_opt.unwrap_or("config/tools.yaml");
    if existing_file.starts_with("global:") {
        let req = requested_source_file
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with("global:"))
            .unwrap_or("config/tools.yaml");
        let path = validate_rel_tool_config_path(req).map_err(|e| e.to_string())?;
        return Ok((path, false));
    }
    let req = requested_source_file
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(existing_file);
    let path = validate_rel_tool_config_path(req).map_err(|e| e.to_string())?;
    Ok((path, true))
}

impl DaemonState {
    /// Builds the unified tools & MCP overview snapshot for `rt`.
    pub async fn build_tools_overview(&self, rt: &WorkspaceRuntime) -> ToolsOverview {
        self.build_tools_overview_opts(rt, true).await
    }

    /// Builds the unified tools & MCP overview snapshot for `rt`, optionally omitting `raw_yaml`.
    pub async fn build_tools_overview_opts(
        &self,
        rt: &WorkspaceRuntime,
        include_raw: bool,
    ) -> ToolsOverview {
        let ws_path = Path::new(&rt.workspace.path);
        let raw_yaml = if include_raw {
            read_single_tools_file(ws_path, "config/tools.yaml").unwrap_or_default()
        } else {
            String::new()
        };
        let files = list_tool_config_files(ws_path)
            .unwrap_or_else(|_| vec!["config/tools.yaml".to_string()]);
        let tools = rt.registry.list_tools().await;
        let mcp_servers = rt.registry.mcp_statuses().await;
        let a2a_peers = rt.registry.a2a_statuses().await;
        let workflows = collect_workspace_workflows(&ws_path.join("workflows"));
        let known_tool_names: HashSet<String> = tools.iter().map(|t| t.name.clone()).collect();
        let mut configured_mcp = rt.configured_mcp_servers();
        for status in &mcp_servers {
            configured_mcp.insert(status.name.clone());
        }
        let (tool_used_by, mcp_used_by) =
            collect_workspace_tool_and_mcp_usage(&workflows, &known_tool_names, &configured_mcp);
        let mut configured_a2a = rt.configured_a2a_peers();
        for peer in &a2a_peers {
            configured_a2a.insert(peer.name.clone());
        }
        let (_, a2a_used_by) =
            collect_workspace_tool_and_mcp_usage(&workflows, &known_tool_names, &configured_a2a);
        ToolsOverview {
            tools,
            mcp_servers,
            a2a_peers,
            tool_configs: rt.tools_file.tools.clone(),
            mcp_server_configs: rt.tools_file.mcp_servers.clone(),
            a2a_peer_configs: rt.tools_file.a2a_peers.clone(),
            raw_yaml,
            files,
            sandbox_allowed_hosts: rt.tools_file.sandbox_network.allowed_hosts.clone(),
            tool_used_by,
            mcp_used_by,
            a2a_used_by,
        }
    }

    /// Reads the raw YAML contents of a workspace tool configuration file.
    pub async fn get_tools_raw_file(
        &self,
        workspace_id: &str,
        rel_file: Option<&str>,
    ) -> Result<(String, String), String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let target_rel = validate_rel_tool_config_path(rel_file.unwrap_or("config/tools.yaml"))
            .map_err(|e| e.to_string())?;
        let raw_yaml = read_single_tools_file(Path::new(&rt.workspace.path), &target_rel)
            .map_err(|e| e.to_string())?;
        Ok((target_rel, raw_yaml))
    }

    /// Validates and saves `config/tools.yaml`, reloading workspace tools and MCP servers.
    pub async fn save_tools_yaml(
        &self,
        workspace_id: &str,
        raw_yaml: &str,
    ) -> Result<ToolsOverview, String> {
        self.save_tools_yaml_for_file(workspace_id, Some("config/tools.yaml"), raw_yaml)
            .await
    }

    /// Validates and saves a specific workspace tool config file (`config/tools.yaml` or `config/tools/*.yaml`).
    pub async fn save_tools_yaml_for_file(
        &self,
        workspace_id: &str,
        rel_file: Option<&str>,
        raw_yaml: &str,
    ) -> Result<ToolsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let target_rel = validate_rel_tool_config_path(rel_file.unwrap_or("config/tools.yaml"))
            .map_err(|e| e.to_string())?;
        let mut parsed_target =
            parse_tools_yaml(raw_yaml, &target_rel).map_err(|e| e.to_string())?;
        for t in &mut parsed_target.tools {
            t.source_file = Some(target_rel.clone());
        }
        for s in &mut parsed_target.mcp_servers {
            s.source_file = Some(target_rel.clone());
        }
        for p in &mut parsed_target.a2a_peers {
            p.source_file = Some(target_rel.clone());
        }

        // Validate combined workspace tools across all split files before writing.
        let mut merged = ToolsYamlFile::default();
        for t in &rt.tools_file.tools {
            let sf = t.source_file.as_deref().unwrap_or("config/tools.yaml");
            if !sf.starts_with("global:") && sf != target_rel {
                merged.tools.push(t.clone());
            }
        }
        for s in &rt.tools_file.mcp_servers {
            let sf = s.source_file.as_deref().unwrap_or("config/tools.yaml");
            if !sf.starts_with("global:") && sf != target_rel {
                merged.mcp_servers.push(s.clone());
            }
        }
        for p in &rt.tools_file.a2a_peers {
            let sf = p.source_file.as_deref().unwrap_or("config/tools.yaml");
            if !sf.starts_with("global:") && sf != target_rel {
                merged.a2a_peers.push(p.clone());
            }
        }
        merged.tools.extend(parsed_target.tools);
        merged.mcp_servers.extend(parsed_target.mcp_servers);
        merged.a2a_peers.extend(parsed_target.a2a_peers);
        for rel in list_tool_config_files(ws_dir).unwrap_or_default() {
            if rel == target_rel {
                continue;
            }
            if let Ok(other) = load_single_tools_file(ws_dir, &rel) {
                for host in other.sandbox_network.allowed_hosts {
                    if !merged.sandbox_network.allowed_hosts.contains(&host) {
                        merged.sandbox_network.allowed_hosts.push(host);
                    }
                }
            }
        }
        for host in parsed_target.sandbox_network.allowed_hosts {
            if !merged.sandbox_network.allowed_hosts.contains(&host) {
                merged.sandbox_network.allowed_hosts.push(host);
            }
        }

        if let Some(err_diag) = validate_tools_diagnostics_with_connections(&merged, &rt.connections_file)
            .into_iter()
            .find(|d| d.severity == DiagnosticSeverity::Error)
        {
            return Err(err_diag.message);
        }
        for srv in &merged.mcp_servers {
            if rt
                .connections_file
                .connections
                .iter()
                .any(|c| c.name == srv.name)
            {
                return Err(format!(
                    "MCP server `{}` collides with existing connection `{}`",
                    srv.name, srv.name
                ));
            }
        }
        for peer in &merged.a2a_peers {
            if rt
                .connections_file
                .connections
                .iter()
                .any(|c| c.name == peer.name)
            {
                return Err(format!(
                    "A2A peer `{}` collides with existing connection `{}`",
                    peer.name, peer.name
                ));
            }
        }

        write_single_tools_file(ws_dir, &target_rel, raw_yaml).map_err(|e| e.to_string())?;
        self.mark_self_config_write(workspace_id).await;
        let next_rt = self.reload_workspace(workspace_id).await?;
        let mcp_servers = next_rt.registry.mcp_statuses().await;
        let _ = self.events_tx.send(RunEvent::McpStatusChanged {
            workspace_id: workspace_id.to_string(),
            servers: mcp_servers.clone(),
        });
        let a2a_peers = next_rt.registry.a2a_statuses().await;
        let _ = self.events_tx.send(RunEvent::A2aPeerStatusChanged {
            workspace_id: workspace_id.to_string(),
            peers: a2a_peers,
        });
        Ok(self.build_tools_overview(&next_rt).await)
    }

    /// Inserts or updates a structured tool config entry inside its target YAML file.
    pub async fn upsert_tool(
        &self,
        workspace_id: &str,
        original_name: Option<&str>,
        mut config: ToolConfig,
    ) -> Result<ToolsOverview, String> {
        config.name = config.name.trim().to_string();
        config.display_name = normalize_opt_string(config.display_name);
        config.command = normalize_opt_string(config.command);
        if config.code.as_deref().is_some_and(|s| s.trim().is_empty()) {
            config.code = None;
        }
        config.cwd = normalize_opt_string(config.cwd);
        config.url = normalize_opt_string(config.url);
        config.method = normalize_opt_string(config.method);
        config.approval_timeout = normalize_opt_string(config.approval_timeout);
        config.allowed_hosts = normalize_host_patterns(&config.allowed_hosts)?;

        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let orig_opt = original_name.map(str::trim).filter(|s| !s.is_empty());

        let (orig_file, requested_file) = match orig_opt {
            Some(orig) => {
                let existing = rt
                    .tools_file
                    .tools
                    .iter()
                    .find(|t| t.name == orig)
                    .ok_or_else(|| format!("tool `{orig}` not found"))?;
                let existing_file = existing
                    .source_file
                    .as_deref()
                    .unwrap_or("config/tools.yaml")
                    .to_string();
                if existing_file.starts_with("global:") {
                    let req = config
                        .source_file
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && !s.starts_with("global:"))
                        .unwrap_or("config/tools.yaml");
                    let target_rel = validate_rel_tool_config_path(req).map_err(|e| e.to_string())?;
                    (None, target_rel)
                } else {
                    let req = config
                        .source_file
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&existing_file);
                    let target_rel = validate_rel_tool_config_path(req).map_err(|e| e.to_string())?;
                    (Some((orig.to_string(), existing_file)), target_rel)
                }
            }
            None => {
                let req = config
                    .source_file
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("config/tools.yaml");
                let target_rel = validate_rel_tool_config_path(req).map_err(|e| e.to_string())?;
                (None, target_rel)
            }
        };

        config.source_file = Some(requested_file.clone());
        let mut target_doc =
            load_single_tools_file(ws_dir, &requested_file).map_err(|e| e.to_string())?;

        match orig_opt {
            Some(orig) if orig_file.as_ref().is_some_and(|(_, f)| f == &requested_file) => {
                let Some(idx) = target_doc.tools.iter().position(|t| t.name == orig) else {
                    return Err(format!("tool `{orig}` not found in `{requested_file}`"));
                };
                target_doc.tools[idx] = config;
            }
            _ => {
                if let Some((orig, prev_file)) = &orig_file {
                    let mut prev_doc =
                        load_single_tools_file(ws_dir, prev_file).map_err(|e| e.to_string())?;
                    prev_doc.tools.retain(|t| t.name != *orig);
                    let prev_yaml = serialize_tools_yaml(&prev_doc).map_err(|e| e.to_string())?;
                    write_single_tools_file(ws_dir, prev_file, &prev_yaml)
                        .map_err(|e| e.to_string())?;
                }
                target_doc.tools.push(config);
            }
        }

        let yaml = serialize_tools_yaml(&target_doc).map_err(|e| e.to_string())?;
        self.save_tools_yaml_for_file(workspace_id, Some(&requested_file), &yaml)
            .await
    }

    /// Updates workspace-wide `sandbox_network.allowed_hosts` inside `config/tools.yaml`.
    pub async fn save_sandbox_network(
        &self,
        workspace_id: &str,
        allowed_hosts: Vec<String>,
    ) -> Result<ToolsOverview, String> {
        let normalized = normalize_host_patterns(&allowed_hosts)?;
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let mut doc =
            load_single_tools_file(ws_dir, "config/tools.yaml").map_err(|e| e.to_string())?;
        doc.sandbox_network.allowed_hosts = normalized;
        let yaml = serialize_tools_yaml(&doc).map_err(|e| e.to_string())?;
        self.save_tools_yaml_for_file(workspace_id, Some("config/tools.yaml"), &yaml)
            .await
    }

    /// Removes a tool entry from its owning tool configuration file.
    pub async fn delete_tool(
        &self,
        workspace_id: &str,
        tool_name: &str,
    ) -> Result<ToolsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let existing = rt
            .tools_file
            .tools
            .iter()
            .find(|t| t.name == tool_name)
            .ok_or_else(|| format!("tool `{tool_name}` not found"))?;
        let target_file = existing
            .source_file
            .as_deref()
            .unwrap_or("config/tools.yaml")
            .to_string();
        if target_file.starts_with("global:") {
            return Err(format!(
                "tool `{tool_name}` is inherited from global config and cannot be deleted from workspace"
            ));
        }
        let mut doc = load_single_tools_file(ws_dir, &target_file).map_err(|e| e.to_string())?;
        let before = doc.tools.len();
        doc.tools.retain(|t| t.name != tool_name);
        if doc.tools.len() == before {
            return Err(format!("tool `{tool_name}` not found"));
        }
        let yaml = serialize_tools_yaml(&doc).map_err(|e| e.to_string())?;
        self.save_tools_yaml_for_file(workspace_id, Some(&target_file), &yaml)
            .await
    }

    /// Inserts or updates an MCP server definition inside its target tool config file.
    pub async fn upsert_mcp_server(
        &self,
        workspace_id: &str,
        original_name: Option<&str>,
        mut config: McpServerConfig,
    ) -> Result<ToolsOverview, String> {
        config.name = config.name.trim().to_string();
        config.command = normalize_opt_string(config.command);
        config.cwd = normalize_opt_string(config.cwd);
        config.url = normalize_opt_string(config.url);

        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let orig_opt = original_name.map(str::trim).filter(|s| !s.is_empty());

        let existing_sf = orig_opt.and_then(|orig| {
            rt.tools_file
                .mcp_servers
                .iter()
                .find(|s| s.name == orig)
                .map(|s| s.source_file.as_deref())
        });
        let (target_file, replace_existing) = resolve_tools_upsert_target_file(
            orig_opt,
            existing_sf,
            config.source_file.as_deref(),
            |orig| format!("mcp server `{orig}` not found"),
        )?;

        config.source_file = Some(target_file.clone());
        let mut target_doc =
            load_single_tools_file(ws_dir, &target_file).map_err(|e| e.to_string())?;
        match (orig_opt, replace_existing) {
            (Some(orig), true) => {
                let Some(idx) = target_doc.mcp_servers.iter().position(|s| s.name == orig) else {
                    return Err(format!("mcp server `{orig}` not found"));
                };
                target_doc.mcp_servers[idx] = config;
            }
            _ => target_doc.mcp_servers.push(config),
        }
        let yaml = serialize_tools_yaml(&target_doc).map_err(|e| e.to_string())?;
        self.save_tools_yaml_for_file(workspace_id, Some(&target_file), &yaml)
            .await
    }

    /// Removes an MCP server definition from its owning tool configuration file.
    pub async fn delete_mcp_server(
        &self,
        workspace_id: &str,
        server_name: &str,
    ) -> Result<ToolsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let existing = rt
            .tools_file
            .mcp_servers
            .iter()
            .find(|s| s.name == server_name)
            .ok_or_else(|| format!("mcp server `{server_name}` not found"))?;
        let target_file = existing
            .source_file
            .as_deref()
            .unwrap_or("config/tools.yaml")
            .to_string();
        if target_file.starts_with("global:") {
            return Err(format!(
                "mcp server `{server_name}` is inherited from global config and cannot be deleted from workspace"
            ));
        }
        let mut doc = load_single_tools_file(ws_dir, &target_file).map_err(|e| e.to_string())?;
        let before = doc.mcp_servers.len();
        doc.mcp_servers.retain(|s| s.name != server_name);
        if doc.mcp_servers.len() == before {
            return Err(format!("mcp server `{server_name}` not found"));
        }
        let yaml = serialize_tools_yaml(&doc).map_err(|e| e.to_string())?;
        self.save_tools_yaml_for_file(workspace_id, Some(&target_file), &yaml)
            .await
    }

    /// Inserts or updates an A2A peer definition inside its target tool config file.
    pub async fn upsert_a2a_peer(
        &self,
        workspace_id: &str,
        original_name: Option<&str>,
        mut config: A2aPeerConfig,
    ) -> Result<ToolsOverview, String> {
        config.name = config.name.trim().to_string();
        config.agent_id = normalize_opt_string(config.agent_id);
        config.hub_url = normalize_opt_string(config.hub_url);
        config.url = normalize_opt_string(config.url);
        config.auth_token = normalize_opt_string(config.auth_token);
        config.require_approval_skills = config
            .require_approval_skills
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        config.side_effect_skills = config
            .side_effect_skills
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let orig_opt = original_name.map(str::trim).filter(|s| !s.is_empty());

        let existing_sf = orig_opt.and_then(|orig| {
            rt.tools_file
                .a2a_peers
                .iter()
                .find(|p| p.name == orig)
                .map(|p| p.source_file.as_deref())
        });
        let (target_file, replace_existing) = resolve_tools_upsert_target_file(
            orig_opt,
            existing_sf,
            config.source_file.as_deref(),
            |orig| format!("a2a peer `{orig}` not found"),
        )?;

        config.source_file = Some(target_file.clone());
        let mut target_doc =
            load_single_tools_file(ws_dir, &target_file).map_err(|e| e.to_string())?;
        match (orig_opt, replace_existing) {
            (Some(orig), true) => {
                let Some(idx) = target_doc.a2a_peers.iter().position(|p| p.name == orig) else {
                    return Err(format!("a2a peer `{orig}` not found"));
                };
                target_doc.a2a_peers[idx] = config;
            }
            _ => target_doc.a2a_peers.push(config),
        }
        let yaml = serialize_tools_yaml(&target_doc).map_err(|e| e.to_string())?;
        self.save_tools_yaml_for_file(workspace_id, Some(&target_file), &yaml)
            .await
    }

    /// Removes an A2A peer definition from its owning tool configuration file.
    pub async fn delete_a2a_peer(
        &self,
        workspace_id: &str,
        peer_name: &str,
    ) -> Result<ToolsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let existing = rt
            .tools_file
            .a2a_peers
            .iter()
            .find(|p| p.name == peer_name)
            .ok_or_else(|| format!("a2a peer `{peer_name}` not found"))?;
        let target_file = existing
            .source_file
            .as_deref()
            .unwrap_or("config/tools.yaml")
            .to_string();
        if target_file.starts_with("global:") {
            return Err(format!(
                "a2a peer `{peer_name}` is inherited from global config and cannot be deleted from workspace"
            ));
        }
        let mut doc = load_single_tools_file(ws_dir, &target_file).map_err(|e| e.to_string())?;
        let before = doc.a2a_peers.len();
        doc.a2a_peers.retain(|p| p.name != peer_name);
        if doc.a2a_peers.len() == before {
            return Err(format!("a2a peer `{peer_name}` not found"));
        }
        let yaml = serialize_tools_yaml(&doc).map_err(|e| e.to_string())?;
        self.save_tools_yaml_for_file(workspace_id, Some(&target_file), &yaml)
            .await
    }

    /// Validates and saves `config/models.yaml` for a workspace.
    pub async fn save_models_yaml(
        &self,
        workspace_id: &str,
        raw_yaml: &str,
    ) -> Result<ModelsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        parse_models_yaml(raw_yaml, "config/models.yaml").map_err(|e| e.to_string())?;
        let cfg_dir = Path::new(&rt.workspace.path).join("config");
        std::fs::create_dir_all(&cfg_dir).map_err(|e| e.to_string())?;
        std::fs::write(cfg_dir.join("models.yaml"), raw_yaml).map_err(|e| e.to_string())?;
        self.mark_self_config_write(workspace_id).await;
        let next_rt = self.reload_workspace(workspace_id).await?;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        Ok(ModelsOverview {
            default: next_rt.default_model.clone(),
            models: next_rt.models.values().cloned().collect(),
            raw_yaml: raw_yaml.to_string(),
        })
    }

    /// Sets or clears the workspace default model alias in `config/models.yaml`.
    pub async fn set_default_model(
        &self,
        workspace_id: &str,
        model_name: Option<&str>,
    ) -> Result<ModelsOverview, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_path = Path::new(&rt.workspace.path);
        let mut next_file = load_workspace_models_file(ws_path).map_err(|e| e.to_string())?;
        if let Some(target) = model_name.map(str::trim).filter(|s| !s.is_empty()) {
            if !rt.models.contains_key(target) {
                return Err(format!("model `{target}` not found"));
            }
            next_file.default = Some(target.to_string());
        } else {
            next_file.default = None;
        }
        let yaml = serialize_models_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_models_yaml(workspace_id, &yaml).await
    }

    /// Inserts or updates a workspace model configuration entry.
    pub async fn upsert_model(
        &self,
        workspace_id: &str,
        original_name: Option<&str>,
        mut config: ModelConfig,
    ) -> Result<ModelsOverview, String> {
        config.name = config.name.trim().to_string();
        config.model_id = config.model_id.trim().to_string();
        config.base_url = normalize_opt_string(config.base_url);
        config.api_key = normalize_opt_string(config.api_key);
        config.headers = config
            .headers
            .into_iter()
            .filter_map(|(k, v)| {
                let key = k.trim().to_string();
                if key.is_empty() {
                    None
                } else {
                    Some((key, v.trim().to_string()))
                }
            })
            .collect();
        if config.provider == ModelProviderKind::Mock {
            config.base_url = None;
            config.api_key = None;
        }

        let entry = config_to_entry(&config);
        validate_model_entry(&config.name, &entry).map_err(|e| e.to_string())?;

        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_path = Path::new(&rt.workspace.path);
        let mut next_file = load_workspace_models_file(ws_path).map_err(|e| e.to_string())?;

        match original_name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(orig) => {
                if orig == "mock-smart" && config.name != "mock-smart" {
                    return Err("Cannot rename the built-in `mock-smart` model".to_string());
                }
                if orig != config.name
                    && (next_file.models.contains_key(&config.name)
                        || config.name == "mock-smart")
                {
                    return Err(format!("model `{}` already exists", config.name));
                }
                let existed_in_ws = next_file.models.remove(orig).is_some();
                if !existed_in_ws && !rt.models.contains_key(orig) {
                    return Err(format!("model `{orig}` not found"));
                }
                if next_file.default.as_deref() == Some(orig) {
                    next_file.default = Some(config.name.clone());
                }
                next_file.models.insert(config.name.clone(), entry);
            }
            None => {
                if next_file.models.contains_key(&config.name) || config.name == "mock-smart" {
                    return Err(format!("model `{}` already exists", config.name));
                }
                next_file.models.insert(config.name.clone(), entry);
            }
        }

        let yaml = serialize_models_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_models_yaml(workspace_id, &yaml).await
    }

    /// Removes a user-configured workspace model alias.
    pub async fn delete_model(
        &self,
        workspace_id: &str,
        model_name: &str,
    ) -> Result<ModelsOverview, String> {
        let target = model_name.trim();
        if target == "mock-smart" {
            return Err("Cannot delete the built-in `mock-smart` model".to_string());
        }
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_path = Path::new(&rt.workspace.path);
        let mut next_file = load_workspace_models_file(ws_path).map_err(|e| e.to_string())?;
        if next_file.models.remove(target).is_none() {
            return Err(format!("model `{target}` not found"));
        }
        if next_file.default.as_deref() == Some(target) {
            next_file.default = None;
        }
        let yaml = serialize_models_yaml(&next_file).map_err(|e| e.to_string())?;
        self.save_models_yaml(workspace_id, &yaml).await
    }

    /// Returns masked secret availability and referencing files for `workspace_id`.
    pub async fn list_workspace_secrets(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<marklet_core::config::secrets::SecretInfo>, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_path = Path::new(&rt.workspace.path);
        let mut refs: BTreeMap<String, Vec<String>> = BTreeMap::new();

        for (label, path) in [
            ("config/models.yaml", ws_path.join("config/models.yaml")),
            (
                "global models.yaml",
                self.marklet_home.join("config/models.yaml"),
            ),
            (
                "config/schedules.yaml",
                ws_path.join("config/schedules.yaml"),
            ),
            (
                "config/workspace.yaml",
                ws_path.join("config/workspace.yaml"),
            ),
            (
                "global preferences.yaml",
                self.marklet_home.join("config/preferences.yaml"),
            ),
        ] {
            if let Ok(raw) = std::fs::read_to_string(path) {
                for key in extract_env_var_names(&raw) {
                    refs.entry(key).or_default().push(label.to_string());
                }
            }
        }
        let tool_files = list_tool_config_files(ws_path)
            .unwrap_or_else(|_| vec!["config/tools.yaml".to_string()]);
        for rel in tool_files {
            let mut record_keys = |text: &str| {
                for key in extract_env_var_names(text) {
                    refs.entry(key).or_default().push(rel.clone());
                }
            };
            if let Ok(parsed) = load_single_tools_file(ws_path, &rel) {
                for tool in &parsed.tools {
                    for val in tool
                        .env
                        .values()
                        .chain(tool.headers.values())
                        .chain(tool.url.iter())
                    {
                        record_keys(val);
                    }
                    if let Some(body) = &tool.body {
                        if let Ok(body_str) = serde_json::to_string(body) {
                            record_keys(&body_str);
                        }
                    }
                    for (idx, arg) in tool.args.iter().enumerate() {
                        if !is_inline_shell_script_arg(tool.command.as_deref(), &tool.args, idx) {
                            record_keys(arg);
                        }
                    }
                }
                for mcp in &parsed.mcp_servers {
                    for val in mcp
                        .env
                        .values()
                        .chain(mcp.headers.values())
                        .chain(mcp.url.iter())
                        .chain(mcp.args.iter())
                    {
                        record_keys(val);
                    }
                }
                for peer in &parsed.a2a_peers {
                    if let Some(tok) = peer.auth_token.as_deref() {
                        for key in extract_env_var_names(tok) {
                            refs.entry(key).or_default().push(rel.clone());
                        }
                        let trimmed = tok.trim();
                        if let Some(k) = trimmed
                            .strip_prefix("secret:")
                            .or_else(|| trimmed.strip_prefix("env:"))
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            refs.entry(k.to_string()).or_default().push(rel.clone());
                        }
                    }
                }
            } else if let Ok(raw) = std::fs::read_to_string(ws_path.join(&rel)) {
                for key in extract_env_var_names(&raw) {
                    refs.entry(key).or_default().push(rel.clone());
                }
            }
        }
        if let Ok(conn_file) = load_connections_yaml(ws_path) {
            for conn in &conn_file.connections {
                let label = conn
                    .source_file
                    .clone()
                    .unwrap_or_else(|| CONNECTIONS_YAML_REL_PATH.to_string());
                let vals = conn
                    .base_url
                    .iter()
                    .chain(conn.url.iter())
                    .chain(conn.root.iter())
                    .chain(conn.headers.values());
                for val in vals {
                    for key in extract_env_var_names(val) {
                        refs.entry(key).or_default().push(label.clone());
                    }
                    let trimmed = val.trim();
                    if let Some(env_key) = trimmed.strip_prefix("env:").map(str::trim)
                        && !env_key.is_empty()
                    {
                        refs.entry(env_key.to_string())
                            .or_default()
                            .push(label.clone());
                    }
                }
            }
        } else {
            for p in list_connection_yaml_files(ws_path) {
                let label = p
                    .strip_prefix(ws_path)
                    .ok()
                    .map(|r| r.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|| CONNECTIONS_YAML_REL_PATH.to_string());
                if let Ok(raw) = std::fs::read_to_string(&p) {
                    for key in extract_env_var_names(&raw) {
                        refs.entry(key).or_default().push(label.clone());
                    }
                }
            }
        }
        let wf_dir = ws_path.join("workflows");
        if wf_dir.is_dir() {
            let mut seen_wf_names = HashSet::new();
            let mut workflows: Vec<ParsedWorkflow> = collect_workspace_workflows(&wf_dir)
                .into_values()
                .filter(|wf| seen_wf_names.insert(wf.name.clone()))
                .collect();
            workflows.sort_by(|a, b| a.name.cmp(&b.name));
            for wf in &workflows {
                let label = format!("workflow:{}", wf.name);
                for key in collect_authorized_secret_keys(wf, &serde_json::Value::Null) {
                    let entries = refs.entry(key).or_default();
                    if !entries.contains(&label) {
                        entries.push(label.clone());
                    }
                }
            }
        }
        for key in rt.resolver.store().list_stored_keys() {
            refs.entry(key).or_default();
        }
        for key in rt.resolver.store().list_remarks().into_keys() {
            refs.entry(key).or_default();
        }
        let mut all_keys: BTreeSet<String> = refs.keys().cloned().collect();
        for standard in [
            "OPENAI_API_KEY",
            "DEEPSEEK_API_KEY",
            "DASHSCOPE_API_KEY",
            "ANTHROPIC_API_KEY",
            "GEMINI_API_KEY",
        ] {
            all_keys.insert(standard.to_string());
        }

        let mut out = Vec::new();
        for key in all_keys {
            let mut used_by = refs.remove(&key).unwrap_or_default();
            let mut seen_refs = HashSet::new();
            used_by.retain(|entry| seen_refs.insert(entry.clone()));
            out.push(rt.resolver.inspect_key(&key, used_by));
        }
        Ok(out)
    }

    pub(crate) async fn reconnect_offline_mcp_for_workflow(
        &self,
        workspace_id: &str,
        rt: &Arc<WorkspaceRuntime>,
        workflow: &ParsedWorkflow,
    ) -> bool {
        let configured_mcp = rt.configured_mcp_servers();
        if configured_mcp.is_empty() {
            return false;
        }
        let referenced = collect_referenced_mcp_servers(workflow, &configured_mcp);
        if referenced.is_empty() {
            return false;
        }
        let statuses = rt.registry.mcp_statuses().await;
        let offline: Vec<String> = statuses
            .into_iter()
            .filter(|s| s.state != McpServerState::Connected && referenced.contains(&s.name))
            .map(|s| s.name)
            .collect();
        if offline.is_empty() {
            return false;
        }

        let mut reconnected_any = false;
        let mut still_offline = false;
        let results = futures::future::join_all(offline.into_iter().map(|srv_name| async move {
            tokio::time::timeout(
                Duration::from_secs(5),
                rt.registry.connect_mcp_if_needed(
                    &srv_name,
                    &rt.tools_file,
                    &rt.resolver,
                    &rt.redactor,
                ),
            )
            .await
        }))
        .await;
        for attempt in results {
            match attempt {
                Ok(Ok(status)) if status.state == McpServerState::Connected => {
                    reconnected_any = true;
                }
                _ => {
                    still_offline = true;
                }
            }
        }

        if reconnected_any {
            let servers = rt.registry.mcp_statuses().await;
            let _ = self.events_tx.send(RunEvent::McpStatusChanged {
                workspace_id: workspace_id.to_string(),
                servers,
            });
        }
        if still_offline {
            self.maybe_spawn_mcp_reconnect(workspace_id, rt.clone()).await;
        }
        reconnected_any
    }
}
