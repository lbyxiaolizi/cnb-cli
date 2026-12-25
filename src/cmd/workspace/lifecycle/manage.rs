use std::io::{self, IsTerminal};

use clap::Args;
use comfy_table::Table;
use serde::Serialize;

use super::ListQuery;
use crate::cli::OutputArgs;
use crate::cmd::workspace::model::{
    WorkspaceDeleteReq, WorkspaceDeleteResult, WorkspaceDetailResult, WorkspaceInfo,
    WorkspaceStopReq, WorkspaceStopResult,
};
use crate::cmd::{run, util, workspace};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::{output, time};

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Filter by repository (`OWNER/REPO`)
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Restrict to the repository of the current working directory
    #[arg(short = 'c', long)]
    pub current_repo: bool,

    /// Filter by Git branch name
    #[arg(short = 'b', long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Filter by status (`running`, `closed`, or `all`)
    #[arg(short = 's', long, value_name = "STATUS")]
    pub status: Option<String>,

    /// Show only running workspaces
    #[arg(long, conflicts_with = "closed")]
    pub running: bool,

    /// Show only closed workspaces
    #[arg(long, conflicts_with = "running")]
    pub closed: bool,

    /// Query start time (`YYYY-MM-DD HH:mm:ssZZ`)
    #[arg(long, value_name = "TIME")]
    pub start: Option<String>,

    /// Query end time (`YYYY-MM-DD HH:mm:ssZZ`)
    #[arg(long, value_name = "TIME")]
    pub end: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct ViewArgs {
    /// Workspace build serial number (`SN`); omit to auto-detect from repo/branch
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Filter by branch when `SN` is omitted
    #[arg(short = 'b', long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Open the workspace entry page or WebIDE in a browser
    #[arg(short = 'w', long)]
    pub web: bool,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct StopArgs {
    /// Workspace build serial number (`SN`); omit to stop the active workspace
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Stop by sub-pipeline ID instead of `SN`
    #[arg(long, value_name = "ID")]
    pub pipeline_id: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Filter by branch when `SN` is omitted
    #[arg(short = 'b', long, value_name = "BRANCH")]
    pub branch: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct DeleteArgs {
    /// Workspace build serial number (`SN`) to delete
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Delete by sub-pipeline ID instead of `SN`
    #[arg(long, value_name = "ID")]
    pub pipeline_id: Option<String>,

    /// Filter by repository (`OWNER/REPO`)
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Filter by branch name
    #[arg(short = 'b', long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Batch-delete closed workspace history records
    #[arg(long)]
    pub closed: bool,

    /// With `--closed`, only delete records older than this many days
    #[arg(long, value_name = "DAYS")]
    pub days: Option<u64>,

    /// Force deletion (required to delete records with un-restored backups or skip prompts)
    #[arg(short = 'f', long)]
    pub force: bool,

    #[command(flatten)]
    pub out: OutputArgs,
}

/// Combined payload emitted by `cnb ws view`.
#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceView {
    #[serde(flatten)]
    pub info: WorkspaceInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<WorkspaceDetailResult>,
}

/// Guard against deleting running workspaces or history holding un-restored backups unless `force` is set.
pub fn check_delete_safety(info: &WorkspaceInfo, force: bool) -> Result<()> {
    if force {
        return Ok(());
    }
    let label = util::dash(info.primary_sn());
    if info.is_running() {
        return Err(Error::Usage {
            message: format!(
                "refusing to delete running workspace {label}; stop it first with `cnb ws stop {label}` or pass `--force`"
            ),
        });
    }
    if info.has_unrestored_backup() {
        return Err(Error::Usage {
            message: format!(
                "refusing to delete workspace {label} ({} on {}): it has un-restored backup data (files: {}, commits: {}, stashes: {}). \
                 Start or rebuild the branch first to restore your uncommitted changes, or pass `--force` to delete permanently",
                util::dash(info.slug.as_deref()),
                util::dash(info.branch.as_deref()),
                info.file_count.unwrap_or(0),
                info.commit_count.unwrap_or(0),
                info.remote_stash_count.unwrap_or(0),
            ),
        });
    }
    Ok(())
}

/// Entrypoint for `cnb workspace list` (`ls`).
pub async fn run_list(args: &ListArgs, ctx: &Context) -> Result<()> {
    let slug_filter = match resolve_slug_filter(ctx, args.repo.as_deref()).await? {
        Some(slug) => Some(slug),
        None if args.current_repo => Some(ctx.repo_with_env(None).await?.slug()),
        None => None,
    };

    let status_filter = if args.running {
        Some("running")
    } else if args.closed {
        Some("closed")
    } else {
        args.status.as_deref()
    };

    let items = super::fetch_workspaces_full(
        ctx,
        ListQuery {
            slug: slug_filter.as_deref(),
            branch: args.branch.as_deref(),
            status: status_filter,
            start: args.start.as_deref(),
            end: args.end.as_deref(),
            limit: args.out.limit,
            paginate_all: args.out.should_paginate(),
        },
    )
    .await?;

    let color = ctx.out.color();
    util::emit(
        &ctx.out,
        &items,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if items.is_empty() {
                ctx.out.note("no workspaces found");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    "SN",
                    "REPOSITORY",
                    "BRANCH",
                    "STATUS",
                    "SSH",
                    "BACKUP",
                    "DURATION",
                    "CREATED",
                ]);
                for w in &items {
                    let st = util::dash(w.status.as_deref());
                    let ssh_str = match w.ssh {
                        Some(true) => "yes",
                        Some(false) => "no",
                        None => "-",
                    };
                    t.add_row(vec![
                        output::text_cell(util::dash(w.primary_sn())),
                        output::text_cell(util::dash(w.slug.as_deref())),
                        output::text_cell(util::dash(w.branch.as_deref())),
                        output::state_cell(st, color),
                        output::text_cell(ssh_str),
                        output::text_cell(describe_backup_cell(w)),
                        output::num_cell(run::format_duration(w.duration)),
                        output::text_cell(time::format_relative(w.create_time.as_deref())),
                    ]);
                }
            });
        },
    )
}

