use std::collections::{BTreeMap, HashMap};

use super::chunker::tokenize_for_bm25;
use super::index::{IndexedChunk, PersistedIndex};

const BM25_K1: f64 = 1.2;
const BM25_B: f64 = 0.75;
const RRF_K: f64 = 60.0;
const SNIPPET_MAX_CHARS: usize = 320;

#[derive(Debug, Clone)]
pub struct RankedHit<'a> {
    pub chunk: &'a IndexedChunk,
    pub score: f64,
    pub snippet: String,
}

/// Runs BM25 ranking over indexed chunks, fusing cosine vector recall via RRF (`k = 60`)
/// when a query embedding vector and chunk embeddings are present.
pub fn rank_chunks<'a>(
    index: &'a PersistedIndex,
    query: &str,
    query_embedding: Option<&[f32]>,
    top_k: usize,
    path_prefix: Option<&str>,
) -> Vec<RankedHit<'a>> {
    let clamped_k = top_k.clamp(1, 20);
    let prefix = path_prefix
        .map(str::trim)
        .map(|s| s.trim_start_matches("./"))
        .filter(|s| !s.is_empty());

    let candidate_indices: Vec<usize> = index
        .chunks
        .iter()
        .enumerate()
        .filter(|(_, ch)| match prefix {
            None => true,
            Some(p) => ch.path.trim_start_matches("./").starts_with(p),
        })
        .map(|(i, _)| i)
        .collect();

    if candidate_indices.is_empty() {
        return Vec::new();
    }

    let recall_limit = (clamped_k * 4).max(20);
    let bm25_ranked = bm25_rank(&index.chunks, &candidate_indices, query, recall_limit);

    let ranked_pairs: Vec<(usize, f64)> = if let Some(q_vec) = query_embedding {
        let vec_ranked = vector_rank(&index.chunks, &candidate_indices, q_vec, recall_limit);
        if vec_ranked.is_empty() {
            bm25_ranked
        } else {
            fuse_rrf(&bm25_ranked, &vec_ranked)
        }
    } else {
        bm25_ranked
    };

    ranked_pairs
        .into_iter()
        .take(clamped_k)
        .map(|(idx, score)| {
            let chunk = &index.chunks[idx];
            RankedHit {
                chunk,
                score,
                snippet: make_snippet(&chunk.text, SNIPPET_MAX_CHARS),
            }
        })
        .collect()
}

fn bm25_rank(
    all_chunks: &[IndexedChunk],
    candidates: &[usize],
    query: &str,
    limit: usize,
) -> Vec<(usize, f64)> {
    let q_tokens = tokenize_for_bm25(query);
    if q_tokens.is_empty() || all_chunks.is_empty() {
        return Vec::new();
    }

    let n = all_chunks.len() as f64;
    let avg_dl = (all_chunks.iter().map(|c| c.tokens.len()).sum::<usize>() as f64 / n).max(1.0);

    let mut q_tf: BTreeMap<String, f64> = BTreeMap::new();
    for tok in q_tokens {
        *q_tf.entry(tok).or_insert(0.0) += 1.0;
    }

    let mut df: HashMap<&str, usize> = HashMap::new();
    for ch in all_chunks {
        let mut seen = std::collections::HashSet::new();
        for tok in &ch.tokens {
            if q_tf.contains_key(tok.as_str()) && seen.insert(tok.as_str()) {
                *df.entry(tok.as_str()).or_insert(0) += 1;
            }
        }
    }

    let mut scored = Vec::new();
    for &idx in candidates {
        let ch = &all_chunks[idx];
        let dl = ch.tokens.len() as f64;
        if dl == 0.0 {
            continue;
        }
        let mut doc_tf: HashMap<&str, f64> = HashMap::new();
        for tok in &ch.tokens {
            if q_tf.contains_key(tok.as_str()) {
                *doc_tf.entry(tok.as_str()).or_insert(0.0) += 1.0;
            }
        }
        let mut score = 0.0f64;
        for (term, q_mult) in &q_tf {
            let Some(&tf) = doc_tf.get(term.as_str()) else {
                continue;
            };
            let doc_freq = df.get(term.as_str()).copied().unwrap_or(0) as f64;
            let idf = ((n - doc_freq + 0.5) / (doc_freq + 0.5) + 1.0).ln();
            let norm = tf + BM25_K1 * (1.0 - BM25_B + BM25_B * dl / avg_dl);
            score += q_mult * idf * (tf * (BM25_K1 + 1.0)) / norm;
        }
        if score > 0.0 {
            scored.push((idx, score));
        }
    }

    scored.sort_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then_with(|| all_chunks[a.0].chunk_id.cmp(&all_chunks[b.0].chunk_id))
    });
    scored.truncate(limit);
    scored
}

fn vector_rank(
    all_chunks: &[IndexedChunk],
    candidates: &[usize],
    query_vec: &[f32],
    limit: usize,
) -> Vec<(usize, f64)> {
    let mut scored = Vec::new();
    for &idx in candidates {
        let Some(doc_vec) = all_chunks[idx].embedding.as_deref() else {
            continue;
        };
        let sim = cosine_similarity(query_vec, doc_vec);
        if sim.is_finite() {
            scored.push((idx, sim));
        }
    }
    scored.sort_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then_with(|| all_chunks[a.0].chunk_id.cmp(&all_chunks[b.0].chunk_id))
    });
    scored.truncate(limit);
    scored
}

fn fuse_rrf(bm25_ranked: &[(usize, f64)], vec_ranked: &[(usize, f64)]) -> Vec<(usize, f64)> {
    let mut fused: HashMap<usize, f64> = HashMap::new();
    for (rank0, &(idx, _)) in bm25_ranked.iter().enumerate() {
        *fused.entry(idx).or_insert(0.0) += 1.0 / (RRF_K + (rank0 + 1) as f64);
    }
    for (rank0, &(idx, _)) in vec_ranked.iter().enumerate() {
        *fused.entry(idx).or_insert(0.0) += 1.0 / (RRF_K + (rank0 + 1) as f64);
    }
    let mut out: Vec<(usize, f64)> = fused.into_iter().collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out
}

pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f64 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let mut dot = 0.0f64;
    let mut na = 0.0f64;
    let mut nb = 0.0f64;
    for (x, y) in a.iter().zip(b.iter()) {
        let xf = f64::from(*x);
        let yf = f64::from(*y);
        dot += xf * yf;
        na += xf * xf;
        nb += yf * yf;
    }
    let denom = na.sqrt() * nb.sqrt();
    if denom == 0.0 {
        0.0
    } else {
        dot / denom
    }
}

fn make_snippet(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    let count = trimmed.chars().count();
    if count <= max_chars {
        return trimmed.to_string();
    }
    let prefix: String = trimmed.chars().take(max_chars).collect();
    format!("{prefix}...")
}
