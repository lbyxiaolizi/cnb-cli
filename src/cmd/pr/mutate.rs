//! Merge request mutations: create, edit, state transitions, merge, labels, assignees, and reviewers.

use std::process::Command;

use serde::Serialize;
use serde_json::Value;

use super::args::{
    AssigneesArgs, CreateArgs, EditArgs, LabelsArgs, MergeArgs, PrTarget, ReadyArgs, ReviewersArgs,
};
use super::{clean, pr_url};
use crate::api::model::{Label, MergeResult, PullRequest, User};
use crate::cli::OutputArgs;
use crate::cmd::util;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output;
use crate::repo::{self, RepoRef};

#[derive(Debug, Clone, Serialize)]
struct CreateBody {
    title: String,
    base: String,
    head: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    head_repo: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
struct PatchBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    is_wip: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
struct MergeBody {
    merge_style: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    commit_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    commit_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    force: Option<bool>,
}

pub(super) async fn create(args: &CreateArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;

    if args.web {
        let url = create_url(ctx, &repo, args.head.as_deref(), args.base.as_deref());
        util::open_browser(&ctx.cfg, &url)?;
        ctx.print_url(&url);
        return Ok(());
    }

    let title = match clean(args.title.as_deref()) {
        Some(t) => t,
        None if util::stdin_text()?.is_some() => {
            return Err(Error::Usage {
                message: "a title is required; pass --title".into(),
            });
        }
        None => {
            return Err(Error::Usage {
                message: "a title is required; pass --title, or use --web".into(),
            });
        }
    };

    let head = match clean(args.head.as_deref()) {
        Some(h) => h,
        None => current_branch(ctx)?,
    };
    // The repository endpoint exposes no default branch, so require `--base` instead of guessing `main`
    let base = clean(args.base.as_deref()).ok_or_else(|| Error::Usage {
        message: "a target branch is required; pass --base".into(),
    })?;
    let body_text = util::resolve_body(
        args.body.clone(),
        args.body_file.clone(),
        &ctx.cfg,
        "",
        true,
    )?;

    let payload = CreateBody {
        title,
        base,
        head,
        body: body_text,
        head_repo: clean(args.head_repo.as_deref()),
    };

    let path = ctx.repo_path(&repo, "pulls");
    let created: PullRequest = ctx.client.post(&path, &payload).await?;
    let number = created.number.clone();
    let url = pr_url(ctx, &repo, &number);

    let mut changed = Vec::new();
    if !args.labels.add_label.is_empty() {
        add_labels(ctx, &repo, &number, &args.labels.add_label).await?;
        changed.push(format!(
            "added labels: {}",
            args.labels.add_label.join(", ")
        ));
    }
    if args.draft {
        set_draft(ctx, &repo, &number, true).await?;
        changed.push("marked as draft".to_string());
    }

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    util::emit(&ctx.out, &created, &fields, template, || {
        ctx.out.line(format!("created merge request #{number}"));
        for line in &changed {
            ctx.out.line(format!("  {line}"));
        }
        ctx.out.line(url.clone());
    })
}

pub(super) async fn edit(args: &EditArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}"));

    let body_text = util::resolve_body(
        args.body.clone(),
        args.body_file.clone(),
        &ctx.cfg,
        "",
        false,
    )?;

    let draft = if args.draft {
        Some(true)
    } else if args.ready {
        Some(false)
    } else {
        None
    };

    let payload = PatchBody {
        title: clean(args.title.as_deref()),
        body: body_text,
        state: None,
        is_wip: draft,
    };

    let mut changed = Vec::new();
    if payload.title.is_some() {
        changed.push("title".to_string());
    }
    if payload.body.is_some() {
        changed.push("body".to_string());
    }
    if let Some(d) = draft {
        changed.push(if d { "draft" } else { "ready for review" }.to_string());
    }
    if let Some(base) = clean(args.base.as_deref()) {
        // The documented patch form has no base field
        return Err(Error::Usage {
            message: format!(
                "changing the target branch to {base} is not supported by the API; \
                 change it on the web at {}",
                pr_url(ctx, &repo, &number)
            ),
        });
    }

    let updated: PullRequest = if changed.is_empty()
        && args.labels.add_label.is_empty()
        && args.labels.remove_label.is_empty()
    {
        ctx.client.get(&path, &[]).await?
    } else {
        ctx.client.patch(&path, &payload).await?
    };

    if !args.labels.add_label.is_empty() {
        add_labels(ctx, &repo, &number, &args.labels.add_label).await?;
        changed.push(format!(
            "added labels: {}",
            args.labels.add_label.join(", ")
        ));
    }
    if !args.labels.remove_label.is_empty() {
        for name in &args.labels.remove_label {
            remove_label(ctx, &repo, &number, name).await?;
        }
        changed.push(format!(
            "removed labels: {}",
            args.labels.remove_label.join(", ")
        ));
    }

