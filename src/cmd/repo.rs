//! `cnb repo` — repository management.
//!
//! Covers the surface `gh repo` has: inspecting, creating, editing, deleting,
//! listing and cloning repositories, plus the git plumbing the platform
//! exposes (branches, tags, commits, compare, contents, raw files and
//! archives) and the repo-level settings (labels, members, branch
//! protections, archive, transfer).
//!
//! Two path shapes appear in the CNB OpenAPI and are kept apart here:
//! `/{repo}` addresses a repository directly, while `/{slug}/-/…` addresses a
//! resource hanging off any owner (a user or an organisation).

use std::collections::HashMap;
use std::process::Stdio;

use clap::{Args, Subcommand};
use comfy_table::Table;
use serde::Serialize;

use crate::api::model::{Branch, Commit, Compare, Content, Label, Member, Repository, Tag};
use crate::context::Context;
use crate::error::{Error, Result};

/// `cnb repo` entry point.
#[derive(Debug, Args)]
pub struct RepoArgs {
    #[command(subcommand)]
    pub command: RepoCommand,
}

#[derive(Debug, Subcommand)]
pub enum RepoCommand {
    /// View a repository
    View(ViewArgs),

    /// Create a new repository
    Create(CreateArgs),

    /// Edit a repository
    Edit(EditArgs),

    /// Delete a repository
    Delete(DeleteArgs),

    /// List repositories
    List(ListArgs),

    /// Clone a repository
    Clone(CloneArgs),

    /// Fork a repository
    Fork(ForkArgs),

    /// Manage branches
    #[command(subcommand)]
    Branch(BranchCommand),

    /// Manage tags
    #[command(subcommand)]
    Tag(TagCommand),

    /// List commits
    Commits(CommitsArgs),

    /// Compare two refs
    Compare(CompareArgs),

    /// View a file or list a directory
    Contents(ContentsArgs),

    /// Print the raw contents of a file
    Raw(RawArgs),

    /// Download a repository archive
    Download(DownloadArgs),

    /// Manage labels
    #[command(subcommand)]
    Label(LabelCommand),

    /// List repository members
    Members(MembersArgs),

    /// Manage branch protection rules
    #[command(subcommand)]
    Protection(ProtectionCommand),

    /// Archive a repository
    Archive(ArchiveArgs),

    /// Unarchive a repository
    Unarchive(ArchiveArgs),

    /// Transfer a repository to another owner
    Transfer(TransferArgs),

    /// Show repository settings
    Settings(SettingsArgs),
}

// ---------------------------------------------------------------------------
// shared flags
// ---------------------------------------------------------------------------

/// `--repo`, accepted by commands that target an existing repository.
#[derive(Debug, Args, Clone, Default)]
pub struct RepoTarget {
    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,
}

/// Confirmation flag for destructive commands.
#[derive(Debug, Args, Clone, Default)]
pub struct ConfirmArgs {
    /// Skip the confirmation prompt
    #[arg(long, short = 'y')]
    pub yes: bool,
}

impl ConfirmArgs {
    /// Ask before acting, unless `--yes` says otherwise. A non-interactive
    /// stdin answers with the default (no), which is the safe direction for
    /// destructive commands.
    fn confirm(&self, what: &str) -> Result<bool> {
        if self.yes {
            return Ok(true);
        }
        match crate::cmd::util::confirm(&format!("{what} Continue?"), false)? {
            Some(answer) => Ok(answer),
            None => Err(Error::Canceled),
        }
    }
}

/// Read one page, or walk every page when `--paginate`/`--limit` was given.
async fn list_page<T: serde::de::DeserializeOwned>(
    ctx: &Context,
    path: &str,
    query: &[(&str, String)],
    all: bool,
) -> Result<Vec<T>> {
    if all {
        return ctx.client.paginate(path, query, None).await;
    }
    ctx.client.get::<Vec<T>>(path, query).await
}

/// Apply `--limit` after any pagination walk.
fn limit_of<T>(items: Vec<T>, limit: Option<usize>) -> Vec<T> {
    match limit {
        Some(n) => items.into_iter().take(n).collect(),
        None => items,
    }
}

// ---------------------------------------------------------------------------
// view
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct ViewArgs {
    /// Repository in OWNER/REPO format, or its URL
    ///
    /// Takes precedence over the global `--repo` flag; a positional sharing
    /// the `repo` id would otherwise be overwritten by it.
    #[arg(value_name = "REPO", id = "repo_arg")]
    pub repo: Option<String>,

    /// Open the repository in the browser
    #[arg(short, long)]
    pub web: bool,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

/// `cnb repo view`.
async fn view(args: &ViewArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    if args.web {
        let url = repo.web_url(ctx.host());
        crate::cmd::util::open_browser(&ctx.cfg, &url)?;
        ctx.out.line(&url);
        return Ok(());
    }

    let path = format!("/{}", repo.slug());
    let data: Repository = ctx.client.get(&path, &[]).await?;
    crate::cmd::util::emit(
        &ctx.out,
        &data,
        &args.out.fields(),
        args.out.template.as_deref(),
        || render_repo_detail(ctx, &data),
    )
}

/// Human-readable repository summary, mirroring `gh repo view`.
fn render_repo_detail(ctx: &Context, repo: &Repository) {
    ctx.out.line(repo.full_name());
    if let Some(desc) = repo.description.as_deref().filter(|d| !d.is_empty()) {
        ctx.out.line(desc);
    }
    ctx.out.blank();

    let mut rows: Vec<(String, String)> = Vec::new();
    if let Some(v) = repo.visibility.as_deref() {
        rows.push(("Visibility".into(), v.to_string()));
    }
    if let Some(b) = repo.default_branch.as_deref() {
        rows.push(("Default branch".into(), b.to_string()));
    }
    if repo.archived == Some(true) {
        rows.push(("Archived".into(), "yes".into()));
    }
    if repo.fork == Some(true) {
        rows.push(("Fork".into(), "yes".into()));
    }
    if let Some(l) = repo.language.as_deref().filter(|l| !l.is_empty()) {
        rows.push(("Language".into(), l.to_string()));
    }
    if let Some(l) = repo.license.as_deref().filter(|l| !l.is_empty()) {
        rows.push(("License".into(), l.to_string()));
    }
    if let Some(topics) = repo.topics.as_ref().filter(|t| !t.is_empty()) {
        rows.push(("Topics".into(), topics.join(", ")));
    }
    if let Some(c) = repo.star_count {
        rows.push(("Stars".into(), c.to_string()));
    }
    if let Some(c) = repo.fork_count {
        rows.push(("Forks".into(), c.to_string()));
    }
    if let Some(t) = repo.pushed_at.as_deref() {
        rows.push(("Last push".into(), crate::time::format_relative(Some(t))));
    }
    if let Some(t) = repo.created_at.as_deref() {
        rows.push(("Created".into(), crate::time::format_relative(Some(t))));
    }

    ctx.out.table(|t: &mut Table| {
        t.set_header(vec![
            crate::output::text_cell("FIELD"),
            crate::output::text_cell("VALUE"),
        ]);
        for (k, v) in &rows {
            t.add_row(vec![
                crate::output::text_cell(k.clone()),
                crate::output::text_cell(v.clone()),
            ]);
        }
    });
    ctx.out.blank();
    ctx.out.line(repo.url());
}

// ---------------------------------------------------------------------------
// create
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct CreateArgs {
    /// Repository name, optionally OWNER/REPO
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Repository description
    #[arg(short, long)]
    pub description: Option<String>,

    /// Visibility: public, private, or internal
    #[arg(long, value_name = "VISIBILITY", default_value = "private")]
    pub visibility: String,

    /// Clone the new repository into a directory named after it
    #[arg(long)]
    pub clone: bool,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

/// Body of `POST /{slug}/-/repos` (`dto.CreateRepoReq`).
#[derive(Debug, Serialize)]
struct CreateRepoReq<'a> {
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
    visibility: &'a str,
}

/// `cnb repo create`.
///
/// The create endpoint is owner-scoped (`/{slug}/-/repos`), so `OWNER/NAME`
/// picks the owner and a bare `NAME` creates under the authenticated user.
async fn create(args: &CreateArgs, ctx: &Context) -> Result<()> {
    let (owner, name) = split_name(&args.name)?;
    let visibility = normalize_visibility(&args.visibility)?;
    let owner = match owner {
        Some(o) => o.to_string(),
        None => current_user(ctx).await?,
    };

    let body = CreateRepoReq {
        name,
        description: args.description.as_deref(),
        visibility,
    };
    let path = format!("/{owner}/-/repos");
    let created: Repository = ctx.client.post(&path, &body).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &created,
        &args.out.fields(),
        args.out.template.as_deref(),
        || ctx.out.line(created.url()),
    )?;

    if args.clone {
        git_clone(&created.url(), Some(name), &[])?;
    }
    Ok(())
}

