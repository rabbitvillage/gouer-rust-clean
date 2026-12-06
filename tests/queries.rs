//! 查詢功能 (09-28 最終版): five lookups asked and answered in the group,
//! each on its own switch (off by default) with its own deletion time;
//! prices for anyone, addresses for administrators only; queued after every
//! moderation rule, answered once per window, at most twenty a minute per
//! group; the services (OKX, TronGrid, toncenter) are a local stand-in.
use anyhow::Result;
use async_trait::async_trait;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        settings,
    },
    db::{Database, Job},
    model::{Effect, Update},
    query::{self, Ask, Endpoints, Kind, Lookup, Settings},
    runtime,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 1;
const ADMIN: i64 = 2;
const MEMBER: i64 = 42;
const OTHER: i64 = 43;
/// Activated, with balances and two USDT transfers.
const T_OK: &str = "TA4Wt1DUCqz6YegbnsmqsWC5uUfbdBqPxm";
/// Never activated (no TRX), yet it received USDT: one transfer, 50 USDT.
const T_NEW: &str = "TA9pkx4DFxrEw8JZzUtyDrh2uAat1LDuJL";
/// Balances answer, transfers fail.
const T_PARTIAL: &str = "TAF8dttxK5iPKbvYC626aDBytrWANpLRXp";
/// The account lookup fails.
const T_DOWN: &str = "TALSWqjhNCaXi5YWPh9DvZgvtYRSfqVUwq";
const T_FROM: &str = "TARkPnaSRKSg6ZAUbJGMGvBstELj7VS3Br";
const T_TO: &str = "TAX4GjRBUSJpV2nSnuPUdGgpsvG1Qpvcm3";
/// One TON account written three ways: non-bounceable, bounceable, raw.
const TON_UQ: &str = "UQAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQELlp";
const TON_EQ: &str = "EQAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEOSs";
const TON_RAW: &str = "0:1010101010101010101010101010101010101010101010101010101010101010";
/// Not deployed, no USDT wallet.
const TON_NEW: &str = "UQAREREREREREREREREREREREREREREREREREREREREREbvW";
/// The account lookup fails.
const TON_DOWN: &str = "UQASEhISEhISEhISEhISEhISEhISEhISEhISEhISEhISErwX";
const TON_PEER: &str = "0:2020202020202020202020202020202020202020202020202020202020202020";

// ---- the services' stand-in ---------------------------------------------

#[derive(Clone, Debug)]
struct Hit {
    namespace: String,
    method: Method,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: String,
}
/// The bot's owner (GOUER_OWNER_USERS) in this test binary: who operates the
/// bot comes from the bot's owners (人群權限分組, 10-10).
fn bot_owner() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string()) });
}
fn hits() -> &'static Mutex<Vec<Hit>> {
    static HITS: OnceLock<Mutex<Vec<Hit>>> = OnceLock::new();
    HITS.get_or_init(Mutex::default)
}
fn count(namespace: &str, path: &str) -> usize {
    hits()
        .lock()
        .unwrap()
        .iter()
        .filter(|h| h.namespace == namespace && h.path.starts_with(path))
        .count()
}
fn ok(body: Value) -> (StatusCode, String) {
    (StatusCode::OK, body.to_string())
}
/// Answers every service by path; the first path segment names the test
/// (hits are counted per name), a name starting with `fail` makes every
/// answer an error and `slow` answers after a second and a half.
async fn service(
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: String,
) -> (StatusCode, String) {
    let full = uri.path().to_owned();
    let (namespace, path) = full[1..].split_once('/').unwrap_or((&full[1..], ""));
    let path = format!("/{path}");
    let query: HashMap<String, String> = uri
        .query()
        .map(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .into_owned()
                .collect()
        })
        .unwrap_or_default();
    hits().lock().unwrap().push(Hit {
        namespace: namespace.to_owned(),
        method: method.clone(),
        path: path.clone(),
        query: query.clone(),
        headers: headers
            .iter()
            .map(|(k, v)| (k.as_str().to_owned(), v.to_str().unwrap_or("").to_owned()))
            .collect(),
        body: body.clone(),
    });
    if namespace.starts_with("fail") {
        return (StatusCode::INTERNAL_SERVER_ERROR, "{}".into());
    }
    if namespace == "slow" {
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
    let q = |k: &str| query.get(k).cloned().unwrap_or_default();
    match path.as_str() {
        "/v3/c2c/tradingOrders/books" => {
            if q("side") != "sell" || q("paymentMethod") != "alipay" || q("quoteCurrency") != "cny"
            {
                return (StatusCode::BAD_REQUEST, "{}".into());
            }
            let sell: Vec<Value> = [
                ("7.25", "H"),
                ("7.18", "A<b>"),
                ("7.30", "J"),
                ("7.20", "C"),
                ("7.19", "B"),
                ("7.40", "K"),
                ("7.21", "D"),
                ("7.22", "E"),
                ("10.1", "L"),
                ("7.23", "F"),
                ("7.24", "G"),
                ("7.26", "I"),
            ]
            .iter()
            .map(|(p, n)| json!({"price":p,"nickName":n}))
            .chain([json!({"price":"7.00"})])
            .collect();
            ok(json!({"code":0,"data":{"buy":[],"sell":sell},"msg":""}))
        }
        "/api/v5/market/ticker" => match q("instId").as_str() {
            "TRX-USDT" => ok(
                json!({"code":"0","data":[{"instId":"TRX-USDT","last":"0.3512","open24h":"0.3431","high24h":"0.3600","low24h":"0.3400"}]}),
            ),
            "BTC-USDT" => ok(
                json!({"code":"0","data":[{"instId":"BTC-USDT","last":"65000.1","open24h":"66000","high24h":"66500","low24h":"64000"}]}),
            ),
            id if id.starts_with('C') || id.starts_with("ETH") => ok(
                json!({"code":"0","data":[{"instId":id,"last":"1.5","open24h":"1.5","high24h":"1.6","low24h":"1.4"}]}),
            ),
            _ => ok(json!({"code":"51001","msg":"Instrument ID does not exist","data":[]})),
        },
        "/api/v5/public/instruments" if q("instType") == "SPOT" => {
            let mut list: Vec<Value> = ["BTC", "ETH", "TRX", "TON", "DOGE"]
                .into_iter()
                .map(String::from)
                .chain((1..=30).map(|n| format!("C{n:02}")))
                .map(|c| json!({"instId":format!("{c}-USDT"),"baseCcy":c,"quoteCcy":"USDT","state":"live"}))
                .collect();
            list.push(
                json!({"instId":"ONLY-USDC","baseCcy":"ONLY","quoteCcy":"USDC","state":"live"}),
            );
            list.push(
                json!({"instId":"OLD-USDT","baseCcy":"OLD","quoteCcy":"USDT","state":"suspend"}),
            );
            ok(json!({"code":"0","data":list}))
        }
        p if p.starts_with("/v1/accounts/") => {
            let rest = &p["/v1/accounts/".len()..];
            let (address, transfers) = match rest.split_once('/') {
                Some((address, _)) => (address, true),
                None => (rest, false),
            };
            match (address, transfers) {
                (T_DOWN, _) | (T_PARTIAL, true) => (StatusCode::INTERNAL_SERVER_ERROR, "{}".into()),
                (T_NEW, false) => ok(json!({"data":[],"success":true,"meta":{}})),
                (T_NEW, true) => ok(json!({"data":[
                    {"transaction_id":"n1","from":T_FROM,"to":T_NEW,"type":"Transfer","token_info":{"address":"TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t"},"value":"50000000","block_timestamp":AT*1000}
                ],"success":true})),
                (T_OK, false) | (T_PARTIAL, false) => ok(
                    json!({"data":[{"address":"41","balance":12_345_678,"trc20":[{"TXotherTokenContract":"5"},{"TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t":"100500000"}]}],"success":true}),
                ),
                (T_OK, true) => {
                    if q("contract_address") != "TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t" {
                        return (StatusCode::BAD_REQUEST, "{}".into());
                    }
                    // An allowance granted (TronGrid's Approval) is no transfer.
                    ok(json!({"data":[
                        {"transaction_id":"t1","from":T_FROM,"to":T_OK,"type":"Transfer","token_info":{"address":"TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t"},"value":"100000000","block_timestamp":AT*1000},
                        {"transaction_id":"t0","from":T_OK,"to":T_TO,"type":"Approval","token_info":{"address":"TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t"},"value":"7000000","block_timestamp":(AT-60)*1000},
                        {"transaction_id":"t2","from":T_OK,"to":T_TO,"type":"Transfer","token_info":{"address":"TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t"},"value":"5500000","block_timestamp":(AT-3600)*1000}
                    ],"success":true}))
                }
                (_, false) => ok(json!({"data":[{"balance":0}],"success":true})),
                (_, true) => ok(json!({"data":[],"success":true})),
            }
        }
        "/wallet/triggerconstantcontract" if method == Method::POST => {
            let call: Value = serde_json::from_str(&body).unwrap_or_default();
            if call["contract_address"] != "TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t"
                || call["function_selector"] != "balanceOf(address)"
                || call["visible"] != true
            {
                return (StatusCode::BAD_REQUEST, "{}".into());
            }
            // 50 USDT for T_NEW, nothing for anyone else.
            let held = if call["parameter"] == query::balance_of_parameter(T_NEW).unwrap().as_str()
            {
                50_000_000u128
            } else {
                0
            };
            ok(
                json!({"result":{"result":true},"energy_used":935,"constant_result":[format!("{held:064x}")]}),
            )
        }
        "/api/v2/getAddressInformation" => match q("address").to_ascii_lowercase().as_str() {
            TON_RAW => ok(json!({"ok":true,"result":{"balance":"1500000000","state":"active"}})),
            a if a.starts_with("0:1111") => {
                ok(json!({"ok":true,"result":{"balance":"0","state":"uninitialized"}}))
            }
            a if a.starts_with("0:1212") => (StatusCode::INTERNAL_SERVER_ERROR, "{}".into()),
            _ => ok(json!({"ok":true,"result":{"balance":"0","state":"active"}})),
        },
        "/api/v3/jetton/wallets" => {
            if q("jetton_address") != query::TON_USDT {
                return (StatusCode::BAD_REQUEST, "{}".into());
            }
            if q("owner_address").eq_ignore_ascii_case(TON_RAW) {
                ok(
                    json!({"jetton_wallets":[{"address":"0:AA","balance":"10000000","owner":TON_RAW,"jetton":"0:B113"}]}),
                )
            } else {
                ok(json!({"jetton_wallets":[]}))
            }
        }
        "/api/v3/jetton/transfers" => {
            if q("owner_address").eq_ignore_ascii_case(TON_RAW) {
                let own = TON_RAW;
                ok(json!({"jetton_transfers":[
                    {"source":TON_PEER.to_ascii_uppercase(),"destination":own,"amount":"2500000","transaction_now":AT,"transaction_aborted":false},
                    {"source":own,"destination":TON_PEER,"amount":"1000000","transaction_now":AT-60,"transaction_aborted":false},
                    {"source":own,"destination":TON_PEER,"amount":"9000000","transaction_now":AT-120,"transaction_aborted":true}
                ]}))
            } else {
                ok(json!({"jetton_transfers":[]}))
            }
        }
        _ => (StatusCode::NOT_FOUND, "{}".into()),
    }
}
/// The stand-in, on a thread and runtime of its own so that every test (each
/// on its own runtime) can reach it.
fn server() -> &'static str {
    static BASE: OnceLock<String> = OnceLock::new();
    BASE.get_or_init(|| {
        // Every lookup comes here first: the log capture is in place before
        // any of them can log.
        logs();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                tx.send(format!("http://{}", listener.local_addr().unwrap()))
                    .unwrap();
                axum::serve(listener, axum::Router::new().fallback(service))
                    .await
                    .unwrap();
            });
        });
        rx.recv().unwrap()
    })
}
/// Lookups against the stand-in under `namespace` (their own cache).
fn lookup(namespace: &str) -> Lookup {
    let base = format!("{}/{namespace}", server());
    Lookup::new(
        Endpoints::new(
            Some(&base),
            Some(&base),
            Some("tron-test-key"),
            Some(&base),
            Some("ton-test-key"),
        )
        .unwrap(),
    )
    .unwrap()
}
/// The process-wide lookups (what the job runner uses) go to the stand-in.
fn install() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| assert!(query::set_global(lookup("global"))));
}

