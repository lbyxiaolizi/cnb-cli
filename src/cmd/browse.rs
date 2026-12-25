//! Open the current repository or one of its resources in a web browser.
//!
//! URLs are built locally except when resolving a bare numeric argument, which
//! probes `pulls/{number}` and `issues/{number}`.

use clap::{Args, Subcommand};
use serde_json::Value;

use crate::cmd::{issue, pr, util};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::repo::RepoRef;

#[derive(Debug, Args)]
pub struct BrowseArgs {
    #[command(subcommand)]
    pub command: Option<BrowseCommand>,

    #[command(flatten)]
    pub open: OpenArgs,
}

#[derive(Debug, Subcommand)]
pub enum BrowseCommand {
    /// Open the repository, or one of its resources, in a browser
    Open(OpenArgs),

    /// Open a merge request in a browser
    Pr(NumberArgs),

    /// Open an issue in a browser
    Issue(NumberArgs),
}

#[derive(Debug, Args)]
pub struct OpenArgs {
    /// A merge request or issue number, e.g. `42` or `#42`
    #[arg(value_name = "NUMBER")]
    pub number: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Open the tree view for this branch
    #[arg(short = 'b', long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Open this commit
    #[arg(long, value_name = "SHA")]
    pub commit: Option<String>,

    /// Open the issue list
    #[arg(long)]
    pub issues: bool,

    /// Open the merge request list
    #[arg(long, visible_alias = "pulls")]
    pub prs: bool,

    /// Open the release list
    #[arg(long)]
    pub releases: bool,

    /// Open the repository settings
    #[arg(long)]
    pub settings: bool,

    /// Open the pipeline list
    #[arg(long, visible_alias = "actions")]
    pub pipelines: bool,

    /// Open the cloud-native workspaces list
    #[arg(long)]
    pub workspaces: bool,

    /// Print the URL instead of opening a browser
    #[arg(short = 'n', long)]
    pub no_browser: bool,
}

#[derive(Debug, Args)]
pub struct NumberArgs {
    /// Merge request or issue number; defaults to the number in the environment
    #[arg(value_name = "NUMBER")]
    pub number: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Print the URL instead of opening a browser
    #[arg(short = 'n', long)]
    pub no_browser: bool,
}

pub async fn run(args: &BrowseArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        Some(BrowseCommand::Open(a)) => {
            let merged = merge_open_args(a, &args.open);
            open(&merged, ctx).await
        }
        Some(BrowseCommand::Pr(a)) => {
            let merged = NumberArgs {
                number: a.number.clone(),
                repo: a.repo.clone().or_else(|| args.open.repo.clone()),
                no_browser: a.no_browser || args.open.no_browser,
            };
            open_pr(&merged, ctx).await
        }
        Some(BrowseCommand::Issue(a)) => {
            let merged = NumberArgs {
                number: a.number.clone(),
                repo: a.repo.clone().or_else(|| args.open.repo.clone()),
                no_browser: a.no_browser || args.open.no_browser,
            };
            open_issue(&merged, ctx).await
        }
        None => open(&args.open, ctx).await,
    }
}

fn merge_open_args(sub: &OpenArgs, top: &OpenArgs) -> OpenArgs {
    OpenArgs {
        number: sub.number.clone().or_else(|| top.number.clone()),
        repo: sub.repo.clone().or_else(|| top.repo.clone()),
        branch: sub.branch.clone().or_else(|| top.branch.clone()),
        commit: sub.commit.clone().or_else(|| top.commit.clone()),
        issues: sub.issues || top.issues,
        prs: sub.prs || top.prs,
        releases: sub.releases || top.releases,
        settings: sub.settings || top.settings,
        pipelines: sub.pipelines || top.pipelines,
        workspaces: sub.workspaces || top.workspaces,
        no_browser: sub.no_browser || top.no_browser,
    }
}

