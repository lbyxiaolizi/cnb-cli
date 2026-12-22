use std::fs;
use std::io::{self, Write};

use comfy_table::Table;
use serde::Serialize;
use serde_json::Value;

use super::args::{
    BranchCreateArgs, BranchDeleteArgs, BranchListArgs, BranchNameArgs, CommitsArgs, CompareArgs,
    ContentsArgs, DownloadArgs, RawArgs, TagCreateArgs, TagDeleteArgs, TagListArgs,
};
use crate::api::model::{Branch, Commit, Compare, Content, Tag};
use crate::cmd::{repo, util};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::{output, time};

#[derive(Debug, Serialize)]
struct CreateBranchForm<'a> {
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    start_point: Option<&'a str>,
}

#[derive(Debug, Serialize)]
struct PostTagForm<'a> {
    name: &'a str,
    target: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<&'a str>,
}

pub async fn branch_list(args: &BranchListArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "git/branches");
    let query = crate::query!("query" => args.query.as_deref());
    let branches =
        repo::list_page::<Branch>(ctx, &path, &query, args.out.should_paginate()).await?;
    let branches = repo::limit_of(branches, args.out.limit);

    util::emit(
        &ctx.out,
        &branches,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if branches.is_empty() {
                ctx.out.note("No branches found.");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    output::text_cell("NAME"),
                    output::text_cell("PROTECTED"),
                    output::text_cell("LOCKED"),
                ]);
                for b in &branches {
                    t.add_row(vec![
                        output::text_cell(b.name.as_str()),
                        output::text_cell(repo::yes_no(b.protected)),
                        output::text_cell(repo::yes_no(b.locked)),
                    ]);
                }
            });
        },
    )
}

pub async fn branch_create(args: &BranchCreateArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "git/branches");
    let body = CreateBranchForm {
        name: &args.name,
        start_point: args.start_point.as_deref(),
    };
    let created: Branch = ctx.client.post(&path, &body).await?;
    ctx.out
        .note(format!("Created branch {} in {}.", created.name, repo));

    Ok(())
}

pub async fn branch_delete(args: &BranchDeleteArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let prompt = format!("Delete branch {} from {}?", args.branch, repo);
    if !args.confirm.confirm(&prompt)? {
        ctx.out.note("Aborted.");
        return Ok(());
    }
    let path = ctx.repo_path(
        &repo,
        &format!("git/branches/{}", util::encode_path(&args.branch)),
    );
    ctx.client.delete_empty(&path).await?;
    ctx.out
        .note(format!("Deleted branch {} from {}.", args.branch, repo));

    Ok(())
}

pub async fn branch_lock(args: &BranchNameArgs, ctx: &Context, lock: bool) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(
        &repo,
        &format!("git/branch-locks/{}", util::encode_path(&args.branch)),
    );
    if lock {
        ctx.client.post_empty::<Value>(&path).await?;
        ctx.out
            .note(format!("Locked branch {} in {}.", args.branch, repo));
    } else {
        ctx.client.delete_empty(&path).await?;
        ctx.out
            .note(format!("Unlocked branch {} in {}.", args.branch, repo));
    }

    Ok(())
}

pub async fn tag_list(args: &TagListArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "git/tags");
    let tags = repo::list_page::<Tag>(ctx, &path, &[], args.out.should_paginate()).await?;
    let tags = repo::limit_of(tags, args.out.limit);

    util::emit(
        &ctx.out,
        &tags,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if tags.is_empty() {
                ctx.out.note("No tags found.");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    output::text_cell("NAME"),
                    output::text_cell("TARGET"),
                    output::text_cell("MESSAGE"),
                ]);
                for tag in &tags {
                    t.add_row(vec![
                        output::text_cell(tag.name.as_str()),
                        output::text_cell(short_sha(tag.target.as_deref())),
                        output::text_cell(
                            first_line(tag.message.as_deref().unwrap_or("")).unwrap_or("-"),
                        ),
                    ]);
                }
            });
        },
    )
}

pub async fn tag_create(args: &TagCreateArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.repo.repo.as_deref()).await?;
    let path = ctx.repo_path(&repo, "git/tags");
    let body = PostTagForm {
        name: &args.name,
        target: &args.target,
        message: args.message.as_deref(),
    };
    let created: Tag = ctx.client.post(&path, &body).await?;
    ctx.out
        .note(format!("Created tag {} in {}.", created.name, repo));

    Ok(())
}

pub async fn tag_delete(args: &TagDeleteArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let prompt = format!("Delete tag {} from {}?", args.tag, repo);
    if !args.confirm.confirm(&prompt)? {
        ctx.out.note("Aborted.");
        return Ok(());
    }
    let path = ctx.repo_path(&repo, &format!("git/tags/{}", util::encode_path(&args.tag)));
    ctx.client.delete_empty(&path).await?;
    ctx.out
        .note(format!("Deleted tag {} from {}.", args.tag, repo));

    Ok(())
}

