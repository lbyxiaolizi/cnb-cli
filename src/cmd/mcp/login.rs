//! Authentication status, background OAuth2 device-flow polling, and credential storage.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::task::AbortHandle;
use tokio::time::Instant;

use super::output;
use crate::api::client::Client;
use crate::api::model::Account;
use crate::auth::{self, Auth, PollOutcome};
use crate::config::{self, Config, Credential, DEFAULT_CLIENT_ID, DEFAULT_HOST};
use crate::error::{Error, Result};
use crate::time;

/// Maximum background OAuth2 device-code poll window (10 minutes).
const MAX_LOGIN_POLL_SECS: u64 = 600;

#[derive(Debug, Clone)]
struct PendingLogin {
    verification_url: String,
    user_code: String,
    deadline: Instant,
    cancelled: Arc<AtomicBool>,
    abort_handle: Option<AbortHandle>,
}

impl PendingLogin {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Some(ref handle) = self.abort_handle {
            handle.abort();
        }
    }
}

#[derive(Debug, Default)]
struct LoginState {
    pending: FxHashMap<String, PendingLogin>,
    last_error: FxHashMap<String, String>,
}

/// Isolated credential file store used only in unit tests so tests never touch `~/.cnb/token`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct IsolatedTokenEnvelope {
    auths: BTreeMap<String, Credential>,
}

#[derive(Clone, Default)]
pub(super) struct LoginStore {
    state: Arc<Mutex<LoginState>>,
    isolated_token_file: Option<PathBuf>,
}

impl LoginStore {
    #[cfg(test)]
    pub(super) fn with_isolated_token_file(mut self, path: PathBuf) -> Self {
        self.isolated_token_file = Some(path);
        self
    }

    pub(super) fn is_isolated(&self) -> bool {
        self.isolated_token_file.is_some()
    }

    pub(super) async fn status(&self, target_cfg: &Config, debug: bool) -> Value {
        let pending_info = {
            let mut guard = self.state.lock().unwrap();
            match guard.pending.get(&target_cfg.host) {
                Some(p) if Instant::now() < p.deadline => Some(p.clone()),
                Some(_) => {
                    guard.pending.remove(&target_cfg.host);
                    None
                }
                None => None,
            }
        };

        let (token, source_label, mut cred, refreshed) = if self.isolated_token_file.is_some() {
            match self.load_cred(&target_cfg.host) {
                Ok(Some(c)) if !c.access_token.trim().is_empty() => (
                    c.access_token.clone(),
                    "credential file".to_string(),
                    Some(c),
                    false,
                ),
                _ => return self.not_logged_in_status(&target_cfg.host, pending_info.as_ref()),
            }
        } else {
            let before = config::load_credential(&target_cfg.host).ok().flatten();
            match Auth::new(target_cfg.clone(), debug).resolve_fresh().await {
                Ok(res) => {
                    let was_refreshed =
                        before.as_ref().is_some_and(|b| b.access_token != res.token);
                    (
                        res.token,
                        res.source.to_string(),
                        res.credential,
                        was_refreshed,
                    )
                }
                Err(_) => {
                    return self.not_logged_in_status(&target_cfg.host, pending_info.as_ref());
                }
            }
        };

        let mut login_user = cred
            .as_ref()
            .and_then(|c| c.login.clone())
            .filter(|s| !s.trim().is_empty());

        if let Ok(client) = Client::new(target_cfg.api_endpoint(), Some(token), debug) {
            match client.get::<Account>("/user", &[]).await {
                Ok(account) => {
                    let handle = account.login().to_string();
                    if !handle.is_empty() && handle != "unknown" {
                        login_user = Some(handle.clone());
                        if let Some(ref mut c) = cred
                            && c.login.as_deref() != Some(handle.as_str())
                        {
                            c.login = Some(handle);
                            let _ = self.save_cred(&target_cfg.host, c);
                        }
                    }
                }
                Err(Error::Api { status: 401, .. }) => {
                    return output::tool_ok(format!(
                        "Not logged in to {}: stored token was rejected (401 Unauthorized). Call cnb_login to re-authenticate.",
                        target_cfg.host
                    ));
                }
                Err(_) => {}
            }
        }

        let who = login_user.map(|u| format!(" as {u}")).unwrap_or_default();
        let refresh_note = if refreshed { ", auto-refreshed" } else { "" };
        output::tool_ok(format!(
            "Logged in to {}{who} (token source: {source_label}{refresh_note}, endpoint: {}).",
            target_cfg.host,
            target_cfg.api_endpoint()
        ))
    }

