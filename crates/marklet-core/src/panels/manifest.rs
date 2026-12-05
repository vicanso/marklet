use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::config::connections::ConnectionsYamlFile;
use crate::config::workflow::DiagnosticSeverity;
use crate::registry::ts_http::parse_host_pattern;
use crate::registry::ts_modules::{is_allowed_std_module, is_relative_specifier};
use crate::registry::ts_strip::strip_typescript_module;

use super::jsx::transform_tsx_to_ts;
use super::types::{PanelDiagnostic, PanelMeta};

pub const ALLOWED_PANEL_HOST_MODULES: &[&str] = &["nsh", "marklet:ui"];

pub const DISALLOWED_PANEL_JSX_TAGS: &[&str] = &[
    "WebView",
    "Dialog",
    "AlertDialog",
    "ModalDialog",
    "Sheet",
    "Overlay",
    "Video",
];

#[derive(Debug, Clone)]
pub struct PanelBundleSpec {
    pub meta: PanelMeta,
    pub entry_id: String,
    pub modules: HashMap<String, String>,
    pub edges: HashMap<(String, String), String>,
    pub used_std: HashSet<String>,
    pub raw_source: String,
}

/// Validates a Workspace Panel base filename stem (without `.tsx`).
pub fn validate_panel_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("panel name cannot be empty".to_string());
    }
    if trimmed.starts_with('_') {
        return Err("panel name cannot start with '_'".to_string());
    }
    if trimmed.len() > 64 {
        return Err("panel name cannot exceed 64 characters".to_string());
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(
            "panel name may only contain ASCII letters, digits, '-' or '_'".to_string(),
        );
    }
    Ok(())
}

