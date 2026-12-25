use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::args::{EditArgs, EmailsArgs, ViewArgs, WhoamiArgs};
use crate::api::model::Account;
use crate::cmd::{user, util};
use crate::context::Context;
use crate::error::{Error, Result};
use crate::output;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UserEmails {
    /// Commit email, always one of `emails`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Notification email.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contact_email: Option<String>,
    /// Platform-generated email.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_email_contact: Option<bool>,
    pub emails: Vec<String>,
}

pub struct EmailEntry {
    pub address: String,
    pub role: String,
}

impl UserEmails {
    pub fn entries(&self) -> Vec<EmailEntry> {
        let mut seen: Vec<String> = Vec::new();
        let push = |addr: &str, seen: &mut Vec<String>| {
            if !addr.is_empty() && !seen.iter().any(|s| s == addr) {
                seen.push(addr.to_string());
            }
        };
        if let Some(e) = self.email.as_deref() {
            push(e, &mut seen);
        }
        for e in &self.emails {
            push(e, &mut seen);
        }
        for e in [self.contact_email.as_deref(), self.system_email.as_deref()]
            .into_iter()
            .flatten()
        {
            push(e, &mut seen);
        }

        seen.iter()
            .map(|a| EmailEntry {
                address: a.clone(),
                role: self.role_of(a),
            })
            .collect()
    }

    fn role_of(&self, address: &str) -> String {
        let mut roles: Vec<&str> = Vec::new();
        if self.email.as_deref() == Some(address) {
            roles.push("commit");
        }
        if self.contact_email.as_deref() == Some(address) {
            roles.push("notification");
        }
        if self.system_email.as_deref() == Some(address) {
            roles.push("system");
        }
        if roles.is_empty() {
            "-".to_string()
        } else {
            roles.join(", ")
        }
    }
}

pub async fn view(args: &ViewArgs, ctx: &Context) -> Result<()> {
    let user: Account = match args.username.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => {
            ctx.client
                .get(&format!("/users/{}", util::encode_segment(name)), &[])
                .await?
        }
        _ => ctx.client.get("/user", &[]).await?,
    };

    util::emit(
        &ctx.out,
        &user,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            ctx.out.blank();
            ctx.out.line(format!(
                "{} ({})",
                util::dash(user.nickname.as_deref()),
                user.login()
            ));
            ctx.out
                .line(format!("https://{}/{}", ctx.host(), user.login()));
            ctx.out.blank();
            ctx.out.table(|t| {
                t.set_header(vec!["FIELD", "VALUE"]);
                for (k, v) in view_rows(&user, ctx.host()) {
                    t.add_row(vec![output::text_cell(k), output::text_cell(v)]);
                }
            });
        },
    )
}

pub async fn whoami(_args: &WhoamiArgs, ctx: &Context) -> Result<()> {
    let user: Account = ctx.client.get("/user", &[]).await?;
    ctx.out.line(user.login());

    Ok(())
}

pub async fn emails(args: &EmailsArgs, ctx: &Context) -> Result<()> {
    let emails: UserEmails = ctx.client.get("/user/emails", &[]).await?;

    util::emit(
        &ctx.out,
        &emails,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            let entries = emails.entries();
            if entries.is_empty() {
                ctx.out.note("No email addresses found.");
                return;
            }
            ctx.out.table(|t| {
                t.set_header(vec!["EMAIL", "ROLE"]);
                for e in entries {
                    t.add_row(vec![
                        output::text_cell(e.address),
                        output::text_cell(e.role),
                    ]);
                }
            });
        },
    )
}

pub async fn edit(args: &EditArgs, ctx: &Context) -> Result<()> {
    let payload = build_edit_payload(args)?;
    let user: Account = ctx.client.post("/user", &payload).await?;
    ctx.out
        .line(format!("Updated profile for {}", user.login()));

    Ok(())
}

fn view_rows(user: &Account, host: &str) -> Vec<(&'static str, String)> {
    let mut rows = vec![
        ("Username", user.login().to_string()),
        ("Nickname", util::dash_owned(user.nickname.as_deref())),
        ("Email", util::dash_owned(user.email.as_deref())),
        ("URL", format!("https://{host}/{}", user.login())),
        (
            "Type",
            match user.is_npc {
                Some(true) => "NPC".to_string(),
                Some(false) => "human".to_string(),
                None => "-".to_string(),
            },
        ),
        ("Frozen", user::yes_no(user.freeze).to_string()),
    ];
    if let Some(avatar) = user
        .avatar
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        rows.push(("Avatar", avatar.to_string()));
    }

    rows
}

