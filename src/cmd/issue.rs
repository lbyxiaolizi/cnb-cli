//! Issue commands: `cnb issue <subcommand>`.
//!
//! Mirrors `gh issue` for muscle memory: `list`, `view`, `create`, `edit`,
//! `close`, `reopen`, `comment`, `comments`, `labels`, `assignees`, `status`.
//!
//! Issue numbers are read from a positional argument, falling back to the
//! `CNB_ISSUE_NUMBER` env var CNB pipelines inject, so `cnb issue view`
//! works inside a pipeline the way `gh` works inside GitHub Actions.

use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};

use crate::api::model::{Comment, Issue, Label, User};
use crate::context::Context;
use crate::error::{Error, Result};

/// Env var CNB pipelines set for the issue that triggered the build.
pub const ISSUE_NUMBER_ENV: &str = "CNB_ISSUE_NUMBER";

#[derive(Debug, Args)]
pub struct IssueArgs {
    #[command(subcommand)]
    pub command: IssueCommand,
}

#[derive(Debug, Subcommand)]
pub enum IssueCommand {
    /// List issues in a repository
    List(ListArgs),

    /// View an issue
    View(ViewArgs),

    /// Create a new issue
    Create(CreateArgs),

    /// Edit an issue
    Edit(EditArgs),

    /// Close an issue
    Close(CloseArgs),

    /// Reopen an issue
    Reopen(ReopenArgs),

    /// List comments on an issue
    Comments(CommentsArgs),

    /// Add a comment to an issue
    Comment(CommentArgs),

    /// Manage labels on an issue
    Labels(LabelsArgs),

    /// Manage assignees on an issue
    Assignees(AssigneesArgs),

    /// Show the activity timeline for an issue
    Status(StatusArgs),
}
pub async fn run(args: &IssueArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        IssueCommand::List(a) => list(a, ctx).await,
        IssueCommand::View(a) => view(a, ctx).await,
        IssueCommand::Create(a) => create(a, ctx).await,
        IssueCommand::Edit(a) => edit(a, ctx).await,
        IssueCommand::Close(a) => set_state(&a.state, ctx, false, &a.reason).await,
        IssueCommand::Reopen(a) => set_state(a, ctx, true, "").await,
        IssueCommand::Comments(a) => comments(a, ctx).await,
        IssueCommand::Comment(a) => comment(a, ctx).await,
        IssueCommand::Labels(a) => labels(a, ctx).await,
        IssueCommand::Assignees(a) => assignees(a, ctx).await,
        IssueCommand::Status(a) => status(a, ctx).await,
    }
}

// ---------------------------------------------------------------------------
// list
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Filter by state: open or closed
    #[arg(long, value_name = "STATE")]
    pub state: Option<String>,

    /// Filter by label names (comma separated)
    #[arg(long, value_name = "LABELS")]
    pub label: Option<Vec<String>>,

    /// Label match mode when filtering by several labels
    #[arg(long, value_name = "OP")]
    pub labels_operator: Option<String>,

    /// Filter by author usernames (comma separated); use "-" for unassigned
    #[arg(long, value_name = "USERS")]
    pub author: Option<Vec<String>>,

    /// Filter by assignee usernames (comma separated); use "-" for unassigned
    #[arg(long, value_name = "USERS")]
    pub assignee: Option<Vec<String>>,

    /// Full-text search over title and body
    #[arg(long, value_name = "KEYWORD")]
    pub search: Option<String>,

    /// Filter by priority, e.g. P0, -1P
    #[arg(long, value_name = "PRIORITY")]
    pub priority: Option<String>,

    /// Sort order, e.g. created_at, -updated_at, -last_acted_at
    #[arg(long, value_name = "FIELD")]
    pub order: Option<String>,

    /// Updated-time range start (YYYY-MM-DD)
    #[arg(long, value_name = "DATE")]
    pub updated_begin: Option<String>,

    /// Updated-time range end (YYYY-MM-DD)
    #[arg(long, value_name = "DATE")]
    pub updated_end: Option<String>,

    /// Closed-time range start (YYYY-MM-DD)
    #[arg(long, value_name = "DATE")]
    pub closed_begin: Option<String>,

    /// Closed-time range end (YYYY-MM-DD)
    #[arg(long, value_name = "DATE")]
    pub closed_end: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

