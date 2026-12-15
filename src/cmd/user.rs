//! `cnb user` — inspect and update user accounts.
//!
//! `cnb user view` defaults to the authenticated account (`GET /user`);
//! passing a username switches to `GET /users/{username}`. `whoami` is the
//! scriptable one-liner that prints only the login.

use std::collections::BTreeMap;

use clap::{Args, Subcommand};
use comfy_table::Table;
use serde::{Deserialize, Serialize};

use crate::api::model::{Account, Organization, Repository};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output::{num_cell, text_cell};

#[derive(Debug, Args)]
pub struct UserArgs {
    #[command(subcommand)]
    pub command: Option<UserCommand>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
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
    pub out: crate::cli::OutputArgs,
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
    pub out: crate::cli::OutputArgs,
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
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct FollowArgs {
    /// Username to inspect (defaults to the authenticated user)
    pub username: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct GroupsArgs {
    /// Username to list organizations for (defaults to the authenticated user)
    pub username: Option<String>,

    /// Search organizations by name
    #[arg(long, value_name = "TEXT")]
    pub search: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct ActivitiesArgs {
    /// Username to inspect (defaults to the authenticated user)
    pub username: Option<String>,

    /// Day to show activity for, `YYYY-MM-DD` (defaults to today)
    #[arg(long, value_name = "DATE")]
    pub date: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct CalendarArgs {
    /// Username to inspect (defaults to the authenticated user)
    pub username: Option<String>,

    /// Year to show, `YYYY` (defaults to the current year)
    #[arg(long, value_name = "YEAR")]
    pub year: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct EmailsArgs {
    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct KeysArgs {
    /// Filter keys by keyword
    #[arg(long, value_name = "TEXT")]
    pub keyword: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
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

/// Run `cnb user …`. Bare `cnb user` behaves like `cnb user view`.
pub async fn run(args: &UserArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        None => {
            let default_view = ViewArgs {
                username: None,
                out: args.out.clone(),
            };
            view(&default_view, ctx).await
        }
        Some(UserCommand::View(a)) => view(a, ctx).await,
        Some(UserCommand::Whoami(a)) => whoami(a, ctx).await,
        Some(UserCommand::Repos(a)) => repos(a, ctx).await,
        Some(UserCommand::Starred(a)) => starred(a, ctx).await,
        Some(UserCommand::Followers(a)) => follow(a, ctx, "followers").await,
        Some(UserCommand::Following(a)) => follow(a, ctx, "following").await,
        Some(UserCommand::Groups(a)) => groups(a, ctx).await,
        Some(UserCommand::Activities(a)) => activities(a, ctx).await,
        Some(UserCommand::Calendar(a)) => calendar(a, ctx).await,
        Some(UserCommand::Emails(a)) => emails(a, ctx).await,
        Some(UserCommand::Keys(a)) => keys(a, ctx).await,
        Some(UserCommand::Edit(a)) => edit(a, ctx).await,
    }
}

async fn view(args: &ViewArgs, ctx: &Context) -> Result<()> {
    let user: Account = match args.username.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => {
            ctx.client
                .get(&format!("/users/{}", encode(name)), &[])
                .await?
        }
        _ => ctx.client.get("/user", &[]).await?,
    };

    crate::cmd::util::emit(
        &ctx.out,
        &user,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.blank();
            ctx.out.line(format!(
                "{} ({})",
                dash(user.nickname.as_deref()),
                user.login()
            ));
            ctx.out
                .line(format!("https://{}/{}", ctx.host(), user.login()));
            ctx.out.blank();
            ctx.out.table(|t| {
                t.set_header(vec!["FIELD", "VALUE"]);
                for (k, v) in view_rows(&user, ctx.host()) {
                    t.add_row(vec![text_cell(k), text_cell(v)]);
                }
            });
        },
    )?;

    Ok(())
}

async fn whoami(_args: &WhoamiArgs, ctx: &Context) -> Result<()> {
    let user: Account = ctx.client.get("/user", &[]).await?;
    ctx.out.line(user.login());
    Ok(())
}

async fn repos(args: &ReposArgs, ctx: &Context) -> Result<()> {
    let query = crate::query!(
        "search" => args.search.as_deref(),
        "role" => args.role.as_deref(),
        "order_by" => args.order_by.as_deref(),
        "desc" => args.desc.then_some("true"),
    );

    let repos: Vec<Repository> = match args.username.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => {
            let path = format!("/users/{}/repos", encode(name));
            fetch_list(ctx, &path, &query, &args.out).await?
        }
        _ => fetch_list(ctx, "/user/repos", &query, &args.out).await?,
    };

    crate::cmd::util::emit(
        &ctx.out,
        &repos,
        &args.out.fields(),
        args.out.template.as_deref(),
        || repo_table(&ctx.out, &repos, "No repositories found."),
    )
}

async fn starred(args: &StarredArgs, ctx: &Context) -> Result<()> {
    let query = crate::query!(
        "search" => args.search.as_deref(),
        "order_by" => args.order_by.as_deref(),
        "desc" => args.desc.then_some("true"),
    );

    let repos: Vec<Repository> = match args.username.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => {
            let path = format!("/users/{}/stared-repos", encode(name));
            fetch_list(ctx, &path, &query, &args.out).await?
        }
        _ => fetch_list(ctx, "/user/stared-repos", &query, &args.out).await?,
    };

    crate::cmd::util::emit(
        &ctx.out,
        &repos,
        &args.out.fields(),
        args.out.template.as_deref(),
        || repo_table(&ctx.out, &repos, "No starred repositories found."),
    )
}

async fn follow(args: &FollowArgs, ctx: &Context, kind: &str) -> Result<()> {
    let name = require_user(ctx, args.username.as_deref()).await?;
    let path = format!("/users/{}/{kind}", encode(&name));
    let people: Vec<UserFollow> = fetch_list(ctx, &path, &[], &args.out).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &people,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if people.is_empty() {
                ctx.out.line(format!("No {kind} found."));
                return;
            }
            ctx.out.table(|t| {
                t.set_header(vec!["USERNAME", "NICKNAME", "FOLLOWING", "FROZEN"]);
                for p in &people {
                    t.add_row(vec![
                        text_cell(p.login()),
                        text_cell(p.nickname.as_deref().unwrap_or("-")),
                        text_cell(yes_no(p.is_following)),
                        text_cell(yes_no(p.freeze)),
                    ]);
                }
            });
        },
    )
}

