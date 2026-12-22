//! Read-only issue queries (`list`, `view`, and `status`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::args::{ListArgs, StatusArgs, ViewArgs};
use super::{
    ISSUE_NUMBER_ENV, issue_url, label_names, login_names, parse_priority, state_label,
    validate_dates, validate_priority,
};
use crate::api::model::{Issue, Label, User};
use crate::cmd::util;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::{output, time};

/// Full issue payload: the list entry plus `body` and friends.
///
/// Every field is `#[serde(default)]` so a partial response degrades to empty
/// values rather than failing the whole command.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct IssueDetail {
    pub number: String,
    pub title: String,
    pub body: Option<String>,
    pub state: Option<String>,
    pub state_reason: Option<String>,
    pub author: Option<User>,
    pub labels: Vec<Label>,
    pub assignees: Vec<User>,
    pub priority: Option<String>,
    pub comment_count: Option<i64>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub closed_at: Option<String>,
    pub last_acted_at: Option<String>,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
}

/// One entry of an issue's activity timeline (`api.IssueActivity`).
///
/// `payload` is a free-form object that changes shape per `type`, so it stays
/// a raw JSON value instead of a bespoke enum.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct IssueActivity {
    pub id: Option<Value>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub actor: Option<User>,
    pub actor_access_role: Option<String>,
    pub created_at: Option<String>,
    pub submitted_at: Option<String>,
    pub payload: Option<Value>,
}

impl IssueActivity {
    /// Convert an event kind such as `state_changed` into `state changed`.
    pub fn verb(&self) -> String {
        self.kind
            .as_deref()
            .unwrap_or("updated")
            .replace(['_', '-'], " ")
    }

    /// Best short summary of the activity for the timeline table.
    pub fn summary(&self) -> String {
        let payload = self.payload.as_ref();
        let first = payload
            .and_then(Value::as_object)
            .and_then(|m| {
                ["title", "body", "name", "state", "value", "reason"]
                    .iter()
                    .find_map(|k| m.get(*k))
            })
            .or_else(|| payload.and_then(|p| p.get("body")));
        match first.and_then(Value::as_str) {
            Some(text) if !text.trim().is_empty() => {
                let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
                util::truncate(&flat, 60)
            }
            _ => "-".to_string(),
        }
    }
}

pub(super) async fn list(args: &ListArgs, ctx: &Context) -> Result<()> {
    if let Some(op) = args.labels_operator.as_deref()
        && !matches!(op, "contains_any" | "contains_all")
    {
        return Err(Error::Usage {
            message: format!(
                "invalid --labels-operator {op}: expected contains_any or contains_all"
            ),
        });
    }
    if let Some(state) = args.state.as_deref()
        && !matches!(state, "open" | "closed" | "all")
    {
        return Err(Error::Usage {
            message: format!("invalid --state {state}: expected open, closed, or all"),
        });
    }
    let priority = validate_priority(args.priority.as_deref())?;
    if let Some(order) = args.order.as_deref()
        && !is_order_by(order)
    {
        return Err(Error::Usage {
            message: format!(
                "invalid --order {order}: expected created_at, -created_at, -updated_at, or -last_acted_at"
            ),
        });
    }
    validate_dates(&[
        ("--updated-begin", args.updated_begin.as_deref()),
        ("--updated-end", args.updated_end.as_deref()),
        ("--closed-begin", args.closed_begin.as_deref()),
        ("--closed-end", args.closed_end.as_deref()),
    ])?;

    let repo = ctx.repo(args.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "issues");
    let query = build_list_query(args, priority.as_deref());

    let issues: Vec<Issue> = if args.out.should_paginate() {
        ctx.client.paginate(&path, &query, args.out.limit).await?
    } else {
        ctx.client.get(&path, &query).await?
    };
    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let color = ctx.out.color();
    util::emit(&ctx.out, &issues, &fields, template, || {
        ctx.out.table(|table| {
            table.set_header(vec![
                "#",
                "TITLE",
                "STATE",
                "PRIORITY",
                "LABELS",
                "ASSIGNEES",
                "COMMENTS",
                "UPDATED",
            ]);
            for issue in &issues {
                table.add_row(vec![
                    output::num_cell(&issue.number),
                    output::text_cell(issue.title.as_str()),
                    output::state_cell(util::dash(issue.state.as_deref()), color),
                    output::text_cell(util::dash(issue.priority.as_deref())),
                    output::text_cell(label_names(&issue.labels)),
                    output::text_cell(login_names(&issue.assignees)),
                    util::count_cell(issue.comment_count),
                    output::text_cell(time::format_relative(issue.updated_at.as_deref())),
                ]);
            }
        });
    })
}

