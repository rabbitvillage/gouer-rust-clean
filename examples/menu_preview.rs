//! Local interactive preview backed by the real engine and a synthetic platform.
//! No credentials are loaded, no platform mutations are executed, and the DB is in memory.
use anyhow::Result;
use async_trait::async_trait;
use axum::{
    Json, Router,
    extract::State,
    response::Html,
    routing::{get, post},
};
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        editor,
        engine::Engine,
        ui,
    },
    db::{Database, now},
    model::Update,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering},
};
use tokio::sync::Mutex;
const CHAT: i64 = -100900001;
const USER: i64 = 900000001;
struct PreviewApi;
#[async_trait]
impl BotApi for PreviewApi {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        Ok(match method {
            "getChat" => {
                // GOUER_PREVIEW_GROUP_TITLE names the example group (the manual's
                // recordings give it theirs: a member card draws the name in).
                let title = std::env::var("GOUER_PREVIEW_GROUP_TITLE")
                    .unwrap_or_else(|_| "兔測 · 選單示範".into());
                json!({"id":body["chat_id"],"type":"supergroup","title":title,"description":"這是範例群組，操作僅保存在本機記憶體。"})
            }
            "getChatMember" if body["user_id"] == USER => {
                json!({"status":"creator","user":{"id":USER}})
            }
            "getChatMember" if body["user_id"] == 99 => {
                json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true,"can_invite_users":true,"can_pin_messages":true})
            }
            "getChatMember" => {
                json!({"status":"member","user":{"id":body["user_id"],"first_name":if body["user_id"]==900000002{"小兔 · 範例成員"}else{"小舖 · 範例成員"}}})
            }
            "getChatAdministrators" => json!([{"status":"creator","user":{"id":USER}}]),
            // GOUER_PREVIEW_MEMBER_COUNT: how many members the example group says it has.
            "getChatMemberCount" => json!(
                std::env::var("GOUER_PREVIEW_MEMBER_COUNT")
                    .ok()
                    .and_then(|n| n.parse::<i64>().ok())
                    .unwrap_or(12)
            ),
            // A member's /link: the platform's answer, with a link that leads nowhere.
            "createChatInviteLink" => {
                json!({"invite_link":"https://t.me/+demo_invite_link_0001","name":body["name"],"is_primary":false,"is_revoked":false,"creates_join_request":false})
            }
            _ => return Err(ApiError::ScopeDenied),
        })
    }
    async fn upload(
        &self,
        _: &str,
        _: &str,
        _: Vec<u8>,
        _: &str,
        _: Value,
    ) -> Result<Value, ApiError> {
        Err(ApiError::ScopeDenied)
    }
}
struct Preview {
    engine: Engine,
    latest: Mutex<Option<Value>>,
    sequence: AtomicI64,
    /// Jobs already reported: an event's answer lists what it queued.
    queued: Mutex<std::collections::HashSet<String>>,
}
/// Queued work that only reads and writes the database: run here as the job
/// runner would, so what it leads to (a draw's announcement) shows in the
/// event's answer. Work that calls out (a send, an AI request) stays queued.
const LOCAL_JOBS: [&str; 1] = ["lottery_draw"];
async fn run_local_jobs(engine: &Engine, at: i64) {
    for _ in 0..4 {
        let rows: Vec<(String, i64, String, String, i64)> = sqlx::query_as(
            "SELECT id,chat_id,kind,body,attempts FROM jobs WHERE state='pending' AND due_at<=? ORDER BY due_at,id",
        )
        .bind(at)
        .fetch_all(&engine.db.pool)
        .await
        .unwrap_or_default();
        let mut ran = false;
        for (id, chat, kind, body, attempts) in rows {
            if !LOCAL_JOBS.contains(&kind.as_str()) {
                continue;
            }
            let job = gouer::db::Job {
                id,
                tenant: engine.tenant.clone(),
                chat,
                kind,
                body: serde_json::from_str(&body).unwrap_or(Value::Null),
                attempts,
            };
            let _ = gouer::runtime::execute_job_at(engine, &job, at).await;
            ran = true;
        }
        if !ran {
            break;
        }
    }
}
/// What the event left in the job queue rather than in its effects (a
/// cleaning rule's deletion and its notice, for one): nothing runs them
/// here, so they are reported as they stand, each once.
async fn queued(state: &Preview) -> Vec<Value> {
    let rows: Vec<(String, String, String, i64)> =
        sqlx::query_as("SELECT id,kind,body,due_at FROM jobs ORDER BY due_at,id")
            .fetch_all(&state.engine.db.pool)
            .await
            .unwrap_or_default();
    let mut seen = state.queued.lock().await;
    rows.into_iter()
        .filter(|(id, ..)| seen.insert(id.clone()))
        .map(|(id, kind, body, due_at)| {
            json!({"id":id,"kind":kind,"due_at":due_at,"body":serde_json::from_str::<Value>(&body).unwrap_or(Value::Null)})
        })
        .collect()
}
#[derive(Deserialize)]
struct Event {
    data: Option<String>,
    text: Option<String>,
    /// A whole update as Telegram would send it (a member's message in the
    /// example group, a button someone else pressed): the manual's tools use
    /// it to record what the bot answers in the group. `update_id` is set here.
    update: Option<Value>,
}
async fn event(State(state): State<Arc<Preview>>, Json(event): Json<Event>) -> Json<Value> {
    let mut latest = state.latest.lock().await;
    let id = state.sequence.fetch_add(1, Ordering::Relaxed);
    let at = now();
    let actor = json!({"id":USER,"first_name":"示範管理員"});
    let raw = if let Some(mut update) = event.update {
        if !update.is_object() {
            return Json(json!({"ok":false,"error":"輸入無效。"}));
        }
        update["update_id"] = json!(id);
        update
    } else if let Some(data) = event.data {
        if data.len() > 128 {
            return Json(json!({"ok":false,"error":"按鈕資料無效。"}));
        }
        let mut message = json!({"message_id":1,"date":at,"chat":{"id":USER,"type":"private"},"from":{"id":99,"is_bot":true},"text":""});
        if let Some(body) = latest.as_ref() {
            message["text"] = json!(ui::plain_text(body));
            message["reply_markup"] = body["reply_markup"].clone();
        }
        json!({"update_id":id,"callback_query":{"id":format!("preview-{id}"),"from":actor,"message":message,"data":data}})
    } else {
        json!({"update_id":id,"message":{"message_id":id,"date":at,"chat":{"id":USER,"type":"private"},"from":actor,"text":event.text.unwrap_or_else(||"/start".into())}})
    };
    let update: Update = match serde_json::from_value(raw) {
        Ok(v) => v,
        Err(_) => return Json(json!({"ok":false,"error":"輸入無效。"})),
    };
    match state.engine.handle(&update, at).await {
        Ok(effects) => {
            for (n, effect) in effects.iter().enumerate() {
                if effect.body["chat_id"] == USER && effect.body["text"].is_string() {
                    *latest = Some(effect.body.clone());
                }
                // Nothing is sent here, so every action counts as accepted by
                // the platform: on record as the job runner would put it.
                if let (Some(entry), Some(chat)) = (
                    gouer::moderation::modlog::from_effect(effect),
                    effect.body["chat_id"].as_i64(),
                ) {
                    let scope = state.engine.scope(chat);
                    let _ = gouer::moderation::modlog::record(
                        &state.engine.db,
                        &scope,
                        &format!("preview-{id}-{n}"),
                        &entry,
                        at,
                    )
                    .await;
                }
            }
            run_local_jobs(&state.engine, at).await;
            Json(json!({"ok":true,"effects":effects,"queued":queued(&state).await,"at":at}))
        }
        Err(error) => {
            let (language, _) = state
                .engine
                .db
                .preferences(&state.engine.tenant, USER)
                .await
                .unwrap_or_default();
            Json(
                json!({"ok":false,"error":editor::error_text(&error,&language).unwrap_or_else(||"這項操作尚未完成，請確認設定後重試。".into())}),
            )
        }
    }
}
#[tokio::main]
async fn main() -> Result<()> {
    // The database exists only while this connection is alive. Keep it for the
    // whole preview session instead of recycling it after an idle/lifetime limit.
    sqlx::any::install_default_drivers();
    let pool = sqlx::any::AnyPoolOptions::new()
        .max_connections(1)
        .idle_timeout(None)
        .max_lifetime(None)
        .connect("sqlite::memory:")
        .await?;
    let db = Database {
        pool,
        postgres: false,
    };
    db.migrate().await?;
    let engine = Engine {
        db,
        api: Arc::new(PreviewApi),
        tenant: "menu_preview".into(),
        bot_id: 99,
        username: "preview_bot".into(),
        access: Access::restricted([CHAT], [USER])?,
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        // With ENCRYPTION_KEY set, /ai can keep a key as a deployment does;
        // without it the page says the host has none, as before.
        ai: Arc::new(gouer::moderation::ai::Service::from_encryption_key(
            std::env::var("ENCRYPTION_KEY").ok().as_deref(),
        )?),
    };
    engine.bind(CHAT, USER).await?;
    // As the runtime does at startup: the clone prices in force (app.env's
    // here) become the products a buyer can order.
    if let Ok(Some(Ok(trc20))) = gouer::payments::trc20::effective(&engine.db, &engine.tenant).await
    {
        gouer::payments::trc20::sync_products(&engine.db, &engine.tenant, &trc20).await?;
    }
    for (id, name) in [
        (900000002, "小兔 · 範例成員"),
        (900000003, "小舖 · 範例成員"),
    ] {
        engine
            .db
            .save_user(
                &engine.tenant,
                &serde_json::from_value(json!({"id":id,"first_name":name}))?,
            )
            .await?;
        sqlx::query("INSERT INTO message_history (tenant,chat_id,user_id,message_id,sent_at) VALUES (?,?,?,?,?)")
            .bind(&engine.tenant).bind(CHAT).bind(id).bind(id).bind(now()).execute(&engine.db.pool).await?;
    }
    let state = Arc::new(Preview {
        engine,
        latest: Mutex::new(None),
        sequence: AtomicI64::new(100),
        queued: Mutex::default(),
    });
    let app = Router::new()
        .route(
            "/",
            get(|| async { Html(include_str!("../Docs/previews/功能選單預覽.html")) }),
        )
        .route("/event", post(event))
        .with_state(state);
    let port = std::env::var("GOUER_PREVIEW_PORT")
        .unwrap_or_else(|_| "0".into())
        .parse::<u16>()?;
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    println!("http://{}", listener.local_addr()?);
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
