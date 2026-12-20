use std::path::Path;
use std::process::Stdio;

use clap::{Args, Subcommand};
use tokio::process::Command as AsyncCommand;
use url::Url;

use super::endpoint::{self, SshEndpoint};
use crate::cmd::util;
use crate::cmd::workspace::lifecycle;
use crate::cmd::workspace::model::WorkspaceDetailResult;
use crate::context::Context;
use crate::error::{Error, Result};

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
                Ok(Self {
                    remote: endpoint::parse_port_str(r)?,
                    local: endpoint::parse_port_str(l)?,
                })
            }
            None => {
                let port = endpoint::parse_port_str(trimmed)?;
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

/// Substitute `{{port}}` / `{{PORT}}` / `{port}` inside `CNB_VSCODE_PROXY_URI`.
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

/// Fallback derivation of `https://<id>-<port>.cnb.run` from a WebIDE URL when SSH is unavailable.
pub fn derive_preview_url_from_webide(webide_url: &str, port: u16) -> Option<String> {
    let parsed = Url::parse(webide_url.trim()).ok()?;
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
    let (_repo, sn, detail) = lifecycle::resolve_workspace_target(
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

    let status = endpoint::exec_ssh_inherit(
        ctx,
        &endpoint,
        &known_hosts,
        &ssh_args,
        "ports forward",
        "could not launch `ssh` for port forwarding",
    )
    .await?;
    endpoint::propagate_exit_status(status)
}

async fn run_ports_preview(args: &PortsPreviewArgs, ctx: &Context) -> Result<()> {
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
        let known_hosts = endpoint::prepare_managed_known_hosts(&endpoint, ctx.host())?;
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
            .map_err(|source| Error::Io {
                message: "could not launch `ssh` to query `CNB_VSCODE_PROXY_URI`".into(),
                source,
            })?;

        endpoint::verify_known_hosts_after_connect(&known_hosts, &endpoint, ctx.host())?;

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
        return Err(endpoint::missing_ssh_error());
    }

    Err(Error::Usage {
        message: "could not read `CNB_VSCODE_PROXY_URI` from workspace over SSH \
                  (ensure the workspace is running and `CNB_VSCODE_PROXY_URI` is set; \
                  note that previewed services must bind `0.0.0.0`)"
            .into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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

        assert_eq!(
            derive_preview_url_from_webide("https://fjisdofi21.cnb.run/?folder=/workspace", 5173)
                .as_deref(),
            Some("https://fjisdofi21-5173.cnb.run")
        );
        assert_eq!(
            derive_preview_url_from_webide("https://fjisdofi21-8080.cnb.run/", 3000).as_deref(),
            Some("https://fjisdofi21-3000.cnb.run")
        );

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
        assert!(fwd_local.iter().any(|a| a == "-N"));
        assert!(
            fwd_local
                .iter()
                .any(|a| a == "127.0.0.1:3000:127.0.0.1:3000")
        );
        assert!(
            fwd_local
                .iter()
                .any(|a| a == "127.0.0.1:8080:127.0.0.1:8000")
        );

        let fwd_all = build_port_forward_ssh_args(&ep, kh, &[s1], true);
        assert!(fwd_all.iter().any(|a| a == "0.0.0.0:3000:127.0.0.1:3000"));
    }
}
