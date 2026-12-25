use clap::{Args, Subcommand};
use comfy_table::Table;

use crate::cli::OutputArgs;
use crate::cmd::org::model::{QuotaRow, RepoVolume, VolumeQuota, VolumeUsed};
use crate::cmd::{org, util};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output;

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

#[derive(Debug, Default, Args)]
pub struct QuotaViewArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Month to report, `YYYY-MM` (defaults to the current month)
    #[arg(long, value_name = "YYYY-MM")]
    pub month: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct QuotaReposArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Resource type (charge_type_git, charge_type_object, charge_type_ci, ...)
    #[arg(long, short = 'T', value_name = "TYPE")]
    pub r#type: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

pub async fn view(args: &QuotaViewArgs, ctx: &Context) -> Result<()> {
    if let Some(month) = &args.month {
        validate_month(month)?;
    }
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    let quota: VolumeQuota = ctx
        .client
        .get(&format!("{}/-/charge/quota", org::group_base(&group)), &[])
        .await?;
    let query = crate::query! { "month" => args.month.as_ref() };
    let used: VolumeUsed = ctx
        .client
        .get(
            &format!("{}/-/charge/volume", org::group_base(&group)),
            &query,
        )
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

    util::emit(
        &ctx.out,
        &rows,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["RESOURCE", "USED", "QUOTA", "FREE"]);
                for row in &rows {
                    t.add_row(vec![
                        output::text_cell(row.resource),
                        output::num_cell(row.used),
                        output::num_cell(row.total),
                        output::num_cell(row.free),
                    ]);
                }
            });
        },
    )
}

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

pub async fn repos(args: &QuotaReposArgs, ctx: &Context) -> Result<()> {
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    let path = format!("{}/-/charge/repos-volume", org::group_base(&group));
    let query = crate::query! { "type" => args.r#type.as_ref() };
    let volumes: Vec<RepoVolume> = org::fetch_page(ctx, &path, &query, &args.out).await?;

    util::emit(
        &ctx.out,
        &volumes,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if volumes.is_empty() {
                ctx.out.note("no usage recorded");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["RESOURCE", "VOLUME", "DELETED"]);
                for volume in &volumes {
                    t.add_row(vec![
                        output::text_cell(util::dash(volume.slug.as_deref())),
                        output::text_cell(util::dash(volume.volume.as_deref())),
                        output::text_cell(util::bool_dash(volume.is_deleted)),
                    ]);
                }
            });
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_month_accepts_only_yyyy_mm() {
        assert!(validate_month("2026-08").is_ok());
        assert!(validate_month("2026-1").is_err());
        assert!(validate_month("2026-13").is_err());
        assert!(validate_month("2026/08").is_err());
        assert!(validate_month("").is_err());
    }
}
