use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;
use std::time::Duration;

fn shared_genai_client() -> Result<Client, LlmError> {
    static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            crate::ensure_tls_provider();
            Client::new().map_err(|e| e.to_string())
        })
        .clone()
        .map_err(LlmError::Transport)
}

use async_trait::async_trait;
use futures::StreamExt;
use genai::adapter::AdapterKind;
use genai::chat::{
    ChatMessage as GenAiChatMessage, ChatOptions, ChatRequest, ChatResponseFormat, ChatStreamEvent,
    ContentPart, JsonSpec, MessageContent, Tool as GenAiTool, ToolCall as GenAiToolCall,
    ToolChoice as GenAiToolChoice, ToolResponse as GenAiToolResponse, Usage as GenAiUsage,
};
use genai::resolver::{AuthData, Endpoint};
use genai::{Client, Headers, ModelIden, ServiceTarget};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::config::models::{ModelConfig, ModelKind, ModelProviderKind};
use crate::config::secrets::{SecretRedactor, SecretResolver};
use crate::registry::UnifiedToolInfo;

use super::embeddings::{embed_gemini_genai, embed_openai_http};
use super::{
    FunctionCallSpec, LlmCompletionRequest, LlmCompletionResponse, LlmError, LlmProvider,
    ResponseFormatChoice, TokenUsage, ToolCallRequest,
};