async fn groups(args: &GroupsArgs, ctx: &Context) -> Result<()> {
    let name = require_user(ctx, args.username.as_deref()).await?;
    let query = crate::query!("search" => args.search.as_deref());
    let path = format!("/users/{}/groups", encode(&name));
    let orgs: Vec<Organization> = fetch_list(ctx, &path, &query, &args.out).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &orgs,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if orgs.is_empty() {
                ctx.out.line("No organizations found.");
                return;
            }
            ctx.out.table(|t| {
                t.set_header(vec!["SLUG", "REMARK", "DESCRIPTION", "MEMBERS", "REPOS"]);
                for o in &orgs {
                    t.add_row(vec![
                        text_cell(o.slug()),
                        text_cell(dash(o.remark.as_deref())),
                        text_cell(dash(o.description.as_deref())),
                        num_cell(o.member_count.unwrap_or(0)),
                        num_cell(o.sub_repo_count.unwrap_or(0)),
                    ]);
                }
            });
        },
    )
}

async fn activities(args: &ActivitiesArgs, ctx: &Context) -> Result<()> {
    let name = require_user(ctx, args.username.as_deref()).await?;
    let date = resolve_date(args.date.as_deref())?;
    let query = crate::query!("date" => Some(date.as_str()));
    let path = format!("/users/{}/activities", encode(&name));
    let activity: ActivityDay = ctx.client.get(&path, &query).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &activity,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.blank();
            ctx.out.line(format!("{name} on {date}"));
            ctx.out.blank();
            ctx.out.table(|t| {
                t.set_header(vec!["METRIC", "COUNT"]);
                for (k, v) in activity.counts() {
                    t.add_row(vec![text_cell(k), num_cell(v)]);
                }
            });
            ctx.out.blank();
            for (title, rows) in activity.sections() {
                if rows.is_empty() {
                    continue;
                }
                ctx.out.line(title);
                for row in rows {
                    ctx.out.line(format!("  {row}"));
                }
                ctx.out.blank();
            }
        },
    )
}

async fn calendar(args: &CalendarArgs, ctx: &Context) -> Result<()> {
    let name = require_user(ctx, args.username.as_deref()).await?;
    let year = resolve_year(args.year.as_deref())?;
    let query = crate::query!("year" => Some(year.as_str()));
    let path = format!("/users/{}/calendar", encode(&name));
    let days: BTreeMap<String, ActivityCalendarDate> = ctx.client.get(&path, &query).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &days,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if days.is_empty() {
                ctx.out.line(format!("No activity recorded for {year}."));
                return;
            }
            let (total, active) = calendar_totals(&days);
            ctx.out.blank();
            ctx.out.line(format!("{name} in {year}"));
            ctx.out
                .line(format!("{total} contributions on {active} active days"));
            ctx.out.blank();
            ctx.out.table(|t| {
                t.set_header(vec!["DATE", "COMMITS", "PRS", "ISSUES", "REVIEWS", "SCORE"]);
                for (day, d) in &days {
                    t.add_row(vec![
                        text_cell(day),
                        num_cell(d.commit_count.unwrap_or(0)),
                        num_cell(d.pr_count.unwrap_or(0)),
                        num_cell(d.issues_count.unwrap_or(0)),
                        num_cell(d.valid_cr_count.unwrap_or(0)),
                        num_cell(score_cell(d.score)),
                    ]);
                }
            });
            ctx.out.blank();
        },
    )
}