fn describe_backup_cell(w: &WorkspaceInfo) -> String {
    let files = w.file_count.unwrap_or(0);
    let commits = w.commit_count.unwrap_or(0);
    let stashes = w.remote_stash_count.unwrap_or(0);
    if files == 0 && commits == 0 && stashes == 0 {
        return "-".into();
    }
    let state = if w.has_unrestored_backup() {
        "unrestored"
    } else {
        "restored"
    };
    format!("{files}f/{commits}c ({state})")
}

/// Entrypoint for `cnb workspace view` (`info`).
pub async fn run_view(args: &ViewArgs, ctx: &Context) -> Result<()> {
    let explicit_repo =
        workspace::non_empty(args.repo.as_deref().or(ctx.repo_override.as_deref())).is_some();

    let (repo_ref, sn, info_opt) = super::resolve_existing_record(
        ctx,
        args.repo.as_deref(),
        args.branch.as_deref(),
        args.sn.as_deref(),
        explicit_repo,
        false,
    )
    .await?;

    let enc_sn = util::encode_segment(&sn);
    let detail_path = ctx.repo_path(&repo_ref, &format!("workspace/detail/{enc_sn}"));
    let detail = ctx
        .client
        .get::<WorkspaceDetailResult>(&detail_path, &[])
        .await
        .ok()
        .filter(WorkspaceDetailResult::is_ready);

    if args.web {
        let url = detail
            .as_ref()
            .and_then(|d| d.jump_url.as_deref().or(d.webide.as_deref()))
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| ctx.repo_url(&repo_ref, &format!("-/build/logs/{enc_sn}")));
        ctx.print_url(&url);
        return util::open_browser(&ctx.cfg, &url);
    }

    let info = info_opt.unwrap_or_else(|| WorkspaceInfo {
        sn: Some(sn.clone()),
        slug: Some(repo_ref.slug()),
        branch: args.branch.clone(),
        status: Some(if detail.is_some() {
            "running".into()
        } else {
            "unknown".into()
        }),
        ..WorkspaceInfo::default()
    });

    let view = WorkspaceView { info, detail };
    let color = ctx.out.color();

    util::emit(
        &ctx.out,
        &view,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            let st = util::dash(view.info.status.as_deref());
            ctx.out.table(|t: &mut Table| {
                t.add_row(vec![output::text_cell("sn"), output::text_cell(&sn)]);
                t.add_row(vec![
                    output::text_cell("repository"),
                    output::text_cell(repo_ref.slug()),
                ]);
                t.add_row(vec![
                    output::text_cell("branch"),
                    output::text_cell(util::dash(view.info.branch.as_deref())),
                ]);
                t.add_row(vec![
                    output::text_cell("status"),
                    output::state_cell(st, color),
                ]);
                t.add_row(vec![
                    output::text_cell("workspace"),
                    output::text_cell(view.info.workspace.as_deref().unwrap_or("/workspace")),
                ]);
                t.add_row(vec![
                    output::text_cell("duration"),
                    output::text_cell(run::format_duration(view.info.duration)),
                ]);
                t.add_row(vec![
                    output::text_cell("backup"),
                    output::text_cell(describe_backup_cell(&view.info)),
                ]);
                t.add_row(vec![
                    output::text_cell("created"),
                    output::text_cell(time::format_relative(view.info.create_time.as_deref())),
                ]);
                if let Some(d) = &view.detail {
                    if let Some(ssh) = workspace::non_empty(d.ssh.as_deref()) {
                        t.add_row(vec![output::text_cell("ssh"), output::text_cell(ssh)]);
                    }
                    if let Some(webide) = workspace::non_empty(d.webide.as_deref()) {
                        t.add_row(vec![output::text_cell("webide"), output::text_cell(webide)]);
                    }
                    if let Some(jump) = workspace::non_empty(d.jump_url.as_deref()) {
                        t.add_row(vec![
                            output::text_cell("entry_url"),
                            output::text_cell(jump),
                        ]);
                    }
                    let ides = available_ide_names(d);
                    if !ides.is_empty() {
                        t.add_row(vec![
                            output::text_cell("available_ides"),
                            output::text_cell(ides.join(", ")),
                        ]);
                    }
                }
            });
        },
    )
}

