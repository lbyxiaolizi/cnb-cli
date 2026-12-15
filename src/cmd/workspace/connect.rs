//! Remote workspace connectivity: SSH, remote command execution, file transfer,
//! incremental working-tree sync, 15+ IDE launchers, and port forwarding/preview.
//!
//! Security invariants:
//! * `WorkspaceDetailResult.ssh` / `remoteSsh` strings returned by the API are
//!   never passed to a local shell. [`SshEndpoint`] tokenizes and validates
//!   `user`, `host`, `port`, and an explicit allowlist of benign OpenSSH options,
//!   rejecting shell metacharacters, leading-dash host/user names, and unsafe
//!   directives (`ProxyCommand`, `LocalCommand`, `Include`, `-F`, …).
//! * Host keys for CNB cloud-native workspaces live in a dedicated managed
//!   `~/.cnb/known_hosts` (`CNB_CONFIG_DIR/known_hosts`) with
//!   `StrictHostKeyChecking=accept-new` and optional `ssh-keygen -lf`
//!   verification against [`CNB_SSH_FINGERPRINT`], preventing container
//!   rebuilds on dynamic gateway ports from breaking due to stale entries in
//!   `~/.ssh/known_hosts`.

use std::collections::BTreeMap;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};

use clap::{Args, Subcommand};
use serde::Serialize;
use tokio::io::AsyncWriteExt;
use tokio::process::Command as AsyncCommand;

use super::model::WorkspaceDetailResult;
use crate::cmd::util;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::repo::RepoRef;

/// Official CNB cloud-native workspace SSH server key fingerprint
/// (`/zh/workspaces/fingerprint.md`).
pub const CNB_SSH_FINGERPRINT: &str = "SHA256:fnWZvpqd+VAIRJxaZdV1KVMFfDgcCjYrP2VSWQ68T/E";

/// Default working directory inside CNB cloud-native dev containers.
pub const DEFAULT_REMOTE_WORKDIR: &str = "/workspace";

/// Shell metacharacters forbidden anywhere inside an API-supplied SSH endpoint string.
const FORBIDDEN_ENDPOINT_CHARS: &[char] = &[
    ';', '|', '&', '$', '`', '(', ')', '<', '>', '\n', '\r', '\0', '\'', '"', '\\', '*', '?', '!',
];

/// Benign OpenSSH `-o KEY=VALUE` options permitted in an API-supplied `ssh` string.
const ALLOWED_SSH_OPTIONS: &[&str] = &[
    "Compression",
    "ConnectTimeout",
    "IdentitiesOnly",
    "PasswordAuthentication",
    "PreferredAuthentications",
    "PubkeyAuthentication",
    "ServerAliveCountMax",
    "ServerAliveInterval",
    "TCPKeepAlive",
];

// ---------------------------------------------------------------------------
// Clap argument definitions
// ---------------------------------------------------------------------------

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

/// Arguments for `cnb workspace open`.
#[derive(Debug, Args, Clone, Default)]
pub struct OpenArgs {
    /// Workspace build serial number
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Workspace build serial number (flag form for scripting)
    #[arg(
        long = "sn",
        id = "open_sn_flag",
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

    /// IDE target (`web`, `vscode`, `vscode-insiders`, `cursor`, `windsurf`,
    /// `windsurf-next`, `zed`, `antigravity`, `codebuddy`, `codebuddycn`,
    /// `codebuddyweb`, `trae`, `trae-cn`, `qoder`, `jetbrains`, `jump`)
    #[arg(short = 'i', long, value_name = "IDE")]
    pub ide: Option<String>,

    /// JetBrains product key when opening via JetBrains Gateway (e.g. `goland`, `idea`, `rustrover`, `pycharm`)
    #[arg(long, value_name = "PRODUCT")]
    pub jetbrains_ide: Option<String>,

    /// Print the resolved IDE URI/URL instead of launching it
    #[arg(short = 'n', long, visible_alias = "no-browser")]
    pub print_only: bool,
}

impl OpenArgs {
    fn target_sn(&self) -> Option<&str> {
        self.sn.as_deref().or(self.sn_flag.as_deref())
    }
}

/// Arguments for `cnb workspace code`.
#[derive(Debug, Args, Clone, Default)]
pub struct CodeArgs {
    /// Workspace build serial number
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Workspace build serial number (flag form for scripting)
    #[arg(
        long = "sn",
        id = "code_sn_flag",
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

    /// Open in VS Code Insiders (`vscode-insiders://`)
    #[arg(long, conflicts_with = "web")]
    pub insiders: bool,

    /// Open in browser WebIDE instead of desktop VS Code
    #[arg(short = 'w', long)]
    pub web: bool,

    /// Print the resolved IDE URI/URL instead of launching it
    #[arg(short = 'n', long, visible_alias = "no-browser")]
    pub print_only: bool,
}

impl CodeArgs {
    fn target_sn(&self) -> Option<&str> {
        self.sn.as_deref().or(self.sn_flag.as_deref())
    }
}

/// Arguments for `cnb workspace ports`.
#[derive(Debug, Args, Clone)]
pub struct PortsArgs {
    #[command(subcommand)]
    pub command: PortsCommand,
}

#[derive(Debug, Subcommand, Clone)]
pub enum PortsCommand {
    /// Forward one or more remote workspace ports to local ports via SSH (`-L`)
    Forward(PortsForwardArgs),

    /// Print or open the public `.cnb.run` business preview URL for a port
    Preview(PortsPreviewArgs),
}

/// Arguments for `cnb workspace ports forward`.
#[derive(Debug, Args, Clone)]
pub struct PortsForwardArgs {
    /// Port mappings in `REMOTE` or `REMOTE:LOCAL` form (repeatable)
    #[arg(required = true, num_args = 1.., value_name = "REMOTE[:LOCAL]")]
    pub ports: Vec<String>,

    /// Bind forwarded ports on `0.0.0.0` instead of `127.0.0.1`
    #[arg(long)]
    pub all_interfaces: bool,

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
}

/// Arguments for `cnb workspace ports preview`.
#[derive(Debug, Args, Clone)]
pub struct PortsPreviewArgs {
    /// Remote application port listening on `0.0.0.0` inside the workspace (`1..=65535`)
    #[arg(value_name = "PORT", value_parser = clap::value_parser!(u16).range(1..=65535))]
    pub port: u16,

    /// Open the `.cnb.run` preview URL in a browser
    #[arg(short = 'o', long)]
    pub open: bool,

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
}

// ---------------------------------------------------------------------------
// Safe SshEndpoint parser & OpenSSH config / arg builders
// ---------------------------------------------------------------------------

/// Validated SSH connection endpoint extracted from [`WorkspaceDetailResult`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshEndpoint {
    pub user: String,
    pub host: String,
    pub port: u16,
    pub identity_file: Option<String>,
    pub options: Vec<(String, String)>,
}

fn missing_ssh_error() -> Error {
    Error::Usage {
        message: "workspace does not expose an SSH endpoint: custom `.ide/Dockerfile` images must \
                  install `openssh-server` to use SSH/exec/cp/sync or desktop Remote-SSH IDEs \
                  (try `cnb ws open --ide web` or `cnb ws code --web` to open WebIDE instead)"
            .into(),
    }
}

impl SshEndpoint {
    /// Extract and validate an [`SshEndpoint`] from `WorkspaceDetailResult.ssh`
    /// and `WorkspaceDetailResult.remote_ssh`.
    pub fn from_detail(detail: &WorkspaceDetailResult) -> Result<Self> {
        let ssh_raw = detail.ssh.as_deref().map(str::trim).unwrap_or("");
        let remote_raw = detail.remote_ssh.as_deref().map(str::trim).unwrap_or("");

        if ssh_raw.is_empty() && remote_raw.is_empty() {
            return Err(missing_ssh_error());
        }

        if !ssh_raw.is_empty() {
            let mut ep = Self::parse_with_port_flag(ssh_raw)?;
            // If `ssh` omitted `-p` while `remoteSsh` carries an explicit port, adopt it.
            if !ep.explicit_port && !remote_raw.is_empty() {
                if let Ok(rem) = Self::parse_with_port_flag(remote_raw) {
                    if rem.explicit_port
                        && rem.endpoint.host.eq_ignore_ascii_case(&ep.endpoint.host)
                    {
                        ep.endpoint.port = rem.endpoint.port;
                    }
                }
            }
            return Ok(ep.endpoint);
        }

        Self::parse(remote_raw)
    }

    /// Parse an SSH command string (`ssh -p 2201 cnb-xxx@cnb.space`), an
    /// `[user@]host[:port]` address (`cnb-xxx@cnb.space:2201`), or an
    /// `ssh://[user@]host[:port]` URI.
    pub fn parse(raw: &str) -> Result<Self> {
        Ok(Self::parse_with_port_flag(raw)?.endpoint)
    }

