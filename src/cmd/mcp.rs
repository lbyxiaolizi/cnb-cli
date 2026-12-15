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

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::api::client::Client;
use crate::api::model::Account;
use crate::auth::{self, Auth, PollOutcome};
use crate::config::{self, Config, Credential, DEFAULT_CLIENT_ID, DEFAULT_HOST};
use crate::error::{Error, Result};

/// Default MCP protocol version advertised when client version is unrecognized.
const DEFAULT_MCP_PROTOCOL_VERSION: &str = "2024-11-05";
/// Known MCP protocol versions echoed back verbatim during `initialize`.
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] =
    &["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

/// Hard ceiling on a single `Content-Length` frame (32 MiB).
const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;
/// Subprocess output truncation threshold (100 KiB).
const MAX_INLINE_OUTPUT_BYTES: usize = 100 * 1024;
/// Bytes retained from head and tail when truncating >100 KiB tool outputs.
const TRUNCATE_HEAD_BYTES: usize = 40 * 1024;
const TRUNCATE_TAIL_BYTES: usize = 40 * 1024;
/// Maximum background OAuth2 device-code poll window (10 minutes).
const MAX_LOGIN_POLL_SECS: u64 = 600;

static SPILL_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Default, Args)]
pub struct McpArgs {
    /// Default working directory used for repository and platform inference
    #[arg(long, value_name = "DIR")]
    pub cwd: Option<PathBuf>,
}

/// Wire framing detected from an incoming JSON-RPC message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Framing {
    /// Newline-delimited JSON (`{...}\n`).
    Ndjson,
    /// `Content-Length: <bytes>\r\n\r\n{...}`.
    ContentLength,
}

#[derive(Debug, Clone)]
struct PendingLogin {
    verification_url: String,
    user_code: String,
    deadline: tokio::time::Instant,
}

#[derive(Debug, Default)]
struct LoginState {
    pending: HashMap<String, PendingLogin>,
    last_error: HashMap<String, String>,
}

/// Isolated credential file store used only in unit tests so tests never touch
/// the developer's real `~/.cnb/token`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct IsolatedTokenEnvelope {
    #[serde(default)]
    auths: BTreeMap<String, Credential>,
}

/// Stateful MCP JSON-RPC 2.0 server instance.
#[derive(Clone)]
pub struct McpServer {
    cfg: Config,
    default_cwd: PathBuf,
    host_locked: bool,
    debug: bool,
    login_state: Arc<Mutex<LoginState>>,
    isolated_token_file: Option<PathBuf>,
}

