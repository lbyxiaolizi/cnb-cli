//! `cnb status` — cross-repository dashboard of running workspaces and open issues.
//!
//! Modelled after `gh status`, tailored for CNB's cloud-native workflow:
//! concurrently queries `GET /workspace/list?status=running` and
//! `GET /user/issues` via `tokio::join!`, presenting active cloud-native dev
//! machines alongside open issues assigned to or created by the user.

use std::collections::HashSet;

use clap::Args;
use colored::Colorize;
use comfy_table::Table;
use serde::{Deserialize, Serialize};

use crate::api::model::{Label, User};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output::{num_cell, state_cell, text_cell};

/// Default per-section item cap when `-L / --limit` is not specified.
const DEFAULT_STATUS_LIMIT: usize = 20;
/// CNB list endpoints clamp `page_size` to 100.
const MAX_PAGE_SIZE: usize = 100;
/// Guard against unbounded pagination loops.
const MAX_PAGES: usize = 100;

#[derive(Debug, Clone, Args)]
pub struct StatusArgs {
    /// Filter open issues by relationship: all, assigned, or created
    #[arg(
        long,
        value_name = "FILTER",
        default_value = "all",
        value_parser = ["all", "assigned", "created"]
    )]
    pub filter: String,

    /// Limit results to repositories under an organization or owner
    #[arg(short = 'o', long, value_name = "ORG")]
    pub org: Option<String>,

    /// Exclude repositories in OWNER/REPO format (comma-separated or repeatable)
    #[arg(short = 'e', long, value_name = "OWNER/REPO", value_delimiter = ',')]
    pub exclude: Vec<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

// ---------------------------------------------------------------------------
// Wire & output models (`dto.WorkspaceListResult`, `dto.WorkspaceInfo`, `api.UserIssue`)
// ---------------------------------------------------------------------------

/// Paginated response envelope from `GET /workspace/list` (`dto.WorkspaceListResult`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceListEnvelope {
    pub list: Vec<StatusWorkspace>,
    pub total: Option<i64>,
    #[serde(rename = "hasMore")]
    pub has_more: Option<bool>,
    #[serde(rename = "pageInfo")]
    pub page_info: Option<WorkspacePageInfo>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspacePageInfo {
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// Cloud-native development workspace item (`dto.WorkspaceInfo`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StatusWorkspace {
    pub sn: Option<String>,
    pub slug: Option<String>,
    pub branch: Option<String>,
    pub status: Option<String>,
    pub workspace: Option<String>,
    pub repo_url: Option<String>,
    pub ssh: Option<bool>,
    pub create_time: Option<String>,
    pub duration: Option<i64>,
    pub pipeline_id: Option<String>,
    pub latest_sha: Option<String>,
    pub file_count: Option<i64>,
    pub file_list: Option<String>,
    pub commit_count: Option<i64>,
    pub remote_stash_count: Option<i64>,
    pub restore_id: Option<String>,
}

impl StatusWorkspace {
    pub fn repo_slug(&self) -> &str {
        self.slug
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.repo_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("-")
    }
}

/// Repository reference nested inside `api.UserIssue` (`api.RepoInfo`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct IssueRepoInfo {
    pub id: Option<serde_json::Value>,
    pub name: Option<String>,
    pub path: Option<String>,
    pub web_url: Option<String>,
}

impl IssueRepoInfo {
    pub fn slug(&self) -> &str {
        self.path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("-")
    }
}

/// Cross-repository user issue entry (`api.UserIssue` from `GET /user/issues`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UserIssue {
    pub number: String,
    pub title: String,
    pub state: Option<String>,
    pub state_reason: Option<String>,
    pub priority: Option<String>,
    pub repo: Option<IssueRepoInfo>,
    pub author: Option<User>,
    pub assignees: Vec<User>,
    pub labels: Vec<Label>,
    pub comment_count: Option<i64>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub last_acted_at: Option<String>,
    pub closed_at: Option<String>,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub invisible: Option<bool>,
    pub ban: Option<bool>,
}

impl UserIssue {
    pub fn repo_slug(&self) -> &str {
        self.repo.as_ref().map(IssueRepoInfo::slug).unwrap_or("-")
    }
}

