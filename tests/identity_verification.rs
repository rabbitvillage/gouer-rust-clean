use anyhow::Result;
use async_trait::async_trait;
use axum::{
    Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::get,
};
use gouer::{
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    db::Database,
    model::{Update, User},
    moderation::{
        auth,
        identity::{IdentityClient, LookupError},
    },
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

const AT: i64 = 1_800_000_000;
const CHAT: i64 = -1001;
type RecordedLookup = (String, Option<String>);
#[derive(Clone)]
struct ServerState {
    reply: Arc<Mutex<(StatusCode, String)>>,
    calls: Arc<Mutex<Vec<RecordedLookup>>>,
    /// Every lookup's whole query (user_id, chat_id…).
    queries: Arc<Mutex<Vec<HashMap<String, String>>>>,
    delay: Duration,
}
struct Server {
    base: String,
    state: ServerState,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn service(
    State(state): State<ServerState>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> impl IntoResponse {
    state.queries.lock().unwrap().push(query.clone());
    state.calls.lock().unwrap().push((
        query.get("username").cloned().unwrap_or_default(),
        headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned),
    ));
    tokio::time::sleep(state.delay).await;
    let (status, body) = state.reply.lock().unwrap().clone();
    (
        status,
        [
            ("content-type", "application/json"),
            ("location", "/redirected"),
        ],
        body,
    )
}
async fn server(body: Value, delay: Duration) -> Result<Server> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let state = ServerState {
        reply: Arc::new(Mutex::new((StatusCode::OK, body.to_string()))),
        calls: Arc::default(),
        queries: Arc::default(),
        delay,
    };
    let router = Router::new()
        .route("/getuserfull", get(service))
        .route("/redirected", get(service))
        .with_state(state.clone());
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    Ok(Server { base, state, task })
}
fn user() -> User {
    User {
        id: 42,
        username: "example_user".into(),
        first_name: "Member".into(),
        ..Default::default()
    }
}
#[derive(Default)]
struct Bot;
#[async_trait]
impl BotApi for Bot {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        Ok(match method {
            "getChat" => {
                json!({"id":body["chat_id"],"type":"supergroup","permissions":{"can_send_messages":true}})
            }
            "getChatMember" => {
                json!({"status":"administrator","can_restrict_members":true,"can_invite_users":true})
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
async fn engine(client: Option<IdentityClient>) -> Result<Engine> {
    engine_url(
        client,
        &std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()),
    )
    .await
}
async fn engine_url(client: Option<IdentityClient>, url: &str) -> Result<Engine> {
    let db = Database::connect(url).await?;
    db.migrate().await?;
    Ok(Engine {
        db,
        api: Arc::new(Bot),
        tenant: uuid::Uuid::new_v4().simple().to_string(),
        bot_id: 99,
        username: "test_bot".into(),
        access: gouer::access::Access::all(),
        identity: client,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    })
}
fn event(member: User, request: bool) -> Update {
    if request {
        serde_json::from_value(json!({"update_id":1,"chat_join_request":{"chat":{"id":CHAT,"type":"supergroup","title":"Test"},"from":member,"date":AT,"user_chat_id":42}})).unwrap()
    } else {
        serde_json::from_value(json!({"update_id":1,"message":{"message_id":1,"date":AT,"chat":{"id":CHAT,"type":"supergroup","title":"Test"},"from":member,"new_chat_members":[member]}})).unwrap()
    }
}
async fn pending(e: &Engine) -> Result<i64> {
    Ok(sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM verifications WHERE tenant=? AND state='pending'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?)
}
async fn enable(e: &Engine) -> Result<()> {
    e.db.put_settings(
        &e.scope(CHAT),
        "verification",
        &auth::Settings {
            enabled: true,
            auto_pass: true,
            auto_phone_888: true,
            ..Default::default()
        },
    )
    .await
}

#[tokio::test]
async fn service_requires_matching_numeric_identity_and_never_accepts_redirects_or_oversize()
-> Result<()> {
    let s = server(
        json!({"user_id":42,"phone":"888 1234","usernames":["ABCD"],"gifts":[]}),
        Duration::ZERO,
    )
    .await?;
    let client = IdentityClient::new(&s.base, Some("test-identity-key"))?;
    let info = client.full(&user()).await?;
    assert_eq!(info["user_id"], 42);
    assert_eq!(
        s.state.calls.lock().unwrap()[0],
        (
            "example_user".into(),
            Some("Bearer test-identity-key".into())
        )
    );
    for value in [
        json!({"user_id":43,"phone":"8881234"}),
        json!({"phone":"8881234"}),
        json!({"user_id":42,"id":43}),
        json!({"user_id":42,"usernames":["not an account"]}),
        json!({"user_id":42,"gifts":[{"name":"pepe"}]}),
    ] {
        *s.state.reply.lock().unwrap() = (StatusCode::OK, value.to_string());
        assert!(client.full(&user()).await.is_err());
    }
    *s.state.reply.lock().unwrap() = (
        StatusCode::OK,
        json!({"id":"42","usernames":[],"gifts":null,"phone":null}).to_string(),
    );
    assert!(client.full(&user()).await.is_ok());
    *s.state.reply.lock().unwrap() = (StatusCode::OK, "x".repeat(65537));
    assert!(matches!(
        client.full(&user()).await,
        Err(LookupError::Invalid)
    ));
    let before = s.state.calls.lock().unwrap().len();
    *s.state.reply.lock().unwrap() = (StatusCode::TEMPORARY_REDIRECT, "{}".into());
    assert!(client.full(&user()).await.is_err());
    assert_eq!(s.state.calls.lock().unwrap().len(), before + 1);
    Ok(())
}

#[tokio::test]
async fn endpoint_and_username_restrictions_prevent_unintended_destinations() -> Result<()> {
    // Plain HTTP to any host is allowed (09-26, testing); the rest still is not.
    assert!(IdentityClient::new("http://example.com", None).is_ok());
    assert!(IdentityClient::new("http://203.0.113.7:8080", None).is_ok());
    for url in [
        "ftp://example.com",
        concat!("http://name:", "secret@example.com"),
        concat!("https://name:", "secret@example.com"),
        "https://example.com/path",
        "https://example.com?key=secret",
        "file:///tmp/info",
    ] {
        assert!(IdentityClient::new(url, None).is_err());
    }
    assert!(IdentityClient::new("https://example.com", Some("bad\nvalue")).is_err());
    let s = server(json!({"user_id":42}), Duration::ZERO).await?;
    let client = IdentityClient::new(&s.base, None)?;
    for username in ["x", "../other", "name?data=value", "測試帳號"] {
        let mut user = user();
        user.username = username.into();
        assert!(matches!(client.full(&user).await, Err(LookupError::Input)));
    }
    assert!(s.state.calls.lock().unwrap().is_empty());
    // No username at all: asked by user id instead (09-26).
    let mut nameless = user();
    nameless.username = String::new();
    assert!(client.full_in(&nameless, Some(CHAT)).await.is_ok());
    assert_eq!(s.state.calls.lock().unwrap().len(), 1);
    Ok(())
}

#[tokio::test]
async fn all_original_conditions_require_master_switch_and_correct_evidence() -> Result<()> {
    let mut settings = auth::Settings {
        enabled: true,
        auto_premium: true,
        auto_four_char: true,
        auto_phone_888: true,
        auto_phone_888_four: true,
        auto_nft_name: true,
        auto_nft_gift: true,
        ..Default::default()
    };
    let mut u = user();
    u.is_premium = true;
    assert!(!auth::auto_pass(
        &u,
        &settings,
        Some(&json!({"phone":"8881234"}))
    ));
    assert!(!settings.needs_identity());
    settings.auto_pass = true;
    assert!(auth::auto_pass(&u, &settings, None));
    u.is_premium = false;
    u.username = "Ab12".into();
    assert!(auth::auto_pass(&u, &settings, None));
    let u = user();
    for key in [
        "auto_phone_888",
        "auto_phone_888_four",
        "auto_nft_name",
        "auto_nft_gift",
        "auto_four_char",
    ] {
        let mut value = json!({"enabled":true,"auto_pass":true});
        value[key] = json!(true);
        let settings: auth::Settings = serde_json::from_value(value)?;
        let info = match key {
            "auto_phone_888" => json!({"phone":"888 1234 5678"}),
            "auto_phone_888_four" => json!({"phone":"888 1234"}),
            "auto_nft_name" => json!({"usernames":["collectible_name"]}),
            "auto_nft_gift" => json!({"gifts":["Plush Pepe"]}),
            _ => json!({"usernames":["AB12"]}),
        };
        assert!(auth::auto_pass(&u, &settings, Some(&info)), "{key}");
        assert!(!auth::auto_pass(&u, &settings, None));
        assert!(!auth::auto_pass(&u, &settings, Some(&json!({}))));
    }
    Ok(())
}

#[tokio::test]
async fn matched_external_identity_reaches_both_join_flows_without_retaining_details() -> Result<()>
{
    let s=server(json!({"user_id":42,"phone":"8881234","usernames":["AccountFour"],"gifts":["PrivateGiftName"]}),Duration::ZERO).await?;
    for request in [true, false] {
        let e = engine(Some(IdentityClient::new(&s.base, None)?)).await?;
        enable(&e).await?;
        e.handle(&event(user(), request), AT).await?;
        assert_eq!(pending(&e).await?, 0);
        let bodies: Vec<String> = sqlx::query_scalar(
            &e.db
                .sql("SELECT body FROM audit_log WHERE tenant=? AND action='identity_check'"),
        )
        .bind(&e.tenant)
        .fetch_all(&e.db.pool)
        .await?;
        assert_eq!(bodies.len(), 1);
        assert_eq!(
            serde_json::from_str::<Value>(&bodies[0])?["auto_pass"],
            true
        );
        for private in ["8881234", "AccountFour", "PrivateGiftName", "example_user"] {
            assert!(!bodies[0].contains(private));
        }
        if request {
            let jobs: Vec<String> =
                sqlx::query_scalar(&e.db.sql("SELECT body FROM jobs WHERE tenant=?"))
                    .bind(&e.tenant)
                    .fetch_all(&e.db.pool)
                    .await?;
            assert!(jobs.iter().any(|b| b.contains("approveChatJoinRequest")));
        } else {
            let ready: i64 = sqlx::query_scalar(&e.db.sql(
                "SELECT ready FROM member_visits WHERE tenant=? AND chat_id=? AND user_id=42",
            ))
            .bind(&e.tenant)
            .bind(CHAT)
            .fetch_one(&e.db.pool)
            .await?;
            assert_eq!(ready, 1);
        }
    }
    Ok(())
}

#[tokio::test]
async fn missing_service_bad_response_or_wrong_user_falls_back_to_a_real_challenge() -> Result<()> {
    let s = server(json!({"user_id":43,"phone":"8881234"}), Duration::ZERO).await?;
    for case in 0..4 {
        let client = if case == 0 {
            None
        } else {
            Some(IdentityClient::new(&s.base, None)?)
        };
        if case == 2 {
            *s.state.reply.lock().unwrap() = (StatusCode::BAD_GATEWAY, "{}".into());
        }
        if case == 3 {
            *s.state.reply.lock().unwrap() = (StatusCode::OK, "not json".into());
        }
        let e = engine(client).await?;
        enable(&e).await?;
        let effects = e.handle(&event(user(), true), AT).await?;
        assert_eq!(pending(&e).await?, 1);
        assert!(!effects.iter().any(|e| e.method == "approveChatJoinRequest"));
        let jobs: Vec<String> =
            sqlx::query_scalar(&e.db.sql("SELECT body FROM jobs WHERE tenant=?"))
                .bind(&e.tenant)
                .fetch_all(&e.db.pool)
                .await?;
        assert!(!jobs.iter().any(|b| b.contains("approveChatJoinRequest")));
        assert!(jobs.iter().any(|body| {
            let effect: Value = serde_json::from_str(body).unwrap();
            effect["method"] == "sendMessage"
                && effect["body"]["chat_id"] == 42
                && effect["body"]["reply_markup"]["inline_keyboard"].is_array()
        }));
    }
    Ok(())
}

#[tokio::test]
async fn blacklist_and_local_conditions_do_not_contact_external_service() -> Result<()> {
    let s = server(json!({"user_id":42,"phone":"8881234"}), Duration::ZERO).await?;
    for case in 0..4 {
        let e = engine(Some(IdentityClient::new(&s.base, None)?)).await?;
        let mut u = user();
        let mut setting = auth::Settings {
            enabled: true,
            auto_pass: true,
            auto_phone_888: true,
            ..Default::default()
        };
        match case {
            0 => {
                setting.auto_premium = true;
                u.is_premium = true;
            }
            1 => setting.auto_pass = false,
            2 => u.username.clear(),
            _ => {
                sqlx::query(&e.db.sql("INSERT INTO blacklist(scope,user_id,reason,added_by,created_at) VALUES (?,42,'test',1,?)"))
                    .bind(&e.tenant).bind(AT).execute(&e.db.pool).await?;
            }
        }
        e.db.put_settings(&e.scope(CHAT), "verification", &setting)
            .await?;
        let effects = e.handle(&event(u, true), AT).await?;
        if case == 3 {
            assert!(effects.iter().any(|e| e.method == "declineChatJoinRequest"));
        }
    }
    assert!(s.state.calls.lock().unwrap().is_empty());
    Ok(())
}

#[tokio::test]
async fn delayed_identity_lookup_is_bounded_and_does_not_auto_approve() -> Result<()> {
    let s = server(
        json!({"user_id":42,"phone":"8881234"}),
        Duration::from_secs(10),
    )
    .await?;
    let e = engine(Some(IdentityClient::new(&s.base, None)?)).await?;
    enable(&e).await?;
    tokio::time::timeout(Duration::from_secs(8), e.handle(&event(user(), true), AT)).await??;
    assert_eq!(pending(&e).await?, 1);
    Ok(())
}

#[tokio::test]
async fn one_visit_keeps_its_decision_across_restart_and_a_changed_service() -> Result<()> {
    for first_pass in [false, true] {
        let s = server(
            json!({"user_id":if first_pass {42}else{43},"phone":"8881234"}),
            Duration::ZERO,
        )
        .await?;
        let url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| {
            format!(
                "sqlite:///private/tmp/gouer-identity-{}.sqlite?mode=rwc",
                uuid::Uuid::new_v4()
            )
        });
        let mut e = engine_url(Some(IdentityClient::new(&s.base, None)?), &url).await?;
        enable(&e).await?;
        e.handle(&event(user(), true), AT).await?;
        assert_eq!(s.state.calls.lock().unwrap().len(), 1);
        e.db.pool.close().await;
        e.db = Database::connect(&url).await?;
        e.db.migrate().await?;
        *s.state.reply.lock().unwrap() = (
            StatusCode::OK,
            json!({"user_id":if first_pass {43}else{42},"phone":"8881234"}).to_string(),
        );
        let mut arrival = event(user(), false);
        arrival.update_id = 2;
        arrival.message.as_mut().unwrap().date = AT + 1;
        e.handle(&arrival, AT + 1).await?;
        assert_eq!(
            s.state.calls.lock().unwrap().len(),
            1,
            "a duplicate join must not redo the decision"
        );
        assert_eq!(pending(&e).await?, i64::from(!first_pass));
        let (visit, ready): (String, i64) = sqlx::query_as(&e.db.sql(
            "SELECT cycle,ready FROM member_visits WHERE tenant=? AND chat_id=? AND user_id=42",
        ))
        .bind(&e.tenant)
        .bind(CHAT)
        .fetch_one(&e.db.pool)
        .await?;
        assert_eq!(ready, i64::from(first_pass));
        assert_eq!(
            auth::visit_decision(&e.db, &e.scope(CHAT), 42, &visit).await?,
            Some(first_pass)
        );
        e.db.pool.close().await;
    }
    Ok(())
}

// ---- 09-29 細節修正二 (核表 R79) ------------------------------------------

#[tokio::test]
async fn a_member_without_a_username_is_looked_up_by_id_in_the_group() -> Result<()> {
    // +888 自動放行 asked for an @username although the service finds a
    // member by user id in the group they joined (as the card does).
    let s = server(json!({"user_id":42,"phone":"8881234"}), Duration::ZERO).await?;
    let e = engine(Some(IdentityClient::new(&s.base, None)?)).await?;
    enable(&e).await?;
    let mut nameless = user();
    nameless.username.clear();
    e.handle(&event(nameless.clone(), false), AT).await?;
    assert_eq!(pending(&e).await?, 0);
    {
        let queries = s.state.queries.lock().unwrap();
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].get("user_id").map(String::as_str), Some("42"));
        assert_eq!(
            queries[0].get("chat_id").map(String::as_str),
            Some(CHAT.to_string().as_str())
        );
        assert!(!queries[0].contains_key("username"));
    }
    let ready: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT ready FROM member_visits WHERE tenant=? AND chat_id=? AND user_id=42"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(ready, 1);
    // An applicant is not in the group yet: without an @username not asked
    // (the service could not find them by id), handled as usual.
    let e = engine(Some(IdentityClient::new(&s.base, None)?)).await?;
    enable(&e).await?;
    e.handle(&event(nameless, true), AT).await?;
    assert_eq!(pending(&e).await?, 1);
    assert_eq!(s.state.queries.lock().unwrap().len(), 1);
    Ok(())
}