/// `gh`-style visibility aliases → the enum CNB documents.
fn normalize_visibility(raw: &str) -> Result<&'static str> {
    match raw.trim().to_lowercase().as_str() {
        "public" => Ok("public"),
        // `internal` is gh's spelling; CNB names the same member `secret`.
        "internal" | "secret" => Ok("secret"),
        "private" => Ok("private"),
        other => Err(Error::Usage {
            message: format!("unknown visibility '{other}' (use public, private, or internal)"),
        }),
    }
}

/// Split `OWNER/NAME` or `NAME` into its parts.
///
/// Only the last `/` separates owner from name, so nested group paths such
/// as `group/sub/repo` are preserved. A stray leading or trailing slash is
/// rejected rather than silently treated as a bare name.
fn split_name(input: &str) -> Result<(Option<&str>, &str)> {
    let trimmed = input.trim().trim_end_matches(".git");
    match trimmed.rsplit_once('/') {
        // An empty half means a malformed slug like `/demo` or `acme/`;
        // falling through to the bare-name branch would hide the typo.
        Some((owner, name)) if owner.is_empty() || name.is_empty() => Err(Error::Usage {
            message: format!("invalid repository name '{input}'"),
        }),
        Some((owner, name)) => Ok((Some(owner), name)),
        None if trimmed.is_empty() => Err(Error::Usage {
            message: "repository name is empty".into(),
        }),
        None => Ok((None, trimmed)),
    }
}

/// Login of the authenticated user, used as the default owner.
async fn current_user(ctx: &Context) -> Result<String> {
    let user: crate::api::model::Account = ctx.client.get("/user", &[]).await?;
    let login = user.login().to_string();
    if login.is_empty() || login == "unknown" {
        return Err(Error::Usage {
            message: "could not determine the owning account; pass OWNER/NAME".into(),
        });
    }
    Ok(login)
}

// ---------------------------------------------------------------------------
// edit
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct EditArgs {
    #[command(flatten)]
    pub target: RepoTarget,

    /// New description
    #[arg(short, long)]
    pub description: Option<String>,

    /// New homepage URL
    #[arg(long)]
    pub site: Option<String>,

    /// New license
    #[arg(long)]
    pub license: Option<String>,

    /// Replace topics (comma separated)
    #[arg(long, value_name = "TOPICS", value_delimiter = ',')]
    pub topics: Option<Vec<String>>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

/// Body of `PATCH /{repo}` (`dto.RepoPatch`).
#[derive(Debug, Default, Serialize)]
struct RepoPatch<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    site: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    license: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    topics: Option<&'a [String]>,
}

/// `cnb repo edit`.
async fn edit(args: &EditArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let body = RepoPatch {
        description: args.description.as_deref(),
        site: args.site.as_deref(),
        license: args.license.as_deref(),
        topics: args.topics.as_deref(),
    };
    if body.description.is_none()
        && body.site.is_none()
        && body.license.is_none()
        && body.topics.is_none()
    {
        return Err(Error::Usage {
            message: "nothing to edit; pass at least one of --description, --site, --license, \
                      --topics"
                .into(),
        });
    }

    let path = format!("/{}", repo.slug());
    let updated: Repository = ctx.client.patch(&path, &body).await?;
    crate::cmd::util::emit(
        &ctx.out,
        &updated,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.note(format!("Updated {}", updated.full_name()));
            ctx.out.line(updated.url());
        },
    )
}

// ---------------------------------------------------------------------------
// delete
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct DeleteArgs {
    #[command(flatten)]
    pub target: RepoTarget,

    #[command(flatten)]
    pub confirm: ConfirmArgs,
}

/// `cnb repo delete`.
///
/// The endpoint wants an `x-cnb-identity-ticket` header for WeChat-bound
/// accounts; it is deliberately not sent, so the server decides whether a
/// ticket is required and replies with one when it is.
async fn delete(args: &DeleteArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let slug = repo.slug();
    let prompt = format!("Delete repository {slug}? This cannot be undone.");
    if !args.confirm.confirm(&prompt)? {
        ctx.out.note("Aborted.");
        return Ok(());
    }
    let path = format!("/{slug}");
    ctx.client.delete_empty(&path).await?;
    ctx.out.note(format!("Deleted repository {slug}."));
    Ok(())
}

// ---------------------------------------------------------------------------
// list
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Owner (user or organization) to list repositories for
    #[arg(value_name = "OWNER")]
    pub owner: Option<String>,

    /// Filter by repository name
    #[arg(long)]
    pub search: Option<String>,

    /// Repository type filter
    #[arg(long, value_name = "TYPE")]
    pub filter_type: Option<String>,

    /// Sort field
    #[arg(long, value_name = "FIELD")]
    pub order_by: Option<String>,

    /// Sort descending
    #[arg(long)]
    pub desc: bool,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

/// `cnb repo list`.
///
/// Without an owner this lists the authenticated user's repositories
/// (`GET /user/repos`); with one it lists that owner's (`GET /{slug}/-/repos`).
/// Telling a user slug from an organization slug would cost an extra request,
/// and the slug-scoped path serves both, so it is used for every named owner.
async fn list(args: &ListArgs, ctx: &Context) -> Result<()> {
    let path = match args.owner.as_deref() {
        Some(owner) => format!("/{}/-/repos", owner.trim()),
        None => "/user/repos".to_string(),
    };
    let query = crate::query!(
        "search" => args.search.as_deref(),
        "filter_type" => args.filter_type.as_deref(),
        "order_by" => args.order_by.as_deref(),
        "desc" => args.desc.then_some("true"),
    );
    let repos = list_page::<Repository>(ctx, &path, &query, args.out.should_paginate()).await?;
    let repos = limit_of(repos, args.out.limit);

    crate::cmd::util::emit(
        &ctx.out,
        &repos,
        &args.out.fields(),
        args.out.template.as_deref(),
        || render_repo_table(ctx, &repos),
    )
}

/// Table of repositories, shared with `fork`-style listings.
fn render_repo_table(ctx: &Context, repos: &[Repository]) {
    if repos.is_empty() {
        ctx.out.note("No repositories found.");
        return;
    }
    ctx.out.table(|t: &mut Table| {
        t.set_header(vec![
            crate::output::text_cell("NAME"),
            crate::output::text_cell("VISIBILITY"),
            crate::output::text_cell("LANGUAGE"),
            crate::output::text_cell("STARS"),
            crate::output::text_cell("PUSHED"),
        ]);
        for r in repos {
            t.add_row(vec![
                crate::output::text_cell(r.full_name()),
                crate::output::text_cell(r.visibility.clone().unwrap_or_else(|| "-".into())),
                crate::output::text_cell(
                    r.language
                        .clone()
                        .filter(|l| !l.is_empty())
                        .unwrap_or_else(|| "-".into()),
                ),
                crate::output::num_cell(r.star_count.unwrap_or(0)),
                crate::output::text_cell(crate::time::format_relative(r.pushed_at.as_deref())),
            ]);
        }
    });
}

