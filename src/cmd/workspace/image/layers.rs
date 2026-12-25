use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use rustc_hash::FxHashSet;

use super::resolve::{
    merge_volumes, normalize_arch, normalize_gpu, normalize_volume_spec, resolve_image_ref,
    validate_cpus, validate_keep_alive,
};
use crate::api::model::Content;
use crate::cmd::{run, workspace};
use crate::config::{Config, WorkspaceProfile};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::repo::{self, RepoRef};

const KNOWN_LOCKFILES: &[&str] = &[
    "Cargo.lock",
    "package-lock.json",
    "pnpm-lock.yaml",
    "uv.lock",
    "go.sum",
    "requirements.txt",
];

const KNOWN_MANIFESTS: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
    "yarn.lock",
];

const BUILD_BY_GROUPS: &[(&str, &[&str])] = &[
    ("Cargo.lock", &["Cargo.toml", "Cargo.lock"]),
    ("package-lock.json", &["package.json", "package-lock.json"]),
    ("pnpm-lock.yaml", &["package.json", "pnpm-lock.yaml"]),
    ("uv.lock", &["pyproject.toml", "uv.lock"]),
    ("go.sum", &["go.mod", "go.sum"]),
    ("requirements.txt", &["requirements.txt"]),
];

/// Repository files and `.cnb.yml` metadata discovered locally or via CNB Contents API.
#[derive(Debug, Clone, Default)]
pub struct DetectedRepoEnv {
    pub cnb_yml: Option<String>,
    pub has_ide_dockerfile: bool,
    pub devcontainer_path: Option<String>,
    pub root_files: BTreeSet<String>,
}

impl DetectedRepoEnv {
    /// Inspect a local repository directory on disk without network latency.
    pub fn from_local_dir(root: &Path) -> Self {
        let mut env = DetectedRepoEnv::default();
        let cnb_yml_path = root.join(".cnb.yml");
        if cnb_yml_path.is_file() {
            env.cnb_yml = fs::read_to_string(&cnb_yml_path).ok();
        }
        if root.join(".ide").join("Dockerfile").is_file() {
            env.has_ide_dockerfile = true;
        }
        if root
            .join(".devcontainer")
            .join("devcontainer.json")
            .is_file()
        {
            env.devcontainer_path = Some(".devcontainer/devcontainer.json".into());
        } else if root.join(".devcontainer.json").is_file() {
            env.devcontainer_path = Some(".devcontainer.json".into());
        }

        for candidate in KNOWN_LOCKFILES.iter().chain(KNOWN_MANIFESTS.iter()) {
            if root.join(candidate).is_file() {
                env.root_files.insert((*candidate).to_string());
            }
        }
        env
    }

    /// Detected lockfiles in deterministic order for `docker.build.versionBy`.
    pub fn detected_lockfiles(&self) -> Vec<String> {
        KNOWN_LOCKFILES
            .iter()
            .filter(|name| self.root_files.contains(**name))
            .map(|s| (*s).to_string())
            .collect()
    }

    /// Detected manifests and lockfiles for `docker.build.by`.
    pub fn detected_build_by_files(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = FxHashSet::default();
        for (lockfile, files) in BUILD_BY_GROUPS {
            if self.root_files.contains(*lockfile) {
                for file in *files {
                    if self.root_files.contains(*file) && seen.insert(*file) {
                        out.push((*file).to_string());
                    }
                }
            }
        }
        out
    }

    /// Inferred OverlayFS `copy-on-write` cache volumes for detected ecosystems.
    pub fn inferred_cow_volumes(&self) -> Vec<String> {
        let mut vols = Vec::new();
        if self.root_files.contains("Cargo.lock") || self.root_files.contains("Cargo.toml") {
            vols.push("/root/.cargo:copy-on-write".into());
        }
        if self.root_files.contains("package-lock.json") {
            vols.push("/root/.npm:copy-on-write".into());
        }
        if self.root_files.contains("pnpm-lock.yaml") {
            vols.push("/root/.local/share/pnpm/store:copy-on-write".into());
        }
        if self.root_files.contains("uv.lock") {
            vols.push("/root/.cache/uv:copy-on-write".into());
        } else if self.root_files.contains("requirements.txt") {
            vols.push("/root/.cache/pip:copy-on-write".into());
        }
        if self.root_files.contains("go.sum") || self.root_files.contains("go.mod") {
            vols.push("/go/pkg/mod:copy-on-write".into());
        }
        vols
    }
}

