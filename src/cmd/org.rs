//! Organization (group) commands: `cnb org …`.
//!
//! CNB calls organizations *groups*; the API is a mix of `/user/groups*`
//! (organizations the caller belongs to) and `/{group}…` (a specific one,
//! addressable by its full path such as `cnb` or `cnb/team`). Every command
//! accepts a group path so nested organizations work the same as top-level
//! ones.

use clap::{Args, Subcommand};
use comfy_table::Table;
use serde::Serialize;

use crate::api::model::{Member, Organization, Repository};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output::{num_cell, text_cell};

// ---------------------------------------------------------------------------
// CLI surface
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct OrgArgs {
    #[command(subcommand)]
    pub command: OrgCommand,
}

#[derive(Debug, Subcommand)]
pub enum OrgCommand {
    /// List organizations you belong to
    List(ListArgs),

    /// View organization details
    View(ViewArgs),

    /// Edit organization settings
    Edit(EditArgs),

    /// Delete an organization
    Delete(DeleteArgs),

    /// Manage organization members
    Members(MembersArgs),

    /// Manage organization repositories
    Repos(ReposArgs),

    /// Manage sub-organizations
    #[command(alias = "subgroups")]
    SubGroups(SubGroupsArgs),

    /// Manage artifact registries
    Registries(RegistriesArgs),

    /// Manage packages
    Packages(PackagesArgs),

    /// Manage organization settings
    Settings(SettingsArgs),

    /// Show resource quota and usage
    Quota(QuotaArgs),

    /// Manage missions
    Missions(MissionsArgs),

    /// List users who starred the organization
    Stars(StarsArgs),
}

// ---------------------------------------------------------------------------
// list
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Filter by name
    #[arg(long)]
    pub search: Option<String>,

    /// Filter by your role (Guest, Reporter, Developer, Master, Owner)
    #[arg(long)]
    pub role: Option<String>,

    /// Parent organization whose children to list
    #[arg(long, value_name = "GROUP")]
    pub parent: Option<String>,

    /// Minimum access level (0-40) for --parent queries
    #[arg(long, value_name = "N")]
    pub access: Option<u32>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

// ---------------------------------------------------------------------------
// view / edit / delete
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct ViewArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct EditArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Organization display name / remark
    #[arg(long)]
    pub remark: Option<String>,

    /// Organization description
    #[arg(long)]
    pub description: Option<String>,

    /// Organization homepage
    #[arg(long)]
    pub site: Option<String>,

    /// Contact email
    #[arg(long)]
    pub email: Option<String>,

    /// Bound domain
    #[arg(long)]
    pub domain: Option<String>,

    /// WeChat official account
    #[arg(long)]
    pub wechat_mp: Option<String>,

    /// Repository whose README is shown on the organization page
    #[arg(long, value_name = "REPO")]
    pub readme_repo: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct DeleteArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Skip the confirmation prompt
    #[arg(long, short)]
    pub yes: bool,
}

// ---------------------------------------------------------------------------
// members
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct MembersArgs {
    #[command(subcommand)]
    pub command: MembersCommand,
}

#[derive(Debug, Subcommand)]
pub enum MembersCommand {
    /// List direct members
    List(MembersListArgs),

    /// List members inherited from parent organizations
    Inherited(MembersListArgs),

    /// Add a member
    Add(MemberMutateArgs),

    /// Change a member's role
    Update(MemberMutateArgs),

    /// Remove a direct member
    Remove(MemberRemoveArgs),

    /// Show a member's access level
    Access(MemberAccessArgs),
}

#[derive(Debug, Args)]
pub struct MembersListArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Filter by username or nickname
    #[arg(long)]
    pub search: Option<String>,

    /// Filter by role (Guest, Reporter, Developer, Master, Owner)
    #[arg(long)]
    pub role: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct MemberMutateArgs {
    /// A flag rather than a positional: `username` is required, and clap
    /// rejects an optional positional ordered before a required one.
    #[arg(long, value_name = "GROUP")]
    pub group: Option<String>,

    /// Username to add or update
    #[arg(value_name = "USERNAME")]
    pub username: String,

    /// Access level (Guest, Reporter, Developer, Master, Owner)
    #[arg(long, short = 'r', value_name = "ROLE")]
    pub role: Option<String>,

    /// Mark the member as an outside collaborator
    #[arg(long)]
    pub outside_collaborator: bool,
}

#[derive(Debug, Args)]
pub struct MemberRemoveArgs {
    /// A flag rather than a positional: `username` is required.
    #[arg(long, value_name = "GROUP")]
    pub group: Option<String>,

    /// Username to remove
    #[arg(value_name = "USERNAME")]
    pub username: String,

    /// Skip the confirmation prompt
    #[arg(long, short)]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct MemberAccessArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Username to inspect; omit to use the authenticated user
    #[arg(value_name = "USERNAME")]
    pub username: Option<String>,

    /// Show the union of direct and inherited permissions
    #[arg(long)]
    pub union: bool,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

// ---------------------------------------------------------------------------
// repos / sub-groups / registries
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct ReposArgs {
    #[command(subcommand)]
    pub command: Option<ReposCommand>,
}

#[derive(Debug, Subcommand)]
pub enum ReposCommand {
    /// List repositories visible in the organization
    List(ReposListArgs),
}

#[derive(Debug, Args)]
pub struct ReposListArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Filter by visibility (private, public, secret)
    #[arg(long, value_name = "TYPE")]
    pub visibility: Option<String>,

    /// Filter by repository status (active, archived)
    #[arg(long)]
    pub status: Option<String>,

    /// Filter by feature flags, comma separated (KnowledgeBase, NPC, Skills)
    #[arg(long, value_name = "FLAGS")]
    pub flags: Option<String>,

    /// How to match multiple --flags (intersection, union)
    #[arg(long)]
    pub flags_match: Option<String>,

    /// Sort field (created_at, last_updated_at, stars, slug_path, forks)
    #[arg(long)]
    pub order_by: Option<String>,

    /// Sort descending
    #[arg(long)]
    pub desc: bool,

    /// Sort ascending
    #[arg(long)]
    pub asc: bool,

    /// Include repositories of sub-organizations (all, sub, grand)
    #[arg(long, value_name = "SCOPE")]
    pub scope: Option<String>,

    /// Search by keyword
    #[arg(long)]
    pub search: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct SubGroupsArgs {
    #[command(subcommand)]
    pub command: Option<SubGroupsCommand>,
}

#[derive(Debug, Subcommand)]
pub enum SubGroupsCommand {
    /// List sub-organizations
    List(SubGroupsListArgs),
}

#[derive(Debug, Args)]
pub struct SubGroupsListArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Filter by name
    #[arg(long)]
    pub search: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct RegistriesArgs {
    #[command(subcommand)]
    pub command: Option<RegistriesCommand>,
}

#[derive(Debug, Subcommand)]
pub enum RegistriesCommand {
    /// List artifact registries
    List(RegistriesListArgs),
}

#[derive(Debug, Args)]
pub struct RegistriesListArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Filter by registry type (npm, maven, ohpm)
    #[arg(long, value_name = "TYPE")]
    pub registry_type: Option<String>,

    /// Filter by visibility (private, public)
    #[arg(long, value_name = "TYPE")]
    pub visibility: Option<String>,

    /// Sort field (created_at, name)
    #[arg(long)]
    pub order_by: Option<String>,

    /// Sort descending
    #[arg(long)]
    pub desc: bool,

    /// Sort ascending
    #[arg(long)]
    pub asc: bool,

    /// Include registries of sub-organizations (all, sub, grand)
    #[arg(long, value_name = "SCOPE")]
    pub scope: Option<String>,

    /// Search by keyword
    #[arg(long)]
    pub search: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

// ---------------------------------------------------------------------------
// packages
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct PackagesArgs {
    #[command(subcommand)]
    pub command: PackagesCommand,
}

#[derive(Debug, Subcommand)]
pub enum PackagesCommand {
    /// List packages of a type
    List(PackagesListArgs),

    /// View package details
    View(PackageItemArgs),

    /// Delete a package
    Delete(PackageDeleteArgs),

    /// List package tags
    Tags(PackageTagsArgs),
}

#[derive(Debug, Args)]
pub struct PackagesListArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Package type (docker, helm, dockermodel, maven, npm, ohpm, pypi, nuget, composer, conan, cargo, all)
    #[arg(long, short = 'T', value_name = "TYPE", default_value = "all")]
    pub r#type: String,

    /// Sort order (pull_count, last_push_at, name_ascend, name_descend)
    #[arg(long)]
    pub ordering: Option<String>,

    /// Filter by package name
    #[arg(long)]
    pub name: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct PackageItemArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    ///
    /// A flag rather than a positional: `type` and `name` are required, and
    /// clap rejects an optional positional ordered before a required one.
    #[arg(long, value_name = "GROUP")]
    pub group: Option<String>,

    /// Package type (docker, npm, maven, …)
    #[arg(value_name = "TYPE")]
    pub package_type: String,

