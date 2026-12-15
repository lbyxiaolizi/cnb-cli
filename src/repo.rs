//! Resolving the target repository from git context, flags, and CI env.
//!
//! Precedence, highest first:
//! 1. `--repo owner/name`
//! 2. `CNB_REPO_SLUG` (injected by CNB pipelines)
//! 3. The `origin` remote of the current git checkout, then any other remote
//!    that points at the configured host.
//!
//! CNB git URLs are just repo page URLs (`https://cnb.cool/owner/name`), and
//! the platform does not support SSH, so only `https` and `http` remotes are
//! recognized. SSH-looking remotes produce a targeted hint rather than a
//! generic failure.

use std::path::Path;

use crate::error::{Error, Result};

/// Environment variable CNB pipelines set to the current repo slug.
pub const REPO_SLUG_ENV: &str = "CNB_REPO_SLUG";

/// A parsed `owner/name` pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRef {
    pub owner: String,
    pub name: String,
}

impl RepoRef {
    pub fn new(owner: impl Into<String>, name: impl Into<String>) -> Self {
        RepoRef {
            owner: owner.into(),
            name: name.into(),
        }
    }

    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    pub fn web_url(&self, host: &str) -> String {
        format!("https://{}/{}/{}", host, self.owner, self.name)
    }

    /// API path template argument: everything the OpenAPI `{repo}` placeholder
    /// expects is the full slug.
    pub fn slug(&self) -> String {
        self.full_name()
    }
}

impl std::fmt::Display for RepoRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.full_name())
    }
}

/// Parse `owner/name`, rejecting empty segments and stray slashes.
pub fn parse_slug(s: &str) -> Result<RepoRef> {
    let s = s.trim().trim_end_matches('/');
    let s = s.strip_suffix(".git").unwrap_or(s);
    let parts: Vec<&str> = s.split('/').filter(|p| !p.is_empty()).collect();
    match parts.as_slice() {
        [owner, name] => Ok(RepoRef::new(*owner, *name)),
        _ => Err(Error::Usage {
            message: format!("invalid repository \"{s}\": expected the form OWNER/REPO"),
        }),
    }
}

/// Extract `owner/name` from any CNB URL form:
/// `https://cnb.cool/owner/name`, `…/owner/name.git`, `…/owner/name/-/tree/main`.
pub fn parse_repo_url(url: &str) -> Option<RepoRef> {
    let trimmed = url.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let mut segments = rest.split('/').skip(1).filter(|s| !s.is_empty());
    let owner = segments.next()?;
    let name = segments.next()?;
    let name = name.strip_suffix(".git").unwrap_or(name).to_string();
    if owner.is_empty() || name.is_empty() {
        return None;
    }
    Some(RepoRef::new(owner, name))
}

/// True when the URL is an ssh/scp-style remote, which CNB cannot serve.
pub fn is_ssh_remote(url: &str) -> bool {
    let t = url.trim();
    if t.starts_with("ssh://") || t.starts_with("git+ssh://") {
        return true;
    }
    // scp-like syntax: [user@]host:path
    let head = t.split(':').next().unwrap_or("");
    head.contains('@') && !t.contains("://")
}