async fn emails(args: &EmailsArgs, ctx: &Context) -> Result<()> {
    let emails: UserEmails = ctx.client.get("/user/emails", &[]).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &emails,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if emails.emails.is_empty() && emails.email.is_none() {
                ctx.out.line("No email addresses found.");
                return;
            }
            ctx.out.table(|t| {
                t.set_header(vec!["EMAIL", "ROLE"]);
                for e in emails.entries() {
                    t.add_row(vec![text_cell(e.address), text_cell(e.role)]);
                }
            });
        },
    )
}

async fn keys(args: &KeysArgs, ctx: &Context) -> Result<()> {
    let query = crate::query!("keyword" => args.keyword.as_deref());
    let keys: Vec<GpgKey> = fetch_list(ctx, "/user/gpg-keys", &query, &args.out).await?;

    crate::cmd::util::emit(
        &ctx.out,
        &keys,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if keys.is_empty() {
                ctx.out.line("No GPG keys found.");
                return;
            }
            ctx.out.table(|t| {
                t.set_header(vec!["KEY ID", "NAME", "EMAILS", "CREATED", "EXPIRES"]);
                for k in &keys {
                    t.add_row(vec![
                        text_cell(dash(k.key_id.as_deref())),
                        text_cell(dash(k.name.as_deref())),
                        text_cell(k.email_list()),
                        text_cell(crate::time::format_relative(k.created_at.as_deref())),
                        text_cell(dash(k.expired_at.as_deref())),
                    ]);
                }
            });
        },
    )
}

async fn edit(args: &EditArgs, ctx: &Context) -> Result<()> {
    let payload = build_edit_payload(args)?;
    let user: Account = ctx.client.post("/user", &payload).await?;
    ctx.out
        .line(format!("Updated profile for {}", user.login()));
    Ok(())
}

// ---------------------------------------------------------------------------
// models local to this command
// ---------------------------------------------------------------------------

/// Follow entry returned by `/users/{username}/followers|following`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UserFollow {
    pub username: Option<String>,
    pub nickname: Option<String>,
    pub is_following: Option<bool>,
    pub freeze: Option<bool>,
    pub locked: Option<bool>,
}

impl UserFollow {
    pub fn login(&self) -> &str {
        self.username
            .as_deref()
            .or(self.nickname.as_deref())
            .unwrap_or("unknown")
    }
}

/// Email settings from `GET /user/emails`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UserEmails {
    /// Commit email, always one of `emails`.
    pub email: Option<String>,
    /// Notification email.
    pub contact_email: Option<String>,
    /// Platform-generated email.
    pub system_email: Option<String>,
    pub system_email_contact: Option<bool>,
    pub emails: Vec<String>,
}

/// One row of the rendered email table.
pub struct EmailEntry {
    pub address: String,
    pub role: String,
}

impl UserEmails {
    /// Every address, annotated with the role it plays, commit email first.
    pub fn entries(&self) -> Vec<EmailEntry> {
        let mut seen: Vec<String> = Vec::new();
        let push = |addr: &str, seen: &mut Vec<String>| {
            if !addr.is_empty() && !seen.iter().any(|s| s == addr) {
                seen.push(addr.to_string());
            }
        };
        if let Some(e) = self.email.as_deref() {
            push(e, &mut seen);
        }
        for e in &self.emails {
            push(e, &mut seen);
        }
        for e in [self.contact_email.as_deref(), self.system_email.as_deref()]
            .into_iter()
            .flatten()
        {
            push(e, &mut seen);
        }
        seen.iter()
            .map(|a| EmailEntry {
                address: a.clone(),
                role: self.role_of(a),
            })
            .collect()
    }

    fn role_of(&self, address: &str) -> String {
        let mut roles: Vec<&str> = Vec::new();
        if self.email.as_deref() == Some(address) {
            roles.push("commit");
        }
        if self.contact_email.as_deref() == Some(address) {
            roles.push("notification");
        }
        if self.system_email.as_deref() == Some(address) {
            roles.push("system");
        }
        if roles.is_empty() {
            "-".to_string()
        } else {
            roles.join(", ")
        }
    }
}