/// Combined status dashboard payload emitted in `--json` / `--jq` / `--template` modes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StatusReport {
    pub workspaces: Vec<StatusWorkspace>,
    pub issues: Vec<UserIssue>,
}

// ---------------------------------------------------------------------------
// Entrypoint
// ---------------------------------------------------------------------------

pub async fn run(args: &StatusArgs, ctx: &Context) -> Result<()> {
    let limit = args.out.limit.unwrap_or(DEFAULT_STATUS_LIMIT).max(1);
    let paginate_all = args.out.paginate && args.out.limit.is_none();

    let (ws_res, issues_res) = tokio::join!(
        fetch_running_workspaces(ctx, limit, args.out.should_paginate(), paginate_all),
        fetch_open_issues(
            ctx,
            &args.filter,
            limit,
            args.out.should_paginate(),
            paginate_all
        )
    );

    let workspaces = ws_res?;
    let issues = issues_res?;

    let mut report = StatusReport { workspaces, issues };
    apply_scope_filters(
        &mut report,
        ctx.repo_override.as_deref(),
        args.org.as_deref(),
        &args.exclude,
    );

    if !paginate_all {
        report.workspaces.truncate(limit);
        report.issues.truncate(limit);
    }

    let color = ctx.out.color();
    let fields = args.out.fields();
    let template = args.out.template.as_deref();

    crate::cmd::util::emit(&ctx.out, &report, &fields, template, || {
        let ws_heading = format!("Running Workspaces ({})", report.workspaces.len());
        ctx.out.line(if color {
            ws_heading.bold().to_string()
        } else {
            ws_heading
        });
        if report.workspaces.is_empty() {
            ctx.out.line("  No running workspaces");
        } else {
            ctx.out.table(|table: &mut Table| {
                table.set_header(vec![
                    "SN",
                    "REPOSITORY",
                    "BRANCH",
                    "STATUS",
                    "SSH",
                    "CREATED",
                ]);
                for ws in &report.workspaces {
                    let status = dash(ws.status.as_deref());
                    let ssh_flag = match ws.ssh {
                        Some(true) => "yes",
                        Some(false) => "no",
                        None => "-",
                    };
                    table.add_row(vec![
                        text_cell(dash(ws.sn.as_deref())),
                        text_cell(ws.repo_slug()),
                        text_cell(dash(ws.branch.as_deref())),
                        state_cell(status, color),
                        text_cell(ssh_flag),
                        text_cell(crate::time::format_relative(ws.create_time.as_deref())),
                    ]);
                }
            });
        }

        ctx.out.blank();

        let issue_heading = format!("Open Issues ({})", report.issues.len());
        ctx.out.line(if color {
            issue_heading.bold().to_string()
        } else {
            issue_heading
        });
        if report.issues.is_empty() {
            ctx.out.line("  No open issues");
        } else {
            ctx.out.table(|table: &mut Table| {
                table.set_header(vec![
                    "REPOSITORY",
                    "#",
                    "TITLE",
                    "PRIORITY",
                    "LABELS",
                    "UPDATED",
                ]);
                for issue in &report.issues {
                    let updated = issue
                        .last_acted_at
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .or(issue.updated_at.as_deref())
                        .or(issue.created_at.as_deref());
                    table.add_row(vec![
                        text_cell(issue.repo_slug()),
                        num_cell(dash(Some(issue.number.as_str()))),
                        text_cell(one_line(&issue.title)),
                        text_cell(dash(issue.priority.as_deref())),
                        text_cell(format_labels(&issue.labels)),
                        text_cell(crate::time::format_relative(updated)),
                    ]);
                }
            });
        }
    })
}

// ---------------------------------------------------------------------------
// Concurrent API fetchers & decoders
// ---------------------------------------------------------------------------