    pub(super) async fn start_login(&self, target_cfg: &Config, debug: bool) -> Value {
        {
            let mut guard = self.state.lock().unwrap();
            if let Some(p) = guard.pending.get(&target_cfg.host) {
                if Instant::now() < p.deadline && !p.cancelled.load(Ordering::SeqCst) {
                    return output::tool_ok(format!(
                        "Device authorization for {} is already in progress:\nverification_url: {}\nuser_code: {}\n\nOpen the URL in your browser and call cnb_status once authorized.",
                        target_cfg.host, p.verification_url, p.user_code
                    ));
                }
                if let Some(old) = guard.pending.remove(&target_cfg.host) {
                    old.cancel();
                }
            }
        }

        let oauth_base = target_cfg.oauth_base();
        let device =
            match auth::request_device_code(&oauth_base, DEFAULT_CLIENT_ID, None, debug).await {
                Ok(dc) => dc,
                Err(e) => {
                    return output::tool_err(format!(
                        "Failed to request OAuth2 device code from {oauth_base}: {e}"
                    ));
                }
            };

        let verification_url = device.verification_url().to_string();
        let user_code = device.user_code.clone();
        let device_code = device.device_code.clone();
        let mut interval = device.interval_secs();
        // Allow fast 1s..5s polling against local mock servers while honoring RFC defaults remotely
        if oauth_base.starts_with("http://127.0.0.1:")
            || oauth_base == "http://127.0.0.1"
            || oauth_base.starts_with("http://localhost:")
            || oauth_base == "http://localhost"
        {
            interval = device.interval.filter(|&i| i > 0).unwrap_or(1).min(5);
        }
        let ttl = device
            .expires_in
            .filter(|&s| s > 0)
            .map_or(MAX_LOGIN_POLL_SECS, |s| (s as u64).min(MAX_LOGIN_POLL_SECS));
        let deadline = Instant::now() + Duration::from_secs(ttl);

        let cancelled = Arc::new(AtomicBool::new(false));
        let cancelled_for_task = Arc::clone(&cancelled);
        let store = self.clone();
        let host_key = target_cfg.host.clone();
        let join_handle =
            tokio::spawn(async move {
                loop {
                    if cancelled_for_task.load(Ordering::SeqCst) {
                        break;
                    }
                    if Instant::now() >= deadline {
                        store.record_failure(
                            host_key,
                            "device code expired before authorization completed".into(),
                            &cancelled_for_task,
                        );
                        break;
                    }
                    tokio::time::sleep(Duration::from_secs(interval)).await;
                    if cancelled_for_task.load(Ordering::SeqCst) {
                        break;
                    }
                    match auth::poll_for_token(&oauth_base, DEFAULT_CLIENT_ID, &device_code, debug)
                        .await
                    {
                        Ok(PollOutcome::Pending) => {}
                        Ok(PollOutcome::SlowDown) => {
                            interval = (interval + 5).min(60);
                        }
                        Ok(PollOutcome::Ready(token)) => {
                            if cancelled_for_task.load(Ordering::SeqCst) {
                                break;
                            }
                            if token.access_token.trim().is_empty() {
                                store.record_failure(
                                    host_key,
                                    "server returned an empty access_token".into(),
                                    &cancelled_for_task,
                                );
                                break;
                            }
                            let cred = Credential {
                                access_token: token.access_token,
                                refresh_token: token.refresh_token,
                                expires_at: token.expires_in.map(|s| time::now_secs() + s),
                                token_type: token.token_type.or_else(|| Some("bearer".into())),
                                scope: token.scope,
                                platform_url: oauth_base.clone(),
                                client_id: DEFAULT_CLIENT_ID.to_string(),
                                login_host: Some(oauth_base.clone()),
                                login: None,
                            };
                            let save_res = store.save_cred(&host_key, &cred);
                            match save_res {
                                Ok(()) => {
                                    let mut guard = store.state.lock().unwrap();
                                    if guard.pending.get(&host_key).is_some_and(|p| {
                                        Arc::ptr_eq(&p.cancelled, &cancelled_for_task)
                                    }) {
                                        guard.pending.remove(&host_key);
                                    }
                                }
                                Err(e) => {
                                    store.record_failure(
                                        host_key,
                                        format!("failed to persist token: {e}"),
                                        &cancelled_for_task,
                                    );
                                }
                            }
                            break;
                        }
                        Err(e) => {
                            store.record_failure(host_key, e.to_string(), &cancelled_for_task);
                            break;
                        }
                    }
                }
            });

        {
            let mut guard = self.state.lock().unwrap();
            guard.last_error.remove(&target_cfg.host);
            if let Some(prev) = guard.pending.insert(
                target_cfg.host.clone(),
                PendingLogin {
                    verification_url: verification_url.clone(),
                    user_code: user_code.clone(),
                    deadline,
                    cancelled,
                    abort_handle: Some(join_handle.abort_handle()),
                },
            ) {
                prev.cancel();
            }
        }

        let valid_mins = (ttl / 60).max(1);
        output::tool_ok(format!(
            "Open this URL in your browser to authorize CNB ({}):\nverification_url: {verification_url}\nuser_code: {user_code}\n\nBackground authorization polling started (expires in ~{valid_mins} min). Once approved in the browser, credentials are automatically saved to ~/.cnb/token; call cnb_status to confirm.",
            target_cfg.host
        ))
    }

