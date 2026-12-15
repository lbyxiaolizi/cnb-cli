//! Authentication: token resolution, OAuth2 device flow, refresh.
//!
//! Token priority:
//!
//! 1. `CNB_TOKEN` — explicit override (CI or user shell).
//! 2. `CNB_TOKEN_FOR_CODEBUDDY` — injected by hosted dev environments.
//! 3. `~/.cnb/token` (`auths[<host>]`) shared with `@cnbcool/cnb-cli`.
//!
//! Device flow endpoints (RFC 8628):
//! * `POST /oauth2/device/auth` with `client_id` → codes
//! * `POST /oauth2/token` with
//!   `grant_type=urn:ietf:params:oauth:grant-type:device_code` → token
//! * `POST /oauth2/token` with `grant_type=refresh_token` → renewed token

use std::collections::HashMap;

use serde::Deserialize;

use crate::config::{self, Config, Credential};
use crate::error::{Error, Result};

/// Treat a token as expired this many seconds before its nominal expiry, so an
/// in-flight request cannot race the deadline.
const EXPIRY_LEEWAY_SECS: i64 = 60;
/// Device code lifetime is ~10 min; stop polling shortly before that.
const MAX_POLL_SECS: u64 = 600;
/// Default poll interval when the server does not specify one.
const DEFAULT_INTERVAL_SECS: u64 = 5;

/// Where the active token came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenSource {
    /// `CNB_TOKEN`
    Env,
    /// `CNB_TOKEN_FOR_CODEBUDDY`
    CodeBuddy,
    /// `~/.cnb/token`
    Keyring,
}

impl std::fmt::Display for TokenSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            TokenSource::Env => "CNB_TOKEN",
            TokenSource::CodeBuddy => "CNB_TOKEN_FOR_CODEBUDDY",
            TokenSource::Keyring => "credential file",
        };
        f.write_str(s)
    }
}

/// A resolved token and its origin.
#[derive(Debug, Clone)]
pub struct ResolvedToken {
    pub token: String,
    pub source: TokenSource,
    /// Populated when the token came from disk.
    pub credential: Option<Credential>,
}

/// Resolves and refreshes credentials for one host.
pub struct Auth {
    cfg: Config,
    debug: bool,
}

impl Auth {
    pub fn new(cfg: Config, debug: bool) -> Self {
        Self { cfg, debug }
    }

    #[allow(dead_code)]
    pub fn host(&self) -> &str {
        &self.cfg.host
    }

    /// Resolve the token to send, without side effects.
    pub fn resolve(&self) -> Result<ResolvedToken> {
        if let Ok(t) = std::env::var("CNB_TOKEN") {
            if !t.trim().is_empty() {
                return Ok(ResolvedToken {
                    token: t.trim().to_string(),
                    source: TokenSource::Env,
                    credential: None,
                });
            }
        }
        if let Ok(t) = std::env::var("CNB_TOKEN_FOR_CODEBUDDY") {
            if !t.trim().is_empty() {
                return Ok(ResolvedToken {
                    token: t.trim().to_string(),
                    source: TokenSource::CodeBuddy,
                    credential: None,
                });
            }
        }
        match config::load_credential(&self.cfg.host)? {
            Some(cred) if !cred.access_token.trim().is_empty() => Ok(ResolvedToken {
                token: cred.access_token.clone(),
                source: TokenSource::Keyring,
                credential: Some(cred),
            }),
            _ => Err(Error::Auth {
                message: format!("not logged in to {}", self.cfg.host),
            }),
        }
    }

    /// Resolve a token, refreshing it first when it is about to expire.
    ///
    /// Refresh only happens for file-backed credentials; an env token is the
    /// user's explicit choice and is returned untouched.
    pub async fn resolve_fresh(&self) -> Result<ResolvedToken> {
        let resolved = self.resolve()?;
        let Some(cred) = resolved.credential.clone() else {
            return Ok(resolved);
        };
        if !cred.is_expired(EXPIRY_LEEWAY_SECS) {
            return Ok(resolved);
        }
        if !cred.can_refresh() {
            return Err(Error::Auth {
                message: format!(
                    "token for {} expired and no refresh token is stored; run `cnb auth login`",
                    self.cfg.host
                ),
            });
        }
        let refreshed = self.refresh(&cred).await?;
        Ok(ResolvedToken {
            token: refreshed.access_token.clone(),
            source: TokenSource::Keyring,
            credential: Some(refreshed),
        })
    }