// ---- the bot ------------------------------------------------------------------

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        Ok(match method {
            "getChatMember" => {
                let user = body["user_id"].as_i64().unwrap();
                match user {
                    OWNER => json!({"status":"creator","user":{"id":OWNER}}),
                    ADMIN | 99 => {
                        json!({"status":"administrator","can_restrict_members":true,"can_delete_messages":true,"user":{"id":user}})
                    }
                    _ => json!({"status":"member","user":{"id":user}}),
                }
            }
            "getChat" => {
                json!({"id":CHAT,"type":"supergroup","title":"Test group","permissions":{"can_send_messages":true}})
            }
            "getChatMemberCount" => json!(12),
            "sendMessage" => json!({"message_id":500,"date":AT}),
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
    bot_owner();
    install();
    // OKX's code list is known (a code is asked only then).
    assert!(query::global().coins(AT).await.is_some());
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
    // The administrator ADMIN manages the group: on its 授權名單 (1.1).
    gouer::bot::operators::add(&e.db, &e.tenant, ADMIN, OWNER, 0).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "permission",
        &json!({"permissions":["all"],"revision":1}),
    )
    .await?;
    Ok((e, api))
}
/// Switch lookups on (with their deletion times).
async fn switch(e: &Engine, settings: Settings) -> Result<()> {
    e.db.put_settings(&e.scope(CHAT), query::MODULE, &settings)
        .await
}
fn all_on() -> Settings {
    Settings {
        rate_enabled: true,
        tron_enabled: true,
        trx_enabled: true,
        coin_enabled: true,
        ton_enabled: true,
        ..Default::default()
    }
}
fn group_at(id: i64, from: i64, text: &str, date: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":date,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":from,"first_name":"Mem<ber"},"text":text}})).unwrap()
}
fn group(id: i64, from: i64, text: &str) -> Update {
    group_at(id, from, text, AT)
}
fn with(mut update: Update, extra: Value) -> Update {
    let message = update.message.as_mut().unwrap();
    for (k, v) in extra.as_object().unwrap() {
        message.extra.insert(k.clone(), v.clone());
    }
    update
}
fn click(data: &str) -> Update {
    serde_json::from_value(json!({"update_id":1,"callback_query":{"id":"cb","data":data,"from":{"id":OWNER,"first_name":"Owner"},"message":{"message_id":11,"date":AT,"chat":{"id":OWNER,"type":"private"},"from":{"id":99,"is_bot":true},"text":"Previous menu"}}})).unwrap()
}
fn typed(text: &str) -> Update {
    serde_json::from_value(json!({"update_id":2,"message":{"message_id":2,"date":AT,"chat":{"id":OWNER,"type":"private"},"from":{"id":OWNER,"first_name":"Owner"},"text":text}})).unwrap()
}
async fn jobs(e: &Engine) -> Result<Vec<Job>> {
    let rows: Vec<(String, i64, String)> = sqlx::query_as(
        &e.db
            .sql("SELECT id,chat_id,body FROM jobs WHERE tenant=? AND kind='query' ORDER BY id"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, chat, body)| Job {
            id,
            tenant: e.tenant.clone(),
            chat,
            kind: "query".into(),
            body: serde_json::from_str(&body).unwrap(),
            attempts: 1,
        })
        .collect())
}
async fn state(e: &Engine, id: &str) -> Result<(String, String)> {
    Ok(sqlx::query_as(
        &e.db
            .sql("SELECT state,last_error FROM jobs WHERE tenant=? AND id=?"),
    )
    .bind(&e.tenant)
    .bind(id)
    .fetch_one(&e.db.pool)
    .await?)
}
/// What a lookup job queued to send.
async fn answers(e: &Engine, job: &str) -> Result<Vec<Effect>> {
    let bodies: Vec<String> =
        sqlx::query_scalar(&e.db.sql(
            "SELECT body FROM jobs WHERE tenant=? AND kind='telegram' AND id LIKE ? ORDER BY id",
        ))
        .bind(&e.tenant)
        .bind(format!("{job}:%"))
        .fetch_all(&e.db.pool)
        .await?;
    Ok(bodies
        .iter()
        .map(|b| serde_json::from_str(b).unwrap())
        .collect())
}
/// Run the one queued lookup `what` with `lookup`; its answer's text.
async fn answer_with(e: &Engine, lookup: &Lookup, job: &Job) -> Result<Option<Effect>> {
    query::run_with(e, job, AT, lookup).await?;
    Ok(answers(e, &job.id).await?.into_iter().next())
}
fn text(effect: &Effect) -> &str {
    effect.body["text"].as_str().unwrap()
}
fn rows(effect: &Effect) -> Vec<Vec<Value>> {
    effect.body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_array().unwrap().clone())
        .collect()
}
fn callbacks(effect: &Effect) -> Vec<String> {
    rows(effect)
        .into_iter()
        .flatten()
        .filter_map(|b| b["callback_data"].as_str().map(str::to_owned))
        .collect()
}
fn screen(effects: &[Effect]) -> Effect {
    effects
        .iter()
        .find(|e| e.body.get("reply_markup").is_some())
        .cloned()
        .expect("a menu")
}
/// A valid TRON address made from `seed` (base58check of 0x41 and 20 bytes).
fn tron_address(seed: u8) -> String {
    const ALPHABET: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let mut raw = vec![0x41];
    raw.extend([seed; 20]);
    let check = Sha256::digest(Sha256::digest(&raw));
    raw.extend_from_slice(&check[..4]);
    let mut digits: Vec<u8> = vec![];
    for byte in raw {
        let mut carry = u32::from(byte);
        for d in digits.iter_mut() {
            carry += u32::from(*d) << 8;
            *d = (carry % 58) as u8;
            carry /= 58;
        }
        while carry > 0 {
            digits.push((carry % 58) as u8);
            carry /= 58;
        }
    }
    digits
        .iter()
        .rev()
        .map(|d| ALPHABET[*d as usize] as char)
        .collect()
}

// ---- tests --------------------------------------------------------------------

#[tokio::test]
async fn query_modules_are_off_by_default_and_the_menu_follows_the_reference() -> Result<()> {
    let (e, _) = setup().await?;
    let stored = settings::current(&e.db, &e.scope(CHAT), "query").await?;
    assert_eq!(
        serde_json::from_value::<Settings>(stored)?,
        Settings::default()
    );
    assert!(!Settings::default().any());
    assert!(runtime::off_lane("query"));
    for language in ["zh-TW", "zh-CN", "en"] {
        e.db.set_preferences(&e.tenant, OWNER, language, "Asia/Taipei")
            .await?;
        // The management panel: 查询功能 in the last feature row, beside
        // 反应测试 since 色情检测 took the reference's fourth row (09-28).
        let panel = screen(&e.handle(&click(&format!("manage:{CHAT}")), AT).await?);
        let panel_rows = rows(&panel);
        let last = &panel_rows[panel_rows.len() - 2];
        let data: Vec<&str> = last
            .iter()
            .map(|b| b["callback_data"].as_str().unwrap())
            .collect();
        assert_eq!(
            data,
            [format!("rxlist:{CHAT}:0"), format!("m:{CHAT}:query")],
            "{language}"
        );
        assert!(
            last[1]["icon_custom_emoji_id"] == "5875506366050734240"
                || last[1]["text"].as_str().unwrap().starts_with("🔍"),
            "{language}"
        );
        // The query menu: the reference layout, every lookup marked off.
        let menu = screen(&e.handle(&click(&format!("m:{CHAT}:query")), AT).await?);
        let body = menu.body.to_string();
        assert!(!body.contains('…'), "{language}");
        let heading = match language {
            "zh-TW" => "選擇要配置的查詢模組：",
            "zh-CN" => "选择要配置的查询模块：",
            _ => "Pick a lookup to set up:",
        };
        assert!(text(&menu).contains(heading), "{language}");
        let layout: Vec<Vec<String>> = rows_of(&menu);
        assert_eq!(
            layout,
            vec![
                // 1.1 補十二: where answers go, one button above the lookups.
                vec![format!("f:{CHAT}:query:reply_private")],
                vec![
                    format!("m:{CHAT}:query:rate"),
                    format!("m:{CHAT}:query:tron")
                ],
                vec![
                    format!("m:{CHAT}:query:trx"),
                    format!("m:{CHAT}:query:coin")
                ],
                vec![format!("m:{CHAT}:query:ton")],
                // 1.1 補四十三: address privacy, one button below the lookups.
                vec![format!("f:{CHAT}:query:address_private")],
                vec![format!("manage:{CHAT}")],
            ],
            "{language}"
        );
        let cells: Vec<Value> = rows(&menu).into_iter().flatten().collect();
        let where_to = cells[0]["text"].as_str().unwrap();
        assert!(
            [
                "回覆位置：群裡（點此改為私訊）",
                "回复位置：群里（点此改为私信）",
                "Answers go：to the group（tap for private）",
            ]
            .iter()
            .any(|expected| where_to.ends_with(expected)),
            "{where_to}"
        );
        let cells: Vec<Value> = cells[1..].to_vec();
        for cell in &cells[..5] {
            assert!(cell["text"].as_str().unwrap().contains('❌'), "{cell}");
        }
        // Address privacy is on by default and the button says so.
        let privacy = cells[5]["text"].as_str().unwrap();
        assert!(
            [
                "地址隱私：開（發地址的訊息會刪除，點此關閉）",
                "地址隐私：开（发地址的消息会删除，点此关闭）",
                "Address privacy：on (the message posting an address is deleted; tap to turn off)",
            ]
            .iter()
            .any(|expected| privacy.ends_with(expected)),
            "{privacy}"
        );
        let back = cells[6]["text"].as_str().unwrap();
        assert!(
            ["« 返回群組管理", "« 返回群组管理", "« Back to group"].contains(&back),
            "{back}"
        );
        if language == "zh-CN" {
            let names: Vec<&str> = cells[..5]
                .iter()
                .map(|c| c["text"].as_str().unwrap())
                .collect();
            for (name, expected) in names.iter().zip([
                "Z0 汇率报价",
                "地址识别查询",
                "TRX 价格查询",
                "币种价格查询",
                "TON 地址资产查询",
            ]) {
                assert!(name.ends_with(expected), "{name}");
            }
        }
        for data in callbacks(&menu) {
            assert!(data.len() <= 64, "{data}");
        }
    }
    // A switched-on lookup is marked on.
    switch(
        &e,
        Settings {
            tron_enabled: true,
            ..Default::default()
        },
    )
    .await?;
    let menu = screen(&e.handle(&click(&format!("m:{CHAT}:query")), AT).await?);
    let cells: Vec<Value> = rows(&menu).into_iter().flatten().collect();
    assert!(cells[2]["text"].as_str().unwrap().contains('✅'));
    assert!(cells[1]["text"].as_str().unwrap().contains('❌'));
    Ok(())
}
fn rows_of(effect: &Effect) -> Vec<Vec<String>> {
    rows(effect)
        .into_iter()
        .map(|row| {
            row.iter()
                .map(|b| b["callback_data"].as_str().unwrap_or("").to_owned())
                .collect()
        })
        .collect()
}

