//! Deployment scope, separate from Telegram administrator permissions.
use crate::{
    bot::api::{ApiError, BotApi},
    db::Database,
};
use anyhow::{Result, bail};
use async_trait::async_trait;
use serde_json::Value;
use std::{collections::BTreeSet, sync::Arc};

#[derive(Clone, Debug, Default)]
pub struct Access {
    all: bool,
    managed: bool,
    chats: BTreeSet<i64>,
    users: BTreeSet<i64>,
}
impl Access {
    pub fn all() -> Self {
        Self {
            all: true,
            ..Self::default()
        }
    }
    /// Public group onboarding still uses normal event/method validation and
    /// live administrator checks. It does not enable payments. Inline output
    /// (a member's own publishing materials) is allowed since 09-26: the
    /// operator decided members choose where and when to post them.
    pub fn managed() -> Self {
        Self {
            managed: true,
            ..Self::default()
        }
    }
    pub fn restricted(
        chats: impl IntoIterator<Item = i64>,
        users: impl IntoIterator<Item = i64>,
    ) -> Result<Self> {
        let policy = Self {
            all: false,
            managed: false,
            chats: chats.into_iter().collect(),
            users: users.into_iter().collect(),
        };
        if policy.chats.iter().any(|id| *id >= 0) || policy.users.iter().any(|id| *id <= 0) {
            bail!("allowed chats must be negative and allowed private users positive");
        }
        Ok(policy)
    }
    pub fn parse(mode: &str, chats: &str, users: &str) -> Result<Self> {
        let parse = |text: &str| -> Result<Vec<i64>> {
            if text.trim().is_empty() {
                return Ok(vec![]);
            }
            text.split(',')
                .map(|part| {
                    part.trim().parse::<i64>().map_err(|_| {
                        anyhow::anyhow!("scope list must contain comma-separated numeric IDs")
                    })
                })
                .collect()
        };
        match mode {
            "restricted" => Self::restricted(parse(chats)?, parse(users)?),
            "managed" if chats.trim().is_empty() && users.trim().is_empty() => Ok(Self::managed()),
            "managed" => bail!("managed access cannot be combined with scope lists"),
            "all" if chats.trim().is_empty() && users.trim().is_empty() => Ok(Self::all()),
            "all" => bail!("all access cannot be combined with scope lists"),
            _ => bail!("GOUER_ACCESS must be restricted, managed or all"),
        }
    }
    pub fn unrestricted(&self) -> bool {
        self.all
    }
    pub fn validate_polling(&self) -> Result<()> {
        if !self.all && !self.managed && self.chats.is_empty() && self.users.is_empty() {
            bail!("polling requires explicit allowed targets or all access");
        }
        Ok(())
    }
    pub fn chat(&self, chat: i64) -> bool {
        self.all
            || (self.managed && chat != 0)
            || (chat < 0 && self.chats.contains(&chat))
            || (chat > 0 && self.users.contains(&chat))
    }
    pub fn chat_filter(&self) -> String {
        if self.all || self.managed {
            return "1=1".into();
        }
        let ids: Vec<_> = self
            .chats
            .iter()
            .chain(&self.users)
            .map(i64::to_string)
            .collect();
        if ids.is_empty() {
            "1=0".into()
        } else {
            format!("chat_id IN ({})", ids.join(","))
        }
    }
    fn routed_chat(&self, chat: &Value, actor: Option<i64>) -> bool {
        let Some(id) = chat["id"].as_i64() else {
            return false;
        };
        self.chat(id)
            && match chat["type"].as_str() {
                Some("private") => id > 0 && actor == Some(id),
                Some("group" | "supergroup" | "channel") => id < 0,
                _ => false,
            }
    }
    pub fn update(&self, event: &Value) -> bool {
        if self.all {
            return true;
        }
        let Some(object) = event.as_object() else {
            return false;
        };
        let kinds: Vec<_> = object
            .keys()
            .filter(|key| key.as_str() != "update_id" && !event[key.as_str()].is_null())
            .collect();
        // Do not guess a route for future/ambiguous event types.
        if kinds.len() != 1 {
            return false;
        }
        let kind = kinds[0].as_str();
        let value = &event[kind];
        let actor = value["from"]["id"].as_i64();
        match kind {
            "message" | "edited_message" | "channel_post" | "edited_channel_post"
                if !value["successful_payment"].is_null() =>
            {
                false
            }
            "message"
            | "edited_message"
            | "channel_post"
            | "edited_channel_post"
            | "chat_join_request"
            | "chat_member"
            | "my_chat_member" => self.routed_chat(&value["chat"], actor),
            "callback_query" => {
                actor.is_some_and(|id| id > 0) && self.routed_chat(&value["message"]["chat"], actor)
            }
            // 表情回應上限 (10-04): a member's reactions are counted in an
            // enabled group; the reactions of any other chat are not taken.
            "message_reaction" => {
                matches!(value["chat"]["type"].as_str(), Some("group" | "supergroup"))
                    && self.routed_chat(&value["chat"], None)
            }
            // Inline results may be posted to any chat, whose ID is unavailable:
            // only the managed profile allows them (09-26 operator decision; the
            // results are the asking member's own materials). Restricted stays
            // closed. Payments remain disabled in both profiles.
            "inline_query" => self.managed && actor.is_some_and(|id| id > 0),
            _ => false,
        }
    }
    fn references(&self, body: &Value) -> bool {
        match body {
            Value::Array(items) => items.iter().all(|item| self.references(item)),
            Value::Object(fields) => fields.iter().all(|(key, value)| {
                if matches!(key.as_str(), "chat_id" | "from_chat_id")
                    || (key == "chat" && value.is_number())
                {
                    value.as_i64().is_some_and(|id| self.chat(id))
                } else {
                    self.references(value)
                }
            }),
            _ => true,
        }
    }
    pub fn request(&self, method: &str, body: &Value) -> bool {
        if self.all {
            return true;
        }
        // A public chat read by its @name (09-28): whether `警告 @name` names
        // a channel identity, which moderation leaves alone. Nothing else
        // goes by name; restricted stays within its listed chats.
        if method == "getChat" && self.managed && public_name(body) {
            return true;
        }
        if !self.references(body) {
            return false;
        }
        match method {
            "getMe"
            | "getWebhookInfo"
            | "getUpdates"
            | "getFile"
            | "getUserProfilePhotos"
            | "getMyCommands" => true,
            // The answer to a member's own inline query (managed profile only).
            "answerInlineQuery" => self.managed,
            // One chat's own command menu: an owner's private chat (/ads) or
            // an enabled group (群組命令).
            // The default menus by kind of chat (10-01: private chats,
            // groups, group administrators) are the bot's own too.
            "setMyCommands" | "deleteMyCommands" => {
                matches!(
                    body["scope"]["type"].as_str(),
                    Some("all_private_chats" | "all_group_chats" | "all_chat_administrators")
                ) || (body["scope"]["type"] == "chat"
                    && body["scope"]["chat_id"]
                        .as_i64()
                        .is_some_and(|id| self.chat(id)))
            }
            "getChat"
            | "getChatMember"
            | "getChatAdministrators"
            | "getChatMemberCount"
            // AI 助手's "typing…" while it thinks (09-28).
            | "sendChatAction"
            | "sendMessage"
            | "sendPhoto"
            | "sendVideo"
            | "sendAnimation"
            | "sendAudio"
            | "sendVoice"
            | "sendSticker"
            | "sendVideoNote"
            | "sendDocument"
            | "sendDice"
            | "editMessageText"
            | "editMessageCaption"
            | "editMessageMedia"
            | "editMessageReplyMarkup"
            | "deleteMessage"
            | "deleteMessages"
            | "pinChatMessage"
            | "unpinChatMessage"
            // 訪客機器人補刪 (10-06) asks whether a message is there.
            | "setMessageReaction"
            | "banChatMember"
            | "unbanChatMember"
            | "restrictChatMember"
            // 設我為管理員 (10-27 補五十九; 11-15 補六十八: left off this
            // list, every press was refused here, never sent).
            | "promoteChatMember"
            | "approveChatJoinRequest"
            | "declineChatJoinRequest"
            | "createChatInviteLink"
            | "revokeChatInviteLink"
            | "setChatPermissions" => body["chat_id"].as_i64().is_some_and(|id| self.chat(id)),
            _ => false,
        }
    }
    pub async fn permit_callback(
        &self,
        db: &Database,
        tenant: &str,
        event: &Value,
        at: i64,
    ) -> Result<()> {
        if self.all || !self.update(event) {
            return Ok(());
        }
        let callback = &event["callback_query"];
        let (Some(id), Some(chat), Some(user)) = (
            callback["id"].as_str(),
            callback["message"]["chat"]["id"].as_i64(),
            callback["from"]["id"].as_i64(),
        ) else {
            return Ok(());
        };
        // Replays never extend the original permit lifetime.
        sqlx::query(&db.sql("INSERT OR IGNORE INTO reply_permits (tenant,method,query_id,chat_id,user_id,expires_at) VALUES (?,'answerCallbackQuery',?,?,?,?)"))
            .bind(tenant).bind(id).bind(chat).bind(user).bind(at + 15 * 60).execute(&db.pool).await?;
        Ok(())
    }
    pub async fn authorize(
        &self,
        db: &Database,
        tenant: &str,
        method: &str,
        body: &Value,
        at: i64,
    ) -> Result<bool> {
        if self.all || self.request(method, body) {
            return Ok(true);
        }
        if method != "answerCallbackQuery" || !self.references(body) {
            return Ok(false);
        }
        let Some(id) = body["callback_query_id"].as_str() else {
            return Ok(false);
        };
        let row: Option<(i64,i64,i64)> = sqlx::query_as(&db.sql("SELECT chat_id,user_id,expires_at FROM reply_permits WHERE tenant=? AND method='answerCallbackQuery' AND query_id=?"))
            .bind(tenant).bind(id).fetch_optional(&db.pool).await?;
        Ok(row.is_some_and(|(chat, user, expires)| {
            at < expires && self.chat(chat) && (chat < 0 || user == chat)
        }))
    }
}

