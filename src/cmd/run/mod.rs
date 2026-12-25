//! Pipeline (run) commands.
//!
//! Wraps CNB's build endpoints under `/{repo}/-/build/...`:
//!
//! * `logs` — paginated build history, wrapped in a `{data,total,timestamp}`
//!   envelope (thus `BuildLogsPage`, not a bare array)
//! * `status/{sn}` — per-pipeline status, used by `view`, `watch`, and `logs`
//! * `logs/stage/{sn}/{pipeline}/{stage}` — the actual log lines
//!
//! `cnb run watch` polls `status` until the build reaches a terminal state;
//! `cnb run logs` uses the same response to discover pipeline and stage ids,
//! then fetches each stage's content.

mod args;
mod logs;
mod query;
mod trigger;
mod watch;

use std::collections::BTreeMap;
use std::env;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use self::args::{RunArgs, RunCommand};
pub use self::logs::{LogOptions, RunLogs, StageLog, collect_run_logs, format_stage_logs};
pub use self::query::render_summary_tables;
use crate::api::model::BuildStatus;
use crate::cli::OutputArgs;
use crate::cmd::util;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::repo::RepoRef;

/// Env var CNB pipelines set to the current build serial number.
pub const BUILD_SN_ENV: &str = "CNB_BUILD_ID";

/// Env var CNB pipelines set to the branch being built; default for `cnb run rerun`.
pub const BUILD_BRANCH_ENV: &str = "CNB_BRANCH";

/// Env var CNB pipelines set to the commit being built; default for `cnb run rerun`.
pub const BUILD_SHA_ENV: &str = "CNB_COMMIT";

const TERMINAL_STATUSES: &[&str] = &[
    "success", "error", "failure", "failed", "cancel", "canceled",
];
const DEFAULT_WATCH_INTERVAL: u64 = 5;
const MAX_WATCH_SECS: u64 = 7200;

/// Run `cnb run ...`.
pub async fn run(args: &RunArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        RunCommand::List(a) => query::list(a, ctx).await,
        RunCommand::View(a) => query::view(a, ctx).await,
        RunCommand::Watch(a) => watch::watch(a, ctx).await,
        RunCommand::Logs(a) => logs::logs(a, ctx).await,
        RunCommand::Rerun(a) => trigger::rerun(a, ctx).await,
        RunCommand::Cancel(a) => trigger::cancel(a, ctx).await,
        RunCommand::Delete(a) => trigger::delete(a, ctx).await,
    }
}

/// One pipeline as reported inside a `status` response (`dto.PipelineStatus`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PipelineStatus {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
    pub stages: Vec<StageStatus>,
}

/// Stage summary nested under a [`PipelineStatus`] (`dto.Stage`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StageStatus {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
}

impl PipelineStatus {
    fn key(&self) -> String {
        entity_key(self.id.as_deref(), self.name.as_deref())
    }

    fn display_name(&self) -> &str {
        entity_display_name(self.name.as_deref(), self.id.as_deref())
    }
}

impl StageStatus {
    fn key(&self) -> String {
        entity_key(self.id.as_deref(), self.name.as_deref())
    }

    fn display_name(&self) -> &str {
        entity_display_name(self.name.as_deref(), self.id.as_deref())
    }
}

fn entity_key(id: Option<&str>, name: Option<&str>) -> String {
    match id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => id.to_string(),
        None => name.unwrap_or_default().to_string(),
    }
}

fn entity_display_name<'a>(name: Option<&'a str>, id: Option<&'a str>) -> &'a str {
    match name.map(str::trim).filter(|s| !s.is_empty()) {
        Some(n) => n,
        None => id.unwrap_or("-"),
    }
}

/// Parsed view of a `status` response
///
/// `pipelinesStatus` arrives as a JSON object keyed by pipeline name (or, in
/// some responses, as an array), so we normalize once into a vector
#[derive(Debug, Clone, Default, Serialize)]
pub struct RunSummary {
    pub sn: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    pub pipelines: Vec<PipelineStatus>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub logs: Vec<StageLog>,
}

/// Parse `KEY=VALUE` pairs from repeatable `--env` flags.
pub fn parse_env(pairs: &[String]) -> Result<BTreeMap<String, String>> {
    let mut env_vars = BTreeMap::new();
    for raw in pairs {
        let (key, value) = raw.split_once('=').ok_or_else(|| Error::Usage {
            message: format!("invalid --env {raw}: expected KEY=VALUE"),
        })?;
        let key = key.trim();
        if key.is_empty() {
            return Err(Error::Usage {
                message: format!("invalid --env {raw}: key is empty"),
            });
        }
        // Only trim keys; trailing spaces in values can be meaningful
        env_vars.insert(key.to_string(), value.to_string());
    }
    Ok(env_vars)
}