#[tokio::test]
async fn each_module_page_switches_and_sets_its_delete_time() -> Result<()> {
    let (e, _) = setup().await?;
    for kind in Kind::ALL {
        let key = kind.key();
        let page = screen(
            &e.handle(&click(&format!("m:{CHAT}:query:{key}")), AT)
                .await?,
        );
        let data = callbacks(&page);
        for expected in [
            format!("s:{CHAT}:query:{key}_enabled:true:{key}"),
            format!("s:{CHAT}:query:{key}_enabled:false:{key}"),
            format!("p:{CHAT}:query:{key}_delete_after:0:{key}"),
            format!("p:{CHAT}:query:{key}_delete_after:60:{key}"),
            format!("p:{CHAT}:query:{key}_delete_after:300:{key}"),
            format!("p:{CHAT}:query:{key}_delete_after:600:{key}"),
            format!("f:{CHAT}:query:{key}_delete_after:{key}"),
            format!("m:{CHAT}:query"),
        ] {
            assert!(data.contains(&expected), "{key}: {expected} in {data:?}");
        }
        // The last row returns to the query menu.
        assert_eq!(
            rows_of(&page).last().unwrap(),
            &vec![format!("m:{CHAT}:query")]
        );
        assert!(text(&page).contains("關閉") && text(&page).contains("刪除結果: 否"));
        e.handle(
            &click(&format!("s:{CHAT}:query:{key}_enabled:true:{key}")),
            AT,
        )
        .await?;
        e.handle(
            &click(&format!("p:{CHAT}:query:{key}_delete_after:300:{key}")),
            AT,
        )
        .await?;
        let stored: Settings = e.db.settings(&e.scope(CHAT), "query").await?;
        assert!(stored.enabled(kind), "{key}");
        assert_eq!(stored.delete_after(kind), 300, "{key}");
        // A time to the second, typed.
        let prompt = screen(
            &e.handle(
                &click(&format!("f:{CHAT}:query:{key}_delete_after:{key}")),
                AT,
            )
            .await?,
        );
        assert!(text(&prompt).contains("1分30秒"));
        assert!(callbacks(&prompt).contains(&format!("scancel:{CHAT}:query:{key}")));
        let shown = screen(&e.handle(&typed("1分30秒"), AT).await?);
        let stored: Settings = e.db.settings(&e.scope(CHAT), "query").await?;
        assert_eq!(stored.delete_after(kind), 90, "{key}");
        assert!(text(&shown).contains("1 分 30 秒"), "{}", text(&shown));
        assert!(
            rows(&shown)
                .into_iter()
                .flatten()
                .any(|b| b["text"].as_str().unwrap().starts_with("✅ ✏️"))
        );
        // Out of range is refused and nothing changes.
        e.handle(
            &click(&format!("f:{CHAT}:query:{key}_delete_after:{key}")),
            AT,
        )
        .await?;
        assert!(e.handle(&typed("48h"), AT).await.is_err());
        let stored: Settings = e.db.settings(&e.scope(CHAT), "query").await?;
        assert_eq!(stored.delete_after(kind), 90, "{key}");
        settings::cancel(&e.db, &e.tenant, OWNER).await?;
    }
    // Every lookup on, nothing else touched.
    let stored: Settings = e.db.settings(&e.scope(CHAT), "query").await?;
    assert!(Kind::ALL.into_iter().all(|k| stored.enabled(k)));
    Ok(())
}

#[tokio::test]
async fn z0_trx_and_coin_names_answer_anyone_in_the_group() -> Result<()> {
    let (e, api) = setup().await?;
    switch(&e, all_on()).await?;
    // Any case, surrounding spaces; members and administrators alike.
    e.handle(&group(10, MEMBER, " Z0 "), AT).await?;
    e.handle(&group(11, ADMIN, "trx"), AT).await?;
    e.handle(&group(12, OTHER, "btc"), AT).await?;
    let queued = jobs(&e).await?;
    assert_eq!(queued.len(), 3);
    for job in &queued {
        assert!(job.id.len() <= 128);
    }
    // The job runner answers each through the process-wide lookups.
    while let Some(job) = e.db.claim_job(&e.tenant, AT).await? {
        runtime::execute_job_at(&e, &job, AT).await?;
    }
    for job in &queued {
        assert_eq!(state(&e, &job.id).await?.0, "done");
    }
    let sent: Vec<Value> = api
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, _)| m == "sendMessage")
        .map(|(_, b)| b.clone())
        .collect();
    assert_eq!(sent.len(), 3);
    let reply_to = |id: i64| {
        sent.iter()
            .find(|b| b["reply_parameters"]["message_id"] == id)
            .unwrap_or_else(|| panic!("no answer to {id}"))
            .clone()
    };
    // z0: the ten lowest offers, lowest first, names escaped.
    let rate = reply_to(10);
    assert_eq!(rate["chat_id"], CHAT);
    assert_eq!(
        rate["reply_parameters"]["allow_sending_without_reply"],
        true
    );
    assert_eq!(rate["parse_mode"], "HTML");
    let rate = rate["text"].as_str().unwrap();
    assert!(rate.contains("歐易 OTC 即時報價 · 支付寶"), "{rate}");
    let prices: Vec<&str> = rate
        .lines()
        .filter_map(|l| l.strip_prefix("<code>")?.split("</code>").next())
        .collect();
    assert_eq!(
        prices,
        vec![
            "7.18", "7.19", "7.20", "7.21", "7.22", "7.23", "7.24", "7.25", "7.26", "7.30"
        ]
    );
    assert!(rate.contains("A&lt;b&gt;") && !rate.contains("A<b>"));
    assert!(!rate.contains("10.1") && !rate.contains("7.00"));
    assert!(rate.contains("16:00 更新"), "{rate}");
    // trx: price, change, high and low, and in yuan at the lowest offer.
    let trx = reply_to(11);
    let trx = trx["text"].as_str().unwrap();
    for part in [
        "TRX/USDT",
        "<b>0.3512</b> USDT",
        "+2.36%",
        "0.3600",
        "0.3400",
        "約合人民幣：<b>2.52</b>",
        "7.18",
    ] {
        assert!(trx.contains(part), "{part} in {trx}");
    }
    // A coin code alone.
    let btc = reply_to(12);
    let btc = btc["text"].as_str().unwrap();
    assert!(btc.contains("BTC/USDT") && btc.contains("65000.1") && btc.contains("466,700.72"));
    // OKX was asked as a browser, TronGrid and toncenter not at all.
    assert!(
        hits()
            .lock()
            .unwrap()
            .iter()
            .filter(|h| h.namespace == "global" && h.path.starts_with("/v3/c2c"))
            .all(|h| h
                .headers
                .get("user-agent")
                .is_some_and(|a| a.contains("Mozilla")))
    );
    Ok(())
}

