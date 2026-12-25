//! Optional terminal pager invocation.

use std::io::{self, IsTerminal, Write};
use std::process::{Command, Stdio};

use crate::error::Result;
use crate::output::Output;

/// Run the configured pager with `text` on stdin, falling back to plain printing.
pub fn page_text(out: &Output, text: &str) -> Result<()> {
    if !out.is_tty() || !io::stdout().is_terminal() {
        println!("{text}");
        return Ok(());
    }
    let Some(pager) = out.pager().filter(|p| !p.is_empty() && *p != "cat") else {
        println!("{text}");
        return Ok(());
    };
    let child = Command::new("sh")
        .arg("-c")
        .arg(pager)
        .stdin(Stdio::piped())
        .spawn();
    match child {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            let _ = child.wait();
        }
        Err(_) => println!("{text}"),
    }
    Ok(())
}
