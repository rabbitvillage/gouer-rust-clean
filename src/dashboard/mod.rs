//! 網頁後台 (10-20, 1.1 補五十三; 10-21 原生改版, 1.1 補五十五): the bot's own
//! settings on a web page of their own. 10-20 the page mirrored the bot's
//! private chat; 10-21 (使用者要參考機器人那種「選群後左側功能選單、右側設定頁」) it
//! is native forms instead, and the page is another face, not another logic:
//! every change goes through the bot's own functions (`api`), with the same
//! checks of who may do what, the same refusals in the same words, and the
//! same effects in Telegram.
//!
//! - Signing in is Telegram's (`auth`): `/web` in the private chat, or
//!   Telegram's login widget once the domain is set with @BotFather.
//! - What the bot sends into the person's own Telegram chat meanwhile is in
//!   the page's notification drawer (`mirror`).
//! - The owners choose each button's color on the page (逐顆按鈕顏色,
//!   `bot::style`); Telegram shows it too.
//! - Served host-local (DASHBOARD_BIND) behind the public HTTPS address
//!   (DASHBOARD_URL, a reverse proxy); without DASHBOARD_URL it is off.
pub mod api;
pub mod auth;
pub mod media;
pub mod mirror;
pub mod shortcuts;

use crate::{
    bot::{engine::Engine, lang, standing},
    config::optional,
    db::now,
    model::User,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::Notify;

/// The largest request the page sends but a file, and the largest file.
pub const BODY_LIMIT: usize = 64 * 1024;
pub const UPLOAD_LIMIT: usize = 20 * 1024 * 1024;
/// How long the bot may take over one change from the page.
pub const ACTION_TIMEOUT: Duration = Duration::from_secs(40);
/// How long the service's stop waits for requests still running.
pub const STOP_GRACE: Duration = Duration::from_secs(12);
/// How long a session lasts unless DASHBOARD_SESSION_DAYS says otherwise.
pub const SESSION_DAYS: i64 = 7;
const PAGE: &str = include_str!("../../assets/dashboard/index.html");
const SCRIPT: &str = include_str!("../../assets/dashboard/app.js");
const STYLE: &str = include_str!("../../assets/dashboard/app.css");
const ICON: &str = include_str!("../../assets/dashboard/icon.svg");
const ICONS: &str = include_str!("../../assets/dashboard/icons.svg");
/// The page's menus and the settings pages' layout (`layout.json`).
pub const LAYOUT: &str = include_str!("../../assets/dashboard/layout.json");
/// Each area's page module and its styles (`pages/<area>.js|css`).
const PAGE_FILES: [(&str, &str); 14] = [
    (
        "settings.js",
        include_str!("../../assets/dashboard/pages/settings.js"),
    ),
    (
        "settings.css",
        include_str!("../../assets/dashboard/pages/settings.css"),
    ),
    (
        "content.js",
        include_str!("../../assets/dashboard/pages/content.js"),
    ),
    (
        "content.css",
        include_str!("../../assets/dashboard/pages/content.css"),
    ),
    (
        "engage.js",
        include_str!("../../assets/dashboard/pages/engage.js"),
    ),
    (
        "engage.css",
        include_str!("../../assets/dashboard/pages/engage.css"),
    ),
    (
        "cards.js",
        include_str!("../../assets/dashboard/pages/cards.js"),
    ),
    (
        "cards.css",
        include_str!("../../assets/dashboard/pages/cards.css"),
    ),
    (
        "members.js",
        include_str!("../../assets/dashboard/pages/members.js"),
    ),
    (
        "members.css",
        include_str!("../../assets/dashboard/pages/members.css"),
    ),
    (
        "admin.js",
        include_str!("../../assets/dashboard/pages/admin.js"),
    ),
    (
        "admin.css",
        include_str!("../../assets/dashboard/pages/admin.css"),
    ),
    (
        "private.js",
        include_str!("../../assets/dashboard/pages/private.js"),
    ),
    (
        "private.css",
        include_str!("../../assets/dashboard/pages/private.css"),
    ),
];

/// The deployment's dashboard.
#[derive(Clone)]
pub struct Config {
    /// `https://host` (http only on this host, for tests); no path.
    pub public_url: String,
    pub bind: SocketAddr,
    /// The bot it serves (TENANT_ID): the deployment's own, not its clones.
    pub tenant: String,
    /// Telegram's login widget on the sign-in page (DASHBOARD_LOGIN_WIDGET).
    pub widget: bool,
    pub session_days: i64,
    widget_secret: [u8; 32],
}
impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("public_url", &self.public_url)
            .field("bind", &self.bind)
            .field("tenant", &self.tenant)
            .field("widget", &self.widget)
            .field("session_days", &self.session_days)
            .finish_non_exhaustive()
    }
}
impl Config {
    /// DASHBOARD_URL: https (http only on this host, for tests), a host and
    /// nothing else. DASHBOARD_BIND: a host-local address.
    pub fn parse(
        public_url: &str,
        bind: &str,
        tenant: &str,
        widget: bool,
        session_days: i64,
        bot_token: &str,
    ) -> Result<Self> {
        let url = url::Url::parse(public_url.trim()).context("invalid DASHBOARD_URL")?;
        let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        ensure!(
            url.scheme() == "https" || (url.scheme() == "http" && loopback),
            "DASHBOARD_URL must use https"
        );
        ensure!(
            url.host_str().is_some_and(|h| !h.is_empty()),
            "DASHBOARD_URL needs a host"
        );
        ensure!(
            url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && url.path() == "/",
            "DASHBOARD_URL may not contain credentials, a path, a query or a fragment"
        );
        let bind: SocketAddr = bind.trim().parse().context("invalid DASHBOARD_BIND")?;
        ensure!(bind.ip().is_loopback(), "DASHBOARD_BIND must be host-local");
        ensure!(
            (1..=30).contains(&session_days),
            "DASHBOARD_SESSION_DAYS must be 1 to 30"
        );
        ensure!(
            !bot_token.trim().is_empty(),
            "the dashboard requires BOT_TOKEN"
        );
        Ok(Self {
            public_url: url.as_str().trim_end_matches('/').to_owned(),
            bind,
            tenant: tenant.to_owned(),
            widget,
            session_days,
            widget_secret: auth::widget_secret(bot_token),
        })
    }
    /// From the environment; `None` without DASHBOARD_URL (the dashboard is
    /// off).
    pub fn from_env() -> Result<Option<Self>> {
        let Some(public_url) = optional("DASHBOARD_URL") else {
            if optional("DASHBOARD_BIND").is_some() {
                tracing::warn!("DASHBOARD_BIND without DASHBOARD_URL; the dashboard stays off");
            }
            return Ok(None);
        };
        let bind = optional("DASHBOARD_BIND").context("DASHBOARD_URL requires DASHBOARD_BIND")?;
        let token = optional("BOT_TOKEN").context("the dashboard requires BOT_TOKEN")?;
        let widget = matches!(
            optional("DASHBOARD_LOGIN_WIDGET").as_deref(),
            Some("on" | "1" | "true" | "yes")
        );
        let days = match optional("DASHBOARD_SESSION_DAYS") {
            Some(days) => days
                .trim()
                .parse()
                .context("DASHBOARD_SESSION_DAYS must be a number")?,
            None => SESSION_DAYS,
        };
        let tenant = std::env::var("TENANT_ID").unwrap_or_else(|_| "main".into());
        let config = Self::parse(&public_url, &bind, &tenant, widget, days, &token)?;
        for (name, default) in [
            ("HEALTH_BIND", Some("127.0.0.1:8787")),
            ("WEBAPP_BIND", None),
        ] {
            let taken: Option<SocketAddr> = std::env::var(name)
                .ok()
                .or(default.map(str::to_owned))
                .and_then(|a| a.parse().ok());
            ensure!(
                taken.is_none_or(|a| a.port() != config.bind.port()),
                "DASHBOARD_BIND must differ from {name}"
            );
        }
        Ok(Some(config))
    }
    /// `scheme://host[:port]`, what a browser's Origin says for the page.
    pub fn origin(&self) -> &str {
        &self.public_url
    }
    fn secure(&self) -> bool {
        self.public_url.starts_with("https://")
    }
    fn cookie(&self) -> &'static str {
        if self.secure() {
            "__Host-gouer_dashboard"
        } else {
            "gouer_dashboard"
        }
    }
}
static GLOBAL: OnceLock<Option<Config>> = OnceLock::new();
static READY: AtomicBool = AtomicBool::new(false);
/// Process-wide configuration, read from the environment on first use; set
/// wrong, the dashboard stays off and the bot starts anyway.
pub fn global() -> Option<&'static Config> {
    GLOBAL
        .get_or_init(|| {
            Config::from_env().unwrap_or_else(|e| {
                tracing::error!(error=%e, "dashboard configuration rejected; the dashboard is off");
                None
            })
        })
        .as_ref()
}
/// Install a configuration explicitly (tests, or before the first use).
pub fn set_global(config: Option<Config>) -> bool {
    GLOBAL.set(config).is_ok()
}
pub fn set_ready(ready: bool) {
    READY.store(ready, Ordering::SeqCst);
}
/// Whether the page is up (configured, and its port taken).
pub fn ready() -> bool {
    READY.load(Ordering::SeqCst) && global().is_some()
}
/// Whether `tenant`'s bot has the dashboard: its `/web` works.
pub fn serves(tenant: &str) -> bool {
    global().is_some_and(|c| c.tenant == tenant)
}