    if changed.is_empty() {
        ctx.out.note("nothing to change; pass a field to edit");
    }

    let url = pr_url(ctx, &repo, &number);
    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    util::emit(&ctx.out, &updated, &fields, template, || {
        if !changed.is_empty() {
            ctx.out.line(format!(
                "updated merge request #{number}: {}",
                changed.join("; ")
            ));
        }
        ctx.out.line(url.clone());
    })
}

pub(super) async fn set_state(
    args: &OutputArgs,
    target: &PrTarget,
    ctx: &Context,
    state: &str,
) -> Result<()> {
    let repo = ctx.repo(target.repo.as_deref()).await?;
    let number = target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}"));
    let payload = PatchBody {
        state: Some(state.to_string()),
        ..PatchBody::default()
    };
    let updated: PullRequest = ctx.client.patch(&path, &payload).await?;
    let url = pr_url(ctx, &repo, &number);
    let verb = if state == "open" {
        "reopened"
    } else {
        "closed"
    };
    let fields = args.fields();
    let template = args.template.as_deref();
    let settled = updated.state.clone().unwrap_or_else(|| state.to_string());
    let value = serde_json::json!({
        "number": number,
        "state": settled,
        "url": url,
    });
    util::emit(&ctx.out, &value, &fields, template, || {
        ctx.out.line(format!("{verb} merge request #{number}"));
        ctx.out.line(url.clone());
    })
}

pub(super) async fn ready(args: &ReadyArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    set_draft(ctx, &repo, &number, false).await?;
    let url = pr_url(ctx, &repo, &number);
    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let value = serde_json::json!({ "number": number, "draft": false, "url": url });
    util::emit(&ctx.out, &value, &fields, template, || {
        ctx.out
            .line(format!("merge request #{number} is ready for review"));
        ctx.out.line(url.clone());
    })
}

pub(super) async fn merge(args: &MergeArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let style = merge_style(args);

    util::confirm_destructive(
        args.yes,
        &format!("Merge merge request #{number} with style '{style}'?"),
    )?;

    let payload = MergeBody {
        merge_style: style.to_string(),
        commit_title: clean(args.subject.as_deref()),
        commit_message: clean(args.body.as_deref()),
        force: args.force.then_some(true),
    };

    let path = ctx.repo_path(&repo, &format!("pulls/{number}/merge"));
    let result: MergeResult = ctx.client.put(&path, &payload).await?;

    let merged = merge_succeeded(&result);
    let url = pr_url(ctx, &repo, &number);
    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    util::emit(&ctx.out, &result, &fields, template, || {
        if merged {
            ctx.out
                .line(format!("merged merge request #{number} with '{style}'"));
        } else {
            ctx.out.line(format!(
                "merge request #{number} was not merged: {}",
                result
                    .message
                    .as_deref()
                    .unwrap_or("the platform rejected the merge")
            ));
        }
        if let Some(sha) = &result.sha {
            ctx.out.line(format!("merge commit: {sha}"));
        }
        ctx.out.line(url.clone());
    })?;

    if !merged {
        return Err(Error::Api {
            status: 0,
            code: None,
            message: result
                .message
                .unwrap_or_else(|| format!("merge request #{number} could not be merged")),
            url: Some(url),
        });
    }
    Ok(())
}

pub(super) async fn labels(args: &LabelsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}/labels"));

    let mut changed = Vec::new();
    if !args.add.is_empty() {
        add_labels(ctx, &repo, &number, &args.add).await?;
        changed.push(format!("added: {}", args.add.join(", ")));
    }
    if !args.remove.is_empty() {
        for name in &args.remove {
            remove_label(ctx, &repo, &number, name).await?;
        }
        changed.push(format!("removed: {}", args.remove.join(", ")));
    }

    let items: Vec<Label> = ctx.client.get(&path, &[]).await?;
    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    util::emit(&ctx.out, &items, &fields, template, || {
        for line in &changed {
            ctx.out.line(line);
        }
        if items.is_empty() {
            ctx.out
                .note(format!("merge request #{number} has no labels"));
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["NAME", "COLOR", "DESCRIPTION"]);
            for l in &items {
                table.add_row(vec![
                    output::text_cell(l.name.as_str()),
                    output::text_cell(util::dash(l.color.as_deref())),
                    output::text_cell(util::dash(l.description.as_deref())),
                ]);
            }
        });
    })
}

