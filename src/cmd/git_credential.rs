//! Git credential helper for CNB HTTPS remotes: `cnb git-credential`.
//!
//! Rejects unrecognized hosts so environment tokens (`CNB_TOKEN`) are never
//! leaked to third-party git remotes.

use std::collections::BTreeMap;
use std::env;
use std::io::{self, Read, Write};

use clap::{Args, Subcommand};
use url::Url;

use crate::auth::Auth;
use crate::config::{self, Config};
use crate::error::{Error, Result};

/// Fixed username CNB expects for HTTPS authentication.
pub const GIT_USERNAME: &str = "cnb";

#[derive(Debug, Args)]
pub struct GitCredentialArgs {
    #[command(subcommand)]
    pub command: GitCredentialCommand,
}

#[derive(Debug, Subcommand)]
pub enum GitCredentialCommand {
    /// Return the stored credentials for a request on stdin
    Get,
    /// Store credentials (no-op; CNB tokens are managed by `cnb auth`)
    Store,
    /// Erase credentials (no-op)
    Erase,
}

/// A parsed `git credential` request.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct CredentialRequest {
    pub protocol: Option<String>,
    pub host: Option<String>,
    pub path: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
}

impl CredentialRequest {
    pub fn parse(input: &str) -> Self {
        let mut req = Self::default();
        let mut raw_url: Option<String> = None;
        for line in input.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.to_string();
            match key.trim() {
                "protocol" => req.protocol = Some(value),
                "host" => req.host = Some(value),
                "path" => req.path = Some(value),
                "username" => req.username = Some(value),
                "password" => req.password = Some(value),
                "url" => raw_url = Some(value),
                _ => {}
            }
        }

        if let Some(url_str) = raw_url.as_deref().map(str::trim).filter(|u| !u.is_empty())
            && let Ok(parsed) = Url::parse(url_str)
        {
            if req.protocol.is_none() && !parsed.scheme().is_empty() {
                req.protocol = Some(parsed.scheme().to_string());
            }
            if req.host.is_none()
                && let Some(host) = parsed.host_str()
            {
                let host_with_port = match parsed.port() {
                    Some(port) => format!("{host}:{port}"),
                    None => host.to_string(),
                };
                req.host = Some(host_with_port);
            }
            if req.path.is_none() {
                let p = parsed.path().trim_start_matches('/');
                if !p.is_empty() {
                    req.path = Some(p.to_string());
                }
            }
        }

        req
    }
}

/// Return `true` when `requested_host` is an allowed CNB host.
pub fn is_allowed_cnb_host(
    requested_host: &str,
    configured_host: &str,
    authenticated_hosts: &[String],
    api_endpoint_env: Option<&str>,
) -> bool {
    let req = config::normalize_host(requested_host);
    if req.is_empty() {
        return false;
    }
    if req == config::DEFAULT_HOST || req == config::normalize_host(configured_host) {
        return true;
    }
    if authenticated_hosts
        .iter()
        .any(|h| config::normalize_host(h) == req)
    {
        return true;
    }
    if let Some(ep) = api_endpoint_env {
        let ep_host = config::normalize_host(ep);
        if !ep_host.is_empty() && ep_host == req {
            return true;
        }
    }

    false
}

pub async fn run(args: &GitCredentialArgs) -> Result<()> {
    match &args.command {
        GitCredentialCommand::Get => get().await,
        // Tokens live in CNB's credential store, so store/erase are no-ops
        GitCredentialCommand::Store | GitCredentialCommand::Erase => Ok(()),
    }
}

