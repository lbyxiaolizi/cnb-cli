//! Configuration file and credential storage.
//!
//! Layout under `~/.cnb`:
//!
//! ```text
//! ~/.cnb/config.yml     # user-editable settings + reusable workspace profiles
//! ~/.cnb/token          # multi-host OAuth2 credentials (`{"auths":{...}}`, 0o600)
//! ~/.cnb/known_hosts    # managed SSH host key for CNB cloud-native workspaces
//! ```
//!
//! `~/.cnb/token` uses the exact multi-host `{"auths": {"<host>": {...}}}` JSON
//! envelope written by `@cnbcool/cnb-cli@1.25+`, while transparently reading
//! older flat JSON credentials, bare plaintext token files, and legacy
//! `~/.cnb/token-<host>` files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

pub const DEFAULT_HOST: &str = "cnb.cool";
pub const DEFAULT_API: &str = "https://api.cnb.cool";
/// Public OAuth2 client id used by the official `cnb` CLI, verified against
/// `POST https://cnb.cool/oauth2/device/auth`.
pub const DEFAULT_CLIENT_ID: &str = "cnb_cli";

fn state_dir() -> Result<PathBuf> {
    let home = dirs::home_dir().ok_or_else(|| Error::Io {
        message: "could not determine home directory".into(),
        source: std::io::Error::new(std::io::ErrorKind::NotFound, "$HOME is unset"),
    })?;
    Ok(home.join(".cnb"))
}

/// Overridable for tests via `CNB_CONFIG_DIR`.
pub fn config_dir() -> Result<PathBuf> {
    if let Ok(dir) = std::env::var("CNB_CONFIG_DIR") {
        let p = PathBuf::from(dir);
        if !p.as_os_str().is_empty() {
            return Ok(p);
        }
    }
    state_dir()
}

pub fn config_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("config.yml"))
}

/// Shared multi-host credential file (`~/.cnb/token`), matching official `@cnbcool/cnb-cli`.
pub fn token_path(_host: &str) -> Result<PathBuf> {
    primary_token_path()
}

pub fn primary_token_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("token"))
}

fn legacy_token_path(host: &str) -> Result<Option<PathBuf>> {
    let norm = normalize_host(host);
    if norm.is_empty() || norm == DEFAULT_HOST {
        return Ok(None);
    }
    let safe = norm.replace(['/', '\\', ':'], "_");
    Ok(Some(config_dir()?.join(format!("token-{safe}"))))
}

/// Normalize a CNB platform or API host into its canonical host[:port] key.
///
/// Examples:
/// * `"https://cnb.cool/"` -> `"cnb.cool"`
/// * `"api.cnb.cool"` -> `"cnb.cool"`
/// * `"cnb.example.com:8080"` -> `"cnb.example.com:8080"`
pub fn normalize_host(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let host_port = without_scheme
        .split('/')
        .next()
        .unwrap_or(without_scheme)
        .trim()
        .to_lowercase();
    host_port
        .strip_prefix("api.")
        .unwrap_or(&host_port)
        .to_string()
}

// ---------------------------------------------------------------------------
// Workspace compute + image reuse profiles
// ---------------------------------------------------------------------------

/// Reusable cloud-native workspace compute & container image preset stored in
/// `~/.cnb/config.yml` under `profiles.<name>`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceProfile {
    /// Prebuilt container image (e.g. `docker.cnb.cool/org/repo/dev-env:latest` or `@repo:tag`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,

    /// Repository-relative Dockerfile for content-hashed `docker.build` reuse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dockerfile: Option<String>,

    /// Files participating in `docker.build.by` / `versionBy` cache key calculation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cache_by: Vec<String>,

    /// Node cache volume declarations (`docker.volumes`, e.g. `/root/.cargo:copy-on-write`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub volumes: Vec<String>,

    /// Node architecture (`amd64` or `arm64`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,

    /// Requested CPU cores (`1..=64` on amd64, `1..=16` on arm64).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpus: Option<u32>,

    /// Enable GPU runner (`true` -> `cnb:arch:amd64:gpu`, or explicit `"l40"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<String>,

    /// Inject Docker-in-Docker service (`services: [docker]`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub dind: bool,

    /// Idle keep-alive timeout (`keepAliveTimeout`, e.g. `30m`, `2h`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_alive: Option<String>,

    /// Preferred IDE client to launch (`vscode`, `cursor`, `zed`, `antigravity`, `web`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ide: Option<String>,

    /// Environment variables passed to the workspace pipeline.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

