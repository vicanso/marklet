use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use chrono::Utc;
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::secrets::{extract_env_var_names, SecretResolver};
use crate::config::tools::load_tools_file;

pub const WORKSPACE_PACK_FORMAT_VERSION: u32 = 1;
pub const WORKSPACE_PACK_MANIFEST_FILE: &str = "marklet-pack.json";

const MAX_PACK_FILE_BYTES: u64 = 1_048_576;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspacePack {
    pub format_version: u32,
    pub name: String,
    pub exported_at: String,
    #[serde(default)]
    pub required_secrets: Vec<String>,
    #[serde(default)]
    pub required_bins: Vec<String>,
    pub sha256: String,
    #[serde(default)]
    pub files: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct WorkspacePackManifest {
    pub format_version: u32,
    pub name: String,
    pub exported_at: String,
    #[serde(default)]
    pub required_secrets: Vec<String>,
    #[serde(default)]
    pub required_bins: Vec<String>,
    pub sha256: String,
    #[serde(default)]
    pub file_list: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedWorkspaceReport {
    pub target_dir: PathBuf,
    pub pack: WorkspacePack,
    pub missing_secrets: Vec<String>,
    pub missing_bins: Vec<String>,
}

/// Validates a relative file path allowed inside a portable `WorkspacePack`.
pub fn validate_pack_rel_path(raw: &str) -> Result<String, String> {
    let norm = raw.trim().replace('\\', "/");
    if norm.is_empty() || norm.starts_with('/') || norm.contains('\0') {
        return Err(format!("unsafe pack path `{raw}`"));
    }
    let parts: Vec<&str> = norm.split('/').collect();
    if parts.iter().any(|p| {
        p.is_empty()
            || *p == "."
            || *p == ".."
            || *p == ".git"
            || *p == "node_modules"
            || p.starts_with(".env")
    }) {
        return Err(format!("unsafe pack path `{raw}`"));
    }
    let allowed_root = matches!(
        parts.first().copied(),
        Some("config" | "workflows" | "prompts" | "panels" | "scripts")
    );
    if !allowed_root || parts.len() < 2 {
        return Err(format!(
            "pack path `{raw}` must live under config/, workflows/, prompts/, panels/, or scripts/"
        ));
    }
    let lower_file = parts.last().copied().unwrap_or("").to_ascii_lowercase();
    if lower_file == "marklet-env.d.ts"
        || lower_file == "marklet-panel.d.ts"
        || lower_file.contains("secret")
        || lower_file.ends_with(".db")
        || lower_file.ends_with(".db-wal")
        || lower_file.ends_with(".db-shm")
        || lower_file.ends_with(".sqlite")
        || lower_file.ends_with(".sqlite3")
    {
        return Err(format!("excluded sensitive/generated pack path `{raw}`"));
    }
    Ok(norm)
}

pub fn compute_pack_sha256(files: &BTreeMap<String, String>) -> String {
    let mut hasher = Sha256::new();
    for (rel, content) in files {
        hasher.update((rel.len() as u64).to_le_bytes());
        hasher.update(rel.as_bytes());
        hasher.update((content.len() as u64).to_le_bytes());
        hasher.update(content.as_bytes());
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn env_colon_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\benv:([A-Za-z_][A-Za-z0-9_]*)\b").expect("regex"))
}

fn collect_secrets_from_content(text: &str, out: &mut BTreeSet<String>) {
    for name in extract_env_var_names(text) {
        out.insert(name);
    }
    for cap in env_colon_regex().captures_iter(text) {
        out.insert(cap[1].to_string());
    }
}

fn collect_files_in_dir<F>(
    ws_root: &Path,
    dir: &Path,
    recursive: bool,
    predicate: &F,
    out: &mut BTreeMap<String, String>,
) -> Result<(), String>
where
    F: Fn(&str, &Path) -> bool,
{
    if !dir.is_dir() {
        return Ok(());
    }
    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("failed to read `{}`: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if !recursive {
                continue;
            }
            let dir_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if matches!(dir_name, ".git" | "node_modules" | "logs") || dir_name.starts_with('.') {
                continue;
            }
            collect_files_in_dir(ws_root, &path, true, predicate, out)?;
            continue;
        }
        if !meta.is_file() || meta.len() > MAX_PACK_FILE_BYTES {
            continue;
        }
        let Ok(rel) = path.strip_prefix(ws_root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if validate_pack_rel_path(&rel_str).is_err() || !predicate(&rel_str, &path) {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        out.insert(rel_str, content);
    }
    Ok(())
}

/// Exports a portable workspace blueprint (excluding live secrets, DB state, logs, and generated `.d.ts`)
/// to a single `.json` pack file or directory containing files + `marklet-pack.json`.
pub fn export_workspace_pack(workspace_dir: &Path, out_path: &Path) -> Result<WorkspacePack, String> {
    if !workspace_dir.is_dir() {
        return Err(format!(
            "workspace directory `{}` does not exist",
            workspace_dir.display()
        ));
    }

    let mut files = BTreeMap::new();
    let yaml_pred = |_: &str, p: &Path| {
        p.extension()
            .and_then(|s| s.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("yaml"))
    };
    collect_files_in_dir(workspace_dir, &workspace_dir.join("config"), false, &yaml_pred, &mut files)?;
    collect_files_in_dir(
        workspace_dir,
        &workspace_dir.join("config/tools"),
        false,
        &yaml_pred,
        &mut files,
    )?;
    collect_files_in_dir(
        workspace_dir,
        &workspace_dir.join("config/connections"),
        false,
        &yaml_pred,
        &mut files,
    )?;
    collect_files_in_dir(
        workspace_dir,
        &workspace_dir.join("workflows"),
        false,
        &|rel, _| {
            let lower = rel.to_ascii_lowercase();
            lower.ends_with(".md") || lower.ends_with(".test.yaml") || lower.ends_with(".eval.yaml")
        },
        &mut files,
    )?;
    collect_files_in_dir(
        workspace_dir,
        &workspace_dir.join("prompts"),
        true,
        &|rel, _| rel.to_ascii_lowercase().ends_with(".md"),
        &mut files,
    )?;
    collect_files_in_dir(
        workspace_dir,
        &workspace_dir.join("panels"),
        false,
        &|rel, _| rel.to_ascii_lowercase().ends_with(".tsx"),
        &mut files,
    )?;
    collect_files_in_dir(
        workspace_dir,
        &workspace_dir.join("scripts"),
        true,
        &|_, p| {
            p.extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| {
                    matches!(
                        ext.to_ascii_lowercase().as_str(),
                        "ts" | "mts" | "js" | "mjs" | "sh" | "py" | "sql" | "json"
                    )
                })
        },
        &mut files,
    )?;

    let mut required_secrets = BTreeSet::new();
    for content in files.values() {
        collect_secrets_from_content(content, &mut required_secrets);
    }

    let mut required_bins = BTreeSet::new();
    if let Ok(tools_file) = load_tools_file(workspace_dir) {
        for tool in &tools_file.tools {
            for bin in &tool.requires_bins {
                let trimmed = bin.trim();
                if !trimmed.is_empty() {
                    required_bins.insert(trimmed.to_string());
                }
            }
        }
    }

    let name = workspace_dir
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("workspace")
        .to_string();
    let sha256 = compute_pack_sha256(&files);
    let pack = WorkspacePack {
        format_version: WORKSPACE_PACK_FORMAT_VERSION,
        name,
        exported_at: Utc::now().to_rfc3339(),
        required_secrets: required_secrets.into_iter().collect(),
        required_bins: required_bins.into_iter().collect(),
        sha256,
        files,
    };

    let is_json_bundle = out_path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("json"));
    if is_json_bundle {
        if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create `{}`: {e}", parent.display()))?;
        }
        let body = serde_json::to_string_pretty(&pack).map_err(|e| e.to_string())?;
        std::fs::write(out_path, format!("{body}\n"))
            .map_err(|e| format!("failed to write pack `{}`: {e}", out_path.display()))?;
    } else {
        std::fs::create_dir_all(out_path)
            .map_err(|e| format!("failed to create pack dir `{}`: {e}", out_path.display()))?;
        let mut file_list = Vec::with_capacity(pack.files.len());
        for (rel, content) in &pack.files {
            let clean = validate_pack_rel_path(rel)?;
            let dest = out_path.join(&clean);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create `{}`: {e}", parent.display()))?;
            }
            std::fs::write(&dest, content)
                .map_err(|e| format!("failed to write `{}`: {e}", dest.display()))?;
            file_list.push(clean);
        }
        let manifest = WorkspacePackManifest {
            format_version: pack.format_version,
            name: pack.name.clone(),
            exported_at: pack.exported_at.clone(),
            required_secrets: pack.required_secrets.clone(),
            required_bins: pack.required_bins.clone(),
            sha256: pack.sha256.clone(),
            file_list,
        };
        let m_body = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
        std::fs::write(out_path.join(WORKSPACE_PACK_MANIFEST_FILE), format!("{m_body}\n"))
            .map_err(|e| format!("failed to write pack manifest: {e}"))?;
    }

    Ok(pack)
}

