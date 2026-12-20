use std::collections::BTreeMap;

use clap::Args;
use serde::Serialize;

use crate::cmd::workspace::lifecycle;
use crate::cmd::workspace::model::WorkspaceDetailResult;
use crate::cmd::{util, workspace};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::prompt;

/// Arguments for `cnb workspace open`.
#[derive(Debug, Args, Clone, Default)]
pub struct OpenArgs {
    /// Workspace build serial number
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Workspace build serial number (flag form for scripting)
    #[arg(
        long = "sn",
        id = "open_sn_flag",
        value_name = "SN",
        hide = true,
        conflicts_with = "sn"
    )]
    pub sn_flag: Option<String>,

    /// Target branch when resolving or auto-starting a workspace
    #[arg(short = 'b', long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Automatically start a workspace if none is running
    #[arg(short = 'a', long, visible_alias = "up")]
    pub auto_start: bool,

    /// Compute/image profile from `~/.cnb/config.yml` when auto-starting
    #[arg(short = 'P', long, value_name = "PROFILE")]
    pub profile: Option<String>,

    /// IDE target (`web`, `vscode`, `vscode-insiders`, `cursor`, `windsurf`,
    /// `windsurf-next`, `zed`, `antigravity`, `codebuddy`, `codebuddycn`,
    /// `codebuddyweb`, `trae`, `trae-cn`, `qoder`, `jetbrains`, `jump`)
    #[arg(short = 'i', long, value_name = "IDE")]
    pub ide: Option<String>,

    /// JetBrains product key when opening via JetBrains Gateway (e.g. `goland`, `idea`, `rustrover`, `pycharm`)
    #[arg(long, value_name = "PRODUCT")]
    pub jetbrains_ide: Option<String>,

    /// Print the resolved IDE URI/URL instead of launching it
    #[arg(short = 'n', long, visible_alias = "no-browser")]
    pub print_only: bool,
}

impl OpenArgs {
    fn target_sn(&self) -> Option<&str> {
        self.sn.as_deref().or(self.sn_flag.as_deref())
    }
}

/// Arguments for `cnb workspace code`.
#[derive(Debug, Args, Clone, Default)]
pub struct CodeArgs {
    /// Workspace build serial number
    #[arg(value_name = "SN")]
    pub sn: Option<String>,

    /// Workspace build serial number (flag form for scripting)
    #[arg(
        long = "sn",
        id = "code_sn_flag",
        value_name = "SN",
        hide = true,
        conflicts_with = "sn"
    )]
    pub sn_flag: Option<String>,

    /// Target branch when resolving or auto-starting a workspace
    #[arg(short = 'b', long, value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Automatically start a workspace if none is running
    #[arg(short = 'a', long, visible_alias = "up")]
    pub auto_start: bool,

    /// Compute/image profile from `~/.cnb/config.yml` when auto-starting
    #[arg(short = 'P', long, value_name = "PROFILE")]
    pub profile: Option<String>,

    /// Open in VS Code Insiders (`vscode-insiders://`)
    #[arg(long, conflicts_with = "web")]
    pub insiders: bool,

    /// Open in browser WebIDE instead of desktop VS Code
    #[arg(short = 'w', long)]
    pub web: bool,

    /// Print the resolved IDE URI/URL instead of launching it
    #[arg(short = 'n', long, visible_alias = "no-browser")]
    pub print_only: bool,
}

impl CodeArgs {
    fn target_sn(&self) -> Option<&str> {
        self.sn.as_deref().or(self.sn_flag.as_deref())
    }
}

/// Resolved IDE target ready to print or pass to the OS URI handler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedIdeTarget {
    pub ide: String,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdeKind {
    WebIde,
    JumpUrl,
    VsCode,
    VsCodeInsiders,
    Cursor,
    Windsurf,
    WindsurfNext,
    Zed,
    Antigravity,
    CodeBuddy,
    CodeBuddyCn,
    CodeBuddyWeb,
    Trae,
    TraeCn,
    Qoder,
    JetBrains,
}

impl IdeKind {
    fn canonical_name(self) -> &'static str {
        match self {
            IdeKind::WebIde => "webide",
            IdeKind::JumpUrl => "jumpUrl",
            IdeKind::VsCode => "vscode",
            IdeKind::VsCodeInsiders => "vscode-insiders",
            IdeKind::Cursor => "cursor",
            IdeKind::Windsurf => "windsurf",
            IdeKind::WindsurfNext => "windsurf-next",
            IdeKind::Zed => "zed",
            IdeKind::Antigravity => "antigravity",
            IdeKind::CodeBuddy => "codebuddy",
            IdeKind::CodeBuddyCn => "codebuddycn",
            IdeKind::CodeBuddyWeb => "codebuddyweb",
            IdeKind::Trae => "trae",
            IdeKind::TraeCn => "trae-cn",
            IdeKind::Qoder => "qoder",
            IdeKind::JetBrains => "jetbrains",
        }
    }

    fn requires_ssh(self) -> bool {
        !matches!(
            self,
            IdeKind::WebIde | IdeKind::JumpUrl | IdeKind::CodeBuddyWeb
        )
    }
}

