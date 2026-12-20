//! Triggering `api@npc` pipeline runs and watching stage logs.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::args::NpcRunArgs;
use crate::api::model::{BuildStage, BuildStatus, StartBuild};
use crate::cmd::run::{self, StageLog};
use crate::cmd::util;
use crate::config::Config;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::repo::RepoRef;

/// Default ceiling for `cnb npc run --watch`, in seconds (2h).
const MAX_WATCH_SECS: u64 = 7200;

/// Request body for `POST /{repo}/-/npc/start` (`dto.StartNpcReq`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StartNpcReq {
    pub npc: String,
    #[serde(rename = "userPrompt")]
    pub user_prompt: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(rename = "systemPrompt", skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    #[serde(rename = "workMode", skip_serializing_if = "Option::is_none")]
    pub work_mode: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

/// Output emitted by `cnb npc run`.
#[derive(Debug, Clone, Serialize)]
pub struct NpcRunOutput {
    pub npc: String,
    pub sn: String,
    #[serde(rename = "buildLogUrl")]
    pub build_log_url: String,
    pub url: String,
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(rename = "workMode")]
    pub work_mode: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stages: Vec<StageLog>,
}

pub(super) async fn run_npc(args: &NpcRunArgs, ctx: &Context) -> Result<()> {
    let npc = normalize_npc_handle(&args.npc)?;
    let prompt = resolve_prompt(args.prompt.clone(), args.prompt_file.clone(), &ctx.cfg)?;
    let env = run::parse_env(&args.env)?;
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;

    let req = build_start_npc_req(args, npc.clone(), prompt, env);
    let start_path = ctx.repo_path(&repo, "npc/start");
    let triggered: StartBuild = ctx.client.post(&start_path, &req).await?;

    if triggered.success == Some(false) {
        return Err(Error::Api {
            status: 0,
            code: None,
            message: triggered
                .message
                .clone()
                .unwrap_or_else(|| format!("failed to start NPC {npc} in {}", repo.slug())),
            url: None,
        });
    }

    let sn = super::clean_opt(triggered.sn.as_deref()).unwrap_or_else(|| "-".to_string());
    let url = super::clean_opt(triggered.build_log_url.as_deref())
        .unwrap_or_else(|| ctx.repo_url(&repo, &format!("-/build/logs/{sn}")));

    let mut watched_status: Option<String> = None;
    let mut watched_stages: Vec<StageLog> = Vec::new();

    if args.watch && sn != "-" {
        ctx.out.note(format!(
            "Triggered {npc} run {sn} on {repo} ({url}); watching build..."
        ));
        let (final_status, stages) = watch_and_collect_logs(
            ctx,
            &repo,
            &sn,
            args.interval.clamp(1, 3600),
            args.timeout.unwrap_or(MAX_WATCH_SECS),
        )
        .await?;
        watched_status = Some(final_status);
        watched_stages = stages;
    }

    let output = NpcRunOutput {
        npc: npc.clone(),
        sn: sn.clone(),
        build_log_url: url.clone(),
        url: url.clone(),
        success: triggered.success.unwrap_or(true),
        message: super::clean_opt(triggered.message.as_deref()),
        work_mode: args.work_mode,
        status: watched_status.clone(),
        stages: watched_stages.clone(),
    };

    let target_desc = describe_target(&req);
    let fields = args.out.fields();
    let template = args.out.template.as_deref();

    util::emit(&ctx.out, &output, &fields, template, || {
        let mode_tag = if args.work_mode { " [work-mode]" } else { "" };
        if let Some(ref st) = watched_status {
            ctx.out.line(format!(
                "NPC {npc} run {sn} on {repo}{target_desc}{mode_tag} · {st}"
            ));
        } else {
            ctx.out.line(format!(
                "Triggered {npc} run {sn} on {repo}{target_desc}{mode_tag}"
            ));
        }
        if let Some(msg) = output.message.as_deref() {
            ctx.out.line(msg);
        }
        ctx.out.line(&url);

        if !watched_stages.is_empty() {
            ctx.out.blank();
            for entry in &watched_stages {
                ctx.out.line(format!(
                    "=== {} / {} ({}) ===",
                    entry.pipeline, entry.stage, entry.status
                ));
                let trimmed = entry.log.trim_end_matches('\n');
                if !trimmed.is_empty() {
                    ctx.out.line(trimmed);
                }
            }
        }
    })?;

    if args.watch
        && args.exit_status
        && let Some(st) = watched_status.as_deref()
        && st != "success"
    {
        return Err(Error::Api {
            status: 0,
            code: None,
            message: format!("NPC run {sn} finished with status {st}"),
            url: Some(url),
        });
    }

    Ok(())
}

