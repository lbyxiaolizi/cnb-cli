//! `cnb search` — public repository search, NPC search, trending rankings,
//! and knowledge-base queries.
//!
//! Endpoints come straight from the CNB OpenAPI:
//! * `GET /search/public-repos` — keyword search over public repositories
//! * `GET /search/npc`          — semantic search over NPC characters
//! * `GET /ranks/repo/{daily,weekly,monthly,annual}` — public repo rankings
//! * `GET /ranks/repo/language-list` — languages available for a ranking
//! * `GET /{repo}/-/knowledge/base/query` — knowledge-base retrieval
//!
//! Search and ranking endpoints are not paged: they take a `topN` cap, so
//! `--limit` maps onto `topN` rather than onto the paginating walker.

use clap::{Args, Subcommand};
use comfy_table::Table;
use serde::{Deserialize, Serialize};

use crate::context::Context;
use crate::error::{Error, Result};
use crate::output::{num_cell, text_cell};

/// `GET /search/public-repos` returns 10 by default and caps at 100.
const DEFAULT_TOP_SEARCH: i64 = 10;
const MAX_TOP_SEARCH: i64 = 100;

/// `GET /ranks/repo/*` caps at 100; 30 keeps a table readable by default.
const DEFAULT_TOP_RANK: i64 = 30;
const MAX_TOP_RANK: i64 = 100;

/// `GET /search/npc` returns at most 20 hits.
const DEFAULT_TOP_NPC: i64 = 10;
const MAX_TOP_NPC: i64 = 20;

// ---------------------------------------------------------------------------
// models
// ---------------------------------------------------------------------------

/// A repository as returned by `GET /search/public-repos`.
///
/// Shaped after `dto.Repos4UserBase`; the fields the platform omits on public
/// search results are `Option` so JSON output stays faithful.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchRepo {
    pub id: Option<String>,
    pub name: Option<String>,
    pub path: Option<String>,
    pub web_url: Option<String>,
    pub description: Option<String>,
    pub language: Option<String>,
    pub license: Option<String>,
    pub topics: Option<String>,
    pub star_count: Option<i64>,
    pub fork_count: Option<i64>,
    pub open_issue_count: Option<i64>,
    pub open_pull_request_count: Option<i64>,
    pub visibility_level: Option<String>,
    pub flags: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub last_updated_at: Option<String>,
    pub last_update_username: Option<String>,
    pub site: Option<String>,
    pub freeze: Option<bool>,
}

impl SearchRepo {
    /// `owner/name`, falling back to whatever identifying field we have.
    pub fn full_name(&self) -> &str {
        self.path
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(self.name.as_deref())
            .unwrap_or("-")
    }
}

/// An NPC search hit, from `GET /search/npc` (`dto.SearchNpcRes`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NpcHit {
    pub name: Option<String>,
    pub slug: Option<String>,
    pub slogan: Option<String>,
    pub avatar: Option<String>,
    pub score: Option<f64>,
    pub built_count: Option<i64>,
    pub pull_request_created_count: Option<i64>,
    pub pull_request_merged_count: Option<i64>,
}

/// One row of a public repository ranking (`dto.RankDetailWithIncr`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RankEntry {
    pub id: Option<String>,
    pub name: Option<String>,
    pub path: Option<String>,
    pub web_url: Option<String>,
    pub description: Option<String>,
    pub language: Option<String>,
    pub license: Option<String>,
    pub star_count: Option<i64>,
    pub fork_count: Option<i64>,
    pub increase_star: Option<i64>,
    pub increase_fork: Option<i64>,
    pub weight_score: Option<i64>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

impl RankEntry {
    pub fn full_name(&self) -> &str {
        self.path
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(self.name.as_deref())
            .unwrap_or("-")
    }
}

/// Envelope returned by every ranking endpoint (`dto.GetRankResult`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RankResult {
    pub rank_list: Vec<RankEntry>,
    pub updated_at: Option<String>,
}

/// `GET /ranks/repo/language-list` (`dto.RankLanguageList`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LanguageList {
    pub date: Option<String>,
    pub language: Vec<String>,
    pub rank_type: Option<String>,
}

