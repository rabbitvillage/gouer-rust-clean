//! 查詢功能 (09-28 最終版, the reference bot's 查询功能): five lookups asked
//! in the group, each on its own switch (all off by default) with its own
//! time before the answer is deleted. Answers go to the group (replying to
//! the question) or, on the group's one `reply_private` switch (1.1 補十二,
//! 10-01), privately to whoever asked; a private chat that refuses the bot
//! is told so in the group instead. `z0` (OKX OTC Alipay
//! prices), `trx` and a coin code alone (OKX spot prices) answer anyone;
//! TRON and TON addresses are looked up only in administrators' messages.
//! On the group's `address_private` switch (1.1 補四十三, 10-19, on by
//! default) the message that posted an address is deleted as soon as it is
//! recognised and the answer does not reply to it, so nobody in the group
//! can tell whose address it is; the answer says the message was removed.
//! A lookup runs as a background `query` job, off the chat's lane (see
//! `runtime::off_lane`), after every moderation rule let the message pass.
//! Only public data is read: an answer is for reference, never proof of a
//! payment. Provisional (the owner will change it): the words, who may ask
//! and the limits are the constants below.
use crate::{
    bot::{engine::Engine, lang},
    content::delivery::AfterSend,
    db::Job,
    model::{Effect, Message, Scope, User},
    payments::trc20::{self, Transfer},
};
use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

pub const MODULE: &str = "query";
/// Whole-message words (any case) of the two word lookups.
pub const RATE_WORD: &str = "z0";
pub const TRX_WORD: &str = "trx";
/// A coin code sent alone: 2–10 letters and digits, at least one letter.
pub const SYMBOL_LENGTH: std::ops::RangeInclusive<usize> = 2..=10;
/// Lowest Alipay offers listed for z0.
pub const QUOTES: usize = 10;
/// Recent USDT transfers listed for an address.
pub const TRANSFERS: usize = 5;
/// Addresses looked up per message, both chains together.
pub const MAX_ADDRESSES: usize = 3;
/// One group's same question is answered once within this long.
pub const PRICE_ONCE_SECONDS: i64 = 10;
pub const ADDRESS_ONCE_SECONDS: i64 = 30;
/// Lookups one group may ask per minute; more are logged, not answered.
pub const PER_MINUTE: i64 = 20;
/// How long answers are reused before the services are asked again.
pub const QUOTE_CACHE_SECONDS: i64 = 60;
pub const PRICE_CACHE_SECONDS: i64 = 30;
pub const ADDRESS_CACHE_SECONDS: i64 = 60;
pub const SYMBOLS_CACHE_SECONDS: i64 = 6 * 3600;
pub const FAILURE_CACHE_SECONDS: i64 = 15;
/// Answers kept per kind; the oldest goes first.
const CACHE_ENTRIES: usize = 256;
/// Largest answer read from a service.
const RESPONSE_LIMIT: usize = 512 * 1024;
/// OKX's spot list alone runs to several hundred KB.
const LIST_LIMIT: usize = 4 * 1024 * 1024;
/// Lookups talking to the services at once, process-wide.
const SLOTS: usize = 2;
/// Longest wait for one of the `SLOTS`: past it the lookup counts as failed.
pub const SLOT_WAIT: Duration = Duration::from_secs(10);
/// Longest a job looks up before it answers with the failure: well under a
/// job's limit (`runtime::Pace`), so a slow service is explained in the
/// group instead of the job being cut off and run again.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(60);
/// toncenter serves about one request a second without a key, ten with one.
const TON_PACE: Duration = Duration::from_millis(1100);
const TON_PACE_KEYED: Duration = Duration::from_millis(110);
pub const OKX: &str = "https://www.okx.com";
pub const TONCENTER: &str = "https://toncenter.com";
/// USDT on TON (the jetton master).
pub const TON_USDT: &str = "EQCxE6mUtQJKFnGfaROTKOt1lZbDiiX1kCixRv7Nw2Id_sDs";
const TON_DECIMALS: u32 = 9;
const BROWSER: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36";

/// The five lookups, in the order of the reference bot's menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Rate,
    Tron,
    Trx,
    Coin,
    Ton,
}
impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Rate, Kind::Tron, Kind::Trx, Kind::Coin, Kind::Ton];
    pub fn key(self) -> &'static str {
        match self {
            Kind::Rate => "rate",
            Kind::Tron => "tron",
            Kind::Trx => "trx",
            Kind::Coin => "coin",
            Kind::Ton => "ton",
        }
    }
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }
    /// Addresses are looked up for administrators (the owner included)
    /// only; prices for anyone.
    pub fn admins_only(self) -> bool {
        matches!(self, Kind::Tron | Kind::Ton)
    }
    pub fn once_seconds(self) -> i64 {
        if self.admins_only() {
            ADDRESS_ONCE_SECONDS
        } else {
            PRICE_ONCE_SECONDS
        }
    }
    /// The settings fields of this lookup.
    pub fn enabled_field(self) -> String {
        format!("{}_enabled", self.key())
    }
    pub fn delete_field(self) -> String {
        format!("{}_delete_after", self.key())
    }
    /// Its icon (assets/emoji.json).
    pub fn emoji(self) -> &'static str {
        match self {
            Kind::Rate => "query_rate",
            Kind::Tron => "query_tron",
            Kind::Trx => "query_trx",
            Kind::Coin => "query_coin",
            Kind::Ton => "query_ton",
        }
    }
    pub fn name(self, language: &str) -> &'static str {
        let tr = |a, b, c| lang::choose(language, a, b, c);
        match self {
            Kind::Rate => tr("Z0 匯率報價", "Z0 汇率报价", "Z0 rates"),
            Kind::Tron => tr("地址識別查詢", "地址识别查询", "TRON addresses"),
            Kind::Trx => tr("TRX 價格查詢", "TRX 价格查询", "TRX price"),
            Kind::Coin => tr("幣種價格查詢", "币种价格查询", "Coin prices"),
            Kind::Ton => tr("TON 地址資產查詢", "TON 地址资产查询", "TON addresses"),
        }
    }
}

/// Per group (module `query`): each lookup's switch and how long its
/// answers stay in the group (seconds, 0 keeps them), where answers go,
/// and whether the message that posted an address is removed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Answers are sent privately to the member who asked instead of into
    /// the group (one switch for all five lookups; the owner may later want
    /// one per lookup, see the FR). Private answers are not deleted: the
    /// delete times keep the group tidy.
    pub reply_private: bool,
    /// Address privacy (1.1 補四十三): the message that posted a TRON or
    /// TON address is deleted once an address is recognised (whether or not
    /// a lookup is queued for it), and the answer is not a reply to it, so
    /// the group cannot tell who posted the address. On by default: the
    /// owner asked for it as the behaviour of the lookup.
    pub address_private: bool,
    pub rate_enabled: bool,
    pub rate_delete_after: i64,
    pub tron_enabled: bool,
    pub tron_delete_after: i64,
    pub trx_enabled: bool,
    pub trx_delete_after: i64,
    pub coin_enabled: bool,
    pub coin_delete_after: i64,
    pub ton_enabled: bool,
    pub ton_delete_after: i64,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            reply_private: false,
            address_private: true,
            rate_enabled: false,
            rate_delete_after: 0,
            tron_enabled: false,
            tron_delete_after: 0,
            trx_enabled: false,
            trx_delete_after: 0,
            coin_enabled: false,
            coin_delete_after: 0,
            ton_enabled: false,
            ton_delete_after: 0,
        }
    }
}
impl Settings {
    /// Whether `kind`'s asking message is removed and its answer sent
    /// without replying to it.
    pub fn hides_asker(&self, kind: Kind) -> bool {
        self.address_private && kind.admins_only()
    }
    pub fn enabled(&self, kind: Kind) -> bool {
        match kind {
            Kind::Rate => self.rate_enabled,
            Kind::Tron => self.tron_enabled,
            Kind::Trx => self.trx_enabled,
            Kind::Coin => self.coin_enabled,
            Kind::Ton => self.ton_enabled,
        }
    }
    pub fn delete_after(&self, kind: Kind) -> i64 {
        match kind {
            Kind::Rate => self.rate_delete_after,
            Kind::Tron => self.tron_delete_after,
            Kind::Trx => self.trx_delete_after,
            Kind::Coin => self.coin_delete_after,
            Kind::Ton => self.ton_delete_after,
        }
    }
    pub fn any(&self) -> bool {
        Kind::ALL.into_iter().any(|kind| self.enabled(kind))
    }
}

// ---- asking --------------------------------------------------------------

