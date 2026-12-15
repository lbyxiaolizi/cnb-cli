//! `cnb npc` — trigger CNB AI NPCs, inspect NPC activity, and search NPC roles.
//!
//! Wraps CNB's NPC OpenAPI surface:
//! * `POST /{repo}/-/npc/start`                — trigger an `api@npc` pipeline run
//! * `GET  /{repo}/-/npc-observability/prs`    — PRs created by NPCs in the repo
//! * `GET  /{repo}/-/npc-observability/commits`— git pushes triggered by NPCs
//! * `GET  /{repo}/-/npc-observability/actions`— `@NPC` invocation audit records
//! * `GET  /search/npc`                        — global semantic search over NPCs

use std::collections::BTreeMap;

use clap::{Args, Subcommand};
use comfy_table::Table;
use serde::{Deserialize, Serialize};

use crate::api::model::{BuildStage, BuildStatus, StartBuild};
use crate::cmd::run::{StageLog, is_terminal, normalize_status, parse_env, parse_pipelines};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output::{num_cell, state_cell, text_cell};
use crate::repo::RepoRef;

/// Default poll interval for `cnb npc run --watch`, in seconds.
const DEFAULT_WATCH_INTERVAL: u64 = 3;
/// Default ceiling for `cnb npc run --watch`, in seconds (2h).
const MAX_WATCH_SECS: u64 = 7200;
/// Default rows fetched for `npc prs|commits|actions`.
const DEFAULT_OBS_LIMIT: usize = 20;
const MAX_OBS_PAGE_SIZE: usize = 100;
const MAX_OBS_PAGES: usize = 100;
/// `GET /search/npc` returns 10 by default and caps at 20.
const DEFAULT_NPC_SEARCH_TOP: i64 = 10;
const MAX_NPC_SEARCH_TOP: i64 = 20;

#[derive(Debug, Clone, Args)]
pub struct NpcArgs {
    #[command(subcommand)]
    pub command: NpcCommand,
}

#[derive(Debug, Clone, Subcommand)]
pub enum NpcCommand {
    /// Trigger an NPC task in a repository (`api@npc`)
    #[command(visible_aliases = ["start", "trigger"])]
    Run(NpcRunArgs),

    /// List pull requests submitted by NPCs in a repository
    Prs(NpcPrsArgs),

    /// List commit pushes created by NPCs in a repository
    Commits(NpcCommitsArgs),

    /// List `@NPC` invocation and dispatch records in a repository
    Actions(NpcActionsArgs),

    /// Search public and custom NPC roles by keyword
    Search(NpcSearchArgs),
}

#[derive(Debug, Clone, Args)]
pub struct NpcRunArgs {
    /// NPC handle (e.g. `@CodeBuddy` or `@group/repo(role)`); `@` is added if omitted
    #[arg(value_name = "NPC")]
    pub npc: String,

    /// Task prompt describing what the NPC should do
    #[arg(short = 'p', long, value_name = "TEXT")]
    pub prompt: Option<String>,

    /// Read the task prompt from a file (`-` for stdin)
    #[arg(short = 'f', long, value_name = "FILE")]
    pub prompt_file: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Target branch to run against (defaults to repository default branch)
    #[arg(short = 'b', long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Target tag to run against (takes precedence over --branch)
    #[arg(long, value_name = "TAG")]
    pub tag: Option<String>,

    /// Target commit SHA to run against (takes precedence over --tag and --branch)
    #[arg(long, value_name = "SHA")]
    pub sha: Option<String>,

    /// Override the NPC pipeline's `npc:go` system prompt
    #[arg(short = 's', long, value_name = "TEXT")]
    pub system_prompt: Option<String>,

    /// Enable write/work mode so the NPC can push branches and open PRs
    #[arg(short = 'w', long)]
    pub work_mode: bool,

    /// Custom build title
    #[arg(short = 'T', long, value_name = "TITLE")]
    pub title: Option<String>,

    /// Pass an environment variable to the NPC build (`KEY=VALUE`, repeatable)
    #[arg(long = "env", value_name = "KEY=VALUE")]
    pub env: Vec<String>,

    /// Wait for the pipeline container to start before the API returns
    #[arg(long)]
    pub sync: bool,

    /// Return immediately with the build SN without waiting for pipeline startup
    #[arg(long, conflicts_with = "sync")]
    pub no_sync: bool,

    /// Poll build status until terminal and print all stage logs
    #[arg(long)]
    pub watch: bool,

    /// Seconds between status polls when `--watch` is set
    #[arg(long, value_name = "SECS", default_value_t = DEFAULT_WATCH_INTERVAL)]
    pub interval: u64,

