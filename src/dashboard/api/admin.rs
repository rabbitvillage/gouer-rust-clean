//! 網頁後台「G 群組設定」區的端點 (10-21, 1.1 補五十五第二階段): 控制權限、
//! 白名單、處置權限名單、群組指令、導入配置、群組標籤、群組資訊與綁定。
//!
//! Every page reads what the bot keeps (`bot::web_admin`, a view's check)
//! and every change is the bot's own function: the whitelist through
//! `Engine::set_setting_from_web` (the page sends what it adds and removes,
//! so a 加白 said in the group meanwhile is not lost), the moderators through
//! `moderators::apply`/`remove_by`, the commands through `set_command_shown`,
//! `set_alias`, `clear_alias` and `publish_commands` (setMyCommands, asked
//! after a confirmation on the page), the import through `import_settings`,
//! the tags through `groupcmds::set_tag`/`create_tag`, binding through
//! `bind_at`. Paths: `/api/g/{chat}/admin/…`.
use super::{Viewer, WebInput, failure, refusal, refuse, settings as fields, web_message};
use crate::{
    bot::{
        lang, settings, ui,
        web_admin::{MAX_ENTRIES, commands_entries, whitelist_after},
    },
    dashboard::{ACTION_TIMEOUT, Site},
    db::now,
    moderation::moderators,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{future::Future, sync::Arc};

/// A reader's pace on these pages, and a writer's.
const READ: (&str, f64, f64) = ("admin", 4.0, 20.0);
const WRITE: (&str, f64, f64) = ("admin-write", 2.0, 10.0);

async fn reader(site: &Site, headers: &HeaderMap) -> Result<Viewer, Response> {
    site.viewer(headers, false, READ.0, READ.1, READ.2).await
}
async fn writer(site: &Site, headers: &HeaderMap) -> Result<Viewer, Response> {
    site.viewer(headers, true, WRITE.0, WRITE.1, WRITE.2).await
}
/// The bot's answer within [`ACTION_TIMEOUT`]; Telegram not answering in
/// time is `upstream`.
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
                "dashboard admin request timed out"
            );
            Err(refusal(&viewer.language, "upstream"))
        }
    }
}
/// The click's own id (`web:<uuid>`), for the log: too long is refused.
fn odd_request(viewer: &Viewer, request: &str) -> Option<Response> {
    (request.len() > 80).then(|| refusal(&viewer.language, "invalid"))
}
fn tr(language: &str, tw: &str, cn: &str, en: &str) -> String {
    lang::choose(language, tw, cn, en).to_owned()
}

// ------------------------------------------------------------ 控制權限 ----

