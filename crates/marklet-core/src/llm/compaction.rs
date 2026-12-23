use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;

use crate::config::models::ModelConfig;
use crate::registry::UnifiedToolInfo;

use super::{ChatMessage, LlmError};

const DEFAULT_CONTEXT_WINDOW_TOKENS: u64 = 128_000;

fn citation_token_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[S\d+\]").expect("valid citation token regex"))
}

fn anchor_token_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?x)
            \[S\d+\]
            | [0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}
            | GFHAL-\d+
            | \bF\d{6,12}\b
            | /(?:[A-Za-z0-9._-]+/)+[A-Za-z0-9._-]+
            | \b[A-Za-z0-9_.-]+\.(?:rs|ts|tsx|go|py|md|yaml|yml):\d+\b
            | \b\d{3,6}\*{2,6}\d{2,6}\b
            | \b0\d{7,15}\b
            ",
        )
        .expect("valid anchor token regex")
    })
}

/// Resolves the effective context window (in tokens) for a model configuration.
pub fn effective_context_window_tokens(model: &ModelConfig) -> u64 {
    if let Some(cw) = model.context_window
        && cw >= 1_024
    {
        return cw;
    }
    let lower = model.model_id.to_ascii_lowercase();
    if lower.contains("32k") {
        32_768
    } else if lower.contains("64k") {
        65_536
    } else {
        DEFAULT_CONTEXT_WINDOW_TOKENS
    }
}

/// Estimates token count for text with CJK/UTF-8 awareness.
/// ASCII characters count at ~4 chars/token; non-ASCII characters count at 1 token each.
pub fn estimate_text_tokens(text: &str) -> u64 {
    if text.is_empty() {
        return 0;
    }
    let mut ascii_chars = 0u64;
    let mut non_ascii_chars = 0u64;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii_chars += 1;
        } else {
            non_ascii_chars += 1;
        }
    }
    ascii_chars.div_ceil(4) + non_ascii_chars
}

/// Estimates total prompt tokens for messages + declared tool schemas.
pub fn estimate_request_tokens(messages: &[ChatMessage], tools: &[UnifiedToolInfo]) -> u64 {
    let mut total = 0u64;
    for msg in messages {
        total += 8;
        if let Some(content) = msg.content.as_deref() {
            total += estimate_text_tokens(content);
        }
        total += (msg.images.len() as u64) * 768;
        if let Some(tcs) = msg.tool_calls.as_ref() {
            for tc in tcs {
                total += 8
                    + estimate_text_tokens(&tc.function.name)
                    + estimate_text_tokens(&tc.function.arguments);
            }
        }
        if let Some(id) = msg.tool_call_id.as_deref() {
            total += estimate_text_tokens(id);
        }
    }
    for tool in tools {
        let params_str = tool.parameters.to_string();
        total += 16
            + estimate_text_tokens(&tool.name)
            + estimate_text_tokens(&tool.description)
            + estimate_text_tokens(&params_str);
    }
    total
}

fn push_unique_limited(out: &mut Vec<String>, seen: &mut HashSet<String>, item: String, max_items: usize) {
    if out.len() >= max_items {
        return;
    }
    let trimmed = item.trim();
    if trimmed.is_empty() {
        return;
    }
    if seen.insert(trimmed.to_string()) {
        out.push(trimmed.to_string());
    }
}

fn clip_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_string();
    }
    if max_chars <= 3 {
        return text.chars().take(max_chars).collect();
    }
    let mut out: String = text.chars().take(max_chars - 3).collect();
    out.push_str("...");
    out
}

fn is_error_or_status_line(lower: &str) -> bool {
    lower.contains("error")
        || lower.contains("[err]")
        || lower.contains("panic")
        || lower.contains("exception")
        || lower.contains("failed")
        || lower.contains("statuscode")
        || lower.contains("status_code")
        || lower.contains("报错")
        || lower.contains("异常")
        || lower.contains("失败")
        || lower.contains("超时")
}

fn is_identifier_line(lower: &str) -> bool {
    lower.contains("traceid")
        || lower.contains("trace_id")
        || lower.contains("trace id")
        || lower.contains("x_request_id")
        || lower.contains("source_id")
        || lower.contains("sourceid")
        || lower.contains("gfhal-")
}

