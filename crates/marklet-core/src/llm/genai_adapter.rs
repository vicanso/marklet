use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use genai::adapter::AdapterKind;
use genai::chat::{
    ChatMessage as GenAiChatMessage, ChatOptions, ChatRequest, ChatResponseFormat, ChatStreamEvent,
    ContentPart, JsonSpec, MessageContent, Tool as GenAiTool, ToolCall as GenAiToolCall,
    ToolResponse as GenAiToolResponse, Usage as GenAiUsage,
};
use genai::resolver::{AuthData, Endpoint};
use genai::{Client, Headers, ModelIden, ServiceTarget};
use serde_json::{json, Value};

use crate::config::models::{ModelConfig, ModelProviderKind};
use crate::config::secrets::{SecretRedactor, SecretResolver};

use super::{
    FunctionCallSpec, LlmCompletionRequest, LlmCompletionResponse, LlmError, LlmProvider,
    ResponseFormatChoice, TokenUsage, ToolCallRequest,
};

pub struct GenAiProvider {
    client: Client,
    http_client: reqwest::Client,
    provider_kind: ModelProviderKind,
    adapter_kind: AdapterKind,
    endpoint_url: String,
    api_key: String,
    model_id: String,
    headers: BTreeMap<String, String>,
    redactor: SecretRedactor,
}

impl GenAiProvider {
    pub fn new(
        model: ModelConfig,
        resolver: &SecretResolver,
        redactor: &SecretRedactor,
    ) -> Result<Self, LlmError> {
        let adapter_kind = match model.provider {
            ModelProviderKind::OpenAiCompatible => AdapterKind::OpenAI,
            ModelProviderKind::Anthropic => AdapterKind::Anthropic,
            ModelProviderKind::Gemini => AdapterKind::Gemini,
            ModelProviderKind::Mock => AdapterKind::OpenAI,
        };

        let raw_base = model
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let endpoint_url = match raw_base {
            Some(url) => normalize_base_url(url),
            None => match model.provider {
                ModelProviderKind::OpenAiCompatible | ModelProviderKind::Mock => {
                    "https://api.openai.com/v1/".to_string()
                }
                ModelProviderKind::Anthropic => "https://api.anthropic.com/v1/".to_string(),
                ModelProviderKind::Gemini => {
                    "https://generativelanguage.googleapis.com/v1beta/".to_string()
                }
            },
        };

        let api_key = match model.api_key {
            Some(tpl) => resolver
                .resolve_template(&tpl, redactor)
                .map_err(|e| LlmError::Config(e.to_string()))?,
            None => String::new(),
        };

        let mut headers = BTreeMap::new();
        for (k, v) in model.headers {
            let resolved = resolver
                .resolve_template(&v, redactor)
                .map_err(|e| LlmError::Config(e.to_string()))?;
            headers.insert(k, resolved);
        }

        let http_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .build()
            .map_err(|e| LlmError::Transport(e.to_string()))?;

        let client = Client::new().map_err(|e| LlmError::Transport(e.to_string()))?;

        Ok(Self {
            client,
            http_client,
            provider_kind: model.provider,
            adapter_kind,
            endpoint_url,
            api_key,
            model_id: model.model_id,
            headers,
            redactor: redactor.clone(),
        })
    }

    fn service_target(&self) -> ServiceTarget {
        ServiceTarget {
            endpoint: Endpoint::from_owned(self.endpoint_url.clone()),
            auth: AuthData::from_single(self.api_key.clone()),
            model: ModelIden::new(self.adapter_kind, self.model_id.clone()),
        }
    }

    fn is_reasoning_model(&self) -> bool {
        let lower = self.model_id.to_ascii_lowercase();
        lower.starts_with("o1")
            || lower.starts_with("o3")
            || lower.starts_with("o4")
            || lower.contains("deepseek-reasoner")
            || lower.contains("deepseek-r1")
            || lower.contains("gpt-5")
    }

