//! Deterministic safety and caching eligibility policy engine.
//!
//! Never caches or persists unsafe, sensitive, secret-bearing, financial, live-data,
//! tool-execution, or explicitly bypassed requests by default.

use crate::config::PolicyConfig;
use crate::request::{MessageRole, NormalizedRequest};
use lato_security::detect_secrets;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Specific reason a request or response must bypass local caching.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BypassReason {
    /// Caller explicitly set `cache_bypass = true`.
    ExplicitBypass,
    /// Detected credential/secret material (category only — never the secret value).
    ContainsSecret {
        /// Secret category label from `lato-security`.
        kind: String,
    },
    /// Financial or payment transaction flagged.
    FinancialTransaction,
    /// Personal or confidential data flagged.
    PersonalOrConfidential,
    /// Request or response involves tool execution / file modification / tool outputs.
    ToolExecution,
    /// Request requires live external data (prices, weather, current state).
    LiveInformation,
    /// Request correctness depends on changing external state.
    ExternalStateDependent,
    /// Request relies on untracked conversation context.
    UntrackedConversationContext,
    /// Temperature exceeds configured `max_cacheable_temperature`.
    TemperatureAboveLimit,
    /// Response payload exceeds configured `max_entry_bytes`.
    ResponseTooLarge,
}

impl BypassReason {
    /// Concise stable string suitable for audit event logs.
    pub fn as_code(&self) -> &'static str {
        match self {
            Self::ExplicitBypass => "explicit_bypass",
            Self::ContainsSecret { .. } => "contains_secret",
            Self::FinancialTransaction => "financial_transaction",
            Self::PersonalOrConfidential => "personal_or_confidential",
            Self::ToolExecution => "tool_execution",
            Self::LiveInformation => "live_information",
            Self::ExternalStateDependent => "external_state_dependent",
            Self::UntrackedConversationContext => "untracked_conversation_context",
            Self::TemperatureAboveLimit => "temperature_above_limit",
            Self::ResponseTooLarge => "response_too_large",
        }
    }
}

/// Result of deterministic cache eligibility evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheEligibility {
    /// Safe for exact cache lookup and storage.
    Eligible,
    /// Must bypass both cache lookup and storage.
    Bypass(Vec<BypassReason>),
}

/// Policy evaluator enforcing LATO's default safety invariants.
#[derive(Debug, Clone)]
pub struct PolicyEngine {
    config: PolicyConfig,
    max_entry_bytes: usize,
}

impl PolicyEngine {
    /// Construct a policy engine from configuration.
    pub fn new(config: PolicyConfig, max_entry_bytes: usize) -> Self {
        Self {
            config,
            max_entry_bytes,
        }
    }

    /// Evaluate whether `req` is eligible for exact caching.
    pub fn evaluate_request(&self, req: &NormalizedRequest) -> CacheEligibility {
        let mut reasons = Vec::new();
        let flags = &req.safety;

        if flags.cache_bypass {
            reasons.push(BypassReason::ExplicitBypass);
        }
        if flags.is_financial_transaction {
            reasons.push(BypassReason::FinancialTransaction);
        }
        if self.config.block_sensitive_data && flags.contains_pii_or_confidential {
            reasons.push(BypassReason::PersonalOrConfidential);
        }
        if self.config.block_tool_execution
            && (flags.executes_tools
                || req
                    .messages
                    .iter()
                    .any(|m| m.role == MessageRole::Tool || !m.tool_calls.is_empty()))
        {
            reasons.push(BypassReason::ToolExecution);
        }
        if flags.requires_live_data {
            reasons.push(BypassReason::LiveInformation);
        }
        if flags.depends_on_external_state {
            reasons.push(BypassReason::ExternalStateDependent);
        }
        if flags.has_untracked_context {
            reasons.push(BypassReason::UntrackedConversationContext);
        }

        if let (Some(limit), Some(temp)) = (
            self.config.max_cacheable_temperature,
            req.sampling.temperature,
        ) && temp > limit
        {
            reasons.push(BypassReason::TemperatureAboveLimit);
        }

        if self.config.block_secrets {
            for segment in req.all_text_segments() {
                for finding in detect_secrets(segment) {
                    reasons.push(BypassReason::ContainsSecret {
                        kind: finding.kind.as_str().to_owned(),
                    });
                }
            }
            for value in req.extra_config.values() {
                scan_json_for_secrets(value, &mut reasons);
            }
            if let Some(tc) = &req.tool_choice {
                scan_json_for_secrets(tc, &mut reasons);
            }
            for tool in &req.tools {
                scan_json_for_secrets(&tool.parameters, &mut reasons);
            }
        }

        if reasons.is_empty() {
            CacheEligibility::Eligible
        } else {
            CacheEligibility::Bypass(reasons)
        }
    }

