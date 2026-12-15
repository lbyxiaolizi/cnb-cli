//! `cnb release` — manage repository releases and their assets.
//!
//! Mirrors `gh release` where CNB's API allows it: `list`, `view`, `create`,
//! `edit`, `delete`, `latest`, `download`, `upload`, `delete-asset`.
//!
//! Endpoints (from `https://api.cnb.cool/swagger.json`), all repo-scoped under
//! `/{slug}/-/releases/…`.

use clap::{Args, Subcommand};
use serde::Serialize;

use crate::api::model::{Release, ReleaseAsset};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::time::format_relative;

/// Default page size for `list`, matching `gh release list`.
const LIST_PAGE_SIZE: &str = "30";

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
    pub out: crate::cli::OutputArgs,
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
    pub out: crate::cli::OutputArgs,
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
    pub out: crate::cli::OutputArgs,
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
    pub out: crate::cli::OutputArgs,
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
    pub out: crate::cli::OutputArgs,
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

pub async fn run(args: &ReleaseArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        ReleaseCommand::List(a) => list(a, ctx).await,
        ReleaseCommand::View(a) => view(a, ctx).await,
        ReleaseCommand::Create(a) => create(a, ctx).await,
        ReleaseCommand::Edit(a) => edit(a, ctx).await,
        ReleaseCommand::Delete(a) => delete(a, ctx).await,
        ReleaseCommand::Latest(a) => latest(a, ctx).await,
        ReleaseCommand::Download(a) => download(a, ctx).await,
        ReleaseCommand::Upload(a) => upload(a, ctx).await,
        ReleaseCommand::DeleteAsset(a) => delete_asset(a, ctx).await,
    }
}

// ---------------------------------------------------------------------------
// request/response bodies
// ---------------------------------------------------------------------------

/// `openapi.PostReleaseForm`.
#[derive(Debug, Clone, Default, Serialize)]
struct PostReleaseForm {
    tag_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_commitish: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    draft: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prerelease: Option<bool>,
    /// `true`, `false`, or `legacy`.
    #[serde(skip_serializing_if = "Option::is_none")]
    make_latest: Option<String>,
}

/// `openapi.PatchReleaseForm`.
#[derive(Debug, Clone, Default, Serialize)]
struct PatchReleaseForm {
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    draft: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prerelease: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    make_latest: Option<String>,
}

/// `openapi.PostReleaseAssetUploadURLForm`.
#[derive(Debug, Clone, Serialize)]
struct UploadUrlForm {
    asset_name: String,
    size: i64,
    overwrite: bool,
    ttl: i64,
}

/// `openapi.ReleaseAssetUploadURL`.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
struct UploadUrlResponse {
    upload_url: Option<String>,
    verify_url: Option<String>,
    expires_in_sec: Option<i64>,
}

// ---------------------------------------------------------------------------
// commands
// ---------------------------------------------------------------------------

async fn list(args: &ListArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "releases");

    let releases: Vec<Release> = if args.out.should_paginate() {
        ctx.client.paginate(&path, &[], args.out.limit).await?
    } else {
        ctx.client
            .get(
                &path,
                &[
                    ("page", "1".to_string()),
                    ("page_size", LIST_PAGE_SIZE.to_string()),
                ],
            )
            .await?
    };

    crate::cmd::util::emit(
        &ctx.out,
        &releases,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.table(|table| {
                table
                    .load_preset(comfy_table::presets::UTF8_FULL)
                    .set_content_arrangement(comfy_table::ContentArrangement::Dynamic)
                    .set_header(vec!["TAG", "TITLE", "STATE", "ASSETS", "CREATED"]);
                for r in &releases {
                    table.add_row(vec![
                        crate::output::text_cell(r.tag_name.clone().unwrap_or_default()),
                        crate::output::text_cell(r.display_name()),
                        crate::output::state_cell(&state_label(r), ctx.out.color()),
                        crate::output::num_cell(r.assets.len()),
                        crate::output::text_cell(format_relative(r.created_at.as_deref())),
                    ]);
                }
            });
        },
    )?;

    ctx.print_url(&ctx.repo_url(&repo, "releases"));
    Ok(())
}

