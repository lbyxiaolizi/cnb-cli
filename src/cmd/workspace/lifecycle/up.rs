use std::time::Duration;

use clap::Args;
use serde::Serialize;

use super::DEFAULT_WAIT_TIMEOUT_SECS;
use crate::api::model::{Repository, StartBuild};
use crate::cli::OutputArgs;
use crate::cmd::util;
use crate::cmd::workspace::image::{self, CliLaunchOverrides, WS_API_TRIGGER_EVENT};
use crate::cmd::workspace::model::{
    StartBuildReq, StartWorkspaceReq, StartWorkspaceResult, WorkspaceDetailResult, WorkspaceInfo,
};
use crate::cmd::workspace::{self, connect};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::repo::RepoRef;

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
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct RebuildArgs {
    /// Workspace build serial number (`SN`) to stop before starting a fresh workspace
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    #[command(flatten)]
    pub create: CreateArgs,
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

/// Entrypoint for `cnb workspace create` (`up`, `start`).
pub async fn run_create(args: &CreateArgs, ctx: &Context) -> Result<()> {
    let repo_ref = ctx.repo_with_env(args.repo.as_deref()).await?;
    let use_local_branch = args.repo.is_none() && ctx.repo_override.is_none();
    let branch =
        resolve_launch_branch(ctx, &repo_ref, args.branch.as_deref(), use_local_branch).await;
    let overrides = args_to_overrides(args);

    if args.dry_run {
        let spec = image::resolve_launch_spec(&ctx.cfg, &overrides, Some(&repo_ref))?;
        let detected = image::detect_repo_env(ctx, &repo_ref, Some(&branch)).await;
        let yaml = image::generate_workspace_cnb_yml(
            &spec,
            &detected,
            ctx.host(),
            &repo_ref,
            Some(&branch),
        )?;
        let preview = serde_json::json!({
            "repo": repo_ref.slug(),
            "branch": branch,
            "mode": if overrides.has_custom_pipeline_overrides() { "custom_pipeline" } else { "standard" },
            "config": yaml,
        });
        return util::emit(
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
        &repo_ref,
        Some(&branch),
        args.git_ref.as_deref(),
        &overrides,
    )
    .await?;

    let effective_ide = workspace::non_empty(args.ide.as_deref())
        .map(ToOwned::to_owned)
        .or_else(|| {
            workspace::non_empty(args.profile.as_deref())
                .and_then(|name| ctx.cfg.profiles.get(name))
                .and_then(|p| workspace::non_empty(p.ide.as_deref()))
                .map(ToOwned::to_owned)
        });

    if args.wait || args.ssh || effective_ide.is_some() {
        let sn = resolve_launched_sn(ctx, &repo_ref, Some(&branch), launched.sn.as_deref()).await?;
        let detail =
            super::wait_for_workspace_ready(ctx, &repo_ref, &sn, args.timeout, args.ssh).await?;
        launched.sn = Some(sn.clone());
        if launched.url.is_none() {
            launched.url = detail.webide.clone().or_else(|| detail.jump_url.clone());
        }
        launched.detail = Some(detail.clone());

        if args.ssh {
            return connect::ssh_into_detail(ctx, &repo_ref, &sn, &detail, &[]).await;
        }
        if let Some(ide) = effective_ide.as_deref() {
            return connect::open_ide_detail(
                ctx,
                &detail,
                ide,
                args.jetbrains_ide.as_deref(),
                false,
            );
        }
    }

    util::emit(
        &ctx.out,
        &launched,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.line(format!(
                "Started workspace {} for {} on branch `{}` ({})",
                util::dash(launched.sn.as_deref()),
                launched.repo,
                launched.branch,
                launched.mode
            ));
            if let Some(msg) = workspace::non_empty(launched.message.as_deref()) {
                ctx.out.line(msg);
            }
            if let Some(d) = &launched.detail {
                if let Some(ssh) = workspace::non_empty(d.ssh.as_deref()) {
                    ctx.out.line(format!("SSH:    {ssh}"));
                }
                if let Some(web) = workspace::non_empty(d.webide.as_deref()) {
                    ctx.out.line(format!("WebIDE: {web}"));
                }
            } else if let Some(u) = workspace::non_empty(
                launched
                    .url
                    .as_deref()
                    .or(launched.build_log_url.as_deref()),
            ) {
                ctx.out.line(u);
            }
        },
    )
}

/// Entrypoint for `cnb workspace rebuild` (`stop` then `create`).
pub async fn run_rebuild(args: &RebuildArgs, ctx: &Context) -> Result<()> {
    if args.create.dry_run {
        return run_create(&args.create, ctx).await;
    }

    let repo_ref = ctx.repo_with_env(args.create.repo.as_deref()).await?;
    let use_local_branch = args.create.repo.is_none() && ctx.repo_override.is_none();
    let target_branch = resolve_launch_branch(
        ctx,
        &repo_ref,
        args.create.branch.as_deref(),
        use_local_branch,
    )
    .await;

    let to_stop_sn: Option<String> = match workspace::non_empty(args.sn.as_deref()) {
        Some(sn) => Some(sn.to_string()),
        None => super::fetch_workspaces(
            ctx,
            Some(&repo_ref.slug()),
            Some(&target_branch),
            Some("running"),
            Some(10),
        )
        .await
        .unwrap_or_default()
        .first()
        .and_then(WorkspaceInfo::primary_sn)
        .map(ToOwned::to_owned),
    };

    if let Some(old_sn) = to_stop_sn {
        ctx.out.note(format!(
            "Stopping active workspace {old_sn} before rebuild..."
        ));
        let _ = super::stop_workspace_by_sn(ctx, &old_sn).await?;
        // Wait briefly for shutdown so `workspace/start` allocates a fresh container
        for _ in 0..10 {
            tokio::time::sleep(Duration::from_millis(800)).await;
            let Ok(still_running) = super::fetch_workspaces(
                ctx,
                Some(&repo_ref.slug()),
                Some(&target_branch),
                Some("running"),
                Some(10),
            )
            .await
            else {
                break;
            };
            if !still_running
                .iter()
                .any(|w| w.primary_sn() == Some(old_sn.as_str()))
            {
                break;
            }
        }
    }

    let mut create_args = args.create.clone();
    create_args.branch = Some(target_branch);
    run_create(&create_args, ctx).await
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

pub(super) async fn resolve_launch_branch(
    ctx: &Context,
    repo_ref: &RepoRef,
    branch_flag: Option<&str>,
    use_local_branch: bool,
) -> String {
    if let Some(b) = workspace::non_empty(branch_flag) {
        return b.to_string();
    }
    if let Some(local) = use_local_branch
        .then(|| super::detect_local_branch(&ctx.cwd))
        .flatten()
    {
        return local;
    }
    let repo_api_path = format!("/{}", repo_ref.slug());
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

pub(super) async fn launch_workspace(
    ctx: &Context,
    repo_ref: &RepoRef,
    branch: Option<&str>,
    git_ref: Option<&str>,
    overrides: &CliLaunchOverrides,
) -> Result<WorkspaceCreateOutput> {
    let branch_str = branch.unwrap_or("main").to_string();

    if !overrides.has_custom_pipeline_overrides() {
        let req = StartWorkspaceReq {
            branch: Some(branch_str.clone()),
            ref_: workspace::non_empty(git_ref).map(ToOwned::to_owned),
        };
        let path = ctx.repo_path(repo_ref, "workspace/start");
        let res: StartWorkspaceResult = ctx.client.post(&path, &req).await?;
        let sn = workspace::non_empty(res.sn.as_deref()).map(ToOwned::to_owned);
        return Ok(WorkspaceCreateOutput {
            sn,
            repo: repo_ref.slug(),
            branch: branch_str,
            mode: "standard".into(),
            url: res.url.filter(|s| !s.trim().is_empty()),
            build_log_url: res.build_log_url.filter(|s| !s.trim().is_empty()),
            message: res.message.filter(|s| !s.trim().is_empty()),
            detail: None,
        });
    }

    let (target_branch, target_tag, target_sha) = resolve_custom_build_target(&branch_str, git_ref);
    let effective_ref_label = target_tag
        .as_deref()
        .or(target_branch.as_deref())
        .or(target_sha.as_deref())
        .unwrap_or(&branch_str)
        .to_string();

    let spec = image::resolve_launch_spec(&ctx.cfg, overrides, Some(repo_ref))?;
    let detected = image::detect_repo_env(ctx, repo_ref, Some(&effective_ref_label)).await;
    let config_yaml = image::generate_workspace_cnb_yml(
        &spec,
        &detected,
        ctx.host(),
        repo_ref,
        Some(&effective_ref_label),
    )?;

    let mut title_parts = vec![format!("Cloud workspace ({effective_ref_label})")];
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
        branch: target_branch,
        config: Some(config_yaml),
        env: spec.env.clone(),
        event: WS_API_TRIGGER_EVENT.into(),
        sha: target_sha,
        sync: None,
        tag: target_tag,
        title: Some(title_parts.join(" · ")),
    };
    let path = ctx.repo_path(repo_ref, "build/start");
    let res: StartBuild = ctx.client.post(&path, &req).await?;
    if res.success == Some(false) {
        return Err(Error::Api {
            status: 200,
            code: None,
            message: res
                .message
                .unwrap_or_else(|| format!("could not start workspace for {}", repo_ref.slug())),
            url: None,
        });
    }

    let sn = workspace::non_empty(res.sn.as_deref()).map(ToOwned::to_owned);
    let log_url = res
        .build_log_url
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            sn.as_deref().map(|s| {
                ctx.repo_url(
                    repo_ref,
                    &format!("-/build/logs/{}", util::encode_segment(s)),
                )
            })
        });

    Ok(WorkspaceCreateOutput {
        sn,
        repo: repo_ref.slug(),
        branch: effective_ref_label,
        mode: "custom_pipeline".into(),
        url: log_url.clone(),
        build_log_url: log_url,
        message: res.message.filter(|s| !s.trim().is_empty()),
        detail: None,
    })
}

