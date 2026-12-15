//! 4-Layer Container Image Reuse & Workspace Profile Subsystem.
//!
//! Layers:
//! 1. **Auto-Inherit & Content-Addressed Build/Volume Cache**: Detects repository
//!    `.cnb.yml` (`vscode` pipeline), `.ide/Dockerfile`, `.devcontainer/devcontainer.json`,
//!    and language lockfiles (`Cargo.lock`, `package-lock.json`, `pnpm-lock.yaml`,
//!    `uv.lock`, `go.sum`, `requirements.txt`) to synthesize content-hashed
//!    `docker.build` (`dockerfile`, `by`, `versionBy`) and OverlayFS CoW
//!    `docker.volumes` when launching custom CPU/ARM64/GPU workspaces.
//! 2. **Registry Discovery & Shorthand Expansion (`cnb ws image list`)**: Queries
//!    CNB Docker package registries (`GET /{owner}/-/packages?type=docker` and
//!    `/-/tags`) and expands `@repo[:tag]` / `@org/pkg[:tag]` to `docker.<host>/...`
//!    (leveraging CNB's automatic temporary pull credential injection).
//! 3. **Cloud Image Pre-Build (`cnb ws image build`)**: Triggers cloud pre-build
//!    pipelines (`services: [docker]` DinD push or `type: docker:cache`) to
//!    publish `docker.<host>/<repo>/dev-env:<tag>`.
//! 4. **Reusable Compute + Image Profiles (`cnb ws profile`)**: Persists named
//!    [`WorkspaceProfile`] presets in `~/.cnb/config.yml`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use base64::Engine as _;
use clap::{Args, Subcommand, ValueEnum};
use comfy_table::Table;
use serde::{Deserialize, Serialize};
use serde_yaml::{Mapping, Value as YamlValue};

use crate::api::model::{Content, StartBuild};
use crate::config::{Config, DEFAULT_HOST, WorkspaceProfile, normalize_host};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output::{num_cell, text_cell};
use crate::repo::RepoRef;

use super::model::StartBuildReq;

/// Default official CNB cloud-native development base image.
pub const DEFAULT_DEV_IMAGE: &str = "cnbcool/default-dev-env:latest";

/// Event name used for dynamic workspace launches via `POST /{repo}/-/build/start`.
pub const WS_API_TRIGGER_EVENT: &str = "api_trigger_cnb_ws";

/// Event name used for cloud image pre-builds via `POST /{repo}/-/build/start`.
pub const IMAGE_BUILD_TRIGGER_EVENT: &str = "api_trigger_cnb_image_build";

/// Known lockfiles in deterministic detection order.
const KNOWN_LOCKFILES: &[&str] = &[
    "Cargo.lock",
    "package-lock.json",
    "pnpm-lock.yaml",
    "uv.lock",
    "go.sum",
    "requirements.txt",
];

/// Companion manifests inspected alongside lockfiles for `docker.build.by` and CoW volumes.
const KNOWN_MANIFESTS: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
    "yarn.lock",
];

// ---------------------------------------------------------------------------
// CLI Args: `cnb ws image` & `cnb ws profile`
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct ImageArgs {
    #[command(subcommand)]
    pub command: ImageCommand,
}

#[derive(Debug, Subcommand)]
pub enum ImageCommand {
    /// List reusable Docker development images in the repository's organization
    #[command(visible_alias = "ls")]
    List(ImageListArgs),

    /// Trigger a cloud pipeline to pre-build and publish a reusable workspace image
    Build(ImageBuildArgs),
}

#[derive(Debug, Args)]
pub struct ImageListArgs {
    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Organization / group path to query (defaults to the repository owner)
    #[arg(short = 'g', long, value_name = "GROUP")]
    pub group: Option<String>,

    /// Filter Docker packages by name substring
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum ImageBuildMode {
    /// Build and push `docker.<host>/<repo>/dev-env:<tag>` via DinD (`services: [docker]`)
    #[default]
    Push,
    /// Build content-addressed cache image via CNB internal `docker:cache` step
    Cache,
}

impl ImageBuildMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ImageBuildMode::Push => "push",
            ImageBuildMode::Cache => "cache",
        }
    }
}

#[derive(Debug, Args)]
pub struct ImageBuildArgs {
    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Branch to build from (defaults to active local branch or repo default branch)
    #[arg(short = 'b', long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Repository-relative Dockerfile path to build
    #[arg(
        short = 'f',
        long,
        value_name = "PATH",
        default_value = ".ide/Dockerfile"
    )]
    pub dockerfile: String,

    /// Image tag to publish under `docker.<host>/<repo>/dev-env:<tag>`
    #[arg(short = 'T', long, value_name = "TAG", default_value = "latest")]
    pub tag: String,

    /// Pre-build mode (`push` to package registry or `cache` via `docker:cache`)
    #[arg(long, value_enum, default_value_t = ImageBuildMode::Push)]
    pub mode: ImageBuildMode,

    /// Dependency files participating in `docker:cache` `by` / `versionBy`
    #[arg(long, value_name = "FILES", value_delimiter = ',')]
    pub cache_by: Vec<String>,

    /// Pass Docker `--build-arg KEY=VALUE` (repeatable)
    #[arg(long = "build-arg", value_name = "KEY=VALUE")]
    pub build_args: Vec<String>,

    /// Runner CPU architecture (`amd64` or `arm64`)
    #[arg(long, value_name = "ARCH")]
    pub arch: Option<String>,

    /// Runner CPU cores (`1..=64` on amd64, `1..=16` on arm64)
    #[arg(long, value_name = "CORES")]
    pub cpus: Option<u32>,

    /// Wait for the cloud image build pipeline to finish
    #[arg(short = 'w', long)]
    pub wait: bool,

    /// Maximum seconds to wait when `--wait` is set
    #[arg(long, value_name = "SECS", default_value_t = 1800)]
    pub timeout: u64,

    /// Print the generated `.cnb.yml` pipeline without triggering a remote build
    #[arg(long)]
    pub dry_run: bool,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct ProfileArgs {
    #[command(subcommand)]
    pub command: ProfileCommand,
}

#[derive(Debug, Subcommand)]
pub enum ProfileCommand {
    /// List saved workspace profiles in `~/.cnb/config.yml`
    #[command(visible_alias = "ls")]
    List(ProfileListArgs),

    /// Save or update a reusable workspace compute & image profile
    #[command(visible_alias = "set")]
    Save(ProfileSaveArgs),

    /// Show details of a saved workspace profile
    #[command(visible_alias = "view")]
    Show(ProfileShowArgs),

    /// Delete a saved workspace profile
    #[command(visible_aliases = ["rm", "remove"])]
    Delete(ProfileDeleteArgs),
}

