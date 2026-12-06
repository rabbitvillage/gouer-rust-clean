//! 網頁後台「私聊層級」(10-21, 1.1 補五十五, 區 H): the pages beside the
//! groups on the web — 語言與時區, 我的標籤, 授權名單, 業主與權限, AI 服務,
//! 廣播, 按鈕目錄, and the memory's record — each the bot's own private page,
//! with its checks of who may do what asked at each request, its revision,
//! its record and its refusals in the person's words.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        broadcast,
        engine::Engine,
        operators,
    },
    dashboard::{self, auth},
    db::Database,
    moderation::ai,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, Once};

const CHAT: i64 = -1001;
const OWNER: i64 = 2;
const MEMBER: i64 = 7;
/// An engineer (GOUER_ENGINEER_USERS): never named on any page.
const ENGINEER: i64 = 4242;
const AT: i64 = 1_800_000_000;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

static SET: Once = Once::new();
fn served() -> &'static str {
    static TENANT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TENANT.get_or_init(|| format!("dashp{}", uuid::Uuid::new_v4().simple()))
}
/// OWNER owns the bot and ENGINEER is its engineer in this test binary; the
/// deployment has a dashboard.
fn deployment() {
    SET.call_once(|| {
        unsafe {
            std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string());
            std::env::set_var("GOUER_ENGINEER_USERS", ENGINEER.to_string());
        };
        dashboard::set_global(Some(
            dashboard::Config::parse(
                "https://dashboard.example",
                "127.0.0.1:18789",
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
            "getChatAdministrators" => json!([
                {"status":"creator","user":{"id":OWNER}},
                {"status":"administrator","user":{"id":MEMBER},"can_delete_messages":true}
            ]),
            "getMe" => json!({"id":99,"is_bot":true,"first_name":"示範群管","username":"test_bot"}),
            // Telegram sends back the message with the buttons it kept.
            m if m.starts_with("send") => match body.get("reply_markup") {
                Some(markup) => {
                    json!({"message_id":500,"date":AT,"chat":{"id":body["chat_id"]},"reply_markup":markup})
                }
                None => json!({"message_id":500,"date":AT,"chat":{"id":body["chat_id"]}}),
            },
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
/// The bot, CHAT bound by OWNER; `sealing` gives the host an ENCRYPTION_KEY.
async fn setup_with(sealing: bool) -> Result<(Engine, Arc<Api>)> {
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
        ai: Arc::new(ai::Service::new(sealing.then_some([7u8; 32]))),
    };
    e.bind(CHAT, OWNER).await?;
    for (id, name) in [(OWNER, "業主"), (MEMBER, "成員"), (ENGINEER, "工程")] {
        e.db.save_user(
            &e.tenant,
            &serde_json::from_value(
                json!({"id":id,"first_name":name,"username":format!("user{id}")}),
            )?,
        )
        .await?;
    }
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
async fn setup() -> Result<(Engine, Arc<Api>)> {
    setup_with(false).await
}
async fn serve(e: &Engine) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let config = dashboard::Config::parse(
        &format!("http://{address}"),
        &address.to_string(),
        &e.tenant,
        false,
        7,
        "123456:ABCDEFGHIJKLMNOPQRSTUVWXYZ",
    )
    .unwrap();
    let app = dashboard::router(e.clone(), Arc::default(), config);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}")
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
    async fn get(&self, path: &str) -> Result<(u16, Value)> {
        let response = self
            .client
            .get(format!("{}{path}", self.base))
            .header("cookie", &self.cookie)
            .send()
            .await?;
        let status = response.status().as_u16();
        Ok((status, response.json().await.unwrap_or(Value::Null)))
    }
    async fn post(&self, path: &str, body: Value) -> Result<(u16, Value)> {
        let response = self
            .client
            .post(format!("{}{path}", self.base))
            .header("cookie", &self.cookie)
            .header("x-dashboard", "1")
            .json(&body)
            .send()
            .await?;
        let status = response.status().as_u16();
        Ok((status, response.json().await.unwrap_or(Value::Null)))
    }
}
fn request() -> String {
    format!("web:{}", uuid::Uuid::new_v4())
}
/// The audit rows of `action`, newest first.
async fn audits(e: &Engine, action: &str) -> Result<Vec<Value>> {
    let rows: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM audit_log WHERE tenant=? AND action=? ORDER BY id DESC"),
    )
    .bind(&e.tenant)
    .bind(action)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(rows
        .iter()
        .map(|b| serde_json::from_str(b).unwrap_or(Value::Null))
        .collect())
}

#[tokio::test]
async fn language_and_time_zone_are_the_bots_own_preferences() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let member = Browser::new(&e, &base, MEMBER).await?;
    let (status, prefs) = member.get("/api/p/private/prefs").await?;
    assert_eq!(status, 200);
    assert_eq!(prefs["common"][0], "Asia/Taipei");
    assert!(
        prefs["timezones"]
            .as_array()
            .unwrap()
            .iter()
            .any(|z| z == "Europe/Amsterdam")
    );
    // One part at a time; the other is kept.
    let (status, set) = member
        .post("/api/p/private/prefs", json!({"timezone":"Asia/Tokyo"}))
        .await?;
    assert_eq!(
        (status, set["timezone"].clone()),
        (200, json!("Asia/Tokyo"))
    );
    let (status, set) = member
        .post("/api/p/private/prefs", json!({"language":"en"}))
        .await?;
    assert_eq!(
        (status, set["language"].clone(), set["timezone"].clone()),
        (200, json!("en"), json!("Asia/Tokyo"))
    );
    assert_eq!(
        e.db.preferences(&e.tenant, MEMBER).await?,
        ("en".to_owned(), "Asia/Tokyo".to_owned())
    );
    // Refused in the person's (new) language.
    let (status, bad) = member
        .post("/api/p/private/prefs", json!({"timezone":"Mars/Base"}))
        .await?;
    assert_eq!(status, 400);
    assert!(bad["message"].as_str().unwrap().contains("time zone"));
    // Without the page's own header: not a change from the page.
    let bare = reqwest::Client::new()
        .post(format!("{base}/api/p/private/prefs"))
        .header("cookie", &member.cookie)
        .json(&json!({"language":"zh-TW"}))
        .send()
        .await?;
    assert_eq!(bare.status(), 403);
    Ok(())
}

#[tokio::test]
async fn the_pages_own_language_is_not_the_bots() -> Result<()> {
    let (e, api) = setup().await?;
    let base = serve(&e).await;
    let member = Browser::new(&e, &base, MEMBER).await?;
    e.db.set_preferences(&e.tenant, MEMBER, "zh-CN", "Asia/Shanghai")
        .await?;
    // The page's globe (x-dashboard-lang): its words, never the bot's
    // language for the person.
    let english = |request: reqwest::RequestBuilder| {
        request
            .header("cookie", &member.cookie)
            .header("x-dashboard-lang", "en")
    };
    let prefs: Value = english(member.client.get(format!("{base}/api/p/private/prefs")))
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(prefs["language"], "zh-CN");
    let bad = english(member.client.post(format!("{base}/api/p/private/prefs")))
        .header("x-dashboard", "1")
        .json(&json!({"timezone":"Mars/Base"}))
        .send()
        .await?;
    assert_eq!(bad.status(), 400);
    let bad: Value = bad.json().await?;
    assert!(bad["message"].as_str().unwrap().contains("time zone"));
    // Chosen on the page: the bot's own, and Telegram is not written to.
    let set = english(member.client.post(format!("{base}/api/p/private/prefs")))
        .header("x-dashboard", "1")
        .json(&json!({"language":"zh-TW"}))
        .send()
        .await?;
    assert_eq!(set.status(), 200);
    assert_eq!(
        e.db.preferences(&e.tenant, MEMBER).await?,
        ("zh-TW".to_owned(), "Asia/Shanghai".to_owned())
    );
    assert!(
        api.calls()
            .iter()
            .all(|(method, _)| !method.starts_with("send")),
        "{:?}",
        api.calls()
    );
    Ok(())
}

#[tokio::test]
async fn tags_are_made_listed_with_their_groups_and_removed() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let (status, made) = owner
        .post("/api/p/private/tags", json!({"name":"客戶群"}))
        .await?;
    assert_eq!(status, 200);
    let tag = made["tags"][0]["id"].as_i64().unwrap();
    // On a group (from the group's own page in Telegram): listed under it.
    gouer::bot::groupcmds::toggle_tag(&e.db, &e.tenant, OWNER, tag, CHAT).await?;
    let (_, listed) = owner.get("/api/p/private/tags").await?;
    assert_eq!(listed["tags"][0]["count"], 1);
    assert_eq!(listed["tags"][0]["groups"][0]["id"], CHAT);
    assert_eq!(listed["max"], 20);
    // The same name twice: the bot's own refusal, in words.
    let (status, twice) = owner
        .post("/api/p/private/tags", json!({"name":"客戶群"}))
        .await?;
    assert_eq!((status, twice["error"].clone()), (400, json!("invalid")));
    assert!(twice["message"].as_str().unwrap().contains("同名"));
    // Another person's tags are their own.
    let member = Browser::new(&e, &base, MEMBER).await?;
    assert_eq!(
        member.get("/api/p/private/tags").await?.1["tags"],
        json!([])
    );
    let (status, gone) = owner
        .post("/api/p/private/tags/delete", json!({"id":tag}))
        .await?;
    assert_eq!((status, gone["tags"].clone()), (200, json!([])));
    Ok(())
}

