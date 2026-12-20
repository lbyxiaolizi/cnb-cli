use clap::{Args, Subcommand};
use comfy_table::Table;
use serde_json::Value;

use crate::api::model::{Account, Member};
use crate::cli::OutputArgs;
use crate::cmd::org::model::{
    AccessLevelUnion, InheritMember, InheritMembers, MemberAccessLevel, UpdateMembersRequest,
};
use crate::cmd::{org, util};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output::{self, Output};

#[derive(Debug, Args)]
pub struct MembersArgs {
    #[command(subcommand)]
    pub command: MembersCommand,
}

#[derive(Debug, Subcommand)]
pub enum MembersCommand {
    /// List direct members
    List(MembersListArgs),

    /// List members inherited from parent organizations
    Inherited(MembersListArgs),

    /// Add a member
    Add(MemberMutateArgs),

    /// Change a member's role
    Update(MemberMutateArgs),

    /// Remove a direct member
    Remove(MemberRemoveArgs),

    /// Show a member's access level
    Access(MemberAccessArgs),
}

#[derive(Debug, Args)]
pub struct MembersListArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Filter by username or nickname
    #[arg(long)]
    pub search: Option<String>,

    /// Filter by role (Guest, Reporter, Developer, Master, Owner)
    #[arg(long)]
    pub role: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct MemberMutateArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    // Flag rather than positional because clap rejects optional positionals before required ones
    #[arg(long, value_name = "GROUP")]
    pub group: Option<String>,

    /// Username to add or update
    #[arg(value_name = "USERNAME")]
    pub username: String,

    /// Access level (Guest, Reporter, Developer, Master, Owner)
    #[arg(long, short = 'r', value_name = "ROLE")]
    pub role: Option<String>,

    /// Mark the member as an outside collaborator
    #[arg(long)]
    pub outside_collaborator: bool,
}

#[derive(Debug, Args)]
pub struct MemberRemoveArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(long, value_name = "GROUP")]
    pub group: Option<String>,

    /// Username to remove
    #[arg(value_name = "USERNAME")]
    pub username: String,

    /// Skip the confirmation prompt
    #[arg(long, short)]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct MemberAccessArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Username to inspect; omit to use the authenticated user
    #[arg(value_name = "USERNAME")]
    pub username: Option<String>,

    /// Show the union of direct and inherited permissions
    #[arg(long)]
    pub union: bool,

    #[command(flatten)]
    pub out: OutputArgs,
}

pub async fn run(args: &MembersArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        MembersCommand::List(x) => list(x, ctx, false).await,
        MembersCommand::Inherited(x) => list(x, ctx, true).await,
        MembersCommand::Add(x) => add(x, ctx).await,
        MembersCommand::Update(x) => update(x, ctx).await,
        MembersCommand::Remove(x) => remove(x, ctx).await,
        MembersCommand::Access(x) => access(x, ctx).await,
    }
}

fn member_path(group: &str, username: &str) -> String {
    format!(
        "{}/-/members/{}",
        org::group_base(group),
        util::encode_segment(username)
    )
}

fn member_login(member: &Member) -> &str {
    util::dash(
        member
            .username
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or(member.nickname.as_deref()),
    )
}

fn format_access_level(value: Option<&Value>, role: Option<&str>) -> String {
    if let Some(level) = value {
        match level {
            Value::String(s) if !s.is_empty() => return s.clone(),
            Value::Number(n) => return n.to_string(),
            _ => {}
        }
    }

    util::dash_owned(role)
}

fn display_role(username: &str, role: Option<&str>) -> String {
    match role.map(str::trim).filter(|r| !r.is_empty()) {
        Some(role) => format!("{username} ({role})"),
        None => username.to_string(),
    }
}

async fn list(args: &MembersListArgs, ctx: &Context, inherited: bool) -> Result<()> {
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    let suffix = if inherited {
        "inherit-members"
    } else {
        "members"
    };
    let path = format!("{}/-/{}", org::group_base(&group), suffix);
    let query = crate::query! {
        "search" => args.search.as_ref(),
        "role" => args.role.as_ref(),
    };

    if inherited {
        let groups: Vec<InheritMembers> = org::fetch_page(ctx, &path, &query, &args.out).await?;
        let users = org::model::flatten_inherited(groups);

        return util::emit(
            &ctx.out,
            &users,
            &args.out.fields(),
            args.out.template.as_deref(),
            || render_inherited(&ctx.out, &users),
        );
    }

    let members: Vec<Member> = org::fetch_page(ctx, &path, &query, &args.out).await?;
    util::emit(
        &ctx.out,
        &members,
        &args.out.fields(),
        args.out.template.as_deref(),
        || render_members(&ctx.out, &members),
    )
}

fn render_members(out: &Output, members: &[Member]) {
    if members.is_empty() {
        out.line("no members found");
        return;
    }
    out.table(|t: &mut Table| {
        t.set_header(vec!["USERNAME", "NICKNAME", "ROLE"]);
        for member in members {
            t.add_row(vec![
                output::text_cell(member_login(member)),
                output::text_cell(util::dash(member.nickname.as_deref())),
                output::text_cell(format_access_level(
                    member.access_level.as_ref(),
                    member.role.as_deref(),
                )),
            ]);
        }
    });
}

