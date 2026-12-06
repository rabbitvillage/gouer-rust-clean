//! Who is on the page (網頁後台登入, 10-20): only Telegram says so.
//!
//! - `/web` in the bot's private chat answers with a link that signs its
//!   sender in: good once, for `LINK_SECONDS`, and only the newest one of a
//!   person's (`issue`). The token rides in the link's fragment, which a
//!   browser never sends to a server, and is spent by the page's own request
//!   (`redeem`), so a link preview or a log never spends or keeps it.
//! - Telegram's own login widget, once the bot's owner has set this domain
//!   with @BotFather (DASHBOARD_LOGIN_WIDGET, off by default): Telegram signs
//!   the account with this bot's token (`check_widget`).
//!
//! Either way the page acts as that Telegram account, with what that account
//! may do in Telegram and nothing more: every action goes through the bot's
//! own checks. A session is a random token in a host-only, HTTP-only,
//! same-site cookie; only its SHA-256 is kept.
use super::Config;
use crate::{
    bot::{engine::Engine, lang},
    content::delivery::AfterSend,
    db::Database,
    model::{Effect, Message, User},
    moderation::webapp::hmac_sha256,
};
use anyhow::{Context, Result};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::RngCore;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

/// How long a `/web` link signs in.
pub const LINK_SECONDS: i64 = 600;
/// Links a person may ask for within `LINK_SECONDS`.
pub const LINKS_PER_WINDOW: i64 = 5;
/// How old Telegram's signature on a widget login may be: it is made the
/// moment the person confirms, and the page posts it at once.
pub const WIDGET_MAX_AGE: i64 = 600;
const CLOCK_SKEW: i64 = 60;

/// 32 random bytes, as letters, digits, `-` and `_`.
pub fn token() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}
/// What is kept of a token: its SHA-256, in hex.
pub fn digest(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
/// A token as `token` makes them; anything else is not looked up.
pub fn well_formed(token: &str) -> bool {
    token.len() == 43
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A new sign-in link's token for `user`, and their older unused ones made
/// useless; `None` when they asked for `LINKS_PER_WINDOW` already.
pub async fn issue(db: &Database, tenant: &str, user: i64, at: i64) -> Result<Option<String>> {
    let recent: i64 = sqlx::query_scalar(&db.sql(
        "SELECT count(*) FROM dashboard_logins WHERE tenant=? AND user_id=? AND created_at>?",
    ))
    .bind(tenant)
    .bind(user)
    .bind(at - LINK_SECONDS)
    .fetch_one(&db.pool)
    .await?;
    if recent >= LINKS_PER_WINDOW {
        return Ok(None);
    }
    let token = token();
    let mut tx = db.pool.begin().await?;
    // Old rows go (a day after they expired), a person's unused ones die.
    sqlx::query(&db.sql("DELETE FROM dashboard_logins WHERE tenant=? AND expires_at<?"))
        .bind(tenant)
        .bind(at - 86_400)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        &db.sql("UPDATE dashboard_logins SET used_at=? WHERE tenant=? AND user_id=? AND used_at=0"),
    )
    .bind(-at)
    .bind(tenant)
    .bind(user)
    .execute(&mut *tx)
    .await?;
    sqlx::query(&db.sql("INSERT INTO dashboard_logins (tenant,token_hash,user_id,created_at,expires_at,used_at) VALUES (?,?,?,?,?,0)"))
        .bind(tenant)
        .bind(digest(&token))
        .bind(user)
        .bind(at)
        .bind(at + LINK_SECONDS)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(token))
}
/// Spend a link's token: whose it was, when it is unspent and in time.
pub async fn redeem(db: &Database, tenant: &str, token: &str, at: i64) -> Result<Option<i64>> {
    if !well_formed(token) {
        return Ok(None);
    }
    let hash = digest(token);
    let spent = sqlx::query(&db.sql("UPDATE dashboard_logins SET used_at=? WHERE tenant=? AND token_hash=? AND used_at=0 AND expires_at>=?"))
        .bind(at)
        .bind(tenant)
        .bind(&hash)
        .bind(at)
        .execute(&db.pool)
        .await?
        .rows_affected();
    if spent != 1 {
        return Ok(None);
    }
    Ok(sqlx::query_scalar(
        &db.sql("SELECT user_id FROM dashboard_logins WHERE tenant=? AND token_hash=?"),
    )
    .bind(tenant)
    .bind(&hash)
    .fetch_optional(&db.pool)
    .await?)
}

