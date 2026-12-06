//! 防洪排隊 (10-01, the 业主「能否做一下防洪」; 使用者: 一次進 1000 人時
//! 不能宕機、其他功能不能卡住、所有人排隊等前面的人驗證完；平常照一般模式，
//! 進群人數超過門檻才啟動；做成獨立模組).
//!
//! When a group's arrivals pass its threshold, newcomers queue here and are
//! verified in order, a fixed number at a time, by the usual 入群驗證 (its
//! mode, place, time limit and timeout action): no automatic pass while the
//! queue is on, one merged notice in the group instead of one per member,
//! and each member's time counted from when their notice or question
//! actually arrived. The module has its own table (`flood_queue`), settings
//! (`floodgate`), background loop (`worker`) and send pacer (`pacer`); the
//! rest of the bot calls it at a few points only. See
//! Docs/design/防洪排隊模組-設計-20261001.md.
pub mod pacer;
pub mod queue;
pub mod settings;
pub mod worker;

use crate::{
    bot::{engine::Engine, lang, ui},
    db::Database,
    model::{Effect, Scope, User},
    moderation::auth,
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

/// On in the service (`runtime::serve`); off elsewhere, so a tool or a test
/// that drives the engine directly sees the usual path unless it asks.
static ENABLED: AtomicBool = AtomicBool::new(false);
pub fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
}
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}
/// Recent arrivals per (tenant, group), for the threshold: (time, member).
type Arrivals = HashMap<(String, i64), VecDeque<(i64, i64)>>;
static ARRIVALS: LazyLock<Mutex<Arrivals>> = LazyLock::new(Default::default);
/// Groups whose queue is open (waiting or answering), and until when a
/// group counts as flooded by its arrivals alone.
static OPEN: LazyLock<Mutex<HashSet<(String, i64)>>> = LazyLock::new(Default::default);
static FLOODED_UNTIL: LazyLock<Mutex<HashMap<(String, i64), i64>>> =
    LazyLock::new(Default::default);
/// Wakes the worker: someone queued, answered or opened the bot.
pub static WAKE: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);

fn key(scope: &Scope) -> (String, i64) {
    (scope.tenant.clone(), scope.chat)
}
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
/// Count `user`'s arrival at `at` (once: a member who joined brings two
/// events): how many arrived within the last `trigger_seconds`, this one
/// included. Reaching `trigger_count` floods the group for a window from now.
fn arrive(scope: &Scope, user: i64, at: i64, settings: &settings::Floodgate) -> usize {
    let mut arrivals = lock(&ARRIVALS);
    let times = arrivals.entry(key(scope)).or_default();
    while times
        .front()
        .is_some_and(|(t, _)| *t <= at - settings.trigger_seconds)
    {
        times.pop_front();
    }
    if !times.iter().any(|(_, u)| *u == user) {
        times.push_back((at, user));
    }
    while times.len() > 5_000 {
        times.pop_front();
    }
    let count = times.len();
    if count as i64 >= settings.trigger_count {
        lock(&FLOODED_UNTIL).insert(key(scope), at + settings.trigger_seconds);
    }
    count
}
pub(crate) fn mark_open(scope: &Scope, open: bool) {
    let mut groups = lock(&OPEN);
    if open {
        groups.insert(key(scope));
    } else {
        groups.remove(&key(scope));
    }
}
/// A flood is on in the group: its queue is open, or its arrivals crossed
/// the threshold within the last window.
pub fn flooded(scope: &Scope, at: i64) -> bool {
    enabled()
        && (lock(&OPEN).contains(&key(scope))
            || lock(&FLOODED_UNTIL)
                .get(&key(scope))
                .is_some_and(|until| *until > at))
}
/// Welcomes wait while a flood is on: the queue's notice greets the group's
/// newcomers instead of one message each (`welcome::ready_tx`).
pub fn quiet(scope: &Scope, at: i64) -> bool {
    flooded(scope, at)
}
/// A member waiting in the group's queue (muted): their messages go, as a
/// member's under verification do (`Engine::message`).
pub async fn holds(db: &Database, scope: &Scope, user: i64) -> Result<bool> {
    if !enabled() || !lock(&OPEN).contains(&key(scope)) {
        return Ok(false);
    }
    queue::holding(db, scope, user).await
}
/// 入群放行 (`/入群`, 10-03): the member leaves the queue wherever they are
/// in it, so no turn of theirs comes. Whether they were queued.
pub async fn release(db: &Database, scope: &Scope, user: i64, at: i64) -> Result<bool> {
    let Some(entry) = queue::current(db, scope, user).await? else {
        return Ok(false);
    };
    queue::end(db, scope, &entry, "released", at).await?;
    WAKE.notify_one();
    Ok(true)
}
/// The member's group rights while they wait: muted, as 入群驗證 does.
pub(crate) fn mute(chat: i64, user: i64, cycle: &str) -> Effect {
    Effect::new(
        "restrictChatMember",
        json!({"chat_id":chat,"user_id":user,"permissions":{"can_send_messages":false},
            "use_independent_chat_permissions":true,
            "_member_visit":{"chat":chat,"user":user,"cycle":cycle},
            "_floodgate":{"class":"normal"}}),
    )
}

