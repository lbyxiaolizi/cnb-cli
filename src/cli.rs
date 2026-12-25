//! Command-line surface definition mirroring `gh` conventions.

use clap::{ArgMatches, Args, Command, CommandFactory, Parser, Subcommand};

use crate::cmd::{
    ai, api, auth, browse, completion, config_cmd, git_credential, issue, mcp, npc, org, pr,
    release, repo, run, search, status, user, workspace,
};
use crate::config::{self, Config};
use crate::error::Result;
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

/// Shared output flags available on every read command.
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

impl OutputArgs {
    pub fn fields(&self) -> Vec<String> {
        self.json
            .as_ref()
            .map(|v| {
                v.iter()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `--paginate` or an explicit `--limit` both force a full walk.
    pub fn should_paginate(&self) -> bool {
        self.paginate || self.limit.is_some()
    }
}

/// Resolve output format from CLI flags, `CNB_FORMAT`, and `config.yml`
pub fn resolve_format(
    matches: &ArgMatches,
    cfg: &Config,
    env_format: Option<&str>,
) -> Result<Format> {
    if has_flag(matches, "json") || detect_jq(matches).is_some() {
        return Ok(Format::Json);
    }
    if let Some(raw) = env_format.map(str::trim).filter(|s| !s.is_empty()) {
        return config::parse_output_format(raw);
    }
    if let Some(raw) = cfg
        .format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return config::parse_output_format(raw);
    }
    Ok(Format::Auto)
}

/// Extract `--jq` from whichever subcommand level supplied it.
pub fn detect_jq(matches: &ArgMatches) -> Option<String> {
    if let Ok(Some(val)) = matches.try_get_one::<String>("jq") {
        return Some(val.clone());
    }
    matches.subcommand().and_then(|(_, sub)| detect_jq(sub))
}

fn has_flag(matches: &ArgMatches, id: &str) -> bool {
    matches.try_contains_id(id).unwrap_or(false)
        || matches
            .subcommand()
            .is_some_and(|(_, sub)| has_flag(sub, id))
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Authenticate with a CNB host
    Auth(auth::AuthArgs),

    /// Show running cloud workspaces and open issues across repositories
    Status(status::StatusArgs),

    /// Manage cloud-native dev workspaces, images, and compute profiles
    #[command(visible_aliases = ["ws", "cs", "dev"], alias = "codespace")]
    Workspace(workspace::WorkspaceArgs),

    /// Manage repositories
    Repo(repo::RepoArgs),

    /// Manage merge requests
    Pr(pr::PrArgs),

    /// Check out a merge request locally (shortcut for `cnb pr checkout`)
    #[command(name = "co")]
    Co(pr::CheckoutArgs),

    /// Manage issues
    Issue(issue::IssueArgs),

    /// Manage repository labels (shortcut for `cnb repo label`)
    Label(repo::LabelArgs),

    /// Manage releases
    Release(release::ReleaseArgs),

    /// Work with pipelines
    Run(run::RunArgs),

    /// Trigger and inspect CNB AI NPC agents
    Npc(npc::NpcArgs),

    /// Chat with repository AI and audit pipeline AI token usage
    Ai(ai::AiArgs),

    /// Start the native stdio Model Context Protocol (MCP) server
    Mcp(mcp::McpArgs),

    /// Manage organizations
    Org(org::OrgArgs),

    /// Show information about the current user
    User(user::UserArgs),

    /// Search for repositories and organizations
    Search(search::SearchArgs),

    /// View a repository or resource in the browser
    Browse(browse::BrowseArgs),

    /// Make an authenticated API request
    Api(api::ApiArgs),

    /// Current configuration values
    Config(config_cmd::ConfigArgs),

    /// Generate shell completion scripts
    Completion(completion::CompletionArgs),

    /// Helper used by git to provide credentials
    #[command(name = "git-credential", hide = true)]
    GitCredential(git_credential::GitCredentialArgs),
}

/// Build the root Clap command so `--help` and completions stay in sync.
pub fn build() -> Command {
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
        assert_eq!(
            resolve_format(&m, &Config::default(), None).unwrap(),
            Format::Json
        );
        assert_eq!(detect_jq(&m), None);

        let m_jq = build()
            .try_get_matches_from(["cnb", "user", "-q", ".username"])
            .unwrap();
        assert_eq!(
            resolve_format(&m_jq, &Config::default(), None).unwrap(),
            Format::Json
        );
        assert_eq!(detect_jq(&m_jq).as_deref(), Some(".username"));

        let m_api_jq = build()
            .try_get_matches_from(["cnb", "api", "user", "-Q", "a=1", "-q", ".username"])
            .unwrap();
        assert_eq!(
            resolve_format(&m_api_jq, &Config::default(), None).unwrap(),
            Format::Json
        );
        assert_eq!(detect_jq(&m_api_jq).as_deref(), Some(".username"));

        let m_default = build().try_get_matches_from(["cnb", "pr", "list"]).unwrap();
        assert_eq!(
            resolve_format(&m_default, &Config::default(), None).unwrap(),
            Format::Auto
        );
        let json_cfg = Config {
            format: Some("json".into()),
            ..Config::default()
        };
        assert_eq!(
            resolve_format(&m_default, &json_cfg, None).unwrap(),
            Format::Json
        );
        assert_eq!(
            resolve_format(&m_default, &json_cfg, Some("table")).unwrap(),
            Format::Table
        );
        assert_eq!(
            resolve_format(&m_default, &json_cfg, Some("tsv")).unwrap(),
            Format::Tsv
        );
        assert_eq!(
            resolve_format(&m_api_jq, &Config::default(), Some("table")).unwrap(),
            Format::Json
        );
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
