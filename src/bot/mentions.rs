//! Who a group message's @mention names, for the features that act on a
//! mentioned member (`警告 @someone`, `/points @someone`, 處置紀錄, AI 助手).
//! Taken out of the group card code when 群名片 was paused (09-29); the card
//! code itself is kept under 參考資料/群名片-20260929.
use crate::{
    db::Database,
    model::{Message, User},
};
use anyhow::Result;
use serde_json::Value;

/// A mentioned member: the user a text mention carries, or an @username.
#[derive(Clone, Debug)]
pub enum Target {
    User(User),
    Username(String),
}
/// Whether the message mentions anyone (cheap check before reading settings).
pub fn has_mention(message: &Message) -> bool {
    message
        .entities
        .iter()
        .chain(message.caption_entities.iter())
        .any(|e| matches!(e["type"].as_str(), Some("mention" | "text_mention")))
}
/// The member one mention entity names. Offsets count UTF-16 units, as the
/// platform sends them (an emoji before the @ used to break the name).
pub fn mention_of(entity: &Value, text: &str) -> Option<Target> {
    match entity["type"].as_str() {
        Some("text_mention") => {
            let user: User = serde_json::from_value(entity["user"].clone()).ok()?;
            (!user.is_bot).then_some(Target::User(user))
        }
        Some("mention") => {
            let units: Vec<u16> = text.encode_utf16().collect();
            let offset = entity["offset"].as_u64()? as usize;
            let end = offset.checked_add(entity["length"].as_u64()? as usize)?;
            let name = String::from_utf16(units.get(offset + 1..end)?).ok()?;
            (name.len() >= 4
                && name.len() <= 32
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
            .then_some(Target::Username(name))
        }
        _ => None,
    }
}
/// A mentioned member as a user: a text mention carries the user; an
/// @username is looked up among the users this bot has seen.
pub(crate) async fn resolve(db: &Database, tenant: &str, target: Target) -> Result<Option<User>> {
    match target {
        Target::User(user) => Ok(Some(user)),
        Target::Username(name) => {
            // `_` is common in usernames and a LIKE wildcard: escape it.
            let pattern = format!(
                "%\"username\":\"{}\"%",
                name.to_lowercase().replace('_', "\\_")
            );
            let body: Option<String> = sqlx::query_scalar(&db.sql(
                "SELECT body FROM users WHERE tenant=? AND LOWER(body) LIKE ? ESCAPE '\\' ORDER BY user_id LIMIT 1",
            ))
            .bind(tenant)
            .bind(pattern)
            .fetch_optional(&db.pool)
            .await?;
            Ok(body.and_then(|b| serde_json::from_str(&b).ok()))
        }
    }
}
