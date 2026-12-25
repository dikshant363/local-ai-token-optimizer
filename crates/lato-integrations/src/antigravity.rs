//! Antigravity explicit MCP integration config generator.

use crate::{McpIntegrationSnippet, mcp_command_entry};
use serde_json::json;
use std::path::Path;

/// Generate an Antigravity MCP server configuration entry.
pub fn antigravity_mcp_snippet(lato_binary: &Path) -> McpIntegrationSnippet {
    let entry = mcp_command_entry(lato_binary);
    let doc = json!({
        "mcpServers": {
            "lato": entry
        }
    });
    McpIntegrationSnippet {
        agent: "Antigravity",
        mechanism: "explicit_mcp_stdio",
        config_path_hint: "~/.gemini/antigravity/mcp_config.json",
        json_snippet: serde_json::to_string_pretty(&doc).unwrap_or_default(),
    }
}