    /// Exchange the stored refresh token for a new access token and persist it.
    pub async fn refresh(&self, cred: &Credential) -> Result<Credential> {
        let refresh_token = cred.refresh_token.clone().ok_or_else(|| Error::Auth {
            message: "no refresh token stored".into(),
        })?;

        let base = if !cred.platform_url.trim().is_empty() {
            cred.platform_url.trim_end_matches('/').to_string()
        } else {
            self.cfg.oauth_base()
        };
        let url = format!("{base}/oauth2/token");
        let mut form = HashMap::new();
        form.insert("grant_type", "refresh_token".to_string());
        form.insert("refresh_token", refresh_token.clone());
        form.insert("client_id", cred.client_id.clone());

        let resp = post_token_endpoint(&url, &form, self.debug)
            .await?
            .into_result()
            .map_err(|(code, desc)| Error::Auth {
                message: if desc.is_empty() {
                    format!("refresh failed: {code}")
                } else {
                    format!("refresh failed ({code}): {desc}")
                },
            })?;
        if resp.access_token.trim().is_empty() {
            return Err(Error::Auth {
                message: "refresh endpoint returned an empty access_token".into(),
            });
        }
        let mut next = cred.clone();
        next.access_token = resp.access_token;
        next.refresh_token = Some(resp.refresh_token.unwrap_or(refresh_token));
        next.expires_at = resp.expires_in.map(|s| config::now_secs() + s);
        if let Some(tt) = resp.token_type {
            next.token_type = Some(tt);
        }
        if let Some(scope) = resp.scope {
            next.scope = Some(scope);
        }
        config::save_credential(&self.cfg.host, &next)?;
        Ok(next)
    }

    /// Revoke the token at the provider, then drop the local credential.
    pub async fn logout(&self) -> Result<bool> {
        let cred = match config::load_credential(&self.cfg.host)? {
            Some(c) => c,
            None => return Ok(false),
        };
        let url = format!("{}/oauth2/revoke", self.cfg.oauth_base());
        let mut form = HashMap::new();
        form.insert("token", cred.access_token.clone());
        form.insert("client_id", cred.client_id.clone());
        // Revocation is best-effort: a network failure must not leave the user
        // logged in on disk with no way out.
        let _: std::result::Result<serde_json::Value, Error> =
            post_form(&url, &form, self.debug).await;
        config::delete_credential(&self.cfg.host)
    }
}

// ---------------------------------------------------------------------------
// device flow
// ---------------------------------------------------------------------------

/// Step 1 response from `/oauth2/device/auth`.
#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: Option<String>,
    #[serde(default)]
    pub expires_in: Option<i64>,
    #[serde(default)]
    pub interval: Option<u64>,
}

impl DeviceCode {
    /// URL the user should open, preferring the one that pre-fills the code.
    pub fn verification_url(&self) -> &str {
        self.verification_uri_complete
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&self.verification_uri)
    }

    pub fn interval_secs(&self) -> u64 {
        self.interval
            .filter(|&i| i > 0)
            .unwrap_or(DEFAULT_INTERVAL_SECS)
            .clamp(1, 60)
    }
}

/// Token endpoint response; handles both HTTP 200 and RFC 8628 HTTP 400 error
/// payloads (`{"error":"authorization_pending"}`, `{"error":"slow_down"}`, etc.).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TokenResponse {
    pub access_token: String,
    pub token_type: Option<String>,
    pub expires_in: Option<i64>,
    pub refresh_token: Option<String>,
    pub scope: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

impl TokenResponse {
    /// Convert an error-flavoured response into a typed error, if it is one.
    pub fn into_result(self) -> std::result::Result<Self, (String, String)> {
        match self.error {
            Some(code) if !code.is_empty() => {
                Err((code, self.error_description.unwrap_or_default()))
            }
            _ => Ok(self),
        }
    }
}

/// Outcome of a single `/oauth2/token` device poll attempt.
#[derive(Debug, Clone)]
pub enum PollOutcome {
    Ready(TokenResponse),
    Pending,
    SlowDown,
}

/// Grant type constant mandated by RFC 8628 for the device flow.
pub const DEVICE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// Request a device code for `client_id`.
pub async fn request_device_code(
    base_url: &str,
    client_id: &str,
    scope: Option<&str>,
    debug: bool,
) -> Result<DeviceCode> {
    let url = format!("{}/oauth2/device/auth", base_url.trim_end_matches('/'));
    let mut form = HashMap::new();
    form.insert("client_id", client_id.to_string());
    if let Some(s) = scope.filter(|s| !s.trim().is_empty()) {
        form.insert("scope", s.to_string());
    }
    post_form(&url, &form, debug).await
}

