use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::workflow::DiagnosticSeverity;

pub const ACTORS_YAML_REL_PATH: &str = "config/actors.yaml";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    #[default]
    User,
    System,
}

impl ActorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ActorKind::User => "user",
            ActorKind::System => "system",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Actor {
    #[serde(default)]
    pub kind: ActorKind,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default)]
    pub groups: Vec<String>,
}

impl Default for Actor {
    fn default() -> Self {
        Self::local()
    }
}

impl Actor {
    /// Default developer actor used by Studio, local CLI, API without explicit actor, and tests.
    pub fn local() -> Self {
        Self {
            kind: ActorKind::User,
            id: "local".to_string(),
            display_name: None,
            groups: Vec::new(),
        }
    }

    pub fn is_local(&self) -> bool {
        self.kind == ActorKind::User && self.id == "local"
    }

    pub fn qualified_id(&self) -> String {
        format!("{}:{}", self.kind.as_str(), self.id)
    }

    /// Derives the default runtime actor for a run origin and optional trigger source.
    pub fn default_for_origin(origin: &str, source: Option<&str>) -> Self {
        match origin.trim().to_ascii_lowercase().as_str() {
            "schedule" => Self {
                kind: ActorKind::System,
                id: "schedule".to_string(),
                display_name: None,
                groups: Vec::new(),
            },
            "file_watch" => Self {
                kind: ActorKind::System,
                id: prefixed_trigger_actor_id("file_watch", source),
                display_name: None,
                groups: Vec::new(),
            },
            "webhook" => Self {
                kind: ActorKind::System,
                id: prefixed_trigger_actor_id("webhook", source),
                display_name: None,
                groups: Vec::new(),
            },
            _ => Self::local(),
        }
    }

    /// Recomputes `self.groups` from `config/actors.yaml`.
    pub fn with_resolved_groups(mut self, actors_file: &ActorsYamlFile) -> Self {
        self.groups = resolve_actor_groups(&self, actors_file);
        self
    }
}

