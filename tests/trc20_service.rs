//! Paid cloning over TRC-20, end to end (A3 part 1): the service as the buyer
//! and the scheduler use it. tests/trc20.rs checks the parts with a chain API
//! that does not answer; here the process-wide configuration points at a
//! stand-in TronGrid, so the scheduled round (`trc20::poll`) and the buyer's
//! "I paid, check" button read a ledger the tests write payments into.
use anyhow::Result;
use async_trait::async_trait;
use axum::http::{HeaderMap, StatusCode, Uri};
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    db::Database,
    model::{Effect, Update},
    payments::{self, trc20},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

const AT: i64 = 1_800_000_000;
const OWNER: i64 = 1;
const BUYER: i64 = 42;
const OTHER_BUYER: i64 = 43;
const ADDRESS: &str = "TQn9Y2khEsLJW1ChVWFMSMeRDow5KcbLSE";
/// Another valid address: someone else's wallet, or a token that is not USDT.
const OTHER: &str = "TJCx4A1XzNvy32sqbmi86xcURjRi1Etver";
const API_KEY: &str = "test-key";
const CENT: i64 = 10_000;
const DAY: i64 = 86_400;

/// What the bot asked the chain API.
#[derive(Clone, Debug)]
struct Asked {
    path: String,
    query: HashMap<String, String>,
    key: Option<String>,
}
/// The stand-in TronGrid. It answers every lookup with its whole ledger,
/// filtering nothing, so whatever must not count as a payment is refused by
/// the bot itself; `down` makes it answer 503.
#[derive(Default)]
struct Chain {
    ledger: Mutex<Vec<Value>>,
    asked: Mutex<Vec<Asked>>,
    down: AtomicBool,
}
impl Chain {
    fn put(&self, entry: Value) {
        self.ledger.lock().unwrap().push(entry);
    }
    /// A confirmed USDT transfer of `value` to the receiving address.
    fn pay(&self, id: &str, value: i64, at: i64) {
        self.put(entry(id, value, at));
    }
    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }
    fn down(&self, down: bool) {
        self.down.store(down, Ordering::SeqCst);
    }
}
/// Receipts are keyed by transaction id across tenants, and the Postgres test
/// database persists between runs, so fake transaction ids carry a per-run prefix.
fn tx(id: &str) -> String {
    static RUN: OnceLock<String> = OnceLock::new();
    format!(
        "{}-{id}",
        RUN.get_or_init(|| uuid::Uuid::new_v4().simple().to_string())
    )
}
fn entry(id: &str, value: i64, at: i64) -> Value {
    json!({"transaction_id":tx(id),"from":"TBuyerWallet","to":ADDRESS,"type":"Transfer",
        "value":value.to_string(),"block_timestamp":at * 1000,
        "token_info":{"address":trc20::USDT_CONTRACT}})
}
/// The stand-in chain API, served from its own thread for the whole test
/// binary (each test has its own runtime), and the process-wide configuration
/// pointing at it.
fn chain() -> &'static Arc<Chain> {
    static CHAIN: OnceLock<Arc<Chain>> = OnceLock::new();
    CHAIN.get_or_init(|| {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let chain = Arc::new(Chain::default());
        let served = chain.clone();
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async move {
                    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                    let router =
                        axum::Router::new().fallback(move |uri: Uri, headers: HeaderMap| {
                            let chain = served.clone();
                            async move {
                                chain.asked.lock().unwrap().push(Asked {
                                    path: uri.path().to_owned(),
                                    query: url::form_urlencoded::parse(
                                        uri.query().unwrap_or_default().as_bytes(),
                                    )
                                    .into_owned()
                                    .collect(),
                                    key: headers
                                        .get("TRON-PRO-API-KEY")
                                        .and_then(|v| v.to_str().ok())
                                        .map(str::to_owned),
                                });
                                if chain.down.load(Ordering::SeqCst) {
                                    return (
                                        StatusCode::SERVICE_UNAVAILABLE,
                                        axum::Json(json!({})),
                                    );
                                }
                                let data = chain.ledger.lock().unwrap().clone();
                                (StatusCode::OK, axum::Json(json!({ "data": data })))
                            }
                        });
                    axum::serve(listener, router).await.unwrap();
                })
        });
        let config = trc20::Config::parse(
            ADDRESS,
            None,
            Some(&base),
            Some(API_KEY),
            "1=10,3=27.5,6=50,12=90",
            "1",
        )
        .unwrap();
        assert!(trc20::set_global(Some(config)), "configuration already set");
        chain
    })
}