/// `layout.json` as read.
pub fn layout() -> &'static Value {
    static PARSED: OnceLock<Value> = OnceLock::new();
    PARSED.get_or_init(|| {
        serde_json::from_str(LAYOUT).unwrap_or_else(|error| {
            tracing::error!(error=%error, "dashboard layout.json unreadable");
            Value::Null
        })
    })
}
/// Every page code `layout.json` names: its menus' items and its pages.
pub fn layout_pages() -> &'static HashSet<String> {
    static PAGES: OnceLock<HashSet<String>> = OnceLock::new();
    PAGES.get_or_init(|| {
        let layout = layout();
        let mut pages: HashSet<String> = layout["pages"]
            .as_object()
            .map(|p| p.keys().cloned().collect())
            .unwrap_or_default();
        for side in ["group", "channel", "account"] {
            for entry in layout["nav"][side].as_array().into_iter().flatten() {
                let items = entry["items"].as_array().cloned();
                for item in items.unwrap_or_else(|| vec![entry.clone()]) {
                    if let Some(page) = item["page"].as_str() {
                        pages.insert(page.to_owned());
                    }
                }
            }
        }
        pages
    })
}
/// A page the page can open (a pin may name it): one `layout.json` names,
/// any well-formed code while it names none.
pub fn page_known(page: &str) -> bool {
    let pages = layout_pages();
    shortcuts::valid_page(page) && (pages.is_empty() || pages.contains(page))
}

