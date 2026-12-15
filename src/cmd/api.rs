//! `cnb api` — make an authenticated request to any CNB endpoint.
//!
//! The escape hatch for endpoints this CLI does not wrap yet:
//!
//! ```text
//! cnb api user
//! cnb api repos/cnb/cnb-cli/-/pulls --paginate
//! cnb api -X POST repos/cnb/cnb-cli/-/issues -F title=Bug
//! ```

use std::collections::BTreeMap;

use clap::{Args, ValueEnum};

use crate::context::Context;
use crate::error::{Error, Result};

#[derive(Debug, Args)]
pub struct ApiArgs {
    /// The endpoint path, e.g. `user` or `repos/OWNER/REPO/-/pulls`
    #[arg(value_name = "ENDPOINT")]
    pub endpoint: String,

    /// HTTP method
    #[arg(short = 'X', long, default_value = "GET")]
    pub method: HttpMethod,

    /// Add a typed parameter as key=value
    #[arg(short = 'F', long, value_name = "KEY=VALUE")]
    pub field: Vec<String>,

    /// Add a raw string parameter as key=value
    #[arg(short = 'f', long, value_name = "KEY=VALUE")]
    pub raw_field: Vec<String>,

    /// Add a HTTP request header
    #[arg(short = 'H', long, value_name = "KEY:VALUE")]
    pub header: Vec<String>,

    /// Add a querystring parameter
    #[arg(short = 'q', long, value_name = "KEY=VALUE")]
    pub query: Vec<String>,

    /// Number of items to fetch with pagination
    #[arg(long, value_name = "N")]
    pub limit: Option<usize>,

    /// Make additional requests until no more pages remain
    #[arg(long)]
    pub paginate: bool,

    /// Number of seconds to wait between paged requests
    #[arg(long, default_value = "0")]
    pub sleep: u64,

    /// Select specific fields from the response
    #[arg(long, value_name = "FIELDS", value_delimiter = ',', num_args = 0..=1)]
    pub json: Option<Vec<String>>,

    /// Filter JSON output using a jq expression
    #[arg(long, value_name = "EXPR")]
    pub jq: Option<String>,

    /// Format output using a Go template
    #[arg(short = 't', long)]
    pub template: Option<String>,

    /// Include HTTP response status line and headers in the output
    #[arg(short = 'i', long)]
    pub include: bool,

    /// Do not print the response body
    #[arg(long)]
    pub silent: bool,
}

/// HTTP method. Both `GET` and `get` are accepted: every other CLI spells the
/// method uppercase, so rejecting that would be a papercut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HttpMethod {
    #[value(name = "GET", alias = "get")]
    Get,
    #[value(name = "POST", alias = "post")]
    Post,
    #[value(name = "PUT", alias = "put")]
    Put,
    #[value(name = "PATCH", alias = "patch")]
    Patch,
    #[value(name = "DELETE", alias = "delete")]
    Delete,
    #[value(name = "HEAD", alias = "head")]
    Head,
}

impl HttpMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            HttpMethod::Get => "GET",
            HttpMethod::Post => "POST",
            HttpMethod::Put => "PUT",
            HttpMethod::Patch => "PATCH",
            HttpMethod::Delete => "DELETE",
            HttpMethod::Head => "HEAD",
        }
    }
}

/// Normalise a user-supplied endpoint into an API path.
///
/// Accepts `user`, `/user`, a full `https://api.cnb.cool/user` URL, and
/// (for convenience) a bare `cnb.cool/owner/repo` URL.
pub fn normalize_endpoint(input: &str) -> String {
    let s = input.trim();
    let s = s
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    // Drop a leading host so `api.cnb.cool/user` and `cnb.cool/user` both work.
    let s = match s.split_once('/') {
        Some((host, rest)) if host.contains('.') && !rest.is_empty() => rest,
        _ => s,
    };
    format!("/{}", s.trim_start_matches('/'))
}

/// Turn `key=value` strings into an ordered map.
pub fn parse_key_values(items: &[String], separator: char) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for item in items {
        let (key, value) = item.split_once(separator).ok_or_else(|| Error::Usage {
            message: format!("invalid argument \"{item}\": expected KEY{separator}VALUE"),
        })?;
        let key = key.trim();
        if key.is_empty() {
            return Err(Error::Usage {
                message: format!("invalid argument \"{item}\": key is empty"),
            });
        }
        out.insert(key.to_string(), value.to_string());
    }
    Ok(out)
}