/// Detect repository environment locally when `ctx.cwd` checks out `repo` on the target branch, else via API.
pub async fn detect_repo_env(
    ctx: &Context,
    repo_ref: &RepoRef,
    branch: Option<&str>,
) -> DetectedRepoEnv {
    let mut local_root_for_detached_fallback = None;
    if let Some(root) = repo::find_repo_root(&ctx.cwd) {
        let local_matches = repo::resolve(None, ctx.host(), &ctx.cwd)
            .ok()
            .is_some_and(|local| {
                local.owner.eq_ignore_ascii_case(&repo_ref.owner)
                    && local.name.eq_ignore_ascii_case(&repo_ref.name)
            });
        if local_matches {
            let local_branch = workspace::lifecycle::detect_local_branch(&ctx.cwd);
            match (workspace::non_empty(branch), local_branch.as_deref()) {
                (None, _) => return DetectedRepoEnv::from_local_dir(&root),
                (Some(req_b), Some(loc_b)) if req_b == loc_b => {
                    return DetectedRepoEnv::from_local_dir(&root);
                }
                (Some(_), None) => {
                    local_root_for_detached_fallback = Some(root);
                }
                (Some(_), Some(_)) => {}
            }
        }
    }

    if let Some(remote) = detect_repo_env_remote(ctx, repo_ref, branch).await {
        return remote;
    }
    if let Some(root) = local_root_for_detached_fallback {
        return DetectedRepoEnv::from_local_dir(&root);
    }
    DetectedRepoEnv::default()
}

async fn detect_repo_env_remote(
    ctx: &Context,
    repo_ref: &RepoRef,
    branch: Option<&str>,
) -> Option<DetectedRepoEnv> {
    let mut detected = DetectedRepoEnv::default();
    let query = crate::query!("ref" => branch);
    let root_path = ctx.repo_path(repo_ref, "git/contents");
    let Ok(root_listing) = ctx.client.get::<Content>(&root_path, &query).await else {
        return None;
    };

    let mut has_cnb_yml = false;
    let mut has_ide_dir = false;
    let mut has_devcontainer_dir = false;

    for entry in &root_listing.entries {
        let Some(name) = entry.name.as_deref() else {
            continue;
        };
        let is_dir = entry.kind.as_deref() == Some("dir");
        match name {
            ".cnb.yml" if !is_dir => has_cnb_yml = true,
            ".devcontainer.json" if !is_dir => {
                detected.devcontainer_path = Some(".devcontainer.json".into());
            }
            ".ide" if is_dir => has_ide_dir = true,
            ".devcontainer" if is_dir => has_devcontainer_dir = true,
            other
                if !is_dir
                    && (KNOWN_LOCKFILES.contains(&other) || KNOWN_MANIFESTS.contains(&other)) =>
            {
                detected.root_files.insert(other.to_string());
            }
            _ => {}
        }
    }

    if has_cnb_yml {
        let cnb_path = ctx.repo_path(repo_ref, "git/contents/.cnb.yml");
        if let Ok(file) = ctx.client.get::<Content>(&cnb_path, &query).await {
            detected.cnb_yml = decode_base64_content(&file);
        }
    }
    if has_ide_dir {
        let ide_path = ctx.repo_path(repo_ref, "git/contents/.ide");
        if let Ok(dir) = ctx.client.get::<Content>(&ide_path, &query).await {
            detected.has_ide_dockerfile = dir
                .entries
                .iter()
                .any(|e| e.name.as_deref() == Some("Dockerfile"));
        }
    }
    if has_devcontainer_dir && detected.devcontainer_path.is_none() {
        let dc_path = ctx.repo_path(repo_ref, "git/contents/.devcontainer");
        let has_dc = ctx
            .client
            .get::<Content>(&dc_path, &query)
            .await
            .is_ok_and(|dir| {
                dir.entries
                    .iter()
                    .any(|e| e.name.as_deref() == Some("devcontainer.json"))
            });
        if has_dc {
            detected.devcontainer_path = Some(".devcontainer/devcontainer.json".into());
        }
    }

    Some(detected)
}