#[derive(Debug, Args)]
pub struct ProfileListArgs {
    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct ProfileSaveArgs {
    /// Profile name (used with `cnb ws up -P <NAME>` or `cnb ws exec -P <NAME>`)
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Prebuilt container image (e.g. `@repo:latest`, `@org/pkg:tag`, or full image ref)
    #[arg(short = 'i', long, value_name = "IMAGE")]
    pub image: Option<String>,

    /// Repository-relative Dockerfile path for content-hashed `docker.build`
    #[arg(short = 'f', long, value_name = "PATH")]
    pub dockerfile: Option<String>,

    /// Lockfiles / dependency files for `docker.build` cache hashing
    #[arg(long, value_name = "FILES", value_delimiter = ',')]
    pub cache_by: Vec<String>,

    /// Node cache volume declarations (e.g. `/root/.cargo:cow`, repeatable)
    #[arg(long = "cache-volume", visible_alias = "volume", value_name = "SPEC")]
    pub cache_volumes: Vec<String>,

    /// Runner CPU architecture (`amd64` or `arm64`)
    #[arg(long, value_name = "ARCH")]
    pub arch: Option<String>,

    /// Requested CPU cores (`1..=64` on amd64, `1..=16` on arm64)
    #[arg(long, value_name = "CORES")]
    pub cpus: Option<u32>,

    /// Request a GPU development node (`cnb:arch:amd64:gpu`)
    #[arg(long)]
    pub gpu: bool,

    /// Request an L40 GPU development node (`cnb:arch:amd64:gpu:L40`)
    #[arg(long)]
    pub gpu_l40: bool,

    /// Inject Docker-in-Docker service (`services: [docker]`)
    #[arg(long)]
    pub dind: bool,

    /// Idle keep-alive timeout before automatic recycling (e.g. `30m`, `2h`)
    #[arg(long, value_name = "DURATION")]
    pub keep_alive: Option<String>,

    /// Preferred IDE client (`vscode`, `cursor`, `zed`, `antigravity`, `web`, ...)
    #[arg(long, value_name = "IDE")]
    pub ide: Option<String>,

    /// Environment variables `KEY=VALUE` (repeatable)
    #[arg(short = 'e', long = "env", value_name = "KEY=VALUE")]
    pub env: Vec<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct ProfileShowArgs {
    /// Profile name to inspect
    #[arg(value_name = "NAME")]
    pub name: String,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct ProfileDeleteArgs {
    /// Profile name to remove
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Do not error if the profile does not exist / skip confirmation
    #[arg(short = 'f', long)]
    pub force: bool,

    /// Alias for non-interactive confirmation
    #[arg(short = 'y', long)]
    pub yes: bool,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

// ---------------------------------------------------------------------------
// Shorthand expansion & validation helpers
// ---------------------------------------------------------------------------

/// CNB Docker registry domain for `host`, e.g. `cnb.cool` -> `docker.cnb.cool`.
pub fn docker_registry_host(host: &str) -> String {
    let norm = normalize_host(host);
    let effective = if norm.is_empty() {
        DEFAULT_HOST
    } else {
        norm.as_str()
    };
    format!("docker.{effective}")
}

/// Default pre-built workspace image URI for `repo` and `tag`:
/// `docker.<host>/<repo_slug_lowercase>/dev-env:<tag>`.
pub fn repo_dev_image(host: &str, repo: &RepoRef, tag: &str) -> String {
    let registry = docker_registry_host(host);
    let slug_lower = repo.slug().to_lowercase();
    let tag = if tag.trim().is_empty() {
        "latest"
    } else {
        tag.trim()
    };
    format!("{registry}/{slug_lower}/dev-env:{tag}")
}

/// Expand CNB workspace image shorthands:
/// * `@repo` -> `docker.<host>/<repo_slug_lower>/dev-env:latest`
/// * `@repo:<tag>` -> `docker.<host>/<repo_slug_lower>/dev-env:<tag>`
/// * `@<org>/<pkg>` -> `docker.<host>/<org>/<pkg>:latest`
/// * `@<org>/<pkg>:<tag>` -> `docker.<host>/<org>/<pkg>:<tag>`
/// * Any non-`@` image reference is returned trimmed and unchanged.
pub fn resolve_image_ref(raw: &str, host: &str, repo: Option<&RepoRef>) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::Usage {
            message: "image reference cannot be empty".into(),
        });
    }
    let Some(after_at) = trimmed.strip_prefix('@') else {
        return Ok(trimmed.to_string());
    };

    if after_at == "repo" || after_at.starts_with("repo:") {
        let target_repo = repo.ok_or_else(|| Error::Usage {
            message: format!(
                "image shorthand \"{trimmed}\" requires a repository context; pass -R OWNER/REPO or run inside a git checkout"
            ),
        })?;
        let tag = match after_at.strip_prefix("repo:") {
            Some(t) if !t.trim().is_empty() => t.trim(),
            Some(_) => {
                return Err(Error::Usage {
                    message: format!(
                        "invalid image shorthand \"{trimmed}\": missing tag after ':'"
                    ),
                });
            }
            None => "latest",
        };
        return Ok(repo_dev_image(host, target_repo, tag));
    }

    let (pkg_path, tag) = match after_at.split_once(':') {
        Some((p, t)) => {
            if t.trim().is_empty() || t.contains(':') {
                return Err(Error::Usage {
                    message: format!("invalid image shorthand \"{trimmed}\": invalid tag"),
                });
            }
            (p.trim(), t.trim())
        }
        None => (after_at.trim(), "latest"),
    };

    let pkg_path = pkg_path.trim_matches('/');
    if !pkg_path.contains('/')
        || pkg_path
            .split('/')
            .any(|seg| seg.trim().is_empty() || seg.contains(char::is_whitespace))
    {
        return Err(Error::Usage {
            message: format!(
                "invalid image shorthand \"{trimmed}\": expected @repo[:tag] or @org/package[:tag]"
            ),
        });
    }

    let registry = docker_registry_host(host);
    Ok(format!("{registry}/{}:{tag}", pkg_path.to_lowercase()))
}

/// Normalize `--arch` into canonical `"amd64"` or `"arm64"`.
pub fn normalize_arch(raw: &str) -> Result<String> {
    match raw.trim().to_lowercase().as_str() {
        "amd64" | "x86_64" | "x64" | "cnb:arch:amd64" => Ok("amd64".into()),
        "arm64" | "arm64/v8" | "aarch64" | "cnb:arch:arm64:v8" => Ok("arm64".into()),
        other => Err(Error::Usage {
            message: format!("unsupported architecture \"{other}\": expected `amd64` or `arm64`"),
        }),
    }
}

/// Normalize GPU mode string (`"gpu"` or `"l40"`).
pub fn normalize_gpu(raw: &str) -> Result<String> {
    match raw.trim().to_lowercase().as_str() {
        "true" | "1" | "yes" | "gpu" | "default" | "cnb:arch:amd64:gpu" => Ok("gpu".into()),
        "l40" | "cnb:arch:amd64:gpu:l40" => Ok("l40".into()),
        other => Err(Error::Usage {
            message: format!("unsupported GPU tier \"{other}\": expected `gpu` or `l40`"),
        }),
    }
}

/// Validate `runner.cpus` against CNB node limits (`1..=64` on amd64, `1..=16` on arm64).
pub fn validate_cpus(cpus: u32, arch: Option<&str>) -> Result<()> {
    let max = if arch == Some("arm64") { 16 } else { 64 };
    if !(1..=max).contains(&cpus) {
        return Err(Error::Usage {
            message: format!(
                "invalid --cpus {cpus}: must be between 1 and {max}{}",
                if arch == Some("arm64") {
                    " on arm64 nodes"
                } else {
                    ""
                }
            ),
        });
    }
    Ok(())
}

/// Validate CNB `keepAliveTimeout` values (`<positive_int>[ms|s|m|h]`).
pub fn validate_keep_alive(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::Usage {
            message: "--keep-alive cannot be empty (e.g. `30m`, `2h`, `3600s`)".into(),
        });
    }
    let digits_end = trimmed
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(trimmed.len());
    let (num_part, unit_part) = trimmed.split_at(digits_end);
    let val: u64 = num_part.parse().map_err(|_| Error::Usage {
        message: format!(
            "invalid --keep-alive \"{trimmed}\": expected duration like `30m`, `2h`, `600s`, or `600000ms`"
        ),
    })?;
    if val == 0 {
        return Err(Error::Usage {
            message: "invalid --keep-alive: duration must be greater than 0".into(),
        });
    }
    if !matches!(unit_part, "" | "ms" | "s" | "m" | "h") {
        return Err(Error::Usage {
            message: format!(
                "invalid --keep-alive unit \"{unit_part}\" in \"{trimmed}\": supported units are ms, s, m, h"
            ),
        });
    }
    Ok(trimmed.to_string())
}

/// Normalize a volume declaration, defaulting bare `<path>` entries to `<path>:copy-on-write`.
pub fn normalize_volume_spec(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::Usage {
            message: "cache volume specification cannot be empty".into(),
        });
    }
    if trimmed.contains(':') {
        Ok(trimmed.to_string())
    } else {
        Ok(format!("{trimmed}:copy-on-write"))
    }
}

/// Extract the container mount path from `<path>`, `<path>:<type>`, or `<group>:<path>:<type>`.
fn extract_volume_mount_path(spec: &str) -> &str {
    let parts: Vec<&str> = spec.split(':').collect();
    match parts.as_slice() {
        [only] => only.trim_end_matches('/'),
        [first, second] => {
            if second.starts_with('/') || second.starts_with("./") {
                second.trim_end_matches('/')
            } else {
                first.trim_end_matches('/')
            }
        }
        [_, middle, ..] => middle.trim_end_matches('/'),
        [] => "",
    }
}

/// True when `a` and `b` violate CNB's volume containment rule (equal or one is an ancestor dir of the other).
fn paths_overlap(a: &str, b: &str) -> bool {
    let a = a.trim_end_matches('/');
    let b = b.trim_end_matches('/');
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    let a_prefix = format!("{a}/");
    let b_prefix = format!("{b}/");
    b.starts_with(&a_prefix) || a.starts_with(&b_prefix)
}

/// Merge volume lists in priority order (`high_priority` wins over `low_priority`),
/// skipping any lower-priority volume whose mount path duplicates or overlaps
/// an already-selected mount path, and capping at CNB's 32-volume limit.
pub fn merge_volumes(priority_groups: &[Vec<String>]) -> Vec<String> {
    let mut selected: Vec<String> = Vec::new();
    let mut mount_paths: Vec<String> = Vec::new();

    for group in priority_groups {
        for raw in group {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mount = extract_volume_mount_path(trimmed).to_string();
            if mount.is_empty() {
                continue;
            }
            if mount_paths
                .iter()
                .any(|existing| paths_overlap(existing, &mount))
            {
                continue;
            }
            if selected.len() >= 32 {
                break;
            }
            mount_paths.push(mount);
            selected.push(trimmed.to_string());
        }
    }
    selected
}

// ---------------------------------------------------------------------------
// Layer 1: Repository Environment Auto-Detection & Inheritance
// ---------------------------------------------------------------------------

/// Repository files & `.cnb.yml` metadata discovered locally or via CNB Contents API.
#[derive(Debug, Clone, Default)]
pub struct DetectedRepoEnv {
    pub cnb_yml: Option<String>,
    pub has_ide_dockerfile: bool,
    pub devcontainer_path: Option<String>,
    pub root_files: BTreeSet<String>,
}

impl DetectedRepoEnv {
    /// Inspect a local repository directory on disk (zero network latency).
    pub fn from_local_dir(root: &Path) -> Self {
        let mut env = DetectedRepoEnv::default();
        let cnb_yml_path = root.join(".cnb.yml");
        if cnb_yml_path.is_file() {
            env.cnb_yml = std::fs::read_to_string(&cnb_yml_path).ok();
        }
        if root.join(".ide").join("Dockerfile").is_file() {
            env.has_ide_dockerfile = true;
        }
        if root
            .join(".devcontainer")
            .join("devcontainer.json")
            .is_file()
        {
            env.devcontainer_path = Some(".devcontainer/devcontainer.json".into());
        } else if root.join(".devcontainer.json").is_file() {
            env.devcontainer_path = Some(".devcontainer.json".into());
        }

        for candidate in KNOWN_LOCKFILES.iter().chain(KNOWN_MANIFESTS.iter()) {
            if root.join(candidate).is_file() {
                env.root_files.insert((*candidate).to_string());
            }
        }
        env
    }

