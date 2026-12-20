//! Read-only merge request queries (`list` and `view`).

use colored::Colorize;

use super::args::{ListArgs, ViewArgs};
use super::{clean, display_number, label_names, login_names, login_of, pr_url, state_label};
use crate::api::client;
use crate::api::model::PullRequest;
use crate::cmd::util;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::{output, time};

pub(super) async fn list(args: &ListArgs, ctx: &Context) -> Result<()> {
    validate_state(args.state.as_deref())?;
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "pulls");
    let query = list_query(args);

    let pulls: Vec<PullRequest> = if wants_merged(args) {
        fetch_merged_pulls(ctx, &path, &query, args).await?
    } else if args.out.should_paginate() {
        ctx.client.paginate(&path, &query, args.out.limit).await?
    } else {
        let mut page: Vec<PullRequest> = ctx.client.get(&path, &query).await?;
        if let Some(limit) = args.out.limit {
            page.truncate(limit);
        }
        page
    };

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let color = ctx.out.color();
    util::emit(&ctx.out, &pulls, &fields, template, || {
        if pulls.is_empty() {
            ctx.out.note("No merge requests found.");
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec![
                "#", "TITLE", "STATE", "BRANCH", "AUTHOR", "LABELS", "COMMENTS", "UPDATED",
            ]);
            for pr in &pulls {
                table.add_row(vec![
                    output::num_cell(display_number(pr)),
                    output::text_cell(pr.title.as_str()),
                    output::state_cell(pr.display_state(), color),
                    output::text_cell(format!("{} -> {}", pr.head_ref(), pr.base_ref())),
                    output::text_cell(login_of(pr.author.as_ref())),
                    output::text_cell(label_names(&pr.labels)),
                    util::count_cell(pr.comment_count),
                    output::text_cell(time::format_relative(pr.updated_at.as_deref())),
                ]);
            }
        });
    })
}

pub(super) async fn view(args: &ViewArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let url = pr_url(ctx, &repo, &number);

    if args.web {
        util::open_browser(&ctx.cfg, &url)?;
        ctx.print_url(&url);
        return Ok(());
    }

    let path = ctx.repo_path(&repo, &format!("pulls/{number}"));
    let pr: PullRequest = ctx.client.get(&path, &[]).await?;

    if args.body {
        let body = pr.body.clone().unwrap_or_default();
        ctx.out.line(body);
        return Ok(());
    }

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let color = ctx.out.color();
    util::emit(&ctx.out, &pr, &fields, template, || {
        ctx.out.line(format!(
            "{} #{}",
            pr.title.as_str().bold(),
            display_number(&pr)
        ));
        ctx.out.line(state_label(pr.display_state(), color));
        ctx.out.blank();
        ctx.out
            .line(format!("Author:  {}", login_of(pr.author.as_ref())));
        ctx.out
            .line(format!("Branch:  {} -> {}", pr.head_ref(), pr.base_ref()));
        let labels = label_names(&pr.labels);
        if !labels.is_empty() {
            ctx.out.line(format!("Labels:  {labels}"));
        }
        let assignees = login_names(&pr.assignees);
        if !assignees.is_empty() {
            ctx.out.line(format!("Assignees: {assignees}"));
        }
        let reviewers = login_names(&pr.reviewers);
        if !reviewers.is_empty() {
            ctx.out.line(format!("Reviewers: {reviewers}"));
        }
        if let Some(reason) = &pr.blocked_on {
            ctx.out.line(format!("Blocked: {reason}"));
        }
        ctx.out.line(format!(
            "Created: {}",
            time::format_relative(pr.created_at.as_deref())
        ));
        ctx.out.line(format!(
            "Updated: {}",
            time::format_relative(pr.updated_at.as_deref())
        ));
        if let Some(body) = pr.body.as_deref().filter(|b| !b.trim().is_empty()) {
            ctx.out.blank();
            for line in body.lines() {
                ctx.out.line(line);
            }
        }
        if ctx.out.is_tty() {
            ctx.out.blank();
            ctx.out.line(format!("View in browser: {url}"));
        }
    })
}

fn join_csv(values: &Option<Vec<String>>) -> Option<String> {
    let joined = values
        .as_ref()?
        .iter()
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(",");
    (!joined.is_empty()).then_some(joined)
}

