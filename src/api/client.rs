//! Thin HTTP client for the CNB OpenAPI.
//!
//! Responsibilities:
//! * Attach `Authorization: Bearer <token>` and a stable `User-Agent`.
//! * Translate non-2xx responses into [`Error::Api`] using `{"errcode","errmsg"}`.
//! * Expose typed GET/POST/PATCH/PUT/DELETE plus raw access for `cnb api`.
//! * Transparently paginate list endpoints accepting `page`/`page_size`.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderName, HeaderValue, USER_AGENT};
use reqwest::{Client as HttpClient, Method, RequestBuilder, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::{ApiErrorShape, Error, Result};

/// Default page size used when walking paginated endpoints.
pub const DEFAULT_PAGE_SIZE: u32 = 100;
const MAX_PAGES: u32 = 500;
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct Client {
    http: HttpClient,
    endpoint: String,
    token: Option<String>,
    debug: bool,
}

impl Client {
    pub fn new(endpoint: impl Into<String>, token: Option<String>, debug: bool) -> Result<Self> {
        let endpoint = endpoint.into().trim_end_matches('/').to_string();
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        headers.insert(
            USER_AGENT,
            HeaderValue::from_static(concat!("cnb-cli/", env!("CARGO_PKG_VERSION"))),
        );
        let http = HttpClient::builder()
            .default_headers(headers)
            .timeout(DEFAULT_TIMEOUT)
            .connect_timeout(Duration::from_secs(15))
            .gzip(true)
            .build()
            .map_err(|err| Error::Network {
                message: "could not build http client".into(),
                detail: err.to_string(),
            })?;
        Ok(Self {
            http,
            endpoint,
            token,
            debug,
        })
    }

    /// Absolute URL for an API path such as `/user` or `/{repo}/-/pulls`.
    pub fn url(&self, path: &str) -> String {
        let path = path.trim_start_matches('/');
        format!("{}/{path}", self.endpoint)
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        let url = self.url(path);
        let mut req = self.http.request(method.clone(), &url);
        if let Some(token) = &self.token
            && let Ok(val) = HeaderValue::from_str(&format!("Bearer {token}"))
        {
            // Tokens with control characters are omitted so the server responds 401
            req = req.header(AUTHORIZATION, val);
        }
        if self.debug {
            eprintln!("[debug] -> {method} {url}");
        }
        req
    }

    /// Build a request with explicit method, query parameters, and headers for `cnb api`.
    pub async fn raw_request(
        &self,
        method: &str,
        url: &str,
        query: &[(String, String)],
        headers: &BTreeMap<String, String>,
    ) -> Result<RequestBuilder> {
        let m = method.parse::<Method>().map_err(|_| Error::Usage {
            message: format!("unsupported HTTP method \"{method}\""),
        })?;
        let target = if url.starts_with("http://") || url.starts_with("https://") {
            url.to_string()
        } else {
            self.url(url)
        };
        let mut req = self.http.request(m.clone(), &target);
        if !query.is_empty() {
            req = req.query(query);
        }
        if let Some(token) = &self.token
            && let Ok(val) = HeaderValue::from_str(&format!("Bearer {token}"))
        {
            req = req.header(AUTHORIZATION, val);
        }
        if !headers.keys().any(|k| k.eq_ignore_ascii_case("accept")) {
            // Override the default JSON-only Accept header so `cnb api` works with text and binary endpoints
            req = req.header(
                ACCEPT,
                HeaderValue::from_static(
                    "application/vnd.cnb.api+json, application/json;q=0.9, */*;q=0.8",
                ),
            );
        }
        for (key, value) in headers {
            let name = HeaderName::from_bytes(key.as_bytes()).map_err(|err| Error::Usage {
                message: format!("invalid HTTP header name \"{key}\": {err}"),
            })?;
            let val = HeaderValue::from_str(value.trim()).map_err(|err| Error::Usage {
                message: format!("invalid value for HTTP header \"{key}\": {err}"),
            })?;
            req = req.header(name, val);
        }
        if self.debug {
            eprintln!("[debug] -> {m} {target}");
        }
        Ok(req)
    }

    pub async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T> {
        let req = self.request(Method::GET, path).query(&collect_query(query));
        self.send_json(req, path).await
    }

    pub async fn post<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        let req = self.request(Method::POST, path).json(body);
        self.send_json(req, path).await
    }

    pub async fn post_empty<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let req = self.request(Method::POST, path);
        self.send_json(req, path).await
    }

    pub async fn patch<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        let req = self.request(Method::PATCH, path).json(body);
        self.send_json(req, path).await
    }

    pub async fn put<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        let req = self.request(Method::PUT, path).json(body);
        self.send_json(req, path).await
    }

    pub async fn delete<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let req = self.request(Method::DELETE, path);
        self.send_json(req, path).await
    }

    /// Send a `DELETE` request and discard the body.
    pub async fn delete_empty(&self, path: &str) -> Result<()> {
        let req = self.request(Method::DELETE, path);
        let resp = self.send(req, path).await?;
        drop(resp);
        Ok(())
    }

    /// Send a `DELETE` request with a JSON body (used for assignee/reviewer removal).
    pub async fn delete_with_body<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        let req = self.request(Method::DELETE, path).json(body);
        self.send_json(req, path).await
    }

    /// Fetch raw response bytes.
    pub async fn get_bytes(&self, path: &str, query: &[(&str, String)]) -> Result<Vec<u8>> {
        let req = self.request(Method::GET, path).query(&collect_query(query));
        let resp = self.send(req, path).await?;
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|err| Error::Network {
                message: "could not read response body".into(),
                detail: err.to_string(),
            })
    }

    /// Fetch response body as text while accepting JSON and plain-text payloads
    pub async fn get_text(&self, path: &str, query: &[(&str, String)]) -> Result<String> {
        let req = self
            .request(Method::GET, path)
            .header(
                ACCEPT,
                HeaderValue::from_static(
                    "application/vnd.cnb.api+json, application/json;q=0.9, text/plain;q=0.8, */*;q=0.7",
                ),
            )
            .query(&collect_query(query));
        let resp = self.send(req, path).await?;
        resp.text().await.map_err(|err| Error::Network {
            message: "could not read response body".into(),
            detail: err.to_string(),
        })
    }

    /// Walk a paginated endpoint until a short page, `limit`, or `MAX_PAGES`.
    ///
    /// `base_query` must not already contain `page`/`page_size`.
    pub async fn paginate<T: DeserializeOwned>(
        &self,
        path: &str,
        base_query: &[(&str, String)],
        limit: Option<usize>,
    ) -> Result<Vec<T>> {
        let mut out = Vec::new();
        let page_size = DEFAULT_PAGE_SIZE;
        let mut page = 1u32;
        loop {
            let mut query = base_query.to_vec();
            query.push(("page", page.to_string()));
            query.push(("page_size", page_size.to_string()));

            let batch: Vec<T> = self.get(path, &query).await?;
            let got = batch.len();
            out.extend(batch);

            if let Some(limit) = limit
                && out.len() >= limit
            {
                out.truncate(limit);
                return Ok(out);
            }
            if got < page_size as usize {
                return Ok(out);
            }
            page += 1;
            if page > MAX_PAGES {
                return Ok(out);
            }
        }
    }

    async fn send(&self, req: RequestBuilder, path: &str) -> Result<Response> {
        let resp = req.send().await.map_err(|err| {
            let msg = if err.is_timeout() {
                "request timed out"
            } else if err.is_connect() {
                "could not connect to the CNB API"
            } else {
                "request failed"
            };
            Error::Network {
                message: msg.into(),
                detail: err.to_string(),
            }
        })?;
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let url = self.url(path);
        let body = resp.text().await.unwrap_or_default();
        Err(error_from_body(status.as_u16(), &body, Some(url)))
    }

    async fn send_json<T: DeserializeOwned>(&self, req: RequestBuilder, path: &str) -> Result<T> {
        let resp = self.send(req, path).await?;
        let text = resp.text().await.map_err(|err| Error::Network {
            message: "could not read response body".into(),
            detail: err.to_string(),
        })?;
        if text.trim().is_empty() {
            // 201 Created responses frequently carry no body
            return serde_json::from_str("null").map_err(|err| Error::Decode {
                what: path.to_string(),
                message: err.to_string(),
            });
        }
        serde_json::from_str(&text).map_err(|err| Error::Decode {
            what: format!("{path} (first 200 bytes: {})", truncate(&text, 200)),
            message: err.to_string(),
        })
    }
}