/// A knowledge-base retrieval hit (`dto.QueryKnowledgeBaseRes`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct KnowledgeHit {
    pub chunk: Option<String>,
    pub score: Option<f64>,
    pub metadata: Option<serde_json::Value>,
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
pub struct SearchArgs {
    #[command(subcommand)]
    pub command: SearchCommand,
}

#[derive(Debug, Subcommand)]
pub enum SearchCommand {
    /// Search public repositories
    Repos(RepoSearchArgs),

    /// Search NPC characters
    Npc(NpcSearchArgs),

    /// Show trending public repositories
    Trending(TrendingArgs),

    /// List languages available for a trending ranking
    Languages(LanguagesArgs),

    /// Query a repository knowledge base
    #[command(name = "kb")]
    Kb(KbArgs),
}

#[derive(Debug, Args)]
pub struct RepoSearchArgs {
    /// Search keyword
    pub key: Option<String>,

    /// Filter by repository type flags (KnowledgeBase, NPC, Skills)
    #[arg(long, value_name = "FLAGS")]
    pub flags: Option<String>,

    /// Match mode when several flags are given: intersection or union
    #[arg(long, value_name = "MODE", value_parser = ["intersection", "union"])]
    pub flags_match: Option<String>,

    /// Sort by created_at, last_updated_at, stars, or forks
    #[arg(long, value_name = "FIELD")]
    pub order_by: Option<String>,

    /// Sort ascending instead of descending
    #[arg(long)]
    pub asc: bool,

