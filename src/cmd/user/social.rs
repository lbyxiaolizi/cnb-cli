use std::collections::BTreeMap;

use comfy_table::Table;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::args::{ActivitiesArgs, CalendarArgs, FollowArgs, GroupsArgs, ReposArgs, StarredArgs};
use crate::api::model::{Organization, Repository};
use crate::cmd::{user, util};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output::{self, Output};
use crate::time;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UserFollow {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_following: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub freeze: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ActivityDay {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issues_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_review_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private_score: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_count: Option<i64>,
    pub commits: Vec<ActivityRepo>,
    pub pull_requests: Vec<ActivityRepo>,
    pub issues: Vec<ActivityRepo>,
    pub code_reviews: Vec<ActivityRepo>,
    pub repos: Vec<ActivityRepoCreate>,
    pub groups: Vec<ActivityGroup>,
}

impl ActivityDay {
    pub fn counts(&self) -> Vec<(&'static str, i64)> {
        vec![
            ("Commits", self.commit_count.unwrap_or(0)),
            ("Pull requests", self.pull_request_count.unwrap_or(0)),
            ("Issues", self.issues_count.unwrap_or(0)),
            ("Code reviews", self.code_review_count.unwrap_or(0)),
            ("Repos created", self.repo_count.unwrap_or(0)),
            ("Groups joined", self.group_count.unwrap_or(0)),
        ]
    }

    pub fn sections(&self) -> Vec<(&'static str, Vec<&str>)> {
        let mut out = Vec::new();
        add_section(&mut out, "Commits", &self.commits);
        add_section(&mut out, "Pull requests", &self.pull_requests);
        add_section(&mut out, "Issues", &self.issues);
        add_section(&mut out, "Code reviews", &self.code_reviews);
        if !self.repos.is_empty() {
            out.push((
                "Repos created",
                self.repos.iter().map(ActivityRepoCreate::label).collect(),
            ));
        }
        if !self.groups.is_empty() {
            out.push((
                "Groups joined",
                self.groups.iter().map(ActivityGroup::label).collect(),
            ));
        }

        out
    }
}

fn add_section<'a>(
    out: &mut Vec<(&'static str, Vec<&'a str>)>,
    title: &'static str,
    rows: &'a [ActivityRepo],
) {
    if !rows.is_empty() {
        out.push((title, rows.iter().map(ActivityRepo::label).collect()));
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ActivityRepo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exposed_repo_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<Value>,
}

impl ActivityRepo {
    pub fn label(&self) -> &str {
        util::dash(self.exposed_repo_path.as_deref())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ActivityRepoCreate {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exposed_repo_path: Option<String>,
}

impl ActivityRepoCreate {
    pub fn label(&self) -> &str {
        util::dash(self.exposed_repo_path.as_deref())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ActivityGroup {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remark: Option<String>,
}

impl ActivityGroup {
    pub fn label(&self) -> &str {
        util::dash(self.remark.as_deref())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ActivityCalendarDate {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issues_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_cr_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
}

pub async fn repos(args: &ReposArgs, ctx: &Context) -> Result<()> {
    let query = crate::query!(
        "search" => args.search.as_deref(),
        "role" => args.role.as_deref(),
        "order_by" => args.order_by.as_deref(),
        "desc" => args.desc.then_some("true"),
    );

    let repos: Vec<Repository> = match args.username.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => {
            let path = format!("/users/{}/repos", util::encode_segment(name));
            user::fetch_list(ctx, &path, &query, &args.out).await?
        }
        _ => user::fetch_list(ctx, "/user/repos", &query, &args.out).await?,
    };

    util::emit(
        &ctx.out,
        &repos,
        &args.out.fields(),
        args.out.template.as_deref(),
        || repo_table(&ctx.out, &repos, "No repositories found."),
    )
}

pub async fn starred(args: &StarredArgs, ctx: &Context) -> Result<()> {
    let query = crate::query!(
        "search" => args.search.as_deref(),
        "order_by" => args.order_by.as_deref(),
        "desc" => args.desc.then_some("true"),
    );

    let repos: Vec<Repository> = match args.username.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => {
            let path = format!("/users/{}/stared-repos", util::encode_segment(name));
            user::fetch_list(ctx, &path, &query, &args.out).await?
        }
        _ => user::fetch_list(ctx, "/user/stared-repos", &query, &args.out).await?,
    };

    util::emit(
        &ctx.out,
        &repos,
        &args.out.fields(),
        args.out.template.as_deref(),
        || repo_table(&ctx.out, &repos, "No starred repositories found."),
    )
}

fn follow_path(name: &str, kind: &str) -> String {
    format!("/users/{}/{kind}", util::encode_segment(name))
}

pub async fn follow(args: &FollowArgs, ctx: &Context, kind: &str) -> Result<()> {
    let name = user::require_user(ctx, args.username.as_deref()).await?;
    let path = follow_path(&name, kind);
    let people: Vec<UserFollow> = user::fetch_list(ctx, &path, &[], &args.out).await?;

    util::emit(
        &ctx.out,
        &people,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if people.is_empty() {
                ctx.out.note(format!("No {kind} found."));
                return;
            }
            ctx.out.table(|t| {
                t.set_header(vec!["USERNAME", "NICKNAME", "FOLLOWING", "FROZEN"]);
                for p in &people {
                    t.add_row(vec![
                        output::text_cell(p.login()),
                        output::text_cell(util::dash(p.nickname.as_deref())),
                        output::text_cell(user::yes_no(p.is_following)),
                        output::text_cell(user::yes_no(p.freeze)),
                    ]);
                }
            });
        },
    )
}

pub async fn groups(args: &GroupsArgs, ctx: &Context) -> Result<()> {
    let name = user::require_user(ctx, args.username.as_deref()).await?;
    let query = crate::query!("search" => args.search.as_deref());
    let path = format!("/users/{}/groups", util::encode_segment(&name));
    let orgs: Vec<Organization> = user::fetch_list(ctx, &path, &query, &args.out).await?;

    util::emit(
        &ctx.out,
        &orgs,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if orgs.is_empty() {
                ctx.out.note("No organizations found.");
                return;
            }
            ctx.out.table(|t| {
                t.set_header(vec!["SLUG", "REMARK", "DESCRIPTION", "MEMBERS", "REPOS"]);
                for o in &orgs {
                    t.add_row(vec![
                        output::text_cell(o.slug()),
                        output::text_cell(util::dash(o.remark.as_deref())),
                        output::text_cell(util::dash(o.description.as_deref())),
                        util::count_cell(o.member_count),
                        util::count_cell(o.sub_repo_count),
                    ]);
                }
            });
        },
    )
}

pub async fn activities(args: &ActivitiesArgs, ctx: &Context) -> Result<()> {
    let name = user::require_user(ctx, args.username.as_deref()).await?;
    let date = resolve_date(args.date.as_deref())?;
    let query = crate::query!("date" => Some(date.as_str()));
    let path = format!("/users/{}/activities", util::encode_segment(&name));
    let activity: ActivityDay = ctx.client.get(&path, &query).await?;

    util::emit(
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
                    t.add_row(vec![output::text_cell(k), output::num_cell(v)]);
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

pub async fn calendar(args: &CalendarArgs, ctx: &Context) -> Result<()> {
    let name = user::require_user(ctx, args.username.as_deref()).await?;
    let year = resolve_year(args.year.as_deref())?;
    let query = crate::query!("year" => Some(year.as_str()));
    let path = format!("/users/{}/calendar", util::encode_segment(&name));
    let days: BTreeMap<String, ActivityCalendarDate> = ctx.client.get(&path, &query).await?;

    util::emit(
        &ctx.out,
        &days,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if days.is_empty() {
                ctx.out.note(format!("No activity recorded for {year}."));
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
                        output::text_cell(day),
                        util::count_cell(d.commit_count),
                        util::count_cell(d.pr_count),
                        util::count_cell(d.issues_count),
                        util::count_cell(d.valid_cr_count),
                        output::num_cell(score_cell(d.score)),
                    ]);
                }
            });
            ctx.out.blank();
        },
    )
}