/// The page's server: the bot, the job runner's bell, the request limits,
/// and the files sent from the page awaiting their form.
pub struct Site {
    pub engine: Engine,
    pub wake: Arc<Notify>,
    pub config: Config,
    buckets: Mutex<HashMap<String, (f64, i64)>>,
    /// Widget logins already used (their signature, until it expires): each
    /// signs in once.
    widget_spent: Mutex<HashMap<String, i64>>,
    /// Files sent from the page by their token (`api::Upload`).
    pub(crate) uploads: Mutex<HashMap<String, api::Upload>>,
    /// The bot's name as Telegram shows it, once asked.
    bot_name: Mutex<Option<String>>,
}
impl Site {
    pub fn new(engine: Engine, wake: Arc<Notify>, config: Config) -> Self {
        Self {
            engine,
            wake,
            config,
            buckets: Mutex::default(),
            widget_spent: Mutex::default(),
            uploads: Mutex::default(),
            bot_name: Mutex::default(),
        }
    }
    /// A token bucket per key: `rate` a second, at most `burst` at once.
    pub(crate) fn allow(&self, key: &str, rate: f64, burst: f64) -> bool {
        let mut buckets = self.buckets.lock().unwrap_or_else(|p| p.into_inner());
        let at = crate::db::now_millis();
        if buckets.len() > 4096 {
            buckets.retain(|_, (_, last)| at - *last < 600_000);
        }
        let (tokens, last) = buckets.entry(key.to_owned()).or_insert((burst, at));
        *tokens = (*tokens + (at - *last) as f64 / 1000.0 * rate).min(burst);
        *last = at;
        if *tokens >= 1.0 {
            *tokens -= 1.0;
            true
        } else {
            false
        }
    }
    /// The session cookie's token.
    fn token(&self, headers: &HeaderMap) -> Option<String> {
        let name = self.config.cookie();
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|pair| pair.trim().split_once('='))
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.to_owned())
    }
    /// Who is signed in, by the session cookie; they are on the page now
    /// (their notification drawer fills).
    pub async fn who(&self, headers: &HeaderMap) -> Option<i64> {
        let token = self.token(headers)?;
        let at = now();
        let user = auth::session(&self.engine.db, &self.engine.tenant, &token, at)
            .await
            .ok()
            .flatten()?;
        mirror::touch(user, at);
        Some(user)
    }
    /// A request that changes something comes from the page itself: its own
    /// header (which a page elsewhere cannot send without asking first) and,
    /// when the browser names one, its own origin.
    pub(crate) fn page_request(&self, headers: &HeaderMap) -> bool {
        headers.get("x-dashboard").is_some_and(|v| v == "1")
            && headers
                .get(header::ORIGIN)
                .is_none_or(|origin| origin.as_bytes() == self.config.origin().as_bytes())
    }
    /// The browser's address as the reverse proxy saw it.
    fn client(headers: &HeaderMap) -> String {
        headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .map(|v| v.trim().chars().take(64).collect())
            .unwrap_or_else(|| "local".into())
    }
    fn set_cookie(&self, token: &str) -> HeaderValue {
        let secure = if self.config.secure() { "; Secure" } else { "" };
        HeaderValue::from_str(&format!(
            "{}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}{secure}",
            self.config.cookie(),
            self.config.session_days * 86_400
        ))
        .expect("cookie header")
    }
    fn clear_cookie(&self) -> HeaderValue {
        let secure = if self.config.secure() { "; Secure" } else { "" };
        HeaderValue::from_str(&format!(
            "{}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0{secure}",
            self.config.cookie()
        ))
        .expect("cookie header")
    }
    /// The person as the bot last saw them (their stored record).
    pub(crate) async fn person(&self, user: i64) -> User {
        self.engine
            .db
            .user(&self.engine.tenant, user)
            .await
            .ok()
            .flatten()
            .unwrap_or(User {
                id: user,
                ..User::default()
            })
    }
    /// 記憶庫 is the AI service's: open to whom /ai is (the owners; the
    /// authorized list while the owners' switch on /ai allows it), asked
    /// anew at each request.
    pub(crate) async fn memory_access(&self, user: i64) -> bool {
        self.engine.ai_access(user).await.ok().flatten().is_some()
    }
    pub(crate) async fn owner(&self, user: i64) -> bool {
        standing::is_owner(&self.engine.db, &self.engine.tenant, user)
            .await
            .unwrap_or(false)
    }
    /// The bot's name as Telegram shows it (its username until Telegram
    /// says).
    pub(crate) async fn bot_name(&self) -> String {
        if let Some(name) = self
            .bot_name
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
        {
            return name;
        }
        match self.engine.api.call("getMe", json!({})).await {
            Ok(me) => {
                let name = me["first_name"]
                    .as_str()
                    .filter(|n| !n.trim().is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| self.engine.username.clone());
                *self.bot_name.lock().unwrap_or_else(|p| p.into_inner()) = Some(name.clone());
                name
            }
            Err(_) => self.engine.username.clone(),
        }
    }
}

