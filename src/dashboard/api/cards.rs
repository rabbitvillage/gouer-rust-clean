//! 網頁後台「E 名片」區 (10-21, 1.1 補五十五): 名片呼叫名單, the 尊貴 and 普通
//! lists with their titles, the artwork of each layout with the built-in
//! gallery, and a card drawn on the spot for the page (a JPEG shown in the
//! page; nothing queued, nothing sent to Telegram).
//!
//! Reading is for whoever may open the group's pages (`Site::group_view`);
//! every change is the Telegram menus' own (`bot::cards`, through
//! `bot::web_cards`), which asks the platform live whether the person may
//! change the group (`require_manage`) and keeps the same records, marked
//! `source: web`. Paths (all under this area's own `cards`):
//!
//! | 方法 | 路徑 | 作用 |
//! |---|---|---|
//! | GET  | `/api/g/{chat}/cards/callers` | 呼叫名單 |
//! | POST | `/api/g/{chat}/cards/callers/add` | `{text, request}` 新增（使用者編號或 @用戶名） |
//! | POST | `/api/g/{chat}/cards/callers/remove` | `{users: [id], request}` 移除 |
//! | GET  | `/api/g/{chat}/cards/vip` | 尊貴名單與頭銜（含 revision） |
//! | POST | `/api/g/{chat}/cards/vip/apply` | `{text, request}` 設為尊貴／頭銜，逐行結果 |
//! | POST | `/api/g/{chat}/cards/vip/remove` | `{members: [{user, revision}], request}` 設為普通 |
//! | GET  | `/api/g/{chat}/cards/regular` | 普通名單與普通頭銜 |
//! | POST | `/api/g/{chat}/cards/regular/apply` | `{text, request}` 設為普通／頭銜，逐行結果 |
//! | POST | `/api/g/{chat}/cards/regular/remove` | `{users: [id], request}` 移出普通名單 |
//! | GET  | `/api/g/{chat}/cards/art/{style}` | 版式素材、底圖來源、內建底圖庫 |
//! | GET  | `/api/g/{chat}/cards/art/{style}/file/{kind}` | 本群的底圖或前景框圖檔 |
//! | POST | `/api/g/{chat}/cards/art/{style}/file/{kind}` | 圖檔本身（≤2MB）上傳成底圖或前景框 |
//! | POST | `/api/g/{chat}/cards/art/{style}/remove` | `{kind, request}` 移除底圖或前景框 |
//! | POST | `/api/g/{chat}/cards/art/{style}/preset` | `{index, request}` 套用內建底圖（0＝原圖）；`{upload, request}` 套用底圖庫的自訂圖 |
//! | GET  | `/api/g/{chat}/cards/art/{style}/upload/{id}` | 底圖庫的自訂圖（所有群共用，1.1 補六十） |
//! | POST | `/api/g/{chat}/cards/art/{style}/upload/{id}/remove` | `{request}` 把自訂圖從底圖庫刪除（上傳者或業主） |
//! | GET  | `/api/g/{chat}/cards/preview?vip=&style=&member=` | 名片即時預覽（JPEG） |
//! | GET  | `/api/p/cards/gallery/{style}/{index}` | 內建底圖庫的圖（0＝內建預設） |
use super::{Viewer, failure, refusal, refuse};
use crate::{
    bot::{
        cards::{self, CallersAdded},
        editor, lang,
        web_cards::{self, ART_MAX_BYTES, NotListed, Removed},
    },
    dashboard::{ACTION_TIMEOUT, Site, media},
    db::now,
};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::json;
use std::{future::Future, sync::Arc};

/// The most members one removal names (a list's whole page, and more).
const REMOVE_MAX: usize = 1000;
/// The longest typed input (50 lines of a member and a title each).
const INPUT_MAX: usize = 8192;