fn build_edit_payload(args: &EditArgs) -> Result<Value> {
    let mut body = Map::new();
    put(&mut body, "nickname", args.nickname.as_deref());
    put(&mut body, "bio", args.bio.as_deref());
    put(&mut body, "company", args.company.as_deref());
    put(&mut body, "location", args.location.as_deref());
    put(&mut body, "address", args.address.as_deref());
    put(&mut body, "site", args.site.as_deref());
    put(&mut body, "wechat_mp", args.wechat_mp.as_deref());
    put(
        &mut body,
        "wechat_mp_qrcode",
        args.wechat_mp_qrcode.as_deref(),
    );
    if body.is_empty() {
        return Err(Error::Usage {
            message: "nothing to update: pass at least one profile flag".into(),
        });
    }

    Ok(Value::Object(body))
}

fn put(map: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    if let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) {
        map.insert(key.to_string(), Value::String(v.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use rustc_hash::FxHashMap;

    use super::*;

    fn edit_args() -> EditArgs {
        EditArgs {
            nickname: None,
            bio: None,
            company: None,
            location: None,
            address: None,
            site: None,
            wechat_mp: None,
            wechat_mp_qrcode: None,
        }
    }

    #[test]
    fn edit_payload_validates_and_trims_fields() {
        assert!(matches!(
            build_edit_payload(&edit_args()).unwrap_err(),
            Error::Usage { .. }
        ));

        let mut args = edit_args();
        args.nickname = Some("  Ada  ".into());
        args.bio = Some("   ".into());
        args.company = Some(String::new());
        let body = build_edit_payload(&args).unwrap();
        assert_eq!(body.as_object().unwrap().len(), 1);
        assert_eq!(body["nickname"], serde_json::json!("Ada"));

        let all = EditArgs {
            nickname: Some("Ada".into()),
            bio: Some("hi".into()),
            company: Some("CNB".into()),
            location: Some("Shanghai".into()),
            address: Some("Street 1".into()),
            site: Some("https://cnb.cool".into()),
            wechat_mp: Some("mp".into()),
            wechat_mp_qrcode: Some("https://qr".into()),
        };
        let body = build_edit_payload(&all).unwrap();
        for key in [
            "nickname",
            "bio",
            "company",
            "location",
            "address",
            "site",
            "wechat_mp",
            "wechat_mp_qrcode",
        ] {
            assert!(body.get(key).is_some(), "missing {key}");
        }
    }

    #[test]
    fn view_rows_handle_empty_and_populated_accounts() {
        let empty: FxHashMap<_, _> = view_rows(&Account::default(), "cnb.cool")
            .into_iter()
            .collect();
        assert_eq!(empty["Username"], "unknown");
        assert_eq!(empty["Nickname"], "-");
        assert_eq!(empty["Email"], "-");
        assert_eq!(empty["Type"], "-");
        assert_eq!(empty["Frozen"], "-");
        assert_eq!(empty["URL"], "https://cnb.cool/unknown");

        let user = Account {
            username: Some("bot".into()),
            nickname: Some("Bot".into()),
            email: Some("bot@cnb.cool".into()),
            avatar: None,
            is_npc: Some(true),
            freeze: Some(false),
        };
        let populated: FxHashMap<_, _> = view_rows(&user, "cnb.cool").into_iter().collect();
        assert_eq!(populated["Type"], "NPC");
        assert_eq!(populated["Frozen"], "no");
        assert_eq!(populated["URL"], "https://cnb.cool/bot");
        assert!(!populated.contains_key("Avatar"));
    }

    #[test]
    fn account_decodes_from_users_result_shape() {
        let json = serde_json::json!({
            "username": "alice",
            "nickname": "Alice",
            "avatar": "https://cdn/a.png",
            "bio": "hacker",
            "company": "CNB",
            "email": "a@cnb.cool",
            "is_following": true,
            "repo_count": 3,
            "extra_unknown": 1,
        });
        let user: Account = serde_json::from_value(json).unwrap();
        assert_eq!(user.login(), "alice");
        assert_eq!(user.nickname.as_deref(), Some("Alice"));
    }

    #[test]
    fn emails_deduplicate_and_annotate_roles() {
        let emails: UserEmails = serde_json::from_value(serde_json::json!({
            "email": "commit@cnb.cool",
            "contact_email": "commit@cnb.cool",
            "system_email": "system@cnb.cool",
            "emails": ["commit@cnb.cool", "other@cnb.cool"],
        }))
        .unwrap();
        let entries = emails.entries();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].address, "commit@cnb.cool");
        assert_eq!(entries[0].role, "commit, notification");
        assert_eq!(entries[1].address, "other@cnb.cool");
        assert_eq!(entries[1].role, "-");
        assert_eq!(entries[2].address, "system@cnb.cool");
        assert_eq!(entries[2].role, "system");

        let empty: UserEmails = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(empty.entries().is_empty());

        let system_only: UserEmails = serde_json::from_value(serde_json::json!({
            "system_email": "sys@cnb.cool",
        }))
        .unwrap();
        assert_eq!(system_only.entries().len(), 1);
        assert_eq!(system_only.entries()[0].role, "system");
    }
}