    /// Maximum seconds to wait when `--watch` is set
    #[arg(long, value_name = "SECS")]
    pub timeout: Option<u64>,

    /// Exit non-zero if `--watch` finishes in a non-success state
    #[arg(long)]
    pub exit_status: bool,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Clone, Args)]
pub struct NpcPrsArgs {
    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Filter by PR state: open, merged, closed, or all
    #[arg(long, value_name = "STATE", value_parser = ["open", "merged", "closed", "all"])]
    pub state: Option<String>,

    /// Filter by NPC role name
    #[arg(long, value_name = "NAME")]
    pub npc_name: Option<String>,

    /// Filter by NPC definition repository slug (`OWNER/REPO`)
    #[arg(long, value_name = "SLUG")]
    pub npc_slug: Option<String>,

    /// Start of query window in ISO8601 format (default: 7 days ago, span <= 90d)
    #[arg(long, value_name = "ISO8601")]
    pub start_time: Option<String>,

    /// End of query window in ISO8601 format
    #[arg(long, value_name = "ISO8601")]
    pub end_time: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Clone, Args)]
pub struct NpcCommitsArgs {
    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Filter by NPC role name
    #[arg(long, value_name = "NAME")]
    pub npc_name: Option<String>,

    /// Filter by NPC definition repository slug (`OWNER/REPO`)
    #[arg(long, value_name = "SLUG")]
    pub npc_slug: Option<String>,

    /// Start of query window in ISO8601 format (default: 7 days ago, span <= 90d)
    #[arg(long, value_name = "ISO8601")]
    pub start_time: Option<String>,

    /// End of query window in ISO8601 format
    #[arg(long, value_name = "ISO8601")]
    pub end_time: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Clone, Args)]
pub struct NpcActionsArgs {
    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Filter by event type (`issue.comment@npc` or `pull_request.comment@npc`)
    #[arg(long, value_name = "EVENT")]
    pub event: Option<String>,

    /// Filter by NPC role name
    #[arg(long, value_name = "NAME")]
    pub npc_name: Option<String>,

    /// Filter by NPC definition repository slug (`OWNER/REPO`)
    #[arg(long, value_name = "SLUG")]
    pub npc_slug: Option<String>,

    /// Filter by comment author username
    #[arg(long, value_name = "USER")]
    pub trigger_user: Option<String>,

    /// Start of query window in ISO8601 format (default: 7 days ago, span <= 90d)
    #[arg(long, value_name = "ISO8601")]
    pub start_time: Option<String>,

    /// End of query window in ISO8601 format
    #[arg(long, value_name = "ISO8601")]
    pub end_time: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Clone, Args)]
pub struct NpcSearchArgs {
    /// Search keyword or semantic description
    #[arg(value_name = "QUERY")]
    pub query: String,

    /// Maximum number of results to return (1-20, default 10)
    #[arg(long, value_name = "N")]
    pub top: Option<i64>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

// ---------------------------------------------------------------------------
// Wire & output models
// ---------------------------------------------------------------------------

/// Request body for `POST /{repo}/-/npc/start` (`dto.StartNpcReq`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StartNpcReq {
    pub npc: String,
    #[serde(rename = "userPrompt")]
    pub user_prompt: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(rename = "systemPrompt", skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    #[serde(rename = "workMode", skip_serializing_if = "Option::is_none")]
    pub work_mode: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

/// Output emitted by `cnb npc run` (extends `dto.BuildResult` with resolved URL and optional watched logs).
#[derive(Debug, Clone, Serialize)]
pub struct NpcRunOutput {
    pub npc: String,
    pub sn: String,
    #[serde(rename = "buildLogUrl")]
    pub build_log_url: String,
    pub url: String,
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(rename = "workMode")]
    pub work_mode: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stages: Vec<StageLog>,
}

/// Paginated wrapper for `npc-observability/{prs,commits,actions}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct NpcObservabilityPage<T> {
    #[serde(default = "Vec::new")]
    pub items: Vec<T>,
    #[serde(default)]
    pub page: Option<i64>,
    #[serde(default)]
    pub page_size: Option<i64>,
    #[serde(default)]
    pub total: Option<i64>,
}

/// One row from `GET /{repo}/-/npc-observability/prs` (`dto.NpcPrRow`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NpcPrRow {
    pub iid: Option<i64>,
    pub state: Option<String>,
    pub npc_name: Option<String>,
    pub npc_slug: Option<String>,
    pub npc_sha: Option<String>,
    pub npc_avatar: Option<String>,
    pub sn: Option<String>,
    pub pipeline_id: Option<String>,
    pub sha: Option<String>,
    pub slug: Option<String>,
    pub visibility: Option<String>,
    pub create_time: Option<String>,
    pub update_time: Option<String>,
}

