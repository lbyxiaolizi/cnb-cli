//! Release asset download, three-step upload, and deletion.

use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::args::{DeleteAssetArgs, DownloadArgs, UploadArgs};
use super::{fetch_by_tag, fetch_release};
use crate::api::client;
use crate::api::model::{Release, ReleaseAsset};
use crate::cmd::util;
use crate::context::Context;
use crate::error::{Error, Result};

#[derive(Debug, Clone, Serialize)]
struct UploadUrlForm {
    asset_name: String,
    size: i64,
    overwrite: bool,
    ttl: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct UploadUrlResponse {
    upload_url: Option<String>,
    verify_url: Option<String>,
}

pub(super) async fn download(args: &DownloadArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let release = fetch_by_tag(ctx, &repo, &args.tag).await?;

    let selected: Vec<&ReleaseAsset> = match &args.pattern {
        Some(pattern) => release
            .assets
            .iter()
            .filter(|a| a.name.as_deref().is_some_and(|n| matches_glob(pattern, n)))
            .collect(),
        None => release.assets.iter().collect(),
    };

    if selected.is_empty() {
        let what = args
            .pattern
            .as_deref()
            .map(|p| format!(" matching \"{p}\""))
            .unwrap_or_default();
        return Err(Error::Usage {
            message: format!("release {} has no assets{what}", args.tag),
        });
    }

    for asset in &selected {
        validate_asset_filename(asset.name.as_deref().unwrap_or_default())?;
    }

    util::confirm_destructive(
        args.yes || selected.len() <= 1,
        &format!("Download {} assets to disk?", selected.len()),
    )?;

    let dir = PathBuf::from(args.dir.as_deref().unwrap_or("."));
    if !dir.as_os_str().is_empty() {
        fs::create_dir_all(&dir).map_err(|source| Error::Io {
            message: format!("could not create {}", dir.display()),
            source,
        })?;
    }

    for asset in selected {
        let name = validate_asset_filename(asset.name.as_deref().unwrap_or_default())?;
        let path = ctx.repo_path(
            &repo,
            &format!(
                "releases/download/{}/{}",
                util::encode_segment(&args.tag),
                util::encode_segment(name)
            ),
        );
        let bytes = ctx.client.get_bytes(&path, &[]).await?;
        let target = dir.join(name);
        fs::write(&target, &bytes).map_err(|source| Error::Io {
            message: format!("could not write {}", target.display()),
            source,
        })?;
        ctx.out.note(format!(
            "downloaded {} ({} bytes)",
            target.display(),
            bytes.len()
        ));
    }

    Ok(())
}

// Three-step upload: request pre-signed URL, PUT raw bytes without CNB bearer token, then confirm via `verify_url` segments
pub(super) async fn upload(args: &UploadArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let release = fetch_release(ctx, &repo, &args.release).await?;

    let file = PathBuf::from(&args.file);
    let bytes = fs::read(&file).map_err(|source| Error::Io {
        message: format!("could not read {}", file.display()),
        source,
    })?;
    let asset_name = match &args.name {
        Some(n) => n.clone(),
        None => file
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .ok_or_else(|| Error::Usage {
                message: format!("could not determine a name for {}", file.display()),
            })?,
    };
    let ttl = args.ttl.unwrap_or(0);
    if !(0..=180).contains(&ttl) {
        return Err(Error::Usage {
            message: format!("--ttl must be between 0 and 180 days, got {ttl}"),
        });
    }

    let form = UploadUrlForm {
        asset_name: asset_name.clone(),
        size: bytes.len() as i64,
        overwrite: args.overwrite,
        ttl,
    };

    let url_path = ctx.repo_path(
        &repo,
        &format!("releases/{}/asset-upload-url", release.id_string()),
    );
    let granted: UploadUrlResponse = ctx.client.post(&url_path, &form).await?;

    let upload_url = granted.upload_url.ok_or_else(|| Error::Decode {
        what: url_path.clone(),
        message: "response has no upload_url".into(),
    })?;
    put_bytes(&upload_url, &bytes).await?;

    let verify_url = granted.verify_url.ok_or_else(|| Error::Decode {
        what: url_path,
        message: "response has no verify_url".into(),
    })?;
    let (token, asset_path) = split_verify_url(&verify_url).ok_or_else(|| Error::Usage {
        message: format!(
            "could not read the upload token from verify_url \"{verify_url}\"; \
             expected .../asset-upload-confirmation/{{token}}/{{asset_path}}"
        ),
    })?;

    let confirm = ctx.repo_path(
        &repo,
        &format!(
            "releases/{}/asset-upload-confirmation/{token}/{asset_path}",
            release.id_string()
        ),
    );
    let _: Value = ctx
        .client
        .post_empty(&format!("{confirm}?ttl={ttl}"))
        .await?;

    ctx.out.note(format!(
        "uploaded {asset_name} to release {} in {repo}",
        release.display_name()
    ));
    Ok(())
}

pub(super) async fn delete_asset(args: &DeleteAssetArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.as_deref()).await?;
    let release = fetch_release(ctx, &repo, &args.release).await?;

