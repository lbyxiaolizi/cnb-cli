//! Configuration inspection and mutation commands: `cnb config`.

use std::env;

use clap::{Args, Subcommand};
use serde_json::Value;

use crate::config::{self, Config};
use crate::error::{Error, Result};

#[derive(Debug, Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub command: Option<ConfigCommand>,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Print the value of a given configuration key
    Get(GetArgs),

    /// Update the configuration with a value for a given key
    Set(SetArgs),

    /// Print all configuration values
    List(ListArgs),

    /// Unset a configuration key
    Unset(UnsetArgs),

    /// Print the path to the configuration file
    Path(PathArgs),
}

#[derive(Debug, Args)]
pub struct GetArgs {
    /// Configuration key, e.g. `host` or `editor`
    #[arg(value_name = "KEY")]
    pub key: String,
}

#[derive(Debug, Args)]
pub struct SetArgs {
    #[arg(value_name = "KEY")]
    pub key: String,

    #[arg(value_name = "VALUE")]
    pub value: String,
}

#[derive(Debug, Args)]
pub struct UnsetArgs {
    #[arg(value_name = "KEY")]
    pub key: String,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Show where each value came from
    #[arg(long)]
    pub show_origin: bool,
}

#[derive(Debug, Args)]
pub struct PathArgs {}

const KEYS: &[&str] = &[
    "host",
    "browser",
    "git_protocol",
    "editor",
    "pager",
    "format",
    "no_color",
];

pub async fn run(args: &ConfigArgs, cfg: &Config) -> Result<()> {
    let default = ConfigCommand::List(ListArgs { show_origin: false });
    match args.command.as_ref().unwrap_or(&default) {
        ConfigCommand::Get(a) => get(a, cfg),
        ConfigCommand::Set(a) => set(a, cfg),
        ConfigCommand::List(a) => list(a, cfg),
        ConfigCommand::Unset(a) => unset(a, cfg),
        ConfigCommand::Path(_) => path(),
    }
}

fn get(args: &GetArgs, cfg: &Config) -> Result<()> {
    match lookup(cfg, &args.key)? {
        Some(v) => {
            println!("{v}");
            Ok(())
        }
        None => Err(Error::Usage {
            message: format!("configuration key \"{}\" is not set", args.key),
        }),
    }
}

fn set(args: &SetArgs, _cfg: &Config) -> Result<()> {
    let mut cfg = Config::load_raw()?;
    apply(&mut cfg, &args.key, &args.value)?;
    cfg.save()?;
    println!("Set {} to {}", args.key, args.value);

    Ok(())
}

fn unset(args: &UnsetArgs, _cfg: &Config) -> Result<()> {
    let mut cfg = Config::load_raw()?;
    match args.key.as_str() {
        "host" => cfg.host = config::DEFAULT_HOST.to_string(),
        "browser" | "editor" | "pager" | "format" => clear(&mut cfg, &args.key),
        "git_protocol" => cfg.git_protocol = "https".to_string(),
        "no_color" => cfg.no_color = false,
        other => {
            if cfg.extra.remove(other).is_none() {
                return Err(Error::Usage {
                    message: format!("unknown configuration key \"{other}\""),
                });
            }
        }
    }
    cfg.save()?;
    println!("Unset {}", args.key);

    Ok(())
}

fn list(args: &ListArgs, cfg: &Config) -> Result<()> {
    for key in KEYS {
        let value = lookup(cfg, key)?.unwrap_or_default();
        if args.show_origin {
            println!("{key}={value}\t{}", origin_of(key));
        } else {
            println!("{key}={value}");
        }
    }
    for (key, value) in &cfg.extra {
        if args.show_origin {
            println!("{key}={value}\tconfig");
        } else {
            println!("{key}={value}");
        }
    }

    Ok(())
}

fn path() -> Result<()> {
    println!("{}", config::config_path()?.display());

    Ok(())
}

fn origin_of(key: &str) -> &'static str {
    match key {
        "host"
            if env::var("CNB_HOST")
                .ok()
                .is_some_and(|v| !v.trim().is_empty()) =>
        {
            "env:CNB_HOST"
        }
        "format"
            if env::var("CNB_FORMAT")
                .ok()
                .is_some_and(|v| !v.trim().is_empty()) =>
        {
            "env:CNB_FORMAT"
        }
        _ => "config",
    }
}

