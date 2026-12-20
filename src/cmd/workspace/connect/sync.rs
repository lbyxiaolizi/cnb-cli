use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::{fs, io, str};

use clap::Args;
use tokio::io::AsyncWriteExt;
use tokio::process::Command as AsyncCommand;

use super::endpoint::{self, DEFAULT_REMOTE_WORKDIR, SshEndpoint};
use crate::cmd::util;
use crate::cmd::workspace::lifecycle;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::repo;

/// Arguments for `cnb workspace sync`.
#[derive(Debug, Args, Clone, Default)]
pub struct SyncArgs {
    /// Workspace build serial number
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Workspace build serial number (flag form for scripting/MCP)
    #[arg(
        long = "sn",
        id = "sync_sn_flag",
        value_name = "SN",
        hide = true,
        conflicts_with = "sn"
    )]
    pub sn_flag: Option<String>,

    /// Target branch when resolving or auto-starting a workspace
    #[arg(short = 'b', long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Automatically start a workspace if none is running
    #[arg(short = 'a', long, visible_alias = "up")]
    pub auto_start: bool,

    /// Compute/image profile from `~/.cnb/config.yml` when auto-starting
    #[arg(short = 'P', long, value_name = "PROFILE")]
    pub profile: Option<String>,

    /// Local directory to sync (defaults to current git repository root, or cwd)
    #[arg(short = 's', long, value_name = "DIR")]
    pub source: Option<PathBuf>,

    /// Remote destination directory
    #[arg(
        short = 'd',
        long,
        value_name = "DIR",
        default_value = DEFAULT_REMOTE_WORKDIR
    )]
    pub dest: String,

    /// Preview files that would be synced without modifying the remote workspace
    #[arg(short = 'n', long)]
    pub dry_run: bool,

    /// Delete extraneous files on the remote side (`rsync --delete`)
    #[arg(long)]
    pub delete: bool,

    /// Exclude paths matching `PATTERN` (repeatable)
    #[arg(short = 'x', long = "exclude", value_name = "PATTERN")]
    pub exclude: Vec<String>,
}

impl SyncArgs {
    fn target_sn(&self) -> Option<&str> {
        self.sn.as_deref().or(self.sn_flag.as_deref())
    }
}

/// Options controlling a working-tree sync operation.
#[derive(Debug, Clone)]
pub struct SyncOptions {
    pub src_dir: PathBuf,
    pub dest_dir: String,
    pub dry_run: bool,
    pub delete: bool,
    pub exclude: Vec<String>,
}

pub(super) fn resolve_sync_source_dir(cwd: &Path, explicit: Option<&Path>) -> Result<PathBuf> {
    let dir = match explicit {
        Some(p) => p.to_path_buf(),
        None => repo::find_repo_root(cwd).unwrap_or_else(|| cwd.to_path_buf()),
    };
    if !dir.exists() {
        return Err(Error::Usage {
            message: format!("sync source directory `{}` does not exist", dir.display()),
        });
    }
    if !dir.is_dir() {
        return Err(Error::Usage {
            message: format!("sync source `{}` is not a directory", dir.display()),
        });
    }
    Ok(dir)
}

/// Build the `rsync` argument vector for incremental `.gitignore`-aware sync over SSH.
pub fn build_rsync_args(
    endpoint: &SshEndpoint,
    known_hosts: &Path,
    opts: &SyncOptions,
) -> Vec<String> {
    let mut args = vec!["-az".to_string()];
    if opts.dry_run {
        args.push("--dry-run".to_string());
        args.push("--itemize-changes".to_string());
    }
    if opts.delete {
        args.push("--delete".to_string());
    }
    args.push("--filter=:- .gitignore".to_string());
    args.push("--exclude=.git".to_string());
    for pat in &opts.exclude {
        args.push(format!("--exclude={pat}"));
    }
    args.push("-e".to_string());
    args.push(endpoint.rsync_rsh_command(known_hosts));

    let mut src = opts.src_dir.display().to_string();
    if !src.ends_with('/') {
        src.push('/');
    }
    args.push(src);

    let clean_dest = opts.dest_dir.trim_end_matches('/');
    let remote_dest = if clean_dest.is_empty() {
        "/".to_string()
    } else {
        format!("{clean_dest}/")
    };
    args.push(format!(
        "{}@{}:{remote_dest}",
        endpoint.user,
        endpoint.scp_host()
    ));
    args
}

