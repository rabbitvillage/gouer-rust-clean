//! 網頁後台的原生 API (10-21, 1.1 補五十五): JSON for the page's own forms.
//!
//! Every endpoint is the bot's own function behind the same guard: who is
//! signed in (`Site::who`), a request that changes something only from the
//! page itself (`Site::page_request`), each person's pace (`Site::allow`),
//! and for a group a view's check (`Engine::require_manage_view`) before
//! anything is read; a change asks the platform live inside the bot's own
//! function. A refusal is `{"error": "<code>", "message": "<words>"}` in the
//! person's language, the bot's own words where it has them
//! (`editor::error_text`), never a Rust error.
//!
//! Areas: `groups` (my groups, a group's overview) and `settings` (any
//! module's fields) here; `content`, `engage`, `cards`, `members`, `admin`
//! and `private` are each area's own (第二階段).
pub mod admin;
pub mod cards;
pub mod content;
pub mod engage;
pub mod groups;
pub mod members;
pub mod private;
pub mod settings;

use super::{Site, UPLOAD_LIMIT, auth, media, mirror, shortcuts};
use crate::{
    bot::{api::ApiError, editor, lang, standing},
    db::now,
    model::{Message, Scope, User},
};
use anyhow::Result;
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

/// How long a file sent from the page waits for the form that uses it, and
/// how many of a person's wait at once.
pub const UPLOAD_SECONDS: i64 = 1800;
pub const UPLOADS_KEPT: usize = 20;

/// The language the page asks for in `x-dashboard-lang` (its own language
/// switch: 简体中文, English or 繁體中文), when it is one the bot speaks.
pub fn page_language(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-dashboard-lang")
        .and_then(|v| v.to_str().ok())
        .filter(|v| matches!(*v, "zh-TW" | "zh-CN" | "en"))
        .map(str::to_owned)
}

/// The person a request is from, in their own language and time zone.
#[derive(Clone, Debug)]
pub struct Viewer {
    pub user: i64,
    pub language: String,
    pub timezone: String,
}

/// The status each refusal code is sent with.
pub fn status_of(code: &str) -> StatusCode {
    match code {
        "signed_out" | "expired" => StatusCode::UNAUTHORIZED,
        "origin" | "forbidden" | "owner" | "memory" => StatusCode::FORBIDDEN,
        "stale" => StatusCode::CONFLICT,
        "busy" => StatusCode::TOO_MANY_REQUESTS,
        "upstream" => StatusCode::BAD_GATEWAY,
        "missing" | "off" => StatusCode::NOT_FOUND,
        "too_large" => StatusCode::PAYLOAD_TOO_LARGE,
        "failed" => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::BAD_REQUEST,
    }
}
/// What the page says for a refusal code when there are no better words.
pub fn said(language: &str, code: &str) -> &'static str {
    let tr =
        |tw: &'static str, cn: &'static str, en: &'static str| lang::choose(language, tw, cn, en);
    match code {
        "signed_out" => tr(
            "請先用 Telegram 登入。",
            "请先用 Telegram 登录。",
            "Sign in with Telegram first.",
        ),
        "expired" => tr(
            "登入連結已失效，請在 Telegram 私聊機器人重新傳 /web。",
            "登录链接已失效，请在 Telegram 私聊机器人重新发 /web。",
            "The sign-in link no longer works; send /web to the bot again.",
        ),
        "origin" => tr(
            "這個請求不是從網頁後台送出的。",
            "这个请求不是从网页后台发出的。",
            "This request did not come from the dashboard.",
        ),
        "forbidden" => tr(
            "只有業主和業主授權的人可以操作機器人。",
            "只有业主和业主授权的人可以操作机器人。",
            "Only the owners and the people they authorized can operate the bot.",
        ),
        "owner" => tr(
            "這一項只有業主可以操作。",
            "这一项只有业主可以操作。",
            "Only the owners can do this.",
        ),
        "memory" => tr(
            "記憶庫只開放給能使用 /ai 的人。",
            "记忆库只开放给能使用 /ai 的人。",
            "The memory is only for those who may use /ai.",
        ),
        "stale" => tr(
            "內容已經改過，請重新載入這一頁。",
            "内容已经改过，请重新加载这一页。",
            "This changed meanwhile; reload the page.",
        ),
        "busy" => tr(
            "操作太頻繁，請稍等一下再試。",
            "操作太频繁，请稍等一下再试。",
            "Too many requests; wait a moment and try again.",
        ),
        "upstream" => tr(
            "Telegram 暫時沒有回應，請稍後再試。",
            "Telegram 暂时没有响应，请稍后再试。",
            "Telegram did not answer; try again shortly.",
        ),
        "missing" => tr("找不到這一項。", "找不到这一项。", "Not found."),
        "off" => tr(
            "這項功能沒有開啟。",
            "这项功能没有开启。",
            "This is not on.",
        ),
        "too_large" => tr(
            "檔案太大（最多 20MB）。",
            "文件太大（最多 20MB）。",
            "The file is too large (20 MB at most).",
        ),
        "failed" => tr(
            "這項操作沒有完成，請稍後再試。",
            "这项操作没有完成，请稍后再试。",
            "That did not go through; please try again.",
        ),
        _ => tr(
            "這個值不能用，請檢查後再試。",
            "这个值不能用，请检查后再试。",
            "This value cannot be used; check it and try again.",
        ),
    }
}
/// A refusal with its own words.
pub fn refuse(code: &str, message: impl Into<String>) -> Response {
    (
        status_of(code),
        Json(json!({"error": code, "message": message.into()})),
    )
        .into_response()
}
/// A refusal with the page's words for its code.
pub fn refusal(language: &str, code: &str) -> Response {
    refuse(code, said(language, code))
}
/// The words the bot refused with that say who may operate it (or where).
const NOT_YOURS: [&str; 3] = [
    "只有業主和業主授權的人可以操作機器人。",
    "此群組或帳號不在本次啟用範圍。",
    "請指定有效群組與管理員。",
];
/// The page's answer to the bot's refusal: no right there (`forbidden`),
/// Telegram not answering (`upstream`), the bot's own words for what is
/// wrong (`invalid`), or, for what is not the person's to know, `failed`.
pub fn failure(error: &anyhow::Error, language: &str, what: &str) -> Response {
    let text = error.to_string();
    if NOT_YOURS.contains(&text.as_str()) {
        return refuse(
            "forbidden",
            editor::error_text(error, language)
                .unwrap_or_else(|| said(language, "forbidden").into()),
        );
    }
    if let Some(words) = editor::error_text(error, language) {
        return refuse("invalid", words);
    }
    if error.downcast_ref::<ApiError>().is_some() {
        tracing::warn!(error = %error, what, "dashboard request: Telegram refused or did not answer");
        return refusal(language, "upstream");
    }
    tracing::error!(error = %error, what, "dashboard request failed");
    refusal(language, "failed")
}

