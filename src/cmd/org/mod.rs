//! Organization (group) commands: `cnb org ...`.
//!
//! CNB calls organizations *groups*; the API mixes `/user/groups*` and `/{group}...`
//! so nested organizations work the same as top-level ones.

mod group;
mod members;
mod missions;
mod model;
mod packages;
mod quota;
mod settings;

use clap::{Args, Subcommand};
use serde::de::DeserializeOwned;

use crate::api::model::Organization;
use crate::cli::OutputArgs;
use crate::cmd::util;
use crate::context::Context;
use crate::error::Result;

#[derive(Debug, Args)]
pub struct OrgArgs {
    #[command(subcommand)]
    pub command: OrgCommand,
}

#[derive(Debug, Subcommand)]
pub enum OrgCommand {
    /// List organizations you belong to
    List(group::ListArgs),

    /// View organization details
    View(group::ViewArgs),

    /// Edit organization settings
    Edit(group::EditArgs),

    /// Delete an organization
    Delete(group::DeleteArgs),

    /// Manage organization members
    Members(members::MembersArgs),

    /// Manage organization repositories
    Repos(group::ReposArgs),

    /// Manage sub-organizations
    #[command(alias = "subgroups")]
    SubGroups(group::SubGroupsArgs),

    /// Manage artifact registries
    Registries(group::RegistriesArgs),

    /// Manage packages
    Packages(packages::PackagesArgs),

    /// Manage organization settings
    Settings(settings::SettingsArgs),

    /// Show resource quota and usage
    Quota(quota::QuotaArgs),

    /// Manage missions
    Missions(missions::MissionsArgs),

    /// List users who starred the organization
    Stars(group::StarsArgs),
}

pub async fn run(args: &OrgArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        OrgCommand::List(a) => group::list(a, ctx).await,
        OrgCommand::View(a) => group::view(a, ctx).await,
        OrgCommand::Edit(a) => group::edit(a, ctx).await,
        OrgCommand::Delete(a) => group::delete(a, ctx).await,
        OrgCommand::Members(a) => members::run(a, ctx).await,
        OrgCommand::Repos(a) => match &a.command {
            Some(group::ReposCommand::List(x)) => group::repos_list(x, ctx).await,
            None => group::repos_list(&group::ReposListArgs::default(), ctx).await,
        },
        OrgCommand::SubGroups(a) => match &a.command {
            Some(group::SubGroupsCommand::List(x)) => group::sub_groups_list(x, ctx).await,
            None => group::sub_groups_list(&group::SubGroupsListArgs::default(), ctx).await,
        },
        OrgCommand::Registries(a) => match &a.command {
            Some(group::RegistriesCommand::List(x)) => group::registries_list(x, ctx).await,
            None => group::registries_list(&group::RegistriesListArgs::default(), ctx).await,
        },
        OrgCommand::Packages(a) => packages::run(a, ctx).await,
        OrgCommand::Settings(a) => settings::run(a, ctx).await,
        OrgCommand::Quota(a) => match &a.command {
            Some(quota::QuotaCommand::View(x)) => quota::view(x, ctx).await,
            Some(quota::QuotaCommand::Repos(x)) => quota::repos(x, ctx).await,
            None => quota::view(&quota::QuotaViewArgs::default(), ctx).await,
        },
        OrgCommand::Missions(a) => missions::run(a, ctx).await,
        OrgCommand::Stars(a) => match &a.command {
            Some(group::StarsCommand::List(x)) => group::stars_list(x, ctx).await,
            None => group::stars_list(&group::StarsListArgs::default(), ctx).await,
        },
    }
}

fn group_base(group: &str) -> String {
    format!("/{}", group.trim().trim_matches('/'))
}

async fn resolve_group(ctx: &Context, group: Option<&str>) -> Result<String> {
    if let Some(g) = group.map(str::trim).filter(|g| !g.is_empty()) {
        return Ok(g.trim_matches('/').to_string());
    }
    let repo = ctx.repo(None).await?;

    Ok(repo.owner)
}

async fn fetch_page<T: DeserializeOwned>(
    ctx: &Context,
    path: &str,
    query: &[(&str, String)],
    out: &OutputArgs,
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

fn slug_of(org: &Organization) -> &str {
    util::dash(
        org.path
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or(org.name.as_deref()),
    )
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
    fn slug_prefers_path_over_name() {
        let org = Organization {
            path: Some("cnb/team".into()),
            name: Some("team".into()),
            ..Default::default()
        };
        assert_eq!(slug_of(&org), "cnb/team");
        assert_eq!(slug_of(&Organization::default()), "-");
    }
}
