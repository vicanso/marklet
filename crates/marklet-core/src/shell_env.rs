//! User shell `PATH` hydration for GUI/launchd-spawned desktop processes.
//!
//! macOS (and Linux desktop) `.app` bundles launched via Finder/Dock/Spotlight inherit
//! a minimal `PATH` (`/usr/bin:/bin:/usr/sbin:/sbin`) that omits NVM, Homebrew, Cargo,
//! pip/uv, and other developer toolchains. This module probes the user's login shell
//! once (with a strict timeout) and merges well-known user bin directories without
//! mutating the process environment.

#[cfg(unix)]
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};
#[cfg(unix)]
use std::process::{Command, Stdio};
use std::sync::OnceLock;
#[cfg(unix)]
use std::time::{Duration, Instant};

#[cfg(any(unix, test))]
const PATH_START_MARKER: &str = "__MARKLET_PATH_START__";
#[cfg(any(unix, test))]
const PATH_END_MARKER: &str = "__MARKLET_PATH_END__";
#[cfg(unix)]
const SHELL_PROBE_TIMEOUT: Duration = Duration::from_millis(1500);

static EFFECTIVE_PATH: OnceLock<OsString> = OnceLock::new();

/// Returns the hydrated `PATH` for child processes, lazily resolved once per process.
pub fn effective_path() -> &'static OsStr {
    EFFECTIVE_PATH.get_or_init(compute_effective_path).as_os_str()
}

/// If `key` is `PATH` (case-insensitive), expands `${PATH}` / `$PATH` references
/// against [`effective_path()`] instead of relying on an unhydrated launchd `PATH`.
pub fn expand_path_if_key(key: &str, value: &str) -> String {
    if !key.eq_ignore_ascii_case("PATH") {
        return value.to_string();
    }
    if !value.contains("${PATH}") && !value.contains("$PATH") {
        return value.to_string();
    }
    let base = effective_path().to_string_lossy();
    replace_path_var_tokens(value, base.as_ref())
}

/// Resolves a bare command name against `path_env` so `Command::new` succeeds even
/// when the parent process itself has a stripped `PATH`.
pub fn resolve_program_in_path(program: &Path, path_env: &OsStr) -> PathBuf {
    let mut comps = program.components();
    let Some(Component::Normal(file_name)) = comps.next() else {
        return program.to_path_buf();
    };
    if comps.next().is_some() {
        return program.to_path_buf();
    }
    for dir in std::env::split_paths(path_env) {
        if let Some(found) = find_executable_in_dir(&dir, file_name) {
            return found;
        }
    }
    program.to_path_buf()
}

fn find_executable_in_dir(dir: &Path, file_name: &OsStr) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let cand = dir.join(file_name);
        let meta = std::fs::metadata(&cand).ok()?;
        if meta.is_file() && (meta.permissions().mode() & 0o111 != 0) {
            return Some(cand);
        }
        None
    }
    #[cfg(not(unix))]
    {
        let cand = dir.join(file_name);
        if cand.is_file() {
            return Some(cand);
        }
        if let Some(stem) = file_name.to_str() {
            for ext in ["exe", "cmd", "bat"] {
                let with_ext = dir.join(format!("{stem}.{ext}"));
                if with_ext.is_file() {
                    return Some(with_ext);
                }
            }
        }
        None
    }
}

