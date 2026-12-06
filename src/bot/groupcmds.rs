//! Batch three of the features approved 09-26, after the reference screenshots:
//! 群組命令 (01.13.52: which commands the group's command menu shows, and an
//! alias word per command), 導入配置 (01.15.01: copy another group's settings)
//! and 群組標籤 (01.14.50: an administrator's own labels for sorting groups).
use super::{
    engine::Engine,
    lang::{self, escape_html},
    permission::{self, Permission},
    settings, ui,
};
use crate::{
    db::Database,
    model::{Callback, Effect, Message, Scope},
    moderation::ai,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Settings module of 群組命令.
pub const MODULE: &str = "commands";
/// The group commands in menu order: (command, (繁, 简, English)
/// description, whether it takes an alias).
pub const COMMANDS: [(&str, (&str, &str, &str), bool); 18] = [
    ("start", ("開始使用", "开始使用", "Start"), false),
    ("help", ("指令說明", "指令说明", "Help"), false),
    (
        "points_rank",
        ("積分排名", "积分排名", "Points ranking"),
        false,
    ),
    ("points", ("查積分", "查积分", "My points"), false),
    // The reference bot's check-in command (09-29 R63).
    ("sign", ("簽到", "签到", "Check in"), false),
    (
        "stats",
        ("今日發言排名", "今日发言排名", "Today's top talkers"),
        true,
    ),
    ("stat", ("我的統計", "我的统计", "My numbers"), true),
    (
        "stat_week",
        ("7日發言排名", "7日发言排名", "7-day top talkers"),
        true,
    ),
    ("ban", ("封禁", "封禁", "Ban"), true),
    ("mute", ("禁言", "禁言", "Mute"), true),
    ("kick", ("踢出", "踢出", "Kick"), true),
    ("unmute", ("解除禁言", "解除禁言", "Unmute"), true),
    ("unban", ("解封", "解封", "Unban"), true),
    ("info", ("成員資訊", "成员信息", "Member info"), true),
    (
        "link",
        ("專屬邀請連結", "专属邀请链接", "My invite link"),
        true,
    ),
    (
        "invite_rank",
        ("邀請排名", "邀请排名", "Top inviters"),
        true,
    ),
    // 09-30: the lotteries under way, 邀請抽獎 with its standing so far.
    (
        "lottery",
        ("抽獎狀態", "抽奖状态", "Lotteries under way"),
        true,
    ),
    ("reaction", ("反應測試", "反应测试", "Reaction test"), true),
];
/// The group commands only whoever may operate the bot uses: left out of
/// the menu ordinary members see (10-01).
pub(crate) const MANAGEMENT: [&str; 7] = [
    "ban", "mute", "kick", "unmute", "unban", "lottery", "reaction",
];
/// Management commands outside [`COMMANDS`] (they take no alias and the
/// group's own menu never listed them), for the administrators' menu.
const MANAGEMENT_EXTRA: [(&str, (&str, &str, &str)); 4] = [
    ("manage", ("管理面板", "管理面板", "Management panel")),
    ("bind", ("綁定本群", "绑定本群", "Bind this group")),
    (
        "addadmin",
        ("加入授權名單", "加入授权名单", "Add to the authorized list"),
    ),
    (
        "deladmin",
        (
            "移出授權名單",
            "移出授权名单",
            "Remove from the authorized list",
        ),
    ),
];
/// The private chat's menu (10-01, the 業主: 「加一下启动命令」).
const PRIVATE: [(&str, (&str, &str, &str)); 5] = [
    ("start", ("開始使用", "开始使用", "Start")),
    ("manage", ("管理面板", "管理面板", "Management panel")),
    ("help", ("指令說明", "指令说明", "Help")),
    ("id", ("查看編號", "查看编号", "My ID")),
    ("cancel", ("取消輸入", "取消输入", "Cancel input")),
];
fn entry(language: &str, command: &str, names: (&str, &str, &str)) -> Value {
    json!({"command":command,"description":lang::choose(language, names.0, names.1, names.2)})
}
/// The private chat's menu in `language`.
pub fn private_menu(language: &str) -> Vec<Value> {
    PRIVATE
        .iter()
        .map(|(command, names)| entry(language, command, *names))
        .collect()
}
/// A group's default menu in `language`: what members use, and for the
/// administrators the management commands after them.
fn group_menu(language: &str, administrators: bool) -> Vec<Value> {
    let mut menu: Vec<Value> = COMMANDS
        .iter()
        .filter(|(command, _, _)| administrators || !MANAGEMENT.contains(command))
        .map(|(command, names, _)| entry(language, command, *names))
        .collect();
    if administrators {
        menu.extend(
            MANAGEMENT_EXTRA
                .iter()
                .map(|(command, names)| entry(language, command, *names)),
        );
    }
    menu
}
/// The menus a `/` brings up by kind of chat (10-01): private chats, groups,
/// and the groups' administrators, in the bot's default language and in
/// English for the people whose Telegram is in English (the platform tells
/// languages apart by two letters, so 繁體 and 简体 share one menu). A
/// group's own published menu (群組命令) and an owner's private one (/ads)
/// still come first. Best effort at start-up.
pub async fn register_default_commands(engine: &Engine) {
    let default = lang::default_language();
    for (language, code) in [(default.as_str(), None), ("en", Some("en"))] {
        for (kind, commands) in [
            ("all_private_chats", private_menu(language)),
            ("all_group_chats", group_menu(language, false)),
            ("all_chat_administrators", group_menu(language, true)),
        ] {
            let mut body = json!({"commands":commands,"scope":{"type":kind}});
            if let Some(code) = code {
                body["language_code"] = json!(code);
            }
            if let Err(error) = engine.api.call("setMyCommands", body).await {
                tracing::warn!(error = %error, kind, "default command menu not registered");
            }
        }
    }
}
/// Longest alias, in characters.
pub const MAX_ALIAS: usize = 16;
/// Tags an administrator may keep, and the longest name.
pub const MAX_TAGS: i64 = 20;
pub const MAX_TAG: usize = 16;
/// Settings that 導入配置 leaves alone: the group's live state, who may control
/// the bot, the old scheduled-post settings (scheduled posts are copied from
/// the 定時消息 page, 套用到其他群組 of the batch tools, 09-28) and the
/// group's own command menu, published per group.
pub const NOT_IMPORTED: [&str; 4] = ["group_state", "permission", "announcements", MODULE];
/// Fields 導入配置 keeps from the target group, whatever the source says: the
/// cleanup whitelist and its words and the door settings (who may open it and
/// its open word, which only the group's owner may change, and the close
/// word: the two words are checked as a pair, so one never comes without the
/// other), and the link lockdown's open door (a state, not a setting). A
/// target without them gets the defaults (09-28, R53/R57; the door settings
/// with 處置修正).
pub const KEPT_FIELDS: [(&str, &[&str]); 3] = [
    // …and which rules the list passes its members by (10-10): they say
    // what the group's own list means.
    (
        "cleanup",
        &[
            "whitelist",
            "whitelist_word",
            "unwhitelist_word",
            "exempt_cleanup",
            "exempt_reactions",
            "exempt_closed",
            "exempt_words",
            "exempt_spam",
            "exempt_speak",
            "exempt_nsfw",
            "exempt_ai",
        ],
    ),
    (
        "linkblock",
        &["open_until", "door_who", "open_word", "close_word"],
    ),
    // 名片呼叫名單 (1.1), the 普通 list (09-30) and its titles (10-03) are
    // each group's own, as its 尊贵 list and titles are.
    (
        "card",
        &["trigger_users", "regular_users", "regular_titles"],
    ),
];
/// Whether the bot-wide AI service lets a module run (`ServiceConfig::ready`, …).
pub type ServiceGate = fn(&ai::ServiceConfig) -> bool;
/// Modules an import may switch on only while the bot-wide service they run
/// on is up; otherwise the target keeps its own switch (off when it has none),
/// as the module's own page would refuse to switch it on. AI 助手 needs the
/// service's chat (a chat model and a daily limit, 09-28), 色情檢測 its
/// vision (a vision model and a daily limit).
pub const GATED: [(&str, ServiceGate); 3] = [
    ("ai", ai::ServiceConfig::ready),
    ("aichat", ai::ServiceConfig::chat_ready),
    ("nsfw", ai::ServiceConfig::vision_ready),
];

/// 群組命令 of one group (settings module `commands`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupCommands {
    /// Commands left out of the group's menu.
    pub hidden: Vec<String>,
    /// Alias word → command (without the slash).
    pub aliases: BTreeMap<String, String>,
}