struct Api;
#[async_trait]
impl BotApi for Api {
    async fn call(&self, _: &str, _: Value) -> Result<Value, ApiError> {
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
/// One test at a time: they share the chain, and a payment written for one
/// must not be read by another. The ledger starts empty and the chain up.
async fn setup() -> Result<(Engine, &'static Chain, tokio::sync::MutexGuard<'static, ()>)> {
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let guard = ONE.lock().await;
    let chain = chain();
    chain.ledger.lock().unwrap().clear();
    chain.asked.lock().unwrap().clear();
    chain.down(false);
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
        ai: Arc::default(),
    };
    let config = trc20::current(&e.db, &e.tenant).await?.unwrap();
    trc20::sync_products(&e.db, &e.tenant, &config).await?;
    // The buyers have talked to the bot and read Traditional Chinese.
    for (id, user) in [(9001, BUYER), (9002, OTHER_BUYER), (9003, OWNER)] {
        e.handle(&typed(id, user, "/start"), AT).await?;
        e.db.set_preferences(&e.tenant, user, "zh-TW", "Asia/Taipei")
            .await?;
    }
    Ok((e, chain, guard))
}
fn typed(id: i64, from: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":from,"first_name":"B"},"text":text}})).unwrap()
}
fn callback(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb{id}"),"from":{"id":from,"first_name":"B"},"data":data,"message":{"message_id":11,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":99,"is_bot":true},"text":"menu"}}})).unwrap()
}
/// Everything the effects say, captions included.
fn said(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter_map(|x| x.body["text"].as_str().or(x.body["caption"].as_str()))
        .collect::<Vec<_>>()
        .join("\n")
}
/// The buttons of the effects.
fn buttons(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|x| x.body["reply_markup"]["inline_keyboard"].as_array())
        .flatten()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|b| b["callback_data"].as_str().map(str::to_owned))
        .collect()
}
async fn state(e: &Engine, order: &str) -> Result<String> {
    Ok(payments::get(&e.db, &e.tenant, order).await?.1)
}
async fn count(e: &Engine, table: &str, order: &str) -> Result<i64> {
    Ok(sqlx::query_scalar(
        &e.db
            .sql(&format!("SELECT COUNT(*) FROM {table} WHERE order_id=?")),
    )
    .bind(order)
    .fetch_one(&e.db.pool)
    .await?)
}
/// The queued "payment confirmed" notices of this bot.
async fn confirmations(e: &Engine) -> Result<Vec<Value>> {
    let rows: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM jobs WHERE tenant=? AND id LIKE '%payment-confirmed:%'"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(rows
        .iter()
        .map(|b| serde_json::from_str(b).unwrap())
        .collect())
}
/// Buy `months` through the menu button; the order made and what was sent.
async fn buy(
    e: &Engine,
    id: i64,
    buyer: i64,
    months: u32,
    at: i64,
) -> Result<(payments::Order, Vec<Effect>)> {
    let before: Vec<String> = trc20::pending(&e.db, &e.tenant)
        .await?
        .into_iter()
        .map(|o| o.id)
        .collect();
    let effects = e
        .handle(&callback(id, buyer, &format!("clonebuy:{months}")), at)
        .await?;
    let order = trc20::pending(&e.db, &e.tenant)
        .await?
        .into_iter()
        .find(|o| !before.contains(&o.id))
        .expect("a new order");
    Ok((order, effects))
}

