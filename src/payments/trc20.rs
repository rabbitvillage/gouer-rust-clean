//! TRC-20 (USDT on Tron) payments for paid cloning (A3). The owners set the
//! receiving address and the 1/3/6/12-month prices on /trc20 (09-30; kept in
//! the bot, in place of app.env's) or in the environment, the exempt owner
//! accounts in the environment. A buyer gets the address as text and QR with an exact
//! amount whose cent suffix identifies the order; confirmed transfers matching
//! amount and window become receipts (deduplicated by transaction id) and grant
//! the `clone` entitlement. Chain lookups go through TronGrid.
use super::{Order, Product, Provider, Receipt, apply_receipt, decimal_units};
use crate::{
    bot::lang,
    db::Database,
    model::{Effect, Scope},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

pub const USDT_CONTRACT: &str = "TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t";
/// TronGrid, the chain API (TRON_API_BASE overrides it; shared with the
/// address lookups).
pub const TRONGRID: &str = "https://api.trongrid.io";
pub const DECIMALS: u32 = 6;
/// Order lifetime and how late a confirmed transfer may still count.
pub const ORDER_SECONDS: i64 = 1800;
pub const LATE_GRACE_SECONDS: i64 = 600;
/// How long a transfer may take to show as confirmed on the chain API: an
/// order is checked this long after its grace before it is marked expired.
pub const CONFIRM_LAG_SECONDS: i64 = 300;
/// An order's cent suffix is not given to another order until this long after
/// the order's deadline, whatever became of it, so a late or repeated payment
/// can never be taken for someone else's (09-28, R12).
pub const CENTS_HOLD_SECONDS: i64 = 7200;
/// Unpaid clone orders one buyer may hold at once.
pub const MAX_OPEN_ORDERS: i64 = 3;
/// Clone orders of one buyer that may hold cents at once, whatever became of
/// them: cancelling and ordering again cannot use up the cents (09-28 review).
pub const MAX_HELD_ORDERS: i64 = 6;
const CENT: i64 = 10_000;

#[derive(Clone, Debug)]
pub struct Config {
    pub address: String,
    pub contract: String,
    pub api_base: String,
    pub api_key: Option<String>,
    /// (months, price in minor units), ascending by months.
    pub prices: Vec<(u32, i64)>,
    /// Accounts that clone for free.
    pub owners: Vec<i64>,
}
const BASE58: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
/// A Tron address: the base58check of 0x41 and twenty bytes, so a mistyped
/// or swapped character fails its checksum (09-30: the owners type the
/// receiving address on /trc20, where one wrong letter would lose payments).
pub fn valid_address(address: &str) -> bool {
    if address.len() != 34 || !address.starts_with('T') {
        return false;
    }
    let mut bytes = [0u8; 25];
    for c in address.bytes() {
        let Some(digit) = BASE58.iter().position(|&a| a == c) else {
            return false;
        };
        // bytes = bytes × 58 + digit, big-endian; a carry left over means
        // the number does not fit in 25 bytes.
        let mut carry = digit as u32;
        for byte in bytes.iter_mut().rev() {
            let value = u32::from(*byte) * 58 + carry;
            *byte = value as u8;
            carry = value >> 8;
        }
        if carry != 0 {
            return false;
        }
    }
    let check = Sha256::digest(Sha256::digest(&bytes[..21]));
    bytes[0] == 0x41 && check[..4] == bytes[21..]
}
/// CLONE_PRICES_USDT's form, `months=USDT` by commas (as typed on /trc20):
/// each duration 1 to 12 months once, amounts in whole cents, ascending.
pub fn parse_prices(prices: &str) -> Result<Vec<(u32, i64)>> {
    let mut parsed = vec![];
    for item in prices.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (months, amount) = item
            .split_once('=')
            .with_context(|| format!("CLONE_PRICES_USDT 格式應為 月數=金額：{item}"))?;
        let months: u32 = months
            .trim()
            .parse()
            .context("CLONE_PRICES_USDT 月數無效。")?;
        // A clone lasts months × 30 days and a product at most 366 days.
        ensure!(
            (1..=12).contains(&months),
            "CLONE_PRICES_USDT 月數需介於 1 至 12。"
        );
        let amount =
            decimal_units(amount.trim(), DECIMALS).context("CLONE_PRICES_USDT 金額無效。")?;
        ensure!(
            amount >= CENT && amount % CENT == 0,
            "CLONE_PRICES_USDT 金額最多兩位小數且不為零。"
        );
        ensure!(
            parsed.iter().all(|(m, _)| *m != months),
            "CLONE_PRICES_USDT 月數重複。"
        );
        parsed.push((months, amount));
    }
    ensure!(!parsed.is_empty(), "CLONE_PRICES_USDT 至少要一個價格。");
    parsed.sort_unstable();
    Ok(parsed)
}
/// Prices typed on /trc20, checked as app.env's are, the products they make
/// included.
pub fn check_prices(prices: &str) -> Result<Vec<(u32, i64)>> {
    let parsed = parse_prices(prices)?;
    for product in products_for(&parsed) {
        product.validate()?;
    }
    Ok(parsed)
}
/// Prices in CLONE_PRICES_USDT's form, as /trc20 shows and keeps them.
pub fn prices_text(prices: &[(u32, i64)]) -> String {
    prices
        .iter()
        .map(|(months, amount)| format!("{months}={}", format_usdt(*amount)))
        .collect::<Vec<_>>()
        .join(",")
}
impl Config {
    pub fn parse(
        address: &str,
        contract: Option<&str>,
        api_base: Option<&str>,
        api_key: Option<&str>,
        prices: &str,
        owners: &str,
    ) -> Result<Self> {
        ensure!(
            valid_address(address.trim()),
            "TRC20_RECEIVE_ADDRESS 不是有效的 Tron 地址。"
        );
        let contract = contract
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .unwrap_or(USDT_CONTRACT);
        ensure!(
            valid_address(contract),
            "TRC20_CONTRACT 不是有效的合約地址。"
        );
        let parsed = parse_prices(prices)?;
        let owners = owners
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                s.parse::<i64>()
                    .context("GOUER_OWNER_USERS 需為使用者編號。")
            })
            .collect::<Result<Vec<_>>>()?;
        let config = Self {
            address: address.trim().into(),
            contract: contract.into(),
            api_base: api_base
                .map(|b| b.trim_end_matches('/').to_owned())
                .filter(|b| !b.is_empty())
                .unwrap_or_else(|| TRONGRID.into()),
            api_key: api_key
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(str::to_owned),
            prices: parsed,
            owners,
        };
        // A price the order code would refuse fails here, where it only turns
        // paid cloning off, not at startup.
        for product in products(&config) {
            product.validate()?;
        }
        Ok(config)
    }
    /// From the environment; `None` when no receiving address is set (feature off).
    pub fn from_env() -> Result<Option<Self>> {
        Self::from_env_with(None, None)
    }
    /// From the environment, with the address or the prices set on /trc20 in
    /// place of app.env's; `None` when no receiving address is set anywhere.
    pub fn from_env_with(address: Option<&str>, prices: Option<&str>) -> Result<Option<Self>> {
        let Some(address) = address
            .map(str::to_owned)
            .or_else(|| crate::config::optional("TRC20_RECEIVE_ADDRESS"))
        else {
            return Ok(None);
        };
        let prices = prices
            .map(str::to_owned)
            .or_else(|| crate::config::optional("CLONE_PRICES_USDT"))
            .unwrap_or_default();
        Self::parse(
            &address,
            crate::config::optional("TRC20_CONTRACT").as_deref(),
            crate::config::optional("TRON_API_BASE").as_deref(),
            crate::config::optional("TRON_API_KEY").as_deref(),
            &prices,
            &crate::config::optional("GOUER_OWNER_USERS").unwrap_or_default(),
        )
        .map(Some)
    }
    /// This configuration with another address or other prices, checked as
    /// app.env's are.
    pub fn with(&self, address: Option<&str>, prices: Option<&str>) -> Result<Self> {
        let mut config = self.clone();
        if let Some(address) = address {
            ensure!(
                valid_address(address.trim()),
                "TRC20_RECEIVE_ADDRESS 不是有效的 Tron 地址。"
            );
            config.address = address.trim().into();
        }
        if let Some(prices) = prices {
            config.prices = parse_prices(prices)?;
        }
        for product in products(&config) {
            product.validate()?;
        }
        Ok(config)
    }
    pub fn is_owner(&self, user: i64) -> bool {
        self.owners.contains(&user)
    }
    pub fn price(&self, months: u32) -> Option<i64> {
        self.prices
            .iter()
            .find(|(m, _)| *m == months)
            .map(|(_, a)| *a)
    }
}
static GLOBAL: OnceLock<Option<Config>> = OnceLock::new();
/// Process-wide configuration, read from the environment on first use; what
/// is in force adds the owners' /trc20 settings ([`current`]). Refused, it is
/// not logged here: startup logs what is in force, and why when nothing is.
pub fn global() -> Option<&'static Config> {
    GLOBAL
        .get_or_init(|| Config::from_env().ok().flatten())
        .as_ref()
}
/// Settings module of the receiving address and the prices the owners set on
/// /trc20 (09-30), kept bot-wide under chat 0 as /ai's; an empty field
/// leaves app.env's TRC20_RECEIVE_ADDRESS or CLONE_PRICES_USDT in force.
pub const SETTINGS: &str = "trc20";
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub prices: String,
}
pub fn settings_scope(tenant: &str) -> Scope {
    Scope {
        tenant: tenant.into(),
        chat: 0,
    }
}
pub async fn settings(db: &Database, tenant: &str) -> Result<(Settings, i64)> {
    db.settings_snapshot(&settings_scope(tenant), SETTINGS)
        .await
}
/// The configuration in force, or why paid cloning is off: app.env's (or
/// one installed with [`set_global`]) with the address and the prices set on
/// /trc20 in place of its own. `None` when no address is set anywhere.
pub async fn effective(db: &Database, tenant: &str) -> Result<Option<Result<Config>>> {
    let (set, _) = settings(db, tenant).await?;
    let address = Some(set.address.as_str()).filter(|a| !a.is_empty());
    let prices = Some(set.prices.as_str()).filter(|p| !p.is_empty());
    Ok(match global() {
        Some(base) => Some(base.with(address, prices)),
        // app.env's refused (its address, say) or unset: app.env's other
        // settings with the owners' address and prices.
        None => Config::from_env_with(address, prices).transpose(),
    })
}
/// The configuration in force; `None` while paid cloning is off.
pub async fn current(db: &Database, tenant: &str) -> Result<Option<Config>> {
    Ok(effective(db, tenant).await?.and_then(Result::ok))
}
/// Install a configuration explicitly (tests, or before the first use).
pub fn set_global(config: Option<Config>) -> bool {
    GLOBAL.set(config).is_ok()
}