#[tokio::test]
async fn the_authorized_list_is_the_owners_and_read_from_a_group() -> Result<()> {
    let (e, api) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let member = Browser::new(&e, &base, MEMBER).await?;
    // Not an owner, and not from a group they operate the bot in: nothing.
    assert_eq!(member.get("/api/p/private/operators").await?.0, 403);
    assert_eq!(
        member
            .get(&format!("/api/p/private/operators?back={CHAT}"))
            .await?
            .0,
        403
    );
    assert_eq!(
        member
            .post("/api/p/private/operators", json!({"entries":["7"]}))
            .await?
            .0,
        403
    );
    // The owner edits it as in Telegram: an id, an unknown name, the bot.
    let (status, edited) = owner
        .post(
            "/api/p/private/operators",
            json!({"entries":[MEMBER.to_string(),"@nobody","99"],"request":request()}),
        )
        .await?;
    assert_eq!(status, 200);
    assert_eq!(edited["done"]["added"][0]["id"], MEMBER);
    assert_eq!(edited["done"]["added"][0]["username"], "user7");
    assert_eq!(edited["done"]["unknown"], json!(["@nobody", "99"]));
    assert_eq!(edited["list"][0]["name"], "成員");
    assert_eq!(edited["owner"], true);
    assert_eq!(operators::list(&e.db, &e.tenant).await?, vec![MEMBER]);
    assert_eq!(
        audits(&e, "operators_changed").await?[0]["added"],
        json!([MEMBER])
    );
    // Listed, in the owner's group: the names, read only.
    let (status, read) = member
        .get(&format!("/api/p/private/operators?back={CHAT}"))
        .await?;
    assert_eq!((status, read["owner"].clone()), (200, json!(false)));
    assert_eq!(read["list"][0]["id"], MEMBER);
    // Where they stand, group by group, as the platform says; asked once a
    // minute at most.
    let (status, seats) = owner
        .get(&format!("/api/p/private/operators/{MEMBER}/seats"))
        .await?;
    assert_eq!(status, 200);
    assert_eq!(seats["administers"][0]["id"], CHAT);
    let asked = |api: &Api| {
        api.calls()
            .iter()
            .filter(|(m, _)| m == "getChatAdministrators")
            .count()
    };
    let before = asked(&api);
    owner
        .get(&format!("/api/p/private/operators/{MEMBER}/seats"))
        .await?;
    assert_eq!(asked(&api), before);
    assert_eq!(
        member
            .get(&format!("/api/p/private/operators/{MEMBER}/seats"))
            .await?
            .0,
        403
    );
    // The whole text as typed in Telegram: `- id` removes.
    let (status, removed) = owner
        .post(
            "/api/p/private/operators",
            json!({"text":format!("- {MEMBER}")}),
        )
        .await?;
    assert_eq!(status, 200);
    assert_eq!(removed["done"]["removed"][0]["id"], MEMBER);
    assert_eq!(removed["list"], json!([]));
    // One by one too.
    operators::add(&e.db, &e.tenant, MEMBER, OWNER, AT).await?;
    let (status, one) = owner
        .post("/api/p/private/operators/remove", json!({"user":MEMBER}))
        .await?;
    assert_eq!(
        (status, one["done"]["removed_one"].clone()),
        (200, json!(true))
    );
    Ok(())
}

