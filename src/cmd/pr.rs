//! Merge request commands: `cnb pr <subcommand>`.
//!
//! Mirrors `gh pr` for muscle memory: `list`, `view`, `create`, `edit`,
//! `close`, `reopen`, `ready`, `merge`, `comments`, `comment`, `review`,
//! `checks`, `diff`, `files`, `commits`, `labels`, `assignees`, `reviewers`,
//! `checkout`.
//!
//! PR numbers are read from a positional argument, falling back to the
//! `CNB_PULL_REQUEST_IID` env var CNB pipelines inject for the PR that
//! triggered the build, so `cnb pr view` works inside a pipeline the way
//! `gh` works inside GitHub Actions.

use clap::{Args, Subcommand};
use colored::Colorize;
use serde::Serialize;

use crate::api::model::{Comment, Commit, Label, MergeResult, PullFile, PullRequest, Review};
use crate::context::Context;
use crate::error::{Error, Result};

/// Env var CNB pipelines set for the merge request that triggered the build.
pub const PR_NUMBER_ENV: &str = "CNB_PULL_REQUEST_IID";

/// Ref CNB exposes for a PR head; verified against `git ls-remote`.
pub const PR_HEAD_REF: &str = "refs/pull/{number}/head";

/// Ref CNB exposes for a PR's trial-merge commit.
pub const PR_MERGE_REF: &str = "refs/pull/{number}/merge";

#[derive(Debug, Args)]
pub struct PrArgs {
    #[command(subcommand)]
    pub command: PrCommand,
}

#[derive(Debug, Subcommand)]
pub enum PrCommand {
    /// List merge requests in a repository
    List(ListArgs),

    /// View a merge request
    View(ViewArgs),

    /// Create a merge request
    Create(CreateArgs),

    /// Edit a merge request
    Edit(EditArgs),

    /// Close a merge request
    Close(CloseArgs),

    /// Reopen a merge request
    Reopen(ReopenArgs),

    /// Mark a draft merge request as ready for review
    Ready(ReadyArgs),

    /// Merge a merge request
    Merge(MergeArgs),

    /// List comments on a merge request
    Comments(CommentsArgs),

    /// Add a comment to a merge request
    Comment(CommentArgs),

    /// Submit a review on a merge request
    Review(ReviewArgs),

    /// List reviews on a merge request
    Reviews(ReviewsArgs),

    /// Show commit status checks for a merge request
    Checks(ChecksArgs),

    /// Show the diff for a merge request
    Diff(DiffArgs),

    /// List changed files for a merge request
    Files(FilesArgs),

    /// List commits in a merge request
    Commits(CommitsArgs),

    /// Manage labels on a merge request
    Labels(LabelsArgs),

    /// Manage assignees on a merge request
    Assignees(AssigneesArgs),

    /// Manage reviewers on a merge request
    Reviewers(ReviewersArgs),

    /// Check out a merge request's branch locally
    Checkout(CheckoutArgs),
}

/// Run `cnb pr …`.
pub async fn run(args: &PrArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        PrCommand::List(a) => list(a, ctx).await,
        PrCommand::View(a) => view(a, ctx).await,
        PrCommand::Create(a) => create(a, ctx).await,
        PrCommand::Edit(a) => edit(a, ctx).await,
        PrCommand::Close(a) => set_state(&a.out, &a.target, ctx, "closed").await,
        PrCommand::Reopen(a) => set_state(&a.out, &a.target, ctx, "open").await,
        PrCommand::Ready(a) => ready(a, ctx).await,
        PrCommand::Merge(a) => merge(a, ctx).await,
        PrCommand::Comments(a) => comments(a, ctx).await,
        PrCommand::Comment(a) => comment(a, ctx).await,
        PrCommand::Review(a) => review(a, ctx).await,
        PrCommand::Reviews(a) => reviews(a, ctx).await,
        PrCommand::Checks(a) => checks(a, ctx).await,
        PrCommand::Diff(a) => diff(a, ctx).await,
        PrCommand::Files(a) => files(a, ctx).await,
        PrCommand::Commits(a) => commits(a, ctx).await,
        PrCommand::Labels(a) => labels(a, ctx).await,
        PrCommand::Assignees(a) => assignees(a, ctx).await,
        PrCommand::Reviewers(a) => reviewers(a, ctx).await,
        PrCommand::Checkout(a) => checkout(a, ctx).await,
    }
}

// ---------------------------------------------------------------------------
// shared argument fragments
// ---------------------------------------------------------------------------

/// Every subcommand that targets one merge request embeds this.
#[derive(Debug, Args)]
pub struct PrTarget {
    /// Merge request number; defaults to $CNB_PULL_REQUEST_IID
    #[arg(value_name = "NUMBER")]
    pub number: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,
}

impl PrTarget {
    fn number(&self, ctx: &Context) -> Result<String> {
        ctx.number_from(self.number.as_deref(), PR_NUMBER_ENV)
    }
}

/// `--add-label` / `--remove-label` shared by create and edit.
#[derive(Debug, Args)]
pub struct LabelEdit {
    /// Add these labels (repeatable)
    #[arg(long, value_name = "NAME")]
    pub add_label: Vec<String>,

    /// Remove these labels (repeatable)
    #[arg(long, value_name = "NAME")]
    pub remove_label: Vec<String>,
}

// ---------------------------------------------------------------------------
// list
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Filter by state: open, closed, or all
    #[arg(long, value_name = "STATE")]
    pub state: Option<String>,

    /// Filter by author usernames (comma separated)
    #[arg(long, value_name = "USERS")]
    pub author: Option<Vec<String>>,

    /// Filter by assignee usernames (comma separated); use "-" for unassigned
    #[arg(long, value_name = "USERS")]
    pub assignee: Option<Vec<String>>,

    /// Filter by label names (comma separated)
    #[arg(long, value_name = "LABELS")]
    pub label: Option<Vec<String>>,

    /// Label match mode when filtering by several labels
    #[arg(long, value_name = "OP")]
    pub labels_operator: Option<String>,

    /// Filter by reviewer usernames (comma separated)
    #[arg(long, value_name = "USERS")]
    pub reviewer: Option<Vec<String>>,

    /// Reviewer match mode when filtering by several reviewers
    #[arg(long, value_name = "OP")]
    pub reviewers_operator: Option<String>,

    /// Filter by target branch
    #[arg(long, value_name = "BRANCH")]
    pub base: Option<String>,

    /// Sort order, e.g. created_at, -created_at, -updated_at
    #[arg(long, value_name = "FIELD")]
    pub order: Option<String>,

    /// Updated-time range start (YYYY-MM-DD)
    #[arg(long, value_name = "DATE")]
    pub updated_begin: Option<String>,

    /// Updated-time range end (YYYY-MM-DD)
    #[arg(long, value_name = "DATE")]
    pub updated_end: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

/// Join repeatable `--flag` values into the comma-separated form CNB wants.
///
/// `--label a --label b` and `--label a,b` are equivalent in `gh`, so we
/// flatten both spellings into one query value.
fn join_csv(values: &Option<Vec<String>>) -> Option<String> {
    let joined = values
        .as_ref()?
        .iter()
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(",");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

/// Build the query for `GET /{repo}/-/pulls`.
fn list_query(args: &ListArgs) -> Vec<(&str, String)> {
    let mut query: Vec<(&str, String)> = Vec::new();
    let mut push = |key: &'static str, value: Option<String>| {
        if let Some(v) = value {
            query.push((key, v));
        }
    };
    push("state", normalize_state(args.state.as_deref()));
    push("authors", join_csv(&args.author));
    push("assignees", join_csv(&args.assignee));
    push("labels", join_csv(&args.label));
    push("labels_operator", clean(args.labels_operator.as_deref()));
    push("reviewers", join_csv(&args.reviewer));
    push(
        "reviewers_operator",
        clean(args.reviewers_operator.as_deref()),
    );
    push("base_ref", clean(args.base.as_deref()));
    push("order_by", clean(args.order.as_deref()));
    push("updated_time_begin", clean(args.updated_begin.as_deref()));
    push("updated_time_end", clean(args.updated_end.as_deref()));
    query
}

