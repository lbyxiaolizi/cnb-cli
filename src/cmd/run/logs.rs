//! Pipeline stage log fetching and rendering (`cnb run logs`).

use serde::Serialize;
use serde_json::Value;

use super::args::LogsArgs;
use super::watch::wait_for_terminal;
use super::{RunSummary, normalize_status, opt, resolve_sn, summarize};
use crate::api::model::{BuildStage, BuildStatus};
use crate::cmd::util;
use crate::context::Context;
use crate::error::{Error, Result};

/// One stage's log, as assembled for `cnb run logs`.
#[derive(Debug, Clone, Serialize)]
pub struct StageLog {
    pub pipeline: String,
    pub stage: String,
    pub status: String,
    pub log: String,
}

/// `cnb run logs` payload: the run plus every matched stage's text.
#[derive(Debug, Clone, Serialize)]
pub struct RunLogs {
    pub sn: String,
    pub status: String,
    pub stages: Vec<StageLog>,
}

pub(super) async fn logs(args: &LogsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let sn = resolve_sn(args.sn.as_deref())?;

    if args.follow {
        wait_for_terminal(ctx, &repo, &sn).await?;
    }

    let status_path = ctx.repo_path(&repo, &format!("build/status/{sn}"));
    let status: BuildStatus = ctx.client.get(&status_path, &[]).await?;
    let summary = summarize(&sn, &status);

    let wanted_pipeline = opt(args.pipeline.as_deref());
    let wanted_stage = opt(args.stage.as_deref());

    let mut stages: Vec<StageLog> = Vec::new();
    for pipeline in &summary.pipelines {
        if let Some(want) = wanted_pipeline.as_deref()
            && !matches_any(want, pipeline.id.as_deref(), pipeline.name.as_deref())
        {
            continue;
        }
        let pipeline_key = pipeline.key();
        if pipeline_key.is_empty() {
            continue;
        }
        for stage in &pipeline.stages {
            if let Some(want) = wanted_stage.as_deref()
                && !matches_any(want, stage.id.as_deref(), stage.name.as_deref())
            {
                continue;
            }
            let stage_key = stage.key();
            if stage_key.is_empty() {
                continue;
            }
            let path = ctx.repo_path(
                &repo,
                &format!("build/logs/stage/{sn}/{pipeline_key}/{stage_key}"),
            );
            let detail: BuildStage = ctx.client.get(&path, &[]).await?;
            let status = normalize_status(
                detail
                    .status
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .or(stage.status.as_deref()),
            );
            let mut log = stage_content(&detail);
            if let Some(err) = detail.error.as_deref().filter(|e| !e.trim().is_empty()) {
                if !log.is_empty() && !log.ends_with('\n') {
                    log.push('\n');
                }
                log.push_str(err.trim_end());
                log.push('\n');
            }
            stages.push(StageLog {
                pipeline: pipeline.display_name().to_string(),
                stage: stage.display_name().to_string(),
                status,
                log,
            });
        }
    }

    if stages.is_empty() {
        return Err(Error::Usage {
            message: no_stage_hint(&sn, &summary),
        });
    }

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    if template.is_some() || ctx.out.is_json() || ctx.out.jq().is_some() {
        let value = RunLogs {
            sn,
            status: normalize_status(summary.status.as_deref()),
            stages,
        };
        return util::emit(&ctx.out, &value, &fields, template, || {});
    }

    let mut text = String::new();
    for entry in &stages {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&format!(
            "=== {} / {} ({}) ===\n",
            entry.pipeline, entry.stage, entry.status
        ));
        text.push_str(&entry.log);
        if !text.ends_with('\n') {
            text.push('\n');
        }
    }
    util::page_text(&ctx.out, text.trim_end())
}

