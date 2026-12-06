//! 設我為管理員 (10-27, the user for the 業主: 「每一個外群都要有這個按鈕
//! …只要按下這個按鈕 就會自動把業主變成那個群的管理員…只會在機器人的私聊
//! 畫面中出現，而且只對業主 ID 顯示…前提是外羣的擁有者有給予機器人新增管
//! 理員的這個權限。沒有的話，就直接彈出提示」). On the private 群組詳情
//! panel of a group one of the bot's owners did not create (an 外群), that
//! owner sees 👑 設我為管理員. Pressed, the bot asks the platform live for
//! its own rights there: without 新增管理員 (`can_promote_members`) an alert
//! says the group gave it no such right, and nothing is sent; with it, the
//! owner is promoted with every right the bot itself holds (the platform
//! lets a bot pass on no more than its own), the audit log takes
//! `owner_promoted`, and the panel is drawn again. The group's own creator
//! is never promoted (they have it all), and someone who has left or was
//! banned is asked to join first. Only the bot's owners (on a clone, its
//! buyer; an engineer too) see or may press it.
use super::{
    api::ApiError,
    engine::Engine,
    lang,
    permission::{self, Permission},
};
use crate::model::{Callback, Effect};
use anyhow::{Result, bail};
use serde_json::{Value, json};

/// The button's callback prefix: `mkadmin:<group>`.
pub const PREFIX: &str = "mkadmin:";
/// The audit action of a promotion.
pub const AUDIT: &str = "owner_promoted";
/// The administrator rights a bot may pass on, as the platform names them.
const RIGHTS: [&str; 12] = [
    "can_manage_chat",
    "can_delete_messages",
    "can_manage_video_chats",
    "can_restrict_members",
    "can_promote_members",
    "can_change_info",
    "can_invite_users",
    "can_post_stories",
    "can_edit_stories",
    "can_delete_stories",
    "can_pin_messages",
    "can_manage_topics",
];

/// The `promoteChatMember` body that gives `user` every right `bot` (its
/// member record) holds in `chat`; 管理群組 always, which is what makes an
/// administrator at all.
pub fn promotion(chat: i64, user: i64, bot: &Value) -> Value {
    let mut body = json!({"chat_id":chat,"user_id":user,"is_anonymous":false});
    for right in RIGHTS {
        body[right] = json!(bot[right] == true || right == "can_manage_chat");
    }
    body
}
/// Whether `member` (a record) is in the group at all: a member, an
/// administrator, the creator or a restricted member; not one who left or
/// was banned.
fn present(member: &Value) -> bool {
    matches!(
        member["status"].as_str(),
        Some("creator" | "administrator" | "member" | "restricted")
    )
}

/// Why the platform refused a promotion, in the owner's language: a known
/// refusal named plainly, anything else as it is, and the platform's own
/// words always at the end (short: an alert takes 200 characters).
pub fn refusal(language: &str, said: Option<&str>) -> String {
    let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
    let upper = said.unwrap_or("").to_ascii_uppercase();
    let has = |words: &[&str]| words.iter().any(|w| upper.contains(w));
    let why = if has(&["ADMINS_TOO_MUCH"]) {
        tr(
            "群裡的管理員已滿（Telegram 上限 50 位）。請群主先撤掉不用的管理員。",
            "群里的管理员已满（Telegram 上限 50 位）。请群主先撤掉不用的管理员。",
            "The group has the most administrators Telegram allows (50). Ask its owner to remove some.",
        )
    } else if has(&[
        "USER_NOT_MUTUAL_CONTACT",
        "USER_PRIVACY_RESTRICTED",
        "USER_RESTRICTED",
    ]) {
        tr(
            "你的 Telegram 帳號限制了別人把你設為管理員。請群主在群組設定裡手動設定你。",
            "你的 Telegram 帐号限制了别人把你设为管理员。请群主在群组设置里手动设置你。",
            "Your Telegram account does not let others make you an administrator. Ask the group's owner to do it by hand.",
        )
    } else if has(&["RIGHT_FORBIDDEN"]) {
        tr(
            "Telegram 不讓機器人給出這些權限。請群主在群組設定裡手動設定你。",
            "Telegram 不让机器人给出这些权限。请群主在群组设置里手动设置你。",
            "Telegram would not let the bot give these rights. Ask the group's owner to do it by hand.",
        )
    } else if has(&["CHAT_ADMIN_REQUIRED", "NOT ENOUGH RIGHTS"]) {
        tr(
            "機器人改不了你的身分（你可能是別人任命的管理員）。請群主在群組設定裡手動設定你。",
            "机器人改不了你的身份（你可能是别人任命的管理员）。请群主在群组设置里手动设置你。",
            "The bot cannot change you (someone else may have made you an administrator). Ask the group's owner to do it by hand.",
        )
    } else {
        tr(
            "請群主在群組設定裡手動把你設為管理員。",
            "请群主在群组设置里手动把你设为管理员。",
            "Ask the group's owner to make you an administrator by hand.",
        )
    };
    let head = tr(
        "⚠️ Telegram 拒絕了這次設定。",
        "⚠️ Telegram 拒绝了这次设置。",
        "⚠️ Telegram refused. ",
    );
    let words: String = said.unwrap_or("").chars().take(60).collect();
    if words.is_empty() {
        format!("{head}{why}")
    } else {
        format!("{head}{why}\n（Telegram：{words}）")
    }
}

