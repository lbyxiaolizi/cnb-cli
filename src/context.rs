//! Per-invocation context shared by every command.
//!
//! Built once in `main` from the global flags; commands receive it by
//! reference and use it to talk to the API, resolve the target repository,
//! and emit output.

use std::path::PathBuf;

use crate::api::client::Client;
use crate::auth::Auth;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::output::Output;
use crate::repo::{REPO_SLUG_ENV, RepoRef};

/// Everything a command needs, resolved once at startup.
#[allow(dead_code)]
pub struct Context {
    #[allow(dead_code)]
    pub cfg: Config,
    pub out: Output,
    /// Client already authenticated with the best available token.
    pub client: Client,
    /// Resolved upstream (auth + refresh) used to build `client`.
    pub auth: Auth,
    /// Working directory, captured so tests can point it at a fixture.
    pub cwd: PathBuf,
    pub debug: bool,
    /// `--repo` value, if the user passed one globally.
    pub repo_override: Option<String>,
}

impl Context {
    /// Build the context, resolving credentials unless the command runs
    /// without them (`cnb auth login`, `cnb auth status`).
    pub async fn new(
        cfg: Config,
        out: Output,
        cwd: PathBuf,
        debug: bool,
        repo_override: Option<String>,
        require_auth: bool,
    ) -> Result<Self> {
        let auth = Auth::new(cfg.clone(), debug);
        let token = match auth.resolve_fresh().await {
            Ok(resolved) => Some(resolved.token),
            Err(e) if !require_auth => {
                if debug {
                    eprintln!("[debug] no credentials: {e}");
                }
                None
            }
            Err(e) => return Err(e),
        };
        let client = Client::new(cfg.api_endpoint(), token, debug)?;
        Ok(Context {
            cfg,
            out,
            client,
            auth,
            cwd,
            debug,
            repo_override,
        })
    }

    /// Host this context targets, e.g. `cnb.cool`.
    pub fn host(&self) -> &str {
        &self.cfg.host
    }

    /// API path prefix for the resolved repository.
    pub async fn repo(&self, flag: Option<&str>) -> Result<RepoRef> {
        let flag = flag.or(self.repo_override.as_deref());
        crate::repo::resolve(flag, &self.cfg.host, &self.cwd)
    }

    /// Repository for commands that read CNB pipeline env vars as fallback.
    pub async fn repo_with_env(&self, flag: Option<&str>) -> Result<RepoRef> {
        match self.repo(flag).await {
            Ok(r) => Ok(r),
            Err(e) => {
                // Pipelines expose CNB_REPO_SLUG; surface it as the hint.
                if let Ok(slug) = std::env::var(REPO_SLUG_ENV) {
                    if !slug.trim().is_empty() {
                        return crate::repo::parse_slug(&slug);
                    }
                }
                Err(e)
            }
        }
    }

    /// API path for a repository-scoped resource, with `{repo}` expanded.
    pub fn repo_path(&self, repo: &RepoRef, suffix: &str) -> String {
        format!("/{}/-/{}", repo.slug(), suffix.trim_start_matches('/'))
    }

    /// Web URL for a repository-scoped resource.
    pub fn repo_url(&self, repo: &RepoRef, suffix: &str) -> String {
        let suffix = suffix.trim_start_matches('/');
        if suffix.is_empty() {
            repo.web_url(&self.cfg.host)
        } else {
            format!("{}/{suffix}", repo.web_url(&self.cfg.host))
        }
    }

    /// Require a numeric PR/issue number from a flag or CI env var.
    pub fn number_from(&self, flag: Option<&str>, env_key: &str) -> Result<String> {
        if let Some(n) = flag.map(str::trim).filter(|n| !n.is_empty()) {
            return Ok(n.trim_start_matches('#').to_string());
        }
        if let Ok(n) = std::env::var(env_key) {
            let n = n.trim();
            if !n.is_empty() {
                return Ok(n.trim_start_matches('#').to_string());
            }
        }
        Err(Error::Usage {
            message: format!("no number given: pass it as an argument, or set {env_key}"),
        })
    }

    /// Print the URL a command would open, in table mode only.
    pub fn print_url(&self, url: &str) {
        self.out.line(url);
    }
}