pub(super) async fn assignees(args: &AssigneesArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}/assignees"));

    let mut changed = Vec::new();
    if !args.add.is_empty() {
        ctx.client
            .post::<_, Value>(&path, &serde_json::json!({ "assignees": args.add }))
            .await?;
        changed.push(format!("assigned: {}", args.add.join(", ")));
    }
    if !args.remove.is_empty() {
        ctx.client
            .delete_with_body::<_, Value>(&path, &serde_json::json!({ "assignees": args.remove }))
            .await?;
        changed.push(format!("unassigned: {}", args.remove.join(", ")));
    }

    let items: Vec<User> = ctx.client.get(&path, &[]).await?;
    emit_users(
        ctx,
        &items,
        &args.out,
        &changed,
        &format!("merge request #{number} has no assignees"),
    )
}

pub(super) async fn reviewers(args: &ReviewersArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}/reviewers"));

    let mut changed = Vec::new();
    if !args.add.is_empty() {
        ctx.client
            .post::<_, Value>(&path, &serde_json::json!({ "reviewers": args.add }))
            .await?;
        changed.push(format!("requested review from: {}", args.add.join(", ")));
    }
    if !args.remove.is_empty() {
        ctx.client
            .delete_with_body::<_, Value>(&path, &serde_json::json!({ "reviewers": args.remove }))
            .await?;
        changed.push(format!("removed reviewers: {}", args.remove.join(", ")));
    }

    if changed.is_empty() {
        ctx.out
            .note("nothing to change; pass --add and/or --remove");
    }

    // CNB exposes no GET on the reviewers collection, so fall back to the PR
    let pr_path = ctx.repo_path(&repo, &format!("pulls/{number}"));
    let pr: PullRequest = ctx.client.get(&pr_path, &[]).await?;
    emit_users(
        ctx,
        &pr.reviewers,
        &args.out,
        &changed,
        &format!("merge request #{number} has no reviewers"),
    )
}

fn emit_users(
    ctx: &Context,
    items: &[User],
    out: &OutputArgs,
    changed: &[String],
    empty_note: &str,
) -> Result<()> {
    let fields = out.fields();
    let template = out.template.as_deref();
    util::emit(&ctx.out, &items, &fields, template, || {
        for line in changed {
            ctx.out.line(line);
        }
        if items.is_empty() {
            ctx.out.note(empty_note);
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["USERNAME", "NICKNAME"]);
            for u in items {
                table.add_row(vec![
                    output::text_cell(util::dash(u.username.as_deref())),
                    output::text_cell(util::dash(u.nickname.as_deref())),
                ]);
            }
        });
    })
}

async fn set_draft(ctx: &Context, repo: &RepoRef, number: &str, draft: bool) -> Result<()> {
    let path = ctx.repo_path(repo, &format!("pulls/{number}"));
    let payload = PatchBody {
        is_wip: Some(draft),
        ..PatchBody::default()
    };
    ctx.client.patch::<_, Value>(&path, &payload).await?;
    Ok(())
}

async fn add_labels(ctx: &Context, repo: &RepoRef, number: &str, names: &[String]) -> Result<()> {
    let path = ctx.repo_path(repo, &format!("pulls/{number}/labels"));
    ctx.client
        .post::<_, Value>(&path, &serde_json::json!({ "labels": names }))
        .await?;
    Ok(())
}

async fn remove_label(ctx: &Context, repo: &RepoRef, number: &str, name: &str) -> Result<()> {
    let path = ctx.repo_path(
        repo,
        &format!("pulls/{number}/labels/{}", util::encode_segment(name)),
    );
    ctx.client.delete::<Value>(&path).await?;
    Ok(())
}

fn create_url(ctx: &Context, repo: &RepoRef, head: Option<&str>, base: Option<&str>) -> String {
    let mut url = ctx.repo_url(repo, "-/pulls/new");
    let mut parts: Vec<(&str, &str)> = Vec::new();
    if let Some(h) = head.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(("head", h));
    }
    if let Some(b) = base.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(("base", b));
    }
    if !parts.is_empty() {
        let query = parts
            .iter()
            .map(|(k, v)| format!("{k}={}", util::encode_segment(v)))
            .collect::<Vec<_>>()
            .join("&");
        url.push('?');
        url.push_str(&query);
    }
    url
}

fn current_branch(ctx: &Context) -> Result<String> {
    if let Some(branch) = repo::current_branch(&ctx.cwd) {
        return Ok(branch);
    }
    let output = Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(&ctx.cwd)
        .output();
    match output {
        Ok(out) if out.status.success() => {
            let branch = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if branch.is_empty() || branch == "HEAD" {
                return Err(Error::Usage {
                    message: "could not determine the source branch: pass --head".into(),
                });
            }
            Ok(branch)
        }
        _ => Err(Error::Usage {
            message: "could not determine the source branch: pass --head".into(),
        }),
    }
}

