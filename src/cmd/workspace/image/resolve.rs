use comfy_table::Table;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ImageListArgs;
use crate::cmd::{util, workspace};
use crate::config::{self, DEFAULT_HOST};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::repo::RepoRef;
use crate::{output, time};

/// CNB Docker registry domain for `host`, e.g. `cnb.cool` -> `docker.cnb.cool`.
pub fn docker_registry_host(host: &str) -> String {
    let norm = config::normalize_host(host);
    let effective = if norm.is_empty() {
        DEFAULT_HOST
    } else {
        norm.as_str()
    };
    format!("docker.{effective}")
}

/// Default pre-built workspace image URI: `docker.<host>/<repo_slug_lowercase>/dev-env:<tag>`.
pub fn repo_dev_image(host: &str, repo: &RepoRef, tag: &str) -> String {
    let registry = docker_registry_host(host);
    let slug_lower = repo.slug().to_lowercase();
    let tag = workspace::non_empty(Some(tag)).unwrap_or("latest");
    format!("{registry}/{slug_lower}/dev-env:{tag}")
}

/// Expand CNB image shorthands (`@repo[:tag]`, `@org/pkg[:tag]`), leaving full refs untouched.
pub fn resolve_image_ref(raw: &str, host: &str, repo: Option<&RepoRef>) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::Usage {
            message: "image reference cannot be empty".into(),
        });
    }
    let Some(after_at) = trimmed.strip_prefix('@') else {
        return Ok(trimmed.to_string());
    };

    if after_at == "repo" || after_at.starts_with("repo:") {
        let target_repo = repo.ok_or_else(|| Error::Usage {
            message: format!(
                "image shorthand \"{trimmed}\" requires a repository context; pass -R OWNER/REPO or run inside a git checkout"
            ),
        })?;
        let tag = match after_at.strip_prefix("repo:") {
            Some(t) if !t.trim().is_empty() => t.trim(),
            Some(_) => {
                return Err(Error::Usage {
                    message: format!(
                        "invalid image shorthand \"{trimmed}\": missing tag after ':'"
                    ),
                });
            }
            None => "latest",
        };
        return Ok(repo_dev_image(host, target_repo, tag));
    }

    let (pkg_path, tag) = match after_at.split_once(':') {
        Some((p, t)) => {
            if t.trim().is_empty() || t.contains(':') {
                return Err(Error::Usage {
                    message: format!("invalid image shorthand \"{trimmed}\": invalid tag"),
                });
            }
            (p.trim(), t.trim())
        }
        None => (after_at.trim(), "latest"),
    };

    let pkg_path = pkg_path.trim_matches('/');
    if !pkg_path.contains('/')
        || pkg_path
            .split('/')
            .any(|seg| seg.trim().is_empty() || seg.contains(char::is_whitespace))
    {
        return Err(Error::Usage {
            message: format!(
                "invalid image shorthand \"{trimmed}\": expected @repo[:tag] or @org/package[:tag]"
            ),
        });
    }

    let registry = docker_registry_host(host);
    Ok(format!("{registry}/{}:{tag}", pkg_path.to_lowercase()))
}

/// Normalize `--arch` into canonical `"amd64"` or `"arm64"`.
pub fn normalize_arch(raw: &str) -> Result<String> {
    match raw.trim().to_lowercase().as_str() {
        "amd64" | "x86_64" | "x64" | "cnb:arch:amd64" => Ok("amd64".into()),
        "arm64" | "arm64/v8" | "aarch64" | "cnb:arch:arm64:v8" => Ok("arm64".into()),
        other => Err(Error::Usage {
            message: format!("unsupported architecture \"{other}\": expected `amd64` or `arm64`"),
        }),
    }
}

/// Normalize GPU mode string into `"gpu"` or `"l40"`.
pub fn normalize_gpu(raw: &str) -> Result<String> {
    match raw.trim().to_lowercase().as_str() {
        "true" | "1" | "yes" | "gpu" | "default" | "cnb:arch:amd64:gpu" => Ok("gpu".into()),
        "l40" | "cnb:arch:amd64:gpu:l40" => Ok("l40".into()),
        other => Err(Error::Usage {
            message: format!("unsupported GPU tier \"{other}\": expected `gpu` or `l40`"),
        }),
    }
}

/// Validate `runner.cpus` against CNB node limits (`1..=64` on amd64, `1..=16` on arm64).
pub fn validate_cpus(cpus: u32, arch: Option<&str>) -> Result<()> {
    let max = if arch == Some("arm64") { 16 } else { 64 };
    if !(1..=max).contains(&cpus) {
        return Err(Error::Usage {
            message: format!(
                "invalid --cpus {cpus}: must be between 1 and {max}{}",
                if arch == Some("arm64") {
                    " on arm64 nodes"
                } else {
                    ""
                }
            ),
        });
    }
    Ok(())
}

