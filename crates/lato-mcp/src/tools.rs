//! Explicit MCP tool registry and deterministic handlers.

use lato_context::{ContextIndexer, ScanConfig, git_diff_text, retrieve_context, summarize_repo};
use lato_core::NormalizedRequest;
use lato_core::pipeline::fingerprint_request;
use lato_optimizer::{CompressionOptions, compress_safely, estimate_tokens};
use lato_storage::Database;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

/// MCP tool metadata advertised in `tools/list`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDescriptor {
    /// Unique MCP tool name.
    pub name: &'static str,
    /// Human-readable description.
    pub description: &'static str,
    /// JSON Schema for tool arguments.
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
}

/// Return all M8 MCP tools exposed by LATO.
pub fn list_tools() -> Vec<ToolDescriptor> {
    vec![
        ToolDescriptor {
            name: "lato_cache_stats",
            description: "Return honest exact cache statistics (hits, misses, bypasses, provider-reported and avoided tokens).",
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        },
        ToolDescriptor {
            name: "lato_fingerprint",
            description: "Compute canonical JSON, BLAKE3, and SHA-256 fingerprints for a NormalizedRequest.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "provider": { "type": "string" },
                    "model": { "type": "string" },
                    "prompt": { "type": "string" },
                    "system": { "type": "string" }
                },
                "required": ["provider", "model", "prompt"]
            }),
        },
        ToolDescriptor {
            name: "lato_estimate_tokens",
            description: "Compute a local heuristic token estimate (always labeled is_estimate=true).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "text": { "type": "string" }
                },
                "required": ["text"]
            }),
        },
        ToolDescriptor {
            name: "lato_optimize_prompt",
            description: "Apply lossless, code-fence-preserving whitespace compression and report before/after token estimates.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "text": { "type": "string" }
                },
                "required": ["text"]
            }),
        },
        ToolDescriptor {
            name: "lato_index_repo",
            description: "Incrementally index a local repository (respects .gitignore, skips secrets, 0 unchanged files re-indexed).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo_path": { "type": "string" }
                },
                "required": ["repo_path"]
            }),
        },
        ToolDescriptor {
            name: "lato_repo_summary",
            description: "Return a concise summary of an indexed repository.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo_path": { "type": "string" }
                },
                "required": ["repo_path"]
            }),
        },
        ToolDescriptor {
            name: "lato_retrieve_context",
            description: "Retrieve top-k symbol-aware code chunks matching a query from an indexed repository.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo_path": { "type": "string" },
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                },
                "required": ["repo_path", "query"]
            }),
        },
        ToolDescriptor {
            name: "lato_git_diff_summary",
            description: "Return a bounded, secret-redacted git diff relative to a base ref (default HEAD).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo_path": { "type": "string" },
                    "base_ref": { "type": "string" },
                    "max_bytes": { "type": "integer", "minimum": 256, "maximum": 65536 }
                },
                "required": ["repo_path"]
            }),
        },
    ]
}

/// Dispatch an MCP `tools/call` invocation against `engine` and return the structured JSON result.
pub fn dispatch_tool(
    cache: &lato_cache::ExactCache,
    db: &Database,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    match name {
        "lato_cache_stats" => {
            let stats = cache.stats().map_err(|e| e.to_string())?;
            serde_json::to_value(stats).map_err(|e| e.to_string())
        }
        "lato_fingerprint" => {
            let provider = req_str(args, "provider")?;
            let model = req_str(args, "model")?;
            let prompt = req_str(args, "prompt")?;
            let mut req = NormalizedRequest::simple(provider, model, prompt);
            req.system_instructions = args
                .get("system")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let fp = fingerprint_request(&req).map_err(|e| e.to_string())?;
            Ok(json!({
                "blake3": fp.cache_key.blake3_hex,
                "sha256": fp.cache_key.sha256_hex,
                "namespace_key": fp.cache_key.namespace_key,
                "provider": fp.cache_key.provider,
                "model": fp.cache_key.model,
            }))
        }
        "lato_estimate_tokens" => {
            let text = req_str(args, "text")?;
            let est = estimate_tokens(text);
            serde_json::to_value(est).map_err(|e| e.to_string())
        }
        "lato_optimize_prompt" => {
            let text = req_str(args, "text")?;
            let res = compress_safely(text, &CompressionOptions::default());
            serde_json::to_value(res).map_err(|e| e.to_string())
        }
        "lato_index_repo" => {
            let repo_path = Path::new(req_str(args, "repo_path")?);
            let indexer = ContextIndexer::new(db.clone(), ScanConfig::default());
            let report = indexer
                .index_repository(repo_path)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        "lato_repo_summary" => {
            let repo_path = Path::new(req_str(args, "repo_path")?);
            let summary = summarize_repo(db, repo_path).map_err(|e| e.to_string())?;
            serde_json::to_value(summary).map_err(|e| e.to_string())
        }
        "lato_retrieve_context" => {
            let repo_path = Path::new(req_str(args, "repo_path")?);
            let query = req_str(args, "query")?;
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(5)
                .clamp(1, 50) as usize;
            let hits = retrieve_context(db, repo_path, query, limit).map_err(|e| e.to_string())?;
            serde_json::to_value(hits).map_err(|e| e.to_string())
        }
        "lato_git_diff_summary" => {
            let repo_path = Path::new(req_str(args, "repo_path")?);
            let base_ref = args
                .get("base_ref")
                .and_then(Value::as_str)
                .unwrap_or("HEAD");
            let max_bytes = args
                .get("max_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(16_384)
                .clamp(256, 65_536) as usize;
            let diff = git_diff_text(repo_path, base_ref, max_bytes).map_err(|e| e.to_string())?;
            Ok(json!({ "base_ref": base_ref, "diff_redacted": diff }))
        }
        other => Err(format!("unknown MCP tool: {other}")),
    }
}

fn req_str<'a>(args: &'a Value, field: &str) -> Result<&'a str, String> {
    args.get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing required string argument '{field}'"))
}