fn lookup(cfg: &Config, key: &str) -> Result<Option<String>> {
    let value = match key {
        "host" => Some(cfg.host.clone()),
        "browser" => cfg.browser.clone(),
        "git_protocol" => Some(cfg.git_protocol.clone()),
        "editor" => cfg.editor.clone(),
        "pager" => cfg.pager.clone(),
        "format" => env::var("CNB_FORMAT")
            .ok()
            .map(|v| v.trim().to_ascii_lowercase())
            .filter(|v| !v.is_empty())
            .or_else(|| cfg.format.clone())
            .or_else(|| Some("auto".to_string())),
        "no_color" => Some(cfg.no_color.to_string()),
        other => cfg.extra.get(other).map(json_value_to_string),
    };
    match value {
        Some(v) => Ok(Some(v)),
        None => {
            if !KEYS.contains(&key) && !cfg.extra.contains_key(key) {
                return Err(Error::Usage {
                    message: format!(
                        "unknown configuration key \"{key}\" (known keys: {})",
                        KEYS.join(", ")
                    ),
                });
            }
            Ok(None)
        }
    }
}

fn apply(cfg: &mut Config, key: &str, value: &str) -> Result<()> {
    match key {
        "host" => {
            let norm = config::normalize_host(value);
            if norm.is_empty() {
                return Err(Error::Usage {
                    message: format!("invalid host \"{value}\": host cannot be empty"),
                });
            }
            cfg.host = norm;
        }
        "browser" => cfg.browser = Some(value.to_string()),
        "git_protocol" => {
            if value != "https" {
                return Err(Error::Usage {
                    message: format!("invalid git_protocol \"{value}\": CNB only supports https"),
                });
            }
            cfg.git_protocol = value.to_string();
        }
        "editor" => cfg.editor = Some(value.to_string()),
        "pager" => cfg.pager = Some(value.to_string()),
        "format" => {
            let parsed = config::parse_output_format(value)?;
            cfg.format = Some(match parsed {
                crate::output::Format::Auto => "auto".to_string(),
                crate::output::Format::Table => "table".to_string(),
                crate::output::Format::Tsv => "tsv".to_string(),
                crate::output::Format::Json => "json".to_string(),
            });
        }
        "no_color" => {
            cfg.no_color = parse_bool(value)?;
        }
        other => {
            cfg.extra
                .insert(other.to_string(), Value::String(value.to_string()));
        }
    }

    Ok(())
}

fn clear(cfg: &mut Config, key: &str) {
    match key {
        "browser" => cfg.browser = None,
        "editor" => cfg.editor = None,
        "pager" => cfg.pager = None,
        "format" => cfg.format = None,
        _ => {}
    }
}

fn parse_bool(value: &str) -> Result<bool> {
    match value.to_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        other => Err(Error::Usage {
            message: format!("invalid boolean \"{other}\": expected true or false"),
        }),
    }
}

fn json_value_to_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config() -> Config {
        Config {
            host: "cnb.cool".into(),
            editor: Some("vim".into()),
            ..Config::default()
        }
    }

    #[test]
    fn get_returns_known_keys_and_rejects_unknown() {
        let cfg = test_config();
        assert_eq!(lookup(&cfg, "host").unwrap().as_deref(), Some("cnb.cool"));
        assert_eq!(lookup(&cfg, "editor").unwrap().as_deref(), Some("vim"));
        assert_eq!(lookup(&cfg, "browser").unwrap(), None);
        assert!(matches!(lookup(&cfg, "nope"), Err(Error::Usage { .. })));
    }

    #[test]
    fn set_validates_git_protocol_and_booleans() {
        let mut c = test_config();
        assert!(apply(&mut c, "git_protocol", "https").is_ok());
        assert!(apply(&mut c, "git_protocol", "ssh").is_err());

        apply(&mut c, "no_color", "true").unwrap();
        assert!(c.no_color);
        apply(&mut c, "no_color", "off").unwrap();
        assert!(!c.no_color);
        assert!(apply(&mut c, "no_color", "maybe").is_err());

        apply(&mut c, "host", "https://api.cnb.example.com:8443/").unwrap();
        assert_eq!(c.host, "cnb.example.com:8443");
        assert!(apply(&mut c, "host", "   ").is_err());

        apply(&mut c, "format", "JSON").unwrap();
        assert_eq!(c.format.as_deref(), Some("json"));
        apply(&mut c, "format", "tsv").unwrap();
        assert_eq!(c.format.as_deref(), Some("tsv"));
        apply(&mut c, "format", "auto").unwrap();
        assert_eq!(c.format.as_deref(), Some("auto"));
        apply(&mut c, "format", "table").unwrap();
        assert_eq!(c.format.as_deref(), Some("table"));
        assert!(apply(&mut c, "format", "yaml").is_err());
    }

    #[test]
    fn parse_bool_accepts_common_spellings() {
        for t in ["true", "1", "YES", "on"] {
            assert!(parse_bool(t).unwrap());
        }
        for f in ["false", "0", "no", "OFF"] {
            assert!(!parse_bool(f).unwrap());
        }
    }
}