#[tokio::test]
async fn the_standing_tree_is_the_owners_and_names_no_engineer() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    operators::add(&e.db, &e.tenant, MEMBER, OWNER, AT).await?;
    let member = Browser::new(&e, &base, MEMBER).await?;
    assert_eq!(member.get("/api/p/private/standing").await?.0, 403);
    for viewer in [OWNER, ENGINEER] {
        let browser = Browser::new(&e, &base, viewer).await?;
        let (status, tree) = browser.get("/api/p/private/standing").await?;
        assert_eq!(status, 200, "{viewer}");
        assert_eq!(tree["owners"][0]["id"], OWNER);
        assert_eq!(tree["operators"][0]["id"], MEMBER);
        assert_eq!(tree["principals"]["same_as_owners"], true);
        assert_eq!(tree["groups"], 1);
        assert!(
            !tree.to_string().contains(&ENGINEER.to_string()),
            "an engineer is named nowhere"
        );
        assert!(
            tree["me"]["commands"]
                .as_array()
                .unwrap()
                .contains(&json!("ai"))
        );
    }
    Ok(())
}

#[tokio::test]
async fn ai_service_changes_follow_access_and_revision() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let member = Browser::new(&e, &base, MEMBER).await?;
    assert_eq!(member.get("/api/p/private/ai").await?.0, 403);
    let (status, page) = owner.get("/api/p/private/ai").await?;
    assert_eq!(status, 200);
    assert_eq!(page["access"], "full");
    assert_eq!(page["base"], "https://opencode.ai/zen");
    let revision = page["revision"].as_i64().unwrap();
    // A field, through the bot's own check.
    let (status, changed) = owner
        .post(
            "/api/p/private/ai",
            json!({"revision":revision,"action":"field","field":"screen","value":"jev-2","request":request()}),
        )
        .await?;
    assert_eq!(
        (status, changed["screen_model"].clone()),
        (200, json!("jev-2"))
    );
    assert_eq!(
        audits(&e, "ai_service_changed").await?[0]["screen_model"],
        "jev-2"
    );
    // From the page as it was before: reload.
    let (status, stale) = owner
        .post(
            "/api/p/private/ai",
            json!({"revision":revision,"action":"field","field":"screen","value":"jev-3"}),
        )
        .await?;
    assert_eq!((status, stale["error"].clone()), (409, json!("stale")));
    let revision = changed["revision"].as_i64().unwrap();
    // A wrong model name: the bot's own words.
    let (status, wrong) = owner
        .post(
            "/api/p/private/ai",
            json!({"revision":revision,"action":"field","field":"review","value":["ok","bad name"]}),
        )
        .await?;
    assert_eq!(status, 400);
    assert!(wrong["message"].as_str().unwrap().contains("複審模型"));
    // Not filled in (no key): the switch stays off; the test asks nothing.
    let (status, off) = owner
        .post(
            "/api/p/private/ai",
            json!({"revision":revision,"action":"on"}),
        )
        .await?;
    assert_eq!(status, 400);
    assert!(off["message"].as_str().unwrap().contains("金鑰"));
    let (status, _) = owner.post("/api/p/private/ai/test", json!({})).await?;
    assert_eq!(status, 400);
    // Opened to 授權名單: a listed member sets the models, not the address.
    let (status, opened) = owner
        .post(
            "/api/p/private/ai",
            json!({"revision":revision,"action":"listed_on"}),
        )
        .await?;
    assert_eq!(
        (status, opened["listed_access"].clone()),
        (200, json!(true))
    );
    operators::add(&e.db, &e.tenant, MEMBER, OWNER, AT).await?;
    let (status, listed) = member.get("/api/p/private/ai").await?;
    assert_eq!(status, 200);
    assert_eq!(
        (
            listed["access"].clone(),
            listed["base"].clone(),
            listed["listed_access"].clone(),
            listed["base_set"].clone()
        ),
        (json!("listed"), Value::Null, Value::Null, json!(true))
    );
    let revision = listed["revision"].as_i64().unwrap();
    for (action, field) in [("field", "base"), ("key", ""), ("listed_off", "")] {
        let (status, _) = member
            .post(
                "/api/p/private/ai",
                json!({"revision":revision,"action":action,"field":field,"value":"https://x.example"}),
            )
            .await?;
        assert_eq!(status, 403, "{action} {field}");
    }
    let (status, set) = member
        .post(
            "/api/p/private/ai",
            json!({"revision":revision,"action":"field","field":"climit","value":5}),
        )
        .await?;
    assert_eq!((status, set["chat_daily_limit"].clone()), (200, json!(5)));
    Ok(())
}

