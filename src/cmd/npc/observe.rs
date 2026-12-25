//! NPC observability listings (`prs`, `commits`, `actions`) and semantic NPC search.

use comfy_table::{Cell, Table};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::args::{NpcActionsArgs, NpcCommitsArgs, NpcPrsArgs, NpcSearchArgs};
use crate::cli::OutputArgs;
use crate::cmd::util;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::{output, time};

const DEFAULT_OBS_LIMIT: usize = 20;
const MAX_OBS_PAGE_SIZE: usize = 100;
const MAX_OBS_PAGES: usize = 100;
/// `GET /search/npc` returns 10 by default and caps at 20.
const DEFAULT_NPC_SEARCH_TOP: i64 = 10;
const MAX_NPC_SEARCH_TOP: i64 = 20;

#[derive(Deserialize)]
struct NpcObservabilityPage<T> {
    // Explicit default avoids serde derive adding a `T: Default` bound
    #[serde(default = "Vec::new")]
    items: Vec<T>,
}

/// One row from `GET /{repo}/-/npc-observability/prs` (`dto.NpcPrRow`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NpcPrRow {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iid: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npc_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npc_slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npc_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npc_avatar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sn: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pipeline_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub create_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_time: Option<String>,
}

impl NpcPrRow {
    pub fn npc_label(&self) -> String {
        format_npc_actor(self.npc_name.as_deref(), self.npc_slug.as_deref())
    }
}

/// One row from `GET /{repo}/-/npc-observability/commits` (`dto.NpcCommitRow`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NpcCommitRow {
    #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
    pub ref_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commits_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npc_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npc_slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npc_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npc_avatar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sn: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pipeline_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub create_time: Option<String>,
}

impl NpcCommitRow {
    pub fn npc_label(&self) -> String {
        format_npc_actor(self.npc_name.as_deref(), self.npc_slug.as_deref())
    }
}

/// One row from `GET /{repo}/-/npc-observability/actions` (`dto.NpcActionRow`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NpcActionRow {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iid: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npc_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npc_slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npc_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npc_avatar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_npc_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sn: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger_user_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger_username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger_user_is_npc: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_mode: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignore_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignore_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dispatch_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub create_time: Option<String>,
}

impl NpcActionRow {
    pub fn npc_label(&self) -> String {
        format_npc_actor(self.npc_name.as_deref(), self.npc_slug.as_deref())
    }

    pub fn status_label(&self) -> &'static str {
        match self.status {
            Some(0) => "dispatched",
            Some(1) => "ignored",
            Some(2) => "failed",
            _ => "unknown",
        }
    }

    pub fn state_color_key(&self) -> &'static str {
        match self.status {
            Some(0) => "success",
            Some(1) => "skipped",
            Some(2) => "error",
            _ => "unknown",
        }
    }
}

/// One hit from `GET /search/npc` (`dto.SearchNpcRes`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NpcSearchHit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slogan: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub built_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request_created_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request_merged_count: Option<i64>,
}

pub(super) async fn list_prs(args: &NpcPrsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "npc-observability/prs");
    let state = match args.state.as_deref() {
        Some("all") | None => None,
        other => other,
    };
    let mut base = Vec::new();
    push_opt(&mut base, "state", state);
    push_common_filters(
        &mut base,
        args.npc_name.as_deref(),
        args.npc_slug.as_deref(),
        args.start_time.as_deref(),
        args.end_time.as_deref(),
    );

    let items: Vec<NpcPrRow> = fetch_observability_rows(ctx, &path, &base, &args.out).await?;
    let color = ctx.out.color();
    let fields = args.out.fields();
    let template = args.out.template.as_deref();

    util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out.note("no NPC pull requests found");
            return;
        }
        ctx.out.table(|table: &mut Table| {
            table.set_header(vec!["PR", "STATE", "NPC", "SN", "SHA", "CREATED"]);
            for row in &items {
                table.add_row(vec![
                    output::num_cell(format_pr_target(row.iid)),
                    output::state_cell(util::dash(row.state.as_deref()), color),
                    output::text_cell(row.npc_label()),
                    output::text_cell(util::dash(row.sn.as_deref())),
                    output::text_cell(super::short_sha(row.sha.as_deref())),
                    output::text_cell(time::format_relative(row.create_time.as_deref())),
                ]);
            }
        });
    })
}

