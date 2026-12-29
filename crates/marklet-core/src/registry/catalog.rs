use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;

use crate::config::connections::ConnectionConfig;
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::tools::{
    A2aPeerConfig, McpServerConfig, ToolConfig, ToolType, TsRuntime,
};
use crate::config::workflow::parse_approval_timeout;
use super::ports::{candidate_tool_defs, evolution_tool_kind, EvolutionToolKind};

use super::a2a::{A2aDiscoveredTool, A2aRegisteredToolKind};
use super::builtins::{builtin_tool_defs, BUILTIN_APPROVAL, BUILTIN_EVOLVE};
use super::connections::{derive_connection_tools, resolve_connection_secret_str, DerivedConnectionTool};
use super::is_read_only_http_method;
use super::mcp::McpDiscoveredTool;
use super::{ToolVisibility, UnifiedToolInfo, UnifiedToolSource};

/// Plain-data snapshot of live connected MCP tools and cached A2A peer skills.
#[derive(Debug, Clone, Default)]
pub struct DynamicToolOverlay {
    pub tools: Vec<DynamicToolMeta>,
}

/// Metadata extracted per dynamic MCP or A2A tool for synchronous static validation.
#[derive(Debug, Clone)]
pub struct DynamicToolMeta {
    pub name: String,
    pub output_schema: Option<Value>,
    pub require_approval: bool,
    pub side_effect: bool,
}

/// Derived static tool sets computed synchronously from `Built-in Tool`s, `tools.yaml`, and `Connection`s.
#[derive(Debug, Clone, Default)]
pub(crate) struct StaticToolCatalog {
    pub registered_tools: HashSet<String>,
    pub approval_gated_tools: HashSet<String>,
    pub unapproved_host_side_effect_tools: HashSet<String>,
    pub side_effect_tools: HashSet<String>,
    pub tool_output_schemas: HashMap<String, Value>,
}

#[derive(Clone)]
pub(super) enum ToolHandler {
    Bash(ToolConfig),
    Http(ToolConfig),
    Sql(ToolConfig),
    Ts(ToolConfig),
    ConnectionDerived(DerivedConnectionTool),
    Builtin {
        name: &'static str,
        parameters: Value,
    },
    Evolution(EvolutionToolKind),
    Mcp {
        server_name: String,
        tool_name: String,
        parameters: Value,
    },
    A2a {
        peer_name: String,
        kind: A2aRegisteredToolKind,
        parameters: Value,
    },
}

#[derive(Clone)]
pub(super) struct RegisteredTool {
    pub(super) info: UnifiedToolInfo,
    pub(super) visibility: ToolVisibility,
    pub(super) handler: ToolHandler,
}

impl RegisteredTool {
    pub(super) fn is_unapproved_host_side_effect(&self) -> bool {
        self.visibility != ToolVisibility::BuiltinWorkflowOnly
            && self.info.side_effect
            && !self.info.require_approval
            && matches!(
                self.info.source,
                UnifiedToolSource::Bash
                    | UnifiedToolSource::Ts {
                        runtime: TsRuntime::Host
                    }
            )
    }

    pub(super) fn is_side_effect(&self) -> bool {
        self.visibility != ToolVisibility::BuiltinWorkflowOnly
            && (self.info.require_approval
                || self.info.side_effect
                || matches!(
                    &self.handler,
                    ToolHandler::Http(cfg)
                        if cfg.connection.is_some()
                            && !is_read_only_http_method(
                                cfg.method.as_deref().unwrap_or("GET"),
                            )
                ))
    }
}

pub(crate) fn derive_static_tool_catalog(
    tools: &[ToolConfig],
    connections: &[ConnectionConfig],
) -> StaticToolCatalog {
    let registered = build_registered_map(tools, connections, Vec::new(), Vec::new());
    let mut catalog = StaticToolCatalog::default();
    for tool in registered.values() {
        if tool.visibility == ToolVisibility::BuiltinWorkflowOnly {
            continue;
        }
        catalog.registered_tools.insert(tool.info.name.clone());
        if tool.info.require_approval {
            catalog.approval_gated_tools.insert(tool.info.name.clone());
        }
        if tool.is_unapproved_host_side_effect() {
            catalog
                .unapproved_host_side_effect_tools
                .insert(tool.info.name.clone());
        }
        if tool.is_side_effect() {
            catalog.side_effect_tools.insert(tool.info.name.clone());
        }
        if let Some(schema) = &tool.info.output_schema {
            catalog
                .tool_output_schemas
                .insert(tool.info.name.clone(), schema.clone());
        }
    }
    catalog
}

fn qualify_external_tool_name(prefix: &str, raw_name: &str) -> String {
    let trimmed = raw_name.trim();
    if trimmed == "*" {
        return format!("{prefix}.*");
    }
    let dotted = format!("{prefix}.");
    if trimmed.starts_with(&dotted) {
        trimmed.to_string()
    } else {
        format!("{prefix}.{trimmed}")
    }
}

