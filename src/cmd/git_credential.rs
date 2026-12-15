//! `cnb git-credential` — Git Credential Helper for CNB HTTPS remotes.
//!
//! Configure it the same way the official CLI documents:
//!
//! ```text
//! git config --global credential.https://cnb.cool.helper "!cnb git-credential"
//! git config --global credential.https://cnb.cool.useHttpPath true
//! ```
//!
//! CNB authenticates HTTPS with the fixed username `cnb` and the access token
//! as the password. To prevent leaking `CNB_TOKEN` when registered as a global
//! credential helper, requests targeting unrecognized hosts are rejected.

use std::collections::BTreeMap;
use std::io::{Read, Write};

use clap::{Args, Subcommand};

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
        let mut req = CredentialRequest::default();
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
                _ => {}
            }
        }
        req
    }
}

/// Verify whether `requested_host` is an allowed CNB host so environment tokens
/// (`CNB_TOKEN`) are never leaked to arbitrary third-party git remotes.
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
        // Tokens live in the credential store, not in git's, so storing and
        // erasing are deliberately no-ops that still exit 0.
        GitCredentialCommand::Store => Ok(()),
        GitCredentialCommand::Erase => Ok(()),
    }
}

async fn get() -> Result<()> {
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|e| Error::Io {
            message: "could not read the credential request".into(),
            source: e,
        })?;
    let request = CredentialRequest::parse(&input);

    // Refuse non-HTTPS transports (except localhost HTTP in local test setups).
    if let Some(protocol) = &request.protocol {
        let is_local_http = protocol == "http"
            && request
                .host
                .as_deref()
                .is_some_and(|h| h.starts_with("127.0.0.1") || h.starts_with("localhost"));
        if protocol != "https" && !is_local_http {
            return Err(Error::Usage {
                message: format!("unsupported protocol \"{protocol}\": CNB requires https"),
            });
        }
    }

    let mut cfg = Config::load()?;
    let authed_hosts = config::known_authenticated_hosts().unwrap_or_default();
    let api_ep = std::env::var("CNB_API_ENDPOINT").ok();

    if let Some(raw_host) = request
        .host
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
    {
        if !is_allowed_cnb_host(raw_host, &cfg.host, &authed_hosts, api_ep.as_deref()) {
            return Err(Error::Auth {
                message: format!(
                    "refusing to supply CNB credentials to unrecognized host \"{raw_host}\" \
                     (run `cnb auth login --hostname {raw_host}` first)"
                ),
            });
        }
        cfg.host = config::normalize_host(raw_host);
    }

    let out_protocol = request.protocol.as_deref().unwrap_or("https");
    let out_host = request
        .host
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .unwrap_or(cfg.host.as_str())
        .to_string();

    let auth = crate::auth::Auth::new(cfg, false);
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
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    lock.write_all(text.as_bytes())?;
    lock.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_git_credential_request() {
        let input = "protocol=https\nhost=cnb.cool\npath=cnb/cnb-cli.git\n\n";
        let req = CredentialRequest::parse(input);
        assert_eq!(req.protocol.as_deref(), Some("https"));
        assert_eq!(req.host.as_deref(), Some("cnb.cool"));
        assert_eq!(req.path.as_deref(), Some("cnb/cnb-cli.git"));
        assert_eq!(req.username, None);
    }

    #[test]
    fn ignores_blank_lines_and_unknown_keys() {
        let req = CredentialRequest::parse("\nfoo=bar\nprotocol=https\n");
        assert_eq!(req.protocol.as_deref(), Some("https"));
        assert_eq!(req.password, None);
    }

    #[test]
    fn host_allowlist_blocks_third_party_token_leakage() {
        let authed = vec!["cnb.corp.internal:8443".to_string()];
        assert!(is_allowed_cnb_host("cnb.cool", "cnb.cool", &authed, None));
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

        // Unrecognized hosts MUST be rejected even when CNB_TOKEN is set.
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
