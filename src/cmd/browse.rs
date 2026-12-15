//! `cnb browse` — open the current repository, or one of its resources, in a
//! web browser.
//!
//! Mirrors `gh browse`: with no arguments the repository home page opens;
//! flags select a well-known sub-page (`/-/issues`, `/-/pulls`, …); a bare
//! numeric argument is resolved to a merge request or an issue.
//!
//! URL construction is local (`https://{host}/{owner}/{name}/-/…`), so unlike
//! most commands this one usually makes no API call at all. The single
//! exception is resolving a bare number, where the API decides whether the
//! number is a merge request or an issue:
//! * `GET /{repo}/-/pulls/{number}` → 200 means "pull"
//! * `GET /{repo}/-/issues/{number}` → 200 means "issue"
//!   anything else is a not-found usage error.

use crate::context::Context;
use clap::{Args, Subcommand};

use crate::error::{Error, Result};
use crate::repo::RepoRef;

/// Percent-encode one URL path segment.
///
/// `/` is deliberately left alone so `feature/foo` stays a branch-shaped
/// pair of segments, while `?`, `#`, `%`, and spaces can never smuggle a
/// query or fragment into the URL we hand to the browser. Everything outside
/// ASCII, and ASCII that is neither alphanumeric nor `-._~/`, is encoded so
/// the result is always a valid, unambiguous path.
fn encode_segment(input: &str) -> String {
    const UNRESERVED: &[u8] = b"-._~/";
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || UNRESERVED.contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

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
            pr(&merged, ctx).await
        }
        Some(BrowseCommand::Issue(a)) => {
            let merged = NumberArgs {
                number: a.number.clone(),
                repo: a.repo.clone().or_else(|| args.open.repo.clone()),
                no_browser: a.no_browser || args.open.no_browser,
            };
            issue(&merged, ctx).await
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

// ---------------------------------------------------------------------------
// browse / open
// ---------------------------------------------------------------------------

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
        match pull_number_exists(ctx, &repo, &n).await? {
            true => format!("-/pulls/{n}"),
            false => match issue_number_exists(ctx, &repo, &n).await? {
                true => format!("-/issues/{n}"),
                false => {
                    return Err(Error::Usage {
                        message: format!("no merge request or issue #{n} in {}", repo.full_name()),
                    });
                }
            },
        }
    } else {
        // `--branch` wins over the section flags: it names a specific view,
        // whereas the others only pick a tab.
        match branch(args)? {
            Some(suffix) => suffix,
            None => section(args).ok_or_else(|| Error::Usage {
                message: "too many sections: pass at most one of --issues, --prs, --releases, \
                          --settings, --pipelines, --workspaces"
                    .into(),
            })?,
        }
    };

    finish(ctx, &repo, &suffix, args.no_browser)
}

/// The `--branch`/`--commit` target, or `None` when neither was passed.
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
            Ok(Some(format!("-/tree/{}", encode_segment(branch))))
        }
        (None, Some(sha)) => {
            validate_commit(sha)?;
            Ok(Some(format!("-/commit/{}", encode_segment(sha))))
        }
        (None, None) => Ok(None),
    }
}

/// The single section flag the user passed, or `None` for the repo home page.
///
/// Returns `Option` rather than an error so a mutually exclusive combination
/// collapses to `None`, which the caller reports as "too many sections".
fn section(args: &OpenArgs) -> Option<String> {
    let picked = [
        ("--issues", args.issues, "-/issues"),
        ("--prs", args.prs, "-/pulls"),
        ("--releases", args.releases, "-/releases"),
        ("--settings", args.settings, "-/settings"),
        ("--pipelines", args.pipelines, "-/pipelines"),
        ("--workspaces", args.workspaces, "-/workspaces"),
    ]
    .into_iter()
    .filter(|(_, set, _)| *set)
    .map(|(_, _, suffix)| suffix.to_string())
    .collect::<Vec<_>>();

    match picked.len() {
        0 => Some(String::new()),
        1 => Some(picked.into_iter().next().unwrap_or_default()),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// pr / issue shortcuts
// ---------------------------------------------------------------------------

async fn pr(args: &NumberArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), crate::cmd::pr::PR_NUMBER_ENV)?;
    finish(ctx, &repo, &format!("-/pulls/{number}"), args.no_browser)
}

