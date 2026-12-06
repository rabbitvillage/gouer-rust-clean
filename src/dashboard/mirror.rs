//! 通知抽屜 (網頁後台, 10-20 私訊同步; 10-21 原生改版): what the bot sends into
//! someone's private chat in Telegram while they are on the page (an answer
//! that comes later, a lottery's notice, a sign-in link) is also kept for the
//! page's notification drawer, as plain words, newest first, at most
//! [`KEPT`] for each person. Telegram gets every message as always; the
//! drawer only follows it (an edit changes the words kept, a removal takes the
//! notice away). Kept in memory: a restart empties it.
use crate::bot::api::{ApiError, BotApi};
use async_trait::async_trait;
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

/// How long after their last request someone counts as on the page.
pub const ACTIVE_SECONDS: i64 = 600;
/// Notices kept for each person, and the longest words one keeps.
pub const KEPT: usize = 50;
pub const TEXT_MAX: usize = 300;

/// One message the bot sent into the person's private chat.
#[derive(Clone, Debug, Serialize)]
pub struct Notice {
    pub id: String,
    /// Seconds since the epoch it was sent at.
    pub at: i64,
    /// Its words (or caption) as plain text, cut to [`TEXT_MAX`] characters.
    pub text: String,
    /// `text`, `photo`, `video`, `animation`, `document`, `audio`, `voice`,
    /// `sticker`, `video_note`, `album` or `other`.
    pub kind: &'static str,
    #[serde(skip)]
    seq: u64,
    /// Telegram's number for it, for its edits and its removal.
    #[serde(skip)]
    telegram: i64,
}
#[derive(Default)]
struct Inbox {
    items: VecDeque<Notice>,
    /// Notices up to this one were seen.
    read: u64,
    /// When this person was last on the page.
    seen: i64,
}

static ACTIVE: LazyLock<Mutex<HashMap<i64, i64>>> = LazyLock::new(Default::default);
static INBOX: LazyLock<Mutex<HashMap<i64, Inbox>>> = LazyLock::new(Default::default);
static QUIET: LazyLock<Mutex<HashMap<i64, usize>>> = LazyLock::new(Default::default);
static SEQ: AtomicU64 = AtomicU64::new(1);

/// `user` is on the page now.
pub fn touch(user: i64, at: i64) {
    {
        let mut active = ACTIVE.lock().unwrap_or_else(|p| p.into_inner());
        if active.len() > 1024 {
            active.retain(|_, until| *until > at);
        }
        active.insert(user, at + ACTIVE_SECONDS);
    }
    let mut inbox = INBOX.lock().unwrap_or_else(|p| p.into_inner());
    if inbox.len() > 1024 {
        inbox.retain(|_, kept| at - kept.seen < 86_400);
    }
    inbox.entry(user).or_default().seen = at;
}
/// `user` left the page (signed out): nothing is kept for them any more.
pub fn leave(user: i64) {
    ACTIVE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&user);
    INBOX
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&user);
}
fn active(user: i64, at: i64) -> bool {
    ACTIVE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&user)
        .is_some_and(|until| *until > at)
}
/// `user`'s notices, newest first, and how many they have not seen.
pub fn notices(user: i64) -> (Vec<Notice>, usize) {
    let inbox = INBOX.lock().unwrap_or_else(|p| p.into_inner());
    let Some(kept) = inbox.get(&user) else {
        return (vec![], 0);
    };
    let unread = kept.items.iter().filter(|n| n.seq > kept.read).count();
    (kept.items.iter().rev().cloned().collect(), unread)
}
/// `user` has seen every notice they have.
pub fn read(user: i64) {
    let mut inbox = INBOX.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(kept) = inbox.get_mut(&user) {
        kept.read = kept.items.back().map_or(kept.read, |n| n.seq);
    }
}
/// While held, what reaches `user`'s private chat is not kept: the page's
/// own file sent there for its number (`media::send_as`) is no notice.
pub struct Quiet(i64);
pub fn quiet(user: i64) -> Quiet {
    *QUIET
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .entry(user)
        .or_default() += 1;
    Quiet(user)
}
impl Drop for Quiet {
    fn drop(&mut self) {
        let mut quiet = QUIET.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(count) = quiet.get_mut(&self.0) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                quiet.remove(&self.0);
            }
        }
    }
}
fn quieted(user: i64) -> bool {
    QUIET
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains_key(&user)
}

