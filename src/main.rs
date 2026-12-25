//! `cnb` — a gh-style command line interface for CNB (cnb.cool).

#![forbid(unsafe_code)]

mod api;
mod auth;
mod cli;
mod cmd;
mod config;
mod context;
mod error;
mod output;
mod prompt;
mod repo;
mod time;

use std::ffi::OsString;
use std::{env, process};

use clap::{ArgMatches, CommandFactory, FromArgMatches};
use colored::Colorize;

use crate::cli::{Cli, Commands};
use crate::cmd::{
    ai, api as api_cmd, auth as auth_cmd, browse, completion, config_cmd, git_credential, issue,
    mcp, npc, org, pr, release, repo as repo_cmd, run as run_cmd, search, status, user, workspace,
};
use crate::config::Config;
use crate::context::Context;
use crate::error::Error;
use crate::output::Output;

#[tokio::main]
async fn main() {
    // Parse raw ArgMatches first so `--json` and `--jq` remain visible at any subcommand depth
    let normalized_args = normalize_json_args(env::args_os());
    let matches = Cli::command().get_matches_from(normalized_args);
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(err) => err.exit(),
    };
    let debug = cli.debug;

    // `cnb git-credential` is machine-facing: no color, no hints
    if let Commands::GitCredential(args) = &cli.command {
        let code = match git_credential::run(args).await {
            Ok(()) => 0,
            Err(err) => {
                eprintln!("cnb: {err}");
                err.exit_code()
            }
        };
        process::exit(code);
    }

    if let Commands::Completion(args) = &cli.command {
        let code = match completion::run(args) {
            Ok(()) => 0,
            Err(err) => {
                eprintln!("cnb: {err}");
                err.exit_code()
            }
        };
        process::exit(code);
    }

    let code = match run(cli, matches).await {
        Ok(()) => 0,
        Err(err) => {
            report(&err, debug);
            err.exit_code()
        }
    };
    process::exit(code);
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_valid_json_field_list(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    trimmed.split(',').all(|item| {
        let item = item.trim();
        let path = item.strip_prefix('-').unwrap_or(item);
        !path.is_empty() && path.split('.').all(is_ident)
    })
}

fn normalize_json_args<I, T>(raw_args: I) -> Vec<OsString>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let args: Vec<OsString> = raw_args.into_iter().map(Into::into).collect();
    let mut out = Vec::with_capacity(args.len());
    let mut idx = 0;
    let mut after_double_dash = false;
    while idx < args.len() {
        let current = &args[idx];
        if !after_double_dash && current == "--" {
            after_double_dash = true;
            out.push(current.clone());
            idx += 1;
            continue;
        }
        if !after_double_dash
            && current == "--json"
            && let Some(next) = args.get(idx + 1).and_then(|s| s.to_str())
            && !next.starts_with('-')
            && !is_valid_json_field_list(next)
        {
            out.push(OsString::from("--json="));
            idx += 1;
            continue;
        }
        out.push(current.clone());
        idx += 1;
    }
    out
}

