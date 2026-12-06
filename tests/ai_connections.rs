//! AI 多組連線與格式 (1.1 補五十六, 10-26, the user: 「不管今天我們是用 Claude
//! 的，還是使用 Open Code 的，還是使用 Open AI 的，我們都可以要自己去制定自己
//! 的格式」; live, an owner's assistant pointed /ai at an address already
//! ending in /v1 and every model answered 404, as /v1/chat/completions was
//! added again). Each part asks the connection chosen for it, in that
//! connection's format: OpenAI-compatible, Claude, Gemini or the owners' own
//! template. Settings from before keep working as connection 1, and stay
//! readable by the version before. Every AI reply here comes from a
//! stand-in on 127.0.0.1, never the network.
use anyhow::Result;
use async_trait::async_trait;
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    db::Database,
    model::{Effect, Update},
    moderation::ai::{
        self, AiError, ChatOptions, ChatTurn, Connection, Http, Models, Role, Service,
        ServiceConfig,
    },
};
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    sync::{Arc, Mutex},
    time::Duration,
};

const AT: i64 = 1_800_000_000;
const OWNER: i64 = 1;
const SECRET: [u8; 32] = [7; 32];
fn owners() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string()) });
}

/// One request the stand-in got: its path and query, headers, body.
#[derive(Clone, Debug)]
struct Seen {
    target: String,
    headers: Vec<(String, String)>,
    body: Value,
}
impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}
type Log = Arc<Mutex<Vec<Seen>>>;

