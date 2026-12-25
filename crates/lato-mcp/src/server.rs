//! Newline-delimited JSON-RPC 2.0 MCP stdio server.

use crate::McpResult;
use crate::tools::{dispatch_tool, list_tools};
use lato_core::LatoEngine;
use lato_security::redact_secrets;
use serde_json::{Value, json};
use std::io::{BufRead, Write};

/// Supported MCP specification version.
pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// Stateful MCP server wrapping a [`LatoEngine`].
#[derive(Debug, Clone)]
pub struct McpServer {
    engine: LatoEngine,
}

impl McpServer {
    /// Construct a new MCP server backed by `engine`.
    pub fn new(engine: LatoEngine) -> Self {
        Self { engine }
    }

    /// Process a single JSON-RPC 2.0 line. Returns `Some(response)` for requests,
    /// or `None` for notifications (messages without `id`).
    pub fn handle_line(&self, line: &str) -> Option<Value> {
        let req: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(err) => {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("parse error: {err}") }
                }));
            }
        };

        let id = req.get("id").cloned();
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        // Notifications have no `id` and expect no reply.
        let id = id?;

        let response = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {
                        "tools": { "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "lato-mcp",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            }),
            "ping" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {}
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": list_tools() }
            }),
            "tools/call" => {
                let tool_name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let tool_args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match dispatch_tool(
                    self.engine.cache(),
                    self.engine.cache().database(),
                    tool_name,
                    &tool_args,
                ) {
                    Ok(value) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{
                                "type": "text",
                                "text": serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string())
                            }],
                            "isError": false
                        }
                    }),
                    Err(msg) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{
                                "type": "text",
                                "text": redact_secrets(&msg)
                            }],
                            "isError": true
                        }
                    }),
                }
            }
            other => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("method not found: {other}") }
            }),
        };

        Some(response)
    }

    /// Serve newline-delimited JSON-RPC 2.0 messages until EOF.
    pub fn serve_stdio<R: BufRead, W: Write>(&self, reader: R, mut writer: W) -> McpResult<()> {
        for line in reader.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            if let Some(resp) = self.handle_line(&line) {
                let encoded = serde_json::to_string(&resp)?;
                writeln!(writer, "{encoded}")?;
                writer.flush()?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lato_core::LatoConfig;
    use tempfile::TempDir;

    #[test]
    fn handles_initialize_list_and_tool_calls_over_jsonrpc() {
        let dir = TempDir::new().expect("tempdir");
        let cfg = LatoConfig::default().with_data_dir(dir.path().join("data"));
        let engine = LatoEngine::open(cfg).expect("engine");
        let server = McpServer::new(engine);

        let init = server
            .handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#)
            .expect("init reply");
        assert_eq!(init["result"]["protocolVersion"], MCP_PROTOCOL_VERSION);

        // Notification returns None.
        assert!(
            server
                .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
                .is_none()
        );

        let list = server
            .handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)
            .expect("tools list");
        let tools = list["result"]["tools"].as_array().expect("array");
        assert_eq!(tools.len(), 8);

        let call = server
            .handle_line(
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"lato_estimate_tokens","arguments":{"text":"Hello world from LATO MCP"}}}"#,
            )
            .expect("call reply");
        assert_eq!(call["result"]["isError"], false);
        let text = call["result"]["content"][0]["text"].as_str().expect("text");
        assert!(text.contains("\"is_estimate\": true"));

        let stats = server
            .handle_line(
                r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"lato_cache_stats","arguments":{}}}"#,
            )
            .expect("stats reply");
        assert_eq!(stats["result"]["isError"], false);
    }
}
