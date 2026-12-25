//! Explicit integration config generators for external coding agents and GitHub.
//!
//! LATO never claims transparent interception of closed applications. Each integration
//! uses a documented, user-approved mechanism (MCP stdio or explicit Git discovery).

pub mod antigravity;
pub mod claude_code;
pub mod gemini_cli;
pub mod github;

use serde::{Deserialize, Serialize};
use std::path::Path;

/// Honest metadata describing an explicit MCP integration snippet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpIntegrationSnippet {
    /// Target agent name.
    pub agent: &'static str,
    /// Integration mechanism (always explicit, never interception).
    pub mechanism: &'static str,
    /// Typical user config file location.
    pub config_path_hint: &'static str,
    /// JSON snippet containing the `mcpServers.lato` entry.
    pub json_snippet: String,
}

/// Build the standard `lato` MCP command definition shared across agent configs.
pub(crate) fn mcp_command_entry(lato_binary: &Path) -> serde_json::Value {
    serde_json::json!({
        "command": lato_binary.to_string_lossy(),
        "args": ["mcp", "serve"]
    })
}