    fn build_options(
        &self,
        req: &LlmCompletionRequest,
        include_temperature: bool,
    ) -> ChatOptions {
        let mut opts = ChatOptions::default()
            .with_capture_usage(true)
            .with_capture_content(true)
            .with_capture_tool_calls(true)
            .with_capture_reasoning_content(true)
            .with_normalize_reasoning_content(true);

        if include_temperature && !self.is_reasoning_model() {
            opts = opts.with_temperature(req.temperature as f64);
        }

        if let Some(mode) = req.response_format_mode {
            match mode {
                ResponseFormatChoice::JsonSchema => {
                    if let Some(schema) = &req.output_schema {
                        opts = opts.with_response_format(ChatResponseFormat::JsonSpec(
                            JsonSpec::new("marklet_output", schema.clone()),
                        ));
                    }
                }
                ResponseFormatChoice::JsonObject => {
                    opts = opts.with_response_format(ChatResponseFormat::JsonMode);
                }
                ResponseFormatChoice::PromptOnly => {}
            }
        }

        if !self.headers.is_empty() {
            let pairs: Vec<(String, String)> = self
                .headers
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            opts = opts.with_extra_headers(Headers::from(pairs));
        }

        opts
    }

    async fn exec_streaming(
        &self,
        chat_req: ChatRequest,
        opts: &ChatOptions,
        req: &LlmCompletionRequest,
        input_chars: usize,
    ) -> Result<LlmCompletionResponse, LlmError> {
        let mut stream_resp = self
            .client
            .exec_chat_stream(self.service_target(), chat_req, Some(opts))
            .await
            .map_err(|e| map_genai_error(e, &self.redactor))?;

        let mut streamed_text = String::new();
        let mut streamed_reasoning = String::new();
        let mut end_data = None;

        while let Some(evt_res) = stream_resp.stream.next().await {
            let evt = evt_res.map_err(|e| map_genai_error(e, &self.redactor))?;
            match evt {
                ChatStreamEvent::Chunk(chunk) => {
                    if !chunk.content.is_empty() {
                        streamed_text.push_str(&chunk.content);
                        if let Some(tx) = &req.stream_tx {
                            let _ = tx.send(chunk.content);
                        }
                    }
                }
                ChatStreamEvent::ReasoningChunk(chunk) => {
                    if !chunk.content.is_empty() {
                        streamed_reasoning.push_str(&chunk.content);
                    }
                }
                ChatStreamEvent::End(end) => {
                    end_data = Some(end);
                    break;
                }
                ChatStreamEvent::Start
                | ChatStreamEvent::ThoughtSignatureChunk(_)
                | ChatStreamEvent::ToolCallChunk(_)
                | ChatStreamEvent::Heartbeat => {}
            }
        }

        let end = end_data.unwrap_or_default();
        let content = if !streamed_text.is_empty() {
            streamed_text
        } else {
            end.captured_texts()
                .map(|parts| parts.join(""))
                .unwrap_or_default()
        };

        let reasoning_content = end
            .captured_reasoning_content
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.to_string())
            .or_else(|| {
                let trimmed = streamed_reasoning.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            });

        let tool_calls = end
            .captured_tool_calls()
            .map(|calls| calls.into_iter().map(map_genai_tool_call).collect())
            .unwrap_or_default();

        let output_chars = content.chars().count()
            + reasoning_content
                .as_deref()
                .map(|r| r.chars().count())
                .unwrap_or(0);
        let usage = normalize_usage(end.captured_usage.as_ref(), input_chars, output_chars);

        Ok(LlmCompletionResponse {
            content,
            tool_calls,
            usage,
            model_id: self.model_id.clone(),
            reasoning_content,
        })
    }

    async fn exec_non_streaming(
        &self,
        chat_req: ChatRequest,
        opts: &ChatOptions,
        req: &LlmCompletionRequest,
        input_chars: usize,
    ) -> Result<LlmCompletionResponse, LlmError> {
        let resp = self
            .client
            .exec_chat(self.service_target(), chat_req, Some(opts))
            .await
            .map_err(|e| map_genai_error(e, &self.redactor))?;

        let content = resp.texts().join("");
        if let Some(tx) = &req.stream_tx {
            if !content.is_empty() {
                let _ = tx.send(content.clone());
            }
        }

        let reasoning_content = resp
            .reasoning_content
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.to_string());

        let tool_calls = resp
            .tool_calls()
            .into_iter()
            .map(map_genai_tool_call)
            .collect();

        let output_chars = content.chars().count()
            + reasoning_content
                .as_deref()
                .map(|r| r.chars().count())
                .unwrap_or(0);
        let usage = normalize_usage(Some(&resp.usage), input_chars, output_chars);

        Ok(LlmCompletionResponse {
            content,
            tool_calls,
            usage,
            model_id: self.model_id.clone(),
            reasoning_content,
        })
    }
}

