//! Pipeline history queries (`list` and `view`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::args::{ListArgs, ViewArgs};
use super::logs::{LogOptions, collect_run_logs, format_stage_logs};
use super::{
    RunSummary, emit_value, format_duration, normalize_status, opt, resolve_sn, summarize,
};
use crate::api::model::{BuildStatus, PipelineRun};
use crate::cmd::util;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::repo::RepoRef;
use crate::{output, time};

const PAGE_SIZE: usize = 100;
const MAX_PAGES: usize = 500;
const DEFAULT_LIST_LIMIT: usize = 30;

/// Envelope returned by `GET /{repo}/-/build/logs`.
///
/// The history endpoint wraps rows in `{data, total, timestamp}` instead of
/// returning a bare array, so `list` paginates manually instead of calling
/// `client.paginate`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BuildLogsPage {
    pub data: Vec<PipelineRun>,
    pub total: Option<i64>,
    pub timestamp: Option<i64>,
}

/// Query accepted by `GET /{repo}/-/build/logs`.
#[derive(Debug, Default, Serialize)]
pub struct BuildLogsQuery {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "sourceRef")]
    pub source_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "targetRef")]
    pub target_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "userName")]
    pub user_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "userId")]
    pub user_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "createTime")]
    pub create_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "endTime")]
    pub end_time: Option<String>,
}

/// Build the search query for `GET /{repo}/-/build/logs`.
pub fn logs_query(args: &ListArgs) -> BuildLogsQuery {
    BuildLogsQuery {
        status: opt(args.status.as_deref()),
        event: opt(args.event.as_deref()),
        source_ref: opt(args.branch.as_deref()),
        target_ref: opt(args.target.as_deref()),
        sha: opt(args.sha.as_deref()),
        user_name: opt(args.user.as_deref()),
        user_id: opt(args.user_id.as_deref()),
        create_time: opt(args.created_after.as_deref()),
        end_time: opt(args.created_before.as_deref()),
    }
}

pub(super) async fn list(args: &ListArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "build/logs");
    let query = logs_query(args);
    let base = logs_query_pairs(&query);

    let runs: Vec<PipelineRun> = if args.out.should_paginate() {
        let mut out: Vec<PipelineRun> = Vec::new();
        let mut page = 1usize;
        loop {
            let batch: BuildLogsPage = ctx
                .client
                .get(&path, &with_page(&base, page, PAGE_SIZE))
                .await?;
            let got = batch.data.len();
            let done = got < PAGE_SIZE;
            out.extend(batch.data);
            if let Some(limit) = args.out.limit
                && out.len() >= limit
            {
                out.truncate(limit);
                break;
            }
            if done || got == 0 || page >= MAX_PAGES {
                break;
            }
            page += 1;
        }
        out
    } else {
        let limit = args.out.limit.unwrap_or(DEFAULT_LIST_LIMIT);
        let raw: Value = ctx
            .client
            .get(&path, &with_page(&base, 1, limit.min(PAGE_SIZE)))
            .await?;
        let mut out = decode_logs_page(&raw.to_string())?.data;
        out.truncate(limit);
        out
    };

    let color = ctx.out.color();
    let web_url = repo.web_url(ctx.host());
    emit_value(ctx, &runs, &args.out, || {
        if runs.is_empty() {
            ctx.out.note("no pipeline runs found");
            return;
        }
        ctx.out.table(|t| {
            t.set_header(vec![
                "SN", "STATUS", "EVENT", "REF", "TITLE", "DURATION", "CREATED",
            ]);
            for r in &runs {
                let title = first_line(
                    r.title
                        .as_deref()
                        .filter(|t| !t.trim().is_empty())
                        .or(r.commit_title.as_deref()),
                );
                let status = normalize_status(r.status.as_deref());
                t.add_row(vec![
                    output::text_cell(sn_label(r)),
                    output::state_cell(&status, color),
                    output::text_cell(util::dash(r.event.as_deref())),
                    output::text_cell(run_ref(r)),
                    output::text_cell(title),
                    output::num_cell(format_duration(r.duration)),
                    output::text_cell(time::format_relative(r.create_time.as_deref())),
                ]);
            }
        });
        if ctx.out.is_tty() {
            ctx.out.blank();
            ctx.out.line(format!("View in browser: {web_url}/-/build"));
        }
    })
}