/// A newcomer reaching `Engine::join` past the blacklist and the visit's
/// bookkeeping (`trusted`: someone else brought them in, or they arrived as
/// an administrator; those go the usual way). During a flood, with 入群驗證
/// on, they queue here: `Some` (with what to send now); `None` otherwise.
#[allow(clippy::too_many_arguments)]
pub async fn intercept(
    engine: &Engine,
    scope: &Scope,
    user: &User,
    request: bool,
    user_chat: i64,
    cycle: &str,
    seq: i64,
    trusted: bool,
    verification: &auth::Settings,
    at: i64,
) -> Result<Option<Vec<Effect>>> {
    if !enabled() {
        return Ok(None);
    }
    // Another event of an arrival already queued (the service message after
    // the member update), or a request the queue let in arriving.
    if let Some(entry) = queue::find(&engine.db, scope, user.id, cycle).await? {
        if entry.state == "waiting" && entry.kind == queue::CONVERTED && !request {
            // Muted again now that they are in, once for the arrival's
            // two events (the job's id is the arrival's).
            engine
                .db
                .enqueue(
                    &format!(
                        "{}:flood-arrived:{}:{}:{cycle}",
                        scope.tenant, scope.chat, user.id
                    ),
                    scope,
                    "telegram",
                    &serde_json::to_value(mute(scope.chat, user.id, cycle))?,
                    at,
                )
                .await?;
        }
        return Ok(Some(vec![]));
    }
    // Already being verified the usual way (from before the flood).
    if trusted || auth::has_challenge(&engine.db, scope, user.id, cycle).await? {
        return Ok(None);
    }
    let settings = engine
        .db
        .settings::<settings::Floodgate>(scope, settings::KEY)
        .await?
        .bounded();
    let arrived = arrive(scope, user.id, at, &settings);
    if !verification.enabled {
        return Ok(None);
    }
    if (arrived as i64) < settings.trigger_count && !queue::open(&engine.db, scope).await? {
        return Ok(None);
    }
    queue::insert(
        &engine.db,
        scope,
        user,
        cycle,
        seq,
        if request {
            queue::REQUEST
        } else {
            queue::DIRECT
        },
        user_chat,
        at,
    )
    .await?;
    mark_open(scope, true);
    WAKE.notify_one();
    // A member who joined waits muted; a request waits in Telegram's list.
    Ok(Some(if request {
        vec![]
    } else {
        vec![mute(scope.chat, user.id, cycle)]
    }))
}

