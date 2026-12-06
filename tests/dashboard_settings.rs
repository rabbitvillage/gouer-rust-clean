//! 網頁後台「設定頁」(10-21, 1.1 補五十五 第二階段 B): every settings module's
//! field has its place on a page of `layout.json` (or is listed as left out,
//! with why), every page the menus name has its layout, every name is there
//! in the three languages, and the page shows what a field means where the
//! Telegram page does (自動刪除's kinds following the old switch, 智慧
//! answered in private, AI 審核 of every member), with the bot's own change
//! behind every save (one media kind at a time, never flipped back by a
//! click sent twice) and the group's state checked as Telegram's 「↻」.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        settings, ui,
    },
    dashboard::{self, auth},
    db::Database,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashSet},
    sync::{Arc, Mutex, Once},
};

const CHAT: i64 = -1001;
const OWNER: i64 = 2;
const MEMBER: i64 = 7;
const AT: i64 = 1_800_000_000;
const LANGUAGES: [&str; 3] = ["zh-TW", "zh-CN", "en"];

static SET: Once = Once::new();
fn deployment() {
    SET.call_once(|| {
        unsafe { std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string()) };
        dashboard::set_global(Some(
            dashboard::Config::parse(
                "https://dashboard.example",
                "127.0.0.1:18789",
                &format!("dashset{}", uuid::Uuid::new_v4().simple()),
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
            "getChatAdministrators" => json!([{"status":"creator","user":{"id":OWNER}}]),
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
        method: &str,
        _: &str,
        _: Vec<u8>,
        _: &str,
        body: Value,
    ) -> Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        Ok(json!({"message_id":777,"date":AT,"chat":{"id":body["chat_id"],"type":"private"}}))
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
    async fn json(&self, path: &str) -> Result<(u16, Value)> {
        let response = self
            .client
            .get(format!("{}{path}", self.base))
            .header("cookie", &self.cookie)
            .send()
            .await?;
        Ok((response.status().as_u16(), response.json().await?))
    }
    async fn module(&self, module: &str) -> Result<Value> {
        let (status, body) = self.json(&format!("/api/g/{CHAT}/s/{module}")).await?;
        assert_eq!(status, 200, "{module}: {body}");
        Ok(body)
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
    /// One field of a module of CHAT, as the page saves it.
    async fn set(&self, module: &str, field: &str, value: Value) -> Result<(u16, Value)> {
        self.post(
            &format!("/api/g/{CHAT}/s/{module}"),
            json!({"field":field,"value":value,"request":format!("web:{}", uuid::Uuid::new_v4())}),
        )
        .await
    }
}

// --------------------------------------------------------------- layout ---
fn layout() -> &'static Value {
    dashboard::layout()
}
/// Every condition in a row's or section's `show_if`/`disable_if`, flattened.
fn conditions(condition: &Value, into: &mut Vec<Value>) {
    match condition {
        Value::Array(list) => list.iter().for_each(|c| conditions(c, into)),
        Value::Object(object) => {
            for key in ["all", "any"] {
                if let Some(list) = object.get(key) {
                    conditions(list, into);
                }
            }
            if object.contains_key("module")
                || object.contains_key("rights")
                || object.contains_key("flag")
            {
                into.push(condition.clone());
            }
        }
        _ => {}
    }
}
/// Every row of every settings page, with the page it is on.
fn rows() -> Vec<(String, Value)> {
    let mut all = vec![];
    for (code, page) in layout()["pages"].as_object().unwrap() {
        for section in page["sections"].as_array().unwrap() {
            for row in section["rows"].as_array().unwrap() {
                all.push((code.clone(), row.clone()));
            }
        }
    }
    all
}
/// `module.field` of every field a page shows (a row, a message row's
/// parts, a page's main switch).
fn placed() -> BTreeSet<String> {
    let mut placed = BTreeSet::new();
    for (_, row) in rows() {
        let Some(module) = row["module"].as_str() else {
            continue;
        };
        if let Some(field) = row["field"].as_str() {
            placed.insert(format!("{module}.{field}"));
        }
        if let Some(parts) = row["fields"].as_object() {
            for field in parts.values().filter_map(Value::as_str) {
                placed.insert(format!("{module}.{field}"));
            }
        }
    }
    for page in layout()["pages"].as_object().unwrap().values() {
        if let (Some(module), Some(field)) = (
            page["toggle"]["module"].as_str(),
            page["toggle"]["field"].as_str(),
        ) {
            placed.insert(format!("{module}.{field}"));
        }
    }
    placed
}
fn field_exists(module: &str, field: &str) -> bool {
    settings::module(module).is_ok_and(|m| m.fields.iter().any(|f| f.key == field))
}

#[test]
fn every_field_has_a_place_or_a_reason() {
    let placed = placed();
    let hidden = layout()["hidden_fields"].as_object().unwrap();
    let mut missing = vec![];
    let mut total = 0;
    for module in settings::modules() {
        for field in &module.fields {
            total += 1;
            let key = format!("{}.{}", module.key, field.key);
            if !placed.contains(&key) && !hidden.contains_key(&key) {
                missing.push(key);
            }
        }
    }
    assert!(
        missing.is_empty(),
        "on no page and not left out: {missing:?}"
    );
    assert_eq!(settings::modules().len(), 27);
    assert!(total > 240);
    // What is left out says why, in the three languages, and is a field.
    for (key, reason) in hidden {
        let (module, field) = key.split_once('.').unwrap();
        assert!(field_exists(module, field), "{key}");
        assert!(!placed.contains(key), "{key} is on a page and left out");
        for language in LANGUAGES {
            assert!(
                reason[language].as_str().is_some_and(|r| !r.is_empty()),
                "{key} {language}"
            );
        }
    }
}

#[test]
fn every_module_and_field_a_page_names_is_there() {
    for (code, row) in rows() {
        if let Some(module) = row["module"].as_str() {
            assert!(settings::module(module).is_ok(), "{code}: {module}");
            if let Some(field) = row["field"].as_str() {
                assert!(field_exists(module, field), "{code}: {module}.{field}");
            }
            for field in row["fields"]
                .as_object()
                .into_iter()
                .flat_map(|f| f.values())
            {
                assert!(
                    field_exists(module, field.as_str().unwrap()),
                    "{code}: {module}.{field}"
                );
            }
            // A row's own choices are the field's.
            if let (Some(field), Some(options)) = (row["field"].as_str(), row["options"].as_array())
            {
                let spec = settings::module(module).unwrap();
                let input = spec.fields.iter().find(|f| f.key == field).unwrap().input;
                for option in options {
                    match input {
                        settings::Input::Choice(choices) => assert!(
                            choices.contains(&option["value"].as_str().unwrap()),
                            "{code}: {module}.{field} {option}"
                        ),
                        settings::Input::Bool => {
                            assert!(option["value"].is_boolean(), "{code}: {module}.{field}")
                        }
                        _ => panic!("{code}: {module}.{field} has no choices"),
                    }
                }
            }
        }
        for key in ["facts", "action"] {
            if let Some(module) = row[key]["module"].as_str() {
                assert!(settings::module(module).is_ok(), "{code}: {key} {module}");
            }
        }
        if let Some(call) = row["action"]["call"].as_str() {
            assert_eq!(call, "check", "{code}");
            assert!(matches!(
                row["action"]["module"].as_str(),
                Some("night" | "toggle")
            ));
        }
        let mut found = vec![];
        conditions(&row["show_if"], &mut found);
        conditions(&row["disable_if"], &mut found);
        for condition in found {
            if let Some(right) = condition["rights"].as_str() {
                assert!(
                    ["admin", "delete", "restrict", "pin", "invite"].contains(&right),
                    "{code}: {condition}"
                );
            } else if let Some(flag) = condition["flag"].as_str() {
                assert!(
                    ["owner", "principal", "ai", "engineer"].contains(&flag),
                    "{code}: {condition}"
                );
            } else {
                let module = condition["module"].as_str().unwrap();
                assert!(settings::module(module).is_ok(), "{code}: {condition}");
                if let Some(field) = condition["field"].as_str() {
                    assert!(field_exists(module, field), "{code}: {condition}");
                }
            }
        }
    }
    for (code, page) in layout()["pages"].as_object().unwrap() {
        assert_eq!(page["kind"], "settings", "{code}");
        if let Some(module) = page["toggle"]["module"].as_str() {
            assert!(
                field_exists(module, page["toggle"]["field"].as_str().unwrap()),
                "{code}"
            );
        }
        for section in page["sections"].as_array().unwrap() {
            let mut found = vec![];
            conditions(&section["show_if"], &mut found);
            for condition in found {
                if let Some(module) = condition["module"].as_str() {
                    assert!(settings::module(module).is_ok(), "{code}: {condition}");
                }
            }
        }
    }
}

#[test]
fn every_page_the_menus_and_routes_open_has_its_layout() {
    let layout = layout();
    let pages = layout["pages"].as_object().unwrap();
    let mut known: HashSet<String> = pages.keys().cloned().collect();
    let mut settings_pages = vec![];
    for side in ["group", "channel", "account"] {
        for entry in layout["nav"][side].as_array().unwrap() {
            let items = entry["items"]
                .as_array()
                .cloned()
                .unwrap_or_else(|| vec![entry.clone()]);
            for item in items {
                let page = item["page"].as_str().unwrap().to_owned();
                known.insert(page.clone());
                if item["module"] == "settings" {
                    settings_pages.push(page.clone());
                }
                // A menu's status dot is a module's switch.
                if let Some(module) = item["status"].as_str() {
                    assert!(field_exists(module, "enabled"), "{page}: {module}");
                }
            }
        }
    }
    for (page, route) in layout["routes"].as_object().unwrap() {
        known.insert(page.clone());
        let module = route.as_str().or_else(|| route["module"].as_str()).unwrap();
        if module == "settings" {
            settings_pages.push(page.clone());
        }
    }
    let expected = [
        "verification",
        "welcome",
        "quickleave",
        "floodgate",
        "invite",
        "spam",
        "words",
        "speak",
        "nsfw",
        "ai",
        "night",
        "toggle",
        "delete",
        "aichat",
        "query",
        "points",
        "card",
        "memberwatch",
        "autobutton",
    ];
    for page in expected {
        assert!(settings_pages.contains(&page.to_owned()), "{page}");
    }
    for page in &settings_pages {
        let def = &pages
            .get(page)
            .unwrap_or_else(|| panic!("{page} has no layout"));
        let rows: usize = def["sections"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["rows"].as_array().unwrap().len())
            .sum();
        assert!(rows > 0, "{page}");
    }
    // The pages other areas draw inside their own.
    for (page, module) in [
        ("keywords-settings", "kwreply"),
        ("announcements-settings", "postbatch"),
        ("lottery-settings", "lottery"),
        ("stats-settings", "stats"),
    ] {
        let def = &pages[page];
        assert!(def["toggle"].is_null(), "{page}");
        let mut shows = BTreeSet::new();
        for section in def["sections"].as_array().unwrap() {
            for row in section["rows"].as_array().unwrap() {
                if let Some(m) = row["module"].as_str() {
                    shows.insert(m.to_owned());
                }
            }
        }
        assert!(shows.contains(module), "{page}");
        // Each of the module's fields is on it.
        for field in &settings::module(module).unwrap().fields {
            assert!(
                def.to_string()
                    .contains(&format!("\"field\":\"{}\"", field.key)),
                "{page}: {}",
                field.key
            );
        }
    }
    // Every page a row links to opens.
    for (code, row) in rows() {
        if let Some(page) = row["link"]["page"].as_str() {
            assert!(known.contains(page), "{code} links to {page}");
        }
    }
}

/// Every three-language text of the settings pages.
fn texts(value: &Value, path: &str, into: &mut Vec<(String, Value)>) {
    match value {
        Value::Object(object) if object.contains_key("zh-TW") => {
            into.push((path.to_owned(), value.clone()));
        }
        Value::Object(object) => {
            for (key, inner) in object {
                texts(inner, &format!("{path}.{key}"), into);
            }
        }
        Value::Array(list) => {
            for (index, inner) in list.iter().enumerate() {
                texts(inner, &format!("{path}[{index}]"), into);
            }
        }
        _ => {}
    }
}

#[test]
fn every_name_is_in_the_three_languages() {
    // Each field's name as Telegram shows it (ui.json), the nine that had
    // none (10-21) among them.
    for module in settings::modules() {
        assert_ne!(ui::module_name("en", module.key), "…", "{}", module.key);
        for field in &module.fields {
            for language in LANGUAGES {
                assert_ne!(
                    ui::field_name(language, module.key, field.key),
                    "…",
                    "{language} {}.{}",
                    module.key,
                    field.key
                );
            }
        }
    }
    assert_eq!(
        ui::field_name("zh-CN", "query", "address_private"),
        "地址隐私：删掉发地址的消息、结果不引用它"
    );
    // The pages' own words.
    let mut found = vec![];
    texts(&layout()["pages"], "pages", &mut found);
    texts(&layout()["routes"], "routes", &mut found);
    assert!(found.len() > 300);
    for (path, text) in found {
        for language in LANGUAGES {
            assert!(
                text[language]
                    .as_str()
                    .is_some_and(|t| !t.trim().is_empty()),
                "{path} {language}"
            );
        }
    }
}

// ------------------------------------------------------------- the page ---
#[tokio::test]
async fn the_page_shows_what_a_field_means() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let scope = e.scope(CHAT);
    // 自動刪除: unset kinds follow the old single switch, an unset time is
    // five minutes, videos and GIFs are covered at first.
    let delete = owner.module("delete").await?;
    assert_eq!(delete["value"]["join"], Value::Null);
    assert_eq!(delete["effective"]["join"], false);
    assert_eq!(
        delete["effective"]["media_kinds"],
        json!(["video", "animation"])
    );
    let kinds = delete["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["key"] == "media_toggle")
        .unwrap()
        .clone();
    assert_eq!(kinds["kind"], "kinds");
    e.db.put_settings(
        &scope,
        "delete",
        &json!({"service":true,"invite_link_after":0}),
    )
    .await?;
    let delete = owner.module("delete").await?;
    assert_eq!(
        (
            delete["effective"]["join"].clone(),
            delete["effective"]["title"].clone(),
            delete["effective"]["invite_link_after"].clone()
        ),
        (json!(true), json!(true), json!(300))
    );
    // A switch saved on the page is that kind's own, whatever the old one.
    let (status, saved) = owner.set("delete", "join", json!(false)).await?;
    assert_eq!(status, 200, "{saved}");
    assert_eq!(saved["value"]["join"], false);
    assert_eq!(saved["effective"]["join"], false);
    assert_eq!(saved["effective"]["leave"], true);
    // 入群驗證: 智慧 is answered in private, whatever the group chose; the
    // page knows the owners' AI service is not there.
    e.db.put_settings(
        &scope,
        "verification",
        &json!({"mode":"smart","place":"group"}),
    )
    .await?;
    let verification = owner.module("verification").await?;
    assert_eq!(verification["value"]["place"], "group");
    assert_eq!(verification["effective"]["place"], "private");
    assert_eq!(verification["status"]["smart"], false);
    assert!(verification["status"]["webapp"].is_boolean());
    let (_, saved) = owner.set("verification", "mode", json!("math")).await?;
    assert_eq!(saved["effective"], json!({}));
    // AI 審核: both newcomer settings off review every member.
    let ai = owner.module("ai").await?;
    assert_eq!(ai["effective"]["everyone"], false);
    assert_eq!(ai["status"]["service"]["ready"], false);
    assert_eq!(owner.set("ai", "newbie_days", json!(0)).await?.0, 200);
    let (_, saved) = owner.set("ai", "newbie_messages", json!(0)).await?;
    assert_eq!(saved["value"]["everyone"], false);
    assert_eq!(saved["effective"]["everyone"], true);
    // 僅新人 puts the newcomer settings back, as on Telegram.
    let (_, saved) = owner.set("ai", "everyone", json!(false)).await?;
    assert_eq!(saved["effective"]["everyone"], false);
    assert!(saved["value"]["newbie_days"].as_i64().unwrap() > 0);
    // What the bot knows right now beside the fields.
    assert_eq!(
        owner.module("floodgate").await?["status"]["queue"],
        json!({"on":false,"waiting":0,"answering":0,"passed":0})
    );
    assert!(owner.module("night").await?["status"]["group_state"].is_string());
    assert!(owner.module("toggle").await?["status"]["group_state"].is_string());
    assert_eq!(
        owner.module("nsfw").await?["status"]["service"]["vision"],
        false
    );
    assert_eq!(
        owner.module("aichat").await?["status"]["service"]["chat"],
        false
    );
    assert_eq!(
        owner.module("reactlimit").await?["status"]["today"],
        json!({"members":0,"most":0,"over":0})
    );
    assert!(
        owner.module("spam").await?["status"]
            .as_object()
            .unwrap()
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn a_media_kind_is_set_once_whatever_the_clicks() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let kinds = |answer: &(u16, Value)| answer.1["effective"]["media_kinds"].clone();
    let photo_on = json!({"kind":"photo","on":true});
    let first = owner
        .set("delete", "media_toggle", photo_on.clone())
        .await?;
    assert_eq!(first.0, 200, "{}", first.1);
    assert_eq!(kinds(&first), json!(["video", "animation", "photo"]));
    // The same click again (sent twice, or from a page behind the times)
    // does not flip it back.
    let again = owner.set("delete", "media_toggle", photo_on).await?;
    assert_eq!(kinds(&again), json!(["video", "animation", "photo"]));
    let off = owner
        .set("delete", "media_toggle", json!({"kind":"video","on":false}))
        .await?;
    assert_eq!(kinds(&off), json!(["animation", "photo"]));
    // Stored as the bot reads it, a change on record only when it changed.
    let stored = settings::current(&e.db, &e.scope(CHAT), "delete").await?;
    assert_eq!(stored["media_kinds"], json!(["animation", "photo"]));
    let audits: i64 = sqlx::query_scalar(&e.db.sql(
        "SELECT COUNT(*) FROM audit_log WHERE tenant=? AND action='setting_changed' AND user_id=?",
    ))
    .bind(&e.tenant)
    .bind(OWNER)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(audits, 2);
    // The bot keeps one kind at least, in its own words.
    assert_eq!(
        owner
            .set("delete", "media_toggle", json!({"kind":"photo","on":false}))
            .await?
            .0,
        200
    );
    let (status, body) = owner
        .set(
            "delete",
            "media_toggle",
            json!({"kind":"animation","on":false}),
        )
        .await?;
    assert_eq!((status, body["error"].clone()), (400, json!("invalid")));
    assert!(body["message"].as_str().unwrap().contains("至少"));
    // Not a kind, not of the form, or a stranger's click: nothing changes.
    for value in [
        json!({"kind":"nothing","on":true}),
        json!({"kind":"photo"}),
        json!({"on":true}),
    ] {
        assert_eq!(
            owner.set("delete", "media_toggle", value.clone()).await?.0,
            400,
            "{value}"
        );
    }
    let member = Browser::new(&e, &base, MEMBER).await?;
    assert_eq!(
        member
            .set("delete", "media_toggle", json!({"kind":"photo","on":true}))
            .await?
            .0,
        403
    );
    // The flip as Telegram sends it still works from the page.
    let raw = owner
        .set("delete", "media_toggle", json!("sticker"))
        .await?;
    assert_eq!(kinds(&raw), json!(["animation", "sticker"]));
    Ok(())
}

#[tokio::test]
async fn the_group_state_is_checked_as_telegram_does() -> Result<()> {
    let (e, api) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let member = Browser::new(&e, &base, MEMBER).await?;
    for module in ["night", "toggle"] {
        let (status, body) = owner
            .post(&format!("/api/g/{CHAT}/s/{module}/check"), json!({}))
            .await?;
        assert_eq!(status, 200, "{body}");
        assert!(body["text"].as_str().is_some_and(|t| !t.is_empty()));
        assert!(body["status"]["group_state"].is_string());
    }
    // The bot's right to restrict members was asked of Telegram.
    assert!(
        api.calls()
            .iter()
            .any(|(m, b)| m == "getChatMember" && b["user_id"] == 99)
    );
    let (status, body) = member
        .post(&format!("/api/g/{CHAT}/s/night/check"), json!({}))
        .await?;
    assert_eq!((status, body["error"].clone()), (403, json!("forbidden")));
    assert_eq!(
        owner
            .post(&format!("/api/g/{CHAT}/s/spam/check"), json!({}))
            .await?
            .0,
        404
    );
    // Only from the page itself.
    let response = reqwest::Client::new()
        .post(format!("{base}/api/g/{CHAT}/s/night/check"))
        .header("cookie", &owner.cookie)
        .send()
        .await?;
    assert_eq!(response.status(), 403);
    // Nothing was said in the group or the owner's chat.
    assert!(
        !api.calls()
            .iter()
            .any(|(m, _)| m.starts_with("send") || m.starts_with("edit"))
    );
    Ok(())
}

#[tokio::test]
async fn the_names_reach_the_page_in_the_readers_language() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    for language in LANGUAGES {
        e.db.set_preferences(&e.tenant, OWNER, language, "Asia/Taipei")
            .await?;
        for (module, field) in [
            ("verification", "manual_release"),
            ("verification", "admin_added"),
            ("verification", "admin_approved"),
            ("words", "notify_private"),
            ("card", "everyone_calls"),
            ("ai", "forever_ban"),
            ("nsfw", "delete_after"),
            ("nsfw", "skip_titled"),
            ("query", "address_private"),
        ] {
            let page = owner.module(module).await?;
            let label = page["fields"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["key"] == field)
                .unwrap()["label"]
                .clone();
            assert_eq!(
                label,
                json!(ui::field_name(language, module, field)),
                "{language} {module}.{field}"
            );
            assert_ne!(label, "…");
        }
    }
    Ok(())
}