/// Trim blanks away so an empty flag does not become an empty query param.
fn clean(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Accept the states users actually type and map them onto the API's.
///
/// `gh` users type `all`; CNB also accepts it, but `merged` is a display
/// concept rather than a server-side state, so it is filtered client-side.
/// Map the user-facing `--state` value onto what the API accepts.
///
/// `merged` is not a server-side state: the platform reports merged PRs as
/// `closed` with `is_merged` set, so it queries `closed` and the caller
/// filters client-side. Unrecognised values never reach the wire — see
/// [`validate_state`].
fn normalize_state(state: Option<&str>) -> Option<String> {
    match state.map(str::trim).filter(|s| !s.is_empty()) {
        Some("all") => Some("all".to_string()),
        Some("open") => Some("open".to_string()),
        Some("closed") => Some("closed".to_string()),
        Some("merged") => Some("closed".to_string()),
        _ => None,
    }
}

/// Reject an unrecognised `--state` before any request is made.
fn validate_state(state: Option<&str>) -> Result<()> {
    match state.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("all") | Some("open") | Some("closed") | Some("merged") => Ok(()),
        Some(other) => Err(Error::Usage {
            message: format!("invalid state \"{other}\": expected open, closed, merged, or all"),
        }),
    }
}

async fn list(args: &ListArgs, ctx: &Context) -> Result<()> {
    validate_state(args.state.as_deref())?;
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "pulls");
    let query = list_query(args);

    let pulls: Vec<PullRequest> = if has_client_filter(args) {
        fetch_client_filtered_pulls(ctx, &path, &query, args).await?
    } else if args.out.should_paginate() {
        ctx.client.paginate(&path, &query, args.out.limit).await?
    } else {
        let mut page: Vec<PullRequest> = ctx.client.get(&path, &query).await?;
        if let Some(limit) = args.out.limit {
            page.truncate(limit);
        }
        page
    };

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let color = ctx.out.color();
    crate::cmd::util::emit(&ctx.out, &pulls, &fields, template, || {
        if pulls.is_empty() {
            ctx.out.note("No merge requests found.");
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec![
                "#", "TITLE", "STATE", "BRANCH", "AUTHOR", "LABELS", "COMMENTS", "UPDATED",
            ]);
            for pr in &pulls {
                table.add_row(vec![
                    crate::output::num_cell(display_number(pr)),
                    crate::output::text_cell(pr.title.as_str()),
                    crate::output::state_cell(pr.display_state(), color),
                    crate::output::text_cell(format!("{} -> {}", pr.head_ref(), pr.base_ref())),
                    crate::output::text_cell(login_of(pr.author.as_ref())),
                    crate::output::text_cell(label_names(&pr.labels)),
                    crate::output::num_cell(pr.comment_count.unwrap_or(0)),
                    crate::output::text_cell(crate::time::format_relative(
                        pr.updated_at.as_deref(),
                    )),
                ]);
            }
        });
    })
}

fn has_client_filter(args: &ListArgs) -> bool {
    matches!(args.state.as_deref().map(str::trim), Some("merged"))
}

/// Paginate and apply client-side filters before truncating to `--limit`, so
/// `cnb pr list --state merged -L 5` yields 5 merged PRs even when closed
/// unmerged PRs precede them on the first page.
async fn fetch_client_filtered_pulls(
    ctx: &Context,
    path: &str,
    base_query: &[(&str, String)],
    args: &ListArgs,
) -> Result<Vec<PullRequest>> {
    if !args.out.should_paginate() {
        let page: Vec<PullRequest> = ctx.client.get(path, base_query).await?;
        return Ok(filter_and_limit_pulls(page, args));
    }
    let page_size = crate::api::client::DEFAULT_PAGE_SIZE;
    let mut filtered: Vec<PullRequest> = Vec::new();
    let mut page = 1u32;
    loop {
        let mut query: Vec<(&str, String)> = base_query.to_vec();
        query.push(("page", page.to_string()));
        query.push(("page_size", page_size.to_string()));

        let batch: Vec<PullRequest> = ctx.client.get(path, &query).await?;
        let got = batch.len();
        filtered.extend(apply_client_filters(batch, args));

        if !args.out.paginate {
            if let Some(limit) = args.out.limit {
                if filtered.len() >= limit {
                    filtered.truncate(limit);
                    return Ok(filtered);
                }
            }
        }
        if got < page_size as usize || page >= 500 {
            if let Some(limit) = args.out.limit {
                filtered.truncate(limit);
            }
            return Ok(filtered);
        }
        page += 1;
    }
}

/// Apply client-side filters and then truncate to `--limit`.
fn filter_and_limit_pulls(pulls: Vec<PullRequest>, args: &ListArgs) -> Vec<PullRequest> {
    let mut filtered = apply_client_filters(pulls, args);
    if let Some(limit) = args.out.limit {
        filtered.truncate(limit);
    }
    filtered
}

/// Apply the filters CNB's query string cannot express (`--state merged`).
fn apply_client_filters(pulls: Vec<PullRequest>, args: &ListArgs) -> Vec<PullRequest> {
    let wants_merged = matches!(args.state.as_deref().map(str::trim), Some("merged"));
    if !wants_merged {
        return pulls;
    }
    pulls
        .into_iter()
        .filter(|pr| pr.is_merged == Some(true))
        .collect()
}