    /// Maximum number of results (1-100, default 10)
    #[arg(long, value_name = "N")]
    pub top: Option<i64>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct NpcSearchArgs {
    /// Search keyword
    pub key: Option<String>,

    /// Maximum number of results (1-20)
    #[arg(long, value_name = "N")]
    pub top: Option<i64>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct TrendingArgs {
    /// Ranking period
    #[arg(value_parser = ["daily", "weekly", "monthly", "annual"])]
    pub period: Option<String>,

    /// Programming language filter
    #[arg(short = 'l', long, value_name = "LANGUAGE")]
    pub language: Option<String>,

    /// Filter by repository type flags (KnowledgeBase, NPC, Skills)
    #[arg(long, value_name = "FLAGS")]
    pub flags: Option<String>,

    /// Period selector: for daily a YYYY-MM-DD or YYYYMMDD date, weekly the
    /// Monday date, monthly YYYYMM, annual YYYY
    #[arg(long, value_name = "DATE")]
    pub since: Option<String>,

    /// Number of entries to fetch
    #[arg(long, value_name = "N")]
    pub top: Option<i64>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct LanguagesArgs {
    /// Ranking type
    #[arg(long, value_name = "TYPE", value_parser = ["daily", "weekly", "monthly", "annual"])]
    pub rank_type: Option<String>,

    /// Statistics date
    #[arg(long, value_name = "DATE")]
    pub date: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

#[derive(Debug, Args)]
pub struct KbArgs {
    /// Query text
    pub query: String,

    /// Repository to query, defaults to the current one
    #[arg(short = 'R', long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,

    /// Number of chunks to return
    #[arg(long, value_name = "N")]
    pub top_k: Option<i64>,

    /// Minimum match score
    #[arg(long, value_name = "SCORE")]
    pub score_threshold: Option<f64>,

    /// Metadata filtering conditions, as a JSON object
    #[arg(long, value_name = "JSON")]
    pub metadata_filter: Option<String>,

    #[command(flatten)]
    pub out: crate::cli::OutputArgs,
}

// ---------------------------------------------------------------------------
// dispatch
// ---------------------------------------------------------------------------

/// Run `cnb search …`.
pub async fn run(args: &SearchArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        SearchCommand::Repos(a) => repos(a, ctx).await,
        SearchCommand::Npc(a) => npc(a, ctx).await,
        SearchCommand::Trending(a) => trending(a, ctx).await,
        SearchCommand::Languages(a) => languages(a, ctx).await,
        SearchCommand::Kb(a) => kb(a, ctx).await,
    }
}

// ---------------------------------------------------------------------------
// search repos
// ---------------------------------------------------------------------------

async fn repos(args: &RepoSearchArgs, ctx: &Context) -> Result<()> {
    let key = args
        .key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::Usage {
            message: "a search keyword is required: cnb search repos KEYWORD".into(),
        })?;

    let query = repo_search_query(
        key,
        &args.flags,
        &args.flags_match,
        &args.order_by,
        args.asc,
        top_n(args.top, args.out.limit, DEFAULT_TOP_SEARCH, MAX_TOP_SEARCH),
    );

    let items: Vec<SearchRepo> = ctx.client.get("/search/public-repos", &query).await?;
    let fields = args.out.fields();
    let template = args.out.template.clone();

    crate::cmd::util::emit(&ctx.out, &items, &fields, template.as_deref(), || {
        if items.is_empty() {
            ctx.out
                .note(format!("no public repositories matched {key:?}"));
            return;
        }
        ctx.out.table(|table: &mut Table| {
            table.set_header(vec!["REPOSITORY", "LANGUAGE", "STARS", "FORKS", "UPDATED"]);
            for item in &items {
                table.add_row(vec![
                    text_cell(item.full_name()),
                    text_cell(dash(item.language.as_deref())),
                    num_cell(item.star_count.unwrap_or(0)),
                    num_cell(item.fork_count.unwrap_or(0)),
                    text_cell(crate::time::format_relative(
                        item.last_updated_at
                            .as_deref()
                            .or(item.updated_at.as_deref()),
                    )),
                ]);
            }
        });
    })
}

// ---------------------------------------------------------------------------
// search npc
// ---------------------------------------------------------------------------

async fn npc(args: &NpcSearchArgs, ctx: &Context) -> Result<()> {
    let key = args
        .key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::Usage {
            message: "a search keyword is required: cnb search npc KEYWORD".into(),
        })?;

    let query = vec![
        ("key", key.to_string()),
        (
            "top_n",
            top_n(args.top, args.out.limit, DEFAULT_TOP_NPC, MAX_TOP_NPC).to_string(),
        ),
    ];
    let items: Vec<NpcHit> = ctx.client.get("/search/npc", &query).await?;
    let fields = args.out.fields();
    let template = args.out.template.clone();

    crate::cmd::util::emit(&ctx.out, &items, &fields, template.as_deref(), || {
        if items.is_empty() {
            ctx.out.note(format!("no NPCs matched {key:?}"));
            return;
        }
        ctx.out.table(|table: &mut Table| {
            table.set_header(vec!["NPC", "REPO", "SCORE", "SLOGAN"]);
            for item in &items {
                table.add_row(vec![
                    text_cell(dash(item.name.as_deref())),
                    text_cell(dash(item.slug.as_deref())),
                    num_cell(format_score(item.score)),
                    text_cell(dash(item.slogan.as_deref())),
                ]);
            }
        });
    })
}

// ---------------------------------------------------------------------------
// trending
// ---------------------------------------------------------------------------

async fn trending(args: &TrendingArgs, ctx: &Context) -> Result<()> {
    let period = args.period.as_deref().unwrap_or("daily");
    let (path, date_param) = rank_endpoint(period)?;
    let date = args.since.clone().unwrap_or_default();

    let query = trending_query(
        &args.language,
        &args.flags,
        date_param,
        &date,
        top_n(args.top, args.out.limit, DEFAULT_TOP_RANK, MAX_TOP_RANK),
    );

    let result: RankResult = ctx.client.get(path, &query).await?;
    let items = result.rank_list.clone();
    let fields = args.out.fields();
    let template = args.out.template.clone();

    crate::cmd::util::emit(&ctx.out, &result, &fields, template.as_deref(), || {
        if let Some(updated) = result.updated_at.as_deref().filter(|s| !s.is_empty()) {
            ctx.out.note(format!("ranking updated {updated}"));
        }
        if items.is_empty() {
            ctx.out
                .note(format!("no repositories on the {period} ranking"));
            return;
        }
        ctx.out.table(|table: &mut Table| {
            table.set_header(vec![
                "#",
                "REPOSITORY",
                "LANGUAGE",
                "STARS",
                "+STARS",
                "FORKS",
            ]);
            for (idx, item) in items.iter().enumerate() {
                table.add_row(vec![
                    num_cell(idx + 1),
                    text_cell(item.full_name()),
                    text_cell(dash(item.language.as_deref())),
                    num_cell(item.star_count.unwrap_or(0)),
                    num_cell(signed(item.increase_star)),
                    num_cell(item.fork_count.unwrap_or(0)),
                ]);
            }
        });
    })
}

/// Map a ranking period onto `(path, date-query-param-name)`.
fn rank_endpoint(period: &str) -> Result<(&'static str, &'static str)> {
    match period {
        "daily" => Ok(("/ranks/repo/daily", "date")),
        "weekly" => Ok(("/ranks/repo/weekly", "start")),
        "monthly" => Ok(("/ranks/repo/monthly", "month")),
        "annual" => Ok(("/ranks/repo/annual", "year")),
        other => Err(Error::Usage {
            message: format!(
                "unknown ranking period {other:?}, expected daily, weekly, monthly, or annual"
            ),
        }),
    }
}

// ---------------------------------------------------------------------------
// languages
// ---------------------------------------------------------------------------

async fn languages(args: &LanguagesArgs, ctx: &Context) -> Result<()> {
    let query = vec![
        (
            "rankType",
            args.rank_type
                .clone()
                .unwrap_or_else(|| "daily".to_string()),
        ),
        ("date", args.date.clone().unwrap_or_default()),
    ];
    let list: LanguageList = ctx.client.get("/ranks/repo/language-list", &query).await?;
    let items = list.language.clone();
    let fields = args.out.fields();
    let template = args.out.template.clone();

    crate::cmd::util::emit(&ctx.out, &list, &fields, template.as_deref(), || {
        if items.is_empty() {
            ctx.out.note("no languages available for this ranking");
            return;
        }
        ctx.out.table(|table: &mut Table| {
            table.set_header(vec!["LANGUAGE"]);
            for language in &items {
                table.add_row(vec![text_cell(language.as_str())]);
            }
        });
    })
}

// ---------------------------------------------------------------------------
// knowledge base
// ---------------------------------------------------------------------------

async fn kb(args: &KbArgs, ctx: &Context) -> Result<()> {
    let query_text = args.query.trim();
    if query_text.is_empty() {
        return Err(Error::Usage {
            message: "a query is required: cnb search kb QUERY".into(),
        });
    }
    if let Some(raw) = args.metadata_filter.as_deref() {
        serde_json::from_str::<serde_json::Value>(raw).map_err(|e| Error::Usage {
            message: format!("--metadata-filter must be a JSON value: {e}"),
        })?;
    }

    let repo = ctx.repo(args.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "knowledge/base/query");
    let query = kb_query(
        query_text,
        args.top_k,
        args.score_threshold,
        &args.metadata_filter,
    );

    let items: Vec<KnowledgeHit> = ctx.client.get(&path, &query).await?;
    let fields = args.out.fields();
    let template = args.out.template.clone();

    crate::cmd::util::emit(&ctx.out, &items, &fields, template.as_deref(), || {
        if items.is_empty() {
            ctx.out
                .note("the knowledge base returned no matching chunks");
            return;
        }
        ctx.out.table(|table: &mut Table| {
            table.set_header(vec!["SCORE", "SOURCE", "CONTENT"]);
            for item in &items {
                table.add_row(vec![
                    num_cell(format_score(item.score)),
                    text_cell(kb_source(item.metadata.as_ref())),
                    text_cell(one_line(item.chunk.as_deref().unwrap_or("-"))),
                ]);
            }
        });
    })
}

/// Best-effort source label out of a knowledge chunk's free-form metadata.
fn kb_source(metadata: Option<&serde_json::Value>) -> String {
    let Some(value) = metadata else {
        return "-".to_string();
    };
    for key in ["source", "path", "file", "file_path", "url"] {
        if let Some(found) = value
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            return found.to_string();
        }
    }
    "-".to_string()
}