/// Build arguments for `git` to enumerate tracked and untracked non-ignored files (`-z`).
pub fn build_git_ls_files_args(src_dir: &Path) -> Vec<String> {
    vec![
        "-C".to_string(),
        src_dir.display().to_string(),
        "ls-files".to_string(),
        "-co".to_string(),
        "--exclude-standard".to_string(),
        "-z".to_string(),
    ]
}

/// Build arguments for local `tar` packing a NUL-separated file list to stdout.
pub fn build_local_tar_create_args(src_dir: &Path) -> Vec<String> {
    vec![
        "-C".to_string(),
        src_dir.display().to_string(),
        "--null".to_string(),
        "-T".to_string(),
        "-".to_string(),
        "-czf".to_string(),
        "-".to_string(),
    ]
}

/// Build the remote shell command that extracts a gzipped tar stream into `dest_dir`.
pub fn build_remote_tar_extract_cmd(dest_dir: &str) -> String {
    let quoted = util::shell_quote(dest_dir);
    format!("mkdir -p {quoted} && tar -xzf - -C {quoted}")
}

/// Entrypoint for `cnb workspace sync`.
pub async fn run_sync(args: &SyncArgs, ctx: &Context) -> Result<()> {
    if args.dest.trim().is_empty() {
        return Err(Error::Usage {
            message: "remote destination directory cannot be empty".into(),
        });
    }
    let src_dir = resolve_sync_source_dir(&ctx.cwd, args.source.as_deref())?;

    let auto_start = args.auto_start || args.profile.is_some();
    let (_repo, sn, detail) = lifecycle::resolve_workspace_target(
        ctx,
        ctx.repo_override.as_deref(),
        args.branch.as_deref(),
        args.target_sn(),
        auto_start,
        args.profile.as_deref(),
    )
    .await?;

    let endpoint = SshEndpoint::from_detail(&detail)?;
    let known_hosts = endpoint::prepare_managed_known_hosts(&endpoint, ctx.host())?;
    let opts = SyncOptions {
        src_dir,
        dest_dir: args.dest.clone(),
        dry_run: args.dry_run,
        delete: args.delete,
        exclude: args.exclude.clone(),
    };

    sync_directory_to_endpoint(ctx, &endpoint, &known_hosts, &opts).await?;
    if !args.dry_run {
        ctx.out.note(format!(
            "Synced {} -> {sn}:{}",
            opts.src_dir.display(),
            opts.dest_dir
        ));
    }
    Ok(())
}

pub(super) async fn sync_directory_to_endpoint(
    ctx: &Context,
    endpoint: &SshEndpoint,
    known_hosts: &Path,
    opts: &SyncOptions,
) -> Result<()> {
    if has_local_rsync().await {
        let rsync_args = build_rsync_args(endpoint, known_hosts, opts);
        if ctx.debug {
            eprintln!("[debug] sync (rsync): rsync {}", rsync_args.join(" "));
        }
        let status = AsyncCommand::new("rsync")
            .args(&rsync_args)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .await;

        match status {
            Ok(s) if s.success() => {
                endpoint::verify_known_hosts_after_connect(known_hosts, endpoint, ctx.host())?;
                return Ok(());
            }
            // Exit 12/127 indicates `rsync` is missing on the remote image; fall back unless `--delete` requires it
            Ok(s) if matches!(s.code(), Some(12 | 127)) && !opts.delete => {
                ctx.out.note(
                    "Remote `rsync` unavailable; falling back to `git ls-files + tar` over SSH...",
                );
            }
            Ok(s) => {
                return Err(Error::Usage {
                    message: format!(
                        "`rsync` failed with exit code {}",
                        endpoint::exit_code_from_status(s)
                    ),
                });
            }
            Err(_) => {
                ctx.out.note(
                    "Local `rsync` unavailable; falling back to `git ls-files + tar` over SSH...",
                );
            }
        }
    } else if ctx.debug {
        eprintln!("[debug] local `rsync` not found; using `git ls-files + tar` fallback");
    }

    sync_via_tar_fallback(ctx, endpoint, known_hosts, opts).await
}

