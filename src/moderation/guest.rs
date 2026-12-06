//! 訪客機器人補刪 (10-06). Telegram's guest mode (Bot API 10.0, May 2026)
//! lets a bot that is in no group answer in one when a member names it, up
//! to three at a time; advertisers name their own. An answer reaches this
//! bot as a message (`guest_bot_caller_user`), most of the time: on the
//! owner's host about one in thirty never came (10-04 to 10-06, nine of
//! them left standing in two groups until an administrator saw them), and
//! what never comes cannot be judged.
//!
//! So once the group's rules remove one answer, the numbers around it are
//! looked at again. A supergroup numbers its messages one after another;
//! this bot is handed every member's message in that order (40,000 on the
//! host, none out of turn) and knows its own. A number in use that is
//! neither was never shown to it: it goes with the answer it came with.
//! No more go than bots were named and did not show: where all of them
//! answered, a number never shown is something else (another bot of the
//! group's, say) and stays. Nothing is kept past a restart, and a burst
//! that began before one is left alone.
//!
//! 訪客機器人全群封禁 (10-08, the user: 「所有群一起封」). The same few bots go
//! from group to group (nine of them sent the day's 99 answers, the busiest
//! three in three groups each), and one the platform never showed was left
//! standing again that evening. A guest bot banned from a group no longer
//! answers there, named or not (the host's record: 25 bans, 79 calls after
//! them, no answer). So the first answer of a guest bot that a rule about
//! what is said removes bans it from every supergroup this bot serves, the
//! ones it has not reached yet too; the rule's own mute or kick is not sent
//! to it, as either would lift the ban. A bot that is a member of a group
//! stays one.
use crate::{
    bot::{
        api::ApiError,
        engine::{Engine, is_member},
    },
    content::delivery,
    db::Job,
    model::{Effect, Message, Update},
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicI64, Ordering},
    },
};

/// The job that looks at a burst again.
pub const KIND: &str = "guest_sweep";
/// Messages noted per chat, and chats noted.
const KEEP: usize = 400;
const CHATS: usize = 512;
/// An answer this soon after the burst's last one is the same burst (ms).
const JOIN_MS: i64 = 10_000;
/// The caller's own message is looked for this long before the answer (ms).
const CALL_MS: i64 = 60_000;
/// A burst is looked at once its last answer is this old (s).
const SETTLE: i64 = 2;
/// Bots one message can call (the platform's limit), so the numbers above
/// the last one known that it is asked about at most.
const CALLED: u8 = 3;
/// A number is the burst's when it was in use this soon after its last
/// answer (ms): later, anything may have taken it.
const FRESH_MS: i64 = 8_000;
/// A number only this bot's own messages or the platform's word put in use
/// counts as never shown once updates were read this long after (ms): a
/// member's message can lag behind the others (6 seconds at worst on the
/// host, three times in 40,000).
const MARGIN_MS: i64 = 6_000;
/// A burst is looked at for this long (s).
const TTL: i64 = 90;
/// Numbers above the caller's message a burst reaches at most.
const SPAN: i64 = 40;
/// More numbers than this never shown in one burst is no burst: what was
/// noted is not to be trusted, and nothing is removed.
const MOST: usize = 6;
/// A send whose fate is unknown keeps its chat's bursts untouched for this
/// long around it (ms): its number may be the one never shown.
const UNSURE_MS: i64 = 120_000;
/// The rules whose removal of a guest bot's answer bans the bot: those
/// about what is said. 發言檢查 is about who the sender is, and a group
/// closed for the night removes whatever is sent.
pub const BAN_RULES: [&str; 4] = ["spam", "words", "ai", "nsfw"];
/// Where a ban's effect says it is a guest bot's (`spared` when sent).
const BAN_GUARD: &str = "_guest_ban";
/// What the moderation log says a guest bot's ban came from.
pub const BAN_SOURCE: &str = "guest";