#[tokio::test]
async fn the_ai_key_is_sealed_at_once_and_never_shown() -> Result<()> {
    const KEY: &str = "sk-secret-key-0123456789";
    // No ENCRYPTION_KEY on the host: no key is taken.
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let revision = owner.get("/api/p/private/ai").await?.1["revision"]
        .as_i64()
        .unwrap();
    let (status, refused) = owner
        .post(
            "/api/p/private/ai",
            json!({"revision":revision,"action":"key","value":KEY}),
        )
        .await?;
    assert_eq!(status, 400);
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("ENCRYPTION_KEY")
    );
    // With one: sealed, its last four shown, and nowhere plain.
    let (e, _) = setup_with(true).await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let revision = owner.get("/api/p/private/ai").await?.1["revision"]
        .as_i64()
        .unwrap();
    let (status, short) = owner
        .post(
            "/api/p/private/ai",
            json!({"revision":revision,"action":"key","value":"short"}),
        )
        .await?;
    assert_eq!(status, 400);
    assert!(!short.to_string().contains("short\""));
    let (status, page) = owner
        .post(
            "/api/p/private/ai",
            json!({"revision":revision,"action":"key","value":KEY}),
        )
        .await?;
    assert_eq!(status, 200);
    assert_eq!(
        (page["key_set"].clone(), page["key_hint"].clone()),
        (json!(true), json!("6789"))
    );
    assert!(!page.to_string().contains(KEY));
    let (config, _) = ai::service_config(&e.db, &e.tenant).await?;
    assert!(!config.key.is_empty() && !config.key.contains(KEY));
    for table in ["audit_log", "inbox", "update_archive", "settings", "jobs"] {
        let found: i64 = sqlx::query_scalar(&e.db.sql(&format!(
            "SELECT COUNT(*) FROM {table} WHERE tenant=? AND body LIKE ?"
        )))
        .bind(&e.tenant)
        .bind(format!("%{KEY}%"))
        .fetch_one(&e.db.pool)
        .await?;
        assert_eq!(found, 0, "{table}");
    }
    assert_eq!(audits(&e, "ai_service_key_set").await?.len(), 1);
    // Filled in now: the switch goes on; clearing the key turns it off.
    let revision = page["revision"].as_i64().unwrap();
    let (status, on) = owner
        .post(
            "/api/p/private/ai",
            json!({"revision":revision,"action":"on"}),
        )
        .await?;
    assert_eq!((status, on["enabled"].clone()), (200, json!(true)));
    let revision = on["revision"].as_i64().unwrap();
    let (status, cleared) = owner
        .post(
            "/api/p/private/ai",
            json!({"revision":revision,"action":"clear_key"}),
        )
        .await?;
    assert_eq!(status, 200);
    assert_eq!(
        (cleared["key_set"].clone(), cleared["enabled"].clone()),
        (json!(false), json!(false))
    );
    Ok(())
}

