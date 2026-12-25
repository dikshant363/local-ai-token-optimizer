//! GitHub / Git repository context helper (zero stored tokens, local-only inspection).

use lato_context::{ContextResult, RepoInfo, discover_repo, git_diff_text};
use std::path::Path;

/// Discover a local Git/GitHub repository without performing network calls.
pub fn inspect_local_repo(path: &Path) -> ContextResult<Option<RepoInfo>> {
    discover_repo(path)
}

/// Produce a bounded, secret-redacted diff summary suitable for PR context.
pub fn redacted_pr_diff(
    repo_root: &Path,
    base_ref: &str,
    max_bytes: usize,
) -> ContextResult<String> {
    git_diff_text(repo_root, base_ref, max_bytes)
}

#[cfg(test)]
mod tests {
    use crate::antigravity::antigravity_mcp_snippet;
    use crate::claude_code::claude_code_mcp_snippet;
    use crate::gemini_cli::gemini_cli_mcp_snippet;
    use std::path::Path;

    #[test]
    fn generates_valid_mcp_json_snippets_for_all_agents() {
        let bin = Path::new("/usr/local/bin/lato");
        for snip in [
            claude_code_mcp_snippet(bin),
            gemini_cli_mcp_snippet(bin),
            antigravity_mcp_snippet(bin),
        ] {
            let parsed: serde_json::Value =
                serde_json::from_str(&snip.json_snippet).expect("valid json");
            assert_eq!(
                parsed["mcpServers"]["lato"]["command"],
                "/usr/local/bin/lato"
            );
            assert_eq!(parsed["mcpServers"]["lato"]["args"][0], "mcp");
            assert_eq!(parsed["mcpServers"]["lato"]["args"][1], "serve");
        }
    }
}