/// Deterministically compacts `raw` within `max_chars` characters (UTF-8 safe) while preserving
/// head context, tail context, `[S<n>]` citation markers, errors, trace IDs, routes, and accounts.
pub fn compact_text_preserving_anchors(raw: &str, max_chars: usize, label: &str) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let chars: Vec<char> = raw.chars().collect();
    let orig_chars = chars.len();
    if orig_chars <= max_chars {
        return raw.to_string();
    }
    if max_chars < 160 {
        return clip_chars(raw, max_chars);
    }

    let label_clean = if label.trim().is_empty() {
        "content"
    } else {
        label.trim()
    };
    let marker_base = format!(
        "\n...[auto-compacted {label_clean}: {orig_chars} chars; key anchors preserved]...\n"
    );
    let marker_chars = marker_base.chars().count();
    if max_chars <= marker_chars + 48 {
        return clip_chars(raw, max_chars);
    }

    let usable = max_chars - marker_chars;
    let head_budget = (usable * 35) / 100;
    let tail_budget = (usable * 25) / 100;
    let anchors_budget = usable.saturating_sub(head_budget + tail_budget);

    // Choose head end on newline boundary if nearby so lines aren't torn mid-token.
    let mut head_end = head_budget.min(orig_chars);
    if head_end > 24 && head_end < orig_chars {
        let min_search = (head_end * 4) / 5;
        if let Some(pos) = (min_search..head_end).rev().find(|&i| chars[i] == '\n') {
            head_end = pos;
        }
    }

    // Choose tail start on newline boundary after head_end.
    let min_tail_start = orig_chars.saturating_sub(tail_budget).max(head_end);
    let mut tail_start = min_tail_start;
    if tail_start > head_end && tail_start < orig_chars {
        let max_search = (tail_start + ((orig_chars - tail_start) / 5)).min(orig_chars);
        if let Some(pos) = (tail_start..max_search).find(|&i| chars[i] == '\n')
            && pos + 1 < orig_chars
        {
            tail_start = pos + 1;
        }
    }

    let head: String = chars[..head_end].iter().collect();
    let middle: String = chars[head_end..tail_start].iter().collect();
    let tail: String = chars[tail_start..].iter().collect();

    let mut anchors_section = String::new();
    if anchors_budget >= 24 && !middle.trim().is_empty() {
        let mut missing_citations: Vec<String> = Vec::new();
        let mut seen_cits: HashSet<String> = HashSet::new();
        for m in citation_token_regex().find_iter(&middle) {
            let tok = m.as_str();
            if !head.contains(tok) && !tail.contains(tok) && seen_cits.insert(tok.to_string()) {
                missing_citations.push(tok.to_string());
            }
        }

        let mut error_lines: Vec<String> = Vec::new();
        let mut id_lines: Vec<String> = Vec::new();
        let mut seen_lines: HashSet<String> = HashSet::new();
        let mut inline_tokens: Vec<String> = Vec::new();
        let mut seen_tokens: HashSet<String> = HashSet::new();

        for line in middle.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty()
                || trimmed.starts_with("...[auto-compacted ")
                || trimmed.starts_with("Citations:")
                || trimmed.starts_with("Key anchors:")
            {
                for m in anchor_token_regex().find_iter(trimmed) {
                    let tok = m.as_str();
                    if !tok.starts_with("[S") && !head.contains(tok) && !tail.contains(tok) {
                        push_unique_limited(&mut inline_tokens, &mut seen_tokens, tok.to_string(), 16);
                    }
                }
                continue;
            }
            let lower = trimmed.to_ascii_lowercase();
            let has_cit = citation_token_regex().is_match(trimmed)
                || lower.contains("source_id")
                || lower.contains("sourceid");
            let is_err = is_error_or_status_line(&lower);
            let is_id = is_identifier_line(&lower) || anchor_token_regex().is_match(trimmed);

            if trimmed.chars().count() <= 220 {
                if has_cit || is_err {
                    push_unique_limited(&mut error_lines, &mut seen_lines, trimmed.to_string(), 10);
                } else if is_id {
                    push_unique_limited(&mut id_lines, &mut seen_lines, trimmed.to_string(), 8);
                }
            } else {
                // Large minified single-line JSON or log: extract anchor windows and standalone tokens.
                for m in anchor_token_regex().find_iter(trimmed) {
                    push_unique_limited(
                        &mut inline_tokens,
                        &mut seen_tokens,
                        m.as_str().to_string(),
                        16,
                    );
                }
                if has_cit || is_err {
                    let snippet = clip_chars(trimmed, 180);
                    push_unique_limited(&mut error_lines, &mut seen_lines, snippet, 6);
                }
            }
        }

        let mut digest_parts: Vec<String> = Vec::new();
        if !missing_citations.is_empty() {
            digest_parts.push(format!("Citations: {}", missing_citations.join(" ")));
        }
        if !inline_tokens.is_empty() {
            digest_parts.push(format!("Key anchors: {}", inline_tokens.join(", ")));
        }
        for l in error_lines.into_iter().chain(id_lines) {
            digest_parts.push(l);
        }

        if !digest_parts.is_empty() {
            let mut acc = String::new();
            for part in digest_parts {
                let candidate = if acc.is_empty() {
                    part
                } else {
                    format!("{acc}\n{part}")
                };
                if candidate.chars().count() + 1 <= anchors_budget {
                    acc = candidate;
                } else if acc.is_empty() {
                    acc = clip_chars(&candidate, anchors_budget.saturating_sub(1));
                    break;
                } else {
                    break;
                }
            }
            if !acc.is_empty() {
                anchors_section = format!("{acc}\n");
            }
        }
    }

    let mut assembled = format!("{head}{marker_base}{anchors_section}{tail}");
    let assembled_len = assembled.chars().count();
    if assembled_len > max_chars {
        let excess = assembled_len - max_chars;
        // Trim head tail-end first so anchors_section & recent tail survive intact.
        let head_len = head.chars().count();
        if head_len > excess {
            let keep = head_len - excess;
            let trimmed_head: String = head.chars().take(keep).collect();
            assembled = format!("{trimmed_head}{marker_base}{anchors_section}{tail}");
        } else {
            assembled = clip_chars(&assembled, max_chars);
        }
    }
    assembled
}

