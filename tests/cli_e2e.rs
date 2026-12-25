//! End-to-end integration tests for the `cnb` CLI binary.
//!
//! Spins up an in-process mock CNB OpenAPI and OAuth2 HTTP server over
//! `tokio::net::TcpListener` and exercises `CARGO_BIN_EXE_cnb` with isolated
//! `CNB_CONFIG_DIR` and `CNB_API_ENDPOINT` environments.

use std::collections::HashMap;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{self, Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use std::{env, fs};

use base64::Engine;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use url::form_urlencoded;

const BIN: &str = env!("CARGO_BIN_EXE_cnb");
const BASE_ENV_REMOVALS: &[&str] = &[
    "CNB_TOKEN",
    "CNB_TOKEN_FOR_CODEBUDDY",
    "CNB_HOST",
    "CNB_REPO_SLUG",
    "CNB_FORMAT",
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
];

static NEXT_ENV_ID: AtomicUsize = AtomicUsize::new(1);

#[derive(Debug, Clone)]
struct RecordedRequest {
    method: String,
    path: String,
    query: HashMap<String, String>,
    query_pairs: Vec<(String, String)>,
    headers: HashMap<String, String>,
    body: String,
}

impl RecordedRequest {
    fn json_body(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|err| {
            panic!(
                "expected JSON request body on {} {}, got error {err}: {}",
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
    body: Vec<u8>,
}

impl MockResponse {
    fn json(status: u16, payload: &Value) -> Self {
        Self {
            status,
            reason: status_reason(status),
            content_type: "application/json",
            extra_headers: vec![("X-Cnb-Request-Id".to_string(), "req-e2e-001".to_string())],
            body: serde_json::to_vec(payload).unwrap(),
        }
    }

    fn text(status: u16, body: &str) -> Self {
        Self {
            status,
            reason: status_reason(status),
            content_type: "text/plain; charset=utf-8",
            extra_headers: Vec::new(),
            body: body.as_bytes().to_vec(),
        }
    }

    fn bytes(status: u16, content_type: &'static str, body: Vec<u8>) -> Self {
        Self {
            status,
            reason: status_reason(status),
            content_type,
            extra_headers: Vec::new(),
            body,
        }
    }

    fn redirect(location: &str) -> Self {
        Self {
            status: 302,
            reason: status_reason(302),
            content_type: "text/plain",
            extra_headers: vec![("Location".to_string(), location.to_string())],
            body: Vec::new(),
        }
    }

    fn sse(body: String) -> Self {
        Self {
            status: 200,
            reason: "OK",
            content_type: "text/event-stream",
            extra_headers: vec![("X-Cnb-Request-Id".to_string(), "req-e2e-sse".to_string())],
            body: body.into_bytes(),
        }
    }
}

fn status_reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        302 => "Found",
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
    task: JoinHandle<()>,
}

impl Drop for MockCnbServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl MockCnbServer {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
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
) -> io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).await? == 0 {
        return Ok(());
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_uppercase();
    let raw_target = parts.next().unwrap_or("/");
    let (path, query, query_pairs) = split_path_and_query(raw_target);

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

    let recorded = RecordedRequest {
        method,
        path,
        query,
        query_pairs,
        headers,
        body: String::from_utf8_lossy(&body_bytes).into_owned(),
    };
    store.lock().await.push(recorded.clone());

    let resp = route_request(&recorded, server_addr);
    let mut stream = reader.into_inner();
    let body_raw = resp.body.as_slice();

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

async fn read_chunked_body(reader: &mut BufReader<TcpStream>) -> io::Result<Vec<u8>> {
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

fn split_path_and_query(target: &str) -> (String, HashMap<String, String>, Vec<(String, String)>) {
    let (raw_path, raw_query) = match target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (target, None),
    };
    let mut map = HashMap::new();
    let mut pairs = Vec::new();
    if let Some(q) = raw_query {
        for (k, v) in form_urlencoded::parse(q.as_bytes()) {
            let key = k.into_owned();
            let val = v.into_owned();
            pairs.push((key.clone(), val.clone()));
            map.insert(key, val);
        }
    }
    (raw_path.to_string(), map, pairs)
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
        ("GET", "/acme/rocket/-/pulls/42") => MockResponse::json(
            200,
            &json!({
                "number": "42",
                "title": "Fix positional json",
                "state": "open",
                "author": { "username": "octocat" },
                "head": { "ref": "fix/json" },
                "base": { "ref": "main" }
            }),
        ),
        ("GET", "/acme.corp/rocket/-/pulls") => MockResponse::json(
            200,
            &json!([
                {
                    "number": "9",
                    "title": "Dotted org PR",
                    "state": "open"
                }
            ]),
        ),
        ("GET", "/acme/rocket/-/releases/tags/v0.1.0") => MockResponse::json(
            200,
            &json!({
                "id": "rel-1",
                "tag_name": "v0.1.0",
                "name": "v0.1.0",
                "assets": []
            }),
        ),
        ("GET", "/acme/rocket/-/releases/tags/v9.9.9-evil") => MockResponse::json(
            200,
            &json!({
                "id": "rel-evil",
                "tag_name": "v9.9.9-evil",
                "name": "Evil Release",
                "assets": [
                    {
                        "id": "asset-evil",
                        "name": "../../.ssh/authorized_keys",
                        "size": 32
                    }
                ]
            }),
        ),
        ("GET", "/acme/rocket/-/build/status/cnb-b64-502") => MockResponse::json(
            200,
            &json!({
                "status": "error",
                "pipelinesStatus": {
                    "pipe-word": {
                        "id": "pipe-word",
                        "name": "word-pipe",
                        "status": "error",
                        "duration": 500,
                        "stages": [
                            { "id": "stage-w1", "name": "verify", "status": "error", "duration": 500 }
                        ]
                    },
                    "pipe-multi-empty": {
                        "id": "pipe-multi-empty",
                        "name": "multi-empty",
                        "status": "error",
                        "duration": 1500,
                        "stages": [
                            { "id": "stage-e1", "name": "s1", "status": "error", "duration": 500 },
                            { "id": "stage-e2", "name": "s2", "status": "error", "duration": 500 },
                            { "id": "stage-e3", "name": "s3", "status": "error", "duration": 500 }
                        ]
                    }
                }
            }),
        ),
        ("GET", "/acme/rocket/-/build/logs/stage/cnb-b64-502/pipe-word/stage-w1")
        | ("GET", "/acme/rocket/-/build/logs/stage/cnb-b64-502/pipe-multi-empty/stage-e1")
        | ("GET", "/acme/rocket/-/build/logs/stage/cnb-b64-502/pipe-multi-empty/stage-e2")
        | ("GET", "/acme/rocket/-/build/logs/stage/cnb-b64-502/pipe-multi-empty/stage-e3") => {
            MockResponse::json(200, &json!({ "status": "error", "content": [] }))
        }
        ("GET", "/acme/rocket/-/build/runner/download/log/pipe-word") => {
            MockResponse::json(200, &json!({ "data": "DEAD" }))
        }
        ("GET", "/acme/rocket/-/build/runner/download/log/pipe-multi-empty") => MockResponse::json(
            200,
            &json!({
                "data": base64::engine::general_purpose::STANDARD.encode("single fallback body\n")
            }),
        ),
        ("GET", "/acme/rocket/-/pulls/88/commit-statuses") => MockResponse::json(
            200,
            &json!({
                "sha": "beadfeed8888",
                "state": "error",
                "statuses": [
                    {
                        "context": "cnb/pull_request/expired",
                        "state": "error",
                        "description": "expired logs",
                        "target_url": "https://cnb.cool/acme/rocket/-/build/logs/cnb-gone-404"
                    },
                    {
                        "context": "cnb/pull_request/fork-ci",
                        "state": "error",
                        "description": "fork failed",
                        "target_url": "https://cnb.cool/forker/rocket/-/build/logs/cnb-fork-503"
                    }
                ]
            }),
        ),
        ("GET", "/acme/rocket/-/build/status/cnb-gone-404") => {
            MockResponse::json(404, &json!({ "errcode": 404, "errmsg": "build not found" }))
        }
        ("GET", "/forker/rocket/-/build/status/cnb-fork-503") => MockResponse::json(
            200,
            &json!({
                "status": "error",
                "pipelinesStatus": {
                    "pipe-f": {
                        "id": "pipe-f",
                        "name": "fork-test",
                        "status": "error",
                        "duration": 700,
                        "stages": [
                            { "id": "stage-f", "name": "unit", "status": "error", "duration": 700 }
                        ]
                    }
                }
            }),
        ),
        ("GET", "/forker/rocket/-/build/logs/stage/cnb-fork-503/pipe-f/stage-f") => {
            MockResponse::json(
                200,
                &json!({
                    "status": "error",
                    "duration": 700,
                    "content": ["fork check failure detail"]
                }),
            )
        }

        ("GET", "/acme/rocket/-/pulls/7/commit-statuses") => MockResponse::json(
            200,
            &json!({
                "sha": "deadbeef1234",
                "state": "error",
                "statuses": [
                    {
                        "context": "cnb/pull_request/lint",
                        "state": "success",
                        "description": "passed",
                        "target_url": "https://cnb.cool/acme/rocket/-/build/logs/cnb-ok-500"
                    },
                    {
                        "context": "cnb/pull_request/ci",
                        "state": "error",
                        "description": "failed",
                        "target_url": "https://cnb.cool/acme/rocket/-/build/logs/cnb-fail-501"
                    }
                ]
            }),
        ),
        ("GET", "/acme/rocket/-/build/status/cnb-fail-501") => MockResponse::json(
            200,
            &json!({
                "status": "error",
                "pipelinesStatus": {
                    "pipe-compile": {
                        "id": "pipe-compile",
                        "name": "compile",
                        "status": "error",
                        "duration": 2400,
                        "stages": [
                            { "id": "stage-ok", "name": "fmt", "status": "success", "duration": 600 },
                            { "id": "stage-compile", "name": "build", "status": "error", "duration": 1800 }
                        ]
                    },
                    "pipe-empty": {
                        "id": "pipe-empty",
                        "name": "fallback",
                        "status": "error",
                        "duration": 900,
                        "stages": [
                            { "id": "stage-empty", "name": "check", "status": "error", "duration": 900 }
                        ]
                    }
                }
            }),
        ),
        ("GET", "/acme/rocket/-/build/logs/stage/cnb-fail-501/pipe-compile/stage-compile") => {
            MockResponse::json(
                200,
                &json!({
                    "status": "error",
                    "duration": 1800,
                    "content": ["error[E0425]: cannot find value"]
                }),
            )
        }
        ("GET", "/acme/rocket/-/build/logs/stage/cnb-fail-501/pipe-empty/stage-empty") => {
            MockResponse::json(
                200,
                &json!({
                    "status": "error",
                    "duration": 900,
                    "content": []
                }),
            )
        }
        ("GET", "/acme/rocket/-/build/logs/pipe-empty") => MockResponse::json(
            200,
            &json!({
                "data": base64::engine::general_purpose::STANDARD.encode("fallback full pipeline log line\n")
            }),
        ),
        ("GET", "/acme/rocket/-/git/raw/HEAD/README.md") => {
            MockResponse::text(200, "plain readme text\n")
        }
        ("GET", "/acme/rocket/-/imgs/issues/1/uuid/arch.png") => {
            MockResponse::redirect(&format!("http://{server_addr}/mock-cos/arch.png"))
        }
        ("GET", "/mock-cos/arch.png") => MockResponse::bytes(
            200,
            "image/png",
            b"\x89PNG\r\n\x1a\n\x00\x01\x02\xff".to_vec(),
        ),

        ("GET", "/workspace/list") => workspace_list_response(req),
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

        ("POST", "/acme/rocket/-/build/start") => MockResponse::json(
            200,
            &json!({
                "sn": "cnb-bld-custom-200",
                "buildLogUrl": "https://cnb.cool/acme/rocket/-/build/logs/cnb-bld-custom-200",
                "message": "Build triggered",
                "success": true
            }),
        ),

        ("POST", "/acme/rocket/-/npc/start") => MockResponse::json(
            200,
            &json!({
                "sn": "cnb-npc-301",
                "buildLogUrl": "https://cnb.cool/acme/rocket/-/build/logs/cnb-npc-301",
                "message": "NPC pipeline started",
                "success": true
            }),
        ),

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

        ("POST", "/acme/rocket/-/ai/chat/completions") => ai_chat_response(&req.body),

        ("GET", "/acme/rocket/-/labels") => MockResponse::json(
            200,
            &json!([
                {
                    "name": "bug",
                    "color": "#ff0000",
                    "description": "Something is broken"
                }
            ]),
        ),
        ("GET", "/search/npc") => MockResponse::json(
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
        ),
        ("GET", "/acme/rocket/-/npc-observability/prs") => MockResponse::json(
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
        ),

        _ => route_dynamic_path(method, path),
    }
}

fn workspace_list_response(req: &RecordedRequest) -> MockResponse {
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
            ["status", "branch", "slug"].iter().all(|key| {
                match req.query.get(*key).filter(|s| !s.is_empty()) {
                    Some(expected) => item[*key].as_str() == Some(expected.as_str()),
                    None => true,
                }
            })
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

fn ai_chat_response(body: &str) -> MockResponse {
    let parsed: Value = serde_json::from_str(body).unwrap_or_default();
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

fn route_dynamic_path(method: &str, path: &str) -> MockResponse {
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

struct TestEnv {
    root: PathBuf,
    config_dir: PathBuf,
    work_dir: PathBuf,
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl TestEnv {
    fn new() -> Self {
        let id = NEXT_ENV_ID.fetch_add(1, Ordering::Relaxed);
        let root = env::temp_dir().join(format!("cnb_cli_e2e_{}_{id}", process::id()));
        let _ = fs::remove_dir_all(&root);
        let config_dir = root.join("cnb_config");
        let work_dir = root.join("rocket_repo");
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(work_dir.join(".git")).unwrap();
        fs::create_dir_all(work_dir.join(".ide")).unwrap();

        fs::write(work_dir.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(
            work_dir.join(".git/config"),
            "[core]\n\trepositoryformatversion = 0\n[remote \"origin\"]\n\turl = https://cnb.cool/acme/rocket.git\n",
        )
        .unwrap();
        fs::write(
            work_dir.join(".ide/Dockerfile"),
            "FROM rust:1.85\nRUN apt-get update && apt-get install -y openssh-server\n",
        )
        .unwrap();
        fs::write(
            work_dir.join("Cargo.lock"),
            "# This file is automatically @generated by Cargo.\nversion = 4\n",
        )
        .unwrap();

        Self {
            root,
            config_dir,
            work_dir,
        }
    }

    fn token_file(&self) -> PathBuf {
        self.config_dir.join("token")
    }

    fn write_token_store(&self, payload: &Value) {
        fs::write(
            self.token_file(),
            serde_json::to_string_pretty(payload).unwrap(),
        )
        .unwrap();
    }

    fn seed_multihost_tokens(&self) {
        self.write_token_store(&json!({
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
        }));
    }

    fn cmd(&self, api_endpoint: &str) -> Command {
        let mut cmd = Command::new(BIN);
        cmd.current_dir(&self.work_dir)
            .env("CNB_CONFIG_DIR", &self.config_dir)
            .env("CNB_API_ENDPOINT", api_endpoint)
            .env("NO_COLOR", "1")
            .env("NO_PROXY", "127.0.0.1,localhost");
        for key in BASE_ENV_REMOVALS {
            cmd.env_remove(key);
        }
        cmd
    }

    fn spawn_mcp(&self, api_endpoint: &str) -> McpSession {
        let mut cmd = tokio::process::Command::new(BIN);
        cmd.arg("mcp")
            .current_dir(&self.work_dir)
            .env("CNB_CONFIG_DIR", &self.config_dir)
            .env("CNB_API_ENDPOINT", api_endpoint)
            .env("NO_COLOR", "1")
            .env("NO_PROXY", "127.0.0.1,localhost")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for key in BASE_ENV_REMOVALS {
            cmd.env_remove(key);
        }
        let mut child = cmd.spawn().expect("spawn `cnb mcp`");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        McpSession {
            child,
            stdin: Some(stdin),
            reader: BufReader::new(stdout),
        }
    }

    fn run_raw(&self, api_endpoint: &str, args: &[&str]) -> CmdResult {
        let out = self
            .cmd(api_endpoint)
            .args(args)
            .output()
            .unwrap_or_else(|err| panic!("failed to execute cnb {args:?}: {err}"));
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
            .unwrap_or_else(|err| panic!("spawn cnb {args:?}: {err}"));
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(stdin_text.as_bytes()).unwrap();
        }
        let out = child.wait_with_output().unwrap();
        CmdResult::from_output(args, out)
    }
}

struct McpSession {
    child: Child,
    stdin: Option<ChildStdin>,
    reader: BufReader<ChildStdout>,
}

impl Drop for McpSession {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

impl McpSession {
    async fn send_ndjson(&mut self, msg: &Value) {
        let mut line = serde_json::to_string(msg).unwrap();
        line.push('\n');
        let stdin = self.stdin.as_mut().unwrap();
        stdin.write_all(line.as_bytes()).await.unwrap();
        stdin.flush().await.unwrap();
    }

    async fn send_content_length(&mut self, msg: &Value) {
        let payload = serde_json::to_string(msg).unwrap();
        let frame = format!("Content-Length: {}\r\n\r\n{}", payload.len(), payload);
        let stdin = self.stdin.as_mut().unwrap();
        stdin.write_all(frame.as_bytes()).await.unwrap();
        stdin.flush().await.unwrap();
    }

    async fn recv(&mut self) -> Value {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let mut line = String::new();
                let n = self.reader.read_line(&mut line).await.unwrap();
                assert!(n > 0, "unexpected EOF on `cnb mcp` stdout");
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if trimmed.starts_with('{') {
                    return serde_json::from_str(trimmed).unwrap_or_else(|err| {
                        panic!("invalid NDJSON from `cnb mcp` ({err}): {trimmed}")
                    });
                }
                let lower = trimmed.to_ascii_lowercase();
                if let Some(rest) = lower.strip_prefix("content-length:") {
                    let len: usize = rest
                        .trim()
                        .parse()
                        .expect("valid Content-Length integer from `cnb mcp`");
                    loop {
                        let mut hdr = String::new();
                        let hn = self.reader.read_line(&mut hdr).await.unwrap();
                        if hn == 0 || hdr == "\r\n" || hdr == "\n" {
                            break;
                        }
                    }
                    let mut buf = vec![0u8; len];
                    self.reader.read_exact(&mut buf).await.unwrap();
                    return serde_json::from_slice(&buf).unwrap_or_else(|err| {
                        panic!(
                            "invalid framed JSON from `cnb mcp` ({err}): {}",
                            String::from_utf8_lossy(&buf)
                        )
                    });
                }
            }
        })
        .await
        .expect("timed out waiting for JSON-RPC response from `cnb mcp`")
    }

    async fn finish(mut self) {
        self.stdin.take();
        let _ = tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await;
        let _ = self.child.kill().await;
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
        serde_json::from_str(&self.stdout).unwrap_or_else(|err| {
            panic!(
                "expected valid JSON stdout from `cnb {}`, got {err}:\n--- stdout ---\n{}\n--- stderr ---\n{}",
                self.args.join(" "),
                self.stdout,
                self.stderr
            )
        })
    }
}

#[test]
fn e2e_cli_help_tree_and_zsh_completion() {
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

    let root_help = env.run_ok(ep, &["--help"]).stdout;
    for expected in ["workspace", "status", "npc", "ai", "mcp", "label", "co"] {
        assert!(
            root_help.contains(expected),
            "root `--help` should list `{expected}`, got:\n{root_help}"
        );
    }

    let zsh = env.run_ok(ep, &["completion", "zsh"]);
    assert!(
        zsh.stdout.contains("#compdef cnb") || zsh.stdout.contains("_cnb"),
        "expected valid zsh completion script, got:\n{}",
        zsh.stdout
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_token_multihost_auth_status_refresh_and_git_credential_security() {
    let server = MockCnbServer::start().await;
    let env = TestEnv::new();
    env.seed_multihost_tokens();

    let tok_main = env.run_ok(&server.base_url(), &["auth", "token"]);
    assert_eq!(tok_main.stdout.trim(), "tok_cnb_primary");

    let tok_corp = env.run_ok(
        &server.base_url(),
        &["auth", "token", "-H", "corp.cnb.internal:8443"],
    );
    assert_eq!(tok_corp.stdout.trim(), "tok_corp_secondary");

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

    let saved_raw = fs::read_to_string(env.token_file()).unwrap();
    let saved_val: Value = serde_json::from_str(&saved_raw).unwrap();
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
        let mode = fs::metadata(env.token_file()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "~/.cnb/token must be chmod 0600");
    }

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

    env.write_token_store(&json!({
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
    }));

    let refreshed_tok = env.run_ok(&server.base_url(), &["auth", "token"]);
    assert_eq!(refreshed_tok.stdout.trim(), "tok_refreshed_e2e");
    assert!(
        server.last_request("POST", "/oauth2/token").await.is_some(),
        "expected OAuth2 refresh call to POST /oauth2/token"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_output_engine_json_jq_template_api_include_user_and_browse() {
    let server = MockCnbServer::start().await;
    let env = TestEnv::new();
    env.seed_multihost_tokens();
    let ep = server.base_url();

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

    let jq_out = env.run_ok(
        &ep,
        &["issue", "list", "-R", "acme/rocket", "-q", ".[0].title"],
    );
    assert_eq!(jq_out.stdout.trim(), "First rocket issue");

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

    let empty_comments = env.run_ok(
        &ep,
        &["issue", "comments", "42", "-R", "acme/rocket", "--json"],
    );
    assert_eq!(
        empty_comments.stdout_json(),
        json!([]),
        "empty comments --json must emit []"
    );

    // Ensure `--json FIELDS` (`num_args = 0..=1`) does not swallow positional `42`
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

    let bare_user = env.run_ok(&ep, &["user"]);
    assert!(
        bare_user.stdout.contains("octocat"),
        "bare `cnb user` should display current authenticated user, got:\n{}",
        bare_user.stdout
    );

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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_workspace_lifecycle_and_four_layer_image_reuse() {
    let server = MockCnbServer::start().await;
    let env = TestEnv::new();
    env.seed_multihost_tokens();
    let ep = server.base_url();

    let ws_json = env.run_ok(&ep, &["ws", "list", "--json"]).stdout_json();
    let ws_arr = ws_json
        .as_array()
        .or_else(|| ws_json.get("list").and_then(Value::as_array))
        .expect("workspace list --json should be array or WorkspaceListResult");
    assert_eq!(ws_arr.len(), 2);

    let ws_table = env.run_ok(&ep, &["ws", "list"]);
    assert!(ws_table.stdout.contains("cnb-ws-run-01"));
    assert!(ws_table.stdout.contains("acme/rocket"));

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
    let parsed_yaml: Value =
        serde_saphyr::from_str(yaml_str).expect("inline `.cnb.yml` config must be valid YAML");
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
    let _: Value = serde_saphyr::from_str(img_yaml).expect("image build config must be valid YAML");
    assert!(
        img_yaml.contains("docker.cnb.cool/acme/rocket/dev-env"),
        "image build YAML should target repo's dev-env registry image, got:\n{img_yaml}"
    );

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

    env.run_ok(&ep, &["ws", "delete", "cnb-ws-bak-02", "--force"]);
    assert!(
        server
            .last_request("POST", "/workspace/delete")
            .await
            .is_some(),
        "`cnb ws delete --force` must call POST /workspace/delete"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_status_npc_ai_and_mcp_stdio_server() {
    let server = MockCnbServer::start().await;
    let env = TestEnv::new();
    env.seed_multihost_tokens();
    let ep = server.base_url();

    let st_json = env.run_ok(&ep, &["status", "--json"]).stdout_json();
    let st_dump = serde_json::to_string(&st_json).unwrap();
    assert!(
        st_dump.contains("cnb-ws-run-01") && st_dump.contains("Optimize workspace cold start"),
        "`cnb status --json` must aggregate running workspaces and open user issues, got:\n{st_dump}"
    );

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

    exercise_mcp_ndjson(&env, &ep).await;
    exercise_mcp_content_length(&env, &ep).await;
}

async fn exercise_mcp_ndjson(env: &TestEnv, api_endpoint: &str) {
    let mut mcp = env.spawn_mcp(api_endpoint);

    mcp.send_ndjson(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "cnb-e2e", "version": "1.0.0" }
        }
    }))
    .await;
    let init_resp = mcp.recv().await;
    assert_eq!(init_resp["jsonrpc"], json!("2.0"));
    assert_eq!(init_resp["id"], json!(1));
    assert!(
        init_resp["result"]["capabilities"]["tools"].is_object(),
        "MCP initialize must advertise tools capability: {init_resp}"
    );

    mcp.send_ndjson(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    }))
    .await;

    mcp.send_ndjson(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list",
        "params": {}
    }))
    .await;
    let list_resp = mcp.recv().await;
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

    mcp.send_ndjson(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "cnb_guide",
            "arguments": { "query": "vscode" }
        }
    }))
    .await;
    let guide_resp = mcp.recv().await;
    assert_eq!(guide_resp["id"], json!(3));
    let guide_text = extract_mcp_text(&guide_resp);
    assert!(
        guide_text.to_ascii_lowercase().contains("vscode"),
        "cnb_guide response should mention vscode, got:\n{guide_text}"
    );

    mcp.send_ndjson(&json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {
            "name": "cnb_status",
            "arguments": { "cwd": path_str(&env.work_dir) }
        }
    }))
    .await;
    let status_resp = mcp.recv().await;
    assert_eq!(status_resp["id"], json!(4));
    let status_text = extract_mcp_text(&status_resp);
    assert!(
        status_text.contains("octocat") || status_text.contains("cnb.cool"),
        "cnb_status MCP tool should report authenticated account/host, got:\n{status_text}"
    );

    mcp.send_ndjson(&json!({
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
    }))
    .await;
    let ws_resp = mcp.recv().await;
    assert_eq!(ws_resp["id"], json!(5));
    let ws_text = extract_mcp_text(&ws_resp);
    assert!(
        ws_text.contains("cnb-ws-run-01"),
        "cnb_ws_list MCP tool should return workspace list containing cnb-ws-run-01, got:\n{ws_text}"
    );

    mcp.finish().await;
}

