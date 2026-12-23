use std::collections::BTreeMap;

use serde_json::{json, Value};

/// Returns all built-in Marklet YAML/Frontmatter JSON Schemas keyed by canonical filename.
pub fn builtin_config_schemas() -> BTreeMap<&'static str, Value> {
    let mut map = BTreeMap::new();
    map.insert("workspace.schema.json", workspace_schema());
    map.insert("models.schema.json", models_schema());
    map.insert("connections.schema.json", connections_schema());
    map.insert("tools.schema.json", tools_schema());
    map.insert(
        "workflow-frontmatter.schema.json",
        workflow_frontmatter_schema(),
    );
    map
}

/// Looks up one built-in schema by short name (`workspace`, `models`, `connections`, `tools`, `workflow`)
/// or full filename (`*.schema.json`).
pub fn get_config_schema(target: &str) -> Option<(&'static str, Value)> {
    let norm = target.trim().to_ascii_lowercase();
    let key = match norm.as_str() {
        "workspace" | "workspace.yaml" | "workspace.schema.json" => "workspace.schema.json",
        "models" | "models.yaml" | "models.schema.json" => "models.schema.json",
        "connections" | "connections.yaml" | "connections.schema.json" => {
            "connections.schema.json"
        }
        "tools" | "tools.yaml" | "tools.schema.json" => "tools.schema.json",
        "workflow" | "workflow-frontmatter" | "workflow-frontmatter.schema.json" => {
            "workflow-frontmatter.schema.json"
        }
        _ => return None,
    };
    builtin_config_schemas()
        .remove(key)
        .map(|schema| (key, schema))
}

fn duration_pattern() -> Value {
    json!({
        "type": "string",
        "pattern": "^[0-9]+\\s*(ms|s|m|h|d)$"
    })
}

fn workspace_schema() -> Value {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "https://marklet.dev/schemas/workspace.schema.json",
        "title": "Marklet workspace.yaml",
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "timezone": {
                "type": "string",
                "description": "IANA timezone name (e.g. Asia/Shanghai, UTC)"
            },
            "token_budget": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "enabled": { "type": "boolean" },
                    "window": { "type": "string", "description": "Window duration (<N>m, <N>h, <N>d)" },
                    "max_tokens": { "type": "integer", "minimum": 1 },
                    "max_run_tokens": { "type": "integer", "minimum": 1 }
                }
            },
            "kv_cache": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "backend": { "type": "string", "enum": ["sqlite", "redis"] },
                    "redis_url": { "type": "string" },
                    "key_prefix": { "type": "string" }
                }
            },
            "web_search": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "provider": { "type": "string", "enum": ["tavily", "brave", "serper", "searxng"] },
                    "api_key": { "type": "string" },
                    "base_url": { "type": "string" },
                    "max_results": { "type": "integer", "minimum": 1, "maximum": 10 }
                }
            }
        }
    })
}

fn models_schema() -> Value {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "https://marklet.dev/schemas/models.schema.json",
        "title": "Marklet models.yaml",
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "default_model": { "type": "string" },
            "models": {
                "type": "array",
                "items": {
                    "type": "object",
                    "required": ["name", "model"],
                    "properties": {
                        "name": { "type": "string", "minLength": 1 },
                        "kind": { "type": "string", "enum": ["chat", "embedding"] },
                        "provider": {
                            "type": "string",
                            "enum": ["openai", "anthropic", "gemini", "ollama", "deepseek", "cohere", "groq", "openai_compatible"]
                        },
                        "model": { "type": "string", "minLength": 1 },
                        "base_url": { "type": "string" },
                        "api_key": { "type": "string" },
                        "structured_output": { "type": "string", "enum": ["auto", "native", "prompt"] },
                        "max_tokens": { "type": "integer", "minimum": 1 },
                        "context_window": { "type": "integer", "minimum": 1024, "maximum": 10000000 },
                        "timeout_ms": { "type": "integer", "minimum": 100 },
                        "input_cost_per_1m": { "type": "number", "minimum": 0 },
                        "output_cost_per_1m": { "type": "number", "minimum": 0 },
                        "pricing_currency": { "type": "string", "enum": ["USD", "CNY"] }
                    }
                }
            }
        }
    })
}

