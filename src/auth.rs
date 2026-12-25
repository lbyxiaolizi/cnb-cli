//! Authentication: token resolution, OAuth2 device flow, and refresh.
//!
//! Token priority:
//!
//! 1. `CNB_TOKEN` — explicit override (CI or user shell).
//! 2. `CNB_TOKEN_FOR_CODEBUDDY` — injected by hosted dev environments.
//! 3. `~/.cnb/token` (`auths[<host>]`) shared with `@cnbcool/cnb-cli`.

use std::process::Command;
use std::time::Duration;
use std::{env, fmt};

use reqwest::{Client as HttpClient, StatusCode};
use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::time::Instant;

use crate::api::client;
use crate::config::{self, Config, Credential};
use crate::error::{Error, Result};
use crate::time;

const EXPIRY_LEEWAY_SECS: i64 = 60;
const MAX_POLL_SECS: u64 = 600;
const DEFAULT_INTERVAL_SECS: u64 = 5;

/// Grant type constant mandated by RFC 8628 for the device flow.
pub const DEVICE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";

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

impl fmt::Display for TokenSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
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

    /// Resolve the token to send without side effects.
    pub fn resolve(&self) -> Result<ResolvedToken> {
        for (var, source) in [
            ("CNB_TOKEN", TokenSource::Env),
            ("CNB_TOKEN_FOR_CODEBUDDY", TokenSource::CodeBuddy),
        ] {
            if let Ok(token) = env::var(var) {
                let token = token.trim();
                if !token.is_empty() {
                    return Ok(ResolvedToken {
                        token: token.to_string(),
                        source,
                        credential: None,
                    });
                }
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

    /// Resolve a token, refreshing file-backed credentials when close to expiry.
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
        let mut form = FxHashMap::default();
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
        next.expires_at = resp.expires_in.map(|s| time::now_secs() + s);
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
        let Some(cred) = config::load_credential(&self.cfg.host)? else {
            return Ok(false);
        };
        let url = format!("{}/oauth2/revoke", self.cfg.oauth_base());
        let mut form = FxHashMap::default();
        form.insert("token", cred.access_token.clone());
        form.insert("client_id", cred.client_id.clone());
        // Best-effort revocation so network errors never trap the user logged in on disk
        let _: std::result::Result<Value, Error> = post_form(&url, &form, self.debug).await;
        config::delete_credential(&self.cfg.host)
    }
}

/// Step 1 response from `/oauth2/device/auth`.
#[derive(Debug, Clone, Deserialize)]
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

/// Token endpoint response covering both HTTP 200 and RFC 8628 HTTP 400 errors.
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

/// Request a device code for `client_id`.
pub async fn request_device_code(
    base_url: &str,
    client_id: &str,
    scope: Option<&str>,
    debug: bool,
) -> Result<DeviceCode> {
    let url = format!("{}/oauth2/device/auth", base_url.trim_end_matches('/'));
    let mut form = FxHashMap::default();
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
    let mut form = FxHashMap::default();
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

/// Run the full device flow and persist the resulting credential.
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
    let deadline = Instant::now() + Duration::from_secs(ttl);

    loop {
        if Instant::now() >= deadline {
            return Err(Error::Auth {
                message: "device code expired before authorization completed".into(),
            });
        }
        tokio::time::sleep(Duration::from_secs(interval)).await;
        match poll_for_token(&base, client_id, &device.device_code, debug).await? {
            PollOutcome::Pending => {}
            // RFC 8628 §3.5: increase polling interval by 5 seconds on slow_down
            PollOutcome::SlowDown => interval = (interval + 5).min(60),
            PollOutcome::Ready(token) => {
                if token.access_token.is_empty() {
                    return Err(Error::Auth {
                        message: "server returned an empty access token".into(),
                    });
                }
                let cred = Credential {
                    access_token: token.access_token,
                    refresh_token: token.refresh_token,
                    expires_at: token.expires_in.map(|s| time::now_secs() + s),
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

/// Open `url` using the configured browser, `$BROWSER`, or the OS handler.
///
/// Custom `cfg.browser` / `$BROWSER` commands are only used for `http://` and
/// `https://` URLs; custom desktop IDE URI schemes (`vscode://`, `cursor://`,
/// etc.) always dispatch directly through the OS URI handler.
pub fn open_in_browser(cfg: &Config, url: &str) -> Result<()> {
    let is_web_url = url.starts_with("http://") || url.starts_with("https://");
    let program = if is_web_url {
        cfg.browser
            .clone()
            .filter(|b| !b.trim().is_empty())
            .or_else(|| env::var("BROWSER").ok().filter(|b| !b.trim().is_empty()))
    } else {
        None
    };

    match program {
        Some(raw_prog) => {
            let parts = parse_browser_command(&raw_prog)?;
            let (exe, extra_args) = parts.split_first().expect("non-empty browser command");
            match Command::new(exe).args(extra_args).arg(url).status() {
                Ok(s) if s.success() => Ok(()),
                Ok(s) => Err(Error::Usage {
                    message: format!("browser exited with {s}; open {url} manually"),
                }),
                Err(err) => Err(Error::Usage {
                    message: format!("could not open a browser ({err}); open {url} manually"),
                }),
            }
        }
        None => open::that(url).map_err(|err| Error::Usage {
            message: format!("could not open a browser ({err}); open {url} manually"),
        }),
    }
}

fn parse_browser_command(raw: &str) -> Result<Vec<String>> {
    let parts = shlex::split(raw).ok_or_else(|| Error::Usage {
        message: format!("invalid browser command \"{raw}\": unmatched quote"),
    })?;
    if parts.is_empty() {
        return Err(Error::Usage {
            message: "browser command is empty".into(),
        });
    }
    Ok(parts)
}

async fn post_token_endpoint(
    url: &str,
    form: &FxHashMap<&str, String>,
    debug: bool,
) -> Result<TokenResponse> {
    let (status, body) = send_form_raw(url, form, debug).await?;
    if status.is_success() {
        return serde_json::from_str(&body).map_err(|err| Error::Decode {
            what: "authorization response".into(),
            message: format!("{err} (body: {})", client::truncate(&body, 200)),
        });
    }
    if let Ok(parsed) = serde_json::from_str::<TokenResponse>(&body)
        && parsed.error.as_deref().is_some_and(|e| !e.is_empty())
    {
        return Ok(parsed);
    }
    Err(client::error_from_body(
        status.as_u16(),
        &body,
        Some(url.to_string()),
    ))
}

async fn post_form<T: DeserializeOwned>(
    url: &str,
    form: &FxHashMap<&str, String>,
    debug: bool,
) -> Result<T> {
    let (status, body) = send_form_raw(url, form, debug).await?;
    if !status.is_success() {
        return Err(client::error_from_body(
            status.as_u16(),
            &body,
            Some(url.to_string()),
        ));
    }
    if body.trim().is_empty() {
        return serde_json::from_str("null").map_err(|err| Error::Decode {
            what: "authorization response".into(),
            message: err.to_string(),
        });
    }
    serde_json::from_str(&body).map_err(|err| Error::Decode {
        what: "authorization response".into(),
        message: format!("{err} (body: {})", client::truncate(&body, 200)),
    })
}

async fn send_form_raw(
    url: &str,
    form: &FxHashMap<&str, String>,
    debug: bool,
) -> Result<(StatusCode, String)> {
    if debug {
        eprintln!("[debug] -> POST {url}");
    }
    let http = HttpClient::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|err| Error::Network {
            message: "could not build http client".into(),
            detail: err.to_string(),
        })?;
    let resp = http
        .post(url)
        .header("Accept", "application/json")
        .form(form)
        .send()
        .await
        .map_err(|err| Error::Network {
            message: "could not reach the authorization server".into(),
            detail: err.to_string(),
        })?;
    let status = resp.status();
    let body = resp.text().await.map_err(|err| Error::Network {
        message: "could not read authorization response".into(),
        detail: err.to_string(),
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

    #[test]
    fn browser_command_splits_flags_and_rejects_unclosed_quotes() {
        assert_eq!(
            parse_browser_command("open -a 'Firefox Developer Edition'").unwrap(),
            vec!["open", "-a", "Firefox Developer Edition"]
        );
        assert!(parse_browser_command("open -a 'unterminated").is_err());
        assert!(parse_browser_command("   ").is_err());
    }
}
