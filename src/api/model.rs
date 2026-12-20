//! Response models for the CNB OpenAPI.
//!
//! Types derive `Serialize` for `--json` output and tolerate omitted or extra
//! fields because CNB evolves payloads without versioning.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// Minimal author or user reference embedded in most resources.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct User {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_npc: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub freeze: Option<bool>,
}

impl User {
    pub fn login(&self) -> &str {
        self.username
            .as_deref()
            .or(self.nickname.as_deref())
            .unwrap_or("unknown")
    }
}

/// Repository returned by list and detail endpoints.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Repository {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    pub name: String,
    /// Full slug, e.g. `cnb/cnb-cli`.
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(alias = "visibility_level", skip_serializing_if = "Option::is_none")]
    pub visibility: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub star_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fork_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fork: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pushed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(
        deserialize_with = "deserialize_topics",
        skip_serializing_if = "Option::is_none"
    )]
    pub topics: Option<Vec<String>>,
}

/// Accept `null`, `""` (`None`), comma/whitespace-separated strings, or string arrays.
fn deserialize_topics<'de, D>(deserializer: D) -> Result<Option<Vec<String>>, D::Error>
where
    D: Deserializer<'de>,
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
            let cleaned = list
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
            Ok((!items.is_empty()).then_some(items))
        }
    }
}

impl Repository {
    pub fn full_name(&self) -> String {
        if !self.path.is_empty() {
            return self.path.clone();
        }
        self.web_url
            .as_deref()
            .and_then(url_tail)
            .unwrap_or_else(|| self.name.clone())
    }

    pub fn url(&self) -> String {
        self.web_url
            .clone()
            .unwrap_or_else(|| format!("https://cnb.cool/{}", self.full_name()))
    }
}

fn url_tail(web_url: &str) -> Option<String> {
    let trimmed = web_url
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    let mut parts = trimmed.split('/').skip(1);
    let owner = parts.next()?;
    let name = parts.next()?;
    (!owner.is_empty() && !name.is_empty()).then(|| format!("{owner}/{name}"))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PullRequest {
    /// PR numbers are strings in this API (e.g. `"42"`).
    pub number: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<User>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<PullRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<PullRef>,
    pub labels: Vec<Label>,
    pub assignees: Vec<User>,
    pub reviewers: Vec<User>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_merged: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_wip: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_force_merged: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mergeable_state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_acted_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<Repository>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_on: Option<String>,
}

impl PullRequest {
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
        self.head.as_ref().map_or("?", |r| r.ref_.as_str())
    }

    pub fn base_ref(&self) -> &str {
        self.base.as_ref().map_or("?", |r| r.ref_.as_str())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PullRef {
    #[serde(rename = "ref")]
    pub ref_: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<Repository>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Issue {
    pub number: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<User>,
    pub labels: Vec<Label>,
    pub assignees: Vec<User>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_acted_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invisible: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Label {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Comment {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<User>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

impl Comment {
    pub fn id_string(&self) -> String {
        value_id_string(self.id.as_ref())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Review {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<User>,
    /// `approve`, `comment`, `request_changes`, or `pending`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PullFile {
    pub filename: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub additions: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deletions: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changes: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blob_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Release {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prerelease: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_latest: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<User>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag_commitish: Option<String>,
    pub assets: Vec<ReleaseAsset>,
}

impl Release {
    pub fn id_string(&self) -> String {
        value_id_string(self.id.as_ref())
    }

    pub fn display_name(&self) -> &str {
        self.name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or(self.tag_name.as_deref())
            .unwrap_or("(untitled)")
    }
}

fn value_id_string(id: Option<&Value>) -> String {
    match id {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ReleaseAsset {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_download_url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Branch {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protected: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Tag {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Commit {
    pub sha: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<CommitInner>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<User>,
    #[serde(skip_serializing_if = "Option::is_none")]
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
        if let Some(name) = self
            .commit
            .as_ref()
            .and_then(|inner| inner.author.as_ref())
            .and_then(|a| a.name.as_deref())
        {
            return name;
        }
        self.author.as_ref().map_or("unknown", User::login)
    }

    pub fn short_sha(&self) -> &str {
        &self.sha[..self.sha.floor_char_boundary(8)]
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CommitInner {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<CommitPerson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub committer: Option<CommitPerson>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CommitPerson {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PipelineRun {
    /// Build serial number used by most build endpoints.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sn: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pipeline_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build_number: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(rename = "targetRef", skip_serializing_if = "Option::is_none")]
    pub target_ref: Option<String>,
    #[serde(rename = "sourceRef", skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
    #[serde(rename = "createTime", skip_serializing_if = "Option::is_none")]
    pub create_time: Option<String>,
    #[serde(rename = "startTime", skip_serializing_if = "Option::is_none")]
    pub start_time: Option<String>,
    #[serde(rename = "endTime", skip_serializing_if = "Option::is_none")]
    pub end_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(rename = "userName", skip_serializing_if = "Option::is_none")]
    pub user_name: Option<String>,
    #[serde(alias = "buildLogUrl", skip_serializing_if = "Option::is_none")]
    pub web_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nick_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pipeline_total_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pipeline_success_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pipeline_fail_count: Option<i64>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl PipelineRun {
    pub fn sn_string(&self) -> String {
        self.sn
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.pipeline_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("-")
            .to_string()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Statuses {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    pub statuses: Vec<StatusItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StatusItem {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sn: Option<String>,
}

/// Entry returned by the contents API (file or directory listing).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Content {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    pub entries: Vec<Content>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lfs_oid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lfs_size: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lfs_download_url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BuildStatus {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(rename = "pipelinesStatus", skip_serializing_if = "Option::is_none")]
    pub pipelines_status: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BuildStage {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
    #[serde(rename = "startTime", skip_serializing_if = "Option::is_none")]
    pub start_time: Option<i64>,
    #[serde(rename = "endTime", skip_serializing_if = "Option::is_none")]
    pub end_time: Option<i64>,
    pub content: Vec<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StartBuild {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sn: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub success: Option<bool>,
    #[serde(rename = "buildLogUrl", skip_serializing_if = "Option::is_none")]
    pub build_log_url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Organization {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remark: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub_group_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub_repo_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_level: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MergeResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merged: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Account {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_npc: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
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

/// Diff between two commits from `GET /-/git/compare/{base}...{head}`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Compare {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_commits: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ahead_by: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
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
        let pr: PullRequest =
            serde_json::from_str(r#"{"number":"1","created_at":"t","comment_count":3}"#).unwrap();
        assert_eq!(pr.created_at.as_deref(), Some("t"));
        assert_eq!(pr.comment_count, Some(3));
    }
}
