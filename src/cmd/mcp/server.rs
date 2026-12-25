//! MCP JSON-RPC 2.0 server loop, dispatch, and host/workdir resolution.

use std::env;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::Args;
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncWrite, BufReader};

use super::login::LoginStore;
use super::output::SessionSpillDir;
use super::tools::SubprocessContext;
use super::{framing, output, tools};
use crate::config::{self, Config, DEFAULT_HOST};
use crate::error::Result;
use crate::repo;

/// Default MCP protocol version advertised when client version is unrecognized.
const DEFAULT_MCP_PROTOCOL_VERSION: &str = "2024-11-05";
/// Known MCP protocol versions echoed back verbatim during `initialize`.
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] =
    &["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

const SERVER_INSTRUCTIONS: &str = "\
CNB (cnb.cool) platform & cloud-native development workspace MCP server.
1. Call `cnb_status` first (passing `cwd` for your repository directory) to check authentication; if logged out, call `cnb_login` and share `verification_url` + `user_code` with the user.
2. Consult `cnb_guide` before authoring `.cnb.yml` pipelines, configuring `services: [vscode]` cloud workspaces, using 4-layer Docker image reuse, or invoking NPCs.
3. Run any CNB CLI operation (issues, PRs, repos, releases, pipelines, search, API) via `cnb_run` with structured `--json` / `--jq` output.
4. Offload heavy builds/tests to remote CNB cloud machines (up to 64 vCPU / GPU) using `cnb_ws_list`, `cnb_ws_sync`, and `cnb_ws_exec`.";

#[derive(Debug, Clone, Default, Args)]
pub struct McpArgs {
    /// Default working directory used for repository and platform inference
    #[arg(long, value_name = "DIR")]
    pub cwd: Option<PathBuf>,
}

/// Stateful MCP JSON-RPC 2.0 server instance.
#[derive(Clone)]
pub struct McpServer {
    cfg: Config,
    default_cwd: PathBuf,
    repo_override: Option<String>,
    host_locked: bool,
    explicit_host: bool,
    debug: bool,
    login: LoginStore,
    spill_dir: Arc<SessionSpillDir>,
}

/// Start the stdio MCP server loop until EOF on stdin.
#[allow(dead_code)]
pub async fn run(args: &McpArgs, cfg: &Config, debug: bool) -> Result<()> {
    run_with_context(args, cfg, None, false, debug).await
}

/// Start the stdio MCP server loop with explicit CLI `--repo` and `--host` provenance.
#[allow(dead_code)]
pub async fn run_with_context(
    args: &McpArgs,
    cfg: &Config,
    repo_override: Option<&str>,
    explicit_host: bool,
    debug: bool,
) -> Result<()> {
    let default_cwd = match &args.cwd {
        Some(dir) => dir.clone(),
        None => env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    let host_locked = explicit_host
        || env::var("CNB_HOST")
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
        || env::var("CNB_API_ENDPOINT")
            .ok()
            .is_some_and(|v| !v.trim().is_empty());

    let server = McpServer::new(cfg.clone(), default_cwd, host_locked, debug)
        .with_context_overrides(super::clean_opt(repo_override), explicit_host);
    let stdin = BufReader::new(tokio::io::stdin());
    let stdout = tokio::io::stdout();
    server.serve(stdin, stdout).await
}

impl McpServer {
    pub fn new(cfg: Config, default_cwd: PathBuf, host_locked: bool, debug: bool) -> Self {
        Self {
            cfg,
            default_cwd,
            repo_override: None,
            host_locked,
            explicit_host: false,
            debug,
            login: LoginStore::default(),
            spill_dir: Arc::new(SessionSpillDir::new()),
        }
    }

    pub fn with_context_overrides(
        mut self,
        repo_override: Option<String>,
        explicit_host: bool,
    ) -> Self {
        self.repo_override = repo_override;
        self.explicit_host = explicit_host;
        self
    }

    #[cfg(test)]
    fn with_isolated_token_file(mut self, path: PathBuf) -> Self {
        self.login = self.login.with_isolated_token_file(path);
        self
    }

    /// Serve JSON-RPC messages from `reader` to `writer` until EOF.
    pub async fn serve<R, W>(&self, mut reader: R, mut writer: W) -> Result<()>
    where
        R: AsyncBufRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        while let Some((framing, raw)) = framing::read_framed_message(&mut reader).await? {
            if self.debug {
                eprintln!("[mcp debug] <- ({framing:?}) {raw}");
            }
            if let Some(resp) = self.handle_raw_json(&raw).await {
                if self.debug {
                    eprintln!("[mcp debug] -> ({framing:?}) {resp}");
                }
                framing::write_framed_message(&mut writer, framing, &resp).await?;
            }
        }
        Ok(())
    }

    /// Parse and dispatch one raw JSON-RPC message (or batch), returning `None` for notifications.
    pub async fn handle_raw_json(&self, raw: &str) -> Option<Value> {
        let parsed: Value = match serde_json::from_str(raw) {
            Ok(v) => v,
            Err(e) => return Some(rpc_error(Value::Null, -32700, format!("Parse error: {e}"))),
        };

        match parsed {
            Value::Array(items) => {
                if items.is_empty() {
                    return Some(rpc_error(
                        Value::Null,
                        -32600,
                        "Invalid Request: empty batch",
                    ));
                }
                let mut responses = Vec::new();
                for item in items {
                    if let Some(r) = self.dispatch_value(item).await {
                        responses.push(r);
                    }
                }
                (!responses.is_empty()).then_some(Value::Array(responses))
            }
            other => self.dispatch_value(other).await,
        }
    }

    async fn dispatch_value(&self, msg: Value) -> Option<Value> {
        let Value::Object(mut map) = msg else {
            return Some(rpc_error(
                Value::Null,
                -32600,
                "Invalid Request: expected JSON object",
            ));
        };

        let raw_id = map.remove("id");
        let has_id = raw_id.is_some();
        let id = raw_id.unwrap_or(Value::Null);

        let Some(Value::String(method)) = map.remove("method") else {
            return Some(rpc_error(
                id,
                -32600,
                "Invalid Request: missing string `method`",
            ));
        };

        // JSON-RPC 2.0 §4.1: notifications (requests without an `id` member) must not be answered
        if !has_id {
            return None;
        }

        let params = map.remove("params").unwrap_or_else(|| json!({}));

        match method.as_str() {
            "initialize" => {
                let requested = params.get("protocolVersion").and_then(Value::as_str);
                let version = negotiate_protocol_version(requested);
                Some(rpc_ok(
                    id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": {
                            "tools": {
                                "listChanged": false
                            }
                        },
                        "serverInfo": {
                            "name": "cnb",
                            "version": env!("CARGO_PKG_VERSION")
                        },
                        "instructions": SERVER_INSTRUCTIONS
                    }),
                ))
            }
            "notifications/initialized" | "initialized" | "notifications/cancelled" => {
                Some(rpc_ok(id, json!({})))
            }
            "ping" => Some(rpc_ok(id, json!({}))),
            "tools/list" => Some(rpc_ok(id, json!({ "tools": tools::tool_definitions() }))),
            "tools/call" => Some(self.handle_tools_call(id, params).await),
            "resources/list" => Some(rpc_ok(id, json!({ "resources": [] }))),
            "prompts/list" => Some(rpc_ok(id, json!({ "prompts": [] }))),
            other => Some(rpc_error(id, -32601, format!("Method not found: {other}"))),
        }
    }

    async fn handle_tools_call(&self, id: Value, mut params: Value) -> Value {
        let Some(name) = params
            .get("name")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
        else {
            return rpc_error(id, -32602, "Invalid params: missing tool `name`");
        };
        let args = match params.as_object_mut().and_then(|m| m.remove("arguments")) {
            Some(obj @ Value::Object(_)) => obj,
            Some(Value::Null) | None => json!({}),
            _ => {
                return rpc_error(
                    id,
                    -32602,
                    "Invalid params: `arguments` must be a JSON object",
                );
            }
        };

        let result = match name.as_str() {
            "cnb_status" => {
                self.with_target_config(&args, true, |_, cfg| async move {
                    self.login.status(&cfg, self.debug).await
                })
                .await
            }
            "cnb_login" => {
                self.with_target_config(&args, true, |_, cfg| async move {
                    self.login.start_login(&cfg, self.debug).await
                })
                .await
            }
            "cnb_logout" => {
                self.with_target_config(&args, true, |_, cfg| async move {
                    self.login.logout(&cfg, self.debug).await
                })
                .await
            }
            "cnb_guide" => tools::tool_guide(&args),
            "cnb_run" => self.call_cnb_run(&args).await,
            "cnb_ws_list" => self.call_ws_list(&args).await,
            "cnb_ws_exec" => self.call_ws_exec(&args).await,
            "cnb_ws_sync" => self.call_ws_sync(&args).await,
            unknown => return rpc_error(id, -32602, format!("Unknown tool: {unknown}")),
        };

        rpc_ok(id, result)
    }

    async fn with_target_config<F, Fut>(
        &self,
        args: &Value,
        allow_host_override: bool,
        f: F,
    ) -> Value
    where
        F: FnOnce(PathBuf, Config) -> Fut,
        Fut: std::future::Future<Output = Value>,
    {
        let cwd = args.get("cwd").and_then(Value::as_str);
        let host = allow_host_override
            .then(|| args.get("host").and_then(Value::as_str))
            .flatten();
        match self.resolve_workdir_and_config(cwd, host) {
            Ok((work_dir, target_cfg)) => f(work_dir, target_cfg).await,
            Err(msg) => output::tool_err(msg),
        }
    }

    async fn call_cnb_run(&self, args: &Value) -> Value {
        let cli_args = match tools::parse_string_array(
            args,
            "args",
            "`args` must be a non-empty array of strings, e.g. [\"--help\"]",
        ) {
            Ok(list) => list,
            Err(msg) => return output::tool_err(msg),
        };
        if let Err(reason) = tools::validate_cnb_run_args(&cli_args) {
            return output::tool_err(reason);
        }
        self.run_subprocess(args, cli_args).await
    }

    async fn call_ws_list(&self, args: &Value) -> Value {
        let cli_args = tools::build_ws_list_args(
            args.get("repo").and_then(Value::as_str),
            args.get("status").and_then(Value::as_str),
        );
        self.run_subprocess(args, cli_args).await
    }

    async fn call_ws_exec(&self, args: &Value) -> Value {
        let command = match tools::parse_string_array(
            args,
            "command",
            "`command` must be a non-empty array of strings",
        ) {
            Ok(list) if !list.is_empty() => list,
            Ok(_) => return output::tool_err("`command` cannot be empty"),
            Err(msg) => return output::tool_err(msg),
        };
        let cli_args = tools::build_ws_exec_args(
            &command,
            args.get("repo").and_then(Value::as_str),
            args.get("branch").and_then(Value::as_str),
            args.get("sn").and_then(Value::as_str),
            args.get("sync").and_then(Value::as_bool),
            args.get("auto_start").and_then(Value::as_bool),
        );
        self.run_subprocess(args, cli_args).await
    }

    async fn call_ws_sync(&self, args: &Value) -> Value {
        let cli_args = tools::build_ws_sync_args(
            args.get("repo").and_then(Value::as_str),
            args.get("branch").and_then(Value::as_str),
            args.get("sn").and_then(Value::as_str),
        );
        self.run_subprocess(args, cli_args).await
    }

    async fn run_subprocess(&self, args: &Value, cli_args: Vec<String>) -> Value {
        let pre_refresh = !self.login.is_isolated();
        let debug = self.debug;
        let has_tool_host = args
            .get("host")
            .and_then(Value::as_str)
            .is_some_and(|h| !h.trim().is_empty());
        let has_tool_cwd = args
            .get("cwd")
            .and_then(Value::as_str)
            .is_some_and(|c| !c.trim().is_empty());
        let explicit_host = self.explicit_host;
        let configured_repo = self.repo_override.clone();
        let spill_dir = Arc::clone(&self.spill_dir);
        let base_host = self.cfg.host.clone();

        self.with_target_config(args, true, |work_dir, target_cfg| async move {
            // Apply server-level `-R/--repo` unless the tool call passed an explicit `cwd` pointing to a git checkout
            let effective_repo = configured_repo
                .as_deref()
                .filter(|_| !has_tool_cwd || repo::find_repo_root(&work_dir).is_none());
            let clear_host_env = explicit_host || has_tool_host || target_cfg.host != base_host;
            let ctx = SubprocessContext {
                work_dir: &work_dir,
                target_cfg: &target_cfg,
                repo_override: effective_repo,
                clear_host_env,
                debug,
                pre_refresh_token: pre_refresh,
                spill_dir: spill_dir.path(),
            };
            tools::execute_cnb_subprocess(&cli_args, &ctx).await
        })
        .await
    }

    fn resolve_workdir_and_config(
        &self,
        cwd_arg: Option<&str>,
        host_arg: Option<&str>,
    ) -> std::result::Result<(PathBuf, Config), String> {
        let work_dir = match super::clean_opt(cwd_arg) {
            Some(raw) => {
                let p = PathBuf::from(&raw);
                if !p.is_dir() {
                    return Err(format!("cwd does not exist or is not a directory: {raw}"));
                }
                p
            }
            None => self.default_cwd.clone(),
        };

        let mut target_cfg = self.cfg.clone();
        if let Some(h) = host_arg
            .map(config::normalize_host)
            .filter(|h| !h.is_empty())
        {
            target_cfg.host = h;
        } else if !self.host_locked
            && let Some(inferred) = infer_cnb_host_from_git(&work_dir, &self.cfg.host)
        {
            target_cfg.host = inferred;
        }
        Ok((work_dir, target_cfg))
    }
}