pub fn product_id(months: u32) -> String {
    format!("clone-{months}m")
}
pub fn months_of(product_id: &str) -> Option<u32> {
    product_id
        .strip_prefix("clone-")?
        .strip_suffix('m')?
        .parse()
        .ok()
}
pub fn products(config: &Config) -> Vec<Product> {
    products_for(&config.prices)
}
fn products_for(prices: &[(u32, i64)]) -> Vec<Product> {
    prices
        .iter()
        .map(|(months, amount)| Product {
            id: product_id(*months),
            title: format!("克隆 {months} 个月"),
            description: format!("付费克隆机器人 {months} 个月（USDT TRC-20）"),
            feature: "clone".into(),
            provider: Provider::Trc20,
            currency: "USDT".into(),
            amount_minor: *amount,
            duration_seconds: i64::from(*months) * 30 * 86400,
            digital_service: false,
        })
        .collect()
}
/// Write the configured products so the generic order code can find them; a
/// duration taken out of the configuration is no longer sold.
pub async fn sync_products(db: &Database, tenant: &str, config: &Config) -> Result<()> {
    let products = products(config);
    for product in &products {
        super::put_product(db, tenant, product).await?;
    }
    let active: Vec<String> = sqlx::query_scalar(
        &db.sql("SELECT id FROM products WHERE tenant=? AND id LIKE 'clone-%' AND active=1"),
    )
    .bind(tenant)
    .fetch_all(&db.pool)
    .await?;
    for id in active {
        if products.iter().any(|p| p.id == id) {
            continue;
        }
        sqlx::query(&db.sql("UPDATE products SET active=0 WHERE tenant=? AND id=?"))
            .bind(tenant)
            .bind(&id)
            .execute(&db.pool)
            .await?;
        tracing::info!(product = %id, "clone product no longer offered");
    }
    Ok(())
}
pub fn format_usdt(minor: i64) -> String {
    let whole = minor / 1_000_000;
    let cents = (minor % 1_000_000) / CENT;
    format!("{whole}.{cents:02}")
}
/// Until when an order is still checked against the chain: its deadline, the
/// grace for late payments and the time a transfer takes to show as confirmed.
pub fn watch_until(order: &Order) -> i64 {
    order.expires_at + LATE_GRACE_SECONDS + CONFIRM_LAG_SECONDS
}
/// Buyer-scoped order (chat = buyer) with a unique cent suffix so a transfer can
/// be attributed by amount alone, valid for `ORDER_SECONDS`. A suffix stays
/// reserved for `CENTS_HOLD_SECONDS` after its order's deadline; a buyer holds
/// at most `MAX_OPEN_ORDERS` unpaid orders and `MAX_HELD_ORDERS` suffixes.
pub async fn create_order(
    db: &Database,
    tenant: &str,
    buyer: i64,
    months: u32,
    request_key: &str,
    at: i64,
) -> Result<Order> {
    let scope = Scope {
        tenant: tenant.into(),
        chat: buyer,
    };
    let config = current(db, tenant).await?.context("付費克隆尚未設定。")?;
    let id = product_id(months);
    let order = super::create(db, &scope, buyer, &id, request_key, at).await?;
    let base = order.product.amount_minor;
    let fresh = order.created_at == at && order.expires_at == at + 600;
    if !fresh {
        return Ok(order);
    }
    let open: i64 = sqlx::query_scalar(&db.sql(
        "SELECT COUNT(*) FROM orders WHERE tenant=? AND user_id=? AND product_id LIKE 'clone-%' AND state='created' AND expires_at>? AND id<>?",
    ))
    .bind(tenant)
    .bind(buyer)
    .bind(at)
    .bind(&order.id)
    .fetch_one(&db.pool)
    .await?;
    if open >= MAX_OPEN_ORDERS {
        sqlx::query(&db.sql("UPDATE orders SET state='cancelled' WHERE tenant=? AND id=?"))
            .bind(tenant)
            .bind(&order.id)
            .execute(&db.pool)
            .await?;
        bail!("你有太多未付款的訂單，請先付款或取消後再試。");
    }
    // Orders of this buyer that got cents (a refused one keeps the generic
    // lifetime) and still hold them, cancelled or not.
    let held: i64 = sqlx::query_scalar(&db.sql(
        "SELECT COUNT(*) FROM orders WHERE tenant=? AND user_id=? AND product_id LIKE 'clone-%' AND expires_at>? AND expires_at-created_at=? AND id<>?",
    ))
    .bind(tenant)
    .bind(buyer)
    .bind(at - CENTS_HOLD_SECONDS)
    .bind(ORDER_SECONDS)
    .bind(&order.id)
    .fetch_one(&db.pool)
    .await?;
    if held >= MAX_HELD_ORDERS {
        sqlx::query(&db.sql("UPDATE orders SET state='cancelled' WHERE tenant=? AND id=?"))
            .bind(tenant)
            .bind(&order.id)
            .execute(&db.pool)
            .await?;
        bail!("你近期建立的訂單太多，請稍後再試。");
    }
    // Cents promised to other orders of this tenant: every order, whatever
    // its state, keeps its cents until the hold after its deadline ends.
    let rows: Vec<String> = sqlx::query_scalar(&db.sql(
        "SELECT body FROM orders WHERE tenant=? AND product_id LIKE 'clone-%' AND expires_at>? AND id<>?",
    ))
    .bind(tenant)
    .bind(at - CENTS_HOLD_SECONDS)
    .bind(&order.id)
    .fetch_all(&db.pool)
    .await?;
    let taken: Vec<i64> = rows
        .iter()
        .filter_map(|b| serde_json::from_str::<Order>(b).ok())
        .map(|o| o.product.amount_minor)
        .collect();
    let seed = order
        .id
        .bytes()
        .fold(0u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32));
    let mut chosen = None;
    for i in 0..99u32 {
        let k = ((seed + i) % 99 + 1) as i64;
        let amount = base + k * CENT;
        if !taken.contains(&amount) {
            chosen = Some(amount);
            break;
        }
    }
    let Some(amount) = chosen else {
        // Not left at the bare list price, where a transfer could still match it.
        sqlx::query(&db.sql("UPDATE orders SET state='cancelled' WHERE tenant=? AND id=?"))
            .bind(tenant)
            .bind(&order.id)
            .execute(&db.pool)
            .await?;
        bail!("目前等待付款的訂單過多，請稍後再試。");
    };
    let mut adjusted = order;
    adjusted.product.amount_minor = amount;
    adjusted.expires_at = at + ORDER_SECONDS;
    adjusted.pay_to = config.address;
    sqlx::query(&db.sql("UPDATE orders SET body=?,expires_at=? WHERE tenant=? AND id=?"))
        .bind(serde_json::to_string(&adjusted)?)
        .bind(adjusted.expires_at)
        .bind(tenant)
        .bind(&adjusted.id)
        .execute(&db.pool)
        .await?;
    Ok(adjusted)
}
fn qr_png(text: &str) -> Result<Vec<u8>> {
    let code = qrcode::QrCode::new(text.as_bytes()).context("QR 產生失敗")?;
    let image = code
        .render::<image::Luma<u8>>()
        .quiet_zone(true)
        .min_dimensions(360, 360)
        .build();
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageLuma8(image)
        .write_to(&mut out, image::ImageFormat::Png)
        .context("QR 編碼失敗")?;
    Ok(out.into_inner())
}
/// The payment instructions: QR of the address, exact amount, deadline, buttons.
/// The address `order` is paid to: its own, or for an order made before
/// orders kept one, the address in force.
pub fn pay_to<'a>(order: &'a Order, config: &'a Config) -> &'a str {
    if order.pay_to.is_empty() {
        &config.address
    } else {
        &order.pay_to
    }
}
pub fn payment_effect(config: &Config, order: &Order, language: &str) -> Result<Effect> {
    let months = months_of(&order.product.id).unwrap_or(0);
    let address = pay_to(order, config);
    let amount = format_usdt(order.product.amount_minor);
    let minutes = ORDER_SECONDS / 60;
    // 09-26 copy: as short as it can be and still be exact.
    let text = lang::choose(
        language,
        &format!("💎 <b>克隆 {months} 個月</b>\n\n轉 <b>恰好 {amount} USDT</b>（TRC-20）到：\n<code>{address}</code>\n\n金額要完全一致，{minutes} 分鐘內有效，到帳自動開通。\n訂單：<code>{}</code>", order.id),
        &format!("💎 <b>克隆 {months} 个月</b>\n\n转 <b>恰好 {amount} USDT</b>（TRC-20）到：\n<code>{address}</code>\n\n金额要完全一致，{minutes} 分钟内有效，到账自动开通。\n订单：<code>{}</code>", order.id),
        &format!("💎 <b>Clone, {months} month(s)</b>\n\nSend <b>exactly {amount} USDT</b> (TRC-20) to:\n<code>{address}</code>\n\nThe amount must match exactly; valid {minutes} minutes; activates automatically.\nOrder: <code>{}</code>", order.id),
    ).to_owned();
    let check = lang::choose(
        language,
        "我已付款，檢查",
        "我已付款，检查",
        "I paid, check",
    );
    let cancel = lang::choose(language, "取消訂單", "取消订单", "Cancel order");
    Ok(Effect::new(
        "sendPhoto",
        json!({
            "chat_id": order.buyer,
            "caption": text,
            "parse_mode": "HTML",
            "reply_markup": {"inline_keyboard": [
                [{"text": check, "callback_data": format!("paycheck:{}", order.id)}],
                [{"text": cancel, "callback_data": format!("paycancel:{}", order.id)}],
            ]},
            "_upload": {"field":"photo","filename":"trc20.png","base64":STANDARD.encode(qr_png(address)?)},
        }),
    ))
}

