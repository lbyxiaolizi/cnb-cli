//! Merge request checks, diff, changed files, and commits.

use super::args::{ChecksArgs, CommitsArgs, DiffArgs, FilesArgs};
use crate::api::model::{Commit, Compare, PullFile, PullRequest, Statuses};
use crate::cmd::util;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::{output, time};

pub(super) async fn checks(args: &ChecksArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}/commit-statuses"));
    let data: Statuses = ctx.client.get(&path, &[]).await?;

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let color = ctx.out.color();
    util::emit(&ctx.out, &data, &fields, template, || {
        if let Some(sha) = &data.sha {
            ctx.out.note(format!(
                "status for {sha} · overall: {}",
                data.state.as_deref().unwrap_or("unknown")
            ));
        }
        if data.statuses.is_empty() {
            ctx.out
                .note(format!("no status checks on merge request #{number}"));
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["CHECK", "STATE", "DESCRIPTION", "UPDATED"]);
            for s in &data.statuses {
                table.add_row(vec![
                    output::text_cell(util::dash(s.context.as_deref())),
                    output::state_cell(util::dash(s.state.as_deref()), color),
                    output::text_cell(util::dash(s.description.as_deref())),
                    output::text_cell(time::format_relative(s.updated_at.as_deref())),
                ]);
            }
        });
    })
}

pub(super) async fn diff(args: &DiffArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;

    let path = ctx.repo_path(&repo, &format!("pulls/{number}"));
    let pr: PullRequest = ctx.client.get(&path, &[]).await?;
    let base = pr.base_ref();
    let head = pr.head_ref();
    if base == "?" || head == "?" {
        return Err(Error::Usage {
            message: format!(
                "merge request #{number} has no comparable refs; try `cnb pr files {number}`"
            ),
        });
    }

    let compare_path = ctx.repo_path(&repo, &format!("git/compare/{base}...{head}"));
    let files: Vec<PullFile> = ctx.client.get::<Compare>(&compare_path, &[]).await?.files;

    if files.is_empty() {
        ctx.out
            .note(format!("merge request #{number} has no file changes"));
        return Ok(());
    }

    let mut text = String::new();
    for (index, file) in files.iter().enumerate() {
        if index > 0 {
            text.push('\n');
        }
        text.push_str(&format!("--- {}\n+++ {}\n", file.filename, file.filename));
        if let Some(patch) = file.patch.as_deref() {
            text.push_str(patch);
            if !patch.ends_with('\n') {
                text.push('\n');
            }
        }
    }
    if args.no_pager {
        println!("{text}");
    } else {
        util::page_text(&ctx.out, &text)?;
    }
    Ok(())
}

pub(super) async fn files(args: &FilesArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}/files"));
    let items: Vec<PullFile> = if args.out.should_paginate() {
        ctx.client.paginate(&path, &[], args.out.limit).await?
    } else {
        ctx.client.get(&path, &[]).await?
    };

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let color = ctx.out.color();
    util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out
                .note(format!("merge request #{number} has no file changes"));
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["FILE", "STATUS", "+", "-", "CHANGES"]);
            for f in &items {
                table.add_row(vec![
                    output::text_cell(f.filename.as_str()),
                    output::state_cell(util::dash(f.status.as_deref()), color),
                    util::count_cell(f.additions),
                    util::count_cell(f.deletions),
                    util::count_cell(f.changes),
                ]);
            }
        });
    })
}

pub(super) async fn commits(args: &CommitsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}/commits"));
    let items: Vec<Commit> = if args.out.should_paginate() {
        ctx.client.paginate(&path, &[], args.out.limit).await?
    } else {
        ctx.client.get(&path, &[]).await?
    };

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out
                .note(format!("merge request #{number} has no commits"));
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["SHA", "AUTHOR", "MESSAGE"]);
            for c in &items {
                table.add_row(vec![
                    output::text_cell(c.short_sha()),
                    output::text_cell(c.author_name()),
                    output::text_cell(c.message_head()),
                ]);
            }
        });
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit_statuses_decodes_nested_and_empty_shapes() {
        let raw = r#"{
            "sha": "abc123",
            "state": "success",
            "statuses": [
                {"context": "build", "state": "success", "description": "ok"},
                {"context": "lint", "state": "error"}
            ]
        }"#;
        let decoded: Statuses = serde_json::from_str(raw).unwrap();
        assert_eq!(decoded.sha.as_deref(), Some("abc123"));
        assert_eq!(decoded.state.as_deref(), Some("success"));
        assert_eq!(decoded.statuses.len(), 2);
        assert_eq!(decoded.statuses[1].description.as_deref(), None);

        let empty: Statuses = serde_json::from_str("{}").unwrap();
        assert_eq!(empty.sha, None);
        assert!(empty.statuses.is_empty());
    }
}
