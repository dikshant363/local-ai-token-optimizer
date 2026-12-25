//! Provider-agnostic normalized request schema.
//!
//! Captures every field that can affect model output semantics so distinct requests
//! cannot collide in the exact cache.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Normalized conversation role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageRole {
    /// System instruction message.
    System,
    /// Developer instruction message (distinct from system where supported).
    Developer,
    /// User input message.
    User,
    /// Prior assistant message.
    Assistant,
    /// Tool execution output message.
    Tool,
}

/// A single message in canonical request order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NormalizedMessage {
    /// Role of the message author.
    pub role: MessageRole,
    /// Exact text content (whitespace preserved because code/indentation can matter).
    pub content: String,
    /// Optional participant name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Optional tool call identifier (for `role = "tool"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// Optional structured tool calls emitted by an assistant turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<Value>,
}

impl NormalizedMessage {
    /// Convenience constructor for a simple text message.
    pub fn text(role: MessageRole, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            name: None,
            tool_call_id: None,
            tool_calls: Vec::new(),
        }
    }
}

/// Definition of an available tool/function.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDefinition {
    /// Tool name.
    pub name: String,
    /// Tool description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// JSON Schema of tool parameters.
    #[serde(default)]
    pub parameters: Value,
}

/// Sampling and decoding parameters affecting output equivalence.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SamplingParams {
    /// Sampling temperature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    /// Nucleus sampling `top_p`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f64>,
    /// Top-k sampling limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_k: Option<u32>,
    /// Maximum output tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// Deterministic RNG seed (if supported by provider).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64>,
    /// Stop sequences (exact order preserved).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stop_sequences: Vec<String>,
    /// Presence penalty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence_penalty: Option<f64>,
    /// Frequency penalty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency_penalty: Option<f64>,
}

/// Structured output format specification (e.g., JSON mode or JSON Schema).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StructuredOutputSpec {
    /// Format kind (e.g., `"text"`, `"json_object"`, `"json_schema"`).
    pub format_type: String,
    /// Optional schema name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_name: Option<String>,
    /// Optional JSON schema definition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<Value>,
    /// Whether strict schema enforcement is requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
}

/// Explicit safety and caching flags supplied by callers/adapters.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestSafetyFlags {
    /// Caller explicitly requests bypassing the cache.
    #[serde(default)]
    pub cache_bypass: bool,
    /// Request performs or authorizes a payment / financial transaction.
    #[serde(default)]
    pub is_financial_transaction: bool,
    /// Request contains personal or confidential data.
    #[serde(default)]
    pub contains_pii_or_confidential: bool,
    /// Request executes tools or modifies external/local files.
    #[serde(default)]
    pub executes_tools: bool,
    /// Request depends on live external data (e.g. current price, weather, time).
    #[serde(default)]
    pub requires_live_data: bool,
    /// Request correctness depends on mutable external state.
    #[serde(default)]
    pub depends_on_external_state: bool,
    /// Response depends on conversation context not included in `messages`.
    #[serde(default)]
    pub has_untracked_context: bool,
}

/// Complete normalized AI request used for policy evaluation and exact cache keying.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NormalizedRequest {
    /// Logical cache namespace (defaults to `"default"` if empty after trim).
    #[serde(default = "default_namespace")]
    pub namespace: String,
    /// Provider identifier (e.g. `"openai"`, `"anthropic"`, `"gemini"`).
    pub provider: String,
    /// Exact model identifier (case-preserved after trimming).
    pub model: String,
    /// System instructions (exact text preserved).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_instructions: Option<String>,
    /// Ordered conversation messages.
    pub messages: Vec<NormalizedMessage>,
    /// Tool definitions available to the model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolDefinition>,
    /// Tool selection setting (e.g. `"auto"`, `"none"`, or specific tool object).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<Value>,
    /// Sampling and decoding parameters.
    #[serde(default)]
    pub sampling: SamplingParams,
    /// Structured output configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_format: Option<StructuredOutputSpec>,
    /// Additional provider-specific configuration that affects output equivalence.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_config: BTreeMap<String, Value>,
    /// Optional explicit hash of prior conversation state tracked outside `messages`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_context_hash: Option<String>,
    /// Explicit safety flags.
    #[serde(default)]
    pub safety: RequestSafetyFlags,
    /// Optional tags attached if the response is stored.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

fn default_namespace() -> String {
    "default".into()
}

impl NormalizedRequest {
    /// Minimal constructor for a single-turn user prompt.
    pub fn simple(
        provider: impl Into<String>,
        model: impl Into<String>,
        user_prompt: impl Into<String>,
    ) -> Self {
        Self {
            namespace: default_namespace(),
            provider: provider.into(),
            model: model.into(),
            system_instructions: None,
            messages: vec![NormalizedMessage::text(MessageRole::User, user_prompt)],
            tools: Vec::new(),
            tool_choice: None,
            sampling: SamplingParams::default(),
            response_format: None,
            extra_config: BTreeMap::new(),
            conversation_context_hash: None,
            safety: RequestSafetyFlags::default(),
            tags: Vec::new(),
        }
    }

    /// Iterate over all text segments that should be scanned for secrets/safety.
    pub fn all_text_segments(&self) -> Vec<&str> {
        let mut out = Vec::new();
        if let Some(sys) = &self.system_instructions {
            out.push(sys.as_str());
        }
        for msg in &self.messages {
            out.push(msg.content.as_str());
            if let Some(name) = &msg.name {
                out.push(name.as_str());
            }
        }
        for tool in &self.tools {
            out.push(tool.name.as_str());
            if let Some(desc) = &tool.description {
                out.push(desc.as_str());
            }
        }
        out
    }
}
