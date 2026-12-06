//! 群內廣告 (09-28, settled by the owner and the user by phone): the owners'
//! own ad, set on /ads (bot::ads), in the groups they tick there. Each group
//! gets one message, pinned without notifying anyone; a change to the ad edits
//! it in place, and a deleted or unpinned ad is put back, at most
//! [`MAX_RESTORES`] times a group a day, so the bot never tugs at the pin with
//! a group's admins for long. Groups where the bot may not pin still get the
//! ad, unpinned, and /ads says so. A group's own admins have no switch for it.
//!
//! 平台廣告 (10-10): what a bot posts is its `ads::effective` ad. On a clone
//! that is the deployment's own bot's ad in every group the clone serves,
//! once 原委者 switched it on there and while the clone has no ad of its
//! own; nothing here knows the difference.
//!
//! Everything that reaches a group goes out as a queued telegram job. A
//! `group_ad` job per group (after each change on /ads, and every
//! [`CHECK_EVERY`] seconds from the scheduler) compares the group with the ad
//! and queues what is missing; each telegram job carries a `_group_ad` guard,
//! checked before it goes out, and its outcome updates the group's row in
//! `group_ads`. The jobs of one group run in that group's lane, one after
//! another, so two of them never race.
//!
//! The platform shows only the newest pinned message (getChat), so a check can
//! tell only whether the ad is the newest pin: when an admin pins something
//! else, the ad is unpinned and pinned again (their pin stays) and is the
//! newest once more, which counts towards the day's restores. Where the bot
//! may not pin, nothing can be checked: there is no way to ask whether a
//! message still exists, so a deleted ad there is not put back.
//!
//! A refusal says little (the platform's reason is not kept), so the ad is
//! posted again only where no second copy can be left behind: the old one is
//! taken out first, and where the bot could not delete it nothing is posted.
//! A send or an edit whose outcome is unknown (a lost answer, a server error)
//! is never repeated: the group is held until the owners have looked.
use super::delivery;
use crate::{
    bot::{
        ads::{self, Ads, GroupAd},
        api::ApiError,
        engine::Engine,
        permission::{self, Permission},
    },
    db::{Database, Job},
    model::{Effect, Scope},
};
use anyhow::Result;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Any, Transaction};
use std::collections::{BTreeMap, HashMap};

/// Restores (a pin again, or the ad posted again) per group per day.
pub const MAX_RESTORES: i64 = 6;
/// How often each group's ad is checked, in seconds.
pub const CHECK_EVERY: i64 = 1800;
/// Bots delete their own messages without the admin right for 48 hours; an
/// hour is kept for the queue.
const OWN_DELETE_WINDOW: i64 = 47 * 3600;
const KIND: &str = "group_ad";
/// The bot may not pin there: the ad goes out unpinned.
pub const NO_PIN: &str = "no_pin";
/// The bot may pin there, but the platform refused the ad's last pin: the
/// checks only pin it again (see `Row::pin_refused`).
pub const PIN_REFUSED: &str = "pin_refused";
/// The bot is out of the group or muted (its record, or a 403).
pub const CANNOT_SEND: &str = "cannot_send";
/// The platform refused the post for another reason (something in the ad,
/// most likely a button's link).
pub const REFUSED: &str = "refused";
/// Today's restores are used up.
pub const CAPPED: &str = "capped";
/// The group is held (see `Row::held`): stored as its problem, in place of
/// any other, until the owners take the ad out there.
pub const UNCERTAIN: &str = "uncertain";
/// `pinned` as stored: the newest pin at the last look, or not pinned and its
/// last pin refused (see `Row::pin_refused`); 0 otherwise.
const PINNED: i64 = 1;
const PIN_WAS_REFUSED: i64 = 2;
/// Job numbers (`seq`) run in blocks of a million (far more than one ad in
/// one group ever needs): taking the ad out of a group moves them to the next
/// block, so what went out before (below the block's start) is accounted
/// for.
const BLOCK: i64 = 1_000_000;

/// The bot's standing in a group, from its member record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rights {
    pub present: bool,
    pub send: bool,
    pub pin: bool,
    pub delete: bool,
}
impl Rights {
    pub fn of(member: &Value) -> Self {
        let status = member["status"].as_str().unwrap_or("");
        let present = matches!(status, "creator" | "administrator" | "member")
            || (status == "restricted" && member["is_member"] != false);
        Self {
            present,
            send: present && (status != "restricted" || member["can_send_messages"] != false),
            pin: permission::allowed(member, Permission::Pin),
            delete: permission::allowed(member, Permission::Delete),
        }
    }
}

