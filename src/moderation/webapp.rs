//! 入群驗證 WebApp 模式 (步驟 9; 09-28 業主電話確認要做, 使用者「做完整，沒設網址
//! 時鎖住」): a Telegram Mini App page, opened from the member's private chat
//! (or straight from the group's notice with a Mini App short name), where
//! they hold a button; the answer counts only with the data Telegram signed
//! with this bot's token (`check_init_data`). The deployment serves the page
//! host-local (WEBAPP_BIND) behind a public HTTPS address (WEBAPP_URL: a
//! reverse proxy or a Cloudflare Tunnel); without one, or when the port
//! cannot be taken, the mode is locked on the page and a newcomer gets a sum
//! instead (`auth::plan`). The challenge itself lives in `moderation::auth`.
use crate::{
    bot::{engine::Engine, lang, ui},
    config::optional,
    content::migration,
    db::{now, now_millis},
    moderation::auth,
};
use anyhow::{Context, Result, bail, ensure};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequest, Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    net::SocketAddr,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Notify, Semaphore};

/// How long the data Telegram signed for a page stays good (`auth_date`).
pub const INIT_DATA_MAX_AGE: i64 = 3600;
/// How far ahead of this host's clock a signature may be dated.
const CLOCK_SKEW: i64 = 60;
/// The largest answer the page may post, and how long judging it may take.
pub const BODY_LIMIT: usize = 8 * 1024;
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);
/// Answers judged at once over HTTP, and how soon after one a member's next
/// is judged (審查 09-29: the page's answers share the bot's database).
pub const ANSWER_SLOTS: usize = 2;
pub const ANSWER_GAP_MS: i64 = 1000;
/// Members paced at once; more in one `ANSWER_GAP_MS` are told busy.
const PACED_MEMBERS: usize = 4096;
/// How long answers still being judged may hold up the service's stop.
pub const STOP_GRACE: Duration = Duration::from_secs(12);
/// Where the page is, under WEBAPP_URL (and under its path, if it has one).
pub const PAGE_PATH: &str = "/webapp/verify";
const PAGE: &str = include_str!("../../assets/webapp/verify.html");
const SCRIPT: &str = include_str!("../../assets/webapp/verify.js");
/// Its own script and Telegram's, its own inline style, answers to itself.
const CSP: &str = "default-src 'none'; script-src 'self' https://telegram.org; style-src 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'";
/// The page's words (`ui.json`), handed to it in every language.
const TEXTS: [&str; 10] = [
    "webapp.title",
    "webapp.hint",
    "webapp.hold",
    "webapp.sending",
    "webapp.done",
    "webapp.expired",
    "webapp.failed",
    "webapp.outside",
    "webapp.busy",
    "webapp.mismatch",
];
const LANGUAGES: [&str; 3] = ["zh-TW", "zh-CN", "en"];