// ---------------------------------------------------------------------------
// config.yml
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Config {
    /// Hostname of the CNB instance, e.g. `cnb.cool`.
    #[serde(default = "default_host")]
    pub host: String,

    /// Browser used by `cnb auth login`; empty means auto-detect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<String>,

    /// Protocol for git operations; CNB only supports https.
    #[serde(default = "default_git_protocol")]
    pub git_protocol: String,

    /// Editor invoked for bodies/titles, e.g. `vim`. Falls back to `$EDITOR`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor: Option<String>,

    /// Default pager; empty disables paging.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pager: Option<String>,

    /// When true, non-TTY output omits ANSI colour.
    #[serde(default)]
    pub no_color: bool,

    /// Named workspace compute & image reuse presets.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub profiles: BTreeMap<String, WorkspaceProfile>,

    /// Extra user keys, preserved verbatim on write.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

fn default_host() -> String {
    DEFAULT_HOST.to_string()
}

fn default_git_protocol() -> String {
    "https".to_string()
}

impl Config {
    /// Config with env-var overrides applied. `CNB_HOST` wins over the file.
    pub fn load() -> Result<Self> {
        let mut cfg = read_config_file()?.unwrap_or_default();
        if let Ok(host) = std::env::var("CNB_HOST") {
            let norm = normalize_host(&host);
            if !norm.is_empty() {
                cfg.host = norm;
            }
        }
        if cfg.host.trim().is_empty() {
            cfg.host = DEFAULT_HOST.to_string();
        } else {
            cfg.host = normalize_host(&cfg.host);
        }
        if cfg.git_protocol.is_empty() {
            cfg.git_protocol = default_git_protocol();
        }
        Ok(cfg)
    }

    /// API base URL derived from the configured host, overridable by
    /// `CNB_API_ENDPOINT`.
    pub fn api_endpoint(&self) -> String {
        if let Ok(ep) = std::env::var("CNB_API_ENDPOINT") {
            let ep = ep.trim().trim_end_matches('/');
            if !ep.is_empty() {
                return ep.to_string();
            }
        }
        if self.host == DEFAULT_HOST {
            return DEFAULT_API.to_string();
        }
        if self.host.starts_with("127.0.0.1") || self.host.starts_with("localhost") {
            return format!("http://{}", self.host);
        }
        format!("https://api.{}", self.host)
    }

    /// Web origin, e.g. `https://cnb.cool`.
    pub fn base_url(&self) -> String {
        if let Ok(ep) = std::env::var("CNB_API_ENDPOINT") {
            let ep = ep.trim().trim_end_matches('/');
            if let Some(rest) = ep.strip_prefix("https://api.") {
                return format!("https://{rest}");
            }
            if let Some(rest) = ep.strip_prefix("http://api.") {
                return format!("http://{rest}");
            }
            if ep.starts_with("http://127.0.0.1") || ep.starts_with("http://localhost") {
                return ep.to_string();
            }
        }
        if self.host.starts_with("127.0.0.1") || self.host.starts_with("localhost") {
            return format!("http://{}", self.host);
        }
        format!("https://{}", self.host)
    }

    /// Where the browser must go to complete a device authorization.
    pub fn oauth_base(&self) -> String {
        self.base_url()
    }

    pub fn save(&self) -> Result<()> {
        let path = config_path()?;
        let body = serde_yaml::to_string(self).map_err(|e| Error::Decode {
            what: "config".into(),
            message: e.to_string(),
        })?;
        write_private_atomic(&path, &body)
    }
}

fn read_config_file() -> Result<Option<Config>> {
    let path = config_path()?;
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&path)?;
    if raw.trim().is_empty() {
        return Ok(None);
    }
    let cfg: Config = serde_yaml::from_str(&raw).map_err(|e| Error::Decode {
        what: format!("config file {}", path.display()),
        message: e.to_string(),
    })?;
    Ok(Some(cfg))
}