/// Start the stdio MCP server loop until EOF on stdin.
pub async fn run(args: &McpArgs, cfg: &Config, debug: bool) -> Result<()> {
    let default_cwd = match &args.cwd {
        Some(dir) => dir.clone(),
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    let host_locked = std::env::var("CNB_HOST")
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
        || std::env::var("CNB_API_ENDPOINT")
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
        || cfg.host != DEFAULT_HOST;

    let server = McpServer::new(cfg.clone(), default_cwd, host_locked, debug);
    let stdin = tokio::io::BufReader::new(tokio::io::stdin());
    let stdout = tokio::io::stdout();
    server.serve(stdin, stdout).await
}

impl McpServer {
    pub fn new(cfg: Config, default_cwd: PathBuf, host_locked: bool, debug: bool) -> Self {
        Self {
            cfg,
            default_cwd,
            host_locked,
            debug,
            login_state: Arc::new(Mutex::new(LoginState::default())),
            isolated_token_file: None,
        }
    }

    #[cfg(test)]
    fn with_isolated_token_file(mut self, path: PathBuf) -> Self {
        self.isolated_token_file = Some(path);
        self
    }

    /// Serve JSON-RPC messages from `reader` to `writer` until EOF.
    pub async fn serve<R, W>(&self, mut reader: R, mut writer: W) -> Result<()>
    where
        R: AsyncBufRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        while let Some((framing, raw)) = read_framed_message(&mut reader).await? {
            if self.debug {
                eprintln!("[mcp debug] <- ({framing:?}) {raw}");
            }
            if let Some(resp) = self.handle_raw_json(&raw).await {
                if self.debug {
                    eprintln!("[mcp debug] -> ({framing:?}) {resp}");
                }
                write_framed_message(&mut writer, framing, &resp).await?;
            }
        }
        Ok(())
    }

    /// Parse and dispatch one raw JSON-RPC message (or batch), returning `None`
    /// for notifications.
    pub async fn handle_raw_json(&self, raw: &str) -> Option<Value> {
        let parsed: Value = match serde_json::from_str(raw) {
            Ok(v) => v,
            Err(e) => {
                return Some(rpc_error(Value::Null, -32700, format!("Parse error: {e}")));
            }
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
                if responses.is_empty() {
                    None
                } else {
                    Some(Value::Array(responses))
                }
            }
            other => self.dispatch_value(other).await,
        }
    }

    async fn dispatch_value(&self, msg: Value) -> Option<Value> {
        let Value::Object(map) = msg else {
            return Some(rpc_error(
                Value::Null,
                -32600,
                "Invalid Request: expected JSON object",
            ));
        };

        let has_id = map.contains_key("id");
        let id = map.get("id").cloned().unwrap_or(Value::Null);

        let Some(method) = map.get("method").and_then(Value::as_str) else {
            return if has_id {
                Some(rpc_error(
                    id,
                    -32600,
                    "Invalid Request: missing string `method`",
                ))
            } else {
                None
            };
        };

        let params = map.get("params").cloned().unwrap_or_else(|| json!({}));

        match method {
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
                if has_id {
                    Some(rpc_ok(id, json!({})))
                } else {
                    None
                }
            }
            m if m.starts_with("notifications/") && !has_id => None,
            "ping" => Some(rpc_ok(id, json!({}))),
            "tools/list" => Some(rpc_ok(
                id,
                json!({
                    "tools": tool_definitions()
                }),
            )),
            "tools/call" => {
                if !has_id {
                    return None;
                }
                Some(self.handle_tools_call(id, &params).await)
            }
            "resources/list" => Some(rpc_ok(id, json!({ "resources": [] }))),
            "prompts/list" => Some(rpc_ok(id, json!({ "prompts": [] }))),
            other => {
                if has_id {
                    Some(rpc_error(id, -32601, format!("Method not found: {other}")))
                } else {
                    None
                }
            }
        }
    }

    async fn handle_tools_call(&self, id: Value, params: &Value) -> Value {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return rpc_error(id, -32602, "Invalid params: missing tool `name`");
        };
        let args = match params.get("arguments") {
            Some(Value::Object(_)) => params.get("arguments").unwrap().clone(),
            Some(Value::Null) | None => json!({}),
            _ => {
                return rpc_error(
                    id,
                    -32602,
                    "Invalid params: `arguments` must be a JSON object",
                );
            }
        };

        let result = match name {
            "cnb_status" => self.tool_status(&args).await,
            "cnb_login" => self.tool_login(&args).await,
            "cnb_logout" => self.tool_logout(&args).await,
            "cnb_run" => self.tool_run(&args).await,
            "cnb_guide" => self.tool_guide(&args),
            "cnb_ws_list" => self.tool_ws_list(&args).await,
            "cnb_ws_exec" => self.tool_ws_exec(&args).await,
            "cnb_ws_sync" => self.tool_ws_sync(&args).await,
            unknown => {
                return rpc_error(id, -32602, format!("Unknown tool: {unknown}"));
            }
        };

        rpc_ok(id, result)
    }

    // -----------------------------------------------------------------------
    // Context & credential helpers
    // -----------------------------------------------------------------------

    fn resolve_workdir_and_config(
        &self,
        cwd_arg: Option<&str>,
        host_arg: Option<&str>,
    ) -> std::result::Result<(PathBuf, Config), String> {
        let work_dir = match cwd_arg.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                let p = PathBuf::from(raw);
                if !p.exists() || !p.is_dir() {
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
        } else if !self.host_locked {
            if let Some(inferred) = infer_cnb_host_from_git(&work_dir, &self.cfg.host) {
                target_cfg.host = inferred;
            }
        }
        Ok((work_dir, target_cfg))
    }

    fn load_stored_cred(&self, host: &str) -> Result<Option<Credential>> {
        if let Some(ref path) = self.isolated_token_file {
            if !path.exists() {
                return Ok(None);
            }
            let raw = std::fs::read_to_string(path)?;
            let env: IsolatedTokenEnvelope = serde_json::from_str(&raw)?;
            let key = normalize_or_default(host);
            return Ok(env.auths.get(&key).cloned());
        }
        config::load_credential(host)
    }

    fn save_stored_cred(&self, host: &str, cred: &Credential) -> Result<()> {
        if let Some(ref path) = self.isolated_token_file {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut env = if path.exists() {
                let raw = std::fs::read_to_string(path)?;
                serde_json::from_str::<IsolatedTokenEnvelope>(&raw).unwrap_or_default()
            } else {
                IsolatedTokenEnvelope::default()
            };
            env.auths.insert(normalize_or_default(host), cred.clone());
            std::fs::write(path, serde_json::to_string_pretty(&env)?)?;
            return Ok(());
        }
        config::save_credential(host, cred)
    }

    fn delete_stored_cred(&self, host: &str) -> Result<bool> {
        if let Some(ref path) = self.isolated_token_file {
            if !path.exists() {
                return Ok(false);
            }
            let raw = std::fs::read_to_string(path)?;
            let mut env: IsolatedTokenEnvelope = serde_json::from_str(&raw).unwrap_or_default();
            let removed = env.auths.remove(&normalize_or_default(host)).is_some();
            if env.auths.is_empty() {
                let _ = std::fs::remove_file(path);
            } else {
                std::fs::write(path, serde_json::to_string_pretty(&env)?)?;
            }
            return Ok(removed);
        }
        config::delete_credential(host)
    }

    // -----------------------------------------------------------------------
    // Tool implementations
    // -----------------------------------------------------------------------

    async fn tool_status(&self, args: &Value) -> Value {
        let cwd = args.get("cwd").and_then(Value::as_str);
        let host = args.get("host").and_then(Value::as_str);
        let (_, target_cfg) = match self.resolve_workdir_and_config(cwd, host) {
            Ok(pair) => pair,
            Err(msg) => return tool_err(msg),
        };

        let pending_info = {
            let mut guard = self.login_state.lock().unwrap();
            if let Some(p) = guard.pending.get(&target_cfg.host) {
                if tokio::time::Instant::now() < p.deadline {
                    Some(p.clone())
                } else {
                    guard.pending.remove(&target_cfg.host);
                    None
                }
            } else {
                None
            }
        };

        // Resolve active token (isolated store in unit tests, real Auth in production).
        let (token, source_label, mut cred, refreshed) = if self.isolated_token_file.is_some() {
            match self.load_stored_cred(&target_cfg.host) {
                Ok(Some(c)) if !c.access_token.trim().is_empty() => (
                    c.access_token.clone(),
                    "credential file".to_string(),
                    Some(c),
                    false,
                ),
                _ => {
                    return self.not_logged_in_status(&target_cfg.host, pending_info.as_ref());
                }
            }
        } else {
            let before = config::load_credential(&target_cfg.host).ok().flatten();
            let auth = Auth::new(target_cfg.clone(), self.debug);
            match auth.resolve_fresh().await {
                Ok(res) => {
                    let was_refreshed =
                        before.as_ref().is_some_and(|b| b.access_token != res.token);
                    (
                        res.token,
                        res.source.to_string(),
                        res.credential,
                        was_refreshed,
                    )
                }
                Err(_) => {
                    return self.not_logged_in_status(&target_cfg.host, pending_info.as_ref());
                }
            }
        };

        let mut login_user = cred
            .as_ref()
            .and_then(|c| c.login.clone())
            .filter(|s| !s.trim().is_empty());

        if let Ok(client) = Client::new(target_cfg.api_endpoint(), Some(token), self.debug) {
            match client.get::<Account>("/user", &[]).await {
                Ok(account) => {
                    let handle = account.login().to_string();
                    if !handle.is_empty() && handle != "unknown" {
                        login_user = Some(handle.clone());
                        if let Some(ref mut c) = cred {
                            if c.login.as_deref() != Some(handle.as_str()) {
                                c.login = Some(handle);
                                let _ = self.save_stored_cred(&target_cfg.host, c);
                            }
                        }
                    }
                }
                Err(Error::Api { status: 401, .. }) => {
                    return tool_ok(format!(
                        "Not logged in to {}: stored token was rejected (401 Unauthorized). Call cnb_login to re-authenticate.",
                        target_cfg.host
                    ));
                }
                Err(_) => {}
            }
        }

        let who = login_user.map(|u| format!(" as {u}")).unwrap_or_default();
        let refresh_note = if refreshed { ", auto-refreshed" } else { "" };
        tool_ok(format!(
            "Logged in to {}{who} (token source: {source_label}{refresh_note}, endpoint: {}).",
            target_cfg.host,
            target_cfg.api_endpoint()
        ))
    }

    fn not_logged_in_status(&self, host: &str, pending: Option<&PendingLogin>) -> Value {
        if let Some(p) = pending {
            return tool_ok(format!(
                "Login to {host} is in progress.\nverification_url: {}\nuser_code: {}\nComplete authorization in your browser, then call cnb_status again.",
                p.verification_url, p.user_code
            ));
        }
        let last_err = self
            .login_state
            .lock()
            .unwrap()
            .last_error
            .get(host)
            .cloned();
        match last_err {
            Some(err) => tool_ok(format!(
                "Not logged in to {host} (last login attempt failed: {err}). Call cnb_login to authenticate."
            )),
            None => tool_ok(format!(
                "Not logged in to {host}. Call cnb_login to authenticate."
            )),
        }
    }

    async fn tool_login(&self, args: &Value) -> Value {
        let cwd = args.get("cwd").and_then(Value::as_str);
        let host = args.get("host").and_then(Value::as_str);
        let (_, target_cfg) = match self.resolve_workdir_and_config(cwd, host) {
            Ok(pair) => pair,
            Err(msg) => return tool_err(msg),
        };

        {
            let mut guard = self.login_state.lock().unwrap();
            if let Some(p) = guard.pending.get(&target_cfg.host) {
                if tokio::time::Instant::now() < p.deadline {
                    return tool_ok(format!(
                        "Device authorization for {} is already in progress:\nverification_url: {}\nuser_code: {}\n\nOpen the URL in your browser and call cnb_status once authorized.",
                        target_cfg.host, p.verification_url, p.user_code
                    ));
                }
                guard.pending.remove(&target_cfg.host);
            }
        }

        let oauth_base = target_cfg.oauth_base();
        let device =
            match auth::request_device_code(&oauth_base, DEFAULT_CLIENT_ID, None, self.debug).await
            {
                Ok(dc) => dc,
                Err(e) => {
                    return tool_err(format!(
                        "Failed to request OAuth2 device code from {oauth_base}: {e}"
                    ));
                }
            };

        let verification_url = device.verification_url().to_string();
        let user_code = device.user_code.clone();
        let device_code = device.device_code.clone();
        let mut interval = device.interval_secs();
        // Allow fast sub-second/1s polling in local mock servers while respecting RFC defaults.
        if oauth_base.starts_with("http://127.0.0.1") || oauth_base.starts_with("http://localhost")
        {
            interval = device.interval.filter(|&i| i > 0).unwrap_or(1).min(5);
        }
        let ttl = device
            .expires_in
            .filter(|&s| s > 0)
            .map(|s| (s as u64).min(MAX_LOGIN_POLL_SECS))
            .unwrap_or(MAX_LOGIN_POLL_SECS);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(ttl);

        {
            let mut guard = self.login_state.lock().unwrap();
            guard.last_error.remove(&target_cfg.host);
            guard.pending.insert(
                target_cfg.host.clone(),
                PendingLogin {
                    verification_url: verification_url.clone(),
                    user_code: user_code.clone(),
                    deadline,
                },
            );
        }

        let server_clone = self.clone();
        let host_key = target_cfg.host.clone();
        let debug = self.debug;
        tokio::spawn(async move {
            loop {
                if tokio::time::Instant::now() >= deadline {
                    let mut guard = server_clone.login_state.lock().unwrap();
                    guard.pending.remove(&host_key);
                    guard.last_error.insert(
                        host_key,
                        "device code expired before authorization completed".into(),
                    );
                    break;
                }
                tokio::time::sleep(Duration::from_secs(interval)).await;
                match auth::poll_for_token(&oauth_base, DEFAULT_CLIENT_ID, &device_code, debug)
                    .await
                {
                    Ok(PollOutcome::Pending) => {}
                    Ok(PollOutcome::SlowDown) => {
                        interval = (interval + 5).min(60);
                    }
                    Ok(PollOutcome::Ready(token)) => {
                        if token.access_token.trim().is_empty() {
                            let mut guard = server_clone.login_state.lock().unwrap();
                            guard.pending.remove(&host_key);
                            guard
                                .last_error
                                .insert(host_key, "server returned an empty access_token".into());
                            break;
                        }
                        let cred = Credential {
                            access_token: token.access_token,
                            refresh_token: token.refresh_token,
                            expires_at: token.expires_in.map(|s| config::now_secs() + s),
                            token_type: token.token_type.or_else(|| Some("bearer".into())),
                            scope: token.scope,
                            platform_url: oauth_base.clone(),
                            client_id: DEFAULT_CLIENT_ID.to_string(),
                            login_host: Some(oauth_base.clone()),
                            login: None,
                        };
                        let save_res = server_clone.save_stored_cred(&host_key, &cred);
                        let mut guard = server_clone.login_state.lock().unwrap();
                        guard.pending.remove(&host_key);
                        if let Err(e) = save_res {
                            guard
                                .last_error
                                .insert(host_key, format!("failed to persist token: {e}"));
                        }
                        break;
                    }
                    Err(e) => {
                        let mut guard = server_clone.login_state.lock().unwrap();
                        guard.pending.remove(&host_key);
                        guard.last_error.insert(host_key, e.to_string());
                        break;
                    }
                }
            }
        });

        let valid_mins = (ttl / 60).max(1);
        tool_ok(format!(
            "Open this URL in your browser to authorize CNB ({}):\nverification_url: {verification_url}\nuser_code: {user_code}\n\nBackground authorization polling started (expires in ~{valid_mins} min). Once approved in the browser, credentials are automatically saved to ~/.cnb/token; call cnb_status to confirm.",
            target_cfg.host
        ))
    }

    async fn tool_logout(&self, args: &Value) -> Value {
        let cwd = args.get("cwd").and_then(Value::as_str);
        let host = args.get("host").and_then(Value::as_str);
        let (_, target_cfg) = match self.resolve_workdir_and_config(cwd, host) {
            Ok(pair) => pair,
            Err(msg) => return tool_err(msg),
        };

        {
            let mut guard = self.login_state.lock().unwrap();
            guard.pending.remove(&target_cfg.host);
            guard.last_error.remove(&target_cfg.host);
        }

        let removed = if self.isolated_token_file.is_some() {
            self.delete_stored_cred(&target_cfg.host)
        } else {
            Auth::new(target_cfg.clone(), self.debug).logout().await
        };

        match removed {
            Ok(true) => tool_ok(format!("Logged out of {}.", target_cfg.host)),
            Ok(false) => tool_ok(format!("Not logged in to {}.", target_cfg.host)),
            Err(e) => tool_err(format!("Failed to log out of {}: {e}", target_cfg.host)),
        }
    }

    async fn tool_run(&self, args: &Value) -> Value {
        let Some(raw_list) = args.get("args").and_then(Value::as_array) else {
            return tool_err("`args` must be a non-empty array of strings, e.g. [\"--help\"]");
        };
        let mut cli_args = Vec::with_capacity(raw_list.len());
        for item in raw_list {
            let Some(s) = item.as_str() else {
                return tool_err("every element in `args` must be a string");
            };
            cli_args.push(s.to_string());
        }

        if let Err(reason) = validate_cnb_run_args(&cli_args) {
            return tool_err(reason);
        }

        let cwd = args.get("cwd").and_then(Value::as_str);
        let (work_dir, target_cfg) = match self.resolve_workdir_and_config(cwd, None) {
            Ok(pair) => pair,
            Err(msg) => return tool_err(msg),
        };

        self.execute_cnb_subprocess(&cli_args, &work_dir, &target_cfg)
            .await
    }

    fn tool_guide(&self, args: &Value) -> Value {
        let topic = args
            .get("topic")
            .and_then(Value::as_str)
            .or_else(|| args.get("name").and_then(Value::as_str));
        let query = args.get("query").and_then(Value::as_str);

        let (text, is_err) = lookup_guide(topic, query);
        if is_err {
            tool_err(text)
        } else {
            tool_ok(text)
        }
    }

    async fn tool_ws_list(&self, args: &Value) -> Value {
        let repo = args.get("repo").and_then(Value::as_str);
        let status = args.get("status").and_then(Value::as_str);
        let cwd = args.get("cwd").and_then(Value::as_str);

        let (work_dir, target_cfg) = match self.resolve_workdir_and_config(cwd, None) {
            Ok(pair) => pair,
            Err(msg) => return tool_err(msg),
        };

        let cli_args = build_ws_list_args(repo, status);
        self.execute_cnb_subprocess(&cli_args, &work_dir, &target_cfg)
            .await
    }

    async fn tool_ws_exec(&self, args: &Value) -> Value {
        let Some(raw_cmd) = args.get("command").and_then(Value::as_array) else {
            return tool_err("`command` must be a non-empty array of strings");
        };
        let mut command = Vec::with_capacity(raw_cmd.len());
        for item in raw_cmd {
            let Some(s) = item.as_str() else {
                return tool_err("every element in `command` must be a string");
            };
            command.push(s.to_string());
        }
        if command.is_empty() {
            return tool_err("`command` cannot be empty");
        }

        let repo = args.get("repo").and_then(Value::as_str);
        let branch = args.get("branch").and_then(Value::as_str);
        let sn = args.get("sn").and_then(Value::as_str);
        let sync = args.get("sync").and_then(Value::as_bool);
        let auto_start = args.get("auto_start").and_then(Value::as_bool);
        let cwd = args.get("cwd").and_then(Value::as_str);

        let (work_dir, target_cfg) = match self.resolve_workdir_and_config(cwd, None) {
            Ok(pair) => pair,
            Err(msg) => return tool_err(msg),
        };

        let cli_args = build_ws_exec_args(&command, repo, branch, sn, sync, auto_start);
        self.execute_cnb_subprocess(&cli_args, &work_dir, &target_cfg)
            .await
    }

    async fn tool_ws_sync(&self, args: &Value) -> Value {
        let repo = args.get("repo").and_then(Value::as_str);
        let branch = args.get("branch").and_then(Value::as_str);
        let sn = args.get("sn").and_then(Value::as_str);
        let cwd = args.get("cwd").and_then(Value::as_str);

        let (work_dir, target_cfg) = match self.resolve_workdir_and_config(cwd, None) {
            Ok(pair) => pair,
            Err(msg) => return tool_err(msg),
        };

        let cli_args = build_ws_sync_args(repo, branch, sn);
        self.execute_cnb_subprocess(&cli_args, &work_dir, &target_cfg)
            .await
    }

    async fn execute_cnb_subprocess(
        &self,
        args: &[String],
        work_dir: &Path,
        target_cfg: &Config,
    ) -> Value {
        // Pre-refresh expiring token before spawning the child CLI.
        if self.isolated_token_file.is_none() {
            let _ = Auth::new(target_cfg.clone(), self.debug)
                .resolve_fresh()
                .await;
        }

        let exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => return tool_err(format!("could not locate current cnb executable: {e}")),
        };

        let mut full_args = Vec::with_capacity(args.len() + 2);
        let has_host_flag = args
            .iter()
            .any(|a| a == "--host" || a.starts_with("--host="));
        if !has_host_flag && !target_cfg.host.is_empty() {
            full_args.push("--host".to_string());
            full_args.push(target_cfg.host.clone());
        }
        full_args.extend(args.iter().cloned());

        let mut cmd = tokio::process::Command::new(&exe);
        cmd.args(&full_args)
            .current_dir(work_dir)
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let output = match cmd.output().await {
            Ok(o) => o,
            Err(e) => return tool_err(format!("failed to execute cnb subprocess: {e}")),
        };

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let combined = match (stdout.trim().is_empty(), stderr.trim().is_empty()) {
            (false, true) => stdout.trim_end().to_string(),
            (true, false) => stderr.trim_end().to_string(),
            (false, false) => format!("{}\n{}", stdout.trim_end(), stderr.trim_end()),
            (true, true) => "(no output)".to_string(),
        };

        let spill_dir = std::env::temp_dir().join("cnb-mcp");
        let (rendered, _) = truncate_large_output(&combined, MAX_INLINE_OUTPUT_BYTES, &spill_dir);

        if output.status.success() {
            tool_ok(rendered)
        } else {
            let code = output.status.code().unwrap_or(1);
            tool_err(format!("{rendered}\n\n[exit code {code}]"))
        }
    }
}

