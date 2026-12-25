use clap::{Args, Subcommand};
use comfy_table::Table;
use serde::Serialize;

use crate::cli::OutputArgs;
use crate::cmd::workspace::{self, image};
use crate::cmd::{run, util};
use crate::config::{Config, WorkspaceProfile};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output;
use crate::repo::RepoRef;

#[derive(Debug, Args)]
pub struct ProfileArgs {
    #[command(subcommand)]
    pub command: ProfileCommand,
}

#[derive(Debug, Subcommand)]
pub enum ProfileCommand {
    /// List saved workspace profiles in `~/.cnb/config.yml`
    #[command(visible_alias = "ls")]
    List(ProfileListArgs),

    /// Save or update a reusable workspace compute & image profile
    #[command(visible_alias = "set")]
    Save(ProfileSaveArgs),

    /// Show details of a saved workspace profile
    #[command(visible_alias = "view")]
    Show(ProfileShowArgs),

    /// Delete a saved workspace profile
    #[command(visible_aliases = ["rm", "remove"])]
    Delete(ProfileDeleteArgs),
}

#[derive(Debug, Args)]
pub struct ProfileListArgs {
    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct ProfileSaveArgs {
    /// Profile name (used with `cnb ws up -P <NAME>` or `cnb ws exec -P <NAME>`)
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Prebuilt container image (e.g. `@repo:latest`, `@org/pkg:tag`, or full image ref)
    #[arg(short = 'i', long, value_name = "IMAGE")]
    pub image: Option<String>,

    /// Repository-relative Dockerfile path for content-hashed `docker.build`
    #[arg(short = 'f', long, value_name = "PATH")]
    pub dockerfile: Option<String>,

    /// Lockfiles / dependency files for `docker.build` cache hashing
    #[arg(long, value_name = "FILES", value_delimiter = ',')]
    pub cache_by: Vec<String>,

    /// Node cache volume declarations (e.g. `/root/.cargo:cow`, repeatable)
    #[arg(long = "cache-volume", visible_alias = "volume", value_name = "SPEC")]
    pub cache_volumes: Vec<String>,

    /// Runner CPU architecture (`amd64` or `arm64`)
    #[arg(long, value_name = "ARCH")]
    pub arch: Option<String>,

    /// Requested CPU cores (`1..=64` on amd64, `1..=16` on arm64)
    #[arg(long, value_name = "CORES")]
    pub cpus: Option<u32>,

    /// Request a GPU development node (`cnb:arch:amd64:gpu`)
    #[arg(long, conflicts_with = "gpu_l40")]
    pub gpu: bool,

    /// Request an L40 GPU development node (`cnb:arch:amd64:gpu:L40`)
    #[arg(long)]
    pub gpu_l40: bool,

    /// Inject Docker-in-Docker service (`services: [docker]`)
    #[arg(long)]
    pub dind: bool,

    /// Idle keep-alive timeout before automatic recycling (e.g. `30m`, `2h`)
    #[arg(long, value_name = "DURATION")]
    pub keep_alive: Option<String>,

    /// Preferred IDE client (`vscode`, `cursor`, `zed`, `antigravity`, `web`, ...)
    #[arg(long, value_name = "IDE")]
    pub ide: Option<String>,

    /// Environment variables `KEY=VALUE` (repeatable)
    #[arg(short = 'e', long = "env", value_name = "KEY=VALUE")]
    pub env: Vec<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct ProfileShowArgs {
    /// Profile name to inspect
    #[arg(value_name = "NAME")]
    pub name: String,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct ProfileDeleteArgs {
    /// Profile name to remove
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Do not error if the profile does not exist / skip confirmation
    #[arg(short = 'f', long)]
    pub force: bool,

    /// Alias for non-interactive confirmation
    #[arg(short = 'y', long)]
    pub yes: bool,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Clone, Serialize)]
pub struct NamedProfile {
    pub name: String,
    #[serde(flatten)]
    pub profile: WorkspaceProfile,
}

pub async fn run_profile(args: &ProfileArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        ProfileCommand::List(a) => profile_list(a, ctx),
        ProfileCommand::Save(a) => profile_save(a, ctx),
        ProfileCommand::Show(a) => profile_show(a, ctx),
        ProfileCommand::Delete(a) => profile_delete(a, ctx),
    }
}

fn profile_list(args: &ProfileListArgs, ctx: &Context) -> Result<()> {
    let cfg = Config::load().unwrap_or_else(|_| ctx.cfg.clone());
    let rows: Vec<NamedProfile> = cfg
        .profiles
        .iter()
        .map(|(name, p)| NamedProfile {
            name: name.clone(),
            profile: p.clone(),
        })
        .collect();

    util::emit(
        &ctx.out,
        &rows,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if rows.is_empty() {
                ctx.out.note(
                    "no workspace profiles saved; create one with `cnb ws profile save <name> --cpus 16`",
                );
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    "NAME",
                    "COMPUTE",
                    "IMAGE / DOCKERFILE",
                    "VOLUMES",
                    "KEEP-ALIVE",
                    "IDE",
                ]);
                for row in &rows {
                    let p = &row.profile;
                    t.add_row(vec![
                        output::text_cell(&row.name),
                        output::text_cell(describe_profile_compute(p)),
                        output::text_cell(describe_profile_image(p)),
                        output::text_cell(if p.volumes.is_empty() {
                            "-".to_string()
                        } else {
                            p.volumes.join(", ")
                        }),
                        output::text_cell(util::dash(p.keep_alive.as_deref())),
                        output::text_cell(util::dash(p.ide.as_deref())),
                    ]);
                }
            });
        },
    )
}

