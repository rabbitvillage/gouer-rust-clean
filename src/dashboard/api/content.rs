//! 網頁後台「內容」區的端點 (1.1 補五十五, 10-21): 關鍵詞回覆、定時訊息（批量
//! 建立、批次修改、套用到其他群組）、抽獎、我的素材。Every change goes through
//! the functions the Telegram pages call (`bot::web_content`), with the
//! record's revision the page showed (an older one is refused as `stale`,
//! 409) and the click's own `request` (`web:<uuid>`, the same when sent
//! again); what is sent to Telegram is queued (`queued: true`), not done.
//!
//! Paths (a group's under `/api/g/{chat}/content/`, a person's materials
//! under `/api/p/content/materials`):
//! `GET list/{kind}`, `POST new/{kind}`, `GET item/{id}`,
//! `POST item/{id}/field` `{revision, field, value, request}`,
//! `POST item/{id}/action` `{revision, action, value?, request}`,
//! `POST item/{id}/preview` `{request}`, `GET item/{id}/media`,
//! `POST batch/switch` `{on}`, `POST batch/create`, `POST batch/apply`,
//! `POST batch/delete`, `GET batch/targets`, `POST batch/copy`.
use super::{
    Viewer, WebInput, failure, refusal, refuse, said, settings::buttons_text, web_message,
};
use crate::{
    bot::{
        editor::{self, LibraryAction},
        lang,
        postbatch::{Change, MAX_COPIES, MAX_TARGETS},
        web_content,
    },
    content::{
        library::{self, MAX_POSTS, Record},
        schedule::{Announcement, MAX_PREVIOUS_DELAY, Schedule},
    },
    dashboard::{ACTION_TIMEOUT, Site, TEXT_MAX, clean_entities, media},
    db::now,
    engagement::lottery::Lottery,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::TimeZone;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{future::Future, sync::Arc};

/// The words the bot refuses a record changed meanwhile with: the page's
/// `stale` (409), which offers a reload.
const STALE: [&str; 3] = [
    "內容已更新，請從列表重新開啟。",
    "內容已被修改，請重新開啟項目後再編輯。",
    "草稿已修改或已發布，請重新開啟項目。",
];
/// The page's answer to the bot's refusal (see [`failure`]): a record
/// changed meanwhile is `stale`, one that is not there `missing`.
fn refused(error: &anyhow::Error, language: &str, what: &str) -> Response {
    let text = error.to_string();
    if STALE.contains(&text.as_str()) {
        return refuse(
            "stale",
            editor::error_text(error, language).unwrap_or_else(|| said(language, "stale").into()),
        );
    }
    if matches!(text.as_str(), "項目不存在。" | "抽獎不存在。") {
        return refusal(language, "missing");
    }
    failure(error, language, what)
}
/// `work` within the page's time for an action; its refusal otherwise.
async fn timed<T>(
    viewer: &Viewer,
    what: &str,
    work: impl Future<Output = anyhow::Result<T>>,
) -> Result<T, Response> {
    match tokio::time::timeout(ACTION_TIMEOUT, work).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(refused(&error, &viewer.language, what)),
        Err(_) => {
            tracing::error!(
                user = viewer.user,
                what,
                "dashboard content request timed out"
            );
            Err(refusal(&viewer.language, "upstream"))
        }
    }
}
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
fn too_long(language: &str) -> Response {
    let error = anyhow::anyhow!("訊息長度超出平台限制。");
    refuse(
        "invalid",
        editor::error_text(&error, language).unwrap_or_else(|| error.to_string()),
    )
}
fn units(text: &str) -> usize {
    text.encode_utf16().count()
}
/// A click's own id, as the page sends it (`web:<uuid>`), or one of the
/// server's when it sent none; `None` for one that cannot be an id.
fn request_of(request: &str) -> Option<String> {
    if request.len() > 80 || request.contains(char::is_whitespace) {
        return None;
    }
    Some(if request.is_empty() {
        format!("web:{}", uuid::Uuid::new_v4().simple())
    } else {
        request.to_owned()
    })
}

// ---- how records look on the page -----------------------------------------