/// Build a JSON body from `--field` (typed) and `--raw-field` (raw) pairs.
///
/// Typed values are decoded as JSON when possible and kept as strings
/// otherwise, matching `gh api`.
pub fn build_body(fields: &[String], raw_fields: &[String]) -> Result<Option<serde_json::Value>> {
    let typed = parse_key_values(fields, '=')?;
    let raw = parse_key_values(raw_fields, '=')?;
    if typed.is_empty() && raw.is_empty() {
        return Ok(None);
    }
    let mut map = serde_json::Map::new();
    for (key, value) in raw {
        map.insert(key, serde_json::Value::String(value));
    }
    for (key, value) in typed {
        let parsed = match serde_json::from_str::<serde_json::Value>(&value) {
            Ok(v) => v,
            Err(_) => serde_json::Value::String(value),
        };
        map.insert(key, parsed);
    }
    Ok(Some(serde_json::Value::Object(map)))
}

pub async fn run(args: &ApiArgs, ctx: &Context) -> Result<()> {
    let path = normalize_endpoint(&args.endpoint);
    let query: Vec<(String, String)> = parse_key_values(&args.query, '=')?.into_iter().collect();
    let headers = parse_key_values(&args.header, ':')?;
    let body = build_body(&args.field, &args.raw_field)?;

    if args.paginate || args.limit.is_some() {
        let mut all = Vec::new();
        let mut page = 1usize;
        loop {
            let mut paged_query = query.clone();
            paged_query.push(("page".to_string(), page.to_string()));
            paged_query.push(("page_size".to_string(), "100".to_string()));
            let page_value =
                request(&path, args, ctx, &paged_query, &headers, body.as_ref()).await?;
            let items = match page_value {
                serde_json::Value::Array(items) => items,
                other => vec![other],
            };
            let count = items.len();
            all.extend(items);
            if let Some(limit) = args.limit {
                if all.len() >= limit {
                    all.truncate(limit);
                    break;
                }
            }
            if count < 100 {
                break;
            }
            page += 1;
            if args.sleep > 0 {
                tokio::time::sleep(std::time::Duration::from_secs(args.sleep)).await;
            }
        }
        return print_value(ctx, args, &serde_json::Value::Array(all));
    }

    let value = request(&path, args, ctx, &query, &headers, body.as_ref()).await?;
    print_value(ctx, args, &value)
}

/// Issue one request and decode whatever comes back as JSON.
async fn request(
    path: &str,
    args: &ApiArgs,
    ctx: &Context,
    query: &[(String, String)],
    headers: &BTreeMap<String, String>,
    body: Option<&serde_json::Value>,
) -> Result<serde_json::Value> {
    let method = args.method.as_str();
    let url = ctx.client.url(path);
    let mut req = ctx
        .client
        .raw_request(method, &url, query, headers)
        .await
        .map_err(map_request_error)?;

    if let Some(body) = body {
        req = req.json(body);
    }

    let response = req.send().await.map_err(map_request_error)?;
    let status = response.status();
    if args.include {
        print!(
            "{}",
            format_include_headers(response.version(), status, response.headers())
        );
    }
    let text = response.text().await.map_err(map_request_error)?;

    if !status.is_success() {
        return Err(crate::api::client::error_from_body(
            status.as_u16(),
            &text,
            Some(url),
        ));
    }
    if args.silent || text.trim().is_empty() {
        return Ok(serde_json::Value::Null);
    }
    serde_json::from_str(&text).map_err(|e| Error::Decode {
        what: format!("response from {path}"),
        message: format!(
            "{e} (not JSON: {})",
            crate::api::client::truncate(&text, 120)
        ),
    })
}

/// Format HTTP status line and response headers for `-i / --include`.
pub fn format_include_headers(
    version: reqwest::Version,
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
) -> String {
    let proto = match version {
        reqwest::Version::HTTP_09 => "HTTP/0.9",
        reqwest::Version::HTTP_10 => "HTTP/1.0",
        reqwest::Version::HTTP_11 => "HTTP/1.1",
        reqwest::Version::HTTP_2 => "HTTP/2.0",
        reqwest::Version::HTTP_3 => "HTTP/3.0",
        _ => "HTTP/1.1",
    };
    let mut out = format!("{proto} {status}\n");
    for (name, value) in headers {
        out.push_str(name.as_str());
        out.push_str(": ");
        out.push_str(&String::from_utf8_lossy(value.as_bytes()));
        out.push('\n');
    }
    out.push('\n');
    out
}

