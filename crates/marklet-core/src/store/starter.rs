use std::ffi::OsStr;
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

/// Return `true` when running in dev or test mode (`MARKLET_ENV`, else `cfg!(debug_assertions)`).
pub fn is_dev_or_test_env() -> bool {
    let env_val = std::env::var("MARKLET_ENV").ok();
    is_dev_or_test_env_with(env_val.as_deref(), cfg!(debug_assertions))
}

/// Return canonical environment label (`"prod"`, `"dev"`, or `"test"`).
pub fn marklet_env_name() -> &'static str {
    let env_val = std::env::var("MARKLET_ENV").ok();
    resolve_env_name_with(env_val.as_deref(), cfg!(debug_assertions))
}

fn resolve_env_name_with(marklet_env: Option<&str>, is_debug: bool) -> &'static str {
    match marklet_env.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("prod" | "production" | "release") => "prod",
        Some("test") => "test",
        Some("dev" | "development") => "dev",
        _ if is_debug => "dev",
        _ => "prod",
    }
}

fn is_dev_or_test_env_with(marklet_env: Option<&str>, is_debug: bool) -> bool {
    resolve_env_name_with(marklet_env, is_debug) != "prod"
}

/// Return the environment-scoped frontend Storage key prefix (`""` for prod, `"dev:"`, `"test:"`, or `"<env>:<hash>:"`).
pub fn default_storage_namespace() -> String {
    let custom_home = std::env::var_os("MARKLET_HOME");
    let home = std::env::var_os("HOME");
    let marklet_env = std::env::var("MARKLET_ENV").ok();
    resolve_storage_namespace_with(
        home.as_deref(),
        custom_home.as_deref(),
        marklet_env.as_deref(),
        cfg!(debug_assertions),
    )
}

fn resolve_storage_namespace_with(
    home: Option<&OsStr>,
    custom_home: Option<&OsStr>,
    marklet_env: Option<&str>,
    is_debug: bool,
) -> String {
    let env_name = resolve_env_name_with(marklet_env, is_debug);
    let resolved = resolve_marklet_home_with(home, custom_home, marklet_env, is_debug);
    let default_prod = resolve_marklet_home_with(home, None, Some("prod"), false);
    let default_dev = resolve_marklet_home_with(home, None, Some("dev"), true);
    let default_test = resolve_marklet_home_with(home, None, Some("test"), true);

    if env_name == "prod" && resolved == default_prod {
        return String::new();
    }
    if env_name == "dev" && resolved == default_dev {
        return "dev:".to_string();
    }
    if env_name == "test" && resolved == default_test {
        return "test:".to_string();
    }

    let hash = {
        use sha1::{Digest as _, Sha1};
        Sha1::digest(resolved.to_string_lossy().as_bytes())
    };
    format!(
        "{env_name}:{:02x}{:02x}{:02x}{:02x}:",
        hash[0], hash[1], hash[2], hash[3]
    )
}

/// Resolve Marklet's home directory, isolating dev/test state DB from production `~/.marklet`.
pub fn default_marklet_home() -> PathBuf {
    let custom_home = std::env::var_os("MARKLET_HOME");
    let home = std::env::var_os("HOME");
    let marklet_env = std::env::var("MARKLET_ENV").ok();
    resolve_marklet_home_with(
        home.as_deref(),
        custom_home.as_deref(),
        marklet_env.as_deref(),
        cfg!(debug_assertions),
    )
}

fn resolve_marklet_home_with(
    home: Option<&OsStr>,
    custom_home: Option<&OsStr>,
    marklet_env: Option<&str>,
    is_debug: bool,
) -> PathBuf {
    if let Some(custom) = custom_home {
        if !custom.is_empty() {
            return PathBuf::from(custom);
        }
    }

    let folder = match marklet_env.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("prod" | "production" | "release") => ".marklet",
        Some("test") => ".marklet-test",
        Some("dev" | "development") => ".marklet-dev",
        _ if is_debug => ".marklet-dev",
        _ => ".marklet",
    };

    match home {
        Some(h) if !h.is_empty() => PathBuf::from(h).join(folder),
        _ => PathBuf::from(folder),
    }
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

/// Initializes a blank workspace skeleton (`config/tools.yaml`, `workflows/`, `logs/`)
/// without seeding example workflows or scripts.
pub fn init_blank_workspace_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir.join("config")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir.join("workflows")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir.join("logs")).map_err(|e| e.to_string())?;
    write_if_missing(&dir.join("config").join("tools.yaml"), "tools: []\n")?;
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
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_marklet_home_by_env_and_build_mode() {
        let home = OsStr::new("/Users/tester");

        // Explicit MARKLET_HOME always wins
        assert_eq!(
            resolve_marklet_home_with(Some(home), Some(OsStr::new("/tmp/custom-home")), Some("prod"), false),
            PathBuf::from("/tmp/custom-home")
        );

        // Explicit MARKLET_ENV overrides debug/release build defaults
        assert_eq!(
            resolve_marklet_home_with(Some(home), None, Some("prod"), true),
            PathBuf::from("/Users/tester/.marklet")
        );
        assert_eq!(
            resolve_marklet_home_with(Some(home), None, Some("dev"), false),
            PathBuf::from("/Users/tester/.marklet-dev")
        );
        assert_eq!(
            resolve_marklet_home_with(Some(home), None, Some("test"), false),
            PathBuf::from("/Users/tester/.marklet-test")
        );

        // Debug vs release defaults when unset
        assert_eq!(
            resolve_marklet_home_with(Some(home), None, None, true),
            PathBuf::from("/Users/tester/.marklet-dev")
        );
        assert_eq!(
            resolve_marklet_home_with(Some(home), None, None, false),
            PathBuf::from("/Users/tester/.marklet")
        );

        assert!(is_dev_or_test_env_with(None, true));
        assert!(!is_dev_or_test_env_with(None, false));
        assert!(is_dev_or_test_env_with(Some("test"), false));
        assert!(!is_dev_or_test_env_with(Some("production"), true));

        // Storage namespace isolation across prod / dev / test / custom MARKLET_HOME
        assert_eq!(
            resolve_storage_namespace_with(Some(home), None, None, false),
            ""
        );
        assert_eq!(
            resolve_storage_namespace_with(Some(home), None, Some("prod"), true),
            ""
        );
        assert_eq!(
            resolve_storage_namespace_with(Some(home), None, None, true),
            "dev:"
        );
        assert_eq!(
            resolve_storage_namespace_with(Some(home), None, Some("test"), false),
            "test:"
        );
        let custom_ns = resolve_storage_namespace_with(
            Some(home),
            Some(OsStr::new("/tmp/ephemeral-marklet")),
            None,
            true,
        );
        assert!(custom_ns.starts_with("dev:") && custom_ns.ends_with(':') && custom_ns.len() > 5);
    }

    #[test]
    fn initializes_blank_workspace_skeleton_without_starter_files() {
        let dir = std::env::temp_dir().join(format!("marklet-blank-ws-{}", uuid::Uuid::new_v4()));
        init_blank_workspace_dir(&dir).expect("init blank workspace");
        assert!(dir.join("config").join("tools.yaml").is_file());
        assert_eq!(
            std::fs::read_to_string(dir.join("config").join("tools.yaml")).unwrap(),
            "tools: []\n"
        );
        assert!(dir.join("workflows").is_dir());
        assert!(dir.join("logs").is_dir());
        assert_eq!(std::fs::read_dir(dir.join("workflows")).unwrap().count(), 0);
        assert!(!dir.join("config").join("models.yaml").exists());
        assert!(!dir.join("scripts").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