impl Engine {
    /// Whether `viewer` is one of this bot's owners who did not create
    /// `chat`: for whom the panel shows the button. The viewer's record
    /// comes from the short-lived cache (the panel is a view); a group
    /// that will not say (the bot is out) shows no button.
    pub(super) async fn offers_promotion(&self, chat: i64, viewer: i64, at: i64) -> Result<bool> {
        if chat >= 0 || viewer <= 0 || !self.owned_by(viewer).await? {
            return Ok(false);
        }
        match self.cached_member_or_none(chat, viewer, at).await? {
            Some(member) => Ok(member["status"] != "creator"),
            None => Ok(false),
        }
    }
    /// `cached_member`, with `None` where the platform refuses to say.
    async fn cached_member_or_none(&self, chat: i64, user: i64, at: i64) -> Result<Option<Value>> {
        if let Some(member) = self.lookups.member(chat, user, at) {
            return Ok(Some(member));
        }
        match self
            .api
            .call("getChatMember", json!({"chat_id":chat,"user_id":user}))
            .await
        {
            Ok(member) => {
                self.lookups.put_member(chat, user, member.clone(), at);
                Ok(Some(member))
            }
            Err(error) if error.refused() => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
    /// 👑 設我為管理員 pressed: the alert in the callback's answer (relayed
    /// onto the panel where the click was acknowledged early), and the
    /// panel drawn again.
    pub(super) async fn promote_callback(
        &self,
        callback: &Callback,
        language: &str,
    ) -> Result<Vec<Effect>> {
        let user = callback.from.id;
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let Some(chat) = callback
            .data
            .strip_prefix(PREFIX)
            .and_then(|v| v.parse::<i64>().ok())
        else {
            bail!("按鈕資料無效。");
        };
        if chat >= 0 {
            bail!("按鈕資料無效。");
        }
        if !self.owned_by(user).await? {
            bail!("此功能只限業主使用。");
        }
        self.require_scope(chat).await?;
        // Both records live: a right given a minute ago must count.
        let (bot, me) = tokio::join!(
            self.api.call(
                "getChatMember",
                json!({"chat_id":chat,"user_id":self.bot_id})
            ),
            self.api
                .call("getChatMember", json!({"chat_id":chat,"user_id":user}))
        );
        let bot = match bot {
            Ok(bot) => bot,
            Err(error) if error.refused() => bail!(tr(
                "機器人已不在這個群，或不是管理員。",
                "机器人已不在这个群，或不是管理员。",
                "The bot is no longer in this group, or is not an administrator."
            )),
            Err(error) => return Err(error.into()),
        };
        let alert = |text: &str| {
            Effect::new(
                "answerCallbackQuery",
                json!({"callback_query_id":callback.id,"text":text,"show_alert":true}),
            )
        };
        let mut effects = vec![];
        if !permission::allowed(&bot, Permission::Promote) {
            effects.push(alert(tr(
                "⚠️ 機器人並沒有被賦予「新增管理員」權限，無法把你設為管理員。請群主在機器人的管理員權限裡打開「新增管理員」。",
                "⚠️ 机器人并没有被赋予「添加管理员」权限，无法把你设为管理员。请群主在机器人的管理员权限里打开「添加管理员」。",
                "⚠️ The bot was not given the Add Administrators right, so it cannot make you an administrator. Ask the group's owner to enable it for the bot.",
            )));
            effects.push(self.manage_panel(chat, user, language).await?);
            return Ok(effects);
        }
        let me = match me {
            Ok(me) => me,
            Err(error) if error.refused() => Value::Null,
            Err(error) => return Err(error.into()),
        };
        if me["status"] == "creator" {
            effects.push(alert(tr(
                "你是這個群的群主，本來就有全部權限。",
                "你是这个群的群主，本来就有全部权限。",
                "You created this group and already have every right.",
            )));
            effects.push(self.manage_panel(chat, user, language).await?);
            return Ok(effects);
        }
        if !present(&me) {
            effects.push(alert(tr(
                "⚠️ 你還不在這個群裡，請先加入群組，再按一次。",
                "⚠️ 你还不在这个群里，请先加入群组，再按一次。",
                "⚠️ You are not in this group yet. Join it, then press again.",
            )));
            effects.push(self.manage_panel(chat, user, language).await?);
            return Ok(effects);
        }
        let body = promotion(chat, user, &bot);
        match self.api.call_said("promoteChatMember", body.clone()).await {
            Ok(_) => {
                let rights: Vec<&str> = RIGHTS
                    .into_iter()
                    .filter(|right| body[right] == true)
                    .collect();
                self.db
                    .audit(
                        &self.scope(chat),
                        user,
                        AUDIT,
                        &json!({"rights":rights,"was":me["status"]}),
                    )
                    .await?;
                // The record the panel reads is stale now.
                self.lookups.put_member(
                    chat,
                    user,
                    json!({"status":"administrator","user":me["user"],"can_manage_chat":true}),
                    crate::db::now(),
                );
                effects.push(alert(tr(
                    "✅ 已把你設為這個群的管理員（權限和機器人相同）。",
                    "✅ 已把你设为这个群的管理员（权限和机器人相同）。",
                    "✅ You are now an administrator of this group, with the bot's own rights.",
                )));
            }
            // This deployment's own scope said no: Telegram never saw it
            // (11-15 補六十八: so it was, every press, while the scope left
            // promotions out), so it is not called Telegram's refusal.
            Err((ApiError::ScopeDenied, _)) => {
                tracing::warn!(chat, "owner promotion outside scope");
                effects.push(alert(tr(
                    "⚠️ 這台機器人的部署範圍不允許在這個群設定管理員（還沒送到 Telegram）。請聯絡工程師。",
                    "⚠️ 这台机器人的部署范围不允许在这个群设置管理员（还没送到 Telegram）。请联系工程师。",
                    "⚠️ This bot's deployment scope does not allow setting administrators in this group (nothing was sent to Telegram). Contact the engineer.",
                )));
            }
            Err((error, said)) if error.refused() => {
                // The platform's words are the only record of why (11-15: a
                // refusal with the bot holding every right, the owner a plain
                // member and two administrators in all could not be told).
                tracing::warn!(
                    chat,
                    said = said.as_deref().unwrap_or(""),
                    "owner promotion refused"
                );
                effects.push(alert(&refusal(language, said.as_deref())));
            }
            Err((error, _)) => return Err(error.into()),
        }
        effects.push(self.manage_panel(chat, user, language).await?);
        Ok(effects)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn promotion_passes_on_only_the_bots_rights() {
        let bot = json!({"status":"administrator","can_delete_messages":true,
            "can_restrict_members":true,"can_promote_members":true,"can_pin_messages":false});
        let body = promotion(-100, 7, &bot);
        assert_eq!(body["chat_id"], -100);
        assert_eq!(body["user_id"], 7);
        assert_eq!(body["is_anonymous"], false);
        assert_eq!(body["can_manage_chat"], true);
        assert_eq!(body["can_delete_messages"], true);
        assert_eq!(body["can_promote_members"], true);
        assert_eq!(body["can_pin_messages"], false);
        assert_eq!(body["can_change_info"], false);
        assert_eq!(body["can_manage_topics"], false);
    }
    #[test]
    fn a_refusal_names_its_reason_and_keeps_the_platforms_words() {
        let text = refusal("zh-CN", Some("Bad Request: ADMINS_TOO_MUCH"));
        assert!(text.contains("上限 50"), "{text}");
        assert!(
            text.ends_with("（Telegram：Bad Request: ADMINS_TOO_MUCH）"),
            "{text}"
        );
        let text = refusal("zh-TW", Some("Bad Request: not enough rights"));
        assert!(text.contains("別人任命"), "{text}");
        let text = refusal("zh-CN", Some("Bad Request: USER_NOT_MUTUAL_CONTACT"));
        assert!(text.contains("帐号限制"), "{text}");
        let text = refusal("zh-CN", Some("Bad Request: SOMETHING_NEW"));
        assert!(text.contains("手动把你设为管理员"), "{text}");
        assert!(text.contains("SOMETHING_NEW"), "{text}");
        // No words from the platform: no empty brackets.
        assert!(!refusal("zh-CN", None).contains("Telegram："));
        // An alert takes 200 characters, whatever the platform said.
        let long = "Bad Request: ".to_string() + &"X".repeat(500);
        for language in ["zh-TW", "zh-CN", "en"] {
            for said in [
                Some(long.as_str()),
                Some("Bad Request: USER_NOT_MUTUAL_CONTACT"),
                None,
            ] {
                let n = refusal(language, said).chars().count();
                assert!(n <= 200, "{language} {n}");
            }
        }
    }
    #[test]
    fn only_someone_in_the_group_is_present() {
        for status in ["creator", "administrator", "member", "restricted"] {
            assert!(present(&json!({"status":status})), "{status}");
        }
        for status in ["left", "kicked"] {
            assert!(!present(&json!({"status":status})), "{status}");
        }
        assert!(!present(&Value::Null));
    }
}