fn is_allowed_panel_module(spec: &str) -> bool {
    ALLOWED_PANEL_HOST_MODULES.contains(&spec) || is_allowed_std_module(spec)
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

fn resolve_relative_tsx_or_ts(
    canon_ws: &Path,
    importer_path: &Path,
    spec: &str,
) -> Result<PathBuf, (String, String)> {
    let base_dir = importer_path.parent().unwrap_or(canon_ws);
    let raw = base_dir.join(spec);
    let normalized = normalize_lexical(&raw);
    if !normalized.starts_with(canon_ws) {
        return Err((
            "PANEL_IMPORT_OUTSIDE_WORKSPACE".to_string(),
            format!("Panel import `{spec}` resolves outside workspace root"),
        ));
    }
    let trimmed = spec.trim_end_matches(['/', '\\']);
    let mut candidates = Vec::new();
    if trimmed.ends_with(".tsx") || trimmed.ends_with(".ts") {
        candidates.push(raw);
    } else {
        for ext in [".tsx", ".ts"] {
            let mut p = raw.as_os_str().to_os_string();
            p.push(ext);
            candidates.push(PathBuf::from(p));
        }
        candidates.push(raw.join("index.tsx"));
        candidates.push(raw.join("index.ts"));
    }

    for cand in candidates {
        if fs::symlink_metadata(&cand).is_err() {
            continue;
        }
        if let Ok(canon) = fs::canonicalize(&cand) {
            if !canon.starts_with(canon_ws) {
                return Err((
                    "PANEL_IMPORT_OUTSIDE_WORKSPACE".to_string(),
                    format!("Panel import `{spec}` resolves outside workspace root"),
                ));
            }
            if canon.is_file() {
                return Ok(canon);
            }
        }
    }

    Err((
        "PANEL_IMPORT_NOT_FOUND".to_string(),
        format!("Panel import `{spec}` was not found"),
    ))
}

fn unquote(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    if bytes.len() < 2 {
        return None;
    }
    let q = bytes[0];
    if (q == b'"' || q == b'\'') && bytes[bytes.len() - 1] == q {
        Some(raw[1..raw.len() - 1].to_string())
    } else {
        None
    }
}

/// Extracts static `export const panel = { ... }` fields without evaluating JS.
pub fn extract_panel_meta(name: &str, file_name: &str, source: &str) -> PanelMeta {
    let mut meta = PanelMeta {
        name: name.to_string(),
        file_name: file_name.to_string(),
        title: name.to_string(),
        description: None,
        icon: "panel-right".to_string(),
        order: 100,
        default_width: None,
        connections: Vec::new(),
        allowed_hosts: Vec::new(),
    };

    let Some(obj_src) = find_exported_panel_object(source) else {
        return meta;
    };

    if let Some(title) = extract_string_prop(obj_src, "title")
        && !title.trim().is_empty()
    {
        meta.title = title.trim().to_string();
    }
    if let Some(desc) = extract_string_prop(obj_src, "description")
        && !desc.trim().is_empty()
    {
        meta.description = Some(desc.trim().to_string());
    }
    if let Some(icon) = extract_string_prop(obj_src, "icon")
        && !icon.trim().is_empty()
    {
        meta.icon = icon.trim().to_string();
    }
    if let Some(order) = extract_number_prop(obj_src, "order") {
        meta.order = order as i32;
    }
    if let Some(w) = extract_number_prop(obj_src, "defaultWidth")
        .or_else(|| extract_number_prop(obj_src, "default_width"))
        && w >= 240
    {
        meta.default_width = Some((w as u32).clamp(260, 560));
    }
    if let Some(conns) = extract_string_array_prop(obj_src, "connections") {
        meta.connections = conns;
    }
    if let Some(hosts) = extract_string_array_prop(obj_src, "allowedHosts")
        .or_else(|| extract_string_array_prop(obj_src, "allowed_hosts"))
    {
        meta.allowed_hosts = hosts;
    }
    meta
}

fn find_exported_panel_object(src: &str) -> Option<&str> {
    let marker = "export";
    let mut idx = 0usize;
    while let Some(found) = src[idx..].find(marker) {
        let pos = idx + found;
        let rest = src[pos + marker.len()..].trim_start();
        if let Some(after_const) = rest.strip_prefix("const") {
            let after_ws = after_const.trim_start();
            if let Some(after_name) = after_ws.strip_prefix("panel")
                && after_name
                    .as_bytes()
                    .first()
                    .is_some_and(|b| b.is_ascii_whitespace() || *b == b':' || *b == b'=')
            {
                let eq_pos = after_name.find('=')?;
                let rhs = after_name[eq_pos + 1..].trim_start();
                if rhs.starts_with('{') {
                    let abs_start = src.len() - rhs.len();
                    let bytes = src.as_bytes();
                    let mut depth = 0usize;
                    let mut p = abs_start;
                    let mut in_str: Option<u8> = None;
                    while p < bytes.len() {
                        let b = bytes[p];
                        if let Some(q) = in_str {
                            if b == b'\\' && p + 1 < bytes.len() {
                                p += 2;
                                continue;
                            }
                            if b == q {
                                in_str = None;
                            }
                            p += 1;
                            continue;
                        }
                        if b == b'"' || b == b'\'' || b == b'`' {
                            in_str = Some(b);
                            p += 1;
                            continue;
                        }
                        if b == b'{' {
                            depth += 1;
                        } else if b == b'}' {
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                return Some(&src[abs_start..=p]);
                            }
                        }
                        p += 1;
                    }
                }
            }
        }
        idx = pos + marker.len();
    }
    None
}

