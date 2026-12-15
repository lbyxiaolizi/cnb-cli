//! Request and response models for CNB Cloud-Native Workspaces (`Workspace` & `Build` OpenAPI).
//!
//! Every response model uses `#[serde(default)]` and tolerates explicit JSON
//! `null` values on collection fields so server-side additions or empty Go
//! slices/maps never fail deserialization.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};

/// Deserialize explicit JSON `null` as `T::default()` (Go slices/maps often
/// serialize `nil` as `null` rather than `[]` or `{}`).
fn de_null_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    let opt = Option::<T>::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}

/// Pagination metadata nested inside [`WorkspaceListResult`] (`dto.WorkspacePageInfo`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkspacePageInfo {
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// One cloud-native workspace record returned by `GET /workspace/list` (`dto.WorkspaceInfo`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkspaceInfo {
    pub branch: Option<String>,
    pub commit_count: Option<i64>,
    pub create_time: Option<String>,
    pub duration: Option<i64>,
    pub file_count: Option<i64>,
    pub file_list: Option<String>,
    pub latest_sha: Option<String>,
    pub pipeline_id: Option<String>,
    pub remote_stash_count: Option<i64>,
    pub repo_url: Option<String>,
    pub restore_id: Option<String>,
    pub slug: Option<String>,
    pub sn: Option<String>,
    pub ssh: Option<bool>,
    pub status: Option<String>,
    pub workspace: Option<String>,
}

impl WorkspaceInfo {
    /// Primary identifier for stop/delete/detail calls (`sn`, falling back to `pipeline_id`).
    pub fn primary_sn(&self) -> Option<&str> {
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
    }

    /// True when the workspace is currently `running`.
    pub fn is_running(&self) -> bool {
        self.status
            .as_deref()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("running"))
    }

    /// True when the workspace has backed-up uncommitted files, commits, or
    /// stashes that have NOT yet been restored into a successor workspace.
    ///
    /// Per CNB's file-keeper semantics, `restore_id` is empty until a rebuild
    /// consumes the backup; deleting a record with un-restored backups risks
    /// losing its periodic backup archive unless `--force` is passed.
    pub fn has_unrestored_backup(&self) -> bool {
        let restored = self
            .restore_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty());
        if restored {
            return false;
        }
        self.file_count.unwrap_or(0) > 0
            || self.commit_count.unwrap_or(0) > 0
            || self.remote_stash_count.unwrap_or(0) > 0
    }
}

/// Paginated response of `GET /workspace/list` (`dto.WorkspaceListResult`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkspaceListResult {
    #[serde(rename = "hasMore", alias = "has_more")]
    pub has_more: Option<bool>,
    #[serde(default, deserialize_with = "de_null_default")]
    pub list: Vec<WorkspaceInfo>,
    #[serde(rename = "pageInfo", alias = "page_info")]
    pub page_info: Option<WorkspacePageInfo>,
    pub total: Option<i64>,
}

/// Request body for `POST /{repo}/-/workspace/start` (`dto.StartWorkspaceReq`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct StartWorkspaceReq {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
    pub ref_: Option<String>,
}

/// Response body of `POST /{repo}/-/workspace/start` (`dto.StartWorkspaceResult`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct StartWorkspaceResult {
    #[serde(rename = "buildLogUrl", alias = "build_log_url")]
    pub build_log_url: Option<String>,
    pub message: Option<String>,
    pub sn: Option<String>,
    pub url: Option<String>,
}

/// Access endpoints & IDE URI schemes returned by `GET /{repo}/-/workspace/detail/{sn}`
/// (`dto.WorkspaceDetailResult`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkspaceDetailResult {
    pub antigravity: Option<String>,
    pub codebuddy: Option<String>,
    pub codebuddycn: Option<String>,
    pub codebuddyweb: Option<String>,
    pub cursor: Option<String>,
    #[serde(default, deserialize_with = "de_null_default")]
    pub jetbrains: BTreeMap<String, String>,
    #[serde(rename = "jumpUrl", alias = "jump_url")]
    pub jump_url: Option<String>,
    pub qoder: Option<String>,
    #[serde(rename = "remoteSsh", alias = "remote_ssh")]
    pub remote_ssh: Option<String>,
    pub ssh: Option<String>,
    pub trae: Option<String>,
    #[serde(rename = "trae-cn", alias = "trae_cn")]
    pub trae_cn: Option<String>,
    pub vscode: Option<String>,
    #[serde(rename = "vscode-insiders", alias = "vscode_insiders")]
    pub vscode_insiders: Option<String>,
    pub webide: Option<String>,
    pub windsurf: Option<String>,
    #[serde(rename = "windsurf-next", alias = "windsurf_next")]
    pub windsurf_next: Option<String>,
    pub zed: Option<String>,
}

impl WorkspaceDetailResult {
    /// True once the workspace container has published at least one usable
    /// SSH, WebIDE, or desktop IDE connection endpoint.
    pub fn is_ready(&self) -> bool {
        [
            self.ssh.as_deref(),
            self.remote_ssh.as_deref(),
            self.webide.as_deref(),
            self.vscode.as_deref(),
            self.vscode_insiders.as_deref(),
            self.cursor.as_deref(),
            self.windsurf.as_deref(),
            self.windsurf_next.as_deref(),
            self.zed.as_deref(),
            self.antigravity.as_deref(),
            self.codebuddy.as_deref(),
            self.codebuddycn.as_deref(),
            self.codebuddyweb.as_deref(),
            self.trae.as_deref(),
            self.trae_cn.as_deref(),
            self.qoder.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|s| !s.trim().is_empty())
            || !self.jetbrains.is_empty()
    }

