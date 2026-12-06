//! 處置權限名單 (09-28 使用者逐項核對): members named in a group who, without
//! being administrators, use the reply words 警告, 封, 解, 咬他 and 撤销警告
//! there (and `警告 @someone` / `封 @someone`). Whoever operates the bot in
//! the group adds or removes them (10-10: the owners and the people they
//! authorized, `bot::standing`; the group's creator and its 全權限管理員
//! before), asked live each time; a group lists at most [`MAX_MODERATORS`].
//! A listed member needs no Telegram right, only the bot does, and acts on
//! ordinary members only: never on an administrator, nor on another listed
//! member (whoever operates the bot may act on listed members). Someone
//! listed here acts by this list wherever their own standing falls short.
//! Whoever left stays listed but acts only while in the group, whichever
//! word they say. 加白, 开门, the open/close words, the commands and every
//! setting stay with whoever operates the bot. 導入配置 carries no list, as
//! it carries no titles.
use crate::{
    bot::{
        engine::Engine,
        mentions::{self, Target},
        permission::{self, Permission},
    },
    db::Database,
    model::Scope,
    moderation::sender::SERVICE_ACCOUNTS,
};
use anyhow::{Result, ensure};
use serde_json::json;

/// Members one group may list.
pub const MAX_MODERATORS: i64 = 50;
/// A new member refused: the group already lists [`MAX_MODERATORS`].
#[derive(Debug, thiserror::Error)]
#[error("處置權限名單最多 50 人。")]
pub struct ListFull;

/// Whose authority a reply word rests on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Authority {
    /// Someone who may operate the bot (`bot::standing`), asked live; an
    /// administrator is a candidate, told when the owners gave them
    /// nothing. Acts with the bot's rights.
    Admin,
    /// A member of the group's list, who need not be an administrator.
    Listed,
}

