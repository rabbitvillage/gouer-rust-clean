//! 網頁後台「內容」區 (1.1 補五十五, 10-21): keyword replies, scheduled posts
//! (批量建立, 批次修改, 套用到其他群組), lotteries and a person's own
//! materials on the web page, each change through the functions the Telegram
//! pages call: the same checks, revisions (an older one is `stale`, 409),
//! requests (a click sent again does nothing twice) and refusals, on record
//! as the web's, and what goes to Telegram queued.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        settings,
    },
    content::library,
    dashboard::{self, auth},
    db::Database,
    model::Update,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, Once};

const CHAT: i64 = -1001;
/// Another group OWNER owns (a copy's target).
const OTHER: i64 = -1002;
const OWNER: i64 = 2;
const MEMBER: i64 = 7;
const BOT: i64 = 99;
const AT: i64 = 1_800_000_000;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

static SET: Once = Once::new();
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
    fn called(&self, method: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, b)| b.clone())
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
        let chat = body["chat_id"].as_i64().unwrap_or(0);
        Ok(match method {
            "getChatMember" => match body["user_id"].as_i64() {
                Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
                Some(BOT) => json!({"status":"administrator","user":{"id":BOT},
                    "can_delete_messages":true,"can_restrict_members":true,"can_invite_users":true,
                    "can_pin_messages":true,"can_post_messages":true,"can_edit_messages":true}),
                _ => json!({"status":"member","user":{"id":body["user_id"]}}),
            },
            "getChat" => {
                json!({"id":chat,"type":"supergroup","title":if chat == OTHER {"乙群"} else {"甲群"}})
            }
            "getChatMemberCount" => json!(3),
            "getChatAdministrators" => json!([{"status":"creator","user":{"id":OWNER}}]),
            "getMe" => json!({"id":BOT,"is_bot":true,"first_name":"示範群管","username":"test_bot"}),
            m if m.starts_with("send") => {
                json!({"message_id":500,"date":AT,"chat":{"id":chat}})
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
        bot_id: BOT,
        username: "test_bot".into(),
        access: Access::all(),
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    };
    e.bind(CHAT, OWNER).await?;
    e.bind(OTHER, OWNER).await?;
    for (id, name) in [(OWNER, "業主"), (MEMBER, "成員")] {
        e.db.save_user(
            &e.tenant,
            &serde_json::from_value(json!({"id":id,"first_name":name}))?,
        )
        .await?;
    }
    e.db.set_preferences(&e.tenant, OWNER, "zh-TW", "Asia/Taipei")
        .await?;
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
    /// A request from the page: its status and answer.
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
    async fn upload(&self, kind: &str) -> Result<String> {
        let response: Value = self
            .client
            .post(format!("{}/api/upload?kind={kind}&name=a.png", self.base))
            .header("cookie", &self.cookie)
            .header("x-dashboard", "1")
            .body(PNG.to_vec())
            .send()
            .await?
            .json()
            .await?;
        Ok(response["token"].as_str().unwrap().to_owned())
    }
    /// A new record of CHAT; the record as the page has it.
    async fn create(&self, kind: &str, extra: Value) -> Result<Value> {
        let mut body = json!({"request": request()});
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        let (status, answer) = self
            .post(&format!("/api/g/{CHAT}/content/new/{kind}"), body)
            .await?;
        assert_eq!(status, 200, "{answer}");
        Ok(answer["record"].clone())
    }
    /// One field of `record` set from the page: status and answer.
    async fn set(&self, record: &Value, field: &str, value: Value) -> Result<(u16, Value)> {
        self.post(
            &format!(
                "/api/g/{CHAT}/content/item/{}/field",
                record["id"].as_str().unwrap()
            ),
            json!({"revision":record["revision"],"field":field,"value":value,"request":request()}),
        )
        .await
    }
    /// [`Browser::set`], expected to go through: the record now.
    async fn set_ok(&self, record: &Value, field: &str, value: Value) -> Result<Value> {
        let (status, answer) = self.set(record, field, value).await?;
        assert_eq!(status, 200, "{field}: {answer}");
        Ok(answer["record"].clone())
    }
    async fn act(&self, record: &Value, action: &str, request: &str) -> Result<(u16, Value)> {
        self.post(
            &format!(
                "/api/g/{CHAT}/content/item/{}/action",
                record["id"].as_str().unwrap()
            ),
            json!({"revision":record["revision"],"action":action,"request":request}),
        )
        .await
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
async fn jobs(e: &Engine, pattern: &str) -> Result<Vec<(String, Value)>> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        &e.db
            .sql("SELECT id,body FROM jobs WHERE tenant=? AND id LIKE ? ORDER BY id"),
    )
    .bind(&e.tenant)
    .bind(pattern)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, body)| (id, serde_json::from_str(&body).unwrap()))
        .collect())
}
fn click(id: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{
        "id":format!("cb{id}"),"from":{"id":OWNER,"first_name":"O"},"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":OWNER,"type":"private"},
        "from":{"id":BOT,"is_bot":true},"text":"menu"}}}))
    .unwrap()
}

