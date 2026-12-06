//! Persistent content drafts and schedules. All mutations compare the editor's revision.
use super::{
    message::{Content, Keyword},
    schedule::{Announcement, Schedule},
};
use crate::{
    db::Database,
    engagement::lottery::{self, Lottery},
    model::{Effect, Scope, User},
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Any, Row, Transaction};

#[derive(Clone, Debug)]
pub struct Record {
    pub id: String,
    pub scope: Scope,
    pub owner: i64,
    pub kind: String,
    pub body: Value,
    pub revision: i64,
    pub state: String,
    pub next_due: i64,
    pub last_run: i64,
}
impl Record {
    pub fn title(&self) -> &str {
        self.body["title"].as_str().unwrap_or("未命名")
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Material {
    pub id: String,
    pub title: String,
    pub enabled: bool,
    pub keywords: Vec<String>,
    pub content: Content,
}

fn decode(row: sqlx::any::AnyRow) -> Result<Record> {
    Ok(Record {
        id: row.try_get("id")?,
        scope: Scope {
            tenant: row.try_get("tenant")?,
            chat: row.try_get("chat_id")?,
        },
        owner: row.try_get("owner_id")?,
        kind: row.try_get("kind")?,
        body: serde_json::from_str(&row.try_get::<String, _>("body")?)?,
        revision: row.try_get("revision")?,
        state: row.try_get("state")?,
        next_due: row.try_get("next_due_at")?,
        last_run: row.try_get("last_run_at")?,
    })
}
pub async fn get(db: &Database, tenant: &str, id: &str) -> Result<Record> {
    let row = sqlx::query(&db.sql("SELECT * FROM content_library WHERE tenant=? AND id=?"))
        .bind(tenant)
        .bind(id)
        .fetch_optional(&db.pool)
        .await?
        .context("項目不存在。")?;
    decode(row)
}
pub async fn list(
    db: &Database,
    scope: &Scope,
    kind: &str,
    owner: i64,
    page: usize,
) -> Result<Vec<Record>> {
    if page > 10000 {
        bail!("頁碼無效。");
    }
    // Scheduled posts are numbered (消息 1, 消息 2…) in creation order, so a new
    // one is appended, and keyword replies as they are (回覆 1, 回覆 2…, 10-04);
    // other lists show the newest first.
    let order = if numbered(kind) {
        "created_at,id"
    } else {
        "created_at DESC,id"
    };
    let rows = sqlx::query(&db.sql(&format!("SELECT * FROM content_library WHERE tenant=? AND chat_id=? AND kind=? AND (kind<>'mat' OR owner_id=?) AND state<>'archived' ORDER BY {order} LIMIT 11 OFFSET ?")))
        .bind(&scope.tenant).bind(scope.chat).bind(kind).bind(owner).bind((page*10) as i64).fetch_all(&db.pool).await?;
    rows.into_iter().map(decode).collect()
}
/// Every record of `kind` that is not deleted, in the list's order (the
/// web page's list: no pages), at most [`LIST_ALL`].
pub async fn list_all(db: &Database, scope: &Scope, kind: &str, owner: i64) -> Result<Vec<Record>> {
    let order = if numbered(kind) {
        "created_at,id"
    } else {
        "created_at DESC,id"
    };
    let rows = sqlx::query(&db.sql(&format!("SELECT * FROM content_library WHERE tenant=? AND chat_id=? AND kind=? AND (kind<>'mat' OR owner_id=?) AND state<>'archived' ORDER BY {order} LIMIT ?")))
        .bind(&scope.tenant).bind(scope.chat).bind(kind).bind(owner).bind(LIST_ALL).fetch_all(&db.pool).await?;
    rows.into_iter().map(decode).collect()
}
/// The kinds whose list is numbered rows (定時消息, and 關鍵詞回覆 since
/// 10-04: the 業主 wanted its list managed as scheduled posts are): each item
/// keeps its number, 新增 appends one and the list stays open.
pub fn numbered(kind: &str) -> bool {
    matches!(kind, "ann" | "kw")
}
/// Scheduled posts a chat may keep (not counting deleted ones, 09-28).
pub const MAX_POSTS: i64 = 100;
/// Records the web page lists at once (網頁後台原生改版, 10-21): a chat's
/// keyword replies, lotteries or a person's materials, every one.
pub const LIST_ALL: i64 = 500;

tokio::task_local! {
    /// Where a change comes from when it is not Telegram (`web` for the web
    /// page, 10-21): the content records it writes say so (`source`).
    pub static SOURCE: &'static str;
}
/// The source of the change being made (see [`SOURCE`]), if not Telegram.
pub fn source() -> Option<&'static str> {
    SOURCE.try_with(|source| *source).ok()
}
/// An audit record's body with its [`source`], when there is one.
pub fn sourced(mut body: Value) -> Value {
    if let Some(source) = source()
        && body.is_object()
    {
        body["source"] = json!(source);
    }
    body
}
/// A record's id: the same request (one click, one message) always names the
/// same record, so a repeated delivery creates it once.
fn record_id(tenant: &str, kind: &str, identity: i64, owner: i64, request: &str) -> String {
    let digest = Sha256::digest(format!("{tenant}:{kind}:{identity}:{owner}:{request}"));
    digest[..12]
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect::<String>()
}
/// A new scheduled post with `content`: off, hourly from an hour after `at`,
/// unnamed (名稱:-, like the reference bot).
pub fn new_post(id: &str, content: Content, at: i64) -> Result<Value> {
    let mut body = serde_json::to_value(Announcement {
        id: id.to_owned(),
        enabled: false,
        schedule: Schedule::Interval {
            seconds: 3600,
            origin: at + 3600,
        },
        content,
        delete_previous: false,
        delete_previous_delay: 0,
        pin: false,
        window: None,
        starts_at: 0,
        ends_at: 0,
    })?;
    body["title"] = json!("");
    Ok(body)
}
/// 新增 on a page: [`create`], but a scheduled post only while the chat
/// keeps fewer than [`MAX_POSTS`] (a repeated click finds its post there).
pub async fn create_capped(
    db: &Database,
    scope: &Scope,
    kind: &str,
    owner: i64,
    request: &str,
    at: i64,
) -> Result<Record> {
    if kind == "ann" {
        let identity = super::migration::identity(db, &scope.tenant, scope.chat).await?;
        let id = record_id(&scope.tenant, kind, identity, owner, request);
        let kept: Vec<String> = sqlx::query_scalar(&db.sql(
            "SELECT id FROM content_library WHERE tenant=? AND chat_id=? AND kind='ann' AND state<>'archived'",
        ))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .fetch_all(&db.pool)
        .await?;
        if kept.iter().filter(|v| **v != id).count() as i64 >= MAX_POSTS {
            bail!("定時消息已達 100 則上限，請先刪除一些。");
        }
    }
    create(db, scope, kind, owner, request, at).await
}
pub async fn create(
    db: &Database,
    scope: &Scope,
    kind: &str,
    owner: i64,
    request: &str,
    at: i64,
) -> Result<Record> {
    let identity = super::migration::identity(db, &scope.tenant, scope.chat).await?;
    let id = record_id(&scope.tenant, kind, identity, owner, request);
    let mut body = match kind {
        "kw" => serde_json::to_value(Keyword {
            id: id.clone(),
            exact: true,
            ..Default::default()
        })?,
        "ann" => new_post(&id, Content::default(), at)?,
        "mat" => serde_json::to_value(Material {
            id: id.clone(),
            ..Default::default()
        })?,
        "lot" => serde_json::to_value(Lottery {
            id: id.clone(),
            ..Default::default()
        })?,
        _ => bail!("未知內容種類。"),
    };
    let (language, timezone) = db.preferences(&scope.tenant, owner).await?;
    if kind == "lot" {
        body["language"] = json!(language);
        body["timezone"] = json!(timezone);
    }
    // The first name is in its creator's language (09-29: it was
    // Traditional for everyone).
    let choose = |a, b, c| crate::bot::lang::choose(&language, a, b, c);
    body["title"] = json!(match kind {
        "kw" => choose("關鍵字回覆", "关键词回复", "Keyword reply"),
        // Scheduled posts start unnamed, like the reference bot (名稱:-).
        "ann" => "",
        "mat" => choose("快速發布素材", "快速发布素材", "Quick post"),
        _ => choose("群組抽獎", "群组抽奖", "Group lottery"),
    });
    let place = if kind == "ann" {
        next_place(db, &db.pool, scope, at).await?
    } else {
        at
    };
    sqlx::query(&db.sql("INSERT OR IGNORE INTO content_library (tenant,id,chat_id,owner_id,kind,body,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?)"))
        .bind(&scope.tenant).bind(&id).bind(scope.chat).bind(owner).bind(kind).bind(serde_json::to_string(&body)?).bind(place).bind(at).execute(&db.pool).await?;
    get(db, &scope.tenant, &id).await
}
/// Where a chat's next scheduled post goes in the list (`created_at`):
/// after its newest, which a batch numbers a few seconds ahead of the clock,
/// so 消息 N keeps the order the posts were made in and 新增 lands last
/// (09-29 review).
async fn next_place<'c>(
    db: &Database,
    executor: impl sqlx::Executor<'c, Database = Any>,
    scope: &Scope,
    at: i64,
) -> Result<i64> {
    let newest: i64 = sqlx::query_scalar(&db.sql(
        "SELECT COALESCE(MAX(created_at),0) FROM content_library WHERE tenant=? AND chat_id=? AND kind='ann'",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_one(executor)
    .await?;
    Ok(at.max(newest + 1))
}
/// A chat's scheduled posts that are not deleted, numbered (消息 1, 消息 2…)
/// in this order, as the list shows them.
pub async fn list_posts(db: &Database, scope: &Scope) -> Result<Vec<Record>> {
    let rows = sqlx::query(&db.sql("SELECT * FROM content_library WHERE tenant=? AND chat_id=? AND kind='ann' AND state<>'archived' ORDER BY created_at,id LIMIT 200"))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .fetch_all(&db.pool)
        .await?;
    rows.into_iter().map(decode).collect()
}
/// Several scheduled posts at once (批量工具, 09-28), all switched off: each
/// item is a post body and the request naming it, so a repeated delivery
/// creates nothing twice. All or none: past [`MAX_POSTS`] nothing is created.
/// They come after the chat's newest post, in the order given, so 消息 N
/// follows the order they were sent even within one second.
pub async fn create_posts(
    db: &Database,
    scope: &Scope,
    owner: i64,
    items: &[(Value, String)],
    at: i64,
) -> Result<Vec<String>> {
    // SQLite has one connection: everything read through the pool comes
    // before the transaction takes it.
    let identity = super::migration::identity(db, &scope.tenant, scope.chat).await?;
    let ids: Vec<String> = items
        .iter()
        .map(|(_, request)| record_id(&scope.tenant, "ann", identity, owner, request))
        .collect();
    let mut bodies = vec![];
    for ((body, _), id) in items.iter().zip(&ids) {
        let mut body = body.clone();
        body["id"] = json!(id);
        body["enabled"] = json!(false);
        validate("ann", &body, false, at)?;
        bodies.push(serde_json::to_string(&body)?);
    }
    let mut tx = db.pool.begin().await?;
    let kept: Vec<String> = sqlx::query_scalar(&db.sql(
        "SELECT id FROM content_library WHERE tenant=? AND chat_id=? AND kind='ann' AND state<>'archived'",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_all(&mut *tx)
    .await?;
    let others = kept.iter().filter(|id| !ids.contains(id)).count();
    if (others + ids.len()) as i64 > MAX_POSTS {
        bail!("定時消息已達 100 則上限，請先刪除一些。");
    }
    let first = next_place(db, &mut *tx, scope, at).await?;
    for (index, (id, body)) in ids.iter().zip(&bodies).enumerate() {
        sqlx::query(&db.sql("INSERT OR IGNORE INTO content_library (tenant,id,chat_id,owner_id,kind,body,created_at,updated_at) VALUES (?,?,?,?,'ann',?,?,?)"))
            .bind(&scope.tenant).bind(id).bind(scope.chat).bind(owner).bind(body).bind(first + index as i64).bind(at).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(ids)
}

pub fn validate(kind: &str, body: &Value, activate: bool, at: i64) -> Result<()> {
    let title = body["title"].as_str().unwrap_or("");
    // A scheduled post's name is optional; everything else needs one.
    if (kind != "ann" && title.trim().is_empty()) || title.chars().count() > 100 {
        bail!("名稱需介於 1 至 100 字。");
    }
    match kind {
        "kw" => {
            let item: Keyword = serde_json::from_value(body.clone())?;
            if item.keywords.len() > 50
                || item
                    .keywords
                    .iter()
                    .any(|w| w.is_empty() || w.chars().count() > 100)
            {
                bail!("最多 50 個關鍵字，每個最多 100 字。");
            }
            if activate && item.keywords.is_empty() {
                bail!("請先設定關鍵字。");
            }
            if activate {
                item.content.validate()?;
            }
        }
        "ann" => {
            let item: Announcement = serde_json::from_value(body.clone())?;
            item.validate()?;
            if activate {
                item.content.validate()?;
                if item.schedule.next_after(at)?.is_none() {
                    bail!("公告時間已過，請設定未來時間。");
                }
                if item.next_after(at)?.is_none() {
                    bail!("設定的時段或起訖日期內沒有可發送的時間。");
                }
            }
        }
        "mat" => {
            let item: Material = serde_json::from_value(body.clone())?;
            if item.keywords.len() > 50 || item.keywords.iter().any(|w| w.chars().count() > 100) {
                bail!("素材關鍵字超出範圍。");
            }
            if activate {
                item.content.inline_result(&item.id, &item.title, None)?;
            }
        }
        "lot" => {
            let item: Lottery = serde_json::from_value(body.clone())?;
            if item.prizes.len() > 100
                || item.prizes.iter().any(|p| p.chars().count() > 100)
                || item.name_contains.chars().count() > 100
                || item.bio_contains.chars().count() > 100
                || item.report_keyword.chars().count() > 100
            {
                bail!("抽獎文字或獎品數量超出範圍。");
            }
            if activate {
                item.validate()?;
            }
        }
        _ => bail!("未知內容種類。"),
    }
    Ok(())
}

pub async fn save(
    db: &Database,
    record: &Record,
    mut body: Value,
    state: &str,
    actor: i64,
    at: i64,
) -> Result<Record> {
    if record.state == "published" || record.state == "archived" {
        bail!("此項目不能再修改。");
    }
    if !matches!(state, "draft" | "active" | "archived") {
        bail!("無效狀態。");
    }
    if record.kind == "lot" && state == "active" {
        bail!("請使用發布抽獎。");
    }
    body["id"] = json!(record.id);
    body["enabled"] = json!(state == "active");
    validate(&record.kind, &body, state == "active", at)?;
    let next = if record.kind == "ann" && state == "active" {
        let item: Announcement = serde_json::from_value(body.clone())?;
        item.next_after(at)?.unwrap_or(0)
    } else {
        0
    };
    let mut tx = db.pool.begin().await?;
    let changed=sqlx::query(&db.sql("UPDATE content_library SET body=?,state=?,revision=revision+1,updated_at=?,next_due_at=? WHERE tenant=? AND id=? AND revision=? AND state NOT IN ('published','archived')"))
        .bind(serde_json::to_string(&body)?).bind(state).bind(at).bind(next).bind(&record.scope.tenant).bind(&record.id).bind(record.revision).execute(&mut *tx).await?;
    if changed.rows_affected() != 1 {
        bail!("內容已被修改，請重新開啟項目後再編輯。");
    }
    // A schedule revision invalidates queued sends too, including a rate-limit retry.
    sqlx::query(
        &db.sql(
            "UPDATE jobs SET state='cancelled' WHERE tenant=? AND id LIKE ? AND state='pending'",
        ),
    )
    .bind(&record.scope.tenant)
    .bind(format!("lib:{}:{}:%", record.scope.tenant, record.id))
    .execute(&mut *tx)
    .await?;
    audit_tx(db, &mut tx, record, actor, "content_changed", at).await?;
    tx.commit().await?;
    get(db, &record.scope.tenant, &record.id).await
}
async fn audit_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    r: &Record,
    actor: i64,
    action: &str,
    at: i64,
) -> Result<()> {
    sqlx::query(&db.sql("INSERT INTO audit_log (id,tenant,chat_id,user_id,action,body,created_at) VALUES (?,?,?,?,?,?,?)"))
        .bind(uuid::Uuid::new_v4().to_string()).bind(&r.scope.tenant).bind(r.scope.chat).bind(actor).bind(action).bind(sourced(json!({"id":r.id,"revision":r.revision})).to_string()).bind(at).execute(&mut **tx).await?;
    Ok(())
}
pub async fn publish_lottery(db: &Database, record: &Record, actor: i64, at: i64) -> Result<()> {
    publish_lottery_inner(db, record, actor, at, None, "").await
}
/// 刪除 a finished lottery (09-30, the user: 「已经完成的抽奖」可以删掉，不要一直
/// 累积): drawn or cancelled, it leaves the list; the lottery, its entries and
/// its results stay on record. One under way is refused (draw or cancel it
/// first), as is a page older than the record.
pub async fn remove_finished_lottery(
    db: &Database,
    record: &Record,
    actor: i64,
    at: i64,
) -> Result<()> {
    if record.kind != "lot" || record.state != "published" {
        bail!("只能刪除已完成的抽獎。");
    }
    let (_, _, state) = lottery::get(db, &record.scope.tenant, &record.id).await?;
    if !matches!(state.as_str(), "drawn" | "cancelled") {
        bail!("進行中的抽獎不能刪除，請先提前開獎或取消活動。");
    }
    let mut tx = db.pool.begin().await?;
    let changed = sqlx::query(&db.sql("UPDATE content_library SET state='archived',revision=revision+1,updated_at=? WHERE tenant=? AND id=? AND revision=? AND state='published'"))
        .bind(at)
        .bind(&record.scope.tenant)
        .bind(&record.id)
        .bind(record.revision)
        .execute(&mut *tx)
        .await?;
    if changed.rows_affected() != 1 {
        bail!("內容已更新，請從列表重新開啟。");
    }
    audit_tx(db, &mut tx, record, actor, "lottery_removed", at).await?;
    tx.commit().await?;
    Ok(())
}
/// Publish a lottery draft with the settings its publisher approved; `bot`
/// is the bot's @name, for 邀請抽獎's link button (09-30).
pub async fn publish_lottery_checked(
    db: &Database,
    record: &Record,
    actor: i64,
    at: i64,
    approved: &crate::engagement::lottery::Settings,
    bot: &str,
) -> Result<()> {
    publish_lottery_inner(db, record, actor, at, Some(approved), bot).await
}
async fn publish_lottery_inner(
    db: &Database,
    record: &Record,
    actor: i64,
    at: i64,
    approved: Option<&crate::engagement::lottery::Settings>,
    bot: &str,
) -> Result<()> {
    if record.kind != "lot" {
        bail!("不是抽獎草稿。");
    }
    validate("lot", &record.body, true, at)?;
    let item: Lottery = serde_json::from_value(record.body.clone())?;
    let mut tx = db.pool.begin().await?;
    if let Some(approved) = approved {
        // Keep the authorized destinations and options fixed until publication commits.
        db.edit_settings_tx(&mut tx, &record.scope, "lottery", |stored| {
            let current: crate::engagement::lottery::Settings = if stored.is_null() {
                Default::default()
            } else {
                serde_json::from_value(stored.clone())?
            };
            if &current != approved {
                bail!("抽獎設定已更新，請重新確認發布。");
            }
            Ok(if stored.is_null() {
                serde_json::to_value(current)?
            } else {
                stored
            })
        })
        .await?;
    }
    let changed=sqlx::query(&db.sql("UPDATE content_library SET state='published',revision=revision+1,updated_at=? WHERE tenant=? AND id=? AND revision=? AND state='draft'"))
        .bind(at).bind(&record.scope.tenant).bind(&record.id).bind(record.revision).execute(&mut *tx).await?;
    if changed.rows_affected() != 1 {
        bail!("草稿已修改或已發布，請重新開啟項目。");
    }
    lottery::create_tx(db, &mut tx, &record.scope, &item, bot, at).await?;
    audit_tx(db, &mut tx, record, actor, "lottery_published", at).await?;
    tx.commit().await?;
    Ok(())
}
pub async fn keywords(db: &Database, scope: &Scope) -> Result<Vec<Keyword>> {
    let mut items: Vec<Keyword> = db.settings(scope, "keywords").await?;
    let bodies:Vec<String>=sqlx::query_scalar(&db.sql("SELECT body FROM content_library WHERE tenant=? AND chat_id=? AND kind='kw' AND state='active' ORDER BY created_at,id"))
        .bind(&scope.tenant).bind(scope.chat).fetch_all(&db.pool).await?;
    for body in bodies {
        items.push(serde_json::from_str(&body)?);
    }
    Ok(items)
}

/// Missed recurring slots are coalesced into one send; a missed one-off sends once.
/// Advancing the durable cursor and creating the job happen in the same transaction.
pub async fn schedule(db: &Database, tenant: &str, at: i64) -> Result<()> {
    schedule_scoped(db, tenant, at, &crate::access::Access::all()).await
}
pub async fn schedule_scoped(
    db: &Database,
    tenant: &str,
    at: i64,
    access: &crate::access::Access,
) -> Result<()> {
    let rows=sqlx::query(&db.sql(&format!("SELECT * FROM content_library WHERE tenant=? AND kind='ann' AND state='active' AND next_due_at>0 AND next_due_at<=? AND ({}) AND NOT EXISTS (SELECT 1 FROM chat_migrations cm WHERE cm.tenant=content_library.tenant AND (cm.old_chat=content_library.chat_id OR (cm.new_chat=content_library.chat_id AND cm.state<>'applied'))) ORDER BY next_due_at LIMIT 100", access.chat_filter())))
        .bind(tenant).bind(at).fetch_all(&db.pool).await?;
    for row in rows {
        let r = decode(row)?;
        if super::migration::blocked(db, tenant, r.scope.chat).await? {
            continue;
        }
        let item: Announcement = serde_json::from_value(r.body.clone())?;
        let next = item.next_after(at)?.unwrap_or(0);
        let mut tx = db.pool.begin().await?;
        let changed=sqlx::query(&db.sql("UPDATE content_library SET next_due_at=?,last_run_at=? WHERE tenant=? AND id=? AND revision=? AND next_due_at=? AND state='active'"))
            .bind(next).bind(at).bind(tenant).bind(&r.id).bind(r.revision).bind(r.next_due).execute(&mut *tx).await?;
        // A slot missed while the bot was down is still sent a few minutes late,
        // but not outside the sending hours or after the end date.
        let late = at - r.next_due > LATE_SECONDS;
        if changed.rows_affected() == 1 && (!late || item.sendable(at)?) {
            let effect = post(&r, &item, false)?;
            db.enqueue_tx(
                &mut tx,
                &format!("lib:{tenant}:{}:{}:{}", r.id, r.revision, r.next_due),
                tenant,
                r.scope.chat,
                "telegram",
                &serde_json::to_value(effect)?,
                at,
            )
            .await?;
        }
        tx.commit().await?;
    }
    Ok(())
}
/// How late a missed slot may still be sent when it is past its hours or dates.
const LATE_SECONDS: i64 = 300;
/// One post of a scheduled message. Its delivery records the newest post of
/// this message (so 刪除上一條 can remove the one before, at once or after
/// its delay) and pins it quietly
/// when 置頂 is on. `manual` is 立即發送: allowed while the message is off.
pub fn post(record: &Record, item: &Announcement, manual: bool) -> Result<Effect> {
    let mut effect = item.content.render(record.scope.chat, None, "")?;
    // Scheduled posts never notify every member (09-26 operator decision).
    effect.body["disable_notification"] = json!(true);
    effect.body["_content_revision"] = if manual {
        json!({"id":record.id,"revision":record.revision,"manual":true})
    } else {
        json!({"id":record.id,"revision":record.revision})
    };
    let slot = format!("ann:{}", record.id);
    super::delivery::AfterSend {
        replace_slot: if item.delete_previous {
            slot.clone()
        } else {
            String::new()
        },
        record_slot: if item.delete_previous {
            String::new()
        } else {
            slot
        },
        replace_delay: if item.delete_previous {
            item.delete_previous_delay
        } else {
            0
        },
        pin: item.pin,
        pin_quietly: item.pin,
        ..Default::default()
    }
    .attach(&mut effect)?;
    Ok(effect)
}
/// 立即發送: queue one post now without moving the schedule. `request` makes a
/// repeated click delivery (the same callback) queue it once.
pub async fn send_now(db: &Database, record: &Record, request: &str, at: i64) -> Result<()> {
    if record.kind != "ann" || !matches!(record.state.as_str(), "active" | "draft") {
        bail!("此項目不能修改。");
    }
    let item: Announcement = serde_json::from_value(record.body.clone())?;
    item.content.validate()?;
    let effect = post(record, &item, true)?;
    db.enqueue(
        &format!(
            "lib:{}:{}:{}:now:{request}",
            record.scope.tenant, record.id, record.revision
        ),
        &record.scope,
        "telegram",
        &serde_json::to_value(effect)?,
        at,
    )
    .await
}
pub async fn inline_query(db: &Database, tenant: &str, query: &Value) -> Result<Effect> {
    let user: User = serde_json::from_value(query["from"].clone())?;
    let search = query["query"].as_str().unwrap_or("").trim().to_lowercase();
    let offset = query["offset"].as_str().unwrap_or("");
    let after = if offset.len() <= 48 && offset.bytes().all(|c| c.is_ascii_hexdigit()) {
        offset
    } else {
        ""
    };
    let mut results = vec![];
    let mut cursor = after.to_owned();
    let mut scanned = 0;
    let mut has_more = false;
    // Keyset pagination remains owner-scoped even for forged search/offset values.
    while results.len() < 50 && scanned < 2000 {
        let rows=sqlx::query(&db.sql("SELECT * FROM content_library WHERE tenant=? AND owner_id=? AND kind='mat' AND state='active' AND id>? ORDER BY id LIMIT 100"))
            .bind(tenant).bind(user.id).bind(&cursor).fetch_all(&db.pool).await?;
        let count = rows.len();
        has_more = count == 100;
        if count == 0 {
            break;
        }
        for (index, row) in rows.into_iter().enumerate() {
            let r = decode(row)?;
            cursor = r.id.clone();
            scanned += 1;
            let item: Material = serde_json::from_value(r.body)?;
            if search.is_empty()
                || item.title.to_lowercase().contains(&search)
                || item
                    .keywords
                    .iter()
                    .any(|w| w.to_lowercase().contains(&search))
            {
                results.push(
                    item.content
                        .inline_result(&r.id, &item.title, Some(&user))?,
                );
                if results.len() == 50 {
                    has_more = index + 1 < count || count == 100;
                    break;
                }
            }
        }
        if count < 100 {
            break;
        }
    }
    Ok(Effect::new(
        "answerInlineQuery",
        json!({"inline_query_id":query["id"],"results":results,"cache_time":0,"is_personal":true,"next_offset":if has_more{cursor}else{String::new()}}),
    ))
}