fn merge_style(args: &MergeArgs) -> &'static str {
    if args.squash {
        "squash"
    } else if args.rebase {
        "rebase"
    } else {
        "merge"
    }
}

// Older responses omit `merged`; a non-empty `sha` is then the only evidence the merge happened
fn merge_succeeded(result: &MergeResult) -> bool {
    result
        .merged
        .unwrap_or_else(|| result.sha.as_deref().is_some_and(|s| !s.trim().is_empty()))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::api::client::Client;
    use crate::auth::Auth;
    use crate::config::Config;
    use crate::output::{Format, Output};

    fn merge_args() -> MergeArgs {
        MergeArgs {
            merge: false,
            squash: false,
            rebase: false,
            subject: None,
            body: None,
            force: false,
            yes: true,
            target: PrTarget {
                number: None,
                repo: None,
            },
            out: OutputArgs::default(),
        }
    }

    fn test_context() -> Context {
        Context {
            cfg: Config {
                host: "cnb.cool".into(),
                ..Config::default()
            },
            out: Output::new(Format::Table, false, None),
            client: Client::new("https://api.cnb.cool", None, false).unwrap(),
            auth: Auth::new(Config::default(), false),
            cwd: PathBuf::from("."),
            debug: false,
            repo_override: None,
        }
    }

    #[test]
    fn merge_style_maps_flags_and_defaults_to_merge() {
        assert_eq!(merge_style(&merge_args()), "merge");
        assert_eq!(
            merge_style(&MergeArgs {
                merge: true,
                ..merge_args()
            }),
            "merge"
        );
        assert_eq!(
            merge_style(&MergeArgs {
                squash: true,
                ..merge_args()
            }),
            "squash"
        );
        assert_eq!(
            merge_style(&MergeArgs {
                rebase: true,
                ..merge_args()
            }),
            "rebase"
        );
    }

    #[test]
    fn patch_body_sends_only_changed_fields() {
        let payload = PatchBody {
            title: Some("new title".into()),
            ..PatchBody::default()
        };
        assert_eq!(
            serde_json::to_value(&payload).unwrap(),
            serde_json::json!({ "title": "new title" })
        );

        let draft = PatchBody {
            is_wip: Some(true),
            ..PatchBody::default()
        };
        assert_eq!(
            serde_json::to_value(&draft).unwrap(),
            serde_json::json!({ "is_wip": true })
        );
    }

    #[test]
    fn create_and_merge_bodies_serialize_expected_fields() {
        let create = CreateBody {
            title: "t".into(),
            base: "main".into(),
            head: "feat".into(),
            body: None,
            head_repo: Some("fork/repo".into()),
        };
        assert_eq!(
            serde_json::to_value(&create).unwrap(),
            serde_json::json!({
                "title": "t",
                "base": "main",
                "head": "feat",
                "head_repo": "fork/repo"
            })
        );

        let merge = MergeBody {
            merge_style: "squash".into(),
            commit_title: None,
            commit_message: None,
            force: None,
        };
        assert_eq!(
            serde_json::to_value(&merge).unwrap(),
            serde_json::json!({ "merge_style": "squash" })
        );
    }

    #[test]
    fn urls_use_dash_pulls_layout_and_encode_branches() {
        let repo = RepoRef::new("acme", "widget");
        let ctx = test_context();
        assert_eq!(
            create_url(&ctx, &repo, Some("feat/x"), Some("main")),
            "https://cnb.cool/acme/widget/-/pulls/new?head=feat%2Fx&base=main"
        );
        assert_eq!(
            create_url(&ctx, &repo, None, None),
            "https://cnb.cool/acme/widget/-/pulls/new"
        );
        assert_eq!(
            pr_url(&ctx, &repo, "7"),
            "https://cnb.cool/acme/widget/-/pulls/7"
        );
    }

    #[test]
    fn merge_succeeded_trusts_flag_and_falls_back_to_sha() {
        assert!(merge_succeeded(&MergeResult {
            merged: Some(true),
            message: None,
            sha: None,
        }));
        assert!(!merge_succeeded(&MergeResult {
            merged: Some(false),
            message: Some("conflict".into()),
            sha: Some("abc".into()),
        }));
        assert!(merge_succeeded(&MergeResult {
            merged: None,
            message: None,
            sha: Some("deadbeef".into()),
        }));
        assert!(!merge_succeeded(&MergeResult {
            merged: None,
            message: None,
            sha: Some("   ".into()),
        }));
        assert!(!merge_succeeded(&MergeResult::default()));
    }
}
