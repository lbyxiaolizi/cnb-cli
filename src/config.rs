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
//! `~/.cnb/token` uses the multi-host `{"auths": {"<host>": {...}}}` JSON
//! envelope written by `@cnbcool/cnb-cli@1.25+`, while transparently reading
//! older flat JSON credentials, bare plaintext token files, and legacy
//! `~/.cnb/token-<host>` files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{env, fs, io, process};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::error::{Error, Result};
use crate::time;

pub const DEFAULT_HOST: &str = "cnb.cool";
pub const DEFAULT_API: &str = "https://api.cnb.cool";
/// Public OAuth2 client id used by the official `cnb` CLI.
pub const DEFAULT_CLIENT_ID: &str = "cnb_cli";

fn state_dir() -> Result<PathBuf> {
    let home = dirs::home_dir().ok_or_else(|| Error::Io {
        message: "could not determine home directory".into(),
        source: io::Error::new(io::ErrorKind::NotFound, "$HOME is unset"),
    })?;
    Ok(home.join(".cnb"))
}

/// Overridable for tests via `CNB_CONFIG_DIR`.
pub fn config_dir() -> Result<PathBuf> {
    if let Ok(dir) = env::var("CNB_CONFIG_DIR") {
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

/// Shared multi-host credential file (`~/.cnb/token`).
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

/// Normalize a CNB platform or API host into its canonical `host[:port]` key.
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
    let host_port = host_port.strip_suffix(":443").unwrap_or(&host_port);
    host_port
        .strip_prefix("api.")
        .unwrap_or(host_port)
        .to_string()
}

/// Return `true` only when `raw` refers to an exact loopback host (`localhost`,
/// `127.0.0.1`, or `[::1]`) with an optional numeric `:<port>`.
pub fn is_loopback_host(raw: &str) -> bool {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return false;
    }
    let without_scheme = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .unwrap_or(trimmed);
    let host_port = without_scheme
        .split('/')
        .next()
        .unwrap_or(without_scheme)
        .trim()
        .to_ascii_lowercase();
    let (host_only, port_opt) = if let Some(rest) = host_port.strip_prefix('[') {
        match rest.split_once(']') {
            Some((ipv6, "")) => (format!("[{ipv6}]"), None),
            Some((ipv6, tail)) => match tail.strip_prefix(':') {
                Some(p) => (format!("[{ipv6}]"), Some(p)),
                None => return false,
            },
            None => return false,
        }
    } else {
        match host_port.split_once(':') {
            Some((h, p)) => (h.to_string(), Some(p)),
            None => (host_port, None),
        }
    };
    if let Some(p) = port_opt
        && (p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    matches!(host_only.as_str(), "localhost" | "127.0.0.1" | "[::1]")
}

fn canonical_host_or_default(host: &str) -> String {
    let norm = normalize_host(host);
    if norm.is_empty() {
        DEFAULT_HOST.to_string()
    } else {
        norm
    }
}

/// Reusable cloud-native workspace compute and image preset stored under
/// `profiles.<name>` in `~/.cnb/config.yml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkspaceProfile {
    /// Prebuilt container image (e.g. `docker.cnb.cool/org/repo/dev-env:latest` or `@repo:tag`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,

    /// Repository-relative Dockerfile for content-hashed `docker.build` reuse.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dockerfile: Option<String>,

    /// Files participating in `docker.build.by` / `versionBy` cache key calculation.
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub cache_by: Vec<String>,

    /// Node cache volume declarations (`docker.volumes`, e.g. `/root/.cargo:copy-on-write`).
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub volumes: Vec<String>,

    /// Node architecture (`amd64` or `arm64`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,

    /// Requested CPU cores (`1..=64` on amd64, `1..=16` on arm64).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpus: Option<u32>,

    /// Enable GPU runner (`true` -> `cnb:arch:amd64:gpu`, or explicit `"l40"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu: Option<String>,

    /// Inject Docker-in-Docker service (`services: [docker]`).
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "is_false"
    )]
    pub dind: bool,

    /// Idle keep-alive timeout (`keepAliveTimeout`, e.g. `30m`, `2h`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep_alive: Option<String>,

    /// Preferred IDE client to launch (`vscode`, `cursor`, `zed`, `antigravity`, `web`, ...).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ide: Option<String>,

    /// Environment variables passed to the workspace pipeline.
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub env: BTreeMap<String, String>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn deserialize_null_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    /// Hostname of the CNB instance, e.g. `cnb.cool`.
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub host: String,

    /// Browser used by `cnb auth login`; empty means auto-detect.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser: Option<String>,

    /// Protocol for git operations; CNB only supports https.
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub git_protocol: String,

    /// Editor invoked for bodies/titles, e.g. `vim`. Falls back to `$EDITOR`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editor: Option<String>,

    /// Default pager; empty disables paging.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pager: Option<String>,

    /// Default output format (`auto`, `table`, `tsv`, or `json`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,

    /// When true, output omits ANSI color.
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub no_color: bool,

    /// Named workspace compute and image reuse presets.
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub profiles: BTreeMap<String, WorkspaceProfile>,

    /// Extra user keys preserved verbatim on write.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            host: DEFAULT_HOST.to_string(),
            browser: None,
            git_protocol: "https".to_string(),
            editor: None,
            pager: None,
            format: None,
            no_color: false,
            profiles: BTreeMap::new(),
            extra: BTreeMap::new(),
        }
    }
}

