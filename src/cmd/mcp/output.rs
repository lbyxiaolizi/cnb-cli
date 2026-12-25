//! Output truncation, private temp-file spilling, and MCP tool result envelopes.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{env, process};

use serde_json::{Value, json};

use crate::{config, time};

/// Subprocess output truncation threshold (100 KiB).
pub(super) const MAX_INLINE_OUTPUT_BYTES: usize = 100 * 1024;
/// Bytes retained from head and tail when truncating oversized tool outputs.
const TRUNCATE_HEAD_BYTES: usize = 40 * 1024;
const TRUNCATE_TAIL_BYTES: usize = 40 * 1024;

static SPILL_COUNTER: AtomicU64 = AtomicU64::new(1);
static SESSION_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Session-scoped private spill directory (`0700`) cleaned up automatically when the MCP server drops.
#[derive(Debug)]
pub(super) struct SessionSpillDir {
    dir: PathBuf,
}

impl SessionSpillDir {
    pub(super) fn new() -> Self {
        let base = config::config_dir()
            .unwrap_or_else(|_| env::temp_dir().join(format!("cnb-mcp-{}", process::id())))
            .join("mcp-logs");
        let seq = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("session-{}-{seq}", process::id()));
        let _ = ensure_private_dir(&base);
        let _ = ensure_private_dir(&dir);
        Self { dir }
    }

    pub(super) fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for SessionSpillDir {
    fn drop(&mut self) {
        if self.dir.exists() {
            let _ = fs::remove_dir_all(&self.dir);
        }
        if let Some(parent) = self.dir.parent() {
            // Best-effort removal when no sibling sessions remain
            let _ = fs::remove_dir(parent);
        }
    }
}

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
/// the complete output to a private (`0600`) temporary file under `spill_dir`.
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
    let saved = write_private_file(&spill_path, text)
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

/// Ensure `dir` exists as a non-symlink directory with `0700` permissions on Unix.
pub(super) fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    if !dir.exists() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true).mode(0o700);
            builder.create(dir)?;
        }
        #[cfg(not(unix))]
        {
            fs::create_dir_all(dir)?;
        }
    }
    let meta = fs::symlink_metadata(dir)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("refusing non-directory or symlink path {}", dir.display()),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Atomically create/replace `path` using a sibling temp file opened directly with `0600` mode.
pub(super) fn write_private_file(path: &Path, body: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    let base_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("mcp-tmp");
    let seq = SPILL_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = path.with_file_name(format!(".{base_name}.{}.{seq}.tmp", process::id()));

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let mut file = opts.open(&tmp_path)?;
    if let Err(err) = file.write_all(body.as_bytes()).and_then(|()| file.flush()) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    drop(file);

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::mcp::test_support::TempDir;

    #[test]
    fn truncate_large_output_respects_utf8_boundaries_and_saves_private_spill_file() {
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

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file_mode = fs::metadata(&spill_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(file_mode, 0o600);
            let dir_mode = fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
        }
    }

    #[test]
    fn session_spill_dir_cleans_up_on_drop() {
        let base = TempDir::new("cnb-mcp-session-drop");
        let session_path = base.path().join("session-1");
        ensure_private_dir(&session_path).unwrap();
        let session = SessionSpillDir {
            dir: session_path.clone(),
        };
        write_private_file(&session.path().join("out.log"), "secret").unwrap();
        assert!(session_path.exists());
        drop(session);
        assert!(!session_path.exists());
    }
}
