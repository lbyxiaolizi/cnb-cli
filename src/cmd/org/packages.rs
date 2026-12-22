use clap::{Args, Subcommand};
use comfy_table::Table;

use crate::cli::OutputArgs;
use crate::cmd::org::model::{Artifact, PackageDetail, PackageTags};
use crate::cmd::{org, util};
use crate::context::Context;
use crate::error::Result;
use crate::{output, time};

#[derive(Debug, Args)]
pub struct PackagesArgs {
    #[command(subcommand)]
    pub command: PackagesCommand,
}

#[derive(Debug, Subcommand)]
pub enum PackagesCommand {
    /// List packages of a type
    List(PackagesListArgs),

    /// View package details
    View(PackageItemArgs),

    /// Delete a package
    Delete(PackageDeleteArgs),

    /// List package tags
    Tags(PackageTagsArgs),
}

#[derive(Debug, Args)]
pub struct PackagesListArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(value_name = "GROUP")]
    pub group: Option<String>,

    /// Package type (docker, helm, dockermodel, maven, npm, ohpm, pypi, nuget, composer, conan, cargo, all)
    #[arg(long, short = 'T', value_name = "TYPE", default_value = "all")]
    pub r#type: String,

    /// Sort order (pull_count, last_push_at, name_ascend, name_descend)
    #[arg(long)]
    pub ordering: Option<String>,

    /// Filter by package name
    #[arg(long)]
    pub name: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct PackageItemArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(long, value_name = "GROUP")]
    pub group: Option<String>,

    /// Package type (docker, npm, maven, ...)
    #[arg(value_name = "TYPE")]
    pub package_type: String,

    /// Package name
    #[arg(value_name = "NAME")]
    pub name: String,

    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Debug, Args)]
pub struct PackageDeleteArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(long, value_name = "GROUP")]
    pub group: Option<String>,

    /// Package type (docker, npm, maven, ...)
    #[arg(value_name = "TYPE")]
    pub package_type: String,

    /// Package name
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Skip the confirmation prompt
    #[arg(long, short)]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct PackageTagsArgs {
    /// Organization path, e.g. `cnb` or `cnb/team`
    #[arg(long, value_name = "GROUP")]
    pub group: Option<String>,

    /// Package type (docker, npm, maven, ...)
    #[arg(value_name = "TYPE")]
    pub package_type: String,

    /// Package name
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Sort order (pull_count, last_push_at)
    #[arg(long)]
    pub ordering: Option<String>,

    /// Filter by tag name
    #[arg(long, value_name = "TAG")]
    pub tag: Option<String>,

    #[command(flatten)]
    pub out: OutputArgs,
}

pub async fn run(args: &PackagesArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        PackagesCommand::List(x) => list(x, ctx).await,
        PackagesCommand::View(x) => view(x, ctx).await,
        PackagesCommand::Delete(x) => delete(x, ctx).await,
        PackagesCommand::Tags(x) => tags(x, ctx).await,
    }
}

fn package_path(group: &str, package_type: &str, name: &str) -> String {
    format!(
        "{}/-/packages/{}/{}",
        org::group_base(group),
        util::encode_segment(package_type),
        util::encode_package_path(name)
    )
}

fn normalize_package_type(raw: &str) -> String {
    match raw.trim() {
        "docker-model" | "docker_model" | "dockermodel" => "dockermodel".to_string(),
        other => other.to_string(),
    }
}

// Binary 1024-based units matching the web UI's artifact size display
fn human_size(bytes: Option<i64>) -> String {
    let Some(bytes) = bytes.filter(|&b| b >= 0) else {
        return "-".to_string();
    };
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

async fn list(args: &PackagesListArgs, ctx: &Context) -> Result<()> {
    let package_type = normalize_package_type(&args.r#type);
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    let path = format!("{}/-/packages", org::group_base(&group));
    let query = crate::query! {
        "type" => Some(&package_type),
        "ordering" => args.ordering.as_ref(),
        "name" => args.name.as_ref(),
    };
    let packages: Vec<Artifact> = org::fetch_page(ctx, &path, &query, &args.out).await?;

    util::emit(
        &ctx.out,
        &packages,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if packages.is_empty() {
                ctx.out.line("no packages found");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["NAME", "DESCRIPTION", "TAGS", "PULLS", "UPDATED"]);
                for package in &packages {
                    t.add_row(vec![
                        output::text_cell(package.display_name()),
                        output::text_cell(package.display_description()),
                        util::count_cell(package.tag_total.or(package.count)),
                        util::count_cell(package.pull_count),
                        output::text_cell(time::format_relative(
                            package
                                .updated_at
                                .as_deref()
                                .or(package.last_push_time.as_deref()),
                        )),
                    ]);
                }
            });
        },
    )
}