fn sanitize_a2a_segment(raw: &str) -> String {
    raw.trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn insert_a2a_skill_variants(set: &mut HashSet<String>, peer_name: &str, raw_skill: &str) {
    let trimmed = raw_skill.trim();
    if trimmed.is_empty() {
        return;
    }
    if trimmed == "*" {
        set.insert(format!("{peer_name}.*"));
        return;
    }
    let dotted = format!("{peer_name}.");
    let seg = trimmed.strip_prefix(&dotted).unwrap_or(trimmed);
    set.insert(format!("{peer_name}.{seg}"));
    let sanitized = sanitize_a2a_segment(seg);
    if !sanitized.is_empty() && sanitized != seg {
        set.insert(format!("{peer_name}.{sanitized}"));
    }
}

impl StaticToolCatalog {
    pub(crate) fn apply_static_external_configs(
        &mut self,
        mcp_servers: &[McpServerConfig],
        a2a_peers: &[A2aPeerConfig],
    ) {
        for server in mcp_servers {
            let server_name = server.name.trim();
            if server_name.is_empty() {
                continue;
            }
            for raw_tool in &server.require_approval_tools {
                let trimmed = raw_tool.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let qualified = qualify_external_tool_name(server_name, trimmed);
                self.approval_gated_tools.insert(qualified.clone());
                self.side_effect_tools.insert(qualified);
            }
            for (raw_key, schema) in &server.tool_output_schemas {
                let trimmed = raw_key.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let qualified = qualify_external_tool_name(server_name, trimmed);
                self.tool_output_schemas.insert(qualified, schema.clone());
            }
        }

        for peer in a2a_peers {
            let peer_name = peer.name.trim();
            if peer_name.is_empty() {
                continue;
            }
            let send_task = format!("{peer_name}.send_task");
            let get_task = format!("{peer_name}.get_task");
            let cancel_task = format!("{peer_name}.cancel_task");

            self.registered_tools.insert(send_task.clone());
            self.registered_tools.insert(get_task);
            self.registered_tools.insert(cancel_task.clone());

            self.side_effect_tools.insert(send_task);
            self.side_effect_tools.insert(cancel_task);

            for raw_skill in &peer.side_effect_skills {
                insert_a2a_skill_variants(&mut self.side_effect_tools, peer_name, raw_skill);
            }
            for raw_skill in &peer.require_approval_skills {
                insert_a2a_skill_variants(&mut self.approval_gated_tools, peer_name, raw_skill);
                insert_a2a_skill_variants(&mut self.side_effect_tools, peer_name, raw_skill);
            }
        }
    }

    pub(crate) fn apply_dynamic_overlay(&mut self, overlay: &DynamicToolOverlay) {
        for tool in &overlay.tools {
            self.registered_tools.insert(tool.name.clone());
            if tool.require_approval {
                self.approval_gated_tools.insert(tool.name.clone());
            }
            if tool.require_approval || tool.side_effect {
                self.side_effect_tools.insert(tool.name.clone());
            }
            if let Some(schema) = &tool.output_schema {
                self.tool_output_schemas
                    .insert(tool.name.clone(), schema.clone());
            }
        }
    }
}

fn tool_config_to_registered(tool: &ToolConfig) -> RegisteredTool {
    let (source, handler) = match tool.tool_type {
        ToolType::Bash => (UnifiedToolSource::Bash, ToolHandler::Bash(tool.clone())),
        ToolType::Http => (UnifiedToolSource::Http, ToolHandler::Http(tool.clone())),
        ToolType::Sql => (
            UnifiedToolSource::Sql {
                connection: tool.connection.clone().unwrap_or_default(),
            },
            ToolHandler::Sql(tool.clone()),
        ),
        ToolType::Ts => (
            UnifiedToolSource::Ts {
                runtime: tool.runtime.unwrap_or_default(),
            },
            ToolHandler::Ts(tool.clone()),
        ),
    };
    RegisteredTool {
        info: UnifiedToolInfo {
            name: tool.name.clone(),
            display_name: tool.display_name.clone(),
            source,
            description: tool.description.clone(),
            parameters: tool.effective_parameters(),
            output_schema: tool.output_schema.clone(),
            require_approval: tool.require_approval,
            side_effect: tool.side_effect,
            approval_timeout_ms: tool
                .approval_timeout
                .as_deref()
                .and_then(|s| parse_approval_timeout(s).ok())
                .map(|(_, ms)| ms),
            timeout_ms: tool.timeout_ms,
            max_output_chars: tool.max_output_chars,
        },
        visibility: ToolVisibility::AllWorkflows,
        handler,
    }
}

pub(super) fn build_registered_map(
    tools: &[ToolConfig],
    connections: &[ConnectionConfig],
    discovered: Vec<McpDiscoveredTool>,
    a2a_discovered: Vec<(String, A2aDiscoveredTool)>,
) -> BTreeMap<String, RegisteredTool> {
    let mut next = BTreeMap::new();
    for tool in tools {
        next.insert(tool.name.clone(), tool_config_to_registered(tool));
    }
    for derived in derive_connection_tools(connections) {
        let info = UnifiedToolInfo {
            name: derived.name.clone(),
            display_name: None,
            source: UnifiedToolSource::Connection {
                connection: derived.connection.name.clone(),
                kind: derived.connection.kind,
            },
            description: derived.description.clone(),
            parameters: derived.parameters.clone(),
            output_schema: None,
            require_approval: derived.require_approval,
            side_effect: derived.side_effect,
            approval_timeout_ms: None,
            timeout_ms: derived.timeout_ms,
            max_output_chars: derived.max_output_chars,
        };
        next.insert(
            derived.name.clone(),
            RegisteredTool {
                info,
                visibility: ToolVisibility::AllWorkflows,
                handler: ToolHandler::ConnectionDerived(derived),
            },
        );
    }
    for mcp_tool in discovered {
        let info = UnifiedToolInfo {
            name: mcp_tool.qualified_name.clone(),
            display_name: None,
            source: UnifiedToolSource::Mcp {
                server: mcp_tool.server_name.clone(),
            },
            description: mcp_tool.description,
            parameters: mcp_tool.parameters.clone(),
            output_schema: mcp_tool.output_schema.clone(),
            require_approval: mcp_tool.require_approval,
            side_effect: false,
            approval_timeout_ms: None,
            timeout_ms: mcp_tool.timeout_ms,
            max_output_chars: mcp_tool.max_output_chars,
        };
        let handler = ToolHandler::Mcp {
            server_name: mcp_tool.server_name,
            tool_name: mcp_tool.tool_name,
            parameters: mcp_tool.parameters,
        };
        next.insert(
            mcp_tool.qualified_name,
            RegisteredTool {
                info,
                visibility: ToolVisibility::AllWorkflows,
                handler,
            },
        );
    }
    for (peer_name, a2a_tool) in a2a_discovered {
        let info = UnifiedToolInfo {
            name: a2a_tool.tool_name.clone(),
            display_name: None,
            source: UnifiedToolSource::A2a {
                peer: peer_name.clone(),
            },
            description: a2a_tool.description,
            parameters: a2a_tool.parameters_schema.clone(),
            output_schema: a2a_tool.output_schema,
            require_approval: a2a_tool.requires_approval,
            side_effect: a2a_tool.side_effect,
            approval_timeout_ms: None,
            timeout_ms: a2a_tool.timeout_ms,
            max_output_chars: a2a_tool.max_output_chars,
        };
        let handler = ToolHandler::A2a {
            peer_name,
            kind: a2a_tool.kind,
            parameters: a2a_tool.parameters_schema,
        };
        next.insert(
            a2a_tool.tool_name,
            RegisteredTool {
                info,
                visibility: ToolVisibility::AllWorkflows,
                handler,
            },
        );
    }
    for def in builtin_tool_defs() {
        let info = UnifiedToolInfo {
            name: def.name.to_string(),
            display_name: None,
            source: UnifiedToolSource::Builtin,
            description: def.description.to_string(),
            parameters: def.parameters.clone(),
            output_schema: None,
            require_approval: false,
            side_effect: def.side_effect,
            approval_timeout_ms: None,
            timeout_ms: def.timeout_ms,
            max_output_chars: def.max_output_chars,
        };
        let (visibility, handler) = match def.name {
            BUILTIN_EVOLVE => (
                ToolVisibility::UserWorkflowOnly,
                ToolHandler::Evolution(EvolutionToolKind::BuiltinEvolve),
            ),
            BUILTIN_APPROVAL => (
                ToolVisibility::UserWorkflowOnly,
                ToolHandler::Evolution(EvolutionToolKind::BuiltinApproval),
            ),
            _ => (
                ToolVisibility::AllWorkflows,
                ToolHandler::Builtin {
                    name: def.name,
                    parameters: def.parameters,
                },
            ),
        };
        next.insert(
            def.name.to_string(),
            RegisteredTool {
                info,
                visibility,
                handler,
            },
        );
    }
    for info in candidate_tool_defs() {
        if let Some(kind) = evolution_tool_kind(&info.name) {
            let name = info.name.clone();
            next.insert(
                name,
                RegisteredTool {
                    info,
                    visibility: ToolVisibility::BuiltinWorkflowOnly,
                    handler: ToolHandler::Evolution(kind),
                },
            );
        }
    }
    next
}

pub fn register_connection_secrets(
    connections: &[ConnectionConfig],
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) {
    for conn in connections {
        if let Some(base) = &conn.base_url {
            let _ = resolve_connection_secret_str(base, resolver, redactor);
        }
        if let Some(url) = &conn.url {
            let _ = resolve_connection_secret_str(url, resolver, redactor);
        }
        if let Some(root) = &conn.root {
            let _ = resolve_connection_secret_str(root, resolver, redactor);
        }
        for v in conn.headers.values() {
            let _ = resolve_connection_secret_str(v, resolver, redactor);
        }
    }
}