fn repo_table(out: &Output, repos: &[Repository], empty: &str) {
    if repos.is_empty() {
        out.note(empty);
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
                output::text_cell(r.full_name()),
                output::text_cell(util::dash(r.visibility.as_deref())),
                util::count_cell(r.star_count),
                util::count_cell(r.fork_count),
                output::text_cell(util::dash(r.language.as_deref())),
                output::text_cell(time::format_relative(r.updated_at.as_deref())),
            ]);
        }
    });
}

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

fn score_cell(value: Option<f64>) -> String {
    match value {
        Some(v) => format!("{v:.2}"),
        None => "-".to_string(),
    }
}

fn resolve_date(value: Option<&str>) -> Result<String> {
    match value.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(today()),
        Some(v) if is_day(v) => Ok(v.to_string()),
        Some(v) => Err(Error::Usage {
            message: format!("invalid date {v:?}: expected YYYY-MM-DD"),
        }),
    }
}

fn resolve_year(value: Option<&str>) -> Result<String> {
    match value.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(today()[..4].to_string()),
        Some(v) if v.len() == 4 && v.bytes().all(|b| b.is_ascii_digit()) => Ok(v.to_string()),
        Some(v) => Err(Error::Usage {
            message: format!("invalid year {v:?}: expected YYYY"),
        }),
    }
}

