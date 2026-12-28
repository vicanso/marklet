pub mod compaction;
mod embeddings;
pub mod genai_adapter;
pub mod mock;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::config::models::{ModelConfig, ModelKind, ModelProviderKind, StructuredOutputMode};
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::registry::UnifiedToolInfo;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionCallSpec {
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCallRequest {
    pub id: String,
    #[serde(rename = "type")]
    pub call_type: String,
    pub function: FunctionCallSpec,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImageAttachment {
    pub mime_type: String,
    pub data_base64: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImageAttachment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCallRequest>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".to_string(),
            content: Some(content.into()),
            images: Vec::new(),
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: Some(content.into()),
            images: Vec::new(),
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn user_with_images(content: impl Into<String>, images: Vec<ImageAttachment>) -> Self {
        Self {
            role: "user".to_string(),
            content: Some(content.into()),
            images,
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn tool(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".to_string(),
            content: Some(content.into()),
            images: Vec::new(),
            tool_calls: None,
            tool_call_id: Some(tool_call_id.into()),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TokenUsage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    #[serde(default)]
    pub cached_prompt_tokens: u64,
    #[serde(default)]
    pub reasoning_tokens: u64,
    #[serde(default)]
    pub estimated: bool,
}

impl TokenUsage {
    pub fn add(&mut self, other: &TokenUsage) {
        self.prompt_tokens += other.prompt_tokens;
        self.completion_tokens += other.completion_tokens;
        self.total_tokens += other.total_tokens;
        self.cached_prompt_tokens += other.cached_prompt_tokens;
        self.reasoning_tokens += other.reasoning_tokens;
        self.estimated |= other.estimated;
    }
}

#[derive(Debug, Clone)]
pub struct LlmCompletionRequest {
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<UnifiedToolInfo>,
    pub disable_tool_calls: bool,
    pub output_schema: Option<Value>,
    pub response_format_mode: Option<ResponseFormatChoice>,
    pub temperature: f32,
    pub stream_tx: Option<mpsc::UnboundedSender<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseFormatChoice {
    JsonSchema,
    JsonObject,
    PromptOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmCompletionResponse {
    pub content: String,
    pub tool_calls: Vec<ToolCallRequest>,
    pub usage: TokenUsage,
    pub model_id: String,
    pub reasoning_content: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("model configuration error: {0}")]
    Config(String),
    #[error("HTTP {0}: {1}")]
    Http(u16, String),
    #[error("transport error: {0}")]
    Transport(String),
    #[error("structured output schema validation failed: {0}")]
    SchemaValidation(String),
}

#[async_trait]
pub trait LlmProvider: Send + Sync {
    async fn test_connection(&self) -> Result<String, LlmError>;

    async fn complete(
        &self,
        req: LlmCompletionRequest,
    ) -> Result<LlmCompletionResponse, LlmError>;

    async fn embed(&self, inputs: &[String]) -> Result<Vec<Vec<f32>>, LlmError>;
}

/// Port constructing `LlmProvider` instances for a configured model.
pub trait LlmProviderFactory: Send + Sync {
    fn build(
        &self,
        model_alias: &str,
        model: &ModelConfig,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Result<Box<dyn LlmProvider>, LlmError>;
}

/// Production LLM adapter delegating to `build_provider`.
#[derive(Debug, Clone, Copy, Default)]
pub struct LiveLlmAdapter;

impl LlmProviderFactory for LiveLlmAdapter {
    fn build(
        &self,
        _model_alias: &str,
        model: &ModelConfig,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Result<Box<dyn LlmProvider>, LlmError> {
        build_provider(model, resolver, redactor)
    }
}

/// Single scripted completion turn served by `ScriptedLlmAdapter`.
#[derive(Debug, Clone)]
pub enum ScriptedTurn {
    Text(String),
    Json(Value),
    ToolCalls(Vec<ToolCallRequest>),
    Response(LlmCompletionResponse),
    Error(String),
}

impl From<&str> for ScriptedTurn {
    fn from(s: &str) -> Self {
        Self::Text(s.to_string())
    }
}

impl From<String> for ScriptedTurn {
    fn from(s: String) -> Self {
        Self::Text(s)
    }
}

impl ScriptedTurn {
    pub fn tool_call(id: impl Into<String>, name: impl Into<String>, args: Value) -> Self {
        Self::ToolCalls(vec![ToolCallRequest {
            id: id.into(),
            call_type: "function".to_string(),
            function: FunctionCallSpec {
                name: name.into(),
                arguments: args.to_string(),
            },
        }])
    }
}

/// In-memory scripted LLM adapter eliminating loopback TCP mock servers in tests.
#[derive(Clone, Default)]
pub struct ScriptedLlmAdapter {
    turns: Arc<Mutex<VecDeque<ScriptedTurn>>>,
    recorded: Arc<Mutex<Vec<LlmCompletionRequest>>>,
}

impl ScriptedLlmAdapter {
    pub fn new<I, T>(turns: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<ScriptedTurn>,
    {
        Self {
            turns: Arc::new(Mutex::new(turns.into_iter().map(Into::into).collect())),
            recorded: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn push_turn(&self, turn: impl Into<ScriptedTurn>) {
        if let Ok(mut guard) = self.turns.lock() {
            guard.push_back(turn.into());
        }
    }

    pub fn remaining_turns(&self) -> usize {
        self.turns.lock().map(|g| g.len()).unwrap_or(0)
    }

    pub fn recorded_requests(&self) -> Vec<LlmCompletionRequest> {
        self.recorded.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

struct ScriptedLlmInstance {
    model_id: String,
    adapter: ScriptedLlmAdapter,
}

#[async_trait]
impl LlmProvider for ScriptedLlmInstance {
    async fn test_connection(&self) -> Result<String, LlmError> {
        Ok("ScriptedLlmAdapter ready".to_string())
    }

    async fn complete(
        &self,
        mut req: LlmCompletionRequest,
    ) -> Result<LlmCompletionResponse, LlmError> {
        let stream_tx = req.stream_tx.take();
        if let Ok(mut rec) = self.adapter.recorded.lock() {
            rec.push(req);
        }
        let next = self
            .adapter
            .turns
            .lock()
            .map_err(|_| LlmError::Transport("ScriptedLlmAdapter mutex poisoned".to_string()))?
            .pop_front()
            .ok_or_else(|| {
                LlmError::Transport("ScriptedLlmAdapter turn queue exhausted".to_string())
            })?;

        match next {
            ScriptedTurn::Text(text) => {
                if let Some(tx) = stream_tx {
                    let _ = tx.send(text.clone());
                }
                let pt = 12;
                let ct = ((text.len() / 4) + 4) as u64;
                Ok(LlmCompletionResponse {
                    content: text,
                    tool_calls: Vec::new(),
                    usage: TokenUsage {
                        prompt_tokens: pt,
                        completion_tokens: ct,
                        total_tokens: pt + ct,
                        ..Default::default()
                    },
                    model_id: self.model_id.clone(),
                    reasoning_content: None,
                })
            }
            ScriptedTurn::Json(val) => {
                let text = val.to_string();
                if let Some(tx) = stream_tx {
                    let _ = tx.send(text.clone());
                }
                let pt = 12;
                let ct = ((text.len() / 4) + 4) as u64;
                Ok(LlmCompletionResponse {
                    content: text,
                    tool_calls: Vec::new(),
                    usage: TokenUsage {
                        prompt_tokens: pt,
                        completion_tokens: ct,
                        total_tokens: pt + ct,
                        ..Default::default()
                    },
                    model_id: self.model_id.clone(),
                    reasoning_content: None,
                })
            }
            ScriptedTurn::ToolCalls(calls) => Ok(LlmCompletionResponse {
                content: String::new(),
                tool_calls: calls,
                usage: TokenUsage {
                    prompt_tokens: 16,
                    completion_tokens: 12,
                    total_tokens: 28,
                    ..Default::default()
                },
                model_id: self.model_id.clone(),
                reasoning_content: None,
            }),
            ScriptedTurn::Response(mut resp) => {
                if resp.model_id.is_empty() {
                    resp.model_id = self.model_id.clone();
                }
                if !resp.content.is_empty()
                    && let Some(tx) = stream_tx
                {
                    let _ = tx.send(resp.content.clone());
                }
                Ok(resp)
            }
            ScriptedTurn::Error(msg) => Err(LlmError::Transport(msg)),
        }
    }

    async fn embed(&self, inputs: &[String]) -> Result<Vec<Vec<f32>>, LlmError> {
        Ok(inputs.iter().map(|_| vec![0.1, 0.2, 0.3]).collect())
    }
}

impl LlmProviderFactory for ScriptedLlmAdapter {
    fn build(
        &self,
        _model_alias: &str,
        model: &ModelConfig,
        _resolver: &SecretResolver,
        _redactor: &SecretRedactor,
    ) -> Result<Box<dyn LlmProvider>, LlmError> {
        Ok(Box::new(ScriptedLlmInstance {
            model_id: model.model_id.clone(),
            adapter: self.clone(),
        }))
    }
}

tokio::task_local! {
    pub(crate) static ACTIVE_LLM_FACTORY: Arc<dyn LlmProviderFactory>;
}

pub(crate) fn current_llm_factory() -> Option<Arc<dyn LlmProviderFactory>> {
    ACTIVE_LLM_FACTORY.try_with(Clone::clone).ok()
}

pub(crate) fn build_active_provider(
    model_alias: &str,
    model: &ModelConfig,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<Box<dyn LlmProvider>, LlmError> {
    if let Some(factory) = current_llm_factory() {
        return factory.build(model_alias, model, resolver, redactor);
    }
    LiveLlmAdapter.build(model_alias, model, resolver, redactor)
}

pub fn build_provider(
    model: &ModelConfig,
    resolver: &SecretResolver,
    redactor: &SecretRedactor,
) -> Result<Box<dyn LlmProvider>, LlmError> {
    crate::ensure_tls_provider();
    if model.kind == ModelKind::Embedding {
        return match model.provider {
            ModelProviderKind::Mock => Ok(Box::new(mock::MockSmartProvider::new(model.clone()))),
            ModelProviderKind::OpenAiCompatible
            | ModelProviderKind::OpenAiResponses
            | ModelProviderKind::Anthropic
            | ModelProviderKind::Gemini => Ok(Box::new(genai_adapter::GenAiProvider::new(
                model.clone(),
                resolver,
                redactor,
            )?)),
        };
    }
    match model.provider {
        ModelProviderKind::Mock => Ok(Box::new(mock::MockSmartProvider::new(model.clone()))),
        ModelProviderKind::OpenAiCompatible
        | ModelProviderKind::OpenAiResponses
        | ModelProviderKind::Anthropic
        | ModelProviderKind::Gemini => Ok(Box::new(genai_adapter::GenAiProvider::new(
            model.clone(),
            resolver,
            redactor,
        )?)),
    }
}

async fn complete_with_overflow_retry(
    provider: &dyn LlmProvider,
    mut req: LlmCompletionRequest,
) -> Result<(LlmCompletionResponse, Vec<ChatMessage>), LlmError> {
    let mut attempt = 0usize;
    loop {
        match provider.complete(req.clone()).await {
            Ok(resp) => return Ok((resp, req.messages)),
            Err(err)
                if attempt < 2 && compaction::is_context_length_exceeded_error(&err) =>
            {
                attempt += 1;
                if let Some(compacted) = compaction::emergency_compact_for_retry(&req.messages, attempt) {
                    req.messages = compacted;
                    continue;
                }
                return Err(err);
            }
            Err(err) => return Err(err),
        }
    }
}

pub async fn complete_with_structured_fallback(
    provider: &dyn LlmProvider,
    model: &ModelConfig,
    base_messages: Vec<ChatMessage>,
    tools: Vec<UnifiedToolInfo>,
    disable_tool_calls: bool,
    output_schema: Option<&Value>,
    temperature: f32,
    stream_tx: Option<mpsc::UnboundedSender<String>>,
) -> Result<LlmCompletionResponse, LlmError> {
    let Some(schema) = output_schema else {
        let (resp, _) = complete_with_overflow_retry(
            provider,
            LlmCompletionRequest {
                messages: base_messages,
                tools,
                disable_tool_calls,
                output_schema: None,
                response_format_mode: None,
                temperature,
                stream_tx,
            },
        )
        .await?;
        return Ok(resp);
    };

    let validator = crate::config::schema_cache::cached_validator(schema)
        .map_err(|e| LlmError::Config(format!("invalid output_schema: {e}")))?;

    let initial_mode = match model.structured_output {
        StructuredOutputMode::Auto | StructuredOutputMode::JsonSchema => {
            ResponseFormatChoice::JsonSchema
        }
        StructuredOutputMode::JsonObject => ResponseFormatChoice::JsonObject,
        StructuredOutputMode::Prompt => ResponseFormatChoice::PromptOnly,
    };

    let mut total_usage = TokenUsage::default();
    let mut messages = base_messages.clone();

    if initial_mode != ResponseFormatChoice::JsonSchema {
        inject_schema_instruction(&mut messages, schema);
    }

    let first_res = complete_with_overflow_retry(
        provider,
        LlmCompletionRequest {
            messages: messages.clone(),
            tools: tools.clone(),
            disable_tool_calls,
            output_schema: Some(schema.clone()),
            response_format_mode: Some(initial_mode),
            temperature,
            stream_tx: stream_tx.clone(),
        },
    )
    .await;

    let (mut resp, effective_messages) = match first_res {
        Ok(pair) => pair,
        Err(LlmError::Http(400, msg))
            if model.structured_output == StructuredOutputMode::Auto
                && initial_mode == ResponseFormatChoice::JsonSchema =>
        {
            let _ = msg;
            let mut downgraded_msgs = base_messages.clone();
            inject_schema_instruction(&mut downgraded_msgs, schema);
            complete_with_overflow_retry(
                provider,
                LlmCompletionRequest {
                    messages: downgraded_msgs,
                    tools: tools.clone(),
                    disable_tool_calls,
                    output_schema: Some(schema.clone()),
                    response_format_mode: Some(ResponseFormatChoice::JsonObject),
                    temperature,
                    stream_tx: stream_tx.clone(),
                },
            )
            .await?
        }
        Err(err) => return Err(err),
    };

    total_usage.add(&resp.usage);

    let first_reasoning = resp.reasoning_content.clone();

    // Local JSON Schema validation + 1 automatic self-healing retry
    if let Err(validation_err) = parse_and_validate_json(&resp.content, &validator) {
        let mut retry_msgs = effective_messages;
        retry_msgs.push(ChatMessage {
            role: "assistant".to_string(),
            content: Some(resp.content.clone()),
            images: Vec::new(),
            tool_calls: None,
            tool_call_id: None,
        });
        retry_msgs.push(ChatMessage::user(format!(
            "Your previous response did not satisfy the required JSON Schema.\nError: {validation_err}\nReturn ONLY valid JSON matching:\n{}",
            serde_json::to_string_pretty(schema).unwrap_or_default()
        )));

        let retry_mode = if initial_mode == ResponseFormatChoice::JsonSchema {
            ResponseFormatChoice::JsonObject
        } else {
            initial_mode
        };

        let (mut retry_resp, _) = complete_with_overflow_retry(
            provider,
            LlmCompletionRequest {
                messages: retry_msgs,
                tools,
                disable_tool_calls,
                output_schema: Some(schema.clone()),
                response_format_mode: Some(retry_mode),
                temperature,
                stream_tx,
            },
        )
        .await?;

        total_usage.add(&retry_resp.usage);
        parse_and_validate_json(&retry_resp.content, &validator)
            .map_err(LlmError::SchemaValidation)?;
        retry_resp.reasoning_content = match (first_reasoning, retry_resp.reasoning_content) {
            (Some(a), Some(b)) if !a.trim().is_empty() && !b.trim().is_empty() => {
                Some(format!("{a}\n\n{b}"))
            }
            (Some(a), None) => Some(a),
            (_, b) => b,
        };
        resp = retry_resp;
    }

    resp.usage = total_usage;
    Ok(resp)
}

fn inject_schema_instruction(messages: &mut Vec<ChatMessage>, schema: &Value) {
    let schema_str = serde_json::to_string_pretty(schema).unwrap_or_default();
    let instruction = format!(
        "Respond strictly with a single valid JSON object matching this JSON Schema (no markdown fences):\n{schema_str}"
    );
    if let Some(first) = messages.first_mut() {
        if first.role == "system" {
            let existing = first.content.clone().unwrap_or_default();
            first.content = Some(format!("{existing}\n\n{instruction}"));
            return;
        }
    }
    messages.insert(0, ChatMessage::system(instruction));
}

fn parse_and_validate_json(
    raw: &str,
    validator: &jsonschema::Validator,
) -> Result<Value, String> {
    let trimmed = raw.trim();
    let cleaned = if trimmed.starts_with("```") {
        let without_start = trimmed
            .trim_start_matches("```json")
            .trim_start_matches("```")
            .trim();
        without_start.trim_end_matches("```").trim()
    } else {
        trimmed
    };
    let parsed: Value = serde_json::from_str(cleaned)
        .map_err(|e| format!("invalid JSON: {e} (content: {cleaned})"))?;
    let errors: Vec<String> = validator
        .iter_errors(&parsed)
        .map(|err| format!("{} ({})", err, err.instance_path()))
        .collect();
    if errors.is_empty() {
        Ok(parsed)
    } else {
        Err(errors.join("; "))
    }
}

pub fn tools_to_openai_json(tools: &[UnifiedToolInfo]) -> Vec<Value> {
    tools
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters
                }
            })
        })
        .collect()
}