async fn watch_and_collect_logs(
    ctx: &Context,
    repo: &RepoRef,
    sn: &str,
    interval: u64,
    budget: u64,
) -> Result<(String, Vec<StageLog>)> {
    let status_path = ctx.repo_path(repo, &format!("build/status/{sn}"));
    let start = Instant::now();
    let mut last_overall = String::new();

    let (final_status, overall) = loop {
        let current: BuildStatus = ctx.client.get(&status_path, &[]).await?;
        let norm = run::normalize_status(current.status.as_deref());
        if norm != last_overall {
            ctx.out.note(format!("{sn} · {norm}"));
            last_overall = norm.clone();
        }
        if run::is_terminal(Some(&norm)) {
            break (current, norm);
        }
        if start.elapsed().as_secs() + interval > budget {
            return Err(Error::Usage {
                message: format!(
                    "timed out after {budget}s watching NPC run {sn} (still {norm}); pass --timeout to wait longer"
                ),
            });
        }
        tokio::time::sleep(Duration::from_secs(interval)).await;
    };

    let pipelines = run::parse_pipelines(final_status.pipelines_status.as_ref());
    let mut stages = Vec::new();

    for pipeline in &pipelines {
        let p_key = super::clean_opt(pipeline.id.as_deref())
            .or_else(|| super::clean_opt(pipeline.name.as_deref()))
            .unwrap_or_default();
        if p_key.is_empty() {
            continue;
        }
        let p_display = super::clean_opt(pipeline.name.as_deref()).unwrap_or_else(|| p_key.clone());

        for stage in &pipeline.stages {
            let s_key = super::clean_opt(stage.id.as_deref())
                .or_else(|| super::clean_opt(stage.name.as_deref()))
                .unwrap_or_default();
            if s_key.is_empty() {
                continue;
            }
            let s_display =
                super::clean_opt(stage.name.as_deref()).unwrap_or_else(|| s_key.clone());
            let stage_path = ctx.repo_path(repo, &format!("build/logs/stage/{sn}/{p_key}/{s_key}"));
            let Ok(detail) = ctx.client.get::<BuildStage>(&stage_path, &[]).await else {
                continue;
            };
            let st = run::normalize_status(
                detail
                    .status
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .or(stage.status.as_deref()),
            );
            let mut log = join_stage_lines(&detail);
            if let Some(err) = super::clean_opt(detail.error.as_deref()) {
                if !log.is_empty() && !log.ends_with('\n') {
                    log.push('\n');
                }
                log.push_str(&err);
                log.push('\n');
            }
            stages.push(StageLog {
                pipeline: p_display.clone(),
                stage: s_display,
                status: st,
                log,
            });
        }
    }

    Ok((overall, stages))
}

/// Ensure `<NPC>` starts with `@` and contains a non-empty identifier.
pub fn normalize_npc_handle(raw: &str) -> Result<String> {
    let body = raw.trim().trim_start_matches('@').trim();
    if body.is_empty() {
        return Err(Error::Usage {
            message: "an NPC handle is required, e.g. `@CodeBuddy` or `@group/repo(role)`".into(),
        });
    }
    Ok(format!("@{body}"))
}