async fn list(args: &ListArgs, ctx: &Context) -> Result<()> {
    if let Some(op) = args.labels_operator.as_deref() {
        if !matches!(op, "contains_any" | "contains_all") {
            return Err(Error::Usage {
                message: format!(
                    "invalid --labels-operator {op}: expected contains_any or contains_all"
                ),
            });
        }
    }
    if let Some(state) = args.state.as_deref() {
        if !matches!(state, "open" | "closed" | "all") {
            return Err(Error::Usage {
                message: format!("invalid --state {state}: expected open, closed, or all"),
            });
        }
    }
    if let Some(priority) = args.priority.as_deref() {
        if parse_priority(priority).is_none() {
            return Err(Error::Usage {
                message: format!(
                    "invalid --priority {priority}: expected -2P, -1P, P0, P1, P2, or P3"
                ),
            });
        }
    }
    if let Some(order) = args.order.as_deref() {
        if !is_order_by(order) {
            return Err(Error::Usage {
                message: format!(
                    "invalid --order {order}: expected created_at, -created_at, -updated_at, or -last_acted_at"
                ),
            });
        }
    }
    for (flag, value) in [
        ("--updated-begin", args.updated_begin.as_deref()),
        ("--updated-end", args.updated_end.as_deref()),
        ("--closed-begin", args.closed_begin.as_deref()),
        ("--closed-end", args.closed_end.as_deref()),
    ] {
        if let Some(value) = value {
            if !is_date(value) {
                return Err(Error::Usage {
                    message: format!("invalid {flag} {value}: expected YYYY-MM-DD"),
                });
            }
        }
    }

    let repo = ctx.repo(args.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "issues");

    let query = build_list_query(
        args.state.as_deref(),
        args.label.as_deref(),
        args.labels_operator.as_deref(),
        args.author.as_deref(),
        args.assignee.as_deref(),
        args.search.as_deref(),
        args.priority.as_deref(),
        args.order.as_deref(),
        args.updated_begin.as_deref(),
        args.updated_end.as_deref(),
        args.closed_begin.as_deref(),
        args.closed_end.as_deref(),
    );

    let issues: Vec<Issue> = if args.out.should_paginate() {
        ctx.client.paginate(&path, &query, args.out.limit).await?
    } else {
        ctx.client.get(&path, &query).await?
    };
    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let color = ctx.out.color();
    crate::cmd::util::emit(&ctx.out, &issues, &fields, template, || {
        ctx.out.table(|table| {
            table.set_header(vec![
                "#",
                "TITLE",
                "STATE",
                "PRIORITY",
                "LABELS",
                "ASSIGNEES",
                "COMMENTS",
                "UPDATED",
            ]);
            for issue in &issues {
                let priority = issue
                    .priority
                    .as_deref()
                    .map(str::trim)
                    .filter(|p| !p.is_empty());
                table.add_row(vec![
                    crate::output::num_cell(&issue.number),
                    crate::output::text_cell(issue.title.as_str()),
                    crate::output::state_cell(issue.state.as_deref().unwrap_or("-"), color),
                    crate::output::text_cell(priority.unwrap_or("-")),
                    crate::output::text_cell(label_names(&issue.labels)),
                    crate::output::text_cell(login_names(&issue.assignees)),
                    crate::output::num_cell(issue.comment_count.unwrap_or(0)),
                    crate::output::text_cell(crate::time::format_relative(
                        issue.updated_at.as_deref(),
                    )),
                ]);
            }
        });
    })
}

/// Assemble the `GET issues`/`GET pulls` query, skipping empty values.
///
/// `all` and `*` are local conveniences: the CNB API omits a state filter
/// entirely to mean "everything", so those become `""` and get dropped.
#[allow(clippy::too_many_arguments)]
fn build_list_query(
    state: Option<&str>,
    labels: Option<&[String]>,
    labels_operator: Option<&str>,
    authors: Option<&[String]>,
    assignees: Option<&[String]>,
    keyword: Option<&str>,
    priority: Option<&str>,
    order_by: Option<&str>,
    updated_begin: Option<&str>,
    updated_end: Option<&str>,
    closed_begin: Option<&str>,
    closed_end: Option<&str>,
) -> Vec<(&'static str, String)> {
    vec![
        ("state", normalize_state(state).unwrap_or_default()),
        ("labels", join_csv(labels)),
        (
            "labels_operator",
            labels_operator.unwrap_or_default().to_string(),
        ),
        ("authors", join_csv(authors)),
        ("assignees", join_csv(assignees)),
        ("keyword", keyword.unwrap_or_default().to_string()),
        (
            "priority",
            parse_priority(priority.unwrap_or(""))
                .map(|p| p.to_string())
                .unwrap_or_default(),
        ),
        ("order_by", order_by.unwrap_or_default().to_string()),
        (
            "updated_time_begin",
            updated_begin.unwrap_or_default().to_string(),
        ),
        (
            "updated_time_end",
            updated_end.unwrap_or_default().to_string(),
        ),
        (
            "close_time_begin",
            closed_begin.unwrap_or_default().to_string(),
        ),
        ("close_time_end", closed_end.unwrap_or_default().to_string()),
    ]
}

/// `all` and `*` are local aliases for "no state filter at all".
fn normalize_state(state: Option<&str>) -> Option<String> {
    match state.map(str::trim) {
        Some("open") => Some("open".to_string()),
        Some("closed") => Some("closed".to_string()),
        Some("all" | "*") | None => None,
        Some(other) => Some(other.to_string()),
    }
}

/// Accept the documented priorities in any case, or with a bare `p` prefix.
fn parse_priority(input: &str) -> Option<&'static str> {
    match input.trim().to_uppercase().as_str() {
        "-2P" => Some("-2P"),
        "-1P" => Some("-1P"),
        "P0" | "0" => Some("P0"),
        "P1" | "1" => Some("P1"),
        "P2" | "2" => Some("P2"),
        "P3" | "3" => Some("P3"),
        _ => None,
    }
}

/// Sort keys the CNB issue list endpoint documents.
fn is_order_by(value: &str) -> bool {
    matches!(
        value,
        "created_at" | "-created_at" | "-updated_at" | "-last_acted_at"
    )
}

/// Cheap `YYYY-MM-DD` shape check; the server is the real validator, this
/// just fails fast on the obvious typos.
fn is_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[..10]
            .iter()
            .enumerate()
            .all(|(i, b)| matches!(i, 4 | 7) || b.is_ascii_digit())
}

fn join_csv(values: Option<&[String]>) -> String {
    values.map(|v| v.join(",")).unwrap_or_default()
}