/// Reads and verifies a `WorkspacePack` from a `.json` bundle or pack directory.
pub fn load_workspace_pack(pack_path: &Path) -> Result<WorkspacePack, String> {
    let pack = if pack_path.is_file() {
        let raw = std::fs::read_to_string(pack_path)
            .map_err(|e| format!("failed to read pack `{}`: {e}", pack_path.display()))?;
        serde_json::from_str::<WorkspacePack>(&raw)
            .map_err(|e| format!("invalid workspace pack `{}`: {e}", pack_path.display()))?
    } else if pack_path.is_dir() {
        let manifest_path = pack_path.join(WORKSPACE_PACK_MANIFEST_FILE);
        let raw = std::fs::read_to_string(&manifest_path)
            .map_err(|e| format!("failed to read `{}`: {e}", manifest_path.display()))?;
        let manifest: WorkspacePackManifest = serde_json::from_str(&raw)
            .map_err(|e| format!("invalid manifest `{}`: {e}", manifest_path.display()))?;
        let mut files = BTreeMap::new();
        for rel in manifest.file_list {
            let clean = validate_pack_rel_path(&rel)?;
            let src = pack_path.join(&clean);
            let meta = std::fs::symlink_metadata(&src)
                .map_err(|e| format!("missing packed file `{clean}`: {e}"))?;
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(format!("invalid packed entry `{clean}`"));
            }
            let content = std::fs::read_to_string(&src)
                .map_err(|e| format!("failed to read packed file `{clean}`: {e}"))?;
            files.insert(clean, content);
        }
        WorkspacePack {
            format_version: manifest.format_version,
            name: manifest.name,
            exported_at: manifest.exported_at,
            required_secrets: manifest.required_secrets,
            required_bins: manifest.required_bins,
            sha256: manifest.sha256,
            files,
        }
    } else {
        return Err(format!("pack `{}` does not exist", pack_path.display()));
    };

    if pack.format_version != WORKSPACE_PACK_FORMAT_VERSION {
        return Err(format!(
            "unsupported workspace pack format_version {} (expected {})",
            pack.format_version, WORKSPACE_PACK_FORMAT_VERSION
        ));
    }
    let mut normalized_files = BTreeMap::new();
    for (rel, content) in &pack.files {
        let clean = validate_pack_rel_path(rel)?;
        normalized_files.insert(clean, content.clone());
    }
    let actual_hash = compute_pack_sha256(&normalized_files);
    if actual_hash != pack.sha256 {
        return Err(format!(
            "pack_integrity_mismatch: expected sha256 `{}`, got `{actual_hash}`",
            pack.sha256
        ));
    }
    Ok(WorkspacePack {
        files: normalized_files,
        ..pack
    })
}