// ---------------------------------------------------------------------------
// query builders
// ---------------------------------------------------------------------------

/// Query for `GET /search/public-repos`.
///
/// `desc` is the inverse of `--asc`; the API defaults to descending, so the
/// parameter is always emitted rather than left to a server-side default.
fn repo_search_query(
    key: &str,
    flags: &Option<String>,
    flags_match: &Option<String>,
    order_by: &Option<String>,
    asc: bool,
    top: i64,
) -> Vec<(&'static str, String)> {
    vec![
        ("key", key.to_string()),
        ("flags", flags.clone().unwrap_or_default()),
        ("flags_match", flags_match.clone().unwrap_or_default()),
        ("order_by", order_by.clone().unwrap_or_default()),
        ("desc", (!asc).to_string()),
        ("topN", top.to_string()),
    ]
}

/// Query for `GET /ranks/repo/{period}`; `date_param` is that period's own
/// date key — `date`, `start`, `month`, or `year`.
fn trending_query(
    language: &Option<String>,
    flags: &Option<String>,
    date_param: &'static str,
    date: &str,
    top: i64,
) -> Vec<(&'static str, String)> {
    vec![
        ("language", language.clone().unwrap_or_default()),
        ("flags", flags.clone().unwrap_or_default()),
        (date_param, date.to_string()),
        ("topN", top.to_string()),
    ]
}