impl Config {
    /// Load configuration from disk without applying `CNB_HOST` or CLI flag overrides.
    pub fn load_raw() -> Result<Self> {
        let mut cfg = read_config_file()?.unwrap_or_default();
        cfg.host = canonical_host_or_default(&cfg.host);
        if cfg.git_protocol.is_empty() {
            cfg.git_protocol = "https".to_string();
        }
        Ok(cfg)
    }

    /// Load configuration with env-var overrides applied (`CNB_HOST` wins).
    pub fn load() -> Result<Self> {
        let mut cfg = Self::load_raw()?;
        if let Ok(host) = env::var("CNB_HOST") {
            let norm = normalize_host(&host);
            if !norm.is_empty() {
                cfg.host = norm;
            }
        }
        Ok(cfg)
    }

    /// API base URL derived from the configured host, overridable by
    /// `CNB_API_ENDPOINT`.
    pub fn api_endpoint(&self) -> String {
        if let Ok(ep) = env::var("CNB_API_ENDPOINT") {
            let ep = ep.trim().trim_end_matches('/');
            if !ep.is_empty() {
                return ep.to_string();
            }
        }
        if self.host == DEFAULT_HOST {
            return DEFAULT_API.to_string();
        }
        if is_loopback_host(&self.host) {
            return format!("http://{}", self.host);
        }
        format!("https://api.{}", self.host)
    }

    /// Web origin, e.g. `https://cnb.cool`.
    pub fn base_url(&self) -> String {
        if let Ok(ep) = env::var("CNB_API_ENDPOINT") {
            let ep = ep.trim().trim_end_matches('/');
            if let Some(rest) = ep.strip_prefix("https://api.") {
                return format!("https://{rest}");
            }
            if let Some(rest) = ep.strip_prefix("http://api.") {
                return format!("http://{rest}");
            }
            if ep.starts_with("http://") && is_loopback_host(ep) {
                return ep.to_string();
            }
        }
        if is_loopback_host(&self.host) {
            return format!("http://{}", self.host);
        }
        format!("https://{}", self.host)
    }

    /// Where the browser goes to complete a device authorization.
    pub fn oauth_base(&self) -> String {
        self.base_url()
    }

    pub fn save(&self) -> Result<()> {
        let path = config_path()?;
        let body = serde_saphyr::to_string(self).map_err(|err| Error::Decode {
            what: "config".into(),
            message: err.to_string(),
        })?;
        write_private_atomic(&path, &body)
    }
}

/// Parse an output format string (`auto`, `table`, `tsv`, or `json`).
pub fn parse_output_format(raw: &str) -> Result<crate::output::Format> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok(crate::output::Format::Auto),
        "table" => Ok(crate::output::Format::Table),
        "tsv" => Ok(crate::output::Format::Tsv),
        "json" => Ok(crate::output::Format::Json),
        other => Err(Error::Usage {
            message: format!(
                "invalid output format \"{other}\": expected \"auto\", \"table\", \"tsv\", or \"json\""
            ),
        }),
    }
}

