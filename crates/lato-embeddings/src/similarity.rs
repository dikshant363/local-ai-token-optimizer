//! Exact vector normalization, cosine similarity, binary serialization, and top-k search.
//!
//! Benchmarks exact flat cosine search on Apple M4 before considering approximate HNSW indexes.

use crate::{EmbeddingError, EmbeddingResult};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// A matched vector candidate and its cosine similarity score.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SimilarityHit {
    /// Caller-supplied entry identifier (e.g., cache key).
    pub id: String,
    /// Cosine similarity score in `[-1.0, 1.0]`.
    pub score: f32,
}

/// Validate that `v` is non-empty and contains only finite floats, then L2-normalize in place.
pub fn l2_normalize(v: &[f32]) -> EmbeddingResult<Vec<f32>> {
    if v.is_empty() {
        return Err(EmbeddingError::InvalidVector("vector is empty".into()));
    }
    let mut sum_sq = 0.0f64;
    for &x in v {
        if !x.is_finite() {
            return Err(EmbeddingError::InvalidVector(
                "vector contains NaN or Infinity".into(),
            ));
        }
        sum_sq += (x as f64) * (x as f64);
    }
    let norm = sum_sq.sqrt();
    if norm == 0.0 {
        return Err(EmbeddingError::InvalidVector("vector has zero norm".into()));
    }
    Ok(v.iter().map(|&x| (x as f64 / norm) as f32).collect())
}

/// Compute exact cosine similarity between two equal-length vectors.
/// Rejects dimension mismatches, empty vectors, zero norms, or non-finite values.
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> EmbeddingResult<f32> {
    if a.len() != b.len() {
        return Err(EmbeddingError::DimensionMismatch {
            expected: a.len(),
            actual: b.len(),
        });
    }
    if a.is_empty() {
        return Err(EmbeddingError::InvalidVector("vector is empty".into()));
    }
    let mut dot = 0.0f64;
    let mut norm_a = 0.0f64;
    let mut norm_b = 0.0f64;
    for (&x, &y) in a.iter().zip(b.iter()) {
        if !x.is_finite() || !y.is_finite() {
            return Err(EmbeddingError::InvalidVector(
                "vector contains NaN or Infinity".into(),
            ));
        }
        let xf = x as f64;
        let yf = y as f64;
        dot += xf * yf;
        norm_a += xf * xf;
        norm_b += yf * yf;
    }
    let denom = norm_a.sqrt() * norm_b.sqrt();
    if denom == 0.0 {
        return Err(EmbeddingError::InvalidVector("vector has zero norm".into()));
    }
    Ok((dot / denom).clamp(-1.0, 1.0) as f32)
}

/// Fast dot product for already L2-normalized equal-length vectors (no sqrt).
#[inline]
pub fn dot_normalized(a: &[f32], b: &[f32]) -> f32 {
    debug_assert_eq!(a.len(), b.len());
    let mut acc = 0.0f32;
    for (&x, &y) in a.iter().zip(b.iter()) {
        acc += x * y;
    }
    acc.clamp(-1.0, 1.0)
}

/// Pack a slice of `f32` values into compact little-endian bytes for SQLite BLOB storage.
pub fn encode_f32_le(values: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(values.len() * 4);
    for &v in values {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    bytes
}

/// Decode little-endian bytes back into an `f32` vector, validating exact dimension length.
pub fn decode_f32_le(bytes: &[u8], expected_dims: usize) -> EmbeddingResult<Vec<f32>> {
    let expected_bytes = expected_dims
        .checked_mul(4)
        .ok_or_else(|| EmbeddingError::CorruptBlob("dimension overflow".into()))?;
    if bytes.len() != expected_bytes {
        return Err(EmbeddingError::CorruptBlob(format!(
            "expected {expected_bytes} bytes for {expected_dims} dims, got {}",
            bytes.len()
        )));
    }
    let mut out = Vec::with_capacity(expected_dims);
    for chunk in bytes.chunks_exact(4) {
        let val = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        if !val.is_finite() {
            return Err(EmbeddingError::CorruptBlob(
                "decoded embedding contains NaN or Infinity".into(),
            ));
        }
        out.push(val);
    }
    Ok(out)
}

/// Exact brute-force top-k search over L2-normalized candidates.
/// Returns hits with `score >= min_similarity`, sorted descending by score.
pub fn search_top_k(
    query: &[f32],
    candidates: &[(String, Vec<f32>)],
    k: usize,
    min_similarity: f32,
) -> EmbeddingResult<Vec<SimilarityHit>> {
    if k == 0 {
        return Ok(Vec::new());
    }
    let q_norm = l2_normalize(query)?;
    let mut hits = Vec::new();
    for (id, vec) in candidates {
        if vec.len() != q_norm.len() {
            return Err(EmbeddingError::DimensionMismatch {
                expected: q_norm.len(),
                actual: vec.len(),
            });
        }
        let score = dot_normalized(&q_norm, vec);
        if score.is_finite() && score >= min_similarity {
            hits.push(SimilarityHit {
                id: id.clone(),
                score,
            });
        }
    }
    hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(Ordering::Equal));
    hits.truncate(k);
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_encodes_decodes_and_computes_cosine_similarity() {
        let a = l2_normalize(&[3.0, 4.0, 0.0]).expect("norm a");
        let b = l2_normalize(&[6.0, 8.0, 0.0]).expect("norm b");
        let c = l2_normalize(&[0.0, 0.0, 1.0]).expect("norm c");

        assert!((cosine_similarity(&a, &b).unwrap() - 1.0).abs() < 1e-6);
        assert!(cosine_similarity(&a, &c).unwrap().abs() < 1e-6);

        let bytes = encode_f32_le(&a);
        assert_eq!(bytes.len(), 12);
        let decoded = decode_f32_le(&bytes, 3).expect("decode");
        assert_eq!(decoded, a);
    }

    #[test]
    fn rejects_invalid_vectors_and_corrupt_blobs() {
        assert!(l2_normalize(&[]).is_err());
        assert!(l2_normalize(&[0.0, 0.0]).is_err());
        assert!(l2_normalize(&[f32::NAN, 1.0]).is_err());
        assert!(cosine_similarity(&[1.0, 0.0], &[1.0, 0.0, 0.0]).is_err());
        assert!(decode_f32_le(&[0u8; 5], 2).is_err());
    }

    #[test]
    fn searches_top_k_descending_above_threshold() {
        let candidates = vec![
            ("exact".into(), l2_normalize(&[1.0, 0.0, 0.0]).unwrap()),
            ("near".into(), l2_normalize(&[0.95, 0.31, 0.0]).unwrap()),
            ("orth".into(), l2_normalize(&[0.0, 1.0, 0.0]).unwrap()),
        ];
        let hits = search_top_k(&[1.0, 0.0, 0.0], &candidates, 2, 0.9).expect("search");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].id, "exact");
        assert_eq!(hits[1].id, "near");
    }
}
