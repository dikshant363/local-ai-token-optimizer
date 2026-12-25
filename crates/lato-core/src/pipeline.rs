//! Canonical request normalization and cryptographic fingerprinting pipeline.
//!
//! Produces a deterministic canonical JSON representation (recursively sorted object keys,
//! normalized `-0.0` floats, trimmed identifiers, exact content preservation) and computes:
//! - Primary identity: BLAKE3 (256-bit hex)
//! - Interoperability digest: SHA-256 (256-bit hex)
//! - Namespace isolation key: BLAKE3 of `(schema_version, namespace, provider, model, extra_config)`

use crate::CANONICAL_SCHEMA_VERSION;
use crate::request::{NormalizedRequest, SamplingParams};
use lato_cache::CacheKey;
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use thiserror::Error;

/// Errors raised during canonical request normalization.
#[derive(Debug, Error)]
pub enum NormalizationError {
    /// Required identifier is blank.
    #[error("missing required field: {0}")]
    MissingField(&'static str),
    /// Non-finite floating-point parameter (`NaN` or `Infinity`).
    #[error("non-finite float in sampling parameter '{0}'")]
    NonFiniteFloat(&'static str),
    /// JSON serialization error.
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
}

/// Canonicalized request representation and computed cryptographic identities.
#[derive(Debug, Clone)]
pub struct RequestFingerprint {
    /// Deterministic canonical JSON string used to compute hashes.
    pub canonical_json: String,
    /// Structured cache key consumed by `lato-cache`.
    pub cache_key: CacheKey,
}

#[derive(Serialize)]
struct NamespacePayload<'a> {
    schema_version: u32,
    namespace: &'a str,
    provider: &'a str,
    model: &'a str,
    extra_config: Value,
}

#[derive(Serialize)]
struct CanonicalPayload<'a> {
    schema_version: u32,
    namespace_key: &'a str,
    namespace: &'a str,
    provider: &'a str,
    model: &'a str,
    system_instructions: Option<&'a str>,
    messages: Value,
    tools: Value,
    tool_choice: Value,
    sampling: Value,
    response_format: Value,
    extra_config: Value,
    conversation_context_hash: Option<&'a str>,
}

/// Validate, normalize, and fingerprint a `NormalizedRequest`.
pub fn fingerprint_request(
    req: &NormalizedRequest,
) -> Result<RequestFingerprint, NormalizationError> {
    let provider = req.provider.trim().to_ascii_lowercase();
    if provider.is_empty() {
        return Err(NormalizationError::MissingField("provider"));
    }
    let model = req.model.trim();
    if model.is_empty() {
        return Err(NormalizationError::MissingField("model"));
    }
    let namespace = {
        let ns = req.namespace.trim();
        if ns.is_empty() { "default" } else { ns }
    };

    let normalized_sampling = normalize_sampling(&req.sampling)?;
    let extra_config = canonicalize_json(serde_json::to_value(&req.extra_config)?);

    // 1. Namespace key isolates provider, model, namespace, schema version, and extra config.
    let ns_payload = NamespacePayload {
        schema_version: CANONICAL_SCHEMA_VERSION,
        namespace,
        provider: &provider,
        model,
        extra_config: extra_config.clone(),
    };
    let ns_json = serde_json::to_string(&ns_payload)?;
    let namespace_key = blake3::hash(ns_json.as_bytes()).to_hex().to_string();

    // 2. Canonicalize every request component without altering message/code semantics.
    let messages = canonicalize_json(serde_json::to_value(&req.messages)?);
    let tools = canonicalize_json(serde_json::to_value(&req.tools)?);
    let tool_choice = canonicalize_json(serde_json::to_value(&req.tool_choice)?);
    let sampling = canonicalize_json(serde_json::to_value(&normalized_sampling)?);
    let response_format = canonicalize_json(serde_json::to_value(&req.response_format)?);

    let payload = CanonicalPayload {
        schema_version: CANONICAL_SCHEMA_VERSION,
        namespace_key: &namespace_key,
        namespace,
        provider: &provider,
        model,
        system_instructions: req.system_instructions.as_deref(),
        messages,
        tools,
        tool_choice,
        sampling,
        response_format,
        extra_config,
        conversation_context_hash: req
            .conversation_context_hash
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
    };

    let canonical_json = serde_json::to_string(&payload)?;
    let blake3_hex = blake3::hash(canonical_json.as_bytes()).to_hex().to_string();
    let sha256_hex = lato_storage::sha256_hex(canonical_json.as_bytes());

    Ok(RequestFingerprint {
        canonical_json,
        cache_key: CacheKey {
            blake3_hex,
            sha256_hex,
            namespace: namespace.to_owned(),
            namespace_key,
            provider,
            model: model.to_owned(),
            schema_version: CANONICAL_SCHEMA_VERSION,
        },
    })
}

fn normalize_sampling(s: &SamplingParams) -> Result<SamplingParams, NormalizationError> {
    Ok(SamplingParams {
        temperature: normalize_float("temperature", s.temperature)?,
        top_p: normalize_float("top_p", s.top_p)?,
        top_k: s.top_k,
        max_tokens: s.max_tokens,
        seed: s.seed,
        stop_sequences: s.stop_sequences.clone(),
        presence_penalty: normalize_float("presence_penalty", s.presence_penalty)?,
        frequency_penalty: normalize_float("frequency_penalty", s.frequency_penalty)?,
    })
}