fn parse_config_str(raw: &str, display_path: &Path) -> Result<Option<Config>> {
    if raw.trim().is_empty() {
        return Ok(None);
    }
    serde_saphyr::from_str::<Option<Config>>(raw).map_err(|err| Error::Decode {
        what: format!("config file {}", display_path.display()),
        message: err.to_string(),
    })
}

fn read_config_file() -> Result<Option<Config>> {
    let path = config_path()?;
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&path)?;
    parse_config_str(&raw, &path)
}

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

    /// Origin this token was issued for, used by `@cnbcool/cnb-cli` to infer the owning host.
    #[serde(default = "default_platform_url")]
    pub platform_url: String,

    /// OAuth2 client id used to obtain it.
    #[serde(default = "default_client_id")]
    pub client_id: String,

    /// Login or API URL cached at login time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_host: Option<String>,

    /// Cached display name refreshed by `cnb auth status`.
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
    /// True when `expires_at` is known and within `leeway_secs` seconds of now.
    pub fn is_expired(&self, leeway_secs: i64) -> bool {
        self.expires_at
            .is_some_and(|ts| time::now_secs() + leeway_secs >= ts)
    }

    pub fn can_refresh(&self) -> bool {
        self.refresh_token
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty())
    }

    fn inferred_host(&self) -> Option<String> {
        [Some(self.platform_url.as_str()), self.login_host.as_deref()]
            .into_iter()
            .flatten()
            .map(normalize_host)
            .find(|norm| !norm.is_empty())
    }
}

/// Parse a token file supporting the v1.25+ multi-host `auths` envelope,
/// legacy flat JSON objects, and bare plaintext token strings.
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
        let host = canonical_host_or_default(fallback_host);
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

    let decode_err = |err: serde_json::Error| Error::Decode {
        what: format!("credential file {}", path.display()),
        message: err.to_string(),
    };
    let value: Value = serde_json::from_str(trimmed).map_err(decode_err)?;

    if let Some(auths_val) = value.get("auths").filter(|v| v.is_object()) {
        let raw_map: BTreeMap<String, Credential> =
            serde_json::from_value(auths_val.clone()).map_err(decode_err)?;
        let normalized = raw_map
            .into_iter()
            .filter_map(|(k, v)| {
                let hk = normalize_host(&k);
                (!hk.is_empty() && !v.access_token.trim().is_empty()).then_some((hk, v))
            })
            .collect();
        return Ok(normalized);
    }

    let cred: Credential = serde_json::from_value(value).map_err(decode_err)?;
    let mut map = BTreeMap::new();
    if !cred.access_token.trim().is_empty() {
        let host = cred
            .inferred_host()
            .unwrap_or_else(|| canonical_host_or_default(fallback_host));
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
    let raw = fs::read_to_string(&path)?;
    parse_token_store_str(&raw, &path, DEFAULT_HOST)
}

/// Return all hostnames that currently have stored credentials on disk.
pub fn known_authenticated_hosts() -> Result<Vec<String>> {
    Ok(load_all_credentials()?.into_keys().collect())
}

pub fn load_credential(host: &str) -> Result<Option<Credential>> {
    let target = canonical_host_or_default(host);
    let store = load_all_credentials()?;
    if let Some(cred) = store.get(&target) {
        return Ok(Some(cred.clone()));
    }

    // Fallback to legacy `~/.cnb/token-<host>` files from older builds.
    if let Some(legacy) = legacy_token_path(&target)?
        && legacy.exists()
    {
        let raw = fs::read_to_string(&legacy)?;
        let mut legacy_map = parse_token_store_str(&raw, &legacy, &target)?;
        if let Some(cred) = legacy_map.remove(&target) {
            return Ok(Some(cred));
        }
    }
    Ok(None)
}

pub fn save_credential(host: &str, cred: &Credential) -> Result<()> {
    let target = canonical_host_or_default(host);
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
    let target = canonical_host_or_default(host);
    let mut removed = false;
    let path = primary_token_path()?;
    if path.exists() {
        let mut store = load_all_credentials()?;
        if store.remove(&target).is_some() {
            removed = true;
            if store.is_empty() {
                fs::remove_file(&path)?;
            } else {
                let envelope = TokenFileEnvelope { auths: store };
                write_private_atomic(&path, &serde_json::to_string_pretty(&envelope)?)?;
            }
        }
    }

    if let Some(legacy) = legacy_token_path(&target)?
        && legacy.exists()
    {
        fs::remove_file(&legacy)?;
        removed = true;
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
    fs::remove_file(&path)?;
    Ok(count)
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn write_private_atomic(path: &Path, body: &str) -> Result<()> {
    use std::io::Write;

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("state");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".{file_name}.{}.{seq}.tmp", process::id()));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp)?;
    if let Err(err) = file
        .write_all(body.as_bytes())
        .and_then(|()| file.sync_all())
    {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    drop(file);
    set_private(&tmp);
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    set_private(path);
    Ok(())
}