// ---------------------------------------------------------------------------
// clone
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct CloneArgs {
    /// Repository in OWNER/REPO format, or its URL
    ///
    /// Takes precedence over the global `--repo` flag; a positional sharing
    /// the `repo` id would otherwise be overwritten by it.
    #[arg(value_name = "REPO", id = "repo_arg")]
    pub repo: Option<String>,

    /// Directory to clone into
    #[arg(value_name = "DIR")]
    pub dir: Option<String>,

    /// Extra arguments passed to git clone
    #[arg(last = true, value_name = "GIT_ARGS")]
    pub git_args: Vec<String>,
}

/// `cnb repo clone`.
async fn clone(args: &CloneArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let url = repo.web_url(ctx.host());
    git_clone(&url, args.dir.as_deref(), &args.git_args)
}

/// Shell out to `git clone`, inheriting stdio so progress stays visible.
fn git_clone(url: &str, dir: Option<&str>, extra: &[String]) -> Result<()> {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("clone");
    // Trailing args are forwarded verbatim, so `-- --depth 1` reaches git.
    cmd.args(extra);
    cmd.arg(url);
    if let Some(dir) = dir {
        cmd.arg(dir);
    }
    cmd.stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let status = cmd.status().map_err(|e| Error::Io {
        message: "could not run git; is it installed?".into(),
        source: e,
    })?;
    if !status.success() {
        return Err(Error::Usage {
            message: format!("git clone failed with {status}"),
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// fork
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct ForkArgs {
    #[command(flatten)]
    pub target: RepoTarget,
}

/// `cnb repo fork`.
///
/// CNB exposes no fork endpoint, and forks are per-user rather than
/// per-organization, so there is nothing to map onto `gh repo fork`. Point the
/// user at the web UI rather than failing with a bare 404.
async fn fork(args: &ForkArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    Err(Error::Usage {
        message: format!(
            "CNB has no fork API; fork {} in the web UI, or use `cnb repo create` to make a new \
             repository",
            repo.slug()
        ),
    })
}

// ---------------------------------------------------------------------------
// branches
// ---------------------------------------------------------------------------

#[derive(Debug, Subcommand)]
pub enum BranchCommand {
    /// List branches
    List(BranchListArgs),

    /// Create a branch
    Create(BranchCreateArgs),

    /// Delete a branch
    Delete(BranchDeleteArgs),

    /// Lock a branch
    Lock(BranchNameArgs),

    /// Unlock a branch
    Unlock(BranchNameArgs),
}

#[derive(Debug, Args)]
pub struct BranchListArgs {
    #[command(flatten)]
    pub target: RepoTarget,

    /// Filter branches by name
    #[arg(long, value_name = "QUERY")]
    pub query: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct BranchCreateArgs {
    /// New branch name
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Branch, tag, or commit the new branch starts from
    #[arg(short, long, value_name = "REF")]
    pub start_point: Option<String>,

    #[command(flatten)]
    pub target: RepoTarget,
}

#[derive(Debug, Args)]
pub struct BranchDeleteArgs {
    /// Branch to delete
    #[arg(value_name = "BRANCH")]
    pub branch: String,

    #[command(flatten)]
    pub target: RepoTarget,

    #[command(flatten)]
    pub confirm: ConfirmArgs,
}

#[derive(Debug, Args)]
pub struct BranchNameArgs {
    /// Branch name
    #[arg(value_name = "BRANCH")]
    pub branch: String,

    #[command(flatten)]
    pub target: RepoTarget,
}

/// Body of `POST /{repo}/-/git/branches` (`openapi.CreateBranchForm`).
#[derive(Debug, Serialize)]
struct CreateBranchForm<'a> {
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    start_point: Option<&'a str>,
}

/// `cnb repo branch list`.
async fn branch_list(args: &BranchListArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "git/branches");
    let query = crate::query!("query" => args.query.as_deref());
    let branches = list_page::<Branch>(ctx, &path, &query, args.out.should_paginate()).await?;
    let branches = limit_of(branches, args.out.limit);

    crate::cmd::util::emit(
        &ctx.out,
        &branches,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if branches.is_empty() {
                ctx.out.note("No branches found.");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    crate::output::text_cell("NAME"),
                    crate::output::text_cell("PROTECTED"),
                    crate::output::text_cell("LOCKED"),
                ]);
                for b in &branches {
                    t.add_row(vec![
                        crate::output::text_cell(b.name.clone()),
                        crate::output::text_cell(yes_no(b.protected)),
                        crate::output::text_cell(yes_no(b.locked)),
                    ]);
                }
            });
        },
    )
}

/// `cnb repo branch create`.
async fn branch_create(args: &BranchCreateArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "git/branches");
    let body = CreateBranchForm {
        name: &args.name,
        start_point: args.start_point.as_deref(),
    };
    let created: Branch = ctx.client.post(&path, &body).await?;
    ctx.out
        .note(format!("Created branch {} in {}.", created.name, repo));
    Ok(())
}

/// `cnb repo branch delete`.
async fn branch_delete(args: &BranchDeleteArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let prompt = format!("Delete branch {} from {}?", args.branch, repo);
    if !args.confirm.confirm(&prompt)? {
        ctx.out.note("Aborted.");
        return Ok(());
    }
    let path = ctx.repo_path(
        &repo,
        &format!("git/branches/{}", encode_path(&args.branch)),
    );
    ctx.client.delete_empty(&path).await?;
    ctx.out
        .note(format!("Deleted branch {} from {}.", args.branch, repo));
    Ok(())
}

/// `cnb repo branch lock` / `unlock`.
async fn branch_lock(args: &BranchNameArgs, ctx: &Context, lock: bool) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(
        &repo,
        &format!("git/branch-locks/{}", encode_path(&args.branch)),
    );
    if lock {
        ctx.client.post_empty::<serde_json::Value>(&path).await?;
        ctx.out
            .note(format!("Locked branch {} in {}.", args.branch, repo));
    } else {
        ctx.client.delete_empty(&path).await?;
        ctx.out
            .note(format!("Unlocked branch {} in {}.", args.branch, repo));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// tags
// ---------------------------------------------------------------------------

#[derive(Debug, Subcommand)]
pub enum TagCommand {
    /// List tags
    List(TagListArgs),

    /// Create a tag
    Create(TagCreateArgs),

    /// Delete a tag
    Delete(TagDeleteArgs),
}

#[derive(Debug, Args)]
pub struct TagListArgs {
    #[command(flatten)]
    pub target: RepoTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct TagCreateArgs {
    /// Tag name
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Branch, tag, or commit the tag points at
    #[arg(short, long, value_name = "REF", default_value = "HEAD")]
    pub target: String,

    /// Tag message
    #[arg(short, long)]
    pub message: Option<String>,

    #[command(flatten)]
    pub repo: RepoTarget,
}

#[derive(Debug, Args)]
pub struct TagDeleteArgs {
    /// Tag to delete
    #[arg(value_name = "TAG")]
    pub tag: String,

    #[command(flatten)]
    pub target: RepoTarget,

    #[command(flatten)]
    pub confirm: ConfirmArgs,
}

/// Body of `POST /{repo}/-/git/tags` (`api.PostTagFrom`).
#[derive(Debug, Serialize)]
struct PostTagForm<'a> {
    name: &'a str,
    target: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<&'a str>,
}

/// `cnb repo tag list`.
async fn tag_list(args: &TagListArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "git/tags");
    let tags = list_page::<Tag>(ctx, &path, &[], args.out.should_paginate()).await?;
    let tags = limit_of(tags, args.out.limit);

    crate::cmd::util::emit(
        &ctx.out,
        &tags,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if tags.is_empty() {
                ctx.out.note("No tags found.");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    crate::output::text_cell("NAME"),
                    crate::output::text_cell("TARGET"),
                    crate::output::text_cell("MESSAGE"),
                ]);
                for tag in &tags {
                    t.add_row(vec![
                        crate::output::text_cell(tag.name.clone()),
                        crate::output::text_cell(short_sha(tag.target.as_deref())),
                        crate::output::text_cell(
                            first_line(tag.message.as_deref().unwrap_or(""))
                                .unwrap_or("-")
                                .to_string(),
                        ),
                    ]);
                }
            });
        },
    )
}

