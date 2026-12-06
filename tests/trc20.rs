//! Paid cloning over TRC-20 (A3 part 1): configuration, buyer orders with unique
//! cent suffixes, transfer matching, settlement, and the private clone menu.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    db::Database,
    model::Update,
    payments::{self, trc20},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const AT: i64 = 1_800_000_000;
const OWNER: i64 = 1;
const BUYER: i64 = 42;
const ADDRESS: &str = "TQn9Y2khEsLJW1ChVWFMSMeRDow5KcbLSE";

fn config() -> trc20::Config {
    trc20::Config::parse(
        ADDRESS,
        None,
        Some("http://127.0.0.1:9"),
        None,
        "1=10,3=27.5,6=50,12=90",
        "1",
    )
    .unwrap()
}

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
async fn setup() -> Result<(Engine, Arc<Api>)> {
    let _ = trc20::set_global(Some(config()));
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
    trc20::sync_products(&e.db, &e.tenant, &config()).await?;
    Ok((e, api))
}
fn callback(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb{id}"),"from":{"id":from,"first_name":"B"},"data":data,"message":{"message_id":11,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":99,"is_bot":true},"text":"menu"}}})).unwrap()
}
/// Receipts are keyed by transaction id across tenants, and the Postgres test
/// database persists between runs, so fake transaction ids carry a per-run prefix.
fn tx(id: &str) -> String {
    static RUN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    format!(
        "{}-{id}",
        RUN.get_or_init(|| uuid::Uuid::new_v4().simple().to_string())
    )
}
fn transfer(id: &str, value: i64, at: i64) -> trc20::Transfer {
    trc20::Transfer {
        id: tx(id),
        from: "TSender".into(),
        to: ADDRESS.into(),
        contract: trc20::USDT_CONTRACT.into(),
        value,
        at_ms: at * 1000,
    }
}

#[test]
fn configuration_is_validated_strictly() {
    let c = config();
    assert_eq!(
        c.prices,
        vec![
            (1, 10_000_000),
            (3, 27_500_000),
            (6, 50_000_000),
            (12, 90_000_000)
        ]
    );
    assert_eq!(c.contract, trc20::USDT_CONTRACT);
    assert!(c.is_owner(1) && !c.is_owner(2));
    assert!(trc20::Config::parse("not-an-address", None, None, None, "1=10", "").is_err());
    assert!(trc20::Config::parse(ADDRESS, None, None, None, "", "").is_err());
    assert!(trc20::Config::parse(ADDRESS, None, None, None, "1=10.001", "").is_err());
    assert!(trc20::Config::parse(ADDRESS, None, None, None, "1=10,1=12", "").is_err());
    assert!(trc20::Config::parse(ADDRESS, None, None, None, "1=10", "abc").is_err());
    assert_eq!(trc20::format_usdt(27_500_000), "27.50");
    assert_eq!(trc20::months_of("clone-12m"), Some(12));
    let payload = json!({"data":[{"transaction_id":"tx1","from":"TSender","to":ADDRESS,"value":"10230000","block_timestamp":1_800_000_100_000i64,"token_info":{"address":trc20::USDT_CONTRACT}},{"bogus":1}]});
    let parsed = trc20::parse_transfers(&payload);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].value, 10_230_000);
    // An allowance granted to the address (TronGrid's `Approval`, spender as
    // `to`) moves no money: never a payment.
    let payload = json!({"data":[
        {"transaction_id":"tx2","from":"TSender","to":ADDRESS,"type":"Approval","value":"10230000","block_timestamp":1_800_000_100_000i64,"token_info":{"address":trc20::USDT_CONTRACT}},
        {"transaction_id":"tx3","from":"TSender","to":ADDRESS,"type":"Transfer","value":"10230000","block_timestamp":1_800_000_100_000i64,"token_info":{"address":trc20::USDT_CONTRACT}}
    ]});
    let parsed = trc20::parse_transfers(&payload);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].id, "tx3");
}

#[tokio::test]
async fn orders_get_unique_cents_and_settle_on_exact_confirmed_transfers() -> Result<()> {
    let (e, _) = setup().await?;
    let first = trc20::create_order(&e.db, &e.tenant, BUYER, 1, "req-1", AT).await?;
    let second = trc20::create_order(&e.db, &e.tenant, 43, 1, "req-2", AT).await?;
    for order in [&first, &second] {
        let cents = (order.product.amount_minor - 10_000_000) / 10_000;
        assert!((1..=99).contains(&cents), "{}", order.product.amount_minor);
        assert_eq!(order.expires_at, AT + trc20::ORDER_SECONDS);
    }
    assert_ne!(first.product.amount_minor, second.product.amount_minor);
    // Re-issuing the same request returns the same adjusted order.
    let again = trc20::create_order(&e.db, &e.tenant, BUYER, 1, "req-1", AT + 5).await?;
    assert_eq!(again.id, first.id);
    assert_eq!(again.product.amount_minor, first.product.amount_minor);
    // Wrong amount, too early, too late: no match. Exact and in window: receipt.
    let amount = first.product.amount_minor;
    assert!(trc20::match_order(&first, &[transfer("a", amount + 10_000, AT + 10)]).is_none());
    assert!(trc20::match_order(&first, &[transfer("b", amount, AT - 10)]).is_none());
    assert!(
        trc20::match_order(
            &first,
            &[transfer(
                "c",
                amount,
                first.expires_at + trc20::LATE_GRACE_SECONDS + 1
            )]
        )
        .is_none()
    );
    let receipt = trc20::match_order(&first, &[transfer("d", amount, AT + 60)]).unwrap();
    assert_eq!(receipt.id, tx("d"));
    // Settle both; the second buyer's transfer pays only the second order.
    let transfers = vec![
        transfer("d", amount, AT + 60),
        transfer("e", second.product.amount_minor, AT + 61),
    ];
    let pending = trc20::pending(&e.db, &e.tenant).await?;
    assert_eq!(pending.len(), 2);
    assert_eq!(
        trc20::settle(&e.db, &e.tenant, &pending, &transfers, AT + 62).await?,
        2
    );
    assert!(
        trc20::entitlement(&e.db, &e.tenant, BUYER, AT + 100)
            .await?
            .is_some()
    );
    assert_eq!(
        trc20::entitlement(&e.db, &e.tenant, BUYER, AT + 100).await?,
        Some(AT + 62 + 30 * 86400)
    );
    assert!(
        trc20::entitlement(&e.db, &e.tenant, 43, AT + 31 * 86400)
            .await?
            .is_none()
    );
    // A repeated settlement of the same transfer grants nothing more.
    assert_eq!(
        trc20::settle(&e.db, &e.tenant, &pending, &transfers, AT + 63).await?,
        0
    );
    assert!(trc20::pending(&e.db, &e.tenant).await?.is_empty());
    let (_, state) = payments::get(&e.db, &e.tenant, &first.id).await?;
    assert_eq!(state, "fulfilled");
    Ok(())
}

