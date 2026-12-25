use clap::{Args, Subcommand};
use comfy_table::Table;

use crate::api::model::{Organization, Repository};
use crate::cli::OutputArgs;
use crate::cmd::org::model::{Registry, StarUsers, UpdateGroupRequest};
use crate::cmd::{org, util};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::{output, time};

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
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct ViewArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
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
    pub out: OutputArgs,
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

#[derive(Debug, Default, Args)]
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
    pub out: OutputArgs,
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

#[derive(Debug, Default, Args)]
pub struct SubGroupsListArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Filter by name
    #[arg(long)]
    pub search: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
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

#[derive(Debug, Default, Args)]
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
    pub out: OutputArgs,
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
    pub out: OutputArgs,
}

impl Default for StarsListArgs {
    fn default() -> Self {
        Self {
            group: None,
            filter_type: "all".to_string(),
            out: OutputArgs::default(),
        }
    }
}

pub async fn list(args: &ListArgs, ctx: &Context) -> Result<()> {
    let orgs: Vec<Organization> = if let Some(parent) = &args.parent {
        let parent = parent.trim().trim_matches('/');
        let path = format!("/user/groups/{parent}");
        let query = crate::query! {
            "search" => args.search.as_ref(),
            "access" => args.access,
        };
        org::fetch_page(ctx, &path, &query, &args.out).await?
    } else {
        let query = crate::query! {
            "search" => args.search.as_ref(),
            "role" => args.role.as_ref(),
        };
        org::fetch_page(ctx, "/user/groups", &query, &args.out).await?
    };

    util::emit(
        &ctx.out,
        &orgs,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if orgs.is_empty() {
                ctx.out.note("no organizations found");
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
                        output::text_cell(org::slug_of(org)),
                        output::text_cell(util::dash(
                            org.remark.as_deref().or(org.name.as_deref()),
                        )),
                        util::count_cell(org.member_count),
                        util::count_cell(org.sub_repo_count),
                        util::count_cell(org.sub_group_count),
                        output::text_cell(util::dash(org.access_role.as_deref())),
                    ]);
                }
            });
        },
    )
}

pub async fn view(args: &ViewArgs, ctx: &Context) -> Result<()> {
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    let org: Organization = ctx.client.get(&org::group_base(&group), &[]).await?;

    util::emit(
        &ctx.out,
        &org,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.table(|t: &mut Table| {
                t.add_row(vec![
                    output::text_cell("path"),
                    output::text_cell(org::slug_of(&org)),
                ]);
                t.add_row(vec![
                    output::text_cell("name"),
                    output::text_cell(util::dash(org.remark.as_deref().or(org.name.as_deref()))),
                ]);
                t.add_row(vec![
                    output::text_cell("description"),
                    output::text_cell(util::dash(org.description.as_deref())),
                ]);
                t.add_row(vec![
                    output::text_cell("site"),
                    output::text_cell(util::dash(org.site.as_deref())),
                ]);
                t.add_row(vec![
                    output::text_cell("email"),
                    output::text_cell(util::dash(org.email.as_deref())),
                ]);
                t.add_row(vec![
                    output::text_cell("members"),
                    output::text_cell(org.member_count.unwrap_or(0).to_string()),
                ]);
                t.add_row(vec![
                    output::text_cell("repos"),
                    output::text_cell(org.sub_repo_count.unwrap_or(0).to_string()),
                ]);
                t.add_row(vec![
                    output::text_cell("sub groups"),
                    output::text_cell(org.sub_group_count.unwrap_or(0).to_string()),
                ]);
                t.add_row(vec![
                    output::text_cell("your role"),
                    output::text_cell(util::dash(org.access_role.as_deref())),
                ]);
                t.add_row(vec![
                    output::text_cell("created"),
                    output::text_cell(time::format_relative(org.created_at.as_deref())),
                ]);
                t.add_row(vec![
                    output::text_cell("updated"),
                    output::text_cell(time::format_relative(org.updated_at.as_deref())),
                ]);
                t.add_row(vec![
                    output::text_cell("url"),
                    output::text_cell(format!("https://{}/{}", ctx.host(), org::slug_of(&org))),
                ]);
            });
        },
    )
}

pub async fn edit(args: &EditArgs, ctx: &Context) -> Result<()> {
    let body = UpdateGroupRequest {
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
            message: "nothing to update: pass at least one of --remark, --description, --site, --email, --domain, --wechat-mp, --readme-repo".into(),
        });
    }

    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    let path = org::group_base(&group);
    let updated: Organization = ctx.client.put(&path, &body).await?;

    let message = format!("updated organization {group}");
    util::emit(
        &ctx.out,
        &updated,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.line(message.clone());
        },
    )
}

pub async fn delete(args: &DeleteArgs, ctx: &Context) -> Result<()> {
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    util::confirm_destructive(
        args.yes,
        &format!("delete organization {group}? This cannot be undone."),
    )?;
    ctx.client.delete_empty(&org::group_base(&group)).await?;
    ctx.out.note(format!("deleted organization {group}"));

    Ok(())
}

