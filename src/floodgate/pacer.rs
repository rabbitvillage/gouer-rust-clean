//! 送出限速器 (10-01): Telegram's published limits kept on this side, so a
//! burst of sends waits its turn here instead of drawing 429s and retrying
//! (core.telegram.org/bots/faq: about 30 messages a second in all, 20 a
//! minute in one group, one a second in one private chat). Every job send
//! asks first (`admit`); a 429 anyone draws pauses that chat, or all private
//! messages, for as long as Telegram says (`cooled`). It only counts calls:
//! what a message says, and whether it goes at all, stay the caller's.
//!
//! Priority is a reserve: work that can wait (welcomes, group ads) leaves
//! the last few of a bucket's tokens to the rest, and verification leaves a
//! few to clicks and moderation, so a flood of either never starves a menu
//! answer. And what must wait is given its turn: each send put back gets the
//! next free slot of its bucket (one every 1/rate seconds), so a thousand
//! sends put back come due spread out at the rate they can go, instead of
//! all coming back the next second, being claimed and put back again, and
//! crowding everything else out of the job runner's rounds (measured 10-01:
//! verification's own sends waited 49 seconds behind them).
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

/// On in the service (`runtime::serve`); off elsewhere, where tests drive
/// sends at a fixed clock.
static ENABLED: AtomicBool = AtomicBool::new(false);
pub fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
}
fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Menu answers and moderation.
    Interactive,
    /// Verification (questions, mutes, approvals) and the flood queue's own
    /// sends.
    Normal,
    /// Welcomes and group ads.
    Background,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// A new message: counts against the chat and against all messages.
    Message,
    /// An edit: counts against all messages only.
    Edit,
    /// An administrator action or deletion.
    Operation,
    /// Reads, callback answers and the like: not paced.
    Free,
}
fn kind(method: &str) -> Kind {
    if method.starts_with("send") && method != "sendChatAction"
        || method.starts_with("copyMessage")
        || method.starts_with("forwardMessage")
    {
        Kind::Message
    } else if method.starts_with("editMessage") {
        Kind::Edit
    } else if matches!(
        method,
        "restrictChatMember"
            | "banChatMember"
            | "unbanChatMember"
            | "approveChatJoinRequest"
            | "declineChatJoinRequest"
            | "deleteMessage"
            | "deleteMessages"
            | "pinChatMessage"
            | "unpinChatMessage"
            | "promoteChatMember"
    ) {
        Kind::Operation
    } else {
        Kind::Free
    }
}

/// Messages in all chats: 25 a second, 30 at once (Telegram: about 30).
const ALL_RATE: f64 = 25.0;
const ALL_BURST: f64 = 30.0;
/// One group: 18 a minute, 20 at once (Telegram: 20 a minute).
const GROUP_RATE: f64 = 18.0 / 60.0;
const GROUP_BURST: f64 = 20.0;
/// One private chat: one a second, three at once (a menu's screen and hint).
const PRIVATE_RATE: f64 = 1.0;
const PRIVATE_BURST: f64 = 3.0;
/// Administrator actions and deletions (no published limit): 20 a second.
const OPERATION_RATE: f64 = 20.0;
const OPERATION_BURST: f64 = 30.0;
/// Sends put back to wait are given turns at this share of a bucket's rate:
/// the rest stays for menu answers and moderation, so one coming back at
/// its turn finds its token there.
const QUEUE_SHARE: f64 = 0.8;
/// Tokens a class leaves to the classes above it: (all messages, one group,
/// operations).
fn reserve(class: Class) -> (f64, f64, f64) {
    match class {
        Class::Interactive => (0.0, 0.0, 0.0),
        Class::Normal => (5.0, 4.0, 5.0),
        Class::Background => (10.0, 8.0, 10.0),
    }
}

