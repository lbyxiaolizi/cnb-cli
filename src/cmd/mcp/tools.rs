//! MCP tool schemas, subprocess execution, and `cnb_run` / workspace argument builders.

use std::env;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::process::Command;

use super::{guide, output};
use crate::auth::Auth;
use crate::config::Config;

/// Hard wall-clock timeout for a single `cnb` subprocess invoked via MCP (2 minutes).
const SUBPROCESS_TIMEOUT: Duration = Duration::from_secs(120);

pub(super) struct SubprocessContext<'a> {
    pub work_dir: &'a Path,
    pub target_cfg: &'a Config,
    pub repo_override: Option<&'a str>,
    pub clear_host_env: bool,
    pub debug: bool,
    pub pre_refresh_token: bool,
    pub spill_dir: &'a Path,
}

pub(super) fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "cnb_status",
            "title": "Check CNB Auth Status",
            "description": "Check CNB login status for the target host (inferred from `cwd` git remote or `host`) and automatically refresh expiring OAuth2 tokens.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cwd": {
                        "type": "string",
                        "description": "Absolute path to the workspace directory used to infer CNB platform host."
                    },
                    "host": {
                        "type": "string",
                        "description": "Explicit CNB hostname (e.g. `cnb.cool`), overriding `cwd` inference."
                    }
                }
            },
            "annotations": {
                "readOnlyHint": true
            }
        }),
        json!({
            "name": "cnb_login",
            "title": "Login to CNB (OAuth2 Device Flow)",
            "description": "Start OAuth2 device authorization for CNB, spawn a background poller that persists credentials to `~/.cnb/token` upon browser approval, and immediately return `verification_url` and `user_code`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cwd": {
                        "type": "string",
                        "description": "Workspace directory path used to infer CNB host."
                    },
                    "host": {
                        "type": "string",
                        "description": "Explicit CNB hostname (default `cnb.cool`)."
                    }
                }
            }
        }),
        json!({
            "name": "cnb_logout",
            "title": "Logout of CNB",
            "description": "Revoke and remove stored local CNB credentials for the target host.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cwd": {
                        "type": "string",
                        "description": "Workspace directory path used to infer CNB host."
                    },
                    "host": {
                        "type": "string",
                        "description": "Explicit CNB hostname."
                    }
                }
            },
            "annotations": {
                "destructiveHint": true
            }
        }),
        json!({
            "name": "cnb_run",
            "title": "Run CNB CLI Command",
            "description": "Execute any `cnb` CLI command directly without a shell (e.g. `[\"pr\", \"list\", \"--json\"]`, `[\"issue\", \"create\", \"--title\", \"Title\", \"-b\", \"Body\"]`, `[\"run\", \"list\", \"--json\"]`). Blocks recursive `mcp`, interactive `auth login`, and infinite streaming/tunnel commands. Outputs >100KB are cleanly truncated with the full log saved to a private temp file.",
            "inputSchema": {
                "type": "object",
                "required": ["args"],
                "properties": {
                    "args": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Arguments after `cnb`, passed verbatim without shell escaping."
                    },
                    "cwd": {
                        "type": "string",
                        "description": "Working directory for git repository inference and relative file paths."
                    },
                    "host": {
                        "type": "string",
                        "description": "Explicit CNB hostname override (e.g. `cnb.cool`)."
                    }
                }
            }
        }),
        json!({
            "name": "cnb_guide",
            "title": "CNB Platform & CLI Guide",
            "description": "Search or read embedded CNB platform documentation: `.cnb.yml` pipelines, `services: [vscode]` cloud workspaces, 4-layer Docker image reuse, workspace SSH & `.cnb.run` port preview, NPC automation, Knowledge Base RAG, and CLI cheatsheet.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Search keywords or question (e.g. `vscode port preview`, `docker image cache`, `npc work mode`)."
                    },
                    "topic": {
                        "type": "string",
                        "description": "Specific guide topic: `pipeline`, `workspace`, `image-reuse`, `npc`, `ai`, or `cli`."
                    }
                }
            },
            "annotations": {
                "readOnlyHint": true
            }
        }),
        json!({
            "name": "cnb_ws_list",
            "title": "List CNB Cloud Workspaces",
            "description": "List cloud-native development workspaces (`cnb ws list --json`), optionally filtered by repository or status (`running`, `closed`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Filter by repository in `OWNER/REPO` format."
                    },
                    "status": {
                        "type": "string",
                        "description": "Filter by workspace status: `running`, `closed`, or `all`."
                    },
                    "cwd": {
                        "type": "string",
                        "description": "Local working directory."
                    },
                    "host": {
                        "type": "string",
                        "description": "Explicit CNB hostname override."
                    }
                }
            },
            "annotations": {
                "readOnlyHint": true
            }
        }),
        json!({
            "name": "cnb_ws_exec",
            "title": "Execute Command in CNB Cloud Workspace",
            "description": "Run a build, test, or shell command remotely inside a CNB cloud-native workspace (`/workspace`) over SSH via `cnb ws exec`, optionally syncing local edits or auto-starting the workspace first.",
            "inputSchema": {
                "type": "object",
                "required": ["command"],
                "properties": {
                    "command": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Command and arguments to execute inside `/workspace` (e.g. `[\"cargo\", \"test\"]`)."
                    },
                    "repo": {
                        "type": "string",
                        "description": "Target repository (`OWNER/REPO`)."
                    },
                    "branch": {
                        "type": "string",
                        "description": "Target workspace branch."
                    },
                    "sn": {
                        "type": "string",
                        "description": "Explicit workspace build SN."
                    },
                    "sync": {
                        "type": "boolean",
                        "description": "Sync local uncommitted working-tree changes to `/workspace` before executing."
                    },
                    "auto_start": {
                        "type": "boolean",
                        "description": "Automatically start a cloud workspace if none is currently running."
                    },
                    "cwd": {
                        "type": "string",
                        "description": "Local repository checkout directory."
                    },
                    "host": {
                        "type": "string",
                        "description": "Explicit CNB hostname override."
                    }
                }
            }
        }),
        json!({
            "name": "cnb_ws_sync",
            "title": "Sync Local Tree to CNB Cloud Workspace",
            "description": "Incrementally synchronize local working-tree files (honouring `.gitignore`) to `/workspace` on a running CNB cloud machine via `cnb ws sync`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Target repository (`OWNER/REPO`)."
                    },
                    "branch": {
                        "type": "string",
                        "description": "Target workspace branch."
                    },
                    "sn": {
                        "type": "string",
                        "description": "Explicit workspace build SN."
                    },
                    "cwd": {
                        "type": "string",
                        "description": "Local git checkout directory to sync from."
                    },
                    "host": {
                        "type": "string",
                        "description": "Explicit CNB hostname override."
                    }
                }
            }
        }),
    ]
}

