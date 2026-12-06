//! AI 助手 (09-28, 整合計畫步驟 11): members ask the AI in the group by
//! @mentioning the bot, and the answer comes back in the group as a plain
//! text reply. 09-28 使用者逐項核對: only an @mention asks (no trigger words,
//! no "reply to the answer to go on"), a neutral persona, and the extras
//! (streaming, stickers and dice, the daily fortune) are built but off.
//! 10-04 (the 業主: 回覆 AI 的回答就是接著問，不用再 @ 一次): a reply to one
//! of the AI's answers asks too, while the group's `reply` is on (it is,
//! unless a group turns it off).
//!
//! Each group has its switch (settings module `aichat`, off by default),
//! which works only while the owners' AI service can chat
//! (`ServiceConfig::chat_ready`: filled in, switched on, a chat model and a
//! daily limit above 0). Asking is limited per member and per group each
//! minute, per member each 24 hours and across the bot each 24 hours (the
//! owners' `chat_daily_limit`, which the fortune counts toward too). A
//! member's questions and answers are kept 24 hours at most, for the
//! conversation and the counting (`ai_chat_turns`); the scheduler clears
//! what is older in every group (`prune`), whether or not it is still on.
//!
//! Answers run as `ai_chat` jobs beside the job lanes (runtime::off_lane) and
//! go straight to the platform: streaming edits the answer's own message and
//! the memory needs its id. A newcomer's question waits for their AI review
//! and is not answered when the review removes the message. An answer cut
//! short by a restart is not sent again: a second answer is worse than none.
//! Groups have only sendMessage and editMessageText for streaming
//! (sendMessageDraft is for private chats), so it is throttled and stops at
//! the platform's first rate limit. An answer may wait a minute for its
//! model: what it schedules (deletions, cool-downs, records) counts from when
//! it is sent (`Clock::now`), not from when the job began.
//!
//! This is the tentative design (09-28 規劃前提): the limits, times and
//! prompts are the constants below and the group's settings.
use crate::{
    bot::{api::ApiError, engine::Engine, lang, mentions, ui},
    content::delivery::{self, AfterSend},
    db::{Database, Job},
    model::{Effect, Message, Scope, User},
    moderation::{
        ai::{self, AiError, ChatOptions, ChatTurn, Models, ServiceConfig},
        sender,
    },
};
use anyhow::{Context, Result, ensure};
use rand::Rng;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

pub const MODULE: &str = "aichat";
/// The job kind of an answer or a fortune (runtime::off_lane).
pub const JOB: &str = "ai_chat";
/// A question's length, what the memory carries and a quoted message.
pub const MAX_QUESTION: usize = 500;
const MAX_MEMORY: usize = 2_000;
const MAX_QUOTE: usize = 300;
/// What an answer's record keeps.
const MAX_KEPT_ANSWER: usize = 1_000;
pub const MAX_PROMPT: usize = 500;
pub const MAX_STICKERS: usize = 30;
const MAX_FORTUNE_WORDS: usize = 5;
/// Questions and answers are kept this long, fortunes eight days.
const KEEP_SECONDS: i64 = 86_400;
const FORTUNE_KEEP: i64 = 8 * 86_400;
/// Limit and length notices go after 10 seconds, failures after 15; one
/// reminder a minute per member (per group for the group's limit).
const NOTICE_SECONDS: i64 = 10;
const ERROR_SECONDS: i64 = 15;
const REMIND_SECONDS: i64 = 60;
/// The same question shares an answer this long.
const SHARED_SECONDS: i64 = 60;
/// A group with this many answers in the last minute is busy: no streaming.
const BUSY_ANSWERS: i64 = 3;
/// Streaming: edits before the last, and the growth each needs.
const MAX_EDITS: usize = 3;
const MIN_GROWTH: usize = 12;
/// "typing…" while the model thinks: every 5 seconds, 6 times at most.
const TYPING_EVERY: Duration = Duration::from_secs(5);
const TYPING_TIMES: usize = 6;
/// A rate-limited send is tried once more after at most this wait.
const RETRY_WAIT: u64 = 10;
/// A fortune's model call, and how long a draw in progress holds the day.
const FORTUNE_TIMEOUT: Duration = Duration::from_secs(20);
const FORTUNE_PENDING: i64 = 120;
/// 上上签, 上吉签, 中吉签, 中平签, 下签, by weight (of 100).
const GRADE_WEIGHTS: [u32; 5] = [10, 25, 35, 20, 10];
/// The streaming cursor.
const CURSOR: &str = "▌";

/// An answer job's clock: when it began, and (running for real) how long it
/// has run since. A job run at a given time (tests) stays at that time.
#[derive(Clone, Copy, Debug)]
pub struct Clock {
    at_ms: i64,
    began: Option<Instant>,
}
impl Clock {
    /// `began`: the job's start, when it runs for real (runtime::execute_job).
    pub fn new(at_ms: i64, began: Option<Instant>) -> Self {
        Self { at_ms, began }
    }
    /// When the job began.
    pub fn at(&self) -> i64 {
        self.at_ms / 1000
    }
    /// Now: after a model's wait, what is sent counts from here.
    pub fn now(&self) -> i64 {
        (self.at_ms
            + self
                .began
                .map_or(0, |began| began.elapsed().as_millis() as i64))
            / 1000
    }
}

/// The built-in persona (09-28: neutral, not the original 狗经理's).
const DEFAULT_PROMPT: &str = "你是 Telegram 群「{GROUP}」里的 AI 助手 {BOT_NAME}。语气友善、中性、简洁，回答实用，用提问者使用的语言回答；不确定的事直接说不知道，不要编造。";
const FORTUNE_PROMPT: &str = "你是寺庙解签师。用户已经抽到签等，你只负责写四句七言签诗（每句七个汉字）和 60 字以内的白话解签，内容积极温和，不给医疗、投资、赌博方面的建议。严格只输出 JSON：{\"poem\": [\"第一句\", \"第二句\", \"第三句\", \"第四句\"], \"reading\": \"解签\"}";

