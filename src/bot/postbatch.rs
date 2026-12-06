//! 定時消息批量工具 (09-28, confirmed with the owner by phone): on the
//! scheduled-post pages, 批量建立 (each message sent, or each part of a text
//! split by a line of ---, becomes a post), 批次修改 (the ticked posts change
//! together: on/off, delete previous, pin, interval, hours, dates, delete) and
//! 套用到其他群組 (copies to other chats the administrator manages, rights
//! asked live in every one). Off in each chat until switched on; whatever is
//! made or copied starts switched off. Each administrator's ticks live in
//! `post_picks`. Provisional (09-28 planning premise): the limits are the
//! constants below.
use super::{
    editor::{self, delay_text, error_text, frequency, name_or_dash, on_off, span},
    engine::Engine,
    groupcmds,
    lang::{self, escape_html},
    permission::{self, Permission},
    settings, ui,
};
use crate::{
    content::{
        library::{self, Record},
        message::Content,
        migration,
        schedule::{Announcement, MAX_PREVIOUS_DELAY, Schedule, Window},
    },
    db::Database,
    model::{Callback, Effect, Message},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Posts per page of 批次修改.
pub const PAGE: usize = 15;
/// Chats per page of the copy targets.
pub const TARGET_PAGE: usize = 20;
/// Posts one message may be split into.
pub const MAX_BLOCKS: usize = 20;
/// Chats one copy may reach, and the posts it may create in all.
pub const MAX_TARGETS: usize = 20;
pub const MAX_COPIES: usize = 200;
/// Ticks left alone this long count as none.
pub const PICK_TTL: i64 = 86_400;
/// Tag shortcuts on the copy page, and result buttons to the chats copied to.
const TAG_BUTTONS: usize = 4;
const RESULT_BUTTONS: usize = 6;
/// Preset intervals, as on one post's page.
const INTERVALS: [i64; 8] = [600, 1800, 3600, 7200, 10_800, 21_600, 43_200, 86_400];
/// Room for a page's text, in UTF-16 units as the platform counts them: one
/// message holds 4096, less a notice a click may put on top.
const MESSAGE_ROOM: usize = 3800;

/// Settings module `postbatch`: the chat's switch, off by default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PostBatch {
    pub enabled: bool,
}

pub fn handles(data: &str) -> bool {
    data.split(':').next() == Some("pb")
}

/// One administrator's ticks: posts of `chat` (in the order ticked) and the
/// chats to copy them to. `revision` grows with every change; a confirmation
/// carries it, so a stale screen or a second click confirms nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picks {
    pub chat: i64,
    pub posts: Vec<String>,
    pub targets: Vec<i64>,
    pub revision: i64,
}
/// The ticks of `user` in `chat`; ticks of another chat, or older than
/// [`PICK_TTL`], read as none (the revision still counts on).
pub async fn picks(db: &Database, tenant: &str, user: i64, chat: i64, at: i64) -> Result<Picks> {
    let row: Option<(i64, String, String, i64, i64)> = sqlx::query_as(&db.sql(
        "SELECT chat_id,posts,targets,revision,updated_at FROM post_picks WHERE tenant=? AND user_id=?",
    ))
    .bind(tenant)
    .bind(user)
    .fetch_optional(&db.pool)
    .await?;
    let Some((stored, posts, targets, revision, updated)) = row else {
        return Ok(Picks {
            chat,
            ..Default::default()
        });
    };
    if stored != chat || at - updated > PICK_TTL {
        return Ok(Picks {
            chat,
            revision,
            ..Default::default()
        });
    }
    Ok(Picks {
        chat,
        posts: serde_json::from_str(&posts)?,
        targets: serde_json::from_str(&targets)?,
        revision,
    })
}
/// Store the ticks; returns the new revision.
pub async fn save_picks(
    db: &Database,
    tenant: &str,
    user: i64,
    picks: &Picks,
    at: i64,
) -> Result<i64> {
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql("INSERT OR IGNORE INTO post_picks (tenant,user_id,chat_id,posts,targets,revision,updated_at) VALUES (?,?,?,'[]','[]',0,?)"))
        .bind(tenant).bind(user).bind(picks.chat).bind(at).execute(&mut *tx).await?;
    sqlx::query(&db.sql("UPDATE post_picks SET chat_id=?,posts=?,targets=?,revision=revision+1,updated_at=? WHERE tenant=? AND user_id=?"))
        .bind(picks.chat).bind(serde_json::to_string(&picks.posts)?).bind(serde_json::to_string(&picks.targets)?).bind(at).bind(tenant).bind(user).execute(&mut *tx).await?;
    let revision: i64 =
        sqlx::query_scalar(&db.sql("SELECT revision FROM post_picks WHERE tenant=? AND user_id=?"))
            .bind(tenant)
            .bind(user)
            .fetch_one(&mut *tx)
            .await?;
    tx.commit().await?;
    Ok(revision)
}

/// A line of three or more -, —, = (full-width too) and nothing else.
fn separator(line: &str) -> bool {
    let line = line.trim();
    line.chars().count() >= 3
        && line
            .chars()
            .all(|c| matches!(c, '-' | '—' | '–' | '=' | '－' | '＝'))
}
/// A text split at its separator lines into posts, each with its own
/// formatting: entity offsets (UTF-16 units) are moved to the part, a format
/// running across a separator is dropped, blank lines around a part are
/// trimmed and empty parts left out. Without a separator line the text comes
/// back as it is.
pub fn split_blocks(text: &str, entities: &[Value]) -> Vec<(String, Vec<Value>)> {
    let mut separators = vec![];
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let end = start + line.len();
        if separator(line) {
            separators.push((start, end));
        }
        start = end;
    }
    if separators.is_empty() {
        return vec![(text.to_owned(), entities.to_vec())];
    }
    let mut parts = vec![];
    let mut cursor = 0;
    for (from, to) in separators {
        parts.push((cursor, from));
        cursor = to;
    }
    parts.push((cursor, text.len()));
    let utf16 = |byte: usize| text[..byte].encode_utf16().count() as i64;
    parts
        .into_iter()
        .filter_map(|(outer_start, outer_end)| {
            let piece = &text[outer_start..outer_end];
            let inner_start = outer_start + piece.len() - piece.trim_start().len();
            let inner_end = outer_start + piece.trim_end().len();
            if inner_start >= inner_end {
                return None;
            }
            let (outer_start, outer_end) = (utf16(outer_start), utf16(outer_end));
            let (from, to) = (utf16(inner_start), utf16(inner_end));
            let kept = entities
                .iter()
                .filter_map(|entity| {
                    let offset = entity["offset"].as_i64()?;
                    let end = offset + entity["length"].as_i64()?;
                    // Across a separator: dropped.
                    if offset < outer_start || end > outer_end {
                        return None;
                    }
                    let (offset, end) = (offset.max(from), end.min(to));
                    if end <= offset {
                        return None;
                    }
                    let mut entity = entity.clone();
                    entity["offset"] = json!(offset - from);
                    entity["length"] = json!(end - offset);
                    Some(entity)
                })
                .collect();
            Some((text[inner_start..inner_end].to_owned(), kept))
        })
        .collect()
}
/// The posts one message makes in 批量建立 (Telegram's, or a part of the web
/// page's form), each with the request that names it (`{request}:{index}`)
/// so a repeated delivery creates nothing twice: switched off, unnamed.
pub(crate) fn batch_posts(
    message: &Message,
    request: &str,
    at: i64,
) -> Result<Vec<(Value, String)>> {
    contents(message)?
        .into_iter()
        .enumerate()
        .map(|(index, content)| {
            content.validate()?;
            Ok((
                library::new_post("", content, at)?,
                format!("{request}:{index}"),
            ))
        })
        .collect()
}
/// The posts one message makes in 批量建立: media with its caption as one
/// post (the caption is not split), a text split at its separator lines.
fn contents(message: &Message) -> Result<Vec<Content>> {
    if message.media().is_some() {
        return Ok(vec![Content::from_message(message)]);
    }
    let text = message.text.as_deref().unwrap_or("");
    if text.trim().is_empty() {
        bail!("請傳送文字或媒體。");
    }
    let blocks = split_blocks(text, &message.entities);
    if blocks.is_empty() {
        bail!("請傳送文字或媒體。");
    }
    if blocks.len() > MAX_BLOCKS {
        bail!("一條訊息最多拆成 20 則。");
    }
    Ok(blocks
        .into_iter()
        .map(|(text, entities)| Content {
            text,
            entities,
            ..Default::default()
        })
        .collect())
}
/// The ticked posts (`ids`) that still exist, with their numbers (消息 N),
/// in the list's order.
fn picked<'a>(ids: &[String], posts: &'a [Record]) -> Vec<(usize, &'a Record)> {
    posts
        .iter()
        .enumerate()
        .filter(|(_, r)| ids.contains(&r.id))
        .map(|(i, r)| (i + 1, r))
        .collect()
}
fn announcement(record: &Record) -> Option<Announcement> {
    serde_json::from_value(record.body.clone()).ok()
}

