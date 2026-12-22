//! CLI argument definitions for `cnb issue` subcommands.

use clap::{Args, Subcommand};

use crate::cli::OutputArgs;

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
    pub out: OutputArgs,
}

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
    pub out: OutputArgs,
}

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
    pub out: OutputArgs,
}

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
    pub out: OutputArgs,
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
    pub out: OutputArgs,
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
    pub out: OutputArgs,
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
    pub out: OutputArgs,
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
    pub out: OutputArgs,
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
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct StatusArgs {
    /// Issue number
    pub number: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}