#[tokio::test]
async fn a_broadcast_is_previewed_then_sent_once_a_day() -> Result<()> {
    let (e, _) = setup().await?;
    // Clone buyers are the deployment's, not a tenant's: on a shared test
    // database (PostgreSQL) earlier test binaries leave buyers behind, and
    // they would be counted among the recipients here.
    sqlx::query(&e.db.sql("DELETE FROM child_bots"))
        .execute(&e.db.pool)
        .await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let member = Browser::new(&e, &base, MEMBER).await?;
    assert_eq!(member.get("/api/p/private/broadcast").await?.0, 403);
    // MEMBER brought the bot into the group: the free audience.
    broadcast::record_activation(&e.db, &e.tenant, CHAT, MEMBER, "added", AT).await?;
    let (status, page) = owner.get("/api/p/private/broadcast").await?;
    assert_eq!(status, 200);
    assert_eq!(page["counts"]["free"], 1);
    assert_eq!(page["daily_limit"], 1);
    // 💬 私聊過的人 (1.1 補六十五): counted, off until ticked; the switch
    // goes both ways.
    e.db.note_contact(
        &e.tenant,
        gouer::db::contacts::Contact {
            user: 7_001,
            blocked: false,
        },
        AT,
    )
    .await?;
    let (_, page) = owner.get("/api/p/private/broadcast").await?;
    assert_eq!(page["chatted"], false);
    assert!(page["counts"]["chatted"].as_i64().unwrap() >= 1, "{page}");
    let (status, page) = owner
        .post(
            "/api/p/private/broadcast",
            json!({"revision":page["revision"],"chatted":true}),
        )
        .await?;
    assert_eq!((status, page["chatted"].clone()), (200, json!(true)));
    let (status, page) = owner
        .post(
            "/api/p/private/broadcast",
            json!({"revision":page["revision"],"chatted":false}),
        )
        .await?;
    assert_eq!((status, page["chatted"].clone()), (200, json!(false)));
    let revision = page["revision"].as_i64().unwrap();
    // Nothing to send yet: refused in the bot's words.
    let (status, empty) = owner
        .post(
            "/api/p/private/broadcast/preview",
            json!({"revision":revision}),
        )
        .await?;
    assert_eq!(status, 400);
    assert!(empty["message"].as_str().unwrap().contains("內容"));
    // The content (with its formatting) and a button, as the page sends them.
    let (status, page) = owner
        .post(
            "/api/p/private/broadcast",
            json!({
                "revision": revision,
                "content": {"text":"新功能上線","entities":[{"type":"bold","offset":0,"length":3}]},
                "buttons": [[{"text":"看看","url":"https://example.com"}]],
            }),
        )
        .await?;
    assert_eq!(status, 200);
    assert_eq!(page["content"]["text"], "新功能上線");
    assert_eq!(page["content"]["entities"][0]["type"], "bold");
    assert_eq!(page["buttons"][0][0]["url"], "https://example.com");
    let revision = page["revision"].as_i64().unwrap();
    // Sent without a preview: refused.
    let (status, _) = owner
        .post(
            "/api/p/private/broadcast/send",
            json!({"revision":revision,"request":request()}),
        )
        .await?;
    assert_eq!(status, 400);
    // The preview, into the owner's own Telegram chat as well.
    let (status, preview) = owner
        .post(
            "/api/p/private/broadcast/preview",
            json!({"revision":revision,"telegram":true}),
        )
        .await?;
    assert_eq!(status, 200);
    assert_eq!(preview["recipients"], 1);
    assert_eq!(preview["confirm_seconds"], 60);
    let queued: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND id LIKE ?"),
    )
    .bind(&e.tenant)
    .bind(format!("{}:web:bcpreview:%", e.tenant))
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(queued, 1);
    let revision = preview["revision"].as_i64().unwrap();
    let click = request();
    let (status, sent) = owner
        .post(
            "/api/p/private/broadcast/send",
            json!({"revision":revision,"request":click}),
        )
        .await?;
    assert_eq!(status, 200);
    assert_eq!(sent["batch"]["recipients"], 1);
    // The same click again: the same answer, nothing queued twice.
    let (status, again) = owner
        .post(
            "/api/p/private/broadcast/send",
            json!({"revision":revision,"request":click}),
        )
        .await?;
    assert_eq!(
        (status, again["batch"]["id"].clone()),
        (200, sent["batch"]["id"].clone())
    );
    let sends: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND kind='telegram' AND id LIKE ?"),
    )
    .bind(&e.tenant)
    .bind(format!("{}:bcast:%", e.tenant))
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(sends, 1);
    assert_eq!(audits(&e, "broadcast_sent").await?.len(), 1);
    // One a day: the next preview says so, with the numbers.
    let (_, page) = owner.get("/api/p/private/broadcast").await?;
    assert_eq!(page["today"], 1);
    assert_eq!(page["batches"][0]["recipients"], 1);
    let (status, limit) = owner
        .post(
            "/api/p/private/broadcast/preview",
            json!({"revision":page["revision"]}),
        )
        .await?;
    assert_eq!(status, 400);
    assert!(limit["message"].as_str().unwrap().contains('1'));
    Ok(())
}