impl Site {
    /// The person a request is from: signed in, and (`changes`) a request
    /// from the page itself, within their pace for `bucket` (`rate` a
    /// second, `burst` at once). The refusal to answer with otherwise.
    pub async fn viewer(
        &self,
        headers: &HeaderMap,
        changes: bool,
        bucket: &str,
        rate: f64,
        burst: f64,
    ) -> Result<Viewer, Response> {
        let chosen = page_language(headers);
        let fallback = || chosen.clone().unwrap_or_else(lang::default_language);
        if changes && !self.page_request(headers) {
            return Err(refusal(&fallback(), "origin"));
        }
        let Some(user) = self.who(headers).await else {
            return Err(refusal(&fallback(), "signed_out"));
        };
        let (language, timezone) = self
            .engine
            .db
            .preferences(&self.engine.tenant, user)
            .await
            .unwrap_or_else(|_| (lang::default_language(), lang::default_timezone()));
        // The page's own language switch (網頁語言, 10-21) outranks the
        // person's bot language, which stays theirs in Telegram.
        let language = chosen.unwrap_or(language);
        if !self.allow(&format!("{bucket}:{user}"), rate, burst) {
            return Err(refusal(&language, "busy"));
        }
        Ok(Viewer {
            user,
            language,
            timezone,
        })
    }
    /// Whether `viewer` may open `chat`'s pages (the bot's own check for a
    /// view, with the cached member records); the refusal otherwise.
    pub async fn group_view(&self, viewer: &Viewer, chat: i64) -> Result<Scope, Response> {
        match self
            .engine
            .require_manage_view(chat, viewer.user, now())
            .await
        {
            Ok(()) => Ok(self.engine.scope(chat)),
            Err(error) => Err(failure(&error, &viewer.language, "group view")),
        }
    }
    /// Keep a file sent from the page for `user`'s form; its token.
    pub fn keep_upload(&self, user: i64, kind: &str, file: Value, at: i64) -> String {
        let token = auth::token();
        let mut uploads = self.uploads.lock().unwrap_or_else(|p| p.into_inner());
        uploads.retain(|_, u| u.expires > at);
        let mut theirs: Vec<(String, i64)> = uploads
            .iter()
            .filter(|(_, u)| u.user == user)
            .map(|(token, u)| (token.clone(), u.expires))
            .collect();
        if theirs.len() >= UPLOADS_KEPT {
            theirs.sort_by_key(|(_, expires)| *expires);
            for (old, _) in theirs.iter().take(theirs.len() + 1 - UPLOADS_KEPT) {
                uploads.remove(old);
            }
        }
        uploads.insert(
            token.clone(),
            Upload {
                user,
                kind: kind.to_owned(),
                file,
                expires: at + UPLOAD_SECONDS,
            },
        );
        token
    }
    /// The file `token` names, when it is `user`'s and still waiting: its
    /// kind (`photo`…) and Telegram's description of it.
    pub fn upload_of(&self, user: i64, token: &str, at: i64) -> Option<(String, Value)> {
        let uploads = self.uploads.lock().unwrap_or_else(|p| p.into_inner());
        uploads
            .get(token)
            .filter(|u| u.user == user && u.expires > at)
            .map(|u| (u.kind.clone(), u.file.clone()))
    }
}

