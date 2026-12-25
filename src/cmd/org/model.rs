use std::result;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::cmd::util;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Registry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub registry_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pkg_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used_size: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility_level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_push_time: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Mission {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility_level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CreateMissionRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CreatedMission {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MemberAccessLevel {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_level: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AccessLevelUnion {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inherit: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_privilege: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub write_privilege: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct QuotaItem {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VolumeQuota {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ci_in_sec: Option<QuotaItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ci_gpu_in_sec: Option<QuotaItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dev_in_sec: Option<QuotaItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dev_gpu_in_sec: Option<QuotaItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_in_byte: Option<QuotaItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object_in_byte: Option<QuotaItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credit_in_milli: Option<QuotaItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VolumeUsed {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ci_in_sec: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ci_gpu_in_sec: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dev_in_sec: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dev_gpu_in_sec: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_in_byte: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object_in_byte: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credit_in_milli: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoVolume {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_type: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_deleted: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct QuotaRow {
    pub resource: &'static str,
    pub used: i64,
    pub total: i64,
    pub free: i64,
}

impl QuotaRow {
    pub fn new(resource: &'static str, used: Option<i64>, item: Option<&QuotaItem>) -> Self {
        let total = item.and_then(|q| q.total).unwrap_or(0);
        let free = item.and_then(|q| q.free).unwrap_or(0);
        Self {
            resource,
            used: used.unwrap_or(0),
            total,
            free,
        }
    }
}

/// Settings payload shared by `GET` and `PUT /{slug}/-/settings`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_protection: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hide_members: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hide_sub_groups: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_private_repo_watermark: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npc_price_limit: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email_verification: Option<Vec<String>>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_values"
    )]
    pub values: Option<String>,
    // Read-only GET fields; emitting nulls on PUT asks the server to clear settings
    #[serde(skip_serializing)]
    pub can_show_members: Option<bool>,
    #[serde(skip_serializing)]
    pub can_show_sub_groups: Option<bool>,
    #[serde(skip_serializing)]
    pub can_show_watermark: Option<bool>,
    #[serde(skip_serializing)]
    pub root_group_protection: Option<bool>,
    #[serde(skip_serializing)]
    pub root_npc_price_limit: Option<i64>,
}

impl GroupSettings {
    pub fn has_updates(&self) -> bool {
        self.group_protection.is_some()
            || self.hide_members.is_some()
            || self.hide_sub_groups.is_some()
            || self.show_private_repo_watermark.is_some()
            || self.npc_price_limit.is_some()
            || self.email_verification.is_some()
            || self.values.is_some()
    }
}

// Some responses return `values` as an array instead of a comma-separated string
fn deserialize_values<'de, D>(deserializer: D) -> result::Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    match value {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s)),
        Value::Array(items) => {
            let parts: Vec<String> = items
                .iter()
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .collect();
            Ok(Some(parts.join(",")))
        }
        other => Ok(Some(other.to_string())),
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InheritMembers {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inherit_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<i64>,
    pub users: Vec<InheritMember>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InheritMember {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_level: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(skip)]
    pub inherit_path: Option<String>,
}

pub fn flatten_inherited(groups: Vec<InheritMembers>) -> Vec<InheritMember> {
    let mut out = Vec::new();
    for group in groups {
        for mut user in group.users {
            if user.inherit_path.is_none() {
                user.inherit_path.clone_from(&group.inherit_path);
            }
            out.push(user);
        }
    }

    out
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StarUsers {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub my_follow_count: Option<i64>,
    pub users: Vec<StarUser>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StarUser {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_follow: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stared_at: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct UpdateMembersRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_outside_collaborator: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct UpdateGroupRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remark: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wechat_mp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub readme_repo_path: Option<String>,
}

impl UpdateGroupRequest {
    pub fn is_empty(&self) -> bool {
        self.remark.is_none()
            && self.description.is_none()
            && self.site.is_none()
            && self.email.is_none()
            && self.domain.is_none()
            && self.wechat_mp.is_none()
            && self.readme_repo_path.is_none()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Artifact {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recent_pull_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag_total: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_push_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package_type: Option<String>,
}

impl Artifact {
    pub fn display_name(&self) -> &str {
        util::dash(
            self.name
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or(self.package.as_deref()),
        )
    }

    pub fn display_description(&self) -> &str {
        util::dash(
            self.description
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or(self.desc.as_deref()),
        )
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PackageDetail {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub docker: Option<Artifact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dockermodel: Option<Artifact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub helm: Option<Artifact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npm: Option<Artifact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub maven: Option<Artifact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ohpm: Option<Artifact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pypi: Option<Artifact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nuget: Option<Artifact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub composer: Option<Artifact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conan: Option<Artifact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cargo: Option<Artifact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generic: Option<Artifact>,
}

impl PackageDetail {
    pub fn for_type(&self, package_type: &str) -> Option<&Artifact> {
        let by_type = match package_type {
            "docker" => self.docker.as_ref(),
            "dockermodel" | "docker-model" => self.dockermodel.as_ref(),
            "helm" => self.helm.as_ref(),
            "npm" => self.npm.as_ref(),
            "maven" => self.maven.as_ref(),
            "ohpm" => self.ohpm.as_ref(),
            "pypi" => self.pypi.as_ref(),
            "nuget" => self.nuget.as_ref(),
            "composer" => self.composer.as_ref(),
            "conan" => self.conan.as_ref(),
            "cargo" => self.cargo.as_ref(),
            "generic" => self.generic.as_ref(),
            _ => None,
        };
        if by_type.is_some() {
            return by_type;
        }
        [
            self.docker.as_ref(),
            self.dockermodel.as_ref(),
            self.helm.as_ref(),
            self.npm.as_ref(),
            self.maven.as_ref(),
            self.ohpm.as_ref(),
            self.pypi.as_ref(),
            self.nuget.as_ref(),
            self.composer.as_ref(),
            self.conan.as_ref(),
            self.cargo.as_ref(),
            self.generic.as_ref(),
        ]
        .into_iter()
        .flatten()
        .next()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PackageTags {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    pub docker: Vec<Artifact>,
    pub dockermodel: Vec<Artifact>,
    pub helm: Vec<Artifact>,
    pub npm: Vec<Artifact>,
    pub maven: Vec<Artifact>,
    pub ohpm: Vec<Artifact>,
    pub pypi: Vec<Artifact>,
    pub nuget: Vec<Artifact>,
    pub composer: Vec<Artifact>,
    pub conan: Vec<Artifact>,
    pub cargo: Vec<Artifact>,
    pub generic: Vec<Artifact>,
}

impl PackageTags {
    pub fn tags_for(&self, package_type: &str) -> &[Artifact] {
        let by_type: Option<&[Artifact]> = match package_type {
            "docker" => Some(&self.docker),
            "dockermodel" | "docker-model" => Some(&self.dockermodel),
            "helm" => Some(&self.helm),
            "npm" => Some(&self.npm),
            "maven" => Some(&self.maven),
            "ohpm" => Some(&self.ohpm),
            "pypi" => Some(&self.pypi),
            "nuget" => Some(&self.nuget),
            "composer" => Some(&self.composer),
            "conan" => Some(&self.conan),
            "cargo" => Some(&self.cargo),
            "generic" => Some(&self.generic),
            _ => None,
        };
        if let Some(tags) = by_type.filter(|t| !t.is_empty()) {
            return tags;
        }
        [
            &self.docker,
            &self.dockermodel,
            &self.helm,
            &self.npm,
            &self.maven,
            &self.ohpm,
            &self.pypi,
            &self.nuget,
            &self.composer,
            &self.conan,
            &self.cargo,
            &self.generic,
        ]
        .into_iter()
        .find(|tags| !tags.is_empty())
        .map_or(&[], Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inherited_members_flatten_with_source_path() {
        let groups = vec![InheritMembers {
            inherit_path: Some("cnb".into()),
            total: Some(1),
            users: vec![InheritMember {
                username: Some("alice".into()),
                inherit_path: Some("cnb/team".into()),
                ..Default::default()
            }],
        }];
        let flat = flatten_inherited(groups);
        assert_eq!(flat.len(), 1);
        assert_eq!(flat[0].inherit_path.as_deref(), Some("cnb/team"));

        let without_path = flatten_inherited(vec![InheritMembers {
            inherit_path: Some("cnb".into()),
            total: Some(1),
            users: vec![InheritMember {
                username: Some("bob".into()),
                ..Default::default()
            }],
        }]);
        assert_eq!(without_path[0].inherit_path.as_deref(), Some("cnb"));
    }

    #[test]
    fn package_detail_picks_requested_type_then_any() {
        let detail = PackageDetail {
            npm: Some(Artifact {
                package: Some("pkg".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(detail.for_type("npm").unwrap().display_name(), "pkg");
        assert!(PackageDetail::default().for_type("npm").is_none());
    }

    #[test]
    fn settings_put_body_excludes_read_only_fields() {
        let body = GroupSettings {
            hide_members: Some(1),
            can_show_members: Some(true),
            root_group_protection: Some(false),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"hide_members": 1})
        );
    }

    #[test]
    fn settings_values_decode_from_string_or_array() {
        let from_string: GroupSettings = serde_json::from_str(r#"{"values":"a,b"}"#).unwrap();
        assert_eq!(from_string.values.as_deref(), Some("a,b"));

        let from_array: GroupSettings = serde_json::from_str(r#"{"values":["a","b"]}"#).unwrap();
        assert_eq!(from_array.values.as_deref(), Some("a,b"));

        let absent: GroupSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(absent.values, None);
    }

    #[test]
    fn package_tags_pick_requested_type_then_any() {
        let tags = PackageTags {
            docker: vec![Artifact {
                name: Some("v1".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(tags.tags_for("docker").len(), 1);
        assert_eq!(tags.tags_for("helm")[0].display_name(), "v1");
        assert!(PackageTags::default().tags_for("docker").is_empty());
    }

    #[test]
    fn quota_rows_combine_used_and_quota() {
        let row = QuotaRow::new(
            "ci (sec)",
            Some(30),
            Some(&QuotaItem {
                total: Some(100),
                free: Some(20),
            }),
        );
        assert_eq!((row.used, row.total, row.free), (30, 100, 20));

        let missing = QuotaRow::new("dev (sec)", None, None);
        assert_eq!((missing.used, missing.total, missing.free), (0, 0, 0));
    }

    #[test]
    fn update_group_request_tracks_and_serializes_set_fields() {
        assert!(UpdateGroupRequest::default().is_empty());
        let body = UpdateGroupRequest {
            description: Some("hi".into()),
            ..Default::default()
        };
        assert!(!body.is_empty());
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"description": "hi"})
        );
    }

    #[test]
    fn member_request_omits_unset_optional_fields() {
        let body = UpdateMembersRequest {
            access_level: Some("Developer".into()),
            is_outside_collaborator: None,
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"access_level": "Developer"})
        );
    }

    #[test]
    fn create_mission_body_omits_empty_lists() {
        let body = CreateMissionRequest {
            name: Some("m".into()),
            repos: vec![],
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"name": "m"})
        );
    }
}
