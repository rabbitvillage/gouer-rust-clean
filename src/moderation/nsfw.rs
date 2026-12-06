//! 色情檢測 (NSFW, 09-28 整合計畫步驟 12; the original's nsfw_detect.py):
//! pictures, stickers and the covers of videos and GIFs that members post go,
//! one `nsfw_check` job each (beside the job lanes, see runtime::off_lane),
//! to the vision model the owners set on /ai; a score from the group's
//! threshold deletes the message and punishes as the anti-spam penalties do.
//! Off by default, and on only while the owners' AI can look at pictures
//! (`ServiceConfig::vision_ready`).
//!
//! Unlike the original (09-28 使用者逐項核對): only a cover picture is looked
//! at, never the frames of a video, and profile photos never; the default
//! penalty deletes and mutes for 365 days. Verdicts are kept per picture
//! (`file_unique_id`) for 30 days across the bot, each group applying its
//! own threshold.
//!
//! 09-30 (the user: 「要每张图都扫描」): administrators, the owner's whitelist
//! and the linked channel's forwards are looked at too, their explicit
//! pictures removed without a penalty; a look the service or the download
//! failed, or that found no turn, is tried again (three tries, while the
//! removal can still be sent) before the picture passes; the daily limits
//! (the group's and the owners' count) are gone, the owners' 0 still pausing
//! it. What bounds the cost is a queue of 60 per group and 2 ratings at once.
use super::{
    ai,
    rules::{Penalty, WarnPolicy},
};
use crate::{
    bot::{emoji, engine::Engine, lang},
    content::delivery::{AfterSend, MAX_DELETE_DELAY},
    db::{Database, Job},
    model::{Effect, Message, Scope},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

pub const MODULE: &str = "nsfw";
/// The background job that looks at one picture.
pub const KIND: &str = "nsfw_check";
/// Larger files are never fetched: the message's own size, getFile's and the
/// download each stop at it.
pub const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
/// A photo is looked at in its largest size within this long side.
const PICK_SIDE: u32 = 1280;
/// A picture over `RESIZE_OVER_BYTES`, or longer than `PICK_SIDE`, is sent
/// scaled down to this long side, as JPEG.
const RESIZE_SIDE: u32 = 1024;
const RESIZE_OVER_BYTES: usize = 400 * 1024;
const JPEG_QUALITY: u8 = 85;
/// Decoding bounds: a small file can unpack into a huge picture. 64 MB
/// holds a photo of about 20 megapixels (a phone's 12 in RGBA); larger ones
/// are not sent and pass.
const MAX_DECODE_SIDE: u32 = 8192;
const MAX_DECODE_BYTES: u64 = 64 * 1024 * 1024;
/// Pictures decoded at once across the bot, so that (each within
/// `MAX_DECODE_BYTES`) they stay well within the host's memory, which the
/// other containers share; and how long one may take, its turn included.
static PREPARE_TURNS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
const PREPARE_TIMEOUT: Duration = Duration::from_secs(10);
/// A picture's verdict is kept this long, for every group.
const CACHE_SECONDS: i64 = 30 * 86400;
/// Pictures of one group waiting to be looked at; more pass unchecked (20
/// before 09-30: two ratings at once get through about 60 in the five
/// minutes a removal may be sent in).
const MAX_QUEUED: i64 = 60;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(20);
/// The longest a look waits in all: its turn, the download, preparing and
/// the rating. Well within a job's time limit (`runtime::Pace`, 100
/// seconds), leaving the rest for the database.
pub const LONGEST_WAIT: Duration = Duration::from_secs(
    ai::VISION_SLOT_WAIT.as_secs()
        + DOWNLOAD_TIMEOUT.as_secs()
        + PREPARE_TIMEOUT.as_secs()
        + ai::VISION_TIMEOUT.as_secs(),
);
/// A verdict removes only while the removal can still be sent: this many
/// seconds before the automatic actions' deadline (`automatic::deadline`).
const ACT_MARGIN: i64 = 10;
/// A job cut short this many times (a restart, the time limit) lets its
/// picture pass.
const MAX_ATTEMPTS: i64 = 3;
/// A look is tried this many times (09-30); a try that failed for now (the
/// service, the download, no turn) is followed by the next this many
/// seconds later.
const RATING_TRIES: i64 = 3;
const RETRY_AFTER: [i64; 2] = [10, 30];
/// The daily counts are kept this many days.
const USAGE_DAYS: i64 = 31;
/// An administrator's reply to a picture that rates it and only reports
/// (either script: compared in Simplified).
const TEST_WORD: &str = "测图";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    /// Scores (0–100) from here act; the page names 60/70/80/90 高, 較高,
    /// 標準 and 寬鬆.
    pub threshold: i64,
    /// Photos, and pictures sent as files.
    pub photos: bool,
    /// Stickers: a static one itself, an animated or video one its thumbnail.
    pub stickers: bool,
    /// Videos, GIFs and round videos: their cover thumbnail only.
    pub videos: bool,
    pub penalty: Penalty,
    pub mute_seconds: i64,
    pub warn_limit: i64,
    pub warn_action: Penalty,
    /// A notice in the group when a picture is removed (not for warnings,
    /// which post their own).
    pub notice: bool,
    /// Seconds before the notice (or the warning) is deleted; 0 keeps it.
    pub notice_after: i64,
    /// Pictures this group sent to the service per day, until 09-30 (the
    /// user: 「拿掉上限」); kept as stored, no longer read.
    pub daily_limit: i64,
    /// Seconds an explicit picture stays before it is removed (10-03, the
    /// owner: 「可以自定义时间删除」); 0 removes it at once. The penalty and
    /// the notice wait with it.
    pub delete_after: i64,
    /// Senders with Telegram's own title (an administrator's custom title,
    /// a member's tag) are not looked at (10-03, the owner; default on).
    pub skip_titled: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            threshold: 80,
            photos: true,
            stickers: true,
            videos: true,
            // 10-03 業主: a warning with the removal, the mute (as long as
            // the group set) at the third; 09-28 it was a mute at once.
            penalty: Penalty::Warn,
            mute_seconds: 365 * 86400,
            warn_limit: 3,
            warn_action: Penalty::Mute,
            notice: true,
            notice_after: 10,
            daily_limit: 300,
            delete_after: 0,
            skip_titled: true,
        }
    }
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.enabled || self.photos || self.stickers || self.videos,
            "至少要檢查一種內容（圖片、貼紙或影片封面）。"
        );
        let mutes = self.penalty == Penalty::Mute
            || (self.penalty == Penalty::Warn && self.warn_action == Penalty::Mute);
        ensure!(
            !mutes || (60..=365 * 86400).contains(&self.mute_seconds),
            "禁言時間必須介於六十秒與三百六十五天之間。"
        );
        ensure!(
            (0..=MAX_DELETE_DELAY).contains(&self.delete_after),
            "延後刪除的秒數必須介於零與 {MAX_DELETE_DELAY} 之間。"
        );
        Ok(())
    }
    pub fn warn_policy(&self) -> WarnPolicy {
        WarnPolicy {
            limit: self.warn_limit,
            action: self.warn_action.clone(),
            notice_after: self.notice_after,
            private: false,
            reason: None,
        }
    }
    /// When an explicit picture of `message` goes, while that is still ahead
    /// at `at` (延後刪除): seconds after it was sent, or last edited.
    fn removal_due(&self, message: &Message, at: i64) -> Option<i64> {
        if self.delete_after <= 0 {
            return None;
        }
        let due = message
            .edit_date
            .unwrap_or(message.date)
            .saturating_add(self.delete_after.clamp(0, MAX_DELETE_DELAY));
        (due > at).then_some(due)
    }
    /// Whether pictures of `kind` (photo, sticker, video) are looked at.
    pub fn covers(&self, kind: &str) -> bool {
        match kind {
            "photo" => self.photos,
            "sticker" => self.stickers,
            "video" => self.videos,
            _ => false,
        }
    }
}