#[tokio::test]
async fn clone_menu_sells_durations_shows_qr_and_answers_checks() -> Result<()> {
    let (e, _) = setup().await?;
    // Owner: free, no purchase buttons.
    let panel = e.handle(&callback(1, OWNER, "clone"), AT).await?;
    let text = panel[0].body.to_string();
    assert!(
        text.contains("業主") || text.contains("业主") || text.contains("Owner"),
        "{text}"
    );
    assert!(!text.contains("clonebuy:"));
    assert!(
        e.handle(&callback(2, OWNER, "clonebuy:1"), AT)
            .await
            .is_err()
    );
    // Buyer: four durations offered.
    let panel = e.handle(&callback(3, BUYER, "clone"), AT).await?;
    let text = panel[0].body.to_string();
    for m in [1, 3, 6, 12] {
        assert!(text.contains(&format!("clonebuy:{m}")), "{text}");
    }
    assert!(text.contains("27.50"));
    // Buying sends the QR with the exact amount and the address.
    let effects = e.handle(&callback(4, BUYER, "clonebuy:3"), AT).await?;
    let photo = effects.iter().find(|x| x.method == "sendPhoto").unwrap();
    assert_eq!(photo.body["chat_id"], BUYER);
    let caption = photo.body["caption"].as_str().unwrap();
    assert!(caption.contains(ADDRESS));
    // The exact amount is the list price plus the order's cent suffix.
    let live = trc20::pending(&e.db, &e.tenant).await?;
    assert_eq!(live.len(), 1);
    let expected = trc20::format_usdt(live[0].product.amount_minor);
    assert!(
        caption.contains(&format!("恰好 {expected} USDT")),
        "{caption}"
    );
    assert!((27_510_000..=28_490_000).contains(&live[0].product.amount_minor));
    assert!(photo.body["_upload"]["base64"].as_str().unwrap().len() > 500);
    let order_id = caption
        .split("<code>")
        .nth(2)
        .unwrap()
        .split("</code>")
        .next()
        .unwrap()
        .to_owned();
    let data = photo.body["reply_markup"]["inline_keyboard"][0][0]["callback_data"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(data, format!("paycheck:{order_id}"));
    assert!(
        e.handle(&callback(5, BUYER, "clonebuy:2"), AT)
            .await
            .is_err()
    );
    // Check before payment (chain unreachable in tests): the failed lookup is
    // said as such, not taken for "not paid yet"; the order stands.
    let reply = e
        .handle(&callback(6, BUYER, &format!("paycheck:{order_id}")), AT + 1)
        .await?;
    let text = reply[0].body["text"].as_str().unwrap();
    assert!(
        text.contains("暫時查不到")
            || text.contains("暂时查不到")
            || text.contains("didn't answer"),
        "{text}"
    );
    assert_eq!(
        payments::get(&e.db, &e.tenant, &order_id).await?.1,
        "created"
    );
    // Someone else cannot touch the order; the buyer can cancel it.
    assert!(
        e.handle(&callback(7, 77, &format!("paycancel:{order_id}")), AT + 1)
            .await
            .is_err()
    );
    let reply = e
        .handle(
            &callback(8, BUYER, &format!("paycancel:{order_id}")),
            AT + 2,
        )
        .await?;
    assert!(
        reply[0].body["text"].as_str().unwrap().contains("取消")
            || reply[0].body["text"]
                .as_str()
                .unwrap()
                .contains("cancelled")
    );
    let (_, state) = payments::get(&e.db, &e.tenant, &order_id).await?;
    assert_eq!(state, "cancelled");
    // A settled order reports activation and the panel shows the expiry.
    let order = trc20::create_order(&e.db, &e.tenant, BUYER, 6, "req-x", AT + 10).await?;
    trc20::settle(
        &e.db,
        &e.tenant,
        std::slice::from_ref(&order),
        &[transfer("z", order.product.amount_minor, AT + 20)],
        AT + 30,
    )
    .await?;
    let reply = e
        .handle(
            &callback(9, BUYER, &format!("paycheck:{}", order.id)),
            AT + 40,
        )
        .await?;
    assert!(
        reply[0].body["text"].as_str().unwrap().contains("開通")
            || reply[0].body["text"]
                .as_str()
                .unwrap()
                .contains("activated")
    );
    let panel = e.handle(&callback(10, BUYER, "clone"), AT + 50).await?;
    assert!(
        panel[0].body["text"].as_str().unwrap().contains("有效至")
            || panel[0].body["text"]
                .as_str()
                .unwrap()
                .contains("Active until")
    );
    Ok(())
}

#[tokio::test]
async fn owners_of_ending_clones_are_reminded_once_three_days_ahead() -> Result<()> {
    let (e, _) = setup().await?;
    let grant = |buyer: i64, expires: i64| {
        let db = e.db.clone();
        let tenant = e.tenant.clone();
        async move {
            sqlx::query(&db.sql(
                "INSERT INTO entitlements (tenant,chat_id,feature,expires_at) VALUES (?,?,'clone',?)",
            ))
            .bind(tenant)
            .bind(buyer)
            .bind(expires)
            .execute(&db.pool)
            .await
        }
    };
    grant(BUYER, AT + 2 * 86_400).await?; // due
    grant(43, AT + 5 * 86_400).await?; // not yet
    grant(44, AT - 60).await?; // already ended
    // The buyer has talked to the bot (they bought it) and reads Simplified.
    let buyer: gouer::model::User =
        serde_json::from_value(json!({"id":BUYER,"is_bot":false,"first_name":"Buyer"}))?;
    e.db.save_user(&e.tenant, &buyer).await?;
    e.db.set_preferences(&e.tenant, BUYER, "zh-CN", "Asia/Shanghai")
        .await?;
    assert_eq!(trc20::remind_expiring(&e.db, &e.tenant, AT).await?, 1);
    let reminders = || async {
        let rows: Vec<String> =
            sqlx::query_scalar(&e.db.sql(
                "SELECT body FROM jobs WHERE tenant=? AND id LIKE 'clone-remind:%' ORDER BY id",
            ))
            .bind(&e.tenant)
            .fetch_all(&e.db.pool)
            .await?;
        anyhow::Ok(
            rows.iter()
                .map(|b| serde_json::from_str::<Value>(b).unwrap())
                .collect::<Vec<_>>(),
        )
    };
    let sent = reminders().await?;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["body"]["chat_id"], BUYER);
    let text = sent[0]["body"]["text"].as_str().unwrap();
    assert!(text.contains("到期") && text.contains("续费"), "{text}");
    assert_eq!(
        sent[0]["body"]["reply_markup"]["inline_keyboard"][0][0]["callback_data"],
        "clone"
    );
    // Running again sends nothing new; a renewal (new end date) reminds again.
    trc20::remind_expiring(&e.db, &e.tenant, AT + 3600).await?;
    assert_eq!(reminders().await?.len(), 1);
    sqlx::query(&e.db.sql(
        "UPDATE entitlements SET expires_at=? WHERE tenant=? AND chat_id=? AND feature='clone'",
    ))
    .bind(AT + 32 * 86_400)
    .bind(&e.tenant)
    .bind(BUYER)
    .execute(&e.db.pool)
    .await?;
    trc20::remind_expiring(&e.db, &e.tenant, AT + 30 * 86_400).await?;
    assert_eq!(reminders().await?.len(), 2);
    Ok(())
}