async fn view(args: &PackageItemArgs, ctx: &Context) -> Result<()> {
    let package_type = normalize_package_type(&args.package_type);
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    let path = package_path(&group, &package_type, &args.name);
    let detail: PackageDetail = ctx.client.get(&path, &[]).await?;
    let artifact = detail.for_type(&package_type).cloned().unwrap_or_default();

    util::emit(
        &ctx.out,
        &artifact,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.table(|t: &mut Table| {
                t.add_row(vec![
                    output::text_cell("name"),
                    output::text_cell(artifact.display_name()),
                ]);
                t.add_row(vec![
                    output::text_cell("type"),
                    output::text_cell(util::dash(Some(package_type.as_str()))),
                ]);
                t.add_row(vec![
                    output::text_cell("description"),
                    output::text_cell(artifact.display_description()),
                ]);
                t.add_row(vec![
                    output::text_cell("address"),
                    output::text_cell(util::dash(artifact.address.as_deref())),
                ]);
                t.add_row(vec![
                    output::text_cell("tags"),
                    output::text_cell(artifact.tag_total.unwrap_or(0).to_string()),
                ]);
                t.add_row(vec![
                    output::text_cell("pulls"),
                    output::text_cell(artifact.pull_count.unwrap_or(0).to_string()),
                ]);
                t.add_row(vec![
                    output::text_cell("recent pulls"),
                    output::text_cell(artifact.recent_pull_count.unwrap_or(0).to_string()),
                ]);
                t.add_row(vec![
                    output::text_cell("updated"),
                    output::text_cell(time::format_relative(
                        artifact
                            .updated_at
                            .as_deref()
                            .or(artifact.last_push_time.as_deref()),
                    )),
                ]);
            });
        },
    )
}

async fn delete(args: &PackageDeleteArgs, ctx: &Context) -> Result<()> {
    let package_type = normalize_package_type(&args.package_type);
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    let label = format!("{package_type}/{}", args.name);
    util::confirm_destructive(
        args.yes,
        &format!("delete package {label}? This cannot be undone."),
    )?;
    let path = package_path(&group, &package_type, &args.name);
    ctx.client.delete_empty(&path).await?;
    ctx.out.note(format!("deleted package {label}"));

    Ok(())
}

async fn tags(args: &PackageTagsArgs, ctx: &Context) -> Result<()> {
    let package_type = normalize_package_type(&args.package_type);
    let group = org::resolve_group(ctx, args.group.as_deref()).await?;
    let path = format!("{}/-/tags", package_path(&group, &package_type, &args.name));
    let query = crate::query! {
        "ordering" => args.ordering.as_ref(),
        "tag_name" => args.tag.as_ref(),
    };
    let tags: PackageTags = ctx.client.get(&path, &query).await?;
    let tags = tags.tags_for(&package_type);

    util::emit(
        &ctx.out,
        &tags,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if tags.is_empty() {
                ctx.out.line("no tags found");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec!["TAG", "SIZE", "PULLS", "DIGEST", "STATUS"]);
                for tag in tags {
                    t.add_row(vec![
                        output::text_cell(tag.display_name()),
                        output::text_cell(human_size(tag.size)),
                        util::count_cell(tag.pull_count),
                        output::text_cell(util::dash(tag.digest.as_deref())),
                        output::text_cell(util::dash(tag.status.as_deref())),
                    ]);
                }
            });
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_path_keeps_nested_names() {
        assert_eq!(
            package_path("cnb", "npm", "@scope/pkg"),
            "/cnb/-/packages/npm/@scope/pkg"
        );
        assert_eq!(
            package_path("cnb", "maven", "com.example:artifact"),
            "/cnb/-/packages/maven/com.example:artifact"
        );
        assert_eq!(
            package_path("cnb", "npm", "pkg?a=b#c"),
            "/cnb/-/packages/npm/pkg%3Fa=b%23c"
        );
    }

    #[test]
    fn normalize_package_type_collapses_docker_model() {
        assert_eq!(normalize_package_type("docker-model"), "dockermodel");
        assert_eq!(normalize_package_type("dockermodel"), "dockermodel");
        assert_eq!(normalize_package_type("docker"), "docker");
        assert_eq!(normalize_package_type("  npm "), "npm");
    }

    #[test]
    fn human_size_formats_binary_units() {
        assert_eq!(human_size(None), "-");
        assert_eq!(human_size(Some(-1)), "-");
        assert_eq!(human_size(Some(0)), "0 B");
        assert_eq!(human_size(Some(512)), "512 B");
        assert_eq!(human_size(Some(2048)), "2.0 KB");
        assert_eq!(human_size(Some(5 * 1024 * 1024)), "5.0 MB");
    }
}