/// The person, for reading a group's cards: signed in, and allowed to open
/// its pages.
async fn reader(
    site: &Site,
    headers: &HeaderMap,
    chat: i64,
    bucket: &str,
    rate: f64,
    burst: f64,
) -> Result<Viewer, Response> {
    let viewer = site.viewer(headers, false, bucket, rate, burst).await?;
    site.group_view(&viewer, chat).await?;
    Ok(viewer)
}
/// The person, for changing a group's cards: a request from the page itself,
/// signed in, within their pace, and allowed to open the group's pages (the
/// change itself then asks the platform live).
async fn writer(site: &Site, headers: &HeaderMap, chat: i64) -> Result<Viewer, Response> {
    let viewer = site.viewer(headers, true, "cards", 2.0, 12.0).await?;
    site.group_view(&viewer, chat).await?;
    Ok(viewer)
}
/// A change, within the time the page waits for one.
async fn timed<T>(
    viewer: &Viewer,
    what: &str,
    work: impl Future<Output = anyhow::Result<T>>,
) -> Result<T, Response> {
    match tokio::time::timeout(ACTION_TIMEOUT, work).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(failure(&error, &viewer.language, what)),
        Err(_) => {
            tracing::error!(user = viewer.user, what, "dashboard cards change timed out");
            Err(refusal(&viewer.language, "upstream"))
        }
    }
}
/// The page's words for a request it should never send.
fn bad_request(language: &str) -> Response {
    refuse(
        "invalid",
        lang::choose(
            language,
            "這個請求的格式不對，請重新整理頁面再試。",
            "这个请求的格式不对，请刷新页面再试。",
            "This request is malformed; reload the page and try again.",
        ),
    )
}
/// The refusal for a click's id the page would never send (`web:<uuid>`).
fn odd_request(request: &str, language: &str) -> Option<Response> {
    (request.len() > 80).then(|| bad_request(language))
}
/// A picture for the page, kept by the browser as long as its address (the
/// address changes with the picture).
fn picture(bytes: &[u8], name: &str) -> Response {
    media::serve(bytes, name)
}
/// A card drawn now: shown in the page, never kept.
fn fresh_jpeg(bytes: Vec<u8>) -> Response {
    let mut response = (StatusCode::OK, bytes).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("inline; filename=\"card.jpg\""),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    response
}

// ------------------------------------------------------------- callers ---