fn parse_ide_selector(raw: &str) -> Result<(IdeKind, Option<String>)> {
    let norm = raw.trim().to_ascii_lowercase();
    let kind = match norm.as_str() {
        "" | "web" | "webide" | "browser" => IdeKind::WebIde,
        "jump" | "jumpurl" | "jump-url" | "jump_url" | "portal" => IdeKind::JumpUrl,
        "vscode" | "code" | "vs-code" => IdeKind::VsCode,
        "vscode-insiders" | "vscode_insiders" | "insiders" | "code-insiders" => {
            IdeKind::VsCodeInsiders
        }
        "cursor" => IdeKind::Cursor,
        "windsurf" => IdeKind::Windsurf,
        "windsurf-next" | "windsurf_next" => IdeKind::WindsurfNext,
        "zed" => IdeKind::Zed,
        "antigravity" | "agy" => IdeKind::Antigravity,
        "codebuddy" | "codebuddy-intl" => IdeKind::CodeBuddy,
        "codebuddycn" | "codebuddy-cn" | "codebuddy_cn" => IdeKind::CodeBuddyCn,
        "codebuddyweb" | "codebuddy-web" | "codebuddy_web" => IdeKind::CodeBuddyWeb,
        "trae" => IdeKind::Trae,
        "trae-cn" | "trae_cn" | "traecn" => IdeKind::TraeCn,
        "qoder" => IdeKind::Qoder,
        "jetbrains" | "gateway" | "jetbrains-gateway" => IdeKind::JetBrains,
        product
            if matches!(
                product,
                "idea"
                    | "intellij"
                    | "ideaiu"
                    | "goland"
                    | "pycharm"
                    | "webstorm"
                    | "phpstorm"
                    | "rubymine"
                    | "clion"
                    | "rustrover"
                    | "rider"
            ) =>
        {
            return Ok((IdeKind::JetBrains, Some(product.to_string())));
        }
        _ => {
            return Err(Error::Usage {
                message: format!(
                    "unknown IDE `{raw}`: supported values are web, vscode, vscode-insiders, \
                     cursor, windsurf, windsurf-next, zed, antigravity, codebuddy, codebuddycn, \
                     codebuddyweb, trae, trae-cn, qoder, jetbrains, jump"
                ),
            });
        }
    };
    Ok((kind, None))
}

/// Resolve the target URL or desktop URI scheme from [`WorkspaceDetailResult`].
pub fn resolve_ide_url(
    detail: &WorkspaceDetailResult,
    ide: &str,
    jetbrains_product: Option<&str>,
) -> Result<ResolvedIdeTarget> {
    let effective_ide = if ide.trim().is_empty() && jetbrains_product.is_some() {
        "jetbrains"
    } else {
        ide
    };
    let (kind, implicit_jb_product) = parse_ide_selector(effective_ide)?;
    let jb_query = jetbrains_product.or(implicit_jb_product.as_deref());

    if kind == IdeKind::JetBrains {
        return resolve_jetbrains_url(detail, jb_query);
    }

    let candidate = match kind {
        IdeKind::WebIde => workspace::non_empty(detail.webide.as_deref())
            .or_else(|| workspace::non_empty(detail.jump_url.as_deref())),
        IdeKind::JumpUrl => workspace::non_empty(detail.jump_url.as_deref())
            .or_else(|| workspace::non_empty(detail.webide.as_deref())),
        IdeKind::VsCode => workspace::non_empty(detail.vscode.as_deref()),
        IdeKind::VsCodeInsiders => workspace::non_empty(detail.vscode_insiders.as_deref()),
        IdeKind::Cursor => workspace::non_empty(detail.cursor.as_deref()),
        IdeKind::Windsurf => workspace::non_empty(detail.windsurf.as_deref()),
        IdeKind::WindsurfNext => workspace::non_empty(detail.windsurf_next.as_deref()),
        IdeKind::Zed => workspace::non_empty(detail.zed.as_deref()),
        IdeKind::Antigravity => workspace::non_empty(detail.antigravity.as_deref()),
        IdeKind::CodeBuddy => workspace::non_empty(detail.codebuddy.as_deref()),
        IdeKind::CodeBuddyCn => workspace::non_empty(detail.codebuddycn.as_deref()),
        IdeKind::CodeBuddyWeb => workspace::non_empty(detail.codebuddyweb.as_deref()),
        IdeKind::Trae => workspace::non_empty(detail.trae.as_deref()),
        IdeKind::TraeCn => workspace::non_empty(detail.trae_cn.as_deref()),
        IdeKind::Qoder => workspace::non_empty(detail.qoder.as_deref()),
        IdeKind::JetBrains => unreachable!(),
    };

    let Some(url) = candidate else {
        if kind.requires_ssh() && !detail.has_ssh() {
            return Err(Error::Usage {
                message: format!(
                    "`{}` Remote-SSH URL is unavailable because this workspace image does not \
                     run `openssh-server` (install `openssh-server` in `.ide/Dockerfile`, or use \
                     `cnb ws open --ide web`)",
                    kind.canonical_name()
                ),
            });
        }
        return Err(Error::Usage {
            message: format!(
                "workspace does not provide a `{}` launch URL",
                kind.canonical_name()
            ),
        });
    };

    validate_ide_launch_url(url)?;
    Ok(ResolvedIdeTarget {
        ide: kind.canonical_name().to_string(),
        url: url.to_string(),
    })
}

