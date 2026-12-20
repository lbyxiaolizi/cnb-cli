//! Container image reuse subsystem: shorthand resolution, registry discovery,
//! repository auto-inheritance, and cloud image pre-builds.

mod dockerfile;
mod layers;
mod resolve;

use clap::{Args, Subcommand, ValueEnum};
pub use dockerfile::generate_workspace_cnb_yml;
pub use layers::{CliLaunchOverrides, clean_string_list, detect_repo_env, resolve_launch_spec};
pub use resolve::{
    merge_volumes, normalize_arch, normalize_volume_spec, resolve_image_ref, validate_cpus,
    validate_keep_alive,
};

use crate::cli::OutputArgs;
use crate::context::Context;
use crate::error::Result;

/// Default official CNB cloud-native development base image.
pub const DEFAULT_DEV_IMAGE: &str = "cnbcool/default-dev-env:latest";

/// Event name used for dynamic workspace launches via `POST /{repo}/-/build/start`.
pub const WS_API_TRIGGER_EVENT: &str = "api_trigger_cnb_ws";

/// Event name used for cloud image pre-builds via `POST /{repo}/-/build/start`.
pub const IMAGE_BUILD_TRIGGER_EVENT: &str = "api_trigger_cnb_image_build";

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
    pub out: OutputArgs,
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
    pub out: OutputArgs,
}

pub async fn run_image(args: &ImageArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        ImageCommand::List(a) => resolve::image_list(a, ctx).await,
        ImageCommand::Build(a) => dockerfile::image_build(a, ctx).await,
    }
}