    /// Detected lockfiles in deterministic order for `docker.build.versionBy`.
    pub fn detected_lockfiles(&self) -> Vec<String> {
        KNOWN_LOCKFILES
            .iter()
            .filter(|name| self.root_files.contains(**name))
            .map(|s| (*s).to_string())
            .collect()
    }

    /// Detected manifests + lockfiles for `docker.build.by` so `COPY Cargo.toml Cargo.lock ./`
    /// or `COPY package.json package-lock.json ./` in `.ide/Dockerfile` has full context.
    pub fn detected_build_by_files(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut push_unique = |f: &str| {
            if self.root_files.contains(f) && !out.iter().any(|x| x == f) {
                out.push(f.to_string());
            }
        };

        if self.root_files.contains("Cargo.lock") {
            push_unique("Cargo.toml");
            push_unique("Cargo.lock");
        }
        if self.root_files.contains("package-lock.json") {
            push_unique("package.json");
            push_unique("package-lock.json");
        }
        if self.root_files.contains("pnpm-lock.yaml") {
            push_unique("package.json");
            push_unique("pnpm-lock.yaml");
        }
        if self.root_files.contains("uv.lock") {
            push_unique("pyproject.toml");
            push_unique("uv.lock");
        }
        if self.root_files.contains("go.sum") {
            push_unique("go.mod");
            push_unique("go.sum");
        }
        if self.root_files.contains("requirements.txt") {
            push_unique("requirements.txt");
        }
        out
    }

    /// Inferred OverlayFS `copy-on-write` node cache volumes for detected ecosystems.
    pub fn inferred_cow_volumes(&self) -> Vec<String> {
        let mut vols = Vec::new();
        if self.root_files.contains("Cargo.lock") || self.root_files.contains("Cargo.toml") {
            vols.push("/root/.cargo:copy-on-write".into());
        }
        if self.root_files.contains("package-lock.json") {
            vols.push("/root/.npm:copy-on-write".into());
        }
        if self.root_files.contains("pnpm-lock.yaml") {
            vols.push("/root/.local/share/pnpm/store:copy-on-write".into());
        }
        if self.root_files.contains("uv.lock") {
            vols.push("/root/.cache/uv:copy-on-write".into());
        } else if self.root_files.contains("requirements.txt") {
            vols.push("/root/.cache/pip:copy-on-write".into());
        }
        if self.root_files.contains("go.sum") || self.root_files.contains("go.mod") {
            vols.push("/go/pkg/mod:copy-on-write".into());
        }
        vols
    }
}

/// Detect repository environment locally when `ctx.cwd` is a checkout of `repo`,
/// or best-effort via `GET /{repo}/-/git/contents` when targeting a remote repo.
pub async fn detect_repo_env(
    ctx: &Context,
    repo: &RepoRef,
    branch: Option<&str>,
) -> DetectedRepoEnv {
    if let Some(root) = crate::repo::find_repo_root(&ctx.cwd) {
        let local_matches = crate::repo::resolve(None, ctx.host(), &ctx.cwd)
            .ok()
            .is_some_and(|local| {
                local.owner.eq_ignore_ascii_case(&repo.owner)
                    && local.name.eq_ignore_ascii_case(&repo.name)
            });
        if local_matches {
            return DetectedRepoEnv::from_local_dir(&root);
        }
    }

    detect_repo_env_remote(ctx, repo, branch).await
}

async fn detect_repo_env_remote(
    ctx: &Context,
    repo: &RepoRef,
    branch: Option<&str>,
) -> DetectedRepoEnv {
    let mut detected = DetectedRepoEnv::default();
    let query = crate::query!("ref" => branch);
    let root_path = ctx.repo_path(repo, "git/contents");
    let Ok(root_listing) = ctx.client.get::<Content>(&root_path, &query).await else {
        return detected;
    };

    let mut has_cnb_yml = false;
    let mut has_ide_dir = false;
    let mut has_devcontainer_dir = false;

    for entry in &root_listing.entries {
        let Some(name) = entry.name.as_deref() else {
            continue;
        };
        let is_dir = entry.kind.as_deref() == Some("dir");
        match name {
            ".cnb.yml" if !is_dir => has_cnb_yml = true,
            ".devcontainer.json" if !is_dir => {
                detected.devcontainer_path = Some(".devcontainer.json".into());
            }
            ".ide" if is_dir => has_ide_dir = true,
            ".devcontainer" if is_dir => has_devcontainer_dir = true,
            other
                if !is_dir
                    && (KNOWN_LOCKFILES.contains(&other) || KNOWN_MANIFESTS.contains(&other)) =>
            {
                detected.root_files.insert(other.to_string());
            }
            _ => {}
        }
    }

    if has_cnb_yml {
        let cnb_path = ctx.repo_path(repo, "git/contents/.cnb.yml");
        if let Ok(file) = ctx.client.get::<Content>(&cnb_path, &query).await {
            detected.cnb_yml = decode_base64_content(&file);
        }
    }
    if has_ide_dir {
        let ide_path = ctx.repo_path(repo, "git/contents/.ide");
        if let Ok(dir) = ctx.client.get::<Content>(&ide_path, &query).await {
            detected.has_ide_dockerfile = dir
                .entries
                .iter()
                .any(|e| e.name.as_deref() == Some("Dockerfile"));
        }
    }
    if has_devcontainer_dir && detected.devcontainer_path.is_none() {
        let dc_path = ctx.repo_path(repo, "git/contents/.devcontainer");
        let has_dc = ctx
            .client
            .get::<Content>(&dc_path, &query)
            .await
            .is_ok_and(|dir| {
                dir.entries
                    .iter()
                    .any(|e| e.name.as_deref() == Some("devcontainer.json"))
            });
        if has_dc {
            detected.devcontainer_path = Some(".devcontainer/devcontainer.json".into());
        }
    }

    detected
}

fn decode_base64_content(content: &Content) -> Option<String> {
    let raw = content.content.as_deref()?;
    if content.encoding.as_deref() == Some("base64") {
        let cleaned: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(cleaned)
            .ok()?;
        String::from_utf8(bytes).ok()
    } else {
        Some(raw.to_string())
    }
}

// ---------------------------------------------------------------------------
// Layer 1 + Layer 4: Dynamic `.cnb.yml` Workspace Config Synthesis
// ---------------------------------------------------------------------------

/// Effective launch parameters merged from an optional [`WorkspaceProfile`] and CLI flags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceLaunchSpec {
    pub image: Option<String>,
    pub dockerfile: Option<String>,
    pub cache_by: Vec<String>,
    pub volumes: Vec<String>,
    pub arch: Option<String>,
    pub cpus: Option<u32>,
    /// `"gpu"` or `"l40"`.
    pub gpu: Option<String>,
    pub dind: bool,
    pub keep_alive: Option<String>,
    pub env: BTreeMap<String, String>,
}

/// Raw CLI override inputs passed from `cnb ws create` / `cnb ws rebuild`.
#[derive(Debug, Clone, Default)]
pub struct CliLaunchOverrides {
    pub profile: Option<String>,
    pub image: Option<String>,
    pub dockerfile: Option<String>,
    pub cache_by: Vec<String>,
    pub volumes: Vec<String>,
    pub arch: Option<String>,
    pub cpus: Option<u32>,
    pub gpu: bool,
    pub gpu_l40: bool,
    pub dind: bool,
    pub keep_alive: Option<String>,
    pub env: Vec<String>,
}

impl CliLaunchOverrides {
    /// True when any dynamic compute, container image, cache, or profile flag is active
    /// (requiring `POST /{repo}/-/build/start` with inline `.cnb.yml` instead of bare `workspace/start`).
    pub fn has_custom_pipeline_overrides(&self) -> bool {
        self.profile
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            || self.image.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self
                .dockerfile
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            || !self.cache_by.is_empty()
            || !self.volumes.is_empty()
            || self.arch.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.cpus.is_some()
            || self.gpu
            || self.gpu_l40
            || self.dind
            || self
                .keep_alive
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            || !self.env.is_empty()
    }
}

/// Merge a named [`WorkspaceProfile`] (from `cfg.profiles`) with CLI overrides,
/// validating all compute ranges, durations, env pairs, and image shorthands.
pub fn resolve_launch_spec(
    cfg: &Config,
    overrides: &CliLaunchOverrides,
    repo: Option<&RepoRef>,
) -> Result<WorkspaceLaunchSpec> {
    let base = match overrides
        .profile
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(name) => cfg.profiles.get(name).cloned().ok_or_else(|| Error::Usage {
            message: format!(
                "workspace profile \"{name}\" not found in config; run `cnb ws profile list` to inspect saved profiles"
            ),
        })?,
        None => WorkspaceProfile::default(),
    };

    let cli_image = overrides
        .image
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let cli_dockerfile = overrides
        .dockerfile
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // CLI `--image` overrides a profile's `dockerfile` unless `--dockerfile` was also passed;
    // CLI `--dockerfile` overrides a profile's `image` unless `--image` was also passed.
    let (raw_image, raw_dockerfile) = match (cli_image, cli_dockerfile) {
        (Some(img), Some(df)) => (Some(img.to_string()), Some(df.to_string())),
        (Some(img), None) => (Some(img.to_string()), None),
        (None, Some(df)) => (None, Some(df.to_string())),
        (None, None) => (base.image.clone(), base.dockerfile.clone()),
    };

    let resolved_image = match raw_image {
        Some(img) => Some(resolve_image_ref(&img, &cfg.host, repo)?),
        None => None,
    };

    let arch = match overrides
        .arch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(base.arch.as_deref())
    {
        Some(a) => Some(normalize_arch(a)?),
        None => None,
    };

    let gpu = if overrides.gpu_l40 {
        Some("l40".to_string())
    } else if overrides.gpu {
        Some("gpu".to_string())
    } else if let Some(g) = base.gpu.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(normalize_gpu(g)?)
    } else {
        None
    };

    if gpu.is_some() && arch.as_deref() == Some("arm64") {
        return Err(Error::Usage {
            message:
                "CNB GPU nodes (`cnb:arch:amd64:gpu`) are only available on `amd64`, not `arm64`"
                    .into(),
        });
    }

    let cpus = overrides.cpus.or(base.cpus);
    if let Some(c) = cpus {
        validate_cpus(c, arch.as_deref())?;
    }

    let keep_alive = match overrides
        .keep_alive
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(base.keep_alive.as_deref())
    {
        Some(ka) => Some(validate_keep_alive(ka)?),
        None => None,
    };

    let cache_by = if !overrides.cache_by.is_empty() {
        clean_string_list(&overrides.cache_by)
    } else {
        clean_string_list(&base.cache_by)
    };

    let mut cli_vols = Vec::with_capacity(overrides.volumes.len());
    for v in &overrides.volumes {
        cli_vols.push(normalize_volume_spec(v)?);
    }
    let mut prof_vols = Vec::with_capacity(base.volumes.len());
    for v in &base.volumes {
        prof_vols.push(normalize_volume_spec(v)?);
    }
    let volumes = merge_volumes(&[cli_vols, prof_vols]);

    let mut env = base.env;
    let cli_env = crate::cmd::run::parse_env(&overrides.env)?;
    for (k, v) in cli_env {
        env.insert(k, v);
    }

    Ok(WorkspaceLaunchSpec {
        image: resolved_image,
        dockerfile: raw_dockerfile,
        cache_by,
        volumes,
        arch,
        cpus,
        gpu,
        dind: overrides.dind || base.dind,
        keep_alive,
        env,
    })
}