fn available_ide_names(d: &WorkspaceDetailResult) -> Vec<String> {
    let pairs: &[(&str, Option<&str>)] = &[
        ("vscode", d.vscode.as_deref()),
        ("vscode-insiders", d.vscode_insiders.as_deref()),
        ("cursor", d.cursor.as_deref()),
        ("windsurf", d.windsurf.as_deref()),
        ("windsurf-next", d.windsurf_next.as_deref()),
        ("zed", d.zed.as_deref()),
        ("antigravity", d.antigravity.as_deref()),
        ("codebuddy", d.codebuddy.as_deref()),
        ("codebuddycn", d.codebuddycn.as_deref()),
        ("codebuddyweb", d.codebuddyweb.as_deref()),
        ("trae", d.trae.as_deref()),
        ("trae-cn", d.trae_cn.as_deref()),
        ("qoder", d.qoder.as_deref()),
        ("webide", d.webide.as_deref()),
    ];
    let mut names: Vec<String> = pairs
        .iter()
        .filter(|(_, val)| workspace::non_empty(*val).is_some())
        .map(|(name, _)| (*name).to_string())
        .collect();
    for jb in d.jetbrains.keys() {
        names.push(format!("jetbrains:{jb}"));
    }
    names
}

/// Entrypoint for `cnb workspace stop`.
pub async fn run_stop(args: &StopArgs, ctx: &Context) -> Result<()> {
    let req = if let Some(pid) = workspace::non_empty(args.pipeline_id.as_deref()) {
        WorkspaceStopReq {
            pipeline_id: Some(pid.to_string()),
            sn: None,
        }
    } else if let Some(sn) = workspace::non_empty(args.sn.as_deref()) {
        WorkspaceStopReq {
            sn: Some(sn.to_string()),
            pipeline_id: None,
        }
    } else {
        let explicit_repo = args
            .repo
            .as_deref()
            .or(ctx.repo_override.as_deref())
            .is_some();
        let (_, sn, _) = super::resolve_existing_record(
            ctx,
            args.repo.as_deref(),
            args.branch.as_deref(),
            None,
            explicit_repo,
            true,
        )
        .await?;
        WorkspaceStopReq {
            sn: Some(sn),
            pipeline_id: None,
        }
    };

    let label = util::dash(req.sn.as_deref().or(req.pipeline_id.as_deref())).to_string();
    let res: WorkspaceStopResult = ctx.client.post("/workspace/stop", &req).await?;

    util::emit(
        &ctx.out,
        &res,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.line(format!(
                "Stopped workspace {}",
                workspace::non_empty(res.sn.as_deref()).unwrap_or(&label)
            ));
            if let Some(msg) = workspace::non_empty(res.message.as_deref()) {
                ctx.out.line(msg);
            }
        },
    )
}