fn label_names(labels: &[Label]) -> String {
    if labels.is_empty() {
        return "-".to_string();
    }
    labels
        .iter()
        .map(|l| l.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn login_names(users: &[User]) -> String {
    if users.is_empty() {
        return "-".to_string();
    }
    users
        .iter()
        .map(|u| u.login())
        .collect::<Vec<_>>()
        .join(", ")
}

// ---------------------------------------------------------------------------
// view
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct ViewArgs {
    /// Issue number
    pub number: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Open the issue in a browser
    #[arg(short = 'w', long)]
    pub web: bool,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

async fn view(args: &ViewArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), ISSUE_NUMBER_ENV)?;

    if args.web {
        let url = issue_url(ctx, &repo, &number);
        if ctx.out.is_json() {
            ctx.out.json(&serde_json::json!({ "url": url }), &[])?;
        } else {
            crate::cmd::util::open_browser(&ctx.cfg, &url)?;
            ctx.print_url(&url);
        }
        return Ok(());
    }

    let path = ctx.repo_path(&repo, &format!("issues/{number}"));
    let detail: IssueDetail = ctx.client.get(&path, &[]).await?;

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let color = ctx.out.color();
    let url = issue_url(ctx, &repo, &number);
    crate::cmd::util::emit(&ctx.out, &detail, &fields, template, || {
        let out = &ctx.out;
        out.line(format!(
            "{} #{}",
            detail.title.as_str(),
            detail.number.as_str()
        ));
        out.line(state_label(detail.state.as_deref(), color));
        out.blank();

        let opened = detail
            .author
            .as_ref()
            .map(|a| a.login())
            .unwrap_or("unknown");
        out.line(format!(
            "opened by {opened} · {}",
            crate::time::format_relative(detail.created_at.as_deref())
        ));
        out.line(format!("issue url: {url}"));

        let assignees = login_names(&detail.assignees);
        if assignees != "-" {
            out.line(format!("assignees: {assignees}"));
        }
        let labels = label_names(&detail.labels);
        if labels != "-" {
            out.line(format!("labels: {labels}"));
        }
        if let Some(priority) = detail
            .priority
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            out.line(format!("priority: {priority}"));
        }
        if let Some(count) = detail.comment_count {
            out.line(format!("comments: {count}"));
        }
        if let Some(closed) = detail.closed_at.as_deref().filter(|c| !c.is_empty()) {
            let reason = detail
                .state_reason
                .as_deref()
                .filter(|r| !r.is_empty())
                .map(|r| format!(" ({r})"))
                .unwrap_or_default();
            out.line(format!(
                "closed · {}{reason}",
                crate::time::format_relative(Some(closed))
            ));
        }

        out.blank();
        match detail.body.as_deref().map(str::trim) {
            Some(body) if !body.is_empty() => {
                for line in body.lines() {
                    out.line(line);
                }
            }
            _ => out.note("(no description)"),
        }
    })
}

/// Full issue payload: the list entry plus `body` and friends.
///
/// Every field is `#[serde(default)]` so a partial response degrades to
/// empty strings rather than failing the whole command.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct IssueDetail {
    pub number: String,
    pub title: String,
    pub body: Option<String>,
    pub state: Option<String>,
    pub state_reason: Option<String>,
    pub author: Option<User>,
    pub labels: Vec<Label>,
    pub assignees: Vec<User>,
    pub priority: Option<String>,
    pub comment_count: Option<i64>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub closed_at: Option<String>,
    pub last_acted_at: Option<String>,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
}

/// Colour the state line the way `state_cell` colours table cells.
fn state_label(state: Option<&str>, color: bool) -> String {
    let state = state.unwrap_or("unknown");
    if color {
        use colored::Colorize;
        match crate::output::state_color(state) {
            comfy_table::Color::Green => state.green().to_string(),
            comfy_table::Color::Magenta => state.magenta().to_string(),
            comfy_table::Color::Yellow => state.yellow().to_string(),
            comfy_table::Color::Red => state.red().to_string(),
            comfy_table::Color::DarkGrey => state.dimmed().to_string(),
            _ => state.to_string(),
        }
    } else {
        state.to_string()
    }
}

fn issue_url(ctx: &Context, repo: &crate::repo::RepoRef, number: &str) -> String {
    ctx.repo_url(repo, &format!("-/issues/{number}"))
}

