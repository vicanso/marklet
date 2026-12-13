use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::{module::Declared, Ctx, Error as QjsError, Module, Result as QjsResult};

use crate::config::tools::{ToolConfig, ToolConfigDiagnostic, ToolType, TsRuntime};
use crate::config::workflow::DiagnosticSeverity;

use super::ts_strip::{strip_typescript_module, StrippedModule};

pub const ALLOWED_STD_MODULES: &[&str] = &[
    "marklet:std/time",
    "marklet:std/table",
    "marklet:std/csv",
    "marklet:std/text",
    "marklet:std/crypto",
    "marklet:std/schema",
];

#[derive(Debug, Clone)]
pub struct TsImportIssue {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct SandboxBundle {
    pub entry_id: String,
    pub modules: HashMap<String, String>,
    pub edges: HashMap<(String, String), String>,
    pub used_std: HashSet<String>,
}

pub enum TsEntry<'a> {
    Inline { code: &'a str },
    Script { rel_path: &'a str },
}

pub fn is_allowed_std_module(spec: &str) -> bool {
    ALLOWED_STD_MODULES.contains(&spec)
}

pub fn is_relative_specifier(spec: &str) -> bool {
    spec == "."
        || spec == ".."
        || spec.starts_with("./")
        || spec.starts_with("../")
        || spec.starts_with(".\\")
        || spec.starts_with("..\\")
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(
                    out.components().next_back(),
                    Some(Component::RootDir | Component::Prefix(_))
                ) {
                    out.pop();
                }
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    out
}

fn format_rel(canon_ws: &Path, path: &Path) -> String {
    path.strip_prefix(canon_ws)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn not_allowed_issue(tool_name: &str, spec: &str) -> TsImportIssue {
    TsImportIssue {
        code: "SANDBOX_IMPORT_NOT_ALLOWED".to_string(),
        message: format!(
            "Sandbox TypeScript tool `{tool_name}` cannot import `{spec}`; remove non-type imports or switch tool `runtime` to `host`"
        ),
    }
}

fn outside_workspace_issue(tool_name: &str, spec: &str) -> TsImportIssue {
    TsImportIssue {
        code: "SANDBOX_IMPORT_OUTSIDE_WORKSPACE".to_string(),
        message: format!(
            "Sandbox import `{spec}` in `{tool_name}` resolves outside workspace root"
        ),
    }
}

fn not_found_issue(tool_name: &str, spec: &str) -> TsImportIssue {
    TsImportIssue {
        code: "SANDBOX_IMPORT_NOT_FOUND".to_string(),
        message: format!("Sandbox import `{spec}` in `{tool_name}` was not found"),
    }
}

fn resolve_relative_ts_import(
    canon_ws: &Path,
    importer_path: &Path,
    spec: &str,
    tool_name: &str,
) -> Result<PathBuf, TsImportIssue> {
    let base_dir = importer_path.parent().unwrap_or(canon_ws);
    let raw = base_dir.join(spec);
    let normalized = normalize_lexical(&raw);
    if !normalized.starts_with(canon_ws) {
        return Err(outside_workspace_issue(tool_name, spec));
    }

    let trimmed = spec.trim_end_matches(['/', '\\']);
    let mut candidates = Vec::new();
    if trimmed.ends_with(".ts") {
        candidates.push(raw);
    } else {
        let mut with_ext = raw.as_os_str().to_os_string();
        with_ext.push(".ts");
        candidates.push(PathBuf::from(with_ext));
        candidates.push(raw.join("index.ts"));
    }

    for cand in candidates {
        if fs::symlink_metadata(&cand).is_err() {
            continue;
        }
        match fs::canonicalize(&cand) {
            Ok(canon) => {
                if !canon.starts_with(canon_ws) {
                    return Err(outside_workspace_issue(tool_name, spec));
                }
                if canon.is_file() {
                    return Ok(canon);
                }
            }
            Err(_) => {
                if let Ok(target) = fs::read_link(&cand) {
                    let resolved = if target.is_absolute() {
                        normalize_lexical(&target)
                    } else {
                        normalize_lexical(&cand.parent().unwrap_or(canon_ws).join(target))
                    };
                    if !resolved.starts_with(canon_ws) {
                        return Err(outside_workspace_issue(tool_name, spec));
                    }
                }
            }
        }
    }

    Err(not_found_issue(tool_name, spec))
}

fn strip_checked(source: &str, tool_name: &str) -> Result<StrippedModule, TsImportIssue> {
    strip_typescript_module(source).map_err(|msg| TsImportIssue {
        code: "SANDBOX_IMPORT_NOT_ALLOWED".to_string(),
        message: if msg.contains("runtime") {
            msg
        } else {
            format!("Sandbox TypeScript tool `{tool_name}` module parse error: {msg}; switch tool `runtime` to `host`")
        },
    })
}

#[allow(clippy::too_many_arguments)]
fn walk_file_module(
    tool_name: &str,
    canon_ws: &Path,
    file_path: &Path,
    visiting: &mut Vec<PathBuf>,
    visited: &mut HashMap<PathBuf, String>,
    edges: &mut HashMap<(String, String), String>,
    used_std: &mut HashSet<String>,
) -> Result<(), TsImportIssue> {
    let mod_id = file_path.to_string_lossy().to_string();
    if visited.contains_key(file_path) {
        return Ok(());
    }

    visiting.push(file_path.to_path_buf());
    let src = fs::read_to_string(file_path).map_err(|_| not_found_issue(tool_name, &mod_id))?;
    let stripped = strip_checked(&src, tool_name)?;

    for spec in &stripped.imports {
        if is_allowed_std_module(spec) {
            edges.insert((mod_id.clone(), spec.clone()), spec.clone());
            used_std.insert(spec.clone());
            continue;
        }
        if !is_relative_specifier(spec) {
            return Err(not_allowed_issue(tool_name, spec));
        }
        let target = resolve_relative_ts_import(canon_ws, file_path, spec, tool_name)?;
        if let Some(cycle_idx) = visiting.iter().position(|p| p == &target) {
            let mut chain: Vec<String> = visiting[cycle_idx..]
                .iter()
                .map(|p| format_rel(canon_ws, p))
                .collect();
            chain.push(format_rel(canon_ws, &target));
            return Err(TsImportIssue {
                code: "SANDBOX_IMPORT_CYCLE".to_string(),
                message: format!(
                    "Circular TypeScript import detected in `{tool_name}`: {}",
                    chain.join(" -> ")
                ),
            });
        }
        let target_id = target.to_string_lossy().to_string();
        edges.insert((mod_id.clone(), spec.clone()), target_id);
        walk_file_module(tool_name, canon_ws, &target, visiting, visited, edges, used_std)?;
    }

    visiting.pop();
    visited.insert(file_path.to_path_buf(), stripped.js);
    Ok(())
}

/// Resolve and strip a sandbox TypeScript entrypoint and its transitive ES module graph.
pub fn resolve_sandbox_bundle(
    tool_name: &str,
    workspace_dir: &Path,
    entry: TsEntry<'_>,
) -> Result<SandboxBundle, TsImportIssue> {
    let mut modules = HashMap::new();
    let mut edges = HashMap::new();
    let mut used_std = HashSet::new();

    match entry {
        TsEntry::Inline { code } => {
            let entry_id = "__inline__/tool.ts".to_string();
            let stripped = strip_checked(code, tool_name)?;
            for spec in &stripped.imports {
                if is_allowed_std_module(spec) {
                    edges.insert((entry_id.clone(), spec.clone()), spec.clone());
                    used_std.insert(spec.clone());
                } else if is_relative_specifier(spec) {
                    return Err(TsImportIssue {
                        code: "INLINE_CODE_RELATIVE_IMPORT".to_string(),
                        message: format!(
                            "Inline `code` TS tool `{tool_name}` may only import `marklet:std/*`, not relative path `{spec}`"
                        ),
                    });
                } else {
                    return Err(not_allowed_issue(tool_name, spec));
                }
            }
            modules.insert(entry_id.clone(), stripped.js);
            Ok(SandboxBundle {
                entry_id,
                modules,
                edges,
                used_std,
            })
        }
        TsEntry::Script { rel_path } => {
            let canon_ws = fs::canonicalize(workspace_dir)
                .map_err(|_| not_found_issue(tool_name, rel_path))?;
            let ws_norm = normalize_lexical(workspace_dir);
            let p = Path::new(rel_path);
            let joined = if p.is_absolute() {
                p.to_path_buf()
            } else {
                canon_ws.join(p)
            };
            let normalized = normalize_lexical(&joined);
            if !normalized.starts_with(&canon_ws) && !normalized.starts_with(&ws_norm) {
                return Err(outside_workspace_issue(tool_name, rel_path));
            }
            let canon_entry = fs::canonicalize(&joined)
                .map_err(|_| not_found_issue(tool_name, rel_path))?;
            if !canon_entry.starts_with(&canon_ws) {
                return Err(outside_workspace_issue(tool_name, rel_path));
            }
            let entry_id = canon_entry.to_string_lossy().to_string();
            let mut visiting = Vec::new();
            let mut visited = HashMap::new();
            walk_file_module(
                tool_name,
                &canon_ws,
                &canon_entry,
                &mut visiting,
                &mut visited,
                &mut edges,
                &mut used_std,
            )?;
            for (path, js) in visited {
                modules.insert(path.to_string_lossy().to_string(), js);
            }
            Ok(SandboxBundle {
                entry_id,
                modules,
                edges,
                used_std,
            })
        }
    }
}

/// Resolve a `ToolConfig`'s sandbox bundle and return static diagnostics if invalid.
pub fn validate_ts_tool_imports(tool: &ToolConfig, workspace_dir: &Path) -> Vec<ToolConfigDiagnostic> {
    validate_ts_tool_imports_with_home(tool, workspace_dir, None)
}

/// Resolve a `ToolConfig`'s sandbox bundle against `workspace_dir` (or `marklet_home` for inherited global tools).
pub fn validate_ts_tool_imports_with_home(
    tool: &ToolConfig,
    workspace_dir: &Path,
    marklet_home: Option<&Path>,
) -> Vec<ToolConfigDiagnostic> {
    if tool.tool_type != ToolType::Ts || tool.runtime.unwrap_or_default() != TsRuntime::Sandbox {
        return Vec::new();
    }
    let entry_code = tool.code.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let entry_script = tool.script.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let entry = match (entry_code, entry_script) {
        (Some(code), _) => TsEntry::Inline { code },
        (None, Some(rel_path)) => TsEntry::Script { rel_path },
        (None, None) => return Vec::new(),
    };
    let root_dir = if tool
        .source_file
        .as_deref()
        .is_some_and(|s| s.starts_with("global:"))
    {
        marklet_home.unwrap_or(workspace_dir)
    } else {
        workspace_dir
    };
    match resolve_sandbox_bundle(&tool.name, root_dir, entry) {
        Ok(_) => Vec::new(),
        Err(issue) => vec![ToolConfigDiagnostic {
            tool_name: tool.name.clone(),
            severity: DiagnosticSeverity::Error,
            code: issue.code,
            message: issue.message,
        }],
    }
}

pub struct SandboxModuleResolver {
    edges: HashMap<(String, String), String>,
}

impl SandboxModuleResolver {
    pub fn from_bundle(bundle: &SandboxBundle) -> Self {
        Self {
            edges: bundle.edges.clone(),
        }
    }
}

impl Resolver for SandboxModuleResolver {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> QjsResult<String> {
        if is_allowed_std_module(name) {
            return Ok(name.to_string());
        }
        if let Some(target) = self.edges.get(&(base.to_string(), name.to_string())) {
            return Ok(target.clone());
        }
        Err(QjsError::new_resolving_message(
            base,
            name,
            "module is not permitted in sandbox runtime",
        ))
    }
}

pub struct SandboxModuleLoader {
    modules: HashMap<String, String>,
}

impl SandboxModuleLoader {
    pub fn from_bundle(bundle: &SandboxBundle) -> Self {
        Self {
            modules: bundle.modules.clone(),
        }
    }
}

impl Loader for SandboxModuleLoader {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> QjsResult<Module<'js, Declared>> {
        if name.starts_with("marklet:std/") {
            return super::ts_std::load_std_module(ctx, name);
        }
        let Some(src) = self.modules.get(name) else {
            return Err(QjsError::new_loading_message(
                name,
                "sandbox module not found",
            ));
        };
        Module::declare(ctx.clone(), name, src.as_str())
    }
}