/// The deployment's WebApp: the public address the page opens at, the
/// host-local one it is served from, the Mini App's short name (BotFather
/// /newapp; optional) and the key Telegram's signatures are checked with.
/// The key is derived from BOT_TOKEN, which is not kept.
#[derive(Clone)]
pub struct Config {
    /// No trailing slash; may carry a path.
    pub public_url: String,
    pub bind: SocketAddr,
    pub short_name: Option<String>,
    secret: [u8; 32],
}
impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("public_url", &self.public_url)
            .field("bind", &self.bind)
            .field("short_name", &self.short_name)
            .finish_non_exhaustive()
    }
}
impl Config {
    /// WEBAPP_URL: https (http only on this host, for tests), without
    /// credentials, query or fragment, its path (if any) of plain segments.
    /// WEBAPP_BIND: a host-local address.
    /// WEBAPP_SHORT_NAME: 3 to 30 letters, digits or underscores.
    pub fn parse(
        public_url: &str,
        bind: &str,
        short_name: Option<&str>,
        bot_token: &str,
    ) -> Result<Self> {
        let url = url::Url::parse(public_url.trim()).context("invalid WEBAPP_URL")?;
        let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        ensure!(
            url.scheme() == "https" || (url.scheme() == "http" && loopback),
            "WEBAPP_URL must use https"
        );
        ensure!(
            url.host_str().is_some_and(|h| !h.is_empty()),
            "WEBAPP_URL needs a host"
        );
        ensure!(
            url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "WEBAPP_URL may not contain credentials, query or fragment"
        );
        // Its path becomes the page's route, where a segment starting with
        // `:` or `*` would stop the program (審查 09-29): plain ones only.
        ensure!(
            url.path()
                .trim_end_matches('/')
                .split('/')
                .skip(1)
                .all(|segment| !segment.is_empty()
                    && segment
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._~-".contains(&b))),
            "WEBAPP_URL path may only use letters, digits and . _ ~ -"
        );
        let bind: SocketAddr = bind.trim().parse().context("invalid WEBAPP_BIND")?;
        ensure!(bind.ip().is_loopback(), "WEBAPP_BIND must be host-local");
        let short_name = short_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if let Some(name) = &short_name {
            ensure!(
                (3..=30).contains(&name.len())
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                "WEBAPP_SHORT_NAME must be 3 to 30 letters, digits or underscores"
            );
        }
        let token = bot_token.trim();
        ensure!(!token.is_empty(), "WebApp verification requires BOT_TOKEN");
        Ok(Self {
            public_url: url.as_str().trim_end_matches('/').to_owned(),
            bind,
            short_name,
            secret: hmac_sha256(b"WebAppData", token.as_bytes()),
        })
    }
    /// From the environment; `None` without WEBAPP_URL (the mode is off).
    pub fn from_env() -> Result<Option<Self>> {
        let Some(public_url) = optional("WEBAPP_URL") else {
            if optional("WEBAPP_BIND").is_some() {
                tracing::warn!("WEBAPP_BIND without WEBAPP_URL; WebApp verification stays off");
            }
            return Ok(None);
        };
        let bind = optional("WEBAPP_BIND").context("WEBAPP_URL requires WEBAPP_BIND")?;
        let token = optional("BOT_TOKEN").context("WebApp verification requires BOT_TOKEN")?;
        let config = Self::parse(
            &public_url,
            &bind,
            optional("WEBAPP_SHORT_NAME").as_deref(),
            &token,
        )?;
        let health: Option<SocketAddr> = std::env::var("HEALTH_BIND")
            .unwrap_or_else(|_| "127.0.0.1:8787".into())
            .parse()
            .ok();
        ensure!(
            health.is_none_or(|h| h.port() != config.bind.port()),
            "WEBAPP_BIND must differ from HEALTH_BIND"
        );
        Ok(Some(config))
    }
    /// The path the page is served at: WEBAPP_URL's own, then `PAGE_PATH`.
    pub fn page_path(&self) -> String {
        let prefix = url::Url::parse(&self.public_url)
            .map(|u| u.path().trim_end_matches('/').to_owned())
            .unwrap_or_default();
        format!("{prefix}{PAGE_PATH}")
    }
    /// The page for one challenge, in the member's language.
    pub fn page_url(&self, chat: i64, nonce: &str, language: &str) -> String {
        let language = if LANGUAGES.contains(&language) {
            language
        } else {
            ""
        };
        format!(
            "{}{PAGE_PATH}?c={chat}&n={nonce}&l={language}",
            self.public_url
        )
    }
    /// With a Mini App short name, the group notice's button opens the page
    /// at once (a Direct Link; the challenge rides in the signed start
    /// parameter), without going through the private chat first.
    pub fn direct_link(&self, username: &str, chat: i64, nonce: &str) -> Option<String> {
        let short = self.short_name.as_ref()?;
        (!username.is_empty()).then(|| {
            format!(
                "https://t.me/{username}/{short}?startapp={}",
                auth::link_payload(chat, nonce)
            )
        })
    }
}
static GLOBAL: OnceLock<Option<Config>> = OnceLock::new();
/// Set once the page's port is taken (`runtime::serve`).
static READY: AtomicBool = AtomicBool::new(false);
/// Process-wide configuration, read from the environment on first use; set
/// wrong, the mode stays off and the bot starts anyway.
pub fn global() -> Option<&'static Config> {
    GLOBAL
        .get_or_init(|| {
            Config::from_env().unwrap_or_else(|e| {
                tracing::error!(error=%e, "WebApp configuration rejected; WebApp verification disabled");
                None
            })
        })
        .as_ref()
}
/// Install a configuration explicitly (tests, or before the first use).
pub fn set_global(config: Option<Config>) -> bool {
    GLOBAL.set(config).is_ok()
}
/// The deployment's WebApp while its page can be opened: configured, and
/// its port taken (and not lost since).
pub fn served() -> Option<&'static Config> {
    if READY.load(Ordering::SeqCst) {
        global()
    } else {
        None
    }
}
/// The page can be opened (`served`).
pub fn available() -> bool {
    served().is_some()
}
pub fn set_ready(ready: bool) {
    READY.store(ready, Ordering::SeqCst);
}

