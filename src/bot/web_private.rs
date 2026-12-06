//! 網頁後台「私聊層級」(10-21, 1.1 補五十五, 區 H): what the dashboard's own
//! pages beside the groups ask of the bot — the person's language and time
//! zone, their tags, the bot's 授權名單, who is who (業主與權限), /ai,
//! /broadcast and the catalog of buttons the owners color. The page is
//! another face, not another logic: every change goes through the function
//! the Telegram page uses (`aiservice::apply_field`, `apply_operator_entries`,
//! `broadcast_preview`…), with its checks, its record and its refusals; a
//! change from a page drawn from an older revision is refused ([`Stale`]).
use super::{
    aiservice::{self, AiAccess},
    broadcast::{self, Draft},
    engine::Engine,
    groupcmds, lang, operators, settings, standing, style, ui,
};
use crate::{
    db::now,
    model::{Effect, Message, Scope, User},
    moderation::{ai, aiformat},
};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{LazyLock, Mutex},
};

/// The time zones the bot's own menu offers (私聊「設定時區」), first in the
/// page's list.
pub const COMMON_TIMEZONES: [&str; 6] = [
    "Asia/Taipei",
    "Asia/Tokyo",
    "Asia/Shanghai",
    "UTC",
    "America/New_York",
    "Europe/London",
];
/// How long a listed member's seats, asked of the platform, are shown again
/// without asking (one question a chat, up to 40).
pub const SEATS_SECONDS: i64 = 60;
/// Pages the button catalog draws at most.
const CATALOG_PAGES: usize = 80;

/// A change made from a page drawn from an older revision: the page reloads.
#[derive(Debug, thiserror::Error)]
#[error("內容已經改過，請重新載入這一頁。")]
pub struct Stale;
/// A refusal already in the reader's words.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Said(pub String);
fn said(language: &str, tw: &str, cn: &str, en: &str) -> anyhow::Error {
    Said(lang::choose(language, tw, cn, en).to_owned()).into()
}

/// One change of /ai from the page.
#[derive(Clone, Debug)]
pub enum AiChange {
    /// 總開關.
    Switch(bool),
    /// A field as the Telegram page names it (`base`, `screen`, `review`,
    /// `criteria`, `chat`, `vision`, `climit`, `vlimit`; 1.1 補五十六:
    /// `sby`, `use-<part>`, and a connection's `cname-<id>`, `cbase-<id>`,
    /// `cfmt-<id>`, `cextra-<id>`, `cheaders-<id>`, `cbody-<id>`,
    /// `canswer-<id>`) and its words.
    Field(String, String),
    /// A new key for the first connection (`None`) or connection `id`:
    /// checked and sealed here, never kept or written plain.
    Key(Option<String>, String),
    /// 清除金鑰, of the first connection or connection `id`.
    ClearKey(Option<String>),
    /// 新增連線 of a format.
    AddConnection(String),
    /// 刪除連線.
    RemoveConnection(String),
    /// 授權名單可操作.
    Listed(bool),
}
impl AiChange {
    /// The Telegram page's action for it, which says whose it is
    /// (`AiAccess::owners_only`).
    pub fn action(&self) -> String {
        match self {
            Self::Switch(true) => "on".into(),
            Self::Switch(false) => "off".into(),
            Self::Field(field, _) => field.clone(),
            Self::Key(None, _) => "key".into(),
            Self::Key(Some(id), _) => format!("ckey-{id}"),
            Self::ClearKey(None) => "clearyes".into(),
            Self::ClearKey(Some(id)) => format!("cclryes-{id}"),
            Self::AddConnection(_) => "cadd".into(),
            Self::RemoveConnection(id) => format!("cdelyes-{id}"),
            Self::Listed(true) => "listedon".into(),
            Self::Listed(false) => "listedoff".into(),
        }
    }
}
/// The fields the page may change, as the Telegram page names them.
fn web_field(field: &str) -> bool {
    if matches!(
        field,
        "base" | "screen" | "review" | "criteria" | "chat" | "vision" | "climit" | "vlimit" | "sby"
    ) {
        return true;
    }
    match field.split_once('-') {
        Some(("use", role)) => ai::Role::parse(role).is_some(),
        Some((what, id)) => {
            matches!(
                what,
                "cname" | "cbase" | "cfmt" | "cextra" | "cheaders" | "cbody" | "canswer"
            ) && !id.is_empty()
                && id.len() <= 2
                && id.bytes().all(|b| b.is_ascii_digit())
        }
        None => false,
    }
}

/// One change of the broadcast draft from the page; each part left `None`
/// stays as it is.
#[derive(Clone, Debug, Default)]
pub struct DraftEdit {
    pub paid: Option<bool>,
    pub free: Option<bool>,
    pub inactive: Option<bool>,
    /// 💬 私聊過的人 (1.1 補六十五).
    pub chatted: Option<bool>,
    /// The content as the owner would have sent it (`-` clears it).
    pub content: Option<Message>,
    /// The buttons as typed in Telegram (`-` clears them).
    pub buttons: Option<Message>,
    /// 清除內容: the content and the buttons.
    pub clear: bool,
}

/// Seats asked lately, by bot and member: when, and what the platform said.
type Asked = HashMap<(String, i64), (i64, Value)>;
static SEATS: LazyLock<Mutex<Asked>> = LazyLock::new(Default::default);