pub(super) fn tool_guide(args: &Value) -> Value {
    let topic = args
        .get("topic")
        .and_then(Value::as_str)
        .or_else(|| args.get("name").and_then(Value::as_str));
    let query = args.get("query").and_then(Value::as_str);

    let (text, is_err) = guide::lookup_guide(topic, query);
    if is_err {
        output::tool_err(text)
    } else {
        output::tool_ok(text)
    }
}

pub(super) fn parse_string_array(
    args: &Value,
    key: &str,
    missing_msg: &str,
) -> Result<Vec<String>, String> {
    let Some(raw_list) = args.get(key).and_then(Value::as_array) else {
        return Err(missing_msg.to_string());
    };
    let mut values = Vec::with_capacity(raw_list.len());
    for item in raw_list {
        let Some(s) = item.as_str() else {
            return Err(format!("every element in `{key}` must be a string"));
        };
        values.push(s.to_string());
    }
    Ok(values)
}

fn args_before_separator(args: &[String]) -> &[String] {
    match args.iter().position(|a| a == "--") {
        Some(pos) => &args[..pos],
        None => args,
    }
}

fn has_host_flag(args: &[String]) -> bool {
    args_before_separator(args)
        .iter()
        .any(|a| a == "--host" || a.starts_with("--host="))
}