fn today() -> String {
    time::format_short(time::now_secs())[..10].to_string()
}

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

    #[test]
    fn resolve_date_validates_and_defaults_to_today() {
        assert_eq!(resolve_date(Some("2026-08-28")).unwrap(), "2026-08-28");
        assert_eq!(resolve_date(Some("  2026-01-01  ")).unwrap(), "2026-01-01");
        let today = resolve_date(None).unwrap();
        assert!(is_day(&today), "expected YYYY-MM-DD, got {today}");

        for bad in [
            "2026-8-28",
            "2026-08-28T00:00:00Z",
            "26-08-28",
            "2026-13-01",
            "2026-08-32",
            "nope",
        ] {
            assert!(
                matches!(resolve_date(Some(bad)).unwrap_err(), Error::Usage { .. }),
                "{bad} should be rejected"
            );
        }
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
    fn activity_day_decodes_partial_and_empty_payloads() {
        let day: ActivityDay = serde_json::from_value(serde_json::json!({
            "commit_count": 5,
            "commits": [{"exposed_repo_path": "cnb/cnb-cli", "time": 1700000000}],
        }))
        .unwrap();
        assert_eq!(day.counts()[0], ("Commits", 5));
        assert_eq!(day.counts()[1], ("Pull requests", 0));
        assert_eq!(day.sections(), vec![("Commits", vec!["cnb/cnb-cli"])]);

        let empty: ActivityDay = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(empty.sections().is_empty());
        assert_eq!(empty.counts().iter().map(|(_, n)| *n).sum::<i64>(), 0);
    }

    #[test]
    fn calendar_totals_and_decoding() {
        let days: BTreeMap<String, ActivityCalendarDate> =
            serde_json::from_value(serde_json::json!({
                "2026-01-01": {"commit_count": 2, "pr_count": 1},
                "2026-01-02": {"commit_count": 0},
                "2026-01-03": {"valid_cr_count": 3},
            }))
            .unwrap();
        assert_eq!(calendar_totals(&days), (6, 2));

        let d: ActivityCalendarDate =
            serde_json::from_value(serde_json::json!({"commit_count": 1, "score": 2.5})).unwrap();
        assert_eq!(
            (d.commit_count, d.score, d.pr_count),
            (Some(1), Some(2.5), None)
        );
    }

    #[test]
    fn follow_entries_decode_and_report_state() {
        let people: Vec<UserFollow> = serde_json::from_value(serde_json::json!([
            {"username": "alice", "nickname": "Alice", "is_following": true, "freeze": false},
            {"nickname": "Ghost"},
        ]))
        .unwrap();
        assert_eq!(people[0].login(), "alice");
        assert_eq!(user::yes_no(people[0].is_following), "yes");
        assert_eq!(people[1].login(), "Ghost");
        assert_eq!(user::yes_no(people[1].freeze), "-");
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

    #[test]
    fn follow_paths_use_the_right_kind() {
        assert_eq!(follow_path("alice", "followers"), "/users/alice/followers");
        assert_eq!(follow_path("alice", "following"), "/users/alice/following");
    }

    #[test]
    fn usernames_are_percent_encoded() {
        assert_eq!(
            follow_path("alice/bob?x=1", "followers"),
            "/users/alice%2Fbob%3Fx%3D1/followers"
        );
        assert_eq!(util::encode_segment("a b#c"), "a%20b%23c");
    }
}