/// One change 批次修改 makes to every ticked post.
#[derive(Clone, Debug)]
pub(crate) enum Change {
    State(bool),
    DeletePrevious(bool),
    /// 延後刪除上一條 (10-03): seconds the post before stays.
    PreviousDelay(i64),
    Pin(bool),
    Interval(i64),
    Schedule(Schedule),
    Window(Option<Window>),
    Starts(i64),
    Ends(i64),
}
impl Change {
    pub(crate) fn field(&self) -> &'static str {
        match self {
            Self::State(_) => "state",
            Self::DeletePrevious(_) => "delete_previous",
            Self::PreviousDelay(_) => "delete_previous_delay",
            Self::Pin(_) => "pin",
            Self::Interval(_) | Self::Schedule(_) => "schedule",
            Self::Window(_) => "window",
            Self::Starts(_) => "starts_at",
            Self::Ends(_) => "ends_at",
        }
    }
    /// The post's new body and state, or None when it already has this setting.
    fn apply(&self, record: &Record, at: i64) -> Result<Option<(Value, &'static str)>> {
        let item: Announcement = serde_json::from_value(record.body.clone())?;
        let mut body = record.body.clone();
        let mut state = if record.state == "active" {
            "active"
        } else {
            "draft"
        };
        let same = match self {
            Self::State(on) => {
                let wanted = if *on { "active" } else { "draft" };
                let same = state == wanted;
                state = wanted;
                same
            }
            Self::DeletePrevious(value) => {
                body["delete_previous"] = json!(value);
                item.delete_previous == *value
            }
            Self::PreviousDelay(seconds) => {
                body["delete_previous_delay"] = json!(seconds);
                item.delete_previous_delay == *seconds
            }
            Self::Pin(value) => {
                body["pin"] = json!(value);
                item.pin == *value
            }
            Self::Interval(seconds) => {
                body["schedule"] = serde_json::to_value(Schedule::Interval {
                    seconds: *seconds,
                    origin: at.checked_add(*seconds).context("時間超出範圍。")?,
                })?;
                matches!(item.schedule, Schedule::Interval { seconds: current, .. } if current == *seconds)
            }
            Self::Schedule(schedule) => {
                body["schedule"] = serde_json::to_value(schedule)?;
                serde_json::to_value(&item.schedule)? == body["schedule"]
            }
            Self::Window(window) => {
                match window {
                    Some(window) => body["window"] = serde_json::to_value(window)?,
                    None => {
                        if let Some(object) = body.as_object_mut() {
                            object.remove("window");
                        }
                    }
                }
                item.window == *window
            }
            Self::Starts(day) => {
                body["starts_at"] = json!(day);
                item.starts_at == *day
            }
            Self::Ends(day) => {
                body["ends_at"] = json!(day);
                item.ends_at == *day
            }
        };
        Ok((!same).then_some((body, state)))
    }
}

/// What 批次修改 did: posts changed, posts that already had the setting, and
/// each one that could not change (its number, 消息 N, and why).
pub(crate) struct BatchOutcome {
    pub changed: usize,
    pub unchanged: usize,
    pub failed: Vec<(usize, anyhow::Error)>,
}
/// What 套用到其他群組 did in one chat it was asked to copy to (`ticked`):
/// the chat it is now (`target`, a group upgraded since it was ticked goes
/// by its new id) and its name, the posts made there and whether they keep
/// 置頂, or why nothing was copied there.
pub(crate) struct CopyResult {
    pub ticked: i64,
    pub target: i64,
    pub title: String,
    pub created: Vec<String>,
    pub pin_kept: bool,
    pub error: Option<anyhow::Error>,
}

/// The value every ticked post shares, if they all do.
fn shared<T: PartialEq>(values: impl IntoIterator<Item = Option<T>>) -> Option<T> {
    let mut values = values.into_iter();
    let first = values.next()??;
    for value in values {
        if value.as_ref() != Some(&first) {
            return None;
        }
    }
    Some(first)
}