    fn parse_with_port_flag(raw: &str) -> Result<ParsedSshEndpoint> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(missing_ssh_error());
        }

        if let Some(bad) = trimmed
            .chars()
            .find(|c| FORBIDDEN_ENDPOINT_CHARS.contains(c) || c.is_control())
        {
            return Err(Error::Usage {
                message: format!("rejected unsafe character {bad:?} in workspace SSH endpoint"),
            });
        }

        if trimmed.starts_with("ssh://") {
            return Self::parse_ssh_url(trimmed);
        }

        let tokens: Vec<&str> = trimmed.split_ascii_whitespace().collect();
        if tokens.is_empty() {
            return Err(missing_ssh_error());
        }

        let mut idx = 0usize;
        if tokens[0] == "ssh" {
            idx = 1;
            if idx >= tokens.len() {
                return Err(Error::Usage {
                    message: "malformed SSH command: missing destination host".into(),
                });
            }
        }

        let mut user: Option<String> = None;
        let mut host: Option<String> = None;
        let mut port: Option<u16> = None;
        let mut identity_file: Option<String> = None;
        let mut options: Vec<(String, String)> = Vec::new();
        let mut saw_destination = false;

        while idx < tokens.len() {
            let tok = tokens[idx];
            if tok == "-p" {
                idx += 1;
                let val = tokens.get(idx).ok_or_else(|| Error::Usage {
                    message: "malformed SSH endpoint: `-p` requires a port number".into(),
                })?;
                set_port(&mut port, parse_port_str(val)?)?;
            } else if let Some(val) = tok.strip_prefix("-p") {
                set_port(&mut port, parse_port_str(val)?)?;
            } else if tok == "-l" {
                idx += 1;
                let val = tokens.get(idx).ok_or_else(|| Error::Usage {
                    message: "malformed SSH endpoint: `-l` requires a username".into(),
                })?;
                validate_ssh_user(val)?;
                user = Some((*val).to_string());
            } else if let Some(val) = tok.strip_prefix("-l") {
                validate_ssh_user(val)?;
                user = Some(val.to_string());
            } else if tok == "-i" {
                idx += 1;
                let val = tokens.get(idx).ok_or_else(|| Error::Usage {
                    message: "malformed SSH endpoint: `-i` requires an identity file path".into(),
                })?;
                validate_identity_path(val)?;
                identity_file = Some((*val).to_string());
            } else if let Some(val) = tok.strip_prefix("-i") {
                validate_identity_path(val)?;
                identity_file = Some(val.to_string());
            } else if tok == "-o" {
                idx += 1;
                let val = tokens.get(idx).ok_or_else(|| Error::Usage {
                    message: "malformed SSH endpoint: `-o` requires KEY=VALUE".into(),
                })?;
                apply_ssh_option(
                    val,
                    &mut user,
                    &mut host,
                    &mut port,
                    &mut identity_file,
                    &mut options,
                )?;
            } else if let Some(val) = tok.strip_prefix("-o") {
                apply_ssh_option(
                    val,
                    &mut user,
                    &mut host,
                    &mut port,
                    &mut identity_file,
                    &mut options,
                )?;
            } else if tok.starts_with('-') {
                return Err(Error::Usage {
                    message: format!("rejected unsupported or unsafe SSH flag `{tok}` in endpoint"),
                });
            } else {
                if saw_destination {
                    return Err(Error::Usage {
                        message: format!(
                            "rejected unexpected trailing argument `{tok}` in SSH endpoint"
                        ),
                    });
                }
                saw_destination = true;
                let (dest_user, dest_host, dest_port) = parse_destination_token(tok)?;
                if let Some(du) = dest_user {
                    user = Some(du);
                }
                host = Some(dest_host);
                if let Some(dp) = dest_port {
                    set_port(&mut port, dp)?;
                }
            }
            idx += 1;
        }

        let host = host.ok_or_else(|| Error::Usage {
            message: "malformed SSH endpoint: missing destination host".into(),
        })?;
        let user = user.unwrap_or_else(|| "root".to_string());
        validate_ssh_user(&user)?;
        validate_ssh_host(&host)?;

        let explicit_port = port.is_some();
        Ok(ParsedSshEndpoint {
            endpoint: SshEndpoint {
                user,
                host,
                port: port.unwrap_or(22),
                identity_file,
                options,
            },
            explicit_port,
        })
    }

    fn parse_ssh_url(raw: &str) -> Result<ParsedSshEndpoint> {
        let parsed = url::Url::parse(raw).map_err(|e| Error::Usage {
            message: format!("invalid SSH URL `{raw}`: {e}"),
        })?;
        if parsed.scheme() != "ssh" {
            return Err(Error::Usage {
                message: format!("unsupported SSH URL scheme `{}`", parsed.scheme()),
            });
        }
        if parsed.password().is_some() || parsed.query().is_some() || parsed.fragment().is_some() {
            return Err(Error::Usage {
                message: "rejected credentials, query, or fragment in SSH URL".into(),
            });
        }
        let raw_host = parsed.host_str().ok_or_else(|| Error::Usage {
            message: "invalid SSH URL: missing host".into(),
        })?;
        let clean_host = raw_host
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(raw_host);
        validate_ssh_host(clean_host)?;

        let user = if parsed.username().is_empty() {
            "root".to_string()
        } else {
            validate_ssh_user(parsed.username())?;
            parsed.username().to_string()
        };
        let explicit_port = parsed.port().is_some();
        let port = parsed.port().unwrap_or(22);
        if port == 0 {
            return Err(Error::Usage {
                message: "invalid SSH port 0".into(),
            });
        }
        Ok(ParsedSshEndpoint {
            endpoint: SshEndpoint {
                user,
                host: clean_host.to_string(),
                port,
                identity_file: None,
                options: Vec::new(),
            },
            explicit_port,
        })
    }

    /// `user@host` target passed to `ssh` (brackets IPv6 literals automatically).
    pub fn ssh_destination(&self) -> String {
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("{}@[{}]", self.user, self.host)
        } else {
            format!("{}@{}", self.user, self.host)
        }
    }

    /// Host token formatted for `scp` (`[ipv6]` when IPv6, bare hostname otherwise).
    pub fn scp_host(&self) -> String {
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        }
    }

    /// Key recorded by OpenSSH in `known_hosts`: `host` for port 22, `[host]:port` otherwise.
    pub fn known_hosts_host_key(&self) -> String {
        if self.port == 22 && !self.host.contains(':') {
            self.host.clone()
        } else {
            format!("[{}]:{}", self.host, self.port)
        }
    }

    /// Common OpenSSH `ssh` client options pointing at the managed `known_hosts`.
    pub fn base_ssh_args(&self, known_hosts: &Path) -> Vec<String> {
        let mut args = vec![
            "-p".to_string(),
            self.port.to_string(),
            "-o".to_string(),
            format!("UserKnownHostsFile={}", known_hosts.display()),
            "-o".to_string(),
            "StrictHostKeyChecking=accept-new".to_string(),
            "-o".to_string(),
            "ServerAliveInterval=30".to_string(),
            "-o".to_string(),
            "ServerAliveCountMax=3".to_string(),
        ];
        if let Some(id) = &self.identity_file {
            args.push("-i".to_string());
            args.push(id.clone());
        }
        for (k, v) in &self.options {
            args.push("-o".to_string());
            args.push(format!("{k}={v}"));
        }
        args
    }

    /// Common OpenSSH `scp` client options (`-P <port>` uppercase).
    pub fn base_scp_args(&self, known_hosts: &Path) -> Vec<String> {
        let mut args = vec![
            "-P".to_string(),
            self.port.to_string(),
            "-o".to_string(),
            format!("UserKnownHostsFile={}", known_hosts.display()),
            "-o".to_string(),
            "StrictHostKeyChecking=accept-new".to_string(),
        ];
        if let Some(id) = &self.identity_file {
            args.push("-i".to_string());
            args.push(id.clone());
        }
        for (k, v) in &self.options {
            args.push("-o".to_string());
            args.push(format!("{k}={v}"));
        }
        args
    }

    /// Shell-safe `ssh ...` transport command string passed to `rsync -e`.
    pub fn rsync_rsh_command(&self, known_hosts: &Path) -> String {
        let mut parts = vec!["ssh".to_string()];
        for arg in self.base_ssh_args(known_hosts) {
            if arg.chars().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '=' | ':')
            }) {
                parts.push(arg);
            } else {
                parts.push(util::shell_quote(&arg));
            }
        }
        parts.join(" ")
    }

    /// Render a clean OpenSSH `Host` stanza suitable for `~/.ssh/config`.
    pub fn to_ssh_config(&self, sn: &str, repo_slug: Option<&str>, known_hosts: &Path) -> String {
        let alias = ssh_host_alias(sn);
        let kh_str = format_ssh_config_value(&known_hosts.display().to_string());
        let mut lines = Vec::new();
        match repo_slug.filter(|s| !s.trim().is_empty()) {
            Some(repo) => lines.push(format!(
                "# CNB workspace {sn} ({repo}) — official fingerprint: {CNB_SSH_FINGERPRINT}"
            )),
            None => lines.push(format!(
                "# CNB workspace {sn} — official fingerprint: {CNB_SSH_FINGERPRINT}"
            )),
        }
        lines.push(format!("Host {alias}"));
        lines.push(format!("  HostName {}", self.host));
        lines.push(format!("  Port {}", self.port));
        lines.push(format!("  User {}", self.user));
        lines.push(format!("  UserKnownHostsFile {kh_str}"));
        lines.push("  StrictHostKeyChecking accept-new".to_string());
        lines.push("  ServerAliveInterval 30".to_string());
        lines.push("  ServerAliveCountMax 3".to_string());
        if let Some(id) = &self.identity_file {
            lines.push(format!("  IdentityFile {}", format_ssh_config_value(id)));
        }
        for (k, v) in &self.options {
            lines.push(format!("  {k} {}", format_ssh_config_value(v)));
        }
        lines.join("\n")
    }
}

struct ParsedSshEndpoint {
    endpoint: SshEndpoint,
    explicit_port: bool,
}

fn set_port(slot: &mut Option<u16>, next: u16) -> Result<()> {
    if let Some(prev) = *slot {
        if prev != next {
            return Err(Error::Usage {
                message: format!(
                    "conflicting SSH ports ({prev} vs {next}) in workspace SSH endpoint"
                ),
            });
        }
    }
    *slot = Some(next);
    Ok(())
}

fn parse_port_str(raw: &str) -> Result<u16> {
    let port: u16 = raw.trim().parse().map_err(|_| Error::Usage {
        message: format!("invalid SSH port `{raw}`: expected integer in 1..=65535"),
    })?;
    if port == 0 {
        return Err(Error::Usage {
            message: "invalid SSH port 0: expected integer in 1..=65535".into(),
        });
    }
    Ok(port)
}

fn validate_ssh_user(user: &str) -> Result<()> {
    if user.is_empty() || user.len() > 128 {
        return Err(Error::Usage {
            message: "invalid SSH username in workspace endpoint".into(),
        });
    }
    if user.starts_with('-') {
        return Err(Error::Usage {
            message: format!("rejected unsafe SSH username `{user}` starting with `-`"),
        });
    }
    if !user
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(Error::Usage {
            message: format!("rejected unsafe characters in SSH username `{user}`"),
        });
    }
    Ok(())
}

fn validate_ssh_host(host: &str) -> Result<()> {
    if host.is_empty() || host.len() > 253 {
        return Err(Error::Usage {
            message: "invalid SSH hostname in workspace endpoint".into(),
        });
    }
    if host.starts_with('-') || host.starts_with('.') || host.contains("..") {
        return Err(Error::Usage {
            message: format!("rejected unsafe SSH hostname `{host}`"),
        });
    }
    // IPv6 literal (unbracketed once extracted, e.g. `::1` or `2001:db8::1`).
    if host.contains(':') {
        if !host
            .chars()
            .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.')
        {
            return Err(Error::Usage {
                message: format!("rejected invalid IPv6 SSH host `{host}`"),
            });
        }
        return Ok(());
    }
    if !host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
    {
        return Err(Error::Usage {
            message: format!("rejected unsafe characters in SSH hostname `{host}`"),
        });
    }
    Ok(())
}

fn validate_identity_path(path: &str) -> Result<()> {
    if path.is_empty() || path.starts_with('-') || path.contains("..") {
        return Err(Error::Usage {
            message: format!("rejected unsafe SSH identity path `{path}`"),
        });
    }
    if !path
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | '~'))
    {
        return Err(Error::Usage {
            message: format!("rejected unsafe characters in SSH identity path `{path}`"),
        });
    }
    Ok(())
}

