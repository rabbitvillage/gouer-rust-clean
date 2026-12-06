//! 網頁後台「成員與紀錄」(1.1 補五十五, F 成員): the member list and a
//! member's card with the member panel's actions (proposed, then confirmed
//! or cancelled, as there; the jobs' progress polled), the person's own
//! actions (我的操作紀錄), 處置紀錄 narrowed by member, action, source and
//! time, 警告紀錄 with 撤銷一次, who the records say is banned, and the
//! shared blacklist entries of the group. Every one is the bot's own
//! function (`bot::web_members`) behind the shared guard (`Site::viewer`,
//! `Site::group_view`); a change also takes the policy gate inside it.
//!
//! Paths: `/api/g/{chat}/members…`, `/api/g/{chat}/member-…`,
//! `/api/g/{chat}/modlog`, `/api/g/{chat}/warnings…`.
use super::{Viewer, failure, refusal, refuse};
use crate::{
    bot::modlog as bot_modlog,
    dashboard::{ACTION_TIMEOUT, Site},
    db::now,
    moderation::modlog::{ACTIONS, Filter, SOURCES},
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use std::{future::Future, sync::Arc};

/// The most records one page of 處置紀錄 asks for (the export reads pages
/// of this many).
pub const MODLOG_PAGE_MAX: i64 = 100;

/// A view's guard: signed in, within the person's pace, and (`chat`) one of
/// the groups they may open.
async fn view(
    site: &Site,
    headers: &HeaderMap,
    chat: i64,
    bucket: &str,
) -> Result<Viewer, Response> {
    let viewer = site.viewer(headers, false, bucket, 5.0, 30.0).await?;
    site.group_view(&viewer, chat).await?;
    Ok(viewer)
}
/// A change's guard: from the page itself, signed in, within the person's
/// pace, one of their groups (each change asks the platform live itself).
async fn change(
    site: &Site,
    headers: &HeaderMap,
    chat: i64,
    bucket: &str,
) -> Result<Viewer, Response> {
    let viewer = site.viewer(headers, true, bucket, 2.0, 12.0).await?;
    site.group_view(&viewer, chat).await?;
    Ok(viewer)
}
/// The bot's answer within [`ACTION_TIMEOUT`] (a live check that hangs is
/// Telegram not answering).
async fn timed<T>(
    viewer: &Viewer,
    what: &str,
    work: impl Future<Output = anyhow::Result<T>>,
) -> Result<T, Response> {
    match tokio::time::timeout(ACTION_TIMEOUT, work).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(failure(&error, &viewer.language, what)),
        Err(_) => {
            tracing::error!(
                user = viewer.user,
                what,
                "dashboard member request timed out"
            );
            Err(refusal(&viewer.language, "upstream"))
        }
    }
}
/// A click's own id (`web:<uuid>`, the same when it is sent again); `None`
/// for anything else.
fn request_of(request: &str) -> Option<String> {
    let request = request.trim();
    (request.starts_with("web:")
        && (8..=80).contains(&request.len())
        && request[4..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    .then(|| request.to_owned())
}

#[derive(Deserialize, Default)]
struct ListQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    page: i64,
}
/// 成員: the people the bot has seen in the group, searched, a page.
async fn members(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Query(query): Query<ListQuery>,
) -> Response {
    let viewer = match view(&site, &headers, chat, "members").await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    match timed(
        &viewer,
        "members",
        site.engine
            .web_members(chat, viewer.user, &query.q, query.page, &viewer.language),
    )
    .await
    {
        Ok(list) => Json(list).into_response(),
        Err(response) => response,
    }
}
/// One member's card: who, their status, the actions that apply, their
/// warnings, points and latest records.
async fn member(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, user)): Path<(i64, i64)>,
) -> Response {
    let viewer = match view(&site, &headers, chat, "member").await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    match timed(
        &viewer,
        "member",
        site.engine
            .web_member(chat, viewer.user, user, &viewer.language),
    )
    .await
    {
        Ok(card) => Json(card).into_response(),
        Err(response) => response,
    }
}