fn list_query(args: &ListArgs) -> Vec<(&'static str, String)> {
    let mut query: Vec<(&str, String)> = Vec::new();
    let mut push = |key: &'static str, value: Option<String>| {
        if let Some(v) = value {
            query.push((key, v));
        }
    };
    push("state", normalize_state(args.state.as_deref()));
    push("authors", join_csv(&args.author));
    push("assignees", join_csv(&args.assignee));
    push("labels", join_csv(&args.label));
    push("labels_operator", clean(args.labels_operator.as_deref()));
    push("reviewers", join_csv(&args.reviewer));
    push(
        "reviewers_operator",
        clean(args.reviewers_operator.as_deref()),
    );
    push("base_ref", clean(args.base.as_deref()));
    push("order_by", clean(args.order.as_deref()));
    push("updated_time_begin", clean(args.updated_begin.as_deref()));
    push("updated_time_end", clean(args.updated_end.as_deref()));
    query
}

// `merged` is not a server-side state: CNB reports merged PRs as `closed` with `is_merged` set, so query `closed` and filter locally
fn normalize_state(state: Option<&str>) -> Option<String> {
    match state.map(str::trim).filter(|s| !s.is_empty()) {
        Some("all") => Some("all".to_string()),
        Some("open") => Some("open".to_string()),
        Some("closed" | "merged") => Some("closed".to_string()),
        _ => None,
    }
}

fn validate_state(state: Option<&str>) -> Result<()> {
    match state.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("all" | "open" | "closed" | "merged") => Ok(()),
        Some(other) => Err(Error::Usage {
            message: format!("invalid state \"{other}\": expected open, closed, merged, or all"),
        }),
    }
}

fn wants_merged(args: &ListArgs) -> bool {
    matches!(args.state.as_deref().map(str::trim), Some("merged"))
}

// Filter before truncating to `--limit` so `-L 5` still yields 5 merged PRs when unmerged closed PRs precede them
async fn fetch_merged_pulls(
    ctx: &Context,
    path: &str,
    base_query: &[(&str, String)],
    args: &ListArgs,
) -> Result<Vec<PullRequest>> {
    if !args.out.should_paginate() {
        let page: Vec<PullRequest> = ctx.client.get(path, base_query).await?;
        return Ok(filter_and_limit_pulls(page, args));
    }
    let page_size = client::DEFAULT_PAGE_SIZE;
    let mut filtered: Vec<PullRequest> = Vec::new();
    let mut page = 1u32;
    loop {
        let mut query = base_query.to_vec();
        query.push(("page", page.to_string()));
        query.push(("page_size", page_size.to_string()));

        let batch: Vec<PullRequest> = ctx.client.get(path, &query).await?;
        let got = batch.len();
        filtered.extend(apply_client_filters(batch, args));

        if !args.out.paginate
            && let Some(limit) = args.out.limit
            && filtered.len() >= limit
        {
            filtered.truncate(limit);
            return Ok(filtered);
        }
        if got < page_size as usize || page >= 500 {
            if let Some(limit) = args.out.limit {
                filtered.truncate(limit);
            }
            return Ok(filtered);
        }
        page += 1;
    }
}

fn filter_and_limit_pulls(pulls: Vec<PullRequest>, args: &ListArgs) -> Vec<PullRequest> {
    let mut filtered = apply_client_filters(pulls, args);
    if let Some(limit) = args.out.limit {
        filtered.truncate(limit);
    }
    filtered
}

