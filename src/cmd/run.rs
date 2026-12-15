//! Pipeline (run) commands.
//!
//! Wraps CNB's build endpoints under `/{repo}/-/build/…`:
//!
//! * `logs`    — paginated build history, wrapped in a `{data,total,timestamp}`
//!   envelope (thus [`BuildLogsPage`], not a bare array)
//! * `status/{sn}` — per-pipeline status, used by `view`, `watch`, and `logs`
//! * `logs/stage/{sn}/{pipeline}/{stage}` — the actual log lines
//!
//! `cnb run watch` polls `status` until the build reaches a terminal state;
//! `cnb run logs` uses the same response to discover pipeline and stage ids,
//! then fetches each stage's content.

use std::collections::BTreeMap;

use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};

use crate::api::model::{BuildStage, BuildStatus, PipelineRun, StartBuild};
use crate::context::Context;
use crate::error::{Error, Result};

/// Env var CNB pipelines set to the current build serial number.
pub const BUILD_SN_ENV: &str = "CNB_BUILD_ID";
/// Env var CNB pipelines set to the branch being built; the default for
/// `cnb run rerun` when invoked from inside a pipeline.
pub const BUILD_BRANCH_ENV: &str = "CNB_BRANCH";
/// Env var CNB pipelines set to the commit being built; the default for
/// `cnb run rerun` when invoked from inside a pipeline.
pub const BUILD_SHA_ENV: &str = "CNB_COMMIT";

/// Statuses after which a build will not change again.
const TERMINAL_STATUSES: &[&str] = &[
    "success", "error", "failure", "failed", "cancel", "canceled",
];

/// Default `--interval` for `cnb run watch`, in seconds.
const DEFAULT_WATCH_INTERVAL: u64 = 5;
/// Hard ceiling for `cnb run watch`, in seconds (~2h). Builds have their own
/// server-side max run time, so this only guards against a wedged poll loop.
const MAX_WATCH_SECS: u64 = 7200;

#[derive(Debug, Args)]
pub struct RunArgs {
    #[command(subcommand)]
    pub command: RunCommand,
}

#[derive(Debug, Subcommand)]
pub enum RunCommand {
    /// List recent pipeline runs
    List(ListArgs),

    /// Show the status and stages of one run
    View(ViewArgs),

    /// Follow a run until it finishes
    Watch(WatchArgs),

    /// Show the log of a run
    Logs(LogsArgs),

    /// Start a new pipeline run
    Rerun(RerunArgs),

    /// Stop a running pipeline
    Cancel(CancelArgs),

    /// Delete the log of a run
    Delete(DeleteArgs),
}

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Filter by status: pending, success, error, cancel
    #[arg(long, value_name = "STATUS")]
    pub status: Option<String>,

    /// Filter by event name, e.g. push
    #[arg(long, value_name = "EVENT")]
    pub event: Option<String>,

    /// Filter by branch (source ref)
    #[arg(long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Filter by target ref
    #[arg(long, value_name = "REF")]
    pub target: Option<String>,

    /// Filter by commit SHA
    #[arg(long, value_name = "SHA")]
    pub sha: Option<String>,

    /// Filter by triggering user name
    #[arg(long, value_name = "USER")]
    pub user: Option<String>,

    /// Filter by triggering user id
    #[arg(long, value_name = "ID")]
    pub user_id: Option<String>,

    /// Only runs created on or after this date (YYYY-MM-DD)
    #[arg(long, value_name = "DATE")]
    pub created_after: Option<String>,

    /// Only runs created on or before this date (YYYY-MM-DD)
    #[arg(long, value_name = "DATE")]
    pub created_before: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct ViewArgs {
    /// Build serial number, e.g. cnb-1qa-1i3f5ecau
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Open the run's log page in a browser
    #[arg(short = 'w', long)]
    pub web: bool,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct WatchArgs {
    /// Build serial number, e.g. cnb-1qa-1i3f5ecau
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Seconds between polls
    #[arg(long, value_name = "SECS", default_value_t = DEFAULT_WATCH_INTERVAL)]
    pub interval: u64,

    /// Stop watching after this many seconds
    #[arg(long, value_name = "SECS")]
    pub timeout: Option<u64>,

    /// Exit non-zero if the run does not succeed
    #[arg(long)]
    pub exit_status: bool,
}

#[derive(Debug, Args)]
pub struct LogsArgs {
    /// Build serial number, e.g. cnb-1qa-1i3f5ecau
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Print only the log of this pipeline id or name
    #[arg(long, value_name = "PIPELINE")]
    pub pipeline: Option<String>,

    /// Print only the log of this stage id or name
    #[arg(long, value_name = "STAGE")]
    pub stage: Option<String>,

    /// Follow the run until it finishes, then print logs
    #[arg(short = 'f', long)]
    pub follow: bool,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct RerunArgs {
    /// Build serial number to re-run (omit with --branch to start a new run)
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Branch to build; defaults to the repository default branch
    #[arg(short = 'b', long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Commit to build; defaults to the branch head
    #[arg(long, value_name = "SHA")]
    pub sha: Option<String>,

    /// Tag to build; takes precedence over --branch
    #[arg(long, value_name = "TAG")]
    pub tag: Option<String>,

    /// Event name; must be api_trigger or start with it
    #[arg(short = 'e', long, value_name = "EVENT", default_value = "api_trigger")]
    pub event: String,

    /// Build title
    #[arg(short = 'T', long, value_name = "TITLE")]
    pub title: Option<String>,
    /// Pass an environment variable to the build, KEY=VALUE (repeatable)
    #[arg(long = "env", value_name = "KEY=VALUE")]
    pub env: Vec<String>,

    /// Wait for the triggered build to finish
    #[arg(long)]
    pub sync: bool,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct CancelArgs {
    /// Build serial number, e.g. cnb-1qa-1i3f5ecau
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct DeleteArgs {
    /// Build serial number, e.g. cnb-1qa-1i3f5ecau
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Do not prompt for confirmation
    #[arg(long)]
    pub yes: bool,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

pub async fn run(args: &RunArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        RunCommand::List(a) => list(a, ctx).await,
        RunCommand::View(a) => view(a, ctx).await,
        RunCommand::Watch(a) => watch(a, ctx).await,
        RunCommand::Logs(a) => logs(a, ctx).await,
        RunCommand::Rerun(a) => rerun(a, ctx).await,
        RunCommand::Cancel(a) => cancel(a, ctx).await,
        RunCommand::Delete(a) => delete(a, ctx).await,
    }
}

// ---------------------------------------------------------------------------
// request/response shapes
// ---------------------------------------------------------------------------

/// Envelope returned by `GET /{repo}/-/build/logs`.
///
/// The history endpoint is the one build API that does not answer with a bare
/// array (`dto.BuildLogsResult` wraps the rows in `data` alongside a `total`
/// and a `timestamp`), so it needs its own type rather than `client.paginate`,
/// which decodes a bare array. Both `total` and `timestamp` are advisory.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BuildLogsPage {
    pub data: Vec<PipelineRun>,
    pub total: Option<i64>,
    pub timestamp: Option<i64>,
}

/// Decode `dto.BuildLogsResult`, whose rows live under `data`.
///
/// The client's `paginate` helper decodes a bare array, which this endpoint
/// does not return, so `list` walks pages itself. A response that is neither
/// the expected envelope nor empty is reported as a decode error rather than
/// silently rendering as "no runs".
fn decode_logs_page(text: &str) -> Result<BuildLogsPage> {
    serde_json::from_str(text).map_err(|e| Error::Decode {
        what: "build/logs: expected {\"data\": [...]}".to_string(),
        message: e.to_string(),
    })
}

/// Query accepted by `GET /{repo}/-/build/logs`.
#[derive(Debug, Default, Serialize)]
pub struct BuildLogsQuery {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "sourceRef")]
    pub source_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "targetRef")]
    pub target_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "userName")]
    pub user_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "userId")]
    pub user_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "createTime")]
    pub create_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "endTime")]
    pub end_time: Option<String>,
}