fn clean_string_list(items: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        let t = item.trim();
        if !t.is_empty() && !out.iter().any(|existing| existing == t) {
            out.push(t.to_string());
        }
    }
    out
}

/// Runner tag selected for a [`WorkspaceLaunchSpec`], if any.
pub fn runner_tag_for(spec: &WorkspaceLaunchSpec) -> Option<&'static str> {
    match spec.gpu.as_deref() {
        Some("l40") => Some("cnb:arch:amd64:gpu:L40"),
        Some(_) => Some("cnb:arch:amd64:gpu"),
        None => match spec.arch.as_deref() {
            Some("arm64") => Some("cnb:arch:arm64:v8"),
            Some("amd64") => Some("cnb:arch:amd64"),
            _ => None,
        },
    }
}

/// Extract the first matching `vscode` pipeline mapping from a repository `.cnb.yml`.
fn extract_inherited_vscode_pipeline(cnb_yml: &str, branch: Option<&str>) -> Option<Mapping> {
    let doc: YamlValue = serde_yaml::from_str(cnb_yml).ok()?;
    let root = doc.as_mapping()?;

    // Priority: exact branch key -> wildcard `**` / `(**)` -> fallback `$` -> any key containing `vscode`.
    let mut candidates: Vec<&YamlValue> = Vec::new();
    if let Some(v) = branch
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|b| root.get(YamlValue::String(b.to_string())))
    {
        candidates.push(v);
    }
    for wildcard in ["**", "(**)", "$"] {
        if let Some(v) = root.get(YamlValue::String(wildcard.to_string())) {
            candidates.push(v);
        }
    }
    for (_, v) in root {
        candidates.push(v);
    }

    for branch_block in candidates {
        let Some(events) = branch_block.as_mapping() else {
            continue;
        };
        let Some(vscode_entry) = events.get(YamlValue::String("vscode".into())) else {
            continue;
        };
        match vscode_entry {
            YamlValue::Sequence(seq) => {
                if let Some(first_map) = seq.iter().find_map(YamlValue::as_mapping) {
                    return Some(first_map.clone());
                }
            }
            YamlValue::Mapping(map) => {
                // Either `{ docker: ..., services: ... }` directly or `{ pipeline_name: { ... } }`.
                if map.contains_key(YamlValue::String("services".into()))
                    || map.contains_key(YamlValue::String("docker".into()))
                    || map.contains_key(YamlValue::String("stages".into()))
                {
                    return Some(map.clone());
                }
                if let Some(first_inner) = map.values().find_map(YamlValue::as_mapping) {
                    return Some(first_inner.clone());
                }
            }
            _ => {}
        }
    }
    None
}

fn yaml_key(k: &str) -> YamlValue {
    YamlValue::String(k.to_string())
}

fn yaml_seq_strings(items: &[String]) -> YamlValue {
    YamlValue::Sequence(items.iter().cloned().map(YamlValue::String).collect())
}

/// Generate a complete, self-contained `.cnb.yml` YAML payload for
/// `POST /{repo}/-/build/start` (`event: "api_trigger_cnb_ws"`), combining
/// Layer 1 repo auto-inheritance, Layer 2 image shorthands, and Layer 4 profiles.
pub fn generate_workspace_cnb_yml(
    spec: &WorkspaceLaunchSpec,
    detected: &DetectedRepoEnv,
    host: &str,
    repo: &RepoRef,
    branch: Option<&str>,
) -> Result<String> {
    let inherited = detected
        .cnb_yml
        .as_deref()
        .and_then(|raw| extract_inherited_vscode_pipeline(raw, branch));

    let mut pipeline = Mapping::new();

    // 1. Name
    let inherited_name = inherited
        .as_ref()
        .and_then(|m| m.get(yaml_key("name")))
        .and_then(YamlValue::as_str);
    pipeline.insert(
        yaml_key("name"),
        YamlValue::String(inherited_name.unwrap_or("cnb-workspace").to_string()),
    );

    // 2. Runner (`cpus`, `tags`)
    let mut runner = inherited
        .as_ref()
        .and_then(|m| m.get(yaml_key("runner")))
        .and_then(YamlValue::as_mapping)
        .cloned()
        .unwrap_or_default();
    if let Some(cpus) = spec.cpus {
        runner.insert(yaml_key("cpus"), YamlValue::Number(cpus.into()));
    }
    if let Some(tag) = runner_tag_for(spec) {
        runner.insert(yaml_key("tags"), YamlValue::String(tag.to_string()));
    }
    if !runner.is_empty() {
        pipeline.insert(yaml_key("runner"), YamlValue::Mapping(runner));
    }

    // 3. Docker (`image` / `build` / `devcontainer` + `volumes`)
    let inherited_docker = inherited
        .as_ref()
        .and_then(|m| m.get(yaml_key("docker")))
        .and_then(YamlValue::as_mapping);

    let inherited_volumes = extract_inherited_volumes(inherited_docker);
    let inferred_volumes = detected.inferred_cow_volumes();
    let effective_volumes =
        merge_volumes(&[spec.volumes.clone(), inherited_volumes, inferred_volumes]);

    let docker_map = build_docker_mapping(
        spec,
        detected,
        inherited_docker,
        &effective_volumes,
        host,
        repo,
    )?;
    pipeline.insert(yaml_key("docker"), YamlValue::Mapping(docker_map));

    // 4. Services (`vscode` with optional `keepAliveTimeout`, plus `docker` when DinD)
    let inherited_services = inherited
        .as_ref()
        .and_then(|m| m.get(yaml_key("services")))
        .and_then(YamlValue::as_sequence);
    let inherited_has_dind = inherited_services.is_some_and(|seq| {
        seq.iter().any(|item| {
            item.as_str() == Some("docker")
                || item
                    .as_mapping()
                    .and_then(|m| m.get(yaml_key("name")))
                    .and_then(YamlValue::as_str)
                    == Some("docker")
        })
    });
    let inherited_keep_alive = inherited_services.and_then(|seq| {
        seq.iter().find_map(|item| {
            let m = item.as_mapping()?;
            if m.get(yaml_key("name"))?.as_str()? != "vscode" {
                return None;
            }
            m.get(yaml_key("options"))?
                .as_mapping()?
                .get(yaml_key("keepAliveTimeout"))
                .cloned()
        })
    });

    let mut services_seq: Vec<YamlValue> = Vec::new();
    if let Some(ka) = spec.keep_alive.as_deref() {
        let mut opts = Mapping::new();
        opts.insert(
            yaml_key("keepAliveTimeout"),
            YamlValue::String(ka.to_string()),
        );
        let mut vscode_svc = Mapping::new();
        vscode_svc.insert(yaml_key("name"), YamlValue::String("vscode".into()));
        vscode_svc.insert(yaml_key("options"), YamlValue::Mapping(opts));
        services_seq.push(YamlValue::Mapping(vscode_svc));
    } else if let Some(inherited_ka) = inherited_keep_alive {
        let mut opts = Mapping::new();
        opts.insert(yaml_key("keepAliveTimeout"), inherited_ka);
        let mut vscode_svc = Mapping::new();
        vscode_svc.insert(yaml_key("name"), YamlValue::String("vscode".into()));
        vscode_svc.insert(yaml_key("options"), YamlValue::Mapping(opts));
        services_seq.push(YamlValue::Mapping(vscode_svc));
    } else {
        services_seq.push(YamlValue::String("vscode".into()));
    }

    if spec.dind || inherited_has_dind {
        services_seq.push(YamlValue::String("docker".into()));
    }
    pipeline.insert(yaml_key("services"), YamlValue::Sequence(services_seq));

    // 5. Preserve `imports` & `git` from `.cnb.yml` if present
    if let Some(inh) = &inherited {
        for key in ["imports", "git"] {
            if let Some(val) = inh.get(yaml_key(key)) {
                pipeline.insert(yaml_key(key), val.clone());
            }
        }
    }

    // 6. Merge `env` (inherited < profile/CLI)
    let mut merged_env = Mapping::new();
    if let Some(inh_env) = inherited
        .as_ref()
        .and_then(|m| m.get(yaml_key("env")))
        .and_then(YamlValue::as_mapping)
    {
        for (k, v) in inh_env {
            merged_env.insert(k.clone(), v.clone());
        }
    }
    for (k, v) in &spec.env {
        merged_env.insert(yaml_key(k), YamlValue::String(v.clone()));
    }
    if !merged_env.is_empty() {
        pipeline.insert(yaml_key("env"), YamlValue::Mapping(merged_env));
    }

    // 7. Preserve `stages` & `endStages` from `.cnb.yml` if present
    if let Some(inh) = &inherited {
        for key in ["stages", "endStages"] {
            if let Some(val) = inh.get(yaml_key(key)) {
                pipeline.insert(yaml_key(key), val.clone());
            }
        }
    }

    // Wrap under `$` -> `api_trigger_cnb_ws` -> `[pipeline]`
    let mut events = Mapping::new();
    events.insert(
        yaml_key(WS_API_TRIGGER_EVENT),
        YamlValue::Sequence(vec![YamlValue::Mapping(pipeline)]),
    );
    let mut root = Mapping::new();
    root.insert(yaml_key("$"), YamlValue::Mapping(events));

    serde_yaml::to_string(&YamlValue::Mapping(root)).map_err(Error::from)
}

