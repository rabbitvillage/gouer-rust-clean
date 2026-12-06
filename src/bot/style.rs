//! One color for every button (10-16, 客製-20261016-1911): each inline button
//! the bot sends carries Telegram's `style` field, green ("success") unless
//! `GOUER_BUTTON_STYLE` names another. Telegram offers three colors and picks
//! the exact shade for the viewer's theme; clients that predate the field
//! show the plain button. Applied where requests leave for the platform
//! (`api::Telegram`), so menus, notices, custom buttons and clones all get it.
//!
//! 逐顆按鈕顏色 (10-20, 1.1 補五十三): the owners pick a color for any one
//! button on the web dashboard (`crate::dashboard`). A button is known by what
//! it does (`key`: its callback with the numbers taken out, or where its link
//! leads), so the same button has the same color in every group and on every
//! page. The choices are kept per bot (`button_styles`) and come before the
//! deployment's color; a color an administrator wrote into a custom button
//! (`紅-標題 - 網址`) still comes first.
use crate::db::Database;
use anyhow::Result;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, RwLock};

/// The deployment's color: green unless GOUER_BUTTON_STYLE is "primary"
/// (blue), "danger" (red) or "off" (the app's own look, as before 10-16).
pub fn configured() -> Option<&'static str> {
    named(std::env::var("GOUER_BUTTON_STYLE").ok().as_deref())
}
pub fn named(value: Option<&str>) -> Option<&'static str> {
    match value.map(str::trim) {
        Some("off" | "0" | "false" | "none") => None,
        Some("primary" | "blue") => Some("primary"),
        Some("danger" | "red") => Some("danger"),
        _ => Some("success"),
    }
}

/// What the owners chose for one button: one of Telegram's three colors, or
/// none at all (the app's own look) where the deployment's color would go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Color(&'static str),
    Plain,
}
impl Choice {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "success" | "green" => Some(Self::Color("success")),
            "primary" | "blue" => Some(Self::Color("primary")),
            "danger" | "red" => Some(Self::Color("danger")),
            "none" | "plain" => Some(Self::Plain),
            _ => None,
        }
    }
    /// As kept in `button_styles.style`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Color(color) => color,
            Self::Plain => "none",
        }
    }
}

type Chosen = Arc<HashMap<String, Choice>>;
/// Each bot's choices (by bot id: `api::Telegram` knows its bot, not its
/// tenant), read from the database at start and after every change.
static CHOSEN: LazyLock<RwLock<HashMap<i64, Chosen>>> = LazyLock::new(Default::default);

/// The owners' choices for `bot`, if it has any.
pub fn chosen(bot: i64) -> Option<Chosen> {
    CHOSEN
        .read()
        .ok()?
        .get(&bot)
        .filter(|chosen| !chosen.is_empty())
        .cloned()
}
pub fn set_chosen(bot: i64, choices: HashMap<String, Choice>) {
    if let Ok(mut all) = CHOSEN.write() {
        all.insert(bot, Arc::new(choices));
    }
}

/// A button the bot gave no color on purpose (an owners' 無色 for one
/// group of the list, 10-26): taken out where requests leave, and the
/// deployment's color not given instead.
pub const PLAIN: &str = "none";
/// 群組清單逐群顏色 (10-26, the user: the groups listed under 設置群組 were
/// all green and should take colors, set on the web): one group's button
/// on the list, kept as `dir:<chat>`, and the whole list's color for the
/// groups that have none of their own.
pub fn directory_key(chat: i64) -> String {
    format!("dir:{chat}")
}
pub const DIR_GROUPS: &str = "dir:groups";
pub const DIR_CHANNELS: &str = "dir:channels";
/// The color `chat`'s button on the list takes: its own, else the list's;
/// `PLAIN` for none; `None` when the owners chose neither (the deployment's
/// color, as any button).
pub fn directory_style(bot: i64, chat: i64, channel: bool) -> Option<&'static str> {
    let chosen = chosen(bot)?;
    let choice = chosen
        .get(&directory_key(chat))
        .or_else(|| chosen.get(if channel { DIR_CHANNELS } else { DIR_GROUPS }))?;
    Some(match choice {
        Choice::Color(color) => color,
        Choice::Plain => PLAIN,
    })
}

/// Marks a request painted already (按鈕顏色預覽, 10-26): its buttons leave
/// as they are, the ones left without a color included. Taken out before
/// the request leaves.
pub const PAINTED: &str = "gouer_painted";