pub struct GenAiProvider {
    client: Client,
    http_client: reqwest::Client,
    model_kind: ModelKind,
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
            ModelProviderKind::OpenAiResponses => AdapterKind::OpenAIResp,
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
                ModelProviderKind::OpenAiCompatible
                | ModelProviderKind::OpenAiResponses
                | ModelProviderKind::Mock => {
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

        crate::ensure_tls_provider();
        let http_client = crate::registry::ts_http::shared_http_client();
        let client = shared_genai_client()?;

        Ok(Self {
            client,
            http_client,
            model_kind: model.kind,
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
        build_chat_options(req, &self.headers, include_temperature, self.is_reasoning_model())
    }

    async fn exec_streaming(
        &self,
        chat_req: ChatRequest,
        opts: &ChatOptions,
        req: &LlmCompletionRequest,
        input_chars: usize,
        codec: &ToolNameCodec,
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
            .map(|calls| {
                calls
                    .into_iter()
                    .map(|tc| map_genai_tool_call(&tc, codec))
                    .collect()
            })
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
        codec: &ToolNameCodec,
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
            .map(|tc| map_genai_tool_call(tc, codec))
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
        if self.model_kind == ModelKind::Embedding {
            if self.provider_kind == ModelProviderKind::Gemini
                && self.api_key.trim().is_empty()
                && self.headers.is_empty()
            {
                return Err(LlmError::Config(format!(
                    "API key is required for Gemini model `{}`",
                    self.model_id
                )));
            }
            let vecs = self.embed(&["ping".to_string()]).await?;
            let dim = vecs.first().map_or(0, Vec::len);
            return Ok(format!(
                "Connected embedding endpoint {} ({}, dim={dim})",
                match self.provider_kind {
                    ModelProviderKind::Gemini => "Gemini",
                    _ => self.endpoint_url.trim_end_matches('/'),
                },
                self.model_id
            ));
        }

        if matches!(
            self.provider_kind,
            ModelProviderKind::OpenAiCompatible | ModelProviderKind::OpenAiResponses
        ) {
            let url = format!("{}models", self.endpoint_url);
            let mut req = self.http_client.get(&url).timeout(Duration::from_secs(12));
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
        let (chat_req, input_chars, codec) = build_chat_request(&req);
        let opts = self.build_options(&req, true);

        match self
            .exec_streaming(chat_req.clone(), &opts, &req, input_chars, &codec)
            .await
        {
            Ok(resp) => Ok(resp),
            Err(err) if should_retry_compatible(&err) => {
                // Retry non-streaming without temperature for gateways / reasoning endpoints
                // that reject `stream_options`, `temperature`, or SSE quirks.
                let fallback_opts = self.build_options(&req, false);
                self.exec_non_streaming(chat_req, &fallback_opts, &req, input_chars, &codec)
                    .await
            }
            Err(err) => Err(err),
        }
    }

    async fn embed(&self, inputs: &[String]) -> Result<Vec<Vec<f32>>, LlmError> {
        match self.provider_kind {
            ModelProviderKind::OpenAiCompatible
            | ModelProviderKind::OpenAiResponses
            | ModelProviderKind::Mock => {
                embed_openai_http(
                    &self.http_client,
                    &self.endpoint_url,
                    &self.api_key,
                    &self.model_id,
                    &self.headers,
                    &self.redactor,
                    inputs,
                )
                .await
            }
            ModelProviderKind::Gemini => {
                embed_gemini_genai(
                    &self.client,
                    &self.endpoint_url,
                    &self.api_key,
                    &self.model_id,
                    &self.headers,
                    &self.redactor,
                    inputs,
                )
                .await
            }
            ModelProviderKind::Anthropic => Err(LlmError::Config(
                "Anthropic provider does not support embeddings".to_string(),
            )),
        }
    }
}

const MAX_WIRE_TOOL_NAME_LEN: usize = 64;

fn is_valid_wire_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_WIRE_TOOL_NAME_LEN
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn sanitize_wire_tool_name(raw: &str) -> String {
    let mut sanitized = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch == '.' {
            sanitized.push_str("__");
        } else if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            sanitized.push(ch);
        } else {
            sanitized.push('_');
        }
    }
    if sanitized.is_empty() {
        sanitized.push_str("tool");
    }
    if sanitized.len() <= MAX_WIRE_TOOL_NAME_LEN {
        return sanitized;
    }
    let digest = Sha256::digest(raw.as_bytes());
    let hash8 = format!(
        "{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3]
    );
    format!("{}_{}", &sanitized[..55], hash8)
}

/// Bidirectional mapper between Marklet canonical tool names (e.g. `codegraph.codegraph_explore`)
/// and provider-safe wire names matching `^[a-zA-Z0-9_-]+$` up to 64 characters.
struct ToolNameCodec {
    to_wire: HashMap<String, String>,
    from_wire: HashMap<String, String>,
}

impl ToolNameCodec {
    fn from_tools(tools: &[UnifiedToolInfo]) -> Self {
        let mut to_wire = HashMap::with_capacity(tools.len());
        let mut from_wire = HashMap::with_capacity(tools.len());

        // Pass 1: Keep already-valid wire names untouched so local/canonical names don't drift.
        for tool in tools {
            if is_valid_wire_tool_name(&tool.name)
                && !to_wire.contains_key(&tool.name)
                && !from_wire.contains_key(&tool.name)
            {
                to_wire.insert(tool.name.clone(), tool.name.clone());
                from_wire.insert(tool.name.clone(), tool.name.clone());
            }
        }

        // Pass 2: Sanitize dotted/special/long names and resolve any collisions cleanly.
        for tool in tools {
            if to_wire.contains_key(&tool.name) {
                continue;
            }
            let base = sanitize_wire_tool_name(&tool.name);
            let mut candidate = base.clone();
            let mut suffix_num = 2usize;
            while from_wire.contains_key(&candidate) {
                let suffix = format!("_{suffix_num}");
                let max_prefix = MAX_WIRE_TOOL_NAME_LEN.saturating_sub(suffix.len());
                let prefix_len = base.len().min(max_prefix);
                candidate = format!("{}{}", &base[..prefix_len], suffix);
                suffix_num += 1;
            }
            to_wire.insert(tool.name.clone(), candidate.clone());
            from_wire.insert(candidate, tool.name.clone());
        }

        Self { to_wire, from_wire }
    }

    fn encode(&self, canonical: &str) -> String {
        self.to_wire
            .get(canonical)
            .cloned()
            .unwrap_or_else(|| sanitize_wire_tool_name(canonical))
    }

