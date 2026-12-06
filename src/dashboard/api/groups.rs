//! 我的群組與群組總覽 (網頁後台原生改版, 10-21): the groups and channels the
//! person may operate the bot in (`Engine::managed_chats`, the same list as
//! the bot's /start 群組清單), and one group's overview with its menu's
//! states (`Engine::group_overview`).
use super::failure;
use crate::{dashboard::Site, db::now};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc};

#[derive(Deserialize, Default)]
struct Search {
    #[serde(default)]
    q: String,
}
/// The groups and channels the person may operate the bot in, each with its
/// kind, its member count when the panel's lookup has it (no request to
/// Telegram here; `null` otherwise) and whether it is bound; searched by
/// name or number.
async fn list(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Query(search): Query<Search>,
) -> Response {
    let viewer = match site.viewer(&headers, false, "groups", 2.0, 10.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let engine = &site.engine;
    let at = now();
    let chats = match engine.managed_chats(viewer.user, at, true).await {
        Ok(chats) => chats,
        Err(error) => return failure(&error, &viewer.language, "groups"),
    };
    let kinds: HashMap<i64, String> = sqlx::query_as::<_, (i64, String)>(
        &engine
            .db
            .sql("SELECT chat_id,kind FROM chats WHERE tenant=? AND active=1"),
    )
    .bind(&engine.tenant)
    .fetch_all(&engine.db.pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .collect();
    let q: String = search
        .q
        .trim()
        .chars()
        .take(100)
        .collect::<String>()
        .to_lowercase();
    let groups: Vec<Value> = chats
        .into_iter()
        .filter_map(|(id, stored, channel)| {
            let cached = engine.lookups.chat(id, at);
            let title = cached
                .as_ref()
                .and_then(|c| c["info"]["title"].as_str())
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
                .unwrap_or(stored);
            if !q.is_empty() && !title.to_lowercase().contains(&q) && !id.to_string().contains(&q) {
                return None;
            }
            let kind = kinds
                .get(&id)
                .cloned()
                .unwrap_or_else(|| if channel { "channel" } else { "supergroup" }.to_owned());
            Some(json!({
                "id": id,
                "title": title,
                "kind": kind,
                "members": cached.as_ref().and_then(|c| c["count"].as_i64()),
                // Listed chats are the bound ones (chats.active = 1).
                "bound": true,
            }))
        })
        .collect();
    Json(json!({"groups": groups})).into_response()
}
/// One group's (or channel's) overview, for its menu and its 數據看板.
async fn overview(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
) -> Response {
    let viewer = match site.viewer(&headers, false, "group", 4.0, 20.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    match site
        .engine
        .group_overview(chat, viewer.user, &viewer.language)
        .await
    {
        Ok(overview) => Json(overview).into_response(),
        Err(error) => failure(&error, &viewer.language, "group overview"),
    }
}

pub fn routes() -> Router<Arc<Site>> {
    Router::new()
        .route("/api/groups", get(list))
        .route("/api/g/{chat}", get(overview))
}