// ---------------------------------------------------------------------------
// Dual-framing transport (NDJSON + `Content-Length:` LSP headers)
// ---------------------------------------------------------------------------

/// Read one JSON-RPC message from `reader`, auto-detecting newline-delimited
/// JSON lines vs `Content-Length:` HTTP/LSP framing.
pub async fn read_framed_message<R: AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<Option<(Framing, String)>> {
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if is_header_line(trimmed) {
            let mut content_length = parse_content_length_header(trimmed)?;
            let mut hdr_line = String::new();
            loop {
                hdr_line.clear();
                let hn = reader.read_line(&mut hdr_line).await?;
                if hn == 0 {
                    return Err(Error::Decode {
                        what: "MCP stdio header".into(),
                        message: "unexpected EOF before header terminator".into(),
                    });
                }
                let htrim = hdr_line.trim();
                if htrim.is_empty() {
                    break;
                }
                if let Some(len) = parse_content_length_header(htrim)? {
                    content_length = Some(len);
                }
            }

            let len = content_length.ok_or_else(|| Error::Decode {
                what: "MCP stdio header".into(),
                message: "missing Content-Length header".into(),
            })?;
            if len > MAX_FRAME_BYTES {
                return Err(Error::Decode {
                    what: "MCP stdio frame".into(),
                    message: format!("Content-Length {len} exceeds {MAX_FRAME_BYTES} byte limit"),
                });
            }

            let mut buf = vec![0u8; len];
            reader.read_exact(&mut buf).await?;
            let body = String::from_utf8(buf).map_err(|e| Error::Decode {
                what: "MCP UTF-8 payload".into(),
                message: e.to_string(),
            })?;
            return Ok(Some((Framing::ContentLength, body)));
        }

        return Ok(Some((Framing::Ndjson, trimmed.to_string())));
    }
}