    /// Evaluate whether a provider response payload is safe to persist.
    pub fn evaluate_response(&self, payload: &[u8], has_tool_calls: bool) -> CacheEligibility {
        let mut reasons = Vec::new();

        if payload.len() > self.max_entry_bytes {
            reasons.push(BypassReason::ResponseTooLarge);
        }
        if self.config.block_tool_execution && has_tool_calls {
            reasons.push(BypassReason::ToolExecution);
        }
        if self.config.block_secrets
            && let Ok(text) = std::str::from_utf8(payload)
        {
            for finding in detect_secrets(text) {
                reasons.push(BypassReason::ContainsSecret {
                    kind: finding.kind.as_str().to_owned(),
                });
            }
        }

        if reasons.is_empty() {
            CacheEligibility::Eligible
        } else {
            CacheEligibility::Bypass(reasons)
        }
    }
}

fn scan_json_for_secrets(value: &Value, reasons: &mut Vec<BypassReason>) {
    match value {
        Value::String(s) => {
            for finding in detect_secrets(s) {
                reasons.push(BypassReason::ContainsSecret {
                    kind: finding.kind.as_str().to_owned(),
                });
            }
        }
        Value::Array(items) => {
            for item in items {
                scan_json_for_secrets(item, reasons);
            }
        }
        Value::Object(map) => {
            for v in map.values() {
                scan_json_for_secrets(v, reasons);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::NormalizedMessage;

    fn default_engine() -> PolicyEngine {
        PolicyEngine::new(PolicyConfig::default(), 1024 * 1024)
    }

    #[test]
    fn allows_normal_deterministic_request() {
        let req = NormalizedRequest::simple("openai", "gpt-4o", "Explain BTreeMap vs HashMap");
        assert_eq!(
            default_engine().evaluate_request(&req),
            CacheEligibility::Eligible
        );
    }

    #[test]
    fn blocks_secrets_and_safety_flags() {
        let mut req = NormalizedRequest::simple(
            "openai",
            "gpt-4o",
            "Debug this key: sk-proj-1234567890abcdefghijklmnop",
        );
        match default_engine().evaluate_request(&req) {
            CacheEligibility::Bypass(reasons) => {
                assert!(
                    reasons
                        .iter()
                        .any(|r| matches!(r, BypassReason::ContainsSecret { .. }))
                );
            }
            CacheEligibility::Eligible => panic!("secret must bypass cache"),
        }

        req.messages[0].content = "normal".into();
        req.safety.is_financial_transaction = true;
        req.safety.requires_live_data = true;
        req.safety.depends_on_external_state = true;
        req.safety.has_untracked_context = true;
        req.safety.contains_pii_or_confidential = true;
        req.safety.executes_tools = true;
        req.safety.cache_bypass = true;

        match default_engine().evaluate_request(&req) {
            CacheEligibility::Bypass(reasons) => {
                assert_eq!(reasons.len(), 7);
            }
            CacheEligibility::Eligible => panic!("unsafe flags must bypass cache"),
        }
    }

    #[test]
    fn blocks_tool_role_messages_and_tool_call_responses() {
        let mut req = NormalizedRequest::simple("openai", "gpt-4o", "step");
        req.messages
            .push(NormalizedMessage::text(MessageRole::Tool, "result"));
        assert!(matches!(
            default_engine().evaluate_request(&req),
            CacheEligibility::Bypass(_)
        ));
        assert!(matches!(
            default_engine().evaluate_response(b"{}", true),
            CacheEligibility::Bypass(_)
        ));
    }
}