/// Build the query vector for `reqwest`, dropping empty values.
pub fn collect_query(query: &[(&str, String)]) -> Vec<(String, String)> {
    query
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| ((*k).to_string(), v.clone()))
        .collect()
}

/// Convenience macro for building optional query parameters.
#[macro_export]
macro_rules! query {
    ($($k:expr => $v:expr),* $(,)?) => {{
        let mut pairs: Vec<(&str, String)> = Vec::new();
        $(
            if let Some(value) = $v {
                pairs.push(($k, value.to_string()));
            }
        )*
        pairs
    }};
}

/// Turn an HTTP error body into a structured [`Error::Api`].
pub fn error_from_body(status: u16, body: &str, url: Option<String>) -> Error {
    let mut message = String::new();
    let mut code = None;
    if let Ok(shape) = serde_json::from_str::<ApiErrorShape>(body) {
        code = shape.code_i64();
        if let Some(msg) = shape.errmsg.filter(|m| !m.trim().is_empty()) {
            message = msg;
        }
    }
    if message.is_empty()
        && let Ok(value) = serde_json::from_str::<Value>(body)
        && let Some(msg) = value
            .get("message")
            .or_else(|| value.get("error_description"))
            .and_then(Value::as_str)
    {
        message = msg.to_string();
    }
    if message.is_empty() {
        message = match status {
            400 => "bad request",
            401 => "unauthorized",
            403 => "forbidden",
            404 => "not found",
            429 => "rate limited",
            500..=599 => "server error",
            _ => "request failed",
        }
        .to_string();
    }
    Error::Api {
        status,
        code,
        message,
        url,
    }
}

