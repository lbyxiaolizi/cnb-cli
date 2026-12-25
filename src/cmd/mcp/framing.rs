//! Dual-framing stdio transport supporting NDJSON and LSP `Content-Length:` headers.

use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::error::{Error, Result};

/// Hard ceiling on a single `Content-Length` or NDJSON frame (32 MiB).
const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;
/// Hard ceiling on an individual HTTP-style header line (8 KiB).
const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;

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
    read_framed_message_with_limit(reader, MAX_FRAME_BYTES).await
}

async fn read_framed_message_with_limit<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_frame_bytes: usize,
) -> Result<Option<(Framing, String)>> {
    loop {
        let Some(line) = read_bounded_line(reader, max_frame_bytes, "MCP stdio frame").await?
        else {
            return Ok(None);
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if is_header_line(trimmed) {
            if line.len() > MAX_HEADER_LINE_BYTES {
                return Err(Error::Decode {
                    what: "MCP stdio header".into(),
                    message: format!("header line exceeds {MAX_HEADER_LINE_BYTES} byte limit"),
                });
            }
            let mut content_length = parse_content_length_header(trimmed)?;
            loop {
                let Some(hdr_line) =
                    read_bounded_line(reader, MAX_HEADER_LINE_BYTES, "MCP stdio header").await?
                else {
                    return Err(Error::Decode {
                        what: "MCP stdio header".into(),
                        message: "unexpected EOF before header terminator".into(),
                    });
                };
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
            if len > max_frame_bytes {
                return Err(Error::Decode {
                    what: "MCP stdio frame".into(),
                    message: format!("Content-Length {len} exceeds {max_frame_bytes} byte limit"),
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

/// Read up to `\n` (or EOF) while enforcing an upper byte limit before allocating unboundedly.
async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
    what: &'static str,
) -> Result<Option<String>> {
    let mut raw = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if raw.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(nl_pos) = memchr::memchr(b'\n', available) {
            let take = nl_pos + 1;
            if raw.len().saturating_add(take) > max_bytes.saturating_add(2) {
                return Err(Error::Decode {
                    what: what.into(),
                    message: format!("line exceeds {max_bytes} byte limit"),
                });
            }
            raw.extend_from_slice(&available[..take]);
            reader.consume(take);
            break;
        }
        let len = available.len();
        if raw.len().saturating_add(len) > max_bytes.saturating_add(2) {
            return Err(Error::Decode {
                what: what.into(),
                message: format!("line exceeds {max_bytes} byte limit"),
            });
        }
        raw.extend_from_slice(available);
        reader.consume(len);
    }

    String::from_utf8(raw).map(Some).map_err(|e| Error::Decode {
        what: "MCP UTF-8 payload".into(),
        message: e.to_string(),
    })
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
    let raw_name = &line[..colon];
    // RFC-822 field names contain no leading/trailing whitespace before `:`
    if raw_name.is_empty() || raw_name != raw_name.trim() {
        return None;
    }
    Some((raw_name, line[colon + 1..].trim()))
}

fn is_header_line(trimmed: &str) -> bool {
    if trimmed.starts_with('{') || trimmed.starts_with('[') || trimmed.starts_with('"') {
        return false;
    }
    let Some((name, _)) = split_header(trimmed) else {
        return false;
    };
    name.bytes().any(|b| b.is_ascii_alphabetic())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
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

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use tokio::io::BufReader;

    use super::*;

    #[tokio::test]
    async fn framing_accepts_arbitrary_leading_rfc822_headers_before_content_length() {
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let wire = format!(
            "X-Request-Id: req-42\r\nAccept: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let mut reader = BufReader::new(Cursor::new(wire.into_bytes()));
        let (framing, payload) = read_framed_message(&mut reader)
            .await
            .unwrap()
            .expect("one message");
        assert_eq!(framing, Framing::ContentLength);
        assert_eq!(payload, body);
    }

    #[tokio::test]
    async fn framing_enforces_max_bytes_on_ndjson_lines_and_keeps_malformed_json_in_ndjson() {
        let oversized = format!("{{\"pad\":\"{}\"}}\n", "x".repeat(256));
        let mut reader = BufReader::new(Cursor::new(oversized.into_bytes()));
        let err = read_framed_message_with_limit(&mut reader, 64)
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Decode { .. }));

        let malformed = "{bad: 1}\n\"foo:bar\"\n";
        let mut reader2 = BufReader::new(Cursor::new(malformed.as_bytes()));
        let (f1, p1) = read_framed_message(&mut reader2).await.unwrap().unwrap();
        assert_eq!(f1, Framing::Ndjson);
        assert_eq!(p1, "{bad: 1}");
        let (f2, p2) = read_framed_message(&mut reader2).await.unwrap().unwrap();
        assert_eq!(f2, Framing::Ndjson);
        assert_eq!(p2, "\"foo:bar\"");
    }
}
