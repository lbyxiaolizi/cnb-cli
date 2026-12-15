//! Thin HTTP client for the CNB OpenAPI.
//!
//! Responsibilities:
//! * attach `Authorization: Bearer <token>` and a stable `User-Agent`
//! * translate non-2xx responses into [`crate::error::Error::Api`] using the
//!   platform's `{"errcode","errmsg"}` envelope when present
//! * expose typed GET/POST/PATCH/PUT/DELETE plus raw access for `cnb api`
//! * transparently paginate list endpoints that accept `page`/`page_size`
//!
//! The client owns no credentials: [`crate::auth::Auth`] resolves a token and
//! hands it over, so the client stays testable and free of filesystem access.

use std::collections::HashMap;
use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue, USER_AGENT};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::error::{ApiErrorShape, Error, Result};

/// Default page size used when walking paginated endpoints.
pub const DEFAULT_PAGE_SIZE: u32 = 100;
/// Hard ceiling so a buggy `total` can never loop forever.
const MAX_PAGES: u32 = 500;

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct Client {
    http: reqwest::Client,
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
        let http = reqwest::Client::builder()
            .default_headers(headers)
            .timeout(DEFAULT_TIMEOUT)
            .connect_timeout(Duration::from_secs(15))
            .gzip(true)
            .build()
            .map_err(|e| Error::Network {
                message: "could not build http client".into(),
                source: e.to_string(),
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

    // -- request builders ---------------------------------------------------

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let url = self.url(path);
        let mut req = self.http.request(method.clone(), &url);
        if let Some(token) = &self.token {
            match HeaderValue::from_str(&format!("Bearer {token}")) {
                Ok(v) => req = req.header(AUTHORIZATION, v),
                Err(_) => {
                    // A token with control characters cannot be sent; let the
                    // request go unauthenticated so the server says 401 rather
                    // than us emitting a confusing local error.
                }
            }
        }
        if self.debug {
            eprintln!("[debug] -> {method} {url}");
        }
        req
    }

    // -- typed verbs --------------------------------------------------------
    /// Build an unauthenticated-by-default request with explicit headers.
    ///
    /// Used by `cnb api`, which must be able to set arbitrary headers and
    /// methods. Authentication headers are still applied when a token is set.
    pub async fn raw_request(
        &self,
        method: &str,
        url: &str,
        query: &[(String, String)],
        headers: &std::collections::BTreeMap<String, String>,
    ) -> Result<reqwest::RequestBuilder> {
        let m = method
            .parse::<reqwest::Method>()
            .map_err(|_| Error::Usage {
                message: format!("unsupported HTTP method \"{method}\""),
            })?;
        // Accept absolute URLs too: `cnb api https://api.cnb.cool/user`.
        let target = if url.starts_with("http://") || url.starts_with("https://") {
            url.to_string()
        } else {
            self.url(url)
        };
        let mut req = self.http.request(m.clone(), &target);
        if !query.is_empty() {
            req = req.query(query);
        }
        if let Some(token) = &self.token {
            if let Ok(v) = HeaderValue::from_str(&format!("Bearer {token}")) {
                req = req.header(AUTHORIZATION, v);
            }
        }
        for (key, value) in headers {
            if let Ok(v) = HeaderValue::from_str(value) {
                req = req.header(key.as_str(), v);
            }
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
        let req = self
            .request(reqwest::Method::GET, path)
            .query(&collect_query(query));
        self.send_json(req, path).await
    }

    pub async fn post<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        let req = self.request(reqwest::Method::POST, path).json(body);
        self.send_json(req, path).await
    }

    pub async fn post_empty<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let req = self.request(reqwest::Method::POST, path);
        self.send_json(req, path).await
    }

    pub async fn patch<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        let req = self.request(reqwest::Method::PATCH, path).json(body);
        self.send_json(req, path).await
    }

    pub async fn put<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        let req = self.request(reqwest::Method::PUT, path).json(body);
        self.send_json(req, path).await
    }

    pub async fn delete<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let req = self.request(reqwest::Method::DELETE, path);
        self.send_json(req, path).await
    }

    /// Send and decode, discarding the body. Use when only the status matters.
    pub async fn delete_empty(&self, path: &str) -> Result<()> {
        let req = self.request(reqwest::Method::DELETE, path);
        let resp = self.send(req, path).await?;
        drop(resp);
        Ok(())
    }

    /// Send a request with a caller-supplied delete body (CNB uses bodies on
    /// `DELETE` for assignee/reviewer removal).
    pub async fn delete_with_body<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        let req = self.request(reqwest::Method::DELETE, path).json(body);
        self.send_json(req, path).await
    }

    /// Fetch raw bytes, e.g. repository archives or file downloads.
    pub async fn get_bytes(&self, path: &str, query: &[(&str, String)]) -> Result<Vec<u8>> {
        let req = self
            .request(reqwest::Method::GET, path)
            .query(&collect_query(query));
        let resp = self.send(req, path).await?;
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| Error::Network {
                message: "could not read response body".into(),
                source: e.to_string(),
            })
    }

    // -- pagination ---------------------------------------------------------

    /// Walk a paginated endpoint until it returns fewer than `page_size`
    /// items. CNB list endpoints take `page`/`page_size` and expose no total
    /// count in most responses, so a short page is the stop condition.
    ///
    /// `base_query` must not already contain `page`/`page_size`.
    pub async fn paginate<T: DeserializeOwned>(
        &self,
        path: &str,
        base_query: &[(&str, String)],
        limit: Option<usize>,
    ) -> Result<Vec<T>> {
        let mut out: Vec<T> = Vec::new();
        let page_size = DEFAULT_PAGE_SIZE;
        let mut page = 1u32;
        loop {
            let mut query: Vec<(&str, String)> = base_query.to_vec();
            query.push(("page", page.to_string()));
            query.push(("page_size", page_size.to_string()));

            let batch: Vec<T> = self.get(path, &query).await?;
            let got = batch.len();
            out.extend(batch);

            if let Some(limit) = limit {
                if out.len() >= limit {
                    out.truncate(limit);
                    return Ok(out);
                }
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

    // -- transport ----------------------------------------------------------

    async fn send(&self, req: reqwest::RequestBuilder, path: &str) -> Result<reqwest::Response> {
        let resp = req.send().await.map_err(|e| {
            let msg = if e.is_timeout() {
                "request timed out"
            } else if e.is_connect() {
                "could not connect to the CNB API"
            } else {
                "request failed"
            };
            Error::Network {
                message: msg.into(),
                source: e.to_string(),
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

    async fn send_json<T: DeserializeOwned>(
        &self,
        req: reqwest::RequestBuilder,
        path: &str,
    ) -> Result<T> {
        // Clone before consuming so retry/send can own the builder.
        let resp = self.send(req, path).await?;
        let text = resp.text().await.map_err(|e| Error::Network {
            message: "could not read response body".into(),
            source: e.to_string(),
        })?;
        if text.trim().is_empty() {
            // 201 Created responses frequently carry no body.
            return serde_json::from_str("null").map_err(|e| Error::Decode {
                what: path.to_string(),
                message: e.to_string(),
            });
        }
        serde_json::from_str(&text).map_err(|e| Error::Decode {
            what: format!("{path} (first 200 bytes: {})", truncate(&text, 200)),
            message: e.to_string(),
        })
    }
}

/// Build the query slice for `reqwest`, dropping empty values so we do not
/// send `?foo=` for flags the user left unset.
pub fn collect_query(query: &[(&str, String)]) -> Vec<(String, String)> {
    query
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| ((*k).to_string(), v.clone()))
        .collect()
}

/// Convenience for the common "optional flag → query param" case.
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

/// Turn an error body into a structured [`Error::Api`].
pub fn error_from_body(status: u16, body: &str, url: Option<String>) -> Error {
    let mut message = String::new();
    let mut code = None;
    if let Ok(shape) = serde_json::from_str::<ApiErrorShape>(body) {
        code = shape.code_i64();
        if let Some(msg) = shape.errmsg {
            if !msg.trim().is_empty() {
                message = msg;
            }
        }
    }
    if message.is_empty() {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(body) {
            if let Some(msg) = value.get("message").and_then(|m| m.as_str()) {
                message = msg.to_string();
            } else if let Some(msg) = value.get("error_description").and_then(|m| m.as_str()) {
                message = msg.to_string();
            }
        }
    }
    if message.is_empty() {
        message = match status {
            400 => "bad request".to_string(),
            401 => "unauthorized".to_string(),
            403 => "forbidden".to_string(),
            404 => "not found".to_string(),
            429 => "rate limited".to_string(),
            500..=599 => "server error".to_string(),
            _ => "request failed".to_string(),
        };
    }
    Error::Api {
        status,
        code,
        message,
        url,
    }
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let head: String = s.chars().take(max).collect();
    format!("{head}…")
}
/// Query params as a map with empty values dropped.
///
/// Commands build query slices of `(&str, String)`; this is the form
/// assertions (and `reqwest`) want.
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
}
