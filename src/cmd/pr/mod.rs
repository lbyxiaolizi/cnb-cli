//! Merge request commands: `cnb pr <subcommand>`.
//!
//! Mirrors `gh pr` for muscle memory: `list`, `view`, `create`, `edit`,
//! `close`, `reopen`, `ready`, `merge`, `comments`, `comment`, `review`,
//! `checks`, `diff`, `files`, `commits`, `labels`, `assignees`, `reviewers`,
//! `checkout`.
//!
//! PR numbers are read from a positional argument, falling back to the
//! `CNB_PULL_REQUEST_IID` env var CNB pipelines inject for the PR that
//! triggered the build, so `cnb pr view` works inside a pipeline the way
//! `gh` works inside GitHub Actions.

mod args;
mod checkout;
mod checks;
mod mutate;
mod query;
mod review;

use colored::Colorize;
use comfy_table::Color;

pub use self::args::{CheckoutArgs, PrArgs, PrCommand};
pub use self::checkout::run_checkout;
use crate::api::model::{Label, PullRequest, User};
use crate::context::Context;
use crate::error::Result;
use crate::output;
use crate::repo::RepoRef;

/// Env var CNB pipelines set for the merge request that triggered the build.
pub const PR_NUMBER_ENV: &str = "CNB_PULL_REQUEST_IID";

/// Ref CNB exposes for a PR head; verified against `git ls-remote`.
pub const PR_HEAD_REF: &str = "refs/pull/{number}/head";

/// Ref CNB exposes for a PR's trial-merge commit.
pub const PR_MERGE_REF: &str = "refs/pull/{number}/merge";

/// Run `cnb pr ...`.
pub async fn run(args: &PrArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        PrCommand::List(a) => query::list(a, ctx).await,
        PrCommand::View(a) => query::view(a, ctx).await,
        PrCommand::Create(a) => mutate::create(a, ctx).await,
        PrCommand::Edit(a) => mutate::edit(a, ctx).await,
        PrCommand::Close(a) => mutate::set_state(&a.out, &a.target, ctx, "closed").await,
        PrCommand::Reopen(a) => mutate::set_state(&a.out, &a.target, ctx, "open").await,
        PrCommand::Ready(a) => mutate::ready(a, ctx).await,
        PrCommand::Merge(a) => mutate::merge(a, ctx).await,
        PrCommand::Comments(a) => review::comments(a, ctx).await,
        PrCommand::Comment(a) => review::comment(a, ctx).await,
        PrCommand::Review(a) => review::review(a, ctx).await,
        PrCommand::Reviews(a) => review::reviews(a, ctx).await,
        PrCommand::Checks(a) => checks::checks(a, ctx).await,
        PrCommand::Diff(a) => checks::diff(a, ctx).await,
        PrCommand::Files(a) => checks::files(a, ctx).await,
        PrCommand::Commits(a) => checks::commits(a, ctx).await,
        PrCommand::Labels(a) => mutate::labels(a, ctx).await,
        PrCommand::Assignees(a) => mutate::assignees(a, ctx).await,
        PrCommand::Reviewers(a) => mutate::reviewers(a, ctx).await,
        PrCommand::Checkout(a) => checkout::run_checkout(a, ctx).await,
    }
}

pub(super) fn pr_url(ctx: &Context, repo: &RepoRef, number: &str) -> String {
    ctx.repo_url(repo, &format!("-/pulls/{number}"))
}

pub(super) fn clean(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub(super) fn display_number(pr: &PullRequest) -> &str {
    if pr.number.is_empty() {
        "-"
    } else {
        &pr.number
    }
}

pub(super) fn login_of(user: Option<&User>) -> &str {
    user.map_or("-", User::login)
}

pub(super) fn login_names(users: &[User]) -> String {
    users.iter().map(User::login).collect::<Vec<_>>().join(", ")
}

pub(super) fn label_names(labels: &[Label]) -> String {
    labels
        .iter()
        .map(|l| l.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn first_line(body: Option<&str>) -> &str {
    body.map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.lines().next())
        .unwrap_or("-")
}

pub(super) fn state_label(state: &str, color: bool) -> String {
    if !color {
        return state.to_string();
    }
    match output::state_color(state) {
        Color::Green => state.green().to_string(),
        Color::Magenta => state.magenta().to_string(),
        Color::Yellow => state.yellow().to_string(),
        Color::Red => state.red().to_string(),
        Color::DarkGrey => state.dimmed().to_string(),
        _ => state.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_cells_degrade_on_missing_fields() {
        let empty = PullRequest::default();
        assert_eq!(display_number(&empty), "-");
        assert_eq!(label_names(&empty.labels), "");
        assert_eq!(login_names(&empty.assignees), "");
        assert_eq!(login_of(empty.author.as_ref()), "-");
        assert_eq!(first_line(None), "-");
        assert_eq!(first_line(Some("first\nsecond")), "first");
    }

    #[test]
    fn clean_drops_blank_values() {
        assert_eq!(clean(None), None);
        assert_eq!(clean(Some("")), None);
        assert_eq!(clean(Some("   ")), None);
        assert_eq!(clean(Some(" x ")), Some("x".to_string()));
    }

    #[test]
    fn state_label_colours_only_when_enabled() {
        assert_eq!(state_label("open", false), "open");
        assert!(state_label("open", true).contains("open"));
    }

    #[test]
    fn display_state_reflects_draft_and_merged() {
        let mut pr = PullRequest {
            state: Some("open".into()),
            ..PullRequest::default()
        };
        assert_eq!(pr.display_state(), "open");
        pr.is_wip = Some(true);
        assert_eq!(pr.display_state(), "draft");
        pr.is_wip = None;
        pr.is_merged = Some(true);
        assert_eq!(pr.display_state(), "merged");
        pr.is_merged = None;
        pr.state = Some("closed".into());
        assert_eq!(pr.display_state(), "closed");
    }
}