pub async fn commits(args: &CommitsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let query = crate::query!(
        "sha" => args.ref_.as_deref(),
        "author" => args.author.as_deref(),
        "committer" => args.committer.as_deref(),
        "since" => args.since.as_deref(),
        "until" => args.until.as_deref(),
    );
    let path = ctx.repo_path(&repo, "git/commits");
    let commits = repo::list_page::<Commit>(ctx, &path, &query, args.out.should_paginate()).await?;
    let commits = repo::limit_of(commits, args.out.limit);

    util::emit(
        &ctx.out,
        &commits,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if commits.is_empty() {
                ctx.out.note("No commits found.");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    output::text_cell("SHA"),
                    output::text_cell("AUTHOR"),
                    output::text_cell("DATE"),
                    output::text_cell("MESSAGE"),
                ]);
                for c in &commits {
                    let date = c
                        .commit
                        .as_ref()
                        .and_then(|i| i.author.as_ref())
                        .and_then(|a| a.date.as_deref());
                    t.add_row(vec![
                        output::text_cell(short_sha(Some(&c.sha))),
                        output::text_cell(c.author_name()),
                        output::text_cell(time::format_relative(date)),
                        output::text_cell(c.message_head()),
                    ]);
                }
            });
        },
    )
}

pub async fn compare(args: &CompareArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let base_head = base_head_arg(&args.base, args.head.as_deref())?;
    let path = ctx.repo_path(&repo, &format!("git/compare/{base_head}"));
    let data: Compare = ctx.client.get(&path, &[]).await?;

    util::emit(
        &ctx.out,
        &data,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.note(format!(
                "{} commit(s), {} file(s) changed.",
                data.total_commits.unwrap_or(data.commits.len() as i64),
                data.files.len()
            ));
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    output::text_cell("SHA"),
                    output::text_cell("AUTHOR"),
                    output::text_cell("MESSAGE"),
                ]);
                for c in &data.commits {
                    t.add_row(vec![
                        output::text_cell(short_sha(Some(&c.sha))),
                        output::text_cell(c.author_name()),
                        output::text_cell(c.message_head()),
                    ]);
                }
            });
            if !data.files.is_empty() {
                ctx.out.blank();
                ctx.out.table(|t: &mut Table| {
                    t.set_header(vec![
                        output::text_cell("FILE"),
                        output::text_cell("STATUS"),
                        output::text_cell("+"),
                        output::text_cell("-"),
                    ]);
                    for f in &data.files {
                        t.add_row(vec![
                            output::text_cell(util::dash(Some(&f.filename))),
                            output::text_cell(util::dash(f.status.as_deref())),
                            output::num_cell(f.additions.unwrap_or(0)),
                            output::num_cell(f.deletions.unwrap_or(0)),
                        ]);
                    }
                });
            }
        },
    )
}

fn base_head_arg(base: &str, head: Option<&str>) -> Result<String> {
    match head {
        Some(h) => Ok(format!("{base}...{h}")),
        None if base.contains("...") => Ok(base.to_string()),
        None => Err(Error::Usage {
            message:
                "compare needs two refs, e.g. `cnb repo compare main feature` or `main...feature`"
                    .into(),
        }),
    }
}

pub async fn contents(args: &ContentsArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let query = crate::query!("ref" => args.ref_.as_deref());
    let path = match args.path.as_deref().filter(|p| !p.is_empty()) {
        None => ctx.repo_path(&repo, "git/contents"),
        Some(p) => ctx.repo_path(&repo, &format!("git/contents/{}", util::encode_path(p))),
    };
    let data: Content = ctx.client.get(&path, &query).await?;

    // Check encoding too because `type` is absent on some file responses
    if !ctx.out.is_json()
        && ctx.out.jq().is_none()
        && args.out.template.is_none()
        && (data.encoding.is_some() || data.kind.as_deref() == Some("file"))
    {
        let text = decode_content(&data)?;
        util::page_text(&ctx.out, &text)?;
        return Ok(());
    }

    util::emit(
        &ctx.out,
        &data,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if data.entries.is_empty() {
                ctx.out.note("No entries found.");
                return;
            }
            ctx.out.table(|t: &mut Table| {
                t.set_header(vec![
                    output::text_cell("TYPE"),
                    output::text_cell("NAME"),
                    output::text_cell("SIZE"),
                ]);
                for e in &data.entries {
                    t.add_row(vec![
                        output::text_cell(util::dash(e.kind.as_deref())),
                        output::text_cell(util::dash(e.name.as_deref())),
                        output::num_cell(e.size.unwrap_or(0)),
                    ]);
                }
            });
        },
    )
}

pub async fn raw(args: &RawArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let git_ref = args.ref_.as_deref().unwrap_or("HEAD");
    let path = ctx.repo_path(
        &repo,
        &format!("git/raw/{}/{}", git_ref, args.path.trim_start_matches('/')),
    );
    let query = [(
        "max_in_byte",
        args.max_bytes.map(|b| b.to_string()).unwrap_or_default(),
    )];
    let bytes = ctx.client.get_bytes(&path, &query).await?;
    let stdout = io::stdout();
    let mut lock = stdout.lock();
    lock.write_all(&bytes).map_err(|source| Error::Io {
        message: "could not write raw content".into(),
        source,
    })
}

