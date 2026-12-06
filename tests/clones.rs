//! Paid cloning, part 2 (A3, 10-06): the buyer's own bot. The page takes a
//! token from someone with a term (or an owner account), keeps it sealed, and
//! the manager's round (`clonerun::round`) starts and stops the clones. A
//! stand-in Telegram answers the tokens' own calls (who they are, their
//! webhook, their polling); the main bot's calls go to a recording fake.
use anyhow::Result;
use async_trait::async_trait;
use axum::http::{StatusCode, Uri};
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    clonerun,
    db::Database,
    model::{Effect, Update},
    moderation::ai::Service,
    payments::{clones, trc20},
    supervisor::{Beat, Limits},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;

const AT: i64 = 1_800_000_000;
const OWNER: i64 = 1;
const BUYER: i64 = 42;
const OTHER: i64 = 43;
const DAY: i64 = 86_400;
const ADDRESS: &str = "TQn9Y2khEsLJW1ChVWFMSMeRDow5KcbLSE";
const SECRET: &str = "AAEcSecretSecretSecretSecret_123";

/// How the stand-in Telegram answers a token.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Fine,
    Webhook,
    /// Its polling is refused as running elsewhere.
    Conflict,
    /// Telegram no longer knows it.
    Revoked,
}
#[derive(Default)]
struct Platform {
    bots: Mutex<HashMap<String, (i64, String, Mode)>>,
    polls: Mutex<HashMap<i64, i64>>,
    /// Updates waiting for a bot's polling, and what each bot sent.
    updates: Mutex<HashMap<i64, Vec<Value>>>,
    sent: Mutex<Vec<(i64, String, Value)>>,
}
impl Platform {
    /// A bot of its own for the test (the Postgres test database persists
    /// between runs, and a clone is named by its bot): its id and token.
    fn bot(&self, name: &str, mode: Mode) -> (i64, String) {
        static NEXT: AtomicI64 = AtomicI64::new(0);
        static RUN: OnceLock<i64> = OnceLock::new();
        let run = *RUN.get_or_init(|| (uuid::Uuid::new_v4().as_u128() % 1_000_000_000) as i64);
        let id = 1_000_000_000 + run * 1000 + NEXT.fetch_add(1, Ordering::SeqCst);
        let token = format!("{id}:{SECRET}");
        self.bots
            .lock()
            .unwrap()
            .insert(token.clone(), (id, name.into(), mode));
        (id, token)
    }
    fn set(&self, token: &str, mode: Mode) {
        self.bots.lock().unwrap().get_mut(token).unwrap().2 = mode;
    }
    fn sent(&self, bot: i64, method: &str) -> Vec<Value> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .filter(|(b, m, _)| *b == bot && m == method)
            .map(|(_, _, body)| body.clone())
            .collect()
    }
    fn polls(&self, bot: i64) -> i64 {
        self.polls.lock().unwrap().get(&bot).copied().unwrap_or(0)
    }
}
fn refused(code: u16) -> (StatusCode, axum::Json<Value>) {
    (
        StatusCode::from_u16(code).unwrap(),
        axum::Json(json!({"ok":false,"error_code":code})),
    )
}
/// The stand-in Telegram, served from its own thread for the whole test
/// binary, and the clones' address pointing at it.
fn platform() -> &'static Arc<Platform> {
    static PLATFORM: OnceLock<Arc<Platform>> = OnceLock::new();
    PLATFORM.get_or_init(|| {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let platform = Arc::new(Platform::default());
        let served = platform.clone();
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async move {
                    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                    let router = axum::Router::new().fallback(move |uri: Uri, body: axum::body::Bytes| {
                        let platform = served.clone();
                        async move {
                            let body: Value = serde_json::from_slice(&body).unwrap_or_default();
                            let mut parts = uri.path().trim_start_matches('/').splitn(2, '/');
                            let token = parts.next().unwrap_or("").trim_start_matches("bot");
                            let method = parts.next().unwrap_or("");
                            let known = platform.bots.lock().unwrap().get(token).cloned();
                            let Some((id, name, mode)) = known.filter(|k| k.2 != Mode::Revoked)
                            else {
                                return refused(401);
                            };
                            let result = match method {
                                "getMe" => {
                                    json!({"id":id,"is_bot":true,"username":name,"first_name":name})
                                }
                                "getWebhookInfo" => json!({"url": if mode == Mode::Webhook {
                                    "https://elsewhere.example/hook"
                                } else {
                                    ""
                                }}),
                                "getUpdates" => {
                                    *platform.polls.lock().unwrap().entry(id).or_default() += 1;
                                    if mode == Mode::Conflict {
                                        return refused(409);
                                    }
                                    tokio::time::sleep(Duration::from_millis(100)).await;
                                    let offset = body["offset"].as_i64().unwrap_or(0);
                                    let waiting = platform.updates.lock().unwrap();
                                    json!(
                                        waiting
                                            .get(&id)
                                            .into_iter()
                                            .flatten()
                                            .filter(|u| u["update_id"].as_i64() >= Some(offset))
                                            .collect::<Vec<_>>()
                                    )
                                }
                                // Like the platform, a sent or edited message comes back.
                                "sendMessage" | "editMessageText" => {
                                    platform.sent.lock().unwrap().push((id, method.into(), body));
                                    json!({"message_id":7,"date":AT,"chat":{"id":1,"type":"private"}})
                                }
                                _ => {
                                    platform.sent.lock().unwrap().push((id, method.into(), body));
                                    json!(true)
                                }
                            };
                            (StatusCode::OK, axum::Json(json!({"ok":true,"result":result})))
                        }
                    });
                    axum::serve(listener, router).await.unwrap();
                })
        });
        assert!(clones::set_api_base(&base), "address already set");
        let config = trc20::Config::parse(
            ADDRESS,
            None,
            Some("http://127.0.0.1:9"),
            None,
            "1=10,3=27.5",
            "1",
        )
        .unwrap();
        assert!(trc20::set_global(Some(config)), "configuration already set");
        platform
    })
}

