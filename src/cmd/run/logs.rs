//! Pipeline stage log fetching and rendering (`cnb run logs`).

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rustc_hash::FxHashMap;
use serde::Serialize;
use serde_json::Value;

use super::args::LogsArgs;
use super::watch::wait_for_terminal;
use super::{
    RunSummary, format_duration, is_failed_status, normalize_status, opt, resolve_sn, summarize,
};
use crate::api::model::{BuildStage, BuildStatus};
use crate::cmd::util;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::repo::RepoRef;

/// One stage's log, as assembled for `cnb run logs`
#[derive(Debug, Clone, Serialize)]
pub struct StageLog {
    pub pipeline: String,
    pub stage: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
    pub log: String,
}

/// Options controlling stage selection, fallback fetching, and log trimming
#[derive(Debug, Clone, Default)]
pub struct LogOptions<'a> {
    pub pipeline: Option<&'a str>,
    pub stage: Option<&'a str>,
    pub failed_only: bool,
    pub tail: Option<usize>,
    pub allow_fallback: bool,
    pub ignore_missing_stages: bool,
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

    let status_path = ctx.repo_path(
        &repo,
        &format!("build/status/{}", util::encode_segment(&sn)),
    );
    let status: BuildStatus = ctx.client.get(&status_path, &[]).await?;
    let summary = summarize(&sn, &status);

    let wanted_pipeline = opt(args.pipeline.as_deref());
    let wanted_stage = opt(args.stage.as_deref());
    let stages = collect_run_logs(
        ctx,
        &repo,
        &sn,
        &summary,
        &LogOptions {
            pipeline: wanted_pipeline.as_deref(),
            stage: wanted_stage.as_deref(),
            failed_only: args.failed,
            tail: args.tail,
            allow_fallback: true,
            ignore_missing_stages: false,
        },
    )
    .await?;

    let fields = args.out.fields();
    let template = args.out.template.as_deref();
    let structured = template.is_some() || ctx.out.is_json() || ctx.out.jq().is_some();

    if stages.is_empty() {
        if !args.failed {
            return Err(Error::Usage {
                message: no_stage_hint(&sn, &summary),
            });
        }
        if !structured {
            ctx.out.note(format!(
                "no failed stages for run {sn} (status: {})",
                normalize_status(summary.status.as_deref())
            ));
            return Ok(());
        }
    }

    if structured {
        let value = RunLogs {
            sn,
            status: normalize_status(summary.status.as_deref()),
            stages,
        };
        return util::emit(&ctx.out, &value, &fields, template, || {});
    }

    util::page_text(&ctx.out, &format_stage_logs(&stages))
}

/// Fetch matched stage logs, falling back to full pipeline logs when enabled
pub async fn collect_run_logs(
    ctx: &Context,
    repo: &RepoRef,
    sn: &str,
    summary: &RunSummary,
    opts: &LogOptions<'_>,
) -> Result<Vec<StageLog>> {
    let mut fallback_cache: FxHashMap<String, Option<String>> = FxHashMap::default();
    let mut stages = Vec::new();
    let enc_sn = util::encode_segment(sn);

    for pipeline in &summary.pipelines {
        if let Some(want) = opts.pipeline
            && !matches_any(want, pipeline.id.as_deref(), pipeline.name.as_deref())
        {
            continue;
        }
        let pipeline_key = pipeline.key();
        if pipeline_key.is_empty() {
            continue;
        }
        let enc_pipeline = util::encode_segment(&pipeline_key);

        let mut matched_in_pipeline = false;
        let mut any_non_empty_stage = false;
        let mut pipeline_stages = Vec::new();
        let mut first_stage_err: Option<Error> = None;

        for stage in &pipeline.stages {
            if let Some(want) = opts.stage
                && !matches_any(want, stage.id.as_deref(), stage.name.as_deref())
            {
                continue;
            }
            if opts.failed_only && !is_failed_status(stage.status.as_deref()) {
                continue;
            }
            let stage_key = stage.key();
            if stage_key.is_empty() {
                continue;
            }
            matched_in_pipeline = true;

            let enc_stage = util::encode_segment(&stage_key);
            let path = ctx.repo_path(
                repo,
                &format!("build/logs/stage/{enc_sn}/{enc_pipeline}/{enc_stage}"),
            );
            match ctx.client.get::<BuildStage>(&path, &[]).await {
                Ok(detail) => {
                    let status = normalize_status(
                        detail
                            .status
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .or(stage.status.as_deref()),
                    );
                    let mut log = stage_content(&detail);
                    if let Some(err) = detail.error.as_deref().filter(|e| !e.trim().is_empty()) {
                        let err_trimmed = err.trim_end();
                        if !log.contains(err_trimmed) {
                            if !log.is_empty() && !log.ends_with('\n') {
                                log.push('\n');
                            }
                            log.push_str(err_trimmed);
                            log.push('\n');
                        }
                    }
                    if !log.trim().is_empty() {
                        any_non_empty_stage = true;
                    }
                    pipeline_stages.push(StageLog {
                        pipeline: pipeline.display_name().to_string(),
                        stage: stage.display_name().to_string(),
                        status,
                        duration: detail.duration.or(stage.duration),
                        log: tail_lines(&log, opts.tail),
                    });
                }
                Err(err) => {
                    if first_stage_err.is_none() {
                        first_stage_err = Some(err);
                    }
                }
            }
        }

        if any_non_empty_stage {
            if let Some(err) = first_stage_err
                && !opts.ignore_missing_stages
            {
                return Err(err);
            }
            stages.extend(pipeline_stages);
            continue;
        }

        let can_fallback = opts.allow_fallback
            && opts.stage.is_none()
            && (matched_in_pipeline
                || (!opts.failed_only && pipeline.stages.is_empty())
                || (opts.failed_only && is_failed_status(pipeline.status.as_deref())));

        if can_fallback
            && let Some(full) =
                fetch_pipeline_fallback(ctx, repo, &pipeline_key, &mut fallback_cache).await
        {
            stages.push(StageLog {
                pipeline: pipeline.display_name().to_string(),
                stage: "(pipeline)".to_string(),
                status: normalize_status(pipeline.status.as_deref()),
                duration: pipeline.duration,
                log: tail_lines(&full, opts.tail),
            });
            continue;
        }

        if let Some(err) = first_stage_err {
            if !opts.ignore_missing_stages {
                return Err(err);
            }
        } else {
            stages.extend(pipeline_stages);
        }
    }

    Ok(stages)
}