/// `/start fq_<group>` in private: the queue's button. The member can be
/// reached from now on; whose turn it is gets their question, the others
/// their place in the queue.
pub async fn open(
    engine: &Engine,
    chat: i64,
    user: &User,
    language: &str,
    at: i64,
) -> Result<Vec<Effect>> {
    let scope = engine.scope(chat);
    let hint = |text: String| vec![ui::hint(user.id, &text)];
    if engine.require_scope(chat).await.is_err() {
        return Ok(hint(ui::text(language, "verify.gone")));
    }
    let Some(entry) = queue::current(&engine.db, &scope, user.id).await? else {
        // Not queued (the flood is over): a question already out is theirs.
        if let Some(nonce) = pending_private(&engine.db, &scope, user.id).await? {
            return engine
                .verify_start_link(&format!("{chat}_{nonce}"), user, language, at)
                .await;
        }
        return Ok(hint(
            lang::choose(
                language,
                "目前沒有需要你驗證的項目。",
                "目前没有需要你验证的项目。",
                "There is nothing for you to verify now.",
            )
            .to_owned(),
        ));
    };
    queue::reachable(&engine.db, &scope, &entry).await?;
    WAKE.notify_one();
    if entry.state == "active" && !entry.nonce.is_empty() {
        if pending_private(&engine.db, &scope, user.id)
            .await?
            .as_deref()
            == Some(entry.nonce.as_str())
        {
            return engine
                .verify_start_link(&format!("{chat}_{}", entry.nonce), user, language, at)
                .await;
        }
        return Ok(hint(
            lang::choose(
                language,
                "輪到你了，請回群裡完成驗證。",
                "轮到你了，请回群里完成验证。",
                "It is your turn: answer in the group.",
            )
            .to_owned(),
        ));
    }
    let ahead = queue::ahead(&engine.db, &scope, entry.seq).await?;
    let title = engine.verify_title(chat).await;
    Ok(hint(
        lang::choose(
            language,
            "你正在「{group}」排隊驗證，前面還有 {ahead} 人。輪到你時我會私訊你驗證題，請不要刪除這個對話。",
            "你正在「{group}」排队验证，前面还有 {ahead} 人。轮到你时我会私信你验证题，请不要删除这个对话。",
            "You are in the queue for “{group}”, {ahead} ahead of you. I will send your question here when it is your turn; keep this chat.",
        )
        .replace("{group}", &title)
        .replace("{ahead}", &ahead.to_string()),
    ))
}
/// The nonce of the member's question still waiting in private, if any.
async fn pending_private(db: &Database, scope: &Scope, user: i64) -> Result<Option<String>> {
    let body: Option<String> = sqlx::query_scalar(&db.sql(
        "SELECT body FROM verifications WHERE tenant=? AND chat_id=? AND user_id=? AND state='pending'",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_optional(&db.pool)
    .await?;
    let Some(body) = body else {
        return Ok(None);
    };
    let challenge: auth::Challenge = serde_json::from_str(&body)?;
    Ok((challenge.destination > 0).then_some(challenge.nonce))
}

/// One of the queue's messages was delivered (`delivery::finish`, in its
/// transaction): the members it named or asked get their time from now.
pub async fn delivered_tx(
    db: &Database,
    tx: &mut sqlx::Transaction<'_, sqlx::Any>,
    tenant: &str,
    marker: &Value,
    delivered_at: i64,
) -> Result<()> {
    let Some(timers) = marker.get("timers").and_then(Value::as_array) else {
        return Ok(());
    };
    let chat = marker["chat"]
        .as_i64()
        .context("missing flood queue chat")?;
    let scope = Scope {
        tenant: tenant.into(),
        chat,
    };
    for timer in timers {
        let user = timer[0].as_i64().context("missing flood queue user")?;
        let nonce = timer[1].as_str().context("missing flood queue nonce")?;
        let timeout = timer[2]
            .as_i64()
            .context("missing flood queue time limit")?;
        auth::restart_timer_tx(db, tx, &scope, user, nonce, timeout, delivered_at).await?;
        queue::noticed_tx(db, tx, &scope, user, nonce, delivered_at).await?;
    }
    Ok(())
}

/// The group's state for its page: whether a flood is on, and the queue.
pub async fn status(db: &Database, scope: &Scope, at: i64) -> Result<(bool, i64, i64, i64)> {
    let (waiting, active) = queue::counts(db, scope).await?;
    let passed: i64 = queue::ended_since(db, scope, at - 60)
        .await?
        .into_iter()
        .filter(|(reason, _)| reason == "passed" || reason == "released")
        .map(|(_, n)| n)
        .sum();
    Ok((
        flooded(scope, at) || waiting + active > 0,
        waiting,
        active,
        passed,
    ))
}
/// For tests: forget what was counted.
pub fn reset() {
    lock(&ARRIVALS).clear();
    lock(&OPEN).clear();
    lock(&FLOODED_UNTIL).clear();
}