fn profile_save(args: &ProfileSaveArgs, ctx: &Context) -> Result<()> {
    let name = args.name.trim();
    if name.is_empty() || name.contains(char::is_whitespace) {
        return Err(Error::Usage {
            message: "profile name must be a non-empty identifier without spaces".into(),
        });
    }

    let arch = match workspace::non_empty(args.arch.as_deref()) {
        Some(a) => Some(image::normalize_arch(a)?),
        None => None,
    };
    let gpu = if args.gpu_l40 {
        Some("l40".to_string())
    } else if args.gpu {
        Some("gpu".to_string())
    } else {
        None
    };
    if gpu.is_some() && arch.as_deref() == Some("arm64") {
        return Err(Error::Usage {
            message: "GPU profiles cannot target `arm64`".into(),
        });
    }
    if let Some(cpus) = args.cpus {
        image::validate_cpus(cpus, arch.as_deref())?;
    }
    let keep_alive = match workspace::non_empty(args.keep_alive.as_deref()) {
        Some(ka) => Some(image::validate_keep_alive(ka)?),
        None => None,
    };

    // Validate `@repo[:tag]` syntax with a placeholder repo, keeping it unexpanded for reuse across repos
    let img = match workspace::non_empty(args.image.as_deref()) {
        Some(raw) if raw == "@repo" || raw.starts_with("@repo:") => {
            let placeholder = RepoRef::new("org", "repo");
            let _ = image::resolve_image_ref(raw, ctx.host(), Some(&placeholder))?;
            Some(raw.to_string())
        }
        Some(raw) => Some(image::resolve_image_ref(raw, ctx.host(), None)?),
        None => None,
    };

    let dockerfile = workspace::non_empty(args.dockerfile.as_deref()).map(ToOwned::to_owned);
    let mut volumes = Vec::with_capacity(args.cache_volumes.len());
    for v in &args.cache_volumes {
        volumes.push(image::normalize_volume_spec(v)?);
    }
    let volumes = image::merge_volumes(&[volumes]);
    let cache_by = image::clean_string_list(&args.cache_by);
    let env = run::parse_env(&args.env)?;
    let ide = workspace::non_empty(args.ide.as_deref()).map(ToOwned::to_owned);

    let profile = WorkspaceProfile {
        image: img,
        dockerfile,
        cache_by,
        volumes,
        arch,
        cpus: args.cpus,
        gpu,
        dind: args.dind,
        keep_alive,
        ide,
        env,
    };

    let mut cfg = Config::load_raw().unwrap_or_else(|_| ctx.cfg.clone());
    cfg.profiles.insert(name.to_string(), profile.clone());
    cfg.save()?;

    let out_val = NamedProfile {
        name: name.to_string(),
        profile,
    };
    util::emit(
        &ctx.out,
        &out_val,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.line(format!("Saved workspace profile \"{name}\""));
        },
    )
}