fn prefixed_trigger_actor_id(prefix: &str, source: Option<&str>) -> String {
    let raw = source.unwrap_or("").trim();
    if raw.is_empty() {
        return format!("{prefix}:default");
    }
    let prefix_colon = format!("{prefix}:");
    if let Some(rest) = raw.strip_prefix(&prefix_colon) {
        let trimmed = rest.trim();
        if trimmed.is_empty() {
            format!("{prefix}:default")
        } else {
            format!("{prefix}:{trimmed}")
        }
    } else {
        format!("{prefix}:{raw}")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActorsYamlFile {
    #[serde(default)]
    pub groups: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActorsConfigDiagnostic {
    pub severity: DiagnosticSeverity,
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

pub fn load_actors_yaml(workspace_dir: &Path) -> Result<ActorsYamlFile, String> {
    let path = workspace_dir.join(ACTORS_YAML_REL_PATH);
    if !path.exists() {
        return Ok(ActorsYamlFile::default());
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    parse_actors_yaml(&raw)
}

pub fn parse_actors_yaml(raw: &str) -> Result<ActorsYamlFile, String> {
    if raw.trim().is_empty() {
        return Ok(ActorsYamlFile::default());
    }
    crate::config::yaml_util::from_yaml_str::<ActorsYamlFile>(raw)
        .map_err(|e| format!("invalid {ACTORS_YAML_REL_PATH}: {e}"))
}

pub fn save_actors_yaml(workspace_dir: &Path, file: &ActorsYamlFile) -> Result<(), String> {
    let path = workspace_dir.join(ACTORS_YAML_REL_PATH);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    let yaml = crate::config::yaml_util::to_yaml_string(file)
        .map_err(|e| format!("failed to serialize {ACTORS_YAML_REL_PATH}: {e}"))?;
    std::fs::write(&path, yaml).map_err(|e| format!("failed to write {}: {e}", path.display()))
}

pub fn is_valid_actor_group_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

pub fn validate_actors_diagnostics(file: &ActorsYamlFile) -> Vec<ActorsConfigDiagnostic> {
    let mut diags = Vec::new();
    for (group_name, members) in &file.groups {
        if !is_valid_actor_group_name(group_name) {
            diags.push(ActorsConfigDiagnostic {
                severity: DiagnosticSeverity::Error,
                code: "INVALID_ACTORS_CONFIG".to_string(),
                message: format!(
                    "actor group name '{group_name}' must be 1..=64 characters of [A-Za-z0-9._-]"
                ),
                group: Some(group_name.clone()),
            });
        }
        let mut seen = BTreeSet::new();
        for member in members {
            let trimmed = member.trim();
            if trimmed.is_empty() || trimmed != member {
                diags.push(ActorsConfigDiagnostic {
                    severity: DiagnosticSeverity::Error,
                    code: "INVALID_ACTORS_CONFIG".to_string(),
                    message: format!(
                        "actor group '{group_name}' contains empty or untrimmed member '{member}'"
                    ),
                    group: Some(group_name.clone()),
                });
                continue;
            }
            if trimmed == "*" || trimmed.starts_with("group:") {
                diags.push(ActorsConfigDiagnostic {
                    severity: DiagnosticSeverity::Error,
                    code: "INVALID_ACTORS_CONFIG".to_string(),
                    message: format!(
                        "actor group '{group_name}' member '{member}' must be a bare user id or 'user:<id>' / 'system:<id>'"
                    ),
                    group: Some(group_name.clone()),
                });
                continue;
            }
            if let Some(rest) = trimmed
                .strip_prefix("user:")
                .or_else(|| trimmed.strip_prefix("system:"))
                && rest.trim().is_empty()
            {
                diags.push(ActorsConfigDiagnostic {
                    severity: DiagnosticSeverity::Error,
                    code: "INVALID_ACTORS_CONFIG".to_string(),
                    message: format!(
                        "actor group '{group_name}' member '{member}' is missing an actor id after the prefix"
                    ),
                    group: Some(group_name.clone()),
                });
                continue;
            }
            if !seen.insert(trimmed.to_string()) {
                diags.push(ActorsConfigDiagnostic {
                    severity: DiagnosticSeverity::Warning,
                    code: "DUPLICATE_ACTOR_GROUP_MEMBER".to_string(),
                    message: format!(
                        "actor group '{group_name}' lists member '{trimmed}' more than once"
                    ),
                    group: Some(group_name.clone()),
                });
            }
        }
    }
    diags
}

pub fn resolve_actor_groups(actor: &Actor, file: &ActorsYamlFile) -> Vec<String> {
    let qualified = actor.qualified_id();
    let mut out = Vec::new();
    for (group_name, members) in &file.groups {
        let matches = members.iter().any(|member| {
            let m = member.trim();
            if m == qualified {
                true
            } else if actor.kind == ActorKind::User && !m.starts_with("user:") && !m.starts_with("system:") {
                m == actor.id
            } else {
                false
            }
        });
        if matches {
            out.push(group_name.clone());
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllowedActorPattern<'a> {
    Wildcard,
    SystemWildcard,
    User(&'a str),
    System(&'a str),
    Group(&'a str),
}

pub fn parse_allowed_actor_entry(entry: &str) -> Result<AllowedActorPattern<'_>, String> {
    if entry != entry.trim() || entry.is_empty() {
        return Err(format!(
            "invalid allowed_actors entry '{entry}' (expected <user_id>, user:<id>, system:<id>, system:*, group:<name>, or *)"
        ));
    }
    if entry == "*" {
        return Ok(AllowedActorPattern::Wildcard);
    }
    if entry == "system:*" {
        return Ok(AllowedActorPattern::SystemWildcard);
    }
    if let Some(id) = entry.strip_prefix("user:") {
        if id.is_empty() || id.trim() != id {
            return Err(format!(
                "invalid allowed_actors entry '{entry}': user:<id> requires a non-empty id"
            ));
        }
        return Ok(AllowedActorPattern::User(id));
    }
    if let Some(id) = entry.strip_prefix("system:") {
        if id.is_empty() || id.trim() != id {
            return Err(format!(
                "invalid allowed_actors entry '{entry}': system:<id> requires a non-empty id"
            ));
        }
        return Ok(AllowedActorPattern::System(id));
    }
    if let Some(group_name) = entry.strip_prefix("group:") {
        if !is_valid_actor_group_name(group_name) {
            return Err(format!(
                "invalid allowed_actors entry '{entry}': group:<name> requires a valid group name"
            ));
        }
        return Ok(AllowedActorPattern::Group(group_name));
    }
    if entry.contains(':') {
        return Err(format!(
            "invalid allowed_actors entry '{entry}' (unknown prefix; expected user:<id>, system:<id>, group:<name>, system:*, or bare user id)"
        ));
    }
    Ok(AllowedActorPattern::User(entry))
}

/// Checks whether `actor` is permitted by `allowed_actors`.
///
/// Empty `allowed_actors` permits all actors, and `{ kind: "user", id: "local" }` is
/// always permitted for Studio / CLI / test ergonomics.
pub fn check_actor_allowed(allowed_actors: &[String], actor: &Actor) -> Result<(), String> {
    if allowed_actors.is_empty() || actor.is_local() {
        return Ok(());
    }
    for raw in allowed_actors {
        let Ok(pat) = parse_allowed_actor_entry(raw) else {
            continue;
        };
        let matched = match pat {
            AllowedActorPattern::Wildcard => true,
            AllowedActorPattern::SystemWildcard => actor.kind == ActorKind::System,
            AllowedActorPattern::User(id) => actor.kind == ActorKind::User && actor.id == id,
            AllowedActorPattern::System(id) => actor.kind == ActorKind::System && actor.id == id,
            AllowedActorPattern::Group(g) => actor.groups.iter().any(|ag| ag == g),
        };
        if matched {
            return Ok(());
        }
    }
    let groups_display = if actor.groups.is_empty() {
        "none".to_string()
    } else {
        actor.groups.join(", ")
    };
    Err(format!(
        "actor_not_allowed: actor '{}' (groups: {groups_display}) is not allowed by workflow allowed_actors [{}]",
        actor.qualified_id(),
        allowed_actors.join(", ")
    ))
}
