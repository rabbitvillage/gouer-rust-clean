//! Member lifecycle features approved 09-26, after the reference bot:
//! 閃退屏蔽 (ban who leaves right after joining) and 群組&成員監聽 (announce
//! name and username changes; unpin the linked channel's automatic
//! forwards). 入群審核 (approve join requests that meet a condition) went
//! into 入群驗證 on 09-30: its conditions were the verification's own
//! automatic-pass checks (see `super::auth::RequestFallback`).
use crate::{
    bot::{
        engine::Engine,
        lang::{self, escape_html},
    },
    model::{Effect, Message, Scope, User},
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::json;

/// 閃退屏蔽 (module `quickleave`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuickLeave {
    pub enabled: bool,
    /// Leaving on one's own within this many minutes of joining counts.
    pub minutes: i64,
    /// Take back the invite points earned for this member (when invites earn
    /// points).
    pub deduct_invites: bool,
}
impl Default for QuickLeave {
    fn default() -> Self {
        Self {
            enabled: false,
            minutes: 5,
            deduct_invites: true,
        }
    }
}
/// 群組&成員監聽 (module `memberwatch`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemberWatch {
    pub watch_name: bool,
    pub watch_username: bool,
    /// Unpin the linked channel's posts that the platform pins automatically.
    pub unpin_channel: bool,
    /// Seconds a change's notice stays in the group before it is deleted
    /// (10-05, the user: 「也要有定時刪除…預設是一分鐘後刪除，可以自定時
    /// 間」); 0 keeps it, as every notice was kept before.
    pub notice_after: i64,
}
/// A change's notice stays this long unless the group says otherwise.
pub const NOTICE_SECONDS: i64 = 60;
impl Default for MemberWatch {
    fn default() -> Self {
        Self {
            watch_name: false,
            watch_username: false,
            unpin_channel: false,
            notice_after: NOTICE_SECONDS,
        }
    }
}
/// A member left: ban them if they joined `minutes` or less before and left on
/// their own (`actor` is who removed them). The group's own ban list is its
/// blacklist. `joined` is when the visit that just ended began.
pub async fn quick_leave(
    engine: &Engine,
    scope: &Scope,
    user: i64,
    actor: i64,
    visit: &crate::content::welcome::Left,
    left: i64,
) -> Result<Vec<Effect>> {
    let joined = visit.joined;
    if actor != user || user == engine.bot_id {
        return Ok(vec![]);
    }
    let settings: QuickLeave = engine.db.settings(scope, "quickleave").await?;
    if !settings.enabled || left < joined || left - joined > settings.minutes * 60 {
        return Ok(vec![]);
    }
    // 保護名單 (10-26): the bot's owners and its 授權名單 are never banned.
    if engine.protects(user).await? {
        return Ok(vec![]);
    }
    // The invite that brought them in no longer counts, nor its points.
    if settings.deduct_invites {
        crate::engagement::invites::revoke(&engine.db, scope, user, &visit.cycle).await?;
    }
    engine
        .db
        .audit(
            scope,
            user,
            "quickleave_banned",
            &json!({"joined":joined,"left":left,"minutes":settings.minutes}),
        )
        .await?;
    let mut ban = Effect::new(
        "banChatMember",
        json!({"chat_id":scope.chat,"user_id":user}),
    );
    super::modlog::Entry::new(0, user, "ban", "quickleave").attach(&mut ban)?;
    Ok(vec![ban])
}