pub fn handles(data: &str) -> bool {
    matches!(
        data.split(':').next(),
        Some("gc" | "imp" | "tag" | "tags" | "tagv" | "tagdel" | "tagnew")
    )
}

/// The command a group message stands for through an alias: the message's
/// first word is an alias, the rest stays as the arguments.
pub async fn alias(db: &Database, scope: &Scope, text: &str) -> Result<Option<String>> {
    let text = text.trim();
    let Some(word) = text.split_whitespace().next() else {
        return Ok(None);
    };
    if word.starts_with('/') {
        return Ok(None);
    }
    let settings: GroupCommands = db.settings(scope, MODULE).await?;
    Ok(settings.aliases.get(word).map(|command| {
        let rest = text[word.len()..].trim();
        if rest.is_empty() {
            format!("/{command}")
        } else {
            format!("/{command} {rest}")
        }
    }))
}

/// What 導入配置 writes for one module: the source's body, with the target's
/// own [`KEPT_FIELDS`] and, while the service a [`GATED`] module needs is
/// down, the target's own switch.
pub fn imported(
    module: &str,
    source: &Value,
    target: Option<&Value>,
    service: &ai::ServiceConfig,
) -> Result<Value> {
    let mut body = source.clone();
    let Some(object) = body.as_object_mut() else {
        return Ok(body);
    };
    let own = |field: &str| target.and_then(|t| t.get(field)).cloned();
    if let Some((_, fields)) = KEPT_FIELDS.iter().find(|(m, _)| *m == module) {
        let defaults = settings::defaults(module)?;
        for field in *fields {
            let kept = own(field).unwrap_or_else(|| defaults[*field].clone());
            object.insert((*field).to_owned(), kept);
        }
    }
    if GATED
        .iter()
        .any(|(m, allowed)| *m == module && !allowed(service))
    {
        object.insert(
            "enabled".into(),
            own("enabled").unwrap_or(Value::Bool(false)),
        );
    }
    Ok(body)
}
/// The modules an import brings, as [`imported`] writes them: the source's
/// rows but for [`NOT_IMPORTED`], against the target's rows.
fn import_plan(
    source: Vec<(String, String)>,
    target: &[(String, String)],
    service: &ai::ServiceConfig,
) -> Result<Vec<(String, Value)>> {
    source
        .into_iter()
        .filter(|(module, _)| !NOT_IMPORTED.contains(&module.as_str()))
        .map(|(module, body)| {
            let own = target
                .iter()
                .find(|(m, _)| *m == module)
                .map(|(_, b)| serde_json::from_str::<Value>(b))
                .transpose()?;
            let body = imported(
                &module,
                &serde_json::from_str(&body)?,
                own.as_ref(),
                service,
            )?;
            Ok((module, body))
        })
        .collect()
}
const SETTINGS_ROWS: &str =
    "SELECT module,body FROM settings WHERE tenant=? AND chat_id=? ORDER BY module";