/// `cnb repo tag create`.
async fn tag_create(args: &TagCreateArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "git/tags");
    let body = PostTagForm {
        name: &args.name,
        target: &args.target,
        message: args.message.as_deref(),
    };
    let created: Tag = ctx.client.post(&path, &body).await?;
    ctx.out
        .note(format!("Created tag {} in {}.", created.name, repo));
    Ok(())
}

/// `cnb repo tag delete`.
async fn tag_delete(args: &TagDeleteArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let prompt = format!("Delete tag {} from {}?", args.tag, repo);
    if !args.confirm.confirm(&prompt)? {
        ctx.out.note("Aborted.");
        return Ok(());
    }
    let path = ctx.repo_path(&repo, &format!("git/tags/{}", encode_path(&args.tag)));
    ctx.client.delete_empty(&path).await?;
    ctx.out
        .note(format!("Deleted tag {} from {}.", args.tag, repo));
    Ok(())
}

// ---------------------------------------------------------------------------
// commits
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct CommitsArgs {
    /// Branch or commit SHA to start from
    #[arg(value_name = "REF")]
    pub ref_: Option<String>,

    /// Filter by author (git regular expression)
    #[arg(long)]
    pub author: Option<String>,

    /// Filter by committer (git regular expression)
    #[arg(long)]
    pub committer: Option<String>,

    /// Only commits after this timestamp
    #[arg(long, value_name = "TIME")]
    pub since: Option<String>,

    /// Only commits before this timestamp
    #[arg(long, value_name = "TIME")]
    pub until: Option<String>,

    #[command(flatten)]
    pub target: RepoTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

/// `cnb repo commits`.
async fn commits(args: &CommitsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let query = crate::query!(
        "sha" => args.ref_.as_deref(),
        "author" => args.author.as_deref(),
        "committer" => args.committer.as_deref(),
        "since" => args.since.as_deref(),
        "until" => args.until.as_deref(),
    );
    let path = ctx.repo_path(&repo, "git/commits");
    let commits = list_page::<Commit>(ctx, &path, &query, args.out.should_paginate()).await?;
    let commits = limit_of(commits, args.out.limit);

    crate::cmd::util::emit(
        &ctx.out,
        &commits,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if commits.is_empty() {
                ctx.out.note("No commits found.");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    crate::output::text_cell("SHA"),
                    crate::output::text_cell("AUTHOR"),
                    crate::output::text_cell("DATE"),
                    crate::output::text_cell("MESSAGE"),
                ]);
                for c in &commits {
                    let date = c
                        .commit
                        .as_ref()
                        .and_then(|i| i.author.as_ref())
                        .and_then(|a| a.date.as_deref());
                    t.add_row(vec![
                        crate::output::text_cell(short_sha(Some(&c.sha)).to_string()),
                        crate::output::text_cell(c.author_name().to_string()),
                        crate::output::text_cell(crate::time::format_relative(date)),
                        crate::output::text_cell(c.message_head().to_string()),
                    ]);
                }
            });
        },
    )
}

// ---------------------------------------------------------------------------
// compare
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct CompareArgs {
    /// Base ref, or `BASE...HEAD`
    #[arg(value_name = "BASE")]
    pub base: String,

    /// Head ref
    #[arg(value_name = "HEAD")]
    pub head: Option<String>,

    #[command(flatten)]
    pub target: RepoTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

/// `cnb repo compare`.
///
/// Accepts both `cnb repo compare main feature` and the single-token
/// `base...head` form the API documents.
async fn compare(args: &CompareArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let base_head = base_head_arg(&args.base, args.head.as_deref())?;
    let path = ctx.repo_path(&repo, &format!("git/compare/{base_head}"));
    let data: Compare = ctx.client.get(&path, &[]).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &data,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.note(format!(
                "{} commit(s), {} file(s) changed.",
                data.total_commits.unwrap_or(data.commits.len() as i64),
                data.files.len()
            ));
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    crate::output::text_cell("SHA"),
                    crate::output::text_cell("AUTHOR"),
                    crate::output::text_cell("MESSAGE"),
                ]);
                for c in &data.commits {
                    t.add_row(vec![
                        crate::output::text_cell(short_sha(Some(&c.sha)).to_string()),
                        crate::output::text_cell(c.author_name().to_string()),
                        crate::output::text_cell(c.message_head().to_string()),
                    ]);
                }
            });
            if !data.files.is_empty() {
                ctx.out.blank();
                ctx.out.table(|t: &mut Table| {
                    t.set_header(vec![
                        crate::output::text_cell("FILE"),
                        crate::output::text_cell("STATUS"),
                        crate::output::text_cell("+"),
                        crate::output::text_cell("-"),
                    ]);
                    for f in &data.files {
                        let name = if f.filename.is_empty() {
                            "-"
                        } else {
                            &f.filename
                        };
                        t.add_row(vec![
                            crate::output::text_cell(name),
                            crate::output::text_cell(
                                f.status.clone().unwrap_or_else(|| "-".into()),
                            ),
                            crate::output::num_cell(f.additions.unwrap_or(0)),
                            crate::output::num_cell(f.deletions.unwrap_or(0)),
                        ]);
                    }
                });
            }
        },
    )
}

/// Build the `BASE...HEAD` path segment the compare endpoint expects.
fn base_head_arg(base: &str, head: Option<&str>) -> Result<String> {
    match head {
        Some(h) => Ok(format!("{base}...{h}")),
        None if base.contains("...") => Ok(base.to_string()),
        None => Err(Error::Usage {
            message: "compare needs two refs, e.g. `cnb repo compare main feature` or \
                      `main...feature`"
                .into(),
        }),
    }
}

// ---------------------------------------------------------------------------
// contents / raw
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct ContentsArgs {
    /// Path inside the repository; omit for the root
    #[arg(value_name = "PATH")]
    pub path: Option<String>,

    /// Branch, tag, or commit to read from
    #[arg(short, long, value_name = "REF")]
    pub ref_: Option<String>,

    #[command(flatten)]
    pub target: RepoTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct RawArgs {
    /// Path inside the repository
    #[arg(value_name = "PATH")]
    pub path: String,

    /// Branch, tag, or commit to read from
    #[arg(short, long, value_name = "REF")]
    pub ref_: Option<String>,

    /// Maximum number of bytes to read
    #[arg(long, value_name = "BYTES")]
    pub max_bytes: Option<u64>,

    #[command(flatten)]
    pub target: RepoTarget,
}

/// `cnb repo contents`. Prints files verbatim and renders directories.
async fn contents(args: &ContentsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let query = crate::query!("ref" => args.ref_.as_deref());
    let path = match args.path.as_deref().filter(|p| !p.is_empty()) {
        None => ctx.repo_path(&repo, "git/contents"),
        Some(p) => ctx.repo_path(&repo, &format!("git/contents/{}", encode_path(p))),
    };
    let data: Content = ctx.client.get(&path, &query).await?;

    // A file arrives with its content inline; a directory arrives with
    // `entries` populated. Encoding is the stronger signal, since `type` is
    // absent on some file responses. In JSON/jq/template mode, emit the
    // structured `Content` payload instead of dumping raw decoded text early.
    if !ctx.out.is_json()
        && ctx.out.jq().is_none()
        && args.out.template.is_none()
        && (data.encoding.is_some() || data.kind.as_deref() == Some("file"))
    {
        let text = decode_content(&data)?;
        crate::cmd::util::page_text(&ctx.out, &text)?;
        return Ok(());
    }

    crate::cmd::util::emit(
        &ctx.out,
        &data,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if data.entries.is_empty() {
                ctx.out.note("No entries found.");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    crate::output::text_cell("TYPE"),
                    crate::output::text_cell("NAME"),
                    crate::output::text_cell("SIZE"),
                ]);
                for e in &data.entries {
                    t.add_row(vec![
                        crate::output::text_cell(e.kind.clone().unwrap_or_else(|| "-".into())),
                        crate::output::text_cell(e.name.clone().unwrap_or_else(|| "-".into())),
                        crate::output::num_cell(e.size.unwrap_or(0)),
                    ]);
                }
            });
        },
    )
}