/// Query for `GET /{repo}/-/knowledge/base/query`.
///
/// `top_k` and `score_threshold` fall back to server-side defaults, so they
/// are sent as empty strings for `collect_query` to drop.
fn kb_query(
    query: &str,
    top_k: Option<i64>,
    score_threshold: Option<f64>,
    metadata_filter: &Option<String>,
) -> Vec<(&'static str, String)> {
    vec![
        ("query", query.to_string()),
        ("top_k", top_k.map(|n| n.to_string()).unwrap_or_default()),
        (
            "score_threshold",
            score_threshold.map(|v| v.to_string()).unwrap_or_default(),
        ),
        (
            "metadata_filtering_conditions",
            metadata_filter.clone().unwrap_or_default(),
        ),
    ]
}

// ---------------------------------------------------------------------------
// small helpers
// ---------------------------------------------------------------------------

/// `None` or an empty string render as `-`, matching the rest of the CLI.
pub(crate) fn dash(value: Option<&str>) -> &str {
    match value.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s,
        None => "-",
    }
}

/// Collapse whitespace so a multi-line chunk fits on one table row.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `0.42` for scores, `-` when the platform omitted one.
fn format_score(score: Option<f64>) -> String {
    match score {
        Some(v) => format!("{v:.4}"),
        None => "-".to_string(),
    }
}

/// Signed increments read better than bare numbers: `+3`, `-1`, `-`.
fn signed(value: Option<i64>) -> String {
    match value {
        Some(v) if v > 0 => format!("+{v}"),
        Some(v) => v.to_string(),
        None => "-".to_string(),
    }
}