    /// Package name
    #[arg(value_name = "NAME")]
    pub name: String,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct PackageDeleteArgs {
    /// A flag rather than a positional: `type` and `name` are required.
    #[arg(long, value_name = "GROUP")]
    pub group: Option<String>,

    /// Package type (docker, npm, maven, …)
    #[arg(value_name = "TYPE")]
    pub package_type: String,

    /// Package name
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Skip the confirmation prompt
    #[arg(long, short)]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct PackageTagsArgs {
    /// A flag rather than a positional: `type` and `name` are required.
    #[arg(long, value_name = "GROUP")]
    pub group: Option<String>,

    /// Package type (docker, npm, maven, …)
    #[arg(value_name = "TYPE")]
    pub package_type: String,

    /// Package name
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Sort order (pull_count, last_push_at)
    #[arg(long)]
    pub ordering: Option<String>,

    /// Filter by tag name
    #[arg(long, value_name = "TAG")]
    pub tag: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

// ---------------------------------------------------------------------------
// settings / quota / missions / stars
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct SettingsArgs {
    #[command(subcommand)]
    pub command: SettingsCommand,
}

#[derive(Debug, Subcommand)]
pub enum SettingsCommand {
    /// Show organization settings
    View(SettingsViewArgs),

    /// Change organization settings
    Edit(SettingsEditArgs),
}

#[derive(Debug, Args)]
pub struct SettingsViewArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct SettingsEditArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Organization protection switch (0 or 1)
    #[arg(long, value_name = "0|1")]
    pub group_protection: Option<i32>,

    /// Hide members from outsiders (0 or 1)
    #[arg(long, value_name = "0|1")]
    pub hide_members: Option<i32>,

    /// Hide sub-organizations from outsiders (0 or 1)
    #[arg(long, value_name = "0|1")]
    pub hide_sub_groups: Option<i32>,

    /// Show watermarks on private repositories (0 or 1)
    #[arg(long, value_name = "0|1")]
    pub show_private_repo_watermark: Option<i32>,

    /// NPC spend limit per MTok, 0 means unlimited
    #[arg(long, value_name = "N")]
    pub npc_price_limit: Option<i64>,

    /// Restrict membership to these verified email suffixes
    #[arg(long, value_name = "SUFFIX", value_delimiter = ',')]
    pub email_verification: Option<Vec<String>>,

    /// Comma separated setting flags, e.g. disable_organization_readme
    #[arg(long, value_name = "VALUES")]
    pub values: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct QuotaArgs {
    #[command(subcommand)]
    pub command: Option<QuotaCommand>,
}

#[derive(Debug, Subcommand)]
pub enum QuotaCommand {
    /// Show monthly quota and usage
    View(QuotaViewArgs),

    /// Show per-repository usage
    Repos(QuotaReposArgs),
}

#[derive(Debug, Args)]
pub struct QuotaViewArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Month to report, `YYYY-MM` (defaults to the current month)
    #[arg(long, value_name = "YYYY-MM")]
    pub month: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct QuotaReposArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Resource type (charge_type_git, charge_type_object, charge_type_ci, …)
    #[arg(long, short = 'T', value_name = "TYPE")]
    pub r#type: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct MissionsArgs {
    #[command(subcommand)]
    pub command: MissionsCommand,
}

#[derive(Debug, Subcommand)]
pub enum MissionsCommand {
    /// List missions
    List(MissionsListArgs),

    /// Create a mission
    Create(MissionsCreateArgs),
}

#[derive(Debug, Args)]
pub struct MissionsListArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Filter by visibility (private, public)
    #[arg(long, value_name = "TYPE")]
    pub visibility: Option<String>,

    /// Sort field (created_at, name)
    #[arg(long)]
    pub order_by: Option<String>,

    /// Sort descending
    #[arg(long)]
    pub desc: bool,

    /// Sort ascending
    #[arg(long)]
    pub asc: bool,

    /// Include missions of sub-organizations (all, sub, grand)
    #[arg(long, value_name = "SCOPE")]
    pub scope: Option<String>,

    /// Search by keyword
    #[arg(long)]
    pub search: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct MissionsCreateArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Mission name
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,

    /// Mission description
    #[arg(long, short = 'd', value_name = "TEXT")]
    pub description: Option<String>,

    /// Visibility (public or private)
    #[arg(long, value_name = "TYPE")]
    pub visibility: Option<String>,