/// The settings rows of `from` and of `to`.
async fn import_rows(
    db: &Database,
    tenant: &str,
    from: i64,
    to: i64,
) -> Result<(Vec<(String, String)>, Vec<(String, String)>)> {
    let sql = db.sql(SETTINGS_ROWS);
    let rows = |chat: i64| {
        sqlx::query_as::<_, (String, String)>(&sql)
            .bind(tenant)
            .bind(chat)
            .fetch_all(&db.pool)
    };
    Ok(tokio::try_join!(rows(from), rows(to))?)
}
/// The modules an import from `from` would bring into `to` (see [`imported`]).
pub async fn import_preview(
    db: &Database,
    tenant: &str,
    from: i64,
    to: i64,
    service: &ai::ServiceConfig,
) -> Result<Vec<(String, Value)>> {
    let (source, target) = import_rows(db, tenant, from, to).await?;
    import_plan(source, &target, service)
}
/// 導入配置: the modules `from` set replace those of `to` (see [`imported`]),
/// but for [`NOT_IMPORTED`]; what `from` never set stays as it is in `to`.
/// Returns the modules copied.
pub async fn copy_settings(
    db: &Database,
    tenant: &str,
    from: i64,
    to: i64,
    service: &ai::ServiceConfig,
) -> Result<Vec<String>> {
    let mut tx = db.pool.begin().await?;
    let source: Vec<(String, String)> = sqlx::query_as(&db.sql(SETTINGS_ROWS))
        .bind(tenant)
        .bind(from)
        .fetch_all(&mut *tx)
        .await?;
    let target: Vec<(String, String)> = sqlx::query_as(&db.sql(SETTINGS_ROWS))
        .bind(tenant)
        .bind(to)
        .fetch_all(&mut *tx)
        .await?;
    let plan = import_plan(source, &target, service)?;
    // The card's artwork goes with its settings (09-28: each group has its
    // own): the source's replaces this group's of the same layout and kind,
    // and what the source never uploaded stays as it is here, like any other
    // setting (09-28 review: this group's artwork used to be deleted whole).
    // The 尊贵 list and titles (and the callers, a kept field) stay each
    // group's own and are not copied.
    let art: Vec<(String, String, String, i64)> = sqlx::query_as(&db.sql(
        "SELECT style,kind,body,updated_at FROM card_group_assets WHERE tenant=? AND chat_id=?",
    ))
    .bind(tenant)
    .bind(from)
    .fetch_all(&mut *tx)
    .await?;
    for (style, kind, body, updated_at) in &art {
        let replaced = sqlx::query(&db.sql(
            "UPDATE card_group_assets SET body=?,updated_at=? WHERE tenant=? AND chat_id=? AND style=? AND kind=?",
        ))
        .bind(body)
        .bind(updated_at)
        .bind(tenant)
        .bind(to)
        .bind(style)
        .bind(kind)
        .execute(&mut *tx)
        .await?;
        if replaced.rows_affected() == 0 {
            sqlx::query(&db.sql(
                "INSERT INTO card_group_assets (tenant,chat_id,style,kind,body,updated_at) VALUES (?,?,?,?,?,?)",
            ))
            .bind(tenant)
            .bind(to)
            .bind(style)
            .bind(kind)
            .bind(body)
            .bind(updated_at)
            .execute(&mut *tx)
            .await?;
        }
    }
    for (module, body) in &plan {
        let body = serde_json::to_string(body)?;
        sqlx::query(
            &db.sql("INSERT OR IGNORE INTO settings (tenant,chat_id,module,body) VALUES (?,?,?,?)"),
        )
        .bind(tenant)
        .bind(to)
        .bind(module)
        .bind(&body)
        .execute(&mut *tx)
        .await?;
        sqlx::query(&db.sql(
            "UPDATE settings SET body=?,revision=revision+1 WHERE tenant=? AND chat_id=? AND module=?",
        ))
        .bind(&body)
        .bind(tenant)
        .bind(to)
        .bind(module)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(plan.into_iter().map(|(module, _)| module).collect())
}
/// Whether a module, as set, acts only with the bot's right to delete
/// messages: cleanup, link blocking, spam, banned words, speech checks, AI
/// review, the NSFW check and auto-delete.
pub fn needs_delete(module: &str, body: &Value) -> bool {
    let on = |field: &str| body[field] == true;
    match module {
        "cleanup" => {
            body["enabled"] != false
                && ["photos", "stickers", "links", "emoji", "hidden_links"]
                    .into_iter()
                    .any(on)
        }
        "linkblock" | "spam" | "words" | "speak" | "ai" | "nsfw" => on("enabled"),
        "delete" => {
            [
                "service", "join", "leave", "boost", "pin", "photo", "title", "edited",
            ]
            .into_iter()
            .any(on)
                || body["media_after"].as_i64().unwrap_or(0) > 0
        }
        _ => false,
    }
}

/// An administrator's tags: (id, name, groups carrying it).
pub async fn tags(db: &Database, tenant: &str, user: i64) -> Result<Vec<(i64, String, i64)>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT t.tag_id,t.name,(SELECT COUNT(*) FROM group_tag_chats c WHERE c.tenant=t.tenant AND c.user_id=t.user_id AND c.tag_id=t.tag_id) FROM group_tags t WHERE t.tenant=? AND t.user_id=? ORDER BY t.tag_id",
    ))
    .bind(tenant)
    .bind(user)
    .fetch_all(&db.pool)
    .await?)
}
/// The names of the tags an administrator gave a group.
pub async fn chat_tags(db: &Database, tenant: &str, user: i64, chat: i64) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(&db.sql(
        "SELECT t.name FROM group_tags t JOIN group_tag_chats c ON c.tenant=t.tenant AND c.user_id=t.user_id AND c.tag_id=t.tag_id WHERE t.tenant=? AND t.user_id=? AND c.chat_id=? ORDER BY t.tag_id",
    ))
    .bind(tenant)
    .bind(user)
    .bind(chat)
    .fetch_all(&db.pool)
    .await?)
}
/// A new tag; returns its id.
pub async fn create_tag(
    db: &Database,
    tenant: &str,
    user: i64,
    name: &str,
    at: i64,
) -> Result<i64> {
    let name = name.trim();
    ensure!(
        !name.is_empty() && name.chars().count() <= MAX_TAG && !name.contains('\n'),
        "標籤名稱要 1～16 個字。"
    );
    let mut tx = db.pool.begin().await?;
    let (count, next): (i64, i64) = sqlx::query_as(&db.sql(
        "SELECT COUNT(*),COALESCE(MAX(tag_id),0)+1 FROM group_tags WHERE tenant=? AND user_id=?",
    ))
    .bind(tenant)
    .bind(user)
    .fetch_one(&mut *tx)
    .await?;
    ensure!(count < MAX_TAGS, "標籤最多 20 個。");
    let same: i64 = sqlx::query_scalar(
        &db.sql("SELECT COUNT(*) FROM group_tags WHERE tenant=? AND user_id=? AND name=?"),
    )
    .bind(tenant)
    .bind(user)
    .bind(name)
    .fetch_one(&mut *tx)
    .await?;
    ensure!(same == 0, "已經有同名的標籤。");
    sqlx::query(
        &db.sql(
            "INSERT INTO group_tags (tenant,user_id,tag_id,name,created_at) VALUES (?,?,?,?,?)",
        ),
    )
    .bind(tenant)
    .bind(user)
    .bind(next)
    .bind(name)
    .bind(at)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(next)
}
/// A tag of the administrator's that still exists; refused otherwise.
async fn ensure_tag(db: &Database, tenant: &str, user: i64, tag: i64) -> Result<()> {
    let known: i64 = sqlx::query_scalar(
        &db.sql("SELECT COUNT(*) FROM group_tags WHERE tenant=? AND user_id=? AND tag_id=?"),
    )
    .bind(tenant)
    .bind(user)
    .bind(tag)
    .fetch_one(&db.pool)
    .await?;
    ensure!(known == 1, "標籤已刪除，請重新開啟。");
    Ok(())
}
/// The ids of the tags an administrator gave a group (網頁後台的群組標籤).
pub async fn chat_tag_ids(db: &Database, tenant: &str, user: i64, chat: i64) -> Result<Vec<i64>> {
    Ok(sqlx::query_scalar(&db.sql(
        "SELECT tag_id FROM group_tag_chats WHERE tenant=? AND user_id=? AND chat_id=? ORDER BY tag_id",
    ))
    .bind(tenant)
    .bind(user)
    .bind(chat)
    .fetch_all(&db.pool)
    .await?)
}
/// Put a tag on a group (`on`) or take it off, whatever it was: the web
/// page's explicit choice (a click there that arrives twice changes
/// nothing more).
pub async fn set_tag(
    db: &Database,
    tenant: &str,
    user: i64,
    tag: i64,
    chat: i64,
    on: bool,
) -> Result<()> {
    ensure_tag(db, tenant, user, tag).await?;
    let sql = if on {
        "INSERT OR IGNORE INTO group_tag_chats (tenant,user_id,tag_id,chat_id) VALUES (?,?,?,?)"
    } else {
        "DELETE FROM group_tag_chats WHERE tenant=? AND user_id=? AND tag_id=? AND chat_id=?"
    };
    sqlx::query(&db.sql(sql))
        .bind(tenant)
        .bind(user)
        .bind(tag)
        .bind(chat)
        .execute(&db.pool)
        .await?;
    Ok(())
}
/// Put a tag on a group, or take it off.
pub async fn toggle_tag(db: &Database, tenant: &str, user: i64, tag: i64, chat: i64) -> Result<()> {
    ensure_tag(db, tenant, user, tag).await?;
    let removed = sqlx::query(&db.sql(
        "DELETE FROM group_tag_chats WHERE tenant=? AND user_id=? AND tag_id=? AND chat_id=?",
    ))
    .bind(tenant)
    .bind(user)
    .bind(tag)
    .bind(chat)
    .execute(&db.pool)
    .await?;
    if removed.rows_affected() == 0 {
        sqlx::query(&db.sql(
            "INSERT OR IGNORE INTO group_tag_chats (tenant,user_id,tag_id,chat_id) VALUES (?,?,?,?)",
        ))
        .bind(tenant)
        .bind(user)
        .bind(tag)
        .bind(chat)
        .execute(&db.pool)
        .await?;
    }
    Ok(())
}
/// Remove a tag (the groups stay; they only lose the label).
pub async fn delete_tag(db: &Database, tenant: &str, user: i64, tag: i64) -> Result<()> {
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql("DELETE FROM group_tag_chats WHERE tenant=? AND user_id=? AND tag_id=?"))
        .bind(tenant)
        .bind(user)
        .bind(tag)
        .execute(&mut *tx)
        .await?;
    sqlx::query(&db.sql("DELETE FROM group_tags WHERE tenant=? AND user_id=? AND tag_id=?"))
        .bind(tenant)
        .bind(user)
        .bind(tag)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