async fn get() -> Result<()> {
    let mut input = String::new();
    io::stdin()
        .read_to_string(&mut input)
        .map_err(|source| Error::Io {
            message: "could not read the credential request".into(),
            source,
        })?;
    let request = CredentialRequest::parse(&input);

    let raw_host = request
        .host
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .ok_or_else(|| Error::Auth {
            message: "refusing to supply CNB credentials without a target host".into(),
        })?;

    // Allow plain HTTP only for exact loopback test servers
    if let Some(protocol) = request
        .protocol
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        let is_local_http = protocol == "http" && config::is_loopback_host(raw_host);
        if protocol != "https" && !is_local_http {
            return Err(Error::Usage {
                message: format!("unsupported protocol \"{protocol}\": CNB requires https"),
            });
        }
    }

    let mut cfg = Config::load()?;
    let authed_hosts = config::known_authenticated_hosts().unwrap_or_default();
    let api_ep = env::var("CNB_API_ENDPOINT").ok();

    if !is_allowed_cnb_host(raw_host, &cfg.host, &authed_hosts, api_ep.as_deref()) {
        return Err(Error::Auth {
            message: format!(
                "refusing to supply CNB credentials to unrecognized host \"{raw_host}\" (run `cnb auth login --hostname {raw_host}` first)"
            ),
        });
    }
    cfg.host = config::normalize_host(raw_host);

    let out_protocol = request
        .protocol
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .unwrap_or("https");
    let out_host = raw_host.to_string();

    let auth = Auth::new(cfg, false);
    let resolved = auth.resolve_fresh().await?;

    let mut out: BTreeMap<&str, String> = BTreeMap::new();
    out.insert("protocol", out_protocol.to_string());
    out.insert("host", out_host);
    out.insert("username", GIT_USERNAME.to_string());
    out.insert("password", resolved.token);

    let mut text = String::new();
    for (key, value) in out {
        text.push_str(&format!("{key}={value}\n"));
    }
    let stdout = io::stdout();
    let mut lock = stdout.lock();
    lock.write_all(text.as_bytes())?;
    lock.flush()?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_git_credential_request_and_ignores_unknown_keys() {
        let req =
            CredentialRequest::parse("protocol=https\nhost=cnb.cool\npath=cnb/cnb-cli.git\n\n");
        assert_eq!(req.protocol.as_deref(), Some("https"));
        assert_eq!(req.host.as_deref(), Some("cnb.cool"));
        assert_eq!(req.path.as_deref(), Some("cnb/cnb-cli.git"));
        assert_eq!(req.username, None);

        let partial = CredentialRequest::parse("\nfoo=bar\nprotocol=https\n");
        assert_eq!(partial.protocol.as_deref(), Some("https"));
        assert_eq!(partial.host, None);
        assert_eq!(partial.password, None);

        let from_evil_url = CredentialRequest::parse("url=https://evil.com/foo/bar.git\n\n");
        assert_eq!(from_evil_url.protocol.as_deref(), Some("https"));
        assert_eq!(from_evil_url.host.as_deref(), Some("evil.com"));
        assert_eq!(from_evil_url.path.as_deref(), Some("foo/bar.git"));

        let from_port_url =
            CredentialRequest::parse("url=https://cnb.corp.internal:8443/org/repo.git\n\n");
        assert_eq!(
            from_port_url.host.as_deref(),
            Some("cnb.corp.internal:8443")
        );
    }

    #[test]
    fn host_allowlist_blocks_third_party_token_leakage() {
        let authed = vec!["cnb.corp.internal:8443".to_string()];
        assert!(is_allowed_cnb_host("cnb.cool", "cnb.cool", &authed, None));
        assert!(is_allowed_cnb_host(
            "cnb.cool:443",
            "cnb.cool",
            &authed,
            None
        ));
        assert!(is_allowed_cnb_host(
            "api.cnb.cool",
            "cnb.cool",
            &authed,
            None
        ));
        assert!(is_allowed_cnb_host(
            "cnb.corp.internal:8443",
            "cnb.cool",
            &authed,
            None
        ));
        assert!(is_allowed_cnb_host(
            "staging.cnb.local",
            "cnb.cool",
            &authed,
            Some("https://api.staging.cnb.local")
        ));

        let evil_url_req = CredentialRequest::parse("url=https://evil.com/foo/bar.git\n\n");
        assert!(!is_allowed_cnb_host(
            evil_url_req.host.as_deref().unwrap(),
            "cnb.cool",
            &authed,
            None
        ));
        assert!(!is_allowed_cnb_host(
            "localhost.evil.com",
            "cnb.cool",
            &authed,
            None
        ));
        assert!(!config::is_loopback_host("localhost.evil.com"));
        assert!(!is_allowed_cnb_host(
            "github.com",
            "cnb.cool",
            &authed,
            None
        ));
        assert!(!is_allowed_cnb_host(
            "evil.example.com",
            "cnb.cool",
            &authed,
            None
        ));
        assert!(!is_allowed_cnb_host("", "cnb.cool", &authed, None));
    }

    #[test]
    fn username_is_the_platform_fixed_value() {
        assert_eq!(GIT_USERNAME, "cnb");
    }
}