#[cfg(unix)]
fn set_private(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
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
            format: None,
            no_color: true,
            profiles,
            extra: BTreeMap::new(),
        };
        let yaml = serde_saphyr::to_string(&cfg).unwrap();
        let back: Config = serde_saphyr::from_str(&yaml).unwrap();
        assert_eq!(cfg, back);
    }

    #[test]
    fn parse_output_format_accepts_all_documented_modes() {
        assert_eq!(
            parse_output_format("auto").unwrap(),
            crate::output::Format::Auto
        );
        assert_eq!(
            parse_output_format("table").unwrap(),
            crate::output::Format::Table
        );
        assert_eq!(
            parse_output_format(" TSV ").unwrap(),
            crate::output::Format::Tsv
        );
        assert_eq!(
            parse_output_format(" JSON ").unwrap(),
            crate::output::Format::Json
        );
        assert!(parse_output_format("xml").is_err());
    }

    #[test]
    fn empty_and_nullable_yaml_deserialize_to_default_config() {
        for doc in ["", "# comment only\n", "~\n", "null\n", "---\n"] {
            let parsed = parse_config_str(doc, Path::new("config.yml")).unwrap();
            assert!(parsed.is_none(), "expected None for {doc:?}");
        }
        let nullable = parse_config_str(
            "host:\ngit_protocol:\nno_color:\nprofiles:\n",
            Path::new("config.yml"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(canonical_host_or_default(&nullable.host), DEFAULT_HOST);
        assert!(nullable.profiles.is_empty());
        assert!(!nullable.no_color);
    }

    #[test]
    fn normalize_host_handles_urls_ports_default_443_and_api_prefix() {
        assert_eq!(normalize_host("https://cnb.cool/"), "cnb.cool");
        assert_eq!(normalize_host("cnb.cool:443"), "cnb.cool");
        assert_eq!(normalize_host("https://api.cnb.cool:443/"), "cnb.cool");
        assert_eq!(normalize_host("api.cnb.cool"), "cnb.cool");
        assert_eq!(
            normalize_host("https://api.cnb.example.com:8443/v1"),
            "cnb.example.com:8443"
        );
    }

    #[test]
    fn is_loopback_host_rejects_subdomain_spoofing() {
        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host("localhost:8080"));
        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("127.0.0.1:57408"));
        assert!(is_loopback_host("[::1]"));
        assert!(is_loopback_host("[::1]:9000"));
        assert!(is_loopback_host("http://127.0.0.1:8080/api"));

        assert!(!is_loopback_host("localhost.evil.com"));
        assert!(!is_loopback_host("localhost.evil.com:8080"));
        assert!(!is_loopback_host("127.0.0.1.nip.io"));
        assert!(!is_loopback_host("cnb.cool"));
        assert!(!is_loopback_host(""));

        let spoof_cfg = Config {
            host: "localhost.corp.example.com".into(),
            ..Config::default()
        };
        assert_eq!(
            spoof_cfg.api_endpoint(),
            "https://api.localhost.corp.example.com"
        );
        assert_eq!(spoof_cfg.base_url(), "https://localhost.corp.example.com");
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
            expires_at: Some(time::now_secs() + 600),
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

        let flat = r#"{"access_token":"legacy_tok","platform_url":"https://priv.example.com"}"#;
        let flat_map = parse_token_store_str(flat, Path::new("token"), DEFAULT_HOST).unwrap();
        assert_eq!(flat_map["priv.example.com"].access_token, "legacy_tok");

        let bare_map =
            parse_token_store_str("bare_secret\n", Path::new("token"), DEFAULT_HOST).unwrap();
        assert_eq!(bare_map["cnb.cool"].access_token, "bare_secret");
    }
}
