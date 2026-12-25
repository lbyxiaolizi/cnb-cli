//! Authenticated raw requests to any CNB API endpoint: `cnb api`.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;
use std::{fs, str};

use clap::{Args, ValueEnum};
use reqwest::header::{CONTENT_TYPE, HeaderMap};
use reqwest::{StatusCode, Version};
use serde_json::{Map, Value};

use crate::api::client;
use crate::cmd::util;
use crate::config;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output::{self, Template};

#[derive(Debug, Args)]
pub struct ApiArgs {
    /// The endpoint path, e.g. user, OWNER/REPO/-/pulls, or /{repo}/-/pulls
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
    #[arg(short = 'Q', long, value_name = "KEY=VALUE")]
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
    #[arg(short = 'q', long, value_name = "EXPR")]
    pub jq: Option<String>,

    /// Format output using a Go template
    #[arg(short = 't', long)]
    pub template: Option<String>,

    /// Write the response body to a file ("-" for stdout)
    #[arg(short = 'o', long, value_name = "FILE")]
    pub output: Option<String>,

    /// Include HTTP response status line and headers in the output
    #[arg(short = 'i', long)]
    pub include: bool,

    /// Do not print the response body
    #[arg(long)]
    pub silent: bool,
}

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
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
            Self::Head => "HEAD",
        }
    }
}

/// Normalize a user-supplied endpoint path or URL into an API path starting with `/`.
///
/// A leading `host[:port]/` segment is stripped only when `input` carried an
/// explicit `http://` or `https://` scheme (rejecting foreign hosts that do not
/// match `configured_host`), or when the leading segment matches
/// `configured_host` / `api.<configured_host>`. Dotted organization names such
/// as `acme.corp/rocket/-/pulls` remain intact.
#[cfg_attr(not(test), allow(dead_code))]
pub fn normalize_endpoint(input: &str, configured_host: &str) -> Result<String> {
    normalize_endpoint_for_hosts(input, configured_host, None)
}

fn normalize_endpoint_for_hosts(
    input: &str,
    configured_host: &str,
    api_endpoint: Option<&str>,
) -> Result<String> {
    let s = input.trim();
    if s.is_empty() {
        return Err(Error::Usage {
            message: "endpoint cannot be empty".into(),
        });
    }
    let cfg_norm = config::normalize_host(configured_host);
    let ep_norm = api_endpoint
        .map(config::normalize_host)
        .filter(|h| !h.is_empty());
    let matches_host = |candidate: &str| -> bool {
        let cand = config::normalize_host(candidate);
        !cand.is_empty() && (cand == cfg_norm || ep_norm.as_deref() == Some(cand.as_str()))
    };

    if let Some(after_scheme) = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
    {
        let (host_part, rest) = after_scheme.split_once('/').unwrap_or((after_scheme, ""));
        if host_part.trim().is_empty() {
            return Err(Error::Usage {
                message: format!("invalid endpoint URL \"{s}\": missing host"),
            });
        }
        if !matches_host(host_part) {
            return Err(Error::Usage {
                message: format!(
                    "endpoint host \"{host_part}\" does not match configured host \"{configured_host}\""
                ),
            });
        }
        return Ok(format!("/{}", rest.trim_start_matches('/')));
    }

    let stripped = if !s.starts_with('/')
        && let Some((first_seg, rest)) = s.split_once('/')
        && !rest.is_empty()
        && matches_host(first_seg)
    {
        rest
    } else {
        s
    };

    Ok(format!("/{}", stripped.trim_start_matches('/')))
}

/// Expand repo-relative `/-/` prefixes and `{repo}` placeholders
pub fn expand_endpoint_repo(normalized: &str, repo_slug: &str) -> String {
    let expanded = if normalized.starts_with("/-/") {
        format!("/{repo_slug}{normalized}")
    } else {
        normalized.to_string()
    };
    expanded.replace("{repo}", repo_slug)
}