async fn state(e: &Engine, order: &str) -> Result<String> {
    Ok(payments::get(&e.db, &e.tenant, order).await?.1)
}
fn reply_text(effects: &[gouer::model::Effect]) -> String {
    effects[0].body["text"].as_str().unwrap().to_owned()
}

/// R15 (09-28): a clone lasts months × 30 days and a product at most 366
/// days, so 13 months or more used to stop the whole bot at startup. Now the
/// configuration is refused (paid cloning off) and the bot runs.
#[tokio::test]
async fn prices_beyond_twelve_months_disable_paid_cloning_instead_of_the_bot() -> Result<()> {
    let error = trc20::Config::parse(ADDRESS, None, None, None, "1=10,24=150", "").unwrap_err();
    assert!(error.to_string().contains("1 至 12"), "{error}");
    assert_eq!(
        gouer::bot::editor::error_text(&error, "zh-CN").as_deref(),
        Some("CLONE_PRICES_USDT 月数需在 1 至 12 之间。")
    );
    assert!(trc20::Config::parse(ADDRESS, None, None, None, "13=100", "").is_err());
    let twelve = trc20::Config::parse(ADDRESS, None, None, None, "1=10,12=90", "")?;
    let every: Vec<String> = (1..=12).map(|m| format!("{m}={}", m * 10)).collect();
    let every = trc20::Config::parse(ADDRESS, None, None, None, &every.join(","), "")?;
    for product in trc20::products(&every) {
        product.validate()?;
    }
    // The setup sold 1, 3, 6 and 12 months; a duration taken out is no longer sold.
    let (e, _) = setup().await?;
    trc20::sync_products(&e.db, &e.tenant, &twelve).await?;
    let offered: Vec<String> = payments::products(&e.db, &e.tenant)
        .await?
        .into_iter()
        .map(|p| p.id)
        .collect();
    assert_eq!(offered, vec!["clone-12m", "clone-1m"]);
    assert!(
        trc20::create_order(&e.db, &e.tenant, BUYER, 6, "six", AT)
            .await
            .is_err()
    );
    trc20::sync_products(&e.db, &e.tenant, &every).await?;
    assert_eq!(payments::products(&e.db, &e.tenant).await?.len(), 12);
    Ok(())
}

