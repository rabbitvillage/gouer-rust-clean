//! 網頁後台「D 互動」區的端點 (1.1 補五十五第二階段, 10-21): 積分管理、邀請連結
//! 名單、統計報表、反應測試, all under `/api/g/{chat}/engage/…`. Each is a thin
//! door to `Engine::web_*` (`bot::web_engage`), which calls the bot's own
//! functions with the bot's own checks; this file only reads the request,
//! keeps each person's pace, gives up after [`ACTION_TIMEOUT`], wakes the job
//! runner when something was queued for Telegram, and answers in JSON (the
//! bot's refusal in the person's words through `api::failure`).
//!
//! | Method and path (under `/api/g/{chat}/engage`) | What |
//! |---|---|
//! | `GET points?q=&page=&size=` | members with points, most first |
//! | `GET points/recent?page=` | 最近成員, to pick whom to adjust |
//! | `GET points/member/{user}` | one member's name and balance |
//! | `POST points/propose {user, delta, request}` | 加減積分: a proposal awaiting confirmation |
//! | `POST points/adjustments/{id} {cancel}` | its proposer confirms or cancels it |
//! | `GET points/adjustments?page=&size=` | 群組調整紀錄 |
//! | `POST points/clear {request}` | 清空資料 |
//! | `GET invites?q=&page=&size=` | 邀請連結名單 and its summary |
//! | `POST invites/clear` | 清空資料 (invite counts) |
//! | `POST invites/reset {request}` | 重置連結 (revoking queued) |
//! | `POST invites/export` | the CSV, for a download |
//! | `GET stats` | the reports and the group's time zone |
//! | `GET stats/{report}` | one report's figures |
//! | `GET reaction?page=` | 反應測試紀錄 |
//! | `POST reaction {request}` | 在本群發起測試 (queued) |
//! | `GET reaction/{id}` | one test's record |
//! | `POST reaction/{id}/propose {kind, target, request}` | a ban or blacklist proposal |
//! | `POST reaction/{id}/delete` | 刪除紀錄 |
//! | `GET reaction/actions/{id}` | 處理狀態 |
//! | `POST reaction/actions/{id} {cancel}` | its proposer confirms or cancels it |
use super::{Viewer, failure, refusal};
use crate::{
    bot::{lang, reaction as rx, web_engage},
    dashboard::{ACTION_TIMEOUT, Site},
    db::now,
    engagement::stats::Report,
};
use anyhow::Result;
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{future::Future, sync::Arc};

/// Rows a list page holds unless the page asks for another number.
pub const PAGE_SIZE: usize = 20;

#[derive(Deserialize, Default)]
struct List {
    #[serde(default)]
    q: String,
    #[serde(default)]
    page: usize,
    #[serde(default)]
    size: Option<usize>,
}
impl List {
    fn query(&self) -> String {
        self.q.trim().chars().take(100).collect()
    }
    fn size(&self) -> usize {
        self.size
            .unwrap_or(PAGE_SIZE)
            .clamp(1, web_engage::PAGE_MAX)
    }
    fn page(&self) -> usize {
        self.page.min(100_000)
    }
}
#[derive(Deserialize, Default)]
struct Click {
    #[serde(default)]
    request: String,
}
#[derive(Deserialize)]
struct Propose {
    user: i64,
    delta: i64,
    #[serde(default)]
    request: String,
}
#[derive(Deserialize, Default)]
struct Decide {
    #[serde(default)]
    cancel: bool,
}
#[derive(Deserialize)]
struct Proposal {
    kind: String,
    #[serde(default)]
    target: Value,
    #[serde(default)]
    request: String,
}

