//! Helpers shared by command implementations.

use std::io::{self, IsTerminal, Read, Write};
use std::process::{self, Command};
use std::{env, fs};

use comfy_table::Cell;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC};
use serde::Serialize;

pub use crate::api::client::truncate;
use crate::auth;
use crate::config::Config;
use crate::error::{Error, Result};
pub use crate::output::page_text;
use crate::output::{self, Output, Template};

const SEGMENT_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

const PATH_SET: &AsciiSet = &SEGMENT_SET.remove(b'/');

// Preserve RFC 3986 pchar characters so npm scopes (`@scope/pkg`) and Maven coordinates (`group:artifact`) reach the API verbatim
const PACKAGE_PATH_SET: &AsciiSet = &PATH_SET
    .remove(b'!')
    .remove(b'$')
    .remove(b'&')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')')
    .remove(b'*')
    .remove(b'+')
    .remove(b',')
    .remove(b';')
    .remove(b'=')
    .remove(b':')
    .remove(b'@');

/// Percent-encode a single URL path segment (encoding `/` and reserved bytes).
pub fn encode_segment(segment: &str) -> String {
    percent_encoding::utf8_percent_encode(segment, SEGMENT_SET).to_string()
}

/// Percent-encode a URL path while preserving `/` segment separators.
pub fn encode_path(path: &str) -> String {
    percent_encoding::utf8_percent_encode(path, PATH_SET).to_string()
}

/// Percent-encode a package path while preserving `/`, `@`, `:`, and RFC 3986 sub-delims.
pub fn encode_package_path(path: &str) -> String {
    percent_encoding::utf8_percent_encode(path, PACKAGE_PATH_SET).to_string()
}

/// Render an optional string as trimmed text or `"-"` when missing or blank.
pub fn dash(value: Option<&str>) -> &str {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("-")
}

/// Owned variant of [`dash`] for APIs or structs needing a `String`.
pub fn dash_owned(value: Option<&str>) -> String {
    dash(value).to_string()
}

/// Render an optional boolean as `"true"`, `"false"`, or `"-"`.
pub fn bool_dash(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "true",
        Some(false) => "false",
        None => "-",
    }
}

/// Render an optional count as a right-aligned table cell (defaulting to `0`).
pub fn count_cell(value: Option<i64>) -> Cell {
    output::num_cell(value.unwrap_or(0))
}

/// Ask before a destructive action unless `yes` is true; returns `Error::Canceled` if declined.
pub fn confirm_destructive(yes: bool, prompt: &str) -> Result<()> {
    if yes {
        return Ok(());
    }
    match confirm(prompt, false)? {
        Some(true) => Ok(()),
        Some(false) | None => Err(Error::Canceled),
    }
}

/// Collapse `--desc` / `--asc` flags into `Some(true)` (desc), `Some(false)` (asc), or `None`.
pub fn sort_desc(desc: bool, asc: bool) -> Option<bool> {
    match (desc, asc) {
        (true, _) => Some(true),
        (false, true) => Some(false),
        (false, false) => None,
    }
}

/// Read a body from the configured editor when `--body` is omitted.
pub fn body_from_editor(cfg: &Config, initial: &str) -> Result<String> {
    let editor = cfg
        .editor
        .clone()
        .filter(|e| !e.trim().is_empty())
        .or_else(|| env::var("EDITOR").ok().filter(|e| !e.trim().is_empty()))
        .or_else(|| env::var("VISUAL").ok().filter(|e| !e.trim().is_empty()))
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "notepad".to_string()
            } else {
                "vi".to_string()
            }
        });

    let path = env::temp_dir().join(format!("cnb-body-{}.md", process::id()));
    fs::write(&path, initial)?;

    // Invoke via shell so values like `EDITOR="code -w"` work
    let status = if cfg!(windows) {
        Command::new("cmd")
            .args(["/C", &editor, &path.display().to_string()])
            .status()?
    } else {
        Command::new("sh")
            .arg("-c")
            .arg(format!(
                "{} {}",
                editor,
                shell_quote(&path.display().to_string())
            ))
            .status()?
    };
    if !status.success() {
        let _ = fs::remove_file(&path);
        return Err(Error::Usage {
            message: format!("editor exited with {status}"),
        });
    }

    let content = fs::read_to_string(&path)?;
    let _ = fs::remove_file(&path);

    let kept: Vec<&str> = content
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect();
    let trimmed = kept.join("\n");
    let trimmed = trimmed.trim();
    if trimmed.is_empty() {
        return Err(Error::Usage {
            message: "aborted: empty message".into(),
        });
    }
    Ok(trimmed.to_string())
}