impl Engine {
    /// Whether this bot lacks the right to delete messages in `chat`, asked
    /// live; `None` when the platform does not say (a hint only, never a block).
    pub async fn bot_cannot_delete(&self, chat: i64) -> Option<bool> {
        match self
            .api
            .call(
                "getChatMember",
                json!({"chat_id":chat,"user_id":self.bot_id}),
            )
            .await
        {
            Ok(member) => Some(!permission::allowed(&member, Permission::Delete)),
            Err(error) => {
                tracing::warn!(chat, error = %error, "bot rights unknown");
                None
            }
        }
    }
    /// The names of the modules among `modules` that act only with the delete
    /// right, when this bot lacks it in `chat` (empty otherwise).
    pub(crate) async fn idle_without_delete(
        &self,
        chat: i64,
        modules: &[(String, Value)],
        language: &str,
    ) -> Vec<String> {
        let needing: Vec<String> = modules
            .iter()
            .filter(|(module, body)| needs_delete(module, body))
            .map(|(module, _)| ui::module_name(language, module))
            .collect();
        if needing.is_empty() || self.bot_cannot_delete(chat).await != Some(true) {
            return vec![];
        }
        needing
    }
    /// Groups (not channels) the user may manage: the sources that 導入配置
    /// offers and the members of a tag.
    pub(crate) async fn managed_groups(&self, user: i64, at: i64) -> Result<Vec<(i64, String)>> {
        Ok(self
            .managed_chats(user, at, false)
            .await?
            .into_iter()
            .map(|(id, title, _)| (id, title))
            .collect())
    }
    /// Chats the user may manage, with their titles and whether each is a
    /// channel (cached member records): the groups, and with `channels` the
    /// channels too (the targets of 套用到其他群組). Whoever may operate the
    /// bot in a channel posts there with its rights (1.1).
    pub(crate) async fn managed_chats(
        &self,
        user: i64,
        at: i64,
        channels: bool,
    ) -> Result<Vec<(i64, String, bool)>> {
        let chats: Vec<(i64, String, String)> = sqlx::query_as(&self.db.sql(
            "SELECT chat_id,title,kind FROM chats WHERE tenant=? AND active=1 ORDER BY chat_id LIMIT 1000",
        ))
        .bind(&self.tenant)
        .fetch_all(&self.db.pool)
        .await?;
        let chats: Vec<(i64, String, bool)> = chats
            .into_iter()
            .map(|(id, title, kind)| (id, title, kind == "channel"))
            .filter(|(_, _, channel)| channels || !channel)
            .collect();
        let checks = futures_util::future::join_all(
            chats
                .iter()
                .map(|(chat, _, _)| self.require_manage_view(*chat, user, at)),
        )
        .await;
        Ok(chats
            .into_iter()
            .zip(checks)
            .filter_map(|(entry, check)| check.is_ok().then_some(entry))
            .collect())
    }