pub(super) async fn view(args: &ViewArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let sn = resolve_sn(args.sn.as_deref())?;

    let enc_sn = util::encode_segment(&sn);
    if args.web {
        let url = ctx.repo_url(&repo, &format!("-/build/logs/{enc_sn}"));
        ctx.print_url(&url);
        return util::open_browser(&ctx.cfg, &url);
    }

    let path = ctx.repo_path(&repo, &format!("build/status/{enc_sn}"));
    let status: BuildStatus = ctx.client.get(&path, &[]).await?;
    let mut summary = summarize(&sn, &status);
    let want_logs = args.log || args.log_failed;
    if want_logs {
        summary.logs = collect_run_logs(
            ctx,
            &repo,
            &sn,
            &summary,
            &LogOptions {
                failed_only: args.log_failed && !args.log,
                tail: args.tail,
                allow_fallback: true,
                ..LogOptions::default()
            },
        )
        .await?;
    }
    let url = ctx.repo_url(&repo, &format!("-/build/logs/{enc_sn}"));

    emit_value(ctx, &summary, &args.out, || {
        render_summary_tables(ctx, &summary);
        if !summary.logs.is_empty() {
            ctx.out.line(format_stage_logs(&summary.logs));
            ctx.out.blank();
        } else if want_logs {
            let label = if args.log_failed && !args.log {
                "no failed stages for this run"
            } else {
                "no logs available for this run"
            };
            ctx.out.note(label);
        }
        ctx.out.line(url);
    })
}

/// Render a run's overall status line plus pipeline and stage timing tables
pub fn render_summary_tables(ctx: &Context, summary: &RunSummary) {
    let color = ctx.out.color();
    let overall = normalize_status(summary.status.as_deref());
    ctx.out.line(format!("{} · {overall}", summary.sn));
    ctx.out.blank();
    if summary.pipelines.is_empty() {
        ctx.out.note("no pipeline reported for this run yet");
        return;
    }
    ctx.out.table(|t| {
        t.set_header(vec!["PIPELINE", "STATUS", "DURATION"]);
        for p in &summary.pipelines {
            t.add_row(vec![
                output::text_cell(p.display_name()),
                output::state_cell(&normalize_status(p.status.as_deref()), color),
                output::num_cell(format_duration(p.duration)),
            ]);
        }
    });
    ctx.out.blank();
    for p in &summary.pipelines {
        if p.stages.is_empty() {
            continue;
        }
        ctx.out.line(format!("## {}", p.display_name()));
        ctx.out.table(|t| {
            t.set_header(vec!["STAGE", "STATUS", "DURATION"]);
            for s in &p.stages {
                t.add_row(vec![
                    output::text_cell(s.display_name()),
                    output::state_cell(&normalize_status(s.status.as_deref()), color),
                    output::num_cell(format_duration(s.duration)),
                ]);
            }
        });
        ctx.out.blank();
    }
}

pub(super) async fn fetch_run(ctx: &Context, repo: &RepoRef, sn: &str) -> Result<PipelineRun> {
    let path = ctx.repo_path(repo, "build/logs");
    let page: BuildLogsPage = ctx
        .client
        .get(&path, &[("sn", sn.to_string()), ("page_size", "1".into())])
        .await?;
    page.data.into_iter().next().ok_or_else(|| Error::Api {
        status: 404,
        code: None,
        message: format!("run {sn} not found in {}", repo.slug()),
        url: None,
    })
}

fn decode_logs_page(text: &str) -> Result<BuildLogsPage> {
    serde_json::from_str(text).map_err(|e| Error::Decode {
        what: "build/logs: expected {\"data\": [...]}".to_string(),
        message: e.to_string(),
    })
}

fn logs_query_pairs(q: &BuildLogsQuery) -> Vec<(&'static str, String)> {
    let mut pairs: Vec<(&str, String)> = Vec::new();
    let mut push = |key: &'static str, value: Option<&str>| {
        if let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) {
            pairs.push((key, v.to_string()));
        }
    };
    push("status", q.status.as_deref());
    push("event", q.event.as_deref());
    push("sourceRef", q.source_ref.as_deref());
    push("targetRef", q.target_ref.as_deref());
    push("sha", q.sha.as_deref());
    push("userName", q.user_name.as_deref());
    push("userId", q.user_id.as_deref());
    push("createTime", q.create_time.as_deref());
    push("endTime", q.end_time.as_deref());
    pairs
}

