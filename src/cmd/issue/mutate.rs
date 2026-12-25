//! Issue mutations: create, edit, close/reopen, labels, and assignees.

use comfy_table::{Cell, Color};
use serde::Serialize;
use serde_json::Value;

use super::args::{AssigneesArgs, CreateArgs, EditArgs, LabelsArgs, StateArgs};
use super::comments::PostIssueCommentForm;
use super::query::IssueDetail;
use super::{ISSUE_NUMBER_ENV, issue_url, validate_dates, validate_priority};
use crate::api::model::{Label, User};
use crate::cmd::util;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output;
use crate::repo::RepoRef;

/// Body of `POST /{repo}/-/issues` (`api.PostIssueForm`).
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct PostIssueForm {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub assignees: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invisible: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_mode: Option<bool>,
}

/// Body of `PATCH /{repo}/-/issues/{number}` (`api.PatchIssueForm`).
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct PatchIssueForm {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invisible: Option<bool>,
}

/// Body shared by the issue label write endpoints.
#[derive(Debug, Clone, Default, Serialize)]
pub struct LabelsForm {
    pub labels: Vec<String>,
}

/// Body shared by the issue assignee write endpoints.
#[derive(Debug, Clone, Default, Serialize)]
pub struct AssigneesForm {
    pub assignees: Vec<String>,
}

pub(super) async fn create(args: &CreateArgs, ctx: &Context) -> Result<()> {
    let title = match args.title.as_deref() {
        Some(t) if !t.trim().is_empty() => t.to_string(),
        _ => match util::stdin_text()? {
            Some(text) if !text.is_empty() => text.lines().next().unwrap_or("").to_string(),
            _ => {
                return Err(Error::Usage {
                    message: "issue title required: pass --title or pipe one on stdin".into(),
                });
            }
        },
    };

    let priority = validate_priority(args.priority.as_deref())?;
    validate_dates(&[
        ("--start-date", args.start_date.as_deref()),
        ("--end-date", args.end_date.as_deref()),
    ])?;

    let body = util::resolve_body(
        args.body.clone(),
        args.body_file.clone(),
        &ctx.cfg,
        "",
        true,
    )?;

    let repo = ctx.repo(args.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "issues");
    let form = PostIssueForm {
        title: Some(title),
        body,
        assignees: args.assignee.clone(),
        labels: args.label.clone(),
        priority,
        start_date: args.start_date.clone(),
        end_date: args.end_date.clone(),
        invisible: args.invisible.then_some(true),
        work_mode: args.work_mode.then_some(true),
    };

    let created: IssueDetail = ctx.client.post(&path, &form).await?;

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let url = issue_url(ctx, &repo, &created.number);
    util::emit(&ctx.out, &created, &fields, template, || {
        ctx.out.line(format!("created issue #{}", created.number));
        ctx.out.line(url.clone());
    })?;

    if args.web && !ctx.out.is_json() {
        util::open_browser(&ctx.cfg, &url)?;
    }
    Ok(())
}