fn resolve_jetbrains_url(
    detail: &WorkspaceDetailResult,
    product_filter: Option<&str>,
) -> Result<ResolvedIdeTarget> {
    let available: BTreeMap<&str, &str> = detail
        .jetbrains
        .iter()
        .filter_map(|(k, v)| {
            let kt = k.trim();
            let vt = v.trim();
            if kt.is_empty() || vt.is_empty() {
                None
            } else {
                Some((kt, vt))
            }
        })
        .collect();

    if available.is_empty() {
        return Err(Error::Usage {
            message: "workspace has no JetBrains Gateway endpoints: ensure `openssh-server` is \
                      installed and JetBrains IDE backends are unpacked under `/ide_cnb` in your \
                      `.ide/Dockerfile`"
                .into(),
        });
    }

    if let Some(query) = workspace::non_empty(product_filter) {
        let q = normalize_jetbrains_product_token(query);
        if let Some((&k, &v)) = available
            .iter()
            .find(|(k, _)| normalize_jetbrains_product_token(k) == q)
        {
            validate_ide_launch_url(v)?;
            return Ok(ResolvedIdeTarget {
                ide: format!("jetbrains:{k}"),
                url: v.to_string(),
            });
        }
        let sub_matches: Vec<(&str, &str)> = available
            .iter()
            .filter(|(k, _)| {
                let nk = normalize_jetbrains_product_token(k);
                nk.contains(&q) || q.contains(&nk)
            })
            .map(|(&k, &v)| (k, v))
            .collect();
        if let [(k, v)] = sub_matches.as_slice() {
            validate_ide_launch_url(v)?;
            return Ok(ResolvedIdeTarget {
                ide: format!("jetbrains:{k}"),
                url: (*v).to_string(),
            });
        }

        let keys: Vec<&str> = available.keys().copied().collect();
        return Err(Error::Usage {
            message: format!(
                "JetBrains IDE `{query}` is not installed in this workspace (available: {})",
                keys.join(", ")
            ),
        });
    }

    let entries: Vec<(&str, &str)> = available.into_iter().collect();
    if let [(k, v)] = entries.as_slice() {
        validate_ide_launch_url(v)?;
        return Ok(ResolvedIdeTarget {
            ide: format!("jetbrains:{k}"),
            url: (*v).to_string(),
        });
    }

    let labels: Vec<String> = entries.iter().map(|(k, _)| (*k).to_string()).collect();
    let idx = prompt::select_one("Select JetBrains IDE", &labels)?;
    let (chosen_key, chosen_url) = entries[idx];
    validate_ide_launch_url(chosen_url)?;
    Ok(ResolvedIdeTarget {
        ide: format!("jetbrains:{chosen_key}"),
        url: chosen_url.to_string(),
    })
}

fn normalize_jetbrains_product_token(raw: &str) -> String {
    let compact: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    match compact.as_str() {
        "intellij" | "intellijidea" | "ideaiu" | "ideac" => "idea".to_string(),
        other => other.to_string(),
    }
}