// ---------------------------------------------------------------------------
// view
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct ViewArgs {
    /// Print the merge request body only
    #[arg(long)]
    pub body: bool,

    /// Print the web URL instead of the details
    #[arg(long)]
    pub web: bool,

    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

async fn view(args: &ViewArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let url = pr_url(ctx, &repo, &number);

    if args.web {
        crate::cmd::util::open_browser(&ctx.cfg, &url)?;
        ctx.print_url(&url);
        return Ok(());
    }

    let path = ctx.repo_path(&repo, &format!("pulls/{number}"));
    let pr: PullRequest = ctx.client.get(&path, &[]).await?;

    if args.body {
        let body = pr.body.clone().unwrap_or_default();
        ctx.out.line(body);
        return Ok(());
    }

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let color = ctx.out.color();
    crate::cmd::util::emit(&ctx.out, &pr, &fields, template, || {
        ctx.out.line(format!(
            "{} #{}",
            pr.title.as_str().bold(),
            display_number(&pr)
        ));
        ctx.out.line(state_label(pr.display_state(), color));
        ctx.out.blank();
        ctx.out
            .line(format!("Author:  {}", login_of(pr.author.as_ref())));
        ctx.out
            .line(format!("Branch:  {} -> {}", pr.head_ref(), pr.base_ref()));
        let labels = label_names(&pr.labels);
        if !labels.is_empty() {
            ctx.out.line(format!("Labels:  {labels}"));
        }
        let assignees = login_names(&pr.assignees);
        if !assignees.is_empty() {
            ctx.out.line(format!("Assignees: {assignees}"));
        }
        let reviewers = login_names(&pr.reviewers);
        if !reviewers.is_empty() {
            ctx.out.line(format!("Reviewers: {reviewers}"));
        }
        if let Some(reason) = &pr.blocked_on {
            ctx.out.line(format!("Blocked: {reason}"));
        }
        ctx.out.line(format!(
            "Created: {}",
            crate::time::format_relative(pr.created_at.as_deref())
        ));
        ctx.out.line(format!(
            "Updated: {}",
            crate::time::format_relative(pr.updated_at.as_deref())
        ));
        if let Some(body) = pr.body.as_deref().filter(|b| !b.trim().is_empty()) {
            ctx.out.blank();
            for line in body.lines() {
                ctx.out.line(line);
            }
        }
        ctx.out.blank();
        ctx.out.line(format!("View in browser: {url}"));
    })
}

// ---------------------------------------------------------------------------
// create
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct CreateArgs {
    /// Title of the merge request
    #[arg(short = 'T', long, value_name = "TITLE")]
    pub title: Option<String>,

    /// Body of the merge request
    #[arg(short, long, value_name = "BODY")]
    pub body: Option<String>,

    /// Read the body from a file ("-" for stdin)
    #[arg(long, value_name = "FILE")]
    pub body_file: Option<String>,

    /// Source branch; defaults to the current branch
    #[arg(short = 'H', long, value_name = "BRANCH")]
    pub head: Option<String>,

    /// Target branch
    #[arg(short = 'B', long, value_name = "BRANCH")]
    pub base: Option<String>,

    /// Repository of the source branch, for cross-repository requests
    #[arg(long, value_name = "OWNER/REPO")]
    pub head_repo: Option<String>,

    /// Create as a draft
    #[arg(long)]
    pub draft: bool,

    /// Open a web browser to create the merge request instead
    #[arg(long)]
    pub web: bool,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    #[command(flatten)]
    pub labels: LabelEdit,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

/// Body sent to `POST /{repo}/-/pulls`.
#[derive(Debug, Clone, Default, Serialize)]
struct CreateBody {
    title: String,
    base: String,
    head: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    head_repo: Option<String>,
}

async fn create(args: &CreateArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;

    if args.web {
        let url = create_url(ctx, &repo, args.head.as_deref(), args.base.as_deref());
        crate::cmd::util::open_browser(&ctx.cfg, &url)?;
        ctx.print_url(&url);
        return Ok(());
    }

    let title = match clean(args.title.as_deref()) {
        Some(t) => t,
        None if crate::cmd::util::stdin_text()?.is_some() => {
            return Err(Error::Usage {
                message: "a title is required; pass --title".into(),
            });
        }
        None => {
            return Err(Error::Usage {
                message: "a title is required; pass --title, or use --web".into(),
            });
        }
    };

    let head = match clean(args.head.as_deref()) {
        Some(h) => h,
        None => current_branch(ctx)?,
    };
    // The repository endpoint exposes no default branch, so `--base` is the
    // only safe source; guessing `main` would silently target the wrong ref.
    let base = clean(args.base.as_deref()).ok_or_else(|| Error::Usage {
        message: "a target branch is required; pass --base".into(),
    })?;
    let body_text = crate::cmd::util::resolve_body(
        args.body.clone(),
        args.body_file.clone(),
        &ctx.cfg,
        "",
        true,
    )?;

    let payload = CreateBody {
        title: title.clone(),
        base,
        head,
        body: body_text,
        head_repo: clean(args.head_repo.as_deref()),
    };

    let path = ctx.repo_path(&repo, "pulls");
    let created: PullRequest = ctx.client.post(&path, &payload).await?;
    let number = created.number.clone();
    let url = pr_url(ctx, &repo, &number);

    let mut changed = Vec::new();
    if !args.labels.add_label.is_empty() {
        add_labels(ctx, &repo, &number, &args.labels.add_label).await?;
        changed.push(format!(
            "added labels: {}",
            args.labels.add_label.join(", ")
        ));
    }
    if args.draft {
        set_draft(ctx, &repo, &number, true).await?;
        changed.push("marked as draft".to_string());
    }

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    crate::cmd::util::emit(&ctx.out, &created, &fields, template, || {
        ctx.out.line(format!("created merge request #{number}"));
        for line in &changed {
            ctx.out.line(format!("  {line}"));
        }
        ctx.out.line(url.clone());
    })
}

/// Web URL for the "new merge request" page, hinting at the branches.
fn create_url(
    ctx: &Context,
    repo: &crate::repo::RepoRef,
    head: Option<&str>,
    base: Option<&str>,
) -> String {
    let mut url = ctx.repo_url(repo, "-/pulls/new");
    let mut parts: Vec<(&str, &str)> = Vec::new();
    if let Some(h) = head.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(("head", h));
    }
    if let Some(b) = base.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(("base", b));
    }
    if !parts.is_empty() {
        let query = parts
            .iter()
            .map(|(k, v)| format!("{k}={}", urlencoding(v)))
            .collect::<Vec<_>>()
            .join("&");
        url.push_str(&format!("?{query}"));
    }
    url
}