/// R12: the ten-minute grace after the deadline used to be refused when the
/// receipt was applied; a payment inside it now opens the order it pays.
#[tokio::test]
async fn a_late_payment_within_the_grace_is_credited_to_its_own_order() -> Result<()> {
    let (e, _) = setup().await?;
    let a = trc20::create_order(&e.db, &e.tenant, BUYER, 1, "late-a", AT).await?;
    let amount = a.product.amount_minor;
    let past = a.expires_at + trc20::LATE_GRACE_SECONDS + 1;
    assert!(trc20::match_order(&a, &[transfer("late-past", amount, past)]).is_none());
    let checked = a.expires_at + 400;
    let orders = trc20::pending(&e.db, &e.tenant).await?;
    assert_eq!(orders.len(), 1);
    let paid = [transfer("late", amount, a.expires_at + 300)];
    assert_eq!(
        trc20::settle(&e.db, &e.tenant, &orders, &paid, checked).await?,
        1
    );
    assert_eq!(state(&e, &a.id).await?, "fulfilled");
    assert_eq!(
        trc20::entitlement(&e.db, &e.tenant, BUYER, checked).await?,
        Some(checked + 30 * 86_400)
    );
    Ok(())
}

/// R12: a new order placed just after another expired does not get its cents,
/// so the late payment of the first opens the first buyer's clone only.
#[tokio::test]
async fn the_late_payer_is_credited_and_the_new_buyer_is_not() -> Result<()> {
    let (e, _) = setup().await?;
    let a = trc20::create_order(&e.db, &e.tenant, BUYER, 1, "payer-a", AT).await?;
    let b = trc20::create_order(&e.db, &e.tenant, 43, 1, "payer-b", a.expires_at + 60).await?;
    assert_ne!(a.product.amount_minor, b.product.amount_minor);
    let checked = a.expires_at + 400;
    let orders = trc20::pending(&e.db, &e.tenant).await?;
    assert_eq!(orders.len(), 2);
    let paid = [transfer(
        "payer",
        a.product.amount_minor,
        a.expires_at + 300,
    )];
    assert_eq!(
        trc20::settle(&e.db, &e.tenant, &orders, &paid, checked).await?,
        1
    );
    assert_eq!(state(&e, &a.id).await?, "fulfilled");
    assert_eq!(state(&e, &b.id).await?, "created");
    assert!(
        trc20::entitlement(&e.db, &e.tenant, BUYER, checked)
            .await?
            .is_some()
    );
    assert!(
        trc20::entitlement(&e.db, &e.tenant, 43, checked)
            .await?
            .is_none()
    );
    Ok(())
}

/// An order's cents stay its own, whatever became of it, until two hours
/// after its deadline.
#[tokio::test]
async fn cents_stay_reserved_until_the_hold_ends() -> Result<()> {
    let (e, _) = setup().await?;
    let a = trc20::create_order(&e.db, &e.tenant, BUYER, 1, "hold-a", AT).await?;
    // Cancelled or not, the order keeps its cents.
    assert!(trc20::cancel(&e.db, &e.tenant, BUYER, &a.id).await?);
    let late = a.expires_at + 60;
    let mut amounts = vec![a.product.amount_minor];
    for i in 0..98 {
        let order =
            trc20::create_order(&e.db, &e.tenant, 1000 + i, 1, &format!("hold-{i}"), late).await?;
        amounts.push(order.product.amount_minor);
    }
    amounts.sort_unstable();
    amounts.dedup();
    assert_eq!(amounts.len(), 99);
    let full = trc20::create_order(&e.db, &e.tenant, 2000, 1, "hold-full", late)
        .await
        .unwrap_err();
    assert!(
        full.to_string().contains("目前等待付款的訂單過多"),
        "{full}"
    );
    // The refused order is not left open at the bare list price.
    let open: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM orders WHERE tenant=? AND user_id=2000 AND state='created'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(open, 0);
    // Once the first order's hold is over, its cents are free again.
    let after = AT + trc20::ORDER_SECONDS + trc20::CENTS_HOLD_SECONDS + 1;
    let again = trc20::create_order(&e.db, &e.tenant, 2001, 1, "hold-again", after).await?;
    assert_eq!(again.product.amount_minor, a.product.amount_minor);
    Ok(())
}

/// A transfer that could pay two orders pays neither; a person sorts it out.
#[tokio::test]
async fn a_transfer_matching_two_orders_is_left_for_manual_check() -> Result<()> {
    let (e, _) = setup().await?;
    let a = trc20::create_order(&e.db, &e.tenant, BUYER, 1, "twin-a", AT).await?;
    let b = trc20::create_order(&e.db, &e.tenant, 43, 1, "twin-b", AT).await?;
    let mut twin = b.clone();
    twin.product.amount_minor = a.product.amount_minor;
    sqlx::query(&e.db.sql("UPDATE orders SET body=? WHERE tenant=? AND id=?"))
        .bind(serde_json::to_string(&twin)?)
        .bind(&e.tenant)
        .bind(&b.id)
        .execute(&e.db.pool)
        .await?;
    let orders = trc20::pending(&e.db, &e.tenant).await?;
    assert_eq!(orders.len(), 2);
    let paid = [transfer("twin", a.product.amount_minor, AT + 30)];
    assert_eq!(
        trc20::settle(&e.db, &e.tenant, &orders, &paid, AT + 60).await?,
        0
    );
    assert_eq!(state(&e, &a.id).await?, "created");
    assert_eq!(state(&e, &b.id).await?, "created");
    let receipts: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM receipts WHERE provider='trc20' AND receipt_id=?"),
    )
    .bind(tx("twin"))
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(receipts, 0);
    Ok(())
}