/// Parse `KEY<separator>VALUE` items into an ordered vector preserving duplicate keys.
pub fn parse_key_value_pairs(items: &[String], separator: char) -> Result<Vec<(String, String)>> {
    let mut out = Vec::with_capacity(items.len());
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
        out.push((key.to_string(), value.to_string()));
    }

    Ok(out)
}

/// Parse `KEY<separator>VALUE` items into an ordered map.
pub fn parse_key_values(items: &[String], separator: char) -> Result<BTreeMap<String, String>> {
    Ok(parse_key_value_pairs(items, separator)?
        .into_iter()
        .collect())
}

/// Build a JSON object from typed (`--field`) and raw string (`--raw-field`) entries.
pub fn build_body(fields: &[String], raw_fields: &[String]) -> Result<Option<Value>> {
    let typed = parse_key_values(fields, '=')?;
    let raw = parse_key_values(raw_fields, '=')?;
    if typed.is_empty() && raw.is_empty() {
        return Ok(None);
    }
    let mut map = Map::new();
    for (key, value) in raw {
        map.insert(key, Value::String(value));
    }
    for (key, value) in typed {
        let parsed = serde_json::from_str::<Value>(&value).unwrap_or(Value::String(value));
        map.insert(key, parsed);
    }

    Ok(Some(Value::Object(map)))
}

pub async fn run(args: &ApiArgs, ctx: &Context) -> Result<()> {
    let api_ep = ctx.cfg.api_endpoint();
    let normalized = normalize_endpoint_for_hosts(&args.endpoint, ctx.host(), Some(&api_ep))?;
    let path = if normalized.starts_with("/-/") || normalized.contains("{repo}") {
        let repo = ctx.repo_with_env(None).await?;
        expand_endpoint_repo(&normalized, &repo.slug())
    } else {
        normalized
    };
    let query = parse_key_value_pairs(&args.query, '=')?;
    let headers = parse_key_values(&args.header, ':')?;
    let body = build_body(&args.field, &args.raw_field)?;

    if args.paginate || args.limit.is_some() {
        let mut all = Vec::new();
        let mut first_include_headers = None;
        let mut page = 1usize;
        loop {
            let mut paged_query = query.clone();
            paged_query.push(("page".to_string(), page.to_string()));
            paged_query.push(("page_size".to_string(), "100".to_string()));
            let raw = request_raw(&path, args, ctx, &paged_query, &headers, body.as_ref()).await?;
            if first_include_headers.is_none() {
                first_include_headers = raw.include_headers;
            }
            let page_value = decode_json_bytes(&raw.bytes, &path)?;
            let items = match page_value {
                Value::Array(items) => items,
                other => vec![other],
            };
            let count = items.len();
            all.extend(items);
            if let Some(limit) = args.limit
                && all.len() >= limit
            {
                all.truncate(limit);
                break;
            }
            if count < 100 {
                break;
            }
            page += 1;
            if args.sleep > 0 {
                tokio::time::sleep(Duration::from_secs(args.sleep)).await;
            }
        }

        return emit_json_value(
            ctx,
            args,
            &Value::Array(all),
            first_include_headers.as_deref(),
        );
    }

    let raw = request_raw(&path, args, ctx, &query, &headers, body.as_ref()).await?;
    if args.silent {
        return Ok(());
    }

    let wants_json_transform = args.json.is_some()
        || args.jq.is_some()
        || ctx.out.jq().is_some()
        || args.template.is_some();

    if let Some(dest) = args.output.as_deref().filter(|p| *p != "-")
        && !wants_json_transform
    {
        let mut payload = Vec::new();
        if let Some(hdrs) = raw.include_headers.as_deref() {
            payload.extend_from_slice(hdrs.as_bytes());
        }
        payload.extend_from_slice(&raw.bytes);
        write_output_file(dest, &payload)?;
        ctx.out
            .note(format!("saved {} bytes to {dest}", payload.len()));
        return Ok(());
    }

    if wants_json_transform {
        let value = decode_json_bytes(&raw.bytes, &path)?;
        return emit_json_value(ctx, args, &value, raw.include_headers.as_deref());
    }

    if raw.bytes.is_empty() {
        if let Some(hdrs) = raw.include_headers.as_deref() {
            print!("{hdrs}");
        }
        return Ok(());
    }
    if is_json_content_type(raw.content_type.as_deref())
        && let Ok(value) = serde_json::from_slice::<Value>(&raw.bytes)
    {
        return emit_json_value(ctx, args, &value, raw.include_headers.as_deref());
    }

    if !is_binary_payload(&raw.bytes, raw.content_type.as_deref())
        || args.output.as_deref() == Some("-")
        || !ctx.out.is_tty()
    {
        if let Some(hdrs) = raw.include_headers.as_deref() {
            write_stdout(hdrs.as_bytes())?;
        }
        return write_stdout(&raw.bytes);
    }

    Err(Error::Usage {
        message: format!(
            "refusing to write binary response ({} bytes) to terminal; pass `-o <FILE>` or redirect stdout",
            raw.bytes.len()
        ),
    })
}