fn connections_schema() -> Value {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "https://marklet.dev/schemas/connections.schema.json",
        "title": "Marklet config/connections.yaml",
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "connections": {
                "type": "array",
                "items": {
                    "type": "object",
                    "required": ["name", "kind"],
                    "properties": {
                        "name": { "type": "string", "pattern": "^[a-z0-9_.-]+$" },
                        "kind": { "type": "string", "enum": ["http", "sql", "files", "knowledge"] },
                        "access": { "type": "string", "enum": ["read", "read_write"] },
                        "require_approval_writes": { "type": "boolean" },
                        "allow_unapproved_delete": { "type": "boolean" },
                        "description": { "type": "string" },
                        "base_url": { "type": "string" },
                        "headers": {
                            "type": "object",
                            "additionalProperties": { "type": "string" }
                        },
                        "allowed_methods": {
                            "type": "array",
                            "items": { "type": "string" }
                        },
                        "driver": { "type": "string", "enum": ["postgres", "mysql", "sqlite"] },
                        "url": { "type": "string" },
                        "root": { "type": "string" },
                        "include": { "type": "array", "items": { "type": "string" } },
                        "exclude": { "type": "array", "items": { "type": "string" } },
                        "timeout_ms": { "type": "integer", "minimum": 100 },
                        "max_rows": { "type": "integer", "minimum": 1 },
                        "max_response_bytes": { "type": "integer", "minimum": 1 },
                        "adhoc": {
                            "type": "object",
                            "properties": {
                                "enabled": { "type": "boolean" },
                                "schema_hints": { "type": "string" }
                            }
                        }
                    }
                }
            }
        }
    })
}

fn tool_item_schema() -> Value {
    let mut props = serde_json::Map::new();
    props.insert("name".into(), json!({ "type": "string", "pattern": "^[a-z0-9_.-]+$" }));
    props.insert("display_name".into(), json!({ "type": "string" }));
    props.insert("type".into(), json!({ "type": "string", "enum": ["bash", "http", "ts", "sql"] }));
    props.insert("description".into(), json!({ "type": "string" }));
    props.insert("command".into(), json!({ "type": "string" }));
    props.insert("args".into(), json!({ "type": "array", "items": { "type": "string" } }));
    props.insert("requires_bins".into(), json!({ "type": "array", "items": { "type": "string", "minLength": 1 } }));
    props.insert("cwd".into(), json!({ "type": "string" }));
    props.insert("runtime".into(), json!({ "type": "string", "enum": ["sandbox", "host"] }));
    props.insert("script".into(), json!({ "type": "string" }));
    props.insert("code".into(), json!({ "type": "string" }));
    props.insert("env".into(), json!({ "type": "object", "additionalProperties": { "type": "string" } }));
    props.insert("allowed_hosts".into(), json!({ "type": "array", "items": { "type": "string" } }));
    props.insert("url".into(), json!({ "type": "string" }));
    props.insert("method".into(), json!({ "type": "string" }));
    props.insert("headers".into(), json!({ "type": "object", "additionalProperties": { "type": "string" } }));
    props.insert("body".into(), json!({}));
    props.insert(
        "pagination".into(),
        json!({
            "type": "object",
            "required": ["strategy"],
            "properties": {
                "strategy": { "type": "string", "enum": ["page", "offset", "cursor", "next_url"] },
                "items_path": { "type": "string" },
                "max_pages": { "type": "integer", "minimum": 1, "maximum": 100 },
                "page_param": { "type": "string" },
                "start_page": { "type": "integer", "minimum": 0 },
                "per_page_param": { "type": "string" },
                "per_page": { "type": "integer", "minimum": 1 },
                "offset_param": { "type": "string" },
                "limit_param": { "type": "string" },
                "limit": { "type": "integer", "minimum": 1 },
                "cursor_param": { "type": "string" },
                "next_cursor_path": { "type": "string" },
                "next_url_path": { "type": "string" }
            }
        }),
    );
    props.insert(
        "poll".into(),
        json!({
            "type": "object",
            "required": ["until_path"],
            "properties": {
                "until_path": { "type": "string", "minLength": 1 },
                "equals": {},
                "in_values": { "type": "array" },
                "fail_in_values": { "type": "array" },
                "interval_ms": { "type": "integer", "minimum": 50, "maximum": 60000 },
                "max_attempts": { "type": "integer", "minimum": 1, "maximum": 120 }
            }
        }),
    );
    props.insert("connection".into(), json!({ "type": "string" }));
    props.insert("connections".into(), json!({ "type": "array", "items": { "type": "string" } }));
    props.insert("query".into(), json!({ "type": "string" }));
    props.insert("timeout_ms".into(), json!({ "type": "integer", "minimum": 100 }));
    props.insert("max_output_chars".into(), json!({ "type": "integer", "minimum": 1 }));
    props.insert("require_approval".into(), json!({ "type": "boolean" }));
    props.insert("side_effect".into(), json!({ "type": "boolean" }));
    props.insert("approval_timeout".into(), duration_pattern());
    props.insert("parameters".into(), json!({ "type": "object" }));
    props.insert("output_schema".into(), json!({ "type": "object" }));
    json!({
        "type": "object",
        "required": ["name", "type", "description"],
        "properties": Value::Object(props)
    })
}

