//! Output formatting: tables, JSON, `--jq` expressions, `--template`, and paging.
//!
//! Color is enabled only when stdout is a terminal and not disabled via
//! `NO_COLOR`, `CLICOLOR=0`, `--no-color`, or config.

mod jq;
mod json;
mod pager;
mod table;
mod template;

use std::env;
use std::io::{self, IsTerminal};

use comfy_table::presets::UTF8_FULL;
use comfy_table::{ContentArrangement, Table};
use serde::Serialize;

pub use self::jq::eval_jq;
pub use self::json::project_fields;
pub use self::pager::page_text;
pub use self::table::{num_cell, state_cell, state_color, text_cell};
pub use self::template::Template;
use crate::config::Config;
use crate::error::Result;

/// Output mode selected by CLI flags, `CNB_FORMAT`, or `config.yml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Auto,
    Table,
    Tsv,
    Json,
}

/// Terminal and format context built once at startup and threaded through commands.
#[derive(Debug, Clone)]
pub struct Output {
    format: Format,
    color: bool,
    tty: bool,
    pager: Option<String>,
    jq: Option<String>,
}

impl Output {
    pub fn new(format: Format, color: bool, pager: Option<String>) -> Self {
        Self {
            format,
            color,
            tty: io::stdout().is_terminal(),
            pager,
            jq: None,
        }
    }

    pub fn with_jq(mut self, jq: Option<String>) -> Self {
        if jq.is_some() {
            self.format = Format::Json;
        }
        self.jq = jq;
        self
    }

    pub fn is_json(&self) -> bool {
        self.format == Format::Json
    }

    pub fn is_tty(&self) -> bool {
        self.tty
    }

    pub fn color(&self) -> bool {
        self.color
    }

    pub fn pager(&self) -> Option<&str> {
        self.pager.as_deref()
    }

    pub fn jq(&self) -> Option<&str> {
        self.jq.as_deref()
    }

    /// Emit a value as JSON, honoring field selection and `--jq`.
    pub fn json<T: Serialize>(&self, value: &T, fields: &[String]) -> Result<()> {
        let projected = json::project_fields(value, fields)?;
        if let Some(expr) = self.jq() {
            let filtered = jq::eval_jq(expr, &projected)?;
            if !filtered.is_empty() {
                println!("{filtered}");
            }
            return Ok(());
        }
        if self.tty {
            println!("{}", serde_json::to_string_pretty(&projected)?);
        } else {
            println!("{}", serde_json::to_string(&projected)?);
        }
        Ok(())
    }

    /// Render a table or TSV output; no-op in JSON mode.
    pub fn table<F: FnOnce(&mut Table)>(&self, build: F) {
        let render_pretty = match self.format {
            Format::Json => return,
            Format::Table => true,
            Format::Tsv => false,
            Format::Auto => self.tty,
        };
        let mut tbl = Table::new();
        if render_pretty {
            tbl.load_style(UTF8_FULL);
            if self.tty {
                tbl.set_content_arrangement(ContentArrangement::Dynamic);
            }
        }
        build(&mut tbl);
        if render_pretty {
            table::print_pretty(&tbl);
        } else {
            table::print_tsv(&tbl);
        }
    }

    /// Print a plain line in table mode only.
    pub fn line(&self, text: impl AsRef<str>) {
        if !self.is_json() {
            println!("{}", text.as_ref());
        }
    }

    /// Print to stderr regardless of output mode.
    pub fn note(&self, text: impl AsRef<str>) {
        eprintln!("{}", text.as_ref());
    }

    pub fn blank(&self) {
        if !self.is_json() {
            println!();
        }
    }
}

/// Decide whether color should be used, honoring env and config overrides.
pub fn use_color_with(
    cfg: &Config,
    explicit: Option<bool>,
    env_lookup: &dyn Fn(&str) -> Option<String>,
    stdout_is_tty: bool,
) -> bool {
    if let Some(v) = explicit {
        return v;
    }
    if env_lookup("NO_COLOR").is_some_and(|v| !v.is_empty()) {
        return false;
    }
    if env_lookup("CLICOLOR").as_deref() == Some("0") {
        return false;
    }
    if cfg.no_color {
        return false;
    }
    stdout_is_tty
}

/// [`use_color_with`] bound to the current process environment.
pub fn use_color(cfg: &Config, explicit: Option<bool>) -> bool {
    use_color_with(
        cfg,
        explicit,
        &|k| env::var(k).ok(),
        io::stdout().is_terminal(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn use_color_honours_env_and_explicit_choice() {
        let cfg = Config::default();
        let env_lookup = |k: &str| -> Option<String> {
            match k {
                "NO_COLOR" => Some("1".into()),
                "CLICOLOR" => Some("0".into()),
                _ => None,
            }
        };
        assert!(!use_color_with(&cfg, None, &env_lookup, true));

        let clean = |_: &str| None;
        assert!(!use_color_with(&cfg, None, &clean, false));
        assert!(use_color_with(&cfg, None, &clean, true));

        assert!(use_color_with(&cfg, Some(true), &env_lookup, false));
        assert!(!use_color_with(&cfg, Some(false), &clean, true));

        let no_color_cfg = Config {
            no_color: true,
            ..Config::default()
        };
        assert!(!use_color_with(&no_color_cfg, None, &clean, true));
    }
}