pub(super) async fn view(args: &ViewArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), ISSUE_NUMBER_ENV)?;

    if args.web {
        let url = issue_url(ctx, &repo, &number);
        if ctx.out.is_json() {
            ctx.out.json(&serde_json::json!({ "url": url }), &[])?;
        } else {
            util::open_browser(&ctx.cfg, &url)?;
            ctx.print_url(&url);
        }
        return Ok(());
    }

    let path = ctx.repo_path(&repo, &format!("issues/{number}"));
    let detail: IssueDetail = ctx.client.get(&path, &[]).await?;

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let color = ctx.out.color();
    let url = issue_url(ctx, &repo, &number);
    util::emit(&ctx.out, &detail, &fields, template, || {
        let out = &ctx.out;
        out.line(format!(
            "{} #{}",
            detail.title.as_str(),
            detail.number.as_str()
        ));
        out.line(state_label(detail.state.as_deref(), color));
        out.blank();

        let opened = detail.author.as_ref().map_or("unknown", User::login);
        out.line(format!(
            "opened by {opened} · {}",
            time::format_relative(detail.created_at.as_deref())
        ));
        out.line(format!("issue url: {url}"));

        let assignees = login_names(&detail.assignees);
        if assignees != "-" {
            out.line(format!("assignees: {assignees}"));
        }
        let labels = label_names(&detail.labels);
        if labels != "-" {
            out.line(format!("labels: {labels}"));
        }
        if let Some(priority) = detail
            .priority
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            out.line(format!("priority: {priority}"));
        }
        if let Some(count) = detail.comment_count {
            out.line(format!("comments: {count}"));
        }
        if let Some(closed) = detail.closed_at.as_deref().filter(|c| !c.is_empty()) {
            let reason = detail
                .state_reason
                .as_deref()
                .filter(|r| !r.is_empty())
                .map(|r| format!(" ({r})"))
                .unwrap_or_default();
            out.line(format!(
                "closed · {}{reason}",
                time::format_relative(Some(closed))
            ));
        }

        out.blank();
        match detail.body.as_deref().map(str::trim) {
            Some(body) if !body.is_empty() => {
                for line in body.lines() {
                    out.line(line);
                }
            }
            _ => out.note("(no description)"),
        }
    })
}

pub(super) async fn status(args: &StatusArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let number = ctx.number_from(args.number.as_deref(), ISSUE_NUMBER_ENV)?;
    let path = ctx.repo_path(&repo, &format!("issues/{number}/activities"));

    let items: Vec<IssueActivity> = if args.out.should_paginate() {
        ctx.client.paginate(&path, &[], args.out.limit).await?
    } else {
        ctx.client.get(&path, &[]).await?
    };

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out.note("no activity found");
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["WHEN", "ACTOR", "EVENT", "DETAIL"]);
            for item in &items {
                table.add_row(vec![
                    output::text_cell(time::format_relative(
                        item.created_at.as_deref().or(item.submitted_at.as_deref()),
                    )),
                    output::text_cell(item.actor.as_ref().map_or("-", User::login)),
                    output::text_cell(item.verb()),
                    output::text_cell(item.summary()),
                ]);
            }
        });
    })
}

// `all` and `*` are local aliases for omitting the state filter
fn build_list_query(
    args: &ListArgs,
    canonical_priority: Option<&str>,
) -> Vec<(&'static str, String)> {
    let priority = canonical_priority
        .or_else(|| args.priority.as_deref().and_then(parse_priority))
        .unwrap_or_default()
        .to_string();
    vec![
        (
            "state",
            normalize_state(args.state.as_deref()).unwrap_or_default(),
        ),
        ("labels", join_csv(args.label.as_deref())),
        (
            "labels_operator",
            args.labels_operator.clone().unwrap_or_default(),
        ),
        ("authors", join_csv(args.author.as_deref())),
        ("assignees", join_csv(args.assignee.as_deref())),
        ("keyword", args.search.clone().unwrap_or_default()),
        ("priority", priority),
        ("order_by", args.order.clone().unwrap_or_default()),
        (
            "updated_time_begin",
            args.updated_begin.clone().unwrap_or_default(),
        ),
        (
            "updated_time_end",
            args.updated_end.clone().unwrap_or_default(),
        ),
        (
            "close_time_begin",
            args.closed_begin.clone().unwrap_or_default(),
        ),
        (
            "close_time_end",
            args.closed_end.clone().unwrap_or_default(),
        ),
    ]
}

fn normalize_state(state: Option<&str>) -> Option<String> {
    match state.map(str::trim) {
        Some("open") => Some("open".to_string()),
        Some("closed") => Some("closed".to_string()),
        Some("all" | "*") | None => None,
        Some(other) => Some(other.to_string()),
    }
}

fn is_order_by(value: &str) -> bool {
    matches!(
        value,
        "created_at" | "-created_at" | "-updated_at" | "-last_acted_at"
    )
}