async fn run(cli: Cli, matches: ArgMatches) -> Result<(), Error> {
    let mut cfg = Config::load()?;
    if let Some(host) = cli.host.as_deref().map(str::trim).filter(|h| !h.is_empty()) {
        cfg.host = config::normalize_host(host);
    }
    let color = output::use_color(&cfg, if cli.no_color { Some(false) } else { None });
    if !color {
        colored::control::set_override(false);
    }

    if let Commands::Config(args) = &cli.command {
        return config_cmd::run(args, &cfg).await;
    }
    if let Commands::Mcp(args) = &cli.command {
        return mcp::run_with_context(
            args,
            &cfg,
            cli.repo.as_deref(),
            cli.host.is_some(),
            cli.debug,
        )
        .await;
    }

    let format = cli::resolve_format(&matches, &cfg, env::var("CNB_FORMAT").ok().as_deref())?;
    let jq = cli::detect_jq(&matches);

    let cwd = env::current_dir().map_err(|source| Error::Io {
        message: "could not determine the current directory".into(),
        source,
    })?;

    let needs_no_auth = match &cli.command {
        Commands::Auth(_) | Commands::Config(_) | Commands::Completion(_) | Commands::Mcp(_) => {
            true
        }
        Commands::Workspace(w) => w.needs_no_auth(),
        _ => false,
    };

    if let Commands::Auth(args) = &cli.command {
        let out = Output::new(format, color, cfg.pager.clone()).with_jq(jq);
        return auth_cmd::run(args, &cfg, &out, cli.debug).await;
    }

    let ctx = Context::new(
        cfg.clone(),
        Output::new(format, color, cfg.pager.clone()).with_jq(jq),
        cwd,
        cli.debug,
        cli.repo.clone(),
        !needs_no_auth,
    )
    .await?;

    match &cli.command {
        Commands::Status(args) => status::run(args, &ctx).await,
        Commands::Workspace(args) => workspace::run(args, &ctx).await,
        Commands::Repo(args) => repo_cmd::run(args, &ctx).await,
        Commands::Pr(args) => pr::run(args, &ctx).await,
        Commands::Co(args) => pr::run_checkout(args, &ctx).await,
        Commands::Issue(args) => issue::run(args, &ctx).await,
        Commands::Label(args) => repo_cmd::run_label(args, &ctx).await,
        Commands::Release(args) => release::run(args, &ctx).await,
        Commands::Run(args) => run_cmd::run(args, &ctx).await,
        Commands::Npc(args) => npc::run(args, &ctx).await,
        Commands::Ai(args) => ai::run(args, &ctx).await,
        Commands::Org(args) => org::run(args, &ctx).await,
        Commands::User(args) => user::run(args, &ctx).await,
        Commands::Search(args) => search::run(args, &ctx).await,
        Commands::Browse(args) => browse::run(args, &ctx).await,
        Commands::Api(args) => api_cmd::run(args, &ctx).await,
        Commands::Auth(_)
        | Commands::Config(_)
        | Commands::Completion(_)
        | Commands::Mcp(_)
        | Commands::GitCredential(_) => unreachable!(),
    }
}

fn report(err: &Error, debug: bool) {
    match err {
        Error::Usage { message } => eprintln!("{} {}", "cnb:".red().bold(), message),
        other => {
            eprintln!("{} {}", "cnb:".red().bold(), other);
            if let Some(hint) = other.hint() {
                eprintln!("{}", hint.dimmed());
            }
        }
    }
    if let Error::Api { url: Some(url), .. } = err
        && (debug || env::var("CNB_DEBUG").is_ok())
    {
        eprintln!("{}", format!("request: {url}").dimmed());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_field_list_validator_distinguishes_fields_from_positional_targets() {
        assert!(is_valid_json_field_list("number,title"));
        assert!(is_valid_json_field_list("author.username,-body"));
        assert!(is_valid_json_field_list("created_at"));

        assert!(!is_valid_json_field_list("42"));
        assert!(!is_valid_json_field_list("#42"));
        assert!(!is_valid_json_field_list("v0.1.0"));
        assert!(!is_valid_json_field_list("cnb-1qa-123"));
        assert!(!is_valid_json_field_list("/user"));
        assert!(!is_valid_json_field_list("owner/repo"));
        assert!(!is_valid_json_field_list(""));
        assert!(!is_valid_json_field_list("number,"));
    }

    #[test]
    fn normalize_json_args_preserves_positional_targets_and_explicit_fields() {
        for raw in [
            vec!["cnb", "pr", "view", "--json", "42"],
            vec!["cnb", "release", "view", "--json", "v0.1.0"],
            vec!["cnb", "run", "view", "--json", "cnb-1qa-123"],
            vec!["cnb", "api", "--json", "/user"],
            vec!["cnb", "repo", "view", "--json", "owner/repo"],
        ] {
            let norm = normalize_json_args(raw.clone());
            assert_eq!(norm[norm.len() - 2], OsString::from("--json="));
            let matches = Cli::command().try_get_matches_from(norm).unwrap();
            assert_eq!(
                cli::resolve_format(&matches, &Config::default(), None).unwrap(),
                output::Format::Json,
                "for {raw:?}"
            );
            let parsed = Cli::from_arg_matches(&matches).unwrap();
            if let Commands::Api(a) = parsed.command {
                assert_eq!(a.endpoint, "/user");
            }
        }

        let with_fields =
            normalize_json_args(["cnb", "pr", "view", "--json", "number,title", "42"]);
        assert_eq!(with_fields[3], OsString::from("--json"));
        assert_eq!(with_fields[4], OsString::from("number,title"));
        let matches = Cli::command().try_get_matches_from(with_fields).unwrap();
        assert_eq!(
            cli::resolve_format(&matches, &Config::default(), None).unwrap(),
            output::Format::Json
        );

        let after_dd = normalize_json_args(["cnb", "ws", "exec", "--", "tool", "--json", "42"]);
        assert_eq!(after_dd[5], OsString::from("--json"));
    }
}