/// A session for `user`: the cookie's token.
pub async fn open(
    db: &Database,
    tenant: &str,
    user: i64,
    source: &str,
    agent: &str,
    days: i64,
    at: i64,
) -> Result<String> {
    let token = token();
    let agent: String = agent.chars().take(160).collect();
    sqlx::query(&db.sql("DELETE FROM dashboard_sessions WHERE tenant=? AND expires_at<?"))
        .bind(tenant)
        .bind(at)
        .execute(&db.pool)
        .await?;
    sqlx::query(&db.sql("INSERT INTO dashboard_sessions (tenant,token_hash,user_id,source,created_at,expires_at,last_seen_at,agent) VALUES (?,?,?,?,?,?,?,?)"))
        .bind(tenant)
        .bind(digest(&token))
        .bind(user)
        .bind(source)
        .bind(at)
        .bind(at + days * 86_400)
        .bind(at)
        .bind(agent)
        .execute(&db.pool)
        .await?;
    Ok(token)
}
/// Whose session a cookie's token is, while it lasts.
pub async fn session(db: &Database, tenant: &str, token: &str, at: i64) -> Result<Option<i64>> {
    if !well_formed(token) {
        return Ok(None);
    }
    let hash = digest(token);
    let row: Option<(i64, i64)> = sqlx::query_as(&db.sql(
        "SELECT user_id,last_seen_at FROM dashboard_sessions WHERE tenant=? AND token_hash=? AND expires_at>?",
    ))
    .bind(tenant)
    .bind(&hash)
    .bind(at)
    .fetch_optional(&db.pool)
    .await?;
    let Some((user, seen)) = row else {
        return Ok(None);
    };
    if at - seen >= 60 {
        sqlx::query(
            &db.sql("UPDATE dashboard_sessions SET last_seen_at=? WHERE tenant=? AND token_hash=?"),
        )
        .bind(at)
        .bind(tenant)
        .bind(&hash)
        .execute(&db.pool)
        .await?;
    }
    Ok(Some(user))
}
/// End one session.
pub async fn close(db: &Database, tenant: &str, token: &str) -> Result<()> {
    sqlx::query(&db.sql("DELETE FROM dashboard_sessions WHERE tenant=? AND token_hash=?"))
        .bind(tenant)
        .bind(digest(token))
        .execute(&db.pool)
        .await?;
    Ok(())
}
/// End every session of `user`; how many there were.
pub async fn close_all(db: &Database, tenant: &str, user: i64) -> Result<u64> {
    Ok(
        sqlx::query(&db.sql("DELETE FROM dashboard_sessions WHERE tenant=? AND user_id=?"))
            .bind(tenant)
            .bind(user)
            .execute(&db.pool)
            .await?
            .rows_affected(),
    )
}

