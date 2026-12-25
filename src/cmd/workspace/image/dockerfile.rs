use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Map, Value as YamlValue};

use super::layers::{self, DetectedRepoEnv, WorkspaceLaunchSpec};
use super::{
    DEFAULT_DEV_IMAGE, IMAGE_BUILD_TRIGGER_EVENT, ImageBuildArgs, ImageBuildMode,
    WS_API_TRIGGER_EVENT, resolve,
};
use crate::api::model::StartBuild;
use crate::cmd::workspace::model::StartBuildReq;
use crate::cmd::workspace::{self, lifecycle};
use crate::cmd::{run, util};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::repo::RepoRef;

type Mapping = Map<String, YamlValue>;

/// Result emitted by `cnb ws image build`.
#[derive(Debug, Clone, Serialize)]
pub struct ImageBuildResult {
    pub sn: String,
    pub repo: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub mode: String,
    pub dockerfile: String,
    pub image: String,
    pub shorthand: String,
    #[serde(rename = "buildLogUrl", skip_serializing_if = "Option::is_none")]
    pub build_log_url: Option<String>,
    pub status: String,
}

fn extract_inherited_vscode_pipeline(cnb_yml: &str, branch: Option<&str>) -> Option<Mapping> {
    let doc: YamlValue = serde_saphyr::from_str(cnb_yml).ok()?;
    let root = doc.as_object()?;

    // Priority: exact branch key -> wildcard `**` / `(**)` -> fallback `$` -> any key containing `vscode`
    let mut candidates: Vec<&YamlValue> = Vec::new();
    if let Some(v) = workspace::non_empty(branch).and_then(|b| root.get(b)) {
        candidates.push(v);
    }
    for wildcard in ["**", "(**)", "$"] {
        if let Some(v) = root.get(wildcard) {
            candidates.push(v);
        }
    }
    candidates.extend(root.values());

    for branch_block in candidates {
        let Some(events) = branch_block.as_object() else {
            continue;
        };
        let Some(vscode_entry) = events.get("vscode") else {
            continue;
        };
        match vscode_entry {
            YamlValue::Array(seq) => {
                if let Some(first_map) = seq.iter().find_map(YamlValue::as_object) {
                    return Some(first_map.clone());
                }
            }
            YamlValue::Object(map) => {
                if map.contains_key("services")
                    || map.contains_key("docker")
                    || map.contains_key("stages")
                {
                    return Some(map.clone());
                }
                if let Some(first_inner) = map.values().find_map(YamlValue::as_object) {
                    return Some(first_inner.clone());
                }
            }
            _ => {}
        }
    }
    None
}

fn yaml_seq_strings(items: &[String]) -> YamlValue {
    YamlValue::Array(items.iter().cloned().map(YamlValue::String).collect())
}

fn runner_targets_arm64(runner: &Mapping) -> bool {
    let tag_is_arm64 = |s: &str| {
        let lower = s.to_ascii_lowercase();
        lower.contains("arm64") || lower.contains("aarch64")
    };
    match runner.get("tags") {
        Some(YamlValue::String(s)) => tag_is_arm64(s),
        Some(YamlValue::Array(seq)) => seq.iter().filter_map(YamlValue::as_str).any(tag_is_arm64),
        _ => false,
    }
}