/// Percent-encode the characters that matter in a branch name.
fn urlencoding(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Resolve the active branch from `.git/HEAD` in pure Rust, falling back to `git`.
fn current_branch(ctx: &Context) -> Result<String> {
    if let Some(branch) = crate::repo::current_branch(&ctx.cwd) {
        return Ok(branch);
    }
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(&ctx.cwd)
        .output();
    match output {
        Ok(out) if out.status.success() => {
            let branch = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if branch.is_empty() || branch == "HEAD" {
                return Err(Error::Usage {
                    message: "could not determine the source branch: pass --head".into(),
                });
            }
            Ok(branch)
        }
        _ => Err(Error::Usage {
            message: "could not determine the source branch: pass --head".into(),
        }),
    }
}

// ---------------------------------------------------------------------------
// edit / close / reopen / ready
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct EditArgs {
    /// New title
    #[arg(short = 'T', long, value_name = "TITLE")]
    pub title: Option<String>,

    /// New body
    #[arg(short, long, value_name = "BODY")]
    pub body: Option<String>,

    /// Read the new body from a file ("-" for stdin)
    #[arg(long, value_name = "FILE")]
    pub body_file: Option<String>,

    /// Change the target branch
    #[arg(short = 'B', long, value_name = "BRANCH")]
    pub base: Option<String>,

    /// Mark the merge request as a draft
    #[arg(long, conflicts_with = "ready")]
    pub draft: bool,

    /// Mark a draft merge request as ready for review
    #[arg(long, conflicts_with = "draft")]
    pub ready: bool,

    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub labels: LabelEdit,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct CloseArgs {
    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct ReopenArgs {
    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct ReadyArgs {
    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

/// Body sent to `PATCH /{repo}/-/pulls/{number}`.
///
/// Every field is optional: the endpoint is a partial update, so we only send
/// what the user actually asked to change.
#[derive(Debug, Clone, Default, Serialize)]
struct PatchBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<String>,
    /// Draft flag. CNB calls this `is_wip` on both read and write.
    #[serde(skip_serializing_if = "Option::is_none", rename = "is_wip")]
    is_wip: Option<bool>,
}

async fn edit(args: &EditArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}"));

    let body_text = crate::cmd::util::resolve_body(
        args.body.clone(),
        args.body_file.clone(),
        &ctx.cfg,
        "",
        false,
    )?;

    let draft = if args.draft {
        Some(true)
    } else if args.ready {
        Some(false)
    } else {
        None
    };

    let payload = PatchBody {
        title: clean(args.title.as_deref()),
        body: body_text,
        state: None,
        is_wip: draft,
    };

    let mut changed = Vec::new();
    if payload.title.is_some() {
        changed.push("title".to_string());
    }
    if payload.body.is_some() {
        changed.push("body".to_string());
    }
    if let Some(d) = draft {
        changed.push(if d { "draft" } else { "ready for review" }.to_string());
    }
    if let Some(base) = clean(args.base.as_deref()) {
        // The documented patch form has no base field; surface that clearly
        // rather than silently dropping the user's request.
        return Err(Error::Usage {
            message: format!(
                "changing the target branch to {base} is not supported by the API; \
                 change it on the web at {}",
                pr_url(ctx, &repo, &number)
            ),
        });
    }

    let updated: PullRequest = if changed.is_empty()
        && args.labels.add_label.is_empty()
        && args.labels.remove_label.is_empty()
    {
        ctx.client.get(&path, &[]).await?
    } else {
        ctx.client.patch(&path, &payload).await?
    };

    if !args.labels.add_label.is_empty() {
        add_labels(ctx, &repo, &number, &args.labels.add_label).await?;
        changed.push(format!(
            "added labels: {}",
            args.labels.add_label.join(", ")
        ));
    }
    if !args.labels.remove_label.is_empty() {
        for name in &args.labels.remove_label {
            remove_label(ctx, &repo, &number, name).await?;
        }
        changed.push(format!(
            "removed labels: {}",
            args.labels.remove_label.join(", ")
        ));
    }

    if changed.is_empty() {
        ctx.out.note("nothing to change; pass a field to edit");
    }

    let url = pr_url(ctx, &repo, &number);
    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let summary = changed.clone();
    crate::cmd::util::emit(&ctx.out, &updated, &fields, template, || {
        if !summary.is_empty() {
            ctx.out.line(format!(
                "updated merge request #{number}: {}",
                summary.join("; ")
            ));
        }
        ctx.out.line(url.clone());
    })
}

/// Close or reopen.
async fn set_state(
    args: &crate::cli::OutputArgs,
    target: &PrTarget,
    ctx: &Context,
    state: &str,
) -> Result<()> {
    let repo = ctx.repo(target.repo.as_deref()).await?;
    let number = target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}"));
    let payload = PatchBody {
        state: Some(state.to_string()),
        ..PatchBody::default()
    };
    let updated: PullRequest = ctx.client.patch(&path, &payload).await?;
    let url = pr_url(ctx, &repo, &number);
    let verb = if state == "open" {
        "reopened"
    } else {
        "closed"
    };
    let fields = args.fields();
    let template = args.template.as_deref();
    // Report the state the server settled on, which may differ from the
    // requested one when the PR was already in that state.
    let settled = updated.state.clone().unwrap_or_else(|| state.to_string());
    let value = serde_json::json!({
        "number": number,
        "state": settled,
        "url": url,
    });
    crate::cmd::util::emit(&ctx.out, &value, &fields, template, || {
        ctx.out.line(format!("{verb} merge request #{number}"));
        ctx.out.line(url.clone());
    })
}

/// `cnb pr ready`: clear the draft flag.
async fn ready(args: &ReadyArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    set_draft(ctx, &repo, &number, false).await?;
    let url = pr_url(ctx, &repo, &number);
    let fields = args.out.fields();
    let value = serde_json::json!({ "number": number, "draft": false, "url": url });
    crate::cmd::util::emit(&ctx.out, &value, &fields, None, || {
        ctx.out
            .line(format!("merge request #{number} is ready for review"));
        ctx.out.line(url.clone());
    })
}

/// Flip the draft flag through the patch endpoint.
async fn set_draft(
    ctx: &Context,
    repo: &crate::repo::RepoRef,
    number: &str,
    draft: bool,
) -> Result<()> {
    let path = ctx.repo_path(repo, &format!("pulls/{number}"));
    let payload = PatchBody {
        is_wip: Some(draft),
        ..PatchBody::default()
    };
    ctx.client
        .patch::<_, serde_json::Value>(&path, &payload)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// merge
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct MergeArgs {
    /// Use a merge commit (default)
    #[arg(long)]
    pub merge: bool,

    /// Squash the commits into one
    #[arg(long, conflicts_with_all = ["merge", "rebase"])]
    pub squash: bool,

    /// Rebase the commits onto the target branch
    #[arg(long, conflicts_with_all = ["merge", "squash"])]
    pub rebase: bool,

    /// Title of the merge commit
    #[arg(long, value_name = "TITLE")]
    pub subject: Option<String>,

    /// Body of the merge commit
    #[arg(long, value_name = "BODY")]
    pub body: Option<String>,

    /// Force-merge despite failed checks (repository owners only)
    #[arg(long)]
    pub force: bool,

    /// Skip the confirmation prompt
    #[arg(long)]
    pub yes: bool,

    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

/// Body sent to `PUT /{repo}/-/pulls/{number}/merge`.
#[derive(Debug, Clone, Serialize)]
struct MergeBody {
    merge_style: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    commit_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    commit_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    force: Option<bool>,
}

/// Resolve the merge style from the mutually exclusive flags.
///
/// No flag means `merge`, matching the API's own default, so
/// `cnb pr merge 42` does what the user expects.
fn merge_style(args: &MergeArgs) -> &'static str {
    if args.squash {
        "squash"
    } else if args.rebase {
        "rebase"
    } else {
        "merge"
    }
}

/// Did the platform actually merge it?
///
/// CNB answers 200 with a `{merged,message,sha}` envelope, and older
/// responses omit `merged` entirely — a non-empty `sha` is then the only
/// evidence that the merge happened.
fn merge_succeeded(result: &MergeResult) -> bool {
    match result.merged {
        Some(merged) => merged,
        None => result
            .sha
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false),
    }
}

async fn merge(args: &MergeArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let style = merge_style(args);

    if !args.yes {
        match crate::cmd::util::confirm(
            &format!("Merge merge request #{number} with style '{style}'?"),
            false,
        )? {
            Some(true) => {}
            _ => return Err(Error::Canceled),
        }
    }
    let payload = MergeBody {
        merge_style: style.to_string(),
        commit_title: clean(args.subject.as_deref()),
        commit_message: clean(args.body.as_deref()),
        force: if args.force { Some(true) } else { None },
    };

    let path = ctx.repo_path(&repo, &format!("pulls/{number}/merge"));
    let result: MergeResult = ctx.client.put(&path, &payload).await?;

    let merged = merge_succeeded(&result);
    let url = pr_url(ctx, &repo, &number);
    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let style = style.to_string();
    let sha = result.sha.clone();
    let message = result.message.clone();
    crate::cmd::util::emit(&ctx.out, &result, &fields, template, || {
        if merged {
            ctx.out
                .line(format!("merged merge request #{number} with '{style}'"));
        } else {
            ctx.out.line(format!(
                "merge request #{number} was not merged: {}",
                message
                    .clone()
                    .unwrap_or_else(|| "the platform rejected the merge".into())
            ));
        }
        if let Some(sha) = &sha {
            ctx.out.line(format!("merge commit: {sha}"));
        }
        ctx.out.line(url.clone());
    })?;

    if !merged {
        return Err(Error::Api {
            status: 0,
            code: None,
            message: message
                .unwrap_or_else(|| format!("merge request #{number} could not be merged")),
            url: Some(url),
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// comments
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct CommentsArgs {
    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct CommentArgs {
    /// Comment body; reads stdin when omitted
    #[arg(short, long, value_name = "BODY")]
    pub body: Option<String>,

    /// Read the comment body from a file ("-" for stdin)
    #[arg(long, value_name = "FILE")]
    pub body_file: Option<String>,

    /// Open a web browser to comment instead
    #[arg(long)]
    pub web: bool,

    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

async fn comments(args: &CommentsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}/comments"));
    let items: Vec<Comment> = if args.out.should_paginate() {
        ctx.client.paginate(&path, &[], args.out.limit).await?
    } else {
        ctx.client.get(&path, &[]).await?
    };

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    crate::cmd::util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out
                .note(format!("no comments on merge request #{number}"));
            return;
        }
        for (index, comment) in items.iter().enumerate() {
            if index > 0 {
                ctx.out.blank();
            }
            ctx.out.line(format!(
                "{} · {}",
                login_of(comment.author.as_ref()).bold(),
                crate::time::format_relative(comment.created_at.as_deref())
            ));
            let body = comment.body.as_deref().unwrap_or("");
            for line in body.lines() {
                ctx.out.line(line);
            }
        }
    })
}

async fn comment(args: &CommentArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let url = pr_url(ctx, &repo, &number);

    if args.web {
        crate::cmd::util::open_browser(&ctx.cfg, &url)?;
        ctx.print_url(&url);
        return Ok(());
    }

    let body = match crate::cmd::util::resolve_body(
        args.body.clone(),
        args.body_file.clone(),
        &ctx.cfg,
        "",
        true,
    )? {
        Some(b) => b,
        None => crate::cmd::util::stdin_text()?.unwrap_or_default(),
    };
    if body.trim().is_empty() {
        return Err(Error::Usage {
            message: "a comment body is required; pass --body, --body-file, or pipe text".into(),
        });
    }

    let path = ctx.repo_path(&repo, &format!("pulls/{number}/comments"));
    let created: Comment = ctx
        .client
        .post(&path, &serde_json::json!({ "body": body }))
        .await?;
    let id = created.id_string();

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    crate::cmd::util::emit(&ctx.out, &created, &fields, template, || {
        ctx.out
            .line(format!("commented on merge request #{number}"));
        if !id.is_empty() {
            ctx.out.line(format!("comment id: {id}"));
        }
        ctx.out.line(url.clone());
    })
}

// ---------------------------------------------------------------------------
// review / reviews
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct ReviewArgs {
    /// Approve the merge request
    #[arg(long)]
    pub approve: bool,

    /// Request changes
    #[arg(long, conflicts_with_all = ["approve", "comment"])]
    pub request_changes: bool,

    /// Submit a review comment without a verdict
    #[arg(long, conflicts_with_all = ["approve", "request_changes"])]
    pub comment: bool,

    /// Review body; reads stdin when omitted
    #[arg(short, long, value_name = "BODY")]
    pub body: Option<String>,

    /// Read the review body from a file ("-" for stdin)
    #[arg(long, value_name = "FILE")]
    pub body_file: Option<String>,

    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct ReviewsArgs {
    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

/// Map the mutually exclusive review flags onto the API's `event` values.
fn review_event(args: &ReviewArgs) -> &'static str {
    if args.approve {
        "approve"
    } else if args.request_changes {
        "request_changes"
    } else {
        "comment"
    }
}

async fn review(args: &ReviewArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let event = review_event(args);

    let body = crate::cmd::util::resolve_body(
        args.body.clone(),
        args.body_file.clone(),
        &ctx.cfg,
        "",
        false,
    )?;

    let payload = serde_json::json!({
        "event": event,
        "body": body.unwrap_or_default(),
    });

    let path = ctx.repo_path(&repo, &format!("pulls/{number}/reviews"));
    let created: Review = ctx.client.post(&path, &payload).await?;
    let url = pr_url(ctx, &repo, &number);

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let event = event.to_string();
    crate::cmd::util::emit(&ctx.out, &created, &fields, template, || {
        ctx.out.line(format!(
            "submitted review '{event}' on merge request #{number}"
        ));
        ctx.out.line(url.clone());
    })
}

async fn reviews(args: &ReviewsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}/reviews"));
    let items: Vec<Review> = if args.out.should_paginate() {
        ctx.client.paginate(&path, &[], args.out.limit).await?
    } else {
        ctx.client.get(&path, &[]).await?
    };

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let color = ctx.out.color();
    crate::cmd::util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out
                .note(format!("no reviews on merge request #{number}"));
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["REVIEWER", "STATE", "COMMENT", "SUBMITTED"]);
            for r in &items {
                table.add_row(vec![
                    crate::output::text_cell(login_of(r.author.as_ref())),
                    crate::output::state_cell(r.state.as_deref().unwrap_or("-"), color),
                    crate::output::text_cell(first_line(r.body.as_deref())),
                    crate::output::text_cell(crate::time::format_relative(r.created_at.as_deref())),
                ]);
            }
        });
    })
}