fn extract_inherited_volumes(inherited_docker: Option<&Mapping>) -> Vec<String> {
    let Some(docker) = inherited_docker else {
        return Vec::new();
    };
    let Some(vols) = docker.get(yaml_key("volumes")) else {
        return Vec::new();
    };
    match vols {
        YamlValue::String(s) => s
            .split(',')
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
        YamlValue::Sequence(seq) => seq
            .iter()
            .filter_map(YamlValue::as_str)
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

fn build_docker_mapping(
    spec: &WorkspaceLaunchSpec,
    detected: &DetectedRepoEnv,
    inherited_docker: Option<&Mapping>,
    volumes: &[String],
    host: &str,
    repo: &RepoRef,
) -> Result<Mapping> {
    let mut docker = Mapping::new();

    let build_value_for = |df_path: &str| -> YamlValue {
        let (by_files, version_by_files) = if !spec.cache_by.is_empty() {
            (spec.cache_by.clone(), spec.cache_by.clone())
        } else {
            (
                detected.detected_build_by_files(),
                detected.detected_lockfiles(),
            )
        };

        if by_files.is_empty() && version_by_files.is_empty() {
            let mut b = Mapping::new();
            b.insert(
                yaml_key("dockerfile"),
                YamlValue::String(df_path.to_string()),
            );
            YamlValue::Mapping(b)
        } else {
            let mut b = Mapping::new();
            b.insert(
                yaml_key("dockerfile"),
                YamlValue::String(df_path.to_string()),
            );
            if !by_files.is_empty() {
                b.insert(yaml_key("by"), yaml_seq_strings(&by_files));
            }
            if !version_by_files.is_empty() {
                b.insert(yaml_key("versionBy"), yaml_seq_strings(&version_by_files));
            }
            YamlValue::Mapping(b)
        }
    };

    if let Some(df) = spec.dockerfile.as_deref() {
        // Explicit CLI or Profile `dockerfile`
        docker.insert(yaml_key("build"), build_value_for(df));
        if let Some(img) = spec.image.as_deref() {
            let resolved = resolve_image_ref(img, host, Some(repo))?;
            docker.insert(yaml_key("image"), YamlValue::String(resolved));
        }
    } else if let Some(img) = spec.image.as_deref() {
        // Explicit CLI or Profile `image` (must NOT emit `build`/`devcontainer` which would outrank `image`)
        let resolved = resolve_image_ref(img, host, Some(repo))?;
        docker.insert(yaml_key("image"), YamlValue::String(resolved));
    } else if let Some(inh) = inherited_docker {
        // Inherit `.cnb.yml` `vscode.docker` (`build`, `devcontainer`, `image`)
        for (k, v) in inh {
            if k.as_str() == Some("volumes") {
                continue;
            }
            if k.as_str() == Some("build") {
                if let Some(df_str) = v.as_str() {
                    docker.insert(yaml_key("build"), build_value_for(df_str));
                    continue;
                } else if let Some(mut b_map) = v.as_mapping().cloned() {
                    if !spec.cache_by.is_empty() {
                        b_map.insert(yaml_key("by"), yaml_seq_strings(&spec.cache_by));
                        b_map.insert(yaml_key("versionBy"), yaml_seq_strings(&spec.cache_by));
                    } else if !b_map.contains_key(yaml_key("by"))
                        && !b_map.contains_key(yaml_key("versionBy"))
                    {
                        let by_files = detected.detected_build_by_files();
                        let ver_files = detected.detected_lockfiles();
                        if !by_files.is_empty() {
                            b_map.insert(yaml_key("by"), yaml_seq_strings(&by_files));
                        }
                        if !ver_files.is_empty() {
                            b_map.insert(yaml_key("versionBy"), yaml_seq_strings(&ver_files));
                        }
                    }
                    docker.insert(yaml_key("build"), YamlValue::Mapping(b_map));
                    continue;
                }
            }
            docker.insert(k.clone(), v.clone());
        }
        if !docker.contains_key(yaml_key("image"))
            && !docker.contains_key(yaml_key("build"))
            && !docker.contains_key(yaml_key("devcontainer"))
        {
            docker.insert(
                yaml_key("image"),
                YamlValue::String(DEFAULT_DEV_IMAGE.to_string()),
            );
        }
    } else if detected.has_ide_dockerfile {
        // Auto-detected `.ide/Dockerfile`
        docker.insert(yaml_key("build"), build_value_for(".ide/Dockerfile"));
        docker.insert(
            yaml_key("image"),
            YamlValue::String(DEFAULT_DEV_IMAGE.to_string()),
        );
    } else if let Some(dc) = detected.devcontainer_path.as_deref() {
        // Auto-detected `.devcontainer/devcontainer.json`
        docker.insert(yaml_key("devcontainer"), YamlValue::String(dc.to_string()));
    } else {
        // Default CNB dev environment image
        docker.insert(
            yaml_key("image"),
            YamlValue::String(DEFAULT_DEV_IMAGE.to_string()),
        );
    }

    if !volumes.is_empty() {
        docker.insert(yaml_key("volumes"), yaml_seq_strings(volumes));
    }

    Ok(docker)
}

// ---------------------------------------------------------------------------
// Layer 2: `cnb ws image list`
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct RawPackageArtifact {
    pub name: Option<String>,
    pub package: Option<String>,
    pub description: Option<String>,
    pub desc: Option<String>,
    pub pull_count: Option<i64>,
    pub updated_at: Option<String>,
    pub last_push_time: Option<String>,
    pub address: Option<String>,
}

impl RawPackageArtifact {
    fn label(&self) -> Option<&str> {
        self.name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.package
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
    }
}

/// Summary row emitted by `cnb ws image list`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DevImageItem {
    pub owner: String,
    pub package: String,
    pub image: String,
    pub shorthand: String,
    pub tags: Vec<String>,
    pub pull_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

pub async fn run_image(args: &ImageArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        ImageCommand::List(a) => image_list(a, ctx).await,
        ImageCommand::Build(a) => image_build(a, ctx).await,
    }
}

async fn image_list(args: &ImageListArgs, ctx: &Context) -> Result<()> {
    let current_repo = ctx.repo_with_env(args.repo.as_deref()).await.ok();
    let owner = match args
        .group
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(g) => g.trim_matches('/').to_string(),
        None => match &current_repo {
            Some(r) => r.owner.clone(),
            None => {
                let r = ctx.repo_with_env(args.repo.as_deref()).await?;
                r.owner
            }
        },
    };

    let list_path = format!("/{owner}/-/packages");
    let limit = args.out.limit.unwrap_or(30);
    let mut query: Vec<(&str, String)> = vec![
        ("type", "docker".into()),
        ("page", "1".into()),
        ("page_size", limit.clamp(1, 100).to_string()),
    ];
    if let Some(name_filter) = args
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        query.push(("name", name_filter.to_string()));
    }

    let raw_list: serde_json::Value = ctx.client.get(&list_path, &query).await?;
    let mut packages = decode_package_list(&raw_list);
    packages.truncate(limit);

    let registry = docker_registry_host(ctx.host());
    let owner_lower = owner.to_lowercase();
    let mut items: Vec<DevImageItem> = Vec::with_capacity(packages.len());

    for pkg in packages {
        let Some(pkg_name) = pkg.label().map(ToOwned::to_owned) else {
            continue;
        };
        let tags_path = format!(
            "/{owner}/-/packages/docker/{}/-/tags",
            encode_pkg_path(&pkg_name)
        );
        let tags: Vec<String> = match ctx.client.get::<serde_json::Value>(&tags_path, &[]).await {
            Ok(val) => {
                let decoded = decode_package_tags(&val);
                let mut names: Vec<String> = decoded
                    .into_iter()
                    .filter_map(|t| t.label().map(ToOwned::to_owned))
                    .take(8)
                    .collect();
                if names.is_empty() {
                    names.push("latest".into());
                }
                names
            }
            Err(_) => vec!["latest".into()],
        };

        let primary_tag = tags.first().map(String::as_str).unwrap_or("latest");
        let pkg_lower = pkg_name.to_lowercase();
        let full_repo_path = if pkg_lower.starts_with(&format!("{owner_lower}/")) {
            pkg_lower.clone()
        } else {
            format!("{owner_lower}/{pkg_lower}")
        };
        let image = match pkg
            .address
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(addr) if addr.contains(':') => addr.to_string(),
            Some(addr) => format!("{addr}:{primary_tag}"),
            None => format!("{registry}/{full_repo_path}:{primary_tag}"),
        };

        let is_current_repo_dev_env = current_repo.as_ref().is_some_and(|r| {
            let expected = format!("{}/dev-env", r.slug().to_lowercase());
            full_repo_path == expected
        });
        let shorthand = if is_current_repo_dev_env {
            if primary_tag == "latest" {
                "@repo".into()
            } else {
                format!("@repo:{primary_tag}")
            }
        } else if primary_tag == "latest" {
            format!("@{full_repo_path}")
        } else {
            format!("@{full_repo_path}:{primary_tag}")
        };

        let description = pkg
            .description
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| pkg.desc.as_deref().filter(|s| !s.trim().is_empty()))
            .map(ToOwned::to_owned);
        let updated_at = pkg.updated_at.or(pkg.last_push_time);

        items.push(DevImageItem {
            owner: owner.clone(),
            package: pkg_name,
            image,
            shorthand,
            tags,
            pull_count: pkg.pull_count.unwrap_or(0),
            updated_at,
            description,
        });
    }

    crate::cmd::util::emit(
        &ctx.out,
        &items,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if items.is_empty() {
                ctx.out.note(format!(
                    "no Docker images found under {owner}; build one with `cnb ws image build`"
                ));
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["IMAGE", "SHORTHAND", "TAGS", "PULLS", "UPDATED"]);
                for item in &items {
                    t.add_row(vec![
                        text_cell(&item.image),
                        text_cell(&item.shorthand),
                        text_cell(item.tags.join(", ")),
                        num_cell(item.pull_count),
                        text_cell(crate::time::format_relative(item.updated_at.as_deref())),
                    ]);
                }
            });
        },
    )
}