impl NpcPrRow {
    pub fn npc_label(&self) -> String {
        format_npc_actor(self.npc_name.as_deref(), self.npc_slug.as_deref())
    }
}

/// One row from `GET /{repo}/-/npc-observability/commits` (`dto.NpcCommitRow`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NpcCommitRow {
    #[serde(rename = "ref")]
    pub ref_name: Option<String>,
    pub sha: Option<String>,
    pub before_sha: Option<String>,
    pub commits_count: Option<i64>,
    pub npc_name: Option<String>,
    pub npc_slug: Option<String>,
    pub npc_sha: Option<String>,
    pub npc_avatar: Option<String>,
    pub sn: Option<String>,
    pub pipeline_id: Option<String>,
    pub slug: Option<String>,
    pub visibility: Option<String>,
    pub create_time: Option<String>,
}

impl NpcCommitRow {
    pub fn npc_label(&self) -> String {
        format_npc_actor(self.npc_name.as_deref(), self.npc_slug.as_deref())
    }
}

/// One row from `GET /{repo}/-/npc-observability/actions` (`dto.NpcActionRow`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NpcActionRow {
    pub status: Option<i64>,
    pub event: Option<String>,
    pub iid: Option<i64>,
    pub npc_name: Option<String>,
    pub npc_slug: Option<String>,
    pub npc_sha: Option<String>,
    pub npc_avatar: Option<String>,
    pub parent_npc_name: Option<String>,
    pub sn: Option<String>,
    pub sha: Option<String>,
    pub slug: Option<String>,
    pub trigger_user_id: Option<String>,
    pub trigger_username: Option<String>,
    pub trigger_user_is_npc: Option<i64>,
    pub work_mode: Option<i64>,
    pub ignore_code: Option<String>,
    pub ignore_reason: Option<String>,
    pub dispatch_error: Option<String>,
    pub visibility: Option<String>,
    pub create_time: Option<String>,
}

impl NpcActionRow {
    pub fn npc_label(&self) -> String {
        format_npc_actor(self.npc_name.as_deref(), self.npc_slug.as_deref())
    }

    pub fn status_label(&self) -> &'static str {
        match self.status {
            Some(0) => "dispatched",
            Some(1) => "ignored",
            Some(2) => "failed",
            _ => "unknown",
        }
    }

    pub fn state_color_key(&self) -> &'static str {
        match self.status {
            Some(0) => "success",
            Some(1) => "skipped",
            Some(2) => "error",
            _ => "unknown",
        }
    }
}

/// One hit from `GET /search/npc` (`dto.SearchNpcRes`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NpcSearchHit {
    pub name: Option<String>,
    pub slug: Option<String>,
    pub slogan: Option<String>,
    pub avatar: Option<String>,
    pub score: Option<f64>,
    pub built_count: Option<i64>,
    pub pull_request_created_count: Option<i64>,
    pub pull_request_merged_count: Option<i64>,
}

// ---------------------------------------------------------------------------
// Entrypoint
// ---------------------------------------------------------------------------

pub async fn run(args: &NpcArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        NpcCommand::Run(a) => run_npc(a, ctx).await,
        NpcCommand::Prs(a) => list_prs(a, ctx).await,
        NpcCommand::Commits(a) => list_commits(a, ctx).await,
        NpcCommand::Actions(a) => list_actions(a, ctx).await,
        NpcCommand::Search(a) => search_npc(a, ctx).await,
    }
}

// ---------------------------------------------------------------------------
// `cnb npc run`
// ---------------------------------------------------------------------------