/// `cnb repo raw`: raw bytes straight from the git object store.
async fn raw(args: &RawArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let git_ref = args.ref_.clone().unwrap_or_else(|| "HEAD".to_string());
    let path = ctx.repo_path(
        &repo,
        &format!("git/raw/{}/{}", git_ref, args.path.trim_start_matches('/')),
    );
    let query = [(
        "max_in_byte",
        args.max_bytes.map(|b| b.to_string()).unwrap_or_default(),
    )];
    let bytes = ctx.client.get_bytes(&path, &query).await?;
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    std::io::Write::write_all(&mut lock, &bytes).map_err(|e| Error::Io {
        message: "could not write raw content".into(),
        source: e,
    })?;
    Ok(())
}

/// Decode the `content` of a file entry.
///
/// CNB follows the GitHub convention: `base64` for binary-safe transport.
/// Unencoded text is passed through, so `cnb repo contents README.md` never
/// fails on a shape we did not anticipate.
fn decode_content(entry: &Content) -> Result<String> {
    let Some(raw) = entry.content.as_deref() else {
        return Err(Error::Decode {
            what: "contents".into(),
            message: "response carried no content".into(),
        });
    };
    // Whitespace is insignificant inside a base64 payload.
    let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    match entry.encoding.as_deref() {
        Some("base64") => {
            use base64::Engine as _;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(compact)
                .map_err(|e| Error::Decode {
                    what: "contents".into(),
                    message: format!("invalid base64: {e}"),
                })?;
            String::from_utf8(bytes).map_err(|e| Error::Decode {
                what: "contents".into(),
                message: format!("content is not valid UTF-8: {e}"),
            })
        }
        _ => Ok(raw.to_string()),
    }
}

// ---------------------------------------------------------------------------
// download (archive)
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct DownloadArgs {
    /// Branch, tag, or commit to archive; defaults to the default branch
    #[arg(value_name = "REF", default_value = "archive")]
    pub ref_: String,

    /// Archive format: tarball or zip
    #[arg(long, value_name = "FORMAT", default_value = "tarball")]
    pub format: String,

    /// Write the archive to this file instead of stdout
    #[arg(short, long, value_name = "FILE")]
    pub output: Option<String>,

    #[command(flatten)]
    pub target: RepoTarget,
}

/// `cnb repo download`.
///
/// The archive endpoint is `/{repo}/-/git/archive/{ref_with_path}`, where a
/// trailing `.tar.gz` / `.zip` selects the format. The bare word `archive` is
/// the platform's shorthand for "default branch, tarball", so it is passed
/// through untouched.
async fn download(args: &DownloadArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let ext = archive_extension(&args.format)?;
    let git_ref = if args.ref_ == "archive" {
        "archive".to_string()
    } else {
        format!("{}.{}", args.ref_, ext)
    };
    let path = ctx.repo_path(&repo, &format!("git/archive/{git_ref}"));
    let bytes = ctx.client.get_bytes(&path, &[]).await?;

    match args.output.as_deref() {
        None => {
            let stdout = std::io::stdout();
            let mut lock = stdout.lock();
            std::io::Write::write_all(&mut lock, &bytes).map_err(|e| Error::Io {
                message: "could not write archive".into(),
                source: e,
            })?;
        }
        Some(file) => {
            std::fs::write(file, &bytes).map_err(|e| Error::Io {
                message: format!("could not write {file}"),
                source: e,
            })?;
            ctx.out.note(format!(
                "Wrote {} ({} bytes) to {file}.",
                git_ref,
                bytes.len()
            ));
        }
    }
    Ok(())
}

/// Map `--format` onto the archive suffix the API expects.
fn archive_extension(format: &str) -> Result<&'static str> {
    match format.trim().to_lowercase().as_str() {
        "tarball" | "tar" | "tar.gz" | "tgz" => Ok("tar.gz"),
        "zip" => Ok("zip"),
        other => Err(Error::Usage {
            message: format!("unknown archive format '{other}' (use tarball or zip)"),
        }),
    }
}

// ---------------------------------------------------------------------------
// labels
// ---------------------------------------------------------------------------

/// `cnb label` top-level entry point (shortcut for `cnb repo label`).
#[derive(Debug, Args)]
pub struct LabelArgs {
    #[command(subcommand)]
    pub command: LabelCommand,
}

#[derive(Debug, Subcommand)]
pub enum LabelCommand {
    /// List labels
    List(LabelListArgs),

    /// Create a label
    Create(LabelCreateArgs),

    /// Update a label
    #[command(visible_alias = "edit")]
    Update(LabelUpdateArgs),

    /// Delete a label
    Delete(LabelDeleteArgs),
}

#[derive(Debug, Args)]
pub struct LabelListArgs {
    #[command(flatten)]
    pub target: RepoTarget,

    /// Filter labels by keyword
    #[arg(long, value_name = "KEYWORD")]
    pub keyword: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct LabelCreateArgs {
    /// Label name
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Label color, e.g. ff0000
    #[arg(long, default_value = "ededed")]
    pub color: String,

    /// Label description
    #[arg(short, long)]
    pub description: Option<String>,

    #[command(flatten)]
    pub target: RepoTarget,
}

#[derive(Debug, Args)]
pub struct LabelUpdateArgs {
    /// Current label name
    #[arg(value_name = "NAME")]
    pub name: String,

    /// New label name
    #[arg(long)]
    pub new_name: Option<String>,

    /// New color
    #[arg(long)]
    pub color: Option<String>,

    /// New description
    #[arg(short, long)]
    pub description: Option<String>,

    #[command(flatten)]
    pub target: RepoTarget,
}

#[derive(Debug, Args)]
pub struct LabelDeleteArgs {
    /// Label to delete
    #[arg(value_name = "NAME")]
    pub name: String,

    #[command(flatten)]
    pub target: RepoTarget,

    #[command(flatten)]
    pub confirm: ConfirmArgs,
}

/// Body of `POST /{repo}/-/labels` (`api.PostLabelForm`).
#[derive(Debug, Serialize)]
struct PostLabelForm<'a> {
    name: &'a str,
    color: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
}

/// Body of `PATCH /{repo}/-/labels/{name}` (`api.PatchLabelForm`).
#[derive(Debug, Default, Serialize)]
struct PatchLabelForm<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    new_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    color: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
}

/// `cnb repo label list`.
async fn label_list(args: &LabelListArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "labels");
    let query = crate::query!("keyword" => args.keyword.as_deref());
    let labels = list_page::<Label>(ctx, &path, &query, args.out.should_paginate()).await?;
    let labels = limit_of(labels, args.out.limit);

    crate::cmd::util::emit(
        &ctx.out,
        &labels,
        &args.out.fields(),
        args.out.template.as_deref(),
        || render_label_table(ctx, &labels),
    )
}

fn render_label_table(ctx: &Context, labels: &[Label]) {
    if labels.is_empty() {
        ctx.out.note("No labels found.");
        return;
    }
    ctx.out.table(|t: &mut Table| {
        t.set_header(vec![
            crate::output::text_cell("NAME"),
            crate::output::text_cell("COLOR"),
            crate::output::text_cell("DESCRIPTION"),
        ]);
        for l in labels {
            t.add_row(vec![
                crate::output::text_cell(l.name.clone()),
                crate::output::text_cell(l.color.clone().unwrap_or_else(|| "-".into())),
                crate::output::text_cell(l.description.clone().unwrap_or_default()),
            ]);
        }
    });
}

/// `cnb repo label create`.
async fn label_create(args: &LabelCreateArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "labels");
    let body = PostLabelForm {
        name: &args.name,
        color: &args.color,
        description: args.description.as_deref(),
    };
    let created: Label = ctx.client.post(&path, &body).await?;
    ctx.out
        .note(format!("Created label {} in {}.", created.name, repo));
    Ok(())
}