async fn view(args: &ViewArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let release = match args.release.as_deref() {
        Some(selector) => fetch_release(ctx, &repo, selector).await?,
        None => fetch_latest(ctx, &repo).await?,
    };

    if args.web {
        return crate::cmd::util::open_browser(&ctx.cfg, &release_web_url(ctx, &repo, &release));
    }

    crate::cmd::util::emit(
        &ctx.out,
        &release,
        &args.out.fields(),
        args.out.template.as_deref(),
        || print_release_detail(ctx, &release),
    )?;

    ctx.print_url(&release_web_url(ctx, &repo, &release));
    Ok(())
}

async fn latest(args: &LatestArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let release = fetch_latest(ctx, &repo).await?;

    if args.web {
        return crate::cmd::util::open_browser(&ctx.cfg, &release_web_url(ctx, &repo, &release));
    }

    crate::cmd::util::emit(
        &ctx.out,
        &release,
        &args.out.fields(),
        args.out.template.as_deref(),
        || print_release_detail(ctx, &release),
    )?;

    ctx.print_url(&release_web_url(ctx, &repo, &release));
    Ok(())
}

async fn create(args: &CreateArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "releases");

    let body = crate::cmd::util::resolve_body(
        args.body.clone(),
        args.body_file.clone(),
        &ctx.cfg,
        "",
        !args.no_editor,
    )?;

    let form = PostReleaseForm {
        tag_name: args.tag.clone(),
        name: args.title.clone(),
        body,
        target_commitish: args.target.clone(),
        draft: if args.draft { Some(true) } else { None },
        prerelease: if args.prerelease { Some(true) } else { None },
        make_latest: args.make_latest.clone(),
    };

    let release: Release = ctx.client.post(&path, &form).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &release,
        &args.out.fields(),
        args.out.template.as_deref(),
        || print_release_detail(ctx, &release),
    )?;

    ctx.print_url(&release_web_url(ctx, &repo, &release));
    Ok(())
}

async fn edit(args: &EditArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let current = fetch_release(ctx, &repo, &args.release).await?;
    let path = ctx.repo_path(&repo, &format!("releases/{}", current.id_string()));

    let body = crate::cmd::util::resolve_body(
        args.body.clone(),
        args.body_file.clone(),
        &ctx.cfg,
        current.body.as_deref().unwrap_or(""),
        false,
    )?;

    let form = PatchReleaseForm {
        name: args.title.clone(),
        body,
        draft: flag_pair(args.draft, args.no_draft),
        prerelease: flag_pair(args.prerelease, args.no_prerelease),
        make_latest: args.make_latest.clone(),
    };

    let release: Release = ctx.client.patch(&path, &form).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &release,
        &args.out.fields(),
        args.out.template.as_deref(),
        || print_release_detail(ctx, &release),
    )?;

    ctx.print_url(&release_web_url(ctx, &repo, &release));
    Ok(())
}

async fn delete(args: &DeleteArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let release = fetch_release(ctx, &repo, &args.release).await?;
    let label = release.display_name().to_string();

    if !args.yes {
        let prompt = format!("Delete release {label} in {repo}? Its assets go with it.");
        match crate::cmd::util::confirm(&prompt, false)? {
            Some(true) => {}
            _ => return Err(Error::Canceled),
        }
    }

    let path = ctx.repo_path(&repo, &format!("releases/{}", release.id_string()));
    ctx.client.delete_empty(&path).await?;
    ctx.out.note(format!("deleted release {label} in {repo}"));
    Ok(())
}