async fn fetch_pipeline_fallback(
    ctx: &Context,
    repo: &RepoRef,
    pipeline_key: &str,
    cache: &mut FxHashMap<String, Option<String>>,
) -> Option<String> {
    if let Some(cached) = cache.get(pipeline_key) {
        return cached.clone();
    }
    let enc_key = util::encode_segment(pipeline_key);
    let candidates = [
        ctx.repo_path(repo, &format!("build/runner/download/log/{enc_key}")),
        ctx.repo_path(repo, &format!("build/logs/{enc_key}")),
    ];
    let mut fetched = None;
    for path in candidates {
        if let Ok(raw) = ctx.client.get_text(&path, &[]).await {
            let decoded = decode_full_pipeline_log(&raw);
            if !decoded.trim().is_empty() {
                fetched = Some(decoded);
                break;
            }
        }
    }
    cache.insert(pipeline_key.to_string(), fetched.clone());
    fetched
}

/// Decode CNB's full pipeline log payload, unwrapping Base64 `data` envelopes when present
pub fn decode_full_pipeline_log(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let decoded = match serde_json::from_str::<Value>(trimmed) {
        Ok(Value::Null) => String::new(),
        Ok(Value::String(s)) => decode_base64_or_raw(&s),
        Ok(Value::Array(items)) => {
            let lines: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
            if lines.is_empty() {
                String::new()
            } else {
                lines.join("\n")
            }
        }
        Ok(Value::Object(map)) => {
            let candidate = map.get("data").and_then(Value::as_str).or_else(|| {
                map.get("data")
                    .and_then(|d| d.get("data"))
                    .and_then(Value::as_str)
            });
            match candidate {
                Some(b64) => decode_base64_or_raw(b64),
                None => String::new(),
            }
        }
        Ok(Value::Bool(_) | Value::Number(_)) | Err(_) => raw.to_string(),
    };
    ensure_trailing_newline(decoded)
}

fn decode_base64_or_raw(input: &str) -> String {
    let compact: String = input.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if compact.is_empty() {
        return String::new();
    }
    if !compact.len().is_multiple_of(4) {
        return input.to_string();
    }
    let Ok(bytes) = STANDARD.decode(&compact) else {
        return input.to_string();
    };
    let Ok(decoded) = String::from_utf8(bytes) else {
        return input.to_string();
    };
    if !is_plausible_decoded_log(&decoded) {
        return input.to_string();
    }
    if compact.len() == 4 && !compact.ends_with('=') && !decoded.contains('\n') {
        return input.to_string();
    }
    decoded
}

fn is_plausible_decoded_log(text: &str) -> bool {
    !text.is_empty()
        && !text.chars().any(|c| {
            let code = c as u32;
            code == 0 || code == 0x7f || (code < 0x20 && !matches!(c, '\n' | '\r' | '\t' | '\x1b'))
        })
}