fn decode_base64_content(content: &Content) -> Option<String> {
    use base64::Engine;

    let raw = content.content.as_deref()?;
    if content.encoding.as_deref() == Some("base64") {
        let cleaned: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(cleaned)
            .ok()?;
        String::from_utf8(bytes).ok()
    } else {
        Some(raw.to_string())
    }
}

/// Effective launch parameters merged from an optional [`WorkspaceProfile`] and CLI flags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceLaunchSpec {
    pub image: Option<String>,
    pub dockerfile: Option<String>,
    pub cache_by: Vec<String>,
    pub volumes: Vec<String>,
    pub arch: Option<String>,
    pub cpus: Option<u32>,
    /// `"gpu"` or `"l40"`.
    pub gpu: Option<String>,
    pub dind: bool,
    pub keep_alive: Option<String>,
    pub env: BTreeMap<String, String>,
}

/// Raw CLI override inputs passed from `cnb ws create` / `cnb ws rebuild`.
#[derive(Debug, Clone, Default)]
pub struct CliLaunchOverrides {
    pub profile: Option<String>,
    pub image: Option<String>,
    pub dockerfile: Option<String>,
    pub cache_by: Vec<String>,
    pub volumes: Vec<String>,
    pub arch: Option<String>,
    pub cpus: Option<u32>,
    pub gpu: bool,
    pub gpu_l40: bool,
    pub dind: bool,
    pub keep_alive: Option<String>,
    pub env: Vec<String>,
}

impl CliLaunchOverrides {
    /// Returns true when any flag requires inline `.cnb.yml` generation via `build/start`.
    pub fn has_custom_pipeline_overrides(&self) -> bool {
        workspace::non_empty(self.profile.as_deref()).is_some()
            || workspace::non_empty(self.image.as_deref()).is_some()
            || workspace::non_empty(self.dockerfile.as_deref()).is_some()
            || !self.cache_by.is_empty()
            || !self.volumes.is_empty()
            || workspace::non_empty(self.arch.as_deref()).is_some()
            || self.cpus.is_some()
            || self.gpu
            || self.gpu_l40
            || self.dind
            || workspace::non_empty(self.keep_alive.as_deref()).is_some()
            || !self.env.is_empty()
    }
}

/// Merge a named [`WorkspaceProfile`] with CLI overrides and validate all bounds.
pub fn resolve_launch_spec(
    cfg: &Config,
    overrides: &CliLaunchOverrides,
    repo_ref: Option<&RepoRef>,
) -> Result<WorkspaceLaunchSpec> {
    let base = match workspace::non_empty(overrides.profile.as_deref()) {
        Some(name) => cfg.profiles.get(name).cloned().ok_or_else(|| Error::Usage {
            message: format!(
                "workspace profile \"{name}\" not found in config; run `cnb ws profile list` to inspect saved profiles"
            ),
        })?,
        None => WorkspaceProfile::default(),
    };

    let cli_image = workspace::non_empty(overrides.image.as_deref());
    let cli_dockerfile = workspace::non_empty(overrides.dockerfile.as_deref());

    // Passing only `--image` clears a profile's `dockerfile` (and vice versa) so `build` cannot outrank `image`
    let (raw_image, raw_dockerfile) = match (cli_image, cli_dockerfile) {
        (Some(img), Some(df)) => (Some(img.to_string()), Some(df.to_string())),
        (Some(img), None) => (Some(img.to_string()), None),
        (None, Some(df)) => (None, Some(df.to_string())),
        (None, None) => (base.image.clone(), base.dockerfile.clone()),
    };

    let image = match raw_image {
        Some(img) => Some(resolve_image_ref(&img, &cfg.host, repo_ref)?),
        None => None,
    };

    let arch = match workspace::non_empty(overrides.arch.as_deref()).or(base.arch.as_deref()) {
        Some(a) => Some(normalize_arch(a)?),
        None => None,
    };

    let gpu = if overrides.gpu_l40 {
        Some("l40".to_string())
    } else if overrides.gpu {
        Some("gpu".to_string())
    } else if let Some(g) = workspace::non_empty(base.gpu.as_deref()) {
        Some(normalize_gpu(g)?)
    } else {
        None
    };

    if gpu.is_some() && arch.as_deref() == Some("arm64") {
        return Err(Error::Usage {
            message:
                "CNB GPU nodes (`cnb:arch:amd64:gpu`) are only available on `amd64`, not `arm64`"
                    .into(),
        });
    }

    let cpus = overrides.cpus.or(base.cpus);
    if let Some(c) = cpus {
        validate_cpus(c, arch.as_deref())?;
    }

    let keep_alive = match workspace::non_empty(overrides.keep_alive.as_deref())
        .or(base.keep_alive.as_deref())
    {
        Some(ka) => Some(validate_keep_alive(ka)?),
        None => None,
    };

    let cache_by = if !overrides.cache_by.is_empty() {
        clean_string_list(&overrides.cache_by)
    } else {
        clean_string_list(&base.cache_by)
    };

    let mut cli_vols = Vec::with_capacity(overrides.volumes.len());
    for v in &overrides.volumes {
        cli_vols.push(normalize_volume_spec(v)?);
    }
    let mut prof_vols = Vec::with_capacity(base.volumes.len());
    for v in &base.volumes {
        prof_vols.push(normalize_volume_spec(v)?);
    }
    let volumes = merge_volumes(&[cli_vols, prof_vols]);

    let mut env = base.env;
    for (k, v) in run::parse_env(&overrides.env)? {
        env.insert(k, v);
    }

    Ok(WorkspaceLaunchSpec {
        image,
        dockerfile: raw_dockerfile,
        cache_by,
        volumes,
        arch,
        cpus,
        gpu,
        dind: overrides.dind || base.dind,
        keep_alive,
        env,
    })
}

