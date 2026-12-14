use std::path::Path;

use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::pdf::extract_pdf_text_from_bytes;

#[derive(Debug, Clone)]
pub struct ParsedKnowledgeDoc {
    pub doc_id: String,
    pub title: String,
    pub source_url: Option<String>,
    pub updated_at: String,
    pub body: String,
}

#[derive(Debug, Clone)]
pub struct ChunkSlice {
    pub chunk_id: String,
    pub text: String,
}

#[derive(Debug, Default, Deserialize)]
struct MarkdownFrontmatter {
    #[serde(default)]
    doc_id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    source_url: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
}

/// Parses `.md`, `.markdown`, `.txt`, or `.pdf` bytes into a normalized knowledge document.
pub fn parse_knowledge_file(
    rel_path: &str,
    abs_path: &Path,
    bytes: &[u8],
) -> Result<ParsedKnowledgeDoc, String> {
    let ext = abs_path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let default_title = abs_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(rel_path)
        .to_string();

    let file_mtime = std::fs::metadata(abs_path)
        .and_then(|m| m.modified())
        .map(|t| DateTime::<Utc>::from(t).to_rfc3339())
        .unwrap_or_else(|_| Utc::now().to_rfc3339());

    match ext.as_str() {
        "md" | "markdown" => {
            let text = String::from_utf8(bytes.to_vec())
                .map_err(|e| format!("invalid UTF-8 markdown file: {e}"))?;
            let (fm, body_raw) = parse_markdown_frontmatter(&text);
            let body = body_raw.trim().to_string();
            let doc_id = fm
                .doc_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(rel_path)
                .to_string();
            let title = fm
                .title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .or_else(|| first_markdown_heading(&body))
                .unwrap_or(default_title);
            let source_url = fm
                .source_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let updated_at = fm
                .updated_at
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or(file_mtime);
            Ok(ParsedKnowledgeDoc {
                doc_id,
                title,
                source_url,
                updated_at,
                body,
            })
        }
        "txt" => {
            let text = String::from_utf8(bytes.to_vec())
                .map_err(|e| format!("invalid UTF-8 text file: {e}"))?;
            Ok(ParsedKnowledgeDoc {
                doc_id: rel_path.to_string(),
                title: default_title,
                source_url: None,
                updated_at: file_mtime,
                body: text.trim().to_string(),
            })
        }
        "pdf" => {
            let text = extract_pdf_text_from_bytes(bytes)?;
            Ok(ParsedKnowledgeDoc {
                doc_id: rel_path.to_string(),
                title: default_title,
                source_url: None,
                updated_at: file_mtime,
                body: text.trim().to_string(),
            })
        }
        other => Err(format!("unsupported knowledge document extension '.{other}'")),
    }
}

fn parse_markdown_frontmatter(raw: &str) -> (MarkdownFrontmatter, &str) {
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let after_open = if let Some(rest) = trimmed.strip_prefix("---\r\n") {
        rest
    } else if let Some(rest) = trimmed.strip_prefix("---\n") {
        rest
    } else {
        return (MarkdownFrontmatter::default(), raw);
    };

    if let Some(end_pos) = find_frontmatter_close(after_open) {
        let yaml_block = &after_open[..end_pos.0];
        let body = &after_open[end_pos.1..];
        if let Ok(parsed) =
            crate::config::yaml_util::from_yaml_str::<MarkdownFrontmatter>(yaml_block)
        {
            return (parsed, body);
        }
    }
    (MarkdownFrontmatter::default(), raw)
}

fn find_frontmatter_close(rest: &str) -> Option<(usize, usize)> {
    let mut offset = 0usize;
    for line in rest.split_inclusive('\n') {
        let stripped = line.trim_end_matches(['\r', '\n']);
        if stripped == "---" {
            return Some((offset, offset + line.len()));
        }
        offset += line.len();
    }
    None
}