fn normalize_float(
    name: &'static str,
    value: Option<f64>,
) -> Result<Option<f64>, NormalizationError> {
    match value {
        None => Ok(None),
        Some(v) if !v.is_finite() => Err(NormalizationError::NonFiniteFloat(name)),
        Some(0.0) => Ok(Some(0.0)), // Normalize -0.0 -> 0.0
        Some(v) => Ok(Some(v)),
    }
}

/// Recursively sort JSON object keys using `BTreeMap` while preserving array order verbatim.
pub fn canonicalize_json(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<String, Value> = map
                .into_iter()
                .map(|(k, v)| (k, canonicalize_json(v)))
                .collect();
            let mut out = Map::with_capacity(sorted.len());
            for (k, v) in sorted {
                out.insert(k, v);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(canonicalize_json).collect()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::{MessageRole, NormalizedMessage, StructuredOutputSpec, ToolDefinition};
    use serde_json::json;

    #[test]
    fn identical_requests_with_different_json_key_order_match() {
        let mut r1 = NormalizedRequest::simple("OpenAI ", "gpt-4o", "Summarize this");
        r1.extra_config.insert("z".into(), json!({"b": 2, "a": 1}));
        r1.extra_config.insert("a".into(), json!(true));
        r1.sampling.temperature = Some(-0.0);

        let mut r2 = NormalizedRequest::simple("openai", "gpt-4o", "Summarize this");
        r2.extra_config.insert("a".into(), json!(true));
        r2.extra_config.insert("z".into(), json!({"a": 1, "b": 2}));
        r2.sampling.temperature = Some(0.0);

        let f1 = fingerprint_request(&r1).expect("fp1");
        let f2 = fingerprint_request(&r2).expect("fp2");
        assert_eq!(f1.canonical_json, f2.canonical_json);
        assert_eq!(f1.cache_key.blake3_hex, f2.cache_key.blake3_hex);
        assert_eq!(f1.cache_key.sha256_hex, f2.cache_key.sha256_hex);
    }

    #[test]
    fn distinct_models_systems_sampling_tools_and_schemas_do_not_collide() {
        let base = NormalizedRequest::simple("openai", "gpt-4o", "Hello");
        let fp_base = fingerprint_request(&base).expect("base");

        let mut diff_model = base.clone();
        diff_model.model = "gpt-4o-mini".into();
        assert_ne!(
            fp_base.cache_key.blake3_hex,
            fingerprint_request(&diff_model)
                .unwrap()
                .cache_key
                .blake3_hex
        );
        assert_ne!(
            fp_base.cache_key.namespace_key,
            fingerprint_request(&diff_model)
                .unwrap()
                .cache_key
                .namespace_key
        );

        let mut diff_provider = base.clone();
        diff_provider.provider = "anthropic".into();
        assert_ne!(
            fp_base.cache_key.blake3_hex,
            fingerprint_request(&diff_provider)
                .unwrap()
                .cache_key
                .blake3_hex
        );

        let mut diff_system = base.clone();
        diff_system.system_instructions = Some("You are terse.".into());
        assert_ne!(
            fp_base.cache_key.blake3_hex,
            fingerprint_request(&diff_system)
                .unwrap()
                .cache_key
                .blake3_hex
        );

        let mut diff_temp = base.clone();
        diff_temp.sampling.temperature = Some(0.7);
        assert_ne!(
            fp_base.cache_key.blake3_hex,
            fingerprint_request(&diff_temp)
                .unwrap()
                .cache_key
                .blake3_hex
        );

        let mut diff_tools = base.clone();
        diff_tools.tools.push(ToolDefinition {
            name: "read_file".into(),
            description: Some("Read a file".into()),
            parameters: json!({"type": "object"}),
        });
        assert_ne!(
            fp_base.cache_key.blake3_hex,
            fingerprint_request(&diff_tools)
                .unwrap()
                .cache_key
                .blake3_hex
        );

        let mut diff_format = base.clone();
        diff_format.response_format = Some(StructuredOutputSpec {
            format_type: "json_object".into(),
            schema_name: None,
            schema: None,
            strict: None,
        });
        assert_ne!(
            fp_base.cache_key.blake3_hex,
            fingerprint_request(&diff_format)
                .unwrap()
                .cache_key
                .blake3_hex
        );

        let mut diff_msg = base.clone();
        diff_msg
            .messages
            .push(NormalizedMessage::text(MessageRole::User, "follow-up"));
        assert_ne!(
            fp_base.cache_key.blake3_hex,
            fingerprint_request(&diff_msg).unwrap().cache_key.blake3_hex
        );
    }

    #[test]
    fn rejects_non_finite_temperature() {
        let mut r = NormalizedRequest::simple("openai", "gpt-4o", "hi");
        r.sampling.temperature = Some(f64::NAN);
        assert!(fingerprint_request(&r).is_err());
    }
}
