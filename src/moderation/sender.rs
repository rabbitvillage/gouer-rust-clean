//! Who sent a message (09-28, 處置修正): a member, a channel identity (a
//! member posting as their channel, or the linked channel's automatic
//! forward), the group's anonymous administrators, or a Telegram service
//! account. Anonymous administrators post as the group itself; their `from`
//! is the shared GroupAnonymousBot, so it names nobody. Channel identities
//! are left to the group's people: no reply word or command acts on them
//! and the whitelist takes none (09-28 使用者逐項核對: one channel identity
//! may be several people).
use crate::{
    bot::engine::Engine,
    model::{Message, User},
};
use serde_json::Value;

/// The platform's account behind channel posts forwarded into a group.
pub const TELEGRAM: i64 = 777_000;
/// The shared `from` of every anonymous administrator (GroupAnonymousBot).
pub const ANONYMOUS_ADMIN: i64 = 1_087_968_824;
/// The shared `from` of every channel identity (Channel_Bot).
pub const CHANNEL_BOT: i64 = 136_817_688;
/// Accounts that are not members: the platform's forwards, anonymous admins,
/// channel posts.
pub const SERVICE_ACCOUNTS: [i64; 3] = [TELEGRAM, ANONYMOUS_ADMIN, CHANNEL_BOT];

#[derive(Clone, Debug)]
pub enum Sender {
    User(User),
    /// A channel identity: moderation leaves it alone, without a word.
    Channel,
    /// One of the group's anonymous administrators: nobody in particular.
    Anonymous,
    /// A platform account without a channel behind it (777000 and the like).
    Service,
}

/// The sender of `message`, `None` when it names none.
pub fn of(message: &Message) -> Option<Sender> {
    if let Some(chat) = message.extra.get("sender_chat")
        && let Some(id) = chat["id"].as_i64()
    {
        return Some(if id == message.chat.id {
            Sender::Anonymous
        } else {
            Sender::Channel
        });
    }
    let user = message.from.as_ref()?;
    if SERVICE_ACCOUNTS.contains(&user.id) {
        Some(Sender::Service)
    } else {
        Some(Sender::User(user.clone()))
    }
}
/// A member named by a mention (`警告 @someone`): Channel_Bot stands for the
/// channel identities, the other shared accounts for nobody in particular.
pub fn named(user: User) -> Sender {
    match user.id {
        CHANNEL_BOT => Sender::Channel,
        ANONYMOUS_ADMIN => Sender::Anonymous,
        TELEGRAM => Sender::Service,
        _ => Sender::User(user),
    }
}
/// An anonymous administrator's message: in a group, sent as the group itself.
pub fn anonymous_admin(message: &Message) -> bool {
    message.chat.is_group()
        && message
            .extra
            .get("sender_chat")
            .and_then(|chat| chat["id"].as_i64())
            == Some(message.chat.id)
}
/// Whether `message`'s sender carries Telegram's own title: the tag on the
/// message (Bot API 9.5 `sender_tag`: a member's tag or an administrator's
/// custom title), an anonymous administrator's signature, or the title on
/// their member record while it is cached. Never a platform call. 色情檢測
/// spares its holder the look (10-03), AI 審核 the review (10-05), each
/// where the group says so.
pub fn titled(engine: &Engine, message: &Message, at: i64) -> bool {
    let known = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .is_some_and(|title| !title.trim().is_empty())
    };
    if known(message.extra.get("sender_tag")) {
        return true;
    }
    if anonymous_admin(message) {
        return known(message.extra.get("author_signature"));
    }
    message
        .from
        .as_ref()
        .and_then(|user| engine.lookups.member(message.chat.id, user.id, at))
        .is_some_and(|member| known(member.get("custom_title")) || known(member.get("tag")))
}
/// What the cleanup whitelist holds for this sender: a member's id; nothing
/// for a channel identity or an identity shared by many (anonymous
/// administrators, service accounts), which no entry can exempt.
pub fn whitelist_key(message: &Message) -> Option<i64> {
    match of(message)? {
        Sender::User(user) => Some(user.id),
        Sender::Channel | Sender::Anonymous | Sender::Service => None,
    }
}
/// The linked channel's post, forwarded into its discussion group by Telegram.
pub fn automatic_forward(message: &Message) -> bool {
    message.extra.get("is_automatic_forward") == Some(&serde_json::Value::Bool(true))
}
/// Whether the cleanup whitelist exempts `message`: its member is listed.
/// Before 09-28 replying 加白 to the linked channel's automatic forward
/// listed its `from`, Telegram's 777000; such an entry still exempts those
/// forwards, and nothing else.
pub fn whitelisted(message: &Message, whitelist: &[i64]) -> bool {
    whitelist_key(message).is_some_and(|key| whitelist.contains(&key))
        || (automatic_forward(message) && whitelist.contains(&TELEGRAM))
}
/// A channel's id (`-100…`), as opposed to a basic group's or a member's.
pub fn is_channel_id(id: i64) -> bool {
    id <= -1_000_000_000_000
}