    fn record_failure(&self, host: String, message: String, task_cancelled: &Arc<AtomicBool>) {
        if task_cancelled.load(Ordering::SeqCst) {
            return;
        }
        let mut guard = self.state.lock().unwrap();
        if guard
            .pending
            .get(&host)
            .is_some_and(|p| Arc::ptr_eq(&p.cancelled, task_cancelled))
        {
            guard.pending.remove(&host);
        }
        guard.last_error.insert(host, message);
    }

    pub(super) async fn logout(&self, target_cfg: &Config, debug: bool) -> Value {
        {
            let mut guard = self.state.lock().unwrap();
            if let Some(pending) = guard.pending.remove(&target_cfg.host) {
                pending.cancel();
            }
            guard.last_error.remove(&target_cfg.host);
        }

        let removed = if self.isolated_token_file.is_some() {
            self.delete_cred(&target_cfg.host)
        } else {
            Auth::new(target_cfg.clone(), debug).logout().await
        };

        match removed {
            Ok(true) => output::tool_ok(format!("Logged out of {}.", target_cfg.host)),
            Ok(false) => output::tool_ok(format!("Not logged in to {}.", target_cfg.host)),
            Err(e) => output::tool_err(format!("Failed to log out of {}: {e}", target_cfg.host)),
        }
    }

    fn not_logged_in_status(&self, host: &str, pending: Option<&PendingLogin>) -> Value {
        if let Some(p) = pending {
            return output::tool_ok(format!(
                "Login to {host} is in progress.\nverification_url: {}\nuser_code: {}\nComplete authorization in your browser, then call cnb_status again.",
                p.verification_url, p.user_code
            ));
        }
        let last_err = self.state.lock().unwrap().last_error.get(host).cloned();
        match last_err {
            Some(err) => output::tool_ok(format!(
                "Not logged in to {host} (last login attempt failed: {err}). Call cnb_login to authenticate."
            )),
            None => output::tool_ok(format!(
                "Not logged in to {host}. Call cnb_login to authenticate."
            )),
        }
    }

    fn load_cred(&self, host: &str) -> Result<Option<Credential>> {
        if let Some(ref path) = self.isolated_token_file {
            if !path.exists() {
                return Ok(None);
            }
            let raw = fs::read_to_string(path)?;
            let env: IsolatedTokenEnvelope = serde_json::from_str(&raw)?;
            return Ok(env.auths.get(&normalize_or_default(host)).cloned());
        }
        config::load_credential(host)
    }

    fn save_cred(&self, host: &str, cred: &Credential) -> Result<()> {
        if let Some(ref path) = self.isolated_token_file {
            let mut env = if path.exists() {
                let raw = fs::read_to_string(path)?;
                serde_json::from_str::<IsolatedTokenEnvelope>(&raw).unwrap_or_default()
            } else {
                IsolatedTokenEnvelope::default()
            };
            env.auths.insert(normalize_or_default(host), cred.clone());
            output::write_private_file(path, &serde_json::to_string_pretty(&env)?)?;
            return Ok(());
        }
        config::save_credential(host, cred)
    }

    fn delete_cred(&self, host: &str) -> Result<bool> {
        if let Some(ref path) = self.isolated_token_file {
            if !path.exists() {
                return Ok(false);
            }
            let raw = fs::read_to_string(path)?;
            let mut env: IsolatedTokenEnvelope = serde_json::from_str(&raw).unwrap_or_default();
            let removed = env.auths.remove(&normalize_or_default(host)).is_some();
            if env.auths.is_empty() {
                let _ = fs::remove_file(path);
            } else {
                output::write_private_file(path, &serde_json::to_string_pretty(&env)?)?;
            }
            return Ok(removed);
        }
        config::delete_credential(host)
    }
}

fn normalize_or_default(host: &str) -> String {
    let normalized = config::normalize_host(host);
    if normalized.is_empty() {
        DEFAULT_HOST.to_string()
    } else {
        normalized
    }
}
