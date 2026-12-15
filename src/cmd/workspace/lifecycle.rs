//! Cloud-Native Workspace lifecycle commands & shared target resolution.
//!
//! Covers:
//! * `list` (`ls`) — query `GET /workspace/list` across or within repositories
//! * `view` (`info`) — inspect workspace metadata, backup state, and 15+ IDE URLs
//! * `create` (`up`, `start`) — standard `POST /{repo}/-/workspace/start` OR
//!   dynamic CPU/ARM64/GPU + 4-layer image reuse via `POST /{repo}/-/build/start`
//!   (`event: "api_trigger_cnb_ws"`), with `indicatif` stage spinner & `vscode:go` gating
//! * `stop` — `POST /workspace/stop`
//! * `rebuild` — `stop` (triggering file-keeper backup) -> `create` (restoring backup)
//! * `delete` (`rm`) — `POST /workspace/delete` with `--closed`, `--days`, and
//!   un-restored backup protection (`file_count > 0 && restore_id.is_empty()`)
//! * `logs` — inspect or follow (`-f`) pipeline stage logs for a workspace

use std::collections::BTreeMap;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::Args;
use comfy_table::Table;
use indicatif::{ProgressBar, ProgressDrawTarget, ProgressStyle};
use serde::Serialize;

use crate::api::model::{BuildStage, BuildStatus, Repository, StartBuild};
use crate::cmd::run::{
    RunLogs, RunSummary, StageLog, format_duration, is_terminal, normalize_status, parse_pipelines,
};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output::{num_cell, state_cell, text_cell};
use crate::repo::RepoRef;

use super::image::{
    CliLaunchOverrides, WS_API_TRIGGER_EVENT, detect_repo_env, generate_workspace_cnb_yml,
    resolve_launch_spec,
};
use super::model::{
    StartBuildReq, StartWorkspaceReq, StartWorkspaceResult, WorkspaceDeleteReq,
    WorkspaceDeleteResult, WorkspaceDetailResult, WorkspaceInfo, WorkspaceListResult,
    WorkspaceStopReq, WorkspaceStopResult,
};

/// Default timeout (15 minutes) when waiting for a workspace container & image build to become ready.
const DEFAULT_WAIT_TIMEOUT_SECS: u64 = 900;

/// Poll interval while waiting for workspace startup stages.
const POLL_INTERVAL_MS: u64 = 2500;

// ---------------------------------------------------------------------------
// CLI Argument Structs
// ---------------------------------------------------------------------------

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
    pub out: crate::cli::OutputArgs,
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
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Clone, Args)]
pub struct CreateArgs {
    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Branch or tag to launch the workspace on (defaults to active git branch or repo default)
    #[arg(short = 'b', long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Explicit Git ref (e.g. `refs/heads/main` or `refs/tags/v1.0.0`)
    #[arg(long = "ref", value_name = "GIT_REF")]
    pub git_ref: Option<String>,

    /// Apply a saved workspace compute & image profile from `~/.cnb/config.yml`
    #[arg(short = 'P', long, value_name = "PROFILE")]
    pub profile: Option<String>,

    /// Requested CPU cores (`1..=64` on amd64, `1..=16` on arm64; memory = cpus * 2 GiB)
    #[arg(long, value_name = "CORES")]
    pub cpus: Option<u32>,

    /// Runner architecture (`amd64` or `arm64`)
    #[arg(long, value_name = "ARCH")]
    pub arch: Option<String>,

    /// Schedule on a GPU development node (`cnb:arch:amd64:gpu`, 16c / 48GB VRAM)
    #[arg(long, conflicts_with = "gpu_l40")]
    pub gpu: bool,

    /// Schedule on an L40 GPU development node (`cnb:arch:amd64:gpu:L40`)
    #[arg(long)]
    pub gpu_l40: bool,

    /// Enable Docker-in-Docker service (`services: [docker]`) inside the workspace
    #[arg(long)]
    pub dind: bool,

    /// Idle keep-alive timeout before automatic recycling (e.g. `30m`, `2h`)
    #[arg(long, value_name = "DURATION")]
    pub keep_alive: Option<String>,

    /// Container image (`@repo[:tag]`, `@org/pkg[:tag]`, or full Docker image URI)
    #[arg(short = 'i', long, value_name = "IMAGE")]
    pub image: Option<String>,

    /// Repository-relative Dockerfile path for content-hashed `docker.build`
    #[arg(short = 'f', long, value_name = "PATH")]
    pub dockerfile: Option<String>,

    /// Lockfiles / dependency files participating in `docker.build` cache key calculation
    #[arg(long, value_name = "FILES", value_delimiter = ',')]
    pub cache_by: Vec<String>,

    /// OverlayFS CoW or node cache volume declarations (e.g. `/root/.cargo:cow`, repeatable)
    #[arg(long = "cache-volume", visible_alias = "volume", value_name = "SPEC")]
    pub cache_volumes: Vec<String>,

    /// Environment variable `KEY=VALUE` injected into the workspace pipeline (repeatable)
    #[arg(short = 'e', long = "env", value_name = "KEY=VALUE")]
    pub env: Vec<String>,

    /// Wait until the workspace container is ready for connections
    #[arg(short = 'w', long)]
    pub wait: bool,

    /// Wait until ready and immediately connect via interactive SSH
    #[arg(long)]
    pub ssh: bool,

    /// Wait until ready and launch an IDE (`vscode`, `cursor`, `zed`, `antigravity`, `web`, ...)
    #[arg(long, value_name = "IDE")]
    pub ide: Option<String>,

    /// JetBrains product key when `--ide jetbrains` is used (e.g. `goland`, `rustrover`, `idea`)
    #[arg(long, value_name = "PRODUCT")]
    pub jetbrains_ide: Option<String>,

    /// Maximum seconds to wait when `--wait`, `--ssh`, or `--ide` is active
    #[arg(long, value_name = "SECS", default_value_t = DEFAULT_WAIT_TIMEOUT_SECS)]
    pub timeout: u64,

    /// Print the generated `.cnb.yml` pipeline without starting a workspace
    #[arg(long)]
    pub dry_run: bool,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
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
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct RebuildArgs {
    /// Workspace build serial number (`SN`) to stop before starting a fresh workspace
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    #[command(flatten)]
    pub create: CreateArgs,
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
    pub out: crate::cli::OutputArgs,
}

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
    pub out: crate::cli::OutputArgs,
}

