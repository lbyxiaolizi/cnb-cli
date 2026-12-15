//! End-to-end integration tests for the `cnb` CLI binary.
//!
//! Spins up an in-process mock CNB OpenAPI + OAuth2 HTTP server using only
//! `tokio::net::TcpListener` (zero extra test dependencies) and exercises
//! `env!("CARGO_BIN_EXE_cnb")` with isolated `CNB_CONFIG_DIR` and
//! `CNB_API_ENDPOINT` environments.

use std::collections::HashMap;
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

const BIN: &str = env!("CARGO_BIN_EXE_cnb");

static NEXT_ENV_ID: AtomicUsize = AtomicUsize::new(1);

// ---------------------------------------------------------------------------
// Recorded HTTP requests & in-process mock CNB server
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct RecordedRequest {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: String,
}

impl RecordedRequest {
    fn json_body(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| {
            panic!(
                "expected JSON request body on {} {}, got error {e}: {}",
                self.method, self.path, self.body
            )
        })
    }
}

struct MockResponse {
    status: u16,
    reason: &'static str,
    content_type: &'static str,
    extra_headers: Vec<(String, String)>,
    body: String,
}

impl MockResponse {
    fn json(status: u16, payload: &Value) -> Self {
        Self {
            status,
            reason: status_reason(status),
            content_type: "application/json",
            extra_headers: vec![("X-Cnb-Request-Id".to_string(), "req-e2e-001".to_string())],
            body: serde_json::to_string(payload).expect("serialize mock JSON"),
        }
    }

    fn sse(body: String) -> Self {
        Self {
            status: 200,
            reason: "OK",
            content_type: "text/event-stream",
            extra_headers: vec![("X-Cnb-Request-Id".to_string(), "req-e2e-sse".to_string())],
            body,
        }
    }
}

fn status_reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        _ => "Server Error",
    }
}

struct MockCnbServer {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for MockCnbServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl MockCnbServer {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock TcpListener");
        let addr = listener.local_addr().expect("local_addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let req_store = Arc::clone(&requests);

        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let store = Arc::clone(&req_store);
                tokio::spawn(async move {
                    let _ = handle_connection(stream, store, addr).await;
                });
            }
        });

        Self {
            addr,
            requests,
            task,
        }
    }

    fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    async fn requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().await.clone()
    }

    async fn clear_requests(&self) {
        self.requests.lock().await.clear();
    }

    async fn last_request(&self, method: &str, path: &str) -> Option<RecordedRequest> {
        self.requests
            .lock()
            .await
            .iter()
            .rev()
            .find(|r| r.method.eq_ignore_ascii_case(method) && r.path == path)
            .cloned()
    }
}

async fn handle_connection(
    stream: TcpStream,
    store: Arc<Mutex<Vec<RecordedRequest>>>,
    server_addr: SocketAddr,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    let n = reader.read_line(&mut request_line).await?;
    if n == 0 {
        return Ok(());
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_uppercase();
    let raw_target = parts.next().unwrap_or("/");

    let (path, query) = split_path_and_query(raw_target);

    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).await?;
        if read == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let body_bytes = if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        read_chunked_body(&mut reader).await?
    } else {
        let content_len = headers
            .get("content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        let mut buf = vec![0u8; content_len];
        if content_len > 0 {
            reader.read_exact(&mut buf).await?;
        }
        buf
    };

    let body = String::from_utf8_lossy(&body_bytes).into_owned();
    let recorded = RecordedRequest {
        method,
        path,
        query,
        headers,
        body,
    };
    store.lock().await.push(recorded.clone());

    let resp = route_request(&recorded, server_addr);
    let mut stream = reader.into_inner();
    let body_raw = resp.body.as_bytes();

    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        resp.status,
        resp.reason,
        resp.content_type,
        body_raw.len()
    );
    for (hk, hv) in &resp.extra_headers {
        head.push_str(&format!("{hk}: {hv}\r\n"));
    }
    head.push_str("\r\n");

    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body_raw).await?;
    stream.flush().await?;
    Ok(())
}

async fn read_chunked_body(reader: &mut BufReader<TcpStream>) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let mut size_line = String::new();
        if reader.read_line(&mut size_line).await? == 0 {
            break;
        }
        let hex = size_line.trim().split(';').next().unwrap_or("0").trim();
        let chunk_size = usize::from_str_radix(hex, 16).unwrap_or(0);
        if chunk_size == 0 {
            let mut trailer = String::new();
            let _ = reader.read_line(&mut trailer).await?;
            break;
        }
        let mut chunk = vec![0u8; chunk_size];
        reader.read_exact(&mut chunk).await?;
        out.extend_from_slice(&chunk);
        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf).await?;
    }
    Ok(out)
}

fn split_path_and_query(target: &str) -> (String, HashMap<String, String>) {
    let (raw_path, raw_query) = match target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (target, None),
    };
    let mut map = HashMap::new();
    if let Some(q) = raw_query {
        for (k, v) in url::form_urlencoded::parse(q.as_bytes()) {
            map.insert(k.into_owned(), v.into_owned());
        }
    }
    (raw_path.to_string(), map)
}

fn is_later_page(req: &RecordedRequest) -> bool {
    req.query
        .get("page")
        .and_then(|p| p.parse::<usize>().ok())
        .is_some_and(|p| p > 1)
}