/// Unpaid orders are marked expired once no longer checked, and the buyer is
/// told so from the end of the grace.
#[tokio::test]
async fn expired_orders_are_marked_and_reported() -> Result<()> {
    let (e, _) = setup().await?;
    let a = trc20::create_order(&e.db, &e.tenant, BUYER, 1, "exp-a", AT).await?;
    let until = trc20::watch_until(&a);
    assert_eq!(
        until,
        a.expires_at + trc20::LATE_GRACE_SECONDS + trc20::CONFIRM_LAG_SECONDS
    );
    assert_eq!(trc20::expire_stale(&e.db, &e.tenant, until - 1).await?, 0);
    assert_eq!(trc20::pending(&e.db, &e.tenant).await?.len(), 1);
    assert_eq!(trc20::expire_stale(&e.db, &e.tenant, until).await?, 1);
    assert_eq!(state(&e, &a.id).await?, "expired");
    assert!(trc20::pending(&e.db, &e.tenant).await?.is_empty());
    let told = |text: &str| text.contains("已過期") || text.contains("已过期");
    let reply = e
        .handle(
            &callback(1, BUYER, &format!("paycheck:{}", a.id)),
            a.expires_at + trc20::LATE_GRACE_SECONDS + 1,
        )
        .await?;
    assert!(told(&reply_text(&reply)), "{}", reply_text(&reply));
    // Past the grace but not yet marked: still checked, already expired for
    // the buyer (the failed lookup of the tests does not say "still valid").
    let b = trc20::create_order(&e.db, &e.tenant, 43, 1, "exp-b", AT).await?;
    let grace = b.expires_at + trc20::LATE_GRACE_SECONDS;
    assert_eq!(trc20::shown_state(&b, "created", grace), "created");
    assert_eq!(trc20::shown_state(&b, "created", grace + 1), "expired");
    assert_eq!(trc20::shown_state(&b, "fulfilled", grace + 1), "fulfilled");
    let reply = e
        .handle(&callback(2, 43, &format!("paycheck:{}", b.id)), grace + 1)
        .await?;
    assert!(told(&reply_text(&reply)), "{}", reply_text(&reply));
    assert_eq!(state(&e, &b.id).await?, "created");
    Ok(())
}

#[tokio::test]
async fn one_buyer_holds_at_most_three_unpaid_orders() -> Result<()> {
    let (e, _) = setup().await?;
    let mut open = vec![];
    for i in 0..trc20::MAX_OPEN_ORDERS {
        open.push(trc20::create_order(&e.db, &e.tenant, BUYER, 1, &format!("many-{i}"), AT).await?);
    }
    let error = trc20::create_order(&e.db, &e.tenant, BUYER, 3, "many-4", AT)
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "你有太多未付款的訂單，請先付款或取消後再試。"
    );
    assert_eq!(
        gouer::bot::editor::error_text(&error, "zh-CN").as_deref(),
        Some("你有太多未付款的订单，请先付款或取消后再试。")
    );
    let cancelled: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM orders WHERE tenant=? AND user_id=? AND state='cancelled'"),
    )
    .bind(&e.tenant)
    .bind(BUYER)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(cancelled, 1);
    // Another buyer is not held back; cancelling one frees a place.
    trc20::create_order(&e.db, &e.tenant, 43, 1, "other", AT).await?;
    assert!(trc20::cancel(&e.db, &e.tenant, BUYER, &open[0].id).await?);
    trc20::create_order(&e.db, &e.tenant, BUYER, 1, "many-5", AT + 1).await?;
    // Through the menu, the buyer reads why.
    assert!(
        e.handle(&callback(3, BUYER, "clonebuy:1"), AT + 2)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn a_failed_chain_lookup_is_reported_on_check() -> Result<()> {
    let (e, _) = setup().await?;
    // The tests' chain API (127.0.0.1:9) does not answer.
    let order = trc20::create_order(&e.db, &e.tenant, BUYER, 1, "lookup", AT).await?;
    let reply = e
        .handle(
            &callback(1, BUYER, &format!("paycheck:{}", order.id)),
            AT + 1,
        )
        .await?;
    let text = reply_text(&reply);
    assert!(
        text.contains("暫時查不到")
            || text.contains("暂时查不到")
            || text.contains("didn't answer"),
        "{text}"
    );
    assert!(!text.contains("尚未"), "{text}");
    assert_eq!(state(&e, &order.id).await?, "created");
    Ok(())
}

/// What the code logs, at warning level and up, while the guard of
/// [`Logs::capture`] lives (the tests' runtime runs on this one thread).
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
    fn capture(&self) -> tracing::subscriber::DefaultGuard {
        tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_writer(self.clone())
                .with_ansi(false)
                .with_max_level(tracing::Level::WARN)
                .finish(),
        )
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

/// Review 09-28: a round that cannot read the chain expires nothing. The bot
/// down (or the chain API failing) across an order's deadline used to have
/// the first round after it mark the order expired unread, so a payment made
/// in time was never credited.
#[tokio::test]
async fn a_round_that_cannot_read_the_chain_expires_nothing() -> Result<()> {
    let (e, _) = setup().await?;
    let a = trc20::create_order(&e.db, &e.tenant, BUYER, 1, "down-a", AT).await?;
    let restart = trc20::watch_until(&a) + 300;
    // The tests' chain API (127.0.0.1:9) does not answer.
    assert!(trc20::poll(&e.db, &e.tenant, restart).await.is_err());
    assert_eq!(state(&e, &a.id).await?, "created");
    Ok(())
}

/// Review 09-28: a payment of the exact amount after the grace is not
/// credited, but it is logged for a person to handle (it used to vanish).
#[tokio::test]
async fn a_payment_after_the_grace_is_logged_for_a_person() -> Result<()> {
    let (e, _) = setup().await?;
    let a = trc20::create_order(&e.db, &e.tenant, BUYER, 1, "after-a", AT).await?;
    let logs = Logs::default();
    let _guard = logs.capture();
    let orders = trc20::pending(&e.db, &e.tenant).await?;
    let paid = [transfer(
        "after",
        a.product.amount_minor,
        a.expires_at + 700,
    )];
    assert_eq!(
        trc20::settle(&e.db, &e.tenant, &orders, &paid, a.expires_at + 800).await?,
        0
    );
    assert_eq!(state(&e, &a.id).await?, "created");
    let text = logs.text();
    assert!(text.contains("trc20 payment after grace"), "{text}");
    assert!(
        text.contains(&a.id) && text.contains(&tx("after")),
        "{text}"
    );
    Ok(())
}

/// Review 09-28: cancelling and ordering again does not free cents. Every
/// order keeps its cents for the hold, so one buyer holds at most
/// `MAX_HELD_ORDERS` of them; a loop of order and cancel used to take all 99.
#[tokio::test]
async fn cancelling_and_ordering_again_cannot_use_up_the_cents() -> Result<()> {
    let (e, _) = setup().await?;
    for i in 0..trc20::MAX_HELD_ORDERS {
        let order =
            trc20::create_order(&e.db, &e.tenant, BUYER, 1, &format!("loop-{i}"), AT + i).await?;
        assert!(trc20::cancel(&e.db, &e.tenant, BUYER, &order.id).await?);
    }
    let error = trc20::create_order(&e.db, &e.tenant, BUYER, 1, "loop-over", AT + 100)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "你近期建立的訂單太多，請稍後再試。");
    assert_eq!(
        gouer::bot::editor::error_text(&error, "zh-CN").as_deref(),
        Some("你近期建立的订单太多，请稍后再试。")
    );
    // Another buyer is not held back.
    trc20::create_order(&e.db, &e.tenant, 43, 1, "loop-other", AT + 101).await?;
    // Once the first order's hold is over, the buyer may order again.
    let after = AT + trc20::ORDER_SECONDS + trc20::CENTS_HOLD_SECONDS + 1;
    trc20::create_order(&e.db, &e.tenant, BUYER, 1, "loop-again", after).await?;
    Ok(())
}