/// Where the page reads records of `chat` (`None`: the person's materials).
fn base_of(chat: Option<i64>) -> String {
    match chat {
        Some(chat) => format!("/api/g/{chat}/content/item"),
        None => "/api/p/content/materials".into(),
    }
}
fn zone(timezone: &str) -> chrono_tz::Tz {
    timezone.parse().unwrap_or(chrono_tz::Asia::Shanghai)
}
/// `at` in the viewer's time zone (`pattern`), empty for none.
fn local(at: i64, timezone: &str, pattern: &str) -> String {
    if at <= 0 {
        return String::new();
    }
    zone(timezone)
        .timestamp_opt(at, 0)
        .single()
        .map(|v| v.format(pattern).to_string())
        .unwrap_or_default()
}
fn clock(minutes: u32) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}
/// A record's message (text, formatting, media and buttons), its media with
/// where the page fetches it.
fn content_json(content: &Value, url: &str) -> Value {
    let media = match (
        content["media_kind"].as_str(),
        content["file_id"].as_str().filter(|f| !f.is_empty()),
    ) {
        (Some(kind), Some(_)) => json!({"kind": kind, "url": url}),
        _ => Value::Null,
    };
    json!({
        "text": content["text"].as_str().unwrap_or(""),
        "entities": content["entities"].as_array().cloned().unwrap_or_default(),
        "html": content["html"] == true,
        "media": media,
        "buttons": content["buttons"].as_array().cloned().unwrap_or_default(),
    })
}
/// A scheduled post's timing for the page: its schedule as stored and in
/// words, its hours, dates (days in the viewer's time zone), when it goes
/// next and last went.
fn post_json(record: &Record, viewer: &Viewer, at: i64) -> Value {
    let Ok(item) = serde_json::from_value::<Announcement>(record.body.clone()) else {
        return json!({});
    };
    let (language, timezone) = (viewer.language.as_str(), viewer.timezone.as_str());
    // Switched off, it shows when it would go once switched on.
    let next = if record.state == "active" {
        record.next_due
    } else {
        item.next_after(at).ok().flatten().unwrap_or(0)
    };
    let schedule = match &item.schedule {
        Schedule::Interval { seconds, .. } => json!({"kind": "interval", "seconds": seconds}),
        Schedule::Weekly {
            hour,
            minute,
            days,
            timezone: zone,
        } => json!({
            "kind": "weekly",
            "days": days,
            "time": format!("{hour:02}:{minute:02}"),
            "timezone": zone,
        }),
        Schedule::Once { at: once } => json!({
            "kind": "once",
            "date": local(*once, timezone, "%Y-%m-%d"),
            "time": local(*once, timezone, "%H:%M"),
            "at": once,
        }),
    };
    json!({
        "schedule": schedule,
        "repeat": editor::repeat_text(&item.schedule, language, timezone),
        "frequency": editor::frequency(&item.schedule, language, timezone),
        "window": item.window.as_ref().map(|w| json!({
            "start": clock(w.start),
            "end": clock(w.end),
            "timezone": w.timezone,
        })),
        "starts_at": item.starts_at,
        "ends_at": item.ends_at,
        "starts_day": local(item.starts_at, timezone, "%Y-%m-%d"),
        "ends_day": local(item.ends_at, timezone, "%Y-%m-%d"),
        "delete_previous": item.delete_previous,
        "delete_previous_delay": item.delete_previous_delay,
        "delay_text": editor::delay_text(item.delete_previous_delay, language),
        "pin": item.pin,
        "next_run": next,
        "last_run": record.last_run,
    })
}
/// A lottery's fields for the page, its draw time in the viewer's time zone,
/// and its announcement as the group would see it.
fn lottery_json(record: &Record, viewer: &Viewer, bot: &str) -> Value {
    let body = &record.body;
    let mut out = json!({
        "type": body["kind"].as_str().unwrap_or("general"),
        "prizes": body["prizes"].as_array().cloned().unwrap_or_default(),
        "winners": body["winners"],
        "cost": body["cost"],
        "closes_at": body["closes_at"],
        "closes_text": local(body["closes_at"].as_i64().unwrap_or(0), &viewer.timezone, "%Y-%m-%d %H:%M"),
        "draw_count": body["draw_count"],
        "dice_target": body["dice_target"],
        "report_chat": body["report_chat"],
        "report_keyword": body["report_keyword"],
        "min_messages": body["min_messages"],
        "required_chats": body["required_chats"].as_array().cloned().unwrap_or_default(),
        "name_contains": body["name_contains"],
        "bio_contains": body["bio_contains"],
        "need_photo": body["need_photo"] == true,
        "timezone": body["timezone"],
        "ranked": editor::ranked_lottery(body["kind"].as_str().unwrap_or("general")),
    });
    if let Ok(item) = serde_json::from_value::<Lottery>(body.clone()) {
        let effect = item.announcement_via(record.scope.chat, record.scope.chat, bot);
        let buttons: Vec<Value> = effect.body["reply_markup"]["inline_keyboard"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .map(|row| {
                        json!(
                            row.as_array()
                                .map(|row| row
                                    .iter()
                                    .map(|b| json!({"text": b["text"], "url": b["url"]}))
                                    .collect::<Vec<_>>())
                                .unwrap_or_default()
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        out["announcement"] = json!({"text": effect.body["text"], "buttons": buttons});
    }
    out
}
/// One record as the page lists it (`detail`: as its editor opens it, with
/// its fields, and a lottery's state); `number` is its 回覆 N／消息 N.
async fn record_json(
    site: &Site,
    viewer: &Viewer,
    record: &Record,
    base: &str,
    number: Option<usize>,
    detail: bool,
) -> Value {
    let at = now();
    let url = format!("{base}/{}/media?v={}", record.id, record.revision);
    let body = &record.body;
    let mut out = json!({
        "id": record.id,
        "kind": record.kind,
        "revision": record.revision,
        "state": record.state,
        "title": body["title"].as_str().unwrap_or(""),
        "number": number,
    });
    match record.kind.as_str() {
        "kw" | "mat" => {
            out["content"] = content_json(&body["content"], &url);
            out["keywords"] = json!(body["keywords"].as_array().cloned().unwrap_or_default());
            out["exact"] = json!(body["exact"] == true);
            out["case_sensitive"] = json!(body["case_sensitive"] == true);
        }
        "ann" => {
            out["content"] = content_json(&body["content"], &url);
            out["post"] = post_json(record, viewer, at);
        }
        "lot" => {
            out["lottery"] = lottery_json(record, viewer, &site.engine.username);
            let status = if record.state == "published" {
                site.engine
                    .web_lottery_status(record, at)
                    .await
                    .unwrap_or_else(|error| {
                        tracing::warn!(error = %error, id = %record.id, "dashboard lottery status unreadable");
                        json!({"state": "unknown"})
                    })
            } else {
                json!({"state": "draft"})
            };
            out["status"] = status;
        }
        _ => {}
    }
    if detail {
        let lottery_type = body["kind"].as_str().unwrap_or("general");
        out["fields"] = editor::field_specs(&record.kind, lottery_type, &viewer.language)
            .into_iter()
            .map(|spec| {
                json!({
                    "key": spec.key,
                    "label": spec.label,
                    "input": spec.input,
                    "min": spec.min,
                    "max": spec.max,
                    "choices": spec.choices.iter().map(|(value, label)| json!({"value": value, "label": label})).collect::<Vec<_>>(),
                })
            })
            .collect();
    }
    out
}

// ---- guards ----------------------------------------------------------------

/// The person on a group's page (a view from the cache; a change also asks
/// live inside the bot's own function).
async fn group_viewer(
    site: &Site,
    headers: &HeaderMap,
    chat: i64,
    changes: bool,
    bucket: &str,
    rate: f64,
    burst: f64,
) -> Result<Viewer, Response> {
    let viewer = site.viewer(headers, changes, bucket, rate, burst).await?;
    site.group_view(&viewer, chat).await?;
    Ok(viewer)
}
/// Where the records are: a group's (`Some(chat)`), or the person's
/// materials (`None`, kept under their own id).
#[derive(Clone, Copy)]
enum Place {
    Group(i64),
    Mine,
}
impl Place {
    fn chat(self, viewer: &Viewer) -> i64 {
        match self {
            Place::Group(chat) => chat,
            Place::Mine => viewer.user,
        }
    }
    fn base(self) -> String {
        base_of(match self {
            Place::Group(chat) => Some(chat),
            Place::Mine => None,
        })
    }
}
async fn place_viewer(
    site: &Site,
    headers: &HeaderMap,
    place: Place,
    changes: bool,
    bucket: &str,
    rate: f64,
    burst: f64,
) -> Result<Viewer, Response> {
    match place {
        Place::Group(chat) => group_viewer(site, headers, chat, changes, bucket, rate, burst).await,
        Place::Mine => site.viewer(headers, changes, bucket, rate, burst).await,
    }
}

// ---- lists and records -----------------------------------------------------

async fn list_in(site: &Site, headers: &HeaderMap, place: Place, kind: &str) -> Response {
    let viewer = match place_viewer(site, headers, place, false, "content", 5.0, 30.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if !web_content::KINDS.contains(&kind) || (kind == "mat") != matches!(place, Place::Mine) {
        return refusal(&viewer.language, "missing");
    }
    let engine = &site.engine;
    let chat = place.chat(&viewer);
    let records = match timed(
        &viewer,
        "content list",
        engine.web_content_list(chat, kind, viewer.user),
    )
    .await
    {
        Ok(records) => records,
        Err(response) => return response,
    };
    let base = place.base();
    let numbered = library::numbered(kind);
    let mut items = Vec::with_capacity(records.len());
    for (index, record) in records.iter().enumerate() {
        items.push(
            record_json(
                site,
                &viewer,
                record,
                &base,
                numbered.then_some(index + 1),
                false,
            )
            .await,
        );
    }
    let mut out = json!({
        "kind": kind,
        "name": editor::kind_name(kind, &viewer.language),
        "items": items,
        "count": records.len(),
        "timezone": viewer.timezone,
        "language": viewer.language,
    });
    match kind {
        "ann" => {
            out["max"] = json!(MAX_POSTS);
            out["batch"] = json!(engine.post_batch_on(chat).await.unwrap_or(false));
            out["limits"] =
                json!({"targets": MAX_TARGETS, "copies": MAX_COPIES, "delay": MAX_PREVIOUS_DELAY});
        }
        "lot" => {
            out["counts"] = engine.web_lottery_counts(chat).await.unwrap_or(Value::Null);
            out["types"] = editor::lottery_types(&viewer.language)
                .into_iter()
                .map(|(value, label, note)| json!({"value": value, "label": label, "note": note}))
                .collect();
        }
        _ => {}
    }
    Json(out).into_response()
}
async fn list(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, kind)): Path<(i64, String)>,
) -> Response {
    list_in(&site, &headers, Place::Group(chat), &kind).await
}
async fn list_mine(State(site): State<Arc<Site>>, headers: HeaderMap) -> Response {
    list_in(&site, &headers, Place::Mine, "mat").await
}

#[derive(Deserialize, Default)]
struct NewRecord {
    #[serde(default)]
    request: String,
    /// A lottery's type (新建抽獎).
    #[serde(default, rename = "type")]
    lottery_type: Option<String>,
}
async fn create_in(
    site: &Site,
    headers: &HeaderMap,
    place: Place,
    kind: &str,
    form: NewRecord,
) -> Response {
    let viewer = match place_viewer(site, headers, place, true, "content_new", 1.0, 6.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if !web_content::KINDS.contains(&kind) || (kind == "mat") != matches!(place, Place::Mine) {
        return refusal(&viewer.language, "missing");
    }
    let Some(request) = request_of(&form.request) else {
        return refusal(&viewer.language, "invalid");
    };
    let chat = place.chat(&viewer);
    let record = match timed(
        &viewer,
        "content new",
        site.engine.web_content_create(
            chat,
            kind,
            form.lottery_type.as_deref(),
            viewer.user,
            &request,
            now(),
        ),
    )
    .await
    {
        Ok(record) => record,
        Err(response) => return response,
    };
    tracing::info!(user = viewer.user, chat, kind, id = %record.id, request = %request, "dashboard content created");
    let number = if library::numbered(kind) {
        site.engine
            .web_content_list(chat, kind, viewer.user)
            .await
            .ok()
            .and_then(|all| all.iter().position(|r| r.id == record.id))
            .map(|i| i + 1)
    } else {
        None
    };
    let json = record_json(site, &viewer, &record, &place.base(), number, true).await;
    Json(json!({"ok": true, "record": json})).into_response()
}
async fn create(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, kind)): Path<(i64, String)>,
    Json(form): Json<NewRecord>,
) -> Response {
    create_in(&site, &headers, Place::Group(chat), &kind, form).await
}
async fn create_mine(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Json(form): Json<NewRecord>,
) -> Response {
    create_in(&site, &headers, Place::Mine, "mat", form).await
}

/// Record `id` as its editor opens it, with its number in the list.
async fn show_record(site: &Site, viewer: &Viewer, place: Place, record: &Record) -> Value {
    let number = if library::numbered(&record.kind) {
        site.engine
            .web_content_list(place.chat(viewer), &record.kind, viewer.user)
            .await
            .ok()
            .and_then(|all| all.iter().position(|r| r.id == record.id))
            .map(|i| i + 1)
    } else {
        None
    };
    record_json(site, viewer, record, &place.base(), number, true).await
}
async fn item_in(site: &Site, headers: &HeaderMap, place: Place, id: &str) -> Response {
    let viewer = match place_viewer(site, headers, place, false, "content", 5.0, 30.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let chat = place.chat(&viewer);
    let record = match timed(
        &viewer,
        "content item",
        site.engine.web_record(chat, id, viewer.user, false),
    )
    .await
    {
        Ok(record) => record,
        Err(response) => return response,
    };
    Json(show_record(site, &viewer, place, &record).await).into_response()
}
async fn item(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, id)): Path<(i64, String)>,
) -> Response {
    item_in(&site, &headers, Place::Group(chat), &id).await
}
async fn item_mine(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    item_in(&site, &headers, Place::Mine, &id).await
}

/// The file a record's message holds, fetched from Telegram for whoever
/// may open the record; nothing else is fetched (no file by its id).
async fn media_in(site: &Site, headers: &HeaderMap, place: Place, id: &str) -> Response {
    let viewer = match place_viewer(site, headers, place, false, "file", 10.0, 40.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let chat = place.chat(&viewer);
    let Ok(record) = site.engine.web_record(chat, id, viewer.user, false).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(file) = record.body["content"]["file_id"]
        .as_str()
        .filter(|f| !f.is_empty())
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match site.engine.api.download(file, media::DOWNLOAD_MAX).await {
        Ok(bytes) => media::serve(&bytes, "file"),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}
async fn media_file(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, id)): Path<(i64, String)>,
) -> Response {
    media_in(&site, &headers, Place::Group(chat), &id).await
}
async fn media_mine(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    media_in(&site, &headers, Place::Mine, &id).await
}

// ---- one field, one click --------------------------------------------------

#[derive(Deserialize)]
struct FieldChange {
    revision: i64,
    field: String,
    #[serde(default)]
    value: Value,
    #[serde(default)]
    request: String,
}
/// What a form's value for a record's field is: the person's message for it
/// (as typed in Telegram), or the click its page has for it (a yes or no, a
/// choice, an interval, clearing hours or a date, the delay).
enum Entry {
    Typed(WebInput),
    Click(LibraryAction),
}
/// Lines as the page sends them: a list, or text a line each.
fn lines_of(value: &Value) -> Option<String> {
    let lines: Vec<String> = match value {
        Value::Null => vec![],
        Value::String(text) => text.lines().map(str::to_owned).collect(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::String(line) => Some(line.replace(['\n', '\r'], " ")),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .collect::<Option<_>>()?,
        _ => return None,
    };
    Some(
        lines
            .iter()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
    )
}
/// A time of day as the page sends it (`HH:MM`).
fn hhmm(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    let (h, m) = text.split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then(|| format!("{h:02}:{m:02}"))
}
/// A time zone the page names, else the viewer's.
fn zone_of(value: &Value, viewer: &Viewer) -> Option<String> {
    match value["timezone"].as_str().map(str::trim) {
        None | Some("") => Some(viewer.timezone.clone()),
        Some(zone) => zone
            .parse::<chrono_tz::Tz>()
            .ok()
            .map(|z| z.name().to_owned()),
    }
}
/// A schedule as Telegram's 自訂 takes it (`每週 1,3,5 09:00 Asia/Taipei`,
/// `單次 2026-12-31 18:00 Asia/Taipei`), from the page's form.
fn schedule_text(value: &Value, viewer: &Viewer) -> Option<String> {
    let zone = zone_of(value, viewer)?;
    match value["kind"].as_str()? {
        "weekly" => {
            let mut days: Vec<u64> = value["days"]
                .as_array()?
                .iter()
                .map(Value::as_u64)
                .collect::<Option<_>>()?;
            days.sort_unstable();
            days.dedup();
            if days.is_empty() || days.iter().any(|d| !(1..=7).contains(d)) {
                return None;
            }
            let days: Vec<String> = days.iter().map(u64::to_string).collect();
            Some(format!(
                "每週 {} {} {zone}",
                days.join(","),
                hhmm(&value["time"])?
            ))
        }
        "once" => {
            let date = value["date"].as_str()?.trim();
            chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
            Some(format!("單次 {date} {} {zone}", hhmm(&value["time"])?))
        }
        _ => None,
    }
}
/// A window of daily hours as Telegram takes it (`09:00-22:00 Asia/Taipei`).
fn window_text(value: &Value, viewer: &Viewer) -> Option<String> {
    Some(format!(
        "{}-{} {}",
        hhmm(&value["start"])?,
        hhmm(&value["end"])?,
        zone_of(value, viewer)?
    ))
}
/// What `value` for `field` (a field of a record of `kind`) is (see [`Entry`]).
fn entry_of(
    site: &Site,
    viewer: &Viewer,
    kind: &str,
    lottery_type: &str,
    field: &str,
    value: &Value,
) -> Result<Entry, Box<Response>> {
    let language = viewer.language.as_str();
    let bad = || Box::new(wrong_form(language));
    if field == "delete_previous_delay" && kind == "ann" {
        let seconds = value.as_i64().ok_or_else(bad)?;
        return Ok(Entry::Click(LibraryAction::DelaySet(seconds)));
    }
    let Some(spec) = editor::field_specs(kind, lottery_type, language)
        .into_iter()
        .find(|s| s.key == field)
    else {
        return Err(Box::new(refusal(language, "missing")));
    };
    let text = |text: String| -> Result<Entry, Box<Response>> {
        if units(&text) > TEXT_MAX {
            return Err(Box::new(too_long(language)));
        }
        Ok(Entry::Typed(WebInput::text(if text.trim().is_empty() {
            "-".to_owned()
        } else {
            text
        })))
    };
    Ok(match spec.input {
        "bool" => Entry::Click(LibraryAction::Flag(
            field.into(),
            value.as_bool().ok_or_else(bad)?,
        )),
        "choice" => Entry::Click(LibraryAction::Choice(
            field.into(),
            value.as_str().ok_or_else(bad)?.into(),
        )),
        "text" => match value {
            Value::Null => text(String::new())?,
            Value::String(words) => text(words.replace(['\n', '\r'], " "))?,
            _ => return Err(bad()),
        },
        "lines" | "chats" => text(lines_of(value).ok_or_else(bad)?)?,
        "integer" => match value {
            Value::Number(n) => {
                Entry::Typed(WebInput::text(n.as_i64().ok_or_else(bad)?.to_string()))
            }
            Value::String(words) if words.chars().count() <= 24 => {
                Entry::Typed(WebInput::text(words.trim()))
            }
            _ => return Err(bad()),
        },
        "date" => match value {
            Value::Null => Entry::Typed(WebInput::text("0")),
            Value::Number(n) if n.as_i64() == Some(0) => Entry::Typed(WebInput::text("0")),
            Value::String(words) if words.trim().is_empty() || words.trim() == "0" => {
                Entry::Typed(WebInput::text("0"))
            }
            Value::String(words) => {
                // A date and time in the viewer's time zone unless it names one.
                let words: Vec<&str> = words.split_whitespace().collect();
                match words.len() {
                    2 => Entry::Typed(WebInput::text(format!(
                        "{} {} {}",
                        words[0], words[1], viewer.timezone
                    ))),
                    3 => Entry::Typed(WebInput::text(words.join(" "))),
                    _ => return Err(bad()),
                }
            }
            _ => return Err(bad()),
        },
        "content_text" => {
            let (words, entities) = match value {
                Value::Null => (String::new(), vec![]),
                Value::String(words) => (words.clone(), vec![]),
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
            if units(&words) > TEXT_MAX {
                return Err(Box::new(too_long(language)));
            }
            if words.trim().is_empty() {
                Entry::Typed(WebInput::text("-"))
            } else {
                let entities = clean_entities(&words, &entities);
                Entry::Typed(WebInput {
                    text: words,
                    entities,
                    media: None,
                })
            }
        }
        "media" => match value {
            Value::Null => Entry::Typed(WebInput::text("-")),
            Value::Object(object) => {
                let token = object
                    .get("upload")
                    .and_then(Value::as_str)
                    .ok_or_else(bad)?;
                Entry::Typed(WebInput {
                    media: Some(
                        site.upload_of(viewer.user, token, now())
                            .ok_or_else(|| Box::new(expired_upload(language)))?,
                    ),
                    ..WebInput::default()
                })
            }
            _ => return Err(bad()),
        },
        "buttons" => match value {
            Value::Null => Entry::Typed(WebInput::text("-")),
            Value::Array(rows) => {
                let words = buttons_text(rows).ok_or_else(bad)?;
                Entry::Typed(WebInput::text(if words.is_empty() {
                    "-".into()
                } else {
                    words
                }))
            }
            _ => return Err(bad()),
        },
        "schedule" => match value["kind"].as_str() {
            Some("interval") => Entry::Click(LibraryAction::Interval(
                value["seconds"].as_i64().ok_or_else(bad)?,
            )),
            _ => Entry::Typed(WebInput::text(
                schedule_text(value, viewer).ok_or_else(bad)?,
            )),
        },
        "window" => match value {
            Value::Null => Entry::Click(LibraryAction::Clear(field.into())),
            _ => Entry::Typed(WebInput::text(window_text(value, viewer).ok_or_else(bad)?)),
        },
        "day" => match value.as_str().map(str::trim) {
            None | Some("") if value.is_null() || value.is_string() => {
                Entry::Click(LibraryAction::Clear(field.into()))
            }
            Some(day) if chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").is_ok() => {
                Entry::Typed(WebInput::text(day))
            }
            _ => return Err(bad()),
        },
        _ => return Err(bad()),
    })
}
async fn field_in(
    site: &Site,
    headers: &HeaderMap,
    place: Place,
    id: &str,
    change: FieldChange,
) -> Response {
    let viewer = match place_viewer(site, headers, place, true, "content_write", 4.0, 20.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let Some(request) = request_of(&change.request) else {
        return refusal(&viewer.language, "invalid");
    };
    let chat = place.chat(&viewer);
    let engine = &site.engine;
    // What the record is (a view, from the cache): its kind and type say
    // what the field takes.
    let record = match timed(
        &viewer,
        "content field",
        engine.web_record(chat, id, viewer.user, false),
    )
    .await
    {
        Ok(record) => record,
        Err(response) => return response,
    };
    let lottery_type = record.body["kind"].as_str().unwrap_or("general");
    let entry = match entry_of(
        site,
        &viewer,
        &record.kind,
        lottery_type,
        &change.field,
        &change.value,
    ) {
        Ok(entry) => entry,
        Err(response) => return *response,
    };
    let at = now();
    let saved = match entry {
        Entry::Typed(input) => {
            let person = site.person(viewer.user).await;
            let message = match web_message(&person, input) {
                Ok(message) => message,
                Err(error) => return failure(&error, &viewer.language, "content message"),
            };
            timed(
                &viewer,
                "content field",
                engine.web_content_field(chat, id, change.revision, &change.field, &message, at),
            )
            .await
        }
        Entry::Click(action) => {
            timed(
                &viewer,
                "content field",
                engine.web_content_action(
                    chat,
                    id,
                    change.revision,
                    &action,
                    viewer.user,
                    &request,
                    at,
                ),
            )
            .await
        }
    };
    match saved {
        Ok(saved) => {
            tracing::info!(user = viewer.user, chat, id, field = %change.field, request = %request, "dashboard content field changed");
            let json = show_record(site, &viewer, place, &saved).await;
            Json(json!({"ok": true, "record": json})).into_response()
        }
        Err(response) => response,
    }
}
async fn field(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, id)): Path<(i64, String)>,
    Json(change): Json<FieldChange>,
) -> Response {
    field_in(&site, &headers, Place::Group(chat), &id, change).await
}
async fn field_mine(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(change): Json<FieldChange>,
) -> Response {
    field_in(&site, &headers, Place::Mine, &id, change).await
}

#[derive(Deserialize)]
struct Click {
    revision: i64,
    action: String,
    #[serde(default)]
    value: Value,
    #[serde(default)]
    request: String,
}
async fn action_in(
    site: &Site,
    headers: &HeaderMap,
    place: Place,
    id: &str,
    click: Click,
) -> Response {
    let viewer = match place_viewer(site, headers, place, true, "content_write", 4.0, 20.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let Some(request) = request_of(&click.request) else {
        return refusal(&viewer.language, "invalid");
    };
    let action = match click.action.as_str() {
        "toggle" => LibraryAction::Toggle,
        "on" => LibraryAction::State(true),
        "off" => LibraryAction::State(false),
        "send_now" => LibraryAction::SendNow,
        "archive" => LibraryAction::Archive,
        "publish" => LibraryAction::Publish,
        "draw" => LibraryAction::Draw,
        "cancel" => LibraryAction::Cancel,
        "delay_add" => match click.value.as_i64() {
            Some(seconds) => LibraryAction::DelayAdd(seconds),
            None => return wrong_form(&viewer.language),
        },
        _ => return refusal(&viewer.language, "missing"),
    };
    // What goes to Telegram is queued: the job runner is woken for it.
    let sends = matches!(
        action,
        LibraryAction::SendNow
            | LibraryAction::Publish
            | LibraryAction::Draw
            | LibraryAction::Cancel
    );
    let chat = place.chat(&viewer);
    let saved = match timed(
        &viewer,
        "content action",
        site.engine.web_content_action(
            chat,
            id,
            click.revision,
            &action,
            viewer.user,
            &request,
            now(),
        ),
    )
    .await
    {
        Ok(saved) => saved,
        Err(response) => return response,
    };
    if sends {
        site.wake.notify_one();
    }
    tracing::info!(user = viewer.user, chat, id, action = %click.action, request = %request, "dashboard content action");
    let json = if saved.state == "archived" {
        Value::Null
    } else {
        show_record(site, &viewer, place, &saved).await
    };
    Json(json!({"ok": true, "queued": sends, "record": json})).into_response()
}
async fn action(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, id)): Path<(i64, String)>,
    Json(click): Json<Click>,
) -> Response {
    action_in(&site, &headers, Place::Group(chat), &id, click).await
}
async fn action_mine(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(click): Json<Click>,
) -> Response {
    action_in(&site, &headers, Place::Mine, &id, click).await
}