fn decode_package_list(val: &serde_json::Value) -> Vec<RawPackageArtifact> {
    if val.is_array() {
        return serde_json::from_value(val.clone()).unwrap_or_default();
    }
    for key in ["docker", "list", "data", "packages"] {
        if let Some(arr) = val.get(key).filter(|v| v.is_array()) {
            return serde_json::from_value(arr.clone()).unwrap_or_default();
        }
    }
    Vec::new()
}

fn decode_package_tags(val: &serde_json::Value) -> Vec<RawPackageArtifact> {
    if val.is_array() {
        return serde_json::from_value(val.clone()).unwrap_or_default();
    }
    for key in ["docker", "tags", "list", "data"] {
        if let Some(arr) = val.get(key).filter(|v| v.is_array()) {
            return serde_json::from_value(arr.clone()).unwrap_or_default();
        }
    }
    Vec::new()
}

fn encode_pkg_path(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for b in name.trim_matches('/').bytes() {
        let keep = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/');
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Layer 3: `cnb ws image build`
// ---------------------------------------------------------------------------

/// Result emitted by `cnb ws image build`.
#[derive(Debug, Clone, Serialize)]
pub struct ImageBuildResult {
    pub sn: String,
    pub repo: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub mode: String,
    pub dockerfile: String,
    pub image: String,
    pub shorthand: String,
    #[serde(rename = "buildLogUrl", skip_serializing_if = "Option::is_none")]
    pub build_log_url: Option<String>,
    pub status: String,
}

/// Build the inline `.cnb.yml` config for `cnb ws image build`.
pub fn generate_image_build_cnb_yml(
    args: &ImageBuildArgs,
    detected: &DetectedRepoEnv,
    target_image: &str,
) -> Result<String> {
    let dockerfile = args.dockerfile.trim();
    if dockerfile.is_empty() {
        return Err(Error::Usage {
            message: "--dockerfile cannot be empty".into(),
        });
    }
    let arch = match args
        .arch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(a) => Some(normalize_arch(a)?),
        None => None,
    };
    if let Some(cpus) = args.cpus {
        validate_cpus(cpus, arch.as_deref())?;
    }
    let build_args = crate::cmd::run::parse_env(&args.build_args)?;

    let mut pipeline = Mapping::new();
    pipeline.insert(
        yaml_key("name"),
        YamlValue::String("cnb-ws-image-prebuild".into()),
    );

    let mut runner = Mapping::new();
    if let Some(cpus) = args.cpus {
        runner.insert(yaml_key("cpus"), YamlValue::Number(cpus.into()));
    }
    if let Some(a) = arch.as_deref() {
        let tag = if a == "arm64" {
            "cnb:arch:arm64:v8"
        } else {
            "cnb:arch:amd64"
        };
        runner.insert(yaml_key("tags"), YamlValue::String(tag.into()));
    }
    if !runner.is_empty() {
        pipeline.insert(yaml_key("runner"), YamlValue::Mapping(runner));
    }

    let stages = match args.mode {
        ImageBuildMode::Push => {
            pipeline.insert(
                yaml_key("services"),
                YamlValue::Sequence(vec![YamlValue::String("docker".into())]),
            );
            let mut build_cmd = format!(
                "docker build -f {} -t {}",
                crate::cmd::util::shell_quote(dockerfile),
                crate::cmd::util::shell_quote(target_image),
            );
            for (k, v) in &build_args {
                build_cmd.push_str(&format!(
                    " --build-arg {}",
                    crate::cmd::util::shell_quote(&format!("{k}={v}"))
                ));
            }
            build_cmd.push_str(" .");
            let push_cmd = format!(
                "docker push {}",
                crate::cmd::util::shell_quote(target_image)
            );

            let mut stage = Mapping::new();
            stage.insert(
                yaml_key("name"),
                YamlValue::String("build and push workspace image".into()),
            );
            stage.insert(
                yaml_key("script"),
                YamlValue::Sequence(vec![
                    YamlValue::String(build_cmd),
                    YamlValue::String(push_cmd),
                ]),
            );
            vec![YamlValue::Mapping(stage)]
        }
        ImageBuildMode::Cache => {
            let mut options = Mapping::new();
            options.insert(
                yaml_key("dockerfile"),
                YamlValue::String(dockerfile.to_string()),
            );

            let (by_files, ver_files) = if !args.cache_by.is_empty() {
                let cleaned = clean_string_list(&args.cache_by);
                (cleaned.clone(), cleaned)
            } else {
                (
                    detected.detected_build_by_files(),
                    detected.detected_lockfiles(),
                )
            };
            if !by_files.is_empty() {
                options.insert(yaml_key("by"), yaml_seq_strings(&by_files));
            }
            if !ver_files.is_empty() {
                options.insert(yaml_key("versionBy"), yaml_seq_strings(&ver_files));
            }
            if !build_args.is_empty() {
                let mut ba_map = Mapping::new();
                for (k, v) in &build_args {
                    ba_map.insert(yaml_key(k), YamlValue::String(v.clone()));
                }
                options.insert(yaml_key("buildArgs"), YamlValue::Mapping(ba_map));
            }
            options.insert(yaml_key("sync"), YamlValue::Bool(true));

            let mut exports = Mapping::new();
            exports.insert(
                yaml_key("name"),
                YamlValue::String("DOCKER_CACHE_IMAGE_NAME".into()),
            );

            let mut stage = Mapping::new();
            stage.insert(
                yaml_key("name"),
                YamlValue::String("build workspace cache image".into()),
            );
            stage.insert(yaml_key("type"), YamlValue::String("docker:cache".into()));
            stage.insert(yaml_key("options"), YamlValue::Mapping(options));
            stage.insert(yaml_key("exports"), YamlValue::Mapping(exports));
            vec![YamlValue::Mapping(stage)]
        }
    };

    pipeline.insert(yaml_key("stages"), YamlValue::Sequence(stages));

    let mut events = Mapping::new();
    events.insert(
        yaml_key(IMAGE_BUILD_TRIGGER_EVENT),
        YamlValue::Sequence(vec![YamlValue::Mapping(pipeline)]),
    );
    let mut root = Mapping::new();
    root.insert(yaml_key("$"), YamlValue::Mapping(events));

    serde_yaml::to_string(&YamlValue::Mapping(root)).map_err(Error::from)
}

async fn image_build(args: &ImageBuildArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let branch = args
        .branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            if args.repo.is_none() && ctx.repo_override.is_none() {
                super::lifecycle::detect_local_branch(&ctx.cwd)
            } else {
                None
            }
        });

    let tag = args.tag.trim();
    if tag.is_empty() || tag.contains(':') || tag.contains(char::is_whitespace) {
        return Err(Error::Usage {
            message: format!("invalid --tag \"{tag}\""),
        });
    }
    let target_image = repo_dev_image(ctx.host(), &repo, tag);
    let shorthand = if tag == "latest" {
        "@repo".to_string()
    } else {
        format!("@repo:{tag}")
    };

    let detected = detect_repo_env(ctx, &repo, branch.as_deref()).await;
    let config_yaml = generate_image_build_cnb_yml(args, &detected, &target_image)?;

    if args.dry_run {
        let preview = serde_json::json!({
            "repo": repo.slug(),
            "branch": branch,
            "mode": args.mode.as_str(),
            "image": target_image,
            "shorthand": shorthand,
            "config": config_yaml,
        });
        return crate::cmd::util::emit(
            &ctx.out,
            &preview,
            &args.out.fields(),
            args.out.template.as_deref(),
            || {
                ctx.out.line(config_yaml.trim_end());
            },
        );
    }

    let req = StartBuildReq {
        branch: branch.clone(),
        config: Some(config_yaml),
        env: BTreeMap::new(),
        event: IMAGE_BUILD_TRIGGER_EVENT.into(),
        sha: None,
        sync: None,
        tag: None,
        title: Some(format!("Prebuild workspace image ({target_image})")),
    };

    let start_path = ctx.repo_path(&repo, "build/start");
    let started: StartBuild = ctx.client.post(&start_path, &req).await?;
    if started.success == Some(false) {
        return Err(Error::Api {
            status: 200,
            code: None,
            message: started
                .message
                .unwrap_or_else(|| "could not trigger workspace image build".into()),
            url: None,
        });
    }

    let sn = started
        .sn
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("-")
        .to_string();
    let log_url = started
        .build_log_url
        .clone()
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| ctx.repo_url(&repo, &format!("build/logs/{sn}")));

    let final_status = if args.wait && sn != "-" {
        super::lifecycle::wait_for_build_terminal(ctx, &repo, &sn, args.timeout).await?
    } else {
        "triggered".to_string()
    };

    let out_val = ImageBuildResult {
        sn: sn.clone(),
        repo: repo.slug(),
        branch,
        mode: args.mode.as_str().to_string(),
        dockerfile: args.dockerfile.clone(),
        image: target_image.clone(),
        shorthand: shorthand.clone(),
        build_log_url: Some(log_url.clone()),
        status: final_status.clone(),
    };

    crate::cmd::util::emit(
        &ctx.out,
        &out_val,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.line(format!(
                "Image build {sn} ({final_status}) -> {target_image}"
            ));
            ctx.out
                .line(format!("Reuse with: cnb ws up --image {shorthand}"));
            ctx.out.line(log_url);
        },
    )
}

