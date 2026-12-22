//! MCP tool schemas, subprocess execution, and `cnb_run` / workspace argument builders.

use std::env;
use std::path::Path;
use std::process::Stdio;

use serde_json::{Value, json};
use tokio::process::Command;

use super::{guide, output};
use crate::auth::Auth;
use crate::config::Config;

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
            "description": "Execute any `cnb` CLI command directly without a shell (e.g. `[\"pr\", \"list\", \"--json\"]`, `[\"issue\", \"create\", \"-t\", \"Title\", \"-b\", \"Body\"]`, `[\"run\", \"list\", \"--json\"]`). Blocks recursive `mcp` and interactive `auth login`. Outputs >100KB are cleanly truncated with the full log saved to a temp file.",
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

pub(super) async fn execute_cnb_subprocess(
    args: &[String],
    work_dir: &Path,
    target_cfg: &Config,
    debug: bool,
    pre_refresh_token: bool,
) -> Value {
    if pre_refresh_token {
        let _ = Auth::new(target_cfg.clone(), debug).resolve_fresh().await;
    }

    let exe = match env::current_exe() {
        Ok(p) => p,
        Err(e) => return output::tool_err(format!("could not locate current cnb executable: {e}")),
    };

    let mut full_args = Vec::with_capacity(args.len() + 2);
    let has_host_flag = args
        .iter()
        .any(|a| a == "--host" || a.starts_with("--host="));
    if !has_host_flag && !target_cfg.host.is_empty() {
        full_args.push("--host".to_string());
        full_args.push(target_cfg.host.clone());
    }
    full_args.extend(args.iter().cloned());

    let mut cmd = Command::new(&exe);
    cmd.args(&full_args)
        .current_dir(work_dir)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let proc_out = match cmd.output().await {
        Ok(o) => o,
        Err(e) => return output::tool_err(format!("failed to execute cnb subprocess: {e}")),
    };

    let stdout = String::from_utf8_lossy(&proc_out.stdout);
    let stderr = String::from_utf8_lossy(&proc_out.stderr);
    let combined = match (stdout.trim().is_empty(), stderr.trim().is_empty()) {
        (false, true) => stdout.trim_end().to_string(),
        (true, false) => stderr.trim_end().to_string(),
        (false, false) => format!("{}\n{}", stdout.trim_end(), stderr.trim_end()),
        (true, true) => "(no output)".to_string(),
    };

    let spill_dir = env::temp_dir().join("cnb-mcp");
    let (rendered, _) =
        output::truncate_large_output(&combined, output::MAX_INLINE_OUTPUT_BYTES, &spill_dir);

    if proc_out.status.success() {
        output::tool_ok(rendered)
    } else {
        let code = proc_out.status.code().unwrap_or(1);
        output::tool_err(format!("{rendered}\n\n[exit code {code}]"))
    }
}

/// Reject recursive `mcp` invocation and interactive `auth login` inside `cnb_run`.
pub(super) fn validate_cnb_run_args(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        return Err(
            "`args` cannot be empty; pass [\"--help\"] to inspect available subcommands".into(),
        );
    }

    let has_help = args.iter().any(|a| a == "--help" || a == "-h");
    let mut positionals = Vec::new();
    let mut idx = 0usize;
    while idx < args.len() {
        let tok = args[idx].as_str();
        if tok == "--" {
            break;
        }
        if matches!(tok, "-R" | "--repo" | "--host") {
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
