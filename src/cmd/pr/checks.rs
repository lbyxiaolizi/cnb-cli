//! Merge request checks, diff, changed files, and commits.

use serde::Serialize;

use super::args::{ChecksArgs, CommitsArgs, DiffArgs, FilesArgs};
use crate::api::model::{
    BuildStatus, Commit, Compare, PullFile, PullRequest, StatusItem, Statuses,
};
use crate::cmd::{run, util};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::{output, time};

#[derive(Debug, Serialize)]
struct ChecksDiagnostic {
    #[serde(skip_serializing_if = "Option::is_none")]
    sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<String>,
    statuses: Vec<StatusItem>,
    failed_runs: Vec<run::RunSummary>,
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

    let mut failed_sns = Vec::new();
    for s in &data.statuses {
        if run::is_failed_status(s.state.as_deref())
            && let Some(sn) = s.sn.as_deref()
            && !failed_sns.iter().any(|existing: &String| existing == sn)
        {
            failed_sns.push(sn.to_string());
        }
    }

    let mut failed_runs = Vec::with_capacity(failed_sns.len());
    for sn in &failed_sns {
        let status_path = ctx.repo_path(&repo, &format!("build/status/{sn}"));
        let build_status: BuildStatus = ctx.client.get(&status_path, &[]).await?;
        let mut summary = run::summarize(sn, &build_status);
        summary.logs = run::collect_run_logs(
            ctx,
            &repo,
            sn,
            &summary,
            &run::LogOptions {
                failed_only: true,
                tail: args.tail,
                allow_fallback: true,
                ..run::LogOptions::default()
            },
        )
        .await?;
        failed_runs.push(summary);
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
        for summary in &diagnostic.failed_runs {
            ctx.out.blank();
            run::render_summary_tables(ctx, summary);
            if summary.logs.is_empty() {
                ctx.out
                    .note(format!("no failed stage logs for run {}", summary.sn));
            } else {
                ctx.out.line(run::format_stage_logs(&summary.logs));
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