fn route_request(req: &RecordedRequest, server_addr: SocketAddr) -> MockResponse {
    let method = req.method.as_str();
    let path = req.path.as_str();

    if method == "GET" && is_later_page(req) {
        if path == "/workspace/list" {
            return MockResponse::json(
                200,
                &json!({
                    "total": 2,
                    "hasMore": false,
                    "pageInfo": { "page": 2, "page_size": 20 },
                    "list": []
                }),
            );
        }
        return MockResponse::json(200, &json!([]));
    }

    match (method, path) {
        // OAuth2 endpoints
        ("POST", "/oauth2/device/auth") => {
            let base = format!("http://{server_addr}");
            MockResponse::json(
                200,
                &json!({
                    "device_code": "dev_code_e2e",
                    "user_code": "E2E4-9999",
                    "verification_uri": format!("{base}/oauth2/device/verify"),
                    "verification_uri_complete": format!("{base}/oauth2/device/verify?user_code=E2E4-9999"),
                    "expires_in": 600,
                    "interval": 1
                }),
            )
        }
        ("POST", "/oauth2/token") => MockResponse::json(
            200,
            &json!({
                "access_token": "tok_refreshed_e2e",
                "refresh_token": "ref_rotated_e2e",
                "token_type": "bearer",
                "expires_in": 7200,
                "scope": "account-engage:rw repo-cnb-trigger:rw repo-cnb-detail:r"
            }),
        ),
        ("POST", "/oauth2/revoke") => MockResponse::json(200, &json!({})),

        // User & token introspection
        ("GET", "/user") => MockResponse::json(
            200,
            &json!({
                "id": "u-1001",
                "username": "octocat",
                "nickname": "Octo Cat",
                "email": "octocat@cnb.cool",
                "is_npc": false,
                "freeze": false
            }),
        ),
        ("GET", "/user/token/introspect") => MockResponse::json(
            200,
            &json!({
                "token_type": "oauth2",
                "username": "octocat",
                "scopes": [
                    "account-engage:rw",
                    "repo-cnb-trigger:rw",
                    "repo-cnb-detail:r",
                    "repo-npc-start:rw"
                ],
                "expired_at": "2099-01-01T00:00:00Z"
            }),
        ),

        // Cross-repo user issues (`cnb status`)
        ("GET", "/user/issues") => MockResponse::json(
            200,
            &json!([
                {
                    "number": "101",
                    "title": "Optimize workspace cold start",
                    "state": "open",
                    "priority": "P1",
                    "comment_count": 3,
                    "created_at": "2026-12-10T08:00:00Z",
                    "updated_at": "2026-12-12T09:00:00Z",
                    "author": { "username": "octocat", "nickname": "Octo Cat" },
                    "repo": {
                        "name": "rocket",
                        "path": "acme/rocket",
                        "web_url": "https://cnb.cool/acme/rocket"
                    }
                }
            ]),
        ),

        // Repo issues & empty issue comments
        ("GET", "/acme/rocket/-/issues") => MockResponse::json(
            200,
            &json!([
                {
                    "number": "1",
                    "title": "First rocket issue",
                    "state": "open",
                    "priority": "P0",
                    "author": { "username": "alice" },
                    "labels": [{ "name": "bug", "color": "#ff0000" }],
                    "created_at": "2026-12-01T00:00:00Z",
                    "updated_at": "2026-12-02T00:00:00Z"
                },
                {
                    "number": "2",
                    "title": "Second rocket issue",
                    "state": "open",
                    "priority": "P2",
                    "author": { "username": "bob" },
                    "labels": [],
                    "created_at": "2026-12-03T00:00:00Z",
                    "updated_at": "2026-12-04T00:00:00Z"
                }
            ]),
        ),
        ("GET", "/acme/rocket/-/issues/42/comments") => MockResponse::json(200, &json!([])),

        // Workspaces list, start, stop, delete
        ("GET", "/workspace/list") => {
            let all_items = vec![
                json!({
                    "sn": "cnb-ws-run-01",
                    "pipeline_id": "pipe-run-01",
                    "slug": "acme/rocket",
                    "branch": "main",
                    "status": "running",
                    "ssh": true,
                    "workspace": "/workspace",
                    "repo_url": "https://cnb.cool/acme/rocket",
                    "create_time": "2026-12-12T10:00:00.000Z",
                    "duration": 120000,
                    "file_count": 0,
                    "commit_count": 0,
                    "remote_stash_count": 0,
                    "restore_id": ""
                }),
                json!({
                    "sn": "cnb-ws-bak-02",
                    "pipeline_id": "pipe-bak-02",
                    "slug": "acme/rocket",
                    "branch": "feat/unrestored",
                    "status": "closed",
                    "ssh": true,
                    "workspace": "/workspace",
                    "repo_url": "https://cnb.cool/acme/rocket",
                    "create_time": "2026-12-11T10:00:00.000Z",
                    "duration": 360000,
                    "file_count": 4,
                    "file_list": "src/lib.rs,Cargo.toml",
                    "commit_count": 1,
                    "remote_stash_count": 0,
                    "restore_id": ""
                }),
            ];

            let filtered: Vec<Value> = all_items
                .into_iter()
                .filter(|item| {
                    if let Some(st) = req.query.get("status").filter(|s| !s.is_empty())
                        && item["status"].as_str() != Some(st.as_str())
                    {
                        return false;
                    }
                    if let Some(br) = req.query.get("branch").filter(|s| !s.is_empty())
                        && item["branch"].as_str() != Some(br.as_str())
                    {
                        return false;
                    }
                    if let Some(sl) = req.query.get("slug").filter(|s| !s.is_empty())
                        && item["slug"].as_str() != Some(sl.as_str())
                    {
                        return false;
                    }
                    true
                })
                .collect();

            MockResponse::json(
                200,
                &json!({
                    "total": filtered.len(),
                    "hasMore": false,
                    "pageInfo": { "page": 1, "page_size": 20 },
                    "list": filtered
                }),
            )
        }
        ("POST", "/acme/rocket/-/workspace/start") => MockResponse::json(
            200,
            &json!({
                "sn": "cnb-ws-std-100",
                "url": "https://cnb.cool/acme/rocket/-/workspaces/cnb-ws-std-100",
                "buildLogUrl": "https://cnb.cool/acme/rocket/-/build/logs/cnb-ws-std-100",
                "message": "Workspace starting"
            }),
        ),
        ("POST", "/workspace/stop") => MockResponse::json(
            200,
            &json!({
                "sn": "cnb-ws-run-01",
                "buildLogUrl": "https://cnb.cool/acme/rocket/-/build/logs/cnb-ws-run-01",
                "message": "Workspace stopped"
            }),
        ),
        ("POST", "/workspace/delete") => MockResponse::json(
            200,
            &json!({
                "code": 0,
                "message": "Workspace deleted"
            }),
        ),

        // Custom compute workspace build & cloud image pre-build
        ("POST", "/acme/rocket/-/build/start") => MockResponse::json(
            200,
            &json!({
                "sn": "cnb-bld-custom-200",
                "buildLogUrl": "https://cnb.cool/acme/rocket/-/build/logs/cnb-bld-custom-200",
                "message": "Build triggered",
                "success": true
            }),
        ),

        // NPC trigger
        ("POST", "/acme/rocket/-/npc/start") => MockResponse::json(
            200,
            &json!({
                "sn": "cnb-npc-301",
                "buildLogUrl": "https://cnb.cool/acme/rocket/-/build/logs/cnb-npc-301",
                "message": "NPC pipeline started",
                "success": true
            }),
        ),

        // Knowledge base RAG query (both GET and POST supported in CNB Swagger)
        ("GET" | "POST", "/acme/rocket/-/knowledge/base/query") => MockResponse::json(
            200,
            &json!([
                {
                    "chunk": "Rocket architecture uses an event-driven command bus on tokio.",
                    "score": 0.96,
                    "metadata": { "path": "docs/architecture.md" }
                }
            ]),
        ),

        // AI chat completions (supports both stream=true SSE and standard JSON)
        ("POST", "/acme/rocket/-/ai/chat/completions") => {
            let parsed: Value = serde_json::from_str(&req.body).unwrap_or_default();
            if parsed.get("stream").and_then(Value::as_bool) == Some(true) {
                let chunk = json!({
                    "id": "chatcmpl-e2e-stream",
                    "object": "chat.completion.chunk",
                    "created": 1765580000,
                    "model": "deepseek-chat",
                    "choices": [
                        {
                            "index": 0,
                            "delta": {
                                "role": "assistant",
                                "content": "Rocket uses an event-driven command bus on tokio."
                            },
                            "finish_reason": "stop"
                        }
                    ]
                });
                MockResponse::sse(format!("data: {chunk}\n\ndata: [DONE]\n\n"))
            } else {
                MockResponse::json(
                    200,
                    &json!({
                        "id": "chatcmpl-e2e-json",
                        "object": "chat.completion",
                        "created": 1765580000,
                        "model": "deepseek-chat",
                        "choices": [
                            {
                                "index": 0,
                                "finish_reason": "stop",
                                "message": {
                                    "role": "assistant",
                                    "content": "Rocket uses an event-driven command bus on tokio."
                                }
                            }
                        ]
                    }),
                )
            }
        }

        _ => route_dynamic_path(method, path),
    }
}