/// `cnb repo label update`.
async fn label_update(args: &LabelUpdateArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let body = PatchLabelForm {
        new_name: args.new_name.as_deref(),
        color: args.color.as_deref(),
        description: args.description.as_deref(),
    };
    if body.new_name.is_none() && body.color.is_none() && body.description.is_none() {
        return Err(Error::Usage {
            message: "nothing to update; pass --new-name, --color, or --description".into(),
        });
    }
    let path = ctx.repo_path(&repo, &format!("labels/{}", encode_path(&args.name)));
    let updated: Label = ctx.client.patch(&path, &body).await?;
    ctx.out
        .note(format!("Updated label {} in {}.", updated.name, repo));
    Ok(())
}

/// `cnb repo label delete`.
async fn label_delete(args: &LabelDeleteArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let prompt = format!("Delete label {} from {}?", args.name, repo);
    if !args.confirm.confirm(&prompt)? {
        ctx.out.note("Aborted.");
        return Ok(());
    }
    let path = ctx.repo_path(&repo, &format!("labels/{}", encode_path(&args.name)));
    ctx.client.delete_empty(&path).await?;
    ctx.out
        .note(format!("Deleted label {} from {}.", args.name, repo));
    Ok(())
}

// ---------------------------------------------------------------------------
// members
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct MembersArgs {
    #[command(flatten)]
    pub target: RepoTarget,

    /// Filter by role
    #[arg(long, value_name = "ROLE")]
    pub role: Option<String>,

    /// Filter by username
    #[arg(long, value_name = "QUERY")]
    pub search: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

/// `cnb repo members`.
async fn members(args: &MembersArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "members");
    let query = crate::query!(
        "role" => args.role.as_deref(),
        "search" => args.search.as_deref(),
    );
    let members = list_page::<Member>(ctx, &path, &query, args.out.should_paginate()).await?;
    let members = limit_of(members, args.out.limit);

    crate::cmd::util::emit(
        &ctx.out,
        &members,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if members.is_empty() {
                ctx.out.note("No members found.");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    crate::output::text_cell("USERNAME"),
                    crate::output::text_cell("NICKNAME"),
                    crate::output::text_cell("ROLE"),
                ]);
                for m in &members {
                    t.add_row(vec![
                        crate::output::text_cell(m.login().to_string()),
                        crate::output::text_cell(m.nickname.clone().unwrap_or_default()),
                        crate::output::text_cell(
                            m.role
                                .clone()
                                .or_else(|| access_label(&m.access_level))
                                .unwrap_or_else(|| "-".into()),
                        ),
                    ]);
                }
            });
        },
    )
}

/// Render the `access_level` the members endpoint returns, which is a number
/// on repo-scoped calls and a string on some others.
fn access_label(level: &Option<serde_json::Value>) -> Option<String> {
    match level.as_ref()? {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Number(n) => n.as_i64().map(|n| n.to_string()),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// branch protections
// ---------------------------------------------------------------------------

/// A branch protection rule (`api.BranchProtection`).
///
/// Only the fields worth surfacing in a table are named; the rest rides along
/// via `#[serde(flatten)]` so `--json` still exposes the whole payload.
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BranchProtection {
    pub id: Option<serde_json::Value>,
    pub rule: Option<String>,
    pub allow_pushes: Option<bool>,
    pub allow_force_pushes: Option<bool>,
    pub allow_deletions: Option<bool>,
    pub required_pull_request_reviews: Option<bool>,
    pub required_status_checks: Option<bool>,
    #[serde(flatten)]
    pub extra: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Subcommand)]
pub enum ProtectionCommand {
    /// List branch protection rules
    List(ProtectionListArgs),

    /// Create a branch protection rule
    Create(ProtectionCreateArgs),

    /// Delete a branch protection rule
    Delete(ProtectionDeleteArgs),
}

#[derive(Debug, Args)]
pub struct ProtectionListArgs {
    #[command(flatten)]
    pub target: RepoTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct ProtectionCreateArgs {
    /// Branch name pattern, wildcards allowed
    #[arg(value_name = "RULE")]
    pub rule: String,

    /// Allow pushes to matching branches
    #[arg(long)]
    pub allow_pushes: bool,

    /// Allow force pushes
    #[arg(long)]
    pub allow_force_pushes: bool,

    /// Allow deletions
    #[arg(long)]
    pub allow_deletions: bool,

    /// Require pull request reviews
    #[arg(long)]
    pub required_pull_request_reviews: bool,

    /// Require status checks to pass
    #[arg(long)]
    pub required_status_checks: bool,

    #[command(flatten)]
    pub target: RepoTarget,
}

#[derive(Debug, Args)]
pub struct ProtectionDeleteArgs {
    /// Protection rule id, as shown by `cnb repo protection list`
    #[arg(value_name = "ID")]
    pub id: String,

    #[command(flatten)]
    pub target: RepoTarget,

    #[command(flatten)]
    pub confirm: ConfirmArgs,
}

/// Body of `POST /{repo}/-/settings/branch-protections`.
///
/// The endpoint reuses `api.BranchProtection` as its form, so the booleans are
/// always sent — a rule that omitted them would read as "deny".
#[derive(Debug, Serialize)]
struct BranchProtectionForm<'a> {
    rule: &'a str,
    allow_pushes: bool,
    allow_force_pushes: bool,
    allow_deletions: bool,
    required_pull_request_reviews: bool,
    required_status_checks: bool,
}

/// `cnb repo protection list`.
async fn protection_list(args: &ProtectionListArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "settings/branch-protections");
    let rules: Vec<BranchProtection> = ctx.client.get(&path, &[]).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &rules,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if rules.is_empty() {
                ctx.out.note("No branch protection rules found.");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    crate::output::text_cell("ID"),
                    crate::output::text_cell("RULE"),
                    crate::output::text_cell("PUSH"),
                    crate::output::text_cell("FORCE PUSH"),
                    crate::output::text_cell("DELETE"),
                    crate::output::text_cell("REVIEW"),
                    crate::output::text_cell("STATUS CHECKS"),
                ]);
                for r in &rules {
                    t.add_row(vec![
                        crate::output::text_cell(value_string(&r.id)),
                        crate::output::text_cell(r.rule.clone().unwrap_or_else(|| "-".into())),
                        crate::output::text_cell(yes_no(r.allow_pushes)),
                        crate::output::text_cell(yes_no(r.allow_force_pushes)),
                        crate::output::text_cell(yes_no(r.allow_deletions)),
                        crate::output::text_cell(yes_no(r.required_pull_request_reviews)),
                        crate::output::text_cell(yes_no(r.required_status_checks)),
                    ]);
                }
            });
        },
    )
}

/// `cnb repo protection create`.
async fn protection_create(args: &ProtectionCreateArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "settings/branch-protections");
    let body = BranchProtectionForm {
        rule: &args.rule,
        allow_pushes: args.allow_pushes,
        allow_force_pushes: args.allow_force_pushes,
        allow_deletions: args.allow_deletions,
        required_pull_request_reviews: args.required_pull_request_reviews,
        required_status_checks: args.required_status_checks,
    };
    ctx.client
        .post::<_, serde_json::Value>(&path, &body)
        .await?;
    ctx.out.note(format!(
        "Created branch protection '{}' in {}.",
        args.rule, repo
    ));
    Ok(())
}

/// `cnb repo protection delete`.
async fn protection_delete(args: &ProtectionDeleteArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let prompt = format!("Delete branch protection rule {} from {}?", args.id, repo);
    if !args.confirm.confirm(&prompt)? {
        ctx.out.note("Aborted.");
        return Ok(());
    }
    let path = ctx.repo_path(
        &repo,
        &format!("settings/branch-protections/{}", encode_path(&args.id)),
    );
    ctx.client.delete_empty(&path).await?;
    ctx.out.note(format!(
        "Deleted branch protection rule {} from {}.",
        args.id, repo
    ));
    Ok(())
}