async fn issue(args: &NumberArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), crate::cmd::issue::ISSUE_NUMBER_ENV)?;
    finish(ctx, &repo, &format!("-/issues/{number}"), args.no_browser)
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

/// Strip a leading `#`; reject anything that is not a positive integer.
fn number_arg(raw: Option<&str>) -> Option<u64> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    raw.trim_start_matches('#').parse::<u64>().ok()
}

/// Reject branch names that would escape the path they are interpolated into.
fn validate_branch(branch: &str) -> Result<()> {
    if branch.contains("..") {
        return Err(Error::Usage {
            message: format!("invalid branch name '{branch}': contains '..'"),
        });
    }
    Ok(())
}

/// Reject anything that is not a plausible hex commit id. CNB accepts both
/// full 40-character SHAs and the short forms the web UI links to.
fn validate_commit(sha: &str) -> Result<()> {
    let ok = (4..=40).contains(&sha.len()) && sha.bytes().all(|b| b.is_ascii_hexdigit());
    if !ok {
        return Err(Error::Usage {
            message: format!("invalid commit '{sha}': expected 4 to 40 hex characters"),
        });
    }
    Ok(())
}

/// True when `{number}` is a merge request in `repo`.
async fn pull_number_exists(ctx: &Context, repo: &RepoRef, number: &str) -> Result<bool> {
    exists(ctx, &ctx.repo_path(repo, &format!("pulls/{number}"))).await
}

/// True when `{number}` is an issue in `repo`.
async fn issue_number_exists(ctx: &Context, repo: &RepoRef, number: &str) -> Result<bool> {
    exists(ctx, &ctx.repo_path(repo, &format!("issues/{number}"))).await
}