fn replace_path_var_tokens(input: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(input.len() + replacement.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if input[i..].starts_with("${PATH}") {
            out.push_str(replacement);
            i += "${PATH}".len();
            continue;
        }
        if input[i..].starts_with("$PATH") {
            let next = bytes.get(i + "$PATH".len()).copied();
            let ident_continues = matches!(
                next,
                Some(b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_')
            );
            if !ident_continues {
                out.push_str(replacement);
                i += "$PATH".len();
                continue;
            }
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn compute_effective_path() -> OsString {
    let current_path = std::env::var_os("PATH");
    #[cfg(unix)]
    {
        let probed = probe_login_shell_path();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let fallback_bins = well_known_user_bin_dirs(home.as_deref());
        merge_path_components(
            current_path.as_deref(),
            probed.as_deref(),
            &fallback_bins,
        )
    }
    #[cfg(not(unix))]
    {
        current_path.unwrap_or_default()
    }
}

#[cfg(unix)]
fn is_minimal_system_dir(p: &Path) -> bool {
    matches!(
        p.to_str(),
        Some("/usr/bin" | "/bin" | "/usr/sbin" | "/sbin")
    )
}

#[cfg(unix)]
fn merge_path_components(
    current_path: Option<&OsStr>,
    probed_shell_path: Option<&str>,
    fallback_bins: &[PathBuf],
) -> OsString {
    let mut merged: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    let push_dir = |dir: PathBuf, list: &mut Vec<PathBuf>, set: &mut HashSet<PathBuf>| {
        if !dir.as_os_str().is_empty() && set.insert(dir.clone()) {
            list.push(dir);
        }
    };

    // 1. Preserve explicit non-system PATH overrides from the parent environment first.
    if let Some(cur) = current_path {
        for dir in std::env::split_paths(cur) {
            if !is_minimal_system_dir(&dir) {
                push_dir(dir, &mut merged, &mut seen);
            }
        }
    }

    // 2. User's login-shell PATH entries (exact NVM/Volta/Homebrew precedence).
    if let Some(raw) = probed_shell_path {
        for dir in std::env::split_paths(OsStr::new(raw)) {
            push_dir(dir, &mut merged, &mut seen);
        }
    }

    // 3. Well-known user tool directories that exist on disk.
    for dir in fallback_bins {
        if dir.is_dir() {
            push_dir(dir.clone(), &mut merged, &mut seen);
        }
    }

    // 4. Remaining system directories from parent PATH + POSIX defaults.
    if let Some(cur) = current_path {
        for dir in std::env::split_paths(cur) {
            push_dir(dir, &mut merged, &mut seen);
        }
    }
    for sys in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
        let p = PathBuf::from(sys);
        if p.is_dir() {
            push_dir(p, &mut merged, &mut seen);
        }
    }

    std::env::join_paths(merged).unwrap_or_else(|_| current_path.unwrap_or_default().to_os_string())
}

#[cfg(unix)]
fn well_known_user_bin_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(h) = home {
        dirs.push(h.join(".nvm/current/bin"));
        dirs.extend(sorted_nvm_node_bins(h));
        dirs.push(h.join(".volta/bin"));
        dirs.push(h.join(".fnm/current/bin"));
        dirs.push(h.join("Library/Application Support/fnm/aliases/default/bin"));
        dirs.push(h.join(".local/share/fnm/aliases/default/bin"));
        dirs.push(h.join(".mise/shims"));
        dirs.push(h.join(".local/share/mise/shims"));
        dirs.push(h.join(".asdf/shims"));
        dirs.push(h.join(".bun/bin"));
        dirs.push(h.join(".deno/bin"));
        dirs.push(h.join("Library/pnpm"));
        dirs.push(h.join(".local/share/pnpm"));
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin"));
    dirs.push(PathBuf::from("/opt/homebrew/sbin"));
    dirs.push(PathBuf::from("/usr/local/bin"));
    dirs.push(PathBuf::from("/usr/local/sbin"));
    if let Some(h) = home {
        dirs.push(h.join(".cargo/bin"));
        dirs.push(h.join(".local/bin"));
        dirs.push(h.join("bin"));
        dirs.push(h.join(".nix-profile/bin"));
    }
    dirs.push(PathBuf::from("/nix/var/nix/profiles/default/bin"));
    dirs
}

#[cfg(unix)]
fn parse_semver_tuple(name: &str) -> (u64, u64, u64) {
    let stripped = name.trim().trim_start_matches(['v', 'V']);
    let mut parts = stripped.split('.');
    let major = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let patch = parts
        .next()
        .and_then(|s| s.split('-').next())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    (major, minor, patch)
}

#[cfg(unix)]
fn sorted_nvm_node_bins(home: &Path) -> Vec<PathBuf> {
    let versions_dir = home.join(".nvm/versions/node");
    let Ok(entries) = std::fs::read_dir(versions_dir) else {
        return Vec::new();
    };
    let mut found: Vec<((u64, u64, u64), String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let bin = entry.path().join("bin");
        if bin.is_dir() {
            found.push((parse_semver_tuple(&name), name, bin));
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    found.into_iter().map(|(_, _, p)| p).collect()
}

#[cfg(any(unix, test))]
fn extract_between_sentinels(raw: &str) -> Option<String> {
    let start = raw.rfind(PATH_START_MARKER)?;
    let after_start = &raw[start + PATH_START_MARKER.len()..];
    let end = after_start.find(PATH_END_MARKER)?;
    let extracted = after_start[..end].trim();
    (!extracted.is_empty()).then(|| extracted.to_string())
}

#[cfg(unix)]
fn candidate_login_shells() -> Vec<PathBuf> {
    let mut list = Vec::new();
    if let Some(shell) = std::env::var_os("SHELL") {
        let p = PathBuf::from(shell);
        if p.is_file() {
            list.push(p);
        }
    }
    for fallback in ["/bin/zsh", "/bin/bash", "/bin/sh"] {
        let p = PathBuf::from(fallback);
        if p.is_file() && !list.contains(&p) {
            list.push(p);
        }
    }
    list
}

#[cfg(unix)]
fn probe_login_shell_path() -> Option<String> {
    for shell in candidate_login_shells() {
        let is_fish = shell
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("fish"));
        if is_fish {
            let script = format!(
                "printf '{PATH_START_MARKER}%s{PATH_END_MARKER}' (string join : $PATH)"
            );
            if let Some(path) = run_shell_probe(&shell, &["-lc", &script]) {
                return Some(path);
            }
            continue;
        }

        let script = format!("printf '{PATH_START_MARKER}%s{PATH_END_MARKER}' \"$PATH\"");
        if let Some(path) = run_shell_probe(&shell, &["-ilc", &script]) {
            return Some(path);
        }
        if let Some(path) = run_shell_probe(&shell, &["-lc", &script]) {
            return Some(path);
        }
    }
    None
}

#[cfg(unix)]
fn run_shell_probe(shell: &Path, args: &[&str]) -> Option<String> {
    use std::io::Read;

    let mut cmd = Command::new(shell);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env("TERM", "dumb")
        .env("DISABLE_AUTO_UPDATE", "true")
        .env("ZSH_TMUX_AUTOSTART", "false")
        .env("POWERLEVEL9K_INSTANT_PROMPT", "off");

    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take();
    let deadline = Instant::now() + SHELL_PROBE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }

    let mut buf = Vec::new();
    if let Some(ref mut out) = stdout {
        let _ = out.read_to_end(&mut buf);
    }
    extract_between_sentinels(&String::from_utf8_lossy(&buf))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::fs;
    #[cfg(unix)]
    use tempfile::tempdir;

    #[test]
    fn extract_between_sentinels_ignores_login_banners() {
        let raw = "Last login: Thu Dec 3\nLoading nvm...\n__MARKLET_PATH_START__/opt/homebrew/bin:/usr/bin__MARKLET_PATH_END__\nbye\n";
        assert_eq!(
            extract_between_sentinels(raw).as_deref(),
            Some("/opt/homebrew/bin:/usr/bin")
        );
        assert_eq!(extract_between_sentinels("no markers here"), None);
    }

    #[test]
    fn expand_path_if_key_replaces_path_var_safely() {
        assert_eq!(expand_path_if_key("FOO", "$PATH:/x"), "$PATH:/x");
        let expanded = expand_path_if_key("PATH", "/custom:${PATH}:$PATH_CUSTOM");
        assert!(expanded.starts_with("/custom:"));
        assert!(expanded.ends_with(":$PATH_CUSTOM"));
        assert!(!expanded.contains("${PATH}"));
    }

    #[cfg(unix)]
    #[test]
    fn merge_path_preserves_custom_before_probed_and_sorts_nvm_semver_desc() {
        let tmp = tempdir().unwrap();
        let home = tmp.path();
        let v18 = home.join(".nvm/versions/node/v18.20.4/bin");
        let v24 = home.join(".nvm/versions/node/v24.18.0/bin");
        let custom = home.join("custom_bin");
        fs::create_dir_all(&v18).unwrap();
        fs::create_dir_all(&v24).unwrap();
        fs::create_dir_all(&custom).unwrap();

        let fallback = well_known_user_bin_dirs(Some(home));
        let merged = merge_path_components(
            Some(OsStr::new(&format!("{}:/usr/bin:/bin", custom.display()))),
            Some("/opt/homebrew/bin:/usr/local/bin"),
            &fallback,
        );
        let parts: Vec<PathBuf> = std::env::split_paths(&merged).collect();
        let pos = |p: &Path| parts.iter().position(|x| x == p).unwrap();

        assert!(pos(&custom) < pos(Path::new("/opt/homebrew/bin")));
        assert!(pos(Path::new("/opt/homebrew/bin")) < pos(&v24));
        assert!(pos(&v24) < pos(&v18));
        assert!(pos(&v18) < pos(Path::new("/usr/bin")));
    }

    #[cfg(unix)]
    #[test]
    fn resolve_program_in_path_finds_bare_executable_only() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempdir().unwrap();
        let bin_dir = tmp.path().join("bin");
        fs::create_dir_all(&bin_dir).unwrap();
        let fake_npx = bin_dir.join("npx");
        fs::write(&fake_npx, "#!/bin/sh\nexit 0\n").unwrap();
        let mut perms = fs::metadata(&fake_npx).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&fake_npx, perms).unwrap();

        assert_eq!(
            resolve_program_in_path(Path::new("npx"), bin_dir.as_os_str()),
            fake_npx
        );
        assert_eq!(
            resolve_program_in_path(Path::new("./scripts/run.sh"), bin_dir.as_os_str()),
            PathBuf::from("./scripts/run.sh")
        );
    }
}