/// The account Telegram's login widget signed, checked as Telegram's
/// documentation says: every field but `hash`, sorted, `key=value` lines,
/// HMAC-SHA256 with the SHA-256 of the bot's token as the key; signed within
/// `WIDGET_MAX_AGE`.
pub fn check_widget(secret: &[u8; 32], fields: &Map<String, Value>, at: i64) -> Result<User> {
    let hash = fields
        .get("hash")
        .and_then(Value::as_str)
        .context("missing hash")?;
    let mut lines: Vec<String> = vec![];
    for (key, value) in fields {
        if key == "hash" {
            continue;
        }
        anyhow::ensure!(
            !key.is_empty() && key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
            "invalid field"
        );
        let value = match value {
            Value::String(text) => text.clone(),
            Value::Number(number) => number.to_string(),
            Value::Bool(flag) => flag.to_string(),
            _ => anyhow::bail!("invalid field"),
        };
        lines.push(format!("{key}={value}"));
    }
    lines.sort();
    let signed = hmac_sha256(secret, lines.join("\n").as_bytes());
    let expected: String = signed.iter().map(|b| format!("{b:02x}")).collect();
    anyhow::ensure!(
        expected.len() == hash.len()
            && expected
                .bytes()
                .zip(hash.bytes())
                .fold(0u8, |d, (a, b)| d | (a ^ b))
                == 0,
        "signature mismatch"
    );
    let date = fields
        .get("auth_date")
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
        .context("missing auth_date")?;
    anyhow::ensure!(
        date <= at + CLOCK_SKEW && at - date <= WIDGET_MAX_AGE,
        "login expired"
    );
    let id = fields
        .get("id")
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
        .filter(|id| *id > 0)
        .context("missing id")?;
    let text = |key: &str| {
        fields
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    Ok(User {
        id,
        is_bot: false,
        first_name: text("first_name"),
        last_name: text("last_name"),
        username: text("username"),
        ..User::default()
    })
}
/// The key Telegram's login widget signs with: SHA-256 of the bot's token.
pub fn widget_secret(bot_token: &str) -> [u8; 32] {
    Sha256::digest(bot_token.trim().as_bytes()).into()
}

/// `/web` in the private chat: a sign-in link for the page (`/web off`:
/// every one of the sender's sessions ends). Elsewhere, nothing.
pub async fn command(
    engine: &Engine,
    message: &Message,
    user: &User,
    language: &str,
    at: i64,
) -> Result<Vec<Effect>> {
    if message.chat.kind != "private" || message.chat.id != user.id {
        return Ok(vec![]);
    }
    let t = |tw, cn, en| lang::choose(language, tw, cn, en);
    let reply = |text: &str| -> Result<Vec<Effect>> {
        let mut effect = Effect::message(user.id, text);
        crate::bot::ui::mark_hint(&mut effect);
        Ok(vec![effect])
    };
    let Some(config) = super::global().filter(|c| c.tenant == engine.tenant) else {
        return reply(t(
            "這台機器人沒有開網頁後台。",
            "这台机器人没有开网页后台。",
            "This bot has no web dashboard.",
        ));
    };
    if !super::ready() {
        return reply(t(
            "網頁後台暫時打不開，請稍後再試。",
            "网页后台暂时打不开，请稍后再试。",
            "The web dashboard is not up right now; try again later.",
        ));
    }
    let argument = message.text();
    let argument = argument.split_whitespace().nth(1).unwrap_or("");
    if argument.eq_ignore_ascii_case("off") {
        let ended = close_all(&engine.db, &engine.tenant, user.id).await?;
        tracing::info!(
            user = user.id,
            ended,
            "dashboard sessions ended by /web off"
        );
        return reply(&match language {
            "zh-TW" => format!("已登出網頁後台的所有裝置（{ended} 個）。"),
            "en" => format!("Signed out of the web dashboard everywhere ({ended})."),
            _ => format!("已登出网页后台的所有设备（{ended} 个）。"),
        });
    }
    let Some(token) = issue(&engine.db, &engine.tenant, user.id, at).await? else {
        return reply(t(
            "登入連結要得太頻繁了，請過幾分鐘再試。",
            "登录链接要得太频繁了，请过几分钟再试。",
            "Too many sign-in links; try again in a few minutes.",
        ));
    };
    tracing::info!(user = user.id, "dashboard sign-in link issued");
    Ok(vec![link_message(config, user.id, &token, language)?])
}
/// The sign-in link's message: the link in a button (and one that copies
/// it), removed when it stops working.
pub fn link_message(config: &Config, user: i64, token: &str, language: &str) -> Result<Effect> {
    let t = |tw, cn, en| lang::choose(language, tw, cn, en);
    let link = format!("{}/login#t={token}", config.public_url);
    let minutes = LINK_SECONDS / 60;
    let text = match language {
        "zh-TW" => format!(
            "🌐 <b>網頁後台</b>\n\n按「打開網頁後台」用瀏覽器登入，{minutes} 分鐘內有效、只能用一次。\n\n⚠️ 拿到這個連結的人能以你的身分操作機器人，不要轉給別人。\n要讓所有裝置登出，傳 /web off。"
        ),
        "en" => format!(
            "🌐 <b>Web dashboard</b>\n\nTap \"Open the dashboard\" to sign in in your browser. The link works once, within {minutes} minutes.\n\n⚠️ Whoever has this link can operate the bot as you; do not pass it on.\nTo sign out everywhere, send /web off."
        ),
        _ => format!(
            "🌐 <b>网页后台</b>\n\n按「打开网页后台」用浏览器登录，{minutes} 分钟内有效、只能用一次。\n\n⚠️ 拿到这个链接的人能以你的身份操作机器人，不要转给别人。\n要让所有设备登出，发 /web off。"
        ),
    };
    let mut effect = Effect::new(
        "sendMessage",
        json!({
            "chat_id": user,
            "text": text,
            "parse_mode": "HTML",
            "link_preview_options": {"is_disabled": true},
            "reply_markup": {"inline_keyboard": [
                [{"text": t("🌐 打開網頁後台", "🌐 打开网页后台", "🌐 Open the dashboard"), "url": link}],
                [{"text": t("📋 複製連結", "📋 复制链接", "📋 Copy the link"), "copy_text": {"text": link}}],
            ]},
        }),
    );
    AfterSend {
        delete_after: LINK_SECONDS,
        ..Default::default()
    }
    .attach(&mut effect)?;
    Ok(effect)
}