async fn run_npc(args: &NpcRunArgs, ctx: &Context) -> Result<()> {
    let npc = normalize_npc_handle(&args.npc)?;
    let prompt = resolve_prompt(args.prompt.clone(), args.prompt_file.clone(), &ctx.cfg)?;
    let env = parse_env(&args.env)?;
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;

    let req = build_start_npc_req(args, npc.clone(), prompt, env);
    let start_path = ctx.repo_path(&repo, "npc/start");
    let triggered: StartBuild = ctx.client.post(&start_path, &req).await?;

    if triggered.success == Some(false) {
        return Err(Error::Api {
            status: 0,
            code: None,
            message: triggered
                .message
                .clone()
                .unwrap_or_else(|| format!("failed to start NPC {npc} in {}", repo.slug())),
            url: None,
        });
    }

    let sn = clean_opt(triggered.sn.as_deref()).unwrap_or_else(|| "-".to_string());
    let url = clean_opt(triggered.build_log_url.as_deref())
        .unwrap_or_else(|| ctx.repo_url(&repo, &format!("-/build/logs/{sn}")));

    let mut watched_status: Option<String> = None;
    let mut watched_stages: Vec<StageLog> = Vec::new();

    if args.watch && sn != "-" {
        ctx.out.note(format!(
            "Triggered {npc} run {sn} on {repo} ({url}); watching build..."
        ));
        let (final_status, stages) = watch_and_collect_logs(
            ctx,
            &repo,
            &sn,
            args.interval.clamp(1, 3600),
            args.timeout.unwrap_or(MAX_WATCH_SECS),
        )
        .await?;
        watched_status = Some(final_status);
        watched_stages = stages;
    }

    let output = NpcRunOutput {
        npc: npc.clone(),
        sn: sn.clone(),
        build_log_url: url.clone(),
        url: url.clone(),
        success: triggered.success.unwrap_or(true),
        message: clean_opt(triggered.message.as_deref()),
        work_mode: args.work_mode,
        status: watched_status.clone(),
        stages: watched_stages.clone(),
    };

    let target_desc = describe_target(&req);
    let fields = args.out.fields();
    let template = args.out.template.as_deref();

    crate::cmd::util::emit(&ctx.out, &output, &fields, template, || {
        let mode_tag = if args.work_mode { " [work-mode]" } else { "" };
        if let Some(ref st) = watched_status {
            ctx.out.line(format!(
                "NPC {npc} run {sn} on {repo}{target_desc}{mode_tag} · {st}"
            ));
        } else {
            ctx.out.line(format!(
                "Triggered {npc} run {sn} on {repo}{target_desc}{mode_tag}"
            ));
        }
        if let Some(msg) = output.message.as_deref() {
            ctx.out.line(msg);
        }
        ctx.out.line(&url);

        if !watched_stages.is_empty() {
            ctx.out.blank();
            for entry in &watched_stages {
                ctx.out.line(format!(
                    "=== {} / {} ({}) ===",
                    entry.pipeline, entry.stage, entry.status
                ));
                let trimmed = entry.log.trim_end_matches('\n');
                if !trimmed.is_empty() {
                    ctx.out.line(trimmed);
                }
            }
        }
    })?;

    if args.watch && args.exit_status {
        if let Some(st) = watched_status.as_deref() {
            if st != "success" {
                return Err(Error::Api {
                    status: 0,
                    code: None,
                    message: format!("NPC run {sn} finished with status {st}"),
                    url: Some(url),
                });
            }
        }
    }

    Ok(())
}

async fn watch_and_collect_logs(
    ctx: &Context,
    repo: &RepoRef,
    sn: &str,
    interval: u64,
    budget: u64,
) -> Result<(String, Vec<StageLog>)> {
    let status_path = ctx.repo_path(repo, &format!("build/status/{sn}"));
    let start = std::time::Instant::now();
    let mut last_overall = String::new();
    let final_status: BuildStatus;
    let overall: String;

    loop {
        let current: BuildStatus = ctx.client.get(&status_path, &[]).await?;
        let norm = normalize_status(current.status.as_deref());
        if norm != last_overall {
            ctx.out.note(format!("{sn} · {norm}"));
            last_overall = norm.clone();
        }
        if is_terminal(Some(&norm)) {
            final_status = current;
            overall = norm;
            break;
        }
        if start.elapsed().as_secs() + interval > budget {
            return Err(Error::Usage {
                message: format!(
                    "timed out after {budget}s watching NPC run {sn} (still {norm}); pass --timeout to wait longer"
                ),
            });
        }
        tokio::time::sleep(std::time::Duration::from_secs(interval)).await;
    }

    let pipelines = parse_pipelines(final_status.pipelines_status.as_ref());
    let mut stages = Vec::new();

    for pipeline in &pipelines {
        let p_key = clean_opt(pipeline.id.as_deref())
            .or_else(|| clean_opt(pipeline.name.as_deref()))
            .unwrap_or_default();
        if p_key.is_empty() {
            continue;
        }
        let p_display = clean_opt(pipeline.name.as_deref()).unwrap_or_else(|| p_key.clone());

        for stage in &pipeline.stages {
            let s_key = clean_opt(stage.id.as_deref())
                .or_else(|| clean_opt(stage.name.as_deref()))
                .unwrap_or_default();
            if s_key.is_empty() {
                continue;
            }
            let s_display = clean_opt(stage.name.as_deref()).unwrap_or_else(|| s_key.clone());
            let stage_path = ctx.repo_path(repo, &format!("build/logs/stage/{sn}/{p_key}/{s_key}"));
            let Ok(detail) = ctx.client.get::<BuildStage>(&stage_path, &[]).await else {
                continue;
            };
            let st = normalize_status(
                detail
                    .status
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .or(stage.status.as_deref()),
            );
            let mut log = join_stage_lines(&detail);
            if let Some(err) = clean_opt(detail.error.as_deref()) {
                if !log.is_empty() && !log.ends_with('\n') {
                    log.push('\n');
                }
                log.push_str(&err);
                log.push('\n');
            }
            stages.push(StageLog {
                pipeline: p_display.clone(),
                stage: s_display,
                status: st,
                log,
            });
        }
    }

    Ok((overall, stages))
}