#[derive(Debug, Clone)]
struct ToolRoundSpan {
    assistant_idx: usize,
    tool_indices: Vec<usize>,
}

fn find_tool_round_spans(messages: &[ChatMessage]) -> Vec<ToolRoundSpan> {
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i < messages.len() {
        let msg = &messages[i];
        if msg.role == "assistant" && msg.tool_calls.as_ref().is_some_and(|v| !v.is_empty()) {
            let mut j = i + 1;
            let mut tool_indices = Vec::new();
            while j < messages.len() && messages[j].role == "tool" {
                tool_indices.push(j);
                j += 1;
            }
            spans.push(ToolRoundSpan {
                assistant_idx: i,
                tool_indices,
            });
            i = j;
        } else {
            i += 1;
        }
    }
    spans
}

fn calibrated_tokens(
    messages: &[ChatMessage],
    tools: &[UnifiedToolInfo],
    token_scale_num_den: Option<(u64, u64)>,
) -> u64 {
    let raw = estimate_request_tokens(messages, tools);
    if let Some((actual, est)) = token_scale_num_den
        && actual > 0
        && est > 0
    {
        let ratio = (actual as f64 / est as f64).clamp(0.8, 2.5);
        ((raw as f64) * ratio).ceil() as u64
    } else {
        raw
    }
}

fn compact_message_content(msg: &mut ChatMessage, cap: usize, label: &str) -> bool {
    let Some(content) = msg.content.as_deref() else {
        return false;
    };
    if content.chars().count() <= cap {
        return false;
    }
    msg.content = Some(compact_text_preserving_anchors(content, cap, label));
    true
}