/// Write one JSON-RPC response using the framing detected for the client.
pub async fn write_framed_message<W: AsyncWrite + Unpin>(
    writer: &mut W,
    framing: Framing,
    payload: &Value,
) -> Result<()> {
    let serialized = serde_json::to_string(payload)?;
    match framing {
        Framing::Ndjson => {
            writer.write_all(serialized.as_bytes()).await?;
            writer.write_all(b"\n").await?;
        }
        Framing::ContentLength => {
            let header = format!("Content-Length: {}\r\n\r\n", serialized.len());
            writer.write_all(header.as_bytes()).await?;
            writer.write_all(serialized.as_bytes()).await?;
        }
    }
    writer.flush().await?;
    Ok(())
}

fn is_header_line(trimmed: &str) -> bool {
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return false;
    }
    let Some((name, _)) = trimmed.split_once(':') else {
        return false;
    };
    let name = name.trim();
    name.eq_ignore_ascii_case("content-length") || name.eq_ignore_ascii_case("content-type")
}

fn parse_content_length_header(line: &str) -> Result<Option<usize>> {
    let Some((name, val)) = line.split_once(':') else {
        return Ok(None);
    };
    if !name.trim().eq_ignore_ascii_case("content-length") {
        return Ok(None);
    }
    let len = val.trim().parse::<usize>().map_err(|e| Error::Decode {
        what: "Content-Length header".into(),
        message: format!("invalid length {:?}: {e}", val.trim()),
    })?;
    Ok(Some(len))
}

// ---------------------------------------------------------------------------
// Pure CLI arg builders, validators & output truncation
// ---------------------------------------------------------------------------

/// Reject recursive `mcp` invocation and interactive `auth login` inside `cnb_run`.
pub fn validate_cnb_run_args(args: &[String]) -> std::result::Result<(), String> {
    if args.is_empty() {
        return Err(
            "`args` cannot be empty; pass [\"--help\"] to inspect available subcommands".into(),
        );
    }

    let has_help = args.iter().any(|a| a == "--help" || a == "-h");
    let mut positionals = Vec::new();
    let mut idx = 0usize;
    while idx < args.len() {
        let tok = args[idx].as_str();
        if tok == "--" {
            break;
        }
        if matches!(tok, "-R" | "--repo" | "--host") {
            idx += 2;
            continue;
        }
        if tok.starts_with('-') {
            idx += 1;
            continue;
        }
        positionals.push(tok);
        idx += 1;
    }

    match positionals.as_slice() {
        ["mcp", ..] => {
            Err("cannot start a nested `cnb mcp` server from inside `cnb_run`".into())
        }
        ["login", ..] if !has_help => {
            Err("interactive login is blocked in `cnb_run`; call the `cnb_login` tool instead".into())
        }
        ["auth", "login", ..] if !has_help => {
            Err("interactive `cnb auth login` is blocked in `cnb_run`; call the `cnb_login` tool instead".into())
        }
        _ => Ok(()),
    }
}

pub fn build_ws_list_args(repo: Option<&str>, status: Option<&str>) -> Vec<String> {
    let mut out = vec!["ws".to_string(), "list".to_string(), "--json".to_string()];
    if let Some(r) = clean_opt(repo) {
        out.push("--repo".to_string());
        out.push(r);
    }
    if let Some(s) = clean_opt(status) {
        out.push("--status".to_string());
        out.push(s);
    }
    out
}

pub fn build_ws_exec_args(
    command: &[String],
    repo: Option<&str>,
    branch: Option<&str>,
    sn: Option<&str>,
    sync: Option<bool>,
    auto_start: Option<bool>,
) -> Vec<String> {
    let mut out = vec!["ws".to_string(), "exec".to_string()];
    if let Some(r) = clean_opt(repo) {
        out.push("--repo".to_string());
        out.push(r);
    }
    if let Some(b) = clean_opt(branch) {
        out.push("--branch".to_string());
        out.push(b);
    }
    if let Some(s) = clean_opt(sn) {
        out.push("--sn".to_string());
        out.push(s);
    }
    if sync == Some(true) {
        out.push("--sync".to_string());
    }
    if auto_start == Some(true) {
        out.push("--auto-start".to_string());
    }
    out.push("--".to_string());
    out.extend(command.iter().cloned());
    out
}

pub fn build_ws_sync_args(
    repo: Option<&str>,
    branch: Option<&str>,
    sn: Option<&str>,
) -> Vec<String> {
    let mut out = vec!["ws".to_string(), "sync".to_string()];
    if let Some(r) = clean_opt(repo) {
        out.push("--repo".to_string());
        out.push(r);
    }
    if let Some(b) = clean_opt(branch) {
        out.push("--branch".to_string());
        out.push(b);
    }
    if let Some(s) = clean_opt(sn) {
        out.push("--sn".to_string());
        out.push(s);
    }
    out
}