/// A chain API that answers every lookup with `transfers`, and a
/// configuration pointing at it (the process-wide one points nowhere).
async fn chain(transfers: &[trc20::Transfer]) -> Result<trc20::Config> {
    let data: Vec<Value> = transfers
        .iter()
        .map(|t| {
            json!({"transaction_id":t.id,"from":t.from,"to":t.to,"value":t.value.to_string(),
                "block_timestamp":t.at_ms,"token_info":{"address":t.contract}})
        })
        .collect();
    let body = json!({ "data": data });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let router = axum::Router::new().fallback(move || {
        let body = body.clone();
        async move { axum::Json(body) }
    });
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    trc20::Config::parse(
        ADDRESS,
        None,
        Some(&base),
        None,
        "1=10,3=27.5,6=50,12=90",
        "1",
    )
}

/// Review 09-28: the bot down across an order's deadline. The first round
/// after it reads the chain for every unpaid order, however old, credits the
/// payment made in time and only then expires what stayed unpaid.
#[tokio::test]
async fn the_first_round_after_downtime_credits_a_payment_made_in_time() -> Result<()> {
    let (e, _) = setup().await?;
    let paid = trc20::create_order(&e.db, &e.tenant, BUYER, 1, "down-paid", AT).await?;
    let unpaid = trc20::create_order(&e.db, &e.tenant, 43, 1, "down-unpaid", AT).await?;
    let config = chain(&[transfer(
        "down",
        paid.product.amount_minor,
        paid.expires_at - 120,
    )])
    .await?;
    let restart = trc20::watch_until(&paid) + 300;
    assert_eq!(
        trc20::poll_with(&e.db, &e.tenant, &config, restart).await?,
        1
    );
    assert_eq!(state(&e, &paid.id).await?, "fulfilled");
    assert!(
        trc20::entitlement(&e.db, &e.tenant, BUYER, restart)
            .await?
            .is_some()
    );
    // Read and still unpaid past its watch: now it expires.
    assert_eq!(state(&e, &unpaid.id).await?, "expired");
    Ok(())
}