fn compact_user_prompts_to_fit(
    out: &mut [ChatMessage],
    tools: &[UnifiedToolInfo],
    token_scale_num_den: Option<(u64, u64)>,
    budget_tokens: u64,
) -> bool {
    let user_indices: Vec<usize> = out
        .iter()
        .enumerate()
        .filter(|(_, m)| m.role == "user" && m.content.as_deref().is_some_and(|s| s.chars().count() > 400))
        .map(|(idx, _)| idx)
        .collect();
    if user_indices.is_empty() {
        return false;
    }
    let mut changed = false;
    for attempt in 0..3 {
        let total_toks = calibrated_tokens(out, tools, token_scale_num_den);
        if total_toks <= budget_tokens {
            break;
        }
        let mut user_content_tokens = 0u64;
        for &idx in &user_indices {
            if let Some(c) = out[idx].content.as_deref() {
                user_content_tokens += estimate_text_tokens(c);
            }
        }
        let other_tokens = total_toks.saturating_sub(user_content_tokens);
        if other_tokens >= budget_tokens {
            // Even shrinking users to minimum 400 chars is all we can safely do on user side.
            for &idx in &user_indices {
                changed |= compact_message_content(&mut out[idx], 400, "prompt context");
            }
            break;
        }
        let allowed_user_tokens = budget_tokens.saturating_sub(other_tokens);
        // Apply slight safety shrinkage on retry passes if non-ASCII/scale ratio pushed above budget.
        let divisor = match attempt {
            0 => 10,
            1 => 8,
            _ => 6,
        };
        let target_toks = (allowed_user_tokens * divisor) / 10;
        let ratio = (target_toks as f64 / user_content_tokens.max(1) as f64).min(0.95);
        for &idx in &user_indices {
            if let Some(c) = out[idx].content.as_deref() {
                let chars = c.chars().count();
                let new_cap = ((chars as f64 * ratio).floor() as usize).max(400);
                changed |= compact_message_content(&mut out[idx], new_cap, "prompt context");
            }
        }
    }
    changed
}

/// Proactively compacts multi-round tool outputs (and, if necessary, newest tool outputs / prompt
/// context) before an LLM turn when estimated tokens exceed 75% of the model context window or
/// when multi-round accumulated tool outputs exceed 80,000 characters.
/// Never breaks `assistant.tool_calls` <-> `tool.tool_call_id` wire pairing.
pub fn maybe_proactively_compact_messages(
    messages: &[ChatMessage],
    tools: &[UnifiedToolInfo],
    model: &ModelConfig,
    token_scale_num_den: Option<(u64, u64)>,
) -> (Vec<ChatMessage>, bool) {
    let cw = effective_context_window_tokens(model);
    let budget_tokens = (cw * 3) / 4;
    let rounds = find_tool_round_spans(messages);
    let total_tool_chars: usize = messages
        .iter()
        .filter(|m| m.role == "tool")
        .filter_map(|m| m.content.as_deref())
        .map(|s| s.chars().count())
        .sum();

    let est = calibrated_tokens(messages, tools, token_scale_num_den);
    let over_budget = est > budget_tokens;
    let bloated_multiround = rounds.len() >= 2 && total_tool_chars > 80_000;
    if !over_budget && !bloated_multiround {
        return (messages.to_vec(), false);
    }

    let mut out = messages.to_vec();
    let mut changed = false;

    // Stage 1: preserve initial system/user and newest round untouched; compact older rounds.
    let older_end = rounds.len().saturating_sub(1);
    let old_tool_cap = (budget_tokens as usize)
        .saturating_div(rounds.len().max(1) * 2)
        .clamp(400, 2_400);

    for span in &rounds[..older_end] {
        for &t_idx in &span.tool_indices {
            changed |= compact_message_content(&mut out[t_idx], old_tool_cap, "older tool output");
        }
        if out[span.assistant_idx]
            .content
            .as_deref()
            .is_some_and(|s| s.chars().count() > 2_400)
        {
            changed |=
                compact_message_content(&mut out[span.assistant_idx], 1_200, "older assistant note");
        }
    }

    // Stage 2: if still above 75% budget, tighten older rounds further, then newest round, then prompt.
    if calibrated_tokens(&out, tools, token_scale_num_den) > budget_tokens {
        for span in &rounds[..older_end] {
            for &t_idx in &span.tool_indices {
                changed |= compact_message_content(&mut out[t_idx], 600, "older tool output");
            }
            if out[span.assistant_idx]
                .content
                .as_deref()
                .is_some_and(|s| s.chars().count() > 600)
            {
                changed |=
                    compact_message_content(&mut out[span.assistant_idx], 600, "older assistant note");
            }
        }

        let after_old_tighten = calibrated_tokens(&out, tools, token_scale_num_den);
        if after_old_tighten > budget_tokens
            && let Some(newest) = rounds.last()
            && !newest.tool_indices.is_empty()
        {
            let newest_tool_tokens: u64 = newest
                .tool_indices
                .iter()
                .filter_map(|&idx| out[idx].content.as_deref())
                .map(estimate_text_tokens)
                .sum();
            let non_newest_tokens = after_old_tighten.saturating_sub(newest_tool_tokens);
            let avail_tokens = budget_tokens.saturating_sub(non_newest_tokens).max(200);
            let ratio = (avail_tokens as f64 / newest_tool_tokens.max(1) as f64).min(1.0);
            for &t_idx in &newest.tool_indices {
                if let Some(c) = out[t_idx].content.as_deref() {
                    let orig_chars = c.chars().count();
                    let target_cap = ((orig_chars as f64 * ratio).floor() as usize).max(800);
                    changed |= compact_message_content(&mut out[t_idx], target_cap, "tool output");
                }
            }
            // If tiny context window + many parallel tool calls still exceeds budget after 800-char floor,
            // compact proportionally down to 200 chars so the call stays within budget.
            if calibrated_tokens(&out, tools, token_scale_num_den) > budget_tokens {
                let est_after = calibrated_tokens(&out, tools, token_scale_num_den);
                let rem = budget_tokens.saturating_sub(non_newest_tokens).max(100);
                let cur_newest: u64 = newest
                    .tool_indices
                    .iter()
                    .filter_map(|&idx| out[idx].content.as_deref())
                    .map(estimate_text_tokens)
                    .sum();
                if est_after > budget_tokens && cur_newest > rem {
                    let r2 = (rem as f64 / cur_newest.max(1) as f64).min(0.9);
                    for &t_idx in &newest.tool_indices {
                        if let Some(c) = out[t_idx].content.as_deref() {
                            let target_cap =
                                ((c.chars().count() as f64 * r2).floor() as usize).max(200);
                            changed |=
                                compact_message_content(&mut out[t_idx], target_cap, "tool output");
                        }
                    }
                }
            }
        }

        if calibrated_tokens(&out, tools, token_scale_num_den) > budget_tokens {
            changed |=
                compact_user_prompts_to_fit(&mut out, tools, token_scale_num_den, budget_tokens);
        }
    }

    (out, changed)
}