async fn has_local_rsync() -> bool {
    AsyncCommand::new("rsync")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .is_ok_and(|s| s.success())
}

async fn sync_via_tar_fallback(
    ctx: &Context,
    endpoint: &SshEndpoint,
    known_hosts: &Path,
    opts: &SyncOptions,
) -> Result<()> {
    let files = collect_sync_files(&opts.src_dir, &opts.exclude).await?;

    if opts.dry_run {
        for rel in &files {
            ctx.out.line(rel);
        }
        return Ok(());
    }

    if files.is_empty() {
        return Ok(());
    }

    let mut nul_payload = Vec::new();
    for rel in &files {
        nul_payload.extend_from_slice(rel.as_bytes());
        nul_payload.push(0);
    }

    let tar_args = build_local_tar_create_args(&opts.src_dir);
    let mut ssh_args = endpoint.base_ssh_args(known_hosts);
    ssh_args.push(endpoint.ssh_destination());
    ssh_args.push(build_remote_tar_extract_cmd(&opts.dest_dir));

    if ctx.debug {
        eprintln!(
            "[debug] sync (tar fallback): tar {} | ssh {}",
            tar_args.join(" "),
            ssh_args.join(" ")
        );
    }

    let mut tar_child = AsyncCommand::new("tar")
        .args(&tar_args)
        // Suppress macOS AppleDouble `._*` entries on Linux targets
        .env("COPYFILE_DISABLE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|source| Error::Io {
            message: "could not spawn local `tar` for workspace sync".into(),
            source,
        })?;

    let tar_stdout: Stdio = tar_child
        .stdout
        .take()
        .ok_or_else(|| Error::Io {
            message: "could not capture `tar` stdout pipe".into(),
            source: io::Error::other("missing stdout pipe"),
        })?
        .try_into()
        .map_err(|source| Error::Io {
            message: "could not convert `tar` stdout into `ssh` stdin".into(),
            source,
        })?;

    let mut ssh_child = AsyncCommand::new("ssh")
        .args(&ssh_args)
        .stdin(tar_stdout)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|source| Error::Io {
            message: "could not spawn `ssh` for workspace sync".into(),
            source,
        })?;

    if let Some(mut tar_stdin) = tar_child.stdin.take() {
        tar_stdin
            .write_all(&nul_payload)
            .await
            .map_err(|source| Error::Io {
                message: "failed writing file list to local `tar`".into(),
                source,
            })?;
        let _ = tar_stdin.shutdown().await;
    }

    let (tar_status, ssh_status) = tokio::try_join!(tar_child.wait(), ssh_child.wait())?;
    endpoint::verify_known_hosts_after_connect(known_hosts, endpoint, ctx.host())?;

    if !tar_status.success() {
        return Err(Error::Usage {
            message: format!(
                "local `tar` exited with code {}",
                endpoint::exit_code_from_status(tar_status)
            ),
        });
    }
    if !ssh_status.success() {
        return Err(Error::Usage {
            message: format!(
                "remote `tar` extraction over SSH exited with code {}",
                endpoint::exit_code_from_status(ssh_status)
            ),
        });
    }
    Ok(())
}