fn no_stage_hint(sn: &str, summary: &RunSummary) -> String {
    if summary.pipelines.is_empty() {
        return format!("run {sn} has not reported any pipeline yet");
    }
    let known: Vec<String> = summary
        .pipelines
        .iter()
        .map(|p| {
            let names: Vec<&str> = p.stages.iter().map(|s| s.display_name()).collect();
            if names.is_empty() {
                p.display_name().to_string()
            } else {
                format!("{} ({})", p.display_name(), names.join(", "))
            }
        })
        .collect();
    format!(
        "no matching stage for run {sn}. available: {}",
        known.join("; ")
    )
}

fn stage_content(detail: &BuildStage) -> String {
    let mut lines: Vec<String> = Vec::new();
    for entry in &detail.content {
        match entry {
            Value::String(s) => lines.push(s.clone()),
            Value::Object(map) => {
                if let Some(Value::String(s)) = map.get("content").or_else(|| map.get("text")) {
                    lines.push(s.clone());
                } else {
                    lines.push(entry.to_string());
                }
            }
            other => lines.push(other.to_string()),
        }
    }
    let mut text = lines.join("\n");
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

fn matches_any(want: &str, id: Option<&str>, name: Option<&str>) -> bool {
    let want = want.trim().to_lowercase();
    [id, name]
        .into_iter()
        .flatten()
        .any(|v| v.trim().to_lowercase() == want)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_content_joins_lines_and_handles_empty() {
        let body = r#"{
            "id":"s1","name":"build","status":"success","duration":10,
            "content":["first","second", {"content":"third"}, {"other":1}, 7]
        }"#;
        let detail: BuildStage = serde_json::from_str(body).unwrap();
        assert_eq!(
            stage_content(&detail),
            "first\nsecond\nthird\n{\"other\":1}\n7\n"
        );

        let empty: BuildStage = serde_json::from_str(r#"{"content":[]}"#).unwrap();
        assert_eq!(stage_content(&empty), "");
    }

    #[test]
    fn stage_matching_is_case_insensitive_on_id_or_name() {
        let body = r#"{"pipelinesStatus":{"p":{"id":"PID-1","name":"Build","stages":[
            {"id":"STAGE-1","name":"Compile"}]}}}"#;
        let status: BuildStatus = serde_json::from_str(body).unwrap();
        let stage = &summarize("cnb-1", &status).pipelines[0].stages[0];
        assert!(matches_any(
            "compile",
            stage.id.as_deref(),
            stage.name.as_deref()
        ));
        assert!(matches_any(
            "STAGE-1",
            stage.id.as_deref(),
            stage.name.as_deref()
        ));
        assert!(matches_any(
            " stage-1 ",
            stage.id.as_deref(),
            stage.name.as_deref()
        ));
        assert!(!matches_any(
            "lint",
            stage.id.as_deref(),
            stage.name.as_deref()
        ));
    }

    #[test]
    fn run_logs_serialize_for_json_output() {
        let value = RunLogs {
            sn: "cnb-1".into(),
            status: "success".into(),
            stages: vec![StageLog {
                pipeline: "build".into(),
                stage: "compile".into(),
                status: "success".into(),
                log: "ok\n".into(),
            }],
        };
        let json = serde_json::to_value(&value).unwrap();
        assert_eq!(json["sn"], "cnb-1");
        assert_eq!(json["stages"][0]["stage"], "compile");
        assert_eq!(json["stages"][0]["log"], "ok\n");
    }

    #[test]
    fn no_stage_hint_names_the_available_pipelines() {
        let status: BuildStatus = serde_json::from_str(
            r#"{"status":"success","pipelinesStatus":{"p":{"name":"p","stages":[{"name":"build"},{"name":"test"}]}}}"#,
        )
        .unwrap();
        let summary = summarize("cnb-1", &status);
        assert_eq!(
            no_stage_hint("cnb-1", &summary),
            "no matching stage for run cnb-1. available: p (build, test)"
        );
        assert_eq!(
            no_stage_hint("cnb-1", &RunSummary::default()),
            "run cnb-1 has not reported any pipeline yet"
        );
    }
}