fn has_repo_flag(args: &[String]) -> bool {
    args_before_separator(args).iter().any(|a| {
        a == "-R"
            || a == "--repo"
            || (a.starts_with("-R") && a.len() > 2)
            || a.starts_with("--repo=")
    })
}

fn has_explicit_json_flag(args: &[String]) -> bool {
    args_before_separator(args).iter().any(|a| {
        a == "--json"
            || a.starts_with("--json=")
            || a == "-q"
            || a == "--jq"
            || (a.starts_with("-q") && a.len() > 2)
            || a.starts_with("--jq=")
    })
}

pub(super) async fn execute_cnb_subprocess(args: &[String], ctx: &SubprocessContext<'_>) -> Value {
    if ctx.pre_refresh_token {
        let _ = Auth::new(ctx.target_cfg.clone(), ctx.debug)
            .resolve_fresh()
            .await;
    }

    let exe = match env::current_exe() {
        Ok(p) => p,
        Err(e) => return output::tool_err(format!("could not locate current cnb executable: {e}")),
    };

    let mut full_args = Vec::with_capacity(args.len() + 4);
    if !has_host_flag(args) && !ctx.target_cfg.host.is_empty() {
        full_args.push("--host".to_string());
        full_args.push(ctx.target_cfg.host.clone());
    }
    if let Some(repo) = ctx.repo_override.and_then(|r| super::clean_opt(Some(r)))
        && !has_repo_flag(args)
    {
        full_args.push("--repo".to_string());
        full_args.push(repo);
    }
    full_args.extend(args.iter().cloned());

    let mut cmd = Command::new(&exe);
    cmd.args(&full_args)
        .current_dir(ctx.work_dir)
        .env("NO_COLOR", "1")
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if ctx.clear_host_env {
        cmd.env_remove("CNB_API_ENDPOINT");
        cmd.env_remove("CNB_HOST");
    }
    if !has_explicit_json_flag(args) {
        cmd.env("CNB_FORMAT", "table");
    }

    let proc_out = match tokio::time::timeout(SUBPROCESS_TIMEOUT, cmd.output()).await {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => return output::tool_err(format!("failed to execute cnb subprocess: {e}")),
        Err(_) => {
            return output::tool_err(format!(
                "cnb subprocess timed out after {}s and was terminated",
                SUBPROCESS_TIMEOUT.as_secs()
            ));
        }
    };

    let stdout = String::from_utf8_lossy(&proc_out.stdout);
    let stderr = String::from_utf8_lossy(&proc_out.stderr);
    let combined = match (stdout.trim().is_empty(), stderr.trim().is_empty()) {
        (false, true) => stdout.trim_end().to_string(),
        (true, false) => stderr.trim_end().to_string(),
        (false, false) => format!("{}\n{}", stdout.trim_end(), stderr.trim_end()),
        (true, true) => "(no output)".to_string(),
    };

    let (rendered, _) =
        output::truncate_large_output(&combined, output::MAX_INLINE_OUTPUT_BYTES, ctx.spill_dir);

    if proc_out.status.success() {
        output::tool_ok(rendered)
    } else {
        let code = proc_out.status.code().unwrap_or(1);
        output::tool_err(format!("{rendered}\n\n[exit code {code}]"))
    }
}