fn mcp_server_item_schema() -> Value {
    json!({
        "type": "object",
        "required": ["name", "transport"],
        "properties": {
            "name": { "type": "string", "pattern": "^[a-z0-9_.-]+$" },
            "transport": { "type": "string", "enum": ["stdio", "streamable_http"] },
            "command": { "type": "string" },
            "args": { "type": "array", "items": { "type": "string" } },
            "cwd": { "type": "string" },
            "env": { "type": "object", "additionalProperties": { "type": "string" } },
            "url": { "type": "string" },
            "headers": { "type": "object", "additionalProperties": { "type": "string" } },
            "require_approval_tools": { "type": "array", "items": { "type": "string" } },
            "tool_output_schemas": { "type": "object", "additionalProperties": { "type": "object" } },
            "timeout_ms": { "type": "integer", "minimum": 100 },
            "max_output_chars": { "type": "integer", "minimum": 1 },
            "refresh_interval_secs": { "type": "integer", "minimum": 0 }
        }
    })
}

fn a2a_peer_item_schema() -> Value {
    json!({
        "type": "object",
        "required": ["name"],
        "properties": {
            "name": { "type": "string", "pattern": "^[a-z0-9_.-]+$" },
            "agent_id": { "type": "string" },
            "hub_url": { "type": "string" },
            "url": { "type": "string" },
            "auth_token": { "type": "string" },
            "require_approval_skills": { "type": "array", "items": { "type": "string" } },
            "side_effect_skills": { "type": "array", "items": { "type": "string" } },
            "timeout_ms": { "type": "integer", "minimum": 1000, "maximum": 300000 },
            "max_output_chars": { "type": "integer", "minimum": 1 },
            "refresh_interval_secs": { "type": "integer", "minimum": 0 }
        }
    })
}

fn tools_schema() -> Value {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "https://marklet.dev/schemas/tools.schema.json",
        "title": "Marklet config/tools.yaml",
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "sandbox_network": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "allowed_hosts": {
                        "type": "array",
                        "items": { "type": "string" }
                    }
                }
            },
            "tools": {
                "type": "array",
                "items": tool_item_schema()
            },
            "mcp_servers": {
                "type": "array",
                "items": mcp_server_item_schema()
            },
            "a2a_peers": {
                "type": "array",
                "items": a2a_peer_item_schema()
            }
        }
    })
}

fn workflow_step_item_schema() -> Value {
    let mut props = serde_json::Map::new();
    props.insert("id".into(), json!({ "type": "string", "minLength": 1 }));
    props.insert("title".into(), json!({ "type": "string" }));
    props.insert("type".into(), json!({ "type": "string", "enum": ["tool", "llm", "branch", "workflow", "input", "end"] }));
    props.insert("tool".into(), json!({ "type": "string" }));
    props.insert("workflow".into(), json!({ "type": "string" }));
    props.insert("args".into(), json!({ "type": "object" }));
    props.insert("model".into(), json!({ "type": "string" }));
    props.insert("temperature".into(), json!({ "type": "number" }));
    props.insert("citations".into(), json!({ "type": "string", "enum": ["required", "optional"] }));
    props.insert("tools".into(), json!({ "type": "array", "items": { "type": "string" } }));
    props.insert("workflows".into(), json!({ "type": "array", "items": { "type": "string" } }));
    props.insert("images".into(), json!({ "type": "array", "items": { "type": "string" } }));
    props.insert("output_schema".into(), json!({ "type": "object" }));
    props.insert("form_schema".into(), json!({ "type": "object" }));
    props.insert("on".into(), json!({ "type": "string" }));
    props.insert("cases".into(), json!({ "type": "object", "additionalProperties": { "type": "string" } }));
    props.insert(
        "rules".into(),
        json!({
            "type": "array",
            "items": {
                "type": "object",
                "required": ["when", "to"],
                "properties": {
                    "when": { "type": "string", "minLength": 1 },
                    "to": { "type": "string", "minLength": 1 }
                }
            }
        }),
    );
    props.insert("default".into(), json!({ "type": "string" }));
    props.insert("transform".into(), json!({ "type": "string" }));
    props.insert("foreach".into(), json!({ "type": "string" }));
    props.insert("item_var".into(), json!({ "type": "string" }));
    props.insert("concurrency".into(), json!({ "type": "integer", "minimum": 1, "maximum": 16 }));
    props.insert("parallel".into(), json!({ "type": "string" }));
    props.insert("checkpoint_key".into(), json!({ "type": "string" }));
    props.insert(
        "retry".into(),
        json!({
            "oneOf": [
                { "type": "integer", "minimum": 1, "maximum": 10 },
                {
                    "type": "object",
                    "properties": {
                        "max_attempts": { "type": "integer", "minimum": 1, "maximum": 10 },
                        "backoff": duration_pattern()
                    }
                }
            ]
        }),
    );
    props.insert("timeout".into(), duration_pattern());
    props.insert("on_error".into(), json!({ "type": "string" }));
    props.insert("max_visits".into(), json!({ "type": "integer", "minimum": 1 }));
    props.insert("on_limit".into(), json!({ "type": "string" }));
    props.insert("set_state".into(), json!({ "type": "object" }));
    props.insert("terminal".into(), json!({ "type": "boolean" }));
    props.insert("append_context".into(), json!({ "type": "boolean" }));
    props.insert("next".into(), json!({ "type": "string" }));
    json!({
        "type": "object",
        "required": ["id", "type"],
        "properties": Value::Object(props)
    })
}