// ---------------------------------------------------------------------------
// credentials (`~/.cnb/token` multi-host `auths` store)
// ---------------------------------------------------------------------------

/// Multi-host envelope written by `@cnbcool/cnb-cli@1.25+`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct TokenFileEnvelope {
    #[serde(default)]
    auths: BTreeMap<String, Credential>,
}

/// A stored OAuth2 token plus the context needed to refresh it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Credential {
    pub access_token: String,

    /// Refresh token; presence determines whether automatic renewal is possible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,

    /// Absolute UNIX timestamp (seconds) when `access_token` expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_type: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,

    /// Origin this token was issued for, e.g. `https://cnb.cool`. The official
    /// `@cnbcool/cnb-cli` uses this field to infer the owning host.
    #[serde(default = "default_platform_url")]
    pub platform_url: String,

    /// OAuth2 client id used to obtain it.
    #[serde(default = "default_client_id")]
    pub client_id: String,

    /// Login or API URL cached at login time. Written by the official CLI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_host: Option<String>,

    /// Cached display name, refreshed by `cnb auth status`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
}

fn default_platform_url() -> String {
    "https://cnb.cool".to_string()
}

fn default_client_id() -> String {
    DEFAULT_CLIENT_ID.to_string()
}

impl Credential {
    /// True when `expires_at` is known and within `leeway` seconds of now.
    pub fn is_expired(&self, leeway_secs: i64) -> bool {
        match self.expires_at {
            Some(ts) => now_secs() + leeway_secs >= ts,
            None => false,
        }
    }

    pub fn can_refresh(&self) -> bool {
        self.refresh_token
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty())
    }

    fn inferred_host(&self) -> Option<String> {
        for candidate in [Some(self.platform_url.as_str()), self.login_host.as_deref()]
            .into_iter()
            .flatten()
        {
            let norm = normalize_host(candidate);
            if !norm.is_empty() {
                return Some(norm);
            }
        }
        None
    }
}

pub(crate) fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Parse a token file payload supporting:
/// 1. Multi-host `{"auths": {"cnb.cool": {...}}}` (official CLI v1.25+)
/// 2. Legacy flat `{"access_token": "...", ...}`
/// 3. Bare plaintext token string
fn parse_token_store_str(
    raw: &str,
    path: &Path,
    fallback_host: &str,
) -> Result<BTreeMap<String, Credential>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(BTreeMap::new());
    }
    if !trimmed.starts_with('{') {
        let host = normalize_host(fallback_host);
        let host = if host.is_empty() {
            DEFAULT_HOST.to_string()
        } else {
            host
        };
        let mut map = BTreeMap::new();
        map.insert(
            host.clone(),
            Credential {
                access_token: trimmed.to_string(),
                refresh_token: None,
                expires_at: None,
                token_type: Some("bearer".into()),
                scope: None,
                platform_url: format!("https://{host}"),
                client_id: DEFAULT_CLIENT_ID.to_string(),
                login_host: None,
                login: None,
            },
        );
        return Ok(map);
    }

    let value: serde_json::Value = serde_json::from_str(trimmed).map_err(|e| Error::Decode {
        what: format!("credential file {}", path.display()),
        message: e.to_string(),
    })?;

    if let Some(auths_val) = value.get("auths") {
        if auths_val.is_object() {
            let raw_map: BTreeMap<String, Credential> = serde_json::from_value(auths_val.clone())
                .map_err(|e| Error::Decode {
                what: format!("credential file {}", path.display()),
                message: e.to_string(),
            })?;
            let mut normalized = BTreeMap::new();
            for (k, v) in raw_map {
                let hk = normalize_host(&k);
                if !hk.is_empty() && !v.access_token.trim().is_empty() {
                    normalized.insert(hk, v);
                }
            }
            return Ok(normalized);
        }
    }

    // Legacy single-credential object.
    let cred: Credential = serde_json::from_value(value).map_err(|e| Error::Decode {
        what: format!("credential file {}", path.display()),
        message: e.to_string(),
    })?;
    let mut map = BTreeMap::new();
    if !cred.access_token.trim().is_empty() {
        let host = cred
            .inferred_host()
            .unwrap_or_else(|| normalize_host(fallback_host));
        let host = if host.is_empty() {
            DEFAULT_HOST.to_string()
        } else {
            host
        };
        map.insert(host, cred);
    }
    Ok(map)
}