#[derive(Clone, Copy)]
struct Note {
    /// This bot's own message; otherwise one it was handed.
    own: bool,
    from: i64,
    at_ms: i64,
    /// How many bots a member's message names (`named`).
    named: u8,
}
/// One member's call in a burst: how many bots they named, and which
/// answered where this bot could see.
#[derive(Default)]
struct Called {
    named: u8,
    shown: BTreeSet<i64>,
}
#[derive(Default)]
struct Burst {
    /// Numbers above this one are looked at: the caller's message, or the
    /// first answer when that message is not known.
    low: i64,
    last: i64,
    began_ms: i64,
    ended_ms: i64,
    callers: BTreeMap<i64, Called>,
    /// The platform was asked about the numbers above the last one known.
    asked: bool,
    /// Numbers the platform said are in use, and when it said so.
    in_use: BTreeMap<i64, i64>,
    swept: BTreeSet<i64>,
}
impl Burst {
    /// Answers that may have come unseen: the bots named that did not show.
    fn missing(&self) -> usize {
        self.callers
            .values()
            .map(|c| (c.named as usize).saturating_sub(c.shown.len()))
            .sum()
    }
}
#[derive(Default)]
struct Chat {
    notes: BTreeMap<i64, Note>,
    /// This bot's messages on their way here.
    sending: u32,
    /// When a send's fate was last unknown.
    unsure_ms: i64,
    bursts: BTreeMap<i64, Burst>,
}
/// What is known of each chat's recent numbers, and when updates were last
/// read. One per bot (`permission::LookupCache`).
pub struct Watch {
    chats: Mutex<HashMap<i64, Chat>>,
    read_ms: AtomicI64,
    born_ms: AtomicI64,
}
impl Default for Watch {
    fn default() -> Self {
        Self {
            chats: Mutex::default(),
            read_ms: AtomicI64::new(0),
            born_ms: AtomicI64::new(crate::db::now_millis()),
        }
    }
}
/// What `Watch::look` found of a burst.
pub enum Look {
    /// Nothing kept (a restart since, or it is over).
    Gone,
    /// One of this bot's sends there has an unknown fate: left alone.
    Unsure,
    /// Not yet: the burst is still settling, or a send is on its way.
    Later(i64),
    /// Ready, with the numbers to ask the platform about first.
    Ready(Vec<i64>),
}
/// One of this bot's messages on its way to a supergroup (`Watch::sending`).
pub struct Flight<'a> {
    watch: &'a Watch,
    chat: i64,
    landed: bool,
}
impl Flight<'_> {
    /// The platform's answer: the message's number is this bot's own; an
    /// answer that never came leaves its fate unknown.
    pub fn landed(mut self, result: &Result<Value, ApiError>, at_ms: i64) {
        self.landed = true;
        let mut chats = self.watch.lock();
        let chat = chats.entry(self.chat).or_default();
        chat.sending = chat.sending.saturating_sub(1);
        match result {
            Ok(response) => {
                let sent = match response {
                    Value::Array(items) => items.iter().collect(),
                    other => vec![other],
                };
                for id in sent.into_iter().filter_map(|v| v["message_id"].as_i64()) {
                    note(
                        chat,
                        id,
                        Note {
                            own: true,
                            from: 0,
                            at_ms,
                            named: 0,
                        },
                    );
                }
            }
            Err(ApiError::Transport | ApiError::InvalidResponse) => chat.unsure_ms = at_ms,
            // Refused: nothing was sent.
            Err(_) => {}
        }
    }
}
impl Drop for Flight<'_> {
    fn drop(&mut self) {
        // Dropped before its answer (a time limit): sent or not, unknown.
        if !self.landed {
            let mut chats = self.watch.lock();
            let chat = chats.entry(self.chat).or_default();
            chat.sending = chat.sending.saturating_sub(1);
            chat.unsure_ms = crate::db::now_millis();
        }
    }
}
fn note(chat: &mut Chat, id: i64, value: Note) {
    chat.notes.insert(id, value);
    while chat.notes.len() > KEEP {
        chat.notes.pop_first();
    }
}
impl Watch {
    fn lock(&self) -> MutexGuard<'_, HashMap<i64, Chat>> {
        self.chats.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// A message this bot was handed in a supergroup; `named`: how many bots
    /// a member names in it.
    pub fn received(&self, chat: i64, message: i64, from: i64, at_ms: i64, named: u8) {
        let mut chats = self.lock();
        if !chats.contains_key(&chat) && chats.len() >= CHATS {
            // The chat longest silent makes room.
            let idle = chats
                .iter()
                .filter(|(_, c)| c.sending == 0 && c.bursts.is_empty())
                .min_by_key(|(_, c)| c.notes.values().map(|n| n.at_ms).max().unwrap_or(0))
                .map(|(id, _)| *id);
            if let Some(idle) = idle {
                chats.remove(&idle);
            }
        }
        note(
            chats.entry(chat).or_default(),
            message,
            Note {
                own: false,
                from,
                at_ms,
                named,
            },
        );
    }
    /// A message of this bot's is about to be sent: until it lands, a new
    /// number in its chat may be its own. `None` for what sends no message
    /// or goes elsewhere than a group.
    pub fn sending(&self, method: &str, body: &Value) -> Option<Flight<'_>> {
        let sends = (method.starts_with("send") && method != "sendChatAction")
            || method.starts_with("copyMessage")
            || method.starts_with("forwardMessage");
        let chat = body["chat_id"].as_i64().filter(|id| *id < 0)?;
        if !sends {
            return None;
        }
        self.lock().entry(chat).or_default().sending += 1;
        Some(Flight {
            watch: self,
            chat,
            landed: false,
        })
    }
    /// Updates were read from the platform just now (the poll loop): what
    /// members sent before is in the inbox.
    pub fn read(&self, at_ms: i64) {
        self.read_ms.fetch_max(at_ms, Ordering::Relaxed);
    }
    /// When this watch began (tests set their own clock's).
    pub fn born(&self, at_ms: i64) {
        self.born_ms.store(at_ms, Ordering::Relaxed);
    }
    /// A removed answer of `bot`'s to `caller`: the first of a burst
    /// (`Some`, its key) or one more of the burst going on. `None` too for
    /// one from before this watch, whose surroundings it never saw.
    fn open(&self, chat: i64, answer: i64, bot: i64, caller: i64, at_ms: i64) -> Option<i64> {
        if at_ms < self.born_ms.load(Ordering::Relaxed) + 2_000 {
            return None;
        }
        let mut chats = self.lock();
        let chat = chats.entry(chat).or_default();
        // A burst no job closed (an update handled twice) does not stay.
        chat.bursts
            .retain(|_, b| at_ms - b.ended_ms <= (TTL + 60) * 1000);
        // The caller's own message: the newest of theirs under the answer
        // that names a bot, or else their newest (a reply to a guest bot
        // calls it too, naming nobody). Not known, nothing under the answer
        // is the burst's, and they may have named as many bots as the
        // platform calls.
        let theirs = || {
            chat.notes
                .range(..answer)
                .rev()
                .take_while(|(_, n)| n.at_ms >= at_ms - CALL_MS)
                .filter(|(_, n)| !n.own && n.from == caller)
        };
        let (low, named) = theirs()
            .find(|(_, n)| n.named > 0)
            .or_else(|| theirs().next())
            .map_or((answer, CALLED), |(id, n)| (*id, n.named.clamp(1, CALLED)));
        let first = match chat
            .bursts
            .iter_mut()
            .next_back()
            .filter(|(_, b)| at_ms - b.ended_ms <= JOIN_MS)
        {
            Some((first, burst)) => {
                burst.low = burst.low.min(low);
                burst.last = burst.last.max(answer);
                burst.ended_ms = burst.ended_ms.max(at_ms);
                (*first, false)
            }
            None => {
                chat.bursts.insert(
                    answer,
                    Burst {
                        low,
                        last: answer,
                        began_ms: at_ms,
                        ended_ms: at_ms,
                        ..Default::default()
                    },
                );
                (answer, true)
            }
        };
        let called = chat
            .bursts
            .get_mut(&first.0)
            .map(|b| b.callers.entry(caller).or_default());
        if let Some(called) = called {
            called.named = named;
            called.shown.insert(bot);
        }
        first.1.then_some(first.0)
    }
    fn look(&self, chat: i64, first: i64, at_ms: i64) -> Look {
        let mut chats = self.lock();
        let Some(Chat {
            notes,
            bursts,
            sending,
            unsure_ms,
        }) = chats.get_mut(&chat)
        else {
            return Look::Gone;
        };
        let Some(burst) = bursts.get_mut(&first) else {
            return Look::Gone;
        };
        if *unsure_ms >= burst.began_ms - UNSURE_MS {
            return Look::Unsure;
        }
        let settled = burst.ended_ms + SETTLE * 1000;
        if at_ms < settled {
            return Look::Later((settled - at_ms + 999) / 1000);
        }
        if *sending > 0 {
            return Look::Later(1);
        }
        // Asked once, while what is in use can only be the burst's, and
        // not once a member spoke after it: what is under their message
        // needs no asking, and what is above it is not the burst's.
        // Nor where every bot named answered: nothing of theirs is missing.
        let missing = burst.missing().min(CALLED as usize) as i64;
        if burst.asked
            || missing == 0
            || at_ms > burst.ended_ms + FRESH_MS
            || notes.range(burst.last + 1..).any(|(_, n)| !n.own)
        {
            return Look::Ready(vec![]);
        }
        let from = notes
            .keys()
            .next_back()
            .copied()
            .unwrap_or(0)
            .max(burst.last)
            + 1;
        Look::Ready((from..from + missing).collect())
    }
    /// The platform's word on the numbers asked about: `in_use` are; `done`
    /// unless it could not be asked (it is asked again while fresh).
    fn asked(&self, chat: i64, first: i64, in_use: &[i64], done: bool, at_ms: i64) {
        let mut chats = self.lock();
        if let Some(burst) = chats.get_mut(&chat).and_then(|c| c.bursts.get_mut(&first)) {
            burst.asked |= done;
            for id in in_use {
                burst.in_use.entry(*id).or_insert(at_ms);
            }
        }
    }
    /// The numbers of the burst never shown to this bot, to remove now, and
    /// whether others still wait for the updates to be read past them.
    /// `drained`: the chat has no update waiting in the inbox.
    fn decide(&self, chat: i64, first: i64, drained: bool) -> (Vec<i64>, bool) {
        let read_ms = self.read_ms.load(Ordering::Relaxed);
        let mut chats = self.lock();
        let Some(Chat { notes, bursts, .. }) = chats.get_mut(&chat) else {
            return (vec![], false);
        };
        let Some(burst) = bursts.get_mut(&first) else {
            return (vec![], false);
        };
        let fresh = burst.ended_ms + FRESH_MS;
        // The burst reaches its last answer, whatever else was noted in its
        // seconds above that, and what the platform said is in use.
        let top = notes
            .range(burst.last + 1..)
            .filter(|(_, n)| n.at_ms <= fresh)
            .map(|(id, _)| *id)
            .chain(
                burst
                    .in_use
                    .iter()
                    .filter(|(_, at)| **at <= fresh)
                    .map(|(id, _)| *id),
            )
            .fold(burst.last, i64::max)
            .min(burst.low + SPAN);
        let never: Vec<i64> = (burst.low + 1..=top)
            .filter(|id| !notes.contains_key(id) && !burst.swept.contains(id))
            .collect();
        if never.len() + burst.swept.len() > MOST {
            tracing::warn!(
                never_shown = never.len() + burst.swept.len(),
                "too many numbers never shown around guest answers; none removed"
            );
            bursts.remove(&first);
            return (vec![], false);
        }
        // The lowest first, and no more than answers are missing.
        let room = burst.missing().saturating_sub(burst.swept.len());
        let (mut remove, mut waiting) = (vec![], false);
        for id in never.into_iter().take(room) {
            // A member's message handed over above it: theirs come in
            // order, so this one was never going to be.
            if notes.range(id + 1..).any(|(_, n)| !n.own) {
                remove.push(id);
                continue;
            }
            // Only this bot's own messages and the platform's word say it
            // is in use, as of then: a member's message from before may
            // still be on its way.
            let since = notes
                .range(id + 1..)
                .map(|(_, n)| n.at_ms)
                .chain(burst.in_use.range(id..).map(|(_, at)| *at))
                .min();
            match since {
                Some(since) if drained && read_ms >= since + MARGIN_MS => remove.push(id),
                Some(_) => waiting = true,
                None => {}
            }
        }
        burst.swept.extend(remove.iter().copied());
        (remove, waiting)
    }
    fn close(&self, chat: i64, first: i64) {
        if let Some(chat) = self.lock().get_mut(&chat) {
            chat.bursts.remove(&first);
        }
    }
}