// ---------------------------------------------------------------------------
// Layer 4: `cnb ws profile list|save|show|delete`
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct NamedProfile {
    pub name: String,
    #[serde(flatten)]
    pub profile: WorkspaceProfile,
}

pub async fn run_profile(args: &ProfileArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        ProfileCommand::List(a) => profile_list(a, ctx),
        ProfileCommand::Save(a) => profile_save(a, ctx),
        ProfileCommand::Show(a) => profile_show(a, ctx),
        ProfileCommand::Delete(a) => profile_delete(a, ctx),
    }
}

fn profile_list(args: &ProfileListArgs, ctx: &Context) -> Result<()> {
    let cfg = Config::load().unwrap_or_else(|_| ctx.cfg.clone());
    let rows: Vec<NamedProfile> = cfg
        .profiles
        .iter()
        .map(|(name, p)| NamedProfile {
            name: name.clone(),
            profile: p.clone(),
        })
        .collect();

    crate::cmd::util::emit(
        &ctx.out,
        &rows,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if rows.is_empty() {
                ctx.out.note(
                    "no workspace profiles saved; create one with `cnb ws profile save <name> --cpus 16`",
                );
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    "NAME",
                    "COMPUTE",
                    "IMAGE / DOCKERFILE",
                    "VOLUMES",
                    "KEEP-ALIVE",
                    "IDE",
                ]);
                for row in &rows {
                    let p = &row.profile;
                    t.add_row(vec![
                        text_cell(&row.name),
                        text_cell(describe_profile_compute(p)),
                        text_cell(describe_profile_image(p)),
                        text_cell(if p.volumes.is_empty() {
                            "-".to_string()
                        } else {
                            p.volumes.join(", ")
                        }),
                        text_cell(p.keep_alive.as_deref().unwrap_or("-")),
                        text_cell(p.ide.as_deref().unwrap_or("-")),
                    ]);
                }
            });
        },
    )
}

fn profile_save(args: &ProfileSaveArgs, ctx: &Context) -> Result<()> {
    let name = args.name.trim();
    if name.is_empty() || name.contains(char::is_whitespace) {
        return Err(Error::Usage {
            message: "profile name must be a non-empty identifier without spaces".into(),
        });
    }

    let arch = match args
        .arch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(a) => Some(normalize_arch(a)?),
        None => None,
    };
    let gpu = if args.gpu_l40 {
        Some("l40".to_string())
    } else if args.gpu {
        Some("gpu".to_string())
    } else {
        None
    };
    if gpu.is_some() && arch.as_deref() == Some("arm64") {
        return Err(Error::Usage {
            message: "GPU profiles cannot target `arm64`".into(),
        });
    }
    if let Some(cpus) = args.cpus {
        validate_cpus(cpus, arch.as_deref())?;
    }
    let keep_alive = match args
        .keep_alive
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(ka) => Some(validate_keep_alive(ka)?),
        None => None,
    };

    // Validate image shorthand syntax (`@org/pkg` or `@repo` allowed in profiles;
    // `@repo` stays deferred as `@repo[:tag]` so the profile works across repositories!).
    let image = match args
        .image
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(img) if img == "@repo" || img.starts_with("@repo:") => {
            // Validate tag syntax using a dummy repo, but preserve `@repo[:tag]` verbatim!
            let dummy = RepoRef::new("org", "repo");
            let _ = resolve_image_ref(img, ctx.host(), Some(&dummy))?;
            Some(img.to_string())
        }
        Some(img) => Some(resolve_image_ref(img, ctx.host(), None)?),
        None => None,
    };

    let dockerfile = args
        .dockerfile
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let mut volumes = Vec::with_capacity(args.cache_volumes.len());
    for v in &args.cache_volumes {
        volumes.push(normalize_volume_spec(v)?);
    }
    let volumes = merge_volumes(&[volumes]);
    let cache_by = clean_string_list(&args.cache_by);
    let env = crate::cmd::run::parse_env(&args.env)?;
    let ide = args
        .ide
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let profile = WorkspaceProfile {
        image,
        dockerfile,
        cache_by,
        volumes,
        arch,
        cpus: args.cpus,
        gpu,
        dind: args.dind,
        keep_alive,
        ide,
        env,
    };

    let mut cfg = Config::load().unwrap_or_else(|_| ctx.cfg.clone());
    cfg.profiles.insert(name.to_string(), profile.clone());
    cfg.save()?;

    let out_val = NamedProfile {
        name: name.to_string(),
        profile,
    };
    crate::cmd::util::emit(
        &ctx.out,
        &out_val,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.line(format!("Saved workspace profile \"{name}\""));
        },
    )
}

fn profile_show(args: &ProfileShowArgs, ctx: &Context) -> Result<()> {
    let name = args.name.trim();
    let cfg = Config::load().unwrap_or_else(|_| ctx.cfg.clone());
    let profile = cfg
        .profiles
        .get(name)
        .cloned()
        .ok_or_else(|| Error::Usage {
            message: format!(
                "workspace profile \"{name}\" not found; run `cnb ws profile list` to inspect saved profiles"
            ),
        })?;

    let out_val = NamedProfile {
        name: name.to_string(),
        profile: profile.clone(),
    };
    crate::cmd::util::emit(
        &ctx.out,
        &out_val,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.table(|t: &mut Table| {
                t.add_row(vec![text_cell("name"), text_cell(name)]);
                t.add_row(vec![
                    text_cell("compute"),
                    text_cell(describe_profile_compute(&profile)),
                ]);
                t.add_row(vec![
                    text_cell("image"),
                    text_cell(profile.image.as_deref().unwrap_or("-")),
                ]);
                t.add_row(vec![
                    text_cell("dockerfile"),
                    text_cell(profile.dockerfile.as_deref().unwrap_or("-")),
                ]);
                t.add_row(vec![
                    text_cell("cache_by"),
                    text_cell(if profile.cache_by.is_empty() {
                        "-".into()
                    } else {
                        profile.cache_by.join(", ")
                    }),
                ]);
                t.add_row(vec![
                    text_cell("volumes"),
                    text_cell(if profile.volumes.is_empty() {
                        "-".into()
                    } else {
                        profile.volumes.join(", ")
                    }),
                ]);
                t.add_row(vec![text_cell("dind"), text_cell(profile.dind.to_string())]);
                t.add_row(vec![
                    text_cell("keep_alive"),
                    text_cell(profile.keep_alive.as_deref().unwrap_or("-")),
                ]);
                t.add_row(vec![
                    text_cell("ide"),
                    text_cell(profile.ide.as_deref().unwrap_or("-")),
                ]);
            });
        },
    )
}

fn profile_delete(args: &ProfileDeleteArgs, ctx: &Context) -> Result<()> {
    let _ = args.yes;
    let name = args.name.trim();
    let mut cfg = Config::load().unwrap_or_else(|_| ctx.cfg.clone());
    let existed = cfg.profiles.remove(name).is_some();
    if !existed && !args.force {
        return Err(Error::Usage {
            message: format!("workspace profile \"{name}\" not found"),
        });
    }
    if existed {
        cfg.save()?;
    }

    let out_val = serde_json::json!({
        "name": name,
        "deleted": existed,
    });
    crate::cmd::util::emit(
        &ctx.out,
        &out_val,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out
                .line(format!("Deleted workspace profile \"{name}\""));
        },
    )
}

fn describe_profile_compute(p: &WorkspaceProfile) -> String {
    let mut parts = Vec::new();
    if let Some(cpus) = p.cpus {
        parts.push(format!("{cpus}c/{}G", cpus * 2));
    }
    if let Some(arch) = p.arch.as_deref() {
        parts.push(arch.to_string());
    }
    if let Some(gpu) = p.gpu.as_deref() {
        if gpu.eq_ignore_ascii_case("l40") {
            parts.push("gpu:L40".into());
        } else {
            parts.push("gpu".into());
        }
    }
    if p.dind {
        parts.push("dind".into());
    }
    if parts.is_empty() {
        "default".into()
    } else {
        parts.join(", ")
    }
}