/// 1.1 補十二: the group's one switch sends every answer privately to the
/// asker, with the group told when the private chat refuses the bot.
#[tokio::test]
async fn answers_go_privately_when_the_group_chooses_so() -> Result<()> {
    let (e, api) = setup().await?;
    switch(&e, all_on()).await?;
    // The menu button flips the switch; the menu (shown again at once as a
    // preview) is worded for the other direction.
    let stored: Settings = e.db.settings(&e.scope(CHAT), "query").await?;
    assert!(!stored.reply_private);
    e.handle(&click(&format!("f:{CHAT}:query:reply_private")), AT)
        .await?;
    let stored: Settings = e.db.settings(&e.scope(CHAT), "query").await?;
    assert!(stored.reply_private);
    let menu = screen(&e.handle(&click(&format!("m:{CHAT}:query")), AT).await?);
    let first = rows(&menu)[0][0].clone();
    assert_eq!(
        first["callback_data"],
        format!("f:{CHAT}:query:reply_private")
    );
    assert!(
        first["text"]
            .as_str()
            .unwrap()
            .ends_with("回覆位置：私訊給發指令的人（點此改為群裡）"),
        "{first}"
    );
    assert_eq!(
        rows_of(&menu)[1],
        vec![
            format!("m:{CHAT}:query:rate"),
            format!("m:{CHAT}:query:tron")
        ]
    );
    // The lookups still switch on their own; the delete time is set.
    e.handle(
        &click(&format!("p:{CHAT}:query:rate_delete_after:300:rate")),
        AT,
    )
    .await?;
    api.calls.lock().unwrap().clear();
    e.handle(&group(20, MEMBER, "z0"), AT).await?;
    e.handle(&group(21, ADMIN, "trx"), AT).await?;
    let queued = jobs(&e).await?;
    assert_eq!(queued.len(), 2);
    for job in &queued {
        assert_eq!(
            job.body["user"],
            if job.body["reply_to"] == 20 {
                MEMBER
            } else {
                ADMIN
            }
        );
    }
    while let Some(job) = e.db.claim_job(&e.tenant, AT).await? {
        runtime::execute_job_at(&e, &job, AT).await?;
    }
    let sent: Vec<Value> = api
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, _)| m == "sendMessage")
        .map(|(_, b)| b.clone())
        .collect();
    assert_eq!(sent.len(), 2, "{sent:?}");
    let to = |user: i64| {
        sent.iter()
            .find(|b| b["chat_id"] == user)
            .unwrap_or_else(|| panic!("no private answer to {user}"))
            .clone()
    };
    let rate = to(MEMBER);
    assert!(rate["text"].as_str().unwrap().contains("歐易 OTC 即時報價"));
    assert_eq!(rate["parse_mode"], "HTML");
    // Private: no reply, no deletion (the delete time keeps the group tidy).
    assert!(rate.get("reply_parameters").is_none(), "{rate}");
    assert!(rate.get("_after_send").is_none(), "{rate}");
    assert!(to(ADMIN)["text"].as_str().unwrap().contains("TRX/USDT"));
    // Nothing went to the group.
    assert!(sent.iter().all(|b| b["chat_id"] != CHAT));
    // The effect carries the group fallback for a private chat that
    // refuses the bot: a reply to the question, deleted like an answer,
    // with the button opening the private chat.
    let effect = query::answer_effect(
        &Settings {
            reply_private: true,
            rate_delete_after: 300,
            ..all_on()
        },
        Kind::Rate,
        CHAT,
        20,
        MEMBER,
        "answer",
        "gouer_bot",
        "zh-CN",
    )?;
    assert_eq!(effect.body["chat_id"], MEMBER);
    let fallback = &effect.body["_on_reject"];
    assert_eq!(fallback["body"]["chat_id"], CHAT);
    assert_eq!(fallback["body"]["reply_parameters"]["message_id"], 20);
    assert!(
        fallback["body"]["text"]
            .as_str()
            .unwrap()
            .contains("请先点下方按钮打开与机器人的对话"),
        "{fallback}"
    );
    assert_eq!(
        fallback["body"]["reply_markup"]["inline_keyboard"][0][0]["url"],
        "https://t.me/gouer_bot?start=home"
    );
    assert!(fallback["body"].get("_after_send").is_some(), "{fallback}");
    // A job queued before the switch existed (no asker) answers in the group.
    let effect = query::answer_effect(
        &Settings {
            reply_private: true,
            ..all_on()
        },
        Kind::Rate,
        CHAT,
        20,
        0,
        "answer",
        "gouer_bot",
        "zh-CN",
    )?;
    assert_eq!(effect.body["chat_id"], CHAT);
    assert!(effect.body.get("_on_reject").is_none());
    // Flipped back: answers return to the group.
    e.handle(&click(&format!("f:{CHAT}:query:reply_private")), AT)
        .await?;
    let stored: Settings = e.db.settings(&e.scope(CHAT), "query").await?;
    assert!(!stored.reply_private);
    api.calls.lock().unwrap().clear();
    e.handle(&group_at(30, MEMBER, "z0", AT + 10), AT + 10)
        .await?;
    while let Some(job) = e.db.claim_job(&e.tenant, AT + 10).await? {
        runtime::execute_job_at(&e, &job, AT + 10).await?;
    }
    let sent: Vec<Value> = api
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, _)| m == "sendMessage")
        .map(|(_, b)| b.clone())
        .collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["chat_id"], CHAT);
    assert_eq!(sent[0]["reply_parameters"]["message_id"], 30);
    Ok(())
}

#[tokio::test]
async fn unknown_coin_names_and_chat_words_do_not_trigger() -> Result<()> {
    let (e, _) = setup().await?;
    switch(&e, all_on()).await?;
    // Once OKX's list is known, only its USDT spot codes are asked.
    assert!(query::global().coins(AT).await.is_some());
    for (id, word) in [
        (20, "hello"),
        (21, "ok"),
        (22, "666"),
        (23, "btc usdt"),
        (24, "only"),
        (25, "old"),
        (26, "a"),
        (27, "abcdefghijk"),
        (28, "z0z0"),
        (29, "你好"),
    ] {
        e.handle(&group(id, MEMBER, word), AT).await?;
    }
    assert!(jobs(&e).await?.is_empty());
    e.handle(&group(30, MEMBER, "Doge"), AT).await?;
    assert_eq!(jobs(&e).await?.len(), 1);
    // The two words are their lookups' own: with those off, nothing.
    switch(
        &e,
        Settings {
            coin_enabled: true,
            ..Default::default()
        },
    )
    .await?;
    e.handle(&group(31, MEMBER, "z0"), AT).await?;
    e.handle(&group(32, MEMBER, "TRX"), AT + 20).await?;
    assert_eq!(jobs(&e).await?.len(), 1);
    // With coins off, a code is chat.
    switch(
        &e,
        Settings {
            rate_enabled: true,
            ..Default::default()
        },
    )
    .await?;
    e.handle(&group(33, MEMBER, "eth"), AT).await?;
    assert_eq!(jobs(&e).await?.len(), 1);
    // While the list is unknown no code is asked (see
    // chat_words_ask_nothing_while_the_coin_list_is_unknown).
    switch(&e, all_on()).await?;
    for word in ["hello", "btc"] {
        assert!(query::asks(&all_on(), word, false, None).is_empty());
    }
    // A job asked for a code (the list changed meanwhile) answers only
    // OKX's codes: a chat word gets nothing.
    let job = Job {
        id: format!("{}:query:{CHAT}:coin:HELLO:1", e.tenant),
        tenant: e.tenant.clone(),
        chat: CHAT,
        kind: "query".into(),
        body: json!({"what":"coin","value":"HELLO","reply_to":40}),
        attempts: 1,
    };
    e.db.enqueue(&job.id, &e.scope(CHAT), "query", &job.body, AT)
        .await?;
    assert!(
        answer_with(&e, &lookup("chat-words"), &job)
            .await?
            .is_none()
    );
    assert_eq!(
        state(&e, &job.id).await?,
        ("done".into(), "not an OKX USDT spot code".into())
    );
    // ...and nothing either while OKX's list cannot be read.
    let job = Job {
        id: format!("{}:query:{CHAT}:coin:BTC:1", e.tenant),
        body: json!({"what":"coin","value":"BTC","reply_to":41}),
        ..job
    };
    e.db.enqueue(&job.id, &e.scope(CHAT), "query", &job.body, AT)
        .await?;
    assert!(answer_with(&e, &lookup("fail"), &job).await?.is_none());
    assert_eq!(state(&e, &job.id).await?.1, "OKX spot list unavailable");
    Ok(())
}

/// Review 09-28: while OKX's list is unknown (not loaded yet, or OKX cannot
/// be read) chat words used to be queued as coin lookups, each counted in
/// the group's twenty a minute, so chat could leave no room for the
/// addresses administrators post. Now nothing is queued for a code until
/// the list is known; the list loads in the background, once at a time.
#[tokio::test]
async fn chat_words_ask_nothing_while_the_coin_list_is_unknown() -> Result<()> {
    let (e, _) = setup().await?;
    switch(&e, all_on()).await?;
    let ask = |lookup: &'static Lookup, id: i64, from: i64, text: String, at: i64| {
        let e = &e;
        async move {
            let update = group_at(id, from, &text, at);
            let message = update.message.as_ref().unwrap();
            query::on_message_with(
                e,
                &e.scope(CHAT),
                message,
                message.from.as_ref().unwrap(),
                from == ADMIN,
                at,
                lookup,
            )
            .await
        }
    };
    // OKX cannot be read: thirty chat words queue nothing; the list was
    // asked for once.
    let down: &'static Lookup = Box::leak(Box::new(lookup("fail-list")));
    for n in 1..=30 {
        assert!(!ask(down, 200 + n, MEMBER, format!("c{n:02}"), AT).await?);
        tokio::task::yield_now().await;
    }
    for _ in 0..50 {
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(10)).await;
        if count("fail-list", "/api/v5/public/instruments") > 0 {
            break;
        }
    }
    assert!(jobs(&e).await?.is_empty());
    assert_eq!(count("fail-list", "/api/v5/public/instruments"), 1);
    // ...and the group's room is left for what can be answered.
    assert!(ask(down, 240, ADMIN, T_OK.into(), AT).await?);
    assert!(ask(down, 241, MEMBER, "z0".into(), AT).await?);
    assert_eq!(jobs(&e).await?.len(), 2);
    // Before the first load: the first code goes unanswered while the list
    // loads; once it is known the code is asked.
    let fresh: &'static Lookup = Box::leak(Box::new(lookup("list-warm")));
    assert!(!ask(fresh, 250, MEMBER, "btc".into(), AT).await?);
    for _ in 0..500 {
        if fresh.known_coins().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        fresh
            .known_coins()
            .is_some_and(|coins| coins.contains("BTC"))
    );
    assert!(!ask(fresh, 251, MEMBER, "hello".into(), AT + 1).await?);
    assert!(ask(fresh, 252, MEMBER, "btc".into(), AT + 1).await?);
    assert_eq!(count("list-warm", "/api/v5/public/instruments"), 1);
    // No endpoints (refused settings): nothing is fetched at all.
    let none: &'static Lookup = Box::leak(Box::new(Lookup::unavailable()));
    assert!(!ask(none, 260, MEMBER, "eth".into(), AT).await?);
    assert!(none.known_coins().is_none());
    Ok(())
}

