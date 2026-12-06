//! One durable permission transition per group. Manual and scheduled restrictions
//! are independent causes; a successful platform receipt owns the saved baseline.
use super::{message::Toggle, schedule::Night};
use crate::{
    bot::{
        engine::Engine,
        permission::{self, Permission},
        ui::text,
    },
    db::{Database, Job},
    model::{Effect, Scope},
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Any, Transaction};

const SEND: &[&str] = &[
    "can_send_messages",
    "can_send_audios",
    "can_send_documents",
    "can_send_photos",
    "can_send_videos",
    "can_send_video_notes",
    "can_send_voice_notes",
    "can_send_polls",
    "can_send_other_messages",
    "can_add_web_page_previews",
];
/// What 禁止媒體 turns off: every kind of media, stickers and GIFs included;
/// text, polls and link previews stay.
const MEDIA: &[&str] = &[
    "can_send_audios",
    "can_send_documents",
    "can_send_photos",
    "can_send_videos",
    "can_send_video_notes",
    "can_send_voice_notes",
    "can_send_other_messages",
];
/// How far a group is restricted: not at all, media only (a night in 禁止媒體),
/// or everything (closed by hand, or a night in 全員禁言).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Level {
    Open,
    Media,
    Full,
}
impl Level {
    /// What the last confirmed transition applied.
    fn of(state: &State) -> Self {
        match (state.closed, state.media_only) {
            (false, _) => Self::Open,
            (true, true) => Self::Media,
            (true, false) => Self::Full,
        }
    }
    /// What a transition sets (older ones carry no media_only: everything).
    fn of_guard(guard: &Value) -> Option<Self> {
        Some(match guard["closed"].as_bool()? {
            false => Self::Open,
            true if guard["media_only"].as_bool().unwrap_or(false) => Self::Media,
            true => Self::Full,
        })
    }
    fn closed(self) -> bool {
        self != Self::Open
    }
    /// The permissions this level turns off.
    fn restricted(self) -> &'static [&'static str] {
        match self {
            Self::Open => &[],
            Self::Media => MEDIA,
            Self::Full => SEND,
        }
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub closed: bool,
    /// Set with `closed` when only media is stopped (禁止媒體). Left out when
    /// false: the state is saved every half minute, and groups that never use
    /// 禁止媒體 keep exactly the stored text they had before 09-27.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub media_only: bool,
    pub previous: Value,
    pub applied: Value,
    pub manual_closed: bool,
    pub manual_actor: i64,
    pub manual_received_ms: i64,
    pub manual_update: i64,
    pub manual_revision: i64,
    pub applied_manual_revision: i64,
    pub revision: i64,
    pub transition: String,
    pub policy: String,
}
async fn lock(db: &Database, tx: &mut Transaction<'_, Any>, scope: &Scope) -> Result<State> {
    db.edit_settings_tx(tx, scope, "group_state", Ok).await?;
    db.settings_tx(tx, scope, "group_state").await
}
async fn save(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    state: &State,
) -> Result<()> {
    sqlx::query(
        &db.sql("UPDATE settings SET body=? WHERE tenant=? AND chat_id=? AND module='group_state'"),
    )
    .bind(serde_json::to_string(state)?)
    .bind(&scope.tenant)
    .bind(scope.chat)
    .execute(&mut **tx)
    .await?;
    Ok(())
}
/// Closing by hand always stops everything; a night stops what its mode says.
fn desired(state: &State, night: &Night, at: i64) -> Result<Level> {
    Ok(if state.manual_closed {
        Level::Full
    } else if night.closed(at)? {
        if night.media_only() {
            Level::Media
        } else {
            Level::Full
        }
    } else {
        Level::Open
    })
}
pub async fn wants_closed(db: &Database, scope: &Scope, at: i64) -> Result<bool> {
    Ok(desired(
        &db.settings(scope, "group_state").await?,
        &db.settings(scope, "night").await?,
        at,
    )?
    .closed())
}
/// Whether a member's message goes now: any while the group is closed by hand
/// or it is night in 全員禁言; only media (`media`) at night in 禁止媒體.
pub async fn blocks(db: &Database, scope: &Scope, media: bool, at: i64) -> Result<bool> {
    let state: State = db.settings(scope, "group_state").await?;
    let night: Night = db.settings(scope, "night").await?;
    Ok((night.closed(at)? && (media || !night.media_only()))
        || (state.closed && state.manual_closed))
}
/// A replay of an older received command cannot replace a newer manual decision.
pub async fn manual(
    engine: &Engine,
    scope: &Scope,
    actor: i64,
    update: i64,
    closed: bool,
    at: i64,
) -> Result<()> {
    engine.require_manage(scope.chat, actor).await?;
    permission::require_bot(
        engine.api.as_ref(),
        scope.chat,
        engine.bot_id,
        Permission::Restrict,
    )
    .await?;
    let received = engine
        .db
        .received_millis(&scope.tenant, update, at * 1000)
        .await?;
    let db = &engine.db;
    let mut tx = db.pool.begin().await?;
    let mut state = lock(db, &mut tx, scope).await?;
    let inserted = sqlx::query(&db.sql("INSERT OR IGNORE INTO group_requests (tenant,chat_id,update_id,actor,closed,received_ms) VALUES (?,?,?,?,?,?)"))
        .bind(&scope.tenant).bind(scope.chat).bind(update).bind(actor).bind(i64::from(closed)).bind(received).execute(&mut *tx).await?.rows_affected();
    if inserted == 1 && (received, update) > (state.manual_received_ms, state.manual_update) {
        state.manual_closed = closed;
        state.manual_actor = actor;
        state.manual_received_ms = received;
        state.manual_update = update;
        state.manual_revision += 1;
        save(db, &mut tx, scope, &state).await?;
    }
    tx.commit().await?;
    reconcile(engine, scope, at).await
}
/// Queue only a transition; the permission snapshot is captured immediately before
/// the request. Holding a group lock never requires a network round trip.
pub async fn reconcile(engine: &Engine, scope: &Scope, at: i64) -> Result<()> {
    let db = &engine.db;
    let observed: State = db.settings(scope, "group_state").await?;
    let mut tx = db.pool.begin().await?;
    // Match receipt lock order: job first, then group state.
    if !observed.transition.is_empty() {
        sqlx::query(&db.sql("UPDATE jobs SET due_at=due_at WHERE tenant=? AND id=?"))
            .bind(&scope.tenant)
            .bind(&observed.transition)
            .execute(&mut *tx)
            .await?;
    }
    let mut state = lock(db, &mut tx, scope).await?;
    if state.transition != observed.transition {
        return Ok(());
    }
    let night: Night = db.settings_tx(&mut tx, scope, "night").await?;
    let level = desired(&state, &night, at)?;
    // The mode is in `night`, so the closed flag still tells the levels apart.
    let policy = serde_json::to_string(&(level.closed(), state.manual_revision, &night))?;
    if !state.transition.is_empty() {
        let old: Option<(String, String)> =
            sqlx::query_as(&db.sql("SELECT state,body FROM jobs WHERE tenant=? AND id=?"))
                .bind(&scope.tenant)
                .bind(&state.transition)
                .fetch_optional(&mut *tx)
                .await?;
        if let Some((status, body)) = old {
            if matches!(status.as_str(), "running" | "delivered" | "uncertain") {
                return Ok(());
            }
            if status == "pending" {
                let effect: Effect = serde_json::from_str(&body)?;
                if Level::of_guard(&effect.body["_group_transition"]) == Some(level) {
                    return Ok(());
                }
                sqlx::query(&db.sql("UPDATE jobs SET state='cancelled',last_error='group intent changed' WHERE tenant=? AND id=? AND state='pending'"))
                    .bind(&scope.tenant).bind(&state.transition).execute(&mut *tx).await?;
            } else if matches!(status.as_str(), "failed" | "cancelled")
                && policy == state.policy
                && level != Level::of(&state)
            {
                return Ok(());
            }
        }
        state.transition.clear();
    }
    if level == Level::of(&state) {
        state.applied_manual_revision = state.manual_revision;
        save(db, &mut tx, scope, &state).await?;
        tx.commit().await?;
        return Ok(());
    }
    state.revision += 1;
    state.transition = format!("{}:group:{}:{}", scope.tenant, scope.chat, state.revision);
    state.policy = policy;
    let manual = state.manual_revision > state.applied_manual_revision;
    let notice = if manual {
        let toggle: Toggle = db.settings_tx(&mut tx, scope, "toggle").await?;
        // What was asked by hand: opening while a 禁止媒體 night goes on still
        // leaves media stopped, but it is the opening notice.
        let content = if state.manual_closed {
            toggle.close_notice
        } else {
            toggle.open_notice
        };
        content
            .map(|content| content.render(scope.chat, None, ""))
            .transpose()?
    } else if night.notify {
        Some(Effect::message(scope.chat, {
            let language = crate::bot::lang::default_language();
            let say = |tw, cn, en| crate::bot::lang::choose(&language, tw, cn, en).to_owned();
            match level {
                Level::Full => say(
                    "夜間限制已生效，群組暫停發言。",
                    "夜间限制已生效，群组暂停发言。",
                    "Night hours: the group is paused.",
                ),
                Level::Media => say(
                    "夜間限制已生效，暫停發送媒體，文字照常。",
                    "夜间限制已生效，暂停发送媒体，文字照常。",
                    "Night hours: media is paused; text still goes.",
                ),
                Level::Open => say(
                    "夜間限制已結束，已恢復原有發言權限。",
                    "夜间限制已结束，已恢复原有发言权限。",
                    "Night hours are over; posting is back to normal.",
                ),
            }
        }))
    } else {
        None
    };
    let effect = Effect::new(
        "setChatPermissions",
        json!({
            "chat_id":scope.chat,"permissions":{},"use_independent_chat_permissions":true,
            "_group_transition":{"closed":level.closed(),"media_only":level == Level::Media,"revision":state.revision,"manual_revision":state.manual_revision,
                "actor":if manual { state.manual_actor } else { 0 },"notice":notice}
        }),
    );
    db.enqueue_tx(
        &mut tx,
        &state.transition,
        &scope.tenant,
        scope.chat,
        "telegram",
        &serde_json::to_value(effect)?,
        at,
    )
    .await?;
    save(db, &mut tx, scope, &state).await?;
    tx.commit().await?;
    Ok(())
}
/// Expand optional defaults so that preserving a reaction or topic permission does
/// not silently change it when can_send_messages/can_pin_messages changes.
fn permissions(value: &Value) -> Result<Value> {
    let object = value.as_object().context("missing chat permissions")?;
    let mut out = json!({});
    for key in SEND.iter().copied().chain([
        "can_change_info",
        "can_invite_users",
        "can_pin_messages",
        "can_react_to_messages",
        "can_edit_tag",
        "can_manage_topics",
    ]) {
        let default = match key {
            "can_react_to_messages" => value["can_send_messages"].as_bool().unwrap_or(false),
            "can_edit_tag" | "can_manage_topics" => {
                value["can_pin_messages"].as_bool().unwrap_or(false)
            }
            _ => false,
        };
        out[key] = json!(match object.get(key) {
            Some(v) => v.as_bool().context("invalid chat permission")?,
            None => default,
        });
    }
    Ok(out)
}
pub(crate) fn normalized_permissions(value: &Value) -> Result<Value> {
    permissions(value)
}
async fn finish_preflight(
    db: &Database,
    job: &Job,
    status: &str,
    error: &str,
    at: i64,
) -> Result<()> {
    sqlx::query(&db.sql("UPDATE jobs SET state=?,last_error=?,due_at=?,lease_until=0 WHERE tenant=? AND id=? AND state='running' AND attempts=?"))
        .bind(status).bind(error).bind(at).bind(&job.tenant).bind(&job.id).bind(job.attempts).execute(&db.pool).await?;
    Ok(())
}
pub async fn prepare(
    engine: &Engine,
    job: &Job,
    effect: &Effect,
    at: i64,
) -> Result<Option<Effect>> {
    let outcome = prepare_inner(engine, job, effect, at).await;
    match outcome {
        Ok(value) => Ok(value),
        // All errors here occurred before any write to the external platform.
        Err(_) => {
            finish_preflight(
                &engine.db,
                job,
                if job.attempts < 5 {
                    "pending"
                } else {
                    "failed"
                },
                "permission preparation unavailable; no action sent",
                at + 5,
            )
            .await?;
            Ok(None)
        }
    }
}
async fn prepare_inner(
    engine: &Engine,
    job: &Job,
    effect: &Effect,
    at: i64,
) -> Result<Option<Effect>> {
    let scope = engine.scope(job.chat);
    let guard = &effect.body["_group_transition"];
    let level = Level::of_guard(guard).context("missing target state")?;
    let actor = guard["actor"].as_i64().context("missing actor")?;
    if actor > 0 && !engine.controls(scope.chat, actor).await? {
        finish_preflight(
            &engine.db,
            job,
            "cancelled",
            "group control policy changed; no action sent",
            at,
        )
        .await?;
        return Ok(None);
    }
    for user in [engine.bot_id, actor].into_iter().filter(|id| *id > 0) {
        let member = engine
            .api
            .call("getChatMember", json!({"chat_id":job.chat,"user_id":user}))
            .await?;
        if !permission::allowed(&member, Permission::Restrict) {
            finish_preflight(
                &engine.db,
                job,
                "cancelled",
                "group permission revoked; no action sent",
                at,
            )
            .await?;
            return Ok(None);
        }
    }
    let chat = engine
        .api
        .call("getChat", json!({"chat_id":job.chat}))
        .await?;
    if !matches!(chat["type"].as_str(), Some("group" | "supergroup")) {
        finish_preflight(&engine.db, job, "cancelled", "target is not a group", at).await?;
        return Ok(None);
    }
    let current = permissions(&chat["permissions"])?;
    let db = &engine.db;
    let mut tx = db.pool.begin().await?;
    let owns = sqlx::query(&db.sql(
        "UPDATE jobs SET body=body WHERE tenant=? AND id=? AND state='running' AND attempts=?",
    ))
    .bind(&job.tenant)
    .bind(&job.id)
    .bind(job.attempts)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if owns == 0 {
        return Ok(None);
    }
    let mut state = lock(db, &mut tx, &scope).await?;
    let night: Night = db.settings_tx(&mut tx, &scope, "night").await?;
    if state.transition != job.id
        || Some(state.revision) != guard["revision"].as_i64()
        || desired(&state, &night, at)? != level
    {
        sqlx::query(&db.sql("UPDATE jobs SET state='cancelled',lease_until=0,last_error='group intent changed before send' WHERE tenant=? AND id=?"))
            .bind(&job.tenant).bind(&job.id).execute(&mut *tx).await?;
        tx.commit().await?;
        return Ok(None);
    }
    let applied = Level::of(&state);
    if level.closed() && !applied.closed() {
        state.previous = current.clone();
    }
    // What the applied level turned off comes back unless the new one keeps it
    // off: fields that still match our restriction are restored; observed
    // changes to other permissions made by an administrator while closed stay.
    let lifted = applied.restricted();
    let previous = if lifted.is_empty() {
        Value::Null
    } else {
        permissions(&state.previous)?
    };
    let mut target = current.clone();
    for key in SEND {
        if level.restricted().contains(key) {
            target[*key] = json!(false);
        } else if lifted.contains(key) && current[*key] == false {
            target[*key] = previous[*key].clone();
        }
    }
    let mut prepared = effect.clone();
    prepared.body["permissions"] = target;
    prepared.body["_group_transition"]["prepared_at"] = json!(at);
    sqlx::query(&db.sql("UPDATE jobs SET body=? WHERE tenant=? AND id=?"))
        .bind(serde_json::to_string(&prepared)?)
        .bind(&job.tenant)
        .bind(&job.id)
        .execute(&mut *tx)
        .await?;
    save(db, &mut tx, &scope, &state).await?;
    tx.commit().await?;
    Ok(Some(prepared))
}
pub async fn delivered_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    source: &str,
    effect: &Effect,
    at: i64,
) -> Result<()> {
    let guard = &effect.body["_group_transition"];
    let mut state = lock(db, tx, scope).await?;
    if state.transition != source || Some(state.revision) != guard["revision"].as_i64() {
        bail!("permission receipt does not match active transition");
    }
    let level = Level::of_guard(guard).context("missing target state")?;
    state.closed = level.closed();
    state.media_only = level == Level::Media;
    state.applied = effect.body["permissions"].clone();
    state.applied_manual_revision = state
        .applied_manual_revision
        .max(guard["manual_revision"].as_i64().unwrap_or(0));
    state.transition.clear();
    save(db, tx, scope, &state).await?;
    if !guard["notice"].is_null() {
        let notice: Effect = serde_json::from_value(guard["notice"].clone())?;
        db.enqueue_tx(
            tx,
            &format!("{source}:notice"),
            &scope.tenant,
            scope.chat,
            "telegram",
            &serde_json::to_value(notice)?,
            at,
        )
        .await?;
    }
    Ok(())
}

