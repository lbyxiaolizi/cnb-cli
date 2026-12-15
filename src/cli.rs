//! Command-line surface definition.
//!
//! Structure mirrors `gh` so muscle memory carries over: resource groups
//! (`pr`, `issue`, `repo`, `release`, `run`, `org`, `auth`) with
//! `list/view/create/…` subcommands, plus global `--repo`, `--json`, and
//! `--template` flags.

use clap::{Args, CommandFactory, Parser, Subcommand};

pub use crate::output::Format;

#[derive(Debug, Parser)]
#[command(
    name = "cnb",
    version,
    about = "Work with CNB (cnb.cool) from the command line",
    long_about = "Work with CNB (cnb.cool) from the command line.\n\n\
                  Repositories, merge requests, issues, releases, pipelines and more, \
                  resolved from the current git checkout when --repo is omitted.",
    disable_help_subcommand = true,
    propagate_version = true
)]
pub struct Cli {
    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, global = true, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// The CNB host to use (default "cnb.cool")
    #[arg(long, global = true, value_name = "HOST", env = "CNB_HOST")]
    pub host: Option<String>,

    /// Print debug information (API calls, timings)
    #[arg(long, global = true)]
    pub debug: bool,

    /// Disable color output
    #[arg(long, global = true)]
    pub no_color: bool,

    #[command(subcommand)]
    pub command: Commands,
}

/// Shared output flags, available on every read command.
#[derive(Debug, Args, Clone, Default)]
pub struct OutputArgs {
    /// Output JSON with the specified fields
    #[arg(long, value_name = "FIELDS", value_delimiter = ',', num_args = 0..=1)]
    pub json: Option<Vec<String>>,

    /// Filter JSON output using a jq expression
    #[arg(short = 'q', long, value_name = "EXPR")]
    pub jq: Option<String>,

    /// Format JSON output using a Go template
    #[arg(short = 't', long, value_name = "TEMPLATE")]
    pub template: Option<String>,

    /// Maximum number of items to fetch
    #[arg(short = 'L', long, value_name = "N")]
    pub limit: Option<usize>,

    /// Page through all results
    #[arg(long)]
    pub paginate: bool,
}

/// Decide the output mode from the parsed arguments.
///
/// `OutputArgs` is flattened into each subcommand, so the flag can appear at
/// any depth. Walking the match tree here means every command gets JSON mode
/// for free without repeating the check.
pub fn detect_format(matches: &clap::ArgMatches) -> Format {
    if has_flag(matches, "json") || detect_jq(matches).is_some() {
        Format::Json
    } else {
        Format::Table
    }
}

/// Extract `--jq` from whichever subcommand level supplied it.
pub fn detect_jq(matches: &clap::ArgMatches) -> Option<String> {
    if matches.try_contains_id("jq").is_ok() {
        if let Ok(Some(val)) = matches.try_get_one::<String>("jq") {
            return Some(val.clone());
        }
    }
    matches.subcommand().and_then(|(_, sub)| detect_jq(sub))
}

/// True when `id` was supplied at this level or any subcommand level.
fn has_flag(matches: &clap::ArgMatches, id: &str) -> bool {
    if matches.try_contains_id(id).unwrap_or(false) {
        return true;
    }
    matches
        .subcommand()
        .map(|(_, sub)| has_flag(sub, id))
        .unwrap_or(false)
}

impl OutputArgs {
    /// `--json` present (with or without fields) selects JSON mode.
    #[allow(dead_code)]
    pub fn format(&self) -> Format {
        if self.json.is_some() || self.jq.is_some() {
            Format::Json
        } else {
            Format::Table
        }
    }

    pub fn fields(&self) -> Vec<String> {
        self.json.clone().unwrap_or_default()
    }

    /// `--paginate` or an explicit `--limit` both force a full walk.
    pub fn should_paginate(&self) -> bool {
        self.paginate || self.limit.is_some()
    }
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Authenticate with a CNB host
    Auth(crate::cmd::auth::AuthArgs),

    /// Show running cloud workspaces and open issues across repositories
    Status(crate::cmd::status::StatusArgs),

    /// Manage cloud-native dev workspaces, images, and compute profiles
    #[command(visible_aliases = ["ws", "cs", "dev"], alias = "codespace")]
    Workspace(crate::cmd::workspace::WorkspaceArgs),