/// Resolve `--body`, `--body-file`, or interactive editor input into a string.
pub fn resolve_body(
    body: Option<String>,
    body_file: Option<String>,
    cfg: &Config,
    initial: &str,
    interactive: bool,
) -> Result<Option<String>> {
    if let Some(b) = body {
        return Ok(Some(b));
    }
    if let Some(path) = body_file {
        let content = if path == "-" {
            let mut buf = String::new();
            io::stdin().read_to_string(&mut buf)?;
            buf
        } else {
            fs::read_to_string(&path).map_err(|source| Error::Io {
                message: format!("could not read {path}"),
                source,
            })?
        };
        return Ok(Some(content));
    }
    if interactive && io::stdin().is_terminal() && io::stdout().is_terminal() {
        return Ok(Some(body_from_editor(cfg, initial)?));
    }
    Ok(None)
}

/// Read non-empty trimmed text piped on stdin, if any.
pub fn stdin_text() -> Result<Option<String>> {
    if io::stdin().is_terminal() {
        return Ok(None);
    }
    let mut buf = String::new();
    io::stdin().read_to_string(&mut buf)?;
    let trimmed = buf.trim();
    Ok((!trimmed.is_empty()).then(|| trimmed.to_string()))
}

/// Ask a yes/no question on stderr; returns `None` on read error or EOF.
pub fn confirm(prompt: &str, default_yes: bool) -> Result<Option<bool>> {
    if !io::stdin().is_terminal() {
        return Ok(Some(default_yes));
    }
    let suffix = if default_yes { "Y/n" } else { "y/N" };
    eprint!("{prompt} [{suffix}] ");
    io::stderr().flush().ok();
    let mut answer = String::new();
    if io::stdin().read_line(&mut answer).is_err() {
        return Ok(None);
    }
    let answer = answer.trim().to_lowercase();
    if answer.is_empty() {
        return Ok(Some(default_yes));
    }
    Ok(Some(matches!(answer.as_str(), "y" | "yes")))
}

/// Emit `value` honoring `--template`, `--json`/`--jq`, or table rendering.
pub fn emit<T: Serialize>(
    out: &Output,
    value: &T,
    fields: &[String],
    template: Option<&str>,
    render_table: impl FnOnce(),
) -> Result<()> {
    if let Some(tpl) = template {
        let projected = output::project_fields(value, fields)?;
        let rendered = Template::new(tpl)
            .with_color(out.color())
            .render(&projected)?;
        print!("{rendered}");
        if !rendered.ends_with('\n') {
            println!();
        }
        return Ok(());
    }
    if out.is_json() || out.jq().is_some() {
        return out.json(value, fields);
    }
    render_table();
    Ok(())
}

/// POSIX shell-quote a value for shell commands and instructions.
pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Best-effort attempt to open `url` in a browser.
pub fn open_browser(cfg: &Config, url: &str) -> Result<()> {
    auth::open_in_browser(cfg, url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_flag_wins_over_editor() {
        let cfg = Config::default();
        let got = resolve_body(Some("hi".into()), None, &cfg, "", false).unwrap();
        assert_eq!(got.as_deref(), Some("hi"));
    }

    #[test]
    fn body_file_reads_from_disk() {
        let dir = env::temp_dir().join(format!("cnb-test-{}", process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("body.md");
        fs::write(&path, "from file").unwrap();
        let cfg = Config::default();
        let got = resolve_body(None, Some(path.display().to_string()), &cfg, "", false).unwrap();
        assert_eq!(got.as_deref(), Some("from file"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn shell_quote_escapes_single_quotes() {
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
        assert_eq!(shell_quote("plain"), "'plain'");
    }

    #[test]
    fn encoding_helpers_cover_segments_paths_and_packages() {
        assert_eq!(encode_segment("v1.0.0"), "v1.0.0");
        assert_eq!(encode_segment("my asset.tar.gz"), "my%20asset.tar.gz");
        assert_eq!(encode_segment("a/b"), "a%2Fb");
        assert_eq!(encode_segment("100%"), "100%25");
        assert_eq!(encode_path("feat/a b?c#d"), "feat/a%20b%3Fc%23d");
        assert_eq!(encode_package_path("@scope/pkg"), "@scope/pkg");
        assert_eq!(encode_package_path("@scope:pkg?x=1"), "@scope:pkg%3Fx=1");
    }

    #[test]
    fn display_and_flag_helpers_behave_consistently() {
        assert_eq!(dash(None), "-");
        assert_eq!(dash(Some("   ")), "-");
        assert_eq!(dash(Some(" hi ")), "hi");
        assert_eq!(dash_owned(Some("ok")), "ok");
        assert_eq!(bool_dash(Some(true)), "true");
        assert_eq!(bool_dash(Some(false)), "false");
        assert_eq!(bool_dash(None), "-");
        assert_eq!(sort_desc(true, false), Some(true));
        assert_eq!(sort_desc(true, true), Some(true));
        assert_eq!(sort_desc(false, true), Some(false));
        assert_eq!(sort_desc(false, false), None);
    }
}