pub async fn check_delete(engine: &Engine, job: &Job, guard: &Value, at: i64) -> Result<bool> {
    let scope = engine.scope(job.chat);
    let outcome: Result<bool> = async {
        let media = guard["media"].as_bool().unwrap_or(false);
        if !blocks(&engine.db, &scope, media, at).await? {
            return Ok(false);
        }
        let user = guard["user"].as_i64().context("missing member")?;
        if permission::is_admin(engine.api.as_ref(), job.chat, user).await? {
            return Ok(false);
        }
        let bot = engine
            .api
            .call(
                "getChatMember",
                json!({"chat_id":job.chat,"user_id":engine.bot_id}),
            )
            .await?;
        Ok(permission::allowed(&bot, Permission::Delete))
    }
    .await;
    match outcome {
        Ok(true) => {
            let current: Option<i64> = sqlx::query_scalar(
                &engine
                    .db
                    .sql("SELECT attempts FROM jobs WHERE tenant=? AND id=? AND state='running'"),
            )
            .bind(&job.tenant)
            .bind(&job.id)
            .fetch_optional(&engine.db.pool)
            .await?;
            Ok(current == Some(job.attempts))
        }
        Ok(false) => {
            finish_preflight(
                &engine.db,
                job,
                "cancelled",
                "group deletion no longer authorized",
                at,
            )
            .await?;
            Ok(false)
        }
        Err(_) => {
            finish_preflight(
                &engine.db,
                job,
                if job.attempts < 5 {
                    "pending"
                } else {
                    "failed"
                },
                "deletion check unavailable; no action sent",
                at + 5,
            )
            .await?;
            Ok(false)
        }
    }
}

