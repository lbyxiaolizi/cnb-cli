use std::process::{Command, Stdio};

use comfy_table::Table;
use serde::Serialize;

use super::args::{CloneArgs, CreateArgs, DeleteArgs, EditArgs, ForkArgs, ListArgs, ViewArgs};
use crate::api::model::{Account, Repository};
use crate::cmd::{repo, util};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::{output, time};

#[derive(Debug, Serialize)]
struct CreateRepoRequest<'a> {
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
    visibility: &'a str,
}

#[derive(Debug, Default, Serialize)]
struct RepoPatch<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    site: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    license: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    topics: Option<&'a [String]>,
}

pub async fn view(args: &ViewArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    if args.web {
        let url = repo.web_url(ctx.host());
        util::open_browser(&ctx.cfg, &url)?;
        ctx.out.line(&url);
        return Ok(());
    }

    let path = format!("/{}", repo.slug());
    let data: Repository = ctx.client.get(&path, &[]).await?;
    util::emit(
        &ctx.out,
        &data,
        &args.out.fields(),
        args.out.template.as_deref(),
        || render_repo_detail(ctx, &data),
    )
}

pub fn render_repo_detail(ctx: &Context, repo: &Repository) {
    ctx.out.line(repo.full_name());
    if let Some(desc) = repo.description.as_deref().filter(|d| !d.is_empty()) {
        ctx.out.line(desc);
    }
    ctx.out.blank();

    let mut rows: Vec<(&'static str, String)> = Vec::new();
    if let Some(v) = repo.visibility.as_deref() {
        rows.push(("Visibility", v.to_string()));
    }
    if let Some(b) = repo.default_branch.as_deref() {
        rows.push(("Default branch", b.to_string()));
    }
    if repo.archived == Some(true) {
        rows.push(("Archived", "yes".into()));
    }
    if repo.fork == Some(true) {
        rows.push(("Fork", "yes".into()));
    }
    if let Some(l) = repo.language.as_deref().filter(|l| !l.is_empty()) {
        rows.push(("Language", l.to_string()));
    }
    if let Some(l) = repo.license.as_deref().filter(|l| !l.is_empty()) {
        rows.push(("License", l.to_string()));
    }
    if let Some(topics) = repo.topics.as_ref().filter(|t| !t.is_empty()) {
        rows.push(("Topics", topics.join(", ")));
    }
    if let Some(c) = repo.star_count {
        rows.push(("Stars", c.to_string()));
    }
    if let Some(c) = repo.fork_count {
        rows.push(("Forks", c.to_string()));
    }
    if let Some(t) = repo.pushed_at.as_deref() {
        rows.push(("Last push", time::format_relative(Some(t))));
    }
    if let Some(t) = repo.created_at.as_deref() {
        rows.push(("Created", time::format_relative(Some(t))));
    }

    ctx.out.table(|t: &mut Table| {
        t.set_header(vec![output::text_cell("FIELD"), output::text_cell("VALUE")]);
        for (k, v) in &rows {
            t.add_row(vec![output::text_cell(*k), output::text_cell(v.as_str())]);
        }
    });
    ctx.out.blank();
    ctx.out.line(repo.url());
}

pub async fn create(args: &CreateArgs, ctx: &Context) -> Result<()> {
    let (owner, name) = split_name(&args.name)?;
    let visibility = normalize_visibility(&args.visibility)?;
    let owner = match owner {
        Some(o) => o.to_string(),
        None => current_user(ctx).await?,
    };

    let body = CreateRepoRequest {
        name,
        description: args.description.as_deref(),
        visibility,
    };
    let path = format!("/{owner}/-/repos");
    let created: Repository = ctx.client.post(&path, &body).await?;

    util::emit(
        &ctx.out,
        &created,
        &args.out.fields(),
        args.out.template.as_deref(),
        || ctx.out.line(created.url()),
    )?;

    if args.clone {
        git_clone(&created.url(), Some(name), &[])?;
    }

    Ok(())
}

fn normalize_visibility(raw: &str) -> Result<&'static str> {
    match raw.trim().to_lowercase().as_str() {
        "public" => Ok("public"),
        // `internal` is gh's spelling; CNB names the same member `secret`
        "internal" | "secret" => Ok("secret"),
        "private" => Ok("private"),
        other => Err(Error::Usage {
            message: format!("unknown visibility '{other}' (use public, private, or internal)"),
        }),
    }
}

// Only the last `/` splits owner from name so nested group paths stay intact
fn split_name(input: &str) -> Result<(Option<&str>, &str)> {
    let trimmed = input.trim().trim_end_matches(".git");
    match trimmed.rsplit_once('/') {
        Some((owner, name)) if owner.is_empty() || name.is_empty() => Err(Error::Usage {
            message: format!("invalid repository name '{input}'"),
        }),
        Some((owner, name)) => Ok((Some(owner), name)),
        None if trimmed.is_empty() => Err(Error::Usage {
            message: "repository name is empty".into(),
        }),
        None => Ok((None, trimmed)),
    }
}

async fn current_user(ctx: &Context) -> Result<String> {
    let user: Account = ctx.client.get("/user", &[]).await?;
    let login = user.login().to_string();
    if login.is_empty() || login == "unknown" {
        return Err(Error::Usage {
            message: "could not determine the owning account; pass OWNER/NAME".into(),
        });
    }

    Ok(login)
}