/// Body of `POST /{repo}/-/build/start`.
///
/// `sync` is a *string* in the published schema despite being boolean-ish, so
/// we send it as `"true"` and omit it entirely otherwise.
#[derive(Debug, Default, Serialize)]
pub struct StartBuildBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    pub event: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync: Option<String>,
}

/// One pipeline as reported inside a `status` response (`dto.PipelineStatus`).
///
/// Field names are snake_case because that is what `dto.PipelineStatus`
/// actually sends; only the enclosing key is camelCase — see [`RunStatus`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PipelineStatus {
    pub id: Option<String>,
    pub name: Option<String>,
    pub status: Option<String>,
    pub duration: Option<i64>,
    pub stages: Vec<StageStatus>,
}

/// Stage summary nested under a [`PipelineStatus`] (`dto.Stage`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StageStatus {
    pub id: Option<String>,
    pub name: Option<String>,
    pub status: Option<String>,
    pub duration: Option<i64>,
}

impl PipelineStatus {
    /// Identity used in the stage-log URL: the id when present, else the name.
    fn key(&self) -> String {
        match self.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => id.to_string(),
            None => self.name.clone().unwrap_or_default(),
        }
    }

    fn display_name(&self) -> &str {
        match self
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(n) => n,
            None => self.id.as_deref().unwrap_or("-"),
        }
    }
}

impl StageStatus {
    /// Identity used in the stage-log URL: the id when present, else the name.
    fn key(&self) -> String {
        match self.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => id.to_string(),
            None => self.name.clone().unwrap_or_default(),
        }
    }

    fn display_name(&self) -> &str {
        match self
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(n) => n,
            None => self.id.as_deref().unwrap_or("-"),
        }
    }
}

/// Parsed view of a `status` response.
///
/// `pipelinesStatus` arrives as a JSON object keyed by pipeline name (or, in
/// some responses, as an array), so we normalize once into a vector and hand
/// the raw value back through for `--json`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct RunSummary {
    pub sn: String,
    pub status: Option<String>,
    pub pipelines: Vec<PipelineStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_pipelines: Option<serde_json::Value>,
}

/// One stage's log, as assembled for `cnb run logs`.
#[derive(Debug, Clone, Serialize)]
pub struct StageLog {
    pub pipeline: String,
    pub stage: String,
    pub status: String,
    pub log: String,
}

/// `cnb run logs` payload: the run plus every matched stage's text.
#[derive(Debug, Clone, Serialize)]
pub struct RunLogs {
    pub sn: String,
    pub status: String,
    pub stages: Vec<StageLog>,
}

// ---------------------------------------------------------------------------
// pure helpers (unit tested at the bottom)
// ---------------------------------------------------------------------------

/// Build the search query for `GET /{repo}/-/build/logs`.
pub fn logs_query(args: &ListArgs) -> BuildLogsQuery {
    BuildLogsQuery {
        status: normalize(args.status.as_deref()),
        event: normalize(args.event.as_deref()),
        source_ref: normalize(args.branch.as_deref()),
        target_ref: normalize(args.target.as_deref()),
        sha: normalize(args.sha.as_deref()),
        user_name: normalize(args.user.as_deref()),
        user_id: normalize(args.user_id.as_deref()),
        create_time: normalize(args.created_after.as_deref()),
        end_time: normalize(args.created_before.as_deref()),
    }
}

/// Render [`BuildLogsQuery`] as the wire pairs used by the client.
fn logs_query_pairs(q: &BuildLogsQuery) -> Vec<(&'static str, String)> {
    let mut pairs: Vec<(&str, String)> = Vec::new();
    push(&mut pairs, "status", q.status.as_deref());
    push(&mut pairs, "event", q.event.as_deref());
    push(&mut pairs, "sourceRef", q.source_ref.as_deref());
    push(&mut pairs, "targetRef", q.target_ref.as_deref());
    push(&mut pairs, "sha", q.sha.as_deref());
    push(&mut pairs, "userName", q.user_name.as_deref());
    push(&mut pairs, "userId", q.user_id.as_deref());
    push(&mut pairs, "createTime", q.create_time.as_deref());
    push(&mut pairs, "endTime", q.end_time.as_deref());
    pairs
}

fn push(pairs: &mut Vec<(&str, String)>, key: &'static str, value: Option<&str>) {
    if let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) {
        pairs.push((key, v.to_string()));
    }
}

