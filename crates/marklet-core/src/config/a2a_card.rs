use serde_json::{json, Value};

/// Metadata describing a single Published Workflow exposed as an A2A skill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCardSkill {
    pub id: String,
    pub name: String,
    pub description: String,
    pub can_pause_for_operator: bool,
    pub has_conversation: bool,
    pub input_schema: Value,
    pub output_schema: Value,
}

/// Canonical specification used to construct A2A v1.0 Agent Card JSON documents
/// across direct LAN gateway, Relay connector catalog upload, and CF/local Relay.
#[derive(Debug, Clone)]
pub struct AgentCardSpec<'a> {
    pub name: &'a str,
    pub description: &'a str,
    pub version: &'a str,
    pub url: Option<&'a str>,
    pub skills: &'a [AgentCardSkill],
}

/// Builds the canonical A2A Agent Card JSON payload for the given specification.
pub fn build_agent_card(spec: &AgentCardSpec<'_>) -> Value {
    let skills: Vec<Value> = spec
        .skills
        .iter()
        .map(|skill| {
            let mut tags = vec!["published".to_string()];
            if skill.can_pause_for_operator {
                tags.push("operator-gated".to_string());
            } else {
                tags.push("pause-free".to_string());
            }
            if skill.has_conversation {
                tags.push("conversational".to_string());
            }
            json!({
                "id": skill.id,
                "name": skill.name,
                "description": skill.description,
                "tags": tags,
                "inputModes": ["application/json", "text/plain"],
                "outputModes": ["application/json", "text/plain"],
                "inputSchema": skill.input_schema,
                "outputSchema": skill.output_schema
            })
        })
        .collect();

    let mut card = json!({
        "name": spec.name,
        "description": spec.description,
        "version": spec.version,
        "capabilities": {
            "streaming": true,
            "pushNotifications": false,
            "stateTransitionHistory": true
        },
        "defaultInputModes": ["application/json", "text/plain"],
        "defaultOutputModes": ["application/json", "text/plain"],
        "securitySchemes": {
            "agentJwt": {
                "type": "http",
                "scheme": "bearer",
                "bearerFormat": "JWT"
            },
            "staticBearer": {
                "type": "http",
                "scheme": "bearer"
            }
        },
        "security": [
            { "agentJwt": [] },
            { "staticBearer": [] }
        ],
        "skills": skills
    });

    if let Some(url) = spec.url.map(str::trim).filter(|u| !u.is_empty()) {
        rewrite_agent_card_url(&mut card, url);
    }

    card
}

/// Rewrites (or inserts) the canonical top-level `"url"` endpoint on an Agent Card JSON document.
pub fn rewrite_agent_card_url(card: &mut Value, url: impl Into<String>) {
    if let Some(obj) = card.as_object_mut() {
        obj.insert("url".to_string(), Value::String(url.into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_and_rewrite_agent_card_matches_a2a_schema() {
        let skills = vec![
            AgentCardSkill {
                id: "approve_flow".to_string(),
                name: "Approval Flow".to_string(),
                description: "Needs operator approval".to_string(),
                can_pause_for_operator: true,
                has_conversation: true,
                input_schema: json!({"type": "object"}),
                output_schema: json!({"type": "object"}),
            },
            AgentCardSkill {
                id: "echo".to_string(),
                name: "Echo".to_string(),
                description: "Fast".to_string(),
                can_pause_for_operator: false,
                has_conversation: false,
                input_schema: json!({"type": "object"}),
                output_schema: json!({"type": "string"}),
            },
        ];

        let mut card = build_agent_card(&AgentCardSpec {
            name: "Marklet Node",
            description: "Desc",
            version: "0.1.0",
            url: None,
            skills: &skills,
        });

        assert!(card.get("url").is_none());
        assert_eq!(card["capabilities"]["stateTransitionHistory"], true);
        assert_eq!(card["securitySchemes"]["agentJwt"]["bearerFormat"], "JWT");
        assert_eq!(
            card["skills"][0]["tags"],
            json!(["published", "operator-gated", "conversational"])
        );
        assert_eq!(
            card["skills"][1]["tags"],
            json!(["published", "pause-free"])
        );

        rewrite_agent_card_url(&mut card, "https://hub.example/relay/node-a/a2a");
        assert_eq!(card["url"], "https://hub.example/relay/node-a/a2a");
    }
}