/// Truncate outputs larger than `max_bytes` on valid UTF-8 boundaries and save
/// the complete output to a private temporary file under `spill_dir`.
pub fn truncate_large_output(
    text: &str,
    max_bytes: usize,
    spill_dir: &Path,
) -> (String, Option<PathBuf>) {
    let total = text.len();
    if total <= max_bytes {
        return (text.to_string(), None);
    }

    let head_budget = TRUNCATE_HEAD_BYTES.min(max_bytes / 2).max(1);
    let tail_budget = TRUNCATE_TAIL_BYTES.min(max_bytes / 2).max(1);
    let head_end = floor_utf8_boundary(text, head_budget.min(total));
    let tail_start = ceil_utf8_boundary(text, total.saturating_sub(tail_budget).max(head_end));

    let seq = SPILL_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = format!(
        "cnb-mcp-{}-{}-{seq}.log",
        std::process::id(),
        config::now_secs()
    );
    let spill_path = spill_dir.join(file_name);
    let saved = write_spill_file(&spill_path, text)
        .ok()
        .map(|()| spill_path);

    let omitted = tail_start.saturating_sub(head_end);
    let notice = match &saved {
        Some(path) => format!(
            "\n\n... [{omitted} bytes omitted (total {total} bytes > {}KB limit). Full output saved to: {}] ...\n\n",
            max_bytes / 1024,
            path.display()
        ),
        None => format!(
            "\n\n... [{omitted} bytes omitted (total {total} bytes > {}KB limit)] ...\n\n",
            max_bytes / 1024
        ),
    };

    let truncated = format!("{}{notice}{}", &text[..head_end], &text[tail_start..]);
    (truncated, saved)
}

fn write_spill_file(path: &Path, body: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn floor_utf8_boundary(s: &str, mut index: usize) -> usize {
    index = index.min(s.len());
    while index > 0 && !s.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn ceil_utf8_boundary(s: &str, mut index: usize) -> usize {
    index = index.min(s.len());
    while index < s.len() && !s.is_char_boundary(index) {
        index += 1;
    }
    index
}

fn infer_cnb_host_from_git(cwd: &Path, fallback_host: &str) -> Option<String> {
    let root = crate::repo::find_repo_root(cwd)?;
    let remotes = crate::repo::git_remotes(&root).ok()?;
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
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let norm = config::normalize_host(host_port);
    (!norm.is_empty()).then_some(norm)
}

fn negotiate_protocol_version(requested: Option<&str>) -> &'static str {
    if let Some(req) = requested {
        for &known in SUPPORTED_PROTOCOL_VERSIONS {
            if req == known {
                return known;
            }
        }
    }
    DEFAULT_MCP_PROTOCOL_VERSION
}

fn normalize_or_default(host: &str) -> String {
    let n = config::normalize_host(host);
    if n.is_empty() {
        DEFAULT_HOST.to_string()
    } else {
        n
    }
}

fn clean_opt(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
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

fn tool_ok(text: impl Into<String>) -> Value {
    json!({
        "content": [
            {
                "type": "text",
                "text": text.into()
            }
        ],
        "isError": false
    })
}

fn tool_err(text: impl Into<String>) -> Value {
    json!({
        "content": [
            {
                "type": "text",
                "text": text.into()
            }
        ],
        "isError": true
    })
}

// ---------------------------------------------------------------------------
// MCP tool definitions (`tools/list`)
// ---------------------------------------------------------------------------

const SERVER_INSTRUCTIONS: &str = "\
CNB (cnb.cool) platform & cloud-native development workspace MCP server.
1. Call `cnb_status` first (passing `cwd` for your repository directory) to check authentication; if logged out, call `cnb_login` and share `verification_url` + `user_code` with the user.
2. Consult `cnb_guide` before authoring `.cnb.yml` pipelines, configuring `services: [vscode]` cloud workspaces, using 4-layer Docker image reuse, or invoking NPCs.
3. Run any CNB CLI operation (issues, PRs, repos, releases, pipelines, search, API) via `cnb_run` with structured `--json` / `--jq` output.
4. Offload heavy builds/tests to remote CNB cloud machines (up to 64 vCPU / GPU) using `cnb_ws_list`, `cnb_ws_sync`, and `cnb_ws_exec`.";

fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "cnb_status",
            "title": "Check CNB Auth Status",
            "description": "Check CNB login status for the target host (inferred from `cwd` git remote or `host`) and automatically refresh expiring OAuth2 tokens.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cwd": {
                        "type": "string",
                        "description": "Absolute path to the workspace directory used to infer CNB platform host."
                    },
                    "host": {
                        "type": "string",
                        "description": "Explicit CNB hostname (e.g. `cnb.cool`), overriding `cwd` inference."
                    }
                }
            },
            "annotations": {
                "readOnlyHint": true
            }
        }),
        json!({
            "name": "cnb_login",
            "title": "Login to CNB (OAuth2 Device Flow)",
            "description": "Start OAuth2 device authorization for CNB, spawn a background poller that persists credentials to `~/.cnb/token` upon browser approval, and immediately return `verification_url` and `user_code`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cwd": {
                        "type": "string",
                        "description": "Workspace directory path used to infer CNB host."
                    },
                    "host": {
                        "type": "string",
                        "description": "Explicit CNB hostname (default `cnb.cool`)."
                    }
                }
            }
        }),
        json!({
            "name": "cnb_logout",
            "title": "Logout of CNB",
            "description": "Revoke and remove stored local CNB credentials for the target host.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cwd": {
                        "type": "string",
                        "description": "Workspace directory path used to infer CNB host."
                    },
                    "host": {
                        "type": "string",
                        "description": "Explicit CNB hostname."
                    }
                }
            },
            "annotations": {
                "destructiveHint": true
            }
        }),
        json!({
            "name": "cnb_run",
            "title": "Run CNB CLI Command",
            "description": "Execute any `cnb` CLI command directly without a shell (e.g. `[\"pr\", \"list\", \"--json\"]`, `[\"issue\", \"create\", \"-t\", \"Title\", \"-b\", \"Body\"]`, `[\"run\", \"list\", \"--json\"]`). Blocks recursive `mcp` and interactive `auth login`. Outputs >100KB are cleanly truncated with the full log saved to a temp file.",
            "inputSchema": {
                "type": "object",
                "required": ["args"],
                "properties": {
                    "args": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Arguments after `cnb`, passed verbatim without shell escaping."
                    },
                    "cwd": {
                        "type": "string",
                        "description": "Working directory for git repository inference and relative file paths."
                    }
                }
            }
        }),
        json!({
            "name": "cnb_guide",
            "title": "CNB Platform & CLI Guide",
            "description": "Search or read embedded CNB platform documentation: `.cnb.yml` pipelines, `services: [vscode]` cloud workspaces, 4-layer Docker image reuse, workspace SSH & `.cnb.run` port preview, NPC automation, Knowledge Base RAG, and CLI cheatsheet.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Search keywords or question (e.g. `vscode port preview`, `docker image cache`, `npc work mode`)."
                    },
                    "topic": {
                        "type": "string",
                        "description": "Specific guide topic: `pipeline`, `workspace`, `image-reuse`, `npc`, `ai`, or `cli`."
                    }
                }
            },
            "annotations": {
                "readOnlyHint": true
            }
        }),
        json!({
            "name": "cnb_ws_list",
            "title": "List CNB Cloud Workspaces",
            "description": "List cloud-native development workspaces (`cnb ws list --json`), optionally filtered by repository or status (`running`, `closed`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Filter by repository in `OWNER/REPO` format."
                    },
                    "status": {
                        "type": "string",
                        "description": "Filter by workspace status: `running`, `closed`, or `all`."
                    },
                    "cwd": {
                        "type": "string",
                        "description": "Local working directory."
                    }
                }
            },
            "annotations": {
                "readOnlyHint": true
            }
        }),
        json!({
            "name": "cnb_ws_exec",
            "title": "Execute Command in CNB Cloud Workspace",
            "description": "Run a build, test, or shell command remotely inside a CNB cloud-native workspace (`/workspace`) over SSH via `cnb ws exec`, optionally syncing local edits or auto-starting the workspace first.",
            "inputSchema": {
                "type": "object",
                "required": ["command"],
                "properties": {
                    "command": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Command and arguments to execute inside `/workspace` (e.g. `[\"cargo\", \"test\"]`)."
                    },
                    "repo": {
                        "type": "string",
                        "description": "Target repository (`OWNER/REPO`)."
                    },
                    "branch": {
                        "type": "string",
                        "description": "Target workspace branch."
                    },
                    "sn": {
                        "type": "string",
                        "description": "Explicit workspace build SN."
                    },
                    "sync": {
                        "type": "boolean",
                        "description": "Sync local uncommitted working-tree changes to `/workspace` before executing."
                    },
                    "auto_start": {
                        "type": "boolean",
                        "description": "Automatically start a cloud workspace if none is currently running."
                    },
                    "cwd": {
                        "type": "string",
                        "description": "Local repository checkout directory."
                    }
                }
            }
        }),
        json!({
            "name": "cnb_ws_sync",
            "title": "Sync Local Tree to CNB Cloud Workspace",
            "description": "Incrementally synchronize local working-tree files (honouring `.gitignore`) to `/workspace` on a running CNB cloud machine via `cnb ws sync`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Target repository (`OWNER/REPO`)."
                    },
                    "branch": {
                        "type": "string",
                        "description": "Target workspace branch."
                    },
                    "sn": {
                        "type": "string",
                        "description": "Explicit workspace build SN."
                    },
                    "cwd": {
                        "type": "string",
                        "description": "Local git checkout directory to sync from."
                    }
                }
            }
        }),
    ]
}

