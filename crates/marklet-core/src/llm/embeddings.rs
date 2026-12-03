use std::collections::BTreeMap;

use genai::adapter::AdapterKind;
use genai::embed::{EmbedOptions, EmbedRequest};
use genai::resolver::{AuthData, Endpoint};
use genai::{Client, Headers, ModelIden, ServiceTarget};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::config::secrets::SecretRedactor;

use super::genai_adapter::map_genai_error;
use super::LlmError;

const EMBED_BATCH_SIZE: usize = 64;
const MOCK_EMBED_DIM: usize = 128;

#[derive(Debug, Deserialize)]
struct OpenAiEmbedResponse {
    data: Vec<OpenAiEmbedItem>,
}

#[derive(Debug, Deserialize)]
struct OpenAiEmbedItem {
    #[serde(default)]
    index: usize,
    embedding: Vec<f32>,
}

/// Executes batch embeddings against an OpenAI-compatible `/embeddings` HTTP endpoint.
pub(super) async fn embed_openai_http(
    http_client: &reqwest::Client,
    endpoint_url: &str,
    api_key: &str,
    model_id: &str,
    headers: &BTreeMap<String, String>,
    redactor: &SecretRedactor,
    inputs: &[String],
) -> Result<Vec<Vec<f32>>, LlmError> {
    if inputs.is_empty() {
        return Ok(Vec::new());
    }
    let url = format!("{endpoint_url}embeddings");
    let mut all_vectors = Vec::with_capacity(inputs.len());

    for chunk in inputs.chunks(EMBED_BATCH_SIZE) {
        let mut req = http_client.post(&url).json(&json!({
            "model": model_id,
            "input": chunk,
        }));
        if !api_key.trim().is_empty() {
            req = req.bearer_auth(api_key);
        }
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let resp = req
            .send()
            .await
            .map_err(|e| LlmError::Transport(redactor.redact_str(&e.to_string())))?;
        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| LlmError::Transport(redactor.redact_str(&e.to_string())))?;
        if !status.is_success() {
            return Err(LlmError::Http(
                status.as_u16(),
                redactor.redact_str(body.trim()),
            ));
        }

        let mut parsed: OpenAiEmbedResponse = serde_json::from_str(&body)
            .map_err(|e| LlmError::Transport(format!("invalid embedding response JSON: {e}")))?;
        parsed.data.sort_by_key(|item| item.index);
        if parsed.data.len() != chunk.len() {
            return Err(LlmError::Transport(format!(
                "embedding response count mismatch: expected {}, got {}",
                chunk.len(),
                parsed.data.len()
            )));
        }
        for item in parsed.data {
            if item.embedding.is_empty() {
                return Err(LlmError::Transport(
                    "embedding endpoint returned an empty vector".to_string(),
                ));
            }
            all_vectors.push(item.embedding);
        }
    }

    Ok(all_vectors)
}

/// Executes batch embeddings via `genai`'s Gemini adapter.
pub(super) async fn embed_gemini_genai(
    client: &Client,
    endpoint_url: &str,
    api_key: &str,
    model_id: &str,
    headers: &BTreeMap<String, String>,
    redactor: &SecretRedactor,
    inputs: &[String],
) -> Result<Vec<Vec<f32>>, LlmError> {
    if inputs.is_empty() {
        return Ok(Vec::new());
    }
    let mut opts = EmbedOptions::new();
    if !headers.is_empty() {
        let pairs: Vec<(String, String)> =
            headers.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        opts = opts.with_headers(Headers::from(pairs));
    }

    let mut all_vectors = Vec::with_capacity(inputs.len());
    for chunk in inputs.chunks(EMBED_BATCH_SIZE) {
        let target = ServiceTarget {
            endpoint: Endpoint::from_owned(endpoint_url.to_string()),
            auth: AuthData::from_single(api_key.to_string()),
            model: ModelIden::new(AdapterKind::Gemini, model_id.to_string()),
        };
        let resp = client
            .exec_embed(target, EmbedRequest::new_batch(chunk.to_vec()), Some(&opts))
            .await
            .map_err(|e| map_genai_error(e, redactor))?;
        let vecs = resp.into_vectors();
        if vecs.len() != chunk.len() {
            return Err(LlmError::Transport(format!(
                "embedding response count mismatch: expected {}, got {}",
                chunk.len(),
                vecs.len()
            )));
        }
        all_vectors.extend(vecs);
    }

    Ok(all_vectors)
}

/// Generates a deterministic unit-normalized hash embedding vector for offline tests.
pub(super) fn deterministic_hash_embedding(text: &str) -> Vec<f32> {
    let mut vec = vec![0.0f32; MOCK_EMBED_DIM];
    let mut ascii_buf = String::new();
    let mut prev_cjk: Option<char> = None;

    let mut add_feature = |feat: &str, weight: f32| {
        let digest = Sha256::digest(feat.as_bytes());
        let idx = usize::from(u16::from_le_bytes([digest[0], digest[1]])) % MOCK_EMBED_DIM;
        let sign = if digest[2] & 1 == 0 { 1.0 } else { -1.0 };
        vec[idx] += sign * weight;
    };

    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            ascii_buf.push(ch.to_ascii_lowercase());
            prev_cjk = None;
        } else {
            if !ascii_buf.is_empty() {
                add_feature(&ascii_buf, 1.0);
                ascii_buf.clear();
            }
            if is_cjk_char(ch) {
                let mut uni = [0u8; 4];
                add_feature(ch.encode_utf8(&mut uni), 0.7);
                if let Some(prev) = prev_cjk {
                    let mut bigram = String::with_capacity(8);
                    bigram.push(prev);
                    bigram.push(ch);
                    add_feature(&bigram, 1.2);
                }
                prev_cjk = Some(ch);
            } else {
                prev_cjk = None;
            }
        }
    }
    if !ascii_buf.is_empty() {
        add_feature(&ascii_buf, 1.0);
    }

    let norm = vec.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm > 0.0 {
        for v in &mut vec {
            *v /= norm;
        }
    } else {
        vec[0] = 1.0;
    }
    vec
}

fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF
            | 0x3400..=0x4DBF
            | 0xF900..=0xFAFF
            | 0x3040..=0x309F
            | 0x30A0..=0x30FF
            | 0xAC00..=0xD7AF
    )
}