/// Validate CNB `keepAliveTimeout` values (`<positive_int>[ms|s|m|h]`).
pub fn validate_keep_alive(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::Usage {
            message: "--keep-alive cannot be empty (e.g. `30m`, `2h`, `3600s`)".into(),
        });
    }
    let digits_end = trimmed
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(trimmed.len());
    let (num_part, unit_part) = trimmed.split_at(digits_end);
    let val: u64 = num_part.parse().map_err(|_| Error::Usage {
        message: format!(
            "invalid --keep-alive \"{trimmed}\": expected duration like `30m`, `2h`, `600s`, or `600000ms`"
        ),
    })?;
    if val == 0 {
        return Err(Error::Usage {
            message: "invalid --keep-alive: duration must be greater than 0".into(),
        });
    }
    if !matches!(unit_part, "" | "ms" | "s" | "m" | "h") {
        return Err(Error::Usage {
            message: format!(
                "invalid --keep-alive unit \"{unit_part}\" in \"{trimmed}\": supported units are ms, s, m, h"
            ),
        });
    }
    Ok(trimmed.to_string())
}

/// Normalize a volume declaration, defaulting bare `<path>` entries to `<path>:copy-on-write`.
pub fn normalize_volume_spec(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::Usage {
            message: "cache volume specification cannot be empty".into(),
        });
    }
    if trimmed.contains(':') {
        Ok(trimmed.to_string())
    } else {
        Ok(format!("{trimmed}:copy-on-write"))
    }
}

fn extract_volume_mount_path(spec: &str) -> &str {
    let parts: Vec<&str> = spec.split(':').collect();
    match parts.as_slice() {
        [only] => only.trim_end_matches('/'),
        [first, second] => {
            if second.starts_with('/') || second.starts_with("./") {
                second.trim_end_matches('/')
            } else {
                first.trim_end_matches('/')
            }
        }
        [_, middle, ..] => middle.trim_end_matches('/'),
        [] => "",
    }
}

fn paths_overlap(a: &str, b: &str) -> bool {
    let a = a.trim_end_matches('/');
    let b = b.trim_end_matches('/');
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    let a_prefix = format!("{a}/");
    let b_prefix = format!("{b}/");
    b.starts_with(&a_prefix) || a.starts_with(&b_prefix)
}

