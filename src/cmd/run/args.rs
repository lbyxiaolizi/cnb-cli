//! CLI argument definitions for `cnb run` subcommands.

use clap::{Args, Subcommand};

use super::DEFAULT_WATCH_INTERVAL;
use crate::cli::OutputArgs;

#[derive(Debug, Args)]
pub struct RunArgs {
    #[command(subcommand)]
    pub command: RunCommand,
}

#[derive(Debug, Subcommand)]
pub enum RunCommand {
    /// List recent pipeline runs
    List(ListArgs),

    /// Show the status and stages of one run
    View(ViewArgs),

    /// Follow a run until it finishes
    Watch(WatchArgs),

    /// Show the log of a run
    Logs(LogsArgs),

    /// Start a new pipeline run
    Rerun(RerunArgs),

    /// Stop a running pipeline
    Cancel(CancelArgs),

    /// Delete the log of a run
    Delete(DeleteArgs),
}

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Filter by status: pending, success, error, cancel
    #[arg(long, value_name = "STATUS")]
    pub status: Option<String>,

    /// Filter by event name, e.g. push
    #[arg(long, value_name = "EVENT")]
    pub event: Option<String>,

    /// Filter by branch (source ref)
    #[arg(long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Filter by target ref
    #[arg(long, value_name = "REF")]
    pub target: Option<String>,

    /// Filter by commit SHA
    #[arg(long, value_name = "SHA")]
    pub sha: Option<String>,

    /// Filter by triggering user name
    #[arg(long, value_name = "USER")]
    pub user: Option<String>,

    /// Filter by triggering user id
    #[arg(long, value_name = "ID")]
    pub user_id: Option<String>,

    /// Only runs created on or after this date (YYYY-MM-DD)
    #[arg(long, value_name = "DATE")]
    pub created_after: Option<String>,

    /// Only runs created on or before this date (YYYY-MM-DD)
    #[arg(long, value_name = "DATE")]
    pub created_before: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct ViewArgs {
    /// Build serial number, e.g. cnb-1qa-1i3f5ecau
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Open the run's log page in a browser
    #[arg(short = 'w', long)]
    pub web: bool,

    /// Show logs for all stages
    #[arg(long)]
    pub log: bool,

    /// Show logs for failed stages
    #[arg(long)]
    pub log_failed: bool,

    /// Maximum number of log lines per stage
    #[arg(long, value_name = "N")]
    pub tail: Option<usize>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct WatchArgs {
    /// Build serial number, e.g. cnb-1qa-1i3f5ecau
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Seconds between polls
    #[arg(long, value_name = "SECS", default_value_t = DEFAULT_WATCH_INTERVAL)]
    pub interval: u64,

    /// Stop watching after this many seconds
    #[arg(long, value_name = "SECS")]
    pub timeout: Option<u64>,

    /// Exit non-zero if the run does not succeed
    #[arg(long)]
    pub exit_status: bool,
}

#[derive(Debug, Args)]
pub struct LogsArgs {
    /// Build serial number, e.g. cnb-1qa-1i3f5ecau
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Print only the log of this pipeline id or name
    #[arg(long, value_name = "PIPELINE")]
    pub pipeline: Option<String>,

    /// Print only the log of this stage id or name
    #[arg(long, value_name = "STAGE")]
    pub stage: Option<String>,

    /// Print logs only for failed stages
    #[arg(long, visible_alias = "log-failed")]
    pub failed: bool,

    /// Maximum number of log lines per stage
    #[arg(long, value_name = "N")]
    pub tail: Option<usize>,

    /// Follow the run until it finishes, then print logs
    #[arg(short = 'f', long)]
    pub follow: bool,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct RerunArgs {
    /// Build serial number to re-run (omit with --branch to start a new run)
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Branch to build; defaults to the repository default branch
    #[arg(short = 'b', long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Commit to build; defaults to the branch head
    #[arg(long, value_name = "SHA")]
    pub sha: Option<String>,

    /// Tag to build; takes precedence over --branch
    #[arg(long, value_name = "TAG")]
    pub tag: Option<String>,

    /// Event name; must be api_trigger or start with it
    #[arg(short = 'e', long, value_name = "EVENT", default_value = "api_trigger")]
    pub event: String,

    /// Build title
    #[arg(short = 'T', long, value_name = "TITLE")]
    pub title: Option<String>,

    /// Pass an environment variable to the build, KEY=VALUE (repeatable)
    #[arg(long = "env", value_name = "KEY=VALUE")]
    pub env: Vec<String>,

    /// Wait for the triggered build to finish
    #[arg(long)]
    pub sync: bool,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct CancelArgs {
    /// Build serial number, e.g. cnb-1qa-1i3f5ecau
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct DeleteArgs {
    /// Build serial number, e.g. cnb-1qa-1i3f5ecau
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Do not prompt for confirmation
    #[arg(long)]
    pub yes: bool,

    #[command(flatten)]
    pub out: OutputArgs,
}