fn reply(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}
/// A refusal of the sign-in endpoints kept from 10-20 (the memory's and the
/// colors' moved to `api::private`, 10-21): the
/// code as they said it (`code`), and as the native API says it (`error`,
/// with words for the page).
fn refused(status: StatusCode, code: &str) -> Response {
    let language = lang::default_language();
    reply(
        status,
        json!({"ok": false, "code": code, "error": code, "message": api::said(&language, code)}),
    )
}

async fn page() -> Response {
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], PAGE).into_response()
}
async fn script() -> Response {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        SCRIPT,
    )
        .into_response()
}
async fn stylesheet() -> Response {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], STYLE).into_response()
}
async fn icon() -> Response {
    ([(header::CONTENT_TYPE, "image/svg+xml")], ICON).into_response()
}
async fn icons() -> Response {
    ([(header::CONTENT_TYPE, "image/svg+xml")], ICONS).into_response()
}
async fn layout_file() -> Response {
    (
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        LAYOUT,
    )
        .into_response()
}
/// An area's page module (an ES module: `text/javascript`) or its styles.
async fn page_file(Path(file): Path<String>) -> Response {
    let Some((name, body)) = PAGE_FILES.iter().find(|(name, _)| *name == file) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let kind = if name.ends_with(".js") {
        "text/javascript; charset=utf-8"
    } else {
        "text/css; charset=utf-8"
    };
    ([(header::CONTENT_TYPE, kind)], *body).into_response()
}