pub(super) async fn edit(args: &EditArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), ISSUE_NUMBER_ENV)?;
    let path = ctx.repo_path(&repo, &format!("issues/{number}"));

    let body = util::resolve_body(
        args.body.clone(),
        args.body_file.clone(),
        &ctx.cfg,
        "",
        false,
    )?;
    let priority = validate_priority(args.priority.as_deref())?;
    validate_dates(&[
        ("--start-date", args.start_date.as_deref()),
        ("--end-date", args.end_date.as_deref()),
    ])?;

    let form = PatchIssueForm {
        title: args.title.clone(),
        body,
        state: None,
        state_reason: None,
        priority,
        start_date: args.start_date.clone(),
        end_date: args.end_date.clone(),
        invisible: args.invisible.then_some(true),
    };

    let has_patch = form.title.is_some()
        || form.body.is_some()
        || form.priority.is_some()
        || form.start_date.is_some()
        || form.end_date.is_some()
        || form.invisible.is_some();

    let mut changed: Vec<String> = Vec::new();
    if has_patch {
        let updated: IssueDetail = ctx.client.patch(&path, &form).await?;
        changed.push(format!("updated issue #{}", updated.number));
    }

    if !args.add_label.is_empty() {
        add_labels(ctx, &repo, &number, &args.add_label).await?;
        changed.push(format!("added labels: {}", args.add_label.join(", ")));
    }
    for label in &args.remove_label {
        let label_path = ctx.repo_path(
            &repo,
            &format!("issues/{number}/labels/{}", util::encode_segment(label)),
        );
        ctx.client.delete_empty(&label_path).await?;
        changed.push(format!("removed label: {label}"));
    }
    if !args.add_assignee.is_empty() {
        let form = AssigneesForm {
            assignees: args.add_assignee.clone(),
        };
        let assignee_path = ctx.repo_path(&repo, &format!("issues/{number}/assignees"));
        ctx.client.post::<_, Value>(&assignee_path, &form).await?;
        changed.push(format!("added assignees: {}", args.add_assignee.join(", ")));
    }
    if !args.remove_assignee.is_empty() {
        let form = AssigneesForm {
            assignees: args.remove_assignee.clone(),
        };
        let assignee_path = ctx.repo_path(&repo, &format!("issues/{number}/assignees"));
        ctx.client
            .delete_with_body::<_, Value>(&assignee_path, &form)
            .await?;
        changed.push(format!(
            "removed assignees: {}",
            args.remove_assignee.join(", ")
        ));
    }

    if changed.is_empty() {
        return Err(Error::Usage {
            message: "nothing to edit: pass at least one of --title, --body, --priority, \
                      --add-label, --remove-label, --add-assignee, --remove-assignee"
                .into(),
        });
    }

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let url = issue_url(ctx, &repo, &number);
    util::emit(
        &ctx.out,
        &serde_json::json!({ "number": number, "url": url, "changes": changed }),
        &fields,
        template,
        || {
            ctx.out.line(changed.join("; "));
            ctx.out.line(url.clone());
        },
    )
}

// CNB requires `state` and `state_reason` together; a bare `state` fails parameter validation
pub(super) async fn set_state(
    args: &StateArgs,
    ctx: &Context,
    open: bool,
    reason: &str,
) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), ISSUE_NUMBER_ENV)?;
    let path = ctx.repo_path(&repo, &format!("issues/{number}"));

    let state_reason = if open {
        "reopened".to_string()
    } else if reason.trim().is_empty() {
        "completed".to_string()
    } else {
        reason.trim().to_string()
    };
    if !open && !matches!(state_reason.as_str(), "completed" | "not_planned") {
        return Err(Error::Usage {
            message: format!("invalid --reason {state_reason}: expected completed or not_planned"),
        });
    }

    let state = if open { "open" } else { "closed" };
    let form = PatchIssueForm {
        state: Some(state.to_string()),
        state_reason: Some(state_reason.clone()),
        ..Default::default()
    };
    let updated: IssueDetail = ctx.client.patch(&path, &form).await?;

    if let Some(text) = args.comment.as_deref() {
        let comment_path = ctx.repo_path(&repo, &format!("issues/{number}/comments"));
        let form = PostIssueCommentForm {
            body: text.to_string(),
        };
        ctx.client.post::<_, Value>(&comment_path, &form).await?;
    }

    let verb = if open { "reopened" } else { "closed" };
    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let url = issue_url(ctx, &repo, &updated.number);
    util::emit(
        &ctx.out,
        &serde_json::json!({ "number": updated.number, "state": state, "state_reason": state_reason, "url": url }),
        &fields,
        template,
        || {
            ctx.out
                .line(format!("{verb} issue #{} ({state_reason})", updated.number));
            ctx.out.line(url.clone());
        },
    )
}

pub(super) async fn labels(args: &LabelsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), ISSUE_NUMBER_ENV)?;
    let path = ctx.repo_path(&repo, &format!("issues/{number}/labels"));

    let mut changed: Vec<String> = Vec::new();
    if !args.set.is_empty() {
        let form = LabelsForm {
            labels: args.set.clone(),
        };
        ctx.client.put::<_, Value>(&path, &form).await?;
        changed.push(format!("set labels: {}", args.set.join(", ")));
    }
    if !args.add.is_empty() {
        add_labels(ctx, &repo, &number, &args.add).await?;
        changed.push(format!("added labels: {}", args.add.join(", ")));
    }
    for label in &args.remove {
        let label_path = ctx.repo_path(
            &repo,
            &format!("issues/{number}/labels/{}", util::encode_segment(label)),
        );
        ctx.client.delete_empty(&label_path).await?;
        changed.push(format!("removed label: {label}"));
    }

    let items: Vec<Label> = ctx.client.get(&path, &[]).await?;
    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let color = ctx.out.color();
    util::emit(&ctx.out, &items, &fields, template, || {
        for line in &changed {
            ctx.out.line(line);
        }
        if !changed.is_empty() {
            ctx.out.blank();
        }
        if items.is_empty() {
            ctx.out.note("no labels on this issue");
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["NAME", "COLOR", "DESCRIPTION"]);
            for label in &items {
                table.add_row(vec![
                    output::text_cell(label.name.as_str()),
                    Cell::new(util::dash(label.color.as_deref()))
                        .bg(parse_label_color(label.color.as_deref(), color)),
                    output::text_cell(util::dash(label.description.as_deref())),
                ]);
            }
        });
    })
}