async fn open(args: &OpenArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;

    let raw_number = args
        .number
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let suffix = if let Some(raw) = raw_number {
        let Some(number) = number_arg(Some(raw)) else {
            return Err(Error::Usage {
                message: format!(
                    "invalid target '{raw}': expected a merge request or issue number, or a subcommand (open, pr, issue)"
                ),
            });
        };
        let n = number.to_string();
        if pull_number_exists(ctx, &repo, &n).await? {
            format!("-/pulls/{n}")
        } else if issue_number_exists(ctx, &repo, &n).await? {
            format!("-/issues/{n}")
        } else {
            return Err(Error::Usage {
                message: format!("no merge request or issue #{n} in {}", repo.full_name()),
            });
        }
    } else {
        // `--branch` takes precedence over tab-selecting section flags
        match branch(args)? {
            Some(suffix) => suffix,
            None => section(args).ok_or_else(|| Error::Usage {
                message: "too many sections: pass at most one of --issues, --prs, --releases, --settings, --pipelines, --workspaces".into(),
            })?,
        }
    };

    finish(ctx, &repo, &suffix, args.no_browser)
}

fn branch(args: &OpenArgs) -> Result<Option<String>> {
    match (
        args.branch
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
        args.commit
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
    ) {
        (Some(_), Some(_)) => Err(Error::Usage {
            message: "pass either --branch or --commit, not both".into(),
        }),
        (Some(branch), None) => {
            validate_branch(branch)?;
            Ok(Some(format!("-/tree/{}", util::encode_path(branch))))
        }
        (None, Some(sha)) => {
            validate_commit(sha)?;
            Ok(Some(format!("-/commit/{}", util::encode_path(sha))))
        }
        (None, None) => Ok(None),
    }
}

// Returns `None` when more than one section flag is set so callers report a usage error
fn section(args: &OpenArgs) -> Option<String> {
    let mut found = None;
    for (set, suffix) in [
        (args.issues, "-/issues"),
        (args.prs, "-/pulls"),
        (args.releases, "-/releases"),
        (args.settings, "-/settings"),
        (args.pipelines, "-/pipelines"),
        (args.workspaces, "-/workspaces"),
    ] {
        if set {
            if found.is_some() {
                return None;
            }
            found = Some(suffix);
        }
    }

    Some(found.unwrap_or("").to_string())
}

async fn open_pr(args: &NumberArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), pr::PR_NUMBER_ENV)?;

    finish(ctx, &repo, &format!("-/pulls/{number}"), args.no_browser)
}

async fn open_issue(args: &NumberArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), issue::ISSUE_NUMBER_ENV)?;

    finish(ctx, &repo, &format!("-/issues/{number}"), args.no_browser)
}

fn number_arg(raw: Option<&str>) -> Option<u64> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }

    raw.trim_start_matches('#').parse::<u64>().ok()
}

fn validate_branch(branch: &str) -> Result<()> {
    if branch.contains("..") {
        return Err(Error::Usage {
            message: format!("invalid branch name '{branch}': contains '..'"),
        });
    }

    Ok(())
}

fn validate_commit(sha: &str) -> Result<()> {
    let ok = (4..=40).contains(&sha.len()) && sha.bytes().all(|b| b.is_ascii_hexdigit());
    if !ok {
        return Err(Error::Usage {
            message: format!("invalid commit '{sha}': expected 4 to 40 hex characters"),
        });
    }

    Ok(())
}

async fn pull_number_exists(ctx: &Context, repo: &RepoRef, number: &str) -> Result<bool> {
    exists(ctx, &ctx.repo_path(repo, &format!("pulls/{number}"))).await
}

async fn issue_number_exists(ctx: &Context, repo: &RepoRef, number: &str) -> Result<bool> {
    exists(ctx, &ctx.repo_path(repo, &format!("issues/{number}"))).await
}

async fn exists(ctx: &Context, path: &str) -> Result<bool> {
    match ctx.client.get::<Value>(path, &[]).await {
        Ok(_) => Ok(true),
        // Some deployments reply 400 for missing numbers, so keep probing issues
        Err(Error::Api {
            status: 404 | 400, ..
        }) => Ok(false),
        Err(e) => Err(e),
    }
}

