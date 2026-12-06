//! 匿名管理員 (09-28, 處置修正): an anonymous administrator posts as the group
//! itself, so nobody knows who asks. A word that acts for someone (reply
//! moderation with 撤销警告 and 警告次数, `警告 @…`, the whitelist and door
//! words, the open/close words, the AI test, the reaction test, the
//! moderation commands) is not
//! run: the bot says briefly, in the group, to turn anonymity off and send it
//! again (09-28 使用者逐項核對: no confirmation button). The hint deletes
//! itself after 15 seconds, and a group gets at most one in each 15 seconds.
use super::{engine::Engine, lang};
use crate::{
    model::{Message, Scope},
    moderation::{rules, warnings},
};
use anyhow::Result;

/// How long the hint stays, and the window a group gets one hint in, in
/// seconds (the hint is a `warnings::brief`, which deletes itself after 15).
pub const ANONYMOUS_HINT_SECONDS: i64 = 15;
/// The commands that act on a member, and /lottery, for whom the owner
/// allowed (09-30).
const COMMANDS: [&str; 6] = ["/mute", "/unmute", "/ban", "/unban", "/kick", "/lottery"];

impl Engine {
    /// Whether an anonymous administrator's `text` acts for someone, as the
    /// group is set up now: those words are not run. Anything else (ordinary
    /// chat, other commands) goes on as usual.
    pub(super) async fn anonymous_word(
        &self,
        scope: &Scope,
        message: &Message,
        text: &str,
    ) -> Result<bool> {
        let command = |text: &str| {
            let first = text.split_whitespace().next().unwrap_or("");
            let (name, address) = first.split_once('@').unwrap_or((first, ""));
            COMMANDS.contains(&name)
                && (address.is_empty() || address.eq_ignore_ascii_case(&self.username))
        };
        if command(text) {
            return Ok(true);
        }
        let trimmed = text.trim();
        if matches!(trimmed, "测挂" | "測掛" | "反應測試" | "反应测试") {
            return Ok(true);
        }
        // A group command alias of a moderation command.
        if let Some(aliased) = super::groupcmds::alias(&self.db, scope, text).await?
            && command(&aliased)
        {
            return Ok(true);
        }
        let replying = message.reply_to_message.is_some();
        let warn: rules::WarnSettings = self.db.settings(scope, "warn").await?;
        let said = |word: &str| !word.is_empty() && text == word;
        if replying
            && ((warn.enabled
                && (said(&warn.warn_word)
                    || said(&warn.ban_word)
                    || said(&warn.unmute_word)
                    || warn.mute_minutes(text).is_some()))
                || (warn.bite && said(&warn.bite_word))
                || (warn.revoke && rules::WarnSettings::says(text, &warn.revoke_word)))
        {
            return Ok(true);
        }
        // 警告次数 (09-28): whose count is it, or who asks for a member's?
        if warn.count && rules::WarnSettings::says(text, &warn.count_word) {
            return Ok(true);
        }
        if warn.enabled
            && super::mentions::has_mention(message)
            && warnings::mention_command(
                message,
                &[
                    (warn.warn_word.as_str(), false),
                    (warn.ban_word.as_str(), true),
                ],
            )
            .is_some()
        {
            return Ok(true);
        }
        let cleanup: rules::CleanupSettings = self.db.settings(scope, "cleanup").await?;
        if replying && (said(&cleanup.whitelist_word) || said(&cleanup.unwhitelist_word)) {
            return Ok(true);
        }
        let block: rules::LinkBlockSettings = self.db.settings(scope, "linkblock").await?;
        if block.door(text).is_some() && warnings::link_rules_on(self, scope, &block).await? {
            return Ok(true);
        }
        let toggle: crate::content::message::Toggle = self.db.settings(scope, "toggle").await?;
        if toggle.enabled && (said(&toggle.open_word) || said(&toggle.close_word)) {
            return Ok(true);
        }
        let ai: crate::moderation::ai::Settings = self.db.settings(scope, "ai").await?;
        // 「测」 in reply to a message already deleted too (補五十二).
        Ok(
            crate::moderation::ai::test_sample(message, &ai.test_word).is_some()
                || crate::moderation::ai::deleted_reply(message, &ai.test_word).is_some(),
        )
    }
    /// The hint, in the deployment's language, once per group in each
    /// 15-second window: the job id is the window, so a burst of words gets
    /// one reply.
    pub(super) async fn anonymous_hint(&self, scope: &Scope, at: i64) -> Result<()> {
        let language = lang::default_language();
        let effect = warnings::brief(
            scope.chat,
            &language,
            lang::choose(
                &language,
                "匿名身分無法使用這個口令，請關閉匿名後再發。",
                "匿名身份无法使用这个口令，请关闭匿名后再发。",
                "Commands don't work while you post anonymously; turn off anonymity and send it again.",
            ),
        )?;
        self.db
            .enqueue(
                &format!(
                    "{}:anonhint:{}:{}",
                    self.tenant,
                    scope.chat,
                    at.div_euclid(ANONYMOUS_HINT_SECONDS)
                ),
                scope,
                "telegram",
                &serde_json::to_value(effect)?,
                at,
            )
            .await
    }
}
