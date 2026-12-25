//! Authentication commands: login, logout, status, refresh, token.

use std::io::{self, IsTerminal, Read};

use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};

use crate::api::client::Client;
use crate::api::model::Account;
use crate::auth::{self, Auth, TokenSource};
use crate::cmd::util;
use crate::config::{self, Config, Credential, DEFAULT_CLIENT_ID};
use crate::error::{Error, Result};
use crate::output::Output;
use crate::time;

const WORKSPACE_SCOPES: &[&str] = &["account-engage", "repo-cnb-trigger", "repo-cnb-detail"];

#[derive(Debug, Args)]
pub struct AuthArgs {
    #[command(subcommand)]
    pub command: Option<AuthCommand>,
}

#[derive(Debug, Subcommand)]
pub enum AuthCommand {
    /// Authenticate with a CNB host using the OAuth2 device flow
    Login(LoginArgs),

    /// Log out of a CNB host
    Logout(LogoutArgs),

    /// Show authentication status and token capabilities
    Status(StatusArgs),

    /// Refresh the stored access token
    Refresh(RefreshArgs),

    /// Print the auth token cnb would use
    Token(TokenArgs),
}

#[derive(Debug, Args)]
pub struct LoginArgs {
    /// The hostname to authenticate with
    #[arg(short = 'H', long, value_name = "HOST")]
    pub hostname: Option<String>,

    /// OAuth2 client id
    #[arg(long, value_name = "ID", default_value = DEFAULT_CLIENT_ID)]
    pub client_id: String,

    /// Additional scopes to request
    #[arg(short = 's', long, value_name = "SCOPES")]
    pub scopes: Option<String>,

    /// Open a web browser to complete authentication (`gh` compatible)
    #[arg(short = 'w', long)]
    pub web: bool,

    /// Do not open a browser; print the verification URL and user code only
    #[arg(long)]
    pub no_browser: bool,

    /// Read the token from stdin instead of running the device flow
    #[arg(long)]
    pub with_token: bool,
}

#[derive(Debug, Args)]
pub struct LogoutArgs {
    /// The hostname to log out of
    #[arg(short = 'H', long, value_name = "HOST")]
    pub hostname: Option<String>,

    /// Log out of all authenticated hosts stored in ~/.cnb/token
    #[arg(long)]
    pub all: bool,
}

#[derive(Debug, Args)]
pub struct StatusArgs {
    /// The hostname to show
    #[arg(short = 'H', long, value_name = "HOST")]
    pub hostname: Option<String>,

    /// Show the auth token
    #[arg(short = 't', long)]
    pub show_token: bool,

    /// Skip live API verification (offline check only)
    #[arg(long)]
    pub offline: bool,

    /// Output JSON with the specified fields
    #[arg(long, value_name = "FIELDS", value_delimiter = ',', num_args = 0..=1)]
    pub json: Option<Vec<String>>,

    /// Filter JSON output using a jq expression
    #[arg(short = 'q', long, value_name = "EXPR")]
    pub jq: Option<String>,

    /// Format JSON output using a Go template
    #[arg(long, value_name = "TEMPLATE")]
    pub template: Option<String>,
}

#[derive(Debug, Args)]
pub struct RefreshArgs {
    /// The hostname to refresh
    #[arg(short = 'H', long, value_name = "HOST")]
    pub hostname: Option<String>,
}

#[derive(Debug, Args)]
pub struct TokenArgs {
    /// The hostname to use
    #[arg(short = 'H', long, value_name = "HOST")]
    pub hostname: Option<String>,

    /// Exit successfully even when there is no token
    #[arg(long)]
    pub secure_storage: bool,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct TokenIntrospect {
    pub scope: Option<String>,
    pub scopes: Option<Vec<String>>,
    pub username: Option<String>,
    pub expire_at: Option<String>,
    pub expires_at: Option<i64>,
}

impl TokenIntrospect {
    fn scope_text(&self) -> Option<String> {
        if let Some(s) = self
            .scope
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(s.to_string());
        }
        if let Some(list) = &self.scopes {
            let joined = list
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            if !joined.is_empty() {
                return Some(joined);
            }
        }

        None
    }
}

#[derive(Debug, Clone, Serialize)]
struct AuthStatusView {
    host: String,
    api_endpoint: String,
    logged_in: bool,
    login: String,
    token_source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    scopes: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    missing_workspace_scopes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    credential_file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    token: Option<String>,
    verified_online: bool,
}

