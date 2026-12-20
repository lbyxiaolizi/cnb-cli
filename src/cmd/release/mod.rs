//! `cnb release` — manage repository releases and their assets.
//!
//! Mirrors `gh release` where CNB's API allows it: `list`, `view`, `create`,
//! `edit`, `delete`, `latest`, `download`, `upload`, `delete-asset`.
//!
//! Endpoints (from `https://api.cnb.cool/swagger.json`) are repo-scoped under
//! `/{slug}/-/releases/...`.

mod args;
mod assets;
mod crud;

pub use self::args::{ReleaseArgs, ReleaseCommand};
use crate::api::model::Release;
use crate::context::Context;
use crate::error::Result;
use crate::repo::RepoRef;
use crate::{output, time};

/// Run `cnb release ...`.
pub async fn run(args: &ReleaseArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        ReleaseCommand::List(a) => crud::list(a, ctx).await,
        ReleaseCommand::View(a) => crud::view(a, ctx).await,
        ReleaseCommand::Create(a) => crud::create(a, ctx).await,
        ReleaseCommand::Edit(a) => crud::edit(a, ctx).await,
        ReleaseCommand::Delete(a) => crud::delete(a, ctx).await,
        ReleaseCommand::Latest(a) => crud::latest(a, ctx).await,
        ReleaseCommand::Download(a) => assets::download(a, ctx).await,
        ReleaseCommand::Upload(a) => assets::upload(a, ctx).await,
        ReleaseCommand::DeleteAsset(a) => assets::delete_asset(a, ctx).await,
    }
}

// Release IDs are numeric while tags are not, picking between `/releases/{id}` and `/releases/tags/{tag}`
pub(super) async fn fetch_release(
    ctx: &Context,
    repo: &RepoRef,
    selector: &str,
) -> Result<Release> {
    if is_id(selector) {
        let path = ctx.repo_path(repo, &format!("releases/{selector}"));
        return ctx.client.get(&path, &[]).await;
    }
    fetch_by_tag(ctx, repo, selector).await
}

pub(super) async fn fetch_by_tag(ctx: &Context, repo: &RepoRef, tag: &str) -> Result<Release> {
    let path = ctx.repo_path(repo, &format!("releases/tags/{tag}"));
    ctx.client.get(&path, &[]).await
}

pub(super) async fn fetch_latest(ctx: &Context, repo: &RepoRef) -> Result<Release> {
    let path = ctx.repo_path(repo, "releases/latest");
    ctx.client.get(&path, &[]).await
}

fn is_id(selector: &str) -> bool {
    !selector.is_empty() && selector.bytes().all(|b| b.is_ascii_digit())
}

pub(super) fn state_label(release: &Release) -> &'static str {
    if release.draft == Some(true) {
        return "draft";
    }
    if release.prerelease == Some(true) {
        return "pre-release";
    }
    if release.is_latest == Some(true) {
        return "latest";
    }
    "released"
}

pub(super) fn release_web_url(ctx: &Context, repo: &RepoRef, release: &Release) -> String {
    match release.tag_name.as_deref().filter(|t| !t.is_empty()) {
        Some(tag) => ctx.repo_url(repo, &format!("releases/tags/{tag}")),
        None => ctx.repo_url(repo, "releases"),
    }
}

pub(super) fn print_release_detail(ctx: &Context, release: &Release) {
    let tag = release.tag_name.as_deref().unwrap_or("");

    ctx.out.blank();
    ctx.out.line(release.display_name());

    let mut head = format!("{} · {tag}", state_label(release));
    if let Some(author) = release.author.as_ref() {
        head.push_str(&format!(" · {}", author.login()));
    }
    if let Some(published) = release.published_at.as_deref() {
        head.push_str(&format!(
            " · published {}",
            time::format_relative(Some(published))
        ));
    }
    ctx.out.line(head);

    if let Some(body) = release.body.as_deref().filter(|b| !b.trim().is_empty()) {
        ctx.out.blank();
        ctx.out.line(body.trim_end());
    }

    if !release.assets.is_empty() {
        ctx.out.table(|table| {
            table.set_header(vec!["ASSET", "SIZE", "DOWNLOADS"]);
            for asset in &release.assets {
                table.add_row(vec![
                    output::text_cell(asset.name.as_deref().unwrap_or_default()),
                    output::num_cell(format_size(asset.size)),
                    output::num_cell(asset.download_count.unwrap_or(0)),
                ]);
            }
        });
    }

    ctx.out.blank();
}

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
    use serde_json::Value;

    use super::*;

    #[test]
    fn state_label_prefers_draft_then_prerelease_then_latest() {
        let mut r = Release {
            id: Some(Value::String("1".into())),
            tag_name: Some("v1.0.0".into()),
            ..Default::default()
        };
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
    fn format_size_uses_binary_units() {
        assert_eq!(format_size(None), "-");
        assert_eq!(format_size(Some(512)), "512 B");
        assert_eq!(format_size(Some(2048)), "2.0 KB");
        assert_eq!(format_size(Some(5 * 1024 * 1024)), "5.0 MB");
    }
}