impl Engine {
    /// Every `pb:` button. Views check rights from the cache; changes ask the
    /// platform live (and 置頂 the bot's pin right) before touching a post.
    pub(super) async fn post_batch_callback(
        &self,
        callback: &Callback,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let user = callback.from.id;
        let (language, timezone) = self.db.preferences(&self.tenant, user).await?;
        let parts: Vec<&str> = callback.data.split(':').collect();
        let part = |i: usize| parts.get(i).copied().context("按鈕資料無效。");
        let number = |i: usize| -> Result<usize> {
            Ok(match parts.get(i) {
                Some(value) => value.parse().ok().context("按鈕資料無效。")?,
                None => 0,
            })
        };
        let chat: i64 = part(1)?.parse()?;
        let scope = self.scope(chat);
        let mut effects = vec![Effect::new(
            "answerCallbackQuery",
            json!({"callback_query_id":callback.id}),
        )];
        self.post_permission(chat, user, true).await?;
        settings::cancel(&self.db, &self.tenant, user).await?;
        let action = parts.get(2).copied().unwrap_or("");
        let enabled = self
            .db
            .settings::<PostBatch>(&scope, "postbatch")
            .await?
            .enabled;
        let page = match action {
            "sw" => {
                let on = match part(3)? {
                    "1" => true,
                    "0" => false,
                    _ => bail!("按鈕資料無效。"),
                };
                self.set_post_batch(chat, user, on).await?;
                self.library_list("ann", chat, user, 0, &language, &timezone)
                    .await?
            }
            // Locked: 批量建立 explains the tools and offers to switch them on.
            "mk" if !enabled && parts.len() == 3 => self.lock_page(chat, user, &language),
            _ if !enabled => bail!("批量工具尚未開啟。"),
            "mk" if parts.get(3) == Some(&"done") => {
                let picks = picks(&self.db, &self.tenant, user, chat, at).await?;
                let posts = library::list_posts(&self.db, &scope).await?;
                let count = picked(&picks.posts, &posts).len();
                let notes = if count > 0 {
                    vec![ui::text(&language, "pb.created").replace("{n}", &count.to_string())]
                } else {
                    vec![]
                };
                self.edit_page(chat, user, 0, &notes, &language, &timezone, at)
                    .await?
            }
            "mk" if parts.len() == 3 => {
                // A fresh batch: what it creates is ticked, nothing else.
                let mut picks = picks(&self.db, &self.tenant, user, chat, at).await?;
                picks.posts.clear();
                save_picks(&self.db, &self.tenant, user, &picks, at).await?;
                settings::save_session(
                    &self.db,
                    &self.tenant,
                    user,
                    &settings::Session {
                        origin: ui::callback_origin(callback, self.bot_id),
                        chat,
                        module: "pb_ui".into(),
                        field: "mk".into(),
                        sub: None,
                    },
                    at,
                )
                .await?;
                self.create_page(chat, user, 0, &language)
            }
            "" | "p" => {
                self.edit_page(chat, user, number(3)?, &[], &language, &timezone, at)
                    .await?
            }
            "k" | "all" | "none" => {
                let mut picks = picks(&self.db, &self.tenant, user, chat, at).await?;
                let posts = library::list_posts(&self.db, &scope).await?;
                let page = match action {
                    "k" => {
                        let id = part(3)?;
                        if picks.posts.iter().any(|p| p == id) {
                            picks.posts.retain(|p| p != id);
                        } else if posts.iter().any(|r| r.id == id) {
                            picks.posts.push(id.to_owned());
                        }
                        number(4)?
                    }
                    "all" => {
                        picks.posts = posts.iter().map(|r| r.id.clone()).collect();
                        number(3)?
                    }
                    _ => {
                        picks.posts.clear();
                        number(3)?
                    }
                };
                save_picks(&self.db, &self.tenant, user, &picks, at).await?;
                self.edit_page(chat, user, page, &[], &language, &timezone, at)
                    .await?
            }
            "o" | "cp" => {
                // From one post's page: that post alone is ticked.
                let id = part(3)?;
                let posts = library::list_posts(&self.db, &scope).await?;
                ensure!(
                    posts.iter().any(|r| r.id == id),
                    "來源消息已刪除，請重新選擇。"
                );
                let mut picks = picks(&self.db, &self.tenant, user, chat, at).await?;
                picks.posts = vec![id.to_owned()];
                save_picks(&self.db, &self.tenant, user, &picks, at).await?;
                if action == "o" {
                    self.edit_page(chat, user, 0, &[], &language, &timezone, at)
                        .await?
                } else {
                    self.targets_page(chat, user, 0, &language, at).await?
                }
            }
            "on" | "off" | "dp" | "pin" => {
                let change = match (action, parts.get(3).copied()) {
                    ("on", None) => Change::State(true),
                    ("off", None) => Change::State(false),
                    ("dp", Some(v @ ("1" | "0"))) => Change::DeletePrevious(v == "1"),
                    ("pin", Some(v @ ("1" | "0"))) => Change::Pin(v == "1"),
                    _ => bail!("按鈕資料無效。"),
                };
                let notes = self.apply(chat, user, change, &language, at).await?;
                self.edit_page(chat, user, 0, &notes, &language, &timezone, at)
                    .await?
            }
            "iv" => match parts.get(3).copied() {
                None => self.batch_interval_page(chat, user, &language, at).await?,
                Some("custom") => {
                    self.field_prompt(callback, chat, user, "schedule", &language, at)
                        .await?
                }
                Some(value) => {
                    let seconds: i64 = value.parse().ok().context("按鈕資料無效。")?;
                    ensure!(INTERVALS.contains(&seconds), "按鈕資料無效。");
                    let notes = self
                        .apply(chat, user, Change::Interval(seconds), &language, at)
                        .await?;
                    self.edit_page(chat, user, 0, &notes, &language, &timezone, at)
                        .await?
                }
            },
            "dl" => {
                let notes = match parts.get(3) {
                    None => vec![],
                    Some(value) => {
                        let seconds: i64 = value.parse().ok().context("按鈕資料無效。")?;
                        ensure!(
                            (0..=MAX_PREVIOUS_DELAY).contains(&seconds),
                            "按鈕資料無效。"
                        );
                        self.apply(chat, user, Change::PreviousDelay(seconds), &language, at)
                            .await?
                    }
                };
                self.batch_delay_page(chat, user, &notes, &language, at)
                    .await?
            }
            "win" | "sd" | "ed" => {
                let field = match action {
                    "win" => "window",
                    "sd" => "starts_at",
                    _ => "ends_at",
                };
                match parts.get(3).copied() {
                    None => {
                        self.field_prompt(callback, chat, user, field, &language, at)
                            .await?
                    }
                    Some("clear") => {
                        let change = match action {
                            "win" => Change::Window(None),
                            "sd" => Change::Starts(0),
                            _ => Change::Ends(0),
                        };
                        let notes = self.apply(chat, user, change, &language, at).await?;
                        self.edit_page(chat, user, 0, &notes, &language, &timezone, at)
                            .await?
                    }
                    Some(_) => bail!("按鈕資料無效。"),
                }
            }
            "del" => match parts.get(3) {
                None => self.delete_confirm(chat, user, &language, at).await?,
                Some(revision) => {
                    let notes = self
                        .delete_picked(chat, user, revision.parse()?, &language, at)
                        .await?;
                    self.edit_page(chat, user, 0, &notes, &language, &timezone, at)
                        .await?
                }
            },
            "to" | "tp" => {
                self.targets_page(chat, user, number(3)?, &language, at)
                    .await?
            }
            "tg" | "tt" | "ta" | "tn" => {
                let mut picks = picks(&self.db, &self.tenant, user, chat, at).await?;
                let page = match action {
                    "tg" => {
                        let target: i64 = part(3)?.parse()?;
                        if let Some(index) = picks.targets.iter().position(|t| *t == target) {
                            picks.targets.remove(index);
                        } else {
                            // A forged button names a chat the list never offers.
                            ensure!(target != chat, "按鈕資料無效。");
                            self.copy_target(target, user, false).await?;
                            picks.targets.push(target);
                        }
                        number(4)?
                    }
                    "tt" => {
                        let tag: i64 = part(3)?.parse()?;
                        let tagged: Vec<i64> = sqlx::query_scalar(&self.db.sql(
                            "SELECT chat_id FROM group_tag_chats WHERE tenant=? AND user_id=? AND tag_id=?",
                        ))
                        .bind(&self.tenant)
                        .bind(user)
                        .bind(tag)
                        .fetch_all(&self.db.pool)
                        .await?;
                        for (target, _) in self.copy_targets(chat, user, at).await? {
                            if tagged.contains(&target) && !picks.targets.contains(&target) {
                                picks.targets.push(target);
                            }
                        }
                        0
                    }
                    "ta" => {
                        picks.targets = self
                            .copy_targets(chat, user, at)
                            .await?
                            .into_iter()
                            .map(|(id, _)| id)
                            .collect();
                        number(3)?
                    }
                    _ => {
                        picks.targets.clear();
                        number(3)?
                    }
                };
                save_picks(&self.db, &self.tenant, user, &picks, at).await?;
                self.targets_page(chat, user, page, &language, at).await?
            }
            "go" => {
                let revision: i64 = part(3)?.parse()?;
                if parts.get(4) == Some(&"yes") {
                    self.copy_to_targets(chat, user, revision, &language, at)
                        .await?
                } else {
                    self.copy_confirm(chat, user, revision, &language, at)
                        .await?
                }
            }
            _ => bail!("按鈕資料無效。"),
        };
        effects.push(page);
        Ok(effects)
    }