/// Truncate `s` to at most `max` Unicode scalar values, appending `…` when cut.
pub fn truncate(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        None => s.to_string(),
        Some((idx, _)) => format!("{}…", &s[..idx]),
    }
}

/// Query params as a map with empty values dropped.
#[cfg_attr(not(test), allow(dead_code))]
pub fn query_map(pairs: &[(&str, String)]) -> HashMap<String, String> {
    collect_query(pairs).into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_query_values_are_dropped() {
        let pairs = vec![("state", "open".into()), ("label", String::new())];
        let map = query_map(&pairs);
        assert_eq!(map.len(), 1);
        assert_eq!(map["state"], "open");
    }

    #[test]
    fn error_body_prefers_errmsg() {
        let e = error_from_body(403, r#"{"errcode":16,"errmsg":"nope"}"#, None);
        match e {
            Error::Api {
                status,
                code,
                message,
                ..
            } => {
                assert_eq!(status, 403);
                assert_eq!(code, Some(16));
                assert_eq!(message, "nope");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn error_body_falls_back_to_status_text() {
        let e = error_from_body(500, "<html>oops</html>", None);
        match e {
            Error::Api {
                status, message, ..
            } => {
                assert_eq!(status, 500);
                assert_eq!(message, "server error");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn errcode_may_be_a_string() {
        let e = error_from_body(401, r#"{"errcode":"16","errmsg":"no"}"#, None);
        assert!(matches!(e, Error::Api { code: Some(16), .. }));
    }

    #[test]
    fn urls_are_joined_without_duplicate_slashes() {
        let c = Client::new("https://api.cnb.cool/", None, false).unwrap();
        assert_eq!(c.url("/user"), "https://api.cnb.cool/user");
        assert_eq!(c.url("user"), "https://api.cnb.cool/user");
    }

    #[test]
    fn truncate_respects_unicode_boundaries() {
        assert_eq!(truncate("hello", 5), "hello");
        assert_eq!(truncate("hello world", 5), "hello…");
        assert_eq!(truncate("你好世界", 2), "你好…");
        assert_eq!(truncate("", 0), "");
        assert_eq!(truncate("a", 0), "…");
    }

    #[tokio::test]
    async fn raw_request_rejects_invalid_header_values() {
        let c = Client::new("https://api.cnb.cool", None, false).unwrap();
        let mut bad_headers = BTreeMap::new();
        bad_headers.insert("X-Bad".to_string(), "line1\nline2".to_string());
        let err = c
            .raw_request("GET", "/user", &[], &bad_headers)
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Usage { .. }));
    }
}