struct Bucket {
    rate: f64,
    burst: f64,
    tokens: f64,
    at: f64,
    /// The slot given to the last send put back to wait: the next one put
    /// back takes the slot after it.
    queued_until: f64,
}
impl Bucket {
    fn new(rate: f64, burst: f64, now: f64) -> Self {
        Self {
            rate,
            burst,
            tokens: burst,
            at: now,
            queued_until: 0.0,
        }
    }
    fn refill(&mut self, now: f64) {
        if now > self.at {
            self.tokens = (self.tokens + (now - self.at) * self.rate).min(self.burst);
            self.at = now;
        }
    }
    /// Seconds until a send leaving `reserve` tokens may go (0: now).
    /// `Turn::New`: one that can wait goes behind those already put back
    /// (even with tokens there: no jumping the queue), in the slot after
    /// the last, so those waiting come back one at a time, at `QUEUE_SHARE`
    /// of the bucket's rate. `Turn::Back` (it waited its turn) and
    /// `Turn::First` (menu answers, moderation) only need their token.
    fn wait(&mut self, now: f64, reserve: f64, turn: Turn) -> f64 {
        self.refill(now);
        let need = 1.0 + reserve.min(self.burst - 1.0);
        let short = (need - self.tokens).max(0.0) / self.rate;
        if turn != Turn::New {
            return short;
        }
        if short == 0.0 && self.queued_until <= now {
            return 0.0;
        }
        let slot = (now + short).max(self.queued_until + 1.0 / (self.rate * QUEUE_SHARE));
        self.queued_until = slot;
        slot - now
    }
}
/// A send's place at a bucket (see `Bucket::wait`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Turn {
    First,
    New,
    Back,
}

struct State {
    all: Bucket,
    operations: Bucket,
    chats: HashMap<i64, Bucket>,
    /// Paused until (seconds): a chat after its 429; key 0, all private
    /// messages after a private chat's 429.
    paused: HashMap<i64, f64>,
}
/// Telegram's limits are each bot's own: one state per bot (its id), so a
/// clone (A3 part 2, 10-06) neither spends this bot's allowance nor is
/// paused by its 429.
static STATE: LazyLock<Mutex<HashMap<i64, State>>> = LazyLock::new(Default::default);

fn with<T>(bot: i64, now: f64, act: impl FnOnce(&mut State) -> T) -> T {
    let mut guard = STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let state = guard.entry(bot).or_insert_with(|| State {
        all: Bucket::new(ALL_RATE, ALL_BURST, now),
        operations: Bucket::new(OPERATION_RATE, OPERATION_BURST, now),
        chats: HashMap::new(),
        paused: HashMap::new(),
    });
    // Idle chats' buckets are full again: forget them.
    if state.chats.len() > 20_000 {
        state
            .chats
            .retain(|_, b| b.tokens < b.burst && now - b.at < 120.0);
    }
    if state.paused.len() > 20_000 {
        state.paused.retain(|_, until| *until > now);
    }
    act(state)
}

