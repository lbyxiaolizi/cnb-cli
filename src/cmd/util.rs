//! Helpers shared by command implementations.

use std::io::{IsTerminal, Read, Write};
use std::process::Stdio;

use crate::error::{Error, Result};
use crate::output::{Output, Template};

/// Read a body from an editor when the user did not pass `--body`.
pub fn body_from_editor(cfg: &crate::config::Config, initial: &str) -> Result<String> {
    let editor = cfg
        .editor
        .clone()
        .filter(|e| !e.trim().is_empty())
        .or_else(|| {
            std::env::var("EDITOR")
                .ok()
                .filter(|e| !e.trim().is_empty())
        })
        .or_else(|| {
            std::env::var("VISUAL")
                .ok()
                .filter(|e| !e.trim().is_empty())
        })
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "notepad".to_string()
            } else {
                "vi".to_string()
            }
        });

    let path = std::env::temp_dir().join(format!("cnb-body-{}.md", std::process::id()));
    std::fs::write(&path, initial)?;

    // Editors are invoked through the shell so `EDITOR="code -w"` works.
    let status = if cfg!(windows) {
        std::process::Command::new("cmd")
            .args(["/C", &editor, &path.display().to_string()])
            .status()?
    } else {
        std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("{} '{}'", editor, path.display()))
            .status()?
    };
    if !status.success() {
        let _ = std::fs::remove_file(&path);
        return Err(Error::Usage {
            message: format!("editor exited with {status}"),
        });
    }

    let mut content = std::fs::read_to_string(&path)?;
    let _ = std::fs::remove_file(&path);

    // Strip comment lines and surrounding blank space, as `git commit` does.
    let kept: Vec<&str> = content
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect();
    content = kept.join("\n");
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Err(Error::Usage {
            message: "aborted: empty message".into(),
        });
    }
    Ok(trimmed.to_string())
}

/// Resolve `--body` / `--body-file` / stdin into a single string.
pub fn resolve_body(
    body: Option<String>,
    body_file: Option<String>,
    cfg: &crate::config::Config,
    initial: &str,
    interactive: bool,
) -> Result<Option<String>> {
    if let Some(b) = body {
        return Ok(Some(b));
    }
    if let Some(path) = body_file {
        let content = if path == "-" {
            let mut buf = String::new();
            std::io::stdin().read_to_string(&mut buf)?;
            buf
        } else {
            std::fs::read_to_string(&path).map_err(|e| Error::Io {
                message: format!("could not read {path}"),
                source: e,
            })?
        };
        return Ok(Some(content));
    }
    if interactive && std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        return Ok(Some(body_from_editor(cfg, initial)?));
    }
    Ok(None)
}

/// Read text piped on stdin, if any.
pub fn stdin_text() -> Result<Option<String>> {
    if std::io::stdin().is_terminal() {
        return Ok(None);
    }
    let mut buf = String::new();
    std::io::stdin().read_to_string(&mut buf)?;
    let trimmed = buf.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_string()))
    }
}

/// Ask a yes/no question on stderr; returns `None` on EOF.
pub fn confirm(prompt: &str, default_yes: bool) -> Result<Option<bool>> {
    if !std::io::stdin().is_terminal() {
        return Ok(Some(default_yes));
    }
    let suffix = if default_yes { "Y/n" } else { "y/N" };
    eprint!("{prompt} [{suffix}] ");
    std::io::stderr().flush().ok();
    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_err() {
        return Ok(None);
    }
    let answer = answer.trim().to_lowercase();
    if answer.is_empty() {
        return Ok(Some(default_yes));
    }
    Ok(Some(matches!(answer.as_str(), "y" | "yes")))
}

/// Emit `value` honouring `--json`, `--jq`, `--template`, or table rendering.
pub fn emit<T: serde::Serialize>(
    out: &Output,
    value: &T,
    fields: &[String],
    template: Option<&str>,
    render_table: impl FnOnce(),
) -> Result<()> {
    if let Some(tpl) = template {
        let projected = crate::output::project_fields(value, fields)?;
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

/// Shell-single-quote a value for `git config` instructions.
pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Best-effort attempt to open `url` in a browser.
pub fn open_browser(cfg: &crate::config::Config, url: &str) -> Result<()> {
    crate::auth::open_in_browser(cfg, url)
}

/// Run a pager with `text` on stdin, falling back to plain printing.
pub fn page_text(out: &Output, text: &str) -> Result<()> {
    let Some(pager) = out.pager().map(|p| p.to_string()) else {
        println!("{text}");
        return Ok(());
    };
    if pager.is_empty() || pager == "cat" {
        println!("{text}");
        return Ok(());
    }
    let child = std::process::Command::new("sh")
        .arg("-c")
        .arg(&pager)
        .stdin(Stdio::piped())
        .spawn();
    match child {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            let _ = child.wait();
            Ok(())
        }
        Err(_) => {
            println!("{text}");
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_flag_wins_over_editor() {
        let cfg = crate::config::Config::default();
        let got = resolve_body(Some("hi".into()), None, &cfg, "", false).unwrap();
        assert_eq!(got.as_deref(), Some("hi"));
    }

    #[test]
    fn body_file_reads_from_disk() {
        let dir = std::env::temp_dir().join(format!("cnb-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("body.md");
        std::fs::write(&path, "from file").unwrap();
        let cfg = crate::config::Config::default();
        let got = resolve_body(None, Some(path.display().to_string()), &cfg, "", false).unwrap();
        assert_eq!(got.as_deref(), Some("from file"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shell_quote_escapes_single_quotes() {
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
        assert_eq!(shell_quote("plain"), "'plain'");
    }
}
