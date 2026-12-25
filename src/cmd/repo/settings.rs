use std::collections::HashMap;

use comfy_table::Table;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::args::{
    ArchiveArgs, MembersArgs, ProtectionCreateArgs, ProtectionDeleteArgs, ProtectionListArgs,
    SettingsArgs, TransferArgs,
};
use super::crud;
use crate::api::model::{Member, Repository};
use crate::cmd::{repo, util};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output;

/// A branch protection rule (`api.BranchProtection`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BranchProtection {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_pushes: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_force_pushes: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_deletions: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required_pull_request_reviews: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required_status_checks: Option<bool>,
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

// Always send booleans because omitted flags are interpreted as deny
#[derive(Debug, Serialize)]
struct BranchProtectionForm<'a> {
    rule: &'a str,
    allow_pushes: bool,
    allow_force_pushes: bool,
    allow_deletions: bool,
    required_pull_request_reviews: bool,
    required_status_checks: bool,
}

#[derive(Debug, Serialize)]
struct TransferSlugRequest<'a> {
    source: &'a str,
    target: &'a str,
}

pub async fn members(args: &MembersArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "members");
    let query = crate::query!(
        "role" => args.role.as_deref(),
        "search" => args.search.as_deref(),
    );
    let members = repo::list_page::<Member>(ctx, &path, &query, args.out.should_paginate()).await?;
    let members = repo::limit_of(members, args.out.limit);

    util::emit(
        &ctx.out,
        &members,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if members.is_empty() {
                ctx.out.note("No members found.");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    output::text_cell("USERNAME"),
                    output::text_cell("NICKNAME"),
                    output::text_cell("ROLE"),
                ]);
                for m in &members {
                    t.add_row(vec![
                        output::text_cell(m.login()),
                        output::text_cell(m.nickname.as_deref().unwrap_or_default()),
                        output::text_cell(
                            m.role
                                .clone()
                                .or_else(|| access_label(m.access_level.as_ref()))
                                .unwrap_or_else(|| "-".into()),
                        ),
                    ]);
                }
            });
        },
    )
}

fn access_label(level: Option<&Value>) -> Option<String> {
    match level? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => n.as_i64().map(|n| n.to_string()),
        _ => None,
    }
}

pub async fn protection_list(args: &ProtectionListArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "settings/branch-protections");
    let rules: Vec<BranchProtection> = ctx.client.get(&path, &[]).await?;

    util::emit(
        &ctx.out,
        &rules,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if rules.is_empty() {
                ctx.out.note("No branch protection rules found.");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    output::text_cell("ID"),
                    output::text_cell("RULE"),
                    output::text_cell("PUSH"),
                    output::text_cell("FORCE PUSH"),
                    output::text_cell("DELETE"),
                    output::text_cell("REVIEW"),
                    output::text_cell("STATUS CHECKS"),
                ]);
                for r in &rules {
                    t.add_row(vec![
                        output::text_cell(value_string(r.id.as_ref())),
                        output::text_cell(util::dash(r.rule.as_deref())),
                        output::text_cell(repo::yes_no(r.allow_pushes)),
                        output::text_cell(repo::yes_no(r.allow_force_pushes)),
                        output::text_cell(repo::yes_no(r.allow_deletions)),
                        output::text_cell(repo::yes_no(r.required_pull_request_reviews)),
                        output::text_cell(repo::yes_no(r.required_status_checks)),
                    ]);
                }
            });
        },
    )
}

pub async fn protection_create(args: &ProtectionCreateArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "settings/branch-protections");
    let body = BranchProtectionForm {
        rule: &args.rule,
        allow_pushes: args.allow_pushes,
        allow_force_pushes: args.allow_force_pushes,
        allow_deletions: args.allow_deletions,
        required_pull_request_reviews: args.required_pull_request_reviews,
        required_status_checks: args.required_status_checks,
    };
    ctx.client.post::<_, Value>(&path, &body).await?;
    ctx.out.note(format!(
        "Created branch protection '{}' in {}.",
        args.rule, repo
    ));

    Ok(())
}

pub async fn protection_delete(args: &ProtectionDeleteArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let prompt = format!("Delete branch protection rule {} from {}?", args.id, repo);
    if !args.confirm.confirm(&prompt)? {
        ctx.out.note("Aborted.");
        return Ok(());
    }
    let path = ctx.repo_path(
        &repo,
        &format!(
            "settings/branch-protections/{}",
            util::encode_path(&args.id)
        ),
    );
    ctx.client.delete_empty(&path).await?;
    ctx.out.note(format!(
        "Deleted branch protection rule {} from {}.",
        args.id, repo
    ));

    Ok(())
}