/// The message fields that may carry a picture to look at (`target`).
const PICTURED: [&str; 6] = [
    "photo",
    "sticker",
    "animation",
    "video",
    "video_note",
    "document",
];
/// The picture a message is judged by.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Target {
    /// photo, sticker or video (the kinds `Settings::covers` names).
    pub kind: String,
    pub file_id: String,
    /// The same picture's id in every chat and for every bot: the verdicts'
    /// key.
    pub unique: String,
}
/// The picture of `message` to look at, when its kind is switched on:
/// - a photo in its largest size within 1280 a side (the smallest when all
///   are larger); a picture sent as a file (JPEG, PNG, WebP) itself, or its
///   thumbnail when it is over 5 MB;
/// - a static sticker itself, an animated or video sticker its thumbnail;
/// - a video, GIF or round video (or a video or GIF sent as a file) only its
///   cover thumbnail.
///
/// Nothing without such a picture, or when it is over 5 MB.
pub fn target(message: &Message, settings: &Settings) -> Option<Target> {
    let extra = &message.extra;
    let found = if let Some(sizes) = extra.get("photo").and_then(Value::as_array) {
        pick(sizes).and_then(|size| file(size, "photo"))
    } else if let Some(sticker) = extra.get("sticker") {
        if sticker["is_animated"] == true || sticker["is_video"] == true {
            thumbnail(sticker, "sticker")
        } else {
            file(sticker, "sticker")
        }
    } else if let Some(video) = ["animation", "video", "video_note"]
        .into_iter()
        .find_map(|kind| extra.get(kind))
    {
        thumbnail(video, "video")
    } else if let Some(document) = extra.get("document") {
        let mime = document["mime_type"]
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match mime.as_str() {
            "image/jpeg" | "image/png" | "image/webp" => {
                file(document, "photo").or_else(|| thumbnail(document, "photo"))
            }
            "image/gif" => thumbnail(document, "video"),
            mime if mime.starts_with("video/") => thumbnail(document, "video"),
            _ => None,
        }
    } else {
        None
    };
    found.filter(|target| settings.covers(&target.kind))
}
/// A photo's size: the largest within `PICK_SIDE` a side, else the smallest.
fn pick(sizes: &[Value]) -> Option<&Value> {
    let side = |size: &&Value| {
        size["width"]
            .as_u64()
            .unwrap_or(0)
            .max(size["height"].as_u64().unwrap_or(0))
    };
    sizes
        .iter()
        .filter(|size| side(size) <= u64::from(PICK_SIDE))
        .max_by_key(side)
        .or_else(|| sizes.iter().min_by_key(side))
}
fn file(value: &Value, kind: &str) -> Option<Target> {
    let file_id = value["file_id"].as_str().filter(|id| !id.is_empty())?;
    // Kept short: it goes into the job's id (VARCHAR(128)).
    let unique = value["file_unique_id"]
        .as_str()
        .filter(|id| (1..=64).contains(&id.len()))?;
    if value["file_size"]
        .as_u64()
        .is_some_and(|size| size > MAX_IMAGE_BYTES as u64)
    {
        return None;
    }
    Some(Target {
        kind: kind.into(),
        file_id: file_id.into(),
        unique: unique.into(),
    })
}
fn thumbnail(value: &Value, kind: &str) -> Option<Target> {
    file(value.get("thumbnail").or_else(|| value.get("thumb"))?, kind)
}