/// Review 09-28: "I paid, check" reads the chain for the order it is pressed
/// on, even one the rounds no longer watch or already marked expired.
#[tokio::test]
async fn a_check_reads_the_chain_for_an_old_or_expired_order() -> Result<()> {
    let (e, _) = setup().await?;
    let old = trc20::create_order(&e.db, &e.tenant, BUYER, 1, "check-old", AT).await?;
    let gone = trc20::create_order(&e.db, &e.tenant, 43, 3, "check-gone", AT).await?;
    let late = trc20::watch_until(&old) + 3600;
    assert_eq!(trc20::expire_stale(&e.db, &e.tenant, late).await?, 2);
    // Paid in time, but not seen when it was marked (a slow confirmation).
    let answering = chain(&[
        transfer("check-old", old.product.amount_minor, old.expires_at - 60),
        transfer(
            "check-gone",
            gone.product.amount_minor,
            gone.expires_at + 30,
        ),
    ])
    .await?;
    let (order, _) = payments::get(&e.db, &e.tenant, &old.id).await?;
    assert_eq!(
        trc20::check(&e.db, &e.tenant, &answering, &order, late).await?,
        "fulfilled"
    );
    assert_eq!(
        trc20::check(&e.db, &e.tenant, &answering, &gone, late).await?,
        "fulfilled"
    );
    assert!(
        trc20::entitlement(&e.db, &e.tenant, 43, late)
            .await?
            .is_some()
    );
    // A chain API that does not answer leaves the order as it was.
    let fresh = trc20::create_order(&e.db, &e.tenant, BUYER, 6, "check-fresh", late).await?;
    assert_eq!(
        trc20::check(&e.db, &e.tenant, &config(), &fresh, late + 1).await?,
        "lookup_failed"
    );
    assert_eq!(state(&e, &fresh.id).await?, "created");
    // Through the button, an expired order whose lookup fails stays expired.
    sqlx::query(
        &e.db
            .sql("UPDATE orders SET state='expired' WHERE tenant=? AND id=?"),
    )
    .bind(&e.tenant)
    .bind(&fresh.id)
    .execute(&e.db.pool)
    .await?;
    let reply = e
        .handle(
            &callback(1, BUYER, &format!("paycheck:{}", fresh.id)),
            late + 2,
        )
        .await?;
    assert!(
        reply_text(&reply).contains("已过期") || reply_text(&reply).contains("已過期"),
        "{}",
        reply_text(&reply)
    );
    Ok(())
}

/// A second receiving address, checksum and all (0x41 and twenty 0x5a).
const OTHER: &str = "TJCx4A1XzNvy32sqbmi86xcURjRi1Etver";
/// The owners of this test binary (GOUER_OWNER_USERS): /trc20 is theirs.
fn owners() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", "1,2") });
}
fn typed(id: i64, from: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":from,"first_name":"Owner"},"text":text}})).unwrap()
}
/// The page among the effects (the one with buttons): its text and buttons.
fn page(effects: &[gouer::model::Effect]) -> (String, Vec<String>) {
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
/// The page's button for `action` (`t20:<revision>:<action>…`).
fn action(effects: &[gouer::model::Effect], action: &str) -> String {
    page(effects)
        .1
        .into_iter()
        .find(|d| d.split(':').nth(2) == Some(action))
        .unwrap_or_else(|| panic!("no {action} button"))
}

/// 09-30 (the user): the owners set the receiving address and the prices on
/// /trc20, kept in the bot in place of app.env's and in force at once. A
/// typed address must pass its checksum and is shown back, kept only once
/// confirmed; every owner is told of each change; 改回主機設定 puts app.env's
/// back. Nobody else may, nor may anyone in a clone.
#[tokio::test]
async fn the_owners_set_the_address_and_prices_on_trc20() -> Result<()> {
    owners();
    let (e, _) = setup().await?;
    for (id, user) in [(1, OWNER), (2, BUYER)] {
        e.handle(&typed(id, user, "/start"), AT).await?;
        e.db.set_preferences(&e.tenant, user, "zh-TW", "Asia/Taipei")
            .await?;
    }
    let refused = e.handle(&typed(3, BUYER, "/trc20"), AT).await;
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.to_string().contains("只限業主")),
        "{refused:?}"
    );

    // app.env's (here the installed configuration) until the owners set theirs.
    let shown = e.handle(&typed(4, OWNER, "/trc20"), AT).await?;
    let (text, _) = page(&shown);
    for part in [
        "🟢 開放購買",
        ADDRESS,
        "主機設定 app.env",
        "1 個月 10.00 USDT、3 個月 27.50 USDT",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }

    // One wrong letter fails the checksum; a good address is shown back and
    // kept only once confirmed.
    let wrong = format!("{}F", &ADDRESS[..33]);
    assert!(!trc20::valid_address(&wrong) && trc20::valid_address(OTHER));
    e.handle(&callback(5, OWNER, &action(&shown, "addr")), AT)
        .await?;
    let refused = e.handle(&typed(6, OWNER, &wrong), AT).await;
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.to_string().contains("校驗碼")),
        "{refused:?}"
    );
    let check = e.handle(&typed(7, OWNER, OTHER), AT).await?;
    assert!(page(&check).0.contains(OTHER));
    assert_eq!(
        trc20::current(&e.db, &e.tenant).await?.unwrap().address,
        ADDRESS
    );
    let saved = e
        .handle(&callback(8, OWNER, &action(&check, "ok")), AT)
        .await?;
    let (text, _) = page(&saved);
    assert!(
        text.contains("收款地址已保存") && text.contains(&format!("{OTHER}</code> · 機器人設定")),
        "{text}"
    );
    assert_eq!(
        trc20::current(&e.db, &e.tenant).await?.unwrap().address,
        OTHER
    );
    // Every owner is told, the one who changed it too.
    let told: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM jobs WHERE tenant=? AND kind='telegram' AND id LIKE ?"),
    )
    .bind(&e.tenant)
    .bind(format!("{}:trc20note:%", e.tenant))
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told.iter().all(|b| b.contains(OTHER)), "{told:?}");

    // The prices: checked, kept in their tidy form, sold at once.
    let shown = e.handle(&typed(9, OWNER, "/trc20"), AT).await?;
    e.handle(&callback(10, OWNER, &action(&shown, "price")), AT)
        .await?;
    assert!(e.handle(&typed(11, OWNER, "13=100"), AT).await.is_err());
    let priced = e.handle(&typed(12, OWNER, "1=12, 6=60.5"), AT).await?;
    let (text, _) = page(&priced);
    assert!(
        text.contains("1 個月 12.00 USDT、6 個月 60.50 USDT · 機器人設定"),
        "{text}"
    );
    assert_eq!(
        trc20::settings(&e.db, &e.tenant).await?.0.prices,
        "1=12.00,6=60.50"
    );
    let (_, offered) = page(&e.handle(&callback(13, BUYER, "clone"), AT).await?);
    assert!(
        offered.contains(&"clonebuy:1".to_owned())
            && offered.contains(&"clonebuy:6".to_owned())
            && !offered.contains(&"clonebuy:3".to_owned()),
        "{offered:?}"
    );

    // 改回主機設定: app.env's address and prices again.
    let shown = e.handle(&typed(14, OWNER, "/trc20"), AT).await?;
    let confirm = e
        .handle(&callback(15, OWNER, &action(&shown, "reset")), AT)
        .await?;
    e.handle(&callback(16, OWNER, &action(&confirm, "resetyes")), AT)
        .await?;
    let config = trc20::current(&e.db, &e.tenant).await?.unwrap();
    assert_eq!((config.address.as_str(), config.prices.len()), (ADDRESS, 4));
    let mut audits: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT action FROM audit_log WHERE tenant=? AND action LIKE 'trc20_%'"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    audits.sort();
    assert_eq!(
        audits,
        ["trc20_address_set", "trc20_prices_set", "trc20_reset"]
    );

    // A clone sells no clones: not even its owners set this there.
    sqlx::query(&e.db.sql(
        "INSERT INTO child_bots (id,owner_id,token_ciphertext,database_ciphertext,state,created_at) VALUES (?,?,?,?,?,?)",
    ))
    .bind(&e.tenant)
    .bind(BUYER)
    .bind("sealed")
    .bind("")
    .bind("active")
    .bind(AT)
    .execute(&e.db.pool)
    .await?;
    let refused = e.handle(&typed(17, OWNER, "/trc20"), AT).await;
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.to_string().contains("克隆機器人不能設定付費克隆")),
        "{refused:?}"
    );
    Ok(())
}