fn route_dynamic_path(method: &str, path: &str) -> MockResponse {
    // Repository labels (`cnb label list`)
    if method == "GET" && path == "/acme/rocket/-/labels" {
        return MockResponse::json(
            200,
            &json!([
                {
                    "name": "bug",
                    "color": "#ff0000",
                    "description": "Something is broken"
                }
            ]),
        );
    }

    // NPC search & observability (`cnb npc search`, `cnb npc prs`)
    if method == "GET" && path == "/search/npc" {
        return MockResponse::json(
            200,
            &json!([
                {
                    "name": "CodeBuddy",
                    "slug": "cnb/codebuddy",
                    "slogan": "Cloud-native AI coding partner",
                    "built_count": 120,
                    "pull_request_created_count": 35,
                    "pull_request_merged_count": 30
                }
            ]),
        );
    }

    if method == "GET" && path == "/acme/rocket/-/npc-observability/prs" {
        return MockResponse::json(
            200,
            &json!({
                "total": 1,
                "page": 1,
                "page_size": 20,
                "items": [
                    {
                        "iid": 7,
                        "npc_name": "CodeBuddy",
                        "npc_slug": "cnb/codebuddy",
                        "slug": "acme/rocket",
                        "sn": "cnb-npc-301",
                        "state": "open",
                        "create_time": "2026-12-12T10:00:00Z"
                    }
                ]
            }),
        );
    }

    // Build AI usage audit (`cnb ai audit <SN>`)
    if method == "GET" && path.starts_with("/acme/rocket/-/build/logs/ai-audit/") {
        return MockResponse::json(
            200,
            &json!({
                "code": 0,
                "request_log_page_size": 20,
                "request_log_pages": 1,
                "content": {
                    "total": {
                        "request_count": 4,
                        "prompt_tokens": 1200,
                        "completion_tokens": 350,
                        "total_tokens": 1550,
                        "milli_credit": 25
                    },
                    "models": {
                        "deepseek-chat": {
                            "request_count": 4,
                            "prompt_tokens": 1200,
                            "completion_tokens": 350,
                            "total_tokens": 1550,
                            "milli_credit": 25
                        }
                    }
                }
            }),
        );
    }
    // Workspace connection details: GET /{repo}/-/workspace/detail/{sn}
    if method == "GET" && path.starts_with("/acme/rocket/-/workspace/detail/") {
        let sn = path
            .trim_start_matches("/acme/rocket/-/workspace/detail/")
            .trim_matches('/');
        return MockResponse::json(
            200,
            &json!({
                "ssh": "ssh -p 22022 cnb-user@dev-node.cnb.space",
                "remoteSsh": "cnb-user@dev-node.cnb.space:22022",
                "webide": format!("https://{sn}.cnb.space/?folder=/workspace"),
                "jumpUrl": format!("https://cnb.cool/acme/rocket/-/workspace/{sn}"),
                "vscode": "vscode://vscode-remote/ssh-remote+cnb-user@dev-node.cnb.space:22022/workspace",
                "vscode-insiders": "vscode-insiders://vscode-remote/ssh-remote+cnb-user@dev-node.cnb.space:22022/workspace",
                "cursor": "cursor://vscode-remote/ssh-remote+cnb-user@dev-node.cnb.space:22022/workspace",
                "windsurf": "windsurf://vscode-remote/ssh-remote+cnb-user@dev-node.cnb.space:22022/workspace",
                "windsurf-next": "windsurf-next://vscode-remote/ssh-remote+cnb-user@dev-node.cnb.space:22022/workspace",
                "zed": "zed://ssh/cnb-user@dev-node.cnb.space:22022/workspace",
                "antigravity": "antigravity://vscode-remote/ssh-remote+cnb-user@dev-node.cnb.space:22022/workspace",
                "codebuddy": "codebuddy://vscode-remote/ssh-remote+cnb-user@dev-node.cnb.space:22022/workspace",
                "codebuddycn": "codebuddycn://vscode-remote/ssh-remote+cnb-user@dev-node.cnb.space:22022/workspace",
                "codebuddyweb": "https://codebuddy.cnb.space/acme/rocket",
                "trae": "trae://vscode-remote/ssh-remote+cnb-user@dev-node.cnb.space:22022/workspace",
                "trae-cn": "trae-cn://vscode-remote/ssh-remote+cnb-user@dev-node.cnb.space:22022/workspace",
                "qoder": "qoder://vscode-remote/ssh-remote+cnb-user@dev-node.cnb.space:22022/workspace",
                "jetbrains": {
                    "rustrover": "jetbrains-gateway://connect#host=dev-node.cnb.space&port=22022&user=cnb-user&type=ssh"
                }
            }),
        );
    }

    // Build status polling: GET /{repo}/-/build/status/{sn}
    if method == "GET" && path.starts_with("/acme/rocket/-/build/status/") {
        return MockResponse::json(
            200,
            &json!({
                "status": "success",
                "pipelinesStatus": {
                    "pipeline-0": {
                        "status": "success",
                        "stages": [
                            { "id": "stage-0", "name": "prepare", "status": "success", "duration": 1200 },
                            { "id": "stage-1", "name": "vscode:go", "status": "success", "duration": 400 }
                        ]
                    }
                }
            }),
        );
    }

    // Docker package registry discovery (`cnb ws image list`)
    if method == "GET" && path.ends_with("/-/packages") {
        return MockResponse::json(
            200,
            &json!([
                {
                    "name": "rocket/dev-env",
                    "package": "acme/rocket/dev-env",
                    "package_type": "docker",
                    "description": "Prebuilt Rust + Node cloud dev image",
                    "count": 2,
                    "pull_count": 42,
                    "recent_pull_count": 12,
                    "last_artifact_name": "latest"
                }
            ]),
        );
    }

    if method == "GET" && path.contains("/-/packages/docker/") && path.ends_with("/tags") {
        return MockResponse::json(
            200,
            &json!({
                "package": "acme/rocket/dev-env",
                "docker": [
                    {
                        "name": "latest",
                        "address": "docker.cnb.cool/acme/rocket/dev-env:latest",
                        "pull_count": 30,
                        "recent_pull_count": 10
                    },
                    {
                        "name": "rust-1.85",
                        "address": "docker.cnb.cool/acme/rocket/dev-env:rust-1.85",
                        "pull_count": 12,
                        "recent_pull_count": 2
                    }
                ]
            }),
        );
    }

    MockResponse::json(
        404,
        &json!({
            "errcode": 404,
            "errmsg": format!("unmocked route: {method} {path}")
        }),
    )
}

// ---------------------------------------------------------------------------
// Isolated per-test filesystem + command runner
// ---------------------------------------------------------------------------