/// Whether `bot`'s job's `method` to `chat` may go at `now_ms`: `Ok`, with its
/// tokens taken, or how many milliseconds to wait. `waited`: it was put
/// back before and comes at its turn.
pub fn admit(
    bot: i64,
    chat: i64,
    method: &str,
    class: Class,
    waited: bool,
    now_ms: i64,
) -> Result<(), i64> {
    let kind = kind(method);
    if kind == Kind::Free || !enabled() {
        return Ok(());
    }
    let now = now_ms as f64 / 1000.0;
    let (all_reserve, group_reserve, operation_reserve) = reserve(class);
    // Menu answers and moderation retry as soon as a token is back; the
    // rest wait their turn, once.
    let queue = if class == Class::Interactive {
        Turn::First
    } else if waited {
        Turn::Back
    } else {
        Turn::New
    };
    with(bot, now, |state| {
        let mut wait: f64 = 0.0;
        for key in [
            chat,
            if chat > 0 && kind == Kind::Message {
                0
            } else {
                chat
            },
        ] {
            if let Some(until) = state.paused.get(&key) {
                wait = wait.max(until - now);
            }
        }
        match kind {
            Kind::Operation => {
                wait = wait.max(state.operations.wait(now, operation_reserve, queue));
            }
            Kind::Edit => {
                wait = wait.max(state.all.wait(now, all_reserve, queue));
            }
            Kind::Message => {
                wait = wait.max(state.all.wait(now, all_reserve, queue));
                if chat != 0 {
                    let bucket = state.chats.entry(chat).or_insert_with(|| {
                        if chat < 0 {
                            Bucket::new(GROUP_RATE, GROUP_BURST, now)
                        } else {
                            Bucket::new(PRIVATE_RATE, PRIVATE_BURST, now)
                        }
                    });
                    wait = wait.max(bucket.wait(
                        now,
                        if chat < 0 { group_reserve } else { 0.0 },
                        queue,
                    ));
                }
            }
            Kind::Free => {}
        }
        if wait > 0.0 {
            return Err(((wait * 1000.0).ceil() as i64).max(1));
        }
        match kind {
            Kind::Operation => state.operations.tokens -= 1.0,
            Kind::Edit => state.all.tokens -= 1.0,
            Kind::Message => {
                state.all.tokens -= 1.0;
                if let Some(bucket) = state.chats.get_mut(&chat) {
                    bucket.tokens -= 1.0;
                }
            }
            Kind::Free => {}
        }
        Ok(())
    })
}
/// Telegram answered `bot` 429 for `method` to `chat`: that chat pauses for
/// `retry_after` seconds (all private messages, when a private chat's was
/// refused: that is usually the limit on all messages).
pub fn cooled(bot: i64, chat: i64, method: &str, retry_after: u64, now_ms: i64) {
    if kind(method) == Kind::Free || !enabled() {
        return;
    }
    let now = now_ms as f64 / 1000.0;
    let until = now + retry_after.clamp(1, 3600) as f64;
    with(bot, now, |state| {
        let key = if chat > 0 && kind(method) == Kind::Message {
            0
        } else {
            chat
        };
        let entry = state.paused.entry(key).or_insert(until);
        *entry = entry.max(until);
    });
    tracing::warn!(
        bot,
        chat,
        method,
        retry_after,
        "telegram rate limit; paused"
    );
}
/// A job's class, from what it carries: a welcome or a group ad waits;
/// verification comes next; the rest (menus, answers, moderation,
/// announcements, letting in a member who passed) goes first. The flood
/// queue marks its own sends.
pub fn class_of(effect: &Value) -> Class {
    let body = &effect["body"];
    if let Some(marker) = body.get("_floodgate") {
        return if marker["class"] == "interactive" {
            Class::Interactive
        } else {
            Class::Normal
        };
    }
    // 廣播 (10-19): a notice to the bot's users waits behind everything
    // else too.
    if body.get("_group_ad").is_some()
        || body.get("_broadcast").is_some()
        || body["_after_send"]["welcome"] == true
    {
        return Class::Background;
    }
    // Letting in a member who passed (unmuting, approving) is not held up
    // behind a flood's mutes: few pass at a time, and they are waiting.
    if let Some(verification) = body.get("_verification") {
        return if verification["state"] == "passed" {
            Class::Interactive
        } else {
            Class::Normal
        };
    }
    Class::Interactive
}
/// A job's place in the job runner's claim order (0 first; `jobs.priority`):
/// a send goes by its class, so a backlog of verification or welcome sends
/// never holds up a menu answer; other work sits in between.
pub fn priority(kind: &str, body: &Value) -> i64 {
    match kind {
        "telegram" => match class_of(body) {
            Class::Interactive => 0,
            Class::Normal => 1,
            Class::Background => 2,
        },
        "delivery_finish" => 0,
        _ => 1,
    }
}
/// Forget all state (tests: each starts from full buckets).
pub fn reset() {
    STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const BOT: i64 = 99;

    /// The pacer is one per process: its tests take turns.
    static TURN: Mutex<()> = Mutex::new(());

    #[test]
    fn a_group_gets_twenty_then_waits_and_leaves_room_for_clicks() {
        let _turn = TURN.lock().unwrap_or_else(|p| p.into_inner());
        enable();
        reset();
        let chat = -1009;
        let at = 1_000_000;
        for n in 0..16 {
            assert!(
                admit(BOT, chat, "sendMessage", Class::Normal, false, at).is_ok(),
                "{n}"
            );
        }
        // Verification leaves its last four to the rest.
        let wait = admit(BOT, chat, "sendMessage", Class::Normal, false, at).unwrap_err();
        assert!(wait > 0);
        assert!(admit(BOT, chat, "sendMessage", Class::Interactive, false, at).is_ok());
        // Deletions are not messages.
        assert!(admit(BOT, chat, "deleteMessage", Class::Normal, false, at).is_ok());
        // A minute later the group has its 18 back.
        assert!(admit(BOT, chat, "sendMessage", Class::Normal, false, at + 60_000).is_ok());
        reset();
    }
    #[test]
    fn a_429_pauses_the_chat_and_private_ones_pause_all_private_messages() {
        let _turn = TURN.lock().unwrap_or_else(|p| p.into_inner());
        enable();
        reset();
        let at = 2_000_000;
        cooled(BOT, -1010, "sendMessage", 30, at);
        assert!(
            admit(
                BOT,
                -1010,
                "sendMessage",
                Class::Interactive,
                false,
                at + 1000
            )
            .is_err()
        );
        // Another bot (a clone) in the same group is not paused by it.
        assert!(
            admit(
                BOT + 1,
                -1010,
                "sendMessage",
                Class::Interactive,
                false,
                at + 1000
            )
            .is_ok()
        );
        assert!(
            admit(
                BOT,
                -1011,
                "sendMessage",
                Class::Interactive,
                false,
                at + 1000
            )
            .is_ok()
        );
        cooled(BOT, 42, "sendMessage", 5, at);
        assert!(admit(BOT, 43, "sendMessage", Class::Interactive, false, at + 1000).is_err());
        assert!(admit(BOT, 43, "sendMessage", Class::Interactive, false, at + 5000).is_ok());
        reset();
    }
    #[test]
    fn sends_put_back_come_due_spread_out_and_leave_room_for_moderation() {
        let _turn = TURN.lock().unwrap_or_else(|p| p.into_inner());
        enable();
        reset();
        let at = 3_000_000;
        // A flood's mutes, all at once: 25 go (30, less 5 kept for
        // moderation), the rest get turns a sixteenth of a second apart
        // (four fifths of 20 a second).
        let waits: Vec<i64> = (0..125)
            .filter_map(|_| admit(BOT, -1012, "restrictChatMember", Class::Normal, false, at).err())
            .collect();
        assert_eq!(waits.len(), 100);
        assert!(waits.windows(2).all(|w| w[1] > w[0]), "{waits:?}");
        assert!((60..=65).contains(&(waits[1] - waits[0])), "{waits:?}");
        assert!((6_200..=6_300).contains(&waits[99]), "{}", waits[99]);
        // One coming back at its turn goes.
        let back = at + waits[0] + 50;
        assert!(admit(BOT, -1012, "restrictChatMember", Class::Normal, true, back).is_ok());
        // A new one meanwhile goes behind those waiting, tokens or not.
        let behind =
            admit(BOT, -1012, "restrictChatMember", Class::Normal, false, back).unwrap_err();
        assert!(behind > waits[99] - waits[0] - 50, "{behind}");
        // Moderation goes at once all along, in any group.
        assert!(admit(BOT, -1013, "deleteMessage", Class::Interactive, false, back).is_ok());
        assert!(admit(BOT, -1013, "banChatMember", Class::Interactive, false, back).is_ok());
        reset();
    }
    #[test]
    fn classes_come_from_what_a_job_carries() {
        let welcome =
            json!({"method":"sendMessage","body":{"chat_id":-1,"_after_send":{"welcome":true}}});
        let verify = json!({"method":"sendMessage","body":{"chat_id":-1,"_verification":{}}});
        let menu = json!({"method":"editMessageText","body":{"chat_id":5}});
        let first = json!({"method":"sendMessage","body":{"chat_id":5,"_floodgate":{"class":"interactive"}}});
        assert_eq!(class_of(&welcome), Class::Background);
        assert_eq!(class_of(&verify), Class::Normal);
        let passed = json!({"method":"restrictChatMember","body":{"chat_id":-1,"_verification":{"state":"passed"}}});
        assert_eq!(class_of(&passed), Class::Interactive);
        assert_eq!(class_of(&menu), Class::Interactive);
        assert_eq!(class_of(&first), Class::Interactive);
    }
}
