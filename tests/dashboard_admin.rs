//! 網頁後台「G 群組設定」區 (10-21, 1.1 補五十五第二階段): 控制權限、白名單、
//! 處置權限名單、群組指令、導入配置、群組標籤、群組資訊與綁定 on the web page.
//! Each change is the bot's own function, so what the page changes is what
//! Telegram's pages then show, the bot's refusals come back in its words,
//! and the records say the change came from the web.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    dashboard::{self, auth},
    db::Database,
    model::{Effect, Update},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, Once};

const CHAT: i64 = -1001;
const OTHER: i64 = -1002;
const LOOSE: i64 = -1003;
const OWNER: i64 = 2;
const MEMBER: i64 = 7;
const NAMED: i64 = 8;
const AT: i64 = 1_800_000_000;

static SET: Once = Once::new();
fn served() -> &'static str {
    static TENANT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TENANT.get_or_init(|| format!("dash{}", uuid::Uuid::new_v4().simple()))
}
/// OWNER is the bot's owner in this test binary.
fn deployment() {
    SET.call_once(|| {
        unsafe { std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string()) };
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
    /// The bot without the right to delete messages.
    no_delete: Mutex<bool>,
}
impl Api {
    fn calls(&self) -> Vec<(String, Value)> {
        self.calls.lock().unwrap().clone()
    }
    fn clear(&self) {
        self.calls.lock().unwrap().clear();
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
                    let delete = !*self.no_delete.lock().unwrap();
                    json!({"status":"administrator","can_delete_messages":delete,"can_restrict_members":true,"can_invite_users":true,"can_pin_messages":true})
                }
                _ => json!({"status":"member","user":{"id":body["user_id"]}}),
            },
            "getChat" => json!({
                "id": body["chat_id"],
                "type": "supergroup",
                "title": format!("群{}", body["chat_id"]),
                "username": "demo_group",
                "description": "群組簡介",
            }),
            "getChatMemberCount" => json!(42),
            "getChatAdministrators" => json!([
                {"status":"creator","user":{"id":OWNER}},
                {"status":"administrator","user":{"id":99}}
            ]),
            "getMe" => json!({"id":99,"is_bot":true,"first_name":"示範群管","username":"test_bot"}),
            m if m.starts_with("send") => {
                json!({"message_id":500,"date":AT,"chat":{"id":body["chat_id"]}})
            }
            _ => json!(true),
        })
    }
    async fn download(&self, _: &str, _: usize) -> Result<Vec<u8>, ApiError> {
        Ok(vec![])
    }
    async fn upload(
        &self,
        _: &str,
        _: &str,
        _: Vec<u8>,
        _: &str,
        _: Value,
    ) -> Result<Value, ApiError> {
        Ok(json!({}))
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
    e.bind(OTHER, OWNER).await?;
    for (id, name, username) in [
        (OWNER, "業主", ""),
        (MEMBER, "成員", ""),
        (NAMED, "小明", "xiaoming"),
    ] {
        e.db.save_user(
            &e.tenant,
            &serde_json::from_value(json!({"id":id,"first_name":name,"username":username}))?,
        )
        .await?;
    }
    api.clear();
    Ok((e, api))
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
        Ok((response.status().as_u16(), response.json().await?))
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
        Ok((response.status().as_u16(), response.json().await?))
    }
}
fn request() -> String {
    format!("web:{}", uuid::Uuid::new_v4())
}
async fn audits(e: &Engine, action: &str) -> Result<Vec<Value>> {
    let rows: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM audit_log WHERE tenant=? AND action=? ORDER BY created_at"),
    )
    .bind(&e.tenant)
    .bind(action)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(rows
        .iter()
        .map(|b| serde_json::from_str(b).unwrap())
        .collect())
}
fn click(id: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb{id}"),"from":{"id":OWNER,"first_name":"O"},"data":data,"message":{"message_id":10,"date":AT,"chat":{"id":OWNER,"type":"private"}}}})).unwrap()
}
fn page_text(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter(|e| e.method != "answerCallbackQuery")
        .map(|e| format!("{} {}", e.body["text"], e.body["reply_markup"]))
        .collect::<Vec<_>>()
        .join("\n")
}
fn ids(list: &Value) -> Vec<i64> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_i64().unwrap())
        .collect()
}

