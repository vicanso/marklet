use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelProviderKind {
    #[default]
    #[serde(rename = "openai_compatible", alias = "open_ai_compatible", alias = "openai")]
    OpenAiCompatible,
    #[serde(rename = "openai_responses", alias = "responses", alias = "openai_resp")]
    OpenAiResponses,
    Anthropic,
    Gemini,
    Mock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum PricingCurrency {
    #[default]
    Usd,
    Cny,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelPricing {
    pub input_per_1m: f64,
    pub output_per_1m: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_per_1m: Option<f64>,
    #[serde(default)]
    pub currency: PricingCurrency,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StructuredOutputMode {
    #[default]
    Auto,
    JsonSchema,
    JsonObject,
    Prompt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelKind {
    #[default]
    Chat,
    Embedding,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelConfigEntry {
    #[serde(default)]
    pub kind: ModelKind,
    #[serde(default)]
    pub provider: ModelProviderKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    pub model_id: String,
    #[serde(default)]
    pub structured_output: StructuredOutputMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<ModelPricing>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelConfig {
    pub name: String,
    #[serde(default)]
    pub kind: ModelKind,
    #[serde(default)]
    pub provider: ModelProviderKind,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    pub model_id: String,
    #[serde(default)]
    pub structured_output: StructuredOutputMode,
    #[serde(default)]
    pub temperature: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub pricing: Option<ModelPricing>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelsYamlFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    #[serde(default)]
    pub models: BTreeMap<String, ModelConfigEntry>,
}

#[derive(Debug, thiserror::Error)]
pub enum ModelConfigError {
    #[error("failed to read models config `{0}`: {1}")]
    Io(String, String),
    #[error("invalid YAML in models config `{0}`: {1}")]
    Yaml(String, String),
    #[error("invalid models config: {0}")]
    Validation(String),
}

pub fn parse_models_yaml(raw: &str, source_name: &str) -> Result<ModelsYamlFile, ModelConfigError> {
    if raw.trim().is_empty() {
        return Ok(ModelsYamlFile::default());
    }
    let mut parsed = crate::config::yaml_util::from_yaml_str::<ModelsYamlFile>(raw)
        .map_err(|e| ModelConfigError::Yaml(source_name.to_string(), e))?;
    parsed.default = parsed.default.and_then(|s| {
        let trimmed = s.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    });
    validate_models_file(&parsed)?;
    Ok(parsed)
}

pub fn serialize_models_yaml(file: &ModelsYamlFile) -> Result<String, ModelConfigError> {
    validate_models_file(file)?;
    crate::config::yaml_util::to_yaml_string(file)
        .map_err(|e| ModelConfigError::Yaml("config/models.yaml".to_string(), e))
}

pub fn load_workspace_models_file(workspace_dir: &Path) -> Result<ModelsYamlFile, ModelConfigError> {
    let path = workspace_dir.join("config").join("models.yaml");
    if !path.exists() {
        return Ok(ModelsYamlFile::default());
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| ModelConfigError::Io(path.display().to_string(), e.to_string()))?;
    parse_models_yaml(&raw, &path.display().to_string())
}

pub fn validate_models_file(file: &ModelsYamlFile) -> Result<(), ModelConfigError> {
    for (name, entry) in &file.models {
        validate_model_entry(name, entry)?;
    }
    Ok(())
}

pub fn validate_model_entry(name: &str, entry: &ModelConfigEntry) -> Result<(), ModelConfigError> {
    if !is_valid_model_name(name) {
        return Err(ModelConfigError::Validation(format!(
            "model name `{name}` must match [A-Za-z0-9_.:-]+"
        )));
    }
    if entry.model_id.trim().is_empty() {
        return Err(ModelConfigError::Validation(format!(
            "model `{name}` requires `model_id`"
        )));
    }
    if matches!(
        entry.provider,
        ModelProviderKind::OpenAiCompatible
            | ModelProviderKind::OpenAiResponses
            | ModelProviderKind::Anthropic
            | ModelProviderKind::Gemini
    ) {
        if let Some(url) = entry.base_url.as_deref() {
            let trimmed = url.trim();
            if !trimmed.is_empty()
                && !trimmed.starts_with("http://")
                && !trimmed.starts_with("https://")
            {
                return Err(ModelConfigError::Validation(format!(
                    "model `{name}` base_url must start with http:// or https://"
                )));
            }
        }
    }
    if let Some(temp) = entry.temperature {
        if !temp.is_finite() || !(0.0..=2.0).contains(&temp) {
            return Err(ModelConfigError::Validation(format!(
                "model `{name}` temperature must be between 0.0 and 2.0"
            )));
        }
    }
    if let Some(cw) = entry.context_window {
        if !(1_024..=10_000_000).contains(&cw) {
            return Err(ModelConfigError::Validation(format!(
                "model `{name}` context_window must be between 1024 and 10000000"
            )));
        }
    }
    if let Some(pricing) = &entry.pricing {
        if !pricing.input_per_1m.is_finite()
            || pricing.input_per_1m < 0.0
            || !pricing.output_per_1m.is_finite()
            || pricing.output_per_1m < 0.0
        {
            return Err(ModelConfigError::Validation(format!(
                "model `{name}` pricing rates must be finite and >= 0"
            )));
        }
        if let Some(cached) = pricing.cached_input_per_1m {
            if !cached.is_finite() || cached < 0.0 {
                return Err(ModelConfigError::Validation(format!(
                    "model `{name}` cached pricing rate must be finite and >= 0"
                )));
            }
        }
    }
    for header_name in entry.headers.keys() {
        if header_name.trim().is_empty() {
            return Err(ModelConfigError::Validation(format!(
                "model `{name}` contains an empty header name"
            )));
        }
    }
    Ok(())
}

pub fn is_valid_model_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-' || c == ':')
}

pub fn config_to_entry(config: &ModelConfig) -> ModelConfigEntry {
    ModelConfigEntry {
        kind: config.kind,
        provider: config.provider,
        base_url: config.base_url.clone(),
        api_key: config.api_key.clone(),
        model_id: config.model_id.clone(),
        structured_output: config.structured_output,
        temperature: config.temperature,
        context_window: config.context_window,
        headers: config.headers.clone(),
        pricing: config.pricing.clone(),
    }
}

pub fn builtin_mock_model() -> ModelConfig {
    ModelConfig {
        name: "mock-smart".to_string(),
        kind: ModelKind::Chat,
        provider: ModelProviderKind::Mock,
        base_url: None,
        api_key: None,
        model_id: "mock-smart".to_string(),
        structured_output: StructuredOutputMode::JsonSchema,
        temperature: Some(0.0),
        context_window: None,
        headers: BTreeMap::new(),
        pricing: None,
    }
}

/// Validates that `default_model`, if registered in `models`, has `kind: chat` rather than `embedding`.
pub fn validate_default_model_is_chat(
    default_model: Option<&str>,
    models: &BTreeMap<String, ModelConfig>,
) -> Option<String> {
    let dm = default_model.map(str::trim).filter(|s| !s.is_empty())?;
    let cfg = models.get(dm)?;
    if cfg.kind == ModelKind::Embedding {
        Some(format!(
            "Workspace default model `{dm}` must have `kind: chat`, not `embedding`"
        ))
    } else {
        None
    }
}

pub fn load_models_for_workspace(
    marklet_home: &Path,
    workspace_dir: Option<&Path>,
) -> Result<BTreeMap<String, ModelConfig>, ModelConfigError> {
    let mut merged = BTreeMap::new();
    merged.insert("mock-smart".to_string(), builtin_mock_model());

    let global_path = marklet_home.join("config").join("models.yaml");
    if global_path.exists() {
        let raw = std::fs::read_to_string(&global_path)
            .map_err(|e| ModelConfigError::Io(global_path.display().to_string(), e.to_string()))?;
        let parsed = parse_models_yaml(&raw, &global_path.display().to_string())?;
        for (name, entry) in parsed.models {
            merged.insert(name.clone(), entry_to_config(name, entry));
        }
    }

    if let Some(ws) = workspace_dir {
        let ws_path = ws.join("config").join("models.yaml");
        if ws_path.exists() {
            let raw = std::fs::read_to_string(&ws_path)
                .map_err(|e| ModelConfigError::Io(ws_path.display().to_string(), e.to_string()))?;
            let parsed = parse_models_yaml(&raw, &ws_path.display().to_string())?;
            for (name, entry) in parsed.models {
                merged.insert(name.clone(), entry_to_config(name, entry));
            }
        }
    }

    Ok(merged)
}

/// Resolve the effective workspace default model name (`workspace config/models.yaml` overrides global).
pub fn load_default_model_for_workspace(
    marklet_home: &Path,
    workspace_dir: Option<&Path>,
) -> Result<Option<String>, ModelConfigError> {
    let mut resolved: Option<String> = None;

    let global_path = marklet_home.join("config").join("models.yaml");
    if global_path.exists() {
        let raw = std::fs::read_to_string(&global_path)
            .map_err(|e| ModelConfigError::Io(global_path.display().to_string(), e.to_string()))?;
        let parsed = parse_models_yaml(&raw, &global_path.display().to_string())?;
        if let Some(d) = parsed.default {
            resolved = Some(d);
        }
    }

    if let Some(ws) = workspace_dir {
        let ws_path = ws.join("config").join("models.yaml");
        if ws_path.exists() {
            let raw = std::fs::read_to_string(&ws_path)
                .map_err(|e| ModelConfigError::Io(ws_path.display().to_string(), e.to_string()))?;
            let parsed = parse_models_yaml(&raw, &ws_path.display().to_string())?;
            if let Some(d) = parsed.default {
                resolved = Some(d);
            }
        }
    }

    Ok(resolved)
}

fn entry_to_config(name: String, entry: ModelConfigEntry) -> ModelConfig {
    ModelConfig {
        name,
        kind: entry.kind,
        provider: entry.provider,
        base_url: entry.base_url,
        api_key: entry.api_key,
        model_id: entry.model_id,
        structured_output: entry.structured_output,
        temperature: entry.temperature,
        context_window: entry.context_window,
        headers: entry.headers,
        pricing: entry.pricing,
    }
}