/// One group's ad as the bot last left it.
#[derive(Clone, Debug, Default)]
struct Row {
    message_id: i64,
    /// What the message shows ([`digest`] of the ad it was sent or edited to).
    digest: String,
    pinned: bool,
    /// The platform refused the last pin of this message though the bot may
    /// pin: the checks only pin it again, never post it again (were the
    /// refusal about something else than a deleted message, each check would
    /// leave another copy). Kept apart from `problem`, which a day's cap or a
    /// lost right overwrites.
    pin_refused: bool,
    problem: String,
    /// Held: a send or an edit may have reached the group unseen (its outcome
    /// is unknown), or an ad that may still be there could not be taken out
    /// before posting it again. Nothing more is done there until the owners
    /// untick the group (or switch the ad off), having looked.
    held: bool,
    restores: i64,
    restore_day: i64,
    /// Sends, edits and pins queued so far: each job's id is its own (see
    /// [`BLOCK`]).
    seq: i64,
    /// The placed ad was taken out and could not be posted again today:
    /// posting it again is a restore.
    lost: bool,
    /// 自動刪除／下次發送 (10-04): the ad's time was up and it was taken out;
    /// it is not posted again until the next one is due (see [`resting`]),
    /// or the owners switch the ad off and on (or untick the group). Stored
    /// in `lost` as [`RESTED`].
    rested: bool,
    sent_at: i64,
    checked_at: i64,
}
/// `lost` as stored: taken out and not posted again today (the day's
/// restores are used up), or taken out when its time was up.
const LOST: i64 = 1;
const RESTED: i64 = 2;
type Stored = (i64, String, i64, String, i64, i64, i64, i64, i64, i64);
const SELECT: &str = "SELECT message_id,digest,pinned,problem,restores,restore_day,seq,lost,sent_at,checked_at FROM group_ads WHERE tenant=? AND chat_id=?";
impl From<Stored> for Row {
    fn from(v: Stored) -> Self {
        let held = v.3 == UNCERTAIN;
        Self {
            message_id: v.0,
            digest: v.1,
            pinned: v.2 == PINNED,
            pin_refused: v.2 == PIN_WAS_REFUSED,
            problem: if held { String::new() } else { v.3 },
            held,
            restores: v.4,
            restore_day: v.5,
            seq: v.6,
            lost: v.7 == LOST,
            rested: v.7 == RESTED,
            sent_at: v.8,
            checked_at: v.9,
        }
    }
}
impl Row {
    /// Sends and edits numbered below this are accounted for (the ad was
    /// taken out since): an unknown outcome among them no longer holds the
    /// group.
    fn settled(&self) -> i64 {
        self.seq / BLOCK * BLOCK
    }
}
async fn row(db: &Database, scope: &Scope) -> Result<Option<Row>> {
    let stored: Option<Stored> = sqlx::query_as(&db.sql(SELECT))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .fetch_optional(&db.pool)
        .await?;
    Ok(stored.map(Row::from))
}
async fn row_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
) -> Result<Option<Row>> {
    let stored: Option<Stored> = sqlx::query_as(&db.sql(SELECT))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .fetch_optional(&mut **tx)
        .await?;
    Ok(stored.map(Row::from))
}
async fn save_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    row: &Row,
    at: i64,
) -> Result<()> {
    sqlx::query(&db.sql("INSERT OR IGNORE INTO group_ads (tenant,chat_id) VALUES (?,?)"))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .execute(&mut **tx)
        .await?;
    sqlx::query(&db.sql("UPDATE group_ads SET message_id=?,digest=?,pinned=?,problem=?,restores=?,restore_day=?,seq=?,lost=?,sent_at=?,checked_at=?,updated_at=? WHERE tenant=? AND chat_id=?"))
        .bind(row.message_id)
        .bind(&row.digest)
        .bind(if row.pinned {
            PINNED
        } else if row.pin_refused {
            PIN_WAS_REFUSED
        } else {
            0
        })
        .bind(if row.held { UNCERTAIN } else { &row.problem })
        .bind(row.restores)
        .bind(row.restore_day)
        .bind(row.seq)
        .bind(if row.lost {
            LOST
        } else if row.rested {
            RESTED
        } else {
            0
        })
        .bind(row.sent_at)
        .bind(row.checked_at)
        .bind(at)
        .bind(&scope.tenant)
        .bind(scope.chat)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// The groups the ad can go to: the bot's active groups (not channels), by
/// title.
pub async fn groups(db: &Database, tenant: &str) -> Result<Vec<(i64, String)>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT chat_id,title FROM chats WHERE tenant=? AND active=1 AND kind IN ('group','supergroup') ORDER BY title,chat_id",
    ))
    .bind(tenant)
    .fetch_all(&db.pool)
    .await?)
}
async fn active(db: &Database, scope: &Scope) -> Result<bool> {
    let found: Option<i64> = sqlx::query_scalar(&db.sql(
        "SELECT chat_id FROM chats WHERE tenant=? AND chat_id=? AND active=1 AND kind IN ('group','supergroup')",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_optional(&db.pool)
    .await?;
    Ok(found.is_some())
}
/// What /ads marks per group, as the last run or answer found it:
/// [`UNCERTAIN`] (held), [`NO_PIN`], [`PIN_REFUSED`], [`CANNOT_SEND`],
/// [`REFUSED`], or [`CAPPED`] (only on the day it happened).
pub async fn problems(db: &Database, tenant: &str, at: i64) -> Result<HashMap<i64, String>> {
    let rows: Vec<(i64, String, i64)> = sqlx::query_as(
        &db.sql("SELECT chat_id,problem,restore_day FROM group_ads WHERE tenant=? AND problem<>''"),
    )
    .bind(tenant)
    .fetch_all(&db.pool)
    .await?;
    let today = day(at);
    Ok(rows
        .into_iter()
        .filter(|(_, problem, day)| problem != CAPPED || *day == today)
        .map(|(chat, problem, _)| (chat, problem))
        .collect())
}
fn day(at: i64) -> i64 {
    crate::moderation::nsfw::day_key(at)
}
fn wanted(ads: &Ads, chat: i64) -> bool {
    ads.group_ad.ready() && ads.group_ad_chats.contains(&chat)
}
/// 自動刪除／下次發送 (10-04): the group's ad was taken out when its time was
/// up, and the next one is not due yet (or none is to follow). With 自動刪除
/// switched off since, the ad goes back at once.
fn resting(ad: &GroupAd, row: &Row, at: i64) -> bool {
    row.rested
        && ad.delete_after > 0
        && (ad.repeat_every == 0 || at < row.sent_at + ad.repeat_every)
}
/// When the clock next has something to do in a group: its ad's time is up,
/// or the one after it is due.
fn due(ad: &GroupAd, seen: &Seen) -> Option<i64> {
    if seen.message > 0 {
        ad.life().map(|life| seen.sent + life)
    } else if seen.rested && ad.delete_after > 0 && ad.repeat_every > 0 {
        Some(seen.sent + ad.repeat_every)
    } else {
        None
    }
}
/// A group's row as the scheduler needs it.
#[derive(Clone, Copy, Debug, Default)]
struct Seen {
    checked: i64,
    message: i64,
    rested: bool,
    sent: i64,
}
/// What an ad shows, as a short fingerprint: a message is edited only when
/// it differs (the platform refuses an edit that changes nothing).
pub fn digest(ad: &GroupAd) -> String {
    let body = serde_json::to_vec(&(&ad.text, &ad.entities, &ad.buttons)).unwrap_or_default();
    Sha256::digest(body)[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
/// The ad's text, formatting and link buttons (one a row; a link the
/// platform would refuse is left out, 09-29), without a link preview. An
/// edit with no buttons carries an empty keyboard, taking the old ones away.
fn content(ad: &GroupAd) -> Value {
    let mut body = json!({
        "text": ad.text,
        "link_preview_options": {"is_disabled": true},
        "reply_markup": {"inline_keyboard": ad.buttons.iter()
            .filter(|b| crate::bot::ads::is_ad_link(&b.url))
            .map(|b| vec![json!({"text": b.text, "url": b.url})])
            .collect::<Vec<_>>()},
    });
    if !ad.entities.is_empty() {
        body["entities"] = json!(ad.entities);
    }
    body
}
fn job_id(tenant: &str, chat: i64, tag: &str) -> String {
    format!("{tenant}:gad:{chat}:{tag}")
}
/// The bot's member record in `chat`, asked live; a group the platform no
/// longer lets it see (removed, or upgraded away) counts as left.
async fn bot_member(engine: &Engine, chat: i64, at: i64) -> Result<Value> {
    match engine
        .api
        .call(
            "getChatMember",
            json!({"chat_id":chat,"user_id":engine.bot_id}),
        )
        .await
    {
        Ok(member) => {
            engine
                .lookups
                .put_member(chat, engine.bot_id, member.clone(), at);
            Ok(member)
        }
        Err(ApiError::Rejected {
            code: 400 | 403, ..
        }) => Ok(json!({"status":"left"})),
        Err(error) => Err(error.into()),
    }
}
/// Count one restore for today, or say the day's are used up.
fn take_restore(row: &mut Row, at: i64) -> bool {
    let today = day(at);
    if row.restore_day != today {
        row.restore_day = today;
        row.restores = 0;
    }
    if row.restores >= MAX_RESTORES {
        return false;
    }
    row.restores += 1;
    true
}
#[allow(clippy::too_many_arguments)]
async fn queue_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    row: &mut Row,
    tag: char,
    method: &str,
    mut body: Value,
    guard: Value,
    at: i64,
) -> Result<()> {
    row.seq += 1;
    body["chat_id"] = json!(scope.chat);
    body["_group_ad"] = guard;
    db.enqueue_tx(
        tx,
        &job_id(&scope.tenant, scope.chat, &format!("{tag}{}", row.seq)),
        &scope.tenant,
        scope.chat,
        "telegram",
        &serde_json::to_value(Effect::new(method, body))?,
        at,
    )
    .await
}
async fn send_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    row: &mut Row,
    ad: &GroupAd,
    pin: bool,
    at: i64,
) -> Result<()> {
    let mut body = content(ad);
    body["disable_notification"] = json!(true);
    if body["reply_markup"]["inline_keyboard"]
        .as_array()
        .is_some_and(Vec::is_empty)
        && let Some(fields) = body.as_object_mut()
    {
        fields.remove("reply_markup");
    }
    let guard = json!({"mode":"send","digest":digest(ad),"pin":pin});
    queue_tx(db, tx, scope, row, 's', "sendMessage", body, guard, at).await
}
async fn pin_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    row: &mut Row,
    mode: &str,
    at: i64,
) -> Result<()> {
    let message = row.message_id;
    queue_tx(
        db,
        tx,
        scope,
        row,
        'p',
        "pinChatMessage",
        json!({"message_id":message,"disable_notification":true}),
        json!({"mode":mode,"message":message}),
        at,
    )
    .await
}
/// Take the ad off the group's pins, before it is pinned again: pinned
/// again while still among the pins, it might stay where it is (or be
/// refused), not come back on top. Tagged `o`: jobs due together go out in
/// id order, so this one goes before the pin (`p`).
async fn unpin_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    row: &mut Row,
    at: i64,
) -> Result<()> {
    let message = row.message_id;
    queue_tx(
        db,
        tx,
        scope,
        row,
        'o',
        "unpinChatMessage",
        json!({"message_id":message}),
        json!({"mode":"unpin","message":message}),
        at,
    )
    .await
}
/// A job of the group's ad the platform has not settled yet (queued, being
/// sent, or accepted but not yet recorded), or whose outcome is unknown.
struct Queued {
    id: String,
    /// `s` send, `e` edit, `o`/`p` unpin and pin, `u` removal; `v`/`c` runs.
    tag: char,
    seq: i64,
    state: String,
    guard: Value,
}
impl Queued {
    fn live(&self) -> bool {
        self.state != "uncertain"
    }
}
async fn queued(db: &Database, scope: &Scope) -> Result<Vec<Queued>> {
    let prefix = job_id(&scope.tenant, scope.chat, "");
    let rows: Vec<(String, String, String)> = sqlx::query_as(&db.sql(
        "SELECT id,state,body FROM jobs WHERE tenant=? AND state IN ('pending','running','delivered','uncertain') AND id LIKE ?",
    ))
    .bind(&scope.tenant)
    .bind(format!("{prefix}%"))
    .fetch_all(&db.pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, state, body)| {
            let rest = id.strip_prefix(&prefix)?;
            let tag = rest.chars().next()?;
            let seq = rest[tag.len_utf8()..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .ok()?;
            let effect: Value = serde_json::from_str(&body).unwrap_or_default();
            Some(Queued {
                id,
                tag,
                seq,
                state,
                guard: effect["body"]["_group_ad"].clone(),
            })
        })
        .collect())
}
/// Whether a send, or an edit of the group's ad, went out and its outcome
/// is unknown (the answer was lost, the job outlived its time, the platform
/// failed): it may have reached the group, so it is never repeated.
fn unknown(row: &Row, queued: &[Queued]) -> bool {
    queued.iter().any(|q| {
        !q.live()
            && q.seq >= row.settled()
            && (q.tag == 's' || (q.tag == 'e' && q.guard["message"] == row.message_id))
    })
}
/// Take the ad out of a group it should no longer be in (or before posting
/// it again): unpin and delete it where the bot may, and stop looking after
/// it either way. Whatever went out before is accounted for, and a held
/// group is released.
async fn remove_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    row: &mut Row,
    member: Option<&Value>,
    at: i64,
) -> Result<()> {
    if row.message_id > 0
        && let Some(member) = member
    {
        let can = Rights::of(member);
        if can.pin {
            let message = row.message_id;
            queue_tx(
                db,
                tx,
                scope,
                row,
                'u',
                "unpinChatMessage",
                json!({"message_id":message}),
                json!({"mode":"remove"}),
                at,
            )
            .await?;
        }
        if removable(can, row, at) {
            delivery::delete_tx(db, tx, scope, row.message_id, at).await?;
        }
    }
    row.message_id = 0;
    row.digest.clear();
    row.pinned = false;
    row.pin_refused = false;
    row.lost = false;
    row.rested = false;
    row.held = false;
    row.problem.clear();
    row.seq = (row.seq / BLOCK + 1) * BLOCK;
    Ok(())
}
/// Whether the bot can take its ad out of the group: it may delete messages
/// there, or the ad is its own and recent enough.
fn removable(can: Rights, row: &Row, at: i64) -> bool {
    can.delete || (can.present && at < row.sent_at + OWN_DELETE_WINDOW)
}
async fn retry(engine: &Engine, job: &Job, at: i64) -> Result<()> {
    engine
        .db
        .finish_job(
            &job.id,
            if job.attempts < 5 {
                "pending"
            } else {
                "failed"
            },
            "platform lookup failed; retrying",
            at + 60,
        )
        .await
}