fn decode_content(entry: &Content) -> Result<String> {
    use base64::Engine;

    let Some(raw) = entry.content.as_deref() else {
        return Err(Error::Decode {
            what: "contents".into(),
            message: "response carried no content".into(),
        });
    };
    let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    match entry.encoding.as_deref() {
        Some("base64") => {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(compact)
                .map_err(|e| Error::Decode {
                    what: "contents".into(),
                    message: format!("invalid base64: {e}"),
                })?;
            String::from_utf8(bytes).map_err(|e| Error::Decode {
                what: "contents".into(),
                message: format!("content is not valid UTF-8: {e}"),
            })
        }
        _ => Ok(raw.to_string()),
    }
}

pub async fn download(args: &DownloadArgs, ctx: &Context) -> Result<()> {
    let repo = ctx.repo(args.target.repo.as_deref()).await?;
    let ext = archive_extension(&args.format)?;
    // Bare `archive` is the platform shorthand for default branch tarball
    let git_ref = if args.ref_ == "archive" {
        "archive".to_string()
    } else {
        format!("{}.{ext}", args.ref_)
    };
    let path = ctx.repo_path(&repo, &format!("git/archive/{git_ref}"));
    let bytes = ctx.client.get_bytes(&path, &[]).await?;

    match args.output.as_deref() {
        None => {
            let stdout = io::stdout();
            let mut lock = stdout.lock();
            lock.write_all(&bytes).map_err(|source| Error::Io {
                message: "could not write archive".into(),
                source,
            })?;
        }
        Some(file) => {
            fs::write(file, &bytes).map_err(|source| Error::Io {
                message: format!("could not write {file}"),
                source,
            })?;
            ctx.out.note(format!(
                "Wrote {git_ref} ({} bytes) to {file}.",
                bytes.len()
            ));
        }
    }

    Ok(())
}

fn archive_extension(format: &str) -> Result<&'static str> {
    match format.trim().to_lowercase().as_str() {
        "tarball" | "tar" | "tar.gz" | "tgz" => Ok("tar.gz"),
        "zip" => Ok("zip"),
        other => Err(Error::Usage {
            message: format!("unknown archive format '{other}' (use tarball or zip)"),
        }),
    }
}

fn short_sha(sha: Option<&str>) -> &str {
    match sha {
        Some(s) if !s.is_empty() => &s[..s.floor_char_boundary(8)],
        _ => "-",
    }
}

fn first_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|l| !l.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_formats_map_to_suffixes() {
        assert_eq!(archive_extension("tarball").unwrap(), "tar.gz");
        assert_eq!(archive_extension("ZIP").unwrap(), "zip");
        assert_eq!(archive_extension("tar.gz").unwrap(), "tar.gz");
        assert!(archive_extension("rar").is_err());
    }

    #[test]
    fn short_sha_truncates_to_eight() {
        assert_eq!(short_sha(Some("abcdef1234567890")), "abcdef12");
        assert_eq!(short_sha(Some("abc")), "abc");
        assert_eq!(short_sha(None), "-");
        assert_eq!(short_sha(Some("")), "-");
    }

    #[test]
    fn decode_content_handles_base64_and_plaintext() {
        let base64_entry = Content {
            encoding: Some("base64".into()),
            content: Some("aGVsbG8g\nd29ybGQ=\n".into()),
            ..Content::default()
        };
        assert_eq!(decode_content(&base64_entry).unwrap(), "hello world");

        let plain_entry = Content {
            content: Some("plain text".into()),
            ..Content::default()
        };
        assert_eq!(decode_content(&plain_entry).unwrap(), "plain text");

        assert!(matches!(
            decode_content(&Content::default()),
            Err(Error::Decode { .. })
        ));
    }

    #[test]
    fn compare_accepts_both_base_head_forms() {
        assert_eq!(base_head_arg("main", Some("feat")).unwrap(), "main...feat");
        assert_eq!(base_head_arg("main...feat", None).unwrap(), "main...feat");
        assert!(matches!(
            base_head_arg("main", None),
            Err(Error::Usage { .. })
        ));
    }

    #[test]
    fn create_branch_form_skips_an_unset_start_point() {
        let with = CreateBranchForm {
            name: "feat",
            start_point: Some("main"),
        };
        assert_eq!(
            serde_json::to_value(&with).unwrap(),
            serde_json::json!({"name": "feat", "start_point": "main"})
        );
        let without = CreateBranchForm {
            name: "feat",
            start_point: None,
        };
        assert_eq!(
            serde_json::to_value(&without).unwrap(),
            serde_json::json!({"name": "feat"})
        );
    }

    #[test]
    fn first_line_skips_leading_blanks() {
        assert_eq!(first_line("subject\n\nbody"), Some("subject"));
        assert_eq!(first_line("\n\nsubject"), Some("subject"));
        assert_eq!(first_line(""), None);
        assert_eq!(first_line("\n\n"), None);
    }
}