/// 控制權限: who operates the bot here and the group's own lists, counted.
async fn access(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
) -> Response {
    let viewer = match reader(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    match site.engine.access_overview(chat, viewer.user).await {
        Ok(value) => Json(value).into_response(),
        Err(error) => failure(&error, &viewer.language, "access"),
    }
}

// -------------------------------------------------------------- 白名單 ----

/// 白名單: its members by name, its words and the rules it passes them by.
async fn whitelist(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
) -> Response {
    let viewer = match reader(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let mut value = match site.engine.whitelist_view(chat, viewer.user).await {
        Ok(value) => value,
        Err(error) => return failure(&error, &viewer.language, "whitelist"),
    };
    // The rules' and words' names as Telegram shows them.
    if let Ok(module) = settings::module("cleanup") {
        let named = |key: &str| {
            module
                .fields
                .iter()
                .find(|f| f.key == key)
                .map(|f| fields::label(&viewer.language, "cleanup", f))
                .unwrap_or_else(|| key.to_owned())
        };
        if let Some(rules) = value["rules"].as_array_mut() {
            for rule in rules {
                let field = rule["field"].as_str().unwrap_or_default().to_owned();
                rule["label"] = json!(named(&field));
            }
        }
        value["labels"] = json!({
            "whitelist_word": named("whitelist_word"),
            "unwhitelist_word": named("unwhitelist_word"),
        });
    }
    Json(value).into_response()
}

#[derive(Deserialize)]
struct WhitelistChange {
    /// User numbers or @usernames to put on the list.
    #[serde(default)]
    add: Vec<Value>,
    /// User numbers to take off it.
    #[serde(default)]
    remove: Vec<i64>,
    /// Empty the whole list.
    #[serde(default)]
    clear: bool,
    #[serde(default)]
    request: String,
}
/// 白名單 changed by what the page adds and removes: the list as kept now
/// with those changes is saved as the bot saves a typed list
/// (`set_setting_from_web`: who may, the numbers it takes, Telegram's shared
/// accounts, on record). Entries that name nobody the bot knows are said.
async fn whitelist_change(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(change): Json<WhitelistChange>,
) -> Response {
    let viewer = match writer(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if let Some(response) = odd_request(&viewer, &change.request) {
        return response;
    }
    let language = viewer.language.clone();
    if change.add.len() + change.remove.len() > MAX_ENTRIES {
        return refuse(
            "invalid",
            tr(
                &language,
                "一次最多處理 2000 個。",
                "一次最多处理 2000 个。",
                "At most 2000 at once.",
            ),
        );
    }
    let scope = match site.group_view(&viewer, chat).await {
        Ok(scope) => scope,
        Err(response) => return response,
    };
    let engine = &site.engine;
    // Numbers or @usernames, a pasted block split at blanks, commas and
    // semicolons (as the bot reads a CSV of the list).
    let entries: Vec<String> = change
        .add
        .iter()
        .filter_map(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .flat_map(|s| {
            s.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '，' | '、' | '；'))
                .filter(|e| !e.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect();
    if entries.len() > MAX_ENTRIES {
        return refuse(
            "invalid",
            tr(
                &language,
                "一次最多處理 2000 個。",
                "一次最多处理 2000 个。",
                "At most 2000 at once.",
            ),
        );
    }
    let (add, unknown) = match engine.resolve_people(&entries).await {
        Ok(found) => found,
        Err(error) => return failure(&error, &language, "whitelist people"),
    };
    let current = match engine.whitelist_ids(chat).await {
        Ok(current) => current,
        Err(error) => return failure(&error, &language, "whitelist"),
    };
    let after = if change.clear {
        vec![]
    } else {
        whitelist_after(&current, &add, &change.remove)
    };
    let added: Vec<i64> = after
        .iter()
        .filter(|id| !current.contains(id))
        .copied()
        .collect();
    let removed: Vec<i64> = current
        .iter()
        .filter(|id| !after.contains(id))
        .copied()
        .collect();
    if added.is_empty()
        && removed.is_empty()
        && entries.len() == unknown.len()
        && !unknown.is_empty()
    {
        return refuse(
            "invalid",
            format!(
                "{}{}",
                tr(
                    &language,
                    "找不到這些人（請填使用者編號；@用戶名要對方先在有機器人的群裡發過言）：",
                    "找不到这些人（请填用户编号；@用户名要对方先在有机器人的群里发过言）：",
                    "Nobody found for these (use user IDs; an @username works once the bot has seen them post): ",
                ),
                ui::short(&unknown.join("、"), 300)
            ),
        );
    }
    if after != current {
        let text = if after.is_empty() {
            "-".to_owned()
        } else {
            after
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        };
        let person = site.person(viewer.user).await;
        let message = match web_message(&person, WebInput::text(text)) {
            Ok(message) => message,
            Err(error) => return failure(&error, &language, "whitelist message"),
        };
        if let Err(response) = timed(
            &viewer,
            "whitelist",
            engine.set_setting_from_web(&scope, "cleanup", "whitelist", &message, viewer.user),
        )
        .await
        {
            return response;
        }
        tracing::info!(user = viewer.user, chat, added = added.len(), removed = removed.len(), request = %change.request, "dashboard whitelist changed");
    }
    let view = match engine.whitelist_view(chat, viewer.user).await {
        Ok(view) => view,
        Err(error) => return failure(&error, &language, "whitelist"),
    };
    Json(json!({
        "ok": true,
        "added": added,
        "removed": removed,
        "unknown": unknown,
        "people": view["people"],
        "count": view["count"],
    }))
    .into_response()
}

// -------------------------------------------------------- 處置權限名單 ----

/// 處置權限名單: its members, who added them and when.
async fn moderators_list(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
) -> Response {
    let viewer = match reader(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    match site.engine.moderators_view(chat, viewer.user).await {
        Ok(value) => Json(value).into_response(),
        Err(error) => failure(&error, &viewer.language, "moderators"),
    }
}
#[derive(Deserialize)]
struct ModeratorsChange {
    /// `@name` or a user number adds, a leading `-` removes (as typed in
    /// Telegram).
    #[serde(default)]
    entries: Vec<String>,
    #[serde(default)]
    request: String,
}
/// 處置權限名單 edited as in Telegram (`moderators::apply`): what was added,
/// removed, not found, or left out because the list is full.
async fn moderators_change(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(change): Json<ModeratorsChange>,
) -> Response {
    let viewer = match writer(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if let Some(response) = odd_request(&viewer, &change.request) {
        return response;
    }
    // As typed in Telegram: split at blanks and commas, and a "-" standing
    // alone (`- @someone`) removes the one after it.
    let mut words = change
        .entries
        .iter()
        .flat_map(|e| e.split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | '、')))
        .filter(|e| !e.is_empty());
    let mut entries: Vec<String> = vec![];
    while let Some(word) = words.next() {
        entries.push(match word {
            "-" => words
                .next()
                .map_or(word.to_owned(), |next| format!("-{next}")),
            _ => word.to_owned(),
        });
    }
    if entries.is_empty() {
        return refuse(
            "invalid",
            tr(
                &viewer.language,
                "請填 @用戶名 或用戶ID。",
                "请填 @用户名 或用户ID。",
                "Enter an @username or a user ID.",
            ),
        );
    }
    if entries.len() > 100 {
        return refuse(
            "invalid",
            tr(
                &viewer.language,
                "一次最多處理 100 個。",
                "一次最多处理 100 个。",
                "At most 100 at once.",
            ),
        );
    }
    if let Err(response) = site.group_view(&viewer, chat).await {
        return response;
    }
    let engine = &site.engine;
    let applied = {
        let _gate = engine.gate.read().await;
        match timed(
            &viewer,
            "moderators",
            moderators::apply(engine, chat, viewer.user, &entries, now(), Some("web")),
        )
        .await
        {
            Ok(applied) => applied,
            Err(response) => return response,
        }
    };
    tracing::info!(user = viewer.user, chat, added = applied.added.len(), removed = applied.removed.len(), request = %change.request, "dashboard moderators changed");
    let view = match engine.moderators_view(chat, viewer.user).await {
        Ok(view) => view,
        Err(error) => return failure(&error, &viewer.language, "moderators"),
    };
    Json(json!({
        "ok": true,
        "added": applied.added,
        "removed": applied.removed,
        "unknown": applied.unknown,
        "full": applied.full,
        "people": view["people"],
        "count": view["count"],
        "max": view["max"],
    }))
    .into_response()
}
#[derive(Deserialize)]
struct OneMember {
    user: i64,
    #[serde(default)]
    request: String,
}
/// One member off 處置權限名單 (the list's 🗑).
async fn moderators_remove(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(change): Json<OneMember>,
) -> Response {
    let viewer = match writer(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if let Some(response) = odd_request(&viewer, &change.request) {
        return response;
    }
    if let Err(response) = site.group_view(&viewer, chat).await {
        return response;
    }
    let engine = &site.engine;
    let removed = {
        let _gate = engine.gate.read().await;
        match timed(
            &viewer,
            "moderator",
            moderators::remove_by(engine, chat, viewer.user, change.user, Some("web")),
        )
        .await
        {
            Ok(removed) => removed,
            Err(response) => return response,
        }
    };
    let view = match engine.moderators_view(chat, viewer.user).await {
        Ok(view) => view,
        Err(error) => return failure(&error, &viewer.language, "moderators"),
    };
    Json(json!({
        "ok": true,
        "removed": removed,
        "people": view["people"],
        "count": view["count"],
        "max": view["max"],
    }))
    .into_response()
}

// ------------------------------------------------------------ 群組指令 ----

/// 群組命令: the commands, shown or not, their aliases, the last publish.
async fn commands(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
) -> Response {
    let viewer = match reader(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    match site
        .engine
        .commands_view(chat, viewer.user, &viewer.language)
        .await
    {
        Ok(value) => Json(value).into_response(),
        Err(error) => failure(&error, &viewer.language, "commands"),
    }
}
#[derive(Deserialize)]
struct CommandShown {
    command: String,
    shown: bool,
}
/// A command shown in the group's menu or left out (on Telegram once the
/// menu is published).
async fn command_shown(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(change): Json<CommandShown>,
) -> Response {
    let viewer = match writer(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if let Err(response) = site.group_view(&viewer, chat).await {
        return response;
    }
    let engine = &site.engine;
    let _gate = engine.gate.read().await;
    match timed(
        &viewer,
        "command shown",
        engine.set_command_shown(chat, viewer.user, &change.command, Some(change.shown)),
    )
    .await
    {
        Ok(kept) => {
            Json(json!({"ok": true, "commands": commands_entries(&kept, &viewer.language)}))
                .into_response()
        }
        Err(response) => response,
    }
}
#[derive(Deserialize)]
struct CommandAlias {
    command: String,
    /// The alias; `null` or empty removes it.
    #[serde(default)]
    alias: Option<String>,
}
/// A command's alias set (the bot's own checks and words) or removed.
async fn command_alias(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(change): Json<CommandAlias>,
) -> Response {
    let viewer = match writer(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if let Err(response) = site.group_view(&viewer, chat).await {
        return response;
    }
    let engine = &site.engine;
    let _gate = engine.gate.read().await;
    let word = change.alias.unwrap_or_default();
    let done = if word.trim().is_empty() {
        timed(
            &viewer,
            "alias",
            engine.clear_alias(chat, viewer.user, &change.command),
        )
        .await
    } else {
        timed(
            &viewer,
            "alias",
            engine.set_alias(chat, viewer.user, &change.command, &word),
        )
        .await
    };
    match done {
        Ok(kept) => {
            Json(json!({"ok": true, "commands": commands_entries(&kept, &viewer.language)}))
                .into_response()
        }
        Err(response) => response,
    }
}
#[derive(Deserialize)]
struct Click {
    #[serde(default)]
    request: String,
}
/// 更新選單: the group's own command menu put on Telegram now (the page
/// asked first: it changes what everyone in the group sees after `/`).
async fn commands_publish(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(click): Json<Click>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "admin-publish", 0.2, 3.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if let Some(response) = odd_request(&viewer, &click.request) {
        return response;
    }
    if let Err(response) = site.group_view(&viewer, chat).await {
        return response;
    }
    let engine = &site.engine;
    let count = {
        let _gate = engine.gate.read().await;
        match timed(
            &viewer,
            "publish commands",
            engine.publish_commands(chat, viewer.user, &viewer.language, Some("web")),
        )
        .await
        {
            Ok(count) => count,
            Err(response) => return response,
        }
    };
    tracing::info!(user = viewer.user, chat, count, request = %click.request, "dashboard group commands published");
    match engine
        .commands_view(chat, viewer.user, &viewer.language)
        .await
    {
        Ok(mut value) => {
            value["ok"] = json!(true);
            value["count"] = json!(count);
            value["message"] = json!(tr(
                &viewer.language,
                "選單已更新，約半分鐘後生效。",
                "菜单已更新，约半分钟后生效。",
                "Menu updated; it shows in about half a minute."
            ));
            Json(value).into_response()
        }
        Err(error) => failure(&error, &viewer.language, "commands"),
    }
}

// ------------------------------------------------------------ 導入配置 ----

/// 導入配置: the groups to copy from.
async fn import_sources(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
) -> Response {
    let viewer = match reader(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    match site.engine.import_sources(chat, viewer.user).await {
        Ok(sources) => Json(json!({"sources": sources})).into_response(),
        Err(error) => failure(&error, &viewer.language, "import sources"),
    }
}
/// 導入配置's preview: module by module, the fields that would change, by
/// the names Telegram shows them.
async fn import_preview(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, source)): Path<(i64, i64)>,
) -> Response {
    let viewer = match site.viewer(&headers, false, "admin-import", 1.0, 6.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let language = viewer.language.as_str();
    let mut value = match timed(
        &viewer,
        "import preview",
        site.engine
            .import_changes(chat, source, viewer.user, language),
    )
    .await
    {
        Ok(value) => value,
        Err(response) => return response,
    };
    let idle = value["idle"].as_array().is_some_and(|a| !a.is_empty());
    if let Some(modules) = value["modules"].as_array_mut() {
        for entry in modules {
            let key = entry["module"].as_str().unwrap_or_default().to_owned();
            let spec = settings::module(&key).ok();
            entry["name"] = json!(match &spec {
                Some(spec) => fields::title(language, spec),
                None => {
                    let name = ui::module_name(language, &key);
                    if name == "…" { key.clone() } else { name }
                }
            });
            let changed: Vec<String> = entry["changed"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let mut labels = vec![];
            let mut more = 0;
            for field in &changed {
                match spec
                    .as_ref()
                    .and_then(|s| s.fields.iter().find(|f| f.key == field))
                {
                    Some(f) => labels.push(fields::label(language, &key, f)),
                    None => more += 1,
                }
            }
            entry["fields"] = json!(labels);
            entry["more"] = json!(more);
            entry["idle"] = json!(idle && entry["needs_delete"] == true);
        }
    }
    Json(value).into_response()
}
/// 導入配置 done (the page asked first: it replaces this group's settings,
/// with no undo): how many modules were copied, and those the bot cannot
/// run here for want of the delete right.
async fn import_run(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, source)): Path<(i64, i64)>,
    Json(click): Json<Click>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "admin-import", 0.2, 3.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if let Some(response) = odd_request(&viewer, &click.request) {
        return response;
    }
    if let Err(response) = site.group_view(&viewer, chat).await {
        return response;
    }
    let engine = &site.engine;
    let (copied, idle) = {
        let _gate = engine.gate.read().await;
        match timed(
            &viewer,
            "import",
            engine.import_settings(
                chat,
                source,
                viewer.user,
                &viewer.language,
                Some("web"),
                now(),
            ),
        )
        .await
        {
            Ok(done) => done,
            Err(response) => return response,
        }
    };
    tracing::info!(user = viewer.user, chat, source, modules = copied.len(), request = %click.request, "dashboard settings imported");
    Json(json!({"ok": true, "copied": copied.len(), "modules": copied, "idle": idle}))
        .into_response()
}

// ------------------------------------------------------------ 群組標籤 ----

/// 群組標籤: the viewer's own tags, which this group carries.
async fn tags(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
) -> Response {
    let viewer = match reader(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    match site.engine.group_tags_view(chat, viewer.user).await {
        Ok(value) => Json(value).into_response(),
        Err(error) => failure(&error, &viewer.language, "tags"),
    }
}
#[derive(Deserialize)]
struct NewTag {
    name: String,
}
/// A new tag, put on this group at once.
async fn tag_create(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(tag): Json<NewTag>,
) -> Response {
    let viewer = match writer(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let engine = &site.engine;
    let made = {
        let _gate = engine.gate.read().await;
        engine.create_group_tag(chat, viewer.user, &tag.name).await
    };
    if let Err(error) = made {
        return failure(&error, &viewer.language, "tag");
    }
    match engine.group_tags_view(chat, viewer.user).await {
        Ok(mut value) => {
            value["ok"] = json!(true);
            Json(value).into_response()
        }
        Err(error) => failure(&error, &viewer.language, "tags"),
    }
}
#[derive(Deserialize)]
struct TagOn {
    on: bool,
}
/// A tag put on this group or taken off.
async fn tag_set(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path((chat, tag)): Path<(i64, i64)>,
    Json(change): Json<TagOn>,
) -> Response {
    let viewer = match writer(&site, &headers).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    let engine = &site.engine;
    let done = {
        let _gate = engine.gate.read().await;
        engine
            .set_group_tag(chat, viewer.user, tag, change.on)
            .await
    };
    if let Err(error) = done {
        return failure(&error, &viewer.language, "tag");
    }
    match engine.group_tags_view(chat, viewer.user).await {
        Ok(mut value) => {
            value["ok"] = json!(true);
            Json(value).into_response()
        }
        Err(error) => failure(&error, &viewer.language, "tags"),
    }
}

// ------------------------------------------------------- 群組資訊、綁定 ----

/// 群組資訊, asked of Telegram now (three lookups: a slower pace).
async fn info(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
) -> Response {
    let viewer = match site.viewer(&headers, false, "admin-info", 0.5, 4.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    match timed(
        &viewer,
        "group info",
        site.engine.group_info(chat, viewer.user),
    )
    .await
    {
        Ok(value) => Json(value).into_response(),
        Err(response) => response,
    }
}
/// 綁定此群組 (the panel's bind button): the bot's own `bind_at` — whoever
/// operates the bot here, the bot an administrator, asked live; nothing is
/// posted in the group. The group's information after.
async fn bind(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Path(chat): Path<i64>,
    Json(click): Json<Click>,
) -> Response {
    let viewer = match site.viewer(&headers, true, "admin-bind", 0.2, 3.0).await {
        Ok(viewer) => viewer,
        Err(response) => return response,
    };
    if let Some(response) = odd_request(&viewer, &click.request) {
        return response;
    }
    let engine = &site.engine;
    {
        let _gate = engine.gate.read().await;
        if let Err(response) =
            timed(&viewer, "bind", engine.bind_at(chat, viewer.user, now())).await
        {
            return response;
        }
    }
    engine.lookups.forget_chat(chat);
    tracing::info!(user = viewer.user, chat, request = %click.request, "dashboard group bound");
    match timed(&viewer, "group info", engine.group_info(chat, viewer.user)).await {
        Ok(mut value) => {
            value["ok"] = json!(true);
            Json(value).into_response()
        }
        Err(response) => response,
    }
}

/// This area's endpoints, merged into `api::routes`.
pub fn routes() -> Router<Arc<Site>> {
    Router::new()
        .route("/api/g/{chat}/admin/access", get(access))
        .route(
            "/api/g/{chat}/admin/whitelist",
            get(whitelist).post(whitelist_change),
        )
        .route(
            "/api/g/{chat}/admin/moderators",
            get(moderators_list).post(moderators_change),
        )
        .route(
            "/api/g/{chat}/admin/moderators/remove",
            post(moderators_remove),
        )
        .route("/api/g/{chat}/admin/commands", get(commands))
        .route("/api/g/{chat}/admin/commands/shown", post(command_shown))
        .route("/api/g/{chat}/admin/commands/alias", post(command_alias))
        .route(
            "/api/g/{chat}/admin/commands/publish",
            post(commands_publish),
        )
        .route("/api/g/{chat}/admin/import", get(import_sources))
        .route(
            "/api/g/{chat}/admin/import/{source}",
            get(import_preview).post(import_run),
        )
        .route("/api/g/{chat}/admin/tags", get(tags).post(tag_create))
        .route("/api/g/{chat}/admin/tags/{tag}", post(tag_set))
        .route("/api/g/{chat}/admin/info", get(info))
        .route("/api/g/{chat}/admin/bind", post(bind))
}
