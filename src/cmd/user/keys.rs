use serde::{Deserialize, Serialize};

use super::args::KeysArgs;
use crate::cmd::{user, util};
use crate::context::Context;
use crate::error::Result;
use crate::{output, time};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GpgKey {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expired_at: Option<String>,
    pub emails: Vec<GpgEmail>,
    pub subkeys: Vec<GpgSubkey>,
}

impl GpgKey {
    pub fn email_list(&self) -> String {
        let emails: Vec<&str> = self
            .emails
            .iter()
            .filter_map(|e| e.email.as_deref())
            .filter(|e| !e.is_empty())
            .collect();
        if emails.is_empty() {
            "-".to_string()
        } else {
            emails.join(", ")
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GpgEmail {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GpgSubkey {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expired_at: Option<String>,
}

pub async fn keys(args: &KeysArgs, ctx: &Context) -> Result<()> {
    let query = crate::query!("keyword" => args.keyword.as_deref());
    let keys: Vec<GpgKey> = user::fetch_list(ctx, "/user/gpg-keys", &query, &args.out).await?;

    util::emit(
        &ctx.out,
        &keys,
        &args.out.fields(),
        args.out.template.as_deref(),
        || {
            if keys.is_empty() {
                ctx.out.note("No GPG keys found.");
                return;
            }
            ctx.out.table(|t| {
                t.set_header(vec!["KEY ID", "NAME", "EMAILS", "CREATED", "EXPIRES"]);
                for k in &keys {
                    t.add_row(vec![
                        output::text_cell(util::dash(k.key_id.as_deref())),
                        output::text_cell(util::dash(k.name.as_deref())),
                        output::text_cell(k.email_list()),
                        output::text_cell(time::format_relative(k.created_at.as_deref())),
                        output::text_cell(util::dash(k.expired_at.as_deref())),
                    ]);
                }
            });
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpg_keys_tolerate_missing_fields() {
        let keys: Vec<GpgKey> = serde_json::from_value(serde_json::json!([
            {"key_id": "DEADBEEF", "name": "laptop", "emails": [{"email": "a@b.c"}]},
            {},
        ]))
        .unwrap();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].email_list(), "a@b.c");
        assert_eq!(keys[1].email_list(), "-");
        assert_eq!(util::dash(keys[1].key_id.as_deref()), "-");
    }
}
