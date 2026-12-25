use std::time::Duration;

use clap::Args;
use rustc_hash::FxHashMap;

use super::{DEFAULT_WAIT_TIMEOUT_SECS, POLL_INTERVAL_MS};
use crate::api::model::BuildStatus;
use crate::cli::OutputArgs;
use crate::cmd::run::{self, LogOptions, RunLogs, RunSummary, StageLog};
use crate::cmd::util;
use crate::context::Context;
use crate::error::Result;
use crate::repo::RepoRef;

#[derive(Debug, Args)]
pub struct LogsArgs {
    /// Workspace build serial number (`SN`); omit to inspect the latest workspace for repo/branch
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Filter by branch when `SN` is omitted
    #[arg(short = 'b', long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Print only logs from this pipeline ID or name
    #[arg(long, value_name = "PIPELINE")]
    pub pipeline: Option<String>,

    /// Print only logs from this stage ID or name
    #[arg(long, value_name = "STAGE")]
    pub stage: Option<String>,

    /// Stream stage logs until startup or pipeline execution completes
    #[arg(short = 'f', long)]
    pub follow: bool,

    #[command(flatten)]
    pub out: OutputArgs,
}

/// Entrypoint for `cnb workspace logs`.
pub async fn run_logs(args: &LogsArgs, ctx: &Context) -> Result<()> {
    let explicit_repo = args
        .repo
        .as_deref()
        .or(ctx.repo_override.as_deref())
        .is_some();
    let (repo_ref, sn, _) = super::resolve_existing_record(
        ctx,
        args.repo.as_deref(),
        args.branch.as_deref(),
        args.sn.as_deref(),
        explicit_repo,
        false,
    )
    .await?;

    if args.follow && !ctx.out.is_json() && args.out.template.is_none() {
        return stream_workspace_logs(ctx, &repo_ref, &sn, args).await;
    }

    if args.follow {
        // In structured output modes, wait until terminal before emitting one document
        let _ =
            super::wait_for_build_terminal(ctx, &repo_ref, &sn, DEFAULT_WAIT_TIMEOUT_SECS).await;
    }

    let (summary, stages) = collect_stage_logs(
        ctx,
        &repo_ref,
        &sn,
        args.pipeline.as_deref(),
        args.stage.as_deref(),
        true,
    )
    .await?;

    let payload = RunLogs {
        sn: sn.clone(),
        status: run::normalize_status(summary.status.as_deref()),
        stages: stages.clone(),
    };

    util::emit(
        &ctx.out,
        &payload,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if stages.is_empty() {
                ctx.out
                    .note(format!("workspace {sn} has not emitted stage logs yet"));
                return;
            }
            let _ = util::page_text(&ctx.out, &run::format_stage_logs(&stages));
        },
    )
}

async fn stream_workspace_logs(
    ctx: &Context,
    repo_ref: &RepoRef,
    sn: &str,
    args: &LogsArgs,
) -> Result<()> {
    let mut printed_offsets: FxHashMap<String, usize> = FxHashMap::default();

    loop {
        let (summary, stages) = collect_stage_logs(
            ctx,
            repo_ref,
            sn,
            args.pipeline.as_deref(),
            args.stage.as_deref(),
            false,
        )
        .await?;

        for entry in &stages {
            let key = format!("{}::{}", entry.pipeline, entry.stage);
            let already = printed_offsets.get(&key).copied().unwrap_or(0);
            if already == 0 && !entry.log.is_empty() {
                println!(
                    "=== {} / {} ({}) ===",
                    entry.pipeline, entry.stage, entry.status
                );
            }
            if entry.log.len() > already {
                let start = entry.log.floor_char_boundary(already);
                print!("{}", &entry.log[start..]);
                if !entry.log.ends_with('\n') {
                    println!();
                }
                printed_offsets.insert(key, entry.log.len());
            }
        }

        let overall = run::normalize_status(summary.status.as_deref());
        if run::is_terminal(Some(&overall)) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
    }
}

async fn collect_stage_logs(
    ctx: &Context,
    repo_ref: &RepoRef,
    sn: &str,
    wanted_pipeline: Option<&str>,
    wanted_stage: Option<&str>,
    allow_fallback: bool,
) -> Result<(RunSummary, Vec<StageLog>)> {
    let enc_sn = util::encode_segment(sn);
    let status_path = ctx.repo_path(repo_ref, &format!("build/status/{enc_sn}"));
    let status: BuildStatus = ctx.client.get(&status_path, &[]).await?;
    let summary = run::summarize(sn, &status);
    let stages = run::collect_run_logs(
        ctx,
        repo_ref,
        sn,
        &summary,
        &LogOptions {
            pipeline: wanted_pipeline,
            stage: wanted_stage,
            allow_fallback,
            ignore_missing_stages: true,
            ..LogOptions::default()
        },
    )
    .await?;
    Ok((summary, stages))
}