// ---------------------------------------------------------------------------
// create
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct CreateArgs {
    /// Issue title
    #[arg(long, value_name = "TITLE")]
    pub title: Option<String>,

    /// Issue body
    #[arg(short = 'b', long, value_name = "BODY")]
    pub body: Option<String>,

    /// Read the body from a file ("-" for stdin)
    #[arg(short = 'F', long, value_name = "FILE")]
    pub body_file: Option<String>,

    /// Assignees by username (repeatable)
    #[arg(short = 'a', long, value_name = "USER")]
    pub assignee: Vec<String>,

    /// Labels by name (repeatable)
    #[arg(short = 'l', long, value_name = "LABEL")]
    pub label: Vec<String>,

    /// Priority: -2P, -1P, P0, P1, P2, P3
    #[arg(short = 'p', long, value_name = "PRIORITY")]
    pub priority: Option<String>,

    /// Start date (YYYY-MM-DD)
    #[arg(long, value_name = "DATE")]
    pub start_date: Option<String>,

    /// End date (YYYY-MM-DD)
    #[arg(long, value_name = "DATE")]
    pub end_date: Option<String>,

    /// Make the issue visible only to repository members
    #[arg(long)]
    pub invisible: bool,

    /// Count the issue as work (sets work_mode)
    #[arg(long)]
    pub work_mode: bool,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Open the created issue in a browser
    #[arg(short = 'w', long)]
    pub web: bool,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

/// Body of `POST /{repo}/-/issues` (`api.PostIssueForm`).
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct PostIssueForm {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub assignees: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invisible: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_mode: Option<bool>,
}

async fn create(args: &CreateArgs, ctx: &Context) -> Result<()> {
    let title = match args.title.as_deref() {
        Some(t) if !t.trim().is_empty() => t.to_string(),
        Some(_) => {
            let piped = crate::cmd::util::stdin_text()?;
            match piped {
                Some(text) if !text.is_empty() => text.lines().next().unwrap_or("").to_string(),
                _ => {
                    return Err(Error::Usage {
                        message: "issue title required: pass --title or pipe one on stdin".into(),
                    });
                }
            }
        }
        None => {
            let piped = crate::cmd::util::stdin_text()?;
            match piped {
                Some(text) if !text.is_empty() => text.lines().next().unwrap_or("").to_string(),
                _ => {
                    return Err(Error::Usage {
                        message: "issue title required: pass --title or pipe one on stdin".into(),
                    });
                }
            }
        }
    };

    let priority = match args.priority.as_deref() {
        Some(p) => match parse_priority(p) {
            Some(p) => Some(p.to_string()),
            None => {
                return Err(Error::Usage {
                    message: format!(
                        "invalid --priority {p}: expected -2P, -1P, P0, P1, P2, or P3"
                    ),
                });
            }
        },
        None => None,
    };
    for (flag, value) in [
        ("--start-date", args.start_date.as_deref()),
        ("--end-date", args.end_date.as_deref()),
    ] {
        if let Some(value) = value {
            if !is_date(value) {
                return Err(Error::Usage {
                    message: format!("invalid {flag} {value}: expected YYYY-MM-DD"),
                });
            }
        }
    }

    let body = crate::cmd::util::resolve_body(
        args.body.clone(),
        args.body_file.clone(),
        &ctx.cfg,
        "",
        true,
    )?;

    let repo = ctx.repo(args.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "issues");
    let form = PostIssueForm {
        title: Some(title),
        body,
        assignees: args.assignee.clone(),
        labels: args.label.clone(),
        priority,
        start_date: args.start_date.clone(),
        end_date: args.end_date.clone(),
        invisible: if args.invisible { Some(true) } else { None },
        work_mode: if args.work_mode { Some(true) } else { None },
    };

    let created: IssueDetail = ctx.client.post(&path, &form).await?;

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let url = issue_url(ctx, &repo, &created.number);
    crate::cmd::util::emit(&ctx.out, &created, &fields, template, || {
        ctx.out.line(format!("created issue #{}", created.number));
        ctx.out.line(url.clone());
    })?;

    if args.web && !ctx.out.is_json() {
        crate::cmd::util::open_browser(&ctx.cfg, &url)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// edit / close / reopen
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct EditArgs {
    /// Issue number
    pub number: Option<String>,

    /// New title
    #[arg(long, value_name = "TITLE")]
    pub title: Option<String>,

    /// New body
    #[arg(short = 'b', long, value_name = "BODY")]
    pub body: Option<String>,

    /// Read the new body from a file ("-" for stdin)
    #[arg(short = 'F', long, value_name = "FILE")]
    pub body_file: Option<String>,

    /// Add labels by name (repeatable)
    #[arg(long, value_name = "LABEL")]
    pub add_label: Vec<String>,

    /// Remove labels by name (repeatable)
    #[arg(long, value_name = "LABEL")]
    pub remove_label: Vec<String>,

    /// Add assignees by username (repeatable)
    #[arg(long, value_name = "USER")]
    pub add_assignee: Vec<String>,

    /// Remove assignees by username (repeatable)
    #[arg(long, value_name = "USER")]
    pub remove_assignee: Vec<String>,

    /// New priority: -2P, -1P, P0, P1, P2, P3
    #[arg(short = 'p', long, value_name = "PRIORITY")]
    pub priority: Option<String>,

    /// Start date (YYYY-MM-DD)
    #[arg(long, value_name = "DATE")]
    pub start_date: Option<String>,

    /// End date (YYYY-MM-DD)
    #[arg(long, value_name = "DATE")]
    pub end_date: Option<String>,

    /// Make the issue visible only to repository members
    #[arg(long)]
    pub invisible: bool,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

/// Body of `PATCH /{repo}/-/issues/{number}` (`api.PatchIssueForm`).
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct PatchIssueForm {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invisible: Option<bool>,
}

#[derive(Debug, Args)]
pub struct StateArgs {
    /// Issue number
    pub number: Option<String>,

    /// Add a comment alongside the state change
    #[arg(short = 'c', long, value_name = "BODY")]
    pub comment: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct CloseArgs {
    #[command(flatten)]
    pub state: StateArgs,

    /// Reason for closing: completed or not_planned
    #[arg(short = 'r', long, value_name = "REASON", default_value = "completed")]
    pub reason: String,
}

/// Reopening takes no reason: the API is always told `state_reason=reopened`.
pub type ReopenArgs = StateArgs;

async fn edit(args: &EditArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), ISSUE_NUMBER_ENV)?;
    let path = ctx.repo_path(&repo, &format!("issues/{number}"));

    let body = crate::cmd::util::resolve_body(
        args.body.clone(),
        args.body_file.clone(),
        &ctx.cfg,
        "",
        false,
    )?;
    let priority = match args.priority.as_deref() {
        Some(p) => match parse_priority(p) {
            Some(p) => Some(p.to_string()),
            None => {
                return Err(Error::Usage {
                    message: format!(
                        "invalid --priority {p}: expected -2P, -1P, P0, P1, P2, or P3"
                    ),
                });
            }
        },
        None => None,
    };
    for (flag, value) in [
        ("--start-date", args.start_date.as_deref()),
        ("--end-date", args.end_date.as_deref()),
    ] {
        if let Some(value) = value {
            if !is_date(value) {
                return Err(Error::Usage {
                    message: format!("invalid {flag} {value}: expected YYYY-MM-DD"),
                });
            }
        }
    }

    let form = PatchIssueForm {
        title: args.title.clone(),
        body,
        state: None,
        state_reason: None,
        priority,
        start_date: args.start_date.clone(),
        end_date: args.end_date.clone(),
        invisible: if args.invisible { Some(true) } else { None },
    };

    // Nothing to change through PATCH; still allow pure label/assignee edits.
    let has_patch = form.title.is_some()
        || form.body.is_some()
        || form.priority.is_some()
        || form.start_date.is_some()
        || form.end_date.is_some()
        || form.invisible.is_some();

    let mut changed: Vec<String> = Vec::new();
    if has_patch {
        let updated: IssueDetail = ctx.client.patch(&path, &form).await?;
        changed.push(format!("updated issue #{}", updated.number));
    }

    if !args.add_label.is_empty() {
        add_labels(ctx, &repo, &number, &args.add_label).await?;
        changed.push(format!("added labels: {}", args.add_label.join(", ")));
    }
    for label in &args.remove_label {
        let label_path = ctx.repo_path(&repo, &format!("issues/{number}/labels/{label}"));
        ctx.client.delete_empty(&label_path).await?;
        changed.push(format!("removed label: {label}"));
    }
    if !args.add_assignee.is_empty() {
        let form = AssigneesForm {
            assignees: args.add_assignee.clone(),
        };
        let assignee_path = ctx.repo_path(&repo, &format!("issues/{number}/assignees"));
        ctx.client
            .post::<_, serde_json::Value>(&assignee_path, &form)
            .await?;
        changed.push(format!("added assignees: {}", args.add_assignee.join(", ")));
    }
    if !args.remove_assignee.is_empty() {
        let form = AssigneesForm {
            assignees: args.remove_assignee.clone(),
        };
        let assignee_path = ctx.repo_path(&repo, &format!("issues/{number}/assignees"));
        ctx.client
            .delete_with_body::<_, serde_json::Value>(&assignee_path, &form)
            .await?;
        changed.push(format!(
            "removed assignees: {}",
            args.remove_assignee.join(", ")
        ));
    }

    if changed.is_empty() {
        return Err(Error::Usage {
            message: "nothing to edit: pass at least one of --title, --body, --priority, \
                      --add-label, --remove-label, --add-assignee, --remove-assignee"
                .into(),
        });
    }

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let url = issue_url(ctx, &repo, &number);
    let summary = changed.join("; ");
    crate::cmd::util::emit(
        &ctx.out,
        &serde_json::json!({ "number": number, "url": url, "changes": changed }),
        &fields,
        template,
        || {
            ctx.out.line(summary.clone());
            ctx.out.line(url.clone());
        },
    )
}

/// Open (`state=open`) or close (`state=closed`) an issue.
///
/// CNB requires `state` and `state_reason` together, so both are always sent;
/// a bare `state` returns a parameter error.
async fn set_state(args: &StateArgs, ctx: &Context, open: bool, reason: &str) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), ISSUE_NUMBER_ENV)?;
    let path = ctx.repo_path(&repo, &format!("issues/{number}"));

    let state_reason = if open {
        "reopened".to_string()
    } else if reason.trim().is_empty() {
        "completed".to_string()
    } else {
        reason.trim().to_string()
    };
    if !open && !matches!(state_reason.as_str(), "completed" | "not_planned") {
        return Err(Error::Usage {
            message: format!("invalid --reason {state_reason}: expected completed or not_planned"),
        });
    }

    let state = if open { "open" } else { "closed" };
    let form = PatchIssueForm {
        state: Some(state.to_string()),
        state_reason: Some(state_reason.clone()),
        ..Default::default()
    };
    let updated: IssueDetail = ctx.client.patch(&path, &form).await?;

    if let Some(text) = args.comment.as_deref() {
        let comment_path = ctx.repo_path(&repo, &format!("issues/{number}/comments"));
        let form = PostIssueCommentForm {
            body: text.to_string(),
        };
        ctx.client
            .post::<_, serde_json::Value>(&comment_path, &form)
            .await?;
    }

    let verb = if open { "reopened" } else { "closed" };
    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let url = issue_url(ctx, &repo, &updated.number);
    let reason = state_reason.clone();
    crate::cmd::util::emit(
        &ctx.out,
        &serde_json::json!({ "number": updated.number, "state": state, "state_reason": reason, "url": url }),
        &fields,
        template,
        || {
            ctx.out
                .line(format!("{verb} issue #{} ({reason})", updated.number));
            ctx.out.line(url.clone());
        },
    )
}