/// Trim entries and drop blanks and duplicates while preserving first-seen order.
pub fn clean_string_list(items: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = FxHashSet::default();
    for item in items {
        let t = item.trim();
        if !t.is_empty() && seen.insert(t) {
            out.push(t.to_string());
        }
    }
    out
}

pub(super) fn arch_runner_tag(arch: &str) -> Option<&'static str> {
    match arch {
        "arm64" => Some("cnb:arch:arm64:v8"),
        "amd64" => Some("cnb:arch:amd64"),
        _ => None,
    }
}

/// Runner tag selected for a [`WorkspaceLaunchSpec`], if any.
pub fn runner_tag_for(spec: &WorkspaceLaunchSpec) -> Option<&'static str> {
    match spec.gpu.as_deref() {
        Some("l40") => Some("cnb:arch:amd64:gpu:L40"),
        Some(_) => Some("cnb:arch:amd64:gpu"),
        None => spec.arch.as_deref().and_then(arch_runner_tag),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_merging_respects_cli_precedence_and_validates_bounds() {
        let mut cfg = Config::default();
        cfg.profiles.insert(
            "rust-heavy".into(),
            WorkspaceProfile {
                image: Some("@repo:base".into()),
                cpus: Some(16),
                dind: true,
                keep_alive: Some("1h".into()),
                volumes: vec!["/root/.cargo:copy-on-write".into()],
                env: BTreeMap::from([("A".into(), "1".into()), ("B".into(), "2".into())]),
                ..WorkspaceProfile::default()
            },
        );
        let repo_ref = RepoRef::new("Org", "Crate");
        let overrides = CliLaunchOverrides {
            profile: Some("rust-heavy".into()),
            cpus: Some(64),
            gpu_l40: true,
            env: vec!["B=override".into(), "C=3".into()],
            ..CliLaunchOverrides::default()
        };
        let spec = resolve_launch_spec(&cfg, &overrides, Some(&repo_ref)).unwrap();
        assert_eq!(
            spec.image.as_deref(),
            Some("docker.cnb.cool/org/crate/dev-env:base")
        );
        assert_eq!(spec.cpus, Some(64));
        assert_eq!(spec.gpu.as_deref(), Some("l40"));
        assert!(spec.dind);
        assert_eq!(spec.keep_alive.as_deref(), Some("1h"));
        assert_eq!(spec.env["A"], "1");
        assert_eq!(spec.env["B"], "override");
        assert_eq!(spec.env["C"], "3");

        let bad_arm = CliLaunchOverrides {
            arch: Some("arm64".into()),
            cpus: Some(32),
            ..CliLaunchOverrides::default()
        };
        assert!(resolve_launch_spec(&cfg, &bad_arm, Some(&repo_ref)).is_err());

        let bad_gpu_arm = CliLaunchOverrides {
            arch: Some("arm64".into()),
            gpu: true,
            ..CliLaunchOverrides::default()
        };
        assert!(resolve_launch_spec(&cfg, &bad_gpu_arm, Some(&repo_ref)).is_err());
    }
}