/// The platform-side state for night mode's and manual close's 「更多」 page,
/// in the reader's language (09-29: it was Traditional for everyone).
pub async fn status(db: &Database, scope: &Scope, language: &str) -> Result<String> {
    let state: State = db.settings(scope, "group_state").await?;
    let transition: Option<String> =
        sqlx::query_scalar(&db.sql("SELECT state FROM jobs WHERE tenant=? AND id=?"))
            .bind(&scope.tenant)
            .bind(&state.transition)
            .fetch_optional(&db.pool)
            .await?;
    let key = match transition.as_deref() {
        Some("pending" | "running" | "delivered") => "group_state.pending",
        Some("uncertain") => "group_state.uncertain",
        Some("failed" | "cancelled") => "group_state.failed",
        _ if state.closed && state.media_only => "group_state.media",
        _ if state.closed => "group_state.closed",
        _ => "group_state.open",
    };
    Ok(format!(
        "{}\n{}",
        text(language, key),
        text(language, "group_state.manual").replace(
            "{state}",
            &text(language, if state.manual_closed { "on" } else { "off" })
        )
    ))
}
/// Explicit read-only inspection can establish the current state without resending
/// an uncertain request. Evidence records the observation, not a fabricated API receipt.
pub async fn verify_current(
    engine: &Engine,
    scope: &Scope,
    actor: i64,
    language: &str,
    at: i64,
) -> Result<String> {
    engine.require_manage(scope.chat, actor).await?;
    permission::require_bot(
        engine.api.as_ref(),
        scope.chat,
        engine.bot_id,
        Permission::Restrict,
    )
    .await?;
    let state: State = engine.db.settings(scope, "group_state").await?;
    if state.transition.is_empty() {
        return status(&engine.db, scope, language).await;
    }
    let saved: Option<(String, String, String)> = sqlx::query_as(
        &engine
            .db
            .sql("SELECT state,body,result FROM jobs WHERE tenant=? AND id=?"),
    )
    .bind(&scope.tenant)
    .bind(&state.transition)
    .fetch_optional(&engine.db.pool)
    .await?;
    let Some((job_state, body, previous_result)) = saved else {
        return status(&engine.db, scope, language).await;
    };
    if job_state != "uncertain" {
        return status(&engine.db, scope, language).await;
    }
    let effect: Effect = serde_json::from_str(&body)?;
    let Some(prepared_at) = effect.body["_group_transition"]["prepared_at"].as_i64() else {
        return Ok(text(language, "group_state.no_snapshot"));
    };
    // Each API call is bounded to 45 seconds; leave all preflight/write calls time
    // to settle before an operator explicitly reconciles the observed result.
    if at < prepared_at + 180 {
        return Ok(text(language, "group_state.waiting"));
    }
    let current = engine
        .api
        .call("getChat", json!({"chat_id":scope.chat}))
        .await?;
    let current = permissions(&current["permissions"])?;
    if current != effect.body["permissions"] {
        return Ok(text(language, "group_state.mismatch"));
    }
    let evidence = json!({"response":true,"received_at":at,"received_at_ms":at*1000,
        "verification":{"source":"getChat","actor":actor,"permissions":current,"original_outcome":"uncertain","previous_result":serde_json::from_str::<Value>(&previous_result).ok()}});
    let mut tx = engine.db.pool.begin().await?;
    let result=sqlx::query(&engine.db.sql("UPDATE jobs SET state='delivered',result=?,lease_until=0 WHERE tenant=? AND id=? AND state='uncertain'"))
        .bind(serde_json::to_string(&evidence)?).bind(&scope.tenant).bind(&state.transition).execute(&mut *tx).await?;
    if result.rows_affected() == 1 {
        engine
            .db
            .enqueue_tx(
                &mut tx,
                &format!("{}:observed", state.transition),
                &scope.tenant,
                scope.chat,
                "delivery_finish",
                &json!({"source":state.transition}),
                at,
            )
            .await?;
    }
    tx.commit().await?;
    if result.rows_affected() == 1 {
        super::delivery::finish(&engine.db, &scope.tenant, &state.transition, at).await?;
    }
    Ok(text(language, "group_state.verified"))
}
