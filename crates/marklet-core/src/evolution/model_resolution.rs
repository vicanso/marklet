use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::Path;

use crate::config::models::{
    load_workspace_models_file, ModelConfig, ModelKind, ModelProviderKind,
};
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::config::workflow::{extract_workflow_call_targets, ParsedWorkflow};
use crate::testing::load_unique_workspace_workflows;

/// Returns `true` when `cfg` is a chat model whose declared secret references resolve cleanly.
pub fn is_chat_model_ready(cfg: &ModelConfig, resolver: &SecretResolver) -> bool {
    if cfg.kind != ModelKind::Chat {
        return false;
    }
    if cfg.provider == ModelProviderKind::Mock {
        return true;
    }
    let redactor = SecretRedactor::new();
    if let Some(raw_key) = cfg
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && resolver.resolve_secret_ref(raw_key, &redactor).is_err()
    {
        return false;
    }
    for header_val in cfg.headers.values() {
        let trimmed = header_val.trim();
        if !trimmed.is_empty() && resolver.resolve_template(trimmed, &redactor).is_err() {
            return false;
        }
    }
    true
}

fn is_ready_real_chat(
    name: &str,
    models: &BTreeMap<String, ModelConfig>,
    resolver: &SecretResolver,
) -> bool {
    models.get(name).is_some_and(|cfg| {
        cfg.kind == ModelKind::Chat
            && cfg.provider != ModelProviderKind::Mock
            && is_chat_model_ready(cfg, resolver)
    })
}