#[derive(Deserialize)]
struct Proposal {
    kind: String,
    #[serde(default)]
    seconds: i64,
    #[serde(default)]
    request: String,
}
/// A member action chosen on the page, recorded for the person to confirm
/// (nothing is queued yet); the record as the page shows it.
async fn propose(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, user)): Path<(i64, i64)>,
    Json(proposal): Json<Proposal>,
) -> Response {
    let viewer = match change(&site, &headers, chat, "member-action").await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let Some(request) = request_of(&proposal.request) else {
        return refusal(&viewer.language, "invalid");
    };
    let at = now();
    let engine = &site.engine;
    let item = match timed(
        &viewer,
        "member proposal",
        engine.web_member_propose(
            chat,
            viewer.user,
            user,
            &proposal.kind,
            proposal.seconds,
            &request,
            at,
        ),
    )
    .await
    {
        Ok(item) => item,
        Err(response) => return response,
    };
    tracing::info!(user = viewer.user, chat, target = user, kind = %item.kind, id = %item.id, "dashboard member action proposed");
    match engine.web_action_json(&item, &viewer.language, at).await {
        Ok(item) => Json(item).into_response(),
        Err(error) => failure(&error, &viewer.language, "member action"),
    }
}

#[derive(Deserialize, Default)]
struct PageQuery {
    #[serde(default)]
    page: i64,
}
/// 我的操作紀錄: the person's member actions in the group.
async fn history(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Query(query): Query<PageQuery>,
) -> Response {
    let viewer = match view(&site, &headers, chat, "member-history").await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if !(0..=1000).contains(&query.page) {
        return refusal(&viewer.language, "invalid");
    }
    match timed(
        &viewer,
        "member history",
        site.engine
            .web_member_history(chat, viewer.user, query.page as usize, &viewer.language),
    )
    .await
    {
        Ok(list) => Json(list).into_response(),
        Err(response) => response,
    }
}
/// One of the person's member actions: its state and its jobs' (the page
/// asks again while they run).
async fn action(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, id)): Path<(i64, String)>,
) -> Response {
    let viewer = match site
        .viewer(&headers, false, "member-status", 4.0, 30.0)
        .await
    {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let engine = &site.engine;
    let item = match timed(
        &viewer,
        "member action",
        engine.web_member_action(chat, viewer.user, &id),
    )
    .await
    {
        Ok(item) => item,
        Err(response) => return response,
    };
    match engine.web_action_json(&item, &viewer.language, now()).await {
        Ok(item) => Json(item).into_response(),
        Err(error) => failure(&error, &viewer.language, "member action"),
    }
}

#[derive(Deserialize)]
struct Decision {
    #[serde(default)]
    cancel: bool,
}
/// The person's member action confirmed (its jobs queued, the job runner
/// woken) or cancelled; the record as it stands.
async fn decide(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, id)): Path<(i64, String)>,
    Json(decision): Json<Decision>,
) -> Response {
    let viewer = match change(&site, &headers, chat, "member-action").await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let at = now();
    let engine = &site.engine;
    let item = match timed(
        &viewer,
        "member confirmation",
        engine.web_member_decide(chat, viewer.user, &id, decision.cancel, at),
    )
    .await
    {
        Ok(item) => item,
        Err(response) => return response,
    };
    if item.state == "confirmed" {
        site.wake.notify_one();
    }
    tracing::info!(user = viewer.user, chat, id = %item.id, state = %item.state, "dashboard member action decided");
    match engine.web_action_json(&item, &viewer.language, at).await {
        Ok(item) => Json(item).into_response(),
        Err(error) => failure(&error, &viewer.language, "member action"),
    }
}

/// 封禁中: who the records say is banned here now.
async fn banned(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Query(query): Query<PageQuery>,
) -> Response {
    let viewer = match view(&site, &headers, chat, "member-bans").await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    match timed(
        &viewer,
        "banned",
        site.engine.web_banned(chat, viewer.user, query.page),
    )
    .await
    {
        Ok(list) => Json(list).into_response(),
        Err(response) => response,
    }
}
/// 黑名單: the group's shared blacklist entries and whether it turns them
/// away.
async fn blacklist(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Query(query): Query<PageQuery>,
) -> Response {
    let viewer = match view(&site, &headers, chat, "member-blacklist").await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    match timed(
        &viewer,
        "blacklist",
        site.engine.web_blacklist(chat, viewer.user, query.page),
    )
    .await
    {
        Ok(list) => Json(list).into_response(),
        Err(response) => response,
    }
}