struct TestEnv {
    root: PathBuf,
    config_dir: PathBuf,
    work_dir: PathBuf,
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl TestEnv {
    fn new() -> Self {
        let id = NEXT_ENV_ID.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("cnb_cli_e2e_{}_{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let config_dir = root.join("cnb_config");
        let work_dir = root.join("rocket_repo");
        std::fs::create_dir_all(&config_dir).expect("create config_dir");
        std::fs::create_dir_all(work_dir.join(".git")).expect("create .git");
        std::fs::create_dir_all(work_dir.join(".ide")).expect("create .ide");

        // Local git fixture pointing at cnb.cool/acme/rocket on branch main.
        std::fs::write(work_dir.join(".git/HEAD"), "ref: refs/heads/main\n").expect("write HEAD");
        std::fs::write(
            work_dir.join(".git/config"),
            "[core]\n\trepositoryformatversion = 0\n[remote \"origin\"]\n\turl = https://cnb.cool/acme/rocket.git\n",
        )
        .expect("write .git/config");

        // Repository Dockerfile + lockfile for 4-layer image reuse inheritance.
        std::fs::write(
            work_dir.join(".ide/Dockerfile"),
            "FROM rust:1.85\nRUN apt-get update && apt-get install -y openssh-server\n",
        )
        .expect("write .ide/Dockerfile");
        std::fs::write(
            work_dir.join("Cargo.lock"),
            "# This file is automatically @generated by Cargo.\nversion = 4\n",
        )
        .expect("write Cargo.lock");

        Self {
            root,
            config_dir,
            work_dir,
        }
    }

    fn token_file(&self) -> PathBuf {
        self.config_dir.join("token")
    }

    fn seed_multihost_tokens(&self) {
        let payload = json!({
            "auths": {
                "cnb.cool": {
                    "access_token": "tok_cnb_primary",
                    "refresh_token": "ref_cnb_primary",
                    "expires_at": 4_102_444_800_i64,
                    "token_type": "bearer",
                    "scope": "account-engage:rw repo-cnb-trigger:rw repo-cnb-detail:r",
                    "platform_url": "https://cnb.cool",
                    "client_id": "cnb_cli"
                },
                "corp.cnb.internal:8443": {
                    "access_token": "tok_corp_secondary",
                    "platform_url": "https://corp.cnb.internal:8443",
                    "client_id": "cnb_cli"
                }
            }
        });
        std::fs::write(
            self.token_file(),
            serde_json::to_string_pretty(&payload).expect("serialize token json"),
        )
        .expect("write token file");
    }

    fn cmd(&self, api_endpoint: &str) -> Command {
        let mut cmd = Command::new(BIN);
        cmd.current_dir(&self.work_dir)
            .env("CNB_CONFIG_DIR", &self.config_dir)
            .env("CNB_API_ENDPOINT", api_endpoint)
            .env("NO_COLOR", "1")
            .env_remove("CNB_TOKEN")
            .env_remove("CNB_TOKEN_FOR_CODEBUDDY")
            .env_remove("CNB_HOST")
            .env_remove("CNB_REPO_SLUG")
            .env_remove("HTTP_PROXY")
            .env_remove("http_proxy")
            .env_remove("HTTPS_PROXY")
            .env_remove("https_proxy")
            .env_remove("ALL_PROXY")
            .env_remove("all_proxy")
            .env("NO_PROXY", "127.0.0.1,localhost");
        cmd
    }

    fn run_raw(&self, api_endpoint: &str, args: &[&str]) -> CmdResult {
        let out = self
            .cmd(api_endpoint)
            .args(args)
            .output()
            .unwrap_or_else(|e| panic!("failed to execute cnb {args:?}: {e}"));
        CmdResult::from_output(args, out)
    }

    fn run_ok(&self, api_endpoint: &str, args: &[&str]) -> CmdResult {
        let res = self.run_raw(api_endpoint, args);
        assert!(
            res.success(),
            "expected `cnb {}` to succeed, got exit {:?}\n--- stdout ---\n{}\n--- stderr ---\n{}",
            args.join(" "),
            res.code,
            res.stdout,
            res.stderr
        );
        res
    }

    fn run_with_stdin(
        &self,
        api_endpoint: &str,
        args: &[&str],
        stdin_text: &str,
        extra_env: &[(&str, &str)],
    ) -> CmdResult {
        let mut command = self.cmd(api_endpoint);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in extra_env {
            command.env(k, v);
        }
        let mut child = command
            .spawn()
            .unwrap_or_else(|e| panic!("spawn cnb {args:?}: {e}"));
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(stdin_text.as_bytes())
                .expect("write child stdin");
        }
        let out = child.wait_with_output().expect("wait child output");
        CmdResult::from_output(args, out)
    }
}

struct CmdResult {
    args: Vec<String>,
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl CmdResult {
    fn from_output(args: &[&str], out: Output) -> Self {
        Self {
            args: args.iter().map(|s| (*s).to_string()).collect(),
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    fn success(&self) -> bool {
        self.code == Some(0)
    }

    fn combined(&self) -> String {
        format!("{}\n{}", self.stdout, self.stderr)
    }

    fn stdout_json(&self) -> Value {
        serde_json::from_str(&self.stdout).unwrap_or_else(|e| {
            panic!(
                "expected valid JSON stdout from `cnb {}`, got {e}:\n--- stdout ---\n{}\n--- stderr ---\n{}",
                self.args.join(" "),
                self.stdout,
                self.stderr
            )
        })
    }
}

// ---------------------------------------------------------------------------
// 1. Full CLI tree sanity & shell completions
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_cli_help_tree_and_zsh_completion() {
    let env = TestEnv::new();
    let ep = "http://127.0.0.1:9";

    let help_invocations: &[&[&str]] = &[
        &["--help"],
        &["ws", "--help"],
        &["cs", "--help"],
        &["dev", "--help"],
        &["codespace", "--help"],
        &["ws", "image", "--help"],
        &["ws", "profile", "--help"],
        &["npc", "--help"],
        &["ai", "--help"],
        &["mcp", "--help"],
        &["status", "--help"],
        &["label", "--help"],
        &["co", "--help"],
    ];

    for args in help_invocations {
        let res = env.run_ok(ep, args);
        assert!(
            res.stdout.contains("Usage:"),
            "`cnb {}` help output missing Usage header:\n{}",
            args.join(" "),
            res.stdout
        );
    }

    // Verify top-level help exposes the new commands & aliases.
    let root_help = env.run_ok(ep, &["--help"]).stdout;
    for expected in ["workspace", "status", "npc", "ai", "mcp", "label", "co"] {
        assert!(
            root_help.contains(expected),
            "root `--help` should list `{expected}`, got:\n{root_help}"
        );
    }

    // Verify zsh completion script generation.
    let zsh = env.run_ok(ep, &["completion", "zsh"]);
    assert!(
        zsh.stdout.contains("#compdef cnb") || zsh.stdout.contains("_cnb"),
        "expected valid zsh completion script, got:\n{}",
        zsh.stdout
    );
}

// ---------------------------------------------------------------------------
// 2. Multi-host `~/.cnb/token`, `auth status`, OAuth refresh & `git-credential`
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_token_multihost_auth_status_refresh_and_git_credential_security() {
    let server = MockCnbServer::start().await;
    let env = TestEnv::new();
    env.seed_multihost_tokens();

    // Multi-host read compatibility (`cnb.cool` vs `corp.cnb.internal:8443`).
    let tok_main = env.run_ok(&server.base_url(), &["auth", "token"]);
    assert_eq!(tok_main.stdout.trim(), "tok_cnb_primary");

    let tok_corp = env.run_ok(
        &server.base_url(),
        &["auth", "token", "-H", "corp.cnb.internal:8443"],
    );
    assert_eq!(tok_corp.stdout.trim(), "tok_corp_secondary");

    // `cnb auth status` live verification against `/user` + `/user/token/introspect`.
    let status_human = env.run_ok(&server.base_url(), &["auth", "status"]);
    let user_req = server
        .last_request("GET", "/user")
        .await
        .expect("expected GET /user from auth status");
    assert_eq!(
        user_req.headers.get("authorization").map(String::as_str),
        Some("Bearer tok_cnb_primary")
    );
    assert!(
        status_human.stdout.contains("octocat"),
        "auth status should show fetched username, got:\n{}",
        status_human.stdout
    );
    assert!(
        status_human.stdout.contains("account-engage:rw"),
        "auth status should show introspected scopes, got:\n{}",
        status_human.stdout
    );

    let status_json = env
        .run_ok(&server.base_url(), &["auth", "status", "--json"])
        .stdout_json();
    assert_eq!(status_json["logged_in"], json!(true));
    assert_eq!(status_json["login"], json!("octocat"));
    assert_eq!(status_json["verified_online"], json!(true));

    // Verify updating `cnb.cool`'s cached login preserved `corp.cnb.internal:8443` in `auths`!
    let saved_raw = std::fs::read_to_string(env.token_file()).expect("read saved token file");
    let saved_val: Value = serde_json::from_str(&saved_raw).expect("parse saved token JSON");
    assert_eq!(
        saved_val["auths"]["cnb.cool"]["login"],
        json!("octocat"),
        "expected login cached under auths['cnb.cool']"
    );
    assert_eq!(
        saved_val["auths"]["corp.cnb.internal:8443"]["access_token"],
        json!("tok_corp_secondary"),
        "multi-host write MUST preserve other hosts in ~/.cnb/token"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(env.token_file())
            .expect("stat token file")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "~/.cnb/token must be chmod 0600");
    }

    // `cnb git-credential get` MUST reject untrusted third-party hosts even when CNB_TOKEN is set!
    let untrusted = env.run_with_stdin(
        &server.base_url(),
        &["git-credential", "get"],
        "protocol=https\nhost=github.com\npath=torvalds/linux.git\n\n",
        &[("CNB_TOKEN", "super_secret_env_token")],
    );
    assert!(
        !untrusted.success(),
        "git-credential get must reject untrusted host github.com"
    );
    assert!(
        !untrusted.stdout.contains("super_secret_env_token")
            && !untrusted.stdout.contains("tok_cnb_primary"),
        "git-credential get MUST NOT leak tokens to untrusted hosts! stdout:\n{}",
        untrusted.stdout
    );

    // Allowed default CNB host receives credentials.
    let trusted_env = env.run_with_stdin(
        &server.base_url(),
        &["git-credential", "get"],
        "protocol=https\nhost=cnb.cool\npath=acme/rocket.git\n\n",
        &[("CNB_TOKEN", "super_secret_env_token")],
    );
    assert!(
        trusted_env.success(),
        "git-credential get should allow cnb.cool: {}",
        trusted_env.stderr
    );
    assert!(trusted_env.stdout.contains("username=cnb\n"));
    assert!(
        trusted_env
            .stdout
            .contains("password=super_secret_env_token\n")
    );

    // Secondary authenticated host in `~/.cnb/token` is also allowed and gets its own host token.
    let trusted_corp = env.run_with_stdin(
        &server.base_url(),
        &["git-credential", "get"],
        "protocol=https\nhost=corp.cnb.internal:8443\npath=team/app.git\n\n",
        &[],
    );
    assert!(
        trusted_corp.success(),
        "git-credential get should allow authenticated secondary host: {}",
        trusted_corp.stderr
    );
    assert!(trusted_corp.stdout.contains("username=cnb\n"));
    assert!(
        trusted_corp
            .stdout
            .contains("password=tok_corp_secondary\n")
    );

    // Expired token auto-refresh via `POST /oauth2/token` preserving multi-host envelope.
    let expired_store = json!({
        "auths": {
            "cnb.cool": {
                "access_token": "tok_expired_old",
                "refresh_token": "ref_valid_123",
                "expires_at": 1000,
                "platform_url": server.base_url(),
                "client_id": "cnb_cli"
            },
            "corp.cnb.internal:8443": {
                "access_token": "tok_corp_secondary",
                "platform_url": "https://corp.cnb.internal:8443",
                "client_id": "cnb_cli"
            }
        }
    });
    std::fs::write(
        env.token_file(),
        serde_json::to_string_pretty(&expired_store).unwrap(),
    )
    .unwrap();

    let refreshed_tok = env.run_ok(&server.base_url(), &["auth", "token"]);
    assert_eq!(refreshed_tok.stdout.trim(), "tok_refreshed_e2e");
    assert!(
        server.last_request("POST", "/oauth2/token").await.is_some(),
        "expected OAuth2 refresh call to POST /oauth2/token"
    );
}

// ---------------------------------------------------------------------------
// 3. Output engine E2E: `--json`, `--jq`, `--template`, empty `[]`, `api -i`,
//    bare `cnb user` & `cnb browse -n`
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_output_engine_json_jq_template_api_include_user_and_browse() {
    let server = MockCnbServer::start().await;
    let env = TestEnv::new();
    env.seed_multihost_tokens();
    let ep = server.base_url();

    // `--json` field projection
    let issues_json = env
        .run_ok(
            &ep,
            &[
                "issue",
                "list",
                "-R",
                "acme/rocket",
                "--json",
                "number,title",
            ],
        )
        .stdout_json();
    assert_eq!(
        issues_json,
        json!([
            { "number": "1", "title": "First rocket issue" },
            { "number": "2", "title": "Second rocket issue" }
        ])
    );

    // `-q` / `--jq` filtering
    let jq_out = env.run_ok(
        &ep,
        &["issue", "list", "-R", "acme/rocket", "-q", ".[0].title"],
    );
    assert_eq!(jq_out.stdout.trim(), "First rocket issue");

    // `-t` / `--template` with `{{"\n"}}` quoted string literal and `{{- -}}` whitespace trim
    let tpl_out = env.run_ok(
        &ep,
        &[
            "issue",
            "list",
            "-R",
            "acme/rocket",
            "--json",
            "number,title",
            "-t",
            "{{range .}}   {{- .number -}}={{.title}}{{\"\\n\"}}{{end}}",
        ],
    );
    assert_eq!(
        tpl_out.stdout.trim_end(),
        "1=First rocket issue\n2=Second rocket issue"
    );

    // Empty `cnb issue comments --json` MUST emit `[]` instead of empty stdout!
    let empty_comments = env.run_ok(
        &ep,
        &["issue", "comments", "42", "-R", "acme/rocket", "--json"],
    );
    assert_eq!(
        empty_comments.stdout_json(),
        json!([]),
        "empty comments --json must emit []"
    );

    // Also verify `--json FIELDS <POSITIONAL>` (`num_args = 0..=1`) does not swallow `42`!
    let empty_comments_projected = env.run_ok(
        &ep,
        &[
            "issue",
            "comments",
            "--json",
            "id,body",
            "42",
            "-R",
            "acme/rocket",
        ],
    );
    assert_eq!(empty_comments_projected.stdout_json(), json!([]));

    // `cnb api -i` printing response status line + headers + body
    let api_inc = env.run_ok(&ep, &["api", "-i", "/user"]);
    let combined_lower = api_inc.combined().to_ascii_lowercase();
    assert!(
        combined_lower.contains("http/") && combined_lower.contains("200"),
        "expected HTTP 200 status line in `cnb api -i /user`, got:\n{}",
        api_inc.combined()
    );
    assert!(
        combined_lower.contains("x-cnb-request-id") && combined_lower.contains("req-e2e-001"),
        "expected response headers in `cnb api -i /user`, got:\n{}",
        api_inc.combined()
    );
    assert!(
        api_inc.stdout.contains("\"octocat\""),
        "expected JSON body on stdout from `cnb api -i /user`, got:\n{}",
        api_inc.stdout
    );

    // Bare `cnb user` defaults to `cnb user view`
    let bare_user = env.run_ok(&ep, &["user"]);
    assert!(
        bare_user.stdout.contains("octocat"),
        "bare `cnb user` should display current authenticated user, got:\n{}",
        bare_user.stdout
    );

    // Bare `cnb browse -n` prints repo home URL without opening a browser
    let bare_browse = env.run_ok(&ep, &["browse", "-n"]);
    assert_eq!(bare_browse.stdout.trim(), "https://cnb.cool/acme/rocket");

    let ws_browse = env.run_ok(&ep, &["browse", "--workspaces", "-n"]);
    assert!(
        ws_browse
            .stdout
            .trim()
            .ends_with("/acme/rocket/-/workspaces"),
        "expected workspaces URL from `cnb browse --workspaces -n`, got: {}",
        ws_browse.stdout
    );
}

// ---------------------------------------------------------------------------
// 4. Workspace lifecycle, 4-Layer Image Reuse, SSH `--config` & backup safety
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_workspace_lifecycle_and_four_layer_image_reuse() {
    let server = MockCnbServer::start().await;
    let env = TestEnv::new();
    env.seed_multihost_tokens();
    let ep = server.base_url();

    // 4a. `cnb ws list --json` & table output
    let ws_json = env.run_ok(&ep, &["ws", "list", "--json"]).stdout_json();
    let ws_arr = ws_json
        .as_array()
        .or_else(|| ws_json.get("list").and_then(Value::as_array))
        .expect("workspace list --json should be array or WorkspaceListResult");
    assert_eq!(ws_arr.len(), 2);

    let ws_table = env.run_ok(&ep, &["ws", "list"]);
    assert!(ws_table.stdout.contains("cnb-ws-run-01"));
    assert!(ws_table.stdout.contains("acme/rocket"));

    // 4b. Standard `cnb ws up` -> hits `POST /{repo}/-/workspace/start`
    server.clear_requests().await;
    let std_up = env.run_ok(&ep, &["ws", "up", "-R", "acme/rocket", "-b", "main"]);
    assert!(
        std_up.combined().contains("cnb-ws-std-100"),
        "standard ws up output should report sn, got:\n{}",
        std_up.combined()
    );
    let std_req = server
        .last_request("POST", "/acme/rocket/-/workspace/start")
        .await
        .expect("standard `cnb ws up` must POST /{repo}/-/workspace/start");
    assert_eq!(std_req.json_body()["branch"], json!("main"));

    // 4c. Custom compute + 4-layer image reuse (`--cpus 32 --gpu --cache-volume /root/.cargo:cow`)
    //     -> hits `POST /{repo}/-/build/start` with valid inline `.cnb.yml` YAML!
    server.clear_requests().await;
    let custom_up = env.run_ok(
        &ep,
        &[
            "ws",
            "up",
            "-R",
            "acme/rocket",
            "-b",
            "main",
            "--cpus",
            "32",
            "--gpu",
            "--cache-volume",
            "/root/.cargo:cow",
        ],
    );
    assert!(
        custom_up.combined().contains("cnb-bld-custom-200"),
        "custom ws up output should report build sn, got:\n{}",
        custom_up.combined()
    );
    let build_req = server
        .last_request("POST", "/acme/rocket/-/build/start")
        .await
        .expect("custom `cnb ws up` must POST /{repo}/-/build/start");
    let build_json = build_req.json_body();
    let event = build_json["event"].as_str().unwrap_or_default();
    assert!(
        event.starts_with("api_trigger"),
        "event must start with api_trigger, got: {event}"
    );
    let yaml_str = build_json["config"]
        .as_str()
        .expect("build/start request must carry inline YAML `config`");
    let parsed_yaml: serde_yaml::Value =
        serde_yaml::from_str(yaml_str).expect("inline `.cnb.yml` config must be valid YAML");
    let yaml_debug = serde_json::to_string(&parsed_yaml).unwrap_or_default();
    assert!(
        yaml_debug.contains("vscode"),
        "generated YAML must declare `services: [vscode]`, got:\n{yaml_str}"
    );
    assert!(
        yaml_debug.contains("gpu"),
        "generated YAML must include GPU runner tag, got:\n{yaml_str}"
    );
    assert!(
        yaml_debug.contains("runner")
            && (yaml_debug.contains("32")
                || yaml_debug.contains("cpus")
                || yaml_debug.contains("gpu")),
        "generated YAML must include runner compute block, got:\n{yaml_str}"
    );
    assert!(
        yaml_debug.contains("docker") && yaml_debug.contains("/root/.cargo"),
        "generated YAML must include `docker` block with cache volume + inherited repo config, got:\n{yaml_str}"
    );

    // 4d. `cnb ws profile save/list/show/delete` + `cnb ws up -P <profile>`
    env.run_ok(
        &ep,
        &[
            "ws",
            "profile",
            "save",
            "rust-turbo",
            "--cpus",
            "16",
            "--image",
            "@acme/rocket/dev-env:rust-1.85",
        ],
    );
    let prof_list = env.run_ok(&ep, &["ws", "profile", "list"]);
    assert!(prof_list.stdout.contains("rust-turbo"));

    let prof_show = env.run_ok(&ep, &["ws", "profile", "show", "rust-turbo"]);
    assert!(prof_show.stdout.contains("16"));

    server.clear_requests().await;
    env.run_ok(&ep, &["ws", "up", "-R", "acme/rocket", "-P", "rust-turbo"]);
    let prof_build_req = server
        .last_request("POST", "/acme/rocket/-/build/start")
        .await
        .expect("`cnb ws up -P rust-turbo` must trigger custom build/start");
    let prof_yaml = prof_build_req.json_body()["config"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        prof_yaml.contains("docker.cnb.cool/acme/rocket/dev-env:rust-1.85"),
        "profile shorthand `@acme/rocket/dev-env:rust-1.85` should expand to docker.cnb.cool, got:\n{prof_yaml}"
    );

    env.run_ok(&ep, &["ws", "profile", "delete", "rust-turbo"]);
    let after_del = env.run_ok(&ep, &["ws", "profile", "list"]);
    assert!(!after_del.stdout.contains("rust-turbo"));

    // 4e. `cnb ws image list` & `cnb ws image build`
    let img_list = env.run_ok(&ep, &["ws", "image", "list", "-R", "acme/rocket"]);
    assert!(
        img_list.stdout.contains("dev-env"),
        "ws image list should display discovered docker dev-env images, got:\n{}",
        img_list.stdout
    );

    server.clear_requests().await;
    let img_build = env.run_ok(&ep, &["ws", "image", "build", "-R", "acme/rocket"]);
    assert!(
        img_build.combined().contains("cnb-bld-custom-200"),
        "ws image build should report triggered build SN, got:\n{}",
        img_build.combined()
    );
    let img_build_req = server
        .last_request("POST", "/acme/rocket/-/build/start")
        .await
        .expect("`cnb ws image build` must POST /{repo}/-/build/start");
    let img_build_json = img_build_req.json_body();
    let img_yaml = img_build_json["config"]
        .as_str()
        .expect("image build must include inline `.cnb.yml`");
    let _: serde_yaml::Value =
        serde_yaml::from_str(img_yaml).expect("image build config must be valid YAML");
    assert!(
        img_yaml.contains("docker.cnb.cool/acme/rocket/dev-env"),
        "image build YAML should target repo's dev-env registry image, got:\n{img_yaml}"
    );

    // 4f. `cnb ws ssh --config` generating valid OpenSSH Host stanza
    let ssh_cfg = env.run_ok(
        &ep,
        &[
            "ws",
            "ssh",
            "cnb-ws-run-01",
            "-R",
            "acme/rocket",
            "--config",
        ],
    );
    assert!(
        ssh_cfg.stdout.contains("Host ")
            && ssh_cfg.stdout.contains("HostName dev-node.cnb.space")
            && ssh_cfg.stdout.contains("User cnb-user")
            && ssh_cfg.stdout.contains("Port 22022")
            && ssh_cfg.stdout.contains("UserKnownHostsFile"),
        "expected valid OpenSSH Host config stanza, got:\n{}",
        ssh_cfg.stdout
    );

    // 4g. `cnb ws delete` refusing to delete un-restored backed-up workspace without `--force`
    server.clear_requests().await;
    let refused_del = env.run_raw(&ep, &["ws", "delete", "cnb-ws-bak-02"]);
    assert!(
        !refused_del.success(),
        "deleting workspace with un-restored backups (`file_count > 0 && restore_id == \"\"`) must fail without --force"
    );
    assert!(
        server
            .last_request("POST", "/workspace/delete")
            .await
            .is_none(),
        "must NOT call POST /workspace/delete when backup guard blocks deletion"
    );

    let forced_del = env.run_ok(&ep, &["ws", "delete", "cnb-ws-bak-02", "--force"]);
    let _ = forced_del;
    assert!(
        server
            .last_request("POST", "/workspace/delete")
            .await
            .is_some(),
        "`cnb ws delete --force` must call POST /workspace/delete"
    );
}

// ---------------------------------------------------------------------------
// 5. Status, NPC, AI Chat (`--kb`), and stdio MCP JSON-RPC Server E2E
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_status_npc_ai_and_mcp_stdio_server() {
    let server = MockCnbServer::start().await;
    let env = TestEnv::new();
    env.seed_multihost_tokens();
    let ep = server.base_url();

    // 5a. `cnb status --json`
    let st_json = env.run_ok(&ep, &["status", "--json"]).stdout_json();
    let st_dump = serde_json::to_string(&st_json).unwrap();
    assert!(
        st_dump.contains("cnb-ws-run-01") && st_dump.contains("Optimize workspace cold start"),
        "`cnb status --json` must aggregate running workspaces and open user issues, got:\n{st_dump}"
    );

    // 5b. `cnb npc run @CodeBuddy -p "fix bug"`
    server.clear_requests().await;
    let npc_out = env.run_ok(
        &ep,
        &[
            "npc",
            "run",
            "@CodeBuddy",
            "-p",
            "fix bug",
            "-R",
            "acme/rocket",
        ],
    );
    assert!(
        npc_out.combined().contains("cnb-npc-301"),
        "`cnb npc run` should print triggered build SN, got:\n{}",
        npc_out.combined()
    );
    let npc_req = server
        .last_request("POST", "/acme/rocket/-/npc/start")
        .await
        .expect("expected POST /acme/rocket/-/npc/start");
    let npc_body = npc_req.json_body();
    assert_eq!(npc_body["npc"], json!("@CodeBuddy"));
    assert_eq!(npc_body["userPrompt"], json!("fix bug"));

    // 5c. `cnb ai chat "explain architecture" --kb`
    server.clear_requests().await;
    let ai_out = env.run_ok(
        &ep,
        &[
            "ai",
            "chat",
            "explain architecture",
            "--kb",
            "-R",
            "acme/rocket",
        ],
    );
    assert!(
        ai_out.stdout.contains("event-driven command bus"),
        "`cnb ai chat --kb` should print AI assistant reply, got:\n{}",
        ai_out.stdout
    );
    let reqs = server.requests().await;
    assert!(
        reqs.iter()
            .any(|r| r.path == "/acme/rocket/-/knowledge/base/query"),
        "`cnb ai chat --kb` must query knowledge base before completion"
    );
    let chat_req = server
        .last_request("POST", "/acme/rocket/-/ai/chat/completions")
        .await
        .expect("expected POST /acme/rocket/-/ai/chat/completions");
    assert!(
        chat_req.body.contains("event-driven command bus")
            || chat_req.body.contains("docs/architecture.md"),
        "retrieved KB context should be injected into chat completion prompt, got:\n{}",
        chat_req.body
    );

    // 5d. `cnb mcp` over piped stdin/stdout (NDJSON framing)
    exercise_mcp_ndjson(&env, &ep).await;

    // 5e. `cnb mcp` with LSP `Content-Length:` framing
    exercise_mcp_content_length(&env, &ep).await;
}

async fn exercise_mcp_ndjson(env: &TestEnv, api_endpoint: &str) {
    let mut child = tokio::process::Command::new(BIN)
        .arg("mcp")
        .current_dir(&env.work_dir)
        .env("CNB_CONFIG_DIR", &env.config_dir)
        .env("CNB_API_ENDPOINT", api_endpoint)
        .env("NO_COLOR", "1")
        .env_remove("CNB_TOKEN")
        .env_remove("CNB_TOKEN_FOR_CODEBUDDY")
        .env_remove("CNB_HOST")
        .env_remove("HTTP_PROXY")
        .env_remove("http_proxy")
        .env_remove("HTTPS_PROXY")
        .env_remove("https_proxy")
        .env_remove("ALL_PROXY")
        .env_remove("all_proxy")
        .env("NO_PROXY", "127.0.0.1,localhost")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn `cnb mcp`");

    let mut stdin = child.stdin.take().expect("mcp child stdin");
    let stdout = child.stdout.take().expect("mcp child stdout");
    let mut reader = BufReader::new(stdout);

    // 1. initialize
    send_ndjson(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "cnb-e2e", "version": "1.0.0" }
            }
        }),
    )
    .await;
    let init_resp = recv_mcp_message(&mut reader).await;
    assert_eq!(init_resp["jsonrpc"], json!("2.0"));
    assert_eq!(init_resp["id"], json!(1));
    assert!(
        init_resp["result"]["capabilities"]["tools"].is_object(),
        "MCP initialize must advertise tools capability: {init_resp}"
    );

    // 2. notifications/initialized (no response expected)
    send_ndjson(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
    )
    .await;

    // 3. tools/list
    send_ndjson(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        }),
    )
    .await;
    let list_resp = recv_mcp_message(&mut reader).await;
    assert_eq!(list_resp["id"], json!(2));
    let tools = list_resp["result"]["tools"]
        .as_array()
        .expect("tools/list result.tools array");
    let tool_names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    for required in [
        "cnb_guide",
        "cnb_status",
        "cnb_login",
        "cnb_logout",
        "cnb_run",
        "cnb_ws_list",
        "cnb_ws_exec",
        "cnb_ws_sync",
    ] {
        assert!(
            tool_names.contains(&required),
            "MCP tools/list missing `{required}`, got: {tool_names:?}"
        );
    }

    // 4. tools/call -> `cnb_guide`
    send_ndjson(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "cnb_guide",
                "arguments": { "query": "vscode" }
            }
        }),
    )
    .await;
    let guide_resp = recv_mcp_message(&mut reader).await;
    assert_eq!(guide_resp["id"], json!(3));
    let guide_text = extract_mcp_text(&guide_resp);
    assert!(
        guide_text.to_ascii_lowercase().contains("vscode"),
        "cnb_guide response should mention vscode, got:\n{guide_text}"
    );

    // 5. tools/call -> `cnb_status`
    send_ndjson(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "cnb_status",
                "arguments": { "cwd": path_str(&env.work_dir) }
            }
        }),
    )
    .await;
    let status_resp = recv_mcp_message(&mut reader).await;
    assert_eq!(status_resp["id"], json!(4));
    let status_text = extract_mcp_text(&status_resp);
    assert!(
        status_text.contains("octocat") || status_text.contains("cnb.cool"),
        "cnb_status MCP tool should report authenticated account/host, got:\n{status_text}"
    );

    // 6. tools/call -> `cnb_ws_list`
    send_ndjson(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "cnb_ws_list",
                "arguments": {
                    "repo": "acme/rocket",
                    "cwd": path_str(&env.work_dir)
                }
            }
        }),
    )
    .await;
    let ws_resp = recv_mcp_message(&mut reader).await;
    assert_eq!(ws_resp["id"], json!(5));
    let ws_text = extract_mcp_text(&ws_resp);
    assert!(
        ws_text.contains("cnb-ws-run-01"),
        "cnb_ws_list MCP tool should return workspace list containing cnb-ws-run-01, got:\n{ws_text}"
    );

    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    let _ = child.kill().await;
}