pub async fn archive(args: &ArchiveArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "settings/archive");
    ctx.client.post_empty::<Value>(&path).await?;
    ctx.out.note(format!("Archived {}.", repo.slug()));

    Ok(())
}

pub async fn unarchive(args: &ArchiveArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "settings/unarchive");
    ctx.client.post_empty::<Value>(&path).await?;
    ctx.out.note(format!("Unarchived {}.", repo.slug()));

    Ok(())
}

pub async fn transfer(args: &TransferArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let source = repo.slug();
    let destination = args.destination.trim();
    if destination.is_empty() {
        return Err(Error::Usage {
            message: "destination must be OWNER/REPO".into(),
        });
    }
    let prompt = format!("Transfer {source} to {destination}?");
    if !args.confirm.confirm(&prompt)? {
        ctx.out.note("Aborted.");
        return Ok(());
    }
    let path = ctx.repo_path(&repo, "transfer");
    let body = TransferSlugRequest {
        source: &source,
        target: destination,
    };
    ctx.client.post::<_, Value>(&path, &body).await?;
    ctx.out
        .note(format!("Transferred {source} to {destination}."));

    Ok(())
}

pub async fn settings(args: &SettingsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let detail: Repository = ctx.client.get(&format!("/{}", repo.slug()), &[]).await?;
    let protections: Vec<BranchProtection> = ctx
        .client
        .get(&ctx.repo_path(&repo, "settings/branch-protections"), &[])
        .await?;

    #[derive(Serialize)]
    struct Settings<'a> {
        repository: &'a Repository,
        branch_protections: &'a [BranchProtection],
    }
    let value = Settings {
        repository: &detail,
        branch_protections: &protections,
    };

    util::emit(
        &ctx.out,
        &value,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            crud::render_repo_detail(ctx, &detail);
            ctx.out
                .line(format!("Branch protections ({}):", protections.len()));
            if protections.is_empty() {
                ctx.out.note("  none");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    output::text_cell("RULE"),
                    output::text_cell("PUSH"),
                    output::text_cell("FORCE PUSH"),
                    output::text_cell("DELETE"),
                    output::text_cell("REVIEW"),
                ]);
                for r in &protections {
                    t.add_row(vec![
                        output::text_cell(util::dash(r.rule.as_deref())),
                        output::text_cell(repo::yes_no(r.allow_pushes)),
                        output::text_cell(repo::yes_no(r.allow_force_pushes)),
                        output::text_cell(repo::yes_no(r.allow_deletions)),
                        output::text_cell(repo::yes_no(r.required_pull_request_reviews)),
                    ]);
                }
            });
        },
    )
}

fn value_string(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(other) => other.to_string(),
        None => "-".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_render_regardless_of_json_type() {
        assert_eq!(value_string(Some(&Value::String("42".into()))), "42");
        assert_eq!(value_string(Some(&serde_json::json!(42))), "42");
        assert_eq!(value_string(None), "-");
    }

    #[test]
    fn branch_protection_keeps_unknown_fields() {
        let raw = r#"{"id":"7","rule":"main","allow_pushes":true,"something_new":1}"#;
        let rule: BranchProtection = serde_json::from_str(raw).unwrap();
        assert_eq!(rule.rule.as_deref(), Some("main"));
        assert_eq!(rule.allow_pushes, Some(true));
        assert_eq!(rule.extra["something_new"], serde_json::json!(1));
    }

    #[test]
    fn branch_protection_form_always_sends_booleans() {
        let body = BranchProtectionForm {
            rule: "main",
            allow_pushes: false,
            allow_force_pushes: false,
            allow_deletions: false,
            required_pull_request_reviews: true,
            required_status_checks: false,
        };
        let json = serde_json::to_value(&body).unwrap();
        assert_eq!(json["rule"], serde_json::json!("main"));
        assert_eq!(json["allow_pushes"], serde_json::json!(false));
        assert_eq!(
            json["required_pull_request_reviews"],
            serde_json::json!(true)
        );
    }

    #[test]
    fn transfer_request_echoes_both_sides() {
        let body = TransferSlugRequest {
            source: "acme/demo",
            target: "other/demo",
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"source": "acme/demo", "target": "other/demo"})
        );
    }

    #[test]
    fn access_level_renders_from_numbers_or_strings() {
        assert_eq!(
            access_label(Some(&serde_json::json!(30))),
            Some("30".into())
        );
        assert_eq!(
            access_label(Some(&serde_json::json!("owner"))),
            Some("owner".into())
        );
        assert_eq!(access_label(None), None);
        assert_eq!(access_label(Some(&serde_json::json!(null))), None);
    }
}