/// Exchange a device code for a token.
pub async fn poll_for_token(
    base_url: &str,
    client_id: &str,
    device_code: &str,
    debug: bool,
) -> Result<PollOutcome> {
    let url = format!("{}/oauth2/token", base_url.trim_end_matches('/'));
    let mut form = HashMap::new();
    form.insert("grant_type", DEVICE_GRANT_TYPE.to_string());
    form.insert("device_code", device_code.to_string());
    form.insert("client_id", client_id.to_string());
    let resp = post_token_endpoint(&url, &form, debug).await?;
    match resp.into_result() {
        Ok(token) => Ok(PollOutcome::Ready(token)),
        Err((code, _)) if code == "authorization_pending" => Ok(PollOutcome::Pending),
        Err((code, _)) if code == "slow_down" => Ok(PollOutcome::SlowDown),
        Err((code, desc)) => Err(Error::Auth {
            message: if desc.is_empty() {
                code
            } else {
                format!("{code}: {desc}")
            },
        }),
    }
}

/// Run the whole device flow, reporting progress to stderr and persisting the
/// resulting credential.
pub async fn login_device_flow(
    cfg: &Config,
    client_id: &str,
    scope: Option<&str>,
    open_browser: bool,
    debug: bool,
    mut on_code: impl FnMut(&DeviceCode),
) -> Result<Credential> {
    let base = cfg.oauth_base();
    let device = request_device_code(&base, client_id, scope, debug).await?;
    on_code(&device);

    if open_browser {
        let _ = open_in_browser(cfg, device.verification_url());
    }

    let mut interval = device.interval_secs();
    let ttl = device
        .expires_in
        .filter(|&s| s > 0)
        .map(|s| (s as u64).min(MAX_POLL_SECS))
        .unwrap_or(MAX_POLL_SECS);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(ttl);

    loop {
        if tokio::time::Instant::now() >= deadline {
            return Err(Error::Auth {
                message: "device code expired before authorization completed".into(),
            });
        }
        tokio::time::sleep(std::time::Duration::from_secs(interval)).await;
        match poll_for_token(&base, client_id, &device.device_code, debug).await? {
            PollOutcome::Pending => {}
            PollOutcome::SlowDown => {
                // RFC 8628 §3.5: increase polling interval by 5 seconds on slow_down.
                interval = (interval + 5).min(60);
            }
            PollOutcome::Ready(token) => {
                if token.access_token.is_empty() {
                    return Err(Error::Auth {
                        message: "server returned an empty access token".into(),
                    });
                }
                let cred = Credential {
                    access_token: token.access_token,
                    refresh_token: token.refresh_token,
                    expires_at: token.expires_in.map(|s| config::now_secs() + s),
                    token_type: token.token_type.or(Some("bearer".into())),
                    scope: token.scope,
                    platform_url: base.clone(),
                    client_id: client_id.to_string(),
                    login_host: Some(base.clone()),
                    login: None,
                };
                config::save_credential(&cfg.host, &cred)?;
                return Ok(cred);
            }
        }
    }
}

/// Open `url` using `$BROWSER`, the configured browser, or the OS handler.
pub fn open_in_browser(cfg: &Config, url: &str) -> Result<()> {
    let program = cfg
        .browser
        .clone()
        .filter(|b| !b.trim().is_empty())
        .or_else(|| {
            std::env::var("BROWSER")
                .ok()
                .filter(|b| !b.trim().is_empty())
        });

    let status = match program {
        Some(prog) => std::process::Command::new(prog).arg(url).status(),
        None => {
            #[cfg(target_os = "macos")]
            {
                std::process::Command::new("open").arg(url).status()
            }
            #[cfg(target_os = "linux")]
            {
                std::process::Command::new("xdg-open").arg(url).status()
            }
            #[cfg(target_os = "windows")]
            {
                std::process::Command::new("cmd")
                    .args(["/C", "start", "", url])
                    .status()
            }
            #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
            {
                return Err(Error::Usage {
                    message: format!("no browser configured; open {url} manually"),
                });
            }
        }
    };
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(Error::Usage {
            message: format!("browser exited with {s}; open {url} manually"),
        }),
        Err(e) => Err(Error::Usage {
            message: format!("could not open a browser ({e}); open {url} manually"),
        }),
    }
}