fn finish(ctx: &Context, repo: &RepoRef, suffix: &str, no_browser: bool) -> Result<()> {
    let url = ctx.repo_url(repo, suffix);
    if no_browser {
        println!("{url}");
    } else {
        util::open_browser(&ctx.cfg, &url)?;
        ctx.print_url(&url);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use clap::{Command, Parser};

    use super::*;
    use crate::api::client::Client;
    use crate::auth::Auth;
    use crate::config::Config;
    use crate::output::{Format, Output};

    fn test_context() -> Context {
        Context {
            cfg: Config {
                host: "cnb.cool".into(),
                ..Config::default()
            },
            out: Output::new(Format::Table, false, None),
            client: Client::new("https://api.cnb.cool", None, false).unwrap(),
            auth: Auth::new(Config::default(), false),
            cwd: PathBuf::from("."),
            debug: false,
            repo_override: None,
        }
    }

    fn open_args() -> OpenArgs {
        OpenArgs {
            number: None,
            repo: None,
            branch: None,
            commit: None,
            issues: false,
            prs: false,
            releases: false,
            settings: false,
            pipelines: false,
            workspaces: false,
            no_browser: false,
        }
    }

    fn browse_surface() -> Command {
        <BrowseArgs as Args>::augment_args(Command::new("browse"))
    }

    fn assert_surface_is_valid() {
        let root = browse_surface();
        root.clone().debug_assert();
        for sub in root.get_subcommands() {
            sub.clone().debug_assert();
        }
    }

    #[test]
    fn repo_home_is_the_default_target() {
        let ctx = test_context();
        let repo = RepoRef::new("acme", "widget");
        let args = open_args();
        assert_eq!(section(&args), Some(String::new()));
        assert_eq!(
            ctx.repo_url(&repo, &section(&args).unwrap()),
            "https://cnb.cool/acme/widget"
        );
    }

    #[test]
    fn section_flags_map_to_dash_pages() {
        let ctx = test_context();
        let repo = RepoRef::new("acme", "widget");
        let expected = [
            ("issues", "https://cnb.cool/acme/widget/-/issues"),
            ("prs", "https://cnb.cool/acme/widget/-/pulls"),
            ("releases", "https://cnb.cool/acme/widget/-/releases"),
            ("settings", "https://cnb.cool/acme/widget/-/settings"),
            ("pipelines", "https://cnb.cool/acme/widget/-/pipelines"),
            ("workspaces", "https://cnb.cool/acme/widget/-/workspaces"),
        ];
        for (flag, want) in expected {
            let mut args = open_args();
            match flag {
                "issues" => args.issues = true,
                "prs" => args.prs = true,
                "releases" => args.releases = true,
                "settings" => args.settings = true,
                "pipelines" => args.pipelines = true,
                "workspaces" => args.workspaces = true,
                _ => unreachable!(),
            }
            let suffix = section(&args).unwrap();
            assert_eq!(ctx.repo_url(&repo, &suffix), want, "flag --{flag}");
        }
    }

    #[test]
    fn branch_and_commit_build_escaped_paths() {
        let ctx = test_context();
        let repo = RepoRef::new("acme", "widget");

        let mut args = open_args();
        args.branch = Some("feature/login".into());
        assert_eq!(branch(&args).unwrap(), Some("-/tree/feature/login".into()));
        assert_eq!(
            ctx.repo_url(&repo, &branch(&args).unwrap().unwrap()),
            "https://cnb.cool/acme/widget/-/tree/feature/login"
        );

        let mut args = open_args();
        args.branch = Some("a?b#c d".into());
        assert_eq!(branch(&args).unwrap(), Some("-/tree/a%3Fb%23c%20d".into()));

        let mut args = open_args();
        args.commit = Some("abc1234".into());
        assert_eq!(branch(&args).unwrap(), Some("-/commit/abc1234".into()));
        assert_eq!(
            ctx.repo_url(&repo, &branch(&args).unwrap().unwrap()),
            "https://cnb.cool/acme/widget/-/commit/abc1234"
        );
    }

    #[test]
    fn branch_commit_and_section_precedence() {
        let mut both = open_args();
        both.branch = Some("main".into());
        both.commit = Some("abc1234".into());
        assert!(matches!(branch(&both), Err(Error::Usage { .. })));

        let mut multi = open_args();
        multi.issues = true;
        multi.prs = true;
        assert_eq!(section(&multi), None);

        let mut combo = open_args();
        combo.branch = Some("main".into());
        combo.issues = true;
        assert_eq!(branch(&combo).unwrap(), Some("-/tree/main".into()));
    }

    #[test]
    fn bare_numbers_are_normalized() {
        assert_eq!(number_arg(None), None);
        assert_eq!(number_arg(Some("")), None);
        assert_eq!(number_arg(Some("   ")), None);
        assert_eq!(number_arg(Some("42")), Some(42));
        assert_eq!(number_arg(Some("#42")), Some(42));
        assert_eq!(number_arg(Some("##7")), Some(7));
        assert_eq!(number_arg(Some("-1")), None);
        assert_eq!(number_arg(Some("0")), Some(0));
        assert_eq!(number_arg(Some("main")), None);
        assert_eq!(number_arg(Some("42abc")), None);
    }

    #[test]
    fn branch_and_commit_validators_reject_bad_inputs() {
        assert!(validate_branch("feature/login").is_ok());
        assert!(validate_branch("release-1.0").is_ok());
        assert!(validate_branch("..").is_err());
        assert!(validate_branch("a..b").is_err());

        assert!(validate_commit("abc1234").is_ok());
        assert!(validate_commit(&"deadbeef".repeat(5)).is_ok());
        assert!(validate_commit("ABCDEF").is_ok());
        assert!(validate_commit("abc").is_err());
        assert!(validate_commit(&"z".repeat(40)).is_err());
        assert!(validate_commit("../../etc/passwd").is_err());
        assert!(validate_commit(&"a".repeat(41)).is_err());
    }

    #[test]
    fn command_surface_and_aliases_are_valid() {
        assert_surface_is_valid();
        let names: Vec<String> = browse_surface()
            .get_subcommands()
            .map(|c| c.get_name().to_string())
            .collect();
        assert_eq!(names, vec!["open", "pr", "issue"]);

        let open = browse_surface()
            .get_subcommands()
            .find(|c| c.get_name() == "open")
            .unwrap()
            .clone();
        let flag = |id: &str| {
            open.get_arguments()
                .find(|a| a.get_id() == id)
                .unwrap_or_else(|| panic!("missing --{id}"))
        };
        let aliases = |id: &str| -> Vec<String> {
            flag(id)
                .get_all_aliases()
                .map(|a| a.into_iter().map(str::to_string).collect())
                .unwrap_or_default()
        };
        assert_eq!(aliases("prs"), ["pulls"]);
        assert_eq!(aliases("pipelines"), ["actions"]);
        assert_eq!(flag("branch").get_short(), Some('b'));
        assert_eq!(flag("no_browser").get_short(), Some('n'));
        for id in [
            "commit",
            "issues",
            "prs",
            "releases",
            "settings",
            "pipelines",
            "workspaces",
            "repo",
        ] {
            flag(id);
        }
    }

    #[test]
    fn bare_browse_and_subcommands_both_parse() {
        #[derive(Debug, Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: BrowseArgs,
        }

        let bare = Wrapper::try_parse_from(["browse"]).unwrap();
        assert!(bare.args.command.is_none());
        assert!(!bare.args.open.no_browser);

        let prs = Wrapper::try_parse_from(["browse", "--prs", "-n"]).unwrap();
        assert!(prs.args.command.is_none());
        assert!(prs.args.open.prs);
        assert!(prs.args.open.no_browser);

        let ws = Wrapper::try_parse_from(["browse", "--workspaces"]).unwrap();
        assert!(ws.args.command.is_none());
        assert!(ws.args.open.workspaces);

        let num = Wrapper::try_parse_from(["browse", "42"]).unwrap();
        assert!(num.args.command.is_none());
        assert_eq!(num.args.open.number.as_deref(), Some("42"));

        let sub_open = Wrapper::try_parse_from(["browse", "open", "--prs"]).unwrap();
        assert!(matches!(
            sub_open.args.command,
            Some(BrowseCommand::Open(_))
        ));

        let sub_pr = Wrapper::try_parse_from(["browse", "pr", "42", "-n"]).unwrap();
        assert!(matches!(sub_pr.args.command, Some(BrowseCommand::Pr(_))));
    }
}
