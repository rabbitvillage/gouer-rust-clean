//! Actor-bound member actions. Confirmation and durable jobs commit together.
use crate::{
    bot::{
        engine::Engine,
        permission::{self, Permission},
        ui,
    },
    db::{Database, Job},
    model::{Effect, Scope, User},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sqlx::Row;

#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub id: String,
    pub scope: Scope,
    pub actor: i64,
    pub target: i64,
    pub kind: String,
    pub seconds: i64,
    pub state: String,
    pub created_at: i64,
    pub expires: i64,
    pub confirmed_at: i64,
    pub chat_label: String,
    pub target_label: String,
}
fn decode(row: sqlx::any::AnyRow) -> Result<Action> {
    Ok(Action {
        id: row.try_get("id")?,
        scope: Scope {
            tenant: row.try_get("tenant")?,
            chat: row.try_get("chat_id")?,
        },
        actor: row.try_get("actor")?,
        target: row.try_get("target")?,
        kind: row.try_get("kind")?,
        seconds: row.try_get("seconds")?,
        state: row.try_get("state")?,
        created_at: row.try_get("created_at")?,
        expires: row.try_get("expires_at")?,
        confirmed_at: row.try_get("confirmed_at")?,
        chat_label: row.try_get("chat_label")?,
        target_label: row.try_get("target_label")?,
    })
}
pub async fn get(db: &Database, tenant: &str, id: &str) -> Result<Action> {
    decode(
        sqlx::query(&db.sql("SELECT * FROM member_actions WHERE tenant=? AND id=?"))
            .bind(tenant)
            .bind(id)
            .fetch_optional(&db.pool)
            .await?
            .context("找不到成員操作紀錄。")?,
    )
}
pub fn name(user: &Value, fallback: i64) -> String {
    let full = format!(
        "{} {}",
        user["first_name"].as_str().unwrap_or_default(),
        user["last_name"].as_str().unwrap_or_default()
    );
    if full.trim().is_empty() {
        fallback.to_string()
    } else {
        ui::short(&full, 50)
    }
}
pub fn validate_duration(kind: &str, seconds: i64) -> Result<()> {
    ensure!(
        match kind {
            "mute" => (60..=365 * 86400).contains(&seconds),
            "ban" => seconds == 0 || (60..=365 * 86400).contains(&seconds),
            "unmute" | "unban" | "kick" => seconds == 0,
            _ => false,
        },
        "成員操作或時間無效。"
    );
    Ok(())
}
/// The member actions, in the panel's order.
pub const KINDS: [&str; 5] = ["mute", "unmute", "ban", "unban", "kick"];
/// Whether `kind` asks for how long first: a mute, and a ban in a
/// supergroup (a basic group bans for good only).
pub fn timed(kind: &str, supergroup: bool) -> bool {
    kind == "mute" || (kind == "ban" && supergroup)
}
/// One member as the member panel shows them (網頁後台 補五十五 shows the
/// same): their name, their status, and the actions that apply to them now.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    /// The group's title, as the panel's lookup has it.
    pub chat_title: String,
    /// A supergroup (mutes and timed bans); otherwise a basic group.
    pub supergroup: bool,
    pub name: String,
    pub username: Option<String>,
    /// Telegram's status for them (`creator`, `administrator`, `member`,
    /// `restricted`, `left`, `kicked`), `unknown` when it said none.
    pub status: String,
    /// Of [`KINDS`]: none for the actor themselves, the bot, an
    /// administrator, or a status no action fits.
    pub actions: Vec<&'static str>,
}
/// The member panel's view of `target` in `chat` for `actor`: a view, so
/// management rights, the group and the member all from the short-lived
/// cache, asked at once. The actions it offers are checked live again when
/// one is confirmed.
pub async fn card(engine: &Engine, chat: i64, actor: i64, target: i64) -> Result<Card> {
    ensure!(target > 0, "請輸入有效的使用者識別碼。");
    let (manage, info, member) = tokio::join!(
        engine.require_manage_as(chat, actor, false),
        engine.chat_as(chat, false),
        engine.member_as(chat, target, false)
    );
    manage?;
    let info = info?;
    ensure!(
        matches!(info["type"].as_str(), Some("group" | "supergroup")),
        "成員管理只適用於群組。"
    );
    let member = member?;
    ensure!(
        member["user"]["id"].as_i64() == Some(target),
        "無法確認目標成員身分。"
    );
    let supergroup = info["type"] == "supergroup";
    let actions = if target != actor && target != engine.bot_id {
        KINDS
            .into_iter()
            .filter(|kind| {
                applicable(kind, &member) && (supergroup || !matches!(*kind, "mute" | "unmute"))
            })
            .collect()
    } else {
        vec![]
    };
    Ok(Card {
        chat_title: info["title"].as_str().unwrap_or_default().to_owned(),
        supergroup,
        name: name(&member["user"], target),
        username: member["user"]["username"]
            .as_str()
            .filter(|u| !u.is_empty())
            .map(str::to_owned),
        status: member["status"].as_str().unwrap_or("unknown").to_owned(),
        actions,
    })
}
pub fn applicable(kind: &str, member: &Value) -> bool {
    let present = member["status"] == "member"
        || (member["status"] == "restricted" && member["is_member"] == true);
    match kind {
        "mute" | "kick" => present,
        "unmute" => member["status"] == "restricted" && member["is_member"] == true,
        "ban" => matches!(
            member["status"].as_str(),
            Some("member" | "restricted" | "left")
        ),
        "unban" => member["status"] == "kicked",
        _ => false,
    }
}
/// Every check before a member action, asked live: for confirming it.
pub async fn authorize(
    engine: &Engine,
    chat: i64,
    actor: i64,
    target: i64,
    kind: &str,
    seconds: i64,
) -> Result<(Value, Value)> {
    authorize_as(engine, chat, actor, target, kind, seconds, true).await
}
/// The same checks from the short-lived cache: for offering durations and
/// recording a proposal. `confirm` repeats them live before anything is sent.
pub async fn authorize_view(
    engine: &Engine,
    chat: i64,
    actor: i64,
    target: i64,
    kind: &str,
    seconds: i64,
) -> Result<(Value, Value)> {
    authorize_as(engine, chat, actor, target, kind, seconds, false).await
}
async fn authorize_as(
    engine: &Engine,
    chat: i64,
    actor: i64,
    target: i64,
    kind: &str,
    seconds: i64,
    live: bool,
) -> Result<(Value, Value)> {
    validate_duration(kind, seconds)?;
    // Four independent lookups in one round trip's time; the answers are
    // still judged in the original order, so the first failing check speaks.
    let (manage, pair, info, member) = tokio::join!(
        engine.require_manage_as(chat, actor, live),
        engine.require_bot_as(chat, Permission::Restrict, live),
        engine.chat_as(chat, live),
        engine.member_as(chat, target, live)
    );
    manage?;
    pair?;
    ensure!(
        target > 0 && target != actor && target != engine.bot_id,
        "不能對自己或本機器人執行此操作。"
    );
    let info = info?;
    ensure!(
        matches!(info["type"].as_str(), Some("group" | "supergroup")),
        "成員管理只適用於群組。"
    );
    if matches!(kind, "mute" | "unmute") || (kind == "ban" && seconds > 0) {
        ensure!(info["type"] == "supergroup", "禁言或限時封禁需要超級群組。");
    }
    let member = member?;
    ensure!(
        member["user"]["id"].as_i64() == Some(target),
        "無法確認目標成員身分。"
    );
    ensure!(
        !permission::allowed(&member, Permission::Manage),
        "不能對群組管理員執行此操作。"
    );
    // 保護名單 (10-26): never banned, removed or muted.
    if matches!(kind, "mute" | "ban" | "kick") {
        engine.ensure_unprotected(target).await?;
    }
    ensure!(
        applicable(kind, &member),
        "成員狀態已改變，請返回成員面板重新選擇。"
    );
    Ok((info, member))
}
#[allow(clippy::too_many_arguments)]
pub async fn propose(
    engine: &Engine,
    chat: i64,
    actor: i64,
    target: i64,
    kind: &str,
    seconds: i64,
    request: &str,
    at: i64,
) -> Result<Action> {
    let (info, member) = authorize_view(engine, chat, actor, target, kind, seconds).await?;
    let id = super::reaction::key(&format!(
        "{}:{chat}:{actor}:{target}:{kind}:{seconds}:{request}",
        engine.tenant
    ));
    sqlx::query(&engine.db.sql("INSERT OR IGNORE INTO member_actions (id,tenant,chat_id,actor,target,kind,seconds,state,created_at,expires_at,chat_label,target_label) VALUES (?,?,?,?,?,?,?,'pending',?,?,?,?)"))
        .bind(&id).bind(&engine.tenant).bind(chat).bind(actor).bind(target).bind(kind).bind(seconds)
        .bind(at).bind(at.checked_add(300).context("invalid action time")?)
        .bind(ui::short(info["title"].as_str().unwrap_or_default(),80)).bind(name(&member["user"],target))
        .execute(&engine.db.pool).await?;
    get(&engine.db, &engine.tenant, &id).await
}
/// Where a confirmation comes from: the member menu in Telegram, or (補五十五)
/// the web page, whose actions say so on the moderation log.
pub const SOURCES: [&str; 2] = ["menu", "web"];
pub async fn confirm(
    engine: &Engine,
    id: &str,
    actor: i64,
    cancel: bool,
    at: i64,
) -> Result<Action> {
    confirm_from(engine, id, actor, cancel, at, "menu").await
}
/// `confirm`, from `source` (one of [`SOURCES`]): an action confirmed on
/// the web page goes on the moderation log as the web's, and its audit
/// record says so.
pub async fn confirm_from(
    engine: &Engine,
    id: &str,
    actor: i64,
    cancel: bool,
    at: i64,
    source: &str,
) -> Result<Action> {
    ensure!(SOURCES.contains(&source), "invalid confirmation source");
    let item = get(&engine.db, &engine.tenant, id).await?;
    ensure!(item.actor == actor, "請由發起確認的管理員操作。");
    if !cancel && item.state == "pending" {
        ensure!(item.expires > at, "成員操作確認已逾時，請重新選擇。");
        // Includes the live management check.
        authorize(
            engine,
            item.scope.chat,
            actor,
            item.target,
            &item.kind,
            item.seconds,
        )
        .await?;
    } else {
        engine.require_manage(item.scope.chat, actor).await?;
    }
    let db = &engine.db;
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql("UPDATE member_actions SET state=state WHERE tenant=? AND id=?"))
        .bind(&engine.tenant)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let mut current = decode(
        sqlx::query(&db.sql("SELECT * FROM member_actions WHERE tenant=? AND id=?"))
            .bind(&engine.tenant)
            .bind(id)
            .fetch_one(&mut *tx)
            .await?,
    )?;
    // State may change concurrently; the target and scope checked above may not.
    let mut checked = item.clone();
    checked.state.clone_from(&current.state);
    checked.confirmed_at = current.confirmed_at;
    ensure!(current == checked, "成員操作紀錄已改變，請重新選擇。");
    if (!cancel && current.state == "confirmed") || (cancel && current.state == "cancelled") {
        tx.commit().await?;
        return Ok(current);
    }
    ensure!(current.state == "pending", "成員操作已取消或已確認。");
    ensure!(
        cancel || current.expires > at,
        "成員操作確認已逾時，請重新選擇。"
    );
    current.state = if cancel { "cancelled" } else { "confirmed" }.into();
    current.confirmed_at = if cancel { 0 } else { at };
    if !cancel {
        let effects = super::manual::confirmed_effects_from(&current, source)?;
        db.enqueue_effects_tx(
            &mut tx,
            &format!("member:{}", current.id),
            &engine.tenant,
            &effects,
            at,
        )
        .await?;
    }
    sqlx::query(
        &db.sql("UPDATE member_actions SET state=?,confirmed_at=? WHERE tenant=? AND id=?"),
    )
    .bind(&current.state)
    .bind(current.confirmed_at)
    .bind(&engine.tenant)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(&db.sql("INSERT OR IGNORE INTO audit_log (id,tenant,chat_id,user_id,action,body,created_at) VALUES (?,?,?,?,?,?,?)"))
        .bind(format!("member:{id}")).bind(&engine.tenant).bind(current.scope.chat).bind(actor)
        .bind(if cancel {"member_action_cancelled"} else {"member_action_confirmed"})
        .bind({
            let mut body = json!({"target":current.target,"kind":current.kind,"seconds":current.seconds,"request":id});
            if source != "menu" {
                body["source"] = json!(source);
            }
            body.to_string()
        })
        .bind(at).execute(&mut *tx).await?;
    tx.commit().await?;
    if !cancel {
        // The target's status is about to change; the next panel asks again.
        engine.lookups.forget(current.scope.chat, current.target);
    }
    Ok(current)
}
pub async fn check_job(engine: &Engine, job: &Job, effect: &Effect, id: &str) -> Result<Action> {
    let item = get(&engine.db, &job.tenant, id).await?;
    ensure!(
        item.state == "confirmed"
            && item.scope.chat == job.chat
            && item.scope.tenant == engine.tenant,
        "unconfirmed member action"
    );
    // As confirmed from the member menu, or from the web page (whose first
    // effect carries its entry for the moderation log).
    let mut matched = false;
    for source in SOURCES {
        let expected = super::manual::confirmed_effects_from(&item, source)?;
        matched |= expected
            .iter()
            .enumerate()
            .any(|(i, e)| job.id == format!("member:{id}:{i:04}") && e == effect);
    }
    ensure!(matched, "member action payload mismatch");
    Ok(item)
}
pub async fn jobs(db: &Database, item: &Action) -> Result<Vec<(String, String)>> {
    Ok(sqlx::query_as(
        &db.sql("SELECT state,result FROM jobs WHERE tenant=? AND id IN (?,?) ORDER BY id"),
    )
    .bind(&item.scope.tenant)
    .bind(format!("member:{}:0000", item.id))
    .bind(format!("member:{}:0001", item.id))
    .fetch_all(&db.pool)
    .await?)
}
pub async fn history(db: &Database, scope: &Scope, actor: i64, page: usize) -> Result<Vec<Action>> {
    ensure!(page <= 1000, "頁碼無效。");
    sqlx::query(&db.sql("SELECT * FROM member_actions WHERE tenant=? AND chat_id=? AND actor=? ORDER BY created_at DESC,id DESC LIMIT 9 OFFSET ?"))
        .bind(&scope.tenant).bind(scope.chat).bind(actor).bind((page*8) as i64)
        .fetch_all(&db.pool).await?.into_iter().map(decode).collect()
}
/// How many member actions `actor` proposed in this chat ([`history`]'s).
pub async fn history_count(db: &Database, scope: &Scope, actor: i64) -> Result<i64> {
    Ok(sqlx::query_scalar(
        &db.sql("SELECT COUNT(*) FROM member_actions WHERE tenant=? AND chat_id=? AND actor=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(actor)
    .fetch_one(&db.pool)
    .await?)
}
/// Only people observed in this chat; never an account-wide address book.
pub async fn recent(
    db: &Database,
    scope: &Scope,
    actor: i64,
    bot: i64,
    page: usize,
) -> Result<Vec<(i64, String)>> {
    ensure!(page <= 1000, "頁碼無效。");
    Ok(seen(db, scope, (actor, bot), (page as i64) * 8, 9, None)
        .await?
        .into_iter()
        .map(|person| (person.id, person.name))
        .collect())
}
/// One person observed in a chat, as the member list shows them.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub id: i64,
    /// As [`name`] says it (the id when they have none).
    pub name: String,
    pub username: Option<String>,
    /// When they last posted, joined or left here.
    pub latest: i64,
}
/// The people observed in this chat (their messages, their visits), the
/// latest first, `limit` of them after the first `offset`; never the actor
/// (`people.0`) or the bot (`people.1`). With `search` (網頁後台 補五十五),
/// only those whose name, @username or id holds it, as far as the first
/// [`SEARCHED`] candidates go.
pub async fn seen(
    db: &Database,
    scope: &Scope,
    people: (i64, i64),
    offset: i64,
    limit: i64,
    search: Option<&str>,
) -> Result<Vec<Seen>> {
    let wanted = search
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());
    let (filter, window) = match &wanted {
        // A rough cut in the database (the stored records hold the names),
        // the exact match here.
        Some(_) => (
            " AND (LOWER(COALESCE(u.body,'')) LIKE ? ESCAPE '\\' OR LOWER(COALESCE(v.body,'')) LIKE ? ESCAPE '\\' OR CAST(seen.user_id AS VARCHAR(24)) LIKE ? ESCAPE '\\')",
            (0, SEARCHED),
        ),
        None => ("", (offset.max(0), limit.max(0))),
    };
    let sql = db.sql(&format!("SELECT seen.user_id,seen.latest,u.body,v.body FROM (SELECT user_id,MAX(seen_at) AS latest FROM (SELECT user_id,sent_at AS seen_at FROM message_history WHERE tenant=? AND chat_id=? UNION ALL SELECT user_id,event_at AS seen_at FROM member_visits WHERE tenant=? AND chat_id=?) events GROUP BY user_id) seen LEFT JOIN users u ON u.tenant=? AND u.user_id=seen.user_id LEFT JOIN member_visits v ON v.tenant=? AND v.chat_id=? AND v.user_id=seen.user_id WHERE seen.user_id>0 AND seen.user_id<>? AND seen.user_id<>?{filter} ORDER BY seen.latest DESC,seen.user_id LIMIT ? OFFSET ?"));
    let mut query = sqlx::query_as::<_, (i64, i64, Option<String>, Option<String>)>(&sql)
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(&scope.tenant)
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(people.0)
        .bind(people.1);
    if let Some(wanted) = &wanted {
        // The records hold an @username without its `@`.
        let pattern = format!(
            "%{}%",
            wanted
                .trim_start_matches('@')
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        query = query
            .bind(pattern.clone())
            .bind(pattern.clone())
            .bind(pattern);
    }
    let rows = query
        .bind(window.1)
        .bind(window.0)
        .fetch_all(&db.pool)
        .await?;
    let people = rows.into_iter().map(|(id, latest, user, visit)| {
        let user = user
            .and_then(|s| serde_json::from_str::<User>(&s).ok())
            .or_else(|| {
                visit
                    .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                    .and_then(|v| serde_json::from_value(v["user"].clone()).ok())
            });
        let value = user.as_ref().and_then(|u| serde_json::to_value(u).ok());
        Seen {
            id,
            name: value
                .as_ref()
                .map(|u| name(u, id))
                .unwrap_or_else(|| id.to_string()),
            username: user.map(|u| u.username).filter(|u| !u.is_empty()),
            latest,
        }
    });
    Ok(match wanted {
        None => people.collect(),
        Some(wanted) => people
            .filter(|p| {
                p.name.to_lowercase().contains(&wanted)
                    || p.id.to_string().contains(&wanted)
                    || p.username
                        .as_ref()
                        .is_some_and(|u| format!("@{}", u.to_lowercase()).contains(wanted.as_str()))
            })
            .skip(offset.max(0) as usize)
            .take(limit.max(0) as usize)
            .collect(),
    })
}
/// How many candidates a search looks through.
pub const SEARCHED: i64 = 500;
/// How many people [`seen`] lists here without a search.
pub async fn seen_count(db: &Database, scope: &Scope, people: (i64, i64)) -> Result<i64> {
    Ok(sqlx::query_scalar(&db.sql("SELECT COUNT(*) FROM (SELECT user_id FROM (SELECT user_id FROM message_history WHERE tenant=? AND chat_id=? UNION ALL SELECT user_id FROM member_visits WHERE tenant=? AND chat_id=?) events GROUP BY user_id) seen WHERE seen.user_id>0 AND seen.user_id<>? AND seen.user_id<>?"))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(people.0)
        .bind(people.1)
        .fetch_one(&db.pool)
        .await?)
}