/// The main bot's platform: records what is sent.
#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls.lock().unwrap().push((method.into(), body));
        Ok(json!({"message_id":1,"date":AT}))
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
async fn engine(url: &str) -> Result<Engine> {
    platform();
    let db = Database::connect(url).await?;
    db.migrate().await?;
    let e = Engine {
        db,
        api: Arc::new(Api::default()),
        tenant: uuid::Uuid::new_v4().simple().to_string(),
        bot_id: 99,
        username: "main_bot".into(),
        access: Access::all(),
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::new(Service::from_encryption_key(Some(
            "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
        ))?),
    };
    for user in [OWNER, BUYER, OTHER] {
        e.handle(&typed(900 + user, user, "/start"), AT).await?;
        e.db.set_preferences(&e.tenant, user, "zh-CN", "Asia/Taipei")
            .await?;
    }
    Ok(e)
}
/// The page tests: the shared test database when one is given. A clone is
/// its account's across the whole database, so these take turns and start
/// with none left for the test accounts (the Postgres test database persists
/// between runs).
async fn setup() -> Result<(Engine, tokio::sync::MutexGuard<'static, ()>)> {
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let turn = ONE.lock().await;
    let e =
        engine(&std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()))
            .await?;
    for user in [OWNER, BUYER, OTHER] {
        sqlx::query(&e.db.sql("DELETE FROM child_bots WHERE owner_id=?"))
            .bind(user)
            .execute(&e.db.pool)
            .await?;
    }
    Ok((e, turn))
}
/// A clone term for `user` until `until`.
async fn term(e: &Engine, user: i64, until: i64) -> Result<()> {
    sqlx::query(
        &e.db
            .sql("DELETE FROM entitlements WHERE tenant=? AND chat_id=? AND feature='clone'"),
    )
    .bind(&e.tenant)
    .bind(user)
    .execute(&e.db.pool)
    .await?;
    sqlx::query(&e.db.sql(
        "INSERT INTO entitlements (tenant,chat_id,feature,expires_at) VALUES (?,?,'clone',?)",
    ))
    .bind(&e.tenant)
    .bind(user)
    .bind(until)
    .execute(&e.db.pool)
    .await?;
    Ok(())
}
fn press(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb{id}"),"from":{"id":from,"first_name":"B"},"data":data,"message":{"message_id":11,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":99,"is_bot":true},"text":"menu"}}})).unwrap()
}
fn typed(id: i64, from: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":from,"first_name":"B"},"text":text}})).unwrap()
}
/// The page among the effects: its text and its buttons' data.
fn page(effects: &[Effect]) -> (String, Vec<String>) {
    let page = effects
        .iter()
        .find(|x| x.body.get("reply_markup").is_some())
        .expect("a page");
    let data = page.body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap().clone())
        .filter_map(|b| b["callback_data"].as_str().map(str::to_owned))
        .collect();
    (
        page.body["text"].as_str().unwrap_or_default().to_owned(),
        data,
    )
}
/// Send `token` as `user`'s clone: the page that answers.
async fn send_token(e: &Engine, id: i64, user: i64, token: &str) -> Result<(String, Vec<String>)> {
    e.handle(&press(id, user, "clonenew"), AT).await?;
    Ok(page(&e.handle(&typed(id + 1, user, token), AT).await?))
}