pub async fn run(args: &AuthArgs, cfg: &Config, out: &Output, debug: bool) -> Result<()> {
    let default = AuthCommand::Status(StatusArgs {
        hostname: None,
        show_token: false,
        offline: false,
        json: None,
        jq: None,
        template: None,
    });
    match args.command.as_ref().unwrap_or(&default) {
        AuthCommand::Login(a) => login(a, cfg, out, debug).await,
        AuthCommand::Logout(a) => logout(a, cfg, out, debug).await,
        AuthCommand::Status(a) => status(a, cfg, out, debug).await,
        AuthCommand::Refresh(a) => refresh(a, cfg, out, debug).await,
        AuthCommand::Token(a) => token(a, cfg, debug).await,
    }
}

fn host_for(cfg: &Config, flag: Option<&str>) -> Config {
    match flag.map(config::normalize_host).filter(|s| !s.is_empty()) {
        Some(h) => {
            let mut c = cfg.clone();
            c.host = h;
            c
        }
        None => cfg.clone(),
    }
}

fn should_open_browser(web: bool, no_browser: bool, is_tty: bool) -> bool {
    if no_browser {
        return false;
    }
    if web {
        return true;
    }

    is_tty
}

async fn login(args: &LoginArgs, cfg: &Config, out: &Output, debug: bool) -> Result<()> {
    let cfg = host_for(cfg, args.hostname.as_deref());

    if args.with_token {
        let mut token = String::new();
        io::stdin()
            .read_to_string(&mut token)
            .map_err(|source| Error::Io {
                message: "could not read token from stdin".into(),
                source,
            })?;
        let token = token.trim().to_string();
        if token.is_empty() {
            return Err(Error::Usage {
                message: "no token on stdin".into(),
            });
        }
        let cred = Credential {
            access_token: token,
            refresh_token: None,
            expires_at: None,
            token_type: Some("bearer".into()),
            scope: None,
            platform_url: cfg.oauth_base(),
            client_id: args.client_id.clone(),
            login_host: Some(cfg.oauth_base()),
            login: None,
        };
        config::save_credential(&cfg.host, &cred)?;

        return verify_and_report(&cfg, out, debug).await;
    }

    let open_browser = should_open_browser(
        args.web,
        args.no_browser,
        io::stdin().is_terminal() && io::stderr().is_terminal(),
    );

    out.note(format!("Logging in to {}", cfg.host));
    let _cred = auth::login_device_flow(
        &cfg,
        &args.client_id,
        args.scopes.as_deref(),
        open_browser,
        debug,
        |device| {
            eprintln!();
            eprintln!(
                "  Open this URL to authenticate: {}",
                device.verification_url()
            );
            eprintln!();
            eprintln!("  User code: {}", device.user_code);
            eprintln!();
            if open_browser {
                eprintln!("  (opening browser automatically; pass --no-browser to suppress)");
            }
            eprintln!("  Waiting for authorization...");
        },
    )
    .await?;

    out.note("Logged in.");
    verify_and_report(&cfg, out, debug).await
}

async fn verify_and_report(cfg: &Config, out: &Output, debug: bool) -> Result<()> {
    let auth = Auth::new(cfg.clone(), debug);
    let resolved = auth.resolve()?;
    let client = Client::new(cfg.api_endpoint(), Some(resolved.token), debug)?;
    match client.get::<Account>("/user", &[]).await {
        Ok(account) => {
            out.line(format!("Logged in to {} as {}", cfg.host, account.login()));
            if let Some(mut cred) = config::load_credential(&cfg.host)? {
                cred.login = Some(account.login().to_string());
                let _ = config::save_credential(&cfg.host, &cred);
            }
            Ok(())
        }
        Err(e) => Err(Error::Auth {
            message: format!("credential stored but rejected by the API: {e}"),
        }),
    }
}

async fn logout(args: &LogoutArgs, cfg: &Config, out: &Output, debug: bool) -> Result<()> {
    if args.all {
        let count = config::delete_all_credentials()?;
        if count > 0 {
            out.line(format!("Logged out of {count} host(s)"));
        } else {
            out.note("No stored credentials to remove");
        }
        return Ok(());
    }
    let cfg = host_for(cfg, args.hostname.as_deref());
    let auth = Auth::new(cfg.clone(), debug);
    if auth.logout().await? {
        out.line(format!("Logged out of {}", cfg.host));
    } else {
        out.note(format!("Not logged in to {}", cfg.host));
    }

    Ok(())
}