// ---------------------------------------------------------------------------
// comments
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct CommentsArgs {
    /// Issue number
    pub number: Option<String>,

    /// Sort order: created, updated, -created, -updated
    #[arg(long, value_name = "SORT")]
    pub sort: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

async fn comments(args: &CommentsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), ISSUE_NUMBER_ENV)?;
    let path = ctx.repo_path(&repo, &format!("issues/{number}/comments"));

    let sort = args.sort.clone().unwrap_or_default();
    let query: Vec<(&str, String)> = vec![("sort", sort)];
    let items: Vec<Comment> = if args.out.should_paginate() {
        ctx.client.paginate(&path, &query, args.out.limit).await?
    } else {
        ctx.client.get(&path, &query).await?
    };

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    crate::cmd::util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out.note("no comments found");
            return;
        }
        for (index, comment) in items.iter().enumerate() {
            if index > 0 {
                ctx.out.blank();
            }
            let author = comment
                .author
                .as_ref()
                .map(|a| a.login())
                .unwrap_or("unknown");
            ctx.out.line(format!(
                "{author} · {}",
                crate::time::format_relative(comment.created_at.as_deref())
            ));
            match comment.body.as_deref() {
                Some(body) if !body.trim().is_empty() => {
                    for line in body.lines() {
                        ctx.out.line(line);
                    }
                }
                _ => ctx.out.line("(no body)"),
            }
        }
    })
}

// ---------------------------------------------------------------------------
// comment (create)
// ---------------------------------------------------------------------------

/// Body of `POST /{repo}/-/issues/{number}/comments` (`api.PostIssueCommentForm`).
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct PostIssueCommentForm {
    pub body: String,
}

#[derive(Debug, Args)]
pub struct CommentArgs {
    /// Issue number
    pub number: Option<String>,

    /// Comment body
    #[arg(short = 'b', long, value_name = "BODY")]
    pub body: Option<String>,

    /// Read the body from a file ("-" for stdin)
    #[arg(short = 'F', long, value_name = "FILE")]
    pub body_file: Option<String>,