async fn fetch_running_workspaces(
    ctx: &Context,
    limit: usize,
    walk_pages: bool,
    unlimited: bool,
) -> Result<Vec<StatusWorkspace>> {
    let page_size = if walk_pages {
        MAX_PAGE_SIZE
    } else {
        limit.min(MAX_PAGE_SIZE)
    };

    let mut out = Vec::new();
    let mut page = 1usize;

    loop {
        let query = vec![
            ("status", "running".to_string()),
            ("page", page.to_string()),
            ("page_size", page_size.to_string()),
        ];
        let raw: serde_json::Value = ctx.client.get("/workspace/list", &query).await?;
        let (batch, has_more) = decode_workspace_list(raw)?;
        let got = batch.len();
        out.extend(batch);

        if !walk_pages {
            break;
        }
        if !unlimited && out.len() >= limit {
            out.truncate(limit);
            break;
        }
        let more = has_more.unwrap_or(got >= page_size);
        if !more || got == 0 || page >= MAX_PAGES {
            break;
        }
        page += 1;
    }

    Ok(out)
}

async fn fetch_open_issues(
    ctx: &Context,
    filter: &str,
    limit: usize,
    walk_pages: bool,
    unlimited: bool,
) -> Result<Vec<UserIssue>> {
    match filter {
        "assigned" | "created" => {
            fetch_user_issues_by_filter(ctx, filter, limit, walk_pages, unlimited).await
        }
        _ => {
            let (assigned_res, created_res) = tokio::join!(
                fetch_user_issues_by_filter(ctx, "assigned", limit, walk_pages, unlimited),
                fetch_user_issues_by_filter(ctx, "created", limit, walk_pages, unlimited)
            );
            let assigned = assigned_res?;
            let created = created_res?;
            Ok(merge_user_issues(
                assigned,
                created,
                (!unlimited).then_some(limit),
            ))
        }
    }
}

async fn fetch_user_issues_by_filter(
    ctx: &Context,
    filter: &str,
    limit: usize,
    walk_pages: bool,
    unlimited: bool,
) -> Result<Vec<UserIssue>> {
    let page_size = if walk_pages {
        MAX_PAGE_SIZE
    } else {
        limit.min(MAX_PAGE_SIZE)
    };

    let mut out = Vec::new();
    let mut page = 1usize;

    loop {
        let query = vec![
            ("filter", filter.to_string()),
            ("state", "open".to_string()),
            ("order_by", "-updated_at".to_string()),
            ("page", page.to_string()),
            ("page_size", page_size.to_string()),
        ];
        let raw: serde_json::Value = ctx.client.get("/user/issues", &query).await?;
        let batch = decode_user_issues(raw)?;
        let got = batch.len();
        out.extend(batch);

        if !walk_pages {
            break;
        }
        if !unlimited && out.len() >= limit {
            out.truncate(limit);
            break;
        }
        if got < page_size || got == 0 || page >= MAX_PAGES {
            break;
        }
        page += 1;
    }

    Ok(out)
}

/// Decode `dto.WorkspaceListResult` (`{"list":[...],"hasMore":...}`), while also
/// accepting a bare JSON array `[...]` for resilience against minimal mocks.
fn decode_workspace_list(value: serde_json::Value) -> Result<(Vec<StatusWorkspace>, Option<bool>)> {
    match value {
        serde_json::Value::Null => Ok((Vec::new(), Some(false))),
        serde_json::Value::Array(_) => {
            let items: Vec<StatusWorkspace> =
                serde_json::from_value(value).map_err(|e| Error::Decode {
                    what: "/workspace/list".into(),
                    message: e.to_string(),
                })?;
            Ok((items, None))
        }
        serde_json::Value::Object(_) => {
            let env: WorkspaceListEnvelope =
                serde_json::from_value(value).map_err(|e| Error::Decode {
                    what: "/workspace/list".into(),
                    message: e.to_string(),
                })?;
            Ok((env.list, env.has_more))
        }
        other => Err(Error::Decode {
            what: "/workspace/list".into(),
            message: format!("expected JSON object or array, got {other}"),
        }),
    }
}