async fn status(args: &StatusArgs, cfg: &Config, out: &Output, debug: bool) -> Result<()> {
    let cfg = host_for(cfg, args.hostname.as_deref());
    let auth = Auth::new(cfg.clone(), debug);

    let Ok(resolved) = auth.resolve_fresh().await.or_else(|_| auth.resolve()) else {
        if out.is_json() || args.template.is_some() {
            out.note(format!("You are not logged in to {}", cfg.host));
            out.note(format!(
                "Run `cnb auth login --hostname {}` to authenticate.",
                cfg.host
            ));
        } else {
            out.line(format!("You are not logged in to {}", cfg.host));
            out.line(format!(
                "Run `cnb auth login --hostname {}` to authenticate.",
                cfg.host
            ));
        }
        return Err(Error::Auth {
            message: format!("not logged in to {}", cfg.host),
        });
    };

    let source = resolved.source;
    let mut cred = resolved.credential.clone();
    let mut login_name = who(cred.as_ref()).to_string();
    let mut scopes = cred
        .as_ref()
        .and_then(|c| c.scope.clone())
        .filter(|s| !s.trim().is_empty());
    let mut verified_online = false;

    if !args.offline
        && let Ok(client) = Client::new(cfg.api_endpoint(), Some(resolved.token.clone()), debug)
    {
        if let Ok(account) = client.get::<Account>("/user", &[]).await {
            let fetched = account.login().to_string();
            if fetched != "-" && !fetched.is_empty() {
                login_name = fetched.clone();
                verified_online = true;
                if let Some(c) = cred.as_mut()
                    && c.login.as_deref() != Some(fetched.as_str())
                {
                    c.login = Some(fetched);
                    let _ = config::save_credential(&cfg.host, c);
                }
            }
        }
        if let Ok(intro) = client
            .get::<TokenIntrospect>("/user/token/introspect", &[])
            .await
        {
            verified_online = true;
            if let Some(s) = intro.scope_text() {
                scopes = Some(s);
            }
            if login_name == "(unknown)"
                && let Some(u) = intro.username.filter(|u| !u.is_empty())
            {
                login_name = u;
            }
        }
    }

    let missing_workspace_scopes = scopes.as_deref().map_or_else(Vec::new, missing_ws_scopes);

    let token_path = config::token_path(&cfg.host)?;
    let view = AuthStatusView {
        host: cfg.host.clone(),
        api_endpoint: cfg.api_endpoint(),
        logged_in: true,
        login: login_name.clone(),
        token_source: source.to_string(),
        scopes: scopes.clone(),
        missing_workspace_scopes: missing_workspace_scopes.clone(),
        expires_at: cred.as_ref().and_then(|c| c.expires_at),
        credential_file: (source == TokenSource::Keyring).then(|| token_path.display().to_string()),
        token: args.show_token.then(|| resolved.token.clone()),
        verified_online,
    };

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
    util::emit(out, &view, &fields, args.template.as_deref(), || {
        out.line(&cfg.host);
        out.line(format!("  Logged in as: {login_name}"));
        out.line(format!("  API endpoint: {}", cfg.api_endpoint()));
        out.line(format!("  Token source: {source}"));
        if let Some(scope_str) = &scopes {
            out.line(format!("  Token scopes: {scope_str}"));
            if !missing_workspace_scopes.is_empty() {
                out.line(format!(
                    "  Workspace warning: token may lack scope(s): {}",
                    missing_workspace_scopes.join(", ")
                ));
            }
        }
        if let Some(cred) = &cred {
            out.line(format!("  {}", format_expiry_line(cred.expires_at)));
        }
        if source == TokenSource::Keyring {
            out.line(format!("  Credential file: {}", token_path.display()));
        }
        if args.show_token {
            out.line(format!("  Token: {}", resolved.token));
        }
    })
}

