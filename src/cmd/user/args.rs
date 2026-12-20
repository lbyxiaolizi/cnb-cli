use clap::{Args, Subcommand};

use crate::cli::OutputArgs;

#[derive(Debug, Args)]
pub struct UserArgs {
    #[command(subcommand)]
    pub command: Option<UserCommand>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Subcommand)]
pub enum UserCommand {
    /// Show information about a user
    View(ViewArgs),

    /// Print the login name of the authenticated user
    Whoami(WhoamiArgs),

    /// List repositories owned by a user
    Repos(ReposArgs),

    /// List repositories a user has starred
    Starred(StarredArgs),

    /// List followers of a user
    Followers(FollowArgs),

    /// List users a user follows
    Following(FollowArgs),

    /// List organizations a user belongs to
    Groups(GroupsArgs),

    /// Show a user's activity for a day
    Activities(ActivitiesArgs),

    /// Show a user's contribution calendar for a year
    Calendar(CalendarArgs),

    /// List the authenticated user's email addresses
    Emails(EmailsArgs),

    /// List the authenticated user's GPG keys
    Keys(KeysArgs),

    /// Update the authenticated user's profile
    Edit(EditArgs),
}

#[derive(Debug, Args)]
pub struct ViewArgs {
    /// Username to inspect (defaults to the authenticated user)
    pub username: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct WhoamiArgs {}

#[derive(Debug, Args)]
pub struct ReposArgs {
    /// Username to list repositories for (defaults to the authenticated user)
    pub username: Option<String>,

    /// Search repositories by name
    #[arg(long, value_name = "TEXT")]
    pub search: Option<String>,

    /// Filter by the user's role on the repository
    #[arg(long, value_name = "ROLE")]
    pub role: Option<String>,

    /// Sort field
    #[arg(long, value_name = "FIELD")]
    pub order_by: Option<String>,

    /// Sort descending
    #[arg(long)]
    pub desc: bool,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct StarredArgs {
    /// Username to list starred repositories for (defaults to the authenticated user)
    pub username: Option<String>,

    /// Search repositories by name
    #[arg(long, value_name = "TEXT")]
    pub search: Option<String>,

    /// Sort field
    #[arg(long, value_name = "FIELD")]
    pub order_by: Option<String>,

    /// Sort descending
    #[arg(long)]
    pub desc: bool,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct FollowArgs {
    /// Username to inspect (defaults to the authenticated user)
    pub username: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct GroupsArgs {
    /// Username to list organizations for (defaults to the authenticated user)
    pub username: Option<String>,

    /// Search organizations by name
    #[arg(long, value_name = "TEXT")]
    pub search: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct ActivitiesArgs {
    /// Username to inspect (defaults to the authenticated user)
    pub username: Option<String>,

    /// Day to show activity for, `YYYY-MM-DD` (defaults to today)
    #[arg(long, value_name = "DATE")]
    pub date: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct CalendarArgs {
    /// Username to inspect (defaults to the authenticated user)
    pub username: Option<String>,

    /// Year to show, `YYYY` (defaults to the current year)
    #[arg(long, value_name = "YEAR")]
    pub year: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct EmailsArgs {
    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct KeysArgs {
    /// Filter keys by keyword
    #[arg(long, value_name = "TEXT")]
    pub keyword: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct EditArgs {
    /// New nickname
    #[arg(long, value_name = "TEXT")]
    pub nickname: Option<String>,

    /// New personal bio
    #[arg(long, value_name = "TEXT")]
    pub bio: Option<String>,

    /// New company
    #[arg(long, value_name = "TEXT")]
    pub company: Option<String>,

    /// New location
    #[arg(long, value_name = "TEXT", conflicts_with = "address")]
    pub location: Option<String>,

    /// New address
    #[arg(long, value_name = "TEXT")]
    pub address: Option<String>,

    /// New personal site
    #[arg(long, value_name = "URL")]
    pub site: Option<String>,

    /// New WeChat official account
    #[arg(long, value_name = "TEXT")]
    pub wechat_mp: Option<String>,

    /// New WeChat official account QR code
    #[arg(long, value_name = "URL")]
    pub wechat_mp_qrcode: Option<String>,
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[derive(Debug, Parser)]
    struct CommandWrapper {
        #[command(subcommand)]
        cmd: UserCommand,
    }

    #[derive(Debug, Parser)]
    struct BareWrapper {
        #[command(flatten)]
        args: UserArgs,
    }

    #[test]
    fn cli_accepts_user_subcommands() {
        let w = CommandWrapper::try_parse_from(["user", "view"]).unwrap();
        assert!(matches!(w.cmd, UserCommand::View(_)));

        let w = CommandWrapper::try_parse_from(["user", "view", "alice", "--json", "username"])
            .unwrap();
        let UserCommand::View(a) = w.cmd else {
            panic!("expected view");
        };
        assert_eq!(a.username.as_deref(), Some("alice"));
        assert_eq!(a.out.fields(), vec!["username".to_string()]);

        let w = CommandWrapper::try_parse_from([
            "user", "repos", "alice", "--search", "cli", "--desc", "-L", "5",
        ])
        .unwrap();
        let UserCommand::Repos(a) = w.cmd else {
            panic!("expected repos");
        };
        assert_eq!(a.username.as_deref(), Some("alice"));
        assert!(a.desc);
        assert_eq!(a.out.limit, Some(5));
        assert!(a.out.should_paginate());

        let w = CommandWrapper::try_parse_from(["user", "calendar", "--year", "2025"]).unwrap();
        let UserCommand::Calendar(a) = w.cmd else {
            panic!("expected calendar");
        };
        assert_eq!(a.year.as_deref(), Some("2025"));
        assert_eq!(a.username, None);

        let w = CommandWrapper::try_parse_from(["user", "whoami"]).unwrap();
        assert!(matches!(w.cmd, UserCommand::Whoami(_)));

        let bare = BareWrapper::try_parse_from(["user"]).unwrap();
        assert!(bare.args.command.is_none());

        let bare_json = BareWrapper::try_parse_from(["user", "--json", "username"]).unwrap();
        assert!(bare_json.args.command.is_none());
        assert_eq!(bare_json.args.out.fields(), vec!["username".to_string()]);
    }

    #[test]
    fn cli_rejects_conflicting_edit_flags() {
        assert!(
            CommandWrapper::try_parse_from([
                "user",
                "edit",
                "--location",
                "Shanghai",
                "--address",
                "Street"
            ])
            .is_err()
        );
    }
}
