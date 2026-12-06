use super::{
    api::BotApi,
    command_error::InputError,
    lang,
    permission::{self, Permission},
    settings,
    standing::Rule,
    ui,
};
use crate::{
    content::{
        delivery::{self, AfterSend},
        group, library,
        message::{AutoButtons, DeleteSettings, Toggle, Welcome, keyword_match},
        migration, welcome,
    },
    db::Database,
    engagement::{lottery, points},
    model::{Callback, Effect, Message, Scope, Update, User},
    moderation::{auth, rules, sender},
    payments,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::sync::Arc;

/// Chats a page of 設置群組／設置頻道 lists.
pub const DIRECTORY_PAGE: usize = 10;

#[derive(Clone)]
pub struct Engine {
    pub db: Database,
    pub api: Arc<dyn BotApi>,
    pub tenant: String,
    pub bot_id: i64,
    pub username: String,
    pub access: crate::access::Access,
    pub identity: Option<crate::moderation::identity::IdentityClient>,
    pub gate: Arc<tokio::sync::RwLock<()>>,
    /// Short-lived member records and chat overviews (see `permission::LookupCache`).
    pub lookups: Arc<permission::LookupCache>,
    /// The AI service (moderation::ai): idle until the owners fill in its
    /// address and key with /ai and switch it on.
    pub ai: Arc<crate::moderation::ai::Service>,
}
impl Engine {
    /// A member record, reused for `ADMIN_CACHE_SECONDS` (see `LookupCache`).
    pub async fn cached_member(&self, chat: i64, user: i64, at: i64) -> Result<Value> {
        if let Some(member) = self.lookups.member(chat, user, at) {
            return Ok(member);
        }
        let member = self
            .api
            .call("getChatMember", json!({"chat_id":chat,"user_id":user}))
            .await?;
        self.lookups.put_member(chat, user, member.clone(), at);
        Ok(member)
    }
    /// Hot-path administrator check for ordinary group messages: one platform
    /// round trip per sender every `ADMIN_CACHE_SECONDS` instead of one per message.
    pub async fn sender_is_admin(&self, chat: i64, user: i64, at: i64) -> Result<bool> {
        Ok(permission::allowed(
            &self.cached_member(chat, user, at).await?,
            permission::Permission::Manage,
        ))
    }
    fn manage_target(chat: i64, actor: i64) -> Result<()> {
        if chat >= 0 || actor <= 0 {
            bail!("請指定有效群組與管理員。");
        }
        Ok(())
    }
    /// Management rights for a change: who may operate the bot here
    /// (`standing`), the platform asked live.
    pub async fn require_manage(&self, chat: i64, actor: i64) -> Result<()> {
        self.require_scope(chat).await?;
        Self::manage_target(chat, actor)?;
        ensure!(
            self.controls(chat, actor).await?,
            "只有業主和業主授權的人可以操作機器人。"
        );
        Ok(())
    }
    /// Management rights for opening a view (panel, page, prompt, list): the
    /// same checks, with the member records from the short-lived cache.
    /// Whatever the view then changes goes through `require_manage`, which
    /// asks the platform live.
    pub async fn require_manage_view(&self, chat: i64, actor: i64, at: i64) -> Result<()> {
        self.require_scope(chat).await?;
        Self::manage_target(chat, actor)?;
        ensure!(
            self.standing(chat, actor, Some(at)).await?.is_some(),
            "只有業主和業主授權的人可以操作機器人。"
        );
        Ok(())
    }
    /// `require_manage` when `live` (anything that changes state), otherwise
    /// `require_manage_view`.
    pub async fn require_manage_as(&self, chat: i64, actor: i64, live: bool) -> Result<()> {
        if live {
            self.require_manage(chat, actor).await
        } else {
            self.require_manage_view(chat, actor, crate::db::now())
                .await
        }
    }
    /// A member record: asked live when `live`, otherwise from the
    /// short-lived cache. A live answer is not cached: it is often taken just
    /// before an action changes that member.
    pub async fn member_as(&self, chat: i64, user: i64, live: bool) -> Result<Value> {
        if !live {
            return self.cached_member(chat, user, crate::db::now()).await;
        }
        Ok(self
            .api
            .call("getChatMember", json!({"chat_id":chat,"user_id":user}))
            .await?)
    }
    /// A chat's title and type: asked live when `live`, otherwise from the
    /// management panel's chat overview cache.
    pub async fn chat_as(&self, chat: i64, live: bool) -> Result<Value> {
        if live {
            Ok(self.api.call("getChat", json!({"chat_id":chat})).await?)
        } else {
            Ok(self.chat_overview(chat).await?.0)
        }
    }
    /// Whether an @name nobody here has is a channel's (09-28): moderation
    /// leaves channel identities alone. Any failure (a private user's name,
    /// a restricted deployment) is "no".
    async fn names_channel(&self, target: &super::mentions::Target) -> bool {
        let super::mentions::Target::Username(name) = target else {
            return false;
        };
        self.api
            .call("getChat", json!({"chat_id":format!("@{name}")}))
            .await
            .is_ok_and(|chat| chat["type"] == "channel")
    }
    /// Whose authority a moderation word in `message` rests on, looked up
    /// only once a word was said: that of someone who may operate the bot
    /// (`standing`; an administrator is a candidate too, to be told when
    /// the owners gave them nothing), or that of a member on the group's
    /// moderator list (09-28). `None`: anyone else, whose words are
    /// ordinary chat. The first is asked live by the word itself, which
    /// turns to the moderator list when it falls short.
    async fn moderator(
        &self,
        scope: &Scope,
        message: &Message,
        admin: bool,
    ) -> Result<Option<crate::moderation::moderators::Authority>> {
        use crate::moderation::moderators::{self, Authority};
        if admin {
            return Ok(Some(Authority::Admin));
        }
        let Some(sender::Sender::User(user)) = sender::of(message) else {
            return Ok(None);
        };
        if self
            .standing(scope.chat, user.id, Some(crate::db::now()))
            .await?
            .is_some()
        {
            return Ok(Some(Authority::Admin));
        }
        Ok(moderators::listed(&self.db, scope, user.id)
            .await?
            .then_some(Authority::Listed))
    }
    /// `permission::require_bot` (this bot's right in the chat it manages),
    /// live or from the cache: whoever may operate the bot acts with its
    /// rights, whatever their own (1.1).
    pub async fn require_bot_as(
        &self,
        chat: i64,
        permission: permission::Permission,
        live: bool,
    ) -> Result<()> {
        let bot = self.member_as(chat, self.bot_id, live).await?;
        ensure!(
            permission::allowed(&bot, permission),
            "機器人在目標群組或頻道缺少執行權限。"
        );
        Ok(())
    }
    pub async fn require_scope(&self, chat: i64) -> Result<()> {
        if !self.access.chat(chat) {
            bail!("此群組或帳號不在本次啟用範圍。")
        }
        if migration::blocked(&self.db, &self.tenant, chat).await? {
            bail!("群組升級資料正在處理或需要人工核對，請先查看升級紀錄。");
        }
        Ok(())
    }
    pub fn scope(&self, chat: i64) -> Scope {
        Scope {
            tenant: self.tenant.clone(),
            chat,
        }
    }
    /// 群名同步 (10-26, the user: a renamed group kept its old name in the
    /// bot's group list; live, one group renamed five times between 10-21
    /// and 10-23 still showed its first name): a group's or channel's
    /// record takes the title its messages carry whenever it is a new one.
    /// Until then only binding wrote the title, and a rename (the
    /// `new_chat_title` notice) only retired the cached overview. A record
    /// that cannot be written now is tried again at the next message; the
    /// message is handled either way.
    pub(super) async fn sync_title(&self, chat: i64, title: &str) {
        let title = title.trim();
        if chat >= 0 || title.is_empty() || !self.lookups.title_seen(chat, title) {
            return;
        }
        let written = sqlx::query(
            &self
                .db
                .sql("UPDATE chats SET title=? WHERE tenant=? AND chat_id=? AND title<>?"),
        )
        .bind(title)
        .bind(&self.tenant)
        .bind(chat)
        .bind(title)
        .execute(&self.db.pool)
        .await;
        match written {
            Ok(done) if done.rows_affected() > 0 => {
                self.lookups.forget_chat(chat);
                tracing::info!(chat, "group title synced");
            }
            Ok(_) => {}
            Err(error) => {
                self.lookups.forget_title(chat);
                tracing::warn!(chat, error = %error, "group title not synced");
            }
        }
    }
    pub async fn handle(&self, update: &Update, at: i64) -> Result<Vec<Effect>> {
        if migration::event(update)?.is_some()
            || update
                .callback_query
                .as_ref()
                .is_some_and(|c| c.data.starts_with("perm:") && c.data.split(':').count() == 4)
        {
            let _guard = self.gate.write().await;
            self.handle_current(update, at).await
        } else {
            let _guard = self.gate.read().await;
            self.handle_current(update, at).await
        }
    }
    pub async fn process(&self, update: &Update, at: i64) -> Result<()> {
        if migration::event(update)?.is_some()
            || update
                .callback_query
                .as_ref()
                .is_some_and(|c| c.data.starts_with("perm:") && c.data.split(':').count() == 4)
        {
            let _guard = self.gate.write().await;
            self.process_current(update, at).await
        } else {
            let _guard = self.gate.read().await;
            self.process_current(update, at).await
        }
    }
    async fn process_current(&self, update: &Update, at: i64) -> Result<()> {
        let effects = match self.handle_current(update, at).await {
            Ok(effects) => effects,
            Err(error) => {
                // Curated input failures get feedback in their originating chat.
                // Internal/API errors retain bounded retry and private diagnostics.
                let Some(message) = update.message() else {
                    return Err(error);
                };
                let actor = message.from.as_ref().context("missing command actor")?;
                let (language, _) = self.db.preferences(&self.tenant, actor.id).await?;
                let text = if let Some(input) = error.downcast_ref::<InputError>() {
                    input.text(&language).to_owned()
                } else if !update.edited()
                    && settings::session(&self.db, &self.tenant, actor.id, at)
                        .await?
                        .is_some_and(|session| session.accepts(message, self.bot_id))
                    && let Some(text) = super::editor::error_text(&error, &language)
                {
                    text
                } else {
                    return Err(error);
                };
                // Single screen (D6): the mistake is a transient hint and the
                // received input or command is removed.
                let mut hint = ui::command_result(message.chat.id, text, &language);
                ui::mark_hint(&mut hint);
                let mut effects = vec![hint];
                if !update.edited() {
                    effects.push(Effect::delete(message.chat.id, message.message_id));
                }
                effects
            }
        };

        let state: Option<String> = sqlx::query_scalar(
            &self
                .db
                .sql("SELECT state FROM inbox WHERE tenant=? AND update_id=?"),
        )
        .bind(&self.tenant)
        .bind(update.update_id)
        .fetch_optional(&self.db.pool)
        .await?;
        if state.as_deref() != Some("quarantined") {
            self.db
                .complete_update(&self.tenant, update.update_id, &effects)
                .await?;
        }
        Ok(())
    }
    async fn handle_current(&self, update: &Update, at: i64) -> Result<Vec<Effect>> {
        // 訪客機器人補刪 (10-06): the message's number is noted first, and a
        // guest bot's answer the rules remove has its surroundings looked at.
        crate::moderation::guest::seen(self, update);
        let mut effects = self.handle_inner(update, at).await?;
        // Menus still marked `_ui` here (commands, group-triggered menus) are
        // private screens; clicks and inputs were marked when presented (D6).
        for effect in &mut effects {
            if effect.body["_ui"] == true {
                ui::mark_screen(effect);
            }
        }
        // The rules' own actions do not wait on it: a look that cannot be
        // queued is only reported.
        if let Err(error) = crate::moderation::guest::judged(self, update, &mut effects, at).await {
            tracing::warn!(update_id = update.update_id, error = %error, "guest answers' surroundings not queued for a second look");
        }
        Ok(effects)
    }
    async fn handle_inner(&self, update: &Update, at: i64) -> Result<Vec<Effect>> {
        let raw = serde_json::to_value(update)?;
        if !self.access.update(&raw) {
            return Ok(vec![]);
        }
        if let Some((old, new)) = migration::event(update)? {
            let result = migration::upgrade(self, update, old, new, at).await;
            if result.is_err() {
                let _ = sqlx::query(&self.db.sql("UPDATE chat_migrations SET state='review',reason='migration did not complete; retained for operator review' WHERE tenant=? AND old_chat=? AND state<>'applied'"))
                    .bind(&self.tenant).bind(old).execute(&self.db.pool).await;
            }
            return result;
        }
        let source = update
            .message()
            .map(|m| m.chat.id)
            .or_else(|| {
                update
                    .callback_query
                    .as_ref()
                    .and_then(|c| c.message.as_ref().map(|m| m.chat.id))
            })
            .or_else(|| {
                [
                    "chat_member",
                    "my_chat_member",
                    "chat_join_request",
                    "message_reaction",
                ]
                .iter()
                .find_map(|k| raw[*k]["chat"]["id"].as_i64())
            });
        if let Some(chat) = source
            && migration::blocked(&self.db, &self.tenant, chat).await?
        {
            sqlx::query(&self.db.sql("UPDATE inbox SET state='quarantined' WHERE tenant=? AND update_id=? AND state='pending'"))
                .bind(&self.tenant).bind(update.update_id).execute(&self.db.pool).await?;
            sqlx::query(&self.db.sql("UPDATE update_archive SET disposition='migration_hold' WHERE tenant=? AND update_id=? AND disposition='pending'"))
                .bind(&self.tenant).bind(update.update_id).execute(&self.db.pool).await?;
            return Ok(vec![]);
        }
        let mut canonical = update.clone();
        if let Some(callback) = &mut canonical.callback_query {
            callback.data =
                migration::normalize_callback(&self.db, &self.tenant, &callback.data).await?;
        }
        let update = &canonical;
        let received = self
            .db
            .received_millis(&self.tenant, update.update_id, at * 1000)
            .await?;
        // 私聊過的人 (1.1 補六十五): whoever writes, presses a button in, or
        // blocks the private chat is noted for the broadcast, whatever the
        // rest of the update comes to.
        if let Some(contact) = crate::db::contacts::contact_of(&raw) {
            self.db
                .note_contact(&self.tenant, contact, received / 1000)
                .await?;
        }
        self.access
            .permit_callback(&self.db, &self.tenant, &raw, received / 1000)
            .await?;
        if let Some(query) = update.extra.get("inline_query") {
            return Ok(vec![
                library::inline_query(&self.db, &self.tenant, query).await?,
            ]);
        }
        if let Some(callback) = &update.callback_query {
            let (language, _) = self.db.preferences(&self.tenant, callback.from.id).await?;
            let parts: Vec<_> = callback.data.split(':').collect();
            let chat = match parts.first().copied() {
                Some(
                    "manage" | "bindui" | "ginfo" | "scancel" | "p" | "perm" | "gpcheck" | "m"
                    | "f" | "s" | "preview" | "v" | "products" | "buy" | "rxnew" | "rxlist"
                    | "members" | "member" | "memberfind" | "memberdo" | "membertime"
                    | "memberhistory" | "pt" | "ptuser" | "ptselect" | "ptfind" | "ptedit"
                    | "ptdelta" | "pthistory" | "ptrank" | "ptself" | "ptcheck" | "cardn" | "cardp"
                    | "carda" | "cardu" | "st" | "invexp" | "invclr" | "invrst" | "gc" | "imp"
                    | "tag" | "pb" | "vr" | "aic" | "mlog" | "mods" | "ops",
                ) => parts.get(1),
                Some("new" | "lib") => parts.get(2),
                _ => None,
            };
            if let Some(chat) = chat {
                self.require_scope(chat.parse()?).await?;
            }
            // The AI review notice's buttons, in the group.
            if callback.data.starts_with("ai:") {
                if let Some(message) = &callback.message {
                    self.require_scope(message.chat.id).await?;
                }
                return crate::moderation::ai::callback(self, callback, at).await;
            }
            if super::points::handles(&callback.data) {
                return Ok(ui::present(
                    callback,
                    self.bot_id,
                    &self.username,
                    &language,
                    self.points_callback(callback, at).await?,
                ));
            }
            if super::cards::handles(&callback.data) {
                return Ok(ui::present(
                    callback,
                    self.bot_id,
                    &self.username,
                    &language,
                    self.card_callback(callback, at).await?,
                ));
            }
            if super::groupcmds::handles(&callback.data) {
                return Ok(ui::present(
                    callback,
                    self.bot_id,
                    &self.username,
                    &language,
                    self.group_tools_callback(callback, at).await?,
                ));
            }
            // 驗證碼, 語音 and 智慧 🔄 in the member's private chat (09-28).
            if super::verify::handles(&callback.data) {
                return Ok(ui::present(
                    callback,
                    self.bot_id,
                    &self.username,
                    &language,
                    self.verify_refresh(callback, at).await?,
                ));
            }
            if super::postbatch::handles(&callback.data) {
                return Ok(ui::present(
                    callback,
                    self.bot_id,
                    &self.username,
                    &language,
                    self.post_batch_callback(callback, at).await?,
                ));
            }
            // AI 助手's sticker library and memory (09-28).
            if super::aichat::handles(&callback.data) {
                return Ok(ui::present(
                    callback,
                    self.bot_id,
                    &self.username,
                    &language,
                    self.aichat_callback(callback, at).await?,
                ));
            }
            // 授權名單 (10-10: the bot's own; 跨群管理's old buttons too).
            if super::operators::handles(&callback.data) {
                return Ok(ui::present(
                    callback,
                    self.bot_id,
                    &self.username,
                    &language,
                    self.operators_callback(callback, at).await?,
                ));
            }
            // 處置紀錄 and 處置權限名單 (09-28).
            if super::modlog::handles(&callback.data) {
                return Ok(ui::present(
                    callback,
                    self.bot_id,
                    &self.username,
                    &language,
                    self.modlog_callback(callback, at).await?,
                ));
            }
            if super::stats::handles(&callback.data) {
                return Ok(ui::present(
                    callback,
                    self.bot_id,
                    &self.username,
                    &language,
                    self.stats_callback(callback, at).await?,
                ));
            }
            if super::members::handles(&callback.data) {
                return Ok(ui::present(
                    callback,
                    self.bot_id,
                    &self.username,
                    &language,
                    self.member_callback(callback, at).await?,
                ));
            }
            if [
                "rx:",
                "rxlist:",
                "rxnew:",
                "rxconfirm:",
                "rxcancel:",
                "rxstatus:",
            ]
            .iter()
            .any(|prefix| callback.data.starts_with(prefix))
            {
                return Ok(ui::present(
                    callback,
                    self.bot_id,
                    &self.username,
                    &language,
                    self.reaction_callback(update, at).await?,
                ));
            }
            if callback.data.starts_with("ais:") {
                return Ok(ui::present(
                    callback,
                    self.bot_id,
                    &self.username,
                    &language,
                    self.ai_service_callback(callback, at).await?,
                ));
            }
            if callback.data.starts_with("t20:") {
                return Ok(ui::present(
                    callback,
                    self.bot_id,
                    &self.username,
                    &language,
                    self.trc20_callback(callback, at).await?,
                ));
            }
            // 設我為管理員 (10-27): an owner promoted in an 外群.
            if callback.data.starts_with(super::promote::PREFIX) {
                return Ok(ui::present(
                    callback,
                    self.bot_id,
                    &self.username,
                    &language,
                    self.promote_callback(callback, &language).await?,
                ));
            }
            // 解除 (10-26): the owners' amnesty.
            if callback.data.starts_with(super::amnesty::PREFIX) {
                return Ok(ui::present(
                    callback,
                    self.bot_id,
                    &self.username,
                    &language,
                    self.amnesty_callback(callback, at).await?,
                ));
            }
            if callback.data.starts_with(super::broadcast::PREFIX) {
                return Ok(ui::present(
                    callback,
                    self.bot_id,
                    &self.username,
                    &language,
                    self.broadcast_callback(callback, at).await?,
                ));
            }
            if callback.data.starts_with("ads:") {
                return Ok(ui::present(
                    callback,
                    self.bot_id,
                    &self.username,
                    &language,
                    self.ads_callback(callback, at).await?,
                ));
            }
            if callback.data.starts_with("lib:")
                || callback.data.starts_with("new:")
                || callback.data.starts_with("ed:")
            {
                let before = self.open_input(callback.from.id, at).await?;
                let effects = self.editor_callback(callback, at).await?;
                let effects = self
                    .name_input_group(callback.from.id, before, effects, &language, at)
                    .await?;
                return Ok(ui::present(
                    callback,
                    self.bot_id,
                    &self.username,
                    &language,
                    effects,
                ));
            }
            let before = self.open_input(callback.from.id, at).await?;
            let effects = self.callback(callback, at).await?;
            let effects = self
                .name_input_group(callback.from.id, before, effects, &language, at)
                .await?;
            return Ok(ui::present(
                callback,
                self.bot_id,
                &self.username,
                &language,
                effects,
            ));
        }
        if let Some(query) = update.extra.get("pre_checkout_query") {
            let result = async {
                let (order, _) = payments::get(
                    &self.db,
                    &self.tenant,
                    query["invoice_payload"].as_str().unwrap_or(""),
                )
                .await?;
                self.require_scope(order.scope.chat).await?;
                payments::pre_checkout(
                    &self.db,
                    &self.tenant,
                    query["from"]["id"].as_i64().context("missing buyer")?,
                    query["invoice_payload"].as_str().unwrap_or(""),
                    query["currency"].as_str().unwrap_or(""),
                    query["total_amount"].as_i64().unwrap_or(0),
                    at,
                )
                .await
            }
            .await;
            // The payer reads the refusal: their language, else the default.
            let language = match query["from"]["id"].as_i64() {
                Some(payer) => self.db.preferences(&self.tenant, payer).await?.0,
                None => lang::default_language(),
            };
            let refusal = lang::choose(
                &language,
                "訂單失效或付款資訊不符，請重新建立訂單。",
                "订单失效或付款信息不符，请重新创建订单。",
                "The order expired or the payment details differ. Create a new order.",
            );
            return Ok(vec![Effect::new(
                "answerPreCheckoutQuery",
                json!({"pre_checkout_query_id":query["id"],"ok":result.is_ok(),"error_message":if result.is_err(){Some(refusal)}else{None}}),
            )]);
        }
        if let Some(join) = update.extra.get("chat_join_request") {
            let user: User = serde_json::from_value(join["from"].clone())?;
            return self
                .join(
                    join["chat"]["id"].as_i64().context("join chat missing")?,
                    &user,
                    join["user_chat_id"].as_i64().unwrap_or(user.id),
                    true,
                    Arrival::default(),
                    join["date"].as_i64().unwrap_or(at),
                    update.update_id,
                    join["chat"]["title"].as_str().unwrap_or(""),
                    at,
                )
                .await;
        }
        if let Some(member) = update.extra.get("my_chat_member") {
            let chat = member["chat"]["id"].as_i64().context("missing chat")?;
            // This bot's own rights changed: its cached record is retired too.
            self.lookups.forget(chat, self.bot_id);
            self.sync_title(chat, member["chat"]["title"].as_str().unwrap_or(""))
                .await;
            // 啟用人 (10-19, 業主: 為未來活躍人數打基礎): whoever brings the
            // bot into a group, and whoever makes it an administrator, is on
            // record (bot::broadcast), bound or not.
            let was = member["old_chat_member"]["status"].as_str().unwrap_or("");
            let now_status = member["new_chat_member"]["status"].as_str().unwrap_or("");
            if matches!(
                member["chat"]["type"].as_str(),
                Some("group" | "supergroup")
            ) && let Some(actor) = member["from"]["id"]
                .as_i64()
                .filter(|actor| *actor > 0 && *actor != self.bot_id)
            {
                if matches!(was, "" | "left" | "kicked")
                    && matches!(now_status, "member" | "restricted" | "administrator")
                {
                    super::broadcast::record_activation(
                        &self.db,
                        &self.tenant,
                        chat,
                        actor,
                        "added",
                        at,
                    )
                    .await?;
                }
                if now_status == "administrator" && was != "administrator" {
                    super::broadcast::record_activation(
                        &self.db,
                        &self.tenant,
                        chat,
                        actor,
                        "promoted",
                        at,
                    )
                    .await?;
                }
            }
            if member["new_chat_member"]["status"] == "administrator" {
                let actor = member["from"]["id"].as_i64().context("missing actor")?;
                match self.bind_at(chat, actor, at).await {
                    Ok(()) => {}
                    // Made an administrator by someone the bot's owners gave
                    // nothing (an administrator who did not create the
                    // group; since 11-11 its creator binds it, here too):
                    // the group is not enabled, and is told how it is.
                    // Before, the update failed until it was given up, and
                    // nobody heard why. A group already enabled stays so,
                    // whoever changes the bot's rights there.
                    Err(error)
                        if matches!(
                            error.downcast_ref::<InputError>(),
                            Some(InputError::BindingActor)
                        ) =>
                    {
                        return self.unbound_notice(chat).await;
                    }
                    Err(error) => return Err(error),
                }
            } else if matches!(
                member["new_chat_member"]["status"].as_str(),
                Some("left" | "kicked")
            ) {
                sqlx::query(
                    &self
                        .db
                        .sql("UPDATE chats SET active=0 WHERE tenant=? AND chat_id=?"),
                )
                .bind(&self.tenant)
                .bind(chat)
                .execute(&self.db.pool)
                .await?;
            }
            return Ok(vec![]);
        }
        if let Some(member) = update.extra.get("chat_member") {
            let old = &member["old_chat_member"];
            let new = &member["new_chat_member"];
            // Any status change (promotion, demotion, leave) retires the cached
            // administrator answer for that member.
            if let (Some(chat), Some(id)) =
                (member["chat"]["id"].as_i64(), new["user"]["id"].as_i64())
            {
                self.lookups.forget(chat, id);
                // 手動解除 (10-03 業主): whom an administrator unbans or
                // unmutes by hand is on record, and not challenged again
                // (`join`); a challenge they are still answering passes.
                if let Some(by) = manual_release(member, self.bot_id) {
                    let scope = self.scope(chat);
                    auth::release(&self.db, &scope, id, by, at).await?;
                    let settings: auth::Settings = self.db.settings(&scope, "verification").await?;
                    let passed = settings.manual_release
                        && auth::release_pending(&self.db, &scope, id, at).await?;
                    self.db
                        .audit(
                            &scope,
                            id,
                            "manual_release",
                            &json!({"by":by,"from":old["status"],"to":new["status"],"passed":passed,"event":update.update_id}),
                        )
                        .await?;
                }
            }
            if !is_member(old) && is_member(new) {
                let user: User = serde_json::from_value(new["user"].clone())?;
                let chat = member["chat"]["id"].as_i64().context("missing chat")?;
                let date = member["date"].as_i64().unwrap_or(at);
                let effects = self
                    .join(
                        chat,
                        &user,
                        chat,
                        false,
                        Arrival {
                            added_by: member["from"]["id"].as_i64(),
                            as_admin: matches!(
                                new["status"].as_str(),
                                Some("administrator" | "creator")
                            ),
                            via_request: member["via_join_request"] == true,
                        },
                        date,
                        update.update_id,
                        member["chat"]["title"].as_str().unwrap_or(""),
                        at,
                    )
                    .await?;
                // 邀請連結: joined through a member's personal link.
                if let Some(link) = member["invite_link"]["invite_link"].as_str() {
                    crate::engagement::invites::credit(self, &self.scope(chat), &user, link, date)
                        .await?;
                }
                return Ok(effects);
            }
            if is_member(old) && !is_member(new) {
                let chat = member["chat"]["id"].as_i64().context("missing chat")?;
                let user = new["user"]["id"].as_i64().context("missing user")?;
                let left = member["date"].as_i64().unwrap_or(at);
                let joined =
                    welcome::leave(&self.db, &self.scope(chat), user, left, update.update_id)
                        .await?;
                // 閃退屏蔽: a member who leaves right after joining.
                if let Some(visit) = joined {
                    let actor = member["from"]["id"].as_i64().unwrap_or(0);
                    return crate::moderation::members::quick_leave(
                        self,
                        &self.scope(chat),
                        user,
                        actor,
                        &visit,
                        left,
                    )
                    .await;
                }
            }
            return Ok(vec![]);
        }
        // 表情回應上限 (10-04): a member's reactions are counted by the day.
        if let Some(reaction) = update.extra.get("message_reaction") {
            return crate::moderation::reactlimit::reacted(self, reaction, update.update_id, at)
                .await;
        }
        let Some(message) = update.message() else {
            return Ok(vec![]);
        };
        self.message(update, message, at).await
    }
    pub(super) async fn message(
        &self,
        update: &Update,
        message: &Message,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let scope = self.scope(message.chat.id);
        let mut effects = vec![];
        if message.is_service() && message.extra.contains_key("new_chat_title") {
            self.lookups.forget_chat(scope.chat);
            self.lookups.forget_title(scope.chat);
        }
        self.sync_title(message.chat.id, &message.chat.title).await;
        let delete: DeleteSettings = self.db.settings(&scope, "delete").await?;
        if message.is_service() {
            if let Some(user) = message
                .extra
                .get("left_chat_member")
                .and_then(|u| u["id"].as_i64())
                && let Some(visit) =
                    welcome::leave(&self.db, &scope, user, message.date, update.update_id).await?
            {
                let actor = message.from.as_ref().map_or(0, |u| u.id);
                effects.extend(
                    crate::moderation::members::quick_leave(
                        self,
                        &scope,
                        user,
                        actor,
                        &visit,
                        message.date,
                    )
                    .await?,
                );
            }
            if delete.removes(message) {
                effects.push(Effect::delete(scope.chat, message.message_id));
            }
            for user in &message.new_chat_members {
                effects.extend(
                    self.join(
                        scope.chat,
                        user,
                        scope.chat,
                        false,
                        Arrival {
                            added_by: message.from.as_ref().map(|u| u.id),
                            as_admin: false,
                            via_request: false,
                        },
                        message.date,
                        update.update_id,
                        &message.chat.title,
                        at,
                    )
                    .await?,
                );
            }
            return Ok(effects);
        }
        if message.chat.kind == "channel" {
            let buttons: AutoButtons = self.db.settings(&scope, "autobutton").await?;
            if buttons.enabled && !buttons.buttons.is_empty() {
                effects.push(Effect::new("editMessageReplyMarkup",json!({"chat_id":scope.chat,"message_id":message.message_id,"reply_markup":{"inline_keyboard":buttons.buttons}})));
            }
            return Ok(effects);
        }
        let Some(user) = &message.from else {
            return Ok(vec![]);
        };
        self.db.save_user(&self.tenant, user).await?;
        if let Some(payment) = message.extra.get("successful_payment") {
            let receipt = payments::Receipt {
                provider: payments::Provider::Stars,
                id: payment["telegram_payment_charge_id"]
                    .as_str()
                    .context("missing receipt")?
                    .into(),
                order_id: payment["invoice_payload"]
                    .as_str()
                    .context("missing order")?
                    .into(),
                buyer: user.id,
                currency: payment["currency"].as_str().unwrap_or("").into(),
                amount_minor: payment["total_amount"].as_i64().unwrap_or(0),
                paid_at: message.date,
                evidence: payment.clone(),
            };
            let applied = async {
                let (order, _) = payments::get(&self.db, &self.tenant, &receipt.order_id).await?;
                self.require_scope(order.scope.chat).await?;
                payments::apply_receipt(&self.db, &self.tenant, &receipt, at).await
            }
            .await;
            if applied.is_err() {
                self.db
                    .audit(
                        &scope,
                        user.id,
                        "payment_review",
                        &serde_json::to_value(receipt)?,
                    )
                    .await?;
                let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
                return Ok(vec![Effect::message(
                    user.id,
                    lang::choose(
                        &language,
                        "付款已收到，訂單需要人工核對。請保留付款收據並聯絡管理員。",
                        "付款已收到，订单需要人工核对。请保留付款收据并联系管理员。",
                        "Payment received; the order needs a manual check. Keep your receipt and contact an administrator.",
                    ),
                )]);
            }
            return Ok(vec![]);
        }
        let text = message.text();
        // An anonymous administrator posts as the group itself (09-28): an
        // administrator, though nobody in particular. Words that act on
        // someone's behalf are not run (below, once the message is on record).
        let anonymous = message.chat.is_group() && sender::anonymous_admin(message);
        let admin = if anonymous {
            true
        } else if message.chat.is_group() {
            self.sender_is_admin(scope.chat, user.id, at).await?
        } else {
            false
        };
        // Who may operate the bot (`standing`, 10-10): its owners and those
        // they listed, administrators or not. `admin` above still spares
        // administrators the member rules; the words and commands that act
        // ask this instead, once one was said.
        let mut operator = super::operators::Authorization::new(self, scope.chat, user.id, at);
        // Taken down right away by link blocking or cleanup: nothing answers
        // it and it earns nothing (查詢功能; 整體審查 09-29, below).
        let mut removed = false;
        // The group's 加白 (`Some(true)`) or 移白 word said, as its cleanup
        // settings have them: known once those are read, for the words below.
        let mut whitelist_said: Option<bool> = None;
        // An edit that changed what the member wrote (刪除已編輯訊息, 1.1
        // 補六十一): many edits Telegram hands over change nothing.
        let mut change = None;
        if message.chat.is_group() {
            if update.edited() {
                change = crate::moderation::edited::compare(&self.db, &scope, message).await?;
            } else {
                // What was written is fingerprinted as first seen, and an
                // album's pictures noted as one (刷屏, 1.1 補六十二).
                sqlx::query(&self.db.sql("INSERT OR IGNORE INTO message_history (tenant,chat_id,user_id,message_id,sent_at,digest,album) VALUES (?,?,?,?,?,?,?)")).bind(&self.tenant).bind(scope.chat).bind(user.id).bind(message.message_id).bind(message.date).bind(crate::moderation::edited::digest(message)).bind(rules::album(message)).execute(&self.db.pool).await?;
                // A member who posts may soon be @mentioned for a card: fetch
                // their photo in the background (bounded, never blocks this).
                if !user.is_bot {
                    super::cards::prefetch_photo(self, scope.chat, user, at);
                    super::cards::remember_tag(self, scope.chat, message, at);
                }
                // 群組&成員監聽: name changes, and the channel's automatic pins.
                crate::moderation::members::watch_names(
                    self,
                    &scope,
                    user,
                    &lang::default_language(),
                    update.update_id,
                    at,
                )
                .await?;
                crate::moderation::members::unpin_channel_post(self, &scope, message, at).await?;
            }
            // Not run: a short hint to turn anonymity off and send it again
            // (09-28 使用者逐項核對: no confirmation button).
            if anonymous && !update.edited() && self.anonymous_word(&scope, message, &text).await? {
                self.anonymous_hint(&scope, at).await?;
                return Ok(vec![]);
            }
            // Media and link cleanup passes administrators by, as every
            // member rule does (10-10; it removed theirs too before), their
            // links aside where the group says so (10-19: 連結封鎖, 屏蔽連結
            // and the cleanup's links, a switch each), and the group's
            // 白名單 where the group says so; 自動刪除's timed
            // media deletion, below, passes only the 白名單 by (10-16). It
            // never returns early: the punitive rules below still run, and
            // delete_later collapses duplicates.
            let mut cleanup: rules::CleanupSettings = self.db.settings(&scope, "cleanup").await?;
            if !cleanup.whitelist_word.is_empty() && text == cleanup.whitelist_word {
                whitelist_said = Some(true);
            } else if !cleanup.unwhitelist_word.is_empty() && text == cleanup.unwhitelist_word {
                whitelist_said = Some(false);
            }
            let mut block: rules::LinkBlockSettings = self.db.settings(&scope, "linkblock").await?;
            // 开门 / 关门 (09-27): links pass for a while. Who may open is
            // checked live in link_door (the owner by default, 09-28).
            // An administrator the owners gave nothing is told why.
            if !update.edited()
                && let Some(door) = block.door(&text)
                && (admin || operator.get().await?)
                && let Some(effects) = self
                    .link_door(&scope, user.id, &mut block, door, at)
                    .await?
            {
                return Ok(effects);
            }
            // While the door is open, no link rule removes links.
            let links_open = block.open_until > at;
            if links_open {
                cleanup.links = false;
                cleanup.hidden_links = false;
            }
            // A member on the group's 白名單 (09-28: channel identities and
            // the accounts shared by all channels or all anonymous
            // administrators exempt nobody; a listed 777000 still exempts
            // the linked channel's forwards). Which rules pass them by is
            // the group's to say (10-10, `standing::spared`).
            let whitelisted = sender::whitelisted(message, &cleanup.whitelist);
            let spared = |rule| super::standing::spared(admin, whitelisted, &cleanup, rule);
            if !spared(Rule::Cleanup) {
                if block.enabled && !links_open && block.blocks(message) {
                    delivery::delete_later(&self.db, &scope, message.message_id, at).await?;
                    removed = true;
                    if block.notice && !update.edited() {
                        self.link_notice(&scope, user, message.message_id, at)
                            .await?;
                    }
                } else if rules::cleanup_reason(message, &cleanup).is_some() {
                    delivery::delete_later(
                        &self.db,
                        &scope,
                        message.message_id,
                        at + cleanup.after,
                    )
                    .await?;
                    removed = cleanup.after == 0;
                }
            } else if admin && !links_open {
                // 管理員也適用 (10-19): an administrator's links go where the
                // group says so, by each link rule's own switch; their media,
                // stickers and emoji stay passed by, and so does the 白名單
                // (by its cleanup switch, and its spam one for 屏蔽連結).
                let listed = |rule| super::standing::spared(false, whitelisted, &cleanup, rule);
                let spam: rules::SpamSettings = self.db.settings(&scope, "spam").await?;
                if !listed(Rule::Cleanup) && block.enabled && block.admins && block.blocks(message)
                {
                    // 連結封鎖: at once, as a member's, with its notice.
                    delivery::delete_later(&self.db, &scope, message.message_id, at).await?;
                    removed = true;
                    if block.notice && !update.edited() {
                        self.link_notice(&scope, user, message.message_id, at)
                            .await?;
                    }
                } else if !listed(Rule::Spam)
                    && spam.admin_links
                    && rules::spam_link(message, &spam)
                {
                    // 屏蔽連結: at once, without the rule's penalty (Telegram
                    // neither mutes nor bans an administrator).
                    delivery::delete_later(&self.db, &scope, message.message_id, at).await?;
                    removed = true;
                } else if !listed(Rule::Cleanup)
                    && cleanup.admin_links
                    && rules::cleanup_link_reason(message, &cleanup).is_some()
                {
                    // 管理員的連結也刪除: after the cleanup's delay.
                    delivery::delete_later(
                        &self.db,
                        &scope,
                        message.message_id,
                        at + cleanup.after,
                    )
                    .await?;
                    removed = cleanup.after == 0;
                }
            }
            // 自動刪除's timed media deletion (09-29): to the second, one
            // deletion per message whichever rule comes first, edits and
            // captions that read as commands included. It goes whoever
            // posted it, administrators and the group's owner too (10-16,
            // the user: 「不分身份，管理員和群主的媒體也刪；清理白名單照舊
            // 可以豁免」); only the 白名單 passes it by, by its cleanup switch.
            if !removed
                && delete.media_after > 0
                && delete.covers_message(message)
                && !super::standing::spared(false, whitelisted, &cleanup, Rule::Cleanup)
            {
                delivery::delete_later(
                    &self.db,
                    &scope,
                    message.message_id,
                    at + delete.media_after,
                )
                .await?;
            }
            // 刪除已編輯訊息 (1.1 補六十一, 10-28): a member's message goes at
            // once, without a word, once they change what it says or shows.
            // Administrators are passed by, and the 白名單 by its cleanup
            // switch (the user's choice: 「管理員與白名單不刪」); so are bots,
            // inline bots and the linked channel, whose edits are no member's.
            // The rules below still look at the new version.
            if let Some(change) = &change {
                if change.rewritten()
                    && delete.edited
                    && !removed
                    && !spared(Rule::Cleanup)
                    && crate::moderation::edited::removable(message, at)
                {
                    delivery::delete_later(&self.db, &scope, message.message_id, at).await?;
                    removed = true;
                }
                crate::moderation::edited::remember(&self.db, &scope, message.message_id, change)
                    .await?;
            }
            // A linked channel's posts, forwarded into its discussion group by
            // Telegram, are the channel's own: no member rule applies to them.
            let channel_forward = sender::automatic_forward(message);
            if !admin && !channel_forward {
                if auth::pending(&self.db, &scope, user.id).await?
                    || crate::floodgate::holds(&self.db, &scope, user.id).await?
                {
                    return Ok(vec![Effect::delete(scope.chat, message.message_id)]);
                }
                let media = message.media().is_some();
                if !spared(Rule::Closed) && group::blocks(&self.db, &scope, media, at).await? {
                    let mut effect = Effect::delete(scope.chat, message.message_id);
                    effect.body["_group_delete"] = json!({"user":user.id,"media":media});
                    return Ok(vec![effect]);
                }
                let (words, revision): (rules::WordsSettings, i64) =
                    self.db.settings_snapshot(&scope, "words").await?;
                if !spared(Rule::Words) && rules::banned_word(message, &words).is_some() {
                    return crate::moderation::automatic::violation(
                        self,
                        message,
                        at,
                        "words",
                        revision,
                        &words.penalty,
                        words.mute_seconds,
                        &words.warn_policy(),
                    )
                    .await;
                }
                let (mut spam, revision): (rules::SpamSettings, i64) =
                    self.db.settings_snapshot(&scope, "spam").await?;
                if links_open {
                    spam.links = false;
                }
                // 刷屏: the member's whole wave goes once it floods (09-30).
                // An edit sends nothing new: no edit, the member's or one
                // Telegram makes up, counts or sets a flood off (1.1 補六十二,
                // 10-28: a member tag given handed 25 messages over again,
                // each taking the member's wave once more).
                let (wave, album_counted) =
                    if !update.edited() && spam.enabled && spam.flood_limit > 0 {
                        let sent = self
                            .db
                            .recent_messages(&scope, user.id, message.date - rules::FLOOD_LOOKBACK)
                            .await?;
                        (
                            rules::flood_wave(&sent, spam.flood_window, spam.flood_limit),
                            rules::album_counted(&sent, message),
                        )
                    } else {
                        (None, false)
                    };
                let reason = rules::spam_reason(message, &spam);
                if !spared(Rule::Spam) && (reason.is_some() || wave.is_some()) {
                    // 相簿只算一則 (1.1 補六十二): the rest of an album whose
                    // flood was dealt with goes without a penalty of its own.
                    let mut effects = if reason.is_none() && album_counted {
                        crate::moderation::automatic::removal(
                            message,
                            at,
                            "spam",
                            revision,
                            &spam.penalty,
                        )?
                    } else {
                        crate::moderation::automatic::violation(
                            self,
                            message,
                            at,
                            "spam",
                            revision,
                            &spam.penalty,
                            spam.mute_seconds,
                            &spam.warn_policy(),
                        )
                        .await?
                    };
                    // The wave's other messages, when this one is acted on
                    // (not, say, past the five minutes automatic actions have).
                    if !effects.is_empty()
                        && let Some(wave) = wave
                    {
                        let others: Vec<i64> = wave
                            .into_iter()
                            .filter(|id| *id != message.message_id)
                            .collect();
                        for chunk in others.chunks(100) {
                            effects.push(Effect::new(
                                "deleteMessages",
                                json!({"chat_id":scope.chat,"message_ids":chunk}),
                            ));
                        }
                    }
                    return Ok(effects);
                }
                let (mut speak, revision): (rules::SpeakSettings, i64) =
                    self.db.settings_snapshot(&scope, "speak").await?;
                // Nothing is asked of the platform for whoever the list
                // passes by.
                if spared(Rule::Speak) {
                    speak.enabled = false;
                }
                let mut missing = rules::speak_missing(message, &speak);
                if speak.enabled && speak.require_photo {
                    let photos = self
                        .api
                        .call("getUserProfilePhotos", json!({"user_id":user.id,"limit":1}))
                        .await?;
                    if photos["total_count"].as_i64().unwrap_or(0) == 0 {
                        missing.push(rules::Missing::Photo);
                    }
                }
                if speak.enabled {
                    for chat in &speak.required_channels {
                        match self
                            .api
                            .call("getChatMember", json!({"chat_id":chat,"user_id":user.id}))
                            .await
                        {
                            Ok(member) if is_member(&member) => {}
                            Ok(_) => missing.push(rules::Missing::Channel(*chat)),
                            // A channel the platform will not answer for (a
                            // wrong number, the bot no longer its
                            // administrator) is passed over (10-03): failing
                            // here failed every member's message, three
                            // times over, and nothing after this check ran.
                            // The log says so once in a while, not once a
                            // message. A rate limit or a lost connection
                            // still fails the update, to be tried again.
                            Err(error) if error.refused() => {
                                if crate::lograte::due("speak channel", (scope.chat, *chat)) {
                                    tracing::warn!(
                                        chat = scope.chat,
                                        channel = *chat,
                                        error = %error,
                                        "required channel cannot be checked; members pass it unchecked"
                                    );
                                }
                            }
                            Err(error) => return Err(error.into()),
                        }
                    }
                }
                if !missing.is_empty() {
                    let mut policy = speak.warn_policy();
                    // 未訂閱頻道 (10-03): the warning says so and links the
                    // channel. Only a warning posts a notice.
                    if speak.penalty == rules::Penalty::Warn {
                        policy.reason = self.unsubscribed_reason(&missing).await;
                    }
                    return crate::moderation::automatic::violation(
                        self,
                        message,
                        at,
                        "speak",
                        revision,
                        &speak.penalty,
                        speak.mute_seconds,
                        &policy,
                    )
                    .await;
                }
                // 色情檢測 (09-28): a picture is looked at in the background
                // (edits too: a new picture is a new look); one already found
                // explicit is removed now. The group's 白名單 is looked at
                // too since 09-30, removed without a penalty, unless the
                // group has the list pass this rule by (10-10).
                if !spared(Rule::Nsfw)
                    && let Some(effects) =
                        crate::moderation::nsfw::check(self, message, whitelisted, at).await?
                {
                    return Ok(effects);
                }
                // AI 審核 (D2): a newcomer's message is reviewed in the background;
                // this message goes on meanwhile and is removed if found spam.
                // Only while the owners' AI switch is on (09-28).
                if !user.is_bot && !spared(Rule::Ai) {
                    let ai: crate::moderation::ai::Settings =
                        self.db.settings(&scope, "ai").await?;
                    // The owners' switch stops the memory too (10-01, the
                    // user: 「跟著總開關停」): off means no AI-born removal.
                    // Telegram's own title spares its holder the review
                    // where the group says so (10-05, the owner: a member
                    // with a title was removed all the same); asked before
                    // the newcomer lookups, as it reads nothing.
                    if ai.enabled
                        && self.ai.ready(&self.db, &self.tenant).await?
                        && !(ai.skip_titled && sender::titled(self, message, at))
                        && crate::moderation::ai::newcomer(self, &scope, user.id, at, &ai).await?
                    {
                        use crate::moderation::ai::Remembered;
                        let text = crate::moderation::ai::review_text(message);
                        if update.edited() {
                            // An edit is reviewed as a new message is (10-02,
                            // the user: 「先發一句正常話、再編輯成廣告」 was
                            // never seen), once per text; its job asks the
                            // memory too.
                            crate::moderation::ai::queue_edit(self, message, &text, at).await?;
                        } else {
                            // The memory first: what it knows goes at once, no
                            // AI asked (09-30, 本地記憶庫); what an
                            // administrator freed as mistaken is not asked
                            // about either (10-05).
                            match crate::moderation::ai::remembered(self, message, &text, at)
                                .await?
                            {
                                Remembered::Ad(effects) => return Ok(effects),
                                Remembered::Freed => {}
                                Remembered::Unknown => {
                                    crate::moderation::ai::queue(self, message, &text, at).await?
                                }
                            }
                        }
                    }
                }
            }
            // 色情檢測 looks at administrators' pictures and the linked
            // channel's too (09-30, the user: 「要每张图都扫描」), removing an
            // explicit one without a penalty.
            if (admin || channel_forward)
                && let Some(effects) =
                    crate::moderation::nsfw::check(self, message, true, at).await?
            {
                return Ok(effects);
            }
            // `测 <text>` from whoever may operate the bot reviews the text
            // and only reports; 「测」 alone in reply to a message reviews
            // that message (09-30) and, where the group lets it, acts on its
            // sender when the AI too finds an ad (10-13, `ai::trial`).
            if !update.edited() && operator.get().await? {
                let ai: crate::moderation::ai::Settings = self.db.settings(&scope, "ai").await?;
                let mut tested = crate::moderation::ai::test_sample(message, &ai.test_word);
                // 「测」 alone in reply to a message already deleted (補五十二,
                // 10-20): tried as the bot kept it, when it was the bot that
                // deleted it; else the operator is told it is gone.
                let deleted = tested
                    .is_none()
                    .then(|| crate::moderation::ai::deleted_reply(message, &ai.test_word))
                    .flatten();
                if (tested.is_some() || deleted.is_some())
                    && !self.ai.ready(&self.db, &self.tenant).await?
                {
                    return Ok(vec![Effect::message(
                        scope.chat,
                        lang::choose(
                            &lang::default_language(),
                            "AI 功能尚未開啟：業主要先在私聊發 /ai 填入 API（服務位址與金鑰）並開啟總開關。",
                            "AI 功能尚未开启：业主要先在私聊发 /ai 填入 API（服务地址与密钥）并开启总开关。",
                            "AI is off: the owner must fill in the API (address and key) with /ai in private chat and switch it on.",
                        ),
                    )]);
                }
                let mut recovered = None;
                if let Some(root) = deleted {
                    let Some(tried) = crate::moderation::ai::recover(
                        self,
                        &scope,
                        message,
                        root,
                        update.update_id,
                        at,
                    )
                    .await?
                    else {
                        return Ok(vec![crate::moderation::ai::deleted_notice(
                            scope.chat,
                            message.message_id,
                        )?]);
                    };
                    tested = Some((crate::moderation::ai::review_text(&tried), true));
                    recovered = Some(tried);
                }
                if let Some((sample, replied)) = tested {
                    if sample.is_empty() {
                        let word = ai.test_word.trim();
                        return Ok(vec![Effect::message(
                            scope.chat,
                            lang::choose(
                                &lang::default_language(),
                                &format!(
                                    "請回覆有文字的訊息再發「{word}」，或發「{word} 要測的文字」。"
                                ),
                                &format!(
                                    "请回复有文字的消息再发「{word}」，或发「{word} 要测的文字」。"
                                ),
                                &format!(
                                    "Reply to a message with text and send {word}, or send {word} followed by the text."
                                ),
                            ),
                        )]);
                    }
                    crate::moderation::ai::queue_trial(
                        self, message, &sample, replied, recovered, at,
                    )
                    .await?;
                    return Ok(vec![]);
                }
                // 「测图」 in reply to a picture rates it and only reports.
                if let Some(effects) =
                    crate::moderation::nsfw::queue_test(self, message, at).await?
                {
                    return Ok(effects);
                }
            }
        }
        // Starting one asks who may operate the bot live, and tells an
        // administrator the owners gave nothing why not.
        if !update.edited()
            && message.chat.is_group()
            && matches!(text.trim(), "测挂" | "測掛" | "反應測試" | "反应测试")
            && (admin || operator.get().await?)
        {
            return self.start_reaction(update, message, at).await;
        }
        // 群組命令 aliases: the message stands for the command it names.
        let aliased = if !update.edited() && message.chat.is_group() {
            super::groupcmds::alias(&self.db, &scope, &text)
                .await?
                .map(|command| {
                    let mut aliased = message.clone();
                    aliased.text = Some(command);
                    aliased.extra.remove("entities");
                    aliased
                })
        } else {
            None
        };
        let (text, message) = match &aliased {
            Some(aliased) => (aliased.text(), aliased),
            None => (text, message),
        };
        if text.starts_with('/') {
            // An edited command is not run again (整體審查 09-29): an edit is
            // a new update, so /points credited twice and /sign, /mute and
            // the rest acted and answered again; the words above never did.
            if update.edited() {
                return Ok(vec![]);
            }
            let mut effects = self.command(update, message, at).await?;
            if message.chat.is_group()
                && !effects.is_empty()
                && matches!(
                    text.split_whitespace()
                        .next()
                        .unwrap_or("")
                        .split('@')
                        .next(),
                    Some("/points" | "/points_rank" | "/sign")
                )
            {
                let settings: points::Settings = self.db.settings(&scope, "points").await?;
                if settings.delete_after > 0 {
                    for effect in &mut effects {
                        AfterSend {
                            delete_after: settings.delete_after,
                            ..Default::default()
                        }
                        .attach(effect)?;
                    }
                    delivery::delete_later(
                        &self.db,
                        &scope,
                        message.message_id,
                        at + settings.delete_after,
                    )
                    .await?;
                }
            }
            // Single screen (D6): a handled command is removed, in private
            // chats and in groups alike.
            if !effects.is_empty() {
                effects.push(Effect::delete(message.chat.id, message.message_id));
            }
            return Ok(effects);
        }
        // The member's open settings input, and when it was opened.
        let input = if update.edited() {
            None
        } else {
            settings::session_opened(&self.db, &self.tenant, user.id, at)
                .await?
                .filter(|(session, _)| session.accepts(message, self.bot_id))
        };
        // A 驗證碼, 語音 or 智慧 answer typed in the private chat (09-28):
        // only while one is shown and waiting for this member, and shown
        // after any settings input was opened; the owners' /ai input always
        // comes first (整體審查 09-29: a key must never be taken as an
        // answer, left unredacted or sent to the AI judge).
        let owners_input = input.as_ref().is_some_and(|(session, _)| {
            session.module == "ais_ui"
                || session.module == super::trc20page::SESSION
                || session.module == super::amnesty::SESSION
        });
        let input_since = input
            .as_ref()
            .map(|(_, opened)| if owners_input { i64::MAX } else { *opened });
        if !update.edited()
            && message.chat.kind == "private"
            && let Some(effects) = self.verify_typed(message, input_since, at).await?
        {
            return Ok(effects);
        }
        // A self-service appeal's answer: only while the member has a sum open.
        if !update.edited()
            && !owners_input
            && message.chat.kind == "private"
            && let Some(effects) = crate::moderation::ai::appeal_answer(
                self,
                message,
                &self.db.preferences(&self.tenant, user.id).await?.0,
                at,
            )
            .await?
        {
            return Ok(effects);
        }
        if let Some((session, _)) = input {
            self.require_scope(session.chat).await?;
            let effects = match session.module.as_str() {
                "point_ui" => self.points_input(&session, message, at).await?,
                "card_ui" => self.card_input(&session, message, at).await?,
                "ads_ui" => self.ads_input(&session, message, at).await?,
                super::broadcast::SESSION => self.broadcast_input(&session, message, at).await?,
                super::amnesty::SESSION => self.amnesty_input(&session, message, at).await?,
                super::trc20page::SESSION => self.trc20_input(&session, message, at).await?,
                super::clonepage::SESSION => {
                    self.clone_input(message, update.update_id, at).await?
                }
                "ais_ui" => {
                    self.ai_service_input(&session, message, update.update_id, at)
                        .await?
                }
                "gc_ui" => self.alias_input(&session, message).await?,
                "tag_ui" => self.tag_input(&session, message, at).await?,
                "pb_ui" => self.post_batch_input(&session, message, at).await?,
                "aichat_ui" => self.aichat_input(&session, message, at).await?,
                super::modlog::SESSION => self.modlog_input(&session, message, at).await?,
                super::operators::SESSION => self.operators_input(&session, message, at).await?,
                "members" => self.member_input(&session, message, at).await?,
                key if key.starts_with("library/") => {
                    self.editor_input(&session, message, at).await?
                }
                _ => {
                    let target = self.scope(session.chat);
                    self.require_manage(target.chat, user.id).await?;
                    // A CSV attachment replaces the whitelist: members' ids
                    // separated by commas, semicolons or whitespace; anything
                    // else (a channel's id, Telegram's shared accounts, 09-28)
                    // is ignored. A shared account already listed stays, as
                    // on the page (an old 777000 still exempts the linked
                    // channel's automatic forwards).
                    let mut attached;
                    let message = if session.module == "cleanup"
                        && session.field == "whitelist"
                        && let Some(file) = message
                            .extra
                            .get("document")
                            .and_then(|d| d["file_id"].as_str())
                    {
                        let bytes = self.api.download(file, 256 * 1024).await.map_err(|_| {
                            anyhow::anyhow!("無法讀取附件，請確認是 256KB 以內的 CSV。")
                        })?;
                        let listed: rules::CleanupSettings =
                            self.db.settings(&target, "cleanup").await?;
                        let ids: Vec<String> = std::str::from_utf8(&bytes)
                            .context("附件不是文字檔。")?
                            .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
                            .filter_map(|s| s.trim().parse::<i64>().ok())
                            .filter(|id| {
                                *id > 0
                                    && (!sender::SERVICE_ACCOUNTS.contains(id)
                                        || listed.whitelist.contains(id))
                            })
                            .map(|id| id.to_string())
                            .collect();
                        anyhow::ensure!(!ids.is_empty(), "CSV 裡沒有使用者編號。");
                        attached = message.clone();
                        attached.text = Some(ids.join("\n"));
                        &attached
                    } else {
                        message
                    };
                    self.change_setting(&target, &session.module, &session.field, message, user.id)
                        .await?;
                    settings::cancel(&self.db, &self.tenant, user.id).await?;
                    self.db
                        .audit(
                            &target,
                            user.id,
                            "setting_changed",
                            &json!({"module":session.module,"field":session.field}),
                        )
                        .await?;
                    let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
                    vec![
                        settings::panel_in_sub(
                            &self.db,
                            &target,
                            &session.module,
                            session.sub.as_deref(),
                            message.chat.id,
                            &language,
                        )
                        .await?,
                    ]
                }
            };
            return Ok(ui::present_input(&session, message, effects));
        }
        if message.chat.kind == "private" {
            return Ok(vec![]);
        }
        if !message.chat.is_group() {
            return Ok(vec![]);
        }
        let toggle: Toggle = self.db.settings(&scope, "toggle").await?;
        // group::manual asks who may operate the bot live, and tells an
        // administrator the owners gave nothing why not.
        if !update.edited()
            && toggle.enabled
            && ((!toggle.open_word.is_empty() && text == toggle.open_word)
                || (!toggle.close_word.is_empty() && text == toggle.close_word))
            && (admin || operator.get().await?)
        {
            group::manual(
                self,
                &scope,
                user.id,
                update.update_id,
                text == toggle.close_word,
                at,
            )
            .await?;
            return Ok(vec![]);
        }
        // Reply moderation: an authorized administrator, or a member on the
        // owner's moderator list (09-28), replies with one of the words.
        // Anyone else typing a word is just chatting. A channel identity is
        // left alone, without a word (09-28).
        let warn: rules::WarnSettings = self.db.settings(&scope, "warn").await?;
        let replied = message.reply_to_message.as_deref().and_then(sender::of);
        if !update.edited()
            && let Some(target) = &replied
        {
            use crate::moderation::warnings::Reply;
            let said = |word: &str| !word.is_empty() && text == word;
            let action = if warn.enabled && said(&warn.warn_word) {
                Some(Reply::Warn)
            } else if warn.enabled && said(&warn.ban_word) {
                Some(Reply::Ban)
            } else if warn.enabled && said(&warn.unmute_word) {
                Some(Reply::Unmute)
            } else if warn.enabled
                && let Some(minutes) = warn.mute_minutes(&text)
            {
                Some(Reply::Mute(minutes))
            } else if warn.revoke && rules::WarnSettings::says(&text, &warn.revoke_word) {
                Some(Reply::Revoke)
            } else {
                None
            };
            let bite = warn.bite && said(&warn.bite_word);
            // 補五十一 (10-19): the words of a module left off, told to
            // whoever may use them.
            if !warn.enabled
                && !matches!(target, sender::Sender::Channel)
                && (said(&warn.warn_word)
                    || said(&warn.ban_word)
                    || said(&warn.unmute_word)
                    || warn.mute_minutes(&text).is_some())
                && let Some(effects) =
                    crate::moderation::warnings::off_notice(self, message, at).await?
            {
                return Ok(effects);
            }
            if (action.is_some() || bite)
                && let Some(authority) = self.moderator(&scope, message, admin).await?
            {
                if let Some(action) = action
                    && let Some(effects) = crate::moderation::warnings::reply_action(
                        self, update, message, target, action, &warn, authority, at,
                    )
                    .await?
                {
                    return Ok(effects);
                }
                if bite
                    && let Some(effects) = self.bite(message, target, &warn, authority, at).await?
                {
                    return Ok(effects);
                }
            }
        }
        // 警告次数 (09-28): anyone learns their own count; whoever may
        // operate the bot (1.1), replying to a member, learns theirs.
        if !update.edited()
            && warn.count
            && rules::WarnSettings::says(&text, &warn.count_word)
            && let Some(effects) = crate::moderation::warnings::count_reply(
                self,
                message,
                replied.as_ref(),
                operator.get().await?,
                &warn,
                at,
            )
            .await?
        {
            return Ok(effects);
        }
        // `警告 @someone` / `封 @someone` (09-26): the reply actions by mention.
        // These combinations never make a card, whoever types them.
        let mut moderation_mention = false;
        if !update.edited() && message.chat.is_group() && super::mentions::has_mention(message) {
            let configured = [
                (warn.warn_word.as_str(), false),
                (warn.ban_word.as_str(), true),
            ];
            let said = crate::moderation::warnings::mention_command(message, &configured);
            moderation_mention = said.is_some();
            if said.is_some()
                && !warn.enabled
                && let Some(effects) =
                    crate::moderation::warnings::off_notice(self, message, at).await?
            {
                return Ok(effects);
            }
            if let Some((ban, target)) = said
                && warn.enabled
                && let Some(authority) = self.moderator(&scope, message, admin).await?
            {
                let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
                let Some(member) =
                    super::mentions::resolve(&self.db, &self.tenant, target.clone()).await?
                else {
                    // A channel identity is named by its channel's own
                    // @name, which no member has: asked once, live, and a
                    // channel is left alone without a word (09-28).
                    if self.names_channel(&target).await {
                        return Ok(vec![]);
                    }
                    return Ok(vec![crate::moderation::warnings::unknown_member(
                        scope.chat, &language, &target,
                    )?]);
                };
                let action = if ban {
                    crate::moderation::warnings::Reply::Ban
                } else {
                    crate::moderation::warnings::Reply::Warn
                };
                // Channel_Bot (every channel identity's account) is left
                // alone like a reply to a channel identity (09-28).
                if let Some(effects) = crate::moderation::warnings::reply_action(
                    self,
                    update,
                    message,
                    &sender::named(member),
                    action,
                    &warn,
                    authority,
                    at,
                )
                .await?
                {
                    return Ok(effects);
                }
            }
            // The default words never make a card either, whatever a group set.
            moderation_mention |= crate::moderation::warnings::mention_command(
                message,
                &[("警告", false), ("封", true)],
            )
            .is_some();
        }
        // 白名單 by replying to a member with the group's 加白 or 移白 word:
        // whoever operates the bot here (10-10, `standing`; the group's
        // creator alone before). A channel identity is left alone, without a
        // word; the identities shared by many cannot be listed one by one
        // (09-28). An administrator the owners gave nothing is told why.
        if !update.edited()
            && let Some(add) = whitelist_said
            && let Some(target) = message.reply_to_message.as_deref().and_then(sender::of)
            && (admin || operator.get().await?)
        {
            if matches!(target, sender::Sender::Channel) {
                return Ok(vec![]);
            }
            let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
            if !self.controls(scope.chat, user.id).await? {
                return Ok(vec![Effect::message(
                    scope.chat,
                    lang::choose(
                        &language,
                        "你沒有業主的授權，不能修改白名單。",
                        "你没有业主的授权，不能修改白名单。",
                        "The bot's owners have not authorized you, so you can't change the whitelist.",
                    ),
                )]);
            }
            let id = match &target {
                sender::Sender::User(member) => member.id,
                sender::Sender::Channel => return Ok(vec![]),
                sender::Sender::Anonymous => {
                    return Ok(vec![Effect::message(
                        scope.chat,
                        lang::choose(
                            &language,
                            "匿名管理員無法單獨加白：所有匿名管理員共用同一個身分。",
                            "匿名管理员无法单独加白：所有匿名管理员共用同一个身份。",
                            "Anonymous administrators can't be whitelisted one by one: they all share one identity.",
                        ),
                    )]);
                }
                sender::Sender::Service => {
                    return Ok(vec![Effect::message(
                        scope.chat,
                        lang::choose(
                            &language,
                            "這是 Telegram 系統帳號，不能加白。",
                            "这是 Telegram 系统账号，不能加白。",
                            "This is a Telegram system account; it can't be whitelisted.",
                        ),
                    )]);
                }
            };
            self.db
                .edit_settings(&scope, "cleanup", move |mut value| {
                    let mut list: Vec<i64> = value["whitelist"]
                        .as_array()
                        .map(|a| a.iter().filter_map(Value::as_i64).collect())
                        .unwrap_or_default();
                    if add {
                        if !list.contains(&id) {
                            list.push(id);
                        }
                    } else {
                        list.retain(|v| *v != id);
                    }
                    value["whitelist"] = json!(list);
                    Ok(value)
                })
                .await?;
            self.db
                .audit(
                    &scope,
                    user.id,
                    "cleanup_whitelist",
                    &json!({"target":id,"add":add}),
                )
                .await?;
            // HTML: the id as code.
            let mut reply = Effect::message(
                scope.chat,
                format!(
                    "{} <code>{id}</code>",
                    lang::choose(
                        &language,
                        if add {
                            "已加入清理白名單："
                        } else {
                            "已移出清理白名單："
                        },
                        if add {
                            "已加入清理白名单："
                        } else {
                            "已移出清理白名单："
                        },
                        if add {
                            "Added to the cleanup whitelist:"
                        } else {
                            "Removed from the cleanup whitelist:"
                        },
                    )
                ),
            );
            reply.body["parse_mode"] = json!("HTML");
            return Ok(vec![reply]);
        }
        if update.edited() {
            return Ok(effects);
        }
        // Taken down at once by link blocking or the cleanup (整體審查
        // 09-29): nothing answers it and it earns nothing, no 咬他 comeback,
        // points word, keyword reply, card, lookup, AI answer or message
        // points, and it does not count as a message that stood; a lottery
        // entry it makes still counts.
        if removed {
            self.lottery_message(message, at).await?;
            return Ok(effects);
        }
        // A member speaking for themself: not a channel identity, the linked
        // channel's forward, an anonymous administrator or another bot, whose
        // accounts many share (整體審查 09-29: they checked in, earned
        // message points and stood in the ranking together).
        let member = !user.is_bot
            && !anonymous
            && !sender::automatic_forward(message)
            && matches!(sender::of(message), Some(sender::Sender::User(_)));
        // 咬他: while the bite lasts, each message of the bitten member gets a comeback.
        if !admin
            && warn.bite
            && let Some(reply) = self.bitten_reply(message, user, at).await?
        {
            effects.push(reply);
        }
        sqlx::query(&self.db.sql(
            "UPDATE message_history SET accepted=1 WHERE tenant=? AND chat_id=? AND message_id=?",
        ))
        .bind(&self.tenant)
        .bind(scope.chat)
        .bind(message.message_id)
        .execute(&self.db.pool)
        .await?;
        // With 積分 off, the words are ordinary chat (09-29 R63: 积分 and jf
        // answered 0 all the same). Checking in and the balance are a
        // member's own; anyone may ask for the ranking.
        let settings: points::Settings = self.db.settings(&scope, "points").await?;
        let answer = if !settings.enabled {
            None
        } else if member && settings.is_checkin(&text) {
            Some(self.checkin_reply(&scope, user.id, &settings, at).await?)
        } else if member && settings.is_balance_query(&text) {
            let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
            Some(Effect::message(
                scope.chat,
                format!(
                    "{}{}",
                    lang::choose(&language, "目前積分：", "当前积分：", "Points: "),
                    points::balance(&self.db, &scope, user.id).await?
                ),
            ))
        } else if settings.is_rank_query(&text) {
            let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
            Some(self.rank_panel(&scope, &language).await?)
        } else {
            None
        };
        // The points page's deletion is for its own answers and the words
        // they answer (整體審查 09-29: it took the 咬他 comeback and the
        // bitten member's every message along, with 積分 off too).
        if let Some(mut answer) = answer {
            if settings.delete_after > 0 {
                AfterSend {
                    delete_after: settings.delete_after,
                    ..Default::default()
                }
                .attach(&mut answer)?;
                delivery::delete_later(
                    &self.db,
                    &scope,
                    message.message_id,
                    at + settings.delete_after,
                )
                .await?;
            }
            effects.push(answer);
        }
        // Group card: a message that is exactly one @mention. Who may call a
        // card up is the group's 名片呼叫名單 (1.1: the creator alone while it
        // is empty), from the cached member record (dropped on every member
        // change): a card is a picture, not a moderation action, and the
        // live check cost every card one more platform round trip.
        // A message the link rules or the cleanup took down at once never
        // gets here (09-29: the card answered a message already gone).
        let mut carded = false;
        if !moderation_mention && let Some(target) = super::cards::mention_target(message) {
            carded = super::cards::trigger(self, &scope, message, user, target, at).await?;
        }
        let replies: crate::content::message::KeywordReplies =
            self.db.settings(&scope, "kwreply").await?;
        let keywords = if replies.enabled {
            library::keywords(&self.db, &scope).await?
        } else {
            vec![]
        };
        if let Some(keyword) = keyword_match(&text, &keywords) {
            let mut reply = keyword
                .content
                .render(scope.chat, Some(user), &message.chat.title)?;
            // Timed deletion and delete-previous (the reference bot's 关键词回复 page).
            if replies.delete_after > 0 || replies.delete_previous {
                AfterSend {
                    delete_after: replies
                        .delete_after
                        .clamp(0, crate::content::delivery::MAX_DELETE_DELAY),
                    replace_slot: if replies.delete_previous {
                        "keyword".into()
                    } else {
                        String::new()
                    },
                    ..Default::default()
                }
                .attach(&mut reply)?;
            }
            effects.push(reply);
        }
        // 查詢功能 (09-28): after every rule above let the message stand,
        // and only when nothing answered it (keyword reply, points, 咬他, a
        // card); a member's own message, never a bot's, the linked channel's
        // forward, a channel identity's or an anonymous administrator's.
        let own = effects.is_empty() && !carded && member;
        // Addresses are looked up for whoever may operate the bot (1.1),
        // asked only of a message long enough to hold one.
        let looks_up = own && text.trim().len() >= 34 && operator.get().await?;
        let queried =
            own && crate::query::on_message(self, &scope, message, user, looks_up, at).await?;
        // AI 助手 (09-28): last, when nothing (a lookup included) answered.
        // Its failure only goes to the log: the message is handled.
        if own && !queried {
            match crate::engagement::aichat::consider(self, &scope, message, user, admin, at).await
            {
                Ok(answer) => effects.extend(answer),
                Err(error) => tracing::warn!(error = %error, "ai assistant skipped a message"),
            }
        }
        if settings.enabled
            && member
            && !(settings.ignore_stickers && message.extra.contains_key("sticker"))
            && text.trim().chars().count() as i64 >= settings.min_length
            && let Some(gained) =
                points::message_reward(&self.db, &scope, user.id, at, &settings).await?
        {
            points::adjust(
                &self.db,
                &scope,
                user.id,
                gained,
                &format!("message:{}", message.message_id),
                "message",
            )
            .await?;
        }
        self.lottery_message(message, at).await?;
        Ok(effects)
    }
    /// The group's ranking (/points_rank, 积分排名; 09-29 R63): each
    /// member's name as last seen, escaped and in its own script, with the
    /// id; 「暂无数据」 while nobody has points. Names, not mention links:
    /// twenty mentions would call twenty members at every look.
    async fn rank_panel(&self, scope: &Scope, language: &str) -> Result<Effect> {
        let rank = points::ranking(&self.db, scope).await?;
        let mut lines = vec![];
        for (i, (user, points)) in rank.iter().enumerate() {
            let name = match self.db.user(&self.tenant, *user).await? {
                Some(member) => {
                    crate::moderation::member_actions::name(&serde_json::to_value(&member)?, *user)
                }
                None => user.to_string(),
            };
            lines.push(format!(
                "{}. {} · <code>{user}</code>：{points}",
                i + 1,
                lang::escape_html(&ui::short(&name, 24))
            ));
        }
        let text = if lines.is_empty() {
            lang::choose(language, "暫無資料", "暂无数据", "No data yet").to_owned()
        } else {
            lines.join("\n")
        };
        let mut panel = Effect::message(
            scope.chat,
            format!(
                "{}\n{text}",
                lang::choose(language, "積分排名", "积分排名", "Points ranking")
            ),
        );
        panel.body["parse_mode"] = json!("HTML");
        panel.body["reply_markup"] = super::points::command_buttons(scope.chat, language);
        Ok(panel)
    }
    /// 積分 is off in this group (09-29 R63): its commands do nothing and say
    /// so, briefly.
    async fn points_off(&self, scope: &Scope, language: &str) -> Result<Option<Effect>> {
        let settings: points::Settings = self.db.settings(scope, "points").await?;
        if settings.enabled {
            return Ok(None);
        }
        let mut notice = Effect::message(
            scope.chat,
            lang::choose(
                language,
                "本群尚未開啟積分功能。",
                "本群尚未开启积分功能。",
                "Points are off in this group.",
            ),
        );
        AfterSend {
            delete_after: 15,
            ..Default::default()
        }
        .attach(&mut notice)?;
        Ok(Some(notice))
    }
    /// A check-in (the group's word, or /sign) and what it earned.
    async fn checkin_reply(
        &self,
        scope: &Scope,
        user: i64,
        settings: &points::Settings,
        at: i64,
    ) -> Result<Effect> {
        let result = points::checkin(&self.db, scope, user, at, settings).await?;
        let (language, _) = self.db.preferences(&self.tenant, user).await?;
        Ok(Effect::message(
            scope.chat,
            if result.added {
                lang::choose(
                    &language,
                    "簽到成功，獲得 {gained} 積分。連續 {streak} 天，目前 {total} 積分。",
                    "签到成功，获得 {gained} 积分。连续 {streak} 天，当前 {total} 积分。",
                    "Checked in: +{gained} points. {streak}-day streak, {total} points now.",
                )
                .replace("{gained}", &result.gained.to_string())
                .replace("{streak}", &result.streak.to_string())
                .replace("{total}", &result.total.to_string())
            } else {
                lang::choose(
                    &language,
                    "今天已簽到，目前 {total} 積分。",
                    "今天已签到，当前 {total} 积分。",
                    "Already checked in today; {total} points now.",
                )
                .replace("{total}", &result.total.to_string())
            },
        ))
    }
    async fn command(&self, update: &Update, message: &Message, at: i64) -> Result<Vec<Effect>> {
        let text = message.text();
        let mut args = text.split_whitespace();
        let raw = args.next().unwrap_or("");
        let (command, address) = raw.split_once('@').unwrap_or((raw, ""));
        if !address.is_empty() && !address.eq_ignore_ascii_case(&self.username) {
            return Ok(vec![]);
        }
        let user = message.from.as_ref().context("missing user")?;
        let scope = self.scope(message.chat.id);
        let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
        if let Some(refused) = self.refuse_command(message, command, &language, at).await? {
            return Ok(refused);
        }
        match command {
            "/start" => {
                let start = args.next();
                // The AI review notice's self-service button: a sum to answer.
                if start == Some("appeal") && message.chat.kind == "private" {
                    return Ok(vec![
                        crate::moderation::ai::appeal_start(self, user.id, &language, at).await?,
                    ]);
                }
                // 入群驗證's link from the group's notice (09-28 私聊作答).
                if let Some(payload) = start.and_then(|s| s.strip_prefix("v_"))
                    && message.chat.kind == "private"
                {
                    return self.verify_start_link(payload, user, &language, at).await;
                }
                // 防洪排隊's button (10-01): the group's queue.
                if let Some(group) = start
                    .and_then(|s| s.strip_prefix("fq_"))
                    .and_then(|s| s.parse::<i64>().ok())
                    && message.chat.kind == "private"
                {
                    return crate::floodgate::open(self, group, user, &language, at).await;
                }
                // 邀請抽獎's button (09-30): the member's own link for that
                // group, in private.
                if let Some(group) = start
                    .and_then(|s| s.strip_prefix("link_"))
                    .and_then(|s| s.parse::<i64>().ok())
                    && message.chat.kind == "private"
                {
                    return self.link_private(group, user, &language, at).await;
                }
                if let Some(chat) = start.and_then(|s| s.strip_prefix("points_")) {
                    anyhow::ensure!(
                        message.chat.kind == "private" && message.chat.id == user.id,
                        "請在私人對話調整積分。"
                    );
                    let panel = self
                        .points_home(chat.parse()?, user.id, message.chat.id, &language)
                        .await?;
                    settings::cancel(&self.db, &self.tenant, user.id).await?;
                    return Ok(vec![panel]);
                }
                if let Some(chat) = start.and_then(|a| a.strip_prefix("members_")) {
                    anyhow::ensure!(
                        message.chat.kind == "private" && message.chat.id == user.id,
                        "請在私人對話操作成員面板。"
                    );
                    let panel = self
                        .member_list(chat.parse()?, user.id, message.chat.id, &language, 0)
                        .await?;
                    settings::cancel(&self.db, &self.tenant, user.id).await?;
                    return Ok(vec![panel]);
                }
                if let Some(target) = start
                    .and_then(|a| a.strip_prefix("manage_"))
                    .and_then(|a| a.parse::<i64>().ok())
                {
                    self.require_manage(target, user.id).await?;
                    let panel = self.manage_panel(target, user.id, &language).await?;
                    if message.chat.is_group() {
                        return Ok(self.private_from_group(panel, scope.chat, &language, ""));
                    }
                    return Ok(vec![panel]);
                }
                if let Some(edit) = start.and_then(|a| a.strip_prefix("edit_")) {
                    let parts: Vec<_> = edit.splitn(3, '_').collect();
                    if parts.len() != 3 || message.chat.kind != "private" {
                        bail!("請從私人設定按鈕開啟。");
                    }
                    return Ok(vec![
                        self.setting_prompt(
                            parts[0].parse()?,
                            parts[1],
                            parts[2],
                            user.id,
                            message.chat.id,
                            &language,
                            at,
                            None,
                            None,
                        )
                        .await?,
                    ]);
                }
                let home = self.home(user.id, user.id, &language).await?;
                if message.chat.is_group() {
                    // Anyone may /start in a group: the start screen goes to
                    // their private chat, and its fallback link opens that
                    // screen, not a management panel a member cannot open
                    // (09-29 R21).
                    return Ok(vec![
                        ui::private_home(home, &language, scope.chat, &self.username),
                        ui::sent_home(&language, scope.chat),
                    ]);
                }
                Ok(vec![home])
            }
            // Private and group commands, /id among them (09-29 R24); the
            // owners also see /ads and /ai, in their own private chat only:
            // listed in a group, they would tell the members who owns the bot.
            // A clone's buyer sees /ai alone, the one owners' page they share.
            "/help" => {
                // 10-01 (the owner's questionnaire): the commands the asker
                // may use. In a group, the management ones only for whoever
                // may operate the bot there; in private chat, all of them.
                let private = message.chat.kind == "private" && message.chat.id == user.id;
                let mut help = if private {
                    format!(
                        "{}\n{}\n{}",
                        ui::text(&language, "help.private"),
                        ui::text(&language, "help.member"),
                        ui::text(&language, "help.manage")
                    )
                } else if message.chat.is_group()
                    && self.authorized(scope.chat, user.id, at).await?
                {
                    format!(
                        "{}\n{}",
                        ui::text(&language, "help.member"),
                        ui::text(&language, "help.manage")
                    )
                } else {
                    ui::text(&language, "help.member")
                };
                if private {
                    // What is theirs alone on this bot (`standing`): its
                    // owners', 原委者's, an engineer's.
                    let theirs =
                        super::standing::private_commands(&self.db, &self.tenant, user.id).await?;
                    if !theirs.is_empty() {
                        help = format!(
                            "{help}\n{}",
                            super::standing::private_help(&language, &theirs)
                        );
                    } else if matches!(self.ai_access(user.id).await, Ok(Some(_))) {
                        // 授權名單可操作 (10-06): /ai is theirs too, in part.
                        // Only a line of the list: when the platform cannot
                        // be asked just now, /help still answers without it.
                        help = format!("{help}\n{}", ui::text(&language, "help.listed"));
                    }
                }
                Ok(vec![ui::command_result(scope.chat, help, &language)])
            }
            "/language" => {
                anyhow::ensure!(
                    message.chat.kind == "private" && message.chat.id == user.id,
                    "請在私人對話切換語言。"
                );
                let code = args.next().unwrap_or("");
                // 繁體 still works but is no longer offered (09-29 R25).
                anyhow::ensure!(
                    matches!(code, "zh-TW" | "zh-CN" | "en"),
                    "用法：/language zh-CN 或 /language en"
                );
                let (_, timezone) = self.db.preferences(&self.tenant, user.id).await?;
                self.db
                    .set_preferences(&self.tenant, user.id, code, &timezone)
                    .await?;
                Ok(vec![self.home(message.chat.id, user.id, code).await?])
            }
            "/cancel" => {
                settings::cancel(&self.db, &self.tenant, user.id).await?;
                Ok(vec![ui::command_result(
                    scope.chat,
                    lang::choose(&language, "已取消。", "已取消。", "Cancelled."),
                    &language,
                )])
            }
            "/id" => Ok(vec![ui::command_result(
                scope.chat,
                ui::text(&language, "id_reply")
                    .replace("{user}", &user.id.to_string())
                    .replace("{chat}", &scope.chat.to_string()),
                &language,
            )]),
            "/bind" => {
                if !message.chat.is_group() {
                    return Err(InputError::BindingGroup.into());
                }
                self.bind_at(scope.chat, user.id, at).await?;
                let panel = self.manage_panel(scope.chat, user.id, &language).await?;
                Ok(self.private_from_group(
                    panel,
                    scope.chat,
                    &language,
                    lang::choose(&language, "已綁定。", "已绑定。", "Bound. "),
                ))
            }
            // The owners' advertising page (bot::ads); private chat only.
            "/ads" => self.ads_command(message, user, &language, at).await,
            // 廣播 (bot::broadcast): the owners' notice to the people who
            // enabled the bot; private chat only.
            "/broadcast" => self.broadcast_command(message, user, &language, at).await,
            // 解除 (bot::amnesty, 10-26): the owners' amnesty of one member
            // in every group; private chat only.
            super::amnesty::COMMAND => self.amnesty_command(message, user, &language, at).await,
            // The owners' AI service page (bot::aiservice); private chat only.
            "/ai" => self.ai_command(message, user, &language).await,
            // 網頁後台 (10-20): a sign-in link for the web page; private
            // chat only (`/web off`: signed out everywhere).
            "/web" => crate::dashboard::auth::command(self, message, user, &language, at).await,
            "/trc20" => self.trc20_command(message, user, &language).await,
            // 授權名單 (bot::operators): the owners' private page of the
            // bot's list (跨群管理's switch, before 10-10).
            "/admins" => {
                self.operators_private_command(message, user, &language)
                    .await
            }
            "/manage" => {
                if message.chat.kind == "private" && message.chat.id == user.id {
                    settings::cancel(&self.db, &self.tenant, user.id).await?;
                    return Ok(vec![self.home(message.chat.id, user.id, &language).await?]);
                }
                let (_, panel) = tokio::try_join!(
                    self.require_manage(scope.chat, user.id),
                    self.manage_panel(scope.chat, user.id, &language)
                )?;
                Ok(self.private_from_group(panel, scope.chat, &language, ""))
            }
            "/reaction" => self.start_reaction(update, message, at).await,
            "/link" => self.link_command(message, user, &language, at).await,
            // 09-30: the lotteries under way.
            "/lottery" => self.lottery_status(message, user, &language, at).await,
            "/stats" | "/stat" | "/stat_week" | "/invite_rank" => {
                self.stats_command(command, message, user, &language, at)
                    .await
            }
            "/points_rank" => {
                if !message.chat.is_group() {
                    bail!("請在群組內查詢排名。");
                }
                if let Some(off) = self.points_off(&scope, &language).await? {
                    return Ok(vec![off]);
                }
                Ok(vec![self.rank_panel(&scope, &language).await?])
            }
            // The reference bot's /sign (09-29 R63): the check-in word's
            // twin.
            "/sign" => {
                if !message.chat.is_group() {
                    bail!("請在群組內簽到。");
                }
                // A member's own: the accounts channel identities, the
                // linked channel's forwards and anonymous administrators
                // share are left without a word (整體審查 09-29).
                if !matches!(sender::of(message), Some(sender::Sender::User(_)))
                    || sender::automatic_forward(message)
                {
                    return Ok(vec![]);
                }
                if let Some(off) = self.points_off(&scope, &language).await? {
                    return Ok(vec![off]);
                }
                let settings: points::Settings = self.db.settings(&scope, "points").await?;
                Ok(vec![
                    self.checkin_reply(&scope, user.id, &settings, at).await?,
                ])
            }
            "/points" => {
                if !message.chat.is_group() {
                    bail!("請在群組內查詢積分。");
                }
                // `/points @someone 100` (09-29 R63, as the reference bot's
                // page writes it): the member named, and the amount on
                // either side of the name (`/points 100 @someone` too).
                let named = message
                    .entities
                    .iter()
                    .find(|e| matches!(e["type"].as_str(), Some("mention" | "text_mention")))
                    .and_then(|entity| Some((entity, super::mentions::mention_of(entity, &text)?)));
                let rest = match &named {
                    Some((entity, _)) => {
                        let units: Vec<u16> = text.encode_utf16().collect();
                        let offset = entity["offset"].as_u64().unwrap_or(0) as usize;
                        let end = offset + entity["length"].as_u64().unwrap_or(0) as usize;
                        let before =
                            String::from_utf16_lossy(units.get(..offset).unwrap_or_default());
                        let after = String::from_utf16_lossy(units.get(end..).unwrap_or_default());
                        // The command itself is the first word before the name.
                        before
                            .split_whitespace()
                            .skip(1)
                            .chain(after.split_whitespace())
                            .collect::<Vec<_>>()
                            .join(" ")
                    }
                    None => args.collect::<Vec<_>>().join(" "),
                };
                let mut args = rest.split_whitespace();
                let amount = args.next();
                // Changing points is the managers': anyone else gets nothing,
                // as before; with 積分 off everyone else is told (09-29 R63).
                if amount.is_some() {
                    self.require_manage(scope.chat, user.id).await?;
                }
                if let Some(off) = self.points_off(&scope, &language).await? {
                    return Ok(vec![off]);
                }
                let mut target = message
                    .reply_to_message
                    .as_ref()
                    .and_then(|m| m.from.clone())
                    .unwrap_or_else(|| user.clone());
                if let Some((_, mentioned)) = named {
                    let Some(member) =
                        super::mentions::resolve(&self.db, &self.tenant, mentioned.clone()).await?
                    else {
                        return Ok(vec![crate::moderation::warnings::unknown_member(
                            scope.chat, &language, &mentioned,
                        )?]);
                    };
                    target = member;
                }
                // Points are a member's own: none for an account many share
                // (a channel identity's, the linked channel's forwards', the
                // anonymous administrators'), without a word (整體審查 09-29).
                if !matches!(sender::named(target.clone()), sender::Sender::User(_)) {
                    return Ok(vec![]);
                }
                if let Some(delta) = amount {
                    let delta: i64 = delta.parse().map_err(|_| InputError::Points)?;
                    if delta.unsigned_abs() > 1_000_000_000 {
                        return Err(InputError::Points.into());
                    }
                    if args.next().is_some() {
                        return Err(InputError::ExtraArguments.into());
                    }
                    points::adjust(
                        &self.db,
                        &scope,
                        target.id,
                        delta,
                        &format!("admin:{}", update.update_id),
                        "admin",
                    )
                    .await?;
                }
                // The member by name (09-29 R63): an escaped mention link,
                // the name in its own script.
                let mut panel = Effect::message(
                    scope.chat,
                    lang::choose(
                        &language,
                        "使用者 {target} 積分：{balance}",
                        "用户 {target} 积分：{balance}",
                        "User {target} has {balance} points",
                    )
                    .replace(
                        "{balance}",
                        &points::balance(&self.db, &scope, target.id)
                            .await?
                            .to_string(),
                    )
                    .replace("{target}", &crate::moderation::warnings::mention(&target)),
                );
                panel.body["parse_mode"] = json!("HTML");
                panel.body["reply_markup"] = super::points::command_buttons(scope.chat, &language);
                Ok(vec![panel])
            }
            // AI 助手's daily fortune (09-28), in groups; never an edit (no
            // edited command runs).
            "/cq" | "/抽签" | "/抽簽" => {
                crate::engagement::aichat::fortune_command(self, &scope, message, user, at).await
            }
            "/mute" | "/unmute" | "/ban" | "/unban" | "/kick" => {
                crate::moderation::manual::command(self, update, message, at, command, args).await
            }
            // 入群放行 (10-03): let someone in by hand, past 入群驗證.
            crate::moderation::admit::COMMAND => {
                crate::moderation::admit::command(self, update, message, at).await
            }
            // 授權名單: the bot's owners list who may operate it (10-10; each
            // group's creator before).
            "/addadmin" | "/deladmin" => self.operators_command(message, command, at).await,
            "/info" => {
                let target = message
                    .reply_to_message
                    .as_ref()
                    .and_then(|m| m.from.as_ref())
                    .unwrap_or(user);
                let member = self
                    .api
                    .call(
                        "getChatMember",
                        json!({"chat_id":scope.chat,"user_id":target.id}),
                    )
                    .await?;
                Ok(vec![ui::command_result(
                    scope.chat,
                    format!(
                        "{}：{}\n{}：{} {}\n{}：{}",
                        lang::choose(&language, "使用者", "用户", "User"),
                        target.id,
                        lang::choose(&language, "名稱", "名称", "Name"),
                        target.first_name,
                        target.last_name,
                        ui::text(&language, "member.status"),
                        ui::member_status(
                            &language,
                            member["status"].as_str().unwrap_or("unknown")
                        )
                    ),
                    &language,
                )])
            }
            _ => Ok(vec![]),
        }
    }
    /// The input a member has open, as stored: compared before and after a
    /// click to tell whether the click opened a prompt.
    async fn open_input(&self, user: i64, at: i64) -> Result<Option<(String, i64)>> {
        Ok(settings::session_opened(&self.db, &self.tenant, user, at)
            .await?
            .map(|(session, opened)| (serde_json::to_string(&session).unwrap_or_default(), opened)))
    }
    /// A click that opened an input prompt for a group, shown in the private
    /// chat: the prompt is headed 「正在設置：群名」 (10-01, the owner's
    /// questionnaire). One prompt is open per member, whichever group it is
    /// for, so what is typed next goes to the group named here.
    async fn name_input_group(
        &self,
        user: i64,
        before: Option<(String, i64)>,
        mut effects: Vec<Effect>,
        language: &str,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let Some((session, opened)) =
            settings::session_opened(&self.db, &self.tenant, user, at).await?
        else {
            return Ok(effects);
        };
        let now = (serde_json::to_string(&session).unwrap_or_default(), opened);
        if session.chat >= 0 || opened != at || before.as_ref() == Some(&now) {
            return Ok(effects);
        }
        let Some(prompt) = effects.iter_mut().rev().find(|e| {
            e.method == "sendMessage"
                && e.body["chat_id"] == user
                && e.body["_ui"] == true
                && e.body["text"].is_string()
        }) else {
            return Ok(effects);
        };
        let title = self.chat_title(session.chat, language).await?;
        let html = prompt.body["parse_mode"] == "HTML";
        let title = if html {
            lang::escape_html(&title)
        } else {
            title
        };
        let text = prompt.body["text"].as_str().unwrap_or_default();
        prompt.body["text"] = json!(format!(
            "⚙️ {}{title}\n\n{text}",
            lang::choose(language, "正在設置：", "正在设置：", "Setting up: ")
        ));
        Ok(effects)
    }
    /// The start screen (see `bot::home`), for the member as they are on
    /// record: the owners' own text may place them by name or @name (10-04).
    pub(crate) async fn home(
        &self,
        destination: i64,
        actor: i64,
        language: &str,
    ) -> Result<Effect> {
        let reader = self.db.user(&self.tenant, actor).await?.unwrap_or(User {
            id: actor,
            ..Default::default()
        });
        // What this bot shows: on a clone, 平台廣告 too (10-10).
        let ads = super::ads::effective(&self.db, &self.tenant).await?;
        let home = super::home::Home::from_ads(&ads);
        let mut screen = super::home::screen(destination, language, &reader, &self.username, &home);
        // A clone makes no clones (A3 part 2, 10-06): its menu has no such entry.
        if self.db.clone_buyer(&self.tenant).await?.is_some()
            && let Some(rows) = screen.body["reply_markup"]["inline_keyboard"].as_array_mut()
        {
            for row in rows.iter_mut() {
                if let Some(row) = row.as_array_mut() {
                    row.retain(|button| button["callback_data"] != "clone");
                }
            }
            rows.retain(|row| row.as_array().is_some_and(|row| !row.is_empty()));
        }
        Ok(screen)
    }
    /// 設置群組／設置頻道: the chats `user` may manage, `page_size` a page
    /// (`DIRECTORY_PAGE` in Telegram; the web catalog asks for them all).
    /// Shared by the menu and the web dashboard's button colors (10-26).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn chat_directory(
        &self,
        destination: i64,
        user: i64,
        channels: bool,
        page: usize,
        page_size: usize,
        language: &str,
        at: i64,
    ) -> Result<Effect> {
        let list = if channels { "channels" } else { "groups" };
        let chats: Vec<(i64, String, String)> = sqlx::query_as(&self.db.sql(
            "SELECT chat_id,title,kind FROM chats WHERE tenant=? AND active=1 ORDER BY chat_id LIMIT 1000",
        ))
        .bind(&self.tenant)
        .fetch_all(&self.db.pool)
        .await?;
        let chats: Vec<(i64, String)> = chats
            .into_iter()
            .filter(|(_, _, kind)| (kind == "channel") == channels)
            .map(|(id, title, _)| (id, title))
            .collect();
        // One (usually cached) permission lookup per chat, all in flight together.
        let checks = futures_util::future::join_all(
            chats
                .iter()
                .map(|(chat, _)| self.require_manage_view(*chat, user, at)),
        )
        .await;
        let owned: Vec<(i64, String)> = chats
            .into_iter()
            .zip(checks)
            .filter_map(|(entry, check)| check.is_ok().then_some(entry))
            .collect();
        // 群組清單逐群顏色 (10-26): each group's own color, else the
        // list's, chosen on the web dashboard (`style::directory_style`).
        let mut rows: Vec<Vec<Value>> = owned
            .iter()
            .skip(page * page_size)
            .take(page_size)
            .map(|(id, title)| {
                let mut button = json!({"text":title,"callback_data":format!("manage:{id}")});
                if let Some(color) = super::style::directory_style(self.bot_id, *id, channels) {
                    button["style"] = json!(color);
                }
                vec![button]
            })
            .collect();
        let mut nav = vec![];
        // The page buttons are their own (`:nav`, 10-26): a color
        // chosen for the home page's 設置群組 no longer reaches them.
        if page > 0 {
            nav.push(ui::button(
                lang::choose(language, "上一頁", "上一页", "Previous"),
                format!("{list}:{}:nav", page - 1),
            ));
        }
        if owned.len() > (page + 1) * page_size {
            nav.push(ui::button(
                lang::choose(language, "下一頁", "下一页", "Next"),
                format!("{list}:{}:nav", page + 1),
            ));
        }
        if !nav.is_empty() {
            rows.push(nav);
        }
        let (key, url) = if channels {
            (
                "add_channel",
                format!(
                    "https://t.me/{}?startchannel=true&admin=post_messages+edit_messages+delete_messages+invite_users",
                    self.username
                ),
            )
        } else {
            (
                "add_group",
                format!(
                    "https://t.me/{}?startgroup=true&admin=change_info+delete_messages+restrict_members+invite_users+pin_messages+manage_chat",
                    self.username
                ),
            )
        };
        if !channels {
            rows.push(vec![ui::button(
                format!("🏷 {}", ui::text(language, "my_tags")),
                "tags:0",
            )]);
        }
        rows.push(vec![
            json!({"text":format!("⊕ {} ↗", ui::text(language, key)),"url":url}),
        ]);
        rows.push(vec![ui::button(
            format!("🏠 {}", ui::text(language, "home_short")),
            "home",
        )]);
        let what = if channels {
            lang::choose(language, "頻道", "频道", "channel")
        } else {
            lang::choose(language, "群組", "群组", "group")
        };
        let bot = lang::escape_html(&self.username);
        let empty = if owned.is_empty() {
            format!(
                "{}\n\n",
                match language {
                    "en" => format!("No {what} yet."),
                    "zh-CN" => format!("目前还没有{what}。"),
                    _ => format!("目前還沒有{what}。"),
                }
            )
        } else {
            String::new()
        };
        let guide = match language {
            "en" => format!(
                "To use @{bot} in a {what}, add the bot to the {what} as an administrator; it then appears below."
            ),
            "zh-CN" => format!(
                "想要在{what}中使用 @{bot} 的功能，只需把机器人新增到你的{what}并设为管理员，它就会出现在下方。"
            ),
            _ => format!(
                "想要在{what}中使用 @{bot} 的功能，只需把機器人新增到你的{what}並設為管理員，它就會出現在下方。"
            ),
        };
        let note = match (language, channels) {
            ("en", true) => "Note: if it does not appear here, remove the bot and add it as an administrator again.".to_owned(),
            ("en", false) => "Note: if it does not appear here, remove the bot and add it as an administrator again, or send /bind in the group.".to_owned(),
            ("zh-CN", true) => "注意：如果新增后没有出现在这里，请移除后重新把机器人新增为管理员。".to_owned(),
            ("zh-CN", false) => "注意：如果新增后没有出现在这里，请移除后重新把机器人新增为管理员，或在群里发送 /bind。".to_owned(),
            (_, true) => "注意：如果新增後沒有出現在這裡，請移除後重新把機器人新增為管理員。".to_owned(),
            (_, false) => "注意：如果新增後沒有出現在這裡，請移除後重新把機器人新增為管理員，或在群裡傳送 /bind。".to_owned(),
        };
        Ok(ui::menu(
            destination,
            format!(
                "📍 <b>{}</b>\n\n{empty}{guide}\n\n⚠️ {note}",
                lang::choose(language, "指南", "指南", "Guide")
            ),
            rows,
        ))
    }
    /// A group trigger gets its management menu privately: the private send goes
    /// first with the group fallback attached, then a plain group notice.
    fn private_from_group(
        &self,
        menu: Effect,
        group: i64,
        language: &str,
        prefix: &str,
    ) -> Vec<Effect> {
        vec![
            ui::private_menu(menu, language, group, &self.username),
            ui::sent_private(language, group, prefix),
        ]
    }
    async fn callback(&self, callback: &Callback, at: i64) -> Result<Vec<Effect>> {
        let user = &callback.from;
        self.db.save_user(&self.tenant, user).await?;
        // Management menus live in the clicker's private chat regardless of trigger.
        let destination = user.id;
        let (language, timezone) = self.db.preferences(&self.tenant, user.id).await?;
        let parts: Vec<&str> = callback.data.split(':').collect();
        let part = |i: usize| parts.get(i).copied().context("按鈕資料無效。");
        if matches!(part(0)?, "home" | "groups" | "channels") {
            settings::cancel(&self.db, &self.tenant, user.id).await?;
        }
        let mut effects = vec![Effect::new(
            "answerCallbackQuery",
            json!({"callback_query_id":callback.id}),
        )];
        match part(0)? {
            "languages" => effects.push(ui::menu(
                destination,
                format!("🌐 <b>{}</b>", ui::text(&language, "language")),
                // Traditional Chinese stays supported but hidden (owner asked for a
                // Simplified-first bot): reach it with /language zh-TW in private.
                vec![
                    vec![
                        ui::button("简体中文", "language:zh-CN"),
                        ui::button("English", "language:en"),
                    ],
                    vec![ui::button(
                        format!("« {}", ui::text(&language, "home_back")),
                        "home",
                    )],
                ],
            )),
            "language" => {
                self.db
                    .set_preferences(&self.tenant, user.id, part(1)?, &timezone)
                    .await?;
                effects.push(self.home(destination, user.id, part(1)?).await?);
            }
            "timezones" => {
                let mut rows: Vec<Vec<Value>> = [
                    "Asia/Taipei",
                    "Asia/Tokyo",
                    "Asia/Shanghai",
                    "UTC",
                    "America/New_York",
                    "Europe/London",
                ]
                .iter()
                .map(|tz| {
                    vec![ui::button(
                        format!("{}{}", if *tz == timezone { "✓ " } else { "" }, tz),
                        format!("timezone:{tz}"),
                    )]
                })
                .collect();
                rows.push(vec![ui::button(
                    format!("« {}", ui::text(&language, "home_back")),
                    "home",
                )]);
                effects.push(ui::menu(
                    destination,
                    format!(
                        "🕒 <b>{}</b>\n{}：{}",
                        ui::text(&language, "timezone"),
                        ui::text(&language, "current"),
                        lang::escape_html(&timezone)
                    ),
                    rows,
                ));
            }
            "timezone" => {
                self.db
                    .set_preferences(&self.tenant, user.id, &language, part(1)?)
                    .await?;
                effects.push(self.home(destination, user.id, &language).await?);
            }
            // The reference bot's 指南: channels and groups listed apart, each
            // with a one-tap link that adds the bot with the rights it needs.
            "groups" | "channels" => {
                let channels = part(0)? == "channels";
                let page = part(1)?.parse::<usize>()?;
                if page > 1000 {
                    bail!("頁碼無效。");
                }
                effects.push(
                    self.chat_directory(
                        destination,
                        user.id,
                        channels,
                        page,
                        DIRECTORY_PAGE,
                        &language,
                        at,
                    )
                    .await?,
                );
            }
            "gpcheck" => {
                let scope = self.scope(part(1)?.parse()?);
                let text = group::verify_current(self, &scope, user.id, &language, at).await?;
                effects.push(ui::menu(
                    destination,
                    lang::escape_html(&text),
                    vec![vec![ui::button(
                        ui::text(&language, "back"),
                        format!("manage:{}", scope.chat),
                    )]],
                ));
            }
            // 控制權限 (10-08): who may do what in a group, kept together;
            // a channel has no lists of its own, and opens the bot's
            // 授權名單 (10-10), which says who operates it.
            "perm" => {
                let chat = part(1)?.parse()?;
                self.require_manage_view(chat, user.id, at).await?;
                settings::cancel(&self.db, &self.tenant, user.id).await?;
                effects.push(if self.chat_overview(chat).await?.0["type"] == "channel" {
                    self.operators_page(chat, user.id, destination, &language, None)
                        .await?
                } else {
                    settings::panel_in_sub(
                        &self.db,
                        &self.scope(chat),
                        "access",
                        None,
                        destination,
                        &language,
                    )
                    .await?
                });
            }
            // Label cells of the screenshot-style rows: acknowledged, nothing else.
            "noop" => {}
            // 按鈕顏色預覽 (10-26): the preview's buttons only show colors.
            "stylepv" => {
                effects[0] = Effect::new(
                    "answerCallbackQuery",
                    json!({"callback_query_id":callback.id,"text":lang::choose(
                        &language,
                        "這是按鈕顏色預覽，按鈕不會動作。",
                        "这是按钮颜色预览，按钮不会动作。",
                        "A button color preview: its buttons do nothing.",
                    )}),
                );
            }
            "home" => effects.push(self.home(destination, user.id, &language).await?),
            "clone" | "clonebuy" | "paycheck" | "paycancel" | "clonenew" | "clonekey"
            | "clonestop" | "clonestart" | "clonedel" | "clonedelyes" => {
                effects.extend(self.clone_callback(callback, &language, at).await?);
            }
            "bindui" => {
                let chat = part(1)?.parse()?;
                self.bind_at(chat, user.id, at).await?;
                effects.push(self.manage_panel(chat, destination, &language).await?);
            }
            "ginfo" => {
                let chat = part(1)?.parse()?;
                self.require_manage_view(chat, user.id, at).await?;
                effects.push(self.group_info_panel(chat, destination, &language).await?);
            }
            "scancel" => {
                let chat = part(1)?.parse()?;
                let key = part(2)?;
                self.require_manage_view(chat, user.id, at).await?;
                if let Some(session) =
                    settings::session(&self.db, &self.tenant, user.id, at).await?
                    && session.chat == chat
                    && session.module == key
                {
                    settings::cancel(&self.db, &self.tenant, user.id).await?;
                }
                effects.push(
                    settings::panel_in_sub(
                        &self.db,
                        &self.scope(chat),
                        key,
                        parts.get(3).copied(),
                        destination,
                        &language,
                    )
                    .await?,
                );
            }
            "p" => {
                let chat = part(1)?.parse()?;
                let key = part(2)?;
                let field = part(3)?;
                let value = part(4)?;
                // change_setting below asks the platform live.
                self.require_manage_view(chat, user.id, at).await?;
                let module = settings::module(key)?;
                let spec = module
                    .fields
                    .iter()
                    .find(|f| f.key == field)
                    .context("未知欄位。")?;
                if !(matches!(spec.input, settings::Input::Integer(..))
                    || matches!(spec.input, settings::Input::Text) && field == "timezone"
                    || matches!(spec.input, settings::Input::Lines) && value == "-")
                {
                    bail!("此欄位不支援快速選值。");
                }
                let mut fake = callback.message.clone().context("請重新開啟選單。")?;
                fake.text = Some(value.into());
                let (shown, changed) = self
                    .change_shown_first(
                        callback,
                        &self.scope(chat),
                        key,
                        field,
                        &fake,
                        parts.get(5).copied(),
                        &language,
                    )
                    .await?;
                if changed
                    && let Some(session) =
                        settings::session(&self.db, &self.tenant, user.id, at).await?
                    && session.chat == chat
                    && session.module == key
                    && session.field == field
                {
                    settings::cancel(&self.db, &self.tenant, user.id).await?;
                }
                effects.extend(shown);
            }
            "manage" => {
                let chat = part(1)?.parse()?;
                // The permission check and the panel's chat lookup are independent
                // round trips; the panel is discarded if the check fails.
                let (_, panel) = tokio::try_join!(
                    self.require_manage_view(chat, user.id, at),
                    self.manage_panel(chat, destination, &language)
                )?;
                settings::cancel(&self.db, &self.tenant, user.id).await?;
                effects.push(panel);
            }
            "m" | "f" | "s" | "preview" => {
                let scope = self.scope(part(1)?.parse()?);
                // Opening views uses the cached member record; any change below
                // goes through change_setting, which asks the platform live.
                self.require_manage_view(scope.chat, user.id, at).await?;
                let key = part(2)?;
                match part(0)? {
                    "m" => {
                        let panel = settings::panel_in_sub(
                            &self.db,
                            &scope,
                            key,
                            parts.get(3).copied(),
                            destination,
                            &language,
                        )
                        .await?;
                        settings::cancel(&self.db, &self.tenant, user.id).await?;
                        effects.push(panel);
                    }
                    "preview" => {
                        if key != "welcome" {
                            bail!("未知預覽。");
                        }
                        let welcome: Welcome = self.db.settings(&scope, "welcome").await?;
                        effects.push(ui::with_back(
                            welcome.render(
                                user.id,
                                Some(user),
                                lang::choose(&language, "歡迎預覽", "欢迎预览", "Welcome preview"),
                            )?,
                            ui::button(
                                format!("« {}", ui::module_name(&language, key)),
                                format!("m:{}:{key}", scope.chat),
                            ),
                        ));
                    }
                    "f" | "s" => {
                        let field_key = part(3)?;
                        // `s` carries an explicit value; a trailing part on either
                        // form names the sub-page the click came from.
                        let explicit = if part(0)? == "s" {
                            Some(part(4)?)
                        } else {
                            None
                        };
                        let sub = parts.get(if explicit.is_some() { 5 } else { 4 }).copied();
                        let module = settings::module(key)?;
                        let field = module
                            .fields
                            .iter()
                            .find(|f| f.key == field_key)
                            .context("未知欄位。")?;
                        let mut fake = callback
                            .message
                            .clone()
                            .context("此訊息不能操作，請重新開啟管理面板。")?;
                        match field.input {
                            settings::Input::Bool => {
                                fake.text = Some(match explicit {
                                    Some("true") => "true".to_owned(),
                                    Some("false") => "false".to_owned(),
                                    Some(_) => bail!("按鈕資料無效。"),
                                    None => {
                                        let value =
                                            settings::current(&self.db, &scope, key).await?;
                                        (value[field_key] != true).to_string()
                                    }
                                });
                                let (shown, _) = self
                                    .change_shown_first(
                                        callback, &scope, key, field_key, &fake, sub, &language,
                                    )
                                    .await?;
                                effects.extend(shown);
                            }
                            settings::Input::Choice(choices) => {
                                if let Some(value) = explicit {
                                    fake.text = Some(value.into());
                                    let (shown, _) = self
                                        .change_shown_first(
                                            callback, &scope, key, field_key, &fake, sub, &language,
                                        )
                                        .await?;
                                    effects.extend(shown);
                                } else {
                                    let suffix = sub.map(|s| format!(":{s}")).unwrap_or_default();
                                    let back = format!("m:{}:{key}{suffix}", scope.chat);
                                    let mut rows:Vec<Vec<Value>>=choices.iter().map(|choice|vec![json!({"text":ui::text(&language,&format!("choice.{choice}")),"callback_data":format!("s:{}:{key}:{field_key}:{choice}{suffix}",scope.chat)})]).collect();
                                    rows.push(vec![ui::button(
                                        format!("« {}", ui::text(&language, "back")),
                                        back,
                                    )]);
                                    effects.push(ui::menu(
                                        destination,
                                        format!(
                                            "⚙️ <b>{}</b>\n{}",
                                            ui::field_name(&language, key, field_key),
                                            ui::text(&language, "choose_value")
                                        ),
                                        rows,
                                    ));
                                }
                            }
                            _ => effects.push(
                                self.setting_prompt(
                                    scope.chat,
                                    key,
                                    field_key,
                                    user.id,
                                    destination,
                                    &language,
                                    at,
                                    ui::callback_origin(callback, self.bot_id),
                                    sub,
                                )
                                .await?,
                            ),
                        }
                    }
                    _ => {}
                }
            }
            "v" => {
                let scope = self.scope(part(1)?.parse()?);
                self.require_scope(scope.chat).await?;
                let target = part(2)?.parse()?;
                let passed = auth::answer(
                    &self.db,
                    &scope,
                    user.id,
                    target,
                    part(3)?,
                    part(4)?.parse()?,
                    at,
                )
                .await?;
                effects[0] = Effect::new(
                    "answerCallbackQuery",
                    json!({"callback_query_id":callback.id,"text":if passed {
                    lang::choose(&language, "驗證成功。", "验证成功。", "Verified.")
                } else {
                    lang::choose(&language, "答案不正確，請重試。", "答案不正确，请重试。", "Wrong answer, please try again.")
                },"show_alert":true}),
                );
            }
            "lottery" => {
                let (scope, lottery, state) =
                    lottery::get(&self.db, &self.tenant, part(1)?).await?;
                self.require_scope(scope.chat).await?;
                if state != "active" {
                    bail!("抽獎已結束。");
                }
                lottery::check_requirements(&self.db, self.api.as_ref(), &scope, &lottery, user)
                    .await?;
                if matches!(lottery.kind, lottery::Kind::Dice | lottery::Kind::Report) {
                    let text = if lottery.kind == lottery::Kind::Dice {
                        format!(
                            "{} 🎲 {}",
                            lang::choose(
                                &language,
                                "請在本群投出骰子點數",
                                "请在本群投出骰子点数",
                                "Roll this dice value in this group:"
                            ),
                            lottery.dice_target
                        )
                    } else {
                        format!(
                            "{}：{} / {}",
                            lang::choose(
                                &language,
                                "請到指定群組傳送關鍵字",
                                "请到指定群组发送关键词",
                                "Send the keyword in the required group:"
                            ),
                            lottery.report_chat,
                            lottery.report_keyword
                        )
                    };
                    effects[0] = Effect::new(
                        "answerCallbackQuery",
                        json!({"callback_query_id":callback.id,"text":text,"show_alert":true}),
                    );
                    return Ok(effects);
                }
                let (joined, _) = lottery::join(
                    &self.db,
                    &scope,
                    &lottery,
                    user.id,
                    &json!({"source":"button"}),
                    at,
                )
                .await?;
                effects[0] = Effect::new(
                    "answerCallbackQuery",
                    json!({"callback_query_id":callback.id,"text":if joined {
                        lang::choose(&language, "參加成功。", "参加成功。", "You're in.")
                    } else {
                        lang::choose(&language, "已參加過此抽獎。", "已参加过此抽奖。", "You already entered this lottery.")
                    },"show_alert":true}),
                );
            }
            "products" => {
                let chat = part(1)?.parse::<i64>()?;
                self.require_manage(chat, user.id).await?;
                // Only platform-star items belong here; TRC-20 cloning is sold
                // from the private main menu (A3).
                let products: Vec<_> = payments::products(&self.db, &self.tenant)
                    .await?
                    .into_iter()
                    .filter(|p| p.provider == payments::Provider::Stars)
                    .collect();
                let mut rows:Vec<Vec<Value>>=products.iter().map(|p|vec![json!({"text":format!("{}：{} {}",p.title,p.amount_minor,p.currency),"callback_data":format!("buy:{chat}:{}",p.id)})]).collect();
                rows.push(vec![ui::button(
                    format!("« {}", ui::text(&language, "back")),
                    format!("manage:{chat}"),
                )]);
                let description = if products.is_empty() {
                    lang::choose(
                        &language,
                        "目前未設定付費項目。",
                        "目前未设置付费项目。",
                        "No paid features are configured.",
                    )
                } else {
                    lang::choose(
                        &language,
                        "選擇要開通的功能。",
                        "选择要开通的功能。",
                        "Choose a feature to activate.",
                    )
                };
                effects.push(ui::menu(
                    destination,
                    format!(
                        "💎 <b>{}</b>\n{description}",
                        ui::text(&language, "products")
                    ),
                    rows,
                ));
            }
            "buy" => {
                let scope = self.scope(part(1)?.parse()?);
                self.require_manage(scope.chat, user.id).await?;
                let order =
                    payments::create(&self.db, &scope, user.id, part(2)?, &callback.id, at).await?;
                effects.push(payments::invoice(&order)?);
            }
            _ => bail!("按鈕已過期，請重新開啟選單。"),
        }
        Ok(effects)
    }
    /// A settings change shown before it is confirmed (D7). The page with the new
    /// value goes out at once, since the cached member record already allowed
    /// opening the page; the change itself still asks the platform live and only
    /// then is stored. If the live check or the store refuses, the real page is
    /// put back with the reason. Only an in-place private menu with a
    /// screenshot-style page is previewed; anything else takes the ordinary path.
    /// Returns the effects still to send and whether the change was stored.
    #[allow(clippy::too_many_arguments)]
    async fn change_shown_first(
        &self,
        callback: &Callback,
        scope: &Scope,
        key: &str,
        field: &str,
        message: &Message,
        sub: Option<&str>,
        language: &str,
    ) -> Result<(Vec<Effect>, bool)> {
        let destination = callback.from.id;
        let shown = self
            .show_preview(callback, scope, key, field, message, sub, language)
            .await;
        let changed = self
            .change_setting(scope, key, field, message, callback.from.id)
            .await;
        let page = settings::panel_in_sub(&self.db, scope, key, sub, destination, language).await?;
        match (changed, shown) {
            // What was shown is what was stored: nothing more to send (an
            // identical edit would only be rejected as unmodified).
            (Ok(()), Some(shown)) if same_screen(&shown, &page) => Ok((vec![], true)),
            (Ok(()), _) => Ok((vec![page], true)),
            (Err(error), None) => Err(error),
            (Err(error), Some(_)) => {
                tracing::warn!(error = %error, "previewed setting change refused; page restored");
                let text = super::editor::error_text(&error, language).unwrap_or_else(|| {
                    lang::choose(
                        language,
                        "變更未完成，已恢復原本的設定。",
                        "变更未完成，已恢复原本的设置。",
                        "The change was not applied; the previous setting is back.",
                    )
                    .to_owned()
                });
                let mut hint = Effect::message(destination, text);
                ui::mark_hint(&mut hint);
                Ok((vec![page, hint], false))
            }
        }
    }
    /// Send the previewed page as an in-place edit of the clicked private menu;
    /// `None` when there is nothing to preview or the edit did not go out.
    #[allow(clippy::too_many_arguments)]
    async fn show_preview(
        &self,
        callback: &Callback,
        scope: &Scope,
        key: &str,
        field: &str,
        message: &Message,
        sub: Option<&str>,
        language: &str,
    ) -> Option<Effect> {
        let value = settings::preview_field(&self.db, scope, key, field, message)
            .await
            .ok()?;
        let page =
            settings::panel_preview(&self.db, scope, key, sub, callback.from.id, language, value)
                .await
                .ok()??;
        let edit = ui::present_callback(
            callback,
            self.bot_id,
            &self.username,
            language,
            vec![page.clone()],
        )
        .into_iter()
        .find(|e| e.method == "editMessageText")?;
        let mut body = edit.body;
        if let Some(object) = body.as_object_mut() {
            object.retain(|k, _| !k.starts_with('_'));
        }
        self.api.call("editMessageText", body).await.ok()?;
        Some(page)
    }
    pub(crate) async fn change_setting(
        &self,
        scope: &Scope,
        module: &str,
        field: &str,
        message: &Message,
        actor: i64,
    ) -> Result<()> {
        // 色情檢測 looks at pictures on the owners' AI service, with its
        // vision model and daily limit (09-28); checked before the automatic
        // policies' rights below, which it shares.
        if module == "nsfw" && field == "enabled" && message.text().trim() == "true" {
            ensure!(
                self.ai.vision_ready(&self.db, &self.tenant).await?,
                "色情檢測需要 AI 看圖：請業主先在私聊發 /ai 填入 API、設定看圖模型並開啟總開關。"
            );
        }
        // The live management check and the module's own permission checks are
        // independent platform lookups: ask them side by side, so a change costs
        // one round trip instead of two or three in a row.
        if matches!(module, "words" | "spam" | "speak" | "nsfw") {
            let (manage, access) = tokio::join!(
                self.require_manage(scope.chat, actor),
                permission::AutomaticSettingAccess::load(
                    self.api.as_ref(),
                    scope.chat,
                    self.bot_id
                )
            );
            manage?;
            // 必須訂閱頻道 (10-03): each channel entered is asked about
            // before the list is kept, so a wrong number, or a channel the
            // bot does not administer, is refused here and named, rather
            // than met on every member's message. `-` clears the list and
            // asks nothing.
            if module == "speak" && field == "required_channels" {
                let entered =
                    settings::preview_field(&self.db, scope, module, field, message).await?;
                let channels: Vec<i64> = serde_json::from_value(entered[field].clone())?;
                ensure!(channels.len() <= 20, "最多 20 個群組或頻道。");
                for channel in channels {
                    permission::require_subscribable(self.api.as_ref(), channel, self.bot_id)
                        .await
                        .map_err(|error| super::editor::Named::wrap(channel.to_string(), error))?;
                }
            }
            return settings::set_field_checked(
                &self.db,
                scope,
                module,
                field,
                message,
                move |value| {
                    // Disabling or editing an inactive policy remains possible after
                    // bot demotion or lookup failure. Owner-selected access still applies.
                    if value["enabled"] == true {
                        access
                            .context("無法確認目前的群管權限，設定尚未變更。")?
                            .require(value)?;
                    }
                    Ok(())
                },
            )
            .await;
        }
        let checks = async {
            // 白名單, its words and the rules it passes by: whoever may
            // operate the bot (10-10; the group's creator alone before),
            // as who opens the door and with which word (10-01, the owner's
            // questionnaire). The caller asked.
            if matches!(module, "cleanup" | "linkblock") && message.text().trim() == "true" {
                permission::require_bot(
                    self.api.as_ref(),
                    scope.chat,
                    self.bot_id,
                    Permission::Delete,
                )
                .await?;
            }
            if module == "card" && field == "enabled" && message.text().trim() == "true" {
                super::cards::check_enable(self, scope).await?;
            }
            // AI 審核 deletes and mutes, and runs only on the owners' AI service.
            if module == "ai" && field == "enabled" && message.text().trim() == "true" {
                ensure!(
                    self.ai.ready(&self.db, &self.tenant).await?,
                    "AI 功能尚未開啟：請業主先在私聊發 /ai 填入 API 並開啟總開關。"
                );
                for right in [Permission::Delete, Permission::Restrict] {
                    permission::require_bot(self.api.as_ref(), scope.chat, self.bot_id, right)
                        .await?;
                }
            }
            // AI 助手 chats on the owners' service, with its chat model and
            // daily limit (09-28).
            if module == "aichat" && field == "enabled" && message.text().trim() == "true" {
                ensure!(
                    self.ai.chat_ready(&self.db, &self.tenant).await?,
                    "AI 助手需要 AI 聊天：請業主先在私聊發 /ai 填入 API、設定聊天模型並開啟總開關。"
                );
            }
            if module == "warn" && field == "enabled" && message.text().trim() == "true" {
                permission::require_bot(
                    self.api.as_ref(),
                    scope.chat,
                    self.bot_id,
                    Permission::Restrict,
                )
                .await?;
            }
            // 閃退屏蔽 bans; unpinning the channel's posts needs the pin right.
            if module == "quickleave" && field == "enabled" && message.text().trim() == "true" {
                permission::require_bot(
                    self.api.as_ref(),
                    scope.chat,
                    self.bot_id,
                    Permission::Restrict,
                )
                .await?;
            }
            // 表情回應上限 mutes, kicks or bans, whichever its penalty (10-04).
            if module == crate::moderation::reactlimit::MODULE
                && field == "enabled"
                && message.text().trim() == "true"
            {
                permission::require_bot(
                    self.api.as_ref(),
                    scope.chat,
                    self.bot_id,
                    Permission::Restrict,
                )
                .await?;
            }
            // 邀請連結 creates the members' links (the invite right).
            if module == "invite" && field == "enabled" && message.text().trim() == "true" {
                permission::require_bot(
                    self.api.as_ref(),
                    scope.chat,
                    self.bot_id,
                    Permission::Invite,
                )
                .await?;
            }
            if module == "memberwatch"
                && field == "unpin_channel"
                && message.text().trim() == "true"
            {
                permission::require_pin(self.api.as_ref(), scope.chat, self.bot_id).await?;
            }
            if matches!(module, "night" | "toggle") {
                permission::require_bot(
                    self.api.as_ref(),
                    scope.chat,
                    self.bot_id,
                    Permission::Restrict,
                )
                .await?;
            }
            // WebApp needs the deployment's public page (步驟 9); until it
            // is served the mode stays locked.
            if module == "verification" && field == "mode" && message.text().trim() == "webapp" {
                ensure!(
                    crate::clonerun::webapp_available(&self.tenant),
                    "WebApp 驗證尚未設定：請部署者設定 WEBAPP_URL 與 WEBAPP_BIND 後重新啟動。"
                );
            }
            // 智慧 has answers judged on the owners' AI service (步驟 13):
            // locked, as AI 審核 is, until it is ready.
            if module == "verification" && field == "mode" && message.text().trim() == "smart" {
                ensure!(
                    self.ai.ready(&self.db, &self.tenant).await?,
                    "AI 功能尚未開啟：請業主先在私聊發 /ai 填入 API 並開啟總開關。"
                );
            }
            if module == "verification"
                && field == "block_blacklist"
                && message.text().trim() == "true"
            {
                permission::require_bot(
                    self.api.as_ref(),
                    scope.chat,
                    self.bot_id,
                    Permission::Restrict,
                )
                .await?;
            }
            if module == "lottery" {
                let text = message.text();
                let text = text.trim();
                match field {
                    "pin_lottery" | "pin_result" if text == "true" => {
                        permission::require_pin(self.api.as_ref(), scope.chat, self.bot_id).await?;
                    }
                    "delete_entry" if text.parse::<i64>()? > 0 => {
                        permission::require_bot(
                            self.api.as_ref(),
                            scope.chat,
                            self.bot_id,
                            Permission::Delete,
                        )
                        .await?;
                    }
                    "push_chat" => {
                        let target = text.parse::<i64>()?;
                        if target < 0 {
                            permission::require_channel_post(
                                self.api.as_ref(),
                                target,
                                actor,
                                self.bot_id,
                            )
                            .await?;
                        }
                    }
                    "push_enabled" if text == "true" => {
                        let settings: lottery::Settings =
                            self.db.settings(scope, "lottery").await?;
                        if settings.push_chat >= 0 {
                            bail!("請先設定推播頻道。");
                        }
                        permission::require_channel_post(
                            self.api.as_ref(),
                            settings.push_chat,
                            actor,
                            self.bot_id,
                        )
                        .await?;
                    }
                    _ => {}
                }
            }
            Ok::<(), anyhow::Error>(())
        };
        let (manage, checks) = tokio::join!(self.require_manage(scope.chat, actor), checks);
        manage?;
        checks?;
        settings::set_field(&self.db, scope, module, field, message).await
    }
    pub(super) async fn lottery_publication_permissions(
        &self,
        scope: &Scope,
        item: &lottery::Lottery,
        actor: i64,
    ) -> Result<lottery::Settings> {
        self.require_manage(scope.chat, actor).await?;
        let settings: lottery::Settings = self.db.settings(scope, "lottery").await?;
        settings.validate()?;
        permission::require_bot(
            self.api.as_ref(),
            scope.chat,
            self.bot_id,
            Permission::Manage,
        )
        .await?;
        let info = self
            .api
            .call("getChat", json!({"chat_id":scope.chat}))
            .await?;
        if info["type"] == "channel" {
            permission::require_bot(self.api.as_ref(), scope.chat, self.bot_id, Permission::Post)
                .await?;
        }
        if settings.pin_lottery || settings.pin_result {
            permission::require_pin(self.api.as_ref(), scope.chat, self.bot_id).await?;
        }
        // 邀請抽獎 turns 邀請連結 on (09-30): the members' links need the
        // bot's invite right, as switching it on does.
        if item.kind == lottery::Kind::Invite {
            permission::require_bot(
                self.api.as_ref(),
                scope.chat,
                self.bot_id,
                Permission::Invite,
            )
            .await?;
        } else {
            // 必須加入的群組或頻道 (10-03): asked about again here, since
            // the conditions are locked once published. A draft kept
            // before the list was checked, or a chat the bot has left
            // since, is refused and named, rather than published for
            // nobody to be able to enter. (邀請抽獎 has no entries, so no
            // entry conditions.)
            for chat in &item.required_chats {
                permission::require_joinable(self.api.as_ref(), &json!(chat), self.bot_id)
                    .await
                    .map_err(|error| super::editor::Named::wrap(chat.to_string(), error))?;
            }
        }
        if settings.delete_entry > 0 {
            // A check-in lottery's entries are in its check-in group, another
            // chat: there the actor's own right counts too.
            if item.kind == lottery::Kind::Report {
                permission::require_pair(
                    self.api.as_ref(),
                    item.report_chat,
                    actor,
                    self.bot_id,
                    Permission::Delete,
                )
                .await?;
            } else {
                permission::require_bot(
                    self.api.as_ref(),
                    scope.chat,
                    self.bot_id,
                    Permission::Delete,
                )
                .await?;
            }
        }
        if settings.push_enabled {
            permission::require_channel_post(
                self.api.as_ref(),
                settings.push_chat,
                actor,
                self.bot_id,
            )
            .await?;
        }
        Ok(settings)
    }
    /// What a group not yet enabled is told when someone the bot's owners
    /// gave nothing makes the bot its administrator; nothing where the
    /// group is enabled already.
    async fn unbound_notice(&self, chat: i64) -> Result<Vec<Effect>> {
        let bound: Option<i64> = sqlx::query_scalar(
            &self
                .db
                .sql("SELECT chat_id FROM chats WHERE tenant=? AND chat_id=? AND active=1"),
        )
        .bind(&self.tenant)
        .bind(chat)
        .fetch_optional(&self.db.pool)
        .await?;
        if bound.is_some() {
            return Ok(vec![]);
        }
        let language = lang::default_language();
        let owned = !super::standing::owners(&self.db, &self.tenant)
            .await?
            .is_empty();
        Ok(vec![Effect::message(
            chat,
            if owned {
                lang::choose(
                    &language,
                    "機器人已是管理員，但這裡還沒啟用：要由群主、業主或業主授權的人在這裡傳送 /bind。業主授權的人要先是這裡的管理員。",
                    "机器人已是管理员，但这里还没启用：要由群主、业主或业主授权的人在这里发送 /bind。业主授权的人要先是这里的管理员。",
                    "The bot is an administrator now, but is not enabled here yet: the group's owner, one of the bot's owners, or someone they authorized must send /bind here. An authorized person must be an administrator here first.",
                )
            } else {
                lang::choose(
                    &language,
                    "機器人已是管理員，但這裡還沒啟用：要由群主在這裡傳送 /bind。",
                    "机器人已是管理员，但这里还没启用：要由群主在这里发送 /bind。",
                    "The bot is an administrator now, but is not enabled here yet: the group's owner must send /bind here.",
                )
            },
        )])
    }
    pub async fn bind(&self, chat: i64, actor: i64) -> Result<()> {
        self.bind_at(chat, actor, crate::db::now()).await
    }
    /// `bind`, at `at`: the moment the activation record keeps (10-19).
    pub async fn bind_at(&self, chat: i64, actor: i64, at: i64) -> Result<()> {
        self.require_scope(chat).await?;
        if chat >= 0 || actor <= 0 {
            return Err(InputError::BindingGroup.into());
        }
        if !self.controls(chat, actor).await? {
            return Err(InputError::BindingActor.into());
        }
        let bot = self
            .api
            .call(
                "getChatMember",
                json!({"chat_id":chat,"user_id":self.bot_id}),
            )
            .await?;
        if !permission::allowed(&bot, Permission::Manage) {
            return Err(InputError::BindingBot.into());
        }
        let info = self.api.call("getChat", json!({"chat_id":chat})).await?;
        let admins = self
            .api
            .call("getChatAdministrators", json!({"chat_id":chat}))
            .await?;
        let owner = admins
            .as_array()
            .and_then(|a| a.iter().find(|a| a["status"] == "creator"))
            .and_then(|a| a["user"]["id"].as_i64())
            .unwrap_or(actor);
        let mut tx = self.db.pool.begin().await?;
        sqlx::query(&self.db.sql(
            "INSERT OR IGNORE INTO chats (tenant,chat_id,kind,title,owner_id) VALUES (?,?,?,?,?)",
        ))
        .bind(&self.tenant)
        .bind(chat)
        .bind(info["type"].as_str().unwrap_or("supergroup"))
        .bind(info["title"].as_str().unwrap_or("群組"))
        .bind(owner)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            &self
                .db
                .sql("UPDATE chats SET title=?,owner_id=?,active=1 WHERE tenant=? AND chat_id=?"),
        )
        .bind(info["title"].as_str().unwrap_or("群組"))
        .bind(owner)
        .bind(&self.tenant)
        .bind(chat)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        // 啟用人 (10-19): who bound the group, and its creator (the owner on
        // record), for the owners' broadcast and the activity count to come.
        super::broadcast::record_activation(&self.db, &self.tenant, chat, actor, "bound", at)
            .await?;
        super::broadcast::record_activation(&self.db, &self.tenant, chat, owner, "creator", at)
            .await?;
        Ok(())
    }
    /// No challenge for the group's own choices (09-28; live 09-27 a bot an
    /// administrator added as administrator was challenged, and its ban tried
    /// at the timeout): someone arriving as an administrator, a bot an
    /// administrator brought in (a bot cannot answer), or anyone an
    /// administrator brought in who is already promoted; and (10-03 業主,
    /// `admin_added`) anyone an administrator added themselves. Bots and
    /// people that ordinary members add are challenged as before; whoever
    /// asked to join is `approved_by_admin`'s to say.
    async fn trusted_arrival(
        &self,
        chat: i64,
        user: &User,
        arrival: Arrival,
        admin_added: bool,
        at: i64,
    ) -> Result<bool> {
        if arrival.as_admin {
            return Ok(true);
        }
        let Some(adder) = arrival.added_by.filter(|adder| *adder != user.id) else {
            return Ok(false);
        };
        // The bot approving a join request is not an administrator's choice;
        // an administrator approving one is `approved_by_admin`'s.
        if adder == self.bot_id
            || arrival.via_request
            || !self.sender_is_admin(chat, adder, at).await?
        {
            return Ok(false);
        }
        // 管理員拉進群 (10-03 業主): whom an administrator adds themselves.
        if user.is_bot || admin_added {
            return Ok(true);
        }
        let status = self.member_as(chat, user.id, true).await?;
        Ok(matches!(
            status["status"].as_str(),
            Some("administrator" | "creator")
        ))
    }
    /// 管理員批准 (10-03 業主): whether an administrator approved this
    /// member's request to join themselves (the member update names who
    /// did, and that they had asked): not this bot, which approves those
    /// that pass its own checks.
    async fn approved_by_admin(
        &self,
        chat: i64,
        user: &User,
        arrival: Arrival,
        at: i64,
    ) -> Result<bool> {
        let Some(approver) = arrival
            .added_by
            .filter(|by| arrival.via_request && *by != user.id && *by != self.bot_id)
        else {
            return Ok(false);
        };
        self.sender_is_admin(chat, approver, at).await
    }
    /// A member arriving: `arrival` is who brought them (when someone did) and
    /// whether they arrived as an administrator.
    #[allow(clippy::too_many_arguments)]
    async fn join(
        &self,
        chat: i64,
        user: &User,
        destination: i64,
        request: bool,
        arrival: Arrival,
        event_date: i64,
        event_id: i64,
        title: &str,
        at: i64,
    ) -> Result<Vec<Effect>> {
        if user.id == self.bot_id {
            return Ok(vec![]);
        }
        let scope = self.scope(chat);
        self.db.save_user(&self.tenant, user).await?;
        let settings: auth::Settings = self.db.settings(&scope, "verification").await?;
        // 保護名單 (10-26): the bot's owners and its 授權名單 are never banned
        // or muted, so nothing at the door holds them: no blacklist, no
        // flood queue, no challenge (whose wait mutes).
        let protected = self.protects(user.id).await?;
        if !protected
            && crate::moderation::reaction::listed(
                &self.db,
                &scope,
                user.id,
                settings.block_blacklist,
            )
            .await?
        {
            return Ok(vec![Effect::new(
                if request {
                    "declineChatJoinRequest"
                } else {
                    "banChatMember"
                },
                json!({"chat_id":chat,"user_id":user.id,"_blacklist_gate":{"user":user.id}}),
            )]);
        }
        let Some(visit) =
            welcome::observe(&self.db, &scope, user, title, event_date, event_id, request).await?
        else {
            return Ok(vec![]);
        };
        if visit.ready {
            welcome::ready(&self.db, &scope, user.id, &visit.cycle, at).await?;
            return Ok(vec![]);
        }
        if request {
            // Without 入群驗證 the group asked Telegram for administrator
            // approval, so the request waits for them. (Until 09-27 the bot
            // approved every such request, as the original did.)
            if !settings.enabled {
                self.db
                    .audit(
                        &scope,
                        user.id,
                        "join_request_left",
                        &json!({"reason":"review_and_verification_off","event":event_id}),
                    )
                    .await?;
                return Ok(vec![]);
            }
        }
        if !request {
            auth::arrived(&self.db, &scope, user.id, &visit.cycle, at).await?;
        }
        // 管理員批准 (10-03 業主): an administrator approved their request
        // themselves. A challenge under way passes (the one sent to their
        // private chat, or the one an earlier notice of this arrival began),
        // and this visit asks nothing, whatever was decided when they asked.
        let approved = !request
            && settings.enabled
            && settings.admin_approved
            && self.approved_by_admin(chat, user, arrival, at).await?;
        if approved {
            let queued = crate::floodgate::release(&self.db, &scope, user.id, at).await?;
            let passed = auth::pass_pending(&self.db, &scope, user.id, "admin_approved", at)
                .await?
                .is_some();
            auth::permit_visit(
                &self.db,
                &scope,
                user.id,
                &visit.cycle,
                "admin_approved",
                at,
            )
            .await?;
            self.db
                .audit(
                    &scope,
                    user.id,
                    "admin_approved",
                    &json!({"by":arrival.added_by,"passed":passed,"queued":queued,"event":event_id}),
                )
                .await?;
        }
        // 手動解除 (10-03): an administrator lifted their ban or mute by hand.
        let released = settings.enabled
            && settings.manual_release
            && auth::released(&self.db, &scope, user.id).await?;
        // 防洪排隊 (10-01): during a flood, newcomers queue and are verified
        // in turn by the flood queue instead (see `floodgate`).
        if let Some(effects) = crate::floodgate::intercept(
            self,
            &scope,
            user,
            request,
            destination,
            &visit.cycle,
            event_id,
            released
                || approved
                || protected
                || arrival.as_admin
                || arrival.added_by.is_some_and(|adder| adder != user.id),
            &settings,
            at,
        )
        .await?
        {
            return Ok(effects);
        }
        let auto_pass = if let Some(saved) =
            auth::visit_decision(&self.db, &scope, user.id, &visit.cycle).await?
        {
            saved
        } else {
            let mut source = "challenge";
            let mut permitted = false;
            if auth::has_challenge(&self.db, &scope, user.id, &visit.cycle).await? {
                source = "existing_challenge";
            } else if !settings.enabled {
                source = "verification_disabled";
                permitted = true;
            } else if released {
                source = "manual_release";
                permitted = true;
            } else if protected {
                source = "protected";
                permitted = true;
            } else if self
                .trusted_arrival(chat, user, arrival, settings.admin_added, at)
                .await?
            {
                source = "trusted_arrival";
                permitted = true;
            } else if auth::auto_pass(user, &settings, None) {
                source = "platform_condition";
                permitted = true;
            } else if settings.needs_identity() && (!request || !user.username.is_empty()) {
                // A member who joined is looked up in this group, by user id
                // when they have no @username (09-29 R79, as the card does);
                // an applicant is not in the group yet, so only by @username.
                let (info, outcome) = match &self.identity {
                    Some(client) => match client.full_in(user, (!request).then_some(chat)).await {
                        Ok(info) => (Some(info), "matched"),
                        Err(error) => (None, error.code()),
                    },
                    None => (None, "not_configured"),
                };
                permitted = auth::auto_pass(user, &settings, info.as_ref());
                source = if permitted {
                    "external_condition"
                } else {
                    outcome
                };
                self.db
                    .audit(
                        &scope,
                        user.id,
                        "identity_check",
                        &json!({"result":outcome,"auto_pass":permitted,"event":event_id}),
                    )
                    .await?;
            }
            auth::save_visit_decision(
                &self.db,
                &scope,
                user.id,
                &visit.cycle,
                permitted,
                source,
                at,
            )
            .await?
        };
        // 入群審核 merged into 入群驗證 (09-30): a request that meets no
        // condition is left to the administrators or declined, when the
        // group chose so, instead of a challenge (one already under way goes
        // on).
        if !auto_pass
            && request
            && settings.request_fallback != auth::RequestFallback::Challenge
            && !auth::has_challenge(&self.db, &scope, user.id, &visit.cycle).await?
        {
            let decline = settings.request_fallback == auth::RequestFallback::Decline;
            self.db
                .audit(
                    &scope,
                    user.id,
                    "join_request_fallback",
                    &json!({"decision":if decline {"decline"} else {"keep"},"event":event_id}),
                )
                .await?;
            return Ok(if decline {
                vec![Effect::new(
                    "declineChatJoinRequest",
                    json!({"chat_id":chat,"user_id":user.id}),
                )]
            } else {
                vec![]
            });
        }
        if !auto_pass {
            let info = self.api.call("getChat", json!({"chat_id":chat})).await?;
            let permissions = info
                .get("permissions")
                .cloned()
                .context("無法取得群組權限。");
            // A link to the private chat needs this bot's @name, and the
            // member's private chat within the deployment's scope: without
            // either they answer in the group, in the group's mode (a 驗證碼
            // or 語音 picked among four buttons), on record. WebApp without
            // the deployment's page, and 智慧 without the owners' AI
            // service, are a sum, on record too.
            let (member_language, _) = self.db.preferences(&self.tenant, user.id).await?;
            let info = auth::StartInfo {
                username: self.username.clone(),
                out_of_scope: !self.access.chat(user.id),
                title: title.into(),
                group_language: lang::default_language(),
                member_language,
                webapp: crate::clonerun::webapp_available(&self.tenant),
                smart: settings.mode == auth::Mode::Smart
                    && self.ai.ready(&self.db, &self.tenant).await?,
            };
            let plan = auth::plan(&settings, request, &info);
            if let Some(reason) = plan.fallback
                && !auth::has_challenge(&self.db, &scope, user.id, &visit.cycle).await?
            {
                self.db
                    .audit(
                        &scope,
                        user.id,
                        "verification_mode_fallback",
                        &json!({"from":settings.mode.key(),"to":plan.mode.key(),
                            "place":if plan.private {"private"} else {"group"},"reason":reason,"event":event_id}),
                    )
                    .await?;
            }
            return auth::start_with(
                &self.db,
                &scope,
                user,
                destination,
                request,
                &settings,
                permissions?,
                at,
                &info,
            )
            .await;
        }
        if request {
            let effect = welcome::approve(&scope, user.id, &visit.cycle)?;
            self.db
                .enqueue(
                    &format!("{}:approve:{}:{}", self.tenant, scope.chat, visit.cycle),
                    &scope,
                    "telegram",
                    &serde_json::to_value(effect)?,
                    at,
                )
                .await?;
        } else {
            welcome::ready(&self.db, &scope, user.id, &visit.cycle, at).await?;
        }
        Ok(vec![])
    }
    async fn lottery_message(&self, message: &Message, at: i64) -> Result<()> {
        let Some(user) = &message.from else {
            return Ok(());
        };
        let rows: Vec<(i64, String)> = sqlx::query_as(
            &self
                .db
                .sql("SELECT chat_id,body FROM lotteries WHERE tenant=? AND state='active'"),
        )
        .bind(&self.tenant)
        .fetch_all(&self.db.pool)
        .await?;
        for (chat, body) in rows {
            if !self.access.chat(chat) {
                continue;
            }
            let lottery: lottery::Lottery = serde_json::from_str(&body)?;
            let dice = message
                .extra
                .get("dice")
                .and_then(|v| v.get("value"))
                .and_then(Value::as_i64);
            let valid = (lottery.kind == lottery::Kind::Dice
                && chat == message.chat.id
                && message
                    .extra
                    .get("dice")
                    .is_some_and(|v| v["emoji"] == "🎲")
                && dice == Some(lottery.dice_target)
                && !message.extra.contains_key("forward_origin"))
                || (lottery.kind == lottery::Kind::Report
                    && lottery.report_chat == message.chat.id
                    && message.text() == lottery.report_keyword);
            if !valid {
                continue;
            }
            let scope = self.scope(chat);
            if lottery::check_requirements(&self.db, self.api.as_ref(), &scope, &lottery, user)
                .await
                .is_ok()
            {
                let (joined, _) = lottery::join(
                    &self.db,
                    &scope,
                    &lottery,
                    user.id,
                    &json!({"chat":message.chat.id,"text":message.text(),"dice":dice}),
                    at,
                )
                .await?;
                let settings: lottery::Settings = self.db.settings(&scope, "lottery").await?;
                if joined && settings.delete_entry > 0 {
                    delivery::delete_later(
                        &self.db,
                        &self.scope(message.chat.id),
                        message.message_id,
                        at + settings.delete_entry,
                    )
                    .await?;
                }
            }
        }
        Ok(())
    }
}
/// Whether two rendered pages look the same (text and buttons).
fn same_screen(a: &Effect, b: &Effect) -> bool {
    a.body["text"] == b.body["text"] && a.body["reply_markup"] == b.body["reply_markup"]
}
/// Who lifted a member's ban or mute by hand, when a member update is that:
/// a person (not this bot, nor another: a kick is a ban taken back) other
/// than the member, and the member no longer banned, or no longer muted.
fn manual_release(member: &Value, bot: i64) -> Option<i64> {
    let (actor, old, new) = (
        &member["from"],
        &member["old_chat_member"],
        &member["new_chat_member"],
    );
    let by = actor["id"].as_i64()?;
    if by == bot
        || actor["is_bot"] == true
        || new["user"]["is_bot"] == true
        || new["user"]["id"].as_i64() == Some(by)
    {
        return None;
    }
    let unbanned = old["status"] == "kicked" && new["status"] != "kicked";
    let unmuted = old["status"] == "restricted"
        && old["can_send_messages"] == false
        && (matches!(new["status"].as_str(), Some("member" | "administrator"))
            || (new["status"] == "restricted" && new["can_send_messages"] == true));
    (unbanned || unmuted).then_some(by)
}
pub fn is_member(value: &Value) -> bool {
    matches!(
        value["status"].as_str(),
        Some("creator" | "administrator" | "member")
    ) || (value["status"] == "restricted" && value["is_member"] == true)
}
impl Engine {
    /// The reason under 發言檢查's warning when the member is not in a
    /// required channel (10-03): each such channel's title and link as the
    /// platform tells them (its public address, else the bot's own invite
    /// link there), reused for a few minutes (`chat_overview`). A channel
    /// the platform will not describe is still named as missed, unlinked.
    async fn unsubscribed_reason(&self, missing: &[rules::Missing]) -> Option<rules::Reason> {
        let mut channels = vec![];
        for item in missing {
            let rules::Missing::Channel(channel) = item else {
                continue;
            };
            channels.push(match self.chat_overview(*channel).await {
                Ok((info, _)) => (
                    info["title"].as_str().map(str::to_owned),
                    match info["username"].as_str().filter(|name| !name.is_empty()) {
                        Some(name) => Some(format!("https://t.me/{name}")),
                        None => info["invite_link"].as_str().map(str::to_owned),
                    },
                ),
                Err(_) => (None, None),
            });
        }
        crate::moderation::warnings::unsubscribed(&lang::default_language(), missing, &channels)
    }
}

/// How a member arrived: who added them, if anyone did, and whether they came
/// in as an administrator (see `Engine::trusted_arrival`).
#[derive(Clone, Copy, Default)]
struct Arrival {
    added_by: Option<i64>,
    as_admin: bool,
    /// They asked to join and were approved (the member update says so).
    via_request: bool,
}