/// `{"chat_id":"@name"}` and nothing else: a public chat's username.
fn public_name(body: &Value) -> bool {
    body.as_object().is_some_and(|fields| fields.len() == 1)
        && body["chat_id"]
            .as_str()
            .and_then(|id| id.strip_prefix('@'))
            .is_some_and(|name| {
                (4..=32).contains(&name.len())
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            })
}

/// Applies to direct permission reads and every network effect, including uploads.
pub struct ScopedApi {
    inner: Arc<dyn BotApi>,
    db: Database,
    tenant: String,
    access: Access,
}
impl ScopedApi {
    pub fn new(inner: Arc<dyn BotApi>, db: Database, tenant: String, access: Access) -> Self {
        Self {
            inner,
            db,
            tenant,
            access,
        }
    }
    async fn check(&self, method: &str, body: &Value) -> Result<(), ApiError> {
        if self
            .access
            .authorize(&self.db, &self.tenant, method, body, crate::db::now())
            .await
            .unwrap_or(false)
        {
            Ok(())
        } else {
            Err(ApiError::ScopeDenied)
        }
    }
}
#[async_trait]
impl BotApi for ScopedApi {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.check(method, &body).await?;
        self.inner.call(method, body).await
    }
    async fn call_said(&self, method: &str, body: Value) -> Result<Value, crate::bot::api::Said> {
        self.check(method, &body)
            .await
            .map_err(|error| (error, None))?;
        self.inner.call_said(method, body).await
    }
    async fn download(&self, file_id: &str, max_size: usize) -> Result<Vec<u8>, ApiError> {
        self.inner.download(file_id, max_size).await
    }
    async fn message_exists(&self, chat: i64, message: i64) -> Option<bool> {
        let body = serde_json::json!({"chat_id":chat,"message_id":message});
        self.check("setMessageReaction", &body).await.ok()?;
        self.inner.message_exists(chat, message).await
    }
    async fn upload(
        &self,
        method: &str,
        field: &str,
        bytes: Vec<u8>,
        filename: &str,
        body: Value,
    ) -> Result<Value, ApiError> {
        self.check(method, &body).await?;
        self.inner
            .upload(method, field, bytes, filename, body)
            .await
    }
}
