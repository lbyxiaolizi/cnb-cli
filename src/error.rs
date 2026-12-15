//! Error and result types for the CNB CLI.
//!
//! Errors carry enough structure to render an actionable message and to pick a
//! documented exit code; they intentionally do not carry `anyhow` chains, so
//! callers can match on the failure kind.

use std::fmt;

/// Anything that can go wrong in the CLI.
#[derive(Debug)]
pub enum Error {
    /// The API returned a structured error (`{"errcode":..,"errmsg":..}`) or a
    /// bare HTTP status.
    Api {
        status: u16,
        code: Option<i64>,
        message: String,
        /// Request URL, surfaced with `--debug`.
        url: Option<String>,
    },

    /// No credentials found, or credentials are unusable.
    Auth { message: String },

    /// No repository could be resolved from the current directory.
    RepoUnresolved {
        message: String,
        hint: Option<String>,
    },

    /// A value the user supplied could not be understood.
    Usage { message: String },

    /// Network level failure (DNS, TLS, connect, timeout).
    Network { message: String, source: String },

    /// Unexpected response shape we cannot decode.
    Decode { what: String, message: String },

    /// Local filesystem / configuration problem.
    Io {
        message: String,
        source: std::io::Error,
    },

    /// The user aborted an interactive prompt.
    Canceled,
}

/// Result alias with a defaulted error parameter, so call sites that want a
/// different error type can still spell `Result<T, E>`.
pub type Result<T, E = Error> = std::result::Result<T, E>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Api {
                status,
                code,
                message,
                ..
            } => {
                write!(f, "api error {status}")?;
                if let Some(c) = code {
                    write!(f, " (errcode {c})")?;
                }
                write!(f, ": {message}")
            }
            Error::Auth { message } => write!(f, "authentication failed: {message}"),
            Error::RepoUnresolved { message, .. } => write!(f, "{message}"),
            Error::Usage { message } => write!(f, "{message}"),
            Error::Network { message, source } => {
                write!(f, "network error: {message}")?;
                if !source.is_empty() {
                    write!(f, " ({source})")?;
                }
                Ok(())
            }
            Error::Decode { what, message } => {
                write!(f, "could not parse CNB response for {what}: {message}")
            }
            Error::Io { message, source } => write!(f, "{message}: {source}"),
            Error::Canceled => write!(f, "canceled"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl Error {
    /// Stable, documented exit codes. `gh` uses 1 for generic failure, 2 for
    /// usage and 4 for auth; we mirror those and add 8 for API-level failures
    /// so scripts can distinguish "server said no" from "we messed up".
    pub fn exit_code(&self) -> i32 {
        match self {
            Error::Usage { .. } => 2,
            Error::Auth { .. } => 4,
            Error::Api { .. } => 8,
            Error::Canceled => 130,
            _ => 1,
        }
    }

    /// Actionable next step, printed under the error message when present.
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

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io {
            message: "io error".into(),
            source: e,
        }
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Decode {
            what: "json".into(),
            message: e.to_string(),
        }
    }
}

impl From<serde_yaml::Error> for Error {
    fn from(e: serde_yaml::Error) -> Self {
        Error::Decode {
            what: "yaml".into(),
            message: e.to_string(),
        }
    }
}

/// Wire shape CNB uses for structured errors.
#[derive(Debug, serde::Deserialize, Default)]
pub struct ApiErrorShape {
    pub errcode: Option<serde_json::Value>,
    pub errmsg: Option<String>,
}

impl ApiErrorShape {
    pub fn code_i64(&self) -> Option<i64> {
        match self.errcode.as_ref()? {
            serde_json::Value::Number(n) => n.as_i64(),
            serde_json::Value::String(s) => s.parse().ok(),
            _ => None,
        }
    }
}
