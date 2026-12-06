//! Group cards (A2): each group's own card setting, titles and artwork, the
//! group `@mention` trigger, and the private management menus. Since 09-28
//! (使用者逐項核對) a title is plain text set per group: a member with one is
//! VIP (the group's VIP layout, the title in the capsule with a gold tick),
//! one without is 普通 (the normal layout, 「普通」 in the capsule).
use super::{emoji, engine::Engine, lang, permission, settings, ui};
// The @mention helpers other features share live in `mentions` since 群名片
// was paused (09-29); the card names them as before.
pub(crate) use super::mentions::resolve;
pub use super::mentions::{Target, has_mention, mention_of};
use crate::{
    content::{
        card::{self, Art, CardData, Details, Style},
        delivery::AfterSend,
        welcome,
    },
    db::Database,
    model::{Callback, Effect, Message, Scope, User},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

/// Per-group card settings (module `card`). Settings stored before 09-28 are
/// read through [`upgrade`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, remote = "Self")]
pub struct CardSettings {
    pub enabled: bool,
    /// The layout of 普通 members: everyone not on the group's 尊贵 list
    /// (1.1). Everyone mentioned by someone who may call cards up gets one
    /// (09-28: 「有头衔才出」 was dropped; an old `scope` is kept in `rest`,
    /// not read).
    pub style_normal: String,
    /// The layout of 尊贵 members (the group's list, `card_titles`).
    pub style_vip: String,
    /// Before 1.1, who could call cards up: `admins`, `all`, or `users`
    /// (the list). Kept as stored, no longer read: the list decides.
    pub trigger: String,
    pub cooldown: i64,
    /// The terminal's and the gold ring's footer text; empty uses
    /// "由 @bot 生成".
    pub label: String,
    /// 名片呼叫名單 (1.1): who may call a card up by @mentioning someone;
    /// with nobody listed, the group's creator alone (see [`calls_cards`]).
    pub trigger_users: Vec<i64>,
    /// Every member may call a card up by @mentioning someone (10-01, the
    /// 業主: 「需要普通用户也能艾特识别」). On unless switched off, for the
    /// groups from before too; off, 名片呼叫名單 decides again.
    pub everyone_calls: bool,
    /// 普通名單 (09-30, 業主「普通用户添加了不显示有谁」): the members set
    /// to regular, shown as a list. It changes no card (whoever is not
    /// 尊贵 gets the regular one); it keeps whom the group set, and a
    /// member is on one list or the other (see [`edit_regulars`]).
    pub regular_users: Vec<i64>,
    /// 普通頭銜 (10-03, 業主「普通用戶也要可以自定義頭銜」): the titles of
    /// members on the 普通 list, by member; the capsule reads one in place
    /// of 普通, without the tick.
    pub regular_titles: BTreeMap<i64, String>,
    /// Only members on the 尊贵 or the 普通 list get a card (09-30, 業主
    /// 「普通用户和尊贵用户使用一样，都是统一添加才会有」); off, everyone
    /// mentioned does, regular unless 尊贵 (1.1). On unless switched off,
    /// for the groups from before too.
    pub listed_only: bool,
    /// Print the member's phone number, when they made it visible (the
    /// identity service sees it; the Bot API never does), 09-26.
    pub show_phone: bool,
    /// Seconds after it lands that a card in the group is deleted (0: kept);
    /// its own setting, apart from 自動刪除 (09-27).
    pub delete_after: i64,
    /// Stored keys this version does not read (an old `scope`), kept as they
    /// were when a page writes the whole setting back, so they are still
    /// there should an option come back.
    #[serde(flatten)]
    pub rest: serde_json::Map<String, Value>,
}
/// The most members a trigger list holds.
pub const MAX_TRIGGER_USERS: usize = 100;
/// The most members the 普通 list holds, as the 尊贵 one ([`MAX_TITLES`]).
pub const MAX_REGULAR_USERS: usize = 1000;
impl Default for CardSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            style_normal: "glass".into(),
            style_vip: "black_gold".into(),
            trigger: "admins".into(),
            cooldown: 20,
            label: String::new(),
            trigger_users: vec![],
            everyone_calls: true,
            regular_users: vec![],
            regular_titles: BTreeMap::new(),
            listed_only: true,
            show_phone: false,
            delete_after: 0,
            rest: serde_json::Map::new(),
        }
    }
}
impl Serialize for CardSettings {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        CardSettings::serialize(self, serializer)
    }
}
impl<'de> Deserialize<'de> for CardSettings {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut stored = Value::deserialize(deserializer)?;
        upgrade(&mut stored);
        CardSettings::deserialize(stored).map_err(serde::de::Error::custom)
    }
}
/// The layouts a card can use: 黑金 and 毛玻璃 on the owner's reference card
/// of 09-28, 终端, 金环 (the black-gold of 09-26), and 頭像虛化 (1.1
/// 補六十四: the owner's sample of 11-03 over the member's blurred photo).
pub const STYLES: [&str; 5] = ["glass", "terminal", "black_gold", "gold_ring", "blur"];
/// Settings stored before 09-28 read as today's (09-28 使用者逐項核對): the one
/// layout everyone had becomes the layout of members without a title — but
/// black-gold becomes glass, as members without a title get glass. A stored
/// `scope` (`ranked`, graded members only; `titled`, members with a title
/// only, dropped the day it came) stays as it was and is no longer read:
/// members without a title are 普通 and get a card like everyone.
pub fn upgrade(stored: &mut Value) {
    let Some(fields) = stored.as_object_mut() else {
        return;
    };
    if let Some(old) = fields.remove("style")
        && !fields.contains_key("style_normal")
    {
        let old = old.as_str().unwrap_or_default();
        let normal = if STYLES.contains(&old) && old != "black_gold" {
            old
        } else {
            "glass"
        };
        fields.insert("style_normal".into(), json!(normal));
    }
}

/// The longest title, in characters.
pub const MAX_TITLE: usize = 20;
/// The most lines one 设置头衔 input may carry.
pub const MAX_TITLE_LINES: usize = 50;
/// Members on one page of the titles list.
pub const TITLES_PAGE: i64 = 10;
/// Room for the per-line report of a 设置头衔 result, in UTF-16 units as
/// the platform counts them: a message holds 4096, the heading the rest.
const TITLE_REPORT_ROOM: usize = 3500;
/// The most titles one group holds (09-28 review: any id is accepted, so
/// without a limit pasted ids could grow the table without end).
pub const MAX_TITLES: i64 = 1000;
/// The most @usernames the bot has not seen that one 设置头衔 input asks the
/// lookup service about.
pub const MAX_TITLE_LOOKUPS: usize = 5;
/// A member's title in this group, with when it was set (the list's delete
/// button carries it, so a page older than the title cannot remove it).
async fn title_row(db: &Database, scope: &Scope, user: i64) -> Result<Option<(String, i64)>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT title,updated_at FROM card_titles WHERE tenant=? AND chat_id=? AND user_id=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_optional(&db.pool)
    .await?)
}
/// A member's title in this group (09-28: titles belong to each group).
pub async fn title(db: &Database, scope: &Scope, user: i64) -> Result<Option<String>> {
    Ok(title_row(db, scope, user).await?.map(|(title, _)| title))
}
/// A title as typed: trimmed, 1 to 20 characters on one line.
pub fn clean_title(text: &str) -> Result<String> {
    let title = text.trim();
    ensure!(
        !title.is_empty() && title.chars().count() <= MAX_TITLE && !title.contains(['\n', '\r']),
        "頭銜需為 1 至 20 字，不能換行。"
    );
    Ok(title.to_owned())
}
/// A new title refused: the group already holds [`MAX_TITLES`].
#[derive(Debug, thiserror::Error)]
#[error("本群頭銜已達 1000 人上限，請先刪除一些。")]
pub struct TitlesFull;
/// Give a member a title in this group; returns the one it replaces. A new
/// title in a group that holds [`MAX_TITLES`] fails with [`TitlesFull`].
pub async fn set_title(
    db: &Database,
    scope: &Scope,
    user: i64,
    title: &str,
    actor: i64,
    at: i64,
) -> Result<Option<String>> {
    ensure!(user > 0, "使用者編號無效。");
    let title = clean_title(title)?;
    let mut tx = db.pool.begin().await?;
    let previous: Option<String> = sqlx::query_scalar(
        &db.sql("SELECT title FROM card_titles WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    if previous.is_none() {
        let held: i64 = sqlx::query_scalar(
            &db.sql("SELECT COUNT(*) FROM card_titles WHERE tenant=? AND chat_id=?"),
        )
        .bind(&scope.tenant)
        .bind(scope.chat)
        .fetch_one(&mut *tx)
        .await?;
        if held >= MAX_TITLES {
            return Err(TitlesFull.into());
        }
    }
    if previous.is_some() {
        sqlx::query(&db.sql(
            "UPDATE card_titles SET title=?,set_by=?,updated_at=? WHERE tenant=? AND chat_id=? AND user_id=?",
        ))
        .bind(&title)
        .bind(actor)
        .bind(at)
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(user)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query(&db.sql(
            "INSERT INTO card_titles (tenant,chat_id,user_id,title,set_by,updated_at) VALUES (?,?,?,?,?,?)",
        ))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(user)
        .bind(&title)
        .bind(actor)
        .bind(at)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(previous)
}
/// Put a member on this group's 尊贵 list (1.1) without a title, keeping the
/// title they have; false when they were on it already. A group that holds
/// [`MAX_TITLES`] takes nobody new ([`TitlesFull`]).
pub async fn set_premium(
    db: &Database,
    scope: &Scope,
    user: i64,
    actor: i64,
    at: i64,
) -> Result<bool> {
    ensure!(user > 0, "使用者編號無效。");
    let mut tx = db.pool.begin().await?;
    let held: i64 = sqlx::query_scalar(
        &db.sql("SELECT COUNT(*) FROM card_titles WHERE tenant=? AND chat_id=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_one(&mut *tx)
    .await?;
    let added = sqlx::query(&db.sql(
        "INSERT OR IGNORE INTO card_titles (tenant,chat_id,user_id,title,set_by,updated_at) VALUES (?,?,?,'',?,?)",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .bind(actor)
    .bind(at)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if added && held >= MAX_TITLES {
        tx.rollback().await?;
        return Err(TitlesFull.into());
    }
    tx.commit().await?;
    Ok(added)
}
/// Take a member's title away in this group, leaving them 尊贵 (1.1: the
/// capsule then reads 尊贵); returns the one removed, `None` when they had
/// none.
pub async fn clear_title(
    db: &Database,
    scope: &Scope,
    user: i64,
    actor: i64,
    at: i64,
) -> Result<Option<String>> {
    let Some((previous, _)) = title_row(db, scope, user)
        .await?
        .filter(|(title, _)| !title.is_empty())
    else {
        return Ok(None);
    };
    sqlx::query(&db.sql(
        "UPDATE card_titles SET title='',set_by=?,updated_at=? WHERE tenant=? AND chat_id=? AND user_id=?",
    ))
    .bind(actor)
    .bind(at)
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .execute(&db.pool)
    .await?;
    Ok(Some(previous))
}
/// Take a member off this group's 尊贵 list (设为普通, 1.1), their title with
/// them; returns the title they had (empty: none). With `revision`, only
/// while their entry is still the one set then (a list page older than it
/// removes nothing).
pub async fn remove_premium(
    db: &Database,
    scope: &Scope,
    user: i64,
    revision: Option<i64>,
) -> Result<Option<String>> {
    let mut tx = db.pool.begin().await?;
    let row: Option<(String, i64)> = sqlx::query_as(&db.sql(
        "SELECT title,updated_at FROM card_titles WHERE tenant=? AND chat_id=? AND user_id=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((previous, at)) = row.filter(|(_, at)| revision.is_none_or(|r| r == *at)) else {
        return Ok(None);
    };
    let removed = sqlx::query(&db.sql(
        "DELETE FROM card_titles WHERE tenant=? AND chat_id=? AND user_id=? AND updated_at=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .bind(at)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((removed.rows_affected() == 1).then_some(previous))
}
/// 普通名單 (09-30): put members on it and take others off, in one edit of
/// the group's card settings. A full list takes nobody more (they are
/// regular all the same); 设为普通 checks the room first. Whoever leaves the
/// list leaves their 普通 title behind (10-03).
pub async fn edit_regulars(
    db: &Database,
    scope: &Scope,
    add: &[i64],
    remove: &[i64],
) -> Result<()> {
    db.edit_settings(scope, "card", |stored| {
        let mut card: CardSettings = serde_json::from_value(stored)?;
        card.regular_users.retain(|user| !remove.contains(user));
        card.regular_titles.retain(|user, _| !remove.contains(user));
        for user in add {
            if !card.regular_users.contains(user) && card.regular_users.len() < MAX_REGULAR_USERS {
                card.regular_users.push(*user);
            }
        }
        Ok(serde_json::to_value(card)?)
    })
    .await
}
/// 普通頭銜 (10-03): give members on the 普通 list a title, or take it away
/// (an empty one), in one edit of the group's card settings. Whom the list
/// does not hold is passed over.
pub async fn edit_regular_titles(
    db: &Database,
    scope: &Scope,
    titles: &[(i64, String)],
) -> Result<()> {
    db.edit_settings(scope, "card", |stored| {
        let mut card: CardSettings = serde_json::from_value(stored)?;
        for (user, title) in titles {
            if title.is_empty() {
                card.regular_titles.remove(user);
            } else if card.regular_users.contains(user) {
                card.regular_titles.insert(*user, title.clone());
            }
        }
        Ok(serde_json::to_value(card)?)
    })
    .await
}
/// One page of this group's titles, newest first: (member, title, set at),
/// and how many members have one.
pub async fn titles(
    db: &Database,
    scope: &Scope,
    page: i64,
) -> Result<(Vec<(i64, String, i64)>, i64)> {
    let rows = sqlx::query_as(&db.sql(
        "SELECT user_id,title,updated_at FROM card_titles WHERE tenant=? AND chat_id=? ORDER BY updated_at DESC,user_id LIMIT ? OFFSET ?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(TITLES_PAGE)
    .bind(page.max(0) * TITLES_PAGE)
    .fetch_all(&db.pool)
    .await?;
    let total: i64 = sqlx::query_scalar(
        &db.sql("SELECT COUNT(*) FROM card_titles WHERE tenant=? AND chat_id=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_one(&db.pool)
    .await?;
    Ok((rows, total))
}
/// Every title of this group in the list's order, newest first: (member,
/// title, set at). At most [`MAX_TITLES`] (網頁後台 shows them in one table).
pub(crate) async fn all_titles(db: &Database, scope: &Scope) -> Result<Vec<(i64, String, i64)>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT user_id,title,updated_at FROM card_titles WHERE tenant=? AND chat_id=? ORDER BY updated_at DESC,user_id LIMIT ?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(2 * MAX_TITLES)
    .fetch_all(&db.pool)
    .await?)
}
/// Who a 设置头衔 line names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Who {
    Id(i64),
    Username(String),
}
/// Why a 设置头衔 line was not applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineError {
    Format,
    TooLong,
    NotFound,
    /// An unseen @username past the [`MAX_TITLE_LOOKUPS`] asked about.
    Unasked,
    /// A new title in a group that holds [`MAX_TITLES`].
    Full,
}
/// What a 设为尊贵 line does (1.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TitleEdit {
    /// `@username` alone: onto the 尊贵 list, any title kept.
    Keep,
    /// `@username title`: onto the list with this title.
    Set(String),
    /// `@username -`: the title cleared, still 尊贵.
    Clear,
}
/// Who a line names: `@username` or a user id.
fn parse_who(who: &str) -> Result<Who, LineError> {
    Ok(match who.strip_prefix('@') {
        Some(name)
            if (4..=32).contains(&name.len())
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') =>
        {
            Who::Username(name.to_owned())
        }
        Some(_) => return Err(LineError::Format),
        None => Who::Id(
            who.parse::<i64>()
                .ok()
                .filter(|id| *id > 0)
                .ok_or(LineError::Format)?,
        ),
    })
}
/// One 设为尊贵 line (1.1): `@username` or `user_id` alone, or with a title,
/// or with `-` (clear the title).
pub fn parse_title_line(line: &str) -> Result<(Who, TitleEdit), LineError> {
    let line = line.trim();
    let Some((who, title)) = line.split_once(char::is_whitespace) else {
        return Ok((parse_who(line)?, TitleEdit::Keep));
    };
    let who = parse_who(who)?;
    let title = title.trim();
    if title == "-" {
        return Ok((who, TitleEdit::Clear));
    }
    if title.chars().count() > MAX_TITLE {
        return Err(LineError::TooLong);
    }
    Ok((who, TitleEdit::Set(title.to_owned())))
}

/// Where a change to a group's cards came from (網頁後台 1.1 補五十五): the
/// same change and the same record either way; the web page's records say
/// so (`source: web`), as its settings' do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Via {
    Telegram,
    Web,
}
impl Via {
    /// A record's body, marked as the web's when it is.
    pub(crate) fn mark(self, mut body: Value) -> Value {
        if self == Self::Web {
            body["source"] = json!("web");
        }
        body
    }
}
/// The member a 设为尊贵／设为普通 line names, as its result shows them: their
/// name as last seen (a line with a user id) or the @username typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LineTarget {
    pub user: i64,
    pub shown: String,
}
/// What one 设为尊贵 line did (1.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TitleOutcome {
    Failed(LineError),
    /// Onto the 尊贵 list.
    Premium(LineTarget),
    /// On it already (any title kept).
    AlreadyPremium(LineTarget),
    /// Given this title (onto the list if they were not).
    Set(LineTarget, String),
    /// Their title cleared, still 尊贵.
    Cleared(LineTarget),
    /// `-` for someone without a title.
    Untitled(LineTarget),
}
/// What one 设为普通 line did (09-30; titles 10-03).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NormalOutcome {
    Failed(LineError),
    /// The 普通 list is full and they were not on it: nothing changed.
    Full(LineTarget),
    /// Off the 尊贵 list (`was_premium`), onto the 普通 one (`added`),
    /// and their 普通 title changed (`retitled`, empty: cleared).
    Changed {
        target: LineTarget,
        was_premium: bool,
        added: bool,
        retitled: Option<String>,
    },
    /// On the list already, and the line changed nothing.
    Unchanged(LineTarget),
}
/// One typed line and what it did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReportLine<T> {
    /// From 1, as typed (blank lines left out).
    pub number: usize,
    pub line: String,
    pub outcome: T,
}
/// 设为尊贵／设置头衔 applied: each line, and how many were made 尊贵, given a
/// title, cleared of one, or failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TitlesReport {
    pub lines: Vec<ReportLine<TitleOutcome>>,
    pub premium: usize,
    pub set: usize,
    pub cleared: usize,
    pub failed: usize,
}
/// 设为普通 applied: each line, and how many were made 普通, had their 普通
/// title changed, or failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NormalReport {
    pub lines: Vec<ReportLine<NormalOutcome>>,
    pub moved: usize,
    pub retitled: usize,
    pub failed: usize,
}
/// 名片呼叫名單 新增 (1.1): who was added, or why nobody was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CallersAdded {
    /// These entries name nobody the bot knows: nobody was added.
    Unknown(Vec<String>),
    /// Nothing was named, and the list is empty.
    Nothing,
    /// Added (none when all were listed already), and how many the list
    /// holds now.
    Added { added: Vec<i64>, count: usize },
}

