//! 網頁後台「私聊層級」(10-21, 1.1 補五十五, 區 H): the pages beside the
//! groups, each the bot's own private page on the web — 語言與時區, 我的標籤,
//! 授權名單 (/admins), 業主與權限, AI 服務 (/ai), AI 記憶庫, 廣播
//! (/broadcast) and 按鈕顏色. Every change is the bot's own
//! (`bot::web_private`): the same checks of who may do it, asked at each
//! request (`standing::is_owner`, `Engine::ai_access`,
//! `operators::require_owner`), the same record, the same refusals in the
//! person's words; a page drawn from an older revision is told to reload
//! (409). A secret typed on the page (the AI key) is checked and sealed at
//! once: it goes into no inbox, no log and no answer.
//!
//! The memory's and the colors' endpoints of 10-20 (`/api/memory`,
//! `/api/styles`, `/api/style`, `/api/styles/reset`) live here now, at the
//! same addresses and in the same form; this area's own are under
//! `/api/p/private/`.
use super::{
    Viewer, WebInput, audit, failure, refusal, refuse, settings::buttons_text, web_message,
};
use crate::{
    bot::{
        aiservice::AiAccess,
        lang, standing, style,
        web_private::{AiChange, COMMON_TIMEZONES, DraftEdit, Said, Stale},
    },
    dashboard::{Site, TEXT_MAX, clean_entities, media},
    db::now,
    model::Scope,
    moderation::memory,
};
use anyhow::Result;
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

/// How long 測試連線 may take on the page (each model has 20 to 30 seconds).
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(75);
/// Rows a listing of the memory brings at once.
pub const MEMORY_PAGE: i64 = 30;
/// How long a sent broadcast's answer is kept for its click sent again.
const SENT_KEPT: i64 = 600;

/// 測試連線 running, by bot and person: one at a time each.
static PROBING: LazyLock<Mutex<HashSet<(String, i64)>>> = LazyLock::new(Default::default);
/// Broadcasts sent from the page, by their click (`request`): when, and the
/// answer, so the same click sent again queues nothing twice.
static SENT: LazyLock<Mutex<HashMap<String, (i64, Value)>>> = LazyLock::new(Default::default);