    let asset = find_asset(&release, &args.asset).ok_or_else(|| Error::Usage {
        message: format!(
            "release {} has no asset \"{}\"",
            release.display_name(),
            args.asset
        ),
    })?;
    let name = asset.name.as_deref().unwrap_or_default();

    util::confirm_destructive(
        args.yes,
        &format!(
            "Delete asset {name} from release {}?",
            release.display_name()
        ),
    )?;

    let path = ctx.repo_path(
        &repo,
        &format!(
            "releases/{}/assets/{}",
            release.id_string(),
            asset_id_string(asset)
        ),
    );
    ctx.client.delete_empty(&path).await?;
    ctx.out.note(format!(
        "deleted asset {name} from release {} in {repo}",
        release.display_name()
    ));
    Ok(())
}

// Anchor on `asset-upload-confirmation` so a bare host path fails loudly instead of splitting into hostname segments
fn split_verify_url(verify_url: &str) -> Option<(String, String)> {
    const MARKER: &str = "asset-upload-confirmation";
    let path = verify_url.split_once('?').map_or(verify_url, |(p, _)| p);
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let at = segments.iter().rposition(|s| *s == MARKER)?;
    match &segments[at + 1..] {
        [token, asset_path, ..] if !token.is_empty() && !asset_path.is_empty() => {
            Some(((*token).to_string(), (*asset_path).to_string()))
        }
        _ => None,
    }
}

// Bypass `api::client::Client` so the pre-signed object-storage URL never receives the CNB bearer token
async fn put_bytes(url: &str, bytes: &[u8]) -> Result<()> {
    let resp = reqwest::Client::new()
        .put(url)
        .body(bytes.to_vec())
        .send()
        .await
        .map_err(|e| Error::Network {
            message: "asset upload failed".into(),
            detail: e.to_string(),
        })?;
    if resp.status().is_success() {
        return Ok(());
    }
    let status = resp.status().as_u16();
    let body = resp.text().await.unwrap_or_default();
    Err(client::error_from_body(
        status,
        &body,
        Some(url.to_string()),
    ))
}

fn matches_glob(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    let (mut pi, mut ni, mut star, mut match_start) = (0usize, 0usize, None::<usize>, 0usize);

    while ni < n.len() {
        match p.get(pi) {
            Some('*') => {
                star = Some(pi);
                match_start = ni;
                pi += 1;
            }
            Some(&c) if c == '?' || c == n[ni] => {
                pi += 1;
                ni += 1;
            }
            _ => match star {
                Some(s) => {
                    match_start += 1;
                    ni = match_start;
                    pi = s + 1;
                }
                None => return false,
            },
        }
    }

    p[pi..].iter().all(|c| *c == '*')
}

fn find_asset<'a>(release: &'a Release, selector: &str) -> Option<&'a ReleaseAsset> {
    release
        .assets
        .iter()
        .find(|a| asset_id_string(a) == selector || a.name.as_deref() == Some(selector))
}

fn validate_asset_filename(raw: &str) -> Result<&str> {
    if raw.trim().is_empty()
        || raw == "."
        || raw == ".."
        || raw.contains(['/', '\\', ':'])
        || raw.chars().any(char::is_control)
    {
        return Err(Error::Usage {
            message: format!("refusing unsafe release asset filename \"{raw}\""),
        });
    }
    let mut components = Path::new(raw).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Ok(raw),
        _ => Err(Error::Usage {
            message: format!("refusing unsafe release asset filename \"{raw}\""),
        }),
    }
}

