//! The flood queue's loop (受監管, like the other background loops): each
//! round, for each group with a queue, it frees the places of members who
//! finished or left, lets in (muted) the requests it can no longer reach,
//! starts the oldest waiting up to the group's places, posts the group's
//! notice and the requests' queue messages, and logs one line a group every
//! half minute (the rest of its bookkeeping stays at debug level).
use super::{
    queue::{self, Entry},
    settings::{self, Floodgate},
};
use crate::{
    bot::{engine::Engine, lang},
    content::{delivery::AfterSend, welcome},
    model::{Effect, Scope},
    moderation::{auth, warnings},
    supervisor::Beat,
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

/// A request's private chat can be written to for five minutes after it
/// asked (Telegram); one not reached by then is let in, muted, and waits in
/// the group instead (使用者 10-01「先批准進群，然後立刻禁言」).
pub const REACH_BY: i64 = 270;
/// The group's notice at most this often; a queue-only one this often.
const NOTICE_EVERY: i64 = 15;
const NOTICE_QUEUE_EVERY: i64 = 60;
/// Members named in one notice (the rest in the next).
const NOTICE_NAMES: usize = 40;
/// Members started per group and round (a round is about a second), and
/// queue messages per round: together about what the pacer lets verification
/// send in a second (`pacer`: 25, less a reserve of 5), so they wait there
/// rather than pile up in the job runner.
const START_PER_ROUND: i64 = 15;
const CONTACT_PER_ROUND: i64 = 15;
/// One summary line per group this often.
const SUMMARY_EVERY: i64 = 30;
/// How often answering members are checked for having left the group.
const LEFT_EVERY: i64 = 10;
/// Time a member waiting for the group's notice gets on top of the time
/// limit; the notice restarts their time when it arrives, so a notice held
/// back by Telegram's limits does not cost them their turn.
pub const NOTICE_GRACE: i64 = 300;
/// Rounds are at least this far apart (arrivals wake the loop).
const MIN_ROUND: Duration = Duration::from_millis(300);

#[derive(Default)]
struct Memory {
    notice_at: HashMap<i64, i64>,
    summary_at: HashMap<i64, i64>,
    left_at: HashMap<i64, i64>,
    since: HashMap<i64, i64>,
}

pub async fn run(engine: Engine, beat: Beat, cancel: CancellationToken) {
    let mut memory = Memory::default();
    while !cancel.is_cancelled() {
        beat.touch();
        let at = crate::db::now();
        match queue::groups(&engine.db, &engine.tenant).await {
            Ok(groups) => {
                let open: HashSet<i64> = groups.iter().copied().collect();
                for chat in memory.since.keys().copied().collect::<Vec<_>>() {
                    if !open.contains(&chat) {
                        close(&engine, chat, at, &mut memory).await;
                    }
                }
                for chat in groups {
                    let scope = engine.scope(chat);
                    super::mark_open(&scope, true);
                    memory.since.entry(chat).or_insert(at);
                    if let Err(error) = round(&engine, &scope, at, &mut memory).await {
                        tracing::warn!(chat, error = %format!("{error:#}"), "flood queue round failed");
                    }
                    beat.touch();
                }
            }
            Err(_) => tracing::error!("cannot read the flood queue"),
        }
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = tokio::time::sleep(MIN_ROUND) => {},
        }
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = super::WAKE.notified() => {},
            _ = tokio::time::sleep(Duration::from_millis(700)) => {},
        }
    }
}
/// The group's queue emptied: back to the usual path.
async fn close(engine: &Engine, chat: i64, at: i64, memory: &mut Memory) {
    let scope = engine.scope(chat);
    super::mark_open(&scope, false);
    let since = memory.since.remove(&chat).unwrap_or(at);
    memory.notice_at.remove(&chat);
    memory.summary_at.remove(&chat);
    memory.left_at.remove(&chat);
    let ended = queue::ended_since(&engine.db, &scope, since)
        .await
        .unwrap_or_default();
    tracing::info!(chat, seconds = at - since, ended = ?ended, "flood queue closed");
}