fn profile_show(args: &ProfileShowArgs, ctx: &Context) -> Result<()> {
    let name = args.name.trim();
    let cfg = Config::load().unwrap_or_else(|_| ctx.cfg.clone());
    let profile = cfg
        .profiles
        .get(name)
        .cloned()
        .ok_or_else(|| Error::Usage {
            message: format!(
                "workspace profile \"{name}\" not found; run `cnb ws profile list` to inspect saved profiles"
            ),
        })?;

    let out_val = NamedProfile {
        name: name.to_string(),
        profile: profile.clone(),
    };
    util::emit(
        &ctx.out,
        &out_val,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.table(|t: &mut Table| {
                t.add_row(vec![output::text_cell("name"), output::text_cell(name)]);
                t.add_row(vec![
                    output::text_cell("compute"),
                    output::text_cell(describe_profile_compute(&profile)),
                ]);
                t.add_row(vec![
                    output::text_cell("image"),
                    output::text_cell(util::dash(profile.image.as_deref())),
                ]);
                t.add_row(vec![
                    output::text_cell("dockerfile"),
                    output::text_cell(util::dash(profile.dockerfile.as_deref())),
                ]);
                t.add_row(vec![
                    output::text_cell("cache_by"),
                    output::text_cell(if profile.cache_by.is_empty() {
                        "-".into()
                    } else {
                        profile.cache_by.join(", ")
                    }),
                ]);
                t.add_row(vec![
                    output::text_cell("volumes"),
                    output::text_cell(if profile.volumes.is_empty() {
                        "-".into()
                    } else {
                        profile.volumes.join(", ")
                    }),
                ]);
                t.add_row(vec![
                    output::text_cell("dind"),
                    output::text_cell(profile.dind.to_string()),
                ]);
                t.add_row(vec![
                    output::text_cell("keep_alive"),
                    output::text_cell(util::dash(profile.keep_alive.as_deref())),
                ]);
                t.add_row(vec![
                    output::text_cell("ide"),
                    output::text_cell(util::dash(profile.ide.as_deref())),
                ]);
                t.add_row(vec![
                    output::text_cell("env"),
                    output::text_cell(format_profile_env(&profile.env)),
                ]);
            });
        },
    )
}

fn format_profile_env(env_map: &std::collections::BTreeMap<String, String>) -> String {
    if env_map.is_empty() {
        "-".into()
    } else {
        env_map
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn profile_delete(args: &ProfileDeleteArgs, ctx: &Context) -> Result<()> {
    let _ = args.yes;
    let name = args.name.trim();
    let mut cfg = Config::load_raw().unwrap_or_else(|_| ctx.cfg.clone());
    let existed = cfg.profiles.remove(name).is_some();
    if !existed && !args.force {
        return Err(Error::Usage {
            message: format!("workspace profile \"{name}\" not found"),
        });
    }
    if existed {
        cfg.save()?;
    }

    let out_val = serde_json::json!({
        "name": name,
        "deleted": existed,
    });
    util::emit(
        &ctx.out,
        &out_val,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out
                .line(format!("Deleted workspace profile \"{name}\""));
        },
    )
}

fn describe_profile_compute(p: &WorkspaceProfile) -> String {
    let mut parts = Vec::new();
    if let Some(cpus) = p.cpus {
        parts.push(format!("{cpus}c/{}G", cpus * 2));
    }
    if let Some(arch) = p.arch.as_deref() {
        parts.push(arch.to_string());
    }
    if let Some(gpu) = p.gpu.as_deref() {
        if gpu.eq_ignore_ascii_case("l40") {
            parts.push("gpu:L40".into());
        } else {
            parts.push("gpu".into());
        }
    }
    if p.dind {
        parts.push("dind".into());
    }
    if parts.is_empty() {
        "default".into()
    } else {
        parts.join(", ")
    }
}

fn describe_profile_image(p: &WorkspaceProfile) -> String {
    if let Some(df) = p.dockerfile.as_deref() {
        return format!("build:{df}");
    }
    if let Some(img) = p.image.as_deref() {
        return img.to_string();
    }
    "auto-inherit".into()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use clap::Parser;

    use super::*;

    #[derive(Debug, Parser)]
    struct TestProfileCli {
        #[command(flatten)]
        args: ProfileArgs,
    }

    #[test]
    fn profile_save_rejects_conflicting_gpu_flags_and_formats_env() {
        assert!(
            TestProfileCli::try_parse_from(["profile", "save", "dual", "--gpu", "--gpu-l40"])
                .is_err()
        );
        assert_eq!(format_profile_env(&BTreeMap::new()), "-");
        let env_map =
            BTreeMap::from([("A".to_string(), "1".to_string()), ("B".into(), "2".into())]);
        assert_eq!(format_profile_env(&env_map), "A=1, B=2");
    }
}
