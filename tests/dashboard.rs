//! 網頁後台 (10-20, 1.1 補五十三; 10-21 原生改版, 1.1 補五十五): signing in only
//! through Telegram (/web's link, or Telegram's login widget), the page's own
//! guards, the native forms (my groups, a group's overview, any module's
//! settings read and written through the bot's own change, with its refusals
//! in its own words), files sent from the page, the notification drawer, the
//! pins (and the 10-20 shortcuts read as pages), the owners' color for any
//! one button (逐顆按鈕顏色), and the AI memory.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        editor,
        engine::Engine,
        settings,
        style::{self, Choice},
    },
    dashboard::{self, auth, media, mirror, shortcuts},
    db::Database,
    model::Update,
    moderation::{modlog, webapp::hmac_sha256},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Once},
};

const CHAT: i64 = -1001;
const OWNER: i64 = 2;
const MEMBER: i64 = 7;
const AT: i64 = 1_800_000_000;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

/// OWNER is the bot's owner (GOUER_OWNER_USERS) in this test binary, and the
/// deployment has a dashboard at https://dashboard.example.
static SET: Once = Once::new();
/// The bot the deployment's dashboard serves in this test binary.
fn served() -> &'static str {
    static TENANT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TENANT.get_or_init(|| format!("dash{}", uuid::Uuid::new_v4().simple()))
}
fn deployment() {
    SET.call_once(|| {
        unsafe { std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string()) };
        dashboard::set_global(Some(
            dashboard::Config::parse(
                "https://dashboard.example",
                "127.0.0.1:18788",
                served(),
                false,
                7,
                "123456:ABCDEFGHIJKLMNOPQRSTUVWXYZ",
            )
            .unwrap(),
        ));
        dashboard::set_ready(true);
    });
}

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
}
impl Api {
    fn calls(&self) -> Vec<(String, Value)> {
        self.calls.lock().unwrap().clone()
    }
    /// Requests into a chat that put or change a message there.
    fn changes_in(&self, chat: i64) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|(m, b)| {
                b["chat_id"] == chat && (m.starts_with("send") || m.starts_with("edit"))
            })
            .map(|(m, _)| m)
            .collect()
    }
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        Ok(match method {
            "getChatMember" => match body["user_id"].as_i64() {
                Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
                Some(99) => {
                    json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true,"can_invite_users":true,"can_pin_messages":true})
                }
                _ => json!({"status":"member","user":{"id":body["user_id"]}}),
            },
            "getChat" => json!({"id":body["chat_id"],"type":"supergroup","title":"測試群"}),
            "getChatMemberCount" => json!(3),
            "getChatAdministrators" => json!([{"status":"creator","user":{"id":OWNER}}]),
            "getMe" => json!({"id":99,"is_bot":true,"first_name":"示範群管","username":"test_bot"}),
            m if m.starts_with("send") => {
                json!({"message_id":500,"date":AT,"chat":{"id":body["chat_id"]}})
            }
            _ => json!(true),
        })
    }
    async fn download(&self, _: &str, _: usize) -> Result<Vec<u8>, ApiError> {
        Ok(PNG.to_vec())
    }
    async fn upload(
        &self,
        method: &str,
        field: &str,
        _: Vec<u8>,
        _: &str,
        body: Value,
    ) -> Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        let file = json!({"file_id":"uploaded-file","file_unique_id":"u1","width":10,"height":10});
        let mut message =
            json!({"message_id":777,"date":AT,"chat":{"id":body["chat_id"],"type":"private"}});
        message[field] = if method == "sendPhoto" {
            json!([file])
        } else {
            file
        };
        Ok(message)
    }
}
async fn setup() -> Result<(Engine, Arc<Api>)> {
    deployment();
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
    for (id, name) in [(OWNER, "業主"), (MEMBER, "成員")] {
        e.db.save_user(
            &e.tenant,
            &serde_json::from_value(json!({"id":id,"first_name":name}))?,
        )
        .await?;
    }
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
fn private(id: i64, user: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":-id,"message":{"message_id":id,"date":AT,"chat":{"id":user,"type":"private"},"from":{"id":user,"first_name":"O"},"text":text}})).unwrap()
}

/// The page's server on a local port, for a browser's requests.
async fn serve(e: &Engine) -> String {
    serve_with(e, false).await
}
async fn serve_with(e: &Engine, widget: bool) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let config = dashboard::Config::parse(
        &format!("http://{address}"),
        &address.to_string(),
        &e.tenant,
        widget,
        7,
        "123456:ABCDEFGHIJKLMNOPQRSTUVWXYZ",
    )
    .unwrap();
    let app = dashboard::router(e.clone(), Arc::default(), config);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}")
}
fn cookie_of(response: &reqwest::Response) -> String {
    response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}
/// A browser on the page, signed in as one person.
struct Browser {
    base: String,
    cookie: String,
    client: reqwest::Client,
}
impl Browser {
    async fn new(e: &Engine, base: &str, user: i64) -> Result<Self> {
        let token = auth::open(&e.db, &e.tenant, user, "link", "", 7, gouer::db::now()).await?;
        Ok(Self {
            base: base.to_owned(),
            cookie: format!("gouer_dashboard={token}"),
            client: reqwest::Client::new(),
        })
    }
    async fn get(&self, path: &str) -> Result<reqwest::Response> {
        Ok(self
            .client
            .get(format!("{}{path}", self.base))
            .header("cookie", &self.cookie)
            .send()
            .await?)
    }
    async fn json(&self, path: &str) -> Result<Value> {
        Ok(self.get(path).await?.json().await?)
    }
    async fn post(&self, path: &str, body: Value) -> Result<reqwest::Response> {
        Ok(self
            .client
            .post(format!("{}{path}", self.base))
            .header("cookie", &self.cookie)
            .header("x-dashboard", "1")
            .json(&body)
            .send()
            .await?)
    }
    /// One field of a module of CHAT, as the page saves it.
    async fn set(&self, module: &str, field: &str, value: Value) -> Result<(u16, Value)> {
        let response = self
            .post(
                &format!("/api/g/{CHAT}/s/{module}"),
                json!({"field":field,"value":value,"request":format!("web:{}", uuid::Uuid::new_v4())}),
            )
            .await?;
        let status = response.status().as_u16();
        Ok((status, response.json().await?))
    }
}

#[tokio::test]
async fn a_sign_in_link_works_once_and_only_the_newest() -> Result<()> {
    let (e, _) = setup().await?;
    let first = auth::issue(&e.db, &e.tenant, OWNER, AT).await?.unwrap();
    let second = auth::issue(&e.db, &e.tenant, OWNER, AT + 1).await?.unwrap();
    assert!(auth::well_formed(&first) && first != second);
    // A newer link makes the older one useless.
    assert_eq!(auth::redeem(&e.db, &e.tenant, &first, AT + 2).await?, None);
    assert_eq!(
        auth::redeem(&e.db, &e.tenant, &second, AT + 2).await?,
        Some(OWNER)
    );
    // Once only.
    assert_eq!(auth::redeem(&e.db, &e.tenant, &second, AT + 3).await?, None);
    // In time only.
    let late = auth::issue(&e.db, &e.tenant, OWNER, AT + 10)
        .await?
        .unwrap();
    assert_eq!(
        auth::redeem(&e.db, &e.tenant, &late, AT + 10 + auth::LINK_SECONDS + 1).await?,
        None
    );
    // Another bot's, or nothing like a token.
    let other = auth::issue(&e.db, &e.tenant, MEMBER, AT).await?.unwrap();
    assert_eq!(auth::redeem(&e.db, "elsewhere", &other, AT).await?, None);
    assert_eq!(auth::redeem(&e.db, &e.tenant, "short", AT).await?, None);
    assert_eq!(
        auth::redeem(&e.db, &e.tenant, &other, AT).await?,
        Some(MEMBER)
    );
    // Only the token's hash is kept.
    let kept: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT token_hash FROM dashboard_logins WHERE tenant=?"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    assert!(kept.iter().all(|h| h.len() == 64 && *h != other));
    assert!(kept.contains(&auth::digest(&other)));
    // At most LINKS_PER_WINDOW links within LINK_SECONDS.
    for n in 0..2 {
        assert!(
            auth::issue(&e.db, &e.tenant, OWNER, AT + 11 + n)
                .await?
                .is_some()
        );
    }
    assert!(
        auth::issue(&e.db, &e.tenant, OWNER, AT + 20)
            .await?
            .is_none()
    );
    assert!(
        auth::issue(&e.db, &e.tenant, OWNER, AT + 20 + auth::LINK_SECONDS)
            .await?
            .is_some()
    );
    Ok(())
}