#[tokio::test]
async fn access_shows_who_operates_the_bot_and_the_groups_lists() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let (status, access) = owner.get(&format!("/api/g/{CHAT}/admin/access")).await?;
    assert_eq!(status, 200, "{access}");
    assert_eq!(access["owned"], true);
    assert_eq!(access["viewer"], "owner");
    assert_eq!(access["channel"], false);
    assert_eq!(access["operators"]["editable"], true);
    assert_eq!(access["moderators"]["count"], 0);
    assert_eq!(access["moderators"]["max"], 50);
    assert_eq!(access["whitelist"]["rules"], 8);
    assert_eq!(access["door"], "owner");
    // Someone the owners gave nothing opens nothing.
    let member = Browser::new(&e, &base, MEMBER).await?;
    let (status, refused) = member.get(&format!("/api/g/{CHAT}/admin/access")).await?;
    assert_eq!(status, 403);
    assert_eq!(refused["error"], "forbidden");
    // A change needs the page's own request.
    let response = reqwest::Client::new()
        .post(format!("{base}/api/g/{CHAT}/admin/whitelist"))
        .header("cookie", &owner.cookie)
        .json(&json!({"add":["5"]}))
        .send()
        .await?;
    assert_eq!(response.status().as_u16(), 403);
    Ok(())
}

#[tokio::test]
async fn the_whitelist_takes_additions_and_removals_without_losing_the_groups_own() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let path = format!("/api/g/{CHAT}/admin/whitelist");
    let (status, added) = owner
        .post(
            &path,
            json!({"add":["111, 222", "@xiaoming", "@nobody_here", "777000"],"request":request()}),
        )
        .await?;
    assert_eq!(status, 200, "{added}");
    assert_eq!(added["added"], json!([111, 222, NAMED]));
    assert_eq!(added["unknown"], json!(["@nobody_here", "777000"]));
    assert_eq!(ids(&added["people"]), vec![111, 222, NAMED]);
    // The name the bot last saw comes with the number.
    assert_eq!(added["people"][2]["name"], "小明");
    assert_eq!(added["people"][2]["username"], "xiaoming");
    // 加白 said in the group meanwhile (the list as stored changes)…
    e.db.edit_settings(&e.scope(CHAT), "cleanup", |mut value| {
        value["whitelist"] = json!([111, 222, NAMED, 333]);
        Ok(value)
    })
    .await?;
    // …is kept when the page removes someone: it sends what it changes.
    let (status, removed) = owner
        .post(&path, json!({"remove":[111],"request":request()}))
        .await?;
    assert_eq!(status, 200, "{removed}");
    assert_eq!(removed["removed"], json!([111]));
    assert_eq!(ids(&removed["people"]), vec![222, NAMED, 333]);
    // Saved as the bot saves a typed list, on record as the web's.
    let records = audits(&e, "setting_changed").await?;
    assert_eq!(records.len(), 2);
    assert!(
        records
            .iter()
            .all(|r| r["source"] == "web" && r["field"] == "whitelist")
    );
    // Nobody to add: said, nothing saved.
    let (status, refused) = owner
        .post(&path, json!({"add":["@nobody_here"],"request":request()}))
        .await?;
    assert_eq!(status, 400);
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("@nobody_here")
    );
    assert_eq!(audits(&e, "setting_changed").await?.len(), 2);
    // The view: its people, words and the eight rules by Telegram's names.
    let (_, view) = owner.get(&path).await?;
    assert_eq!(view["count"], 3);
    assert_eq!(view["rules"].as_array().unwrap().len(), 8);
    assert!(view["rules"][0]["label"].is_string());
    assert!(view["words"]["whitelist_word"].is_string());
    // Emptied whole.
    let (status, cleared) = owner
        .post(&path, json!({"clear":true,"request":request()}))
        .await?;
    assert_eq!(status, 200);
    assert_eq!(cleared["count"], 0);
    assert_eq!(cleared["removed"], json!([222, NAMED, 333]));
    Ok(())
}