#[test]
fn a_token_is_told_by_its_shape() {
    assert_eq!(clones::token_bot(&format!("123456:{SECRET}")), Some(123456));
    for bad in [
        "",
        "123456",
        "123456:short",
        "abc:AAEcSecretSecretSecretSecret_123",
        "-5:AAEcSecretSecretSecretSecret_123",
        "123456:AAEcSecret Secret SecretSecret_123",
    ] {
        assert_eq!(clones::token_bot(bad), None, "{bad}");
    }
    assert_eq!(clones::id_of(123456), "c123456");
}

/// Who sees what on the main menu's clone entry: a stranger the prices, the
/// owner and a buyer with a term the way to make their bot.
#[tokio::test]
async fn the_page_offers_a_bot_to_owners_and_to_buyers_with_a_term() -> Result<()> {
    let (e, _turn) = setup().await?;
    let (text, buttons) = page(&e.handle(&press(1, OTHER, "clone"), AT).await?);
    assert!(text.contains("选择时长"), "{text}");
    assert!(buttons.contains(&"clonebuy:1".to_owned()) && !buttons.contains(&"clonenew".into()));
    // Without a term the token is not asked for.
    let refused = e.handle(&press(2, OTHER, "clonenew"), AT).await;
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.to_string().contains("要先開通")),
        "{refused:?}"
    );

    let (text, buttons) = page(&e.handle(&press(3, OWNER, "clone"), AT).await?);
    assert!(
        text.contains("业主账号，免费使用。") && text.contains("还没有机器人"),
        "{text}"
    );
    assert!(
        buttons.contains(&"clonenew".to_owned())
            && !buttons.iter().any(|b| b.starts_with("clonebuy"))
    );

    term(&e, BUYER, AT + 30 * DAY).await?;
    let (text, buttons) = page(&e.handle(&press(4, BUYER, "clone"), AT).await?);
    assert!(
        text.contains("已开通，有效至") && text.contains("续费"),
        "{text}"
    );
    assert!(buttons.contains(&"clonenew".to_owned()) && buttons.contains(&"clonebuy:1".to_owned()));
    Ok(())
}

