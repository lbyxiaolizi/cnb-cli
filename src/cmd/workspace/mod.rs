//! Cloud-Native Development Workspaces (`cnb workspace`, aliases `ws`, `cs`, `dev`, `codespace`).
//!
//! Submodules:
//! * [`model`] — CNB Workspace & Build OpenAPI request/response models
//! * [`lifecycle`] — `list`, `view`, `create` (`up`/`start`), `stop`, `rebuild`, `delete`, `logs`, `profile`
//! * [`image`] — container image discovery, shorthand resolution, auto-inheritance, and cloud pre-builds
//! * [`connect`] — `ssh`, `exec`, `cp`, `sync`, `open`, `code`, `ports`

pub mod connect;
pub mod image;
pub mod lifecycle;
pub mod model;

use clap::{Args, Subcommand};

use crate::context::Context;
use crate::error::Result;

/// Trim an optional string and treat blank values as `None`.
pub(super) fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

#[derive(Debug, Args)]
pub struct WorkspaceArgs {
    #[command(subcommand)]
    pub command: WorkspaceCommand,
}

impl WorkspaceArgs {
    /// Returns true for purely local commands (`profile` and `--dry-run` previews) that need no API credentials.
    pub fn needs_no_auth(&self) -> bool {
        match &self.command {
            WorkspaceCommand::Profile(_) => true,
            WorkspaceCommand::Create(a) => a.dry_run,
            WorkspaceCommand::Rebuild(a) => a.create.dry_run,
            WorkspaceCommand::Image(image::ImageArgs {
                command: image::ImageCommand::Build(a),
            }) => a.dry_run,
            _ => false,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum WorkspaceCommand {
    /// List your cloud-native development workspaces
    #[command(visible_alias = "ls")]
    List(lifecycle::ListArgs),

    /// Inspect workspace metadata, backup state, and IDE access URLs
    #[command(visible_alias = "info")]
    View(lifecycle::ViewArgs),

    /// Start or create a cloud-native workspace (supports dynamic CPU/ARM64/GPU & image reuse)
    #[command(visible_aliases = ["up", "start"])]
    Create(lifecycle::CreateArgs),

    /// Stop a running workspace (automatically backs up uncommitted changes)
    #[command(alias = "down")]
    Stop(lifecycle::StopArgs),

    /// Stop and recreate a workspace (restoring backed-up uncommitted files)
    Rebuild(lifecycle::RebuildArgs),

    /// Delete closed workspace history records (protects un-restored backups unless `--force`)
    #[command(visible_aliases = ["rm", "remove"])]
    Delete(lifecycle::DeleteArgs),

    /// View or stream startup pipeline logs for a workspace
    Logs(lifecycle::LogsArgs),

    /// Connect to a workspace over SSH or print an OpenSSH `Host` config stanza
    Ssh(connect::SshArgs),

    /// Execute a command inside a remote workspace over SSH
    #[command(visible_alias = "run")]
    Exec(connect::ExecArgs),

    /// Copy files or directories between local disk and `remote:<path>`
    Cp(connect::CpArgs),

    /// Incrementally sync the local working tree to `/workspace`
    Sync(connect::SyncArgs),

    /// Open a workspace in any of 15+ supported IDEs or WebIDE
    Open(connect::OpenArgs),

    /// Open a workspace in VS Code, VS Code Insiders, or WebIDE
    Code(connect::CodeArgs),

    /// Forward workspace ports locally or generate `.cnb.run` public preview URLs
    Ports(connect::PortsArgs),

    /// Discover or cloud-prebuild reusable Docker workspace images
    Image(image::ImageArgs),

    /// Manage reusable workspace compute & image profiles in `~/.cnb/config.yml`
    Profile(lifecycle::ProfileArgs),
}

/// Dispatch `cnb workspace <subcommand>`.
pub async fn run(args: &WorkspaceArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        WorkspaceCommand::List(a) => lifecycle::run_list(a, ctx).await,
        WorkspaceCommand::View(a) => lifecycle::run_view(a, ctx).await,
        WorkspaceCommand::Create(a) => lifecycle::run_create(a, ctx).await,
        WorkspaceCommand::Stop(a) => lifecycle::run_stop(a, ctx).await,
        WorkspaceCommand::Rebuild(a) => lifecycle::run_rebuild(a, ctx).await,
        WorkspaceCommand::Delete(a) => lifecycle::run_delete(a, ctx).await,
        WorkspaceCommand::Logs(a) => lifecycle::run_logs(a, ctx).await,
        WorkspaceCommand::Ssh(a) => connect::run_ssh(a, ctx).await,
        WorkspaceCommand::Exec(a) => connect::run_exec(a, ctx).await,
        WorkspaceCommand::Cp(a) => connect::run_cp(a, ctx).await,
        WorkspaceCommand::Sync(a) => connect::run_sync(a, ctx).await,
        WorkspaceCommand::Open(a) => connect::run_open(a, ctx).await,
        WorkspaceCommand::Code(a) => connect::run_code(a, ctx).await,
        WorkspaceCommand::Ports(a) => connect::run_ports(a, ctx).await,
        WorkspaceCommand::Image(a) => image::run_image(a, ctx).await,
        WorkspaceCommand::Profile(a) => lifecycle::run_profile(a, ctx).await,
    }
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, Parser};

    use super::*;

    #[derive(Debug, Parser)]
    struct TestRootCli {
        #[arg(short = 'R', long, global = true)]
        repo: Option<String>,
        #[arg(long, global = true)]
        host: Option<String>,
        #[arg(long, global = true)]
        debug: bool,
        #[arg(long, global = true)]
        no_color: bool,
        #[command(subcommand)]
        cmd: TestRootSub,
    }

    #[derive(Debug, Subcommand)]
    enum TestRootSub {
        #[command(visible_aliases = ["ws", "cs", "dev"], alias = "codespace")]
        Workspace(WorkspaceArgs),
    }

    #[test]
    fn workspace_command_tree_has_zero_clap_flag_collisions() {
        TestRootCli::command().debug_assert();
    }

    #[test]
    fn parses_all_workspace_aliases_and_flag_combinations() {
        let up = TestRootCli::try_parse_from([
            "cnb",
            "ws",
            "up",
            "--cpus",
            "32",
            "--gpu",
            "--cache-volume",
            "/root/.cargo:cow",
            "-R",
            "org/repo",
            "--json",
            "sn,mode",
            "-q",
            ".sn",
        ])
        .unwrap();
        let TestRootSub::Workspace(ws) = up.cmd;
        assert!(!ws.needs_no_auth());
        match ws.command {
            WorkspaceCommand::Create(c) => {
                assert_eq!(c.cpus, Some(32));
                assert!(c.gpu);
                assert_eq!(c.cache_volumes, vec!["/root/.cargo:cow"]);
                assert_eq!(c.out.jq.as_deref(), Some(".sn"));
            }
            other => panic!("expected Create, got {other:?}"),
        }

        let exec = TestRootCli::try_parse_from([
            "cnb",
            "cs",
            "exec",
            "--auto-start",
            "--sync",
            "--stop-after",
            "-P",
            "gpu-dev",
            "--",
            "cargo",
            "test",
            "--all",
        ])
        .unwrap();
        let TestRootSub::Workspace(ws_exec) = exec.cmd;
        match ws_exec.command {
            WorkspaceCommand::Exec(e) => {
                assert!(e.auto_start);
                assert!(e.sync);
                assert!(e.stop_after);
                assert_eq!(e.profile.as_deref(), Some("gpu-dev"));
                assert_eq!(e.command, vec!["cargo", "test", "--all"]);
            }
            other => panic!("expected Exec, got {other:?}"),
        }

        let prof = TestRootCli::try_parse_from([
            "cnb",
            "dev",
            "profile",
            "save",
            "cuda",
            "--cpus",
            "16",
            "--gpu-l40",
            "--image",
            "@repo:cuda",
        ])
        .unwrap();
        let TestRootSub::Workspace(ws_prof) = prof.cmd;
        assert!(ws_prof.needs_no_auth());
    }
}
