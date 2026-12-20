use std::time::Duration;

use clap::Args;
use rustc_hash::FxHashMap;
use serde_json::Value;

use super::{DEFAULT_WAIT_TIMEOUT_SECS, POLL_INTERVAL_MS};
use crate::api::model::{BuildStage, BuildStatus};
use crate::cli::OutputArgs;
use crate::cmd::run::{self, RunLogs, RunSummary, StageLog};
use crate::cmd::{util, workspace};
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
            let mut text = String::new();
            for entry in &stages {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&format!(
                    "=== {} / {} ({}) ===\n",
                    entry.pipeline, entry.stage, entry.status
                ));
                text.push_str(&entry.log);
                if !text.ends_with('\n') {
                    text.push('\n');
                }
            }
            let _ = util::page_text(&ctx.out, text.trim_end());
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
) -> Result<(RunSummary, Vec<StageLog>)> {
    let status_path = ctx.repo_path(repo_ref, &format!("build/status/{sn}"));
    let status: BuildStatus = ctx.client.get(&status_path, &[]).await?;
    let summary = super::to_run_summary(sn, &status);

    let want_p = workspace::non_empty(wanted_pipeline).map(str::to_lowercase);
    let want_s = workspace::non_empty(wanted_stage).map(str::to_lowercase);

    let mut out = Vec::new();
    for p in &summary.pipelines {
        let p_id = workspace::non_empty(p.id.as_deref());
        let p_name = workspace::non_empty(p.name.as_deref());
        if let Some(ref wp) = want_p {
            let matched = [p_id, p_name]
                .into_iter()
                .flatten()
                .any(|v| v.to_lowercase() == *wp);
            if !matched {
                continue;
            }
        }
        let Some(p_key) = p_id.or(p_name) else {
            continue;
        };
        let p_disp = util::dash(p_name.or(p_id));

        for s in &p.stages {
            let s_id = workspace::non_empty(s.id.as_deref());
            let s_name = workspace::non_empty(s.name.as_deref());
            if let Some(ref ws) = want_s {
                let matched = [s_id, s_name]
                    .into_iter()
                    .flatten()
                    .any(|v| v.to_lowercase() == *ws);
                if !matched {
                    continue;
                }
            }
            let Some(s_key) = s_id.or(s_name) else {
                continue;
            };
            let s_disp = util::dash(s_name.or(s_id));

            let stage_path =
                ctx.repo_path(repo_ref, &format!("build/logs/stage/{sn}/{p_key}/{s_key}"));
            let Ok(detail) = ctx.client.get::<BuildStage>(&stage_path, &[]).await else {
                continue;
            };
            let st = run::normalize_status(
                workspace::non_empty(detail.status.as_deref()).or(s.status.as_deref()),
            );
            let mut log = render_stage_lines(&detail);
            if let Some(err) = detail.error.as_deref().filter(|e| !e.trim().is_empty()) {
                if !log.is_empty() && !log.ends_with('\n') {
                    log.push('\n');
                }
                log.push_str(err.trim_end());
                log.push('\n');
            }
            out.push(StageLog {
                pipeline: p_disp.to_string(),
                stage: s_disp.to_string(),
                status: st,
                log,
            });
        }
    }
    Ok((summary, out))
}

fn render_stage_lines(detail: &BuildStage) -> String {
    let mut lines = Vec::with_capacity(detail.content.len());
    for item in &detail.content {
        match item {
            Value::String(s) => lines.push(s.clone()),
            Value::Object(map) => {
                if let Some(Value::String(s)) = map.get("content").or_else(|| map.get("text")) {
                    lines.push(s.clone());
                } else {
                    lines.push(item.to_string());
                }
            }
            other => lines.push(other.to_string()),
        }
    }
    let mut text = lines.join("\n");
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text
}