    /// Input for a `pb_ui` session: the messages of 批量建立 (`mk`), or the
    /// value 批次修改 sets on every ticked post.
    pub(super) async fn post_batch_input(
        &self,
        session: &settings::Session,
        message: &Message,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let user = message.from.as_ref().context("缺少使用者。")?.id;
        let chat = session.chat;
        let scope = self.scope(chat);
        let (language, timezone) = self.db.preferences(&self.tenant, user).await?;
        self.post_permission(chat, user, false).await?;
        let enabled = self
            .db
            .settings::<PostBatch>(&scope, "postbatch")
            .await?
            .enabled;
        ensure!(enabled, "批量工具尚未開啟。");
        if session.field == "mk" {
            let items = batch_posts(message, &format!("mk:{}", message.message_id), at)?;
            let ids = library::create_posts(&self.db, &scope, user, &items, at).await?;
            let mut picks = picks(&self.db, &self.tenant, user, chat, at).await?;
            for id in ids {
                if !picks.posts.contains(&id) {
                    picks.posts.push(id);
                }
            }
            save_picks(&self.db, &self.tenant, user, &picks, at).await?;
            // Still taking messages: another ten minutes from this one.
            settings::save_session(&self.db, &self.tenant, user, session, at).await?;
            return Ok(vec![self.create_page(
                chat,
                user,
                picks.posts.len(),
                &language,
            )]);
        }
        let text = message.text();
        let text = text.trim();
        let change = match session.field.as_str() {
            "schedule" => Change::Schedule(editor::parse_schedule(text, &timezone, at)?),
            "window" => Change::Window(if text == "-" {
                None
            } else {
                Some(editor::parse_window(text, &timezone)?)
            }),
            "starts_at" | "ends_at" => {
                let end = session.field == "ends_at";
                let day = if text == "-" {
                    0
                } else {
                    editor::parse_day(text, &timezone, end)?
                };
                if end {
                    Change::Ends(day)
                } else {
                    Change::Starts(day)
                }
            }
            _ => bail!("無效輸入狀態。"),
        };
        let notes = self.apply(chat, user, change, &language, at).await?;
        settings::cancel(&self.db, &self.tenant, user).await?;
        Ok(vec![
            self.edit_page(chat, user, 0, &notes, &language, &timezone, at)
                .await?,
        ])
    }