/// Reject recursive `mcp` invocation, interactive `auth login`, and infinite tunnel/streaming commands.
pub(super) fn validate_cnb_run_args(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        return Err(
            "`args` cannot be empty; pass [\"--help\"] to inspect available subcommands".into(),
        );
    }

    let head = args_before_separator(args);
    let mut has_help = false;
    let mut has_ssh_config = false;
    let mut has_follow = false;
    let mut positionals = Vec::new();
    let mut idx = 0usize;
    while idx < head.len() {
        let tok = head[idx].as_str();
        if tok == "--help" || tok == "-h" {
            has_help = true;
            idx += 1;
            continue;
        }
        if tok == "--config" {
            has_ssh_config = true;
            idx += 1;
            continue;
        }
        if tok == "-f" || tok == "--follow" {
            has_follow = true;
            idx += 1;
            continue;
        }
        if matches!(
            tok,
            "-R" | "--repo"
                | "--host"
                | "-H"
                | "--hostname"
                | "--client-id"
                | "-s"
                | "--scopes"
                | "--pipeline"
                | "--stage"
                | "-b"
                | "--branch"
                | "--sn"
                | "-w"
                | "--workdir"
        ) {
            idx += 2;
            continue;
        }
        if tok.starts_with('-') {
            idx += 1;
            continue;
        }
        positionals.push(tok);
        idx += 1;
    }

    const WS_ALIASES: &[&str] = &["workspace", "ws", "cs", "dev", "codespace"];

    match positionals.as_slice() {
        ["mcp", ..] => {
            Err("cannot start a nested `cnb mcp` server from inside `cnb_run`".into())
        }
        ["login", ..] if !has_help => Err(
            "interactive login is blocked in `cnb_run`; call the `cnb_login` tool instead".into(),
        ),
        ["auth", "login", ..] if !has_help => Err(
            "interactive `cnb auth login` is blocked in `cnb_run`; call the `cnb_login` tool instead"
                .into(),
        ),
        [ws, "ssh", ..] if WS_ALIASES.contains(ws) && !has_help && !has_ssh_config => Err(
            "interactive `cnb ws ssh` is blocked in `cnb_run`; use `cnb_ws_exec` to run remote commands or pass `--config`".into(),
        ),
        [ws, "ports", "forward", ..] if WS_ALIASES.contains(ws) && !has_help => Err(
            "long-running `cnb ws ports forward` SSH tunnels cannot run inside `cnb_run`; use `cnb ws ports preview` or run port forwarding in a terminal".into(),
        ),
        ["run", "logs", ..] if has_follow && !has_help => Err(
            "streaming `cnb run logs --follow` is blocked in `cnb_run`; omit `-f/--follow` or use `cnb run watch --timeout <SECS>`".into(),
        ),
        [ws, "logs", ..] if WS_ALIASES.contains(ws) && has_follow && !has_help => Err(
            "streaming `cnb ws logs --follow` is blocked in `cnb_run`; omit `-f/--follow` to fetch current stage logs".into(),
        ),
        _ => Ok(()),
    }
}

/// Build CLI arguments for `cnb ws list --json`.
pub(super) fn build_ws_list_args(repo: Option<&str>, status: Option<&str>) -> Vec<String> {
    let mut out = vec!["ws".to_string(), "list".to_string(), "--json".to_string()];
    push_opt_flag(&mut out, "--repo", repo);
    push_opt_flag(&mut out, "--status", status);
    out
}

/// Build CLI arguments for `cnb ws exec`.
pub(super) fn build_ws_exec_args(
    command: &[String],
    repo: Option<&str>,
    branch: Option<&str>,
    sn: Option<&str>,
    sync: Option<bool>,
    auto_start: Option<bool>,
) -> Vec<String> {
    let mut out = vec!["ws".to_string(), "exec".to_string()];
    push_ws_target_args(&mut out, repo, branch, sn);
    if sync == Some(true) {
        out.push("--sync".to_string());
    }
    if auto_start == Some(true) {
        out.push("--auto-start".to_string());
    }
    out.push("--".to_string());
    out.extend(command.iter().cloned());
    out
}