/// HMAC-SHA256 (RFC 2104), on the `sha2` the bot already has.
pub fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut block = [0u8; BLOCK];
    if key.len() > BLOCK {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let inner = Sha256::new()
        .chain_update(block.map(|b| b ^ 0x36))
        .chain_update(message)
        .finalize();
    Sha256::new()
        .chain_update(block.map(|b| b ^ 0x5c))
        .chain_update(inner)
        .finalize()
        .into()
}
/// Equal bytes, compared in the same time whatever differs.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}
fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}
/// What Telegram vouches for: who opened the page, and the Direct Link's
/// start parameter when it was opened by one.
#[derive(Clone, Debug, PartialEq)]
pub struct InitData {
    pub user: i64,
    pub start_param: Option<String>,
    pub auth_date: i64,
}
/// Telegram.WebApp.initData, checked as Telegram's Mini App documentation
/// says: every field but `hash` (`signature` included), decoded, sorted by
/// name as `name=value` lines, signed with HMAC-SHA256 under the key
/// HMAC-SHA256("WebAppData", bot token) (`secret`); `hash` is that
/// signature in hex. Signed within `INIT_DATA_MAX_AGE` of `at`. The errors
/// never repeat the data.
pub fn check_init_data(secret: &[u8; 32], init_data: &str, at: i64) -> Result<InitData> {
    let mut fields = BTreeMap::new();
    for (name, value) in url::form_urlencoded::parse(init_data.as_bytes()) {
        ensure!(
            fields
                .insert(name.into_owned(), value.into_owned())
                .is_none(),
            "init data repeats a field"
        );
    }
    let hash = fields.remove("hash").context("init data without a hash")?;
    let hash = unhex(&hash).context("init data hash is not hex")?;
    let check: Vec<String> = fields.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let signed = hmac_sha256(secret, check.join("\n").as_bytes());
    ensure!(same(&signed, &hash), "init data signature does not match");
    let auth_date: i64 = fields
        .get("auth_date")
        .context("init data without auth_date")?
        .parse()
        .context("init data auth_date is not a number")?;
    ensure!(at - auth_date <= INIT_DATA_MAX_AGE, "init data too old");
    ensure!(auth_date - at <= CLOCK_SKEW, "init data dated ahead");
    let user: Value = serde_json::from_str(fields.get("user").context("init data without a user")?)
        .context("init data user is not JSON")?;
    let Some(user) = user["id"].as_i64().filter(|id| *id > 0) else {
        bail!("init data user without an id");
    };
    Ok(InitData {
        user,
        start_param: fields.get("start_param").cloned(),
        auth_date,
    })
}