fn first_markdown_heading(body: &str) -> Option<String> {
    for line in body.lines() {
        let trimmed = line.trim();
        if let Some(h) = trimmed.strip_prefix("# ") {
            let title = h.trim();
            if !title.is_empty() {
                return Some(title.to_string());
            }
        }
    }
    None
}

/// Splits text into overlapping character-safe chunks using `max_chars` and `overlap_chars`.
pub fn chunk_text(
    doc_id: &str,
    body: &str,
    max_chars: usize,
    overlap_chars: usize,
) -> Vec<ChunkSlice> {
    let clean = body.trim();
    if clean.is_empty() {
        return Vec::new();
    }
    let char_offsets: Vec<usize> = clean.char_indices().map(|(i, _)| i).collect();
    let total_chars = char_offsets.len();
    let max_c = max_chars.max(1);
    let overlap = overlap_chars.min(max_c.saturating_sub(1));

    if total_chars <= max_c {
        return vec![ChunkSlice {
            chunk_id: format!("{doc_id}#0"),
            text: clean.to_string(),
        }];
    }

    let byte_at = |c_idx: usize| -> usize {
        if c_idx >= total_chars {
            clean.len()
        } else {
            char_offsets[c_idx]
        }
    };

    let mut out = Vec::new();
    let mut start_c = 0usize;
    let mut chunk_idx = 0usize;

    while start_c < total_chars {
        let hard_end_c = (start_c + max_c).min(total_chars);
        let end_c = if hard_end_c == total_chars {
            total_chars
        } else {
            let min_break_c = start_c + (max_c * 3) / 4;
            choose_natural_break(clean, &char_offsets, min_break_c, hard_end_c)
        };

        let slice = clean[byte_at(start_c)..byte_at(end_c)].trim();
        if !slice.is_empty() {
            out.push(ChunkSlice {
                chunk_id: format!("{doc_id}#{chunk_idx}"),
                text: slice.to_string(),
            });
            chunk_idx += 1;
        }
        if end_c >= total_chars {
            break;
        }
        let next_start = end_c.saturating_sub(overlap);
        start_c = if next_start <= start_c {
            start_c + 1
        } else {
            next_start
        };
    }

    out
}

fn choose_natural_break(
    clean: &str,
    char_offsets: &[usize],
    min_c: usize,
    hard_end_c: usize,
) -> usize {
    for c_idx in (min_c..hard_end_c).rev() {
        let b = char_offsets[c_idx];
        if let Some(ch) = clean[b..].chars().next() {
            if matches!(ch, '\n' | '。' | '！' | '？' | '.') {
                return (c_idx + 1).min(hard_end_c);
            }
        }
    }
    hard_end_c
}

/// Tokenizes text into ASCII word tokens and overlapping CJK character bigrams so
/// Chinese and multilingual queries match cleanly without whitespace segmentation.
pub fn tokenize_for_bm25(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut ascii_buf = String::new();
    let mut cjk_buf: Vec<char> = Vec::new();

    let flush_ascii = |buf: &mut String, out: &mut Vec<String>| {
        if !buf.is_empty() {
            out.push(std::mem::take(buf));
        }
    };
    let flush_cjk = |buf: &mut Vec<char>, out: &mut Vec<String>| {
        if buf.len() == 1 {
            out.push(buf[0].to_string());
        } else if buf.len() >= 2 {
            for pair in buf.windows(2) {
                let mut gram = String::with_capacity(8);
                gram.push(pair[0]);
                gram.push(pair[1]);
                out.push(gram);
            }
        }
        buf.clear();
    };

    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            flush_cjk(&mut cjk_buf, &mut tokens);
            ascii_buf.push(ch.to_ascii_lowercase());
        } else if is_cjk_char(ch) {
            flush_ascii(&mut ascii_buf, &mut tokens);
            cjk_buf.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut tokens);
            flush_cjk(&mut cjk_buf, &mut tokens);
        }
    }
    flush_ascii(&mut ascii_buf, &mut tokens);
    flush_cjk(&mut cjk_buf, &mut tokens);
    tokens
}

pub fn is_cjk_char(ch: char) -> bool {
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