/// Entrypoint for `cnb workspace delete` (`rm`, `remove`).
pub async fn run_delete(args: &DeleteArgs, ctx: &Context) -> Result<()> {
    if args.closed {
        return delete_closed_batch(args, ctx).await;
    }

    let explicit_pid = workspace::non_empty(args.pipeline_id.as_deref());
    let explicit_sn = workspace::non_empty(args.sn.as_deref());

    if explicit_pid.is_none() && explicit_sn.is_none() {
        return Err(Error::Usage {
            message:
                "specify a workspace `SN`, `--pipeline-id <ID>`, or `--closed` for batch cleanup"
                    .into(),
        });
    }

    let slug_filter = resolve_slug_filter(ctx, args.repo.as_deref()).await?;

    let records = super::fetch_workspaces_full(
        ctx,
        ListQuery {
            slug: slug_filter.as_deref(),
            branch: args.branch.as_deref(),
            status: None,
            start: None,
            end: None,
            limit: None,
            paginate_all: true,
        },
    )
    .await?;
    let matched = records.iter().find(|w| {
        (explicit_sn.is_some() && w.sn.as_deref() == explicit_sn)
            || (explicit_sn.is_some() && w.pipeline_id.as_deref() == explicit_sn)
            || (explicit_pid.is_some() && w.pipeline_id.as_deref() == explicit_pid)
    });

    let target_label = util::dash(explicit_sn.or(explicit_pid));
    if let Some(info) = matched {
        check_delete_safety(info, args.force)?;
        if let (true, true, Some(sn)) = (info.is_running(), args.force, info.primary_sn()) {
            let _ = super::stop_workspace_by_sn(ctx, sn).await;
        }
    } else if !args.force && !io::stdin().is_terminal() {
        return Err(Error::Usage {
            message: format!(
                "workspace `{target_label}` was not found in workspace history, so backup state could not be verified; pass `--force` to delete anyway"
            ),
        });
    }

    if !args.force && io::stdin().is_terminal() {
        util::confirm_destructive(
            false,
            &format!("Delete workspace history record {target_label}?"),
        )?;
    }

    let req = WorkspaceDeleteReq {
        pipeline_id: explicit_pid.map(ToOwned::to_owned),
        sn: explicit_sn.map(ToOwned::to_owned),
    };
    let res: WorkspaceDeleteResult = ctx.client.post("/workspace/delete", &req).await?;
    if res.code.unwrap_or(0) != 0 {
        return Err(Error::Api {
            status: 200,
            code: res.code,
            message: res
                .message
                .unwrap_or_else(|| format!("failed to delete workspace {target_label}")),
            url: None,
        });
    }

    util::emit(
        &ctx.out,
        &res,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out
                .line(format!("Deleted workspace record {target_label}"));
        },
    )
}