// ---------------------------------------------------------------------------
// checks
// ---------------------------------------------------------------------------

/// `GET /{repo}/-/pulls/{number}/commit-statuses` reuses the shared
/// [`crate::api::model::Statuses`] shape; the alias keeps call sites readable.
type CommitStatuses = crate::api::model::Statuses;

#[derive(Debug, Args)]
pub struct ChecksArgs {
    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

async fn checks(args: &ChecksArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}/commit-statuses"));
    let data: CommitStatuses = ctx.client.get(&path, &[]).await?;

    let items = data.statuses.clone();
    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let color = ctx.out.color();
    let sha = data.sha.clone();
    let overall = data.state.clone();
    crate::cmd::util::emit(&ctx.out, &data, &fields, template, || {
        if let Some(sha) = &sha {
            ctx.out.note(format!(
                "status for {} · overall: {}",
                sha,
                overall.as_deref().unwrap_or("unknown")
            ));
        }
        if items.is_empty() {
            ctx.out
                .note(format!("no status checks on merge request #{number}"));
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["CHECK", "STATE", "DESCRIPTION", "UPDATED"]);
            for s in &items {
                table.add_row(vec![
                    crate::output::text_cell(s.context.as_deref().unwrap_or("-")),
                    crate::output::state_cell(s.state.as_deref().unwrap_or("-"), color),
                    crate::output::text_cell(s.description.as_deref().unwrap_or("-")),
                    crate::output::text_cell(crate::time::format_relative(s.updated_at.as_deref())),
                ]);
            }
        });
    })
}

// ---------------------------------------------------------------------------
// diff / files / commits
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct DiffArgs {
    /// Disable the pager
    #[arg(long)]
    pub no_pager: bool,

    #[command(flatten)]
    pub target: PrTarget,
}

#[derive(Debug, Args)]
pub struct FilesArgs {
    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct CommitsArgs {
    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

async fn diff(args: &DiffArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;

    let path = ctx.repo_path(&repo, &format!("pulls/{number}"));
    let pr: PullRequest = ctx.client.get(&path, &[]).await?;
    let base = pr.base_ref();
    let head = pr.head_ref();
    if base == "?" || head == "?" {
        return Err(Error::Usage {
            message: format!(
                "merge request #{number} has no comparable refs; try `cnb pr files {number}`"
            ),
        });
    }

    let compare_path = ctx.repo_path(&repo, &format!("git/compare/{base}...{head}"));
    let files: Vec<PullFile> = ctx
        .client
        .get::<crate::api::model::Compare>(&compare_path, &[])
        .await?
        .files;

    if files.is_empty() {
        ctx.out
            .note(format!("merge request #{number} has no file changes"));
        return Ok(());
    }

    let mut text = String::new();
    for (index, file) in files.iter().enumerate() {
        if index > 0 {
            text.push('\n');
        }
        text.push_str(&format!("--- {}\n+++ {}\n", file.filename, file.filename));
        if let Some(patch) = file.patch.as_deref() {
            text.push_str(patch);
            if !patch.ends_with('\n') {
                text.push('\n');
            }
        }
    }
    if args.no_pager {
        println!("{text}");
    } else {
        crate::cmd::util::page_text(&ctx.out, &text)?;
    }
    Ok(())
}

async fn files(args: &FilesArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}/files"));
    let items: Vec<PullFile> = if args.out.should_paginate() {
        ctx.client.paginate(&path, &[], args.out.limit).await?
    } else {
        ctx.client.get(&path, &[]).await?
    };

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let color = ctx.out.color();
    crate::cmd::util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out
                .note(format!("merge request #{number} has no file changes"));
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["FILE", "STATUS", "+", "-", "CHANGES"]);
            for f in &items {
                table.add_row(vec![
                    crate::output::text_cell(f.filename.as_str()),
                    crate::output::state_cell(f.status.as_deref().unwrap_or("-"), color),
                    crate::output::num_cell(f.additions.unwrap_or(0)),
                    crate::output::num_cell(f.deletions.unwrap_or(0)),
                    crate::output::num_cell(f.changes.unwrap_or(0)),
                ]);
            }
        });
    })
}

async fn commits(args: &CommitsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}/commits"));
    let items: Vec<Commit> = if args.out.should_paginate() {
        ctx.client.paginate(&path, &[], args.out.limit).await?
    } else {
        ctx.client.get(&path, &[]).await?
    };

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    crate::cmd::util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out
                .note(format!("merge request #{number} has no commits"));
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["SHA", "AUTHOR", "MESSAGE"]);
            for c in &items {
                table.add_row(vec![
                    crate::output::text_cell(c.short_sha()),
                    crate::output::text_cell(c.author_name()),
                    crate::output::text_cell(c.message_head()),
                ]);
            }
        });
    })
}

// ---------------------------------------------------------------------------
// labels
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct LabelsArgs {
    /// Labels to add (repeatable)
    #[arg(long, value_name = "NAME")]
    pub add: Vec<String>,

    /// Labels to remove (repeatable)
    #[arg(long, value_name = "NAME")]
    pub remove: Vec<String>,

    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

async fn labels(args: &LabelsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}/labels"));

    let mut changed = Vec::new();
    if !args.add.is_empty() {
        add_labels(ctx, &repo, &number, &args.add).await?;
        changed.push(format!("added: {}", args.add.join(", ")));
    }
    if !args.remove.is_empty() {
        for name in &args.remove {
            remove_label(ctx, &repo, &number, name).await?;
        }
        changed.push(format!("removed: {}", args.remove.join(", ")));
    }

    let items: Vec<Label> = ctx.client.get(&path, &[]).await?;
    let names: Vec<String> = items.iter().map(|l| l.name.clone()).collect();
    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let changed = changed.clone();
    crate::cmd::util::emit(&ctx.out, &items, &fields, template, || {
        for line in &changed {
            ctx.out.line(line);
        }
        if names.is_empty() {
            ctx.out
                .note(format!("merge request #{number} has no labels"));
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["NAME", "COLOR", "DESCRIPTION"]);
            for l in &items {
                table.add_row(vec![
                    crate::output::text_cell(l.name.as_str()),
                    crate::output::text_cell(l.color.as_deref().unwrap_or("-")),
                    crate::output::text_cell(l.description.as_deref().unwrap_or("-")),
                ]);
            }
        });
    })
}