    /// Edit the body in a text editor before submitting
    #[arg(long)]
    pub editor: bool,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

async fn comment(args: &CommentArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), ISSUE_NUMBER_ENV)?;

    let body = crate::cmd::util::resolve_body(
        args.body.clone(),
        args.body_file.clone(),
        &ctx.cfg,
        "",
        true,
    )?
    .or_else(|| {
        if args.editor {
            None
        } else {
            crate::cmd::util::stdin_text().ok().flatten()
        }
    });
    let body = match body {
        Some(b) if !b.trim().is_empty() => b,
        _ => {
            return Err(Error::Usage {
                message: "comment body required: pass --body, --body-file, or pipe text on stdin"
                    .into(),
            });
        }
    };

    let path = ctx.repo_path(&repo, &format!("issues/{number}/comments"));
    let form = PostIssueCommentForm { body };
    let created: Comment = ctx.client.post(&path, &form).await?;

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let url = issue_url(ctx, &repo, &number);
    let id = created.id_string();
    crate::cmd::util::emit(&ctx.out, &created, &fields, template, || {
        ctx.out.line(format!("commented on issue #{number}"));
        if !id.is_empty() {
            ctx.out.line(format!("comment id: {id}"));
        }
        ctx.out.line(url.clone());
    })
}

// ---------------------------------------------------------------------------
// labels
// ---------------------------------------------------------------------------

/// Body shared by the issue label write endpoints.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct LabelsForm {
    pub labels: Vec<String>,
}

#[derive(Debug, Args)]
pub struct LabelsArgs {
    /// Issue number
    pub number: Option<String>,

    /// Add labels by name (repeatable)
    #[arg(short = 'a', long, value_name = "LABEL")]
    pub add: Vec<String>,

    /// Remove labels by name (repeatable)
    #[arg(short = 'r', long, value_name = "LABEL")]
    pub remove: Vec<String>,

    /// Replace all labels with this set (repeatable)
    #[arg(long, value_name = "LABEL")]
    pub set: Vec<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

async fn labels(args: &LabelsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), ISSUE_NUMBER_ENV)?;
    let path = ctx.repo_path(&repo, &format!("issues/{number}/labels"));

    let mut changed: Vec<String> = Vec::new();

    if !args.set.is_empty() {
        let form = LabelsForm {
            labels: args.set.clone(),
        };
        ctx.client.put::<_, serde_json::Value>(&path, &form).await?;
        changed.push(format!("set labels: {}", args.set.join(", ")));
    }
    if !args.add.is_empty() {
        add_labels(ctx, &repo, &number, &args.add).await?;
        changed.push(format!("added labels: {}", args.add.join(", ")));
    }
    for label in &args.remove {
        let label_path = ctx.repo_path(&repo, &format!("issues/{number}/labels/{label}"));
        ctx.client.delete_empty(&label_path).await?;
        changed.push(format!("removed label: {label}"));
    }

    // Re-read after mutating so the table reflects the server's state.
    let items: Vec<Label> = ctx.client.get(&path, &[]).await?;

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let summary = changed.clone();
    let color = ctx.out.color();
    crate::cmd::util::emit(&ctx.out, &items, &fields, template, || {
        for line in &summary {
            ctx.out.line(line.clone());
        }
        if !summary.is_empty() {
            ctx.out.blank();
        }
        if items.is_empty() {
            ctx.out.note("no labels on this issue");
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["NAME", "COLOR", "DESCRIPTION"]);
            for label in &items {
                table.add_row(vec![
                    crate::output::text_cell(label.name.as_str()),
                    comfy_table::Cell::new(label.color.as_deref().unwrap_or("-"))
                        .bg(parse_label_color(label.color.as_deref(), color)),
                    crate::output::text_cell(label.description.as_deref().unwrap_or("-")),
                ]);
            }
        });
    })
}

async fn add_labels(
    ctx: &Context,
    repo: &crate::repo::RepoRef,
    number: &str,
    labels: &[String],
) -> Result<()> {
    let path = ctx.repo_path(repo, &format!("issues/{number}/labels"));
    let form = LabelsForm {
        labels: labels.to_vec(),
    };
    ctx.client
        .post::<_, serde_json::Value>(&path, &form)
        .await?;
    Ok(())
}

/// Render a `#rrggbb` label swatch; unparsable colours fall back to reset.
fn parse_label_color(color: Option<&str>, enabled: bool) -> comfy_table::Color {
    if !enabled {
        return comfy_table::Color::Reset;
    }
    let hex = color.unwrap_or("").trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return comfy_table::Color::Reset;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).unwrap_or(0);
    let g = u8::from_str_radix(&hex[2..4], 16).unwrap_or(0);
    let b = u8::from_str_radix(&hex[4..6], 16).unwrap_or(0);
    comfy_table::Color::Rgb { r, g, b }
}

// ---------------------------------------------------------------------------
// assignees
// ---------------------------------------------------------------------------

/// Body shared by the issue assignee write endpoints.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct AssigneesForm {
    pub assignees: Vec<String>,
}

#[derive(Debug, Args)]
pub struct AssigneesArgs {
    /// Issue number
    pub number: Option<String>,

    /// Add assignees by username (repeatable)
    #[arg(short = 'a', long, value_name = "USER")]
    pub add: Vec<String>,

    /// Remove assignees by username (repeatable)
    #[arg(short = 'r', long, value_name = "USER")]
    pub remove: Vec<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

async fn assignees(args: &AssigneesArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), ISSUE_NUMBER_ENV)?;
    let path = ctx.repo_path(&repo, &format!("issues/{number}/assignees"));

    let mut changed: Vec<String> = Vec::new();
    if !args.add.is_empty() {
        let form = AssigneesForm {
            assignees: args.add.clone(),
        };
        ctx.client
            .post::<_, serde_json::Value>(&path, &form)
            .await?;
        changed.push(format!("added assignees: {}", args.add.join(", ")));
    }
    if !args.remove.is_empty() {
        let form = AssigneesForm {
            assignees: args.remove.clone(),
        };
        ctx.client
            .delete_with_body::<_, serde_json::Value>(&path, &form)
            .await?;
        changed.push(format!("removed assignees: {}", args.remove.join(", ")));
    }

    let items: Vec<User> = ctx.client.get(&path, &[]).await?;

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let summary = changed.clone();
    crate::cmd::util::emit(&ctx.out, &items, &fields, template, || {
        for line in &summary {
            ctx.out.line(line.clone());
        }
        if !summary.is_empty() {
            ctx.out.blank();
        }
        if items.is_empty() {
            ctx.out.note("no assignees on this issue");
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["USERNAME", "NICKNAME", "EMAIL"]);
            for user in &items {
                table.add_row(vec![
                    crate::output::text_cell(user.username.as_deref().unwrap_or("-")),
                    crate::output::text_cell(user.nickname.as_deref().unwrap_or("-")),
                    crate::output::text_cell(user.email.as_deref().unwrap_or("-")),
                ]);
            }
        });
    })
}

