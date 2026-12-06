//! 私聊過的人 (1.1 補六十五, 11-04): who has opened the bot privately and not
//! blocked it, the only people Telegram lets a bot write to first. Until
//! then nothing kept them: `bot_activations` has the people who brought the
//! bot into groups, most of whom never wrote to it, while thousands who did
//! (join checks, the queue, the menus) were nowhere but in the raw archive.
//!
//! A message or a button pressed in the private chat says the person is
//! there; the private chat's `my_chat_member` says they blocked the bot
//! (`kicked`) or came back (`member`); a broadcast refused with 403 says
//! the same as a block. The newest word wins, by when it was received, so
//! updates handled out of order do not undo a later block. The migration
//! fills the table from `update_archive` (everything since deployment).
use super::Database;
use anyhow::Result;
use futures_util::TryStreamExt;
use serde_json::Value;
use std::collections::HashMap;

/// What one update says about a person and the bot's private chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contact {
    pub user: i64,
    /// They blocked the bot (or their account is gone).
    pub blocked: bool,
}

/// The private-chat word in a raw update: a message or an edit from the
/// person in their own chat with the bot, a button pressed there, or the
/// chat's member status (blocked or back). Anything else says nothing.
pub fn contact_of(update: &Value) -> Option<Contact> {
    let private = |chat: &Value| chat["type"] == "private";
    for key in ["message", "edited_message"] {
        let message = &update[key];
        let (Some(chat), Some(from)) = (
            message["chat"]["id"].as_i64(),
            message["from"]["id"].as_i64(),
        ) else {
            continue;
        };
        if private(&message["chat"]) && chat == from && from > 0 {
            return Some(Contact {
                user: from,
                blocked: false,
            });
        }
    }
    let callback = &update["callback_query"];
    if let (Some(chat), Some(from)) = (
        callback["message"]["chat"]["id"].as_i64(),
        callback["from"]["id"].as_i64(),
    ) && private(&callback["message"]["chat"])
        && chat == from
        && from > 0
    {
        return Some(Contact {
            user: from,
            blocked: false,
        });
    }
    let member = &update["my_chat_member"];
    if let Some(chat) = member["chat"]["id"].as_i64()
        && private(&member["chat"])
        && chat > 0
    {
        return match member["new_chat_member"]["status"].as_str() {
            Some("kicked") => Some(Contact {
                user: chat,
                blocked: true,
            }),
            Some("member") => Some(Contact {
                user: chat,
                blocked: false,
            }),
            _ => None,
        };
    }
    None
}

impl Database {
    /// `contact` heard at `at`: first and last time widened, blocked or not
    /// as the newest word says.
    pub async fn note_contact(&self, tenant: &str, contact: Contact, at: i64) -> Result<()> {
        let blocked = i64::from(contact.blocked);
        sqlx::query(&self.sql(
            "INSERT OR IGNORE INTO private_contacts (tenant,user_id,first_at,last_at,blocked,changed_at) VALUES (?,?,?,?,?,?)",
        ))
        .bind(tenant)
        .bind(contact.user)
        .bind(at)
        .bind(at)
        .bind(blocked)
        .bind(at)
        .execute(&self.pool)
        .await?;
        sqlx::query(&self.sql(
            "UPDATE private_contacts SET first_at=CASE WHEN first_at>? THEN ? ELSE first_at END, last_at=CASE WHEN last_at<? THEN ? ELSE last_at END WHERE tenant=? AND user_id=?",
        ))
        .bind(at)
        .bind(at)
        .bind(at)
        .bind(at)
        .bind(tenant)
        .bind(contact.user)
        .execute(&self.pool)
        .await?;
        sqlx::query(&self.sql(
            "UPDATE private_contacts SET blocked=?, changed_at=? WHERE tenant=? AND user_id=? AND changed_at<=?",
        ))
        .bind(blocked)
        .bind(at)
        .bind(tenant)
        .bind(contact.user)
        .bind(at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
    /// A private send to `user` refused at `at` (403): blocked, if they are
    /// on record at all; someone who never wrote is not added.
    pub async fn contact_refused(&self, tenant: &str, user: i64, at: i64) -> Result<()> {
        sqlx::query(&self.sql(
            "UPDATE private_contacts SET blocked=1, changed_at=? WHERE tenant=? AND user_id=? AND changed_at<=?",
        ))
        .bind(at)
        .bind(tenant)
        .bind(user)
        .bind(at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
    /// The people who can be written to first: on record and not blocked.
    pub async fn open_contacts(&self, tenant: &str) -> Result<Vec<i64>> {
        Ok(sqlx::query_scalar(&self.sql(
            "SELECT user_id FROM private_contacts WHERE tenant=? AND blocked=0 AND user_id>0 ORDER BY user_id",
        ))
        .bind(tenant)
        .fetch_all(&self.pool)
        .await?)
    }
    /// `user`'s record as (first_at, last_at, blocked), for tests and queries.
    pub async fn contact(&self, tenant: &str, user: i64) -> Result<Option<(i64, i64, i64)>> {
        Ok(sqlx::query_as(&self.sql(
            "SELECT first_at,last_at,blocked FROM private_contacts WHERE tenant=? AND user_id=?",
        ))
        .bind(tenant)
        .bind(user)
        .fetch_optional(&self.pool)
        .await?)
    }
    /// The record filled from the raw archive, every bot at once, oldest
    /// update first so the newest word wins; returns the people added.
    /// Rows already on record are left as they are. The archive holds JSON
    /// as received (no spaces), so the private chats are found by text
    /// before they are read.
    pub async fn backfill_contacts(&self, conn: &mut sqlx::AnyConnection) -> Result<usize> {
        // (tenant, user) → (first, last, blocked, changed)
        let mut found: HashMap<(String, i64), (i64, i64, bool, i64)> = HashMap::new();
        {
            let mut rows = sqlx::query_as::<_, (String, String, i64)>(
                "SELECT tenant,body,received_at_ms FROM update_archive WHERE body LIKE '%\"type\":\"private\"%' ORDER BY received_at_ms,update_id",
            )
            .fetch(&mut *conn);
            while let Some((tenant, body, received)) = rows.try_next().await? {
                let Ok(update) = serde_json::from_str::<Value>(&body) else {
                    continue;
                };
                let Some(contact) = contact_of(&update) else {
                    continue;
                };
                let at = received / 1000;
                let entry =
                    found
                        .entry((tenant, contact.user))
                        .or_insert((at, at, contact.blocked, at));
                entry.0 = entry.0.min(at);
                entry.1 = entry.1.max(at);
                if at >= entry.3 {
                    entry.2 = contact.blocked;
                    entry.3 = at;
                }
            }
        }
        let mut added = 0;
        for ((tenant, user), (first, last, blocked, changed)) in found {
            added += sqlx::query(&self.sql(
                "INSERT OR IGNORE INTO private_contacts (tenant,user_id,first_at,last_at,blocked,changed_at) VALUES (?,?,?,?,?,?)",
            ))
            .bind(tenant)
            .bind(user)
            .bind(first)
            .bind(last)
            .bind(i64::from(blocked))
            .bind(changed)
            .execute(&mut *conn)
            .await?
            .rows_affected() as usize;
        }
        Ok(added)
    }
}