/// The token is checked with Telegram, sealed, and kept; the typed message
/// goes; the page never shows the token.
#[tokio::test]
async fn a_token_becomes_the_buyers_clone_sealed() -> Result<()> {
    let (e, _turn) = setup().await?;
    let (bot, token) = platform().bot("buyer_one_bot", Mode::Fine);
    term(&e, BUYER, AT + 30 * DAY).await?;
    let asked = e.handle(&press(1, BUYER, "clonenew"), AT).await?;
    assert!(page(&asked).0.contains("@BotFather"));
    let answered = e
        .handle(&typed(2, BUYER, &format!("  {token} ")), AT)
        .await?;
    let (text, buttons) = page(&answered);
    assert!(
        text.contains("✅ @buyer_one_bot") && text.contains("🟢 运行中"),
        "{text}"
    );
    assert!(!text.contains(SECRET));
    for button in ["clonekey", "clonestop", "clonedel"] {
        assert!(
            buttons.contains(&button.to_owned()),
            "{button}: {buttons:?}"
        );
    }
    assert!(
        answered
            .iter()
            .any(|x| x.method == "deleteMessage" && x.body["message_id"] == 2),
        "the typed token is deleted"
    );
    let clone = clones::of_owner(&e.db, BUYER).await?.expect("kept");
    assert_eq!(
        (clone.id.as_str(), clone.state.as_str()),
        (clones::id_of(bot).as_str(), clones::ACTIVE)
    );
    assert!(!clone.sealed.contains(SECRET));
    assert_eq!(
        e.ai.open(&clones::seal_name(&clone.id), &clone.sealed)?,
        token
    );
    assert_eq!(
        clones::meta(&e.db, &clone.id).await?.username,
        "buyer_one_bot"
    );
    assert_eq!(e.db.clone_buyer(&clone.id).await?, Some(BUYER));
    Ok(())
}

/// What is not kept: not a token, this bot's own, one Telegram refuses, one
/// with a webhook, and a bot that is another account's clone.
#[tokio::test]
async fn a_token_that_cannot_be_a_clone_is_not_kept() -> Result<()> {
    let (e, _turn) = setup().await?;
    term(&e, BUYER, AT + 30 * DAY).await?;
    let p = platform();
    let (_, hooked) = p.bot("hooked_bot", Mode::Webhook);
    let (_, revoked) = p.bot("revoked_bot", Mode::Revoked);
    let (_, taken) = p.bot("taken_bot", Mode::Fine);
    for (n, (token, said)) in [
        ("hello".to_owned(), "这不像 @BotFather 给的 token"),
        (format!("99:{SECRET}"), "本机器人自己的 token"),
        (revoked, "Telegram 不认这个 token"),
        (hooked, "设有 webhook"),
    ]
    .into_iter()
    .enumerate()
    {
        let (text, _) = send_token(&e, 10 + n as i64 * 2, BUYER, &token).await?;
        assert!(text.contains(said), "{said}: {text}");
        assert!(clones::of_owner(&e.db, BUYER).await?.is_none(), "{said}");
    }
    let (text, _) = send_token(&e, 30, OWNER, &taken).await?;
    assert!(text.contains("✅ @taken_bot"), "{text}");
    let (text, _) = send_token(&e, 32, BUYER, &taken).await?;
    assert!(text.contains("已经是别的账号的克隆"), "{text}");
    assert!(clones::of_owner(&e.db, BUYER).await?.is_none());
    assert_eq!(
        e.db.clone_buyer(&clones::id_of(clones::token_bot(&taken).unwrap()))
            .await?,
        Some(OWNER)
    );
    Ok(())
}