#[async_trait]
impl LlmProvider for GenAiProvider {
    async fn test_connection(&self) -> Result<String, LlmError> {
        if self.provider_kind == ModelProviderKind::OpenAiCompatible {
            let url = format!("{}models", self.endpoint_url);
            let mut req = self.http_client.get(&url);
            if !self.api_key.is_empty() {
                req = req.bearer_auth(&self.api_key);
            }
            for (k, v) in &self.headers {
                req = req.header(k.as_str(), v.as_str());
            }
            if let Ok(resp) = req.send().await {
                let status = resp.status();
                if status.is_success() {
                    return Ok(format!(
                        "Connected ({}) to {}",
                        status.as_u16(),
                        self.endpoint_url.trim_end_matches('/')
                    ));
                }
                if status.as_u16() != 404 {
                    let body = resp.text().await.unwrap_or_default();
                    return Err(LlmError::Http(
                        status.as_u16(),
                        self.redactor.redact_str(&body),
                    ));
                }
            }
        }

        if matches!(
            self.provider_kind,
            ModelProviderKind::Anthropic | ModelProviderKind::Gemini
        ) && self.api_key.trim().is_empty()
            && self.headers.is_empty()
        {
            return Err(LlmError::Config(format!(
                "API key is required for {} model `{}`",
                match self.provider_kind {
                    ModelProviderKind::Anthropic => "Anthropic",
                    ModelProviderKind::Gemini => "Gemini",
                    _ => "model",
                },
                self.model_id
            )));
        }

        let probe_req = ChatRequest::from_user("ping");
        let mut probe_opts = ChatOptions::default().with_max_tokens(1);
        if !self.headers.is_empty() {
            let pairs: Vec<(String, String)> = self
                .headers
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            probe_opts = probe_opts.with_extra_headers(Headers::from(pairs));
        }
        self.client
            .exec_chat(self.service_target(), probe_req, Some(&probe_opts))
            .await
            .map_err(|e| map_genai_error(e, &self.redactor))?;

        Ok(format!(
            "Connected to {} ({})",
            match self.provider_kind {
                ModelProviderKind::Anthropic => "Anthropic",
                ModelProviderKind::Gemini => "Gemini",
                _ => self.endpoint_url.trim_end_matches('/'),
            },
            self.model_id
        ))
    }

    async fn complete(
        &self,
        req: LlmCompletionRequest,
    ) -> Result<LlmCompletionResponse, LlmError> {
        let (chat_req, input_chars) = build_chat_request(&req);
        let opts = self.build_options(&req, true);

        match self
            .exec_streaming(chat_req.clone(), &opts, &req, input_chars)
            .await
        {
            Ok(resp) => Ok(resp),
            Err(err) if should_retry_compatible(&err) => {
                // Retry non-streaming without temperature for gateways / reasoning endpoints
                // that reject `stream_options`, `temperature`, or SSE quirks.
                let fallback_opts = self.build_options(&req, false);
                self.exec_non_streaming(chat_req, &fallback_opts, &req, input_chars)
                    .await
            }
            Err(err) => Err(err),
        }
    }
}

fn normalize_base_url(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    format!("{trimmed}/")
}

fn build_chat_request(req: &LlmCompletionRequest) -> (ChatRequest, usize) {
    let mut call_names: HashMap<String, String> = HashMap::new();
    let mut input_chars = 0usize;
    let mut converted: Vec<GenAiChatMessage> = Vec::with_capacity(req.messages.len());

    for msg in &req.messages {
        if let Some(c) = &msg.content {
            input_chars += c.chars().count();
        }
        match msg.role.as_str() {
            "system" => {
                converted.push(GenAiChatMessage::system(
                    msg.content.clone().unwrap_or_default(),
                ));
            }
            "assistant" => {
                let mut parts: Vec<ContentPart> = Vec::new();
                if let Some(text) = &msg.content {
                    if !text.is_empty() {
                        parts.push(ContentPart::Text(text.clone()));
                    }
                }
                if let Some(tcs) = &msg.tool_calls {
                    for tc in tcs {
                        call_names.insert(tc.id.clone(), tc.function.name.clone());
                        let fn_arguments = serde_json::from_str::<Value>(&tc.function.arguments)
                            .unwrap_or_else(|_| json!({}));
                        parts.push(ContentPart::ToolCall(GenAiToolCall {
                            call_id: tc.id.clone(),
                            fn_name: tc.function.name.clone(),
                            fn_arguments,
                            thought_signatures: None,
                        }));
                    }
                }
                if parts.is_empty() {
                    parts.push(ContentPart::Text(String::new()));
                }
                converted.push(GenAiChatMessage::assistant(MessageContent::from_parts(parts)));
            }
            "tool" => {
                let call_id = msg.tool_call_id.clone().unwrap_or_default();
                let content = msg.content.clone().unwrap_or_default();
                let mut tool_resp = GenAiToolResponse::new(call_id.clone(), content);
                if let Some(fn_name) = call_names.get(&call_id) {
                    tool_resp = tool_resp.with_fn_name(fn_name.clone());
                }
                converted.push(GenAiChatMessage::from(tool_resp));
            }
            _ => {
                converted.push(GenAiChatMessage::user(
                    msg.content.clone().unwrap_or_default(),
                ));
            }
        }
    }

    let mut chat_req = ChatRequest::from_messages(converted);
    if !req.tools.is_empty() {
        let tools: Vec<GenAiTool> = req
            .tools
            .iter()
            .map(|t| {
                GenAiTool::new(t.name.clone())
                    .with_description(t.description.clone())
                    .with_schema(t.parameters.clone())
            })
            .collect();
        chat_req = chat_req.with_tools(tools);
    }

    (chat_req, input_chars)
}