    /// 群組命令: show `command` in the group's menu (`Some(true)`), leave it
    /// out (`Some(false)`), or switch it (`None`, the Telegram page's
    /// button). Asked live; nothing reaches Telegram until the menu is
    /// published ([`Engine::publish_commands`]). The settings as kept now.
    pub(crate) async fn set_command_shown(
        &self,
        chat: i64,
        actor: i64,
        command: &str,
        shown: Option<bool>,
    ) -> Result<GroupCommands> {
        ensure!(
            COMMANDS.iter().any(|(c, _, _)| *c == command),
            "按鈕資料無效。"
        );
        self.require_manage(chat, actor).await?;
        let scope = self.scope(chat);
        let mut settings: GroupCommands = self.db.settings(&scope, MODULE).await?;
        let hidden = settings.hidden.iter().position(|c| c == command);
        match (shown.unwrap_or(hidden.is_some()), hidden) {
            (true, Some(i)) => {
                settings.hidden.remove(i);
            }
            (false, None) => settings.hidden.push(command.to_owned()),
            // Already as asked: nothing to write.
            _ => return Ok(settings),
        }
        self.db.put_settings(&scope, MODULE, &settings).await?;
        Ok(settings)
    }
    /// 群組命令's alias for `command`: one word (no blank, no leading `/`,
    /// at most [`MAX_ALIAS`] characters) no other command has; it replaces
    /// the command's alias. Asked live. The settings as kept now.
    pub(crate) async fn set_alias(
        &self,
        chat: i64,
        actor: i64,
        command: &str,
        word: &str,
    ) -> Result<GroupCommands> {
        self.require_manage(chat, actor).await?;
        ensure!(
            COMMANDS.iter().any(|(c, _, a)| *c == command && *a),
            "無效輸入狀態。"
        );
        let word = word.trim().to_owned();
        ensure!(
            !word.is_empty()
                && word.chars().count() <= MAX_ALIAS
                && !word.chars().any(char::is_whitespace)
                && !word.starts_with('/'),
            "別名要是一個詞（不含空白、不以 / 開頭），最多 16 字。"
        );
        let scope = self.scope(chat);
        let mut settings: GroupCommands = self.db.settings(&scope, MODULE).await?;
        if let Some(other) = settings.aliases.get(&word)
            && other != command
        {
            bail!("這個別名已經給別的指令用了。");
        }
        settings.aliases.retain(|_, c| c != command);
        settings.aliases.insert(word, command.to_owned());
        self.db.put_settings(&scope, MODULE, &settings).await?;
        Ok(settings)
    }
    /// 群組命令: `command` without an alias. Asked live. The settings as
    /// kept now.
    pub(crate) async fn clear_alias(
        &self,
        chat: i64,
        actor: i64,
        command: &str,
    ) -> Result<GroupCommands> {
        self.require_manage(chat, actor).await?;
        let scope = self.scope(chat);
        let mut settings: GroupCommands = self.db.settings(&scope, MODULE).await?;
        settings.aliases.retain(|_, c| c != command);
        self.db.put_settings(&scope, MODULE, &settings).await?;
        Ok(settings)
    }
    /// 更新選單: the group's own command menu on Telegram (setMyCommands for
    /// this chat; deleteMyCommands when every command is left out), its
    /// descriptions in `language` (the one who published it), on record as
    /// `group_commands_published` (`via` the web marks it so). Asked live;
    /// Telegram shows it in about half a minute. How many commands it
    /// lists.
    pub(crate) async fn publish_commands(
        &self,
        chat: i64,
        actor: i64,
        language: &str,
        via: Option<&str>,
    ) -> Result<usize> {
        self.require_manage(chat, actor).await?;
        let scope = self.scope(chat);
        let settings: GroupCommands = self.db.settings(&scope, MODULE).await?;
        let commands: Vec<Value> = COMMANDS
            .iter()
            .filter(|(c, _, _)| !settings.hidden.iter().any(|h| h == c))
            .map(|(c, (tw, cn, en), _)| {
                json!({"command":c,"description":lang::choose(language, tw, cn, en)})
            })
            .collect();
        let scope_body = json!({"type":"chat","chat_id":chat});
        let result = if commands.is_empty() {
            self.api
                .call("deleteMyCommands", json!({"scope":scope_body}))
                .await
        } else {
            self.api
                .call(
                    "setMyCommands",
                    json!({"commands":commands,"scope":scope_body}),
                )
                .await
        };
        if let Err(error) = result {
            tracing::warn!(error = %error, "group command menu not updated");
            bail!("選單更新失敗，請稍後再試。");
        }
        let mut record = json!({"commands":commands.len()});
        if let Some(via) = via {
            record["source"] = json!(via);
        }
        self.db
            .audit(&scope, actor, "group_commands_published", &record)
            .await?;
        Ok(commands.len())
    }
    /// What 導入配置 from `source` would write into `chat` ([`import_preview`],
    /// with the AI service as it is now), and the names of the modules
    /// among them the bot cannot run here for want of the delete right.
    /// The caller asked who may see both groups.
    pub(crate) async fn import_preview_for(
        &self,
        chat: i64,
        source: i64,
        language: &str,
    ) -> Result<(Vec<(String, Value)>, Vec<String>)> {
        let (service, _) = ai::service_config(&self.db, &self.tenant).await?;
        let planned = import_preview(&self.db, &self.tenant, source, chat, &service).await?;
        let idle = self.idle_without_delete(chat, &planned, language).await;
        Ok((planned, idle))
    }
    /// 導入配置: `source`'s settings into `chat` ([`copy_settings`]), on
    /// record as `settings_imported` (`via` the web marks it so). Whoever
    /// may see `source` and operate the bot in `chat` (asked live) imports.
    /// The modules copied, and the names of those the bot cannot run here
    /// for want of the delete right (said, the import stands).
    pub(crate) async fn import_settings(
        &self,
        chat: i64,
        source: i64,
        actor: i64,
        language: &str,
        via: Option<&str>,
        at: i64,
    ) -> Result<(Vec<String>, Vec<String>)> {
        ensure!(source != chat, "按鈕資料無效。");
        self.require_manage_view(source, actor, at).await?;
        let (service, _) = ai::service_config(&self.db, &self.tenant).await?;
        // Whoever may operate the bot here imports with its rights,
        // whatever their own (1.1); a module the bot cannot run for want of
        // the delete right is named once imported (below).
        self.require_manage(chat, actor).await?;
        let scope = self.scope(chat);
        let copied = copy_settings(&self.db, &self.tenant, source, chat, &service).await?;
        let kept: Vec<String> = KEPT_FIELDS
            .iter()
            .filter(|(module, _)| copied.iter().any(|m| m == module))
            .flat_map(|(module, fields)| {
                fields.iter().map(move |field| format!("{module}.{field}"))
            })
            .collect();
        let mut record = json!({"from":source,"modules":copied.len(),"names":copied,"kept":kept});
        if let Some(via) = via {
            record["source"] = json!(via);
        }
        self.db
            .audit(&scope, actor, "settings_imported", &record)
            .await?;
        // As imported here; a module left idle by the missing delete right
        // is said, the import stands.
        let mut now_set = vec![];
        for module in &copied {
            now_set.push((
                module.clone(),
                self.db.settings::<Value>(&scope, module).await?,
            ));
        }
        let idle = self.idle_without_delete(chat, &now_set, language).await;
        Ok((copied, idle))
    }

