//! Response models for the CNB OpenAPI.
//!
//! Fields are typed where the platform contract is stable and marked
//! `#[serde(default)]` where the API legitimately omits them. Everything
//! derives `Serialize` so `--json` can emit the full payload, and every type
//! tolerates unknown/extra fields — CNB adds fields without versioning.

use serde::{Deserialize, Serialize};

/// Minimal author/user reference embedded in most resources.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct User {
    pub id: Option<serde_json::Value>,
    pub username: Option<String>,
    pub nickname: Option<String>,
    pub avatar: Option<String>,
    pub email: Option<String>,
    pub is_npc: Option<bool>,
    pub freeze: Option<bool>,
}

impl User {
    /// Best available display handle: nickname, else username, else `unknown`.
    pub fn login(&self) -> &str {
        self.username
            .as_deref()
            .or(self.nickname.as_deref())
            .unwrap_or("unknown")
    }
}

/// A repository as returned by list endpoints.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Repository {
    pub id: Option<serde_json::Value>,
    pub name: String,
    /// Full slug, e.g. `cnb/cnb-cli`.
    pub path: String,
    pub web_url: Option<String>,
    pub description: Option<String>,
    #[serde(default, alias = "visibility_level")]
    pub visibility: Option<String>,
    pub default_branch: Option<String>,
    pub star_count: Option<i64>,
    pub fork_count: Option<i64>,
    pub archived: Option<bool>,
    pub fork: Option<bool>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub pushed_at: Option<String>,
    pub language: Option<String>,
    pub license: Option<String>,
    #[serde(default, deserialize_with = "deserialize_topics")]
    pub topics: Option<Vec<String>>,
}

/// Accept `null`, `""` (`None`), comma/whitespace-separated strings (`"a,b"`),
/// or JSON string arrays (`["a", "b"]`) for `Repository.topics`.
fn deserialize_topics<'de, D>(deserializer: D) -> Result<Option<Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum TopicsWire {
        List(Vec<String>),
        Text(String),
    }

    match Option::<TopicsWire>::deserialize(deserializer)? {
        None => Ok(None),
        Some(TopicsWire::List(list)) => {
            let cleaned: Vec<String> = list
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            Ok(Some(cleaned))
        }
        Some(TopicsWire::Text(raw)) => {
            let items: Vec<String> = raw
                .split(|c: char| c == ',' || c.is_whitespace())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            if items.is_empty() {
                Ok(None)
            } else {
                Ok(Some(items))
            }
        }
    }
}

impl Repository {
    /// `owner/name`, falling back to `path` when the shape is unusual.
    pub fn full_name(&self) -> String {
        if !self.path.is_empty() {
            return self.path.clone();
        }
        match self.web_url.as_deref().and_then(url_tail) {
            Some(slug) => slug,
            None => self.name.clone(),
        }
    }

    pub fn url(&self) -> String {
        self.web_url
            .clone()
            .unwrap_or_else(|| format!("https://cnb.cool/{}", self.full_name()))
    }
}