/// Paint a request leaving for `bot`: its owners' choices, then the
/// deployment's color.
pub fn paint_for(bot: i64, body: &mut Value) {
    if body
        .as_object_mut()
        .and_then(|fields| fields.remove(PAINTED))
        .is_some()
    {
        return;
    }
    let chosen = chosen(bot);
    let default = configured();
    if default.is_none() && chosen.is_none() {
        paint_with(body, None, None);
        return;
    }
    paint_with(body, default, chosen.as_deref());
}
/// Give every inline button in a request `style` unless it has one already:
/// a color an administrator chose for a custom button (`紅-標題 - 網址`)
/// stays. Covers the message's keyboard and each inline query result's.
pub fn paint(body: &mut Value, style: &str) {
    paint_with(body, Some(style), None);
}
/// `paint`, with the owners' choices before `default` (none: buttons nobody
/// chose for stay as they are).
pub fn paint_with(
    body: &mut Value,
    default: Option<&str>,
    chosen: Option<&HashMap<String, Choice>>,
) {
    if let Some(markup) = body.get_mut("reply_markup") {
        paint_markup(markup, default, chosen);
    }
    if let Some(results) = body.get_mut("results").and_then(Value::as_array_mut) {
        for result in results {
            if let Some(markup) = result.get_mut("reply_markup") {
                paint_markup(markup, default, chosen);
            }
        }
    }
}
fn paint_markup(
    markup: &mut Value,
    default: Option<&str>,
    chosen: Option<&HashMap<String, Choice>>,
) {
    let Some(rows) = markup
        .get_mut("inline_keyboard")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for button in rows
        .iter_mut()
        .filter_map(Value::as_array_mut)
        .flatten()
        .filter_map(Value::as_object_mut)
    {
        // Given no color on purpose: none is sent, and none is added.
        if button.get("style").and_then(Value::as_str) == Some(PLAIN) {
            button.remove("style");
            continue;
        }
        if button.contains_key("style") {
            continue;
        }
        let choice = chosen.and_then(|chosen| key_of(button).and_then(|key| chosen.get(&key)));
        let color = match choice {
            Some(Choice::Color(color)) => Some(*color),
            Some(Choice::Plain) => None,
            None => default,
        };
        if let Some(color) = color {
            button.insert("style".into(), Value::from(color));
        }
    }
}

/// The inline buttons of a request (or of a message Telegram sent back):
/// how many there are, and how many carry a color.
pub fn count(body: &Value) -> (usize, usize) {
    let buttons: Vec<&Value> = body["reply_markup"]["inline_keyboard"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_array)
        .flatten()
        .collect();
    let colored = buttons
        .iter()
        .filter(|button| button.get("style").and_then(Value::as_str).is_some())
        .count();
    (buttons.len(), colored)
}

/// The longest key kept.
pub const KEY_MAX: usize = 160;