/// What a page's answer came to, as the page is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    /// Not signed by Telegram for this bot, or too old.
    Invalid,
    /// Signed, but naming no challenge.
    Mismatch,
    /// No such challenge waiting for this member: someone else's, ended
    /// otherwise, timed out, or not a WebApp one (one this member passed
    /// already says `Passed` again).
    Expired,
    /// Not judged in time, the store failed, or too many answers at once:
    /// try again.
    Busy,
}
impl Outcome {
    pub fn code(self) -> &'static str {
        match self {
            Outcome::Passed => "ok",
            Outcome::Invalid => "invalid",
            Outcome::Mismatch => "mismatch",
            Outcome::Expired => "expired",
            Outcome::Busy => "busy",
        }
    }
    fn status(self) -> StatusCode {
        match self {
            Outcome::Passed => StatusCode::OK,
            Outcome::Invalid => StatusCode::FORBIDDEN,
            Outcome::Mismatch => StatusCode::BAD_REQUEST,
            Outcome::Expired => StatusCode::GONE,
            Outcome::Busy => StatusCode::SERVICE_UNAVAILABLE,
        }
    }
}
/// `init`'s member finished the page of their challenge `nonce` in `chat`:
/// passed when it is theirs, a WebApp one, still waiting and in time (or
/// passed already by this very page, its reply lost). The release and the
/// private confirmation are those of any other mode (`auth::pass`).
pub async fn submit(
    engine: &Engine,
    init: &InitData,
    chat: i64,
    nonce: &str,
    at: i64,
) -> Result<Outcome> {
    let _guard = engine.gate.read().await;
    // A link from before the group became a supergroup.
    let chat = migration::resolve(&engine.db, &engine.tenant, chat).await?;
    // Outside the deployment's scope, or held by its upgrade: nothing to
    // pass. A store that fails to say is busy, not an ending (審查 09-29).
    if !engine.access.chat(chat) || migration::blocked(&engine.db, &engine.tenant, chat).await? {
        return Ok(Outcome::Expired);
    }
    let scope = engine.scope(chat);
    let (language, _) = engine.db.preferences(&engine.tenant, init.user).await?;
    Ok(
        match auth::pass(
            &engine.db,
            &scope,
            init.user,
            nonce,
            auth::Mode::WebApp,
            "webapp",
            &language,
            at,
        )
        .await?
        {
            auth::Passing::Now => {
                tracing::info!(user = init.user, chat, "WebApp verification passed");
                Outcome::Passed
            }
            auth::Passing::Already => Outcome::Passed,
            auth::Passing::Not => Outcome::Expired,
        },
    )
}
/// Whose answer, to which challenge: the data Telegram signed, and the
/// challenge its Direct Link's signed start parameter names, else the one
/// the page's address named (`c`, `n`). Refusals are logged only when
/// debugging, as anyone can post them (審查 09-29).
fn claim(
    config: &Config,
    init_data: &str,
    chat: &str,
    nonce: &str,
    at: i64,
) -> Result<(InitData, i64, String), Outcome> {
    let init = match check_init_data(&config.secret, init_data, at) {
        Ok(init) => init,
        Err(error) => {
            tracing::debug!(reason = %error, "WebApp verification answer refused");
            return Err(Outcome::Invalid);
        }
    };
    let target = match &init.start_param {
        Some(param) => param
            .strip_prefix("v_")
            .and_then(auth::link_target)
            .map(|(chat, nonce)| (chat, nonce.to_owned())),
        None => auth::link_target(&format!("{chat}_{nonce}")).map(|(chat, _)| (chat, nonce.into())),
    };
    let Some((chat, nonce)) = target else {
        return Err(Outcome::Mismatch);
    };
    Ok((init, chat, nonce))
}
/// `submit`, as the page is told; a failure is busy.
async fn settle(engine: &Engine, init: &InitData, chat: i64, nonce: &str, at: i64) -> Outcome {
    match submit(engine, init, chat, nonce, at).await {
        Ok(outcome) => {
            tracing::debug!(
                user = init.user,
                chat,
                code = outcome.code(),
                "WebApp verification answer"
            );
            outcome
        }
        Err(error) => {
            tracing::warn!(error = %error, "WebApp verification answer failed");
            Outcome::Busy
        }
    }
}
/// A page's answer as posted: the signed data, and the challenge its address
/// named (`c`, `n`); a Direct Link's signed start parameter names it instead.
/// The signed data never reaches the log. (Over HTTP, `router` paces and
/// bounds the answers first.)
pub async fn respond(
    engine: &Engine,
    init_data: &str,
    chat: &str,
    nonce: &str,
    at: i64,
) -> Outcome {
    let Some(config) = global() else {
        return Outcome::Busy;
    };
    match claim(config, init_data, chat, nonce, at) {
        Ok((init, chat, nonce)) => settle(engine, &init, chat, &nonce, at).await,
        Err(outcome) => outcome,
    }
}

/// When each member last had an answer judged (milliseconds), for
/// `ANSWER_GAP_MS`; at most `PACED_MEMBERS` at once.
#[derive(Default)]
struct Pace(Mutex<HashMap<i64, i64>>);
impl Pace {
    /// Whether `user` may have an answer judged at `at_ms`, noted if so.
    fn admit(&self, user: i64, at_ms: i64) -> bool {
        let mut last = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if last
            .get(&user)
            .is_some_and(|then| at_ms - then < ANSWER_GAP_MS)
        {
            return false;
        }
        if last.len() >= PACED_MEMBERS {
            last.retain(|_, then| at_ms - *then < ANSWER_GAP_MS);
            if last.len() >= PACED_MEMBERS {
                return false;
            }
        }
        last.insert(user, at_ms);
        true
    }
}