    /// Manage repositories
    Repo(crate::cmd::repo::RepoArgs),

    /// Manage merge requests
    Pr(crate::cmd::pr::PrArgs),

    /// Check out a merge request locally (shortcut for `cnb pr checkout`)
    #[command(name = "co")]
    Co(crate::cmd::pr::CheckoutArgs),

    /// Manage issues
    Issue(crate::cmd::issue::IssueArgs),

    /// Manage repository labels (shortcut for `cnb repo label`)
    Label(crate::cmd::repo::LabelArgs),

    /// Manage releases
    Release(crate::cmd::release::ReleaseArgs),

    /// Work with pipelines
    Run(crate::cmd::run::RunArgs),

    /// Trigger and inspect CNB AI NPC agents
    Npc(crate::cmd::npc::NpcArgs),

    /// Chat with repository AI and audit pipeline AI token usage
    Ai(crate::cmd::ai::AiArgs),

    /// Start the native stdio Model Context Protocol (MCP) server
    Mcp(crate::cmd::mcp::McpArgs),

    /// Manage organizations
    Org(crate::cmd::org::OrgArgs),

    /// Show information about the current user
    User(crate::cmd::user::UserArgs),

    /// Search for repositories and organizations
    Search(crate::cmd::search::SearchArgs),

    /// View a repository or resource in the browser
    Browse(crate::cmd::browse::BrowseArgs),

    /// Make an authenticated API request
    Api(crate::cmd::api::ApiArgs),

    /// Current configuration values
    Config(crate::cmd::config_cmd::ConfigArgs),

    /// Generate shell completion scripts
    Completion(crate::cmd::completion::CompletionArgs),

    /// Helper used by git to provide credentials
    #[command(name = "git-credential", hide = true)]
    GitCredential(crate::cmd::git_credential::GitCredentialArgs),
}

/// Register every subcommand so `--help` and completions stay in sync.
pub fn build() -> clap::Command {
    Cli::command()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_cli_command_tree_passes_clap_debug_assert() {
        build().debug_assert();
    }

    #[test]
    fn detect_format_and_jq_work_across_subcommand_depths() {
        let m = build()
            .try_get_matches_from(["cnb", "pr", "list", "--json", "number,title"])
            .unwrap();
        assert_eq!(detect_format(&m), Format::Json);
        assert_eq!(detect_jq(&m), None);

        let m_jq = build()
            .try_get_matches_from(["cnb", "user", "-q", ".username"])
            .unwrap();
        assert_eq!(detect_format(&m_jq), Format::Json);
        assert_eq!(detect_jq(&m_jq).as_deref(), Some(".username"));

        let m_api_jq = build()
            .try_get_matches_from(["cnb", "api", "user", "-q", "a=1", "--jq", ".username"])
            .unwrap();
        assert_eq!(detect_format(&m_api_jq), Format::Json);
        assert_eq!(detect_jq(&m_api_jq).as_deref(), Some(".username"));

        let m_table = build().try_get_matches_from(["cnb", "pr", "list"]).unwrap();
        assert_eq!(detect_format(&m_table), Format::Table);
    }

    #[test]
    fn top_level_shortcuts_parse_cleanly() {
        let co = Cli::try_parse_from(["cnb", "co", "42", "--dry-run"]).unwrap();
        assert!(matches!(co.command, Commands::Co(_)));

        let lbl = Cli::try_parse_from(["cnb", "label", "list"]).unwrap();
        assert!(matches!(lbl.command, Commands::Label(_)));

        let browse = Cli::try_parse_from(["cnb", "-R", "acme/widget", "browse", "-n"]).unwrap();
        assert_eq!(browse.repo.as_deref(), Some("acme/widget"));
        assert!(matches!(browse.command, Commands::Browse(_)));

        let st = Cli::try_parse_from(["cnb", "status", "--json"]).unwrap();
        assert!(matches!(st.command, Commands::Status(_)));

        let mcp = Cli::try_parse_from(["cnb", "mcp"]).unwrap();
        assert!(matches!(mcp.command, Commands::Mcp(_)));

        for alias in ["workspace", "ws", "cs", "dev", "codespace"] {
            let ws = Cli::try_parse_from(["cnb", alias, "list"]).unwrap();
            assert!(
                matches!(ws.command, Commands::Workspace(_)),
                "alias {alias}"
            );
        }
    }
}