// ---------------------------------------------------------------------------
// Local Git Branch Detection (pure Rust, worktree-aware)
// ---------------------------------------------------------------------------

/// Detect the active Git branch from `.git/HEAD` (or `CNB_BRANCH` fallback) without spawning `git`.
pub fn detect_local_branch(cwd: &Path) -> Option<String> {
    if let Some(root) = crate::repo::find_repo_root(cwd) {
        let dot_git = root.join(".git");
        let git_dir: PathBuf = if dot_git.is_file() {
            let raw = std::fs::read_to_string(&dot_git).ok()?;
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
        let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
        if let Some(branch) = head.trim().strip_prefix("ref: refs/heads/") {
            let trimmed = branch.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    std::env::var("CNB_BRANCH")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

// ---------------------------------------------------------------------------
// Pure Readiness & Backup Safety Evaluators (unit-tested)
// ---------------------------------------------------------------------------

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

/// Evaluate pipeline status respecting CNB's `vscode:go` delayed-entry contract:
/// * Without `vscode:go`, workspaces become ready during `prepare` before `stages` finish.
/// * With `vscode:go`, entry is blocked until `vscode:go` succeeds, and any failure
///   before `vscode:go` destroys the workspace.
pub fn evaluate_build_readiness(summary: &RunSummary) -> BuildReadiness {
    let overall = normalize_status(summary.status.as_deref());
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
        let p_status = normalize_status(p.status.as_deref());
        if matches!(p_status.as_str(), "error" | "failure" | "cancel") {
            return BuildReadiness::Failed {
                reason: format!(
                    "pipeline `{}` ended with status `{p_status}`",
                    p.name.as_deref().or(p.id.as_deref()).unwrap_or("vscode")
                ),
            };
        }

        let vscode_go_idx = p.stages.iter().position(is_vscode_go_stage);
        if let Some(go_idx) = vscode_go_idx {
            // Check every stage up to and including `vscode:go`.
            for (idx, stage) in p.stages[..=go_idx].iter().enumerate() {
                let st = normalize_status(stage.status.as_deref());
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
                            let sst = normalize_status(s.status.as_deref());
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
                    let st = normalize_status(s.status.as_deref());
                    matches!(st.as_str(), "running" | "pending" | "waiting")
                })
                .and_then(|s| s.name.as_deref().or(s.id.as_deref()))
                .map(ToOwned::to_owned);
        }
    }

    let hint = match active_stage_label {
        Some(stage) => format!("{overall} · {stage}"),
        None => overall,
    };
    BuildReadiness::ReadyToProbeDetail {
        progress_hint: hint,
    }
}

fn is_vscode_go_stage(stage: &crate::cmd::run::StageStatus) -> bool {
    [stage.name.as_deref(), stage.id.as_deref()]
        .into_iter()
        .flatten()
        .any(|s| {
            let lower = s.trim().to_lowercase();
            lower == "vscode:go" || lower.ends_with("/vscode:go")
        })
}

/// Guard against deleting workspace history that holds un-restored file-keeper backups
/// (`file_count > 0 && restore_id.is_empty()`), or active running workspaces, unless `--force` is set.
pub fn check_delete_safety(info: &WorkspaceInfo, force: bool) -> Result<()> {
    if force {
        return Ok(());
    }
    let label = info.primary_sn().unwrap_or("-");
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
                info.slug.as_deref().unwrap_or("-"),
                info.branch.as_deref().unwrap_or("-"),
                info.file_count.unwrap_or(0),
                info.commit_count.unwrap_or(0),
                info.remote_stash_count.unwrap_or(0),
            ),
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Shared Target Resolution & Polling Helpers (used by `connect.rs` & `lifecycle.rs`)
// ---------------------------------------------------------------------------

/// Stop a workspace by its serial number (`POST /workspace/stop`).
pub async fn stop_workspace_by_sn(ctx: &Context, sn: &str) -> Result<WorkspaceStopResult> {
    let req = WorkspaceStopReq {
        sn: Some(sn.to_string()),
        pipeline_id: None,
    };
    ctx.client.post("/workspace/stop", &req).await
}

/// Resolve a target workspace for `ssh`, `exec`, `cp`, `sync`, `open`, `code`, and `ports`.
///
/// Precedence:
/// 1. Explicit `sn_flag`: look up its repository (from `repo_flag`/cwd or `/workspace/list`),
///    auto-starting or waiting when requested.
/// 2. Running workspace matching `(repo, branch)` from flags or active Git checkout.
/// 3. If `auto_start` is true and no matching workspace is running, launch one (applying `profile`
///    when given) and poll until its connection endpoints are ready.
/// 4. Interactive TTY picker when multiple running workspaces match; clear `Error::Usage` in non-TTY.
pub async fn resolve_workspace_target(
    ctx: &Context,
    repo_flag: Option<&str>,
    branch_flag: Option<&str>,
    sn_flag: Option<&str>,
    auto_start: bool,
    profile: Option<&str>,
) -> Result<(RepoRef, String, WorkspaceDetailResult)> {
    let clean_sn = sn_flag.map(str::trim).filter(|s| !s.is_empty());
    let clean_branch = branch_flag.map(str::trim).filter(|s| !s.is_empty());
    let explicit_repo = repo_flag
        .or(ctx.repo_override.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // 1. Explicit SN path
    if let Some(sn) = clean_sn {
        let repo = match ctx.repo_with_env(repo_flag).await {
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

        let detail_path = ctx.repo_path(&repo, &format!("workspace/detail/{sn}"));
        if let Some(detail) = ctx
            .client
            .get::<WorkspaceDetailResult>(&detail_path, &[])
            .await
            .ok()
            .filter(WorkspaceDetailResult::is_ready)
        {
            return Ok((repo, sn.to_string(), detail));
        }

        // Not immediately ready — check if closed or still starting.
        let records = fetch_workspaces(ctx, Some(&repo.slug()), None, None, Some(50))
            .await
            .unwrap_or_default();
        if let Some(rec) = records.iter().find(|w| {
            (w.sn.as_deref() == Some(sn) || w.pipeline_id.as_deref() == Some(sn)) && !w.is_running()
        }) {
            if auto_start {
                let target_branch = clean_branch.or(rec.branch.as_deref());
                return auto_start_and_wait(ctx, &repo, target_branch, profile).await;
            }
            return Err(Error::Usage {
                message: format!(
                    "workspace `{sn}` is closed; start a new one with `cnb ws up` or pass `--auto-start`"
                ),
            });
        }

        let detail =
            wait_for_workspace_ready(ctx, &repo, sn, DEFAULT_WAIT_TIMEOUT_SECS, false).await?;
        return Ok((repo, sn.to_string(), detail));
    }

    // 2. Discover running workspaces for repo / branch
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
        let exact: Vec<&WorkspaceInfo> = running
            .iter()
            .filter(|w| w.branch.as_deref() == Some(want_branch.as_str()))
            .collect();
        if !exact.is_empty() {
            exact[0].clone()
        } else if auto_start {
            let repo = match repo_opt {
                Some(r) => r,
                None => ctx.repo_with_env(repo_flag).await?,
            };
            return auto_start_and_wait(ctx, &repo, Some(want_branch), profile).await;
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
        } else if running.len() == 1 && !crate::prompt::is_interactive() {
            running[0].clone()
        } else {
            select_workspace("Select a running workspace", &running)?
        }
    } else if running.is_empty() {
        if auto_start {
            let repo = match repo_opt {
                Some(r) => r,
                None => ctx.repo_with_env(repo_flag).await?,
            };
            return auto_start_and_wait(ctx, &repo, None, profile).await;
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
    let repo = match repo_opt {
        Some(r) => r,
        None => parse_workspace_repo(&chosen)?,
    };
    let detail =
        wait_for_workspace_ready(ctx, &repo, &sn, DEFAULT_WAIT_TIMEOUT_SECS, false).await?;
    Ok((repo, sn, detail))
}

async fn auto_start_and_wait(
    ctx: &Context,
    repo: &RepoRef,
    branch: Option<&str>,
    profile: Option<&str>,
) -> Result<(RepoRef, String, WorkspaceDetailResult)> {
    let overrides = CliLaunchOverrides {
        profile: profile.map(ToOwned::to_owned),
        ..CliLaunchOverrides::default()
    };
    let target_branch = resolve_launch_branch(ctx, repo, branch, true).await;
    ctx.out.note(format!(
        "Auto-starting workspace for {} on branch `{}`...",
        repo.slug(),
        target_branch
    ));
    let launched = launch_workspace(ctx, repo, Some(&target_branch), None, &overrides).await?;
    let sn = resolve_launched_sn(ctx, repo, Some(&target_branch), launched.sn.as_deref()).await?;
    let detail = wait_for_workspace_ready(ctx, repo, &sn, DEFAULT_WAIT_TIMEOUT_SECS, false).await?;
    Ok((repo.clone(), sn, detail))
}

fn parse_workspace_repo(info: &WorkspaceInfo) -> Result<RepoRef> {
    if let Some(slug) = info
        .slug
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return crate::repo::parse_slug(slug);
    }
    if let Some(url) = info
        .repo_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(r) = crate::repo::parse_repo_url(url) {
            return Ok(r);
        }
        return crate::repo::parse_slug(url);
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
                w.primary_sn().unwrap_or("-"),
                w.slug.as_deref().unwrap_or("-"),
                w.branch.as_deref().unwrap_or("-"),
                w.status.as_deref().unwrap_or("-"),
            )
        })
        .collect();
    let idx = crate::prompt::select_one(title, &labels)?;
    Ok(items[idx].clone())
}

/// Create a stderr spinner that automatically hides itself when stderr is not a TTY.
fn make_spinner(initial_msg: &str) -> ProgressBar {
    let pb = if std::io::stderr().is_terminal() {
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

/// Poll `/{repo}/-/build/status/{sn}` and `/{repo}/-/workspace/detail/{sn}` until
/// `vscode:go` (if configured) has succeeded and connection endpoints are ready.
pub async fn wait_for_workspace_ready(
    ctx: &Context,
    repo: &RepoRef,
    sn: &str,
    timeout_secs: u64,
    require_ssh: bool,
) -> Result<WorkspaceDetailResult> {
    let detail_path = ctx.repo_path(repo, &format!("workspace/detail/{sn}"));
    let status_path = ctx.repo_path(repo, &format!("build/status/{sn}"));

    // Fast path: check if already ready without flashing a spinner!
    let fast_can_probe = match ctx.client.get::<BuildStatus>(&status_path, &[]).await {
        Ok(status) => matches!(
            evaluate_build_readiness(&to_run_summary(sn, &status)),
            BuildReadiness::ReadyToProbeDetail { .. }
        ),
        // Minimal mocks or tokens without `repo-cnb-trigger:r` may still serve `workspace/detail/{sn}`.
        Err(_) => true,
    };
    if fast_can_probe {
        if let Some(detail) = ctx
            .client
            .get::<WorkspaceDetailResult>(&detail_path, &[])
            .await
            .ok()
            .filter(|d| d.is_ready() && (!require_ssh || d.has_ssh()))
        {
            return Ok(detail);
        }
    }

    let spinner = make_spinner(&format!("Waiting for workspace {sn} to start..."));
    let start = Instant::now();
    let budget = timeout_secs.max(5);

    loop {
        let mut can_probe_detail = true;

        if let Ok(status) = ctx.client.get::<BuildStatus>(&status_path, &[]).await {
            let summary = to_run_summary(sn, &status);
            match evaluate_build_readiness(&summary) {
                BuildReadiness::Failed { reason, .. } => {
                    spinner.finish_and_clear();
                    return Err(Error::Api {
                        status: 200,
                        code: None,
                        message: format!(
                            "{reason}. Inspect logs with `cnb ws logs {sn} -R {}`",
                            repo.slug()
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

        if can_probe_detail {
            let ready_detail = ctx
                .client
                .get::<WorkspaceDetailResult>(&detail_path, &[])
                .await
                .ok()
                .filter(|d| {
                    d.is_ready()
                        && (!require_ssh || d.has_ssh() || d.webide.is_some())
                        && (!require_ssh || d.has_ssh() || start.elapsed().as_secs() >= 6)
                });
            if let Some(detail) = ready_detail {
                spinner.finish_and_clear();
                return Ok(detail);
            }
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

/// Wait for a standard build pipeline (such as `cnb ws image build --wait`) to reach a terminal state.
pub(crate) async fn wait_for_build_terminal(
    ctx: &Context,
    repo: &RepoRef,
    sn: &str,
    timeout_secs: u64,
) -> Result<String> {
    let status_path = ctx.repo_path(repo, &format!("build/status/{sn}"));
    let spinner = make_spinner(&format!("Watching build {sn}..."));
    let start = Instant::now();
    let budget = timeout_secs.max(5);

    loop {
        let status: BuildStatus = ctx.client.get(&status_path, &[]).await?;
        let summary = to_run_summary(sn, &status);
        let overall = normalize_status(summary.status.as_deref());

        let active_stage = summary
            .pipelines
            .iter()
            .flat_map(|p| p.stages.iter())
            .find(|s| {
                matches!(
                    normalize_status(s.status.as_deref()).as_str(),
                    "running" | "pending"
                )
            })
            .and_then(|s| s.name.as_deref().or(s.id.as_deref()))
            .unwrap_or("running");
        spinner.set_message(format!("Build {sn} · {overall} ({active_stage})"));

        if is_terminal(Some(&overall)) {
            spinner.finish_and_clear();
            if overall != "success" {
                return Err(Error::Api {
                    status: 200,
                    code: None,
                    message: format!(
                        "build {sn} finished with status `{overall}`; inspect logs with `cnb run logs {sn} -R {}`",
                        repo.slug()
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

fn to_run_summary(sn: &str, status: &BuildStatus) -> RunSummary {
    RunSummary {
        sn: sn.to_string(),
        status: status.status.clone(),
        pipelines: parse_pipelines(status.pipelines_status.as_ref()),
        raw_pipelines: status.pipelines_status.clone(),
    }
}

/// Paginated helper around `GET /workspace/list`.
async fn fetch_workspaces(
    ctx: &Context,
    slug: Option<&str>,
    branch: Option<&str>,
    status: Option<&str>,
    limit: Option<usize>,
) -> Result<Vec<WorkspaceInfo>> {
    fetch_workspaces_full(
        ctx,
        slug,
        branch,
        status,
        None,
        None,
        limit,
        limit.is_none(),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn fetch_workspaces_full(
    ctx: &Context,
    slug: Option<&str>,
    branch: Option<&str>,
    status: Option<&str>,
    start: Option<&str>,
    end: Option<&str>,
    limit: Option<usize>,
    paginate_all: bool,
) -> Result<Vec<WorkspaceInfo>> {
    let mut base: Vec<(&str, String)> = Vec::new();
    if let Some(s) = slug.map(str::trim).filter(|v| !v.is_empty()) {
        base.push(("slug", s.to_string()));
    }
    if let Some(b) = branch.map(str::trim).filter(|v| !v.is_empty()) {
        base.push(("branch", b.to_string()));
    }
    if let Some(st) = status
        .map(str::trim)
        .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("all"))
    {
        base.push(("status", st.to_string()));
    }
    if let Some(s) = start.map(str::trim).filter(|v| !v.is_empty()) {
        base.push(("start", s.to_string()));
    }
    if let Some(e) = end.map(str::trim).filter(|v| !v.is_empty()) {
        base.push(("end", e.to_string()));
    }

    if !paginate_all {
        let cap = limit.unwrap_or(20);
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

        if let Some(max) = limit.filter(|&m| out.len() >= m) {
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

// ---------------------------------------------------------------------------
// Command Implementations
// ---------------------------------------------------------------------------

/// `cnb ws list` (`ls`)
pub async fn run_list(args: &ListArgs, ctx: &Context) -> Result<()> {
    let explicit_repo = args
        .repo
        .as_deref()
        .or(ctx.repo_override.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let slug_filter: Option<String> = if let Some(r) = explicit_repo {
        Some(ctx.repo_with_env(Some(r)).await?.slug())
    } else if args.current_repo {
        Some(ctx.repo_with_env(None).await?.slug())
    } else {
        None
    };

    let status_filter = if args.running {
        Some("running")
    } else if args.closed {
        Some("closed")
    } else {
        args.status.as_deref()
    };

    let items = fetch_workspaces_full(
        ctx,
        slug_filter.as_deref(),
        args.branch.as_deref(),
        status_filter,
        args.start.as_deref(),
        args.end.as_deref(),
        args.out.limit,
        args.out.should_paginate(),
    )
    .await?;

    let color = ctx.out.color();
    crate::cmd::util::emit(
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
                    let st = w.status.as_deref().unwrap_or("-");
                    let ssh_str = match w.ssh {
                        Some(true) => "yes",
                        Some(false) => "no",
                        None => "-",
                    };
                    t.add_row(vec![
                        text_cell(w.primary_sn().unwrap_or("-")),
                        text_cell(w.slug.as_deref().unwrap_or("-")),
                        text_cell(w.branch.as_deref().unwrap_or("-")),
                        state_cell(st, color),
                        text_cell(ssh_str),
                        text_cell(describe_backup_cell(w)),
                        num_cell(format_duration(w.duration)),
                        text_cell(crate::time::format_relative(w.create_time.as_deref())),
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

/// Combined payload emitted by `cnb ws view`.
#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceView {
    #[serde(flatten)]
    pub info: WorkspaceInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<WorkspaceDetailResult>,
}

/// `cnb ws view` (`info`)
pub async fn run_view(args: &ViewArgs, ctx: &Context) -> Result<()> {
    let explicit_repo = args
        .repo
        .as_deref()
        .or(ctx.repo_override.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let (repo, sn, info_opt) = resolve_existing_record(
        ctx,
        args.repo.as_deref(),
        args.branch.as_deref(),
        args.sn.as_deref(),
        explicit_repo.is_some(),
        false,
    )
    .await?;

    let detail_path = ctx.repo_path(&repo, &format!("workspace/detail/{sn}"));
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
            .unwrap_or_else(|| ctx.repo_url(&repo, &format!("build/logs/{sn}")));
        ctx.print_url(&url);
        return crate::cmd::util::open_browser(&ctx.cfg, &url);
    }

    let info = info_opt.unwrap_or_else(|| WorkspaceInfo {
        sn: Some(sn.clone()),
        slug: Some(repo.slug()),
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

    crate::cmd::util::emit(
        &ctx.out,
        &view,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            let st = view.info.status.as_deref().unwrap_or("-");
            ctx.out.table(|t: &mut Table| {
                t.add_row(vec![text_cell("sn"), text_cell(&sn)]);
                t.add_row(vec![text_cell("repository"), text_cell(repo.slug())]);
                t.add_row(vec![
                    text_cell("branch"),
                    text_cell(view.info.branch.as_deref().unwrap_or("-")),
                ]);
                t.add_row(vec![text_cell("status"), state_cell(st, color)]);
                t.add_row(vec![
                    text_cell("workspace"),
                    text_cell(view.info.workspace.as_deref().unwrap_or("/workspace")),
                ]);
                t.add_row(vec![
                    text_cell("duration"),
                    text_cell(format_duration(view.info.duration)),
                ]);
                t.add_row(vec![
                    text_cell("backup"),
                    text_cell(describe_backup_cell(&view.info)),
                ]);
                t.add_row(vec![
                    text_cell("created"),
                    text_cell(crate::time::format_relative(
                        view.info.create_time.as_deref(),
                    )),
                ]);
                if let Some(d) = &view.detail {
                    if let Some(ssh) = d.ssh.as_deref().filter(|s| !s.is_empty()) {
                        t.add_row(vec![text_cell("ssh"), text_cell(ssh)]);
                    }
                    if let Some(webide) = d.webide.as_deref().filter(|s| !s.is_empty()) {
                        t.add_row(vec![text_cell("webide"), text_cell(webide)]);
                    }
                    if let Some(jump) = d.jump_url.as_deref().filter(|s| !s.is_empty()) {
                        t.add_row(vec![text_cell("entry_url"), text_cell(jump)]);
                    }
                    let ides = available_ide_names(d);
                    if !ides.is_empty() {
                        t.add_row(vec![
                            text_cell("available_ides"),
                            text_cell(ides.join(", ")),
                        ]);
                    }
                }
            });
        },
    )
}

fn available_ide_names(d: &WorkspaceDetailResult) -> Vec<String> {
    let mut names = Vec::new();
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
    for (name, val) in pairs {
        if val.is_some_and(|v| !v.trim().is_empty()) {
            names.push((*name).to_string());
        }
    }
    for jb in d.jetbrains.keys() {
        names.push(format!("jetbrains:{jb}"));
    }
    names
}

/// Unified launch response emitted by `cnb ws create` (`up`, `start`) and `cnb ws rebuild`.
#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceCreateOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sn: Option<String>,
    pub repo: String,
    pub branch: String,
    pub mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(rename = "buildLogUrl", skip_serializing_if = "Option::is_none")]
    pub build_log_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<WorkspaceDetailResult>,
}

/// `cnb ws create` (`up`, `start`)
pub async fn run_create(args: &CreateArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let use_local_branch = args.repo.is_none() && ctx.repo_override.is_none();
    let branch = resolve_launch_branch(ctx, &repo, args.branch.as_deref(), use_local_branch).await;
    let overrides = args_to_overrides(args);

    if args.dry_run {
        let spec = resolve_launch_spec(&ctx.cfg, &overrides, Some(&repo))?;
        let detected = detect_repo_env(ctx, &repo, Some(&branch)).await;
        let yaml = generate_workspace_cnb_yml(&spec, &detected, ctx.host(), &repo, Some(&branch))?;
        let preview = serde_json::json!({
            "repo": repo.slug(),
            "branch": branch,
            "mode": if overrides.has_custom_pipeline_overrides() { "custom_pipeline" } else { "standard" },
            "config": yaml,
        });
        return crate::cmd::util::emit(
            &ctx.out,
            &preview,
            &args.out.fields(),
            args.out.template.as_deref(),
            || {
                ctx.out.line(yaml.trim_end());
            },
        );
    }

    let mut launched = launch_workspace(
        ctx,
        &repo,
        Some(&branch),
        args.git_ref.as_deref(),
        &overrides,
    )
    .await?;

    let want_wait = args.wait || args.ssh || args.ide.is_some();
    if want_wait {
        let sn = resolve_launched_sn(ctx, &repo, Some(&branch), launched.sn.as_deref()).await?;
        let detail = wait_for_workspace_ready(ctx, &repo, &sn, args.timeout, args.ssh).await?;
        launched.sn = Some(sn.clone());
        if launched.url.is_none() {
            launched.url = detail.webide.clone().or_else(|| detail.jump_url.clone());
        }
        launched.detail = Some(detail.clone());

        if args.ssh {
            return super::connect::ssh_into_detail(ctx, &repo, &sn, &detail, &[]).await;
        }
        if let Some(ide) = args.ide.as_deref() {
            return super::connect::open_ide_detail(
                ctx,
                &detail,
                ide,
                args.jetbrains_ide.as_deref(),
                false,
            );
        }
    }

    crate::cmd::util::emit(
        &ctx.out,
        &launched,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            let sn_disp = launched.sn.as_deref().unwrap_or("-");
            ctx.out.line(format!(
                "Started workspace {sn_disp} for {} on branch `{}` ({})",
                launched.repo, launched.branch, launched.mode
            ));
            if let Some(msg) = launched.message.as_deref().filter(|s| !s.trim().is_empty()) {
                ctx.out.line(msg.trim());
            }
            if let Some(d) = &launched.detail {
                if let Some(ssh) = d.ssh.as_deref().filter(|s| !s.is_empty()) {
                    ctx.out.line(format!("SSH:    {ssh}"));
                }
                if let Some(web) = d.webide.as_deref().filter(|s| !s.is_empty()) {
                    ctx.out.line(format!("WebIDE: {web}"));
                }
            } else if let Some(u) = launched
                .url
                .as_deref()
                .or(launched.build_log_url.as_deref())
                .filter(|s| !s.is_empty())
            {
                ctx.out.line(u);
            }
        },
    )
}

fn args_to_overrides(args: &CreateArgs) -> CliLaunchOverrides {
    CliLaunchOverrides {
        profile: args.profile.clone(),
        image: args.image.clone(),
        dockerfile: args.dockerfile.clone(),
        cache_by: args.cache_by.clone(),
        volumes: args.cache_volumes.clone(),
        arch: args.arch.clone(),
        cpus: args.cpus,
        gpu: args.gpu,
        gpu_l40: args.gpu_l40,
        dind: args.dind,
        keep_alive: args.keep_alive.clone(),
        env: args.env.clone(),
    }
}

async fn resolve_launch_branch(
    ctx: &Context,
    repo: &RepoRef,
    branch_flag: Option<&str>,
    use_local_branch: bool,
) -> String {
    if let Some(b) = branch_flag.map(str::trim).filter(|s| !s.is_empty()) {
        return b.to_string();
    }
    if let Some(local) = use_local_branch
        .then(|| detect_local_branch(&ctx.cwd))
        .flatten()
    {
        return local;
    }
    let repo_api_path = format!("/{}", repo.slug());
    if let Some(def) = ctx
        .client
        .get::<Repository>(&repo_api_path, &[])
        .await
        .ok()
        .and_then(|meta| meta.default_branch)
        .filter(|s| !s.trim().is_empty())
    {
        return def.trim().to_string();
    }
    "main".to_string()
}

async fn launch_workspace(
    ctx: &Context,
    repo: &RepoRef,
    branch: Option<&str>,
    git_ref: Option<&str>,
    overrides: &CliLaunchOverrides,
) -> Result<WorkspaceCreateOutput> {
    let branch_str = branch.unwrap_or("main").to_string();

    if !overrides.has_custom_pipeline_overrides() {
        let req = StartWorkspaceReq {
            branch: Some(branch_str.clone()),
            ref_: git_ref
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
        };
        let path = ctx.repo_path(repo, "workspace/start");
        let res: StartWorkspaceResult = ctx.client.post(&path, &req).await?;
        let sn = res
            .sn
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        return Ok(WorkspaceCreateOutput {
            sn,
            repo: repo.slug(),
            branch: branch_str,
            mode: "standard".into(),
            url: res.url.filter(|s| !s.trim().is_empty()),
            build_log_url: res.build_log_url.filter(|s| !s.trim().is_empty()),
            message: res.message.filter(|s| !s.trim().is_empty()),
            detail: None,
        });
    }

    let spec = resolve_launch_spec(&ctx.cfg, overrides, Some(repo))?;
    let detected = detect_repo_env(ctx, repo, Some(&branch_str)).await;
    let config_yaml =
        generate_workspace_cnb_yml(&spec, &detected, ctx.host(), repo, Some(&branch_str))?;

    let mut title_parts = vec![format!("Cloud workspace ({branch_str})")];
    if let Some(c) = spec.cpus {
        title_parts.push(format!("{c}c"));
    }
    if let Some(g) = spec.gpu.as_deref() {
        title_parts.push(g.to_uppercase());
    }
    if let Some(a) = spec.arch.as_deref() {
        title_parts.push(a.to_string());
    }

    let req = StartBuildReq {
        branch: Some(branch_str.clone()),
        config: Some(config_yaml),
        env: spec.env.clone(),
        event: WS_API_TRIGGER_EVENT.into(),
        sha: None,
        sync: None,
        tag: None,
        title: Some(title_parts.join(" · ")),
    };
    let path = ctx.repo_path(repo, "build/start");
    let res: StartBuild = ctx.client.post(&path, &req).await?;
    if res.success == Some(false) {
        return Err(Error::Api {
            status: 200,
            code: None,
            message: res
                .message
                .unwrap_or_else(|| format!("could not start workspace for {}", repo.slug())),
            url: None,
        });
    }

    let sn = res
        .sn
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let log_url = res
        .build_log_url
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            sn.as_deref()
                .map(|s| ctx.repo_url(repo, &format!("build/logs/{s}")))
        });

    Ok(WorkspaceCreateOutput {
        sn,
        repo: repo.slug(),
        branch: branch_str,
        mode: "custom_pipeline".into(),
        url: log_url.clone(),
        build_log_url: log_url,
        message: res.message.filter(|s| !s.trim().is_empty()),
        detail: None,
    })
}

/// When `POST /{repo}/-/workspace/start` reopens an existing workspace, `sn` may
/// be omitted from the response; discover it from `/workspace/list`.
async fn resolve_launched_sn(
    ctx: &Context,
    repo: &RepoRef,
    branch: Option<&str>,
    returned_sn: Option<&str>,
) -> Result<String> {
    if let Some(sn) = returned_sn.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(sn.to_string());
    }
    let running = fetch_workspaces(ctx, Some(&repo.slug()), branch, Some("running"), Some(10))
        .await
        .unwrap_or_default();
    if let Some(sn) = running.first().and_then(WorkspaceInfo::primary_sn) {
        return Ok(sn.to_string());
    }
    Err(Error::Decode {
        what: "workspace/start".into(),
        message: "server did not return a workspace `sn` and no running workspace matched".into(),
    })
}

/// `cnb ws stop`
pub async fn run_stop(args: &StopArgs, ctx: &Context) -> Result<()> {
    let req = if let Some(pid) = args
        .pipeline_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        WorkspaceStopReq {
            pipeline_id: Some(pid.to_string()),
            sn: None,
        }
    } else if let Some(sn) = args.sn.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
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
        let (_, sn, _) = resolve_existing_record(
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

    let label = req
        .sn
        .as_deref()
        .or(req.pipeline_id.as_deref())
        .unwrap_or("-")
        .to_string();
    let res: WorkspaceStopResult = ctx.client.post("/workspace/stop", &req).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &res,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.line(format!(
                "Stopped workspace {}",
                res.sn
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&label)
            ));
            if let Some(msg) = res.message.as_deref().filter(|s| !s.trim().is_empty()) {
                ctx.out.line(msg.trim());
            }
        },
    )
}

/// `cnb ws rebuild` (`stop` -> `start`)
pub async fn run_rebuild(args: &RebuildArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.create.repo.as_deref()).await?;
    let use_local_branch = args.create.repo.is_none() && ctx.repo_override.is_none();
    let target_branch =
        resolve_launch_branch(ctx, &repo, args.create.branch.as_deref(), use_local_branch).await;

    // Locate any currently running workspace to stop first so uncommitted files back up cleanly.
    let to_stop_sn: Option<String> =
        if let Some(sn) = args.sn.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(sn.to_string())
        } else {
            let running = fetch_workspaces(
                ctx,
                Some(&repo.slug()),
                Some(&target_branch),
                Some("running"),
                Some(10),
            )
            .await
            .unwrap_or_default();
            running
                .first()
                .and_then(WorkspaceInfo::primary_sn)
                .map(ToOwned::to_owned)
        };

    if let Some(old_sn) = to_stop_sn {
        ctx.out.note(format!(
            "Stopping active workspace {old_sn} before rebuild..."
        ));
        let _ = stop_workspace_by_sn(ctx, &old_sn).await?;
        // Wait briefly for stop state transition so `workspace/start` creates a fresh instance
        // instead of reopening the old tearing-down container.
        for _ in 0..10 {
            tokio::time::sleep(Duration::from_millis(800)).await;
            if let Ok(still_running) = fetch_workspaces(
                ctx,
                Some(&repo.slug()),
                Some(&target_branch),
                Some("running"),
                Some(10),
            )
            .await
            {
                if !still_running
                    .iter()
                    .any(|w| w.primary_sn() == Some(old_sn.as_str()))
                {
                    break;
                }
            } else {
                break;
            }
        }
    }

    let mut create_args = args.create.clone();
    create_args.branch = Some(target_branch);
    run_create(&create_args, ctx).await
}

/// `cnb ws delete` (`rm`, `remove`)
pub async fn run_delete(args: &DeleteArgs, ctx: &Context) -> Result<()> {
    if args.closed {
        return delete_closed_batch(args, ctx).await;
    }

    let explicit_pid = args
        .pipeline_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let explicit_sn = args.sn.as_deref().map(str::trim).filter(|s| !s.is_empty());

    if explicit_pid.is_none() && explicit_sn.is_none() {
        return Err(Error::Usage {
            message:
                "specify a workspace `SN`, `--pipeline-id <ID>`, or `--closed` for batch cleanup"
                    .into(),
        });
    }

    let slug_filter = match args
        .repo
        .as_deref()
        .or(ctx.repo_override.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(r) => Some(ctx.repo_with_env(Some(r)).await?.slug()),
        None => None,
    };

    // Fetch record metadata to enforce running & un-restored backup safety guards!
    let records = fetch_workspaces(
        ctx,
        slug_filter.as_deref(),
        args.branch.as_deref(),
        None,
        Some(100),
    )
    .await
    .unwrap_or_default();
    let matched = records.iter().find(|w| {
        (explicit_sn.is_some() && w.sn.as_deref() == explicit_sn)
            || (explicit_sn.is_some() && w.pipeline_id.as_deref() == explicit_sn)
            || (explicit_pid.is_some() && w.pipeline_id.as_deref() == explicit_pid)
    });

    if let Some(info) = matched {
        check_delete_safety(info, args.force)?;
        if let (true, true, Some(sn)) = (info.is_running(), args.force, info.primary_sn()) {
            let _ = stop_workspace_by_sn(ctx, sn).await;
        }
    }

    let target_label = explicit_sn.or(explicit_pid).unwrap_or("-");
    if !args.force && std::io::stdin().is_terminal() {
        let prompt = format!("Delete workspace history record {target_label}?");
        match crate::cmd::util::confirm(&prompt, false)? {
            Some(true) => {}
            _ => return Err(Error::Canceled),
        }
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

    crate::cmd::util::emit(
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
    let slug_filter = match args
        .repo
        .as_deref()
        .or(ctx.repo_override.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(r) => Some(ctx.repo_with_env(Some(r)).await?.slug()),
        None => None,
    };

    let closed = fetch_workspaces_full(
        ctx,
        slug_filter.as_deref(),
        args.branch.as_deref(),
        Some("closed"),
        None,
        None,
        args.out.limit,
        true,
    )
    .await?;

    let now = crate::time::now_secs();
    let min_age_secs = args.days.map(|d| (d as i64) * 86_400);

    let mut eligible: Vec<WorkspaceInfo> = Vec::new();
    let mut skipped_backups = 0usize;

    for item in closed {
        if let Some(min_age) = min_age_secs {
            let is_old_enough = item
                .create_time
                .as_deref()
                .and_then(crate::time::parse_rfc3339)
                .is_some_and(|created| now.saturating_sub(created) >= min_age);
            if !is_old_enough {
                continue;
            }
        }
        if item.has_unrestored_backup() && !args.force {
            skipped_backups += 1;
            ctx.out.note(format!(
                "Skipping {} ({} on {}): has un-restored backup files (pass --force to include)",
                item.primary_sn().unwrap_or("-"),
                item.slug.as_deref().unwrap_or("-"),
                item.branch.as_deref().unwrap_or("-"),
            ));
            continue;
        }
        eligible.push(item);
    }

    if eligible.is_empty() {
        let out_val = serde_json::json!({
            "deleted": Vec::<String>::new(),
            "skipped_backups": skipped_backups,
        });
        return crate::cmd::util::emit(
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

    if !args.force && std::io::stdin().is_terminal() {
        let prompt = format!("Delete {} closed workspace record(s)?", eligible.len());
        match crate::cmd::util::confirm(&prompt, false)? {
            Some(true) => {}
            _ => return Err(Error::Canceled),
        }
    }

    let mut deleted_sns: Vec<String> = Vec::new();
    for item in &eligible {
        let req = if let Some(sn) = item.sn.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            WorkspaceDeleteReq {
                sn: Some(sn.to_string()),
                pipeline_id: None,
            }
        } else {
            WorkspaceDeleteReq {
                sn: None,
                pipeline_id: item.pipeline_id.clone(),
            }
        };
        let res: WorkspaceDeleteResult = ctx.client.post("/workspace/delete", &req).await?;
        if res.code.unwrap_or(0) == 0 {
            deleted_sns.push(item.primary_sn().unwrap_or("-").to_string());
        }
    }

    let summary = serde_json::json!({
        "deleted": deleted_sns,
        "count": deleted_sns.len(),
        "skipped_backups": skipped_backups,
    });
    crate::cmd::util::emit(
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

/// `cnb ws logs`
pub async fn run_logs(args: &LogsArgs, ctx: &Context) -> Result<()> {
    let explicit_repo = args
        .repo
        .as_deref()
        .or(ctx.repo_override.as_deref())
        .is_some();
    let (repo, sn, _) = resolve_existing_record(
        ctx,
        args.repo.as_deref(),
        args.branch.as_deref(),
        args.sn.as_deref(),
        explicit_repo,
        false,
    )
    .await?;

    if args.follow && !ctx.out.is_json() && args.out.template.is_none() {
        return stream_workspace_logs(ctx, &repo, &sn, args).await;
    }

    if args.follow {
        // In `--json` / `--template` mode, wait until terminal before emitting one document.
        let _ = wait_for_build_terminal(ctx, &repo, &sn, DEFAULT_WAIT_TIMEOUT_SECS).await;
    }

    let (summary, stages) = collect_stage_logs(
        ctx,
        &repo,
        &sn,
        args.pipeline.as_deref(),
        args.stage.as_deref(),
    )
    .await?;

    let payload = RunLogs {
        sn: sn.clone(),
        status: normalize_status(summary.status.as_deref()),
        stages: stages.clone(),
    };

    crate::cmd::util::emit(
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
            let _ = crate::cmd::util::page_text(&ctx.out, text.trim_end());
        },
    )
}

async fn stream_workspace_logs(
    ctx: &Context,
    repo: &RepoRef,
    sn: &str,
    args: &LogsArgs,
) -> Result<()> {
    let mut printed_offsets: BTreeMap<String, usize> = BTreeMap::new();

    loop {
        let (summary, stages) = collect_stage_logs(
            ctx,
            repo,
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
                print!("{}", &entry.log[already..]);
                if !entry.log.ends_with('\n') {
                    println!();
                }
                printed_offsets.insert(key, entry.log.len());
            }
        }

        let overall = normalize_status(summary.status.as_deref());
        if is_terminal(Some(&overall)) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
    }
}

async fn collect_stage_logs(
    ctx: &Context,
    repo: &RepoRef,
    sn: &str,
    wanted_pipeline: Option<&str>,
    wanted_stage: Option<&str>,
) -> Result<(RunSummary, Vec<StageLog>)> {
    let status_path = ctx.repo_path(repo, &format!("build/status/{sn}"));
    let status: BuildStatus = ctx.client.get(&status_path, &[]).await?;
    let summary = to_run_summary(sn, &status);

    let want_p = wanted_pipeline
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    let want_s = wanted_stage
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);

    let mut out = Vec::new();
    for p in &summary.pipelines {
        let p_id = p.id.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let p_name = p.name.as_deref().map(str::trim).filter(|s| !s.is_empty());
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
        let p_disp = p_name.or(p_id).unwrap_or("-");

        for s in &p.stages {
            let s_id = s.id.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let s_name = s.name.as_deref().map(str::trim).filter(|s| !s.is_empty());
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
            let s_disp = s_name.or(s_id).unwrap_or("-");

            let stage_path = ctx.repo_path(repo, &format!("build/logs/stage/{sn}/{p_key}/{s_key}"));
            let Ok(detail) = ctx.client.get::<BuildStage>(&stage_path, &[]).await else {
                continue;
            };
            let st = normalize_status(
                detail
                    .status
                    .as_deref()
                    .filter(|x| !x.trim().is_empty())
                    .or(s.status.as_deref()),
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
            serde_json::Value::String(s) => lines.push(s.clone()),
            serde_json::Value::Object(map) => {
                if let Some(serde_json::Value::String(s)) =
                    map.get("content").or_else(|| map.get("text"))
                {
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

/// Resolve an existing workspace record (running preferred, or closed when `running_only` is false)
/// for `view`, `stop`, and `logs`.
async fn resolve_existing_record(
    ctx: &Context,
    repo_flag: Option<&str>,
    branch_flag: Option<&str>,
    sn_flag: Option<&str>,
    explicit_repo: bool,
    running_only: bool,
) -> Result<(RepoRef, String, Option<WorkspaceInfo>)> {
    let clean_sn = sn_flag.map(str::trim).filter(|s| !s.is_empty());
    let clean_branch = branch_flag.map(str::trim).filter(|s| !s.is_empty());

    if let Some(sn) = clean_sn {
        let repo_opt = if explicit_repo {
            Some(ctx.repo_with_env(repo_flag).await?)
        } else {
            ctx.repo_with_env(None).await.ok()
        };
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
        let repo = match (repo_opt, found.as_ref()) {
            (Some(r), _) => r,
            (None, Some(w)) => parse_workspace_repo(w)?,
            (None, None) => ctx.repo_with_env(repo_flag).await?,
        };
        return Ok((repo, sn.to_string(), found));
    }

    let repo_opt = if explicit_repo {
        Some(ctx.repo_with_env(repo_flag).await?)
    } else {
        ctx.repo_with_env(None).await.ok()
    };
    let status_filter = if running_only { Some("running") } else { None };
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

    // Prefer running workspace on current branch -> any running -> latest closed on current branch -> picker.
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
        } else if records.len() == 1 && !crate::prompt::is_interactive() {
            records[0].clone()
        } else {
            select_workspace("Select a running workspace", &records)?
        }
    } else if records.len() == 1 {
        records[0].clone()
    } else if let Some(only_running) = {
        let r: Vec<&WorkspaceInfo> = records.iter().filter(|w| w.is_running()).collect();
        if r.len() == 1 {
            Some(r[0].clone())
        } else {
            None
        }
    } {
        only_running
    } else {
        select_workspace("Select a workspace", &records)?
    };

    let sn = chosen
        .primary_sn()
        .ok_or_else(|| Error::Decode {
            what: "workspace/list".into(),
            message: "workspace entry is missing `sn`".into(),
        })?
        .to_string();
    let repo = match repo_opt {
        Some(r) => r,
        None => parse_workspace_repo(&chosen)?,
    };
    Ok((repo, sn, Some(chosen)))
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::run::{PipelineStatus, StageStatus};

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
            raw_pipelines: None,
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
        let tmp = std::env::temp_dir().join(format!("cnb-ws-branch-test-{}", std::process::id()));
        let git_dir = tmp.join(".git");
        std::fs::create_dir_all(&git_dir).unwrap();
        std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/feat/gpu-reuse\n").unwrap();
        assert_eq!(detect_local_branch(&tmp).as_deref(), Some("feat/gpu-reuse"));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