fn describe_profile_image(p: &WorkspaceProfile) -> String {
    if let Some(df) = p.dockerfile.as_deref() {
        return format!("build:{df}");
    }
    if let Some(img) = p.image.as_deref() {
        return img.to_string();
    }
    "auto-inherit".into()
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_repo_and_org_image_shorthands() {
        let repo = RepoRef::new("MyOrg", "MyService");
        assert_eq!(
            resolve_image_ref("@repo", "cnb.cool", Some(&repo)).unwrap(),
            "docker.cnb.cool/myorg/myservice/dev-env:latest"
        );
        assert_eq!(
            resolve_image_ref("@repo:cuda12", "https://api.cnb.cool/", Some(&repo)).unwrap(),
            "docker.cnb.cool/myorg/myservice/dev-env:cuda12"
        );
        assert_eq!(
            resolve_image_ref("@TeamA/base-rust", "cnb.example.com:8443", None).unwrap(),
            "docker.cnb.example.com:8443/teama/base-rust:latest"
        );
        assert_eq!(
            resolve_image_ref("@TeamA/sub/pytorch:2.4", "cnb.cool", None).unwrap(),
            "docker.cnb.cool/teama/sub/pytorch:2.4"
        );
        assert_eq!(
            resolve_image_ref("ubuntu:24.04", "cnb.cool", None).unwrap(),
            "ubuntu:24.04"
        );

        // Error cases
        assert!(resolve_image_ref("@repo:v1", "cnb.cool", None).is_err());
        assert!(resolve_image_ref("@repo:", "cnb.cool", Some(&repo)).is_err());
        assert!(resolve_image_ref("@noslash", "cnb.cool", Some(&repo)).is_err());
    }

    #[test]
    fn generates_gpu_and_cpus_yaml_with_cow_volumes_and_keepalive() {
        let cfg = Config::default();
        let repo = RepoRef::new("acme", "engine");
        let overrides = CliLaunchOverrides {
            cpus: Some(32),
            gpu: true,
            dind: true,
            keep_alive: Some("2h".into()),
            volumes: vec!["/root/.cargo:cow".into()],
            env: vec!["RUST_LOG=info".into()],
            ..CliLaunchOverrides::default()
        };
        let spec = resolve_launch_spec(&cfg, &overrides, Some(&repo)).unwrap();
        let mut detected = DetectedRepoEnv {
            has_ide_dockerfile: true,
            ..DetectedRepoEnv::default()
        };
        detected.root_files.insert("Cargo.toml".into());
        detected.root_files.insert("Cargo.lock".into());

        let yaml =
            generate_workspace_cnb_yml(&spec, &detected, "cnb.cool", &repo, Some("main")).unwrap();
        let parsed: serde_yaml::Value = serde_yaml::from_str(&yaml).unwrap();
        let pipe = &parsed["$"][WS_API_TRIGGER_EVENT][0];

        assert_eq!(pipe["runner"]["cpus"].as_u64(), Some(32));
        assert_eq!(pipe["runner"]["tags"].as_str(), Some("cnb:arch:amd64:gpu"));
        assert_eq!(
            pipe["docker"]["build"]["dockerfile"].as_str(),
            Some(".ide/Dockerfile")
        );
        assert_eq!(
            pipe["docker"]["build"]["versionBy"][0].as_str(),
            Some("Cargo.lock")
        );
        // Explicit `/root/.cargo:cow` wins and suppresses duplicate `/root/.cargo:copy-on-write`.
        let vols = pipe["docker"]["volumes"].as_sequence().unwrap();
        assert_eq!(vols.len(), 1);
        assert_eq!(vols[0].as_str(), Some("/root/.cargo:cow"));
        assert_eq!(pipe["env"]["RUST_LOG"].as_str(), Some("info"));

        let svcs = pipe["services"].as_sequence().unwrap();
        assert_eq!(svcs.len(), 2);
        assert_eq!(svcs[0]["options"]["keepAliveTimeout"].as_str(), Some("2h"));
        assert_eq!(svcs[1].as_str(), Some("docker"));
    }

    #[test]
    fn inherits_existing_cnb_yml_vscode_pipeline_stages_and_image() {
        let cfg = Config::default();
        let repo = RepoRef::new("acme", "web");
        let overrides = CliLaunchOverrides {
            cpus: Some(16),
            arch: Some("arm64".into()),
            ..CliLaunchOverrides::default()
        };
        let spec = resolve_launch_spec(&cfg, &overrides, Some(&repo)).unwrap();
        let detected = DetectedRepoEnv {
            cnb_yml: Some(
                r#"
$:
  vscode:
    - docker:
        image: node:22
        volumes:
          - /root/.npm:copy-on-write
      services:
        - vscode
      stages:
        - name: install
          script: npm ci
"#
                .into(),
            ),
            ..DetectedRepoEnv::default()
        };

        let yaml = generate_workspace_cnb_yml(&spec, &detected, "cnb.cool", &repo, Some("feat/ui"))
            .unwrap();
        let parsed: serde_yaml::Value = serde_yaml::from_str(&yaml).unwrap();
        let pipe = &parsed["$"][WS_API_TRIGGER_EVENT][0];

        assert_eq!(pipe["runner"]["cpus"].as_u64(), Some(16));
        assert_eq!(pipe["runner"]["tags"].as_str(), Some("cnb:arch:arm64:v8"));
        assert_eq!(pipe["docker"]["image"].as_str(), Some("node:22"));
        assert_eq!(
            pipe["docker"]["volumes"][0].as_str(),
            Some("/root/.npm:copy-on-write")
        );
        assert_eq!(pipe["stages"][0]["name"].as_str(), Some("install"));
        assert_eq!(pipe["services"][0].as_str(), Some("vscode"));
    }

    #[test]
    fn profile_merging_respects_cli_precedence_and_validates_bounds() {
        let mut cfg = Config::default();
        cfg.profiles.insert(
            "rust-heavy".into(),
            WorkspaceProfile {
                image: Some("@repo:base".into()),
                cpus: Some(16),
                dind: true,
                keep_alive: Some("1h".into()),
                volumes: vec!["/root/.cargo:copy-on-write".into()],
                env: BTreeMap::from([("A".into(), "1".into()), ("B".into(), "2".into())]),
                ..WorkspaceProfile::default()
            },
        );
        let repo = RepoRef::new("Org", "Crate");
        let overrides = CliLaunchOverrides {
            profile: Some("rust-heavy".into()),
            cpus: Some(64),
            gpu_l40: true,
            env: vec!["B=override".into(), "C=3".into()],
            ..CliLaunchOverrides::default()
        };
        let spec = resolve_launch_spec(&cfg, &overrides, Some(&repo)).unwrap();
        assert_eq!(
            spec.image.as_deref(),
            Some("docker.cnb.cool/org/crate/dev-env:base")
        );
        assert_eq!(spec.cpus, Some(64));
        assert_eq!(spec.gpu.as_deref(), Some("l40"));
        assert!(spec.dind);
        assert_eq!(spec.keep_alive.as_deref(), Some("1h"));
        assert_eq!(spec.env["A"], "1");
        assert_eq!(spec.env["B"], "override");
        assert_eq!(spec.env["C"], "3");

        // Reject arm64 > 16 cores and arm64 + gpu
        let bad_arm = CliLaunchOverrides {
            arch: Some("arm64".into()),
            cpus: Some(32),
            ..CliLaunchOverrides::default()
        };
        assert!(resolve_launch_spec(&cfg, &bad_arm, Some(&repo)).is_err());

        let bad_gpu_arm = CliLaunchOverrides {
            arch: Some("arm64".into()),
            gpu: true,
            ..CliLaunchOverrides::default()
        };
        assert!(resolve_launch_spec(&cfg, &bad_gpu_arm, Some(&repo)).is_err());
    }

    #[test]
    fn generates_push_and_cache_image_prebuild_pipelines() {
        let mut detected = DetectedRepoEnv::default();
        detected.root_files.insert("package.json".into());
        detected.root_files.insert("pnpm-lock.yaml".into());

        let push_args = ImageBuildArgs {
            repo: None,
            branch: Some("main".into()),
            dockerfile: ".ide/Dockerfile".into(),
            tag: "v1".into(),
            mode: ImageBuildMode::Push,
            cache_by: vec![],
            build_args: vec!["NODE_ENV=development".into()],
            arch: None,
            cpus: Some(16),
            wait: false,
            timeout: 600,
            dry_run: true,
            out: crate::cli::OutputArgs::default(),
        };
        let push_yaml = generate_image_build_cnb_yml(
            &push_args,
            &detected,
            "docker.cnb.cool/org/web/dev-env:v1",
        )
        .unwrap();
        let parsed_push: serde_yaml::Value = serde_yaml::from_str(&push_yaml).unwrap();
        let p = &parsed_push["$"][IMAGE_BUILD_TRIGGER_EVENT][0];
        assert_eq!(p["services"][0].as_str(), Some("docker"));
        assert_eq!(p["runner"]["cpus"].as_u64(), Some(16));
        let script0 = p["stages"][0]["script"][0].as_str().unwrap();
        assert!(script0.contains("docker build"));
        assert!(script0.contains("docker.cnb.cool/org/web/dev-env:v1"));

        let cache_args = ImageBuildArgs {
            mode: ImageBuildMode::Cache,
            ..push_args
        };
        let cache_yaml = generate_image_build_cnb_yml(
            &cache_args,
            &detected,
            "docker.cnb.cool/org/web/dev-env:v1",
        )
        .unwrap();
        let parsed_cache: serde_yaml::Value = serde_yaml::from_str(&cache_yaml).unwrap();
        let stage = &parsed_cache["$"][IMAGE_BUILD_TRIGGER_EVENT][0]["stages"][0];
        assert_eq!(stage["type"].as_str(), Some("docker:cache"));
        assert_eq!(
            stage["options"]["dockerfile"].as_str(),
            Some(".ide/Dockerfile")
        );
        assert_eq!(
            stage["options"]["versionBy"][0].as_str(),
            Some("pnpm-lock.yaml")
        );
        assert_eq!(stage["options"]["sync"].as_bool(), Some(true));
    }
}