async fn exercise_mcp_content_length(env: &TestEnv, api_endpoint: &str) {
    let mut child = tokio::process::Command::new(BIN)
        .arg("mcp")
        .current_dir(&env.work_dir)
        .env("CNB_CONFIG_DIR", &env.config_dir)
        .env("CNB_API_ENDPOINT", api_endpoint)
        .env_remove("HTTP_PROXY")
        .env_remove("http_proxy")
        .env_remove("HTTPS_PROXY")
        .env_remove("https_proxy")
        .env_remove("ALL_PROXY")
        .env_remove("all_proxy")
        .env("NO_PROXY", "127.0.0.1,localhost")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn `cnb mcp` for Content-Length test");

    let mut stdin = child.stdin.take().expect("mcp stdin");
    let stdout = child.stdout.take().expect("mcp stdout");
    let mut reader = BufReader::new(stdout);

    let payload = serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "lsp-framed-client", "version": "1.0" }
        }
    }))
    .unwrap();
    let frame = format!("Content-Length: {}\r\n\r\n{}", payload.len(), payload);
    stdin
        .write_all(frame.as_bytes())
        .await
        .expect("write Content-Length frame");
    stdin.flush().await.expect("flush Content-Length frame");

    let resp = recv_mcp_message(&mut reader).await;
    assert_eq!(resp["id"], json!(10));
    assert!(resp["result"]["serverInfo"].is_object());

    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    let _ = child.kill().await;
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

