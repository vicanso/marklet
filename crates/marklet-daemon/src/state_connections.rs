use std::collections::BTreeSet;
use std::path::Path;

use axum::http::StatusCode;
use marklet_core::config::connections::{
    delete_connection_item, list_connection_yaml_files, load_connections_yaml,
    parse_connections_yaml, save_connections_main_yaml, upsert_connection_item,
    validate_connections_diagnostics, ConnectionConfig, ConnectionsYamlFile,
    CONNECTIONS_YAML_REL_PATH,
};
use marklet_core::config::workflow::DiagnosticSeverity;
use marklet_core::config::workspace::{
    load_workspace_config_file, resolve_workspace_config, save_workspace_config_file,
    validate_workspace_config, WorkspaceConfigFile,
};
use marklet_core::engine::events::RunEvent;
use serde_json::{json, Value};

use crate::workspace_runtime::WorkspaceRuntime;
use crate::DaemonState;

impl DaemonState {
    fn mcp_server_name_set(rt: &WorkspaceRuntime) -> BTreeSet<String> {
        rt.tools_file
            .mcp_servers
            .iter()
            .map(|s| s.name.clone())
            .collect()
    }

    pub async fn build_connections_overview(&self, rt: &WorkspaceRuntime) -> Value {
        let ws_path = Path::new(&rt.workspace.path);
        let merged = load_connections_yaml(ws_path).unwrap_or_else(|_| rt.connections_file.clone());
        let mcp_names = Self::mcp_server_name_set(rt);
        let diags = validate_connections_diagnostics(&merged, ws_path, &mcp_names);
        let raw_yaml = std::fs::read_to_string(ws_path.join(CONNECTIONS_YAML_REL_PATH))
            .unwrap_or_default();
        let files: Vec<String> = list_connection_yaml_files(ws_path)
            .into_iter()
            .filter_map(|p| {
                p.strip_prefix(ws_path)
                    .ok()
                    .map(|rel| rel.to_string_lossy().replace('\\', "/"))
            })
            .collect();
        json!({
            "connections": merged.connections,
            "diagnostics": diags,
            "files": files,
            "raw_yaml": raw_yaml,
        })
    }

    pub async fn get_connections_overview(&self, workspace_id: &str) -> Result<Value, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        Ok(self.build_connections_overview(&rt).await)
    }

    fn check_merged_connections(
        ws_dir: &Path,
        merged: &ConnectionsYamlFile,
        mcp_names: &BTreeSet<String>,
    ) -> Result<(), String> {
        let diags = validate_connections_diagnostics(merged, ws_dir, mcp_names);
        if let Some(err) = diags
            .into_iter()
            .find(|d| d.severity == DiagnosticSeverity::Error)
        {
            return Err(format!("{}: {}", err.code, err.message));
        }
        Ok(())
    }

    pub async fn save_connections_raw(
        &self,
        workspace_id: &str,
        raw_yaml: &str,
    ) -> Result<Value, String> {
        let parsed = parse_connections_yaml(raw_yaml)?;
        self.save_connections_list(workspace_id, parsed.connections)
            .await
    }

    pub async fn save_connections_list(
        &self,
        workspace_id: &str,
        mut connections: Vec<ConnectionConfig>,
    ) -> Result<Value, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        for c in &mut connections {
            c.source_file = Some(CONNECTIONS_YAML_REL_PATH.to_string());
        }
        let existing = load_connections_yaml(ws_dir).unwrap_or_default();
        let mut combined = ConnectionsYamlFile {
            connections: connections.clone(),
        };
        for c in existing.connections {
            if c.source_file.as_deref().unwrap_or(CONNECTIONS_YAML_REL_PATH)
                != CONNECTIONS_YAML_REL_PATH
            {
                combined.connections.push(c);
            }
        }
        Self::check_merged_connections(ws_dir, &combined, &Self::mcp_server_name_set(&rt))?;
        save_connections_main_yaml(ws_dir, &connections)?;
        let next_rt = self.reload_workspace(workspace_id).await?;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        Ok(self.build_connections_overview(&next_rt).await)
    }

    pub async fn upsert_connection(
        &self,
        workspace_id: &str,
        original_name: Option<&str>,
        conn: ConnectionConfig,
    ) -> Result<Value, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let existing = load_connections_yaml(ws_dir)?;
        let mut candidate = existing.connections.clone();
        let replace_name = original_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&conn.name);
        if let Some(slot) = candidate.iter_mut().find(|c| c.name == replace_name) {
            *slot = conn.clone();
        } else {
            candidate.push(conn.clone());
        }
        Self::check_merged_connections(
            ws_dir,
            &ConnectionsYamlFile {
                connections: candidate,
            },
            &Self::mcp_server_name_set(&rt),
        )?;
        if let Some(orig) = original_name.map(str::trim).filter(|s| !s.is_empty())
            && orig != conn.name
        {
            let _ = delete_connection_item(ws_dir, orig)?;
        }
        upsert_connection_item(ws_dir, conn)?;
        let next_rt = self.reload_workspace(workspace_id).await?;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        Ok(self.build_connections_overview(&next_rt).await)
    }

    pub async fn delete_connection(
        &self,
        workspace_id: &str,
        name: &str,
    ) -> Result<Value, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let removed = delete_connection_item(ws_dir, name)?;
        if !removed {
            return Err(format!("connection '{name}' not found"));
        }
        let next_rt = self.reload_workspace(workspace_id).await?;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        Ok(self.build_connections_overview(&next_rt).await)
    }

    pub async fn test_workspace_connection(
        &self,
        workspace_id: &str,
        name: &str,
    ) -> Result<Value, (StatusCode, String)> {
        let rt = self
            .ensure_runtime(workspace_id)
            .await
            .map_err(|e| (StatusCode::NOT_FOUND, e))?;
        let exists = rt.connections_file.connections.iter().any(|c| c.name == name);
        if !exists {
            return Err((
                StatusCode::NOT_FOUND,
                format!("unknown_connection: connection '{name}' not found"),
            ));
        }
        match rt
            .registry
            .test_connection_by_name(name, &rt.resolver, &rt.redactor)
            .await
        {
            Ok(v) => Ok(v),
            Err(e) => Ok(json!({
                "ok": false,
                "connection": name,
                "message": e,
            })),
        }
    }

    pub async fn get_workspace_time_config(&self, workspace_id: &str) -> Result<Value, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let file = load_workspace_config_file(ws_dir)?;
        let diags = validate_workspace_config(&file);
        let resolved = resolve_workspace_config(&file).unwrap_or_else(|_| rt.workspace_config.clone());
        Ok(json!({
            "timezone": resolved.timezone,
            "week_start": resolved.week_start.as_str(),
            "configured_timezone": file.timezone,
            "configured_week_start": file.week_start,
            "diagnostics": diags,
        }))
    }

    pub async fn save_workspace_time_config(
        &self,
        workspace_id: &str,
        body: WorkspaceConfigFile,
    ) -> Result<Value, String> {
        let rt = self.ensure_runtime(workspace_id).await?;
        let ws_dir = Path::new(&rt.workspace.path);
        let resolved = save_workspace_config_file(ws_dir, &body)?;
        let _ = self.reload_workspace(workspace_id).await?;
        let _ = self.events_tx.send(RunEvent::WorkspaceChanged {
            workspace_id: workspace_id.to_string(),
        });
        Ok(json!({
            "timezone": resolved.timezone,
            "week_start": resolved.week_start.as_str(),
            "configured_timezone": body.timezone,
            "configured_week_start": body.week_start,
            "diagnostics": [],
        }))
    }
}