/// The owners switched the ad on, or ticked a group (`chat`): an ad taken
/// out when its time was up goes out again, without waiting for the next
/// one (a quick off and on is one run, which would find the ad wanted and
/// still resting).
pub async fn rearm(db: &Database, tenant: &str, chat: Option<i64>) -> Result<()> {
    sqlx::query(
        &db.sql("UPDATE group_ads SET lost=0 WHERE tenant=? AND lost=? AND (chat_id=? OR ?=0)"),
    )
    .bind(tenant)
    .bind(RESTED)
    .bind(chat.unwrap_or(0))
    .bind(chat.unwrap_or(0))
    .execute(&db.pool)
    .await?;
    Ok(())
}
/// Queue a `group_ad` run for every group the ad is in or should be in,
/// after a change on /ads. One run per group and settings revision. A
/// change on the deployment's own bot reaches its clones' groups too
/// (平台廣告, 10-10): whether one of them carries its ad, or no longer
/// does, is found by that clone's own run.
pub async fn sync(engine: &Engine, at: i64) -> Result<()> {
    let db = &engine.db;
    let (_, revision) = ads::snapshot(db, &engine.tenant).await?;
    let ads = ads::effective(db, &engine.tenant).await?;
    for chat in involved(db, &engine.tenant, &engine.access, &ads)
        .await?
        .into_keys()
    {
        db.enqueue(
            &job_id(&engine.tenant, chat, &format!("v{revision}")),
            &engine.scope(chat),
            KIND,
            &json!({"check":false}),
            at,
        )
        .await?;
    }
    if db.clone_buyer(&engine.tenant).await?.is_some() {
        return Ok(());
    }
    for clone in crate::payments::clones::all(db).await? {
        // A clone made on another bot (one database may hold several
        // deployments) carries that bot's ads.
        if ads::main_of(db, &clone.id).await? != engine.tenant {
            continue;
        }
        let ads = ads::effective(db, &clone.id).await?;
        for chat in involved(db, &clone.id, &engine.access, &ads)
            .await?
            .into_keys()
        {
            db.enqueue(
                &job_id(&clone.id, chat, &format!("p{revision}")),
                &Scope {
                    tenant: clone.id.clone(),
                    chat,
                },
                KIND,
                &json!({"check":false}),
                at,
            )
            .await?;
        }
    }
    Ok(())
}
/// The scheduler's round: a check for every group the ad is in or should be
/// in, [`CHECK_EVERY`] seconds after its last run (one per interval); and a
/// run where the ad's time is up or the next one is due (10-04), one per
/// such moment.
pub async fn schedule(engine: &Engine, at: i64) -> Result<()> {
    let ads = ads::effective(&engine.db, &engine.tenant).await?;
    for (chat, seen) in involved(&engine.db, &engine.tenant, &engine.access, &ads).await? {
        if let Some(due) = due(&ads.group_ad, &seen).filter(|due| *due <= at) {
            engine
                .db
                .enqueue(
                    &job_id(&engine.tenant, chat, &format!("x{due}")),
                    &engine.scope(chat),
                    KIND,
                    &json!({"check":false}),
                    at,
                )
                .await?;
        }
        if seen.checked + CHECK_EVERY > at {
            continue;
        }
        engine
            .db
            .enqueue(
                &job_id(&engine.tenant, chat, &format!("c{}", at / CHECK_EVERY)),
                &engine.scope(chat),
                KIND,
                &json!({"check":true}),
                at,
            )
            .await?;
    }
    Ok(())
}
/// Groups with the ad (or its marks) to look after, and those it should go
/// to, each with its last run.
async fn involved(
    db: &Database,
    tenant: &str,
    access: &crate::access::Access,
    ads: &Ads,
) -> Result<BTreeMap<i64, Seen>> {
    let rows: Vec<(i64, i64, i64, i64, String, i64)> = sqlx::query_as(&db.sql(
        "SELECT chat_id,message_id,lost,checked_at,problem,sent_at FROM group_ads WHERE tenant=?",
    ))
    .bind(tenant)
    .fetch_all(&db.pool)
    .await?;
    let mut chats = BTreeMap::new();
    let mut all = HashMap::new();
    for (chat, message, lost, checked, problem, sent) in rows {
        let seen = Seen {
            checked,
            message,
            rested: lost == RESTED,
            sent,
        };
        // A rested mark is cleared once the ad is no longer wanted there.
        if message > 0 || lost != 0 || !problem.is_empty() {
            chats.insert(chat, seen);
        }
        all.insert(chat, seen);
    }
    if ads.group_ad.ready() {
        for (chat, _) in groups(db, tenant).await? {
            if ads.group_ad_chats.contains(&chat) {
                chats.insert(chat, all.get(&chat).copied().unwrap_or_default());
            }
        }
    }
    chats.retain(|chat, _| access.chat(*chat));
    Ok(chats)
}