/// What a message asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    Rate,
    Trx,
    /// An OKX spot code, upper case.
    Coin(String),
    Tron(String),
    Ton(TonAddress),
}
impl Ask {
    pub fn kind(&self) -> Kind {
        match self {
            Ask::Rate => Kind::Rate,
            Ask::Trx => Kind::Trx,
            Ask::Coin(_) => Kind::Coin,
            Ask::Tron(_) => Kind::Tron,
            Ask::Ton(_) => Kind::Ton,
        }
    }
    /// What the job needs besides its kind: the code or the address as
    /// posted.
    fn value(&self) -> String {
        match self {
            Ask::Rate | Ask::Trx => String::new(),
            Ask::Coin(code) | Ask::Tron(code) => code.clone(),
            Ask::Ton(address) => address.posted.clone(),
        }
    }
    /// The part of the job id naming the question. Addresses are hashed: a
    /// raw TON address alone would outgrow the id's 128 characters, and job
    /// ids reach the logs, which keep no one's address.
    fn slot(&self) -> String {
        let hashed = |key: &str| hex(&Sha256::digest(key.as_bytes())[..8]);
        match self {
            Ask::Rate | Ask::Trx => self.kind().key().to_owned(),
            Ask::Coin(code) => format!("coin:{code}"),
            Ask::Tron(address) => format!("tron:{}", hashed(address)),
            Ask::Ton(address) => format!("ton:{}", hashed(&address.raw())),
        }
    }
}
/// A coin code sent alone, upper case; the two word lookups' words are not
/// codes (they are answered by their own lookups).
pub fn coin_code(text: &str) -> Option<String> {
    let word = text.trim();
    let reserved = [RATE_WORD, TRX_WORD];
    (SYMBOL_LENGTH.contains(&word.len())
        && word.bytes().all(|b| b.is_ascii_alphanumeric())
        && word.bytes().any(|b| b.is_ascii_alphabetic())
        && !reserved.iter().any(|r| word.eq_ignore_ascii_case(r)))
    .then(|| word.to_ascii_uppercase())
}
/// What `text` asks of the lookups switched on: the whole message as a
/// word or a coin code (`coins`: OKX's USDT spot codes; while they are not
/// known no code is asked, since most such words are chat), else the
/// addresses in an administrator's message, at most `MAX_ADDRESSES`.
pub fn asks(
    settings: &Settings,
    text: &str,
    admin: bool,
    coins: Option<&HashSet<String>>,
) -> Vec<Ask> {
    let word = text.trim();
    if word.eq_ignore_ascii_case(RATE_WORD) {
        return if settings.rate_enabled {
            vec![Ask::Rate]
        } else {
            vec![]
        };
    }
    if word.eq_ignore_ascii_case(TRX_WORD) {
        return if settings.trx_enabled {
            vec![Ask::Trx]
        } else {
            vec![]
        };
    }
    if let Some(code) = coin_code(word) {
        return if settings.coin_enabled && coins.is_some_and(|coins| coins.contains(&code)) {
            vec![Ask::Coin(code)]
        } else {
            vec![]
        };
    }
    if !admin || !(settings.tron_enabled || settings.ton_enabled) {
        return vec![];
    }
    addresses(text)
        .into_iter()
        .filter(|ask| settings.enabled(ask.kind()))
        .take(MAX_ADDRESSES)
        .collect()
}
/// A group message that asks for lookups: each is queued as a `query` job,
/// the same question within its once-window only once, at most
/// `PER_MINUTE` a minute per group. A message that posted an address is
/// deleted on the group's `address_private` switch, even when its lookup
/// is not queued (asked again within the once-window, or over the limit):
/// the privacy is the point, not the answer. The caller has checked that
/// the message stands (no rule removed it, nothing else answered it) and
/// that a member sent it. Whether anything was queued or the message was
/// removed (either way nothing else should answer it).
pub async fn on_message(
    engine: &Engine,
    scope: &Scope,
    message: &Message,
    user: &User,
    admin: bool,
    at: i64,
) -> Result<bool> {
    on_message_with(engine, scope, message, user, admin, at, global()).await
}
/// [`on_message`] against `lookup` (whose coin list it reads).
pub async fn on_message_with(
    engine: &Engine,
    scope: &Scope,
    message: &Message,
    user: &User,
    admin: bool,
    at: i64,
    lookup: &'static Lookup,
) -> Result<bool> {
    // Most chat cannot ask: neither a word or code alone nor, from an
    // administrator, long enough to hold an address (34 characters and up).
    let text = message.text();
    let word = text.trim();
    let could_ask = word.eq_ignore_ascii_case(RATE_WORD)
        || word.eq_ignore_ascii_case(TRX_WORD)
        || coin_code(word).is_some()
        || (admin && word.len() >= 34);
    if !could_ask || !message.chat.is_group() {
        return Ok(false);
    }
    let settings: Settings = engine.db.settings(scope, MODULE).await?;
    if !settings.any() {
        return Ok(false);
    }
    let coins = lookup.known_coins();
    if coins.is_none() && settings.coin_enabled && coin_code(word).is_some() {
        // A code cannot be told from chat before OKX's list is known: this
        // one goes unanswered while the list loads in the background.
        lookup.warm_coins(at);
    }
    let asked_for = asks(&settings, &text, admin, coins.as_deref());
    // The asking message goes first (its own job, on the chat's lane), so
    // the address is out of the group before the answer arrives.
    let hide = asked_for.iter().any(|ask| settings.hides_asker(ask.kind()));
    if hide {
        let mut tx = engine.db.pool.begin().await?;
        engine
            .db
            .enqueue_effects_tx(
                &mut tx,
                &format!(
                    "{}:query:hide:{}:{}",
                    scope.tenant, scope.chat, message.message_id
                ),
                &scope.tenant,
                &[Effect::delete(scope.chat, message.message_id)],
                at,
            )
            .await?;
        tx.commit().await?;
    }
    let mut wanted = vec![];
    for ask in asked_for {
        // The same question within its once-window: the window's id is
        // taken already, or the one before it was asked less than a window
        // ago (the ids are fixed windows; the check makes them slide).
        let once = ask.kind().once_seconds();
        let window = message.date.div_euclid(once);
        let id = |window: i64| {
            format!(
                "{}:query:{}:{}:{window}",
                scope.tenant,
                scope.chat,
                ask.slot()
            )
        };
        let asked: i64 = sqlx::query_scalar(
            &engine
                .db
                .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND (id=? OR (id=? AND due_at>?))"),
        )
        .bind(&scope.tenant)
        .bind(id(window))
        .bind(id(window - 1))
        .bind(at - once)
        .fetch_one(&engine.db.pool)
        .await?;
        if asked == 0 {
            wanted.push((id(window), ask));
        }
    }
    if wanted.is_empty() {
        return Ok(hide);
    }
    // Counted over this minute's lookups: only the tenant's recent jobs are
    // read (the jobs_ready index).
    let recent: i64 = sqlx::query_scalar(&engine.db.sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND state IN ('pending','running','done','failed') AND due_at>? AND chat_id=? AND kind='query'"))
        .bind(&scope.tenant)
        .bind(at - 60)
        .bind(scope.chat)
        .fetch_one(&engine.db.pool)
        .await?;
    let room = usize::try_from(PER_MINUTE - recent).unwrap_or(0);
    if wanted.len() > room {
        tracing::info!(
            chat = scope.chat,
            asked = wanted.len(),
            room,
            "group lookup limit reached; the rest is not answered"
        );
    }
    if room == 0 {
        return Ok(hide);
    }
    let mut tx = engine.db.pool.begin().await?;
    for (id, ask) in wanted.into_iter().take(room) {
        engine
            .db
            .enqueue_tx(
                &mut tx,
                &id,
                &scope.tenant,
                scope.chat,
                "query",
                &json!({"what":ask.kind().key(),"value":ask.value(),"reply_to":message.message_id,"user":user.id}),
                at,
            )
            .await?;
    }
    tx.commit().await?;
    Ok(true)
}

// ---- answering -------------------------------------------------------------

pub async fn run(engine: &Engine, job: &Job, at: i64) -> Result<()> {
    run_with(engine, job, at, global()).await
}
/// Look up and answer: in the group, replying to the asking message, or
/// privately to the asker (`Settings::reply_private`), with a group reply
/// as the fallback for a private chat that refuses the bot (403, the
/// runtime's `_on_reject`). The group's switches are read again: a lookup
/// switched off meanwhile sends nothing. A service that fails, or answers
/// too slowly (`ANSWER_WITHIN`), is explained in the answer, never retried
/// (the job is done); a code OKX does not list gets no answer.
pub async fn run_with(engine: &Engine, job: &Job, at: i64, lookup: &Lookup) -> Result<()> {
    let scope = engine.scope(job.chat);
    let settings: Settings = engine.db.settings(&scope, MODULE).await?;
    let Some(kind) = Kind::from_key(job.body["what"].as_str().unwrap_or_default()) else {
        return engine
            .db
            .finish_job(&job.id, "failed", "unknown lookup kind", at)
            .await;
    };
    if !settings.enabled(kind) {
        return engine
            .db
            .finish_job(&job.id, "done", "lookup off", at)
            .await;
    }
    let value = job.body["value"].as_str().unwrap_or_default();
    let language = lang::default_language();
    let zone = lang::default_timezone();
    let answer = tokio::time::timeout(
        lookup.answer_within,
        answer(kind, value, lookup, at, &language, &zone),
    )
    .await
    .unwrap_or_else(|_| {
        tracing::warn!(
            lookup = kind.key(),
            "lookup ran past {}s; answered as failed",
            lookup.answer_within.as_secs()
        );
        Ok(failed_text(kind, value, &language, &zone))
    });
    let mut text = match answer {
        Ok(text) => text,
        Err(reason) => return engine.db.finish_job(&job.id, "done", reason, at).await,
    };
    if settings.hides_asker(kind) {
        text.push_str(&hidden_note(&language));
    }
    let effect = answer_effect(
        &settings,
        kind,
        scope.chat,
        job.body["reply_to"].as_i64().unwrap_or(0),
        job.body["user"].as_i64().unwrap_or(0),
        &text,
        &engine.username,
        &language,
    )?;
    let mut tx = engine.db.pool.begin().await?;
    engine
        .db
        .enqueue_effects_tx(&mut tx, &job.id, &job.tenant, &[effect], at)
        .await?;
    tx.commit().await?;
    engine.db.finish_job(&job.id, "done", "", at).await
}
/// The line under an answer whose asking message was removed
/// (`Settings::hides_asker`).
pub fn hidden_note(language: &str) -> String {
    format!(
        "\n<i>🔒 {}</i>",
        lang::choose(
            language,
            "為保護隱私，發地址的那則訊息已刪除。",
            "为保护隐私，发地址的那条消息已删除。",
            "For privacy, the message that posted the address was deleted.",
        )
    )
}
/// The group's answer to a question (`reply_to`, asked by `user`) as the
/// message to send: into the group, deleted after the lookup's time, or
/// privately to the asker with the group fallback attached. A job without
/// the asker (queued before 1.1 補十二) answers in the group. An address
/// answer on the `address_private` switch does not reply to the question
/// (deleted already; a reply header would name the asker).
#[allow(clippy::too_many_arguments)]
pub fn answer_effect(
    settings: &Settings,
    kind: Kind,
    group: i64,
    reply_to: i64,
    user: i64,
    text: &str,
    username: &str,
    language: &str,
) -> Result<Effect> {
    let delete_after = settings.delete_after(kind);
    let in_group = |text: &str| -> Result<Effect> {
        let mut effect = Effect::new(
            "sendMessage",
            json!({"chat_id":group,"text":text,"parse_mode":"HTML","link_preview_options":{"is_disabled":true}}),
        );
        if !settings.hides_asker(kind) {
            effect.body["reply_parameters"] =
                json!({"message_id":reply_to,"allow_sending_without_reply":true});
        }
        if delete_after > 0 {
            AfterSend {
                delete_after: delete_after.clamp(0, crate::content::delivery::MAX_DELETE_DELAY),
                ..Default::default()
            }
            .attach(&mut effect)?;
        }
        Ok(effect)
    };
    if !settings.reply_private || user <= 0 {
        return in_group(text);
    }
    let mut effect = Effect::new(
        "sendMessage",
        json!({"chat_id":user,"text":text,"parse_mode":"HTML","link_preview_options":{"is_disabled":true}}),
    );
    // The asker has never opened the bot (or blocked it): say so in the
    // group, with the button that opens the private chat; this notice is
    // deleted like an answer would be.
    let mut fallback = in_group(lang::choose(
        language,
        "查詢結果會私訊給你，但我還不能私訊你。請先點下方按鈕開啟與機器人的對話，再查一次。",
        "查询结果会私信给你，但我还不能私信你。请先点下方按钮打开与机器人的对话，再查一次。",
        "Answers are sent to you privately, but I cannot message you yet. Open a chat with the bot below, then ask again.",
    ))?;
    fallback.body["reply_markup"] = json!({"inline_keyboard":[[{
        "text":lang::choose(language,"開啟私聊","打开私聊","Open private chat"),
        "url":crate::bot::ui::home_link(username)}]]});
    effect.body["_on_reject"] = serde_json::to_value(fallback)?;
    Ok(effect)
}
/// The answer to one question, or why none is sent.
async fn answer(
    kind: Kind,
    value: &str,
    lookup: &Lookup,
    at: i64,
    language: &str,
    zone: &str,
) -> Result<String, &'static str> {
    Ok(match kind {
        Kind::Rate => rate_text(language, lookup.quotes(at).await.as_ref(), zone),
        Kind::Trx | Kind::Coin => {
            let code = price_code(kind, value);
            if kind == Kind::Coin {
                // Chat words look like codes: only OKX's are answered, and
                // none while the list cannot be read.
                match lookup.coins(at).await {
                    Some(coins) if coins.contains(&code) => {}
                    Some(_) => return Err("not an OKX USDT spot code"),
                    None => return Err("OKX spot list unavailable"),
                }
            }
            let (ticker, quotes) = tokio::join!(lookup.ticker(&code, at), lookup.quotes(at));
            let lowest = quotes
                .as_ref()
                .and_then(|(quotes, _)| quotes.first().cloned());
            price_text(language, &code, ticker.as_ref(), lowest.as_ref(), zone)
        }
        Kind::Tron => {
            if !tron_address_valid(value) {
                return Err("invalid address");
            }
            tron_text(language, value, lookup.tron(value, at).await.as_ref(), zone)
        }
        Kind::Ton => {
            let address = ton_address(value).ok_or("invalid address")?;
            ton_text(
                language,
                &address,
                lookup.ton(&address, at).await.as_ref(),
                zone,
            )
        }
    })
}
/// The pair a price lookup reads: TRX for `trx`, else the code asked.
fn price_code(kind: Kind, value: &str) -> String {
    if kind == Kind::Trx {
        TRX_WORD.to_ascii_uppercase()
    } else {
        value.to_owned()
    }
}
/// The answer of a lookup that did not finish in time: its failure.
fn failed_text(kind: Kind, value: &str, language: &str, zone: &str) -> String {
    match kind {
        Kind::Rate => rate_text(language, None, zone),
        Kind::Trx | Kind::Coin => price_text(language, &price_code(kind, value), None, None, zone),
        Kind::Tron | Kind::Ton => failed_address(language, value),
    }
}

