//! User account inspection and profile update commands: `cnb user`.
//!
//! Defaults to `cnb user view` for the authenticated account when no subcommand
//! is given.

mod args;
mod keys;
mod profile;
mod social;

use serde::de::DeserializeOwned;

pub use self::args::UserArgs;
use self::args::{UserCommand, ViewArgs};
use crate::api::model::Account;
use crate::cli::OutputArgs;
use crate::context::Context;
use crate::error::{Error, Result};

pub async fn run(args: &UserArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        None => {
            let default_view = ViewArgs {
                username: None,
                out: args.out.clone(),
            };
            profile::view(&default_view, ctx).await
        }
        Some(UserCommand::View(a)) => profile::view(a, ctx).await,
        Some(UserCommand::Whoami(a)) => profile::whoami(a, ctx).await,
        Some(UserCommand::Repos(a)) => social::repos(a, ctx).await,
        Some(UserCommand::Starred(a)) => social::starred(a, ctx).await,
        Some(UserCommand::Followers(a)) => social::follow(a, ctx, "followers").await,
        Some(UserCommand::Following(a)) => social::follow(a, ctx, "following").await,
        Some(UserCommand::Groups(a)) => social::groups(a, ctx).await,
        Some(UserCommand::Activities(a)) => social::activities(a, ctx).await,
        Some(UserCommand::Calendar(a)) => social::calendar(a, ctx).await,
        Some(UserCommand::Emails(a)) => profile::emails(a, ctx).await,
        Some(UserCommand::Keys(a)) => keys::keys(a, ctx).await,
        Some(UserCommand::Edit(a)) => profile::edit(a, ctx).await,
    }
}

async fn fetch_list<T: DeserializeOwned>(
    ctx: &Context,
    path: &str,
    query: &[(&str, String)],
    out: &OutputArgs,
) -> Result<Vec<T>> {
    if out.should_paginate() {
        return ctx.client.paginate(path, query, out.limit).await;
    }

    ctx.client.get(path, query).await
}

async fn require_user(ctx: &Context, flag: Option<&str>) -> Result<String> {
    match flag.map(str::trim).filter(|s| !s.is_empty()) {
        Some(name) => Ok(name.to_string()),
        None => {
            let me: Account = ctx.client.get("/user", &[]).await?;
            if me.login() == "unknown" {
                return Err(Error::Usage {
                    message: "pass a username, or authenticate with `cnb auth login`".into(),
                });
            }
            Ok(me.login().to_string())
        }
    }
}

fn yes_no(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "yes",
        Some(false) => "no",
        None => "-",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yes_no_handles_missing_values() {
        assert_eq!(yes_no(Some(true)), "yes");
        assert_eq!(yes_no(Some(false)), "no");
        assert_eq!(yes_no(None), "-");
    }
}