    fn decode(&self, wire: &str) -> String {
        self.from_wire
            .get(wire)
            .cloned()
            .unwrap_or_else(|| wire.to_string())
    }
}

fn build_chat_options(
    req: &LlmCompletionRequest,
    headers: &BTreeMap<String, String>,
    include_temperature: bool,
    is_reasoning_model: bool,
) -> ChatOptions {
    let mut opts = ChatOptions::default()
        .with_capture_usage(true)
        .with_capture_content(true)
        .with_capture_tool_calls(true)
        .with_capture_reasoning_content(true)
        .with_normalize_reasoning_content(true);

    if include_temperature && !is_reasoning_model {
        opts = opts.with_temperature(req.temperature as f64);
    }

    if req.disable_tool_calls && !req.tools.is_empty() {
        opts = opts.with_tool_choice(GenAiToolChoice::None);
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

    if !headers.is_empty() {
        let pairs: Vec<(String, String)> =
            headers.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        opts = opts.with_extra_headers(Headers::from(pairs));
    }

    opts
}

fn normalize_base_url(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    format!("{trimmed}/")
}

fn build_chat_request(req: &LlmCompletionRequest) -> (ChatRequest, usize, ToolNameCodec) {
    let codec = ToolNameCodec::from_tools(&req.tools);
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
                        let wire_name = codec.encode(&tc.function.name);
                        call_names.insert(tc.id.clone(), wire_name.clone());
                        let fn_arguments = serde_json::from_str::<Value>(&tc.function.arguments)
                            .unwrap_or_else(|_| json!({}));
                        parts.push(ContentPart::ToolCall(GenAiToolCall {
                            call_id: tc.id.clone(),
                            fn_name: wire_name,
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
                let text = msg.content.clone().unwrap_or_default();
                if msg.images.is_empty() {
                    converted.push(GenAiChatMessage::user(text));
                } else {
                    let mut parts = Vec::with_capacity(msg.images.len() + 1);
                    if !text.is_empty() {
                        parts.push(ContentPart::from_text(text));
                    }
                    for img in &msg.images {
                        parts.push(ContentPart::from_binary_base64(
                            img.mime_type.clone(),
                            std::sync::Arc::<str>::from(img.data_base64.as_str()),
                            img.name.clone(),
                        ));
                    }
                    converted.push(GenAiChatMessage::user(MessageContent::from_parts(parts)));
                }
            }
        }
    }

    let mut chat_req = ChatRequest::from_messages(converted);
    if !req.tools.is_empty() {
        let tools: Vec<GenAiTool> = req
            .tools
            .iter()
            .map(|t| {
                GenAiTool::new(codec.encode(&t.name))
                    .with_description(t.description.clone())
                    .with_schema(t.parameters.clone())
            })
            .collect();
        chat_req = chat_req.with_tools(tools);
    }

    (chat_req, input_chars, codec)
}

fn map_genai_tool_call(tc: &GenAiToolCall, codec: &ToolNameCodec) -> ToolCallRequest {
    let args_str = serde_json::to_string(&tc.fn_arguments).unwrap_or_else(|_| "{}".to_string());
    ToolCallRequest {
        id: tc.call_id.clone(),
        call_type: "function".to_string(),
        function: FunctionCallSpec {
            name: codec.decode(&tc.fn_name),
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

pub(super) fn map_genai_error(err: genai::Error, redactor: &SecretRedactor) -> LlmError {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::ChatMessage;
    use crate::registry::UnifiedToolSource;

    fn dummy_tool(name: &str) -> UnifiedToolInfo {
        UnifiedToolInfo {
            name: name.to_string(),
            display_name: None,
            source: UnifiedToolSource::Bash,
            description: format!("Tool {name}"),
            parameters: json!({"type": "object", "properties": {}}),
            output_schema: None,
            require_approval: false,
            side_effect: false,
            approval_timeout_ms: None,
            timeout_ms: 5_000,
            max_output_chars: 4_000,
        }
    }

    #[test]
    fn codec_sanitizes_dotted_names_preserves_valid_and_disambiguates_collisions() {
        let overlong = format!("codegraph.{}", "very_long_symbol_name_".repeat(4));
        let tools = vec![
            dummy_tool("capture-wecom-message"),
            dummy_tool("wecom_notify"),
            dummy_tool("codegraph.codegraph_explore"),
            dummy_tool("charts.render_chart"),
            dummy_tool("codegraph__explore"),
            dummy_tool("codegraph.explore"),
            dummy_tool(&overlong),
        ];

        let codec = ToolNameCodec::from_tools(&tools);

        // 1 & 2: Valid non-dotted names stay unchanged; dotted MCP names use `__`
        assert_eq!(codec.encode("capture-wecom-message"), "capture-wecom-message");
        assert_eq!(codec.encode("wecom_notify"), "wecom_notify");
        assert_eq!(
            codec.encode("codegraph.codegraph_explore"),
            "codegraph__codegraph_explore"
        );
        assert_eq!(codec.encode("charts.render_chart"), "charts__render_chart");

        // 3: Collision disambiguation (`codegraph__explore` vs `codegraph.explore`)
        assert_eq!(codec.encode("codegraph__explore"), "codegraph__explore");
        assert_eq!(codec.encode("codegraph.explore"), "codegraph__explore_2");
        assert_eq!(codec.decode("codegraph__explore"), "codegraph__explore");
        assert_eq!(codec.decode("codegraph__explore_2"), "codegraph.explore");

        // 4: Overlong names deterministically cap at <= 64 valid wire characters and round-trip
        let wire_long = codec.encode(&overlong);
        assert!(wire_long.len() <= MAX_WIRE_TOOL_NAME_LEN);
        assert!(is_valid_wire_tool_name(&wire_long));
        assert_eq!(codec.decode(&wire_long), overlong);

        // Every encoded wire name matches ^[a-zA-Z0-9_-]+$ and round-trips to its canonical name
        for t in &tools {
            let wire = codec.encode(&t.name);
            assert!(
                is_valid_wire_tool_name(&wire),
                "wire name `{wire}` for `{}` must be valid",
                t.name
            );
            assert_eq!(codec.decode(&wire), t.name);
        }
    }

    #[test]
    fn build_chat_request_and_map_genai_tool_call_round_trip_canonical_names() {
        let req = LlmCompletionRequest {
            messages: vec![
                ChatMessage::user("Query login handler"),
                ChatMessage {
                    role: "assistant".to_string(),
                    content: None,
                    images: Vec::new(),
                    tool_calls: Some(vec![ToolCallRequest {
                        id: "call_1".to_string(),
                        call_type: "function".to_string(),
                        function: FunctionCallSpec {
                            name: "codegraph.codegraph_explore".to_string(),
                            arguments: r#"{"query":"login"}"#.to_string(),
                        },
                    }]),
                    tool_call_id: None,
                },
                ChatMessage {
                    role: "tool".to_string(),
                    content: Some("matched loginHandler".to_string()),
                    images: Vec::new(),
                    tool_calls: None,
                    tool_call_id: Some("call_1".to_string()),
                },
            ],
            tools: vec![
                dummy_tool("codegraph.codegraph_explore"),
                dummy_tool("wecom_notify"),
            ],
            disable_tool_calls: false,
            output_schema: None,
            response_format_mode: None,
            temperature: 0.3,
            stream_tx: None,
        };

        let opts_normal = build_chat_options(&req, &BTreeMap::new(), true, false);
        assert_eq!(opts_normal.tool_choice, None);

        let mut req_wrapup = req.clone();
        req_wrapup.disable_tool_calls = true;
        let opts_wrapup = build_chat_options(&req_wrapup, &BTreeMap::new(), true, false);
        assert_eq!(opts_wrapup.tool_choice, Some(GenAiToolChoice::None));

        let (chat_req, _input_chars, codec) = build_chat_request(&req);
        let req_tools = chat_req.tools.as_ref().expect("tools included");
        let wire_tool_names: Vec<&str> = req_tools.iter().map(|t| t.name.as_ref()).collect();
        assert_eq!(
            wire_tool_names,
            vec!["codegraph__codegraph_explore", "wecom_notify"]
        );

        let assistant_tcs = chat_req.messages[1].content.tool_calls();
        assert_eq!(assistant_tcs.len(), 1);
        assert_eq!(assistant_tcs[0].fn_name, "codegraph__codegraph_explore");

        let tool_resps = chat_req.messages[2].content.tool_responses();
        assert_eq!(tool_resps.len(), 1);
        assert_eq!(
            tool_resps[0].fn_name.as_deref(),
            Some("codegraph__codegraph_explore")
        );

        let mapped = map_genai_tool_call(
            &GenAiToolCall {
                call_id: "call_2".to_string(),
                fn_name: "codegraph__codegraph_explore".to_string(),
                fn_arguments: json!({"query": "riskAssessment"}),
                thought_signatures: None,
            },
            &codec,
        );
        assert_eq!(mapped.function.name, "codegraph.codegraph_explore");
    }

    #[test]
    fn build_chat_request_builds_multipart_user_message_for_images() {
        let req = LlmCompletionRequest {
            messages: vec![ChatMessage::user_with_images(
                "Describe the receipt",
                vec![crate::llm::ImageAttachment {
                    mime_type: "image/png".to_string(),
                    data_base64: "iVBORw0KGgo=".to_string(),
                    name: Some("receipt.png".to_string()),
                }],
            )],
            tools: Vec::new(),
            disable_tool_calls: true,
            output_schema: None,
            response_format_mode: None,
            temperature: 0.2,
            stream_tx: None,
        };
        let (chat_req, _, _) = build_chat_request(&req);
        assert_eq!(chat_req.messages.len(), 1);
        let parts = chat_req.messages[0].content.parts();
        assert_eq!(parts.len(), 2);
        assert!(matches!(parts[0], ContentPart::Text(_)));
        assert!(matches!(parts[1], ContentPart::Binary(_)));
    }
}