fn resolve_prompt(
    prompt: Option<String>,
    prompt_file: Option<String>,
    cfg: &Config,
) -> Result<String> {
    if let Some(body) = util::resolve_body(prompt, prompt_file, cfg, "", false)? {
        let trimmed = body.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    if let Some(stdin) = util::stdin_text()? {
        return Ok(stdin);
    }
    Err(Error::Usage {
        message: "a task prompt is required: pass `-p / --prompt <TEXT>` or `--prompt-file <FILE>`"
            .into(),
    })
}

/// Build the `POST /{repo}/-/npc/start` request body from CLI flags.
pub fn build_start_npc_req(
    args: &NpcRunArgs,
    npc: String,
    user_prompt: String,
    env: BTreeMap<String, String>,
) -> StartNpcReq {
    let sync = if args.sync {
        Some(true)
    } else if args.no_sync {
        Some(false)
    } else {
        None
    };

    StartNpcReq {
        npc,
        user_prompt,
        branch: super::clean_opt(args.branch.as_deref()),
        tag: super::clean_opt(args.tag.as_deref()),
        sha: super::clean_opt(args.sha.as_deref()),
        system_prompt: super::clean_opt(args.system_prompt.as_deref()),
        work_mode: args.work_mode.then_some(true),
        sync,
        title: super::clean_opt(args.title.as_deref()),
        env,
    }
}

fn describe_target(req: &StartNpcReq) -> String {
    if let Some(sha) = req.sha.as_deref() {
        return format!(" @ {}", super::short_sha(Some(sha)));
    }
    if let Some(tag) = req.tag.as_deref() {
        return format!(" at tag {tag}");
    }
    if let Some(branch) = req.branch.as_deref() {
        return format!(" on {branch}");
    }
    String::new()
}

fn join_stage_lines(detail: &BuildStage) -> String {
    let mut lines = Vec::with_capacity(detail.content.len());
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
    let mut out = lines.join("\n");
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::OutputArgs;

    #[test]
    fn normalize_npc_handle_prepends_at_and_rejects_empty() {
        assert_eq!(normalize_npc_handle("CodeBuddy").unwrap(), "@CodeBuddy");
        assert_eq!(normalize_npc_handle("  @CodeBuddy ").unwrap(), "@CodeBuddy");
        assert_eq!(
            normalize_npc_handle("org/repo(reviewer)").unwrap(),
            "@org/repo(reviewer)"
        );
        assert!(normalize_npc_handle("").is_err());
        assert!(normalize_npc_handle("   ").is_err());
        assert!(normalize_npc_handle("@@@").is_err());
    }

    #[test]
    fn start_npc_req_matches_swagger_camel_case_schema() {
        let args = NpcRunArgs {
            npc: "CodeBuddy".into(),
            prompt: Some("fix bug".into()),
            prompt_file: None,
            repo: None,
            branch: Some("feat/ai".into()),
            tag: None,
            sha: None,
            system_prompt: Some("strict rust".into()),
            work_mode: true,
            title: Some("AI fix".into()),
            env: vec!["RUST_BACKTRACE=1".into()],
            sync: true,
            no_sync: false,
            watch: false,
            interval: 3,
            timeout: None,
            exit_status: false,
            out: OutputArgs::default(),
        };
        let env = run::parse_env(&args.env).unwrap();
        let req = build_start_npc_req(&args, "@CodeBuddy".into(), "fix bug".into(), env);
        let val = serde_json::to_value(&req).unwrap();

        assert_eq!(val["npc"], "@CodeBuddy");
        assert_eq!(val["userPrompt"], "fix bug");
        assert_eq!(val["branch"], "feat/ai");
        assert_eq!(val["systemPrompt"], "strict rust");
        assert_eq!(val["workMode"], true);
        assert_eq!(val["sync"], true);
        assert_eq!(val["title"], "AI fix");
        assert_eq!(val["env"]["RUST_BACKTRACE"], "1");
        assert!(val.get("tag").is_none());
        assert!(val.get("sha").is_none());
    }
}