fn apply_client_filters(pulls: Vec<PullRequest>, args: &ListArgs) -> Vec<PullRequest> {
    if !wants_merged(args) {
        return pulls;
    }
    pulls
        .into_iter()
        .filter(|pr| pr.is_merged == Some(true))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::OutputArgs;

    fn list_args() -> ListArgs {
        ListArgs {
            state: None,
            author: None,
            assignee: None,
            label: None,
            labels_operator: None,
            reviewer: None,
            reviewers_operator: None,
            base: None,
            order: None,
            updated_begin: None,
            updated_end: None,
            repo: None,
            out: OutputArgs::default(),
        }
    }

    fn pair<'a>(query: &'a [(&'a str, String)], key: &str) -> Option<&'a str> {
        query
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn list_query_omits_unset_and_blank_flags() {
        assert!(list_query(&list_args()).is_empty());

        let mut blank = list_args();
        blank.state = Some("   ".into());
        blank.label = Some(vec![" , ".into()]);
        let query = list_query(&blank);
        assert!(pair(&query, "state").is_none());
        assert!(pair(&query, "labels").is_none());
    }

    #[test]
    fn list_query_maps_flags_to_api_names() {
        let mut args = list_args();
        args.state = Some("open".into());
        args.author = Some(vec!["alice".into()]);
        args.assignee = Some(vec!["bob".into(), "carol".into()]);
        args.label = Some(vec!["bug".into()]);
        args.labels_operator = Some("contains_all".into());
        args.reviewer = Some(vec!["dave".into()]);
        args.base = Some("main".into());
        args.order = Some("-updated_at".into());

        let query = list_query(&args);
        assert_eq!(pair(&query, "state"), Some("open"));
        assert_eq!(pair(&query, "authors"), Some("alice"));
        assert_eq!(pair(&query, "assignees"), Some("bob,carol"));
        assert_eq!(pair(&query, "labels"), Some("bug"));
        assert_eq!(pair(&query, "labels_operator"), Some("contains_all"));
        assert_eq!(pair(&query, "reviewers"), Some("dave"));
        assert_eq!(pair(&query, "base_ref"), Some("main"));
        assert_eq!(pair(&query, "order_by"), Some("-updated_at"));
    }

    #[test]
    fn state_filter_validates_and_maps_merged() {
        for bad in ["bogus", "OPEN", "unmerged", "opn"] {
            let err = validate_state(Some(bad)).unwrap_err();
            assert!(
                matches!(err, Error::Usage { .. }),
                "{bad} should be a usage error, got {err}"
            );
        }
        for good in ["open", "closed", "merged", "all", " open ", ""] {
            assert!(validate_state(Some(good)).is_ok(), "{good} should be valid");
        }
        assert!(validate_state(None).is_ok());

        assert_eq!(normalize_state(Some("merged")), Some("closed".to_string()));
        assert_eq!(normalize_state(Some("open")), Some("open".to_string()));
        assert_eq!(normalize_state(Some("closed")), Some("closed".to_string()));
        assert_eq!(normalize_state(Some("   ")), None);
        assert_eq!(normalize_state(None), None);
    }

    #[test]
    fn repeatable_and_comma_spellings_are_equivalent() {
        let mut repeated = list_args();
        repeated.label = Some(vec!["bug".into(), "ui".into()]);
        let mut comma = list_args();
        comma.label = Some(vec!["bug,ui".into()]);
        assert_eq!(
            pair(&list_query(&repeated), "labels"),
            pair(&list_query(&comma), "labels")
        );
        assert_eq!(pair(&list_query(&repeated), "labels"), Some("bug,ui"));
    }

    #[test]
    fn merged_state_is_filtered_client_side() {
        let mut args = list_args();
        args.state = Some("merged".into());
        assert_eq!(pair(&list_query(&args), "state"), Some("closed"));

        let pulls = vec![
            PullRequest {
                number: "1".into(),
                is_merged: Some(true),
                ..PullRequest::default()
            },
            PullRequest {
                number: "2".into(),
                is_merged: Some(false),
                ..PullRequest::default()
            },
        ];
        let filtered = apply_client_filters(pulls, &args);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].number, "1");
    }

    #[test]
    fn merged_state_truncates_limit_after_filtering() {
        let mut args = list_args();
        args.state = Some("merged".into());
        args.out.limit = Some(5);

        let mut pulls = Vec::new();
        for i in 1..=3 {
            pulls.push(PullRequest {
                number: format!("u{i}"),
                is_merged: Some(false),
                ..PullRequest::default()
            });
        }
        for i in 1..=6 {
            pulls.push(PullRequest {
                number: format!("m{i}"),
                is_merged: Some(true),
                ..PullRequest::default()
            });
        }

        let got = filter_and_limit_pulls(pulls, &args);
        assert_eq!(
            got.iter().map(|p| p.number.as_str()).collect::<Vec<_>>(),
            vec!["m1", "m2", "m3", "m4", "m5"]
        );
    }

    #[test]
    fn open_state_is_not_client_filtered() {
        let args = ListArgs {
            state: Some("open".into()),
            ..list_args()
        };
        let pulls = vec![PullRequest {
            number: "3".into(),
            is_merged: Some(true),
            ..PullRequest::default()
        }];
        assert_eq!(apply_client_filters(pulls, &args).len(), 1);
    }
}