fn format_expiry_line(expires_at: Option<i64>) -> String {
    match expires_at {
        Some(ts) => {
            let remaining = ts - time::now_secs();
            if remaining > 0 {
                format!(
                    "Expires in: {}",
                    time::humanize_duration(remaining).trim_end_matches(" ago")
                )
            } else {
                "Token has expired; run `cnb auth refresh`".to_string()
            }
        }
        None => "Expires: never / unknown".to_string(),
    }
}

fn missing_ws_scopes(scope_str: &str) -> Vec<String> {
    let lower = scope_str.to_lowercase();
    if lower.contains("all") || lower == "*" {
        return Vec::new();
    }

    WORKSPACE_SCOPES
        .iter()
        .filter(|&&req| !lower.contains(req))
        .map(|s| (*s).to_string())
        .collect()
}

fn who(cred: Option<&Credential>) -> &str {
    cred.and_then(|c| c.login.as_deref())
        .filter(|s| !s.is_empty())
        .unwrap_or("(unknown)")
}

async fn refresh(args: &RefreshArgs, cfg: &Config, out: &Output, debug: bool) -> Result<()> {
    let cfg = host_for(cfg, args.hostname.as_deref());
    let auth = Auth::new(cfg.clone(), debug);
    let cred = config::load_credential(&cfg.host)?.ok_or_else(|| Error::Auth {
        message: format!("not logged in to {}", cfg.host),
    })?;
    if !cred.can_refresh() {
        return Err(Error::Auth {
            message: "no refresh token stored; run `cnb auth login`".into(),
        });
    }
    let next = auth.refresh(&cred).await?;
    out.line(format!("Refreshed the token for {}", cfg.host));
    if let Some(ts) = next.expires_at {
        let remaining = (ts - time::now_secs()).max(0);
        out.line(format!(
            "  New expiry: in {}",
            time::humanize_duration(remaining).trim_end_matches(" ago")
        ));
    }

    Ok(())
}

async fn token(args: &TokenArgs, cfg: &Config, debug: bool) -> Result<()> {
    let cfg = host_for(cfg, args.hostname.as_deref());
    let auth = Auth::new(cfg.clone(), debug);
    match auth.resolve_fresh().await {
        Ok(resolved) => {
            println!("{}", resolved.token);
            Ok(())
        }
        Err(_) if args.secure_storage => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostname_flag_overrides_config_unless_blank() {
        let cfg = Config {
            host: "cnb.cool".into(),
            ..Config::default()
        };
        assert_eq!(
            host_for(&cfg, Some("https://api.example.com/")).host,
            "example.com"
        );
        assert_eq!(host_for(&cfg, Some("  ")).host, "cnb.cool");
        assert_eq!(host_for(&cfg, None).host, "cnb.cool");
    }

    #[test]
    fn browser_flags_match_gh_conventions() {
        assert!(!should_open_browser(true, true, true));
        assert!(should_open_browser(true, false, false));
        assert!(should_open_browser(false, false, true));
        assert!(!should_open_browser(false, false, false));
    }

    #[test]
    fn workspace_scope_checker_identifies_missing_scopes() {
        assert!(
            missing_ws_scopes("account-engage:rw repo-cnb-trigger:rw repo-cnb-detail:r").is_empty()
        );
        assert_eq!(
            missing_ws_scopes("repo-code:r,account-engage:r"),
            vec!["repo-cnb-trigger", "repo-cnb-detail"]
        );
    }

    #[test]
    fn who_falls_back_to_unknown() {
        assert_eq!(who(None), "(unknown)");
        let cred = Credential {
            access_token: "t".into(),
            refresh_token: None,
            expires_at: None,
            token_type: None,
            scope: None,
            platform_url: "https://cnb.cool".into(),
            client_id: DEFAULT_CLIENT_ID.into(),
            login_host: None,
            login: Some("alice".into()),
        };
        assert_eq!(who(Some(&cred)), "alice");
    }

    #[test]
    fn status_args_support_jq_template_and_show_token_without_collision() {
        use clap::Parser;

        #[derive(Debug, Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: AuthArgs,
        }

        let parsed = Wrapper::try_parse_from([
            "auth",
            "status",
            "-t",
            "-q",
            ".login",
            "--template",
            "{{.login}}",
        ])
        .unwrap();
        match parsed.args.command {
            Some(AuthCommand::Status(s)) => {
                assert!(s.show_token);
                assert_eq!(s.jq.as_deref(), Some(".login"));
                assert_eq!(s.template.as_deref(), Some("{{.login}}"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