/// Build CLI arguments for `cnb ws sync`.
pub(super) fn build_ws_sync_args(
    repo: Option<&str>,
    branch: Option<&str>,
    sn: Option<&str>,
) -> Vec<String> {
    let mut out = vec!["ws".to_string(), "sync".to_string()];
    push_ws_target_args(&mut out, repo, branch, sn);
    out
}

fn push_ws_target_args(
    out: &mut Vec<String>,
    repo: Option<&str>,
    branch: Option<&str>,
    sn: Option<&str>,
) {
    push_opt_flag(out, "--repo", repo);
    push_opt_flag(out, "--branch", branch);
    push_opt_flag(out, "--sn", sn);
}

fn push_opt_flag(out: &mut Vec<String>, flag: &str, value: Option<&str>) {
    if let Some(val) = super::clean_opt(value) {
        out.push(flag.to_string());
        out.push(val);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_cnb_run_args_blocks_mcp_and_interactive_login() {
        assert!(validate_cnb_run_args(&[]).is_err());
        assert!(validate_cnb_run_args(&["mcp".into()]).is_err());
        assert!(
            validate_cnb_run_args(&["--host".into(), "cnb.cool".into(), "mcp".into()]).is_err()
        );
        assert!(validate_cnb_run_args(&["login".into()]).is_err());
        assert!(validate_cnb_run_args(&["auth".into(), "login".into()]).is_err());
        assert!(
            validate_cnb_run_args(&["-R".into(), "cnb/cli".into(), "auth".into(), "login".into()])
                .is_err()
        );
        // `--help` after `--` or as a flag value must not bypass interactive login blocking
        assert!(
            validate_cnb_run_args(&["auth".into(), "login".into(), "--".into(), "--help".into()])
                .is_err()
        );
        assert!(
            validate_cnb_run_args(&["auth".into(), "login".into(), "-s".into(), "--help".into()])
                .is_err()
        );
        // Infinite tunnel / interactive SSH / streaming log follow are blocked
        assert!(validate_cnb_run_args(&["ws".into(), "ssh".into()]).is_err());
        assert!(validate_cnb_run_args(&["ws".into(), "ssh".into(), "--config".into()]).is_ok());
        assert!(
            validate_cnb_run_args(&["ws".into(), "ports".into(), "forward".into(), "3000".into()])
                .is_err()
        );
        assert!(validate_cnb_run_args(&["run".into(), "logs".into(), "-f".into()]).is_err());
        assert!(validate_cnb_run_args(&["ws".into(), "logs".into(), "--follow".into()]).is_err());
        assert!(validate_cnb_run_args(&["run".into(), "logs".into(), "cnb-1".into()]).is_ok());

        assert!(validate_cnb_run_args(&["auth".into(), "login".into(), "--help".into()]).is_ok());
        assert!(validate_cnb_run_args(&["auth".into(), "status".into()]).is_ok());
        assert!(validate_cnb_run_args(&["pr".into(), "list".into(), "--json".into()]).is_ok());
    }

    #[test]
    fn ws_tool_arg_builders_produce_expected_cli_invocations() {
        assert_eq!(
            build_ws_list_args(Some("cnb/cli"), Some("running")),
            vec![
                "ws", "list", "--json", "--repo", "cnb/cli", "--status", "running"
            ]
        );
        assert_eq!(
            build_ws_exec_args(
                &["cargo".into(), "test".into()],
                Some("cnb/cli"),
                Some("main"),
                Some("cnb-sn-1"),
                Some(true),
                Some(true),
            ),
            vec![
                "ws",
                "exec",
                "--repo",
                "cnb/cli",
                "--branch",
                "main",
                "--sn",
                "cnb-sn-1",
                "--sync",
                "--auto-start",
                "--",
                "cargo",
                "test"
            ]
        );
        assert_eq!(
            build_ws_sync_args(Some("cnb/cli"), Some("dev"), Some("cnb-sn-2")),
            vec![
                "ws", "sync", "--repo", "cnb/cli", "--branch", "dev", "--sn", "cnb-sn-2"
            ]
        );
    }
}