async fn send_ndjson(stdin: &mut tokio::process::ChildStdin, msg: &Value) {
    let mut line = serde_json::to_string(msg).expect("serialize JSON-RPC");
    line.push('\n');
    stdin
        .write_all(line.as_bytes())
        .await
        .expect("write JSON-RPC line");
    stdin.flush().await.expect("flush JSON-RPC line");
}

async fn recv_mcp_message(reader: &mut BufReader<tokio::process::ChildStdout>) -> Value {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let mut line = String::new();
            let n = reader
                .read_line(&mut line)
                .await
                .expect("read line from mcp stdout");
            assert!(n > 0, "unexpected EOF on `cnb mcp` stdout");
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed.starts_with('{') {
                return serde_json::from_str(trimmed)
                    .unwrap_or_else(|e| panic!("invalid NDJSON from `cnb mcp` ({e}): {trimmed}"));
            }
            let lower = trimmed.to_ascii_lowercase();
            if let Some(rest) = lower.strip_prefix("content-length:") {
                let len: usize = rest
                    .trim()
                    .parse()
                    .expect("valid Content-Length integer from `cnb mcp`");
                loop {
                    let mut hdr = String::new();
                    let hn = reader.read_line(&mut hdr).await.expect("read header line");
                    if hn == 0 || hdr == "\r\n" || hdr == "\n" {
                        break;
                    }
                }
                let mut buf = vec![0u8; len];
                reader
                    .read_exact(&mut buf)
                    .await
                    .expect("read Content-Length payload");
                return serde_json::from_slice(&buf).unwrap_or_else(|e| {
                    panic!(
                        "invalid framed JSON from `cnb mcp` ({e}): {}",
                        String::from_utf8_lossy(&buf)
                    )
                });
            }
        }
    })
    .await
    .expect("timed out waiting for JSON-RPC response from `cnb mcp`")
}