// ---------------------------------------------------------------------------
// archive / unarchive / transfer / settings
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct ArchiveArgs {
    #[command(flatten)]
    pub target: RepoTarget,
}

#[derive(Debug, Args)]
pub struct TransferArgs {
    /// New owner and name, e.g. new-owner/new-name
    #[arg(value_name = "OWNER/REPO")]
    pub destination: String,

    #[command(flatten)]
    pub target: RepoTarget,

    #[command(flatten)]
    pub confirm: ConfirmArgs,
}

#[derive(Debug, Args)]
pub struct SettingsArgs {
    #[command(flatten)]
    pub target: RepoTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

/// Body of `POST /{repo}/-/transfer` (`dto.TransferSlugReq`).
///
/// The endpoint takes both sides of the move explicitly, so the source is
/// echoed back even though the path already names it.
#[derive(Debug, Serialize)]
struct TransferSlugReq<'a> {
    source: &'a str,
    target: &'a str,
}

/// `cnb repo archive`.
async fn archive(args: &ArchiveArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "settings/archive");
    ctx.client.post_empty::<serde_json::Value>(&path).await?;
    ctx.out.note(format!("Archived {}.", repo.slug()));
    Ok(())
}

/// `cnb repo unarchive`.
async fn unarchive(args: &ArchiveArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "settings/unarchive");
    ctx.client.post_empty::<serde_json::Value>(&path).await?;
    ctx.out.note(format!("Unarchived {}.", repo.slug()));
    Ok(())
}

/// `cnb repo transfer`.
async fn transfer(args: &TransferArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let source = repo.slug();
    let destination = args.destination.trim();
    if destination.is_empty() {
        return Err(Error::Usage {
            message: "destination must be OWNER/REPO".into(),
        });
    }
    let prompt = format!("Transfer {source} to {destination}?");
    if !args.confirm.confirm(&prompt)? {
        ctx.out.note("Aborted.");
        return Ok(());
    }
    let path = ctx.repo_path(&repo, "transfer");
    let body = TransferSlugReq {
        source: &source,
        target: destination,
    };
    ctx.client
        .post::<_, serde_json::Value>(&path, &body)
        .await?;
    ctx.out
        .note(format!("Transferred {source} to {destination}."));
    Ok(())
}

/// `cnb repo settings`: repository details plus its protection rules.
async fn settings(args: &SettingsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let detail: Repository = ctx.client.get(&format!("/{}", repo.slug()), &[]).await?;
    let protections: Vec<BranchProtection> = ctx
        .client
        .get(&ctx.repo_path(&repo, "settings/branch-protections"), &[])
        .await?;

    #[derive(Serialize)]
    struct Settings<'a> {
        repository: &'a Repository,
        branch_protections: &'a [BranchProtection],
    }
    let value = Settings {
        repository: &detail,
        branch_protections: &protections,
    };

    crate::cmd::util::emit(
        &ctx.out,
        &value,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            render_repo_detail(ctx, &detail);
            ctx.out
                .line(format!("Branch protections ({}):", protections.len()));
            if protections.is_empty() {
                ctx.out.note("  none");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    crate::output::text_cell("RULE"),
                    crate::output::text_cell("PUSH"),
                    crate::output::text_cell("FORCE PUSH"),
                    crate::output::text_cell("DELETE"),
                    crate::output::text_cell("REVIEW"),
                ]);
                for r in &protections {
                    t.add_row(vec![
                        crate::output::text_cell(r.rule.clone().unwrap_or_else(|| "-".into())),
                        crate::output::text_cell(yes_no(r.allow_pushes)),
                        crate::output::text_cell(yes_no(r.allow_force_pushes)),
                        crate::output::text_cell(yes_no(r.allow_deletions)),
                        crate::output::text_cell(yes_no(r.required_pull_request_reviews)),
                    ]);
                }
            });
        },
    )
}

// ---------------------------------------------------------------------------
// small helpers
// ---------------------------------------------------------------------------

/// Percent-encode a path segment so spaces and `?` survive the URL.
///
/// Branch and tag names legitimately contain `/`; the API treats the leading
/// segments as the resource, so only the unsafe bytes within each segment are
/// encoded and the separators are preserved.
fn encode_path(segment: &str) -> String {
    segment
        .split('/')
        .map(|part| {
            let mut out = String::with_capacity(part.len());
            for b in part.bytes() {
                match b {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                        out.push(b as char)
                    }
                    other => out.push_str(&format!("%{other:02X}")),
                }
            }
            out
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// First 8 characters of a SHA, for tables where width matters.
fn short_sha(sha: Option<&str>) -> &str {
    match sha {
        Some(s) if s.len() > 8 => &s[..8],
        Some(s) if !s.is_empty() => s,
        _ => "-",
    }
}

/// First non-blank line of a possibly multi-line message.
fn first_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|l| !l.is_empty())
}

/// Render an optional bool for a table cell.
fn yes_no(value: Option<bool>) -> String {
    match value {
        Some(true) => "yes".to_string(),
        Some(false) => "no".to_string(),
        None => "-".to_string(),
    }
}

/// Render a JSON id as text, whatever its underlying type.
fn value_string(value: &Option<serde_json::Value>) -> String {
    match value {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        Some(other) => other.to_string(),
        None => "-".to_string(),
    }
}

// ---------------------------------------------------------------------------
// dispatch
// ---------------------------------------------------------------------------

/// Dispatch `cnb repo …`.
pub async fn run(args: &RepoArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        RepoCommand::View(a) => view(a, ctx).await,
        RepoCommand::Create(a) => create(a, ctx).await,
        RepoCommand::Edit(a) => edit(a, ctx).await,
        RepoCommand::Delete(a) => delete(a, ctx).await,
        RepoCommand::List(a) => list(a, ctx).await,
        RepoCommand::Clone(a) => clone(a, ctx).await,
        RepoCommand::Fork(a) => fork(a, ctx).await,
        RepoCommand::Branch(cmd) => match cmd {
            BranchCommand::List(a) => branch_list(a, ctx).await,
            BranchCommand::Create(a) => branch_create(a, ctx).await,
            BranchCommand::Delete(a) => branch_delete(a, ctx).await,
            BranchCommand::Lock(a) => branch_lock(a, ctx, true).await,
            BranchCommand::Unlock(a) => branch_lock(a, ctx, false).await,
        },
        RepoCommand::Tag(cmd) => match cmd {
            TagCommand::List(a) => tag_list(a, ctx).await,
            TagCommand::Create(a) => tag_create(a, ctx).await,
            TagCommand::Delete(a) => tag_delete(a, ctx).await,
        },
        RepoCommand::Commits(a) => commits(a, ctx).await,
        RepoCommand::Compare(a) => compare(a, ctx).await,
        RepoCommand::Contents(a) => contents(a, ctx).await,
        RepoCommand::Raw(a) => raw(a, ctx).await,
        RepoCommand::Download(a) => download(a, ctx).await,
        RepoCommand::Label(cmd) => run_label_command(cmd, ctx).await,
        RepoCommand::Members(a) => members(a, ctx).await,
        RepoCommand::Protection(cmd) => match cmd {
            ProtectionCommand::List(a) => protection_list(a, ctx).await,
            ProtectionCommand::Create(a) => protection_create(a, ctx).await,
            ProtectionCommand::Delete(a) => protection_delete(a, ctx).await,
        },
        RepoCommand::Archive(a) => archive(a, ctx).await,
        RepoCommand::Unarchive(a) => unarchive(a, ctx).await,
        RepoCommand::Transfer(a) => transfer(a, ctx).await,
        RepoCommand::Settings(a) => settings(a, ctx).await,
    }
}

/// Dispatch top-level `cnb label …`.
pub async fn run_label(args: &LabelArgs, ctx: &Context) -> Result<()> {
    run_label_command(&args.command, ctx).await
}

