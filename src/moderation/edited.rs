//! 刪除已編輯訊息 (1.1 補六十一, 10-28; the user: 「小明編輯了自己的訊息，由
//! 110變成111。這時候，機器人就要把 111 這則訊息給刪除，但不需要提供任何的
//! 通知」). A switch on 自動刪除, off unless turned on.
//!
//! Telegram hands the bot an edit at once, as the message's new version
//! (`edited_message`) with its number: the bot deletes it by that number,
//! nothing is looked for. What it does not say is what changed, and many of
//! its edits change nothing a member wrote. On the owner's host (10-24 to
//! 10-28) 202 of the 331 edits whose first version the bot had kept read
//! the same, each with a fresh `edit_date`: a member tag given (25 of one
//! member's messages at once, some a year old), a reaction. So what a
//! member wrote is fingerprinted as first seen (`message_history.digest`)
//! and as last seen, and only an edit that changes it counts.
//!
//! Members edit their messages for 48 hours (the platform's own limit) and
//! a bot deletes for as long; an edit of an older one (the platform's own,
//! as above) is left alone, and so is one of a message the bot holds no
//! fingerprint of (sent before 1.1 補六十一, or never shown to it).
use crate::{
    db::Database,
    model::{Message, Scope},
};
use anyhow::Result;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// How long after it was sent an edited message still goes: as long as a
/// bot can delete it (the warnings' clean-up margin, 47 hours 50 minutes).
pub const WINDOW: i64 = super::warnings::CLEAN_UP_SECONDS;
/// The media a member's message carries, by the file's lasting id.
const MEDIA: [&str; 8] = [
    "photo",
    "video",
    "animation",
    "audio",
    "document",
    "voice",
    "video_note",
    "sticker",
];

/// What a member wrote: the words, their links and formatting, and the
/// media by `file_unique_id` (`file_id` differs from one update to the
/// next). Not the sender (a member tag), nor a live location's place or a
/// checklist's ticks, which change without the member editing.
pub fn digest(message: &Message) -> String {
    // A mention keeps the person, not their name as it was then.
    let entities = |list: &[Value]| -> Vec<Value> {
        list.iter()
            .map(|e| {
                json!([
                    e["type"],
                    e["offset"],
                    e["length"],
                    e["url"],
                    e["user"]["id"],
                    e["custom_emoji_id"]
                ])
            })
            .collect()
    };
    let media: Vec<Value> = MEDIA
        .iter()
        .filter_map(|kind| {
            let item = message.extra.get(*kind)?;
            let item = if *kind == "photo" {
                item.as_array()?.last()?
            } else {
                item
            };
            Some(json!([kind, item.get("file_unique_id")]))
        })
        .collect();
    let canonical = json!([
        message.text,
        message.caption,
        entities(&message.entities),
        entities(&message.caption_entities),
        media
    ]);
    Sha256::digest(canonical.to_string().as_bytes())[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// An edit that changed what the bot last saw of a message.
pub struct Change {
    /// The fingerprint it had: empty for a message sent before 1.1 補六十一,
    /// whose edit is only noted.
    pub before: String,
    pub now: String,
}
impl Change {
    /// Whether what the member wrote is known to have changed.
    pub fn rewritten(&self) -> bool {
        !self.before.is_empty()
    }
}

/// What `message`, an edit, changed: `None` when the bot holds no
/// fingerprint of it or nothing it fingerprints changed. Nothing is
/// written: [`remember`] follows once the edit is dealt with, so an edit
/// handled again (a retry) is still taken for one.
pub async fn compare(db: &Database, scope: &Scope, message: &Message) -> Result<Option<Change>> {
    let stored: Option<String> = sqlx::query_scalar(
        &db.sql("SELECT digest FROM message_history WHERE tenant=? AND chat_id=? AND message_id=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(message.message_id)
    .fetch_optional(&db.pool)
    .await?;
    let now = digest(message);
    Ok(stored
        .filter(|before| *before != now)
        .map(|before| Change { before, now }))
}

/// The fingerprint follows the edit, whether the switch is on or not, so a
/// later edit that changes nothing is not taken for one.
pub async fn remember(db: &Database, scope: &Scope, message: i64, change: &Change) -> Result<()> {
    sqlx::query(
        &db.sql(
            "UPDATE message_history SET digest=? WHERE tenant=? AND chat_id=? AND message_id=?",
        ),
    )
    .bind(&change.now)
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(message)
    .execute(&db.pool)
    .await?;
    Ok(())
}

/// Whether an edit the member made goes: not a bot's message, nor one sent
/// through an inline bot or the linked channel's post (the bot or the
/// channel edits those), and one sent within [`WINDOW`] of `at`.
pub fn removable(message: &Message, at: i64) -> bool {
    !message.from.as_ref().is_some_and(|user| user.is_bot)
        && !message.extra.contains_key("via_bot")
        && !super::sender::automatic_forward(message)
        && at.saturating_sub(message.date) <= WINDOW
}