/// Stop, start, another bot in place of the first, and removal.
#[tokio::test]
async fn the_buyer_stops_starts_swaps_and_removes_the_clone() -> Result<()> {
    let (e, _turn) = setup().await?;
    term(&e, BUYER, AT + 30 * DAY).await?;
    let p = platform();
    let (first, first_token) = p.bot("first_bot", Mode::Fine);
    let (second, second_token) = p.bot("second_bot", Mode::Fine);
    send_token(&e, 1, BUYER, &first_token).await?;
    let state = |id: String| {
        let db = e.db.clone();
        async move { clones::get(&db, &id).await.unwrap().unwrap().state }
    };

    let (text, buttons) = page(&e.handle(&press(3, BUYER, "clonestop"), AT).await?);
    assert!(
        text.contains("⏸ 已停用") && buttons.contains(&"clonestart".to_owned()),
        "{text}"
    );
    assert_eq!(state(clones::id_of(first)).await, clones::PAUSED);
    let (text, _) = page(&e.handle(&press(4, BUYER, "clonestart"), AT).await?);
    assert!(text.contains("🟢 运行中"), "{text}");

    // Another bot's token: the account's clone is that bot now.
    e.handle(&press(5, BUYER, "clonekey"), AT).await?;
    let (text, _) = page(&e.handle(&typed(6, BUYER, &second_token), AT).await?);
    assert!(text.contains("@second_bot"), "{text}");
    assert_eq!(state(clones::id_of(first)).await, clones::DELETED);
    assert_eq!(
        clones::of_owner(&e.db, BUYER).await?.unwrap().id,
        clones::id_of(second)
    );

    let (text, buttons) = page(&e.handle(&press(7, BUYER, "clonedel"), AT).await?);
    assert!(text.contains("确定删除") && buttons.contains(&"clonedelyes".to_owned()));
    let (text, buttons) = page(&e.handle(&press(8, BUYER, "clonedelyes"), AT).await?);
    assert!(
        text.contains("已删除") && buttons.contains(&"clonenew".to_owned()),
        "{text}"
    );
    let gone = clones::get(&e.db, &clones::id_of(second)).await?.unwrap();
    assert_eq!(
        (gone.state.as_str(), gone.sealed.as_str()),
        (clones::DELETED, "")
    );
    let mut audits: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT action FROM audit_log WHERE tenant=? AND action LIKE 'clone_%'"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    audits.sort();
    audits.dedup();
    assert_eq!(
        audits,
        [
            "clone_paused",
            "clone_registered",
            "clone_removed",
            "clone_resumed"
        ]
    );
    Ok(())
}

/// A clone makes no clones: its menu has no such entry and its buttons refuse.
#[tokio::test]
async fn a_clone_has_no_clone_entry() -> Result<()> {
    let (e, _turn) = setup().await?;
    let (bot, token) = platform().bot("child_bot", Mode::Fine);
    send_token(&e, 1, OWNER, &token).await?;
    let child = Engine {
        tenant: clones::id_of(bot),
        bot_id: bot,
        username: "child_bot".into(),
        ..e.clone()
    };
    let has_entry = |effects: &[Effect]| page(effects).1.contains(&"clone".to_owned());
    assert!(has_entry(&e.handle(&typed(3, OTHER, "/start"), AT).await?));
    assert!(!has_entry(
        &child.handle(&typed(4, OTHER, "/start"), AT).await?
    ));
    for (n, data) in ["clone", "clonenew", "clonebuy:1"].into_iter().enumerate() {
        let refused = child.handle(&press(5 + n as i64, OWNER, data), AT).await;
        assert!(
            refused
                .as_ref()
                .is_err_and(|e| e.to_string().contains("克隆機器人不能再克隆")),
            "{data}: {refused:?}"
        );
    }
    Ok(())
}

async fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..100 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never: {what}");
}
/// The queued notices to `user` through the main bot.
async fn notices(e: &Engine, user: i64) -> Result<Vec<String>> {
    let bodies: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM jobs WHERE tenant=? AND chat_id=? AND id LIKE ? ORDER BY id"),
    )
    .bind(&e.tenant)
    .bind(user)
    .bind(format!("{}:clonenote:%", e.tenant))
    .fetch_all(&e.db.pool)
    .await?;
    Ok(bodies
        .iter()
        .map(|b| {
            serde_json::from_str::<Value>(b).unwrap()["body"]["text"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .collect())
}

/// The manager: a clone runs while its buyer's term lasts, stops when it
/// ends (the buyer is told once), resumes when renewed, restarts on another
/// token, and stops for its buyer's stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_manager_runs_a_clone_for_its_term() -> Result<()> {
    // Its own database: a round reads every clone there is.
    let e = engine("sqlite::memory:").await?;
    let p = platform();
    let (bot, token) = p.bot("term_bot", Mode::Fine);
    let id = clones::id_of(bot);
    term(&e, BUYER, AT + DAY).await?;
    send_token(&e, 1, BUYER, &token).await?;
    let (mut state, beat, stop) = (
        clonerun::State::default(),
        Beat::default(),
        CancellationToken::new(),
    );
    let limits = Limits::default();

    clonerun::round(&e, limits, &mut state, &beat, &stop, AT).await?;
    assert!(state.runs(&id));
    wait_for("the clone polls", || p.polls(bot) > 0).await;
    // It is a bot of its own: someone's /start there is answered by it, as
    // itself, on a menu that offers no clone.
    p.updates.lock().unwrap().insert(
        bot,
        vec![json!({"update_id":5001,"message":{"message_id":5001,"date":AT,"chat":{"id":555,"type":"private"},"from":{"id":555,"first_name":"Guest"},"text":"/start"}})],
    );
    wait_for("the clone answers", || {
        !p.sent(bot, "sendMessage").is_empty()
    })
    .await;
    let answer = &p.sent(bot, "sendMessage")[0];
    assert_eq!(answer["chat_id"], 555);
    let shown = answer.to_string();
    assert!(
        shown.contains("@term_bot") && !shown.contains("main_bot"),
        "{shown}"
    );
    assert!(!shown.contains("\"callback_data\":\"clone\""), "{shown}");
    // Nothing changed: it keeps running.
    clonerun::round(&e, limits, &mut state, &beat, &stop, AT + 60).await?;
    assert!(state.runs(&id));

    // The term ends.
    clonerun::round(&e, limits, &mut state, &beat, &stop, AT + DAY + 1).await?;
    assert!(!state.runs(&id));
    assert_eq!(
        clones::get(&e.db, &id).await?.unwrap().state,
        clones::EXPIRED
    );
    clonerun::round(&e, limits, &mut state, &beat, &stop, AT + DAY + 60).await?;
    let told = notices(&e, BUYER).await?;
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].contains("@term_bot") && told[0].contains("已到期"),
        "{told:?}"
    );
    let (text, _) = page(&e.handle(&press(3, BUYER, "clone"), AT + DAY + 60).await?);
    assert!(text.contains("⌛ 已到期"), "{text}");

    // Renewed: back on the next round.
    term(&e, BUYER, AT + 40 * DAY).await?;
    clonerun::round(&e, limits, &mut state, &beat, &stop, AT + DAY + 120).await?;
    assert!(state.runs(&id));
    assert_eq!(
        clones::get(&e.db, &id).await?.unwrap().state,
        clones::ACTIVE
    );

    // The buyer stops it, then starts it.
    e.handle(&press(4, BUYER, "clonestop"), AT + DAY + 130)
        .await?;
    clonerun::round(&e, limits, &mut state, &beat, &stop, AT + DAY + 140).await?;
    assert!(!state.runs(&id));
    e.handle(&press(5, BUYER, "clonestart"), AT + DAY + 150)
        .await?;
    clonerun::round(&e, limits, &mut state, &beat, &stop, AT + DAY + 160).await?;
    assert!(state.runs(&id));

    // Removed: stopped for good.
    e.handle(&press(6, BUYER, "clonedelyes"), AT + DAY + 170)
        .await?;
    clonerun::round(&e, limits, &mut state, &beat, &stop, AT + DAY + 180).await?;
    assert!(!state.runs(&id));
    stop.cancel();
    Ok(())
}