/// A person reading the group's pages.
async fn reader(site: &Site, headers: &HeaderMap) -> Result<Viewer, Response> {
    site.viewer(headers, false, "engage", 5.0, 30.0).await
}
/// A person changing something from the page itself.
async fn writer(site: &Site, headers: &HeaderMap) -> Result<Viewer, Response> {
    site.viewer(headers, true, "engage-change", 2.0, 10.0).await
}
/// The answer for what the bot gave back.
fn answer(viewer: &Viewer, what: &str, result: Result<Value>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => failure(&error, &viewer.language, what),
    }
}
/// A change, given up after [`ACTION_TIMEOUT`] (the page says Telegram did
/// not answer); the job runner woken when `queued` says it queued something.
async fn change<T>(
    site: &Site,
    viewer: &Viewer,
    what: &str,
    work: impl Future<Output = Result<T>>,
    queued: impl FnOnce(&T) -> bool,
    shape: impl FnOnce(T) -> Value,
) -> Response {
    match tokio::time::timeout(ACTION_TIMEOUT, work).await {
        Ok(Ok(done)) => {
            if queued(&done) {
                site.wake.notify_one();
            }
            tracing::info!(user = viewer.user, what, "dashboard engage change");
            Json(shape(done)).into_response()
        }
        Ok(Err(error)) => failure(&error, &viewer.language, what),
        Err(_) => {
            tracing::error!(
                user = viewer.user,
                what,
                "dashboard engage change timed out"
            );
            refusal(&viewer.language, "upstream")
        }
    }
}

// ---------------------------------------------------------------- 積分管理