pub async fn repos_list(args: &ReposListArgs, ctx: &Context) -> Result<()> {
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    let path = format!("{}/-/repos", org::group_base(&group));
    let query = crate::query! {
        "filter_type" => args.visibility.as_ref(),
        "status" => args.status.as_ref(),
        "flags" => args.flags.as_ref(),
        "flags_match" => args.flags_match.as_ref(),
        "order_by" => args.order_by.as_ref(),
        "desc" => util::sort_desc(args.desc, args.asc),
        "descendant" => args.scope.as_ref(),
        "search" => args.search.as_ref(),
    };
    let repos: Vec<Repository> = org::fetch_page(ctx, &path, &query, &args.out).await?;

    util::emit(
        &ctx.out,
        &repos,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if repos.is_empty() {
                ctx.out.note("no repositories found");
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
                        output::text_cell(repo.full_name()),
                        output::text_cell(util::dash(repo.description.as_deref())),
                        output::text_cell(util::dash(repo.visibility.as_deref())),
                        util::count_cell(repo.star_count),
                        output::text_cell(time::format_relative(
                            repo.updated_at.as_deref().or(repo.pushed_at.as_deref()),
                        )),
                    ]);
                }
            });
        },
    )
}

pub async fn sub_groups_list(args: &SubGroupsListArgs, ctx: &Context) -> Result<()> {
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    let path = format!("{}/-/sub-groups", org::group_base(&group));
    let query = crate::query! {
        "search" => args.search.as_ref(),
    };
    let orgs: Vec<Organization> = org::fetch_page(ctx, &path, &query, &args.out).await?;

    util::emit(
        &ctx.out,
        &orgs,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if orgs.is_empty() {
                ctx.out.note("no sub-organizations found");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["PATH", "NAME", "DESCRIPTION", "MEMBERS", "REPOS"]);
                for org in &orgs {
                    t.add_row(vec![
                        output::text_cell(org::slug_of(org)),
                        output::text_cell(util::dash(
                            org.remark.as_deref().or(org.name.as_deref()),
                        )),
                        output::text_cell(util::dash(org.description.as_deref())),
                        util::count_cell(org.member_count),
                        util::count_cell(org.sub_repo_count),
                    ]);
                }
            });
        },
    )
}

pub async fn registries_list(args: &RegistriesListArgs, ctx: &Context) -> Result<()> {
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    let path = format!("{}/-/registries", org::group_base(&group));
    let query = crate::query! {
        "registry_type" => args.registry_type.as_ref(),
        "filter_type" => args.visibility.as_ref(),
        "order_by" => args.order_by.as_ref(),
        "desc" => util::sort_desc(args.desc, args.asc),
        "descendant" => args.scope.as_ref(),
        "search" => args.search.as_ref(),
    };
    let registries: Vec<Registry> = org::fetch_page(ctx, &path, &query, &args.out).await?;

    util::emit(
        &ctx.out,
        &registries,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if registries.is_empty() {
                ctx.out.note("no registries found");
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
                        output::text_cell(util::dash(
                            registry
                                .path
                                .as_deref()
                                .filter(|s| !s.trim().is_empty())
                                .or(registry.name.as_deref()),
                        )),
                        output::text_cell(util::dash(registry.name.as_deref())),
                        output::text_cell(util::dash(
                            registry
                                .registry_type
                                .as_deref()
                                .or(registry.kind.as_deref()),
                        )),
                        util::count_cell(registry.pkg_count),
                        output::text_cell(util::dash(registry.visibility_level.as_deref())),
                        output::text_cell(time::format_relative(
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

pub async fn stars_list(args: &StarsListArgs, ctx: &Context) -> Result<()> {
    const MAX_STAR_PAGE_SIZE: usize = 100;
    const MAX_STAR_PAGES: usize = 100;

    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    let filter = normalize_star_filter(&args.filter_type)?;
    let path = format!("{}/-/stars", org::group_base(&group));

    let users = if args.out.limit == Some(0) {
        Vec::new()
    } else {
        let walk = args.out.should_paginate();
        let unlimited = args.out.paginate && args.out.limit.is_none();
        let wanted = args.out.limit.unwrap_or(30);
        let page_size = if walk && unlimited {
            MAX_STAR_PAGE_SIZE
        } else {
            wanted.clamp(1, MAX_STAR_PAGE_SIZE)
        };

        let mut acc = Vec::new();
        let mut page_num = 1usize;
        loop {
            let query = vec![
                ("filter_type", filter.clone()),
                ("page", page_num.to_string()),
                ("page_size", page_size.to_string()),
            ];
            let page: StarUsers = ctx.client.get(&path, &query).await?;
            let got = page.users.len();
            let total = page.total.unwrap_or(0).max(0) as usize;
            acc.extend(page.users);

            if !walk {
                acc.truncate(wanted);
                break;
            }
            if !unlimited && acc.len() >= wanted {
                acc.truncate(wanted);
                break;
            }
            if got < page_size || (total > 0 && acc.len() >= total) || page_num >= MAX_STAR_PAGES {
                break;
            }
            page_num += 1;
        }
        acc
    };

    util::emit(
        &ctx.out,
        &users,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if users.is_empty() {
                ctx.out.note("no users found");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["USERNAME", "NICKNAME", "FOLLOWING", "STARRED"]);
                for user in &users {
                    t.add_row(vec![
                        output::text_cell(util::dash(user.username.as_deref())),
                        output::text_cell(util::dash(user.nickname.as_deref())),
                        output::text_cell(util::bool_dash(user.is_follow)),
                        output::text_cell(time::format_relative(user.stared_at.as_deref())),
                    ]);
                }
            });
        },
    )
}

fn normalize_star_filter(raw: &str) -> Result<String> {
    match raw.trim() {
        "all" => Ok("all".to_string()),
        "followed" | "follow" | "following" => Ok("followed".to_string()),
        other => Err(Error::Usage {
            message: format!("invalid filter type {other:?}: expected all or followed"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_star_filter_maps_aliases() {
        assert_eq!(normalize_star_filter("all").unwrap(), "all");
        assert_eq!(normalize_star_filter("following").unwrap(), "followed");
        assert!(normalize_star_filter("other").is_err());
    }
}