/// What a send shows, by its method.
pub fn kind_of(method: &str) -> Option<&'static str> {
    Some(match method {
        "sendMessage" => "text",
        "sendPhoto" => "photo",
        "sendVideo" => "video",
        "sendAnimation" => "animation",
        "sendDocument" => "document",
        "sendAudio" => "audio",
        "sendVoice" => "voice",
        "sendSticker" => "sticker",
        "sendVideoNote" => "video_note",
        "sendMediaGroup" => "album",
        "sendDice" | "sendInvoice" | "sendLocation" | "sendContact" | "sendPoll" | "sendVenue"
        | "copyMessage" | "forwardMessage" => "other",
        _ => return None,
    })
}
/// The requests that change or remove a message already sent.
const EDITS: [&str; 4] = [
    "editMessageText",
    "editMessageCaption",
    "deleteMessage",
    "deleteMessages",
];
/// The private chat a request puts or changes a message in, when its person
/// is on the page.
fn watched(method: &str, body: &Value, at: i64) -> Option<i64> {
    if kind_of(method).is_none() && !EDITS.contains(&method) {
        return None;
    }
    body["chat_id"]
        .as_i64()
        .filter(|chat| *chat > 0 && active(*chat, at) && !quieted(*chat))
}
/// A message's words as plain text: the bot's HTML tags taken out, its
/// escapes read, at most [`TEXT_MAX`] characters.
pub fn plain(text: &str, html: bool) -> String {
    let mut out = String::with_capacity(text.len());
    if html {
        let mut in_tag = false;
        for c in text.chars() {
            match c {
                '<' => in_tag = true,
                '>' if in_tag => in_tag = false,
                _ if !in_tag => out.push(c),
                _ => {}
            }
        }
        out = out
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&amp;", "&");
    } else {
        out.push_str(text);
    }
    let out = out.trim();
    if out.chars().count() > TEXT_MAX {
        let mut cut: String = out.chars().take(TEXT_MAX).collect();
        cut.push('…');
        cut
    } else {
        out.to_owned()
    }
}
/// A request's words (a message's text, a caption, an album's first one).
fn words(method: &str, body: &Value) -> String {
    let html = |b: &Value| b["parse_mode"] == "HTML";
    if method == "sendMediaGroup" {
        let first = &body["media"][0];
        return plain(first["caption"].as_str().unwrap_or(""), html(first));
    }
    let field = if matches!(method, "sendMessage" | "editMessageText") {
        "text"
    } else {
        "caption"
    };
    plain(body[field].as_str().unwrap_or(""), html(body))
}
fn record(user: i64, method: &str, body: &Value, answer: &Value, at: i64) {
    let mut inbox = INBOX.lock().unwrap_or_else(|p| p.into_inner());
    let kept = inbox.entry(user).or_default();
    if let Some(kind) = kind_of(method) {
        let first = if answer.is_array() {
            &answer[0]
        } else {
            answer
        };
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        kept.items.push_back(Notice {
            id: format!("n{seq}"),
            at,
            text: words(method, body),
            kind,
            seq,
            telegram: first["message_id"].as_i64().unwrap_or(0),
        });
        while kept.items.len() > KEPT {
            kept.items.pop_front();
        }
        return;
    }
    match method {
        "deleteMessage" => {
            let gone = body["message_id"].as_i64();
            kept.items
                .retain(|n| Some(n.telegram) != gone || n.telegram == 0);
        }
        "deleteMessages" => {
            let gone: Vec<i64> = body["message_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
                .collect();
            kept.items
                .retain(|n| n.telegram == 0 || !gone.contains(&n.telegram));
        }
        _ => {
            let target = body["message_id"].as_i64();
            let text = words(method, body);
            if let Some(notice) = kept
                .items
                .iter_mut()
                .find(|n| n.telegram != 0 && Some(n.telegram) == target)
            {
                notice.text = text;
            }
        }
    }
}

/// The platform as the deployment's own bot uses it while the page is on:
/// whatever reaches a private chat whose person is on the page is also kept
/// for their notification drawer.
pub struct MirrorApi {
    inner: Arc<dyn BotApi>,
}
impl MirrorApi {
    pub fn new(inner: Arc<dyn BotApi>) -> Self {
        Self { inner }
    }
}
#[async_trait]
impl BotApi for MirrorApi {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        let at = crate::db::now();
        let Some(user) = watched(method, &body, at) else {
            return self.inner.call(method, body).await;
        };
        let result = self.inner.call(method, body.clone()).await;
        if let Ok(answer) = &result {
            record(user, method, &body, answer, at);
        }
        result
    }
    /// Only a call it would not mirror passes the platform's words on.
    async fn call_said(&self, method: &str, body: Value) -> Result<Value, crate::bot::api::Said> {
        if watched(method, &body, crate::db::now()).is_some() {
            return self.call(method, body).await.map_err(|error| (error, None));
        }
        self.inner.call_said(method, body).await
    }
    async fn download(&self, file_id: &str, max_size: usize) -> Result<Vec<u8>, ApiError> {
        self.inner.download(file_id, max_size).await
    }
    async fn message_exists(&self, chat: i64, message: i64) -> Option<bool> {
        self.inner.message_exists(chat, message).await
    }
    async fn upload(
        &self,
        method: &str,
        field: &str,
        bytes: Vec<u8>,
        filename: &str,
        body: Value,
    ) -> Result<Value, ApiError> {
        let at = crate::db::now();
        let Some(user) = watched(method, &body, at) else {
            return self
                .inner
                .upload(method, field, bytes, filename, body)
                .await;
        };
        let result = self
            .inner
            .upload(method, field, bytes, filename, body.clone())
            .await;
        if let Ok(answer) = &result {
            record(user, method, &body, answer, at);
        }
        result
    }
}