fn map_genai_tool_call(tc: &GenAiToolCall) -> ToolCallRequest {
    let args_str = serde_json::to_string(&tc.fn_arguments).unwrap_or_else(|_| "{}".to_string());
    ToolCallRequest {
        id: tc.call_id.clone(),
        call_type: "function".to_string(),
        function: FunctionCallSpec {
            name: tc.fn_name.clone(),
            arguments: args_str,
        },
    }
}

fn normalize_usage(
    raw: Option<&GenAiUsage>,
    input_chars: usize,
    output_chars: usize,
) -> TokenUsage {
    if let Some(u) = raw {
        let pt = u.prompt_tokens.unwrap_or(0).max(0) as u64;
        let ct = u.completion_tokens.unwrap_or(0).max(0) as u64;
        let tt_raw = u.total_tokens.unwrap_or(0).max(0) as u64;
        let cached = u
            .prompt_tokens_details
            .as_ref()
            .and_then(|d| d.cached_tokens)
            .unwrap_or(0)
            .max(0) as u64;
        let reasoning = u
            .completion_tokens_details
            .as_ref()
            .and_then(|d| d.reasoning_tokens)
            .unwrap_or(0)
            .max(0) as u64;
        let tt = if tt_raw > 0 { tt_raw } else { pt + ct };
        if pt > 0 || ct > 0 || tt > 0 {
            return TokenUsage {
                prompt_tokens: pt,
                completion_tokens: ct,
                total_tokens: tt,
                cached_prompt_tokens: cached,
                reasoning_tokens: reasoning,
                estimated: false,
            };
        }
    }

    if input_chars > 0 || output_chars > 0 {
        let est_in = ((input_chars / 4) as u64).max(1);
        let est_out = ((output_chars / 4) as u64).max(if output_chars > 0 { 1 } else { 0 });
        return TokenUsage {
            prompt_tokens: est_in,
            completion_tokens: est_out,
            total_tokens: est_in + est_out,
            cached_prompt_tokens: 0,
            reasoning_tokens: 0,
            estimated: true,
        };
    }

    TokenUsage::default()
}

fn should_retry_compatible(err: &LlmError) -> bool {
    match err {
        LlmError::Http(code, msg) if matches!(*code, 400 | 422) => {
            let lower = msg.to_ascii_lowercase();
            lower.contains("temperature")
                || lower.contains("stream_options")
                || lower.contains("include_usage")
                || lower.contains("stream")
                || lower.contains("unsupported")
        }
        _ => false,
    }
}

fn map_genai_error(err: genai::Error, redactor: &SecretRedactor) -> LlmError {
    match &err {
        genai::Error::WebModelCall { webc_error, .. }
        | genai::Error::WebAdapterCall { webc_error, .. } => {
            if let Some(status) = webc_error.status() {
                let msg = redactor.redact_str(&err.to_string());
                return LlmError::Http(status.as_u16(), msg);
            }
            LlmError::Transport(redactor.redact_str(&err.to_string()))
        }
        genai::Error::RequiresApiKey { .. }
        | genai::Error::NoAuthData { .. }
        | genai::Error::NoAuthResolver { .. } => {
            LlmError::Config(redactor.redact_str(&err.to_string()))
        }
        genai::Error::ChatResponse { body, .. } => {
            LlmError::Http(400, redactor.redact_str(&body.to_string()))
        }
        _ => LlmError::Transport(redactor.redact_str(&err.to_string())),
    }
}
