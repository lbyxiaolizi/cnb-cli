//! Dual-framing stdio transport supporting NDJSON and LSP `Content-Length:` headers.

use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::error::{Error, Result};

/// Hard ceiling on a single `Content-Length` frame (32 MiB).
const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;

/// Wire framing detected from an incoming JSON-RPC message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Framing {
    /// Newline-delimited JSON (`{...}\n`).
    Ndjson,
    /// `Content-Length: <bytes>\r\n\r\n{...}`.
    ContentLength,
}

/// Read one JSON-RPC message from `reader`, auto-detecting NDJSON vs `Content-Length:` framing.
pub(super) async fn read_framed_message<R: AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<Option<(Framing, String)>> {
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).await? == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if is_header_line(trimmed) {
            let mut content_length = parse_content_length_header(trimmed)?;
            let mut hdr_line = String::new();
            loop {
                hdr_line.clear();
                if reader.read_line(&mut hdr_line).await? == 0 {
                    return Err(Error::Decode {
                        what: "MCP stdio header".into(),
                        message: "unexpected EOF before header terminator".into(),
                    });
                }
                let htrim = hdr_line.trim();
                if htrim.is_empty() {
                    break;
                }
                if let Some(len) = parse_content_length_header(htrim)? {
                    content_length = Some(len);
                }
            }

            let len = content_length.ok_or_else(|| Error::Decode {
                what: "MCP stdio header".into(),
                message: "missing Content-Length header".into(),
            })?;
            if len > MAX_FRAME_BYTES {
                return Err(Error::Decode {
                    what: "MCP stdio frame".into(),
                    message: format!("Content-Length {len} exceeds {MAX_FRAME_BYTES} byte limit"),
                });
            }

            let mut buf = vec![0u8; len];
            reader.read_exact(&mut buf).await?;
            let body = String::from_utf8(buf).map_err(|e| Error::Decode {
                what: "MCP UTF-8 payload".into(),
                message: e.to_string(),
            })?;
            return Ok(Some((Framing::ContentLength, body)));
        }

        return Ok(Some((Framing::Ndjson, trimmed.to_string())));
    }
}

/// Write one JSON-RPC response using the framing detected for the client.
pub(super) async fn write_framed_message<W: AsyncWrite + Unpin>(
    writer: &mut W,
    framing: Framing,
    payload: &Value,
) -> Result<()> {
    let serialized = serde_json::to_string(payload)?;
    match framing {
        Framing::Ndjson => {
            writer.write_all(serialized.as_bytes()).await?;
            writer.write_all(b"\n").await?;
        }
        Framing::ContentLength => {
            let header = format!("Content-Length: {}\r\n\r\n", serialized.len());
            writer.write_all(header.as_bytes()).await?;
            writer.write_all(serialized.as_bytes()).await?;
        }
    }
    writer.flush().await?;
    Ok(())
}

fn split_header(line: &str) -> Option<(&str, &str)> {
    let colon = memchr::memchr(b':', line.as_bytes())?;
    Some((line[..colon].trim(), line[colon + 1..].trim()))
}

fn is_header_line(trimmed: &str) -> bool {
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return false;
    }
    let Some((name, _)) = split_header(trimmed) else {
        return false;
    };
    name.eq_ignore_ascii_case("content-length") || name.eq_ignore_ascii_case("content-type")
}

fn parse_content_length_header(line: &str) -> Result<Option<usize>> {
    let Some((name, val)) = split_header(line) else {
        return Ok(None);
    };
    if !name.eq_ignore_ascii_case("content-length") {
        return Ok(None);
    }
    let len = val.parse::<usize>().map_err(|e| Error::Decode {
        what: "Content-Length header".into(),
        message: format!("invalid length {val:?}: {e}"),
    })?;
    Ok(Some(len))
}