/// Who called the guest bot whose answer `message` is: a member, or a chat
/// (an anonymous administrator, a channel).
fn caller(message: &Message) -> Option<i64> {
    ["guest_bot_caller_user", "guest_bot_caller_chat"]
        .iter()
        .find_map(|key| message.extra.get(*key)?.get("id")?.as_i64())
}
/// A message this bot is handed in a supergroup it serves is noted, before
/// anything can fail: the numbers it was shown are what tell the others
/// apart.
pub fn seen(engine: &Engine, update: &Update) {
    let Some(message) = &update.message else {
        return;
    };
    if message.chat.kind == "supergroup" && engine.access.chat(message.chat.id) {
        let member = message.from.as_ref().is_some_and(|u| !u.is_bot);
        engine.lookups.guests.received(
            message.chat.id,
            message.message_id,
            message.from.as_ref().map_or(0, |u| u.id),
            message.date.saturating_mul(1000),
            if member { named(&message.text()) } else { 0 },
        );
    }
}
/// How many bots `text` names (`@…bot`, each once): those the platform may
/// call as guests, `CALLED` at most.
pub fn named(text: &str) -> u8 {
    let mut names = BTreeSet::new();
    for part in text.split('@').skip(1) {
        let name: String = part
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect::<String>()
            .to_ascii_lowercase();
        if name.len() > 3 && name.ends_with("bot") {
            names.insert(name);
        }
    }
    names.len().min(CALLED as usize) as u8
}
/// After the rules: a guest bot's answer they remove opens its burst, to be
/// looked at again in a moment (or joins the one going on), and bans the
/// bot from the groups (`banish`), which may take the rule's own penalty on
/// it out of `effects`.
pub async fn judged(
    engine: &Engine,
    update: &Update,
    effects: &mut Vec<Effect>,
    at: i64,
) -> Result<()> {
    let Some(message) = &update.message else {
        return Ok(());
    };
    let Some(caller) = caller(message).filter(|_| message.chat.kind == "supergroup") else {
        return Ok(());
    };
    let (chat, id) = (message.chat.id, message.message_id);
    let scope = engine.scope(chat);
    let removed = effects.iter().any(|e| {
        e.body["chat_id"] == chat
            && match e.method.as_str() {
                "deleteMessage" => e.body["message_id"] == id,
                "deleteMessages" => e.body["message_ids"]
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|v| *v == id)),
                _ => false,
            }
    }) || delivery::removal_due(&engine.db, &scope, id, at).await?;
    if !removed {
        return Ok(());
    }
    let bot = message.from.as_ref().map_or(0, |u| u.id);
    if let Some(first) =
        engine
            .lookups
            .guests
            .open(chat, id, bot, caller, message.date.saturating_mul(1000))
    {
        engine
            .db
            .enqueue(
                &format!("{}:guestsweep:{chat}:{first}", engine.tenant),
                &scope,
                KIND,
                &json!({"first":first,"until":at + TTL}),
                at + SETTLE,
            )
            .await?;
    }
    // The look above does not wait on it.
    if let Err(error) = banish(engine, message, effects, at).await {
        tracing::warn!(chat, bot, error = %error, "guest bot not banned from the groups");
    }
    Ok(())
}
/// 訪客機器人全群封禁: the guest bot whose answer `message` a rule about what
/// is said removes (`BAN_RULES`) is banned from every supergroup this bot
/// serves, once a day at most: a ban that failed, or a group joined since,
/// is made up for the next time the bot is seen. The rule's own penalty on
/// the bot leaves `effects`: a mute lifts a ban, and so does a kick's
/// release. Not a bot that is a member of this group: it answers as one, and
/// the group's penalty stands.
async fn banish(
    engine: &Engine,
    message: &Message,
    effects: &mut Vec<Effect>,
    at: i64,
) -> Result<()> {
    let Some(bot) = message
        .from
        .as_ref()
        .filter(|u| u.is_bot && u.id > 0 && u.id != engine.bot_id)
    else {
        return Ok(());
    };
    let (chat, id) = (message.chat.id, message.message_id);
    let Some(rule) = effects
        .iter()
        .filter(|e| e.body["chat_id"] == chat && e.body["message_id"] == id)
        .find_map(super::automatic::removal_rule)
        .filter(|rule| BAN_RULES.contains(&rule.as_str()))
    else {
        return Ok(());
    };
    let member = engine
        .api
        .call("getChatMember", json!({"chat_id":chat,"user_id":bot.id}))
        .await?;
    if is_member(&member) {
        return Ok(());
    }
    effects.retain(|e| !super::automatic::penalty_on(e, bot.id));
    let day = at.div_euclid(86_400);
    let key = |chat: i64| format!("{}:guestban:{chat}:{}:{day}", engine.tenant, bot.id);
    // Queued for this group today: for the others too, then.
    let queued: Option<String> = sqlx::query_scalar(
        &engine
            .db
            .sql("SELECT state FROM jobs WHERE tenant=? AND id=?"),
    )
    .bind(&engine.tenant)
    .bind(key(chat))
    .fetch_optional(&engine.db.pool)
    .await?;
    if queued.is_some() {
        return Ok(());
    }
    let listed: Vec<i64> = sqlx::query_scalar(&engine.db.sql(
        "SELECT chat_id FROM chats WHERE tenant=? AND active=1 AND kind='supergroup' ORDER BY chat_id",
    ))
    .bind(&engine.tenant)
    .fetch_all(&engine.db.pool)
    .await?;
    let mut chats: BTreeSet<i64> = listed
        .into_iter()
        .filter(|chat| engine.access.chat(*chat))
        .collect();
    chats.insert(chat);
    let scope = engine.scope(chat);
    let mut tx = engine.db.pool.begin().await?;
    for target in &chats {
        let mut ban = Effect::new(
            "banChatMember",
            json!({"chat_id":target,"user_id":bot.id,BAN_GUARD:{"chat":chat,"message":id}}),
        );
        super::modlog::Entry::new(0, bot.id, "ban", BAN_SOURCE).attach(&mut ban)?;
        engine
            .db
            .enqueue_tx(
                &mut tx,
                &key(*target),
                &engine.tenant,
                *target,
                "telegram",
                &serde_json::to_value(&ban)?,
                at,
            )
            .await?;
    }
    engine
        .db
        .audit_tx(
            &mut tx,
            &scope,
            bot.id,
            "guest_banned",
            &json!({"bot":bot.id,"username":bot.username,"message":id,"rule":rule,"chats":chats.len()}),
        )
        .await?;
    tx.commit().await?;
    tracing::info!(
        chat,
        bot = bot.id,
        rule,
        chats = chats.len(),
        "guest bot's answer removed; its ban from the groups queued"
    );
    Ok(())
}
/// Why a guest bot's ban (`banish`) is not to be sent after all, asked as
/// it is: the bot is a member of that group (banning removes it), or is
/// banned there for good already. A ban with an end (a kick's) is made one
/// for good.
pub async fn spared(engine: &Engine, effect: &Effect) -> Result<Option<&'static str>> {
    let chat = effect.body["chat_id"].as_i64().context("missing chat")?;
    let bot = effect.body["user_id"].as_i64().context("missing bot")?;
    if bot == engine.bot_id {
        return Ok(Some("this bot itself"));
    }
    match engine
        .api
        .call("getChatMember", json!({"chat_id":chat,"user_id":bot}))
        .await
    {
        Ok(member) if is_member(&member) => Ok(Some("the bot is a member here")),
        Ok(member)
            if member["status"] == "kicked" && member["until_date"].as_i64().unwrap_or(0) == 0 =>
        {
            Ok(Some("banned here already"))
        }
        Ok(_) => Ok(None),
        // Whether it is a member cannot be told: left alone.
        Err(error) if error.refused() => Ok(Some("the bot's standing here cannot be read")),
        Err(error) => Err(error.into()),
    }
}
/// Look at a burst again (the `guest_sweep` job): ask the platform about
/// the numbers above the last one known, once, and remove those that were
/// never shown to this bot. It comes back while some still wait.
pub async fn run(
    engine: &Engine,
    job: &Job,
    at_ms: i64,
    began: Option<std::time::Instant>,
) -> Result<()> {
    let at = at_ms / 1000;
    let chat = job.chat;
    let first = job.body["first"].as_i64().context("missing burst")?;
    let watch = &engine.lookups.guests;
    // Not looked at forever: the job carries its own end.
    let over = at >= job.body["until"].as_i64().unwrap_or(0);
    let ask = match watch.look(chat, first, at_ms) {
        Look::Gone => return engine.db.finish_job(&job.id, "done", "", at).await,
        Look::Unsure => {
            tracing::warn!(
                chat,
                "a send's fate is unknown; guest answers around it not looked at again"
            );
            watch.close(chat, first);
            return engine.db.finish_job(&job.id, "done", "", at).await;
        }
        Look::Later(_) if over => {
            watch.close(chat, first);
            return engine.db.finish_job(&job.id, "done", "", at).await;
        }
        Look::Later(seconds) => {
            return engine
                .db
                .finish_job(&job.id, "pending", "", at + seconds.max(1))
                .await;
        }
        Look::Ready(ask) => ask,
    };
    // The platform could not be asked: asked again in a moment, while fresh.
    let mut again = false;
    if !ask.is_empty() {
        let (mut in_use, mut done) = (vec![], true);
        for id in ask {
            match engine.api.message_exists(chat, id).await {
                Some(true) => in_use.push(id),
                // Not there, so neither are the numbers above it.
                Some(false) => break,
                None => {
                    done = false;
                    break;
                }
            }
        }
        // As of the platform's last word, not of when the job began.
        let asked_ms = at_ms + began.map_or(0, |b| b.elapsed().as_millis() as i64);
        tracing::info!(
            chat,
            burst = first,
            in_use = in_use.len(),
            answered = done,
            "numbers above guest answers asked about"
        );
        watch.asked(chat, first, &in_use, done, asked_ms);
        again = !done;
    }
    let waiting: i64 = sqlx::query_scalar(
        &engine
            .db
            .sql("SELECT COUNT(*) FROM inbox WHERE tenant=? AND state='pending' AND lane=?"),
    )
    .bind(&engine.tenant)
    .bind(chat)
    .fetch_one(&engine.db.pool)
    .await?;
    let (remove, more) = watch.decide(chat, first, waiting == 0);
    if !remove.is_empty() {
        let scope = engine.scope(chat);
        for id in &remove {
            delivery::delete_later(&engine.db, &scope, *id, at).await?;
        }
        engine
            .db
            .audit(
                &scope,
                0,
                "guest_swept",
                &json!({"burst":first,"messages":remove}),
            )
            .await?;
        tracing::info!(
            chat,
            burst = first,
            removed = remove.len(),
            "guest answers never shown removed"
        );
    }
    if (more || again) && !over {
        return engine.db.finish_job(&job.id, "pending", "", at + 2).await;
    }
    watch.close(chat, first);
    engine.db.finish_job(&job.id, "done", "", at).await
}