async fn download(args: &DownloadArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let release = fetch_by_tag(ctx, &repo, &args.tag).await?;

    let selected: Vec<&ReleaseAsset> = match &args.pattern {
        Some(pattern) => release
            .assets
            .iter()
            .filter(|a| a.name.as_deref().is_some_and(|n| matches_glob(pattern, n)))
            .collect(),
        None => release.assets.iter().collect(),
    };

    if selected.is_empty() {
        let what = match &args.pattern {
            Some(p) => format!(" matching \"{p}\""),
            None => String::new(),
        };
        return Err(Error::Usage {
            message: format!("release {} has no assets{what}", args.tag),
        });
    }

    if !args.yes && selected.len() > 1 {
        let prompt = format!("Download {} assets to disk?", selected.len());
        match crate::cmd::util::confirm(&prompt, false)? {
            Some(true) => {}
            _ => return Err(Error::Canceled),
        }
    }

    let dir = std::path::PathBuf::from(args.dir.clone().unwrap_or_else(|| ".".to_string()));
    if !dir.as_os_str().is_empty() {
        std::fs::create_dir_all(&dir).map_err(|e| Error::Io {
            message: format!("could not create {}", dir.display()),
            source: e,
        })?;
    }

    for asset in selected {
        let name = asset.name.clone().unwrap_or_default();
        let path = ctx.repo_path(
            &repo,
            &format!(
                "releases/download/{}/{}",
                urlencode(&args.tag),
                urlencode(&name)
            ),
        );
        let bytes = ctx.client.get_bytes(&path, &[]).await?;
        let target = dir.join(&name);
        std::fs::write(&target, &bytes).map_err(|e| Error::Io {
            message: format!("could not write {}", target.display()),
            source: e,
        })?;
        ctx.out.note(format!(
            "downloaded {} ({} bytes)",
            target.display(),
            bytes.len()
        ));
    }

    Ok(())
}

/// Upload a file to a release using CNB's three-step flow.
///
/// 1. `POST …/asset-upload-url` with the file name and size returns a
///    pre-signed `upload_url` plus a `verify_url`.
/// 2. `PUT` the raw bytes to `upload_url`.
/// 3. `POST …/asset-upload-confirmation/{upload_token}/{asset_path}?ttl=`
///    completes the upload.
///
/// ASSUMPTION: `verify_url` ends with `…/{upload_token}/{asset_path}`. The
/// swagger spec defines both path parameters only as "extracted from
/// `verify_url`" and does not publish their format, so we take the last two
/// path segments of whatever the server returns and ignore any query string.
/// If the shape ever differs the command fails with a usage error naming the
/// URL rather than silently reporting success.
///
/// A second assumption: step 2 is a bare `PUT` of the file body with no
/// `Content-Type`, which is what a pre-signed object-storage URL expects.
/// It therefore bypasses [`crate::api::client::Client`]: the URL is absolute
/// and must not receive the CNB bearer token.
async fn upload(args: &UploadArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let release = fetch_release(ctx, &repo, &args.release).await?;

    let file = std::path::PathBuf::from(&args.file);
    let bytes = std::fs::read(&file).map_err(|e| Error::Io {
        message: format!("could not read {}", file.display()),
        source: e,
    })?;
    let asset_name = match &args.name {
        Some(n) => n.clone(),
        None => file
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .ok_or_else(|| Error::Usage {
                message: format!("could not determine a name for {}", file.display()),
            })?,
    };
    let ttl = args.ttl.unwrap_or(0);
    if !(0..=180).contains(&ttl) {
        return Err(Error::Usage {
            message: format!("--ttl must be between 0 and 180 days, got {ttl}"),
        });
    }

    let form = UploadUrlForm {
        asset_name: asset_name.clone(),
        size: bytes.len() as i64,
        overwrite: args.overwrite,
        ttl,
    };

    let url_path = ctx.repo_path(
        &repo,
        &format!("releases/{}/asset-upload-url", release.id_string()),
    );
    let granted: UploadUrlResponse = ctx.client.post(&url_path, &form).await?;

    let upload_url = granted.upload_url.clone().ok_or_else(|| Error::Decode {
        what: url_path.clone(),
        message: "response has no upload_url".into(),
    })?;
    put_bytes(&upload_url, &bytes).await?;

    let verify_url = granted.verify_url.clone().ok_or_else(|| Error::Decode {
        what: url_path.clone(),
        message: "response has no verify_url".into(),
    })?;
    let (token, asset_path) = split_verify_url(&verify_url).ok_or_else(|| Error::Usage {
        message: format!(
            "could not read the upload token from verify_url \"{verify_url}\"; \
             expected …/asset-upload-confirmation/{{token}}/{{asset_path}}"
        ),
    })?;

    let confirm = ctx.repo_path(
        &repo,
        &format!(
            "releases/{}/asset-upload-confirmation/{token}/{asset_path}",
            release.id_string()
        ),
    );
    let _: serde_json::Value = ctx
        .client
        .post_empty(&format!("{confirm}?ttl={ttl}"))
        .await?;

    ctx.out.note(format!(
        "uploaded {asset_name} to release {} in {repo}",
        release.display_name()
    ));
    Ok(())
}