/// 名片呼叫名單.
async fn callers(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
) -> Response {
    let viewer = match reader(&site, &headers, chat, "cards", 5.0, 30.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    match site.engine.web_card_callers(chat).await {
        Ok(view) => Json(view).into_response(),
        Err(error) => failure(&error, &viewer.language, "card callers"),
    }
}

#[derive(Deserialize)]
struct Typed {
    #[serde(default)]
    text: String,
    #[serde(default)]
    request: String,
}
/// 名片呼叫名單 新增: user ids or @usernames, several at once; one that
/// names nobody the bot knows adds nobody (as in Telegram).
async fn callers_add(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(typed): Json<Typed>,
) -> Response {
    let viewer = match writer(&site, &headers, chat).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let language = viewer.language.clone();
    if let Some(response) = odd_request(&typed.request, &language) {
        return response;
    }
    if typed.text.chars().count() > INPUT_MAX {
        return bad_request(&language);
    }
    let added = match timed(
        &viewer,
        "card callers add",
        site.engine.web_add_callers(chat, viewer.user, &typed.text),
    )
    .await
    {
        Ok(added) => added,
        Err(response) => return response,
    };
    match added {
        CallersAdded::Added { added, count } => {
            tracing::info!(user = viewer.user, chat, added = added.len(), request = %typed.request, "dashboard card callers added");
            Json(json!({"ok": true, "added": added, "count": count})).into_response()
        }
        CallersAdded::Nothing => refuse(
            "invalid",
            lang::choose(
                &language,
                "請填使用者編號或 @用戶名，可以一次填多個。",
                "请填用户编号或 @用户名，可以一次填多个。",
                "Enter user IDs or @usernames, several at once if you like.",
            ),
        ),
        CallersAdded::Unknown(unknown) => {
            let list = unknown.join(if language == "en" { ", " } else { "、" });
            let message = match language.as_str() {
                "en" => format!(
                    "Not found: {list}. An @username works once that member has posted in a group with the bot; a user ID always works. Nobody was added."
                ),
                "zh-CN" => format!(
                    "找不到：{list}（@用户名要对方先在有机器人的群里发过言；也可以改填用户编号）。这次没有加入任何人。"
                ),
                _ => format!(
                    "找不到：{list}（@用戶名要對方先在有機器人的群裡發過言；也可以改填使用者編號）。這次沒有加入任何人。"
                ),
            };
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "invalid", "message": message, "unknown": unknown})),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
struct Members {
    #[serde(default)]
    users: Vec<i64>,
    #[serde(default)]
    request: String,
}
/// 名片呼叫名單 移除 (one, or the rows chosen).
async fn callers_remove(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(members): Json<Members>,
) -> Response {
    let viewer = match writer(&site, &headers, chat).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if let Some(response) = odd_request(&members.request, &viewer.language) {
        return response;
    }
    if members.users.is_empty() || members.users.len() > REMOVE_MAX {
        return bad_request(&viewer.language);
    }
    match timed(
        &viewer,
        "card callers remove",
        site.engine
            .web_remove_callers(chat, viewer.user, &members.users),
    )
    .await
    {
        Ok(count) => {
            tracing::info!(user = viewer.user, chat, removed = members.users.len(), request = %members.request, "dashboard card callers removed");
            Json(json!({"ok": true, "count": count})).into_response()
        }
        Err(response) => response,
    }
}

// ----------------------------------------------------------- the lists ---

/// 尊貴名單.
async fn vip(State(site): State<Arc<Site>>, headers: HeaderMap, Path(chat): Path<i64>) -> Response {
    let viewer = match reader(&site, &headers, chat, "cards", 5.0, 30.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    match site.engine.web_card_vip(chat, &viewer.language).await {
        Ok(view) => Json(view).into_response(),
        Err(error) => failure(&error, &viewer.language, "card vip"),
    }
}
/// 普通名單.
async fn regular(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
) -> Response {
    let viewer = match reader(&site, &headers, chat, "cards", 5.0, 30.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    match site.engine.web_card_regular(chat, &viewer.language).await {
        Ok(view) => Json(view).into_response(),
        Err(error) => failure(&error, &viewer.language, "card regular"),
    }
}
/// The page's words when nothing was typed.
fn nothing_typed(language: &str) -> Response {
    refuse(
        "invalid",
        lang::choose(
            language,
            "請填「@用戶名」或「@用戶名 頭銜」（也可以用使用者編號），每行一筆。",
            "请填“@用户名”或“@用户名 头衔”（也可以用用户编号），每行一笔。",
            "Enter \"@username\" or \"@username title\" (or a user ID), one per line.",
        ),
    )
}
/// 设为尊贵／设置头衔: lines typed on the page, each applied as in Telegram;
/// the result line by line.
async fn vip_apply(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(typed): Json<Typed>,
) -> Response {
    let viewer = match writer(&site, &headers, chat).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if let Some(response) = odd_request(&typed.request, &viewer.language) {
        return response;
    }
    if typed.text.chars().count() > INPUT_MAX {
        return bad_request(&viewer.language);
    }
    match timed(
        &viewer,
        "card vip apply",
        site.engine
            .web_apply_titles(chat, viewer.user, &typed.text, &viewer.language, now()),
    )
    .await
    {
        Ok(Some(mut report)) => {
            tracing::info!(user = viewer.user, chat, request = %typed.request, "dashboard card titles applied");
            report["ok"] = json!(true);
            Json(report).into_response()
        }
        Ok(None) => nothing_typed(&viewer.language),
        Err(response) => response,
    }
}
/// 设为普通: likewise.
async fn regular_apply(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(typed): Json<Typed>,
) -> Response {
    let viewer = match writer(&site, &headers, chat).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if let Some(response) = odd_request(&typed.request, &viewer.language) {
        return response;
    }
    if typed.text.chars().count() > INPUT_MAX {
        return bad_request(&viewer.language);
    }
    match timed(
        &viewer,
        "card regular apply",
        site.engine
            .web_apply_normal(chat, viewer.user, &typed.text, &viewer.language),
    )
    .await
    {
        Ok(Some(mut report)) => {
            tracing::info!(user = viewer.user, chat, request = %typed.request, "dashboard card regulars applied");
            report["ok"] = json!(true);
            Json(report).into_response()
        }
        Ok(None) => nothing_typed(&viewer.language),
        Err(response) => response,
    }
}

#[derive(Deserialize)]
struct Entry {
    user: i64,
    revision: i64,
}
#[derive(Deserialize)]
struct Entries {
    #[serde(default)]
    members: Vec<Entry>,
    #[serde(default)]
    request: String,
}
/// What a removal did; `stale` (409) when nothing was removed because every
/// member changed since the page was drawn.
fn removed(language: &str, removed: Removed) -> Response {
    if removed.done.is_empty() && !removed.skipped.is_empty() {
        return refuse(
            "stale",
            lang::choose(
                language,
                "名單已經改過（這些成員剛被改動或已不在名單上），沒有變更任何東西。請重新載入後再操作。",
                "名单已经改过（这些成员刚被改动或已不在名单上），没有变更任何东西。请重新加载后再操作。",
                "The list changed meanwhile (these members were just changed or are gone), so nothing changed. Reload and try again.",
            ),
        );
    }
    Json(json!({"ok": true, "done": removed.done, "skipped": removed.skipped})).into_response()
}
/// 设为普通 from the 尊貴 list: each member with the `revision` the list
/// showed; a member changed since is left as they are.
async fn vip_remove(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(entries): Json<Entries>,
) -> Response {
    let viewer = match writer(&site, &headers, chat).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if let Some(response) = odd_request(&entries.request, &viewer.language) {
        return response;
    }
    if entries.members.is_empty() || entries.members.len() > REMOVE_MAX {
        return bad_request(&viewer.language);
    }
    let members: Vec<(i64, i64)> = entries
        .members
        .iter()
        .map(|e| (e.user, e.revision))
        .collect();
    match timed(
        &viewer,
        "card vip remove",
        site.engine.web_make_regular(chat, viewer.user, &members),
    )
    .await
    {
        Ok(done) => {
            tracing::info!(user = viewer.user, chat, removed = done.done.len(), skipped = done.skipped.len(), request = %entries.request, "dashboard card vip made regular");
            removed(&viewer.language, done)
        }
        Err(response) => response,
    }
}
/// Off the 普通 list.
async fn regular_remove(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(members): Json<Members>,
) -> Response {
    let viewer = match writer(&site, &headers, chat).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if let Some(response) = odd_request(&members.request, &viewer.language) {
        return response;
    }
    if members.users.is_empty() || members.users.len() > REMOVE_MAX {
        return bad_request(&viewer.language);
    }
    match timed(
        &viewer,
        "card regular remove",
        site.engine
            .web_remove_regulars(chat, viewer.user, &members.users),
    )
    .await
    {
        Ok(done) => {
            tracing::info!(user = viewer.user, chat, removed = done.done.len(), request = %members.request, "dashboard card regulars removed");
            removed(&viewer.language, done)
        }
        Err(response) => response,
    }
}

// ------------------------------------------------------------- artwork ---

/// One layout's artwork and the gallery.
async fn art(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, style)): Path<(i64, String)>,
) -> Response {
    let viewer = match reader(&site, &headers, chat, "cards", 5.0, 30.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    match site
        .engine
        .web_card_art(
            chat,
            &style,
            &viewer.language,
            (viewer.user, &viewer.timezone),
        )
        .await
    {
        Ok(view) => Json(view).into_response(),
        Err(error) => failure(&error, &viewer.language, "card art"),
    }
}
/// The group's background or overlay of a layout, as stored.
async fn art_file(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, style, kind)): Path<(i64, String, String)>,
) -> Response {
    if let Err(response) = reader(&site, &headers, chat, "file", 10.0, 40.0).await {
        return response;
    }
    match site.engine.web_card_art_file(chat, &style, &kind).await {
        Ok(Some(bytes)) => picture(&bytes, &format!("{style}-{kind}")),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}
/// A picture sent from the page as a layout's background (cut to the
/// layout's size, kept as JPEG) or overlay (transparency kept): its bytes
/// as they are, at most 2MB.
async fn art_upload(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, style, kind)): Path<(i64, String, String)>,
    bytes: Bytes,
) -> Response {
    let viewer = match site.viewer(&headers, true, "card_upload", 0.5, 8.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if let Err(response) = site.group_view(&viewer, chat).await {
        return response;
    }
    if bytes.is_empty() || !matches!(kind.as_str(), "background" | "overlay") {
        return bad_request(&viewer.language);
    }
    if bytes.len() > ART_MAX_BYTES {
        let error = anyhow::anyhow!("素材需在 2MB 以內。");
        return refuse(
            "too_large",
            editor::error_text(&error, &viewer.language).unwrap_or_else(|| error.to_string()),
        );
    }
    let size = bytes.len();
    match timed(
        &viewer,
        "card art upload",
        site.engine
            .web_store_artwork(chat, viewer.user, &style, &kind, &bytes, now()),
    )
    .await
    {
        Ok(()) => {
            tracing::info!(user = viewer.user, chat, style = %style, kind = %kind, bytes = size, "dashboard card artwork stored");
            art(State(site), headers, Path((chat, style))).await
        }
        Err(response) => response,
    }
}

#[derive(Deserialize)]
struct Kind {
    kind: String,
    #[serde(default)]
    request: String,
}
/// A layout's background or overlay removed (the built-in one shows).
async fn art_remove(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, style)): Path<(i64, String)>,
    Json(body): Json<Kind>,
) -> Response {
    let viewer = match writer(&site, &headers, chat).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if let Some(response) = odd_request(&body.request, &viewer.language) {
        return response;
    }
    match timed(
        &viewer,
        "card art remove",
        site.engine
            .web_remove_artwork(chat, viewer.user, &style, &body.kind),
    )
    .await
    {
        Ok(()) => {
            tracing::info!(user = viewer.user, chat, style = %style, kind = %body.kind, request = %body.request, "dashboard card artwork removed");
            art(State(site), headers, Path((chat, style))).await
        }
        Err(response) => response,
    }
}