fn sse(lines: Vec<String>) -> Response {
    let stream = futures_util::stream::iter(lines).then(|line| async move {
        tokio::time::sleep(Duration::from_millis(5)).await;
        Ok::<_, Infallible>(line)
    });
    Response::builder()
        .header(header::CONTENT_TYPE, "text/event-stream")
        .body(Body::from_stream(stream))
        .unwrap()
}
async fn answer(State(log): State<Log>, uri: Uri, headers: HeaderMap, bytes: Bytes) -> Response {
    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let target = uri
        .path_and_query()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_default();
    log.lock().unwrap().push(Seen {
        target: target.clone(),
        headers: headers
            .iter()
            .map(|(n, v)| (n.to_string(), v.to_str().unwrap_or("").to_owned()))
            .collect(),
        body: body.clone(),
    });
    let model = body["model"].as_str().unwrap_or_default().to_owned();
    let path = uri.path();
    // Claude's Messages API.
    if path.ends_with("/v1/messages") {
        return match model.as_str() {
            "overloaded" => (StatusCode::from_u16(529).unwrap(), "{}").into_response(),
            "bad" => (StatusCode::BAD_REQUEST, "{}").into_response(),
            _ if body["stream"] == true => sse(vec![
                "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m\"}}\n\n".into(),
                "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n".into(),
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"你好\"}}\n\n".into(),
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"，Claude\"}}\n\n".into(),
                "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".into(),
            ]),
            _ => {
                let system = body["system"].as_str().unwrap_or_default();
                let text = if system.contains("初筛器") {
                    "{\"p\": 0.95}"
                } else if system.contains("防广告") {
                    "{\"is_spam\": true, \"confidence\": 93, \"reason\": \"引流\"}"
                } else {
                    "你好，我是 Claude。"
                };
                Json(json!({"content":[{"type":"thinking","thinking":""},{"type":"text","text":text}],"stop_reason":"end_turn"}))
                    .into_response()
            }
        };
    }
    // Gemini.
    if path.contains(":streamGenerateContent") {
        return sse(vec![
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Gem\"}]}}]}\r\n\r\n"
                .into(),
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"ini\"}]}}]}\r\n\r\n"
                .into(),
        ]);
    }
    if path.contains(":generateContent") {
        return Json(json!({"candidates":[{"content":{"parts":[{"text":"想一想","thought":true},{"text":"Gemini 答"}]}}]}))
            .into_response();
    }
    // The owners' own template.
    if path.starts_with("/custom/") {
        return Json(
            json!({"out":{"text":"{\"nsfw\": 88, \"category\": \"porn\", \"reason\": \"露骨\"}"}}),
        )
        .into_response();
    }
    // OpenAI-compatible.
    if path.ends_with("/chat/completions") {
        return Json(json!({"choices":[{"message":{"content":"{\"is_spam\": false, \"confidence\": 80, \"reason\": \"正常\"}"}}]}))
            .into_response();
    }
    (StatusCode::NOT_FOUND, "{}").into_response()
}
async fn stand_in() -> (String, Log) {
    let log: Log = Arc::default();
    let app = Router::new().fallback(answer).with_state(log.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{address}"), log)
}

fn connection(id: &str, format: &str, base: &str, key: &str) -> Connection {
    Connection {
        id: id.into(),
        name: format!("conn{id}"),
        format: format.into(),
        base: base.into(),
        key: key.into(),
        key_hint: key.chars().rev().take(4).collect(),
        ..Connection::default()
    }
}
/// Keys kept plain in these configs: opened as they are.
fn plain(sealed: &str) -> Result<String> {
    Ok(sealed.to_owned())
}
fn quick() -> ChatOptions {
    ChatOptions {
        max_tokens: 100,
        timeout: Duration::from_secs(3),
        first_token: Duration::from_secs(2),
        ..Default::default()
    }
}
fn turns(text: &str) -> Vec<ChatTurn> {
    vec![
        ChatTurn {
            role: "system",
            content: "你是助手".into(),
        },
        ChatTurn {
            role: "user",
            content: text.into(),
        },
    ]
}

#[test]
fn settings_from_before_read_as_connection_one() {
    let old = ServiceConfig {
        base: "https://opencode.ai/zen".into(),
        key: "sealed".into(),
        key_hint: "abcd".into(),
        ..ServiceConfig::default()
    };
    let links = old.links();
    assert_eq!(links.len(), 1);
    assert_eq!(
        (
            links[0].id.as_str(),
            links[0].format().name(),
            links[0].base.as_str()
        ),
        ("1", "openai", "https://opencode.ai/zen")
    );
    // Every part asks it; it is filled in.
    for role in Role::ALL {
        assert_eq!(old.conn_of(role).unwrap().id, "1");
    }
    assert!(old.filled());
    // Kept as connections, the first is mirrored back for the version before.
    let mut kept = old.clone();
    kept.keep_links();
    kept.connections[0].key = "newer".into();
    kept.settle();
    assert_eq!(
        (kept.base.as_str(), kept.key.as_str()),
        ("https://opencode.ai/zen", "newer")
    );
    // A part pointed at a connection that is gone asks the first.
    kept.connections.push(connection(
        "2",
        "anthropic",
        "https://api.anthropic.com",
        "",
    ));
    kept.set_conn(Role::Chat, "2");
    assert_eq!(kept.conn_of(Role::Chat).unwrap().id, "2");
    assert!(!kept.conn_of(Role::Chat).unwrap().usable());
    kept.set_conn(Role::Chat, "7");
    assert_eq!(kept.conn_of(Role::Chat).unwrap().id, "1");
    assert_eq!(kept.free_id().as_deref(), Some("3"));
}

#[tokio::test]
async fn each_part_asks_its_own_connection_in_its_format() -> Result<()> {
    let (base, log) = stand_in().await;
    let config = ServiceConfig {
        enabled: true,
        connections: vec![
            connection("1", "openai", &format!("{base}/zen"), "k-openai-1"),
            connection("2", "anthropic", &base, "k-claude-2"),
            connection("3", "gemini", &base, "k-gemini-3"),
            Connection {
                headers: "Authorization: Bearer {{key}}\nX-Bot: gouer".into(),
                body: r#"{"m":"{{model}}","pic":"{{image_url}}","sys":"{{system}}","n":"{{max_tokens}}"}"#.into(),
                answer: "out.text".into(),
                ..connection("4", "custom", &format!("{base}/custom/{{{{model}}}}?v=1"), "k-custom-4")
            },
            // Not filled in: no key.
            connection("5", "anthropic", &base, ""),
        ],
        screen_model: "screen-claude".into(),
        screen_conn: "2".into(),
        review_models: "review-claude".into(),
        review_conn: "2".into(),
        chat_model: "gemini-2.5-flash".into(),
        chat_conn: "3".into(),
        vision_model: "eye-9".into(),
        vision_conn: "4".into(),
        ..ServiceConfig::default()
    };
    assert!(config.ready() && config.chat_ready() && config.vision_ready());
    // Screening on a Claude connection is a chat question, whatever was set.
    assert!(config.screens_by_chat());
    let http = Http::from_config(&config, plain)?;

    // Screening (Claude, asked as a chat question): the probability.
    assert_eq!(http.screen("加我微信，日赚千元").await, Some(0.95));
    let screened = log.lock().unwrap().last().cloned().unwrap();
    assert_eq!(screened.target, "/v1/messages");
    assert_eq!(screened.header("x-api-key"), Some("k-claude-2"));
    assert_eq!(screened.header("anthropic-version"), Some("2026-10-21"));
    assert!(
        screened.body.get("temperature").is_none(),
        "{}",
        screened.body
    );
    assert!(screened.body["system"].as_str().unwrap().contains("初筛器"));
    assert_eq!(screened.body["messages"][0]["role"], "user");

    // The review (Claude): the verdict, past the thinking block.
    assert_eq!(
        http.review("review-claude", "加我微信").await,
        Some((true, 93, "引流".into()))
    );
    // Smart verification judges with the review's connection too.
    log.lock().unwrap().clear();
    let _ = http
        .judge_answer("review-claude", "一年几个月？", "12", "十二")
        .await;
    assert_eq!(log.lock().unwrap()[0].target, "/v1/messages");

    // Chat (Gemini): one answer, thoughts aside, then a streamed one.
    log.lock().unwrap().clear();
    assert_eq!(
        http.chat(&turns("你好"), quick(), None).await,
        Ok("Gemini 答".into())
    );
    let asked = log.lock().unwrap()[0].clone();
    assert_eq!(
        asked.target,
        "/v1beta/models/gemini-2.5-flash:generateContent"
    );
    assert_eq!(asked.header("x-goog-api-key"), Some("k-gemini-3"));
    assert_eq!(
        asked.body["systemInstruction"]["parts"][0]["text"],
        "你是助手"
    );
    assert!(asked.header("authorization").is_none());
    let (sender, receiver) = tokio::sync::watch::channel(String::new());
    assert_eq!(
        http.chat(&turns("你好"), quick(), Some(&sender)).await,
        Ok("Gemini".into())
    );
    assert_eq!(*receiver.borrow(), "Gemini");
    assert_eq!(
        log.lock().unwrap()[1].target,
        "/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse"
    );

    // Pictures (the owners' template): the address, the headers and the
    // body as written, the key in its header only.
    log.lock().unwrap().clear();
    let rating = http.rate_image_why(&ai::probe_image(), "image/png").await;
    assert_eq!(rating.map(|r| r.score), Ok(88));
    let looked = log.lock().unwrap()[0].clone();
    assert_eq!(looked.target, "/custom/eye-9?v=1");
    assert_eq!(looked.header("authorization"), Some("Bearer k-custom-4"));
    assert_eq!(looked.header("x-bot"), Some("gouer"));
    assert!(
        looked.body["pic"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );
    assert_eq!(looked.body["n"], 800);
    assert!(looked.body["sys"].as_str().unwrap().contains("图片审核员"));
    assert!(!looked.body.to_string().contains("k-custom-4"));

    // Claude streams too.
    let streamed = ServiceConfig {
        chat_model: "claude-haiku-5-5".into(),
        chat_conn: "2".into(),
        ..config.clone()
    };
    let http = Http::from_config(&streamed, plain)?;
    let (sender, receiver) = tokio::sync::watch::channel(String::new());
    assert_eq!(
        http.chat(&turns("你好"), quick(), Some(&sender)).await,
        Ok("你好，Claude".into())
    );
    assert_eq!(*receiver.borrow(), "你好，Claude");

    // Refusals, classified: Claude's 529 is busy, 400 a refusal.
    for (model, expected) in [
        ("overloaded", AiError::Busy),
        ("bad", AiError::Refused(400)),
    ] {
        let http = Http::from_config(
            &ServiceConfig {
                chat_model: model.into(),
                ..streamed.clone()
            },
            plain,
        )?;
        assert_eq!(
            http.chat(&turns("你好"), quick(), None).await,
            Err(expected),
            "{model}"
        );
    }

    // A connection not filled in is never asked.
    let unfilled = ServiceConfig {
        chat_conn: "5".into(),
        ..streamed.clone()
    };
    assert!(!unfilled.chat_ready());
    log.lock().unwrap().clear();
    let http = Http::from_config(&unfilled, plain)?;
    assert_eq!(
        http.chat(&turns("你好"), quick(), None).await,
        Err(AiError::Unfilled)
    );
    assert!(log.lock().unwrap().is_empty());
    Ok(())
}

/// The live case (10-25): an OpenAI-compatible address already ending in a
/// version, and screening asked as a chat question since that service has
/// no systemone; screening switched off leaves the review alone.
#[tokio::test]
async fn an_address_ending_in_a_version_is_not_given_another() -> Result<()> {
    let (base, log) = stand_in().await;
    let config = ServiceConfig {
        connections: vec![connection(
            "1",
            "openai",
            &format!("{base}/compatible-mode/v1/models"),
            "k",
        )],
        screen_model: "deepseek-v4.1-flash".into(),
        screen_by: ai::SCREEN_BY_CHAT.into(),
        review_models: "deepseek-v4.1-flash".into(),
        ..ServiceConfig::default()
    };
    let http = Http::from_config(&config, plain)?;
    assert_eq!(
        http.review("deepseek-v4.1-flash", "你好").await,
        Some((false, 80, "正常".into()))
    );
    // Screening, as a chat question (the stand-in answers a verdict, not a
    // probability: nothing usable).
    assert_eq!(http.screen("你好").await, None);
    let seen = log.lock().unwrap().clone();
    assert!(
        seen.iter()
            .all(|s| s.target == "/compatible-mode/v1/chat/completions"),
        "{seen:?}"
    );
    assert_eq!(seen[0].header("authorization"), Some("Bearer k"));
    // Screening off: no screening model, nothing asked for it.
    let off = Http::from_config(
        &ServiceConfig {
            screen_model: String::new(),
            ..config
        },
        plain,
    )?;
    assert_eq!(off.screen_model(), "");
    log.lock().unwrap().clear();
    assert_eq!(off.screen("你好").await, None);
    assert!(log.lock().unwrap().is_empty());
    Ok(())
}

// ---- The owners' /ai page in Telegram -------------------------------------

#[derive(Default)]
struct Api;
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, _body: Value) -> Result<Value, ApiError> {
        Ok(match method {
            "sendMessage" => json!({"message_id":50,"date":AT}),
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
async fn setup() -> Result<Engine> {
    owners();
    let db = Database::connect(
        &std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()),
    )
    .await?;
    db.migrate().await?;
    let e = Engine {
        db,
        api: Arc::new(Api),
        tenant: uuid::Uuid::new_v4().simple().to_string(),
        bot_id: 99,
        username: "test_bot".into(),
        access: Access::all(),
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::new(Service::new(Some(SECRET))),
    };
    e.handle(&private(1, OWNER, "/start"), AT).await?;
    Ok(e)
}
fn private(id: i64, from: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":from,"first_name":"O"},"text":text}})).unwrap()
}
fn click(id: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("pc{id}"),"from":{"id":OWNER,"first_name":"O"},"message":{"message_id":11,"date":AT,"chat":{"id":OWNER,"type":"private"}},"data":data}})).unwrap()
}
fn shown(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter_map(|e| e.body["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
fn callbacks(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .flat_map(|e| {
            e.body["reply_markup"]["inline_keyboard"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|row| row.as_array().into_iter().flatten())
                .filter_map(|b| b["callback_data"].as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .collect()
}
async fn revision(e: &Engine) -> Result<i64> {
    Ok(ai::service_config(&e.db, &e.tenant).await?.1)
}
async fn service(e: &Engine) -> Result<ServiceConfig> {
    Ok(ai::service_config(&e.db, &e.tenant).await?.0)
}
async fn tap(e: &Engine, id: i64, action: &str) -> Result<Vec<Effect>> {
    let rev = revision(e).await?;
    e.handle(&click(id, &format!("ais:{rev}:{action}")), AT)
        .await
}

#[tokio::test]
async fn the_owners_add_a_claude_connection_and_move_the_review_to_it() -> Result<()> {
    let e = setup().await?;
    e.db.set_preferences(&e.tenant, OWNER, "zh-TW", "Asia/Taipei")
        .await?;
    // One connection: the page reads as it did, with its format.
    let page = e.handle(&private(2, OWNER, "/ai"), AT).await?;
    let text = shown(&page);
    assert!(
        text.contains("服務位址: https://opencode.ai/zen") && text.contains("格式: OpenAI 相容"),
        "{text}"
    );
    let data = callbacks(&page);
    assert!(data.iter().any(|d| d.ends_with(":conns")), "{data:?}");
    assert!(data.iter().all(|d| d.len() <= 64), "{data:?}");

    // A second connection, Claude.
    let added = tap(&e, 3, "cadd").await?;
    assert!(shown(&added).contains("② "), "{}", shown(&added));
    tap(&e, 4, "cfmt-2").await?;
    let claude = tap(&e, 5, "cfmt-2-anthropic").await?;
    let text = shown(&claude);
    assert!(
        text.contains("格式: Claude") && text.contains("https://api.anthropic.com"),
        "{text}"
    );
    tap(&e, 6, "cname-2").await?;
    e.handle(&private(7, OWNER, "Claude"), AT).await?;
    // Its key: sealed, its message gone, the page shows the last four.
    tap(&e, 8, "ckey-2").await?;
    let typed = e
        .handle(&private(9, OWNER, "sk-ant-api03-test-0001"), AT)
        .await?;
    assert!(
        typed
            .iter()
            .any(|x| x.method == "deleteMessage" && x.body["message_id"] == 9)
    );
    assert!(shown(&typed).contains("0001") && !shown(&typed).contains("sk-ant-api03"));
    let config = service(&e).await?;
    let claude = config.link("2").unwrap();
    assert_eq!(
        (claude.name.as_str(), claude.format().name()),
        ("Claude", "anthropic")
    );
    assert_eq!(e.ai.open(&e.tenant, &claude.key)?, "sk-ant-api03-test-0001");
    // Connection 1 stays mirrored for the version before.
    assert_eq!(config.base, "https://opencode.ai/zen");

    // The first page lists both, and each part's button opens its page.
    let page = e.handle(&private(10, OWNER, "/ai"), AT).await?;
    let text = shown(&page);
    assert!(text.contains("① ") && text.contains("② Claude"), "{text}");
    let data = callbacks(&page);
    assert!(data.iter().any(|d| d.ends_with(":role-review")), "{data:?}");
    assert!(!data.iter().any(|d| d.ends_with(":base")), "{data:?}");
    let review = tap(&e, 11, "role-review").await?;
    assert!(
        callbacks(&review)
            .iter()
            .any(|d| d.ends_with(":use-review-2"))
    );
    let moved = tap(&e, 12, "use-review-2").await?;
    assert!(
        shown(&moved).contains("✅")
            || callbacks(&moved).iter().any(|d| d.contains("use-review-1"))
    );
    assert_eq!(service(&e).await?.conn_of(Role::Review).unwrap().id, "2");
    let page = e.handle(&private(13, OWNER, "/ai"), AT).await?;
    assert!(
        shown(&page).contains("複審模型: big-pickle, mimo-v2.6-flash-free · ② Claude"),
        "{}",
        shown(&page)
    );

    // A connection a part asks cannot go; once nothing asks it, it can.
    tap(&e, 14, "cdel-2").await?;
    assert!(
        tap(&e, 15, "cdelyes-2")
            .await
            .is_err_and(|error| error.to_string().contains("還有功能在用"))
    );
    tap(&e, 16, "use-review-1").await?;
    tap(&e, 17, "cdel-2").await?;
    tap(&e, 18, "cdelyes-2").await?;
    assert!(service(&e).await?.link("2").is_none());
    // The last one never goes.
    assert!(tap(&e, 19, "cdelyes-1").await.is_err());

    // Screening: asked as a chat question, or switched off.
    let screen = tap(&e, 20, "role-screen").await?;
    assert!(callbacks(&screen).iter().any(|d| d.ends_with(":sby-chat")));
    tap(&e, 21, "sby-chat").await?;
    assert!(service(&e).await?.screens_by_chat());
    tap(&e, 22, "screen").await?;
    e.handle(&private(23, OWNER, "-"), AT).await?;
    assert_eq!(service(&e).await?.screen_model, "");
    let page = e.handle(&private(24, OWNER, "/ai"), AT).await?;
    assert!(
        shown(&page).contains("初篩模型: 關閉（直接複審）"),
        "{}",
        shown(&page)
    );

    // Extra fields: a JSON object; a key typed there is refused.
    tap(&e, 25, "cextra-1").await?;
    assert!(
        e.handle(
            &private(26, OWNER, r#"{"api_key":"dummy0000000000000000000000x"}"#),
            AT
        )
        .await
        .is_err()
    );
    tap(&e, 27, "cextra-1").await?;
    e.handle(&private(28, OWNER, r#"{"reasoning_effort":"low"}"#), AT)
        .await?;
    assert_eq!(
        service(&e).await?.link("1").unwrap().extra,
        r#"{"reasoning_effort":"low"}"#
    );
    // On record: connections without their keys.
    let audit: String = sqlx::query_scalar(&e.db.sql(
        "SELECT body FROM audit_log WHERE tenant=? AND action='ai_service_key_set' ORDER BY id DESC",
    ))
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert!(
        audit.contains("\"connections\"") && !audit.contains("sk-ant"),
        "{audit}"
    );
    Ok(())
}

#[tokio::test]
async fn the_test_names_the_connection_each_model_asked() -> Result<()> {
    let (base, _log) = stand_in().await;
    let e = setup().await?;
    e.db.set_preferences(&e.tenant, OWNER, "zh-TW", "Asia/Taipei")
        .await?;
    let config = ServiceConfig {
        enabled: true,
        connections: vec![
            Connection {
                key: e.ai.seal(&e.tenant, "k-openai")?,
                ..connection("1", "openai", &base, "")
            },
            Connection {
                key: e.ai.seal(&e.tenant, "k-claude")?,
                ..connection("2", "anthropic", &base, "")
            },
        ],
        screen_model: String::new(),
        review_models: "review-claude".into(),
        review_conn: "2".into(),
        chat_model: String::new(),
        ..ServiceConfig::default()
    };
    e.db.put_settings(&ai::service_scope(&e.tenant), ai::SERVICE, &config)
        .await?;
    let probed = e.ai.probe(&e.db, &e.tenant).await?;
    assert_eq!(probed.len(), 1, "{probed:?}");
    assert_eq!(
        (probed[0].model.as_str(), probed[0].connection.as_str()),
        ("review-claude", "conn2")
    );
    assert_eq!(probed[0].outcome, Ok(()));
    Ok(())
}