async fn collect_sync_files(src_dir: &Path, exclude: &[String]) -> Result<Vec<String>> {
    if src_dir.join(".git").exists() {
        let git_args = build_git_ls_files_args(src_dir);
        if let Ok(out) = AsyncCommand::new("git")
            .args(&git_args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .await
            && out.status.success()
        {
            let mut results = Vec::new();
            let mut start = 0usize;
            while start < out.stdout.len() {
                let end = memchr::memchr(0, &out.stdout[start..])
                    .map_or(out.stdout.len(), |off| start + off);
                let raw = &out.stdout[start..end];
                start = end + 1;
                if raw.is_empty() {
                    continue;
                }
                let Ok(rel) = str::from_utf8(raw) else {
                    continue;
                };
                if rel == ".git" || rel.starts_with(".git/") || should_exclude_path(rel, exclude) {
                    continue;
                }
                // Skip tracked files deleted locally in the working tree
                if src_dir.join(rel).symlink_metadata().is_ok() {
                    results.push(rel.to_string());
                }
            }
            return Ok(results);
        }
    }

    let mut results = Vec::new();
    walk_dir_relative(src_dir, src_dir, exclude, &mut results)?;
    results.sort();
    Ok(results)
}

fn walk_dir_relative(
    root: &Path,
    current: &Path,
    exclude: &[String],
    out: &mut Vec<String>,
) -> Result<()> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let path = entry.path();
        let Ok(rel_path) = path.strip_prefix(root) else {
            continue;
        };
        let rel_str = rel_path.to_string_lossy().replace('\\', "/");
        if rel_str == ".git"
            || rel_str.starts_with(".git/")
            || should_exclude_path(&rel_str, exclude)
        {
            continue;
        }
        let meta = fs::symlink_metadata(&path)?;
        if meta.is_dir() {
            walk_dir_relative(root, &path, exclude, out)?;
        } else {
            out.push(rel_str);
        }
    }
    Ok(())
}

/// Lightweight glob/path matcher for `--exclude <PATTERN>`.
pub fn should_exclude_path(rel_path: &str, patterns: &[String]) -> bool {
    let clean = rel_path.trim_start_matches("./");
    let file_name = clean.rsplit('/').next().unwrap_or(clean);
    patterns.iter().any(|pat| {
        let p = pat.trim().trim_matches('/');
        if p.is_empty() {
            return false;
        }
        if clean == p || file_name == p || clean.starts_with(&format!("{p}/")) {
            return true;
        }
        wildcard_match(p, clean) || (!p.contains('/') && wildcard_match(p, file_name))
    })
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_pi, mut star_ti) = (None::<usize>, 0usize);

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rsync_and_tar_builders_produce_safe_commands_and_exclude_matches() {
        let ep = SshEndpoint::parse("ssh -p 2201 cnb-1qa@cnb.space").unwrap();
        let kh = Path::new("/tmp/cnb/known_hosts");
        let opts = SyncOptions {
            src_dir: PathBuf::from("/Users/dev/project"),
            dest_dir: "/workspace".into(),
            dry_run: true,
            delete: true,
            exclude: vec!["target".into(), "*.log".into()],
        };

        let rsync_args = build_rsync_args(&ep, kh, &opts);
        assert!(rsync_args.iter().any(|a| a == "-az"));
        assert!(rsync_args.iter().any(|a| a == "--dry-run"));
        assert!(rsync_args.iter().any(|a| a == "--delete"));
        assert!(rsync_args.iter().any(|a| a == "--filter=:- .gitignore"));
        assert!(rsync_args.iter().any(|a| a == "--exclude=.git"));
        assert!(rsync_args.iter().any(|a| a == "--exclude=target"));
        assert!(rsync_args.iter().any(|a| a == "--exclude=*.log"));
        assert_eq!(
            rsync_args[rsync_args.len() - 2],
            "/Users/dev/project/".to_string()
        );
        assert_eq!(
            rsync_args[rsync_args.len() - 1],
            "cnb-1qa@cnb.space:/workspace/".to_string()
        );

        assert_eq!(
            build_git_ls_files_args(Path::new("/repo")),
            vec!["-C", "/repo", "ls-files", "-co", "--exclude-standard", "-z"]
        );
        assert_eq!(
            build_local_tar_create_args(Path::new("/repo")),
            vec!["-C", "/repo", "--null", "-T", "-", "-czf", "-"]
        );
        assert_eq!(
            build_remote_tar_extract_cmd("/workspace"),
            "mkdir -p '/workspace' && tar -xzf - -C '/workspace'"
        );

        let patterns = vec![
            "target".to_string(),
            "*.log".to_string(),
            "dist/bundle".to_string(),
        ];
        assert!(should_exclude_path("target/debug/cnb", &patterns));
        assert!(should_exclude_path("logs/server.log", &patterns));
        assert!(should_exclude_path("dist/bundle/app.js", &patterns));
        assert!(!should_exclude_path("src/main.rs", &patterns));
    }
}
