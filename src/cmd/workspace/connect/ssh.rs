use std::io::{self, IsTerminal};
use std::path::Path;
use std::process::{ExitStatus, Stdio};

use clap::Args;
use tokio::process::Command as AsyncCommand;

use super::endpoint::{self, DEFAULT_REMOTE_WORKDIR, SshEndpoint};
use super::sync::{self, SyncOptions};
use crate::cmd::util;
use crate::cmd::workspace::lifecycle;
use crate::cmd::workspace::model::WorkspaceDetailResult;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::repo::RepoRef;

/// Arguments for `cnb workspace ssh`.
#[derive(Debug, Args, Clone, Default)]
pub struct SshArgs {
    /// Workspace build serial number (e.g. `cnb-1qa-1i3f5ecau`)
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Workspace build serial number (flag form for scripting)
    #[arg(
        long = "sn",
        id = "ssh_sn_flag",
        value_name = "SN",
        hide = true,
        conflicts_with = "sn"
    )]
    pub sn_flag: Option<String>,

    /// Target branch when resolving or starting a workspace
    #[arg(short = 'b', long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Automatically start a workspace if none is running
    #[arg(short = 'a', long, visible_alias = "up")]
    pub auto_start: bool,

    /// Compute/image profile from `~/.cnb/config.yml` when auto-starting
    #[arg(short = 'P', long, value_name = "PROFILE")]
    pub profile: Option<String>,

    /// Remote directory to enter for interactive sessions
    #[arg(short = 'w', long, value_name = "DIR")]
    pub workdir: Option<String>,

    /// Print an OpenSSH `Host` stanza for `~/.ssh/config` instead of connecting
    #[arg(long)]
    pub config: bool,

    /// Extra arguments or remote command passed after `--` to `ssh`
    #[arg(last = true, value_name = "SSH_ARGS")]
    pub ssh_args: Vec<String>,
}

impl SshArgs {
    fn target_sn(&self) -> Option<&str> {
        self.sn.as_deref().or(self.sn_flag.as_deref())
    }
}

/// Arguments for `cnb workspace exec` (alias `run`).
#[derive(Debug, Args, Clone)]
pub struct ExecArgs {
    /// Workspace build serial number (optional; auto-resolved from repo/branch when omitted)
    #[arg(long, value_name = "SN")]
    pub sn: Option<String>,

    /// Target branch when resolving or auto-starting a workspace
    #[arg(short = 'b', long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Working directory inside the remote container
    #[arg(
        short = 'w',
        long,
        value_name = "DIR",
        default_value = DEFAULT_REMOTE_WORKDIR
    )]
    pub workdir: String,

    /// Automatically start a workspace if none is running
    #[arg(short = 'a', long, visible_alias = "up")]
    pub auto_start: bool,

    /// Compute/image profile from `~/.cnb/config.yml` when auto-starting
    #[arg(short = 'P', long, value_name = "PROFILE")]
    pub profile: Option<String>,

    /// Incrementally sync the local working tree to `/workspace` before executing
    #[arg(long)]
    pub sync: bool,

    /// Environment variables to export before running (`KEY=VAL`, repeatable)
    #[arg(short = 'e', long = "env", value_name = "KEY=VAL")]
    pub env: Vec<String>,

    /// Stop the workspace via `POST /workspace/stop` after the command finishes
    #[arg(long)]
    pub stop_after: bool,

    /// Allocate a pseudo-terminal (`ssh -t`) for interactive remote programs
    #[arg(long)]
    pub tty: bool,

    /// Command and arguments to run inside the workspace
    #[arg(
        required = true,
        num_args = 1..,
        trailing_var_arg = true,
        value_name = "COMMAND"
    )]
    pub command: Vec<String>,
}

/// Arguments for `cnb workspace cp`.
#[derive(Debug, Args, Clone)]
pub struct CpArgs {
    /// Workspace build serial number
    #[arg(long, value_name = "SN")]
    pub sn: Option<String>,

    /// Target branch when resolving or auto-starting a workspace
    #[arg(short = 'b', long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Automatically start a workspace if none is running
    #[arg(short = 'a', long, visible_alias = "up")]
    pub auto_start: bool,

    /// Compute/image profile from `~/.cnb/config.yml` when auto-starting
    #[arg(short = 'P', long, value_name = "PROFILE")]
    pub profile: Option<String>,