/// Load all stored host credentials from `~/.cnb/token`.
pub fn load_all_credentials() -> Result<BTreeMap<String, Credential>> {
    let path = primary_token_path()?;
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let raw = std::fs::read_to_string(&path)?;
    parse_token_store_str(&raw, &path, DEFAULT_HOST)
}

/// Return all hostnames that currently have stored credentials on disk.
pub fn known_authenticated_hosts() -> Result<Vec<String>> {
    Ok(load_all_credentials()?.into_keys().collect())
}

pub fn load_credential(host: &str) -> Result<Option<Credential>> {
    let norm = normalize_host(host);
    let target = if norm.is_empty() {
        DEFAULT_HOST.to_string()
    } else {
        norm
    };

    let store = load_all_credentials()?;
    if let Some(cred) = store.get(&target) {
        return Ok(Some(cred.clone()));
    }

    // Fallback to legacy `~/.cnb/token-<host>` written by older Rust builds.
    if let Some(legacy) = legacy_token_path(&target)? {
        if legacy.exists() {
            let raw = std::fs::read_to_string(&legacy)?;
            let mut legacy_map = parse_token_store_str(&raw, &legacy, &target)?;
            if let Some(cred) = legacy_map.remove(&target) {
                return Ok(Some(cred));
            }
        }
    }
    Ok(None)
}

pub fn save_credential(host: &str, cred: &Credential) -> Result<()> {
    let norm = normalize_host(host);
    let target = if norm.is_empty() {
        DEFAULT_HOST.to_string()
    } else {
        norm
    };

    let mut store = load_all_credentials().unwrap_or_default();
    let mut entry = cred.clone();
    if entry.platform_url.trim().is_empty() {
        entry.platform_url = format!("https://{target}");
    }
    store.insert(target, entry);

    let path = primary_token_path()?;
    let envelope = TokenFileEnvelope { auths: store };
    let body = serde_json::to_string_pretty(&envelope)?;
    write_private_atomic(&path, &body)
}

pub fn delete_credential(host: &str) -> Result<bool> {
    let norm = normalize_host(host);
    let target = if norm.is_empty() {
        DEFAULT_HOST.to_string()
    } else {
        norm
    };

    let mut removed = false;
    let path = primary_token_path()?;
    if path.exists() {
        let mut store = load_all_credentials()?;
        if store.remove(&target).is_some() {
            removed = true;
            if store.is_empty() {
                std::fs::remove_file(&path)?;
            } else {
                let envelope = TokenFileEnvelope { auths: store };
                write_private_atomic(&path, &serde_json::to_string_pretty(&envelope)?)?;
            }
        }
    }

    if let Some(legacy) = legacy_token_path(&target)? {
        if legacy.exists() {
            std::fs::remove_file(&legacy)?;
            removed = true;
        }
    }
    Ok(removed)
}

/// Remove credentials for every host in `~/.cnb/token`.
pub fn delete_all_credentials() -> Result<usize> {
    let path = primary_token_path()?;
    if !path.exists() {
        return Ok(0);
    }
    let count = load_all_credentials().map(|m| m.len()).unwrap_or(1);
    std::fs::remove_file(&path)?;
    Ok(count)
}

