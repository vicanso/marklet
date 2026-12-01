use std::path::{Path, PathBuf};

use chrono::Utc;

use super::turso::{TursoStore, WorkspaceRecord};

const STARTER_MODELS_YAML: &str =
    include_str!("../../../../examples/starter-workspace/config/models.yaml");
const STARTER_TOOLS_YAML: &str =
    include_str!("../../../../examples/starter-workspace/config/tools.yaml");
const STARTER_AFTER_SALE_MD: &str =
    include_str!("../../../../examples/starter-workspace/workflows/after_sale_qa.md");
const STARTER_OPS_DIAGNOSE_MD: &str =
    include_str!("../../../../examples/starter-workspace/workflows/ops_diagnose.md");
const STARTER_QUERY_ORDER_SH: &str =
    include_str!("../../../../examples/starter-workspace/scripts/query_order.sh");
const STARTER_CHECK_METRICS_SH: &str =
    include_str!("../../../../examples/starter-workspace/scripts/check_metrics.sh");

pub fn default_marklet_home() -> PathBuf {
    if let Some(custom) = std::env::var_os("MARKLET_HOME") {
        if !custom.is_empty() {
            return PathBuf::from(custom);
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".marklet");
    }
    PathBuf::from(".marklet")
}

pub async fn ensure_starter_workspace(
    marklet_home: &Path,
    store: &TursoStore,
) -> Result<WorkspaceRecord, String> {
    let existing = store.list_workspaces().await?;
    if let Some(first) = existing.into_iter().next() {
        return Ok(first);
    }

    let starter_dir = marklet_home.join("workspaces").join("starter");
    seed_workspace_files(&starter_dir)?;

    let ws = WorkspaceRecord {
        id: "starter".to_string(),
        name: "Starter Workspace".to_string(),
        path: starter_dir.to_string_lossy().to_string(),
        created_at: Utc::now().to_rfc3339(),
    };
    store.upsert_workspace(&ws).await?;
    Ok(ws)
}

pub fn seed_workspace_files(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir.join("config")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir.join("workflows")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir.join("scripts")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir.join("logs")).map_err(|e| e.to_string())?;

    write_if_missing(&dir.join("config").join("models.yaml"), STARTER_MODELS_YAML)?;
    write_if_missing(&dir.join("config").join("tools.yaml"), STARTER_TOOLS_YAML)?;
    write_if_missing(
        &dir.join("workflows").join("after_sale_qa.md"),
        STARTER_AFTER_SALE_MD,
    )?;
    write_if_missing(
        &dir.join("workflows").join("ops_diagnose.md"),
        STARTER_OPS_DIAGNOSE_MD,
    )?;

    let q_script = dir.join("scripts").join("query_order.sh");
    write_if_missing(&q_script, STARTER_QUERY_ORDER_SH)?;
    make_executable(&q_script);

    let m_script = dir.join("scripts").join("check_metrics.sh");
    write_if_missing(&m_script, STARTER_CHECK_METRICS_SH)?;
    make_executable(&m_script);

    Ok(())
}

fn write_if_missing(path: &Path, content: &str) -> Result<(), String> {
    if !path.exists() {
        std::fs::write(path, content).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn make_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
    }
}