    /// Repositories to associate with the mission; repeatable.
    ///
    /// Not `--repo`: that long name is taken by the global `-R/--repo`, and
    /// clap panics on the collision.
    #[arg(long = "add-repo", value_name = "OWNER/REPO")]
    pub repos: Vec<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct StarsArgs {
    #[command(subcommand)]
    pub command: Option<StarsCommand>,
}

#[derive(Debug, Subcommand)]
pub enum StarsCommand {
    /// List users who starred the organization
    List(StarsListArgs),
}

#[derive(Debug, Args)]
pub struct StarsListArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Show only users you follow (all, followed)
    #[arg(long, value_name = "TYPE", default_value = "all")]
    pub filter_type: String,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

// ---------------------------------------------------------------------------
// dispatch
// ---------------------------------------------------------------------------

pub async fn run(args: &OrgArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        OrgCommand::List(a) => list(a, ctx).await,
        OrgCommand::View(a) => view(a, ctx).await,
        OrgCommand::Edit(a) => edit(a, ctx).await,
        OrgCommand::Delete(a) => delete(a, ctx).await,
        OrgCommand::Members(a) => match &a.command {
            MembersCommand::List(x) => members_list(x, ctx, false).await,
            MembersCommand::Inherited(x) => members_list(x, ctx, true).await,
            MembersCommand::Add(x) => member_add(x, ctx).await,
            MembersCommand::Update(x) => member_update(x, ctx).await,
            MembersCommand::Remove(x) => member_remove(x, ctx).await,
            MembersCommand::Access(x) => member_access(x, ctx).await,
        },
        OrgCommand::Repos(a) => {
            match a
                .command
                .as_ref()
                .unwrap_or(&ReposCommand::List(ReposListArgs::from_group(
                    a.command.as_ref(),
                ))) {
                ReposCommand::List(x) => repos_list(x, ctx).await,
            }
        }
        OrgCommand::SubGroups(a) => match a.command.as_ref().unwrap_or(&SubGroupsCommand::List(
            SubGroupsListArgs::from_group(a.command.as_ref()),
        )) {
            SubGroupsCommand::List(x) => sub_groups_list(x, ctx).await,
        },
        OrgCommand::Registries(a) => match a.command.as_ref().unwrap_or(&RegistriesCommand::List(
            RegistriesListArgs::from_group(a.command.as_ref()),
        )) {
            RegistriesCommand::List(x) => registries_list(x, ctx).await,
        },
        OrgCommand::Packages(a) => match &a.command {
            PackagesCommand::List(x) => packages_list(x, ctx).await,
            PackagesCommand::View(x) => packages_view(x, ctx).await,
            PackagesCommand::Delete(x) => packages_delete(x, ctx).await,
            PackagesCommand::Tags(x) => packages_tags(x, ctx).await,
        },
        OrgCommand::Settings(a) => match &a.command {
            SettingsCommand::View(x) => settings_view(x, ctx).await,
            SettingsCommand::Edit(x) => settings_edit(x, ctx).await,
        },
        OrgCommand::Quota(a) => {
            match a
                .command
                .as_ref()
                .unwrap_or(&QuotaCommand::View(QuotaViewArgs::from_group(
                    a.command.as_ref(),
                ))) {
                QuotaCommand::View(x) => quota_view(x, ctx).await,
                QuotaCommand::Repos(x) => quota_repos(x, ctx).await,
            }
        }
        OrgCommand::Missions(a) => match &a.command {
            MissionsCommand::List(x) => missions_list(x, ctx).await,
            MissionsCommand::Create(x) => missions_create(x, ctx).await,
        },
        OrgCommand::Stars(a) => {
            match a
                .command
                .as_ref()
                .unwrap_or(&StarsCommand::List(StarsListArgs::from_group(
                    a.command.as_ref(),
                ))) {
                StarsCommand::List(x) => stars_list(x, ctx).await,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// path helpers
// ---------------------------------------------------------------------------

/// API prefix for a group: `/{group}` with any leading/trailing slash trimmed.
fn group_base(group: &str) -> String {
    format!("/{}", group.trim().trim_matches('/'))
}

/// `{group}/-/members/alice` → the shared member-id API path.
fn member_path(group: &str, username: &str) -> String {
    format!("{}/-/members/{}", group_base(group), encode(username))
}

/// `{group}/-/packages/docker/nginx`.
fn package_path(group: &str, package_type: &str, name: &str) -> String {
    format!(
        "{}/-/packages/{}/{}",
        group_base(group),
        encode(package_type),
        encode_path(name)
    )
}

/// Percent-encode a single path segment, leaving `/` alone.
fn encode(segment: &str) -> String {
    urlencoding(segment, false)
}

/// Percent-encode a path segment that may itself contain slashes.
///
/// Package names are frequently nested (`@scope/pkg`, `group/artifact`); the
/// slash keeps its meaning as a separator while `?`, `#`, and `%` are escaped.
fn encode_path(segment: &str) -> String {
    urlencoding(segment, true)
}

/// Minimal percent-encoder for a URI path segment.
///
/// Everything RFC 3986 allows in `pchar` survives untouched — unreserved
/// characters, sub-delims, `:` and `@` — so npm scopes (`@scope/pkg`) and
/// Maven coordinates (`group:artifact`) reach the API verbatim. Only the
/// characters that would change the meaning of the URL are escaped: `?`
/// starts a query, `#` a fragment, `%` would corrupt an escape, and `/`
/// separates segments (unless the caller asked to keep it).
fn urlencoding(input: &str, keep_slash: bool) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'.' | b'_' | b'~'        // unreserved
                    | b'!' | b'$' | b'&' | b'\'' // sub-delims
                    | b'(' | b')' | b'*' | b'+'
                    | b',' | b';' | b'=' | b':'
                    | b'@'
            )
            || (keep_slash && byte == b'/');
        if keep {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Resolve the group a command targets, defaulting to the repository owner.
///
/// Commands such as `cnb org view` are most useful when run inside a checkout,
/// so the owner half of the resolved repository is the fallback.
async fn resolve_group(ctx: &Context, group: Option<&str>) -> Result<String> {
    if let Some(g) = group.map(str::trim).filter(|g| !g.is_empty()) {
        return Ok(g.trim_matches('/').to_string());
    }
    let repo = ctx.repo(None).await?;
    Ok(repo.owner)
}

/// Ask before a destructive call; `--yes` skips the prompt.
///
/// Returns `Error::Canceled` when the user declines, so callers can simply
/// `?` the result.
fn confirm_destructive(yes: bool, prompt: &str) -> Result<()> {
    if yes {
        return Ok(());
    }
    match crate::cmd::util::confirm(prompt, false)? {
        Some(true) => Ok(()),
        Some(false) => Err(Error::Canceled),
        None => Err(Error::Canceled),
    }
}

/// `true` when the flag pair leaves the sort order unspecified.
fn sort_desc(desc: bool, asc: bool) -> Option<bool> {
    match (desc, asc) {
        (true, _) => Some(true),
        (false, true) => Some(false),
        (false, false) => None,
    }
}

/// Table/JSON replacement for a missing string, per the "-" rendering rule.
fn dash(value: Option<&String>) -> &str {
    value
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("-")
}

/// Like [`dash`] but for an owned string, without allocating.
fn dash_owned(value: &Option<String>) -> String {
    match value.as_deref().filter(|s| !s.is_empty()) {
        Some(s) => s.to_string(),
        None => "-".to_string(),
    }
}

/// Render an optional count as a right-aligned table cell.
fn count_cell(value: Option<i64>) -> comfy_table::Cell {
    num_cell(value.unwrap_or(0))
}

/// Prefer `path` over `name`: `path` is the full organization path.
fn slug_of(org: &Organization) -> String {
    match org.path.as_deref().filter(|s| !s.is_empty()) {
        Some(p) => p.to_string(),
        None => dash_owned(&org.name),
    }
}

/// Display handle for a member: nickname, else username, else "-".
fn member_login(member: &Member) -> String {
    match member
        .username
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(member.nickname.as_deref().filter(|s| !s.is_empty()))
    {
        Some(login) => login.to_string(),
        None => "-".to_string(),
    }
}

/// Access level arrives as either a string (`Owner`) or a number; both render.
fn access_level(member: &Member) -> String {
    if let Some(value) = &member.access_level {
        match value {
            serde_json::Value::String(s) if !s.is_empty() => return s.clone(),
            serde_json::Value::Number(n) => return n.to_string(),
            _ => {}
        }
    }
    dash_owned(&member.role)
}

// ---------------------------------------------------------------------------
// models local to this module
// ---------------------------------------------------------------------------

/// Entry returned by `GET /{slug}/-/registries`.
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Registry {
    pub id: Option<serde_json::Value>,
    pub name: Option<String>,
    pub path: Option<String>,
    pub description: Option<String>,
    pub kind: Option<String>,
    pub registry_type: Option<String>,
    pub pkg_count: Option<i64>,
    pub used_size: Option<i64>,
    pub visibility_level: Option<String>,
    pub access: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub last_push_time: Option<String>,
}

/// Entry returned by `GET /{slug}/-/missions`.
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Mission {
    pub id: Option<serde_json::Value>,
    pub name: Option<String>,
    pub path: Option<String>,
    pub description: Option<String>,
    pub visibility_level: Option<String>,
    pub access: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

/// Body of `POST /{slug}/-/missions`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct CreateMissionReq {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<String>,
}

/// Mission as echoed back by `POST /{slug}/-/missions` (201, often empty).
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CreatedMission {
    pub id: Option<serde_json::Value>,
    pub name: Option<String>,
    pub slug: Option<String>,
    pub path: Option<String>,
}

/// One `{path, access_level}` pair from the member access-level endpoint.
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MemberAccessLevel {
    pub path: Option<String>,
    pub access_level: Option<String>,
}

/// Union of direct and inherited permissions for the caller.
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AccessLevelUnion {
    pub access_level: Option<String>,
    pub inherit: Option<bool>,
    pub read_privilege: Option<bool>,
    pub write_privilege: Option<bool>,
}

/// One entry of `GET /{slug}/-/charge/quota`.
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct QuotaItem {
    pub total: Option<i64>,
    pub free: Option<i64>,
}

/// `GET /{slug}/-/charge/quota`.
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct VolumeQuota {
    pub ci_in_sec: Option<QuotaItem>,
    pub ci_gpu_in_sec: Option<QuotaItem>,
    pub dev_in_sec: Option<QuotaItem>,
    pub dev_gpu_in_sec: Option<QuotaItem>,
    pub git_in_byte: Option<QuotaItem>,
    pub object_in_byte: Option<QuotaItem>,
    pub credit_in_milli: Option<QuotaItem>,
}

/// `GET /{slug}/-/charge/volume`.
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct VolumeUsed {
    pub ci_in_sec: Option<i64>,
    pub ci_gpu_in_sec: Option<i64>,
    pub dev_in_sec: Option<i64>,
    pub dev_gpu_in_sec: Option<i64>,
    pub git_in_byte: Option<i64>,
    pub object_in_byte: Option<i64>,
    pub credit_in_milli: Option<i64>,
}

/// One row of `GET /{slug}/-/charge/repos-volume`.
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct RepoVolume {
    pub slug: Option<String>,
    pub volume: Option<String>,
    pub resource_type: Option<serde_json::Value>,
    pub is_deleted: Option<bool>,
}

/// Free/used/total triple for one resource, built from quota + usage.
#[derive(Debug, Clone, Serialize)]
pub struct QuotaRow {
    pub resource: &'static str,
    pub used: i64,
    pub total: i64,
    pub free: i64,
}

impl QuotaRow {
    fn new(resource: &'static str, used: Option<i64>, item: Option<&QuotaItem>) -> Self {
        let total = item.and_then(|q| q.total).unwrap_or(0);
        let free = item.and_then(|q| q.free).unwrap_or(0);
        QuotaRow {
            resource,
            used: used.unwrap_or(0),
            total,
            free,
        }
    }
}

/// Settings payload shared by `GET` and `PUT /{slug}/-/settings`.
///
/// `values` is a comma separated flag string on the wire but some responses
/// split it into an array, so both shapes decode.
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct GroupSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_protection: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hide_members: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hide_sub_groups: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_private_repo_watermark: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npc_price_limit: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email_verification: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_values"
    )]
    pub values: Option<String>,
    // Read-only fields the GET response adds. Never sent back on PUT: the
    // server rejects unknown keys, and emitting explicit nulls would ask it
    // to clear settings the user did not mention.
    #[serde(skip_serializing)]
    pub can_show_members: Option<bool>,
    #[serde(skip_serializing)]
    pub can_show_sub_groups: Option<bool>,
    #[serde(skip_serializing)]
    pub can_show_watermark: Option<bool>,
    #[serde(skip_serializing)]
    pub root_group_protection: Option<bool>,
    #[serde(skip_serializing)]
    pub root_npc_price_limit: Option<i64>,
}

/// Accept `values` as either `"a,b"` or `["a","b"]`.
fn de_values<'de, D>(deserializer: D) -> std::result::Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = <serde_json::Value as serde::Deserialize>::deserialize(deserializer)?;
    match value {
        serde_json::Value::Null => Ok(None),
        serde_json::Value::String(s) => Ok(Some(s)),
        serde_json::Value::Array(items) => {
            let parts: Vec<String> = items
                .iter()
                .map(|v| match v {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .collect();
            Ok(Some(parts.join(",")))
        }
        other => Ok(Some(other.to_string())),
    }
}

/// One group of the inherited-member response, flattened for listing.
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct InheritMembers {
    pub inherit_path: Option<String>,
    pub total: Option<i64>,
    #[serde(default)]
    pub users: Vec<InheritMember>,
}

/// Inherited member: a user plus the group it is inherited from.
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct InheritMember {
    pub username: Option<String>,
    pub nickname: Option<String>,
    pub access_level: Option<serde_json::Value>,
    pub role: Option<String>,
    /// Populated by [`flatten_inherited`] so the table can show the source.
    #[serde(skip)]
    pub inherit_path: Option<String>,
}

impl InheritMember {
    fn to_member(&self) -> Member {
        Member {
            username: self.username.clone(),
            nickname: self.nickname.clone(),
            access_level: self.access_level.clone(),
            role: self.role.clone(),
            avatar: None,
        }
    }
}

/// Flatten `GET /{group}/-/inherit-members` into one row per user, carrying
/// the group the membership is inherited from.
fn flatten_inherited(groups: Vec<InheritMembers>) -> Vec<InheritMember> {
    let mut out = Vec::new();
    for group in groups {
        for mut user in group.users {
            if user.inherit_path.is_none() {
                user.inherit_path = group.inherit_path.clone();
            }
            out.push(user);
        }
    }
    out
}

/// `GET /{slug}/-/stars`.
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct StarUsers {
    pub total: Option<i64>,
    pub my_follow_count: Option<i64>,
    #[serde(default)]
    pub users: Vec<StarUser>,
}

/// One user in [`StarUsers`].
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct StarUser {
    pub id: Option<serde_json::Value>,
    pub username: Option<String>,
    pub nickname: Option<String>,
    pub email: Option<String>,
    pub avatar: Option<String>,
    pub is_follow: Option<bool>,
    pub stared_at: Option<String>,
}

/// Body of `POST`/`PUT /{group}/-/members/{username}`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct UpdateMembersRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_outside_collaborator: Option<bool>,
}

/// Body of `PUT /{group}`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct UpdateGroupReq {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remark: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wechat_mp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub readme_repo_path: Option<String>,
}