fn normalize(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

/// Trim and empty-check a user-supplied fragment; `""` means "not set".
fn opt(value: Option<&str>) -> Option<String> {
    normalize(value)
}

/// Parse `KEY=VALUE` pairs from repeatable `--env` flags.
///
/// The first `=` splits; values may themselves contain `=`. A missing key is a
/// usage error rather than a silently dropped variable.
pub fn parse_env(pairs: &[String]) -> Result<BTreeMap<String, String>> {
    let mut env = BTreeMap::new();
    for raw in pairs {
        let (key, value) = raw.split_once('=').ok_or_else(|| Error::Usage {
            message: format!("invalid --env {raw}: expected KEY=VALUE"),
        })?;
        let key = key.trim();
        if key.is_empty() {
            return Err(Error::Usage {
                message: format!("invalid --env {raw}: key is empty"),
            });
        }
        // Keys are trimmed for convenience; values are passed through
        // verbatim because environment values are opaque — a trailing space
        // can be meaningful (passwords, templates).
        env.insert(key.to_string(), value.to_string());
    }
    Ok(env)
}

/// True once a build will not transition again.
pub fn is_terminal(status: Option<&str>) -> bool {
    let Some(status) = status.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    TERMINAL_STATUSES.contains(&status)
}

/// Normalize a status coming off the wire so tables and comparisons agree:
/// `canceled` → `cancel`, `failed` → `error`.
pub fn normalize_status(status: Option<&str>) -> String {
    match status.map(str::trim).filter(|s| !s.is_empty()) {
        Some("canceled") | Some("cancelled") => "cancel".to_string(),
        Some("failed") => "error".to_string(),
        Some(other) => other.to_string(),
        None => "-".to_string(),
    }
}

/// Flatten the `pipelinesStatus` field, which is an object keyed by pipeline
/// name, into an ordered vector.
///
/// The CNB status endpoint has shipped this both as an object and as an array;
/// accept both so a server-side change degrades instead of erroring.
pub fn parse_pipelines(value: Option<&serde_json::Value>) -> Vec<PipelineStatus> {
    let mut out = Vec::new();
    let Some(value) = value else {
        return out;
    };
    match value {
        serde_json::Value::Object(map) => {
            // BTreeMap ordering keeps `view` output stable across polls.
            let mut entries: Vec<(&String, &serde_json::Value)> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            for (key, entry) in entries {
                match serde_json::from_value::<PipelineStatus>(entry.clone()) {
                    Ok(mut p) => {
                        if p.name.is_none() || p.name.as_deref() == Some("") {
                            p.name = Some(key.clone());
                        }
                        if p.id.is_none() {
                            // Fall back to the map key so stage URLs still work.
                            p.id = Some(key.clone());
                        }
                        out.push(p);
                    }
                    Err(_) => out.push(PipelineStatus {
                        id: Some(key.clone()),
                        name: Some(key.clone()),
                        ..Default::default()
                    }),
                }
            }
        }
        serde_json::Value::Array(items) => {
            for entry in items {
                if let Ok(p) = serde_json::from_value::<PipelineStatus>(entry.clone()) {
                    out.push(p);
                }
            }
        }
        _ => {}
    }
    out
}

/// Human rendering of a millisecond duration: `1m 03s`, `250ms`, `-`.
pub fn format_duration(ms: Option<i64>) -> String {
    let Some(ms) = ms else {
        return "-".to_string();
    };
    if ms < 0 {
        return "-".to_string();
    }
    if ms < 1_000 {
        return format!("{ms}ms");
    }
    let total = ms / 1_000;
    let hours = total / 3_600;
    let minutes = (total % 3_600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        return format!("{hours}h {minutes:02}m {seconds:02}s");
    }
    if minutes > 0 {
        return format!("{minutes}m {seconds:02}s");
    }
    format!("{seconds}s")
}

/// Label for a run: its `sn`, else the pipeline id, so rows are never blank.
///
/// Local display concern rather than a model method, so the table never
/// depends on `PipelineRun` gaining an inherent one.
fn sn_label(run: &PipelineRun) -> &str {
    for candidate in [run.sn.as_deref(), run.pipeline_id.as_deref()] {
        if let Some(s) = candidate.map(str::trim).filter(|s| !s.is_empty()) {
            return s;
        }
    }
    "-"
}

/// Ref a run was built from: the branch when set, else the source ref, else
/// the target ref (PR events populate `targetRef`), else `-`.
fn run_ref(run: &PipelineRun) -> &str {
    for candidate in [
        run.branch.as_deref(),
        run.source_ref.as_deref(),
        run.target_ref.as_deref(),
    ] {
        if let Some(r) = candidate.map(str::trim).filter(|r| !r.is_empty()) {
            return r;
        }
    }
    "-"
}

/// First line of a possibly-multi-line build title, or `-` when unset.
fn first_line(value: Option<&str>) -> &str {
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => v.lines().next().unwrap_or("-"),
        None => "-",
    }
}

/// Emit `value` honouring `--json`, `--template`, and table rendering.
fn emit_value<T: serde::Serialize>(
    ctx: &Context,
    value: &T,
    out: &crate::cli::OutputArgs,
    render_table: impl FnOnce(),
) -> Result<()> {
    crate::cmd::util::emit(
        &ctx.out,
        value,
        &out.fields(),
        out.template.as_deref(),
        render_table,
    )
}

// ---------------------------------------------------------------------------
// commands
// ---------------------------------------------------------------------------

async fn list(args: &ListArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "build/logs");
    let query = logs_query(args);
    let base = logs_query_pairs(&query);

    let runs: Vec<PipelineRun> = if args.out.should_paginate() {
        // The endpoint caps page_size at 100 and reports `total`, so walk it.
        let mut out: Vec<PipelineRun> = Vec::new();
        let mut page = 1usize;
        loop {
            let batch: BuildLogsPage = ctx
                .client
                .get(&path, &with_page(&base, page, PAGE_SIZE as usize))
                .await?;
            let got = batch.data.len();
            let done = got < PAGE_SIZE as usize;
            out.extend(batch.data);
            if let Some(limit) = args.out.limit {
                if out.len() >= limit {
                    out.truncate(limit);
                    break;
                }
            }
            if done || got == 0 {
                break;
            }
            page += 1;
            if page > MAX_PAGES {
                break;
            }
        }
        out
    } else {
        let limit = args.out.limit.unwrap_or(DEFAULT_LIST_LIMIT);
        let raw: serde_json::Value = ctx
            .client
            .get(&path, &with_page(&base, 1, limit.min(100)))
            .await?;
        let page = decode_logs_page(&raw.to_string())?;
        let mut out = page.data;
        out.truncate(limit);
        out
    };

    let color = ctx.out.color();
    let web_url = repo.web_url(ctx.host());
    emit_value(ctx, &runs, &args.out, || {
        if runs.is_empty() {
            ctx.out.note("no pipeline runs found");
            return;
        }
        ctx.out.table(|t| {
            t.set_header(vec![
                "SN", "STATUS", "EVENT", "REF", "TITLE", "DURATION", "CREATED",
            ]);
            for r in &runs {
                let title = first_line(
                    r.title
                        .as_deref()
                        .filter(|t| !t.trim().is_empty())
                        .or(r.commit_title.as_deref()),
                );
                let status = normalize_status(r.status.as_deref());
                t.add_row(vec![
                    crate::output::text_cell(sn_label(r)),
                    crate::output::state_cell(&status, color),
                    crate::output::text_cell(r.event.as_deref().unwrap_or("-")),
                    crate::output::text_cell(run_ref(r)),
                    crate::output::text_cell(title),
                    crate::output::num_cell(format_duration(r.duration)),
                    crate::output::text_cell(crate::time::format_relative(
                        r.create_time.as_deref(),
                    )),
                ]);
            }
        });
        ctx.out.blank();
        ctx.out.line(format!("View in browser: {web_url}/-/build"));
    })
}