/// Returns `true` when an `LlmError` indicates prompt/context length overflow from the upstream provider.
pub fn is_context_length_exceeded_error(err: &LlmError) -> bool {
    let msg = match err {
        LlmError::Http(400 | 413 | 422, m) | LlmError::Transport(m) => m,
        _ => return false,
    };
    let lower = msg.to_ascii_lowercase();
    const PATTERNS: &[&str] = &[
        "context_length_exceeded",
        "maximum context length",
        "context window",
        "prompt is too long",
        "input is too long",
        "too many tokens",
        "token limit",
        "max_prompt_tokens",
        "request too large",
        "exceeds the model's maximum",
        "reduce the length of the messages",
        "上下文长度",
        "超过最大长度",
        "输入过长",
    ];
    PATTERNS.iter().any(|p| lower.contains(p) || msg.contains(p))
}

fn messages_text_chars(messages: &[ChatMessage]) -> usize {
    messages
        .iter()
        .map(|m| {
            let c = m.content.as_deref().map(|s| s.chars().count()).unwrap_or(0);
            let tc = m
                .tool_calls
                .as_ref()
                .map(|tcs| {
                    tcs.iter()
                        .map(|t| t.function.name.chars().count() + t.function.arguments.chars().count())
                        .sum::<usize>()
                })
                .unwrap_or(0);
            c + tc
        })
        .sum()
}