#[tokio::test]
async fn moderators_are_added_and_removed_as_in_telegram() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let path = format!("/api/g/{CHAT}/admin/moderators");
    let (status, added) = owner
        .post(
            &path,
            json!({"entries":["@xiaoming\n123", "@ghost_user", "777000"],"request":request()}),
        )
        .await?;
    assert_eq!(status, 200, "{added}");
    assert_eq!(added["added"], json!([NAMED, 123]));
    assert_eq!(added["unknown"], json!(["@ghost_user", "777000"]));
    assert_eq!(ids(&added["people"]), vec![NAMED, 123]);
    assert_eq!(added["people"][0]["added_by"]["id"], OWNER);
    // "- @name" removes, as typed in Telegram.
    let (_, changed) = owner
        .post(
            &path,
            json!({"entries":["- @xiaoming"],"request":request()}),
        )
        .await?;
    assert_eq!(changed["removed"], json!([NAMED]));
    let (_, one) = owner
        .post(
            &format!("{path}/remove"),
            json!({"user":123,"request":request()}),
        )
        .await?;
    assert_eq!(one["removed"], true);
    assert_eq!(one["count"], 0);
    // Again: nobody to remove, nothing on record.
    let (_, again) = owner
        .post(
            &format!("{path}/remove"),
            json!({"user":123,"request":request()}),
        )
        .await?;
    assert_eq!(again["removed"], false);
    let records = audits(&e, "moderators_changed").await?;
    assert_eq!(records.len(), 3);
    assert!(records.iter().all(|r| r["source"] == "web"));
    // Telegram's own page lists what the web changed.
    let (_, _) = owner
        .post(&path, json!({"entries":["555"],"request":request()}))
        .await?;
    let shown = e.handle(&click(1, &format!("mods:{CHAT}")), AT).await?;
    assert!(page_text(&shown).contains("555"));
    // Only whoever operates the bot changes it.
    let member = Browser::new(&e, &base, MEMBER).await?;
    let (status, _) = member
        .post(&path, json!({"entries":["1"],"request":request()}))
        .await?;
    assert_eq!(status, 403);
    Ok(())
}