/// A person as the page shows them: their number, name and @username as
/// the bot last saw them.
pub fn person_json(id: i64, person: Option<&User>) -> Value {
    let (name, username) = person
        .map(|p| {
            (
                format!("{} {}", p.first_name, p.last_name)
                    .trim()
                    .to_owned(),
                p.username.clone(),
            )
        })
        .unwrap_or_default();
    json!({
        "id": id,
        "name": if name.is_empty() { Value::Null } else { json!(name) },
        "username": if username.is_empty() { Value::Null } else { json!(username) },
    })
}
/// One screen of the button catalog: its page code, its name, `private` or
/// `group`, and the screen as the bot sends it.
struct CatalogScreen {
    id: String,
    title: String,
    group: &'static str,
    effect: Effect,
    /// 設置群組／設置頻道 (10-26): `Some(channels)`; each chat's button is
    /// colored by itself (`style::directory_key`).
    directory: Option<bool>,
}
/// A directory page's buttons as the catalog lists them: each chat by its
/// own key (`dir:<chat>`), never fixed (the colors on them are the owners'
/// choices, drawn in); the other buttons as any page's.
fn directory_keyboard(effect: &Effect) -> Vec<Vec<Value>> {
    let mut plain = effect.clone();
    let mut chats: Vec<Vec<Value>> = vec![];
    if let Some(rows) = plain.body["reply_markup"]["inline_keyboard"].as_array_mut() {
        rows.retain(|row| {
            let Some(chat) = row[0]["callback_data"]
                .as_str()
                .and_then(|data| data.strip_prefix("manage:"))
                .and_then(|id| id.parse::<i64>().ok())
            else {
                return true;
            };
            chats.push(vec![json!({
                "key": style::directory_key(chat),
                "text": row[0]["text"].as_str().unwrap_or(""),
                "fixed": Value::Null,
                "link": false,
            })]);
            false
        });
    }
    chats.extend(keyboard_of(&plain));
    chats
}
/// 按鈕顏色預覽: every callback button made inert (`stylepv`), so that the
/// copy shows the colors and does nothing; links stay links.
fn inert(markup: &mut Value) {
    for button in markup["inline_keyboard"]
        .as_array_mut()
        .into_iter()
        .flatten()
        .filter_map(Value::as_array_mut)
        .flatten()
        .filter_map(Value::as_object_mut)
    {
        if button.contains_key("callback_data") {
            button.insert("callback_data".into(), json!("stylepv"));
        }
    }
}

/// The buttons of a screen the bot sends, as the catalog lists them: each
/// with its key (`style::key_of`), its words, the color its page gave it
/// already (a custom button's own) and whether it is a link.
fn keyboard_of(effect: &Effect) -> Vec<Vec<Value>> {
    effect.body["reply_markup"]["inline_keyboard"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_array)
        .map(|row| {
            row.iter()
                .filter_map(Value::as_object)
                .filter_map(|button| {
                    let key = style::key_of(button)?;
                    Some(json!({
                        "key": key,
                        "text": button.get("text").and_then(Value::as_str).unwrap_or(""),
                        "fixed": button.get("style").and_then(Value::as_str),
                        "link": button.contains_key("url"),
                    }))
                })
                .collect::<Vec<Value>>()
        })
        .filter(|row| !row.is_empty())
        .collect()
}

/// A button's words as the name of the page it opens: without the emoji
/// and state marks before them (`❌`, `⋯`) or the count after them (`（0）`).
fn page_name(words: &str) -> String {
    let words = words
        .trim()
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .trim();
    let words = match words.rfind(['（', '(']) {
        Some(at)
            if words[at..]
                .chars()
                .skip(1)
                .all(|c| c.is_ascii_digit() || matches!(c, '）' | ')')) =>
        {
            words[..at].trim_end()
        }
        _ => words,
    };
    words.to_owned()
}

impl Engine {
    /// The person's language and time zone set from the page: the bot's own
    /// preference (Telegram's too), the part not sent kept as it is.
    pub async fn set_preferences_from_web(
        &self,
        user: i64,
        language: Option<&str>,
        timezone: Option<&str>,
        reader: &str,
    ) -> Result<(String, String)> {
        let (current_language, current_timezone) = self.db.preferences(&self.tenant, user).await?;
        let language = language.unwrap_or(&current_language).trim().to_owned();
        let timezone = timezone.unwrap_or(&current_timezone).trim().to_owned();
        if !matches!(language.as_str(), "zh-TW" | "zh-CN" | "en") {
            return Err(said(
                reader,
                "不支援這個語言。",
                "不支持这个语言。",
                "That language is not supported.",
            ));
        }
        if timezone.parse::<chrono_tz::Tz>().is_err() {
            return Err(said(
                reader,
                "找不到這個時區，請從清單選一個。",
                "找不到这个时区，请从列表选一个。",
                "Unknown time zone; choose one from the list.",
            ));
        }
        self.db
            .set_preferences(&self.tenant, user, &language, &timezone)
            .await?;
        self.db.preferences(&self.tenant, user).await
    }