impl UpdateGroupReq {
    /// `true` when the user asked for at least one change.
    fn is_empty(&self) -> bool {
        self.remark.is_none()
            && self.description.is_none()
            && self.site.is_none()
            && self.email.is_none()
            && self.domain.is_none()
            && self.wechat_mp.is_none()
            && self.readme_repo_path.is_none()
    }
}

/// Artifact returned by `GET /{slug}/-/packages` and the tag endpoints.
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Artifact {
    pub name: Option<String>,
    pub package: Option<String>,
    pub description: Option<String>,
    pub desc: Option<String>,
    pub pull_count: Option<i64>,
    pub recent_pull_count: Option<i64>,
    pub count: Option<i64>,
    pub tag_total: Option<i64>,
    pub updated_at: Option<String>,
    pub last_push_time: Option<String>,
    pub size: Option<i64>,
    pub digest: Option<String>,
    pub status: Option<String>,
    pub address: Option<String>,
    pub package_type: Option<String>,
}

impl Artifact {
    /// `name` on list endpoints, `package` on detail endpoints.
    fn display_name(&self) -> String {
        self.name
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(self.package.as_deref().filter(|s| !s.is_empty()))
            .unwrap_or("-")
            .to_string()
    }

    fn display_description(&self) -> String {
        self.description
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(self.desc.as_deref().filter(|s| !s.is_empty()))
            .unwrap_or("-")
            .to_string()
    }
}

/// `GET /{slug}/-/packages/{type}/{name}`: a map of type → detail, of which
/// only the requested type is populated.
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PackageDetail {
    pub docker: Option<Artifact>,
    pub dockermodel: Option<Artifact>,
    pub helm: Option<Artifact>,
    pub npm: Option<Artifact>,
    pub maven: Option<Artifact>,
    pub ohpm: Option<Artifact>,
    pub pypi: Option<Artifact>,
    pub nuget: Option<Artifact>,
    pub composer: Option<Artifact>,
    pub conan: Option<Artifact>,
    pub cargo: Option<Artifact>,
    pub generic: Option<Artifact>,
}

impl PackageDetail {
    /// Pick the populated variant, falling back to the requested type.
    fn for_type(&self, package_type: &str) -> Option<&Artifact> {
        let by_type: Option<Option<&Artifact>> = match package_type {
            "docker" => Some(self.docker.as_ref()),
            "dockermodel" | "docker-model" => Some(self.dockermodel.as_ref()),
            "helm" => Some(self.helm.as_ref()),
            "npm" => Some(self.npm.as_ref()),
            "maven" => Some(self.maven.as_ref()),
            "ohpm" => Some(self.ohpm.as_ref()),
            "pypi" => Some(self.pypi.as_ref()),
            "nuget" => Some(self.nuget.as_ref()),
            "composer" => Some(self.composer.as_ref()),
            "conan" => Some(self.conan.as_ref()),
            "cargo" => Some(self.cargo.as_ref()),
            "generic" => Some(self.generic.as_ref()),
            _ => None,
        };
        if let Some(Some(artifact)) = by_type {
            return Some(artifact);
        }
        [
            self.docker.as_ref(),
            self.dockermodel.as_ref(),
            self.helm.as_ref(),
            self.npm.as_ref(),
            self.maven.as_ref(),
            self.ohpm.as_ref(),
            self.pypi.as_ref(),
            self.nuget.as_ref(),
            self.composer.as_ref(),
            self.conan.as_ref(),
            self.cargo.as_ref(),
            self.generic.as_ref(),
        ]
        .into_iter()
        .flatten()
        .next()
    }
}

/// `GET /{slug}/-/packages/{type}/{name}/-/tags`: again a type-keyed map.
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PackageTags {
    pub package: Option<String>,
    #[serde(default)]
    pub docker: Vec<Artifact>,
    #[serde(default)]
    pub dockermodel: Vec<Artifact>,
    #[serde(default)]
    pub helm: Vec<Artifact>,
    #[serde(default)]
    pub npm: Vec<Artifact>,
    #[serde(default)]
    pub maven: Vec<Artifact>,
    #[serde(default)]
    pub ohpm: Vec<Artifact>,
    #[serde(default)]
    pub pypi: Vec<Artifact>,
    #[serde(default)]
    pub nuget: Vec<Artifact>,
    #[serde(default)]
    pub composer: Vec<Artifact>,
    #[serde(default)]
    pub conan: Vec<Artifact>,
    #[serde(default)]
    pub cargo: Vec<Artifact>,
    #[serde(default)]
    pub generic: Vec<Artifact>,
}

impl PackageTags {
    /// Tags of the requested type, falling back to whichever list is filled.
    fn tags_for(&self, package_type: &str) -> &[Artifact] {
        let by_type: Option<&[Artifact]> = match package_type {
            "docker" => Some(&self.docker),
            "dockermodel" | "docker-model" => Some(&self.dockermodel),
            "helm" => Some(&self.helm),
            "npm" => Some(&self.npm),
            "maven" => Some(&self.maven),
            "ohpm" => Some(&self.ohpm),
            "pypi" => Some(&self.pypi),
            "nuget" => Some(&self.nuget),
            "composer" => Some(&self.composer),
            "conan" => Some(&self.conan),
            "cargo" => Some(&self.cargo),
            "generic" => Some(&self.generic),
            _ => None,
        };
        if let Some(tags) = by_type.filter(|t| !t.is_empty()) {
            return tags;
        }
        for tags in [
            &self.docker,
            &self.dockermodel,
            &self.helm,
            &self.npm,
            &self.maven,
            &self.ohpm,
            &self.pypi,
            &self.nuget,
            &self.composer,
            &self.conan,
            &self.cargo,
            &self.generic,
        ] {
            if !tags.is_empty() {
                return tags;
            }
        }
        &[]
    }
}

// ---------------------------------------------------------------------------
// list / view / edit / delete
// ---------------------------------------------------------------------------

async fn list(args: &ListArgs, ctx: &Context) -> Result<()> {
    let orgs: Vec<Organization> = if let Some(parent) = &args.parent {
        let parent = parent.trim().trim_matches('/');
        let path = format!("/user/groups/{parent}");
        let query = crate::query! {
            "search" => args.search.as_ref(),
            "access" => args.access,
        };
        fetch_page(ctx, &path, &query, &args.out).await?
    } else {
        let query = crate::query! {
            "search" => args.search.as_ref(),
            "role" => args.role.as_ref(),
        };
        fetch_page(ctx, "/user/groups", &query, &args.out).await?
    };

    crate::cmd::util::emit(
        &ctx.out,
        &orgs,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if orgs.is_empty() {
                ctx.out.line("no organizations found");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    "PATH",
                    "NAME",
                    "MEMBERS",
                    "REPOS",
                    "SUB GROUPS",
                    "ROLE",
                ]);
                for org in &orgs {
                    t.add_row(vec![
                        text_cell(slug_of(org)),
                        text_cell(dash(org.remark.as_ref().or(org.name.as_ref()))),
                        count_cell(org.member_count),
                        count_cell(org.sub_repo_count),
                        count_cell(org.sub_group_count),
                        text_cell(dash(org.access_role.as_ref())),
                    ]);
                }
            });
        },
    )
}

async fn view(args: &ViewArgs, ctx: &Context) -> Result<()> {
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    let org: Organization = ctx.client.get(&group_base(&group), &[]).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &org,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.table(|t: &mut Table| {
                t.add_row(vec![text_cell("path"), text_cell(slug_of(&org))]);
                t.add_row(vec![
                    text_cell("name"),
                    text_cell(dash(org.remark.as_ref().or(org.name.as_ref()))),
                ]);
                t.add_row(vec![
                    text_cell("description"),
                    text_cell(dash(org.description.as_ref())),
                ]);
                t.add_row(vec![text_cell("site"), text_cell(dash(org.site.as_ref()))]);
                t.add_row(vec![
                    text_cell("email"),
                    text_cell(dash(org.email.as_ref())),
                ]);
                t.add_row(vec![
                    text_cell("members"),
                    text_cell(org.member_count.unwrap_or(0).to_string()),
                ]);
                t.add_row(vec![
                    text_cell("repos"),
                    text_cell(org.sub_repo_count.unwrap_or(0).to_string()),
                ]);
                t.add_row(vec![
                    text_cell("sub groups"),
                    text_cell(org.sub_group_count.unwrap_or(0).to_string()),
                ]);
                t.add_row(vec![
                    text_cell("your role"),
                    text_cell(dash(org.access_role.as_ref())),
                ]);
                t.add_row(vec![
                    text_cell("created"),
                    text_cell(crate::time::format_relative(org.created_at.as_deref())),
                ]);
                t.add_row(vec![
                    text_cell("updated"),
                    text_cell(crate::time::format_relative(org.updated_at.as_deref())),
                ]);
                t.add_row(vec![
                    text_cell("url"),
                    text_cell(format!("https://{}/{}", ctx.host(), slug_of(&org))),
                ]);
            });
        },
    )
}

