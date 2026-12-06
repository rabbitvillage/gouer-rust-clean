//! 保護名單 (10-26, the user: 「業主與他業主認定的白名單的管理員不能被封鎖與
//! 禁言」; 問答 the same day: the 白名單 is the 授權名單, it holds in every
//! group the bot serves, and a ban, a kick and a mute are all held back, by
//! hand or by rule, while removals and warnings go on as before): the bot
//! never bans, kicks or mutes its owners (第一組, and an engineer, who
//! stands as one) or the people on its 授權名單 (第二組), whoever asks and
//! wherever. For these three actions it takes the place of 10-10's 「不是
//! 自己的地盤不撒野」: the rules still remove their messages and count their
//! warnings, and the platform's own administrators are untouchable as
//! before.
//!
//! Two layers:
//! - where it is asked for (a command, a reply word, the member menu, the
//!   AI card, a rule's penalty), the bot says so, or does the removal
//!   alone, so that no notice tells of a ban that never comes;
//! - and last, just before anything is sent (`runtime`), a ban, a kick or a
//!   mute on one of them is held back whatever asked for it ([`target`]):
//!   a job whose effects follow it (a notice, a kick's second half) is
//!   held back with it.
//!
//! Who is protected is asked each time: someone taken off the 授權名單 is
//! not protected from then on. Lifting a ban or a mute is never held back.
use crate::{
    bot::{engine::Engine, operators, standing},
    db::Database,
    model::Effect,
};
use anyhow::{Result, bail};
use serde_json::Value;

/// What the one asking is told (in the reader's language through
/// `error.` in the interface texts).
pub const REFUSAL: &str = "不能封禁、踢出或禁言業主與授權名單上的人。";

/// [`REFUSAL`] in `language`.
pub fn refusal(language: &str) -> &'static str {
    crate::bot::lang::choose(
        language,
        REFUSAL,
        "不能封禁、踢出或禁言业主与授权名单上的人。",
        "The bot's owners and the people on its authorized list cannot be banned, removed or muted.",
    )
}

/// Whether `user` is one the bot of `tenant` never bans, kicks or mutes:
/// one of its owners (an engineer too), or on its 授權名單.
pub async fn protected(db: &Database, tenant: &str, user: i64) -> Result<bool> {
    if user <= 0 {
        return Ok(false);
    }
    Ok(standing::is_owner(db, tenant, user).await? || operators::listed(db, tenant, user).await?)
}

/// The member `effect` would ban, remove or mute, if it would: a ban; a
/// lift sent without `only_if_banned` (the platform then removes a member
/// who is in: a kick's second half, or a kick by itself); a restriction
/// that takes away their messages ([`silences`]). `None` for anything else,
/// lifting a ban or a mute among them.
pub fn target(effect: &Effect) -> Option<i64> {
    let user = effect.body["user_id"].as_i64().filter(|user| *user > 0)?;
    let takes = match effect.method.as_str() {
        "banChatMember" => true,
        "unbanChatMember" => effect.body["only_if_banned"] != true,
        "restrictChatMember" => silences(&effect.body["permissions"]),
        _ => false,
    };
    takes.then_some(user)
}

/// Whether a restriction's `permissions` take a member's messages away: a
/// mute names what it takes (`can_send_messages: false`) and gives nothing.
/// What lifts a mute gives the group's own permissions back, with
/// something allowed among them (or nothing named at all, filled in with
/// the group's just before it is sent); a group whose own permissions
/// allow nothing is closed to everyone, and a member there could not
/// write anyway.
pub fn silences(permissions: &Value) -> bool {
    permissions["can_send_messages"] == false
        && !permissions
            .as_object()
            .is_some_and(|named| named.values().any(|allowed| *allowed == true))
}

impl Engine {
    /// [`protected`] on this bot.
    pub async fn protects(&self, user: i64) -> Result<bool> {
        protected(&self.db, &self.tenant, user).await
    }
    /// For a ban, a kick or a mute asked for by someone: refused with
    /// [`REFUSAL`] when `target` is protected.
    pub async fn ensure_unprotected(&self, target: i64) -> Result<()> {
        if self.protects(target).await? {
            bail!(REFUSAL);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn effect(method: &str, body: Value) -> Effect {
        Effect::new(method, body)
    }

    #[test]
    fn bans_kicks_and_mutes_are_held_back_and_lifts_are_not() {
        let ban = effect("banChatMember", json!({"chat_id":-1,"user_id":7}));
        assert_eq!(target(&ban), Some(7));
        let timed = effect(
            "banChatMember",
            json!({"chat_id":-1,"user_id":7,"until_date":10}),
        );
        assert_eq!(target(&timed), Some(7));
        // A lift that removes whoever is in: a kick.
        let kick = effect("unbanChatMember", json!({"chat_id":-1,"user_id":7}));
        assert_eq!(target(&kick), Some(7));
        let lift = effect(
            "unbanChatMember",
            json!({"chat_id":-1,"user_id":7,"only_if_banned":true}),
        );
        assert_eq!(target(&lift), None);
        let mute = effect(
            "restrictChatMember",
            json!({"chat_id":-1,"user_id":7,"permissions":{"can_send_messages":false},"until_date":10}),
        );
        assert_eq!(target(&mute), Some(7));
        // The manual unmute, before the group's permissions are filled in.
        let unmute = effect(
            "restrictChatMember",
            json!({"chat_id":-1,"user_id":7,"permissions":{}}),
        );
        assert_eq!(target(&unmute), None);
        // A lift with the group's own permissions, media off for everyone.
        let restored = effect(
            "restrictChatMember",
            json!({"chat_id":-1,"user_id":7,"permissions":{"can_send_messages":true,"can_send_photos":false}}),
        );
        assert_eq!(target(&restored), None);
        // A closed group's permissions keep what else it allows.
        let closed = effect(
            "restrictChatMember",
            json!({"chat_id":-1,"user_id":7,"permissions":{"can_send_messages":false,"can_invite_users":true}}),
        );
        assert_eq!(target(&closed), None);
        // A channel's ban and anything sent to a chat are no one's.
        let sender = effect(
            "banChatSenderChat",
            json!({"chat_id":-1,"sender_chat_id":-100}),
        );
        assert_eq!(target(&sender), None);
        let message = effect("sendMessage", json!({"chat_id":-1,"text":"hi"}));
        assert_eq!(target(&message), None);
    }
}