#[derive(Deserialize)]
struct Pick {
    #[serde(default)]
    index: usize,
    /// A shared upload's id (1.1 補六十), in place of `index`.
    #[serde(default)]
    upload: String,
    #[serde(default)]
    request: String,
}
/// 內建底圖庫: a pick for the whole group (0 the built-in default), or one
/// of the shared uploads by its id.
async fn art_preset(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, style)): Path<(i64, String)>,
    Json(pick): Json<Pick>,
) -> Response {
    let viewer = match writer(&site, &headers, chat).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if let Some(response) = odd_request(&pick.request, &viewer.language) {
        return response;
    }
    let applied = if pick.upload.is_empty() {
        if web_cards::gallery_picture(&style, pick.index).is_none() {
            return refusal(&viewer.language, "missing");
        }
        timed(
            &viewer,
            "card art preset",
            site.engine.web_apply_preset(
                chat,
                viewer.user,
                &style,
                pick.index,
                &viewer.language,
                now(),
            ),
        )
        .await
    } else {
        if !cards::is_upload_id(&pick.upload) {
            return bad_request(&viewer.language);
        }
        timed(
            &viewer,
            "card art upload pick",
            site.engine.web_apply_upload(
                chat,
                viewer.user,
                &style,
                &pick.upload,
                &viewer.language,
                now(),
            ),
        )
        .await
    };
    match applied {
        Ok(name) => {
            tracing::info!(user = viewer.user, chat, style = %style, index = pick.index, upload = %pick.upload, request = %pick.request, "dashboard card gallery picked");
            match site
                .engine
                .web_card_art(
                    chat,
                    &style,
                    &viewer.language,
                    (viewer.user, &viewer.timezone),
                )
                .await
            {
                Ok(mut view) => {
                    view["applied"] = json!(name);
                    Json(view).into_response()
                }
                Err(error) => failure(&error, &viewer.language, "card art"),
            }
        }
        Err(response) => response,
    }
}
/// A shared gallery upload's picture (1.1 補六十), for whoever may open
/// this group's pages (the gallery is the same for every group).
async fn upload_file(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, style, id)): Path<(i64, String, String)>,
) -> Response {
    if let Err(response) = reader(&site, &headers, chat, "file", 10.0, 40.0).await {
        return response;
    }
    match site.engine.web_gallery_upload(&style, &id).await {
        Ok(Some(bytes)) => picture(&bytes, &format!("{style}-upload-{id}")),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}
#[derive(Deserialize)]
struct Plain {
    #[serde(default)]
    request: String,
}
/// A shared upload taken out of the gallery (its uploader, or the bot's
/// owners); groups using it keep their background.
async fn upload_remove(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, style, id)): Path<(i64, String, String)>,
    Json(body): Json<Plain>,
) -> Response {
    let viewer = match writer(&site, &headers, chat).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if let Some(response) = odd_request(&body.request, &viewer.language) {
        return response;
    }
    if !cards::is_upload_id(&id) {
        return bad_request(&viewer.language);
    }
    match timed(
        &viewer,
        "card gallery upload remove",
        site.engine
            .web_remove_upload(chat, viewer.user, &style, &id),
    )
    .await
    {
        Ok(removed) => {
            tracing::info!(user = viewer.user, chat, style = %style, upload = %id, removed, request = %body.request, "dashboard card gallery upload removed");
            match site
                .engine
                .web_card_art(
                    chat,
                    &style,
                    &viewer.language,
                    (viewer.user, &viewer.timezone),
                )
                .await
            {
                Ok(mut view) => {
                    view["removed"] = json!(removed);
                    Json(view).into_response()
                }
                Err(error) => failure(&error, &viewer.language, "card art"),
            }
        }
        Err(response) => response,
    }
}
/// A picture of the built-in gallery (0 the built-in default): the same
/// for every group, for whoever is signed in.
async fn gallery(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((style, index)): Path<(String, usize)>,
) -> Response {
    if let Err(response) = site.viewer(&headers, false, "file", 10.0, 40.0).await {
        return response;
    }
    match web_cards::gallery_picture(&style, index) {
        Some(bytes) => picture(bytes, &format!("{style}-{index}")),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

// ------------------------------------------------------------- preview ---

#[derive(Deserialize)]
struct PreviewQuery {
    #[serde(default)]
    vip: bool,
    #[serde(default)]
    style: Option<String>,
    #[serde(default)]
    member: Option<i64>,
}
/// 名片即時預覽: a card drawn now for the page — the viewer's own (普通, or
/// 尊貴 with `vip`), or a listed member's (`member`), in the group's layout
/// or in `style` — as JPEG; nothing is queued or sent.
async fn preview(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Query(query): Query<PreviewQuery>,
) -> Response {
    let viewer = match reader(&site, &headers, chat, "card_preview", 1.0, 10.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let person = site.person(viewer.user).await;
    let drawn = tokio::time::timeout(
        ACTION_TIMEOUT,
        site.engine.web_card_preview(
            chat,
            &person,
            query.member,
            query.vip,
            query.style.as_deref().filter(|s| !s.is_empty()),
            now(),
        ),
    )
    .await;
    match drawn {
        Ok(Ok(jpeg)) => fresh_jpeg(jpeg),
        Ok(Err(error)) if error.is::<NotListed>() => refuse(
            "missing",
            lang::choose(
                &viewer.language,
                "這位成員不在本群的尊貴或普通名單。",
                "这位成员不在本群的尊贵或普通名单。",
                "This member is on neither of this group's lists.",
            ),
        ),
        Ok(Err(error)) => failure(&error, &viewer.language, "card preview"),
        Err(_) => refusal(&viewer.language, "upstream"),
    }
}

/// This area's endpoints, merged into `api::routes`.
pub fn routes() -> Router<Arc<Site>> {
    Router::new()
        .route("/api/g/{chat}/cards/callers", get(callers))
        .route("/api/g/{chat}/cards/callers/add", post(callers_add))
        .route("/api/g/{chat}/cards/callers/remove", post(callers_remove))
        .route("/api/g/{chat}/cards/vip", get(vip))
        .route("/api/g/{chat}/cards/vip/apply", post(vip_apply))
        .route("/api/g/{chat}/cards/vip/remove", post(vip_remove))
        .route("/api/g/{chat}/cards/regular", get(regular))
        .route("/api/g/{chat}/cards/regular/apply", post(regular_apply))
        .route("/api/g/{chat}/cards/regular/remove", post(regular_remove))
        .route("/api/g/{chat}/cards/art/{style}", get(art))
        .route(
            "/api/g/{chat}/cards/art/{style}/file/{kind}",
            get(art_file)
                .post(art_upload)
                .layer(DefaultBodyLimit::max(ART_MAX_BYTES + 64 * 1024)),
        )
        .route("/api/g/{chat}/cards/art/{style}/remove", post(art_remove))
        .route("/api/g/{chat}/cards/art/{style}/preset", post(art_preset))
        .route(
            "/api/g/{chat}/cards/art/{style}/upload/{id}",
            get(upload_file),
        )
        .route(
            "/api/g/{chat}/cards/art/{style}/upload/{id}/remove",
            post(upload_remove),
        )
        .route("/api/g/{chat}/cards/preview", get(preview))
        .route("/api/p/cards/gallery/{style}/{index}", get(gallery))
}