fn find_prop_value_slice<'a>(obj_src: &'a str, key: &str) -> Option<&'a str> {
    let mut i = 1usize; // skip opening '{'
    let bytes = obj_src.as_bytes();
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'}' {
            break;
        }
        let k_start = i;
        while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
        {
            i += 1;
        }
        let found_key = &obj_src[k_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b':' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let val_start = i;
            let mut bdepth = 0usize;
            let mut pdepth = 0usize;
            let mut sdepth = 0usize;
            let mut in_str: Option<u8> = None;
            while i < bytes.len() {
                let b = bytes[i];
                if let Some(q) = in_str {
                    if b == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                        continue;
                    }
                    if b == q {
                        in_str = None;
                    }
                    i += 1;
                    continue;
                }
                if b == b'"' || b == b'\'' || b == b'`' {
                    in_str = Some(b);
                } else if b == b'{' {
                    bdepth += 1;
                } else if b == b'}' {
                    if bdepth == 0 && pdepth == 0 && sdepth == 0 {
                        break;
                    }
                    bdepth = bdepth.saturating_sub(1);
                } else if b == b'[' {
                    sdepth += 1;
                } else if b == b']' {
                    sdepth = sdepth.saturating_sub(1);
                } else if b == b'(' {
                    pdepth += 1;
                } else if b == b')' {
                    pdepth = pdepth.saturating_sub(1);
                } else if b == b',' && bdepth == 0 && pdepth == 0 && sdepth == 0 {
                    break;
                }
                i += 1;
            }
            if found_key == key {
                return Some(obj_src[val_start..i].trim());
            }
        } else {
            i += 1;
        }
    }
    None
}

fn extract_string_prop(obj_src: &str, key: &str) -> Option<String> {
    unquote(find_prop_value_slice(obj_src, key)?)
}

fn extract_number_prop(obj_src: &str, key: &str) -> Option<i64> {
    let raw = find_prop_value_slice(obj_src, key)?;
    raw.trim().parse::<i64>().ok()
}

fn extract_string_array_prop(obj_src: &str, key: &str) -> Option<Vec<String>> {
    let raw = find_prop_value_slice(obj_src, key)?;
    let inner = raw.strip_prefix('[')?.strip_suffix(']')?.trim();
    if inner.is_empty() {
        return Some(Vec::new());
    }
    let mut items = Vec::new();
    for part in inner.split(',') {
        let t = part.trim();
        if let Some(s) = unquote(t) {
            items.push(s);
        }
    }
    Some(items)
}

#[allow(clippy::too_many_arguments)]
fn walk_panel_module(
    panel_name: &str,
    canon_ws: &Path,
    file_path: &Path,
    visiting: &mut Vec<PathBuf>,
    visited: &mut HashMap<PathBuf, String>,
    edges: &mut HashMap<(String, String), String>,
    used_std: &mut HashSet<String>,
    all_tags: &mut BTreeSet<String>,
) -> Result<(), (String, String)> {
    let mod_id = file_path.to_string_lossy().to_string();
    if visited.contains_key(file_path) {
        return Ok(());
    }
    visiting.push(file_path.to_path_buf());
    let src = fs::read_to_string(file_path).map_err(|e| {
        (
            "PANEL_READ_ERROR".to_string(),
            format!("Failed to read `{mod_id}`: {e}"),
        )
    })?;
    let is_tsx = file_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("tsx"));
    let ts_src = if is_tsx {
        let (converted, tags) = transform_tsx_to_ts(&src)
            .map_err(|msg| ("PANEL_JSX_SYNTAX_ERROR".to_string(), msg))?;
        for t in tags {
            all_tags.insert(t);
        }
        converted
    } else {
        src
    };
    let stripped = strip_typescript_module(&ts_src).map_err(|msg| {
        (
            "PANEL_PARSE_ERROR".to_string(),
            format!("Failed to compile panel `{panel_name}`: {msg}"),
        )
    })?;

    for spec in &stripped.imports {
        if is_allowed_panel_module(spec) {
            edges.insert((mod_id.clone(), spec.clone()), spec.clone());
            if is_allowed_std_module(spec) {
                used_std.insert(spec.clone());
            }
            continue;
        }
        if !is_relative_specifier(spec) {
            return Err((
                "PANEL_IMPORT_NOT_ALLOWED".to_string(),
                format!(
                    "Workspace Panel `{panel_name}` cannot import `{spec}`; allowed modules are `nsh`, `marklet:ui`, `marklet:std/*`, and relative `./` workspace files"
                ),
            ));
        }
        let target = resolve_relative_tsx_or_ts(canon_ws, file_path, spec)?;
        if visiting.iter().any(|p| p == &target) {
            return Err((
                "PANEL_IMPORT_CYCLE".to_string(),
                format!("Circular import detected in Workspace Panel `{panel_name}` involving `{spec}`"),
            ));
        }
        let target_id = target.to_string_lossy().to_string();
        edges.insert((mod_id.clone(), spec.clone()), target_id);
        walk_panel_module(
            panel_name,
            canon_ws,
            &target,
            visiting,
            visited,
            edges,
            used_std,
            all_tags,
        )?;
    }

    visiting.pop();
    visited.insert(file_path.to_path_buf(), stripped.js);
    Ok(())
}