/// `HEAD`-style probe: any 2xx means the object exists.
async fn exists(ctx: &Context, path: &str) -> Result<bool> {
    match ctx.client.get::<serde_json::Value>(path, &[]).await {
        Ok(_) => Ok(true),
        Err(Error::Api { status: 404, .. }) => Ok(false),
        // A missing number is also reported as 400 on some deployments; treat
        // it as "not this one" so the issue probe still gets a chance.
        Err(Error::Api { status: 400, .. }) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Print `url` and, unless `--no-browser` was passed, hand it to the OS.
fn finish(ctx: &Context, repo: &RepoRef, suffix: &str, no_browser: bool) -> Result<()> {
    let url = ctx.repo_url(repo, suffix);
    if no_browser {
        ctx.print_url(&url);
        return Ok(());
    }
    crate::cmd::util::open_browser(&ctx.cfg, &url)?;
    ctx.print_url(&url);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a context good enough for the URL helpers; no network is used.
    fn test_context() -> Context {
        Context {
            cfg: crate::config::Config {
                host: "cnb.cool".into(),
                ..crate::config::Config::default()
            },
            out: crate::output::Output::new(crate::output::Format::Table, false, None),
            client: crate::api::client::Client::new("https://api.cnb.cool", None, false).unwrap(),
            auth: crate::auth::Auth::new(crate::config::Config::default(), false),
            cwd: std::path::PathBuf::from("."),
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
            // The helper returns a path suffix; the caller appends it to the repo URL.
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

        // A name that would otherwise inject a query string stays encoded.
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
    fn branch_and_commit_are_mutually_exclusive() {
        let mut args = open_args();
        args.branch = Some("main".into());
        args.commit = Some("abc1234".into());
        let err = branch(&args).unwrap_err();
        assert!(
            matches!(err, Error::Usage { .. }),
            "expected a usage error, got {err:?}"
        );
    }

    #[test]
    fn multiple_section_flags_are_rejected() {
        let mut args = open_args();
        args.issues = true;
        args.prs = true;
        assert_eq!(section(&args), None);
    }

    #[test]
    fn branch_wins_over_section_flags() {
        let mut args = open_args();
        args.branch = Some("main".into());
        args.issues = true;
        assert_eq!(branch(&args).unwrap(), Some("-/tree/main".into()));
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
    fn branch_names_reject_traversal() {
        assert!(validate_branch("feature/login").is_ok());
        assert!(validate_branch("release-1.0").is_ok());
        assert!(validate_branch("..").is_err());
        assert!(validate_branch("a..b").is_err());
    }

    #[test]
    fn commit_ids_must_be_hex() {
        assert!(validate_commit("abc1234").is_ok());
        assert!(validate_commit("deadbeef".repeat(5).as_str()).is_ok());
        assert!(validate_commit("ABCDEF").is_ok());
        assert!(validate_commit("abc").is_err(), "too short");
        assert!(validate_commit("z".repeat(40).as_str()).is_err());
        assert!(validate_commit("../../etc/passwd").is_err());
        assert!(
            validate_commit("a".repeat(41).as_str()).is_err(),
            "too long"
        );
    }

    /// `BrowseArgs` is `Args`-derived, so it gets no `CommandFactory`;
    /// `augment_args` is how clap builds it into a parent command.
    fn browse_surface() -> clap::Command {
        <BrowseArgs as clap::Args>::augment_args(clap::Command::new("browse"))
    }

    /// Walk every subcommand of `browse`, panicking on duplicate arg ids and
    /// conflicting short flags — the failure mode `pr` hit with `-t`.
    fn assert_surface_is_valid() {
        let root = browse_surface();
        root.clone().debug_assert();
        for sub in root.get_subcommands() {
            sub.clone().debug_assert();
        }
    }

    /// Regression guard: clap's `debug_assert` catches duplicate arg ids and
    /// conflicting short flags, which otherwise abort at runtime rather than
    /// failing at compile time (`pr`'s `-t` and `run`'s `-t` both hit this).
    /// Scoped to `browse` so an unrelated subtree cannot fail this test.
    #[test]
    fn browse_subtree_passes_clap_debug_assert() {
        assert_surface_is_valid();
    }

    #[test]
    fn command_surface_matches_gh_browse() {
        assert_surface_is_valid();
        let names: Vec<String> = browse_surface()
            .get_subcommands()
            .map(|c| c.get_name().to_string())
            .collect();
        assert_eq!(names, vec!["open", "pr", "issue"]);
    }

    #[test]
    fn open_flags_and_aliases_are_complete() {
        assert_surface_is_valid();
        let open = browse_surface()
            .get_subcommands()
            .find(|c| c.get_name() == "open")
            .expect("open subcommand")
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
        use clap::Parser;

        #[derive(Debug, Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: BrowseArgs,
        }

        // Bare `cnb browse`
        let bare = Wrapper::try_parse_from(["browse"]).unwrap();
        assert!(bare.args.command.is_none());
        assert!(!bare.args.open.no_browser);

        // `cnb browse --prs -n`
        let prs = Wrapper::try_parse_from(["browse", "--prs", "-n"]).unwrap();
        assert!(prs.args.command.is_none());
        assert!(prs.args.open.prs);
        assert!(prs.args.open.no_browser);

        // `cnb browse --workspaces`
        let ws = Wrapper::try_parse_from(["browse", "--workspaces"]).unwrap();
        assert!(ws.args.command.is_none());
        assert!(ws.args.open.workspaces);

        // `cnb browse 42`
        let num = Wrapper::try_parse_from(["browse", "42"]).unwrap();
        assert!(num.args.command.is_none());
        assert_eq!(num.args.open.number.as_deref(), Some("42"));

        // `cnb browse open --prs`
        let sub_open = Wrapper::try_parse_from(["browse", "open", "--prs"]).unwrap();
        assert!(matches!(
            sub_open.args.command,
            Some(BrowseCommand::Open(_))
        ));

        // `cnb browse pr 42 -n`
        let sub_pr = Wrapper::try_parse_from(["browse", "pr", "42", "-n"]).unwrap();
        assert!(matches!(sub_pr.args.command, Some(BrowseCommand::Pr(_))));
    }
}