fn with_page<'a>(
    base: &[(&'a str, String)],
    page: usize,
    page_size: usize,
) -> Vec<(&'a str, String)> {
    let mut q = base.to_vec();
    q.push(("page", page.to_string()));
    q.push(("page_size", page_size.to_string()));
    q
}

fn sn_label(run: &PipelineRun) -> &str {
    [run.sn.as_deref(), run.pipeline_id.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("-")
}

fn run_ref(run: &PipelineRun) -> &str {
    [
        run.branch.as_deref(),
        run.source_ref.as_deref(),
        run.target_ref.as_deref(),
    ]
    .into_iter()
    .flatten()
    .map(str::trim)
    .find(|r| !r.is_empty())
    .unwrap_or("-")
}

fn first_line(value: Option<&str>) -> &str {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .and_then(|v| v.lines().next())
        .unwrap_or("-")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::OutputArgs;

    fn list_args() -> ListArgs {
        ListArgs {
            repo: None,
            status: None,
            event: None,
            branch: None,
            target: None,
            sha: None,
            user: None,
            user_id: None,
            created_after: None,
            created_before: None,
            out: OutputArgs::default(),
        }
    }

    #[test]
    fn logs_query_maps_wire_names_and_omits_blanks() {
        let args = ListArgs {
            status: Some(" success ".into()),
            branch: Some("dev".into()),
            user: Some("alice".into()),
            user_id: Some("42".into()),
            created_after: Some("2026-01-01".into()),
            created_before: Some("2026-02-01".into()),
            sha: Some("   ".into()),
            ..list_args()
        };

        let q = logs_query(&args);
        assert_eq!(q.status.as_deref(), Some("success"));
        assert_eq!(q.source_ref.as_deref(), Some("dev"));
        assert_eq!(q.user_name.as_deref(), Some("alice"));
        assert_eq!(q.user_id.as_deref(), Some("42"));
        assert_eq!(q.create_time.as_deref(), Some("2026-01-01"));
        assert_eq!(q.end_time.as_deref(), Some("2026-02-01"));
        assert_eq!(q.sha, None);

        let keys: Vec<&str> = logs_query_pairs(&q).into_iter().map(|(k, _)| k).collect();
        assert_eq!(
            keys,
            vec![
                "status",
                "sourceRef",
                "userName",
                "userId",
                "createTime",
                "endTime"
            ]
        );

        let json = serde_json::to_value(q).unwrap();
        assert_eq!(json["sourceRef"], "dev");
        assert_eq!(json["userId"], "42");
        assert!(json.get("sha").is_none());
    }

    #[test]
    fn decode_logs_page_handles_envelope_and_rejects_bare_array() {
        let body = r#"{
            "data": [
                {"sn":"cnb-1qa-1i3f5ecau","status":"success","event":"push",
                 "sourceRef":"main","duration":65000,"createTime":"2026-08-01T10:00:00Z"},
                {"sn":"cnb-1qa-1i3f5ecav","status":"error"}
            ],
            "total": 2,
            "timestamp": 1780000000
        }"#;
        let page = decode_logs_page(body).unwrap();
        assert_eq!(page.data.len(), 2);
        assert_eq!(page.total, Some(2));
        assert_eq!(page.timestamp, Some(1780000000));
        assert_eq!(page.data[0].sn.as_deref(), Some("cnb-1qa-1i3f5ecau"));
        assert_eq!(run_ref(&page.data[0]), "main");

        let empty = decode_logs_page(r#"{"data":[],"total":0}"#).unwrap();
        assert!(empty.data.is_empty());
        assert_eq!(empty.total, Some(0));

        let err = decode_logs_page(r#"[{"sn":"cnb-1","status":"pending"}]"#).unwrap_err();
        assert!(matches!(err, Error::Decode { .. }));
        assert!(err.to_string().contains("expected {\"data\""));
    }

    #[test]
    fn run_ref_prefers_source_then_target() {
        let run: PipelineRun =
            serde_json::from_str(r#"{"sourceRef":"feature","targetRef":"main"}"#).unwrap();
        assert_eq!(run_ref(&run), "feature");

        let run: PipelineRun = serde_json::from_str(r#"{"targetRef":"main"}"#).unwrap();
        assert_eq!(run_ref(&run), "main");

        let run: PipelineRun = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(run_ref(&run), "-");
    }
}