/// A file sent from the page, as Telegram named it (`media::send_as`).
#[derive(Clone, Debug)]
pub struct Upload {
    pub user: i64,
    pub kind: String,
    pub file: Value,
    pub expires: i64,
}

/// What a form sends, as the bot takes a person's message: its words and
/// their formatting, or a file (its kind and Telegram's description) with
/// the words as its caption.
#[derive(Clone, Debug, Default)]
pub struct WebInput {
    pub text: String,
    pub entities: Vec<Value>,
    pub media: Option<(String, Value)>,
}
impl WebInput {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
}
/// The message the person would have sent the bot in their private chat
/// for `input`: number 0 (no message of Telegram's), from them as the bot
/// knows them, now.
pub fn web_message(person: &User, input: WebInput) -> Result<Message> {
    let mut message = json!({
        "message_id": 0,
        "date": now(),
        "chat": {"id": person.id, "type": "private", "first_name": person.first_name, "username": person.username},
        "from": person,
    });
    match input.media {
        Some((kind, file)) => {
            message[kind.as_str()] = file;
            if !input.text.is_empty() {
                message["caption"] = json!(input.text);
                if !input.entities.is_empty() {
                    message["caption_entities"] = json!(input.entities);
                }
            }
        }
        None => {
            message["text"] = json!(input.text);
            if !input.entities.is_empty() {
                message["entities"] = json!(input.entities);
            }
        }
    }
    Ok(serde_json::from_value(message)?)
}
/// Put a change made on the page on record as the bot records its own
/// (`audit_log`), marked as the web's.
pub async fn audit(site: &Site, scope: &Scope, user: i64, action: &str, body: Value) -> Result<()> {
    let mut body = if body.is_object() {
        body
    } else {
        json!({"value": body})
    };
    body["source"] = json!("web");
    site.engine.db.audit(scope, user, action, &body).await
}
/// A person's name as the page shows it: first and last name, else their
/// @username, else their number.
pub fn display_name(person: &User) -> String {
    let name = format!("{} {}", person.first_name, person.last_name)
        .trim()
        .to_owned();
    if !name.is_empty() {
        name
    } else if !person.username.is_empty() {
        format!("@{}", person.username)
    } else {
        person.id.to_string()
    }
}