fn extract_mcp_text(resp: &Value) -> String {
    assert!(
        resp.get("error").is_none(),
        "unexpected JSON-RPC error response: {resp}"
    );
    let content = resp["result"]["content"]
        .as_array()
        .unwrap_or_else(|| panic!("expected MCP result.content array, got: {resp}"));
    content
        .iter()
        .filter_map(|item| item["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

// ---------------------------------------------------------------------------
// 6. Logged-out offline modes, 15+ IDE launchers, top-level shortcuts,
//    NPC observability & AI build token audit E2E
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_logged_out_modes_ide_launchers_labels_npc_obs_and_ai_audit() {
    let server = MockCnbServer::start().await;
    let env = TestEnv::new();
    let ep = server.base_url();

    // 6a. Logged-out offline commands (`ws profile`, `ws up --dry-run`) work with ZERO credentials!
    env.run_ok(
        &ep,
        &[
            "ws",
            "profile",
            "save",
            "offline-gpu",
            "--cpus",
            "16",
            "--gpu-l40",
        ],
    );
    let profs = env.run_ok(&ep, &["ws", "profile", "list"]);
    assert!(profs.stdout.contains("offline-gpu"));

    let dry_yaml = env.run_ok(
        &ep,
        &[
            "ws",
            "up",
            "-P",
            "offline-gpu",
            "--dry-run",
            "-R",
            "acme/rocket",
        ],
    );
    assert!(
        dry_yaml.stdout.contains("cnb:arch:amd64:gpu:L40"),
        "expected L40 GPU runner tag in `--dry-run` YAML, got:\n{}",
        dry_yaml.stdout
    );

    // 6b. Now seed credentials and verify `ws view`, `ws open`, `ws code`, `ws stop`
    env.seed_multihost_tokens();

    let view_json = env
        .run_ok(
            &ep,
            &["ws", "view", "cnb-ws-run-01", "-R", "acme/rocket", "--json"],
        )
        .stdout_json();
    let view_dump = serde_json::to_string(&view_json).unwrap();
    assert!(view_dump.contains("dev-node.cnb.space"));

    let cursor_uri = env.run_ok(
        &ep,
        &[
            "ws",
            "open",
            "cnb-ws-run-01",
            "-R",
            "acme/rocket",
            "--ide",
            "cursor",
            "--print-only",
        ],
    );
    assert!(cursor_uri.stdout.trim().starts_with("cursor://"));

    let jb_uri = env.run_ok(
        &ep,
        &[
            "ws",
            "open",
            "cnb-ws-run-01",
            "-R",
            "acme/rocket",
            "--ide",
            "jetbrains",
            "--jetbrains-ide",
            "rustrover",
            "--print-only",
        ],
    );
    assert!(jb_uri.stdout.trim().starts_with("jetbrains-gateway://"));

    let web_uri = env.run_ok(
        &ep,
        &[
            "ws",
            "code",
            "cnb-ws-run-01",
            "-R",
            "acme/rocket",
            "--web",
            "--print-only",
        ],
    );
    assert!(
        web_uri
            .stdout
            .trim()
            .starts_with("https://cnb-ws-run-01.cnb.space/")
    );

    env.run_ok(&ep, &["ws", "stop", "cnb-ws-run-01"]);
    assert!(
        server
            .last_request("POST", "/workspace/stop")
            .await
            .is_some()
    );

    // 6c. Top-level `cnb label` shortcut, `cnb npc search`/`prs`, and `cnb ai audit`
    let labels = env
        .run_ok(&ep, &["label", "list", "-R", "acme/rocket", "--json"])
        .stdout_json();
    assert_eq!(labels[0]["name"], json!("bug"));

    let npc_search = env
        .run_ok(&ep, &["npc", "search", "CodeBuddy", "--json"])
        .stdout_json();
    assert_eq!(npc_search[0]["name"], json!("CodeBuddy"));

    let npc_prs = env
        .run_ok(&ep, &["npc", "prs", "-R", "acme/rocket", "--json"])
        .stdout_json();
    assert!(
        serde_json::to_string(&npc_prs)
            .unwrap()
            .contains("cnb-npc-301")
    );

    let ai_audit = env
        .run_ok(
            &ep,
            &[
                "ai",
                "audit",
                "cnb-bld-custom-200",
                "-R",
                "acme/rocket",
                "--json",
            ],
        )
        .stdout_json();
    let audit_str = serde_json::to_string(&ai_audit).unwrap();
    assert!(
        audit_str.contains("deepseek-chat") && audit_str.contains("1550"),
        "expected deepseek-chat token usage in `cnb ai audit --json`, got:\n{audit_str}"
    );
}