#[derive(Deserialize, Default)]
struct Preview {
    #[serde(default)]
    request: String,
}
/// 「傳到我的 Telegram」: the record as it would go out, queued into the
/// person's private chat.
async fn preview_in(
    site: &Site,
    headers: &HeaderMap,
    place: Place,
    id: &str,
    form: Preview,
) -> Response {
    let viewer = match place_viewer(site, headers, place, true, "content_preview", 0.5, 4.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let Some(request) = request_of(&form.request) else {
        return refusal(&viewer.language, "invalid");
    };
    let person = site.person(viewer.user).await;
    let chat = place.chat(&viewer);
    if let Err(response) = timed(
        &viewer,
        "content preview",
        site.engine
            .web_content_preview(chat, id, &person, &viewer.language, &request, now()),
    )
    .await
    {
        return response;
    }
    site.wake.notify_one();
    Json(json!({"ok": true, "queued": true})).into_response()
}
async fn preview(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, id)): Path<(i64, String)>,
    Json(form): Json<Preview>,
) -> Response {
    preview_in(&site, &headers, Place::Group(chat), &id, form).await
}
async fn preview_mine(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(form): Json<Preview>,
) -> Response {
    preview_in(&site, &headers, Place::Mine, &id, form).await
}

// ---- 批量工具 --------------------------------------------------------------

