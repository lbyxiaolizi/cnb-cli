//! Error and result types for the CNB CLI.
//!
//! Errors carry enough structure to render an actionable message and to pick a
//! documented exit code; callers can match on the failure kind directly.

use std::io;

use serde::Deserialize;
use serde_json::Value;
use thiserror::Error;

/// Anything that can go wrong in the CLI.
#[derive(Debug, Error)]
pub enum Error {
    /// The API returned a structured error (`{"errcode":..,"errmsg":..}`) or a
    /// bare HTTP status.
    #[error("{}", format_api_error(*status, *code, message))]
    Api {
        status: u16,
        code: Option<i64>,
        message: String,
        /// Request URL, surfaced with `--debug`.
        url: Option<String>,
    },

    /// No credentials found, or credentials are unusable.
    #[error("authentication failed: {message}")]
    Auth { message: String },

    /// No repository could be resolved from the current directory.
    #[error("{message}")]
    RepoUnresolved {
        message: String,
        hint: Option<String>,
    },

    /// A value the user supplied could not be understood.
    #[error("{message}")]
    Usage { message: String },

    /// Network level failure (DNS, TLS, connect, timeout).
    #[error("{}", format_network_error(message, detail))]
    Network { message: String, detail: String },

    /// Unexpected response shape or local configuration that could not be decoded.
    #[error("{}", format_decode_error(what, message))]
    Decode { what: String, message: String },

    /// Local filesystem or configuration problem.
    #[error("{message}: {source}")]
    Io {
        message: String,
        #[source]
        source: io::Error,
    },

    /// The user aborted an interactive prompt.
    #[error("canceled")]
    Canceled,
}

/// Result alias with a defaulted error parameter.
pub type Result<T, E = Error> = std::result::Result<T, E>;

fn format_api_error(status: u16, code: Option<i64>, message: &str) -> String {
    let mut out = format!("api error {status}");
    if let Some(c) = code {
        out.push_str(&format!(" (errcode {c})"));
    }
    out.push_str(&format!(": {message}"));
    out
}

fn format_network_error(message: &str, detail: &str) -> String {
    if detail.is_empty() {
        format!("network error: {message}")
    } else {
        format!("network error: {message} ({detail})")
    }
}

fn format_decode_error(what: &str, message: &str) -> String {
    if what.starts_with("config")
        || what.starts_with("credential")
        || what == "yaml"
        || what == "jq input"
    {
        format!("failed to parse {what}: {message}")
    } else {
        format!("could not parse CNB response for {what}: {message}")
    }
}

impl Error {
    /// Stable, documented exit codes mirroring `gh` (1 generic, 2 usage,
    /// 4 auth) plus 8 for API-level failures and 130 for user cancellation.
    pub fn exit_code(&self) -> i32 {
        match self {
            Error::Usage { .. } => 2,
            Error::Auth { .. } => 4,
            Error::Api { .. } => 8,
            Error::Canceled => 130,
            _ => 1,
        }
    }

    /// Actionable next step printed under the error message when present.
    pub fn hint(&self) -> Option<String> {
        match self {
            Error::Auth { .. } => Some("run `cnb auth login`, or set CNB_TOKEN".into()),
            Error::RepoUnresolved { hint, .. } => hint.clone().or_else(|| {
                Some("pass --repo <owner>/<name>, or run inside a git checkout".into())
            }),
            Error::Api { status: 401, .. } => Some(
                "token rejected: expired, or missing this scope. try `cnb auth refresh`".into(),
            ),
            Error::Api { status: 403, .. } => {
                Some("forbidden: the token lacks permission for this resource".into())
            }
            Error::Api { status: 404, .. } => {
                Some("not found: check the repository path and object number".into())
            }
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(source: io::Error) -> Self {
        Error::Io {
            message: "io error".into(),
            source,
        }
    }
}

impl From<serde_json::Error> for Error {
    fn from(err: serde_json::Error) -> Self {
        Error::Decode {
            what: "json".into(),
            message: err.to_string(),
        }
    }
}

impl From<serde_saphyr::Error> for Error {
    fn from(err: serde_saphyr::Error) -> Self {
        Error::Decode {
            what: "yaml".into(),
            message: err.to_string(),
        }
    }
}

impl From<serde_saphyr::ser::Error> for Error {
    fn from(err: serde_saphyr::ser::Error) -> Self {
        Error::Decode {
            what: "yaml".into(),
            message: err.to_string(),
        }
    }
}

/// Wire shape CNB uses for structured errors.
#[derive(Debug, Deserialize, Default)]
pub struct ApiErrorShape {
    pub errcode: Option<Value>,
    pub errmsg: Option<String>,
}

impl ApiErrorShape {
    pub fn code_i64(&self) -> Option<i64> {
        match self.errcode.as_ref()? {
            Value::Number(n) => n.as_i64(),
            Value::String(s) => s.parse().ok(),
            _ => None,
        }
    }
}