fn join_csv(values: Option<&[String]>) -> String {
    values.map(|v| v.join(",")).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::api::client;
    use crate::cli::OutputArgs;

    const LIST_FIXTURE: &str = r#"[
        {
            "number": "12",
            "title": "Broken pipeline",
            "state": "open",
            "priority": "P1",
            "labels": [{"name": "bug"}, {"name": "ci"}],
            "assignees": [{"username": "alice"}],
            "comment_count": 3,
            "updated_at": "2026-08-01T10:00:00Z"
        },
        {
            "number": "13",
            "title": "Sparse issue",
            "state": "closed"
        }
    ]"#;

    fn list_args() -> ListArgs {
        ListArgs {
            state: None,
            label: None,
            labels_operator: None,
            author: None,
            assignee: None,
            search: None,
            priority: None,
            order: None,
            updated_begin: None,
            updated_end: None,
            closed_begin: None,
            closed_end: None,
            repo: None,
            out: OutputArgs::default(),
        }
    }

    #[test]
    fn list_omits_unset_filters_and_normalizes_state() {
        let query = build_list_query(&list_args(), None);
        assert!(query.iter().all(|(_, v)| v.is_empty()));
        assert_eq!(client::query_map(&query), HashMap::new());

        let args = ListArgs {
            state: Some("all".into()),
            label: Some(vec!["bug".into(), "ci".into()]),
            labels_operator: Some("contains_all".into()),
            author: Some(vec!["alice".into()]),
            assignee: Some(vec!["-".into()]),
            search: Some("pipeline".into()),
            priority: Some("p0".into()),
            order: Some("-updated_at".into()),
            updated_begin: Some("2026-01-01".into()),
            ..list_args()
        };
        let map = client::query_map(&build_list_query(&args, None));
        assert!(!map.contains_key("state"));
        assert_eq!(map["labels"], "bug,ci");
        assert_eq!(map["labels_operator"], "contains_all");
        assert_eq!(map["authors"], "alice");
        assert_eq!(map["assignees"], "-");
        assert_eq!(map["keyword"], "pipeline");
        assert_eq!(map["priority"], "P0");
        assert_eq!(map["order_by"], "-updated_at");
        assert_eq!(map["updated_time_begin"], "2026-01-01");
        assert!(!map.contains_key("updated_time_end"));
    }

    #[test]
    fn list_parses_partial_issues_without_panicking() {
        let issues: Vec<Issue> = serde_json::from_str(LIST_FIXTURE).unwrap();
        assert_eq!(issues.len(), 2);

        assert_eq!(issues[0].number, "12");
        assert_eq!(issues[0].state.as_deref(), Some("open"));
        assert_eq!(label_names(&issues[0].labels), "bug, ci");
        assert_eq!(login_names(&issues[0].assignees), "alice");
        assert_eq!(issues[0].comment_count, Some(3));

        assert_eq!(issues[1].state.as_deref(), Some("closed"));
        assert_eq!(label_names(&issues[1].labels), "-");
        assert_eq!(login_names(&issues[1].assignees), "-");
        assert_eq!(issues[1].comment_count, None);
    }

    #[test]
    fn order_and_state_normalization_match_api() {
        assert!(is_order_by("-last_acted_at"));
        assert!(!is_order_by("last_acted_at"));

        assert_eq!(normalize_state(Some("open")).as_deref(), Some("open"));
        assert_eq!(normalize_state(Some("closed")).as_deref(), Some("closed"));
        assert_eq!(normalize_state(Some("all")), None);
        assert_eq!(normalize_state(Some(" all ")), None);
        assert_eq!(normalize_state(Some("*")), None);
        assert_eq!(normalize_state(None), None);
        // Unrecognized values pass through so the server surfaces its own error
        assert_eq!(
            normalize_state(Some("rejected")).as_deref(),
            Some("rejected")
        );
    }

    #[test]
    fn activity_decodes_heterogeneous_payloads() {
        let raw = r#"[
            {
                "id": "1",
                "type": "state_changed",
                "actor": {"username": "bob"},
                "created_at": "2026-08-01T10:00:00Z",
                "payload": {"state": "closed", "state_reason": "completed"}
            },
            {
                "type": "commented",
                "payload": {"body": "a very long comment that should be truncated by the summary helper"}
            },
            {"type": "labeled"}
        ]"#;
        let items: Vec<IssueActivity> = serde_json::from_str(raw).unwrap();
        assert_eq!(items.len(), 3);

        assert_eq!(items[0].verb(), "state changed");
        assert_eq!(items[0].summary(), "closed");
        assert_eq!(items[0].actor.as_ref().map(User::login), Some("bob"));

        assert_eq!(items[1].verb(), "commented");
        let summary = items[1].summary();
        assert!(summary.ends_with('…'));
        assert_eq!(summary.chars().count(), 61);
        assert!(summary.starts_with("a very long comment"));

        assert_eq!(items[2].verb(), "labeled");
        assert_eq!(items[2].summary(), "-");
        assert_eq!(items[2].created_at, None);
    }

    #[test]
    fn issue_detail_decodes_sparse_payload() {
        let detail: IssueDetail =
            serde_json::from_str(r#"{"number":"7","title":"t","body":null}"#).unwrap();
        assert_eq!(detail.number, "7");
        assert_eq!(detail.title, "t");
        assert_eq!(detail.body, None);
        assert!(detail.labels.is_empty());
        assert!(detail.assignees.is_empty());
        assert_eq!(detail.comment_count, None);
    }
}