/// A `group_ad` job: bring one group in line with the ad. The platform is
/// asked first (the bot's rights, and on a scheduled check the pinned
/// message); what is missing is then queued in one transaction.
pub async fn run(engine: &Engine, job: &Job, at: i64) -> Result<()> {
    let db = &engine.db;
    let scope = engine.scope(job.chat);
    let ads = ads::effective(db, &job.tenant).await?;
    let existing = row(db, &scope).await?;
    if !(wanted(&ads, job.chat) && active(db, &scope).await?) {
        if let Some(mut row) = existing
            .filter(|r| r.message_id > 0 || r.lost || r.rested || r.held || !r.problem.is_empty())
        {
            let member = if row.message_id > 0 {
                match bot_member(engine, job.chat, at).await {
                    Ok(member) => Some(member),
                    Err(_) => return retry(engine, job, at).await,
                }
            } else {
                None
            };
            let mut tx = db.pool.begin().await?;
            remove_tx(db, &mut tx, &scope, &mut row, member.as_ref(), at).await?;
            save_tx(db, &mut tx, &scope, &row, at).await?;
            tx.commit().await?;
        }
        return db.finish_job(&job.id, "done", "", at).await;
    }
    let mut row = existing.unwrap_or_default();
    let queued = queued(db, &scope).await?;
    // Held, or about to be: nothing is sent, edited or asked there.
    if row.held || unknown(&row, &queued) {
        row.held = true;
        row.checked_at = at;
        let mut tx = db.pool.begin().await?;
        save_tx(db, &mut tx, &scope, &row, at).await?;
        tx.commit().await?;
        return db.finish_job(&job.id, "done", "", at).await;
    }
    let member = match bot_member(engine, job.chat, at).await {
        Ok(member) => member,
        Err(_) => return retry(engine, job, at).await,
    };
    let can = Rights::of(&member);
    let ad = &ads.group_ad;
    let digest = digest(ad);
    // 自動刪除／下次發送 (10-04): the placed ad's time is up.
    let expired = row.message_id > 0 && ad.life().is_some_and(|life| at >= row.sent_at + life);
    // What is pinned, asked only when it tells something: a scheduled check
    // of a placed ad the bot may pin, with no pin of its own on the way.
    let pinned = if job.body["check"] == true
        && can.send
        && can.pin
        && row.message_id > 0
        && !expired
        && !queued.iter().any(|q| {
            matches!(q.tag, 'o' | 'p') && matches!(q.state.as_str(), "pending" | "running")
        }) {
        match engine
            .api
            .call("getChat", json!({"chat_id":job.chat}))
            .await
        {
            Ok(info) => Some(info["pinned_message"]["message_id"].as_i64().unwrap_or(0)),
            Err(_) => return retry(engine, job, at).await,
        }
    } else {
        None
    };
    let mut tx = db.pool.begin().await?;
    row.checked_at = at;
    // Its time is up: taken out (unpinned, deleted where the bot may), and
    // not put back; the next one, when one is to follow and is due already,
    // is posted below.
    if expired {
        remove_tx(db, &mut tx, &scope, &mut row, Some(&member), at).await?;
        row.rested = true;
    }
    if !can.send {
        row.problem = CANNOT_SEND.into();
    } else if row.message_id == 0 && resting(ad, &row, at) {
        // Nothing to post until the next one is due.
    } else if row.message_id == 0 {
        // A queued send of an older ad gives way to the current one.
        let mut sending = false;
        for q in queued.iter().filter(|q| q.tag == 's' && q.live()) {
            if q.state == "pending" && q.guard["digest"] != digest.as_str() {
                sqlx::query(&db.sql("UPDATE jobs SET state='cancelled',last_error='group ad changed' WHERE tenant=? AND id=? AND state='pending'"))
                    .bind(&job.tenant)
                    .bind(&q.id)
                    .execute(&mut *tx)
                    .await?;
            } else {
                sending = true;
            }
        }
        if !sending {
            if row.lost && !take_restore(&mut row, at) {
                row.problem = CAPPED.into();
            } else {
                row.lost = false;
                row.rested = false;
                send_tx(db, &mut tx, &scope, &mut row, ad, can.pin, at).await?;
                row.problem = if can.pin { "" } else { NO_PIN }.into();
            }
        }
    } else {
        let editing = queued.iter().any(|q| {
            q.tag == 'e'
                && q.live()
                && q.guard["message"] == row.message_id
                && q.guard["digest"] == digest.as_str()
        });
        if row.digest != digest && !editing {
            let mut body = content(ad);
            body["message_id"] = json!(row.message_id);
            let guard = json!({"mode":"edit","message":row.message_id,"digest":digest});
            queue_tx(
                db,
                &mut tx,
                &scope,
                &mut row,
                'e',
                "editMessageText",
                body,
                guard,
                at,
            )
            .await?;
        }
        match pinned {
            _ if !can.pin => row.problem = NO_PIN.into(),
            Some(pinned) if pinned == row.message_id => {
                row.pinned = true;
                row.pin_refused = false;
                row.problem.clear();
            }
            // Unpinned, another message pinned after it, or deleted: pin it
            // again (a deleted one is posted again, see `rejected`); an ad
            // whose last pin was refused is only pinned again.
            Some(pinned) => {
                row.pinned = false;
                if take_restore(&mut row, at) {
                    let mode = if row.pin_refused { "pin" } else { "repin" };
                    row.problem.clear();
                    if pinned != 0 {
                        unpin_tx(db, &mut tx, &scope, &mut row, at).await?;
                    }
                    pin_tx(db, &mut tx, &scope, &mut row, mode, at).await?;
                } else {
                    row.problem = CAPPED.into();
                }
            }
            // Able to post again; a refused pin stays marked until a check
            // pins it.
            None => {
                if row.problem == CANNOT_SEND {
                    row.problem.clear();
                }
            }
        }
    }
    save_tx(db, &mut tx, &scope, &row, at).await?;
    tx.commit().await?;
    db.finish_job(&job.id, "done", "", at).await
}