async fn run_label_command(cmd: &LabelCommand, ctx: &Context) -> Result<()> {
    match cmd {
        LabelCommand::List(a) => label_list(a, ctx).await,
        LabelCommand::Create(a) => label_create(a, ctx).await,
        LabelCommand::Update(a) => label_update(a, ctx).await,
        LabelCommand::Delete(a) => label_delete(a, ctx).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_name_accepts_both_forms() {
        assert_eq!(split_name("demo").unwrap(), (None, "demo"));
        assert_eq!(split_name("acme/demo").unwrap(), (Some("acme"), "demo"));
        assert_eq!(split_name("acme/demo.git").unwrap(), (Some("acme"), "demo"));
        // Nested group paths keep their full owner prefix.
        assert_eq!(
            split_name("acme/team/demo").unwrap(),
            (Some("acme/team"), "demo")
        );
        assert!(split_name("").is_err());
        // A dangling slash on either side is a typo, not a bare name.
        assert!(split_name("/demo").is_err());
        assert!(split_name("acme/").is_err());
    }
    #[test]
    fn visibility_aliases_map_to_the_documented_enum() {
        assert_eq!(normalize_visibility("Public").unwrap(), "public");
        assert_eq!(normalize_visibility("private").unwrap(), "private");
        // `internal` is gh's spelling; CNB calls the same member `secret`.
        assert_eq!(normalize_visibility("internal").unwrap(), "secret");
        assert_eq!(normalize_visibility("secret").unwrap(), "secret");
        assert!(normalize_visibility("nope").is_err());
    }

    #[test]
    fn archive_formats_map_to_suffixes() {
        assert_eq!(archive_extension("tarball").unwrap(), "tar.gz");
        assert_eq!(archive_extension("ZIP").unwrap(), "zip");
        assert_eq!(archive_extension("tar.gz").unwrap(), "tar.gz");
        assert!(archive_extension("rar").is_err());
    }

    #[test]
    fn path_segments_are_encoded_but_slashes_survive() {
        assert_eq!(encode_path("feature/login"), "feature/login");
        assert_eq!(encode_path("a b"), "a%20b");
        assert_eq!(encode_path("v1.0.0"), "v1.0.0");
        assert_eq!(encode_path("needs/encoding here"), "needs/encoding%20here");
    }

    #[test]
    fn short_sha_truncates_to_eight() {
        assert_eq!(short_sha(Some("abcdef1234567890")), "abcdef12");
        assert_eq!(short_sha(Some("abc")), "abc");
        assert_eq!(short_sha(None), "-");
        assert_eq!(short_sha(Some("")), "-");
    }

    #[test]
    fn base64_file_content_is_decoded() {
        let entry = Content {
            encoding: Some("base64".into()),
            content: Some("aGVsbG8gd29ybGQ=".into()),
            ..Content::default()
        };
        assert_eq!(decode_content(&entry).unwrap(), "hello world");
    }

    #[test]
    fn base64_payloads_survive_embedded_newlines() {
        let entry = Content {
            encoding: Some("base64".into()),
            content: Some("aGVsbG8g\nd29ybGQ=\n".into()),
            ..Content::default()
        };
        assert_eq!(decode_content(&entry).unwrap(), "hello world");
    }

    #[test]
    fn plaintext_content_passes_through() {
        let entry = Content {
            content: Some("plain text".into()),
            ..Content::default()
        };
        assert_eq!(decode_content(&entry).unwrap(), "plain text");
    }

    #[test]
    fn content_without_payload_is_a_decode_error() {
        assert!(matches!(
            decode_content(&Content::default()),
            Err(Error::Decode { .. })
        ));
    }

    #[test]
    fn compare_accepts_both_base_head_forms() {
        assert_eq!(base_head_arg("main", Some("feat")).unwrap(), "main...feat");
        assert_eq!(base_head_arg("main...feat", None).unwrap(), "main...feat");
        // A lone ref cannot be compared against itself.
        assert!(matches!(
            base_head_arg("main", None),
            Err(Error::Usage { .. })
        ));
    }

    #[test]
    fn optional_bools_render_for_tables() {
        assert_eq!(yes_no(Some(true)), "yes");
        assert_eq!(yes_no(Some(false)), "no");
        assert_eq!(yes_no(None), "-");
    }

    #[test]
    fn ids_render_regardless_of_json_type() {
        assert_eq!(
            value_string(&Some(serde_json::Value::String("42".into()))),
            "42"
        );
        assert_eq!(value_string(&Some(serde_json::json!(42))), "42");
        assert_eq!(value_string(&None), "-");
    }

    #[test]
    fn branch_protection_keeps_unknown_fields() {
        let raw = r#"{"id":"7","rule":"main","allow_pushes":true,"something_new":1}"#;
        let rule: BranchProtection = serde_json::from_str(raw).unwrap();
        assert_eq!(rule.rule.as_deref(), Some("main"));
        assert_eq!(rule.allow_pushes, Some(true));
        assert_eq!(rule.extra["something_new"], serde_json::json!(1));
    }

    #[test]
    fn branch_protection_form_always_sends_booleans() {
        // Rules default to "deny", so an omitted flag must not be omitted
        // from the wire form.
        let body = BranchProtectionForm {
            rule: "main",
            allow_pushes: false,
            allow_force_pushes: false,
            allow_deletions: false,
            required_pull_request_reviews: true,
            required_status_checks: false,
        };
        let json = serde_json::to_value(&body).unwrap();
        assert_eq!(json["rule"], serde_json::json!("main"));
        assert_eq!(json["allow_pushes"], serde_json::json!(false));
        assert_eq!(
            json["required_pull_request_reviews"],
            serde_json::json!(true)
        );
    }

    #[test]
    fn repo_patch_omits_unset_fields() {
        let body = RepoPatch {
            description: Some("hi"),
            ..RepoPatch::default()
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"description": "hi"})
        );
    }

    #[test]
    fn create_repo_request_matches_the_documented_shape() {
        let body = CreateRepoReq {
            name: "demo",
            description: Some("a demo"),
            visibility: "private",
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"name": "demo", "description": "a demo", "visibility": "private"})
        );
    }

    #[test]
    fn create_branch_form_skips_an_unset_start_point() {
        let with = CreateBranchForm {
            name: "feat",
            start_point: Some("main"),
        };
        assert_eq!(
            serde_json::to_value(&with).unwrap(),
            serde_json::json!({"name": "feat", "start_point": "main"})
        );
        let without = CreateBranchForm {
            name: "feat",
            start_point: None,
        };
        assert_eq!(
            serde_json::to_value(&without).unwrap(),
            serde_json::json!({"name": "feat"})
        );
    }

    #[test]
    fn transfer_request_echoes_both_sides() {
        let body = TransferSlugReq {
            source: "acme/demo",
            target: "other/demo",
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"source": "acme/demo", "target": "other/demo"})
        );
    }

    #[test]
    fn label_patch_uses_new_name_not_name() {
        let body = PatchLabelForm {
            new_name: Some("bug"),
            color: Some("ff0000"),
            description: None,
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"new_name": "bug", "color": "ff0000"})
        );
    }

    #[test]
    fn access_level_renders_from_numbers_or_strings() {
        assert_eq!(
            access_label(&Some(serde_json::json!(30))),
            Some("30".into())
        );
        assert_eq!(
            access_label(&Some(serde_json::json!("owner"))),
            Some("owner".into())
        );
        assert_eq!(access_label(&None), None);
        assert_eq!(access_label(&Some(serde_json::json!(null))), None);
    }

    #[test]
    fn first_line_skips_leading_blanks() {
        assert_eq!(first_line("subject\n\nbody"), Some("subject"));
        assert_eq!(first_line("\n\nsubject"), Some("subject"));
        assert_eq!(first_line(""), None);
        assert_eq!(first_line("\n\n"), None);
    }

    #[test]
    fn limit_is_applied_after_pagination() {
        assert_eq!(limit_of(vec![1, 2, 3, 4], Some(2)), vec![1, 2]);
        assert_eq!(limit_of(vec![1, 2, 3, 4], Some(0)), Vec::<i32>::new());
        assert_eq!(limit_of(vec![1, 2], None), vec![1, 2]);
    }
}