/// 09-30: an order keeps the address it showed. After the owners change the
/// address, an order made before is still read on its own address and a new
/// one on the new address; a transfer to one address never pays an order of
/// the other.
#[tokio::test]
async fn an_order_is_read_on_the_address_it_showed() -> Result<()> {
    let (e, _) = setup().await?;
    let before = trc20::create_order(&e.db, &e.tenant, BUYER, 1, "addr-before", AT).await?;
    assert_eq!(before.pay_to, ADDRESS);
    e.db.put_settings(
        &trc20::settings_scope(&e.tenant),
        trc20::SETTINGS,
        &trc20::Settings {
            address: OTHER.into(),
            prices: String::new(),
        },
    )
    .await?;
    let after = trc20::create_order(&e.db, &e.tenant, 43, 1, "addr-after", AT + 60).await?;
    assert_eq!(after.pay_to, OTHER);
    let config = trc20::current(&e.db, &e.tenant).await?.unwrap();
    for (order, address) in [(&before, ADDRESS), (&after, OTHER)] {
        let shown = trc20::payment_effect(&config, order, "zh-TW")?;
        assert!(shown.body["caption"].as_str().unwrap().contains(address));
    }

    // The old order's amount paid to the new address pays nothing; the new
    // order's to the new address pays it.
    let mut misdirected = transfer("addr-wrong", before.product.amount_minor, AT + 30);
    misdirected.to = OTHER.into();
    let mut paid = transfer("addr-new", after.product.amount_minor, AT + 90);
    paid.to = OTHER.into();
    let chained = chain(&[misdirected, paid]).await?;
    assert_eq!(
        trc20::poll_with(&e.db, &e.tenant, &chained, AT + 120).await?,
        1
    );
    assert_eq!(state(&e, &before.id).await?, "created");
    assert_eq!(state(&e, &after.id).await?, "fulfilled");
    // The old order's own payment, to the address it showed, still pays it.
    let chained = chain(&[transfer("addr-old", before.product.amount_minor, AT + 150)]).await?;
    assert_eq!(
        trc20::poll_with(&e.db, &e.tenant, &chained, AT + 180).await?,
        1
    );
    assert_eq!(state(&e, &before.id).await?, "fulfilled");
    Ok(())
}

/// 09-30: a Tron address is checked by its checksum, and with app.env's
/// configuration refused, the owners' address and prices still make one
/// with app.env's other settings.
#[test]
fn a_tron_address_is_checked_by_its_checksum() {
    assert!(
        trc20::valid_address(ADDRESS)
            && trc20::valid_address(OTHER)
            && trc20::valid_address(trc20::USDT_CONTRACT)
    );
    for wrong in [
        "TQn9Y2khEsLJW1ChVWFMSMeRDow5KcbLSF",
        "tQn9Y2khEsLJW1ChVWFMSMeRDow5KcbLSE",
        "TQn9Y2khEsLJW1ChVWFMSMeRDow5KcbLS",
        "TQn9Y2khEsLJW1ChVWFMSMeRDow5KcbLS0",
    ] {
        assert!(!trc20::valid_address(wrong), "{wrong}");
    }
    assert!(
        trc20::Config::parse(
            "TQn9Y2khEsLJW1ChVWFMSMeRDow5KcbLSF",
            None,
            None,
            None,
            "1=10",
            ""
        )
        .is_err()
    );
    let config = trc20::Config::from_env_with(Some(OTHER), Some("3=27"))
        .unwrap()
        .unwrap();
    assert_eq!(config.address, OTHER);
    assert_eq!(config.prices, vec![(3, 27_000_000)]);
    assert_eq!(config.contract, trc20::USDT_CONTRACT);
}