/// Generate a self-contained `.cnb.yml` payload for `POST /{repo}/-/build/start` (`event: "api_trigger_cnb_ws"`).
pub fn generate_workspace_cnb_yml(
    spec: &WorkspaceLaunchSpec,
    detected: &DetectedRepoEnv,
    host: &str,
    repo: &RepoRef,
    branch: Option<&str>,
) -> Result<String> {
    let inherited = detected
        .cnb_yml
        .as_deref()
        .and_then(|raw| extract_inherited_vscode_pipeline(raw, branch));

    let mut pipeline = Mapping::new();

    let inherited_name = inherited
        .as_ref()
        .and_then(|m| m.get("name"))
        .and_then(YamlValue::as_str);
    pipeline.insert(
        "name".into(),
        YamlValue::String(inherited_name.unwrap_or("cnb-workspace").to_string()),
    );

    let mut runner = inherited
        .as_ref()
        .and_then(|m| m.get("runner"))
        .and_then(YamlValue::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(cpus) = spec.cpus {
        runner.insert("cpus".into(), YamlValue::Number(cpus.into()));
    }
    if let Some(tag) = layers::runner_tag_for(spec) {
        runner.insert("tags".into(), YamlValue::String(tag.to_string()));
    }
    if runner_targets_arm64(&runner) {
        if let Some(explicit_cpus) = spec.cpus {
            resolve::validate_cpus(explicit_cpus, Some("arm64"))?;
        } else if let Some(inherited_cpus) = runner.get("cpus").and_then(YamlValue::as_u64)
            && inherited_cpus > 16
        {
            runner.insert("cpus".into(), YamlValue::Number(16u64.into()));
        }
    }
    if !runner.is_empty() {
        pipeline.insert("runner".into(), YamlValue::Object(runner));
    }

    let inherited_docker = inherited
        .as_ref()
        .and_then(|m| m.get("docker"))
        .and_then(YamlValue::as_object);

    let effective_volumes = resolve::merge_volumes(&[
        spec.volumes.clone(),
        extract_inherited_volumes(inherited_docker),
        detected.inferred_cow_volumes(),
    ]);
    let docker_map = build_docker_mapping(
        spec,
        detected,
        inherited_docker,
        &effective_volumes,
        host,
        repo,
    )?;
    pipeline.insert("docker".into(), YamlValue::Object(docker_map));

    let inherited_services = inherited
        .as_ref()
        .and_then(|m| m.get("services"))
        .and_then(YamlValue::as_array);
    let inherited_has_dind = inherited_services.is_some_and(|seq| {
        seq.iter().any(|item| {
            item.as_str() == Some("docker")
                || item
                    .as_object()
                    .and_then(|m| m.get("name"))
                    .and_then(YamlValue::as_str)
                    == Some("docker")
        })
    });
    let inherited_keep_alive = inherited_services.and_then(|seq| {
        seq.iter().find_map(|item| {
            let m = item.as_object()?;
            if m.get("name")?.as_str()? != "vscode" {
                return None;
            }
            m.get("options")?
                .as_object()?
                .get("keepAliveTimeout")
                .cloned()
        })
    });

    let mut services_seq: Vec<YamlValue> = Vec::new();
    let keep_alive_val = spec
        .keep_alive
        .as_deref()
        .map(|ka| YamlValue::String(ka.to_string()))
        .or(inherited_keep_alive);
    if let Some(ka) = keep_alive_val {
        let mut opts = Mapping::new();
        opts.insert("keepAliveTimeout".into(), ka);
        let mut vscode_svc = Mapping::new();
        vscode_svc.insert("name".into(), YamlValue::String("vscode".into()));
        vscode_svc.insert("options".into(), YamlValue::Object(opts));
        services_seq.push(YamlValue::Object(vscode_svc));
    } else {
        services_seq.push(YamlValue::String("vscode".into()));
    }

    if spec.dind || inherited_has_dind {
        services_seq.push(YamlValue::String("docker".into()));
    }
    pipeline.insert("services".into(), YamlValue::Array(services_seq));

    if let Some(inh) = &inherited {
        for key in ["imports", "git"] {
            if let Some(val) = inh.get(key) {
                pipeline.insert(key.into(), val.clone());
            }
        }
    }

    let mut merged_env = Mapping::new();
    if let Some(inh_env) = inherited
        .as_ref()
        .and_then(|m| m.get("env"))
        .and_then(YamlValue::as_object)
    {
        for (k, v) in inh_env {
            merged_env.insert(k.clone(), v.clone());
        }
    }
    for (k, v) in &spec.env {
        merged_env.insert(k.clone(), YamlValue::String(v.clone()));
    }
    if !merged_env.is_empty() {
        pipeline.insert("env".into(), YamlValue::Object(merged_env));
    }

    if let Some(inh) = &inherited {
        for key in ["stages", "endStages"] {
            if let Some(val) = inh.get(key) {
                pipeline.insert(key.into(), val.clone());
            }
        }
    }

    let mut events = Mapping::new();
    events.insert(
        WS_API_TRIGGER_EVENT.into(),
        YamlValue::Array(vec![YamlValue::Object(pipeline)]),
    );
    let mut root = Mapping::new();
    root.insert("$".into(), YamlValue::Object(events));

    serde_saphyr::to_string(&YamlValue::Object(root)).map_err(Error::from)
}

fn extract_inherited_volumes(inherited_docker: Option<&Mapping>) -> Vec<String> {
    let Some(vols) = inherited_docker.and_then(|d| d.get("volumes")) else {
        return Vec::new();
    };
    match vols {
        YamlValue::String(s) => s
            .split(',')
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
        YamlValue::Array(seq) => seq
            .iter()
            .filter_map(YamlValue::as_str)
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

fn build_docker_mapping(
    spec: &WorkspaceLaunchSpec,
    detected: &DetectedRepoEnv,
    inherited_docker: Option<&Mapping>,
    volumes: &[String],
    host: &str,
    repo: &RepoRef,
) -> Result<Mapping> {
    let mut docker = Mapping::new();

    let build_value_for = |df_path: &str| -> YamlValue {
        let (by_files, version_by_files) = if !spec.cache_by.is_empty() {
            (spec.cache_by.clone(), spec.cache_by.clone())
        } else {
            (
                detected.detected_build_by_files(),
                detected.detected_lockfiles(),
            )
        };
        let mut b = Mapping::new();
        b.insert("dockerfile".into(), YamlValue::String(df_path.to_string()));
        if !by_files.is_empty() {
            b.insert("by".into(), yaml_seq_strings(&by_files));
        }
        if !version_by_files.is_empty() {
            b.insert("versionBy".into(), yaml_seq_strings(&version_by_files));
        }
        YamlValue::Object(b)
    };

    if let Some(df) = spec.dockerfile.as_deref() {
        docker.insert("build".into(), build_value_for(df));
        if let Some(img) = spec.image.as_deref() {
            let resolved = resolve::resolve_image_ref(img, host, Some(repo))?;
            docker.insert("image".into(), YamlValue::String(resolved));
        }
    } else if let Some(img) = spec.image.as_deref() {
        // Omit `build` / `devcontainer` here because CNB lets them outrank `image`
        let resolved = resolve::resolve_image_ref(img, host, Some(repo))?;
        docker.insert("image".into(), YamlValue::String(resolved));
    } else if let Some(inh) = inherited_docker {
        for (k, v) in inh {
            if k == "volumes" {
                continue;
            }
            if k == "build" {
                if let Some(df_str) = v.as_str() {
                    docker.insert("build".into(), build_value_for(df_str));
                    continue;
                } else if let Some(mut b_map) = v.as_object().cloned() {
                    if !spec.cache_by.is_empty() {
                        b_map.insert("by".into(), yaml_seq_strings(&spec.cache_by));
                        b_map.insert("versionBy".into(), yaml_seq_strings(&spec.cache_by));
                    } else if !b_map.contains_key("by") && !b_map.contains_key("versionBy") {
                        let by_files = detected.detected_build_by_files();
                        let ver_files = detected.detected_lockfiles();
                        if !by_files.is_empty() {
                            b_map.insert("by".into(), yaml_seq_strings(&by_files));
                        }
                        if !ver_files.is_empty() {
                            b_map.insert("versionBy".into(), yaml_seq_strings(&ver_files));
                        }
                    }
                    docker.insert("build".into(), YamlValue::Object(b_map));
                    continue;
                }
            }
            docker.insert(k.clone(), v.clone());
        }
        if !docker.contains_key("image")
            && !docker.contains_key("build")
            && !docker.contains_key("devcontainer")
        {
            docker.insert("image".into(), YamlValue::String(DEFAULT_DEV_IMAGE.into()));
        }
    } else if detected.has_ide_dockerfile {
        docker.insert("build".into(), build_value_for(".ide/Dockerfile"));
        docker.insert("image".into(), YamlValue::String(DEFAULT_DEV_IMAGE.into()));
    } else if let Some(dc) = detected.devcontainer_path.as_deref() {
        docker.insert("devcontainer".into(), YamlValue::String(dc.to_string()));
    } else {
        docker.insert("image".into(), YamlValue::String(DEFAULT_DEV_IMAGE.into()));
    }

    if !volumes.is_empty() {
        docker.insert("volumes".into(), yaml_seq_strings(volumes));
    }

    Ok(docker)
}

/// Build the inline `.cnb.yml` config for `cnb ws image build`.
pub fn generate_image_build_cnb_yml(
    args: &ImageBuildArgs,
    detected: &DetectedRepoEnv,
    target_image: &str,
) -> Result<String> {
    let dockerfile = args.dockerfile.trim();
    if dockerfile.is_empty() {
        return Err(Error::Usage {
            message: "--dockerfile cannot be empty".into(),
        });
    }
    let arch = match workspace::non_empty(args.arch.as_deref()) {
        Some(a) => Some(resolve::normalize_arch(a)?),
        None => None,
    };
    if let Some(cpus) = args.cpus {
        resolve::validate_cpus(cpus, arch.as_deref())?;
    }
    let build_args = run::parse_env(&args.build_args)?;

    let mut pipeline = Mapping::new();
    pipeline.insert(
        "name".into(),
        YamlValue::String("cnb-ws-image-prebuild".into()),
    );

    let mut runner = Mapping::new();
    if let Some(cpus) = args.cpus {
        runner.insert("cpus".into(), YamlValue::Number(cpus.into()));
    }
    if let Some(tag) = arch.as_deref().and_then(layers::arch_runner_tag) {
        runner.insert("tags".into(), YamlValue::String(tag.into()));
    }
    if !runner.is_empty() {
        pipeline.insert("runner".into(), YamlValue::Object(runner));
    }

    let stages = match args.mode {
        ImageBuildMode::Push => {
            pipeline.insert(
                "services".into(),
                YamlValue::Array(vec![YamlValue::String("docker".into())]),
            );
            let mut build_cmd = format!(
                "docker build -f {} -t {}",
                util::shell_quote(dockerfile),
                util::shell_quote(target_image),
            );
            for (k, v) in &build_args {
                build_cmd.push_str(&format!(
                    " --build-arg {}",
                    util::shell_quote(&format!("{k}={v}"))
                ));
            }
            build_cmd.push_str(" .");
            let push_cmd = format!("docker push {}", util::shell_quote(target_image));

            let mut stage = Mapping::new();
            stage.insert(
                "name".into(),
                YamlValue::String("build and push workspace image".into()),
            );
            stage.insert(
                "script".into(),
                YamlValue::Array(vec![
                    YamlValue::String(build_cmd),
                    YamlValue::String(push_cmd),
                ]),
            );
            vec![YamlValue::Object(stage)]
        }
        ImageBuildMode::Cache => {
            let mut options = Mapping::new();
            options.insert(
                "dockerfile".into(),
                YamlValue::String(dockerfile.to_string()),
            );

            let (by_files, ver_files) = if !args.cache_by.is_empty() {
                let cleaned = layers::clean_string_list(&args.cache_by);
                (cleaned.clone(), cleaned)
            } else {
                (
                    detected.detected_build_by_files(),
                    detected.detected_lockfiles(),
                )
            };
            if !by_files.is_empty() {
                options.insert("by".into(), yaml_seq_strings(&by_files));
            }
            if !ver_files.is_empty() {
                options.insert("versionBy".into(), yaml_seq_strings(&ver_files));
            }
            if !build_args.is_empty() {
                let mut ba_map = Mapping::new();
                for (k, v) in &build_args {
                    ba_map.insert(k.clone(), YamlValue::String(v.clone()));
                }
                options.insert("buildArgs".into(), YamlValue::Object(ba_map));
            }
            options.insert("sync".into(), YamlValue::Bool(true));

            let mut exports = Mapping::new();
            exports.insert(
                "name".into(),
                YamlValue::String("DOCKER_CACHE_IMAGE_NAME".into()),
            );

            let mut stage = Mapping::new();
            stage.insert(
                "name".into(),
                YamlValue::String("build workspace cache image".into()),
            );
            stage.insert("type".into(), YamlValue::String("docker:cache".into()));
            stage.insert("options".into(), YamlValue::Object(options));
            stage.insert("exports".into(), YamlValue::Object(exports));
            vec![YamlValue::Object(stage)]
        }
    };

    pipeline.insert("stages".into(), YamlValue::Array(stages));

    let mut events = Mapping::new();
    events.insert(
        IMAGE_BUILD_TRIGGER_EVENT.into(),
        YamlValue::Array(vec![YamlValue::Object(pipeline)]),
    );
    let mut root = Mapping::new();
    root.insert("$".into(), YamlValue::Object(events));

    serde_saphyr::to_string(&YamlValue::Object(root)).map_err(Error::from)
}

pub(super) async fn image_build(args: &ImageBuildArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo_with_env(args.repo.as_deref()).await?;
    let branch = workspace::non_empty(args.branch.as_deref())
        .map(ToOwned::to_owned)
        .or_else(|| {
            if args.repo.is_none() && ctx.repo_override.is_none() {
                lifecycle::detect_local_branch(&ctx.cwd)
            } else {
                None
            }
        });

    let tag = args.tag.trim();
    if tag.is_empty() || tag.contains(':') || tag.contains(char::is_whitespace) {
        return Err(Error::Usage {
            message: format!("invalid --tag \"{tag}\""),
        });
    }
    let target_image = resolve::repo_dev_image(ctx.host(), &repo, tag);
    let shorthand = if tag == "latest" {
        "@repo".to_string()
    } else {
        format!("@repo:{tag}")
    };

    let detected = layers::detect_repo_env(ctx, &repo, branch.as_deref()).await;
    let config_yaml = generate_image_build_cnb_yml(args, &detected, &target_image)?;

    if args.dry_run {
        let preview = serde_json::json!({
            "repo": repo.slug(),
            "branch": branch,
            "mode": args.mode.as_str(),
            "image": target_image,
            "shorthand": shorthand,
            "config": config_yaml,
        });
        return util::emit(
            &ctx.out,
            &preview,
            &args.out.fields(),
            args.out.template.as_deref(),
            || {
                ctx.out.line(config_yaml.trim_end());
            },
        );
    }

    let req = StartBuildReq {
        branch: branch.clone(),
        config: Some(config_yaml),
        env: BTreeMap::new(),
        event: IMAGE_BUILD_TRIGGER_EVENT.into(),
        sha: None,
        sync: None,
        tag: None,
        title: Some(format!("Prebuild workspace image ({target_image})")),
    };

    let start_path = ctx.repo_path(&repo, "build/start");
    let started: StartBuild = ctx.client.post(&start_path, &req).await?;
    if started.success == Some(false) {
        return Err(Error::Api {
            status: 200,
            code: None,
            message: started
                .message
                .unwrap_or_else(|| "could not trigger workspace image build".into()),
            url: None,
        });
    }

    let sn = util::dash_owned(started.sn.as_deref());
    let log_url = workspace::non_empty(started.build_log_url.as_deref())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            ctx.repo_url(
                &repo,
                &format!("-/build/logs/{}", util::encode_segment(&sn)),
            )
        });

    let final_status = if args.wait && sn != "-" {
        lifecycle::wait_for_build_terminal(ctx, &repo, &sn, args.timeout).await?
    } else {
        "triggered".to_string()
    };

    let out_val = ImageBuildResult {
        sn: sn.clone(),
        repo: repo.slug(),
        branch,
        mode: args.mode.as_str().to_string(),
        dockerfile: args.dockerfile.clone(),
        image: target_image.clone(),
        shorthand: shorthand.clone(),
        build_log_url: Some(log_url.clone()),
        status: final_status.clone(),
    };

    util::emit(
        &ctx.out,
        &out_val,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.line(format!(
                "Image build {sn} ({final_status}) -> {target_image}"
            ));
            ctx.out
                .line(format!("Reuse with: cnb ws up --image {shorthand}"));
            ctx.out.line(log_url);
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::OutputArgs;
    use crate::cmd::workspace::image::CliLaunchOverrides;
    use crate::config::Config;

    #[test]
    fn generates_gpu_and_cpus_yaml_with_cow_volumes_and_keepalive() {
        let cfg = Config::default();
        let repo = RepoRef::new("acme", "engine");
        let overrides = CliLaunchOverrides {
            cpus: Some(32),
            gpu: true,
            dind: true,
            keep_alive: Some("2h".into()),
            volumes: vec!["/root/.cargo:cow".into()],
            env: vec!["RUST_LOG=info".into()],
            ..CliLaunchOverrides::default()
        };
        let spec = layers::resolve_launch_spec(&cfg, &overrides, Some(&repo)).unwrap();
        let mut detected = DetectedRepoEnv {
            has_ide_dockerfile: true,
            ..DetectedRepoEnv::default()
        };
        detected.root_files.insert("Cargo.toml".into());
        detected.root_files.insert("Cargo.lock".into());

        let yaml =
            generate_workspace_cnb_yml(&spec, &detected, "cnb.cool", &repo, Some("main")).unwrap();
        let parsed: YamlValue = serde_saphyr::from_str(&yaml).unwrap();
        let pipe = &parsed["$"][WS_API_TRIGGER_EVENT][0];

        assert_eq!(pipe["runner"]["cpus"].as_u64(), Some(32));
        assert_eq!(pipe["runner"]["tags"].as_str(), Some("cnb:arch:amd64:gpu"));
        assert_eq!(
            pipe["docker"]["build"]["dockerfile"].as_str(),
            Some(".ide/Dockerfile")
        );
        assert_eq!(
            pipe["docker"]["build"]["versionBy"][0].as_str(),
            Some("Cargo.lock")
        );
        let vols = pipe["docker"]["volumes"].as_array().unwrap();
        assert_eq!(vols.len(), 1);
        assert_eq!(vols[0].as_str(), Some("/root/.cargo:cow"));
        assert_eq!(pipe["env"]["RUST_LOG"].as_str(), Some("info"));

        let svcs = pipe["services"].as_array().unwrap();
        assert_eq!(svcs.len(), 2);
        assert_eq!(svcs[0]["options"]["keepAliveTimeout"].as_str(), Some("2h"));
        assert_eq!(svcs[1].as_str(), Some("docker"));
    }

    #[test]
    fn inherits_existing_cnb_yml_vscode_pipeline_stages_and_image() {
        let cfg = Config::default();
        let repo = RepoRef::new("acme", "web");
        let overrides = CliLaunchOverrides {
            cpus: Some(16),
            arch: Some("arm64".into()),
            ..CliLaunchOverrides::default()
        };
        let spec = layers::resolve_launch_spec(&cfg, &overrides, Some(&repo)).unwrap();
        let detected = DetectedRepoEnv {
            cnb_yml: Some(
                r#"
$:
  vscode:
    - docker:
        image: node:22
        volumes:
          - /root/.npm:copy-on-write
      services:
        - vscode
      stages:
        - name: install
          script: npm ci
"#
                .into(),
            ),
            ..DetectedRepoEnv::default()
        };

        let yaml = generate_workspace_cnb_yml(&spec, &detected, "cnb.cool", &repo, Some("feat/ui"))
            .unwrap();
        let parsed: YamlValue = serde_saphyr::from_str(&yaml).unwrap();
        let pipe = &parsed["$"][WS_API_TRIGGER_EVENT][0];

        assert_eq!(pipe["runner"]["cpus"].as_u64(), Some(16));
        assert_eq!(pipe["runner"]["tags"].as_str(), Some("cnb:arch:arm64:v8"));
        assert_eq!(pipe["docker"]["image"].as_str(), Some("node:22"));
        assert_eq!(
            pipe["docker"]["volumes"][0].as_str(),
            Some("/root/.npm:copy-on-write")
        );
        assert_eq!(pipe["stages"][0]["name"].as_str(), Some("install"));
        assert_eq!(pipe["services"][0].as_str(), Some("vscode"));
        assert!(extract_inherited_vscode_pipeline("", Some("main")).is_none());
        assert!(extract_inherited_vscode_pipeline("   \n", None).is_none());
    }

    #[test]
    fn generates_push_and_cache_image_prebuild_pipelines() {
        let mut detected = DetectedRepoEnv::default();
        detected.root_files.insert("package.json".into());
        detected.root_files.insert("pnpm-lock.yaml".into());

        let push_args = ImageBuildArgs {
            repo: None,
            branch: Some("main".into()),
            dockerfile: ".ide/Dockerfile".into(),
            tag: "v1".into(),
            mode: ImageBuildMode::Push,
            cache_by: vec![],
            build_args: vec!["NODE_ENV=development".into()],
            arch: None,
            cpus: Some(16),
            wait: false,
            timeout: 600,
            dry_run: true,
            out: OutputArgs::default(),
        };
        let push_yaml = generate_image_build_cnb_yml(
            &push_args,
            &detected,
            "docker.cnb.cool/org/web/dev-env:v1",
        )
        .unwrap();
        let parsed_push: YamlValue = serde_saphyr::from_str(&push_yaml).unwrap();
        let p = &parsed_push["$"][IMAGE_BUILD_TRIGGER_EVENT][0];
        assert_eq!(p["services"][0].as_str(), Some("docker"));
        assert_eq!(p["runner"]["cpus"].as_u64(), Some(16));
        let script0 = p["stages"][0]["script"][0].as_str().unwrap();
        assert!(script0.contains("docker build"));
        assert!(script0.contains("docker.cnb.cool/org/web/dev-env:v1"));

        let cache_args = ImageBuildArgs {
            mode: ImageBuildMode::Cache,
            ..push_args
        };
        let cache_yaml = generate_image_build_cnb_yml(
            &cache_args,
            &detected,
            "docker.cnb.cool/org/web/dev-env:v1",
        )
        .unwrap();
        let parsed_cache: YamlValue = serde_saphyr::from_str(&cache_yaml).unwrap();
        let stage = &parsed_cache["$"][IMAGE_BUILD_TRIGGER_EVENT][0]["stages"][0];
        assert_eq!(stage["type"].as_str(), Some("docker:cache"));
        assert_eq!(
            stage["options"]["dockerfile"].as_str(),
            Some(".ide/Dockerfile")
        );
        assert_eq!(
            stage["options"]["versionBy"][0].as_str(),
            Some("pnpm-lock.yaml")
        );
        assert_eq!(stage["options"]["sync"].as_bool(), Some(true));
    }

    #[test]
    fn enforces_arm64_cpu_bounds_across_inherited_and_overridden_runners() {
        let cfg = Config::default();
        let repo = RepoRef::new("acme", "arm-svc");

        // Inherited arm64 runner + explicit `--cpus 32` (without `--arch`) must fail validation
        let overrides_over_limit = CliLaunchOverrides {
            cpus: Some(32),
            ..CliLaunchOverrides::default()
        };
        let spec_over =
            layers::resolve_launch_spec(&cfg, &overrides_over_limit, Some(&repo)).unwrap();
        let detected_arm64 = DetectedRepoEnv {
            cnb_yml: Some(
                r#"
main:
  vscode:
    - runner:
        tags: cnb:arch:arm64:v8
        cpus: 8
      services:
        - vscode
"#
                .into(),
            ),
            ..DetectedRepoEnv::default()
        };
        assert!(
            generate_workspace_cnb_yml(
                &spec_over,
                &detected_arm64,
                "cnb.cool",
                &repo,
                Some("main")
            )
            .is_err()
        );

        // Inherited amd64 `cpus: 32` + explicit `--arch arm64` (without `--cpus`) clamps to 16
        let overrides_switch_arch = CliLaunchOverrides {
            arch: Some("arm64".into()),
            ..CliLaunchOverrides::default()
        };
        let spec_arch =
            layers::resolve_launch_spec(&cfg, &overrides_switch_arch, Some(&repo)).unwrap();
        let detected_amd64_heavy = DetectedRepoEnv {
            cnb_yml: Some(
                r#"
main:
  vscode:
    - runner:
        tags: cnb:arch:amd64
        cpus: 32
      services:
        - vscode
"#
                .into(),
            ),
            ..DetectedRepoEnv::default()
        };
        let yaml = generate_workspace_cnb_yml(
            &spec_arch,
            &detected_amd64_heavy,
            "cnb.cool",
            &repo,
            Some("main"),
        )
        .unwrap();
        let parsed: YamlValue = serde_saphyr::from_str(&yaml).unwrap();
        let pipe = &parsed["$"][WS_API_TRIGGER_EVENT][0];
        assert_eq!(pipe["runner"]["tags"].as_str(), Some("cnb:arch:arm64:v8"));
        assert_eq!(pipe["runner"]["cpus"].as_u64(), Some(16));
    }
}