#[tokio::test]
async fn keyword_replies_are_made_and_changed_as_in_telegram() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let member = Browser::new(&e, &base, MEMBER).await?;
    // 新增: a draft as Telegram's, named in its creator's language; the same
    // click sent again finds the one it made.
    let same = request();
    let (status, first) = owner
        .post(
            &format!("/api/g/{CHAT}/content/new/kw"),
            json!({"request":same}),
        )
        .await?;
    assert_eq!(status, 200, "{first}");
    let (_, again) = owner
        .post(
            &format!("/api/g/{CHAT}/content/new/kw"),
            json!({"request":same}),
        )
        .await?;
    let record = first["record"].clone();
    assert_eq!(record["id"], again["record"]["id"]);
    assert_eq!(record["state"], "draft");
    assert_eq!(record["title"], "關鍵字回覆");
    assert_eq!(record["number"], 1);
    assert_eq!(record["exact"], true);
    assert!(
        record["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["key"] == "keywords" && f["input"] == "lines")
    );
    // Switched on without a keyword: the bot's own refusal, in Chinese.
    let (status, refused) = owner.act(&record, "on", &request()).await?;
    assert_eq!(status, 400);
    assert_eq!(refused["message"], "請先設定關鍵字，再啟用回覆。");
    let record = owner.set_ok(&record, "title", json!("價格")).await?;
    let record = owner
        .set_ok(&record, "keywords", json!(["價格", " 多少錢 ", ""]))
        .await?;
    assert_eq!(record["keywords"], json!(["價格", "多少錢"]));
    let record = owner.set_ok(&record, "exact", json!(false)).await?;
    assert_eq!(record["exact"], false);
    let record = owner
        .set_ok(
            &record,
            "text",
            json!({"text":"每月 99 元","entities":[{"type":"bold","offset":3,"length":2},{"type":"text_mention","offset":0,"length":2,"user":{"id":1}}]}),
        )
        .await?;
    assert_eq!(record["content"]["text"], "每月 99 元");
    // Only the formats the page may set are kept.
    assert_eq!(
        record["content"]["entities"],
        json!([{"type":"bold","offset":3,"length":2}])
    );
    let record = owner
        .set_ok(
            &record,
            "buttons",
            json!([[{"text":"官網","url":"https://example.com","style":"success"}]]),
        )
        .await?;
    assert_eq!(record["content"]["buttons"][0][0]["style"], "success");
    // A button that would call the bot back is not a link: refused.
    let (status, _) = owner
        .set(
            &record,
            "buttons",
            json!([[{"text":"x","callback_data":"ed:1"}]]),
        )
        .await?;
    assert_eq!(status, 400);
    let (status, on) = owner.act(&record, "on", &request()).await?;
    assert_eq!(status, 200, "{on}");
    let record = on["record"].clone();
    assert_eq!(record["state"], "active");
    // The rule is live, as Telegram's would be.
    let rules = library::keywords(&e.db, &e.scope(CHAT)).await?;
    assert_eq!(rules.len(), 1);
    assert!(!rules[0].exact);
    // A page older than the record is told to reload.
    let mut stale = record.clone();
    stale["revision"] = json!(record["revision"].as_i64().unwrap() - 1);
    let (status, answer) = owner.set(&stale, "title", json!("新名")).await?;
    assert_eq!((status, answer["error"].as_str()), (409, Some("stale")));
    // Someone who does not run the group: neither sees nor changes it.
    let list = member
        .get(&format!("/api/g/{CHAT}/content/list/kw"))
        .await?;
    assert_eq!(list.status(), 403);
    let (status, _) = member.set(&record, "title", json!("x")).await?;
    assert_eq!(status, 403);
    // The list, numbered as Telegram's.
    let list = owner
        .json(&format!("/api/g/{CHAT}/content/list/kw"))
        .await?;
    assert_eq!(list["count"], 1);
    assert_eq!(list["items"][0]["number"], 1);
    assert_eq!(list["items"][0]["keywords"], json!(["價格", "多少錢"]));
    // Every change is on record as the web's.
    let changes = audits(&e, "content_changed").await?;
    assert!(changes.len() >= 6);
    assert!(changes.iter().all(|c| c["source"] == "web"));
    // 刪除: off the list, kept on record.
    let (status, archived) = owner.act(&record, "archive", &request()).await?;
    assert_eq!(status, 200, "{archived}");
    let list = owner
        .json(&format!("/api/g/{CHAT}/content/list/kw"))
        .await?;
    assert_eq!(list["count"], 0);
    let gone = owner
        .get(&format!(
            "/api/g/{CHAT}/content/item/{}",
            record["id"].as_str().unwrap()
        ))
        .await?;
    assert_eq!(gone.status(), 404);
    Ok(())
}

