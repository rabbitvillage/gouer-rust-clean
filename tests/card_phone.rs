//! 名片「顯示手機號」 (09-26): the Bot API never shows a member's number, so
//! the identity service is asked (by @username) and only a number the member
//! made visible is printed. Speed first: the card goes at once with the stored
//! number and is replaced in place if the number turns out to have changed.
use anyhow::Result;
use async_trait::async_trait;
use axum::{
    Router,
    extract::{Query, State},
    http::StatusCode,
    response::IntoResponse,
    routing::get,
};
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        cards::CardSettings,
        engine::Engine,
    },
    db::Database,
    model::Update,
    moderation::identity::IdentityClient,
    runtime::execute_job_at,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 2;
const ADMIN: i64 = 7;

/// Per @username: the reply and how long it takes.
type Replies = HashMap<String, (StatusCode, Value, Duration)>;
#[derive(Clone, Default)]
struct Service {
    replies: Arc<Mutex<Replies>>,
    calls: Arc<Mutex<Vec<String>>>,
}
impl Service {
    fn calls(&self, name: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| *c == name)
            .count()
    }
}
async fn lookup(
    State(service): State<Service>,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    // Without a username the bot asks by id, naming the group: "id:<user>@<chat>".
    let name = match query.get("username") {
        Some(name) => name.clone(),
        None => format!(
            "id:{}@{}",
            query.get("user_id").cloned().unwrap_or_default(),
            query.get("chat_id").cloned().unwrap_or_default()
        ),
    };
    service.calls.lock().unwrap().push(name.clone());
    let reply = service.replies.lock().unwrap().get(&name).cloned();
    let (status, body, delay) = reply.unwrap_or((StatusCode::NOT_FOUND, json!({}), Duration::ZERO));
    tokio::time::sleep(delay).await;
    (
        status,
        [("content-type", "application/json")],
        body.to_string(),
    )
}

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
}
impl Api {
    fn count(&self, method: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .count()
    }
    fn last(&self, method: &str) -> Option<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(m, _)| m == method)
            .map(|(_, b)| b.clone())
    }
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
                Some(ADMIN) | Some(99) => json!({"status":"administrator",
                    "can_delete_messages":true,"can_restrict_members":true,"user":{"id":body["user_id"]}}),
                // A member who has not posted yet: the platform knows them.
                Some(510) => json!({"status":"member","user":{"id":510,"is_bot":false,
                    "first_name":"Newly","username":"just_named"}}),
                _ => json!({"status":"member","user":{"id":body["user_id"]}}),
            },
            "getChat" => json!({"id":CHAT,"type":"supergroup","title":"測試群"}),
            "getUserProfilePhotos" => json!({"total_count":0,"photos":[]}),
            // A delivered (or replaced) card: the platform's sizes of the picture.
            "sendPhoto" | "editMessageMedia" => json!({"message_id":700,"date":AT,
                "chat":{"id":body["chat_id"]},
                "photo":[{"file_id":format!("{method}-card"),"file_unique_id":"c","width":1040,"height":540}]}),
            "sendMessage" => json!({"message_id":500,"date":AT,"chat":{"id":body["chat_id"]}}),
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
async fn setup(
    show_phone: bool,
) -> Result<(Engine, Service, Arc<Api>, tokio::task::JoinHandle<()>)> {
    let service = Service::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let router = Router::new()
        .route("/getuserfull", get(lookup))
        .with_state(service.clone());
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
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
        identity: Some(IdentityClient::new(&base, None)?),
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    };
    e.bind(CHAT, OWNER).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "permission",
        &json!({"permissions":["all"],"revision":1}),
    )
    .await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "card",
        &CardSettings {
            enabled: true,
            show_phone,
            // The administrator calls cards up: on 名片呼叫名單 (1.1).
            trigger_users: vec![ADMIN],
            // Everyone mentioned gets a card (09-30: not only the listed).
            listed_only: false,
            ..Default::default()
        },
    )
    .await?;
    Ok((e, service, api, server))
}
fn reply(service: &Service, name: &str, id: i64, body: Value, delay: Duration) {
    let mut body = body;
    body["user_id"] = json!(id);
    service
        .replies
        .lock()
        .unwrap()
        .insert(name.into(), (StatusCode::OK, body, delay));
}
/// An administrator @mentions `target` (with or without a username).
fn mention(id: i64, target: i64, username: &str, at: i64) -> Update {
    let mut user = json!({"id":target,"is_bot":false,"first_name":"Target"});
    if !username.is_empty() {
        user["username"] = json!(username);
    }
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":at,
        "chat":{"id":CHAT,"type":"supergroup"},"from":{"id":ADMIN,"first_name":"A"},"text":"X",
        "entities":[{"type":"text_mention","offset":0,"length":1,"user":user}]}}))
    .unwrap()
}
/// The stored number and when it was asked, if any.
async fn stored(e: &Engine, user: i64) -> Result<Option<(String, i64)>> {
    Ok(sqlx::query_as(
        &e.db
            .sql("SELECT phone,checked_at FROM member_phones WHERE tenant=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(user)
    .fetch_optional(&e.db.pool)
    .await?)
}
/// Whether each queued card (oldest first) carries a number.
async fn cards(e: &Engine) -> Result<Vec<bool>> {
    let rows: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM jobs WHERE tenant=? AND kind='telegram' ORDER BY due_at,id"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|b| serde_json::from_str::<Value>(&b).ok())
        .filter(|v| v["method"] == "sendPhoto")
        .map(|v| v["body"]["_card"]["phone"] == true)
        .collect())
}

/// Send what is queued (the cards), as the runner would.
async fn pump(e: &Engine, at: i64) -> Result<()> {
    while let Some(job) = e.db.claim_job(&e.tenant, at).await? {
        execute_job_at(e, &job, at).await?;
    }
    Ok(())
}
/// Wait for something the background recheck does.
async fn eventually(mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..60 {
        if done() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    done()
}
async fn store(e: &Engine, user: i64, phone: &str, at: i64) -> Result<()> {
    sqlx::query(
        &e.db
            .sql("INSERT INTO member_phones (tenant,user_id,phone,checked_at) VALUES (?,?,?,?)"),
    )
    .bind(&e.tenant)
    .bind(user)
    .bind(phone)
    .bind(at)
    .execute(&e.db.pool)
    .await?;
    Ok(())
}

#[tokio::test]
async fn the_card_goes_at_once_with_the_stored_number_and_a_new_one_replaces_it() -> Result<()> {
    let (e, service, api, _server) = setup(true).await?;
    store(&e, 501, "+8613800138000", AT - 10 * 86_400).await?;
    reply(
        &service,
        "moved_one",
        501,
        json!({"phone":"8613900000000"}),
        Duration::ZERO,
    );
    // Queued at once with the stored number; nobody is asked yet.
    e.handle(&mention(1, 501, "moved_one", AT), AT).await?;
    assert_eq!(cards(&e).await?, vec![true]);
    assert_eq!(service.calls("moved_one"), 0);
    // Out it goes; behind it the number is asked again, it changed, and the
    // same message gets the redrawn picture (edited, never deleted).
    pump(&e, AT).await?;
    assert_eq!(api.count("sendPhoto"), 1);
    assert!(eventually(|| api.count("editMessageMedia") == 1).await);
    let edit = api.last("editMessageMedia").unwrap();
    assert_eq!(
        (edit["chat_id"].as_i64(), edit["message_id"].as_i64()),
        (Some(CHAT), Some(700))
    );
    assert_eq!(edit["media"]["media"], "attach://card");
    assert_eq!(api.count("deleteMessage"), 0);
    assert_eq!(stored(&e, 501).await?, Some(("+8613900000000".into(), AT)));
    // The next card carries the new number and is not asked about again
    // right away.
    e.handle(&mention(2, 501, "moved_one", AT + 30), AT + 30)
        .await?;
    pump(&e, AT + 30).await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(service.calls("moved_one"), 1);
    assert_eq!(api.count("editMessageMedia"), 1);
    Ok(())
}

#[tokio::test]
async fn a_first_card_is_not_held_for_the_number_which_is_added_after() -> Result<()> {
    let (e, service, api, _server) = setup(true).await?;
    reply(
        &service,
        "new_one",
        502,
        json!({"phone":"8613800138000"}),
        Duration::from_millis(300),
    );
    e.handle(&mention(1, 502, "new_one", AT), AT).await?;
    // Queued without asking anyone: the lookup waits until the card is out.
    assert_eq!(cards(&e).await?, vec![false]);
    assert_eq!(service.calls("new_one"), 0);
    pump(&e, AT).await?;
    assert!(eventually(|| api.count("editMessageMedia") == 1).await);
    assert_eq!(stored(&e, 502).await?, Some(("+8613800138000".into(), AT)));
    Ok(())
}

#[tokio::test]
async fn an_unchanged_number_and_a_failing_service_leave_the_card_alone() -> Result<()> {
    let (e, service, api, _server) = setup(true).await?;
    store(&e, 503, "+8613800138000", AT - 86_400).await?;
    reply(
        &service,
        "same_one",
        503,
        json!({"phone":"8613800138000"}),
        Duration::ZERO,
    );
    e.handle(&mention(1, 503, "same_one", AT), AT).await?;
    pump(&e, AT).await?;
    assert!(eventually(|| service.calls("same_one") == 1).await);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(api.count("editMessageMedia"), 0);
    // A failure: nothing stored, nothing edited, not asked again at once.
    service.replies.lock().unwrap().insert(
        "broken_one".into(),
        (StatusCode::INTERNAL_SERVER_ERROR, json!({}), Duration::ZERO),
    );
    e.handle(&mention(2, 504, "broken_one", AT), AT).await?;
    pump(&e, AT).await?;
    assert!(eventually(|| service.calls("broken_one") == 1).await);
    e.handle(&mention(3, 504, "broken_one", AT + 30), AT + 30)
        .await?;
    pump(&e, AT + 30).await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(service.calls("broken_one"), 1);
    assert_eq!(stored(&e, 504).await?, None);
    assert_eq!(api.count("editMessageMedia"), 0);
    Ok(())
}

#[tokio::test]
async fn hidden_numbers_members_without_usernames_and_the_switch_off_print_nothing() -> Result<()> {
    let (e, service, api, _server) = setup(true).await?;
    // Hidden: stored as "none visible"; the card stays as it is.
    reply(&service, "hidden_one", 505, json!({}), Duration::ZERO);
    e.handle(&mention(1, 505, "hidden_one", AT), AT).await?;
    pump(&e, AT).await?;
    assert!(eventually(|| service.calls("hidden_one") == 1).await);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(stored(&e, 505).await?, Some((String::new(), AT)));
    assert_eq!(api.count("editMessageMedia"), 0);
    // No @username and not found by id either: nothing printed.
    e.handle(&mention(2, 506, "", AT), AT).await?;
    pump(&e, AT).await?;
    assert!(eventually(|| service.calls(&format!("id:506@{CHAT}")) == 1).await);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(api.count("editMessageMedia"), 0);
    // Switched off: no number, no lookup, no recheck.
    let (e, service, api, _server) = setup(false).await?;
    store(&e, 507, "+8613800138000", AT).await?;
    e.handle(&mention(3, 507, "off_one", AT), AT).await?;
    assert_eq!(cards(&e).await?, vec![false]);
    pump(&e, AT).await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(service.calls.lock().unwrap().is_empty());
    assert_eq!(api.count("editMessageMedia"), 0);
    Ok(())
}

#[tokio::test]
async fn a_member_who_posts_has_the_number_looked_up_ahead() -> Result<()> {
    let (e, service, _api, _server) = setup(true).await?;
    reply(
        &service,
        "chatty",
        508,
        json!({"phone":"8613800138000"}),
        Duration::ZERO,
    );
    let post: Update = serde_json::from_value(json!({"update_id":1,"message":{"message_id":1,
        "date":AT,"chat":{"id":CHAT,"type":"supergroup"},
        "from":{"id":508,"is_bot":false,"first_name":"C","username":"chatty"},"text":"hi"}}))?;
    e.handle(&post, AT).await?;
    assert!(eventually(|| service.calls("chatty") == 1).await);
    for _ in 0..40 {
        if stored(&e, 508).await?.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Already stored: the very first card carries it.
    e.handle(&mention(2, 508, "chatty", AT), AT).await?;
    assert_eq!(cards(&e).await?, vec![true]);
    assert_eq!(service.calls("chatty"), 1);
    Ok(())
}

#[tokio::test]
async fn a_member_without_a_username_is_found_by_id_in_the_group() -> Result<()> {
    let (e, service, api, _server) = setup(true).await?;
    reply(
        &service,
        &format!("id:509@{CHAT}"),
        509,
        json!({"phone":"8613800138000"}),
        Duration::ZERO,
    );
    e.handle(&mention(1, 509, "", AT), AT).await?;
    assert_eq!(cards(&e).await?, vec![false]);
    pump(&e, AT).await?;
    assert!(eventually(|| api.count("editMessageMedia") == 1).await);
    assert_eq!(stored(&e, 509).await?, Some(("+8613800138000".into(), AT)));
    // The card's 更多 page says so in every language (it used to ask for an
    // @username).
    for (language, says) in [
        ("zh-TW", "沒有 @用戶名也能查"),
        ("zh-CN", "没有 @用户名也能查"),
        ("en", "no @username needed"),
    ] {
        e.db.set_preferences(&e.tenant, OWNER, language, "Asia/Shanghai")
            .await?;
        let click: Update = serde_json::from_value(json!({"update_id":9,"callback_query":{
            "id":"cb","data":format!("m:{CHAT}:card:more"),
            "from":{"id":OWNER,"first_name":"Owner"},
            "message":{"message_id":11,"date":AT,"chat":{"id":OWNER,"type":"private"},
                "from":{"id":99,"is_bot":true},"text":"menu"}}}))?;
        let effects = e.handle(&click, AT).await?;
        let page = effects
            .iter()
            .find(|effect| effect.body.get("reply_markup").is_some())
            .expect("the page");
        let text = page.body["text"].as_str().unwrap_or_default();
        assert!(text.contains(says), "{language}: {text}");
        assert!(
            !text.contains("要有 @") && !text.contains("needs an @username"),
            "{language}: {text}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn an_at_username_the_bot_never_saw_post_still_gets_a_card() -> Result<()> {
    let (e, service, api, _server) = setup(true).await?;
    reply(
        &service,
        "just_named",
        510,
        json!({"phone":"8613800138000"}),
        Duration::ZERO,
    );
    // Typed as @just_named (a plain mention: no account data in the message).
    let update: Update = serde_json::from_value(json!({"update_id":1,"message":{"message_id":1,
        "date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":ADMIN,"first_name":"A"},
        "text":"@just_named","entities":[{"type":"mention","offset":0,"length":11}]}}))?;
    e.handle(&update, AT).await?;
    // Found through the lookup service, confirmed with the platform, carded.
    assert_eq!(cards(&e).await?.len(), 1);
    let name: Option<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM users WHERE tenant=? AND user_id=510"),
    )
    .bind(&e.tenant)
    .fetch_optional(&e.db.pool)
    .await?;
    assert!(name.is_some_and(|b| b.contains("just_named")));
    // Its number comes behind, as for anyone.
    pump(&e, AT).await?;
    assert!(eventually(|| api.count("editMessageMedia") == 1).await);
    // A name nobody has: no card, and no error.
    e.handle(
        &serde_json::from_value(json!({"update_id":2,"message":{"message_id":2,
            "date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":ADMIN,"first_name":"A"},
            "text":"@nobody_named","entities":[{"type":"mention","offset":0,"length":13}]}}))?,
        AT,
    )
    .await?;
    assert_eq!(cards(&e).await?.len(), 1);
    Ok(())
}