fn map_request_error(e: impl std::fmt::Display) -> Error {
    Error::Network {
        message: "request failed".into(),
        source: e.to_string(),
    }
}

fn print_value(ctx: &Context, args: &ApiArgs, value: &serde_json::Value) -> Result<()> {
    if args.silent {
        return Ok(());
    }
    let fields = args.json.clone().unwrap_or_default();
    let projected = if fields.is_empty() {
        value.clone()
    } else {
        crate::output::project_fields(value, &fields)?
    };
    if let Some(template) = &args.template {
        let rendered = crate::output::Template::new(template)
            .with_color(ctx.out.color())
            .render(&projected)?;
        println!("{rendered}");
        return Ok(());
    }
    if let Some(expr) = args.jq.as_deref().or_else(|| ctx.out.jq()) {
        let filtered = crate::output::eval_jq(expr, &projected)?;
        if !filtered.is_empty() {
            println!("{filtered}");
        }
        return Ok(());
    }
    println!("{}", serde_json::to_string_pretty(&projected)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_forms_are_normalized() {
        assert_eq!(normalize_endpoint("user"), "/user");
        assert_eq!(normalize_endpoint("/user"), "/user");
        assert_eq!(normalize_endpoint("https://api.cnb.cool/user"), "/user");
        assert_eq!(
            normalize_endpoint("api.cnb.cool/repos/cnb/cnb-cli/-/pulls"),
            "/repos/cnb/cnb-cli/-/pulls"
        );
        assert_eq!(normalize_endpoint("  /user  "), "/user");
    }

    #[test]
    fn key_value_parsing_requires_the_separator() {
        let got = parse_key_values(&["a=b".into(), "c=d".into()], '=').unwrap();
        assert_eq!(got["a"], "b");
        assert_eq!(got["c"], "d");
        assert!(parse_key_values(&["nope".into()], '=').is_err());
    }

    #[test]
    fn headers_split_on_colon() {
        let got = parse_key_values(&["Accept: application/json".into()], ':').unwrap();
        assert_eq!(got["Accept"], " application/json");
    }

    #[test]
    fn query_values_may_contain_the_separator() {
        let got = parse_key_values(&["url=https://x.dev/a=b".into()], '=').unwrap();
        assert_eq!(got["url"], "https://x.dev/a=b");
    }

    #[test]
    fn typed_fields_become_json_values() {
        let body = build_body(
            &["n=1".into(), "b=true".into(), "s=hi".into()],
            &["raw=1".into()],
        )
        .unwrap()
        .unwrap();
        assert_eq!(body["n"], serde_json::json!(1));
        assert_eq!(body["b"], serde_json::json!(true));
        assert_eq!(body["s"], serde_json::json!("hi"));
        // raw fields stay strings
        assert_eq!(body["raw"], serde_json::json!("1"));
    }

    #[test]
    fn no_fields_means_no_body() {
        assert!(build_body(&[], &[]).unwrap().is_none());
    }

    #[test]
    fn method_names_match_http() {
        assert_eq!(HttpMethod::Get.as_str(), "GET");
        assert_eq!(HttpMethod::Delete.as_str(), "DELETE");
    }

    #[test]
    fn include_headers_format_http_status_and_blank_line() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::CONTENT_TYPE,
            reqwest::header::HeaderValue::from_static("application/json"),
        );
        headers.insert(
            "x-cnb-trace",
            reqwest::header::HeaderValue::from_static("abc-123"),
        );
        let rendered =
            format_include_headers(reqwest::Version::HTTP_11, reqwest::StatusCode::OK, &headers);
        assert_eq!(
            rendered,
            "HTTP/1.1 200 OK\ncontent-type: application/json\nx-cnb-trace: abc-123\n\n"
        );
    }

    #[test]
    fn api_args_support_long_jq_without_colliding_with_short_query() {
        use clap::Parser;

        #[derive(Debug, Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: ApiArgs,
        }

        let w = Wrapper::try_parse_from(["api", "user", "-q", "page=1", "--jq", ".username", "-i"])
            .unwrap();
        assert_eq!(w.args.endpoint, "user");
        assert_eq!(w.args.query, vec!["page=1".to_string()]);
        assert_eq!(w.args.jq.as_deref(), Some(".username"));
        assert!(w.args.include);
    }
}
