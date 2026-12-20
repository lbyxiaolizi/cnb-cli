//! Issue comment listing and creation.

use serde::Serialize;

use super::args::{CommentArgs, CommentsArgs};
use super::{ISSUE_NUMBER_ENV, issue_url};
use crate::api::model::{Comment, User};
use crate::cmd::util;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::time;

/// Body of `POST /{repo}/-/issues/{number}/comments` (`api.PostIssueCommentForm`).
#[derive(Debug, Clone, Default, Serialize)]
pub struct PostIssueCommentForm {
    pub body: String,
}

pub(super) async fn comments(args: &CommentsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), ISSUE_NUMBER_ENV)?;
    let path = ctx.repo_path(&repo, &format!("issues/{number}/comments"));

    let query: Vec<(&str, String)> = vec![("sort", args.sort.clone().unwrap_or_default())];
    let items: Vec<Comment> = if args.out.should_paginate() {
        ctx.client.paginate(&path, &query, args.out.limit).await?
    } else {
        ctx.client.get(&path, &query).await?
    };

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out.note("no comments found");
            return;
        }
        for (index, comment) in items.iter().enumerate() {
            if index > 0 {
                ctx.out.blank();
            }
            let author = comment.author.as_ref().map_or("unknown", User::login);
            ctx.out.line(format!(
                "{author} · {}",
                time::format_relative(comment.created_at.as_deref())
            ));
            match comment.body.as_deref() {
                Some(body) if !body.trim().is_empty() => {
                    for line in body.lines() {
                        ctx.out.line(line);
                    }
                }
                _ => ctx.out.line("(no body)"),
            }
        }
    })
}

pub(super) async fn comment(args: &CommentArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), ISSUE_NUMBER_ENV)?;

    let body = match util::resolve_body(
        args.body.clone(),
        args.body_file.clone(),
        &ctx.cfg,
        "",
        true,
    )? {
        Some(b) => Some(b),
        None if !args.editor => util::stdin_text()?,
        None => None,
    };
    let body = match body {
        Some(b) if !b.trim().is_empty() => b,
        _ => {
            return Err(Error::Usage {
                message: "comment body required: pass --body, --body-file, or pipe text on stdin"
                    .into(),
            });
        }
    };

    let path = ctx.repo_path(&repo, &format!("issues/{number}/comments"));
    let form = PostIssueCommentForm { body };
    let created: Comment = ctx.client.post(&path, &form).await?;

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let url = issue_url(ctx, &repo, &number);
    let id = created.id_string();
    util::emit(&ctx.out, &created, &fields, template, || {
        ctx.out.line(format!("commented on issue #{number}"));
        if !id.is_empty() {
            ctx.out.line(format!("comment id: {id}"));
        }
        ctx.out.line(url.clone());
    })
}