/// Verifies and unpacks a `WorkspacePack` into `target_dir`, regenerating TypeScript definitions
/// and reporting any missing required secrets or host CLI binaries.
pub fn import_workspace_pack(
    pack_path: &Path,
    target_dir: &Path,
    marklet_home: &Path,
    force: bool,
) -> Result<ImportedWorkspaceReport, String> {
    let pack = load_workspace_pack(pack_path)?;
    if target_dir.exists() && !force {
        let mut entries = std::fs::read_dir(target_dir)
            .map_err(|e| format!("failed to inspect `{}`: {e}", target_dir.display()))?;
        if entries.next().is_some() {
            return Err(format!(
                "target directory `{}` is non-empty (pass `--force` to overwrite)",
                target_dir.display()
            ));
        }
    }

    std::fs::create_dir_all(target_dir)
        .map_err(|e| format!("failed to create `{}`: {e}", target_dir.display()))?;
    for (rel, content) in &pack.files {
        let dest = target_dir.join(rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create `{}`: {e}", parent.display()))?;
        }
        std::fs::write(&dest, content)
            .map_err(|e| format!("failed to write `{}`: {e}", dest.display()))?;
    }

    let _ = crate::registry::ts_types::write_marklet_env_dts(target_dir);

    let resolver = SecretResolver::new(marklet_home.to_path_buf(), Some(target_dir));
    let missing_secrets = pack
        .required_secrets
        .iter()
        .filter(|k| resolver.resolve_var(k).0.is_none())
        .cloned()
        .collect();
    let missing_bins = pack
        .required_bins
        .iter()
        .filter(|b| crate::registry::ts::find_in_effective_path(b).is_none())
        .cloned()
        .collect();

    Ok(ImportedWorkspaceReport {
        target_dir: target_dir.to_path_buf(),
        pack,
        missing_secrets,
        missing_bins,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn export_and_import_pack_scans_secrets_excludes_sensitive_files_and_verifies_hash() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path().join("home");
        let src_ws = tmp.path().join("github-monitor");
        std::fs::create_dir_all(src_ws.join("config/tools")).unwrap();
        std::fs::create_dir_all(src_ws.join("workflows")).unwrap();
        std::fs::create_dir_all(src_ws.join("scripts")).unwrap();
        std::fs::create_dir_all(src_ws.join("prompts")).unwrap();

        // Live sensitive/generated artifacts that MUST NOT be exported
        std::fs::write(src_ws.join(".env"), "GH_TOKEN=super-live-secret\n").unwrap();
        std::fs::write(src_ws.join("config/secrets.yaml"), "token: oops\n").unwrap();
        std::fs::write(src_ws.join("state.db"), "sqlite-binary").unwrap();
        std::fs::write(src_ws.join("scripts/marklet-env.d.ts"), "// generated").unwrap();

        std::fs::write(
            src_ws.join("config/connections.yaml"),
            "connections:\n  - name: gh\n    kind: http\n    base_url: https://api.github.com\n    headers:\n      Authorization: \"Bearer ${GH_TOKEN}\"\n",
        )
        .unwrap();
        std::fs::write(
            src_ws.join("config/tools.yaml"),
            "tools:\n  - name: gh_cli\n    type: bash\n    requires_bins: [sh]\n    description: Run sh\n    command: sh\n    env:\n      PASS: \"env:REDIS_PASS\"\n    args: [\"-c\", \"echo ok\"]\n",
        )
        .unwrap();
        std::fs::write(src_ws.join("prompts/banner.md"), "# Banner\n").unwrap();
        std::fs::write(
            src_ws.join("workflows/sync.md"),
            "---\nname: sync\nsteps:\n  - id: run\n    type: tool\n    tool: gh_cli\n---\n",
        )
        .unwrap();

        let json_pack_path = tmp.path().join("github.pack.json");
        let pack = export_workspace_pack(&src_ws, &json_pack_path).unwrap();
        assert_eq!(pack.format_version, WORKSPACE_PACK_FORMAT_VERSION);
        assert_eq!(pack.required_secrets, vec!["GH_TOKEN", "REDIS_PASS"]);
        assert_eq!(pack.required_bins, vec!["sh"]);
        assert!(pack.files.contains_key("config/connections.yaml"));
        assert!(pack.files.contains_key("config/tools.yaml"));
        assert!(pack.files.contains_key("prompts/banner.md"));
        assert!(pack.files.contains_key("workflows/sync.md"));
        assert!(!pack.files.keys().any(|k| k.contains(".env") || k.contains("secret") || k.ends_with(".d.ts")));

        // Import into fresh target succeeds and reports missing secrets
        let dst_ws = tmp.path().join("imported-ws");
        let report = import_workspace_pack(&json_pack_path, &dst_ws, &home, false).unwrap();
        assert_eq!(report.missing_secrets, vec!["GH_TOKEN", "REDIS_PASS"]);
        assert!(report.missing_bins.is_empty());
        assert!(dst_ws.join("workflows/sync.md").is_file());
        assert!(dst_ws.join("scripts/marklet-env.d.ts").is_file());

        // Non-empty target rejects without --force
        let err_non_empty = import_workspace_pack(&json_pack_path, &dst_ws, &home, false)
            .expect_err("non-empty dir must require force");
        assert!(err_non_empty.contains("non-empty"), "{err_non_empty}");

        // Tampered hash rejects on import
        let mut tampered = pack.clone();
        tampered
            .files
            .insert("prompts/banner.md".to_string(), "TAMPERED".to_string());
        let tampered_path = tmp.path().join("tampered.json");
        std::fs::write(&tampered_path, serde_json::to_string(&tampered).unwrap()).unwrap();
        let err_hash = load_workspace_pack(&tampered_path).expect_err("tampered hash must fail");
        assert!(err_hash.contains("pack_integrity_mismatch"), "{err_hash}");

        // Path traversal rejects
        let mut bad_path_pack = pack;
        bad_path_pack
            .files
            .insert("../escape.txt".to_string(), "pwn".to_string());
        bad_path_pack.sha256 = compute_pack_sha256(&bad_path_pack.files);
        let bad_path_file = tmp.path().join("bad_path.json");
        std::fs::write(&bad_path_file, serde_json::to_string(&bad_path_pack).unwrap()).unwrap();
        let err_trav = load_workspace_pack(&bad_path_file).expect_err("traversal must fail");
        assert!(err_trav.contains("unsafe pack path"), "{err_trav}");
    }
}