#[tokio::test]
async fn a_records_media_preview_and_telegram_input() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let member = Browser::new(&e, &base, MEMBER).await?;
    let record = owner.create("kw", json!({})).await?;
    let id = record["id"].as_str().unwrap().to_owned();
    // Telegram's page waits for a typed name…
    e.handle(
        &click(1, &format!("ed:{id}:{}:title", record["revision"])),
        AT,
    )
    .await?;
    let now = gouer::db::now();
    assert!(
        settings::session(&e.db, &e.tenant, OWNER, now)
            .await?
            .is_some()
    );
    // …the file comes from the page by its token, and the wait is let go.
    let token = owner.upload("photo").await?;
    let record = owner
        .set_ok(&record, "media", json!({"upload": token}))
        .await?;
    assert!(
        settings::session(&e.db, &e.tenant, OWNER, now)
            .await?
            .is_none()
    );
    assert_eq!(record["content"]["media"]["kind"], "photo");
    let url = record["content"]["media"]["url"]
        .as_str()
        .unwrap()
        .to_owned();
    let file = owner.get(&url).await?;
    assert_eq!(file.status(), 200);
    assert_eq!(file.headers()["content-type"], "image/png");
    assert_eq!(member.get(&url).await?.status(), 403);
    // A caption's limit: text too long beside media is the bot's refusal.
    let (status, answer) = owner
        .set(&record, "text", json!({"text": "字".repeat(1100)}))
        .await?;
    assert_eq!(status, 400, "{answer}");
    let (status, answer) = owner
        .set(&record, "media", json!({"upload":"no-such-token"}))
        .await?;
    assert_eq!(status, 400, "{answer}");
    // 「傳到我的 Telegram」: queued into the person's private chat, once.
    let preview = request();
    for _ in 0..2 {
        let (status, answer) = owner
            .post(
                &format!("/api/g/{CHAT}/content/item/{id}/preview"),
                json!({"request":preview}),
            )
            .await?;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["queued"], true);
    }
    let queued = jobs(&e, &format!("{}:web:preview:%", e.tenant)).await?;
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].1["method"], "sendPhoto");
    assert_eq!(queued[0].1["body"]["chat_id"], OWNER);
    // Removed.
    let record = owner.set_ok(&record, "media", Value::Null).await?;
    assert!(record["content"]["media"].is_null());
    Ok(())
}