/// Whether `user` is on this group's list.
pub async fn listed(db: &Database, scope: &Scope, user: i64) -> Result<bool> {
    let found: Option<i64> = sqlx::query_scalar(
        &db.sql("SELECT user_id FROM moderators WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_optional(&db.pool)
    .await?;
    Ok(found.is_some())
}
/// This group's list, in the order they were added.
pub async fn list(db: &Database, scope: &Scope) -> Result<Vec<i64>> {
    Ok(sqlx::query_scalar(&db.sql(
        "SELECT user_id FROM moderators WHERE tenant=? AND chat_id=? ORDER BY created_at,user_id",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_all(&db.pool)
    .await?)
}
/// Add `user`; false when already listed. A group already holding
/// [`MAX_MODERATORS`] takes nobody new ([`ListFull`]).
pub async fn add(db: &Database, scope: &Scope, user: i64, actor: i64, at: i64) -> Result<bool> {
    ensure!(
        user > 0 && !crate::moderation::sender::SERVICE_ACCOUNTS.contains(&user),
        "處置權限名單只能放成員的使用者編號。"
    );
    let mut tx = db.pool.begin().await?;
    let held: i64 =
        sqlx::query_scalar(&db.sql("SELECT COUNT(*) FROM moderators WHERE tenant=? AND chat_id=?"))
            .bind(&scope.tenant)
            .bind(scope.chat)
            .fetch_one(&mut *tx)
            .await?;
    let done = sqlx::query(&db.sql(
        "INSERT OR IGNORE INTO moderators (tenant,chat_id,user_id,added_by,created_at) VALUES (?,?,?,?,?)",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .bind(actor)
    .bind(at)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    if held >= MAX_MODERATORS {
        tx.rollback().await?;
        return Err(ListFull.into());
    }
    tx.commit().await?;
    Ok(true)
}
/// Take `user` off the list; false when not listed.
pub async fn remove(db: &Database, scope: &Scope, user: i64) -> Result<bool> {
    Ok(
        sqlx::query(&db.sql("DELETE FROM moderators WHERE tenant=? AND chat_id=? AND user_id=?"))
            .bind(&scope.tenant)
            .bind(scope.chat)
            .bind(user)
            .execute(&db.pool)
            .await?
            .rows_affected()
            == 1,
    )
}
/// This group's list with who added each and when, in the order they were
/// added: (member, added by, added at).
pub async fn entries(db: &Database, scope: &Scope) -> Result<Vec<(i64, i64, i64)>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT user_id,added_by,created_at FROM moderators WHERE tenant=? AND chat_id=? ORDER BY created_at,user_id",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_all(&db.pool)
    .await?)
}
/// What a batch of entries did to the list ([`apply`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// Members put on the list.
    pub added: Vec<i64>,
    /// Members taken off it.
    pub removed: Vec<i64>,
    /// Entries naming nobody the bot knows (an @username nobody here has
    /// posted under, a number that is no member's).
    pub unknown: Vec<String>,
    /// Entries left out because the list was full.
    pub full: Vec<String>,
}
/// Typed entries applied one by one, each `@name` or a user id: it adds;
/// a leading `-` removes. On record as `moderators_changed` when anything
/// changed (`via` the web marks it so). Whoever operates the bot here
/// ([`require_owner`], asked live) changes the list.
pub async fn apply(
    engine: &Engine,
    chat: i64,
    actor: i64,
    entries: &[String],
    at: i64,
    via: Option<&str>,
) -> Result<Applied> {
    require_owner(engine, chat, actor).await?;
    let scope = engine.scope(chat);
    let mut applied = Applied::default();
    for entry in entries {
        let (removing, who) = match entry.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, entry.as_str()),
        };
        let id = match who.strip_prefix('@') {
            Some(name) if !name.is_empty() => {
                mentions::resolve(&engine.db, &engine.tenant, Target::Username(name.into()))
                    .await?
                    .map(|u| u.id)
            }
            Some(_) => None,
            None => who.parse::<i64>().ok(),
        }
        .filter(|id| *id > 0 && !SERVICE_ACCOUNTS.contains(id));
        let Some(id) = id else {
            applied.unknown.push(entry.clone());
            continue;
        };
        if removing {
            if remove(&engine.db, &scope, id).await? {
                applied.removed.push(id);
            }
        } else {
            match add(&engine.db, &scope, id, actor, at).await {
                Ok(true) => applied.added.push(id),
                Ok(false) => {}
                Err(error) if error.is::<ListFull>() => applied.full.push(entry.clone()),
                Err(error) => return Err(error),
            }
        }
    }
    if !applied.added.is_empty() || !applied.removed.is_empty() {
        let mut record = json!({"added":applied.added,"removed":applied.removed});
        if let Some(via) = via {
            record["source"] = json!(via);
        }
        engine
            .db
            .audit(&scope, actor, "moderators_changed", &record)
            .await?;
    }
    Ok(applied)
}
/// One member taken off the list (the list's 🗑), on record as
/// `moderators_changed` (`via` the web marks it so); false when they were
/// not on it. Whoever operates the bot here (asked live) changes the list.
pub async fn remove_by(
    engine: &Engine,
    chat: i64,
    actor: i64,
    user: i64,
    via: Option<&str>,
) -> Result<bool> {
    require_owner(engine, chat, actor).await?;
    let scope = engine.scope(chat);
    let removed = remove(&engine.db, &scope, user).await?;
    if removed {
        let mut record = json!({"added":[],"removed":[user]});
        if let Some(via) = via {
            record["source"] = json!(via);
        }
        engine
            .db
            .audit(&scope, actor, "moderators_changed", &record)
            .await?;
    }
    Ok(removed)
}
/// Whoever operates the bot in the group (第一、二、四組, `bot::standing`),
/// asked live: only they change the list.
pub async fn require_owner(engine: &Engine, chat: i64, actor: i64) -> Result<()> {
    engine.require_scope(chat).await?;
    ensure!(
        engine.controls(chat, actor).await?,
        "只有業主和業主授權的人可以修改處置權限名單。"
    );
    Ok(())
}
/// A listed member's action on `target`, asked live (again just before a
/// ban or unmute is sent): still listed and in the group, the bot able to
/// restrict members when `restrict`, the target not listed. Whether the
/// target is an administrator is `permission::ensure_target`'s.
pub async fn authorize(
    engine: &Engine,
    chat: i64,
    actor: i64,
    target: i64,
    restrict: bool,
) -> Result<()> {
    engine.require_scope(chat).await?;
    let scope = engine.scope(chat);
    ensure!(
        listed(&engine.db, &scope, actor).await?,
        "你不在本群的處置權限名單裡。"
    );
    let member = |user: i64| {
        engine
            .api
            .call("getChatMember", json!({"chat_id":chat,"user_id":user}))
    };
    let (record, bot) = tokio::try_join!(member(actor), member(engine.bot_id))?;
    ensure!(present(&record), "處置權限名單的成員要在群裡才能處置。");
    if restrict {
        ensure!(
            permission::allowed(&bot, Permission::Restrict),
            "機器人在目標群組或頻道缺少執行權限。"
        );
    }
    ensure!(
        !listed(&engine.db, &scope, target).await?,
        "不能對處置權限名單裡的成員執行此操作。"
    );
    Ok(())
}
/// A member record of someone in the group now: a listed member acts only
/// from within the group.
pub(crate) fn present(member: &serde_json::Value) -> bool {
    match member["status"].as_str() {
        Some("creator" | "administrator" | "member") => true,
        Some("restricted") => member["is_member"] != false,
        _ => false,
    }
}
