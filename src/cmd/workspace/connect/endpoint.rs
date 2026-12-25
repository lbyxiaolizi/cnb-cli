use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command, ExitStatus, Stdio};

use tokio::process::Command as AsyncCommand;
use url::Url;

use crate::cmd::workspace;
use crate::cmd::workspace::model::WorkspaceDetailResult;
use crate::config;
use crate::context::Context;
use crate::error::{Error, Result};

/// Official CNB cloud-native workspace SSH server key fingerprint (`/zh/workspaces/fingerprint.md`).
pub const CNB_SSH_FINGERPRINT: &str = "SHA256:fnWZvpqd+VAIRJxaZdV1KVMFfDgcCjYrP2VSWQ68T/E";

/// Default working directory inside CNB cloud-native dev containers.
pub const DEFAULT_REMOTE_WORKDIR: &str = "/workspace";

// Reject `#` as well so `shlex::split` cannot silently swallow trailing comment text
const FORBIDDEN_ENDPOINT_CHARS: &[char] = &[
    ';', '|', '&', '$', '`', '(', ')', '<', '>', '\n', '\r', '\0', '\'', '"', '\\', '*', '?', '!',
    '#',
];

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

/// Validated SSH connection endpoint extracted from [`WorkspaceDetailResult`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshEndpoint {
    pub user: String,
    pub host: String,
    pub port: u16,
    pub identity_file: Option<String>,
    pub options: Vec<(String, String)>,
}

struct ParsedSshEndpoint {
    endpoint: SshEndpoint,
    explicit_port: bool,
}

pub(super) fn missing_ssh_error() -> Error {
    Error::Usage {
        message: "workspace does not expose an SSH endpoint: custom `.ide/Dockerfile` images must \
                  install `openssh-server` to use SSH/exec/cp/sync or desktop Remote-SSH IDEs \
                  (try `cnb ws open --ide web` or `cnb ws code --web` to open WebIDE instead)"
            .into(),
    }
}

impl SshEndpoint {
    /// Extract and validate an [`SshEndpoint`] from `detail.ssh` and `detail.remote_ssh`.
    pub fn from_detail(detail: &WorkspaceDetailResult) -> Result<Self> {
        let ssh_raw = workspace::non_empty(detail.ssh.as_deref()).unwrap_or("");
        let remote_raw = workspace::non_empty(detail.remote_ssh.as_deref()).unwrap_or("");

        if ssh_raw.is_empty() && remote_raw.is_empty() {
            return Err(missing_ssh_error());
        }

        if !ssh_raw.is_empty() {
            let mut ep = Self::parse_with_port_flag(ssh_raw)?;
            // Adopt an explicit port from `remoteSsh` when `ssh` omits `-p` on the same host
            if !ep.explicit_port
                && !remote_raw.is_empty()
                && let Ok(rem) = Self::parse_with_port_flag(remote_raw)
                && rem.explicit_port
                && rem.endpoint.host.eq_ignore_ascii_case(&ep.endpoint.host)
            {
                ep.endpoint.port = rem.endpoint.port;
            }
            return Ok(ep.endpoint);
        }

        Self::parse(remote_raw)
    }

    /// Parse `ssh -p 2201 user@host`, `[user@]host[:port]`, or `ssh://[user@]host[:port]`.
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