#[derive(Deserialize)]
struct Link {
    token: String,
}
/// A `/web` link's token, spent for a session.
async fn login(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Json(link): Json<Link>,
) -> Response {
    if !site.page_request(&headers) {
        return refused(StatusCode::FORBIDDEN, "origin");
    }
    if !site.allow(&format!("login:{}", Site::client(&headers)), 0.2, 10.0) {
        return refused(StatusCode::TOO_MANY_REQUESTS, "busy");
    }
    let engine = &site.engine;
    let at = now();
    let user = match auth::redeem(&engine.db, &engine.tenant, link.token.trim(), at).await {
        Ok(Some(user)) => user,
        Ok(None) => return refused(StatusCode::UNAUTHORIZED, "expired"),
        Err(error) => {
            tracing::error!(error=%error, "dashboard sign-in failed");
            return refused(StatusCode::INTERNAL_SERVER_ERROR, "failed");
        }
    };
    open_session(&site, &headers, user, "link", at).await
}
async fn open_session(
    site: &Site,
    headers: &HeaderMap,
    user: i64,
    source: &str,
    at: i64,
) -> Response {
    let engine = &site.engine;
    let agent = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    match auth::open(
        &engine.db,
        &engine.tenant,
        user,
        source,
        agent,
        site.config.session_days,
        at,
    )
    .await
    {
        Ok(token) => {
            tracing::info!(user, source, "dashboard session opened");
            let mut response = reply(StatusCode::OK, json!({"ok": true}));
            response
                .headers_mut()
                .insert(header::SET_COOKIE, site.set_cookie(&token));
            response
        }
        Err(error) => {
            tracing::error!(error=%error, "dashboard session not opened");
            refused(StatusCode::INTERNAL_SERVER_ERROR, "failed")
        }
    }
}
/// Telegram's login widget's signed account, for a session (only while
/// DASHBOARD_LOGIN_WIDGET is on).
async fn login_widget(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    Json(fields): Json<serde_json::Map<String, Value>>,
) -> Response {
    if !site.page_request(&headers) {
        return refused(StatusCode::FORBIDDEN, "origin");
    }
    if !site.config.widget {
        return refused(StatusCode::NOT_FOUND, "off");
    }
    if !site.allow(&format!("login:{}", Site::client(&headers)), 0.2, 10.0) {
        return refused(StatusCode::TOO_MANY_REQUESTS, "busy");
    }
    let at = now();
    let person = match auth::check_widget(&site.config.widget_secret, &fields, at) {
        Ok(person) => person,
        Err(_) => return refused(StatusCode::UNAUTHORIZED, "expired"),
    };
    {
        let mut spent = site.widget_spent.lock().unwrap_or_else(|p| p.into_inner());
        spent.retain(|_, until| *until > at);
        let signature = fields["hash"].as_str().unwrap_or("").to_owned();
        if spent.insert(signature, at + auth::WIDGET_MAX_AGE).is_some() {
            return refused(StatusCode::UNAUTHORIZED, "expired");
        }
    }
    let engine = &site.engine;
    if engine
        .db
        .user(&engine.tenant, person.id)
        .await
        .ok()
        .flatten()
        .is_none()
    {
        let _ = engine.db.save_user(&engine.tenant, &person).await;
    }
    open_session(&site, &headers, person.id, "widget", at).await
}
#[derive(Deserialize, Default)]
struct Logout {
    #[serde(default)]
    all: bool,
}
/// End this session, or (`all`) every one of the person's.
async fn logout(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    body: Option<Json<Logout>>,
) -> Response {
    if !site.page_request(&headers) {
        return refused(StatusCode::FORBIDDEN, "origin");
    }
    let engine = &site.engine;
    let all = body.map(|Json(b)| b.all).unwrap_or_default();
    if let Some(token) = site.token(&headers) {
        let user = site.who(&headers).await;
        if all && let Some(user) = user {
            let _ = auth::close_all(&engine.db, &engine.tenant, user).await;
        } else {
            let _ = auth::close(&engine.db, &engine.tenant, &token).await;
        }
        if let Some(user) = user {
            mirror::leave(user);
        }
    }
    let mut response = reply(StatusCode::OK, json!({"ok": true}));
    response
        .headers_mut()
        .insert(header::SET_COOKIE, site.clear_cookie());
    response
}