// ---------------------------------------------------------------------------
// Embedded searchable CNB guide (`cnb_guide`)
// ---------------------------------------------------------------------------

struct GuideTopic {
    key: &'static str,
    aliases: &'static [&'static str],
    title: &'static str,
    summary: &'static str,
    body: &'static str,
}

const GUIDE_TOPICS: &[GuideTopic] = &[
    GuideTopic {
        key: "pipeline",
        aliases: &[
            "cnb-pipeline",
            ".cnb.yml",
            "cnb.yml",
            "ci",
            "build",
            "runner",
        ],
        title: "CNB `.cnb.yml` Pipelines & Compute Runners",
        summary: "Branch/event triggers, `runner.cpus` & GPU/ARM64 tags, `services: [docker, vscode]`, stages, and `api_trigger`.",
        body: r#"# CNB `.cnb.yml` Pipelines & Compute Runners

## Structure
`.cnb.yml` maps `<branch-glob>` -> `<event>` -> array of pipeline definitions:
```yaml
main:
  push:
    - runner:
        cpus: 16
        tags: cnb:arch:amd64
      docker:
        image: rust:1.85
        volumes:
          - /usr/local/cargo/registry:copy-on-write
      services:
        - docker
      stages:
        - name: test
          script: cargo test --all-targets
```

## Compute Tags & Dynamic Specs (`runner`)
- `cnb:arch:amd64` — x86_64 CPU runners (`cpus`: 1..64, memory = `cpus * 2 GiB`)
- `cnb:arch:arm64:v8` — ARM64 runners (`cpus`: 1..16)
- `cnb:arch:amd64:gpu` — GPU runner (default 16 vCPU / 96 GiB RAM / 24 GiB VRAM)
- `cnb:arch:amd64:gpu:l40` — NVIDIA L40 GPU runner (16 vCPU / 96 GiB RAM / 48 GiB VRAM)

## Built-in Services (`services`)
- `services: [vscode]` — turns a pipeline into an interactive Cloud-Native Dev Workspace (SSH + WebIDE + 15+ desktop IDEs)
- `services: [docker]` — injects a Docker-in-Docker daemon for `docker build` / `buildx` / `compose`

## Common Events
- `push`, `pull_request`, `pull_request.target`, `tag_push`
- `vscode` (under `$:`) — Cloud-Native Workspace launch template
- `api_trigger` / `api_trigger_*` — triggered on demand via `cnb run rerun -e api_trigger_...` or `POST /{repo}/-/build/start`
- `crontab: "0 2 * * *"` — scheduled cron pipelines"#,
    },
    GuideTopic {
        key: "workspace",
        aliases: &[
            "ws",
            "cs",
            "codespace",
            "dev",
            "vscode",
            "ssh",
            "ports",
            "preview",
        ],
        title: "Cloud-Native Workspaces (`services: [vscode]`, SSH & Port Preview)",
        summary: "Lifecycle (`up`/`stop`/`delete`), dynamic CPU/GPU launch, SSH host key fingerprint, remote `exec`/`sync`, and `.cnb.run` previews.",
        body: r#"# CNB Cloud-Native Workspaces (`cnb workspace` / `cnb ws`)

## Custom Workspace Pipeline (`$: vscode:`)
```yaml
$:
  vscode:
    - runner:
        cpus: 16
      docker:
        build:
          dockerfile: .ide/Dockerfile
          by:
            - Cargo.lock
      services:
        - vscode
        - docker
      stages:
        - name: init
          script: rustc --version
```
Note: Custom `.ide/Dockerfile` images MUST install `openssh-server` if you connect via SSH or desktop IDEs (`cnb ws ssh`, `cnb ws exec`, `cnb ws code`).

## Dynamic Zero-YAML Compute Scaling
Launch temporary high-CPU/ARM64/GPU workspaces without modifying `.cnb.yml`:
- `cnb ws up --cpus 32 --dind --wait`
- `cnb ws up --gpu-l40 --image docker.cnb.cool/org/repo/dev-env:cuda`
- `cnb ws exec --auto-start --sync -- cargo test`

## SSH & Official Host Key Fingerprint
- CNB workspace SSH gateway fingerprint: `SHA256:fnWZvpqd+VAIRJxaZdV1KVMFfDgcCjYrP2VSWQ68T/E`
- `cnb ws ssh` automatically manages `~/.cnb/known_hosts` so container rebuilds never fail with stale host key warnings.
- Generate OpenSSH config stanza: `cnb ws ssh --config`

## Port Forwarding & Public `.cnb.run` Business Preview
- Local SSH tunnel: `cnb ws ports forward 3000 8080:80`
- Public HTTPS preview URL: inside the workspace, `CNB_VSCODE_PROXY_URI` (`https://<id>-{{port}}.cnb.run`) exposes any listening dev port; query it directly with `cnb ws ports preview 3000`.

## Automatic Uncommitted File Backup
When a workspace stops/recycles, uncommitted changes in `/workspace` are backed up automatically (`file_count`, `commit_count`, `remote_stash_count`) and restored on next start. `cnb ws delete` refuses to delete un-restored backups unless `--force` is passed."#,
    },
    GuideTopic {
        key: "image-reuse",
        aliases: &[
            "image", "images", "docker", "cache", "profile", "profiles", "cow",
        ],
        title: "4-Layer Docker Image Reuse System",
        summary: "Auto-inherited `.ide/Dockerfile` content-hashed `docker.build`, CNB Docker registry `@repo` shorthand, cloud `image build`, and `profile` presets.",
        body: r#"# 4-Layer Docker Image Reuse for CNB Workspaces

1. **Layer 1 — Auto-Inheritance & Content-Addressed Build Cache**
   - When `cnb ws up --cpus 32` dynamically overrides compute, it automatically inherits your repo's `.cnb.yml` (`vscode.docker`), `.ide/Dockerfile`, `.devcontainer/devcontainer.json`, and dependency lockfiles (`Cargo.lock`, `pnpm-lock.yaml`, `package-lock.json`, `uv.lock`, `go.sum`).
   - CNB caches `docker.build` images by content hash of `dockerfile` + `by` / `versionBy` files, and overlays node cache volumes (`--cache-volume /root/.cargo:copy-on-write`).

2. **Layer 2 — Artifact Registry Discovery & Shorthand (`cnb ws image list`)**
   - Discover reusable team images via `cnb ws image list`.
   - Use shorthands `--image @repo:latest` (`docker.cnb.cool/<owner>/<repo>/dev-env:latest`) or `--image @org/pkg:tag` (`docker.cnb.cool/<org>/<pkg>:tag`). CNB injects registry pull credentials automatically with zero `docker login`.

3. **Layer 3 — Cloud Pre-Build & Solidification (`cnb ws image build`)**
   - Pre-build `.ide/Dockerfile` in the cloud and push to `docker.cnb.cool/<repo>/dev-env:<tag>`:
     `cnb ws image build --dockerfile .ide/Dockerfile --tag latest --wait`

4. **Layer 4 — Reusable Compute + Image Profiles (`cnb ws profile`)**
   - Save named presets in `~/.cnb/config.yml`:
     `cnb ws profile save rust-fast --image @cnb/dev:rust --cpus 32 --cache-volume /root/.cargo:cow --dind`
   - Reuse across any repository:
     `cnb ws up -P rust-fast` or `cnb ws exec -P rust-fast -- cargo bench`"#,
    },
    GuideTopic {
        key: "npc",
        aliases: &["agent", "codebuddy", "npc-start", "observability"],
        title: "CNB AI NPCs (`cnb npc` & `api@npc`)",
        summary: "Triggering `@CodeBuddy` or custom `@group/repo(role)` NPCs via API, `--work-mode` write permissions, `--watch`, and observability.",
        body: r#"# CNB AI NPC Automation (`cnb npc`)

## Triggering an NPC (`POST /{repo}/-/npc/start`)
Run built-in `@CodeBuddy` or custom repository NPCs (`@group/repo(role)`) without posting Issue/PR comments:
- Read-only analysis:
  `cnb npc run @CodeBuddy -p "Analyze recent CI failure and comment summary on Issue #12"`
- Write/Work Mode (`workMode: true` — allows pushing branches and opening PRs; requires `repo-npc-start:rw` scope and Developer+ role):
  `cnb npc run @CodeBuddy -p "Fix the panic in src/parser.rs and open a PR" --work-mode --watch`
- Override system prompt or ref:
  `cnb npc run @org/agents(reviewer) -p "Audit diff" -b feat/auth --system-prompt "Focus on security"`

## Observability & Discovery
- `cnb npc prs` — list PRs opened by NPCs (`GET /{repo}/-/npc-observability/prs`)
- `cnb npc commits` — list branch pushes by NPCs (`GET /{repo}/-/npc-observability/commits`)
- `cnb npc actions` — audit `@NPC` comment dispatch/ignore/error records
- `cnb npc search "rust security"` — semantic search across public & accessible NPCs (`GET /search/npc`)"#,
    },
    GuideTopic {
        key: "ai",
        aliases: &["kb", "rag", "knowledge-base", "chat", "audit"],
        title: "Repository Knowledge Base RAG & AI Usage Audit (`cnb ai`)",
        summary: "`cnb ai chat --kb` grounded completions, `cnb search kb`, and `cnb ai audit <SN>` token/credit breakdown.",
        body: r#"# CNB AI Chat, Knowledge Base RAG & Build Usage Audit (`cnb ai`)

## Grounded AI Chat (`cnb ai chat`)
- Direct completion (`POST /{repo}/-/ai/chat/completions`):
  `cnb ai chat "Summarize recommended error handling"`
- RAG mode with Repository Knowledge Base (`GET /{repo}/-/knowledge/base/query` prepended automatically):
  `cnb ai chat "How are workspace SSH host keys verified?" --kb --top-k 5`
- Standalone KB chunk search:
  `cnb search kb "docker cache volume" -R owner/repo --json`

## Pipeline AI Token & Credit Audit (`cnb ai audit`)
Inspect per-model prompt/cached/completion/thinking tokens and credit cost for any build `SN`:
- `cnb ai audit cnb-1qa-1i3f5ecau`
- `cnb ai audit cnb-1qa-1i3f5ecau --pipeline pipeline-0 --json`"#,
    },
    GuideTopic {
        key: "cli",
        aliases: &["cheatsheet", "commands", "jq", "template", "json", "help"],
        title: "CNB CLI Command Cheatsheet & Output Engine",
        summary: "Quick reference for `status`, `ws`, `pr`/`co`, `issue`, `label`, `repo`, `release`, `run`, `npc`, `ai`, `api`, `--json`, `--jq`, and `--template`.",
        body: r#"# CNB CLI Cheatsheet (`cnb`)

## Structured Output Flags (supported on all read/list/view commands)
- `--json` or `--json number,title,author.username` (use `-field` to exclude fields)
- `-q / --jq '<expr>'` — embedded pure-Rust jq filter (e.g. `--json -q '.[] | select(.state=="open") | .number'`)
- `-t / --template '<go-tpl>'` — Go template (`{{range .}}{{.number}}{{"\n"}}{{end}}`, `autocolor`, `color`, `timeago`, `pluck`, `join`, `tablerow`)
- `-L / --limit <N>` and `--paginate`

## Core Commands
- Dashboard & Auth:
  `cnb auth status`, `cnb auth login`, `cnb status`, `cnb status --json`
- Cloud-Native Workspaces (`workspace` | `ws` | `cs` | `dev`):
  `cnb ws list`, `cnb ws up [--cpus 32] [--gpu] [-P profile]`, `cnb ws ssh [--config]`, `cnb ws exec [--sync] -- <cmd>`, `cnb ws sync`, `cnb ws cp`, `cnb ws open`, `cnb ws code`, `cnb ws ports forward|preview`, `cnb ws image list|build`, `cnb ws profile list|save|show|delete`, `cnb ws stop`, `cnb ws delete`
- Merge Requests & Issues:
  `cnb pr list|view|create|merge|checkout|diff|checks|review|comment` (`cnb co <num>`)
  `cnb issue list|view|create|edit|close|reopen|comment|comments` (`cnb label list|create|delete`)
- Pipelines, Releases & Repos:
  `cnb run list|view|watch|logs|rerun|cancel`
  `cnb release list|view|create|upload|download`
  `cnb repo view|list|clone|fork|create|contents`
- AI, NPC, Search & Raw API:
  `cnb npc run|prs|commits|actions|search`
  `cnb ai chat|audit`
  `cnb search repos|npc|trending|kb`
  `cnb api /user -i --jq '.username'`"#,
    },
];