    /// 我的標籤: the person's tags, each with how many groups carry it and
    /// those of them they may still manage (the others stay tagged, unseen,
    /// as in Telegram).
    pub async fn tags_for_web(&self, user: i64, at: i64) -> Result<Vec<Value>> {
        let all = groupcmds::tags(&self.db, &self.tenant, user).await?;
        let tagged: Vec<(i64, i64)> = sqlx::query_as(&self.db.sql(
            "SELECT tag_id,chat_id FROM group_tag_chats WHERE tenant=? AND user_id=? ORDER BY chat_id",
        ))
        .bind(&self.tenant)
        .bind(user)
        .fetch_all(&self.db.pool)
        .await?;
        let managed: HashMap<i64, String> = if tagged.is_empty() {
            HashMap::new()
        } else {
            self.managed_chats(user, at, false)
                .await?
                .into_iter()
                .map(|(id, title, _)| (id, title))
                .collect()
        };
        Ok(all
            .into_iter()
            .map(|(id, name, count)| {
                let groups: Vec<Value> = tagged
                    .iter()
                    .filter(|(tag, chat)| *tag == id && managed.contains_key(chat))
                    .map(|(_, chat)| json!({"id": chat, "title": managed[chat]}))
                    .collect();
                json!({"id": id, "name": name, "count": count, "groups": groups})
            })
            .collect())
    }

