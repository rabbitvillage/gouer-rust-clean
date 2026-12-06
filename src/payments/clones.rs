//! Paid cloning, part 2 (A3, 10-06): the buyer's own bot. Someone with a
//! clone term (or an owner account, free) hands this bot a token from
//! @BotFather; it is sealed with ENCRYPTION_KEY and kept in `child_bots`, and
//! the service runs that bot beside this one in the same process, as the
//! tenant named by the row's id (`runtime::clones`). One clone per account.
//! A clone sells no clones, and stops when its buyer's term ends until it is
//! renewed.
use crate::{
    bot::api::{ApiError, BotApi, Telegram},
    db::Database,
    model::Scope,
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{sync::OnceLock, time::Duration};

/// Running, or to be started on the manager's next round.
pub const ACTIVE: &str = "active";
/// Stopped by its buyer.
pub const PAUSED: &str = "paused";
/// The buyer's term ended; back to `ACTIVE` once it is renewed.
pub const EXPIRED: &str = "expired";
/// Telegram refuses the token (revoked, or the bot deleted).
pub const REJECTED: &str = "rejected";
/// Removed by its buyer; the sealed token is wiped, the settings stay.
pub const DELETED: &str = "deleted";

/// Settings module of a clone's own description, bot-wide under chat 0 of
/// the clone's tenant.
pub const SETTINGS: &str = "clone";
/// What the page shows of a clone without asking Telegram.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub name: String,
    /// Why it is not running although it should be: `conflict` (the token is
    /// polled elsewhere), `webhook` (a webhook is set on it), `unreadable`
    /// (the sealed token does not open); empty when nothing is wrong.
    #[serde(default)]
    pub problem: String,
    /// The tenant of the bot it was made on, which hosts it: whose
    /// advertising it carries (平台廣告, 10-10, `bot::ads::effective`).
    /// Left out of what is stored while unknown (a clone kept before
    /// 10-10 that has not started since), where the deployment's own
    /// tenant stands for it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub main: String,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Clone {
    /// Its tenant: `c<bot id>`.
    pub id: String,
    pub owner: i64,
    pub sealed: String,
    pub state: String,
    pub created_at: i64,
}
impl Clone {
    pub fn bot_id(&self) -> Option<i64> {
        self.id.strip_prefix('c')?.parse().ok()
    }
}
pub fn id_of(bot: i64) -> String {
    format!("c{bot}")
}
/// What a sealed token is bound to (`moderation::ai::Service::seal`).
pub fn seal_name(id: &str) -> String {
    format!("clone-token:{id}")
}
pub fn meta_scope(id: &str) -> Scope {
    Scope {
        tenant: id.into(),
        chat: 0,
    }
}
pub async fn meta(db: &Database, id: &str) -> Result<Meta> {
    db.settings(&meta_scope(id), SETTINGS).await
}
pub async fn put_meta(db: &Database, id: &str, meta: &Meta) -> Result<()> {
    db.put_settings(&meta_scope(id), SETTINGS, meta).await
}
/// A token as @BotFather gives it: the bot's id, a colon, and at least 20
/// letters, digits, underscores or hyphens. The bot's id.
pub fn token_bot(token: &str) -> Option<i64> {
    let (id, secret) = token.split_once(':')?;
    let id = id.parse::<i64>().ok().filter(|id| *id > 0)?;
    ((20..=128).contains(&secret.len())
        && secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
    .then_some(id)
}

static API_BASE: OnceLock<String> = OnceLock::new();
/// Where clones reach Telegram: the deployment's TELEGRAM_API_BASE.
pub fn api_base() -> &'static str {
    API_BASE.get_or_init(|| {
        crate::config::optional("TELEGRAM_API_BASE")
            .unwrap_or_else(|| "https://api.telegram.org".into())
            .trim_end_matches('/')
            .to_owned()
    })
}
/// Install the address explicitly (tests, or before the first use).
pub fn set_api_base(base: &str) -> bool {
    API_BASE.set(base.trim_end_matches('/').to_owned()).is_ok()
}

/// What Telegram says of a token.
#[derive(Clone, Debug, PartialEq)]
pub enum Checked {
    /// A bot of ours to run: its id, username and name.
    Bot {
        id: i64,
        username: String,
        name: String,
    },
    /// Not a token Telegram knows (never was, revoked, or the bot deleted).
    Refused,
    /// A webhook is set: the bot is in use elsewhere.
    Webhook,
    /// No answer; nothing is known.
    Unreachable,
}
/// Ask Telegram who the token is, within ten seconds a call.
pub async fn check_token(token: &str) -> Checked {
    let Ok(api) = Telegram::new(api_base(), token) else {
        return Checked::Unreachable;
    };
    check_api(&api).await
}
pub async fn check_api(api: &Telegram) -> Checked {
    let ask = |method: &'static str| async move {
        tokio::time::timeout(Duration::from_secs(10), api.call(method, json!({})))
            .await
            .unwrap_or(Err(ApiError::Transport))
    };
    let identity = match ask("getMe").await {
        Ok(identity) => identity,
        Err(ApiError::Rejected {
            code: 401 | 404, ..
        }) => return Checked::Refused,
        Err(_) => return Checked::Unreachable,
    };
    let (Some(id), true) = (identity["id"].as_i64(), identity["is_bot"] == true) else {
        return Checked::Refused;
    };
    match ask("getWebhookInfo").await {
        Ok(webhook) if webhook["url"].as_str().is_some_and(|url| !url.is_empty()) => {
            Checked::Webhook
        }
        Ok(_) => Checked::Bot {
            id,
            username: identity["username"].as_str().unwrap_or("").into(),
            name: identity["first_name"].as_str().unwrap_or("").into(),
        },
        Err(ApiError::Rejected {
            code: 401 | 404, ..
        }) => Checked::Refused,
        Err(_) => Checked::Unreachable,
    }
}

