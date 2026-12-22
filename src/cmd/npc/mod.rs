//! `cnb npc` — trigger CNB AI NPCs, inspect NPC activity, and search NPC roles.
//!
//! Wraps CNB's NPC OpenAPI surface:
//! * `POST /{repo}/-/npc/start`                 — trigger an `api@npc` pipeline run
//! * `GET  /{repo}/-/npc-observability/prs`     — PRs created by NPCs in the repo
//! * `GET  /{repo}/-/npc-observability/commits` — git pushes triggered by NPCs
//! * `GET  /{repo}/-/npc-observability/actions` — `@NPC` invocation audit records
//! * `GET  /search/npc`                         — global semantic search over NPCs

mod args;
mod observe;
mod tasks;

pub use args::{NpcArgs, NpcCommand};

use crate::context::Context;
use crate::error::Result;

pub async fn run(args: &NpcArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        NpcCommand::Run(a) => tasks::run_npc(a, ctx).await,
        NpcCommand::Prs(a) => observe::list_prs(a, ctx).await,
        NpcCommand::Commits(a) => observe::list_commits(a, ctx).await,
        NpcCommand::Actions(a) => observe::list_actions(a, ctx).await,
        NpcCommand::Search(a) => observe::search_npc(a, ctx).await,
    }
}

pub(super) fn clean_opt(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

pub(super) fn short_sha(sha: Option<&str>) -> &str {
    match sha.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) if s.len() > 8 => &s[..s.floor_char_boundary(8)],
        Some(s) => s,
        None => "-",
    }
}