#[tokio::test]
async fn group_commands_are_shown_aliased_and_published() -> Result<()> {
    let (e, api) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let path = format!("/api/g/{CHAT}/admin/commands");
    let (status, view) = owner.get(&path).await?;
    assert_eq!(status, 200);
    let commands = view["commands"].as_array().unwrap();
    assert_eq!(commands.len(), 18);
    assert!(commands.iter().all(|c| c["shown"] == true));
    assert_eq!(view["published"], Value::Null);
    let ban = commands.iter().find(|c| c["command"] == "ban").unwrap();
    assert_eq!(ban["management"], true);
    assert_eq!(ban["aliasable"], true);
    // Leave /help out: Telegram's page shows it left out.
    let (status, shown) = owner
        .post(
            &format!("{path}/shown"),
            json!({"command":"help","shown":false}),
        )
        .await?;
    assert_eq!(status, 200, "{shown}");
    let help = shown["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["command"] == "help")
        .unwrap()
        .clone();
    assert_eq!(help["shown"], false);
    // Said twice, it stays left out (an explicit value, not a switch).
    owner
        .post(
            &format!("{path}/shown"),
            json!({"command":"help","shown":false}),
        )
        .await?;
    let page = e.handle(&click(2, &format!("gc:{CHAT}")), AT).await?;
    assert!(page_text(&page).contains("❌ help"));
    // An alias with the bot's own checks and words.
    let (status, aliased) = owner
        .post(
            &format!("{path}/alias"),
            json!({"command":"stats","alias":"统计"}),
        )
        .await?;
    assert_eq!(status, 200, "{aliased}");
    let (status, refused) = owner
        .post(
            &format!("{path}/alias"),
            json!({"command":"stat","alias":"统计"}),
        )
        .await?;
    assert_eq!(status, 400);
    assert_eq!(refused["error"], "invalid");
    // The bot's own words, in the person's language.
    let words = refused["message"].as_str().unwrap();
    assert!(words.contains("別名") || words.contains("别名"), "{words}");
    let (status, _) = owner
        .post(
            &format!("{path}/alias"),
            json!({"command":"stat","alias":"two words"}),
        )
        .await?;
    assert_eq!(status, 400);
    let page = e.handle(&click(3, &format!("gc:{CHAT}")), AT).await?;
    assert!(page_text(&page).contains("统计 → /stats"));
    let (_, cleared) = owner
        .post(
            &format!("{path}/alias"),
            json!({"command":"stats","alias":null}),
        )
        .await?;
    assert!(
        cleared["commands"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["alias"].is_null())
    );
    // 更新選單: the group's menu on Telegram, on record as the web's.
    api.clear();
    let (status, published) = owner
        .post(&format!("{path}/publish"), json!({"request":request()}))
        .await?;
    assert_eq!(status, 200, "{published}");
    assert_eq!(published["count"], 17);
    assert!(published["published"]["at"].is_i64());
    let calls = api.calls();
    let (_, body) = calls
        .iter()
        .find(|(m, _)| m == "setMyCommands")
        .expect("menu published");
    assert_eq!(body["scope"], json!({"type":"chat","chat_id":CHAT}));
    assert_eq!(body["commands"].as_array().unwrap().len(), 17);
    let records = audits(&e, "group_commands_published").await?;
    assert_eq!(records, vec![json!({"commands":17,"source":"web"})]);
    // Every command left out (as Telegram's page would leave them): the
    // group's own menu goes.
    let every: Vec<Value> = view["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["command"].clone())
        .collect();
    e.db.put_settings(&e.scope(CHAT), "commands", &json!({"hidden":every}))
        .await?;
    api.clear();
    owner
        .post(&format!("{path}/publish"), json!({"request":request()}))
        .await?;
    assert!(api.calls().iter().any(|(m, _)| m == "deleteMyCommands"));
    // An unknown command is refused.
    let (status, _) = owner
        .post(
            &format!("{path}/shown"),
            json!({"command":"nope","shown":true}),
        )
        .await?;
    assert_eq!(status, 400);
    Ok(())
}

#[tokio::test]
async fn import_previews_the_changes_and_copies_them() -> Result<()> {
    let (e, api) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    // The source group's banned words and whitelist; this group's own list.
    e.db.put_settings(
        &e.scope(OTHER),
        "words",
        &json!({"enabled":true,"words":["廣告"]}),
    )
    .await?;
    e.db.put_settings(
        &e.scope(OTHER),
        "cleanup",
        &json!({"whitelist":[9],"photos":true}),
    )
    .await?;
    e.db.put_settings(&e.scope(CHAT), "cleanup", &json!({"whitelist":[5]}))
        .await?;
    let (status, sources) = owner.get(&format!("/api/g/{CHAT}/admin/import")).await?;
    assert_eq!(status, 200);
    assert_eq!(ids(&sources["sources"]), vec![OTHER]);
    let (status, preview) = owner
        .get(&format!("/api/g/{CHAT}/admin/import/{OTHER}"))
        .await?;
    assert_eq!(status, 200, "{preview}");
    let modules = preview["modules"].as_array().unwrap();
    let words = modules.iter().find(|m| m["module"] == "words").unwrap();
    assert!(
        words["changed"]
            .as_array()
            .unwrap()
            .contains(&json!("enabled"))
    );
    assert!(words["fields"].as_array().unwrap().len() >= 2);
    assert!(words["name"].is_string());
    // The whitelist stays this group's own: not among the changes.
    let cleanup = modules.iter().find(|m| m["module"] == "cleanup").unwrap();
    assert!(
        !cleanup["changed"]
            .as_array()
            .unwrap()
            .contains(&json!("whitelist"))
    );
    assert!(
        cleanup["changed"]
            .as_array()
            .unwrap()
            .contains(&json!("photos"))
    );
    // Without the delete right, the modules that need it are named.
    *api.no_delete.lock().unwrap() = true;
    let (_, preview) = owner
        .get(&format!("/api/g/{CHAT}/admin/import/{OTHER}"))
        .await?;
    assert!(!preview["idle"].as_array().unwrap().is_empty());
    *api.no_delete.lock().unwrap() = false;
    // Copying from itself is refused.
    let (status, _) = owner
        .post(
            &format!("/api/g/{CHAT}/admin/import/{CHAT}"),
            json!({"request":request()}),
        )
        .await?;
    assert_eq!(status, 400);
    let (status, done) = owner
        .post(
            &format!("/api/g/{CHAT}/admin/import/{OTHER}"),
            json!({"request":request()}),
        )
        .await?;
    assert_eq!(status, 200, "{done}");
    assert_eq!(done["copied"], 2);
    let words: Value = e.db.settings(&e.scope(CHAT), "words").await?;
    assert_eq!(words["words"], json!(["廣告"]));
    let cleanup: Value = e.db.settings(&e.scope(CHAT), "cleanup").await?;
    assert_eq!(cleanup["whitelist"], json!([5]));
    assert_eq!(cleanup["photos"], true);
    let records = audits(&e, "settings_imported").await?;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["from"], OTHER);
    assert_eq!(records[0]["source"], "web");
    Ok(())
}

#[tokio::test]
async fn tags_are_the_viewers_own() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let path = format!("/api/g/{CHAT}/admin/tags");
    let (_, empty) = owner.get(&path).await?;
    assert_eq!(empty["tags"], json!([]));
    assert_eq!(empty["max"], 20);
    let (status, made) = owner.post(&path, json!({"name":"客戶群"})).await?;
    assert_eq!(status, 200, "{made}");
    assert_eq!(made["tags"][0]["name"], "客戶群");
    assert_eq!(made["tags"][0]["on"], true);
    let tag = made["tags"][0]["id"].as_i64().unwrap();
    // The same name twice is the bot's refusal.
    let (status, refused) = owner.post(&path, json!({"name":"客戶群"})).await?;
    assert_eq!(status, 400);
    assert!(refused["message"].as_str().unwrap().contains("同名"));
    let (_, off) = owner
        .post(&format!("{path}/{tag}"), json!({"on":false}))
        .await?;
    assert_eq!(off["tags"][0]["on"], false);
    let (_, off_again) = owner
        .post(&format!("{path}/{tag}"), json!({"on":false}))
        .await?;
    assert_eq!(off_again["tags"][0]["on"], false);
    let (_, on) = owner
        .post(&format!("{path}/{tag}"), json!({"on":true}))
        .await?;
    assert_eq!(on["tags"][0]["on"], true);
    assert_eq!(on["tags"][0]["groups"], 1);
    // Telegram's panel shows the viewer's tag on the group.
    let panel = e.handle(&click(4, &format!("tag:{CHAT}")), AT).await?;
    assert!(page_text(&panel).contains("✅ 客戶群"));
    Ok(())
}