#[tokio::test]
async fn addresses_are_checked_only_for_admins() -> Result<()> {
    let (e, _) = setup().await?;
    switch(&e, all_on()).await?;
    let post = format!("付款到 {T_OK}，或 TON {TON_UQ}");
    e.handle(&group(40, MEMBER, &post), AT).await?;
    assert!(jobs(&e).await?.is_empty());
    e.handle(&group(41, ADMIN, &post), AT).await?;
    let queued = jobs(&e).await?;
    assert_eq!(queued.len(), 2);
    let whats: Vec<(&str, &str)> = queued
        .iter()
        .map(|j| {
            (
                j.body["what"].as_str().unwrap(),
                j.body["value"].as_str().unwrap(),
            )
        })
        .collect();
    assert!(whats.contains(&("tron", T_OK)) && whats.contains(&("ton", TON_UQ)));
    // Job ids reach the logs: the addresses in them are hashed.
    for job in &queued {
        assert!(
            !job.id.contains(T_OK) && !job.id.contains(TON_UQ),
            "{}",
            job.id
        );
    }
    // The owner too; in a caption as well.
    let captioned: Update = serde_json::from_value(
        json!({"update_id":42,"message":{"message_id":42,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":OWNER,"first_name":"Owner"},"photo":[{"file_id":"p1"}],"caption":format!("看这个 {T_NEW}")}}),
    )?;
    e.handle(&captioned, AT).await?;
    assert_eq!(jobs(&e).await?.len(), 3);
    // Each chain on its own switch.
    switch(
        &e,
        Settings {
            ton_enabled: true,
            ..Default::default()
        },
    )
    .await?;
    e.handle(&group(43, ADMIN, &format!("{T_PARTIAL} {TON_NEW}")), AT)
        .await?;
    let queued = jobs(&e).await?;
    assert_eq!(queued.len(), 4);
    assert!(
        queued
            .iter()
            .all(|j| j.body["value"] != T_PARTIAL && j.id.len() <= 128)
    );
    Ok(())
}

#[tokio::test]
async fn tron_and_ton_addresses_are_validated_and_reported() -> Result<()> {
    let (e, _) = setup().await?;
    // Address privacy off: this test is about the answers as replies.
    switch(
        &e,
        Settings {
            address_private: false,
            ..all_on()
        },
    )
    .await?;
    // Found next to Chinese text, once; a wrong checksum or a non-base58
    // character is no address; the USDT contract itself is one.
    let found = query::addresses(&format!("地址{T_OK}，再发一次 {T_OK}。"));
    assert_eq!(found, vec![Ask::Tron(T_OK.into())]);
    let broken = format!(
        "{}{}",
        &T_OK[..33],
        if T_OK.ends_with('m') { "n" } else { "m" }
    );
    assert!(!query::tron_address_valid(&broken));
    assert!(query::addresses(&broken).is_empty());
    for bad in ["0", "O", "I", "l"] {
        assert!(!query::tron_address_valid(&format!("{}{bad}", &T_OK[..33])));
    }
    assert!(query::tron_address_valid(
        "TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t"
    ));
    // TON: one account whichever way it is written; a URL around it is fine.
    let found = query::addresses(&format!(
        "{TON_UQ} {TON_EQ} https://tonviewer.com/{TON_UQ} {TON_RAW}"
    ));
    assert_eq!(found.len(), 1);
    let Ask::Ton(address) = &found[0] else {
        panic!("{found:?}")
    };
    assert_eq!(address.raw(), TON_RAW);
    assert_eq!(address.friendly(), TON_UQ);
    assert_eq!(query::ton_address(TON_EQ).unwrap().friendly(), TON_UQ);
    assert_eq!(query::ton_address(TON_RAW).unwrap().hash, address.hash);
    let mut crc = TON_UQ.to_owned();
    crc.replace_range(47..48, "q");
    assert!(query::ton_address(&crc).is_none());
    assert!(query::addresses(&format!("x{TON_RAW}")).is_empty());
    assert!(query::ton_address(query::TON_USDT).is_some());
    // At most three a message, in the order written.
    let five: Vec<String> = (1..=5).map(tron_address).collect();
    assert!(five.iter().all(|a| query::tron_address_valid(a)));
    let asked = query::asks(&all_on(), &five.join(" "), true, None);
    assert_eq!(
        asked,
        five[..3]
            .iter()
            .map(|a| Ask::Tron(a.clone()))
            .collect::<Vec<_>>()
    );
    // The reports.
    let lookup = lookup("reports");
    let job = |value: &str, what: &str, id: i64| Job {
        id: format!("{}:query:{CHAT}:{what}:{id}", e.tenant),
        tenant: e.tenant.clone(),
        chat: CHAT,
        kind: "query".into(),
        body: json!({"what":what,"value":value,"reply_to":id}),
        attempts: 1,
    };
    let report = answer_with(&e, &lookup, &job(T_OK, "tron", 1))
        .await?
        .unwrap();
    assert_eq!(report.body["link_preview_options"]["is_disabled"], true);
    assert_eq!(report.body["reply_parameters"]["message_id"], 1);
    let report = text(&report);
    for part in [
        "TRON 地址查詢",
        "<b>12.345678</b> TRX",
        "<b>100.5</b> USDT",
        "最近 2 筆 USDT 轉帳：",
        "收 <b>100</b> USDT · 對方 <code>TARkPn…S3Br</code> · 01-15 16:00",
        "發 <b>5.5</b> USDT · 對方 <code>TAX4Gj…vcm3</code> · 01-15 15:00",
        &format!("https://tronscan.org/#/address/{T_OK}"),
        "不能當作收款確認",
    ] {
        assert!(report.contains(part), "{part} in {report}");
    }
    // Review 09-28: an address that received USDT but never TRX is not
    // activated (TronGrid has no account for it), yet it holds USDT and has
    // transfers: they are reported, never "nothing on chain".
    let fresh = answer_with(&e, &lookup, &job(T_NEW, "tron", 2))
        .await?
        .unwrap();
    let fresh = text(&fresh);
    for part in [
        "<b>0</b> TRX",
        "<b>50</b> USDT",
        "該地址尚未啟用（沒收過 TRX）。",
        "最近 1 筆 USDT 轉帳：",
        "收 <b>50</b> USDT · 對方 <code>TARkPn…S3Br</code> · 01-15 16:00",
    ] {
        assert!(fresh.contains(part), "{part} in {fresh}");
    }
    assert!(
        !fresh.contains("沒有紀錄") && !fresh.contains("暫無"),
        "{fresh}"
    );
    // The balance was asked of the USDT contract, for this address.
    let call = hits()
        .lock()
        .unwrap()
        .iter()
        .find(|h| h.namespace == "reports" && h.path == "/wallet/triggerconstantcontract")
        .cloned()
        .expect("a balanceOf call");
    assert_eq!(call.method, Method::POST);
    assert_eq!(call.headers["tron-pro-api-key"], "tron-test-key");
    let call: Value = serde_json::from_str(&call.body)?;
    assert_eq!(
        call["parameter"],
        query::balance_of_parameter(T_NEW).unwrap()
    );
    // An activated address is not asked twice for its USDT.
    assert_eq!(count("reports", "/wallet/triggerconstantcontract"), 1);
    let partial = answer_with(&e, &lookup, &job(T_PARTIAL, "tron", 3))
        .await?
        .unwrap();
    assert!(text(&partial).contains("<b>12.345678</b> TRX"));
    assert!(text(&partial).contains("轉帳紀錄暫時查不到，餘額仍為最新。"));
    let down = answer_with(&e, &lookup, &job(T_DOWN, "tron", 4))
        .await?
        .unwrap();
    assert_eq!(
        text(&down),
        format!("⚠️ 地址 <code>{T_DOWN}</code> 查詢失敗，請稍後再試。")
    );
    let ton = answer_with(&e, &lookup, &job(TON_UQ, "ton", 5))
        .await?
        .unwrap();
    let ton = text(&ton);
    let peer = query::ton_address(TON_PEER).unwrap().friendly();
    let peer = format!("{}…{}", &peer[..6], &peer[peer.len() - 4..]);
    for part in [
        "TON 地址查詢",
        &format!("<code>{TON_UQ}</code>"),
        "<b>1.5</b> TON",
        "<b>10</b> USDT",
        "最近 2 筆 USDT 轉帳：",
        &format!("收 <b>2.5</b> USDT · 對方 <code>{peer}</code> · 01-15 16:00"),
        &format!("發 <b>1</b> USDT · 對方 <code>{peer}</code> · 01-15 15:59"),
        &format!("https://tonviewer.com/{TON_UQ}"),
    ] {
        assert!(ton.contains(part), "{part} in {ton}");
    }
    assert!(!ton.contains("<b>9</b> USDT"));
    let fresh = answer_with(&e, &lookup, &job(TON_NEW, "ton", 6))
        .await?
        .unwrap();
    for part in [
        "<b>0</b> TON",
        "<b>0</b> USDT",
        "該地址尚未啟用（錢包未部署）。",
        "暫無 USDT 轉帳紀錄。",
    ] {
        assert!(text(&fresh).contains(part), "{part} in {}", text(&fresh));
    }
    let down = answer_with(&e, &lookup, &job(TON_DOWN, "ton", 7))
        .await?
        .unwrap();
    assert!(text(&down).contains("查詢失敗"));
    // The keys went in their headers; toncenter got the raw address.
    let seen = hits().lock().unwrap().clone();
    assert!(
        seen.iter()
            .filter(|h| h.namespace == "reports" && h.path.starts_with("/v1/"))
            .all(|h| h.headers.get("tron-pro-api-key").map(String::as_str)
                == Some("tron-test-key"))
    );
    assert!(
        seen.iter()
            .filter(|h| h.namespace == "reports"
                && (h.path.starts_with("/api/v2") || h.path.starts_with("/api/v3")))
            .all(|h| h.headers.get("x-api-key").map(String::as_str) == Some("ton-test-key"))
    );
    assert!(seen.iter().any(|h| h.namespace == "reports"
        && h.path == "/api/v2/getAddressInformation"
        && h.query["address"].eq_ignore_ascii_case(TON_RAW)));
    Ok(())
}

#[tokio::test]
async fn moderation_and_keyword_replies_run_before_queries() -> Result<()> {
    let (e, _) = setup().await?;
    switch(&e, all_on()).await?;
    // A banned word removes the message: no lookup.
    e.db.put_settings(
        &e.scope(CHAT),
        "words",
        &json!({"enabled":true,"words":["z0"],"penalty":"delete"}),
    )
    .await?;
    let effects = e.handle(&group(50, MEMBER, "z0"), AT).await?;
    assert!(!effects.is_empty());
    assert!(jobs(&e).await?.is_empty());
    // A keyword reply answers first: no lookup.
    e.db.put_settings(
        &e.scope(CHAT),
        "keywords",
        &json!([{"id":"k1","enabled":true,"keywords":["trx"],"content":{"text":"Keyword answer"}}]),
    )
    .await?;
    let effects = e.handle(&group(51, MEMBER, "trx"), AT).await?;
    assert!(effects.iter().any(|x| x.body["text"] == "Keyword answer"));
    assert!(jobs(&e).await?.is_empty());
    // Link blocking passes administrators by (10-10; it took their links
    // down too before), so the address in an administrator's message is
    // looked up as ever. A member's link goes, with nothing asked.
    e.db.put_settings(&e.scope(CHAT), "linkblock", &json!({"enabled":true}))
        .await?;
    e.handle(&group(54, MEMBER, "https://example.com"), AT)
        .await?;
    assert!(jobs(&e).await?.is_empty());
    e.handle(
        &group(52, ADMIN, &format!("https://example.com {T_OK}")),
        AT,
    )
    .await?;
    assert_eq!(jobs(&e).await?.len(), 1);
    // With both rules off, the same word asks.
    e.db.put_settings(&e.scope(CHAT), "linkblock", &json!({"enabled":false}))
        .await?;
    e.db.put_settings(&e.scope(CHAT), "words", &json!({"enabled":false}))
        .await?;
    e.handle(&group(53, MEMBER, "z0"), AT).await?;
    assert_eq!(jobs(&e).await?.len(), 2);
    Ok(())
}

#[tokio::test]
async fn bots_edits_forwards_channels_and_anonymous_admins_never_trigger() -> Result<()> {
    let (e, _) = setup().await?;
    switch(&e, all_on()).await?;
    let bot: Update = serde_json::from_value(
        json!({"update_id":60,"message":{"message_id":60,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":555,"is_bot":true,"first_name":"Bot"},"text":"z0"}}),
    )?;
    e.handle(&bot, AT).await?;
    let edited: Update = serde_json::from_value(
        json!({"update_id":61,"edited_message":{"message_id":61,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":MEMBER,"first_name":"M"},"text":"z0"}}),
    )?;
    e.handle(&edited, AT).await?;
    let forward = with(
        group(62, 777000, "z0"),
        json!({"is_automatic_forward":true,"sender_chat":{"id":-100777,"type":"channel"}}),
    );
    e.handle(&forward, AT).await?;
    // Review 09-28: words anyone may ask, so that only the channel check
    // stands in the way (an address would be refused as a non-admin's).
    let channel = with(
        group(63, 136817688, "z0"),
        json!({"sender_chat":{"id":-100888,"type":"channel"}}),
    );
    e.handle(&channel, AT).await?;
    let channel_bot = group(67, 136817688, "trx");
    e.handle(&channel_bot, AT).await?;
    let anonymous = with(
        group(64, 1087968824, &format!("trx {T_OK}")),
        json!({"sender_chat":{"id":CHAT,"type":"supergroup"}}),
    );
    e.handle(&anonymous, AT).await?;
    let anonymous_word = with(
        group(65, 1087968824, "z0"),
        json!({"sender_chat":{"id":CHAT,"type":"supergroup"}}),
    );
    e.handle(&anonymous_word, AT).await?;
    assert!(jobs(&e).await?.is_empty());
    // The same words from a member do ask.
    e.handle(&group(66, MEMBER, "z0"), AT).await?;
    assert_eq!(jobs(&e).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn duplicate_queries_are_answered_once_and_groups_are_rate_limited() -> Result<()> {
    let (e, _) = setup().await?;
    switch(&e, all_on()).await?;
    // Two members within ten seconds: one answer; ten seconds on, another.
    e.handle(&group_at(70, MEMBER, "z0", AT), AT).await?;
    e.handle(&group_at(71, OTHER, "Z0", AT + 3), AT + 3).await?;
    assert_eq!(jobs(&e).await?.len(), 1);
    e.handle(&group_at(72, MEMBER, "z0", AT + 10), AT + 10)
        .await?;
    assert_eq!(jobs(&e).await?.len(), 2);
    // The same address within thirty seconds: once.
    e.handle(&group_at(73, ADMIN, T_OK, AT), AT).await?;
    e.handle(&group_at(74, ADMIN, T_OK, AT + 29), AT + 29)
        .await?;
    assert_eq!(jobs(&e).await?.len(), 3);
    // Twenty lookups a minute per group; the rest are not answered.
    let (e, _) = setup().await?;
    switch(&e, all_on()).await?;
    for n in 1..=25 {
        e.handle(&group(100 + n, MEMBER, &format!("c{n:02}")), AT)
            .await?;
    }
    let queued = jobs(&e).await?;
    assert_eq!(queued.len(), query::PER_MINUTE as usize);
    assert!(!queued.iter().any(|j| j.body["value"] == "C21"));
    // A minute on there is room again.
    e.handle(&group_at(130, MEMBER, "c21", AT + 61), AT + 61)
        .await?;
    assert_eq!(jobs(&e).await?.len(), 21);
    // Review 09-28: the windows slide, so asks either side of a window's
    // edge (the 9th and the 11th second) are answered once too.
    let (e, _) = setup().await?;
    switch(&e, all_on()).await?;
    e.handle(&group_at(75, MEMBER, "z0", AT + 9), AT + 9)
        .await?;
    e.handle(&group_at(76, OTHER, "z0", AT + 11), AT + 11)
        .await?;
    assert_eq!(jobs(&e).await?.len(), 1);
    e.handle(&group_at(77, OTHER, "z0", AT + 19), AT + 19)
        .await?;
    assert_eq!(jobs(&e).await?.len(), 2);
    e.handle(&group_at(78, ADMIN, T_OK, AT + 29), AT + 29)
        .await?;
    e.handle(&group_at(79, ADMIN, T_OK, AT + 31), AT + 31)
        .await?;
    e.handle(&group_at(80, ADMIN, T_OK, AT + 58), AT + 58)
        .await?;
    assert_eq!(jobs(&e).await?.len(), 3);
    e.handle(&group_at(81, ADMIN, T_OK, AT + 59), AT + 59)
        .await?;
    assert_eq!(jobs(&e).await?.len(), 4);
    // Three addresses in one message count as three.
    let (e, _) = setup().await?;
    switch(&e, all_on()).await?;
    for n in 0..7u8 {
        let three: Vec<String> = (0..3).map(|i| tron_address(10 + n * 3 + i)).collect();
        e.handle(&group(140 + i64::from(n), ADMIN, &three.join("\n")), AT)
            .await?;
    }
    assert_eq!(jobs(&e).await?.len(), 20);
    Ok(())
}

#[tokio::test]
async fn lookups_are_cached_and_failures_explained() -> Result<()> {
    // Offers: kept a minute.
    let cached = lookup("cache");
    for at in [AT, AT + 59] {
        assert!(cached.quotes(at).await.is_some());
    }
    assert_eq!(count("cache", "/v3/c2c"), 1);
    assert!(cached.quotes(AT + 61).await.is_some());
    assert_eq!(count("cache", "/v3/c2c"), 2);
    // An address: a minute too (both requests once).
    for at in [AT, AT + 30] {
        assert!(cached.tron(T_OK, at).await.is_some());
    }
    assert_eq!(count("cache", &format!("/v1/accounts/{T_OK}")), 2);
    // Prices: thirty seconds.
    cached.ticker("TRX", AT).await.unwrap();
    cached.ticker("TRX", AT + 29).await.unwrap();
    assert_eq!(count("cache", "/api/v5/market/ticker"), 1);
    cached.ticker("TRX", AT + 31).await.unwrap();
    assert_eq!(count("cache", "/api/v5/market/ticker"), 2);
    // A partly failed report is kept only briefly.
    cached.tron(T_PARTIAL, AT).await.unwrap();
    cached.tron(T_PARTIAL, AT + 14).await.unwrap();
    assert_eq!(count("cache", &format!("/v1/accounts/{T_PARTIAL}")), 2);
    cached.tron(T_PARTIAL, AT + 16).await.unwrap();
    assert_eq!(count("cache", &format!("/v1/accounts/{T_PARTIAL}")), 4);
    // The spot list: six hours.
    cached.coins(AT).await.unwrap();
    cached.coins(AT + 6 * 3600 - 1).await.unwrap();
    assert_eq!(count("cache", "/api/v5/public/instruments"), 1);
    assert!(cached.known_coins().unwrap().contains("DOGE"));
    // Failures: kept fifteen seconds, then asked again.
    let failing = lookup("fail");
    let before = count("fail", "/v3/c2c");
    assert!(failing.quotes(AT).await.is_none());
    assert!(failing.quotes(AT + 14).await.is_none());
    assert_eq!(count("fail", "/v3/c2c"), before + 1);
    assert!(failing.quotes(AT + 16).await.is_none());
    assert_eq!(count("fail", "/v3/c2c"), before + 2);
    // ...and explained, in three languages.
    for (language, expected) in [
        ("zh-TW", "⚠️ 取得歐易 OTC 即時報價失敗，請稍後再試。"),
        ("zh-CN", "⚠️ 获取欧易 OTC 实时报价失败，请稍后再试。"),
        ("en", "⚠️ Couldn't get the OKX OTC prices; try again later."),
    ] {
        assert_eq!(query::rate_text(language, None, "Asia/Shanghai"), expected);
    }
    assert!(
        query::price_text("zh-CN", "TRX", None, None, "Asia/Shanghai")
            .contains("获取 TRX 价格失败")
    );
    assert!(query::tron_text("en", T_OK, None, "UTC").contains("Couldn't look up"));
    let empty = Arc::new(vec![]);
    assert_eq!(
        query::rate_text("zh-CN", Some(&(empty, AT)), "Asia/Shanghai"),
        "目前没有支付宝卖单。"
    );
    // The answer in the group says so; the job is done, not retried.
    let (e, _) = setup().await?;
    switch(&e, all_on()).await?;
    e.handle(&group(80, MEMBER, "z0"), AT).await?;
    let job = jobs(&e).await?.remove(0);
    let answer = answer_with(&e, &failing, &job).await?.unwrap();
    assert!(text(&answer).contains("取得歐易 OTC 即時報價失敗"));
    assert_eq!(state(&e, &job.id).await?.0, "done");
    // Refused endpoints: nothing is asked, every lookup fails.
    assert!(Endpoints::new(Some("ftp://x"), None, None, None, None).is_err());
    assert!(Endpoints::new(None, Some("https://u:p@x"), None, None, None).is_err());
    assert!(Lookup::unavailable().quotes(AT).await.is_none());
    let defaults = Endpoints::new(None, None, Some(" "), None, None)?;
    assert_eq!(defaults.okx, "https://www.okx.com");
    assert_eq!(defaults.tron, "https://api.trongrid.io");
    assert_eq!(defaults.ton, "https://toncenter.com");
    assert!(defaults.tron_key.is_none());
    Ok(())
}

/// Review 09-28: a lookup waited for one of the two slots without end, and
/// a slow service could keep a job past its 100 seconds, when the runner
/// cut it off and ran it again minutes later. Now the wait for a slot and
/// the whole lookup are bounded: past them the group is told it failed and
/// the job is done.
#[tokio::test]
async fn slow_lookups_are_answered_as_failed_within_their_limits() -> Result<()> {
    assert!(query::SLOT_WAIT < query::ANSWER_WITHIN);
    assert!(query::ANSWER_WITHIN + Duration::from_secs(30) < runtime::Pace::default().job_timeout);
    // Both slots busy with slow answers: a third lookup gives up waiting.
    let slow = lookup("slow").with_waits(Duration::from_millis(200), Duration::from_secs(10));
    let began = Instant::now();
    let (first, second, third) =
        tokio::join!(slow.ticker("C01", AT), slow.ticker("C02", AT), async {
            let result = slow.ticker("C03", AT).await;
            (result, began.elapsed())
        });
    assert!(first.is_some() && second.is_some());
    assert!(third.0.is_none());
    assert!(third.1 < Duration::from_millis(1200), "{:?}", third.1);
    // A job whose lookup runs past its limit answers with the failure.
    let (e, _) = setup().await?;
    // Address privacy off: this test is about the answers as replies.
    switch(
        &e,
        Settings {
            address_private: false,
            ..all_on()
        },
    )
    .await?;
    e.handle(&group(85, MEMBER, "z0"), AT).await?;
    e.handle(&group(86, ADMIN, TON_UQ), AT).await?;
    let hurried = lookup("slow").with_waits(Duration::from_secs(5), Duration::from_millis(300));
    for job in jobs(&e).await? {
        let began = Instant::now();
        let answer = answer_with(&e, &hurried, &job).await?.unwrap();
        assert!(began.elapsed() < Duration::from_millis(1200));
        match job.body["what"].as_str().unwrap() {
            "rate" => assert!(text(&answer).contains("取得歐易 OTC 即時報價失敗")),
            _ => assert_eq!(
                text(&answer),
                format!("⚠️ 地址 <code>{TON_UQ}</code> 查詢失敗，請稍後再試。")
            ),
        }
        assert_eq!(state(&e, &job.id).await?.0, "done");
    }
    Ok(())
}

/// What the code logs, at warning level and up, from the first lookup on
/// (see [`logs`]).
#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for Logs {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Logs {
    type Writer = Logs;
    fn make_writer(&'a self) -> Logs {
        self.clone()
    }
}
impl Logs {
    /// The lines logged inside a span that carries `marker` (see
    /// [`tagged`]), whichever thread logged them.
    fn lines(&self, marker: &str) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap())
            .lines()
            .filter(|line| line.contains(marker))
            .collect::<Vec<_>>()
            .join("\n")
    }
}
/// The one log capture of this test binary: a process-wide subscriber, set
/// once, before any lookup runs (`server` sets it first). 09-29: a
/// per-thread subscriber (`set_default`) missed lines now and then, when a
/// test on another thread reached the same log site first and the site was
/// decided without it; a test tells its lines apart by a span of its own
/// instead.
fn logs() -> &'static Logs {
    static LOGS: OnceLock<Logs> = OnceLock::new();
    LOGS.get_or_init(|| {
        let logs = Logs::default();
        tracing::subscriber::set_global_default(
            tracing_subscriber::fmt()
                .with_writer(logs.clone())
                .with_ansi(false)
                .with_max_level(tracing::Level::WARN)
                .finish(),
        )
        .expect("the only subscriber in this test binary");
        logs
    })
}
/// `work` inside a span naming `marker`, so its log lines can be found.
async fn tagged<F: std::future::Future>(marker: &str, work: F) -> F::Output {
    use tracing::Instrument;
    work.instrument(tracing::warn_span!("capture", test = %marker))
        .await
}

/// Review 09-28: a failed TronGrid request was logged with its path, which
/// holds the address an administrator posted. The logs keep no one's
/// address: the requests are named instead.
#[tokio::test]
async fn failed_address_lookups_keep_the_address_out_of_the_logs() -> Result<()> {
    let lookup = lookup("log-check");
    let marker = "capture{test=log-check}";
    tagged("log-check", async {
        assert!(lookup.tron(T_DOWN, AT).await.is_none());
        assert!(lookup.tron(T_PARTIAL, AT).await.is_some());
        assert!(
            lookup
                .ton(&query::ton_address(TON_DOWN).unwrap(), AT)
                .await
                .is_none()
        );
    })
    .await;
    let text = logs().lines(marker);
    assert!(text.contains("trongrid account: HTTP 500"), "{text}");
    assert!(text.contains("trongrid transfers: HTTP 500"), "{text}");
    assert!(
        text.contains("/api/v2/getAddressInformation: HTTP 500"),
        "{text}"
    );
    for address in [T_DOWN, T_PARTIAL, TON_DOWN, "1212121212"] {
        assert!(!text.contains(address), "{address} in {text}");
    }
    // An address without an account whose balance cannot be read either:
    // said so, never a balance of 0 or a claim that the balances are current.
    let report = query::TronReport {
        account: query::TronAccount {
            activated: false,
            trx_sun: 0,
            usdt: None,
        },
        transfers: None,
    };
    let shown = query::tron_text(
        "zh-CN",
        T_NEW,
        Some(&(Arc::new(report), AT)),
        "Asia/Shanghai",
    );
    for part in [
        "USDT 余额：暂时查不到",
        "该地址尚未激活（未收过 TRX）。",
        "转账记录暂时查不到。",
    ] {
        assert!(shown.contains(part), "{part} in {shown}");
    }
    assert!(
        !shown.contains("余额仍为最新") && !shown.contains("<b>0</b> USDT"),
        "{shown}"
    );
    Ok(())
}

#[tokio::test]
async fn results_follow_each_modules_delete_time() -> Result<()> {
    let (e, _) = setup().await?;
    switch(
        &e,
        Settings {
            rate_delete_after: 60,
            tron_delete_after: 0,
            coin_delete_after: 90,
            address_private: false,
            ..all_on()
        },
    )
    .await?;
    e.handle(&group(90, MEMBER, "z0"), AT).await?;
    e.handle(&group(91, ADMIN, T_OK), AT).await?;
    e.handle(&group(92, MEMBER, "ETH"), AT).await?;
    let lookup = lookup("delete-times");
    for job in jobs(&e).await? {
        let answer = answer_with(&e, &lookup, &job).await?.unwrap();
        let after = &answer.body["_after_send"]["delete_after"];
        match job.body["what"].as_str().unwrap() {
            "rate" => assert_eq!(after, 60),
            "coin" => assert_eq!(after, 90),
            _ => assert!(answer.body.get("_after_send").is_none()),
        }
    }
    // The asking message itself stays (address privacy is off here; on, see
    // address_privacy_removes_the_asking_message_and_answers_without_a_reply).
    let deletes: i64 = sqlx::query_scalar(&e.db.sql(
        "SELECT COUNT(*) FROM jobs WHERE tenant=? AND kind='telegram' AND body LIKE '%deleteMessage%'",
    ))
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(deletes, 0);
    Ok(())
}

/// The deleteMessage jobs queued so far: (chat, message id).
async fn deletions(e: &Engine) -> Result<Vec<(i64, i64)>> {
    let bodies: Vec<String> = sqlx::query_scalar(&e.db.sql(
        "SELECT body FROM jobs WHERE tenant=? AND kind='telegram' AND body LIKE '%deleteMessage%' ORDER BY id",
    ))
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(bodies
        .iter()
        .map(|b| {
            let effect: Effect = serde_json::from_str(b).unwrap();
            assert_eq!(effect.method, "deleteMessage");
            (
                effect.body["chat_id"].as_i64().unwrap(),
                effect.body["message_id"].as_i64().unwrap(),
            )
        })
        .collect())
}

/// 1.1 補四十三: on the group's address privacy switch (on by default) the
/// message that posted an address is deleted as soon as it is recognised,
/// the answer does not reply to it and says the message was removed; the
/// price lookups are untouched; off, the message stays and the answer
/// replies as before.
#[tokio::test]
async fn address_privacy_removes_the_asking_message_and_answers_without_a_reply() -> Result<()> {
    let (e, _) = setup().await?;
    assert!(Settings::default().address_private);
    assert!(Settings::default().hides_asker(Kind::Tron));
    assert!(Settings::default().hides_asker(Kind::Ton));
    assert!(!Settings::default().hides_asker(Kind::Rate));
    switch(&e, all_on()).await?;
    e.handle(&group(80, MEMBER, "z0"), AT).await?;
    e.handle(&group(81, ADMIN, &format!("查一下 {T_OK}")), AT)
        .await?;
    e.handle(&group(82, OWNER, TON_UQ), AT).await?;
    // The price question stays; both address messages are gone.
    assert_eq!(deletions(&e).await?, vec![(CHAT, 81), (CHAT, 82)]);
    let queued = jobs(&e).await?;
    assert_eq!(queued.len(), 3);
    let lookup = lookup("address-privacy");
    for job in &queued {
        let answer = answer_with(&e, &lookup, job).await?.unwrap();
        let what = job.body["what"].as_str().unwrap();
        if what == "rate" {
            assert_eq!(answer.body["reply_parameters"]["message_id"], 80);
            assert!(!text(&answer).contains("🔒"), "{}", text(&answer));
        } else {
            assert!(answer.body.get("reply_parameters").is_none(), "{answer:?}");
            assert_eq!(answer.body["chat_id"], CHAT);
            assert!(
                text(&answer).ends_with("<i>🔒 為保護隱私，發地址的那則訊息已刪除。</i>")
                    || text(&answer).ends_with("<i>🔒 为保护隐私，发地址的那条消息已删除。</i>"),
                "{}",
                text(&answer)
            );
        }
    }
    // Asked again within the once-window: no new lookup, but the message
    // is still removed (the privacy is the point).
    e.handle(&group_at(83, ADMIN, T_OK, AT + 5), AT + 5).await?;
    assert_eq!(jobs(&e).await?.len(), 3);
    assert_eq!(
        deletions(&e).await?,
        vec![(CHAT, 81), (CHAT, 82), (CHAT, 83)]
    );
    // A member's address is not looked up, so nothing of theirs is removed.
    e.handle(&group_at(84, MEMBER, T_NEW, AT + 5), AT + 5)
        .await?;
    assert_eq!(deletions(&e).await?.len(), 3);
    // The private-answer switch keeps the deletion: the private answer has
    // the note, the group fallback replies to nothing.
    let effect = query::answer_effect(
        &Settings {
            reply_private: true,
            ..all_on()
        },
        Kind::Tron,
        CHAT,
        81,
        ADMIN,
        "answer",
        "gouer_bot",
        "zh-CN",
    )?;
    assert_eq!(effect.body["chat_id"], ADMIN);
    assert!(
        effect.body["_on_reject"]["body"]
            .get("reply_parameters")
            .is_none(),
        "{effect:?}"
    );
    // Switched off from the menu: the message stays and the answer replies.
    e.handle(&click(&format!("f:{CHAT}:query:address_private")), AT + 60)
        .await?;
    let stored: Settings = e.db.settings(&e.scope(CHAT), "query").await?;
    assert!(!stored.address_private);
    let menu = screen(
        &e.handle(&click(&format!("m:{CHAT}:query")), AT + 60)
            .await?,
    );
    let cells: Vec<Value> = rows(&menu).into_iter().flatten().collect();
    assert!(
        cells[6]["text"]
            .as_str()
            .unwrap()
            .ends_with("地址隱私：關（發地址的訊息保留，點此開啟）"),
        "{}",
        cells[6]
    );
    e.handle(&group_at(85, ADMIN, T_NEW, AT + 60), AT + 60)
        .await?;
    assert_eq!(deletions(&e).await?.len(), 3);
    let job = jobs(&e)
        .await?
        .into_iter()
        .find(|j| j.body["value"] == T_NEW)
        .unwrap();
    let answer = answer_with(&e, &lookup, &job).await?.unwrap();
    assert_eq!(answer.body["reply_parameters"]["message_id"], 85);
    assert!(!text(&answer).contains("🔒"), "{}", text(&answer));
    Ok(())
}

#[tokio::test]
async fn switching_a_module_off_before_its_job_runs_sends_nothing() -> Result<()> {
    let (e, _) = setup().await?;
    switch(&e, all_on()).await?;
    e.handle(&group(95, MEMBER, "z0"), AT).await?;
    e.handle(&group(96, ADMIN, TON_UQ), AT).await?;
    switch(
        &e,
        Settings {
            ton_enabled: true,
            ..Default::default()
        },
    )
    .await?;
    let lookup = lookup("switched-off");
    for job in jobs(&e).await? {
        let answer = answer_with(&e, &lookup, &job).await?;
        let (state, error) = state(&e, &job.id).await?;
        assert_eq!(state, "done");
        if job.body["what"] == "rate" {
            assert!(answer.is_none());
            assert_eq!(error, "lookup off");
        } else {
            assert!(answer.is_some());
        }
    }
    // OKX was never asked for the switched-off z0.
    assert_eq!(count("switched-off", "/v3/c2c"), 0);
    Ok(())
}

#[tokio::test]
async fn private_chats_do_not_answer_queries() -> Result<()> {
    let (e, _) = setup().await?;
    switch(&e, all_on()).await?;
    e.db.put_settings(&e.scope(ADMIN), query::MODULE, &all_on())
        .await?;
    for (id, word) in [(1, "z0"), (2, "trx"), (3, "btc"), (4, T_OK), (5, TON_UQ)] {
        let private: Update = serde_json::from_value(
            json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":ADMIN,"type":"private"},"from":{"id":ADMIN,"first_name":"Admin"},"text":word}}),
        )?;
        e.handle(&private, AT).await?;
    }
    assert!(jobs(&e).await?.is_empty());
    Ok(())
}

#[test]
fn okx_trongrid_and_toncenter_payloads_parse_strictly() {
    // OKX OTC: the code must say success; offers missing a price or a name
    // are skipped; prices sort as numbers.
    assert!(query::parse_quotes(&json!({"code":1,"data":{"sell":[]}})).is_err());
    assert!(query::parse_quotes(&json!({"code":0})).is_err());
    let quotes = query::parse_quotes(&json!({"code":"0","data":{"sell":[
        {"price":"10.1","nickName":"b"},{"price":"7.2","nickName":"a"},{"price":"x","nickName":"c"},{"nickName":"d"},{"price":"7.1","nickName":" "}
    ]}}))
    .unwrap();
    assert_eq!(
        quotes.iter().map(|q| q.price.as_str()).collect::<Vec<_>>(),
        vec!["7.2", "10.1"]
    );
    // OKX ticker and spot list.
    assert!(query::parse_ticker(&json!({"code":"51001","data":[]})).is_err());
    assert!(query::parse_ticker(&json!({"code":"0","data":[{"last":"1"}]})).is_err());
    let ticker = query::parse_ticker(
        &json!({"code":"0","data":[{"last":"2","open24h":"1.6","high24h":"2.1","low24h":"1.5"}]}),
    )
    .unwrap();
    assert!((ticker.change().unwrap() - 25.0).abs() < 1e-9);
    assert!(query::parse_coins(&json!({"code":"0","data":[]})).is_err());
    let coins = query::parse_coins(&json!({"code":"0","data":[
        {"baseCcy":"btc","quoteCcy":"USDT","state":"live"},
        {"baseCcy":"ETH","quoteCcy":"USDC","state":"live"},
        {"baseCcy":"OLD","quoteCcy":"USDT","state":"suspend"}
    ]}))
    .unwrap();
    assert_eq!(coins.into_iter().collect::<Vec<_>>(), vec!["BTC"]);
    // TronGrid: no data is an address never activated.
    assert!(query::parse_tron_account(&json!({"success":false,"data":[]})).is_err());
    let fresh = query::parse_tron_account(&json!({"success":true,"data":[]})).unwrap();
    assert!(!fresh.activated);
    let account = query::parse_tron_account(&json!({"success":true,"data":[
        {"balance":1_000_000,"trc20":[{"TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t":"2500000"}]}
    ]}))
    .unwrap();
    assert_eq!(
        (account.trx_sun, account.usdt),
        (1_000_000, Some(2_500_000))
    );
    assert_eq!(fresh.usdt, None);
    assert_eq!(
        query::parse_tron_account(&json!({"success":true,"data":[{}]}))
            .unwrap()
            .usdt,
        Some(0)
    );
    assert!(query::parse_tron_account(&json!({"success":true,"data":[{"balance":"x"}]})).is_err());
    assert!(query::parse_tron_transfers(&json!({"success":false})).is_err());
    let transfers = query::parse_tron_transfers(&json!({"success":true,"data":[
        {"transaction_id":"a","from":"F","to":"T","token_info":{"address":"TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t"},"value":"1","block_timestamp":1},
        {"transaction_id":"b","from":"F","to":"T","token_info":{"address":"Tother"},"value":"1","block_timestamp":1}
    ]}))
    .unwrap();
    assert_eq!(transfers.len(), 1);
    // An allowance (Approval) is no transfer; a list without types is read.
    let transfers = query::parse_tron_transfers(&json!({"success":true,"data":[
        {"transaction_id":"a","from":"F","to":"S","type":"Approval","token_info":{"address":"TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t"},"value":"9","block_timestamp":2},
        {"transaction_id":"b","from":"F","to":"T","type":"Transfer","token_info":{"address":"TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t"},"value":"1","block_timestamp":1}
    ]}))
    .unwrap();
    assert_eq!(
        transfers.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["b"]
    );
    // USDT's balanceOf: the address's 20 bytes in one word; one word back.
    assert_eq!(
        query::balance_of_parameter(&tron_address(7)).unwrap(),
        format!("{}{}", "0".repeat(24), "07".repeat(20))
    );
    assert!(query::balance_of_parameter("TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6x").is_none());
    let word = |hex: &str| json!({"result":{"result":true},"constant_result":[hex]});
    assert_eq!(
        query::parse_usdt_balance(&word(&format!("{:064x}", 50_000_000))).unwrap(),
        50_000_000
    );
    assert!(
        query::parse_usdt_balance(&json!({"result":{"code":"CONTRACT_VALIDATE_ERROR"}})).is_err()
    );
    assert!(query::parse_usdt_balance(&word("00")).is_err());
    assert!(query::parse_usdt_balance(&word(&format!("1{}", "0".repeat(63)))).is_err());
    assert!(query::parse_usdt_balance(&word(&"z".repeat(64))).is_err());
    // toncenter.
    assert!(query::parse_ton_account(&json!({"ok":false})).is_err());
    let ton =
        query::parse_ton_account(&json!({"ok":true,"result":{"balance":123,"state":"frozen"}}))
            .unwrap();
    assert_eq!((ton.nano, ton.active), (123, false));
    assert!(query::parse_jetton_balance(&json!({})).is_err());
    assert_eq!(
        query::parse_jetton_balance(&json!({"jetton_wallets":[]})).unwrap(),
        0
    );
    assert!(query::parse_jetton_transfers(&json!({"error":"x"})).is_err());
    let jettons = query::parse_jetton_transfers(&json!({"jetton_transfers":[
        {"source":"0:A","destination":"0:B","amount":"5","transaction_now":9,"transaction_aborted":false},
        {"source":"0:A","destination":"0:B","amount":"6","transaction_now":8,"transaction_aborted":true},
        {"source":"0:A","amount":"7","transaction_now":7}
    ]}))
    .unwrap();
    assert_eq!(jettons.len(), 1);
    assert_eq!(jettons[0].amount, 5);
    // Amounts.
    assert_eq!(query::format_units(100_500_000, 6), "100.5");
    assert_eq!(query::format_units(1_234_567_000_000, 6), "1,234,567");
    assert_eq!(query::format_units(1_500_000_000, 9), "1.5");
    assert_eq!(query::format_units(1_234_567_891, 9), "1.234567");
    assert_eq!(query::format_units(0, 6), "0");
    assert_eq!(query::format_units(999, 0), "999");
    // Codes.
    assert_eq!(query::coin_code(" btc "), Some("BTC".into()));
    assert_eq!(query::coin_code("1inch"), Some("1INCH".into()));
    for word in ["z0", "TRX", "b", "12345", "btc!", "abcdefghijk"] {
        assert_eq!(query::coin_code(word), None, "{word}");
    }
}