    /// Recursively copy entire directories (`scp -r`)
    #[arg(short = 'r', long)]
    pub recursive: bool,

    /// Source file(s) or directory(ies) — prefix remote paths with `remote:`
    #[arg(required = true, num_args = 1.., value_name = "SOURCES")]
    pub sources: Vec<String>,

    /// Destination file or directory — prefix remote paths with `remote:`
    #[arg(required = true, value_name = "DEST")]
    pub dest: String,
}

/// Entrypoint for `cnb workspace ssh`.
pub async fn run_ssh(args: &SshArgs, ctx: &Context) -> Result<()> {
    let auto_start = args.auto_start || args.profile.is_some();
    let (repo, sn, detail) = lifecycle::resolve_workspace_target(
        ctx,
        ctx.repo_override.as_deref(),
        args.branch.as_deref(),
        args.target_sn(),
        auto_start,
        args.profile.as_deref(),
    )
    .await?;

    if args.config {
        let endpoint = SshEndpoint::from_detail(&detail)?;
        let known_hosts = endpoint::prepare_managed_known_hosts(&endpoint, ctx.host())?;
        let stanza = endpoint.to_ssh_config(&sn, Some(&repo.full_name()), &known_hosts);
        println!("{stanza}");
        return Ok(());
    }

    ssh_into_detail_with_workdir(ctx, &detail, args.workdir.as_deref(), &args.ssh_args).await
}

/// Launch an SSH session (or run trailing `remote_args`) against a resolved [`WorkspaceDetailResult`].
pub async fn ssh_into_detail(
    ctx: &Context,
    _repo: &RepoRef,
    _sn: &str,
    detail: &WorkspaceDetailResult,
    remote_args: &[String],
) -> Result<()> {
    ssh_into_detail_with_workdir(ctx, detail, None, remote_args).await
}

async fn ssh_into_detail_with_workdir(
    ctx: &Context,
    detail: &WorkspaceDetailResult,
    workdir: Option<&str>,
    remote_args: &[String],
) -> Result<()> {
    let endpoint = SshEndpoint::from_detail(detail)?;
    let known_hosts = endpoint::prepare_managed_known_hosts(&endpoint, ctx.host())?;
    let interactive_tty = io::stdin().is_terminal() && io::stdout().is_terminal();
    let cmd_args = build_ssh_invocation_args(
        &endpoint,
        &known_hosts,
        workdir,
        remote_args,
        interactive_tty,
    );

    let status = endpoint::exec_ssh_inherit(
        ctx,
        &endpoint,
        &known_hosts,
        &cmd_args,
        "exec",
        "could not launch `ssh` client",
    )
    .await?;
    endpoint::propagate_exit_status(status)
}

/// Build the argument vector passed to `ssh` for `cnb ws ssh`.
pub fn build_ssh_invocation_args(
    endpoint: &SshEndpoint,
    known_hosts: &Path,
    workdir: Option<&str>,
    ssh_args: &[String],
    interactive_tty: bool,
) -> Vec<String> {
    let mut out = endpoint.base_ssh_args(known_hosts);
    let dest = endpoint.ssh_destination();

    if ssh_args.is_empty() {
        let target_dir = workdir.unwrap_or(DEFAULT_REMOTE_WORKDIR);
        if interactive_tty {
            out.push("-t".to_string());
            out.push(dest);
            out.push(build_interactive_login_script(target_dir));
        } else {
            out.push(dest);
            if let Some(explicit_dir) = workdir {
                out.push(format!(
                    "cd {} && exec \"${{SHELL:-/bin/sh}}\"",
                    util::shell_quote(explicit_dir)
                ));
            }
        }
        return out;
    }

    // Raw OpenSSH client flags (leading `-`) must precede the destination host
    if ssh_args[0].starts_with('-') {
        out.extend(ssh_args.iter().cloned());
        out.push(dest);
    } else {
        let dir = workdir.unwrap_or(DEFAULT_REMOTE_WORKDIR);
        out.push(dest);
        out.push(build_remote_exec_script(dir, &[], ssh_args));
    }
    out
}

fn build_interactive_login_script(workdir: &str) -> String {
    format!(
        "cd {} 2>/dev/null || true; exec \"${{SHELL:-/bin/sh}}\" -l",
        util::shell_quote(workdir)
    )
}