// ---------------------------------------------------------------------------
// `cnb npc prs` / `commits` / `actions`
// ---------------------------------------------------------------------------

async fn list_prs(args: &NpcPrsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "npc-observability/prs");
    let state = match args.state.as_deref() {
        Some("all") | None => None,
        other => other,
    };
    let mut base = Vec::new();
    push_opt(&mut base, "state", state);
    push_opt(&mut base, "npc_name", args.npc_name.as_deref());
    push_opt(&mut base, "npc_slug", args.npc_slug.as_deref());
    push_opt(&mut base, "start_time", args.start_time.as_deref());
    push_opt(&mut base, "end_time", args.end_time.as_deref());

    let items: Vec<NpcPrRow> = fetch_observability_rows(ctx, &path, &base, &args.out).await?;
    let color = ctx.out.color();
    let fields = args.out.fields();
    let template = args.out.template.as_deref();

    crate::cmd::util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out.note("no NPC pull requests found");
            return;
        }
        ctx.out.table(|table: &mut Table| {
            table.set_header(vec!["PR", "STATE", "NPC", "SN", "SHA", "CREATED"]);
            for row in &items {
                let pr_num = match row.iid {
                    Some(n) if n > 0 => format!("#{n}"),
                    _ => "-".to_string(),
                };
                let state_str = dash(row.state.as_deref());
                table.add_row(vec![
                    num_cell(pr_num),
                    state_cell(state_str, color),
                    text_cell(row.npc_label()),
                    text_cell(dash(row.sn.as_deref())),
                    text_cell(short_sha(row.sha.as_deref())),
                    text_cell(crate::time::format_relative(row.create_time.as_deref())),
                ]);
            }
        });
    })
}

async fn list_commits(args: &NpcCommitsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "npc-observability/commits");
    let mut base = Vec::new();
    push_opt(&mut base, "npc_name", args.npc_name.as_deref());
    push_opt(&mut base, "npc_slug", args.npc_slug.as_deref());
    push_opt(&mut base, "start_time", args.start_time.as_deref());
    push_opt(&mut base, "end_time", args.end_time.as_deref());

    let items: Vec<NpcCommitRow> = fetch_observability_rows(ctx, &path, &base, &args.out).await?;
    let fields = args.out.fields();
    let template = args.out.template.as_deref();

    crate::cmd::util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out.note("no NPC commit pushes found");
            return;
        }
        ctx.out.table(|table: &mut Table| {
            table.set_header(vec!["SHA", "REF", "COMMITS", "NPC", "SN", "CREATED"]);
            for row in &items {
                table.add_row(vec![
                    text_cell(short_sha(row.sha.as_deref())),
                    text_cell(dash(row.ref_name.as_deref())),
                    num_cell(row.commits_count.unwrap_or(0)),
                    text_cell(row.npc_label()),
                    text_cell(dash(row.sn.as_deref())),
                    text_cell(crate::time::format_relative(row.create_time.as_deref())),
                ]);
            }
        });
    })
}

async fn list_actions(args: &NpcActionsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "npc-observability/actions");
    let mut base = Vec::new();
    push_opt(&mut base, "event", args.event.as_deref());
    push_opt(&mut base, "npc_name", args.npc_name.as_deref());
    push_opt(&mut base, "npc_slug", args.npc_slug.as_deref());
    push_opt(&mut base, "trigger_username", args.trigger_user.as_deref());
    push_opt(&mut base, "start_time", args.start_time.as_deref());
    push_opt(&mut base, "end_time", args.end_time.as_deref());

    let items: Vec<NpcActionRow> = fetch_observability_rows(ctx, &path, &base, &args.out).await?;
    let color = ctx.out.color();
    let fields = args.out.fields();
    let template = args.out.template.as_deref();

    crate::cmd::util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out.note("no NPC invocation records found");
            return;
        }
        ctx.out.table(|table: &mut Table| {
            table.set_header(vec![
                "STATUS", "NPC", "EVENT", "TARGET", "TRIGGER", "SN", "CREATED",
            ]);
            for row in &items {
                let target = match row.iid {
                    Some(n) if n > 0 => format!("#{n}"),
                    _ => "-".to_string(),
                };
                let status_cell = if color {
                    comfy_table::Cell::new(row.status_label())
                        .fg(crate::output::state_color(row.state_color_key()))
                } else {
                    comfy_table::Cell::new(row.status_label())
                };
                table.add_row(vec![
                    status_cell,
                    text_cell(row.npc_label()),
                    text_cell(dash(row.event.as_deref())),
                    num_cell(target),
                    text_cell(dash(row.trigger_username.as_deref())),
                    text_cell(dash(row.sn.as_deref())),
                    text_cell(crate::time::format_relative(row.create_time.as_deref())),
                ]);
            }
        });
    })
}