/// A confirmed inbound TRC-20 transfer as reported by the chain API.
#[derive(Clone, Debug, PartialEq)]
pub struct Transfer {
    pub id: String,
    pub from: String,
    pub to: String,
    pub contract: String,
    pub value: i64,
    pub at_ms: i64,
}
/// TronGrid also lists `Approval` events (owner to spender, the allowance as
/// the value): only transfers are read, since an allowance moves no money.
pub fn parse_transfers(payload: &Value) -> Vec<Transfer> {
    payload["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| t["type"].as_str().is_none_or(|kind| kind == "Transfer"))
        .filter_map(|t| {
            Some(Transfer {
                id: t["transaction_id"].as_str()?.to_owned(),
                from: t["from"].as_str().unwrap_or("").to_owned(),
                to: t["to"].as_str()?.to_owned(),
                contract: t["token_info"]["address"].as_str().unwrap_or("").to_owned(),
                value: t["value"].as_str().and_then(|v| v.parse().ok())?,
                at_ms: t["block_timestamp"].as_i64()?,
            })
        })
        .collect()
}
/// Fetch confirmed inbound transfers of the configured token to `address`
/// since `since_ms`.
pub async fn fetch_transfers(
    config: &Config,
    address: &str,
    since_ms: i64,
) -> Result<Vec<Transfer>> {
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(20))
        .build()?;
    let url = format!(
        "{}/v1/accounts/{}/transactions/trc20?only_to=true&only_confirmed=true&limit=200&contract_address={}&min_timestamp={since_ms}",
        config.api_base, address, config.contract
    );
    let mut request = client.get(url);
    if let Some(key) = &config.api_key {
        request = request.header("TRON-PRO-API-KEY", key);
    }
    let payload: Value = request.send().await?.error_for_status()?.json().await?;
    Ok(parse_transfers(&payload)
        .into_iter()
        .filter(|t| t.to == address && t.contract == config.contract)
        .collect())
}
/// Whether `transfer` could pay `order`: exact amount, inside the window.
fn pays(order: &Order, transfer: &Transfer) -> bool {
    order.product.provider == Provider::Trc20
        && (order.pay_to.is_empty() || transfer.to == order.pay_to)
        && transfer.value == order.product.amount_minor
        && transfer.at_ms / 1000 >= order.created_at
        && transfer.at_ms / 1000 <= order.expires_at + LATE_GRACE_SECONDS
}
/// Whether `transfer` is `order`'s exact amount paid after the grace, while
/// the cents are still the order's alone: not credited, for a person.
fn paid_late(order: &Order, transfer: &Transfer) -> bool {
    order.product.provider == Provider::Trc20
        && (order.pay_to.is_empty() || transfer.to == order.pay_to)
        && transfer.value == order.product.amount_minor
        && transfer.at_ms / 1000 > order.expires_at + LATE_GRACE_SECONDS
        && transfer.at_ms / 1000 <= order.expires_at + CENTS_HOLD_SECONDS
}
/// The transfer that pays `order`, if any: exact amount, inside the window.
pub fn match_order(order: &Order, transfers: &[Transfer]) -> Option<Receipt> {
    transfers.iter().find(|t| pays(order, t)).map(|t| Receipt {
        provider: Provider::Trc20,
        id: t.id.clone(),
        order_id: order.id.clone(),
        buyer: order.buyer,
        currency: "USDT".into(),
        amount_minor: t.value,
        paid_at: t.at_ms / 1000,
        evidence: json!({"from":t.from,"to":t.to,"contract":t.contract,"block_timestamp":t.at_ms}),
    })
}
/// Unpaid clone orders, oldest first: all of them, however old, since an
/// order is marked expired only once a lookup past its [`watch_until`] came
/// back (see [`poll_with`]).
pub async fn pending(db: &Database, tenant: &str) -> Result<Vec<Order>> {
    let rows: Vec<String> = sqlx::query_scalar(&db.sql(
        "SELECT body FROM orders WHERE tenant=? AND state='created' AND product_id LIKE 'clone-%' ORDER BY created_at",
    ))
    .bind(tenant)
    .fetch_all(&db.pool)
    .await?;
    Ok(rows
        .iter()
        .filter_map(|b| serde_json::from_str(b).ok())
        .collect())
}
/// Mark the unpaid clone orders past [`watch_until`] as expired; returns how
/// many. Only after the chain was read for them at `at` or later: a lookup
/// that failed, or the bot being down, must not expire an order paid in time.
pub async fn expire_stale(db: &Database, tenant: &str, at: i64) -> Result<usize> {
    let done = sqlx::query(&db.sql(
        "UPDATE orders SET state='expired' WHERE tenant=? AND state='created' AND product_id LIKE 'clone-%' AND expires_at<=?",
    ))
    .bind(tenant)
    .bind(at - LATE_GRACE_SECONDS - CONFIRM_LAG_SECONDS)
    .execute(&db.pool)
    .await?;
    Ok(done.rows_affected() as usize)
}
/// Apply every matching transfer; returns how many orders were newly fulfilled.
/// A transfer that could pay more than one of `orders` pays none of them: it
/// is left for a person to sort out.
pub async fn settle(
    db: &Database,
    tenant: &str,
    orders: &[Order],
    transfers: &[Transfer],
    at: i64,
) -> Result<usize> {
    let mut fulfilled = 0;
    for order in orders {
        let Some(receipt) = match_order(order, transfers) else {
            // Paid after the grace: not credited, but said, so a person can
            // settle it before the buyer has to ask.
            if let Some(late) = transfers.iter().find(|t| paid_late(order, t)) {
                tracing::warn!(order = %order.id, transfer = %late.id, "trc20 payment after grace; manual check");
            }
            continue;
        };
        let transfer = transfers.iter().find(|t| t.id == receipt.id);
        if transfer.is_some_and(|t| orders.iter().filter(|o| pays(o, t)).count() > 1) {
            tracing::warn!(order = %order.id, transfer = %receipt.id, "ambiguous trc20 transfer; manual check");
            continue;
        }
        match apply_receipt(db, tenant, &receipt, at).await {
            Ok(true) => fulfilled += 1,
            Ok(false) => {}
            // One rejected match (say a transaction already credited to another
            // order) must not stall the other orders; it is retried next round.
            Err(error) => {
                tracing::warn!(order = %order.id, error = %error, "trc20 receipt rejected")
            }
        }
    }
    Ok(fulfilled)
}
/// One polling round with the process-wide configuration (see [`poll_with`]).
pub async fn poll(db: &Database, tenant: &str, at: i64) -> Result<usize> {
    match current(db, tenant).await? {
        Some(config) => poll_with(db, tenant, &config, at).await,
        None => Ok(0),
    }
}
/// The unpaid orders, each with the address it is paid to filled in.
async fn pending_at(db: &Database, tenant: &str, config: &Config) -> Result<Vec<Order>> {
    let mut orders = pending(db, tenant).await?;
    for order in &mut orders {
        order.pay_to = pay_to(order, config).to_owned();
    }
    Ok(orders)
}
/// One polling round: fetch once for every unpaid order, settle what matches,
/// then expire what is past [`watch_until`]. Nothing expires unless the chain
/// was read: after the bot was down or the chain API failed, the first round
/// that gets through still credits a payment made in time (09-28 review).
pub async fn poll_with(db: &Database, tenant: &str, config: &Config, at: i64) -> Result<usize> {
    let orders = pending_at(db, tenant, config).await?;
    if orders.is_empty() {
        return Ok(0);
    }
    // Each address the unpaid orders were given, since its oldest order.
    let addresses: std::collections::BTreeSet<&str> =
        orders.iter().map(|o| o.pay_to.as_str()).collect();
    let mut transfers = vec![];
    for address in addresses {
        let since = orders
            .iter()
            .filter(|o| o.pay_to == address)
            .map(|o| o.created_at)
            .min()
            .unwrap_or(at)
            * 1000;
        transfers.extend(fetch_transfers(config, address, since).await?);
    }
    let fulfilled = settle(db, tenant, &orders, &transfers, at).await?;
    let expired = expire_stale(db, tenant, at).await?;
    if expired > 0 {
        tracing::info!(expired, "unpaid clone orders expired");
    }
    Ok(fulfilled)
}
/// The buyer's "I paid, check" on `order`: the chain is read for this order
/// however old it is and whether or not the rounds gave up on it, so a
/// payment made in time is credited even when they missed it. Returns the
/// order's state afterwards, or `lookup_failed` when the chain API did not
/// answer (the order is left as it was).
pub async fn check(
    db: &Database,
    tenant: &str,
    config: &Config,
    order: &Order,
    at: i64,
) -> Result<String> {
    let mut order = order.clone();
    order.pay_to = pay_to(&order, config).to_owned();
    let transfers = match fetch_transfers(config, &order.pay_to, order.created_at * 1000).await {
        Ok(transfers) => transfers,
        Err(error) => {
            tracing::warn!(order = %order.id, error = %error, "trc20 lookup failed on check");
            return Ok("lookup_failed".into());
        }
    };
    // Against every unpaid order too, so a transfer that could pay two pays neither.
    let mut orders = pending_at(db, tenant, config).await?;
    if !orders.iter().any(|o| o.id == order.id) {
        orders.push(order.clone());
    }
    settle(db, tenant, &orders, &transfers, at).await?;
    Ok(super::get(db, tenant, &order.id).await?.1)
}
pub async fn cancel(db: &Database, tenant: &str, buyer: i64, order_id: &str) -> Result<bool> {
    let done = sqlx::query(&db.sql(
        "UPDATE orders SET state='cancelled' WHERE tenant=? AND id=? AND user_id=? AND state='created'",
    ))
    .bind(tenant)
    .bind(order_id)
    .bind(buyer)
    .execute(&db.pool)
    .await?;
    Ok(done.rows_affected() == 1)
}
/// Clone entitlement expiry for a buyer, if active.
pub async fn entitlement(db: &Database, tenant: &str, buyer: i64, at: i64) -> Result<Option<i64>> {
    let expiry: Option<i64> = sqlx::query_scalar(&db.sql(
        "SELECT expires_at FROM entitlements WHERE tenant=? AND chat_id=? AND feature='clone'",
    ))
    .bind(tenant)
    .bind(buyer)
    .fetch_optional(&db.pool)
    .await?;
    Ok(expiry.filter(|e| *e > at))
}
/// How long before a paid clone ends its owner is reminded (09-26 operator
/// decision: three days, privately, with a renew button).
pub const REMIND_BEFORE: i64 = 3 * 86_400;
/// Queue the reminders now due: once per end date (the job id carries it), so a
/// renewal, which moves the end date, reminds again before the new one.
pub async fn remind_expiring(db: &Database, tenant: &str, at: i64) -> Result<usize> {
    let due: Vec<(i64, i64)> = sqlx::query_as(&db.sql(
        "SELECT chat_id,expires_at FROM entitlements WHERE tenant=? AND feature='clone' AND expires_at>? AND expires_at<=?",
    ))
    .bind(tenant)
    .bind(at)
    .bind(at + REMIND_BEFORE)
    .fetch_all(&db.pool)
    .await?;
    for (buyer, expires) in &due {
        let (language, timezone) = db.preferences(tenant, *buyer).await?;
        let date = timezone
            .parse::<chrono_tz::Tz>()
            .ok()
            .and_then(|tz| {
                use chrono::TimeZone;
                tz.timestamp_opt(*expires, 0).single()
            })
            .map(|d| d.format("%Y-%m-%d").to_string())
            .unwrap_or_default();
        let mut effect = Effect::message(
            *buyer,
            lang::choose(
                &language,
                &format!("⏰ 你的克隆將在 {date} 到期，要續費請按下方按鈕。"),
                &format!("⏰ 你的克隆将在 {date} 到期，要续费请点下方按钮。"),
                &format!("⏰ Your clone ends on {date}. Tap below to renew."),
            ),
        );
        effect.body["reply_markup"] = json!({"inline_keyboard":[[{
            "text": lang::choose(&language, "續費", "续费", "Renew"),
            "callback_data": "clone"
        }]]});
        db.enqueue(
            &format!("clone-remind:{tenant}:{buyer}:{expires}"),
            &Scope {
                tenant: tenant.into(),
                chat: *buyer,
            },
            "telegram",
            &serde_json::to_value(effect)?,
            at,
        )
        .await?;
    }
    Ok(due.len())
}
pub fn describe_order_state(state: &str, language: &str) -> &'static str {
    match state {
        "fulfilled" => lang::choose(
            language,
            "已到帳並開通。",
            "已到账并开通。",
            "Paid and activated.",
        ),
        "cancelled" => lang::choose(language, "訂單已取消。", "订单已取消。", "Order cancelled."),
        "expired" => lang::choose(
            language,
            "訂單已過期，請重新購買。",
            "订单已过期，请重新购买。",
            "Order expired; start again.",
        ),
        "lookup_failed" => lang::choose(
            language,
            "暫時查不到鏈上紀錄（查詢服務沒有回應）。訂單仍有效，請稍後再檢查。",
            "暂时查不到链上记录（查询服务没有响应）。订单仍有效，请稍后再检查。",
            "The chain lookup service didn't answer. The order is still valid; check again later.",
        ),
        _ => lang::choose(
            language,
            "尚未查到到帳。到帳後會自動開通，也可稍後再檢查。",
            "尚未查到到账。到账后会自动开通，也可稍后再检查。",
            "No matching transfer yet. Activation is automatic once it lands; check again later.",
        ),
    }
}
/// The state a buyer is told: an unpaid order past its deadline and the grace
/// is expired for them, even while it is still checked (see [`watch_until`]).
pub fn shown_state<'a>(order: &Order, state: &'a str, at: i64) -> &'a str {
    if state == "created" && at > order.expires_at + LATE_GRACE_SECONDS {
        "expired"
    } else {
        state
    }
}