/// The whole service: the buyer picks a duration on the menu, gets the
/// address and an exact amount, pays on the chain; the scheduled round sees
/// the confirmed transfer, opens the clone and tells the buyer. The menu then
/// shows the end date, the buyer is reminded three days ahead, and a renewal,
/// confirmed with "I paid, check", adds to the end date.
#[tokio::test]
async fn a_buyer_pays_on_chain_and_the_clone_is_opened_then_renewed() -> Result<()> {
    let (e, chain, _one) = setup().await?;
    let menu = e.handle(&callback(1, BUYER, "clone"), AT).await?;
    assert!(said(&menu).contains("選擇時長"), "{}", said(&menu));
    for months in [1, 3, 6, 12] {
        assert!(buttons(&menu).contains(&format!("clonebuy:{months}")));
    }

    // Three months: the list price and the order's own cents, to the address.
    let (order, sent) = buy(&e, 2, BUYER, 3, AT).await?;
    let amount = order.product.amount_minor;
    assert!((27_510_000..=28_490_000).contains(&amount), "{amount}");
    assert_eq!(amount % CENT, 0);
    assert_eq!(order.pay_to, ADDRESS);
    assert_eq!(order.expires_at, AT + trc20::ORDER_SECONDS);
    let photo = sent.iter().find(|x| x.method == "sendPhoto").unwrap();
    assert_eq!(photo.body["chat_id"], BUYER);
    let caption = said(&sent);
    for part in [
        ADDRESS.to_owned(),
        format!("恰好 {} USDT", trc20::format_usdt(amount)),
        order.id.clone(),
    ] {
        assert!(caption.contains(&part), "{part}: {caption}");
    }
    assert_eq!(
        buttons(&sent),
        [
            format!("paycheck:{}", order.id),
            format!("paycancel:{}", order.id)
        ]
    );

    // A round before the payment: nothing opens. The lookup is for confirmed
    // USDT transfers to the receiving address since the order was made.
    assert_eq!(trc20::poll(&e.db, &e.tenant, AT + 30).await?, 0);
    assert_eq!(state(&e, &order.id).await?, "created");
    let asked = chain.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(
        asked[0].path,
        format!("/v1/accounts/{ADDRESS}/transactions/trc20")
    );
    for (name, value) in [
        ("only_to", "true".to_owned()),
        ("only_confirmed", "true".to_owned()),
        ("contract_address", trc20::USDT_CONTRACT.to_owned()),
        ("min_timestamp", (AT * 1000).to_string()),
    ] {
        assert_eq!(asked[0].query.get(name), Some(&value), "{name}");
    }
    assert_eq!(asked[0].key.as_deref(), Some(API_KEY));

    // Paid: the next round opens three months from when it was confirmed.
    chain.pay("buy", amount, AT + 120);
    let confirmed = AT + 150;
    assert_eq!(trc20::poll(&e.db, &e.tenant, confirmed).await?, 1);
    assert_eq!(state(&e, &order.id).await?, "fulfilled");
    let until = confirmed + 90 * DAY;
    assert_eq!(
        trc20::entitlement(&e.db, &e.tenant, BUYER, confirmed).await?,
        Some(until)
    );
    let told = confirmations(&e).await?;
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["body"]["chat_id"], BUYER);
    let text = told[0]["body"]["text"].as_str().unwrap();
    assert!(
        text.contains("付款已確認") && text.contains("克隆 3") && text.contains(&order.id),
        "{text}"
    );
    // Later rounds add nothing.
    assert_eq!(trc20::poll(&e.db, &e.tenant, confirmed + 30).await?, 0);
    assert_eq!(
        trc20::entitlement(&e.db, &e.tenant, BUYER, confirmed + 30).await?,
        Some(until)
    );
    assert_eq!(count(&e, "receipts", &order.id).await?, 1);

    // The menu shows the end date and still sells, for renewals.
    let menu = e
        .handle(&callback(3, BUYER, "clone"), confirmed + 60)
        .await?;
    let date = chrono::DateTime::from_timestamp(until, 0)
        .unwrap()
        .format("%Y-%m-%d")
        .to_string();
    assert!(
        said(&menu).contains(&format!("已開通，有效至 {date}")),
        "{}",
        said(&menu)
    );
    assert!(buttons(&menu).contains(&"clonebuy:1".to_owned()));

    // Reminded within three days of the end; the renewal runs from the end
    // date, not from the day it is paid.
    assert_eq!(
        trc20::remind_expiring(&e.db, &e.tenant, until - 4 * DAY).await?,
        0
    );
    let renewing = until - 2 * DAY;
    assert_eq!(trc20::remind_expiring(&e.db, &e.tenant, renewing).await?, 1);
    let (renewal, _) = buy(&e, 4, BUYER, 1, renewing).await?;
    assert_ne!(renewal.id, order.id);
    chain.pay("renew", renewal.product.amount_minor, renewing + 60);
    let reply = e
        .handle(
            &callback(5, BUYER, &format!("paycheck:{}", renewal.id)),
            renewing + 90,
        )
        .await?;
    assert!(said(&reply).contains("已到帳並開通"), "{}", said(&reply));
    assert_eq!(state(&e, &renewal.id).await?, "fulfilled");
    assert_eq!(
        trc20::entitlement(&e.db, &e.tenant, BUYER, renewing + 90).await?,
        Some(until + 30 * DAY)
    );
    assert_eq!(confirmations(&e).await?.len(), 2);
    Ok(())
}