/// One group's round (public for tests, which drive it without the loop).
pub async fn round_once(engine: &Engine, chat: i64, at: i64) -> Result<()> {
    let scope = engine.scope(chat);
    super::mark_open(&scope, true);
    round(engine, &scope, at, &mut Memory::default()).await
}

async fn round(engine: &Engine, scope: &Scope, at: i64, memory: &mut Memory) -> Result<()> {
    let db = &engine.db;
    let verification: auth::Settings = db.settings(scope, "verification").await?;
    let settings = db
        .settings::<Floodgate>(scope, settings::KEY)
        .await?
        .bounded();
    if !verification.enabled {
        return release_all(engine, scope, at).await;
    }
    // Members answering who finished (or left): their places free up.
    let check_left = at - memory.left_at.get(&scope.chat).copied().unwrap_or(0) >= LEFT_EVERY;
    if check_left {
        memory.left_at.insert(scope.chat, at);
    }
    let mut answering = 0;
    for entry in queue::in_state(db, scope, "active", 1000).await? {
        match finished(db, scope, &entry, check_left).await? {
            Some(reason) => queue::end(db, scope, &entry, reason, at).await?,
            None => answering += 1,
        }
    }
    // Requests about to be out of reach: let in, muted.
    for entry in queue::due_requests(db, scope, at - REACH_BY, 200).await? {
        let_in(engine, scope, &entry, at).await?;
    }
    // Free places, oldest first.
    let places = if auth::answers_in_group(&verification) {
        settings.slots_group
    } else {
        settings.slots_private
    };
    let free = (places - answering).clamp(0, START_PER_ROUND);
    if free > 0 {
        for entry in queue::in_state(db, scope, "waiting", free).await? {
            start(engine, scope, &verification, &entry, at).await?;
        }
    }
    // The group's notice: who is to answer now, and how many wait muted in
    // the group (群內作答: only how many wait; each question names its
    // member). Requests waiting cannot read it: they get their own message.
    let in_group = auth::answers_in_group(&verification);
    let unnamed = if in_group {
        vec![]
    } else {
        queue::unnamed(db, scope, NOTICE_NAMES as i64).await?
    };
    let waiting = queue::waiting_in_group(db, scope).await?;
    let last = memory.notice_at.get(&scope.chat).copied().unwrap_or(0);
    if (!unnamed.is_empty() && at - last >= NOTICE_EVERY)
        || (waiting > 0 && at - last >= NOTICE_QUEUE_EVERY)
    {
        notice(
            engine,
            scope,
            &unnamed,
            waiting,
            verification.timeout_seconds,
            in_group,
            at,
        )
        .await?;
        memory.notice_at.insert(scope.chat, at);
    }
    // Requests waiting: their place in the queue, while they can be reached.
    for entry in queue::uncontacted(db, scope, at - REACH_BY, CONTACT_PER_ROUND).await? {
        contact(engine, scope, &entry, at).await?;
    }
    let last = memory.summary_at.get(&scope.chat).copied().unwrap_or(0);
    if at - last >= SUMMARY_EVERY {
        memory.summary_at.insert(scope.chat, at);
        let (waiting, answering) = queue::counts(db, scope).await?;
        let ended = queue::ended_since(db, scope, at - SUMMARY_EVERY).await?;
        tracing::info!(chat = scope.chat, waiting, answering, ended = ?ended, "flood queue");
    }
    Ok(())
}