/// Resolve the top-N cap: an explicit `--top`, else `--limit`, else `default`.
///
/// `max` is the endpoint's documented ceiling (100 for search and rankings,
/// 20 for NPC search), so an oversized request is clamped rather than
/// rejected by the server. A zero or absent value falls back to `default` so
/// the server applies its own documented default.
fn top_n(top: Option<i64>, limit: Option<usize>, default: i64, max: i64) -> i64 {
    let requested = match top.filter(|n| *n > 0).or(limit.map(|n| n as i64)) {
        Some(n) => n,
        None => return default.min(max),
    };
    requested.clamp(1, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_endpoint_maps_periods() {
        assert_eq!(
            rank_endpoint("daily").unwrap(),
            ("/ranks/repo/daily", "date")
        );
        assert_eq!(
            rank_endpoint("weekly").unwrap(),
            ("/ranks/repo/weekly", "start")
        );
        assert_eq!(
            rank_endpoint("monthly").unwrap(),
            ("/ranks/repo/monthly", "month")
        );
        assert_eq!(
            rank_endpoint("annual").unwrap(),
            ("/ranks/repo/annual", "year")
        );
    }

    #[test]
    fn top_n_prefers_top_then_limit_then_default() {
        assert_eq!(top_n(Some(5), None, 10, 100), 5);
        assert_eq!(top_n(Some(5), Some(50), 10, 100), 5);
        assert_eq!(top_n(None, Some(20), 10, 100), 20);
        assert_eq!(top_n(None, None, 10, 100), 10);
        // The default itself is clamped to the endpoint ceiling.
        assert_eq!(top_n(None, None, 10, 5), 5);
    }

    #[test]
    fn top_n_clamps_zero_and_oversized_values() {
        assert_eq!(top_n(Some(0), None, 10, 100), 10);
        assert_eq!(top_n(Some(0), Some(7), 10, 100), 7);
        assert_eq!(top_n(Some(-3), None, 10, 100), 10);
        assert_eq!(top_n(Some(500), None, 10, 100), 100);
    }

    #[test]
    fn endpoint_top_ceilings_match_the_openapi() {
        // Assert the ceilings are enforced through top_n rather than restating
        // the constants: each endpoint's maximum is the clamp bound.
        assert_eq!(
            top_n(Some(500), None, DEFAULT_TOP_SEARCH, MAX_TOP_SEARCH),
            MAX_TOP_SEARCH
        );
        assert_eq!(
            top_n(Some(500), None, DEFAULT_TOP_RANK, MAX_TOP_RANK),
            MAX_TOP_RANK
        );
        assert_eq!(
            top_n(Some(500), None, DEFAULT_TOP_NPC, MAX_TOP_NPC),
            MAX_TOP_NPC
        );
        // Defaults stay within their ceilings.
        assert_eq!(
            top_n(None, None, DEFAULT_TOP_SEARCH, MAX_TOP_SEARCH),
            DEFAULT_TOP_SEARCH
        );
        assert_eq!(
            top_n(None, None, DEFAULT_TOP_RANK, MAX_TOP_RANK),
            DEFAULT_TOP_RANK
        );
        assert_eq!(
            top_n(None, None, DEFAULT_TOP_NPC, MAX_TOP_NPC),
            DEFAULT_TOP_NPC
        );
    }

    #[test]
    fn dash_renders_missing_and_blank_as_placeholder() {
        assert_eq!(dash(None), "-");
        assert_eq!(dash(Some("")), "-");
        assert_eq!(dash(Some("  ")), "-");
        assert_eq!(dash(Some("Rust")), "Rust");
    }

    #[test]
    fn signed_increments_carry_a_sign() {
        assert_eq!(signed(Some(3)), "+3");
        assert_eq!(signed(Some(-2)), "-2");
        assert_eq!(signed(Some(0)), "0");
        assert_eq!(signed(None), "-");
    }

    #[test]
    fn format_score_is_fixed_precision_or_placeholder() {
        assert_eq!(format_score(Some(0.5)), "0.5000");
        assert_eq!(format_score(Some(1.0)), "1.0000");
        assert_eq!(format_score(None), "-");
    }

    #[test]
    fn one_line_collapses_newlines_and_runs_of_space() {
        assert_eq!(one_line("a\n b\t  c"), "a b c");
        assert_eq!(one_line(""), "");
    }

    #[test]
    fn kb_source_reads_common_metadata_keys() {
        let md = serde_json::json!({"source": "docs/a.md", "page": 3});
        assert_eq!(kb_source(Some(&md)), "docs/a.md");
        assert_eq!(
            kb_source(Some(&serde_json::json!({"path": "b.md"}))),
            "b.md"
        );
        assert_eq!(kb_source(Some(&serde_json::json!({}))), "-");
        assert_eq!(kb_source(None), "-");
    }

    #[test]
    fn full_name_falls_back_without_panicking() {
        let empty = SearchRepo::default();
        assert_eq!(empty.full_name(), "-");
        let named = SearchRepo {
            name: Some("cnb-cli".into()),
            ..SearchRepo::default()
        };
        assert_eq!(named.full_name(), "cnb-cli");
        let ranked = RankEntry {
            path: Some("cnb/cnb-cli".into()),
            ..RankEntry::default()
        };
        assert_eq!(ranked.full_name(), "cnb/cnb-cli");
    }

    #[test]
    fn repo_search_query_defaults_to_descending() {
        let query = repo_search_query("cnb", &None, &None, &None, false, 10);
        let map = crate::api::client::query_map(&query);
        assert_eq!(map.get("key").map(String::as_str), Some("cnb"));
        assert_eq!(map.get("desc").map(String::as_str), Some("true"));
        assert_eq!(map.get("topN").map(String::as_str), Some("10"));
        // Unset optional params collapse to "" and are dropped on the wire.
        assert!(!map.contains_key("flags"));
        assert!(!map.contains_key("flags_match"));
        assert!(!map.contains_key("order_by"));
    }

    #[test]
    fn repo_search_query_passes_filters_and_ascending() {
        let query = repo_search_query(
            "cnb",
            &Some("NPC".to_string()),
            &Some("union".to_string()),
            &Some("stars".to_string()),
            true,
            50,
        );
        let map = crate::api::client::query_map(&query);
        assert_eq!(map.get("flags").map(String::as_str), Some("NPC"));
        assert_eq!(map.get("flags_match").map(String::as_str), Some("union"));
        assert_eq!(map.get("order_by").map(String::as_str), Some("stars"));
        assert_eq!(map.get("desc").map(String::as_str), Some("false"));
        assert_eq!(map.get("topN").map(String::as_str), Some("50"));
    }

    #[test]
    fn trending_query_uses_the_periods_own_date_key() {
        let query = trending_query(
            &Some("Rust".to_string()),
            &None,
            rank_endpoint("weekly").unwrap().1,
            "20260824",
            25,
        );
        let map = crate::api::client::query_map(&query);
        assert_eq!(map.get("language").map(String::as_str), Some("Rust"));
        assert_eq!(map.get("start").map(String::as_str), Some("20260824"));
        assert!(!map.contains_key("date"));
        assert_eq!(map.get("topN").map(String::as_str), Some("25"));
    }

    #[test]
    fn kb_query_drops_unset_optional_params() {
        let query = kb_query("how do I deploy", None, None, &None);
        let map = crate::api::client::query_map(&query);
        assert_eq!(
            map.get("query").map(String::as_str),
            Some("how do I deploy")
        );
        assert!(!map.contains_key("top_k"));
        assert!(!map.contains_key("score_threshold"));
        assert!(!map.contains_key("metadata_filtering_conditions"));

        let full = kb_query("q", Some(3), Some(0.5), &Some("{}".to_string()));
        let map = crate::api::client::query_map(&full);
        assert_eq!(map.get("top_k").map(String::as_str), Some("3"));
        assert_eq!(map.get("score_threshold").map(String::as_str), Some("0.5"));
        assert_eq!(
            map.get("metadata_filtering_conditions").map(String::as_str),
            Some("{}")
        );
    }

    #[test]
    fn models_tolerate_missing_and_unexpected_fields() {
        let repo: SearchRepo = serde_json::from_str(r#"{"path":"a/b","surprise":1}"#).unwrap();
        assert_eq!(repo.full_name(), "a/b");
        assert!(repo.star_count.is_none());

        let rank: RankResult = serde_json::from_str(
            r#"{"rank_list":[{"path":"a/b","increase_star":2}],"updated_at":"2026-08-28"}"#,
        )
        .unwrap();
        assert_eq!(rank.rank_list.len(), 1);
        assert_eq!(rank.updated_at.as_deref(), Some("2026-08-28"));

        let langs: LanguageList =
            serde_json::from_str(r#"{"rank_type":"daily","language":["Rust","Go"]}"#).unwrap();
        assert_eq!(langs.language, vec!["Rust".to_string(), "Go".to_string()]);
        assert_eq!(langs.date, None);

        let hit: KnowledgeHit =
            serde_json::from_str(r#"{"chunk":"hi","score":0.25,"metadata":{"source":"x"}}"#)
                .unwrap();
        assert_eq!(hit.chunk.as_deref(), Some("hi"));
        assert_eq!(hit.score, Some(0.25));

        let npc: NpcHit = serde_json::from_str(r#"{"name":"bot","slug":"a/b"}"#).unwrap();
        assert_eq!(npc.name.as_deref(), Some("bot"));
        assert_eq!(npc.score, None);
    }
}