/// Each group's artwork per layout (09-28; before, one set served every
/// group), stored base64 in the database so it can be replaced without a
/// deployment.
pub async fn art(db: &Database, scope: &Scope, style: &str) -> Result<Art> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        &db.sql("SELECT kind,body FROM card_group_assets WHERE tenant=? AND chat_id=? AND style=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(style)
    .fetch_all(&db.pool)
    .await?;
    let mut art = Art::default();
    for (kind, body) in rows {
        let bytes = STANDARD.decode(body).ok();
        match kind.as_str() {
            "background" => art.background = bytes,
            "overlay" => art.overlay = bytes,
            _ => {}
        }
    }
    Ok(art)
}
/// Store a group's artwork for a layout: a background is cut to the layout's
/// canvas and kept as JPEG; an overlay keeps its transparency. The bytes as
/// stored.
pub async fn put_art(
    db: &Database,
    scope: &Scope,
    style: &str,
    kind: &str,
    bytes: &[u8],
    at: i64,
) -> Result<Vec<u8>> {
    ensure!(STYLES.contains(&style), "版式無效。");
    ensure!(matches!(kind, "background" | "overlay"), "素材種類無效。");
    ensure!(bytes.len() <= 2 * 1024 * 1024, "素材需在 2MB 以內。");
    // Decoding, cutting and encoding are CPU work: off the async workers, so
    // the other chats' updates keep moving meanwhile (09-28 review).
    let (layout, background, owned) = (Style::parse(style), kind == "background", bytes.to_vec());
    let body = tokio::task::spawn_blocking(move || {
        if background {
            card::normalize_background(layout, &owned)
        } else {
            card::validate_art(&owned).map(|()| owned)
        }
    })
    .await
    .context("artwork processing stopped")??;
    store_art(db, scope, style, kind, &STANDARD.encode(&body), at).await?;
    Ok(body)
}
/// 內建底圖庫 (10-19): store a gallery preset as the group's background for
/// a layout — its bytes as they are (already the layout's canvas, JPEG), so
/// the menu tells a pick from an upload by the bytes alone.
pub async fn put_preset(
    db: &Database,
    scope: &Scope,
    style: &str,
    preset: &card::Preset,
    at: i64,
) -> Result<()> {
    ensure!(STYLES.contains(&style), "版式無效。");
    ensure!(preset.style.key() == style, "版式無效。");
    store_art(
        db,
        scope,
        style,
        "background",
        &STANDARD.encode(preset.bytes),
        at,
    )
    .await
}
/// Write one artwork row (base64 body), replacing the layout's existing one.
async fn store_art(
    db: &Database,
    scope: &Scope,
    style: &str,
    kind: &str,
    body: &str,
    at: i64,
) -> Result<()> {
    let updated = sqlx::query(&db.sql(
        "UPDATE card_group_assets SET body=?,updated_at=? WHERE tenant=? AND chat_id=? AND style=? AND kind=?",
    ))
    .bind(body)
    .bind(at)
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(style)
    .bind(kind)
    .execute(&db.pool)
    .await?;
    if updated.rows_affected() == 0 {
        sqlx::query(&db.sql(
            "INSERT INTO card_group_assets (tenant,chat_id,style,kind,body,updated_at) VALUES (?,?,?,?,?,?)",
        ))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(style)
        .bind(kind)
        .bind(body)
        .bind(at)
        .execute(&db.pool)
        .await?;
    }
    Ok(())
}
/// 底圖庫的自訂圖 (1.1 補六十, 10-27): every background uploaded on this bot
/// joins its layout's gallery, shared by all the bot's groups (the user:
/// 所有群共用), newest first, at most this many a layout — the oldest goes
/// (a group using it keeps its background: a pick copies the bytes).
pub const GALLERY_UPLOADS: usize = 20;
/// One picture of the shared gallery, without its bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upload {
    /// [`upload_id`] of the stored JPEG: the same picture is one entry.
    pub id: String,
    pub uploaded_by: i64,
    /// The group it was uploaded for (on record only).
    pub source_chat: i64,
    /// Uploaded, or uploaded again (it then moves to the front).
    pub created_at: i64,
}
/// A gallery picture's id: the start of its bytes' SHA-256, hex.
pub fn upload_id(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))[..12].to_owned()
}
/// Whether `id` could be one of [`upload_id`]'s (what a button or the page
/// may name).
pub fn is_upload_id(id: &str) -> bool {
    id.len() == 12
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
/// Where a layout's background in a group comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    /// Nothing stored: the built-in default, the gallery's first.
    Default,
    /// A preset, 1-based.
    Preset(usize),
    /// A shared upload, by its place among the uploads (newest first).
    Upload(usize),
    /// An upload the gallery no longer has (or one stored before 1.1 補六十).
    Custom,
}
impl Choice {
    /// Its place in the gallery, 0-based (the default, the presets, then
    /// the uploads); `None` for a picture the gallery does not have.
    pub(crate) fn place(self, presets: usize) -> Option<usize> {
        match self {
            Self::Default => Some(0),
            Self::Preset(n) => Some(n),
            Self::Upload(i) => Some(presets + 1 + i),
            Self::Custom => None,
        }
    }
}
/// A layout's gallery uploads, newest first.
pub async fn gallery_uploads(db: &Database, tenant: &str, style: &str) -> Result<Vec<Upload>> {
    let rows: Vec<(String, i64, i64, i64)> = sqlx::query_as(&db.sql(
        "SELECT id,uploaded_by,source_chat,created_at FROM card_gallery WHERE tenant=? AND style=? ORDER BY created_at DESC, id",
    ))
    .bind(tenant)
    .bind(style)
    .fetch_all(&db.pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, uploaded_by, source_chat, created_at)| Upload {
            id,
            uploaded_by,
            source_chat,
            created_at,
        })
        .collect())
}
/// One gallery upload's bytes (JPEG, the layout's canvas).
pub async fn gallery_upload(
    db: &Database,
    tenant: &str,
    style: &str,
    id: &str,
) -> Result<Option<Vec<u8>>> {
    let body: Option<String> = sqlx::query_scalar(
        &db.sql("SELECT body FROM card_gallery WHERE tenant=? AND style=? AND id=?"),
    )
    .bind(tenant)
    .bind(style)
    .bind(id)
    .fetch_optional(&db.pool)
    .await?;
    Ok(body.and_then(|b| STANDARD.decode(b).ok()))
}
/// Every gallery upload's bytes of a layout, by id (the overview picture).
async fn gallery_upload_bodies(
    db: &Database,
    tenant: &str,
    style: &str,
) -> Result<HashMap<String, Vec<u8>>> {
    let rows: Vec<(String, String)> =
        sqlx::query_as(&db.sql("SELECT id,body FROM card_gallery WHERE tenant=? AND style=?"))
            .bind(tenant)
            .bind(style)
            .fetch_all(&db.pool)
            .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, body)| Some((id, STANDARD.decode(body).ok()?)))
        .collect())
}
/// Keep an uploaded background (as stored for the group) in its layout's
/// gallery: a picture already there moves to the front; past
/// [`GALLERY_UPLOADS`], the oldest go. Its id.
pub async fn keep_upload(
    db: &Database,
    scope: &Scope,
    style: &str,
    bytes: &[u8],
    actor: i64,
    at: i64,
) -> Result<String> {
    ensure!(STYLES.contains(&style), "版式無效。");
    let id = upload_id(bytes);
    let moved = sqlx::query(
        &db.sql("UPDATE card_gallery SET created_at=? WHERE tenant=? AND style=? AND id=?"),
    )
    .bind(at)
    .bind(&scope.tenant)
    .bind(style)
    .bind(&id)
    .execute(&db.pool)
    .await?;
    if moved.rows_affected() == 0 {
        sqlx::query(&db.sql(
            "INSERT INTO card_gallery (tenant,style,id,body,uploaded_by,source_chat,created_at) VALUES (?,?,?,?,?,?,?)",
        ))
        .bind(&scope.tenant)
        .bind(style)
        .bind(&id)
        .bind(STANDARD.encode(bytes))
        .bind(actor)
        .bind(scope.chat)
        .bind(at)
        .execute(&db.pool)
        .await?;
    }
    for old in gallery_uploads(db, &scope.tenant, style)
        .await?
        .iter()
        .skip(GALLERY_UPLOADS)
    {
        remove_upload(db, &scope.tenant, style, &old.id).await?;
    }
    Ok(id)
}
/// Take a picture out of the shared gallery; whether it was there. Groups
/// using it keep their background.
pub async fn remove_upload(db: &Database, tenant: &str, style: &str, id: &str) -> Result<bool> {
    let removed =
        sqlx::query(&db.sql("DELETE FROM card_gallery WHERE tenant=? AND style=? AND id=?"))
            .bind(tenant)
            .bind(style)
            .bind(id)
            .execute(&db.pool)
            .await?;
    Ok(removed.rows_affected() > 0)
}
pub async fn remove_art(db: &Database, scope: &Scope, style: &str, kind: &str) -> Result<()> {
    sqlx::query(
        &db.sql(
            "DELETE FROM card_group_assets WHERE tenant=? AND chat_id=? AND style=? AND kind=?",
        ),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(style)
    .bind(kind)
    .execute(&db.pool)
    .await?;
    Ok(())
}
/// A layout's name, as the settings pages call it.
pub fn style_name(language: &str, style: &str) -> String {
    ui::text(language, &format!("choice.{style}"))
}

/// The single mentioned member in a message, if the message is only a mention.
pub fn mention_target(message: &Message) -> Option<Target> {
    // A premium emoji beside the mention is decoration, not a second
    // entity (09-29: 「@someone 🎉」 with a member emoji made no card).
    let entities: Vec<&Value> = message
        .entities
        .iter()
        .chain(message.caption_entities.iter())
        .filter(|e| e["type"] != "custom_emoji")
        .collect();
    if entities.len() != 1 {
        return None;
    }
    mention_of(entities[0], &message.text())
}
fn display_name(user: &User) -> String {
    let name = format!("{} {}", user.first_name, user.last_name);
    let name = name.trim().to_owned();
    if name.is_empty() {
        user.id.to_string()
    } else {
        name
    }
}
/// Which photo a member has is asked again after this long; until then a
/// repeated card reuses what was fetched (a new photo shows within the hour).
pub const PHOTO_CHECK_SECONDS: i64 = 3600;
/// Profile photo bytes kept by the platform's unique file id (about 20 KB each).
const PHOTO_ENTRIES: usize = 512;
/// Sent cards remembered by what is drawn on them (a file id each).
const CARD_ENTRIES: usize = 4096;
/// Bumped when the drawing changes, so an older picture is never reused.
// d10: titles, and the owner's reference layout for black-gold and glass (09-28).
// d11: black-gold's and glass's built-in backgrounds are Codex artwork (09-28),
// or the drawing again should `card::BACKDROP` go back to it.
// d12: the phone number in the info row (ID｜电话｜LANGUAGE), grouped as its
// country writes it, on every style (09-28 晚).
const CARD_DRAWING: &str = match card::BACKDROP {
    card::Backdrop::Artwork => "d12-codex-phone-row",
    card::Backdrop::Drawn => "d12-drawn-phone-row",
};
/// A member's current profile photo as the platform names it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PhotoRef {
    unique: String,
    file: String,
}
#[derive(Default)]
struct Photos {
    /// (tenant, member) → (checked at, current photo or none).
    current: HashMap<(String, i64), (i64, Option<PhotoRef>)>,
    /// unique id → (last used, bytes).
    bytes: HashMap<String, (i64, Arc<Vec<u8>>)>,
    /// (tenant, card fingerprint) → (last used, the platform's file id).
    cards: HashMap<(String, String), (i64, String)>,
    /// (tenant, member) → (checked at, visible phone number or none): the
    /// stored numbers (member_phones) as last read or written.
    phones: HashMap<(String, i64), (i64, Option<String>)>,
    /// (tenant, member) → a failed lookup is not tried again before this.
    phone_retry: HashMap<(String, i64), (i64, ())>,
    /// (tenant, chat, member) → (seen at, the tag their latest message there
    /// carried, or none).
    tags: HashMap<(String, i64, i64), (i64, Option<String>)>,
}
fn photos() -> &'static Mutex<Photos> {
    static PHOTOS: OnceLock<Mutex<Photos>> = OnceLock::new();
    PHOTOS.get_or_init(Mutex::default)
}
/// Drop the least recently used entry once a map is full.
fn make_room<K: Clone + Eq + std::hash::Hash, V>(map: &mut HashMap<K, (i64, V)>, limit: usize) {
    if map.len() >= limit
        && let Some(oldest) = map
            .iter()
            .min_by_key(|(_, (used, _))| *used)
            .map(|(key, _)| key.clone())
    {
        map.remove(&oldest);
    }
}
/// Which photo the member has now: remembered for [`PHOTO_CHECK_SECONDS`],
/// otherwise one platform round trip (the photo list). The chosen size is the
/// smallest that still fills the largest circle, the gold ring's 220 pixels
/// (usually 320 px).
async fn photo_ref(engine: &Engine, user: i64, now: i64) -> Option<PhotoRef> {
    let key = (engine.tenant.clone(), user);
    if let Some((checked, photo)) = photos()
        .lock()
        .ok()
        .and_then(|p| p.current.get(&key).cloned())
        && (0..PHOTO_CHECK_SECONDS).contains(&(now - checked))
    {
        return photo;
    }
    let listed = engine
        .api
        .call("getUserProfilePhotos", json!({"user_id":user,"limit":1}))
        .await
        .ok()?;
    let width = |size: &Value| size["width"].as_u64().unwrap_or(0);
    let photo = listed["photos"][0].as_array().and_then(|sizes| {
        let chosen = sizes
            .iter()
            .filter(|size| width(size) >= 220)
            .min_by_key(|size| width(size))
            .or_else(|| sizes.iter().max_by_key(|size| width(size)))?;
        let file = chosen["file_id"].as_str()?.to_owned();
        Some(PhotoRef {
            unique: chosen["file_unique_id"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| file.clone()),
            file,
        })
    });
    if let Ok(mut store) = photos().lock() {
        if store.current.len() >= 8 * PHOTO_ENTRIES {
            store
                .current
                .retain(|_, (checked, _)| now - *checked < PHOTO_CHECK_SECONDS);
        }
        store.current.insert(key, (now, photo.clone()));
    }
    photo
}
/// The photo's bytes: kept by unique id, else downloaded (file path, then the
/// file itself: two platform round trips).
async fn photo_bytes(engine: &Engine, photo: &PhotoRef, now: i64) -> Option<Vec<u8>> {
    if let Some(bytes) = photos().lock().ok().and_then(|mut p| {
        let entry = p.bytes.get_mut(&photo.unique)?;
        entry.0 = now;
        Some(entry.1.clone())
    }) {
        return Some(bytes.to_vec());
    }
    let bytes = Arc::new(
        engine
            .api
            .download(&photo.file, 2 * 1024 * 1024)
            .await
            .ok()?,
    );
    if let Ok(mut store) = photos().lock() {
        make_room(&mut store.bytes, PHOTO_ENTRIES);
        store
            .bytes
            .insert(photo.unique.clone(), (now, bytes.clone()));
    }
    Some(bytes.to_vec())
}
/// Speed first (09-26): a card always goes out at once with the number the
/// database holds (none the first time), and the number is asked again
/// right after; a changed one redraws that card in place (see after_sent).
/// An answer this recent is not asked again; a failed lookup waits a little.
pub const PHONE_RECHECK_SECONDS: i64 = 60;
const PHONE_RETRY_SECONDS: i64 = 300;
const PHONE_ENTRIES: usize = 4096;
/// The number as stored: `+` and the digits as the service spaced them (the
/// card groups them itself, `card::format_phone`); `None` for anything that
/// is not a phone number.
fn printable_phone(raw: &str) -> Option<String> {
    let digits = raw.trim().trim_start_matches('+').trim();
    let count = digits.chars().filter(char::is_ascii_digit).count();
    (digits.len() <= 24
        && (5..=20).contains(&count)
        && digits
            .chars()
            .all(|c| c.is_ascii_digit() || c == ' ' || c == '-'))
    .then(|| format!("+{digits}"))
}
fn remembered_phone(tenant: &str, user: i64) -> Option<(i64, Option<String>)> {
    photos()
        .lock()
        .ok()
        .and_then(|p| p.phones.get(&(tenant.to_owned(), user)).cloned())
}
fn remember_phone(tenant: &str, user: i64, checked: i64, phone: Option<String>) {
    if let Ok(mut store) = photos().lock() {
        make_room(&mut store.phones, PHONE_ENTRIES);
        store
            .phones
            .insert((tenant.to_owned(), user), (checked, phone));
    }
}
/// What is known of the member's number: (when it was asked, the number or
/// none), from memory or the database; `None` when never asked.
async fn known_phone(engine: &Engine, user: i64) -> Option<(i64, Option<String>)> {
    if let Some(known) = remembered_phone(&engine.tenant, user) {
        return Some(known);
    }
    let row: Option<(String, i64)> = sqlx::query_as(
        &engine
            .db
            .sql("SELECT phone,checked_at FROM member_phones WHERE tenant=? AND user_id=?"),
    )
    .bind(&engine.tenant)
    .bind(user)
    .fetch_optional(&engine.db.pool)
    .await
    .ok()
    .flatten();
    let (phone, checked) = row?;
    let phone = (!phone.is_empty()).then_some(phone);
    remember_phone(&engine.tenant, user, checked, phone.clone());
    Some((checked, phone))
}
/// Ask the identity service for the member's number (by @username, or by id
/// in `chat` for members without one) and store the answer, a number or
/// "none visible". `None` when nothing was learned (no service, a failure —
/// retried after PHONE_RETRY_SECONDS).
async fn lookup_phone(engine: &Engine, user: &User, chat: i64, now: i64) -> Option<Option<String>> {
    let client = engine.identity.as_ref()?;
    let key = (engine.tenant.clone(), user.id);
    let blocked = photos()
        .lock()
        .ok()
        .and_then(|p| p.phone_retry.get(&key).map(|(until, _)| *until))
        .is_some_and(|until| now < until);
    if blocked {
        return None;
    }
    let phone = match client.full_in(user, Some(chat)).await {
        Ok(info) => info["phone"].as_str().and_then(printable_phone),
        Err(error) => {
            tracing::info!(error = error.code(), "phone lookup failed");
            if let Ok(mut store) = photos().lock() {
                make_room(&mut store.phone_retry, PHONE_ENTRIES);
                store
                    .phone_retry
                    .insert(key, (now + PHONE_RETRY_SECONDS, ()));
            }
            return None;
        }
    };
    let db = &engine.db;
    let stored = async {
        sqlx::query(&db.sql(
            "INSERT OR IGNORE INTO member_phones (tenant,user_id,phone,checked_at) VALUES (?,?,?,?)",
        ))
        .bind(&engine.tenant)
        .bind(user.id)
        .bind(phone.as_deref().unwrap_or(""))
        .bind(now)
        .execute(&db.pool)
        .await?;
        sqlx::query(
            &db.sql("UPDATE member_phones SET phone=?,checked_at=? WHERE tenant=? AND user_id=?"),
        )
        .bind(phone.as_deref().unwrap_or(""))
        .bind(now)
        .bind(&engine.tenant)
        .bind(user.id)
        .execute(&db.pool)
        .await
    };
    if let Err(error) = stored.await {
        tracing::warn!(error = %error, "phone number not stored");
    }
    remember_phone(&engine.tenant, user.id, now, phone.clone());
    Some(phone)
}
/// The number a card prints: what the database holds, at once (never a
/// lookup: the card must not wait).
async fn stored_phone(engine: &Engine, user: i64) -> Option<String> {
    known_phone(engine, user).await.and_then(|(_, phone)| phone)
}
/// Background photo prefetch (09-26: a first card took 4.8 s, most of it the
/// three round trips for the photo). When a member posts in a group with cards
/// on, their photo is fetched ahead, so a later card for them starts drawing
/// at once. One fetch at a time, a bounded queue, and nothing for members
/// whose photo was checked within the hour: interactive clicks keep priority.
const PREFETCH_QUEUE: usize = 64;
/// How long "this group has cards off" is remembered before asking again.
const CARD_SETTING_SECONDS: i64 = 60;
static PREFETCH: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
static PREFETCH_PENDING: AtomicUsize = AtomicUsize::new(0);
struct Pending;
impl Drop for Pending {
    fn drop(&mut self) {
        PREFETCH_PENDING.fetch_sub(1, Ordering::Relaxed);
    }
}
fn photo_fresh(tenant: &str, user: i64, now: i64) -> bool {
    photos()
        .lock()
        .ok()
        .and_then(|p| {
            p.current
                .get(&(tenant.to_owned(), user))
                .map(|(checked, _)| *checked)
        })
        .is_some_and(|checked| (0..PHOTO_CHECK_SECONDS).contains(&(now - checked)))
}
/// (tenant, chat) → (checked at, cards on, numbers shown).
type CardsOn = Mutex<HashMap<(String, i64), (i64, bool, bool)>>;
fn cards_on() -> &'static CardsOn {
    static CHATS: OnceLock<CardsOn> = OnceLock::new();
    CHATS.get_or_init(Mutex::default)
}
/// Start fetching `user`'s photo (and, where the group prints numbers, their
/// visible phone number) in the background if a card for them would need it;
/// returns at once and never fails the message being handled.
pub fn prefetch_photo(engine: &Engine, chat: i64, user: &User, now: i64) {
    let need_photo = !photo_fresh(&engine.tenant, user.id, now);
    let phone_possible =
        engine.identity.is_some() && remembered_phone(&engine.tenant, user.id).is_none();
    if !need_photo && !phone_possible {
        return;
    }
    let key = (engine.tenant.clone(), chat);
    let known = cards_on()
        .lock()
        .ok()
        .and_then(|c| c.get(&key).copied())
        .filter(|(checked, _, _)| (0..CARD_SETTING_SECONDS).contains(&(now - checked)))
        .map(|(_, on, phone)| (on, phone));
    if matches!(known, Some((false, _)))
        || (matches!(known, Some((true, false))) && !need_photo)
        || PREFETCH_PENDING.load(Ordering::Relaxed) >= PREFETCH_QUEUE
    {
        return;
    }
    PREFETCH_PENDING.fetch_add(1, Ordering::Relaxed);
    let engine = engine.clone();
    let user = user.clone();
    tokio::spawn(async move {
        let _pending = Pending;
        let (on, show_phone) = match known {
            Some(flags) => flags,
            None => {
                let flags = engine
                    .db
                    .settings::<CardSettings>(&engine.scope(chat), "card")
                    .await
                    .map(|s| (s.enabled, s.show_phone))
                    .unwrap_or((false, false));
                if let Ok(mut chats) = cards_on().lock() {
                    if chats.len() > 4096 {
                        chats.clear();
                    }
                    chats.insert(key, (now, flags.0, flags.1));
                }
                flags
            }
        };
        if !on {
            return;
        }
        let Ok(_turn) = PREFETCH.acquire().await else {
            return;
        };
        // Another message from the same member may have fetched it meanwhile.
        if !photo_fresh(&engine.tenant, user.id, now)
            && let Some(photo) = photo_ref(&engine, user.id, now).await
        {
            let _ = photo_bytes(&engine, &photo, now).await;
        }
        if show_phone && known_phone(&engine, user.id).await.is_none() {
            let _ = lookup_phone(&engine, &user, chat, now).await;
        }
    });
}
/// How long the tag a member's message carried stands for their card's
/// 群内标记, and how many such tags are kept.
const TAG_SECONDS: i64 = 86_400;
const TAG_ENTRIES: usize = 8192;
/// Remember the tag a member's message carries (Bot API 9.5 `sender_tag`:
/// the tag or custom title of a supergroup message's sender), so a card for
/// them still shows it when the platform does not answer (see `group_tag`).
pub fn remember_tag(engine: &Engine, chat: i64, message: &Message, now: i64) {
    let Some(user) = message
        .from
        .as_ref()
        .filter(|_| message.chat.kind == "supergroup")
    else {
        return;
    };
    let tag = message
        .extra
        .get("sender_tag")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .map(str::to_owned);
    if let Ok(mut store) = photos().lock() {
        make_room(&mut store.tags, TAG_ENTRIES);
        store
            .tags
            .insert((engine.tenant.clone(), chat, user.id), (now, tag));
    }
}
/// How long a card waits for the platform to name the member's tag; past it
/// the card goes out with what their latest message carried.
const TAG_LOOKUP: std::time::Duration = std::time::Duration::from_millis(1500);
/// The member's tag in the group (群内标记): an administrator's custom title
/// or a member's tag, from their member record: the cached one, else asked
/// of the platform for at most [`TAG_LOOKUP`] (10-03 二修: read from memory
/// alone, the card of a member who had not posted since the bot started
/// read 「-」; a change of title retires the cached record, see `chat_member`
/// in the engine). Without an answer, the tag their latest message there
/// carried within a day; unknown is none.
async fn group_tag(engine: &Engine, chat: i64, user: i64, now: i64) -> Option<String> {
    let known = |tag: Option<&str>| {
        tag.map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_owned)
    };
    match tokio::time::timeout(TAG_LOOKUP, engine.cached_member(chat, user, now)).await {
        Ok(Ok(member)) => {
            return known(member["custom_title"].as_str().or(member["tag"].as_str()));
        }
        Ok(Err(error)) => {
            tracing::info!(error = %error, "the card's group tag: no member record");
        }
        Err(_) => tracing::info!("the card's group tag: the member record took too long"),
    }
    photos()
        .lock()
        .ok()
        .and_then(|p| p.tags.get(&(engine.tenant.clone(), chat, user)).cloned())
        .filter(|(seen, _)| (0..TAG_SECONDS).contains(&(now - seen)))
        .and_then(|(_, tag)| tag)
}
/// What a card shows, as one key: the member, every drawn text, the style and
/// its artwork, and which photo. The same key means the same picture, whoever
/// asks for it.
fn card_fingerprint(
    user: i64,
    style: Style,
    data: &CardData,
    photo: Option<&PhotoRef>,
    art: &Art,
) -> String {
    use sha2::{Digest, Sha256};
    let digest = |bytes: &Option<Vec<u8>>| {
        bytes
            .as_deref()
            .map(|b| format!("{:x}", Sha256::digest(b)))
            .unwrap_or_default()
    };
    let key = json!({
        "drawing": CARD_DRAWING,
        "user": user,
        "style": style.key(),
        "name": data.name,
        "username": data.username,
        "id": data.id,
        "title": data.title,
        "joined": data.joined,
        "label": data.label,
        "phone": data.phone,
        "details": data.details,
        "photo": photo.map(|p| p.unique.as_str()),
        "background": digest(&art.background),
        "overlay": digest(&art.overlay),
    });
    format!("{:x}", Sha256::digest(key.to_string().as_bytes()))
}
fn sent_card(tenant: &str, fingerprint: &str, now: i64) -> Option<String> {
    let mut store = photos().lock().ok()?;
    let entry = store
        .cards
        .get_mut(&(tenant.to_owned(), fingerprint.to_owned()))?;
    entry.0 = now;
    Some(entry.1.clone())
}
/// After a card photo is sent: remember the platform's file id of the picture
/// under its fingerprint; a rejected reuse forgets it so the next card is drawn.
pub fn record_sent(tenant: &str, card: &Value, result: &Result<Value, super::api::ApiError>) {
    let Some(fingerprint) = card["fingerprint"].as_str() else {
        return;
    };
    let key = (tenant.to_owned(), fingerprint.to_owned());
    match result {
        Ok(response) => {
            let file = response["photo"]
                .as_array()
                .and_then(|sizes| {
                    sizes
                        .iter()
                        .max_by_key(|s| s["width"].as_u64().unwrap_or(0))
                })
                .and_then(|s| s["file_id"].as_str());
            if let (Some(file), Ok(mut store)) = (file, photos().lock()) {
                make_room(&mut store.cards, CARD_ENTRIES);
                store.cards.insert(key, (crate::db::now(), file.to_owned()));
            }
        }
        Err(super::api::ApiError::Rejected { code: 400, .. }) if card["reused"] == true => {
            if let Ok(mut store) = photos().lock() {
                store.cards.remove(&key);
            }
            tracing::warn!("a reused card was rejected; the next one is drawn again");
        }
        Err(_) => {}
    }
}
/// A moment as the card prints it: `YYYY.MM.DD HH:MM` in the deployment's
/// time zone.
fn moment(at: i64) -> String {
    use chrono::TimeZone;
    let tz: chrono_tz::Tz = lang::default_timezone()
        .parse()
        .unwrap_or(chrono_tz::Asia::Shanghai);
    tz.timestamp_opt(at, 0)
        .single()
        .map(|t| t.format("%Y.%m.%d %H:%M").to_string())
        .unwrap_or_default()
}
/// The member as this bot last saw them (their Premium and app language).
async fn stored_user(db: &Database, tenant: &str, user: i64) -> Result<Option<User>> {
    let body: Option<String> =
        sqlx::query_scalar(&db.sql("SELECT body FROM users WHERE tenant=? AND user_id=?"))
            .bind(tenant)
            .bind(user)
            .fetch_optional(&db.pool)
            .await?;
    Ok(body.and_then(|b| serde_json::from_str(&b).ok()))
}
/// When the member last posted in this group (before its upgrade too).
async fn last_post(db: &Database, scope: &Scope, user: i64) -> Result<Option<i64>> {
    Ok(sqlx::query_scalar(&db.sql(
        "SELECT MAX(sent_at) FROM message_history WHERE tenant=? AND (chat_id=? OR chat_id IN (SELECT old_chat FROM chat_migrations WHERE tenant=? AND new_chat=? AND state='applied')) AND user_id=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_one(&db.pool)
    .await?)
}
async fn group_title(db: &Database, scope: &Scope) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar(&db.sql("SELECT title FROM chats WHERE tenant=? AND chat_id=?"))
            .bind(&scope.tenant)
            .bind(scope.chat)
            .fetch_optional(&db.pool)
            .await?,
    )
}
/// Messages counted for 近30天消息.
const MESSAGE_WINDOW: i64 = 30 * 86_400;
/// What a card detects on its own (09-28): Premium and the app language
/// (the member as last seen), the group tag, messages here over 30 days, the
/// last post, the group's name (`group` when it is not stored), and when the
/// member joined. Database reads, and the member's record for the group tag
/// (asked of the platform when it is not cached), all at once.
async fn details(
    engine: &Engine,
    scope: &Scope,
    user: &User,
    group: &str,
    at: i64,
) -> Result<(Details, Option<String>)> {
    let db = &engine.db;
    let (read, tag) = tokio::join!(
        async {
            tokio::try_join!(
                stored_user(db, &engine.tenant, user.id),
                db.message_count(scope, user.id, false, Some((at - MESSAGE_WINDOW, at))),
                last_post(db, scope, user.id),
                welcome::joined_at(db, scope, user.id),
                group_title(db, scope),
            )
        },
        group_tag(engine, scope.chat, user.id, at),
    );
    let (stored, messages, last, joined, title) = read?;
    let language = [
        user.language_code.as_str(),
        stored.as_ref().map_or("", |u| u.language_code.as_str()),
    ]
    .into_iter()
    .find(|code| !code.trim().is_empty())
    .map(|code| code.trim().to_owned());
    Ok((
        Details {
            premium: user.is_premium || stored.as_ref().is_some_and(|u| u.is_premium),
            language,
            tag,
            messages,
            last_post: last.filter(|at| *at > 0).map(moment),
            group: title
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| group.to_owned()),
            locale: lang::default_language(),
            regular_title: String::new(),
        },
        joined.map(moment),
    ))
}
/// What a card for a member shows, gathered: the text, the layout and its
/// artwork, and which photo; drawn or resent from it.
struct Prepared {
    data: CardData,
    style: Style,
    art: Art,
    photo: Option<PhotoRef>,
}
/// Gather a card for `user` with `title` (none: 普通) printing `phone`. The
/// title picks the layout; its artwork, which photo the member has and what
/// the card detects (each one platform round trip at most) are asked together.
#[allow(clippy::too_many_arguments)]
async fn prepare(
    engine: &Engine,
    scope: &Scope,
    settings: &CardSettings,
    user: &User,
    title: Option<String>,
    group: &str,
    at: i64,
    phone: Option<String>,
) -> Result<Prepared> {
    let style = Style::parse(if title.is_some() {
        &settings.style_vip
    } else {
        &settings.style_normal
    });
    let (art, photo, details) = tokio::join!(
        art(&engine.db, scope, style.key()),
        photo_ref(engine, user.id, at),
        details(engine, scope, user, group, at),
    );
    // 群内标记 shows only the tag or custom title Telegram gives the member
    // there (10-03, the user: 「要顯示 TG自帶頭銜 不是顯示我們自定義的頭銜」);
    // the title set here stays on the capsule.
    let (mut details, joined) = details?;
    // 普通頭銜 (10-03): a member on the 普通 list with a title of their own.
    if title.is_none()
        && let Some(regular) = settings.regular_titles.get(&user.id)
    {
        details.regular_title = regular.clone();
    }
    let label = if settings.label.trim().is_empty() {
        format!("由 @{} 生成", engine.username)
    } else {
        settings.label.clone()
    };
    Ok(Prepared {
        data: CardData {
            name: display_name(user),
            username: (!user.username.is_empty()).then(|| user.username.clone()),
            id: user.id,
            title,
            joined,
            label,
            avatar: None,
            phone,
            details,
        },
        style,
        art: art?,
        photo,
    })
}
/// Draw a prepared card as JPEG, with the photo when it can be had; returns
/// the picture and its fingerprint.
async fn draw(
    engine: &Engine,
    user: i64,
    prepared: Prepared,
    at: i64,
) -> Result<(Vec<u8>, String)> {
    let Prepared {
        mut data,
        style,
        art,
        photo,
    } = prepared;
    let mut fingerprint = card_fingerprint(user, style, &data, photo.as_ref(), &art);
    if let Some(photo) = &photo {
        data.avatar = photo_bytes(engine, photo, at).await;
        if data.avatar.is_none() {
            // Drawn without the photo: never reuse it for the photo's key.
            fingerprint = card_fingerprint(user, style, &data, None, &art);
        }
    }
    let has_photo = data.avatar.is_some();
    // Drawing is CPU work: off the async workers, so other chats keep moving.
    let rendered = std::time::Instant::now();
    let jpeg = tokio::task::spawn_blocking(move || card::render_jpeg(style, &data, &art))
        .await
        .context("card rendering stopped")??;
    tracing::info!(
        render_ms = rendered.elapsed().as_millis() as u64,
        bytes = jpeg.len(),
        photo = has_photo,
        style = style.key(),
        "card drawn"
    );
    Ok((jpeg, fingerprint))
}
/// Render a card for `user` (with `title`, none for 普通) under `settings`
/// and queue it as a photo to `chat`, replying to `reply_to`.
#[allow(clippy::too_many_arguments)]
async fn queue_card(
    engine: &Engine,
    scope: &Scope,
    settings: &CardSettings,
    user: &User,
    title: Option<String>,
    (chat, reply_to): (i64, Option<i64>),
    job_id: &str,
    group: &str,
    at: i64,
) -> Result<()> {
    let started = std::time::Instant::now();
    // Speed first: the stored number goes on at once (none the first time);
    // it is asked again once the card is out.
    let phone = if settings.show_phone {
        stored_phone(engine, user.id).await
    } else {
        None
    };
    let prepared = prepare(engine, scope, settings, user, title, group, at, phone).await?;
    // No caption: the owner wants the picture alone. `_card` is bookkeeping for
    // tests, logs, the per-member cache and the recheck, stripped before the
    // request goes out.
    let mut card = json!({
        "user": user.id,
        "name": prepared.data.name,
        "title": prepared.data.title,
        "style": prepared.style.key(),
        "phone": prepared.data.phone.is_some(),
        "joined": prepared.data.joined,
        "details": prepared.data.details,
    });
    if settings.show_phone {
        card["recheck"] = json!({"scope": scope.chat, "member": user, "printed": prepared.data.phone, "at": at, "group": group});
    }
    let fingerprint = card_fingerprint(
        user.id,
        prepared.style,
        &prepared.data,
        prepared.photo.as_ref(),
        &prepared.art,
    );
    let mut body = if let Some(file) = sent_card(&engine.tenant, &fingerprint, at) {
        // This member's card was sent before and nothing on it changed (the
        // cache belongs to the member, whoever asks): send the same picture by
        // its file id — no drawing, no upload.
        tracing::info!(
            fetch_ms = started.elapsed().as_millis() as u64,
            "card reused"
        );
        card["fingerprint"] = json!(fingerprint);
        card["reused"] = json!(true);
        json!({"chat_id": chat, "photo": file, "_card": card})
    } else {
        let (jpeg, fingerprint) = draw(engine, user.id, prepared, at).await?;
        tracing::info!(
            total_ms = started.elapsed().as_millis() as u64,
            "card rendered"
        );
        card["fingerprint"] = json!(fingerprint);
        json!({
            "chat_id": chat,
            "_card": card,
            "_upload": {"field":"photo","filename":"card.jpg","base64":STANDARD.encode(jpeg)},
        })
    };
    if let Some(id) = reply_to {
        body["reply_parameters"] = json!({"message_id":id,"allow_sending_without_reply":true});
    }
    let mut effect = Effect::new("sendPhoto", body);
    // Cards in the group may go after a while; a private preview stays.
    if chat == scope.chat && settings.delete_after > 0 {
        AfterSend {
            delete_after: settings
                .delete_after
                .clamp(0, crate::content::delivery::MAX_DELETE_DELAY),
            ..Default::default()
        }
        .attach(&mut effect)?;
    }
    engine
        .db
        .enqueue(
            job_id,
            scope,
            "telegram",
            &serde_json::to_value(effect)?,
            at,
        )
        .await
}
/// After a card went out where the group prints numbers: ask the member's
/// number again in the background and, if it is not what the card shows,
/// redraw the card and replace the picture in that same message (an edit, so
/// the card never disappears or moves).
pub fn after_sent(engine: &Engine, card: &Value, result: &Result<Value, super::api::ApiError>) {
    let (Some(recheck), Ok(sent)) = (card.get("recheck"), result) else {
        return;
    };
    let (Some(chat), Some(message)) = (sent["chat"]["id"].as_i64(), sent["message_id"].as_i64())
    else {
        return;
    };
    let (engine, recheck) = (engine.clone(), recheck.clone());
    tokio::spawn(async move {
        if let Err(error) = redraw_if_changed(&engine, &recheck, chat, message).await {
            tracing::warn!(error = %error, "card number recheck failed");
        }
    });
}
async fn redraw_if_changed(
    engine: &Engine,
    recheck: &Value,
    chat: i64,
    message: i64,
) -> Result<()> {
    let user: User = serde_json::from_value(recheck["member"].clone())?;
    let scope = engine.scope(recheck["scope"].as_i64().context("missing card scope")?);
    let at = recheck["at"].as_i64().context("missing card time")?;
    let printed = recheck["printed"].as_str().map(str::to_owned);
    // Asked a moment ago (another card, the prefetch): that answer stands.
    let just_asked = known_phone(engine, user.id)
        .await
        .filter(|(checked, _)| (0..PHONE_RECHECK_SECONDS).contains(&(at - checked)));
    let current = match just_asked {
        Some((_, phone)) => phone,
        None => match lookup_phone(engine, &user, scope.chat, at).await {
            Some(phone) => phone,
            // Nothing learned (no service, no username, a failure): keep the card.
            None => return Ok(()),
        },
    };
    if current == printed {
        return Ok(());
    }
    let settings: CardSettings = engine.db.settings(&scope, "card").await?;
    if !settings.enabled || !settings.show_phone {
        return Ok(());
    }
    let title = title(&engine.db, &scope, user.id).await?;
    let group = recheck["group"].as_str().unwrap_or_default();
    let prepared = prepare(engine, &scope, &settings, &user, title, group, at, current).await?;
    let (jpeg, fingerprint) = draw(engine, user.id, prepared, at).await?;
    let edited = engine
        .api
        .upload(
            "editMessageMedia",
            "card",
            jpeg,
            "card.jpg",
            json!({"chat_id":chat,"message_id":message,"media":{"type":"photo","media":"attach://card"}}),
        )
        .await;
    match &edited {
        Ok(_) => tracing::info!("card redrawn with the member's current number"),
        Err(error) => tracing::warn!(error = %error, "card number update not applied"),
    }
    // The new picture serves later cards for this member.
    record_sent(
        &engine.tenant,
        &json!({"fingerprint": fingerprint}),
        &edited,
    );
    Ok(())
}
/// Whether `actor` may call a card up here: everyone while
/// `everyone_calls` is on (10-01); off, someone on the group's 名片呼叫名單
/// (`trigger_users`, 1.1), with nobody listed the group's creator alone,
/// and the creator always (from the cached member record).
/// The old `trigger` choice (administrators, everyone, the list) is kept in
/// the stored setting and no longer read.
pub async fn calls_cards(
    engine: &Engine,
    scope: &Scope,
    settings: &CardSettings,
    actor: i64,
    at: i64,
) -> Result<bool> {
    if settings.everyone_calls || settings.trigger_users.contains(&actor) {
        return Ok(true);
    }
    // Whoever operates the bot calls cards whatever the list says (10-10;
    // the group's creator alone before).
    Ok(engine
        .standing(scope.chat, actor, Some(at))
        .await?
        .is_some())
}
/// Group trigger: `@someone` by an allowed member. Returns whether a card was
/// queued. `@` the bot itself never makes one (the AI assistant answers
/// there, 09-28).
pub async fn trigger(
    engine: &Engine,
    scope: &Scope,
    message: &Message,
    actor: &User,
    target: Target,
    at: i64,
) -> Result<bool> {
    if matches!(&target, Target::Username(name) if name.eq_ignore_ascii_case(&engine.username)) {
        return Ok(false);
    }
    let settings: CardSettings = engine.db.settings(scope, "card").await?;
    if !settings.enabled || !calls_cards(engine, scope, &settings, actor.id, at).await? {
        return Ok(false);
    }
    let asked = match &target {
        Target::Username(name) => Some(name.clone()),
        Target::User(_) => None,
    };
    let user = match resolve(&engine.db, &engine.tenant, target).await? {
        Some(user) => Some(user),
        // An @username the bot has not seen post (09-26: a member who just
        // set one): who it is, from the lookup service and the platform.
        None => match asked {
            Some(name) => unseen_member(engine, scope.chat, &name).await,
            None => None,
        },
    };
    let Some(user) = user else {
        return Ok(false);
    };
    let title = title(&engine.db, scope, user.id).await?;
    // 09-30: whom nobody added gets no card, while the group keeps to its
    // lists (the ids on them: a new holder of a listed @username is not
    // the member added).
    if settings.listed_only && title.is_none() && !settings.regular_users.contains(&user.id) {
        return Ok(false);
    }
    // One card per member per cooldown window; the fixed job id absorbs repeats.
    let window = if settings.cooldown > 0 {
        at / settings.cooldown
    } else {
        at
    };
    let job_id = format!("{}:card:{}:{}:{window}", engine.tenant, scope.chat, user.id);
    queue_card(
        engine,
        scope,
        &settings,
        &user,
        title,
        (scope.chat, Some(message.message_id)),
        &job_id,
        &message.chat.title,
        at,
    )
    .await?;
    Ok(true)
}
/// The member behind an @username the bot has not seen: the lookup service
/// names the user id, the platform gives their current profile (and whether
/// they are in this group). Remembered like a member who posted.
async fn unseen_member(engine: &Engine, chat: i64, username: &str) -> Option<User> {
    let client = engine.identity.as_ref()?;
    let id = match client.find(username).await {
        Ok(id) => id,
        Err(error) => {
            tracing::info!(error = error.code(), "@username not found");
            return None;
        }
    };
    let member = engine.member_as(chat, id, false).await.ok()?;
    if matches!(member["status"].as_str(), Some("left" | "kicked")) {
        return None;
    }
    let user: User = serde_json::from_value(member["user"].clone()).ok()?;
    if user.id != id || user.is_bot {
        return None;
    }
    let _ = engine.db.save_user(&engine.tenant, &user).await;
    Some(user)
}
pub fn handles(data: &str) -> bool {
    matches!(
        data.split(':').next(),
        Some("carda" | "cardu" | "cardp" | "cardn")
    )
}
fn t(language: &str, key: &str) -> String {
    ui::text(language, &format!("card.{key}"))
}
/// A result's lines as one message can hold them: lines past the room are
/// only counted (09-28 review: 50 failed lines, each echoed in full, made
/// the platform refuse the whole result).
fn fitted_report(report: &[String], language: &str) -> String {
    let (mut listed, mut used, mut fitted) = (String::new(), 0, 0);
    for entry in report {
        used += entry.encode_utf16().count() + 1;
        if used > TITLE_REPORT_ROOM {
            break;
        }
        listed.push('\n');
        listed.push_str(entry);
        fitted += 1;
    }
    let more = report.len() - fitted;
    if more > 0 {
        listed.push_str(&match language {
            "zh-CN" => format!("\n…另有 {more} 行没有列出"),
            "en" => format!("\n…and {more} more lines not listed"),
            _ => format!("\n…另有 {more} 行沒有列出"),
        });
    }
    listed
}
/// The 设为尊贵／设置头衔 result's first line: how many of each.
pub(crate) fn titles_summary(language: &str, report: &TitlesReport) -> String {
    let TitlesReport {
        premium,
        set,
        cleared,
        failed,
        ..
    } = report;
    match language {
        "zh-CN" => format!(
            "已设为尊贵 {premium} 人、设置头衔 {set} 笔、清除头衔 {cleared} 笔、失败 {failed} 行"
        ),
        "en" => {
            format!("{premium} made VIP, {set} titles set, {cleared} cleared, {failed} failed")
        }
        _ => format!(
            "已設為尊貴 {premium} 人、設定頭銜 {set} 筆、清除頭銜 {cleared} 筆、失敗 {failed} 行"
        ),
    }
}
/// The 设为普通 result's first line: how many of each.
pub(crate) fn normal_summary(language: &str, report: &NormalReport) -> String {
    let NormalReport {
        moved,
        retitled,
        failed,
        ..
    } = report;
    match language {
        "zh-CN" => format!("已设为普通 {moved} 人、头衔变更 {retitled} 笔、失败 {failed} 行"),
        "en" => format!("{moved} made regular, {retitled} titles changed, {failed} failed"),
        _ => format!("已設為普通 {moved} 人、頭銜變更 {retitled} 筆、失敗 {failed} 行"),
    }
}
/// A line's outcome in the 设置头衔 result, in the reader's language.
pub(crate) fn line_error(language: &str, error: LineError) -> &'static str {
    match error {
        LineError::Format => lang::choose(
            language,
            "格式不對，要寫「@用戶名 頭銜」或「用戶ID 頭銜」",
            "格式不对，要写“@用户名 头衔”或“用户ID 头衔”",
            "wrong format: write \"@username title\" or \"user_id title\"",
        ),
        LineError::TooLong => lang::choose(
            language,
            "頭銜最多 20 字",
            "头衔最多 20 个字",
            "a title is at most 20 characters",
        ),
        LineError::NotFound => lang::choose(
            language,
            "找不到這個用戶名（對方要先在有機器人的群裡發過言，或改用用戶ID）",
            "找不到这个用户名（对方要先在有机器人的群里发过言，或改用用户ID）",
            "no such username (they must have posted in a group with the bot, or use the user id)",
        ),
        LineError::Unasked => lang::choose(
            language,
            "一次最多查 5 個機器人沒見過的用戶名，這行沒有查；請改用用戶ID，或分批發送",
            "一次最多查 5 个机器人没见过的用户名，这行没有查；请改用用户ID，或分批发送",
            "at most 5 usernames the bot has not seen are looked up at a time; use the user id, or send the rest separately",
        ),
        LineError::Full => lang::choose(
            language,
            "本群頭銜已達 1000 人上限，請先刪除一些",
            "本群头衔已达 1000 人上限，请先删除一些",
            "this group already has 1000 titles; remove some first",
        ),
    }
}
impl Engine {
    /// A member as a list shows them: their name and @username as last seen,
    /// else their id.
    pub(crate) async fn known_name(&self, user: i64) -> Result<String> {
        Ok(match stored_user(&self.db, &self.tenant, user).await? {
            Some(u) if !u.username.is_empty() => format!("{} @{}", display_name(&u), u.username),
            Some(u) => display_name(&u),
            None => user.to_string(),
        })
    }
    /// 尊贵名单 (1.1; 头衔管理 of 09-28): this group's VIP members with their
    /// titles, ten to a page, each made regular again after a confirmation;
    /// 设为尊贵 and 设为普通 take typed lines. `notice` heads the page: why a
    /// click changed nothing (the click was acknowledged at pickup, so an
    /// alert would never show; see `ui::early_ack`).
    async fn titles_menu(
        &self,
        chat: i64,
        destination: i64,
        language: &str,
        page: i64,
        notice: Option<&str>,
    ) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let scope = self.scope(chat);
        let card: CardSettings = self.db.settings(&scope, "card").await?;
        let (mut listed, total) = titles(&self.db, &scope, page).await?;
        // Past the last page (its last title just removed, or an older
        // page's button): the last page left (09-28 review).
        let mut page = page;
        if listed.is_empty() && page > 0 && total > 0 {
            page = (total - 1) / TITLES_PAGE;
            listed = titles(&self.db, &scope, page).await?.0;
        }
        let mut text = format!(
            "{}{} <b>{}</b>\n\n{}\n\n{}: {total}",
            notice.map_or(String::new(), |n| format!(
                "⚠️ {}\n\n",
                lang::escape_html(n)
            )),
            emoji::text("card"),
            tr("尊貴用戶", "尊贵用户", "VIP members"),
            if card.listed_only {
                tr(
                    "名單裡的人被呼叫時出尊貴名片（尊貴版式），膠囊顯示頭銜並帶金色勾勾，沒設頭銜的顯示「尊貴」。普通名單裡的人出普通名片，兩份名單都沒有的人不出名片。名單和頭銜只在本群有效。",
                    "名单里的人被呼叫时出尊贵名片（尊贵版式），胶囊显示头衔并带金色勾勾，没设头衔的显示“尊贵”。普通名单里的人出普通名片，两份名单都没有的人不出名片。名单和头衔只在本群有效。",
                    "Listed members get the VIP card (the VIP layout), their title in the capsule with a gold tick, or \"VIP\" without one. The regular list's members get the regular card; anyone on neither list gets none. The lists and the titles apply in this group only.",
                )
            } else {
                tr(
                    "名單裡的人被呼叫時出尊貴名片（尊貴版式），膠囊顯示頭銜並帶金色勾勾，沒設頭銜的顯示「尊貴」。不在名單裡的人都是普通，出普通版式，膠囊顯示「普通」。名單和頭銜只在本群有效。",
                    "名单里的人被呼叫时出尊贵名片（尊贵版式），胶囊显示头衔并带金色勾勾，没设头衔的显示“尊贵”。不在名单里的人都是普通，出普通版式，胶囊显示“普通”。名单和头衔只在本群有效。",
                    "Listed members get the VIP card (the VIP layout), their title in the capsule with a gold tick, or \"VIP\" without one. Everyone else is regular: the regular layout and \"Regular\". The list and the titles apply in this group only.",
                )
            },
            tr("尊貴用戶", "尊贵用户", "VIP members"),
        );
        if listed.is_empty() {
            text.push_str(&format!(
                "\n{}",
                tr("（還沒有）", "（还没有）", "(none yet)")
            ));
        }
        let mut rows = vec![];
        let untitled = tr("（無頭銜）", "（无头衔）", "(no title)");
        // 10-19 (業主, 客製-20261019-1217): the members are the buttons
        // only; the text no longer repeats them line by line (the page ran
        // long on a phone). The confirmation still prints the member's id.
        for (user, title, _) in &listed {
            let name = self.known_name(*user).await?;
            let title = if title.is_empty() { untitled } else { title };
            rows.push(vec![ui::button(
                format!("{} · {} · 🗑", ui::short(&name, 14), ui::short(title, 10)),
                format!("cardn:{chat}:rm:{user}:{page}"),
            )]);
        }
        let mut nav = vec![];
        if page > 0 {
            nav.push(ui::button(
                tr("上一頁", "上一页", "Previous"),
                format!("cardn:{chat}:{}", page - 1),
            ));
        }
        if total > (page + 1) * TITLES_PAGE {
            nav.push(ui::button(
                tr("下一頁", "下一页", "Next"),
                format!("cardn:{chat}:{}", page + 1),
            ));
        }
        if !nav.is_empty() {
            rows.push(nav);
        }
        // 09-30: the 普通 list beside it, as the 业主 asked for each list.
        let regulars = card.regular_users.len();
        rows.push(vec![
            emoji::button(
                "edit",
                tr("設為尊貴／頭銜", "设为尊贵／头衔", "Make VIP / titles"),
                format!("cardn:{chat}:set"),
            ),
            ui::button(
                format!(
                    "👤 {}（{regulars}）",
                    tr("普通用戶", "普通用户", "Regular members")
                ),
                format!("cardn:{chat}:reg:0"),
            ),
        ]);
        rows.push(vec![ui::button(
            format!("« {}", ui::text(language, "back")),
            format!("m:{chat}:card"),
        )]);
        Ok(ui::menu(destination, text, rows))
    }
    /// 普通名單 (09-30): the members set to regular, ten to a page, newest
    /// first. 🗑 takes one off the list, which changes no card (they stay
    /// regular); 设为普通 takes typed lines.
    async fn regular_menu(
        &self,
        chat: i64,
        destination: i64,
        language: &str,
        page: i64,
        notice: Option<&str>,
    ) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let card: CardSettings = self.db.settings(&self.scope(chat), "card").await?;
        let total = card.regular_users.len() as i64;
        // Past the last page (its last member just taken off): the last one.
        let page = page.clamp(0, (total.max(1) - 1) / TITLES_PAGE);
        let listed: Vec<i64> = card
            .regular_users
            .iter()
            .rev()
            .skip((page * TITLES_PAGE) as usize)
            .take(TITLES_PAGE as usize)
            .copied()
            .collect();
        let mut text = format!(
            "{}{} <b>{}</b>\n\n{}\n\n{}: {total}",
            notice.map_or(String::new(), |n| format!(
                "⚠️ {}\n\n",
                lang::escape_html(n)
            )),
            emoji::text("card"),
            tr("普通用戶", "普通用户", "Regular members"),
            if card.listed_only {
                tr(
                    "名單裡的人被呼叫時出普通名片（普通版式），膠囊顯示自己的頭銜，沒設頭銜的顯示「普通」；兩份名單都沒有的人不出名片（名片頁可以改成也出普通名片）。設為普通會移出尊貴名單（頭銜一併清除），設為尊貴會移出這份名單。名單只在本群有效。",
                    "名单里的人被呼叫时出普通名片（普通版式），胶囊显示自己的头衔，没设头衔的显示“普通”；两份名单都没有的人不出名片（名片页可以改成也出普通名片）。设为普通会移出尊贵名单（头衔一并清除），设为尊贵会移出这份名单。名单只在本群有效。",
                    "Listed members get the regular card (the regular layout) with their own title in the capsule, or \"Regular\" without one; anyone on neither list gets none (the card page can give them the regular card). Making someone regular takes them off the VIP list (their title too), and making them VIP takes them off this one. The list applies in this group only.",
                )
            } else {
                tr(
                    "名單裡的人被呼叫時出普通名片（普通版式），膠囊顯示自己的頭銜，沒設頭銜的顯示「普通」。沒設尊貴的人本來就出普通名片，這份名單記下你設為普通的人和他們的頭銜。設為普通會移出尊貴名單（頭銜一併清除），設為尊貴會移出這份名單。名單只在本群有效。",
                    "名单里的人被呼叫时出普通名片（普通版式），胶囊显示自己的头衔，没设头衔的显示“普通”。没设尊贵的人本来就出普通名片，这份名单记下你设为普通的人和他们的头衔。设为普通会移出尊贵名单（头衔一并清除），设为尊贵会移出这份名单。名单只在本群有效。",
                    "Listed members get the regular card (the regular layout) with their own title in the capsule, or \"Regular\" without one. Anyone not VIP gets it anyway; this list keeps whom you made regular, and their titles. Making someone regular takes them off the VIP list (their title too), and making them VIP takes them off this one. The list applies in this group only.",
                )
            },
            tr("普通用戶", "普通用户", "Regular members"),
        );
        if listed.is_empty() {
            text.push_str(&format!(
                "\n{}",
                tr("（還沒有）", "（还没有）", "(none yet)")
            ));
        }
        let mut rows = vec![];
        // 10-19 (業主, 客製-20261019-1217 第二項): as on the VIP page, the
        // members are the buttons only; the text no longer repeats them.
        // 普通頭銜 (10-03) moves onto the button beside the name.
        for user in &listed {
            let name = self.known_name(*user).await?;
            let label = match card.regular_titles.get(user) {
                Some(title) => format!("{} · {} · 🗑", ui::short(&name, 14), ui::short(title, 10)),
                None => format!("{} · 🗑", ui::short(&name, 24)),
            };
            rows.push(vec![ui::button(
                label,
                format!("cardn:{chat}:regrm:{user}:{page}"),
            )]);
        }
        let mut nav = vec![];
        if page > 0 {
            nav.push(ui::button(
                tr("上一頁", "上一页", "Previous"),
                format!("cardn:{chat}:reg:{}", page - 1),
            ));
        }
        if total > (page + 1) * TITLES_PAGE {
            nav.push(ui::button(
                tr("下一頁", "下一页", "Next"),
                format!("cardn:{chat}:reg:{}", page + 1),
            ));
        }
        if !nav.is_empty() {
            rows.push(nav);
        }
        rows.push(vec![
            emoji::button(
                "edit",
                tr("設為普通／頭銜", "设为普通／头衔", "Make regular / titles"),
                format!("cardn:{chat}:regadd"),
            ),
            ui::button(
                format!("👑 {}", tr("尊貴用戶", "尊贵用户", "VIP members")),
                format!("cardn:{chat}:0"),
            ),
        ]);
        rows.push(vec![ui::button(
            format!("« {}", ui::text(language, "back")),
            format!("m:{chat}:card"),
        )]);
        Ok(ui::menu(destination, text, rows))
    }
    /// Ask before a member leaves the 尊贵 list; `None` when they are not on
    /// it any more.
    async fn title_confirm(
        &self,
        chat: i64,
        destination: i64,
        language: &str,
        user: i64,
        page: i64,
    ) -> Result<Option<Effect>> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let Some((title, revision)) = title_row(&self.db, &self.scope(chat), user).await? else {
            return Ok(None);
        };
        let name = self.known_name(user).await?;
        Ok(Some(ui::menu(
            destination,
            format!(
                "{} <b>{}</b>\n\n{} {} <code>{user}</code>：{}",
                emoji::text("remove"),
                tr("設為普通", "设为普通", "Make regular"),
                tr(
                    "確定把他設為普通？頭銜會一併清除。",
                    "确定把他设为普通？头衔会一并清除。",
                    "Make them regular? Their title goes too."
                ),
                lang::escape_html(&name),
                lang::escape_html(if title.is_empty() {
                    tr("（無頭銜）", "（无头衔）", "(no title)")
                } else {
                    &title
                })
            ),
            vec![
                vec![emoji::button(
                    "remove",
                    tr("確定設為普通", "确定设为普通", "Make regular"),
                    format!("cardn:{chat}:rmy:{user}:{revision}:{page}"),
                )],
                vec![ui::button(
                    format!("« {}", tr("取消", "取消", "Cancel")),
                    format!("cardn:{chat}:{page}"),
                )],
            ],
        )))
    }
    /// 设为尊贵 and titles (1.1): the prompt for typed lines.
    async fn titles_prompt(
        &self,
        chat: i64,
        destination: i64,
        language: &str,
        actor: i64,
        at: i64,
    ) -> Result<Effect> {
        settings::save_session(
            &self.db,
            &self.tenant,
            actor,
            &settings::Session {
                chat,
                module: "card_ui".into(),
                field: "titles".into(),
                origin: None,
                sub: None,
            },
            at,
        )
        .await?;
        let text = match language {
            "zh-CN" => format!(
                "<b>设为尊贵／设置头衔</b>\n\n每行一笔，可以一次贴多行（最多 {MAX_TITLE_LINES} 行）：\n<code>@用户名</code>：设为尊贵（已有的头衔不变）\n<code>@用户名 头衔</code>：设为尊贵并设置头衔\n<code>@用户名 -</code>：清除头衔（仍是尊贵）\n用户名也可以换成用户ID。头衔 1 至 {MAX_TITLE} 个字。例如：\n<code>@someone</code>\n<code>{actor} 老板</code>\n\n用 @用户名 时，对方要先在有机器人的群里发过言；找不到时请改用用户ID。"
            ),
            "en" => format!(
                "<b>Make VIP / set titles</b>\n\nOne per line, several lines at once (at most {MAX_TITLE_LINES}):\n<code>@username</code>: make VIP (a title they have stays)\n<code>@username title</code>: make VIP with this title\n<code>@username -</code>: clear the title (still VIP)\nA user id works in place of the username. A title is 1 to {MAX_TITLE} characters. E.g.:\n<code>@someone</code>\n<code>{actor} Boss</code>\n\nAn @username works once the bot has seen that member post; otherwise use the user id."
            ),
            _ => format!(
                "<b>設為尊貴／設定頭銜</b>\n\n每行一筆，可以一次貼多行（最多 {MAX_TITLE_LINES} 行）：\n<code>@用戶名</code>：設為尊貴（已有的頭銜不變）\n<code>@用戶名 頭銜</code>：設為尊貴並設定頭銜\n<code>@用戶名 -</code>：清除頭銜（仍是尊貴）\n用戶名也可以換成用戶ID。頭銜 1 至 {MAX_TITLE} 字。例如：\n<code>@someone</code>\n<code>{actor} 老闆</code>\n\n用 @用戶名 時，對方要先在有機器人的群裡發過言；找不到時請改用用戶ID。"
            ),
        };
        Ok(ui::menu(
            destination,
            format!("{} {text}", emoji::text("edit")),
            vec![vec![ui::button(
                format!("« {}", ui::text(language, "back")),
                format!("cardn:{chat}:0"),
            )]],
        ))
    }
    /// Who the @usernames in 设置头衔 lines are, by name in lower case: a
    /// user this bot has seen, else the lookup service's answer. At most
    /// [`MAX_TITLE_LOOKUPS`] distinct names go to the service, asked together,
    /// so an input waits one lookup's time limit (6 seconds) at most; asked
    /// one line after another, 50 names took up to 5 minutes with every
    /// chat's updates waiting behind them (09-28 review).
    async fn title_usernames<T>(
        &self,
        parsed: &[Result<(Who, T), LineError>],
    ) -> Result<HashMap<String, Result<i64, LineError>>> {
        let mut found = HashMap::new();
        let mut unseen: Vec<(String, &str)> = vec![];
        for (who, _) in parsed.iter().flatten() {
            let Who::Username(name) = who else {
                continue;
            };
            let key = name.to_lowercase();
            if found.contains_key(&key) || unseen.iter().any(|(k, _)| *k == key) {
                continue;
            }
            match resolve(&self.db, &self.tenant, Target::Username(name.clone())).await? {
                Some(user) => {
                    found.insert(key, Ok(user.id));
                }
                None => unseen.push((key, name.as_str())),
            }
        }
        let (rest, why) = match &self.identity {
            Some(client) => {
                let (asked, rest) = unseen.split_at(unseen.len().min(MAX_TITLE_LOOKUPS));
                let answers =
                    futures_util::future::join_all(asked.iter().map(|(_, name)| client.find(name)))
                        .await;
                for ((key, _), answer) in asked.iter().zip(answers) {
                    let id = answer.map_err(|error| {
                        tracing::info!(error = error.code(), "@username not found");
                        LineError::NotFound
                    });
                    found.insert(key.clone(), id);
                }
                (rest, LineError::Unasked)
            }
            None => (&unseen[..], LineError::NotFound),
        };
        for (key, _) in rest {
            found.insert(key.clone(), Err(why));
        }
        Ok(found)
    }
    /// Apply typed 设置头衔 lines one by one (1.1): what each did, and how
    /// many were made 尊贵, given a title, cleared of one, or failed. `None`
    /// when nothing was typed. Whoever these lines leave 尊贵 goes off the
    /// 普通 list (09-30). Each change is on record as `via` made it. The
    /// caller has checked the actor's right to change the group's cards.
    pub(crate) async fn titles_report(
        &self,
        chat: i64,
        actor: i64,
        text: &str,
        at: i64,
        via: Via,
    ) -> Result<Option<TitlesReport>> {
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if lines.is_empty() {
            return Ok(None);
        }
        ensure!(lines.len() <= MAX_TITLE_LINES, "一次最多設定 50 行。");
        let scope = self.scope(chat);
        let parsed: Vec<_> = lines.iter().map(|line| parse_title_line(line)).collect();
        let usernames = self.title_usernames(&parsed).await?;
        let mut report = TitlesReport {
            lines: vec![],
            premium: 0,
            set: 0,
            cleared: 0,
            failed: 0,
        };
        // Who these lines leave 尊贵: off the 普通 list (09-30).
        let mut vip = vec![];
        for (index, (line, parsed)) in lines.iter().zip(parsed).enumerate() {
            let target = match parsed {
                Ok((Who::Id(id), title)) => Ok((id, self.known_name(id).await?, title)),
                Ok((Who::Username(name), title)) => usernames
                    .get(&name.to_lowercase())
                    .copied()
                    .unwrap_or(Err(LineError::NotFound))
                    .map(|id| (id, format!("@{name}"), title)),
                Err(error) => Err(error),
            };
            let outcome = match target {
                Err(error) => TitleOutcome::Failed(error),
                Ok((user, shown, title)) => {
                    let target = LineTarget { user, shown };
                    match title {
                        TitleEdit::Keep => {
                            match set_premium(&self.db, &scope, user, actor, at).await {
                                Ok(true) => {
                                    self.db
                                        .audit(
                                            &scope,
                                            actor,
                                            "card_premium_set",
                                            &via.mark(json!({"target":user})),
                                        )
                                        .await?;
                                    report.premium += 1;
                                    vip.push(user);
                                    TitleOutcome::Premium(target)
                                }
                                Ok(false) => {
                                    vip.push(user);
                                    TitleOutcome::AlreadyPremium(target)
                                }
                                Err(error) if error.is::<TitlesFull>() => {
                                    TitleOutcome::Failed(LineError::Full)
                                }
                                Err(error) => return Err(error),
                            }
                        }
                        TitleEdit::Set(title) => {
                            match set_title(&self.db, &scope, user, &title, actor, at).await {
                                Ok(previous) => {
                                    self.db
                                        .audit(
                                            &scope,
                                            actor,
                                            "card_title_set",
                                            &via.mark(json!({"target":user,"title":title,"previous":previous})),
                                        )
                                        .await?;
                                    report.set += 1;
                                    vip.push(user);
                                    TitleOutcome::Set(target, title)
                                }
                                Err(error) if error.is::<TitlesFull>() => {
                                    TitleOutcome::Failed(LineError::Full)
                                }
                                Err(error) => return Err(error),
                            }
                        }
                        TitleEdit::Clear => {
                            match clear_title(&self.db, &scope, user, actor, at).await? {
                                Some(previous) => {
                                    self.db
                                        .audit(
                                            &scope,
                                            actor,
                                            "card_title_cleared",
                                            &via.mark(json!({"target":user,"title":Value::Null,"previous":previous})),
                                        )
                                        .await?;
                                    report.cleared += 1;
                                    TitleOutcome::Cleared(target)
                                }
                                None => TitleOutcome::Untitled(target),
                            }
                        }
                    }
                }
            };
            if matches!(outcome, TitleOutcome::Failed(_)) {
                report.failed += 1;
            }
            report.lines.push(ReportLine {
                number: index + 1,
                line: (*line).to_owned(),
                outcome,
            });
        }
        if !vip.is_empty() {
            edit_regulars(&self.db, &scope, &[], &vip).await?;
        }
        Ok(Some(report))
    }
    /// Apply typed 设置头衔 lines one by one and show what each did: how many
    /// were set, cleared, and which lines failed and why. `None` when nothing
    /// was typed (the prompt stays open).
    async fn apply_titles(
        &self,
        chat: i64,
        destination: i64,
        language: &str,
        actor: i64,
        text: &str,
        at: i64,
    ) -> Result<Option<Effect>> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let Some(applied) = self
            .titles_report(chat, actor, text, at, Via::Telegram)
            .await?
        else {
            return Ok(None);
        };
        // A line as the result shows it: cut short, so 50 of them fit.
        let failure = |number: usize, line: &str, error: LineError| {
            format!(
                "❌ {}「{}」：{}",
                match language {
                    "en" => format!("Line {number}"),
                    _ => format!("第 {number} 行"),
                },
                lang::escape_html(&ui::short(line, 30)),
                line_error(language, error)
            )
        };
        let shown = |target: &LineTarget| lang::escape_html(&ui::short(&target.shown, 30));
        let report: Vec<String> = applied
            .lines
            .iter()
            .map(|entry| match &entry.outcome {
                TitleOutcome::Failed(error) => failure(entry.number, &entry.line, *error),
                TitleOutcome::Premium(target) => format!(
                    "👑 {} {}",
                    shown(target),
                    tr("已設為尊貴", "已设为尊贵", "is now VIP")
                ),
                TitleOutcome::AlreadyPremium(target) => format!(
                    "➖ {} {}",
                    shown(target),
                    tr("本來就是尊貴", "本来就是尊贵", "was VIP already")
                ),
                TitleOutcome::Set(target, title) => {
                    format!("✅ {} → {}", shown(target), lang::escape_html(title))
                }
                TitleOutcome::Cleared(target) => format!(
                    "🗑 {} {}",
                    shown(target),
                    tr(
                        "頭銜已清除（仍是尊貴）",
                        "头衔已清除（仍是尊贵）",
                        "title cleared (still VIP)"
                    )
                ),
                TitleOutcome::Untitled(target) => format!(
                    "➖ {} {}",
                    shown(target),
                    tr("本來就沒有頭銜", "本来就没有头衔", "had no title")
                ),
            })
            .collect();
        let summary = titles_summary(language, &applied);
        let listed = fitted_report(&report, language);
        Ok(Some(ui::menu(
            destination,
            format!(
                "{} <b>{}</b>\n\n{summary}\n{listed}",
                emoji::text("edit"),
                tr(
                    "設為尊貴／設定頭銜",
                    "设为尊贵／设置头衔",
                    "Make VIP / set titles"
                ),
            ),
            vec![
                vec![emoji::button(
                    "edit",
                    tr("繼續設定", "继续设置", "Set more"),
                    format!("cardn:{chat}:set"),
                )],
                vec![ui::button(
                    format!("👑 {}", tr("尊貴名單", "尊贵名单", "VIP list")),
                    format!("cardn:{chat}:0"),
                )],
                vec![ui::button(
                    format!("« {}", ui::text(language, "back")),
                    format!("m:{chat}:card"),
                )],
            ],
        )))
    }
    /// 设为普通 (1.1): the prompt for typed lines, one member each, with a
    /// 普通 title or without (10-03).
    async fn normal_prompt(
        &self,
        chat: i64,
        destination: i64,
        language: &str,
        actor: i64,
        at: i64,
    ) -> Result<Effect> {
        settings::save_session(
            &self.db,
            &self.tenant,
            actor,
            &settings::Session {
                chat,
                module: "card_ui".into(),
                field: "normal".into(),
                origin: None,
                sub: None,
            },
            at,
        )
        .await?;
        let text = match language {
            "zh-CN" => format!(
                "<b>设为普通</b>\n\n每行一笔，可以一次贴多行（最多 {MAX_TITLE_LINES} 行）：\n<code>@用户名</code>：设为普通（已有的普通头衔不变）\n<code>@用户名 头衔</code>：设为普通并设置头衔\n<code>@用户名 -</code>：清除头衔（仍是普通）\n用户名也可以换成用户ID。头衔 1 至 {MAX_TITLE} 个字。\n他们会加进普通名单，并移出尊贵名单（尊贵头衔一并清除），被呼叫时出普通名片；有头衔的人胶囊显示头衔，没有的显示“普通”。\n\n用 @用户名 时，对方要先在有机器人的群里发过言；找不到时请改用用户ID。"
            ),
            "en" => format!(
                "<b>Make regular</b>\n\nOne per line, several lines at once (at most {MAX_TITLE_LINES}):\n<code>@username</code>: make regular (a regular title they have stays)\n<code>@username title</code>: make regular with this title\n<code>@username -</code>: clear the title (still regular)\nA user id works in place of the username. A title is 1 to {MAX_TITLE} characters.\nThey go on the regular list and off the VIP list (their VIP title with them), and get the regular card; the capsule reads their title, or \"Regular\" without one.\n\nAn @username works once the bot has seen that member post; otherwise use the user id."
            ),
            _ => format!(
                "<b>設為普通</b>\n\n每行一筆，可以一次貼多行（最多 {MAX_TITLE_LINES} 行）：\n<code>@用戶名</code>：設為普通（已有的普通頭銜不變）\n<code>@用戶名 頭銜</code>：設為普通並設定頭銜\n<code>@用戶名 -</code>：清除頭銜（仍是普通）\n用戶名也可以換成用戶ID。頭銜 1 至 {MAX_TITLE} 字。\n他們會加進普通名單，並移出尊貴名單（尊貴頭銜一併清除），被呼叫時出普通名片；有頭銜的人膠囊顯示頭銜，沒有的顯示「普通」。\n\n用 @用戶名 時，對方要先在有機器人的群裡發過言；找不到時請改用用戶ID。"
            ),
        };
        Ok(ui::menu(
            destination,
            format!("{} {text}", emoji::text("edit")),
            vec![vec![ui::button(
                format!("« {}", ui::text(language, "back")),
                format!("cardn:{chat}:reg:0"),
            )]],
        ))
    }
    /// Apply typed 设为普通 lines one by one (09-30; titles 10-03): onto
    /// the 普通 list, off the 尊贵 one, and the 普通 title each line sets or
    /// clears; what each did, and how many moved, were retitled or failed.
    /// `None` when nothing was typed. Each change is on record as `via` made
    /// it. The caller has checked the actor's right to change the cards.
    pub(crate) async fn normal_report(
        &self,
        chat: i64,
        actor: i64,
        text: &str,
        via: Via,
    ) -> Result<Option<NormalReport>> {
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if lines.is_empty() {
            return Ok(None);
        }
        ensure!(lines.len() <= MAX_TITLE_LINES, "一次最多設定 50 行。");
        let scope = self.scope(chat);
        let parsed: Vec<_> = lines.iter().map(|line| parse_title_line(line)).collect();
        let usernames = self.title_usernames(&parsed).await?;
        let mut report = NormalReport {
            lines: vec![],
            moved: 0,
            retitled: 0,
            failed: 0,
        };
        // Who the 普通 list holds, and who these lines put on it.
        let card: CardSettings = self.db.settings(&scope, "card").await?;
        let (mut regulars, mut held) = (card.regular_users, card.regular_titles);
        let mut added = vec![];
        // 普通頭銜 (10-03): the titles these lines set, or clear (empty).
        let mut titled: Vec<(i64, String)> = vec![];
        for (index, (line, parsed)) in lines.iter().zip(parsed).enumerate() {
            let target = match parsed {
                Ok((Who::Id(id), edit)) => Ok((id, self.known_name(id).await?, edit)),
                Ok((Who::Username(name), edit)) => usernames
                    .get(&name.to_lowercase())
                    .copied()
                    .unwrap_or(Err(LineError::NotFound))
                    .map(|id| (id, format!("@{name}"), edit)),
                Err(error) => Err(error),
            };
            let outcome = match target {
                Err(error) => NormalOutcome::Failed(error),
                Ok((user, shown, edit)) => {
                    let target = LineTarget { user, shown };
                    let listed = regulars.contains(&user);
                    if !listed && regulars.len() >= MAX_REGULAR_USERS {
                        // A full list takes nobody more, before anything changes.
                        NormalOutcome::Full(target)
                    } else {
                        let was_premium = remove_premium(&self.db, &scope, user, None).await?;
                        if let Some(previous) = &was_premium {
                            self.db
                                .audit(
                                    &scope,
                                    actor,
                                    "card_premium_removed",
                                    &via.mark(json!({"target":user,"title":previous})),
                                )
                                .await?;
                        }
                        if !listed {
                            regulars.push(user);
                            added.push(user);
                        }
                        // The title this line leaves them with, when it changes it.
                        let retitled = match edit {
                            TitleEdit::Keep => None,
                            TitleEdit::Set(title) => {
                                (held.get(&user) != Some(&title)).then_some(title)
                            }
                            TitleEdit::Clear => held.contains_key(&user).then(String::new),
                        };
                        if let Some(title) = &retitled {
                            if title.is_empty() {
                                held.remove(&user);
                            } else {
                                held.insert(user, title.clone());
                            }
                            titled.retain(|(other, _)| *other != user);
                            titled.push((user, title.clone()));
                        }
                        if was_premium.is_some() || !listed || retitled.is_some() {
                            if was_premium.is_some() || !listed {
                                report.moved += 1;
                            }
                            NormalOutcome::Changed {
                                target,
                                was_premium: was_premium.is_some(),
                                added: !listed,
                                retitled,
                            }
                        } else {
                            NormalOutcome::Unchanged(target)
                        }
                    }
                }
            };
            if matches!(outcome, NormalOutcome::Failed(_) | NormalOutcome::Full(_)) {
                report.failed += 1;
            }
            report.lines.push(ReportLine {
                number: index + 1,
                line: (*line).to_owned(),
                outcome,
            });
        }
        if !added.is_empty() {
            edit_regulars(&self.db, &scope, &added, &[]).await?;
            self.db
                .audit(
                    &scope,
                    actor,
                    "card_regular_added",
                    &via.mark(json!({"added":added,"count":regulars.len()})),
                )
                .await?;
        }
        if !titled.is_empty() {
            edit_regular_titles(&self.db, &scope, &titled).await?;
            self.db
                .audit(
                    &scope,
                    actor,
                    "card_regular_titles",
                    &via.mark(json!({"titles":titled})),
                )
                .await?;
        }
        report.retitled = titled.len();
        Ok(Some(report))
    }
    /// Apply typed 设为普通 lines one by one and show what each did: onto
    /// the 普通 list (09-30), off the 尊贵 one. `None` when nothing was
    /// typed (the prompt stays open).
    async fn apply_normal(
        &self,
        chat: i64,
        destination: i64,
        language: &str,
        actor: i64,
        text: &str,
    ) -> Result<Option<Effect>> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let Some(applied) = self.normal_report(chat, actor, text, Via::Telegram).await? else {
            return Ok(None);
        };
        let shown = |target: &LineTarget| lang::escape_html(&ui::short(&target.shown, 30));
        let report: Vec<String> = applied
            .lines
            .iter()
            .map(|entry| match &entry.outcome {
                NormalOutcome::Failed(error) => format!(
                    "❌ {}「{}」：{}",
                    match language {
                        "en" => format!("Line {}", entry.number),
                        _ => format!("第 {} 行", entry.number),
                    },
                    lang::escape_html(&ui::short(&entry.line, 30)),
                    line_error(language, *error)
                ),
                NormalOutcome::Full(target) => format!(
                    "❌ {} {}",
                    shown(target),
                    tr(
                        "普通名單已滿（最多 1000 人）",
                        "普通名单已满（最多 1000 人）",
                        "the regular list is full (1000 at most)"
                    )
                ),
                NormalOutcome::Changed {
                    target,
                    was_premium,
                    added,
                    retitled,
                } => {
                    let did = if *was_premium {
                        tr(
                            "已設為普通（移出尊貴）",
                            "已设为普通（移出尊贵）",
                            "is now regular (off the VIP list)",
                        )
                    } else if *added {
                        tr("已設為普通", "已设为普通", "is now regular")
                    } else {
                        ""
                    };
                    let title = match retitled.as_deref() {
                        Some("") => tr("頭銜已清除", "头衔已清除", "title cleared").to_owned(),
                        Some(title) => format!(
                            "{}：{}",
                            tr("頭銜", "头衔", "title"),
                            lang::escape_html(title)
                        ),
                        None => String::new(),
                    };
                    let sep = if did.is_empty() || title.is_empty() {
                        ""
                    } else {
                        tr("，", "，", ", ")
                    };
                    format!("👤 {} {did}{sep}{title}", shown(target))
                }
                NormalOutcome::Unchanged(target) => format!(
                    "➖ {} {}",
                    shown(target),
                    tr(
                        "本來就在普通名單",
                        "本来就在普通名单",
                        "was on the regular list already"
                    )
                ),
            })
            .collect();
        let summary = normal_summary(language, &applied);
        let listed = fitted_report(&report, language);
        Ok(Some(ui::menu(
            destination,
            format!(
                "{} <b>{}</b>\n\n{summary}\n{listed}",
                emoji::text("edit"),
                tr("設為普通", "设为普通", "Make regular"),
            ),
            vec![
                vec![
                    ui::button(
                        format!("👤 {}", tr("普通名單", "普通名单", "Regular list")),
                        format!("cardn:{chat}:reg:0"),
                    ),
                    ui::button(
                        format!("👑 {}", tr("尊貴名單", "尊贵名单", "VIP list")),
                        format!("cardn:{chat}:0"),
                    ),
                ],
                vec![ui::button(
                    format!("« {}", ui::text(language, "back")),
                    format!("m:{chat}:card"),
                )],
            ],
        )))
    }
    #[allow(clippy::too_many_arguments)]
    async fn card_prompt(
        &self,
        chat: i64,
        destination: i64,
        language: &str,
        actor: i64,
        field: &str,
        hint: &str,
        back: &str,
        at: i64,
    ) -> Result<Effect> {
        settings::save_session(
            &self.db,
            &self.tenant,
            actor,
            &settings::Session {
                chat,
                module: "card_ui".into(),
                field: field.into(),
                origin: None,
                sub: None,
            },
            at,
        )
        .await?;
        Ok(ui::menu(
            destination,
            format!(
                "{} {}\n\n{}",
                emoji::text("edit"),
                t(language, "assets"),
                lang::escape_html(hint)
            ),
            vec![vec![ui::button(
                format!("« {}", ui::text(language, "back")),
                back.to_owned(),
            )]],
        ))
    }
    /// A layout's artwork in this group, with the other layouts one click away.
    async fn art_menu(
        &self,
        chat: i64,
        destination: i64,
        language: &str,
        style: &str,
    ) -> Result<Effect> {
        ensure!(STYLES.contains(&style), "版式無效。");
        let scope = self.scope(chat);
        // The menu is the clicker's private chat: `destination` is them.
        let (art, settings, uploads, (_, timezone)) = tokio::try_join!(
            art(&self.db, &scope, style),
            self.db.settings::<CardSettings>(&scope, "card"),
            gallery_uploads(&self.db, &self.tenant, style),
            self.db.preferences(&self.tenant, destination),
        )?;
        let state = |present: bool| ui::text(language, if present { "on" } else { "off" });
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let used: Vec<&str> = [
            (settings.style_normal == style).then(|| tr("普通", "普通", "normal")),
            (settings.style_vip == style).then_some("VIP"),
        ]
        .into_iter()
        .flatten()
        .collect();
        // 內建底圖庫 (10-19): where this layout's background comes from; the
        // shared uploads (1.1 補六十) are in it too.
        let presets = card::presets(Style::parse(style));
        let names = Self::gallery_names(language, &timezone, &presets, &uploads);
        let source = match Self::gallery_choice(style, &art, &uploads).place(presets.len()) {
            Some(i) => names[i].clone(),
            None => t(language, "custom_upload"),
        };
        let gallery_row = (names.len() > 1).then(|| {
            vec![ui::button(
                format!("🖼 {}（{}）", t(language, "gallery"), names.len()),
                format!("carda:{chat}:{style}:lib"),
            )]
        });
        // The layouts, three to a row (1.1 補六十四: five of them).
        let layouts = ["black_gold", "glass", "terminal", "gold_ring", "blur"];
        let mut rows: Vec<Vec<_>> = layouts
            .chunks(3)
            .map(|chunk| {
                chunk
                    .iter()
                    .map(|s| {
                        ui::button(
                            format!(
                                "{}{}",
                                if *s == style { "✅ " } else { "" },
                                style_name(language, s)
                            ),
                            format!("carda:{chat}:{s}"),
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let layout_rows = rows.len();
        rows.extend([
            vec![
                ui::button(
                    format!("🖼 {}", t(language, "upload_bg")),
                    format!("carda:{chat}:{style}:bg"),
                ),
                emoji::button(
                    "remove",
                    t(language, "remove"),
                    format!("carda:{chat}:{style}:rmbg"),
                ),
            ],
            vec![
                ui::button(
                    format!("🪟 {}", t(language, "upload_fg")),
                    format!("carda:{chat}:{style}:fg"),
                ),
                emoji::button(
                    "remove",
                    t(language, "remove"),
                    format!("carda:{chat}:{style}:rmfg"),
                ),
            ],
            vec![
                emoji::button(
                    "preview",
                    tr("普通預覽", "普通预览", "Normal preview"),
                    format!("cardp:{chat}:n"),
                ),
                emoji::button(
                    "preview",
                    tr("VIP 預覽", "VIP 预览", "VIP preview"),
                    format!("cardp:{chat}:v"),
                ),
            ],
            vec![ui::button(
                format!("« {}", ui::text(language, "back")),
                format!("m:{chat}:card"),
            )],
        ]);
        if let Some(row) = gallery_row {
            rows.insert(layout_rows, row);
        }
        Ok(ui::menu(
            destination,
            format!(
                "🎨 <b>{}</b> · {}\n{}：{}\n{}：{}（{}：{}）\n{}：{}\n\n{}",
                t(language, "assets"),
                style_name(language, style),
                tr("本群使用", "本群使用", "Used here for"),
                if used.is_empty() {
                    tr("（沒有類型使用）", "（没有类型使用）", "(no type)").to_owned()
                } else {
                    used.join("、")
                },
                t(language, "background"),
                state(art.background.is_some()),
                t(language, "gallery_source"),
                lang::escape_html(&source),
                t(language, "overlay"),
                state(art.overlay.is_some()),
                t(language, "assets_hint")
            ),
            rows,
        ))
    }
    /// 內建底圖庫 (10-19): which gallery entry a layout's background is —
    /// the built-in default (nothing stored), a preset or a shared upload
    /// (1.1 補六十; the stored bytes are its own), or an upload the gallery
    /// no longer has.
    pub(crate) fn gallery_choice(style: &str, art: &Art, uploads: &[Upload]) -> Choice {
        let Some(bytes) = &art.background else {
            return Choice::Default;
        };
        if let Some(i) = card::presets(Style::parse(style))
            .iter()
            .position(|p| p.bytes == bytes.as_slice())
        {
            return Choice::Preset(i + 1);
        }
        let id = upload_id(bytes);
        uploads
            .iter()
            .position(|u| u.id == id)
            .map_or(Choice::Custom, Choice::Upload)
    }
    /// Every gallery entry's name for a layout, in its order: the built-in
    /// default, the presets, then the uploads (newest first).
    pub(crate) fn gallery_names(
        language: &str,
        timezone: &str,
        presets: &[&card::Preset],
        uploads: &[Upload],
    ) -> Vec<String> {
        std::iter::once(t(language, "gallery_default"))
            .chain(presets.iter().map(|p| Self::preset_name(language, p)))
            .chain(
                uploads
                    .iter()
                    .map(|u| Self::upload_name(language, timezone, u, true)),
            )
            .collect()
    }
    /// A gallery upload's name: 自訂 and when it was uploaded, in the
    /// reader's time (the date alone, `with_time` off, for a button).
    pub(crate) fn upload_name(
        language: &str,
        timezone: &str,
        upload: &Upload,
        with_time: bool,
    ) -> String {
        use chrono::TimeZone;
        let when = timezone
            .parse::<chrono_tz::Tz>()
            .ok()
            .and_then(|tz| tz.timestamp_opt(upload.created_at, 0).single())
            .map(|v| {
                v.format(if with_time { "%m-%d %H:%M" } else { "%m-%d" })
                    .to_string()
            })
            .unwrap_or_default();
        format!("{} {when}", t(language, "gallery_upload"))
            .trim_end()
            .to_owned()
    }
    pub(crate) fn preset_name(language: &str, preset: &card::Preset) -> String {
        lang::choose(language, preset.names[0], preset.names[1], preset.names[2]).to_owned()
    }
    /// 內建底圖庫 page for a layout: every choice by number, the current one
    /// ticked; a pick applies to the whole group (each group its own).
    /// `with_sheet` also queues the picture of every choice to the chat (it
    /// lands under this menu) — on opening, not after each pick.
    #[allow(clippy::too_many_arguments)]
    async fn gallery_menu(
        &self,
        chat: i64,
        destination: i64,
        language: &str,
        style: &str,
        actor: i64,
        notice: Option<String>,
        with_sheet: bool,
        at: i64,
    ) -> Result<Effect> {
        ensure!(STYLES.contains(&style), "版式無效。");
        let scope = self.scope(chat);
        let layout = Style::parse(style);
        let (art, mut uploads, (_, timezone), owner) = tokio::try_join!(
            art(&self.db, &scope, style),
            gallery_uploads(&self.db, &self.tenant, style),
            self.db.preferences(&self.tenant, actor),
            super::standing::is_owner(&self.db, &self.tenant, actor),
        )?;
        // The overview needs every picture: one taken out meanwhile is left
        // out of the menu too, so the numbers match.
        let bodies = if with_sheet {
            let bodies = gallery_upload_bodies(&self.db, &self.tenant, style).await?;
            uploads.retain(|u| bodies.contains_key(&u.id));
            bodies
        } else {
            HashMap::new()
        };
        let presets = card::presets(layout);
        // The default and the presets: picked by number; uploads by id.
        let fixed = presets.len() + 1;
        let current = Self::gallery_choice(style, &art, &uploads).place(presets.len());
        let names = Self::gallery_names(language, &timezone, &presets, &uploads);
        let mut text = format!(
            "{}🖼 <b>{}</b> · {}\n{}\n",
            notice.map_or(String::new(), |n| format!(
                "✅ {}\n\n",
                lang::escape_html(&n)
            )),
            t(language, "gallery"),
            style_name(language, style),
            t(language, "gallery_hint"),
        );
        for (i, name) in names.iter().enumerate() {
            text.push_str(&format!(
                "\n{} {}{}",
                i + 1,
                lang::escape_html(name),
                if current == Some(i) { " ✅" } else { "" }
            ));
        }
        if current.is_none() {
            text.push_str(&format!(
                "\n\n{}：{} ✅",
                t(language, "gallery_source"),
                t(language, "custom_upload")
            ));
        }
        let mut rows: Vec<Vec<Value>> = names
            .chunks(2)
            .enumerate()
            .map(|(row, pair)| {
                pair.iter()
                    .enumerate()
                    .map(|(j, name)| {
                        let i = row * 2 + j;
                        let (label, data) = if i < fixed {
                            (ui::short(name, 10), format!("carda:{chat}:{style}:use:{i}"))
                        } else {
                            let upload = &uploads[i - fixed];
                            (
                                Self::upload_name(language, &timezone, upload, false),
                                format!("carda:{chat}:{style}:mine:{}", upload.id),
                            )
                        };
                        ui::button(
                            format!(
                                "{}{} {label}",
                                if current == Some(i) { "✅ " } else { "" },
                                i + 1,
                            ),
                            data,
                        )
                    })
                    .collect()
            })
            .collect();
        if uploads.iter().any(|u| owner || u.uploaded_by == actor) {
            rows.push(vec![emoji::button(
                "remove",
                t(language, "gallery_manage"),
                format!("carda:{chat}:{style}:mines"),
            )]);
        }
        rows.push(vec![
            emoji::button(
                "preview",
                lang::choose(language, "普通預覽", "普通预览", "Normal preview"),
                format!("cardp:{chat}:n"),
            ),
            emoji::button(
                "preview",
                lang::choose(language, "VIP 預覽", "VIP 预览", "VIP preview"),
                format!("cardp:{chat}:v"),
            ),
        ]);
        rows.push(vec![ui::button(
            format!("« {}", ui::text(language, "back")),
            format!("carda:{chat}:{style}"),
        )]);
        if with_sheet {
            let tiles: Vec<(String, Vec<u8>)> = names
                .iter()
                .cloned()
                .zip(
                    std::iter::once(card::default_background(layout))
                        .chain(presets.iter().map(|p| p.bytes))
                        .map(<[u8]>::to_vec)
                        .chain(uploads.iter().map(|u| bodies[&u.id].clone())),
                )
                .collect();
            // Decoding and resizing every picture is CPU work: off the async
            // workers.
            let sheet = tokio::task::spawn_blocking(move || {
                let tiles: Vec<(String, &[u8])> = tiles
                    .iter()
                    .map(|(name, bytes)| (name.clone(), bytes.as_slice()))
                    .collect();
                card::gallery_sheet(layout, &tiles, current)
            })
            .await
            .context("gallery sheet stopped")??;
            let body = json!({
                "chat_id": destination,
                "caption": t(language, "gallery_caption"),
                "_upload": {"field":"photo","filename":"gallery.jpg","base64":STANDARD.encode(sheet)},
            });
            self.db
                .enqueue(
                    &format!("{}:cardgallery:{chat}:{actor}:{style}:{at}", self.tenant),
                    &scope,
                    "telegram",
                    &serde_json::to_value(Effect::new("sendPhoto", body))?,
                    at,
                )
                .await?;
        }
        Ok(ui::menu(destination, text, rows))
    }
    /// 刪除自訂圖 (1.1 補六十): the shared uploads of a layout `actor` may
    /// take out of the gallery — their own, or all of them for the bot's
    /// owners — one button each.
    async fn gallery_remove_menu(
        &self,
        chat: i64,
        destination: i64,
        language: &str,
        style: &str,
        actor: i64,
        notice: Option<String>,
    ) -> Result<Effect> {
        ensure!(STYLES.contains(&style), "版式無效。");
        let (uploads, (_, timezone), owner) = tokio::try_join!(
            gallery_uploads(&self.db, &self.tenant, style),
            self.db.preferences(&self.tenant, actor),
            super::standing::is_owner(&self.db, &self.tenant, actor),
        )?;
        let fixed = card::presets(Style::parse(style)).len() + 1;
        let theirs: Vec<(usize, &Upload)> = uploads
            .iter()
            .enumerate()
            .filter(|(_, u)| owner || u.uploaded_by == actor)
            .map(|(i, u)| (fixed + i + 1, u))
            .collect();
        let mut text = format!(
            "{}🗑 <b>{}</b> · {}\n{}\n",
            notice.map_or(String::new(), |n| format!(
                "✅ {}\n\n",
                lang::escape_html(&n)
            )),
            t(language, "gallery_manage"),
            style_name(language, style),
            t(language, "gallery_manage_hint"),
        );
        if theirs.is_empty() {
            text.push_str(&format!("\n{}", t(language, "gallery_manage_none")));
        }
        for (number, upload) in &theirs {
            text.push_str(&format!(
                "\n{number} {}",
                lang::escape_html(&Self::upload_name(language, &timezone, upload, true))
            ));
        }
        let mut rows: Vec<Vec<Value>> = theirs
            .chunks(2)
            .map(|pair| {
                pair.iter()
                    .map(|(number, upload)| {
                        ui::button(
                            format!(
                                "🗑 {number} {}",
                                Self::upload_name(language, &timezone, upload, false)
                            ),
                            format!("carda:{chat}:{style}:rmmine:{}", upload.id),
                        )
                    })
                    .collect()
            })
            .collect();
        rows.push(vec![ui::button(
            format!("« {}", ui::text(language, "back")),
            format!("carda:{chat}:{style}:lib:q"),
        )]);
        Ok(ui::menu(destination, text, rows))
    }
    pub(super) async fn card_callback(&self, callback: &Callback, at: i64) -> Result<Vec<Effect>> {
        let actor = callback.from.id;
        self.db.save_user(&self.tenant, &callback.from).await?;
        let (language, _) = self.db.preferences(&self.tenant, actor).await?;
        let tr = |tw, cn, en| lang::choose(&language, tw, cn, en);
        let destination = actor;
        let parts: Vec<&str> = callback.data.split(':').collect();
        let part = |i: usize| parts.get(i).copied().context("按鈕資料無效。");
        let chat: i64 = part(1)?.parse()?;
        // Buttons that save or remove something ask the platform live; the
        // rest open menus and input prompts, whose saved input is checked live.
        let changes = match part(0)? {
            "cardu" => parts.get(2) == Some(&"rm"),
            "carda" => matches!(
                parts.get(3),
                Some(&("rmbg" | "rmfg" | "use" | "mine" | "rmmine"))
            ),
            "cardn" => matches!(parts.get(2), Some(&("rmy" | "regrm"))),
            _ => false,
        };
        self.require_manage_as(chat, actor, changes).await?;
        let mut effects = vec![Effect::new(
            "answerCallbackQuery",
            json!({"callback_query_id":callback.id}),
        )];
        let scope = self.scope(chat);
        match part(0)? {
            // 头衔管理: cardn:<chat>:<page> | set | rm:<user>:<page> |
            // rmy:<user>:<revision>:<page>; the 普通 list (09-30):
            // reg:<page> | regadd | regrm:<user>:<page>, and `normal`, the
            // 1.1 button, opens it.
            "cardn" => match part(2)? {
                "set" => effects.push(
                    self.titles_prompt(chat, destination, &language, actor, at)
                        .await?,
                ),
                "normal" | "reg" => {
                    let page: i64 = match part(2)? {
                        "reg" => part(3)?.parse().context("按鈕資料無效。")?,
                        _ => 0,
                    };
                    settings::cancel(&self.db, &self.tenant, actor).await?;
                    effects.push(
                        self.regular_menu(chat, destination, &language, page, None)
                            .await?,
                    );
                }
                // 设为普通 (1.1).
                "regadd" => effects.push(
                    self.normal_prompt(chat, destination, &language, actor, at)
                        .await?,
                ),
                "regrm" => {
                    let user: i64 = part(3)?.parse()?;
                    let page: i64 = part(4)?.parse()?;
                    settings::cancel(&self.db, &self.tenant, actor).await?;
                    let notice = if self
                        .remove_regular(chat, actor, user, Via::Telegram)
                        .await?
                    {
                        None
                    } else {
                        Some(tr(
                            "這位成員已經不在普通名單了。",
                            "这位成员已经不在普通名单了。",
                            "This member is not on the regular list any more.",
                        ))
                    };
                    effects.push(
                        self.regular_menu(chat, destination, &language, page, notice)
                            .await?,
                    );
                }
                "rm" => {
                    let user: i64 = part(3)?.parse()?;
                    let page: i64 = part(4)?.parse()?;
                    settings::cancel(&self.db, &self.tenant, actor).await?;
                    match self
                        .title_confirm(chat, destination, &language, user, page)
                        .await?
                    {
                        Some(page) => effects.push(page),
                        None => effects.push(
                            self.titles_menu(
                                chat,
                                destination,
                                &language,
                                page,
                                Some(tr(
                                    "這位成員已經不是尊貴了。",
                                    "这位成员已经不是尊贵了。",
                                    "This member is not VIP any more.",
                                )),
                            )
                            .await?,
                        ),
                    }
                }
                "rmy" => {
                    let user: i64 = part(3)?.parse()?;
                    let revision: i64 = part(4)?.parse()?;
                    let page: i64 = part(5)?.parse()?;
                    match self
                        .make_regular(chat, actor, user, Some(revision), Via::Telegram)
                        .await?
                    {
                        Some(_) => {
                            effects.push(
                                self.titles_menu(chat, destination, &language, page, None)
                                    .await?,
                            );
                        }
                        // The title changed (or went) after this page was
                        // shown: nothing is removed.
                        None => effects.push(
                            self.titles_menu(
                                chat,
                                destination,
                                &language,
                                page,
                                Some(tr(
                                    "頁面已過期：這位成員剛被改過，沒有變更任何東西。請在最新的名單上重新操作。",
                                    "页面已过期：这位成员刚被改过，没有变更任何东西。请在最新的名单上重新操作。",
                                    "This page is out of date: this member was just changed, so nothing changed. Please try again on the current list.",
                                )),
                            )
                            .await?,
                        ),
                    }
                }
                page => {
                    let page: i64 = page.parse().context("按鈕資料無效。")?;
                    settings::cancel(&self.db, &self.tenant, actor).await?;
                    effects.push(
                        self.titles_menu(chat, destination, &language, page.max(0), None)
                            .await?,
                    );
                }
            },
            // 指定使用者: the members who may trigger cards here.
            "cardu" => match parts.get(2).copied() {
                None => {
                    settings::cancel(&self.db, &self.tenant, actor).await?;
                    effects.push(self.trigger_menu(chat, destination, &language).await?);
                }
                Some("add") => {
                    settings::save_session(
                        &self.db,
                        &self.tenant,
                        actor,
                        &settings::Session {
                            chat,
                            module: "card_ui".into(),
                            field: "trigger_add".into(),
                            origin: None,
                            sub: None,
                        },
                        at,
                    )
                    .await?;
                    effects.push(ui::menu(
                        destination,
                        format!(
                            "{} {}",
                            emoji::text("members"),
                            lang::choose(
                            &language,
                            "<b>新增觸發名單</b>\n\n請發送使用者編號或 @用戶名，可一次多個（每行一個或用空白隔開），例如：\n123456789\n@someone\n\n用 @用戶名 時，對方要先在有機器人的群裡發過言。",
                            "<b>新增触发名单</b>\n\n请发送用户编号或 @用户名，可一次多个（每行一个或用空格隔开），例如：\n123456789\n@someone\n\n用 @用户名 时，对方要先在有机器人的群里发过言。",
                            "<b>Add to the trigger list</b>\n\nSend user ids or @usernames, several at once (one per line or space separated), e.g.:\n123456789\n@someone\n\nAn @username works once the bot has seen that member post.",
                        )
                        ),
                        vec![vec![ui::button(
                            format!("« {}", ui::text(&language, "back")),
                            format!("cardu:{chat}"),
                        )]],
                    ));
                }
                Some("rm") => {
                    let user: i64 = part(3)?.parse()?;
                    self.remove_callers(chat, actor, &[user], Via::Telegram)
                        .await?;
                    effects.push(self.trigger_menu(chat, destination, &language).await?);
                }
                Some(_) => bail!("按鈕資料無效。"),
            },
            "carda" => {
                // Artwork per layout: carda:<chat>:<style>[:bg|fg|rmbg|rmfg];
                // the gallery: :lib[:q] (q: without the overview picture),
                // :use:<n>, and the shared uploads (1.1 補六十) :mine:<id>,
                // :mines (the delete page), :rmmine:<id>.
                let style = part(2)?;
                ensure!(STYLES.contains(&style), "版式無效。");
                match part(3).ok() {
                    Some("bg") | Some("fg") => {
                        let kind = if part(3)? == "bg" {
                            "background"
                        } else {
                            "overlay"
                        };
                        effects.push(
                            self.card_prompt(
                                chat,
                                destination,
                                &language,
                                actor,
                                &format!("asset:{style}:{kind}"),
                                &t(&language, "hint_asset"),
                                &format!("carda:{chat}:{style}"),
                                at,
                            )
                            .await?,
                        );
                    }
                    Some("rmbg") | Some("rmfg") => {
                        let kind = if part(3)? == "rmbg" {
                            "background"
                        } else {
                            "overlay"
                        };
                        remove_art(&self.db, &scope, style, kind).await?;
                        effects.push(self.art_menu(chat, destination, &language, style).await?);
                    }
                    // 內建底圖庫 (10-19): the page, and a pick by number (0 the
                    // built-in default, 1.. the presets for this layout).
                    Some("lib") => {
                        settings::cancel(&self.db, &self.tenant, actor).await?;
                        effects.push(
                            self.gallery_menu(
                                chat,
                                destination,
                                &language,
                                style,
                                actor,
                                None,
                                parts.get(4) != Some(&"q"),
                                at,
                            )
                            .await?,
                        );
                    }
                    Some("mine") => {
                        let name = self
                            .apply_upload(
                                chat,
                                actor,
                                style,
                                part(4)?,
                                &language,
                                at,
                                Via::Telegram,
                            )
                            .await?;
                        effects.push(
                            self.gallery_menu(
                                chat,
                                destination,
                                &language,
                                style,
                                actor,
                                Some(format!("{}「{name}」", t(&language, "gallery_applied"))),
                                false,
                                at,
                            )
                            .await?,
                        );
                    }
                    Some("mines") => {
                        effects.push(
                            self.gallery_remove_menu(
                                chat,
                                destination,
                                &language,
                                style,
                                actor,
                                None,
                            )
                            .await?,
                        );
                    }
                    Some("rmmine") => {
                        let notice = if self
                            .remove_gallery_upload(chat, actor, style, part(4)?, Via::Telegram)
                            .await?
                        {
                            t(&language, "gallery_removed")
                        } else {
                            t(&language, "gallery_gone")
                        };
                        effects.push(
                            self.gallery_remove_menu(
                                chat,
                                destination,
                                &language,
                                style,
                                actor,
                                Some(notice),
                            )
                            .await?,
                        );
                    }
                    Some("use") => {
                        let index: usize = part(4)?.parse()?;
                        let name = match self
                            .apply_preset(chat, actor, style, index, at, Via::Telegram)
                            .await?
                        {
                            None => t(&language, "gallery_default"),
                            Some(preset) => Self::preset_name(&language, preset),
                        };
                        effects.push(
                            self.gallery_menu(
                                chat,
                                destination,
                                &language,
                                style,
                                actor,
                                Some(format!("{}「{name}」", t(&language, "gallery_applied"))),
                                false,
                                at,
                            )
                            .await?,
                        );
                    }
                    _ => {
                        settings::cancel(&self.db, &self.tenant, actor).await?;
                        effects.push(self.art_menu(chat, destination, &language, style).await?);
                    }
                }
            }
            // Preview, sent privately to the clicker: cardp:<chat>:n as a
            // regular member, :v as a VIP one (with their title, if they are
            // on the list; else a VIP without a title), and cardp:<chat> as
            // the group would show them.
            "cardp" => {
                let settings: CardSettings = self.db.settings(&scope, "card").await?;
                let own = title(&self.db, &scope, actor).await?;
                let (kind, sample, title) = match parts.get(2).copied() {
                    Some("n") => ("n", false, None),
                    Some("v") => ("v", own.is_none(), Some(own.unwrap_or_default())),
                    None => ("m", false, own),
                    Some(_) => bail!("按鈕資料無效。"),
                };
                let job = format!("{}:cardpreview:{chat}:{actor}:{kind}:{at}", self.tenant);
                queue_card(
                    self,
                    &scope,
                    &settings,
                    &callback.from,
                    title,
                    (destination, None),
                    &job,
                    "",
                    at,
                )
                .await?;
                effects[0].body["text"] = json!(if sample {
                    tr(
                        "尊貴預覽已送到私聊（你不在本群的尊貴名單，以沒有頭銜的尊貴示範）。",
                        "尊贵预览已发到私聊（你不在本群的尊贵名单，以没有头衔的尊贵示范）。",
                        "The VIP preview is in your private chat (you are not on this group's VIP list; shown as a VIP without a title).",
                    )
                    .to_owned()
                } else {
                    t(&language, "preview_sent")
                });
            }
            _ => bail!("按鈕資料無效。"),
        }
        Ok(effects)
    }
    pub(super) async fn card_input(
        &self,
        session: &settings::Session,
        message: &Message,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let actor = message.from.as_ref().context("缺少操作者。")?.id;
        let chat = session.chat;
        self.require_manage(chat, actor).await?;
        let (language, _) = self.db.preferences(&self.tenant, actor).await?;
        let destination = message.chat.id;
        let text = message.text();
        let text = text.trim();
        let (kind, key) = session
            .field
            .split_once(':')
            .unwrap_or((session.field.as_str(), ""));
        let panel = match kind {
            "asset" => {
                let (style, asset_kind) = key.split_once(':').context("素材欄位無效。")?;
                // A document keeps PNG transparency; a compressed photo suits backgrounds.
                let file = message
                    .extra
                    .get("document")
                    .and_then(|d| d["file_id"].as_str())
                    .or_else(|| {
                        message
                            .extra
                            .get("photo")
                            .and_then(Value::as_array)
                            .and_then(|p| p.last())
                            .and_then(|p| p["file_id"].as_str())
                    })
                    .context("請傳送圖片檔；PNG 請以檔案方式傳送以保留透明。")?;
                let bytes = self
                    .api
                    .download(file, 2 * 1024 * 1024)
                    .await
                    .map_err(|_| anyhow::anyhow!("無法下載圖片，請確認在 2MB 以內。"))?;
                self.store_artwork(chat, actor, style, asset_kind, &bytes, at, Via::Telegram)
                    .await?;
                self.art_menu(chat, destination, &language, style).await?
            }
            "titles" => {
                match self
                    .apply_titles(chat, destination, &language, actor, text, at)
                    .await?
                {
                    Some(panel) => panel,
                    // Nothing typed: one hint, and the prompt stays open.
                    None => {
                        return Ok(vec![Effect::message(
                            destination,
                            lang::choose(
                                &language,
                                "請發送「@用戶名」或「@用戶名 頭銜」（也可以用用戶ID），每行一筆。",
                                "请发送“@用户名”或“@用户名 头衔”（也可以用用户ID），每行一笔。",
                                "Send \"@username\" or \"@username title\" (or a user id), one per line.",
                            ),
                        )]);
                    }
                }
            }
            "normal" => {
                match self
                    .apply_normal(chat, destination, &language, actor, text)
                    .await?
                {
                    Some(panel) => panel,
                    // Nothing typed: one hint, and the prompt stays open.
                    None => {
                        return Ok(vec![Effect::message(
                            destination,
                            lang::choose(
                                &language,
                                "請發送 @用戶名 或用戶ID，每行一個。",
                                "请发送 @用户名 或用户ID，每行一个。",
                                "Send an @username or a user id, one per line.",
                            ),
                        )]);
                    }
                }
            }
            "trigger_add" => {
                // A mistake gets one hint and the prompt stays open.
                let hint = match self.add_callers(chat, actor, text, Via::Telegram).await? {
                    CallersAdded::Added { .. } => None,
                    CallersAdded::Nothing => Some("請發送使用者編號或 @用戶名。".to_owned()),
                    CallersAdded::Unknown(unknown) => Some(format!(
                        "找不到：{}（@用戶名要對方先在有機器人的群裡發過言；也可以改填使用者編號）。這次沒有加入任何人。",
                        unknown.join("、")
                    )),
                };
                if let Some(hint) = hint {
                    return Ok(vec![Effect::message(
                        destination,
                        lang::localize(&language, &hint),
                    )]);
                }
                self.trigger_menu(chat, destination, &language).await?
            }
            _ => bail!("未知的名片輸入。"),
        };
        settings::cancel(&self.db, &self.tenant, actor).await?;
        Ok(vec![panel])
    }
}
/// 名片即時預覽 (網頁後台 1.1 補五十五): `user`'s card as JPEG, drawn now as
/// the group would send it under `settings` (with `title`; none for 普通) —
/// nothing queued, nothing sent. Their photo and group tag are asked of the
/// platform and remembered as for a card; the number is the stored one.
pub(crate) async fn render_card_jpeg(
    engine: &Engine,
    scope: &Scope,
    settings: &CardSettings,
    user: &User,
    title: Option<String>,
    at: i64,
) -> Result<Vec<u8>> {
    let phone = if settings.show_phone {
        stored_phone(engine, user.id).await
    } else {
        None
    };
    let prepared = prepare(engine, scope, settings, user, title, "", at, phone).await?;
    Ok(draw(engine, user.id, prepared, at).await?.0)
}
/// What changes a group's cards, for Telegram's menus and the web page alike
/// (網頁後台 1.1 補五十五: the logic moved out of the callbacks unchanged).
/// The caller has checked the actor's right to change them.
impl Engine {
    /// 名片呼叫名單 新增 (1.1): the members `text` names (user ids, or
    /// @usernames the bot has seen; split by spaces, commas, 、 or lines)
    /// onto the group's list, in one edit of its card settings (10-21: no
    /// longer the whole setting read and written back, so a change made
    /// meanwhile stays). An entry naming nobody adds nobody; the list holds
    /// [`MAX_TRIGGER_USERS`].
    pub(crate) async fn add_callers(
        &self,
        chat: i64,
        actor: i64,
        text: &str,
        via: Via,
    ) -> Result<CallersAdded> {
        let scope = self.scope(chat);
        let mut unknown = vec![];
        let mut named: Vec<i64> = vec![];
        for entry in text
            .split(|c: char| c.is_whitespace() || c == ',' || c == '，' || c == '、')
            .filter(|e| !e.is_empty())
        {
            let id = match entry.strip_prefix('@') {
                Some(name) => resolve(&self.db, &self.tenant, Target::Username(name.into()))
                    .await?
                    .map(|u| u.id),
                None => entry.parse::<i64>().ok().filter(|id| *id > 0),
            };
            match id {
                Some(id) if !named.contains(&id) => named.push(id),
                Some(_) => {}
                None => unknown.push(entry.to_owned()),
            }
        }
        if !unknown.is_empty() {
            return Ok(CallersAdded::Unknown(unknown));
        }
        if named.is_empty()
            && self
                .db
                .settings::<CardSettings>(&scope, "card")
                .await?
                .trigger_users
                .is_empty()
        {
            return Ok(CallersAdded::Nothing);
        }
        let (mut added, mut count) = (vec![], 0);
        self.db
            .edit_settings(&scope, "card", |stored| {
                let mut card: CardSettings = serde_json::from_value(stored)?;
                for id in &named {
                    if !card.trigger_users.contains(id) {
                        card.trigger_users.push(*id);
                        added.push(*id);
                    }
                }
                ensure!(
                    card.trigger_users.len() <= MAX_TRIGGER_USERS,
                    "觸發名單最多 100 人。"
                );
                count = card.trigger_users.len();
                Ok(serde_json::to_value(card)?)
            })
            .await?;
        self.db
            .audit(
                &scope,
                actor,
                "card_trigger_users",
                &via.mark(json!({"added":added,"count":count})),
            )
            .await?;
        Ok(CallersAdded::Added { added, count })
    }
    /// 名片呼叫名單 移除: these members off the group's list, in one edit of
    /// its card settings, each on record; how many the list holds now.
    pub(crate) async fn remove_callers(
        &self,
        chat: i64,
        actor: i64,
        users: &[i64],
        via: Via,
    ) -> Result<usize> {
        let scope = self.scope(chat);
        let mut count = 0;
        self.db
            .edit_settings(&scope, "card", |stored| {
                let mut card: CardSettings = serde_json::from_value(stored)?;
                card.trigger_users.retain(|u| !users.contains(u));
                count = card.trigger_users.len();
                Ok(serde_json::to_value(card)?)
            })
            .await?;
        for user in users {
            self.db
                .audit(
                    &scope,
                    actor,
                    "card_trigger_users",
                    &via.mark(json!({"removed":user,"count":count})),
                )
                .await?;
        }
        Ok(count)
    }
    /// 设为普通 from the 尊贵 list (1.1): off it, their title with them, and
    /// onto the 普通 list (09-30). With `revision`, only while their entry is
    /// still the one set then (a list older than it removes nothing). The
    /// title they had (empty: none); `None` when nothing was removed.
    pub(crate) async fn make_regular(
        &self,
        chat: i64,
        actor: i64,
        user: i64,
        revision: Option<i64>,
        via: Via,
    ) -> Result<Option<String>> {
        let scope = self.scope(chat);
        let Some(previous) = remove_premium(&self.db, &scope, user, revision).await? else {
            return Ok(None);
        };
        edit_regulars(&self.db, &scope, &[user], &[]).await?;
        self.db
            .audit(
                &scope,
                actor,
                "card_premium_removed",
                &via.mark(json!({"target":user,"title":previous})),
            )
            .await?;
        Ok(Some(previous))
    }
    /// A member off the 普通 list (09-30), their 普通 title with them (they
    /// stay regular: the list changes no card); false when they were not on
    /// it.
    pub(crate) async fn remove_regular(
        &self,
        chat: i64,
        actor: i64,
        user: i64,
        via: Via,
    ) -> Result<bool> {
        let scope = self.scope(chat);
        let card: CardSettings = self.db.settings(&scope, "card").await?;
        if !card.regular_users.contains(&user) {
            return Ok(false);
        }
        edit_regulars(&self.db, &scope, &[], &[user]).await?;
        self.db
            .audit(
                &scope,
                actor,
                "card_regular_removed",
                &via.mark(json!({"target":user})),
            )
            .await?;
        Ok(true)
    }
    /// 內建底圖庫 (10-19): a layout's background for the whole group — 0 the
    /// built-in default (the stored one removed), 1.. that layout's preset —
    /// on record. The preset applied; `None` for the default.
    pub(crate) async fn apply_preset(
        &self,
        chat: i64,
        actor: i64,
        style: &str,
        index: usize,
        at: i64,
        via: Via,
    ) -> Result<Option<&'static card::Preset>> {
        ensure!(STYLES.contains(&style), "版式無效。");
        let scope = self.scope(chat);
        let presets = card::presets(Style::parse(style));
        ensure!(index <= presets.len(), "按鈕資料無效。");
        let (preset, key) = if index == 0 {
            remove_art(&self.db, &scope, style, "background").await?;
            (None, "default")
        } else {
            let preset = presets[index - 1];
            put_preset(&self.db, &scope, style, preset, at).await?;
            (Some(preset), preset.key)
        };
        self.db
            .audit(
                &scope,
                actor,
                "card_art_preset",
                &via.mark(json!({"style":style,"preset":key})),
            )
            .await?;
        Ok(preset)
    }
    /// A layout's background or overlay for the group from an image's bytes
    /// (see [`put_art`]), on record.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn store_artwork(
        &self,
        chat: i64,
        actor: i64,
        style: &str,
        kind: &str,
        bytes: &[u8],
        at: i64,
        via: Via,
    ) -> Result<()> {
        let scope = self.scope(chat);
        let stored = put_art(&self.db, &scope, style, kind, bytes, at).await?;
        // 1.1 補六十: a background joins the shared gallery as stored.
        let gallery = if kind == "background" {
            Some(keep_upload(&self.db, &scope, style, &stored, actor, at).await?)
        } else {
            None
        };
        self.db
            .audit(
                &scope,
                actor,
                "card_asset",
                &via.mark(json!({"style":style,"kind":kind,"bytes":bytes.len(),"gallery":gallery})),
            )
            .await
    }
    /// A shared gallery upload (1.1 補六十) as this group's background for a
    /// layout — its bytes copied, so the group keeps it if the gallery lets
    /// it go — on record as a gallery pick. Its name.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn apply_upload(
        &self,
        chat: i64,
        actor: i64,
        style: &str,
        id: &str,
        language: &str,
        at: i64,
        via: Via,
    ) -> Result<String> {
        ensure!(STYLES.contains(&style), "版式無效。");
        ensure!(is_upload_id(id), "按鈕資料無效。");
        let scope = self.scope(chat);
        let (uploads, (_, timezone)) = tokio::try_join!(
            gallery_uploads(&self.db, &self.tenant, style),
            self.db.preferences(&self.tenant, actor),
        )?;
        let (Some(upload), Some(bytes)) = (
            uploads.iter().find(|u| u.id == id),
            gallery_upload(&self.db, &self.tenant, style, id).await?,
        ) else {
            bail!("這張圖已不在底圖庫（可能被刪除，或被較新的上傳擠掉了）。");
        };
        store_art(
            &self.db,
            &scope,
            style,
            "background",
            &STANDARD.encode(&bytes),
            at,
        )
        .await?;
        self.db
            .audit(
                &scope,
                actor,
                "card_art_preset",
                &via.mark(json!({"style":style,"preset":format!("upload:{id}")})),
            )
            .await?;
        Ok(Self::upload_name(language, &timezone, upload, true))
    }
    /// Take a shared upload out of the gallery: its uploader's, or any for
    /// the bot's owners. Whether it was there; groups using it keep it.
    pub(crate) async fn remove_gallery_upload(
        &self,
        chat: i64,
        actor: i64,
        style: &str,
        id: &str,
        via: Via,
    ) -> Result<bool> {
        ensure!(STYLES.contains(&style), "版式無效。");
        ensure!(is_upload_id(id), "按鈕資料無效。");
        let uploads = gallery_uploads(&self.db, &self.tenant, style).await?;
        let Some(upload) = uploads.iter().find(|u| u.id == id) else {
            return Ok(false);
        };
        if upload.uploaded_by != actor
            && !super::standing::is_owner(&self.db, &self.tenant, actor).await?
        {
            bail!("只有上傳這張圖的人或業主能把它從底圖庫刪除。");
        }
        let removed = remove_upload(&self.db, &self.tenant, style, id).await?;
        if removed {
            self.db
                .audit(
                    &self.scope(chat),
                    actor,
                    "card_gallery_removed",
                    &via.mark(json!({"style":style,"id":id,"uploaded_by":upload.uploaded_by})),
                )
                .await?;
        }
        Ok(removed)
    }
}
impl Engine {
    /// 名片呼叫名單 (1.1): who may call cards up (see [`calls_cards`]).
    async fn trigger_menu(&self, chat: i64, destination: i64, language: &str) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let card: CardSettings = self.db.settings(&self.scope(chat), "card").await?;
        let mut names = vec![];
        for user in &card.trigger_users {
            let body: Option<String> = sqlx::query_scalar(
                &self
                    .db
                    .sql("SELECT body FROM users WHERE tenant=? AND user_id=?"),
            )
            .bind(&self.tenant)
            .bind(user)
            .fetch_optional(&self.db.pool)
            .await?;
            let known: Option<User> = body.and_then(|b| serde_json::from_str(&b).ok());
            names.push(match known {
                Some(u) if !u.username.is_empty() => {
                    format!("{} @{}", display_name(&u), u.username)
                }
                Some(u) => display_name(&u),
                None => user.to_string(),
            });
        }
        let mut text = format!(
            "{} <b>{}</b>\n\n{}\n\n{} ({}/{MAX_TRIGGER_USERS}):",
            emoji::text("members"),
            tr("名片呼叫名單", "名片呼叫名单", "Card callers"),
            tr(
                "只有名單裡的人 @ 別人，才會出被 @ 那個人的名片；其他人 @ 人，機器人不理（管理員也要在名單裡）。能操作機器人的人（業主、授權名單）一律可以，名單是空的時候只有他們能叫出名片。",
                "只有名单里的人 @ 别人，才会出被 @ 那个人的名片；其他人 @ 人，机器人不理（管理员也要在名单里）。能操作机器人的人（业主、授权名单）一律可以，名单是空的时候只有他们能叫出名片。",
                "Only the people on this list get the card of whoever they @mention; anyone else's @mentions are left alone (administrators too need to be listed). Whoever operates the bot (its owners, the authorized list) always may, and with nobody listed only they call cards up.",
            ),
            tr("名單", "名单", "List"),
            card.trigger_users.len()
        );
        if names.is_empty() {
            text.push_str(&format!(
                "\n{}",
                tr(
                    "（空：只有能操作機器人的人能叫）",
                    "（空：只有能操作机器人的人能叫）",
                    "(empty: whoever operates the bot only)"
                )
            ));
        }
        for (user, name) in card.trigger_users.iter().zip(&names) {
            text.push_str(&format!(
                "\n• {} <code>{user}</code>",
                lang::escape_html(name)
            ));
        }
        let mut rows: Vec<Vec<Value>> = card
            .trigger_users
            .iter()
            .zip(&names)
            .map(|(user, name)| {
                ui::button(
                    format!("❌ {}", ui::short(name, 20)),
                    format!("cardu:{chat}:rm:{user}"),
                )
            })
            .collect::<Vec<_>>()
            .chunks(2)
            .map(|pair| pair.to_vec())
            .collect();
        rows.push(vec![emoji::button(
            "add",
            tr("新增", "新增", "Add"),
            format!("cardu:{chat}:add"),
        )]);
        rows.push(vec![ui::button(
            format!("« {}", ui::text(language, "back")),
            format!("m:{chat}:card"),
        )]);
        // 控制權限 (10-08) lists this page too: a way back there.
        rows.push(vec![emoji::button(
            "permissions",
            ui::text(language, "permissions"),
            format!("perm:{chat}"),
        )]);
        Ok(ui::menu(destination, text, rows))
    }
}
/// Settings-side guard used by `change_setting`.
/// Switching cards on: the bot must be an administrator there. Whoever may
/// operate the bot acts with its rights, whatever their own (1.1).
pub async fn check_enable(engine: &Engine, scope: &Scope) -> Result<()> {
    permission::require_bot(
        engine.api.as_ref(),
        scope.chat,
        engine.bot_id,
        permission::Permission::Manage,
    )
    .await
}
