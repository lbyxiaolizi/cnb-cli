//! Local git checkout for merge requests (`cnb pr checkout` and `cnb co`).

use std::path::Path;
use std::process::{Command, Stdio};

use super::args::CheckoutArgs;
use super::{PR_HEAD_REF, PR_MERGE_REF, clean};
use crate::api::model::PullRequest;
use crate::cmd::util;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::repo;

/// Public entry point for top-level `cnb co` (`cnb pr checkout` shortcut).
pub async fn run_checkout(args: &CheckoutArgs, ctx: &Context) -> Result<()> {
    let repo_ref = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;

    let root = repo::find_repo_root(&ctx.cwd).ok_or_else(|| Error::Usage {
        message: "not inside a git repository; run `cnb pr checkout` from a checkout".into(),
    })?;

    let git = which_git()?;
    let remotes = repo::git_remotes(&root)?;
    let remote = select_remote(&remotes, args.remote.as_deref(), ctx.host())?;
    let ref_kind = if args.merge_ref {
        PR_MERGE_REF
    } else {
        PR_HEAD_REF
    };
    let remote_ref = ref_kind.replace("{number}", &number);

    let branch = match clean(args.branch.as_deref()) {
        Some(b) => b,
        None => {
            let path = ctx.repo_path(&repo_ref, &format!("pulls/{number}"));
            let pr: PullRequest = ctx.client.get(&path, &[]).await?;
            let head = pr.head_ref().to_string();
            if head == "?" || head.is_empty() {
                return Err(Error::Usage {
                    message: "could not determine the source branch; pass --branch".into(),
                });
            }
            head
        }
    };

    let checkout_step = if args.force {
        vec!["checkout".to_string(), "-B".to_string(), branch.clone()]
    } else {
        vec!["checkout".to_string(), branch.clone()]
    };
    let steps = vec![
        vec![
            "fetch".to_string(),
            remote,
            format!("{remote_ref}:{branch}"),
        ],
        checkout_step,
    ];

    if args.dry_run {
        for step in &steps {
            let mut line = "git".to_string();
            for part in step {
                line.push(' ');
                line.push_str(&util::shell_quote(part));
            }
            ctx.out.line(line);
        }
        return Ok(());
    }

    for step in &steps {
        let status = Command::new(&git).args(step).current_dir(&root).status();
        match status {
            Ok(s) if s.success() => {}
            Ok(s) => {
                return Err(Error::Usage {
                    message: format!(
                        "git {} failed ({}); the remote may not expose {}",
                        step.join(" "),
                        s,
                        remote_ref
                    ),
                });
            }
            Err(source) => {
                return Err(Error::Io {
                    message: format!("could not run git {}", step[0]),
                    source,
                });
            }
        }
    }

    ctx.out.line(format!(
        "switched to branch '{branch}' tracking merge request #{number}"
    ));
    Ok(())
}

fn which_git() -> Result<String> {
    for candidate in ["/usr/bin/git", "/usr/local/bin/git"] {
        if Path::new(candidate).exists() {
            return Ok(candidate.to_string());
        }
    }
    let ok = Command::new("git")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if ok {
        return Ok("git".to_string());
    }
    Err(Error::Usage {
        message: "git is required for `cnb pr checkout` but was not found".into(),
    })
}

fn select_remote(remotes: &[(String, String)], wanted: Option<&str>, host: &str) -> Result<String> {
    if let Some(name) = wanted.map(str::trim).filter(|s| !s.is_empty()) {
        if remotes.iter().any(|(n, _)| n == name) {
            return Ok(name.to_string());
        }
        return Err(Error::Usage {
            message: format!(
                "no such remote {name:?}; configured: {}",
                remotes
                    .iter()
                    .map(|(n, _)| n.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        });
    }
    remotes
        .iter()
        .find(|(_, url)| remote_matches_host(url, host))
        .or_else(|| remotes.iter().find(|(n, _)| n == "origin"))
        .map(|(n, _)| n.clone())
        .ok_or_else(|| Error::Usage {
            message: "no git remote points at this CNB host; pass --remote".into(),
        })
}

// Mirrors the host check in `crate::repo`, which is private there
fn remote_matches_host(url: &str, host: &str) -> bool {
    let t = url.trim();
    let host_part = t
        .split_once("://")
        .map_or(t, |(_, rest)| rest)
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
    fn pr_refs_expand_the_number() {
        assert_eq!(PR_HEAD_REF.replace("{number}", "42"), "refs/pull/42/head");
        assert_eq!(PR_MERGE_REF.replace("{number}", "42"), "refs/pull/42/merge");
    }

    #[test]
    fn select_remote_prefers_cnb_then_origin_and_honors_explicit() {
        let remotes = vec![
            (
                "upstream".to_string(),
                "https://github.com/foo/bar".to_string(),
            ),
            ("origin".to_string(), "https://cnb.cool/foo/bar".to_string()),
        ];
        assert_eq!(select_remote(&remotes, None, "cnb.cool").unwrap(), "origin");
        assert_eq!(
            select_remote(&remotes, Some("upstream"), "cnb.cool").unwrap(),
            "upstream"
        );
        assert!(select_remote(&remotes, Some("nope"), "cnb.cool").is_err());

        let non_cnb = vec![(
            "gitlab".to_string(),
            "https://gitlab.com/foo/bar".to_string(),
        )];
        assert!(select_remote(&non_cnb, None, "cnb.cool").is_err());

        let with_origin = vec![
            (
                "gitlab".to_string(),
                "https://gitlab.com/foo/bar".to_string(),
            ),
            (
                "origin".to_string(),
                "https://example.com/foo/bar".to_string(),
            ),
        ];
        assert_eq!(
            select_remote(&with_origin, None, "cnb.cool").unwrap(),
            "origin"
        );
    }
}
