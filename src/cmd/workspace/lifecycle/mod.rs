//! Cloud-Native Workspace lifecycle commands, profiles, logs, and shared target resolution.

mod logs;
mod manage;
mod profile;
mod up;

use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{env, fs};

use indicatif::{ProgressBar, ProgressDrawTarget, ProgressStyle};
pub use logs::{LogsArgs, run_logs};
pub use manage::{
    DeleteArgs, ListArgs, StopArgs, ViewArgs, run_delete, run_list, run_stop, run_view,
};
pub use profile::{ProfileArgs, run_profile};
pub use up::{CreateArgs, RebuildArgs, run_create, run_rebuild};

use crate::api::model::BuildStatus;
use crate::cmd::run::{self, RunSummary, StageStatus};
use crate::cmd::workspace::image::CliLaunchOverrides;
use crate::cmd::workspace::model::{
    WorkspaceDetailResult, WorkspaceInfo, WorkspaceListResult, WorkspaceStopReq,
    WorkspaceStopResult,
};
use crate::cmd::{util, workspace};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::prompt;
use crate::repo::{self, RepoRef};

const DEFAULT_WAIT_TIMEOUT_SECS: u64 = 900;
const POLL_INTERVAL_MS: u64 = 2500;

/// Detect the active Git branch from `.git/HEAD` (or `CNB_BRANCH` fallback) without spawning `git`.
pub fn detect_local_branch(cwd: &Path) -> Option<String> {
    if let Some(root) = repo::find_repo_root(cwd) {
        let dot_git = root.join(".git");
        let git_dir: PathBuf = if dot_git.is_file() {
            let raw = fs::read_to_string(&dot_git).ok()?;
            let rel = raw.trim().strip_prefix("gitdir:")?.trim();
            let p = Path::new(rel);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                root.join(p)
            }
        } else {
            dot_git
        };
        let head = fs::read_to_string(git_dir.join("HEAD")).ok()?;
        if let Some(branch) = head.trim().strip_prefix("ref: refs/heads/") {
            let trimmed = branch.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    env::var("CNB_BRANCH")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Readiness state derived from `GET /{repo}/-/build/status/{sn}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildReadiness {
    /// Pipeline contains a `vscode:go` gate stage that has not completed yet.
    WaitingForVscodeGo { current_stage: String },
    /// Pipeline failed or was canceled before becoming usable.
    Failed { reason: String },
    /// No blocking `vscode:go` gate remains; caller may probe `workspace/detail/{sn}`.
    ReadyToProbeDetail { progress_hint: String },
}

/// Evaluate pipeline status respecting CNB's `vscode:go` delayed-entry contract.
pub fn evaluate_build_readiness(summary: &RunSummary) -> BuildReadiness {
    let overall = run::normalize_status(summary.status.as_deref());
    if matches!(overall.as_str(), "error" | "failure" | "cancel") {
        return BuildReadiness::Failed {
            reason: format!(
                "workspace pipeline {} ended with status `{overall}`",
                summary.sn
            ),
        };
    }

    let mut active_stage_label: Option<String> = None;

    for p in &summary.pipelines {
        let p_status = run::normalize_status(p.status.as_deref());
        if matches!(p_status.as_str(), "error" | "failure" | "cancel") {
            return BuildReadiness::Failed {
                reason: format!(
                    "pipeline `{}` ended with status `{p_status}`",
                    p.name.as_deref().or(p.id.as_deref()).unwrap_or("vscode")
                ),
            };
        }

        if let Some(go_idx) = p.stages.iter().position(is_vscode_go_stage) {
            for (idx, stage) in p.stages[..=go_idx].iter().enumerate() {
                let st = run::normalize_status(stage.status.as_deref());
                let name = stage
                    .name
                    .as_deref()
                    .or(stage.id.as_deref())
                    .unwrap_or("stage");
                if matches!(st.as_str(), "error" | "failure" | "cancel") {
                    return BuildReadiness::Failed {
                        reason: format!("pre-entry stage `{name}` failed with status `{st}`"),
                    };
                }
                if idx == go_idx && st != "success" {
                    let current = p.stages[..=go_idx]
                        .iter()
                        .find(|s| {
                            let sst = run::normalize_status(s.status.as_deref());
                            !matches!(sst.as_str(), "success" | "skipped")
                        })
                        .and_then(|s| s.name.as_deref().or(s.id.as_deref()))
                        .unwrap_or("vscode:go")
                        .to_string();
                    return BuildReadiness::WaitingForVscodeGo {
                        current_stage: current,
                    };
                }
            }
        }

        if active_stage_label.is_none() {
            active_stage_label = p
                .stages
                .iter()
                .find(|s| {
                    let st = run::normalize_status(s.status.as_deref());
                    matches!(st.as_str(), "running" | "pending" | "waiting")
                })
                .and_then(|s| s.name.as_deref().or(s.id.as_deref()))
                .map(ToOwned::to_owned);
        }
    }

    let progress_hint = match active_stage_label {
        Some(stage) => format!("{overall} · {stage}"),
        None => overall,
    };
    BuildReadiness::ReadyToProbeDetail { progress_hint }
}

fn is_vscode_go_stage(stage: &StageStatus) -> bool {
    [stage.name.as_deref(), stage.id.as_deref()]
        .into_iter()
        .flatten()
        .any(|s| {
            let lower = s.trim().to_lowercase();
            lower == "vscode:go" || lower.ends_with("/vscode:go")
        })
}

/// Stop a workspace by its serial number (`POST /workspace/stop`).
pub async fn stop_workspace_by_sn(ctx: &Context, sn: &str) -> Result<WorkspaceStopResult> {
    let req = WorkspaceStopReq {
        sn: Some(sn.to_string()),
        pipeline_id: None,
    };
    ctx.client.post("/workspace/stop", &req).await
}

/// Resolve a target workspace for `ssh`, `exec`, `cp`, `sync`, `open`, `code`, and `ports`.
pub async fn resolve_workspace_target(
    ctx: &Context,
    repo_flag: Option<&str>,
    branch_flag: Option<&str>,
    sn_flag: Option<&str>,
    auto_start: bool,
    profile: Option<&str>,
) -> Result<(RepoRef, String, WorkspaceDetailResult)> {
    let clean_sn = workspace::non_empty(sn_flag);
    let clean_branch = workspace::non_empty(branch_flag);
    let explicit_repo = workspace::non_empty(repo_flag.or(ctx.repo_override.as_deref()));

    if let Some(sn) = clean_sn {
        let repo_ref = match ctx.repo_with_env(repo_flag).await {
            Ok(r) => r,
            Err(_) => {
                let all = fetch_workspaces(ctx, None, None, None, Some(100)).await?;
                let found = all
                    .into_iter()
                    .find(|w| {
                        w.sn.as_deref() == Some(sn) || w.pipeline_id.as_deref() == Some(sn)
                    })
                    .ok_or_else(|| Error::Usage {
                        message: format!(
                            "could not determine repository for workspace `{sn}`; pass `-R OWNER/REPO`"
                        ),
                    })?;
                parse_workspace_repo(&found)?
            }
        };

        let enc_sn = util::encode_segment(sn);
        let detail_path = ctx.repo_path(&repo_ref, &format!("workspace/detail/{enc_sn}"));
        if let Some(detail) = ctx
            .client
            .get::<WorkspaceDetailResult>(&detail_path, &[])
            .await
            .ok()
            .filter(WorkspaceDetailResult::is_ready)
        {
            return Ok((repo_ref, sn.to_string(), detail));
        }

        let records = fetch_workspaces(ctx, Some(&repo_ref.slug()), None, None, Some(50))
            .await
            .unwrap_or_default();
        if let Some(rec) = records.iter().find(|w| {
            (w.sn.as_deref() == Some(sn) || w.pipeline_id.as_deref() == Some(sn)) && !w.is_running()
        }) {
            if auto_start {
                let target_branch = clean_branch.or(rec.branch.as_deref());
                return auto_start_and_wait(ctx, &repo_ref, target_branch, profile).await;
            }
            return Err(Error::Usage {
                message: format!(
                    "workspace `{sn}` is closed; start a new one with `cnb ws up` or pass `--auto-start`"
                ),
            });
        }

        let detail =
            wait_for_workspace_ready(ctx, &repo_ref, sn, DEFAULT_WAIT_TIMEOUT_SECS, false).await?;
        return Ok((repo_ref, sn.to_string(), detail));
    }

    let repo_opt = if explicit_repo.is_some() {
        Some(ctx.repo_with_env(repo_flag).await?)
    } else {
        ctx.repo_with_env(None).await.ok()
    };

    let desired_branch: Option<String> = if let Some(b) = clean_branch {
        Some(b.to_string())
    } else if explicit_repo.is_none() {
        detect_local_branch(&ctx.cwd)
    } else {
        None
    };

    let running = fetch_workspaces(
        ctx,
        repo_opt.as_ref().map(RepoRef::slug).as_deref(),
        clean_branch,
        Some("running"),
        Some(50),
    )
    .await?;

    let chosen: WorkspaceInfo = if let Some(ref want_branch) = desired_branch {
        if let Some(exact) = running
            .iter()
            .find(|w| w.branch.as_deref() == Some(want_branch.as_str()))
        {
            exact.clone()
        } else if auto_start {
            let repo_ref = match repo_opt {
                Some(r) => r,
                None => ctx.repo_with_env(repo_flag).await?,
            };
            return auto_start_and_wait(ctx, &repo_ref, Some(want_branch), profile).await;
        } else if clean_branch.is_some() {
            return Err(Error::Usage {
                message: format!(
                    "no running workspace found on branch `{want_branch}`; start one with `cnb ws up -b {want_branch}` or pass `--auto-start`"
                ),
            });
        } else if running.is_empty() {
            return Err(Error::Usage {
                message: format!(
                    "no running workspace found for branch `{want_branch}`; start one with `cnb ws up` or pass `--auto-start`"
                ),
            });
        } else if running.len() == 1 && !prompt::is_interactive() {
            running[0].clone()
        } else {
            select_workspace("Select a running workspace", &running)?
        }
    } else if running.is_empty() {
        if auto_start {
            let repo_ref = match repo_opt {
                Some(r) => r,
                None => ctx.repo_with_env(repo_flag).await?,
            };
            return auto_start_and_wait(ctx, &repo_ref, None, profile).await;
        }
        return Err(Error::Usage {
            message:
                "no running workspace found; start one with `cnb ws up` or pass `--auto-start`"
                    .into(),
        });
    } else if running.len() == 1 {
        running[0].clone()
    } else {
        select_workspace("Select a running workspace", &running)?
    };

    let sn = chosen
        .primary_sn()
        .ok_or_else(|| Error::Decode {
            what: "workspace/list".into(),
            message: "running workspace entry is missing `sn`".into(),
        })?
        .to_string();
    let repo_ref = match repo_opt {
        Some(r) => r,
        None => parse_workspace_repo(&chosen)?,
    };
    let detail =
        wait_for_workspace_ready(ctx, &repo_ref, &sn, DEFAULT_WAIT_TIMEOUT_SECS, false).await?;
    Ok((repo_ref, sn, detail))
}

async fn auto_start_and_wait(
    ctx: &Context,
    repo_ref: &RepoRef,
    branch: Option<&str>,
    profile: Option<&str>,
) -> Result<(RepoRef, String, WorkspaceDetailResult)> {
    let overrides = CliLaunchOverrides {
        profile: profile.map(ToOwned::to_owned),
        ..CliLaunchOverrides::default()
    };
    let target_branch = up::resolve_launch_branch(ctx, repo_ref, branch, true).await;
    ctx.out.note(format!(
        "Auto-starting workspace for {} on branch `{target_branch}`...",
        repo_ref.slug()
    ));
    let launched =
        up::launch_workspace(ctx, repo_ref, Some(&target_branch), None, &overrides).await?;
    let sn = up::resolve_launched_sn(ctx, repo_ref, Some(&target_branch), launched.sn.as_deref())
        .await?;
    let detail =
        wait_for_workspace_ready(ctx, repo_ref, &sn, DEFAULT_WAIT_TIMEOUT_SECS, false).await?;
    Ok((repo_ref.clone(), sn, detail))
}

fn parse_workspace_repo(info: &WorkspaceInfo) -> Result<RepoRef> {
    if let Some(slug) = workspace::non_empty(info.slug.as_deref()) {
        return repo::parse_slug(slug);
    }
    if let Some(url) = workspace::non_empty(info.repo_url.as_deref()) {
        if let Some(r) = repo::parse_repo_url(url) {
            return Ok(r);
        }
        return repo::parse_slug(url);
    }
    Err(Error::Usage {
        message: "workspace entry does not carry a repository slug; pass `-R OWNER/REPO`".into(),
    })
}

fn select_workspace(title: &str, items: &[WorkspaceInfo]) -> Result<WorkspaceInfo> {
    let labels: Vec<String> = items
        .iter()
        .map(|w| {
            format!(
                "{} · {} ({}) [{}]",
                util::dash(w.primary_sn()),
                util::dash(w.slug.as_deref()),
                util::dash(w.branch.as_deref()),
                util::dash(w.status.as_deref()),
            )
        })
        .collect();
    let idx = prompt::select_one(title, &labels)?;
    Ok(items[idx].clone())
}

fn make_spinner(initial_msg: &str) -> ProgressBar {
    let pb = if io::stderr().is_terminal() {
        ProgressBar::with_draw_target(None, ProgressDrawTarget::stderr())
    } else {
        ProgressBar::hidden()
    };
    if let Ok(style) = ProgressStyle::with_template("{spinner:.cyan} {msg}") {
        pb.set_style(style.tick_strings(&["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]));
    }
    pb.set_message(initial_msg.to_string());
    pb.enable_steady_tick(Duration::from_millis(100));
    pb
}

/// Poll build status and workspace detail until `vscode:go` succeeds and endpoints are ready.
pub async fn wait_for_workspace_ready(
    ctx: &Context,
    repo_ref: &RepoRef,
    sn: &str,
    timeout_secs: u64,
    require_ssh: bool,
) -> Result<WorkspaceDetailResult> {
    let enc_sn = util::encode_segment(sn);
    let detail_path = ctx.repo_path(repo_ref, &format!("workspace/detail/{enc_sn}"));
    let status_path = ctx.repo_path(repo_ref, &format!("build/status/{enc_sn}"));

    let fast_can_probe = match ctx.client.get::<BuildStatus>(&status_path, &[]).await {
        Ok(status) => matches!(
            evaluate_build_readiness(&run::summarize(sn, &status)),
            BuildReadiness::ReadyToProbeDetail { .. }
        ),
        // Tokens without `repo-cnb-trigger:r` may still serve `workspace/detail/{sn}`
        Err(_) => true,
    };
    if fast_can_probe
        && let Some(detail) = ctx
            .client
            .get::<WorkspaceDetailResult>(&detail_path, &[])
            .await
            .ok()
            .filter(|d| d.is_ready() && (!require_ssh || d.has_ssh()))
    {
        return Ok(detail);
    }

    let spinner = make_spinner(&format!("Waiting for workspace {sn} to start..."));
    let start = Instant::now();
    let budget = timeout_secs.max(5);
    let mut first_webide_ready_at: Option<Instant> = None;

    loop {
        let mut can_probe_detail = true;

        if let Ok(status) = ctx.client.get::<BuildStatus>(&status_path, &[]).await {
            let summary = run::summarize(sn, &status);
            match evaluate_build_readiness(&summary) {
                BuildReadiness::Failed { reason } => {
                    spinner.finish_and_clear();
                    return Err(Error::Api {
                        status: 200,
                        code: None,
                        message: format!(
                            "{reason}. Inspect logs with `cnb ws logs {sn} -R {}`",
                            repo_ref.slug()
                        ),
                        url: None,
                    });
                }
                BuildReadiness::WaitingForVscodeGo { current_stage } => {
                    can_probe_detail = false;
                    spinner.set_message(format!(
                        "Workspace {sn} · waiting for `vscode:go` ({current_stage})..."
                    ));
                }
                BuildReadiness::ReadyToProbeDetail { progress_hint } => {
                    spinner.set_message(format!("Workspace {sn} · {progress_hint}..."));
                }
            }
        }

        if can_probe_detail
            && let Ok(detail) = ctx
                .client
                .get::<WorkspaceDetailResult>(&detail_path, &[])
                .await
            && should_accept_workspace_detail(
                &detail,
                require_ssh,
                &mut first_webide_ready_at,
                Instant::now(),
            )
        {
            spinner.finish_and_clear();
            return Ok(detail);
        }

        if start.elapsed().as_secs() >= budget {
            spinner.finish_and_clear();
            return Err(Error::Usage {
                message: format!(
                    "timed out after {budget}s waiting for workspace {sn} to become ready; check progress with `cnb ws logs {sn}`"
                ),
            });
        }

        tokio::time::sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
    }
}

fn should_accept_workspace_detail(
    detail: &WorkspaceDetailResult,
    require_ssh: bool,
    first_webide_ready_at: &mut Option<Instant>,
    now: Instant,
) -> bool {
    if !detail.is_ready() {
        return false;
    }
    if !require_ssh || detail.has_ssh() {
        return true;
    }
    if workspace::non_empty(detail.webide.as_deref()).is_some() {
        let first = *first_webide_ready_at.get_or_insert(now);
        return now.saturating_duration_since(first).as_secs() >= 6;
    }
    false
}

/// Wait for a standard build pipeline (such as `cnb ws image build --wait`) to finish.
pub(crate) async fn wait_for_build_terminal(
    ctx: &Context,
    repo_ref: &RepoRef,
    sn: &str,
    timeout_secs: u64,
) -> Result<String> {
    let enc_sn = util::encode_segment(sn);
    let status_path = ctx.repo_path(repo_ref, &format!("build/status/{enc_sn}"));
    let spinner = make_spinner(&format!("Watching build {sn}..."));
    let start = Instant::now();
    let budget = timeout_secs.max(5);

    loop {
        let status: BuildStatus = ctx.client.get(&status_path, &[]).await?;
        let summary = run::summarize(sn, &status);
        let overall = run::normalize_status(summary.status.as_deref());

        let active_stage = summary
            .pipelines
            .iter()
            .flat_map(|p| p.stages.iter())
            .find(|s| {
                matches!(
                    run::normalize_status(s.status.as_deref()).as_str(),
                    "running" | "pending"
                )
            })
            .and_then(|s| s.name.as_deref().or(s.id.as_deref()))
            .unwrap_or("running");
        spinner.set_message(format!("Build {sn} · {overall} ({active_stage})"));

        if run::is_terminal(Some(&overall)) {
            spinner.finish_and_clear();
            if overall != "success" {
                return Err(Error::Api {
                    status: 200,
                    code: None,
                    message: format!(
                        "build {sn} finished with status `{overall}`; inspect logs with `cnb run logs {sn} -R {}`",
                        repo_ref.slug()
                    ),
                    url: None,
                });
            }
            return Ok(overall);
        }

        if start.elapsed().as_secs() >= budget {
            spinner.finish_and_clear();
            return Err(Error::Usage {
                message: format!("timed out after {budget}s waiting for build {sn}"),
            });
        }
        tokio::time::sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
    }
}

struct ListQuery<'a> {
    slug: Option<&'a str>,
    branch: Option<&'a str>,
    status: Option<&'a str>,
    start: Option<&'a str>,
    end: Option<&'a str>,
    limit: Option<usize>,
    paginate_all: bool,
}

async fn fetch_workspaces(
    ctx: &Context,
    slug: Option<&str>,
    branch: Option<&str>,
    status: Option<&str>,
    limit: Option<usize>,
) -> Result<Vec<WorkspaceInfo>> {
    fetch_workspaces_full(
        ctx,
        ListQuery {
            slug,
            branch,
            status,
            start: None,
            end: None,
            limit,
            paginate_all: limit.is_none(),
        },
    )
    .await
}

async fn fetch_workspaces_full(ctx: &Context, query: ListQuery<'_>) -> Result<Vec<WorkspaceInfo>> {
    let mut base: Vec<(&str, String)> = Vec::new();
    if let Some(s) = workspace::non_empty(query.slug) {
        base.push(("slug", s.to_string()));
    }
    if let Some(b) = workspace::non_empty(query.branch) {
        base.push(("branch", b.to_string()));
    }
    if let Some(st) = workspace::non_empty(query.status).filter(|v| !v.eq_ignore_ascii_case("all"))
    {
        base.push(("status", st.to_string()));
    }
    if let Some(s) = workspace::non_empty(query.start) {
        base.push(("start", s.to_string()));
    }
    if let Some(e) = workspace::non_empty(query.end) {
        base.push(("end", e.to_string()));
    }

    if !query.paginate_all {
        let cap = query.limit.unwrap_or(20);
        let mut q = base;
        q.push(("page", "1".into()));
        q.push(("page_size", cap.clamp(1, 100).to_string()));
        let res: WorkspaceListResult = ctx.client.get("/workspace/list", &q).await?;
        let mut items = res.list;
        items.truncate(cap);
        return Ok(items);
    }

    let mut out: Vec<WorkspaceInfo> = Vec::new();
    let page_size = 100usize;
    let mut page = 1usize;
    loop {
        let mut q = base.clone();
        q.push(("page", page.to_string()));
        q.push(("page_size", page_size.to_string()));
        let res: WorkspaceListResult = ctx.client.get("/workspace/list", &q).await?;
        let got = res.list.len();
        let has_more = res.has_more.unwrap_or(got >= page_size);
        out.extend(res.list);

        if let Some(max) = query.limit.filter(|&m| out.len() >= m) {
            out.truncate(max);
            break;
        }
        if !has_more || got == 0 || page >= 100 {
            break;
        }
        page += 1;
    }
    Ok(out)
}

async fn resolve_existing_record(
    ctx: &Context,
    repo_flag: Option<&str>,
    branch_flag: Option<&str>,
    sn_flag: Option<&str>,
    explicit_repo: bool,
    running_only: bool,
) -> Result<(RepoRef, String, Option<WorkspaceInfo>)> {
    let clean_sn = workspace::non_empty(sn_flag);
    let clean_branch = workspace::non_empty(branch_flag);

    let repo_opt = if explicit_repo {
        Some(ctx.repo_with_env(repo_flag).await?)
    } else {
        ctx.repo_with_env(None).await.ok()
    };

    if let Some(sn) = clean_sn {
        let records = fetch_workspaces(
            ctx,
            repo_opt.as_ref().map(RepoRef::slug).as_deref(),
            None,
            None,
            Some(100),
        )
        .await
        .unwrap_or_default();
        let found = records
            .into_iter()
            .find(|w| w.sn.as_deref() == Some(sn) || w.pipeline_id.as_deref() == Some(sn));
        let repo_ref = match (repo_opt, found.as_ref()) {
            (Some(r), _) => r,
            (None, Some(w)) => parse_workspace_repo(w)?,
            (None, None) => ctx.repo_with_env(repo_flag).await?,
        };
        return Ok((repo_ref, sn.to_string(), found));
    }

    let status_filter = running_only.then_some("running");
    let records = fetch_workspaces(
        ctx,
        repo_opt.as_ref().map(RepoRef::slug).as_deref(),
        clean_branch,
        status_filter,
        Some(50),
    )
    .await?;

    if records.is_empty() {
        return Err(Error::Usage {
            message: if running_only {
                "no running workspace found; pass an explicit `SN` or start one with `cnb ws up`"
                    .into()
            } else {
                "no workspace found; pass an explicit `SN` or start one with `cnb ws up`".into()
            },
        });
    }

    let local_branch = if clean_branch.is_none() && !explicit_repo {
        detect_local_branch(&ctx.cwd)
    } else {
        clean_branch.map(ToOwned::to_owned)
    };

    // Prefer running on current branch -> latest closed on current branch -> sole running -> picker
    let chosen = if let Some(ref b) = local_branch {
        if let Some(w) = records
            .iter()
            .find(|w| w.is_running() && w.branch.as_deref() == Some(b.as_str()))
        {
            w.clone()
        } else if !running_only {
            if let Some(w) = records
                .iter()
                .find(|w| w.branch.as_deref() == Some(b.as_str()))
            {
                w.clone()
            } else if records.len() == 1 {
                records[0].clone()
            } else {
                select_workspace("Select a workspace", &records)?
            }
        } else if records.len() == 1 && !prompt::is_interactive() {
            records[0].clone()
        } else {
            select_workspace("Select a running workspace", &records)?
        }
    } else if records.len() == 1 {
        records[0].clone()
    } else {
        let running: Vec<&WorkspaceInfo> = records.iter().filter(|w| w.is_running()).collect();
        if let [only] = running.as_slice() {
            (*only).clone()
        } else {
            select_workspace("Select a workspace", &records)?
        }
    };

    let sn = chosen
        .primary_sn()
        .ok_or_else(|| Error::Decode {
            what: "workspace/list".into(),
            message: "workspace entry is missing `sn`".into(),
        })?
        .to_string();
    let repo_ref = match repo_opt {
        Some(r) => r,
        None => parse_workspace_repo(&chosen)?,
    };
    Ok((repo_ref, sn, Some(chosen)))
}

#[cfg(test)]
mod tests {
    use std::process;

    use super::*;
    use crate::cmd::run::PipelineStatus;

    #[test]
    fn vscode_go_readiness_gates_early_entry_and_detects_pre_gate_failure() {
        let waiting = RunSummary {
            sn: "cnb-1".into(),
            status: Some("pending".into()),
            pipelines: vec![PipelineStatus {
                id: Some("p1".into()),
                name: Some("vscode".into()),
                status: Some("pending".into()),
                duration: None,
                stages: vec![
                    StageStatus {
                        id: Some("s1".into()),
                        name: Some("install deps".into()),
                        status: Some("running".into()),
                        duration: None,
                    },
                    StageStatus {
                        id: Some("s2".into()),
                        name: Some("vscode:go".into()),
                        status: Some("pending".into()),
                        duration: None,
                    },
                ],
            }],
            logs: Vec::new(),
        };
        assert_eq!(
            evaluate_build_readiness(&waiting),
            BuildReadiness::WaitingForVscodeGo {
                current_stage: "install deps".into()
            }
        );

        let passed_gate = RunSummary {
            pipelines: vec![PipelineStatus {
                stages: vec![
                    StageStatus {
                        id: Some("s1".into()),
                        name: Some("install deps".into()),
                        status: Some("success".into()),
                        duration: None,
                    },
                    StageStatus {
                        id: Some("s2".into()),
                        name: Some("vscode:go".into()),
                        status: Some("success".into()),
                        duration: None,
                    },
                    StageStatus {
                        id: Some("s3".into()),
                        name: Some("dev server".into()),
                        status: Some("running".into()),
                        duration: None,
                    },
                ],
                ..waiting.pipelines[0].clone()
            }],
            ..waiting.clone()
        };
        assert!(matches!(
            evaluate_build_readiness(&passed_gate),
            BuildReadiness::ReadyToProbeDetail { .. }
        ));

        let pre_gate_failed = RunSummary {
            pipelines: vec![PipelineStatus {
                stages: vec![
                    StageStatus {
                        id: Some("s1".into()),
                        name: Some("install deps".into()),
                        status: Some("error".into()),
                        duration: None,
                    },
                    StageStatus {
                        id: Some("s2".into()),
                        name: Some("vscode:go".into()),
                        status: Some("pending".into()),
                        duration: None,
                    },
                ],
                ..waiting.pipelines[0].clone()
            }],
            ..waiting
        };
        assert!(matches!(
            evaluate_build_readiness(&pre_gate_failed),
            BuildReadiness::Failed { .. }
        ));
    }

    #[test]
    fn detects_local_branch_from_git_head() {
        let tmp = env::temp_dir().join(format!("cnb-ws-branch-test-{}", process::id()));
        let git_dir = tmp.join(".git");
        fs::create_dir_all(&git_dir).unwrap();
        fs::write(git_dir.join("HEAD"), "ref: refs/heads/feat/gpu-reuse\n").unwrap();
        assert_eq!(detect_local_branch(&tmp).as_deref(), Some("feat/gpu-reuse"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn ssh_grace_window_starts_from_first_webide_readiness_not_launch_time() {
        let t0 = Instant::now();
        let mut first_webide = None;
        let web_only = WorkspaceDetailResult {
            webide: Some("https://ws.cnb.space/?folder=/workspace".into()),
            ..WorkspaceDetailResult::default()
        };
        // Even if t0 is 30s after launch, first poll with webide starts the 6s grace timer
        assert!(!should_accept_workspace_detail(
            &web_only,
            true,
            &mut first_webide,
            t0
        ));
        assert!(!should_accept_workspace_detail(
            &web_only,
            true,
            &mut first_webide,
            t0 + Duration::from_secs(4)
        ));
        assert!(should_accept_workspace_detail(
            &web_only,
            true,
            &mut first_webide,
            t0 + Duration::from_secs(6)
        ));

        let with_ssh = WorkspaceDetailResult {
            ssh: Some("ssh -p 2201 cnb@cnb.space".into()),
            ..web_only
        };
        let mut fresh = None;
        assert!(should_accept_workspace_detail(
            &with_ssh, true, &mut fresh, t0
        ));
    }
}