/// Return true once a build will not transition again.
pub fn is_terminal(status: Option<&str>) -> bool {
    status
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|s| TERMINAL_STATUSES.contains(&s))
}

/// Normalize wire statuses so tables and comparisons agree (`canceled` -> `cancel`, `failed` -> `error`).
pub fn normalize_status(status: Option<&str>) -> String {
    match status.map(str::trim).filter(|s| !s.is_empty()) {
        Some("canceled" | "cancelled") => "cancel".to_string(),
        Some("failed") => "error".to_string(),
        Some(other) => other.to_string(),
        None => "-".to_string(),
    }
}

/// True when a build, pipeline, stage, or check status represents failure
pub fn is_failed_status(status: Option<&str>) -> bool {
    matches!(normalize_status(status).as_str(), "error" | "failure")
}

/// True when `value` matches CNB's `cnb-<seg>-<seg>...` build serial format
pub fn is_valid_sn(value: &str) -> bool {
    let trimmed = value.trim();
    let Some(rest) = trimmed
        .get(..4)
        .filter(|prefix| prefix.eq_ignore_ascii_case("cnb-"))
        .and_then(|_| trimmed.get(4..))
    else {
        return false;
    };
    let mut parts = rest.split('-');
    let first_ok = parts
        .next()
        .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric()));
    let second_ok = parts
        .next()
        .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric()));
    first_ok
        && second_ok
        && parts.all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

const BUILD_URL_MARKERS: [&str; 3] = ["/-/build/logs/", "/-/build/", "/build/logs/"];

/// Extract a build serial number from a CNB build log URL
pub fn extract_sn_from_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    for marker in BUILD_URL_MARKERS {
        let Some((_, tail)) = trimmed.split_once(marker) else {
            continue;
        };
        let seg = tail
            .split(['/', '?', '#'])
            .next()
            .unwrap_or_default()
            .trim();
        if is_valid_sn(seg) {
            return Some(seg.to_string());
        }
    }
    None
}

/// Extract an optional repository slug and build SN from a `target_url` when it belongs to `default_host`.
///
/// Returns `None` when the URL points to a different host or contains no valid CNB build SN.
pub fn extract_repo_and_sn_from_url(
    url: &str,
    default_host: &str,
) -> Option<(Option<RepoRef>, String)> {
    let trimmed = url.trim();
    for marker in BUILD_URL_MARKERS {
        let Some((prefix, tail)) = trimmed.split_once(marker) else {
            continue;
        };
        let seg = tail
            .split(['/', '?', '#'])
            .next()
            .unwrap_or_default()
            .trim();
        if !is_valid_sn(seg) {
            continue;
        }
        let repo_path = if let Some(after_scheme) = prefix
            .strip_prefix("https://")
            .or_else(|| prefix.strip_prefix("http://"))
        {
            match after_scheme.split_once('/') {
                Some((raw_host, path)) => {
                    if !build_url_hosts_match(raw_host, default_host) {
                        return None;
                    }
                    path
                }
                None => {
                    if !build_url_hosts_match(after_scheme, default_host) {
                        return None;
                    }
                    ""
                }
            }
        } else {
            prefix
        };
        let clean = repo_path.trim_matches('/');
        let repo = if clean.is_empty() {
            None
        } else {
            let (owner, name) = clean.rsplit_once('/')?;
            if owner.is_empty() || name.is_empty() {
                return None;
            }
            Some(RepoRef::new(owner, name))
        };
        return Some((repo, seg.to_string()));
    }
    None
}

fn build_url_hosts_match(url_host: &str, default_host: &str) -> bool {
    normalize_build_host(url_host).eq_ignore_ascii_case(&normalize_build_host(default_host))
}

fn normalize_build_host(raw: &str) -> String {
    let h = crate::config::normalize_host(raw);
    let h = h.strip_prefix("api.").unwrap_or(&h);
    let h = h
        .strip_suffix(":443")
        .or_else(|| h.strip_suffix(":80"))
        .unwrap_or(h);
    h.to_string()
}

/// Flatten `pipelinesStatus` (object keyed by pipeline name, or array) into an ordered vector.
pub fn parse_pipelines(value: Option<&Value>) -> Vec<PipelineStatus> {
    let mut out = Vec::new();
    let Some(value) = value else {
        return out;
    };
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            for (key, entry) in entries {
                match serde_json::from_value::<PipelineStatus>(entry.clone()) {
                    Ok(mut p) => {
                        if p.name.is_none() || p.name.as_deref() == Some("") {
                            p.name = Some(key.clone());
                        }
                        if p.id.is_none() {
                            p.id = Some(key.clone());
                        }
                        out.push(p);
                    }
                    Err(_) => out.push(PipelineStatus {
                        id: Some(key.clone()),
                        name: Some(key.clone()),
                        ..Default::default()
                    }),
                }
            }
        }
        Value::Array(items) => {
            for entry in items {
                if let Ok(p) = serde_json::from_value::<PipelineStatus>(entry.clone()) {
                    out.push(p);
                }
            }
        }
        _ => {}
    }
    out
}

