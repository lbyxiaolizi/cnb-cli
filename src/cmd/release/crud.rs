//! Release CRUD commands (`list`, `view`, `latest`, `create`, `edit`, `delete`).

use serde::Serialize;

use super::args::{CreateArgs, DeleteArgs, EditArgs, LatestArgs, ListArgs, ViewArgs};
use super::{fetch_latest, fetch_release, print_release_detail, release_web_url, state_label};
use crate::api::model::Release;
use crate::cli::OutputArgs;
use crate::cmd::util;
use crate::context::Context;
use crate::error::Result;
use crate::repo::RepoRef;
use crate::{output, time};

const LIST_PAGE_SIZE: &str = "30";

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
    #[serde(skip_serializing_if = "Option::is_none")]
    make_latest: Option<String>,
}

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

pub(super) async fn list(args: &ListArgs, ctx: &Context) -> Result<()> {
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

    util::emit(
        &ctx.out,
        &releases,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.table(|table| {
                table.set_header(vec!["TAG", "TITLE", "STATE", "ASSETS", "CREATED"]);
                for r in &releases {
                    table.add_row(vec![
                        output::text_cell(r.tag_name.as_deref().unwrap_or_default()),
                        output::text_cell(r.display_name()),
                        output::state_cell(state_label(r), ctx.out.color()),
                        output::num_cell(r.assets.len()),
                        output::text_cell(time::format_relative(r.created_at.as_deref())),
                    ]);
                }
            });
        },
    )?;

    ctx.print_url(&ctx.repo_url(&repo, "-/releases"));
    Ok(())
}

pub(super) async fn view(args: &ViewArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let release = match args.release.as_deref() {
        Some(selector) => fetch_release(ctx, &repo, selector).await?,
        None => fetch_latest(ctx, &repo).await?,
    };
    show_release(ctx, &repo, &release, args.web, &args.out)
}

pub(super) async fn latest(args: &LatestArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let release = fetch_latest(ctx, &repo).await?;
    show_release(ctx, &repo, &release, args.web, &args.out)
}

fn show_release(
    ctx: &Context,
    repo: &RepoRef,
    release: &Release,
    web: bool,
    out: &OutputArgs,
) -> Result<()> {
    let url = release_web_url(ctx, repo, release);
    if web {
        return util::open_browser(&ctx.cfg, &url);
    }

    util::emit(
        &ctx.out,
        release,
        &out.fields(),
        out.template.as_deref(),
        || {
            print_release_detail(ctx, release);
        },
    )?;

    ctx.print_url(&url);
    Ok(())
}

pub(super) async fn create(args: &CreateArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "releases");

    let body = util::resolve_body(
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
        draft: args.draft.then_some(true),
        prerelease: args.prerelease.then_some(true),
        make_latest: args.make_latest.clone(),
    };

    let release: Release = ctx.client.post(&path, &form).await?;

    util::emit(
        &ctx.out,
        &release,
        &args.out.fields(),
        args.out.template.as_deref(),
        || print_release_detail(ctx, &release),
    )?;

    ctx.print_url(&release_web_url(ctx, &repo, &release));
    Ok(())
}

pub(super) async fn edit(args: &EditArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let current = fetch_release(ctx, &repo, &args.release).await?;
    let path = ctx.repo_path(&repo, &format!("releases/{}", current.id_string()));

    let body = util::resolve_body(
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

    util::emit(
        &ctx.out,
        &release,
        &args.out.fields(),
        args.out.template.as_deref(),
        || print_release_detail(ctx, &release),
    )?;

    ctx.print_url(&release_web_url(ctx, &repo, &release));
    Ok(())
}

pub(super) async fn delete(args: &DeleteArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let release = fetch_release(ctx, &repo, &args.release).await?;
    let label = release.display_name().to_string();

    util::confirm_destructive(
        args.yes,
        &format!("Delete release {label} in {repo}? Its assets go with it."),
    )?;

    let path = ctx.repo_path(&repo, &format!("releases/{}", release.id_string()));
    ctx.client.delete_empty(&path).await?;
    ctx.out.note(format!("deleted release {label} in {repo}"));
    Ok(())
}

fn flag_pair(on: bool, off: bool) -> Option<bool> {
    if on {
        Some(true)
    } else if off {
        Some(false)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_pair_collapses_negatable_flags() {
        assert_eq!(flag_pair(true, false), Some(true));
        assert_eq!(flag_pair(false, true), Some(false));
        assert_eq!(flag_pair(false, false), None);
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
}
