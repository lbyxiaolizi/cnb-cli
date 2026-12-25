//! Merge request comments and reviews.

use colored::Colorize;

use super::args::{CommentArgs, CommentsArgs, ReviewArgs, ReviewsArgs};
use super::{first_line, login_of, pr_url};
use crate::api::model::{Comment, Review};
use crate::cmd::util;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::{output, time};

pub(super) async fn comments(args: &CommentsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}/comments"));
    let items: Vec<Comment> = if args.out.should_paginate() {
        ctx.client.paginate(&path, &[], args.out.limit).await?
    } else {
        ctx.client.get(&path, &[]).await?
    };

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out
                .note(format!("no comments on merge request #{number}"));
            return;
        }
        for (index, comment) in items.iter().enumerate() {
            if index > 0 {
                ctx.out.blank();
            }
            ctx.out.line(format!(
                "{} · {}",
                login_of(comment.author.as_ref()).bold(),
                time::format_relative(comment.created_at.as_deref())
            ));
            let body = comment.body.as_deref().unwrap_or("");
            for line in body.lines() {
                ctx.out.line(line);
            }
        }
    })
}

pub(super) async fn comment(args: &CommentArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let url = pr_url(ctx, &repo, &number);

    if args.web {
        util::open_browser(&ctx.cfg, &url)?;
        ctx.print_url(&url);
        return Ok(());
    }

    let body = match util::resolve_body(
        args.body.clone(),
        args.body_file.clone(),
        &ctx.cfg,
        "",
        true,
    )? {
        Some(b) => b,
        None => util::stdin_text()?.unwrap_or_default(),
    };
    if body.trim().is_empty() {
        return Err(Error::Usage {
            message: "a comment body is required; pass --body, --body-file, or pipe text".into(),
        });
    }

    let path = ctx.repo_path(&repo, &format!("pulls/{number}/comments"));
    let created: Comment = ctx
        .client
        .post(&path, &serde_json::json!({ "body": body }))
        .await?;
    let id = created.id_string();

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    util::emit(&ctx.out, &created, &fields, template, || {
        ctx.out
            .line(format!("commented on merge request #{number}"));
        if !id.is_empty() {
            ctx.out.line(format!("comment id: {id}"));
        }
        ctx.out.line(url.clone());
    })
}

pub(super) async fn review(args: &ReviewArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let event = review_event(args);

    let body = match util::resolve_body(
        args.body.clone(),
        args.body_file.clone(),
        &ctx.cfg,
        "",
        false,
    )? {
        Some(b) => b,
        None => util::stdin_text()?.unwrap_or_default(),
    };

    let payload = serde_json::json!({
        "event": event,
        "body": body,
    });

    let path = ctx.repo_path(&repo, &format!("pulls/{number}/reviews"));
    let created: Review = ctx.client.post(&path, &payload).await?;
    let url = pr_url(ctx, &repo, &number);

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    util::emit(&ctx.out, &created, &fields, template, || {
        ctx.out.line(format!(
            "submitted review '{event}' on merge request #{number}"
        ));
        ctx.out.line(url.clone());
    })
}

pub(super) async fn reviews(args: &ReviewsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}/reviews"));
    let items: Vec<Review> = if args.out.should_paginate() {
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
                .note(format!("no reviews on merge request #{number}"));
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["REVIEWER", "STATE", "COMMENT", "SUBMITTED"]);
            for r in &items {
                table.add_row(vec![
                    output::text_cell(login_of(r.author.as_ref())),
                    output::state_cell(util::dash(r.state.as_deref()), color),
                    output::text_cell(first_line(r.body.as_deref())),
                    output::text_cell(time::format_relative(r.created_at.as_deref())),
                ]);
            }
        });
    })
}

fn review_event(args: &ReviewArgs) -> &'static str {
    if args.approve {
        "approve"
    } else if args.request_changes {
        "request_changes"
    } else {
        "comment"
    }
}

#[cfg(test)]
mod tests {
    use super::super::args::PrTarget;
    use super::*;
    use crate::cli::OutputArgs;

    fn review_args() -> ReviewArgs {
        ReviewArgs {
            approve: false,
            request_changes: false,
            comment: false,
            body: None,
            body_file: None,
            target: PrTarget {
                number: None,
                repo: None,
            },
            out: OutputArgs::default(),
        }
    }

    #[test]
    fn review_event_maps_verdict_flags_and_defaults_to_comment() {
        assert_eq!(review_event(&review_args()), "comment");
        assert_eq!(
            review_event(&ReviewArgs {
                comment: true,
                ..review_args()
            }),
            "comment"
        );
        assert_eq!(
            review_event(&ReviewArgs {
                approve: true,
                ..review_args()
            }),
            "approve"
        );
        assert_eq!(
            review_event(&ReviewArgs {
                request_changes: true,
                ..review_args()
            }),
            "request_changes"
        );
    }
}