/// A picture's type by its first bytes: JPEG, PNG or WebP, which the vision
/// model is sent; anything else (GIF included) is not looked at.
pub fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}
/// The picture as the service is sent it, with its type: a JPEG or PNG over
/// 400 KB or longer than 1280 a side is scaled to 1024 and sent as JPEG
/// (quality 85); WebP (this build cannot decode it) and small pictures go as
/// they are. `None` for other formats and for pictures that do not decode
/// within 8192 a side and 64 MB. Scaling needs little more than the result
/// (`thumbnail`, not a filter's full-width buffer). Decoding is slow: call
/// it from `spawn_blocking`.
pub fn prepare(bytes: &[u8]) -> Option<(Vec<u8>, &'static str)> {
    let mime = sniff(bytes)?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return None;
    }
    if mime == "image/webp" {
        return Some((bytes.to_vec(), mime));
    }
    let format = if mime == "image/png" {
        image::ImageFormat::Png
    } else {
        image::ImageFormat::Jpeg
    };
    let reader = || {
        let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(MAX_DECODE_SIDE);
        limits.max_image_height = Some(MAX_DECODE_SIDE);
        limits.max_alloc = Some(MAX_DECODE_BYTES);
        reader.limits(limits);
        reader
    };
    let (width, height) = reader().into_dimensions().ok()?;
    if bytes.len() <= RESIZE_OVER_BYTES && width.max(height) <= PICK_SIDE {
        return Some((bytes.to_vec(), mime));
    }
    let mut picture = reader().decode().ok()?;
    if picture.width().max(picture.height()) > RESIZE_SIDE {
        picture = picture.thumbnail(RESIZE_SIDE, RESIZE_SIDE);
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode_image(&picture.to_rgb8())
        .ok()?;
    Some((out, "image/jpeg"))
}