/// A token Telegram refuses stops the clone and its buyer is told; one
/// polled elsewhere is noted on the page and tried again later.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_manager_handles_refused_and_contested_tokens() -> Result<()> {
    let e = engine("sqlite::memory:").await?;
    let p = platform();
    let (mut state, beat, stop) = (
        clonerun::State::default(),
        Beat::default(),
        CancellationToken::new(),
    );
    let limits = Limits::default();

    // Revoked after it was kept.
    let (bot, token) = p.bot("revoked_later_bot", Mode::Fine);
    let id = clones::id_of(bot);
    send_token(&e, 1, OWNER, &token).await?;
    p.set(&token, Mode::Revoked);
    clonerun::round(&e, limits, &mut state, &beat, &stop, AT).await?;
    assert!(!state.runs(&id));
    assert_eq!(
        clones::get(&e.db, &id).await?.unwrap().state,
        clones::REJECTED
    );
    let told = notices(&e, OWNER).await?;
    assert!(
        told.len() == 1 && told[0].contains("token 已失效"),
        "{told:?}"
    );
    let (text, buttons) = page(&e.handle(&press(3, OWNER, "clone"), AT).await?);
    assert!(
        text.contains("token 已失效") && buttons.contains(&"clonekey".to_owned()),
        "{text}"
    );

    // Polled elsewhere: it starts, Telegram refuses its polling, it stops itself.
    term(&e, BUYER, AT + 30 * DAY).await?;
    let (bot, token) = p.bot("contested_bot", Mode::Conflict);
    let id = clones::id_of(bot);
    send_token(&e, 4, BUYER, &token).await?;
    clonerun::round(&e, limits, &mut state, &beat, &stop, AT + 10).await?;
    assert!(state.runs(&id));
    wait_for("its polling is refused", || p.polls(bot) > 0).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    clonerun::round(&e, limits, &mut state, &beat, &stop, AT + 20).await?;
    assert!(!state.runs(&id));
    assert_eq!(
        clones::get(&e.db, &id).await?.unwrap().state,
        clones::ACTIVE
    );
    assert_eq!(clones::meta(&e.db, &id).await?.problem, "conflict");
    let (text, _) = page(&e.handle(&press(6, BUYER, "clone"), AT + 20).await?);
    assert!(text.contains("正在别的地方使用"), "{text}");
    // Not tried again at once; after a while it is.
    clonerun::round(&e, limits, &mut state, &beat, &stop, AT + 40).await?;
    assert!(!state.runs(&id));
    p.set(&token, Mode::Fine);
    clonerun::round(&e, limits, &mut state, &beat, &stop, AT + 400).await?;
    assert!(state.runs(&id));
    assert_eq!(clones::meta(&e.db, &id).await?.problem, "");
    stop.cancel();
    Ok(())
}