/// Whether a queued `_group_ad` telegram job still fits: a send while the
/// group has no ad, an edit of the group's ad to the current ad it does not
/// show yet, a pin or an unpin of the group's ad. Nothing is sent or edited
/// in a held group. Removals always go.
pub async fn current(engine: &Engine, job: &Job, guard: &Value) -> Result<bool> {
    let mode = guard["mode"].as_str().unwrap_or("");
    if mode == "remove" {
        return Ok(true);
    }
    let scope = engine.scope(job.chat);
    let ads = ads::effective(&engine.db, &job.tenant).await?;
    if !wanted(&ads, job.chat) || !active(&engine.db, &scope).await? {
        return Ok(false);
    }
    let Some(row) = row(&engine.db, &scope).await? else {
        return Ok(false);
    };
    Ok(match mode {
        "send" => row.message_id == 0 && !row.held,
        "edit" => {
            !row.held
                && guard["message"] == row.message_id
                && guard["digest"] == digest(&ads.group_ad).as_str()
                && guard["digest"] != row.digest.as_str()
        }
        "pin" | "repin" | "unpin" => guard["message"] == row.message_id,
        _ => false,
    })
}

/// A `_group_ad` job the platform accepted (within the delivery's
/// transaction): a sent ad is the group's and is pinned next; an edit, or a
/// pin, is recorded.
pub async fn delivered_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    guard: &Value,
    response: &Value,
    at: i64,
) -> Result<()> {
    let mode = guard["mode"].as_str().unwrap_or("");
    if matches!(mode, "remove" | "unpin") {
        return Ok(());
    }
    let Some(mut row) = row_tx(db, tx, scope).await? else {
        return Ok(());
    };
    match mode {
        "send" => {
            let Some(message) = response["message_id"].as_i64().filter(|id| *id > 0) else {
                return Ok(());
            };
            if row.message_id > 0 && row.message_id != message {
                // The group has its ad already: one ad a group.
                return delivery::delete_tx(db, tx, scope, message, at).await;
            }
            row.message_id = message;
            row.digest = guard["digest"].as_str().unwrap_or("").into();
            row.sent_at = at;
            row.pinned = false;
            row.pin_refused = false;
            row.lost = false;
            row.rested = false;
            if guard["pin"] == true {
                pin_tx(db, tx, scope, &mut row, "pin", at).await?;
            }
        }
        "edit" if guard["message"] == row.message_id => {
            row.digest = guard["digest"].as_str().unwrap_or("").into();
        }
        "pin" | "repin" if guard["message"] == row.message_id => {
            row.pinned = true;
            row.pin_refused = false;
            if row.problem != CAPPED {
                row.problem.clear();
            }
        }
        _ => return Ok(()),
    }
    save_tx(db, tx, scope, &row, at).await
}