/// Decode `GET /user/issues` (`Vec<api.UserIssue>`), also tolerating `{list/items/data}`
/// envelopes.
fn decode_user_issues(value: serde_json::Value) -> Result<Vec<UserIssue>> {
    match value {
        serde_json::Value::Null => Ok(Vec::new()),
        serde_json::Value::Array(_) => serde_json::from_value(value).map_err(|e| Error::Decode {
            what: "/user/issues".into(),
            message: e.to_string(),
        }),
        serde_json::Value::Object(mut map) => {
            for key in ["items", "list", "data"] {
                if let Some(arr) = map.remove(key) {
                    if arr.is_null() {
                        return Ok(Vec::new());
                    }
                    return serde_json::from_value(arr).map_err(|e| Error::Decode {
                        what: "/user/issues".into(),
                        message: e.to_string(),
                    });
                }
            }
            Err(Error::Decode {
                what: "/user/issues".into(),
                message: "expected JSON array of user issues".into(),
            })
        }
        other => Err(Error::Decode {
            what: "/user/issues".into(),
            message: format!("expected JSON array, got {other}"),
        }),
    }
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

/// Merge `assigned` and `created` issue lists without duplicates, preserving order.
fn merge_user_issues(
    assigned: Vec<UserIssue>,
    created: Vec<UserIssue>,
    limit: Option<usize>,
) -> Vec<UserIssue> {
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut merged = Vec::with_capacity(assigned.len() + created.len());

    for issue in assigned.into_iter().chain(created) {
        let key = (
            issue.repo_slug().to_ascii_lowercase(),
            issue.number.trim().to_string(),
        );
        if seen.insert(key) {
            merged.push(issue);
            if let Some(cap) = limit {
                if merged.len() >= cap {
                    break;
                }
            }
        }
    }
    merged
}

/// Filter workspaces and issues by `--repo`, `--org`, and `--exclude`.
fn apply_scope_filters(
    report: &mut StatusReport,
    repo_override: Option<&str>,
    org: Option<&str>,
    exclude: &[String],
) {
    let target_repo = repo_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.trim_end_matches('/').to_ascii_lowercase());
    let org_prefix = org
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("{}/", s.trim_matches('/').to_ascii_lowercase()));
    let excluded: HashSet<String> = exclude
        .iter()
        .map(|s| s.trim().trim_end_matches('/').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    let keep_slug = |raw_slug: &str| -> bool {
        let slug = raw_slug.trim().trim_end_matches('/').to_ascii_lowercase();
        if let Some(ref want) = target_repo {
            if &slug != want {
                return false;
            }
        }
        if let Some(ref prefix) = org_prefix {
            if !slug.starts_with(prefix) {
                return false;
            }
        }
        !excluded.contains(&slug)
    };

    if target_repo.is_some() || org_prefix.is_some() || !excluded.is_empty() {
        report.workspaces.retain(|ws| keep_slug(ws.repo_slug()));
        report.issues.retain(|iss| keep_slug(iss.repo_slug()));
    }
}

fn dash(value: Option<&str>) -> &str {
    match value.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s,
        None => "-",
    }
}

fn one_line(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        "-".to_string()
    } else {
        collapsed
    }
}