fn validate_ide_launch_url(url: &str) -> Result<()> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(Error::Usage {
            message: format!("rejected invalid IDE launch URL `{url}`"),
        });
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err(Error::Usage {
            message: format!("rejected IDE launch URL without `://` scheme: `{url}`"),
        });
    };
    if rest.is_empty() {
        return Err(Error::Usage {
            message: format!("rejected empty IDE launch target in `{url}`"),
        });
    }
    let lower = scheme.to_ascii_lowercase();
    if matches!(lower.as_str(), "file" | "javascript" | "data" | "vbscript") {
        return Err(Error::Usage {
            message: format!("rejected unsafe URI scheme `{scheme}://`"),
        });
    }
    let mut chars = lower.chars();
    let valid_scheme = chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !valid_scheme {
        return Err(Error::Usage {
            message: format!("rejected invalid URI scheme `{scheme}`"),
        });
    }
    Ok(())
}

/// Launch or print a resolved IDE URI/URL for a fetched [`WorkspaceDetailResult`].
pub fn open_ide_detail(
    ctx: &Context,
    detail: &WorkspaceDetailResult,
    ide: &str,
    jetbrains_ide: Option<&str>,
    print_only: bool,
) -> Result<()> {
    let resolved = resolve_ide_url(detail, ide, jetbrains_ide)?;
    if ctx.out.is_json() || ctx.out.jq().is_some() {
        return ctx.out.json(&resolved, &[]);
    }
    if print_only {
        println!("{}", resolved.url);
        return Ok(());
    }
    ctx.out
        .note(format!("Opening workspace in {}...", resolved.ide));
    util::open_browser(&ctx.cfg, &resolved.url)
}

/// Entrypoint for `cnb workspace open`.
pub async fn run_open(args: &OpenArgs, ctx: &Context) -> Result<()> {
    let auto_start = args.auto_start || args.profile.is_some();
    let (_repo, _sn, detail) = lifecycle::resolve_workspace_target(
        ctx,
        ctx.repo_override.as_deref(),
        args.branch.as_deref(),
        args.target_sn(),
        auto_start,
        args.profile.as_deref(),
    )
    .await?;

    let profile_ide = args
        .profile
        .as_deref()
        .and_then(|name| ctx.cfg.profiles.get(name))
        .and_then(|p| p.ide.as_deref());

    let chosen_ide = args
        .ide
        .as_deref()
        .or_else(|| {
            if args.jetbrains_ide.is_some() {
                Some("jetbrains")
            } else {
                profile_ide
            }
        })
        .unwrap_or("web");

    open_ide_detail(
        ctx,
        &detail,
        chosen_ide,
        args.jetbrains_ide.as_deref(),
        args.print_only,
    )
}