/// GPG public key from `GET /user/gpg-keys`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GpgKey {
    pub id: Option<String>,
    pub key_id: Option<String>,
    pub name: Option<String>,
    pub raw_key: Option<String>,
    pub created_at: Option<String>,
    pub expired_at: Option<String>,
    pub emails: Vec<GpgEmail>,
    pub subkeys: Vec<GpgSubkey>,
}

impl GpgKey {
    /// Comma-separated email list, `-` when the key carries none.
    pub fn email_list(&self) -> String {
        let emails: Vec<&str> = self
            .emails
            .iter()
            .filter_map(|e| e.email.as_deref())
            .filter(|e| !e.is_empty())
            .collect();
        if emails.is_empty() {
            "-".to_string()
        } else {
            emails.join(", ")
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GpgEmail {
    pub email: Option<String>,
    pub verified: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GpgSubkey {
    pub id: Option<String>,
    pub key_id: Option<String>,
    pub created_at: Option<String>,
    pub expired_at: Option<String>,
}

/// Daily activity summary from `GET /users/{username}/activities`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ActivityDay {
    pub commit_count: Option<i64>,
    pub pull_request_count: Option<i64>,
    pub issues_count: Option<i64>,
    pub code_review_count: Option<i64>,
    pub private_score: Option<i64>,
    pub repo_count: Option<i64>,
    pub group_count: Option<i64>,
    pub commits: Vec<ActivityRepo>,
    pub pull_requests: Vec<ActivityRepo>,
    pub issues: Vec<ActivityRepo>,
    pub code_reviews: Vec<ActivityRepo>,
    pub repos: Vec<ActivityRepoCreate>,
    pub groups: Vec<ActivityGroup>,
}

impl ActivityDay {
    /// Metric rows for the summary table, stable order.
    pub fn counts(&self) -> Vec<(String, i64)> {
        vec![
            ("Commits".into(), self.commit_count.unwrap_or(0)),
            ("Pull requests".into(), self.pull_request_count.unwrap_or(0)),
            ("Issues".into(), self.issues_count.unwrap_or(0)),
            ("Code reviews".into(), self.code_review_count.unwrap_or(0)),
            ("Repos created".into(), self.repo_count.unwrap_or(0)),
            ("Groups joined".into(), self.group_count.unwrap_or(0)),
        ]
    }

    /// Only the sections the API actually returned data for.
    pub fn sections(&self) -> Vec<(&'static str, Vec<String>)> {
        let mut out = Vec::new();
        add_section(&mut out, "Commits", &self.commits);
        add_section(&mut out, "Pull requests", &self.pull_requests);
        add_section(&mut out, "Issues", &self.issues);
        add_section(&mut out, "Code reviews", &self.code_reviews);
        if !self.repos.is_empty() {
            out.push((
                "Repos created",
                self.repos.iter().map(|r| r.label()).collect(),
            ));
        }
        if !self.groups.is_empty() {
            out.push((
                "Groups joined",
                self.groups.iter().map(|g| g.label()).collect(),
            ));
        }
        out
    }
}

fn add_section(
    out: &mut Vec<(&'static str, Vec<String>)>,
    title: &'static str,
    rows: &[ActivityRepo],
) {
    if rows.is_empty() {
        return;
    }
    out.push((title, rows.iter().map(|r| r.label()).collect()));
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ActivityRepo {
    pub exposed_repo_path: Option<String>,
    pub time: Option<serde_json::Value>,
}

impl ActivityRepo {
    /// Repo path at the time of activity, `-` when the API omitted it.
    pub fn label(&self) -> String {
        dash(self.exposed_repo_path.as_deref()).to_string()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ActivityRepoCreate {
    pub exposed_repo_path: Option<String>,
}

impl ActivityRepoCreate {
    pub fn label(&self) -> String {
        dash(self.exposed_repo_path.as_deref()).to_string()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ActivityGroup {
    pub remark: Option<String>,
}

impl ActivityGroup {
    pub fn label(&self) -> String {
        dash(self.remark.as_deref()).to_string()
    }
}

/// One day of the contribution calendar; the API maps `YYYY-MM-DD` to this.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ActivityCalendarDate {
    pub commit_count: Option<i64>,
    pub pr_count: Option<i64>,
    pub issues_count: Option<i64>,
    pub valid_cr_count: Option<i64>,
    pub score: Option<f64>,
}

/// Total contributions and number of days with any activity.
fn calendar_totals(days: &BTreeMap<String, ActivityCalendarDate>) -> (i64, usize) {
    let mut total = 0i64;
    let mut active = 0usize;
    for d in days.values() {
        let n = d.commit_count.unwrap_or(0)
            + d.pr_count.unwrap_or(0)
            + d.issues_count.unwrap_or(0)
            + d.valid_cr_count.unwrap_or(0);
        total += n;
        if n > 0 {
            active += 1;
        }
    }
    (total, active)
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

/// Fetch a list, paging only when the user asked for it.
async fn fetch_list<T: serde::de::DeserializeOwned>(
    ctx: &Context,
    path: &str,
    query: &[(&str, String)],
    out: &crate::cli::OutputArgs,
) -> Result<Vec<T>> {
    if out.should_paginate() {
        return ctx.client.paginate(path, query, out.limit).await;
    }
    ctx.client.get(path, query).await
}

/// Resolve the target user: an explicit username, else the login behind the
/// active credential (which is always available — `Context` requires auth).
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

fn repo_table(out: &crate::output::Output, repos: &[Repository], empty: &str) {
    if repos.is_empty() {
        out.line(empty);
        return;
    }
    out.table(|t: &mut Table| {
        t.set_header(vec![
            "REPO",
            "VISIBILITY",
            "STARS",
            "FORKS",
            "LANGUAGE",
            "UPDATED",
        ]);
        for r in repos {
            t.add_row(vec![
                text_cell(r.full_name()),
                text_cell(dash(r.visibility.as_deref())),
                num_cell(r.star_count.unwrap_or(0)),
                num_cell(r.fork_count.unwrap_or(0)),
                text_cell(dash(r.language.as_deref())),
                text_cell(crate::time::format_relative(r.updated_at.as_deref())),
            ]);
        }
    });
}

/// Rows for `cnb user view`, skipping fields the API left empty.
fn view_rows(user: &Account, host: &str) -> Vec<(String, String)> {
    let mut rows = vec![
        ("Username".to_string(), user.login().to_string()),
        (
            "Nickname".to_string(),
            dash(user.nickname.as_deref()).to_string(),
        ),
        ("Email".to_string(), dash(user.email.as_deref()).to_string()),
        (
            "URL".to_string(),
            format!("https://{host}/{}", user.login()),
        ),
        (
            "Type".to_string(),
            match user.is_npc {
                Some(true) => "NPC".to_string(),
                Some(false) => "human".to_string(),
                None => "-".to_string(),
            },
        ),
        (
            "Frozen".to_string(),
            match user.freeze {
                Some(true) => "yes".to_string(),
                Some(false) => "no".to_string(),
                None => "-".to_string(),
            },
        ),
    ];
    if let Some(avatar) = non_empty(user.avatar.as_deref()) {
        rows.push(("Avatar".to_string(), avatar.to_string()));
    }
    rows
}

/// Build the `POST /user` body from the flags the user passed.
fn build_edit_payload(args: &EditArgs) -> Result<serde_json::Value> {
    let mut body = serde_json::Map::new();
    put(&mut body, "nickname", args.nickname.as_deref());
    put(&mut body, "bio", args.bio.as_deref());
    put(&mut body, "company", args.company.as_deref());
    put(&mut body, "location", args.location.as_deref());
    put(&mut body, "address", args.address.as_deref());
    put(&mut body, "site", args.site.as_deref());
    put(&mut body, "wechat_mp", args.wechat_mp.as_deref());
    put(
        &mut body,
        "wechat_mp_qrcode",
        args.wechat_mp_qrcode.as_deref(),
    );
    if body.is_empty() {
        return Err(Error::Usage {
            message: "nothing to update: pass at least one profile flag".into(),
        });
    }
    Ok(serde_json::Value::Object(body))
}

fn put(map: &mut serde_json::Map<String, serde_json::Value>, key: &str, value: Option<&str>) {
    if let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) {
        map.insert(key.to_string(), serde_json::Value::String(v.to_string()));
    }
}

/// Percent-encode a path segment so usernames with reserved characters work.
fn encode(segment: &str) -> String {
    url::form_urlencoded::byte_serialize(segment.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

/// Render an optional string, `-` when absent or empty.
fn dash(value: Option<&str>) -> &str {
    match value.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s,
        None => "-",
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

fn yes_no(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "yes",
        Some(false) => "no",
        None => "-",
    }
}

/// Render a contribution score to two decimals, `-` when absent.
fn score_cell(value: Option<f64>) -> String {
    match value {
        Some(v) => format!("{v:.2}"),
        None => "-".to_string(),
    }
}

/// Default `--date` to today, validating `YYYY-MM-DD` when supplied.
fn resolve_date(value: Option<&str>) -> Result<String> {
    match value.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(today()),
        Some(v) if is_day(v) => Ok(v.to_string()),
        Some(v) => Err(Error::Usage {
            message: format!("invalid date {v:?}: expected YYYY-MM-DD"),
        }),
    }
}

/// Default `--year` to the current year, validating `YYYY` when supplied.
fn resolve_year(value: Option<&str>) -> Result<String> {
    match value.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(today()[..4].to_string()),
        Some(v) if v.len() == 4 && v.bytes().all(|b| b.is_ascii_digit()) => Ok(v.to_string()),
        Some(v) => Err(Error::Usage {
            message: format!("invalid year {v:?}: expected YYYY"),
        }),
    }
}

/// Current UTC day as `YYYY-MM-DD`.
fn today() -> String {
    let secs = crate::time::now_secs();
    crate::time::format_short(secs)[..10].to_string()
}

/// True for a well-formed `YYYY-MM-DD` calendar date.
fn is_day(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let digits = value
        .split('-')
        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
    if !digits {
        return false;
    }
    let month: u8 = value[5..7].parse().unwrap_or(0);
    let day: u8 = value[8..10].parse().unwrap_or(0);
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- date / year resolution --------------------------------------------

    #[test]
    fn resolve_date_accepts_iso_days() {
        assert_eq!(resolve_date(Some("2026-08-28")).unwrap(), "2026-08-28");
        assert_eq!(resolve_date(Some("  2026-01-01  ")).unwrap(), "2026-01-01");
    }

    #[test]
    fn resolve_date_rejects_bad_shapes() {
        for bad in [
            "2026-8-28",
            "2026-08-28T00:00:00Z",
            "26-08-28",
            "2026-13-01",
            "2026-08-32",
            "nope",
        ] {
            let err = resolve_date(Some(bad)).unwrap_err();
            assert!(
                matches!(err, Error::Usage { .. }),
                "{bad} should be rejected"
            );
        }
    }

    #[test]
    fn resolve_date_defaults_to_today() {
        let d = resolve_date(None).unwrap();
        assert!(is_day(&d), "expected YYYY-MM-DD, got {d}");
        assert_eq!(d.len(), 10);
    }

    #[test]
    fn resolve_year_defaults_and_validates() {
        let y = resolve_year(None).unwrap();
        assert_eq!(y.len(), 4);
        assert!(y.bytes().all(|b| b.is_ascii_digit()));
        assert_eq!(resolve_year(Some("2024")).unwrap(), "2024");
        assert!(matches!(
            resolve_year(Some("24")).unwrap_err(),
            Error::Usage { .. }
        ));
        assert!(matches!(
            resolve_year(Some("twenty")).unwrap_err(),
            Error::Usage { .. }
        ));
    }

    // -- edit payload --------------------------------------------------------

    fn edit_args() -> EditArgs {
        EditArgs {
            nickname: None,
            bio: None,
            company: None,
            location: None,
            address: None,
            site: None,
            wechat_mp: None,
            wechat_mp_qrcode: None,
        }
    }

    #[test]
    fn edit_payload_rejects_empty_update() {
        let err = build_edit_payload(&edit_args()).unwrap_err();
        assert!(matches!(err, Error::Usage { .. }));
    }

    #[test]
    fn edit_payload_skips_unset_and_blank_flags() {
        let mut args = edit_args();
        args.nickname = Some("  Ada  ".into());
        args.bio = Some("   ".into());
        args.company = Some("".into());
        let body = build_edit_payload(&args).unwrap();
        assert_eq!(body.as_object().unwrap().len(), 1);
        assert_eq!(body["nickname"], serde_json::json!("Ada"));
    }

    #[test]
    fn edit_payload_includes_every_supported_field() {
        let mut args = edit_args();
        args.nickname = Some("Ada".into());
        args.bio = Some("hi".into());
        args.company = Some("CNB".into());
        args.location = Some("Shanghai".into());
        args.address = Some("Street 1".into());
        args.site = Some("https://cnb.cool".into());
        args.wechat_mp = Some("mp".into());
        args.wechat_mp_qrcode = Some("https://qr".into());
        let body = build_edit_payload(&args).unwrap();
        for key in [
            "nickname",
            "bio",
            "company",
            "location",
            "address",
            "site",
            "wechat_mp",
            "wechat_mp_qrcode",
        ] {
            assert!(body.get(key).is_some(), "missing {key}");
        }
    }

    // -- path building -------------------------------------------------------

    #[test]
    fn usernames_are_percent_encoded() {
        assert_eq!(encode("alice"), "alice");
        assert_eq!(encode("a/b"), "a%2Fb");
        assert_eq!(encode("a b"), "a%20b");
        assert_eq!(encode("a?b=1"), "a%3Fb%3D1");
    }

    #[test]
    fn follow_paths_use_the_right_kind() {
        assert_eq!(
            format!("/users/{}/followers", encode("alice")),
            "/users/alice/followers"
        );
        assert_eq!(
            format!("/users/{}/following", encode("alice")),
            "/users/alice/following"
        );
    }

    // -- missing-field rendering ---------------------------------------------

    #[test]
    fn empty_fields_render_as_dash() {
        assert_eq!(dash(None), "-");
        assert_eq!(dash(Some("")), "-");
        assert_eq!(dash(Some("   ")), "-");
        assert_eq!(dash(Some(" alice ")), "alice");
    }

    #[test]
    fn activity_labels_fall_back_to_dash() {
        let empty: ActivityDay = serde_json::from_value(
            serde_json::json!({"commits": [{}], "repos": [{}], "groups": [{}]}),
        )
        .unwrap();
        assert_eq!(empty.commits[0].label(), "-");
        assert_eq!(empty.repos[0].label(), "-");
        assert_eq!(empty.groups[0].label(), "-");

        let blank: ActivityDay = serde_json::from_value(serde_json::json!({
            "commits": [{"exposed_repo_path": "  "}]
        }))
        .unwrap();
        assert_eq!(blank.commits[0].label(), "-");
    }

    #[test]
    fn score_cell_renders_dash_when_absent() {
        assert_eq!(score_cell(Some(2.5)), "2.50");
        assert_eq!(score_cell(Some(0.0)), "0.00");
        assert_eq!(score_cell(None), "-");
    }

    #[test]
    fn yes_no_handles_missing_values() {
        assert_eq!(yes_no(Some(true)), "yes");
        assert_eq!(yes_no(Some(false)), "no");
        assert_eq!(yes_no(None), "-");
    }

    #[test]
    fn view_rows_never_panic_on_empty_account() {
        let rows = view_rows(&Account::default(), "cnb.cool");
        let map: std::collections::HashMap<_, _> = rows.iter().cloned().collect();
        assert_eq!(map["Username"], "unknown");
        assert_eq!(map["Nickname"], "-");
        assert_eq!(map["Email"], "-");
        assert_eq!(map["Type"], "-");
        assert_eq!(map["Frozen"], "-");
        assert_eq!(map["URL"], "https://cnb.cool/unknown");
    }

    #[test]
    fn view_rows_report_npc_and_freeze_state() {
        let user = Account {
            username: Some("bot".into()),
            nickname: Some("Bot".into()),
            email: Some("bot@cnb.cool".into()),
            avatar: None,
            is_npc: Some(true),
            freeze: Some(false),
        };
        let rows = view_rows(&user, "cnb.cool");
        let map: std::collections::HashMap<_, _> = rows.iter().cloned().collect();
        assert_eq!(map["Type"], "NPC");
        assert_eq!(map["Frozen"], "no");
        assert_eq!(map["URL"], "https://cnb.cool/bot");
        // Avatar is omitted rather than shown as a dash row.
        assert!(!map.contains_key("Avatar"));
    }

    // -- model decoding ------------------------------------------------------

    #[test]
    fn account_decodes_from_users_result_shape() {
        let json = serde_json::json!({
            "username": "alice",
            "nickname": "Alice",
            "avatar": "https://cdn/a.png",
            "bio": "hacker",
            "company": "CNB",
            "email": "a@cnb.cool",
            "is_following": true,
            "repo_count": 3,
            "extra_unknown": 1,
        });
        let user: Account = serde_json::from_value(json).unwrap();
        assert_eq!(user.login(), "alice");
        assert_eq!(user.nickname.as_deref(), Some("Alice"));
    }

    #[test]
    fn emails_deduplicate_and_annotate_roles() {
        let emails: UserEmails = serde_json::from_value(serde_json::json!({
            "email": "commit@cnb.cool",
            "contact_email": "commit@cnb.cool",
            "system_email": "system@cnb.cool",
            "emails": ["commit@cnb.cool", "other@cnb.cool"],
        }))
        .unwrap();
        let entries = emails.entries();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].address, "commit@cnb.cool");
        assert_eq!(entries[0].role, "commit, notification");
        assert_eq!(entries[1].address, "other@cnb.cool");
        assert_eq!(entries[1].role, "-");
        assert_eq!(entries[2].address, "system@cnb.cool");
        assert_eq!(entries[2].role, "system");
    }

    #[test]
    fn emails_handle_an_empty_payload() {
        let emails: UserEmails = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(emails.entries().is_empty());
    }

    #[test]
    fn gpg_keys_tolerate_missing_fields() {
        let keys: Vec<GpgKey> = serde_json::from_value(serde_json::json!([
            {"key_id": "DEADBEEF", "name": "laptop", "emails": [{"email": "a@b.c"}]},
            {},
        ]))
        .unwrap();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].email_list(), "a@b.c");
        assert_eq!(keys[1].email_list(), "-");
        assert_eq!(dash(keys[1].key_id.as_deref()), "-");
    }

    #[test]
    fn activity_day_decodes_partial_payloads() {
        let day: ActivityDay = serde_json::from_value(serde_json::json!({
            "commit_count": 5,
            "commits": [{"exposed_repo_path": "cnb/cnb-cli", "time": 1700000000}],
        }))
        .unwrap();
        assert_eq!(day.counts()[0], ("Commits".to_string(), 5));
        assert_eq!(day.counts()[1], ("Pull requests".to_string(), 0));
        let sections = day.sections();
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].0, "Commits");
        assert_eq!(sections[0].1, vec!["cnb/cnb-cli".to_string()]);
    }

    #[test]
    fn activity_day_hides_empty_sections() {
        let day: ActivityDay = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(day.sections().is_empty());
        assert_eq!(day.counts().iter().map(|(_, n)| *n).sum::<i64>(), 0);
    }

    #[test]
    fn calendar_totals_count_contributions_and_active_days() {
        let days: BTreeMap<String, ActivityCalendarDate> =
            serde_json::from_value(serde_json::json!({
                "2026-01-01": {"commit_count": 2, "pr_count": 1},
                "2026-01-02": {"commit_count": 0},
                "2026-01-03": {"valid_cr_count": 3},
            }))
            .unwrap();
        assert_eq!(calendar_totals(&days), (6, 2));
    }

    #[test]
    fn calendar_dates_decode_optional_fields() {
        let d: ActivityCalendarDate =
            serde_json::from_value(serde_json::json!({"commit_count": 1, "score": 2.5})).unwrap();
        assert_eq!(d.commit_count, Some(1));
        assert_eq!(d.score, Some(2.5));
        assert_eq!(d.pr_count, None);
    }

    #[test]
    fn follow_entries_decode_and_report_state() {
        let people: Vec<UserFollow> = serde_json::from_value(serde_json::json!([
            {"username": "alice", "nickname": "Alice", "is_following": true, "freeze": false},
            {"nickname": "Ghost"},
        ]))
        .unwrap();
        assert_eq!(people[0].login(), "alice");
        assert_eq!(yes_no(people[0].is_following), "yes");
        assert_eq!(people[1].login(), "Ghost");
        assert_eq!(yes_no(people[1].freeze), "-");
    }

    #[test]
    fn repo_rows_fall_back_to_path_then_name() {
        let repo = Repository {
            name: "cli".into(),
            path: "cnb/cli".into(),
            ..Default::default()
        };
        assert_eq!(repo.full_name(), "cnb/cli");
        let bare = Repository {
            name: "cli".into(),
            path: String::new(),
            ..Default::default()
        };
        assert_eq!(bare.full_name(), "cli");
    }

    // -- CLI surface ---------------------------------------------------------

    #[test]
    fn cli_accepts_user_subcommands() {
        use clap::Parser;

        #[derive(Debug, Parser)]
        struct Wrapper {
            #[command(subcommand)]
            cmd: UserCommand,
        }

        let w = Wrapper::try_parse_from(["user", "view"]).unwrap();
        assert!(matches!(w.cmd, UserCommand::View(_)));

        let w = Wrapper::try_parse_from(["user", "view", "alice", "--json", "username"]).unwrap();
        let UserCommand::View(a) = w.cmd else {
            panic!("expected view");
        };
        assert_eq!(a.username.as_deref(), Some("alice"));
        assert_eq!(a.out.fields(), vec!["username".to_string()]);

        let w = Wrapper::try_parse_from([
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

        let w = Wrapper::try_parse_from(["user", "calendar", "--year", "2025"]).unwrap();
        let UserCommand::Calendar(a) = w.cmd else {
            panic!("expected calendar");
        };
        assert_eq!(a.year.as_deref(), Some("2025"));
        assert_eq!(a.username, None);

        let w = Wrapper::try_parse_from(["user", "whoami"]).unwrap();
        assert!(matches!(w.cmd, UserCommand::Whoami(_)));

        #[derive(Debug, Parser)]
        struct BareWrapper {
            #[command(flatten)]
            args: UserArgs,
        }

        let bare = BareWrapper::try_parse_from(["user"]).unwrap();
        assert!(bare.args.command.is_none());

        let bare_json = BareWrapper::try_parse_from(["user", "--json", "username"]).unwrap();
        assert!(bare_json.args.command.is_none());
        assert_eq!(bare_json.args.out.fields(), vec!["username".to_string()]);
    }

    #[test]
    fn cli_rejects_conflicting_edit_flags() {
        use clap::Parser;

        #[derive(Debug, Parser)]
        struct Wrapper {
            #[command(subcommand)]
            cmd: UserCommand,
        }

        assert!(
            Wrapper::try_parse_from([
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
