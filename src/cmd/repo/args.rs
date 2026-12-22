use clap::{Args, Subcommand};

use crate::cli::OutputArgs;
use crate::cmd::util;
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

#[derive(Debug, Args, Clone, Default)]
pub struct RepoTarget {
    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,
}

#[derive(Debug, Args, Clone, Default)]
pub struct ConfirmArgs {
    /// Skip the confirmation prompt
    #[arg(long, short = 'y')]
    pub yes: bool,
}

impl ConfirmArgs {
    // Non-interactive stdin defaults to false so destructive actions abort cleanly
    pub fn confirm(&self, what: &str) -> Result<bool> {
        if self.yes {
            return Ok(true);
        }
        match util::confirm(&format!("{what} Continue?"), false)? {
            Some(answer) => Ok(answer),
            None => Err(Error::Canceled),
        }
    }
}

#[derive(Debug, Args)]
pub struct ViewArgs {
    /// Repository in OWNER/REPO format, or its URL
    // Distinct id avoids colliding with the global `--repo` flag
    #[arg(value_name = "REPO", id = "repo_arg")]
    pub repo: Option<String>,

    /// Open the repository in the browser
    #[arg(short, long)]
    pub web: bool,

    #[command(flatten)]
    pub out: OutputArgs,
}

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
    pub out: OutputArgs,
}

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
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct DeleteArgs {
    #[command(flatten)]
    pub target: RepoTarget,

    #[command(flatten)]
    pub confirm: ConfirmArgs,
}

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
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct CloneArgs {
    /// Repository in OWNER/REPO format, or its URL
    #[arg(value_name = "REPO", id = "repo_arg")]
    pub repo: Option<String>,

    /// Directory to clone into
    #[arg(value_name = "DIR")]
    pub dir: Option<String>,

    /// Extra arguments passed to git clone
    #[arg(last = true, value_name = "GIT_ARGS")]
    pub git_args: Vec<String>,
}

#[derive(Debug, Args)]
pub struct ForkArgs {
    #[command(flatten)]
    pub target: RepoTarget,
}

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
    pub out: OutputArgs,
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
    pub out: OutputArgs,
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
    pub out: OutputArgs,
}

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
    pub out: OutputArgs,
}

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
    pub out: OutputArgs,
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
    pub out: OutputArgs,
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
    pub out: OutputArgs,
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
    pub out: OutputArgs,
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
    pub out: OutputArgs,
}