#[tokio::test]
async fn the_button_catalog_draws_the_bots_own_screens() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let member = Browser::new(&e, &base, MEMBER).await?;
    assert_eq!(member.get("/api/p/private/styles/catalog").await?.0, 403);
    let (status, catalog) = owner
        .get(&format!("/api/p/private/styles/catalog?chat={CHAT}"))
        .await?;
    assert_eq!(status, 200);
    let pages = catalog["pages"].as_array().unwrap();
    let ids: Vec<&str> = pages.iter().filter_map(|p| p["id"].as_str()).collect();
    for id in ["home", "ai", "broadcast", "manage", "m:welcome", "m:spam"] {
        assert!(ids.contains(&id), "{id} in {ids:?}");
    }
    // Each button with the key its color is kept under.
    let manage = pages.iter().find(|p| p["id"] == "manage").unwrap();
    let keys: Vec<&str> = manage["rows"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap())
        .filter_map(|b| b["key"].as_str())
        .collect();
    assert!(keys.contains(&"cb:m:#:welcome"), "{keys:?}");
    assert_eq!(catalog["default"], "success");
    // Chosen there, kept and listed.
    let (status, chosen) = owner
        .post(
            "/api/style",
            json!({"key":"cb:m:#:welcome","style":"primary","label":"歡迎"}),
        )
        .await?;
    assert_eq!(
        (status, chosen["styles"][0]["style"].clone()),
        (200, json!("primary"))
    );
    assert_eq!(audits(&e, "button_style_chosen").await?.len(), 1);
    // A group the person may not open: refused.
    let (status, _) = member
        .get(&format!("/api/p/private/styles/catalog?chat={CHAT}"))
        .await?;
    assert_eq!(status, 403);
    Ok(())
}