#[derive(Deserialize)]
struct Switch {
    on: bool,
}
/// 批量工具's switch (Telegram's `pb sw`); whether it is on now.
async fn batch_switch(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(form): Json<Switch>,
) -> Response {
    let viewer = match group_viewer(&site, &headers, chat, true, "content_switch", 2.0, 10.0).await
    {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if let Err(response) = timed(
        &viewer,
        "post batch switch",
        site.engine
            .web_post_batch_switch(chat, viewer.user, form.on),
    )
    .await
    {
        return response;
    }
    tracing::info!(
        user = viewer.user,
        chat,
        on = form.on,
        "dashboard post batch switched"
    );
    Json(json!({"ok": true, "batch": form.on})).into_response()
}

#[derive(Deserialize)]
struct BatchFile {
    upload: String,
    #[serde(default)]
    caption: String,
}
#[derive(Deserialize)]
struct BatchCreate {
    #[serde(default)]
    request: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    entities: Vec<Value>,
    #[serde(default)]
    files: Vec<BatchFile>,
}
/// Files one 批量建立 may carry.
const BATCH_FILES: usize = 20;
/// 批量建立: the form's text (split at its lines of ---) and each file (with
/// its caption) become posts, switched off, all or none.
async fn batch_create(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(form): Json<BatchCreate>,
) -> Response {
    let viewer = match group_viewer(&site, &headers, chat, true, "content_create", 0.5, 4.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let language = viewer.language.as_str();
    let Some(request) = request_of(&form.request) else {
        return refusal(language, "invalid");
    };
    if form.files.len() > BATCH_FILES {
        return wrong_form(language);
    }
    // Each part as it would have been sent to 批量建立 in Telegram.
    let mut inputs = vec![];
    if !form.text.trim().is_empty() {
        if units(&form.text) > 20 * TEXT_MAX {
            return too_long(language);
        }
        inputs.push(WebInput {
            entities: clean_entities(&form.text, &form.entities),
            text: form.text.clone(),
            media: None,
        });
    }
    for file in &form.files {
        if units(&file.caption) > TEXT_MAX {
            return too_long(language);
        }
        let Some(media) = site.upload_of(viewer.user, &file.upload, now()) else {
            return expired_upload(language);
        };
        inputs.push(WebInput {
            text: file.caption.trim().to_owned(),
            entities: vec![],
            media: Some(media),
        });
    }
    let person = site.person(viewer.user).await;
    let mut messages = vec![];
    for input in inputs {
        match web_message(&person, input) {
            Ok(message) => messages.push(message),
            Err(error) => return failure(&error, language, "batch message"),
        }
    }
    let ids = match timed(
        &viewer,
        "post batch create",
        site.engine
            .web_post_batch_create(chat, viewer.user, &messages, &request, now()),
    )
    .await
    {
        Ok(ids) => ids,
        Err(response) => return response,
    };
    tracing::info!(user = viewer.user, chat, created = ids.len(), request = %request, "dashboard posts created in a batch");
    Json(json!({"ok": true, "created": ids.len(), "ids": ids})).into_response()
}

#[derive(Deserialize)]
struct BatchChange {
    field: String,
    #[serde(default)]
    value: Value,
}
#[derive(Deserialize)]
struct BatchApply {
    ids: Vec<String>,
    change: BatchChange,
    #[serde(default)]
    request: String,
}
/// What one 批次修改 change from the page is (Telegram's `pb:` keys).
fn change_of(change: &BatchChange, viewer: &Viewer) -> Option<anyhow::Result<Change>> {
    let at = now();
    let value = &change.value;
    Some(Ok(match change.field.as_str() {
        "state" => Change::State(value.as_bool()?),
        "delete_previous" => Change::DeletePrevious(value.as_bool()?),
        "pin" => Change::Pin(value.as_bool()?),
        "delete_previous_delay" => {
            let seconds = value.as_i64()?;
            if !(0..=MAX_PREVIOUS_DELAY).contains(&seconds) {
                return None;
            }
            Change::PreviousDelay(seconds)
        }
        "schedule" => match value["kind"].as_str()? {
            "interval" => Change::Interval(value["seconds"].as_i64()?),
            _ => {
                let text = schedule_text(value, viewer)?;
                return Some(
                    editor::parse_schedule(&text, &viewer.timezone, at).map(Change::Schedule),
                );
            }
        },
        "window" => match value {
            Value::Null => Change::Window(None),
            _ => {
                let text = window_text(value, viewer)?;
                return Some(
                    editor::parse_window(&text, &viewer.timezone).map(|w| Change::Window(Some(w))),
                );
            }
        },
        "starts_at" | "ends_at" => {
            let end = change.field == "ends_at";
            let day = match value.as_str().map(str::trim) {
                None | Some("") if value.is_null() || value.is_string() => 0,
                Some(day) => match editor::parse_day(day, &viewer.timezone, end) {
                    Ok(day) => day,
                    Err(error) => return Some(Err(error)),
                },
                None => return None,
            };
            if end {
                Change::Ends(day)
            } else {
                Change::Starts(day)
            }
        }
        _ => return None,
    }))
}
/// Why each post could not change, as the page lists them.
fn failed_json(failed: &[(usize, anyhow::Error)], language: &str) -> Vec<Value> {
    failed
        .iter()
        .map(|(number, error)| {
            json!({
                "number": number,
                "message": editor::error_text(error, language)
                    .unwrap_or_else(|| said(language, "failed").into()),
            })
        })
        .collect()
}
/// Whether `ids` can be the posts a batch names.
fn ids_ok(ids: &[String]) -> bool {
    !(ids.is_empty()
        || ids.len() > MAX_POSTS as usize
        || ids
            .iter()
            .any(|id| id.is_empty() || id.len() > 48 || !id.bytes().all(|b| b.is_ascii_hexdigit())))
}
/// 批次修改: one change to every post ticked on the page.
async fn batch_apply(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(form): Json<BatchApply>,
) -> Response {
    let viewer = match group_viewer(&site, &headers, chat, true, "content_apply", 2.0, 10.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let language = viewer.language.as_str();
    if !ids_ok(&form.ids) {
        return refusal(language, "invalid");
    }
    let change = match change_of(&form.change, &viewer) {
        Some(Ok(change)) => change,
        Some(Err(error)) => return refused(&error, language, "post batch change"),
        None => return wrong_form(language),
    };
    let outcome = match timed(
        &viewer,
        "post batch apply",
        site.engine
            .web_post_batch_apply(chat, viewer.user, &form.ids, change, now()),
    )
    .await
    {
        Ok(outcome) => outcome,
        Err(response) => return response,
    };
    tracing::info!(user = viewer.user, chat, field = %form.change.field, changed = outcome.changed, request = %form.request, "dashboard posts changed in a batch");
    Json(json!({
        "ok": true,
        "changed": outcome.changed,
        "unchanged": outcome.unchanged,
        "failed": failed_json(&outcome.failed, language),
    }))
    .into_response()
}

#[derive(Deserialize)]
struct BatchIds {
    ids: Vec<String>,
    #[serde(default)]
    request: String,
}
/// 刪除所選: every post ticked on the page deleted (archived).
async fn batch_delete(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(form): Json<BatchIds>,
) -> Response {
    let viewer = match group_viewer(&site, &headers, chat, true, "content_apply", 2.0, 10.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let language = viewer.language.as_str();
    if !ids_ok(&form.ids) {
        return refusal(language, "invalid");
    }
    let (deleted, failed) = match timed(
        &viewer,
        "post batch delete",
        site.engine
            .web_post_batch_archive(chat, viewer.user, &form.ids, now()),
    )
    .await
    {
        Ok(done) => done,
        Err(response) => return response,
    };
    tracing::info!(user = viewer.user, chat, deleted = deleted.len(), request = %form.request, "dashboard posts deleted in a batch");
    Json(json!({
        "ok": true,
        "deleted": deleted.len(),
        "ids": deleted,
        "failed": failed_json(&failed, language),
    }))
    .into_response()
}

/// 套用到其他群組's list: the chats the posts may go to, and the person's
/// tags with their chats.
async fn batch_targets(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
) -> Response {
    let viewer =
        match group_viewer(&site, &headers, chat, false, "content_targets", 2.0, 10.0).await {
            Ok(viewer) => viewer,
            Err(response) => return response,
        };
    match timed(
        &viewer,
        "copy targets",
        site.engine.web_copy_targets(chat, viewer.user, now()),
    )
    .await
    {
        Ok((targets, tags)) => Json(json!({
            "targets": targets,
            "tags": tags,
            "max_targets": MAX_TARGETS,
            "max_copies": MAX_COPIES,
        }))
        .into_response(),
        Err(response) => response,
    }
}

#[derive(Deserialize)]
struct BatchCopy {
    ids: Vec<String>,
    targets: Vec<i64>,
    #[serde(default)]
    request: String,
}
/// 套用到其他群組: the ticked posts copied, switched off, into each chat
/// chosen (rights asked live in every one); what each got.
async fn batch_copy(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(form): Json<BatchCopy>,
) -> Response {
    let viewer = match group_viewer(&site, &headers, chat, true, "content_copy", 0.5, 4.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let language = viewer.language.as_str();
    if !ids_ok(&form.ids) {
        return refusal(language, "invalid");
    }
    if form.targets.len() > 4 * MAX_TARGETS {
        return refusal(language, "invalid");
    }
    let Some(request) = request_of(&form.request) else {
        return refusal(language, "invalid");
    };
    let results = match timed(
        &viewer,
        "post copy",
        site.engine.web_copy_posts(
            chat,
            viewer.user,
            &form.ids,
            &form.targets,
            &request,
            language,
            now(),
        ),
    )
    .await
    {
        Ok(results) => results,
        Err(response) => return response,
    };
    tracing::info!(user = viewer.user, chat, targets = results.len(), request = %request, "dashboard posts copied");
    let results: Vec<Value> = results
        .into_iter()
        .map(|result| {
            json!({
                "target": result.target,
                "requested": result.ticked,
                "title": result.title,
                "created": result.created.len(),
                "pin_kept": result.pin_kept,
                "ok": result.error.is_none(),
                "message": result.error.as_ref().map(|error| {
                    editor::error_text(error, language)
                        .unwrap_or_else(|| said(language, "failed").into())
                }),
            })
        })
        .collect();
    Json(json!({"ok": true, "results": results})).into_response()
}

/// This area's endpoints, merged into `api::routes`.
pub fn routes() -> Router<Arc<Site>> {
    Router::new()
        .route("/api/g/{chat}/content/list/{kind}", get(list))
        .route("/api/g/{chat}/content/new/{kind}", post(create))
        .route("/api/g/{chat}/content/item/{id}", get(item))
        .route("/api/g/{chat}/content/item/{id}/field", post(field))
        .route("/api/g/{chat}/content/item/{id}/action", post(action))
        .route("/api/g/{chat}/content/item/{id}/preview", post(preview))
        .route("/api/g/{chat}/content/item/{id}/media", get(media_file))
        .route("/api/g/{chat}/content/batch/switch", post(batch_switch))
        .route("/api/g/{chat}/content/batch/create", post(batch_create))
        .route("/api/g/{chat}/content/batch/apply", post(batch_apply))
        .route("/api/g/{chat}/content/batch/delete", post(batch_delete))
        .route("/api/g/{chat}/content/batch/targets", get(batch_targets))
        .route("/api/g/{chat}/content/batch/copy", post(batch_copy))
        .route("/api/p/content/materials", get(list_mine).post(create_mine))
        .route("/api/p/content/materials/{id}", get(item_mine))
        .route("/api/p/content/materials/{id}/field", post(field_mine))
        .route("/api/p/content/materials/{id}/action", post(action_mine))
        .route("/api/p/content/materials/{id}/preview", post(preview_mine))
        .route("/api/p/content/materials/{id}/media", get(media_mine))
}