/// Why an answering member's turn is over (`None`: still answering).
async fn finished(
    db: &crate::db::Database,
    scope: &Scope,
    entry: &Entry,
    check_left: bool,
) -> Result<Option<&'static str>> {
    let row: Option<(String, String)> = sqlx::query_as(
        &db.sql("SELECT body,state FROM verifications WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(entry.user)
    .fetch_optional(&db.pool)
    .await?;
    let Some((body, state)) = row else {
        return Ok(Some("missing"));
    };
    let challenge: auth::Challenge = serde_json::from_str(&body)?;
    if challenge.nonce != entry.nonce {
        return Ok(Some("superseded"));
    }
    Ok(match state.as_str() {
        "pending" => {
            if check_left
                && entry.in_group()
                && !welcome::current(db, scope, entry.user, &entry.cycle).await?
            {
                Some("left")
            } else {
                None
            }
        }
        "passed" | "released" => Some("passed"),
        "expired" => Some("expired"),
        _ => Some("ended"),
    })
}

/// The group's rights for a member who passes (入群驗證 restores these).
async fn permissions(engine: &Engine, chat: i64) -> Result<Value> {
    let info = engine.chat_as(chat, false).await?;
    info.get("permissions")
        .cloned()
        .context("無法取得群組權限。")
}

/// Start one waiting member's turn with the group's 入群驗證.
async fn start(
    engine: &Engine,
    scope: &Scope,
    verification: &auth::Settings,
    entry: &Entry,
    at: i64,
) -> Result<()> {
    let db = &engine.db;
    if entry.in_group() && !welcome::current(db, scope, entry.user, &entry.cycle).await? {
        return queue::end(db, scope, entry, "left", at).await;
    }
    let request = entry.kind == queue::REQUEST;
    if request && !entry.reachable && at - entry.arrived_at >= REACH_BY {
        // Out of reach: let in first (this round's `due_requests` missed it).
        return let_in(engine, scope, entry, at).await;
    }
    // Whether they opened the bot, as it is now (they may have while this
    // round was under way).
    let reachable = queue::find(db, scope, entry.user, &entry.cycle)
        .await?
        .map_or(entry.reachable, |now| now.reachable);
    let ask_now = request || reachable;
    let user = entry.member()?;
    let (member_language, _) = db.preferences(&engine.tenant, entry.user).await?;
    let info = auth::StartInfo {
        username: engine.username.clone(),
        out_of_scope: !engine.access.chat(entry.user),
        title: engine.verify_title(scope.chat).await,
        group_language: lang::default_language(),
        member_language,
        webapp: crate::clonerun::webapp_available(&engine.tenant),
        smart: verification.mode == auth::Mode::Smart
            && engine.ai.ready(db, &engine.tenant).await?,
    };
    let started = auth::start_queued(
        db,
        scope,
        &user,
        if request { entry.user_chat } else { scope.chat },
        request,
        verification,
        permissions(engine, scope.chat).await?,
        at,
        &info,
        ask_now,
        NOTICE_GRACE,
    )
    .await?;
    // Asked already: in private, or in the group (群內作答).
    let told = ask_now || auth::answers_in_group(verification);
    match started {
        Some(nonce) => queue::activate(db, scope, entry, &nonce, at, told).await,
        // A challenge of this visit already exists (started the usual way
        // before the flood): that one decides.
        None => queue::end(db, scope, entry, "existing", at).await,
    }
}

/// A request that can no longer be reached in private: muted, then let in;
/// it keeps its place and answers as a member who joined. The mute goes
/// first and again on arrival (`intercept`), should Telegram not keep it for
/// someone not in the group yet.
async fn let_in(engine: &Engine, scope: &Scope, entry: &Entry, at: i64) -> Result<()> {
    let db = &engine.db;
    let mut tx = db.pool.begin().await?;
    let mute = super::mute(scope.chat, entry.user, &entry.cycle);
    let approve = Effect::new(
        "approveChatJoinRequest",
        json!({"chat_id":scope.chat,"user_id":entry.user,"_floodgate":{"class":"normal"}}),
    );
    // Claimed in id order within a member's lane: the mute first.
    for (name, effect) in [("letin1-mute", mute), ("letin2-approve", approve)] {
        db.enqueue_tx(
            &mut tx,
            &format!(
                "{}:flood-{name}:{}:{}:{}",
                scope.tenant, scope.chat, entry.user, entry.cycle
            ),
            &scope.tenant,
            scope.chat,
            "telegram",
            &serde_json::to_value(effect)?,
            at,
        )
        .await?;
    }
    tx.commit().await?;
    queue::convert(db, scope, entry).await?;
    tracing::debug!(
        chat = scope.chat,
        user = entry.user,
        "flood queue let a request in, muted"
    );
    Ok(())
}

/// The group's notice: the members whose turn it is, named, and how many
/// wait; one button to the private chat. A newer one replaces it; the named
/// members' time starts when it arrives (`delivered_tx`). `in_group`
/// (群內作答): how many wait, and that their question comes in the group.
async fn notice(
    engine: &Engine,
    scope: &Scope,
    unnamed: &[Entry],
    waiting: i64,
    timeout: i64,
    in_group: bool,
    at: i64,
) -> Result<()> {
    let language = lang::default_language();
    let mut names = vec![];
    let mut timers = vec![];
    for entry in unnamed {
        let user = entry.member()?;
        names.push(warnings::mention(&user));
        timers.push(json!([entry.user, entry.nonce, timeout]));
    }
    let mut text = format!(
        "🌊 <b>{}</b>",
        lang::choose(
            &language,
            "入群人數較多，正在排隊驗證",
            "入群人数较多，正在排队验证",
            "Many are joining: verification is queued",
        )
    );
    if !names.is_empty() {
        text.push_str(&format!(
            "\n\n{}\n{}",
            lang::choose(
                &language,
                "輪到以下成員驗證（請在 {time}內完成）：",
                "轮到以下成员验证（请在 {time}内完成）：",
                "Your turn to verify (within {time}):",
            )
            .replace("{time}", &auth::span(&language, timeout)),
            names.join("、")
        ));
    }
    text.push_str("\n\n");
    text.push_str(
        &if in_group {
            lang::choose(
                &language,
                "還有 {n} 人排隊中。輪到你時，我會在群裡提到你並出題，請留意。",
                "还有 {n} 人排队中。轮到你时，我会在群里提到你并出题，请留意。",
                "{n} are waiting. When it is your turn I will mention you here with your question.",
            )
            .replace("{n}", &waiting.to_string())
        } else if waiting > 0 {
            lang::choose(
                &language,
                "還有 {n} 人排隊中。請先點下方按鈕打開私聊，輪到你時我會私訊你驗證題。",
                "还有 {n} 人排队中。请先点下方按钮打开私聊，轮到你时我会私信你验证题。",
                "{n} more are waiting. Open the private chat with the button below; I will send your question there when it is your turn.",
            )
            .replace("{n}", &waiting.to_string())
        } else {
            lang::choose(
                &language,
                "請點下方按鈕到私聊完成驗證。",
                "请点下方按钮到私聊完成验证。",
                "Use the button below to verify in private.",
            )
            .to_owned()
        },
    );
    let mut effect = Effect::new(
        "sendMessage",
        json!({"chat_id":scope.chat,"text":text,"parse_mode":"HTML",
            "_floodgate":{"chat":scope.chat,"timers":timers,"class":"normal"}}),
    );
    if !in_group {
        effect.body["reply_markup"] = json!({"inline_keyboard":[[{
            "text":lang::choose(&language, "🔐 開始驗證", "🔐 开始验证", "🔐 Verify"),
            "url":format!("https://t.me/{}?start=fq_{}", engine.username, scope.chat)}]]});
    }
    AfterSend {
        delete_after: (timeout + 60).min(crate::content::delivery::MAX_DELETE_DELAY),
        replace_slot: format!("floodgate:{}", scope.chat),
        ..Default::default()
    }
    .attach(&mut effect)?;
    engine
        .db
        .enqueue(
            &format!("{}:flood-notice:{}:{at}", scope.tenant, scope.chat),
            scope,
            "telegram",
            &serde_json::to_value(effect)?,
            at,
        )
        .await?;
    Ok(())
}

/// A waiting request's queue message: its place, and a button that opens
/// the private chat (then it can be reached whenever its turn comes).
async fn contact(engine: &Engine, scope: &Scope, entry: &Entry, at: i64) -> Result<()> {
    let db = &engine.db;
    let (language, _) = db.preferences(&engine.tenant, entry.user).await?;
    let language = if language.is_empty() {
        lang::default_language()
    } else {
        language
    };
    let ahead = queue::ahead(db, scope, entry.seq).await?;
    let title = engine.verify_title(scope.chat).await;
    let text = lang::choose(
        &language,
        "📋 「{group}」入群人數較多，正在排隊驗證。\n你排在第 {place} 位（前面還有 {ahead} 人）。\n\n請點下方「✅ 保持排隊」打開和我的對話，輪到你時我會私訊你驗證題。沒點的話，輪到你時我可能聯絡不到你，會先讓你進群並禁言，再在群裡通知你驗證。",
        "📋 「{group}」入群人数较多，正在排队验证。\n你排在第 {place} 位（前面还有 {ahead} 人）。\n\n请点下方「✅ 保持排队」打开和我的对话，轮到你时我会私信你验证题。没点的话，轮到你时我可能联系不到你，会先让你进群并禁言，再在群里通知你验证。",
        "📋 Many are joining “{group}”: verification is queued.\nYou are number {place} ({ahead} ahead of you).\n\nPress “✅ Keep my place” below to open a chat with me; I will send your question there when it is your turn. Otherwise I may not reach you then: you would be let in muted and told in the group.",
    )
    .replace("{group}", &lang::escape_html(&title))
    .replace("{place}", &(ahead + 1).to_string())
    .replace("{ahead}", &ahead.to_string());
    let effect = Effect::new(
        "sendMessage",
        json!({"chat_id":entry.user_chat,"text":text,"parse_mode":"HTML",
            "reply_markup":{"inline_keyboard":[[{"text":lang::choose(&language, "✅ 保持排隊", "✅ 保持排队", "✅ Keep my place"),
                "url":format!("https://t.me/{}?start=fq_{}", engine.username, scope.chat)}]]},
            "_floodgate":{"class":"normal"}}),
    );
    db.enqueue(
        &format!(
            "{}:flood-contact:{}:{}:{}",
            scope.tenant, scope.chat, entry.user, entry.cycle
        ),
        &Scope {
            tenant: scope.tenant.clone(),
            chat: entry.user_chat,
        },
        "telegram",
        &serde_json::to_value(effect)?,
        at,
    )
    .await?;
    queue::contacted(db, scope, entry, at).await
}

/// 入群驗證 was turned off during a flood: members waiting in the group get
/// their rights back, requests stay in Telegram's list for the
/// administrators, members answering finish as they are.
async fn release_all(engine: &Engine, scope: &Scope, at: i64) -> Result<()> {
    let db = &engine.db;
    let rights = permissions(engine, scope.chat).await?;
    for entry in queue::in_state(db, scope, "waiting", 1000).await? {
        if entry.in_group() {
            engine
                .db
                .enqueue(
                    &format!(
                        "{}:flood-release:{}:{}:{}",
                        scope.tenant, scope.chat, entry.user, entry.cycle
                    ),
                    scope,
                    "telegram",
                    &serde_json::to_value(Effect::new(
                        "restrictChatMember",
                        json!({"chat_id":scope.chat,"user_id":entry.user,"permissions":rights,
                            "use_independent_chat_permissions":true,
                            "_member_visit":{"chat":scope.chat,"user":entry.user,"cycle":entry.cycle}}),
                    ))?,
                    at,
                )
                .await?;
        }
        queue::end(db, scope, &entry, "verification_off", at).await?;
    }
    for entry in queue::in_state(db, scope, "active", 1000).await? {
        queue::end(db, scope, &entry, "verification_off", at).await?;
    }
    Ok(())
}