/// The longest text Telegram takes in a message, in UTF-16 units.
pub const TEXT_MAX: usize = 4096;
pub const CAPTION_MAX: usize = 1024;
/// The formatting a typed text may carry, checked against the text.
pub fn clean_entities(text: &str, entities: &[Value]) -> Vec<Value> {
    const KINDS: [&str; 10] = [
        "bold",
        "italic",
        "underline",
        "strikethrough",
        "spoiler",
        "code",
        "pre",
        "text_link",
        "blockquote",
        "expandable_blockquote",
    ];
    let units = text.encode_utf16().count() as i64;
    let mut clean: Vec<Value> = entities
        .iter()
        .take(100)
        .filter_map(|entity| {
            let kind = entity["type"].as_str().filter(|k| KINDS.contains(k))?;
            let offset = entity["offset"].as_i64()?;
            let length = entity["length"].as_i64()?;
            if offset < 0 || length <= 0 || offset + length > units {
                return None;
            }
            let mut kept = json!({"type": kind, "offset": offset, "length": length});
            if kind == "text_link" {
                let url = entity["url"].as_str().map(str::trim)?;
                let allowed = url.len() <= 512
                    && (url.starts_with("https://")
                        || url.starts_with("http://")
                        || url.starts_with("tg://"));
                if !allowed {
                    return None;
                }
                kept["url"] = json!(url);
            }
            if kind == "pre"
                && let Some(language) = entity["language"].as_str().filter(|l| {
                    !l.is_empty()
                        && l.len() <= 32
                        && l.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"+-#_".contains(&b))
                })
            {
                kept["language"] = json!(language);
            }
            Some(kept)
        })
        .collect();
    clean.sort_by_key(|e| (e["offset"].as_i64(), -e["length"].as_i64().unwrap_or(0)));
    clean
}

/// What every answer carries: its own scripts and styles only (and
/// Telegram's widget while it is on), never framed, no referrer, and
/// nothing kept by the browser but the files.
async fn guard(State(site): State<Arc<Site>>, request: Request, next: Next) -> Response {
    let widget = site.config.widget;
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    let csp = if widget {
        "default-src 'self'; script-src 'self' https://telegram.org; frame-src https://oauth.telegram.org; img-src 'self' blob: data: https://t.me https://*.telegram.org; media-src 'self' blob:; style-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
    } else {
        "default-src 'self'; script-src 'self'; img-src 'self' blob: data:; media-src 'self' blob:; style-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
    };
    headers
        .entry(header::CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static(csp));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    response
}
/// The page (one `index.html` for every address of the page), its files,
/// and its API.
pub fn router(engine: Engine, wake: Arc<Notify>, config: Config) -> Router {
    let site = Arc::new(Site::new(engine, wake, config));
    Router::new()
        .route("/", get(page))
        .route("/login", get(page))
        .route("/g/{*rest}", get(page))
        .route("/p/{*rest}", get(page))
        .route("/app.js", get(script))
        .route("/app.css", get(stylesheet))
        .route("/icon.svg", get(icon))
        .route("/icons.svg", get(icons))
        .route("/layout.json", get(layout_file))
        .route("/pages/{file}", get(page_file))
        .route("/api/login", post(login))
        .route("/api/login/widget", post(login_widget))
        .route("/api/logout", post(logout))
        .merge(api::routes())
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .layer(middleware::from_fn_with_state(site.clone(), guard))
        .with_state(site)
}
