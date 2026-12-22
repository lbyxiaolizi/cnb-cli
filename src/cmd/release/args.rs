//! CLI argument definitions for `cnb release` subcommands.

use clap::{Args, Subcommand};

use crate::cli::OutputArgs;

#[derive(Debug, Args)]
pub struct ReleaseArgs {
    #[command(subcommand)]
    pub command: ReleaseCommand,
}

#[derive(Debug, Subcommand)]
pub enum ReleaseCommand {
    /// List releases in a repository
    List(ListArgs),

    /// View information about a release
    View(ViewArgs),

    /// Create a new release
    Create(CreateArgs),

    /// Edit a release
    Edit(EditArgs),

    /// Delete a release
    Delete(DeleteArgs),

    /// View the latest release
    Latest(LatestArgs),

    /// Download release assets
    Download(DownloadArgs),

    /// Upload a release asset
    Upload(UploadArgs),

    /// Delete a release asset
    #[command(name = "delete-asset")]
    DeleteAsset(DeleteAssetArgs),
}

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct ViewArgs {
    /// Release ID or tag name; defaults to the latest release
    #[arg(value_name = "RELEASE")]
    pub release: Option<String>,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Open the release in the browser
    #[arg(short = 'w', long)]
    pub web: bool,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    /// Tag name for the release; created from the target if missing
    #[arg(value_name = "TAG")]
    pub tag: String,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Release title; defaults to the tag name
    #[arg(long, value_name = "TITLE")]
    pub title: Option<String>,

    /// Release notes
    #[arg(short = 'b', long, value_name = "BODY")]
    pub body: Option<String>,

    /// Read release notes from a file ("-" for stdin)
    #[arg(short = 'F', long, value_name = "FILE")]
    pub body_file: Option<String>,

    /// Target commitish (branch or commit) the tag is created from
    #[arg(long, value_name = "COMMITISH")]
    pub target: Option<String>,

    /// Mark the release as a draft
    #[arg(long)]
    pub draft: bool,

    /// Mark the release as a prerelease
    #[arg(long)]
    pub prerelease: bool,

    /// Mark this release as latest: true, false, or legacy
    #[arg(long, value_name = "VALUE")]
    pub make_latest: Option<String>,

    /// Do not prompt for release notes interactively
    #[arg(long)]
    pub no_editor: bool,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct EditArgs {
    /// Release ID or tag name
    #[arg(value_name = "RELEASE")]
    pub release: String,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// New release title
    #[arg(long, value_name = "TITLE")]
    pub title: Option<String>,

    /// New release notes
    #[arg(short = 'b', long, value_name = "BODY")]
    pub body: Option<String>,

    /// Read release notes from a file ("-" for stdin)
    #[arg(short = 'F', long, value_name = "FILE")]
    pub body_file: Option<String>,

    /// Mark the release as a draft
    #[arg(long)]
    pub draft: bool,

    /// Mark the release as not a draft
    #[arg(long, conflicts_with = "draft")]
    pub no_draft: bool,

    /// Mark the release as a prerelease
    #[arg(long)]
    pub prerelease: bool,

    /// Mark the release as not a prerelease
    #[arg(long, conflicts_with = "prerelease")]
    pub no_prerelease: bool,

    /// Mark this release as latest: true, false, or legacy
    #[arg(long, value_name = "VALUE")]
    pub make_latest: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct DeleteArgs {
    /// Release ID or tag name
    #[arg(value_name = "RELEASE")]
    pub release: String,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Skip the confirmation prompt
    #[arg(long)]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct LatestArgs {
    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Open the release in the browser
    #[arg(short = 'w', long)]
    pub web: bool,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct DownloadArgs {
    /// Release tag to download from
    #[arg(value_name = "TAG")]
    pub tag: String,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Download only assets matching this pattern (`*` and `?` wildcards)
    #[arg(short = 'p', long, value_name = "PATTERN")]
    pub pattern: Option<String>,

    /// Directory to download assets into
    #[arg(short = 'D', long, value_name = "DIR")]
    pub dir: Option<String>,

    /// Skip the confirmation prompt
    #[arg(long)]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct UploadArgs {
    /// Release ID or tag the asset belongs to
    #[arg(value_name = "RELEASE")]
    pub release: String,

    /// File to upload
    #[arg(value_name = "FILE")]
    pub file: String,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Upload the file under a different name
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,

    /// Overwrite an existing asset with the same name
    #[arg(long)]
    pub overwrite: bool,

    /// Asset retention in days; 0 (default) means permanent, max 180
    #[arg(long, value_name = "DAYS")]
    pub ttl: Option<i64>,
}

#[derive(Debug, Args)]
pub struct DeleteAssetArgs {
    /// Release ID or tag the asset belongs to
    #[arg(value_name = "RELEASE")]
    pub release: String,

    /// Asset name or ID to delete
    #[arg(value_name = "ASSET")]
    pub asset: String,

    /// Select another repository using the OWNER/REPO format
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Skip the confirmation prompt
    #[arg(long)]
    pub yes: bool,
}