fn write_private_atomic(path: &Path, body: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("state");
    let tmp = path.with_file_name(format!(".{file_name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, body)?;
    set_private(&tmp);
    std::fs::rename(&tmp, path)?;
    set_private(path);
    Ok(())
}

/// Best-effort `chmod 600`; ignored on platforms without unix permissions.
#[cfg(unix)]
fn set_private(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn set_private(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trips_through_yaml_with_profiles() {
        let mut profiles = BTreeMap::new();
        profiles.insert(
            "gpu-dev".to_string(),
            WorkspaceProfile {
                image: Some("docker.cnb.cool/org/repo/dev:cuda".into()),
                cpus: Some(16),
                gpu: Some("l40".into()),
                dind: true,
                volumes: vec!["/root/.cache/pip:copy-on-write".into()],
                ..WorkspaceProfile::default()
            },
        );
        let cfg = Config {
            host: "cnb.cool".into(),
            browser: None,
            git_protocol: "https".into(),
            editor: Some("vim".into()),
            pager: None,
            no_color: true,
            profiles,
            extra: BTreeMap::new(),
        };
        let yaml = serde_yaml::to_string(&cfg).unwrap();
        let back: Config = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(cfg, back);
    }

    #[test]
    fn normalize_host_handles_urls_ports_and_api_prefix() {
        assert_eq!(normalize_host("https://cnb.cool/"), "cnb.cool");
        assert_eq!(normalize_host("api.cnb.cool"), "cnb.cool");
        assert_eq!(
            normalize_host("https://api.cnb.example.com:8443/v1"),
            "cnb.example.com:8443"
        );
    }

    #[test]
    fn api_endpoint_derives_from_host() {
        let cfg = Config {
            host: "example.com".into(),
            ..Config::default()
        };
        assert_eq!(cfg.api_endpoint(), "https://api.example.com");
        assert_eq!(cfg.base_url(), "https://example.com");
    }

    #[test]
    fn expiry_respects_leeway() {
        let cred = Credential {
            access_token: "t".into(),
            refresh_token: Some("r".into()),
            expires_at: Some(now_secs() + 600),
            token_type: None,
            scope: None,
            platform_url: "https://cnb.cool".into(),
            client_id: DEFAULT_CLIENT_ID.into(),
            login_host: None,
            login: None,
        };
        assert!(!cred.is_expired(30));
        assert!(cred.is_expired(601));
        assert!(cred.can_refresh());
    }

    #[test]
    fn credential_deserializes_without_optional_fields() {
        let raw = r#"{"access_token":"abc"}"#;
        let cred: Credential = serde_json::from_str(raw).unwrap();
        assert_eq!(cred.access_token, "abc");
        assert_eq!(cred.platform_url, "https://cnb.cool");
        assert_eq!(cred.client_id, DEFAULT_CLIENT_ID);
        assert!(!cred.can_refresh());
        assert!(!cred.is_expired(60));
    }

    #[test]
    fn parses_official_multi_host_auths_envelope_and_legacy_formats() {
        let official = r#"{
          "auths": {
            "cnb.cool": {
              "access_token": "tok_main",
              "refresh_token": "ref_main",
              "expires_at": 1800000000,
              "platform_url": "https://cnb.cool",
              "client_id": "cnb_cli"
            },
            "cnb.corp.internal:8080": {
              "access_token": "tok_corp",
              "platform_url": "https://cnb.corp.internal:8080"
            }
          }
        }"#;
        let map = parse_token_store_str(official, Path::new("token"), DEFAULT_HOST).unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(map["cnb.cool"].access_token, "tok_main");
        assert_eq!(map["cnb.corp.internal:8080"].access_token, "tok_corp");

        // Legacy flat JSON object
        let flat = r#"{"access_token":"legacy_tok","platform_url":"https://priv.example.com"}"#;
        let flat_map = parse_token_store_str(flat, Path::new("token"), DEFAULT_HOST).unwrap();
        assert_eq!(flat_map["priv.example.com"].access_token, "legacy_tok");

        // Bare plaintext token
        let bare_map =
            parse_token_store_str("bare_secret\n", Path::new("token"), DEFAULT_HOST).unwrap();
        assert_eq!(bare_map["cnb.cool"].access_token, "bare_secret");
    }
}
