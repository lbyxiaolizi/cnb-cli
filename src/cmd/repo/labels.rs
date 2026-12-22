use comfy_table::Table;
use serde::Serialize;

use super::args::{LabelCommand, LabelCreateArgs, LabelDeleteArgs, LabelListArgs, LabelUpdateArgs};
use crate::api::model::Label;
use crate::cmd::{repo, util};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output;

#[derive(Debug, Serialize)]
struct PostLabelForm<'a> {
    name: &'a str,
    color: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
}

#[derive(Debug, Default, Serialize)]
struct PatchLabelForm<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    new_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    color: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
}

pub async fn run_command(cmd: &LabelCommand, ctx: &Context) -> Result<()> {
    match cmd {
        LabelCommand::List(a) => list(a, ctx).await,
        LabelCommand::Create(a) => create(a, ctx).await,
        LabelCommand::Update(a) => update(a, ctx).await,
        LabelCommand::Delete(a) => delete(a, ctx).await,
    }
}

async fn list(args: &LabelListArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "labels");
    let query = crate::query!("keyword" => args.keyword.as_deref());
    let labels = repo::list_page::<Label>(ctx, &path, &query, args.out.should_paginate()).await?;
    let labels = repo::limit_of(labels, args.out.limit);

    util::emit(
        &ctx.out,
        &labels,
        &args.out.fields(),
        args.out.template.as_deref(),
        || render_label_table(ctx, &labels),
    )
}

fn render_label_table(ctx: &Context, labels: &[Label]) {
    if labels.is_empty() {
        ctx.out.note("No labels found.");
        return;
    }
    ctx.out.table(|t: &mut Table| {
        t.set_header(vec![
            output::text_cell("NAME"),
            output::text_cell("COLOR"),
            output::text_cell("DESCRIPTION"),
        ]);
        for l in labels {
            t.add_row(vec![
                output::text_cell(l.name.as_str()),
                output::text_cell(util::dash(l.color.as_deref())),
                output::text_cell(l.description.as_deref().unwrap_or_default()),
            ]);
        }
    });
}

async fn create(args: &LabelCreateArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "labels");
    let body = PostLabelForm {
        name: &args.name,
        color: &args.color,
        description: args.description.as_deref(),
    };
    let created: Label = ctx.client.post(&path, &body).await?;
    ctx.out
        .note(format!("Created label {} in {}.", created.name, repo));

    Ok(())
}

async fn update(args: &LabelUpdateArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let body = PatchLabelForm {
        new_name: args.new_name.as_deref(),
        color: args.color.as_deref(),
        description: args.description.as_deref(),
    };
    if body.new_name.is_none() && body.color.is_none() && body.description.is_none() {
        return Err(Error::Usage {
            message: "nothing to update; pass --new-name, --color, or --description".into(),
        });
    }
    let path = ctx.repo_path(&repo, &format!("labels/{}", util::encode_path(&args.name)));
    let updated: Label = ctx.client.patch(&path, &body).await?;
    ctx.out
        .note(format!("Updated label {} in {}.", updated.name, repo));

    Ok(())
}

async fn delete(args: &LabelDeleteArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let prompt = format!("Delete label {} from {}?", args.name, repo);
    if !args.confirm.confirm(&prompt)? {
        ctx.out.note("Aborted.");
        return Ok(());
    }
    let path = ctx.repo_path(&repo, &format!("labels/{}", util::encode_path(&args.name)));
    ctx.client.delete_empty(&path).await?;
    ctx.out
        .note(format!("Deleted label {} from {}.", args.name, repo));

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_patch_uses_new_name_not_name() {
        let body = PatchLabelForm {
            new_name: Some("bug"),
            color: Some("ff0000"),
            description: None,
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"new_name": "bug", "color": "ff0000"})
        );
    }
}
