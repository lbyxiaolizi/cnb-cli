//! Repository management commands: `cnb repo` and `cnb label`.
//!
//! Two CNB path shapes are kept distinct: `/{repo}` addresses a repository
//! directly, while `/{slug}/-/...` addresses resources on any owner.

mod args;
mod crud;
mod git;
mod labels;
mod settings;

use serde::de::DeserializeOwned;

use self::args::{BranchCommand, ProtectionCommand, RepoCommand, TagCommand};
pub use self::args::{LabelArgs, RepoArgs};
use crate::context::Context;
use crate::error::Result;

pub async fn run(args: &RepoArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        RepoCommand::View(a) => crud::view(a, ctx).await,
        RepoCommand::Create(a) => crud::create(a, ctx).await,
        RepoCommand::Edit(a) => crud::edit(a, ctx).await,
        RepoCommand::Delete(a) => crud::delete(a, ctx).await,
        RepoCommand::List(a) => crud::list(a, ctx).await,
        RepoCommand::Clone(a) => crud::clone(a, ctx).await,
        RepoCommand::Fork(a) => crud::fork(a, ctx).await,
        RepoCommand::Branch(cmd) => match cmd {
            BranchCommand::List(a) => git::branch_list(a, ctx).await,
            BranchCommand::Create(a) => git::branch_create(a, ctx).await,
            BranchCommand::Delete(a) => git::branch_delete(a, ctx).await,
            BranchCommand::Lock(a) => git::branch_lock(a, ctx, true).await,
            BranchCommand::Unlock(a) => git::branch_lock(a, ctx, false).await,
        },
        RepoCommand::Tag(cmd) => match cmd {
            TagCommand::List(a) => git::tag_list(a, ctx).await,
            TagCommand::Create(a) => git::tag_create(a, ctx).await,
            TagCommand::Delete(a) => git::tag_delete(a, ctx).await,
        },
        RepoCommand::Commits(a) => git::commits(a, ctx).await,
        RepoCommand::Compare(a) => git::compare(a, ctx).await,
        RepoCommand::Contents(a) => git::contents(a, ctx).await,
        RepoCommand::Raw(a) => git::raw(a, ctx).await,
        RepoCommand::Download(a) => git::download(a, ctx).await,
        RepoCommand::Label(cmd) => labels::run_command(cmd, ctx).await,
        RepoCommand::Members(a) => settings::members(a, ctx).await,
        RepoCommand::Protection(cmd) => match cmd {
            ProtectionCommand::List(a) => settings::protection_list(a, ctx).await,
            ProtectionCommand::Create(a) => settings::protection_create(a, ctx).await,
            ProtectionCommand::Delete(a) => settings::protection_delete(a, ctx).await,
        },
        RepoCommand::Archive(a) => settings::archive(a, ctx).await,
        RepoCommand::Unarchive(a) => settings::unarchive(a, ctx).await,
        RepoCommand::Transfer(a) => settings::transfer(a, ctx).await,
        RepoCommand::Settings(a) => settings::settings(a, ctx).await,
    }
}

pub async fn run_label(args: &LabelArgs, ctx: &Context) -> Result<()> {
    labels::run_command(&args.command, ctx).await
}

async fn list_page<T: DeserializeOwned>(
    ctx: &Context,
    path: &str,
    query: &[(&str, String)],
    all: bool,
) -> Result<Vec<T>> {
    if all {
        return ctx.client.paginate(path, query, None).await;
    }

    ctx.client.get::<Vec<T>>(path, query).await
}

fn limit_of<T>(items: Vec<T>, limit: Option<usize>) -> Vec<T> {
    match limit {
        Some(n) => items.into_iter().take(n).collect(),
        None => items,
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
    fn optional_bools_render_for_tables() {
        assert_eq!(yes_no(Some(true)), "yes");
        assert_eq!(yes_no(Some(false)), "no");
        assert_eq!(yes_no(None), "-");
    }

    #[test]
    fn limit_is_applied_after_pagination() {
        assert_eq!(limit_of(vec![1, 2, 3, 4], Some(2)), vec![1, 2]);
        assert_eq!(limit_of(vec![1, 2, 3, 4], Some(0)), Vec::<i32>::new());
        assert_eq!(limit_of(vec![1, 2], None), vec![1, 2]);
    }
}