#[derive(Deserialize, Default)]
struct LogQuery {
    #[serde(default)]
    page: i64,
    #[serde(default)]
    size: Option<i64>,
    /// `@username` or a user id.
    #[serde(default)]
    member: String,
    /// Comma-separated, of `modlog::ACTIONS`.
    #[serde(default)]
    actions: String,
    /// Comma-separated, of `modlog::SOURCES`.
    #[serde(default)]
    sources: String,
    #[serde(default)]
    since: Option<i64>,
    #[serde(default)]
    until: Option<i64>,
}
/// The words of a comma-separated list that `known` has, each once; `None`
/// when one is not.
fn words_of(list: &str, known: &[&str]) -> Option<Vec<String>> {
    let mut found: Vec<String> = vec![];
    for word in list.split(',').map(str::trim).filter(|w| !w.is_empty()) {
        if !known.contains(&word) {
            return None;
        }
        if !found.iter().any(|w| w == word) {
            found.push(word.to_owned());
        }
    }
    Some(found)
}
/// 處置紀錄, narrowed by member (by @username or id, as the panel's filter
/// takes them), actions, sources and time.
async fn modlog(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Query(query): Query<LogQuery>,
) -> Response {
    let viewer = match view(&site, &headers, chat, "modlog").await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let size = query.size.unwrap_or(20);
    let (Some(actions), Some(sources)) = (
        words_of(&query.actions, &ACTIONS),
        words_of(&query.sources, &SOURCES),
    ) else {
        return refusal(&viewer.language, "invalid");
    };
    if !(1..=MODLOG_PAGE_MAX).contains(&size) || !(0..=10_000).contains(&query.page) {
        return refusal(&viewer.language, "invalid");
    }
    let engine = &site.engine;
    let text = query.member.trim();
    let member = if text.is_empty() {
        None
    } else {
        match timed(&viewer, "modlog member", engine.member_named(text)).await {
            Ok(Some(member)) => Some(member),
            Ok(None) => return refuse("invalid", bot_modlog::unknown_member(&viewer.language)),
            Err(response) => return response,
        }
    };
    let filter = Filter {
        member,
        actions,
        sources,
        since: query.since,
        until: query.until,
    };
    match timed(
        &viewer,
        "modlog",
        engine.web_modlog(chat, viewer.user, &filter, query.page, size),
    )
    .await
    {
        Ok(page) => Json(page).into_response(),
        Err(response) => response,
    }
}

/// 警告紀錄: the members with warnings that count now.
async fn warnings(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Query(query): Query<PageQuery>,
) -> Response {
    let viewer = match view(&site, &headers, chat, "warnings").await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    match timed(
        &viewer,
        "warnings",
        site.engine.web_warnings(chat, viewer.user, query.page),
    )
    .await
    {
        Ok(list) => Json(list).into_response(),
        Err(response) => response,
    }
}
/// One member's warnings on record.
async fn member_warnings(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, user)): Path<(i64, i64)>,
) -> Response {
    let viewer = match view(&site, &headers, chat, "warnings").await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    match timed(
        &viewer,
        "member warnings",
        site.engine.web_member_warnings(chat, viewer.user, user),
    )
    .await
    {
        Ok(list) => Json(list).into_response(),
        Err(response) => response,
    }
}

#[derive(Deserialize)]
struct Revocation {
    #[serde(default)]
    request: String,
}
/// 撤銷一次: the member's newest warning that counts taken back.
async fn revoke(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, user)): Path<(i64, i64)>,
    Json(revocation): Json<Revocation>,
) -> Response {
    let viewer = match change(&site, &headers, chat, "warning-revoke").await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let Some(request) = request_of(&revocation.request) else {
        return refusal(&viewer.language, "invalid");
    };
    match timed(
        &viewer,
        "warning revocation",
        site.engine
            .web_revoke_warning(chat, viewer.user, user, &request, now()),
    )
    .await
    {
        Ok(result) => {
            tracing::info!(user = viewer.user, chat, target = user, revoked = %result["revoked"], "dashboard warning revoked");
            Json(result).into_response()
        }
        Err(response) => response,
    }
}

/// This area's endpoints, merged into `api::routes`.
pub fn routes() -> Router<Arc<Site>> {
    Router::new()
        .route("/api/g/{chat}/members", get(members))
        .route("/api/g/{chat}/members/{user}", get(member))
        .route("/api/g/{chat}/members/{user}/action", post(propose))
        .route("/api/g/{chat}/member-actions", get(history))
        .route(
            "/api/g/{chat}/member-actions/{id}",
            get(action).post(decide),
        )
        .route("/api/g/{chat}/member-bans", get(banned))
        .route("/api/g/{chat}/member-blacklist", get(blacklist))
        .route("/api/g/{chat}/modlog", get(modlog))
        .route("/api/g/{chat}/warnings", get(warnings))
        .route("/api/g/{chat}/warnings/{user}", get(member_warnings))
        .route("/api/g/{chat}/warnings/{user}/revoke", post(revoke))
}