/// Page size for the history endpoint; the API caps this at 100.
const PAGE_SIZE: u32 = 100;
/// Safety stop so a lying `total` cannot loop forever.
const MAX_PAGES: usize = 500;
/// Rows shown by `cnb run list` when the user did not ask to paginate.
const DEFAULT_LIST_LIMIT: usize = 30;

fn with_page<'a>(
    base: &[(&'a str, String)],
    page: usize,
    page_size: usize,
) -> Vec<(&'a str, String)> {
    let mut q = base.to_vec();
    q.push(("page", page.to_string()));
    q.push(("page_size", page_size.to_string()));
    q
}

async fn view(args: &ViewArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let sn = resolve_sn(args.sn.as_deref())?;

    if args.web {
        let url = ctx.repo_url(&repo, &format!("build/logs/{sn}"));
        ctx.print_url(&url);
        return crate::cmd::util::open_browser(&ctx.cfg, &url);
    }

    let path = ctx.repo_path(&repo, &format!("build/status/{sn}"));
    let status: BuildStatus = ctx.client.get(&path, &[]).await?;
    let summary = summarize(&sn, &status);
    let url = ctx.repo_url(&repo, &format!("build/logs/{sn}"));
    let color = ctx.out.color();

    emit_value(ctx, &summary, &args.out, || {
        let overall = normalize_status(summary.status.as_deref());
        ctx.out.line(format!("{sn} · {}", overall));
        ctx.out.blank();
        if summary.pipelines.is_empty() {
            ctx.out.note("no pipeline reported for this run yet");
        } else {
            ctx.out.table(|t| {
                t.set_header(vec!["PIPELINE", "STATUS", "DURATION"]);
                for p in &summary.pipelines {
                    t.add_row(vec![
                        crate::output::text_cell(p.display_name()),
                        crate::output::state_cell(&normalize_status(p.status.as_deref()), color),
                        crate::output::num_cell(format_duration(p.duration)),
                    ]);
                }
            });
            ctx.out.blank();
            for p in &summary.pipelines {
                if p.stages.is_empty() {
                    continue;
                }
                ctx.out.line(format!("## {}", p.display_name()));
                ctx.out.table(|t| {
                    t.set_header(vec!["STAGE", "STATUS", "DURATION"]);
                    for s in &p.stages {
                        t.add_row(vec![
                            crate::output::text_cell(s.display_name()),
                            crate::output::state_cell(
                                &normalize_status(s.status.as_deref()),
                                color,
                            ),
                            crate::output::num_cell(format_duration(s.duration)),
                        ]);
                    }
                });
                ctx.out.blank();
            }
        }
        ctx.out.line(url);
    })
}

async fn watch(args: &WatchArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let sn = resolve_sn(args.sn.as_deref())?;
    let interval = normalize_interval(args.interval);
    let budget = args.timeout.unwrap_or(MAX_WATCH_SECS);
    let path = ctx.repo_path(&repo, &format!("build/status/{sn}"));
    let color = ctx.out.color();

    let start = std::time::Instant::now();
    let mut last_signature: Option<String> = None;

    loop {
        let status: BuildStatus = ctx.client.get(&path, &[]).await?;
        let summary = summarize(&sn, &status);
        let overall = normalize_status(summary.status.as_deref());
        let signature = signature(&summary);

        // Only redraw when something changed; a build can sit in `pending`
        // for minutes and reprinting the same table is just noise.
        if last_signature.as_deref() != Some(signature.as_str()) {
            if last_signature.is_some() {
                ctx.out.blank();
            }
            ctx.out.note(format!("{sn} · {overall}"));
            ctx.out.table(|t| {
                t.set_header(vec!["PIPELINE", "STAGE", "STATUS", "DURATION"]);
                if summary.pipelines.is_empty() {
                    t.add_row(vec![
                        crate::output::text_cell("-"),
                        crate::output::text_cell("-"),
                        crate::output::state_cell(&overall, color),
                        crate::output::text_cell("-"),
                    ]);
                }
                for p in &summary.pipelines {
                    if p.stages.is_empty() {
                        t.add_row(vec![
                            crate::output::text_cell(p.display_name()),
                            crate::output::text_cell("-"),
                            crate::output::state_cell(
                                &normalize_status(p.status.as_deref()),
                                color,
                            ),
                            crate::output::num_cell(format_duration(p.duration)),
                        ]);
                        continue;
                    }
                    for s in &p.stages {
                        t.add_row(vec![
                            crate::output::text_cell(p.display_name()),
                            crate::output::text_cell(s.display_name()),
                            crate::output::state_cell(
                                &normalize_status(s.status.as_deref()),
                                color,
                            ),
                            crate::output::num_cell(format_duration(s.duration)),
                        ]);
                    }
                }
            });
            last_signature = Some(signature);
        }

        if is_terminal(Some(&overall)) {
            ctx.out
                .note(format!("run {sn} finished with status {overall}"));
            if args.exit_status && overall != "success" {
                return Err(Error::Api {
                    status: 0,
                    code: None,
                    message: format!("run {sn} finished with status {overall}"),
                    url: None,
                });
            }
            return Ok(());
        }

        if start.elapsed().as_secs() + interval > budget {
            return Err(Error::Usage {
                message: format!(
                    "timed out after {budget}s watching {sn}; it is still {overall}. \
                     pass --timeout to wait longer"
                ),
            });
        }
        tokio::time::sleep(std::time::Duration::from_secs(interval)).await;
    }
}

/// Clamp a user-supplied poll interval to something sane.
fn normalize_interval(secs: u64) -> u64 {
    secs.clamp(1, 3600)
}

/// Cheap change detector: pipeline/stage names plus their statuses.
fn signature(summary: &RunSummary) -> String {
    let mut parts = Vec::new();
    parts.push(normalize_status(summary.status.as_deref()));
    for p in &summary.pipelines {
        parts.push(format!(
            "{}:{}:{}",
            p.display_name(),
            normalize_status(p.status.as_deref()),
            p.duration.unwrap_or(0)
        ));
        for s in &p.stages {
            parts.push(format!(
                "{}:{}:{}",
                s.display_name(),
                normalize_status(s.status.as_deref()),
                s.duration.unwrap_or(0)
            ));
        }
    }
    parts.join("|")
}

async fn logs(args: &LogsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let sn = resolve_sn(args.sn.as_deref())?;

    if args.follow {
        wait_for_terminal(ctx, &repo, &sn).await?;
    }

    let status_path = ctx.repo_path(&repo, &format!("build/status/{sn}"));
    let status: BuildStatus = ctx.client.get(&status_path, &[]).await?;
    let summary = summarize(&sn, &status);

    let wanted_pipeline = opt(args.pipeline.as_deref());
    let wanted_stage = opt(args.stage.as_deref());

    let mut stages: Vec<StageLog> = Vec::new();

    for pipeline in &summary.pipelines {
        if let Some(want) = wanted_pipeline.as_deref() {
            if !matches_any(want, pipeline.id.as_deref(), pipeline.name.as_deref()) {
                continue;
            }
        }
        let pipeline_key = pipeline.key();
        if pipeline_key.is_empty() {
            continue;
        }
        for stage in &pipeline.stages {
            if let Some(want) = wanted_stage.as_deref() {
                if !matches_any(want, stage.id.as_deref(), stage.name.as_deref()) {
                    continue;
                }
            }
            let stage_key = stage.key();
            if stage_key.is_empty() {
                continue;
            }
            let path = ctx.repo_path(
                &repo,
                &format!("build/logs/stage/{sn}/{pipeline_key}/{stage_key}"),
            );
            let detail: BuildStage = ctx.client.get(&path, &[]).await?;
            let status = normalize_status(
                detail
                    .status
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .or(stage.status.as_deref()),
            );
            let mut log = stage_content(&detail);
            if let Some(err) = detail.error.as_deref().filter(|e| !e.trim().is_empty()) {
                if !log.is_empty() && !log.ends_with('\n') {
                    log.push('\n');
                }
                log.push_str(err.trim_end());
                log.push('\n');
            }
            stages.push(StageLog {
                pipeline: pipeline.display_name().to_string(),
                stage: stage.display_name().to_string(),
                status,
                log,
            });
        }
    }

    if stages.is_empty() {
        return Err(Error::Usage {
            message: no_stage_hint(&sn, &summary),
        });
    }

    let value = RunLogs {
        sn: sn.clone(),
        status: normalize_status(summary.status.as_deref()),
        stages: stages.clone(),
    };
    let fields = args.out.fields();
    let template = args.out.template.clone();
    crate::cmd::util::emit(&ctx.out, &value, &fields, template.as_deref(), || {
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
        crate::cmd::util::page_text(&ctx.out, text.trim_end())
            .expect("paging log text does not fail");
    })
}

/// Explain why `logs` found nothing, naming the pipelines that do exist.
fn no_stage_hint(sn: &str, summary: &RunSummary) -> String {
    if summary.pipelines.is_empty() {
        return format!("run {sn} has not reported any pipeline yet");
    }
    let known: Vec<String> = summary
        .pipelines
        .iter()
        .map(|p| {
            let names: Vec<&str> = p.stages.iter().map(|s| s.display_name()).collect();
            if names.is_empty() {
                p.display_name().to_string()
            } else {
                format!("{} ({})", p.display_name(), names.join(", "))
            }
        })
        .collect();
    format!(
        "no matching stage for run {sn}. available: {}",
        known.join("; ")
    )
}
/// Join the `content` array of a stage result into printable text.
///
/// Elements are normally log lines, but some stages emit objects; render those
/// as their `content`/`text` field when present, else as compact JSON.
fn stage_content(detail: &BuildStage) -> String {
    let mut lines: Vec<String> = Vec::new();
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
    let mut text = lines.join("\n");
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

/// Poll until the run reaches a terminal state, discarding the statuses.
async fn wait_for_terminal(ctx: &Context, repo: &crate::repo::RepoRef, sn: &str) -> Result<()> {
    let path = ctx.repo_path(repo, &format!("build/status/{sn}"));
    loop {
        let status: BuildStatus = ctx.client.get(&path, &[]).await?;
        let overall = normalize_status(status.status.as_deref());
        if is_terminal(Some(&overall)) {
            return Ok(());
        }
        ctx.out.note(format!("waiting for {sn} · {overall}"));
        tokio::time::sleep(std::time::Duration::from_secs(DEFAULT_WATCH_INTERVAL)).await;
    }
}

/// Case-insensitive match against either an id or a name.
fn matches_any(want: &str, id: Option<&str>, name: Option<&str>) -> bool {
    let want = want.trim().to_lowercase();
    [id, name]
        .into_iter()
        .flatten()
        .any(|v| v.trim().to_lowercase() == want)
}

async fn rerun(args: &RerunArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let env = parse_env(&args.env)?;
    let event = args.event.trim();
    if !is_api_trigger_event(event) {
        return Err(Error::Usage {
            message: format!(
                "invalid event {event}: must be api_trigger or start with api_trigger_"
            ),
        });
    }

    let mut branch = opt(args.branch.as_deref());
    let mut sha = opt(args.sha.as_deref());
    if let Some(sn) = opt(args.sn.as_deref()) {
        // Re-running an existing build: inherit its ref and commit so the new
        // run builds the same thing, unless the user overrode either.
        let prior = fetch_run(ctx, &repo, &sn).await?;
        if branch.is_none() {
            branch = opt(prior.source_ref.as_deref()).or_else(|| opt(prior.target_ref.as_deref()));
        }
        if sha.is_none() {
            sha = opt(prior.sha.as_deref());
        }
    }
    // Inside a pipeline, default to whatever is being built right now.
    if branch.is_none() {
        branch = env_var(BUILD_BRANCH_ENV);
    }
    if sha.is_none() {
        sha = env_var(BUILD_SHA_ENV);
    }

    let body = StartBuildBody {
        branch,
        sha,
        tag: opt(args.tag.as_deref()),
        event: event.to_string(),
        title: opt(args.title.as_deref()),
        env,
        sync: if args.sync {
            Some("true".to_string())
        } else {
            None
        },
    };

    let path = ctx.repo_path(&repo, "build/start");
    let result: StartBuild = ctx.client.post(&path, &body).await?;
    if result.success == Some(false) {
        return Err(Error::Api {
            status: 0,
            code: None,
            message: result
                .message
                .clone()
                .unwrap_or_else(|| format!("could not start build for {}", repo.slug())),
            url: None,
        });
    }

    let sn = opt(result.sn.as_deref()).unwrap_or_else(|| "-".to_string());
    let url = match result.build_log_url.as_deref() {
        Some(u) if !u.trim().is_empty() => u.trim().to_string(),
        _ => ctx.repo_url(&repo, &format!("build/logs/{sn}")),
    };
    let target = describe_target(&body);
    let message = result.message.clone();
    emit_value(ctx, &result, &args.out, || {
        ctx.out.line(format!("started run {sn} on {repo}{target}"));
        if let Some(m) = message.as_deref().filter(|m| !m.trim().is_empty()) {
            ctx.out.line(m.trim());
        }
        ctx.out.line(url);
    })
}

fn describe_target(body: &StartBuildBody) -> String {
    if let Some(tag) = body.tag.as_deref() {
        return format!(" at tag {tag}");
    }
    let mut out = String::new();
    if let Some(branch) = body.branch.as_deref() {
        out.push_str(&format!(" on {branch}"));
    }
    if let Some(sha) = body.sha.as_deref() {
        let short = if sha.len() > 8 { &sha[..8] } else { sha };
        out.push_str(&format!(" @ {short}"));
    }
    out
}

async fn cancel(args: &CancelArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let sn = resolve_sn(args.sn.as_deref())?;
    let path = ctx.repo_path(&repo, &format!("build/stop/{sn}"));
    let result: StartBuild = ctx.client.post_empty(&path).await?;
    if result.success == Some(false) {
        return Err(Error::Api {
            status: 0,
            code: None,
            message: result
                .message
                .clone()
                .unwrap_or_else(|| format!("could not stop run {sn}")),
            url: None,
        });
    }
    emit_value(ctx, &result, &args.out, || {
        ctx.out.line(format!("stopped run {sn} in {repo}"));
    })
}

async fn delete(args: &DeleteArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let sn = resolve_sn(args.sn.as_deref())?;
    if !args.yes {
        let prompt = format!("delete the log of run {sn} in {repo}?");
        match crate::cmd::util::confirm(&prompt, false)? {
            Some(true) => {}
            _ => return Err(Error::Canceled),
        }
    }
    let path = ctx.repo_path(&repo, &format!("build/logs/{sn}"));
    ctx.client.delete_empty(&path).await?;
    let value = serde_json::json!({ "sn": sn, "deleted": true });
    emit_value(ctx, &value, &args.out, || {
        ctx.out.line(format!("deleted log of run {sn} in {repo}"));
    })
}

// ---------------------------------------------------------------------------
// shared lookups
// ---------------------------------------------------------------------------

/// Resolve the build serial number from the argument or `CNB_BUILD_ID`.
fn resolve_sn(flag: Option<&str>) -> Result<String> {
    if let Some(sn) = opt(flag) {
        return Ok(sn);
    }
    if let Some(sn) = env_var(BUILD_SN_ENV) {
        return Ok(sn);
    }
    Err(Error::Usage {
        message: format!("no run specified: pass a build SN as an argument, or set {BUILD_SN_ENV}"),
    })
}

/// Read a CNB pipeline env var, treating blank as unset.
fn env_var(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Fetch one run's history row so `rerun <sn>` can inherit its ref.
async fn fetch_run(ctx: &Context, repo: &crate::repo::RepoRef, sn: &str) -> Result<PipelineRun> {
    let path = ctx.repo_path(repo, "build/logs");
    let page: BuildLogsPage = ctx
        .client
        .get(&path, &[("sn", sn.to_string()), ("page_size", "1".into())])
        .await?;
    match page.data.into_iter().next() {
        Some(run) => Ok(run),
        None => Err(Error::Api {
            status: 404,
            code: None,
            message: format!("run {sn} not found in {}", repo.slug()),
            url: None,
        }),
    }
}

/// Combine a raw status response into the shape commands render.
fn summarize(sn: &str, status: &BuildStatus) -> RunSummary {
    RunSummary {
        sn: sn.to_string(),
        status: status.status.clone(),
        pipelines: parse_pipelines(status.pipelines_status.as_ref()),
        raw_pipelines: status.pipelines_status.clone(),
    }
}

/// `api_trigger` or `api_trigger_*`, per the platform contract.
fn is_api_trigger_event(event: &str) -> bool {
    event == "api_trigger" || event.starts_with("api_trigger_")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list_args() -> ListArgs {
        ListArgs {
            repo: None,
            status: None,
            event: None,
            branch: None,
            target: None,
            sha: None,
            user: None,
            user_id: None,
            created_after: None,
            created_before: None,
            out: crate::cli::OutputArgs::default(),
        }
    }

    #[test]
    fn run_subtree_passes_clap_debug_assert() {
        // Catches flags that collide with the flattened OutputArgs (`-t` for
        // --template, `-L`, `-R`); duplicate shorts abort clap at runtime
        // rather than failing to compile, so assert on the built command.
        let tree = crate::cli::build();
        let run = tree
            .get_subcommands()
            .find(|c| c.get_name() == "run")
            .expect("run subcommand")
            .clone();
        run.debug_assert();
    }

    #[test]
    fn logs_query_maps_flags_to_wire_names() {
        let mut args = list_args();
        args.status = Some(" success ".into());
        args.branch = Some("dev".into());
        args.user = Some("alice".into());
        args.created_after = Some("2026-01-01".into());
        args.created_before = Some("2026-02-01".into());
        args.sha = Some("   ".into());

        let q = logs_query(&args);
        assert_eq!(q.status.as_deref(), Some("success"));
        assert_eq!(q.source_ref.as_deref(), Some("dev"));
        assert_eq!(q.user_name.as_deref(), Some("alice"));
        assert_eq!(q.create_time.as_deref(), Some("2026-01-01"));
        assert_eq!(q.end_time.as_deref(), Some("2026-02-01"));
        // Blank flags must not become `?sha=`.
        assert_eq!(q.sha, None);

        let pairs = logs_query_pairs(&q);
        let keys: Vec<&str> = pairs.iter().map(|(k, _)| *k).collect();
        assert_eq!(
            keys,
            vec!["status", "sourceRef", "userName", "createTime", "endTime"]
        );
    }

    #[test]
    fn logs_query_serializes_camel_case_json_keys() {
        let mut args = list_args();
        args.branch = Some("dev".into());
        args.user_id = Some("42".into());
        let value = serde_json::to_value(logs_query(&args)).unwrap();
        assert_eq!(value["sourceRef"], serde_json::json!("dev"));
        assert_eq!(value["userId"], serde_json::json!("42"));
        // Unset filters are omitted rather than sent as null.
        assert!(value.get("sha").is_none());
    }

    #[test]
    fn build_logs_page_reads_the_data_envelope() {
        let body = r#"{
            "data": [
                {"sn":"cnb-1qa-1i3f5ecau","status":"success","event":"push",
                 "sourceRef":"main","duration":65000,"createTime":"2026-08-01T10:00:00Z"},
                {"sn":"cnb-1qa-1i3f5ecav","status":"error"}
            ],
            "total": 2,
            "timestamp": 1780000000
        }"#;
        let page: BuildLogsPage = serde_json::from_str(body).unwrap();
        assert_eq!(page.data.len(), 2);
        assert_eq!(page.total, Some(2));
        assert_eq!(page.timestamp, Some(1780000000));
        assert_eq!(page.data[0].sn.as_deref(), Some("cnb-1qa-1i3f5ecau"));
        assert_eq!(run_ref(&page.data[0]), "main");
    }

    #[test]
    fn bare_array_response_is_reported_not_swallowed() {
        // A server-side change back to a plain array must surface as a decode
        // error, never as a silent "no pipeline runs found".
        let body = r#"[{"sn":"cnb-1","status":"pending"}]"#;
        let err = decode_logs_page(body).unwrap_err();
        assert!(matches!(err, Error::Decode { .. }), "got {err:?}");
        assert!(err.to_string().contains("expected {\"data\""));
    }

    #[test]
    fn empty_envelope_yields_no_rows() {
        let page = decode_logs_page(r#"{"data":[],"total":0}"#).unwrap();
        assert!(page.data.is_empty());
        assert_eq!(page.total, Some(0));
    }

    #[test]
    fn parse_env_accepts_repeatable_pairs_and_values_with_equals() {
        let pairs = vec![
            "FOO=bar".to_string(),
            "URL=https://x/?a=1&b=2".to_string(),
            "EMPTY=".to_string(),
            " spaced = yes ".to_string(),
        ];
        let env = parse_env(&pairs).unwrap();
        assert_eq!(env["FOO"], "bar");
        // Values are verbatim; only the key is trimmed.
        assert_eq!(env["spaced"], " yes ");
        assert_eq!(env["EMPTY"], "");
    }

    #[test]
    fn parse_env_rejects_entries_without_a_separator() {
        let err = parse_env(&["NOEQUALS".to_string()]).unwrap_err();
        assert!(matches!(err, Error::Usage { .. }));
        assert!(err.to_string().contains("KEY=VALUE"));
    }

    #[test]
    fn parse_env_rejects_an_empty_key() {
        let err = parse_env(&["=v".to_string()]).unwrap_err();
        assert!(matches!(err, Error::Usage { .. }));
    }

    #[test]
    fn start_build_body_omits_unset_fields_and_uses_string_sync() {
        let body = StartBuildBody {
            branch: Some("main".into()),
            sha: None,
            tag: None,
            event: "api_trigger".into(),
            title: None,
            env: BTreeMap::new(),
            sync: None,
        };
        let value = serde_json::to_value(&body).unwrap();
        assert_eq!(value["branch"], serde_json::json!("main"));
        assert_eq!(value["event"], serde_json::json!("api_trigger"));
        assert!(value.get("sha").is_none());
        assert!(value.get("sync").is_none());

        let mut body = body;
        body.sync = Some("true".into());
        let value = serde_json::to_value(&body).unwrap();
        assert_eq!(value["sync"], serde_json::json!("true"));
    }

    #[test]
    fn event_names_are_validated() {
        assert!(is_api_trigger_event("api_trigger"));
        assert!(is_api_trigger_event("api_trigger_deploy"));
        assert!(!is_api_trigger_event("api-trigger"));
        assert!(!is_api_trigger_event("push"));
        assert!(!is_api_trigger_event("api_triggerX"));
    }

    #[test]
    fn terminal_statuses_stop_the_watch_loop() {
        for s in [
            "success", "error", "failure", "failed", "cancel", "canceled",
        ] {
            assert!(is_terminal(Some(s)), "{s} should be terminal");
        }
        for s in ["pending", "start", "running", "waiting"] {
            assert!(!is_terminal(Some(s)), "{s} should not be terminal");
        }
        assert!(!is_terminal(None));
        assert!(!is_terminal(Some("")));
    }

    #[test]
    fn statuses_are_normalized_for_display_and_comparison() {
        assert_eq!(normalize_status(Some("canceled")), "cancel");
        assert_eq!(normalize_status(Some("cancelled")), "cancel");
        assert_eq!(normalize_status(Some("failed")), "error");
        assert_eq!(normalize_status(Some("success")), "success");
        assert_eq!(normalize_status(None), "-");
        assert_eq!(normalize_status(Some("  ")), "-");
    }

    #[test]
    fn pipelines_status_object_is_flattened_in_key_order() {
        let body = r#"{
            "status": "error",
            "pipelinesStatus": {
                "zeta": {"id":"p2","status":"success","duration":100,
                         "stages":[{"id":"s1","name":"build","status":"success"}]},
                "alpha": {"id":"p1","status":"error","duration":200}
            }
        }"#;
        let status: BuildStatus = serde_json::from_str(body).unwrap();
        let summary = summarize("cnb-1", &status);
        let names: Vec<&str> = summary.pipelines.iter().map(|p| p.display_name()).collect();
        assert_eq!(names, vec!["alpha", "zeta"]);
        assert_eq!(summary.pipelines[0].id.as_deref(), Some("p1"));
        assert_eq!(summary.pipelines[1].stages[0].display_name(), "build");
    }

    #[test]
    fn pipelines_status_array_form_is_accepted() {
        let body = r#"{"status":"pending","pipelinesStatus":[{"name":"p","status":"pending"}]}"#;
        let status: BuildStatus = serde_json::from_str(body).unwrap();
        let summary = summarize("cnb-1", &status);
        assert_eq!(summary.pipelines.len(), 1);
        assert_eq!(summary.pipelines[0].display_name(), "p");
    }

    #[test]
    fn pipeline_keys_fall_back_to_names() {
        let body =
            r#"{"pipelinesStatus":{"beta":{"status":"running","stages":[{"name":"test"}]}}}"#;
        let status: BuildStatus = serde_json::from_str(body).unwrap();
        let pipeline = &summarize("cnb-1", &status).pipelines[0];
        // No `id` in the payload: the map key stands in for the URL segment.
        assert_eq!(pipeline.key(), "beta");
        assert_eq!(pipeline.stages[0].key(), "test");
    }

    #[test]
    fn durations_render_compactly() {
        assert_eq!(format_duration(None), "-");
        assert_eq!(format_duration(Some(-1)), "-");
        assert_eq!(format_duration(Some(0)), "0ms");
        assert_eq!(format_duration(Some(250)), "250ms");
        assert_eq!(format_duration(Some(1_000)), "1s");
        assert_eq!(format_duration(Some(65_000)), "1m 05s");
        assert_eq!(format_duration(Some(3_724_000)), "1h 02m 04s");
    }

    #[test]
    fn stage_content_joins_lines_and_unwraps_objects() {
        let body = r#"{
            "id":"s1","name":"build","status":"success","duration":10,
            "content":["first","second", {"content":"third"}, {"other":1}, 7]
        }"#;
        let detail: BuildStage = serde_json::from_str(body).unwrap();
        let text = stage_content(&detail);
        assert_eq!(text, "first\nsecond\nthird\n{\"other\":1}\n7\n");
    }

    #[test]
    fn stage_content_handles_an_empty_log() {
        let detail: BuildStage = serde_json::from_str(r#"{"content":[]}"#).unwrap();
        assert_eq!(stage_content(&detail), "");
    }

    #[test]
    fn stage_matching_is_case_insensitive_on_id_or_name() {
        let body = r#"{"pipelinesStatus":{"p":{"id":"PID-1","name":"Build","stages":[
            {"id":"STAGE-1","name":"Compile"}]}}}"#;
        let status: BuildStatus = serde_json::from_str(body).unwrap();
        let stage = &summarize("cnb-1", &status).pipelines[0].stages[0];
        assert!(matches_any(
            "compile",
            stage.id.as_deref(),
            stage.name.as_deref()
        ));
        assert!(matches_any(
            "STAGE-1",
            stage.id.as_deref(),
            stage.name.as_deref()
        ));
        assert!(matches_any(
            " stage-1 ",
            stage.id.as_deref(),
            stage.name.as_deref()
        ));
        assert!(!matches_any(
            "lint",
            stage.id.as_deref(),
            stage.name.as_deref()
        ));
    }

    #[test]
    fn watch_interval_is_clamped() {
        assert_eq!(normalize_interval(0), 1);
        assert_eq!(normalize_interval(5), 5);
        assert_eq!(normalize_interval(100_000), 3600);
    }

    #[test]
    fn watch_signature_changes_when_a_stage_moves() {
        let base = r#"{"status":"pending","pipelinesStatus":{"p":{"name":"p","status":"pending",
            "stages":[{"name":"build","status":"pending"}]}}}"#;
        let moved = r#"{"status":"pending","pipelinesStatus":{"p":{"name":"p","status":"pending",
            "stages":[{"name":"build","status":"success"}]}}}"#;
        let a: BuildStatus = serde_json::from_str(base).unwrap();
        let b: BuildStatus = serde_json::from_str(moved).unwrap();
        let sa = signature(&summarize("cnb-1", &a));
        let sb = signature(&summarize("cnb-1", &b));
        assert_ne!(sa, sb);
        // Same payload → same signature, so the loop does not redraw.
        let c: BuildStatus = serde_json::from_str(base).unwrap();
        assert_eq!(sa, signature(&summarize("cnb-1", &c)));
    }

    #[test]
    fn start_build_response_parses() {
        let body = r#"{"sn":"cnb-i5o-1ht8e12hi","message":"success","success":true,
                       "buildLogUrl":"https://cnb.cool/a/b/-/build/logs/cnb-i5o-1ht8e12hi"}"#;
        let result: StartBuild = serde_json::from_str(body).unwrap();
        assert_eq!(result.sn.as_deref(), Some("cnb-i5o-1ht8e12hi"));
        assert_eq!(result.success, Some(true));
        assert!(result.build_log_url.is_some());
    }

    #[test]
    fn describe_target_summarizes_the_requested_ref() {
        let mut body = StartBuildBody::default();
        assert_eq!(describe_target(&body), "");

        body.branch = Some("main".into());
        assert_eq!(describe_target(&body), " on main");

        body.sha = Some("abcdef1234567890".into());
        assert_eq!(describe_target(&body), " on main @ abcdef12");

        body.tag = Some("v1.0.0".into());
        assert_eq!(describe_target(&body), " at tag v1.0.0");
    }

    #[test]
    fn run_ref_prefers_the_source_branch() {
        let run: PipelineRun =
            serde_json::from_str(r#"{"sourceRef":"feature","targetRef":"main"}"#).unwrap();
        assert_eq!(run_ref(&run), "feature");

        // PR events populate only the target ref.
        let run: PipelineRun = serde_json::from_str(r#"{"targetRef":"main"}"#).unwrap();
        assert_eq!(run_ref(&run), "main");

        let run: PipelineRun = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(run_ref(&run), "-");
    }

    #[test]
    fn short_shas_are_not_truncated_further() {
        let body = StartBuildBody {
            sha: Some("abc".into()),
            ..Default::default()
        };
        assert_eq!(describe_target(&body), " @ abc");
    }

    #[test]
    fn sn_arg_wins_over_the_pipeline_env_var() {
        // `resolve_sn` reads CNB_BUILD_ID only when no argument is given.
        assert_eq!(resolve_sn(Some("cnb-given")).unwrap(), "cnb-given");
        // A bare `#` prefix is not meaningful for build SNs; pass-through.
        assert_eq!(resolve_sn(Some("  cnb-x  ")).unwrap(), "cnb-x");
    }

    #[test]
    fn run_logs_serialize_for_json_output() {
        let value = RunLogs {
            sn: "cnb-1".into(),
            status: "success".into(),
            stages: vec![StageLog {
                pipeline: "build".into(),
                stage: "compile".into(),
                status: "success".into(),
                log: "ok\n".into(),
            }],
        };
        let json = serde_json::to_value(&value).unwrap();
        assert_eq!(json["sn"], serde_json::json!("cnb-1"));
        assert_eq!(json["stages"][0]["stage"], serde_json::json!("compile"));
        assert_eq!(json["stages"][0]["log"], serde_json::json!("ok\n"));
    }

    #[test]
    fn no_stage_hint_names_the_available_pipelines() {
        let status: BuildStatus =
            serde_json::from_str(r#"{"status":"success","pipelinesStatus":{"p":{"name":"p","stages":[{"name":"build"},{"name":"test"}]}}}"#)
                .unwrap();
        let summary = summarize("cnb-1", &status);
        assert_eq!(
            no_stage_hint("cnb-1", &summary),
            "no matching stage for run cnb-1. available: p (build, test)"
        );

        let empty = RunSummary::default();
        assert_eq!(
            no_stage_hint("cnb-1", &empty),
            "run cnb-1 has not reported any pipeline yet"
        );
    }
}