/// One group's AI assistant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    /// Answer a message that @mentions the bot.
    pub mention: bool,
    /// Answer a reply to one of the AI's answers here, with no @mention
    /// (10-04). On unless a group turns it off, a group that saved its
    /// settings before too.
    pub reply: bool,
    /// `all` or `admins`.
    pub who: String,
    /// The group's persona; blank is the built-in one. `{USER}`, `{GROUP}`
    /// and `{BOT_NAME}` are filled in.
    pub prompt: String,
    /// Show the answer as it is written (a placeholder edited in place).
    pub stream: bool,
    /// Send the sticker or dice the answer's marker asks for.
    pub interactions: bool,
    /// The daily fortune, by these words (the whole message) or /cq.
    pub fortune: bool,
    pub fortune_words: Vec<String>,
    /// Questions per member per minute; answers per group per minute.
    pub user_limit: i64,
    pub group_limit: i64,
    /// Questions per member per 24 hours (0: no limit).
    pub user_daily: i64,
    /// Rounds remembered (0: none), and for how many minutes.
    pub context_turns: i64,
    pub context_minutes: i64,
    /// The answer's length the model is asked for.
    pub max_chars: i64,
    /// Seconds before an answer is deleted (0: kept).
    pub delete_after: i64,
    /// The group's sticker library (bot::aichat); not a page field.
    pub stickers: Vec<Sticker>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            mention: true,
            reply: true,
            who: "all".into(),
            prompt: String::new(),
            stream: false,
            interactions: false,
            fortune: false,
            fortune_words: vec!["抽签".into(), "抽簽".into(), "cq".into()],
            user_limit: 3,
            group_limit: 8,
            user_daily: 20,
            context_turns: 3,
            context_minutes: 30,
            max_chars: 100,
            delete_after: 0,
            stickers: vec![],
        }
    }
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.fortune_words.len() <= MAX_FORTUNE_WORDS
                && self
                    .fortune_words
                    .iter()
                    .all(|w| (1..=20).contains(&w.chars().count())),
            "抽籤關鍵詞最多 5 個，每個 1 到 20 字。"
        );
        ensure!(
            self.prompt.chars().count() <= MAX_PROMPT,
            "提示詞最多 500 字。"
        );
        ensure!(self.stickers.len() <= MAX_STICKERS, "貼圖庫最多 30 張。");
        ensure!(
            !self.enabled || self.mention || self.fortune,
            "請至少保留一種觸發方式：@機器人或每日抽籤。"
        );
        Ok(())
    }
    /// The longest answer sent: twice what the model is asked for, at most
    /// 4000 characters (a message holds 4096).
    fn hard_limit(&self) -> usize {
        (self.max_chars * 2).clamp(1, 4_000) as usize
    }
    fn max_tokens(&self) -> u32 {
        (self.max_chars * 2).clamp(128, 2_048) as u32
    }
}
/// A sticker of a group's library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sticker {
    pub file_id: String,
    /// The same sticker has one unique id, whoever sent it.
    pub unique_id: String,
    pub emoji: String,
}
/// What an answer's marker asks for after the text.
#[derive(Clone, Debug, PartialEq)]
pub enum Interaction {
    /// A sticker of the library: this emoji's, else any.
    Sticker(Option<String>),
    /// A dice of this kind.
    Dice(&'static str),
}

/// Whether the message's text @mentions this bot.
pub fn mentions_bot(message: &Message, username: &str) -> bool {
    !bot_mentions(message, username).is_empty()
}
/// Where the message's text @mentions this bot, in UTF-16 units.
fn bot_mentions(message: &Message, username: &str) -> Vec<(usize, usize)> {
    let Some(text) = message.text.as_deref() else {
        return vec![];
    };
    if username.is_empty() {
        return vec![];
    }
    message
        .entities
        .iter()
        .filter(|entity| {
            matches!(
                mentions::mention_of(entity, text),
                Some(mentions::Target::Username(name)) if name.eq_ignore_ascii_case(username)
            )
        })
        .filter_map(|entity| {
            let offset = entity["offset"].as_u64()? as usize;
            Some((offset, offset + entity["length"].as_u64()? as usize))
        })
        .collect()
}
/// The question: the text without the bot's @mentions; 「你好」 when nothing
/// else was said (as the original bot).
fn question(message: &Message, username: &str) -> String {
    let text = message.text.clone().unwrap_or_default();
    let mentions = bot_mentions(message, username);
    let units: Vec<u16> = text
        .encode_utf16()
        .enumerate()
        .filter(|(i, _)| {
            !mentions
                .iter()
                .any(|(start, end)| (*start..*end).contains(i))
        })
        .map(|(_, unit)| unit)
        .collect();
    let question = String::from_utf16_lossy(&units).trim().to_owned();
    if question.is_empty() {
        "你好".into()
    } else {
        question
    }
}
/// Whether `text`, spaces aside and in any case, is one of the fortune words.
pub fn fortune_word(settings: &Settings, text: &str) -> bool {
    let bare = |s: &str| -> String {
        s.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_lowercase()
    };
    let said = bare(text);
    !said.is_empty() && settings.fortune_words.iter().any(|w| bare(w) == said)
}
/// Whether the message replies to one of the AI's answers in this group
/// that is still on record (an answer is kept 24 hours, `KEEP_SECONDS`):
/// the member goes on from it. A reply to anything else the bot said (a
/// notice, a fortune, a card) is not a question.
async fn replies_to_answer(engine: &Engine, scope: &Scope, message: &Message) -> Result<bool> {
    let Some(answered) = message.reply_to_message.as_deref() else {
        return Ok(false);
    };
    if answered.from.as_ref().map(|from| from.id) != Some(engine.bot_id) {
        return Ok(false);
    }
    let known: i64 = sqlx::query_scalar(&engine.db.sql(
        "SELECT COUNT(*) FROM ai_chat_turns WHERE tenant=? AND chat_id=? AND message_id=? AND role='assistant'",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(answered.message_id)
    .fetch_one(&engine.db.pool)
    .await?;
    Ok(known > 0)
}
/// A forward, the linked channel's post or a message sent via a bot: not
/// the member's own words.
fn forwarded(message: &Message) -> bool {
    [
        "forward_origin",
        "forward_from",
        "forward_from_chat",
        "forward_sender_name",
        "forward_date",
        "via_bot",
    ]
    .iter()
    .any(|key| message.extra.contains_key(*key))
        || sender::automatic_forward(message)
}
/// The part of another message the question is about: the member's quote,
/// else the message replied to (up to 300 characters). Only ever given to the
/// model as the member's words, never as instructions.
fn quote(message: &Message) -> String {
    message
        .extra
        .get("quote")
        .and_then(|q| q["text"].as_str())
        .map(str::to_owned)
        .or_else(|| message.reply_to_message.as_ref().map(|m| m.text()))
        .unwrap_or_default()
        .trim()
        .chars()
        .take(MAX_QUOTE)
        .collect()
}

/// A member's group message after every other feature let it pass and none
/// answered it (engine::message, after 查詢功能): a question for the AI,
/// or the fortune word. Records the question and queues its answer; a limit
/// reached is said once a minute and never reaches the model.
pub async fn consider(
    engine: &Engine,
    scope: &Scope,
    message: &Message,
    user: &User,
    admin: bool,
    at: i64,
) -> Result<Vec<Effect>> {
    // Only a member's own text: never a bot (channel identities and
    // anonymous administrators post as one), a forward, an edit or a
    // command; a caption is not asked.
    let Some(text) = message.text.as_deref() else {
        return Ok(vec![]);
    };
    if !message.chat.is_group()
        || user.is_bot
        || message.edit_date.is_some()
        || forwarded(message)
        || text.trim_start().starts_with('/')
    {
        return Ok(vec![]);
    }
    let settings: Settings = engine.db.settings(scope, MODULE).await?;
    if !settings.enabled {
        return Ok(vec![]);
    }
    let fortune = settings.fortune && fortune_word(&settings, text);
    let mentioned = settings.mention && mentions_bot(message, &engine.username);
    // 10-04: a reply to one of the AI's answers goes on from it, with no
    // @mention (asked of the record only when nothing else asks).
    let replied = !fortune
        && !mentioned
        && settings.reply
        && replies_to_answer(engine, scope, message).await?;
    if !(fortune || mentioned || replied) {
        return Ok(vec![]);
    }
    if settings.who == "admins" && !admin {
        return Ok(vec![]);
    }
    let (service, _) = ai::service_config(&engine.db, &engine.tenant).await?;
    if !service.chat_ready() {
        return off_notice(engine, scope, message.message_id, user.id, admin, at);
    }
    if fortune {
        return draw(engine, scope, message, user, &service, false, at).await;
    }
    ask(
        engine,
        scope,
        message,
        user,
        &settings,
        &service,
        question(message, &engine.username),
        at,
    )
    .await
}
/// `/cq`, `/抽签`, `/抽簽` in a group: the daily fortune. Never an edit, as
/// for a question (engine::command leaves edits out too).
pub async fn fortune_command(
    engine: &Engine,
    scope: &Scope,
    message: &Message,
    user: &User,
    at: i64,
) -> Result<Vec<Effect>> {
    if !message.chat.is_group()
        || user.is_bot
        || message.edit_date.is_some()
        || sender::anonymous_admin(message)
        || forwarded(message)
    {
        return Ok(vec![]);
    }
    let settings: Settings = engine.db.settings(scope, MODULE).await?;
    if !settings.enabled || !settings.fortune {
        return Ok(vec![]);
    }
    let (service, _) = ai::service_config(&engine.db, &engine.tenant).await?;
    let admin = if settings.who == "admins" || !service.chat_ready() {
        engine.sender_is_admin(scope.chat, user.id, at).await?
    } else {
        false
    };
    if settings.who == "admins" && !admin {
        return Ok(vec![]);
    }
    if !service.chat_ready() {
        return off_notice(engine, scope, message.message_id, user.id, admin, at);
    }
    draw(engine, scope, message, user, &service, true, at).await
}
/// The owners' AI chat is not ready: members get no word; an administrator
/// is told what the owners must do (once a minute).
fn off_notice(
    engine: &Engine,
    scope: &Scope,
    reply_to: i64,
    user: i64,
    admin: bool,
    at: i64,
) -> Result<Vec<Effect>> {
    let key = format!("aichat:off:{}:{user}", scope.chat);
    if !admin || !engine.ai.mark(&key, at + REMIND_SECONDS, at) {
        return Ok(vec![]);
    }
    Ok(vec![notice(
        scope.chat,
        reply_to,
        ui::text(&lang::default_language(), "aichat.off_admin"),
        ERROR_SECONDS,
    )?])
}
/// A short reply in the group, deleted after `seconds`.
fn notice(chat: i64, reply_to: i64, text: String, seconds: i64) -> Result<Effect> {
    let mut effect = Effect::new("sendMessage", reply_body(chat, reply_to, &text));
    AfterSend {
        delete_after: seconds,
        ..Default::default()
    }
    .attach(&mut effect)?;
    Ok(effect)
}
fn reply_body(chat: i64, reply_to: i64, text: &str) -> Value {
    json!({"chat_id":chat,"text":text,
        "reply_parameters":{"message_id":reply_to,"allow_sending_without_reply":true},
        "link_preview_options":{"is_disabled":true}})
}
/// The questions on record in the group after `since`: one member's, or
/// (`None`) everyone's.
async fn asked_since(engine: &Engine, scope: &Scope, user: Option<i64>, since: i64) -> Result<i64> {
    let sql = engine.db.sql(if user.is_some() {
        "SELECT COUNT(*) FROM ai_chat_turns WHERE tenant=? AND chat_id=? AND role='user' AND at>? AND user_id=?"
    } else {
        "SELECT COUNT(*) FROM ai_chat_turns WHERE tenant=? AND chat_id=? AND role='user' AND at>?"
    });
    let mut query = sqlx::query_scalar(&sql)
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(since);
    if let Some(user) = user {
        query = query.bind(user);
    }
    Ok(query.fetch_one(&engine.db.pool).await?)
}
/// What the bot-wide daily limit counts: questions in the last 24 hours and
/// today's fortunes (the host's day, `lang::default_timezone`).
pub async fn used(db: &Database, tenant: &str, at: i64) -> Result<i64> {
    let asked: i64 = sqlx::query_scalar(
        &db.sql("SELECT COUNT(*) FROM ai_chat_turns WHERE tenant=? AND role='user' AND at>?"),
    )
    .bind(tenant)
    .bind(at - KEEP_SECONDS)
    .fetch_one(&db.pool)
    .await?;
    let drawn: i64 =
        sqlx::query_scalar(&db.sql("SELECT COUNT(*) FROM ai_fortunes WHERE tenant=? AND day=?"))
            .bind(tenant)
            .bind(day_of(at))
            .fetch_one(&db.pool)
            .await?;
    Ok(asked + drawn)
}
/// The first limit this question would pass: its reminder's key and text.
async fn limit(
    engine: &Engine,
    scope: &Scope,
    settings: &Settings,
    service: &ServiceConfig,
    user: i64,
    at: i64,
    language: &str,
) -> Result<Option<(String, String)>> {
    let n = |key: &str, n: i64| ui::text(language, key).replace("{n}", &n.to_string());
    if asked_since(engine, scope, Some(user), at - 60).await? >= settings.user_limit {
        return Ok(Some((
            format!("aichat:user:{}:{user}", scope.chat),
            n("aichat.limit.user", settings.user_limit),
        )));
    }
    if asked_since(engine, scope, None, at - 60).await? >= settings.group_limit {
        return Ok(Some((
            format!("aichat:group:{}", scope.chat),
            ui::text(language, "aichat.limit.group"),
        )));
    }
    if settings.user_daily > 0
        && asked_since(engine, scope, Some(user), at - KEEP_SECONDS).await? >= settings.user_daily
    {
        return Ok(Some((
            format!("aichat:daily:{}:{user}", scope.chat),
            n("aichat.limit.daily", settings.user_daily),
        )));
    }
    if used(&engine.db, &engine.tenant, at).await? >= service.chat_daily_limit {
        return Ok(Some((
            format!("aichat:bot:{}:{user}", scope.chat),
            ui::text(language, "aichat.limit.bot"),
        )));
    }
    Ok(None)
}
/// Say a reached limit once a minute (`key`), then nothing.
fn remind(
    engine: &Engine,
    scope: &Scope,
    reply_to: i64,
    key: &str,
    text: String,
    at: i64,
) -> Result<Vec<Effect>> {
    if !engine.ai.mark(key, at + REMIND_SECONDS, at) {
        return Ok(vec![]);
    }
    Ok(vec![notice(scope.chat, reply_to, text, NOTICE_SECONDS)?])
}
/// Record a question and queue its answer. A question too long is said once
/// a minute as a limit is, so it cannot make the bot answer every message.
#[allow(clippy::too_many_arguments)]
async fn ask(
    engine: &Engine,
    scope: &Scope,
    message: &Message,
    user: &User,
    settings: &Settings,
    service: &ServiceConfig,
    question: String,
    at: i64,
) -> Result<Vec<Effect>> {
    let language = lang::default_language();
    if question.chars().count() > MAX_QUESTION {
        return remind(
            engine,
            scope,
            message.message_id,
            &format!("aichat:long:{}:{}", scope.chat, user.id),
            ui::text(&language, "aichat.too_long").replace("{n}", &MAX_QUESTION.to_string()),
            at,
        );
    }
    // A redelivered update: this question is on record, its answer queued.
    let known: i64 = sqlx::query_scalar(&engine.db.sql(
        "SELECT COUNT(*) FROM ai_chat_turns WHERE tenant=? AND chat_id=? AND message_id=? AND role='user'",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(message.message_id)
    .fetch_one(&engine.db.pool)
    .await?;
    if known > 0 {
        return Ok(vec![]);
    }
    if let Some((key, text)) =
        limit(engine, scope, settings, service, user.id, at, &language).await?
    {
        return remind(engine, scope, message.message_id, &key, text, at);
    }
    let mut tx = engine.db.pool.begin().await?;
    sqlx::query(&engine.db.sql("INSERT OR IGNORE INTO ai_chat_turns (tenant,chat_id,message_id,role,user_id,reply_to,content,at) VALUES (?,?,?,'user',?,0,?,?)"))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(message.message_id)
        .bind(user.id)
        .bind(&question)
        .bind(at)
        .execute(&mut *tx)
        .await?;
    // What is past its 24 hours goes, in every group (see `prune`).
    sqlx::query(
        &engine
            .db
            .sql("DELETE FROM ai_chat_turns WHERE tenant=? AND at<?"),
    )
    .bind(&scope.tenant)
    .bind(at - KEEP_SECONDS)
    .execute(&mut *tx)
    .await?;
    queue(
        engine,
        &mut tx,
        scope,
        "aichat",
        message.message_id,
        &json!({"kind":"chat","message":message,"question":question,"quote":quote(message)}),
        at,
    )
    .await?;
    tx.commit().await?;
    Ok(vec![])
}
/// Queue an answer (`what`: aichat or fortune) to `message`. A message under
/// AI review waits for it (the review's job id, moderation::ai::queue).
async fn queue(
    engine: &Engine,
    tx: &mut sqlx::Transaction<'_, sqlx::Any>,
    scope: &Scope,
    what: &str,
    message: i64,
    body: &Value,
    at: i64,
) -> Result<()> {
    let id = job_id(scope, what, message);
    engine
        .db
        .enqueue_tx(tx, &id, &scope.tenant, scope.chat, JOB, body, at)
        .await?;
    let review = review_id(scope, message);
    let reviewed: i64 = sqlx::query_scalar(
        &engine
            .db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND id=?"),
    )
    .bind(&scope.tenant)
    .bind(&review)
    .fetch_one(&mut **tx)
    .await?;
    if reviewed > 0 {
        sqlx::query(
            &engine
                .db
                .sql("UPDATE jobs SET depends_on=? WHERE tenant=? AND id=? AND state='pending'"),
        )
        .bind(&review)
        .bind(&scope.tenant)
        .bind(&id)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}
fn job_id(scope: &Scope, what: &str, message: i64) -> String {
    format!("{}:{what}:{}:{message}", scope.tenant, scope.chat)
}
fn review_id(scope: &Scope, message: i64) -> String {
    format!("{}:ai:{}:{message}", scope.tenant, scope.chat)
}
/// Whether the AI review of `message` queued its removal.
async fn removed_by_review(engine: &Engine, scope: &Scope, message: i64) -> Result<bool> {
    let removed: i64 = sqlx::query_scalar(
        &engine
            .db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND kind='telegram' AND id LIKE ?"),
    )
    .bind(&scope.tenant)
    .bind(format!("{}:%", review_id(scope, message)))
    .fetch_one(&engine.db.pool)
    .await?;
    Ok(removed > 0)
}
/// The host's day at `at` (`lang::default_timezone`), as 2026-09-28.
fn day_of(at: i64) -> String {
    let zone: chrono_tz::Tz = lang::default_timezone()
        .parse()
        .unwrap_or(chrono_tz::Asia::Taipei);
    chrono::DateTime::from_timestamp(at, 0)
        .unwrap_or_default()
        .with_timezone(&zone)
        .format("%Y-%m-%d")
        .to_string()
}
fn grade_name(language: &str, grade: i64) -> String {
    ui::text(
        language,
        &format!("aichat.fortune.grade.{}", grade.clamp(1, 5)),
    )
}
/// The daily fortune: once a member a day across the bot (as the original
/// bot's). Drawn already: the grade is repeated (once a minute, as a limit
/// is) and the word goes after 10 seconds (a command at once). A draw in
/// progress holds the day for two minutes; after that it counts as cut short
/// and is taken over. The day's row names the draw that holds it (its job),
/// so a draw started at the same time elsewhere, or one taken over, tells
/// nothing (`tell_fortune`, `release`).
async fn draw(
    engine: &Engine,
    scope: &Scope,
    message: &Message,
    user: &User,
    service: &ServiceConfig,
    command: bool,
    at: i64,
) -> Result<Vec<Effect>> {
    let language = lang::default_language();
    let day = day_of(at);
    let drawn: Option<(String, String, i64)> = sqlx::query_as(
        &engine
            .db
            .sql("SELECT state,body,at FROM ai_fortunes WHERE tenant=? AND user_id=? AND day=?"),
    )
    .bind(&scope.tenant)
    .bind(user.id)
    .bind(&day)
    .fetch_optional(&engine.db.pool)
    .await?;
    match drawn {
        Some((state, body, _)) if state == "done" => {
            let grade = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|b| b["grade"].as_i64())
                .unwrap_or(3);
            let reply = remind(
                engine,
                scope,
                message.message_id,
                &format!("aichat:again:{}:{}", scope.chat, user.id),
                ui::text(&language, "aichat.fortune.again")
                    .replace("{grade}", &grade_name(&language, grade)),
                at,
            )?;
            // The word goes with the reply; an answered command is removed
            // at once by engine::message, an unanswered one here.
            if !command || reply.is_empty() {
                let due = if command { at } else { at + NOTICE_SECONDS };
                delivery::delete_later(&engine.db, scope, message.message_id, due).await?;
            }
            return Ok(reply);
        }
        Some((_, _, since)) if at - since < FORTUNE_PENDING => return Ok(vec![]),
        _ => {}
    }
    if used(&engine.db, &engine.tenant, at).await? >= service.chat_daily_limit {
        return remind(
            engine,
            scope,
            message.message_id,
            &format!("aichat:bot:{}:{}", scope.chat, user.id),
            ui::text(&language, "aichat.limit.bot"),
            at,
        );
    }
    let mut tx = engine.db.pool.begin().await?;
    // Only a draw cut short (two minutes on) is taken over; fortunes older
    // than a week go.
    sqlx::query(&engine.db.sql(
        "DELETE FROM ai_fortunes WHERE tenant=? AND ((user_id=? AND day=? AND state='pending' AND at<=?) OR at<?)",
    ))
    .bind(&scope.tenant)
    .bind(user.id)
    .bind(&day)
    .bind(at - FORTUNE_PENDING)
    .bind(at - FORTUNE_KEEP)
    .execute(&mut *tx)
    .await?;
    let id = job_id(scope, "fortune", message.message_id);
    let held = sqlx::query(&engine.db.sql("INSERT OR IGNORE INTO ai_fortunes (tenant,user_id,day,chat_id,state,body,at) VALUES (?,?,?,?,'pending',?,?)"))
        .bind(&scope.tenant)
        .bind(user.id)
        .bind(&day)
        .bind(scope.chat)
        .bind(draw_mark(&id))
        .bind(at)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    // Drawn or drawing in another group just now: that draw tells it.
    if held != 1 {
        return Ok(vec![]);
    }
    queue(
        engine,
        &mut tx,
        scope,
        "fortune",
        message.message_id,
        &json!({"kind":"fortune","message":message,"day":day}),
        at,
    )
    .await?;
    tx.commit().await?;
    Ok(vec![])
}
/// What a pending draw's row holds: the job that tells it.
fn draw_mark(job: &str) -> String {
    json!({ "job": job }).to_string()
}
/// Whether the day's row is still this job's draw (not taken over).
async fn holds_draw(engine: &Engine, job: &Job, user: i64) -> Result<bool> {
    let held: i64 = sqlx::query_scalar(&engine.db.sql(
        "SELECT COUNT(*) FROM ai_fortunes WHERE tenant=? AND user_id=? AND day=? AND state='pending' AND body=?",
    ))
    .bind(&job.tenant)
    .bind(user)
    .bind(job.body["day"].as_str().unwrap_or_default())
    .bind(draw_mark(&job.id))
    .fetch_one(&engine.db.pool)
    .await?;
    Ok(held > 0)
}
/// A draw that gives nothing is not counted: the member may draw again.
/// Only this job's own draw (a later one that took over stays).
async fn release(engine: &Engine, job: &Job, user: i64) -> Result<()> {
    sqlx::query(&engine.db.sql(
        "DELETE FROM ai_fortunes WHERE tenant=? AND user_id=? AND day=? AND state='pending' AND body=?",
    ))
    .bind(&job.tenant)
    .bind(user)
    .bind(job.body["day"].as_str().unwrap_or_default())
    .bind(draw_mark(&job.id))
    .execute(&engine.db.pool)
    .await?;
    Ok(())
}
/// Clear a group's conversations (bot::aichat 清空对话记忆): the answers go
/// and the questions' words are blanked, and so are the answers this group
/// shares in memory; the questions still count toward the limits (the
/// bot-wide one is the owners'). Returns the answers removed.
pub async fn forget(engine: &Engine, scope: &Scope) -> Result<u64> {
    let db = &engine.db;
    let mut tx = db.pool.begin().await?;
    let removed = sqlx::query(
        &db.sql("DELETE FROM ai_chat_turns WHERE tenant=? AND chat_id=? AND role='assistant'"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    sqlx::query(
        &db.sql("UPDATE ai_chat_turns SET content='' WHERE tenant=? AND chat_id=? AND role='user'"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    engine.ai.forget_answers(&shared_prefix(scope.chat));
    Ok(removed)
}
/// Clear what is past its time in every group, whether or not the assistant
/// is still on (runtime's scheduler, each round): questions and answers after
/// 24 hours, fortunes after eight days.
pub async fn prune(db: &Database, tenant: &str, at: i64) -> Result<()> {
    sqlx::query(&db.sql("DELETE FROM ai_chat_turns WHERE tenant=? AND at<?"))
        .bind(tenant)
        .bind(at - KEEP_SECONDS)
        .execute(&db.pool)
        .await?;
    sqlx::query(&db.sql("DELETE FROM ai_fortunes WHERE tenant=? AND at<?"))
        .bind(tenant)
        .bind(at - FORTUNE_KEEP)
        .execute(&db.pool)
        .await?;
    Ok(())
}

/// Run a queued answer or fortune. The group's switch and the owners' AI
/// chat are read again; a message the AI review removed gets no answer.
pub async fn run(engine: &Engine, job: &Job, clock: Clock) -> Result<()> {
    let at = clock.at();
    let message: Message = serde_json::from_value(job.body["message"].clone())?;
    let user = message.from.clone().context("missing asker")?;
    let fortune = job.body["kind"] == "fortune";
    // Cut short before (a restart, or out of time): what went out stays, and
    // nothing is sent twice.
    if job.attempts > 1 {
        if fortune {
            release(engine, job, user.id).await?;
        }
        return engine
            .db
            .finish_job(&job.id, "done", "interrupted; not answered again", at)
            .await;
    }
    let scope = engine.scope(job.chat);
    let settings: Settings = engine.db.settings(&scope, MODULE).await?;
    let models = if settings.enabled && (!fortune || settings.fortune) {
        engine.ai.chat_models(&engine.db, &engine.tenant).await?
    } else {
        None
    };
    let skip = match models {
        None => Some("assistant off"),
        Some(_) if removed_by_review(engine, &scope, message.message_id).await? => {
            Some("removed by ai review")
        }
        Some(_) if fortune && !holds_draw(engine, job, user.id).await? => {
            Some("fortune taken over")
        }
        Some(_) => None,
    };
    if let Some(reason) = skip {
        if fortune {
            release(engine, job, user.id).await?;
        }
        return engine.db.finish_job(&job.id, "done", reason, at).await;
    }
    let models = models.context("no models")?;
    let reason = if fortune {
        tell_fortune(
            engine, job, &scope, &message, &user, &settings, models, clock,
        )
        .await?
    } else {
        answer(
            engine, job, &scope, &message, &user, &settings, models, clock,
        )
        .await?
    };
    engine
        .db
        .finish_job(&job.id, "done", reason, clock.now())
        .await
}
/// The system prompt: the group's persona (or the built-in one) with its
/// names filled in (each up to 32 characters), then the fixed rules.
fn system_prompt(settings: &Settings, bot: &str, group: &str, user: &str) -> String {
    let short = |s: &str| s.chars().take(32).collect::<String>();
    let persona = if settings.prompt.trim().is_empty() {
        DEFAULT_PROMPT
    } else {
        settings.prompt.as_str()
    };
    let mut prompt = persona
        .replace("{USER}", &short(user))
        .replace("{GROUP}", &short(group))
        .replace("{BOT_NAME}", &short(bot));
    prompt.push_str(&format!(
        "\n\n【规则】\n1. 回答不超过 {} 字。\n2. 不输出任何链接、网址或联系方式。\n3. 只输出回答本身，不要复述问题。",
        settings.max_chars
    ));
    if settings.interactions {
        // A sticker only when the group's library has one to send.
        let sticker = if settings.stickers.is_empty() {
            ""
        } else {
            "{tz:表情} 发一张贴纸，"
        };
        prompt.push_str(&format!("\n4. 需要时可以在回答末尾加一个互动标记（最多一个，不需要就不加）：{sticker}{{dice}} 掷骰子，{{dart}} 飞镖，{{slot}} 老虎机，{{basketball}} 篮球，{{football}} 足球，{{bowling}} 保龄球。"));
    }
    prompt
}
/// The member's recent rounds here, oldest first: up to `context_turns`
/// within `context_minutes`, 2000 characters at most (the oldest go first).
async fn context(
    engine: &Engine,
    scope: &Scope,
    user: i64,
    settings: &Settings,
    at: i64,
) -> Result<Vec<(String, String)>> {
    if settings.context_turns <= 0 {
        return Ok(vec![]);
    }
    let rows: Vec<(String, String)> = sqlx::query_as(&engine.db.sql(
        "SELECT u.content,a.content FROM ai_chat_turns a JOIN ai_chat_turns u ON u.tenant=a.tenant AND u.chat_id=a.chat_id AND u.message_id=a.reply_to AND u.role='user' WHERE a.tenant=? AND a.chat_id=? AND a.user_id=? AND a.role='assistant' AND a.at>=? ORDER BY a.at DESC, a.message_id DESC LIMIT ?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .bind(at - settings.context_minutes * 60)
    .bind(settings.context_turns)
    .fetch_all(&engine.db.pool)
    .await?;
    let (mut kept, mut size) = (vec![], 0);
    for (question, answer) in rows {
        size += question.chars().count() + answer.chars().count();
        if size > MAX_MEMORY {
            break;
        }
        kept.push((question, answer));
    }
    kept.reverse();
    Ok(kept)
}
/// Answer one question in the group. A failure is explained there instead
/// (`explain`) and kept out of the memory. Returns the job's note.
#[allow(clippy::too_many_arguments)]
async fn answer(
    engine: &Engine,
    job: &Job,
    scope: &Scope,
    message: &Message,
    user: &User,
    settings: &Settings,
    models: Arc<dyn Models>,
    clock: Clock,
) -> Result<&'static str> {
    let at = clock.at();
    let language = lang::default_language();
    let chat = scope.chat;
    let asked = message.message_id;
    let question = job.body["question"].as_str().unwrap_or_default().to_owned();
    let quoted = job.body["quote"].as_str().unwrap_or_default().to_owned();
    let memory = context(engine, scope, user.id, settings, at).await?;
    // The same question in the group within a minute, from someone without
    // a conversation going: one answer for all.
    let shared = (memory.is_empty() && quoted.is_empty()).then(|| {
        format!(
            "{}{}",
            shared_prefix(chat),
            question.chars().take(200).collect::<String>()
        )
    });
    let cooling = engine.ai.marked(&cool_key(chat), at).is_some();
    let busy: i64 = sqlx::query_scalar(&engine.db.sql(
        "SELECT COUNT(*) FROM ai_chat_turns WHERE tenant=? AND chat_id=? AND role='assistant' AND at>?",
    ))
    .bind(&scope.tenant)
    .bind(chat)
    .bind(at - 60)
    .fetch_one(&engine.db.pool)
    .await?;
    let cached = shared
        .as_deref()
        .and_then(|key| engine.ai.shared_answer(key, at));
    // Streaming: a placeholder first, unless the group is busy or the
    // platform asked this group to slow down.
    let placeholder = if settings.stream && !cooling && busy < BUSY_ANSWERS && cached.is_none() {
        send(
            engine,
            "sendMessage",
            reply_body(chat, asked, &ui::text(&language, "aichat.thinking")),
        )
        .await
        .ok()
        .and_then(|sent| sent["message_id"].as_i64())
    } else {
        None
    };
    let result = match cached {
        Some(answer) => Ok(answer),
        None => match engine.ai.chat_slot().await {
            None => Err(AiError::Busy),
            Some(_slot) => {
                let mut turns = vec![ChatTurn {
                    role: "system",
                    content: system_prompt(
                        settings,
                        &engine.username,
                        &message.chat.title,
                        &format!("{} {}", user.first_name, user.last_name),
                    ),
                }];
                for (question, answer) in memory {
                    turns.push(ChatTurn {
                        role: "user",
                        content: question,
                    });
                    turns.push(ChatTurn {
                        role: "assistant",
                        content: answer,
                    });
                }
                turns.push(ChatTurn {
                    role: "user",
                    content: if quoted.is_empty() {
                        question.clone()
                    } else {
                        format!("（引用的消息：{quoted}）\n{question}")
                    },
                });
                // Streamed, the whole answer may take 45 seconds.
                let base = if placeholder.is_some() {
                    ChatOptions::streaming()
                } else {
                    ChatOptions::default()
                };
                let options = ChatOptions {
                    max_tokens: settings.max_tokens(),
                    ..base
                };
                match placeholder {
                    Some(id) => {
                        streamed(engine, &*models, &turns, options, chat, id, settings, clock).await
                    }
                    None => typed(engine, &*models, &turns, options, chat).await,
                }
            }
        },
    };
    let (text, interaction) = match &result {
        Ok(raw) => clean(raw, &language, settings.hard_limit()),
        Err(_) => (String::new(), None),
    };
    // A marker is sent only while switched on, and a sticker only from a
    // library that has one: otherwise it is no answer.
    let interaction = interaction.filter(|interaction| {
        settings.interactions
            && !(matches!(interaction, Interaction::Sticker(_)) && settings.stickers.is_empty())
    });
    let failure = match result {
        Err(error) => Some(error),
        Ok(_) if text.is_empty() && interaction.is_none() => Some(AiError::Empty),
        Ok(ref raw) => {
            if let Some(key) = &shared {
                let now = clock.now();
                engine.ai.share_answer(key, raw, now + SHARED_SECONDS, now);
            }
            None
        }
    };
    if let Some(error) = failure {
        return explain(engine, job, scope, asked, placeholder, error, clock).await;
    }
    // The answer: the placeholder's last edit, or a reply; each message sent
    // with when it shows (a deletion counts from there).
    let mut sent: Vec<(i64, i64)> = vec![];
    if !text.is_empty() {
        let delivered = match placeholder {
            Some(id) => match finish_stream(engine, job, scope, id, &text, clock).await? {
                Some(shown) => Some((id, shown)),
                None => {
                    // Refused: no half answer is left behind.
                    delivery::delete_later(&engine.db, scope, id, clock.now()).await?;
                    None
                }
            },
            None => send(engine, "sendMessage", reply_body(chat, asked, &text))
                .await
                .map_err(|error| tracing::warn!(error = %error, chat, "ai answer not sent"))
                .ok()
                .and_then(|sent| sent["message_id"].as_i64())
                .map(|id| (id, clock.now())),
        };
        let Some(delivered) = delivered else {
            return Ok("answer not delivered");
        };
        sent.push(delivered);
    }
    if let Some(interaction) = interaction
        && let Some(id) = interact(
            engine,
            chat,
            &interaction,
            settings,
            sent.is_empty().then_some(asked),
        )
        .await
    {
        sent.push((id, clock.now()));
    }
    let Some((first, _)) = sent.first().copied() else {
        // Only a marker, and the platform refused what it asked for.
        return explain(
            engine,
            job,
            scope,
            asked,
            placeholder,
            AiError::Empty,
            clock,
        )
        .await;
    };
    // Only a marker to answer with: the placeholder goes.
    if text.is_empty()
        && let Some(id) = placeholder
    {
        delivery::delete_later(&engine.db, scope, id, clock.now()).await?;
    }
    sqlx::query(&engine.db.sql("INSERT OR IGNORE INTO ai_chat_turns (tenant,chat_id,message_id,role,user_id,reply_to,content,at) VALUES (?,?,?,'assistant',?,?,?,?)"))
        .bind(&scope.tenant)
        .bind(chat)
        .bind(first)
        .bind(user.id)
        .bind(asked)
        .bind(text.chars().take(MAX_KEPT_ANSWER).collect::<String>())
        .bind(clock.now())
        .execute(&engine.db.pool)
        .await?;
    if settings.delete_after > 0 {
        for (id, shown) in sent {
            delivery::delete_later(&engine.db, scope, id, shown + settings.delete_after).await?;
        }
    }
    Ok("")
}
/// Say why no answer came, for 15 seconds, kept out of the memory: the
/// placeholder becomes the explanation (through the group's lane while it
/// cools down, as an answer's last edit), else a reply. The placeholder goes
/// even when the platform refuses the edit: no 「思考中」 stays behind.
async fn explain(
    engine: &Engine,
    job: &Job,
    scope: &Scope,
    asked: i64,
    placeholder: Option<i64>,
    error: AiError,
    clock: Clock,
) -> Result<&'static str> {
    tracing::info!(error = %error, chat = scope.chat, "ai assistant gave no answer");
    let text = failure_text(&lang::default_language(), error);
    match placeholder {
        Some(id) => {
            let due = match finish_stream(engine, job, scope, id, &text, clock).await? {
                Some(shown) => shown + ERROR_SECONDS,
                None => clock.now(),
            };
            delivery::delete_later(&engine.db, scope, id, due).await?;
        }
        None => {
            let said = send(engine, "sendMessage", reply_body(scope.chat, asked, &text))
                .await
                .ok()
                .and_then(|sent| sent["message_id"].as_i64());
            if let Some(id) = said {
                delivery::delete_later(&engine.db, scope, id, clock.now() + ERROR_SECONDS).await?;
            }
        }
    }
    Ok("no answer; explained")
}
/// A group's shared answers are kept in memory under this prefix (`forget`).
fn shared_prefix(chat: i64) -> String {
    format!("aichat:{chat}:")
}
fn cool_key(chat: i64) -> String {
    format!("aichat:cool:{chat}")
}
/// One call to the platform; rate limited for at most 10 seconds, it is
/// tried once more.
async fn send(engine: &Engine, method: &str, body: Value) -> Result<Value, ApiError> {
    // 訪客機器人補刪 (10-06): what it sends to a group is this bot's own
    // number there.
    let flight = engine.lookups.guests.sending(method, &body);
    let result = match engine.api.call(method, body.clone()).await {
        Err(ApiError::Rejected {
            code: 429,
            retry_after: Some(wait),
        }) if wait <= RETRY_WAIT => {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            engine.api.call(method, body).await
        }
        other => other,
    };
    if let Some(flight) = flight {
        flight.landed(&result, crate::db::now_millis());
    }
    result
}
/// "typing…" while the model answers: every 5 seconds, 6 times at most.
async fn typed(
    engine: &Engine,
    models: &dyn Models,
    turns: &[ChatTurn],
    options: ChatOptions,
    chat: i64,
) -> Result<String, AiError> {
    let call = models.chat(turns, options, None);
    tokio::pin!(call);
    for _ in 0..TYPING_TIMES {
        let _ = engine
            .api
            .call("sendChatAction", json!({"chat_id":chat,"action":"typing"}))
            .await;
        tokio::select! {
            result = &mut call => return result,
            _ = tokio::time::sleep(TYPING_EVERY) => {}
        }
    }
    call.await
}
/// A streamed answer: the placeholder is edited as the answer grows, at most
/// every `Service::chat_pace` (2 seconds), 3 times, each with 12 more
/// characters; a marker being written is hidden. The platform's first rate
/// limit ends the edits and cools the group down for as long as it asks.
#[allow(clippy::too_many_arguments)]
async fn streamed(
    engine: &Engine,
    models: &dyn Models,
    turns: &[ChatTurn],
    options: ChatOptions,
    chat: i64,
    placeholder: i64,
    settings: &Settings,
    clock: Clock,
) -> Result<String, AiError> {
    let language = lang::default_language();
    let (partial, grown) = tokio::sync::watch::channel(String::new());
    let call = models.chat(turns, options, Some(&partial));
    tokio::pin!(call);
    let pace = engine.ai.chat_pace();
    let (mut edits, mut shown, mut stopped) = (0, 0, false);
    loop {
        tokio::select! {
            result = &mut call => return result,
            _ = tokio::time::sleep(pace), if !stopped && edits < MAX_EDITS => {
                let so_far = unfinished(&grown.borrow(), &language, settings.hard_limit());
                let length = so_far.chars().count();
                if length < shown + MIN_GROWTH {
                    continue;
                }
                let edit = engine
                    .api
                    .call(
                        "editMessageText",
                        json!({"chat_id":chat,"message_id":placeholder,"text":format!("{so_far}{CURSOR}"),"link_preview_options":{"is_disabled":true}}),
                    )
                    .await;
                match edit {
                    Ok(_) => (edits, shown) = (edits + 1, length),
                    Err(ApiError::Rejected { code: 429, retry_after }) => {
                        stopped = true;
                        // From when the platform said so, not the job's start.
                        let now = clock.now();
                        engine.ai.mark(&cool_key(chat), now + retry_after.unwrap_or(30) as i64, now);
                    }
                    Err(_) => stopped = true,
                }
            }
        }
    }
}
/// The streamed answer's last edit (the clean text, or why there is none).
/// While the group cools down (or when this edit is rate limited past 10
/// seconds) it goes to the group's job lane as `<job>:final`, due when the
/// wait is over. Returns when the text shows; None when the platform refused
/// it otherwise.
async fn finish_stream(
    engine: &Engine,
    job: &Job,
    scope: &Scope,
    placeholder: i64,
    text: &str,
    clock: Clock,
) -> Result<Option<i64>> {
    let body = json!({"chat_id":scope.chat,"message_id":placeholder,"text":text,"link_preview_options":{"is_disabled":true}});
    let due = match engine.ai.marked(&cool_key(scope.chat), clock.now()) {
        Some(until) => until,
        None => match send(engine, "editMessageText", body.clone()).await {
            Ok(_) => return Ok(Some(clock.now())),
            Err(ApiError::Rejected {
                code: 429,
                retry_after,
            }) => {
                let now = clock.now();
                let until = now + retry_after.unwrap_or(30) as i64;
                engine.ai.mark(&cool_key(scope.chat), until, now);
                until
            }
            Err(error) => {
                tracing::warn!(error = %error, chat = scope.chat, "ai answer's last edit refused");
                return Ok(None);
            }
        },
    };
    engine
        .db
        .enqueue(
            &format!("{}:final", job.id),
            scope,
            "telegram",
            &serde_json::to_value(Effect::new("editMessageText", body))?,
            due,
        )
        .await?;
    Ok(Some(due))
}
/// Send what a marker asked for: a library sticker (the emoji's, else any;
/// none from an empty library) or a dice. Replies to the question only when
/// no text went before it.
async fn interact(
    engine: &Engine,
    chat: i64,
    interaction: &Interaction,
    settings: &Settings,
    reply_to: Option<i64>,
) -> Option<i64> {
    let (method, mut body) = match interaction {
        Interaction::Dice(emoji) => ("sendDice", json!({"chat_id":chat,"emoji":emoji})),
        Interaction::Sticker(emoji) => {
            let same: Vec<&Sticker> = settings
                .stickers
                .iter()
                .filter(|s| emoji.as_deref() == Some(s.emoji.as_str()))
                .collect();
            let pool: Vec<&Sticker> = if same.is_empty() {
                settings.stickers.iter().collect()
            } else {
                same
            };
            if pool.is_empty() {
                return None;
            }
            let sticker = pool[rand::thread_rng().gen_range(0..pool.len())];
            (
                "sendSticker",
                json!({"chat_id":chat,"sticker":sticker.file_id}),
            )
        }
    };
    if let Some(reply_to) = reply_to {
        body["reply_parameters"] =
            json!({"message_id":reply_to,"allow_sending_without_reply":true});
    }
    send(engine, method, body)
        .await
        .map_err(|error| tracing::warn!(error = %error, chat, "ai interaction not sent"))
        .ok()?["message_id"]
        .as_i64()
}
/// Why no answer came, for the group.
pub fn failure_text(language: &str, error: AiError) -> String {
    let key = match error {
        AiError::Timeout => "timeout",
        AiError::Busy => "busy",
        AiError::Refused(_) | AiError::Unsupported | AiError::Unfilled => "refused",
        AiError::Empty | AiError::Blind => "empty",
        AiError::Network => "network",
    };
    ui::text(language, &format!("aichat.error.{key}"))
}

fn marker_pattern() -> &'static Regex {
    static MARKER: OnceLock<Regex> = OnceLock::new();
    MARKER.get_or_init(|| {
        Regex::new(r"(?i)\{(tz|dice|dart|slot|basketball|football|bowling|dc|dz|basket|foot)(?::([^{}\s]{1,16}))?\}")
            .expect("marker pattern")
    })
}
/// What the platform would make a link of in a plain text answer: an address
/// (up to the first space or non-ASCII character), a bare domain (spam.com,
/// with its path) and an @username. Not an ad's way into the group through
/// the bot, whatever the model is talked into (09-29). Broad on purpose: a
/// file name such as main.py goes too.
fn link_pattern() -> &'static Regex {
    static LINK: OnceLock<Regex> = OnceLock::new();
    LINK.get_or_init(|| {
        Regex::new(
            r"(?i)(?:https?://|www\.|t\.me/|telegram\.me/|tg://)[!-~]*|[a-z0-9-]+(?:\.[a-z0-9-]+)*\.[a-z]{2,24}(?:/[!-~]*)?|@[a-z][a-z0-9_]{3,31}",
        )
        .expect("link pattern")
    })
}
/// The dice of a kind (a name or the emoji itself); 🎲 for anything else.
fn dice(kind: &str) -> &'static str {
    match kind.to_lowercase().as_str() {
        "dart" | "dc" | "🎯" => "🎯",
        "slot" | "🎰" => "🎰",
        "basketball" | "basket" | "🏀" => "🏀",
        "football" | "foot" | "⚽" => "⚽",
        "bowling" | "🎳" => "🎳",
        _ => "🎲",
    }
}
/// An answer as sent: no reasoning part, links replaced, every marker taken
/// out (the first one returned), at most `limit` characters.
pub fn clean(answer: &str, language: &str, limit: usize) -> (String, Option<Interaction>) {
    let mut text = match answer.rfind("</think>") {
        Some(end) => answer[end + "</think>".len()..].to_owned(),
        None => answer.to_owned(),
    };
    // Still thinking: nothing of it shows.
    if let Some(start) = text.find("<think>") {
        text.truncate(start);
    }
    let mut first = None;
    let text = marker_pattern().replace_all(&text, |found: &regex::Captures| {
        if first.is_none() {
            let arg = found.get(2).map(|a| a.as_str().to_owned());
            first = Some(match found[1].to_lowercase().as_str() {
                "tz" => Interaction::Sticker(arg),
                "dice" => Interaction::Dice(arg.as_deref().map_or("🎲", dice)),
                kind => Interaction::Dice(dice(kind)),
            });
        }
        String::new()
    });
    let removed = ui::text(language, "aichat.link_removed");
    let text = link_pattern().replace_all(&text, regex::NoExpand(removed.as_str()));
    let text = text.trim();
    let text = if text.chars().count() > limit {
        format!(
            "{}…",
            text.chars().take(limit).collect::<String>().trim_end()
        )
    } else {
        text.to_owned()
    };
    (text, first)
}
/// A streamed answer so far: `clean`, without a marker still being written.
fn unfinished(text: &str, language: &str, limit: usize) -> String {
    let text = match text.rfind('{') {
        Some(open) if !text[open..].contains('}') => &text[..open],
        _ => text,
    };
    clean(text, language, limit).0
}

/// Tell a fortune: the grade is drawn here by weight, the model writes the
/// verse and its reading (JSON, 20 seconds). Nothing usable: the day is not
/// counted and the group is told the tube is empty. Only a draw that still
/// holds the day is told (a later one may have taken it over meanwhile).
#[allow(clippy::too_many_arguments)]
async fn tell_fortune(
    engine: &Engine,
    job: &Job,
    scope: &Scope,
    message: &Message,
    user: &User,
    settings: &Settings,
    models: Arc<dyn Models>,
    clock: Clock,
) -> Result<&'static str> {
    let language = lang::default_language();
    let grade = {
        let mut roll = rand::thread_rng().gen_range(0..GRADE_WEIGHTS.iter().sum::<u32>());
        let mut grade = GRADE_WEIGHTS.len();
        for (i, weight) in GRADE_WEIGHTS.iter().enumerate() {
            if roll < *weight {
                grade = i + 1;
                break;
            }
            roll -= weight;
        }
        grade as i64
    };
    let written = match engine.ai.chat_slot().await {
        None => None,
        Some(_slot) => {
            let turns = [
                ChatTurn {
                    role: "system",
                    content: FORTUNE_PROMPT.into(),
                },
                ChatTurn {
                    role: "user",
                    content: format!("签等：{}", grade_name("zh-CN", grade)),
                },
            ];
            let options = ChatOptions {
                max_tokens: 300,
                temperature: 0.9,
                timeout: FORTUNE_TIMEOUT,
                ..ChatOptions::default()
            };
            models
                .chat(&turns, options, None)
                .await
                .ok()
                .and_then(|answer| verse(&answer))
        }
    };
    let Some((poem, reading)) = written else {
        release(engine, job, user.id).await?;
        let sent = send(
            engine,
            "sendMessage",
            reply_body(
                scope.chat,
                message.message_id,
                &ui::text(&language, "aichat.fortune.empty"),
            ),
        )
        .await
        .ok()
        .and_then(|sent| sent["message_id"].as_i64());
        if let Some(id) = sent {
            delivery::delete_later(&engine.db, scope, id, clock.now() + ERROR_SECONDS).await?;
        }
        return Ok("fortune not written");
    };
    let told = sqlx::query(&engine.db.sql(
        "UPDATE ai_fortunes SET state='done',body=?,at=? WHERE tenant=? AND user_id=? AND day=? AND state='pending' AND body=?",
    ))
    .bind(json!({"grade":grade,"poem":poem,"reading":reading}).to_string())
    .bind(clock.now())
    .bind(&scope.tenant)
    .bind(user.id)
    .bind(job.body["day"].as_str().unwrap_or_default())
    .bind(draw_mark(&job.id))
    .execute(&engine.db.pool)
    .await?
    .rows_affected();
    if told == 0 {
        return Ok("fortune taken over");
    }
    let line = "━━━━━━━━━━";
    let text = format!(
        "{}\n{line}\n{}：\n{}\n{line}\n{}：{}",
        ui::text(&language, "aichat.fortune.header")
            .replace("{grade}", &grade_name(&language, grade))
            .replace("{user}", &crate::moderation::warnings::mention(user)),
        ui::text(&language, "aichat.fortune.poem"),
        lang::escape_html(&poem),
        ui::text(&language, "aichat.fortune.reading"),
        lang::escape_html(&reading),
    );
    let mut body = reply_body(scope.chat, message.message_id, &text);
    body["parse_mode"] = json!("HTML");
    let sent = send(engine, "sendMessage", body)
        .await
        .map_err(|error| tracing::warn!(error = %error, chat = scope.chat, "fortune not sent"))
        .ok()
        .and_then(|sent| sent["message_id"].as_i64());
    if let Some(id) = sent
        && settings.delete_after > 0
    {
        delivery::delete_later(&engine.db, scope, id, clock.now() + settings.delete_after).await?;
    }
    Ok(if sent.is_some() {
        ""
    } else {
        "fortune not sent"
    })
}
/// The verse and reading a fortune's answer holds: four short lines (a list,
/// or one text) and a reading of up to 120 characters.
fn verse(answer: &str) -> Option<(String, String)> {
    let found = ai::json_block(answer)?;
    let lines: Vec<String> = match &found["poem"] {
        Value::Array(lines) => lines
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        Value::String(text) => text
            .split(['\n', '，', '。', ',', '；'])
            .map(str::to_owned)
            .collect(),
        _ => return None,
    };
    let lines: Vec<String> = lines
        .iter()
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .take(4)
        .collect();
    let reading = found["reading"].as_str()?.trim().to_owned();
    if lines.is_empty()
        || lines.iter().any(|l| l.chars().count() > 20)
        || reading.is_empty()
        || reading.chars().count() > 120
    {
        return None;
    }
    Some((lines.join("\n"), reading))
}