/// The platform's own account that posts the linked channel's forwards.
const TELEGRAM_SERVICE: i64 = 777_000;
/// Remember the name a member posts under in this group and, where the group
/// watches them, announce a change (queued with the member's first message
/// after it, so no early return of the message handling can drop it).
pub async fn watch_names(
    engine: &Engine,
    scope: &Scope,
    user: &User,
    language: &str,
    update: i64,
    at: i64,
) -> Result<()> {
    if user.is_bot || user.id == TELEGRAM_SERVICE {
        return Ok(());
    }
    let settings: MemberWatch = engine.db.settings(scope, "memberwatch").await?;
    if !settings.watch_name && !settings.watch_username {
        return Ok(());
    }
    let name = format!("{} {}", user.first_name, user.last_name)
        .trim()
        .to_owned();
    let db = &engine.db;
    let previous: Option<(String, String)> =
        sqlx::query_as(&db.sql(
            "SELECT name,username FROM member_names WHERE tenant=? AND chat_id=? AND user_id=?",
        ))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(user.id)
        .fetch_optional(&db.pool)
        .await?;
    sqlx::query(&db.sql("INSERT OR IGNORE INTO member_names (tenant,chat_id,user_id,name,username,updated_at) VALUES (?,?,?,?,?,?)"))
        .bind(&scope.tenant).bind(scope.chat).bind(user.id).bind(&name).bind(&user.username).bind(at)
        .execute(&db.pool).await?;
    sqlx::query(&db.sql("UPDATE member_names SET name=?,username=?,updated_at=? WHERE tenant=? AND chat_id=? AND user_id=?"))
        .bind(&name).bind(&user.username).bind(at).bind(&scope.tenant).bind(scope.chat).bind(user.id)
        .execute(&db.pool).await?;
    // First sight in this group: nothing to compare with yet.
    let Some((old_name, old_username)) = previous else {
        return Ok(());
    };
    let handle = |u: &str| {
        if u.is_empty() {
            "-".to_owned()
        } else {
            format!("@{}", escape_html(u))
        }
    };
    let mut lines = vec![];
    if settings.watch_name && old_name != name {
        lines.push(format!(
            "{}：{} → {}",
            lang::choose(language, "暱稱", "昵称", "Name"),
            escape_html(&old_name),
            escape_html(&name)
        ));
    }
    if settings.watch_username && old_username != user.username {
        lines.push(format!(
            "{}：{} → {}",
            lang::choose(language, "用戶名", "用户名", "Username"),
            handle(&old_username),
            handle(&user.username)
        ));
    }
    if lines.is_empty() {
        return Ok(());
    }
    engine
        .db
        .audit(
            scope,
            user.id,
            "member_renamed",
            &json!({"name":[old_name,name],"username":[old_username,user.username]}),
        )
        .await?;
    // Deleted after the group's time (10-05), as its other notices are.
    let notice = super::warnings::fading(
        Effect::new(
            "sendMessage",
            json!({
                "chat_id": scope.chat,
                "parse_mode": "HTML",
                "text": format!(
                    "👤 <a href=\"tg://user?id={}\">{}</a> {}\n{}",
                    user.id,
                    escape_html(&name),
                    lang::choose(language, "資料變更", "资料变更", "changed their profile"),
                    lines.join("\n")
                ),
            }),
        ),
        settings.notice_after,
    )?;
    engine
        .db
        .enqueue(
            &format!("{}:renamed:{}:{update}", scope.tenant, scope.chat),
            scope,
            "telegram",
            &serde_json::to_value(notice)?,
            at,
        )
        .await
}

/// The platform pins the linked channel's posts in its discussion group; undo
/// that shortly after (the pin lands with the forward) when the group asks.
pub async fn unpin_channel_post(
    engine: &Engine,
    scope: &Scope,
    message: &Message,
    at: i64,
) -> Result<()> {
    if message.extra.get("is_automatic_forward") != Some(&json!(true)) {
        return Ok(());
    }
    let settings: MemberWatch = engine.db.settings(scope, "memberwatch").await?;
    if !settings.unpin_channel {
        return Ok(());
    }
    engine
        .db
        .enqueue(
            &format!(
                "{}:unpin-forward:{}:{}",
                scope.tenant, scope.chat, message.message_id
            ),
            scope,
            "telegram",
            &serde_json::to_value(Effect::new(
                "unpinChatMessage",
                json!({"chat_id":scope.chat,"message_id":message.message_id}),
            ))?,
            at + 3,
        )
        .await
}
