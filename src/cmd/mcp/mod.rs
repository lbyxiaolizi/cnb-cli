//! `cnb mcp` — zero-Node native Rust stdio MCP (Model Context Protocol) server.
//!
//! Speaks JSON-RPC 2.0 over `tokio::io::stdin()` / `tokio::io::stdout()`,
//! automatically detecting and replying in whichever framing the client uses:
//! * **NDJSON** (newline-delimited JSON-RPC lines — standard MCP stdio transport
//!   used by Claude Code, CodeBuddy, Cursor, Claude Desktop, and Antigravity)
//! * **`Content-Length:` headers** (LSP-style HTTP header framing)
//!
//! Exposes 8 tools:
//! * `cnb_status`  — check login status & refresh expiring tokens
//! * `cnb_login`   — start OAuth2 device authorization with background polling
//! * `cnb_logout`  — revoke and delete stored host credentials
//! * `cnb_run`     — execute any non-interactive `cnb` subcommand safely
//! * `cnb_guide`   — searchable embedded CNB platform & CLI reference
//! * `cnb_ws_list` — list cloud-native workspaces as structured JSON
//! * `cnb_ws_exec` — execute commands remotely on a CNB cloud workspace
//! * `cnb_ws_sync` — incrementally sync local working tree to a cloud workspace

mod framing;
mod guide;
mod login;
mod output;
mod server;
mod tools;

#[allow(unused_imports)]
pub use framing::Framing;
#[allow(unused_imports)]
pub use server::McpServer;
#[allow(unused_imports)]
pub use server::{McpArgs, run, run_with_context};

pub(super) fn clean_opt(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

#[cfg(test)]
pub(super) mod test_support {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::{env, fs, process};

    static DIR_COUNTER: AtomicU64 = AtomicU64::new(1);

    pub(super) struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        pub(super) fn new(prefix: &str) -> Self {
            let seq = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = env::temp_dir().join(format!("{prefix}-{}-{seq}", process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        pub(super) fn path(&self) -> &Path {
            &self.path
        }

        pub(super) fn to_path_buf(&self) -> PathBuf {
            self.path.clone()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}
