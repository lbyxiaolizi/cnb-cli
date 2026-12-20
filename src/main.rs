//! `cnb` — a gh-style command line interface for CNB (cnb.cool).

#![forbid(unsafe_code)]
#![feature(
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints
)]
#![warn(
    must_not_suspend,
    non_exhaustive_omitted_patterns,
    implicit_provenance_casts
)]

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
    let matches = Cli::command().get_matches();
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(err) => err.exit(),
    };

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
            report(&err);
            err.exit_code()
        }
    };
    process::exit(code);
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

    if let Commands::Config(args) = &cli.command {
        return config_cmd::run(args, &cfg).await;
    }
    if let Commands::Mcp(args) = &cli.command {
        return mcp::run(args, &cfg, cli.debug).await;
    }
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

fn report(err: &Error) {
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
        && env::var("CNB_DEBUG").is_ok()
    {
        eprintln!("{}", format!("request: {url}").dimmed());
    }
}