async fn delete_asset(args: &DeleteAssetArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let release = fetch_release(ctx, &repo, &args.release).await?;

    let asset = find_asset(&release, &args.asset).ok_or_else(|| Error::Usage {
        message: format!(
            "release {} has no asset \"{}\"",
            release.display_name(),
            args.asset
        ),
    })?;
    let name = asset.name.clone().unwrap_or_default();

    if !args.yes {
        let prompt = format!(
            "Delete asset {name} from release {}?",
            release.display_name()
        );
        match crate::cmd::util::confirm(&prompt, false)? {
            Some(true) => {}
            _ => return Err(Error::Canceled),
        }
    }

    let path = ctx.repo_path(
        &repo,
        &format!(
            "releases/{}/assets/{}",
            release.id_string(),
            asset_id_string(asset)
        ),
    );
    ctx.client.delete_empty(&path).await?;
    ctx.out.note(format!(
        "deleted asset {name} from release {} in {repo}",
        release.display_name()
    ));
    Ok(())
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

/// Resolve a release by ID or tag name.
///
/// The API splits lookup across `GET /releases/{id}` and
/// `GET /releases/tags/{tag}` with no endpoint accepting either. Release ids
/// are numeric and tags never are, so the shape of the selector picks the
/// endpoint.
async fn fetch_release(
    ctx: &Context,
    repo: &crate::repo::RepoRef,
    selector: &str,
) -> Result<Release> {
    if is_id(selector) {
        let path = ctx.repo_path(repo, &format!("releases/{selector}"));
        return ctx.client.get(&path, &[]).await;
    }
    fetch_by_tag(ctx, repo, selector).await
}

async fn fetch_by_tag(ctx: &Context, repo: &crate::repo::RepoRef, tag: &str) -> Result<Release> {
    let path = ctx.repo_path(repo, &format!("releases/tags/{tag}"));
    ctx.client.get(&path, &[]).await
}

async fn fetch_latest(ctx: &Context, repo: &crate::repo::RepoRef) -> Result<Release> {
    let path = ctx.repo_path(repo, "releases/latest");
    ctx.client.get(&path, &[]).await
}

fn is_id(selector: &str) -> bool {
    !selector.is_empty() && selector.bytes().all(|b| b.is_ascii_digit())
}

/// `draft` / `pre-release` / `latest` / `released`, mirroring `gh`.
fn state_label(release: &Release) -> String {
    if release.draft == Some(true) {
        return "draft".to_string();
    }
    if release.prerelease == Some(true) {
        return "pre-release".to_string();
    }
    if release.is_latest == Some(true) {
        return "latest".to_string();
    }
    "released".to_string()
}

/// Collapse a `--flag` / `--no-flag` pair into the value to send.
fn flag_pair(on: bool, off: bool) -> Option<bool> {
    if on {
        Some(true)
    } else if off {
        Some(false)
    } else {
        None
    }
}

/// Split a `verify_url` into its `(upload_token, asset_path)` segments.
///
/// Anchors on the `asset-upload-confirmation` marker rather than blindly
/// taking the last two segments: a URL that names a host but no asset path
/// must fail loudly instead of being silently mis-split into the hostname.
/// Any query string is discarded.
fn split_verify_url(verify_url: &str) -> Option<(String, String)> {
    const MARKER: &str = "asset-upload-confirmation";
    let path = verify_url.split('?').next().unwrap_or(verify_url);
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let at = segments.iter().rposition(|s| *s == MARKER)?;
    match &segments[at + 1..] {
        [token, asset_path, ..] if !token.is_empty() && !asset_path.is_empty() => {
            Some(((*token).to_string(), (*asset_path).to_string()))
        }
        _ => None,
    }
}

/// `PUT` raw bytes to a pre-signed URL.
///
/// Kept outside [`crate::api::client::Client`] on purpose: the URL is
/// absolute and must not carry the CNB bearer token.
async fn put_bytes(url: &str, bytes: &[u8]) -> Result<()> {
    let resp = reqwest::Client::new()
        .put(url)
        .body(bytes.to_vec())
        .send()
        .await
        .map_err(|e| Error::Network {
            message: "asset upload failed".into(),
            source: e.to_string(),
        })?;
    if resp.status().is_success() {
        return Ok(());
    }
    let status = resp.status().as_u16();
    let body = resp.text().await.unwrap_or_default();
    Err(crate::api::client::error_from_body(
        status,
        &body,
        Some(url.to_string()),
    ))
}

/// Percent-encode a path segment, leaving unreserved characters readable.
///
/// Applied to tag and file names so a tag such as `release/2026` or a file
/// name with spaces still resolves to the right asset.
fn urlencode(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for b in segment.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Match an asset name against a shell-style pattern: `*` runs, `?` one char.
///
/// Everything else is literal, so `app-1.0.tar.gz` matches only itself.
fn matches_glob(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    // `star` is the pattern position after the most recent `*`, `match_start`
    // the name position it first consumed. Backtracking only ever rewinds to
    // there, which is enough for `*` and `?` while staying linear-ish.
    let (mut pi, mut ni, mut star, mut match_start) = (0usize, 0usize, None::<usize>, 0usize);

    while ni < n.len() {
        match p.get(pi) {
            Some('*') => {
                star = Some(pi);
                match_start = ni;
                pi += 1;
            }
            Some(&c) if c == '?' || c == n[ni] => {
                pi += 1;
                ni += 1;
            }
            _ => match star {
                Some(s) => {
                    match_start += 1;
                    ni = match_start;
                    pi = s + 1;
                }
                None => return false,
            },
        }
    }

    // Trailing `*`s match the empty tail.
    p[pi..].iter().all(|c| *c == '*')
}

fn release_web_url(ctx: &Context, repo: &crate::repo::RepoRef, release: &Release) -> String {
    match release.tag_name.as_deref().filter(|t| !t.is_empty()) {
        Some(tag) => ctx.repo_url(repo, &format!("releases/tags/{tag}")),
        None => ctx.repo_url(repo, "releases"),
    }
}

fn find_asset<'a>(release: &'a Release, selector: &str) -> Option<&'a ReleaseAsset> {
    release
        .assets
        .iter()
        .find(|a| asset_id_string(a) == selector || a.name.as_deref() == Some(selector))
}