async fn edit(args: &EditArgs, ctx: &Context) -> Result<()> {
    let body = UpdateGroupReq {
        remark: args.remark.clone(),
        description: args.description.clone(),
        site: args.site.clone(),
        email: args.email.clone(),
        domain: args.domain.clone(),
        wechat_mp: args.wechat_mp.clone(),
        readme_repo_path: args.readme_repo.clone(),
    };
    if body.is_empty() {
        return Err(Error::Usage {
            message: "nothing to update: pass at least one of --remark, --description, --site, \
                      --email, --domain, --wechat-mp, --readme-repo"
                .into(),
        });
    }

    let group = resolve_group(ctx, args.group.as_deref()).await?;
    let path = group_base(&group);
    let updated: Organization = ctx.client.put(&path, &body).await?;

    let message = format!("updated organization {group}");
    crate::cmd::util::emit(
        &ctx.out,
        &updated,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.line(message.clone());
        },
    )
}

async fn delete(args: &DeleteArgs, ctx: &Context) -> Result<()> {
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    confirm_destructive(
        args.yes,
        &format!("delete organization {group}? This cannot be undone."),
    )?;
    ctx.client.delete_empty(&group_base(&group)).await?;
    ctx.out.note(format!("deleted organization {group}"));
    Ok(())
}

// ---------------------------------------------------------------------------
// members
// ---------------------------------------------------------------------------

async fn members_list(args: &MembersListArgs, ctx: &Context, inherited: bool) -> Result<()> {
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    let suffix = if inherited {
        "inherit-members"
    } else {
        "members"
    };
    let path = format!("{}/-/{}", group_base(&group), suffix);
    let query = crate::query! {
        "search" => args.search.as_ref(),
        "role" => args.role.as_ref(),
    };

    if inherited {
        let groups: Vec<InheritMembers> = fetch_page(ctx, &path, &query, &args.out).await?;
        let users = flatten_inherited(groups);
        return crate::cmd::util::emit(
            &ctx.out,
            &users,
            &args.out.fields(),
            args.out.template.as_deref(),
            || render_inherited(&ctx.out, &users),
        );
    }

    let members: Vec<Member> = fetch_page(ctx, &path, &query, &args.out).await?;
    crate::cmd::util::emit(
        &ctx.out,
        &members,
        &args.out.fields(),
        args.out.template.as_deref(),
        || render_members(&ctx.out, &members),
    )
}

/// Render a direct-member table.
///
/// `dto.UsersWithAccessLevelInSlug` does carry `join_time`, but the shared
/// [`Member`] model does not, so the table stays to the fields we decode.
fn render_members(out: &crate::output::Output, members: &[Member]) {
    if members.is_empty() {
        out.line("no members found");
        return;
    }
    out.table(|t: &mut Table| {
        t.set_header(vec!["USERNAME", "NICKNAME", "ROLE"]);
        for member in members {
            t.add_row(vec![
                text_cell(member_login(member)),
                text_cell(dash(member.nickname.as_ref())),
                text_cell(access_level(member)),
            ]);
        }
    });
}

/// Render the flattened inherited-member list.
fn render_inherited(out: &crate::output::Output, users: &[InheritMember]) {
    if users.is_empty() {
        out.line("no inherited members found");
        return;
    }
    out.table(|t: &mut Table| {
        t.set_header(vec!["USERNAME", "NICKNAME", "INHERITED FROM", "ROLE"]);
        for user in users {
            t.add_row(vec![
                text_cell(dash(user.username.as_ref())),
                text_cell(dash(user.nickname.as_ref())),
                text_cell(dash(user.inherit_path.as_ref())),
                text_cell(access_level(&user.to_member())),
            ]);
        }
    });
}

async fn member_add(args: &MemberMutateArgs, ctx: &Context) -> Result<()> {
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    let body = UpdateMembersRequest {
        access_level: args.role.clone(),
        is_outside_collaborator: if args.outside_collaborator {
            Some(true)
        } else {
            None
        },
    };
    let path = member_path(&group, &args.username);
    let _: serde_json::Value = ctx.client.post(&path, &body).await?;
    ctx.out.note(format!(
        "added {} to {group}",
        display_role(&args.username, args.role.as_deref())
    ));
    Ok(())
}

async fn member_update(args: &MemberMutateArgs, ctx: &Context) -> Result<()> {
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    if args.role.is_none() && !args.outside_collaborator {
        return Err(Error::Usage {
            message: "nothing to update: pass --role <ROLE> and/or --outside-collaborator".into(),
        });
    }
    let body = UpdateMembersRequest {
        access_level: args.role.clone(),
        is_outside_collaborator: if args.outside_collaborator {
            Some(true)
        } else {
            None
        },
    };
    let path = member_path(&group, &args.username);
    let _: serde_json::Value = ctx.client.put(&path, &body).await?;
    ctx.out.note(format!(
        "updated {} in {group}",
        display_role(&args.username, args.role.as_deref())
    ));
    Ok(())
}

/// `alice` or `alice (Owner)`, for human-readable confirmations.
fn display_role(username: &str, role: Option<&str>) -> String {
    match role.map(str::trim).filter(|r| !r.is_empty()) {
        Some(role) => format!("{username} ({role})"),
        None => username.to_string(),
    }
}

async fn member_remove(args: &MemberRemoveArgs, ctx: &Context) -> Result<()> {
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    confirm_destructive(args.yes, &format!("remove {} from {group}?", args.username))?;
    let path = member_path(&group, &args.username);
    ctx.client.delete_empty(&path).await?;
    ctx.out
        .note(format!("removed {} from {group}", args.username));
    Ok(())
}

async fn member_access(args: &MemberAccessArgs, ctx: &Context) -> Result<()> {
    let group = resolve_group(ctx, args.group.as_deref()).await?;

    if args.union {
        let path = format!("{}/-/members/access-level", group_base(&group));
        let value: AccessLevelUnion = ctx.client.get(&path, &[]).await?;
        return crate::cmd::util::emit(
            &ctx.out,
            &value,
            &args.out.fields(),
            args.out.template.as_deref(),
            || {
                ctx.out.table(|t: &mut Table| {
                    t.set_header(vec!["FIELD", "VALUE"]);
                    t.add_row(vec![
                        text_cell("access level"),
                        text_cell(dash(value.access_level.as_ref())),
                    ]);
                    t.add_row(vec![
                        text_cell("inherited"),
                        text_cell(bool_dash(value.inherit).to_string()),
                    ]);
                    t.add_row(vec![
                        text_cell("read"),
                        text_cell(bool_dash(value.read_privilege).to_string()),
                    ]);
                    t.add_row(vec![
                        text_cell("write"),
                        text_cell(bool_dash(value.write_privilege).to_string()),
                    ]);
                });
            },
        );
    }

    let username = match &args.username {
        Some(name) => name.clone(),
        None => ctx
            .client
            .get::<crate::api::model::Account>("/user", &[])
            .await?
            .login()
            .to_string(),
    };
    let path = format!("{}/access-level", member_path(&group, &username));
    let levels: Vec<MemberAccessLevel> = ctx.client.get(&path, &[]).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &levels,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if levels.is_empty() {
                ctx.out
                    .line(format!("no access level for {username} in {group}"));
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["PATH", "ACCESS LEVEL"]);
                for level in &levels {
                    t.add_row(vec![
                        text_cell(dash(level.path.as_ref())),
                        text_cell(dash(level.access_level.as_ref())),
                    ]);
                }
            });
        },
    )
}

/// Render an optional boolean as `true`/`false`/`-`.
fn bool_dash(value: Option<bool>) -> String {
    match value {
        Some(true) => "true".to_string(),
        Some(false) => "false".to_string(),
        None => "-".to_string(),
    }
}

// ---------------------------------------------------------------------------
// repos / sub-groups / registries
// ---------------------------------------------------------------------------

async fn repos_list(args: &ReposListArgs, ctx: &Context) -> Result<()> {
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    let path = format!("{}/-/repos", group_base(&group));
    let query = crate::query! {
        "filter_type" => args.visibility.as_ref(),
        "status" => args.status.as_ref(),
        "flags" => args.flags.as_ref(),
        "flags_match" => args.flags_match.as_ref(),
        "order_by" => args.order_by.as_ref(),
        "desc" => sort_desc(args.desc, args.asc),
        "descendant" => args.scope.as_ref(),
        "search" => args.search.as_ref(),
    };
    let repos: Vec<Repository> = fetch_page(ctx, &path, &query, &args.out).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &repos,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if repos.is_empty() {
                ctx.out.line("no repositories found");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    "NAME",
                    "DESCRIPTION",
                    "VISIBILITY",
                    "STARS",
                    "UPDATED",
                ]);
                for repo in &repos {
                    t.add_row(vec![
                        text_cell(repo.full_name()),
                        text_cell(dash(repo.description.as_ref())),
                        text_cell(dash(repo.visibility.as_ref())),
                        count_cell(repo.star_count),
                        text_cell(crate::time::format_relative(
                            repo.updated_at.as_deref().or(repo.pushed_at.as_deref()),
                        )),
                    ]);
                }
            });
        },
    )
}

async fn sub_groups_list(args: &SubGroupsListArgs, ctx: &Context) -> Result<()> {
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    let path = format!("{}/-/sub-groups", group_base(&group));
    let query = crate::query! {
        "search" => args.search.as_ref(),
    };
    let orgs: Vec<Organization> = fetch_page(ctx, &path, &query, &args.out).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &orgs,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if orgs.is_empty() {
                ctx.out.line("no sub-organizations found");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["PATH", "NAME", "DESCRIPTION", "MEMBERS", "REPOS"]);
                for org in &orgs {
                    t.add_row(vec![
                        text_cell(slug_of(org)),
                        text_cell(dash(org.remark.as_ref().or(org.name.as_ref()))),
                        text_cell(dash(org.description.as_ref())),
                        count_cell(org.member_count),
                        count_cell(org.sub_repo_count),
                    ]);
                }
            });
        },
    )
}