/// What a button does, the same wherever it is shown: `cb:` and its callback
/// with every part that is not a plain word (a group, a member, a page, a
/// revision) as `#`; `start:` and the opening word of a link into this bot's
/// private chat; `url:` and where any other link leads, numbered parts as
/// `#`. `None` for a button that does none of these.
pub fn key(button: &Value) -> Option<String> {
    key_of(button.as_object()?)
}
pub fn key_of(button: &Map<String, Value>) -> Option<String> {
    let key = if let Some(data) = button.get("callback_data").and_then(Value::as_str) {
        format!("cb:{}", callback_key(data))
    } else if let Some(url) = button.get("url").and_then(Value::as_str) {
        url_key(url)
    } else if let Some(url) = button
        .get("web_app")
        .and_then(|w| w.get("url"))
        .and_then(Value::as_str)
    {
        format!("webapp:{}", host_of(url))
    } else if let Some(url) = button
        .get("login_url")
        .and_then(|w| w.get("url"))
        .and_then(Value::as_str)
    {
        format!("login:{}", host_of(url))
    } else if button.contains_key("copy_text") {
        "copy".into()
    } else if [
        "switch_inline_query",
        "switch_inline_query_current_chat",
        "switch_inline_query_chosen_chat",
    ]
    .iter()
    .any(|k| button.contains_key(*k))
    {
        "inline".into()
    } else {
        return None;
    };
    Some(clip(key))
}
/// A plain word: letters and underscores, as the callbacks' action names are.
fn word(part: &str) -> bool {
    !part.is_empty()
        && part.len() <= 32
        && part.bytes().all(|b| b.is_ascii_alphabetic() || b == b'_')
}
/// Printable ASCII only, so a key is safe to keep and to show.
fn safe(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "_-.:/#?=+".contains(c) {
                c
            } else {
                '#'
            }
        })
        .collect()
}
fn callback_key(data: &str) -> String {
    let mut parts = data.split(':');
    let mut key = safe(parts.next().unwrap_or(""));
    for part in parts {
        key.push(':');
        if part.is_empty() || word(part) {
            key.push_str(part);
        } else {
            key.push('#');
        }
    }
    key
}
fn host_of(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .map(|h| safe(&h))
        .unwrap_or_default()
}
/// The opening word of a start link's payload (`points_-100…` → `points_`).
fn payload_key(payload: &str) -> String {
    match payload.split_once('_') {
        Some((head, _)) if word(head) => format!("{head}_"),
        None if word(payload) => payload.into(),
        _ => "#".into(),
    }
}
fn url_key(url: &str) -> String {
    let Ok(parsed) = url::Url::parse(url) else {
        return "url:".into();
    };
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let path: String = parsed
        .path_segments()
        .map(|segments| {
            segments
                .filter(|s| !s.is_empty())
                .map(|s| {
                    if s.bytes().any(|b| b.is_ascii_digit()) || s.starts_with('+') {
                        "/#".to_owned()
                    } else {
                        format!("/{}", safe(s))
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    if matches!(host.as_str(), "t.me" | "telegram.me") {
        let pairs: HashMap<String, String> = parsed.query_pairs().into_owned().collect();
        if let Some(start) = pairs.get("start") {
            return format!("start:{}", payload_key(start));
        }
        for name in ["startgroup", "startchannel", "startapp", "admin"] {
            if pairs.contains_key(name) {
                return format!("url:{host}{path}?{name}");
            }
        }
    }
    format!("url:{}{path}", safe(&host))
}
fn clip(mut key: String) -> String {
    if key.len() > KEY_MAX {
        let mut end = KEY_MAX;
        while !key.is_char_boundary(end) {
            end -= 1;
        }
        key.truncate(end);
    }
    key
}

/// One choice as kept: the button, its color, the words it showed when the
/// choice was made, who made it and when.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Kept {
    pub key: String,
    pub style: String,
    pub label: String,
    pub updated_by: i64,
    pub updated_at: i64,
}
/// The choices of `tenant`'s bot, newest first.
pub async fn list(db: &Database, tenant: &str) -> Result<Vec<Kept>> {
    let rows: Vec<(String, String, String, i64, i64)> = sqlx::query_as(&db.sql(
        "SELECT button_key,style,label,updated_by,updated_at FROM button_styles WHERE tenant=? ORDER BY updated_at DESC,button_key",
    ))
    .bind(tenant)
    .fetch_all(&db.pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(key, style, label, updated_by, updated_at)| Kept {
            key,
            style,
            label,
            updated_by,
            updated_at,
        })
        .collect())
}
/// Read `tenant`'s choices into `bot`'s painting; how many there are. A row
/// whose color is not one of Telegram's is left out.
pub async fn load(db: &Database, tenant: &str, bot: i64) -> Result<usize> {
    let choices: HashMap<String, Choice> = list(db, tenant)
        .await?
        .into_iter()
        .filter_map(|kept| Some((kept.key, Choice::parse(&kept.style)?)))
        .collect();
    let count = choices.len();
    set_chosen(bot, choices);
    Ok(count)
}
/// Keep (or, with `None`, forget: the deployment's color again) the choice
/// for one button, and paint with it from the next request on.
#[allow(clippy::too_many_arguments)]
pub async fn choose(
    db: &Database,
    tenant: &str,
    bot: i64,
    key: &str,
    choice: Option<Choice>,
    label: &str,
    actor: i64,
    at: i64,
) -> Result<()> {
    anyhow::ensure!(
        !key.is_empty() && key.len() <= KEY_MAX && key == safe(key),
        "按鈕代號無效。"
    );
    let label = clip(label.chars().take(64).collect());
    match choice {
        Some(choice) => {
            let mut tx = db.pool.begin().await?;
            sqlx::query(&db.sql("DELETE FROM button_styles WHERE tenant=? AND button_key=?"))
                .bind(tenant)
                .bind(key)
                .execute(&mut *tx)
                .await?;
            sqlx::query(&db.sql("INSERT INTO button_styles (tenant,button_key,style,label,updated_by,updated_at) VALUES (?,?,?,?,?,?)"))
                .bind(tenant)
                .bind(key)
                .bind(choice.name())
                .bind(&label)
                .bind(actor)
                .bind(at)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
        None => {
            sqlx::query(&db.sql("DELETE FROM button_styles WHERE tenant=? AND button_key=?"))
                .bind(tenant)
                .bind(key)
                .execute(&db.pool)
                .await?;
        }
    }
    load(db, tenant, bot).await?;
    Ok(())
}
/// Forget every choice for `tenant`'s bot; how many there were.
pub async fn reset(db: &Database, tenant: &str, bot: i64) -> Result<u64> {
    let gone = sqlx::query(&db.sql("DELETE FROM button_styles WHERE tenant=?"))
        .bind(tenant)
        .execute(&db.pool)
        .await?
        .rows_affected();
    load(db, tenant, bot).await?;
    Ok(gone)
}