// ---------------------------------------------------------------------------
// status (activities)
// ---------------------------------------------------------------------------

/// One entry of an issue's activity timeline (`api.IssueActivity`).
///
/// `payload` is a free-form object that changes shape per `type`, so it stays
/// a raw JSON value instead of a bespoke enum.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct IssueActivity {
    pub id: Option<serde_json::Value>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub actor: Option<User>,
    pub actor_access_role: Option<String>,
    pub created_at: Option<String>,
    pub submitted_at: Option<String>,
    pub payload: Option<serde_json::Value>,
}

impl IssueActivity {
    /// `opened` → `opened`, `state_changed` → `state changed`.
    pub fn verb(&self) -> String {
        self.kind
            .as_deref()
            .unwrap_or("updated")
            .replace(['_', '-'], " ")
    }

    /// Best short summary of the activity, for the timeline table.
    pub fn summary(&self) -> String {
        let payload = self.payload.as_ref();
        let first = payload
            .and_then(|p| p.as_object())
            .and_then(|m| {
                ["title", "body", "name", "state", "value", "reason"]
                    .iter()
                    .find_map(|k| m.get(*k))
            })
            .or_else(|| payload.and_then(|p| p.get("body")));
        match first.and_then(|v| v.as_str()) {
            Some(text) if !text.trim().is_empty() => {
                let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
                crate::api::client::truncate(&flat, 60)
            }
            _ => "-".to_string(),
        }
    }
}

