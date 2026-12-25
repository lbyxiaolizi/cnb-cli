//! Polling loops for `cnb run watch` and `cnb run logs --follow`.

use std::time::{Duration, Instant};

use super::args::WatchArgs;
use super::{
    DEFAULT_WATCH_INTERVAL, MAX_WATCH_SECS, RunSummary, format_duration, is_terminal,
    normalize_status, resolve_sn, summarize,
};
use crate::api::model::BuildStatus;
use crate::cmd::util;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output;
use crate::repo::RepoRef;

pub(super) async fn watch(args: &WatchArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let sn = resolve_sn(args.sn.as_deref())?;
    let interval = normalize_interval(args.interval);
    let budget = args.timeout.unwrap_or(MAX_WATCH_SECS);
    let path = ctx.repo_path(
        &repo,
        &format!("build/status/{}", util::encode_segment(&sn)),
    );
    let color = ctx.out.color();

    let start = Instant::now();
    let mut last_signature: Option<String> = None;

    loop {
        let status: BuildStatus = ctx.client.get(&path, &[]).await?;
        let summary = summarize(&sn, &status);
        let overall = normalize_status(summary.status.as_deref());
        let sig = signature(&summary);

        // Only redraw when status or duration changes
        if last_signature.as_deref() != Some(sig.as_str()) {
            if last_signature.is_some() {
                ctx.out.blank();
            }
            ctx.out.note(format!("{sn} · {overall}"));
            ctx.out.table(|t| {
                t.set_header(vec!["PIPELINE", "STAGE", "STATUS", "DURATION"]);
                if summary.pipelines.is_empty() {
                    t.add_row(vec![
                        output::text_cell("-"),
                        output::text_cell("-"),
                        output::state_cell(&overall, color),
                        output::text_cell("-"),
                    ]);
                }
                for p in &summary.pipelines {
                    if p.stages.is_empty() {
                        t.add_row(vec![
                            output::text_cell(p.display_name()),
                            output::text_cell("-"),
                            output::state_cell(&normalize_status(p.status.as_deref()), color),
                            output::num_cell(format_duration(p.duration)),
                        ]);
                        continue;
                    }
                    for s in &p.stages {
                        t.add_row(vec![
                            output::text_cell(p.display_name()),
                            output::text_cell(s.display_name()),
                            output::state_cell(&normalize_status(s.status.as_deref()), color),
                            output::num_cell(format_duration(s.duration)),
                        ]);
                    }
                }
            });
            last_signature = Some(sig);
        }

        if is_terminal(Some(&overall)) {
            ctx.out
                .note(format!("run {sn} finished with status {overall}"));
            if args.exit_status && overall != "success" {
                return Err(Error::Api {
                    status: 0,
                    code: None,
                    message: format!("run {sn} finished with status {overall}"),
                    url: None,
                });
            }
            return Ok(());
        }

        if start.elapsed().as_secs() + interval > budget {
            return Err(Error::Usage {
                message: format!(
                    "timed out after {budget}s watching {sn}; it is still {overall}. \
                     pass --timeout to wait longer"
                ),
            });
        }
        tokio::time::sleep(Duration::from_secs(interval)).await;
    }
}

pub(super) async fn wait_for_terminal(ctx: &Context, repo: &RepoRef, sn: &str) -> Result<()> {
    let path = ctx.repo_path(repo, &format!("build/status/{}", util::encode_segment(sn)));
    loop {
        let status: BuildStatus = ctx.client.get(&path, &[]).await?;
        let overall = normalize_status(status.status.as_deref());
        if is_terminal(Some(&overall)) {
            return Ok(());
        }
        ctx.out.note(format!("waiting for {sn} · {overall}"));
        tokio::time::sleep(Duration::from_secs(DEFAULT_WATCH_INTERVAL)).await;
    }
}

fn normalize_interval(secs: u64) -> u64 {
    secs.clamp(1, 3600)
}

fn signature(summary: &RunSummary) -> String {
    let mut parts = vec![normalize_status(summary.status.as_deref())];
    for p in &summary.pipelines {
        parts.push(format!(
            "{}:{}:{}",
            p.display_name(),
            normalize_status(p.status.as_deref()),
            p.duration.unwrap_or(0)
        ));
        for s in &p.stages {
            parts.push(format!(
                "{}:{}:{}",
                s.display_name(),
                normalize_status(s.status.as_deref()),
                s.duration.unwrap_or(0)
            ));
        }
    }
    parts.join("|")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watch_interval_is_clamped() {
        assert_eq!(normalize_interval(0), 1);
        assert_eq!(normalize_interval(5), 5);
        assert_eq!(normalize_interval(100_000), 3600);
    }

    #[test]
    fn watch_signature_changes_when_a_stage_moves() {
        let base = r#"{"status":"pending","pipelinesStatus":{"p":{"name":"p","status":"pending",
            "stages":[{"name":"build","status":"pending"}]}}}"#;
        let moved = r#"{"status":"pending","pipelinesStatus":{"p":{"name":"p","status":"pending",
            "stages":[{"name":"build","status":"success"}]}}}"#;
        let a: BuildStatus = serde_json::from_str(base).unwrap();
        let b: BuildStatus = serde_json::from_str(moved).unwrap();
        let sa = signature(&summarize("cnb-1", &a));
        let sb = signature(&summarize("cnb-1", &b));
        assert_ne!(sa, sb);
        let c: BuildStatus = serde_json::from_str(base).unwrap();
        assert_eq!(sa, signature(&summarize("cnb-1", &c)));
    }
}