async fn registries_list(args: &RegistriesListArgs, ctx: &Context) -> Result<()> {
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    let path = format!("{}/-/registries", group_base(&group));
    let query = crate::query! {
        "registry_type" => args.registry_type.as_ref(),
        "filter_type" => args.visibility.as_ref(),
        "order_by" => args.order_by.as_ref(),
        "desc" => sort_desc(args.desc, args.asc),
        "descendant" => args.scope.as_ref(),
        "search" => args.search.as_ref(),
    };
    let registries: Vec<Registry> = fetch_page(ctx, &path, &query, &args.out).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &registries,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if registries.is_empty() {
                ctx.out.line("no registries found");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    "PATH",
                    "NAME",
                    "TYPE",
                    "PACKAGES",
                    "VISIBILITY",
                    "UPDATED",
                ]);
                for registry in &registries {
                    t.add_row(vec![
                        text_cell(dash(
                            registry
                                .path
                                .as_ref()
                                .filter(|s| !s.is_empty())
                                .or(registry.name.as_ref()),
                        )),
                        text_cell(dash(registry.name.as_ref())),
                        text_cell(dash(
                            registry.registry_type.as_ref().or(registry.kind.as_ref()),
                        )),
                        count_cell(registry.pkg_count),
                        text_cell(dash(registry.visibility_level.as_ref())),
                        text_cell(crate::time::format_relative(
                            registry
                                .updated_at
                                .as_deref()
                                .or(registry.last_push_time.as_deref()),
                        )),
                    ]);
                }
            });
        },
    )
}

// ---------------------------------------------------------------------------
// packages
// ---------------------------------------------------------------------------

async fn packages_list(args: &PackagesListArgs, ctx: &Context) -> Result<()> {
    let package_type = normalize_package_type(&args.r#type);
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    let path = format!("{}/-/packages", group_base(&group));
    let query = crate::query! {
        "type" => Some(&package_type),
        "ordering" => args.ordering.as_ref(),
        "name" => args.name.as_ref(),
    };
    let packages: Vec<Artifact> = fetch_page(ctx, &path, &query, &args.out).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &packages,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if packages.is_empty() {
                ctx.out.line("no packages found");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["NAME", "DESCRIPTION", "TAGS", "PULLS", "UPDATED"]);
                for package in &packages {
                    t.add_row(vec![
                        text_cell(package.display_name()),
                        text_cell(package.display_description()),
                        count_cell(package.tag_total.or(package.count)),
                        count_cell(package.pull_count),
                        text_cell(crate::time::format_relative(
                            package
                                .updated_at
                                .as_deref()
                                .or(package.last_push_time.as_deref()),
                        )),
                    ]);
                }
            });
        },
    )
}

/// The API accepts `docker-model` and `dockermodel` interchangeably.
fn normalize_package_type(raw: &str) -> String {
    let trimmed = raw.trim();
    match trimmed {
        "docker-model" | "docker_model" | "dockermodel" => "dockermodel".to_string(),
        other => other.to_string(),
    }
}

async fn packages_view(args: &PackageItemArgs, ctx: &Context) -> Result<()> {
    let package_type = normalize_package_type(&args.package_type);
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    let path = package_path(&group, &package_type, &args.name);
    let detail: PackageDetail = ctx.client.get(&path, &[]).await?;
    let artifact = detail.for_type(&package_type).cloned().unwrap_or_default();

    crate::cmd::util::emit(
        &ctx.out,
        &artifact,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.table(|t: &mut Table| {
                t.add_row(vec![text_cell("name"), text_cell(artifact.display_name())]);
                t.add_row(vec![
                    text_cell("type"),
                    text_cell(if package_type.is_empty() {
                        "-".to_string()
                    } else {
                        package_type.clone()
                    }),
                ]);
                t.add_row(vec![
                    text_cell("description"),
                    text_cell(artifact.display_description()),
                ]);
                t.add_row(vec![
                    text_cell("address"),
                    text_cell(dash(artifact.address.as_ref())),
                ]);
                t.add_row(vec![
                    text_cell("tags"),
                    text_cell(artifact.tag_total.unwrap_or(0).to_string()),
                ]);
                t.add_row(vec![
                    text_cell("pulls"),
                    text_cell(artifact.pull_count.unwrap_or(0).to_string()),
                ]);
                t.add_row(vec![
                    text_cell("recent pulls"),
                    text_cell(artifact.recent_pull_count.unwrap_or(0).to_string()),
                ]);
                t.add_row(vec![
                    text_cell("updated"),
                    text_cell(crate::time::format_relative(
                        artifact
                            .updated_at
                            .as_deref()
                            .or(artifact.last_push_time.as_deref()),
                    )),
                ]);
            });
        },
    )
}

async fn packages_delete(args: &PackageDeleteArgs, ctx: &Context) -> Result<()> {
    let package_type = normalize_package_type(&args.package_type);
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    let label = format!("{package_type}/{}", args.name);
    confirm_destructive(
        args.yes,
        &format!("delete package {label}? This cannot be undone."),
    )?;
    let path = package_path(&group, &package_type, &args.name);
    ctx.client.delete_empty(&path).await?;
    ctx.out.note(format!("deleted package {label}"));
    Ok(())
}

async fn packages_tags(args: &PackageTagsArgs, ctx: &Context) -> Result<()> {
    let package_type = normalize_package_type(&args.package_type);
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    let path = format!("{}/-/tags", package_path(&group, &package_type, &args.name));
    let query = crate::query! {
        "ordering" => args.ordering.as_ref(),
        "tag_name" => args.tag.as_ref(),
    };
    let tags: PackageTags = ctx.client.get(&path, &query).await?;
    let tags = tags.tags_for(&package_type).to_vec();

    crate::cmd::util::emit(
        &ctx.out,
        &tags,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if tags.is_empty() {
                ctx.out.line("no tags found");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["TAG", "SIZE", "PULLS", "DIGEST", "STATUS"]);
                for tag in &tags {
                    t.add_row(vec![
                        text_cell(tag.display_name()),
                        text_cell(human_size(tag.size)),
                        count_cell(tag.pull_count),
                        text_cell(dash(tag.digest.as_ref())),
                        text_cell(dash(tag.status.as_ref())),
                    ]);
                }
            });
        },
    )
}

/// Byte counts in SI units, matching how the web UI renders artifact sizes.
fn human_size(bytes: Option<i64>) -> String {
    let Some(bytes) = bytes else {
        return "-".to_string();
    };
    if bytes < 0 {
        return "-".to_string();
    }
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

// ---------------------------------------------------------------------------
// settings
// ---------------------------------------------------------------------------

async fn settings_view(args: &SettingsViewArgs, ctx: &Context) -> Result<()> {
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    let path = format!("{}/-/settings", group_base(&group));
    let settings: GroupSettings = ctx.client.get(&path, &[]).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &settings,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["SETTING", "VALUE"]);
                t.add_row(vec![
                    text_cell("group protection"),
                    text_cell(bool_dash(settings.group_protection.map(|v| v != 0))),
                ]);
                t.add_row(vec![
                    text_cell("hide members"),
                    text_cell(bool_dash(settings.hide_members.map(|v| v != 0))),
                ]);
                t.add_row(vec![
                    text_cell("hide sub groups"),
                    text_cell(bool_dash(settings.hide_sub_groups.map(|v| v != 0))),
                ]);
                t.add_row(vec![
                    text_cell("private repo watermark"),
                    text_cell(bool_dash(
                        settings.show_private_repo_watermark.map(|v| v != 0),
                    )),
                ]);
                t.add_row(vec![
                    text_cell("npc price limit"),
                    text_cell(match settings.npc_price_limit {
                        Some(0) => "unlimited".to_string(),
                        Some(limit) => limit.to_string(),
                        None => "-".to_string(),
                    }),
                ]);
                t.add_row(vec![
                    text_cell("email verification"),
                    text_cell(match settings.email_verification.as_ref() {
                        Some(list) if !list.is_empty() => list.join(", "),
                        _ => "-".to_string(),
                    }),
                ]);
                t.add_row(vec![
                    text_cell("values"),
                    text_cell(dash(settings.values.as_ref())),
                ]);
            });
        },
    )
}

async fn settings_edit(args: &SettingsEditArgs, ctx: &Context) -> Result<()> {
    let body = GroupSettings {
        group_protection: args.group_protection,
        hide_members: args.hide_members,
        hide_sub_groups: args.hide_sub_groups,
        show_private_repo_watermark: args.show_private_repo_watermark,
        npc_price_limit: args.npc_price_limit,
        email_verification: args.email_verification.clone(),
        values: args.values.clone(),
        ..Default::default()
    };
    if body.group_protection.is_none()
        && body.hide_members.is_none()
        && body.hide_sub_groups.is_none()
        && body.show_private_repo_watermark.is_none()
        && body.npc_price_limit.is_none()
        && body.email_verification.is_none()
        && body.values.is_none()
    {
        return Err(Error::Usage {
            message: "nothing to update: pass at least one setting flag".into(),
        });
    }

    let group = resolve_group(ctx, args.group.as_deref()).await?;
    let path = format!("{}/-/settings", group_base(&group));
    let updated: GroupSettings = ctx.client.put(&path, &body).await?;
    let message = format!("updated settings for {group}");

    crate::cmd::util::emit(
        &ctx.out,
        &updated,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.line(message.clone());
        },
    )
}