async fn fetch_observability_rows<T: serde::de::DeserializeOwned>(
    ctx: &Context,
    path: &str,
    base: &[(&'static str, String)],
    out_args: &crate::cli::OutputArgs,
) -> Result<Vec<T>> {
    let walk = out_args.should_paginate();
    let unlimited = out_args.paginate && out_args.limit.is_none();
    let limit = out_args.limit.unwrap_or(DEFAULT_OBS_LIMIT).max(1);
    let page_size = if walk {
        MAX_OBS_PAGE_SIZE
    } else {
        limit.min(MAX_OBS_PAGE_SIZE)
    };

    let mut rows = Vec::new();
    let mut page = 1usize;

    loop {
        let mut q = base.to_vec();
        q.push(("page", page.to_string()));
        q.push(("page_size", page_size.to_string()));
        let raw: serde_json::Value = ctx.client.get(path, &q).await?;
        let batch: Vec<T> = decode_observability_page(raw, path)?;
        let got = batch.len();
        rows.extend(batch);

        if !walk {
            rows.truncate(limit);
            break;
        }
        if !unlimited && rows.len() >= limit {
            rows.truncate(limit);
            break;
        }
        if got < page_size || got == 0 || page >= MAX_OBS_PAGES {
            break;
        }
        page += 1;
    }

    Ok(rows)
}

fn decode_observability_page<T: serde::de::DeserializeOwned>(
    value: serde_json::Value,
    what: &str,
) -> Result<Vec<T>> {
    match value {
        serde_json::Value::Null => Ok(Vec::new()),
        serde_json::Value::Array(_) => serde_json::from_value(value).map_err(|e| Error::Decode {
            what: what.to_string(),
            message: e.to_string(),
        }),
        serde_json::Value::Object(_) => {
            let env: NpcObservabilityPage<T> =
                serde_json::from_value(value).map_err(|e| Error::Decode {
                    what: what.to_string(),
                    message: e.to_string(),
                })?;
            Ok(env.items)
        }
        other => Err(Error::Decode {
            what: what.to_string(),
            message: format!("expected JSON object or array, got {other}"),
        }),
    }
}

// ---------------------------------------------------------------------------
// `cnb npc search`
// ---------------------------------------------------------------------------

async fn search_npc(args: &NpcSearchArgs, ctx: &Context) -> Result<()> {
    let key = args.query.trim();
    if key.is_empty() {
        return Err(Error::Usage {
            message: "a search query is required: cnb npc search <QUERY>".into(),
        });
    }
    let top = resolve_top_n(
        args.top,
        args.out.limit,
        DEFAULT_NPC_SEARCH_TOP,
        MAX_NPC_SEARCH_TOP,
    );
    let query = vec![("key", key.to_string()), ("top_n", top.to_string())];
    let items: Vec<NpcSearchHit> = ctx.client.get("/search/npc", &query).await?;

    let fields = args.out.fields();
    let template = args.out.template.as_deref();

    crate::cmd::util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out.note(format!("no NPCs matched {key:?}"));
            return;
        }
        ctx.out.table(|table: &mut Table| {
            table.set_header(vec!["NPC", "REPO", "SCORE", "BUILDS", "PRS", "SLOGAN"]);
            for item in &items {
                let score = item
                    .score
                    .map(|v| format!("{v:.4}"))
                    .unwrap_or_else(|| "-".into());
                let name = match clean_opt(item.name.as_deref()) {
                    Some(n) if n.starts_with('@') => n,
                    Some(n) => format!("@{n}"),
                    None => "-".into(),
                };
                table.add_row(vec![
                    text_cell(name),
                    text_cell(dash(item.slug.as_deref())),
                    num_cell(score),
                    num_cell(item.built_count.unwrap_or(0)),
                    num_cell(item.pull_request_created_count.unwrap_or(0)),
                    text_cell(dash(item.slogan.as_deref())),
                ]);
            }
        });
    })
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

/// Ensure `<NPC>` starts with `@` and contains a non-empty identifier, as required by
/// `POST /{repo}/-/npc/start`.
pub fn normalize_npc_handle(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    let body = trimmed.trim_start_matches('@').trim();
    if body.is_empty() {
        return Err(Error::Usage {
            message: "an NPC handle is required, e.g. `@CodeBuddy` or `@group/repo(role)`".into(),
        });
    }
    Ok(format!("@{body}"))
}

