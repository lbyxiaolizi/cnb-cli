//! Lightweight interactive terminal prompts.
//!
//! When connected to an interactive terminal (`stdin` and `stderr` are TTYs),
//! commands can let the user pick from a list (e.g. choosing a running
//! workspace or merge request) rather than failing on an omitted argument.
//! In pipelines and scripts (non-TTY), prompts never block and return a clear
//! `Error::Usage`.

use std::io::{IsTerminal, Write};

use crate::error::{Error, Result};

/// True when both stdin and stderr are attached to an interactive terminal.
pub fn is_interactive() -> bool {
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

/// Ask the user to select one item from `items`, returning its 0-based index.
///
/// Accepts either a 1-based number (`1`..=`N`), empty input (selects `1`), or
/// a case-insensitive substring that uniquely matches one item.
pub fn select_one(title: &str, items: &[String]) -> Result<usize> {
    if items.is_empty() {
        return Err(Error::Usage {
            message: format!("nothing available to select for {title}"),
        });
    }
    if items.len() == 1 {
        return Ok(0);
    }
    if !is_interactive() {
        return Err(Error::Usage {
            message: format!(
                "ambiguous selection ({} candidates for {title}); pass an explicit identifier in non-interactive mode",
                items.len()
            ),
        });
    }

    eprintln!("{title}:");
    for (idx, label) in items.iter().enumerate() {
        eprintln!("  [{}] {label}", idx + 1);
    }
    eprint!("Select [1-{}] (default 1, or type filter): ", items.len());
    std::io::stderr().flush().ok();

    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| Error::Io {
            message: "could not read selection from terminal".into(),
            source: e,
        })?;
    resolve_selection(&line, items)
}

/// Pure selection parser, separated for unit testing.
pub fn resolve_selection(input: &str, items: &[String]) -> Result<usize> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }
    if let Ok(n) = trimmed.parse::<usize>() {
        if (1..=items.len()).contains(&n) {
            return Ok(n - 1);
        }
        return Err(Error::Usage {
            message: format!("selection {n} is out of range (1..={})", items.len()),
        });
    }
    let needle = trimmed.to_lowercase();
    let matches: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.to_lowercase().contains(&needle))
        .map(|(i, _)| i)
        .collect();
    match matches.as_slice() {
        [only] => Ok(*only),
        [] => Err(Error::Usage {
            message: format!("no option matched \"{trimmed}\""),
        }),
        many => Err(Error::Usage {
            message: format!(
                "filter \"{trimmed}\" matched {} options; enter a number instead",
                many.len()
            ),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_accepts_default_numbers_and_unique_substrings() {
        let items = vec![
            "cnb-aaa · owner/api (main)".to_string(),
            "cnb-bbb · owner/web (feat/ui)".to_string(),
        ];
        assert_eq!(resolve_selection("", &items).unwrap(), 0);
        assert_eq!(resolve_selection("2\n", &items).unwrap(), 1);
        assert_eq!(resolve_selection("feat/ui", &items).unwrap(), 1);
        assert!(resolve_selection("9", &items).is_err());
        assert!(resolve_selection("owner/", &items).is_err());
        assert!(resolve_selection("nonexistent", &items).is_err());
    }
}
