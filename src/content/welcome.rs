//! Track one visit per member so join service messages and member updates share a welcome.
use super::{delivery::AfterSend, message::Welcome};
use crate::{
    db::Database,
    model::{Effect, Scope, User},
};
use anyhow::{Context, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{Any, Transaction};

#[derive(Clone, Debug)]
pub struct Visit {
    pub cycle: String,
    pub arrived: bool,
    pub ready: bool,
}
#[allow(clippy::too_many_arguments)]
pub async fn observe(
    db: &Database,
    scope: &Scope,
    user: &User,
    title: &str,
    event_at: i64,
    event_id: i64,
    request: bool,
) -> Result<Option<Visit>> {
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql("INSERT OR IGNORE INTO member_visits (tenant,chat_id,user_id,cycle,event_at,event_id,present,body) VALUES (?,?,?,'',0,0,0,'{}')"))
        .bind(&scope.tenant).bind(scope.chat).bind(user.id).execute(&mut *tx).await?;
    sqlx::query(&db.sql(
        "UPDATE member_visits SET event_at=event_at WHERE tenant=? AND chat_id=? AND user_id=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user.id)
    .execute(&mut *tx)
    .await?;
    let (mut cycle,date,id,present,arrived,ready):(String,i64,i64,i64,i64,i64)=sqlx::query_as(&db.sql("SELECT cycle,event_at,event_id,present,arrived,ready FROM member_visits WHERE tenant=? AND chat_id=? AND user_id=?"))
        .bind(&scope.tenant).bind(scope.chat).bind(user.id).fetch_one(&mut *tx).await?;
    if (event_at, event_id) < (date, id) {
        return Ok(None);
    }
    let fresh = present == 0;
    if fresh {
        let hash = Sha256::digest(format!(
            "{}:{}:{}:{event_at}:{event_id}",
            scope.tenant, scope.chat, user.id
        ));
        cycle = hash[..12].iter().map(|b| format!("{b:02x}")).collect();
    }
    let arrived = !request || (!fresh && arrived == 1);
    let ready = !fresh && ready == 1;
    sqlx::query(&db.sql("UPDATE member_visits SET cycle=?,event_at=?,event_id=?,present=1,arrived=?,ready=?,body=? WHERE tenant=? AND chat_id=? AND user_id=?"))
        .bind(&cycle).bind(event_at).bind(event_id).bind(i64::from(arrived)).bind(i64::from(ready)).bind(json!({"user":user,"title":title}).to_string())
        .bind(&scope.tenant).bind(scope.chat).bind(user.id).execute(&mut *tx).await?;
    // Statistics and invites (09-26): one join per visit, whichever of the
    // join notices arrives first; a pending join request is not a join yet.
    if arrived {
        sqlx::query(&db.sql("INSERT OR IGNORE INTO member_events (tenant,chat_id,user_id,cycle,kind,at) VALUES (?,?,?,?,'join',?)"))
            .bind(&scope.tenant).bind(scope.chat).bind(user.id).bind(&cycle).bind(event_at)
            .execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(Some(Visit {
        cycle,
        arrived,
        ready,
    }))
}
/// The visit a leave ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Left {
    /// When that visit began.
    pub joined: i64,
    pub cycle: String,
}
/// Record a leave. Returns the visit it ends, if the member was present
/// (闪退屏蔽 measures the stay; a repeated leave event returns none).
pub async fn leave(
    db: &Database,
    scope: &Scope,
    user: i64,
    event_at: i64,
    event_id: i64,
) -> Result<Option<Left>> {
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql("INSERT OR IGNORE INTO member_visits (tenant,chat_id,user_id,cycle,event_at,event_id,present,body) VALUES (?,?,?,'',?,?,0,'{}')"))
        .bind(&scope.tenant).bind(scope.chat).bind(user).bind(event_at).bind(event_id).execute(&mut *tx).await?;
    let before: Option<(i64, i64, String)> = sqlx::query_as(&db.sql(
        "SELECT present,event_at,cycle FROM member_visits WHERE tenant=? AND chat_id=? AND user_id=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    let changed = sqlx::query(&db.sql("UPDATE member_visits SET present=0,event_at=?,event_id=? WHERE tenant=? AND chat_id=? AND user_id=? AND (event_at<? OR (event_at=? AND event_id<=?))"))
        .bind(event_at).bind(event_id).bind(&scope.tenant).bind(scope.chat).bind(user).bind(event_at).bind(event_at).bind(event_id).execute(&mut *tx).await?;
    let left = before
        .filter(|(present, joined, _)| {
            *present == 1 && *joined <= event_at && changed.rows_affected() == 1
        })
        .map(|(_, joined, cycle)| Left { joined, cycle });
    if let Some(visit) = &left {
        sqlx::query(&db.sql("INSERT OR IGNORE INTO member_events (tenant,chat_id,user_id,cycle,kind,at) VALUES (?,?,?,?,'leave',?)"))
            .bind(&scope.tenant).bind(scope.chat).bind(user).bind(&visit.cycle).bind(event_at)
            .execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(left)
}
/// When the member joined this group this time (09-28, the card's 进群时间):
/// only while they are here and actually in (a pending join request is not a
/// join); `None` for members who were here before the bot, or who left.
pub async fn joined_at(db: &Database, scope: &Scope, user: i64) -> Result<Option<i64>> {
    let at: Option<i64> = sqlx::query_scalar(&db.sql(
        "SELECT event_at FROM member_visits WHERE tenant=? AND chat_id=? AND user_id=? AND present=1 AND arrived=1",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_optional(&db.pool)
    .await?;
    Ok(at.filter(|at| *at > 0))
}
/// The member's visit while it goes on: its cycle, and whether they are in
/// (a join request still waiting is not). `None` when they are neither here
/// nor asking.
pub async fn present(db: &Database, scope: &Scope, user: i64) -> Result<Option<(String, bool)>> {
    let row: Option<(String, i64)> = sqlx::query_as(&db.sql(
        "SELECT cycle,arrived FROM member_visits WHERE tenant=? AND chat_id=? AND user_id=? AND present=1",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_optional(&db.pool)
    .await?;
    Ok(row
        .filter(|(cycle, _)| !cycle.is_empty())
        .map(|(cycle, arrived)| (cycle, arrived == 1)))
}
pub async fn current(db: &Database, scope: &Scope, user: i64, cycle: &str) -> Result<bool> {
    matches_visit(db, scope, user, cycle, false).await
}
/// A completed kick may unban a member after the associated leave event.
/// It must still belong to the same visit; a later join invalidates it.
pub async fn matches_visit(
    db: &Database,
    scope: &Scope,
    user: i64,
    cycle: &str,
    allow_left: bool,
) -> Result<bool> {
    let found: Option<i64> = sqlx::query_scalar(&db.sql(
        "SELECT present FROM member_visits WHERE tenant=? AND chat_id=? AND user_id=? AND cycle=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .bind(cycle)
    .fetch_optional(&db.pool)
    .await?;
    Ok(found.is_some_and(|present| present == 1 || allow_left))
}
pub async fn ready(db: &Database, scope: &Scope, user: i64, cycle: &str, at: i64) -> Result<()> {
    let mut tx = db.pool.begin().await?;
    ready_tx(db, &mut tx, scope, user, cycle, at).await?;
    tx.commit().await?;
    Ok(())
}
pub async fn ready_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    user: i64,
    cycle: &str,
    at: i64,
) -> Result<()> {
    let changed=sqlx::query(&db.sql("UPDATE member_visits SET ready=1 WHERE tenant=? AND chat_id=? AND user_id=? AND cycle=? AND present=1"))
        .bind(&scope.tenant).bind(scope.chat).bind(user).bind(cycle).execute(&mut **tx).await?;
    if changed.rows_affected() == 0 {
        return Ok(());
    }
    let body: String = sqlx::query_scalar(
        &db.sql("SELECT body FROM member_visits WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_one(&mut **tx)
    .await?;
    let body: serde_json::Value = serde_json::from_str(&body)?;
    let settings: Welcome = db.settings_tx(tx, scope, "welcome").await?;
    // 防洪排隊 (10-01): no welcome each while a flood is on; the queue's
    // notice speaks to the newcomers instead.
    if !settings.enabled || crate::floodgate::quiet(scope, at) {
        return Ok(());
    }
    let user: User = serde_json::from_value(body["user"].clone())?;
    let mut effect = settings.render(
        scope.chat,
        Some(&user),
        body["title"].as_str().unwrap_or(""),
    )?;
    effect.body["_member_visit"] = json!({"user":user.id,"cycle":cycle});
    AfterSend {
        welcome: true,
        delete_previous: settings.delete_previous,
        delete_after: settings.delete_after,
        ..Default::default()
    }
    .attach(&mut effect)?;
    db.enqueue_tx(
        tx,
        &format!("{}:welcome:{}:{cycle}", scope.tenant, scope.chat),
        &scope.tenant,
        scope.chat,
        "telegram",
        &serde_json::to_value(effect)?,
        at,
    )
    .await?;
    Ok(())
}
pub fn approve(scope: &Scope, user: i64, cycle: &str) -> Result<Effect> {
    let mut effect = Effect::new(
        "approveChatJoinRequest",
        json!({"chat_id":scope.chat,"user_id":user,"_member_visit":{"user":user,"cycle":cycle}}),
    );
    AfterSend {
        welcome_user: Some(user),
        visit: cycle.into(),
        ..Default::default()
    }
    .attach(&mut effect)?;
    Ok(effect)
}
pub fn visit_guard(effect: &Effect) -> Result<Option<(i64, &str)>> {
    effect
        .body
        .get("_member_visit")
        .map(|v| {
            Ok((
                v["user"].as_i64().context("missing visit user")?,
                v["cycle"].as_str().context("missing visit cycle")?,
            ))
        })
        .transpose()
}