#[derive(Debug, Args)]
pub struct StatusArgs {
    /// Issue number
    pub number: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

async fn status(args: &StatusArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), ISSUE_NUMBER_ENV)?;
    let path = ctx.repo_path(&repo, &format!("issues/{number}/activities"));

    let items: Vec<IssueActivity> = if args.out.should_paginate() {
        ctx.client.paginate(&path, &[], args.out.limit).await?
    } else {
        ctx.client.get(&path, &[]).await?
    };

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    crate::cmd::util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out.note("no activity found");
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["WHEN", "ACTOR", "EVENT", "DETAIL"]);
            for item in &items {
                table.add_row(vec![
                    crate::output::text_cell(crate::time::format_relative(
                        item.created_at.as_deref().or(item.submitted_at.as_deref()),
                    )),
                    crate::output::text_cell(item.actor.as_ref().map(|a| a.login()).unwrap_or("-")),
                    crate::output::text_cell(item.verb()),
                    crate::output::text_cell(item.summary()),
                ]);
            }
        });
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST_FIXTURE: &str = r#"[
        {
            "number": "12",
            "title": "Broken pipeline",
            "state": "open",
            "priority": "P1",
            "labels": [{"name": "bug"}, {"name": "ci"}],
            "assignees": [{"username": "alice"}],
            "comment_count": 3,
            "updated_at": "2026-08-01T10:00:00Z"
        },
        {
            "number": "13",
            "title": "Sparse issue",
            "state": "closed"
        }
    ]"#;

    #[test]
    fn list_omits_unset_filters_and_normalizes_state() {
        let query = build_list_query(
            None, None, None, None, None, None, None, None, None, None, None, None,
        );
        assert!(query.iter().all(|(_, v)| v.is_empty()));
        assert_eq!(
            crate::api::client::query_map(&query),
            std::collections::HashMap::new()
        );

        let query = build_list_query(
            Some("all"),
            Some(&["bug".into(), "ci".into()]),
            Some("contains_all"),
            Some(&["alice".into()]),
            Some(&["-".into()]),
            Some("pipeline"),
            Some("p0"),
            Some("-updated_at"),
            Some("2026-01-01"),
            None,
            None,
            None,
        );
        let map = crate::api::client::query_map(&query);
        // `all` is a local alias for "no state filter" and disappears.
        assert!(!map.contains_key("state"));
        assert_eq!(map["labels"], "bug,ci");
        assert_eq!(map["labels_operator"], "contains_all");
        assert_eq!(map["authors"], "alice");
        assert_eq!(map["assignees"], "-");
        assert_eq!(map["keyword"], "pipeline");
        assert_eq!(map["priority"], "P0");
        assert_eq!(map["order_by"], "-updated_at");
        assert_eq!(map["updated_time_begin"], "2026-01-01");
        assert!(!map.contains_key("updated_time_end"));
    }

    #[test]
    fn list_parses_partial_issues_without_panicking() {
        let issues: Vec<Issue> = serde_json::from_str(LIST_FIXTURE).expect("fixture decodes");
        assert_eq!(issues.len(), 2);

        let rich = &issues[0];
        assert_eq!(rich.number, "12");
        assert_eq!(rich.state.as_deref(), Some("open"));
        assert_eq!(label_names(&rich.labels), "bug, ci");
        assert_eq!(login_names(&rich.assignees), "alice");
        assert_eq!(rich.comment_count, Some(3));

        // Every absent field must degrade, not panic.
        let sparse = &issues[1];
        assert_eq!(sparse.state.as_deref(), Some("closed"));
        assert_eq!(label_names(&sparse.labels), "-");
        assert_eq!(login_names(&sparse.assignees), "-");
        assert_eq!(sparse.comment_count, None);
        // `format_relative` renders "-" for a missing timestamp.
        assert_eq!(crate::time::format_relative(None), "-");
    }

    #[test]
    fn priority_and_date_validation() {
        assert_eq!(parse_priority("p1"), Some("P1"));
        assert_eq!(parse_priority(" -2P "), Some("-2P"));
        assert_eq!(parse_priority("1"), Some("P1"));
        assert_eq!(parse_priority("P9"), None);
        assert_eq!(parse_priority(""), None);

        assert!(is_date("2026-08-28"));
        assert!(!is_date("2026-8-28"));
        assert!(!is_date("2026-08-28T00:00:00Z"));
        assert!(!is_date(""));

        assert!(is_order_by("-last_acted_at"));
        assert!(!is_order_by("last_acted_at"));

        assert_eq!(normalize_state(Some("open")).as_deref(), Some("open"));
        assert_eq!(normalize_state(Some("closed")).as_deref(), Some("closed"));
        assert_eq!(normalize_state(Some("all")), None);
        assert_eq!(normalize_state(Some("*")), None);
        assert_eq!(normalize_state(None), None);
        // An unrecognized value is passed through verbatim so new server-side
        // states surface the API's own error instead of a client-side guess.
        assert_eq!(normalize_state(Some(" all ")).as_deref(), None);
        assert_eq!(
            normalize_state(Some("rejected")).as_deref(),
            Some("rejected")
        );
    }

    #[test]
    fn serializes_forms_skipping_unset_fields() {
        let form = PostIssueForm {
            title: Some("hello".into()),
            labels: vec!["bug".into()],
            invisible: Some(true),
            ..Default::default()
        };
        let value = serde_json::to_value(&form).unwrap();
        let obj = value.as_object().unwrap();
        assert_eq!(obj["title"], "hello");
        assert_eq!(obj["labels"], serde_json::json!(["bug"]));
        assert_eq!(obj["invisible"], true);
        // Absent optionals and empty vecs must not be sent at all, so a PATCH
        // never clears fields the user did not ask to change.
        assert!(!obj.contains_key("body"));
        assert!(!obj.contains_key("priority"));
        assert!(!obj.contains_key("assignees"));
        assert!(!obj.contains_key("work_mode"));

        let patch = PatchIssueForm {
            state: Some("closed".into()),
            state_reason: Some("completed".into()),
            ..Default::default()
        };
        let value = serde_json::to_value(&patch).unwrap();
        let obj = value.as_object().unwrap();
        assert_eq!(obj.len(), 2);
        assert_eq!(obj["state"], "closed");
        assert_eq!(obj["state_reason"], "completed");
    }

    #[test]
    fn activity_decodes_heterogeneous_payloads() {
        let raw = r#"[
            {
                "id": "1",
                "type": "state_changed",
                "actor": {"username": "bob"},
                "created_at": "2026-08-01T10:00:00Z",
                "payload": {"state": "closed", "state_reason": "completed"}
            },
            {
                "type": "commented",
                "payload": {"body": "a very long comment that should be truncated by the summary helper"}
            },
            {"type": "labeled"}
        ]"#;
        let items: Vec<IssueActivity> = serde_json::from_str(raw).expect("fixture decodes");
        assert_eq!(items.len(), 3);

        assert_eq!(items[0].verb(), "state changed");
        assert_eq!(items[0].summary(), "closed");
        assert_eq!(items[0].actor.as_ref().map(|a| a.login()), Some("bob"));

        assert_eq!(items[1].verb(), "commented");
        let summary = items[1].summary();
        assert!(summary.ends_with('…'));
        // 60 chars of body plus the trailing ellipsis; `…` is multi-byte, so
        // the bound is in chars, not bytes.
        assert_eq!(summary.chars().count(), 61);
        assert!(summary.starts_with("a very long comment"));

        // A payload with no interesting key renders "-", never panics.
        assert_eq!(items[2].verb(), "labeled");
        assert_eq!(items[2].summary(), "-");
        assert_eq!(items[2].created_at, None);
    }

    #[test]
    fn label_swatch_ignores_bad_colors() {
        assert_eq!(parse_label_color(None, true), comfy_table::Color::Reset);
        assert_eq!(
            parse_label_color(Some("#ff8800"), false),
            comfy_table::Color::Reset
        );
        assert_eq!(
            parse_label_color(Some("#ff8800"), true),
            comfy_table::Color::Rgb {
                r: 255,
                g: 136,
                b: 0
            }
        );
        assert_eq!(
            parse_label_color(Some("00ff00"), true),
            comfy_table::Color::Rgb { r: 0, g: 255, b: 0 }
        );
        assert_eq!(
            parse_label_color(Some("nope"), true),
            comfy_table::Color::Reset
        );
        assert_eq!(
            parse_label_color(Some("#fff"), true),
            comfy_table::Color::Reset
        );
    }

    #[test]
    fn state_label_matches_table_coloring() {
        // Uncoloured output is just the raw state; colouring never adds noise
        // for unknown states.
        assert_eq!(state_label(Some("open"), false), "open");
        assert_eq!(state_label(None, false), "unknown");
        assert!(state_label(Some("closed"), true).contains("closed"));
    }

    #[test]
    fn issue_detail_decodes_sparse_payload() {
        let detail: IssueDetail =
            serde_json::from_str(r#"{"number":"7","title":"t","body":null}"#).unwrap();
        assert_eq!(detail.number, "7");
        assert_eq!(detail.title, "t");
        assert_eq!(detail.body, None);
        assert!(detail.labels.is_empty());
        assert!(detail.assignees.is_empty());
        assert_eq!(detail.comment_count, None);
    }

    #[test]
    fn issue_urls_follow_repo_layout() {
        let repo = crate::repo::RepoRef::new("acme", "widget");
        assert_eq!(ctx_path(&repo, "issues/42"), "/acme/widget/-/issues/42");
        assert_eq!(
            ctx_path(&repo, "issues/42/labels/bug"),
            "/acme/widget/-/issues/42/labels/bug"
        );
    }

    /// Mirrors [`Context::repo_path`] without needing a `Context`.
    fn ctx_path(repo: &crate::repo::RepoRef, suffix: &str) -> String {
        format!("/{}/-/{}", repo.slug(), suffix.trim_start_matches('/'))
    }
}
