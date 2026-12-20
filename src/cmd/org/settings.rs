use clap::{Args, Subcommand};
use comfy_table::Table;

use crate::cli::OutputArgs;
use crate::cmd::org::model::GroupSettings;
use crate::cmd::{org, util};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output;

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
    pub out: OutputArgs,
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
    pub out: OutputArgs,
}

pub async fn run(args: &SettingsArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        SettingsCommand::View(x) => view(x, ctx).await,
        SettingsCommand::Edit(x) => edit(x, ctx).await,
    }
}

async fn view(args: &SettingsViewArgs, ctx: &Context) -> Result<()> {
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    let path = format!("{}/-/settings", org::group_base(&group));
    let settings: GroupSettings = ctx.client.get(&path, &[]).await?;

    util::emit(
        &ctx.out,
        &settings,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["SETTING", "VALUE"]);
                t.add_row(vec![
                    output::text_cell("group protection"),
                    output::text_cell(util::bool_dash(settings.group_protection.map(|v| v != 0))),
                ]);
                t.add_row(vec![
                    output::text_cell("hide members"),
                    output::text_cell(util::bool_dash(settings.hide_members.map(|v| v != 0))),
                ]);
                t.add_row(vec![
                    output::text_cell("hide sub groups"),
                    output::text_cell(util::bool_dash(settings.hide_sub_groups.map(|v| v != 0))),
                ]);
                t.add_row(vec![
                    output::text_cell("private repo watermark"),
                    output::text_cell(util::bool_dash(
                        settings.show_private_repo_watermark.map(|v| v != 0),
                    )),
                ]);
                t.add_row(vec![
                    output::text_cell("npc price limit"),
                    output::text_cell(match settings.npc_price_limit {
                        Some(0) => "unlimited".to_string(),
                        Some(limit) => limit.to_string(),
                        None => "-".to_string(),
                    }),
                ]);
                t.add_row(vec![
                    output::text_cell("email verification"),
                    output::text_cell(match settings.email_verification.as_ref() {
                        Some(list) if !list.is_empty() => list.join(", "),
                        _ => "-".to_string(),
                    }),
                ]);
                t.add_row(vec![
                    output::text_cell("values"),
                    output::text_cell(util::dash(settings.values.as_deref())),
                ]);
            });
        },
    )
}

async fn edit(args: &SettingsEditArgs, ctx: &Context) -> Result<()> {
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
    if !body.has_updates() {
        return Err(Error::Usage {
            message: "nothing to update: pass at least one setting flag".into(),
        });
    }

    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    let path = format!("{}/-/settings", org::group_base(&group));
    let updated: GroupSettings = ctx.client.put(&path, &body).await?;
    let message = format!("updated settings for {group}");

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
