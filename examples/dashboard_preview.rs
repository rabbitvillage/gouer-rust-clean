//! Local preview of the web dashboard (網頁後台, 10-20; 10-21 原生改版) backed
//! by the real engine and a synthetic platform, like `menu_preview`: no
//! credentials are loaded, nothing reaches Telegram, and the database is in
//! memory. An example group is bound (the bot its administrator) with a few
//! settings and today's numbers, so 我的群組, the overview and the settings
//! pages have something to show. Prints a sign-in link for the example
//! owner; GOUER_PREVIEW_PORT picks the port.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    dashboard::{self, api::WebInput},
    db::{Database, now},
    moderation::modlog,
};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering},
};

/// Message numbers the stand-in platform gives.
static SENT: AtomicI64 = AtomicI64::new(5000);

const CHAT: i64 = -100900001;
const USER: i64 = 900000001;
/// A small picture for any file the preview is asked to fetch.
const PICTURE: &[u8] = include_bytes!("../assets/cardart/glass-background.png");

struct PreviewApi;
#[async_trait]
impl BotApi for PreviewApi {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        Ok(match method {
            "getChat" => {
                json!({"id":body["chat_id"],"type":"supergroup","title":"兔測 · 選單示範","description":"這是範例群組，操作僅保存在本機記憶體。"})
            }
            "getChatMember" if body["user_id"] == USER => {
                json!({"status":"creator","user":{"id":USER}})
            }
            "getChatMember" if body["user_id"] == 99 => {
                json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true,"can_invite_users":true,"can_pin_messages":true})
            }
            "getChatMember" => {
                json!({"status":"member","user":{"id":body["user_id"],"first_name":"小舖 · 範例成員"}})
            }
            "getChatAdministrators" => json!([{"status":"creator","user":{"id":USER}}]),
            "getChatMemberCount" => json!(12),
            "getMe" => {
                json!({"id":99,"is_bot":true,"first_name":"示範群管示範","username":"preview_bot"})
            }
            "deleteMessage"
            | "deleteMessages"
            | "editMessageText"
            | "editMessageCaption"
            | "editMessageReplyMarkup"
            | "answerCallbackQuery"
            | "sendChatAction" => json!(true),
            // What the job runner sends (a card, a notice): answered as
            // Telegram would, and nothing leaves this machine.
            m if m.starts_with("send") => {
                json!({"message_id": SENT.fetch_add(1, Ordering::Relaxed), "date": now(), "chat": {"id": body["chat_id"]}})
            }
            _ => return Err(ApiError::ScopeDenied),
        })
    }
    async fn download(&self, _file_id: &str, _max_size: usize) -> Result<Vec<u8>, ApiError> {
        Ok(PICTURE.to_vec())
    }
    async fn upload(
        &self,
        method: &str,
        field: &str,
        bytes: Vec<u8>,
        _filename: &str,
        body: Value,
    ) -> Result<Value, ApiError> {
        // A file sent from the page: answered as Telegram would, naming it.
        let id = format!("preview-{field}-{}", bytes.len());
        let file = json!({"file_id": id, "file_unique_id": id, "file_size": bytes.len(), "width": 640, "height": 360});
        let mut message = json!({"message_id": SENT.fetch_add(1, Ordering::Relaxed), "date": now(), "chat": {"id": body["chat_id"], "type": "private"}});
        message[field] = if method == "sendPhoto" {
            json!([file])
        } else {
            file
        };
        Ok(message)
    }
}