/// Reactive compaction after an upstream context-length error.
/// Atomically folds older complete `(assistant + matching tool)` rounds into a digest appended to the
/// initial user prompt, then compacts remaining tool/user payloads toward `50%` (attempt 1) or
/// `25%` (attempt 2) of current character count. Returns `None` if insufficient reduction is possible.
pub fn emergency_compact_for_retry(
    messages: &[ChatMessage],
    attempt: usize,
) -> Option<Vec<ChatMessage>> {
    let current_chars = messages_text_chars(messages);
    if current_chars == 0 {
        return None;
    }

    let pct = if attempt <= 1 { 50usize } else { 25usize };
    let floor = 2_000usize.min((current_chars * 60) / 100).max(200);
    let target_chars = ((current_chars * pct) / 100).max(floor);

    let rounds = find_tool_round_spans(messages);
    let mut out = messages.to_vec();

    if rounds.len() > 1 {
        let older_end = rounds.len() - 1;
        let mut remove_flags = vec![false; out.len()];
        let mut digest_lines = Vec::new();

        for (r_idx, span) in rounds[..older_end].iter().enumerate() {
            remove_flags[span.assistant_idx] = true;
            for &t_idx in &span.tool_indices {
                remove_flags[t_idx] = true;
            }
            let asst = &out[span.assistant_idx];
            let call_descs: Vec<String> = asst
                .tool_calls
                .as_ref()
                .map(|tcs| {
                    tcs.iter()
                        .map(|tc| {
                            let arg_preview = clip_chars(tc.function.arguments.trim(), 120);
                            format!("{}({})", tc.function.name, arg_preview)
                        })
                        .collect()
                })
                .unwrap_or_default();
            digest_lines.push(format!("- Round {} called: {}", r_idx + 1, call_descs.join(", ")));
            if let Some(note) = asst.content.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                digest_lines.push(format!(
                    "  Note: {}",
                    compact_text_preserving_anchors(note, 160, "assistant note")
                ));
            }
            let older_tool_digest_cap =
                (target_chars / (rounds.len().max(2) * 2)).clamp(600, 1_200);
            for &t_idx in &span.tool_indices {
                if let Some(t_out) = out[t_idx].content.as_deref() {
                    let compacted = compact_text_preserving_anchors(
                        t_out,
                        older_tool_digest_cap,
                        "earlier tool",
                    );
                    digest_lines.push(format!("  Result: {compacted}"));
                }
            }
        }

        let digest_raw = digest_lines.join("\n");
        let digest_budget = (target_chars / 4).clamp(400, 3_000);
        let digest =
            compact_text_preserving_anchors(&digest_raw, digest_budget, "earlier rounds");

        out = out
            .into_iter()
            .enumerate()
            .filter_map(|(idx, m)| if remove_flags[idx] { None } else { Some(m) })
            .collect();

        if let Some(user_msg) = out.iter_mut().find(|m| m.role == "user") {
            let existing = user_msg.content.take().unwrap_or_default();
            user_msg.content = Some(format!(
                "{existing}\n\n[Compacted Earlier Tool Rounds]\n{digest}"
            ));
        } else {
            out.insert(
                0,
                ChatMessage::user(format!("[Compacted Earlier Tool Rounds]\n{digest}")),
            );
        }
    }

    // Shrink remaining tool and user contents proportionally until total <= target_chars.
    let mut now_chars = messages_text_chars(&out);
    if now_chars > target_chars {
        let fixed_chars: usize = out
            .iter()
            .map(|m| {
                let is_shrinkable = m.role == "tool" || m.role == "user" || m.role == "system";
                let content_len = if is_shrinkable {
                    0
                } else {
                    m.content.as_deref().map(|s| s.chars().count()).unwrap_or(0)
                };
                let tc_len = m
                    .tool_calls
                    .as_ref()
                    .map(|tcs| {
                        tcs.iter()
                            .map(|t| {
                                t.function.name.chars().count()
                                    + t.function.arguments.chars().count()
                            })
                            .sum::<usize>()
                    })
                    .unwrap_or(0);
                content_len + tc_len
            })
            .sum();

        let shrinkable_chars: usize = out
            .iter()
            .filter(|m| m.role == "tool" || m.role == "user" || m.role == "system")
            .filter_map(|m| m.content.as_deref())
            .map(|s| s.chars().count())
            .sum();

        let allowed_shrinkable = target_chars.saturating_sub(fixed_chars).max(300);
        if shrinkable_chars > allowed_shrinkable {
            // Water-filling cap: preserve shorter prompts/digests while capping oversized payloads.
            let lengths: Vec<usize> = out
                .iter()
                .filter(|m| m.role == "tool" || m.role == "user" || m.role == "system")
                .filter_map(|m| m.content.as_deref())
                .map(|s| s.chars().count())
                .collect();
            let max_len = lengths.iter().copied().max().unwrap_or(0);
            let mut lo = 200usize;
            let mut hi = max_len;
            while lo < hi {
                let mid = (lo + hi + 1) / 2;
                let capped_sum: usize = lengths.iter().map(|&l| l.min(mid)).sum();
                if capped_sum <= allowed_shrinkable {
                    lo = mid;
                } else {
                    hi = mid - 1;
                }
            }
            let water_cap = lo.max(200);
            for msg in &mut out {
                let label = match msg.role.as_str() {
                    "tool" => "tool output",
                    "system" => "system prompt",
                    "user" => "prompt context",
                    _ => continue,
                };
                compact_message_content(msg, water_cap, label);
            }
        }
        now_chars = messages_text_chars(&out);
    }

    if now_chars < (current_chars * 85) / 100 {
        Some(out)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;
    use crate::config::models::{ModelKind, ModelProviderKind, StructuredOutputMode};
    use crate::llm::{FunctionCallSpec, ToolCallRequest};

    fn test_model(context_window: Option<u64>, model_id: &str) -> ModelConfig {
        ModelConfig {
            name: "m".to_string(),
            kind: ModelKind::Chat,
            provider: ModelProviderKind::OpenAiCompatible,
            base_url: Some("http://127.0.0.1:8080/v1".to_string()),
            api_key: Some("k".to_string()),
            model_id: model_id.to_string(),
            structured_output: StructuredOutputMode::Auto,
            temperature: None,
            context_window,
            headers: BTreeMap::new(),
            pricing: None,
        }
    }

    fn asst_calls(calls: &[(&str, &str, &str)], note: Option<&str>) -> ChatMessage {
        ChatMessage {
            role: "assistant".to_string(),
            content: note.map(str::to_string),
            images: Vec::new(),
            tool_calls: Some(
                calls
                    .iter()
                    .map(|(id, name, args)| ToolCallRequest {
                        id: (*id).to_string(),
                        call_type: "function".to_string(),
                        function: FunctionCallSpec {
                            name: (*name).to_string(),
                            arguments: (*args).to_string(),
                        },
                    })
                    .collect(),
            ),
            tool_call_id: None,
        }
    }

    fn assert_tool_pairing_valid(msgs: &[ChatMessage]) {
        for (idx, m) in msgs.iter().enumerate() {
            if let Some(tcs) = m.tool_calls.as_ref()
                && !tcs.is_empty()
            {
                let mut expected: HashSet<&str> = tcs.iter().map(|t| t.id.as_str()).collect();
                let mut j = idx + 1;
                while j < msgs.len() && msgs[j].role == "tool" {
                    let cid = msgs[j].tool_call_id.as_deref().unwrap_or("");
                    assert!(expected.remove(cid), "unexpected tool_call_id `{cid}`");
                    j += 1;
                }
                assert!(expected.is_empty(), "missing tool responses for {expected:?}");
            }
        }
        let all_call_ids: HashSet<&str> = msgs
            .iter()
            .filter_map(|m| m.tool_calls.as_ref())
            .flatten()
            .map(|t| t.id.as_str())
            .collect();
        for m in msgs.iter().filter(|m| m.role == "tool") {
            let cid = m.tool_call_id.as_deref().unwrap_or("");
            assert!(all_call_ids.contains(cid), "orphan tool message `{cid}`");
        }
    }

    #[test]
    fn context_window_inference_respects_explicit_and_model_id_hints() {
        assert_eq!(
            effective_context_window_tokens(&test_model(Some(16_384), "qwen-max")),
            16_384
        );
        assert_eq!(
            effective_context_window_tokens(&test_model(None, "moonshot-v1-32k")),
            32_768
        );
        assert_eq!(
            effective_context_window_tokens(&test_model(None, "deepseek-chat-64k")),
            65_536
        );
        assert_eq!(
            effective_context_window_tokens(&test_model(None, "gpt-4o")),
            128_000
        );
    }

    #[test]
    fn compact_text_preserves_utf8_citations_trace_and_error_anchors() {
        let padding = "正常中文日志记录 padding payload 0123456789 ".repeat(140);
        let raw = format!(
            "HEAD_START 客户号=010180012345 接口=/portal-users/v1/pwd\n{padding}\n\
            来源[S2] 记录 error statusCode=400 Trace Id: f52727b2-09a2-44cf-8c2e-999cf7456140\n\
            {padding}\nTAIL_END 最终结论=校验失败"
        );
        let compacted = compact_text_preserving_anchors(&raw, 900, "tool output");
        assert!(compacted.chars().count() <= 900);
        assert!(compacted.contains("HEAD_START"));
        assert!(compacted.contains("TAIL_END"));
        assert!(compacted.contains("[S2]"));
        assert!(compacted.contains("f52727b2-09a2-44cf-8c2e-999cf7456140"));
        assert!(compacted.contains("statusCode=400") || compacted.contains("error"));
    }

    #[test]
    fn proactive_compaction_shrinks_older_rounds_first_and_keeps_tool_pairing() {
        let model = test_model(Some(2_048), "small-ctx");
        let giant_old_tool = format!(
            "OLD_HEAD\n{}\n重要引用[S1] TraceId=11111111-2222-3333-4444-555555555555 报错: ECONNREFUSED\n{}\nOLD_TAIL",
            "noise line 0123456789abcdef\n".repeat(260),
            "more noise xyz 0123456789abcdef\n".repeat(160),
        );
        let recent_tool = "RECENT_EXACT_RESULT: keep newest tool intact";
        let msgs = vec![
            ChatMessage::system("You are a helper."),
            ChatMessage::user("Investigate issue"),
            asst_calls(&[("call_1", "log_search", "{\"q\":\"a\"}")], None),
            ChatMessage::tool("call_1", giant_old_tool.clone()),
            asst_calls(&[("call_2", "read_file", "{\"path\":\"a.go\"}")], None),
            ChatMessage::tool("call_2", recent_tool),
        ];

        let (compacted, did_compact) =
            maybe_proactively_compact_messages(&msgs, &[], &model, None);
        assert!(did_compact);
        assert_tool_pairing_valid(&compacted);
        assert_eq!(compacted.len(), msgs.len());
        // Old round compacted while preserving [S1] and TraceId; newest round preserved verbatim
        let old_after = compacted[3].content.as_deref().unwrap();
        assert!(old_after.chars().count() < giant_old_tool.chars().count());
        assert!(old_after.contains("[S1]"));
        assert!(old_after.contains("11111111-2222-3333-4444-555555555555"));
        assert_eq!(compacted[5].content.as_deref(), Some(recent_tool));
    }

    #[test]
    fn emergency_retry_folds_old_rounds_atomically_and_detects_overflow_errors() {
        assert!(is_context_length_exceeded_error(&LlmError::Http(
            400,
            "This model's maximum context length is 128000 tokens (context_length_exceeded)".into()
        )));
        assert!(is_context_length_exceeded_error(&LlmError::Http(
            413,
            "request too large".into()
        )));
        assert!(!is_context_length_exceeded_error(&LlmError::Http(
            401,
            "invalid api key".into()
        )));

        let big = "payload_line_0123456789 ".repeat(400);
        let msgs = vec![
            ChatMessage::user(format!("Prompt {}", "intro ".repeat(300))),
            asst_calls(&[("c1", "t1", "{}")], Some("note 1")),
            ChatMessage::tool("c1", format!("{big} [S1] traceId=aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee")),
            asst_calls(&[("c2", "t2", "{}")], Some("note 2")),
            ChatMessage::tool("c2", format!("{big} [S2]")),
        ];

        let before = messages_text_chars(&msgs);
        let compacted = emergency_compact_for_retry(&msgs, 1).expect("should compact attempt 1");
        assert_tool_pairing_valid(&compacted);
        let after = messages_text_chars(&compacted);
        assert!(after < (before * 85) / 100, "before={before}, after={after}");
        let joined: String = compacted
            .iter()
            .filter_map(|m| m.content.as_deref())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("[Compacted Earlier Tool Rounds]"));
        assert!(joined.contains("[S1]"));
        assert!(joined.contains("[S2]"));

        let _ = json!({}); // keep serde_json import check clean if expanded later
    }
}