/// Keep at most the last `max_lines` lines, noting how many earlier lines were omitted
pub fn tail_lines(text: &str, max_lines: Option<usize>) -> String {
    let Some(limit) = max_lines else {
        return text.to_string();
    };
    if limit == 0 {
        return String::new();
    }
    let body = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text);
    if body.is_empty() {
        return text.to_string();
    }
    let Some((split_idx, _)) = body.rmatch_indices('\n').nth(limit - 1) else {
        return text.to_string();
    };
    let omitted = 1 + body[..split_idx].bytes().filter(|&b| b == b'\n').count();
    let tail = &body[split_idx + 1..];
    if tail.contains('\r') {
        format!(
            "... (omitted {omitted} earlier lines)\n{}\n",
            tail.replace("\r\n", "\n")
        )
    } else {
        format!("... (omitted {omitted} earlier lines)\n{tail}\n")
    }
}

/// Format collected stage logs for human display
pub fn format_stage_logs(stages: &[StageLog]) -> String {
    let mut text = String::new();
    for entry in stages {
        if !text.is_empty() {
            text.push('\n');
        }
        let duration = entry
            .duration
            .map(|ms| format!(" · {}", format_duration(Some(ms))))
            .unwrap_or_default();
        text.push_str(&format!(
            "=== {} / {} ({}{duration}) ===\n",
            entry.pipeline, entry.stage, entry.status
        ));
        text.push_str(&entry.log);
        if !text.ends_with('\n') {
            text.push('\n');
        }
    }
    text.trim_end().to_string()
}

fn ensure_trailing_newline(mut text: String) -> String {
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text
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
                duration: Some(1200),
                log: "ok\n".into(),
            }],
        };
        let json = serde_json::to_value(&value).unwrap();
        assert_eq!(json["sn"], "cnb-1");
        assert_eq!(json["stages"][0]["stage"], "compile");
        assert_eq!(json["stages"][0]["duration"], 1200);
        assert_eq!(json["stages"][0]["log"], "ok\n");
    }

    #[test]
    fn decode_full_pipeline_log_handles_base64_envelopes_and_plaintext() {
        let encoded = STANDARD.encode("fallback line 1\nfallback line 2");
        assert_eq!(
            decode_full_pipeline_log(&format!(r#"{{"data":"{encoded}"}}"#)),
            "fallback line 1\nfallback line 2\n"
        );
        assert_eq!(
            decode_full_pipeline_log(&format!(r#"{{"data":{{"data":"{encoded}"}}}}"#)),
            "fallback line 1\nfallback line 2\n"
        );
        let utf8_encoded = STANDARD.encode("🚀 编译失败: 找不到标识符\n第 2 行\n");
        assert_eq!(
            decode_full_pipeline_log(&format!(r#"{{"data":"{utf8_encoded}"}}"#)),
            "🚀 编译失败: 找不到标识符\n第 2 行\n"
        );
        assert_eq!(
            decode_full_pipeline_log(r#"{"data":"plain raw"}"#),
            "plain raw\n"
        );
        assert_eq!(decode_full_pipeline_log(r#"{"data":"ok"}"#), "ok\n");
        for token in [
            "DEAD", "CAFE", "BEEF", "FEED", "AAAA\n", "0004", "0404", "PASS",
        ] {
            let payload = serde_json::json!({ "data": token }).to_string();
            assert_eq!(
                decode_full_pipeline_log(&payload),
                format!("{}\n", token.trim_end_matches('\n')),
                "plaintext token {token:?} must not be corrupted by false-positive base64 decode"
            );
        }
        assert_eq!(decode_full_pipeline_log(r#"{"data":null}"#), "");
        assert_eq!(
            decode_full_pipeline_log(r#"{"code":404,"errmsg":"not found"}"#),
            ""
        );
        assert_eq!(decode_full_pipeline_log("raw text"), "raw text\n");
        assert_eq!(decode_full_pipeline_log("null"), "");
        assert_eq!(decode_full_pipeline_log("   "), "");
    }

    #[test]
    fn tail_lines_trims_excess_lines() {
        let text = "l1\nl2\nl3\nl4\n";
        assert_eq!(tail_lines(text, None), text);
        assert_eq!(tail_lines(text, Some(10)), text);
        assert_eq!(tail_lines(text, Some(4)), text);
        assert_eq!(tail_lines(text, Some(0)), "");
        assert_eq!(
            tail_lines(text, Some(2)),
            "... (omitted 2 earlier lines)\nl3\nl4\n"
        );

        let utf8 = "🦀 第一行\n🚀 第二行\n🔥 第三行";
        assert_eq!(
            tail_lines(utf8, Some(2)),
            "... (omitted 1 earlier lines)\n🚀 第二行\n🔥 第三行\n"
        );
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