pub fn lookup_guide(topic: Option<&str>, query: Option<&str>) -> (String, bool) {
    if let Some(t) = clean_opt(topic) {
        let lower = t.to_ascii_lowercase();
        if let Some(found) = GUIDE_TOPICS.iter().find(|g| {
            g.key == lower || g.aliases.iter().any(|a| *a == lower) || g.key.contains(&lower)
        }) {
            return (found.body.to_string(), false);
        }
        return (
            format!("Unknown guide topic {t:?}.\n\n{}", render_guide_directory()),
            true,
        );
    }

    if let Some(q) = clean_opt(query) {
        let terms = tokenize_query(&q);
        let mut scored: Vec<(usize, &GuideTopic)> = GUIDE_TOPICS
            .iter()
            .filter_map(|g| {
                let score = score_topic(g, &q, &terms);
                (score > 0).then_some((score, g))
            })
            .collect();
        scored.sort_by_key(|a| std::cmp::Reverse(a.0));

        if scored.is_empty() {
            return (
                format!(
                    "No exact guide section matched {q:?}. Available topics:\n\n{}",
                    render_guide_directory()
                ),
                false,
            );
        }

        let mut sections = Vec::new();
        for (_, g) in scored.into_iter().take(2) {
            sections.push(format!("[topic: {}]\n{}", g.key, g.body));
        }
        return (sections.join("\n\n---\n\n"), false);
    }

    (render_guide_directory(), false)
}

fn render_guide_directory() -> String {
    let mut lines = vec![
        format!("CNB Platform & CLI Guide ({} topics):", GUIDE_TOPICS.len()),
        String::new(),
    ];
    for g in GUIDE_TOPICS {
        lines.push(format!("- `{}` — {}: {}", g.key, g.title, g.summary));
    }
    lines.push(String::new());
    lines.push(
        "Usage: call `cnb_guide` with `{\"topic\": \"workspace\"}` for a full topic, or `{\"query\": \"port preview\"}` to search."
            .to_string(),
    );
    lines.join("\n")
}

