//! Claude Code explicit MCP integration config generator.

use crate::{McpIntegrationSnippet, mcp_command_entry};
use serde_json::json;
use std::path::Path;

/// Generate a `.mcp.json` / `~/.claude.json` MCP server entry for Claude Code.
pub fn claude_code_mcp_snippet(lato_binary: &Path) -> McpIntegrationSnippet {
    let entry = mcp_command_entry(lato_binary);
    let doc = json!({
        "mcpServers": {
            "lato": entry
        }
    });
    McpIntegrationSnippet {
        agent: "Claude Code",
        mechanism: "explicit_mcp_stdio",
        config_path_hint: ".mcp.json or ~/.claude.json",
        json_snippet: serde_json::to_string_pretty(&doc).unwrap_or_default(),
    }
}