/// Locate the repository root by walking up for `.git`.
pub fn find_repo_root(start: &Path) -> Option<std::path::PathBuf> {
    let mut dir = if start.is_file() {
        start.parent()?.to_path_buf()
    } else {
        start.to_path_buf()
    };
    loop {
        if dir.join(".git").exists() {
            return Some(dir);
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// Read the active local branch name from `.git/HEAD` (`ref: refs/heads/<branch>`)
/// in pure Rust without spawning `git`. Returns `None` outside a git checkout or
/// when `HEAD` is detached.
pub fn current_branch(cwd: &Path) -> Option<String> {
    let root = find_repo_root(cwd)?;
    let dot_git = root.join(".git");
    let git_dir = if dot_git.is_file() {
        let raw = std::fs::read_to_string(&dot_git).ok()?;
        let rel = raw.trim().strip_prefix("gitdir:")?.trim();
        let p = Path::new(rel);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            root.join(p)
        }
    } else {
        dot_git
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let branch = head.trim().strip_prefix("ref: refs/heads/")?.trim();
    if branch.is_empty() {
        None
    } else {
        Some(branch.to_string())
    }
}

/// All configured remotes as `(name, url)` pairs, read from `.git/config`
/// without shelling out to git.
///
/// Depends on git's config *file* layout, which has been stable for over a
/// decade; a `git` binary is not required for the common case.
pub fn git_remotes(repo_root: &Path) -> Result<Vec<(String, String)>> {
    let config_path = repo_root.join(".git").join("config");
    if !config_path.exists() {
        return Ok(vec![]);
    }
    let raw = std::fs::read_to_string(&config_path).map_err(|e| Error::Io {
        message: format!("could not read {}", config_path.display()),
        source: e,
    })?;
    Ok(parse_git_config_remotes(&raw))
}

/// Minimal parser for the `[remote "name"]` sections of a git config file.
pub fn parse_git_config_remotes(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut current: Option<String> = None;
    for line in raw.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            // Any new section ends the previous remote block.
            current = None;
            let inner = line.trim_start_matches('[').trim_end_matches(']');
            let mut parts = inner.splitn(2, ' ');
            if parts.next().map(|s| s.trim()) == Some("remote") {
                let quoted = parts.next().unwrap_or("").trim();
                current = Some(quoted.trim_matches('"').to_string());
            }
            continue;
        }
        let Some(name) = current.clone() else {
            continue;
        };
        if let Some((key, value)) = line.split_once('=') {
            if key.trim() == "url" {
                let url = value.trim().trim_matches('"');
                if !url.is_empty() {
                    out.push((name, url.to_string()));
                }
                current = None;
            }
        }
    }
    out
}

/// Resolve the repository for a command.
///
/// `flag` is the user-supplied `--repo`; `host` selects which remote wins when
/// several point at different forges.
pub fn resolve(flag: Option<&str>, host: &str, cwd: &Path) -> Result<RepoRef> {
    if let Some(flag) = flag.filter(|s| !s.trim().is_empty()) {
        let trimmed = flag.trim();
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            if let Some(repo) = parse_repo_url(trimmed) {
                return Ok(repo);
            }
        }
        return parse_slug(trimmed);
    }
    if let Ok(slug) = std::env::var(REPO_SLUG_ENV) {
        if !slug.trim().is_empty() {
            return parse_slug(&slug);
        }
    }
    let root = find_repo_root(cwd).ok_or_else(|| Error::RepoUnresolved {
        message: "not a git repository".into(),
        hint: Some(
            "run inside a CNB checkout, pass --repo OWNER/REPO, or set CNB_REPO_SLUG".into(),
        ),
    })?;
    let remotes = git_remotes(&root)?;
    if remotes.is_empty() {
        return Err(Error::RepoUnresolved {
            message: "no git remotes configured".into(),
            hint: Some("add a remote: git remote add origin https://cnb.cool/OWNER/REPO".into()),
        });
    }

    // Host match wins: a checkout can carry both a GitHub and a CNB remote,
    // and only one of them can be the intended target.
    if let Some((_, url)) = remotes.iter().find(|(_, url)| url_matches_host(url, host)) {
        if let Some(repo) = parse_repo_url(url) {
            return Ok(repo);
        }
    }

    // Then `origin`, then any other parseable remote.
    let ordered: Vec<&(String, String)> = remotes
        .iter()
        .filter(|(_, url)| !is_ssh_remote(url))
        .collect();
    let mut preferred: Vec<&(String, String)> = ordered
        .iter()
        .filter(|(n, _)| n == "origin")
        .copied()
        .collect();
    preferred.extend(ordered.iter().filter(|(n, _)| n != "origin").copied());

    for (_, url) in preferred {
        if let Some(repo) = parse_repo_url(url) {
            return Ok(repo);
        }
    }

    let ssh_only = remotes.iter().any(|(_, url)| is_ssh_remote(url));
    Err(Error::RepoUnresolved {
        message: format!(
            "could not determine the CNB repository from git remotes in {}",
            root.display()
        ),
        hint: Some(if ssh_only {
            "CNB only supports HTTPS remotes; add one with: git remote add origin https://cnb.cool/OWNER/REPO".into()
        } else {
            "pass --repo OWNER/REPO".into()
        }),
    })
}

