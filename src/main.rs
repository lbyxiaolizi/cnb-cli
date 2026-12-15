//! `cnb` — a gh-style command line interface for CNB (cnb.cool).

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

use clap::{CommandFactory, FromArgMatches};
use colored::Colorize;

use crate::cli::{Cli, Commands};
use crate::config::Config;
use crate::error::Error;
use crate::output::{Output, use_color};

#[tokio::main]
async fn main() {
    // Parse manually (rather than `Cli::parse`) so the raw ArgMatches survive:
    // `--json` can appear at any subcommand depth and is detected from them.
    let matches = Cli::command().get_matches();
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(e) => e.exit(),
    };

    // `cnb git-credential` is machine-facing: no colour, no hints.
    if let Commands::GitCredential(args) = &cli.command {
        let code = match crate::cmd::git_credential::run(args).await {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("cnb: {e}");
                e.exit_code()
            }
        };
        std::process::exit(code);
    }

    // Completion generation needs no config, network, or credentials.
    if let Commands::Completion(args) = &cli.command {
        let code = match crate::cmd::completion::run(args) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("cnb: {e}");
                e.exit_code()
            }
        };
        std::process::exit(code);
    }
    let code = match run(cli, matches).await {
        Ok(()) => 0,
        Err(e) => {
            report(&e);
            e.exit_code()
        }
    };
    std::process::exit(code);
}

async fn run(cli: Cli, matches: clap::ArgMatches) -> Result<(), Error> {
    let mut cfg = Config::load()?;
    if let Some(host) = cli.host.as_deref().map(str::trim).filter(|h| !h.is_empty()) {
        cfg.host = crate::config::normalize_host(host);
    }
    let color = use_color(&cfg, if cli.no_color { Some(false) } else { None });
    if !color {
        colored::control::set_override(false);
    }

    // `--json` and `--jq` may appear at any subcommand depth; detect them once
    // here so every command renders through the same mode.
    let format = crate::cli::detect_format(&matches);
    let jq = crate::cli::detect_jq(&matches);

    let cwd = std::env::current_dir().map_err(|e| Error::Io {
        message: "could not determine the current directory".into(),
        source: e,
    })?;

    // Commands that must work while logged out.
    let needs_no_auth = match &cli.command {
        Commands::Auth(_) | Commands::Config(_) | Commands::Completion(_) | Commands::Mcp(_) => {
            true
        }
        Commands::Workspace(w) => w.needs_no_auth(),
        _ => false,
    };

    // Cheap commands that need no API client at all.
    if let Commands::Config(args) = &cli.command {
        return crate::cmd::config_cmd::run(args, &cfg).await;
    }
    if let Commands::Mcp(args) = &cli.command {
        return crate::cmd::mcp::run(args, &cfg, cli.debug).await;
    }
    if let Commands::Auth(args) = &cli.command {
        let out = Output::new(format, color, cfg.pager.clone()).with_jq(jq);
        return crate::cmd::auth::run(args, &cfg, &out, cli.debug).await;
    }

    let ctx = crate::context::Context::new(
        cfg.clone(),
        Output::new(format, color, cfg.pager.clone()).with_jq(jq),
        cwd,
        cli.debug,
        cli.repo.clone(),
        !needs_no_auth,
    )
    .await?;

    match &cli.command {
        Commands::Status(args) => crate::cmd::status::run(args, &ctx).await,
        Commands::Workspace(args) => crate::cmd::workspace::run(args, &ctx).await,
        Commands::Repo(args) => crate::cmd::repo::run(args, &ctx).await,
        Commands::Pr(args) => crate::cmd::pr::run(args, &ctx).await,
        Commands::Co(args) => crate::cmd::pr::run_checkout(args, &ctx).await,
        Commands::Issue(args) => crate::cmd::issue::run(args, &ctx).await,
        Commands::Label(args) => crate::cmd::repo::run_label(args, &ctx).await,
        Commands::Release(args) => crate::cmd::release::run(args, &ctx).await,
        Commands::Run(args) => crate::cmd::run::run(args, &ctx).await,
        Commands::Npc(args) => crate::cmd::npc::run(args, &ctx).await,
        Commands::Ai(args) => crate::cmd::ai::run(args, &ctx).await,
        Commands::Org(args) => crate::cmd::org::run(args, &ctx).await,
        Commands::User(args) => crate::cmd::user::run(args, &ctx).await,
        Commands::Search(args) => crate::cmd::search::run(args, &ctx).await,
        Commands::Browse(args) => crate::cmd::browse::run(args, &ctx).await,
        Commands::Api(args) => crate::cmd::api::run(args, &ctx).await,
        Commands::Auth(_) | Commands::Config(_) | Commands::Completion(_) | Commands::Mcp(_) => {
            unreachable!()
        }
        Commands::GitCredential(_) => unreachable!(),
    }
}

/// Print an error with its hint, matching `gh`'s `cnb: message` shape.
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
    if let Error::Api { url: Some(url), .. } = err {
        if std::env::var("CNB_DEBUG").is_ok() {
            eprintln!("{}", format!("request: {url}").dimmed());
        }
    }
}