struct RawResponse {
    bytes: Vec<u8>,
    content_type: Option<String>,
    include_headers: Option<String>,
}

async fn request_raw(
    path: &str,
    args: &ApiArgs,
    ctx: &Context,
    query: &[(String, String)],
    headers: &BTreeMap<String, String>,
    body: Option<&Value>,
) -> Result<RawResponse> {
    let method = args.method.as_str();
    let url = ctx.client.url(path);
    let mut req = ctx.client.raw_request(method, &url, query, headers).await?;

    if let Some(body) = body {
        req = req.json(body);
    }

    let response = req.send().await.map_err(map_request_error)?;
    let status = response.status();
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let include_headers = args
        .include
        .then(|| format_include_headers(response.version(), status, response.headers()));
    let bytes = response.bytes().await.map_err(map_request_error)?.to_vec();

    if !status.is_success() {
        if let Some(hdrs) = include_headers.as_deref()
            && !args.silent
            && args.output.as_deref().is_none_or(|p| p == "-")
        {
            print!("{hdrs}");
        }
        return Err(client::error_from_body(
            status.as_u16(),
            &String::from_utf8_lossy(&bytes),
            Some(url),
        ));
    }

    Ok(RawResponse {
        bytes,
        content_type,
        include_headers,
    })
}

fn decode_json_bytes(bytes: &[u8], path: &str) -> Result<Value> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(Value::Null);
    }
    serde_json::from_slice(bytes).map_err(|e| Error::Decode {
        what: format!("response from {path}"),
        message: format!(
            "{e} (not JSON: {})",
            util::truncate(&String::from_utf8_lossy(bytes), 120)
        ),
    })
}

fn is_json_content_type(content_type: Option<&str>) -> bool {
    content_type.is_none_or(|ct| ct.to_ascii_lowercase().contains("json"))
}

fn is_binary_payload(bytes: &[u8], content_type: Option<&str>) -> bool {
    if bytes.contains(&0) || str::from_utf8(bytes).is_err() {
        return true;
    }
    let Some(ct) = content_type.map(str::to_ascii_lowercase) else {
        return false;
    };
    ct.starts_with("image/")
        || ct.starts_with("audio/")
        || ct.starts_with("video/")
        || ct.starts_with("font/")
        || ["octet-stream", "zip", "gzip", "tar", "pdf", "wasm"]
            .iter()
            .any(|needle| ct.contains(needle))
}

fn write_output_file(dest: &str, bytes: &[u8]) -> Result<()> {
    let target = Path::new(dest);
    if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|source| Error::Io {
            message: format!("could not create directory {}", parent.display()),
            source,
        })?;
    }
    fs::write(target, bytes).map_err(|source| Error::Io {
        message: format!("could not write {dest}"),
        source,
    })
}

fn write_stdout(bytes: &[u8]) -> Result<()> {
    let stdout = io::stdout();
    let mut lock = stdout.lock();
    lock.write_all(bytes).map_err(|source| Error::Io {
        message: "could not write response body".into(),
        source,
    })
}