fn format_labels(labels: &[Label]) -> String {
    let names: Vec<&str> = labels
        .iter()
        .map(|l| l.name.trim())
        .filter(|n| !n.is_empty())
        .collect();
    if names.is_empty() {
        "-".to_string()
    } else {
        names.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Debug, Parser)]
    struct TestCli {
        #[arg(short = 'R', long, global = true)]
        repo: Option<String>,
        #[arg(long, global = true)]
        host: Option<String>,
        #[arg(long, global = true)]
        debug: bool,
        #[arg(long, global = true)]
        no_color: bool,
        #[command(flatten)]
        status: StatusArgs,
    }

    #[test]
    fn status_args_have_no_clap_flag_collisions() {
        use clap::CommandFactory;
        TestCli::command().debug_assert();

        let parsed = TestCli::try_parse_from([
            "cnb-status",
            "--filter",
            "assigned",
            "-o",
            "cnb",
            "-e",
            "cnb/archive,cnb/old",
            "-L",
            "15",
            "--json",
            "workspaces,issues",
            "-q",
            ".issues | length",
        ])
        .unwrap();
        assert_eq!(parsed.status.filter, "assigned");
        assert_eq!(parsed.status.org.as_deref(), Some("cnb"));
        assert_eq!(parsed.status.exclude, vec!["cnb/archive", "cnb/old"]);
        assert_eq!(parsed.status.out.limit, Some(15));
    }

    #[test]
    fn decode_workspace_list_supports_envelope_and_bare_array() {
        let raw_env = serde_json::json!({
            "hasMore": false,
            "total": 1,
            "pageInfo": { "page": 1, "page_size": 20 },
            "list": [
                {
                    "sn": "cnb-ws-001",
                    "slug": "cnb/cli",
                    "branch": "main",
                    "status": "running",
                    "ssh": true,
                    "create_time": "2026-08-01T10:00:00Z"
                }
            ]
        });
        let (items, has_more) = decode_workspace_list(raw_env).unwrap();
        assert_eq!(has_more, Some(false));
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].sn.as_deref(), Some("cnb-ws-001"));
        assert_eq!(items[0].repo_slug(), "cnb/cli");
        assert_eq!(items[0].ssh, Some(true));

        let raw_arr = serde_json::json!([{"sn": "cnb-ws-002", "repo_url": "cnb/other"}]);
        let (items2, has_more2) = decode_workspace_list(raw_arr).unwrap();
        assert_eq!(has_more2, None);
        assert_eq!(items2.len(), 1);
        assert_eq!(items2[0].repo_slug(), "cnb/other");
    }

    #[test]
    fn decode_user_issues_parses_swagger_shape() {
        let raw = serde_json::json!([
            {
                "number": "42",
                "title": "Add workspace sync\nwith rsync fallback",
                "state": "open",
                "priority": "P1",
                "repo": {
                    "id": "99",
                    "name": "cnb-cli",
                    "path": "cnb/cnb-cli",
                    "web_url": "https://cnb.cool/cnb/cnb-cli"
                },
                "labels": [{"name": "enhancement"}, {"name": "workspace"}],
                "last_acted_at": "2026-08-28T12:00:00Z"
            }
        ]);
        let issues = decode_user_issues(raw).unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].number, "42");
        assert_eq!(issues[0].repo_slug(), "cnb/cnb-cli");
        assert_eq!(format_labels(&issues[0].labels), "enhancement, workspace");
        assert_eq!(
            one_line(&issues[0].title),
            "Add workspace sync with rsync fallback"
        );
    }

    #[test]
    fn merge_user_issues_deduplicates_across_assigned_and_created() {
        let mk = |slug: &str, num: &str, title: &str| UserIssue {
            number: num.into(),
            title: title.into(),
            repo: Some(IssueRepoInfo {
                path: Some(slug.into()),
                ..Default::default()
            }),
            ..Default::default()
        };

        let assigned = vec![mk("cnb/cli", "10", "First"), mk("cnb/cli", "11", "Second")];
        let created = vec![
            mk("CNB/CLI", "10", "First duplicate"),
            mk("cnb/docs", "3", "Third"),
        ];

        let merged = merge_user_issues(assigned.clone(), created.clone(), None);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].title, "First");
        assert_eq!(merged[1].number, "11");
        assert_eq!(merged[2].repo_slug(), "cnb/docs");

        let capped = merge_user_issues(assigned, created, Some(2));
        assert_eq!(capped.len(), 2);
    }

    #[test]
    fn apply_scope_filters_honours_org_exclude_and_repo_override() {
        let mut report = StatusReport {
            workspaces: vec![
                StatusWorkspace {
                    sn: Some("s1".into()),
                    slug: Some("cnb/cli".into()),
                    ..Default::default()
                },
                StatusWorkspace {
                    sn: Some("s2".into()),
                    slug: Some("cnb/legacy".into()),
                    ..Default::default()
                },
                StatusWorkspace {
                    sn: Some("s3".into()),
                    slug: Some("other/app".into()),
                    ..Default::default()
                },
            ],
            issues: vec![
                UserIssue {
                    number: "1".into(),
                    repo: Some(IssueRepoInfo {
                        path: Some("cnb/cli".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                UserIssue {
                    number: "2".into(),
                    repo: Some(IssueRepoInfo {
                        path: Some("other/app".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            ],
        };

        apply_scope_filters(&mut report, None, Some("cnb"), &["cnb/legacy".into()]);
        assert_eq!(report.workspaces.len(), 1);
        assert_eq!(report.workspaces[0].sn.as_deref(), Some("s1"));
        assert_eq!(report.issues.len(), 1);
        assert_eq!(report.issues[0].number, "1");

        apply_scope_filters(&mut report, Some("cnb/nonexistent"), None, &[]);
        assert!(report.workspaces.is_empty());
        assert!(report.issues.is_empty());
    }
}
