//! Output truncation, temp-file spilling, and MCP tool result envelopes.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, io, process};

use serde_json::{Value, json};

use crate::time;

/// Subprocess output truncation threshold (100 KiB).
pub(super) const MAX_INLINE_OUTPUT_BYTES: usize = 100 * 1024;
/// Bytes retained from head and tail when truncating oversized tool outputs.
const TRUNCATE_HEAD_BYTES: usize = 40 * 1024;
const TRUNCATE_TAIL_BYTES: usize = 40 * 1024;

static SPILL_COUNTER: AtomicU64 = AtomicU64::new(1);

pub(super) fn tool_ok(text: impl Into<String>) -> Value {
    tool_result(text, false)
}

pub(super) fn tool_err(text: impl Into<String>) -> Value {
    tool_result(text, true)
}

fn tool_result(text: impl Into<String>, is_error: bool) -> Value {
    json!({
        "content": [
            {
                "type": "text",
                "text": text.into()
            }
        ],
        "isError": is_error
    })
}

/// Truncate outputs larger than `max_bytes` on valid UTF-8 boundaries and save
/// the complete output to a private temporary file under `spill_dir`.
pub(super) fn truncate_large_output(
    text: &str,
    max_bytes: usize,
    spill_dir: &Path,
) -> (String, Option<PathBuf>) {
    let total = text.len();
    if total <= max_bytes {
        return (text.to_string(), None);
    }

    let head_budget = TRUNCATE_HEAD_BYTES.min(max_bytes / 2).max(1);
    let tail_budget = TRUNCATE_TAIL_BYTES.min(max_bytes / 2).max(1);
    let head_end = text.floor_char_boundary(head_budget);
    let tail_start = text.ceil_char_boundary(total.saturating_sub(tail_budget).max(head_end));

    let seq = SPILL_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = format!("cnb-mcp-{}-{}-{seq}.log", process::id(), time::now_secs());
    let spill_path = spill_dir.join(file_name);
    let saved = write_spill_file(&spill_path, text)
        .ok()
        .map(|()| spill_path);

    let omitted = tail_start.saturating_sub(head_end);
    let notice = match &saved {
        Some(path) => format!(
            "\n\n... [{omitted} bytes omitted (total {total} bytes > {}KB limit). Full output saved to: {}] ...\n\n",
            max_bytes / 1024,
            path.display()
        ),
        None => format!(
            "\n\n... [{omitted} bytes omitted (total {total} bytes > {}KB limit)] ...\n\n",
            max_bytes / 1024
        ),
    };

    (
        format!("{}{notice}{}", &text[..head_end], &text[tail_start..]),
        saved,
    )
}

fn write_spill_file(path: &Path, body: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::mcp::test_support::TempDir;

    #[test]
    fn truncate_large_output_respects_utf8_boundaries_and_saves_spill_file() {
        let dir = TempDir::new("cnb-mcp-trunc-test");

        let small = "hello world";
        let (out, saved) = truncate_large_output(small, 1024, dir.path());
        assert_eq!(out, small);
        assert!(saved.is_none());

        // Multi-byte UTF-8 ("云原生开发机" = 18 bytes) repeated past 100KB
        let big = "云原生开发机-workspace-log-line\n".repeat(4500);
        assert!(big.len() > MAX_INLINE_OUTPUT_BYTES);

        let (truncated, spill) = truncate_large_output(&big, MAX_INLINE_OUTPUT_BYTES, dir.path());
        let spill_path = spill.expect("spill file created");
        assert!(spill_path.exists());
        assert!(truncated.contains(&spill_path.display().to_string()));
        assert!(truncated.len() < big.len());
        assert_eq!(fs::read_to_string(&spill_path).unwrap(), big);
    }
}