fn apply_ssh_option(
    raw: &str,
    user: &mut Option<String>,
    host: &mut Option<String>,
    port: &mut Option<u16>,
    identity_file: &mut Option<String>,
    options: &mut Vec<(String, String)>,
) -> Result<()> {
    let (key_raw, val_raw) = raw.split_once('=').ok_or_else(|| Error::Usage {
        message: format!("malformed SSH `-o` option `{raw}`: expected KEY=VALUE"),
    })?;
    let key = key_raw.trim();
    let val = val_raw.trim();
    if key.is_empty() || val.is_empty() || val.starts_with('-') {
        return Err(Error::Usage {
            message: format!("rejected invalid SSH `-o` option `{raw}`"),
        });
    }

    if key.eq_ignore_ascii_case("Port") {
        set_port(port, parse_port_str(val)?)?;
        return Ok(());
    }
    if key.eq_ignore_ascii_case("User") {
        validate_ssh_user(val)?;
        *user = Some(val.to_string());
        return Ok(());
    }
    if key.eq_ignore_ascii_case("HostName") {
        validate_ssh_host(val)?;
        *host = Some(val.to_string());
        return Ok(());
    }
    if key.eq_ignore_ascii_case("IdentityFile") {
        validate_identity_path(val)?;
        *identity_file = Some(val.to_string());
        return Ok(());
    }

    let Some(&canonical) = ALLOWED_SSH_OPTIONS
        .iter()
        .find(|allowed| allowed.eq_ignore_ascii_case(key))
    else {
        return Err(Error::Usage {
            message: format!("rejected unsafe or unsupported SSH option `{key}` in endpoint"),
        });
    };

    if !val
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ','))
    {
        return Err(Error::Usage {
            message: format!("rejected unsafe value `{val}` for SSH option `{canonical}`"),
        });
    }
    options.push((canonical.to_string(), val.to_string()));
    Ok(())
}

/// Parse `[user@]host[:port]` or `[user@][ipv6][:port]`.
fn parse_destination_token(tok: &str) -> Result<(Option<String>, String, Option<u16>)> {
    let (user_opt, host_port) = match tok.split_once('@') {
        Some((u, rest)) => {
            if u.is_empty() || rest.contains('@') {
                return Err(Error::Usage {
                    message: format!("malformed SSH destination `{tok}`"),
                });
            }
            validate_ssh_user(u)?;
            (Some(u.to_string()), rest)
        }
        None => (None, tok),
    };

    if let Some(after_bracket) = host_port.strip_prefix('[') {
        let (ipv6, tail) = after_bracket.split_once(']').ok_or_else(|| Error::Usage {
            message: format!("unterminated IPv6 bracket in SSH destination `{tok}`"),
        })?;
        validate_ssh_host(ipv6)?;
        let port = if tail.is_empty() {
            None
        } else if let Some(port_str) = tail.strip_prefix(':') {
            Some(parse_port_str(port_str)?)
        } else {
            return Err(Error::Usage {
                message: format!("malformed suffix `{tail}` after IPv6 address in `{tok}`"),
            });
        };
        return Ok((user_opt, ipv6.to_string(), port));
    }

    if let Some((h, p)) = host_port.split_once(':') {
        if p.contains(':') {
            return Err(Error::Usage {
                message: format!(
                    "ambiguous colons in SSH destination `{tok}` (wrap IPv6 addresses in `[...]`)"
                ),
            });
        }
        validate_ssh_host(h)?;
        let port = parse_port_str(p)?;
        return Ok((user_opt, h.to_string(), Some(port)));
    }

    validate_ssh_host(host_port)?;
    Ok((user_opt, host_port.to_string(), None))
}

/// Normalize a workspace SN into a clean OpenSSH `Host` alias (`cnb-...`).
pub fn ssh_host_alias(sn: &str) -> String {
    let sanitized: String = sn
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let base = sanitized.trim_matches('-');
    if base.is_empty() {
        "cnb-workspace".to_string()
    } else if base.starts_with("cnb-") {
        base.to_string()
    } else {
        format!("cnb-{base}")
    }
}

fn format_ssh_config_value(val: &str) -> String {
    if val.chars().any(char::is_whitespace) {
        format!("\"{}\"", val.replace('"', "\\\""))
    } else {
        val.to_string()
    }
}

// ---------------------------------------------------------------------------
// Managed `~/.cnb/known_hosts` & CNB official SSH fingerprint verification
// ---------------------------------------------------------------------------

/// Path to the CLI-managed `known_hosts` file (`~/.cnb/known_hosts` or `$CNB_CONFIG_DIR/known_hosts`).
pub fn managed_known_hosts_path() -> Result<PathBuf> {
    Ok(crate::config::config_dir()?.join("known_hosts"))
}

/// True when both the configured CNB platform and target SSH gateway belong to
/// official public CNB infrastructure (`cnb.cool` / `cnb.space`), where the
/// gateway host key must match [`CNB_SSH_FINGERPRINT`].
pub fn is_official_cnb_ssh_host(ssh_host: &str, cnb_host: &str) -> bool {
    let ch = cnb_host.trim().to_ascii_lowercase();
    let sh = ssh_host.trim().to_ascii_lowercase();
    let official_platform = ch == "cnb.cool" || ch.ends_with(".cnb.cool");
    let official_gateway = sh == "cnb.cool"
        || sh.ends_with(".cnb.cool")
        || sh == "cnb.space"
        || sh.ends_with(".cnb.space");
    official_platform && official_gateway
}

/// Parse `SHA256:...` fingerprints from `ssh-keygen -lf` stdout lines.
///
/// Example line:
/// `256 SHA256:fnWZvpqd+VAIRJxaZdV1KVMFfDgcCjYrP2VSWQ68T/E [cnb.space]:2201 (ED25519)`
pub fn extract_sha256_fingerprints(keygen_output: &str) -> Vec<String> {
    keygen_output
        .lines()
        .filter_map(|line| {
            line.split_ascii_whitespace()
                .find(|tok| tok.starts_with("SHA256:"))
                .map(str::to_string)
        })
        .collect()
}

/// True when `ssh-keygen -lf` output contains at least one key and every key
/// matches [`CNB_SSH_FINGERPRINT`].
pub fn matches_cnb_fingerprint(keygen_output: &str) -> bool {
    let fps = extract_sha256_fingerprints(keygen_output);
    !fps.is_empty() && fps.iter().all(|fp| fp == CNB_SSH_FINGERPRINT)
}

/// Ensure `~/.cnb/known_hosts` exists (`0o600`), pruning any stale entry for
/// `endpoint` whose fingerprint no longer matches [`CNB_SSH_FINGERPRINT`] on
/// official CNB gateways.
pub fn prepare_managed_known_hosts(endpoint: &SshEndpoint, cnb_host: &str) -> Result<PathBuf> {
    let path = managed_known_hosts_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if !path.exists() {
        std::fs::write(&path, "")?;
        set_private_permissions(&path);
        return Ok(path);
    }
    set_private_permissions(&path);

    if is_official_cnb_ssh_host(&endpoint.host, cnb_host) {
        let host_key = endpoint.known_hosts_host_key();
        if let Some(output) = query_known_host_fingerprints(&path, &host_key) {
            if !extract_sha256_fingerprints(&output).is_empty() && !matches_cnb_fingerprint(&output)
            {
                remove_known_host_entry(&path, &host_key);
            }
        }
    }
    Ok(path)
}

/// Verify the recorded host key in `~/.cnb/known_hosts` after connecting to an
/// official CNB SSH gateway; evicts and rejects unexpected host fingerprints.
fn verify_known_hosts_after_connect(
    known_hosts: &Path,
    endpoint: &SshEndpoint,
    cnb_host: &str,
) -> Result<()> {
    if !is_official_cnb_ssh_host(&endpoint.host, cnb_host) {
        return Ok(());
    }
    let host_key = endpoint.known_hosts_host_key();
    let Some(output) = query_known_host_fingerprints(known_hosts, &host_key) else {
        return Ok(());
    };
    let fps = extract_sha256_fingerprints(&output);
    if !fps.is_empty() && !matches_cnb_fingerprint(&output) {
        remove_known_host_entry(known_hosts, &host_key);
        return Err(Error::Auth {
            message: format!(
                "SSH host key fingerprint mismatch for {host_key}: expected CNB official \
                 fingerprint {CNB_SSH_FINGERPRINT}, got {}",
                fps.join(", ")
            ),
        });
    }
    Ok(())
}

fn query_known_host_fingerprints(known_hosts: &Path, host_key: &str) -> Option<String> {
    let out = std::process::Command::new("ssh-keygen")
        .arg("-F")
        .arg(host_key)
        .arg("-l")
        .arg("-f")
        .arg(known_hosts)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

fn remove_known_host_entry(known_hosts: &Path, host_key: &str) {
    let _ = std::process::Command::new("ssh-keygen")
        .arg("-R")
        .arg(host_key)
        .arg("-f")
        .arg(known_hosts)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(unix)]
fn set_private_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn set_private_permissions(_path: &Path) {}

// ---------------------------------------------------------------------------
// Exit code helpers
// ---------------------------------------------------------------------------

fn exit_code_from_status(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return 128 + sig;
        }
    }
    1
}

fn propagate_exit_status(status: ExitStatus) -> Result<()> {
    if status.success() {
        return Ok(());
    }
    std::process::exit(exit_code_from_status(status));
}

// ---------------------------------------------------------------------------
// 1. `cnb ws ssh`
// ---------------------------------------------------------------------------

/// Entrypoint for `cnb workspace ssh`.
pub async fn run_ssh(args: &SshArgs, ctx: &Context) -> Result<()> {
    let auto_start = args.auto_start || args.profile.is_some();
    let (repo, sn, detail) = super::lifecycle::resolve_workspace_target(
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
        let known_hosts = prepare_managed_known_hosts(&endpoint, ctx.host())?;
        let stanza = endpoint.to_ssh_config(&sn, Some(&repo.full_name()), &known_hosts);
        println!("{stanza}");
        return Ok(());
    }

    ssh_into_detail_with_workdir(
        ctx,
        &repo,
        &sn,
        &detail,
        args.workdir.as_deref(),
        &args.ssh_args,
    )
    .await
}