/// Who is signed in, their language, time zone and what they may open, the
/// bot's name, their pins, and the login widget's bot when it is on; signed
/// out (401), the bot's name and the widget for the sign-in page.
async fn me(State(site): State<Arc<Site>>, headers: HeaderMap) -> Response {
    let engine = &site.engine;
    let widget = site.config.widget.then(|| engine.username.clone());
    let bot = json!({"name": site.bot_name().await, "username": engine.username});
    let viewer = match site.viewer(&headers, false, "me", 5.0, 20.0).await {
        Ok(viewer) => viewer,
        Err(response) if response.status() == StatusCode::UNAUTHORIZED => {
            let language = page_language(&headers).unwrap_or_else(lang::default_language);
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({
                    "error": "signed_out",
                    "message": said(&language, "signed_out"),
                    "bot": bot,
                    "widget": widget,
                    "language": language,
                })),
            )
                .into_response();
        }
        Err(response) => return response,
    };
    let user = viewer.user;
    let person = site.person(user).await;
    let pins = shortcuts::load(&engine.db, &engine.tenant, user)
        .await
        .unwrap_or_default();
    Json(json!({
        "user": {
            "id": user,
            "name": display_name(&person),
            "username": (!person.username.is_empty()).then_some(person.username.as_str()),
        },
        "bot": bot,
        "language": viewer.language,
        "timezone": viewer.timezone,
        "flags": {
            "owner": site.owner(user).await,
            "principal": standing::is_principal(user),
            "ai": site.memory_access(user).await,
            "engineer": standing::is_engineer(user),
        },
        "pins": pins,
        "pins_max": shortcuts::MAX,
        "widget": widget,
        "session_days": site.config.session_days,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct Pins {
    pins: Vec<String>,
}
/// 釘選: the person's whole list of pinned pages, in its new order; what was
/// kept.
async fn pins(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Json(list): Json<Pins>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "pins", 2.0, 10.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if list.pins.len() > 4 * shortcuts::MAX {
        return refusal(&viewer.language, "invalid");
    }
    let engine = &site.engine;
    match shortcuts::save(&engine.db, &engine.tenant, viewer.user, list.pins, now()).await {
        Ok(kept) => {
            tracing::info!(
                user = viewer.user,
                count = kept.len(),
                "dashboard pins saved"
            );
            Json(json!({"ok": true, "pins": kept})).into_response()
        }
        Err(error) => failure(&error, &viewer.language, "pins"),
    }
}

/// 通知抽屜: what the bot sent into the person's Telegram chat while they
/// were on the page, newest first, and how many they have not seen.
async fn notifications(State(site): State<Arc<Site>>, headers: HeaderMap) -> Response {
    let viewer = match site
        .viewer(&headers, false, "notifications", 2.0, 10.0)
        .await
    {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let (items, unread) = mirror::notices(viewer.user);
    Json(json!({"items": items, "unread": unread})).into_response()
}
/// Every notice seen.
async fn notifications_read(State(site): State<Arc<Site>>, headers: HeaderMap) -> Response {
    let viewer = match site
        .viewer(&headers, true, "notifications", 2.0, 10.0)
        .await
    {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    mirror::read(viewer.user);
    Json(json!({"ok": true})).into_response()
}

/// The kinds of file the page sends.
pub const UPLOAD_KINDS: [&str; 6] = ["photo", "video", "animation", "document", "audio", "voice"];
#[derive(Deserialize)]
struct UploadQuery {
    kind: String,
    #[serde(default)]
    name: String,
}
/// A file sent from the page: given to Telegram as the person's own
/// (`media::send_as`, quietly into their private chat and out again), and
/// kept for [`UPLOAD_SECONDS`] under a token the form then sends with the
/// field. Telegram may answer with another kind (a GIF as an animation):
/// the kind it answered is the one given back.
async fn upload(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Query(query): Query<UploadQuery>,
    bytes: Bytes,
) -> Response {
    let viewer = match site.viewer(&headers, true, "upload", 0.2, 4.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if bytes.is_empty() || bytes.len() > UPLOAD_LIMIT {
        return refusal(&viewer.language, "too_large");
    }
    if !UPLOAD_KINDS.contains(&query.kind.as_str()) {
        return refusal(&viewer.language, "invalid");
    }
    let user = viewer.user;
    let sent = {
        // The file passes through the person's own chat: no notice of it.
        let _quiet = mirror::quiet(user);
        media::send_as(&site.engine, user, &query.kind, &query.name, bytes.to_vec()).await
    };
    let (kind, file) = match sent {
        Ok(sent) => sent,
        Err(error) => {
            tracing::warn!(error = %error, user, "dashboard upload refused by the platform");
            return refuse(
                "upstream",
                lang::choose(
                    &viewer.language,
                    "Telegram 沒有收下這個檔案。請確認你在 Telegram 對機器人按過「開始」，檔案格式也正確，再試一次。",
                    "Telegram 没有收下这个文件。请确认你在 Telegram 对机器人按过「开始」，文件格式也正确，再试一次。",
                    "Telegram did not take the file. Make sure you have started the bot in Telegram and the file is of the right kind, then try again.",
                ),
            );
        }
    };
    let token = site.keep_upload(user, &kind, file, now());
    tracing::info!(user, kind = %kind, "dashboard file kept for a form");
    Json(json!({"token": token, "kind": kind})).into_response()
}

/// The native API: the shared endpoints and every area's.
pub fn routes() -> Router<Arc<Site>> {
    Router::new()
        .route("/api/me", get(me))
        .route("/api/pins", post(pins))
        .route("/api/notifications", get(notifications))
        .route("/api/notifications/read", post(notifications_read))
        .route(
            "/api/upload",
            post(upload).layer(DefaultBodyLimit::max(UPLOAD_LIMIT)),
        )
        .merge(groups::routes())
        .merge(settings::routes())
        .merge(content::routes())
        .merge(engage::routes())
        .merge(cards::routes())
        .merge(members::routes())
        .merge(admin::routes())
        .merge(private::routes())
}