    /// True when an SSH command or `remoteSsh` host string is available.
    pub fn has_ssh(&self) -> bool {
        self.ssh.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self
                .remote_ssh
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
    }
}

/// Request body for `POST /workspace/stop` (`dto.WorkspaceStopReq`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkspaceStopReq {
    #[serde(
        rename = "pipelineId",
        alias = "pipeline_id",
        skip_serializing_if = "Option::is_none"
    )]
    pub pipeline_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sn: Option<String>,
}

/// Response body of `POST /workspace/stop` (`dto.WorkspaceStopResult`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkspaceStopResult {
    #[serde(rename = "buildLogUrl", alias = "build_log_url")]
    pub build_log_url: Option<String>,
    pub message: Option<String>,
    pub sn: Option<String>,
}

/// Request body for `POST /workspace/delete` (`dto.WorkspaceDeleteReq`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkspaceDeleteReq {
    #[serde(
        rename = "pipelineId",
        alias = "pipeline_id",
        skip_serializing_if = "Option::is_none"
    )]
    pub pipeline_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sn: Option<String>,
}

/// Response body of `POST /workspace/delete` (`dto.WorkspaceDeleteResult`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkspaceDeleteResult {
    pub code: Option<i64>,
    pub message: Option<String>,
}

/// Request body for `POST /{repo}/-/build/start` (`dto.StartBuildReq`),
/// including inline `.cnb.yml` `config` used for dynamic compute/GPU workspaces
/// and cloud image pre-builds.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct StartBuildReq {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    pub event: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_detail_deserializes_all_ide_fields_and_null_jetbrains() {
        let raw = r#"{
            "antigravity": "antigravity://vscode-remote/ssh-remote+cnb/workspace",
            "codebuddy": "codebuddy://vscode-remote/ssh-remote+cnb/workspace",
            "codebuddycn": "codebuddycn://vscode-remote/ssh-remote+cnb/workspace",
            "codebuddyweb": "https://ws.cnb.space/cb",
            "cursor": "cursor://vscode-remote/ssh-remote+cnb/workspace",
            "jetbrains": null,
            "jumpUrl": "https://cnb.cool/org/repo/-/workspace/cnb-123",
            "qoder": "qoder://vscode-remote/ssh-remote+cnb/workspace",
            "remoteSsh": "cnb-123@cnb.space:2201",
            "ssh": "ssh -p 2201 cnb-123@cnb.space",
            "trae": "trae://vscode-remote/ssh-remote+cnb/workspace",
            "trae-cn": "trae-cn://vscode-remote/ssh-remote+cnb/workspace",
            "vscode": "vscode://vscode-remote/ssh-remote+cnb/workspace",
            "vscode-insiders": "vscode-insiders://vscode-remote/ssh-remote+cnb/workspace",
            "webide": "https://ws.cnb.space/?folder=/workspace",
            "windsurf": "windsurf://vscode-remote/ssh-remote+cnb/workspace",
            "windsurf-next": "windsurf-next://vscode-remote/ssh-remote+cnb/workspace",
            "zed": "zed://ssh/cnb-123@cnb.space:2201/workspace"
        }"#;
        let detail: WorkspaceDetailResult = serde_json::from_str(raw).unwrap();
        assert!(detail.is_ready());
        assert!(detail.has_ssh());
        assert!(detail.jetbrains.is_empty());
        assert_eq!(
            detail.vscode_insiders.as_deref(),
            Some("vscode-insiders://vscode-remote/ssh-remote+cnb/workspace")
        );
        assert_eq!(
            detail.windsurf_next.as_deref(),
            Some("windsurf-next://vscode-remote/ssh-remote+cnb/workspace")
        );
        assert_eq!(
            detail.trae_cn.as_deref(),
            Some("trae-cn://vscode-remote/ssh-remote+cnb/workspace")
        );
        assert_eq!(detail.remote_ssh.as_deref(), Some("cnb-123@cnb.space:2201"));
    }

    #[test]
    fn workspace_list_handles_null_list_and_backup_detection() {
        let empty: WorkspaceListResult =
            serde_json::from_str(r#"{"total":0,"hasMore":false,"list":null}"#).unwrap();
        assert!(empty.list.is_empty());
        assert_eq!(empty.total, Some(0));

        let un_restored = WorkspaceInfo {
            sn: Some("cnb-1".into()),
            file_count: Some(2),
            restore_id: Some(String::new()),
            status: Some("closed".into()),
            ..WorkspaceInfo::default()
        };
        assert!(un_restored.has_unrestored_backup());

        let restored = WorkspaceInfo {
            sn: Some("cnb-1".into()),
            file_count: Some(2),
            restore_id: Some("pipe-restored".into()),
            status: Some("closed".into()),
            ..WorkspaceInfo::default()
        };
        assert!(!restored.has_unrestored_backup());
    }
}