#[tokio::test]
async fn a_scheduled_posts_schedule_hours_dates_and_send_now() -> Result<()> {
    let (e, api) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let record = owner.create("ann", json!({})).await?;
    assert_eq!(record["title"], "");
    assert_eq!(record["post"]["schedule"]["seconds"], 3600);
    let record = owner
        .set_ok(&record, "text", json!({"text":"早安"}))
        .await?;
    let record = owner
        .set_ok(
            &record,
            "schedule",
            json!({"kind":"interval","seconds":1800}),
        )
        .await?;
    assert_eq!(record["post"]["schedule"]["seconds"], 1800);
    assert_eq!(record["post"]["frequency"], "30 分鐘 發送一次");
    // The same interval again changes nothing (no new revision).
    let same = owner
        .set_ok(
            &record,
            "schedule",
            json!({"kind":"interval","seconds":1800}),
        )
        .await?;
    assert_eq!(same["revision"], record["revision"]);
    let record = owner
        .set_ok(
            &record,
            "schedule",
            json!({"kind":"weekly","days":[5,1,3],"time":"09:00"}),
        )
        .await?;
    assert_eq!(
        record["post"]["schedule"],
        json!({"kind":"weekly","days":[1,3,5],"time":"09:00","timezone":"Asia/Taipei"})
    );
    let (status, answer) = owner
        .set(
            &record,
            "schedule",
            json!({"kind":"weekly","days":[],"time":"09:00"}),
        )
        .await?;
    assert_eq!(status, 400, "{answer}");
    let record = owner
        .set_ok(&record, "window", json!({"start":"22:00","end":"02:00"}))
        .await?;
    assert_eq!(
        record["post"]["window"],
        json!({"start":"22:00","end":"02:00","timezone":"Asia/Taipei"})
    );
    let (status, answer) = owner
        .set(&record, "window", json!({"start":"09:00","end":"09:00"}))
        .await?;
    assert_eq!(status, 400);
    assert_eq!(
        answer["message"],
        "時段的開始與結束不能相同；要全天發送請傳送 -。"
    );
    let record = owner.set_ok(&record, "window", Value::Null).await?;
    assert!(record["post"]["window"].is_null());
    let record = owner
        .set_ok(&record, "starts_at", json!("2030-01-01"))
        .await?;
    assert_eq!(record["post"]["starts_day"], "2030-01-01");
    let (status, answer) = owner.set(&record, "ends_at", json!("2029-12-31")).await?;
    assert_eq!(status, 400);
    assert_eq!(answer["message"], "結束日期不能早於開始日期。");
    let record = owner.set_ok(&record, "starts_at", json!(null)).await?;
    assert_eq!(record["post"]["starts_at"], 0);
    let record = owner
        .set_ok(&record, "delete_previous", json!(true))
        .await?;
    let record = owner
        .set_ok(&record, "delete_previous_delay", json!(600))
        .await?;
    assert_eq!(record["post"]["delete_previous_delay"], 600);
    // 置頂 asks the bot's right live.
    let asked = api.called("getChatMember").len();
    let record = owner.set_ok(&record, "pin", json!(true)).await?;
    assert_eq!(record["post"]["pin"], true);
    assert!(api.called("getChatMember").len() > asked);
    let (status, on) = owner.act(&record, "on", &request()).await?;
    assert_eq!(status, 200, "{on}");
    let record = on["record"].clone();
    assert_eq!(record["state"], "active");
    assert!(record["post"]["next_run"].as_i64().unwrap() > gouer::db::now());
    // ⚡立即發送: one job for the click, however often it is sent.
    let now_click = request();
    for _ in 0..2 {
        let (status, answer) = owner.act(&record, "send_now", &now_click).await?;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["queued"], true);
    }
    let sent = jobs(&e, &format!("lib:{}:%:now:%", e.tenant)).await?;
    assert_eq!(sent.len(), 1);
    assert!(sent[0].0.ends_with(&now_click));
    assert_eq!(sent[0].1["body"]["chat_id"], CHAT);
    assert_eq!(sent[0].1["body"]["disable_notification"], true);
    // Listed with its words for the frequency.
    let list = owner
        .json(&format!("/api/g/{CHAT}/content/list/ann"))
        .await?;
    assert_eq!(list["max"], 100);
    assert_eq!(list["batch"], false);
    assert_eq!(list["items"][0]["post"]["frequency"], "每週 1,3,5 09:00");
    Ok(())
}