/// `POST /{repo}/-/pulls/{number}/labels`.
async fn add_labels(
    ctx: &Context,
    repo: &crate::repo::RepoRef,
    number: &str,
    names: &[String],
) -> Result<()> {
    let path = ctx.repo_path(repo, &format!("pulls/{number}/labels"));
    let payload = serde_json::json!({ "labels": names });
    ctx.client
        .post::<_, serde_json::Value>(&path, &payload)
        .await?;
    Ok(())
}

/// `DELETE /{repo}/-/pulls/{number}/labels/{name}`.
async fn remove_label(
    ctx: &Context,
    repo: &crate::repo::RepoRef,
    number: &str,
    name: &str,
) -> Result<()> {
    let path = ctx.repo_path(repo, &format!("pulls/{number}/labels/{name}"));
    ctx.client.delete::<serde_json::Value>(&path).await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// assignees
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct AssigneesArgs {
    /// Usernames to assign (repeatable)
    #[arg(long, value_name = "USER")]
    pub add: Vec<String>,

    /// Usernames to unassign (repeatable)
    #[arg(long, value_name = "USER")]
    pub remove: Vec<String>,

    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

async fn assignees(args: &AssigneesArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}/assignees"));

    let mut changed = Vec::new();
    if !args.add.is_empty() {
        ctx.client
            .post::<_, serde_json::Value>(&path, &serde_json::json!({ "assignees": args.add }))
            .await?;
        changed.push(format!("assigned: {}", args.add.join(", ")));
    }
    if !args.remove.is_empty() {
        ctx.client
            .delete_with_body::<_, serde_json::Value>(
                &path,
                &serde_json::json!({ "assignees": args.remove }),
            )
            .await?;
        changed.push(format!("unassigned: {}", args.remove.join(", ")));
    }

    let items: Vec<crate::api::model::User> = ctx.client.get(&path, &[]).await?;
    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let changed = changed.clone();
    crate::cmd::util::emit(&ctx.out, &items, &fields, template, || {
        for line in &changed {
            ctx.out.line(line.clone());
        }
        if items.is_empty() {
            ctx.out
                .note(format!("merge request #{number} has no assignees"));
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["USERNAME", "NICKNAME"]);
            for u in &items {
                table.add_row(vec![
                    crate::output::text_cell(u.username.as_deref().unwrap_or("-")),
                    crate::output::text_cell(u.nickname.as_deref().unwrap_or("-")),
                ]);
            }
        });
    })
}

// ---------------------------------------------------------------------------
// reviewers
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct ReviewersArgs {
    /// Usernames to request review from (repeatable)
    #[arg(long, value_name = "USER")]
    pub add: Vec<String>,

    /// Usernames to remove from reviewers (repeatable)
    #[arg(long, value_name = "USER")]
    pub remove: Vec<String>,

    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

async fn reviewers(args: &ReviewersArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}/reviewers"));

    let mut changed = Vec::new();
    if !args.add.is_empty() {
        ctx.client
            .post::<_, serde_json::Value>(&path, &serde_json::json!({ "reviewers": args.add }))
            .await?;
        changed.push(format!("requested review from: {}", args.add.join(", ")));
    }
    if !args.remove.is_empty() {
        ctx.client
            .delete_with_body::<_, serde_json::Value>(
                &path,
                &serde_json::json!({ "reviewers": args.remove }),
            )
            .await?;
        changed.push(format!("removed reviewers: {}", args.remove.join(", ")));
    }

    if changed.is_empty() {
        ctx.out
            .note("nothing to change; pass --add and/or --remove");
    }

    // CNB exposes no GET on the reviewers collection, so fall back to the PR.
    let pr_path = ctx.repo_path(&repo, &format!("pulls/{number}"));
    let pr: PullRequest = ctx.client.get(&pr_path, &[]).await?;
    let items = pr.reviewers.clone();
    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let changed = changed.clone();
    crate::cmd::util::emit(&ctx.out, &items, &fields, template, || {
        for line in &changed {
            ctx.out.line(line.clone());
        }
        if items.is_empty() {
            ctx.out
                .note(format!("merge request #{number} has no reviewers"));
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["USERNAME", "NICKNAME"]);
            for u in &items {
                table.add_row(vec![
                    crate::output::text_cell(u.username.as_deref().unwrap_or("-")),
                    crate::output::text_cell(u.nickname.as_deref().unwrap_or("-")),
                ]);
            }
        });
    })
}

// ---------------------------------------------------------------------------
// checkout
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct CheckoutArgs {
    /// Local branch name; defaults to the merge request's source branch
    #[arg(short, long, value_name = "NAME")]
    pub branch: Option<String>,

    /// Overwrite an existing local branch of the same name
    #[arg(long)]
    pub force: bool,

    /// Git remote to fetch from; defaults to the CNB remote
    #[arg(long, value_name = "REMOTE")]
    pub remote: Option<String>,

    /// Check out the trial-merge commit instead of the source branch head
    #[arg(long)]
    pub merge_ref: bool,

    /// Print the git commands instead of running them
    #[arg(long)]
    pub dry_run: bool,

    #[command(flatten)]
    pub target: PrTarget,
}

/// Public entry point for top-level `cnb co` (`cnb pr checkout` shortcut).
pub async fn run_checkout(args: &CheckoutArgs, ctx: &Context) -> Result<()> {
    checkout(args, ctx).await
}

async fn checkout(args: &CheckoutArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;

    let root = crate::repo::find_repo_root(&ctx.cwd).ok_or_else(|| Error::Usage {
        message: "not inside a git repository; run `cnb pr checkout` from a checkout".into(),
    })?;

    let git = which_git()?;
    let remotes = crate::repo::git_remotes(&root)?;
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
            let path = ctx.repo_path(&repo, &format!("pulls/{number}"));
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

    let mut steps: Vec<Vec<String>> = Vec::new();
    steps.push(vec![
        "fetch".to_string(),
        remote.clone(),
        format!("{remote_ref}:{branch}"),
    ]);
    if args.force {
        steps.push(vec![
            "checkout".to_string(),
            "-B".to_string(),
            branch.clone(),
        ]);
    } else {
        steps.push(vec!["checkout".to_string(), branch.clone()]);
    }

    if args.dry_run {
        for step in &steps {
            let mut line = "git".to_string();
            for part in step {
                line.push(' ');
                line.push_str(&crate::cmd::util::shell_quote(part));
            }
            ctx.out.line(line);
        }
        return Ok(());
    }

    for step in &steps {
        let status = std::process::Command::new(&git)
            .args(step)
            .current_dir(&root)
            .status();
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
            Err(e) => {
                return Err(Error::Io {
                    message: format!("could not run git {}", step[0]),
                    source: e,
                });
            }
        }
    }

    ctx.out.line(format!(
        "switched to branch '{branch}' tracking merge request #{number}"
    ));
    Ok(())
}

/// Resolve a `git` binary, so a missing git produces a clear message.
fn which_git() -> Result<String> {
    for candidate in ["/usr/bin/git", "/usr/local/bin/git"] {
        if std::path::Path::new(candidate).exists() {
            return Ok(candidate.to_string());
        }
    }
    let status = std::process::Command::new("git")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    if status.map(|s| s.success()).unwrap_or(false) {
        return Ok("git".to_string());
    }
    Err(Error::Usage {
        message: "git is required for `cnb pr checkout` but was not found".into(),
    })
}

/// Pick the remote to fetch from: an explicit name, else the CNB remote.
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
                    .map(|(n, _)| n.clone())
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