fn workflow_frontmatter_schema() -> Value {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "https://marklet.dev/schemas/workflow-frontmatter.schema.json",
        "title": "Marklet Workflow Frontmatter",
        "type": "object",
        "required": ["name"],
        "properties": {
            "name": { "type": "string", "minLength": 1 },
            "title": { "type": "string" },
            "description": { "type": "string" },
            "published": { "type": "boolean" },
            "model": { "type": "string" },
            "max_tool_steps": { "type": "integer", "minimum": 1 },
            "max_workflow_steps": { "type": "integer", "minimum": 1 },
            "max_depth": { "type": "integer", "minimum": 1 },
            "max_context_chars": { "type": "integer", "minimum": 1 },
            "timeout": duration_pattern(),
            "schedule": {},
            "token_budget": {
                "type": "object",
                "properties": {
                    "enabled": { "type": "boolean" },
                    "window": { "type": "string" },
                    "max_tokens": { "type": "integer", "minimum": 1 },
                    "max_run_tokens": { "type": "integer", "minimum": 1 }
                }
            },
            "triggers": { "type": "array", "items": { "type": "object" } },
            "allowed_actors": { "type": "array", "items": { "type": "string" } },
            "conversation": {
                "type": "object",
                "properties": {
                    "max_turns": { "type": "integer", "minimum": 1, "maximum": 50 },
                    "ttl": duration_pattern(),
                    "max_chars": { "type": "integer", "minimum": 500, "maximum": 100000 },
                    "compact": { "type": "boolean" }
                }
            },
            "input_schema": { "type": "object" },
            "output_schema": { "type": "object" },
            "images": { "type": "array", "items": { "type": "string" } },
            "steps": {
                "type": "array",
                "items": workflow_step_item_schema()
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::schema_cache::cached_validator;

    #[test]
    fn builtin_schemas_compile_and_validate_example_configs() {
        let schemas = builtin_config_schemas();
        assert_eq!(schemas.len(), 5);
        for (name, schema) in &schemas {
            cached_validator(schema)
                .unwrap_or_else(|e| panic!("schema `{name}` failed to compile: {e}"));
        }

        let tools_schema = schemas.get("tools.schema.json").unwrap();
        let tools_validator = cached_validator(tools_schema).unwrap();
        let sample_tools = json!({
            "tools": [
                {
                    "name": "list_issues",
                    "type": "http",
                    "description": "List paginated issues",
                    "url": "https://api.example.com/issues",
                    "pagination": {
                        "strategy": "next_url",
                        "max_pages": 5
                    }
                }
            ]
        });
        assert!(tools_validator.is_valid(&sample_tools));

        let wf_schema = schemas.get("workflow-frontmatter.schema.json").unwrap();
        let wf_validator = cached_validator(wf_schema).unwrap();
        let sample_wf = json!({
            "name": "triage",
            "steps": [
                {
                    "id": "fetch",
                    "type": "tool",
                    "tool": "list_issues",
                    "transform": "output.slice(0, 5)"
                },
                {
                    "id": "check",
                    "type": "branch",
                    "rules": [{ "when": "steps.fetch.output.length > 0", "to": "__end__" }],
                    "default": "__end__"
                }
            ]
        });
        assert!(wf_validator.is_valid(&sample_wf));
        assert!(get_config_schema("workflow").is_some());
        assert!(get_config_schema("tools.yaml").is_some());
        assert!(get_config_schema("unknown").is_none());
    }
}