// ---------------------------------------------------------------------------
// quota
// ---------------------------------------------------------------------------

async fn quota_view(args: &QuotaViewArgs, ctx: &Context) -> Result<()> {
    if let Some(month) = &args.month {
        validate_month(month)?;
    }
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    let quota: VolumeQuota = ctx
        .client
        .get(&format!("{}/-/charge/quota", group_base(&group)), &[])
        .await?;
    let query = crate::query! { "month" => args.month.as_ref() };
    let used: VolumeUsed = ctx
        .client
        .get(&format!("{}/-/charge/volume", group_base(&group)), &query)
        .await?;

    let rows = vec![
        QuotaRow::new("ci (sec)", used.ci_in_sec, quota.ci_in_sec.as_ref()),
        QuotaRow::new(
            "ci gpu (sec)",
            used.ci_gpu_in_sec,
            quota.ci_gpu_in_sec.as_ref(),
        ),
        QuotaRow::new("dev (sec)", used.dev_in_sec, quota.dev_in_sec.as_ref()),
        QuotaRow::new(
            "dev gpu (sec)",
            used.dev_gpu_in_sec,
            quota.dev_gpu_in_sec.as_ref(),
        ),
        QuotaRow::new("git (bytes)", used.git_in_byte, quota.git_in_byte.as_ref()),
        QuotaRow::new(
            "object (bytes)",
            used.object_in_byte,
            quota.object_in_byte.as_ref(),
        ),
        QuotaRow::new(
            "credit (milli)",
            used.credit_in_milli,
            quota.credit_in_milli.as_ref(),
        ),
    ];

    crate::cmd::util::emit(
        &ctx.out,
        &rows,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["RESOURCE", "USED", "QUOTA", "FREE"]);
                for row in &rows {
                    t.add_row(vec![
                        text_cell(row.resource),
                        num_cell(row.used),
                        num_cell(row.total),
                        num_cell(row.free),
                    ]);
                }
            });
        },
    )
}

/// Reject anything that is not `YYYY-MM` before it hits the API.
fn validate_month(month: &str) -> Result<()> {
    let bytes = month.as_bytes();
    let ok = bytes.len() == 7
        && bytes[4] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..].iter().all(u8::is_ascii_digit)
        && month[5..].parse::<u32>().map(|m| (1..=12).contains(&m)) == Ok(true);
    if ok {
        Ok(())
    } else {
        Err(Error::Usage {
            message: format!("invalid month {month:?}: expected YYYY-MM"),
        })
    }
}

async fn quota_repos(args: &QuotaReposArgs, ctx: &Context) -> Result<()> {
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    let path = format!("{}/-/charge/repos-volume", group_base(&group));
    let query = crate::query! { "type" => args.r#type.as_ref() };
    let volumes: Vec<RepoVolume> = fetch_page(ctx, &path, &query, &args.out).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &volumes,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if volumes.is_empty() {
                ctx.out.line("no usage recorded");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["RESOURCE", "VOLUME", "DELETED"]);
                for volume in &volumes {
                    t.add_row(vec![
                        text_cell(dash(volume.slug.as_ref())),
                        text_cell(dash(volume.volume.as_ref())),
                        text_cell(bool_dash(volume.is_deleted)),
                    ]);
                }
            });
        },
    )
}

// ---------------------------------------------------------------------------
// missions
// ---------------------------------------------------------------------------

async fn missions_list(args: &MissionsListArgs, ctx: &Context) -> Result<()> {
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    let path = format!("{}/-/missions", group_base(&group));
    let query = crate::query! {
        "filter_type" => args.visibility.as_ref(),
        "order_by" => args.order_by.as_ref(),
        "desc" => sort_desc(args.desc, args.asc),
        "descendant" => args.scope.as_ref(),
        "search" => args.search.as_ref(),
    };
    let missions: Vec<Mission> = fetch_page(ctx, &path, &query, &args.out).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &missions,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if missions.is_empty() {
                ctx.out.line("no missions found");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["PATH", "NAME", "DESCRIPTION", "VISIBILITY", "UPDATED"]);
                for mission in &missions {
                    t.add_row(vec![
                        text_cell(dash(
                            mission
                                .path
                                .as_ref()
                                .filter(|s| !s.is_empty())
                                .or(mission.name.as_ref()),
                        )),
                        text_cell(dash(mission.name.as_ref())),
                        text_cell(dash(mission.description.as_ref())),
                        text_cell(dash(mission.visibility_level.as_ref())),
                        text_cell(crate::time::format_relative(
                            mission
                                .updated_at
                                .as_deref()
                                .or(mission.created_at.as_deref()),
                        )),
                    ]);
                }
            });
        },
    )
}

async fn missions_create(args: &MissionsCreateArgs, ctx: &Context) -> Result<()> {
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    let name = args
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(name) = name else {
        return Err(Error::Usage {
            message: "mission name is required: pass --name <NAME>".into(),
        });
    };
    if args.repos.is_empty() {
        return Err(Error::Usage {
            message: "at least one repository is required: pass --add-repo <OWNER/REPO>".into(),
        });
    }
    if let Some(visibility) = &args.visibility {
        validate_visibility(visibility)?;
    }

    let body = CreateMissionReq {
        name: Some(name.to_string()),
        description: args.description.clone(),
        visibility: args.visibility.clone(),
        repos: args.repos.clone(),
    };
    let path = format!("{}/-/missions", group_base(&group));
    // 201 responses may carry no body; a decode failure there is not fatal.
    let created: Option<CreatedMission> = ctx.client.post(&path, &body).await.unwrap_or(None);

    crate::cmd::util::emit(
        &ctx.out,
        &created,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.note(format!("created mission {name} in {group}"));
        },
    )
}

/// Only `public` and `private` are accepted by the create endpoint.
fn validate_visibility(visibility: &str) -> Result<()> {
    match visibility.trim() {
        "public" | "private" => Ok(()),
        other => Err(Error::Usage {
            message: format!("invalid visibility {other:?}: expected public or private"),
        }),
    }
}

// ---------------------------------------------------------------------------
// stars
// ---------------------------------------------------------------------------

async fn stars_list(args: &StarsListArgs, ctx: &Context) -> Result<()> {
    let group = resolve_group(ctx, args.group.as_deref()).await?;
    let filter = normalize_star_filter(&args.filter_type)?;
    let path = format!("{}/-/stars", group_base(&group));
    // `filter_type` is required and the response is an envelope (`{users,
    // total}`) rather than a bare array, so `paginate` cannot be used here:
    // a single page is fetched and sized to the user's `--limit`.
    let limit = args
        .out
        .limit
        .unwrap_or(if args.out.paginate { 100 } else { 30 });
    let query = vec![
        ("filter_type", filter),
        ("page", "1".to_string()),
        ("page_size", limit.max(1).to_string()),
    ];
    let page: StarUsers = ctx.client.get(&path, &query).await?;
    let users = page.users;

    crate::cmd::util::emit(
        &ctx.out,
        &users,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if users.is_empty() {
                ctx.out.line("no users found");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["USERNAME", "NICKNAME", "FOLLOWING", "STARRED"]);
                for user in &users {
                    t.add_row(vec![
                        text_cell(dash(user.username.as_ref())),
                        text_cell(dash(user.nickname.as_ref())),
                        text_cell(bool_dash(user.is_follow)),
                        text_cell(crate::time::format_relative(user.stared_at.as_deref())),
                    ]);
                }
            });
        },
    )
}

/// `GET /{slug}/-/stars` only accepts `all` and `followed`.
fn normalize_star_filter(raw: &str) -> Result<String> {
    match raw.trim() {
        "all" => Ok("all".to_string()),
        "followed" | "follow" | "following" => Ok("followed".to_string()),
        other => Err(Error::Usage {
            message: format!("invalid filter type {other:?}: expected all or followed"),
        }),
    }
}

// ---------------------------------------------------------------------------
// shared fetch
// ---------------------------------------------------------------------------

/// Fetch one page or walk every page, depending on `--paginate`/`--limit`.
async fn fetch_page<T: serde::de::DeserializeOwned>(
    ctx: &Context,
    path: &str,
    query: &[(&str, String)],
    out: &crate::cli::OutputArgs,
) -> Result<Vec<T>> {
    if out.should_paginate() {
        return ctx.client.paginate(path, query, out.limit).await;
    }
    let page_size = out.limit.unwrap_or(30).max(1);
    let mut query = query.to_vec();
    query.push(("page", "1".to_string()));
    query.push(("page_size", page_size.to_string()));
    ctx.client.get(path, &query).await
}

// ---------------------------------------------------------------------------
// convenient defaults so `cnb org repos` behaves like `cnb org repos list`
// ---------------------------------------------------------------------------

impl ReposListArgs {
    fn from_group(_command: Option<&ReposCommand>) -> Self {
        Self {
            group: None,
            visibility: None,
            status: None,
            flags: None,
            flags_match: None,
            order_by: None,
            desc: false,
            asc: false,
            scope: None,
            search: None,
            out: crate::cli::OutputArgs::default(),
        }
    }
}

impl SubGroupsListArgs {
    fn from_group(_command: Option<&SubGroupsCommand>) -> Self {
        Self {
            group: None,
            search: None,
            out: crate::cli::OutputArgs::default(),
        }
    }
}

impl RegistriesListArgs {
    fn from_group(_command: Option<&RegistriesCommand>) -> Self {
        Self {
            group: None,
            registry_type: None,
            visibility: None,
            order_by: None,
            desc: false,
            asc: false,
            scope: None,
            search: None,
            out: crate::cli::OutputArgs::default(),
        }
    }
}

