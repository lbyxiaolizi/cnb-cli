//! Per-invocation context shared by every command.

use std::env;
use std::path::PathBuf;

use crate::api::client::Client;
use crate::auth::Auth;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::output::Output;
use crate::repo::{self, REPO_SLUG_ENV, RepoRef};

/// Everything a command needs, resolved once at startup.
pub struct Context {
    pub cfg: Config,
    pub out: Output,
    /// Client authenticated with the best available token.
    pub client: Client,
    /// Auth handler used to build `client`.
    #[allow(dead_code)]
    pub auth: Auth,
    /// Working directory captured so commands stay testable.
    pub cwd: PathBuf,
    pub debug: bool,
    /// Global `--repo` value when supplied.
    pub repo_override: Option<String>,
}

impl Context {
    /// Build the context, resolving credentials unless `require_auth` is false.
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
            Err(err) if !require_auth => {
                if debug {
                    eprintln!("[debug] no credentials: {err}");
                }
                None
            }
            Err(err) => return Err(err),
        };
        let client = Client::new(cfg.api_endpoint(), token, debug)?;
        Ok(Self {
            cfg,
            out,
            client,
            auth,
            cwd,
            debug,
            repo_override,
        })
    }

    pub fn host(&self) -> &str {
        &self.cfg.host
    }

    pub async fn repo(&self, flag: Option<&str>) -> Result<RepoRef> {
        let flag = flag.or(self.repo_override.as_deref());
        repo::resolve(flag, &self.cfg.host, &self.cwd)
    }

    /// Resolve a repository, falling back to `CNB_REPO_SLUG` in pipelines
    /// when no explicit `--repo` flag was passed.
    pub async fn repo_with_env(&self, flag: Option<&str>) -> Result<RepoRef> {
        let has_explicit = flag
            .or(self.repo_override.as_deref())
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
        match self.repo(flag).await {
            Ok(r) => Ok(r),
            Err(err) if has_explicit => Err(err),
            Err(err) => {
                if let Ok(slug) = env::var(REPO_SLUG_ENV)
                    && !slug.trim().is_empty()
                {
                    return repo::parse_slug(&slug);
                }
                Err(err)
            }
        }
    }

    /// API path for a repository-scoped resource with `{repo}` expanded.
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

    /// Require a PR or issue number from a flag or CI env var.
    pub fn number_from(&self, flag: Option<&str>, env_key: &str) -> Result<String> {
        if let Some(n) = flag.map(str::trim).filter(|n| !n.is_empty()) {
            return Ok(n.trim_start_matches('#').to_string());
        }
        if let Ok(n) = env::var(env_key) {
            let n = n.trim();
            if !n.is_empty() {
                return Ok(n.trim_start_matches('#').to_string());
            }
        }
        Err(Error::Usage {
            message: format!("no number given: pass it as an argument, or set {env_key}"),
        })
    }

    /// Print a URL in table mode only.
    pub fn print_url(&self, url: &str) {
        self.out.line(url);
    }
}