/// Validate `KEY=VAL` environment variable pairs.
pub fn parse_env_assignments(raw_envs: &[String]) -> Result<Vec<(String, String)>> {
    let mut pairs = Vec::with_capacity(raw_envs.len());
    for entry in raw_envs {
        let (key, val) = entry.split_once('=').ok_or_else(|| Error::Usage {
            message: format!("invalid --env `{entry}`: expected KEY=VALUE"),
        })?;
        if !is_valid_env_name(key) {
            return Err(Error::Usage {
                message: format!("invalid environment variable name `{key}` in `--env {entry}`"),
            });
        }
        pairs.push((key.to_string(), val.to_string()));
    }
    Ok(pairs)
}

fn is_valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Build the POSIX shell command executed remotely by `cnb ws exec`.
pub fn build_remote_exec_script(
    workdir: &str,
    env_vars: &[(String, String)],
    command: &[String],
) -> String {
    let cmd_str = if command.len() == 1 {
        command[0].clone()
    } else {
        command
            .iter()
            .map(|arg| util::shell_quote(arg))
            .collect::<Vec<_>>()
            .join(" ")
    };

    let mut segments = Vec::with_capacity(3);
    if !workdir.trim().is_empty() {
        segments.push(format!("cd {}", util::shell_quote(workdir)));
    }
    if !env_vars.is_empty() {
        let exports = env_vars
            .iter()
            .map(|(k, v)| format!("{k}={}", util::shell_quote(v)))
            .collect::<Vec<_>>()
            .join(" ");
        segments.push(format!("export {exports}"));
    }
    segments.push(cmd_str);
    segments.join(" && ")
}

fn validate_exec_workdir(workdir: &str) -> Result<&str> {
    if workdir.trim().is_empty() {
        return Err(Error::Usage {
            message: "--workdir cannot be empty".into(),
        });
    }
    Ok(workdir)
}

/// Entrypoint for `cnb workspace exec`.
pub async fn run_exec(args: &ExecArgs, ctx: &Context) -> Result<()> {
    if args.command.is_empty() || (args.command.len() == 1 && args.command[0].trim().is_empty()) {
        return Err(Error::Usage {
            message: "command cannot be empty".into(),
        });
    }
    validate_exec_workdir(&args.workdir)?;
    let env_pairs = parse_env_assignments(&args.env)?;

    let auto_start = args.auto_start || args.profile.is_some();
    let (_repo, sn, detail) = lifecycle::resolve_workspace_target(
        ctx,
        ctx.repo_override.as_deref(),
        args.branch.as_deref(),
        args.sn.as_deref(),
        auto_start,
        args.profile.as_deref(),
    )
    .await?;

    let outcome = exec_on_resolved_workspace(ctx, &sn, &detail, args, &env_pairs).await;

    if args.stop_after {
        ctx.out
            .note(format!("Stopping workspace {sn} (--stop-after)..."));
        if let Err(stop_err) = lifecycle::stop_workspace_by_sn(ctx, &sn).await {
            ctx.out.note(format!(
                "warning: failed to stop workspace {sn}: {stop_err}"
            ));
        }
    }

    let status = outcome?;
    endpoint::propagate_exit_status(status)
}

async fn exec_on_resolved_workspace(
    ctx: &Context,
    sn: &str,
    detail: &WorkspaceDetailResult,
    args: &ExecArgs,
    env_pairs: &[(String, String)],
) -> Result<ExitStatus> {
    let endpoint = SshEndpoint::from_detail(detail)?;
    let known_hosts = endpoint::prepare_managed_known_hosts(&endpoint, ctx.host())?;

    if args.sync {
        let src_dir = sync::resolve_sync_source_dir(&ctx.cwd, None)?;
        let opts = SyncOptions {
            src_dir,
            dest_dir: DEFAULT_REMOTE_WORKDIR.to_string(),
            dry_run: false,
            delete: false,
            exclude: Vec::new(),
        };
        ctx.out.note(format!(
            "Syncing local working tree to {sn}:{DEFAULT_REMOTE_WORKDIR}..."
        ));
        sync::sync_directory_to_endpoint(ctx, &endpoint, &known_hosts, &opts).await?;
    }

    let mut ssh_args = endpoint.base_ssh_args(&known_hosts);
    if args.tty {
        ssh_args.push("-t".to_string());
    }
    ssh_args.push(endpoint.ssh_destination());
    ssh_args.push(build_remote_exec_script(
        &args.workdir,
        env_pairs,
        &args.command,
    ));

    endpoint::exec_ssh_inherit(
        ctx,
        &endpoint,
        &known_hosts,
        &ssh_args,
        "exec",
        "could not launch `ssh` client",
    )
    .await
}

