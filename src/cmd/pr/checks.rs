//! Merge request checks, diff, changed files, and commits.

use serde::Serialize;

use super::args::{ChecksArgs, CommitsArgs, DiffArgs, FilesArgs};
use crate::api::model::{
    BuildStatus, Commit, Compare, PullFile, PullRequest, StatusItem, Statuses,
};
use crate::cmd::{run, util};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::repo::RepoRef;
use crate::{output, time};

#[derive(Debug, Serialize)]
struct FailedRunSummary {
    #[serde(flatten)]
    summary: run::RunSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    repo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct ChecksDiagnostic {
    #[serde(skip_serializing_if = "Option::is_none")]
    sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<String>,
    statuses: Vec<StatusItem>,
    failed_runs: Vec<FailedRunSummary>,
}

pub(super) async fn checks(args: &ChecksArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let number = args.target.number(ctx)?;
    let path = ctx.repo_path(&repo, &format!("pulls/{number}/commit-statuses"));
    let mut data: Statuses = ctx.client.get(&path, &[]).await?;
    for status in &mut data.statuses {
        status.sn = status.sn.take().or_else(|| {
            status
                .target_url
                .as_deref()
                .and_then(run::extract_sn_from_url)
        });
    }

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let color = ctx.out.color();
    let render_checks = |sha: Option<&str>, state: Option<&str>, items: &[StatusItem]| {
        if let Some(sha) = sha {
            ctx.out.note(format!(
                "status for {sha} · overall: {}",
                state.unwrap_or("unknown")
            ));
        }
        if items.is_empty() {
            ctx.out
                .note(format!("no status checks on merge request #{number}"));
            return;
        }
        ctx.out.table(|table| {
            table.set_header(vec!["CHECK", "STATE", "SN", "DESCRIPTION", "UPDATED"]);
            for s in items {
                table.add_row(vec![
                    output::text_cell(util::dash(s.context.as_deref())),
                    output::state_cell(util::dash(s.state.as_deref()), color),
                    output::text_cell(util::dash(s.sn.as_deref())),
                    output::text_cell(util::dash(s.description.as_deref())),
                    output::text_cell(time::format_relative(s.updated_at.as_deref())),
                ]);
            }
        });
    };

    if !args.log_failed {
        return util::emit(&ctx.out, &data, &fields, template, || {
            render_checks(data.sha.as_deref(), data.state.as_deref(), &data.statuses);
        });
    }

    let mut failed_targets: Vec<(RepoRef, String)> = Vec::new();
    for s in &data.statuses {
        if !run::is_failed_status(s.state.as_deref()) {
            continue;
        }
        let resolved = if let Some(url) = s
            .target_url
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty())
        {
            match run::extract_repo_and_sn_from_url(url, ctx.host()) {
                Some((url_repo, sn)) => Some((url_repo.unwrap_or_else(|| repo.clone()), sn)),
                None => {
                    if let Some(foreign_sn) = s.sn.as_deref() {
                        ctx.out.note(format!(
                            "skipping failed check {foreign_sn}: target URL {url} is not on {}",
                            ctx.host()
                        ));
                    }
                    None
                }
            }
        } else {
            s.sn.as_deref()
                .map(str::trim)
                .filter(|sn| !sn.is_empty())
                .map(|sn| (repo.clone(), sn.to_string()))
        };

        if let Some((target_repo, sn)) = resolved
            && !failed_targets
                .iter()
                .any(|(r, existing)| r == &target_repo && existing == &sn)
        {
            failed_targets.push((target_repo, sn));
        }
    }

    let mut failed_runs = Vec::with_capacity(failed_targets.len());
    for (target_repo, sn) in &failed_targets {
        let enc_sn = util::encode_segment(sn);
        let status_path = ctx.repo_path(target_repo, &format!("build/status/{enc_sn}"));
        let cross_repo = (target_repo != &repo).then(|| target_repo.slug());
        match ctx.client.get::<BuildStatus>(&status_path, &[]).await {
            Ok(build_status) => {
                let mut summary = run::summarize(sn, &build_status);
                match run::collect_run_logs(
                    ctx,
                    target_repo,
                    sn,
                    &summary,
                    &run::LogOptions {
                        failed_only: true,
                        tail: args.tail,
                        allow_fallback: true,
                        ignore_missing_stages: true,
                        ..run::LogOptions::default()
                    },
                )
                .await
                {
                    Ok(logs) => {
                        summary.logs = logs;
                        failed_runs.push(FailedRunSummary {
                            summary,
                            repo: cross_repo,
                            error: None,
                        });
                    }
                    Err(err) => {
                        ctx.out.note(format!(
                            "warning: could not fetch failed stage logs for run {sn}: {err}"
                        ));
                        failed_runs.push(FailedRunSummary {
                            summary,
                            repo: cross_repo,
                            error: Some(err.to_string()),
                        });
                    }
                }
            }
            Err(err) => {
                ctx.out.note(format!(
                    "warning: could not fetch build status for run {sn}: {err}"
                ));
                failed_runs.push(FailedRunSummary {
                    summary: run::RunSummary {
                        sn: sn.clone(),
                        ..Default::default()
                    },
                    repo: cross_repo,
                    error: Some(err.to_string()),
                });
            }
        }
    }

    let diagnostic = ChecksDiagnostic {
        sha: data.sha,
        state: data.state,
        statuses: data.statuses,
        failed_runs,
    };
    util::emit(&ctx.out, &diagnostic, &fields, template, || {
        render_checks(
            diagnostic.sha.as_deref(),
            diagnostic.state.as_deref(),
            &diagnostic.statuses,
        );
        if diagnostic.failed_runs.is_empty() {
            ctx.out.note("no failing checks with build SNs found");
            return;
        }
        for entry in &diagnostic.failed_runs {
            if entry.error.is_some()
                && entry.summary.pipelines.is_empty()
                && entry.summary.logs.is_empty()
            {
                continue;
            }
            ctx.out.blank();
            run::render_summary_tables(ctx, &entry.summary);
            if entry.summary.logs.is_empty() {
                if entry.error.is_none() {
                    ctx.out
                        .note(format!("no failed stage logs for run {}", entry.summary.sn));
                }
            } else {
                ctx.out.line(run::format_stage_logs(&entry.summary.logs));
            }
        }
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

    let compare_path = ctx.repo_path(
        &repo,
        &format!(
            "git/compare/{}...{}",
            util::encode_segment(base),
            util::encode_segment(head)
        ),
    );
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

    #[test]
    fn failed_run_summary_flattens_cleanly_and_records_optional_error() {
        let ok_entry = FailedRunSummary {
            summary: run::RunSummary {
                sn: "cnb-1qa-ok".into(),
                status: Some("error".into()),
                pipelines: Vec::new(),
                logs: Vec::new(),
            },
            repo: None,
            error: None,
        };
        let ok_json = serde_json::to_value(&ok_entry).unwrap();
        assert_eq!(ok_json["sn"], "cnb-1qa-ok");
        assert!(ok_json.get("repo").is_none());
        assert!(ok_json.get("error").is_none());

        let err_entry = FailedRunSummary {
            summary: run::RunSummary {
                sn: "cnb-1qa-404".into(),
                ..Default::default()
            },
            repo: Some("fork/rocket".into()),
            error: Some("HTTP 404 Not Found".into()),
        };
        let err_json = serde_json::to_value(&err_entry).unwrap();
        assert_eq!(err_json["sn"], "cnb-1qa-404");
        assert_eq!(err_json["repo"], "fork/rocket");
        assert_eq!(err_json["error"], "HTTP 404 Not Found");
    }
}