impl QuotaViewArgs {
    fn from_group(_command: Option<&QuotaCommand>) -> Self {
        Self {
            group: None,
            month: None,
            out: crate::cli::OutputArgs::default(),
        }
    }
}

impl StarsListArgs {
    fn from_group(_command: Option<&StarsCommand>) -> Self {
        Self {
            group: None,
            filter_type: "all".to_string(),
            out: crate::cli::OutputArgs::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_base_trims_slashes() {
        assert_eq!(group_base("cnb"), "/cnb");
        assert_eq!(group_base("/cnb/"), "/cnb");
        assert_eq!(group_base("cnb/team"), "/cnb/team");
        assert_eq!(group_base("  cnb  "), "/cnb");
    }

    #[test]
    fn member_path_encodes_username() {
        assert_eq!(member_path("cnb", "alice"), "/cnb/-/members/alice");
        assert_eq!(
            member_path("cnb/team", "al ice"),
            "/cnb/team/-/members/al%20ice"
        );
    }

    #[test]
    fn package_path_keeps_nested_names() {
        assert_eq!(
            package_path("cnb", "npm", "@scope/pkg"),
            "/cnb/-/packages/npm/@scope/pkg"
        );
        assert_eq!(
            package_path("cnb", "maven", "com.example:artifact"),
            "/cnb/-/packages/maven/com.example:artifact"
        );
        // Characters that would change the URL's meaning are escaped.
        assert_eq!(
            package_path("cnb", "npm", "pkg?a=b#c"),
            "/cnb/-/packages/npm/pkg%3Fa=b%23c"
        );
    }

    #[test]
    fn urlencoding_escapes_meaningful_chars() {
        assert_eq!(urlencoding("a?b#c", true), "a%3Fb%23c");
        assert_eq!(urlencoding("100%", false), "100%25");
        assert_eq!(urlencoding("a/b", true), "a/b");
        assert_eq!(urlencoding("a/b", false), "a%2Fb");
        assert_eq!(urlencoding("a-b_c.d~e", false), "a-b_c.d~e");
        // pchar survivors: sub-delims plus `:` and `@`.
        assert_eq!(urlencoding("@scope:pkg", true), "@scope:pkg");
        assert_eq!(urlencoding("a b", false), "a%20b");
    }

    #[test]
    fn validate_month_accepts_only_yyyy_mm() {
        assert!(validate_month("2026-08").is_ok());
        assert!(validate_month("2026-1").is_err());
        assert!(validate_month("2026-13").is_err());
        assert!(validate_month("2026/08").is_err());
        assert!(validate_month("").is_err());
    }

    #[test]
    fn validate_visibility_accepts_public_and_private() {
        assert!(validate_visibility("public").is_ok());
        assert!(validate_visibility("private").is_ok());
        assert!(validate_visibility("secret").is_err());
    }

    #[test]
    fn normalize_star_filter_maps_aliases() {
        assert_eq!(normalize_star_filter("all").unwrap(), "all");
        assert_eq!(normalize_star_filter("following").unwrap(), "followed");
        assert!(normalize_star_filter("other").is_err());
    }

    #[test]
    fn normalize_package_type_collapses_docker_model() {
        assert_eq!(normalize_package_type("docker-model"), "dockermodel");
        assert_eq!(normalize_package_type("dockermodel"), "dockermodel");
        assert_eq!(normalize_package_type("docker"), "docker");
        assert_eq!(normalize_package_type("  npm "), "npm");
    }

    #[test]
    fn sort_desc_prefers_desc_then_asc() {
        assert_eq!(sort_desc(true, false), Some(true));
        assert_eq!(sort_desc(false, true), Some(false));
        assert_eq!(sort_desc(false, false), None);
        // A user passing both gets descending, which is the API default.
        assert_eq!(sort_desc(true, true), Some(true));
    }

    #[test]
    fn missing_fields_render_as_dash() {
        assert_eq!(dash(None), "-");
        assert_eq!(dash(Some(&String::new())), "-");
        assert_eq!(dash(Some(&"x".to_string())), "x");
        assert_eq!(dash_owned(&None), "-");
        assert_eq!(bool_dash(None), "-");
        assert_eq!(bool_dash(Some(true)), "true");
    }

    #[test]
    fn slug_prefers_path_over_name() {
        let org = Organization {
            path: Some("cnb/team".into()),
            name: Some("team".into()),
            ..Default::default()
        };
        assert_eq!(slug_of(&org), "cnb/team");

        let empty = Organization::default();
        assert_eq!(slug_of(&empty), "-");
    }

    #[test]
    fn access_level_reads_string_or_number() {
        let by_name = Member {
            access_level: Some(serde_json::json!("Owner")),
            ..Default::default()
        };
        assert_eq!(access_level(&by_name), "Owner");

        let by_number = Member {
            access_level: Some(serde_json::json!(40)),
            ..Default::default()
        };
        assert_eq!(access_level(&by_number), "40");

        let empty = Member::default();
        assert_eq!(access_level(&empty), "-");
    }

    #[test]
    fn inherited_members_flatten_with_source_path() {
        let groups = vec![InheritMembers {
            inherit_path: Some("cnb".into()),
            total: Some(1),
            users: vec![InheritMember {
                username: Some("alice".into()),
                inherit_path: Some("cnb/team".into()),
                ..Default::default()
            }],
        }];
        let flat = flatten_inherited(groups);
        assert_eq!(flat.len(), 1);
        // An explicit path on the user wins over the group's.
        assert_eq!(flat[0].inherit_path.as_deref(), Some("cnb/team"));

        let without_path = flatten_inherited(vec![InheritMembers {
            inherit_path: Some("cnb".into()),
            total: Some(1),
            users: vec![InheritMember {
                username: Some("bob".into()),
                ..Default::default()
            }],
        }]);
        assert_eq!(without_path[0].inherit_path.as_deref(), Some("cnb"));
    }

    #[test]
    fn package_detail_picks_requested_type_then_any() {
        let detail = PackageDetail {
            npm: Some(Artifact {
                package: Some("pkg".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(detail.for_type("npm").unwrap().display_name(), "pkg");
        // Unknown types fall back to the only populated variant.
        assert!(PackageDetail::default().for_type("npm").is_none());
    }

    #[test]
    fn settings_put_body_excludes_read_only_fields() {
        // Read-only GET fields must never appear in the PUT body, not even as
        // nulls: an explicit null reads as "clear this setting".
        let body = GroupSettings {
            hide_members: Some(1),
            can_show_members: Some(true),
            root_group_protection: Some(false),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"hide_members": 1})
        );
    }

    #[test]
    fn package_tags_pick_requested_type_then_any() {
        let tags = PackageTags {
            docker: vec![Artifact {
                name: Some("v1".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(tags.tags_for("docker").len(), 1);
        assert_eq!(tags.tags_for("helm")[0].display_name(), "v1");
        assert!(PackageTags::default().tags_for("docker").is_empty());
    }

    #[test]
    fn human_size_formats_si_units() {
        assert_eq!(human_size(None), "-");
        assert_eq!(human_size(Some(-1)), "-");
        assert_eq!(human_size(Some(0)), "0 B");
        assert_eq!(human_size(Some(512)), "512 B");
        assert_eq!(human_size(Some(2048)), "2.0 KB");
        assert_eq!(human_size(Some(5 * 1024 * 1024)), "5.0 MB");
    }

    #[test]
    fn quota_rows_combine_used_and_quota() {
        let row = QuotaRow::new(
            "ci (sec)",
            Some(30),
            Some(&QuotaItem {
                total: Some(100),
                free: Some(20),
            }),
        );
        assert_eq!((row.used, row.total, row.free), (30, 100, 20));

        let missing = QuotaRow::new("dev (sec)", None, None);
        assert_eq!((missing.used, missing.total, missing.free), (0, 0, 0));
    }

    #[test]
    fn settings_values_decode_from_string_or_array() {
        let from_string: GroupSettings = serde_json::from_str(r#"{"values":"a,b"}"#).unwrap();
        assert_eq!(from_string.values.as_deref(), Some("a,b"));

        let from_array: GroupSettings = serde_json::from_str(r#"{"values":["a","b"]}"#).unwrap();
        assert_eq!(from_array.values.as_deref(), Some("a,b"));

        let absent: GroupSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(absent.values, None);
    }

    #[test]
    fn update_group_req_knows_when_empty() {
        assert!(UpdateGroupReq::default().is_empty());
        assert!(
            !UpdateGroupReq {
                remark: Some("x".into()),
                ..Default::default()
            }
            .is_empty()
        );
    }

    #[test]
    fn update_group_req_serializes_only_set_fields() {
        let body = UpdateGroupReq {
            description: Some("hi".into()),
            ..Default::default()
        };
        let json = serde_json::to_value(&body).unwrap();
        assert_eq!(json, serde_json::json!({"description": "hi"}));
    }

    #[test]
    fn member_request_omits_unset_optional_fields() {
        let body = UpdateMembersRequest {
            access_level: Some("Developer".into()),
            is_outside_collaborator: None,
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"access_level": "Developer"})
        );
    }

    #[test]
    fn display_role_appends_role_when_present() {
        assert_eq!(display_role("alice", Some("Owner")), "alice (Owner)");
        assert_eq!(display_role("alice", None), "alice");
        assert_eq!(display_role("alice", Some("  ")), "alice");
    }

    #[test]
    fn create_mission_body_omits_empty_lists() {
        let body = CreateMissionReq {
            name: Some("m".into()),
            repos: vec![],
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"name": "m"})
        );
    }
}