    /// People as the page names them ([`person_json`]), in their order.
    pub async fn people_for_web(&self, ids: &[i64]) -> Vec<Value> {
        let mut people = Vec::with_capacity(ids.len());
        for id in ids {
            let person = self.db.user(&self.tenant, *id).await.ok().flatten();
            people.push(person_json(*id, person.as_ref()));
        }
        people
    }
    /// 授權名單 as the page lists it: each member's number, name and
    /// @username, in the order they were added.
    pub async fn operators_for_web(&self) -> Result<Vec<Value>> {
        let listed = operators::list(&self.db, &self.tenant).await?;
        Ok(self.people_for_web(&listed).await)
    }
    /// Where the bot's chats stand for listed member `user` (their page in
    /// Telegram), asked of the platform at most once a minute (`fresh`
    /// asks now).
    pub async fn operator_seats_for_web(&self, user: i64, fresh: bool) -> Result<Value> {
        let at = now();
        let key = (self.tenant.clone(), user);
        if !fresh
            && let Some((asked, seats)) = SEATS
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&key)
                .cloned()
            && at - asked < SEATS_SECONDS
        {
            return Ok(seats);
        }
        let seats = self.operator_seats(user).await?;
        let list = |chats: &[(i64, String)]| -> Vec<Value> {
            chats
                .iter()
                .map(|(id, title)| json!({"id": id, "title": title}))
                .collect()
        };
        let person = self.db.user(&self.tenant, user).await?;
        let value = json!({
            "person": person_json(user, person.as_ref()),
            "administers": list(&seats.administers),
            "owners_only": list(&seats.owners_only),
            "outside": list(&seats.outside),
            "unknown": list(&seats.unknown),
            "more": seats.more,
            "none": seats.is_empty(),
            "asked_at": at,
        });
        let mut cache = SEATS.lock().unwrap_or_else(|p| p.into_inner());
        cache.retain(|_, (asked, _)| at - *asked < SEATS_SECONDS);
        cache.insert(key, (at, value.clone()));
        Ok(value)
    }
    /// The list edited from the page: entries as typed in Telegram (`@name`
    /// or an id adds, a leading `-` removes), the owners' alone, asked now.
    /// What they did, the people named.
    pub async fn edit_operators_from_web(
        &self,
        actor: i64,
        entries: &[String],
        at: i64,
    ) -> Result<Value> {
        let _guard = self.gate.read().await;
        operators::require_owner(self, actor).await?;
        if entries.len() > operators::MAX_LIST_LINES {
            bail!("一次最多處理 100 個。");
        }
        let applied = self.apply_operator_entries(actor, entries, at).await?;
        self.forget_operator_input(actor, at).await?;
        Ok(json!({
            "added": self.people_for_web(&applied.added).await,
            "removed": self.people_for_web(&applied.removed).await,
            "unknown": applied.unknown,
            "full": applied.full,
        }))
    }
    /// One member taken off the list from the page; false when not listed.
    pub async fn remove_operator_from_web(&self, actor: i64, user: i64, at: i64) -> Result<bool> {
        let _guard = self.gate.read().await;
        operators::require_owner(self, actor).await?;
        let removed = self.remove_operator(actor, user).await?;
        self.forget_operator_input(actor, at).await?;
        Ok(removed)
    }
    /// The list's typed input still awaited in Telegram, let go: the list
    /// changed under it.
    async fn forget_operator_input(&self, actor: i64, at: i64) -> Result<()> {
        if let Some(session) = settings::session(&self.db, &self.tenant, actor, at).await?
            && session.module == operators::SESSION
        {
            settings::cancel(&self.db, &self.tenant, actor).await?;
        }
        Ok(())
    }

    /// 業主與權限 (read-only; the owners' and the engineers'): who the bot's
    /// owners are, who 原委者 are (on the deployment's own bot), its 授權名單,
    /// and what the viewer may use in the private chat. Engineers are named
    /// nowhere (`standing`).
    pub async fn standing_for_web(&self, viewer: i64) -> Result<Value> {
        let clone = self.db.clone_buyer(&self.tenant).await?.is_some();
        let owners = standing::owners(&self.db, &self.tenant).await?;
        let owner_list = self.people_for_web(&owners).await;
        // 原委者 are the deployment's: a clone's buyer is not told who.
        let principals = if clone {
            Value::Null
        } else {
            let list = standing::principals();
            json!({
                "same_as_owners": list == standing::main_owners(),
                "people": self.people_for_web(&list).await,
            })
        };
        let operators = self.operators_for_web().await?;
        let groups: i64 = sqlx::query_scalar(
            &self
                .db
                .sql("SELECT COUNT(*) FROM chats WHERE tenant=? AND active=1"),
        )
        .bind(&self.tenant)
        .fetch_one(&self.db.pool)
        .await?;
        let commands = standing::private_commands(&self.db, &self.tenant, viewer).await?;
        Ok(json!({
            "clone": clone,
            "nobody_owns": owners.is_empty(),
            "owners": owner_list,
            "principals": principals,
            "operators": operators,
            "operators_max": operators::MAX_OPERATORS,
            "groups": groups,
            "me": {
                "owner": owners.contains(&viewer),
                "principal": standing::is_principal(viewer),
                "listed": operators::listed(&self.db, &self.tenant, viewer).await?,
                "commands": commands,
            },
        }))
    }

    /// /ai as the page shows it to `access`: the switch, the models and
    /// limits, the day's use; the address, the key's last four and the
    /// owners' switch only to the owners. Never the key.
    pub async fn ai_for_web(&self, access: AiAccess) -> Result<Value> {
        let (config, revision) = ai::service_config(&self.db, &self.tenant).await?;
        let full = access == AiAccess::Full;
        let at = now();
        let chat_used = crate::engagement::aichat::used(&self.db, &self.tenant, at).await?;
        let looked = crate::moderation::nsfw::owner_today(&self.db, &self.tenant, at).await?;
        let reviewed = ai::today(&self.db, &self.tenant, None, at).await?;
        Ok(json!({
            "revision": revision,
            "access": if full { "full" } else { "listed" },
            "enabled": config.enabled,
            "ready": config.ready(),
            "filled": config.filled(),
            "base": full.then_some(config.base.as_str()),
            "base_set": !config.base.is_empty(),
            "key_set": !config.key.is_empty(),
            "key_hint": (full && !config.key.is_empty()).then_some(config.key_hint.as_str()),
            "can_seal": self.ai.can_seal(),
            "screen_model": config.screen_model,
            "review_models": ai::model_list(&config.review_models),
            "criteria": config.criteria,
            "chat_model": config.chat_model,
            "chat_daily_limit": config.chat_daily_limit,
            "vision_model": config.vision_model,
            "vision_daily_limit": config.vision_daily_limit,
            "listed_access": full.then_some(config.listed_access),
            "max_daily_limit": ai::MAX_DAILY_LIMIT,
            // 多組連線 (1.1 補五十六): each connection, its address, template
            // and the key's last four the owners' only; never a key.
            "connections": config
                .links()
                .iter()
                .map(|c| {
                    json!({
                        "id": c.id,
                        "name": c.name,
                        "label": c.label(),
                        "format": c.format().name(),
                        "base": full.then_some(c.base.as_str()),
                        "base_set": !c.base.is_empty(),
                        "key_set": !c.key.is_empty(),
                        "key_hint": (full && !c.key.is_empty()).then_some(c.key_hint.as_str()),
                        "key_needed": c.format() != aiformat::Format::Custom
                            || aiformat::uses_key(&c.base, &c.headers),
                        "extra": full.then_some(c.extra.as_str()),
                        "headers": full.then_some(c.headers.as_str()),
                        "body": full.then_some(c.body.as_str()),
                        "answer": full.then_some(c.answer.as_str()),
                        "usable": c.usable(),
                        "used_by": config.used_by(&c.id).iter().map(|r| r.name()).collect::<Vec<_>>(),
                    })
                })
                .collect::<Vec<_>>(),
            "routes": ai::Role::ALL
                .iter()
                .map(|role| (role.name().to_owned(), json!(config.conn_of(*role).map(|c| c.id))))
                .collect::<serde_json::Map<String, Value>>(),
            "screens_by_chat": config.screens_by_chat(),
            "max_connections": ai::MAX_CONNECTIONS,
            "usage": {
                "chat_used": chat_used,
                "vision_today": looked,
                "reviewed": reviewed.reviewed,
                "removed": reviewed.removed,
            },
        }))
    }
    /// One change of /ai from the page, as the Telegram page makes it: the
    /// owners' parts refused to a listed member, the revision the page was
    /// drawn from checked, the same record (`ai_service_*`). The key is
    /// checked and sealed here and goes nowhere else.
    /// A new connection's id when one was added.
    pub async fn change_ai_from_web(
        &self,
        actor: i64,
        revision: i64,
        change: &AiChange,
        language: &str,
    ) -> Result<Option<String>> {
        let _guard = self.gate.read().await;
        let Some(access) = self.ai_access(actor).await? else {
            bail!("此指令只限業主使用。");
        };
        let action = change.action();
        if access != AiAccess::Full && AiAccess::owners_only(&action) {
            bail!("這一項只有業主可以操作。");
        }
        let mut added = None;
        let (mut config, current) = ai::service_config(&self.db, &self.tenant).await?;
        if current != revision {
            return Err(Stale.into());
        }
        let record = match change {
            AiChange::Switch(true) => {
                if !config.filled() {
                    return Err(said(
                        language,
                        "請先填入服務位址與金鑰，才能開啟總開關。",
                        "请先填入服务地址与密钥，才能开启总开关。",
                        "Fill in the address and key before switching on.",
                    ));
                }
                config.enabled = true;
                "ai_service_on"
            }
            AiChange::Switch(false) => {
                config.enabled = false;
                "ai_service_off"
            }
            AiChange::Field(field, text) => {
                if !web_field(field) {
                    bail!("無效輸入狀態。");
                }
                aiservice::apply_field(&mut config, field, text)?;
                "ai_service_changed"
            }
            AiChange::AddConnection(format) => {
                added = Some(aiservice::add_connection(&mut config, format)?);
                "ai_service_changed"
            }
            AiChange::RemoveConnection(id) => {
                aiservice::remove_connection(&mut config, id)?;
                "ai_service_changed"
            }
            AiChange::Key(connection, key) => {
                if !self.ai.can_seal() {
                    return Err(said(
                        language,
                        "主機缺少 ENCRYPTION_KEY，無法安全保存金鑰；請管理主機的人補上後再填。",
                        "主机缺少 ENCRYPTION_KEY，无法安全保存密钥；请管理主机的人补上后再填。",
                        "The host has no ENCRYPTION_KEY, so no key can be kept safely; ask whoever runs the host to add it.",
                    ));
                }
                let key = key.trim();
                if !aiservice::valid_key(key) {
                    return Err(said(
                        language,
                        "金鑰格式不對（要 8 到 512 個英數符號、不能有空白），沒有保存。",
                        "密钥格式不对（要 8 到 512 个英数符号、不能有空白），没有保存。",
                        "That does not look like a key (8 to 512 characters, no spaces); nothing was saved.",
                    ));
                }
                match connection {
                    Some(id) => self.seal_key_for(&mut config, id, key)?,
                    None => self.seal_key(&mut config, key)?,
                }
                "ai_service_key_set"
            }
            AiChange::ClearKey(connection) => {
                let id = match connection {
                    Some(id) => Some(id.clone()),
                    None => config.links().first().map(|c| c.id.clone()),
                };
                if let Some(id) = id {
                    aiservice::clear_connection_key(&mut config, &id)?;
                }
                // The first connection's key, as before: AI off for good.
                if connection.is_none() {
                    config.enabled = false;
                }
                "ai_service_key_cleared"
            }
            AiChange::Listed(on) => {
                config.listed_access = *on;
                if *on {
                    "ai_service_listed_on"
                } else {
                    "ai_service_listed_off"
                }
            }
        };
        self.save_ai_service(actor, &config, record).await?;
        // An input of /ai still awaited in Telegram would meet a newer
        // revision: let it go, as the Telegram page does on every click.
        let at = now();
        if let Some(session) = settings::session(&self.db, &self.tenant, actor, at).await?
            && session.module == "ais_ui"
        {
            settings::cancel(&self.db, &self.tenant, actor).await?;
        }
        Ok(added)
    }
    /// 測試連線 from the page: each model asked now (about 20 seconds, and
    /// the service's quota spent), on record as in Telegram; each model's
    /// answer or why it gave none, in the reader's words.
    pub async fn probe_from_web(&self, actor: i64, language: &str) -> Result<Vec<Value>> {
        if self.ai_access(actor).await?.is_none() {
            bail!("此指令只限業主使用。");
        }
        let (config, _) = ai::service_config(&self.db, &self.tenant).await?;
        if !config.filled() {
            bail!("請先填入服務位址與金鑰。");
        }
        let results = self.ai.probe(&self.db, &self.tenant).await?;
        self.audit_probe(actor, &results).await?;
        Ok(results
            .iter()
            .map(|probed| {
                let (kind, model) = match &probed.probe {
                    ai::Probe::Screen => ("screen", probed.model.clone()),
                    ai::Probe::Review(_) => ("review", probed.model.clone()),
                    ai::Probe::Chat => ("chat", probed.model.clone()),
                    ai::Probe::Vision => ("vision", probed.model.clone()),
                };
                json!({
                    "kind": kind,
                    "model": model,
                    "connection": probed.connection,
                    "ok": probed.outcome.is_ok(),
                    "seconds": (probed.seconds * 10.0).round() / 10.0,
                    "reason": probed
                        .outcome
                        .err()
                        .map(|error| aiservice::failure_reason(language, &error)),
                })
            })
            .collect())
    }

    /// /broadcast as the page shows it: the draft (its revision, audience,
    /// content and buttons), how many each audience reaches, today's use of
    /// the daily limit and the batches on record, newest first.
    pub async fn broadcast_for_web(&self, user: i64, at: i64) -> Result<Value> {
        let place = broadcast::draft_scope(&self.tenant, user);
        let (draft, revision): (Draft, i64) =
            self.db.settings_snapshot(&place, broadcast::DRAFT).await?;
        let counted = Draft {
            paid: true,
            free: true,
            chatted: true,
            ..draft.clone()
        };
        let each = broadcast::audience(&self.db, &self.tenant, &counted, user).await?;
        let chosen = broadcast::audience(&self.db, &self.tenant, &draft, user).await?;
        let clone = self.db.clone_buyer(&self.tenant).await?.is_some();
        let record = broadcast::record(&self.db, &self.tenant).await?;
        let content = draft.content.as_ref().map(|content| {
            json!({
                "text": content.text,
                "entities": content.entities,
                "media": content.media_kind.as_ref().filter(|_| content.file_id.is_some()).map(|kind| json!({
                    "kind": kind,
                    "url": "/api/p/private/broadcast/media",
                })),
            })
        });
        let mut batches = record.batches.clone();
        batches.reverse();
        Ok(json!({
            "revision": revision,
            "paid": draft.paid,
            "free": draft.free,
            "inactive": draft.inactive,
            "chatted": draft.chatted,
            "content": content,
            "buttons": draft.buttons,
            "previewed_at": draft.previewed_at,
            "clone": clone,
            "counts": {
                "paid": each.paid.len(),
                "free": each.free.len(),
                "chatted": each.chatted.len(),
                "all": chosen.all.len(),
                "unreachable": chosen.unreachable,
            },
            "daily_limit": broadcast::daily_limit(),
            "today": record.sent_today(at),
            "confirm_seconds": broadcast::CONFIRM_SECONDS,
            "batches": batches,
        }))
    }
    /// The broadcast draft's file, for the page's preview (the owner's own).
    pub async fn broadcast_file(&self, user: i64) -> Result<Option<String>> {
        let place = broadcast::draft_scope(&self.tenant, user);
        let draft: Draft = self.db.settings(&place, broadcast::DRAFT).await?;
        Ok(draft.content.and_then(|c| c.file_id))
    }
    /// The draft changed from the page, as the Telegram page changes it:
    /// the bot's own reading of the content and the buttons, the preview to
    /// make again.
    pub async fn change_broadcast_from_web(
        &self,
        user: i64,
        revision: i64,
        edit: &DraftEdit,
    ) -> Result<()> {
        let _guard = self.gate.read().await;
        self.broadcast_allowed(user).await?;
        let place = broadcast::draft_scope(&self.tenant, user);
        let (mut draft, current): (Draft, i64) =
            self.db.settings_snapshot(&place, broadcast::DRAFT).await?;
        if current != revision {
            return Err(Stale.into());
        }
        if let Some(paid) = edit.paid {
            draft.paid = paid;
        }
        if let Some(free) = edit.free {
            draft.free = free;
        }
        if let Some(inactive) = edit.inactive {
            draft.inactive = inactive;
        }
        if let Some(chatted) = edit.chatted {
            draft.chatted = chatted;
        }
        if edit.clear {
            draft.content = None;
            draft.buttons.clear();
        }
        if let Some(message) = &edit.content {
            draft.content = broadcast::content_of(message)?;
        }
        if let Some(message) = &edit.buttons {
            draft.buttons = crate::content::message::parse_buttons_message(message)?;
        }
        draft.previewed_at = 0;
        self.db
            .put_settings(&place, broadcast::DRAFT, &draft)
            .await?;
        self.forget_broadcast_input(user).await
    }
    /// 預覽 from the page: the Telegram page's checks, and the minute to
    /// confirm in from now; with `to_telegram` the message as it goes out is
    /// queued into the owner's own chat too, as the Telegram page shows it.
    /// Who it reaches and how long it takes.
    pub async fn preview_broadcast_from_web(
        &self,
        user: i64,
        revision: i64,
        to_telegram: bool,
        language: &str,
        at: i64,
    ) -> Result<Value> {
        let _guard = self.gate.read().await;
        self.broadcast_allowed(user).await?;
        let place = broadcast::draft_scope(&self.tenant, user);
        let (mut draft, current): (Draft, i64) =
            self.db.settings_snapshot(&place, broadcast::DRAFT).await?;
        if current != revision {
            return Err(Stale.into());
        }
        // Today's broadcasts used up: said with the numbers, in the reader's
        // words (the bot's own refusal comes after, should it change).
        let limit = broadcast::daily_limit();
        let sent = broadcast::record(&self.db, &self.tenant)
            .await?
            .sent_today(at);
        if limit > 0 && sent >= limit {
            return Err(Said(
                lang::choose(
                    language,
                    "今天已經發過 {n} 次（每天最多 {limit} 次），明天再發。",
                    "今天已经发过 {n} 次（每天最多 {limit} 次），明天再发。",
                    "Already sent {n} today (at most {limit} a day); send tomorrow.",
                )
                .replace("{n}", &sent.to_string())
                .replace("{limit}", &limit.to_string()),
            )
            .into());
        }
        let (preview, audience, fresh) = self.broadcast_preview(user, &mut draft, at).await?;
        if to_telegram {
            self.db
                .enqueue(
                    &format!(
                        "{}:web:bcpreview:{}",
                        self.tenant,
                        uuid::Uuid::new_v4().simple()
                    ),
                    &self.scope(user),
                    "telegram",
                    &serde_json::to_value(preview)?,
                    at,
                )
                .await?;
        }
        self.forget_broadcast_input(user).await?;
        Ok(json!({
            "revision": fresh,
            "recipients": audience.all.len(),
            "paid": audience.paid.len(),
            "free": audience.free.len(),
            "chatted": audience.chatted.len(),
            "unreachable": audience.unreachable,
            "duration": broadcast::duration_text(language, audience.all.len()),
            "confirm_seconds": broadcast::CONFIRM_SECONDS,
            "expires_at": at + broadcast::CONFIRM_SECONDS,
            "queued_preview": to_telegram,
        }))
    }
    /// 確認發送 from the page, within a minute of its preview: the batch
    /// queued as the Telegram page queues it.
    pub async fn send_broadcast_from_web(
        &self,
        user: i64,
        revision: i64,
        at: i64,
    ) -> Result<broadcast::Batch> {
        let _guard = self.gate.read().await;
        self.broadcast_allowed(user).await?;
        let place = broadcast::draft_scope(&self.tenant, user);
        let (mut draft, current): (Draft, i64) =
            self.db.settings_snapshot(&place, broadcast::DRAFT).await?;
        if current != revision {
            return Err(Stale.into());
        }
        let batch = self.broadcast_confirmed(user, &mut draft, at).await?;
        self.forget_broadcast_input(user).await?;
        Ok(batch)
    }
    /// The broadcast's typed input still awaited in Telegram, let go: the
    /// draft changed under it.
    async fn forget_broadcast_input(&self, user: i64) -> Result<()> {
        if let Some(session) = settings::session(&self.db, &self.tenant, user, now()).await?
            && session.module == broadcast::SESSION
        {
            settings::cancel(&self.db, &self.tenant, user).await?;
        }
        Ok(())
    }

    /// 按鈕目錄 (the owners' button colors): the buttons of the bot's own
    /// screens, drawn as the bot draws them for `actor` — the private home,
    /// /ai, /broadcast and 授權名單, and with `chat` that group's panel and
    /// every page it leads to (`m:` links, one level of sub-pages) — each
    /// button with the key its color is kept under, page by page.
    pub async fn button_catalog(
        &self,
        actor: i64,
        chat: Option<i64>,
        language: &str,
        at: i64,
    ) -> Result<Vec<Value>> {
        Ok(self
            .catalog_screens(actor, chat, language, at)
            .await?
            .into_iter()
            .map(|screen| match screen.directory {
                None => json!({
                    "id": screen.id,
                    "title": screen.title,
                    "group": screen.group,
                    "rows": keyboard_of(&screen.effect),
                }),
                Some(channels) => json!({
                    "id": screen.id,
                    "title": screen.title,
                    "group": screen.group,
                    "rows": directory_keyboard(&screen.effect),
                    "list_key": if channels { style::DIR_CHANNELS } else { style::DIR_GROUPS },
                }),
            })
            .collect())
    }
    /// The screens of `button_catalog`, as the bot sends them: those with
    /// buttons, up to `CATALOG_PAGES`.
    async fn catalog_screens(
        &self,
        actor: i64,
        chat: Option<i64>,
        language: &str,
        at: i64,
    ) -> Result<Vec<CatalogScreen>> {
        let mut pages: Vec<CatalogScreen> = vec![];
        fn add(
            pages: &mut Vec<CatalogScreen>,
            id: String,
            title: String,
            group: &'static str,
            effect: &Effect,
        ) {
            if !keyboard_of(effect).is_empty() {
                pages.push(CatalogScreen {
                    id,
                    title,
                    group,
                    effect: effect.clone(),
                    directory: None,
                });
            }
        }
        let tr = |tw: &'static str, cn: &'static str, en: &'static str| {
            lang::choose(language, tw, cn, en).to_owned()
        };
        add(
            &mut pages,
            "home".into(),
            tr("首頁", "首页", "Home"),
            "private",
            &self.home(actor, actor, language).await?,
        );
        if let Some(access) = self.ai_access(actor).await? {
            add(
                &mut pages,
                "ai".into(),
                tr("AI 服務", "AI 服务", "AI service"),
                "private",
                &self.ai_service_page(actor, language, access, None).await?,
            );
        }
        if self.owned_by(actor).await? {
            add(
                &mut pages,
                "broadcast".into(),
                tr("廣播", "广播", "Broadcast"),
                "private",
                &self.broadcast_page(actor, language, at).await?,
            );
            add(
                &mut pages,
                "operators".into(),
                tr("授權名單", "授权名单", "Authorized list"),
                "private",
                &self.operators_page(0, actor, actor, language, None).await?,
            );
        }
        // 群組清單、頻道清單 (10-26): every chat on one page, with the page
        // buttons the real list shows past ten.
        for (channels, id, title) in [
            (false, "groups", tr("群組清單", "群组列表", "Group list")),
            (true, "channels", tr("頻道清單", "频道列表", "Channel list")),
        ] {
            let mut effect = self
                .chat_directory(actor, actor, channels, 0, 1000, language, at)
                .await?;
            let list = if channels { "channels" } else { "groups" };
            if let Some(rows) = effect.body["reply_markup"]["inline_keyboard"].as_array_mut() {
                let after = rows
                    .iter()
                    .position(|row| {
                        !row[0]["callback_data"]
                            .as_str()
                            .is_some_and(|data| data.starts_with("manage:"))
                    })
                    .unwrap_or(rows.len());
                rows.insert(
                    after,
                    json!([
                        ui::button(tr("上一頁", "上一页", "Previous"), format!("{list}:0:nav")),
                        ui::button(tr("下一頁", "下一页", "Next"), format!("{list}:1:nav")),
                    ]),
                );
            }
            pages.push(CatalogScreen {
                id: id.into(),
                title,
                group: "private",
                effect,
                directory: Some(channels),
            });
        }
        let Some(chat) = chat else {
            return Ok(pages);
        };
        self.require_manage_view(chat, actor, at).await?;
        let scope = self.scope(chat);
        let panel = self.manage_panel(chat, actor, language).await?;
        let channel = self.chat_overview(chat).await?.0["type"] == "channel";
        add(
            &mut pages,
            "manage".into(),
            ui::text(language, if channel { "channel" } else { "details" }),
            "group",
            &panel,
        );
        // The pages the panel leads to, then theirs one level down.
        let module_title = |key: &str| {
            let name = ui::module_name(language, key);
            if name != "…" {
                return name;
            }
            // Pages the panel names by its own words (關鍵詞回覆, 控制權限).
            let words = ui::text(language, if key == "access" { "permissions" } else { key });
            if words != "…" {
                return words;
            }
            settings::module(key)
                .map(|m| lang::localize(language, m.label))
                .unwrap_or_else(|_| key.to_owned())
        };
        let prefix = format!("m:{chat}:");
        let mut seen: HashSet<(String, Option<String>)> = HashSet::new();
        let mut queue: Vec<(String, Option<String>, String, usize)> = vec![];
        let links =
            |effect: &Effect, depth: usize| -> Vec<(String, Option<String>, String, usize)> {
                let mut found = vec![];
                for button in effect.body["reply_markup"]["inline_keyboard"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_array)
                    .flatten()
                {
                    let data = button["callback_data"].as_str().unwrap_or("");
                    let words = button["text"].as_str().unwrap_or("").to_owned();
                    if let Some(rest) = data.strip_prefix(&prefix) {
                        let mut parts = rest.splitn(2, ':');
                        let key = parts.next().unwrap_or("").to_owned();
                        let sub = parts.next().map(str::to_owned);
                        if !key.is_empty() {
                            found.push((key, sub, words, depth));
                        }
                    } else if !channel && data == format!("perm:{chat}") {
                        found.push(("access".into(), None, words, depth));
                    }
                }
                found
            };
        queue.extend(links(&panel, 1));
        let mut index = 0;
        while index < queue.len() && pages.len() < CATALOG_PAGES {
            let (key, sub, words, depth) = queue[index].clone();
            index += 1;
            if !seen.insert((key.clone(), sub.clone())) {
                continue;
            }
            let Ok(page) =
                settings::panel_in_sub(&self.db, &scope, &key, sub.as_deref(), actor, language)
                    .await
            else {
                continue;
            };
            let title = match sub.as_deref() {
                None => module_title(&key),
                // Its button shows the notice's time, not its name.
                Some("notice") => format!(
                    "{} · {}",
                    module_title(&key),
                    tr("刪除提醒", "删除提醒", "Deletion notice")
                ),
                Some(_) => format!("{} · {}", module_title(&key), page_name(&words)),
            };
            let id = match &sub {
                None => format!("m:{key}"),
                Some(sub) => format!("m:{key}:{sub}"),
            };
            if depth < 2 {
                queue.extend(links(&page, depth + 1));
            }
            add(&mut pages, id, title, "group", &page);
        }
        Ok(pages)
    }
    /// 按鈕顏色預覽 (10-26, the owner: a color chosen on the page seemed not
    /// to reach the bot): one catalog page sent to the owner's own private
    /// chat now, painted with the colors as they stand, its buttons inert.
    /// What Telegram sent back says how many buttons kept a color, so the
    /// page can tell a color the bot never sent from one Telegram did not
    /// show; both counts go on record.
    pub async fn button_preview(
        &self,
        actor: i64,
        chat: Option<i64>,
        page: &str,
        language: &str,
        at: i64,
    ) -> Result<Value> {
        let Some(screen) = self
            .catalog_screens(actor, chat, language, at)
            .await?
            .into_iter()
            .find(|screen| screen.id == page)
        else {
            return Err(said(
                language,
                "找不到這一頁的按鈕，請重新整理。",
                "找不到这一页的按钮，请刷新。",
                "That page's buttons were not found; reload.",
            ));
        };
        let mut body = json!({
            "chat_id": actor,
            "text": format!(
                "🎨 {}：{}\n{}",
                lang::choose(language, "按鈕顏色預覽", "按钮颜色预览", "Button color preview"),
                screen.title,
                lang::choose(
                    language,
                    "按鈕是目前的顏色設定；這是預覽，按了不會動作。",
                    "按钮是目前的颜色设置；这是预览，按了不会动作。",
                    "The buttons wear the colors as they stand; a preview, they do nothing.",
                ),
            ),
            "reply_markup": screen.effect.body["reply_markup"].clone(),
            "link_preview_options": {"is_disabled": true},
        });
        // Painted here as every request is when it leaves, then made inert:
        // an inert button's key is no longer its own.
        style::paint_for(self.bot_id, &mut body);
        let (buttons, colored) = style::count(&body);
        inert(&mut body["reply_markup"]);
        body[style::PAINTED] = json!(true);
        let sent = self.api.call("sendMessage", body).await.map_err(|_| {
            said(
                language,
                "Telegram 沒有收下預覽，請先私聊機器人按 /start 再試。",
                "Telegram 没有收下预览，请先私聊机器人按 /start 再试。",
                "Telegram did not take the preview; send /start to the bot in private, then try again.",
            )
        })?;
        // Telegram returns the message with the buttons it kept.
        let kept = sent
            .get("reply_markup")
            .is_some()
            .then(|| style::count(&sent).1);
        tracing::info!(user = actor, page, buttons, colored, kept = ?kept, "button color preview sent");
        self.db
            .audit(
                &Scope {
                    tenant: self.tenant.clone(),
                    chat: 0,
                },
                actor,
                "button_style_preview",
                &json!({"page": page, "chat": chat, "buttons": buttons, "colored": colored, "kept": kept, "source": "web"}),
            )
            .await?;
        Ok(json!({"buttons": buttons, "colored": colored, "kept": kept}))
    }
}