/// Format an HTTP status line and response headers for `-i / --include`.
pub fn format_include_headers(version: Version, status: StatusCode, headers: &HeaderMap) -> String {
    let proto = match version {
        Version::HTTP_09 => "HTTP/0.9",
        Version::HTTP_10 => "HTTP/1.0",
        Version::HTTP_11 => "HTTP/1.1",
        Version::HTTP_2 => "HTTP/2.0",
        Version::HTTP_3 => "HTTP/3.0",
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

fn map_request_error(e: impl Display) -> Error {
    Error::Network {
        message: "request failed".into(),
        detail: e.to_string(),
    }
}

fn emit_json_value(
    ctx: &Context,
    args: &ApiArgs,
    value: &Value,
    include_headers: Option<&str>,
) -> Result<()> {
    if args.silent {
        return Ok(());
    }
    let fields: Vec<String> = args
        .json
        .as_ref()
        .map(|v| {
            v.iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let projected = if fields.is_empty() {
        value.clone()
    } else {
        output::project_fields(value, &fields)?
    };
    let rendered = if let Some(template) = &args.template {
        Template::new(template)
            .with_color(ctx.out.color())
            .render(&projected)?
    } else if let Some(expr) = args.jq.as_deref().or_else(|| ctx.out.jq()) {
        output::eval_jq(expr, &projected)?
    } else if ctx.out.is_tty() {
        serde_json::to_string_pretty(&projected)?
    } else {
        serde_json::to_string(&projected)?
    };
    if let Some(dest) = args.output.as_deref().filter(|p| *p != "-") {
        let mut content = String::new();
        if let Some(hdrs) = include_headers {
            content.push_str(hdrs);
        }
        if !rendered.is_empty() || args.template.is_some() {
            content.push_str(&rendered);
            if !content.is_empty() && !rendered.ends_with('\n') {
                content.push('\n');
            }
        }
        write_output_file(dest, content.as_bytes())?;
        ctx.out
            .note(format!("saved {} bytes to {dest}", content.len()));
        return Ok(());
    }
    if let Some(hdrs) = include_headers {
        print!("{hdrs}");
    }
    if rendered.is_empty() && args.template.is_none() {
        return Ok(());
    }
    if rendered.ends_with('\n') {
        print!("{rendered}");
    } else {
        println!("{rendered}");
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use reqwest::header::HeaderValue;

    use super::*;

    #[test]
    fn endpoint_forms_are_normalized() {
        assert_eq!(normalize_endpoint("user", "cnb.cool").unwrap(), "/user");
        assert_eq!(normalize_endpoint("/user", "cnb.cool").unwrap(), "/user");
        assert_eq!(
            normalize_endpoint("https://api.cnb.cool/user", "cnb.cool").unwrap(),
            "/user"
        );
        assert_eq!(
            normalize_endpoint("api.cnb.cool/cnb/cnb-cli/-/pulls", "cnb.cool").unwrap(),
            "/cnb/cnb-cli/-/pulls"
        );
        assert_eq!(
            normalize_endpoint("cnb.cool/cnb/cnb-cli/-/pulls", "cnb.cool").unwrap(),
            "/cnb/cnb-cli/-/pulls"
        );
        assert_eq!(
            normalize_endpoint("acme.corp/rocket/-/pulls", "cnb.cool").unwrap(),
            "/acme.corp/rocket/-/pulls"
        );
        assert_eq!(
            normalize_endpoint("http://127.0.0.1:57408/user", "127.0.0.1:57408").unwrap(),
            "/user"
        );
        assert_eq!(
            normalize_endpoint("http://localhost:57408/user", "localhost:57408").unwrap(),
            "/user"
        );
        assert_eq!(
            normalize_endpoint_for_hosts(
                "http://127.0.0.1:57408/user",
                "cnb.cool",
                Some("http://127.0.0.1:57408")
            )
            .unwrap(),
            "/user"
        );
        assert!(normalize_endpoint("https://evil.example.com/user", "cnb.cool").is_err());
        assert!(normalize_endpoint("   ", "cnb.cool").is_err());
        assert_eq!(
            normalize_endpoint("  /user  ", "cnb.cool").unwrap(),
            "/user"
        );
    }

    #[test]
    fn endpoint_repo_expansion_handles_relative_and_placeholder_paths() {
        assert_eq!(
            expand_endpoint_repo("/-/imgs/issues/1/a.png", "acme/rocket"),
            "/acme/rocket/-/imgs/issues/1/a.png"
        );
        assert_eq!(
            expand_endpoint_repo("/{repo}/-/pulls", "acme/rocket"),
            "/acme/rocket/-/pulls"
        );
        assert_eq!(expand_endpoint_repo("/user", "acme/rocket"), "/user");
    }

    #[test]
    fn binary_and_json_content_type_detection() {
        assert!(is_json_content_type(None));
        assert!(is_json_content_type(Some("application/vnd.cnb.api+json")));
        assert!(!is_json_content_type(Some("text/plain; charset=utf-8")));
        assert!(is_binary_payload(
            b"\x89PNG\r\n\x1a\n\x00",
            Some("image/png")
        ));
        assert!(is_binary_payload(b"raw", Some("application/octet-stream")));
        assert!(!is_binary_payload(b"hello\n", Some("text/plain")));
    }

    #[test]
    fn key_value_parsing_rules() {
        let got = parse_key_values(&["a=b".into(), "c=d".into()], '=').unwrap();
        assert_eq!(got["a"], "b");
        assert_eq!(got["c"], "d");
        assert!(parse_key_values(&["nope".into()], '=').is_err());

        let header = parse_key_values(&["Accept: application/json".into()], ':').unwrap();
        assert_eq!(header["Accept"], " application/json");

        let query = parse_key_values(&["url=https://x.dev/a=b".into()], '=').unwrap();
        assert_eq!(query["url"], "https://x.dev/a=b");

        let dup_query =
            parse_key_value_pairs(&["label=bug".into(), "label=security".into()], '=').unwrap();
        assert_eq!(
            dup_query,
            vec![
                ("label".to_string(), "bug".to_string()),
                ("label".to_string(), "security".to_string())
            ]
        );
    }

    #[test]
    fn build_body_handles_typed_raw_and_empty_inputs() {
        assert!(build_body(&[], &[]).unwrap().is_none());

        let body = build_body(
            &["n=1".into(), "b=true".into(), "s=hi".into()],
            &["raw=1".into()],
        )
        .unwrap()
        .unwrap();
        assert_eq!(body["n"], serde_json::json!(1));
        assert_eq!(body["b"], serde_json::json!(true));
        assert_eq!(body["s"], serde_json::json!("hi"));
        assert_eq!(body["raw"], serde_json::json!("1"));
    }

    #[test]
    fn method_names_match_http() {
        assert_eq!(HttpMethod::Get.as_str(), "GET");
        assert_eq!(HttpMethod::Delete.as_str(), "DELETE");
    }

    #[test]
    fn include_headers_format_http_status_and_blank_line() {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert("x-cnb-trace", HeaderValue::from_static("abc-123"));
        let rendered = format_include_headers(Version::HTTP_11, StatusCode::OK, &headers);
        assert_eq!(
            rendered,
            "HTTP/1.1 200 OK\ncontent-type: application/json\nx-cnb-trace: abc-123\n\n"
        );
    }

    #[test]
    fn api_args_bind_short_q_to_jq_and_capital_q_to_query() {
        #[derive(Debug, Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: ApiArgs,
        }

        let w = Wrapper::try_parse_from([
            "api",
            "user",
            "-Q",
            "page=1",
            "-q",
            ".username",
            "-o",
            "out.bin",
            "-i",
        ])
        .unwrap();
        assert_eq!(w.args.endpoint, "user");
        assert_eq!(w.args.query, vec!["page=1".to_string()]);
        assert_eq!(w.args.jq.as_deref(), Some(".username"));
        assert_eq!(w.args.output.as_deref(), Some("out.bin"));
        assert!(w.args.include);
    }
}