async fn points(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Query(list): Query<List>,
) -> Response {
    let viewer = match reader(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let result = site
        .engine
        .web_points(chat, viewer.user, &list.query(), list.page(), list.size())
        .await;
    answer(&viewer, "points", result)
}
async fn points_recent(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Query(list): Query<List>,
) -> Response {
    let viewer = match reader(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let result = site
        .engine
        .web_point_recent(chat, viewer.user, list.page().min(1000))
        .await;
    answer(&viewer, "points recent", result)
}
async fn points_member(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, user)): Path<(i64, i64)>,
) -> Response {
    let viewer = match reader(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let result = site.engine.web_point_member(chat, viewer.user, user).await;
    answer(&viewer, "points member", result)
}
async fn points_propose(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(body): Json<Propose>,
) -> Response {
    let viewer = match writer(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let at = now();
    let work =
        site.engine
            .web_point_propose(chat, viewer.user, body.user, body.delta, &body.request, at);
    change(
        &site,
        &viewer,
        "points propose",
        work,
        |_| false,
        |item| json!({"ok": true, "adjustment": web_engage::adjustment_json(&item, at)}),
    )
    .await
}
async fn points_decide(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, id)): Path<(i64, String)>,
    Json(body): Json<Decide>,
) -> Response {
    let viewer = match writer(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if id.len() > 64 {
        return refusal(&viewer.language, "missing");
    }
    let at = now();
    let work = site
        .engine
        .web_point_decide(chat, viewer.user, &id, body.cancel, at);
    change(
        &site,
        &viewer,
        if body.cancel {
            "points cancel"
        } else {
            "points confirm"
        },
        work,
        |_| false,
        |item| json!({"ok": true, "adjustment": web_engage::adjustment_json(&item, at)}),
    )
    .await
}
async fn points_history(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Query(list): Query<List>,
) -> Response {
    let viewer = match reader(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let result = site
        .engine
        .web_point_history(chat, viewer.user, list.page(), list.size())
        .await;
    answer(&viewer, "points history", result)
}
async fn points_clear(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(_): Json<Click>,
) -> Response {
    let viewer = match writer(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let work = site.engine.web_points_clear(chat, viewer.user);
    change(
        &site,
        &viewer,
        "points clear",
        work,
        |_| false,
        |(balances, entries)| json!({"ok": true, "balances": balances, "entries": entries}),
    )
    .await
}

// ------------------------------------------------------------ 邀請連結名單

async fn invites(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Query(list): Query<List>,
) -> Response {
    let viewer = match reader(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let result = site
        .engine
        .web_invites(chat, viewer.user, &list.query(), list.page(), list.size())
        .await;
    answer(&viewer, "invites", result)
}
async fn invites_clear(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(_): Json<Click>,
) -> Response {
    let viewer = match writer(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let work = site.engine.web_invites_clear(chat, viewer.user);
    change(
        &site,
        &viewer,
        "invites clear",
        work,
        |_| false,
        |()| json!({"ok": true}),
    )
    .await
}
async fn invites_reset(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(click): Json<Click>,
) -> Response {
    let viewer = match writer(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let work = site
        .engine
        .web_invites_reset(chat, viewer.user, &click.request, now());
    change(
        &site,
        &viewer,
        "invites reset",
        work,
        |links| *links > 0,
        |links| json!({"ok": true, "links": links, "queued": links > 0}),
    )
    .await
}
async fn invites_export(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
) -> Response {
    let viewer = match writer(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    match site.engine.web_invites_export(chat, viewer.user).await {
        Ok((csv, rows)) => {
            tracing::info!(user = viewer.user, chat, rows, "dashboard invites exported");
            Json(json!({
                "filename": format!("invites-{}.csv", chat.unsigned_abs()),
                "csv": csv,
                "rows": rows,
            }))
            .into_response()
        }
        Err(error) => failure(&error, &viewer.language, "invites export"),
    }
}

// ---------------------------------------------------------------- 統計報表

/// Which part of the 統計 page a report belongs to.
fn report_group(report: Report) -> &'static str {
    match report {
        Report::SpeechToday | Report::SpeechWeek | Report::SpeechDays | Report::SpeechMonth => {
            "speech"
        }
        Report::InvitesToday | Report::InviteDays | Report::InvitesAll => "invites",
        Report::MembersToday | Report::MemberDays => "members",
    }
}
fn report_name(language: &str, report: Report) -> &'static str {
    let (tw, cn, en) = report.names();
    lang::choose(language, tw, cn, en)
}
async fn stats_index(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
) -> Response {
    let viewer = match reader(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let engine = &site.engine;
    if let Err(error) = engine.require_manage_view(chat, viewer.user, now()).await {
        return failure(&error, &viewer.language, "stats");
    }
    let settings: crate::engagement::stats::Settings =
        match engine.db.settings(&engine.scope(chat), "stats").await {
            Ok(settings) => settings,
            Err(error) => return failure(&error, &viewer.language, "stats"),
        };
    let reports: Vec<Value> = Report::ALL
        .into_iter()
        .map(|report| {
            json!({
                "key": report.key(),
                "name": report_name(&viewer.language, report),
                "group": report_group(report),
            })
        })
        .collect();
    Json(json!({
        "reports": reports,
        "timezone": settings.timezone,
        "members_query": settings.members_query,
    }))
    .into_response()
}
async fn stats_report(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, key)): Path<(i64, String)>,
) -> Response {
    let viewer = match reader(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let Ok(report) = Report::parse(&key) else {
        return refusal(&viewer.language, "missing");
    };
    match site
        .engine
        .web_stats(chat, viewer.user, report, now())
        .await
    {
        Ok(data) => {
            let mut value = json!(data);
            value["name"] = json!(report_name(&viewer.language, report));
            value["group"] = json!(report_group(report));
            Json(value).into_response()
        }
        Err(error) => failure(&error, &viewer.language, "stats report"),
    }
}

// ---------------------------------------------------------------- 反應測試

async fn reactions(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Query(list): Query<List>,
) -> Response {
    let viewer = match reader(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let result = site
        .engine
        .web_reactions(chat, viewer.user, list.page().min(10_000), &viewer.language)
        .await;
    answer(&viewer, "reactions", result)
}
async fn reaction_start(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(click): Json<Click>,
) -> Response {
    let viewer = match writer(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let person = site.person(viewer.user).await;
    let language = viewer.language.clone();
    let work = async {
        site.engine
            .start_reaction_test(chat, &person, &click.request, now())
            .await
    };
    change(
        &site,
        &viewer,
        "reaction start",
        work,
        |_| true,
        |test| {
            json!({
                "ok": true,
                "queued": true,
                "test": {
                    "id": test.id,
                    "state": test.state,
                    "label": rx::status(&language, &test.state),
                },
            })
        },
    )
    .await
}
async fn reaction_view(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, id)): Path<(i64, String)>,
) -> Response {
    let viewer = match reader(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if id.len() > 64 {
        return refusal(&viewer.language, "missing");
    }
    let result = site
        .engine
        .web_reaction(chat, viewer.user, &id, &viewer.language)
        .await;
    answer(&viewer, "reaction", result)
}
async fn reaction_propose(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, id)): Path<(i64, String)>,
    Json(body): Json<Proposal>,
) -> Response {
    let viewer = match writer(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let target = match &body.target {
        Value::String(text) => text.clone(),
        Value::Number(n) => n.to_string(),
        Value::Null => "all".to_owned(),
        _ => return refusal(&viewer.language, "invalid"),
    };
    if id.len() > 64 || target.len() > 24 {
        return refusal(&viewer.language, "invalid");
    }
    let work = site.engine.web_reaction_propose(
        chat,
        viewer.user,
        &id,
        &body.kind,
        &target,
        &body.request,
        now(),
    );
    change(
        &site,
        &viewer,
        "reaction propose",
        work,
        |_| false,
        |proposal| json!({"ok": true, "proposal": proposal}),
    )
    .await
}
async fn reaction_delete(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, id)): Path<(i64, String)>,
    Json(_): Json<Click>,
) -> Response {
    let viewer = match writer(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if id.len() > 64 {
        return refusal(&viewer.language, "missing");
    }
    let work = site
        .engine
        .web_reaction_remove(chat, viewer.user, &id, now());
    change(
        &site,
        &viewer,
        "reaction delete",
        work,
        |_| true,
        |()| json!({"ok": true}),
    )
    .await
}
async fn reaction_action(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, id)): Path<(i64, String)>,
) -> Response {
    let viewer = match reader(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if id.len() > 64 {
        return refusal(&viewer.language, "missing");
    }
    let result = site
        .engine
        .web_reaction_action(chat, viewer.user, &id, &viewer.language)
        .await;
    answer(&viewer, "reaction action", result)
}
async fn reaction_decide(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, id)): Path<(i64, String)>,
    Json(body): Json<Decide>,
) -> Response {
    let viewer = match writer(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if id.len() > 64 {
        return refusal(&viewer.language, "missing");
    }
    let engine = &site.engine;
    let language = viewer.language.clone();
    let user = viewer.user;
    let id_now = id.clone();
    let work = async move {
        engine
            .web_reaction_decide(chat, user, &id_now, body.cancel, now())
            .await?;
        engine
            .web_reaction_action(chat, user, &id_now, &language)
            .await
    };
    change(
        &site,
        &viewer,
        if body.cancel {
            "reaction cancel"
        } else {
            "reaction confirm"
        },
        work,
        |_| !body.cancel,
        |status| json!({"ok": true, "queued": !body.cancel, "status": status}),
    )
    .await
}

/// This area's endpoints, merged into `api::routes`.
pub fn routes() -> Router<Arc<Site>> {
    const P: &str = "/api/g/{chat}/engage";
    let at = |tail: &str| format!("{P}/{tail}");
    Router::new()
        .route(&at("points"), get(points))
        .route(&at("points/recent"), get(points_recent))
        .route(&at("points/member/{user}"), get(points_member))
        .route(&at("points/propose"), post(points_propose))
        .route(&at("points/adjustments"), get(points_history))
        .route(&at("points/adjustments/{id}"), post(points_decide))
        .route(&at("points/clear"), post(points_clear))
        .route(&at("invites"), get(invites))
        .route(&at("invites/clear"), post(invites_clear))
        .route(&at("invites/reset"), post(invites_reset))
        .route(&at("invites/export"), post(invites_export))
        .route(&at("stats"), get(stats_index))
        .route(&at("stats/{report}"), get(stats_report))
        .route(&at("reaction"), get(reactions).post(reaction_start))
        .route(&at("reaction/{id}"), get(reaction_view))
        .route(&at("reaction/{id}/propose"), post(reaction_propose))
        .route(&at("reaction/{id}/delete"), post(reaction_delete))
        .route(
            &at("reaction/actions/{id}"),
            get(reaction_action).post(reaction_decide),
        )
}