fn render_inherited(out: &Output, users: &[InheritMember]) {
    if users.is_empty() {
        out.line("no inherited members found");
        return;
    }
    out.table(|t: &mut Table| {
        t.set_header(vec!["USERNAME", "NICKNAME", "INHERITED FROM", "ROLE"]);
        for user in users {
            t.add_row(vec![
                output::text_cell(util::dash(user.username.as_deref())),
                output::text_cell(util::dash(user.nickname.as_deref())),
                output::text_cell(util::dash(user.inherit_path.as_deref())),
                output::text_cell(format_access_level(
                    user.access_level.as_ref(),
                    user.role.as_deref(),
                )),
            ]);
        }
    });
}

async fn add(args: &MemberMutateArgs, ctx: &Context) -> Result<()> {
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    let body = UpdateMembersRequest {
        access_level: args.role.clone(),
        is_outside_collaborator: args.outside_collaborator.then_some(true),
    };
    let path = member_path(&group, &args.username);
    let _: Value = ctx.client.post(&path, &body).await?;
    ctx.out.note(format!(
        "added {} to {group}",
        display_role(&args.username, args.role.as_deref())
    ));

    Ok(())
}

async fn update(args: &MemberMutateArgs, ctx: &Context) -> Result<()> {
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    if args.role.is_none() && !args.outside_collaborator {
        return Err(Error::Usage {
            message: "nothing to update: pass --role <ROLE> and/or --outside-collaborator".into(),
        });
    }
    let body = UpdateMembersRequest {
        access_level: args.role.clone(),
        is_outside_collaborator: args.outside_collaborator.then_some(true),
    };
    let path = member_path(&group, &args.username);
    let _: Value = ctx.client.put(&path, &body).await?;
    ctx.out.note(format!(
        "updated {} in {group}",
        display_role(&args.username, args.role.as_deref())
    ));

    Ok(())
}

async fn remove(args: &MemberRemoveArgs, ctx: &Context) -> Result<()> {
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    util::confirm_destructive(args.yes, &format!("remove {} from {group}?", args.username))?;
    let path = member_path(&group, &args.username);
    ctx.client.delete_empty(&path).await?;
    ctx.out
        .note(format!("removed {} from {group}", args.username));

    Ok(())
}

async fn access(args: &MemberAccessArgs, ctx: &Context) -> Result<()> {
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;

    if args.union {
        let path = format!("{}/-/members/access-level", org::group_base(&group));
        let value: AccessLevelUnion = ctx.client.get(&path, &[]).await?;

        return util::emit(
            &ctx.out,
            &value,
            &args.out.fields(),
            args.out.template.as_deref(),
            || {
                ctx.out.table(|t: &mut Table| {
                    t.set_header(vec!["FIELD", "VALUE"]);
                    t.add_row(vec![
                        output::text_cell("access level"),
                        output::text_cell(util::dash(value.access_level.as_deref())),
                    ]);
                    t.add_row(vec![
                        output::text_cell("inherited"),
                        output::text_cell(util::bool_dash(value.inherit)),
                    ]);
                    t.add_row(vec![
                        output::text_cell("read"),
                        output::text_cell(util::bool_dash(value.read_privilege)),
                    ]);
                    t.add_row(vec![
                        output::text_cell("write"),
                        output::text_cell(util::bool_dash(value.write_privilege)),
                    ]);
                });
            },
        );
    }

    let username = match &args.username {
        Some(name) => name.clone(),
        None => ctx
            .client
            .get::<Account>("/user", &[])
            .await?
            .login()
            .to_string(),
    };
    let path = format!("{}/access-level", member_path(&group, &username));
    let levels: Vec<MemberAccessLevel> = ctx.client.get(&path, &[]).await?;

    util::emit(
        &ctx.out,
        &levels,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if levels.is_empty() {
                ctx.out
                    .line(format!("no access level for {username} in {group}"));
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["PATH", "ACCESS LEVEL"]);
                for level in &levels {
                    t.add_row(vec![
                        output::text_cell(util::dash(level.path.as_deref())),
                        output::text_cell(util::dash(level.access_level.as_deref())),
                    ]);
                }
            });
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn member_path_encodes_username() {
        assert_eq!(member_path("cnb", "alice"), "/cnb/-/members/alice");
        assert_eq!(
            member_path("cnb/team", "al ice"),
            "/cnb/team/-/members/al%20ice"
        );
    }

    #[test]
    fn access_level_reads_string_or_number() {
        assert_eq!(
            format_access_level(Some(&serde_json::json!("Owner")), None),
            "Owner"
        );
        assert_eq!(
            format_access_level(Some(&serde_json::json!(40)), None),
            "40"
        );
        assert_eq!(format_access_level(None, None), "-");
    }

    #[test]
    fn display_role_appends_role_when_present() {
        assert_eq!(display_role("alice", Some("Owner")), "alice (Owner)");
        assert_eq!(display_role("alice", None), "alice");
        assert_eq!(display_role("alice", Some("  ")), "alice");
    }
}