/// Format a millisecond duration compactly (`1m 03s`, `250ms`, `-`).
pub fn format_duration(ms: Option<i64>) -> String {
    let Some(ms) = ms.filter(|&v| v >= 0) else {
        return "-".to_string();
    };
    if ms < 1_000 {
        return format!("{ms}ms");
    }
    let total = ms / 1_000;
    let hours = total / 3_600;
    let minutes = (total % 3_600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        return format!("{hours}h {minutes:02}m {seconds:02}s");
    }
    if minutes > 0 {
        return format!("{minutes}m {seconds:02}s");
    }
    format!("{seconds}s")
}

pub(super) fn opt(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub(super) fn emit_value<T: Serialize>(
    ctx: &Context,
    value: &T,
    out: &OutputArgs,
    render_table: impl FnOnce(),
) -> Result<()> {
    util::emit(
        &ctx.out,
        value,
        &out.fields(),
        out.template.as_deref(),
        render_table,
    )
}

pub(super) fn resolve_sn(flag: Option<&str>) -> Result<String> {
    if let Some(raw) = opt(flag) {
        if raw.contains("/-/build/") || raw.contains("/build/logs/") {
            return extract_sn_from_url(&raw).ok_or_else(|| Error::Usage {
                message: format!("could not extract a valid build SN from \"{raw}\""),
            });
        }
        if raw.contains('/') {
            return Err(Error::Usage {
                message: format!(
                    "\"{raw}\" looks like a check context, not a build SN; pass the SN from `target_url` or run `cnb pr checks <NUMBER> --log-failed`"
                ),
            });
        }
        return Ok(raw);
    }
    if let Some(sn) = env_var(BUILD_SN_ENV) {
        return Ok(sn);
    }
    Err(Error::Usage {
        message: format!("no run specified: pass a build SN as an argument, or set {BUILD_SN_ENV}"),
    })
}

pub(super) fn env_var(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

pub fn summarize(sn: &str, status: &BuildStatus) -> RunSummary {
    RunSummary {
        sn: sn.to_string(),
        status: status.status.clone(),
        pipelines: parse_pipelines(status.pipelines_status.as_ref()),
        logs: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli;

    #[test]
    fn run_subtree_passes_clap_debug_assert() {
        let tree = cli::build();
        let run = tree
            .get_subcommands()
            .find(|c| c.get_name() == "run")
            .unwrap()
            .clone();
        run.debug_assert();
    }

    #[test]
    fn parse_env_handles_valid_and_invalid_entries() {
        let pairs = vec![
            "FOO=bar".to_string(),
            "URL=https://x/?a=1&b=2".to_string(),
            "EMPTY=".to_string(),
            " spaced = yes ".to_string(),
        ];
        let parsed = parse_env(&pairs).unwrap();
        assert_eq!(parsed["FOO"], "bar");
        assert_eq!(parsed["spaced"], " yes ");
        assert_eq!(parsed["EMPTY"], "");

        let err = parse_env(&["NOEQUALS".to_string()]).unwrap_err();
        assert!(matches!(err, Error::Usage { .. }));
        assert!(err.to_string().contains("KEY=VALUE"));

        let err = parse_env(&["=v".to_string()]).unwrap_err();
        assert!(matches!(err, Error::Usage { .. }));
    }

    #[test]
    fn terminal_and_normalized_statuses() {
        for s in [
            "success", "error", "failure", "failed", "cancel", "canceled",
        ] {
            assert!(is_terminal(Some(s)), "{s} should be terminal");
        }
        for s in ["pending", "start", "running", "waiting"] {
            assert!(!is_terminal(Some(s)), "{s} should not be terminal");
        }
        assert!(!is_terminal(None));
        assert!(!is_terminal(Some("")));

        assert_eq!(normalize_status(Some("canceled")), "cancel");
        assert_eq!(normalize_status(Some("cancelled")), "cancel");
        assert_eq!(normalize_status(Some("failed")), "error");
        assert_eq!(normalize_status(Some("success")), "success");
        assert_eq!(normalize_status(None), "-");
        assert_eq!(normalize_status(Some("  ")), "-");
    }

    #[test]
    fn pipelines_status_handles_object_array_and_name_fallback() {
        let body = r#"{
            "status": "error",
            "pipelinesStatus": {
                "zeta": {"id":"p2","status":"success","duration":100,
                         "stages":[{"id":"s1","name":"build","status":"success"}]},
                "alpha": {"id":"p1","status":"error","duration":200}
            }
        }"#;
        let status: BuildStatus = serde_json::from_str(body).unwrap();
        let summary = summarize("cnb-1", &status);
        let names: Vec<&str> = summary
            .pipelines
            .iter()
            .map(PipelineStatus::display_name)
            .collect();
        assert_eq!(names, vec!["alpha", "zeta"]);
        assert_eq!(summary.pipelines[0].id.as_deref(), Some("p1"));
        assert_eq!(summary.pipelines[1].stages[0].display_name(), "build");

        let array: BuildStatus = serde_json::from_str(
            r#"{"status":"pending","pipelinesStatus":[{"name":"p","status":"pending"}]}"#,
        )
        .unwrap();
        let summary = summarize("cnb-1", &array);
        assert_eq!(summary.pipelines.len(), 1);
        assert_eq!(summary.pipelines[0].display_name(), "p");

        let fallback: BuildStatus = serde_json::from_str(
            r#"{"pipelinesStatus":{"beta":{"status":"running","stages":[{"name":"test"}]}}}"#,
        )
        .unwrap();
        let pipeline = &summarize("cnb-1", &fallback).pipelines[0];
        assert_eq!(pipeline.key(), "beta");
        assert_eq!(pipeline.stages[0].key(), "test");
    }

    #[test]
    fn durations_render_compactly() {
        assert_eq!(format_duration(None), "-");
        assert_eq!(format_duration(Some(-1)), "-");
        assert_eq!(format_duration(Some(0)), "0ms");
        assert_eq!(format_duration(Some(250)), "250ms");
        assert_eq!(format_duration(Some(1_000)), "1s");
        assert_eq!(format_duration(Some(65_000)), "1m 05s");
        assert_eq!(format_duration(Some(3_724_000)), "1h 02m 04s");
    }

    #[test]
    fn sn_arg_wins_over_env_var() {
        assert_eq!(resolve_sn(Some("cnb-given")).unwrap(), "cnb-given");
        assert_eq!(resolve_sn(Some("  cnb-x  ")).unwrap(), "cnb-x");
        assert_eq!(
            resolve_sn(Some(
                "https://cnb.cool/acme/rocket/-/build/logs/cnb-1qa-abc"
            ))
            .unwrap(),
            "cnb-1qa-abc"
        );
        assert_eq!(
            resolve_sn(Some("https://cnb.cool/acme/rocket/build/logs/cnb-1qa-abc")).unwrap(),
            "cnb-1qa-abc"
        );
        assert!(matches!(
            resolve_sn(Some("cnb/pull_request/lint")),
            Err(Error::Usage { .. })
        ));
    }

    #[test]
    fn sn_validation_url_extraction_and_failed_status() {
        assert!(is_valid_sn("cnb-1qa-1i3f5ecau"));
        assert!(is_valid_sn("CNB-abc-123-001"));
        assert!(!is_valid_sn("cnb-onlyone"));
        assert!(!is_valid_sn("cnb/pull_request/lint"));
        assert_eq!(
            extract_sn_from_url("https://cnb.cool/a/b/-/build/logs/cnb-1qa-abc?tab=1"),
            Some("cnb-1qa-abc".into())
        );
        assert_eq!(
            extract_sn_from_url("https://cnb.cool/a/b/-/build/cnb-1qa-def#top"),
            Some("cnb-1qa-def".into())
        );
        assert_eq!(
            extract_sn_from_url("https://cnb.cool/a/b/build/logs/cnb-1qa-ghi"),
            Some("cnb-1qa-ghi".into())
        );
        assert_eq!(
            extract_sn_from_url("https://cnb.cool/a/b/-/build/logs/not-an-sn"),
            None
        );
        assert_eq!(
            extract_repo_and_sn_from_url(
                "https://cnb.cool/fork/rocket/-/build/logs/cnb-1qa-abc?tab=1",
                "cnb.cool"
            ),
            Some((Some(RepoRef::new("fork", "rocket")), "cnb-1qa-abc".into()))
        );
        assert_eq!(
            extract_repo_and_sn_from_url(
                "https://cnb.cool/org/team/rocket/build/logs/cnb-1qa-abc",
                "cnb.cool:443"
            ),
            Some((
                Some(RepoRef::new("org/team", "rocket")),
                "cnb-1qa-abc".into()
            ))
        );
        assert_eq!(
            extract_repo_and_sn_from_url(
                "https://foreign.example.com/acme/rocket/-/build/logs/cnb-1qa-abc",
                "cnb.cool"
            ),
            None
        );
        assert!(is_failed_status(Some("error")));
        assert!(is_failed_status(Some("failed")));
        assert!(is_failed_status(Some("failure")));
        assert!(!is_failed_status(Some("success")));
        assert!(!is_failed_status(Some("cancel")));
    }
}
