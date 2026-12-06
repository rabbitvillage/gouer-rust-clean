//! Single screen (D6): handled commands and typed inputs are removed, a private
//! chat keeps one current menu at the bottom, and mistakes are transient hints.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        ui,
    },
    db::Database,
    model::{Effect, Update},
    runtime::execute_job_at,
};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicI64, Ordering},
};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 2;

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    sequence: AtomicI64,
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        Ok(match method {
            "getChatMember" => match body["user_id"].as_i64() {
                Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
                _ => {
                    json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true})
                }
            },
            "getChat" => json!({"id":body["chat_id"],"type":"supergroup","title":"測試群"}),
            "getChatMemberCount" => json!(3),
            "sendMessage" => {
                json!({"message_id":1000+self.sequence.fetch_add(1, Ordering::SeqCst),"date":AT,"chat":{"id":body["chat_id"]}})
            }
            "editMessageText" => {
                json!({"message_id":body["message_id"],"date":AT,"chat":{"id":body["chat_id"]}})
            }
            _ => json!(true),
        })
    }
    async fn upload(
        &self,
        method: &str,
        _: &str,
        _: Vec<u8>,
        _: &str,
        body: Value,
    ) -> Result<Value, ApiError> {
        self.call(method, body).await
    }
}
async fn setup() -> Result<(Engine, Arc<Api>)> {
    let db = Database::connect(
        &std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()),
    )
    .await?;
    db.migrate().await?;
    let api = Arc::new(Api::default());
    let e = Engine {
        db,
        api: api.clone(),
        tenant: uuid::Uuid::new_v4().simple().to_string(),
        bot_id: 99,
        username: "test_bot".into(),
        access: Access::all(),
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    };
    e.bind(CHAT, OWNER).await?;
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
fn private(id: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":OWNER,"type":"private"},"from":{"id":OWNER,"first_name":"O"},"text":text}})).unwrap()
}
fn group(id: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":OWNER,"first_name":"O"},"text":text}})).unwrap()
}
fn click(id: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb{id}"),"from":{"id":OWNER,"first_name":"O"},"data":data,"message":{"message_id":11,"date":AT,"chat":{"id":OWNER,"type":"private"},"from":{"id":99,"is_bot":true},"text":"menu"}}})).unwrap()
}
fn removal(effects: &[Effect], chat: i64, message: i64) -> bool {
    effects.iter().any(|x| {
        x.method == "deleteMessage" && x.body["chat_id"] == chat && x.body["message_id"] == message
    })
}
async fn pump(e: &Engine) -> Result<()> {
    while let Some(job) = e.db.claim_job(&e.tenant, AT).await? {
        execute_job_at(e, &job, AT).await?;
    }
    Ok(())
}
fn deleted(api: &Api) -> Vec<i64> {
    api.calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, _)| m.starts_with("deleteMessage"))
        .flat_map(|(_, b)| {
            b["message_ids"]
                .as_array()
                .map(|ids| ids.iter().filter_map(Value::as_i64).collect::<Vec<_>>())
                .unwrap_or_else(|| b["message_id"].as_i64().into_iter().collect())
        })
        .collect()
}

#[tokio::test]
async fn a_private_command_opens_the_screen_and_is_removed() -> Result<()> {
    let (e, _) = setup().await?;
    let effects = e.handle(&private(1, "/start"), AT).await?;
    let menu = effects
        .iter()
        .find(|x| x.body.get("reply_markup").is_some())
        .unwrap();
    assert_eq!(menu.body["_after_send"]["screen"], true);
    assert!(removal(&effects, OWNER, 1));
    Ok(())
}

#[tokio::test]
async fn typed_input_updates_the_screen_in_place_and_mistakes_are_hints() -> Result<()> {
    let (e, _) = setup().await?;
    e.handle(&click(2, &format!("f:{CHAT}:spam:mute_seconds")), AT)
        .await?;
    let effects = e.handle(&private(3, "600"), AT).await?;
    let menu = effects
        .iter()
        .find(|x| x.method == "editMessageText")
        .unwrap();
    assert_eq!(menu.body["message_id"], 11);
    assert_eq!(menu.body["_after_send"]["screen"], true);
    assert!(removal(&effects, OWNER, 3));
    // A mistake: one hint, the typed text removed, the prompt kept.
    e.handle(&click(4, &format!("f:{CHAT}:spam:mute_seconds")), AT)
        .await?;
    let wrong = private(5, "not a number");
    e.db.receive(&e.tenant, &wrong).await?;
    e.process(&wrong, AT).await?;
    let bodies: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM jobs WHERE tenant=? AND chat_id=? ORDER BY id"),
    )
    .bind(&e.tenant)
    .bind(OWNER)
    .fetch_all(&e.db.pool)
    .await?;
    assert!(
        bodies.iter().any(|b| b.contains("\"hint\":true")),
        "{bodies:?}"
    );
    assert!(
        bodies
            .iter()
            .any(|b| b.contains("deleteMessage") && b.contains("\"message_id\":5"))
    );
    assert!(
        gouer::bot::settings::session(&e.db, &e.tenant, OWNER, AT)
            .await?
            .is_some()
    );
    Ok(())
}

#[tokio::test]
async fn a_new_screen_retires_the_previous_screen_and_the_hint_once_delivered() -> Result<()> {
    let (e, api) = setup().await?;
    let send = |text: &str, screen: bool| {
        let mut effect = Effect::message(OWNER, text);
        if screen {
            ui::mark_screen(&mut effect);
        } else {
            ui::mark_hint(&mut effect);
        }
        effect
    };
    for (key, effect) in [
        ("one", send("screen one", true)),
        ("hint", send("hint", false)),
        ("two", send("screen two", true)),
    ] {
        e.db.enqueue(
            &format!("{}:{key}", e.tenant),
            &e.scope(OWNER),
            "telegram",
            &serde_json::to_value(effect)?,
            AT,
        )
        .await?;
        pump(&e).await?;
    }
    // Screen one was 1000, the hint 1001, screen two 1002.
    let mut gone = deleted(&api);
    gone.sort_unstable();
    assert_eq!(gone, vec![1000, 1001]);
    // Editing the current screen in place removes nothing.
    let mut edit = Effect::new(
        "editMessageText",
        json!({"chat_id":OWNER,"message_id":1002,"text":"screen two, updated"}),
    );
    ui::mark_screen(&mut edit);
    e.db.enqueue(
        &format!("{}:edit", e.tenant),
        &e.scope(OWNER),
        "telegram",
        &serde_json::to_value(edit)?,
        AT,
    )
    .await?;
    pump(&e).await?;
    let mut gone = deleted(&api);
    gone.sort_unstable();
    assert_eq!(gone, vec![1000, 1001]);
    Ok(())
}

#[tokio::test]
async fn handled_group_commands_are_removed_too() -> Result<()> {
    let (e, _) = setup().await?;
    let effects = e.handle(&group(7, "/help"), AT).await?;
    assert!(removal(&effects, CHAT, 7), "{effects:?}");
    // Ordinary chat is left alone.
    let effects = e.handle(&group(8, "hello everyone"), AT).await?;
    assert!(!removal(&effects, CHAT, 8));
    Ok(())
}