#[tokio::test]
async fn memory_changes_are_on_record() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let (status, added) = owner
        .post(
            "/api/memory",
            json!({"action":"add","hand":"words","text":"代收 跑分","reason":"跑分"}),
        )
        .await?;
    assert_eq!((status, added["ok"].clone()), (200, json!(true)));
    let record = audits(&e, "memory_added").await?;
    assert_eq!(
        (record[0]["pattern"].clone(), record[0]["source"].clone()),
        (json!("代收+跑分"), json!("web"))
    );
    let (status, gone) = owner
        .post(
            "/api/memory",
            json!({"action":"delete","pattern":"代收+跑分"}),
        )
        .await?;
    assert_eq!((status, gone["gone"].clone()), (200, json!(1)));
    assert_eq!(audits(&e, "memory_removed").await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn the_private_pages_know_the_bot_and_the_person() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let member = Browser::new(&e, &base, MEMBER).await?;
    let (status, me) = member.get("/api/p/private/me").await?;
    assert_eq!(status, 200);
    assert_eq!(
        (
            me["clone"].clone(),
            me["bot"].clone(),
            me["commands"].clone()
        ),
        (json!(false), json!("test_bot"), json!([]))
    );
    let owner = Browser::new(&e, &base, OWNER).await?;
    let (_, me) = owner.get("/api/p/private/me").await?;
    assert!(
        me["commands"]
            .as_array()
            .unwrap()
            .contains(&json!("broadcast"))
    );
    Ok(())
}