/// Only the order's exact amount, in USDT, to the address the order showed,
/// between the order being made and the end of its grace, is a payment.
/// Everything near it opens nothing.
#[tokio::test]
async fn only_the_exact_amount_in_usdt_to_the_address_in_time_counts() -> Result<()> {
    let (e, chain, _one) = setup().await?;
    let (order, _) = buy(&e, 1, BUYER, 1, AT).await?;
    let amount = order.product.amount_minor;
    let paid = AT + 60;
    // A cent short, a cent over, and the list price without the cents.
    chain.pay("short", amount - CENT, paid);
    chain.pay("over", amount + CENT, paid);
    chain.pay("list", 10_000_000, paid);
    // The exact amount in another token, as an allowance (no money moves),
    // and to someone else's address.
    let mut token = entry("token", amount, paid);
    token["token_info"]["address"] = json!(OTHER);
    chain.put(token);
    let mut allowance = entry("allowance", amount, paid);
    allowance["type"] = json!("Approval");
    chain.put(allowance);
    let mut elsewhere = entry("elsewhere", amount, paid);
    elsewhere["to"] = json!(OTHER);
    chain.put(elsewhere);
    // The exact amount before the order existed, and after its grace.
    chain.pay("early", amount, AT - 60);
    chain.pay(
        "late",
        amount,
        order.expires_at + trc20::LATE_GRACE_SECONDS + 1,
    );

    assert_eq!(trc20::poll(&e.db, &e.tenant, AT + 120).await?, 0);
    assert_eq!(state(&e, &order.id).await?, "created");
    assert_eq!(count(&e, "receipts", &order.id).await?, 0);
    assert!(
        trc20::entitlement(&e.db, &e.tenant, BUYER, AT + 120)
            .await?
            .is_none()
    );
    let reply = e
        .handle(
            &callback(2, BUYER, &format!("paycheck:{}", order.id)),
            AT + 130,
        )
        .await?;
    assert!(said(&reply).contains("尚未查到到帳"), "{}", said(&reply));
    assert_eq!(state(&e, &order.id).await?, "created");
    assert!(confirmations(&e).await?.is_empty());

    // The real payment, among all of those, is found and is the receipt.
    chain.pay("real", amount, AT + 200);
    assert_eq!(trc20::poll(&e.db, &e.tenant, AT + 230).await?, 1);
    assert_eq!(state(&e, &order.id).await?, "fulfilled");
    let receipt: String =
        sqlx::query_scalar(&e.db.sql("SELECT receipt_id FROM receipts WHERE order_id=?"))
            .bind(&order.id)
            .fetch_one(&e.db.pool)
            .await?;
    assert_eq!(receipt, tx("real"));
    Ok(())
}

/// A buyer who sends the amount twice gets one term, and nobody else's order
/// is opened by those transfers.
#[tokio::test]
async fn a_double_payment_opens_one_term_and_no_one_elses_order() -> Result<()> {
    let (e, chain, _one) = setup().await?;
    let (order, _) = buy(&e, 1, BUYER, 1, AT).await?;
    let amount = order.product.amount_minor;
    chain.pay("twice-a", amount, AT + 60);
    chain.pay("twice-b", amount, AT + 90);
    assert_eq!(trc20::poll(&e.db, &e.tenant, AT + 120).await?, 1);
    let until = AT + 120 + 30 * DAY;
    assert_eq!(
        trc20::entitlement(&e.db, &e.tenant, BUYER, AT + 120).await?,
        Some(until)
    );
    // Another buyer orders the same duration while both transfers are still
    // listed: other cents, so neither transfer is theirs.
    let (other, _) = buy(&e, 2, OTHER_BUYER, 1, AT + 150).await?;
    assert_ne!(other.product.amount_minor, amount);
    assert_eq!(trc20::poll(&e.db, &e.tenant, AT + 180).await?, 0);
    assert_eq!(state(&e, &other.id).await?, "created");
    assert!(
        trc20::entitlement(&e.db, &e.tenant, OTHER_BUYER, AT + 180)
            .await?
            .is_none()
    );
    // Still one receipt, one grant, one notice and the same end date.
    assert_eq!(count(&e, "receipts", &order.id).await?, 1);
    assert_eq!(count(&e, "grants", &order.id).await?, 1);
    assert_eq!(confirmations(&e).await?.len(), 1);
    assert_eq!(
        trc20::entitlement(&e.db, &e.tenant, BUYER, AT + 180).await?,
        Some(until)
    );
    Ok(())
}