pub async fn edit(args: &EditArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let body = RepoPatch {
        description: args.description.as_deref(),
        site: args.site.as_deref(),
        license: args.license.as_deref(),
        topics: args.topics.as_deref(),
    };
    if body.description.is_none()
        && body.site.is_none()
        && body.license.is_none()
        && body.topics.is_none()
    {
        return Err(Error::Usage {
            message:
                "nothing to edit; pass at least one of --description, --site, --license, --topics"
                    .into(),
        });
    }

    let path = format!("/{}", repo.slug());
    let updated: Repository = ctx.client.patch(&path, &body).await?;
    util::emit(
        &ctx.out,
        &updated,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.note(format!("Updated {}", updated.full_name()));
            ctx.out.line(updated.url());
        },
    )
}

// `x-cnb-identity-ticket` is omitted so the server decides when a ticket is required
pub async fn delete(args: &DeleteArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let slug = repo.slug();
    let prompt = format!("Delete repository {slug}? This cannot be undone.");
    if !args.confirm.confirm(&prompt)? {
        ctx.out.note("Aborted.");
        return Ok(());
    }
    let path = format!("/{slug}");
    ctx.client.delete_empty(&path).await?;
    ctx.out.note(format!("Deleted repository {slug}."));

    Ok(())
}

// `/{slug}/-/repos` serves both user and org owners, avoiding an extra lookup request
pub async fn list(args: &ListArgs, ctx: &Context) -> Result<()> {
    let path = match args.owner.as_deref() {
        Some(owner) => format!("/{}/-/repos", owner.trim()),
        None => "/user/repos".to_string(),
    };
    let query = crate::query!(
        "search" => args.search.as_deref(),
        "filter_type" => args.filter_type.as_deref(),
        "order_by" => args.order_by.as_deref(),
        "desc" => args.desc.then_some("true"),
    );
    let repos =
        repo::list_page::<Repository>(ctx, &path, &query, args.out.should_paginate()).await?;
    let repos = repo::limit_of(repos, args.out.limit);

    util::emit(
        &ctx.out,
        &repos,
        &args.out.fields(),
        args.out.template.as_deref(),
        || render_repo_table(ctx, &repos),
    )
}

fn render_repo_table(ctx: &Context, repos: &[Repository]) {
    if repos.is_empty() {
        ctx.out.note("No repositories found.");
        return;
    }
    ctx.out.table(|t: &mut Table| {
        t.set_header(vec![
            output::text_cell("NAME"),
            output::text_cell("VISIBILITY"),
            output::text_cell("LANGUAGE"),
            output::text_cell("STARS"),
            output::text_cell("PUSHED"),
        ]);
        for r in repos {
            t.add_row(vec![
                output::text_cell(r.full_name()),
                output::text_cell(util::dash(r.visibility.as_deref())),
                output::text_cell(util::dash(r.language.as_deref())),
                util::count_cell(r.star_count),
                output::text_cell(time::format_relative(r.pushed_at.as_deref())),
            ]);
        }
    });
}

pub async fn clone(args: &CloneArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let url = repo.web_url(ctx.host());

    git_clone(&url, args.dir.as_deref(), &args.git_args)
}

fn git_clone(url: &str, dir: Option<&str>, extra: &[String]) -> Result<()> {
    let mut cmd = Command::new("git");
    cmd.arg("clone").args(extra).arg(url);
    if let Some(dir) = dir {
        cmd.arg(dir);
    }
    cmd.stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let status = cmd.status().map_err(|source| Error::Io {
        message: "could not run git; is it installed?".into(),
        source,
    })?;
    if !status.success() {
        return Err(Error::Usage {
            message: format!("git clone failed with {status}"),
        });
    }

    Ok(())
}

pub async fn fork(args: &ForkArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;

    Err(Error::Usage {
        message: format!(
            "CNB has no fork API; fork {} in the web UI, or use `cnb repo create` to make a new repository",
            repo.slug()
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_name_accepts_both_forms() {
        assert_eq!(split_name("demo").unwrap(), (None, "demo"));
        assert_eq!(split_name("acme/demo").unwrap(), (Some("acme"), "demo"));
        assert_eq!(split_name("acme/demo.git").unwrap(), (Some("acme"), "demo"));
        assert_eq!(
            split_name("acme/team/demo").unwrap(),
            (Some("acme/team"), "demo")
        );
        assert!(split_name("").is_err());
        assert!(split_name("/demo").is_err());
        assert!(split_name("acme/").is_err());
    }

    #[test]
    fn visibility_aliases_map_to_the_documented_enum() {
        assert_eq!(normalize_visibility("Public").unwrap(), "public");
        assert_eq!(normalize_visibility("private").unwrap(), "private");
        assert_eq!(normalize_visibility("internal").unwrap(), "secret");
        assert_eq!(normalize_visibility("secret").unwrap(), "secret");
        assert!(normalize_visibility("nope").is_err());
    }

    #[test]
    fn repo_patch_omits_unset_fields() {
        let body = RepoPatch {
            description: Some("hi"),
            ..RepoPatch::default()
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"description": "hi"})
        );
    }

    #[test]
    fn create_repo_request_matches_the_documented_shape() {
        let body = CreateRepoRequest {
            name: "demo",
            description: Some("a demo"),
            visibility: "private",
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"name": "demo", "description": "a demo", "visibility": "private"})
        );
    }
}