#[tokio::test]
async fn a_session_lasts_its_days_and_ends_on_sign_out() -> Result<()> {
    let (e, _) = setup().await?;
    let token = auth::open(&e.db, &e.tenant, OWNER, "link", "browser", 7, AT).await?;
    assert_eq!(
        auth::session(&e.db, &e.tenant, &token, AT + 60).await?,
        Some(OWNER)
    );
    assert_eq!(
        auth::session(&e.db, &e.tenant, &token, AT + 7 * 86_400 + 1).await?,
        None
    );
    assert_eq!(auth::session(&e.db, "elsewhere", &token, AT).await?, None);
    let second = auth::open(&e.db, &e.tenant, OWNER, "widget", "", 7, AT).await?;
    let theirs = auth::open(&e.db, &e.tenant, MEMBER, "link", "", 7, AT).await?;
    auth::close(&e.db, &e.tenant, &second).await?;
    assert_eq!(auth::session(&e.db, &e.tenant, &second, AT).await?, None);
    assert_eq!(
        auth::session(&e.db, &e.tenant, &token, AT).await?,
        Some(OWNER)
    );
    assert_eq!(auth::close_all(&e.db, &e.tenant, OWNER).await?, 1);
    assert_eq!(auth::session(&e.db, &e.tenant, &token, AT).await?, None);
    assert_eq!(
        auth::session(&e.db, &e.tenant, &theirs, AT).await?,
        Some(MEMBER)
    );
    Ok(())
}

fn signed(secret: &[u8; 32], fields: &Value) -> Value {
    let mut lines: Vec<String> = fields
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| {
            format!(
                "{k}={}",
                v.as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string())
            )
        })
        .collect();
    lines.sort();
    let hash: String = hmac_sha256(secret, lines.join("\n").as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let mut all = fields.clone();
    all["hash"] = json!(hash);
    all
}