    /// The 群組命令 page (reference screenshot 01.13.52).
    pub(super) async fn commands_page(
        &self,
        chat: i64,
        destination: i64,
        language: &str,
    ) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let settings: GroupCommands = self.db.settings(&self.scope(chat), MODULE).await?;
        let mut text = format!(
            "{} <b>{}</b>\n\n{}\n\n{}",
            super::emoji::text("group_commands"),
            tr("群組命令", "群组命令", "Group commands"),
            tr(
                "設定群組中的命令選單，勾選後記得點擊 <b>更新選單</b> 按鈕才會生效",
                "设置群组中的命令菜单，勾选后记得点击 <b>更新菜单</b> 按钮才会生效",
                "Pick the commands for the group's menu, then press <b>Update menu</b>",
            ),
            tr(
                "提示: 選單生效需要時間，請等待半分鐘後重啟軟體查看",
                "提示: 菜单生效需要时间，请等待半分钟后重启软件查看",
                "Note: the menu takes about half a minute; restart the app to see it",
            ),
        );
        if !settings.aliases.is_empty() {
            text.push_str(&format!("\n\n{}:", tr("別名", "别名", "Aliases")));
            for (word, command) in &settings.aliases {
                text.push_str(&format!("\n └ {} → /{command}", escape_html(word)));
            }
        }
        let mut rows = vec![];
        for (command, _, aliased) in COMMANDS {
            let shown = !settings.hidden.iter().any(|c| c == command);
            let mut row = vec![ui::button(
                format!("{} {command}", if shown { "✅" } else { "❌" }),
                format!("gc:{chat}:t:{command}"),
            )];
            if aliased {
                row.push(ui::button(
                    format!(
                        "🏷 {}",
                        settings
                            .aliases
                            .iter()
                            .find(|(_, c)| *c == command)
                            .map(|(w, _)| w.clone())
                            .unwrap_or_else(|| tr("別名", "别名", "Alias").to_owned())
                    ),
                    format!("gc:{chat}:a:{command}"),
                ));
            }
            rows.push(row);
        }
        // 授權名單 (1.1): the owner asked for it here, 「群组命令 增加一个
        // 添加用户使用」; the panel's 授權名單 opens the same page.
        rows.push(vec![super::emoji::button(
            "permissions",
            ui::text(language, "operators"),
            format!("ops:{chat}"),
        )]);
        rows.push(vec![
            ui::button(
                format!("🏠 {}", tr("返回首頁", "返回首页", "Back to home")),
                format!("manage:{chat}"),
            ),
            ui::button(
                format!("🔄 {}", tr("更新選單", "更新菜单", "Update menu")),
                format!("gc:{chat}:u"),
            ),
        ]);
        Ok(ui::menu(destination, text, rows))
    }

    /// The 導入配置 page (reference screenshot 01.15.01): the other groups the
    /// administrator manages.
    async fn import_page(&self, chat: i64, user: i64, language: &str, at: i64) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let sources: Vec<(i64, String)> = self
            .managed_groups(user, at)
            .await?
            .into_iter()
            .filter(|(id, _)| *id != chat)
            .collect();
        let text = format!(
            "{}\n\n⚠️ {}{}",
            tr(
                "請選擇要從中複製配置的源群：",
                "请选择要从中复制配置的源群：",
                "Pick the group to copy the settings from:",
            ),
            tr(
                "複製後將覆蓋本群現有配置（不影響用戶積分餘額和已有抽獎活動；定時訊息與授權名單不複製；本群清理白名單、加白/移白關鍵詞與開門設定保留；來源群沒設定過的項目不變；含名片版式與素材，不含名片的呼叫名單、尊貴名單與頭銜）",
                "复制后将覆盖本群现有配置（不影响用户积分余额和已有抽奖活动；定时消息与授权名单不复制；本群清理白名单、加白/移白关键词与开门设置保留；来源群没设置过的项目不变；含名片版式与素材，不含名片的呼叫名单、尊贵名单与头衔）",
                "Copying replaces this group's settings (members' points, running lotteries, scheduled posts and the authorized list stay; this group's cleanup whitelist, its add/remove words and its door settings stay; whatever the source never set stays as it is; card layouts and artwork come along, the card callers, VIP list and titles do not).",
            ),
            if sources.is_empty() {
                format!(
                    "\n\n{}",
                    tr(
                        "目前沒有其他可管理的群組。",
                        "目前没有其他可管理的群组。",
                        "You manage no other group yet.",
                    )
                )
            } else {
                String::new()
            }
        );
        let mut rows: Vec<Vec<Value>> = sources
            .iter()
            .take(30)
            .map(|(id, title)| vec![ui::button(title.clone(), format!("imp:{chat}:{id}"))])
            .collect();
        rows.push(vec![ui::button(
            format!("« {}", ui::text(language, "back")),
            format!("manage:{chat}"),
        )]);
        Ok(ui::menu(user, text, rows))
    }

    /// 群組標籤 of one group: the administrator's tags to tick.
    async fn chat_tags_page(&self, chat: i64, user: i64, language: &str) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let all = tags(&self.db, &self.tenant, user).await?;
        let on = chat_tags(&self.db, &self.tenant, user, chat).await?;
        let text = format!(
            "{} <b>{}</b>\n\n{}: {}\n\n{}",
            super::emoji::text("group_tags"),
            tr("群組標籤", "群组标签", "Group tags"),
            tr("目前", "当前", "Now"),
            if on.is_empty() {
                tr("未設定", "未设置", "none").to_owned()
            } else {
                escape_html(&on.join("、"))
            },
            if all.is_empty() {
                tr(
                    "還沒有標籤，建一個來給群組分類。",
                    "还没有标签，建一个来给群组分类。",
                    "No tags yet; make one to sort your groups.",
                )
            } else {
                tr(
                    "點標籤加上或拿掉（標籤只有你自己看得到）。",
                    "点标签加上或拿掉（标签只有你自己看得到）。",
                    "Tap a tag to add or remove it (only you see your tags).",
                )
            }
        );
        let mut rows: Vec<Vec<Value>> = all
            .chunks(2)
            .map(|pair| {
                pair.iter()
                    .map(|(id, name, _)| {
                        ui::button(
                            format!("{} {name}", if on.contains(name) { "✅" } else { "❌" }),
                            format!("tag:{chat}:{id}"),
                        )
                    })
                    .collect()
            })
            .collect();
        rows.push(vec![ui::button(
            format!("⊕ {}", tr("新建標籤", "新建标签", "New tag")),
            format!("tagnew:{chat}"),
        )]);
        rows.push(vec![ui::button(
            format!("« {}", ui::text(language, "back")),
            format!("manage:{chat}"),
        )]);
        Ok(ui::menu(user, text, rows))
    }

    /// 我的標籤 (reference screenshot 01.14.50), from the group list.
    async fn my_tags_page(&self, user: i64, language: &str) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let all = tags(&self.db, &self.tenant, user).await?;
        let text = format!(
            "{} <b>{}</b>\n\n{}",
            super::emoji::text("group_tags"),
            tr("我的標籤", "我的标签", "My tags"),
            if all.is_empty() {
                tr(
                    "還沒有標籤，建一個來給群組分類。",
                    "还没有标签，建一个来给群组分类。",
                    "No tags yet; make one to sort your groups.",
                )
            } else {
                tr(
                    "點標籤看有哪些群組。",
                    "点标签看有哪些群组。",
                    "Tap a tag to see its groups.",
                )
            }
        );
        let mut rows: Vec<Vec<Value>> = all
            .iter()
            .map(|(id, name, count)| {
                vec![ui::button(
                    format!("🏷 {name} ({count})"),
                    format!("tagv:{id}"),
                )]
            })
            .collect();
        rows.push(vec![ui::button(
            format!("⊕ {}", tr("新建標籤", "新建标签", "New tag")),
            "tagnew:0",
        )]);
        rows.push(vec![ui::button(
            format!("« {}", ui::text(language, "back")),
            "groups:0:back",
        )]);
        Ok(ui::menu(user, text, rows))
    }

    /// `gc:`, `imp:`, `tag:`, `tags:`, `tagv:`, `tagdel:` and `tagnew:`.
    pub(super) async fn group_tools_callback(
        &self,
        callback: &Callback,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let user = callback.from.id;
        let (language, _) = self.db.preferences(&self.tenant, user).await?;
        let tr = |tw, cn, en| lang::choose(&language, tw, cn, en);
        let parts: Vec<_> = callback.data.split(':').collect();
        let part = |i: usize| parts.get(i).copied().context("按鈕資料無效。");
        let mut effects = vec![Effect::new(
            "answerCallbackQuery",
            json!({"callback_query_id":callback.id}),
        )];
        settings::cancel(&self.db, &self.tenant, user).await?;
        match part(0)? {
            "gc" => {
                let chat: i64 = part(1)?.parse()?;
                self.require_manage_view(chat, user, at).await?;
                match parts.get(2).copied() {
                    None => {}
                    Some("t") => {
                        self.set_command_shown(chat, user, part(3)?, None).await?;
                    }
                    Some("x") => {
                        self.clear_alias(chat, user, part(3)?).await?;
                    }
                    Some("a") => {
                        let command = part(3)?;
                        ensure!(
                            COMMANDS.iter().any(|(c, _, a)| *c == command && *a),
                            "按鈕資料無效。"
                        );
                        settings::save_session(
                            &self.db,
                            &self.tenant,
                            user,
                            &settings::Session {
                                origin: ui::callback_origin(callback, self.bot_id),
                                chat,
                                module: "gc_ui".into(),
                                field: command.into(),
                                sub: None,
                            },
                            at,
                        )
                        .await?;
                        effects.push(ui::menu(
                            user,
                            format!(
                                "🏷 /{command}\n\n{}",
                                tr(
                                    "請發送這個指令的別名（一個詞，最多 16 字，例如：统计）。群裡有人整句只打這個詞，或以它開頭，就等於打了這個指令。",
                                    "请发送这个指令的别名（一个词，最多 16 字，例如：统计）。群里有人整句只打这个词，或以它开头，就等于打了这个指令。",
                                    "Send one word (up to 16 characters) as this command's alias; a group message starting with it works as the command.",
                                )
                            ),
                            vec![
                                vec![ui::button(
                                    format!("🗑 {}", tr("清除別名", "清除别名", "Remove alias")),
                                    format!("gc:{chat}:x:{command}"),
                                )],
                                vec![ui::button(
                                    format!("« {}", tr("取消", "取消", "Cancel")),
                                    format!("gc:{chat}"),
                                )],
                            ],
                        ));
                        return Ok(effects);
                    }
                    Some("u") => {
                        self.publish_commands(chat, user, &language, None).await?;
                        effects[0] = Effect::new(
                            "answerCallbackQuery",
                            json!({"callback_query_id":callback.id,"text":tr("選單已更新，約半分鐘後生效。", "菜单已更新，约半分钟后生效。", "Menu updated; it shows in about half a minute.")}),
                        );
                    }
                    Some(_) => bail!("按鈕資料無效。"),
                }
                effects.push(self.commands_page(chat, user, &language).await?);
            }
            "imp" => {
                let chat: i64 = part(1)?.parse()?;
                self.require_manage_view(chat, user, at).await?;
                match (parts.get(2), parts.get(3)) {
                    (None, _) => effects.push(self.import_page(chat, user, &language, at).await?),
                    (Some(source), confirmed) => {
                        let source: i64 = source.parse()?;
                        ensure!(source != chat, "按鈕資料無效。");
                        self.require_manage_view(source, user, at).await?;
                        let title = |id: i64| {
                            let db = &self.db;
                            let tenant = &self.tenant;
                            async move {
                                let title: Option<String> = sqlx::query_scalar(
                                    &db.sql("SELECT title FROM chats WHERE tenant=? AND chat_id=?"),
                                )
                                .bind(tenant)
                                .bind(id)
                                .fetch_optional(&db.pool)
                                .await?;
                                anyhow::Ok(title.unwrap_or_default())
                            }
                        };
                        let list = |names: &[String]| {
                            names.join(if language == "en" { ", " } else { "、" })
                        };
                        if confirmed != Some(&"yes") {
                            // What the import would switch on here but the bot
                            // cannot run without the delete right: said, not blocked.
                            let (_, idle) =
                                self.import_preview_for(chat, source, &language).await?;
                            let warning = if idle.is_empty() {
                                String::new()
                            } else {
                                let names = escape_html(&list(&idle));
                                format!(
                                    "\n\n{}",
                                    lang::choose(
                                        &language,
                                        &format!(
                                            "⚠️ 機器人在本群沒有「刪除訊息」權限，導入後這些功能不會生效：{names}。請先給機器人刪除訊息權限。"
                                        ),
                                        &format!(
                                            "⚠️ 机器人在本群没有「删除消息」权限，导入后这些功能不会生效：{names}。请先给机器人删除消息权限。"
                                        ),
                                        &format!(
                                            "⚠️ The bot can't delete messages in this group, so after the import these won't work: {names}. Give the bot the right to delete messages first."
                                        ),
                                    )
                                )
                            };
                            effects.push(ui::menu(
                                user,
                                format!(
                                    "⚠️ {}\n\n{} → {}{warning}",
                                    tr(
                                        "確定導入？來源群設定過的項目會覆蓋本群（積分餘額、抽獎活動、定時訊息、授權名單不受影響；本群清理白名單、加白/移白關鍵詞與開門設定保留；來源群沒設定過的項目不變；含名片版式與素材，不含名片的呼叫名單、尊貴名單與頭銜）。",
                                        "确定导入？来源群设置过的项目会覆盖本群（积分余额、抽奖活动、定时消息、授权名单不受影响；本群清理白名单、加白/移白关键词与开门设置保留；来源群没设置过的项目不变；含名片版式与素材，不含名片的呼叫名单、尊贵名单与头衔）。",
                                        "Import? What the source group set replaces this group's (points, lotteries, scheduled posts and the authorized list stay; this group's cleanup whitelist, its add/remove words and its door settings stay; whatever the source never set stays as it is; card layouts and artwork come along, the card callers, VIP list and titles do not).",
                                    ),
                                    escape_html(&title(source).await?),
                                    escape_html(&title(chat).await?),
                                ),
                                vec![
                                    vec![ui::button(
                                        format!("✅ {}", tr("確定導入", "确定导入", "Import")),
                                        format!("imp:{chat}:{source}:yes"),
                                    )],
                                    vec![ui::button(
                                        format!("« {}", ui::text(&language, "back")),
                                        format!("imp:{chat}"),
                                    )],
                                ],
                            ));
                            return Ok(effects);
                        }
                        // A module left idle by the missing delete right is
                        // said in an alert, the import stands.
                        let (copied, idle) = self
                            .import_settings(chat, source, user, &language, None, at)
                            .await?;
                        let count = copied.len();
                        effects[0] = Effect::new(
                            "answerCallbackQuery",
                            if idle.is_empty() {
                                json!({"callback_query_id":callback.id,"text":format!("{} {count} {}", tr("已導入", "已导入", "Imported"), tr("項設定。", "项设置。", "settings."))})
                            } else {
                                let names = list(&idle);
                                json!({"callback_query_id":callback.id,"show_alert":true,"text":lang::choose(
                                    &language,
                                    &format!("已導入 {count} 項設定。機器人在本群沒有刪除訊息權限，{names} 暫不生效。"),
                                    &format!("已导入 {count} 项设置。机器人在本群没有删除消息权限，{names} 暂不生效。"),
                                    &format!("Imported {count} settings. The bot can't delete messages in this group, so {names} won't work yet."),
                                )})
                            },
                        );
                        effects.push(self.manage_panel(chat, user, &language).await?);
                    }
                }
            }
            "tag" => {
                let chat: i64 = part(1)?.parse()?;
                self.require_manage_view(chat, user, at).await?;
                if let Some(tag) = parts.get(2) {
                    toggle_tag(&self.db, &self.tenant, user, tag.parse()?, chat).await?;
                }
                effects.push(self.chat_tags_page(chat, user, &language).await?);
            }
            "tags" => effects.push(self.my_tags_page(user, &language).await?),
            "tagv" => {
                let tag: i64 = part(1)?.parse()?;
                let all = tags(&self.db, &self.tenant, user).await?;
                let (_, name, _) = all
                    .iter()
                    .find(|(id, _, _)| *id == tag)
                    .context("標籤已刪除，請重新開啟。")?;
                let tagged: Vec<i64> = sqlx::query_scalar(&self.db.sql(
                    "SELECT chat_id FROM group_tag_chats WHERE tenant=? AND user_id=? AND tag_id=?",
                ))
                .bind(&self.tenant)
                .bind(user)
                .bind(tag)
                .fetch_all(&self.db.pool)
                .await?;
                let groups: Vec<(i64, String)> = self
                    .managed_groups(user, at)
                    .await?
                    .into_iter()
                    .filter(|(id, _)| tagged.contains(id))
                    .collect();
                let mut rows: Vec<Vec<Value>> = groups
                    .iter()
                    .map(|(id, title)| vec![ui::button(title.clone(), format!("manage:{id}"))])
                    .collect();
                rows.push(vec![ui::button(
                    format!("🗑 {}", tr("刪除標籤", "删除标签", "Delete tag")),
                    format!("tagdel:{tag}"),
                )]);
                rows.push(vec![ui::button(
                    format!("« {}", ui::text(&language, "back")),
                    "tags:0",
                )]);
                effects.push(ui::menu(
                    user,
                    format!(
                        "{} <b>{}</b>\n\n{}",
                        super::emoji::text("group_tags"),
                        escape_html(name),
                        if groups.is_empty() {
                            tr(
                                "還沒有群組用這個標籤：到群組管理面板的「群組標籤」加上。",
                                "还没有群组用这个标签：到群组管理面板的「群组标签」加上。",
                                "No group has this tag yet; add it from a group's panel (Group tags).",
                            )
                        } else {
                            tr("用這個標籤的群組：", "用这个标签的群组：", "Groups with this tag:")
                        }
                    ),
                    rows,
                ));
            }
            "tagdel" => {
                let tag: i64 = part(1)?.parse()?;
                if parts.get(2) == Some(&"yes") {
                    delete_tag(&self.db, &self.tenant, user, tag).await?;
                    effects.push(self.my_tags_page(user, &language).await?);
                } else {
                    effects.push(ui::menu(
                        user,
                        tr(
                            "確定刪除這個標籤？群組不受影響，只是拿掉標籤。",
                            "确定删除这个标签？群组不受影响，只是拿掉标签。",
                            "Delete this tag? The groups stay; they only lose the tag.",
                        )
                        .to_owned(),
                        vec![
                            vec![ui::button(
                                format!("✅ {}", tr("確定刪除", "确定删除", "Delete")),
                                format!("tagdel:{tag}:yes"),
                            )],
                            vec![ui::button(
                                format!("« {}", ui::text(&language, "back")),
                                format!("tagv:{tag}"),
                            )],
                        ],
                    ));
                }
            }
            "tagnew" => {
                let chat: i64 = part(1)?.parse()?;
                if chat != 0 {
                    self.require_manage_view(chat, user, at).await?;
                }
                settings::save_session(
                    &self.db,
                    &self.tenant,
                    user,
                    &settings::Session {
                        origin: ui::callback_origin(callback, self.bot_id),
                        // The administrator's own chat keeps the input in scope.
                        chat: user,
                        module: "tag_ui".into(),
                        field: chat.to_string(),
                        sub: None,
                    },
                    at,
                )
                .await?;
                effects.push(ui::menu(
                    user,
                    tr(
                        "請發送標籤名稱（最多 16 字），例如：客戶群、測試。",
                        "请发送标签名称（最多 16 字），例如：客户群、测试。",
                        "Send the tag's name (up to 16 characters), e.g. Clients.",
                    )
                    .to_owned(),
                    vec![vec![ui::button(
                        format!("« {}", tr("取消", "取消", "Cancel")),
                        if chat == 0 {
                            "tags:0".to_owned()
                        } else {
                            format!("tag:{chat}")
                        },
                    )]],
                ));
            }
            _ => bail!("按鈕資料無效。"),
        }
        Ok(effects)
    }

    /// The typed alias for an open `gc_ui` input.
    pub(super) async fn alias_input(
        &self,
        session: &settings::Session,
        message: &Message,
    ) -> Result<Vec<Effect>> {
        let user = message.from.as_ref().context("缺少使用者。")?;
        let chat = session.chat;
        self.set_alias(chat, user.id, &session.field, &message.text())
            .await?;
        settings::cancel(&self.db, &self.tenant, user.id).await?;
        let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
        Ok(vec![
            self.commands_page(chat, message.chat.id, &language).await?,
        ])
    }

    /// The typed name for an open `tag_ui` input.
    pub(super) async fn tag_input(
        &self,
        session: &settings::Session,
        message: &Message,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let user = message.from.as_ref().context("缺少使用者。")?;
        let chat: i64 = session.field.parse().context("無效輸入狀態。")?;
        let tag = create_tag(&self.db, &self.tenant, user.id, &message.text(), at).await?;
        settings::cancel(&self.db, &self.tenant, user.id).await?;
        let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
        if chat == 0 {
            return Ok(vec![self.my_tags_page(user.id, &language).await?]);
        }
        self.require_manage_view(chat, user.id, at).await?;
        toggle_tag(&self.db, &self.tenant, user.id, tag, chat).await?;
        Ok(vec![self.chat_tags_page(chat, user.id, &language).await?])
    }
}