// ---- answers ---------------------------------------------------------------

/// A looked-up value and when it was fetched.
pub type Fetched<T> = (Arc<T>, i64);

fn clock(at: i64, zone: &str, pattern: &str) -> String {
    let zone: chrono_tz::Tz = zone.parse().unwrap_or(chrono_tz::Asia::Shanghai);
    chrono::DateTime::from_timestamp(at, 0)
        .map(|t| t.with_timezone(&zone).format(pattern).to_string())
        .unwrap_or_default()
}
fn footer(language: &str, at: i64, zone: &str, payment: bool) -> String {
    let note = if payment {
        lang::choose(
            language,
            "僅供參考，不能當作收款確認 · {time} 更新",
            "仅供参考，不能作为收款确认 · {time} 更新",
            "For reference only, not proof of payment · updated {time}",
        )
    } else {
        lang::choose(
            language,
            "僅供參考 · {time} 更新",
            "仅供参考 · {time} 更新",
            "For reference only · updated {time}",
        )
    };
    format!(
        "\n\n<i>{}</i>",
        note.replace("{time}", &clock(at, zone, "%H:%M"))
    )
}
/// z0: the lowest Alipay offers, price first.
pub fn rate_text(language: &str, quotes: Option<&Fetched<Vec<Quote>>>, zone: &str) -> String {
    let tr = |a, b, c| lang::choose(language, a, b, c);
    let Some((quotes, at)) = quotes else {
        return tr(
            "⚠️ 取得歐易 OTC 即時報價失敗，請稍後再試。",
            "⚠️ 获取欧易 OTC 实时报价失败，请稍后再试。",
            "⚠️ Couldn't get the OKX OTC prices; try again later.",
        )
        .to_owned();
    };
    if quotes.is_empty() {
        return tr(
            "目前沒有支付寶賣單。",
            "目前没有支付宝卖单。",
            "No Alipay offers right now.",
        )
        .to_owned();
    }
    let mut text = format!(
        "💱 <b>{}</b>\n",
        tr(
            "歐易 OTC 即時報價 · 支付寶",
            "欧易 OTC 实时报价 · 支付宝",
            "OKX OTC live prices · Alipay"
        )
    );
    for quote in quotes.iter() {
        text.push_str(&format!(
            "\n<code>{}</code>  {}",
            lang::escape_html(&quote.price),
            lang::escape_html(&quote.merchant)
        ));
    }
    text.push_str(&footer(language, *at, zone, false));
    text
}
/// trx and a coin code: the OKX spot price against USDT, the day's change,
/// high and low, and roughly in yuan at the lowest z0 offer when known.
pub fn price_text(
    language: &str,
    code: &str,
    ticker: Option<&Fetched<Ticker>>,
    lowest: Option<&Quote>,
    zone: &str,
) -> String {
    let tr = |a, b, c| lang::choose(language, a, b, c);
    let code = lang::escape_html(code);
    let Some((ticker, at)) = ticker else {
        return tr(
            "⚠️ 取得 {code} 價格失敗，請稍後再試。",
            "⚠️ 获取 {code} 价格失败，请稍后再试。",
            "⚠️ Couldn't get the {code} price; try again later.",
        )
        .replace("{code}", &code);
    };
    let mut text = format!(
        "📈 <b>{code}/USDT</b> · {}\n{}<b>{}</b> USDT",
        tr("歐易現貨", "欧易现货", "OKX spot"),
        tr("現價：", "现价：", "Price: "),
        lang::escape_html(&ticker.last),
    );
    if let Some(change) = ticker.change() {
        text.push_str(&format!(
            "\n{}<b>{change:+.2}%</b>",
            tr("24 小時漲跌：", "24 小时涨跌：", "24h change: ")
        ));
    }
    text.push_str(&format!(
        "\n{}{} · {}{}",
        tr("24 小時最高：", "24 小时最高：", "24h high: "),
        lang::escape_html(&ticker.high),
        tr("最低：", "最低：", "low: "),
        lang::escape_html(&ticker.low),
    ));
    if let Some(quote) = lowest
        && let (Some(last), Some(rate)) = (number(&ticker.last), number(&quote.price))
    {
        text.push_str(&format!(
            "\n{}<b>{}</b> {}",
            tr("約合人民幣：", "约合人民币：", "About "),
            approx(last * rate),
            tr(
                "元（按歐易 OTC 支付寶最低賣價 {rate}）",
                "元（按欧易 OTC 支付宝最低卖价 {rate}）",
                "CNY (at the lowest OKX OTC Alipay offer, {rate})",
            )
            .replace("{rate}", &lang::escape_html(&quote.price))
        ));
    }
    text.push_str(&footer(language, *at, zone, false));
    text
}
/// `TXyz12…abcd`: the start and end of an address.
fn short(address: &str) -> String {
    let chars: Vec<char> = address.chars().collect();
    if chars.len() <= 12 {
        return address.to_owned();
    }
    format!(
        "{}…{}",
        chars[..6].iter().collect::<String>(),
        chars[chars.len() - 4..].iter().collect::<String>()
    )
}
/// One transfer line: 收/发, amount, the other side, when.
fn transfer_line(
    language: &str,
    incoming: bool,
    amount: &str,
    other: &str,
    at: i64,
    zone: &str,
) -> String {
    let tr = |a, b, c| lang::choose(language, a, b, c);
    format!(
        "{} <b>{amount}</b> USDT · {} <code>{}</code> · {}",
        if incoming {
            tr("收", "收", "In")
        } else {
            tr("發", "发", "Out")
        },
        tr("對方", "对方", "with"),
        lang::escape_html(&short(other)),
        clock(at, zone, "%m-%d %H:%M")
    )
}
/// The transfers part; `balances`: whether both balances above were read.
fn transfers_block<T>(
    language: &str,
    transfers: Option<&Vec<T>>,
    balances: bool,
    line: impl Fn(&T) -> String,
) -> String {
    let tr = |a, b, c| lang::choose(language, a, b, c);
    match transfers {
        None if balances => format!(
            "\n\n{}",
            tr(
                "轉帳紀錄暫時查不到，餘額仍為最新。",
                "转账记录暂时查不到，余额仍为最新。",
                "Transfers are unavailable for now; the balances are current.",
            )
        ),
        None => format!(
            "\n\n{}",
            tr(
                "轉帳紀錄暫時查不到。",
                "转账记录暂时查不到。",
                "Transfers are unavailable for now.",
            )
        ),
        Some(list) if list.is_empty() => format!(
            "\n\n{}",
            tr(
                "暫無 USDT 轉帳紀錄。",
                "暂无 USDT 转账记录。",
                "No USDT transfers yet."
            )
        ),
        Some(list) => {
            let mut text = format!(
                "\n\n<b>{}</b>",
                tr(
                    "最近 {n} 筆 USDT 轉帳：",
                    "最近 {n} 条 USDT 转账：",
                    "Last {n} USDT transfers:"
                )
                .replace("{n}", &list.len().to_string())
            );
            for transfer in list {
                text.push('\n');
                text.push_str(&line(transfer));
            }
            text
        }
    }
}
fn failed_address(language: &str, address: &str) -> String {
    lang::choose(
        language,
        "⚠️ 地址 <code>{address}</code> 查詢失敗，請稍後再試。",
        "⚠️ 地址 <code>{address}</code> 查询失败，请稍后再试。",
        "⚠️ Couldn't look up <code>{address}</code>; try again later.",
    )
    .replace("{address}", &lang::escape_html(address))
}
/// A TRON address: TRX and USDT balances and the last USDT transfers. An
/// address that only ever received tokens is not activated, yet may hold
/// USDT and have transfers: it is reported like any other.
pub fn tron_text(
    language: &str,
    address: &str,
    report: Option<&Fetched<TronReport>>,
    zone: &str,
) -> String {
    let tr = |a, b, c| lang::choose(language, a, b, c);
    let Some((report, at)) = report else {
        return failed_address(language, address);
    };
    let mut text = format!(
        "🔍 <b>{}</b>\n<code>{}</code>\n\n{}<b>{}</b> TRX\n{}{}",
        tr("TRON 地址查詢", "TRON 地址查询", "TRON address"),
        lang::escape_html(address),
        tr("TRX 餘額：", "TRX 余额：", "TRX balance: "),
        format_units(report.account.trx_sun, trc20::DECIMALS),
        tr("USDT 餘額：", "USDT 余额：", "USDT balance: "),
        match report.account.usdt {
            Some(usdt) => format!("<b>{}</b> USDT", format_units(usdt, trc20::DECIMALS)),
            None => tr("暫時查不到", "暂时查不到", "unavailable for now").to_owned(),
        },
    );
    if !report.account.activated {
        text.push_str(&format!(
            "\n{}",
            tr(
                "該地址尚未啟用（沒收過 TRX）。",
                "该地址尚未激活（未收过 TRX）。",
                "This address is not activated (it has never received TRX)."
            )
        ));
    }
    text.push_str(&transfers_block(
        language,
        report.transfers.as_ref(),
        report.account.usdt.is_some(),
        |t: &Transfer| {
            let incoming = t.to == address;
            transfer_line(
                language,
                incoming,
                &format_units(u128::try_from(t.value).unwrap_or(0), trc20::DECIMALS),
                if incoming { &t.from } else { &t.to },
                t.at_ms / 1000,
                zone,
            )
        },
    ));
    text.push_str(&format!(
        "\n\n<a href=\"https://tronscan.org/#/address/{address}\">{}</a>",
        tr("在 Tronscan 查看", "在 Tronscan 查看", "View on Tronscan"),
    ));
    text.push_str(&footer(language, *at, zone, true));
    text
}
/// A TON address: TON and USDT balances and the last USDT transfers.
pub fn ton_text(
    language: &str,
    address: &TonAddress,
    report: Option<&Fetched<TonReport>>,
    zone: &str,
) -> String {
    let tr = |a, b, c| lang::choose(language, a, b, c);
    let shown = lang::escape_html(&address.posted);
    let Some((report, at)) = report else {
        return failed_address(language, &address.posted);
    };
    let mut text = format!(
        "💎 <b>{}</b>\n<code>{shown}</code>\n\n{}<b>{}</b> TON\n{}{}",
        tr("TON 地址查詢", "TON 地址查询", "TON address"),
        tr("TON 餘額：", "TON 余额：", "TON balance: "),
        format_units(report.account.nano, TON_DECIMALS),
        tr("USDT 餘額：", "USDT 余额：", "USDT balance: "),
        match report.usdt {
            Some(usdt) => format!("<b>{}</b> USDT", format_units(usdt, trc20::DECIMALS)),
            None => tr("暫時查不到", "暂时查不到", "unavailable for now").to_owned(),
        },
    );
    if !report.account.active {
        text.push_str(&format!(
            "\n{}",
            tr(
                "該地址尚未啟用（錢包未部署）。",
                "该地址尚未激活（钱包未部署）。",
                "This address is not activated (no wallet deployed)."
            )
        ));
    }
    let raw = address.raw();
    text.push_str(&transfers_block(
        language,
        report.transfers.as_ref(),
        report.usdt.is_some(),
        |t: &JettonTransfer| {
            let incoming = t.to.eq_ignore_ascii_case(&raw);
            let other = if incoming { &t.from } else { &t.to };
            transfer_line(
                language,
                incoming,
                &format_units(t.amount, trc20::DECIMALS),
                &ton_address(other).map_or_else(|| other.clone(), |a| a.friendly()),
                t.at,
                zone,
            )
        },
    ));
    text.push_str(&format!(
        "\n\n<a href=\"https://tonviewer.com/{shown}\">{}</a>",
        tr(
            "在 Tonviewer 查看",
            "在 Tonviewer 查看",
            "View on Tonviewer"
        ),
    ));
    text.push_str(&footer(language, *at, zone, true));
    text
}
/// An amount in `decimals` places: thousands separated, at most six
/// decimals (cut, not rounded), no trailing zeros.
pub fn format_units(value: u128, decimals: u32) -> String {
    let unit = 10u128.pow(decimals);
    let shown = decimals.min(6);
    let fraction = (value % unit) / 10u128.pow(decimals - shown);
    let fraction = format!("{fraction:0width$}", width = shown as usize);
    let fraction = fraction.trim_end_matches('0');
    let whole = group(&(value / unit).to_string());
    if fraction.is_empty() {
        whole
    } else {
        format!("{whole}.{fraction}")
    }
}
fn group(digits: &str) -> String {
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
/// A price in yuan: two decimals from one yuan up, four significant digits
/// below.
fn approx(value: f64) -> String {
    if value >= 1.0 {
        let text = format!("{value:.2}");
        let (whole, fraction) = text.split_once('.').unwrap_or((&text, "00"));
        return format!("{}.{fraction}", group(whole));
    }
    if value <= 0.0 || !value.is_finite() {
        return "0".to_owned();
    }
    let places = 3i32
        .saturating_sub(value.log10().floor() as i32)
        .clamp(2, 12) as usize;
    let text = format!("{value:.places$}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}
fn number(text: &str) -> Option<f64> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)
}

// ---- addresses -------------------------------------------------------------

const BASE58: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
fn base58_decode(text: &str) -> Option<Vec<u8>> {
    let mut bytes: Vec<u8> = vec![];
    for c in text.bytes() {
        let mut carry = BASE58.iter().position(|b| *b == c)? as u32;
        for byte in bytes.iter_mut().rev() {
            carry += u32::from(*byte) * 58;
            *byte = (carry & 0xff) as u8;
            carry >>= 8;
        }
        while carry > 0 {
            bytes.insert(0, (carry & 0xff) as u8);
            carry >>= 8;
        }
    }
    let mut out = vec![0; text.bytes().take_while(|b| *b == b'1').count()];
    out.extend(bytes);
    Some(out)
}
/// A TRON address: `T` and 33 more base58 characters whose checksum holds
/// (0x41 and 20 bytes, then the first four bytes of their double SHA-256).
pub fn tron_address_valid(address: &str) -> bool {
    address.len() == 34
        && address.starts_with('T')
        && base58_decode(address).is_some_and(|bytes| {
            bytes.len() == 25
                && bytes[0] == 0x41
                && Sha256::digest(Sha256::digest(&bytes[..21]))[..4] == bytes[21..]
        })
}
/// A TON address, as user-friendly (48 characters of URL-safe base64 with
/// its CRC16) or raw (`0:` or `-1:` and 64 hex digits); `posted` is how the
/// message wrote it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TonAddress {
    pub workchain: i8,
    pub hash: [u8; 32],
    pub posted: String,
}
impl TonAddress {
    /// `0:ABCD…`, as toncenter reports addresses.
    pub fn raw(&self) -> String {
        format!(
            "{}:{}",
            self.workchain,
            hex(&self.hash).to_ascii_uppercase()
        )
    }
    /// The non-bounceable user-friendly form (`UQ…`), as wallets show it.
    pub fn friendly(&self) -> String {
        let mut bytes = vec![0x51, self.workchain as u8];
        bytes.extend_from_slice(&self.hash);
        let crc = crc16(&bytes);
        bytes.extend_from_slice(&crc.to_be_bytes());
        URL_SAFE_NO_PAD.encode(bytes)
    }
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
/// CRC16-XMODEM, as TON's user-friendly addresses carry it.
fn crc16(bytes: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for byte in bytes {
        crc ^= u16::from(*byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}
pub fn ton_address(text: &str) -> Option<TonAddress> {
    let text = text.trim();
    if let Some((workchain, digits)) = text.split_once(':') {
        let workchain: i8 = match workchain {
            "0" => 0,
            "-1" => -1,
            _ => return None,
        };
        if digits.len() != 64 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut hash = [0u8; 32];
        for (i, byte) in hash.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&digits[i * 2..i * 2 + 2], 16).ok()?;
        }
        return Some(TonAddress {
            workchain,
            hash,
            posted: text.to_owned(),
        });
    }
    if text.len() != 48 {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(text).ok()?;
    // Bounceable or not, main network only; the base or master chain.
    if bytes.len() != 36
        || !matches!(bytes[0], 0x11 | 0x51)
        || !matches!(bytes[1], 0x00 | 0xff)
        || crc16(&bytes[..34]).to_be_bytes() != bytes[34..]
    {
        return None;
    }
    Some(TonAddress {
        workchain: bytes[1] as i8,
        hash: bytes[2..34].try_into().ok()?,
        posted: text.to_owned(),
    })
}
/// Runs of the characters `keep` accepts, with where each starts.
fn runs(text: &str, keep: impl Fn(char) -> bool) -> Vec<(usize, &str)> {
    let mut found = vec![];
    let mut start = None;
    for (i, c) in text.char_indices() {
        match (keep(c), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                found.push((s, &text[s..i]));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        found.push((s, &text[s..]));
    }
    found
}
/// The TRON and TON addresses in `text`, in the order written, each once
/// (a TON address once whichever way it is written); not capped.
pub fn addresses(text: &str) -> Vec<Ask> {
    let mut found: Vec<(usize, Ask)> = vec![];
    for (at, run) in runs(text, |c| c.is_ascii() && BASE58.contains(&(c as u8))) {
        if tron_address_valid(run) {
            found.push((at, Ask::Tron(run.to_owned())));
        }
    }
    for (at, run) in runs(text, |c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        if run.len() == 48
            && let Some(address) = ton_address(run)
        {
            found.push((at, Ask::Ton(address)));
        }
    }
    // Raw: `0:` or `-1:` right after a non-word character, 64 hex digits,
    // then no more word characters.
    for (colon, _) in text.match_indices(':') {
        for workchain in ["0", "-1"] {
            let Some(start) = colon.checked_sub(workchain.len()) else {
                continue;
            };
            let end = colon + 65;
            let (Some(candidate), Some(before), Some(after)) =
                (text.get(start..end), text.get(..start), text.get(end..))
            else {
                continue;
            };
            if !candidate.starts_with(workchain)
                || before
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '-')
                || after
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric())
            {
                continue;
            }
            if let Some(address) = ton_address(candidate) {
                found.push((start, Ask::Ton(address)));
            }
        }
    }
    found.sort_by_key(|(at, _)| *at);
    let mut seen = HashSet::new();
    found
        .into_iter()
        .map(|(_, ask)| ask)
        .filter(|ask| {
            seen.insert(match ask {
                Ask::Ton(address) => address.raw(),
                other => other.value(),
            })
        })
        .collect()
}

// ---- service answers -------------------------------------------------------

/// One OKX OTC offer.
#[derive(Clone, Debug, PartialEq)]
pub struct Quote {
    pub price: String,
    pub merchant: String,
}
/// OKX's day on one spot pair (prices as OKX writes them).
#[derive(Clone, Debug, PartialEq)]
pub struct Ticker {
    pub last: String,
    pub open: String,
    pub high: String,
    pub low: String,
}
impl Ticker {
    /// The change since 24 hours ago, in percent.
    pub fn change(&self) -> Option<f64> {
        Some((number(&self.last)? / number(&self.open)? - 1.0) * 100.0)
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct TronAccount {
    pub activated: bool,
    pub trx_sun: u128,
    /// USDT in its smallest unit (six decimals); `None`: not known (an
    /// address not activated has no account to list it).
    pub usdt: Option<u128>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct TronReport {
    pub account: TronAccount,
    /// `None`: the transfers could not be read.
    pub transfers: Option<Vec<Transfer>>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct TonAccount {
    pub nano: u128,
    /// A deployed wallet (toncenter's state `active`).
    pub active: bool,
}
/// A USDT (jetton) transfer; the two sides are raw addresses.
#[derive(Clone, Debug, PartialEq)]
pub struct JettonTransfer {
    pub from: String,
    pub to: String,
    pub amount: u128,
    pub at: i64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct TonReport {
    pub account: TonAccount,
    /// `None`: unavailable; a missing USDT wallet is `Some(0)`.
    pub usdt: Option<u128>,
    pub transfers: Option<Vec<JettonTransfer>>,
}
/// OKX's success code, a number (web API) or a string (v5 API).
fn okx_ok(payload: &Value) -> bool {
    payload["code"] == json!(0) || payload["code"] == json!("0")
}
fn units(value: &Value) -> Option<u128> {
    match value {
        Value::String(text) => text.parse().ok(),
        Value::Number(n) => n.as_u64().map(u128::from),
        _ => None,
    }
}
/// OKX OTC sell offers: price and merchant, lowest first, at most `QUOTES`;
/// offers missing either are skipped.
pub fn parse_quotes(payload: &Value) -> Result<Vec<Quote>> {
    if !okx_ok(payload) {
        bail!("OKX OTC answered with code {}", payload["code"]);
    }
    let offers = payload["data"]["sell"]
        .as_array()
        .context("OKX OTC answer without offers")?;
    let mut quotes: Vec<(f64, Quote)> = offers
        .iter()
        .filter_map(|offer| {
            let price = offer["price"].as_str()?.trim();
            let merchant = offer["nickName"].as_str()?.trim();
            if merchant.is_empty() {
                return None;
            }
            Some((
                number(price)?,
                Quote {
                    price: price.to_owned(),
                    merchant: merchant.to_owned(),
                },
            ))
        })
        .collect();
    quotes.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(quotes.into_iter().take(QUOTES).map(|(_, q)| q).collect())
}
pub fn parse_ticker(payload: &Value) -> Result<Ticker> {
    if !okx_ok(payload) {
        bail!("OKX ticker answered with code {}", payload["code"]);
    }
    let data = &payload["data"][0];
    let field = |key: &str| -> Result<String> {
        let value = data[key].as_str().unwrap_or_default().trim();
        number(value).with_context(|| format!("OKX ticker without {key}"))?;
        Ok(value.to_owned())
    };
    Ok(Ticker {
        last: field("last")?,
        open: field("open24h")?,
        high: field("high24h")?,
        low: field("low24h")?,
    })
}
/// The codes OKX trades live against USDT on its spot market.
pub fn parse_coins(payload: &Value) -> Result<HashSet<String>> {
    if !okx_ok(payload) {
        bail!("OKX instruments answered with code {}", payload["code"]);
    }
    let coins: HashSet<String> = payload["data"]
        .as_array()
        .context("OKX instruments without a list")?
        .iter()
        .filter(|item| item["state"] == "live" && item["quoteCcy"] == "USDT")
        .filter_map(|item| item["baseCcy"].as_str())
        .map(str::to_ascii_uppercase)
        .collect();
    if coins.is_empty() {
        bail!("OKX instruments list no USDT pair");
    }
    Ok(coins)
}
/// TronGrid's account: no data means not activated (no TRX, the USDT held
/// unknown: tokens received do not activate an address); else the balance
/// in sun and the USDT held (its `trc20` list of `{contract: amount}`).
pub fn parse_tron_account(payload: &Value) -> Result<TronAccount> {
    if payload["success"] != true {
        bail!("TronGrid account lookup unsuccessful");
    }
    let data = payload["data"]
        .as_array()
        .context("TronGrid account without data")?;
    let Some(account) = data.first() else {
        return Ok(TronAccount {
            activated: false,
            trx_sun: 0,
            usdt: None,
        });
    };
    let trx_sun = match account.get("balance") {
        None => 0,
        Some(balance) => units(balance).context("TronGrid balance unreadable")?,
    };
    let usdt = account["trc20"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|token| token.get(trc20::USDT_CONTRACT))
        .map(|amount| units(amount).context("TronGrid USDT balance unreadable"))
        .transpose()?
        .unwrap_or(0);
    Ok(TronAccount {
        activated: true,
        trx_sun,
        usdt: Some(usdt),
    })
}
/// The call data of USDT's `balanceOf(address)` for a TRON address: its 20
/// bytes, left-padded to one 32-byte word.
pub fn balance_of_parameter(address: &str) -> Option<String> {
    if !tron_address_valid(address) {
        return None;
    }
    let bytes = base58_decode(address)?;
    Some(format!("{}{}", "0".repeat(24), hex(&bytes[1..21])))
}
/// TronGrid's answer to a constant `balanceOf` call: one 32-byte word.
pub fn parse_usdt_balance(payload: &Value) -> Result<u128> {
    if payload["result"]["result"] != true {
        bail!("TronGrid balanceOf unsuccessful");
    }
    let word = payload["constant_result"][0]
        .as_str()
        .context("TronGrid balanceOf without a result")?;
    if word.len() != 64 || !word.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("TronGrid balanceOf result unreadable");
    }
    let (high, low) = word.split_at(32);
    if high.bytes().any(|b| b != b'0') {
        bail!("TronGrid balanceOf result out of range");
    }
    Ok(u128::from_str_radix(low, 16)?)
}
/// TronGrid's USDT transfers of an account (other tokens left out).
pub fn parse_tron_transfers(payload: &Value) -> Result<Vec<Transfer>> {
    if payload["success"] != true || !payload["data"].is_array() {
        bail!("TronGrid transfer lookup unsuccessful");
    }
    Ok(trc20::parse_transfers(payload)
        .into_iter()
        .filter(|t| t.contract.is_empty() || t.contract == trc20::USDT_CONTRACT)
        .take(TRANSFERS)
        .collect())
}
/// toncenter's address information: the balance in nanotons and the state.
pub fn parse_ton_account(payload: &Value) -> Result<TonAccount> {
    if payload["ok"] != true {
        bail!("toncenter address lookup unsuccessful");
    }
    let result = &payload["result"];
    Ok(TonAccount {
        nano: units(&result["balance"]).context("toncenter balance unreadable")?,
        active: result["state"] == "active",
    })
}
/// toncenter's USDT wallet of an owner: its balance, 0 without one.
pub fn parse_jetton_balance(payload: &Value) -> Result<u128> {
    let wallets = payload["jetton_wallets"]
        .as_array()
        .context("toncenter answer without wallets")?;
    match wallets.first() {
        None => Ok(0),
        Some(wallet) => units(&wallet["balance"]).context("toncenter wallet balance unreadable"),
    }
}
/// toncenter's USDT transfers of an owner, newest first (aborted ones left
/// out).
pub fn parse_jetton_transfers(payload: &Value) -> Result<Vec<JettonTransfer>> {
    Ok(payload["jetton_transfers"]
        .as_array()
        .context("toncenter answer without transfers")?
        .iter()
        .filter(|t| t["transaction_aborted"] != true)
        .filter_map(|t| {
            Some(JettonTransfer {
                from: t["source"].as_str()?.to_owned(),
                to: t["destination"].as_str()?.to_owned(),
                amount: units(&t["amount"])?,
                at: t["transaction_now"].as_i64()?,
            })
        })
        .take(TRANSFERS)
        .collect())
}

// ---- the services ----------------------------------------------------------

/// Where the lookups ask (deployment settings, all optional; keys are
/// never logged or shown).
#[derive(Clone, Debug)]
pub struct Endpoints {
    /// QUOTE_API_BASE: OKX (OTC offers, spot prices and the spot list).
    pub okx: String,
    /// TRON_API_BASE, TRON_API_KEY: TronGrid, shared with paid cloning.
    pub tron: String,
    pub tron_key: Option<String>,
    /// TON_API_BASE, TON_API_KEY: toncenter.
    pub ton: String,
    pub ton_key: Option<String>,
}
impl Endpoints {
    pub fn new(
        okx: Option<&str>,
        tron: Option<&str>,
        tron_key: Option<&str>,
        ton: Option<&str>,
        ton_key: Option<&str>,
    ) -> Result<Self> {
        let base = |name: &str, value: Option<&str>, default: &str| -> Result<String> {
            let value = value
                .map(|v| v.trim().trim_end_matches('/'))
                .filter(|v| !v.is_empty())
                .unwrap_or(default);
            if !crate::moderation::ai::valid_base(value) {
                bail!("{name} must be an http(s) address without credentials, query or fragment");
            }
            Ok(value.to_owned())
        };
        let key = |value: Option<&str>| {
            value
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(str::to_owned)
        };
        Ok(Self {
            okx: base("QUOTE_API_BASE", okx, OKX)?,
            tron: base("TRON_API_BASE", tron, trc20::TRONGRID)?,
            tron_key: key(tron_key),
            ton: base("TON_API_BASE", ton, TONCENTER)?,
            ton_key: key(ton_key),
        })
    }
    pub fn from_env() -> Result<Self> {
        let var = crate::config::optional;
        Self::new(
            var("QUOTE_API_BASE").as_deref(),
            var("TRON_API_BASE").as_deref(),
            var("TRON_API_KEY").as_deref(),
            var("TON_API_BASE").as_deref(),
            var("TON_API_KEY").as_deref(),
        )
    }
}
struct Http {
    client: reqwest::Client,
    endpoints: Endpoints,
    /// When toncenter was last asked: its requests are spaced out.
    ton_last: tokio::sync::Mutex<Option<Instant>>,
}
impl Http {
    fn new(endpoints: Endpoints) -> Result<Self> {
        // No idle connections: lookups are occasional, and a pooled
        // connection would outlive the runtime that opened it.
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(8))
            .redirect(reqwest::redirect::Policy::none())
            .pool_max_idle_per_host(0)
            .build()?;
        Ok(Self {
            client,
            endpoints,
            ton_last: tokio::sync::Mutex::new(None),
        })
    }
    /// A GET of `base` and `path`; `name` stands for the request in errors
    /// (which are logged): a path holding an address is not named by it.
    async fn get(
        &self,
        name: &str,
        base: &str,
        path: &str,
        query: &[(&str, &str)],
        headers: &[(&str, &str)],
        limit: usize,
    ) -> Result<Value> {
        let mut url = url::Url::parse(&format!("{base}{path}"))
            .map_err(|_| anyhow!("{name}: address unusable"))?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let mut request = self.client.get(url);
        for (header, value) in headers {
            request = request.header(*header, *value);
        }
        self.read(name, request, limit).await
    }
    /// Send `request` and read its JSON answer, at most `limit` bytes.
    async fn read(
        &self,
        name: &str,
        request: reqwest::RequestBuilder,
        limit: usize,
    ) -> Result<Value> {
        let mut response = request
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|e| {
                anyhow!(
                    "{name}: {}",
                    if e.is_timeout() {
                        "timed out"
                    } else if e.is_connect() {
                        "cannot connect"
                    } else {
                        "request failed"
                    }
                )
            })?;
        if !response.status().is_success() {
            bail!("{name}: HTTP {}", response.status().as_u16());
        }
        if response.content_length().is_some_and(|n| n > limit as u64) {
            bail!("{name}: answer too large");
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| anyhow!("{name}: answer interrupted"))?
        {
            if bytes.len().saturating_add(chunk.len()) > limit {
                bail!("{name}: answer too large");
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| anyhow!("{name}: answer is not JSON"))
    }
    async fn okx(&self, path: &str, query: &[(&str, &str)], limit: usize) -> Result<Value> {
        self.get(
            path,
            &self.endpoints.okx,
            path,
            query,
            &[("User-Agent", BROWSER)],
            limit,
        )
        .await
    }
    async fn quotes(&self) -> Result<Vec<Quote>> {
        // The OKX web page's own offer list (not a published API; z0.py).
        let payload = self
            .okx(
                "/v3/c2c/tradingOrders/books",
                &[
                    ("side", "sell"),
                    ("baseCurrency", "usdt"),
                    ("quoteCurrency", "cny"),
                    ("paymentMethod", "alipay"),
                    ("userType", "all"),
                    ("showTrade", "false"),
                    ("showFollow", "false"),
                    ("showAlreadyTraded", "false"),
                    ("isAbleFilter", "false"),
                ],
                RESPONSE_LIMIT,
            )
            .await?;
        parse_quotes(&payload)
    }
    async fn ticker(&self, code: &str) -> Result<Ticker> {
        let pair = format!("{code}-USDT");
        let payload = self
            .okx(
                "/api/v5/market/ticker",
                &[("instId", pair.as_str())],
                RESPONSE_LIMIT,
            )
            .await?;
        parse_ticker(&payload)
    }
    async fn coins(&self) -> Result<HashSet<String>> {
        let payload = self
            .okx(
                "/api/v5/public/instruments",
                &[("instType", "SPOT")],
                LIST_LIMIT,
            )
            .await?;
        parse_coins(&payload)
    }
    fn tron_key(&self) -> Vec<(&str, &str)> {
        let key = self.endpoints.tron_key.as_deref();
        key.map(|k| ("TRON-PRO-API-KEY", k)).into_iter().collect()
    }
    /// A TronGrid GET; `name` stands for it in errors (its paths hold the
    /// address).
    async fn trongrid(&self, name: &str, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let headers = self.tron_key();
        self.get(
            name,
            &self.endpoints.tron,
            path,
            query,
            &headers,
            RESPONSE_LIMIT,
        )
        .await
    }
    /// The USDT an address holds, asked of the token contract itself
    /// (`balanceOf`, a constant call that changes nothing): for an address
    /// TronGrid keeps no account of.
    async fn usdt_balance(&self, address: &str) -> Result<u128> {
        let name = "trongrid balanceOf";
        let parameter = balance_of_parameter(address).context("not a TRON address")?;
        // The caller is the contract: it has an account on chain, which a
        // node may ask of a call's caller.
        let body = json!({"owner_address":trc20::USDT_CONTRACT,"contract_address":trc20::USDT_CONTRACT,
            "function_selector":"balanceOf(address)","parameter":parameter,"visible":true});
        let url = url::Url::parse(&format!(
            "{}/wallet/triggerconstantcontract",
            self.endpoints.tron
        ))
        .map_err(|_| anyhow!("{name}: address unusable"))?;
        let mut request = self.client.post(url).json(&body);
        for (header, value) in self.tron_key() {
            request = request.header(header, value);
        }
        parse_usdt_balance(&self.read(name, request, RESPONSE_LIMIT).await?)
    }
    /// Balances and transfers are asked side by side (and the USDT held
    /// of the token contract when TronGrid has no account); a part that
    /// fails leaves the report incomplete (cached briefly).
    async fn tron(&self, address: &str) -> Result<(TronReport, bool)> {
        let limit = TRANSFERS.to_string();
        let account_path = format!("/v1/accounts/{address}");
        let transfers_path = format!("/v1/accounts/{address}/transactions/trc20");
        let recent = [
            ("limit", limit.as_str()),
            ("contract_address", trc20::USDT_CONTRACT),
            ("only_confirmed", "true"),
        ];
        let (account, transfers) = tokio::join!(
            self.trongrid("trongrid account", &account_path, &[]),
            self.trongrid("trongrid transfers", &transfers_path, &recent)
        );
        let mut account = parse_tron_account(&account?)?;
        let transfers = transfers.and_then(|payload| parse_tron_transfers(&payload));
        if let Err(error) = &transfers {
            tracing::warn!(error = %error, "TRON transfers lookup failed");
        }
        if account.usdt.is_none() {
            // USDT received without TRX leaves an address not activated:
            // no account, yet a balance and transfers.
            match self.usdt_balance(address).await {
                Ok(usdt) => account.usdt = Some(usdt),
                Err(error) => tracing::warn!(error = %error, "TRON USDT balance lookup failed"),
            }
        }
        let complete = transfers.is_ok() && account.usdt.is_some();
        Ok((
            TronReport {
                account,
                transfers: transfers.ok(),
            },
            complete,
        ))
    }
    /// One toncenter request, spaced from the last (about one a second
    /// without a key).
    async fn toncenter(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        {
            let mut last = self.ton_last.lock().await;
            let pace = if self.endpoints.ton_key.is_some() {
                TON_PACE_KEYED
            } else {
                TON_PACE
            };
            if let Some(previous) = *last {
                let wait = pace.saturating_sub(previous.elapsed());
                if !wait.is_zero() {
                    tokio::time::sleep(wait).await;
                }
            }
            *last = Some(Instant::now());
        }
        let key = self.endpoints.ton_key.as_deref();
        let headers: Vec<(&str, &str)> = key.map(|k| ("X-API-Key", k)).into_iter().collect();
        // The address goes in the query, never in the path (or the errors).
        self.get(
            path,
            &self.endpoints.ton,
            path,
            query,
            &headers,
            RESPONSE_LIMIT,
        )
        .await
    }
    async fn ton(&self, address: &TonAddress) -> Result<(TonReport, bool)> {
        let raw = address.raw();
        let limit = TRANSFERS.to_string();
        let account = parse_ton_account(
            &self
                .toncenter("/api/v2/getAddressInformation", &[("address", &raw)])
                .await?,
        )?;
        let usdt = self
            .toncenter(
                "/api/v3/jetton/wallets",
                &[
                    ("owner_address", raw.as_str()),
                    ("jetton_address", TON_USDT),
                    ("limit", "1"),
                ],
            )
            .await
            .and_then(|payload| parse_jetton_balance(&payload));
        let transfers = self
            .toncenter(
                "/api/v3/jetton/transfers",
                &[
                    ("owner_address", raw.as_str()),
                    ("jetton_master", TON_USDT),
                    ("limit", limit.as_str()),
                    ("sort", "desc"),
                ],
            )
            .await
            .and_then(|payload| parse_jetton_transfers(&payload));
        for error in [usdt.as_ref().err(), transfers.as_ref().err()]
            .into_iter()
            .flatten()
        {
            tracing::warn!(error = %error, "TON jetton lookup failed");
        }
        let complete = usdt.is_ok() && transfers.is_ok();
        Ok((
            TonReport {
                account,
                usdt: usdt.ok(),
                transfers: transfers.ok(),
            },
            complete,
        ))
    }
}

/// A remembered answer: until when, fetched when, and the value (`None`:
/// the lookup failed).
struct Entry<T> {
    until: i64,
    at: i64,
    value: Option<Arc<T>>,
}
type Cache<T> = Mutex<HashMap<String, Entry<T>>>;
fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}
#[derive(Default)]
struct CoinList {
    list: Option<(i64, Arc<HashSet<String>>)>,
    retry_at: i64,
}
/// The services behind a cache: answers are reused for a while (failures
/// briefly), and at most `SLOTS` lookups talk to the services at once,
/// each waiting at most `slot_wait` for its turn.
pub struct Lookup {
    http: Option<Http>,
    slots: Semaphore,
    slot_wait: Duration,
    /// How long a job looks up before it answers with the failure.
    pub answer_within: Duration,
    quotes: Cache<Vec<Quote>>,
    tickers: Cache<Ticker>,
    tron: Cache<TronReport>,
    ton: Cache<TonReport>,
    coins: Mutex<CoinList>,
    /// Held while the code list is fetched: one fetch at a time.
    coins_load: tokio::sync::Mutex<()>,
}
impl Lookup {
    pub fn new(endpoints: Endpoints) -> Result<Self> {
        Ok(Self::with(Some(Http::new(endpoints)?)))
    }
    /// Every lookup fails (the deployment's endpoints were refused).
    pub fn unavailable() -> Self {
        Self::with(None)
    }
    fn with(http: Option<Http>) -> Self {
        Self {
            http,
            slots: Semaphore::new(SLOTS),
            slot_wait: SLOT_WAIT,
            answer_within: ANSWER_WITHIN,
            quotes: Mutex::default(),
            tickers: Mutex::default(),
            tron: Mutex::default(),
            ton: Mutex::default(),
            coins: Mutex::default(),
            coins_load: tokio::sync::Mutex::new(()),
        }
    }
    /// Other time limits than `SLOT_WAIT` and `ANSWER_WITHIN` (tests).
    pub fn with_waits(mut self, slot_wait: Duration, answer_within: Duration) -> Self {
        self.slot_wait = slot_wait;
        self.answer_within = answer_within;
        self
    }
    fn http(&self) -> Result<&Http> {
        self.http
            .as_ref()
            .context("lookup endpoints are not configured")
    }
    /// One of the `SLOTS`, waited for at most `slot_wait`.
    async fn slot(&self) -> Result<tokio::sync::SemaphorePermit<'_>> {
        match tokio::time::timeout(self.slot_wait, self.slots.acquire()).await {
            Ok(Ok(slot)) => Ok(slot),
            Ok(Err(_)) => Err(anyhow!("lookup slots closed")),
            Err(_) => Err(anyhow!(
                "no lookup slot within {}s",
                self.slot_wait.as_secs_f32()
            )),
        }
    }
    /// The remembered answer to `key`, when still kept (`Some(None)`: a
    /// failure).
    fn cached<T>(cache: &Cache<T>, key: &str, at: i64) -> Option<Option<Fetched<T>>> {
        locked(cache)
            .get(key)
            .filter(|entry| entry.until > at)
            .map(|entry| entry.value.clone().map(|value| (value, entry.at)))
    }
    async fn remember<T, F>(
        &self,
        cache: &Cache<T>,
        what: &str,
        key: &str,
        at: i64,
        keep: i64,
        fetch: F,
    ) -> Option<Fetched<T>>
    where
        F: Future<Output = Result<(T, bool)>>,
    {
        if let Some(kept) = Self::cached(cache, key, at) {
            return kept;
        }
        let result = match self.slot().await {
            Ok(_slot) => {
                // Asked meanwhile by a lookup that had the slot first.
                if let Some(kept) = Self::cached(cache, key, at) {
                    return kept;
                }
                fetch.await
            }
            Err(error) => Err(error),
        };
        let (value, keep) = match result {
            Ok((value, complete)) => (
                Some(Arc::new(value)),
                if complete {
                    keep
                } else {
                    FAILURE_CACHE_SECONDS
                },
            ),
            Err(error) => {
                tracing::warn!(lookup = what, error = %error, "lookup failed");
                (None, FAILURE_CACHE_SECONDS)
            }
        };
        let mut cache = locked(cache);
        if cache.len() >= CACHE_ENTRIES
            && !cache.contains_key(key)
            && let Some(oldest) = cache
                .iter()
                .min_by_key(|(_, entry)| entry.until)
                .map(|(key, _)| key.clone())
        {
            cache.remove(&oldest);
        }
        cache.insert(
            key.to_owned(),
            Entry {
                until: at + keep,
                at,
                value: value.clone(),
            },
        );
        value.map(|value| (value, at))
    }
    /// The lowest OKX OTC Alipay offers.
    pub async fn quotes(&self, at: i64) -> Option<Fetched<Vec<Quote>>> {
        self.remember(
            &self.quotes,
            "okx otc",
            "alipay",
            at,
            QUOTE_CACHE_SECONDS,
            async { Ok((self.http()?.quotes().await?, true)) },
        )
        .await
    }
    /// OKX's day on `{code}-USDT`.
    pub async fn ticker(&self, code: &str, at: i64) -> Option<Fetched<Ticker>> {
        self.remember(
            &self.tickers,
            "okx ticker",
            code,
            at,
            PRICE_CACHE_SECONDS,
            async { Ok((self.http()?.ticker(code).await?, true)) },
        )
        .await
    }
    pub async fn tron(&self, address: &str, at: i64) -> Option<Fetched<TronReport>> {
        self.remember(
            &self.tron,
            "trongrid",
            address,
            at,
            ADDRESS_CACHE_SECONDS,
            async { self.http()?.tron(address).await },
        )
        .await
    }
    pub async fn ton(&self, address: &TonAddress, at: i64) -> Option<Fetched<TonReport>> {
        self.remember(
            &self.ton,
            "toncenter",
            &address.raw(),
            at,
            ADDRESS_CACHE_SECONDS,
            async { self.http()?.ton(address).await },
        )
        .await
    }
    /// The code list without fetching, when it is fresh or its last fetch
    /// failed moments ago (`Some(None)`: never fetched).
    fn kept_coins(&self, at: i64) -> Option<Option<Arc<HashSet<String>>>> {
        let coins = locked(&self.coins);
        if let Some((fetched, list)) = &coins.list
            && at - fetched < SYMBOLS_CACHE_SECONDS
        {
            return Some(Some(list.clone()));
        }
        (coins.retry_at > at).then(|| coins.list.as_ref().map(|(_, list)| list.clone()))
    }
    /// The codes OKX trades against USDT, fetched again after six hours;
    /// while a refresh fails the last list stays in use. One fetch at a
    /// time: the others wait for it and read its list.
    pub async fn coins(&self, at: i64) -> Option<Arc<HashSet<String>>> {
        if let Some(kept) = self.kept_coins(at) {
            return kept;
        }
        let _loading = self.coins_load.lock().await;
        if let Some(kept) = self.kept_coins(at) {
            return kept;
        }
        let result = match self.http() {
            Ok(http) => match self.slot().await {
                Ok(_slot) => http.coins().await,
                Err(error) => Err(error),
            },
            Err(error) => Err(error),
        };
        let mut coins = locked(&self.coins);
        match result {
            Ok(list) => coins.list = Some((at, Arc::new(list))),
            Err(error) => {
                tracing::warn!(error = %error, "OKX spot list lookup failed");
                coins.retry_at = at + FAILURE_CACHE_SECONDS;
            }
        }
        coins.list.as_ref().map(|(_, list)| list.clone())
    }
    /// The code list as last fetched, without asking (`None` before the
    /// first fetch).
    pub fn known_coins(&self) -> Option<Arc<HashSet<String>>> {
        locked(&self.coins)
            .list
            .as_ref()
            .map(|(_, list)| list.clone())
    }
    /// Fetch the code list in the background while it is not known (a
    /// message is never held up for it); not while a fetch runs or a
    /// failure is fresh, nor without endpoints.
    pub fn warm_coins(&'static self, at: i64) {
        if self.http.is_none()
            || self.known_coins().is_some()
            || self.kept_coins(at).is_some()
            || self.coins_load.try_lock().is_err()
        {
            return;
        }
        tokio::spawn(async move {
            self.coins(at).await;
        });
    }
}

static GLOBAL: OnceLock<Lookup> = OnceLock::new();
/// The process-wide lookups, set up from the environment on first use; with
/// endpoints refused every lookup answers with its failure.
pub fn global() -> &'static Lookup {
    GLOBAL.get_or_init(|| {
        Endpoints::from_env()
            .and_then(Lookup::new)
            .unwrap_or_else(|error| {
                tracing::error!(error = %error, "lookup endpoints rejected; lookups will fail");
                Lookup::unavailable()
            })
    })
}
/// Install the lookups explicitly (tests, or before the first use).
pub fn set_global(lookup: Lookup) -> bool {
    GLOBAL.set(lookup).is_ok()
}