    /// Change every ticked post, one by one (each its own save: the rest go
    /// on when one cannot). Returns the page's result lines.
    async fn apply(
        &self,
        chat: i64,
        user: i64,
        change: Change,
        language: &str,
        at: i64,
    ) -> Result<Vec<String>> {
        let picks = picks(&self.db, &self.tenant, user, chat, at).await?;
        let outcome = self
            .post_batch_apply(chat, user, &picks.posts, change, at)
            .await?;
        let mut notes =
            vec![ui::text(language, "pb.changed").replace("{n}", &outcome.changed.to_string())];
        if outcome.unchanged > 0 {
            notes.push(
                ui::text(language, "pb.unchanged").replace("{n}", &outcome.unchanged.to_string()),
            );
        }
        notes.extend(failure_notes(&outcome.failed, language));
        Ok(notes)
    }
    /// 批次修改 (Telegram's ticks, or the rows ticked on the web page, 10-21:
    /// one function for both): `change` made to each of `ids` in turn, each
    /// its own save, so the rest go on when one cannot. Asked live first
    /// (置頂 also the bot's pin right).
    pub(crate) async fn post_batch_apply(
        &self,
        chat: i64,
        user: i64,
        ids: &[String],
        change: Change,
        at: i64,
    ) -> Result<BatchOutcome> {
        let posts = library::list_posts(&self.db, &self.scope(chat)).await?;
        let ticked = picked(ids, &posts);
        ensure!(!ticked.is_empty(), "請先勾選要修改的消息。");
        self.post_permission(chat, user, false).await?;
        if matches!(change, Change::Pin(true)) {
            self.require_bot_pin(chat).await?;
        }
        let (mut changed, mut unchanged, mut failed) = (0, 0, vec![]);
        for (number, record) in ticked {
            let result = match change.apply(record, at) {
                Ok(None) => Ok(false),
                Ok(Some((body, state))) => library::save(&self.db, record, body, state, user, at)
                    .await
                    .map(|_| true),
                Err(error) => Err(error),
            };
            match result {
                Ok(true) => changed += 1,
                Ok(false) => unchanged += 1,
                Err(error) => failed.push((number, error)),
            }
        }
        self.db
            .audit(
                &self.scope(chat),
                user,
                "posts_batch_changed",
                &library::sourced(
                    json!({"field":change.field(),"changed":changed,"unchanged":unchanged,"failed":failed.len()}),
                ),
            )
            .await?;
        Ok(BatchOutcome {
            changed,
            unchanged,
            failed,
        })
    }
    /// 刪除所選, confirmed with the ticks' revision.
    async fn delete_picked(
        &self,
        chat: i64,
        user: i64,
        revision: i64,
        language: &str,
        at: i64,
    ) -> Result<Vec<String>> {
        self.post_permission(chat, user, false).await?;
        let mut picks = picks(&self.db, &self.tenant, user, chat, at).await?;
        ensure!(picks.revision == revision, "選擇已變更，請重新確認。");
        let (deleted, failed) = self.archive_posts(chat, user, &picks.posts, at).await?;
        picks.posts.retain(|id| !deleted.contains(id));
        save_picks(&self.db, &self.tenant, user, &picks, at).await?;
        let mut notes =
            vec![ui::text(language, "pb.deleted").replace("{n}", &deleted.len().to_string())];
        notes.extend(failure_notes(&failed, language));
        Ok(notes)
    }
    /// 刪除所選 (Telegram's ticks, or the web page's rows, 10-21): each of
    /// `ids` archived in turn, the rest going on when one cannot; the posts
    /// archived and why the others were not. The caller has asked live.
    pub(crate) async fn archive_posts(
        &self,
        chat: i64,
        user: i64,
        ids: &[String],
        at: i64,
    ) -> Result<(Vec<String>, Vec<(usize, anyhow::Error)>)> {
        let posts = library::list_posts(&self.db, &self.scope(chat)).await?;
        let ticked = picked(ids, &posts);
        ensure!(!ticked.is_empty(), "請先勾選要修改的消息。");
        let (mut deleted, mut failed) = (vec![], vec![]);
        for (number, record) in ticked {
            match library::save(&self.db, record, record.body.clone(), "archived", user, at).await {
                Ok(_) => deleted.push(record.id.clone()),
                Err(error) => failed.push((number, error)),
            }
        }
        self.db
            .audit(
                &self.scope(chat),
                user,
                "posts_batch_changed",
                &library::sourced(
                    json!({"field":"archive","changed":deleted.len(),"failed":failed.len()}),
                ),
            )
            .await?;
        Ok((deleted, failed))
    }
    /// 批量工具's switch (`pb sw`; the web page's too): asked live, kept in
    /// the chat's settings, on record.
    pub(crate) async fn set_post_batch(&self, chat: i64, user: i64, on: bool) -> Result<()> {
        self.post_permission(chat, user, false).await?;
        let scope = self.scope(chat);
        self.db
            .edit_settings(&scope, "postbatch", |mut stored| {
                if !stored.is_object() {
                    stored = json!({});
                }
                stored["enabled"] = json!(on);
                Ok(stored)
            })
            .await?;
        self.db
            .audit(
                &scope,
                user,
                "setting_changed",
                &library::sourced(json!({"module":"postbatch","field":"enabled"})),
            )
            .await
    }
    /// Whether `user` may copy posts into `target`, a chat the bot works in:
    /// management rights and, in a channel, the right to post; from the cache
    /// unless `live`.
    async fn copy_target(&self, target: i64, user: i64, live: bool) -> Result<()> {
        self.require_manage_as(target, user, live).await?;
        let kind: Option<String> = sqlx::query_scalar(
            &self
                .db
                .sql("SELECT kind FROM chats WHERE tenant=? AND chat_id=? AND active=1"),
        )
        .bind(&self.tenant)
        .bind(target)
        .fetch_optional(&self.db.pool)
        .await?;
        if kind.context("你沒有此群組的操作權限。")? == "channel" {
            let member = self.member_as(target, user, live).await?;
            ensure!(
                permission::allowed(&member, Permission::Post),
                "你沒有此群組的操作權限。"
            );
        }
        Ok(())
    }
    /// The other chats `user` may copy to, by title.
    pub(crate) async fn copy_targets(
        &self,
        chat: i64,
        user: i64,
        at: i64,
    ) -> Result<Vec<(i64, String)>> {
        let mut chats: Vec<(i64, String)> = self
            .managed_chats(user, at, true)
            .await?
            .into_iter()
            .filter(|(id, _, _)| *id != chat)
            .map(|(id, title, _)| (id, title))
            .collect();
        chats.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
        Ok(chats)
    }
    /// The ticked chats cut down to those `targets` still offers (a group
    /// upgraded since it was ticked goes by its new id), stored back when
    /// that changes them: the page, its confirmation and the copy then count
    /// the same chats, and a chat gone from the list is not left ticked
    /// where no button can untick it (09-29 review).
    async fn keep_offered(
        &self,
        user: i64,
        picks: &mut Picks,
        targets: &[(i64, String)],
        at: i64,
    ) -> Result<()> {
        let mut kept = vec![];
        for ticked in &picks.targets {
            let target = migration::resolve(&self.db, &self.tenant, *ticked).await?;
            if targets.iter().any(|(id, _)| *id == target) && !kept.contains(&target) {
                kept.push(target);
            }
        }
        if kept != picks.targets {
            picks.targets = kept;
            picks.revision = save_picks(&self.db, &self.tenant, user, picks, at).await?;
        }
        Ok(())
    }
    /// 套用到其他群組, confirmed: every target's rights asked live (side by
    /// side), then each target's copies created in one transaction. A target
    /// that fails leaves the others alone.
    async fn copy_to_targets(
        &self,
        chat: i64,
        user: i64,
        revision: i64,
        language: &str,
        at: i64,
    ) -> Result<Effect> {
        self.post_permission(chat, user, false).await?;
        let mut picks = picks(&self.db, &self.tenant, user, chat, at).await?;
        ensure!(picks.revision == revision, "選擇已變更，請重新確認。");
        let posts = library::list_posts(&self.db, &self.scope(chat)).await?;
        let sources = copy_check(&picks.posts, &picks.targets, &posts)?;
        let results = self
            .copy_into(
                chat,
                user,
                &sources,
                &picks.targets,
                &revision.to_string(),
                language,
                at,
            )
            .await?;
        let mut lines = vec![];
        let mut done = vec![];
        for result in results {
            match &result.error {
                None => {
                    let mut line = ui::text(language, "pb.copy_ok")
                        .replace("{group}", &escape_html(&result.title))
                        .replace("{n}", &result.created.len().to_string());
                    if !result.pin_kept {
                        line.push_str(&ui::text(language, "pb.copy_pin_off"));
                    }
                    lines.push(line);
                    done.push((result.target, result.title));
                }
                Some(error) => lines.push(
                    ui::text(language, "pb.copy_fail")
                        .replace("{group}", &escape_html(&result.title))
                        .replace("{reason}", &escape_html(&reason(error, language))),
                ),
            }
        }
        picks.targets.clear();
        save_picks(&self.db, &self.tenant, user, &picks, at).await?;
        let mut rows: Vec<Vec<Value>> = done
            .iter()
            .take(RESULT_BUTTONS)
            .map(|(id, title)| {
                vec![ui::button(
                    format!("⏱ {}", ui::short(title, 32)),
                    format!("lib:ann:{id}:0"),
                )]
            })
            .collect();
        rows.push(vec![back(language, format!("pb:{chat}"))]);
        let mut text = format!("📋 <b>{}</b>", ui::text(language, "pb.copy"));
        append_lines(&mut text, &lines, language);
        Ok(ui::menu(user, text, rows))
    }
    /// 套用到其他群組 (Telegram's confirmation, or the web page's, 10-21):
    /// every target's rights asked live (side by side), then each target's
    /// copies of `sources` created, switched off, in one transaction; a
    /// target that fails leaves the others alone. `tag` makes the copies'
    /// requests (the ticks' revision, or the web page's click), so a
    /// repeated confirmation copies nothing twice. The caller has asked
    /// live in `chat` and checked the limits ([`copy_check`]).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn copy_into(
        &self,
        chat: i64,
        user: i64,
        sources: &[(usize, &Record)],
        targets: &[i64],
        tag: &str,
        language: &str,
        at: i64,
    ) -> Result<Vec<CopyResult>> {
        let pinned = sources.iter().any(|(_, r)| r.body["pin"] == true);
        let checks = futures_util::future::join_all(targets.iter().map(|target| async move {
            // A group upgraded to a supergroup since it was ticked.
            let target = migration::resolve(&self.db, &self.tenant, *target).await?;
            self.copy_target(target, user, true).await?;
            let can_pin = !pinned || self.require_bot_pin(target).await.is_ok();
            anyhow::Ok((target, can_pin))
        }))
        .await;
        let (mut results, mut done, mut failed) = (vec![], vec![], vec![]);
        for (ticked, check) in targets.iter().zip(checks) {
            let result = match check {
                Ok((target, can_pin)) => {
                    let items: Vec<(Value, String)> = sources
                        .iter()
                        .map(|(_, source)| {
                            let mut body = source.body.clone();
                            if !can_pin {
                                body["pin"] = json!(false);
                            }
                            (body, format!("cp:{}:{}:{tag}", source.id, source.revision))
                        })
                        .collect();
                    library::create_posts(&self.db, &self.scope(target), user, &items, at)
                        .await
                        .map(|ids| (target, can_pin, ids))
                }
                Err(error) => Err(error),
            };
            match result {
                Ok((target, can_pin, ids)) => {
                    let title = self.chat_title(target, language).await?;
                    self.db
                        .audit(
                            &self.scope(target),
                            user,
                            "posts_copied_in",
                            &library::sourced(json!({"from":chat,"posts":ids})),
                        )
                        .await?;
                    done.push(target);
                    results.push(CopyResult {
                        ticked: *ticked,
                        target,
                        title,
                        created: ids,
                        pin_kept: can_pin,
                        error: None,
                    });
                }
                Err(error) => {
                    let title = self.chat_title(*ticked, language).await?;
                    failed.push(*ticked);
                    results.push(CopyResult {
                        ticked: *ticked,
                        target: *ticked,
                        title,
                        created: vec![],
                        pin_kept: false,
                        error: Some(error),
                    });
                }
            }
        }
        self.db
            .audit(
                &self.scope(chat),
                user,
                "posts_copied",
                &library::sourced(json!({
                    "posts": sources.iter().map(|(_, r)| r.id.clone()).collect::<Vec<_>>(),
                    "targets": done,
                    "failed": failed,
                })),
            )
            .await?;
        Ok(results)
    }

    // ---- pages -------------------------------------------------------------

    /// 批量建立 while the tools are off.
    fn lock_page(&self, chat: i64, user: i64, language: &str) -> Effect {
        ui::menu(
            user,
            format!(
                "🔒 <b>{}</b>\n\n{}",
                ui::text(language, "pb.lock_title"),
                ui::text(language, "pb.lock_body")
            ),
            vec![
                vec![ui::button(
                    ui::text(language, "pb.enable"),
                    format!("pb:{chat}:sw:1"),
                )],
                vec![back(language, format!("lib:ann:{chat}:0"))],
            ],
        )
    }
    /// 批量建立: waiting for messages, with the count so far.
    fn create_page(&self, chat: i64, user: i64, count: usize, language: &str) -> Effect {
        ui::menu(
            user,
            format!(
                "📦 <b>{}</b>\n\n{}\n\n{}",
                ui::text(language, "pb.create"),
                ui::text(language, "pb.create_body"),
                ui::text(language, "pb.created_count").replace("{n}", &count.to_string())
            ),
            vec![
                vec![ui::button(
                    ui::text(language, "pb.done"),
                    format!("pb:{chat}:mk:done"),
                )],
                vec![ui::button(
                    ui::text(language, "pb.disable"),
                    format!("pb:{chat}:sw:0"),
                )],
                vec![back(language, format!("lib:ann:{chat}:0"))],
            ],
        )
    }
    /// 批次修改: the posts to tick, a page at a time, and what to change.
    #[allow(clippy::too_many_arguments)]
    async fn edit_page(
        &self,
        chat: i64,
        user: i64,
        page: usize,
        notes: &[String],
        language: &str,
        timezone: &str,
        at: i64,
    ) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let picks = picks(&self.db, &self.tenant, user, chat, at).await?;
        let posts = library::list_posts(&self.db, &self.scope(chat)).await?;
        let ticked = picked(&picks.posts, &posts);
        let pages = posts.len().div_ceil(PAGE).max(1);
        let page = page.min(pages - 1);
        let post = tr("消息", "消息", "Post");
        let mark = |on: bool| if on { "✅" } else { "❌" };
        let lines: Vec<String> = posts
            .iter()
            .enumerate()
            .skip(page * PAGE)
            .take(PAGE)
            .map(|(index, record)| {
                format!(
                    "{} {post} {} {} · {} · {}",
                    mark(picks.posts.contains(&record.id)),
                    index + 1,
                    escape_html(name_or_dash(record.title())),
                    on_off(record.state == "active", language),
                    announcement(record)
                        .map(|a| escape_html(&frequency(&a.schedule, language, timezone)))
                        .unwrap_or_else(|| "-".into()),
                )
            })
            .collect();
        let mut text = format!(
            "✏️ <b>{}</b>\n\n{}\n\n{}\n\n{}",
            ui::text(language, "pb.edit"),
            ui::text(language, "pb.edit_body"),
            if lines.is_empty() {
                tr("尚未建立消息", "尚未创建消息", "No posts yet").to_owned()
            } else {
                lines.join("\n")
            },
            ui::text(language, "pb.selected")
                .replace("{n}", &ticked.len().to_string())
                .replace("{total}", &posts.len().to_string()),
        );
        append_lines(&mut text, notes, language);
        let mut rows: Vec<Vec<Value>> = posts
            .iter()
            .enumerate()
            .skip(page * PAGE)
            .take(PAGE)
            .collect::<Vec<_>>()
            .chunks(3)
            .map(|row| {
                row.iter()
                    .map(|(index, record)| {
                        ui::button(
                            format!(
                                "{} {post}{}",
                                mark(picks.posts.contains(&record.id)),
                                index + 1
                            ),
                            format!("pb:{chat}:k:{}:{page}", record.id),
                        )
                    })
                    .collect()
            })
            .collect();
        let mut nav = vec![];
        if page > 0 {
            nav.push(ui::button("◀", format!("pb:{chat}:p:{}", page - 1)));
        }
        if page + 1 < pages {
            nav.push(ui::button("▶", format!("pb:{chat}:p:{}", page + 1)));
        }
        if !nav.is_empty() {
            rows.push(nav);
        }
        rows.push(vec![
            ui::button(
                ui::text(language, "pb.all"),
                format!("pb:{chat}:all:{page}"),
            ),
            ui::button(
                ui::text(language, "pb.clear"),
                format!("pb:{chat}:none:{page}"),
            ),
        ]);
        // ✅ on an option every ticked post already has.
        let items: Vec<Option<Announcement>> =
            ticked.iter().map(|(_, r)| announcement(r)).collect();
        let on = shared(ticked.iter().map(|(_, r)| Some(r.state == "active")));
        let previous = shared(items.iter().map(|a| a.as_ref().map(|a| a.delete_previous)));
        let pin = shared(items.iter().map(|a| a.as_ref().map(|a| a.pin)));
        let option = |label: &str, selected: bool, data: String| {
            ui::button(
                if selected {
                    format!("✅ {label}")
                } else {
                    label.to_owned()
                },
                data,
            )
        };
        let (yes, no) = (tr("是", "是", "Yes"), tr("否", "否", "No"));
        rows.extend([
            vec![
                ui::button(format!("{}:", tr("狀態", "状态", "Status")), "noop"),
                option(
                    tr("開啟", "开启", "On"),
                    on == Some(true),
                    format!("pb:{chat}:on"),
                ),
                option(
                    tr("關閉", "关闭", "Off"),
                    on == Some(false),
                    format!("pb:{chat}:off"),
                ),
            ],
            vec![
                ui::button(tr("刪除上一條", "删除上一条", "Delete previous"), "noop"),
                option(yes, previous == Some(true), format!("pb:{chat}:dp:1")),
                option(no, previous == Some(false), format!("pb:{chat}:dp:0")),
            ],
            // 延後刪除上一條 (10-03): its own page of times, as one post's.
            vec![ui::button(
                format!(
                    "⏳ {}",
                    tr("延後刪除上一條", "延后删除上一条", "Delete previous after")
                ),
                format!("pb:{chat}:dl"),
            )],
            vec![
                ui::button(format!("📌 {}:", tr("置頂", "置顶", "Pin")), "noop"),
                option(yes, pin == Some(true), format!("pb:{chat}:pin:1")),
                option(no, pin == Some(false), format!("pb:{chat}:pin:0")),
            ],
            vec![
                ui::button(
                    format!("🔁 {}", tr("間隔時間", "间隔时间", "Interval")),
                    format!("pb:{chat}:iv"),
                ),
                ui::button(
                    format!("🕘 {}", tr("設定時段", "设置时段", "Sending hours")),
                    format!("pb:{chat}:win"),
                ),
            ],
            vec![
                ui::button(
                    format!("📅 {}", tr("開始日期", "开始日期", "Start date")),
                    format!("pb:{chat}:sd"),
                ),
                ui::button(
                    format!("📅 {}", tr("結束日期", "结束日期", "End date")),
                    format!("pb:{chat}:ed"),
                ),
            ],
            vec![ui::button(
                format!("📋 {}", ui::text(language, "pb.copy")),
                format!("pb:{chat}:to"),
            )],
            vec![ui::button(
                ui::text(language, "pb.delete_selected"),
                format!("pb:{chat}:del"),
            )],
            vec![back(language, format!("lib:ann:{chat}:0"))],
        ]);
        Ok(ui::menu(user, text, rows))
    }
    /// 延後刪除上一條 for the ticked posts (10-03): the set times of one
    /// post's page; the finer steps too while the ticked posts share a time
    /// to step from. `notes` is what the change just made did.
    async fn batch_delay_page(
        &self,
        chat: i64,
        user: i64,
        notes: &[String],
        language: &str,
        at: i64,
    ) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let picks = picks(&self.db, &self.tenant, user, chat, at).await?;
        let posts = library::list_posts(&self.db, &self.scope(chat)).await?;
        let ticked = picked(&picks.posts, &posts);
        ensure!(!ticked.is_empty(), "請先勾選要修改的消息。");
        let current = shared(
            ticked
                .iter()
                .map(|(_, r)| announcement(r).map(|a| a.delete_previous_delay)),
        );
        let preset = |seconds: i64| {
            let label = delay_text(seconds, language);
            ui::button(
                if current == Some(seconds) {
                    format!("✅ {label}")
                } else {
                    label
                },
                format!("pb:{chat}:dl:{seconds}"),
            )
        };
        let mut rows = vec![
            vec![preset(0), preset(60), preset(300)],
            vec![preset(600), preset(1800), preset(3600)],
            vec![preset(10_800), preset(21_600), preset(43_200)],
            vec![preset(MAX_PREVIOUS_DELAY)],
        ];
        if let Some(current) = current {
            let step = |seconds: i64| {
                ui::button(
                    format!(
                        "{}{}",
                        if seconds < 0 { "−" } else { "+" },
                        span(seconds.abs(), language)
                    ),
                    format!(
                        "pb:{chat}:dl:{}",
                        (current + seconds).clamp(0, MAX_PREVIOUS_DELAY)
                    ),
                )
            };
            rows.push(vec![step(-600), step(-60), step(60), step(600)]);
            rows.push(vec![step(-3600), step(3600)]);
        }
        rows.push(vec![back(language, format!("pb:{chat}"))]);
        let mut text = format!(
            "⏳ <b>{}</b>\n\n{}\n{}: {}\n\n{}",
            tr("延後刪除上一條", "延后删除上一条", "Delete previous after"),
            ui::text(language, "pb.apply_hint").replace("{n}", &ticked.len().to_string()),
            tr("目前", "当前", "Current"),
            match current {
                Some(seconds) => delay_text(seconds, language),
                None => tr("各則不同", "各条不同", "they differ").to_owned(),
            },
            tr(
                "新的一則發出後，上一則再留多久才刪除（最長 24 小時）；「刪除上一條」選「是」的消息才會用到。所選消息的時間都相同時，可以用加減按鈕微調。",
                "新的一条发出后，上一条再留多久才删除（最长 24 小时）；“删除上一条”选“是”的消息才会用到。所选消息的时间都相同时，可以用加减按钮微调。",
                "How long the post before stays once a new one is out (24 hours at most); it applies to posts with \"Delete previous\" on. While the ticked posts share a time, the plus and minus buttons adjust it.",
            ),
        );
        for note in notes {
            text.push_str(&format!("\n{}", lang::escape_html(note)));
        }
        Ok(ui::menu(user, text, rows))
    }
    /// 間隔時間 for the ticked posts: the presets of one post's page, or typed.
    async fn batch_interval_page(
        &self,
        chat: i64,
        user: i64,
        language: &str,
        at: i64,
    ) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let picks = picks(&self.db, &self.tenant, user, chat, at).await?;
        let posts = library::list_posts(&self.db, &self.scope(chat)).await?;
        let ticked = picked(&picks.posts, &posts);
        ensure!(!ticked.is_empty(), "請先勾選要修改的消息。");
        let current = shared(ticked.iter().map(|(_, r)| match announcement(r) {
            Some(Announcement {
                schedule: Schedule::Interval { seconds, .. },
                ..
            }) => Some(seconds),
            _ => None,
        }));
        let preset = |seconds: i64| {
            let label = span(seconds, language);
            ui::button(
                if current == Some(seconds) {
                    format!("✅ {label}")
                } else {
                    label
                },
                format!("pb:{chat}:iv:{seconds}"),
            )
        };
        let mut rows: Vec<Vec<Value>> = INTERVALS
            .chunks(3)
            .map(|row| row.iter().map(|s| preset(*s)).collect())
            .collect();
        rows.push(vec![ui::button(
            format!(
                "✏️ {}",
                tr(
                    "自訂（每週固定時間或單次）",
                    "自定义（每周固定时间或单次）",
                    "Custom (weekly or once)",
                )
            ),
            format!("pb:{chat}:iv:custom"),
        )]);
        rows.push(vec![back(language, format!("pb:{chat}"))]);
        Ok(ui::menu(
            user,
            format!(
                "🔁 <b>{}</b>\n\n{}\n\n{}",
                tr("間隔時間", "间隔时间", "Interval"),
                ui::text(language, "pb.apply_hint").replace("{n}", &ticked.len().to_string()),
                tr(
                    "選擇多久發送一次；起點是現在加上間隔。",
                    "选择多久发送一次；起点是现在加上间隔。",
                    "Choose how often they are sent, starting one interval from now.",
                ),
            ),
            rows,
        ))
    }
    /// The prompt for a typed value (`schedule`, `window`, `starts_at`,
    /// `ends_at`) for every ticked post.
    async fn field_prompt(
        &self,
        callback: &Callback,
        chat: i64,
        user: i64,
        field: &str,
        language: &str,
        at: i64,
    ) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let picks = picks(&self.db, &self.tenant, user, chat, at).await?;
        let posts = library::list_posts(&self.db, &self.scope(chat)).await?;
        let count = picked(&picks.posts, &posts).len();
        ensure!(count > 0, "請先勾選要修改的消息。");
        settings::save_session(
            &self.db,
            &self.tenant,
            user,
            &settings::Session {
                origin: ui::callback_origin(callback, self.bot_id),
                chat,
                module: "pb_ui".into(),
                field: field.into(),
                sub: None,
            },
            at,
        )
        .await?;
        let (label, hint, clear) = match field {
            "schedule" => (
                tr(
                    "自訂（每週固定時間或單次）",
                    "自定义（每周固定时间或单次）",
                    "Custom (weekly or once)",
                ),
                "schedule",
                None,
            ),
            "window" => (
                tr("設定時段", "设置时段", "Sending hours"),
                "window",
                Some((tr("全天發送", "全天发送", "Send all day"), "win")),
            ),
            "starts_at" => (
                tr("開始日期", "开始日期", "Start date"),
                "day",
                Some((tr("清除日期", "清除日期", "Clear date"), "sd")),
            ),
            _ => (
                tr("結束日期", "结束日期", "End date"),
                "day",
                Some((tr("清除日期", "清除日期", "Clear date"), "ed")),
            ),
        };
        let mut rows = vec![];
        if let Some((text, action)) = clear {
            rows.push(vec![ui::button(text, format!("pb:{chat}:{action}:clear"))]);
        }
        rows.push(vec![ui::button(
            tr(
                "取消輸入並返回",
                "取消输入并返回",
                "Cancel input and return",
            ),
            format!("pb:{chat}"),
        )]);
        Ok(ui::menu(
            user,
            format!(
                "<b>{label}</b>\n{}\n{}\n{}",
                escape_html(editor::input_hint_text(hint, language)),
                ui::text(language, "pb.apply_hint").replace("{n}", &count.to_string()),
                tr(
                    "十分鐘內回覆，或 /cancel 取消。",
                    "十分钟内回复，或 /cancel 取消。",
                    "Reply within 10 minutes, or /cancel."
                ),
            ),
            rows,
        ))
    }
    /// 刪除所選: asks first; the confirmation carries the ticks' revision.
    async fn delete_confirm(
        &self,
        chat: i64,
        user: i64,
        language: &str,
        at: i64,
    ) -> Result<Effect> {
        let picks = picks(&self.db, &self.tenant, user, chat, at).await?;
        let posts = library::list_posts(&self.db, &self.scope(chat)).await?;
        let count = picked(&picks.posts, &posts).len();
        ensure!(count > 0, "請先勾選要修改的消息。");
        Ok(ui::menu(
            user,
            ui::text(language, "pb.delete_confirm").replace("{n}", &count.to_string()),
            vec![vec![
                ui::button(
                    ui::text(language, "pb.confirm"),
                    format!("pb:{chat}:del:{}", picks.revision),
                ),
                ui::button(ui::text(language, "pb.cancel"), format!("pb:{chat}")),
            ]],
        ))
    }
    /// 套用到其他群組: the chats to copy the ticked posts to.
    async fn targets_page(
        &self,
        chat: i64,
        user: i64,
        page: usize,
        language: &str,
        at: i64,
    ) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let mut picks = picks(&self.db, &self.tenant, user, chat, at).await?;
        let posts = library::list_posts(&self.db, &self.scope(chat)).await?;
        let sources = picked(&picks.posts, &posts);
        let title = format!("📋 <b>{}</b>", ui::text(language, "pb.copy"));
        if sources.is_empty() {
            return Ok(ui::menu(
                user,
                format!(
                    "{title}\n\n{}\n\n{}",
                    ui::text(language, "pb.copy_body"),
                    ui::text(language, "pb.none_selected")
                ),
                vec![
                    vec![ui::button(
                        ui::text(language, "pb.pick_first"),
                        format!("pb:{chat}"),
                    )],
                    vec![back(language, format!("pb:{chat}"))],
                ],
            ));
        }
        let targets = self.copy_targets(chat, user, at).await?;
        self.keep_offered(user, &mut picks, &targets, at).await?;
        let chosen = picks.targets.len();
        let pages = targets.len().div_ceil(TARGET_PAGE).max(1);
        let page = page.min(pages - 1);
        let names: Vec<String> = sources
            .iter()
            .map(|(number, _)| format!("{} {number}", tr("消息", "消息", "Post")))
            .collect();
        let mut text = format!(
            "{title}\n\n{}\n\n{}\n{}",
            ui::text(language, "pb.copy_body"),
            ui::text(language, "pb.copy_posts")
                .replace("{list}", &names.join(tr("、", "、", ", "))),
            ui::text(language, "pb.copy_targets").replace("{n}", &chosen.to_string()),
        );
        if targets.is_empty() {
            text.push_str("\n\n");
            text.push_str(&ui::text(language, "pb.no_targets"));
        }
        let mut rows: Vec<Vec<Value>> = targets
            .iter()
            .skip(page * TARGET_PAGE)
            .take(TARGET_PAGE)
            .map(|(id, name)| {
                vec![ui::button(
                    format!(
                        "{} {}",
                        if picks.targets.contains(id) {
                            "✅"
                        } else {
                            "❌"
                        },
                        ui::short(name, 32)
                    ),
                    format!("pb:{chat}:tg:{id}:{page}"),
                )]
            })
            .collect();
        let mut nav = vec![];
        if page > 0 {
            nav.push(ui::button("◀", format!("pb:{chat}:tp:{}", page - 1)));
        }
        if page + 1 < pages {
            nav.push(ui::button("▶", format!("pb:{chat}:tp:{}", page + 1)));
        }
        if !nav.is_empty() {
            rows.push(nav);
        }
        if !targets.is_empty() {
            let tags: Vec<Value> = groupcmds::tags(&self.db, &self.tenant, user)
                .await?
                .into_iter()
                .filter(|(_, _, count)| *count > 0)
                .take(TAG_BUTTONS)
                .map(|(id, name, _)| ui::button(format!("🏷 {name}"), format!("pb:{chat}:tt:{id}")))
                .collect();
            if !tags.is_empty() {
                rows.push(tags);
            }
            rows.push(vec![
                ui::button(ui::text(language, "pb.all"), format!("pb:{chat}:ta:{page}")),
                ui::button(
                    ui::text(language, "pb.clear"),
                    format!("pb:{chat}:tn:{page}"),
                ),
            ]);
        }
        if chosen > 0 {
            rows.push(vec![ui::button(
                ui::text(language, "pb.copy_go").replace("{n}", &chosen.to_string()),
                format!("pb:{chat}:go:{}", picks.revision),
            )]);
        }
        rows.push(vec![back(language, format!("pb:{chat}"))]);
        Ok(ui::menu(user, text, rows))
    }
    /// The copy, spelled out before it is made.
    async fn copy_confirm(
        &self,
        chat: i64,
        user: i64,
        revision: i64,
        language: &str,
        at: i64,
    ) -> Result<Effect> {
        let picks = picks(&self.db, &self.tenant, user, chat, at).await?;
        ensure!(picks.revision == revision, "選擇已變更，請重新確認。");
        let posts = library::list_posts(&self.db, &self.scope(chat)).await?;
        let sources = copy_check(&picks.posts, &picks.targets, &posts)?;
        Ok(ui::menu(
            user,
            ui::text(language, "pb.copy_confirm")
                .replace("{posts}", &sources.len().to_string())
                .replace("{targets}", &picks.targets.len().to_string())
                .replace(
                    "{total}",
                    &(sources.len() * picks.targets.len()).to_string(),
                ),
            vec![vec![
                ui::button(
                    ui::text(language, "pb.confirm"),
                    format!("pb:{chat}:go:{revision}:yes"),
                ),
                ui::button(ui::text(language, "pb.cancel"), format!("pb:{chat}:to")),
            ]],
        ))
    }
}