/// The page with its words in every language and the deployment's default
/// one, for its script to pick from.
pub fn page() -> String {
    let default = lang::default_language();
    let texts: serde_json::Map<String, Value> = LANGUAGES
        .iter()
        .map(|language| {
            let words: serde_json::Map<String, Value> = TEXTS
                .iter()
                .map(|key| {
                    (
                        key.trim_start_matches("webapp.").to_owned(),
                        json!(ui::text(language, key)),
                    )
                })
                .collect();
            ((*language).to_owned(), Value::Object(words))
        })
        .collect();
    let data = json!({"default":default,"texts":texts}).to_string();
    // Inside <script>: nothing in it may close the element.
    PAGE.replace("{{DATA}}", &data.replace('<', "\\u003c"))
        .replace(
            "{{TITLE}}",
            &lang::escape_html(&ui::text(&default, "webapp.title")),
        )
}
#[derive(Clone)]
struct Site {
    engine: Engine,
    /// The job runner's: the release goes out at once.
    wake: Arc<Notify>,
    /// `ANSWER_SLOTS` answers judged at once, each member's paced.
    slots: Arc<Semaphore>,
    pace: Arc<Pace>,
}
#[derive(Deserialize)]
struct Answer {
    init_data: String,
    #[serde(default)]
    chat: String,
    #[serde(default)]
    nonce: String,
}
async fn show_page() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CONTENT_SECURITY_POLICY, CSP),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::REFERRER_POLICY, "no-referrer"),
        ],
        page(),
    )
}
async fn show_script() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        SCRIPT,
    )
}
fn reply(outcome: Outcome) -> Response {
    (
        outcome.status(),
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"ok":outcome == Outcome::Passed,"code":outcome.code()})),
    )
        .into_response()
}
/// Anyone can open a Mini App and post its signed data again for an hour,
/// and every judged answer takes the bot's own database (審查 09-29): the
/// body is read within `ANSWER_TIMEOUT` (a slow sender holds nothing), only
/// signed answers reach the database, each member's a second apart
/// (`ANSWER_GAP_MS`) and `ANSWER_SLOTS` at once; the rest are told busy.
async fn answer(State(site): State<Site>, request: Request) -> Response {
    let answer = match tokio::time::timeout(
        ANSWER_TIMEOUT,
        Json::<Answer>::from_request(request, &()),
    )
    .await
    {
        Ok(Ok(Json(answer))) => answer,
        Ok(Err(rejection)) => return rejection.into_response(),
        Err(_) => return reply(Outcome::Busy),
    };
    let Some(config) = global() else {
        return reply(Outcome::Busy);
    };
    let at = now();
    let (init, chat, nonce) =
        match claim(config, &answer.init_data, &answer.chat, &answer.nonce, at) {
            Ok(claimed) => claimed,
            Err(outcome) => return reply(outcome),
        };
    let slot = if site.pace.admit(init.user, now_millis()) {
        site.slots.clone().try_acquire_owned().ok()
    } else {
        None
    };
    let Some(_slot) = slot else {
        tracing::debug!(user = init.user, "WebApp verification answer turned away");
        return reply(Outcome::Busy);
    };
    let outcome = tokio::time::timeout(
        ANSWER_TIMEOUT,
        settle(&site.engine, &init, chat, &nonce, at),
    )
    .await
    .unwrap_or_else(|_| {
        tracing::warn!("WebApp verification answer timed out");
        Outcome::Busy
    });
    if outcome == Outcome::Passed {
        site.wake.notify_one();
    }
    reply(outcome)
}
/// The page (GET), its script and its answer (POST, at most `BODY_LIMIT`,
/// read and judged within `ANSWER_TIMEOUT` each, paced), at
/// `Config::page_path`.
pub fn router(engine: Engine, wake: Arc<Notify>) -> Router {
    let path = global()
        .map(Config::page_path)
        .unwrap_or_else(|| PAGE_PATH.to_owned());
    Router::new()
        .route(&path, get(show_page).post(answer))
        .route(&format!("{path}.js"), get(show_script))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .with_state(Site {
            engine,
            wake,
            slots: Arc::new(Semaphore::new(ANSWER_SLOTS)),
            pace: Arc::default(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
    /// `fields` signed as Telegram signs them, url-encoded.
    fn signed(secret: &[u8; 32], fields: &[(&str, &str)]) -> String {
        let mut sorted = fields.to_vec();
        sorted.sort();
        let check: Vec<String> = sorted.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let hash = hex(&hmac_sha256(secret, check.join("\n").as_bytes()));
        url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(fields)
            .append_pair("hash", &hash)
            .finish()
    }

    #[test]
    fn hmac_and_init_data_checks() {
        // RFC 4231 test cases 2 and 6 (a key longer than the block).
        assert_eq!(
            hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert_eq!(
            hex(&hmac_sha256(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
        let config = Config::parse(
            "https://verify.example.com/gouer/",
            "127.0.0.1:18788",
            Some("verify"),
            "123456:ABCDEFGHIJKLMNOPQRSTUVWXYZ",
        )
        .unwrap();
        assert_eq!(
            config.secret,
            hmac_sha256(b"WebAppData", b"123456:ABCDEFGHIJKLMNOPQRSTUVWXYZ")
        );
        // The token itself is kept nowhere.
        assert!(!format!("{config:?}").contains("ABCDEFGH"));
        assert_eq!(config.page_path(), "/gouer/webapp/verify");
        assert_eq!(
            config.page_url(-1001, "abc123", "zh-CN"),
            "https://verify.example.com/gouer/webapp/verify?c=-1001&n=abc123&l=zh-CN"
        );
        assert_eq!(
            config.direct_link("test_bot", -1001, "abc123").as_deref(),
            Some("https://t.me/test_bot/verify?startapp=v_-1001_abc123")
        );
        let at = 1_800_000_000;
        let user = r#"{"id":42,"first_name":"New","language_code":"zh-hans"}"#;
        let date = at.to_string();
        let fields = [
            ("auth_date", date.as_str()),
            ("query_id", "AAE"),
            ("signature", "c2lnbmVk"),
            ("start_param", "v_-1001_abc123"),
            ("user", user),
        ];
        let good = signed(&config.secret, &fields);
        let init = check_init_data(&config.secret, &good, at + 10).unwrap();
        assert_eq!(
            init,
            InitData {
                user: 42,
                start_param: Some("v_-1001_abc123".into()),
                auth_date: at,
            }
        );
        // `signature` is signed too: without it the hash no longer matches.
        let unsigned = good.replace("&signature=c2lnbmVk", "");
        assert!(check_init_data(&config.secret, &unsigned, at).is_err());
        // Another user, another bot's key, no hash, a repeated field.
        let tampered = good.replace("%22id%22%3A42", "%22id%22%3A43");
        assert_ne!(tampered, good);
        assert!(check_init_data(&config.secret, &tampered, at).is_err());
        let other = hmac_sha256(b"WebAppData", b"654321:ZYXWVUTSRQPONMLKJIHGFEDCBA");
        assert!(check_init_data(&other, &good, at).is_err());
        let hashless = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(fields)
            .finish();
        let error = check_init_data(&config.secret, &hashless, at).unwrap_err();
        assert!(error.to_string().contains("without a hash"));
        assert!(!error.to_string().contains("first_name"));
        let repeated = format!("{good}&auth_date={at}");
        assert!(
            check_init_data(&config.secret, &repeated, at)
                .unwrap_err()
                .to_string()
                .contains("repeats")
        );
        // Signed an hour ago is still good; longer is not, nor well ahead.
        assert!(check_init_data(&config.secret, &good, at + INIT_DATA_MAX_AGE).is_ok());
        assert!(check_init_data(&config.secret, &good, at + INIT_DATA_MAX_AGE + 1).is_err());
        assert!(check_init_data(&config.secret, &good, at - CLOCK_SKEW).is_ok());
        assert!(check_init_data(&config.secret, &good, at - CLOCK_SKEW - 1).is_err());
        // Signed, but without a user to pass.
        let anonymous = signed(&config.secret, &[("auth_date", date.as_str())]);
        assert!(check_init_data(&config.secret, &anonymous, at).is_err());
        // What the deployment may configure.
        let parse = |url: &str, bind: &str, short: Option<&str>| {
            Config::parse(url, bind, short, "123456:ABCDEFGHIJKLMNOPQRSTUVWXYZ")
        };
        assert!(parse("https://verify.example.com", "127.0.0.1:18788", None).is_ok());
        assert!(parse("http://127.0.0.1:9000", "127.0.0.1:0", None).is_ok());
        for (url, bind, short) in [
            ("http://verify.example.com", "127.0.0.1:18788", None),
            (
                "https://user:pw@verify.example.com",
                "127.0.0.1:18788",
                None,
            ),
            ("https://verify.example.com/?x=1", "127.0.0.1:18788", None),
            ("https://verify.example.com/#x", "127.0.0.1:18788", None),
            ("https://verify.example.com", "0.0.0.0:18788", None),
            ("https://verify.example.com", "18788", None),
            (
                "https://verify.example.com",
                "127.0.0.1:18788",
                Some("no-dash"),
            ),
            ("https://verify.example.com", "127.0.0.1:18788", Some("ab")),
        ] {
            assert!(parse(url, bind, short).is_err(), "{url} {bind} {short:?}");
        }
        assert!(Config::parse("https://verify.example.com", "127.0.0.1:18788", None, " ").is_err());
    }

    /// WEBAPP_URL's path becomes the page's route, so only plain segments
    /// (letters, digits, `.` `_` `~` `-`) pass: the router stops the whole
    /// program on a segment starting with `:` or `*` (審查 09-29).
    #[test]
    fn webapp_url_paths_are_plain_and_always_routable() {
        let parse = |url: &str| {
            Config::parse(
                url,
                "127.0.0.1:18788",
                None,
                "123456:ABCDEFGHIJKLMNOPQRSTUVWXYZ",
            )
        };
        for url in [
            "https://verify.example.com",
            "https://verify.example.com/",
            "https://verify.example.com/gouer",
            "https://verify.example.com/gouer/",
            "https://verify.example.com/a.b/c~d-e_f",
        ] {
            let path = parse(url).unwrap().page_path();
            // Routed as the service routes it: never a panic.
            let _ = Router::<()>::new()
                .route(&path, get(|| async {}))
                .route(&format!("{path}.js"), get(|| async {}));
        }
        for url in [
            "https://verify.example.com/:v",
            "https://verify.example.com/gouer/*x",
            "https://verify.example.com/a%20b",
            "https://verify.example.com/{x}",
            "https://verify.example.com//gouer",
        ] {
            assert!(parse(url).is_err(), "{url}");
        }
    }

    /// One answer a second per member is judged (a member pressing again
    /// after a busy reply holds the button two seconds first); a second's
    /// worth of too many members turns the rest away until it passes.
    #[test]
    fn answers_are_paced_per_member() {
        let pace = Pace::default();
        assert!(pace.admit(1, 10_000));
        assert!(!pace.admit(1, 10_999));
        assert!(pace.admit(2, 10_999));
        assert!(pace.admit(1, 11_000));
        let full = Pace::default();
        for user in 0..PACED_MEMBERS as i64 {
            assert!(full.admit(100 + user, 20_000));
        }
        assert!(!full.admit(1, 20_500));
        assert!(full.admit(1, 21_000));
        assert_eq!(full.0.lock().unwrap().len(), 1);
    }

    /// A WebApp challenge's private question offers the page only while it
    /// is served: configured but its port not taken (or lost since), the
    /// member is told instead of given a button that leads nowhere (審查
    /// 09-29). The only test in this binary that sets the process-wide
    /// configuration.
    #[test]
    fn the_page_is_offered_only_while_served() {
        set_global(Some(
            Config::parse(
                "https://verify.example.com",
                "127.0.0.1:18788",
                Some("verify"),
                "123456:ABCDEFGHIJKLMNOPQRSTUVWXYZ",
            )
            .unwrap(),
        ));
        assert!(global().is_some());
        let c: auth::Challenge = serde_json::from_value(json!({"nonce":"abc123abc123",
            "user":42,"destination":42,"join_request":false,"correct":0,"expires":1_800_000_120i64,
            "original_permissions":{},"timeout_ban":false,"mode":"webapp"}))
        .unwrap();
        let ask = || auth::private_content(-1001, &c, "Group", "zh-CN", 1_800_000_000).unwrap();
        set_ready(false);
        assert!(!available());
        let told = ask();
        assert!(
            told.body["text"]
                .as_str()
                .unwrap()
                .contains("WebApp 验证页暂时无法使用"),
            "{told:?}"
        );
        assert!(!told.body.to_string().contains("web_app"));
        set_ready(true);
        let shown = ask();
        assert_eq!(
            shown.body["reply_markup"]["inline_keyboard"][0][0]["web_app"]["url"],
            "https://verify.example.com/webapp/verify?c=-1001&n=abc123abc123&l=zh-CN"
        );
        set_ready(false);
    }
}