/// Entrypoint for `cnb workspace code`.
pub async fn run_code(args: &CodeArgs, ctx: &Context) -> Result<()> {
    let auto_start = args.auto_start || args.profile.is_some();
    let (_repo, _sn, detail) = lifecycle::resolve_workspace_target(
        ctx,
        ctx.repo_override.as_deref(),
        args.branch.as_deref(),
        args.target_sn(),
        auto_start,
        args.profile.as_deref(),
    )
    .await?;

    let ide = if args.web {
        "web"
    } else if args.insiders {
        "vscode-insiders"
    } else {
        "vscode"
    };
    open_ide_detail(ctx, &detail, ide, None, args.print_only)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_detail() -> WorkspaceDetailResult {
        let jb = BTreeMap::from([
            (
                "GoLand".to_string(),
                "jetbrains-gateway://connect#type=ssh&ide=goland&host=cnb.space&port=2201"
                    .to_string(),
            ),
            (
                "RustRover".to_string(),
                "jetbrains-gateway://connect#type=ssh&ide=rustrover&host=cnb.space&port=2201"
                    .to_string(),
            ),
            (
                "IntelliJ IDEA".to_string(),
                "jetbrains-gateway://connect#type=ssh&ide=idea&host=cnb.space&port=2201"
                    .to_string(),
            ),
        ]);

        WorkspaceDetailResult {
            antigravity: Some("antigravity://vscode-remote/ssh-remote+cnb.space/workspace".into()),
            codebuddy: Some("codebuddy://vscode-remote/ssh-remote+cnb.space/workspace".into()),
            codebuddycn: Some("codebuddycn://vscode-remote/ssh-remote+cnb.space/workspace".into()),
            codebuddyweb: Some("https://fjisdofi21.cnb.run/codebuddy".into()),
            cursor: Some("cursor://vscode-remote/ssh-remote+cnb.space/workspace".into()),
            jetbrains: jb,
            jump_url: Some("https://cnb.cool/org/repo/-/workspace/cnb-1qa-1i3f5ecau".into()),
            qoder: Some("qoder://vscode-remote/ssh-remote+cnb.space/workspace".into()),
            remote_ssh: Some("cnb-1qa-1i3f5ecau@cnb.space:2201".into()),
            ssh: Some("ssh -p 2201 cnb-1qa-1i3f5ecau@cnb.space".into()),
            trae: Some("trae://vscode-remote/ssh-remote+cnb.space/workspace".into()),
            trae_cn: Some("trae-cn://vscode-remote/ssh-remote+cnb.space/workspace".into()),
            vscode: Some("vscode://vscode-remote/ssh-remote+cnb.space/workspace".into()),
            vscode_insiders: Some(
                "vscode-insiders://vscode-remote/ssh-remote+cnb.space/workspace".into(),
            ),
            webide: Some("https://fjisdofi21.cnb.run/?folder=/workspace".into()),
            windsurf: Some("windsurf://vscode-remote/ssh-remote+cnb.space/workspace".into()),
            windsurf_next: Some(
                "windsurf-next://vscode-remote/ssh-remote+cnb.space/workspace".into(),
            ),
            zed: Some("zed://ssh/cnb-1qa-1i3f5ecau@cnb.space:2201/workspace".into()),
        }
    }

    #[test]
    fn ide_url_resolution_covers_all_15_plus_ides_and_jetbrains_products() {
        let detail = sample_detail();

        let cases = [
            (
                "web",
                "webide",
                "https://fjisdofi21.cnb.run/?folder=/workspace",
            ),
            (
                "webide",
                "webide",
                "https://fjisdofi21.cnb.run/?folder=/workspace",
            ),
            (
                "jump",
                "jumpUrl",
                "https://cnb.cool/org/repo/-/workspace/cnb-1qa-1i3f5ecau",
            ),
            (
                "vscode",
                "vscode",
                "vscode://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "vscode-insiders",
                "vscode-insiders",
                "vscode-insiders://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "insiders",
                "vscode-insiders",
                "vscode-insiders://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "cursor",
                "cursor",
                "cursor://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "windsurf",
                "windsurf",
                "windsurf://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "windsurf-next",
                "windsurf-next",
                "windsurf-next://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "zed",
                "zed",
                "zed://ssh/cnb-1qa-1i3f5ecau@cnb.space:2201/workspace",
            ),
            (
                "antigravity",
                "antigravity",
                "antigravity://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "codebuddy",
                "codebuddy",
                "codebuddy://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "codebuddycn",
                "codebuddycn",
                "codebuddycn://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "codebuddyweb",
                "codebuddyweb",
                "https://fjisdofi21.cnb.run/codebuddy",
            ),
            (
                "trae",
                "trae",
                "trae://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "trae-cn",
                "trae-cn",
                "trae-cn://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
            (
                "qoder",
                "qoder",
                "qoder://vscode-remote/ssh-remote+cnb.space/workspace",
            ),
        ];

        for (selector, expected_ide, expected_url) in cases {
            let got = resolve_ide_url(&detail, selector, None).unwrap();
            assert_eq!(got.ide, expected_ide, "for selector {selector}");
            assert_eq!(got.url, expected_url, "for selector {selector}");
        }

        let rr = resolve_ide_url(&detail, "jetbrains", Some("rustrover")).unwrap();
        assert_eq!(rr.ide, "jetbrains:RustRover");
        assert!(rr.url.contains("ide=rustrover"));

        let idea = resolve_ide_url(&detail, "intellij", None).unwrap();
        assert_eq!(idea.ide, "jetbrains:IntelliJ IDEA");
        assert!(idea.url.contains("ide=idea"));

        let mut single_jb = WorkspaceDetailResult::default();
        single_jb.jetbrains.insert(
            "goland".into(),
            "jetbrains-gateway://connect#ide=goland".into(),
        );
        let auto_jb = resolve_ide_url(&single_jb, "jetbrains", None).unwrap();
        assert_eq!(auto_jb.ide, "jetbrains:goland");

        let web_only = WorkspaceDetailResult {
            webide: Some("https://fjisdofi21.cnb.run/".into()),
            ..WorkspaceDetailResult::default()
        };
        let err = resolve_ide_url(&web_only, "cursor", None).unwrap_err();
        assert!(err.to_string().contains("openssh-server"));

        let evil = WorkspaceDetailResult {
            vscode: Some("file:///etc/passwd".into()),
            ssh: Some("ssh cnb@cnb.space".into()),
            ..WorkspaceDetailResult::default()
        };
        assert!(resolve_ide_url(&evil, "vscode", None).is_err());
    }
}