/// Loads, transpiles, and statically validates a single workspace panel `panels/<name>.tsx`.
pub fn load_single_panel_bundle(
    workspace_dir: &Path,
    name: &str,
    connections: &ConnectionsYamlFile,
) -> Result<(PanelBundleSpec, Vec<PanelDiagnostic>), PanelDiagnostic> {
    let rel_file = format!("panels/{name}.tsx");
    if let Err(msg) = validate_panel_name(name) {
        return Err(PanelDiagnostic {
            panel_name: name.to_string(),
            file_name: rel_file,
            severity: DiagnosticSeverity::Error,
            code: "INVALID_PANEL_NAME".to_string(),
            message: msg,
        });
    }
    let panel_path = workspace_dir.join("panels").join(format!("{name}.tsx"));
    let raw_source = fs::read_to_string(&panel_path).map_err(|e| PanelDiagnostic {
        panel_name: name.to_string(),
        file_name: rel_file.clone(),
        severity: DiagnosticSeverity::Error,
        code: "PANEL_NOT_FOUND".to_string(),
        message: format!("Panel file `{rel_file}` could not be read: {e}"),
    })?;

    let meta = extract_panel_meta(name, &rel_file, &raw_source);
    let mut diags: Vec<PanelDiagnostic> = Vec::new();

    if !raw_source.contains("export default") {
        diags.push(PanelDiagnostic {
            panel_name: name.to_string(),
            file_name: rel_file.clone(),
            severity: DiagnosticSeverity::Error,
            code: "MISSING_DEFAULT_EXPORT".to_string(),
            message: format!(
                "Workspace Panel `{rel_file}` must have `export default function Panel(ctx)`"
            ),
        });
    }

    let known_conns: HashSet<&str> = connections
        .connections
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    for conn_name in &meta.connections {
        if !known_conns.contains(conn_name.as_str()) {
            diags.push(PanelDiagnostic {
                panel_name: name.to_string(),
                file_name: rel_file.clone(),
                severity: DiagnosticSeverity::Error,
                code: "UNKNOWN_PANEL_CONNECTION".to_string(),
                message: format!(
                    "Workspace Panel `{name}` declares unknown connection `{conn_name}` (not in config/connections.yaml)"
                ),
            });
        }
    }

    for host in &meta.allowed_hosts {
        if let Err(e) = parse_host_pattern(host) {
            diags.push(PanelDiagnostic {
                panel_name: name.to_string(),
                file_name: rel_file.clone(),
                severity: DiagnosticSeverity::Error,
                code: "INVALID_PANEL_HOST".to_string(),
                message: format!("Workspace Panel `{name}` invalid allowedHosts `{host}`: {e}"),
            });
        }
    }

    let canon_ws = fs::canonicalize(workspace_dir).map_err(|e| PanelDiagnostic {
        panel_name: name.to_string(),
        file_name: rel_file.clone(),
        severity: DiagnosticSeverity::Error,
        code: "INVALID_WORKSPACE".to_string(),
        message: e.to_string(),
    })?;
    let canon_entry = fs::canonicalize(&panel_path).map_err(|e| PanelDiagnostic {
        panel_name: name.to_string(),
        file_name: rel_file.clone(),
        severity: DiagnosticSeverity::Error,
        code: "PANEL_NOT_FOUND".to_string(),
        message: e.to_string(),
    })?;
    if !canon_entry.starts_with(&canon_ws) {
        return Err(PanelDiagnostic {
            panel_name: name.to_string(),
            file_name: rel_file,
            severity: DiagnosticSeverity::Error,
            code: "PANEL_OUTSIDE_WORKSPACE".to_string(),
            message: "Panel path resolves outside workspace root".to_string(),
        });
    }

    let mut visiting = Vec::new();
    let mut visited = HashMap::new();
    let mut edges = HashMap::new();
    let mut used_std = HashSet::new();
    let mut all_tags = BTreeSet::new();

    if let Err((code, message)) = walk_panel_module(
        name,
        &canon_ws,
        &canon_entry,
        &mut visiting,
        &mut visited,
        &mut edges,
        &mut used_std,
        &mut all_tags,
    ) {
        diags.push(PanelDiagnostic {
            panel_name: name.to_string(),
            file_name: rel_file.clone(),
            severity: DiagnosticSeverity::Error,
            code,
            message,
        });
    }

    for bad in DISALLOWED_PANEL_JSX_TAGS {
        if all_tags.contains(*bad) {
            diags.push(PanelDiagnostic {
                panel_name: name.to_string(),
                file_name: rel_file.clone(),
                severity: DiagnosticSeverity::Error,
                code: "PANEL_DISALLOWED_COMPONENT".to_string(),
                message: format!(
                    "Workspace Panel `{name}` uses disallowed component `<{bad}>`; panels are confined to the right column without WebView, modal Dialog/Sheet/Overlay, or Video"
                ),
            });
        }
    }

    let modules = visited
        .into_iter()
        .map(|(p, js)| (p.to_string_lossy().to_string(), js))
        .collect();

    Ok((
        PanelBundleSpec {
            meta,
            entry_id: canon_entry.to_string_lossy().to_string(),
            modules,
            edges,
            used_std,
            raw_source,
        },
        diags,
    ))
}