async fn delete_closed_batch(args: &DeleteArgs, ctx: &Context) -> Result<()> {
    let slug_filter = resolve_slug_filter(ctx, args.repo.as_deref()).await?;

    let closed = super::fetch_workspaces_full(
        ctx,
        ListQuery {
            slug: slug_filter.as_deref(),
            branch: args.branch.as_deref(),
            status: Some("closed"),
            start: None,
            end: None,
            limit: args.out.limit,
            paginate_all: true,
        },
    )
    .await?;

    let now = time::now_secs();
    let min_age_secs = args
        .days
        .map(|d| i64::try_from(d).unwrap_or(i64::MAX).saturating_mul(86_400));

    let mut eligible: Vec<WorkspaceInfo> = Vec::new();
    let mut skipped_backups = 0usize;

    for item in closed {
        if let Some(min_age) = min_age_secs {
            let is_old_enough = item
                .create_time
                .as_deref()
                .and_then(time::parse_rfc3339)
                .is_some_and(|created| now.saturating_sub(created) >= min_age);
            if !is_old_enough {
                continue;
            }
        }
        if item.has_unrestored_backup() && !args.force {
            skipped_backups += 1;
            ctx.out.note(format!(
                "Skipping {} ({} on {}): has un-restored backup files (pass --force to include)",
                util::dash(item.primary_sn()),
                util::dash(item.slug.as_deref()),
                util::dash(item.branch.as_deref()),
            ));
            continue;
        }
        eligible.push(item);
    }

    if eligible.is_empty() {
        let out_val = serde_json::json!({
            "deleted": Vec::<String>::new(),
            "count": 0,
            "skipped_backups": skipped_backups,
        });
        return util::emit(
            &ctx.out,
            &out_val,
            &args.out.fields(),
            args.out.template.as_deref(),
            || {
                ctx.out
                    .note("no closed workspace records matched for deletion");
            },
        );
    }

    // Keep non-TTY scripts without `--force` non-blocking to match single-record delete
    if !args.force && io::stdin().is_terminal() {
        util::confirm_destructive(
            false,
            &format!("Delete {} closed workspace record(s)?", eligible.len()),
        )?;
    }

    let mut deleted_sns: Vec<String> = Vec::new();
    for item in &eligible {
        let req = match workspace::non_empty(item.sn.as_deref()) {
            Some(sn) => WorkspaceDeleteReq {
                sn: Some(sn.to_string()),
                pipeline_id: None,
            },
            None => WorkspaceDeleteReq {
                sn: None,
                pipeline_id: item.pipeline_id.clone(),
            },
        };
        let res: WorkspaceDeleteResult = ctx.client.post("/workspace/delete", &req).await?;
        let label = util::dash_owned(item.primary_sn());
        if res.code.unwrap_or(0) != 0 {
            return Err(Error::Api {
                status: 200,
                code: res.code,
                message: res
                    .message
                    .unwrap_or_else(|| format!("failed to delete workspace {label}")),
                url: None,
            });
        }
        deleted_sns.push(label);
    }

    let summary = serde_json::json!({
        "deleted": deleted_sns,
        "count": deleted_sns.len(),
        "skipped_backups": skipped_backups,
    });
    util::emit(
        &ctx.out,
        &summary,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.line(format!(
                "Deleted {} closed workspace record(s)",
                summary["count"]
            ));
        },
    )
}

async fn resolve_slug_filter(ctx: &Context, repo_flag: Option<&str>) -> Result<Option<String>> {
    match workspace::non_empty(repo_flag.or(ctx.repo_override.as_deref())) {
        Some(r) => Ok(Some(ctx.repo_with_env(Some(r)).await?.slug())),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_delete_protection_blocks_unrestored_and_allows_restored_or_forced() {
        let unrestored = WorkspaceInfo {
            sn: Some("cnb-ws-1".into()),
            slug: Some("org/repo".into()),
            branch: Some("feat/ai".into()),
            status: Some("closed".into()),
            file_count: Some(4),
            restore_id: Some(String::new()),
            ..WorkspaceInfo::default()
        };
        let err = check_delete_safety(&unrestored, false).unwrap_err();
        assert!(err.to_string().contains("un-restored backup"));
        assert!(check_delete_safety(&unrestored, true).is_ok());

        let restored = WorkspaceInfo {
            restore_id: Some("pipe-999".into()),
            ..unrestored.clone()
        };
        assert!(check_delete_safety(&restored, false).is_ok());

        let clean = WorkspaceInfo {
            file_count: Some(0),
            ..unrestored
        };
        assert!(check_delete_safety(&clean, false).is_ok());

        let running = WorkspaceInfo {
            sn: Some("cnb-ws-live".into()),
            status: Some("running".into()),
            ..WorkspaceInfo::default()
        };
        assert!(check_delete_safety(&running, false).is_err());
        assert!(check_delete_safety(&running, true).is_ok());
    }
}
