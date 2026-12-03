use std::collections::BTreeMap;
#[cfg(unix)]
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use marklet_core::config::schedules::ManagedServiceConfig;
use marklet_core::config::secrets::{SecretRedactor, SecretResolver};
use tokio::process::Command;

pub(super) enum WaitOutcome {
    Exited(std::io::Result<std::process::ExitStatus>),
    Cancelled,
}

pub(super) enum SignalKind {
    Term,
    Kill,
}

pub(super) fn signal_process_group(pgid: u32, sig: SignalKind) {
    #[cfg(unix)]
    {
        let flag = match sig {
            SignalKind::Term => "-TERM",
            SignalKind::Kill => "-KILL",
        };
        let target = format!("-{pgid}");
        let _ = std::process::Command::new("/bin/kill")
            .args([flag, "--", &target])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(unix))]
    {
        let _ = (pgid, sig);
    }
}

pub(super) fn spec_changed(prev: &ManagedServiceConfig, next: &ManagedServiceConfig) -> bool {
    prev.command != next.command
        || prev.script != next.script
        || prev.stop_command != next.stop_command
        || prev.cwd != next.cwd
        || prev.env != next.env
        || prev.restart_policy != next.restart_policy
        || prev.stop_timeout_ms != next.stop_timeout_ms
}

pub(super) fn resolve_env_map(
    raw_env: &BTreeMap<String, String>,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for (k, v) in raw_env {
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        let raw_val = resolver
            .resolve_template(v, redactor)
            .map_err(|e| e.to_string())?;
        if !key.eq_ignore_ascii_case("PATH") {
            redactor.register(&raw_val);
        }
        let val = marklet_core::shell_env::expand_path_if_key(key, &raw_val);
        out.insert(key.to_string(), val);
    }
    Ok(out)
}

pub(super) fn resolve_cwd(cwd: Option<&str>, workspace_dir: &Path) -> PathBuf {
    match cwd.map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => {
            let p = Path::new(c);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                workspace_dir.join(p)
            }
        }
        None => workspace_dir.to_path_buf(),
    }
}

pub(super) fn shell_inline_command(raw_cmd: &str) -> Command {
    #[cfg(unix)]
    {
        let shell = if Path::new("/bin/bash").exists() {
            "/bin/bash"
        } else {
            "/bin/sh"
        };
        let mut c = Command::new(shell);
        c.arg("-c").arg(raw_cmd);
        c
    }
    #[cfg(not(unix))]
    {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(raw_cmd);
        c
    }
}

#[cfg(unix)]
fn is_executable_shebang_script(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if meta.permissions().mode() & 0o111 == 0 {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut prefix = [0u8; 2];
    file.read_exact(&mut prefix).is_ok() && &prefix == b"#!"
}

#[cfg(not(unix))]
#[allow(dead_code)]
fn is_executable_shebang_script(_path: &Path) -> bool {
    false
}

pub(super) fn build_service_command(
    cfg: &ManagedServiceConfig,
    workspace_dir: &Path,
    cwd: &Path,
    resolved_env: &BTreeMap<String, String>,
) -> Result<Command, String> {
    let inline_cmd = cfg.command.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let script_path = cfg.script.as_deref().map(str::trim).filter(|s| !s.is_empty());

    let mut cmd = match (inline_cmd, script_path) {
        (Some(raw_cmd), None) => shell_inline_command(raw_cmd),
        (None, Some(rel_script)) => {
            let p = Path::new(rel_script);
            let resolved_script = if p.is_absolute() {
                p.to_path_buf()
            } else {
                let ws_cand = workspace_dir.join(p);
                if ws_cand.exists() {
                    ws_cand
                } else {
                    cwd.join(p)
                }
            };
            if !resolved_script.is_file() {
                return Err(format!(
                    "service `{}` script not found: `{}`",
                    cfg.id,
                    resolved_script.display()
                ));
            }
            #[cfg(unix)]
            {
                if is_executable_shebang_script(&resolved_script) {
                    Command::new(&resolved_script)
                } else {
                    let shell = if Path::new("/bin/bash").exists() {
                        "/bin/bash"
                    } else {
                        "/bin/sh"
                    };
                    let mut c = Command::new(shell);
                    c.arg(&resolved_script);
                    c
                }
            }
            #[cfg(not(unix))]
            {
                let mut c = Command::new("cmd");
                c.arg("/C").arg(&resolved_script);
                c
            }
        }
        _ => {
            return Err(format!(
                "service `{}` must specify either `command` or `script`",
                cfg.id
            ));
        }
    };

    cmd.current_dir(cwd)
        .env("PATH", marklet_core::shell_env::effective_path())
        .envs(resolved_env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.as_std_mut().process_group(0);
    }

    Ok(cmd)
}

pub(super) fn truncate_single_line(s: &str, max_chars: usize) -> String {
    let cleaned = s.trim_end_matches(['\r', '\n']);
    let mut count = 0;
    for (byte_idx, _) in cleaned.char_indices() {
        if count == max_chars {
            return format!("{}...", &cleaned[..byte_idx]);
        }
        count += 1;
    }
    cleaned.to_string()
}