/// Discovers, sorts, compiles, and validates all `panels/*.tsx` files in a workspace.
pub fn discover_workspace_panels(
    workspace_dir: &Path,
    connections: &ConnectionsYamlFile,
) -> (Vec<PanelBundleSpec>, Vec<PanelDiagnostic>) {
    let panels_dir = workspace_dir.join("panels");
    if !panels_dir.is_dir() {
        return (Vec::new(), Vec::new());
    }

    let Ok(entries) = fs::read_dir(&panels_dir) else {
        return (Vec::new(), Vec::new());
    };

    let mut names: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(fname) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !fname.ends_with(".tsx") || fname.starts_with('_') || fname.ends_with(".d.ts") {
            continue;
        }
        let stem = fname.trim_end_matches(".tsx");
        if validate_panel_name(stem).is_ok() {
            names.push(stem.to_string());
        }
    }
    names.sort();

    let mut bundles = Vec::new();
    let mut diagnostics = Vec::new();

    for name in names {
        match load_single_panel_bundle(workspace_dir, &name, connections) {
            Ok((bundle, diags)) => {
                diagnostics.extend(diags);
                bundles.push(bundle);
            }
            Err(d) => diagnostics.push(d),
        }
    }

    bundles.sort_by(|a, b| {
        a.meta
            .order
            .cmp(&b.meta.order)
            .then_with(|| a.meta.name.cmp(&b.meta.name))
    });
    (bundles, diagnostics)
}

/// Validates all `panels/*.tsx` files inside `workspace_dir`.
pub fn validate_workspace_panels(
    workspace_dir: &Path,
    connections: &ConnectionsYamlFile,
) -> Vec<PanelDiagnostic> {
    discover_workspace_panels(workspace_dir, connections).1
}