/// 按鈕顏色預覽 (10-26, the owner: colors chosen on the page seemed not to
/// reach the bot): a catalog page goes to the owner's private chat at once,
/// painted with the colors as they stand, its buttons inert; the page hears
/// how many buttons Telegram kept colored, and the counts go on record.
#[tokio::test]
async fn a_button_color_preview_reaches_the_owners_private_chat() -> Result<()> {
    let (e, api) = setup().await?;
    // A bot of its own: the colors are kept per bot, and other tests here
    // choose colors for bot 99 at the same time.
    let e = Engine { bot_id: 9_026, ..e };
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let member = Browser::new(&e, &base, MEMBER).await?;
    for (key, color) in [("cb:groups:#", "none"), ("cb:clone", "danger")] {
        let (status, _) = owner
            .post("/api/style", json!({"key":key,"style":color,"label":key}))
            .await?;
        assert_eq!(status, 200);
    }
    assert_eq!(
        member
            .post("/api/style/preview", json!({"page":"home"}))
            .await?
            .0,
        403
    );
    let (status, answer) = owner
        .post("/api/style/preview", json!({"page":"home"}))
        .await?;
    assert_eq!(status, 200, "{answer}");
    let sent = api
        .calls()
        .into_iter()
        .rev()
        .find(|(method, body)| method == "sendMessage" && body["chat_id"] == OWNER)
        .map(|(_, body)| body)
        .expect("the preview was sent");
    assert_eq!(sent[gouer::bot::style::PAINTED], true);
    let buttons: Vec<&Value> = sent["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap())
        .collect();
    let named = |words: &str| {
        buttons
            .iter()
            .find(|b| b["text"].as_str().unwrap_or("").contains(words))
            .copied()
            .unwrap_or_else(|| panic!("{words} in {sent}"))
    };
    let groups = named("群組");
    assert!(groups.get("style").is_none(), "{groups}");
    assert_eq!(named("克隆")["style"], "danger");
    assert_eq!(named("Languages")["style"], "success");
    // Nothing in the preview acts.
    assert!(
        buttons
            .iter()
            .filter(|b| b.get("callback_data").is_some())
            .all(|b| b["callback_data"] == "stylepv"),
        "{sent}"
    );
    let total = buttons.len() as i64;
    assert_eq!(
        (
            answer["buttons"].clone(),
            answer["colored"].clone(),
            answer["kept"].clone()
        ),
        (json!(total), json!(total - 1), json!(total - 1))
    );
    let record = audits(&e, "button_style_preview").await?;
    assert_eq!(record[0]["page"], "home");
    assert_eq!(record[0]["kept"], json!(total - 1));
    // An unknown page is refused in words.
    let (status, _) = owner
        .post("/api/style/preview", json!({"page":"nowhere"}))
        .await?;
    assert_eq!(status, 400);
    Ok(())
}

/// AI 多組連線 (1.1 補五十六): the owners add a connection of their own
/// template on the page, every field through the bot's checks; a key typed
/// into a header is refused; a part's connection is chosen there, and a
/// connection a part still asks cannot go.
#[tokio::test]
async fn ai_connections_are_set_on_the_page() -> Result<()> {
    let (e, _) = setup_with(true).await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let (_, view) = owner.get("/api/p/private/ai").await?;
    assert_eq!(view["connections"].as_array().unwrap().len(), 1);
    assert_eq!(view["connections"][0]["format"], "openai");
    let post = |body: Value| owner.post("/api/p/private/ai", body);
    let mut revision = view["revision"].as_i64().unwrap();
    let (status, added) =
        post(json!({"revision":revision,"action":"conn_add","value":"custom"})).await?;
    assert_eq!((status, added["added"].clone()), (200, json!("2")));
    assert_eq!(added["connections"][1]["usable"], false);
    revision = added["revision"].as_i64().unwrap();
    // A key typed where {{key}} belongs is refused.
    let (status, refused) = post(json!({"revision":revision,"action":"field","field":"cheaders-2","value":"Authorization: Bearer sk1234567890abcdefghijklmnop"})).await?;
    assert_eq!(status, 400, "{refused}");
    for (field, value) in [
        ("cname-2", "本機 Ollama"),
        ("cbase-2", "https://llm.example/api/chat?model={{model}}"),
        (
            "cbody-2",
            r#"{"model":"{{model}}","messages":"{{messages}}","stream":false}"#,
        ),
        ("canswer-2", "message.content"),
        ("use-chat", "2"),
    ] {
        let (status, page) =
            post(json!({"revision":revision,"action":"field","field":field,"value":value})).await?;
        assert_eq!(status, 200, "{field}: {page}");
        revision = page["revision"].as_i64().unwrap();
    }
    let (_, view) = owner.get("/api/p/private/ai").await?;
    let custom = &view["connections"][1];
    assert_eq!(
        (
            custom["label"].clone(),
            custom["usable"].clone(),
            custom["key_needed"].clone()
        ),
        (json!("本機 Ollama"), json!(true), json!(false))
    );
    assert_eq!(view["routes"]["chat"], "2");
    assert_eq!(custom["used_by"], json!(["chat"]));
    // The page's changes are limited to ten in a row, two a second after.
    tokio::time::sleep(std::time::Duration::from_millis(3_000)).await;
    // A key for connection 1 only.
    let (status, keyed) =
        post(json!({"revision":revision,"action":"key","conn":"1","value":"sk-first-key-0001"}))
            .await?;
    assert_eq!(status, 200);
    assert_eq!(keyed["connections"][0]["key_hint"], "0001");
    assert!(!keyed.to_string().contains("sk-first-key"));
    revision = keyed["revision"].as_i64().unwrap();
    // In use: not removed; moved away: removed.
    let (status, _) = post(json!({"revision":revision,"action":"conn_remove","conn":"2"})).await?;
    assert_eq!(status, 400);
    let (_, moved) =
        post(json!({"revision":revision,"action":"field","field":"use-chat","value":"1"})).await?;
    revision = moved["revision"].as_i64().unwrap();
    let (status, gone) =
        post(json!({"revision":revision,"action":"conn_remove","conn":"2"})).await?;
    assert_eq!(status, 200);
    assert_eq!(gone["connections"].as_array().unwrap().len(), 1);
    // A field the page does not name is refused.
    let revision = gone["revision"].as_i64().unwrap();
    let (status, _) =
        post(json!({"revision":revision,"action":"field","field":"cnope-1","value":"x"})).await?;
    assert_eq!(status, 400);
    Ok(())
}

/// 群組清單逐群顏色 (10-26): the catalog lists the group list with each
/// group by its own key and the list's color; a group's color is chosen on
/// the page and reaches the list as the bot sends it.
#[tokio::test]
async fn each_group_on_the_list_takes_its_own_color() -> Result<()> {
    let (e, api) = setup().await?;
    let e = Engine { bot_id: 9_028, ..e };
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let (status, catalog) = owner.get("/api/p/private/styles/catalog").await?;
    assert_eq!(status, 200);
    let groups = catalog["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "groups")
        .cloned()
        .expect("the group list is in the catalog");
    assert_eq!(groups["list_key"], "dir:groups");
    let keys: Vec<&str> = groups["rows"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap())
        .filter_map(|b| b["key"].as_str())
        .collect();
    let own = format!("dir:{CHAT}");
    assert!(keys.contains(&own.as_str()), "{keys:?}");
    assert!(keys.contains(&"cb:groups:#:nav"), "{keys:?}");
    for (key, color) in [(own.as_str(), "danger"), ("dir:groups", "primary")] {
        let (status, _) = owner
            .post(
                "/api/style",
                json!({"key":key,"style":color,"label":"測試群"}),
            )
            .await?;
        assert_eq!(status, 200, "{key}");
    }
    let (status, sent) = owner
        .post("/api/style/preview", json!({"page":"groups"}))
        .await?;
    assert_eq!(status, 200, "{sent}");
    let preview = api
        .calls()
        .into_iter()
        .rev()
        .find(|(method, body)| method == "sendMessage" && body["chat_id"] == OWNER)
        .map(|(_, body)| body)
        .unwrap();
    let group = preview["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap().clone())
        .find(|b| {
            b["text"] == "測試群" || b["callback_data"] == "stylepv" && b["style"] == "danger"
        })
        .unwrap_or_else(|| panic!("{preview}"));
    assert_eq!(group["style"], "danger");
    Ok(())
}
