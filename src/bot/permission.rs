use super::api::BotApi;
use crate::moderation::rules::Penalty;
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub enum Permission {
    Manage,
    Restrict,
    Delete,
    Post,
    Invite,
    Promote,
    Pin,
    Edit,
}
pub fn allowed(member: &Value, permission: Permission) -> bool {
    match member["status"].as_str() {
        Some("creator") => true,
        Some("administrator") => match permission {
            Permission::Manage => true,
            Permission::Restrict => member["can_restrict_members"] == true,
            Permission::Delete => member["can_delete_messages"] == true,
            Permission::Post => member["can_post_messages"] == true,
            Permission::Invite => member["can_invite_users"] == true,
            Permission::Promote => member["can_promote_members"] == true,
            Permission::Pin => member["can_pin_messages"] == true,
            Permission::Edit => member["can_edit_messages"] == true,
        },
        _ => false,
    }
}

/// Live platform rights, later checked against the policy actually being
/// committed. Only the bot's: whoever may operate the bot (`standing`) acts
/// with its rights, not their own.
pub struct AutomaticSettingAccess {
    kind: String,
    bot: Value,
}
impl AutomaticSettingAccess {
    pub async fn load(api: &dyn BotApi, chat: i64, bot: i64) -> Result<Self> {
        // Two independent lookups in one round trip's time.
        let (bot, info) = tokio::try_join!(
            api.call("getChatMember", json!({"chat_id":chat,"user_id":bot})),
            api.call("getChat", json!({"chat_id":chat}))
        )?;
        Ok(Self {
            kind: info["type"].as_str().unwrap_or_default().into(),
            bot,
        })
    }
    pub fn require(&self, policy: &Value) -> Result<()> {
        ensure!(
            matches!(self.kind.as_str(), "group" | "supergroup"),
            "自動群管只能在群組啟用。"
        );
        ensure!(
            allowed(&self.bot, Permission::Delete),
            "機器人需要刪除訊息權限，才能啟用或修改運作中的自動群管。"
        );
        let penalty: Penalty = serde_json::from_value(policy["penalty"].clone())?;
        if penalty != Penalty::Delete {
            ensure!(
                allowed(&self.bot, Permission::Restrict),
                "機器人需要限制成員權限，才能設定自動禁言、踢出或封禁。"
            );
        }
        ensure!(
            penalty != Penalty::Mute || self.kind == "supergroup",
            "自動禁言需要超級群組；請先升級群組或改用其他處置。"
        );
        Ok(())
    }
}
/// The actor's and this bot's `permission` in `chat`: for a chat other than
/// the one being managed, where the actor's own standing is what lets them
/// use it (a lottery's push channel or check-in group). In the managed chat
/// itself only the bot's right counts ([`require_bot`]).
pub async fn require_pair(
    api: &dyn BotApi,
    chat: i64,
    actor: i64,
    bot_id: i64,
    permission: Permission,
) -> Result<()> {
    let (_, bot) = tokio::try_join!(require(api, chat, actor, permission), async {
        api.call("getChatMember", json!({"chat_id":chat,"user_id":bot_id}))
            .await
            .map_err(anyhow::Error::from)
    })?;
    if !allowed(&bot, permission) {
        bail!("機器人在目標群組或頻道缺少執行權限。");
    }
    Ok(())
}
/// This bot's `permission` in the chat it manages. Whoever may operate the
/// bot there (the creator, or someone they listed, 1.1) acts with the bot's
/// rights, whatever their own; another chat (a push channel, a check-in
/// group) still asks the actor's own right there, see [`require_pair`].
pub async fn require_bot(
    api: &dyn BotApi,
    chat: i64,
    bot_id: i64,
    permission: Permission,
) -> Result<()> {
    let bot = api
        .call("getChatMember", json!({"chat_id":chat,"user_id":bot_id}))
        .await?;
    if !allowed(&bot, permission) {
        bail!("機器人在目標群組或頻道缺少執行權限。");
    }
    Ok(())
}
/// The bot's right to pin in the chat it manages (see [`require_bot`]).
pub async fn require_pin(api: &dyn BotApi, chat: i64, bot_id: i64) -> Result<()> {
    let info = api.call("getChat", json!({"chat_id":chat})).await?;
    let permission = match info["type"].as_str() {
        Some("channel") => Permission::Edit,
        Some("group" | "supergroup") => Permission::Pin,
        _ => bail!("置頂功能需要群組或頻道。"),
    };
    require_bot(api, chat, bot_id, permission).await
}
pub async fn require_channel_post(
    api: &dyn BotApi,
    chat: i64,
    actor: i64,
    bot_id: i64,
) -> Result<()> {
    let info = api.call("getChat", json!({"chat_id":chat})).await?;
    if info["type"] != "channel" {
        bail!("推播目標必須是頻道。");
    }
    require_pair(api, chat, actor, bot_id, Permission::Post).await
}
/// A chat 發言檢查's 必須訂閱頻道 may name (10-03): one this bot administers,
/// which is what lets it tell who has joined. Asked when the list is
/// entered, so that a wrong number, or a channel the bot was never added
/// to, is refused there instead of being met on every member's message.
/// Only a channel or a group has a negative number, so nothing else gets
/// as far as the platform. A rate limit or a lost connection stays the
/// platform's own error, as elsewhere: the entry is tried again.
pub async fn require_subscribable(api: &dyn BotApi, chat: i64, bot_id: i64) -> Result<()> {
    ensure!(
        chat < 0,
        "頻道編號是 -100 開頭的負數，例如 -1001234567890。"
    );
    // Two independent lookups in one round trip's time.
    let (info, bot) = tokio::join!(
        api.call("getChat", json!({"chat_id":chat})),
        api.call("getChatMember", json!({"chat_id":chat,"user_id":bot_id}))
    );
    match info {
        Ok(_) => {}
        Err(error) if error.refused() => {
            bail!("找不到這個頻道。請確認編號（-100 開頭），並先把機器人加為該頻道的管理員。")
        }
        Err(error) => return Err(error.into()),
    }
    let administers = match bot {
        Ok(bot) => allowed(&bot, Permission::Manage),
        Err(error) if error.refused() => false,
        Err(error) => return Err(error.into()),
    };
    ensure!(
        administers,
        "機器人不是這個頻道的管理員。請先把機器人加為該頻道的管理員，再重新輸入。"
    );
    Ok(())
}
/// A chat a lottery may require its entrants to have joined (10-03): a
/// group or a channel this bot administers, which is what lets it tell who
/// is in it. `chat` is its number or its @name, as entered; the answer is
/// its number. Asked when the list is entered and again at publication
/// (the conditions are locked from then on), so that a chat the bot cannot
/// ask about is refused there, instead of being met by every member who
/// enters. A rate limit or a lost connection stays the platform's own
/// error, as in [`require_subscribable`].
pub async fn require_joinable(api: &dyn BotApi, chat: &Value, bot_id: i64) -> Result<i64> {
    let info = match api.call("getChat", json!({"chat_id":chat})).await {
        Ok(info) => info,
        Err(error) if error.refused() => {
            bail!("找不到這個群組或頻道。請確認編號或 @帳號，並先把機器人加為它的管理員。")
        }
        Err(error) => return Err(error.into()),
    };
    ensure!(
        matches!(
            info["type"].as_str(),
            Some("group" | "supergroup" | "channel")
        ),
        "必須指定群組或頻道。"
    );
    let Some(id) = info["id"].as_i64() else {
        bail!("無法辨識群組。")
    };
    let administers = match api
        .call("getChatMember", json!({"chat_id":id,"user_id":bot_id}))
        .await
    {
        Ok(bot) => allowed(&bot, Permission::Manage),
        Err(error) if error.refused() => false,
        Err(error) => return Err(error.into()),
    };
    ensure!(
        administers,
        "機器人不是這個群組或頻道的管理員。請先把機器人加為它的管理員。"
    );
    Ok(id)
}
pub async fn require(
    api: &dyn BotApi,
    chat: i64,
    user: i64,
    permission: Permission,
) -> Result<Value> {
    let member = api
        .call("getChatMember", json!({"chat_id":chat,"user_id":user}))
        .await?;
    if !allowed(&member, permission) {
        bail!("你沒有此群組的操作權限。")
    }
    Ok(member)
}
/// How long a member record is reused for exemptions and for opening management views.
pub const ADMIN_CACHE_SECONDS: i64 = 600;
/// How long a chat's title, type and member count are reused by the management panel.
pub const CHAT_CACHE_SECONDS: i64 = 300;
const LOOKUP_LIMIT: usize = 20_000;
type Entries<K> = std::sync::Mutex<std::collections::HashMap<K, (Value, i64)>>;
/// Short-lived platform lookups. Member records per (chat, user) serve the
/// group-message exemptions and the opening of management views; they are
/// dropped as soon as a member-change update for that user arrives. Every
/// change and every administrative action still asks the platform live.
/// Chat overviews (title, type, member count) serve the management panel.
#[derive(Default)]
pub struct LookupCache {
    members: Entries<(i64, i64)>,
    chats: Entries<i64>,
    /// 訪客機器人補刪 (10-06): each supergroup's recent message numbers, kept
    /// here as the bot's other short-lived records are.
    pub guests: crate::moderation::guest::Watch,
    /// 群名同步 (10-26): the title each chat's messages last carried, so a
    /// renamed group's record is written once, not on every message.
    titles: std::sync::Mutex<std::collections::HashMap<i64, String>>,
}
fn lock<K>(
    entries: &Entries<K>,
) -> std::sync::MutexGuard<'_, std::collections::HashMap<K, (Value, i64)>> {
    entries.lock().unwrap_or_else(|e| e.into_inner())
}
fn store<K: std::hash::Hash + Eq>(
    entries: &Entries<K>,
    key: K,
    value: Value,
    expires: i64,
    at: i64,
) {
    let mut entries = lock(entries);
    if entries.len() >= LOOKUP_LIMIT {
        entries.retain(|_, (_, until)| *until > at);
        if entries.len() >= LOOKUP_LIMIT {
            entries.clear();
        }
    }
    entries.insert(key, (value, expires));
}
impl LookupCache {
    pub fn member(&self, chat: i64, user: i64, at: i64) -> Option<Value> {
        lock(&self.members)
            .get(&(chat, user))
            .filter(|(_, until)| *until > at)
            .map(|(member, _)| member.clone())
    }
    pub fn put_member(&self, chat: i64, user: i64, member: Value, at: i64) {
        store(
            &self.members,
            (chat, user),
            member,
            at + ADMIN_CACHE_SECONDS,
            at,
        );
    }
    pub fn forget(&self, chat: i64, user: i64) {
        lock(&self.members).remove(&(chat, user));
    }
    pub fn chat(&self, chat: i64, at: i64) -> Option<Value> {
        lock(&self.chats)
            .get(&chat)
            .filter(|(_, until)| *until > at)
            .map(|(info, _)| info.clone())
    }
    pub fn put_chat(&self, chat: i64, info: Value, at: i64) {
        store(&self.chats, chat, info, at + CHAT_CACHE_SECONDS, at);
    }
    pub fn forget_chat(&self, chat: i64) {
        lock(&self.chats).remove(&chat);
    }
    /// Whether `title` is news for `chat`: the first one seen since the
    /// start, or a different one. Remembered either way.
    pub fn title_seen(&self, chat: i64, title: &str) -> bool {
        let mut titles = self.titles.lock().unwrap_or_else(|e| e.into_inner());
        if titles.get(&chat).is_some_and(|known| known == title) {
            return false;
        }
        if titles.len() >= LOOKUP_LIMIT {
            titles.clear();
        }
        titles.insert(chat, title.to_owned());
        true
    }
    /// Forget the title seen for `chat`: the next message writes it again.
    pub fn forget_title(&self, chat: i64) {
        self.titles
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&chat);
    }
}
pub async fn is_admin(api: &dyn BotApi, chat: i64, user: i64) -> Result<bool> {
    Ok(allowed(
        &api.call("getChatMember", json!({"chat_id":chat,"user_id":user}))
            .await?,
        Permission::Manage,
    ))
}
pub async fn ensure_target(
    api: &dyn BotApi,
    chat: i64,
    actor: i64,
    target: i64,
    bot_id: i64,
) -> Result<()> {
    ensure!(target > 0, "請輸入有效的使用者識別碼。");
    if target == actor || target == bot_id {
        bail!("不能對自己或本機器人執行此操作。")
    }
    if is_admin(api, chat, target).await? {
        bail!("不能對群組管理員執行此操作。")
    }
    Ok(())
}