fn infer_cnb_host_from_git(cwd: &Path, fallback_host: &str) -> Option<String> {
    let root = repo::find_repo_root(cwd)?;
    let remotes = repo::git_remotes(&root).ok()?;
    let known_hosts = config::known_authenticated_hosts().unwrap_or_default();

    for (_, url) in &remotes {
        let Some(host) = extract_remote_host(url) else {
            continue;
        };
        if host == fallback_host
            || host == DEFAULT_HOST
            || host.ends_with(".cnb.cool")
            || known_hosts.iter().any(|k| k == &host)
        {
            return Some(host);
        }
    }
    None
}

fn extract_remote_host(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let after_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let authority = after_scheme.split('/').next()?;
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let norm = config::normalize_host(host_port);
    (!norm.is_empty()).then_some(norm)
}

fn negotiate_protocol_version(requested: Option<&str>) -> &'static str {
    requested
        .and_then(|req| {
            SUPPORTED_PROTOCOL_VERSIONS
                .iter()
                .copied()
                .find(|&k| k == req)
        })
        .unwrap_or(DEFAULT_MCP_PROTOCOL_VERSION)
}

fn rpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn rpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into()
        }
    })
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::time::Duration;

    use clap::{CommandFactory, Parser};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::framing::Framing;
    use super::*;
    use crate::cmd::mcp::test_support::TempDir;

    #[derive(Debug, Parser)]
    struct TestCli {
        #[arg(short = 'R', long, global = true)]
        repo: Option<String>,
        #[arg(long, global = true)]
        host: Option<String>,
        #[arg(long, global = true)]
        debug: bool,
        #[arg(long, global = true)]
        no_color: bool,
        #[command(flatten)]
        mcp: McpArgs,
    }

    #[test]
    fn mcp_args_have_no_clap_flag_collisions() {
        TestCli::command().debug_assert();

        let parsed =
            TestCli::try_parse_from(["cnb-mcp", "--host", "cnb.example.com", "--cwd", "/tmp"])
                .unwrap();
        assert_eq!(parsed.host.as_deref(), Some("cnb.example.com"));
        assert_eq!(parsed.mcp.cwd, Some(PathBuf::from("/tmp")));
    }

    #[tokio::test]
    async fn ndjson_in_memory_dispatch_covers_lifecycle_and_guide() {
        let dir = TempDir::new("cnb-mcp-ndjson");
        let server = McpServer::new(Config::default(), dir.to_path_buf(), true, false)
            .with_isolated_token_file(dir.path().join("token"));

        let input = [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"1.0"}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"cnb_guide","arguments":{"query":"4-layer docker image reuse"}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"cnb_status","arguments":{}}}"#,
        ]
        .join("\n")
            + "\n";

        let reader = BufReader::new(Cursor::new(input.into_bytes()));
        let mut output = Vec::new();
        server.serve(reader, &mut output).await.unwrap();

        let text = String::from_utf8(output).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .collect();

        // 5 requests + 1 notification -> exactly 5 responses
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[0]["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(lines[0]["result"]["serverInfo"]["name"], "cnb");

        assert_eq!(lines[1]["id"], 2);
        assert_eq!(lines[1]["result"], json!({}));

        assert_eq!(lines[2]["id"], 3);
        let tool_list = lines[2]["result"]["tools"].as_array().unwrap();
        assert_eq!(tool_list.len(), 8);
        let names: Vec<&str> = tool_list
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .collect();
        for expected in [
            "cnb_status",
            "cnb_login",
            "cnb_logout",
            "cnb_run",
            "cnb_guide",
            "cnb_ws_list",
            "cnb_ws_exec",
            "cnb_ws_sync",
        ] {
            assert!(names.contains(&expected), "missing tool {expected}");
        }

        assert_eq!(lines[3]["id"], 4);
        assert_eq!(lines[3]["result"]["isError"], false);
        assert!(
            lines[3]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("4-Layer Docker Image Reuse")
        );

        assert_eq!(lines[4]["id"], 5);
        assert!(
            lines[4]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Not logged in")
        );
    }

    #[tokio::test]
    async fn content_length_lsp_framing_handles_multibyte_utf8_roundtrip() {
        let dir = TempDir::new("cnb-mcp-lsp");
        let server = McpServer::new(Config::default(), dir.to_path_buf(), true, false)
            .with_isolated_token_file(dir.path().join("token"));

        let req_body = r#"{"jsonrpc":"2.0","id":"req-utf8","method":"tools/call","params":{"name":"cnb_guide","arguments":{"topic":"npc","query":"工作模式"}}}"#;
        let framed_in = format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\nContent-Length: {}\r\n\r\n{}",
            req_body.len(),
            req_body
        );

        let reader = BufReader::new(Cursor::new(framed_in.into_bytes()));
        let mut out_buf = Vec::new();
        server.serve(reader, &mut out_buf).await.unwrap();

        let mut out_reader = BufReader::new(Cursor::new(out_buf));
        let (framing, resp_raw) = framing::read_framed_message(&mut out_reader)
            .await
            .unwrap()
            .expect("one response");
        assert_eq!(framing, Framing::ContentLength);

        let resp: Value = serde_json::from_str(&resp_raw).unwrap();
        assert_eq!(resp["id"], "req-utf8");
        assert_eq!(resp["result"]["isError"], false);
        assert!(
            resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("@CodeBuddy")
        );
    }

    #[tokio::test]
    async fn login_spawns_background_poller_persists_token_and_logout_clears_it() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let host = format!("127.0.0.1:{}", addr.port());

        let host_for_srv = host.clone();
        let srv_handle = tokio::spawn(async move {
            let mut token_polls = 0usize;
            for _ in 0..4 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");

                let (status, body) = if first_line.starts_with("POST /oauth2/device/auth") {
                    (
                        "200 OK",
                        json!({
                            "device_code": "dev-123",
                            "user_code": "CODE-9999",
                            "verification_uri": format!("http://{host_for_srv}/verify"),
                            "verification_uri_complete": format!("http://{host_for_srv}/verify?code=CODE-9999"),
                            "expires_in": 120,
                            "interval": 1
                        })
                        .to_string(),
                    )
                } else if first_line.starts_with("POST /oauth2/token") {
                    token_polls += 1;
                    if token_polls == 1 {
                        (
                            "400 Bad Request",
                            r#"{"error":"authorization_pending"}"#.to_string(),
                        )
                    } else {
                        (
                            "200 OK",
                            r#"{"access_token":"mcp_tok_xyz","refresh_token":"mcp_ref_xyz","expires_in":3600}"#
                                .to_string(),
                        )
                    }
                } else if first_line.starts_with("GET /user") {
                    ("200 OK", r#"{"username":"mcp-tester"}"#.to_string())
                } else {
                    ("404 Not Found", r#"{"errmsg":"not found"}"#.to_string())
                };

                let http = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(http.as_bytes()).await;
            }
        });

        let dir = TempDir::new("cnb-mcp-oauth");
        let token_file = dir.path().join("token");
        let cfg = Config {
            host,
            ..Config::default()
        };
        let server = McpServer::new(cfg, dir.to_path_buf(), true, false)
            .with_isolated_token_file(token_file.clone());

        let login_resp = server
            .handle_raw_json(
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"cnb_login","arguments":{}}}"#,
            )
            .await
            .unwrap();
        let login_text = login_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(login_text.contains("CODE-9999"), "got: {login_text}");
        assert!(login_text.contains("/verify?code=CODE-9999"));

        for _ in 0..30 {
            if token_file.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        assert!(token_file.exists(), "background poller should save token");

        let status_resp = server
            .handle_raw_json(
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"cnb_status","arguments":{}}}"#,
            )
            .await
            .unwrap();
        let status_text = status_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(status_text.contains("mcp-tester"), "got: {status_text}");

        let logout_resp = server
            .handle_raw_json(
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"cnb_logout","arguments":{}}}"#,
            )
            .await
            .unwrap();
        assert!(
            logout_resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Logged out")
        );
        assert!(!token_file.exists());

        srv_handle.abort();
    }

    #[tokio::test]
    async fn jsonrpc_errors_follow_spec_codes() {
        let server = McpServer::new(Config::default(), env::temp_dir(), true, false);

        let parse_err = server.handle_raw_json("{bad json").await.unwrap();
        assert_eq!(parse_err["error"]["code"], -32700);

        let invalid_req = server
            .handle_raw_json(r#"{"jsonrpc":"2.0","id":1}"#)
            .await
            .unwrap();
        assert_eq!(invalid_req["error"]["code"], -32600);

        // Invalid request without `id` still returns -32600 with `id: null`
        let invalid_no_id = server
            .handle_raw_json(r#"{"jsonrpc":"2.0"}"#)
            .await
            .unwrap();
        assert_eq!(invalid_no_id["error"]["code"], -32600);
        assert!(invalid_no_id["id"].is_null());

        // Notifications (valid method, no `id` member) must produce no response
        assert!(
            server
                .handle_raw_json(r#"{"jsonrpc":"2.0","method":"ping"}"#)
                .await
                .is_none()
        );
        assert!(
            server
                .handle_raw_json(r#"{"jsonrpc":"2.0","method":"tools/list"}"#)
                .await
                .is_none()
        );

        let not_found = server
            .handle_raw_json(r#"{"jsonrpc":"2.0","id":2,"method":"unknown/method"}"#)
            .await
            .unwrap();
        assert_eq!(not_found["error"]["code"], -32601);

        let bad_tool = server
            .handle_raw_json(
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"nonexistent"}}"#,
            )
            .await
            .unwrap();
        assert_eq!(bad_tool["error"]["code"], -32602);
    }
}