fn first_ready_workflow_model(
    wf: &ParsedWorkflow,
    models: &BTreeMap<String, ModelConfig>,
    resolver: &SecretResolver,
) -> Option<String> {
    wf.model
        .as_deref()
        .into_iter()
        .chain(wf.steps.iter().filter_map(|s| s.model.as_deref()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .find(|m| is_ready_real_chat(m, models, resolver))
        .map(str::to_string)
}

/// Resolves the chat model alias used by `builtin.evolve_workflow` or `builtin.query_workspace`.
///
/// Priority:
/// 1. Explicit `model_override` (if non-empty)
/// 2. Configured workspace/global `default_model`
/// 3. Ready non-mock chat model referenced by `target_workflow` or its transitive callees
/// 4. Ready non-mock chat model referenced by sibling workflows in `workspace_dir`
/// 5. First ready non-mock chat model in `<workspace_dir>/config/models.yaml`
/// 6. First ready non-mock chat model in merged `models` (including global `models.yaml`)
pub fn resolve_evolution_chat_model(
    model_override: Option<&str>,
    default_model: Option<&str>,
    models: &BTreeMap<String, ModelConfig>,
    resolver: &SecretResolver,
    workspace_dir: Option<&Path>,
    target_workflow: Option<&str>,
    missing_param_label: &str,
) -> Result<String, String> {
    if let Some(m) = model_override.map(str::trim).filter(|s| !s.is_empty()) {
        let Some(cfg) = models.get(m) else {
            return Err(format!("unknown_model: model `{m}` is not configured"));
        };
        if cfg.kind == ModelKind::Embedding {
            return Err(format!(
                "invalid_model_kind: model `{m}` must have `kind: chat`"
            ));
        }
        return Ok(m.to_string());
    }

    if let Some(dm) = default_model.map(str::trim).filter(|s| !s.is_empty()) {
        let Some(cfg) = models.get(dm) else {
            return Err(format!(
                "unknown_default_model: default model `{dm}` is not configured"
            ));
        };
        if cfg.kind == ModelKind::Embedding {
            return Err(format!(
                "invalid_model_kind: default model `{dm}` must have `kind: chat`"
            ));
        }
        return Ok(dm.to_string());
    }

    let entries = workspace_dir
        .map(|d| load_unique_workspace_workflows(&d.join("workflows")))
        .unwrap_or_default();

    if let Some(tw) = target_workflow.map(str::trim).filter(|s| !s.is_empty())
        && !entries.is_empty()
    {
        let mut alias_to_idx: HashMap<&str, usize> = HashMap::new();
        for (idx, entry) in entries.iter().enumerate() {
            alias_to_idx.insert(entry.canonical_name.as_str(), idx);
        }
        for (idx, entry) in entries.iter().enumerate() {
            alias_to_idx
                .entry(entry.stem.as_str())
                .or_insert(idx);
        }

        if let Some(&root_idx) = alias_to_idx.get(tw) {
            let mut visited = HashSet::from([root_idx]);
            let mut queue = VecDeque::from([root_idx]);
            while let Some(idx) = queue.pop_front() {
                let wf = &entries[idx].parsed;
                if let Some(found) = first_ready_workflow_model(wf, models, resolver) {
                    return Ok(found);
                }
                for callee_ref in extract_workflow_call_targets(wf) {
                    if let Some(&c_idx) = alias_to_idx.get(callee_ref.as_str())
                        && visited.insert(c_idx)
                    {
                        queue.push_back(c_idx);
                    }
                }
            }
        }
    }

    for entry in &entries {
        if let Some(found) = first_ready_workflow_model(&entry.parsed, models, resolver) {
            return Ok(found);
        }
    }

    if let Some(ws_dir) = workspace_dir
        && let Ok(ws_file) = load_workspace_models_file(ws_dir)
    {
        for name in ws_file.models.keys() {
            if is_ready_real_chat(name, models, resolver) {
                return Ok(name.clone());
            }
        }
    }

    for name in models.keys() {
        if is_ready_real_chat(name, models, resolver) {
            return Ok(name.clone());
        }
    }

    Err(format!(
        "no_model_resolved: configure a default model in models.yaml or pass {missing_param_label}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::models::{builtin_mock_model, load_models_for_workspace, StructuredOutputMode};
    use tempfile::TempDir;

    fn chat_model(name: &str, api_key: Option<&str>) -> ModelConfig {
        ModelConfig {
            name: name.to_string(),
            kind: ModelKind::Chat,
            provider: ModelProviderKind::OpenAiCompatible,
            base_url: Some("http://127.0.0.1:11434/v1".to_string()),
            api_key: api_key.map(str::to_string),
            model_id: name.to_string(),
            structured_output: StructuredOutputMode::Auto,
            temperature: None,
            context_window: None,
            headers: BTreeMap::new(),
            pricing: None,
        }
    }

    fn embedding_model(name: &str) -> ModelConfig {
        ModelConfig {
            name: name.to_string(),
            kind: ModelKind::Embedding,
            provider: ModelProviderKind::OpenAiCompatible,
            base_url: Some("http://127.0.0.1:11434/v1".to_string()),
            api_key: None,
            model_id: name.to_string(),
            structured_output: StructuredOutputMode::Auto,
            temperature: None,
            context_window: None,
            headers: BTreeMap::new(),
            pricing: None,
        }
    }

    #[test]
    fn resolves_explicit_and_default_with_validation() {
        let dir = TempDir::new().unwrap();
        let resolver = SecretResolver::new(dir.path().to_path_buf(), None);
        let mut models = BTreeMap::new();
        models.insert("mock-smart".to_string(), builtin_mock_model());
        models.insert("embed-1".to_string(), embedding_model("embed-1"));
        models.insert("local-qwen".to_string(), chat_model("local-qwen", None));

        assert_eq!(
            resolve_evolution_chat_model(
                Some("mock-smart"),
                Some("local-qwen"),
                &models,
                &resolver,
                None,
                None,
                "`model`",
            )
            .unwrap(),
            "mock-smart"
        );
        assert!(resolve_evolution_chat_model(
            Some("missing"),
            None,
            &models,
            &resolver,
            None,
            None,
            "`model`",
        )
        .unwrap_err()
        .starts_with("unknown_model:"));
        assert!(resolve_evolution_chat_model(
            Some("embed-1"),
            None,
            &models,
            &resolver,
            None,
            None,
            "`model`",
        )
        .unwrap_err()
        .starts_with("invalid_model_kind:"));

        assert_eq!(
            resolve_evolution_chat_model(
                None,
                Some("mock-smart"),
                &models,
                &resolver,
                None,
                None,
                "`model`",
            )
            .unwrap(),
            "mock-smart"
        );
        assert!(resolve_evolution_chat_model(
            None,
            Some("missing-default"),
            &models,
            &resolver,
            None,
            None,
            "`model`",
        )
        .unwrap_err()
        .starts_with("unknown_default_model:"));
        assert!(resolve_evolution_chat_model(
            None,
            Some("embed-1"),
            &models,
            &resolver,
            None,
            None,
            "`model`",
        )
        .unwrap_err()
        .starts_with("invalid_model_kind:"));
    }

    #[test]
    fn resolves_target_callee_sibling_workspace_and_global_models_in_priority_order() {
        let home = TempDir::new().unwrap();
        let ws = home.path().join("ws");
        std::fs::create_dir_all(ws.join("config")).unwrap();
        std::fs::create_dir_all(ws.join("workflows")).unwrap();
        std::fs::create_dir_all(home.path().join("config")).unwrap();

        std::fs::write(
            home.path().join("config/models.yaml"),
            r#"models:
  global-ready:
    provider: openai_compatible
    base_url: http://127.0.0.1:11434/v1
    model_id: global-ready
"#,
        )
        .unwrap();
        std::fs::write(
            ws.join("config/models.yaml"),
            r#"models:
  a-unready:
    provider: openai_compatible
    base_url: https://api.openai.com/v1
    api_key: "${UNIT_TEST_MISSING_SECRET_XYZ}"
    model_id: gpt-4o-mini
  b-ws-first:
    provider: openai_compatible
    base_url: http://127.0.0.1:11434/v1
    model_id: b-ws-first
  c-sibling:
    provider: openai_compatible
    base_url: http://127.0.0.1:11434/v1
    model_id: c-sibling
  d-callee:
    provider: openai_compatible
    base_url: http://127.0.0.1:11434/v1
    model_id: d-callee
"#,
        )
        .unwrap();
        std::fs::write(
            ws.join("workflows/sibling.md"),
            "---\nname: sibling\nmodel: c-sibling\nsteps:\n  - id: ask\n    type: llm\n    terminal: true\n---\n## ask\nhi\n",
        )
        .unwrap();
        std::fs::write(
            ws.join("workflows/z_callee.md"),
            "---\nname: callee\nsteps:\n  - id: step_llm\n    type: llm\n    model: d-callee\n    terminal: true\n---\n## step_llm\nhi\n",
        )
        .unwrap();
        std::fs::write(
            ws.join("workflows/router.md"),
            "---\nname: router\nsteps:\n  - id: call_sub\n    type: workflow\n    workflow: callee\n    terminal: true\n---\n",
        )
        .unwrap();
        std::fs::write(
            ws.join("workflows/tool_only.md"),
            "---\nname: tool_only\nsteps:\n  - id: done\n    type: end\n---\n## done\nok\n",
        )
        .unwrap();

        let models = load_models_for_workspace(home.path(), Some(&ws)).unwrap();
        let resolver = SecretResolver::new(home.path().to_path_buf(), Some(&ws));

        // 3a: Target workflow's transitive callee model wins over sibling & models.yaml alphabetical order
        assert_eq!(
            resolve_evolution_chat_model(
                None,
                None,
                &models,
                &resolver,
                Some(&ws),
                Some("router"),
                "`model`",
            )
            .unwrap(),
            "d-callee"
        );

        // 3b: Sibling workflow's ready model wins over unreferenced models.yaml entries
        assert_eq!(
            resolve_evolution_chat_model(
                None,
                None,
                &models,
                &resolver,
                Some(&ws),
                Some("tool_only"),
                "`model`",
            )
            .unwrap(),
            "c-sibling"
        );

        // 3c: Remove workflows -> falls back to workspace models.yaml ready model (`b-ws-first`, skipping `a-unready`)
        std::fs::remove_dir_all(ws.join("workflows")).unwrap();
        std::fs::create_dir_all(ws.join("workflows")).unwrap();
        assert_eq!(
            resolve_evolution_chat_model(
                None,
                None,
                &models,
                &resolver,
                Some(&ws),
                Some("tool_only"),
                "`model`",
            )
            .unwrap(),
            "b-ws-first"
        );

        // 3d: Empty workspace models.yaml -> falls back to merged global ready model (`global-ready`)
        std::fs::write(ws.join("config/models.yaml"), "models: {}\n").unwrap();
        let models_global_only = load_models_for_workspace(home.path(), Some(&ws)).unwrap();
        assert_eq!(
            resolve_evolution_chat_model(
                None,
                None,
                &models_global_only,
                &resolver,
                Some(&ws),
                None,
                "`--model`",
            )
            .unwrap(),
            "global-ready"
        );
    }

    #[test]
    fn skips_mock_and_unready_models_and_returns_no_model_resolved() {
        let dir = TempDir::new().unwrap();
        let resolver = SecretResolver::new(dir.path().to_path_buf(), None);
        let mut models = BTreeMap::new();
        models.insert("mock-smart".to_string(), builtin_mock_model());
        models.insert(
            "missing-key".to_string(),
            chat_model("missing-key", Some("${UNIT_TEST_ABSENT_KEY_ABC}")),
        );
        models.insert("embed-only".to_string(), embedding_model("embed-only"));

        let mut header_missing = chat_model("header-missing", None);
        header_missing
            .headers
            .insert("X-Token".to_string(), "${UNIT_TEST_ABSENT_HDR_XYZ}".to_string());
        models.insert("header-missing".to_string(), header_missing);

        let err = resolve_evolution_chat_model(
            None,
            None,
            &models,
            &resolver,
            None,
            None,
            "`--model`",
        )
        .unwrap_err();
        assert_eq!(
            err,
            "no_model_resolved: configure a default model in models.yaml or pass `--model`"
        );
    }
}