/// True when `url` targets `host` (or its `api.` subdomain).
///
/// Mirrors the host check in [`crate::repo`], which is private to that module.
fn remote_matches_host(url: &str, host: &str) -> bool {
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

// ---------------------------------------------------------------------------
// shared helpers
// ---------------------------------------------------------------------------

/// Web URL for a merge request.
fn pr_url(ctx: &Context, repo: &crate::repo::RepoRef, number: &str) -> String {
    ctx.repo_url(repo, &format!("-/pulls/{number}"))
}

/// PR numbers are strings; fall back to a dash for half-built payloads.
fn display_number(pr: &PullRequest) -> String {
    if pr.number.is_empty() {
        "-".to_string()
    } else {
        pr.number.clone()
    }
}

fn login_of(user: Option<&crate::api::model::User>) -> String {
    user.map(|u| u.login().to_string())
        .unwrap_or_else(|| "-".to_string())
}

fn login_names(users: &[crate::api::model::User]) -> String {
    if users.is_empty() {
        return String::new();
    }
    users
        .iter()
        .map(|u| u.login())
        .collect::<Vec<_>>()
        .join(", ")
}

fn label_names(labels: &[Label]) -> String {
    if labels.is_empty() {
        return String::new();
    }
    labels
        .iter()
        .map(|l| l.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// First line of a possibly multi-line body, for table cells.
fn first_line(body: Option<&str>) -> String {
    body.map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.lines().next())
        .unwrap_or("-")
        .to_string()
}

/// Colour the state word the way `state_cell` colours table cells.
fn state_label(state: &str, color: bool) -> String {
    if color {
        match state {
            "open" => state.green().to_string(),
            "merged" => state.magenta().to_string(),
            "closed" => state.red().to_string(),
            "draft" => state.yellow().to_string(),
            other => other.to_string(),
        }
    } else {
        state.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list_args() -> ListArgs {
        ListArgs {
            state: None,
            author: None,
            assignee: None,
            label: None,
            labels_operator: None,
            reviewer: None,
            reviewers_operator: None,
            base: None,
            order: None,
            updated_begin: None,
            updated_end: None,
            repo: None,
            out: crate::cli::OutputArgs::default(),
        }
    }

    fn pair<'a>(query: &'a [(&'a str, String)], key: &str) -> Option<&'a str> {
        query
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn list_query_omits_unset_flags() {
        let args = list_args();
        let query = list_query(&args);
        assert!(query.is_empty(), "unset flags must not become query params");
    }

    #[test]
    fn list_query_maps_flags_to_api_names() {
        let mut args = list_args();
        args.state = Some("open".into());
        args.author = Some(vec!["alice".into()]);
        args.assignee = Some(vec!["bob".into(), "carol".into()]);
        args.label = Some(vec!["bug".into()]);
        args.labels_operator = Some("contains_all".into());
        args.reviewer = Some(vec!["dave".into()]);
        args.base = Some("main".into());
        args.order = Some("-updated_at".into());

        let query = list_query(&args);
        assert_eq!(pair(&query, "state"), Some("open"));
        assert_eq!(pair(&query, "authors"), Some("alice"));
        assert_eq!(pair(&query, "assignees"), Some("bob,carol"));
        assert_eq!(pair(&query, "labels"), Some("bug"));
        assert_eq!(pair(&query, "labels_operator"), Some("contains_all"));
        assert_eq!(pair(&query, "reviewers"), Some("dave"));
        assert_eq!(pair(&query, "base_ref"), Some("main"));
        assert_eq!(pair(&query, "order_by"), Some("-updated_at"));
    }

    #[test]
    fn state_filter_rejects_unknown_values() {
        for bad in ["bogus", "OPEN", "unmerged", "opn"] {
            let err = validate_state(Some(bad)).unwrap_err();
            assert!(
                matches!(err, Error::Usage { .. }),
                "{bad} should be a usage error, got {err}"
            );
        }
    }

    #[test]
    fn state_filter_accepts_every_documented_value() {
        for good in ["open", "closed", "merged", "all", " open ", ""] {
            assert!(validate_state(Some(good)).is_ok(), "{good} should be valid");
        }
        assert!(validate_state(None).is_ok());
    }

    #[test]
    fn merged_queries_closed_and_is_filtered_client_side() {
        // The API has no `merged` state, so it must map onto `closed`.
        assert_eq!(normalize_state(Some("merged")), Some("closed".to_string()));
        assert_eq!(normalize_state(Some("open")), Some("open".to_string()));
        assert_eq!(normalize_state(Some("closed")), Some("closed".to_string()));
        // Unset or blank means "no filter", not an empty query value.
        assert_eq!(normalize_state(Some("   ")), None);
        assert_eq!(normalize_state(None), None);
    }
    #[test]
    fn repeatable_and_comma_spellings_are_equivalent() {
        let mut repeated = list_args();
        repeated.label = Some(vec!["bug".into(), "ui".into()]);
        let mut comma = list_args();
        comma.label = Some(vec!["bug,ui".into()]);
        assert_eq!(
            pair(&list_query(&repeated), "labels"),
            pair(&list_query(&comma), "labels")
        );
        assert_eq!(pair(&list_query(&repeated), "labels"), Some("bug,ui"));
    }

    #[test]
    fn blank_flag_values_are_dropped() {
        let mut args = list_args();
        args.state = Some("   ".into());
        args.label = Some(vec![" , ".into()]);
        let query = list_query(&args);
        assert!(pair(&query, "state").is_none());
        assert!(pair(&query, "labels").is_none());
    }

    #[test]
    fn merged_state_is_filtered_client_side() {
        let mut args = list_args();
        args.state = Some("merged".into());
        // The server has no `merged` state, so we ask for closed PRs and
        // narrow the result locally.
        assert_eq!(pair(&list_query(&args), "state"), Some("closed"));

        let pulls = vec![
            PullRequest {
                number: "1".into(),
                is_merged: Some(true),
                ..PullRequest::default()
            },
            PullRequest {
                number: "2".into(),
                is_merged: Some(false),
                ..PullRequest::default()
            },
        ];
        let filtered = apply_client_filters(pulls, &args);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].number, "1");
    }

    #[test]
    fn merged_state_truncates_limit_after_filtering() {
        let mut args = list_args();
        args.state = Some("merged".into());
        args.out.limit = Some(5);

        let mut pulls = Vec::new();
        // 3 closed-but-unmerged PRs followed by 6 merged PRs.
        for i in 1..=3 {
            pulls.push(PullRequest {
                number: format!("u{i}"),
                is_merged: Some(false),
                ..PullRequest::default()
            });
        }
        for i in 1..=6 {
            pulls.push(PullRequest {
                number: format!("m{i}"),
                is_merged: Some(true),
                ..PullRequest::default()
            });
        }

        let got = filter_and_limit_pulls(pulls, &args);
        assert_eq!(got.len(), 5);
        assert_eq!(
            got.iter().map(|p| p.number.as_str()).collect::<Vec<_>>(),
            vec!["m1", "m2", "m3", "m4", "m5"]
        );
    }

    #[test]
    fn open_state_is_not_client_filtered() {
        let args = ListArgs {
            state: Some("open".into()),
            ..list_args()
        };
        let pulls = vec![PullRequest {
            number: "3".into(),
            is_merged: Some(true),
            ..PullRequest::default()
        }];
        assert_eq!(apply_client_filters(pulls, &args).len(), 1);
    }

    fn merge_args() -> MergeArgs {
        MergeArgs {
            merge: false,
            squash: false,
            rebase: false,
            subject: None,
            body: None,
            force: false,
            yes: true,
            target: PrTarget {
                number: None,
                repo: None,
            },
            out: crate::cli::OutputArgs::default(),
        }
    }

    #[test]
    fn merge_style_defaults_to_merge() {
        // No flag means `merge`, matching the API's own default, so
        // `cnb pr merge 42` does what the user expects.
        assert_eq!(merge_style(&merge_args()), "merge");
        assert_eq!(merge_style(&merge_args()), "merge");
    }

    #[test]
    fn merge_style_flags_select_a_style() {
        let squash = MergeArgs {
            squash: true,
            ..merge_args()
        };
        let rebase = MergeArgs {
            rebase: true,
            ..merge_args()
        };
        let explicit = MergeArgs {
            merge: true,
            ..merge_args()
        };
        assert_eq!(merge_style(&squash), "squash");
        assert_eq!(merge_style(&rebase), "rebase");
        assert_eq!(merge_style(&explicit), "merge");
    }

    fn review_args() -> ReviewArgs {
        ReviewArgs {
            approve: false,
            request_changes: false,
            comment: false,
            body: None,
            body_file: None,
            target: PrTarget {
                number: None,
                repo: None,
            },
            out: crate::cli::OutputArgs::default(),
        }
    }

    #[test]
    fn review_event_defaults_to_comment() {
        assert_eq!(review_event(&review_args()), "comment");
        assert_eq!(
            review_event(&ReviewArgs {
                comment: true,
                ..review_args()
            }),
            "comment"
        );
    }

    #[test]
    fn review_event_maps_verdict_flags() {
        assert_eq!(
            review_event(&ReviewArgs {
                approve: true,
                ..review_args()
            }),
            "approve"
        );
        assert_eq!(
            review_event(&ReviewArgs {
                request_changes: true,
                ..review_args()
            }),
            "request_changes"
        );
    }

    #[test]
    fn patch_body_sends_only_changed_fields() {
        let payload = PatchBody {
            title: Some("new title".into()),
            ..PatchBody::default()
        };
        let value = serde_json::to_value(&payload).unwrap();
        assert_eq!(value, serde_json::json!({ "title": "new title" }));

        let draft = PatchBody {
            is_wip: Some(true),
            ..PatchBody::default()
        };
        let value = serde_json::to_value(&draft).unwrap();
        // CNB spells the draft flag `is_wip`.
        assert_eq!(value, serde_json::json!({ "is_wip": true }));
    }

    #[test]
    fn create_body_serializes_api_field_names() {
        let payload = CreateBody {
            title: "t".into(),
            base: "main".into(),
            head: "feat".into(),
            body: None,
            head_repo: Some("fork/repo".into()),
        };
        let value = serde_json::to_value(&payload).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "title": "t",
                "base": "main",
                "head": "feat",
                "head_repo": "fork/repo"
            })
        );
    }

    #[test]
    fn merge_body_omits_unset_optional_fields() {
        let payload = MergeBody {
            merge_style: "squash".into(),
            commit_title: None,
            commit_message: None,
            force: None,
        };
        let value = serde_json::to_value(&payload).unwrap();
        assert_eq!(value, serde_json::json!({ "merge_style": "squash" }));
    }

    #[test]
    fn commit_statuses_decodes_nested_shape() {
        let raw = r#"{
            "sha": "abc123",
            "state": "success",
            "statuses": [
                {"context": "build", "state": "success", "description": "ok"},
                {"context": "lint", "state": "error"}
            ]
        }"#;
        let decoded: CommitStatuses = serde_json::from_str(raw).unwrap();
        assert_eq!(decoded.sha.as_deref(), Some("abc123"));
        assert_eq!(decoded.state.as_deref(), Some("success"));
        assert_eq!(decoded.statuses.len(), 2);
        // Absent fields must degrade, not fail the decode.
        assert_eq!(decoded.statuses[1].description.as_deref(), None);
    }

    #[test]
    fn commit_statuses_tolerates_missing_keys() {
        let decoded: CommitStatuses = serde_json::from_str("{}").unwrap();
        assert_eq!(decoded.sha, None);
        assert!(decoded.statuses.is_empty());
    }

    #[test]
    fn pr_refs_expand_the_number() {
        assert_eq!(PR_HEAD_REF.replace("{number}", "42"), "refs/pull/42/head");
        assert_eq!(PR_MERGE_REF.replace("{number}", "42"), "refs/pull/42/merge");
    }

    #[test]
    fn select_remote_prefers_the_cnb_remote() {
        let remotes = vec![
            (
                "upstream".to_string(),
                "https://github.com/foo/bar".to_string(),
            ),
            ("origin".to_string(), "https://cnb.cool/foo/bar".to_string()),
        ];
        assert_eq!(select_remote(&remotes, None, "cnb.cool").unwrap(), "origin");

        // An explicit remote wins even when it is not the CNB one.
        assert_eq!(
            select_remote(&remotes, Some("upstream"), "cnb.cool").unwrap(),
            "upstream"
        );
        assert!(select_remote(&remotes, Some("nope"), "cnb.cool").is_err());
    }

    #[test]
    fn select_remote_falls_back_to_origin_and_errors_when_absent() {
        let remotes = vec![(
            "gitlab".to_string(),
            "https://gitlab.com/foo/bar".to_string(),
        )];
        // No CNB remote and no `origin`: refuse rather than guess.
        assert!(select_remote(&remotes, None, "cnb.cool").is_err());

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

    #[test]
    fn urlencoding_escapes_branch_names() {
        assert_eq!(urlencoding("feat/x"), "feat%2Fx");
        assert_eq!(urlencoding("a-b_c.d~e"), "a-b_c.d~e");
    }

    #[test]
    fn create_url_hints_the_branches() {
        let repo = crate::repo::RepoRef::new("acme", "widget");
        let ctx = test_context();
        let url = create_url(&ctx, &repo, Some("feat/x"), Some("main"));
        assert_eq!(
            url,
            "https://cnb.cool/acme/widget/-/pulls/new?head=feat%2Fx&base=main"
        );
        let url = create_url(&ctx, &repo, None, None);
        assert_eq!(url, "https://cnb.cool/acme/widget/-/pulls/new");
    }

    #[test]
    fn pr_url_uses_the_dash_pulls_path() {
        let repo = crate::repo::RepoRef::new("acme", "widget");
        let ctx = test_context();
        assert_eq!(
            pr_url(&ctx, &repo, "7"),
            "https://cnb.cool/acme/widget/-/pulls/7"
        );
    }

    #[test]
    fn display_state_reflects_draft_and_merged() {
        let mut pr = PullRequest {
            state: Some("open".into()),
            ..PullRequest::default()
        };
        assert_eq!(pr.display_state(), "open");
        pr.is_wip = Some(true);
        assert_eq!(pr.display_state(), "draft");
        pr.is_wip = None;
        pr.is_merged = Some(true);
        assert_eq!(pr.display_state(), "merged");
        pr.is_merged = None;
        pr.state = Some("closed".into());
        assert_eq!(pr.display_state(), "closed");
    }

    #[test]
    fn table_cells_degrade_on_missing_fields() {
        let empty = PullRequest::default();
        assert_eq!(display_number(&empty), "-");
        assert_eq!(label_names(&empty.labels), "");
        assert_eq!(login_names(&empty.assignees), "");
        assert_eq!(login_of(empty.author.as_ref()), "-");
        assert_eq!(first_line(None), "-");
        assert_eq!(first_line(Some("first\nsecond")), "first");
    }

    #[test]
    fn clean_drops_blank_values() {
        assert_eq!(clean(None), None);
        assert_eq!(clean(Some("")), None);
        assert_eq!(clean(Some("   ")), None);
        assert_eq!(clean(Some(" x ")), Some("x".to_string()));
    }

    #[test]
    fn merge_succeeded_trusts_the_explicit_flag() {
        let ok = MergeResult {
            merged: Some(true),
            message: None,
            sha: None,
        };
        assert!(merge_succeeded(&ok));

        // An explicit false wins even when a sha is present.
        let no = MergeResult {
            merged: Some(false),
            message: Some("conflict".into()),
            sha: Some("abc".into()),
        };
        assert!(!merge_succeeded(&no));
    }

    #[test]
    fn merge_succeeded_falls_back_to_the_sha() {
        // Older responses omit `merged`; a sha is then the only evidence.
        let with_sha = MergeResult {
            merged: None,
            message: None,
            sha: Some("deadbeef".into()),
        };
        assert!(merge_succeeded(&with_sha));

        let blank = MergeResult {
            merged: None,
            message: None,
            sha: Some("   ".into()),
        };
        assert!(!merge_succeeded(&blank));

        let empty = MergeResult::default();
        assert!(!merge_succeeded(&empty));
    }
    #[test]
    fn state_label_colours_only_when_enabled() {
        assert_eq!(state_label("open", false), "open");
        assert!(state_label("open", true).contains("open"));
    }

    /// Build a context good enough for path/URL helpers; no network is used.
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
}