/// A `_group_ad` job the platform refused (it keeps no reason, only the
/// code). 403: the bot is out of the group or muted. A refused send is
/// marked; a refused pin of a message the bot has just sent (or whose pin
/// was refused before) is marked, and only the pin is tried again. A refused
/// edit, or a check's refused pin, may mean the ad was deleted: it is taken
/// out and posted again (see `replace_tx`). A server error (5xx) is no
/// answer: a send or an edit then counts as uncertain.
pub async fn rejected(engine: &Engine, job: &Job, guard: &Value, code: i64, at: i64) -> Result<()> {
    let mode = guard["mode"].as_str().unwrap_or("");
    if matches!(mode, "remove" | "unpin") {
        return Ok(());
    }
    let db = &engine.db;
    if code >= 500 {
        if matches!(mode, "send" | "edit") {
            sqlx::query(&db.sql("UPDATE jobs SET state='uncertain',last_error='platform error; outcome unknown' WHERE tenant=? AND id=? AND state='failed'"))
                .bind(&job.tenant)
                .bind(&job.id)
                .execute(&db.pool)
                .await?;
        }
        return Ok(());
    }
    let scope = engine.scope(job.chat);
    let message = guard["message"].as_i64().unwrap_or(0);
    let Some(before) = row(db, &scope).await? else {
        return Ok(());
    };
    // Replacing the ad needs the bot's rights there, asked now (never inside
    // the transaction); unknown, the next run finds the ad as it is.
    let member = if code != 403
        && matches!(mode, "edit" | "repin")
        && message > 0
        && message == before.message_id
        && !before.held
    {
        match bot_member(engine, job.chat, at).await {
            Ok(member) => Some(member),
            Err(_) => return Ok(()),
        }
    } else {
        None
    };
    let ads = ads::effective(db, &job.tenant).await?;
    let mut tx = db.pool.begin().await?;
    let Some(mut row) = row_tx(db, &mut tx, &scope).await? else {
        return Ok(());
    };
    if row.held {
        return Ok(());
    }
    if mode == "send" {
        row.problem = if code == 403 { CANNOT_SEND } else { REFUSED }.into();
    } else if code == 403 {
        row.problem = CANNOT_SEND.into();
    } else if message == 0 || message != row.message_id {
        return Ok(());
    } else if mode == "pin" {
        row.pinned = false;
        row.pin_refused = true;
        row.problem = PIN_REFUSED.into();
    } else if let Some(member) = member {
        let can = Rights::of(&member);
        if !can.send {
            row.problem = CANNOT_SEND.into();
        } else if mode == "repin" && !can.pin {
            row.pinned = false;
            row.problem = NO_PIN.into();
        } else {
            replace_tx(db, &mut tx, &scope, &mut row, &member, &ads, mode, at).await?;
        }
    } else {
        return Ok(());
    }
    save_tx(db, &mut tx, &scope, &row, at).await?;
    tx.commit().await?;
    Ok(())
}

/// The ad may be gone (its edit, or a check's pin of it, was refused, and
/// the bot can still post and pin there): take it out (unpin, delete), then
/// post it again, pinned where the bot may pin. An edit's replacement counts
/// as a restore (a check's pin counted it already); with the day's used up
/// it is posted the next day. Were the old one still there and the bot could
/// not delete it, posting again would leave two: the group is held instead.
#[allow(clippy::too_many_arguments)]
async fn replace_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    row: &mut Row,
    member: &Value,
    ads: &Ads,
    mode: &str,
    at: i64,
) -> Result<()> {
    let can = Rights::of(member);
    if !removable(can, row, at) {
        row.held = true;
        return Ok(());
    }
    let wanted = wanted(ads, scope.chat);
    let restore = !wanted || mode == "repin" || take_restore(row, at);
    remove_tx(db, tx, scope, row, Some(member), at).await?;
    if !wanted {
        return Ok(());
    }
    if restore {
        send_tx(db, tx, scope, row, &ads.group_ad, can.pin, at).await?;
        row.problem = if can.pin { "" } else { NO_PIN }.into();
    } else {
        row.lost = true;
        row.problem = CAPPED.into();
    }
    Ok(())
}