fn tokenize_query(query: &str) -> Vec<String> {
    query
        .to_lowercase()
        .split(|c: char| {
            c.is_whitespace() || matches!(c, ',' | ';' | '/' | ':' | '?' | '!' | '"' | '\'')
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn score_topic(topic: &GuideTopic, raw_query: &str, terms: &[String]) -> usize {
    let q_lower = raw_query.to_lowercase();
    let title_lower = topic.title.to_lowercase();
    let summary_lower = topic.summary.to_lowercase();
    let body_lower = topic.body.to_lowercase();

    let mut score = 0usize;
    if topic.key == q_lower || topic.aliases.iter().any(|a| *a == q_lower) {
        score += 50;
    }
    if body_lower.contains(&q_lower) {
        score += 15;
    }
    for term in terms {
        if topic.key.contains(term) || topic.aliases.iter().any(|a| a.contains(term)) {
            score += 12;
        }
        if title_lower.contains(term) {
            score += 8;
        }
        if summary_lower.contains(term) {
            score += 5;
        }
        score += body_lower.matches(term.as_str()).count().min(10) * 2;
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use tokio::io::BufReader;
    use tokio::net::TcpListener;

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
        use clap::CommandFactory;
        TestCli::command().debug_assert();

        let parsed =
            TestCli::try_parse_from(["cnb-mcp", "--host", "cnb.example.com", "--cwd", "/tmp"])
                .unwrap();
        assert_eq!(parsed.host.as_deref(), Some("cnb.example.com"));
        assert_eq!(parsed.mcp.cwd, Some(PathBuf::from("/tmp")));
    }

    #[test]
    fn validate_cnb_run_args_blocks_mcp_and_interactive_login() {
        assert!(validate_cnb_run_args(&[]).is_err());
        assert!(validate_cnb_run_args(&["mcp".into()]).is_err());
        assert!(
            validate_cnb_run_args(&["--host".into(), "cnb.cool".into(), "mcp".into()]).is_err()
        );
        assert!(validate_cnb_run_args(&["login".into()]).is_err());
        assert!(validate_cnb_run_args(&["auth".into(), "login".into()]).is_err());
        assert!(
            validate_cnb_run_args(&["-R".into(), "cnb/cli".into(), "auth".into(), "login".into()])
                .is_err()
        );

        // Help and non-interactive commands are allowed.
        assert!(validate_cnb_run_args(&["auth".into(), "login".into(), "--help".into()]).is_ok());
        assert!(validate_cnb_run_args(&["auth".into(), "status".into()]).is_ok());
        assert!(validate_cnb_run_args(&["pr".into(), "list".into(), "--json".into()]).is_ok());
    }

    #[test]
    fn truncate_large_output_respects_utf8_boundaries_and_saves_spill_file() {
        let dir = std::env::temp_dir().join(format!("cnb-mcp-trunc-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let small = "hello world";
        let (out, saved) = truncate_large_output(small, 1024, &dir);
        assert_eq!(out, small);
        assert!(saved.is_none());

        // Multi-byte UTF-8 ("云原生开发机" = 18 bytes) repeated past 100KB.
        let chunk = "云原生开发机-workspace-log-line\n";
        let big = chunk.repeat(4500);
        assert!(big.len() > MAX_INLINE_OUTPUT_BYTES);

        let (truncated, spill) = truncate_large_output(&big, MAX_INLINE_OUTPUT_BYTES, &dir);
        let spill_path = spill.expect("spill file created");
        assert!(spill_path.exists());
        assert!(truncated.contains(&spill_path.display().to_string()));
        assert!(truncated.len() < big.len());
        assert_eq!(std::fs::read_to_string(&spill_path).unwrap(), big);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ws_tool_arg_builders_produce_expected_cli_invocations() {
        assert_eq!(
            build_ws_list_args(Some("cnb/cli"), Some("running")),
            vec![
                "ws", "list", "--json", "--repo", "cnb/cli", "--status", "running"
            ]
        );
        assert_eq!(
            build_ws_exec_args(
                &["cargo".into(), "test".into()],
                Some("cnb/cli"),
                Some("main"),
                Some("cnb-sn-1"),
                Some(true),
                Some(true),
            ),
            vec![
                "ws",
                "exec",
                "--repo",
                "cnb/cli",
                "--branch",
                "main",
                "--sn",
                "cnb-sn-1",
                "--sync",
                "--auto-start",
                "--",
                "cargo",
                "test"
            ]
        );
        assert_eq!(
            build_ws_sync_args(Some("cnb/cli"), Some("dev"), Some("cnb-sn-2")),
            vec![
                "ws", "sync", "--repo", "cnb/cli", "--branch", "dev", "--sn", "cnb-sn-2"
            ]
        );
    }

    #[tokio::test]
    async fn ndjson_in_memory_dispatch_covers_lifecycle_and_guide() {
        let dir = std::env::temp_dir().join(format!("cnb-mcp-ndjson-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let token_file = dir.join("token");

        let server = McpServer::new(Config::default(), dir.clone(), true, false)
            .with_isolated_token_file(token_file);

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

        let reader = BufReader::new(std::io::Cursor::new(input.into_bytes()));
        let mut output = Vec::new();
        server.serve(reader, &mut output).await.unwrap();

        let text = String::from_utf8(output).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .collect();

        // 5 requests + 1 notification -> exactly 5 responses!
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[0]["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(lines[0]["result"]["serverInfo"]["name"], "cnb");

        assert_eq!(lines[1]["id"], 2);
        assert_eq!(lines[1]["result"], json!({}));

        assert_eq!(lines[2]["id"], 3);
        let tools = lines[2]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 8);
        let names: Vec<&str> = tools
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
        let guide_text = lines[3]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(guide_text.contains("4-Layer Docker Image Reuse"));

        assert_eq!(lines[4]["id"], 5);
        let status_text = lines[4]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(status_text.contains("Not logged in"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn content_length_lsp_framing_handles_multibyte_utf8_roundtrip() {
        let dir = std::env::temp_dir().join(format!("cnb-mcp-lsp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let server = McpServer::new(Config::default(), dir.clone(), true, false)
            .with_isolated_token_file(dir.join("token"));

        let req_body = r#"{"jsonrpc":"2.0","id":"req-utf8","method":"tools/call","params":{"name":"cnb_guide","arguments":{"topic":"npc","query":"工作模式"}}}"#;
        let framed_in = format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\nContent-Length: {}\r\n\r\n{}",
            req_body.len(),
            req_body
        );

        let reader = BufReader::new(std::io::Cursor::new(framed_in.into_bytes()));
        let mut out_buf = Vec::new();
        server.serve(reader, &mut out_buf).await.unwrap();

        let mut out_reader = BufReader::new(std::io::Cursor::new(out_buf));
        let (framing, resp_raw) = read_framed_message(&mut out_reader)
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

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn login_spawns_background_poller_persists_token_and_logout_clears_it() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let host = format!("127.0.0.1:{}", addr.port());

        // Mock OAuth2 device server:
        // 1) POST /oauth2/device/auth -> returns device_code + user_code
        // 2) POST /oauth2/token (1st poll) -> HTTP 400 authorization_pending
        // 3) POST /oauth2/token (2nd poll) -> HTTP 200 access_token
        // 4) GET  /user -> HTTP 200 username "mcp-tester"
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
                        serde_json::json!({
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

        let dir = std::env::temp_dir().join(format!("cnb-mcp-oauth-{}", addr.port()));
        std::fs::create_dir_all(&dir).unwrap();
        let token_file = dir.join("token");
        let cfg = Config {
            host: host.clone(),
            ..Config::default()
        };
        let server = McpServer::new(cfg, dir.clone(), true, false)
            .with_isolated_token_file(token_file.clone());

        // 1. Trigger cnb_login -> returns immediately with verification_url & user_code.
        let login_resp = server
            .handle_raw_json(
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"cnb_login","arguments":{}}}"#,
            )
            .await
            .unwrap();
        let login_text = login_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(login_text.contains("CODE-9999"), "got: {login_text}");
        assert!(login_text.contains("/verify?code=CODE-9999"));

        // 2. Wait for background poller to complete 2 polls (~2s).
        for _ in 0..30 {
            if token_file.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        assert!(token_file.exists(), "background poller should save token");

        // 3. Verify cnb_status sees the saved token and queries /user.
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

        // 4. Verify cnb_logout removes the stored credential.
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
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn jsonrpc_errors_follow_spec_codes() {
        let dir = std::env::temp_dir();
        let server = McpServer::new(Config::default(), dir, true, false);

        let parse_err = server.handle_raw_json("{bad json").await.unwrap();
        assert_eq!(parse_err["error"]["code"], -32700);

        let invalid_req = server
            .handle_raw_json(r#"{"jsonrpc":"2.0","id":1}"#)
            .await
            .unwrap();
        assert_eq!(invalid_req["error"]["code"], -32600);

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