        let tokens = shlex::split(trimmed).ok_or_else(|| Error::Usage {
            message: "malformed SSH endpoint: invalid quoting".into(),
        })?;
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
            let tok = tokens[idx].as_str();
            if let Some(val) = take_flag_value(&tokens, &mut idx, tok, "-p", "a port number")? {
                set_port(&mut port, parse_port_str(val)?)?;
            } else if let Some(val) = take_flag_value(&tokens, &mut idx, tok, "-l", "a username")? {
                validate_ssh_user(val)?;
                user = Some(val.to_string());
            } else if let Some(val) =
                take_flag_value(&tokens, &mut idx, tok, "-i", "an identity file path")?
            {
                validate_identity_path(val)?;
                identity_file = Some(val.to_string());
            } else if let Some(val) = take_flag_value(&tokens, &mut idx, tok, "-o", "KEY=VALUE")? {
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
        let parsed = Url::parse(raw).map_err(|e| Error::Usage {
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

    /// Return `user@host` for `ssh`, bracketing IPv6 literals automatically.
    pub fn ssh_destination(&self) -> String {
        format!("{}@{}", self.user, self.scp_host())
    }

    /// Return the host token formatted for `scp`, bracketing IPv6 literals.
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

    /// Common OpenSSH `ssh` client options targeting the managed `known_hosts`.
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
        self.push_identity_and_options(&mut args);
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
        self.push_identity_and_options(&mut args);
        args
    }

    fn push_identity_and_options(&self, args: &mut Vec<String>) {
        if let Some(id) = &self.identity_file {
            args.push("-i".to_string());
            args.push(id.clone());
        }
        for (k, v) in &self.options {
            args.push("-o".to_string());
            args.push(format!("{k}={v}"));
        }
    }

    /// Shell-safe `ssh ...` transport command string passed to `rsync -e`.
    pub fn rsync_rsh_command(&self, known_hosts: &Path) -> String {
        let normalized_kh = known_hosts.to_string_lossy().replace('\\', "/");
        let args = self.base_ssh_args(Path::new(&normalized_kh));
        let mut parts = Vec::with_capacity(args.len() + 1);
        parts.push("ssh");
        parts.extend(args.iter().map(String::as_str));

        // Validated SSH fields and OS paths never contain NUL bytes
        shlex::try_join(parts).unwrap()
    }

    /// Render an OpenSSH `Host` stanza suitable for `~/.ssh/config`.
    pub fn to_ssh_config(&self, sn: &str, repo_slug: Option<&str>, known_hosts: &Path) -> String {
        let alias = ssh_host_alias(sn);
        let kh_str = format_ssh_config_value(&known_hosts.display().to_string());
        let mut lines = Vec::new();
        match workspace::non_empty(repo_slug) {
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

fn take_flag_value<'a>(
    tokens: &'a [String],
    idx: &mut usize,
    tok: &'a str,
    flag: &str,
    expected: &str,
) -> Result<Option<&'a str>> {
    if tok == flag {
        *idx += 1;
        let val = tokens.get(*idx).ok_or_else(|| Error::Usage {
            message: format!("malformed SSH endpoint: `{flag}` requires {expected}"),
        })?;
        return Ok(Some(val.as_str()));
    }
    Ok(tok.strip_prefix(flag))
}

fn set_port(slot: &mut Option<u16>, next: u16) -> Result<()> {
    if let Some(prev) = *slot
        && prev != next
    {
        return Err(Error::Usage {
            message: format!("conflicting SSH ports ({prev} vs {next}) in workspace SSH endpoint"),
        });
    }
    *slot = Some(next);
    Ok(())
}

pub(super) fn parse_port_str(raw: &str) -> Result<u16> {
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
        return set_port(port, parse_port_str(val)?);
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
        return Ok((user_opt, h.to_string(), Some(parse_port_str(p)?)));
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

/// Path to the CLI-managed `known_hosts` file (`~/.cnb/known_hosts` or `$CNB_CONFIG_DIR/known_hosts`).
pub fn managed_known_hosts_path() -> Result<PathBuf> {
    Ok(config::config_dir()?.join("known_hosts"))
}

/// Returns true when both the CNB platform and SSH gateway belong to official `cnb.cool` / `cnb.space` hosts.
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

/// Returns true when `ssh-keygen -lf` output has at least one key and all match [`CNB_SSH_FINGERPRINT`].
pub fn matches_cnb_fingerprint(keygen_output: &str) -> bool {
    let fps = extract_sha256_fingerprints(keygen_output);
    !fps.is_empty() && fps.iter().all(|fp| fp == CNB_SSH_FINGERPRINT)
}

/// Ensure `~/.cnb/known_hosts` exists (`0o600`) and evict stale entries with unexpected official CNB fingerprints.
pub fn prepare_managed_known_hosts(endpoint: &SshEndpoint, cnb_host: &str) -> Result<PathBuf> {
    let path = managed_known_hosts_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if !path.exists() {
        fs::write(&path, "")?;
        set_private_permissions(&path);
        return Ok(path);
    }
    set_private_permissions(&path);

    if is_official_cnb_ssh_host(&endpoint.host, cnb_host) {
        let host_key = endpoint.known_hosts_host_key();
        if let Some(output) = query_known_host_fingerprints(&path, &host_key)
            && !extract_sha256_fingerprints(&output).is_empty()
            && !matches_cnb_fingerprint(&output)
        {
            remove_known_host_entry(&path, &host_key);
        }
    }
    Ok(path)
}

/// Verify the recorded host key after connecting to an official CNB SSH gateway.
pub(super) fn verify_known_hosts_after_connect(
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

pub(super) async fn exec_ssh_inherit(
    ctx: &Context,
    endpoint: &SshEndpoint,
    known_hosts: &Path,
    ssh_args: &[String],
    debug_label: &str,
    spawn_error: &str,
) -> Result<ExitStatus> {
    if ctx.debug {
        eprintln!("[debug] {debug_label}: ssh {}", ssh_args.join(" "));
    }

    let status = AsyncCommand::new("ssh")
        .args(ssh_args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .await
        .map_err(|source| Error::Io {
            message: spawn_error.into(),
            source,
        })?;

    verify_known_hosts_after_connect(known_hosts, endpoint, ctx.host())?;
    Ok(status)
}

fn query_known_host_fingerprints(known_hosts: &Path, host_key: &str) -> Option<String> {
    let out = Command::new("ssh-keygen")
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
    let _ = Command::new("ssh-keygen")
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

    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn set_private_permissions(_path: &Path) {}

pub(super) fn exit_code_from_status(status: ExitStatus) -> i32 {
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

pub(super) fn propagate_exit_status(status: ExitStatus) -> Result<()> {
    if status.success() {
        return Ok(());
    }
    process::exit(exit_code_from_status(status));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_endpoint_parses_all_valid_cnb_formats() {
        let ep1 = SshEndpoint::parse("ssh -p 2201 cnb-1qa-1i3f5ecau@cnb.space").unwrap();
        assert_eq!(ep1.user, "cnb-1qa-1i3f5ecau");
        assert_eq!(ep1.host, "cnb.space");
        assert_eq!(ep1.port, 2201);
        assert_eq!(ep1.known_hosts_host_key(), "[cnb.space]:2201");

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

        let ep3 = SshEndpoint::parse("cnb-abc@cnb.space:2222").unwrap();
        assert_eq!(ep3.user, "cnb-abc");
        assert_eq!(ep3.host, "cnb.space");
        assert_eq!(ep3.port, 2222);

        let ep4 = SshEndpoint::parse("ssh cnb-abc@cnb.space").unwrap();
        assert_eq!(ep4.port, 22);
        assert_eq!(ep4.known_hosts_host_key(), "cnb.space");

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

        let rsh = ep1.rsync_rsh_command(Path::new("/Users/Alice Smith/.cnb/known_hosts"));
        let split = shlex::split(&rsh).unwrap();
        assert_eq!(split[0], "ssh");
        assert!(split.contains(&"UserKnownHostsFile=/Users/Alice Smith/.cnb/known_hosts".into()));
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
            "ssh cnb@cnb.space #trailing-comment",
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

        let spaced = Path::new("/Users/Alice Smith/.cnb/known_hosts");
        let cfg_spaced = ep.to_ssh_config("ws-42", None, spaced);
        assert!(cfg_spaced.contains("Host cnb-ws-42\n"));
        assert!(
            cfg_spaced.contains("  UserKnownHostsFile \"/Users/Alice Smith/.cnb/known_hosts\"")
        );

        let win_kh = Path::new(r"C:\Users\O'Connor\.cnb\known_hosts");
        let rsh = ep.rsync_rsh_command(win_kh);
        assert!(
            rsh.contains("C:/Users/"),
            "expected Windows backslashes normalized to `/` in rsync -e: {rsh}"
        );
        assert!(
            !rsh.contains(r"\\"),
            "rsync -e must not contain doubled backslashes: {rsh}"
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
}