fn resolve_custom_build_target(
    branch_str: &str,
    git_ref: Option<&str>,
) -> (Option<String>, Option<String>, Option<String>) {
    let Some(raw) = workspace::non_empty(git_ref) else {
        return (Some(branch_str.to_string()), None, None);
    };
    if let Some(tag) = raw.strip_prefix("refs/tags/").filter(|t| !t.is_empty()) {
        return (None, Some(tag.to_string()), None);
    }
    if let Some(branch) = raw.strip_prefix("refs/heads/").filter(|b| !b.is_empty()) {
        return (Some(branch.to_string()), None, None);
    }
    if raw.len() == 40 && raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return (Some(branch_str.to_string()), None, Some(raw.to_string()));
    }
    (Some(raw.to_string()), None, None)
}

pub(super) async fn resolve_launched_sn(
    ctx: &Context,
    repo_ref: &RepoRef,
    branch: Option<&str>,
    returned_sn: Option<&str>,
) -> Result<String> {
    if let Some(sn) = workspace::non_empty(returned_sn) {
        return Ok(sn.to_string());
    }
    let running = super::fetch_workspaces(
        ctx,
        Some(&repo_ref.slug()),
        branch,
        Some("running"),
        Some(10),
    )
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_build_target_maps_tags_heads_and_commit_shas() {
        assert_eq!(
            resolve_custom_build_target("main", None),
            (Some("main".into()), None, None)
        );
        assert_eq!(
            resolve_custom_build_target("main", Some("refs/tags/v0.1.0")),
            (None, Some("v0.1.0".into()), None)
        );
        assert_eq!(
            resolve_custom_build_target("main", Some("refs/heads/feat/cuda")),
            (Some("feat/cuda".into()), None, None)
        );
        let sha = "259935ab79304fa644920c208fecc4c973dca5ac";
        assert_eq!(
            resolve_custom_build_target("main", Some(sha)),
            (Some("main".into()), None, Some(sha.into()))
        );
    }
}
