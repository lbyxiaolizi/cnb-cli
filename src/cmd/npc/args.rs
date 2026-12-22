//! CLI argument definitions for `cnb npc`.

use clap::{Args, Subcommand};

use crate::cli::OutputArgs;

/// Default poll interval for `cnb npc run --watch`, in seconds.
pub(super) const DEFAULT_WATCH_INTERVAL: u64 = 3;

#[derive(Debug, Clone, Args)]
pub struct NpcArgs {
    #[command(subcommand)]
    pub command: NpcCommand,
}

#[derive(Debug, Clone, Subcommand)]
pub enum NpcCommand {
    /// Trigger an NPC task in a repository (`api@npc`)
    #[command(visible_aliases = ["start", "trigger"])]
    Run(NpcRunArgs),

    /// List pull requests submitted by NPCs in a repository
    Prs(NpcPrsArgs),

    /// List commit pushes created by NPCs in a repository
    Commits(NpcCommitsArgs),

    /// List `@NPC` invocation and dispatch records in a repository
    Actions(NpcActionsArgs),

    /// Search public and custom NPC roles by keyword
    Search(NpcSearchArgs),
}

#[derive(Debug, Clone, Args)]
pub struct NpcRunArgs {
    /// NPC handle (e.g. `@CodeBuddy` or `@group/repo(role)`); `@` is added if omitted
    #[arg(value_name = "NPC")]
    pub npc: String,

    /// Task prompt describing what the NPC should do
    #[arg(short = 'p', long, value_name = "TEXT")]
    pub prompt: Option<String>,

    /// Read the task prompt from a file (`-` for stdin)
    #[arg(short = 'f', long, value_name = "FILE")]
    pub prompt_file: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Target branch to run against (defaults to repository default branch)
    #[arg(short = 'b', long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Target tag to run against (takes precedence over --branch)
    #[arg(long, value_name = "TAG")]
    pub tag: Option<String>,

    /// Target commit SHA to run against (takes precedence over --tag and --branch)
    #[arg(long, value_name = "SHA")]
    pub sha: Option<String>,

    /// Override the NPC pipeline's `npc:go` system prompt
    #[arg(short = 's', long, value_name = "TEXT")]
    pub system_prompt: Option<String>,

    /// Enable write/work mode so the NPC can push branches and open PRs
    #[arg(short = 'w', long)]
    pub work_mode: bool,

    /// Custom build title
    #[arg(short = 'T', long, value_name = "TITLE")]
    pub title: Option<String>,

    /// Pass an environment variable to the NPC build (`KEY=VALUE`, repeatable)
    #[arg(long = "env", value_name = "KEY=VALUE")]
    pub env: Vec<String>,

    /// Wait for the pipeline container to start before the API returns
    #[arg(long)]
    pub sync: bool,

    /// Return immediately with the build SN without waiting for pipeline startup
    #[arg(long, conflicts_with = "sync")]
    pub no_sync: bool,

    /// Poll build status until terminal and print all stage logs
    #[arg(long)]
    pub watch: bool,

    /// Seconds between status polls when `--watch` is set
    #[arg(long, value_name = "SECS", default_value_t = DEFAULT_WATCH_INTERVAL)]
    pub interval: u64,

    /// Maximum seconds to wait when `--watch` is set
    #[arg(long, value_name = "SECS")]
    pub timeout: Option<u64>,

    /// Exit non-zero if `--watch` finishes in a non-success state
    #[arg(long)]
    pub exit_status: bool,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Clone, Args)]
pub struct NpcPrsArgs {
    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Filter by PR state: open, merged, closed, or all
    #[arg(long, value_name = "STATE", value_parser = ["open", "merged", "closed", "all"])]
    pub state: Option<String>,

    /// Filter by NPC role name
    #[arg(long, value_name = "NAME")]
    pub npc_name: Option<String>,

    /// Filter by NPC definition repository slug (`OWNER/REPO`)
    #[arg(long, value_name = "SLUG")]
    pub npc_slug: Option<String>,

    /// Start of query window in ISO8601 format (default: 7 days ago, span <= 90d)
    #[arg(long, value_name = "ISO8601")]
    pub start_time: Option<String>,

    /// End of query window in ISO8601 format
    #[arg(long, value_name = "ISO8601")]
    pub end_time: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Clone, Args)]
pub struct NpcCommitsArgs {
    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Filter by NPC role name
    #[arg(long, value_name = "NAME")]
    pub npc_name: Option<String>,

    /// Filter by NPC definition repository slug (`OWNER/REPO`)
    #[arg(long, value_name = "SLUG")]
    pub npc_slug: Option<String>,

    /// Start of query window in ISO8601 format (default: 7 days ago, span <= 90d)
    #[arg(long, value_name = "ISO8601")]
    pub start_time: Option<String>,

    /// End of query window in ISO8601 format
    #[arg(long, value_name = "ISO8601")]
    pub end_time: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Clone, Args)]
pub struct NpcActionsArgs {
    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Filter by event type (`issue.comment@npc` or `pull_request.comment@npc`)
    #[arg(long, value_name = "EVENT")]
    pub event: Option<String>,

    /// Filter by NPC role name
    #[arg(long, value_name = "NAME")]
    pub npc_name: Option<String>,

    /// Filter by NPC definition repository slug (`OWNER/REPO`)
    #[arg(long, value_name = "SLUG")]
    pub npc_slug: Option<String>,

    /// Filter by comment author username
    #[arg(long, value_name = "USER")]
    pub trigger_user: Option<String>,

    /// Start of query window in ISO8601 format (default: 7 days ago, span <= 90d)
    #[arg(long, value_name = "ISO8601")]
    pub start_time: Option<String>,

    /// End of query window in ISO8601 format
    #[arg(long, value_name = "ISO8601")]
    pub end_time: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Clone, Args)]
pub struct NpcSearchArgs {
    /// Search keyword or semantic description
    #[arg(value_name = "QUERY")]
    pub query: String,

    /// Maximum number of results to return (1-20, default 10)
    #[arg(long, value_name = "N")]
    pub top: Option<i64>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, Parser};

    use super::*;

    #[derive(Debug, Parser)]
    struct TestCli {
        #[arg(short = 'R', long, global = true)]
        repo: Option<String>,
        #[arg(long, global = true)]
        host: Option<String>,
        #[arg(long, global = true)]
        debug: bool,
        #[arg(long, global = true)]
        no_color: bool,
        #[command(flatten)]
        npc: NpcArgs,
    }

    #[test]
    fn npc_subtree_has_no_clap_flag_collisions() {
        TestCli::command().debug_assert();

        let parsed = TestCli::try_parse_from([
            "cnb-npc",
            "run",
            "CodeBuddy",
            "-p",
            "fix failing test",
            "-R",
            "cnb/cli",
            "-b",
            "main",
            "--tag",
            "v1.0.0",
            "--system-prompt",
            "be concise",
            "--work-mode",
            "--sync",
            "--watch",
            "--json",
            "sn,url",
        ])
        .unwrap();
        match parsed.npc.command {
            NpcCommand::Run(r) => {
                assert_eq!(r.npc, "CodeBuddy");
                assert_eq!(r.prompt.as_deref(), Some("fix failing test"));
                assert!(r.work_mode);
                assert!(r.sync);
                assert!(r.watch);
            }
            other => panic!("expected Run, got {other:?}"),
        }
    }
}