/// Launch an SSH session (or run trailing `remote_args`) against an already-resolved
/// [`WorkspaceDetailResult`]. Shared with `cnb ws create --ssh`.
pub async fn ssh_into_detail(
    ctx: &Context,
    repo: &RepoRef,
    sn: &str,
    detail: &WorkspaceDetailResult,
    remote_args: &[String],
) -> Result<()> {
    ssh_into_detail_with_workdir(ctx, repo, sn, detail, None, remote_args).await
}

async fn ssh_into_detail_with_workdir(
    ctx: &Context,
    _repo: &RepoRef,
    _sn: &str,
    detail: &WorkspaceDetailResult,
    workdir: Option<&str>,
    remote_args: &[String],
) -> Result<()> {
    let endpoint = SshEndpoint::from_detail(detail)?;
    let known_hosts = prepare_managed_known_hosts(&endpoint, ctx.host())?;
    let interactive_tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();

    let cmd_args = build_ssh_invocation_args(
        &endpoint,
        &known_hosts,
        workdir,
        remote_args,
        interactive_tty,
    );

    if ctx.debug {
        eprintln!("[debug] exec: ssh {}", cmd_args.join(" "));
    }

    let status = AsyncCommand::new("ssh")
        .args(&cmd_args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .await
        .map_err(|e| Error::Io {
            message: "could not launch `ssh` client".into(),
            source: e,
        })?;

    verify_known_hosts_after_connect(&known_hosts, &endpoint, ctx.host())?;
    propagate_exit_status(status)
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

    // If the user passed raw OpenSSH client flags after `--` (e.g. `-- -v` or `-- -D 1080`),
    // place them before destination when they start with `-`; otherwise run them as a remote
    // command inside `workdir` (default `/workspace`).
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

// ---------------------------------------------------------------------------
// 2. `cnb ws exec` (alias `run`)
// ---------------------------------------------------------------------------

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

/// Entrypoint for `cnb workspace exec`.
pub async fn run_exec(args: &ExecArgs, ctx: &Context) -> Result<()> {
    if args.command.is_empty() || (args.command.len() == 1 && args.command[0].trim().is_empty()) {
        return Err(Error::Usage {
            message: "command cannot be empty".into(),
        });
    }
    let env_pairs = parse_env_assignments(&args.env)?;

    let auto_start = args.auto_start || args.profile.is_some();
    let (_repo, sn, detail) = super::lifecycle::resolve_workspace_target(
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
        if let Err(stop_err) = super::lifecycle::stop_workspace_by_sn(ctx, &sn).await {
            ctx.out.note(format!(
                "warning: failed to stop workspace {sn}: {stop_err}"
            ));
        }
    }

    let status = outcome?;
    propagate_exit_status(status)
}

async fn exec_on_resolved_workspace(
    ctx: &Context,
    sn: &str,
    detail: &WorkspaceDetailResult,
    args: &ExecArgs,
    env_pairs: &[(String, String)],
) -> Result<ExitStatus> {
    let endpoint = SshEndpoint::from_detail(detail)?;
    let known_hosts = prepare_managed_known_hosts(&endpoint, ctx.host())?;

    if args.sync {
        let src_dir = resolve_sync_source_dir(&ctx.cwd, None)?;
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
        sync_directory_to_endpoint(ctx, &endpoint, &known_hosts, &opts).await?;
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

    if ctx.debug {
        eprintln!("[debug] exec: ssh {}", ssh_args.join(" "));
    }

    let status = AsyncCommand::new("ssh")
        .args(&ssh_args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .await
        .map_err(|e| Error::Io {
            message: "could not launch `ssh` client".into(),
            source: e,
        })?;

    verify_known_hosts_after_connect(&known_hosts, &endpoint, ctx.host())?;
    Ok(status)
}

// ---------------------------------------------------------------------------
// 3. `cnb ws cp` (`scp` bidirectional transfer)
// ---------------------------------------------------------------------------

/// Parsed `cp` path operand (`local` vs `remote:<path>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CpOperand {
    Local(String),
    Remote(String),
}

/// Parse a `cp` path argument, translating relative `remote:` paths under `/workspace`.
///
/// * `remote:` or `remote:.` -> `Remote("/workspace")`
/// * `remote:src/lib.rs` or `remote:./src/lib.rs` -> `Remote("/workspace/src/lib.rs")`
/// * `remote:/etc/hosts` -> `Remote("/etc/hosts")`
/// * `remote:~/.bashrc` -> `Remote("~/.bashrc")`
/// * anything else -> `Local(...)`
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
        return Ok(CpOperand::Local(raw.to_string()));
    };
    let normalized = normalize_remote_workspace_path(remote_tail);
    Ok(CpOperand::Remote(normalized))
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

/// Build the full `scp` argument vector for `cnb ws cp`, validating that
/// transfer direction is unambiguous (local -> remote OR remote -> local).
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
    for src in &parsed_sources {
        match src {
            CpOperand::Local(p) => args.push(p.clone()),
            CpOperand::Remote(p) => args.push(format!("{}@{host}:{p}", endpoint.user)),
        }
    }
    match &parsed_dest {
        CpOperand::Local(p) => args.push(p.clone()),
        CpOperand::Remote(p) => args.push(format!("{}@{host}:{p}", endpoint.user)),
    }
    Ok(args)
}

/// Entrypoint for `cnb workspace cp`.
pub async fn run_cp(args: &CpArgs, ctx: &Context) -> Result<()> {
    let auto_start = args.auto_start || args.profile.is_some();
    let (_repo, _sn, detail) = super::lifecycle::resolve_workspace_target(
        ctx,
        ctx.repo_override.as_deref(),
        args.branch.as_deref(),
        args.sn.as_deref(),
        auto_start,
        args.profile.as_deref(),
    )
    .await?;

    let endpoint = SshEndpoint::from_detail(&detail)?;
    let known_hosts = prepare_managed_known_hosts(&endpoint, ctx.host())?;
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
        .map_err(|e| Error::Io {
            message: "could not launch `scp` client".into(),
            source: e,
        })?;

    verify_known_hosts_after_connect(&known_hosts, &endpoint, ctx.host())?;
    if !status.success() {
        return Err(Error::Usage {
            message: format!("`scp` exited with code {}", exit_code_from_status(status)),
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 4. `cnb ws sync` (`rsync` primary + `git ls-files | tar | ssh tar` fallback)
// ---------------------------------------------------------------------------

/// Options controlling a working-tree sync operation.
#[derive(Debug, Clone)]
pub struct SyncOptions {
    pub src_dir: PathBuf,
    pub dest_dir: String,
    pub dry_run: bool,
    pub delete: bool,
    pub exclude: Vec<String>,
}

fn resolve_sync_source_dir(cwd: &Path, explicit: Option<&Path>) -> Result<PathBuf> {
    let dir = match explicit {
        Some(p) => p.to_path_buf(),
        None => crate::repo::find_repo_root(cwd).unwrap_or_else(|| cwd.to_path_buf()),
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

/// Build arguments for `git` to enumerate tracked + untracked non-ignored files (`-z`).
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
    let (_repo, sn, detail) = super::lifecycle::resolve_workspace_target(
        ctx,
        ctx.repo_override.as_deref(),
        args.branch.as_deref(),
        args.target_sn(),
        auto_start,
        args.profile.as_deref(),
    )
    .await?;

    let endpoint = SshEndpoint::from_detail(&detail)?;
    let known_hosts = prepare_managed_known_hosts(&endpoint, ctx.host())?;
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

async fn sync_directory_to_endpoint(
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
                verify_known_hosts_after_connect(known_hosts, endpoint, ctx.host())?;
                return Ok(());
            }
            // Exit code 12 or 127 from rsync typically indicates `rsync` is missing inside a
            // minimal remote container image — fall back automatically to `tar` over SSH!
            Ok(s) if matches!(s.code(), Some(12 | 127)) && !opts.delete => {
                ctx.out.note(
                    "Remote `rsync` unavailable; falling back to `git ls-files + tar` over SSH...",
                );
            }
            Ok(s) => {
                return Err(Error::Usage {
                    message: format!("`rsync` failed with exit code {}", exit_code_from_status(s)),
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
        // Suppress macOS AppleDouble `._*` extended-attribute entries on Linux targets.
        .env("COPYFILE_DISABLE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| Error::Io {
            message: "could not spawn local `tar` for workspace sync".into(),
            source: e,
        })?;

    let tar_stdout: Stdio = tar_child
        .stdout
        .take()
        .ok_or_else(|| Error::Io {
            message: "could not capture `tar` stdout pipe".into(),
            source: std::io::Error::other("missing stdout pipe"),
        })?
        .try_into()
        .map_err(|e| Error::Io {
            message: "could not convert `tar` stdout into `ssh` stdin".into(),
            source: e,
        })?;

    let mut ssh_child = AsyncCommand::new("ssh")
        .args(&ssh_args)
        .stdin(tar_stdout)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| Error::Io {
            message: "could not spawn `ssh` for workspace sync".into(),
            source: e,
        })?;

    if let Some(mut tar_stdin) = tar_child.stdin.take() {
        tar_stdin
            .write_all(&nul_payload)
            .await
            .map_err(|e| Error::Io {
                message: "failed writing file list to local `tar`".into(),
                source: e,
            })?;
        let _ = tar_stdin.shutdown().await;
    }

    let (tar_status, ssh_status) = tokio::try_join!(tar_child.wait(), ssh_child.wait())?;
    verify_known_hosts_after_connect(known_hosts, endpoint, ctx.host())?;

    if !tar_status.success() {
        return Err(Error::Usage {
            message: format!(
                "local `tar` exited with code {}",
                exit_code_from_status(tar_status)
            ),
        });
    }
    if !ssh_status.success() {
        return Err(Error::Usage {
            message: format!(
                "remote `tar` extraction over SSH exited with code {}",
                exit_code_from_status(ssh_status)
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
        {
            if out.status.success() {
                let mut results = Vec::new();
                for raw in out.stdout.split(|&b| b == 0) {
                    if raw.is_empty() {
                        continue;
                    }
                    let Ok(rel) = std::str::from_utf8(raw) else {
                        continue;
                    };
                    if rel == ".git"
                        || rel.starts_with(".git/")
                        || should_exclude_path(rel, exclude)
                    {
                        continue;
                    }
                    // Skip tracked files that were deleted locally in the working tree.
                    if src_dir.join(rel).symlink_metadata().is_ok() {
                        results.push(rel.to_string());
                    }
                }
                return Ok(results);
            }
        }
    }

    // Non-git fallback: walk `src_dir` excluding `.git` and `--exclude` patterns.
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
    for entry in std::fs::read_dir(current)? {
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
        let meta = std::fs::symlink_metadata(&path)?;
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

// ---------------------------------------------------------------------------
// 5. `cnb ws open` & `cnb ws code` (15+ IDE URL/URI resolvers)
// ---------------------------------------------------------------------------

/// Resolved IDE target ready to print or pass to the OS URI handler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedIdeTarget {
    pub ide: String,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdeKind {
    WebIde,
    JumpUrl,
    VsCode,
    VsCodeInsiders,
    Cursor,
    Windsurf,
    WindsurfNext,
    Zed,
    Antigravity,
    CodeBuddy,
    CodeBuddyCn,
    CodeBuddyWeb,
    Trae,
    TraeCn,
    Qoder,
    JetBrains,
}

impl IdeKind {
    fn canonical_name(self) -> &'static str {
        match self {
            IdeKind::WebIde => "webide",
            IdeKind::JumpUrl => "jumpUrl",
            IdeKind::VsCode => "vscode",
            IdeKind::VsCodeInsiders => "vscode-insiders",
            IdeKind::Cursor => "cursor",
            IdeKind::Windsurf => "windsurf",
            IdeKind::WindsurfNext => "windsurf-next",
            IdeKind::Zed => "zed",
            IdeKind::Antigravity => "antigravity",
            IdeKind::CodeBuddy => "codebuddy",
            IdeKind::CodeBuddyCn => "codebuddycn",
            IdeKind::CodeBuddyWeb => "codebuddyweb",
            IdeKind::Trae => "trae",
            IdeKind::TraeCn => "trae-cn",
            IdeKind::Qoder => "qoder",
            IdeKind::JetBrains => "jetbrains",
        }
    }

    fn requires_ssh(self) -> bool {
        !matches!(
            self,
            IdeKind::WebIde | IdeKind::JumpUrl | IdeKind::CodeBuddyWeb
        )
    }
}

/// Parse an `--ide <IDE>` selector, returning `(IdeKind, optional_implicit_jetbrains_product)`.
fn parse_ide_selector(raw: &str) -> Result<(IdeKind, Option<String>)> {
    let norm = raw.trim().to_ascii_lowercase();
    let kind = match norm.as_str() {
        "" | "web" | "webide" | "browser" => IdeKind::WebIde,
        "jump" | "jumpurl" | "jump-url" | "jump_url" | "portal" => IdeKind::JumpUrl,
        "vscode" | "code" | "vs-code" => IdeKind::VsCode,
        "vscode-insiders" | "vscode_insiders" | "insiders" | "code-insiders" => {
            IdeKind::VsCodeInsiders
        }
        "cursor" => IdeKind::Cursor,
        "windsurf" => IdeKind::Windsurf,
        "windsurf-next" | "windsurf_next" => IdeKind::WindsurfNext,
        "zed" => IdeKind::Zed,
        "antigravity" | "agy" => IdeKind::Antigravity,
        "codebuddy" | "codebuddy-intl" => IdeKind::CodeBuddy,
        "codebuddycn" | "codebuddy-cn" | "codebuddy_cn" => IdeKind::CodeBuddyCn,
        "codebuddyweb" | "codebuddy-web" | "codebuddy_web" => IdeKind::CodeBuddyWeb,
        "trae" => IdeKind::Trae,
        "trae-cn" | "trae_cn" | "traecn" => IdeKind::TraeCn,
        "qoder" => IdeKind::Qoder,
        "jetbrains" | "gateway" | "jetbrains-gateway" => IdeKind::JetBrains,
        product
            if matches!(
                product,
                "idea"
                    | "intellij"
                    | "ideaiu"
                    | "goland"
                    | "pycharm"
                    | "webstorm"
                    | "phpstorm"
                    | "rubymine"
                    | "clion"
                    | "rustrover"
                    | "rider"
            ) =>
        {
            return Ok((IdeKind::JetBrains, Some(product.to_string())));
        }
        _ => {
            return Err(Error::Usage {
                message: format!(
                    "unknown IDE `{raw}`: supported values are web, vscode, vscode-insiders, \
                     cursor, windsurf, windsurf-next, zed, antigravity, codebuddy, codebuddycn, \
                     codebuddyweb, trae, trae-cn, qoder, jetbrains, jump"
                ),
            });
        }
    };
    Ok((kind, None))
}

/// Resolve the target URL or desktop URI scheme from [`WorkspaceDetailResult`].
pub fn resolve_ide_url(
    detail: &WorkspaceDetailResult,
    ide: &str,
    jetbrains_product: Option<&str>,
) -> Result<ResolvedIdeTarget> {
    let effective_ide = if ide.trim().is_empty() && jetbrains_product.is_some() {
        "jetbrains"
    } else {
        ide
    };
    let (kind, implicit_jb_product) = parse_ide_selector(effective_ide)?;
    let jb_query = jetbrains_product.or(implicit_jb_product.as_deref());

    if kind == IdeKind::JetBrains {
        return resolve_jetbrains_url(detail, jb_query);
    }

    let candidate = match kind {
        IdeKind::WebIde => {
            non_empty_opt(&detail.webide).or_else(|| non_empty_opt(&detail.jump_url))
        }
        IdeKind::JumpUrl => {
            non_empty_opt(&detail.jump_url).or_else(|| non_empty_opt(&detail.webide))
        }
        IdeKind::VsCode => non_empty_opt(&detail.vscode),
        IdeKind::VsCodeInsiders => non_empty_opt(&detail.vscode_insiders),
        IdeKind::Cursor => non_empty_opt(&detail.cursor),
        IdeKind::Windsurf => non_empty_opt(&detail.windsurf),
        IdeKind::WindsurfNext => non_empty_opt(&detail.windsurf_next),
        IdeKind::Zed => non_empty_opt(&detail.zed),
        IdeKind::Antigravity => non_empty_opt(&detail.antigravity),
        IdeKind::CodeBuddy => non_empty_opt(&detail.codebuddy),
        IdeKind::CodeBuddyCn => non_empty_opt(&detail.codebuddycn),
        IdeKind::CodeBuddyWeb => non_empty_opt(&detail.codebuddyweb),
        IdeKind::Trae => non_empty_opt(&detail.trae),
        IdeKind::TraeCn => non_empty_opt(&detail.trae_cn),
        IdeKind::Qoder => non_empty_opt(&detail.qoder),
        IdeKind::JetBrains => unreachable!(),
    };

    let Some(url) = candidate else {
        if kind.requires_ssh() && !detail.has_ssh() {
            return Err(Error::Usage {
                message: format!(
                    "`{}` Remote-SSH URL is unavailable because this workspace image does not \
                     run `openssh-server` (install `openssh-server` in `.ide/Dockerfile`, or use \
                     `cnb ws open --ide web`)",
                    kind.canonical_name()
                ),
            });
        }
        return Err(Error::Usage {
            message: format!(
                "workspace does not provide a `{}` launch URL",
                kind.canonical_name()
            ),
        });
    };

    validate_ide_launch_url(url)?;
    Ok(ResolvedIdeTarget {
        ide: kind.canonical_name().to_string(),
        url: url.to_string(),
    })
}

fn resolve_jetbrains_url(
    detail: &WorkspaceDetailResult,
    product_filter: Option<&str>,
) -> Result<ResolvedIdeTarget> {
    let available: BTreeMap<&str, &str> = detail
        .jetbrains
        .iter()
        .filter_map(|(k, v)| {
            let kt = k.trim();
            let vt = v.trim();
            if kt.is_empty() || vt.is_empty() {
                None
            } else {
                Some((kt, vt))
            }
        })
        .collect();

    if available.is_empty() {
        return Err(Error::Usage {
            message: "workspace has no JetBrains Gateway endpoints: ensure `openssh-server` is \
                      installed and JetBrains IDE backends are unpacked under `/ide_cnb` in your \
                      `.ide/Dockerfile`"
                .into(),
        });
    }

    if let Some(query) = product_filter.map(str::trim).filter(|s| !s.is_empty()) {
        let q = normalize_jetbrains_product_token(query);
        // 1. Exact normalized match.
        if let Some((&k, &v)) = available
            .iter()
            .find(|(k, _)| normalize_jetbrains_product_token(k) == q)
        {
            validate_ide_launch_url(v)?;
            return Ok(ResolvedIdeTarget {
                ide: format!("jetbrains:{k}"),
                url: v.to_string(),
            });
        }
        // 2. Substring match when unambiguous.
        let sub_matches: Vec<(&str, &str)> = available
            .iter()
            .filter(|(k, _)| {
                let nk = normalize_jetbrains_product_token(k);
                nk.contains(&q) || q.contains(&nk)
            })
            .map(|(&k, &v)| (k, v))
            .collect();
        if let [(k, v)] = sub_matches.as_slice() {
            validate_ide_launch_url(v)?;
            return Ok(ResolvedIdeTarget {
                ide: format!("jetbrains:{k}"),
                url: (*v).to_string(),
            });
        }

        let keys: Vec<&str> = available.keys().copied().collect();
        return Err(Error::Usage {
            message: format!(
                "JetBrains IDE `{query}` is not installed in this workspace (available: {})",
                keys.join(", ")
            ),
        });
    }

    let entries: Vec<(&str, &str)> = available.into_iter().collect();
    if let [(k, v)] = entries.as_slice() {
        validate_ide_launch_url(v)?;
        return Ok(ResolvedIdeTarget {
            ide: format!("jetbrains:{k}"),
            url: (*v).to_string(),
        });
    }

    let labels: Vec<String> = entries.iter().map(|(k, _)| (*k).to_string()).collect();
    let idx = crate::prompt::select_one("Select JetBrains IDE", &labels)?;
    let (chosen_key, chosen_url) = entries[idx];
    validate_ide_launch_url(chosen_url)?;
    Ok(ResolvedIdeTarget {
        ide: format!("jetbrains:{chosen_key}"),
        url: chosen_url.to_string(),
    })
}

fn normalize_jetbrains_product_token(raw: &str) -> String {
    let compact: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    match compact.as_str() {
        "intellij" | "intellijidea" | "ideaiu" | "ideac" => "idea".to_string(),
        other => other.to_string(),
    }
}

fn non_empty_opt(opt: &Option<String>) -> Option<&str> {
    opt.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// Reject control characters, leading dashes, or dangerous `file:` / `javascript:` schemes
/// before handing a server-supplied URL to `open` / `xdg-open` / `cmd /C start`.
fn validate_ide_launch_url(url: &str) -> Result<()> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(Error::Usage {
            message: format!("rejected invalid IDE launch URL `{url}`"),
        });
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err(Error::Usage {
            message: format!("rejected IDE launch URL without `://` scheme: `{url}`"),
        });
    };
    if rest.is_empty() {
        return Err(Error::Usage {
            message: format!("rejected empty IDE launch target in `{url}`"),
        });
    }
    let lower = scheme.to_ascii_lowercase();
    if matches!(lower.as_str(), "file" | "javascript" | "data" | "vbscript") {
        return Err(Error::Usage {
            message: format!("rejected unsafe URI scheme `{scheme}://`"),
        });
    }
    let mut chars = lower.chars();
    let valid_scheme = chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !valid_scheme {
        return Err(Error::Usage {
            message: format!("rejected invalid URI scheme `{scheme}`"),
        });
    }
    Ok(())
}

/// Launch (or print) a resolved IDE URI/URL for an already-fetched [`WorkspaceDetailResult`].
/// Shared with `cnb ws create --ide <IDE>`.
pub fn open_ide_detail(
    ctx: &Context,
    detail: &WorkspaceDetailResult,
    ide: &str,
    jetbrains_ide: Option<&str>,
    print_only: bool,
) -> Result<()> {
    let resolved = resolve_ide_url(detail, ide, jetbrains_ide)?;
    if ctx.out.is_json() || ctx.out.jq().is_some() {
        return ctx.out.json(&resolved, &[]);
    }
    if print_only {
        println!("{}", resolved.url);
        return Ok(());
    }
    ctx.out
        .note(format!("Opening workspace in {}...", resolved.ide));
    util::open_browser(&ctx.cfg, &resolved.url)
}

/// Entrypoint for `cnb workspace open`.
pub async fn run_open(args: &OpenArgs, ctx: &Context) -> Result<()> {
    let auto_start = args.auto_start || args.profile.is_some();
    let (_repo, _sn, detail) = super::lifecycle::resolve_workspace_target(
        ctx,
        ctx.repo_override.as_deref(),
        args.branch.as_deref(),
        args.target_sn(),
        auto_start,
        args.profile.as_deref(),
    )
    .await?;

    let profile_ide = args
        .profile
        .as_deref()
        .and_then(|name| ctx.cfg.profiles.get(name))
        .and_then(|p| p.ide.as_deref());

    let chosen_ide = args
        .ide
        .as_deref()
        .or_else(|| {
            if args.jetbrains_ide.is_some() {
                Some("jetbrains")
            } else {
                profile_ide
            }
        })
        .unwrap_or("web");

    open_ide_detail(
        ctx,
        &detail,
        chosen_ide,
        args.jetbrains_ide.as_deref(),
        args.print_only,
    )
}

/// Entrypoint for `cnb workspace code`.
pub async fn run_code(args: &CodeArgs, ctx: &Context) -> Result<()> {
    let auto_start = args.auto_start || args.profile.is_some();
    let (_repo, _sn, detail) = super::lifecycle::resolve_workspace_target(
        ctx,
        ctx.repo_override.as_deref(),
        args.branch.as_deref(),
        args.target_sn(),
        auto_start,
        args.profile.as_deref(),
    )
    .await?;

    let ide = if args.web {
        "web"
    } else if args.insiders {
        "vscode-insiders"
    } else {
        "vscode"
    };
    open_ide_detail(ctx, &detail, ide, None, args.print_only)
}

// ---------------------------------------------------------------------------
// 6. `cnb ws ports forward` & `cnb ws ports preview`
// ---------------------------------------------------------------------------

/// Parsed `REMOTE[:LOCAL]` port forward specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortForwardSpec {
    pub remote: u16,
    pub local: u16,
}

impl PortForwardSpec {
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(Error::Usage {
                message:
                    "port forward specification cannot be empty (expected REMOTE or REMOTE:LOCAL)"
                        .into(),
            });
        }
        match trimmed.split_once(':') {
            Some((r, l)) => {
                if l.contains(':') {
                    return Err(Error::Usage {
                        message: format!(
                            "invalid port mapping `{raw}`: expected REMOTE or REMOTE:LOCAL"
                        ),
                    });
                }
                let remote = parse_port_str(r)?;
                let local = parse_port_str(l)?;
                Ok(Self { remote, local })
            }
            None => {
                let port = parse_port_str(trimmed)?;
                Ok(Self {
                    remote: port,
                    local: port,
                })
            }
        }
    }

    pub fn ssh_local_forward_arg(self, bind_addr: &str) -> String {
        format!("{bind_addr}:{}:127.0.0.1:{}", self.local, self.remote)
    }
}

/// Build the `ssh -N -L ...` arguments for `cnb ws ports forward`.
pub fn build_port_forward_ssh_args(
    endpoint: &SshEndpoint,
    known_hosts: &Path,
    specs: &[PortForwardSpec],
    all_interfaces: bool,
) -> Vec<String> {
    let bind = if all_interfaces {
        "0.0.0.0"
    } else {
        "127.0.0.1"
    };
    let mut args = endpoint.base_ssh_args(known_hosts);
    args.push("-N".to_string());
    args.push("-o".to_string());
    args.push("ExitOnForwardFailure=yes".to_string());
    for spec in specs {
        args.push("-L".to_string());
        args.push(spec.ssh_local_forward_arg(bind));
    }
    args.push(endpoint.ssh_destination());
    args
}

/// Substitute `{{port}}` (or `{port}`) inside `CNB_VSCODE_PROXY_URI` to produce
/// the public `https://<id>-<port>.cnb.run` business preview URL.
pub fn substitute_vscode_proxy_uri(template: &str, port: u16) -> Result<String> {
    let trimmed = template.trim();
    if trimmed.is_empty() {
        return Err(Error::Usage {
            message: "`CNB_VSCODE_PROXY_URI` is empty inside the workspace".into(),
        });
    }

    let port_str = port.to_string();
    let url = if trimmed.contains("{{port}}") {
        trimmed.replace("{{port}}", &port_str)
    } else if trimmed.contains("{{PORT}}") {
        trimmed.replace("{{PORT}}", &port_str)
    } else if trimmed.contains("{port}") {
        trimmed.replace("{port}", &port_str)
    } else {
        return Err(Error::Usage {
            message: format!(
                "unexpected `CNB_VSCODE_PROXY_URI` format `{trimmed}` (missing `{{{{port}}}}` placeholder)"
            ),
        });
    };

    if !(url.starts_with("https://") || url.starts_with("http://"))
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(Error::Usage {
            message: format!("invalid preview URL `{url}` derived from `CNB_VSCODE_PROXY_URI`"),
        });
    }
    Ok(url)
}

/// Fallback derivation of `https://<id>-<port>.cnb.run` from a WebIDE URL
/// (e.g. `https://fjisdofi21.cnb.run/?folder=/workspace` or
/// `https://fjisdofi21-8080.cnb.run/...`) when SSH is unavailable.
pub fn derive_preview_url_from_webide(webide_url: &str, port: u16) -> Option<String> {
    let parsed = url::Url::parse(webide_url.trim()).ok()?;
    let scheme = parsed.scheme();
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let host = parsed.host_str()?;
    let prefix = host.strip_suffix(".cnb.run")?;
    if prefix.is_empty() || prefix.contains('.') {
        return None;
    }
    let ws_id = match prefix.rsplit_once('-') {
        Some((base, tail)) if !base.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) => base,
        _ => prefix,
    };
    Some(format!("{scheme}://{ws_id}-{port}.cnb.run"))
}

/// Entrypoint for `cnb workspace ports`.
pub async fn run_ports(args: &PortsArgs, ctx: &Context) -> Result<()> {
    match &args.command {
        PortsCommand::Forward(fwd) => run_ports_forward(fwd, ctx).await,
        PortsCommand::Preview(prev) => run_ports_preview(prev, ctx).await,
    }
}

async fn run_ports_forward(args: &PortsForwardArgs, ctx: &Context) -> Result<()> {
    let specs: Vec<PortForwardSpec> = args
        .ports
        .iter()
        .map(|s| PortForwardSpec::parse(s))
        .collect::<Result<Vec<_>>>()?;

    let auto_start = args.auto_start || args.profile.is_some();
    let (_repo, sn, detail) = super::lifecycle::resolve_workspace_target(
        ctx,
        ctx.repo_override.as_deref(),
        args.branch.as_deref(),
        args.sn.as_deref(),
        auto_start,
        args.profile.as_deref(),
    )
    .await?;

    let endpoint = SshEndpoint::from_detail(&detail)?;
    let known_hosts = prepare_managed_known_hosts(&endpoint, ctx.host())?;
    let ssh_args =
        build_port_forward_ssh_args(&endpoint, &known_hosts, &specs, args.all_interfaces);

    let bind = if args.all_interfaces {
        "0.0.0.0"
    } else {
        "127.0.0.1"
    };
    for spec in &specs {
        ctx.out.note(format!(
            "Forwarding http://{bind}:{} -> {sn} (127.0.0.1:{})",
            spec.local, spec.remote
        ));
    }
    ctx.out.note("Press Ctrl-C to stop port forwarding.");

    if ctx.debug {
        eprintln!("[debug] ports forward: ssh {}", ssh_args.join(" "));
    }

    let status = AsyncCommand::new("ssh")
        .args(&ssh_args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .await
        .map_err(|e| Error::Io {
            message: "could not launch `ssh` for port forwarding".into(),
            source: e,
        })?;

    verify_known_hosts_after_connect(&known_hosts, &endpoint, ctx.host())?;
    propagate_exit_status(status)
}

async fn run_ports_preview(args: &PortsPreviewArgs, ctx: &Context) -> Result<()> {
    let auto_start = args.auto_start || args.profile.is_some();
    let (_repo, _sn, detail) = super::lifecycle::resolve_workspace_target(
        ctx,
        ctx.repo_override.as_deref(),
        args.branch.as_deref(),
        args.sn.as_deref(),
        auto_start,
        args.profile.as_deref(),
    )
    .await?;

    let preview_url = resolve_preview_url_for_workspace(ctx, &detail, args.port).await?;

    println!("{preview_url}");
    if args.open {
        ctx.out.note(format!(
            "Opening {preview_url} (note: remote service must listen on 0.0.0.0:{})",
            args.port
        ));
        util::open_browser(&ctx.cfg, &preview_url)?;
    }
    Ok(())
}

async fn resolve_preview_url_for_workspace(
    ctx: &Context,
    detail: &WorkspaceDetailResult,
    port: u16,
) -> Result<String> {
    if let Ok(endpoint) = SshEndpoint::from_detail(detail) {
        let known_hosts = prepare_managed_known_hosts(&endpoint, ctx.host())?;
        let mut ssh_args = endpoint.base_ssh_args(&known_hosts);
        ssh_args.push(endpoint.ssh_destination());
        ssh_args.push("printenv CNB_VSCODE_PROXY_URI".to_string());

        if ctx.debug {
            eprintln!("[debug] ports preview: ssh {}", ssh_args.join(" "));
        }

        let output = AsyncCommand::new("ssh")
            .args(&ssh_args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .await
            .map_err(|e| Error::Io {
                message: "could not launch `ssh` to query `CNB_VSCODE_PROXY_URI`".into(),
                source: e,
            })?;

        verify_known_hosts_after_connect(&known_hosts, &endpoint, ctx.host())?;

        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            if !stdout.trim().is_empty() {
                return substitute_vscode_proxy_uri(&stdout, port);
            }
        }
    }

    if let Some(url) = detail
        .webide
        .as_deref()
        .and_then(|u| derive_preview_url_from_webide(u, port))
        .or_else(|| {
            detail
                .codebuddyweb
                .as_deref()
                .and_then(|u| derive_preview_url_from_webide(u, port))
        })
    {
        return Ok(url);
    }

    if !detail.has_ssh() {
        return Err(missing_ssh_error());
    }

    Err(Error::Usage {
        message: "could not read `CNB_VSCODE_PROXY_URI` from workspace over SSH \
                  (ensure the workspace is running and `CNB_VSCODE_PROXY_URI` is set; \
                  note that previewed services must bind `0.0.0.0`)"
            .into(),
    })
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_detail() -> WorkspaceDetailResult {
        let mut jb = BTreeMap::new();
        jb.insert(
            "GoLand".to_string(),
            "jetbrains-gateway://connect#type=ssh&ide=goland&host=cnb.space&port=2201".to_string(),
        );
        jb.insert(
            "RustRover".to_string(),
            "jetbrains-gateway://connect#type=ssh&ide=rustrover&host=cnb.space&port=2201"
                .to_string(),
        );
        jb.insert(
            "IntelliJ IDEA".to_string(),
            "jetbrains-gateway://connect#type=ssh&ide=idea&host=cnb.space&port=2201".to_string(),
        );

        WorkspaceDetailResult {
            antigravity: Some("antigravity://vscode-remote/ssh-remote+cnb.space/workspace".into()),
            codebuddy: Some("codebuddy://vscode-remote/ssh-remote+cnb.space/workspace".into()),
            codebuddycn: Some("codebuddycn://vscode-remote/ssh-remote+cnb.space/workspace".into()),
            codebuddyweb: Some("https://fjisdofi21.cnb.run/codebuddy".into()),
            cursor: Some("cursor://vscode-remote/ssh-remote+cnb.space/workspace".into()),
            jetbrains: jb,
            jump_url: Some("https://cnb.cool/org/repo/-/workspace/cnb-1qa-1i3f5ecau".into()),
            qoder: Some("qoder://vscode-remote/ssh-remote+cnb.space/workspace".into()),
            remote_ssh: Some("cnb-1qa-1i3f5ecau@cnb.space:2201".into()),
            ssh: Some("ssh -p 2201 cnb-1qa-1i3f5ecau@cnb.space".into()),
            trae: Some("trae://vscode-remote/ssh-remote+cnb.space/workspace".into()),
            trae_cn: Some("trae-cn://vscode-remote/ssh-remote+cnb.space/workspace".into()),
            vscode: Some("vscode://vscode-remote/ssh-remote+cnb.space/workspace".into()),
            vscode_insiders: Some(
                "vscode-insiders://vscode-remote/ssh-remote+cnb.space/workspace".into(),
            ),
            webide: Some("https://fjisdofi21.cnb.run/?folder=/workspace".into()),
            windsurf: Some("windsurf://vscode-remote/ssh-remote+cnb.space/workspace".into()),
            windsurf_next: Some(
                "windsurf-next://vscode-remote/ssh-remote+cnb.space/workspace".into(),
            ),
            zed: Some("zed://ssh/cnb-1qa-1i3f5ecau@cnb.space:2201/workspace".into()),
        }
    }

    #[test]
    fn ssh_endpoint_parses_all_valid_cnb_formats() {
        let ep1 = SshEndpoint::parse("ssh -p 2201 cnb-1qa-1i3f5ecau@cnb.space").unwrap();
        assert_eq!(ep1.user, "cnb-1qa-1i3f5ecau");
        assert_eq!(ep1.host, "cnb.space");
        assert_eq!(ep1.port, 2201);
        assert_eq!(ep1.known_hosts_host_key(), "[cnb.space]:2201");

        // Destination before `-p`, compact `-p2201`, `-i`, and allowed `-o`
        let ep2 = SshEndpoint::parse(
            "ssh cnb-xyz@ssh.cnb.cool -p2202 -i ~/.ssh/id_ed25519 -o ConnectTimeout=10",
        )
        .unwrap();
        assert_eq!(ep2.user, "cnb-xyz");
        assert_eq!(ep2.host, "ssh.cnb.cool");
        assert_eq!(ep2.port, 2202);
        assert_eq!(ep2.identity_file.as_deref(), Some("~/.ssh/id_ed25519"));
        assert_eq!(
            ep2.options,
            vec![("ConnectTimeout".to_string(), "10".to_string())]
        );

        // `remoteSsh` compact `user@host:port` and default port 22
        let ep3 = SshEndpoint::parse("cnb-abc@cnb.space:2222").unwrap();
        assert_eq!(ep3.user, "cnb-abc");
        assert_eq!(ep3.host, "cnb.space");
        assert_eq!(ep3.port, 2222);

        let ep4 = SshEndpoint::parse("ssh cnb-abc@cnb.space").unwrap();
        assert_eq!(ep4.port, 22);
        assert_eq!(ep4.known_hosts_host_key(), "cnb.space");

        // `ssh://` URL & IPv6 literal
        let ep5 = SshEndpoint::parse("ssh://cnb-url@cnb.space:2205").unwrap();
        assert_eq!(ep5.user, "cnb-url");
        assert_eq!(ep5.host, "cnb.space");
        assert_eq!(ep5.port, 2205);

        let ep6 = SshEndpoint::parse("root@[::1]:2222").unwrap();
        assert_eq!(ep6.user, "root");
        assert_eq!(ep6.host, "::1");
        assert_eq!(ep6.port, 2222);
        assert_eq!(ep6.ssh_destination(), "root@[::1]");
        assert_eq!(ep6.scp_host(), "[::1]");
    }

    #[test]
    fn ssh_endpoint_falls_back_to_remote_ssh_and_explains_missing_openssh_server() {
        let mut detail = WorkspaceDetailResult::default();
        let err = SshEndpoint::from_detail(&detail).unwrap_err();
        let msg = err.to_string();
        assert!(matches!(err, Error::Usage { .. }));
        assert!(msg.contains("openssh-server"), "got: {msg}");
        assert!(msg.contains("cnb ws open --ide web"), "got: {msg}");

        detail.remote_ssh = Some("cnb-only-remote@cnb.space:2209".into());
        let ep = SshEndpoint::from_detail(&detail).unwrap();
        assert_eq!(ep.user, "cnb-only-remote");
        assert_eq!(ep.port, 2209);

        // `ssh` without `-p` inherits explicit port from `remote_ssh` on same host.
        detail.ssh = Some("ssh cnb-only-remote@cnb.space".into());
        let ep2 = SshEndpoint::from_detail(&detail).unwrap();
        assert_eq!(ep2.port, 2209);
    }

    #[test]
    fn ssh_endpoint_rejects_shell_metacharacters_and_option_injection() {
        let malicious_inputs = [
            "ssh cnb@cnb.space; rm -rf /",
            "ssh cnb@cnb.space && id",
            "ssh cnb@cnb.space | cat /etc/passwd",
            "ssh $(whoami)@cnb.space",
            "ssh `id`@cnb.space",
            "ssh cnb@cnb.space\nProxyCommand evil",
            "ssh -o ProxyCommand=sh cnb@cnb.space",
            "ssh -oProxyCommand=evil cnb@cnb.space",
            "ssh -o LocalCommand=evil cnb@cnb.space",
            "ssh -o PermitLocalCommand=yes cnb@cnb.space",
            "ssh -o Include=/tmp/evil cnb@cnb.space",
            "ssh -F /tmp/evil_config cnb@cnb.space",
            "ssh -oProxyCommand=evil@cnb.space",
            "ssh user@-oProxyCommand=evil",
            "ssh -i -oProxyCommand=evil cnb@cnb.space",
            "ssh -i ../../etc/shadow cnb@cnb.space",
            "ssh -p 0 cnb@cnb.space",
            "ssh -p 70000 cnb@cnb.space",
            "ssh -p 2201 cnb@cnb.space:2202",
            "ssh cnb@cnb.space unexpected-remote-cmd",
        ];
        for bad in malicious_inputs {
            assert!(
                SshEndpoint::parse(bad).is_err(),
                "expected malicious SSH string `{bad}` to be rejected"
            );
        }
    }

    #[test]
    fn openssh_config_output_is_clean_and_includes_managed_known_hosts() {
        let ep = SshEndpoint::parse("ssh -p 2201 cnb-1qa-1i3f5ecau@cnb.space").unwrap();
        let kh = Path::new("/Users/alice/.cnb/known_hosts");
        let cfg = ep.to_ssh_config("cnb-1qa-1i3f5ecau", Some("org/repo"), kh);

        assert!(cfg.contains(CNB_SSH_FINGERPRINT));
        assert!(cfg.contains("Host cnb-1qa-1i3f5ecau\n"));
        assert!(!cfg.contains("cnb-cnb-"));
        assert!(cfg.contains("  HostName cnb.space\n"));
        assert!(cfg.contains("  Port 2201\n"));
        assert!(cfg.contains("  User cnb-1qa-1i3f5ecau\n"));
        assert!(cfg.contains("  UserKnownHostsFile /Users/alice/.cnb/known_hosts\n"));
        assert!(cfg.contains("  StrictHostKeyChecking accept-new\n"));

        // Paths with spaces are quoted for `ssh_config(5)` compatibility.
        let spaced = Path::new("/Users/Alice Smith/.cnb/known_hosts");
        let cfg_spaced = ep.to_ssh_config("ws-42", None, spaced);
        assert!(cfg_spaced.contains("Host cnb-ws-42\n"));
        assert!(
            cfg_spaced.contains("  UserKnownHostsFile \"/Users/Alice Smith/.cnb/known_hosts\"")
        );
    }

    #[test]
    fn fingerprint_helpers_verify_official_cnb_key_and_host_classification() {
        assert!(is_official_cnb_ssh_host("cnb.space", "cnb.cool"));
        assert!(is_official_cnb_ssh_host("gw1.cnb.space", "cnb.cool"));
        assert!(is_official_cnb_ssh_host("ssh.cnb.cool", "cnb.cool"));
        assert!(!is_official_cnb_ssh_host("127.0.0.1", "cnb.cool"));
        assert!(!is_official_cnb_ssh_host(
            "cnb.corp.internal",
            "cnb.corp.internal"
        ));

        let valid_out = format!(
            "# Host [cnb.space]:2201 found: line 1\n256 {CNB_SSH_FINGERPRINT} [cnb.space]:2201 (ED25519)\n"
        );
        assert!(matches_cnb_fingerprint(&valid_out));

        let mismatched_out =
            "256 SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA [cnb.space]:2201 (ED25519)\n";
        assert!(!matches_cnb_fingerprint(mismatched_out));
        assert!(!matches_cnb_fingerprint(""));
    }

    #[test]
    fn scp_path_translation_handles_relative_absolute_home_and_windows_paths() {
        let ep = SshEndpoint::parse("ssh -p 2201 cnb-1qa@cnb.space").unwrap();
        let kh = Path::new("/tmp/cnb_known_hosts");

        // Relative `remote:` defaults under `/workspace`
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

        // Absolute and `~/` remote paths stay intact
        assert_eq!(
            parse_cp_operand("remote:/etc/os-release").unwrap(),
            CpOperand::Remote("/etc/os-release".into())
        );
        assert_eq!(
            parse_cp_operand("remote:~/.bashrc").unwrap(),
            CpOperand::Remote("~/.bashrc".into())
        );

        // Local paths (including Windows drive letters) stay local
        assert_eq!(
            parse_cp_operand("C:\\Users\\dev\\a.txt").unwrap(),
            CpOperand::Local("C:\\Users\\dev\\a.txt".into())
        );

        // Upload `scp` args use uppercase `-P` and `-r`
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
        assert!(upload.contains(&"-r".to_string()));
        assert_eq!(
            &upload[upload.len() - 3..],
            &[
                "./a.txt".to_string(),
                "./b.txt".to_string(),
                "cnb-1qa@cnb.space:/workspace/sub/dir".to_string()
            ]
        );

        // Download `scp` args
        let download = build_scp_args(
            &ep,
            kh,
            &["remote:target/release/cnb".to_string()],
            "./cnb-bin",
            false,
        )
        .unwrap();
        assert!(!download.contains(&"-r".to_string()));
        assert_eq!(
            &download[download.len() - 2..],
            &[
                "cnb-1qa@cnb.space:/workspace/target/release/cnb".to_string(),
                "./cnb-bin".to_string()
            ]
        );

        // Reject all-local, all-remote, and mixed-direction sources
        assert!(build_scp_args(&ep, kh, &["a".into()], "b", false).is_err());
        assert!(build_scp_args(&ep, kh, &["remote:a".into()], "remote:b", false).is_err());
        assert!(
            build_scp_args(&ep, kh, &["a".into(), "remote:b".into()], "remote:c", false).is_err()
        );
    }

    #[test]
    fn proxy_uri_substitution_and_port_forward_builders() {
        assert_eq!(
            substitute_vscode_proxy_uri("https://fjisdofi21-{{port}}.cnb.run\n", 3000).unwrap(),
            "https://fjisdofi21-3000.cnb.run"
        );
        assert_eq!(
            substitute_vscode_proxy_uri("https://abc123-{port}.cnb.run", 8080).unwrap(),
            "https://abc123-8080.cnb.run"
        );
        assert!(substitute_vscode_proxy_uri("", 3000).is_err());
        assert!(substitute_vscode_proxy_uri("https://no-placeholder.cnb.run", 3000).is_err());
        assert!(substitute_vscode_proxy_uri("javascript://{{port}}", 3000).is_err());

        // WebIDE fallback derivation
        assert_eq!(
            derive_preview_url_from_webide("https://fjisdofi21.cnb.run/?folder=/workspace", 5173)
                .as_deref(),
            Some("https://fjisdofi21-5173.cnb.run")
        );
        assert_eq!(
            derive_preview_url_from_webide("https://fjisdofi21-8080.cnb.run/", 3000).as_deref(),
            Some("https://fjisdofi21-3000.cnb.run")
        );

        // PortForwardSpec & `ssh -N -L` builder
        let s1 = PortForwardSpec::parse("3000").unwrap();
        assert_eq!(
            s1,
            PortForwardSpec {
                remote: 3000,
                local: 3000
            }
        );
        let s2 = PortForwardSpec::parse("8000:8080").unwrap();
        assert_eq!(
            s2,
            PortForwardSpec {
                remote: 8000,
                local: 8080
            }
        );
        assert!(PortForwardSpec::parse("0").is_err());
        assert!(PortForwardSpec::parse("3000:8080:9000").is_err());

        let ep = SshEndpoint::parse("ssh -p 2201 cnb-1qa@cnb.space").unwrap();
        let kh = Path::new("/tmp/kh");
        let fwd_local = build_port_forward_ssh_args(&ep, kh, &[s1, s2], false);
        assert!(fwd_local.contains(&"-N".to_string()));
        assert!(fwd_local.contains(&"127.0.0.1:3000:127.0.0.1:3000".to_string()));
        assert!(fwd_local.contains(&"127.0.0.1:8080:127.0.0.1:8000".to_string()));

        let fwd_all = build_port_forward_ssh_args(&ep, kh, &[s1], true);
        assert!(fwd_all.contains(&"0.0.0.0:3000:127.0.0.1:3000".to_string()));
    }

    #[test]
    fn ide_url_resolution_covers_all_15_plus_ides_and_jetbrains_products() {
        let detail = sample_detail();

        let cases = [
            (
                "web",
                "webide",
                "https://fjisdofi21.cnb.run/?folder=/workspace",
            ),
            (
                "webide",
                "webide",
                "https://fjisdofi21.cnb.run/?folder=/workspace",
            ),
            (
                "jump",
                "jumpUrl",
                "https://cnb.cool/org/repo/-/workspace/cnb-1qa-1i3f5ecau",
            ),
            (
                "vscode",
                "vscode",
                "vscode://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "vscode-insiders",
                "vscode-insiders",
                "vscode-insiders://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "insiders",
                "vscode-insiders",
                "vscode-insiders://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "cursor",
                "cursor",
                "cursor://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "windsurf",
                "windsurf",
                "windsurf://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "windsurf-next",
                "windsurf-next",
                "windsurf-next://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "zed",
                "zed",
                "zed://ssh/cnb-1qa-1i3f5ecau@cnb.space:2201/workspace",
            ),
            (
                "antigravity",
                "antigravity",
                "antigravity://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "codebuddy",
                "codebuddy",
                "codebuddy://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "codebuddycn",
                "codebuddycn",
                "codebuddycn://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "codebuddyweb",
                "codebuddyweb",
                "https://fjisdofi21.cnb.run/codebuddy",
            ),
            (
                "trae",
                "trae",
                "trae://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "trae-cn",
                "trae-cn",
                "trae-cn://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "qoder",
                "qoder",
                "qoder://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
        ];

        for (selector, expected_ide, expected_url) in cases {
            let got = resolve_ide_url(&detail, selector, None).unwrap();
            assert_eq!(got.ide, expected_ide, "for selector {selector}");
            assert_eq!(got.url, expected_url, "for selector {selector}");
        }

        // JetBrains product selection (`--ide jetbrains --jetbrains-ide ...` and direct shorthand)
        let rr = resolve_ide_url(&detail, "jetbrains", Some("rustrover")).unwrap();
        assert_eq!(rr.ide, "jetbrains:RustRover");
        assert!(rr.url.contains("ide=rustrover"));

        let idea = resolve_ide_url(&detail, "intellij", None).unwrap();
        assert_eq!(idea.ide, "jetbrains:IntelliJ IDEA");
        assert!(idea.url.contains("ide=idea"));

        // Single-entry JetBrains map auto-selects without prompting
        let mut single_jb = WorkspaceDetailResult::default();
        single_jb.jetbrains.insert(
            "goland".into(),
            "jetbrains-gateway://connect#ide=goland".into(),
        );
        let auto_jb = resolve_ide_url(&single_jb, "jetbrains", None).unwrap();
        assert_eq!(auto_jb.ide, "jetbrains:goland");

        // Missing openssh-server yields targeted Dockerfile hint for desktop IDEs
        let web_only = WorkspaceDetailResult {
            webide: Some("https://fjisdofi21.cnb.run/".into()),
            ..WorkspaceDetailResult::default()
        };
        let err = resolve_ide_url(&web_only, "cursor", None).unwrap_err();
        assert!(err.to_string().contains("openssh-server"));

        // Unsafe `file://` URL from a compromised payload is blocked
        let evil = WorkspaceDetailResult {
            vscode: Some("file:///etc/passwd".into()),
            ssh: Some("ssh cnb@cnb.space".into()),
            ..WorkspaceDetailResult::default()
        };
        assert!(resolve_ide_url(&evil, "vscode", None).is_err());
    }

    #[test]
    fn rsync_tar_and_remote_exec_builders_produce_safe_commands() {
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
        assert!(rsync_args.contains(&"-az".to_string()));
        assert!(rsync_args.contains(&"--dry-run".to_string()));
        assert!(rsync_args.contains(&"--delete".to_string()));
        assert!(rsync_args.contains(&"--filter=:- .gitignore".to_string()));
        assert!(rsync_args.contains(&"--exclude=.git".to_string()));
        assert!(rsync_args.contains(&"--exclude=target".to_string()));
        assert!(rsync_args.contains(&"--exclude=*.log".to_string()));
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

        // Exclude pattern matching
        let patterns = vec![
            "target".to_string(),
            "*.log".to_string(),
            "dist/bundle".to_string(),
        ];
        assert!(should_exclude_path("target/debug/cnb", &patterns));
        assert!(should_exclude_path("logs/server.log", &patterns));
        assert!(should_exclude_path("dist/bundle/app.js", &patterns));
        assert!(!should_exclude_path("src/main.rs", &patterns));

        // Remote `exec` script builder & env validation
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

        // Single-string shell expression is preserved unquoted so `&&` / pipes work naturally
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
    }

    #[test]
    fn clap_args_parse_without_flag_collisions() {
        use clap::Parser;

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

        use clap::CommandFactory;
        DummyCli::command().debug_assert();

        // `exec` captures trailing flags like `--nocapture` without requiring `--`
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

        // `cp` parses multiple sources + dest + `-r` alongside global `-R`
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

        // `sync` accepts both positional `[SN]` and `--sn <SN>`
        let sync_flag =
            DummyCli::try_parse_from(["cnb", "sync", "--sn", "cnb-123", "--dry-run"]).unwrap();
        if let DummySub::Sync(s) = sync_flag.sub {
            assert_eq!(s.target_sn(), Some("cnb-123"));
            assert!(s.dry_run);
        }
    }
}