#[tokio::main]
async fn main() -> Result<()> {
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
    // As the service has it with the page on: what reaches a private chat
    // while its person is on the page is kept for the notification drawer.
    let engine = Engine {
        db,
        api: Arc::new(dashboard::mirror::MirrorApi::new(Arc::new(PreviewApi))),
        tenant: "main".into(),
        bot_id: 99,
        username: "preview_bot".into(),
        access: Access::restricted([CHAT], [USER])?,
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::new(gouer::moderation::ai::Service::from_encryption_key(
            std::env::var("ENCRYPTION_KEY").ok().as_deref(),
        )?),
    };
    engine.bind(CHAT, USER).await?;
    engine
        .db
        .save_user(
            &engine.tenant,
            &serde_json::from_value(
                json!({"id":USER,"first_name":"示範業主","username":"demo_owner"}),
            )?,
        )
        .await?;
    seed(&engine).await?;
    let port = std::env::var("GOUER_PREVIEW_PORT")
        .unwrap_or_else(|_| "0".into())
        .parse::<u16>()?;
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    let address = listener.local_addr()?;
    let config = dashboard::Config::parse(
        &format!("http://127.0.0.1:{}", address.port()),
        &address.to_string(),
        "main",
        std::env::var("DASHBOARD_LOGIN_WIDGET").is_ok_and(|v| v == "on"),
        7,
        "123456:PREVIEWPREVIEWPREVIEWPREVIEW",
    )?;
    dashboard::set_global(Some(config.clone()));
    dashboard::set_ready(true);
    let token = dashboard::auth::issue(&engine.db, &engine.tenant, USER, now())
        .await?
        .expect("first link");
    println!("http://{address}/login#t={token}");
    // The job runner, as the service runs it: queued sends (a card preview,
    // a group's post) go to the stand-in platform.
    let runner = engine.clone();
    tokio::spawn(async move {
        loop {
            while let Ok(Some(job)) = runner.db.claim_job(&runner.tenant, now()).await {
                let _ = gouer::runtime::execute_job_at(&runner, &job, now()).await;
            }
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        }
    });
    let app = dashboard::router(engine, Arc::default(), config);
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

/// The example group as an owner would have set it up: a welcome, the
/// anti-spam rule and verification on, and today's comings and goings.
async fn seed(engine: &Engine) -> Result<()> {
    let scope = engine.scope(CHAT);
    let owner = engine
        .db
        .user(&engine.tenant, USER)
        .await?
        .unwrap_or_default();
    for (module, field, text) in [
        ("welcome", "text", "歡迎 {AT} 加入兔測！請先看置頂公告。"),
        ("welcome", "enabled", "true"),
        ("verification", "enabled", "true"),
        ("spam", "enabled", "true"),
        ("night", "start_hour", "23:30"),
    ] {
        let message = dashboard::api::web_message(&owner, WebInput::text(text))?;
        engine
            .set_setting_from_web(&scope, module, field, &message, USER)
            .await?;
    }
    let at = now();
    for (member, name) in [(900000101_i64, "小舖 · 新成員"), (900000102, "路過的人")] {
        engine
            .db
            .save_user(
                &engine.tenant,
                &serde_json::from_value(json!({"id":member,"first_name":name}))?,
            )
            .await?;
        sqlx::query(&engine.db.sql(
            "INSERT INTO member_events (tenant,chat_id,user_id,cycle,kind,at) VALUES (?,?,?,?,?,?)",
        ))
        .bind(&engine.tenant)
        .bind(CHAT)
        .bind(member)
        .bind("preview")
        .bind("join")
        .bind(at - 600)
        .execute(&engine.db.pool)
        .await?;
        for n in 0..3_i64 {
            sqlx::query(&engine.db.sql(
                "INSERT INTO message_history (tenant,chat_id,user_id,message_id,sent_at) VALUES (?,?,?,?,?)",
            ))
            .bind(&engine.tenant)
            .bind(CHAT)
            .bind(member)
            .bind(member % 1000 * 10 + n)
            .bind(at - 300 + n)
            .execute(&engine.db.pool)
            .await?;
        }
    }
    modlog::record(
        &engine.db,
        &scope,
        "preview-ban",
        &modlog::Entry::new(0, 900000102, "ban", "spam"),
        at - 120,
    )
    .await?;
    Ok(())
}