/// The ticked posts (`ids`) a copy to `targets` takes, within the limits.
pub(crate) fn copy_check<'a>(
    ids: &[String],
    targets: &[i64],
    posts: &'a [Record],
) -> Result<Vec<(usize, &'a Record)>> {
    let sources = picked(ids, posts);
    if sources.is_empty() {
        ensure!(ids.is_empty(), "來源消息已刪除，請重新選擇。");
        bail!("請先勾選要修改的消息。");
    }
    ensure!(!targets.is_empty(), "請先選擇要套用的群組。");
    ensure!(
        targets.len() <= MAX_TARGETS && sources.len() * targets.len() <= MAX_COPIES,
        "一次最多複製 200 則、20 個群組。"
    );
    Ok(sources)
}
fn back(language: &str, data: String) -> Value {
    ui::button(lang::choose(language, "« 返回", "« 返回", "« Back"), data)
}
/// Why a post or a chat could not be changed, for the page.
fn reason(error: &anyhow::Error, language: &str) -> String {
    error_text(error, language).unwrap_or_else(|| ui::text(language, "pb.failed_generic"))
}
/// Menu HTML's length as the platform counts it: tags and escapes read as
/// the text they stand for.
fn shown_length(html: &str) -> usize {
    ui::plain_text(&json!({"text":html,"parse_mode":"HTML"}))
        .encode_utf16()
        .count()
}
/// `lines` under `text`, a blank line between, as many as fit in
/// [`MESSAGE_ROOM`]; the rest are only counted (09-29 review: 100 failed
/// posts, each with its reason, made the platform refuse the whole page).
fn append_lines(text: &mut String, lines: &[String], language: &str) {
    if lines.is_empty() {
        return;
    }
    text.push('\n');
    let size = |line: &str| shown_length(line) + 1;
    let mut used = shown_length(text);
    let more = ui::text(language, "pb.more_lines");
    let room = if used + lines.iter().map(|l| size(l)).sum::<usize>() <= MESSAGE_ROOM {
        MESSAGE_ROOM
    } else {
        // Kept for the count line (its {n} becomes a few digits).
        MESSAGE_ROOM.saturating_sub(size(&more) + 3)
    };
    for (index, line) in lines.iter().enumerate() {
        used += size(line);
        text.push('\n');
        if used > room {
            text.push_str(&more.replace("{n}", &(lines.len() - index).to_string()));
            return;
        }
        text.push_str(line);
    }
}
/// `⚠️ 消息 3：…` for each post that could not be changed.
fn failure_notes(failed: &[(usize, anyhow::Error)], language: &str) -> Vec<String> {
    failed
        .iter()
        .map(|(number, error)| {
            ui::text(language, "pb.failed")
                .replace("{n}", &number.to_string())
                .replace("{reason}", &escape_html(&reason(error, language)))
        })
        .collect()
}