/// [`Release`] exposes `id_string`; assets do not, so mirror it here.
fn asset_id_string(asset: &ReleaseAsset) -> String {
    match &asset.id {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn print_release_detail(ctx: &Context, release: &Release) {
    let tag = release.tag_name.as_deref().unwrap_or("");

    ctx.out.blank();
    ctx.out.line(release.display_name());

    let mut head = format!("{} · {}", state_label(release), tag);
    if let Some(author) = release.author.as_ref() {
        head.push_str(&format!(" · {}", author.login()));
    }
    if let Some(published) = release.published_at.as_deref() {
        head.push_str(&format!(
            " · published {}",
            format_relative(Some(published))
        ));
    }
    ctx.out.line(head);

    if let Some(body) = release.body.as_deref().filter(|b| !b.trim().is_empty()) {
        ctx.out.blank();
        ctx.out.line(body.trim_end());
    }

    if !release.assets.is_empty() {
        ctx.out.table(|table| {
            table
                .load_preset(comfy_table::presets::UTF8_FULL)
                .set_content_arrangement(comfy_table::ContentArrangement::Dynamic)
                .set_header(vec!["ASSET", "SIZE", "DOWNLOADS"]);
            for asset in &release.assets {
                table.add_row(vec![
                    crate::output::text_cell(asset.name.clone().unwrap_or_default()),
                    crate::output::num_cell(format_size(asset.size)),
                    crate::output::num_cell(asset.download_count.unwrap_or(0)),
                ]);
            }
        });
    }

    ctx.out.blank();
}

/// `1.2 MB` / `640 KB` / `812 B` — the units `gh release view` uses.
fn format_size(size: Option<i64>) -> String {
    const KIB: i64 = 1024;
    match size {
        None => "-".to_string(),
        Some(n) if n >= KIB * KIB => format!("{:.1} MB", n as f64 / (KIB * KIB) as f64),
        Some(n) if n >= KIB => format!("{:.1} KB", n as f64 / KIB as f64),
        Some(n) => format!("{n} B"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(id: &str, tag: &str, name: Option<&str>) -> Release {
        Release {
            id: Some(serde_json::Value::String(id.to_string())),
            name: name.map(|n| n.to_string()),
            tag_name: Some(tag.to_string()),
            ..Default::default()
        }
    }

    fn asset(id: &str, name: &str) -> ReleaseAsset {
        ReleaseAsset {
            id: Some(serde_json::Value::String(id.to_string())),
            name: Some(name.to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn state_label_prefers_draft_then_prerelease_then_latest() {
        let mut r = release("1", "v1.0.0", None);
        assert_eq!(state_label(&r), "released");

        r.is_latest = Some(true);
        assert_eq!(state_label(&r), "latest");

        r.prerelease = Some(true);
        assert_eq!(state_label(&r), "pre-release");

        r.draft = Some(true);
        assert_eq!(state_label(&r), "draft");
    }

    #[test]
    fn release_selector_is_an_id_only_when_all_digits() {
        assert!(is_id("42"));
        assert!(is_id("0"));
        assert!(!is_id("v1.0.0"));
        assert!(!is_id(""));
        assert!(!is_id("12a"));
        assert!(!is_id("v2"));
    }

    #[test]
    fn flag_pair_collapses_negatable_flags() {
        assert_eq!(flag_pair(true, false), Some(true));
        assert_eq!(flag_pair(false, true), Some(false));
        assert_eq!(flag_pair(false, false), None);
    }

    #[test]
    fn verify_url_splits_into_token_and_asset_path() {
        let url = "https://api.cnb.cool/foo/bar/-/releases/7/\
                   asset-upload-confirmation/tok-123/dist%2Fapp.tar.gz";
        let (token, asset_path) = split_verify_url(url).unwrap();
        assert_eq!(token, "tok-123");
        assert_eq!(asset_path, "dist%2Fapp.tar.gz");
    }

    #[test]
    fn verify_url_ignores_query_and_rejects_urls_without_the_marker() {
        let url = "https://api.cnb.cool/foo/bar/-/releases/7/\
                   asset-upload-confirmation/tok-123/app.tar.gz?ttl=30";
        let (token, asset_path) = split_verify_url(url).unwrap();
        assert_eq!(token, "tok-123");
        assert_eq!(asset_path, "app.tar.gz");

        // Without the marker there is nothing to anchor on, so a bare host
        // path must not be mistaken for a token/asset pair.
        assert!(split_verify_url("https://api.cnb.cool/a/b?ttl=30").is_none());
        assert!(split_verify_url("https://api.cnb.cool/only-one").is_none());
        assert!(split_verify_url("").is_none());
        // The marker with nothing after it is not a usable confirmation URL.
        assert!(split_verify_url("https://api.cnb.cool/asset-upload-confirmation").is_none());
        assert!(split_verify_url("https://api.cnb.cool/asset-upload-confirmation/tok").is_none());
    }

    #[test]
    fn urlencode_leaves_unreserved_characters() {
        assert_eq!(urlencode("v1.0.0"), "v1.0.0");
        assert_eq!(urlencode("my asset.tar.gz"), "my%20asset.tar.gz");
        assert_eq!(urlencode("a/b"), "a%2Fb");
        assert_eq!(urlencode("100%"), "100%25");
    }

    #[test]
    fn glob_matches_wildcards_and_literals() {
        assert!(matches_glob("*.tar.gz", "app.tar.gz"));
        assert!(!matches_glob("*.tar.gz", "app.zip"));
        assert!(matches_glob("*", "anything"));
        assert!(matches_glob("app-1.?.zip", "app-1.0.zip"));
        assert!(!matches_glob("app-1.?.zip", "app-1.10.zip"));
        // `.` is literal, not a wildcard.
        assert!(!matches_glob("app.zip", "appXzip"));
        assert!(matches_glob("app.tar.gz", "app.tar.gz"));
        assert!(!matches_glob("app", "app.tar.gz"));
    }

    #[test]
    fn format_size_uses_binary_units() {
        assert_eq!(format_size(None), "-");
        assert_eq!(format_size(Some(512)), "512 B");
        assert_eq!(format_size(Some(2048)), "2.0 KB");
        assert_eq!(format_size(Some(5 * 1024 * 1024)), "5.0 MB");
    }

    #[test]
    fn find_asset_matches_id_or_name() {
        let mut r = release("1", "v1", None);
        r.assets = vec![
            asset("99", "app.tar.gz"),
            ReleaseAsset {
                id: Some(serde_json::Value::Number(100.into())),
                name: Some("notes.txt".into()),
                ..Default::default()
            },
        ];
        assert_eq!(asset_id_string(find_asset(&r, "app.tar.gz").unwrap()), "99");
        assert_eq!(asset_id_string(find_asset(&r, "100").unwrap()), "100");
        assert!(find_asset(&r, "missing").is_none());
    }

    #[test]
    fn create_form_omits_unset_optional_fields() {
        let form = PostReleaseForm {
            tag_name: "v1.0.0".into(),
            ..Default::default()
        };
        let value = serde_json::to_value(&form).unwrap();
        assert_eq!(value["tag_name"], "v1.0.0");
        assert!(value.get("name").is_none());
        assert!(value.get("draft").is_none());
    }

    #[test]
    fn upload_form_serializes_expected_fields() {
        let form = UploadUrlForm {
            asset_name: "app.tar.gz".into(),
            size: 42,
            overwrite: true,
            ttl: 0,
        };
        let value = serde_json::to_value(&form).unwrap();
        assert_eq!(value["asset_name"], "app.tar.gz");
        assert_eq!(value["size"], 42);
        assert_eq!(value["overwrite"], true);
        assert_eq!(value["ttl"], 0);
    }

    #[test]
    fn upload_url_response_tolerates_missing_fields() {
        let parsed: UploadUrlResponse = serde_json::from_str("{}").unwrap();
        assert!(parsed.upload_url.is_none());
        assert!(parsed.verify_url.is_none());
        assert!(parsed.expires_in_sec.is_none());
    }
}