fn read(row: &sqlx::any::AnyRow) -> Result<Clone> {
    use sqlx::Row;
    Ok(Clone {
        id: row.try_get("id")?,
        owner: row.try_get("owner_id")?,
        sealed: row.try_get("token_ciphertext")?,
        state: row.try_get("state")?,
        created_at: row.try_get("created_at")?,
    })
}
const COLUMNS: &str = "id,owner_id,token_ciphertext,state,created_at";
pub async fn get(db: &Database, id: &str) -> Result<Option<Clone>> {
    sqlx::query(&db.sql(&format!("SELECT {COLUMNS} FROM child_bots WHERE id=?")))
        .bind(id)
        .fetch_optional(&db.pool)
        .await?
        .as_ref()
        .map(read)
        .transpose()
}
/// The account's clone: the one it has not removed.
pub async fn of_owner(db: &Database, owner: i64) -> Result<Option<Clone>> {
    sqlx::query(&db.sql(&format!(
        "SELECT {COLUMNS} FROM child_bots WHERE owner_id=? AND state<>? ORDER BY created_at DESC, id LIMIT 1"
    )))
    .bind(owner)
    .bind(DELETED)
    .fetch_optional(&db.pool)
    .await?
    .as_ref()
    .map(read)
    .transpose()
}
/// Every clone not removed, oldest first.
pub async fn all(db: &Database) -> Result<Vec<Clone>> {
    sqlx::query(&db.sql(&format!(
        "SELECT {COLUMNS} FROM child_bots WHERE state<>? ORDER BY created_at, id"
    )))
    .bind(DELETED)
    .fetch_all(&db.pool)
    .await?
    .iter()
    .map(read)
    .collect()
}
/// Why a token is not taken as the account's clone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Taken {
    /// Another account's clone is this bot.
    ByAnother,
}
/// Keep `sealed` as `owner`'s clone, the bot `bot`: a new clone, the same
/// one with a new token (its state back to active), or another bot in place
/// of the one the account had, which is removed (its settings stay with
/// it). `Err(Taken)` changes nothing.
pub async fn register(
    db: &Database,
    owner: i64,
    bot: i64,
    sealed: &str,
    at: i64,
) -> Result<std::result::Result<Clone, Taken>> {
    let id = id_of(bot);
    let mut tx = db.pool.begin().await?;
    let holder: Option<i64> =
        sqlx::query_scalar(&db.sql("SELECT owner_id FROM child_bots WHERE id=?"))
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?;
    if holder.is_some_and(|holder| holder != owner) {
        return Ok(Err(Taken::ByAnother));
    }
    // One clone per account: any other bot the account had goes.
    sqlx::query(&db.sql(
        "UPDATE child_bots SET state=?,token_ciphertext='' WHERE owner_id=? AND id<>? AND state<>?",
    ))
    .bind(DELETED)
    .bind(owner)
    .bind(&id)
    .bind(DELETED)
    .execute(&mut *tx)
    .await?;
    if holder.is_some() {
        sqlx::query(
            &db.sql("UPDATE child_bots SET token_ciphertext=?,state=?,created_at=? WHERE id=?"),
        )
        .bind(sealed)
        .bind(ACTIVE)
        .bind(at)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query(&db.sql(
            "INSERT INTO child_bots (id,owner_id,token_ciphertext,database_ciphertext,state,created_at) VALUES (?,?,?,?,?,?)",
        ))
        .bind(&id)
        .bind(owner)
        .bind(sealed)
        .bind("")
        .bind(ACTIVE)
        .bind(at)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Ok(get(db, &id).await?.context("clone not kept")?))
}
/// Move a clone from one of `from` to `to`; false when it was in none of them.
pub async fn set_state(db: &Database, id: &str, from: &[&str], to: &str) -> Result<bool> {
    let marks = vec!["?"; from.len()].join(",");
    let sql = db.sql(&format!(
        "UPDATE child_bots SET state=? WHERE id=? AND state IN ({marks})"
    ));
    let mut query = sqlx::query(&sql).bind(to).bind(id);
    for state in from {
        query = query.bind(*state);
    }
    Ok(query.execute(&db.pool).await?.rows_affected() > 0)
}
/// Remove a clone: it stops, and its sealed token is wiped. Its settings
/// stay under its tenant, for the same account making it again.
pub async fn remove(db: &Database, id: &str, owner: i64) -> Result<bool> {
    Ok(sqlx::query(&db.sql(
        "UPDATE child_bots SET state=?,token_ciphertext='' WHERE id=? AND owner_id=? AND state<>?",
    ))
    .bind(DELETED)
    .bind(id)
    .bind(owner)
    .bind(DELETED)
    .execute(&db.pool)
    .await?
    .rows_affected()
        > 0)
}
/// Whether `owner` may have a clone running at `at`: someone the deployment
/// names (its owners, 原委者, the engineers), or a clone term paid on the
/// main bot (`main`, its tenant) and not ended.
pub async fn entitled(db: &Database, main: &str, owner: i64, at: i64) -> Result<bool> {
    Ok(crate::bot::standing::clones_freely(owner)
        || super::trc20::current(db, main)
            .await?
            .is_some_and(|config| config.is_owner(owner))
        || super::trc20::entitlement(db, main, owner, at)
            .await?
            .is_some())
}
