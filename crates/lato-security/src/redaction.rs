//! Linear-time secret detection and log redaction.
//!
//! Matched secret values are never included in `SecretFinding` or `Display` output.

use regex::Regex;
use std::sync::LazyLock;

/// Category of sensitive credential or secret material detected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecretKind {
    /// OpenAI-style API key (`sk-...`).
    OpenAiKey,
    /// Anthropic API key (`sk-ant-...`).
    AnthropicKey,
    /// Google AI / Cloud API key (`AIza...`).
    GoogleApiKey,
    /// GitHub personal access or app token (`ghp_...`, `github_pat_...`, etc.).
    GitHubToken,
    /// AWS access key ID (`AKIA...` / `ASIA...`).
    AwsAccessKey,
    /// Slack token (`xoxb-...`, `xoxp-...`, etc.).
    SlackToken,
    /// PEM private key block (`-----BEGIN ... PRIVATE KEY-----`).
    PrivateKeyBlock,
    /// HTTP Bearer authorization token.
    BearerToken,
    /// Basic/user:pass credentials embedded in a URL.
    UrlCredentials,
    /// Generic secret/password/api_key assignment with a non-trivial value.
    GenericSecretAssignment,
}

impl SecretKind {
    /// Stable snake_case identifier suitable for logs and metrics.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenAiKey => "openai_api_key",
            Self::AnthropicKey => "anthropic_api_key",
            Self::GoogleApiKey => "google_api_key",
            Self::GitHubToken => "github_token",
            Self::AwsAccessKey => "aws_access_key",
            Self::SlackToken => "slack_token",
            Self::PrivateKeyBlock => "private_key_block",
            Self::BearerToken => "bearer_token",
            Self::UrlCredentials => "url_credentials",
            Self::GenericSecretAssignment => "generic_secret_assignment",
        }
    }
}

/// Summary of detected secrets without retaining any matched plaintext.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretFinding {
    /// Secret category.
    pub kind: SecretKind,
    /// Number of matches found for this category.
    pub count: usize,
}

struct SecretPattern {
    kind: SecretKind,
    regex: &'static LazyLock<Regex>,
}

static RE_ANTHROPIC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bsk-ant-[A-Za-z0-9_-]{16,}\b").expect("valid anthropic regex"));
static RE_OPENAI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\bsk-(?:proj-|svcacct-)?[A-Za-z0-9_-]{20,}\b").expect("valid openai regex")
});
static RE_GOOGLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\bAIza[0-9A-Za-z_-]{30,}\b").expect("valid google api key regex")
});
static RE_GITHUB: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}\b|\bgithub_pat_[A-Za-z0-9_]{22,}\b")
        .expect("valid github token regex")
});
static RE_AWS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b").expect("valid aws access key regex")
});
static RE_SLACK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\bxox[baprs]-[0-9A-Za-z-]{10,}\b").expect("valid slack token regex")
});
static RE_PRIVATE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----").expect("valid private key regex")
});
static RE_BEARER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bAuthorization\s*:\s*Bearer\s+[A-Za-z0-9._\-+/=]{16,}")
        .expect("valid bearer regex")
});
static RE_URL_CREDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b[a-zA-Z][a-zA-Z0-9+.\-]*://[^\s:/@]+:[^\s/@]{4,}@[^\s/]+")
        .expect("valid url creds regex")
});
static RE_GENERIC_ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)\b(?:api[_\-]?key|secret[_\-]?key|access[_\-]?token|client[_\-]?secret|password|passwd)\b["']?\s*[:=]\s*["']?[A-Za-z0-9._\-+/=!@#$%^&*]{12,}["']?"#,
    )
    .expect("valid generic secret regex")
});

