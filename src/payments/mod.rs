pub mod clones;
pub mod trc20;

use crate::{
    db::Database,
    model::{Effect, Scope},
};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Stars,
    Trc20,
}
impl Provider {
    /// Seconds after an order's deadline a payment still counts: a chain
    /// transfer is seen only after it is confirmed; Stars pay at checkout.
    pub fn late_grace(&self) -> i64 {
        match self {
            Provider::Stars => 0,
            Provider::Trc20 => trc20::LATE_GRACE_SECONDS,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Product {
    pub id: String,
    pub title: String,
    pub description: String,
    pub feature: String,
    pub provider: Provider,
    pub currency: String,
    pub amount_minor: i64,
    pub duration_seconds: i64,
    pub digital_service: bool,
}
impl Product {
    pub fn validate(&self) -> Result<()> {
        if self.id.is_empty()
            || self.id.len() > 48
            || self.feature.is_empty()
            || self.feature.len() > 48
            || self.title.is_empty()
            || self.title.chars().count() > 32
            || self.amount_minor <= 0
            || self.duration_seconds <= 0
            || self.duration_seconds > 366 * 86400
        {
            bail!("付費項目設定無效。");
        }
        if self.digital_service && self.provider != Provider::Stars {
            bail!("平台內數位服務使用平台星幣收款。");
        }
        match self.provider {
            Provider::Stars => {
                if self.currency != "XTR" || self.amount_minor > 100_000 {
                    bail!("星幣幣別或金額無效。");
                }
            }
            Provider::Trc20 => {
                if self.currency != "USDT" {
                    bail!("鏈上通道目前只接受指定穩定幣。");
                }
            }
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Order {
    pub id: String,
    pub scope: Scope,
    pub buyer: i64,
    pub product: Product,
    pub created_at: i64,
    pub expires_at: i64,
    /// Where a TRC-20 order is paid: the receiving address it showed the
    /// buyer (09-30: the owners may change the address on /trc20, and an
    /// order is still read on its own). Empty for older orders, which use
    /// the address in force.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pay_to: String,
}

pub async fn put_product(db: &Database, tenant: &str, product: &Product) -> Result<()> {
    product.validate()?;
    let mut tx = db.pool.begin().await?;
    let body = serde_json::to_string(product)?;
    sqlx::query(&db.sql("INSERT OR IGNORE INTO products (tenant,id,body) VALUES (?,?,?)"))
        .bind(tenant)
        .bind(&product.id)
        .bind(&body)
        .execute(&mut *tx)
        .await?;
    sqlx::query(&db.sql("UPDATE products SET body=?,active=1 WHERE tenant=? AND id=?"))
        .bind(body)
        .bind(tenant)
        .bind(&product.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}
pub async fn products(db: &Database, tenant: &str) -> Result<Vec<Product>> {
    let rows: Vec<String> = sqlx::query_scalar(
        &db.sql("SELECT body FROM products WHERE tenant=? AND active=1 ORDER BY id"),
    )
    .bind(tenant)
    .fetch_all(&db.pool)
    .await?;
    rows.into_iter()
        .map(|s| Ok(serde_json::from_str(&s)?))
        .collect()
}
pub async fn create(
    db: &Database,
    scope: &Scope,
    buyer: i64,
    product_id: &str,
    request_key: &str,
    at: i64,
) -> Result<Order> {
    let body: Option<String> = sqlx::query_scalar(
        &db.sql("SELECT body FROM products WHERE tenant=? AND id=? AND active=1"),
    )
    .bind(&scope.tenant)
    .bind(product_id)
    .fetch_optional(&db.pool)
    .await?;
    let Some(body) = body else {
        bail!("付費項目不存在或已停用。");
    };
    let product: Product = serde_json::from_str(&body)?;
    product.validate()?;
    let identity = crate::content::migration::identity(db, &scope.tenant, scope.chat).await?;
    let digest = Sha256::digest(
        format!(
            "{}:{}:{buyer}:{product_id}:{request_key}",
            scope.tenant, identity
        )
        .as_bytes(),
    );
    let id = format!("o{:x}", digest)[..49].to_owned();
    let order = Order {
        id: id.clone(),
        scope: scope.clone(),
        buyer,
        product,
        created_at: at,
        expires_at: at + 600,
        pay_to: String::new(),
    };
    sqlx::query(&db.sql("INSERT OR IGNORE INTO orders (id,tenant,chat_id,user_id,product_id,body,state,created_at,expires_at) VALUES (?,?,?,?,?,?,'created',?,?)"))
        .bind(&id).bind(&scope.tenant).bind(scope.chat).bind(buyer).bind(product_id).bind(serde_json::to_string(&order)?).bind(at).bind(order.expires_at).execute(&db.pool).await?;
    Ok(get(db, &scope.tenant, &id).await?.0)
}
pub async fn get(db: &Database, tenant: &str, id: &str) -> Result<(Order, String)> {
    let row: Option<(String, String)> =
        sqlx::query_as(&db.sql("SELECT body,state FROM orders WHERE tenant=? AND id=?"))
            .bind(tenant)
            .bind(id)
            .fetch_optional(&db.pool)
            .await?;
    let Some((body, state)) = row else {
        bail!("訂單不存在。");
    };
    Ok((serde_json::from_str(&body)?, state))
}
pub fn invoice(order: &Order) -> Result<Effect> {
    if order.product.provider != Provider::Stars {
        bail!("此項目不使用平台發票。");
    }
    Ok(Effect::new(
        "sendInvoice",
        json!({"chat_id":order.buyer,"title":order.product.title,"description":order.product.description,"payload":order.id,"currency":"XTR","provider_token":"","prices":[{"label":order.product.title,"amount":order.product.amount_minor}]}),
    ))
}
pub async fn pre_checkout(
    db: &Database,
    tenant: &str,
    buyer: i64,
    payload: &str,
    currency: &str,
    amount: i64,
    at: i64,
) -> Result<()> {
    let (order, state) = get(db, tenant, payload).await?;
    if state != "created"
        || order.expires_at <= at
        || order.buyer != buyer
        || order.product.currency != currency
        || order.product.amount_minor != amount
        || order.product.provider != Provider::Stars
    {
        bail!("訂單已失效或付款資訊不符，請重新建立訂單。");
    }
    Ok(())
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Receipt {
    pub provider: Provider,
    pub id: String,
    pub order_id: String,
    pub buyer: i64,
    pub currency: String,
    pub amount_minor: i64,
    pub paid_at: i64,
    pub evidence: Value,
}

pub async fn apply_receipt(
    db: &Database,
    tenant: &str,
    receipt: &Receipt,
    at: i64,
) -> Result<bool> {
    if receipt.id.is_empty() || receipt.id.len() > 160 {
        bail!("付款收據識別碼無效。");
    }
    // The notice below is in the buyer's language (the order's buyer is the
    // receipt's, checked below); read before the transaction holds a connection.
    let (language, _) = db.preferences(tenant, receipt.buyer).await?;
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql("UPDATE orders SET state=state WHERE tenant=? AND id=?"))
        .bind(tenant)
        .bind(&receipt.order_id)
        .execute(&mut *tx)
        .await?;
    let row: Option<(String, String)> =
        sqlx::query_as(&db.sql("SELECT body,state FROM orders WHERE tenant=? AND id=?"))
            .bind(tenant)
            .bind(&receipt.order_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((body, state)) = row else {
        bail!("找不到付款對應訂單。");
    };
    let order: Order = serde_json::from_str(&body)?;
    if order.buyer != receipt.buyer
        || order.product.provider != receipt.provider
        || order.product.currency != receipt.currency
        || order.product.amount_minor != receipt.amount_minor
        || receipt.paid_at < order.created_at
    {
        bail!("付款與訂單不符，需人工核對。");
    }
    if receipt.paid_at > order.expires_at + receipt.provider.late_grace() {
        bail!("付款晚於訂單期限，需人工處理。");
    }
    let provider = match receipt.provider {
        Provider::Stars => "stars",
        Provider::Trc20 => "trc20",
    };
    let inserted=sqlx::query(&db.sql("INSERT OR IGNORE INTO receipts (provider,receipt_id,order_id,body,confirmed_at) VALUES (?,?,?,?,?)"))
        .bind(provider).bind(&receipt.id).bind(&order.id).bind(serde_json::to_string(receipt)?).bind(at).execute(&mut *tx).await?;
    if inserted.rows_affected() == 0 {
        let existing: String = sqlx::query_scalar(
            &db.sql("SELECT order_id FROM receipts WHERE provider=? AND receipt_id=?"),
        )
        .bind(provider)
        .bind(&receipt.id)
        .fetch_one(&mut *tx)
        .await?;
        if existing != order.id {
            bail!("同一付款收據不能用於不同訂單。");
        }
        return Ok(false);
    }
    if state != "created" && state != "expired" {
        bail!("訂單已處理，新增收據需人工核對。");
    }
    let s = &order.scope;
    let feature = &order.product.feature;
    sqlx::query(&db.sql(
        "INSERT OR IGNORE INTO entitlements (tenant,chat_id,feature,expires_at) VALUES (?,?,?,0)",
    ))
    .bind(&s.tenant)
    .bind(s.chat)
    .bind(feature)
    .execute(&mut *tx)
    .await?;
    sqlx::query(&db.sql(
        "UPDATE entitlements SET revision=revision+1 WHERE tenant=? AND chat_id=? AND feature=?",
    ))
    .bind(&s.tenant)
    .bind(s.chat)
    .bind(feature)
    .execute(&mut *tx)
    .await?;
    let previous: i64 = sqlx::query_scalar(
        &db.sql("SELECT expires_at FROM entitlements WHERE tenant=? AND chat_id=? AND feature=?"),
    )
    .bind(&s.tenant)
    .bind(s.chat)
    .bind(feature)
    .fetch_one(&mut *tx)
    .await?;
    let expires = at
        .max(previous)
        .checked_add(order.product.duration_seconds)
        .ok_or_else(|| anyhow::anyhow!("entitlement overflow"))?;
    sqlx::query(
        &db.sql(
            "INSERT INTO grants (order_id,tenant,chat_id,feature,expires_at) VALUES (?,?,?,?,?)",
        ),
    )
    .bind(&order.id)
    .bind(&s.tenant)
    .bind(s.chat)
    .bind(feature)
    .bind(expires)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        &db.sql("UPDATE entitlements SET expires_at=? WHERE tenant=? AND chat_id=? AND feature=?"),
    )
    .bind(expires)
    .bind(&s.tenant)
    .bind(s.chat)
    .bind(feature)
    .execute(&mut *tx)
    .await?;
    sqlx::query(&db.sql("UPDATE orders SET state='fulfilled' WHERE id=?"))
        .bind(&order.id)
        .execute(&mut *tx)
        .await?;
    // Clone orders are buyer-scoped (chat = buyer), so naming a "group" would
    // show the buyer their own id; the product title already says what and how long.
    let (title, id) = (&order.product.title, &order.id);
    let text = if feature == "clone" {
        match language.as_str() {
            "en" => format!("Payment confirmed: {title} is now active.\nOrder: {id}"),
            "zh-CN" => format!("付款已确认，{title}已开通。\n订单：{id}"),
            _ => format!("付款已確認，{title}已開通。\n訂單：{id}"),
        }
    } else {
        let chat = s.chat;
        match language.as_str() {
            "en" => {
                format!("Payment confirmed: {title} is now active for group {chat}.\nOrder: {id}")
            }
            "zh-CN" => format!("付款已确认，{title}已为群组 {chat} 开通。\n订单：{id}"),
            _ => format!("付款已確認，{title}已為群組 {chat} 開通。\n訂單：{id}"),
        }
    };
    let effect = Effect::message(order.buyer, text);
    db.enqueue_tx(
        &mut tx,
        &format!("payment-confirmed:{}", order.id),
        &s.tenant,
        order.buyer,
        "telegram",
        &serde_json::to_value(effect)?,
        at,
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}
pub async fn active(db: &Database, scope: &Scope, feature: &str, at: i64) -> Result<bool> {
    let expiry: Option<i64> = sqlx::query_scalar(
        &db.sql("SELECT expires_at FROM entitlements WHERE tenant=? AND chat_id=? AND feature=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(feature)
    .fetch_optional(&db.pool)
    .await?;
    Ok(expiry.is_some_and(|e| e > at))
}

pub fn decimal_units(text: &str, decimals: u32) -> Result<i64> {
    if decimals > 18 || text.is_empty() {
        bail!("invalid amount");
    }
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !fraction.bytes().all(|b| b.is_ascii_digit())
        || fraction.len() > decimals as usize
    {
        bail!("invalid amount");
    }
    let scale = 10i64
        .checked_pow(decimals)
        .ok_or_else(|| anyhow::anyhow!("amount overflow"))?;
    whole
        .parse::<i64>()?
        .checked_mul(scale)
        .and_then(|v| {
            v.checked_add(if fraction.is_empty() {
                0
            } else {
                fraction
                    .parse::<i64>()
                    .ok()?
                    .checked_mul(10i64.checked_pow(decimals - fraction.len() as u32)?)?
            })
        })
        .ok_or_else(|| anyhow::anyhow!("amount overflow"))
}
