//! CLI argument definitions for `cnb pr` subcommands.

use clap::{Args, Subcommand};

use super::PR_NUMBER_ENV;
use crate::cli::OutputArgs;
use crate::context::Context;
use crate::error::Result;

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

/// Shared positional target and `-R` flag for single-PR subcommands.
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
    pub(super) fn number(&self, ctx: &Context) -> Result<String> {
        ctx.number_from(self.number.as_deref(), PR_NUMBER_ENV)
    }
}

/// `--add-label` / `--remove-label` flags shared by create and edit.
#[derive(Debug, Args)]
pub struct LabelEdit {
    /// Add these labels (repeatable)
    #[arg(long, value_name = "NAME")]
    pub add_label: Vec<String>,

    /// Remove these labels (repeatable)
    #[arg(long, value_name = "NAME")]
    pub remove_label: Vec<String>,
}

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
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct ViewArgs {
    /// Print the merge request body only
    #[arg(long)]
    pub body: bool,

    /// Open the pull request in your web browser
    #[arg(short = 'w', long)]
    pub web: bool,

    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: OutputArgs,
}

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
    pub out: OutputArgs,
}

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
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct CloseArgs {
    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct ReopenArgs {
    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct ReadyArgs {
    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: OutputArgs,
}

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
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct CommentsArgs {
    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: OutputArgs,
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
    pub out: OutputArgs,
}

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
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct ReviewsArgs {
    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct ChecksArgs {
    /// Fetch pipeline timing and failed stage logs for failing checks
    #[arg(long, visible_alias = "logs")]
    pub log_failed: bool,

    /// Maximum number of log lines per failed stage
    #[arg(long, value_name = "N")]
    pub tail: Option<usize>,

    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: OutputArgs,
}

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
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct CommitsArgs {
    #[command(flatten)]
    pub target: PrTarget,

    #[command(flatten)]
    pub out: OutputArgs,
}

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
    pub out: OutputArgs,
}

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
    pub out: OutputArgs,
}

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
    pub out: OutputArgs,
}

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