const PATTERNS: &[SecretPattern] = &[
    SecretPattern {
        kind: SecretKind::AnthropicKey,
        regex: &RE_ANTHROPIC,
    },
    SecretPattern {
        kind: SecretKind::OpenAiKey,
        regex: &RE_OPENAI,
    },
    SecretPattern {
        kind: SecretKind::GoogleApiKey,
        regex: &RE_GOOGLE,
    },
    SecretPattern {
        kind: SecretKind::GitHubToken,
        regex: &RE_GITHUB,
    },
    SecretPattern {
        kind: SecretKind::AwsAccessKey,
        regex: &RE_AWS,
    },
    SecretPattern {
        kind: SecretKind::SlackToken,
        regex: &RE_SLACK,
    },
    SecretPattern {
        kind: SecretKind::PrivateKeyBlock,
        regex: &RE_PRIVATE_KEY,
    },
    SecretPattern {
        kind: SecretKind::BearerToken,
        regex: &RE_BEARER,
    },
    SecretPattern {
        kind: SecretKind::UrlCredentials,
        regex: &RE_URL_CREDS,
    },
    SecretPattern {
        kind: SecretKind::GenericSecretAssignment,
        regex: &RE_GENERIC_ASSIGN,
    },
];

/// Scan `text` for known secret patterns. Returns categories and counts only.
pub fn detect_secrets(text: &str) -> Vec<SecretFinding> {
    let mut findings = Vec::new();
    for pattern in PATTERNS {
        let count = pattern.regex.find_iter(text).count();
        if count > 0 {
            findings.push(SecretFinding {
                kind: pattern.kind,
                count,
            });
        }
    }
    findings
}

/// Return `true` if `text` contains any detected secret pattern.
pub fn contains_secrets(text: &str) -> bool {
    PATTERNS.iter().any(|p| p.regex.is_match(text))
}

/// Replace all detected secret spans in `text` with `[REDACTED:<kind>]`.
pub fn redact_secrets(text: &str) -> String {
    let mut output = text.to_owned();
    for pattern in PATTERNS {
        let marker = format!("[REDACTED:{}]", pattern.kind.as_str());
        output = pattern
            .regex
            .replace_all(&output, marker.as_str())
            .into_owned();
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_and_redacts_common_provider_keys() {
        let fake_openai = "sk-proj-1234567890abcdefghijklmnop";
        let fake_anthropic = "sk-ant-api03-1234567890abcdef";
        let fake_google = "AIzaSyA12345678901234567890123456789";
        let fake_github = "ghp_1234567890abcdefghij1234567890";
        let sample = format!(
            "keys: {fake_openai} {fake_anthropic} {fake_google} {fake_github} Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.abcdef"
        );

        let findings = detect_secrets(&sample);
        assert!(findings.iter().any(|f| f.kind == SecretKind::OpenAiKey));
        assert!(findings.iter().any(|f| f.kind == SecretKind::AnthropicKey));
        assert!(findings.iter().any(|f| f.kind == SecretKind::GoogleApiKey));
        assert!(findings.iter().any(|f| f.kind == SecretKind::GitHubToken));
        assert!(findings.iter().any(|f| f.kind == SecretKind::BearerToken));

        let redacted = redact_secrets(&sample);
        assert!(!redacted.contains(fake_openai));
        assert!(!redacted.contains(fake_anthropic));
        assert!(!redacted.contains(fake_google));
        assert!(!redacted.contains(fake_github));
        assert!(redacted.contains("[REDACTED:openai_api_key]"));
        assert!(redacted.contains("[REDACTED:anthropic_api_key]"));
    }

    #[test]
    fn detects_private_key_blocks_and_url_credentials() {
        let text = "-----BEGIN RSA PRIVATE KEY-----\nhttps://admin:supersecret@db.internal/app";
        assert!(contains_secrets(text));
        let redacted = redact_secrets(text);
        assert!(!redacted.contains("supersecret"));
        assert!(redacted.contains("[REDACTED:private_key_block]"));
        assert!(redacted.contains("[REDACTED:url_credentials]"));
    }

    #[test]
    fn detects_generic_secret_assignments() {
        let text = r#"password = "my-very-long-password-123""#;
        assert!(contains_secrets(text));
        let redacted = redact_secrets(text);
        assert!(!redacted.contains("my-very-long-password-123"));

        let json_secret = r#"{"api_key": "supersecretvalue12345"}"#;
        assert!(contains_secrets(json_secret));
        let json_redacted = redact_secrets(json_secret);
        assert!(!json_redacted.contains("supersecretvalue12345"));
    }

    #[test]
    fn does_not_flag_normal_programming_prompts() {
        let text =
            "Explain how ownership and borrowing work in Rust functions returning Result<T, E>.";
        assert!(!contains_secrets(text));
        assert_eq!(redact_secrets(text), text);
    }
}