/// The service itself, as the host runs it (`gouer serve`, its own process
/// and database file): the main bot takes an owner's token from the chat,
/// the clone starts within a round and answers as itself, the token stays
/// readable nowhere, and a stop signal ends both in time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_service_runs_the_main_bot_and_a_clone_side_by_side() -> Result<()> {
    let p = platform();
    let base = clones::api_base().to_owned();
    let (main, main_token) = p.bot("served_main_bot", Mode::Fine);
    let (bot, token) = p.bot("served_clone_bot", Mode::Fine);
    let folder = tempfile::tempdir()?;
    let url = format!(
        "sqlite://{}?mode=rwc",
        folder.path().join("service.sqlite").display()
    );
    let private = |id: i64, text: &str| json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":OWNER,"type":"private"},"from":{"id":OWNER,"first_name":"Owner"},"text":text}});
    p.updates.lock().unwrap().insert(
        main,
        vec![
            private(1, "/start"),
            json!({"update_id":2,"callback_query":{"id":"cb2","from":{"id":OWNER,"first_name":"Owner"},"data":"clonenew","message":{"message_id":7,"date":AT,"chat":{"id":OWNER,"type":"private"},"from":{"id":main,"is_bot":true},"text":"menu"}}}),
            private(3, &token),
        ],
    );
    let mut service = std::process::Command::new(env!("CARGO_BIN_EXE_gouer"))
        .arg("serve")
        .current_dir(folder.path())
        .env_clear()
        .env("DATABASE_URL", &url)
        .env("GOUER_MODE", "polling")
        .env("GOUER_ACCESS", "all")
        .env("BOT_TOKEN", &main_token)
        .env("TELEGRAM_API_BASE", &base)
        .env("HEALTH_BIND", "127.0.0.1:0")
        .env(
            "ENCRYPTION_KEY",
            "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
        )
        .env("GOUER_OWNER_USERS", OWNER.to_string())
        .env("RUST_LOG", "gouer=warn")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let outcome: Result<()> = async {
        // The manager's next round (every 15 seconds) starts the clone.
        for _ in 0..600 {
            if p.polls(bot) > 0 {
                break;
            }
            anyhow::ensure!(service.try_wait()?.is_none(), "the service stopped early");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        anyhow::ensure!(p.polls(bot) > 0, "the clone never polled");
        p.updates.lock().unwrap().insert(
            bot,
            vec![json!({"update_id":1,"message":{"message_id":1,"date":AT,"chat":{"id":555,"type":"private"},"from":{"id":555,"first_name":"Guest"},"text":"/start"}})],
        );
        wait_for("the clone answers", || !p.sent(bot, "sendMessage").is_empty()).await;
        let shown = p.sent(bot, "sendMessage")[0].to_string();
        anyhow::ensure!(shown.contains("@served_clone_bot"), "{shown}");
        // The main bot deleted the token's message (deletions go out together).
        let deleted = |p: &Platform| {
            p.sent(main, "deleteMessage")
                .iter()
                .any(|body| body["message_id"] == 3)
                || p.sent(main, "deleteMessages").iter().any(|body| {
                    body["message_ids"]
                        .as_array()
                        .is_some_and(|ids| ids.contains(&json!(3)))
                })
        };
        for _ in 0..100 {
            if deleted(p) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        anyhow::ensure!(
            deleted(p),
            "the typed token is not deleted: {:?}",
            p.sent
                .lock()
                .unwrap()
                .iter()
                .filter(|(b, m, _)| *b == main && m != "setMyCommands")
                .map(|(_, m, body)| format!("{m} {body}").chars().take(110).collect::<String>())
                .collect::<Vec<_>>()
        );
        Ok(())
    }
    .await;
    // A stop signal: both bots finish their rounds and the process ends cleanly.
    std::process::Command::new("kill")
        .args(["-TERM", &service.id().to_string()])
        .status()?;
    let mut ended = None;
    for _ in 0..700 {
        if let Some(status) = service.try_wait()? {
            ended = Some(status);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if ended.is_none() {
        service.kill()?;
    }
    outcome?;
    assert!(ended.is_some_and(|status| status.success()), "{ended:?}");
    // Nothing kept the token in the clear, and the clone's lease was given up.
    let db = Database::connect(&url).await?;
    for table in [
        "inbox",
        "update_archive",
        "jobs",
        "child_bots",
        "settings",
        "audit_log",
    ] {
        let column = if table == "child_bots" {
            "token_ciphertext"
        } else {
            "body"
        };
        let found: i64 = sqlx::query_scalar(&format!(
            "SELECT COUNT(*) FROM {table} WHERE {column} LIKE '%{SECRET}%'"
        ))
        .fetch_one(&db.pool)
        .await?;
        assert_eq!(found, 0, "{table}");
    }
    let held: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM leases WHERE expires_at>0")
        .fetch_one(&db.pool)
        .await?;
    assert_eq!(held, 0, "leases given up");
    assert_eq!(
        clones::get(&db, &clones::id_of(bot))
            .await?
            .map(|c| c.state),
        Some(clones::ACTIVE.to_owned())
    );
    Ok(())
}