#[test]
fn the_login_widget_is_checked_with_the_bots_token() {
    let secret = auth::widget_secret("123456:ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    let fields = json!({"id":42,"first_name":"Alice","username":"alice","auth_date":AT});
    let good = signed(&secret, &fields);
    let user = auth::check_widget(&secret, good.as_object().unwrap(), AT + 5).unwrap();
    assert_eq!(
        (user.id, user.first_name.as_str(), user.username.as_str()),
        (42, "Alice", "alice")
    );
    // As the page posts it back from the address: every value a string.
    let strings = json!({"id":"42","first_name":"Alice","username":"alice","auth_date":AT.to_string(),"hash":good["hash"]});
    assert_eq!(
        auth::check_widget(&secret, strings.as_object().unwrap(), AT)
            .unwrap()
            .id,
        42
    );
    let mut tampered = good.clone();
    tampered["id"] = json!(43);
    assert!(auth::check_widget(&secret, tampered.as_object().unwrap(), AT).is_err());
    let other = auth::widget_secret("654321:ZYXWVUTSRQPONMLKJIHGFEDCBA");
    assert!(auth::check_widget(&other, good.as_object().unwrap(), AT).is_err());
    assert!(
        auth::check_widget(
            &secret,
            good.as_object().unwrap(),
            AT + auth::WIDGET_MAX_AGE + 1
        )
        .is_err()
    );
    assert!(auth::check_widget(&secret, good.as_object().unwrap(), AT - 3600).is_err());
    let mut unsigned = good.clone();
    unsigned.as_object_mut().unwrap().remove("hash");
    assert!(auth::check_widget(&secret, unsigned.as_object().unwrap(), AT).is_err());
}

#[test]
fn typed_formatting_is_checked_against_the_text() {
    // "😀" counts two UTF-16 units, as Telegram counts.
    let text = "粗體 😀 link end";
    let units = text.encode_utf16().count() as i64;
    let entities = vec![
        json!({"type":"text_link","offset":6,"length":4,"url":"https://example.com/a"}),
        json!({"type":"bold","offset":0,"length":2,"extra":"dropped"}),
        json!({"type":"text_link","offset":6,"length":4,"url":"javascript:alert(1)"}),
        json!({"type":"italic","offset":units - 3,"length":4}),
        json!({"type":"mention","offset":0,"length":2}),
        json!({"type":"pre","offset":0,"length":units,"language":"rust"}),
        json!({"type":"code","offset":0,"length":units,"language":"<x>"}),
        json!({"type":"spoiler","offset":-1,"length":2}),
    ];
    let kept = dashboard::clean_entities(text, &entities);
    assert_eq!(
        kept,
        vec![
            json!({"type":"pre","offset":0,"length":units,"language":"rust"}),
            json!({"type":"code","offset":0,"length":units}),
            json!({"type":"bold","offset":0,"length":2}),
            json!({"type":"text_link","offset":6,"length":4,"url":"https://example.com/a"}),
        ]
    );
}

#[test]
fn a_button_is_known_by_what_it_does() {
    let key = |button: Value| style::key(&button);
    let cb = |data: &str| key(json!({"text":"x","callback_data":data}));
    assert_eq!(
        cb("m:-1001234:verification").as_deref(),
        Some("cb:m:#:verification")
    );
    assert_eq!(cb("m:-1009999:verification"), cb("m:-1001234:verification"));
    assert_eq!(
        cb("memberdo:-100:55:ban:0").as_deref(),
        Some("cb:memberdo:#:#:ban:#")
    );
    assert_eq!(
        cb("carda:-100:blackgold:use:3").as_deref(),
        Some("cb:carda:#:blackgold:use:#")
    );
    assert_eq!(cb("gc:-100:a:mycmd").as_deref(), Some("cb:gc:#:a:mycmd"));
    assert_eq!(cb("v:-100:Ab3dE9").as_deref(), Some("cb:v:#:#"));
    assert_eq!(cb("home").as_deref(), Some("cb:home"));
    assert_eq!(cb("trc20:edit").as_deref(), Some("cb:trc20:edit"));
    let url = |u: &str| key(json!({"text":"x","url":u}));
    assert_eq!(
        url("https://t.me/test_bot?start=points_-1001").as_deref(),
        Some("start:points_")
    );
    assert_eq!(
        url("https://t.me/test_bot?start=appeal").as_deref(),
        Some("start:appeal")
    );
    assert_eq!(
        url("https://t.me/test_bot?startgroup=true").as_deref(),
        Some("url:t.me/test_bot?startgroup")
    );
    assert_eq!(url("https://t.me/+AbC123").as_deref(), Some("url:t.me/#"));
    assert_eq!(
        url("https://Example.com/a/123/b?x=1").as_deref(),
        Some("url:example.com/a/#/b")
    );
    assert_eq!(
        key(json!({"text":"x","copy_text":{"text":"abc"}})).as_deref(),
        Some("copy")
    );
    assert_eq!(
        key(json!({"text":"x","web_app":{"url":"https://verify.example.com/p"}})).as_deref(),
        Some("webapp:verify.example.com")
    );
    assert_eq!(key(json!({"text":"x"})), None);
    let long = cb(&format!("a:{}", "b".repeat(300))).unwrap();
    assert!(long.len() <= style::KEY_MAX);
}

#[test]
fn the_owners_color_comes_before_the_deployments() {
    let chosen = HashMap::from([
        ("cb:m:#:card".to_owned(), Choice::Color("danger")),
        ("cb:home".to_owned(), Choice::Plain),
    ]);
    let original = json!({"chat_id":1,"reply_markup":{"inline_keyboard":[
        [{"text":"群名片","callback_data":"m:-5:card"},{"text":"« 返回","callback_data":"home"}],
        [{"text":"其他","callback_data":"other"},{"text":"管理員的藍色","url":"https://example.com","style":"primary"}]
    ]}});
    let mut body = original.clone();
    style::paint_with(&mut body, Some("success"), Some(&chosen));
    let rows = &body["reply_markup"]["inline_keyboard"];
    assert_eq!(rows[0][0]["style"], "danger");
    assert!(rows[0][1].get("style").is_none());
    assert_eq!(rows[1][0]["style"], "success");
    assert_eq!(rows[1][1]["style"], "primary");
    // With the deployment's color off, only the owners' choices paint.
    let mut body = original.clone();
    style::paint_with(&mut body, None, Some(&chosen));
    let rows = &body["reply_markup"]["inline_keyboard"];
    assert_eq!(rows[0][0]["style"], "danger");
    assert!(rows[1][0].get("style").is_none());
    assert_eq!(Choice::parse("red"), Some(Choice::Color("danger")));
    assert_eq!(Choice::parse("none"), Some(Choice::Plain));
    assert_eq!(Choice::parse("purple"), None);
}

#[tokio::test]
async fn choices_are_kept_and_paint_that_bot_only() -> Result<()> {
    let (e, _) = setup().await?;
    let bot = 9001;
    style::choose(
        &e.db,
        &e.tenant,
        bot,
        "cb:m:#:card",
        Some(Choice::Color("danger")),
        "群名片",
        OWNER,
        AT,
    )
    .await?;
    style::choose(
        &e.db,
        &e.tenant,
        bot,
        "cb:home",
        Some(Choice::Plain),
        "« 返回",
        OWNER,
        AT + 1,
    )
    .await?;
    let kept = style::list(&e.db, &e.tenant).await?;
    assert_eq!(kept.len(), 2);
    assert_eq!(
        (kept[0].key.as_str(), kept[0].style.as_str()),
        ("cb:home", "none")
    );
    assert_eq!(
        (kept[1].label.as_str(), kept[1].updated_by),
        ("群名片", OWNER)
    );
    let menu = || json!({"chat_id":1,"reply_markup":{"inline_keyboard":[[{"text":"群名片","callback_data":"m:-5:card"},{"text":"x","callback_data":"home"},{"text":"y","callback_data":"other"}]]}});
    let mut body = menu();
    style::paint_for(bot, &mut body);
    let row = &body["reply_markup"]["inline_keyboard"][0];
    assert_eq!(row[0]["style"], "danger");
    assert!(row[1].get("style").is_none());
    if std::env::var_os("GOUER_BUTTON_STYLE").is_none() {
        assert_eq!(row[2]["style"], "success");
    }
    // Another bot keeps the deployment's color.
    let mut body = menu();
    style::paint_for(bot + 1, &mut body);
    assert_ne!(
        body["reply_markup"]["inline_keyboard"][0][0]["style"],
        "danger"
    );
    // Back to the deployment's, one or all; read again at a restart.
    style::choose(&e.db, &e.tenant, bot, "cb:home", None, "", OWNER, AT + 2).await?;
    assert!(!style::chosen(bot).unwrap().contains_key("cb:home"));
    style::set_chosen(bot, HashMap::new());
    assert_eq!(style::load(&e.db, &e.tenant, bot).await?, 1);
    assert_eq!(style::reset(&e.db, &e.tenant, bot).await?, 1);
    assert!(style::chosen(bot).is_none());
    assert!(
        style::choose(
            &e.db,
            &e.tenant,
            bot,
            "bad key<",
            Some(Choice::Plain),
            "",
            OWNER,
            AT
        )
        .await
        .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn web_sends_a_sign_in_link_into_the_private_chat_only() -> Result<()> {
    let (mut e, _) = setup().await?;
    // Another bot of the same deployment (a clone) has no dashboard.
    let none = e
        .handle(&private(9, OWNER, "/web"), gouer::db::now())
        .await?;
    assert!(none.iter().all(|x| x.body["reply_markup"].is_null()));
    assert!(
        !gouer::bot::standing::private_commands(&e.db, &e.tenant, OWNER)
            .await?
            .contains(&"web")
    );
    e.tenant = served().to_owned();
    e.bind(CHAT, OWNER).await?;
    let effects = e
        .handle(&private(1, OWNER, "/web"), gouer::db::now())
        .await?;
    let link = effects
        .iter()
        .find_map(|x| x.body["reply_markup"]["inline_keyboard"][0][0]["url"].as_str())
        .expect("a link")
        .to_owned();
    assert!(link.starts_with("https://dashboard.example/login#t="));
    let message = effects.iter().find(|x| x.method == "sendMessage").unwrap();
    assert_eq!(message.body["chat_id"], OWNER);
    assert_eq!(
        message.body["_after_send"]["delete_after"],
        auth::LINK_SECONDS
    );
    assert_eq!(message.body["link_preview_options"]["is_disabled"], true);
    let token = link.split("#t=").nth(1).unwrap();
    assert_eq!(
        auth::redeem(&e.db, &e.tenant, token, gouer::db::now()).await?,
        Some(OWNER)
    );
    // In a group it says nothing.
    let group: Update = serde_json::from_value(
        json!({"update_id":2,"message":{"message_id":2,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":OWNER,"first_name":"O"},"text":"/web"}}),
    )?;
    assert!(
        e.handle(&group, gouer::db::now())
            .await?
            .iter()
            .all(|x| x.body["chat_id"] != CHAT || x.method == "deleteMessage")
    );
    // /web off: every session of theirs ends.
    let session = auth::open(&e.db, &e.tenant, OWNER, "link", "", 7, gouer::db::now()).await?;
    e.handle(&private(3, OWNER, "/web off"), gouer::db::now())
        .await?;
    assert_eq!(
        auth::session(&e.db, &e.tenant, &session, gouer::db::now()).await?,
        None
    );
    // The owners have it in their menu.
    assert!(
        gouer::bot::standing::private_commands(&e.db, &e.tenant, OWNER)
            .await?
            .contains(&"web")
    );
    assert!(
        !gouer::bot::standing::private_commands(&e.db, &e.tenant, MEMBER)
            .await?
            .contains(&"web")
    );
    Ok(())
}

#[test]
fn files_are_served_as_what_they_are() {
    for (bytes, mime) in [
        (&b"\xFF\xD8\xFF\xE0rest"[..], "image/jpeg"),
        (PNG, "image/png"),
        (&b"GIF89a.."[..], "image/gif"),
        (&b"RIFF\0\0\0\0WEBPVP8 "[..], "image/webp"),
        (&b"\0\0\0\x18ftypmp42...."[..], "video/mp4"),
        (&b"%PDF-1.7"[..], "application/pdf"),
        (&b"<html><script>"[..], "application/octet-stream"),
    ] {
        assert_eq!(media::sniff(bytes).0, mime);
        let served = media::serve(bytes, "x");
        assert_eq!(served.headers()["content-type"], mime);
        assert_eq!(
            served.headers()["content-security-policy"],
            "default-src 'none'; sandbox"
        );
    }
    let page = media::serve(b"<html><script>alert(1)</script>", "a.html");
    assert!(
        page.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );
    assert_eq!(
        media::caption_header("eyJjYXB0aW9uIjoi5qiZ6aGMIiwiZW50aXRpZXMiOltdfQ"),
        Some(("標題".to_owned(), vec![]))
    );
}

#[tokio::test]
async fn the_page_signs_in_with_telegram_and_is_guarded() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let client = reqwest::Client::new();
    // Signed out: who the bot is, for the sign-in page.
    let out = client.get(format!("{base}/api/me")).send().await?;
    assert_eq!(out.status(), 401);
    let me: Value = out.json().await?;
    assert_eq!(me["error"], "signed_out");
    assert_eq!(
        (me["bot"]["username"].clone(), me["bot"]["name"].clone()),
        (json!("test_bot"), json!("示範群管"))
    );
    assert!(me["widget"].is_null());
    let page = client.get(format!("{base}/")).send().await?;
    assert!(
        page.headers()["content-security-policy"]
            .to_str()?
            .contains("frame-ancestors 'none'")
    );
    assert_eq!(page.headers()["x-frame-options"], "DENY");
    assert_eq!(page.headers()["x-content-type-options"], "nosniff");
    let token = auth::issue(&e.db, &e.tenant, OWNER, gouer::db::now())
        .await?
        .unwrap();
    // Not from the page itself: refused.
    let foreign = client
        .post(format!("{base}/api/login"))
        .json(&json!({"token":token}))
        .send()
        .await?;
    assert_eq!(foreign.status(), 403);
    let elsewhere = client
        .post(format!("{base}/api/login"))
        .header("x-dashboard", "1")
        .header("origin", "https://evil.example")
        .json(&json!({"token":token}))
        .send()
        .await?;
    assert_eq!(elsewhere.status(), 403);
    let wrong = client
        .post(format!("{base}/api/login"))
        .header("x-dashboard", "1")
        .json(&json!({"token":"A".repeat(43)}))
        .send()
        .await?;
    assert_eq!(wrong.status(), 401);
    let signed_in = client
        .post(format!("{base}/api/login"))
        .header("x-dashboard", "1")
        .json(&json!({"token":token}))
        .send()
        .await?;
    assert_eq!(signed_in.status(), 200);
    let set = signed_in.headers()["set-cookie"].to_str()?.to_owned();
    assert!(set.contains("HttpOnly") && set.contains("SameSite=Strict"));
    let cookie = cookie_of(&signed_in);
    let again = client
        .post(format!("{base}/api/login"))
        .header("x-dashboard", "1")
        .json(&json!({"token":token}))
        .send()
        .await?;
    assert_eq!(again.status(), 401);
    let browser = Browser {
        base: base.clone(),
        cookie: cookie.clone(),
        client: client.clone(),
    };
    let me = browser.json("/api/me").await?;
    assert_eq!(me["user"]["id"], OWNER);
    assert_eq!(me["user"]["name"], "業主");
    assert_eq!(me["language"], "zh-TW");
    assert_eq!(
        me["flags"],
        json!({"owner":true,"principal":true,"ai":true,"engineer":false})
    );
    assert_eq!(
        (me["pins"].clone(), me["pins_max"].clone()),
        (json!([]), json!(shortcuts::MAX))
    );
    // A change without the page's own header is refused before anything.
    let bare = client
        .post(format!("{base}/api/g/{CHAT}/s/welcome"))
        .header("cookie", &cookie)
        .json(&json!({"field":"mention","value":false}))
        .send()
        .await?;
    assert_eq!(bare.status(), 403);
    assert_eq!(bare.json::<Value>().await?["error"], "origin");
    // The owners' color for one button: kept, and the list as it stands.
    let manage_key = style::key(&json!({"callback_data":format!("manage:{CHAT}")})).unwrap();
    let painted: Value = browser
        .post(
            "/api/style",
            json!({"key":manage_key,"style":"danger","label":"測試群"}),
        )
        .await?
        .json()
        .await?;
    assert_eq!(
        (
            painted["styles"][0]["key"].clone(),
            painted["styles"][0]["style"].clone()
        ),
        (json!(manage_key), json!("danger"))
    );
    assert_eq!(style::list(&e.db, &e.tenant).await?[0].key, manage_key);
    // Not a button's key, or not a color: refused.
    for (key, color) in [
        ("<x>", "danger"),
        ("cb:a b", "danger"),
        (manage_key.as_str(), "purple"),
    ] {
        let refused = browser
            .post("/api/style", json!({"key":key,"style":color}))
            .await?;
        assert_eq!(refused.status(), 400, "{key} {color}");
    }
    // Not an owner: no colors.
    let member = Browser::new(&e, &base, MEMBER).await?;
    assert_eq!(
        member
            .post("/api/style", json!({"key":manage_key,"style":"primary"}))
            .await?
            .status(),
        403
    );
    assert_eq!(member.get("/api/styles").await?.status(), 403);
    let reset: Value = browser
        .post("/api/styles/reset", json!({}))
        .await?
        .json()
        .await?;
    assert_eq!(reset["styles"], json!([]));
    // Signed out: the session is gone.
    let out = browser.post("/api/logout", json!({})).await?;
    assert!(out.headers()["set-cookie"].to_str()?.contains("Max-Age=0"));
    assert_eq!(browser.get("/api/me").await?.status(), 401);
    assert_eq!(browser.get("/api/groups").await?.status(), 401);
    Ok(())
}

#[tokio::test]
async fn the_login_widget_signs_in_once_and_only_when_on() -> Result<()> {
    let (e, _) = setup().await?;
    let secret = auth::widget_secret("123456:ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    let now = gouer::db::now();
    let fields = signed(
        &secret,
        &json!({"id":MEMBER.to_string(),"first_name":"成員","auth_date":now.to_string()}),
    );
    let client = reqwest::Client::new();
    let post = |base: String, body: Value| {
        client
            .post(format!("{base}/api/login/widget"))
            .header("x-dashboard", "1")
            .json(&body)
            .send()
    };
    let off = serve(&e).await;
    assert_eq!(post(off, fields.clone()).await?.status(), 404);
    let on = serve_with(&e, true).await;
    let page = client.get(format!("{on}/")).send().await?;
    assert!(
        page.headers()["content-security-policy"]
            .to_str()?
            .contains("https://telegram.org")
    );
    let me: Value = client
        .get(format!("{on}/api/me"))
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(me["widget"], "test_bot");
    let first = post(on.clone(), fields.clone()).await?;
    assert_eq!(first.status(), 200);
    let cookie = cookie_of(&first);
    let me: Value = client
        .get(format!("{on}/api/me"))
        .header("cookie", &cookie)
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(
        (me["user"]["id"].clone(), me["flags"]["owner"].clone()),
        (json!(MEMBER), json!(false))
    );
    // The same signature does not sign in twice; a changed one never.
    assert_eq!(post(on.clone(), fields.clone()).await?.status(), 401);
    let mut forged = fields.clone();
    forged["id"] = json!(OWNER.to_string());
    assert_eq!(post(on, forged).await?.status(), 401);
    Ok(())
}

#[tokio::test]
async fn the_pages_files_and_addresses_are_served() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let client = reqwest::Client::new();
    let group_page = format!("/g/{CHAT}/welcome");
    for (path, kind) in [
        ("/", "text/html"),
        ("/login", "text/html"),
        (group_page.as_str(), "text/html"),
        ("/p/groups", "text/html"),
        ("/app.js", "text/javascript"),
        ("/app.css", "text/css"),
        ("/icon.svg", "image/svg+xml"),
        ("/icons.svg", "image/svg+xml"),
        ("/layout.json", "application/json"),
        ("/pages/settings.js", "text/javascript"),
        ("/pages/settings.css", "text/css"),
        ("/pages/private.js", "text/javascript"),
        ("/pages/members.css", "text/css"),
    ] {
        let response = client.get(format!("{base}{path}")).send().await?;
        assert_eq!(response.status(), 200, "{path}");
        assert!(
            response.headers()["content-type"]
                .to_str()?
                .starts_with(kind),
            "{path}"
        );
    }
    for path in ["/pages/nothing.js", "/pages/settings.json", "/nothing"] {
        assert_eq!(
            client.get(format!("{base}{path}")).send().await?.status(),
            404,
            "{path}"
        );
    }
    // Every page the menus name can be pinned.
    let layout: Value = client
        .get(format!("{base}/layout.json"))
        .send()
        .await?
        .json()
        .await?;
    let mut pages = 0;
    for side in ["group", "channel"] {
        for section in layout["nav"][side].as_array().unwrap() {
            for item in section["items"].as_array().unwrap() {
                assert!(dashboard::page_known(item["page"].as_str().unwrap()));
                pages += 1;
            }
        }
    }
    assert!(pages > 10);
    assert!(!dashboard::page_known("no-such-page"));
    Ok(())
}

#[tokio::test]
async fn my_groups_and_a_groups_overview() -> Result<()> {
    let (e, _) = setup().await?;
    // Today: a member joined and spoke, and the anti-spam rule banned them.
    let now = gouer::db::now();
    sqlx::query(&e.db.sql(
        "INSERT INTO member_events (tenant,chat_id,user_id,cycle,kind,at) VALUES (?,?,?,?,?,?)",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(MEMBER)
    .bind("c1")
    .bind("join")
    .bind(now)
    .execute(&e.db.pool)
    .await?;
    sqlx::query(&e.db.sql(
        "INSERT INTO message_history (tenant,chat_id,user_id,message_id,sent_at) VALUES (?,?,?,?,?)",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(MEMBER)
    .bind(1_i64)
    .bind(now)
    .execute(&e.db.pool)
    .await?;
    modlog::record(
        &e.db,
        &e.scope(CHAT),
        "ban-1",
        &modlog::Entry::new(0, MEMBER, "ban", "spam"),
        now,
    )
    .await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let member = Browser::new(&e, &base, MEMBER).await?;
    let groups = owner.json("/api/groups").await?;
    assert_eq!(
        groups["groups"],
        json!([{"id":CHAT,"title":"測試群","kind":"supergroup","members":null,"bound":true}])
    );
    for (q, found) in [("%E6%B8%AC%E8%A9%A6", 1), ("1001", 1), ("nothing", 0)] {
        let searched = owner.json(&format!("/api/groups?q={q}")).await?;
        assert_eq!(searched["groups"].as_array().unwrap().len(), found, "{q}");
    }
    // Nobody's groups but those they may operate the bot in.
    assert_eq!(member.json("/api/groups").await?["groups"], json!([]));
    let overview = owner.json(&format!("/api/g/{CHAT}")).await?;
    assert_eq!(
        (
            overview["title"].clone(),
            overview["kind"].clone(),
            overview["members"].clone(),
            overview["bound"].clone()
        ),
        (json!("測試群"), json!("supergroup"), json!(3), json!(true))
    );
    assert_eq!(
        overview["rights"],
        json!({"admin":true,"delete":true,"restrict":true,"pin":true,"invite":true})
    );
    assert_eq!(overview["enabled"]["welcome"], false);
    assert_eq!(overview["enabled"]["spam"], false);
    assert!(overview["enabled"]["lottery"].is_null());
    assert_eq!(
        overview["enabled"].as_object().unwrap().len(),
        settings::modules().len()
    );
    assert_eq!(
        overview["today"],
        json!({"joined":1,"left":0,"messages":1,"actions":1})
    );
    assert_eq!(overview["yesterday"]["joined"], 0);
    let recent = overview["recent"][0]["text"].as_str().unwrap();
    assert!(
        recent.contains("封禁") && recent.contains("成員") && recent.contains("反垃圾"),
        "{recent}"
    );
    // The member count, once the panel's lookup has it, shows in the list.
    assert_eq!(owner.json("/api/groups").await?["groups"][0]["members"], 3);
    // Someone who may not operate the bot there: refused in the bot's words.
    let refused = member.get(&format!("/api/g/{CHAT}")).await?;
    assert_eq!(refused.status(), 403);
    let refused: Value = refused.json().await?;
    assert_eq!(
        (refused["error"].clone(), refused["message"].clone()),
        (
            json!("forbidden"),
            json!("只有業主和業主授權的人可以操作機器人。")
        )
    );
    // A number that is no group.
    assert_eq!(owner.get("/api/g/5").await?.status(), 403);
    Ok(())
}

#[tokio::test]
async fn settings_are_read_and_written_as_the_bot_would() -> Result<()> {
    let (e, api) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    // The page draws a module from its schema, in the reader's words.
    let kinds = |page: &Value| -> HashMap<String, Value> {
        page["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| (f["key"].as_str().unwrap().to_owned(), f.clone()))
            .collect()
    };
    let welcome = owner.json(&format!("/api/g/{CHAT}/s/welcome")).await?;
    assert_eq!(welcome["module"], "welcome");
    assert!(welcome["title"].as_str().is_some_and(|t| !t.is_empty()));
    assert_eq!(welcome["value"]["enabled"], false);
    let fields = kinds(&welcome);
    for (key, kind) in [
        ("enabled", "bool"),
        ("text", "content_text"),
        ("media", "media"),
        ("buttons", "buttons"),
        ("delete_after", "integer"),
    ] {
        assert_eq!(fields[key]["kind"], kind, "{key}");
        assert!(fields[key]["label"].as_str().is_some_and(|l| !l.is_empty()));
    }
    let verification = kinds(&owner.json(&format!("/api/g/{CHAT}/s/verification")).await?);
    assert_eq!(verification["mode"]["kind"], "choice");
    assert!(
        verification["mode"]["options"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["value"] == "math" && o["label"].as_str().is_some_and(|l| !l.is_empty()))
    );
    assert_eq!(
        (
            verification["timeout_seconds"]["kind"].clone(),
            verification["timeout_seconds"]["min"].clone()
        ),
        (json!("duration"), json!(30))
    );
    assert!(verification["timeout_seconds"]["help"].is_string());
    let night = kinds(&owner.json(&format!("/api/g/{CHAT}/s/night")).await?);
    assert_eq!(night["start_hour"]["kind"], "clock");
    let points = kinds(&owner.json(&format!("/api/g/{CHAT}/s/points")).await?);
    assert_eq!(points["timezone"]["kind"], "timezone");
    assert_eq!(points["points_alias"]["clearable"], true);
    assert_eq!(points["checkin_keyword"]["clearable"], false);
    let spam = kinds(&owner.json(&format!("/api/g/{CHAT}/s/spam")).await?);
    assert_eq!(spam["allowed_domains"]["kind"], "lines");
    assert_eq!(
        (
            spam["flood_limit"]["min"].clone(),
            spam["flood_limit"]["max"].clone()
        ),
        (json!(0), json!(100))
    );
    let toggle = kinds(&owner.json(&format!("/api/g/{CHAT}/s/toggle")).await?);
    assert_eq!(toggle["open_notice"]["kind"], "content");
    // Each kind, saved as the bot saves it; the module as stored comes back.
    let saved = |answer: (u16, Value)| {
        assert_eq!(answer.0, 200, "{}", answer.1);
        assert_eq!(answer.1["ok"], true);
        answer.1["value"].clone()
    };
    assert_eq!(
        saved(owner.set("welcome", "mention", json!(false)).await?)["mention"],
        false
    );
    assert_eq!(
        saved(owner.set("verification", "mode", json!("math")).await?)["mode"],
        "math"
    );
    assert_eq!(
        saved(
            owner
                .set("verification", "timeout_seconds", json!(90))
                .await?
        )["timeout_seconds"],
        90
    );
    assert_eq!(
        saved(owner.set("spam", "flood_limit", json!(5)).await?)["flood_limit"],
        5
    );
    assert_eq!(
        saved(
            owner
                .set("spam", "allowed_domains", json!(["a.com", " b.com ", ""]))
                .await?
        )["allowed_domains"],
        json!(["a.com", "b.com"])
    );
    let text = saved(
        owner
            .set(
                "welcome",
                "text",
                json!({"text":"歡迎 {AT} 加入","entities":[
                    {"type":"bold","offset":0,"length":2},
                    {"type":"mention","offset":0,"length":1}
                ]}),
            )
            .await?,
    );
    assert_eq!(text["content"]["text"], "歡迎 {AT} 加入");
    assert_eq!(
        text["content"]["entities"],
        json!([{"type":"bold","offset":0,"length":2}])
    );
    let buttons = saved(
        owner
            .set(
                "welcome",
                "buttons",
                json!([[{"text":"官網","url":"https://example.com/a","style":"danger","icon_custom_emoji_id":"5368324170671202286"},{"text":"A|B","url":"https://example.com/b"}]]),
            )
            .await?,
    );
    assert_eq!(
        buttons["content"]["buttons"],
        json!([[{"text":"官網","url":"https://example.com/a","style":"danger","icon_custom_emoji_id":"5368324170671202286"},{"text":"A|B","url":"https://example.com/b"}]])
    );
    // The text stayed when the buttons changed.
    assert_eq!(buttons["content"]["text"], "歡迎 {AT} 加入");
    let none = saved(owner.set("welcome", "buttons", json!([[]])).await?);
    assert_eq!(none["content"]["buttons"], json!([]));
    saved(
        owner
            .set("welcome", "buttons", buttons["content"]["buttons"].clone())
            .await?,
    );
    let night = saved(owner.set("night", "start_hour", json!("23:30")).await?);
    assert_eq!(
        (night["start_hour"].clone(), night["start_minute"].clone()),
        (json!(23), json!(30))
    );
    assert_eq!(
        saved(owner.set("points", "points_alias", json!(null)).await?)["points_alias"],
        ""
    );
    assert_eq!(
        saved(
            owner
                .set("toggle", "open_notice", json!({"text":"開群了"}))
                .await?
        )["open_notice"]["text"],
        "開群了"
    );
    // Stored as the bot reads it.
    let stored = settings::current(&e.db, &e.scope(CHAT), "welcome").await?;
    assert_eq!(stored["content"]["text"], "歡迎 {AT} 加入");
    // On record as the web's.
    let audits: Vec<String> = sqlx::query_scalar(&e.db.sql(
        "SELECT body FROM audit_log WHERE tenant=? AND action='setting_changed' AND user_id=?",
    ))
    .bind(&e.tenant)
    .bind(OWNER)
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(audits.len(), 12);
    for body in &audits {
        let body: Value = serde_json::from_str(body)?;
        assert_eq!(body["source"], "web");
        assert!(body["module"].is_string() && body["field"].is_string());
    }
    // Nothing was said in the owner's Telegram chat.
    assert!(
        api.changes_in(OWNER).is_empty(),
        "{:?}",
        api.changes_in(OWNER)
    );
    Ok(())
}

#[tokio::test]
async fn a_stranger_or_a_wrong_value_gets_the_bots_refusal() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let member = Browser::new(&e, &base, MEMBER).await?;
    // Not theirs: neither read nor written.
    assert_eq!(
        member
            .get(&format!("/api/g/{CHAT}/s/welcome"))
            .await?
            .status(),
        403
    );
    let (status, body) = member.set("welcome", "mention", json!(false)).await?;
    assert_eq!((status, body["error"].clone()), (403, json!("forbidden")));
    // Out of range: the bot's own words, as Telegram shows them.
    let (status, body) = owner.set("spam", "flood_limit", json!(1000)).await?;
    assert_eq!((status, body["error"].clone()), (400, json!("invalid")));
    assert_eq!(
        body["message"],
        editor::error_text(&anyhow::anyhow!("數字超出範圍。"), "zh-TW").unwrap()
    );
    // A switch the bot refuses until the owners' AI service is on.
    let (status, body) = owner.set("ai", "enabled", json!(true)).await?;
    assert_eq!(status, 400);
    assert_eq!(
        body["message"],
        editor::error_text(
            &anyhow::anyhow!("AI 功能尚未開啟：請業主先在私聊發 /ai 填入 API 並開啟總開關。"),
            "zh-TW"
        )
        .unwrap()
    );
    // A time of day that is none.
    let (status, _) = owner.set("night", "start_hour", json!("25:00")).await?;
    assert_eq!(status, 400);
    // A value of the wrong form, a field or a module that is not there.
    let (status, body) = owner.set("welcome", "mention", json!("yes")).await?;
    assert_eq!((status, body["error"].clone()), (400, json!("invalid")));
    let (status, _) = owner
        .set(
            "welcome",
            "buttons",
            json!([[{"text":"x","url":"no link"}]]),
        )
        .await?;
    assert_eq!(status, 400);
    let (status, _) = owner.set("welcome", "nothing", json!(1)).await?;
    assert_eq!(status, 404);
    assert_eq!(
        owner
            .get(&format!("/api/g/{CHAT}/s/nothing"))
            .await?
            .status(),
        404
    );
    // Nothing of it was stored, nor put on record.
    let spam = settings::current(&e.db, &e.scope(CHAT), "spam").await?;
    assert_ne!(spam["flood_limit"], 1000);
    let audits: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM audit_log WHERE tenant=? AND action='setting_changed'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(audits, 0);
    Ok(())
}

#[tokio::test]
async fn the_same_fields_telegram_input_is_let_go() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let waiting = |field: &str| settings::Session {
        chat: CHAT,
        module: "welcome".into(),
        field: field.into(),
        origin: None,
        sub: None,
    };
    let now = gouer::db::now();
    settings::save_session(&e.db, &e.tenant, OWNER, &waiting("media"), now).await?;
    assert_eq!(owner.set("welcome", "mention", json!(true)).await?.0, 200);
    // Another field's input still waits in Telegram.
    assert!(
        settings::session(&e.db, &e.tenant, OWNER, now)
            .await?
            .is_some_and(|s| s.field == "media")
    );
    settings::save_session(&e.db, &e.tenant, OWNER, &waiting("text"), now).await?;
    assert_eq!(
        owner
            .set("welcome", "text", json!({"text":"新的歡迎"}))
            .await?
            .0,
        200
    );
    // This one was answered on the page.
    assert!(
        settings::session(&e.db, &e.tenant, OWNER, now)
            .await?
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn a_file_from_the_page_is_used_by_its_token() -> Result<()> {
    let (e, api) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let member = Browser::new(&e, &base, MEMBER).await?;
    let send = |path: &str, bytes: Vec<u8>| {
        owner
            .client
            .post(format!("{base}{path}"))
            .header("cookie", &owner.cookie)
            .header("x-dashboard", "1")
            .body(bytes)
            .send()
    };
    let uploaded = send("/api/upload?kind=photo&name=a.png", PNG.to_vec()).await?;
    assert_eq!(uploaded.status(), 200);
    let uploaded: Value = uploaded.json().await?;
    assert_eq!(uploaded["kind"], "photo");
    let token = uploaded["token"].as_str().unwrap().to_owned();
    // Through the owner's own chat, quietly, and out again.
    let calls = api.calls();
    assert!(calls.iter().any(|(m, b)| m == "sendPhoto"
        && b["chat_id"] == OWNER
        && b["disable_notification"] == true));
    assert!(
        calls
            .iter()
            .any(|(m, b)| m == "deleteMessage" && b["message_id"] == 777)
    );
    // No such kind; nothing sent.
    assert_eq!(
        send("/api/upload?kind=sticker", PNG.to_vec())
            .await?
            .status(),
        400
    );
    assert_eq!(send("/api/upload?kind=photo", vec![]).await?.status(), 413);
    // The welcome's media, by the token.
    let (status, body) = owner
        .set("welcome", "media", json!({"upload":token}))
        .await?;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        (
            body["value"]["content"]["media_kind"].clone(),
            body["value"]["content"]["file_id"].clone()
        ),
        (json!("photo"), json!("uploaded-file"))
    );
    let (status, _) = owner
        .set("welcome", "media", json!({"upload":"nothing"}))
        .await?;
    assert_eq!(status, 400);
    // The page shows what is kept, to whoever may open the group's pages.
    let page = owner.json(&format!("/api/g/{CHAT}/s/welcome")).await?;
    assert_eq!(page["media"]["media"]["kind"], "photo");
    let url = page["media"]["media"]["url"].as_str().unwrap().to_owned();
    let preview = owner.get(&url).await?;
    assert_eq!(preview.status(), 200);
    assert_eq!(preview.headers()["content-type"], "image/png");
    assert_eq!(member.get(&url).await?.status(), 403);
    // Taken away.
    let (status, body) = owner.set("welcome", "media", json!(null)).await?;
    assert_eq!(status, 200);
    assert!(body["value"]["content"]["file_id"].is_null());
    assert_eq!(owner.get(&url).await?.status(), 404);
    // A token is its sender's, for half an hour.
    let config = dashboard::Config::parse(
        "http://127.0.0.1:9",
        "127.0.0.1:9",
        &e.tenant,
        false,
        7,
        "123456:ABCDEFGHIJKLMNOPQRSTUVWXYZ",
    )?;
    let site = dashboard::Site::new(e.clone(), Arc::default(), config);
    let token = site.keep_upload(OWNER, "photo", json!([]), AT);
    assert!(site.upload_of(OWNER, &token, AT + 60).is_some());
    assert!(site.upload_of(MEMBER, &token, AT + 60).is_none());
    assert!(
        site.upload_of(OWNER, &token, AT + dashboard::api::UPLOAD_SECONDS + 1)
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn what_reaches_the_private_chat_meanwhile_is_in_the_drawer() -> Result<()> {
    let (e, api) = setup().await?;
    // As the service has it: the bot's platform, kept for the drawer.
    let e = Engine {
        api: Arc::new(mirror::MirrorApi::new(api.clone())),
        ..e
    };
    const ON: i64 = 5_551_000;
    const OFF: i64 = 5_552_000;
    e.db.save_user(
        &e.tenant,
        &serde_json::from_value(json!({"id":ON,"first_name":"網頁上"}))?,
    )
    .await?;
    let base = serve(&e).await;
    let browser = Browser::new(&e, &base, ON).await?;
    assert_eq!(
        browser.json("/api/notifications").await?,
        json!({"items":[],"unread":0})
    );
    e.api
        .call(
            "sendMessage",
            json!({"chat_id":ON,"text":"<b>測試連線</b>成功 &amp; 完成","parse_mode":"HTML"}),
        )
        .await?;
    e.api
        .call("sendMessage", json!({"chat_id":OFF,"text":"不在網頁上"}))
        .await?;
    e.api
        .call("sendMessage", json!({"chat_id":CHAT,"text":"群裡"}))
        .await?;
    e.api
        .upload(
            "sendPhoto",
            "photo",
            PNG.to_vec(),
            "card.png",
            json!({"chat_id":ON,"caption":"名片預覽"}),
        )
        .await?;
    // A file the page itself passes through their chat is no notice.
    let sent = browser
        .client
        .post(format!("{base}/api/upload?kind=photo"))
        .header("cookie", &browser.cookie)
        .header("x-dashboard", "1")
        .body(PNG.to_vec())
        .send()
        .await?;
    assert_eq!(sent.status(), 200);
    let drawer = browser.json("/api/notifications").await?;
    assert_eq!(drawer["unread"], 2);
    let items = drawer["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(
        (items[0]["kind"].clone(), items[0]["text"].clone()),
        (json!("photo"), json!("名片預覽"))
    );
    assert_eq!(
        (items[1]["kind"].clone(), items[1]["text"].clone()),
        (json!("text"), json!("測試連線成功 & 完成"))
    );
    assert!(items[1]["id"].is_string() && items[1]["at"].is_i64());
    // Its edits and its removal follow Telegram (by its numbers, 500 and 777).
    e.api
        .call(
            "editMessageText",
            json!({"chat_id":ON,"message_id":500,"text":"改過"}),
        )
        .await?;
    e.api
        .call("deleteMessage", json!({"chat_id":ON,"message_id":777}))
        .await?;
    let drawer = browser.json("/api/notifications").await?;
    assert_eq!(drawer["items"].as_array().unwrap().len(), 1);
    assert_eq!(drawer["items"][0]["text"], "改過");
    // Seen; a new one is unseen.
    assert_eq!(
        browser
            .post("/api/notifications/read", json!({}))
            .await?
            .json::<Value>()
            .await?["ok"],
        true
    );
    assert_eq!(browser.json("/api/notifications").await?["unread"], 0);
    e.api
        .call("sendMessage", json!({"chat_id":ON,"text":"又一則"}))
        .await?;
    assert_eq!(browser.json("/api/notifications").await?["unread"], 1);
    // Telegram got every one of them.
    let calls = api.calls();
    for chat in [ON, OFF, CHAT] {
        assert!(
            calls
                .iter()
                .any(|(m, b)| m == "sendMessage" && b["chat_id"] == chat)
        );
    }
    // Signed out: nothing is kept for them any more.
    browser.post("/api/logout", json!({})).await?;
    assert!(mirror::notices(ON).0.is_empty());
    e.api
        .call("sendMessage", json!({"chat_id":ON,"text":"離開後"}))
        .await?;
    assert!(mirror::notices(ON).0.is_empty());
    Ok(())
}

#[test]
fn pins_keep_known_pages_once() {
    use shortcuts::{MAX, clean, migrate, valid_page};
    assert!(valid_page("welcome") && valid_page("ai-service") && valid_page("my_tags"));
    for bad in ["", "Welcome", "a/b", "cb:m:#:welcome", &"a".repeat(41)] {
        assert!(!valid_page(bad), "{bad}");
    }
    for (old, page) in [
        ("cb:m:#:welcome", Some("welcome")),
        ("cb:m:#:verification:more", Some("verification")),
        ("cb:m:#:cleanup", Some("spam")),
        ("cb:m:#:reactlimit", Some("spam")),
        ("cb:m:#:linkblock", Some("spam")),
        ("cb:m:#:warn", Some("spam")),
        ("cb:m:#:keywords", Some("keywords")),
        ("cb:m:#:kwreply", Some("keywords")),
        ("cb:lib:kw:#:#", Some("keywords")),
        ("cb:lib:ann:#:#", Some("announcements")),
        ("cb:st:#", Some("stats")),
        ("cb:gc:#", Some("commands")),
        ("cb:perm:#", Some("access")),
        ("cb:imp:#", Some("import")),
        ("cb:tag:#", Some("tags")),
        ("cb:rxlist:#:#", Some("reaction")),
        ("cb:manage:#", Some("overview")),
        ("cb:home", None),
        ("cb:bindui:#", None),
        ("url:t.me/#", None),
    ] {
        assert_eq!(migrate(old).as_deref(), page, "{old}");
    }
    let pages = |list: &[&str]| list.iter().map(|p| p.to_string()).collect::<Vec<_>>();
    assert_eq!(
        clean(
            pages(&["welcome", "welcome", " spam ", "Bad", "nothing"]),
            |p| p != "nothing"
        ),
        pages(&["welcome", "spam"])
    );
    let many: Vec<String> = (0..30).map(|n| format!("page{n}")).collect();
    assert_eq!(clean(many, |_| true).len(), MAX);
}

#[tokio::test]
async fn pins_are_kept_and_old_shortcuts_read_as_pages() -> Result<()> {
    let (e, _) = setup().await?;
    // What 10-20 kept: the Telegram panel's buttons by their keys.
    let old = json!([
        {"key":"cb:m:#:welcome","label":"歡迎語"},
        {"key":"cb:m:#:cleanup","label":"清理"},
        {"key":"cb:lib:ann:#:#","label":"定時訊息"},
        {"key":"cb:st:#","label":"統計"},
        {"key":"cb:bogus:#","label":"沒有這頁"},
        {"key":"cb:m:#:welcome","label":"又一次"},
        {"key":"cb:gc:#","label":"群組指令"}
    ]);
    sqlx::query(
        &e.db.sql(
            "INSERT INTO dashboard_shortcuts (tenant,user_id,body,updated_at) VALUES (?,?,?,?)",
        ),
    )
    .bind(&e.tenant)
    .bind(OWNER)
    .bind(old.to_string())
    .bind(AT)
    .execute(&e.db.pool)
    .await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    assert_eq!(
        owner.json("/api/me").await?["pins"],
        json!(["welcome", "spam", "announcements", "stats", "commands"])
    );
    let saved: Value = owner
        .post(
            "/api/pins",
            json!({"pins":["keywords","welcome","keywords","Bad Page","no-such-page"]}),
        )
        .await?
        .json()
        .await?;
    assert_eq!(saved, json!({"ok":true,"pins":["keywords","welcome"]}));
    // Kept in the new form.
    let body: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM dashboard_shortcuts WHERE tenant=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(OWNER)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(
        serde_json::from_str::<Value>(&body)?,
        json!(["keywords", "welcome"])
    );
    assert_eq!(
        owner.json("/api/me").await?["pins"],
        json!(["keywords", "welcome"])
    );
    // Too many at once is no list.
    let flood: Vec<String> = (0..60).map(|n| format!("p{n}")).collect();
    assert_eq!(
        owner
            .post("/api/pins", json!({"pins":flood}))
            .await?
            .status(),
        400
    );
    Ok(())
}

#[test]
fn a_hand_made_pattern_keeps_what_the_group_would_and_refuses_the_vague() {
    use gouer::moderation::memory::{Hand, Refused, by_hand};
    // A pasted ad: two telltale words make a combination, as in a group.
    assert_eq!(
        by_hand(Hand::Text, "專業代收 日賺5000 跑分 私聊"),
        Ok(("代收+日赚5000+跑分".to_owned(), "words"))
    );
    // Otherwise its first 25 characters, normalized, whatever its length.
    let long = "這是一段很長的廣告文字，內容是介紹某個平台的各種優惠活動與聯繫方式，歡迎大家加入";
    let (kept, kind) = by_hand(Hand::Text, long).unwrap();
    assert_eq!((kept.chars().count(), kind), (25, "text"));
    assert!(kept.starts_with("这是一段很长的广告文字"));
    assert_eq!(by_hand(Hand::Text, "加我"), Err(Refused::Short));
    // Words: each normalized, once; any separator.
    assert_eq!(
        by_hand(Hand::Words, " 代收  跑分+代收，USDT "),
        Ok(("usdt+代收+跑分".to_owned(), "words"))
    );
    assert_eq!(by_hand(Hand::Words, "跑分"), Err(Refused::Words));
    assert_eq!(
        by_hand(Hand::Words, "跑分專家"),
        Ok(("跑分专家".to_owned(), "words"))
    );
    assert_eq!(by_hand(Hand::Words, "代收 a"), Err(Refused::Words));
    assert_eq!(
        by_hand(Hand::Words, "aa bb cc dd ee ff gg"),
        Err(Refused::Words)
    );
    assert_eq!(by_hand(Hand::Words, "   "), Err(Refused::Words));
}

#[tokio::test]
async fn the_memory_is_searched_added_to_and_pruned_on_the_page() -> Result<()> {
    use gouer::moderation::memory;
    let (e, _) = setup().await?;
    let (db, tenant) = (&e.db, e.tenant.as_str());
    // What the AI and a group taught already.
    let earlier = gouer::db::now() - 100;
    memory::learn(db, tenant, "日赚5000 洗米 私聊", "跑分", "ai", earlier).await?;
    memory::learn(
        db,
        tenant,
        "高价收U 秒到账 联系",
        "收U广告",
        "admin",
        earlier + 1,
    )
    .await?;
    let base = serve(&e).await;
    let client = reqwest::Client::new();
    let owner = auth::open(db, tenant, OWNER, "link", "", 7, gouer::db::now()).await?;
    let member = auth::open(db, tenant, MEMBER, "link", "", 7, gouer::db::now()).await?;
    let get = |cookie: String, query: &str| {
        client
            .get(format!("{base}/api/memory?{query}"))
            .header("cookie", cookie)
            .send()
    };
    let post = |cookie: String, body: Value| {
        client
            .post(format!("{base}/api/memory"))
            .header("cookie", cookie)
            .header("x-dashboard", "1")
            .json(&body)
            .send()
    };
    let own = format!("gouer_dashboard={owner}");
    // Only for whom /ai is open.
    let me: Value = client
        .get(format!("{base}/api/me"))
        .header("cookie", &own)
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(me["flags"]["ai"], true);
    assert_eq!(
        get(format!("gouer_dashboard={member}"), "tab=ads")
            .await?
            .status(),
        403
    );
    assert_eq!(
        post(
            format!("gouer_dashboard={member}"),
            json!({"action":"test","text":"x"})
        )
        .await?
        .status(),
        403
    );
    // Listed, newest first, with where each came from; searched; filtered.
    let all: Value = get(own.clone(), "tab=ads").await?.json().await?;
    assert_eq!(all["total"], 2);
    assert_eq!(all["counts"]["ads"], 2);
    assert_eq!(all["items"][0]["source"], "admin");
    let taught: Value = get(own.clone(), "tab=ads&kept=taught")
        .await?
        .json()
        .await?;
    assert_eq!(taught["total"], 1);
    let learned: Value = get(own.clone(), "tab=ads&kept=learned&q=%E6%B4%97%E7%B1%B3")
        .await?
        .json()
        .await?;
    assert_eq!(learned["total"], 1);
    let by_reason: Value = get(own.clone(), "tab=ads&q=%E6%94%B6U")
        .await?
        .json()
        .await?;
    assert_eq!(by_reason["items"][0]["reason"], "收U广告");
    let wildcard: Value = get(own.clone(), "tab=ads&q=%25").await?.json().await?;
    assert_eq!(wildcard["total"], 0);
    // A preview says what would be kept; nothing is kept by it.
    let preview: Value = post(
        own.clone(),
        json!({"action":"preview","hand":"words","text":"代收 跑分"}),
    )
    .await?
    .json()
    .await?;
    assert_eq!(
        (
            preview["ok"].clone(),
            preview["pattern"].clone(),
            preview["kept"].clone()
        ),
        (json!(true), json!("代收+跑分"), json!(false))
    );
    let vague: Value = post(
        own.clone(),
        json!({"action":"preview","hand":"words","text":"跑分"}),
    )
    .await?
    .json()
    .await?;
    assert_eq!(vague["code"], "words");
    // A message the AI missed, added by hand: caught from now on.
    let missed = "全網最低價代收跑分，日結秒到，詳情私聊";
    let before: Value = post(own.clone(), json!({"action":"test","text":missed}))
        .await?
        .json()
        .await?;
    assert_eq!(before["result"], "nothing");
    let added: Value = post(
        own.clone(),
        json!({"action":"add","hand":"words","text":"代收 跑分","reason":"跑分廣告"}),
    )
    .await?
    .json()
    .await?;
    assert_eq!(
        (added["ok"].clone(), added["renewed"].clone()),
        (json!(true), json!(false))
    );
    let after: Value = post(own.clone(), json!({"action":"test","text":missed}))
        .await?
        .json()
        .await?;
    assert_eq!(
        (after["result"].clone(), after["pattern"].clone()),
        (json!("ad"), json!("代收+跑分"))
    );
    // A test counts no hit; the bot's own check does.
    assert_eq!(hits_of(&e, "代收+跑分").await?, 0);
    assert!(matches!(
        memory::know(db, tenant, missed).await?,
        memory::Known::Ad(..)
    ));
    assert_eq!(hits_of(&e, "代收+跑分").await?, 1);
    let kept: Value = get(own.clone(), "tab=ads&kept=taught")
        .await?
        .json()
        .await?;
    assert_eq!(kept["items"][0]["source"], "manual");
    assert_eq!(kept["items"][0]["reason"], "跑分廣告");
    // The same words in another order are the same pattern: renewed.
    let again: Value = post(
        own.clone(),
        json!({"action":"add","hand":"words","text":"跑分+代收","reason":"再次"}),
    )
    .await?
    .json()
    .await?;
    assert_eq!(
        (again["pattern"].clone(), again["renewed"].clone()),
        (json!("代收+跑分"), json!(true))
    );
    // A freed text stops a pattern that holds it.
    memory::forget(db, tenant, "正常聊天内容不是广告", None, AT).await?;
    let freed: Value = post(
        own.clone(),
        json!({"action":"add","hand":"text","text":"正常聊天内容不是广告"}),
    )
    .await?
    .json()
    .await?;
    assert_eq!(freed["code"], "freed");
    let listed: Value = get(own.clone(), "tab=freed").await?.json().await?;
    assert_eq!(listed["total"], 1);
    let text = listed["items"][0]["pattern"].as_str().unwrap().to_owned();
    let unfreed: Value = post(own.clone(), json!({"action":"unfree","pattern":text}))
        .await?
        .json()
        .await?;
    assert_eq!(unfreed["gone"], 1);
    // Deleted: messages like it go to the AI again.
    let gone: Value = post(
        own.clone(),
        json!({"action":"delete","pattern":"代收+跑分"}),
    )
    .await?
    .json()
    .await?;
    assert_eq!(gone["gone"], 1);
    let after: Value = post(own.clone(), json!({"action":"test","text":missed}))
        .await?
        .json()
        .await?;
    assert_eq!(after["result"], "nothing");
    Ok(())
}
/// How many messages a kept pattern caught.
async fn hits_of(e: &Engine, pattern: &str) -> Result<i64> {
    Ok(sqlx::query_scalar::<_, i64>(
        &e.db
            .sql("SELECT hits FROM ad_memory WHERE tenant=? AND pattern=?"),
    )
    .bind(&e.tenant)
    .bind(pattern)
    .fetch_one(&e.db.pool)
    .await?)
}