/// The chain API down across an order's deadline: rounds fail and expire
/// nothing, the buyer's check says the lookup failed (not "unpaid"); once it
/// answers again, the payment made in time opens the clone and only the
/// order that stayed unpaid expires.
#[tokio::test]
async fn a_payment_made_while_the_chain_api_was_down_is_credited_after() -> Result<()> {
    let (e, chain, _one) = setup().await?;
    let (paid, _) = buy(&e, 1, BUYER, 1, AT).await?;
    let (unpaid, _) = buy(&e, 2, OTHER_BUYER, 1, AT).await?;
    chain.pay("down", paid.product.amount_minor, AT + 300);
    chain.down(true);
    assert!(trc20::poll(&e.db, &e.tenant, AT + 400).await.is_err());
    let reply = e
        .handle(
            &callback(3, BUYER, &format!("paycheck:{}", paid.id)),
            AT + 500,
        )
        .await?;
    assert!(said(&reply).contains("暫時查不到"), "{}", said(&reply));
    let later = trc20::watch_until(&paid) + 300;
    assert!(trc20::poll(&e.db, &e.tenant, later).await.is_err());
    for order in [&paid, &unpaid] {
        assert_eq!(state(&e, &order.id).await?, "created");
    }

    chain.down(false);
    assert_eq!(trc20::poll(&e.db, &e.tenant, later + 60).await?, 1);
    assert_eq!(state(&e, &paid.id).await?, "fulfilled");
    assert_eq!(
        trc20::entitlement(&e.db, &e.tenant, BUYER, later + 60).await?,
        Some(later + 60 + 30 * DAY)
    );
    assert_eq!(state(&e, &unpaid.id).await?, "expired");
    let reply = e
        .handle(
            &callback(4, OTHER_BUYER, &format!("paycheck:{}", unpaid.id)),
            later + 90,
        )
        .await?;
    assert!(said(&reply).contains("已過期"), "{}", said(&reply));
    // They can start again.
    let menu = e
        .handle(&callback(5, OTHER_BUYER, "clone"), later + 120)
        .await?;
    assert!(buttons(&menu).contains(&"clonebuy:1".to_owned()));
    Ok(())
}

/// Settings that are not valid close the service: nothing is sold, no order
/// is made, the chain is not read, and an order already made is left as it
/// is. Valid again, the order's payment made in time still opens the clone.
#[tokio::test]
async fn settings_that_are_not_valid_close_the_service_and_lose_no_order() -> Result<()> {
    let (e, chain, _one) = setup().await?;
    let (order, _) = buy(&e, 1, BUYER, 1, AT).await?;
    chain.pay("kept", order.product.amount_minor, AT + 100);
    let place = trc20::settings_scope(&e.tenant);
    let broken = trc20::Settings {
        // One wrong letter: the checksum fails.
        address: "TQn9Y2khEsLJW1ChVWFMSMeRDow5KcbLSF".into(),
        prices: String::new(),
    };
    e.db.put_settings(&place, trc20::SETTINGS, &broken).await?;
    assert!(trc20::current(&e.db, &e.tenant).await?.is_none());

    let menu = e
        .handle(&callback(2, OTHER_BUYER, "clone"), AT + 110)
        .await?;
    assert!(said(&menu).contains("暫未開放"), "{}", said(&menu));
    assert!(!buttons(&menu).iter().any(|b| b.starts_with("clonebuy:")));
    let refused = e
        .handle(&callback(3, OTHER_BUYER, "clonebuy:1"), AT + 110)
        .await;
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.to_string().contains("付費克隆尚未設定")),
        "{refused:?}"
    );
    let later = trc20::watch_until(&order) + 300;
    assert_eq!(trc20::poll(&e.db, &e.tenant, later).await?, 0);
    assert!(chain.asked().is_empty(), "{:?}", chain.asked());
    assert_eq!(state(&e, &order.id).await?, "created");
    assert_eq!(trc20::pending(&e.db, &e.tenant).await?.len(), 1);

    e.db.put_settings(&place, trc20::SETTINGS, &trc20::Settings::default())
        .await?;
    let menu = e.handle(&callback(4, OTHER_BUYER, "clone"), later).await?;
    assert!(buttons(&menu).contains(&"clonebuy:1".to_owned()));
    assert_eq!(trc20::poll(&e.db, &e.tenant, later + 60).await?, 1);
    assert_eq!(state(&e, &order.id).await?, "fulfilled");
    Ok(())
}