async fn exercise_mcp_content_length(env: &TestEnv, api_endpoint: &str) {
    let mut mcp = env.spawn_mcp(api_endpoint);

    mcp.send_content_length(&json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "lsp-framed-client", "version": "1.0" }
        }
    }))
    .await;

    let resp = mcp.recv().await;
    assert_eq!(resp["id"], json!(10));
    assert!(resp["result"]["serverInfo"].is_object());

    mcp.finish().await;
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_logged_out_modes_ide_launchers_labels_npc_obs_and_ai_audit() {
    let server = MockCnbServer::start().await;
    let env = TestEnv::new();
    let ep = server.base_url();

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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_ci_diagnostics_api_raw_binary_and_token_efficient_output() {
    let server = MockCnbServer::start().await;
    let env = TestEnv::new();
    env.seed_multihost_tokens();
    let ep = server.base_url();

    server.clear_requests().await;
    let failed_logs = env.run_ok(
        &ep,
        &[
            "run",
            "logs",
            "cnb-fail-501",
            "-R",
            "acme/rocket",
            "--failed",
        ],
    );
    assert!(
        failed_logs
            .stdout
            .contains("error[E0425]: cannot find value"),
        "expected compile failure log, got:\n{}",
        failed_logs.stdout
    );
    assert!(
        failed_logs
            .stdout
            .contains("fallback full pipeline log line"),
        "expected base64-decoded fallback log, got:\n{}",
        failed_logs.stdout
    );
    assert!(
        !server
            .requests()
            .await
            .iter()
            .any(|r| r.path.contains("stage-ok")),
        "passing stage log endpoint must not be requested under `--failed`"
    );

    let view_json = env
        .run_ok(
            &ep,
            &[
                "run",
                "view",
                "cnb-fail-501",
                "-R",
                "acme/rocket",
                "--log-failed",
                "--json",
            ],
        )
        .stdout_json();
    assert!(view_json["pipelines"].is_array());
    assert_eq!(view_json["logs"].as_array().unwrap().len(), 2);
    assert!(view_json.get("raw_pipelines").is_none());

    let pr_checks_text = env.run_ok(
        &ep,
        &["pr", "checks", "7", "-R", "acme/rocket", "--log-failed"],
    );
    assert!(pr_checks_text.stdout.contains("cnb-fail-501"));
    assert!(
        pr_checks_text
            .stdout
            .contains("error[E0425]: cannot find value")
    );
    assert!(
        pr_checks_text
            .stdout
            .contains("fallback full pipeline log line")
    );

    let pr_checks_json = env
        .run_ok(
            &ep,
            &[
                "pr",
                "checks",
                "7",
                "-R",
                "acme/rocket",
                "--log-failed",
                "--json",
            ],
        )
        .stdout_json();
    assert_eq!(pr_checks_json["statuses"][1]["sn"], json!("cnb-fail-501"));
    assert_eq!(pr_checks_json["failed_runs"].as_array().unwrap().len(), 1);
    assert_eq!(
        pr_checks_json["failed_runs"][0]["sn"],
        json!("cnb-fail-501")
    );
    assert!(
        !pr_checks_json["failed_runs"][0]["logs"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    server.clear_requests().await;
    let api_jq = env.run_ok(&ep, &["api", "/user", "-Q", "a=1", "-q", ".username"]);
    assert_eq!(api_jq.stdout.trim(), "octocat");
    let user_req = server.last_request("GET", "/user").await.unwrap();
    assert_eq!(user_req.query.get("a").map(String::as_str), Some("1"));

    let api_raw = env.run_ok(&ep, &["api", "/{repo}/-/git/raw/HEAD/README.md"]);
    assert_eq!(api_raw.stdout, "plain readme text\n");

    let img_path = env.root.join("arch.png");
    let img_str = path_str(&img_path);
    env.run_ok(
        &ep,
        &["api", "/-/imgs/issues/1/uuid/arch.png", "-o", &img_str],
    );
    assert_eq!(
        fs::read(&img_path).unwrap(),
        b"\x89PNG\r\n\x1a\n\x00\x01\x02\xff"
    );

    let tsv = env.run_ok(&ep, &["issue", "list", "-R", "acme/rocket"]);
    assert!(
        tsv.stdout.contains('\t'),
        "expected TSV output:\n{}",
        tsv.stdout
    );
    assert!(!tsv.stdout.contains('┌') && !tsv.stdout.contains('│'));

    let json_env_out = env
        .cmd(&ep)
        .env("CNB_FORMAT", "json")
        .args(["issue", "list", "-R", "acme/rocket"])
        .output()
        .unwrap();
    let json_env_res = CmdResult::from_output(&["issue", "list"], json_env_out);
    assert!(json_env_res.success(), "stderr: {}", json_env_res.stderr);
    let compact = json_env_res.stdout.trim();
    assert!(
        !compact.contains('\n'),
        "expected compact single-line JSON:\n{compact}"
    );
    let issues_val: Value = serde_json::from_str(compact).unwrap();
    assert_eq!(issues_val.as_array().unwrap().len(), 2);
    assert!(issues_val[0].get("closed_at").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_audit_remediation_regressions() {
    let server = MockCnbServer::start().await;
    let env = TestEnv::new();
    env.seed_multihost_tokens();
    let ep = server.base_url();

    // C1: `cnb release download` blocks path-traversal asset names before downloading or writing outside `-D`
    server.clear_requests().await;
    let dl_dir = env.root.join("downloads").join("nested");
    let dl_str = path_str(&dl_dir);
    let evil_dl = env.run_raw(
        &ep,
        &[
            "release",
            "download",
            "v9.9.9-evil",
            "-D",
            &dl_str,
            "-R",
            "acme/rocket",
            "--yes",
        ],
    );
    assert!(
        !evil_dl.success(),
        "expected path traversal asset rejection"
    );
    assert_eq!(evil_dl.code, Some(2));
    assert!(!env.root.join(".ssh/authorized_keys").exists());
    assert!(
        !server
            .requests()
            .await
            .iter()
            .any(|r| r.path.contains("/releases/download/")),
        "must reject malicious asset name before requesting asset bytes"
    );

    // C2 / H4: `cnb git-credential get` rejects `url=https://evil.com/...`, omitted `host`,
    // and `localhost.evil.com`, while allowing `cnb.cool:443`
    for bad_req in [
        "url=https://evil.com/foo/bar.git\n\n",
        "protocol=https\n\n",
        "protocol=http\nhost=localhost.evil.com\n\n",
    ] {
        let cred_res = env.run_with_stdin(&ep, &["git-credential", "get"], bad_req, &[]);
        assert!(
            !cred_res.success(),
            "expected git-credential rejection for:\n{bad_req}"
        );
        assert!(
            !cred_res.stdout.contains("password="),
            "git-credential leaked token on:\n{bad_req}\nstdout:\n{}",
            cred_res.stdout
        );
    }
    let port_443 = env.run_with_stdin(
        &ep,
        &["git-credential", "get"],
        "protocol=https\nhost=cnb.cool:443\n\n",
        &[],
    );
    assert!(port_443.success(), "stderr: {}", port_443.stderr);
    assert!(port_443.stdout.contains("password=tok_cnb_primary"));

    // C4 / H9: `CNB_FORMAT=json` preserves `auth token` and `browse -n` stdout;
    // `CNB_FORMAT=tsv` and `CNB_FORMAT=table` render deterministically even in pipes
    let tok_json_fmt = CmdResult::from_output(
        &["auth", "token"],
        env.cmd(&ep)
            .env("CNB_FORMAT", "json")
            .args(["auth", "token"])
            .output()
            .unwrap(),
    );
    assert!(tok_json_fmt.success());
    assert_eq!(tok_json_fmt.stdout.trim(), "tok_cnb_primary");

    let browse_json_fmt = CmdResult::from_output(
        &["browse", "-n"],
        env.cmd(&ep)
            .env("CNB_FORMAT", "json")
            .args(["browse", "-n"])
            .output()
            .unwrap(),
    );
    assert!(browse_json_fmt.success());
    assert_eq!(
        browse_json_fmt.stdout.trim(),
        "https://cnb.cool/acme/rocket"
    );

    let forced_tsv = CmdResult::from_output(
        &["issue", "list"],
        env.cmd(&ep)
            .env("CNB_FORMAT", "tsv")
            .args(["issue", "list", "-R", "acme/rocket"])
            .output()
            .unwrap(),
    );
    assert!(forced_tsv.success(), "stderr: {}", forced_tsv.stderr);
    assert!(forced_tsv.stdout.contains('\t'));
    assert!(!forced_tsv.stdout.contains('┌'));

    let forced_table = CmdResult::from_output(
        &["issue", "list"],
        env.cmd(&ep)
            .env("CNB_FORMAT", "table")
            .args(["issue", "list", "-R", "acme/rocket"])
            .output()
            .unwrap(),
    );
    assert!(forced_table.success(), "stderr: {}", forced_table.stderr);
    assert!(
        forced_table.stdout.contains('┌') && forced_table.stdout.contains('│'),
        "expected UTF-8 table borders under CNB_FORMAT=table, got:\n{}",
        forced_table.stdout
    );

    // H5: `--json` preserves positional arguments (`42`, `v0.1.0`, `cnb-1qa-123`, `/user`)
    // while keeping `--json number,title` field projection working
    let pr_pos_json = env
        .run_ok(&ep, &["pr", "view", "--json", "42"])
        .stdout_json();
    assert_eq!(pr_pos_json["number"], json!("42"));
    assert_eq!(pr_pos_json["title"], json!("Fix positional json"));

    let pr_fields_json = env
        .run_ok(&ep, &["pr", "view", "--json", "number,title", "42"])
        .stdout_json();
    assert_eq!(
        pr_fields_json,
        json!({ "number": "42", "title": "Fix positional json" })
    );

    let rel_pos_json = env
        .run_ok(&ep, &["release", "view", "--json", "v0.1.0"])
        .stdout_json();
    assert_eq!(rel_pos_json["tag_name"], json!("v0.1.0"));

    let run_pos_json = env
        .run_ok(&ep, &["run", "view", "--json", "cnb-1qa-123"])
        .stdout_json();
    assert_eq!(run_pos_json["status"], json!("success"));

    let api_pos_json = env.run_ok(&ep, &["api", "--json", "/user"]).stdout_json();
    assert_eq!(api_pos_json["username"], json!("octocat"));

    // H1: `cnb ws rebuild --dry-run` previews config without calling `POST /workspace/stop`
    server.clear_requests().await;
    let rebuild_dry = env.run_ok(
        &ep,
        &[
            "ws",
            "rebuild",
            "cnb-ws-run-01",
            "--cpus",
            "8",
            "--dry-run",
            "-R",
            "acme/rocket",
        ],
    );
    assert!(
        rebuild_dry.stdout.contains("cpus: 8") && rebuild_dry.stdout.contains("vscode"),
        "expected dry-run workspace YAML preview, got:\n{}",
        rebuild_dry.stdout
    );
    assert!(
        server
            .last_request("POST", "/workspace/stop")
            .await
            .is_none(),
        "ws rebuild --dry-run must never stop a live workspace"
    );

    // H10-H13: Base64 collision safety ("DEAD"), single `(pipeline)` fallback (no Kx duplication),
    // `/-/build/logs/<sn>` URL printing + round-trip, and `pr checks --log-failed` 404 + cross-repo resilience
    let b64_logs = env
        .run_ok(
            &ep,
            &[
                "run",
                "logs",
                "cnb-b64-502",
                "-R",
                "acme/rocket",
                "--failed",
                "--json",
            ],
        )
        .stdout_json();
    let log_arr = b64_logs["stages"].as_array().expect("stages array");
    assert_eq!(
        log_arr.len(),
        2,
        "expected 1 entry for word-pipe + 1 deduplicated fallback for multi-empty, got: {b64_logs}"
    );
    let dead_entry = log_arr
        .iter()
        .find(|item| item["pipeline"] == "word-pipe")
        .expect("word-pipe log");
    assert_eq!(dead_entry["stage"], json!("(pipeline)"));
    assert_eq!(dead_entry["log"], json!("DEAD\n"));
    let dedup_count = log_arr
        .iter()
        .filter(|item| item["pipeline"] == "multi-empty")
        .count();
    assert_eq!(dedup_count, 1);

    let run_view_human = env.run_ok(&ep, &["run", "view", "cnb-fail-501", "-R", "acme/rocket"]);
    let canonical_log_url = "https://cnb.cool/acme/rocket/-/build/logs/cnb-fail-501";
    assert!(
        run_view_human.stdout.contains(canonical_log_url),
        "expected canonical `/-/build/logs/` URL, got:\n{}",
        run_view_human.stdout
    );
    let run_view_from_url = env
        .run_ok(
            &ep,
            &[
                "run",
                "view",
                canonical_log_url,
                "-R",
                "acme/rocket",
                "--json",
            ],
        )
        .stdout_json();
    assert_eq!(run_view_from_url["sn"], json!("cnb-fail-501"));

    let pr88_human = env.run_ok(
        &ep,
        &["pr", "checks", "88", "-R", "acme/rocket", "--log-failed"],
    );
    assert!(pr88_human.stdout.contains("cnb-gone-404"));
    assert!(pr88_human.stdout.contains("fork check failure detail"));

    let pr88_json = env
        .run_ok(
            &ep,
            &[
                "pr",
                "checks",
                "88",
                "-R",
                "acme/rocket",
                "--log-failed",
                "--json",
            ],
        )
        .stdout_json();
    assert_eq!(pr88_json["failed_runs"].as_array().unwrap().len(), 2);

    // H7 / M3: `cnb api` preserves dotted owner, strips loopback URL host, preserves duplicate `-Q` keys,
    // and leaves pre-existing `-o` file untouched on HTTP 404
    let dotted_pr = env.run_ok(
        &ep,
        &["api", "acme.corp/rocket/-/pulls", "-q", ".[0].number"],
    );
    assert_eq!(dotted_pr.stdout.trim(), "9");

    let full_loopback_url = format!("{ep}/user");
    let loopback_api = env.run_ok(&ep, &["api", &full_loopback_url, "-q", ".username"]);
    assert_eq!(loopback_api.stdout.trim(), "octocat");

    server.clear_requests().await;
    env.run_ok(
        &ep,
        &[
            "api",
            "/user",
            "-Q",
            "label=bug",
            "-Q",
            "label=security",
            "-q",
            ".username",
        ],
    );
    let dup_req = server.last_request("GET", "/user").await.unwrap();
    assert_eq!(
        dup_req.query_pairs,
        vec![
            ("label".to_string(), "bug".to_string()),
            ("label".to_string(), "security".to_string())
        ]
    );

    let keep_file = env.root.join("keep.txt");
    fs::write(&keep_file, "preserve-me").unwrap();
    let keep_str = path_str(&keep_file);
    let api_404 = env.run_raw(&ep, &["api", "/definitely-missing-404", "-o", &keep_str]);
    assert!(!api_404.success());
    assert_eq!(fs::read_to_string(&keep_file).unwrap(), "preserve-me");
}