/// True when `url` targets `host` (or its `api.` subdomain).
fn url_matches_host(url: &str, host: &str) -> bool {
    let t = url.trim();
    let host_part = t
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(t)
        .split('/')
        .next()
        .unwrap_or("");
    let host_part = host_part.split('@').next_back().unwrap_or(host_part);
    let host_part = host_part.split(':').next().unwrap_or(host_part);
    host_part == host || host_part == format!("api.{host}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_parsing_accepts_urls_and_rejects_junk() {
        assert_eq!(
            parse_slug("cnb/cnb-cli").unwrap(),
            RepoRef::new("cnb", "cnb-cli")
        );
        let err = parse_slug("https://cnb.cool/cnb/cnb-cli").unwrap_err();
        assert!(
            err.to_string().contains("expected the form OWNER/REPO"),
            "unexpected message: {err}"
        );
        assert!(parse_slug("onlyone").is_err());
        assert!(parse_slug("a/b/c").is_err());
        // .git suffixes and trailing slashes are tolerated.
        assert_eq!(
            parse_slug("cnb/cnb-cli.git").unwrap(),
            RepoRef::new("cnb", "cnb-cli")
        );
        assert_eq!(
            parse_slug("cnb/cnb-cli/").unwrap(),
            RepoRef::new("cnb", "cnb-cli")
        );
    }

    #[test]
    fn repo_urls_of_every_supported_shape() {
        for url in [
            "https://cnb.cool/cnb/cnb-cli",
            "https://cnb.cool/cnb/cnb-cli.git",
            "https://cnb.cool/cnb/cnb-cli/-/tree/main",
            "http://cnb.cool/cnb/cnb-cli",
        ] {
            let got = parse_repo_url(url).unwrap_or_else(|| panic!("failed: {url}"));
            assert_eq!(got, RepoRef::new("cnb", "cnb-cli"), "for {url}");
        }
        assert!(parse_repo_url("git@github.com:foo/bar.git").is_none());
    }

    #[test]
    fn ssh_remotes_are_detected() {
        assert!(is_ssh_remote("git@github.com:foo/bar.git"));
        assert!(is_ssh_remote("ssh://git@cnb.cool/foo/bar"));
        assert!(!is_ssh_remote("https://cnb.cool/foo/bar"));
    }

    #[test]
    fn git_config_parsing_handles_quotes_and_multiple_remotes() {
        let cfg = r#"
[core]
	repositoryformatversion = 0
[remote "origin"]
	url = https://cnb.cool/cnb/cnb-cli
	fetch = +refs/heads/*:refs/remotes/origin/*
[remote "upstream"]
	url = https://github.com/some/other.git
	fetch = +refs/heads/*:refs/remotes/upstream/*
[branch "main"]
	remote = origin
"#;
        let remotes = parse_git_config_remotes(cfg);
        // Exactly two remotes; `remote = origin` under [branch] must not count.
        assert_eq!(remotes.len(), 2);
        assert_eq!(
            remotes[0],
            ("origin".into(), "https://cnb.cool/cnb/cnb-cli".into())
        );
        assert_eq!(
            remotes[1],
            (
                "upstream".into(),
                "https://github.com/some/other.git".into()
            )
        );
    }
    #[test]
    fn host_matching_prefers_the_configured_host() {
        assert!(url_matches_host("https://cnb.cool/a/b", "cnb.cool"));
        assert!(url_matches_host("https://api.cnb.cool/a/b", "cnb.cool"));
        assert!(!url_matches_host("https://github.com/a/b", "cnb.cool"));
    }

    #[test]
    fn resolve_prefers_the_flag() {
        let got = resolve(Some("foo/bar"), "cnb.cool", Path::new("/nonexistent")).unwrap();
        assert_eq!(got, RepoRef::new("foo", "bar"));

        let from_https = resolve(
            Some("https://cnb.cool/foo/bar.git"),
            "cnb.cool",
            Path::new("/nonexistent"),
        )
        .unwrap();
        assert_eq!(from_https, RepoRef::new("foo", "bar"));

        let from_http = resolve(
            Some("http://cnb.cool/foo/bar/-/tree/main"),
            "cnb.cool",
            Path::new("/nonexistent"),
        )
        .unwrap();
        assert_eq!(from_http, RepoRef::new("foo", "bar"));
    }

    #[test]
    fn current_branch_reads_head_and_handles_detached() {
        let dir = std::env::temp_dir().join(format!(
            "cnb-repo-branch-test-{}-{}",
            std::process::id(),
            crate::time::now_secs()
        ));
        let git_dir = dir.join(".git");
        let sub_dir = dir.join("nested").join("dir");
        std::fs::create_dir_all(&git_dir).unwrap();
        std::fs::create_dir_all(&sub_dir).unwrap();

        std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/feature/ws\n").unwrap();
        assert_eq!(current_branch(&sub_dir).as_deref(), Some("feature/ws"));

        // Detached HEAD returns None.
        std::fs::write(
            git_dir.join("HEAD"),
            "0123456789abcdef0123456789abcdef01234567\n",
        )
        .unwrap();
        assert_eq!(current_branch(&sub_dir), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_fails_clearly_outside_a_repo() {
        let err = resolve(None, "cnb.cool", Path::new("/")).unwrap_err();
        assert!(matches!(err, Error::RepoUnresolved { .. }));
    }

    #[test]
    fn display_is_the_slug() {
        assert_eq!(RepoRef::new("a", "b").to_string(), "a/b");
        assert_eq!(
            RepoRef::new("a", "b").web_url("cnb.cool"),
            "https://cnb.cool/a/b"
        );
    }
}
