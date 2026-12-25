//! Pipeline mutations: `rerun`, `cancel`, and `delete`.

use std::collections::BTreeMap;

use serde::Serialize;

use super::args::{CancelArgs, DeleteArgs, RerunArgs};
use super::query::fetch_run;
use super::{BUILD_BRANCH_ENV, BUILD_SHA_ENV, emit_value, env_var, opt, parse_env, resolve_sn};
use crate::api::model::StartBuild;
use crate::cmd::util;
use crate::context::Context;
use crate::error::{Error, Result};

/// Body of `POST /{repo}/-/build/start`.
///
/// `sync` is encoded as the string `"true"` in the published schema rather than
/// a JSON boolean.
#[derive(Debug, Default, Serialize)]
pub struct StartBuildBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    pub event: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync: Option<String>,
}

pub(super) async fn rerun(args: &RerunArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let env = parse_env(&args.env)?;
    let event = args.event.trim();
    if !is_api_trigger_event(event) {
        return Err(Error::Usage {
            message: format!(
                "invalid event {event}: must be api_trigger or start with api_trigger_"
            ),
        });
    }

    let mut branch = opt(args.branch.as_deref());
    let mut sha = opt(args.sha.as_deref());
    if let Some(sn) = opt(args.sn.as_deref()) {
        // Inherit ref and commit from the prior run unless explicitly overridden
        let prior = fetch_run(ctx, &repo, &sn).await?;
        if branch.is_none() {
            branch = opt(prior.source_ref.as_deref()).or_else(|| opt(prior.target_ref.as_deref()));
        }
        if sha.is_none() {
            sha = opt(prior.sha.as_deref());
        }
    }
    if branch.is_none() {
        branch = env_var(BUILD_BRANCH_ENV);
    }
    if sha.is_none() {
        sha = env_var(BUILD_SHA_ENV);
    }

    let body = StartBuildBody {
        branch,
        sha,
        tag: opt(args.tag.as_deref()),
        event: event.to_string(),
        title: opt(args.title.as_deref()),
        env,
        sync: args.sync.then(|| "true".to_string()),
    };

    let path = ctx.repo_path(&repo, "build/start");
    let result: StartBuild = ctx.client.post(&path, &body).await?;
    if result.success == Some(false) {
        return Err(Error::Api {
            status: 0,
            code: None,
            message: result
                .message
                .clone()
                .unwrap_or_else(|| format!("could not start build for {}", repo.slug())),
            url: None,
        });
    }

    let sn = util::dash(result.sn.as_deref());
    let url = match result.build_log_url.as_deref() {
        Some(u) if !u.trim().is_empty() => u.trim().to_string(),
        _ => ctx.repo_url(&repo, &format!("-/build/logs/{}", util::encode_segment(sn))),
    };
    let target = describe_target(&body);
    emit_value(ctx, &result, &args.out, || {
        ctx.out.line(format!("started run {sn} on {repo}{target}"));
        if let Some(m) = result.message.as_deref().filter(|m| !m.trim().is_empty()) {
            ctx.out.line(m.trim());
        }
        ctx.out.line(url);
    })
}

pub(super) async fn cancel(args: &CancelArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let sn = resolve_sn(args.sn.as_deref())?;
    let path = ctx.repo_path(&repo, &format!("build/stop/{}", util::encode_segment(&sn)));
    let result: StartBuild = ctx.client.post_empty(&path).await?;
    if result.success == Some(false) {
        return Err(Error::Api {
            status: 0,
            code: None,
            message: result
                .message
                .clone()
                .unwrap_or_else(|| format!("could not stop run {sn}")),
            url: None,
        });
    }
    emit_value(ctx, &result, &args.out, || {
        ctx.out.line(format!("stopped run {sn} in {repo}"));
    })
}

pub(super) async fn delete(args: &DeleteArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let sn = resolve_sn(args.sn.as_deref())?;
    util::confirm_destructive(args.yes, &format!("delete the log of run {sn} in {repo}?"))?;
    let path = ctx.repo_path(&repo, &format!("build/logs/{}", util::encode_segment(&sn)));
    ctx.client.delete_empty(&path).await?;
    let value = serde_json::json!({ "sn": sn, "deleted": true });
    emit_value(ctx, &value, &args.out, || {
        ctx.out.line(format!("deleted log of run {sn} in {repo}"));
    })
}

fn describe_target(body: &StartBuildBody) -> String {
    if let Some(tag) = body.tag.as_deref() {
        return format!(" at tag {tag}");
    }
    let mut out = String::new();
    if let Some(branch) = body.branch.as_deref() {
        out.push_str(&format!(" on {branch}"));
    }
    if let Some(sha) = body.sha.as_deref() {
        let short = &sha[..sha.floor_char_boundary(8)];
        out.push_str(&format!(" @ {short}"));
    }
    out
}

fn is_api_trigger_event(event: &str) -> bool {
    event == "api_trigger" || event.starts_with("api_trigger_")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_build_body_omits_unset_fields_and_uses_string_sync() {
        let mut body = StartBuildBody {
            branch: Some("main".into()),
            event: "api_trigger".into(),
            ..Default::default()
        };
        let value = serde_json::to_value(&body).unwrap();
        assert_eq!(value["branch"], "main");
        assert_eq!(value["event"], "api_trigger");
        assert!(value.get("sha").is_none());
        assert!(value.get("sync").is_none());

        body.sync = Some("true".into());
        assert_eq!(serde_json::to_value(&body).unwrap()["sync"], "true");
    }

    #[test]
    fn event_names_are_validated() {
        assert!(is_api_trigger_event("api_trigger"));
        assert!(is_api_trigger_event("api_trigger_deploy"));
        assert!(!is_api_trigger_event("api-trigger"));
        assert!(!is_api_trigger_event("push"));
        assert!(!is_api_trigger_event("api_triggerX"));
    }

    #[test]
    fn start_build_response_parses() {
        let body = r#"{"sn":"cnb-i5o-1ht8e12hi","message":"success","success":true,
                       "buildLogUrl":"https://cnb.cool/a/b/-/build/logs/cnb-i5o-1ht8e12hi"}"#;
        let result: StartBuild = serde_json::from_str(body).unwrap();
        assert_eq!(result.sn.as_deref(), Some("cnb-i5o-1ht8e12hi"));
        assert_eq!(result.success, Some(true));
        assert!(result.build_log_url.is_some());
    }

    #[test]
    fn describe_target_summarizes_ref_and_truncates_sha() {
        let mut body = StartBuildBody::default();
        assert_eq!(describe_target(&body), "");

        body.branch = Some("main".into());
        assert_eq!(describe_target(&body), " on main");

        body.sha = Some("abcdef1234567890".into());
        assert_eq!(describe_target(&body), " on main @ abcdef12");

        body.tag = Some("v1.0.0".into());
        assert_eq!(describe_target(&body), " at tag v1.0.0");

        let short = StartBuildBody {
            sha: Some("abc".into()),
            ..Default::default()
        };
        assert_eq!(describe_target(&short), " @ abc");
    }
}