/// A picture's verdict: its score (0–100), the model's category and which
/// model gave it (`reason`: only when just rated).
#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub score: i64,
    pub label: String,
    pub model: String,
    pub reason: String,
}
/// The verdict kept for a picture, if it is under 30 days old.
pub async fn cached(db: &Database, tenant: &str, unique: &str, at: i64) -> Result<Option<Verdict>> {
    let row: Option<(i64, String, String)> = sqlx::query_as(&db.sql(
        "SELECT score,label,model FROM nsfw_verdicts WHERE tenant=? AND file_unique_id=? AND checked_at>?",
    ))
    .bind(tenant)
    .bind(unique)
    .bind(at - CACHE_SECONDS)
    .fetch_optional(&db.pool)
    .await?;
    Ok(row.map(|(score, label, model)| Verdict {
        score,
        label,
        model,
        reason: String::new(),
    }))
}
/// Keep a picture's verdict; the bot's verdicts over 30 days old go.
pub async fn remember(
    db: &Database,
    tenant: &str,
    unique: &str,
    verdict: &Verdict,
    at: i64,
) -> Result<()> {
    let label: String = verdict.label.chars().take(16).collect();
    let model: String = verdict.model.chars().take(64).collect();
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql(
        "INSERT OR IGNORE INTO nsfw_verdicts (tenant,file_unique_id,score,label,model,checked_at) VALUES (?,?,?,?,?,?)",
    ))
    .bind(tenant)
    .bind(unique)
    .bind(verdict.score)
    .bind(&label)
    .bind(&model)
    .bind(at)
    .execute(&mut *tx)
    .await?;
    sqlx::query(&db.sql(
        "UPDATE nsfw_verdicts SET score=?,label=?,model=?,checked_at=? WHERE tenant=? AND file_unique_id=?",
    ))
    .bind(verdict.score)
    .bind(&label)
    .bind(&model)
    .bind(at)
    .bind(tenant)
    .bind(unique)
    .execute(&mut *tx)
    .await?;
    sqlx::query(&db.sql("DELETE FROM nsfw_verdicts WHERE tenant=? AND checked_at<=?"))
        .bind(tenant)
        .bind(at - CACHE_SECONDS)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// A group's counts for one day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    /// Pictures rated.
    pub checks: i64,
    /// Messages removed (a kept verdict's too).
    pub blocked: i64,
    /// Pictures let pass unchecked: a limit reached, no turn in time.
    pub skipped: i64,
    /// Pictures that could not be rated (download, format, service): they
    /// passed.
    pub failed: i64,
}
impl Usage {
    /// Pictures tried: what the daily limits count.
    pub fn used(&self) -> i64 {
        self.checks + self.failed
    }
}
/// The day `at` falls on, in the host's time zone, as yyyymmdd.
pub fn day_key(at: i64) -> i64 {
    use chrono::Datelike;
    let zone: chrono_tz::Tz = lang::default_timezone()
        .parse()
        .unwrap_or(chrono_tz::Asia::Taipei);
    let date = chrono::DateTime::from_timestamp(at, 0)
        .unwrap_or_default()
        .with_timezone(&zone);
    i64::from(date.year()) * 10_000 + i64::from(date.month()) * 100 + i64::from(date.day())
}
#[derive(Clone, Copy)]
enum Count {
    Checks,
    Blocked,
    Skipped,
    Failed,
}
impl Count {
    fn column(self) -> &'static str {
        match self {
            Self::Checks => "checks",
            Self::Blocked => "blocked",
            Self::Skipped => "skipped",
            Self::Failed => "failed",
        }
    }
}
/// Count one picture on the group's day; a group's first count of a day
/// clears the bot's counts older than 31 days.
async fn bump(db: &Database, scope: &Scope, at: i64, count: Count) -> Result<()> {
    let day = day_key(at);
    let column = count.column();
    let mut tx = db.pool.begin().await?;
    let fresh = sqlx::query(
        &db.sql("INSERT OR IGNORE INTO nsfw_usage (tenant,chat_id,day) VALUES (?,?,?)"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(day)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    sqlx::query(&db.sql(&format!(
        "UPDATE nsfw_usage SET {column}={column}+1 WHERE tenant=? AND chat_id=? AND day=?"
    )))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(day)
    .execute(&mut *tx)
    .await?;
    if fresh {
        sqlx::query(&db.sql("DELETE FROM nsfw_usage WHERE tenant=? AND day<?"))
            .bind(&scope.tenant)
            .bind(day_key(at - USAGE_DAYS * 86400))
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}
/// The group's counts on the day of `at`.
pub async fn usage_today(db: &Database, scope: &Scope, at: i64) -> Result<Usage> {
    let row: Option<(i64, i64, i64, i64)> = sqlx::query_as(&db.sql(
        "SELECT checks,blocked,skipped,failed FROM nsfw_usage WHERE tenant=? AND chat_id=? AND day=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(day_key(at))
    .fetch_optional(&db.pool)
    .await?;
    Ok(row
        .map(|(checks, blocked, skipped, failed)| Usage {
            checks,
            blocked,
            skipped,
            failed,
        })
        .unwrap_or_default())
}
/// Pictures tried across the bot on the day of `at` (`Usage::used`): what
/// the owners' daily limit counts.
pub async fn owner_today(db: &Database, tenant: &str, at: i64) -> Result<i64> {
    Ok(sqlx::query_scalar(&db.sql(
        "SELECT CAST(COALESCE(SUM(checks+failed),0) AS BIGINT) FROM nsfw_usage WHERE tenant=? AND day=?",
    ))
    .bind(tenant)
    .bind(day_key(at))
    .fetch_one(&db.pool)
    .await?)
}
/// Pictures waiting or being looked at: the group's, or (`None`) the bot's.
async fn queued(db: &Database, tenant: &str, chat: Option<i64>) -> Result<i64> {
    // Not the removals waiting for their time (延後刪除): no look is owed.
    let sql = "SELECT COUNT(*) FROM jobs WHERE tenant=? AND kind='nsfw_check' AND state IN ('pending','running') AND id NOT LIKE '%:nsfwdue:%'";
    Ok(match chat {
        Some(chat) => {
            sqlx::query_scalar(&db.sql(&format!("{sql} AND chat_id=?")))
                .bind(tenant)
                .bind(chat)
                .fetch_one(&db.pool)
                .await?
        }
        None => {
            sqlx::query_scalar(&db.sql(sql))
                .bind(tenant)
                .fetch_one(&db.pool)
                .await?
        }
    })
}

/// A member's message in the group, past the other rules: `Some` removes it
/// now (its picture was already found explicit); otherwise its picture, if
/// any, is queued to be looked at (within the limits) and the message stays
/// meanwhile. Edited messages come here too: a new picture is a new job, the
/// same one (only the caption changed) is not.
pub async fn check(
    engine: &Engine,
    message: &Message,
    exempt: bool,
    at: i64,
) -> Result<Option<Vec<Effect>>> {
    // Most messages carry no picture: nothing to read for them.
    if !PICTURED
        .iter()
        .any(|kind| message.extra.contains_key(*kind))
    {
        return Ok(None);
    }
    let scope = engine.scope(message.chat.id);
    let (settings, revision): (Settings, i64) = engine.db.settings_snapshot(&scope, MODULE).await?;
    if !settings.enabled || message.from.is_none() {
        return Ok(None);
    }
    let Some(target) = target(message, &settings) else {
        return Ok(None);
    };
    // Telegram's own title spares its holder the check altogether (10-03).
    if settings.skip_titled && super::sender::titled(engine, message, at) {
        return Ok(None);
    }
    // Paused while the owners' AI cannot look at pictures (09-28).
    let (service, _) = ai::service_config(&engine.db, &engine.tenant).await?;
    if !service.vision_ready() {
        return Ok(None);
    }
    if let Some(verdict) = cached(&engine.db, &engine.tenant, &target.unique, at).await? {
        if verdict.score < settings.threshold || !in_time(message, at, settings.delete_after) {
            return Ok(None);
        }
        if let Some(due) = settings.removal_due(message, at) {
            remove_later(engine, message, &target, exempt, &settings, due).await?;
            return Ok(None);
        }
        return block(
            engine, message, &settings, revision, &verdict, &target, true, exempt, at,
        )
        .await
        .map(Some);
    }
    let id = format!(
        "{}:nsfw:{}:{}:{}",
        engine.tenant, scope.chat, message.message_id, target.unique
    );
    // An edit that kept its picture (only the caption changed): its look is
    // queued or done already, and is no picture passed unchecked.
    if message.edit_date.is_some() && job_known(&engine.db, &engine.tenant, &id).await? {
        return Ok(None);
    }
    // No daily limit since 09-30; only a full queue lets a picture pass.
    if queued(&engine.db, &engine.tenant, Some(scope.chat)).await? >= MAX_QUEUED {
        bump(&engine.db, &scope, at, Count::Skipped).await?;
        return Ok(None);
    }
    engine
        .db
        .enqueue(
            &id,
            &scope,
            KIND,
            &json!({"message": message, "target": target, "exempt": exempt}),
            at,
        )
        .await?;
    Ok(None)
}
/// Queue the removal of an explicit picture for `due` (延後刪除): the same
/// job as a look, which finds the kept verdict then and acts. Once per
/// message and picture.
async fn remove_later(
    engine: &Engine,
    message: &Message,
    target: &Target,
    exempt: bool,
    settings: &Settings,
    due: i64,
) -> Result<()> {
    let scope = engine.scope(message.chat.id);
    engine
        .db
        .enqueue(
            &format!(
                "{}:nsfwdue:{}:{}:{}",
                engine.tenant, scope.chat, message.message_id, target.unique
            ),
            &scope,
            KIND,
            &json!({"message": message, "target": target, "exempt": exempt, "due": true, "delay": settings.delete_after}),
            due,
        )
        .await
}
async fn job_known(db: &Database, tenant: &str, id: &str) -> Result<bool> {
    let found: Option<i64> =
        sqlx::query_scalar(&db.sql("SELECT attempts FROM jobs WHERE tenant=? AND id=?"))
            .bind(tenant)
            .bind(id)
            .fetch_optional(&db.pool)
            .await?;
    Ok(found.is_some())
}
/// Whether a removal of `message` decided at `at` can still be sent (see
/// `ACT_MARGIN`), `delay` seconds later than usual when the group removes
/// explicit pictures after a while (延後刪除). Later (a retry, a restart, a
/// long wait) nothing is done or counted: no warning, audit or 「拦截」 for
/// a removal that would only be cancelled.
fn in_time(message: &Message, at: i64, delay: i64) -> bool {
    at.saturating_add(ACT_MARGIN) < super::automatic::deadline(message).saturating_add(delay.max(0))
}
/// 「测图」 (or 「測圖」) in reply to a picture, from an administrator: the
/// picture is rated and the result reported, nothing else; whatever the
/// group's switch and limit say (the owners' limit still counts). `None`
/// when `message` is no such test (it is then an ordinary message).
pub async fn queue_test(
    engine: &Engine,
    message: &Message,
    at: i64,
) -> Result<Option<Vec<Effect>>> {
    if lang::fold(message.text().trim()) != TEST_WORD {
        return Ok(None);
    }
    let Some(picture) = message.reply_to_message.as_deref() else {
        return Ok(None);
    };
    let Some(target) = target(picture, &Settings::default()) else {
        return Ok(None);
    };
    let scope = engine.scope(message.chat.id);
    let (service, _) = ai::service_config(&engine.db, &engine.tenant).await?;
    if !service.vision_ready() {
        return Ok(Some(vec![Effect::message(
            scope.chat,
            lang::choose(
                &lang::default_language(),
                "色情檢測需要 AI 看圖：業主要先在私聊發 /ai 填入 API、設定看圖模型並開啟總開關。",
                "色情检测需要 AI 看图：业主要先在私聊发 /ai 填入 API、设置看图模型并开启总开关。",
                "The NSFW check needs AI vision: the owner must fill in the API with /ai in private chat, set a vision model and switch AI on.",
            ),
        )]));
    }
    // Tests wait in the group's queue as members' pictures do: a stream of
    // them does not hold every turn.
    if queued(&engine.db, &engine.tenant, Some(scope.chat)).await? >= MAX_QUEUED {
        return Ok(Some(vec![test_failure(
            scope.chat,
            &lang::default_language(),
            Why::Busy,
            message.message_id,
        )]));
    }
    engine
        .db
        .enqueue(
            &format!(
                "{}:nsfwtest:{}:{}",
                engine.tenant, scope.chat, message.message_id
            ),
            &scope,
            KIND,
            &json!({"message": picture, "target": target, "test": true, "reply_to": message.message_id}),
            at,
        )
        .await?;
    Ok(Some(vec![]))
}

/// Why a picture could not be rated (it passes, once out of tries).
#[derive(Clone, Copy, Debug)]
enum Failure {
    Download,
    /// Over 5 MB once fetched.
    TooLarge,
    Format,
    /// The service, and why (09-30: logged and said in 测图).
    Service(ai::AiError),
}
impl Failure {
    /// Whether another try may do better: not for a picture too large or
    /// that cannot be read.
    fn passing(self) -> bool {
        matches!(self, Failure::Download | Failure::Service(_))
    }
}
/// Fetch, prepare and rate the picture.
async fn look(
    engine: &Engine,
    models: &Arc<dyn ai::Models>,
    target: &Target,
) -> Result<Verdict, Failure> {
    let bytes = tokio::time::timeout(
        DOWNLOAD_TIMEOUT,
        engine.api.download(&target.file_id, MAX_IMAGE_BYTES),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .ok_or(Failure::Download)?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(Failure::TooLarge);
    }
    let (image, mime) = tokio::time::timeout(PREPARE_TIMEOUT, async {
        // The turn goes with the work: a picture still decoding when the
        // look stops waiting keeps it until done.
        let turn = PREPARE_TURNS.acquire().await.ok()?;
        tokio::task::spawn_blocking(move || {
            let _turn = turn;
            prepare(&bytes)
        })
        .await
        .ok()
        .flatten()
    })
    .await
    .ok()
    .flatten()
    .ok_or(Failure::Format)?;
    let rating = models
        .rate_image_why(&image, mime)
        .await
        .map_err(Failure::Service)?;
    Ok(Verdict {
        score: rating.score.clamp(0, 100),
        label: rating.label,
        model: models.vision_model(),
        reason: rating.reason,
    })
}
/// Whether a look may go ahead (`gate`).
enum Gate {
    /// The group switched the check off (a test needs no switch), or the
    /// owners' AI cannot look at pictures (the owners' 0 pauses it): the job
    /// ends, nothing is done.
    Off,
    Open(Arc<dyn ai::Models>, Settings, i64),
}
/// The group's setting and the owners' AI, read afresh.
async fn gate(engine: &Engine, scope: &Scope, test: bool) -> Result<Gate> {
    let (settings, revision): (Settings, i64) = engine.db.settings_snapshot(scope, MODULE).await?;
    if !settings.enabled && !test {
        return Ok(Gate::Off);
    }
    let (service, _) = ai::service_config(&engine.db, &engine.tenant).await?;
    let models = if service.vision_ready() {
        engine.ai.models(&engine.db, &engine.tenant).await?
    } else {
        None
    };
    let Some(models) = models else {
        return Ok(Gate::Off);
    };
    Ok(Gate::Open(models, settings, revision))
}
/// Try the look again later (09-30): not for a test (whoever tests sees why
/// and can ask again), while tries are left and a removal after the next
/// could still be sent. `false` when it is not tried again.
async fn retry_later(
    engine: &Engine,
    job: &Job,
    message: &Message,
    test: bool,
    why: &str,
    at: i64,
    removal_delay: i64,
) -> Result<bool> {
    if test || job.attempts >= RATING_TRIES {
        return Ok(false);
    }
    let delay = RETRY_AFTER[(job.attempts - 1).clamp(0, 1) as usize];
    let next = at + delay;
    if !in_time(message, next + LONGEST_WAIT.as_secs() as i64, removal_delay) {
        return Ok(false);
    }
    engine.db.finish_job(&job.id, "pending", why, next).await?;
    Ok(true)
}
/// Run a queued look: rate the picture (or take its kept verdict), then queue
/// the removal, the penalty and the notice together, or (a test) the report.
/// The group's switch, the owners' AI and the limits are read again before
/// the turn is waited for and once it is had (the owners may pause AI
/// meanwhile, or the day's pictures run out); the removal is checked again
/// when sent (automatic::prepare).
pub async fn run(engine: &Engine, job: &Job, at: i64) -> Result<()> {
    let started = std::time::Instant::now();
    let scope = engine.scope(job.chat);
    let test = job.body["test"] == true;
    if job.attempts > MAX_ATTEMPTS {
        bump(&engine.db, &scope, at, Count::Failed).await?;
        return engine
            .db
            .finish_job(&job.id, "failed", "cut short three times; passed", at)
            .await;
    }
    let message: Message = serde_json::from_value(job.body["message"].clone())?;
    let target: Target = serde_json::from_value(job.body["target"].clone())?;
    // An administrator's, the whitelist's or the linked channel's picture
    // (09-30): removed if explicit, nobody punished.
    let exempt = job.body["exempt"] == true;
    // A removal that waited for its time (延後刪除), and how long.
    let due = job.body["due"] == true;
    let delay = job.body["delay"].as_i64().unwrap_or(0);
    let reply_to = job.body["reply_to"].as_i64().unwrap_or(message.message_id);
    let language = lang::default_language();
    let now = || at + started.elapsed().as_secs() as i64;
    let effects = 'look: {
        // The gate twice: before waiting for a turn, and again once it is
        // had (the owners may pause AI meanwhile).
        let mut turn = None;
        let (models, settings, revision) = loop {
            match gate(engine, &scope, test).await? {
                Gate::Off => {
                    return engine
                        .db
                        .finish_job(&job.id, "done", "nsfw check off", at)
                        .await;
                }
                Gate::Open(models, settings, revision) if turn.is_some() => {
                    break (models, settings, revision);
                }
                Gate::Open(..) => {
                    if let Some(slot) = engine.ai.vision_slot().await {
                        turn = Some(slot);
                        continue;
                    }
                }
            }
            // No turn in time: again later (09-30), else it passes.
            if retry_later(
                engine,
                job,
                &message,
                test,
                "no turn; trying again",
                now(),
                delay,
            )
            .await?
            {
                return Ok(());
            }
            bump(&engine.db, &scope, at, Count::Skipped).await?;
            break 'look if test {
                vec![test_failure(scope.chat, &language, Why::Busy, reply_to)]
            } else {
                vec![]
            };
        };
        let began = std::time::Instant::now();
        // Another job may have rated the same picture while this one waited.
        let (verdict, kept) = match cached(&engine.db, &engine.tenant, &target.unique, at).await? {
            Some(verdict) => (verdict, true),
            None => match look(engine, &models, &target).await {
                Ok(verdict) => {
                    remember(&engine.db, &engine.tenant, &target.unique, &verdict, at).await?;
                    bump(&engine.db, &scope, at, Count::Checks).await?;
                    (verdict, false)
                }
                Err(failure) => {
                    // Tried again while it may do better (09-30); then it
                    // passes, as in the original. Never the picture or its
                    // path in the log.
                    let again = failure.passing()
                        && retry_later(
                            engine,
                            job,
                            &message,
                            test,
                            "look failed; trying again",
                            now(),
                            delay,
                        )
                        .await?;
                    tracing::warn!(kind = %target.kind, failure = ?failure, test, attempt = job.attempts, again, "nsfw check failed");
                    if again {
                        return Ok(());
                    }
                    bump(&engine.db, &scope, at, Count::Failed).await?;
                    break 'look if test {
                        vec![test_failure(
                            scope.chat,
                            &language,
                            Why::Failed(failure),
                            reply_to,
                        )]
                    } else {
                        vec![]
                    };
                }
            },
        };
        let seconds = began.elapsed().as_secs_f64();
        tracing::info!(
            score = verdict.score,
            kind = %target.kind,
            cached = kept,
            elapsed_ms = (seconds * 1000.0) as u64,
            test,
            "nsfw verdict"
        );
        if test {
            vec![test_report(
                scope.chat,
                &language,
                &verdict,
                settings.threshold,
                seconds,
                kept,
                reply_to,
            )]
        } else if verdict.score < settings.threshold {
            vec![]
        } else if let Some(when) = settings.removal_due(&message, now()).filter(|_| !due) {
            // Explicit, and the group removes such pictures after a while.
            remove_later(engine, &message, &target, exempt, &settings, when).await?;
            vec![]
        } else if !in_time(&message, now(), settings.delete_after) {
            // Rated too late to remove (a retry, a restart, a long wait):
            // the verdict is kept for the next time, nothing else is done.
            tracing::info!(score = verdict.score, kind = %target.kind, "nsfw verdict too late to act");
            vec![]
        } else {
            block(
                engine, &message, &settings, revision, &verdict, &target, kept, exempt, at,
            )
            .await?
        }
    };
    let mut tx = engine.db.pool.begin().await?;
    engine
        .db
        .enqueue_effects_tx(&mut tx, &job.id, &job.tenant, &effects, at)
        .await?;
    tx.commit().await?;
    engine.db.finish_job(&job.id, "done", "", at).await
}
/// Remove an explicit picture's message and punish as the group set it (a
/// mute is only a removal where the group cannot mute: a basic group), with
/// the group's notice; a warning posts its own. Only while the removal can
/// still be sent (`in_time`).
#[allow(clippy::too_many_arguments)]
async fn block(
    engine: &Engine,
    message: &Message,
    settings: &Settings,
    revision: i64,
    verdict: &Verdict,
    target: &Target,
    cached: bool,
    exempt: bool,
    at: i64,
) -> Result<Vec<Effect>> {
    let scope = engine.scope(message.chat.id);
    let user = message.from.as_ref().context("missing checked user")?;
    // An exempt sender's picture only goes (09-30), the group told as for a
    // removal; a channel is named by its title.
    if exempt {
        let mut effects =
            super::automatic::exempt_removal(message, at, MODULE, revision, &settings.penalty)?;
        if settings.notice {
            let who = match message.extra.get("sender_chat") {
                Some(chat) => lang::escape_html(chat["title"].as_str().unwrap_or_default()),
                None => super::warnings::mention(user),
            };
            let language = lang::default_language();
            let mut notice = Effect::new(
                "sendMessage",
                json!({"chat_id":scope.chat,"text":notice_text(&language, &who, verdict.score, &Penalty::Delete, 0),"parse_mode":"HTML"}),
            );
            if settings.notice_after > 0 {
                AfterSend {
                    delete_after: settings.notice_after.min(MAX_DELETE_DELAY),
                    ..Default::default()
                }
                .attach(&mut notice)?;
            }
            effects.push(notice);
        }
        engine
            .db
            .audit(
                &scope,
                user.id,
                "nsfw_blocked",
                &json!({"score":verdict.score,"label":verdict.label,"model":verdict.model,"kind":target.kind,"message":message.message_id,"unique":target.unique,"cached":cached,"exempt":true}),
            )
            .await?;
        bump(&engine.db, &scope, at, Count::Blocked).await?;
        super::automatic::extend(&mut effects, settings.delete_after)?;
        return Ok(effects);
    }
    // A basic group cannot mute: the mute, or a warning's at the limit, is
    // only a removal there (the warning still said), instead of being
    // cancelled when sent with the notice that depends on it.
    let basic = message.chat.kind != "supergroup";
    let penalty = if settings.penalty == Penalty::Mute && basic {
        Penalty::Delete
    } else {
        settings.penalty.clone()
    };
    let mut warn = settings.warn_policy();
    if warn.action == Penalty::Mute && basic {
        warn.action = Penalty::Delete;
    }
    let mut effects = super::automatic::violation(
        engine,
        message,
        at,
        MODULE,
        revision,
        &penalty,
        settings.mute_seconds,
        &warn,
    )
    .await?;
    if penalty != Penalty::Warn && settings.notice {
        let language = lang::default_language();
        let mut notice = Effect::new(
            "sendMessage",
            json!({"chat_id":scope.chat,"text":notice_text(&language, &super::warnings::mention(user), verdict.score, &penalty, settings.mute_seconds),"parse_mode":"HTML"}),
        );
        if settings.notice_after > 0 {
            AfterSend {
                delete_after: settings.notice_after.min(MAX_DELETE_DELAY),
                ..Default::default()
            }
            .attach(&mut notice)?;
        }
        effects.push(notice);
    }
    engine
        .db
        .audit(
            &scope,
            user.id,
            "nsfw_blocked",
            &json!({"score":verdict.score,"label":verdict.label,"model":verdict.model,"kind":target.kind,"message":message.message_id,"unique":target.unique,"cached":cached}),
        )
        .await?;
    bump(&engine.db, &scope, at, Count::Blocked).await?;
    super::automatic::extend(&mut effects, settings.delete_after)?;
    Ok(effects)
}
/// 「🔞 X 发送的内容疑似色情（85%），已删除并禁言 365 天。」
fn notice_text(language: &str, who: &str, score: i64, penalty: &Penalty, seconds: i64) -> String {
    let tr = |a, b, c| lang::choose(language, a, b, c);
    let done = match penalty {
        Penalty::Mute => tr(
            "已刪除並禁言 {span}",
            "已删除并禁言 {span}",
            "deleted and muted for {span}",
        )
        .replace("{span}", &span(language, seconds)),
        Penalty::Kick => tr("已刪除並踢出", "已删除并踢出", "deleted and kicked").to_owned(),
        Penalty::Ban => tr("已刪除並封禁", "已删除并封禁", "deleted and banned").to_owned(),
        _ => tr("已刪除", "已删除", "deleted").to_owned(),
    };
    format!(
        "{} {}",
        emoji::text(MODULE),
        tr(
            "{who} 傳送的內容疑似色情（{score}%），{done}。",
            "{who} 发送的内容疑似色情（{score}%），{done}。",
            "What {who} posted looks explicit ({score}%): {done}.",
        )
        .replace("{score}", &score.to_string())
        .replace("{done}", &done)
        .replace("{who}", who)
    )
}
/// A mute's length: whole days, hours or minutes.
fn span(language: &str, seconds: i64) -> String {
    let tr = |a, b, c| lang::choose(language, a, b, c);
    if seconds >= 86400 && seconds % 86400 == 0 {
        tr("{n} 天", "{n} 天", "{n} d").replace("{n}", &(seconds / 86400).to_string())
    } else if seconds >= 3600 && seconds % 3600 == 0 {
        tr("{n} 小時", "{n} 小时", "{n} h").replace("{n}", &(seconds / 3600).to_string())
    } else {
        tr("{n} 分鐘", "{n} 分钟", "{n} min").replace("{n}", &(seconds.max(60) / 60).to_string())
    }
}
/// Why a test gave no verdict.
#[derive(Clone, Copy)]
enum Why {
    Busy,
    Failed(Failure),
}
fn test_report(
    chat: i64,
    language: &str,
    verdict: &Verdict,
    threshold: i64,
    seconds: f64,
    cached: bool,
    reply_to: i64,
) -> Effect {
    let tr = |a, b, c| lang::choose(language, a, b, c);
    let mut text = format!(
        "🧪 <b>{}</b>\n{}: {}\n{}: {}%（{} {threshold}%）\n{}: {} ({seconds:.1}s{})",
        tr("色情檢測測試", "色情检测测试", "NSFW check test"),
        tr("判定", "判定", "Verdict"),
        if verdict.score >= threshold {
            tr("色情", "色情", "explicit")
        } else {
            tr("正常", "正常", "fine")
        },
        tr("分數", "分数", "Score"),
        verdict.score,
        tr("門檻", "门槛", "threshold"),
        tr("引擎", "引擎", "Engine"),
        lang::escape_html(&verdict.model),
        if cached {
            tr("，快取", "，缓存", ", cached")
        } else {
            ""
        },
    );
    if !verdict.reason.is_empty() {
        text.push_str(&format!(
            "\n{}: {}",
            tr("理由", "理由", "Reason"),
            lang::escape_html(&verdict.reason)
        ));
    }
    reply(chat, text, reply_to)
}
fn test_failure(chat: i64, language: &str, why: Why, reply_to: i64) -> Effect {
    let tr = |a, b, c| lang::choose(language, a, b, c);
    let reason = match why {
        Why::Busy => tr(
            "判讀名額已滿，請稍後再試",
            "判读名额已满，请稍后再试",
            "too many pictures at once; try again later",
        ),
        Why::Failed(Failure::Download) => tr(
            "圖片下載失敗",
            "图片下载失败",
            "the picture could not be downloaded",
        ),
        Why::Failed(Failure::TooLarge) => {
            tr("圖片超過 5 MB", "图片超过 5 MB", "the picture is over 5 MB")
        }
        Why::Failed(Failure::Format) => tr(
            "圖片格式無法讀取",
            "图片格式无法读取",
            "the picture's format cannot be read",
        ),
        // What the service did (09-30), so the owners know what to fix.
        Why::Failed(Failure::Service(ai::AiError::Timeout)) => tr(
            "AI 服務超過 30 秒沒有回應",
            "AI 服务超过 30 秒没有回应",
            "the AI service gave no answer within 30 seconds",
        ),
        Why::Failed(Failure::Service(ai::AiError::Busy)) => tr(
            "AI 服務太忙（429），請稍後再試",
            "AI 服务太忙（429），请稍后再试",
            "the AI service is busy (429); try again later",
        ),
        Why::Failed(Failure::Service(ai::AiError::Refused(_))) => tr(
            "AI 服務拒絕了（金鑰、餘額或模型有問題，請到 /ai 測試連線）",
            "AI 服务拒绝了（密钥、余额或模型有问题，请到 /ai 测试连线）",
            "the AI service refused (key, balance or model; run the test in /ai)",
        ),
        Why::Failed(Failure::Service(ai::AiError::Network)) => tr(
            "連不上 AI 服務，或回覆看不懂",
            "连不上 AI 服务，或回复看不懂",
            "the AI service could not be reached or its reply was unreadable",
        ),
        Why::Failed(Failure::Service(_)) => tr(
            "AI 沒有給出判斷",
            "AI 没有给出判断",
            "the AI gave no verdict",
        ),
    };
    reply(
        chat,
        format!(
            "🧪 <b>{}</b>\n{}: {}（{reason}）",
            tr("色情檢測測試", "色情检测测试", "NSFW check test"),
            tr("判定", "判定", "Verdict"),
            tr("無法判讀", "无法判读", "not rated"),
        ),
        reply_to,
    )
}
fn reply(chat: i64, text: String, reply_to: i64) -> Effect {
    Effect::new(
        "sendMessage",
        json!({"chat_id":chat,"text":text,"parse_mode":"HTML","reply_parameters":{"message_id":reply_to,"allow_sending_without_reply":true}}),
    )
}