fn resolve_prompt(
    prompt: Option<String>,
    prompt_file: Option<String>,
    cfg: &crate::config::Config,
) -> Result<String> {
    if let Some(body) = crate::cmd::util::resolve_body(prompt, prompt_file, cfg, "", false)? {
        let trimmed = body.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    if let Some(stdin) = crate::cmd::util::stdin_text()? {
        if !stdin.is_empty() {
            return Ok(stdin);
        }
    }
    Err(Error::Usage {
        message: "a task prompt is required: pass `-p / --prompt <TEXT>` or `--prompt-file <FILE>`"
            .into(),
    })
}

pub fn build_start_npc_req(
    args: &NpcRunArgs,
    npc: String,
    user_prompt: String,
    env: BTreeMap<String, String>,
) -> StartNpcReq {
    let sync = if args.sync {
        Some(true)
    } else if args.no_sync {
        Some(false)
    } else {
        None
    };

    StartNpcReq {
        npc,
        user_prompt,
        branch: clean_opt(args.branch.as_deref()),
        tag: clean_opt(args.tag.as_deref()),
        sha: clean_opt(args.sha.as_deref()),
        system_prompt: clean_opt(args.system_prompt.as_deref()),
        work_mode: args.work_mode.then_some(true),
        sync,
        title: clean_opt(args.title.as_deref()),
        env,
    }
}

fn describe_target(req: &StartNpcReq) -> String {
    if let Some(sha) = req.sha.as_deref() {
        return format!(" @ {}", short_sha(Some(sha)));
    }
    if let Some(tag) = req.tag.as_deref() {
        return format!(" at tag {tag}");
    }
    if let Some(branch) = req.branch.as_deref() {
        return format!(" on {branch}");
    }
    String::new()
}

fn join_stage_lines(detail: &BuildStage) -> String {
    let mut lines = Vec::with_capacity(detail.content.len());
    for entry in &detail.content {
        match entry {
            serde_json::Value::String(s) => lines.push(s.clone()),
            serde_json::Value::Object(map) => {
                if let Some(serde_json::Value::String(s)) =
                    map.get("content").or_else(|| map.get("text"))
                {
                    lines.push(s.clone());
                } else {
                    lines.push(entry.to_string());
                }
            }
            other => lines.push(other.to_string()),
        }
    }
    let mut out = lines.join("\n");
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn format_npc_actor(name: Option<&str>, slug: Option<&str>) -> String {
    let n = clean_opt(name);
    let s = clean_opt(slug);
    match (n, s) {
        (Some(name), Some(slug)) => {
            let handle = name.trim_start_matches('@');
            format!("@{slug}({handle})")
        }
        (Some(name), None) => {
            if name.starts_with('@') {
                name
            } else {
                format!("@{name}")
            }
        }
        (None, Some(slug)) => format!("@{slug}"),
        (None, None) => "-".to_string(),
    }
}

fn short_sha(sha: Option<&str>) -> &str {
    match sha.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) if s.len() > 8 => &s[..8],
        Some(s) => s,
        None => "-",
    }
}

fn clean_opt(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn dash(value: Option<&str>) -> &str {
    match value.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s,
        None => "-",
    }
}