/// Starter `.tsx` template created from the Studio "+ New Starter Panel" button.
pub fn starter_panel_template(title: &str) -> String {
    let clean_title = if title.trim().is_empty() {
        "Workspace Companion"
    } else {
        title.trim()
    };
    let escaped_title = serde_json::to_string(clean_title).unwrap_or_else(|_| "\"Workspace Companion\"".into());
    format!(
        r#"import {{ resource, signal, Text, View }} from "nsh";
import {{ Badge, Button, Card, colors, Field, Input, Separator, Stat }} from "marklet:ui";

export const panel: PanelMeta = {{
  title: {escaped_title},
  icon: "panel-right",
  order: 1,
  defaultWidth: 340,
  connections: [],
}};

export default function CompanionPanel(ctx: PanelCtx) {{
  const noteDraft = signal("");
  const savedNote = signal<string | null>(null);
  const runsCount = signal<number>(0);

  const loadSummary = async () => {{
    const [note, runs] = await Promise.all([
      ctx.kv.get<string>("companion_note", {{ scope: "workspace" }}),
      ctx.runs.list({{ limit: 5 }}),
    ]);
    savedNote.set(note);
    if (note && !noteDraft()) noteDraft.set(note);
    runsCount.set(runs.length);
  }};

  void loadSummary();
  ctx.onRunEvent(() => {{
    void loadSummary();
  }});

  const workflows = resource(async () => ctx.workflows.list());

  return (
    <View style={{{{ gap: 14 }}}}>
      <View style={{{{ flexDirection: "row", gap: 8 }}}}>
        <Stat
          label="Recent Runs"
          value={{String(runsCount())}}
          hint={{ctx.workbench.activeSection() || "overview"}}
        />
        <Stat
          label="Selected Workflow"
          value={{ctx.workbench.selectedWorkflow() ?? "—"}}
          hint={{ctx.workbench.selectedRun() ? "Run active" : "No active run"}}
        />
      </View>

      <Card title="Workspace Scratch Note (ctx.kv)">
        <View style={{{{ gap: 8 }}}}>
          <Field label="Shared Note (workspace scope)">
            <Input
              testID="starter-panel-note-input"
              value={{noteDraft()}}
              placeholder="Write a quick note shared with tools..."
              onChange={{(v) => noteDraft.set(v)}}
            />
          </Field>
          <View style={{{{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}}}>
            <Text testID="starter-panel-saved-note" style={{{{ fontSize: 12, color: colors.muted, flex: 1 }}}}>
              {{savedNote() ? `Saved: ${{savedNote()}}` : "Not persisted yet"}}
            </Text>
            <Button
              testID="starter-panel-save-note-btn"
              size="sm"
              variant="primary"
              label="Save Note"
              onPress={{async () => {{
                await ctx.kv.set("companion_note", noteDraft(), {{ ttl: "7d", scope: "workspace" }});
                savedNote.set(noteDraft());
              }}}}
            />
          </View>
        </View>
      </Card>

      <Separator />

      <Card title="Workflows (Click to Run)">
        <View style={{{{ gap: 6 }}}}>
          <If when={{Boolean(workflows()?.length)}} else={{<Text style={{{{ fontSize: 12.5, color: colors.faint }}}}>No workflows yet.</Text>}}>
            <Each of={{workflows() ?? []}} key={{(w) => w.name}}>
              {{(wf) => (
                <View
                  style={{{{
                    flexDirection: "row",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 8,
                    paddingVertical: 4,
                  }}}}
                >
                  <View style={{{{ flex: 1, minWidth: 0 }}}}>
                    <Text style={{{{ fontSize: 13, fontWeight: "500", color: colors.text }}}}>
                      {{wf().title || wf().name}}
                    </Text>
                  </View>
                  <Badge variant="info" label="Run" />
                  <Button
                    size="sm"
                    variant="ghost"
                    label="Trigger"
                    onPress={{async () => {{
                      const started = await ctx.workflows.run(wf().name, {{}});
                      ctx.workbench.openRun(started.traceId);
                    }}}}
                  />
                </View>
              )}}
            </Each>
          </If>
        </View>
      </Card>
    </View>
  );
}}
"#
    )
}
