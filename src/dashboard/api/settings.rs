//! 通用設定頁 (網頁後台原生改版, 10-21): any module of `bot::settings` on the
//! page. Reading gives the module's fields (their kind, range, choices and
//! words in the reader's language, from the same `ui.json` as Telegram), its
//! value as stored, and its media; writing one field becomes the message the
//! person would have sent the bot for it (`api::web_message`) and goes
//! through `Engine::set_setting_from_web`, the bot's own change.
//!
//! A field's value on the page (設計 §4.3): Bool `true`/`false`; Choice its
//! key; Integer a number (a time in seconds), a time of day `"HH:MM"`; Text
//! a string (`null` clears a field that may be empty); Lines a list of
//! strings; ContentText `{text, entities}`; Media `{upload: token}` (`null`
//! removes it); Content `{text, entities, upload?}` (`media: null` removes
//! its media; without either it keeps the one it has); Buttons `[[{text,
//! url, style?}]]`.
use super::{Viewer, WebInput, failure, refusal, refuse, web_message};
use crate::{
    bot::{
        editor, lang,
        settings::{self, Field, Input, Module},
        ui, web,
    },
    dashboard::{ACTION_TIMEOUT, Site, TEXT_MAX, clean_entities, media},
    db::now,
    model::Scope,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::sync::Arc;

/// How the page shows a field.
pub fn kind_of(module: &str, field: &Field) -> &'static str {
    match field.input {
        Input::Bool => "bool",
        // 自動刪除's media kinds: one kind flipped at a time, each shown as
        // on or off (`effective.media_kinds`).
        Input::Choice(_) if (module, field.key) == ("delete", "media_toggle") => "kinds",
        Input::Choice(_) => "choice",
        Input::Integer(..)
            if settings::CLOCK_FIELDS
                .iter()
                .any(|(k, f, _)| *k == module && *f == field.key) =>
        {
            "clock"
        }
        Input::Integer(..) if settings::DURATION_FIELDS.contains(&(module, field.key)) => {
            "duration"
        }
        Input::Integer(..) => "integer",
        Input::Text if field.key == "timezone" => "timezone",
        Input::Text => "text",
        Input::Lines => "lines",
        Input::Content => "content",
        Input::ContentText => "content_text",
        Input::Media => "media",
        Input::Buttons => "buttons",
    }
}
/// The module's name as Telegram shows it.
pub fn title(language: &str, module: &Module) -> String {
    let name = ui::module_name(language, module.key);
    if name == "…" {
        lang::localize(language, module.label)
    } else {
        name
    }
}
/// A field's name as Telegram shows it.
pub fn label(language: &str, module: &str, field: &Field) -> String {
    let name = ui::field_name(language, module, field.key);
    if name == "…" {
        lang::localize(language, field.label)
    } else {
        name
    }
}
/// A choice's words as Telegram shows them.
pub fn choice_label(language: &str, value: &str) -> String {
    let words = ui::text(language, &format!("choice.{value}"));
    if words != "…" {
        return words;
    }
    let traditional = settings::choice_label(value);
    if traditional == value || language == "en" {
        value.to_owned()
    } else {
        lang::localize(language, traditional)
    }
}
/// The module's fields as the page draws them.
pub fn schema(language: &str, module: &Module) -> Vec<Value> {
    module
        .fields
        .iter()
        .map(|field| {
            let kind = kind_of(module.key, field);
            let mut entry = json!({
                "key": field.key,
                "label": label(language, module.key, field),
                "kind": kind,
                "clearable": settings::CLEARABLE_FIELDS.contains(&(module.key, field.key)),
                "help": web::field_help(language, module.key, field.key),
            });
            match field.input {
                Input::Choice(choices) => {
                    entry["options"] = choices
                        .iter()
                        .map(
                            |value| json!({"value": value, "label": choice_label(language, value)}),
                        )
                        .collect();
                }
                Input::Integer(min, max) if kind != "clock" => {
                    entry["min"] = if min == i64::MIN {
                        Value::Null
                    } else {
                        json!(min)
                    };
                    entry["max"] = json!(max);
                }
                _ => {}
            }
            entry
        })
        .collect()
}
/// Where a field's media is kept in the module's value: a content of its
/// own, or (歡迎's text and media, set apart) the welcome's content.
fn content_of<'a>(module: &str, field: &Field, value: &'a Value) -> Option<&'a Value> {
    match field.input {
        Input::Content => Some(&value[field.key]),
        Input::Media | Input::ContentText if module == "welcome" => Some(&value["content"]),
        _ => None,
    }
}
/// The media the module's fields hold, each with where the page fetches it.
fn media_of(chat: i64, module: &Module, value: &Value) -> Value {
    let mut found = Map::new();
    for field in &module.fields {
        if !matches!(field.input, Input::Media | Input::Content) {
            continue;
        }
        let Some(content) = content_of(module.key, field, value) else {
            continue;
        };
        if let (Some(kind), Some(_)) = (
            content["media_kind"].as_str(),
            content["file_id"].as_str().filter(|f| !f.is_empty()),
        ) {
            found.insert(
                field.key.to_owned(),
                json!({"kind": kind, "url": format!("/api/g/{chat}/s/{}/media/{}", module.key, field.key)}),
            );
        }
    }
    Value::Object(found)
}
/// The media a content holds, as Telegram describes a file in a message.
fn stored_media(content: &Value) -> Option<(String, Value)> {
    let kind = content["media_kind"].as_str()?;
    let id = content["file_id"].as_str().filter(|id| !id.is_empty())?;
    let mut file = json!({"file_id": id, "file_unique_id": id});
    if let Some(mime) = content["animation_mime"].as_str().filter(|m| !m.is_empty()) {
        file["mime_type"] = json!(mime);
    }
    Some((
        kind.to_owned(),
        if kind == "photo" { json!([file]) } else { file },
    ))
}

