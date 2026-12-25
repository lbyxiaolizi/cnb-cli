//! Issue commands: `cnb issue <subcommand>`.
//!
//! Mirrors `gh issue` for muscle memory: `list`, `view`, `create`, `edit`,
//! `close`, `reopen`, `comment`, `comments`, `labels`, `assignees`, `status`.
//!
//! Issue numbers are read from a positional argument, falling back to the
//! `CNB_ISSUE_NUMBER` env var CNB pipelines inject, so `cnb issue view`
//! works inside a pipeline the way `gh` works inside GitHub Actions.

mod args;
mod comments;
mod mutate;
mod query;

use colored::Colorize;
use comfy_table::Color;

pub use self::args::{IssueArgs, IssueCommand};
use crate::api::model::{Label, User};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output;
use crate::repo::RepoRef;

/// Env var CNB pipelines set for the issue that triggered the build.
pub const ISSUE_NUMBER_ENV: &str = "CNB_ISSUE_NUMBER";

/// Run `cnb issue ...`.
pub async fn run(args: &IssueArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        IssueCommand::List(a) => query::list(a, ctx).await,
        IssueCommand::View(a) => query::view(a, ctx).await,
        IssueCommand::Create(a) => mutate::create(a, ctx).await,
        IssueCommand::Edit(a) => mutate::edit(a, ctx).await,
        IssueCommand::Close(a) => mutate::set_state(&a.state, ctx, false, &a.reason).await,
        IssueCommand::Reopen(a) => mutate::set_state(a, ctx, true, "").await,
        IssueCommand::Comments(a) => comments::comments(a, ctx).await,
        IssueCommand::Comment(a) => comments::comment(a, ctx).await,
        IssueCommand::Labels(a) => mutate::labels(a, ctx).await,
        IssueCommand::Assignees(a) => mutate::assignees(a, ctx).await,
        IssueCommand::Status(a) => query::status(a, ctx).await,
    }
}

pub(super) fn issue_url(ctx: &Context, repo: &RepoRef, number: &str) -> String {
    ctx.repo_url(repo, &format!("-/issues/{number}"))
}

pub(super) fn label_names(labels: &[Label]) -> String {
    if labels.is_empty() {
        return "-".to_string();
    }
    labels
        .iter()
        .map(|l| l.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn login_names(users: &[User]) -> String {
    if users.is_empty() {
        return "-".to_string();
    }
    users.iter().map(User::login).collect::<Vec<_>>().join(", ")
}

pub(super) fn parse_priority(input: &str) -> Option<&'static str> {
    match input.trim().to_uppercase().as_str() {
        "-2P" => Some("-2P"),
        "-1P" => Some("-1P"),
        "P0" | "0" => Some("P0"),
        "P1" | "1" => Some("P1"),
        "P2" | "2" => Some("P2"),
        "P3" | "3" => Some("P3"),
        _ => None,
    }
}

pub(super) fn validate_priority(raw: Option<&str>) -> Result<Option<String>> {
    match raw {
        Some(p) => parse_priority(p)
            .map(|canonical| Some(canonical.to_string()))
            .ok_or_else(|| Error::Usage {
                message: format!("invalid --priority {p}: expected -2P, -1P, P0, P1, P2, or P3"),
            }),
        None => Ok(None),
    }
}

pub(super) fn validate_dates(pairs: &[(&str, Option<&str>)]) -> Result<()> {
    for &(flag, value) in pairs {
        if let Some(value) = value
            && !is_date(value)
        {
            return Err(Error::Usage {
                message: format!("invalid {flag} {value}: expected YYYY-MM-DD"),
            });
        }
    }
    Ok(())
}

// Cheap shape check to fail fast on obvious typos; the server validates calendar dates
pub(super) fn is_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| matches!(i, 4 | 7) || b.is_ascii_digit())
}

pub(super) fn state_label(state: Option<&str>, color: bool) -> String {
    let state = state.unwrap_or("unknown");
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
    fn priority_and_date_validation() {
        assert_eq!(parse_priority("p1"), Some("P1"));
        assert_eq!(parse_priority(" -2P "), Some("-2P"));
        assert_eq!(parse_priority("1"), Some("P1"));
        assert_eq!(parse_priority("P9"), None);
        assert_eq!(parse_priority(""), None);

        assert!(validate_priority(Some("p0")).unwrap().as_deref() == Some("P0"));
        assert!(matches!(
            validate_priority(Some("P9")),
            Err(Error::Usage { .. })
        ));

        assert!(is_date("2026-08-28"));
        assert!(!is_date("2026-8-28"));
        assert!(!is_date("2026-08-28T00:00:00Z"));
        assert!(!is_date(""));
    }

    #[test]
    fn state_label_matches_table_coloring() {
        assert_eq!(state_label(Some("open"), false), "open");
        assert_eq!(state_label(None, false), "unknown");
        assert!(state_label(Some("closed"), true).contains("closed"));
    }

    #[test]
    fn issue_urls_follow_repo_layout() {
        use std::path::PathBuf;

        use crate::api::client::Client;
        use crate::auth::Auth;
        use crate::config::Config;
        use crate::output::{Format, Output};

        let ctx = Context {
            cfg: Config {
                host: "cnb.cool".into(),
                ..Config::default()
            },
            out: Output::new(Format::Table, false, None),
            client: Client::new("https://api.cnb.cool", None, false).unwrap(),
            auth: Auth::new(Config::default(), false),
            cwd: PathBuf::from("."),
            debug: false,
            repo_override: None,
        };
        let repo = RepoRef::new("acme", "rocket");
        assert_eq!(
            issue_url(&ctx, &repo, "42"),
            "https://cnb.cool/acme/rocket/-/issues/42"
        );
    }
}
