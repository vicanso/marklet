use std::path::PathBuf;
use std::sync::Arc;

use marklet_core::config::models::{load_default_model_for_workspace, load_models_for_workspace};
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use marklet_core::config::tools::load_tools_for_workspace;
use marklet_core::config::workflow::DiagnosticSeverity;
use marklet_core::evals::{run_workspace_evals, RunWorkspaceEvalsOptions};
use marklet_core::registry::ToolRegistry;
use marklet_core::store::starter::default_marklet_home;
use marklet_core::store::turso::{TursoStore, WorkspaceRecord};

use crate::commands::resolve_cli_workspace_dir;

pub(super) async fn cmd_eval(
    workflow: Option<String>,
    workspace: Option<PathBuf>,
    case: Option<String>,
    model: Option<String>,
    json: bool,
) -> Result<(), String> {
    let marklet_home = default_marklet_home();
    let ws_dir = resolve_cli_workspace_dir(&marklet_home, workspace, false)?;
    if !ws_dir.exists() {
        return Err(format!("Workspace `{}` does not exist", ws_dir.display()));
    }
    let canon = ws_dir
        .canonicalize()
        .unwrap_or(ws_dir)
        .to_string_lossy()
        .to_string();
    let ws_path = PathBuf::from(&canon);
    let persistent_store = Arc::new(TursoStore::open(&marklet_home.join("state.db")).await?);
    let ws_rec = match persistent_store.get_workspace_by_path(&canon).await? {
        Some(existing) => existing,
        None => WorkspaceRecord {
            id: ToolRegistry::deterministic_workspace_id(&ws_path),
            name: ws_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("workspace")
                .to_string(),
            path: canon,
            created_at: String::new(),
        },
    };

    let tools_file =
        load_tools_for_workspace(Some(&marklet_home), &ws_path).map_err(|e| e.to_string())?;
    let models =
        load_models_for_workspace(&marklet_home, Some(&ws_path)).map_err(|e| e.to_string())?;
    let default_model = load_default_model_for_workspace(&marklet_home, Some(&ws_path))
        .map_err(|e| e.to_string())?;

    if let Some(m) = model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && !models.contains_key(m)
    {
        return Err(format!("unknown_model: model `{m}` is not configured"));
    }

    let resolver = Arc::new(SecretResolver::new(marklet_home.clone(), Some(&ws_path)));
    let redactor = Arc::new(SecretRedactor::new());
    let registry = Arc::new(ToolRegistry::new(ws_path.clone()));
    registry
        .attach_store(ws_rec.id.clone(), persistent_store.clone())
        .await;
    registry.attach_marklet_home(marklet_home).await;
    registry
        .reload(&ws_path, &tools_file, &resolver, &redactor)
        .await;
    registry.attach_models(models.clone()).await;

    let summary = run_workspace_evals(RunWorkspaceEvalsOptions {
        workspace: ws_rec,
        workflow_filter: workflow.clone(),
        case_filter: case,
        model_override: model,
        models,
        default_model,
        registry,
        resolver,
        redactor,
        persistent_store,
    })
    .await?;

    let has_static_err = summary
        .diagnostics
        .iter()
        .any(|d| d.severity == DiagnosticSeverity::Error);

    if json {
        let formatted = serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())?;
        println!("{formatted}");
        if has_static_err {
            for d in &summary.diagnostics {
                if d.severity == DiagnosticSeverity::Error {
                    eprintln!("ERR {} [{}] {}", d.file_name, d.code, d.message);
                }
            }
        }
        if summary.failed > 0 || has_static_err {
            std::process::exit(1);
        }
        return Ok(());
    }

    if summary.results.is_empty() && !has_static_err {
        println!("No eval suites found");
        return Ok(());
    }

    if has_static_err {
        for d in &summary.diagnostics {
            if d.severity == DiagnosticSeverity::Error {
                eprintln!("ERR {} [{}] {}", d.file_name, d.code, d.message);
            }
        }
    }

    for res in &summary.results {
        if res.passed {
            println!(
                "✓ {} :: {} [{}] ({}ms, {} tok)",
                res.workflow,
                res.case_id,
                res.diff_status.as_str(),
                res.duration_ms,
                res.total_tokens
            );
        } else {
            let first_failure = res
                .failures
                .first()
                .map(String::as_str)
                .unwrap_or("eval failed");
            println!(
                "✗ {} :: {} [{}] — {}",
                res.workflow,
                res.case_id,
                res.diff_status.as_str(),
                first_failure
            );
        }
    }

    if summary.failed > 0 || has_static_err {
        Err(format!("{} eval case(s) failed", summary.failed.max(1)))
    } else {
        Ok(())
    }
}