/// A module's fields, its value as stored and its media.
async fn read(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, module)): Path<(i64, String)>,
) -> Response {
    let viewer = match site.viewer(&headers, false, "settings", 5.0, 30.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let Ok(module) = settings::module(&module) else {
        return refusal(&viewer.language, "missing");
    };
    let scope = match site.group_view(&viewer, chat).await {
        Ok(scope) => scope,
        Err(response) => return response,
    };
    let value = match settings::current(&site.engine.db, &scope, module.key).await {
        Ok(value) => value,
        Err(error) => return failure(&error, &viewer.language, "settings"),
    };
    let status = site
        .engine
        .setting_status(&scope, module.key, &value, &viewer.language, now())
        .await;
    Json(json!({
        "module": module.key,
        "title": title(&viewer.language, &module),
        "fields": schema(&viewer.language, &module),
        "media": media_of(chat, &module, &value),
        "effective": settings::effective(module.key, &value),
        "status": status,
        "value": value,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct Change {
    field: String,
    #[serde(default)]
    value: Value,
    /// The click's own id (`web:<uuid>`), the same when it is sent again.
    #[serde(default)]
    request: String,
}
/// One field changed, as the bot changes it; the module as stored now.
async fn write(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, module)): Path<(i64, String)>,
    Json(change): Json<Change>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "setting", 4.0, 20.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let Ok(module) = settings::module(&module) else {
        return refusal(&viewer.language, "missing");
    };
    let Some(field) = module.fields.iter().find(|f| f.key == change.field) else {
        return refusal(&viewer.language, "missing");
    };
    if change.request.len() > 80 {
        return refusal(&viewer.language, "invalid");
    }
    let scope = match site.group_view(&viewer, chat).await {
        Ok(scope) => scope,
        Err(response) => return response,
    };
    // 自動刪除's media kinds: the kind and whether it is to be covered, so
    // a click sent again does not flip it back.
    let kind = (module.key, field.key) == ("delete", "media_toggle");
    let wanted = match &change.value {
        Value::Object(object) if kind => match (
            object.get("kind").and_then(Value::as_str),
            object.get("on").and_then(Value::as_bool),
        ) {
            (Some(name), Some(on)) => Some((name.to_owned(), on)),
            _ => return wrong_form(&viewer.language),
        },
        _ => None,
    };
    let sent = match &wanted {
        Some((name, _)) => Value::String(name.clone()),
        None => change.value.clone(),
    };
    let input = match input_of(&site, &viewer, &scope, module.key, field, &sent).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let person = site.person(viewer.user).await;
    let message = match web_message(&person, input) {
        Ok(message) => message,
        Err(error) => return failure(&error, &viewer.language, "setting message"),
    };
    let engine = &site.engine;
    let changed = tokio::time::timeout(ACTION_TIMEOUT, async {
        match &wanted {
            Some((name, on)) => {
                if !crate::content::message::MEDIA_KINDS.contains(&name.as_str()) {
                    anyhow::bail!("無效的選項。");
                }
                engine
                    .set_media_kind_from_web(&scope, name, *on, &message, viewer.user)
                    .await
            }
            None => {
                engine
                    .set_setting_from_web(&scope, module.key, field.key, &message, viewer.user)
                    .await
            }
        }
    })
    .await;
    match changed {
        Ok(Ok(value)) => {
            tracing::info!(user = viewer.user, chat, module = module.key, field = field.key, request = %change.request, "dashboard setting changed");
            Json(json!({
                "ok": true,
                "effective": settings::effective(module.key, &value),
                "value": value,
            }))
            .into_response()
        }
        Ok(Err(error)) => failure(&error, &viewer.language, "setting"),
        Err(_) => {
            tracing::error!(
                user = viewer.user,
                chat,
                module = module.key,
                field = field.key,
                "dashboard setting timed out"
            );
            refusal(&viewer.language, "upstream")
        }
    }
}
/// The file a module's field holds, fetched from Telegram for whoever may
/// open the group's pages; nothing else is fetched (no file by its id).
async fn media_file(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, module, field)): Path<(i64, String, String)>,
) -> Response {
    let viewer = match site.viewer(&headers, false, "file", 10.0, 40.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let Ok(module) = settings::module(&module) else {
        return refusal(&viewer.language, "missing");
    };
    let scope = match site.group_view(&viewer, chat).await {
        Ok(scope) => scope,
        Err(response) => return response,
    };
    let Some(field) = module.fields.iter().find(|f| f.key == field) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(value) = settings::current(&site.engine.db, &scope, module.key).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(id) = content_of(module.key, field, &value)
        .and_then(|c| c["file_id"].as_str())
        .filter(|id| !id.is_empty())
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match site.engine.api.download(id, media::DOWNLOAD_MAX).await {
        Ok(bytes) => media::serve(&bytes, "file"),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// The page's words for a value that is not of its field's form.
fn wrong_form(language: &str) -> Response {
    refuse(
        "invalid",
        lang::choose(
            language,
            "這個欄位收到的值格式不對，請重新整理頁面再試。",
            "这个字段收到的值格式不对，请刷新页面再试。",
            "This field got a value of the wrong form; reload the page and try again.",
        ),
    )
}
/// Telegram's limit on a message, in the bot's words.
fn too_long(language: &str) -> Response {
    let error = anyhow::anyhow!("訊息長度超出平台限制。");
    refuse(
        "invalid",
        editor::error_text(&error, language).unwrap_or_else(|| error.to_string()),
    )
}
fn expired_upload(language: &str) -> Response {
    refuse(
        "invalid",
        lang::choose(
            language,
            "上傳的檔案已經過期，請重新上傳。",
            "上传的文件已经过期，请重新上传。",
            "The uploaded file has expired; upload it again.",
        ),
    )
}
fn units(text: &str) -> usize {
    text.encode_utf16().count()
}
/// What a form's value for `field` is as the person's message (設計 §4.3).
async fn input_of(
    site: &Site,
    viewer: &Viewer,
    scope: &Scope,
    module: &str,
    field: &Field,
    value: &Value,
) -> Result<WebInput, Response> {
    let language = viewer.language.as_str();
    let bad = || wrong_form(language);
    Ok(match field.input {
        Input::Bool => WebInput::text(match value.as_bool() {
            Some(true) => "true",
            Some(false) => "false",
            None => return Err(bad()),
        }),
        Input::Choice(_) => WebInput::text(value.as_str().ok_or_else(bad)?),
        Input::Integer(..) => match value {
            Value::Number(n) => WebInput::text(n.as_i64().ok_or_else(bad)?.to_string()),
            Value::String(text) if text.chars().count() <= 32 => WebInput::text(text.trim()),
            _ => return Err(bad()),
        },
        Input::Text => match value {
            Value::String(text) if units(text) > TEXT_MAX => return Err(too_long(language)),
            Value::String(text)
                if text.trim().is_empty()
                    && settings::CLEARABLE_FIELDS.contains(&(module, field.key)) =>
            {
                WebInput::text("-")
            }
            Value::String(text) => WebInput::text(text.as_str()),
            Value::Null if settings::CLEARABLE_FIELDS.contains(&(module, field.key)) => {
                WebInput::text("-")
            }
            _ => return Err(bad()),
        },
        Input::Lines => {
            let lines: Vec<String> = match value {
                Value::Null => vec![],
                Value::String(text) => text.lines().map(str::to_owned).collect(),
                Value::Array(items) => items
                    .iter()
                    .map(|item| match item {
                        Value::String(line) => Ok(line.replace(['\n', '\r'], " ")),
                        Value::Number(n) => Ok(n.to_string()),
                        _ => Err(()),
                    })
                    .collect::<Result<_, _>>()
                    .map_err(|_| bad())?,
                _ => return Err(bad()),
            };
            let text = lines
                .iter()
                .map(|l| l.trim())
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            if units(&text) > TEXT_MAX {
                return Err(too_long(language));
            }
            WebInput::text(if text.is_empty() { "-".into() } else { text })
        }
        Input::ContentText => {
            let (text, entities) = match value {
                Value::Null => (String::new(), vec![]),
                Value::String(text) => (text.clone(), vec![]),
                Value::Object(object) => (
                    object
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    object
                        .get("entities")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default(),
                ),
                _ => return Err(bad()),
            };
            if units(&text) > TEXT_MAX {
                return Err(too_long(language));
            }
            if text.trim().is_empty() {
                WebInput::text("-")
            } else {
                let entities = clean_entities(&text, &entities);
                WebInput {
                    text,
                    entities,
                    media: None,
                }
            }
        }
        Input::Media => match value {
            Value::Null => WebInput::text("-"),
            Value::Object(object) => match object.get("upload").and_then(Value::as_str) {
                Some(token) => WebInput {
                    media: Some(
                        site.upload_of(viewer.user, token, now())
                            .ok_or_else(|| expired_upload(language))?,
                    ),
                    ..WebInput::default()
                },
                None if object.get("media").is_some_and(Value::is_null) => WebInput::text("-"),
                None => return Err(bad()),
            },
            _ => return Err(bad()),
        },
        Input::Content => {
            let Value::Object(object) = value else {
                return Err(bad());
            };
            let text = object
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if units(&text) > TEXT_MAX {
                return Err(too_long(language));
            }
            let entities = clean_entities(
                &text,
                object
                    .get("entities")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]),
            );
            let media = match object.get("upload").and_then(Value::as_str) {
                Some(token) => Some(
                    site.upload_of(viewer.user, token, now())
                        .ok_or_else(|| expired_upload(language))?,
                ),
                None if object.get("media").is_some_and(Value::is_null) => None,
                // Only the words changed: the media it has stays.
                None => settings::current(&site.engine.db, scope, module)
                    .await
                    .ok()
                    .and_then(|current| stored_media(&current[field.key])),
            };
            WebInput {
                text,
                entities,
                media,
            }
        }
        Input::Buttons => match value {
            Value::Null => WebInput::text("-"),
            Value::Array(rows) => {
                let text = buttons_text(rows).ok_or_else(bad)?;
                // No button at all: none, as `-` says in Telegram.
                WebInput::text(if text.is_empty() { "-".into() } else { text })
            }
            _ => return Err(bad()),
        },
    })
}
/// Buttons as typed in Telegram (`parse_buttons_message`): a row a line,
/// `words - https://…` each, `|` between them (`&&` when a button's words
/// hold a `|`), `red`/`green`/`blue`/`plain` before the words for a color and a
/// custom emoji's id before them for its icon (so a save from the page
/// keeps both); empty for no button. `None` for buttons that cannot be said
/// so.
pub fn buttons_text(rows: &[Value]) -> Option<String> {
    let mut lines = vec![];
    for row in rows {
        let buttons = row.as_array()?;
        let mut entries = vec![];
        let mut split = " | ";
        for button in buttons {
            let words = button["text"].as_str()?.trim();
            let url = button["url"].as_str()?.trim();
            if words.is_empty()
                || ["://", "&&", "\n", "\r"].iter().any(|s| words.contains(s))
                || url.contains(|c: char| c.is_whitespace() || c == '|')
            {
                return None;
            }
            if words.contains('|') {
                split = " && ";
            }
            let color = match button["style"].as_str() {
                Some("danger") => "red - ",
                Some("success") => "green - ",
                Some("primary") => "blue - ",
                Some(crate::bot::style::PLAIN) => "plain - ",
                _ => "",
            };
            // A custom emoji before the words (its id, as typed in Telegram).
            let icon = match button["icon_custom_emoji_id"].as_str() {
                None | Some("") => String::new(),
                Some(id) if id.len() >= 5 && id.bytes().all(|b| b.is_ascii_digit()) => {
                    format!("{id} - ")
                }
                Some(_) => return None,
            };
            entries.push(format!("{color}{icon}{words} - {url}"));
        }
        if !entries.is_empty() {
            lines.push(entries.join(split));
        }
    }
    Some(lines.join("\n"))
}

/// 重新查驗群組權限 (夜間禁言 and 關鍵字開關群's pages, as Telegram's
/// 「↻」): the bot's own check of the group's state; its answer in the
/// reader's words.
async fn check(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, module)): Path<(i64, String)>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "group check", 0.5, 4.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if !matches!(module.as_str(), "night" | "toggle") {
        return refusal(&viewer.language, "missing");
    }
    let scope = match site.group_view(&viewer, chat).await {
        Ok(scope) => scope,
        Err(response) => return response,
    };
    let checked = tokio::time::timeout(
        ACTION_TIMEOUT,
        site.engine
            .check_group_state_from_web(&scope, viewer.user, &viewer.language),
    )
    .await;
    match checked {
        Ok(Ok(text)) => {
            tracing::info!(user = viewer.user, chat, module = %module, "dashboard group state checked");
            let status = match settings::current(&site.engine.db, &scope, &module).await {
                Ok(value) => {
                    site.engine
                        .setting_status(&scope, &module, &value, &viewer.language, now())
                        .await
                }
                Err(_) => json!({}),
            };
            Json(json!({"ok": true, "text": text, "status": status})).into_response()
        }
        Ok(Err(error)) => failure(&error, &viewer.language, "group check"),
        Err(_) => refusal(&viewer.language, "upstream"),
    }
}

pub fn routes() -> Router<Arc<Site>> {
    Router::new()
        .route("/api/g/{chat}/s/{module}", get(read).post(write))
        .route("/api/g/{chat}/s/{module}/media/{field}", get(media_file))
        .route("/api/g/{chat}/s/{module}/check", post(check))
}
