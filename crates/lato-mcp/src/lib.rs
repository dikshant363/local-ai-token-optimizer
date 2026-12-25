//! Stdio JSON-RPC 2.0 Model Context Protocol (MCP) server for LATO.
//!
//! Exposes explicit, read-safe local optimization and context tools compatible with
//! Claude Code, Gemini CLI, and Antigravity without intercepting private app traffic.
//!
//! Note: Implements MCP protocol version `2024-11-05` directly over newline-delimited
//! JSON-RPC 2.0 stdio (zero extra external SDK dependencies).

pub mod server;
pub mod tools;

pub use server::{MCP_PROTOCOL_VERSION, McpServer};
pub use tools::{ToolDescriptor, dispatch_tool, list_tools};

use thiserror::Error;

/// Unified MCP server error type.
#[derive(Debug, Error)]
pub enum McpError {
    /// IO error reading stdin or writing stdout.
    #[error("MCP IO error: {0}")]
    Io(#[from] std::io::Error),
    /// JSON error.
    #[error("MCP JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Result alias for MCP operations.
pub type McpResult<T> = Result<T, McpError>;