/// The page's answer to a refusal of this area: a page drawn from an older
/// revision (409), the bot's words already in the reader's language, or
/// whatever `failure` makes of it.
fn refused(error: &anyhow::Error, viewer: &Viewer, what: &str) -> Response {
    if error.is::<Stale>() {
        return refusal(&viewer.language, "stale");
    }
    if let Some(said) = error.downcast_ref::<Said>() {
        return refuse("invalid", said.0.clone());
    }
    failure(error, &viewer.language, what)
}
/// The person's words for a page that is the owners' only.
fn owners_only(viewer: &Viewer) -> Response {
    refusal(&viewer.language, "owner")
}
fn bot_wide(tenant: &str) -> Scope {
    Scope {
        tenant: tenant.into(),
        chat: 0,
    }
}
fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// What the private pages need to know beyond `/api/me`: whether this bot
/// is a clone (no 克隆 page, no /trc20), the private commands the person
/// has, and the bot's username for the links into Telegram.
async fn me(State(site): State<Arc<Site>>, headers: HeaderMap) -> Response {
    let viewer = match site.viewer(&headers, false, "private", 4.0, 20.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let engine = &site.engine;
    let clone = match engine.db.clone_buyer(&engine.tenant).await {
        Ok(buyer) => buyer.is_some(),
        Err(error) => return failure(&error, &viewer.language, "private me"),
    };
    let commands = standing::private_commands(&engine.db, &engine.tenant, viewer.user)
        .await
        .unwrap_or_default();
    Json(json!({
        "clone": clone,
        "commands": commands,
        "principal": standing::is_principal(viewer.user),
        "bot": engine.username,
    }))
    .into_response()
}

/// 語言與時區: the person's own, the languages the bot speaks and the time
/// zones (the bot menu's first, then every one there is).
async fn prefs(State(site): State<Arc<Site>>, headers: HeaderMap) -> Response {
    let viewer = match site.viewer(&headers, false, "private", 4.0, 20.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let (language, timezone) = match site
        .engine
        .db
        .preferences(&site.engine.tenant, viewer.user)
        .await
    {
        Ok(preferences) => preferences,
        Err(error) => return failure(&error, &viewer.language, "prefs"),
    };
    let all: Vec<&str> = chrono_tz::TZ_VARIANTS.iter().map(|z| z.name()).collect();
    Json(json!({
        "language": language,
        "timezone": timezone,
        "languages": [
            {"value": "zh-CN", "label": "简体中文"},
            {"value": "zh-TW", "label": "繁體中文"},
            {"value": "en", "label": "English"},
        ],
        "common": COMMON_TIMEZONES,
        "timezones": all,
    }))
    .into_response()
}
#[derive(Deserialize)]
struct Prefs {
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    timezone: Option<String>,
}
async fn set_prefs(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Json(prefs): Json<Prefs>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "prefs", 1.0, 6.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if prefs.language.as_ref().is_some_and(|l| l.len() > 8)
        || prefs.timezone.as_ref().is_some_and(|z| z.len() > 64)
    {
        return refusal(&viewer.language, "invalid");
    }
    match site
        .engine
        .set_preferences_from_web(
            viewer.user,
            prefs.language.as_deref(),
            prefs.timezone.as_deref(),
            &viewer.language,
        )
        .await
    {
        Ok((language, timezone)) => {
            tracing::info!(user = viewer.user, %language, %timezone, "dashboard preferences changed");
            Json(json!({"ok": true, "language": language, "timezone": timezone})).into_response()
        }
        Err(error) => refused(&error, &viewer, "prefs"),
    }
}

/// 我的標籤: the person's tags and the groups they may still manage under
/// each.
async fn tags(State(site): State<Arc<Site>>, headers: HeaderMap) -> Response {
    let viewer = match site.viewer(&headers, false, "private", 4.0, 20.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    tags_now(&site, &viewer).await
}
async fn tags_now(site: &Site, viewer: &Viewer) -> Response {
    match site.engine.tags_for_web(viewer.user, now()).await {
        Ok(tags) => Json(json!({
            "tags": tags,
            "max": crate::bot::groupcmds::MAX_TAGS,
            "name_max": crate::bot::groupcmds::MAX_TAG,
        }))
        .into_response(),
        Err(error) => failure(&error, &viewer.language, "tags"),
    }
}
#[derive(Deserialize)]
struct NewTag {
    name: String,
}
/// A new tag, as `tagnew` makes it in Telegram.
async fn create_tag(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Json(tag): Json<NewTag>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "tags", 1.0, 10.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if tag.name.chars().count() > 64 {
        return refusal(&viewer.language, "invalid");
    }
    let engine = &site.engine;
    let made = {
        let _guard = engine.gate.read().await;
        crate::bot::groupcmds::create_tag(&engine.db, &engine.tenant, viewer.user, &tag.name, now())
            .await
    };
    if let Err(error) = made {
        return refused(&error, &viewer, "tag");
    }
    tags_now(&site, &viewer).await
}
#[derive(Deserialize)]
struct TagId {
    id: i64,
}
/// A tag removed, as `tagdel:<tag>:yes` removes it: the groups only lose it.
async fn delete_tag(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Json(tag): Json<TagId>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "tags", 1.0, 10.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let engine = &site.engine;
    let gone = {
        let _guard = engine.gate.read().await;
        crate::bot::groupcmds::delete_tag(&engine.db, &engine.tenant, viewer.user, tag.id).await
    };
    if let Err(error) = gone {
        return refused(&error, &viewer, "tag");
    }
    tags_now(&site, &viewer).await
}

#[derive(Deserialize, Default)]
struct Back {
    /// The group whose 控制權限 the list was opened from (0: the owners'
    /// own way in).
    #[serde(default)]
    back: i64,
}
/// 授權名單: the owners see it all and edit it; anyone else reads the names
/// only from a group they operate the bot in (`back`).
async fn operators_list(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Query(back): Query<Back>,
) -> Response {
    let viewer = match site.viewer(&headers, false, "private", 4.0, 20.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let engine = &site.engine;
    match engine.views_operators(back.back, viewer.user, now()).await {
        Ok(true) => {}
        Ok(false) => return refusal(&viewer.language, "forbidden"),
        Err(error) => return failure(&error, &viewer.language, "operators"),
    }
    operators_now(&site, &viewer, None).await
}
async fn operators_now(site: &Site, viewer: &Viewer, done: Option<Value>) -> Response {
    let engine = &site.engine;
    let owner = site.owner(viewer.user).await;
    match engine.operators_for_web().await {
        Ok(list) => Json(json!({
            "owner": owner,
            "list": list,
            "max": crate::bot::operators::MAX_OPERATORS,
            "lines_max": crate::bot::operators::MAX_LIST_LINES,
            "done": done,
        }))
        .into_response(),
        Err(error) => failure(&error, &viewer.language, "operators"),
    }
}
#[derive(Deserialize)]
struct Entries {
    /// As typed in Telegram: `@name` or an id adds, a leading `-` removes.
    #[serde(default)]
    entries: Vec<String>,
    /// Or the whole text, split as Telegram splits it.
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    request: String,
}
/// 編輯名單: entries added and removed one by one, as the owners' typed
/// lines are in Telegram; what they did, and the list now.
async fn operators_edit(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Json(edit): Json<Entries>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "operators", 1.0, 6.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if !site.owner(viewer.user).await {
        return owners_only(&viewer);
    }
    let mut entries: Vec<String> = edit
        .entries
        .iter()
        .map(|e| e.trim().to_owned())
        .filter(|e| !e.is_empty())
        .collect();
    if let Some(text) = &edit.text {
        if units(text) > TEXT_MAX {
            return refusal(&viewer.language, "invalid");
        }
        entries.extend(crate::bot::operators::entries_of(text));
    }
    if entries.is_empty() || entries.iter().any(|e| e.chars().count() > 64) {
        return refusal(&viewer.language, "invalid");
    }
    match site
        .engine
        .edit_operators_from_web(viewer.user, &entries, now())
        .await
    {
        Ok(done) => {
            tracing::info!(user = viewer.user, request = %edit.request, "dashboard 授權名單 edited");
            operators_now(&site, &viewer, Some(done)).await
        }
        Err(error) => refused(&error, &viewer, "operators edit"),
    }
}
#[derive(Deserialize)]
struct Member {
    user: i64,
}
/// 移出名單: one member off the list.
async fn operators_remove(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Json(member): Json<Member>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "operators", 1.0, 6.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if !site.owner(viewer.user).await {
        return owners_only(&viewer);
    }
    match site
        .engine
        .remove_operator_from_web(viewer.user, member.user, now())
        .await
    {
        Ok(removed) => {
            tracing::info!(
                user = viewer.user,
                member = member.user,
                removed,
                "dashboard 授權名單 member removed"
            );
            operators_now(&site, &viewer, Some(json!({"removed_one": removed}))).await
        }
        Err(error) => refused(&error, &viewer, "operators remove"),
    }
}
#[derive(Deserialize, Default)]
struct Fresh {
    #[serde(default)]
    fresh: bool,
}
/// One listed member's chats as the platform says now (the owners' only;
/// up to 40 questions, so asked again at most once a minute unless
/// `fresh`, and a few times a minute at most).
async fn operator_seats(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(user): Path<i64>,
    Query(fresh): Query<Fresh>,
) -> Response {
    let viewer = match site.viewer(&headers, false, "seats", 0.1, 4.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if !site.owner(viewer.user).await {
        return owners_only(&viewer);
    }
    match site.engine.operator_seats_for_web(user, fresh.fresh).await {
        Ok(seats) => Json(seats).into_response(),
        Err(error) => failure(&error, &viewer.language, "operator seats"),
    }
}

/// 業主與權限 (read-only): the owners' and the engineers' only.
async fn standing_tree(State(site): State<Arc<Site>>, headers: HeaderMap) -> Response {
    let viewer = match site.viewer(&headers, false, "private", 4.0, 20.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if !site.owner(viewer.user).await {
        return owners_only(&viewer);
    }
    match site.engine.standing_for_web(viewer.user).await {
        Ok(tree) => Json(tree).into_response(),
        Err(error) => failure(&error, &viewer.language, "standing"),
    }
}

/// The words for whoever /ai is not open to.
fn ai_closed(viewer: &Viewer) -> Response {
    refuse(
        "forbidden",
        lang::choose(
            &viewer.language,
            "AI 服務只開放給業主；業主在這裡開放後，授權名單上的人也能使用。",
            "AI 服务只开放给业主；业主在这里开放后，授权名单上的人也能使用。",
            "The AI service is the owners'; once they open it, the authorized list may use it too.",
        ),
    )
}
/// AI 服務: as far as it is open to the person (asked anew each time).
async fn ai_view(State(site): State<Arc<Site>>, headers: HeaderMap) -> Response {
    let viewer = match site.viewer(&headers, false, "private", 4.0, 20.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    ai_now(&site, &viewer).await
}
async fn ai_now(site: &Site, viewer: &Viewer) -> Response {
    let engine = &site.engine;
    let access = match engine.ai_access(viewer.user).await {
        Ok(Some(access)) => access,
        Ok(None) => return ai_closed(viewer),
        Err(error) => return failure(&error, &viewer.language, "ai"),
    };
    match engine.ai_for_web(access).await {
        Ok(view) => Json(view).into_response(),
        Err(error) => failure(&error, &viewer.language, "ai"),
    }
}
#[derive(Deserialize)]
struct AiAction {
    revision: i64,
    /// `on`, `off`, `field`, `key`, `clear_key`, `listed_on`, `listed_off`;
    /// 1.1 補五十六: `conn_add` (`value` its format), `conn_remove`.
    action: String,
    /// The connection a key, a clearing or a removal is for (blank: the
    /// first, as before).
    #[serde(default)]
    conn: String,
    #[serde(default)]
    field: String,
    #[serde(default)]
    value: Value,
    #[serde(default)]
    request: String,
}
/// One change of /ai, as the Telegram page makes it; the page as it stands.
async fn ai_change(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Json(action): Json<AiAction>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "ai", 2.0, 10.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let text = |value: &Value| match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(on) => Some(if *on { "1" } else { "0" }.to_owned()),
        Value::Null => Some("-".to_owned()),
        Value::Array(items) => Some(
            items
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(","),
        ),
        _ => None,
    };
    let conn = (!action.conn.is_empty()).then(|| action.conn.clone());
    if conn
        .as_ref()
        .is_some_and(|id| id.len() > 2 || !id.bytes().all(|b| b.is_ascii_digit()))
    {
        return refusal(&viewer.language, "invalid");
    }
    // A template or extra fields run longer than any other field.
    let longest = if ["cbody-", "cextra-", "cheaders-"]
        .iter()
        .any(|p| action.field.starts_with(p))
    {
        4096
    } else {
        1024
    };
    let change = match action.action.as_str() {
        "on" => AiChange::Switch(true),
        "off" => AiChange::Switch(false),
        "clear_key" => AiChange::ClearKey(conn),
        "listed_on" => AiChange::Listed(true),
        "listed_off" => AiChange::Listed(false),
        "conn_add" => match action.value.as_str() {
            Some(format) if format.len() <= 16 => AiChange::AddConnection(format.to_owned()),
            _ => return refusal(&viewer.language, "invalid"),
        },
        "conn_remove" => match conn {
            Some(id) => AiChange::RemoveConnection(id),
            None => return refusal(&viewer.language, "invalid"),
        },
        "key" => match action.value.as_str() {
            Some(key) if key.len() <= 1024 => AiChange::Key(conn, key.to_owned()),
            _ => return refusal(&viewer.language, "invalid"),
        },
        "field" => match text(&action.value) {
            Some(words) if units(&words) <= longest && action.field.len() <= 16 => {
                // An empty field clears what may be cleared, as `-` does.
                let words = if words.trim().is_empty() {
                    "-".to_owned()
                } else {
                    words
                };
                AiChange::Field(action.field.clone(), words)
            }
            _ => return refusal(&viewer.language, "invalid"),
        },
        _ => return refusal(&viewer.language, "invalid"),
    };
    let engine = &site.engine;
    match engine.ai_access(viewer.user).await {
        // The address, the key and the owners' switch are the owners'
        // (the bot asks again inside, as in Telegram).
        Ok(Some(access)) if access != AiAccess::Full && AiAccess::owners_only(&change.action()) => {
            return owners_only(&viewer);
        }
        Ok(Some(_)) => {}
        Ok(None) => return ai_closed(&viewer),
        Err(error) => return failure(&error, &viewer.language, "ai"),
    }
    match engine
        .change_ai_from_web(viewer.user, action.revision, &change, &viewer.language)
        .await
    {
        Ok(added) => {
            // The key itself is never named here.
            tracing::info!(user = viewer.user, action = %action.action, field = %action.field, conn = %action.conn, request = %action.request, "dashboard AI service changed");
            match added {
                None => ai_now(&site, &viewer).await,
                // The page opens the connection it added.
                Some(id) => match engine.ai_access(viewer.user).await {
                    Ok(Some(access)) => match engine.ai_for_web(access).await {
                        Ok(mut view) => {
                            view["added"] = json!(id);
                            Json(view).into_response()
                        }
                        Err(error) => failure(&error, &viewer.language, "ai"),
                    },
                    _ => ai_now(&site, &viewer).await,
                },
            }
        }
        Err(error) => refused(&error, &viewer, "ai change"),
    }
}
#[derive(Deserialize, Default)]
struct Click {
    #[serde(default)]
    request: String,
}
/// 測試連線: every model asked now (it spends the service's quota; the page
/// asks first), one at a time a person; each model's answer.
async fn ai_test(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    body: Option<Json<Click>>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "aitest", 0.05, 2.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let engine = &site.engine;
    match engine.ai_access(viewer.user).await {
        Ok(Some(_)) => {}
        Ok(None) => return ai_closed(&viewer),
        Err(error) => return failure(&error, &viewer.language, "ai test"),
    }
    let key = (engine.tenant.clone(), viewer.user);
    if !PROBING
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(key.clone())
    {
        return refusal(&viewer.language, "busy");
    }
    let tested = tokio::time::timeout(
        PROBE_TIMEOUT,
        engine.probe_from_web(viewer.user, &viewer.language),
    )
    .await;
    PROBING
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&key);
    let request = body.map(|Json(b)| b.request).unwrap_or_default();
    match tested {
        Ok(Ok(results)) => {
            tracing::info!(user = viewer.user, %request, models = results.len(), "dashboard AI test ran");
            Json(json!({"ok": true, "results": results, "at": now()})).into_response()
        }
        Ok(Err(error)) => refused(&error, &viewer, "ai test"),
        Err(_) => refusal(&viewer.language, "upstream"),
    }
}

/// 廣播: the owner's draft and what it would reach (the owners' only).
async fn broadcast_view(State(site): State<Arc<Site>>, headers: HeaderMap) -> Response {
    let viewer = match site.viewer(&headers, false, "private", 4.0, 20.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if !site.owner(viewer.user).await {
        return owners_only(&viewer);
    }
    broadcast_now(&site, &viewer).await
}
async fn broadcast_now(site: &Site, viewer: &Viewer) -> Response {
    match site.engine.broadcast_for_web(viewer.user, now()).await {
        Ok(view) => Json(view).into_response(),
        Err(error) => failure(&error, &viewer.language, "broadcast"),
    }
}
/// The draft's picture, video or GIF, for the page's preview.
async fn broadcast_media(State(site): State<Arc<Site>>, headers: HeaderMap) -> Response {
    let viewer = match site.viewer(&headers, false, "file", 4.0, 20.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if !site.owner(viewer.user).await {
        return owners_only(&viewer);
    }
    let Ok(Some(id)) = site.engine.broadcast_file(viewer.user).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match site.engine.api.download(&id, media::DOWNLOAD_MAX).await {
        Ok(bytes) => media::serve(&bytes, "file"),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}
#[derive(Deserialize)]
struct BroadcastEdit {
    revision: i64,
    #[serde(default)]
    paid: Option<bool>,
    #[serde(default)]
    free: Option<bool>,
    #[serde(default)]
    inactive: Option<bool>,
    /// 💬 私聊過的人 (1.1 補六十五).
    #[serde(default)]
    chatted: Option<bool>,
    /// `{text, entities, upload?, media?: null}`; `null` clears it.
    #[serde(default, deserialize_with = "present")]
    content: Option<Value>,
    /// `[[{text, url}]]`; `null` or `[]` clears them.
    #[serde(default, deserialize_with = "present")]
    buttons: Option<Value>,
    #[serde(default)]
    clear: bool,
}
/// A field sent as `null` is there (`Some(Null)`); one left out is not.
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Ok(Some(Value::deserialize(d)?))
}
/// The draft's file as Telegram names it in a message, kept when only the
/// words change.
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
/// The draft changed (audience, content, buttons, or cleared) as the
/// Telegram page changes it; the page as it stands.
async fn broadcast_edit(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Json(edit): Json<BroadcastEdit>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "broadcast", 2.0, 10.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if !site.owner(viewer.user).await {
        return owners_only(&viewer);
    }
    let engine = &site.engine;
    let person = site.person(viewer.user).await;
    let language = viewer.language.as_str();
    let bad = || refusal(language, "invalid");
    let mut change = DraftEdit {
        paid: edit.paid,
        free: edit.free,
        inactive: edit.inactive,
        chatted: edit.chatted,
        clear: edit.clear,
        ..DraftEdit::default()
    };
    if let Some(content) = &edit.content {
        let input = match content {
            Value::Null => WebInput::text("-"),
            Value::Object(object) => {
                let text = object
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                if units(&text) > TEXT_MAX {
                    return bad();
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
                    Some(token) => match site.upload_of(viewer.user, token, now()) {
                        Some(file) => Some(file),
                        None => {
                            return refuse(
                                "invalid",
                                lang::choose(
                                    language,
                                    "上傳的檔案已經過期，請重新上傳。",
                                    "上传的文件已经过期，请重新上传。",
                                    "The uploaded file has expired; upload it again.",
                                ),
                            );
                        }
                    },
                    None if object.get("media").is_some_and(Value::is_null) => None,
                    // Only the words changed: the file it has stays.
                    None => {
                        let place = crate::bot::broadcast::draft_scope(&engine.tenant, viewer.user);
                        engine
                            .db
                            .settings::<Value>(&place, crate::bot::broadcast::DRAFT)
                            .await
                            .ok()
                            .and_then(|draft| stored_media(&draft["content"]))
                    }
                };
                if text.trim().is_empty() && media.is_none() {
                    WebInput::text("-")
                } else {
                    WebInput {
                        text,
                        entities,
                        media,
                    }
                }
            }
            _ => return bad(),
        };
        match web_message(&person, input) {
            Ok(message) => change.content = Some(message),
            Err(error) => return failure(&error, language, "broadcast message"),
        }
    }
    if let Some(buttons) = &edit.buttons {
        let text = match buttons {
            Value::Null => String::new(),
            Value::Array(rows) => match buttons_text(rows) {
                Some(text) => text,
                None => return bad(),
            },
            _ => return bad(),
        };
        if units(&text) > TEXT_MAX {
            return bad();
        }
        let typed = WebInput::text(if text.is_empty() { "-".into() } else { text });
        match web_message(&person, typed) {
            Ok(message) => change.buttons = Some(message),
            Err(error) => return failure(&error, language, "broadcast buttons"),
        }
    }
    match engine
        .change_broadcast_from_web(viewer.user, edit.revision, &change)
        .await
    {
        Ok(()) => broadcast_now(&site, &viewer).await,
        Err(error) => refused(&error, &viewer, "broadcast edit"),
    }
}
#[derive(Deserialize)]
struct Preview {
    revision: i64,
    /// Also put the message as it goes out into the owner's Telegram chat.
    #[serde(default)]
    telegram: bool,
}
/// 預覽: the Telegram page's checks; the minute to confirm in starts now.
async fn broadcast_preview(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Json(preview): Json<Preview>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "broadcast", 2.0, 10.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if !site.owner(viewer.user).await {
        return owners_only(&viewer);
    }
    match site
        .engine
        .preview_broadcast_from_web(
            viewer.user,
            preview.revision,
            preview.telegram,
            &viewer.language,
            now(),
        )
        .await
    {
        Ok(answer) => {
            if preview.telegram {
                site.wake.notify_one();
            }
            Json(answer).into_response()
        }
        Err(error) => refused(&error, &viewer, "broadcast preview"),
    }
}
#[derive(Deserialize)]
struct Send {
    revision: i64,
    #[serde(default)]
    request: String,
}
/// 確認發送: within a minute of the preview, queued as the Telegram page
/// queues it (one a second, a report after). The same click sent again
/// gets the same answer and queues nothing more.
async fn broadcast_send(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Json(send): Json<Send>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "broadcast", 2.0, 10.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if !site.owner(viewer.user).await {
        return owners_only(&viewer);
    }
    if send.request.len() > 80 {
        return refusal(&viewer.language, "invalid");
    }
    let engine = &site.engine;
    let at = now();
    let click = format!("{}:{}:{}", engine.tenant, viewer.user, send.request);
    if !send.request.is_empty()
        && let Some((_, answer)) = SENT
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&click)
            .cloned()
    {
        return Json(answer).into_response();
    }
    match engine
        .send_broadcast_from_web(viewer.user, send.revision, at)
        .await
    {
        Ok(batch) => {
            site.wake.notify_one();
            tracing::info!(user = viewer.user, batch = %batch.id, recipients = batch.recipients, request = %send.request, "dashboard broadcast queued");
            let answer = json!({"ok": true, "batch": batch});
            if !send.request.is_empty() {
                let mut sent = SENT.lock().unwrap_or_else(|p| p.into_inner());
                sent.retain(|_, (when, _)| at - *when < SENT_KEPT);
                sent.insert(click, (at, answer.clone()));
            }
            Json(answer).into_response()
        }
        Err(error) => refused(&error, &viewer, "broadcast send"),
    }
}

#[derive(Deserialize, Default)]
struct CatalogQuery {
    #[serde(default)]
    chat: Option<i64>,
}
/// 按鈕目錄 (the owners' only): the bot's own screens drawn for the owner,
/// each button with the key its color is kept under; the colors as they
/// stand and the deployment's own.
async fn styles_catalog(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Query(query): Query<CatalogQuery>,
) -> Response {
    let viewer = match site.viewer(&headers, false, "catalog", 1.0, 6.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if !site.owner(viewer.user).await {
        return owners_only(&viewer);
    }
    let engine = &site.engine;
    let pages = match engine
        .button_catalog(viewer.user, query.chat, &viewer.language, now())
        .await
    {
        Ok(pages) => pages,
        Err(error) => return failure(&error, &viewer.language, "button catalog"),
    };
    match style::list(&engine.db, &engine.tenant).await {
        Ok(kept) => Json(json!({
            "pages": pages,
            "styles": kept,
            "default": style::configured(),
        }))
        .into_response(),
        Err(error) => failure(&error, &viewer.language, "button colors"),
    }
}

// ---- 記憶庫 and 按鈕顏色 (10-20's endpoints, moved here unchanged) ----

#[derive(Deserialize)]
struct MemoryQuery {
    /// `ads` (the patterns) or `freed` (the texts freed as mistaken).
    #[serde(default)]
    tab: String,
    #[serde(default)]
    q: String,
    /// `all`, `taught` (by a person) or `learned` (by the AI).
    #[serde(default)]
    kept: String,
    #[serde(default)]
    offset: i64,
}
/// 記憶庫: the patterns (or the freed texts) as kept, searched, newest
/// first, a page at a time; and how many of each there are.
async fn memory_list(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Query(query): Query<MemoryQuery>,
) -> Response {
    let viewer = match site.viewer(&headers, false, "memory", 4.0, 20.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if !site.memory_access(viewer.user).await {
        return refusal(&viewer.language, "memory");
    }
    let (db, tenant) = (&site.engine.db, site.engine.tenant.as_str());
    let q: String = query.q.chars().take(100).collect();
    let offset = query.offset.clamp(0, 100_000);
    let counts = memory::size(db, tenant).await;
    let listed = if query.tab == "freed" {
        memory::list_freed(db, tenant, &q, offset, MEMORY_PAGE)
            .await
            .map(|(total, rows)| {
                let items: Vec<Value> = rows
                    .into_iter()
                    .map(|(text, at)| json!({"pattern": text, "created_at": at}))
                    .collect();
                (total, items)
            })
    } else {
        let kept = match query.kept.as_str() {
            "taught" => memory::Kept::Taught,
            "learned" => memory::Kept::Learned,
            _ => memory::Kept::All,
        };
        memory::list(db, tenant, &q, kept, offset, MEMORY_PAGE)
            .await
            .map(|(total, rows)| {
                let items: Vec<Value> = rows
                    .into_iter()
                    .map(|e| serde_json::to_value(e).unwrap_or(Value::Null))
                    .collect();
                (total, items)
            })
    };
    match (listed, counts) {
        (Ok((total, items)), Ok((ads, freed))) => Json(
            json!({"ok": true, "total": total, "items": items, "offset": offset, "page": MEMORY_PAGE, "counts": {"ads": ads, "freed": freed}}),
        )
        .into_response(),
        (Err(error), _) | (_, Err(error)) => failure(&error, &viewer.language, "memory list"),
    }
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum MemoryAction {
    /// What a pasted ad (`hand: text`) or a combination of words (`hand:
    /// words`) would keep, and whether that can be kept.
    Preview { hand: String, text: String },
    /// Keep it, with why.
    Add {
        hand: String,
        text: String,
        #[serde(default)]
        reason: String,
    },
    /// Forget a pattern.
    Delete { pattern: String },
    /// Take back a text freed as mistaken.
    Unfree { pattern: String },
    /// What the memory makes of a message now (no hit counted).
    Test { text: String },
}
fn refusal_code(refused: memory::Refused) -> &'static str {
    match refused {
        memory::Refused::Short => "short",
        memory::Refused::Words => "words",
        memory::Refused::Long => "long",
        memory::Refused::Freed => "freed",
    }
}
/// 記憶庫: preview, add, delete, take back a freed text, test a message.
/// What changes the memory is on record (`audit_log`, bot-wide, source
/// web): it changes what every group removes at once.
async fn memory_act(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Json(action): Json<MemoryAction>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "memory", 4.0, 20.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let user = viewer.user;
    if !site.memory_access(user).await {
        return refusal(&viewer.language, "memory");
    }
    let (db, tenant) = (&site.engine.db, site.engine.tenant.as_str());
    let place = bot_wide(tenant);
    let hand_of = |hand: &str| {
        if hand == "words" {
            memory::Hand::Words
        } else {
            memory::Hand::Text
        }
    };
    let too_long = |text: &str| text.chars().count() > 4096;
    let result: Result<Value> = async {
        Ok(match action {
            MemoryAction::Preview { hand, text } | MemoryAction::Add { hand, text, .. }
                if too_long(&text) =>
            {
                let _ = (hand, text);
                json!({"ok": false, "code": "long"})
            }
            MemoryAction::Preview { hand, text } => match memory::by_hand(hand_of(&hand), &text) {
                Err(refused) => json!({"ok": false, "code": refusal_code(refused)}),
                Ok((pattern, kind)) => {
                    let freed = memory::freed_in(db, tenant, &text).await?;
                    json!({
                        "ok": !freed,
                        "code": if freed { "freed" } else { "" },
                        "pattern": pattern,
                        "kind": kind,
                        "kept": memory::kept(db, tenant, &pattern).await?,
                    })
                }
            },
            MemoryAction::Add { hand, text, reason } => match memory::by_hand(hand_of(&hand), &text) {
                Err(refused) => json!({"ok": false, "code": refusal_code(refused)}),
                Ok(_) if memory::freed_in(db, tenant, &text).await? => {
                    json!({"ok": false, "code": "freed"})
                }
                Ok((pattern, kind)) => {
                    let _guard = site.engine.gate.read().await;
                    let renewed = memory::teach(db, tenant, &pattern, kind, &reason, now()).await?;
                    audit(&site, &place, user, "memory_added", json!({"pattern": pattern, "kind": kind, "renewed": renewed})).await?;
                    tracing::info!(user, pattern = %pattern, renewed, "memory pattern added on the dashboard");
                    json!({"ok": true, "pattern": pattern, "kind": kind, "renewed": renewed})
                }
            },
            MemoryAction::Delete { pattern } => {
                let _guard = site.engine.gate.read().await;
                let gone = memory::remove(db, tenant, &pattern).await?;
                if gone > 0 {
                    audit(&site, &place, user, "memory_removed", json!({"pattern": pattern})).await?;
                }
                tracing::info!(user, pattern = %pattern, gone, "memory pattern removed on the dashboard");
                json!({"ok": gone > 0, "gone": gone})
            }
            MemoryAction::Unfree { pattern } => {
                let _guard = site.engine.gate.read().await;
                let mark = memory::mark(&pattern);
                let gone = memory::unfree(db, tenant, &[mark.as_str()]).await?;
                if gone > 0 {
                    audit(&site, &place, user, "memory_unfreed", json!({"text": pattern})).await?;
                }
                tracing::info!(user, gone, "memory freed text taken back on the dashboard");
                json!({"ok": gone > 0, "gone": gone})
            }
            MemoryAction::Test { text } => {
                if too_long(&text) {
                    json!({"ok": false, "code": "long"})
                } else {
                    match memory::check(db, tenant, &text).await? {
                        memory::Known::Ad(pattern, reason) => {
                            json!({"ok": true, "result": "ad", "pattern": pattern, "reason": reason})
                        }
                        memory::Known::Freed => json!({"ok": true, "result": "freed"}),
                        memory::Known::Nothing => json!({"ok": true, "result": "nothing"}),
                    }
                }
            }
        })
    }
    .await;
    match result {
        Ok(body) => Json(body).into_response(),
        Err(error) => failure(&error, &viewer.language, "memory action"),
    }
}

/// The owners' button colors, newest first.
async fn styles(State(site): State<Arc<Site>>, headers: HeaderMap) -> Response {
    let viewer = match site.viewer(&headers, false, "style", 4.0, 20.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if !site.owner(viewer.user).await {
        return owners_only(&viewer);
    }
    styles_now(&site, &viewer).await
}
async fn styles_now(site: &Site, viewer: &Viewer) -> Response {
    match style::list(&site.engine.db, &site.engine.tenant).await {
        Ok(kept) => Json(json!({"ok": true, "styles": kept, "default": style::configured()}))
            .into_response(),
        Err(error) => failure(&error, &viewer.language, "button colors"),
    }
}
#[derive(Deserialize)]
struct Choose {
    key: String,
    /// One of Telegram's colors, `none`, or `default` (the deployment's).
    style: String,
    #[serde(default)]
    label: String,
}
/// The kinds of button key `style::key_of` makes.
fn button_key(key: &str) -> bool {
    ["cb:", "start:", "url:", "webapp:", "login:", "dir:"]
        .iter()
        .any(|prefix| key.starts_with(prefix))
        || matches!(key, "copy" | "inline")
}
/// One button's color, chosen by an owner; the colors as they stand.
async fn choose_style(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Json(choose): Json<Choose>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "style", 2.0, 10.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let user = viewer.user;
    if !site.owner(user).await {
        return owners_only(&viewer);
    }
    let choice = match choose.style.as_str() {
        "default" => None,
        other => match style::Choice::parse(other) {
            Some(choice) => Some(choice),
            None => return refusal(&viewer.language, "invalid"),
        },
    };
    if !button_key(&choose.key) {
        return refusal(&viewer.language, "invalid");
    }
    let engine = &site.engine;
    if let Err(error) = style::choose(
        &engine.db,
        &engine.tenant,
        engine.bot_id,
        &choose.key,
        choice,
        &choose.label,
        user,
        now(),
    )
    .await
    {
        if error.to_string() == "按鈕代號無效。" {
            return refusal(&viewer.language, "invalid");
        }
        return failure(&error, &viewer.language, "button color");
    }
    let _ = audit(
        &site,
        &bot_wide(&engine.tenant),
        user,
        "button_style_chosen",
        json!({"key": choose.key, "style": choose.style}),
    )
    .await;
    tracing::info!(user, key = %choose.key, style = %choose.style, "button color chosen");
    styles_now(&site, &viewer).await
}
#[derive(Deserialize)]
struct StylePreview {
    /// A catalog page's code (`home`, `m:welcome`…).
    page: String,
    #[serde(default)]
    chat: Option<i64>,
}
/// 按鈕顏色預覽 (10-26): one catalog page sent to the owner's private chat
/// now, with the colors as they stand; how many buttons Telegram kept
/// colored.
async fn preview_styles(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Json(preview): Json<StylePreview>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "stylepv", 0.2, 3.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if !site.owner(viewer.user).await {
        return owners_only(&viewer);
    }
    if preview.page.is_empty() || preview.page.len() > 64 {
        return refusal(&viewer.language, "invalid");
    }
    match site
        .engine
        .button_preview(
            viewer.user,
            preview.chat,
            &preview.page,
            &viewer.language,
            now(),
        )
        .await
    {
        Ok(answer) => Json(answer).into_response(),
        Err(error) => refused(&error, &viewer, "button color preview"),
    }
}
/// Every button back to the deployment's color.
async fn reset_styles(State(site): State<Arc<Site>>, headers: HeaderMap) -> Response {
    let viewer = match site.viewer(&headers, true, "style", 2.0, 10.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let user = viewer.user;
    if !site.owner(user).await {
        return owners_only(&viewer);
    }
    let engine = &site.engine;
    match style::reset(&engine.db, &engine.tenant, engine.bot_id).await {
        Ok(gone) => {
            let _ = audit(
                &site,
                &bot_wide(&engine.tenant),
                user,
                "button_styles_reset",
                json!({"gone": gone}),
            )
            .await;
            tracing::info!(user, gone, "button colors reset");
        }
        Err(error) => return failure(&error, &viewer.language, "button colors reset"),
    }
    styles_now(&site, &viewer).await
}

/// This area's endpoints, merged into `api::routes`.
pub fn routes() -> Router<Arc<Site>> {
    Router::new()
        .route("/api/p/private/me", get(me))
        .route("/api/p/private/prefs", get(prefs).post(set_prefs))
        .route("/api/p/private/tags", get(tags).post(create_tag))
        .route("/api/p/private/tags/delete", post(delete_tag))
        .route(
            "/api/p/private/operators",
            get(operators_list).post(operators_edit),
        )
        .route("/api/p/private/operators/remove", post(operators_remove))
        .route("/api/p/private/operators/{user}/seats", get(operator_seats))
        .route("/api/p/private/standing", get(standing_tree))
        .route("/api/p/private/ai", get(ai_view).post(ai_change))
        .route("/api/p/private/ai/test", post(ai_test))
        .route(
            "/api/p/private/broadcast",
            get(broadcast_view).post(broadcast_edit),
        )
        .route("/api/p/private/broadcast/media", get(broadcast_media))
        .route("/api/p/private/broadcast/preview", post(broadcast_preview))
        .route("/api/p/private/broadcast/send", post(broadcast_send))
        .route("/api/p/private/styles/catalog", get(styles_catalog))
        .route("/api/memory", get(memory_list).post(memory_act))
        .route("/api/styles", get(styles))
        .route("/api/style", post(choose_style))
        .route("/api/style/preview", post(preview_styles))
        .route("/api/styles/reset", post(reset_styles))
}