/// POST a urlencoded form to `/oauth2/token`, decoding RFC 8628 / RFC 6749
/// JSON error payloads even when returned with HTTP 400.
async fn post_token_endpoint(
    url: &str,
    form: &HashMap<&str, String>,
    debug: bool,
) -> Result<TokenResponse> {
    let (status, body) = send_form_raw(url, form, debug).await?;
    if status.is_success() {
        return serde_json::from_str(&body).map_err(|e| Error::Decode {
            what: "authorization response".into(),
            message: format!("{e} (body: {})", crate::api::client::truncate(&body, 200)),
        });
    }
    if let Ok(parsed) = serde_json::from_str::<TokenResponse>(&body) {
        if parsed.error.as_deref().is_some_and(|e| !e.is_empty()) {
            return Ok(parsed);
        }
    }
    Err(crate::api::client::error_from_body(
        status.as_u16(),
        &body,
        Some(url.to_string()),
    ))
}

/// POST a urlencoded form and decode the JSON reply on 2xx.
async fn post_form<T: serde::de::DeserializeOwned>(
    url: &str,
    form: &HashMap<&str, String>,
    debug: bool,
) -> Result<T> {
    let (status, body) = send_form_raw(url, form, debug).await?;
    if !status.is_success() {
        return Err(crate::api::client::error_from_body(
            status.as_u16(),
            &body,
            Some(url.to_string()),
        ));
    }
    if body.trim().is_empty() {
        return serde_json::from_str("null").map_err(|e| Error::Decode {
            what: "authorization response".into(),
            message: e.to_string(),
        });
    }
    serde_json::from_str(&body).map_err(|e| Error::Decode {
        what: "authorization response".into(),
        message: format!("{e} (body: {})", crate::api::client::truncate(&body, 200)),
    })
}

async fn send_form_raw(
    url: &str,
    form: &HashMap<&str, String>,
    debug: bool,
) -> Result<(reqwest::StatusCode, String)> {
    if debug {
        eprintln!("[debug] -> POST {url}");
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| Error::Network {
            message: "could not build http client".into(),
            source: e.to_string(),
        })?;
    let resp = client
        .post(url)
        .header("Accept", "application/json")
        .form(form)
        .send()
        .await
        .map_err(|e| Error::Network {
            message: "could not reach the authorization server".into(),
            source: e.to_string(),
        })?;
    let status = resp.status();
    let body = resp.text().await.map_err(|e| Error::Network {
        message: "could not read authorization response".into(),
        source: e.to_string(),
    })?;
    Ok((status, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grant_type_is_the_rfc_value() {
        assert_eq!(
            DEVICE_GRANT_TYPE,
            "urn:ietf:params:oauth:grant-type:device_code"
        );
    }

    #[test]
    fn pending_responses_are_distinguished_from_failures() {
        let pending = TokenResponse {
            error: Some("authorization_pending".into()),
            ..TokenResponse::default()
        };
        assert!(pending.into_result().is_err());

        let ok = TokenResponse {
            access_token: "abc".into(),
            ..TokenResponse::default()
        };
        assert!(ok.into_result().is_ok());
    }

    #[test]
    fn verification_url_prefers_the_prefilled_one() {
        let dc = DeviceCode {
            device_code: "d".into(),
            user_code: "ABCD".into(),
            verification_uri: "https://cnb.cool/oauth2/device/verify".into(),
            verification_uri_complete: Some(
                "https://cnb.cool/oauth2/device/verify?user_code=ABCD".into(),
            ),
            expires_in: Some(600),
            interval: Some(5),
        };
        assert!(dc.verification_url().ends_with("user_code=ABCD"));
        assert_eq!(dc.interval_secs(), 5);
    }

    #[test]
    fn interval_zero_defaults_to_five_seconds() {
        let dc = DeviceCode {
            device_code: "d".into(),
            user_code: "A".into(),
            verification_uri: "u".into(),
            verification_uri_complete: None,
            expires_in: None,
            interval: Some(0),
        };
        assert_eq!(dc.interval_secs(), DEFAULT_INTERVAL_SECS);
        let dc2 = DeviceCode {
            interval: None,
            ..dc
        };
        assert_eq!(dc2.interval_secs(), DEFAULT_INTERVAL_SECS);
    }
}