#[tokio::test]
async fn the_batch_tools_make_change_delete_and_copy_posts() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let create = |request: &str, files: Value| json!({"request":request,"text":"第一則\n---\n**第二則**","entities":[{"type":"bold","offset":11,"length":5}],"files":files});
    // Off until switched on, as in Telegram.
    let (status, answer) = owner
        .post(
            &format!("/api/g/{CHAT}/content/batch/create"),
            create(&request(), json!([])),
        )
        .await?;
    assert_eq!(status, 400);
    assert_eq!(
        answer["message"],
        "批量工具尚未開啟，請先在定時消息頁開啟。"
    );
    let (status, _) = owner
        .post(
            &format!("/api/g/{CHAT}/content/batch/switch"),
            json!({"on":true}),
        )
        .await?;
    assert_eq!(status, 200);
    assert_eq!(
        audits(&e, "setting_changed").await?.last().unwrap()["source"],
        "web"
    );
    // The text split at its line of --- and a file: three posts, off.
    let token = owner.upload("photo").await?;
    let batch = request();
    let made = create(&batch, json!([{"upload":token,"caption":"圖說"}]));
    let (status, answer) = owner
        .post(&format!("/api/g/{CHAT}/content/batch/create"), made.clone())
        .await?;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["created"], 3);
    // The same click again makes nothing more.
    owner
        .post(&format!("/api/g/{CHAT}/content/batch/create"), made)
        .await?;
    let list = owner
        .json(&format!("/api/g/{CHAT}/content/list/ann"))
        .await?;
    assert_eq!(list["count"], 3);
    assert_eq!(list["batch"], true);
    let items = list["items"].as_array().unwrap();
    assert_eq!(items[1]["content"]["text"], "**第二則**");
    assert_eq!(items[2]["content"]["media"]["kind"], "photo");
    assert_eq!(items[2]["content"]["text"], "圖說");
    assert!(items.iter().all(|i| i["state"] == "draft"));
    let ids: Vec<Value> = items.iter().map(|i| i["id"].clone()).collect();
    // 批次修改: on, then 置頂, each post its own save.
    let (status, answer) = owner
        .post(
            &format!("/api/g/{CHAT}/content/batch/apply"),
            json!({"ids":ids,"change":{"field":"state","value":true},"request":request()}),
        )
        .await?;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["changed"], 3);
    let (_, answer) = owner
        .post(
            &format!("/api/g/{CHAT}/content/batch/apply"),
            json!({"ids":ids,"change":{"field":"state","value":true},"request":request()}),
        )
        .await?;
    assert_eq!(
        (answer["changed"].clone(), answer["unchanged"].clone()),
        (json!(0), json!(3))
    );
    let (status, answer) = owner
        .post(
            &format!("/api/g/{CHAT}/content/batch/apply"),
            json!({"ids":ids,"change":{"field":"window","value":{"start":"08:00","end":"20:00"}}}),
        )
        .await?;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["changed"], 3);
    let changed = audits(&e, "posts_batch_changed").await?;
    assert!(changed.iter().all(|c| c["source"] == "web"));
    // 套用到其他群組: the other group is offered, the group itself is not.
    let targets = owner
        .json(&format!("/api/g/{CHAT}/content/batch/targets"))
        .await?;
    let offered: Vec<i64> = targets["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_i64().unwrap())
        .collect();
    assert_eq!(offered, vec![OTHER]);
    let copy = request();
    let (status, answer) = owner
        .post(
            &format!("/api/g/{CHAT}/content/batch/copy"),
            json!({"ids":ids[..2],"targets":[OTHER, CHAT],"request":copy}),
        )
        .await?;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["results"].as_array().unwrap().len(), 1);
    assert_eq!(answer["results"][0]["ok"], true);
    assert_eq!(answer["results"][0]["created"], 2);
    let copied = library::list_posts(&e.db, &e.scope(OTHER)).await?;
    assert_eq!(copied.len(), 2);
    assert!(copied.iter().all(|r| r.state == "draft"));
    // The same click again copies nothing twice.
    owner
        .post(
            &format!("/api/g/{CHAT}/content/batch/copy"),
            json!({"ids":ids[..2],"targets":[OTHER],"request":copy}),
        )
        .await?;
    assert_eq!(library::list_posts(&e.db, &e.scope(OTHER)).await?.len(), 2);
    assert_eq!(audits(&e, "posts_copied").await?[0]["source"], "web");
    // Someone who does not run the group can use none of the tools.
    let member = Browser::new(&e, &base, MEMBER).await?;
    for (path, body) in [
        ("batch/switch", json!({"on":false})),
        ("batch/create", create(&request(), json!([]))),
        (
            "batch/apply",
            json!({"ids":ids,"change":{"field":"pin","value":true},"request":request()}),
        ),
        ("batch/delete", json!({"ids":ids,"request":request()})),
        (
            "batch/copy",
            json!({"ids":ids,"targets":[OTHER],"request":request()}),
        ),
    ] {
        let (status, _) = member
            .post(&format!("/api/g/{CHAT}/content/{path}"), body)
            .await?;
        assert_eq!(status, 403, "{path}");
    }
    let targets = member
        .get(&format!("/api/g/{CHAT}/content/batch/targets"))
        .await?;
    assert_eq!(targets.status(), 403);
    assert_eq!(
        owner
            .json(&format!("/api/g/{CHAT}/content/list/ann"))
            .await?["count"],
        3
    );
    // 刪除所選.
    let (status, answer) = owner
        .post(
            &format!("/api/g/{CHAT}/content/batch/delete"),
            json!({"ids":[ids[0]],"request":request()}),
        )
        .await?;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["deleted"], 1);
    let list = owner
        .json(&format!("/api/g/{CHAT}/content/list/ann"))
        .await?;
    assert_eq!(list["count"], 2);
    // Telegram's 批次修改 still reads the same posts.
    let effects = e.handle(&click(5, &format!("pb:{CHAT}")), AT).await?;
    assert!(!effects.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_lottery_is_drafted_published_drawn_and_removed() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let (status, _) = owner
        .post(
            &format!("/api/g/{CHAT}/content/new/lot"),
            json!({"request":request(),"type":"nothing"}),
        )
        .await?;
    assert_eq!(status, 400);
    let draft = owner.create("lot", json!({"type":"talk"})).await?;
    assert_eq!(draft["title"], "發言排名抽獎");
    assert_eq!(draft["lottery"]["type"], "talk");
    assert_eq!(draft["status"]["state"], "draft");
    // A ranked lottery's page offers no entry conditions.
    let keys: Vec<&str> = draft["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["key"].as_str().unwrap())
        .collect();
    assert!(keys.contains(&"closes_at") && !keys.contains(&"required_chats"));
    // Its type changed to a general one: the conditions come back.
    let draft = owner.set_ok(&draft, "kind", json!("general")).await?;
    assert!(
        draft["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["key"] == "required_chats")
    );
    let draft = owner
        .set_ok(&draft, "prizes", json!(["紅包 100", "紅包 50"]))
        .await?;
    let draft = owner.set_ok(&draft, "winners", json!(2)).await?;
    let (status, answer) = owner.set(&draft, "winners", json!(500)).await?;
    assert_eq!(status, 400, "{answer}");
    let (status, answer) = owner
        .set(&draft, "closes_at", json!("2001-01-01 10:00"))
        .await?;
    assert_eq!(status, 400);
    assert_eq!(answer["message"], "時間已過，請重新設定未來時間。");
    let draft = owner
        .set_ok(&draft, "closes_at", json!("2099-12-31 18:00"))
        .await?;
    assert_eq!(draft["lottery"]["closes_text"], "2099-12-31 18:00");
    assert!(
        draft["lottery"]["announcement"]["text"]
            .as_str()
            .unwrap()
            .contains("紅包 100")
    );
    // Someone who does not run the group: no lotteries to see, make,
    // change or publish.
    let member = Browser::new(&e, &base, MEMBER).await?;
    let list = member
        .get(&format!("/api/g/{CHAT}/content/list/lot"))
        .await?;
    assert_eq!(list.status(), 403);
    let (status, _) = member
        .post(
            &format!("/api/g/{CHAT}/content/new/lot"),
            json!({"request":request(),"type":"general"}),
        )
        .await?;
    assert_eq!(status, 403);
    let (status, _) = member.set(&draft, "winners", json!(3)).await?;
    assert_eq!(status, 403);
    let (status, _) = member.act(&draft, "publish", &request()).await?;
    assert_eq!(status, 403);
    // A page older than the draft is told to reload.
    let mut stale = draft.clone();
    stale["revision"] = json!(draft["revision"].as_i64().unwrap() - 1);
    let (status, answer) = owner.set(&stale, "winners", json!(3)).await?;
    assert_eq!((status, answer["error"].as_str()), (409, Some("stale")));
    // 發布: queued in the group, the draft locked.
    let publish = request();
    let (status, published) = owner.act(&draft, "publish", &publish).await?;
    assert_eq!(status, 200, "{published}");
    assert_eq!(published["queued"], true);
    let published = published["record"].clone();
    // The same click again (its answer lost on the way): refused as
    // stale, the announcement queued once.
    let (status, again) = owner.act(&draft, "publish", &publish).await?;
    assert_eq!((status, again["error"].as_str()), (409, Some("stale")));
    let id = published["id"].as_str().unwrap();
    assert_eq!(jobs(&e, &format!("lottery-publish:{id}")).await?.len(), 1);
    assert_eq!(published["state"], "published");
    assert_eq!(published["status"]["state"], "active");
    let (status, _) = owner.set(&published, "title", json!("x")).await?;
    assert_eq!(status, 400);
    assert_eq!(audits(&e, "lottery_published").await?[0]["source"], "web");
    // A finished one only can go.
    let (status, answer) = owner.act(&published, "archive", &request()).await?;
    assert_eq!(status, 400);
    assert_eq!(
        answer["message"],
        "進行中的抽獎不能刪除，請先提前開獎或取消活動。"
    );
    // 提前開獎: drawn, the result queued, on record.
    let draw = request();
    let (status, drawn) = owner.act(&published, "draw", &draw).await?;
    assert_eq!(status, 200, "{drawn}");
    let drawn = drawn["record"].clone();
    assert_eq!(drawn["status"]["state"], "drawn");
    assert_eq!(jobs(&e, &format!("lottery-result:{id}")).await?.len(), 1);
    assert_eq!(audits(&e, "lottery_drawn").await?[0]["source"], "web");
    // Sent again: not drawn twice, nor put on record twice.
    let (status, again) = owner.act(&published, "draw", &draw).await?;
    assert_eq!(status, 200, "{again}");
    assert_eq!(again["record"]["status"]["state"], "drawn");
    assert_eq!(jobs(&e, &format!("lottery-result:{id}")).await?.len(), 1);
    assert_eq!(audits(&e, "lottery_drawn").await?.len(), 1);
    let list = owner
        .json(&format!("/api/g/{CHAT}/content/list/lot"))
        .await?;
    assert_eq!(list["counts"]["drawn"], 1);
    assert_eq!(list["types"].as_array().unwrap().len(), 7);
    let (status, _) = owner.act(&drawn, "archive", &request()).await?;
    assert_eq!(status, 200);
    let list = owner
        .json(&format!("/api/g/{CHAT}/content/list/lot"))
        .await?;
    assert_eq!(list["count"], 0);
    // Another, cancelled.
    let other = owner.create("lot", json!({"type":"general"})).await?;
    let (_, published) = owner.act(&other, "publish", &request()).await?;
    let (status, cancelled) = owner
        .act(&published["record"], "cancel", &request())
        .await?;
    assert_eq!(status, 200, "{cancelled}");
    assert_eq!(cancelled["record"]["status"]["state"], "cancelled");
    Ok(())
}

#[tokio::test]
async fn materials_are_each_persons_own() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let member = Browser::new(&e, &base, MEMBER).await?;
    let (status, made) = owner
        .post("/api/p/content/materials", json!({"request":request()}))
        .await?;
    assert_eq!(status, 200, "{made}");
    let record = made["record"].clone();
    assert_eq!(record["kind"], "mat");
    assert_eq!(record["title"], "快速發布素材");
    let id = record["id"].as_str().unwrap().to_owned();
    let field = |record: &Value, field: &str, value: Value| json!({"revision":record["revision"],"field":field,"value":value,"request":request()});
    let (status, answer) = owner
        .post(
            &format!("/api/p/content/materials/{id}/field"),
            field(&record, "keywords", json!(["價目表"])),
        )
        .await?;
    assert_eq!(status, 200, "{answer}");
    let record = answer["record"].clone();
    let (_, answer) = owner
        .post(
            &format!("/api/p/content/materials/{id}/field"),
            field(&record, "text", json!({"text":"本月價目"})),
        )
        .await?;
    let record = answer["record"].clone();
    let (status, answer) = owner
        .post(
            &format!("/api/p/content/materials/{id}/action"),
            json!({"revision":record["revision"],"action":"on","request":request()}),
        )
        .await?;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["record"]["state"], "active");
    let mine = owner.json("/api/p/content/materials").await?;
    assert_eq!(mine["count"], 1);
    // Another person sees none of them, and cannot open this one.
    let theirs = member.json("/api/p/content/materials").await?;
    assert_eq!(theirs["count"], 0);
    let refused = member
        .get(&format!("/api/p/content/materials/{id}"))
        .await?;
    assert_eq!(refused.status(), 404);
    // Not a group's kind of record.
    assert_eq!(
        owner
            .get(&format!("/api/g/{CHAT}/content/list/mat"))
            .await?
            .status(),
        404
    );
    Ok(())
}

#[tokio::test]
async fn telegram_still_edits_a_record_the_page_changed() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let record = owner.create("kw", json!({})).await?;
    let id = record["id"].as_str().unwrap().to_owned();
    let changed = owner.set_ok(&record, "title", json!("網頁改的")).await?;
    // Telegram's page from before the change is out of date…
    let old = e
        .handle(
            &click(2, &format!("ed:{id}:{}:exact:no", record["revision"])),
            AT,
        )
        .await;
    assert!(
        old.is_err() || {
            let stored = library::get(&e.db, &e.tenant, &id).await?;
            stored.body["exact"] == true
        }
    );
    // …and the page's own is the one Telegram opens now.
    e.handle(
        &click(3, &format!("ed:{id}:{}:exact:no", changed["revision"])),
        AT,
    )
    .await?;
    let stored = library::get(&e.db, &e.tenant, &id).await?;
    assert_eq!(stored.body["exact"], false);
    assert_eq!(stored.body["title"], "網頁改的");
    // The page sees Telegram's change, at its new revision.
    let page = owner
        .json(&format!("/api/g/{CHAT}/content/item/{id}"))
        .await?;
    assert_eq!(page["exact"], false);
    assert_eq!(page["revision"], stored.revision);
    Ok(())
}