pub(super) async fn assignees(args: &AssigneesArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), ISSUE_NUMBER_ENV)?;
    let path = ctx.repo_path(&repo, &format!("issues/{number}/assignees"));

    let mut changed: Vec<String> = Vec::new();
    if !args.add.is_empty() {
        let form = AssigneesForm {
            assignees: args.add.clone(),
        };
        ctx.client.post::<_, Value>(&path, &form).await?;
        changed.push(format!("added assignees: {}", args.add.join(", ")));
    }
    if !args.remove.is_empty() {
        let form = AssigneesForm {
            assignees: args.remove.clone(),
        };
        ctx.client
            .delete_with_body::<_, Value>(&path, &form)
            .await?;
        changed.push(format!("removed assignees: {}", args.remove.join(", ")));
    }

    let items: Vec<User> = ctx.client.get(&path, &[]).await?;
    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    util::emit(&ctx.out, &items, &fields, template, || {
        for line in &changed {
            ctx.out.line(line);
        }
        if !changed.is_empty() {
            ctx.out.blank();
        }
        if items.is_empty() {
            ctx.out.note("no assignees on this issue");
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["USERNAME", "NICKNAME", "EMAIL"]);
            for user in &items {
                table.add_row(vec![
                    output::text_cell(util::dash(user.username.as_deref())),
                    output::text_cell(util::dash(user.nickname.as_deref())),
                    output::text_cell(util::dash(user.email.as_deref())),
                ]);
            }
        });
    })
}

async fn add_labels(ctx: &Context, repo: &RepoRef, number: &str, labels: &[String]) -> Result<()> {
    let path = ctx.repo_path(repo, &format!("issues/{number}/labels"));
    let form = LabelsForm {
        labels: labels.to_vec(),
    };
    ctx.client.post::<_, Value>(&path, &form).await?;
    Ok(())
}

fn parse_label_color(color: Option<&str>, enabled: bool) -> Color {
    if !enabled {
        return Color::Reset;
    }
    let hex = color.unwrap_or("").trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Color::Reset;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).unwrap_or(0);
    let g = u8::from_str_radix(&hex[2..4], 16).unwrap_or(0);
    let b = u8::from_str_radix(&hex[4..6], 16).unwrap_or(0);
    Color::Rgb { r, g, b }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_forms_skipping_unset_fields() {
        let form = PostIssueForm {
            title: Some("hello".into()),
            labels: vec!["bug".into()],
            invisible: Some(true),
            ..Default::default()
        };
        let value = serde_json::to_value(&form).unwrap();
        let obj = value.as_object().unwrap();
        assert_eq!(obj["title"], "hello");
        assert_eq!(obj["labels"], serde_json::json!(["bug"]));
        assert_eq!(obj["invisible"], true);
        assert!(!obj.contains_key("body"));
        assert!(!obj.contains_key("priority"));
        assert!(!obj.contains_key("assignees"));
        assert!(!obj.contains_key("work_mode"));

        let patch = PatchIssueForm {
            state: Some("closed".into()),
            state_reason: Some("completed".into()),
            ..Default::default()
        };
        let value = serde_json::to_value(&patch).unwrap();
        let obj = value.as_object().unwrap();
        assert_eq!(obj.len(), 2);
        assert_eq!(obj["state"], "closed");
        assert_eq!(obj["state_reason"], "completed");
    }

    #[test]
    fn label_swatch_ignores_bad_colors() {
        assert_eq!(parse_label_color(None, true), Color::Reset);
        assert_eq!(parse_label_color(Some("#ff8800"), false), Color::Reset);
        assert_eq!(
            parse_label_color(Some("#ff8800"), true),
            Color::Rgb {
                r: 255,
                g: 136,
                b: 0
            }
        );
        assert_eq!(
            parse_label_color(Some("00ff00"), true),
            Color::Rgb { r: 0, g: 255, b: 0 }
        );
        assert_eq!(parse_label_color(Some("nope"), true), Color::Reset);
        assert_eq!(parse_label_color(Some("#fff"), true), Color::Reset);
    }
}