/// Merge volume lists in priority order, dropping overlapping mount paths and capping at 32 volumes.
pub fn merge_volumes(priority_groups: &[Vec<String>]) -> Vec<String> {
    let mut selected: Vec<String> = Vec::new();
    let mut mount_paths: Vec<String> = Vec::new();

    for group in priority_groups {
        for raw in group {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mount = extract_volume_mount_path(trimmed).to_string();
            if mount.is_empty()
                || mount_paths
                    .iter()
                    .any(|existing| paths_overlap(existing, &mount))
            {
                continue;
            }
            if selected.len() >= 32 {
                break;
            }
            mount_paths.push(mount);
            selected.push(trimmed.to_string());
        }
    }
    selected
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct RawPackageArtifact {
    pub name: Option<String>,
    pub package: Option<String>,
    pub description: Option<String>,
    pub desc: Option<String>,
    pub pull_count: Option<i64>,
    pub updated_at: Option<String>,
    pub last_push_time: Option<String>,
    pub address: Option<String>,
}

impl RawPackageArtifact {
    fn label(&self) -> Option<&str> {
        workspace::non_empty(self.name.as_deref())
            .or_else(|| workspace::non_empty(self.package.as_deref()))
    }
}

/// Summary row emitted by `cnb ws image list`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DevImageItem {
    pub owner: String,
    pub package: String,
    pub image: String,
    pub shorthand: String,
    pub tags: Vec<String>,
    pub pull_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

pub(super) async fn image_list(args: &ImageListArgs, ctx: &Context) -> Result<()> {
    let (owner, current_repo) = match workspace::non_empty(args.group.as_deref()) {
        Some(g) => (
            g.trim_matches('/').to_string(),
            ctx.repo_with_env(args.repo.as_deref()).await.ok(),
        ),
        None => {
            let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
            (repo.owner.clone(), Some(repo))
        }
    };

    let enc_owner = util::encode_path(&owner);
    let list_path = format!("/{enc_owner}/-/packages");
    let limit = args.out.limit.unwrap_or(30);
    let mut query: Vec<(&str, String)> = vec![
        ("type", "docker".into()),
        ("page", "1".into()),
        ("page_size", limit.clamp(1, 100).to_string()),
    ];
    if let Some(name_filter) = workspace::non_empty(args.name.as_deref()) {
        query.push(("name", name_filter.to_string()));
    }

    let raw_list: Value = ctx.client.get(&list_path, &query).await?;
    let mut packages = decode_packages(&raw_list, &["docker", "list", "data", "packages"]);
    packages.truncate(limit);

    let registry = docker_registry_host(ctx.host());
    let owner_lower = owner.to_lowercase();
    let owner_prefix = format!("{owner_lower}/");
    let mut items: Vec<DevImageItem> = Vec::with_capacity(packages.len());

    for pkg in packages {
        let Some(pkg_name) = pkg.label().map(ToOwned::to_owned) else {
            continue;
        };
        let tags_path = format!(
            "/{enc_owner}/-/packages/docker/{}/-/tags",
            util::encode_path(pkg_name.trim_matches('/'))
        );
        let tags: Vec<String> = match ctx.client.get::<Value>(&tags_path, &[]).await {
            Ok(val) => {
                let mut names: Vec<String> =
                    decode_packages(&val, &["docker", "tags", "list", "data"])
                        .into_iter()
                        .filter_map(|t| t.label().map(ToOwned::to_owned))
                        .take(8)
                        .collect();
                if names.is_empty() {
                    names.push("latest".into());
                }
                names
            }
            Err(_) => vec!["latest".into()],
        };

        let primary_tag = tags.first().map_or("latest", String::as_str);
        let pkg_lower = pkg_name.to_lowercase();
        let full_repo_path = if pkg_lower.starts_with(&owner_prefix) {
            pkg_lower
        } else {
            format!("{owner_prefix}{pkg_lower}")
        };
        let image = match workspace::non_empty(pkg.address.as_deref()) {
            Some(addr) if addr.contains(':') => addr.to_string(),
            Some(addr) => format!("{addr}:{primary_tag}"),
            None => format!("{registry}/{full_repo_path}:{primary_tag}"),
        };

        let is_current_repo_dev_env = current_repo
            .as_ref()
            .is_some_and(|r| full_repo_path == format!("{}/dev-env", r.slug().to_lowercase()));
        let shorthand = if is_current_repo_dev_env {
            if primary_tag == "latest" {
                "@repo".into()
            } else {
                format!("@repo:{primary_tag}")
            }
        } else if primary_tag == "latest" {
            format!("@{full_repo_path}")
        } else {
            format!("@{full_repo_path}:{primary_tag}")
        };

        let description = workspace::non_empty(pkg.description.as_deref())
            .or_else(|| workspace::non_empty(pkg.desc.as_deref()))
            .map(ToOwned::to_owned);
        let updated_at = pkg.updated_at.or(pkg.last_push_time);

        items.push(DevImageItem {
            owner: owner.clone(),
            package: pkg_name,
            image,
            shorthand,
            tags,
            pull_count: pkg.pull_count.unwrap_or(0),
            updated_at,
            description,
        });
    }

    util::emit(
        &ctx.out,
        &items,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if items.is_empty() {
                ctx.out.note(format!(
                    "no Docker images found under {owner}; build one with `cnb ws image build`"
                ));
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["IMAGE", "SHORTHAND", "TAGS", "PULLS", "UPDATED"]);
                for item in &items {
                    t.add_row(vec![
                        output::text_cell(&item.image),
                        output::text_cell(&item.shorthand),
                        output::text_cell(item.tags.join(", ")),
                        output::num_cell(item.pull_count),
                        output::text_cell(time::format_relative(item.updated_at.as_deref())),
                    ]);
                }
            });
        },
    )
}

fn decode_packages(val: &Value, keys: &[&str]) -> Vec<RawPackageArtifact> {
    if val.is_array() {
        return serde_json::from_value(val.clone()).unwrap_or_default();
    }
    for key in keys {
        if let Some(arr) = val.get(*key).filter(|v| v.is_array()) {
            return serde_json::from_value(arr.clone()).unwrap_or_default();
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_repo_and_org_image_shorthands() {
        let repo = RepoRef::new("MyOrg", "MyService");
        assert_eq!(
            resolve_image_ref("@repo", "cnb.cool", Some(&repo)).unwrap(),
            "docker.cnb.cool/myorg/myservice/dev-env:latest"
        );
        assert_eq!(
            resolve_image_ref("@repo:cuda12", "https://api.cnb.cool/", Some(&repo)).unwrap(),
            "docker.cnb.cool/myorg/myservice/dev-env:cuda12"
        );
        assert_eq!(
            resolve_image_ref("@TeamA/base-rust", "cnb.example.com:8443", None).unwrap(),
            "docker.cnb.example.com:8443/teama/base-rust:latest"
        );
        assert_eq!(
            resolve_image_ref("@TeamA/sub/pytorch:2.4", "cnb.cool", None).unwrap(),
            "docker.cnb.cool/teama/sub/pytorch:2.4"
        );
        assert_eq!(
            resolve_image_ref("ubuntu:24.04", "cnb.cool", None).unwrap(),
            "ubuntu:24.04"
        );

        assert!(resolve_image_ref("@repo:v1", "cnb.cool", None).is_err());
        assert!(resolve_image_ref("@repo:", "cnb.cool", Some(&repo)).is_err());
        assert!(resolve_image_ref("@noslash", "cnb.cool", Some(&repo)).is_err());
    }
}