#[tokio::test]
async fn group_info_asks_telegram_and_an_unbound_group_is_bound_from_the_page() -> Result<()> {
    let (e, api) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    gouer::bot::broadcast::record_activation(&e.db, &e.tenant, CHAT, NAMED, "added", AT).await?;
    let (status, info) = owner.get(&format!("/api/g/{CHAT}/admin/info")).await?;
    assert_eq!(status, 200, "{info}");
    assert_eq!(info["members"], 42);
    assert_eq!(info["admins"], 2);
    assert_eq!(info["username"], "demo_group");
    assert_eq!(info["description"], "群組簡介");
    assert_eq!(info["bound"], true);
    assert_eq!(info["owned"], true);
    let roles: Vec<&str> = info["activators"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["role"].as_str().unwrap())
        .collect();
    assert!(roles.contains(&"added") && roles.contains(&"bound"));
    // A group the bot is in but not bound yet.
    let (_, loose) = owner.get(&format!("/api/g/{LOOSE}/admin/info")).await?;
    assert_eq!(loose["bound"], false);
    api.clear();
    let (status, bound) = owner
        .post(
            &format!("/api/g/{LOOSE}/admin/bind"),
            json!({"request":request()}),
        )
        .await?;
    assert_eq!(status, 200, "{bound}");
    assert_eq!(bound["bound"], true);
    // Nothing was posted in the group.
    assert!(
        !api.calls()
            .iter()
            .any(|(m, b)| m.starts_with("send") && b["chat_id"] == LOOSE)
    );
    let member = Browser::new(&e, &base, MEMBER).await?;
    let (status, _) = member.get(&format!("/api/g/{CHAT}/admin/info")).await?;
    assert_eq!(status, 403);
    Ok(())
}
