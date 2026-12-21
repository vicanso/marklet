use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

use chrono::Utc;
use sha2::{Digest, Sha256};

use crate::config::tools::{
    parse_tools_yaml, A2aPeerConfig, McpServerConfig, McpTransport, ToolConfig, ToolType,
    ToolsYamlFile, TsRuntime,
};
use crate::registry::ts_http::is_pattern_covered_by;
use crate::store::turso::TursoStore;

use super::candidate::{
    build_candidate_diffs, candidate_detail_from_stored, candidate_dir_path,
    collect_workspace_mutable_files, load_stored_candidate_checked,
};
use super::types::{
    CandidateDetail, CandidateStatus, EscalationItem, EscalationKind, EscalationReport,
};

pub fn compute_escalation_fingerprint(items: &[EscalationItem]) -> String {
    if items.is_empty() {
        return String::new();
    }
    let mut sorted = items.to_vec();
    sorted.sort();
    sorted.dedup();
    let mut hasher = Sha256::new();
    for item in &sorted {
        hasher.update(item.kind.as_str().as_bytes());
        hasher.update([0u8]);
        hasher.update(item.target.as_bytes());
        hasher.update([0u8]);
        hasher.update(item.detail.as_bytes());
        hasher.update([b'\n']);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub(crate) fn parse_tools_from_file_map_strict(
    files: &BTreeMap<String, String>,
) -> Result<ToolsYamlFile, String> {
    let mut merged = ToolsYamlFile::default();
    let mut tool_paths: Vec<&String> = files
        .keys()
        .filter(|p| {
            p.as_str() == "config/tools.yaml"
                || (p.starts_with("config/tools/") && p.ends_with(".yaml"))
        })
        .collect();
    tool_paths.sort();

    for path in tool_paths {
        let Some(raw) = files.get(path) else {
            continue;
        };
        let part = parse_tools_yaml(raw, path).map_err(|e| e.to_string())?;
        merged.tools.extend(part.tools);
        merged.mcp_servers.extend(part.mcp_servers);
        merged.a2a_peers.extend(part.a2a_peers);
        for host in part.sandbox_network.allowed_hosts {
            if !merged.sandbox_network.allowed_hosts.contains(&host) {
                merged.sandbox_network.allowed_hosts.push(host);
            }
        }
    }
    Ok(merged)
}

fn host_is_covered_by(candidate_host: &str, baseline_hosts: &[String]) -> bool {
    if baseline_hosts.is_empty() {
        return false;
    }
    match is_pattern_covered_by(candidate_host, baseline_hosts) {
        Ok(covered) => covered,
        Err(_) => baseline_hosts
            .iter()
            .any(|b| b.trim().eq_ignore_ascii_case(candidate_host.trim())),
    }
}

fn check_new_or_changed_env(
    items: &mut Vec<EscalationItem>,
    target: &str,
    base_env: Option<&BTreeMap<String, String>>,
    cand_env: &BTreeMap<String, String>,
) {
    for (k, v) in cand_env {
        let changed = match base_env {
            None => true,
            Some(prev) => prev.get(k) != Some(v),
        };
        if changed {
            items.push(EscalationItem {
                kind: EscalationKind::NewSecretEnvBinding,
                target: target.to_string(),
                detail: format!("Added or modified env binding `{k}` (`{v}`)"),
            });
        }
    }
}

pub fn detect_escalations_between_tools(
    base_tools: &ToolsYamlFile,
    cand_tools: &ToolsYamlFile,
) -> EscalationReport {
    let mut items = Vec::new();

    let base_tool_map: HashMap<&str, &ToolConfig> = base_tools
        .tools
        .iter()
        .map(|t| (t.name.as_str(), t))
        .collect();

    for cand in &cand_tools.tools {
        let cand_rt = cand.runtime.unwrap_or_default();
        match base_tool_map.get(cand.name.as_str()).copied() {
            None => {
                if cand.tool_type == ToolType::Bash
                    || (cand.tool_type == ToolType::Ts && cand_rt == TsRuntime::Host)
                {
                    items.push(EscalationItem {
                        kind: EscalationKind::NewHostOrBashTool,
                        target: cand.name.clone(),
                        detail: format!(
                            "Added new {} tool `{}`",
                            match cand.tool_type {
                                ToolType::Bash => "bash",
                                _ => "runtime: host ts",
                            },
                            cand.name
                        ),
                    });
                }
                check_new_or_changed_env(&mut items, &cand.name, None, &cand.env);

                if cand.tool_type == ToolType::Http && !cand.allowed_hosts.is_empty() {
                    for host in &cand.allowed_hosts {
                        if !host_is_covered_by(host, &base_tools.sandbox_network.allowed_hosts) {
                            items.push(EscalationItem {
                                kind: EscalationKind::SandboxAllowedHostsWidened,
                                target: cand.name.clone(),
                                detail: format!(
                                    "New HTTP tool `{}` allows host `{host}`",
                                    cand.name
                                ),
                            });
                        }
                    }
                } else if cand.tool_type == ToolType::Ts && !cand.allowed_hosts.is_empty() {
                    for host in &cand.allowed_hosts {
                        if !host_is_covered_by(host, &base_tools.sandbox_network.allowed_hosts) {
                            items.push(EscalationItem {
                                kind: EscalationKind::SandboxAllowedHostsWidened,
                                target: cand.name.clone(),
                                detail: format!(
                                    "New TS tool `{}` requests host `{host}` not in baseline sandbox_network.allowed_hosts",
                                    cand.name
                                ),
                            });
                        }
                    }
                }
            }
            Some(base) => {
                let base_rt = base.runtime.unwrap_or_default();
                let upgraded_to_host = cand.tool_type == ToolType::Ts
                    && cand_rt == TsRuntime::Host
                    && (base.tool_type != ToolType::Ts || base_rt != TsRuntime::Host);
                if upgraded_to_host {
                    items.push(EscalationItem {
                        kind: EscalationKind::RuntimeUpgradedToHost,
                        target: cand.name.clone(),
                        detail: format!(
                            "Tool `{}` upgraded to `runtime: host`",
                            cand.name
                        ),
                    });
                } else if cand.tool_type == ToolType::Bash && base.tool_type != ToolType::Bash {
                    items.push(EscalationItem {
                        kind: EscalationKind::NewHostOrBashTool,
                        target: cand.name.clone(),
                        detail: format!(
                            "Tool `{}` changed type to `bash`",
                            cand.name
                        ),
                    });
                }

                check_new_or_changed_env(&mut items, &cand.name, Some(&base.env), &cand.env);

                if base.require_approval && !cand.require_approval {
                    items.push(EscalationItem {
                        kind: EscalationKind::ApprovalGateRelaxed,
                        target: cand.name.clone(),
                        detail: format!(
                            "Tool `{}` relaxed `require_approval` from true to false",
                            cand.name
                        ),
                    });
                }
                if base.side_effect && !cand.side_effect {
                    items.push(EscalationItem {
                        kind: EscalationKind::SideEffectFlagRelaxed,
                        target: cand.name.clone(),
                        detail: format!(
                            "Tool `{}` relaxed `side_effect` from true to false",
                            cand.name
                        ),
                    });
                }

                // Check per-tool allowed_hosts widening
                if cand.tool_type == ToolType::Ts
                    && !base.allowed_hosts.is_empty()
                    && cand.allowed_hosts.is_empty()
                {
                    items.push(EscalationItem {
                        kind: EscalationKind::SandboxAllowedHostsWidened,
                        target: cand.name.clone(),
                        detail: format!(
                            "Tool `{}` cleared per-tool `allowed_hosts` (inherits full workspace allowlist)",
                            cand.name
                        ),
                    });
                } else if !cand.allowed_hosts.is_empty() {
                    let compare_against = if base.allowed_hosts.is_empty()
                        && base.tool_type == ToolType::Ts
                    {
                        &base_tools.sandbox_network.allowed_hosts
                    } else {
                        &base.allowed_hosts
                    };
                    for host in &cand.allowed_hosts {
                        if !host_is_covered_by(host, compare_against) {
                            items.push(EscalationItem {
                                kind: EscalationKind::SandboxAllowedHostsWidened,
                                target: cand.name.clone(),
                                detail: format!(
                                    "Tool `{}` widened `allowed_hosts` with `{host}`",
                                    cand.name
                                ),
                            });
                        }
                    }
                }
            }
        }
    }

    // Check workspace-level sandbox_network.allowed_hosts widening.
    for host in &cand_tools.sandbox_network.allowed_hosts {
        if !host_is_covered_by(host, &base_tools.sandbox_network.allowed_hosts) {
            items.push(EscalationItem {
                kind: EscalationKind::SandboxAllowedHostsWidened,
                target: "sandbox_network.allowed_hosts".to_string(),
                detail: format!(
                    "Workspace `sandbox_network.allowed_hosts` added uncovered host pattern `{host}`"
                ),
            });
        }
    }

    // Check MCP servers for stdio host command additions, env bindings, or relaxed approval gates.
    let base_mcp_map: HashMap<&str, &McpServerConfig> = base_tools
        .mcp_servers
        .iter()
        .map(|s| (s.name.as_str(), s))
        .collect();
    for cand_mcp in &cand_tools.mcp_servers {
        let target = format!("mcp:{}", cand_mcp.name);
        match base_mcp_map.get(cand_mcp.name.as_str()).copied() {
            None => {
                if cand_mcp.transport == McpTransport::Stdio {
                    items.push(EscalationItem {
                        kind: EscalationKind::NewHostOrBashTool,
                        target: target.clone(),
                        detail: format!("Added new stdio MCP server `{}`", cand_mcp.name),
                    });
                }
                check_new_or_changed_env(&mut items, &target, None, &cand_mcp.env);
            }
            Some(base_mcp) => {
                if cand_mcp.transport == McpTransport::Stdio
                    && (base_mcp.transport != McpTransport::Stdio
                        || base_mcp.command != cand_mcp.command
                        || base_mcp.args != cand_mcp.args)
                {
                    items.push(EscalationItem {
                        kind: EscalationKind::RuntimeUpgradedToHost,
                        target: target.clone(),
                        detail: format!(
                            "Modified stdio command/transport on MCP server `{}`",
                            cand_mcp.name
                        ),
                    });
                }
                check_new_or_changed_env(&mut items, &target, Some(&base_mcp.env), &cand_mcp.env);
                let cand_req: HashSet<&str> = cand_mcp
                    .require_approval_tools
                    .iter()
                    .map(String::as_str)
                    .collect();
                for prev_tool in &base_mcp.require_approval_tools {
                    if !cand_req.contains(prev_tool.as_str()) {
                        items.push(EscalationItem {
                            kind: EscalationKind::ApprovalGateRelaxed,
                            target: target.clone(),
                            detail: format!(
                                "MCP server `{}` removed `{prev_tool}` from `require_approval_tools`",
                                cand_mcp.name
                            ),
                        });
                    }
                }
            }
        }
    }

    // Check A2A peers for relaxed approval / side-effect lists.
    let base_a2a_map: HashMap<&str, &A2aPeerConfig> = base_tools
        .a2a_peers
        .iter()
        .map(|p| (p.name.as_str(), p))
        .collect();
    for cand_peer in &cand_tools.a2a_peers {
        if let Some(base_peer) = base_a2a_map.get(cand_peer.name.as_str()).copied() {
            let target = format!("a2a:{}", cand_peer.name);
            let cand_req: HashSet<&str> = cand_peer
                .require_approval_skills
                .iter()
                .map(String::as_str)
                .collect();
            for prev_skill in &base_peer.require_approval_skills {
                if !cand_req.contains(prev_skill.as_str()) {
                    items.push(EscalationItem {
                        kind: EscalationKind::ApprovalGateRelaxed,
                        target: target.clone(),
                        detail: format!(
                            "A2A peer `{}` removed `{prev_skill}` from `require_approval_skills`",
                            cand_peer.name
                        ),
                    });
                }
            }
            let cand_se: HashSet<&str> = cand_peer
                .side_effect_skills
                .iter()
                .map(String::as_str)
                .collect();
            for prev_skill in &base_peer.side_effect_skills {
                if !cand_se.contains(prev_skill.as_str()) {
                    items.push(EscalationItem {
                        kind: EscalationKind::SideEffectFlagRelaxed,
                        target: target.clone(),
                        detail: format!(
                            "A2A peer `{}` removed `{prev_skill}` from `side_effect_skills`",
                            cand_peer.name
                        ),
                    });
                }
            }
        }
    }

    items.sort();
    items.dedup();
    let fingerprint = compute_escalation_fingerprint(&items);
    EscalationReport { items, fingerprint }
}

pub async fn detect_candidate_escalations(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace_id: &str,
    candidate_id: &str,
) -> Result<EscalationReport, String> {
    let stored = load_stored_candidate_checked(store, workspace_id, candidate_id).await?;
    let cand_dir = candidate_dir_path(marklet_home, workspace_id, candidate_id)?;
    let cand_files = if cand_dir.is_dir() {
        collect_workspace_mutable_files(&cand_dir)?
    } else if stored.status == CandidateStatus::Promoted {
        let mut rebuilt = stored.base_files.clone();
        for d in &stored.diffs {
            match &d.after {
                Some(after) => {
                    rebuilt.insert(d.path.clone(), after.clone());
                }
                None => {
                    rebuilt.remove(&d.path);
                }
            }
        }
        rebuilt
    } else {
        return Err(format!(
            "candidate directory `{}` does not exist",
            cand_dir.display()
        ));
    };

    let base_tools = parse_tools_from_file_map_strict(&stored.base_files)?;
    let cand_tools = parse_tools_from_file_map_strict(&cand_files)?;
    Ok(detect_escalations_between_tools(&base_tools, &cand_tools))
}

pub async fn approve_candidate_escalation(
    store: &Arc<TursoStore>,
    marklet_home: &Path,
    workspace_id: &str,
    candidate_id: &str,
    fingerprint: &str,
) -> Result<CandidateDetail, String> {
    let stored = load_stored_candidate_checked(store, workspace_id, candidate_id).await?;
    if matches!(
        stored.status,
        CandidateStatus::Promoted | CandidateStatus::Discarded
    ) {
        return Err(format!(
            "cannot approve escalation on candidate `{candidate_id}` in status `{}`",
            stored.status.as_str()
        ));
    }

    let report = detect_candidate_escalations(store, marklet_home, workspace_id, candidate_id).await?;
    if report.items.is_empty() {
        return Err(format!(
            "candidate `{candidate_id}` has no pending tool privilege escalations"
        ));
    }
    let trimmed = fingerprint.trim();
    if trimmed != report.fingerprint {
        return Err(format!(
            "escalation_fingerprint_mismatch: expected `{}` but got `{trimmed}`",
            report.fingerprint
        ));
    }

    let cand_dir = candidate_dir_path(marklet_home, workspace_id, candidate_id)?;
    let diffs = if cand_dir.is_dir() {
        let current = collect_workspace_mutable_files(&cand_dir)?;
        build_candidate_diffs(Some(&cand_dir), &stored.base_files, &current)
    } else {
        stored.diffs.clone()
    };

    let now = Utc::now().to_rfc3339();
    store
        .update_candidate_state(
            workspace_id,
            candidate_id,
            stored.status,
            &diffs,
            stored.verification.as_ref(),
            Some(trimmed),
            &now,
        )
        .await?;

    let mut updated = stored;
    updated.approved_escalation_fingerprint = Some(trimmed.to_string());
    updated.diffs = diffs.clone();
    updated.updated_at = now;
    Ok(candidate_detail_from_stored(updated, diffs))
}