pub(super) async fn list_commits(args: &NpcCommitsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "npc-observability/commits");
    let mut base = Vec::new();
    push_common_filters(
        &mut base,
        args.npc_name.as_deref(),
        args.npc_slug.as_deref(),
        args.start_time.as_deref(),
        args.end_time.as_deref(),
    );

    let items: Vec<NpcCommitRow> = fetch_observability_rows(ctx, &path, &base, &args.out).await?;
    let fields = args.out.fields();
    let template = args.out.template.as_deref();

    util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out.note("no NPC commit pushes found");
            return;
        }
        ctx.out.table(|table: &mut Table| {
            table.set_header(vec!["SHA", "REF", "COMMITS", "NPC", "SN", "CREATED"]);
            for row in &items {
                table.add_row(vec![
                    output::text_cell(super::short_sha(row.sha.as_deref())),
                    output::text_cell(util::dash(row.ref_name.as_deref())),
                    util::count_cell(row.commits_count),
                    output::text_cell(row.npc_label()),
                    output::text_cell(util::dash(row.sn.as_deref())),
                    output::text_cell(time::format_relative(row.create_time.as_deref())),
                ]);
            }
        });
    })
}

pub(super) async fn list_actions(args: &NpcActionsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "npc-observability/actions");
    let mut base = Vec::new();
    push_opt(&mut base, "event", args.event.as_deref());
    push_opt(&mut base, "trigger_username", args.trigger_user.as_deref());
    push_common_filters(
        &mut base,
        args.npc_name.as_deref(),
        args.npc_slug.as_deref(),
        args.start_time.as_deref(),
        args.end_time.as_deref(),
    );

    let items: Vec<NpcActionRow> = fetch_observability_rows(ctx, &path, &base, &args.out).await?;
    let color = ctx.out.color();
    let fields = args.out.fields();
    let template = args.out.template.as_deref();

    util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out.note("no NPC invocation records found");
            return;
        }
        ctx.out.table(|table: &mut Table| {
            table.set_header(vec![
                "STATUS", "NPC", "EVENT", "TARGET", "TRIGGER", "SN", "CREATED",
            ]);
            for row in &items {
                let mut status_cell = Cell::new(row.status_label());
                if color {
                    status_cell = status_cell.fg(output::state_color(row.state_color_key()));
                }
                table.add_row(vec![
                    status_cell,
                    output::text_cell(row.npc_label()),
                    output::text_cell(util::dash(row.event.as_deref())),
                    output::num_cell(format_pr_target(row.iid)),
                    output::text_cell(util::dash(row.trigger_username.as_deref())),
                    output::text_cell(util::dash(row.sn.as_deref())),
                    output::text_cell(time::format_relative(row.create_time.as_deref())),
                ]);
            }
        });
    })
}

pub(super) async fn search_npc(args: &NpcSearchArgs, ctx: &Context) -> Result<()> {
    let key = args.query.trim();
    if key.is_empty() {
        return Err(Error::Usage {
            message: "a search query is required: cnb npc search <QUERY>".into(),
        });
    }
    let top = resolve_top_n(
        args.top,
        args.out.limit,
        DEFAULT_NPC_SEARCH_TOP,
        MAX_NPC_SEARCH_TOP,
    );
    let query = vec![("key", key.to_string()), ("top_n", top.to_string())];
    let items: Vec<NpcSearchHit> = ctx.client.get("/search/npc", &query).await?;

    let fields = args.out.fields();
    let template = args.out.template.as_deref();

    util::emit(&ctx.out, &items, &fields, template, || {
        if items.is_empty() {
            ctx.out.note(format!("no NPCs matched {key:?}"));
            return;
        }
        ctx.out.table(|table: &mut Table| {
            table.set_header(vec!["NPC", "REPO", "SCORE", "BUILDS", "PRS", "SLOGAN"]);
            for item in &items {
                let score = item
                    .score
                    .map(|v| format!("{v:.4}"))
                    .unwrap_or_else(|| "-".into());
                table.add_row(vec![
                    output::text_cell(format_npc_actor(item.name.as_deref(), None)),
                    output::text_cell(util::dash(item.slug.as_deref())),
                    output::num_cell(score),
                    util::count_cell(item.built_count),
                    util::count_cell(item.pull_request_created_count),
                    output::text_cell(util::dash(item.slogan.as_deref())),
                ]);
            }
        });
    })
}

