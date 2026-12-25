use clap::{Args, Subcommand};
use comfy_table::Table;

use crate::cli::OutputArgs;
use crate::cmd::org::model::{CreateMissionRequest, CreatedMission, Mission};
use crate::cmd::{org, util};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::{output, time};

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
    pub out: OutputArgs,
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

    /// Repositories to associate with the mission; repeatable
    // Not `--repo`: collides with the global `-R/--repo`
    #[arg(long = "add-repo", value_name = "OWNER/REPO")]
    pub repos: Vec<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

pub async fn run(args: &MissionsArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        MissionsCommand::List(x) => list(x, ctx).await,
        MissionsCommand::Create(x) => create(x, ctx).await,
    }
}

async fn list(args: &MissionsListArgs, ctx: &Context) -> Result<()> {
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    let path = format!("{}/-/missions", org::group_base(&group));
    let query = crate::query! {
        "filter_type" => args.visibility.as_ref(),
        "order_by" => args.order_by.as_ref(),
        "desc" => util::sort_desc(args.desc, args.asc),
        "descendant" => args.scope.as_ref(),
        "search" => args.search.as_ref(),
    };
    let missions: Vec<Mission> = org::fetch_page(ctx, &path, &query, &args.out).await?;

    util::emit(
        &ctx.out,
        &missions,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if missions.is_empty() {
                ctx.out.note("no missions found");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["PATH", "NAME", "DESCRIPTION", "VISIBILITY", "UPDATED"]);
                for mission in &missions {
                    t.add_row(vec![
                        output::text_cell(util::dash(
                            mission
                                .path
                                .as_deref()
                                .filter(|s| !s.trim().is_empty())
                                .or(mission.name.as_deref()),
                        )),
                        output::text_cell(util::dash(mission.name.as_deref())),
                        output::text_cell(util::dash(mission.description.as_deref())),
                        output::text_cell(util::dash(mission.visibility_level.as_deref())),
                        output::text_cell(time::format_relative(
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

async fn create(args: &MissionsCreateArgs, ctx: &Context) -> Result<()> {
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    let Some(name) = args
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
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

    let body = CreateMissionRequest {
        name: Some(name.to_string()),
        description: args.description.clone(),
        visibility: args.visibility.clone(),
        repos: args.repos.clone(),
    };
    let path = format!("{}/-/missions", org::group_base(&group));
    // 201 responses may omit a body, so decode failures here are ignored
    let created: Option<CreatedMission> = ctx.client.post(&path, &body).await.unwrap_or(None);

    util::emit(
        &ctx.out,
        &created,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.note(format!("created mission {name} in {group}"));
        },
    )
}

fn validate_visibility(visibility: &str) -> Result<()> {
    match visibility.trim() {
        "public" | "private" => Ok(()),
        other => Err(Error::Usage {
            message: format!("invalid visibility {other:?}: expected public or private"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_visibility_accepts_public_and_private() {
        assert!(validate_visibility("public").is_ok());
        assert!(validate_visibility("private").is_ok());
        assert!(validate_visibility("secret").is_err());
    }
}