fn asset_id_string(asset: &ReleaseAsset) -> String {
    match &asset.id {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_url_splits_and_rejects_missing_marker() {
        let url = "https://api.cnb.cool/foo/bar/-/releases/7/\
                   asset-upload-confirmation/tok-123/dist%2Fapp.tar.gz";
        assert_eq!(
            split_verify_url(url),
            Some(("tok-123".into(), "dist%2Fapp.tar.gz".into()))
        );

        let with_query = "https://api.cnb.cool/foo/bar/-/releases/7/\
                          asset-upload-confirmation/tok-123/app.tar.gz?ttl=30";
        assert_eq!(
            split_verify_url(with_query),
            Some(("tok-123".into(), "app.tar.gz".into()))
        );

        assert!(split_verify_url("https://api.cnb.cool/a/b?ttl=30").is_none());
        assert!(split_verify_url("https://api.cnb.cool/only-one").is_none());
        assert!(split_verify_url("").is_none());
        assert!(split_verify_url("https://api.cnb.cool/asset-upload-confirmation").is_none());
        assert!(split_verify_url("https://api.cnb.cool/asset-upload-confirmation/tok").is_none());
    }

    #[test]
    fn glob_matches_wildcards_and_literals() {
        assert!(matches_glob("*.tar.gz", "app.tar.gz"));
        assert!(!matches_glob("*.tar.gz", "app.zip"));
        assert!(matches_glob("*", "anything"));
        assert!(matches_glob("app-1.?.zip", "app-1.0.zip"));
        assert!(!matches_glob("app-1.?.zip", "app-1.10.zip"));
        assert!(!matches_glob("app.zip", "appXzip"));
        assert!(matches_glob("app.tar.gz", "app.tar.gz"));
        assert!(!matches_glob("app", "app.tar.gz"));
    }

    #[test]
    fn find_asset_matches_id_or_name() {
        let release = Release {
            id: Some(Value::String("1".into())),
            tag_name: Some("v1".into()),
            assets: vec![
                ReleaseAsset {
                    id: Some(Value::String("99".into())),
                    name: Some("app.tar.gz".into()),
                    ..Default::default()
                },
                ReleaseAsset {
                    id: Some(Value::Number(100.into())),
                    name: Some("notes.txt".into()),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            asset_id_string(find_asset(&release, "app.tar.gz").unwrap()),
            "99"
        );
        assert_eq!(asset_id_string(find_asset(&release, "100").unwrap()), "100");
        assert!(find_asset(&release, "missing").is_none());
    }

    #[test]
    fn upload_form_and_response_serde() {
        let form = UploadUrlForm {
            asset_name: "app.tar.gz".into(),
            size: 42,
            overwrite: true,
            ttl: 0,
        };
        let value = serde_json::to_value(&form).unwrap();
        assert_eq!(value["asset_name"], "app.tar.gz");
        assert_eq!(value["size"], 42);
        assert_eq!(value["overwrite"], true);
        assert_eq!(value["ttl"], 0);

        let parsed: UploadUrlResponse = serde_json::from_str("{}").unwrap();
        assert!(parsed.upload_url.is_none());
        assert!(parsed.verify_url.is_none());
    }

    #[test]
    fn asset_filename_validation_blocks_path_traversal() {
        assert_eq!(
            validate_asset_filename("cnb-v0.1.0-aarch64-apple-darwin.tar.gz").unwrap(),
            "cnb-v0.1.0-aarch64-apple-darwin.tar.gz"
        );
        assert_eq!(
            validate_asset_filename("SHA256SUMS.txt").unwrap(),
            "SHA256SUMS.txt"
        );

        for unsafe_name in [
            "",
            "   ",
            ".",
            "..",
            "../../.ssh/authorized_keys",
            "../.bashrc",
            "/tmp/evil",
            "C:\\evil",
            "C:evil",
            "..\\evil",
            "sub/file.tar.gz",
            "bad\0name.tar.gz",
            "bad\nname.tar.gz",
        ] {
            assert!(
                validate_asset_filename(unsafe_name).is_err(),
                "expected `{unsafe_name:?}` to be rejected"
            );
        }
    }
}