async fn fetch_observability_rows<T: DeserializeOwned>(
    ctx: &Context,
    path: &str,
    base: &[(&'static str, String)],
    out_args: &OutputArgs,
) -> Result<Vec<T>> {
    let walk = out_args.should_paginate();
    let unlimited = out_args.paginate && out_args.limit.is_none();
    let limit = out_args.limit.unwrap_or(DEFAULT_OBS_LIMIT).max(1);
    let page_size = if walk {
        MAX_OBS_PAGE_SIZE
    } else {
        limit.min(MAX_OBS_PAGE_SIZE)
    };

    let mut rows = Vec::new();
    let mut page = 1usize;

    loop {
        let mut q = base.to_vec();
        q.push(("page", page.to_string()));
        q.push(("page_size", page_size.to_string()));
        let raw: Value = ctx.client.get(path, &q).await?;
        let batch: Vec<T> = decode_observability_page(raw, path)?;
        let got = batch.len();
        rows.extend(batch);

        if !walk {
            rows.truncate(limit);
            break;
        }
        if !unlimited && rows.len() >= limit {
            rows.truncate(limit);
            break;
        }
        if got < page_size || page >= MAX_OBS_PAGES {
            break;
        }
        page += 1;
    }

    Ok(rows)
}

fn decode_observability_page<T: DeserializeOwned>(value: Value, what: &str) -> Result<Vec<T>> {
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(_) => serde_json::from_value(value).map_err(|e| Error::Decode {
            what: what.to_string(),
            message: e.to_string(),
        }),
        Value::Object(_) => {
            let env: NpcObservabilityPage<T> =
                serde_json::from_value(value).map_err(|e| Error::Decode {
                    what: what.to_string(),
                    message: e.to_string(),
                })?;
            Ok(env.items)
        }
        other => Err(Error::Decode {
            what: what.to_string(),
            message: format!("expected JSON object or array, got {other}"),
        }),
    }
}

fn format_npc_actor(name: Option<&str>, slug: Option<&str>) -> String {
    match (super::clean_opt(name), super::clean_opt(slug)) {
        (Some(name), Some(slug)) => format!("@{slug}({})", name.trim_start_matches('@')),
        (Some(name), None) => {
            if name.starts_with('@') {
                name
            } else {
                format!("@{name}")
            }
        }
        (None, Some(slug)) => format!("@{slug}"),
        (None, None) => "-".to_string(),
    }
}

fn format_pr_target(iid: Option<i64>) -> String {
    match iid {
        Some(n) if n > 0 => format!("#{n}"),
        _ => "-".to_string(),
    }
}

fn push_common_filters(
    pairs: &mut Vec<(&'static str, String)>,
    npc_name: Option<&str>,
    npc_slug: Option<&str>,
    start_time: Option<&str>,
    end_time: Option<&str>,
) {
    push_opt(pairs, "npc_name", npc_name);
    push_opt(pairs, "npc_slug", npc_slug);
    push_opt(pairs, "start_time", start_time);
    push_opt(pairs, "end_time", end_time);
}

fn push_opt(pairs: &mut Vec<(&'static str, String)>, key: &'static str, val: Option<&str>) {
    if let Some(v) = super::clean_opt(val) {
        pairs.push((key, v));
    }
}

fn resolve_top_n(top: Option<i64>, limit: Option<usize>, default: i64, max: i64) -> i64 {
    match top.filter(|&n| n > 0).or(limit.map(|n| n as i64)) {
        Some(n) => n.clamp(1, max),
        None => default.min(max),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn observability_decoders_handle_paged_envelopes_and_arrays() {
        let pr_json = json!({
            "page": 1,
            "page_size": 20,
            "total": 1,
            "items": [{
                "iid": 18,
                "state": "merged",
                "npc_name": "CodeBuddy",
                "npc_slug": "cnb/codebuddy",
                "sn": "cnb-npc-123",
                "sha": "abcdef1234567890",
                "create_time": "2026-08-28T10:00:00Z"
            }]
        });
        let prs: Vec<NpcPrRow> = decode_observability_page(pr_json, "prs").unwrap();
        assert_eq!(prs.len(), 1);
        assert_eq!(prs[0].iid, Some(18));
        assert_eq!(prs[0].npc_label(), "@cnb/codebuddy(CodeBuddy)");

        let commits_json = json!({
            "items": [{
                "ref": "refs/heads/npc-fix",
                "sha": "1234567890abcdef",
                "commits_count": 2,
                "npc_name": "CodeBuddy"
            }]
        });
        let commits: Vec<NpcCommitRow> =
            decode_observability_page(commits_json, "commits").unwrap();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].ref_name.as_deref(), Some("refs/heads/npc-fix"));
        assert_eq!(commits[0].npc_label(), "@CodeBuddy");

        let actions_json = json!([
            {"status": 0, "event": "issue.comment@npc", "iid": 5, "trigger_username": "alice"},
            {"status": 1, "ignore_reason": "disabled"},
            {"status": 2, "dispatch_error": "quota"}
        ]);
        let actions: Vec<NpcActionRow> =
            decode_observability_page(actions_json, "actions").unwrap();
        assert_eq!(actions[0].status_label(), "dispatched");
        assert_eq!(actions[1].status_label(), "ignored");
        assert_eq!(actions[2].status_label(), "failed");
    }

    #[test]
    fn resolve_top_n_clamps_to_twenty() {
        assert_eq!(resolve_top_n(None, None, 10, 20), 10);
        assert_eq!(resolve_top_n(Some(50), None, 10, 20), 20);
        assert_eq!(resolve_top_n(None, Some(15), 10, 20), 15);
        assert_eq!(resolve_top_n(Some(0), Some(7), 10, 20), 7);
    }
}