fn push_opt(pairs: &mut Vec<(&'static str, String)>, key: &'static str, val: Option<&str>) {
    if let Some(v) = clean_opt(val) {
        pairs.push((key, v));
    }
}

fn resolve_top_n(top: Option<i64>, limit: Option<usize>, default: i64, max: i64) -> i64 {
    match top.filter(|&n| n > 0).or(limit.map(|n| n as i64)) {
        Some(n) => n.clamp(1, max),
        None => default.min(max),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Debug, Parser)]
    struct TestCli {
        #[arg(short = 'R', long, global = true)]
        repo: Option<String>,
        #[arg(long, global = true)]
        host: Option<String>,
        #[arg(long, global = true)]
        debug: bool,
        #[arg(long, global = true)]
        no_color: bool,
        #[command(flatten)]
        npc: NpcArgs,
    }

    #[test]
    fn npc_subtree_has_no_clap_flag_collisions() {
        use clap::CommandFactory;
        TestCli::command().debug_assert();

        let parsed = TestCli::try_parse_from([
            "cnb-npc",
            "run",
            "CodeBuddy",
            "-p",
            "fix failing test",
            "-R",
            "cnb/cli",
            "-b",
            "main",
            "--tag",
            "v1.0.0",
            "--system-prompt",
            "be concise",
            "--work-mode",
            "--sync",
            "--watch",
            "--json",
            "sn,url",
        ])
        .unwrap();
        match parsed.npc.command {
            NpcCommand::Run(r) => {
                assert_eq!(r.npc, "CodeBuddy");
                assert_eq!(r.prompt.as_deref(), Some("fix failing test"));
                assert!(r.work_mode);
                assert!(r.sync);
                assert!(r.watch);
            }
            other => panic!("expected Run, got {other:?}"),
        }
    }

    #[test]
    fn normalize_npc_handle_prepends_at_and_rejects_empty() {
        assert_eq!(normalize_npc_handle("CodeBuddy").unwrap(), "@CodeBuddy");
        assert_eq!(normalize_npc_handle("  @CodeBuddy ").unwrap(), "@CodeBuddy");
        assert_eq!(
            normalize_npc_handle("org/repo(reviewer)").unwrap(),
            "@org/repo(reviewer)"
        );
        assert!(normalize_npc_handle("").is_err());
        assert!(normalize_npc_handle("   ").is_err());
        assert!(normalize_npc_handle("@@@").is_err());
    }

    #[test]
    fn start_npc_req_matches_swagger_camel_case_schema() {
        let args = NpcRunArgs {
            npc: "CodeBuddy".into(),
            prompt: Some("fix bug".into()),
            prompt_file: None,
            repo: None,
            branch: Some("feat/ai".into()),
            tag: None,
            sha: None,
            system_prompt: Some("strict rust".into()),
            work_mode: true,
            title: Some("AI fix".into()),
            env: vec!["RUST_BACKTRACE=1".into()],
            sync: true,
            no_sync: false,
            watch: false,
            interval: 3,
            timeout: None,
            exit_status: false,
            out: crate::cli::OutputArgs::default(),
        };
        let env = parse_env(&args.env).unwrap();
        let req = build_start_npc_req(&args, "@CodeBuddy".into(), "fix bug".into(), env);
        let val = serde_json::to_value(&req).unwrap();

        assert_eq!(val["npc"], "@CodeBuddy");
        assert_eq!(val["userPrompt"], "fix bug");
        assert_eq!(val["branch"], "feat/ai");
        assert_eq!(val["systemPrompt"], "strict rust");
        assert_eq!(val["workMode"], true);
        assert_eq!(val["sync"], true);
        assert_eq!(val["title"], "AI fix");
        assert_eq!(val["env"]["RUST_BACKTRACE"], "1");
        assert!(val.get("tag").is_none());
        assert!(val.get("sha").is_none());
    }

    #[test]
    fn observability_decoders_handle_paged_envelopes_and_arrays() {
        let pr_json = serde_json::json!({
            "page": 1,
            "page_size": 20,
            "total": 1,
            "items": [{
                "iid": 18,
                "state": "merged",
                "npc_name": "CodeBuddy",
                "npc_slug": "cnb/codebuddy",
                "sn": "cnb-npc-123",
                "sha": "abcdef1234567890",
                "create_time": "2026-08-28T10:00:00Z"
            }]
        });
        let prs: Vec<NpcPrRow> = decode_observability_page(pr_json, "prs").unwrap();
        assert_eq!(prs.len(), 1);
        assert_eq!(prs[0].iid, Some(18));
        assert_eq!(prs[0].npc_label(), "@cnb/codebuddy(CodeBuddy)");

        let commits_json = serde_json::json!({
            "items": [{
                "ref": "refs/heads/npc-fix",
                "sha": "1234567890abcdef",
                "commits_count": 2,
                "npc_name": "CodeBuddy"
            }]
        });
        let commits: Vec<NpcCommitRow> =
            decode_observability_page(commits_json, "commits").unwrap();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].ref_name.as_deref(), Some("refs/heads/npc-fix"));
        assert_eq!(commits[0].npc_label(), "@CodeBuddy");

        let actions_json = serde_json::json!([
            {"status": 0, "event": "issue.comment@npc", "iid": 5, "trigger_username": "alice"},
            {"status": 1, "ignore_reason": "disabled"},
            {"status": 2, "dispatch_error": "quota"}
        ]);
        let actions: Vec<NpcActionRow> =
            decode_observability_page(actions_json, "actions").unwrap();
        assert_eq!(actions[0].status_label(), "dispatched");
        assert_eq!(actions[1].status_label(), "ignored");
        assert_eq!(actions[2].status_label(), "failed");
    }

    #[test]
    fn resolve_top_n_clamps_to_twenty() {
        assert_eq!(resolve_top_n(None, None, 10, 20), 10);
        assert_eq!(resolve_top_n(Some(50), None, 10, 20), 20);
        assert_eq!(resolve_top_n(None, Some(15), 10, 20), 15);
        assert_eq!(resolve_top_n(Some(0), Some(7), 10, 20), 7);
    }
}