/// `https://cnb.cool/foo/bar` → `foo/bar`.
fn url_tail(web_url: &str) -> Option<String> {
    let trimmed = web_url
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    let mut parts = trimmed.split('/').skip(1);
    let owner = parts.next()?;
    let name = parts.next()?;
    if owner.is_empty() || name.is_empty() {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

/// Pull request list entry.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PullRequest {
    /// PR numbers are strings in this API ("42"), not integers.
    pub number: String,
    pub title: String,
    pub body: Option<String>,
    pub state: Option<String>,
    pub author: Option<User>,
    pub head: Option<PullRef>,
    pub base: Option<PullRef>,
    pub labels: Vec<Label>,
    pub assignees: Vec<User>,
    pub reviewers: Vec<User>,
    pub is_merged: Option<bool>,
    pub is_wip: Option<bool>,
    pub is_force_merged: Option<bool>,
    pub mergeable_state: Option<String>,
    pub comment_count: Option<i64>,
    pub review_count: Option<i64>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub last_acted_at: Option<String>,
    pub repo: Option<Repository>,
    pub blocked_on: Option<String>,
}

impl PullRequest {
    /// `open`, `merged`, `closed`, or `draft`.
    pub fn display_state(&self) -> &str {
        if self.is_merged == Some(true) {
            return "merged";
        }
        if self.is_wip == Some(true) {
            return "draft";
        }
        match self.state.as_deref() {
            Some("open") => "open",
            Some("closed") => "closed",
            Some(other) => other,
            None => "unknown",
        }
    }

    pub fn head_ref(&self) -> &str {
        self.head.as_ref().map(|r| r.ref_.as_str()).unwrap_or("?")
    }

    pub fn base_ref(&self) -> &str {
        self.base.as_ref().map(|r| r.ref_.as_str()).unwrap_or("?")
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PullRef {
    #[serde(rename = "ref")]
    pub ref_: String,
    pub sha: Option<String>,
    pub repo: Option<Repository>,
}

/// Issue list entry.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Issue {
    pub number: String,
    pub title: String,
    pub body: Option<String>,
    pub state: Option<String>,
    pub state_reason: Option<String>,
    pub author: Option<User>,
    pub labels: Vec<Label>,
    pub assignees: Vec<User>,
    pub priority: Option<String>,
    pub comment_count: Option<i64>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub closed_at: Option<String>,
    pub last_acted_at: Option<String>,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub invisible: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Label {
    pub id: Option<serde_json::Value>,
    pub name: String,
    pub color: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Comment {
    pub id: Option<serde_json::Value>,
    pub body: Option<String>,
    pub author: Option<User>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

impl Comment {
    pub fn id_string(&self) -> String {
        match &self.id {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(serde_json::Value::Number(n)) => n.to_string(),
            _ => String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Review {
    pub id: Option<serde_json::Value>,
    pub body: Option<String>,
    pub author: Option<User>,
    /// `approve`, `comment`, `request_changes`, `pending`.
    pub state: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PullFile {
    pub filename: String,
    pub status: Option<String>,
    pub additions: Option<i64>,
    pub deletions: Option<i64>,
    pub changes: Option<i64>,
    pub patch: Option<String>,
    pub blob_url: Option<String>,
    pub raw_url: Option<String>,
    pub sha: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Release {
    pub id: Option<serde_json::Value>,
    pub name: Option<String>,
    pub tag_name: Option<String>,
    pub body: Option<String>,
    pub draft: Option<bool>,
    pub prerelease: Option<bool>,
    pub is_latest: Option<bool>,
    pub author: Option<User>,
    pub created_at: Option<String>,
    pub published_at: Option<String>,
    pub updated_at: Option<String>,
    pub tag_commitish: Option<String>,
    pub assets: Vec<ReleaseAsset>,
}

impl Release {
    pub fn id_string(&self) -> String {
        match &self.id {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(serde_json::Value::Number(n)) => n.to_string(),
            _ => String::new(),
        }
    }

    pub fn display_name(&self) -> &str {
        self.name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or(self.tag_name.as_deref())
            .unwrap_or("(untitled)")
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ReleaseAsset {
    pub id: Option<serde_json::Value>,
    pub name: Option<String>,
    pub size: Option<i64>,
    pub download_count: Option<i64>,
    pub content_type: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub url: Option<String>,
    pub browser_download_url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Branch {
    pub name: String,
    pub protected: Option<bool>,
    pub locked: Option<bool>,
    pub commit: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Tag {
    pub name: String,
    pub target: Option<String>,
    pub target_type: Option<String>,
    pub message: Option<String>,
    pub commit: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Commit {
    pub sha: String,
    pub commit: Option<CommitInner>,
    pub author: Option<User>,
    pub committer: Option<User>,
}

impl Commit {
    pub fn message_head(&self) -> &str {
        let msg = self
            .commit
            .as_ref()
            .and_then(|c| c.message.as_deref())
            .unwrap_or("");
        msg.lines().next().unwrap_or("")
    }

    pub fn author_name(&self) -> &str {
        if let Some(inner) = &self.commit {
            if let Some(name) = inner.author.as_ref().and_then(|a| a.name.as_deref()) {
                return name;
            }
        }
        self.author.as_ref().map(|u| u.login()).unwrap_or("unknown")
    }

    pub fn short_sha(&self) -> &str {
        if self.sha.len() > 8 {
            &self.sha[..8]
        } else {
            &self.sha
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CommitInner {
    pub message: Option<String>,
    pub author: Option<CommitPerson>,
    pub committer: Option<CommitPerson>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CommitPerson {
    pub name: Option<String>,
    pub email: Option<String>,
    pub date: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PipelineRun {
    /// Build serial number, the handle used by most build endpoints.
    pub sn: Option<String>,
    pub pipeline_id: Option<String>,
    pub build_number: Option<serde_json::Value>,
    pub status: Option<String>,
    pub event: Option<String>,
    pub branch: Option<String>,
    pub sha: Option<String>,
    #[serde(rename = "targetRef")]
    pub target_ref: Option<String>,
    #[serde(rename = "sourceRef")]
    pub source_ref: Option<String>,
    pub title: Option<String>,
    pub message: Option<String>,
    pub duration: Option<i64>,
    #[serde(rename = "createTime")]
    pub create_time: Option<String>,
    #[serde(rename = "startTime")]
    pub start_time: Option<String>,
    #[serde(rename = "endTime")]
    pub end_time: Option<String>,
    pub user_id: Option<String>,
    #[serde(rename = "userName")]
    pub user_name: Option<String>,
    /// `dto.LogInfo` exposes the log page as `buildLogUrl`; `web_url` is kept
    /// for other shapes that may return it.
    #[serde(alias = "buildLogUrl")]
    pub web_url: Option<String>,
    pub commit_title: Option<String>,
    pub group_name: Option<String>,
    pub nick_name: Option<String>,
    pub event_url: Option<String>,
    pub source_slug: Option<String>,
    pub pipeline_total_count: Option<i64>,
    pub pipeline_success_count: Option<i64>,
    pub pipeline_fail_count: Option<i64>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl PipelineRun {
    /// `sn` when present, else the pipeline id, so rows are never blank.
    pub fn sn_string(&self) -> String {
        match self.sn.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(sn) => sn.to_string(),
            None => self
                .pipeline_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("-")
                .to_string(),
        }
    }
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Statuses {
    pub sha: Option<String>,
    pub state: Option<String>,
    pub statuses: Vec<StatusItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StatusItem {
    pub context: Option<String>,
    pub state: Option<String>,
    pub description: Option<String>,
    pub target_url: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

/// Entry returned by the contents API; may be a file or a directory listing.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Content {
    pub name: Option<String>,
    pub path: Option<String>,
    /// `file` or `dir`.
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub size: Option<i64>,
    pub sha: Option<String>,
    pub content: Option<String>,
    pub encoding: Option<String>,
    pub entries: Vec<Content>,
    #[serde(default)]
    pub lfs_oid: Option<String>,
    #[serde(default)]
    pub lfs_size: Option<i64>,
    #[serde(default)]
    pub lfs_download_url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BuildStatus {
    pub status: Option<String>,
    /// Map of pipeline name → per-pipeline status detail.
    #[serde(rename = "pipelinesStatus")]
    pub pipelines_status: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BuildStage {
    pub id: Option<String>,
    pub name: Option<String>,
    pub status: Option<String>,
    pub error: Option<String>,
    pub duration: Option<i64>,
    #[serde(rename = "startTime")]
    pub start_time: Option<i64>,
    #[serde(rename = "endTime")]
    pub end_time: Option<i64>,
    pub content: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StartBuild {
    pub sn: Option<String>,
    pub message: Option<String>,
    pub success: Option<bool>,
    #[serde(rename = "buildLogUrl")]
    pub build_log_url: Option<String>,
}

/// Organization / group.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Organization {
    pub id: Option<serde_json::Value>,
    pub name: Option<String>,
    pub path: Option<String>,
    pub remark: Option<String>,
    pub description: Option<String>,
    pub site: Option<String>,
    pub email: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub member_count: Option<i64>,
    pub sub_group_count: Option<i64>,
    pub sub_repo_count: Option<i64>,
    pub access_role: Option<String>,
}

impl Organization {
    pub fn slug(&self) -> &str {
        self.path.as_deref().or(self.name.as_deref()).unwrap_or("?")
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Member {
    pub username: Option<String>,
    pub nickname: Option<String>,
    pub avatar: Option<String>,
    pub access_level: Option<serde_json::Value>,
    pub role: Option<String>,
}

impl Member {
    pub fn login(&self) -> &str {
        self.username
            .as_deref()
            .or(self.nickname.as_deref())
            .unwrap_or("unknown")
    }
}

/// Result of a merge request.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MergeResult {
    pub merged: Option<bool>,
    pub message: Option<String>,
    pub sha: Option<String>,
}

/// Authenticated user, from `GET /user`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Account {
    pub username: Option<String>,
    pub nickname: Option<String>,
    pub email: Option<String>,
    pub avatar: Option<String>,
    pub is_npc: Option<bool>,
    pub freeze: Option<bool>,
}

impl Account {
    pub fn login(&self) -> &str {
        self.username
            .as_deref()
            .or(self.nickname.as_deref())
            .unwrap_or("unknown")
    }
}

/// Diff between two commits, from `GET /-/git/compare/{base}...{head}`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Compare {
    pub url: Option<String>,
    pub total_commits: Option<i64>,
    pub ahead_by: Option<i64>,
    pub behind_by: Option<i64>,
    pub commits: Vec<Commit>,
    pub files: Vec<PullFile>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr_state_prefers_merged_then_draft() {
        let mut pr = PullRequest {
            state: Some("open".into()),
            is_wip: Some(true),
            ..PullRequest::default()
        };
        assert_eq!(pr.display_state(), "draft");

        pr.is_wip = Some(false);
        pr.is_merged = Some(true);
        assert_eq!(pr.display_state(), "merged");
    }

    #[test]
    fn commit_message_head_takes_first_line() {
        let c = Commit {
            sha: "abcdef1234567890".into(),
            commit: Some(CommitInner {
                message: Some("subject line\n\nbody text".into()),
                ..CommitInner::default()
            }),
            ..Commit::default()
        };
        assert_eq!(c.message_head(), "subject line");
        assert_eq!(c.short_sha(), "abcdef12");
    }

    #[test]
    fn repo_full_name_falls_back_to_url() {
        let repo = Repository {
            web_url: Some("https://cnb.cool/cnb/cnb-cli.git".into()),
            ..Repository::default()
        };
        assert_eq!(repo.full_name(), "cnb/cnb-cli");
    }

    #[test]
    fn repository_decodes_live_cnb_topics_and_visibility_level() {
        let live: Repository = serde_json::from_str(
            r#"{
                "id": "12345",
                "name": "cnb-cli",
                "path": "lbyxiaolizi/cnb-cli",
                "visibility_level": "Public",
                "topics": ""
            }"#,
        )
        .unwrap();
        assert_eq!(live.full_name(), "lbyxiaolizi/cnb-cli");
        assert_eq!(live.visibility.as_deref(), Some("Public"));
        assert_eq!(live.topics, None);

        let csv: Repository =
            serde_json::from_str(r#"{"name":"cnb-cli","topics":"rust, cli  cnb"}"#).unwrap();
        assert_eq!(
            csv.topics,
            Some(vec!["rust".into(), "cli".into(), "cnb".into()])
        );

        let arr: Repository = serde_json::from_str(
            r#"{"name":"cnb-cli","topics":["rust","cli"],"visibility":"public"}"#,
        )
        .unwrap();
        assert_eq!(arr.topics, Some(vec!["rust".into(), "cli".into()]));
        assert_eq!(arr.visibility.as_deref(), Some("public"));

        let nul: Repository = serde_json::from_str(r#"{"name":"cnb-cli","topics":null}"#).unwrap();
        assert_eq!(nul.topics, None);
    }

    #[test]
    fn pr_number_is_a_string() {
        let pr: PullRequest = serde_json::from_str(r#"{"number":"42","title":"t"}"#).unwrap();
        assert_eq!(pr.number, "42");
    }

    #[test]
    fn missing_fields_never_fail_to_decode() {
        let issue: Issue = serde_json::from_str("{}").unwrap();
        assert_eq!(issue.number, "");
        assert!(issue.labels.is_empty());
    }

    // exist because every field is Option + #[serde(default)]: a missing
    // rename would fail silently as None rather than as a decode error.

    #[test]
    fn pipeline_run_reads_camel_case_wire_keys() {
        let raw = r#"{
            "sn":"cnb-1qa-abc",
            "sourceRef":"feature",
            "targetRef":"main",
            "createTime":"2026-08-28T10:00:00Z",
            "userName":"alice",
            "buildLogUrl":"https://cnb.cool/x/-/build/logs/1"
        }"#;
        let run: PipelineRun = serde_json::from_str(raw).unwrap();
        assert_eq!(run.sn.as_deref(), Some("cnb-1qa-abc"));
        assert_eq!(run.source_ref.as_deref(), Some("feature"));
        assert_eq!(run.target_ref.as_deref(), Some("main"));
        assert_eq!(run.create_time.as_deref(), Some("2026-08-28T10:00:00Z"));
        assert_eq!(run.user_name.as_deref(), Some("alice"));
        assert_eq!(
            run.web_url.as_deref(),
            Some("https://cnb.cool/x/-/build/logs/1")
        );
        assert_eq!(run.sn_string(), "cnb-1qa-abc");
    }

    #[test]
    fn build_structs_read_camel_case_wire_keys() {
        let status: BuildStatus =
            serde_json::from_str(r#"{"status":"success","pipelinesStatus":{"a":1}}"#).unwrap();
        assert_eq!(status.status.as_deref(), Some("success"));
        assert!(status.pipelines_status.is_some());

        let stage: BuildStage =
            serde_json::from_str(r#"{"name":"build","startTime":1,"endTime":2}"#).unwrap();
        assert_eq!(stage.start_time, Some(1));
        assert_eq!(stage.end_time, Some(2));

        let start: StartBuild =
            serde_json::from_str(r#"{"sn":"s1","buildLogUrl":"https://x/y"}"#).unwrap();
        assert_eq!(start.build_log_url.as_deref(), Some("https://x/y"));
    }

    #[test]
    fn snake_case_models_stay_snake_case() {
        // PRs, issues and releases are snake_case; renaming them would break
        // them just as surely.
        let pr: PullRequest =
            serde_json::from_str(r#"{"number":"1","created_at":"t","comment_count":3}"#).unwrap();
        assert_eq!(pr.created_at.as_deref(), Some("t"));
        assert_eq!(pr.comment_count, Some(3));
    }
}