/// Parsed `cp` path operand (`local` vs `remote:<path>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CpOperand {
    Local(String),
    Remote(String),
}

/// Parse a `cp` path argument, translating relative `remote:` paths under `/workspace`.
pub fn parse_cp_operand(raw: &str) -> Result<CpOperand> {
    if raw.is_empty() {
        return Err(Error::Usage {
            message: "file path argument cannot be empty".into(),
        });
    }
    if raw.contains('\0') || raw.contains('\n') || raw.contains('\r') {
        return Err(Error::Usage {
            message: "rejected control character in `cp` path".into(),
        });
    }
    let Some(remote_tail) = raw.strip_prefix("remote:") else {
        return Ok(CpOperand::Local(sanitize_local_scp_path(raw)));
    };
    Ok(CpOperand::Remote(normalize_remote_workspace_path(
        remote_tail,
    )))
}

fn sanitize_local_scp_path(raw: &str) -> String {
    if raw.starts_with('/') || raw.starts_with('\\') || is_windows_drive_path(raw) {
        return raw.to_string();
    }
    let first_seg = raw.split(['/', '\\']).next().unwrap_or(raw);
    if first_seg.contains(':') {
        format!("./{raw}")
    } else {
        raw.to_string()
    }
}

fn is_windows_drive_path(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

fn normalize_remote_workspace_path(tail: &str) -> String {
    let trimmed = tail.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == "./" {
        return DEFAULT_REMOTE_WORKDIR.to_string();
    }
    if trimmed.starts_with('/') || trimmed == "~" || trimmed.starts_with("~/") {
        return trimmed.to_string();
    }
    let clean = trimmed.strip_prefix("./").unwrap_or(trimmed);
    format!("{DEFAULT_REMOTE_WORKDIR}/{clean}")
}

/// Build the `scp` argument vector for `cnb ws cp`, enforcing a single transfer direction.
pub fn build_scp_args(
    endpoint: &SshEndpoint,
    known_hosts: &Path,
    sources: &[String],
    dest: &str,
    recursive: bool,
) -> Result<Vec<String>> {
    if sources.is_empty() {
        return Err(Error::Usage {
            message: "`cp` requires at least one source path".into(),
        });
    }

    let parsed_sources: Vec<CpOperand> = sources
        .iter()
        .map(|s| parse_cp_operand(s))
        .collect::<Result<Vec<_>>>()?;
    let parsed_dest = parse_cp_operand(dest)?;

    let any_remote_src = parsed_sources
        .iter()
        .any(|op| matches!(op, CpOperand::Remote(_)));
    let all_remote_src = parsed_sources
        .iter()
        .all(|op| matches!(op, CpOperand::Remote(_)));
    let dest_is_remote = matches!(parsed_dest, CpOperand::Remote(_));

    if any_remote_src && !all_remote_src {
        return Err(Error::Usage {
            message: "cannot mix local and `remote:` source paths in a single `cp` command".into(),
        });
    }
    if !any_remote_src && !dest_is_remote {
        return Err(Error::Usage {
            message: "either source or destination must use `remote:<path>` (for example: `cnb ws cp ./file.txt remote:file.txt`)"
                .into(),
        });
    }
    if all_remote_src && dest_is_remote {
        return Err(Error::Usage {
            message: "both source and destination are `remote:`; use `cnb ws exec -- cp ...` for remote-to-remote copies"
                .into(),
        });
    }

    let mut args = endpoint.base_scp_args(known_hosts);
    if recursive {
        args.push("-r".to_string());
    }
    args.push("--".to_string());

    let host = endpoint.scp_host();
    let format_operand = |op: &CpOperand| match op {
        CpOperand::Local(p) => p.clone(),
        CpOperand::Remote(p) => format!("{}@{host}:{p}", endpoint.user),
    };
    args.extend(parsed_sources.iter().map(format_operand));
    args.push(format_operand(&parsed_dest));
    Ok(args)
}

/// Entrypoint for `cnb workspace cp`.
pub async fn run_cp(args: &CpArgs, ctx: &Context) -> Result<()> {
    let auto_start = args.auto_start || args.profile.is_some();
    let (_repo, _sn, detail) = lifecycle::resolve_workspace_target(
        ctx,
        ctx.repo_override.as_deref(),
        args.branch.as_deref(),
        args.sn.as_deref(),
        auto_start,
        args.profile.as_deref(),
    )
    .await?;

    let endpoint = SshEndpoint::from_detail(&detail)?;
    let known_hosts = endpoint::prepare_managed_known_hosts(&endpoint, ctx.host())?;
    let scp_args = build_scp_args(
        &endpoint,
        &known_hosts,
        &args.sources,
        &args.dest,
        args.recursive,
    )?;

    if ctx.debug {
        eprintln!("[debug] exec: scp {}", scp_args.join(" "));
    }

    let status = AsyncCommand::new("scp")
        .args(&scp_args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .await
        .map_err(|source| Error::Io {
            message: "could not launch `scp` client".into(),
            source,
        })?;

    endpoint::verify_known_hosts_after_connect(&known_hosts, &endpoint, ctx.host())?;
    if !status.success() {
        return Err(Error::Usage {
            message: format!(
                "`scp` exited with code {}",
                endpoint::exit_code_from_status(status)
            ),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, Parser, Subcommand};

    use super::*;
    use crate::cmd::workspace::connect::{CodeArgs, OpenArgs, PortsArgs, SyncArgs};

    #[test]
    fn scp_path_translation_handles_relative_absolute_home_and_windows_paths() {
        let ep = SshEndpoint::parse("ssh -p 2201 cnb-1qa@cnb.space").unwrap();
        let kh = Path::new("/tmp/cnb_known_hosts");

        assert_eq!(
            parse_cp_operand("remote:src/main.rs").unwrap(),
            CpOperand::Remote("/workspace/src/main.rs".into())
        );
        assert_eq!(
            parse_cp_operand("remote:./Cargo.toml").unwrap(),
            CpOperand::Remote("/workspace/Cargo.toml".into())
        );
        assert_eq!(
            parse_cp_operand("remote:").unwrap(),
            CpOperand::Remote("/workspace".into())
        );
        assert_eq!(
            parse_cp_operand("remote:.").unwrap(),
            CpOperand::Remote("/workspace".into())
        );
        assert_eq!(
            parse_cp_operand("remote:/etc/os-release").unwrap(),
            CpOperand::Remote("/etc/os-release".into())
        );
        assert_eq!(
            parse_cp_operand("remote:~/.bashrc").unwrap(),
            CpOperand::Remote("~/.bashrc".into())
        );
        assert_eq!(
            parse_cp_operand("C:\\Users\\dev\\a.txt").unwrap(),
            CpOperand::Local("C:\\Users\\dev\\a.txt".into())
        );
        assert_eq!(
            parse_cp_operand("D:/work/a.txt").unwrap(),
            CpOperand::Local("D:/work/a.txt".into())
        );
        assert_eq!(
            parse_cp_operand("foo:bar.txt").unwrap(),
            CpOperand::Local("./foo:bar.txt".into())
        );
        assert_eq!(
            parse_cp_operand("host:dir/file.txt").unwrap(),
            CpOperand::Local("./host:dir/file.txt".into())
        );
        assert_eq!(
            parse_cp_operand("./foo:bar.txt").unwrap(),
            CpOperand::Local("./foo:bar.txt".into())
        );
        assert_eq!(
            parse_cp_operand("sub/foo:bar.txt").unwrap(),
            CpOperand::Local("sub/foo:bar.txt".into())
        );

        let upload = build_scp_args(
            &ep,
            kh,
            &["./a.txt".to_string(), "./b.txt".to_string()],
            "remote:sub/dir",
            true,
        )
        .unwrap();
        assert_eq!(upload[0], "-P");
        assert_eq!(upload[1], "2201");
        assert!(upload.iter().any(|a| a == "-r"));
        assert_eq!(
            &upload[upload.len() - 3..],
            &[
                "./a.txt".to_string(),
                "./b.txt".to_string(),
                "cnb-1qa@cnb.space:/workspace/sub/dir".to_string()
            ]
        );

        let download = build_scp_args(
            &ep,
            kh,
            &["remote:target/release/cnb".to_string()],
            "./cnb-bin",
            false,
        )
        .unwrap();
        assert!(!download.iter().any(|a| a == "-r"));
        assert_eq!(
            &download[download.len() - 2..],
            &[
                "cnb-1qa@cnb.space:/workspace/target/release/cnb".to_string(),
                "./cnb-bin".to_string()
            ]
        );

        assert!(build_scp_args(&ep, kh, &["a".into()], "b", false).is_err());
        assert!(build_scp_args(&ep, kh, &["remote:a".into()], "remote:b", false).is_err());
        assert!(
            build_scp_args(&ep, kh, &["a".into(), "remote:b".into()], "remote:c", false).is_err()
        );
    }

    #[test]
    fn remote_exec_script_and_env_validation() {
        let envs = parse_env_assignments(&[
            "RUST_LOG=debug".to_string(),
            "MSG=hello 'world'".to_string(),
        ])
        .unwrap();
        let script = build_remote_exec_script(
            "/workspace",
            &envs,
            &["cargo".into(), "test".into(), "--nocapture".into()],
        );
        assert_eq!(
            script,
            "cd '/workspace' && export RUST_LOG='debug' MSG='hello '\\''world'\\''' && 'cargo' 'test' '--nocapture'"
        );

        let shell_script = build_remote_exec_script(
            "/workspace",
            &[],
            &["cargo fmt --check && cargo test".into()],
        );
        assert_eq!(
            shell_script,
            "cd '/workspace' && cargo fmt --check && cargo test"
        );

        assert!(parse_env_assignments(&["BAD-KEY=1".into()]).is_err());
        assert!(parse_env_assignments(&["123=1".into()]).is_err());
        assert!(parse_env_assignments(&["MISSING_EQUALS".into()]).is_err());
        assert!(validate_exec_workdir("/workspace").is_ok());
        assert!(validate_exec_workdir("").is_err());
        assert!(validate_exec_workdir("   ").is_err());
    }

    #[test]
    fn clap_args_parse_without_flag_collisions() {
        #[derive(Debug, Parser)]
        struct DummyCli {
            #[arg(short = 'R', long, global = true)]
            repo: Option<String>,
            #[command(subcommand)]
            sub: DummySub,
        }

        #[derive(Debug, Subcommand)]
        enum DummySub {
            Ssh(SshArgs),
            #[command(visible_alias = "run")]
            Exec(ExecArgs),
            Cp(CpArgs),
            Sync(SyncArgs),
            Open(OpenArgs),
            Code(CodeArgs),
            Ports(PortsArgs),
        }

        DummyCli::command().debug_assert();

        let parsed = DummyCli::try_parse_from([
            "cnb",
            "-R",
            "org/repo",
            "exec",
            "--sync",
            "-e",
            "FOO=bar",
            "cargo",
            "test",
            "--nocapture",
        ])
        .unwrap();
        match parsed.sub {
            DummySub::Exec(e) => {
                assert!(e.sync);
                assert_eq!(e.env, vec!["FOO=bar"]);
                assert_eq!(e.command, vec!["cargo", "test", "--nocapture"]);
            }
            other => panic!("unexpected {other:?}"),
        }

        let cp = DummyCli::try_parse_from([
            "cnb",
            "-R",
            "org/repo",
            "cp",
            "-r",
            "a.txt",
            "b.txt",
            "remote:dir/",
        ])
        .unwrap();
        match cp.sub {
            DummySub::Cp(c) => {
                assert!(c.recursive);
                assert_eq!(c.sources, vec!["a.txt", "b.txt"]);
                assert_eq!(c.dest, "remote:dir/");
            }
            other => panic!("unexpected {other:?}"),
        }

        let sync_flag =
            DummyCli::try_parse_from(["cnb", "sync", "--sn", "cnb-123", "--dry-run"]).unwrap();
        if let DummySub::Sync(s) = sync_flag.sub {
            assert_eq!(s.sn.as_deref().or(s.sn_flag.as_deref()), Some("cnb-123"));
            assert!(s.dry_run);
        }
    }
}
